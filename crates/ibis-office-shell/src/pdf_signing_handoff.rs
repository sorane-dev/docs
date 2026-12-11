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
    target: Rc<HandoffTarget>,
    name: String,
    signed: Option<Vec<u8>>,
    session: Rc<()>,
    reading: bool,
    error: Option<String>,
}

enum HandoffTarget {
    Pdf(Arc<[u8]>),
    Office {
        package: Box<ibis_ooxml::Package>,
        extension: &'static str,
    },
    Zip(Arc<[u8]>),
}

impl HandoffTarget {
    fn title(&self) -> &'static str {
        match self {
            Self::Pdf(_) => "file.pdf-sign",
            Self::Office { .. } => "file.ooxml-sign",
            Self::Zip(_) => "file.zip-sign",
        }
    }

    fn extension(&self) -> &'static str {
        match self {
            Self::Pdf(_) => "pdf",
            Self::Office { extension, .. } => extension,
            Self::Zip(_) => "zip",
        }
    }

    fn mime(&self) -> &'static str {
        match self.extension() {
            "pdf" => "application/pdf",
            "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            _ => "application/zip",
        }
    }

    fn original(&self) -> Result<Vec<u8>, String> {
        match self {
            Self::Pdf(bytes) | Self::Zip(bytes) => Ok(bytes.to_vec()),
            Self::Office { package, .. } => package
                .save(Default::default())
                .map_err(|error| error.to_string()),
        }
    }

    fn verify(&self, candidate: Vec<u8>) -> Result<Vec<u8>, String> {
        let result = match self {
            Self::Pdf(original) => ibis_pdf::signing::verify_approval_copy(original, &candidate)
                .map(|()| candidate)
                .map_err(|error| error.to_string()),
            Self::Office { package, .. } => ibis_ooxml::Package::open(candidate)
                .and_then(|returned| {
                    ibis_ooxml::signing::verify_package_signature_copy(
                        (**package).clone(),
                        returned,
                    )
                })
                .map_err(|error| error.to_string()),
            Self::Zip(bytes) if candidate.len() <= 16 * 1024 => {
                ibis_pdf::signing::check_detached_cms(&candidate, [bytes, &[]])
                    .map(|()| candidate)
                    .map_err(|error| error.to_string())
            }
            Self::Zip(_) => Err(text("pdf-sign.handoff-document-mismatch").to_string()),
        };
        result.map_err(|_| text("pdf-sign.handoff-document-mismatch").to_string())
    }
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
        if let Err(error) = ibis_pdf::signing::check_cosigning_input(&source) {
            self.show_alert(text("file.pdf-sign"), error.to_string().into(), cx);
            return;
        }
        let name = self
            .current_file_name_str()
            .unwrap_or_else(|| "document.pdf".into());
        self.open_signing_handoff(HandoffTarget::Pdf(source), name, window, cx);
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
        self.open_signing_handoff(
            HandoffTarget::Office { package, extension },
            name,
            window,
            cx,
        );
    }

    pub(crate) fn pick_zip_for_signing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pdf_signing.is_some() || crate::host::is_connected() {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let result = match crate::web::pick_file().await {
                Ok(Some((name, bytes))) => {
                    let bytes: Arc<[u8]> = bytes.into();
                    if bytes.len() > MAX_INPUT_BYTES {
                        Err(text("pdf-sign.zip-too-large").to_string())
                    } else if !std::path::Path::new(&name)
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
                    {
                        Err(text("pdf-sign.zip-input").to_string())
                    } else {
                        ibis_ooxml::zip::Archive::new(bytes.clone())
                            .map(|_| Some((HandoffTarget::Zip(bytes), name)))
                            .map_err(|error| error.to_string())
                    }
                }
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            };
            let _ = this.update_in(cx, |editor, window, cx| match result {
                Ok(Some((target, name))) => editor.open_signing_handoff(target, name, window, cx),
                Err(error) => editor.show_alert(text("file.zip-sign"), error.into(), cx),
                Ok(None) => (),
            });
        })
        .detach();
    }

    fn open_signing_handoff(
        &mut self,
        target: HandoffTarget,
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
            target: Rc::new(target),
            name,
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
        let zip = matches!(state.target.as_ref(), HandoffTarget::Zip(_));
        if state.signed.is_some() {
            body = body.child(chrome::panel_note(text(if zip {
                "pdf-sign.zip-signed"
            } else {
                "pdf-sign.handoff-document-verified"
            })));
            actions = actions.action(
                ActionDefinition::new(
                    "pdf-sign-save",
                    text(if zip {
                        "pdf-sign.zip-save"
                    } else {
                        "pdf-sign.save"
                    }),
                    ActionButtonKind::Primary,
                )
                .on_click(cx.listener(|editor, _, window, cx| {
                    editor.download_signature_copy(true, window, cx)
                })),
            );
        } else {
            body = body
                .child(chrome::panel_note(text(if zip {
                    "pdf-sign.handoff-zip-help"
                } else {
                    "pdf-sign.handoff-document-help"
                })))
                .children(chrome::panel_message(state.error.as_deref().unwrap_or("")));
            actions = actions
                .action(
                    ActionDefinition::new(
                        "pdf-sign-original",
                        text("pdf-sign.handoff-original"),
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
                            if zip {
                                "pdf-sign.handoff-zip-pick"
                            } else {
                                "pdf-sign.handoff-pick"
                            }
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
            text(state.target.title()),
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
        let extension = state.target.extension();
        if !crate::host::export_allowed(extension) {
            return;
        }
        let stem = std::path::Path::new(&state.name)
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("document");
        let zip = matches!(state.target.as_ref(), HandoffTarget::Zip(_));
        let (name, mime, bytes) = if signed {
            let Some(bytes) = &state.signed else {
                return;
            };
            if zip {
                (
                    format!("{stem}.zip.p7s"),
                    "application/pkcs7-signature",
                    bytes.clone(),
                )
            } else {
                (
                    format!("{stem}-signed.{extension}"),
                    state.target.mime(),
                    bytes.clone(),
                )
            }
        } else {
            match state.target.original() {
                Ok(bytes) => (format!("{stem}.{extension}"), state.target.mime(), bytes),
                Err(error) => {
                    self.show_alert(text(state.target.title()), error.into(), cx);
                    return;
                }
            }
        };
        let _ = self.download_gated(
            name,
            mime.into(),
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
        let target = state.target.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = match crate::web::pick_file().await {
                Ok(Some((_, candidate))) if candidate.len() <= MAX_SIGNED_BYTES => {
                    target.verify(candidate).map(Some)
                }
                Ok(Some(_)) => Err(text("pdf-sign.handoff-document-mismatch").to_string()),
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
