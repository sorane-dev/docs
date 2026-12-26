// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use gpui_kit::component::input::InputState;
use gpui_kit::*;
use sha2::{Digest, Sha256};
use std::io::Read as _;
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
    target: Arc<SigningTarget>,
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

enum SigningTarget {
    Pdf(Arc<[u8]>),
    Office {
        package: Box<ibis_ooxml::Package>,
        extension: &'static str,
    },
    Zip {
        bytes: Arc<[u8]>,
        count: usize,
        entries: Vec<String>,
    },
}

impl SigningTarget {
    fn title(&self) -> &'static str {
        match self {
            Self::Pdf(_) => "file.pdf-sign",
            Self::Office { .. } => "file.ooxml-sign",
            Self::Zip { .. } => "file.zip-sign",
        }
    }

    fn disclosure_key(&self) -> &'static str {
        match self {
            Self::Pdf(_) => "pdf-sign.disclosure-pdf",
            Self::Office { .. } => "pdf-sign.disclosure-office",
            Self::Zip { .. } => "pdf-sign.disclosure-zip",
        }
    }

    fn extension(&self) -> &'static str {
        match self {
            Self::Pdf(_) => "pdf",
            Self::Office { extension, .. } => extension,
            Self::Zip { .. } => "p7s",
        }
    }

    fn suggested_base(&self, name: &str) -> String {
        match self {
            Self::Zip { .. } => name.to_string(),
            _ => {
                let stem = Path::new(name)
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or("document");
                format!("{stem}-signed")
            }
        }
    }

    fn sign(
        &self,
        signer: &JpkiDocumentSigner,
        card: &mut dyn CardTransport,
        pin: Zeroizing<String>,
        check_active: impl Fn() -> Result<(), String>,
    ) -> Result<Vec<u8>, String> {
        match self {
            Self::Pdf(source) => signer.sign_pdf(source.to_vec(), card, || {
                check_active()?;
                Ok(pin)
            }),
            Self::Office { package, .. } => {
                let now = time::OffsetDateTime::now_utc();
                let timestamp = format!(
                    "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
                    now.year(),
                    u8::from(now.month()),
                    now.day(),
                    now.hour(),
                    now.minute(),
                    now.second(),
                );
                let prepared =
                    ibis_ooxml::signing::prepare_package_signature((**package).clone(), &timestamp)
                        .map_err(|error| error.to_string())?;
                check_active()?;
                let signature = signer
                    .sign_digest(card, prepared.digest(), &pin)
                    .map_err(|error| error.to_string())?;
                prepared
                    .finish(signer.certificate(), &signature)
                    .map_err(|error| error.to_string())
            }
            Self::Zip { bytes, .. } => {
                let digest = Sha256::digest(bytes).into();
                check_active()?;
                let cms = signer
                    .sign_cms(card, digest, &pin)
                    .map_err(|error| error.to_string())?;
                ibis_pdf::signing::check_detached_cms(&cms, [bytes.as_ref(), &[]])
                    .map_err(|error| error.to_string())?;
                Ok(cms)
            }
        }
    }
}

fn load_zip_for_signing(path: &Path) -> Result<(SigningTarget, String), String> {
    if !path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        return Err(text("pdf-sign.zip-input").to_string());
    }
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(MAX_SIGNING_PDF_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > MAX_SIGNING_PDF_BYTES {
        return Err(text("pdf-sign.zip-too-large").to_string());
    }
    let bytes: Arc<[u8]> = bytes.into();
    let archive =
        ibis_ooxml::zip::Archive::new(bytes.clone()).map_err(|error| error.to_string())?;
    let files = archive
        .entries()
        .iter()
        .filter(|entry| !entry.name.ends_with('/'));
    let count = files.clone().count();
    let entries = files
        .take(10)
        .map(|entry| {
            entry
                .name
                .chars()
                .take(200)
                .map(|ch| if ch.is_control() { '�' } else { ch })
                .collect()
        })
        .collect();
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("archive.zip")
        .to_string();
    Ok((
        SigningTarget::Zip {
            bytes,
            count,
            entries,
        },
        name,
    ))
}

enum CardResult {
    Signer(JpkiDocumentSigner),
    Signed(Vec<u8>),
}

impl BaseEditor {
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
        let name = self
            .current_file_name_str()
            .unwrap_or_else(|| "document.pdf".into());
        self.open_signing_target(SigningTarget::Pdf(source), name, window, cx);
    }

    pub(crate) fn open_ooxml_signing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(extension) = self.ooxml_signing_extension() else {
            return;
        };
        if self.is_dirty() {
            self.show_alert(
                text("file.ooxml-sign"),
                text("pdf-sign.office-save-first"),
                cx,
            );
            return;
        }
        let Some(source) = &self.source else {
            return;
        };
        if source.has_signature() {
            self.show_alert(
                text("file.ooxml-sign"),
                text("pdf-sign.office-already-signed"),
                cx,
            );
            return;
        }
        let package = Box::new(source.signature_package());
        let name = self
            .current_file_name_str()
            .unwrap_or_else(|| format!("document.{extension}"));
        self.open_signing_target(
            SigningTarget::Office { package, extension },
            name,
            window,
            cx,
        );
    }

    pub(crate) fn pick_zip_for_signing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pdf_signing.is_some() || crate::host::is_connected() {
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            filters: vec![
                gpui_kit::PathFilter {
                    label: text("file.zip-sign"),
                    extensions: vec!["zip".into()],
                },
                crate::open_filters::all_files_filter(),
            ],
            multiple: false,
            prompt: Some(text("file.zip-sign").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move { load_zip_for_signing(&path) })
                .await;
            let _ = this.update_in(cx, |editor, window, cx| match result {
                Ok((target, name)) => editor.open_signing_target(target, name, window, cx),
                Err(error) => editor.show_alert(text("file.zip-sign"), error.into(), cx),
            });
        })
        .detach();
    }

    fn open_signing_target(
        &mut self,
        target: SigningTarget,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pdf_signing.is_some() {
            return;
        }
        if self.dialog.active {
            self.close_dialog(window, cx);
        }
        self.pdf_signing = Some(PdfSigningDialog {
            target: Arc::new(target),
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
        if let SigningTarget::Zip { count, entries, .. } = state.target.as_ref() {
            body = body
                .child(chrome::panel_note(format(
                    "pdf-sign.zip-entries",
                    &[("count", count)],
                )))
                .children(
                    entries
                        .iter()
                        .map(|entry| div().text_sm().child(entry.clone())),
                );
        }
        let (label, handler): (&'static str, fn(&mut Self, &mut Window, &mut Context<Self>)) =
            if state.signed.is_some() {
                let notice = if matches!(state.target.as_ref(), SigningTarget::Zip { .. }) {
                    "pdf-sign.zip-signed"
                } else {
                    "pdf-sign.document-signed"
                };
                body = body.child(chrome::panel_note(text(notice)));
                let action = if matches!(state.target.as_ref(), SigningTarget::Zip { .. }) {
                    "pdf-sign.zip-save"
                } else {
                    "pdf-sign.save"
                };
                (action, Self::save_signed_document)
            } else if let Some(signer) = &state.signer {
                body = body
                    .child(
                        div()
                            .text_sm()
                            .child(format("pdf-sign.signer", &[("name", &signer.name)])),
                    )
                    .child(chrome::panel_note(text(state.target.disclosure_key())))
                    .child(div().text_sm().child(text("pdf-sign.pin")))
                    .child(
                        chrome::transient_text_field(&state.pin)
                            .full_width()
                            .disabled(state.busy),
                    );
                ("pdf-sign.sign-document", Self::run_document_signing)
            } else {
                body = body.child(chrome::panel_note(text("pdf-sign.review-document")));
                ("pdf-sign.read", Self::run_document_signing)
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
            text(state.target.title()),
            body.into_any_element(),
            chrome::action_bar()
                .action(primary)
                .action(chrome::dialog_cancel_definition(cx)),
        ))
    }

    fn run_document_signing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let target = state.target.clone();
        let active = state.active.clone();
        state.busy = true;
        state.error = None;
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let task_active = active.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    if signer.is_none()
                        && let SigningTarget::Pdf(source) = target.as_ref()
                    {
                        ibis_pdf::signing::check_cosigning_input(source)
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
                            (Some(signer), Some(pin)) => target
                                .sign(&signer, card, pin, check_active)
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

    fn save_signed_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let directory = self
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let Some(state) = self.pdf_signing.as_mut().filter(|state| !state.busy) else {
            return;
        };
        let Some(bytes) = state.signed.clone() else {
            return;
        };
        let active = state.active.clone();
        let extension = state.target.extension();
        let base = state.target.suggested_base(&state.name);
        #[cfg(not(target_os = "ios"))]
        let suggested = format!("{base}.{extension}");
        #[cfg(target_os = "ios")]
        let suggested = format!(
            "{base}-{}.{extension}",
            time::OffsetDateTime::now_utc().unix_timestamp()
        );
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
                                .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
                            {
                                return Err(format(
                                    "pdf-sign.output-extension",
                                    &[("extension", &extension)],
                                ));
                            }
                            crate::save::write_new(&path, &bytes)?;
                            #[cfg(target_os = "android")]
                            if matches!(
                                crate::working_copy::deliver(&path, &path),
                                crate::working_copy::Delivery::Failed(_)
                            ) {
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
                        editor.set_status(format("pdf-sign.copy-saved", &[("name", &name)]), cx);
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

#[cfg(test)]
mod tests {
    use super::SigningTarget;
    use crate::i18n::{Language, lookup_in};
    use std::sync::Arc;

    #[test]
    fn signing_disclosure_names_each_output_in_both_languages() {
        let office = ibis_ooxml::Package::open(
            &include_bytes!(
                "../../../test/fixtures/building-confirmation/confirm-application-template.docx"
            )[..],
        )
        .unwrap();
        let targets = [
            (
                SigningTarget::Office {
                    package: Box::new(office),
                    extension: "docx",
                },
                "The signed Office file",
                "署名済みOfficeファイルに",
            ),
            (
                SigningTarget::Pdf(Arc::from([])),
                "The signed PDF",
                "署名済みPDFに",
            ),
            (
                SigningTarget::Zip {
                    bytes: Arc::from([]),
                    count: 0,
                    entries: Vec::new(),
                },
                "The original ZIP is not changed. The separate signature file (.p7s)",
                "元のZIPは変更されません。別の署名ファイル（.p7s）に",
            ),
        ];
        for (target, en_prefix, ja_prefix) in targets {
            let key = target.disclosure_key();
            let en = lookup_in(Language::English, key).unwrap();
            let ja = lookup_in(Language::Japanese, key).unwrap();
            assert!(en.starts_with(en_prefix), "{key}: {en}");
            assert!(ja.starts_with(ja_prefix), "{key}: {ja}");
            assert!(
                en.contains("your name, address, date of birth and sex"),
                "{en}"
            );
            assert!(ja.contains("氏名・住所・生年月日・性別"), "{ja}");
            assert!(en.contains("Anyone who receives"), "{en}");
            assert!(ja.contains("受け取った人"), "{ja}");
        }
    }
}
