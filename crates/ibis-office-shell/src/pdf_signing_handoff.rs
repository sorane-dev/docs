// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::*;

use crate::chrome::{self, ActionButtonKind, ActionDefinition, SidebarPanel};
use crate::editor::BaseEditor;
use crate::host::LocalSaveKind;
use crate::i18n::text;

pub(crate) const DIALOG_KEY: &str = "pdf_signing_dialog";
const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;
const MAX_SIGNED_BYTES: usize = MAX_INPUT_BYTES + 1024 * 1024;

pub(crate) struct PdfSigningDialog {
    source: Arc<[u8]>,
    name: String,
    signed: Option<Vec<u8>>,
    session: Rc<()>,
    reading: bool,
    error: Option<String>,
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
        if source.len() > MAX_INPUT_BYTES {
            self.show_alert(text("file.pdf-sign"), text("pdf-sign.too-large"), cx);
            return;
        }
        if let Err(error) = ibis_pdf::signing::check_signing_input(&source) {
            self.show_alert(text("file.pdf-sign"), error.to_string().into(), cx);
            return;
        }
        if self.dialog.active {
            self.close_dialog(window, cx);
        }
        self.pdf_signing = Some(PdfSigningDialog {
            source,
            name: self
                .current_file_name_str()
                .unwrap_or_else(|| "document.pdf".into()),
            signed: None,
            session: Rc::new(()),
            reading: false,
            error: None,
        });
        self.sidebar_open = true;
        cx.notify();
    }

    pub(crate) fn pdf_signing_panel(&self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let state = self.pdf_signing.as_ref()?;
        let mut body = chrome::panel_form().child(div().text_sm().child(state.name.clone()));
        let mut actions = chrome::action_bar();
        if state.signed.is_some() {
            body = body.child(chrome::panel_note(text("pdf-sign.handoff-verified")));
            actions = actions.action(
                ActionDefinition::new(
                    "pdf-sign-save",
                    text("pdf-sign.save"),
                    ActionButtonKind::Primary,
                )
                .on_click(cx.listener(|editor, _, window, cx| {
                    editor.download_signature_copy(true, window, cx)
                })),
            );
        } else {
            body = body
                .child(chrome::panel_note(text("pdf-sign.handoff-help")))
                .children(chrome::panel_message(state.error.as_deref().unwrap_or("")));
            actions = actions
                .action(
                    ActionDefinition::new(
                        "pdf-sign-original",
                        text("pdf-sign.handoff-download"),
                        ActionButtonKind::Normal,
                    )
                    .disabled(state.reading)
                    .on_click(cx.listener(|editor, _, window, cx| {
                        editor.download_signature_copy(false, window, cx)
                    })),
                )
                .action(
                    ActionDefinition::new(
                        "pdf-sign-returned",
                        text(if state.reading {
                            "pdf-sign.working"
                        } else {
                            "pdf-sign.handoff-pick"
                        }),
                        ActionButtonKind::Primary,
                    )
                    .disabled(state.reading)
                    .on_click(cx.listener(|editor, _, window, cx| {
                        editor.pick_signed_approval_copy(window, cx)
                    })),
                );
        }
        Some(SidebarPanel::with_footer(
            text("file.pdf-sign"),
            body.into_any_element(),
            actions.action(chrome::dialog_cancel_definition(cx)),
        ))
    }

    fn download_signature_copy(
        &mut self,
        signed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = &self.pdf_signing else {
            return;
        };
        if !crate::host::export_allowed("pdf") {
            return;
        }
        let stem = std::path::Path::new(&state.name)
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("document");
        let (name, bytes) = if signed {
            let Some(bytes) = &state.signed else {
                return;
            };
            (format!("{stem}-signed.pdf"), bytes.clone())
        } else {
            (format!("{stem}.pdf"), state.source.to_vec())
        };
        let _ = self.download_gated(
            name,
            "application/pdf".into(),
            bytes,
            LocalSaveKind::Export,
            None,
            window,
            cx,
        );
    }

    fn pick_signed_approval_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.pdf_signing.as_mut().filter(|state| !state.reading) else {
            return;
        };
        state.reading = true;
        state.error = None;
        let session = state.session.clone();
        let source = state.source.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = match crate::web::pick_file().await {
                Ok(Some((_, candidate))) if candidate.len() <= MAX_SIGNED_BYTES => {
                    ibis_pdf::signing::verify_approval_copy(&source, &candidate)
                        .map(|()| Some(candidate))
                        .map_err(|_| text("pdf-sign.handoff-mismatch").to_string())
                }
                Ok(Some(_)) => Err(text("pdf-sign.handoff-mismatch").to_string()),
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |editor, cx| {
                let Some(state) = editor
                    .pdf_signing
                    .as_mut()
                    .filter(|state| Rc::ptr_eq(&state.session, &session))
                else {
                    return;
                };
                state.reading = false;
                match result {
                    Ok(Some(bytes)) => state.signed = Some(bytes),
                    Ok(None) => {}
                    Err(error) => state.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
