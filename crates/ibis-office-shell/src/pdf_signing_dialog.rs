// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use gpui_kit::component::input::InputState;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use zeroize::Zeroizing;

use crate::chrome::{self, ActionButtonKind, ActionDefinition, SidebarPanel};
use crate::editor::BaseEditor;
use crate::i18n::{format, text};
use crate::jpki_card::CardTransport;
use crate::jpki_document_signing::{
    JpkiDocumentSigner, MAX_SIGNING_PDF_BYTES, valid_signature_pin,
};

pub(crate) const DIALOG_KEY: &str = "pdf_signing_dialog";

static CARD_OPERATION: Mutex<()> = Mutex::new(());

pub(crate) struct PdfSigningDialog {
    source: Arc<[u8]>,
    name: String,
    pin: Entity<InputState>,
    signer: Option<JpkiDocumentSigner>,
    signed: Option<Arc<[u8]>>,
    active: Arc<AtomicBool>,
    busy: bool,
    error: Option<String>,
}

impl Drop for PdfSigningDialog {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

fn use_card<T>(
    action: impl FnOnce(&mut dyn CardTransport) -> Result<T, String>,
) -> Result<T, String> {
    let _guard = CARD_OPERATION
        .try_lock()
        .map_err(|_| text("pdf-sign.card-busy").to_string())?;

    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    {
        use crate::jpki_card::pcsc_native::PcscCardTransport;
        let mut cards = Vec::new();
        for reader in PcscCardTransport::list_readers()? {
            if let Ok(mut card) = PcscCardTransport::connect(Some(&reader))
                && crate::jpki_card::select_df_response(&mut card, &crate::jpki_card::AID_JPKI_AP)
                    .is_ok_and(|response| response.is_ok())
            {
                cards.push(card);
            }
        }
        let [card] = cards.as_mut_slice() else {
            let key = if cards.is_empty() {
                "pdf-sign.no-card"
            } else {
                "pdf-sign.multiple-cards"
            };
            return Err(text(key).to_string());
        };
        action(card)
    }

    #[cfg(target_os = "android")]
    {
        use crate::jpki_card::mobile_nfc::AndroidNfcCardTransport;
        let mut card = AndroidNfcCardTransport::connect(60_000)?;
        action(&mut card)
    }

    #[cfg(target_os = "ios")]
    {
        use crate::jpki_card::mobile_nfc::IosNfcCardTransport;
        let prompt = text("pdf-sign.tap-card");
        let mut card = IosNfcCardTransport::connect(Some(prompt.as_ref()))?;
        let result = action(&mut card);
        if let Err(error) = &result {
            card.set_close_error(error.clone());
        }
        result
    }
}

enum CardResult {
    Signer(JpkiDocumentSigner),
    Signed(Vec<u8>),
}

impl BaseEditor {
    pub(crate) fn can_sign_pdf(&self) -> bool {
        self.has_document
            && !self.loading
            && self.host.read_only.is_none()
            && crate::host::export_allowed("pdf")
            && self
                .presentation()
                .pdf_bytes
                .as_deref()
                .is_some_and(|bytes| {
                    bytes
                        .get(..1024)
                        .unwrap_or(bytes)
                        .windows(5)
                        .any(|header| header == b"%PDF-")
                })
    }

    pub(crate) fn open_pdf_signing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_sign_pdf() || self.pdf_signing.is_some() {
            return;
        }
        if self.is_dirty() {
            self.show_alert(text("file.pdf-sign"), text("pdf-sign.save-first"), cx);
            return;
        }
        let Some(source) = self.presentation().pdf_bytes.clone() else {
            return;
        };
        if source.len() > MAX_SIGNING_PDF_BYTES {
            self.show_alert(text("file.pdf-sign"), text("pdf-sign.too-large"), cx);
            return;
        }
        if self.dialog.active {
            self.close_dialog(window, cx);
        }
        let name = self
            .current_file_name_str()
            .unwrap_or_else(|| "document.pdf".into());
        self.pdf_signing = Some(PdfSigningDialog {
            source,
            name,
            pin: cx.new(|cx| InputState::new(window, cx).masked(true)),
            signer: None,
            signed: None,
            active: Arc::new(AtomicBool::new(true)),
            busy: false,
            error: None,
        });
        self.sidebar_open = true;
        cx.notify();
    }

    pub(crate) fn pdf_signing_panel(&self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let state = self.pdf_signing.as_ref()?;
        let mut body = chrome::panel_form().child(div().text_sm().child(state.name.clone()));
        let (label, handler): (&'static str, fn(&mut Self, &mut Window, &mut Context<Self>)) =
            if state.signed.is_some() {
                body = body.child(chrome::panel_note(text("pdf-sign.signed")));
                ("pdf-sign.save", Self::save_signed_pdf)
            } else if let Some(signer) = &state.signer {
                body = body
                    .child(
                        div()
                            .text_sm()
                            .child(format("pdf-sign.signer", &[("name", &signer.name)])),
                    )
                    .child(chrome::panel_note(text("pdf-sign.disclosure")))
                    .child(div().text_sm().child(text("pdf-sign.pin")))
                    .child(
                        chrome::transient_text_field(&state.pin)
                            .full_width()
                            .disabled(state.busy),
                    );
                ("pdf-sign.sign", Self::run_pdf_signing)
            } else {
                body = body.child(chrome::panel_note(text("pdf-sign.review")));
                ("pdf-sign.read", Self::run_pdf_signing)
            };
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if state.busy && state.signed.is_none() {
            body = body.child(chrome::panel_note(text("pdf-sign.tap-card")));
        }
        body = body.children(chrome::panel_message(state.error.as_deref().unwrap_or("")));
        let primary = ActionDefinition::new(
            "pdf-sign-primary",
            text(if state.busy {
                "pdf-sign.working"
            } else {
                label
            }),
            ActionButtonKind::Primary,
        )
        .disabled(state.busy)
        .on_click(cx.listener(move |editor, _, window, cx| handler(editor, window, cx)));
        Some(SidebarPanel::with_footer(
            text("file.pdf-sign"),
            body.into_any_element(),
            chrome::action_bar()
                .action(primary)
                .action(chrome::dialog_cancel_definition(cx)),
        ))
    }

    fn run_pdf_signing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.pdf_signing.as_mut().filter(|state| !state.busy) else {
            return;
        };
        let pin = if state.signer.is_some() {
            let pin = Zeroizing::new(state.pin.read(cx).value().to_string());
            state.pin = cx.new(|cx| InputState::new(window, cx).masked(true));
            if !valid_signature_pin(&pin) {
                state.error = Some(text("pdf-sign.invalid-pin").to_string());
                cx.notify();
                return;
            }
            Some(pin)
        } else {
            None
        };
        let signer = state.signer.clone();
        let source = state.source.clone();
        let active = state.active.clone();
        state.busy = true;
        state.error = None;
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let task_active = active.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    if signer.is_none() {
                        ibis_pdf::signing::check_signing_input(&source)
                            .map_err(|error| error.to_string())?;
                    }
                    let check_active = || {
                        task_active
                            .load(Ordering::Acquire)
                            .then_some(())
                            .ok_or_else(|| text("pdf-sign.cancelled").to_string())
                    };
                    check_active()?;
                    use_card(|card| {
                        check_active()?;
                        match (signer, pin) {
                            (Some(signer), Some(pin)) => signer
                                .sign_pdf(source.to_vec(), card, || {
                                    check_active()?;
                                    Ok(pin)
                                })
                                .map(CardResult::Signed),
                            _ => JpkiDocumentSigner::read(card).map(CardResult::Signer),
                        }
                    })
                })
                .await;
            let _ = this.update(cx, |editor, cx| {
                if let Some(state) = editor
                    .pdf_signing
                    .as_mut()
                    .filter(|state| Arc::ptr_eq(&state.active, &active))
                {
                    state.busy = false;
                    match result {
                        Ok(CardResult::Signer(signer)) => state.signer = Some(signer),
                        Ok(CardResult::Signed(bytes)) => state.signed = Some(bytes.into()),
                        Err(error) => state.error = Some(error),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save_signed_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.pdf_signing.as_mut().filter(|state| !state.busy) else {
            return;
        };
        let Some(bytes) = state.signed.clone() else {
            return;
        };
        let active = state.active.clone();
        let stem = Path::new(&state.name)
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("document");
        #[cfg(not(target_os = "ios"))]
        let suggested = format!("{stem}-signed.pdf");
        #[cfg(target_os = "ios")]
        let suggested = format!(
            "{stem}-signed-{}.pdf",
            time::OffsetDateTime::now_utc().unix_timestamp()
        );
        let directory = self
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        state.busy = true;
        state.error = None;
        cx.notify();
        let pick = crate::save::prompt_new_path(cx, &directory, Some(&suggested), &[]);
        cx.spawn_in(window, async move |this, cx| {
            let result = match pick.await {
                Ok(Ok(Some(path))) if active.load(Ordering::Acquire) => {
                    cx.background_executor()
                        .spawn(async move {
                            if !path
                                .extension()
                                .and_then(|ext| ext.to_str())
                                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
                            {
                                return Err(text("pdf-sign.extension").to_string());
                            }
                            crate::save::write_new(&path, &bytes)?;
                            #[cfg(target_os = "android")]
                            if !gpui_android::sync_saved_file(&path) {
                                return Err(text("pdf-sign.destination").to_string());
                            }
                            Ok(Some(path))
                        })
                        .await
                }
                Ok(Err(error)) => Err(error.to_string()),
                _ => Ok(None),
            };
            let _ = this.update_in(cx, |editor, window, cx| {
                let Some(state) = editor
                    .pdf_signing
                    .as_mut()
                    .filter(|state| Arc::ptr_eq(&state.active, &active))
                else {
                    return;
                };
                state.busy = false;
                match result {
                    Ok(Some(path)) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        #[cfg(target_os = "android")]
                        let name = name.split_once('_').map_or(name.as_ref(), |(_, name)| name);
                        editor.close_dialog(window, cx);
                        editor.set_status(format("pdf-sign.saved", &[("name", &name)]), cx);
                    }
                    Err(error) => state.error = Some(error),
                    Ok(None) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
}
