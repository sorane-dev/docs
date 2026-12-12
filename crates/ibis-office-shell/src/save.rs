// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! ファイル > 保存 (⌘S) and 名前を付けて保存… (⌘⇧S).
//!
//! The file is written by `ibis_formats::Source::save`: the original file with
//! the edits made since it was opened written into it (see
//! `ibis-formats/src/save/mod.rs`). An edit the format cannot save yet is
//! reported in the status bar and nothing is written, so no edit is lost
//! silently. The file is written next to its destination and then moved
//! over it, so a failed save never leaves a half-written file.

use std::borrow::Cow;

use gpui_kit::*;
use ibis_doc_model::Presentation;

use crate::editor::BaseEditor;
use crate::actions::{Save, SaveAs};

/// What a refused save was asked as (`BaseEditor::refuse_as`): the words of the status differ.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RefusedWay {
    Save,
    Export,
    Copy,
    Print,
}

#[cfg(not(target_family = "wasm"))]
fn is_database_workbook_path(path: &std::path::Path) -> bool {
    // Match the desktop import path, without referring to desktop-only APIs on mobile.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    {
        path.extension().and_then(|ext| ext.to_str())
            .is_some_and(|ext| ibis_doc_model::query::is_db_workbook_extension(ext)
                || ibis_formats::mdbx::is_mdbx_extension(ext))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = path;
        false
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn check_database_workbook_output(original: Option<&std::path::Path>, path: &std::path::Path) -> Result<(), &'static str> {
    if original.filter(|p| is_database_workbook_path(p))
        .is_some_and(|p| same_file(p, path) || is_database_workbook_path(path))
    {
        return Err("file.database-workbook-save-as");
    }
    Ok(())
}

impl BaseEditor {
    /// Prepare a same-file CSV save only when the source and tracked sheet
    /// are still the ones that were opened or last saved.
    #[cfg(not(target_family = "wasm"))]
    fn tracked_csv_bytes(&self, path: &std::path::Path) -> Result<Vec<u8>, String> {
        if self.is_csv_streaming { return Err(crate::i18n::text("file.csv-loading-blocked").to_string()); }
        let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if metadata.file_type().is_symlink() { return Err(crate::i18n::text("file.csv-error.symlink").to_string()); }
        if !metadata.is_file() { return Err(crate::i18n::text("file.csv-error.not-regular-file").to_string()); }
        if metadata.permissions().readonly() {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).to_string());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() > 1 { return Err(crate::i18n::text("file.csv-error.hardlink").to_string()); }
        }
        let format = self.current_csv_format.ok_or_else(|| crate::i18n::text("file.csv-error.missing-format").to_string())?;
        let original = self.current_csv_original.as_deref().ok_or_else(|| crate::i18n::text("file.csv-error.missing-data").to_string())?;
        let slide = self.current_csv_slide.ok_or_else(|| crate::i18n::text("file.csv-error.missing-sheet").to_string())?;
        if self.current_slide != slide { return Err(crate::i18n::text("file.csv-error.wrong-sheet").to_string()); }
        let disk = std::fs::read(path).map_err(|e| e.to_string())?;
        ibis_formats::csv::rewrite_tracked_csv_checked(original, &disk, format, &self.document, slide)
            .map_err(|e| crate::i18n::text(e.i18n_key()).to_string())
    }
    /// Confirm before saving changes to a package with signatures, including
    /// when signature discovery is malformed or unsupported. A cancelled
    /// confirmation neither writes nor runs the caller's continuation.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn confirm_signature_output(&mut self, way: RefusedWay, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        let is_output = matches!(way, RefusedWay::Copy | RefusedWay::Export);
        let signature_state = (self.is_dirty() || is_output).then(|| self.source.as_ref().map(|source| source.has_package_signatures())).flatten();
        let message = match (signature_state, is_output) {
            (Some(Ok(true)), false) => "file.signature-save.message",
            (Some(Err(_)), false) => "file.signature-save.unknown",
            (Some(Ok(true)), true) => "file.signature-output.message",
            (Some(Err(_)), true) => "file.signature-output.unknown",
            _ => { then(self, window, cx); return; }
        };
        let handle = window.window_handle();
        let editor = cx.entity().downgrade();
        let action = std::rc::Rc::new(std::cell::RefCell::new(Some(then)));
        self.ask(crate::i18n::text("file.signature-save.title"), crate::i18n::text(message),
            std::rc::Rc::new(move |_, cx| {
                let Some(then) = action.borrow_mut().take() else { return };
                let editor = editor.clone();
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        let _ = editor.update(cx, |this, cx| then(this, window, cx));
                    });
                });
            }), cx);
    }
    /// A copy made while viewing Standard encryption must stay password-protected.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn check_standard_copy_format(&self, path: &std::path::Path) -> Result<(), String> {
        if !self.standard_read_only { return Ok(()); }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let valid = if self.is_document() {
            matches!(ext.as_str(), "docx" | "docm" | "dotx" | "dotm")
        } else if self.is_workbook() {
            matches!(ext.as_str(), "xlsx" | "xlsm" | "xltx" | "xltm")
        } else {
            matches!(ext.as_str(), "pptx" | "pptm" | "ppsx" | "ppsm" | "potx" | "potm")
        };
        if valid { Ok(()) } else { Err(crate::i18n::text("file.standard-copy-format").to_string()) }
    }

    pub fn check_standard_output(&self, path: &std::path::Path) -> std::io::Result<()> {
        if self.is_csv_streaming {
            return Err(std::io::Error::other(crate::i18n::text("file.csv-loading-blocked").to_string()));
        }
        #[cfg(not(target_family = "wasm"))]
        if self.standard_source_path.as_deref().is_some_and(|original| same_file(original, path)) {
            return Err(std::io::Error::other(crate::i18n::text("file.standard-source-protected").to_string()));
        }
        #[cfg(not(target_family = "wasm"))]
        if self.current_csv_format.is_some() && self.path.as_deref().is_some_and(|original| same_file(original, path)) {
            return Err(std::io::Error::other(crate::i18n::text("file.csv-error.export-original").to_string()));
        }
        #[cfg(not(target_family = "wasm"))]
        check_database_workbook_output(self.path.as_deref(), path)
            .map_err(|key| std::io::Error::other(crate::i18n::text(key).to_string()))?;
        let _ = path;
        Ok(())
    }
    /// What is typed and not yet entered (a workbook's cell being edited, `FormatEditor::enter_pending_edit`) is entered, then the
    /// shell's own edit (a shape's text) is finished: what a save, a copy or an export that follows writes or shows is the document
    /// as it is now. Every way out of the window that writes the document starts here (⌘S used only `commit_edit`: the cell stayed
    /// open and was not in the saved file).
    pub(crate) fn commit_pending_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // K0140: what the input method is composing goes in before the file is written.
        self.commit_composition(window, cx);
        crate::format::with_format!(self, enter_pending_edit(self, cx));
        self.commit_edit(window, cx);
        // Every page is as it is shown (a workbook's sheets whose rows opening left for later, #418).
        self.confirm_rows(None);
    }

    /// The model the file is written from: the open one, or the screen's copy of it with what it keeps outside the
    /// model put in (`FormatEditor::model_for_save`).
    pub(crate) fn presentation_for_save(&self) -> Cow<'_, Presentation> {
        crate::format::with_format!(self, model_for_save(self))
    }

    /// Use the source editor's text for native source-format saves.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn source_bytes_to_save(
        &self,
        name: &str,
        source: &ibis_formats::Source,
    ) -> Option<Result<crate::format::FileBytes, String>> {
        use ibis_formats::save_format::{SaveFormat, choose};
        match choose(self.save_facts(), name).ok()? {
            SaveFormat::Lawtext | SaveFormat::LawXml | SaveFormat::Markdown => {
                crate::format::with_format!(self, source_bytes_for_name(self, name, source))
            }
            _ => None,
        }
    }

    /// The format refuses a save for now (a presentation's master view is closed first): told in the status bar, before any
    /// dialog asks where to save (the master view's page is a file of its own with no path, so ⌘S would ask a name first and
    /// refuse only after it). True when refused.
    pub fn refuse_save(&mut self, cx: &mut Context<Self>) -> bool {
        self.refuse_as(RefusedWay::Save, cx)
    }

    /// `refuse_save`, told in the words of what was asked for (saving, exporting, saving a copy, printing).
    pub fn refuse_as(&mut self, way: RefusedWay, cx: &mut Context<Self>) -> bool {
        // The file is being written (K0200): one save at a time; this one goes on, and nothing more is asked.
        if self.saving.is_some() {
            return true;
        }
        let refusal = if self.structured_preview {
            Some(crate::i18n::text("structured-preview.read-only").to_string())
        } else if self.is_csv_streaming {
            Some(crate::i18n::text("file.csv-loading-blocked").to_string())
        } else {
            crate::format::with_format!(self, save_refused(self))
        };
        match refusal {
            Some(why) => {
                let key = match way {
                    RefusedWay::Save => "file.save-failed",
                    RefusedWay::Export => "file.export-failed",
                    RefusedWay::Copy => "file.copy-failed",
                    RefusedWay::Print => "file.print-failed",
                };
                if way == RefusedWay::Print {
                    self.status = Some(crate::i18n::format(key, &[("error", &why)]).into());
                    cx.notify();
                } else {
                    self.tell_save_failure(&why, cx);
                }
                true
            }
            None => false,
        }
    }

    /// An extension this route cannot write with matching contents.
    pub(crate) fn unwritten_extension(extension: &str, host: bool) -> Option<String> {
        let extension = extension.to_ascii_lowercase();
        let older = matches!(extension.as_str(), "doc" | "dot" | "xls" | "xlt" | "ppt" | "pps" | "pot");
        let opendocument = matches!(extension.as_str(), "odt" | "ott" | "ods" | "ots" | "odp" | "otp");
        (older || (host && opendocument)).then_some(extension)
    }

    /// What is known of this document for the choice of what is written under a name (`ibis_formats::save_format::choose`, the one choice of every save).
    pub fn save_facts(&self) -> ibis_formats::save_format::SaveFacts {
        ibis_formats::save_format::SaveFacts {
            kind: ibis_formats::Kind::of(self.presentation()),
            marp: self.presentation().marp.is_some()
                || self.source.as_ref().is_some_and(|s| s.is_generated_from_markdown()),
            law: self.has_law_source(),
        }
    }

    /// The sheet shown (what a workbook written as .csv or .tsv is).
    pub fn save_sheet(&self) -> usize {
        self.presentation().slide_index(self.current_slide).unwrap_or(0)
    }

    /// A document opened as a statute (法令: .lawtext, .law.txt, the 法令標準 XML, or a body that begins with 法令番号): it can be saved as Lawtext and as 法令標準 XML.
    pub(crate) fn has_law_source(&self) -> bool {
        if self.loading {
            return false;
        }
        let path = self.file_path();
        // The file's name: its path on the desktop, the name the host gave it in the browser.
        let name = path.as_deref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).or_else(|| self.file_name.as_ref().map(|n| n.to_string()));
        ibis_formats::save_format::is_law_document(self.presentation(), name.as_deref())
    }
}

impl BaseEditor {
    /// The bytes of this document under `name`, as every save makes them (`ibis_doc_service::save_bytes`): an export of the window that writes a named file (the sheet as
    /// .csv, the workbook as .ods or .xls) writes what its name says.
    pub fn bytes_named(&self, name: &str) -> Result<ibis_doc_service::save_bytes::SavedBytes, String> {
        let source = self.source.clone();
        let model = self.presentation_for_save();
        let request = ibis_doc_service::save_bytes::SaveRequest { model: &model, source: source.as_deref(), name, facts: self.save_facts(), sheet: self.save_sheet(), copy: false };
        ibis_doc_service::save_bytes::bytes(&request).map_err(save_error_text)
    }

    /// What a write on another thread (K0200) makes under the name of `path`: a copy of what the bytes are made from.
    pub(crate) fn named_save_job(&self, path: &std::path::Path) -> NamedSaveJob {
        NamedSaveJob {
            model: self.presentation_for_save().into_owned(),
            source: self.source.clone(),
            name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            facts: self.save_facts(),
            sheet: self.save_sheet(),
        }
    }
}

/// The bytes of a named file made on another thread (`BaseEditor::named_save_job`).
pub(crate) struct NamedSaveJob {
    model: Presentation,
    source: Option<std::sync::Arc<ibis_formats::Source>>,
    name: String,
    facts: ibis_formats::save_format::SaveFacts,
    sheet: usize,
}

impl NamedSaveJob {
    pub(crate) fn bytes(&self) -> Result<Vec<u8>, String> {
        let request = ibis_doc_service::save_bytes::SaveRequest { model: &self.model, source: self.source.as_deref(), name: &self.name, facts: self.facts, sheet: self.sheet, copy: false };
        ibis_doc_service::save_bytes::bytes(&request).map(|saved| saved.bytes).map_err(save_error_text)
    }
}

/// The words of a save that made nothing (`ibis_doc_service::save_bytes::SaveError`): the name says a format this document is not written as, or the writer failed.
pub(crate) fn save_error_text(error: ibis_doc_service::save_bytes::SaveError) -> String {
    use ibis_doc_service::save_bytes::SaveError;
    match error {
        SaveError::Refused(refusal) => match refusal.message_key() {
            (key, Some(ext)) => crate::i18n::format(key, &[("ext", &ext)]),
            (key, None) => crate::i18n::text(key).to_string(),
        },
        SaveError::Failed(why) => why,
    }
}

impl BaseEditor {

/// Goes on to `go` (the save under `path`) at once; or, when the file written under `path` does not keep something the document has (`FormatEditor::save_loss`: a document saved as .odt), asks
    /// first, once for the document, and goes on to `go` after 続ける (キャンセル drops the save), as Office's compatibility check does.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn after_save_loss_confirmed(&mut self, path: std::path::PathBuf, window: &mut Window, cx: &mut Context<Self>, go: Box<dyn FnOnce(&mut Self, &mut Window, &mut Context<Self>)>) {
        use std::rc::Rc;
        let list = if self.save_loss_acknowledged { None } else { crate::format::with_format!(self, save_loss(self, &path)) };
        let Some(list) = list else { return go(self, window, cx) };
        let handle = window.window_handle();
        let go = Rc::new(std::cell::RefCell::new(Some(go)));
        self.ask_with_buttons(
            crate::i18n::text("shell.save-loss.title"),
            crate::i18n::format("shell.save-loss.message", &[("ext", &path.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default()), ("list", &list)]).into(),
            crate::i18n::text("shell.save-loss.continue"),
            crate::i18n::text("_shell.cancel"),
            Rc::new(move |this: &mut Self, cx: &mut Context<Self>| {
                this.save_loss_acknowledged = true;
                let go = go.clone();
                // The answer has no window; the save goes on in the window it was asked in.
                cx.spawn(async move |this, cx| {
                    cx.update_window(handle, |_, window, cx| {
                        this.update(cx, |this, cx| {
                            if let Some(go) = go.borrow_mut().take() {
                                go(this, window, cx);
                            }
                        })
                        .ok();
                    })
                    .ok();
                })
                .detach();
            }),
            cx,
        );
    }

    /// ⌘S: save to the file it was opened from (or ask where, for a file
    /// that has no path yet).
    // limit-ok: not recursion: the match is the word in a comment
    pub fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_foreign_read_only() {
            self.set_status(self.foreign_read_only_message().to_string(), cx);
            return;
        }
        self.commit_pending_edit(window, cx);
        if self.refuse_save(cx) {
            return;
        }
        // A signed file that was edited: asked first (キャンセル stops here; OK comes back).
        if crate::host::is_connected() && self.confirm_signature_loss(crate::signature::SignatureWay::Save, window, cx, |this, window, cx| this.save(&Save, window, cx)) {
            return;
        }
        // A host that keeps the file takes the save (`saveFile`, or the file window for a document that is not its own).
        if self.host_save(crate::host::SaveTrigger::User, window, cx, &mut None) {
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        self.confirm_signature_output(RefusedWay::Save, window, cx, |this, window, cx| {
            if this.path.as_deref().is_some_and(is_database_workbook_path) {
                this.save_as_then_confirmed(window, cx, |_, _, _| {});
                return;
            }
            // A file opened read-only for its password to modify, or with the read-only attribute, is not written over: 名前を付けて保存 (as Office does).
            match this.path.clone().filter(|_| this.can_overwrite_own_file()) {
                Some(path) => this.after_save_loss_confirmed(path.clone(), window, cx, Box::new(move |this, window, cx| {
                    this.save_to_then(path, window, cx, |this, result, _, cx| this.report_save(result, cx));
                })),
                None => this.save_as(&SaveAs, window, cx),
            }
        });
        #[cfg(target_family = "wasm")]
        self.save_web(false, window, cx, Box::new(|_, _, _| {}));
    }

    /// ⌘⇧S: ask where, and save there.
    pub fn save_as(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        self.save_as_then(window, cx, |_, _, _| {});
    }

    /// ⌘⇧S, and then, once the file is written, `then`. A cancelled or failed save does not go on to `then`.
    pub(crate) fn save_as_then(&mut self, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        if self.is_foreign_read_only() {
            self.set_status(self.foreign_read_only_message().to_string(), cx);
            return;
        }
        self.commit_pending_edit(window, cx);
        if self.refuse_save(cx) {
            return;
        }
        // A host that keeps the files: the file window asks where (in its storage), and the bytes go to `saveFileAs`.
        if crate::host::capabilities().list_folder && crate::host::capabilities().save_file_as {
            // A signed file that was edited: asked first; `then` goes on after the answer OK and the save.
            let then = std::rc::Rc::new(std::cell::RefCell::new(Some(then)));
            let later = then.clone();
            if crate::host::is_connected() && self.confirm_signature_loss(crate::signature::SignatureWay::Save, window, cx, move |this, window, cx| {
                if let Some(then) = later.borrow_mut().take() {
                    this.save_as_then(window, cx, then);
                }
            }) {
                return;
            }
            let Some(then) = then.borrow_mut().take() else { return };

                self.open_host_file_dialog(crate::host_file_dialog::Mode::SaveAs, Some(Box::new(then)), window, cx);
                return;
        }
        #[cfg(not(target_family = "wasm"))]
        { self.confirm_signature_output(RefusedWay::Save, window, cx, move |this, window, cx| this.save_as_then_confirmed(window, cx, then)); }
        #[cfg(target_family = "wasm")]
        self.save_web(true, window, cx, Box::new(then));
    }

    #[cfg(target_family = "wasm")]
    fn save_web(&mut self, save_as: bool, window: &mut Window, cx: &mut Context<Self>, then: Box<dyn FnOnce(&mut Self, &mut Window, &mut Context<Self>)>) {
        if self.structured_preview {
            self.set_status(crate::i18n::text("structured-preview.read-only").to_string(), cx);
            return;
        }
        if self.web.local_file_saving { return; }
        let save_as = save_as || self.web.requires_new_xlsx
            || self.structured_source.as_ref().is_some_and(|source|
                source.document_preview.is_some()
                    && source.active_mode == crate::structured_code_view::StructuredViewMode::Table);
        let handle = self.web.local_file_handle.clone();
        if !save_as && self.current_csv_format.is_some() && !handle.is_undefined() && !handle.is_null() {
            self.save_web_tracked_csv(handle, window, cx, then);
            return;
        }
        let name = self.file_name.clone().map(|n| n.to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| "document".to_string());
        let mime = crate::web::mime_for_file_name(&name).to_string();
        let bytes = match self.host_bytes(window, cx) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.set_status(crate::i18n::format("file.save-failed", &[("error", &error)]), cx);
                return;
            }
        };
        let csv = self.host_text_format(Some(&name)).map(|format| (format, self.current_slide));
        let file_id = self.file_id;
        let revision = self.document.revision();
        self.web.local_file_saving = true;
        cx.spawn_in(window, async move |this, cx| {
            let result = crate::web::save_local(&name, &mime, &bytes, save_as, &handle).await;
            this.update_in(cx, |this, window, cx| {
                if this.file_id != file_id { return; }
                this.web.local_file_saving = false;
                match result {
                    Ok(Some((saved_name, saved_handle))) => {
                        let same_revision = this.document.revision() == revision;
                        this.web.local_file_handle = saved_handle;
                        if let Some((csv, slide)) = csv {
                            let writable = !this.web.local_file_handle.is_undefined() && !this.web.local_file_handle.is_null();
                            this.current_csv_format = None;
                            this.current_csv_original = None;
                            this.current_csv_slide = None;
                            if writable && same_revision && let Ok((text, encoding)) = ibis_formats::csv::decode_with_choice(&bytes, ibis_formats::csv::TextEncoding::Auto) {
                                let delimiter = if csv == "tsv" { '\t' } else { ',' };
                                this.current_csv_format = Some(ibis_formats::csv::original_csv_format(&text, encoding, delimiter));
                                this.current_csv_original = Some(bytes.into());
                                this.current_csv_slide = Some(slide);
                                this.document.begin_csv_edit_tracking();
                            }
                        }
                        if !saved_name.is_empty() {
                            this.file_name = Some(saved_name.into());
                        }
                        this.image_provenance = None;
                        if !same_revision { return; }
                        this.document.mark_clean();
                        this.is_recovered = false;
                        this.cleanup_active_autorecover_file();
                        this.set_status(crate::i18n::text("_shell.saved").to_string(), cx);
                        then(this, window, cx);
                    }
                    Ok(None) => {}
                    Err(error) => this.set_status(crate::i18n::format("file.save-failed", &[("error", &error)]), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    #[cfg(target_family = "wasm")]
    fn save_web_tracked_csv(&mut self, handle: wasm_bindgen::JsValue, window: &mut Window, cx: &mut Context<Self>, then: Box<dyn FnOnce(&mut Self, &mut Window, &mut Context<Self>)>) {
        let (Some(original), Some(format), Some(slide)) =
            (self.current_csv_original.clone(), self.current_csv_format, self.current_csv_slide)
        else {
            self.set_status(crate::i18n::text("file.csv-error.missing-data").to_string(), cx);
            return;
        };
        if self.current_slide != slide {
            self.set_status(crate::i18n::text("file.csv-error.wrong-sheet").to_string(), cx);
            return;
        }
        let bytes = match ibis_formats::csv::rewrite_tracked_csv_checked(&original, &original, format, &self.document, slide) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.set_status(crate::i18n::text(error.i18n_key()).to_string(), cx);
                return;
            }
        };
        self.web.local_file_saving = true;
        let file_id = self.file_id;
        let revision = self.document.revision();
        cx.spawn_in(window, async move |this, cx| {
            let result = crate::web::save_tracked_csv(&handle, &original, &bytes).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.file_id != file_id { return; }
                this.web.local_file_saving = false;
                match result {
                    Ok(()) if this.document.revision() == revision => {
                        this.current_csv_original = Some(bytes.into());
                        this.document.begin_csv_edit_tracking();
                        this.document.mark_clean();
                        this.is_recovered = false;
                        this.cleanup_active_autorecover_file();
                        this.set_status(crate::i18n::text("_shell.saved").to_string(), cx);
                        then(this, window, cx);
                    }
                    // Keep the later edits and the old journal. The next same-file
                    // save will detect the changed baseline and can be saved as a copy.
                    Ok(()) => this.set_status(crate::i18n::text("file.csv-error.external-change").to_string(), cx),
                    Err(error) => this.set_status(crate::i18n::format("file.save-failed", &[("error", &error)]), cx),
                }
            });
        }).detach();
    }

    #[cfg(not(target_family = "wasm"))]
    fn save_as_then_confirmed(&mut self, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        if self.source.is_none() {
            self.status = Some(crate::i18n::text("_shell.saving-new-documents-is-not-yet-supported").into());
            return cx.notify();
        }
        #[cfg(all(feature = "scenarios", any(target_os = "macos", target_os = "linux", windows)))]
        if crate::scenario::button_probe::save_as_caught() {
            return;
        }
        {
            let directory = self.save_dialog_folder();
            let name = self.save_dialog_name();
            let picked = prompt_new_path(cx, &directory, Some(&name), &self.save_formats());
            cx.spawn_in(window, async move |this, cx| {
                // The dialog failing to open is told in a message box (not taken for a cancel).
                let path = match picked.await {
                    Ok(Ok(Some(path))) => path,
                    Ok(Err(error)) => {
                        this.update(cx, |this, cx| this.tell_save_failure(&error.to_string(), cx)).ok();
                        return;
                    }
                    _ => return,
                };
                this.update_in(cx, |this, window, cx| {
                    let remembered = path.clone();
                    this.after_save_loss_confirmed(path.clone(), window, cx, Box::new(move |this, window, cx| {
                        this.save_to_then(path, window, cx, move |this, result, window, cx| {
                            let saved = result.is_ok();
                            if saved {
                                crate::save_location::remember_save_folder(&remembered);
                            }
                            this.report_save(result, cx);
                            if saved {
                                then(this, window, cx);
                            }
                        });
                    }));
                })
                .ok();
            })
            .detach();
        }
    }

    /// Save (as ⌘S, asking where for a file that has no path yet) and then, once the file is written, `then` (the
    /// save confirmation's 保存: close afterwards). A cancelled or failed save does not go on to `then`. What is being
    /// typed in a cell is put in first, so it is saved too.
    pub fn save_then(&mut self, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        if self.is_foreign_read_only() {
            self.set_status(self.foreign_read_only_message().to_string(), cx);
            return;
        }
        self.commit_pending_edit(window, cx);
        if self.refuse_save(cx) {
            return;
        }
        // A signed file that was edited: asked first; `then` goes on after the answer OK and the save.
        let then = std::rc::Rc::new(std::cell::RefCell::new(Some(then)));
        let later = then.clone();
        if crate::host::is_connected() && self.confirm_signature_loss(crate::signature::SignatureWay::Save, window, cx, move |this, window, cx| {
            if let Some(then) = later.borrow_mut().take() {
                this.save_then(window, cx, then);
            }
        }) {
            return;
        }
        let Some(then) = then.borrow_mut().take() else { return };
        // A host that keeps the file: `saveFile` (or the file window), and `then` once it accepted.
        let mut then: Option<Box<dyn FnOnce(&mut Self, &mut Window, &mut Context<Self>)>> = Some(Box::new(then));
        if self.host_save(crate::host::SaveTrigger::User, window, cx, &mut then) {
            return;
        }
        let then = then.take().expect("kept when the host did not take the save");
        #[cfg(not(target_family = "wasm"))]
        { self.confirm_signature_output(RefusedWay::Save, window, cx, move |this, window, cx| this.save_then_confirmed(window, cx, then)); }
        #[cfg(target_family = "wasm")]
        self.save_web(false, window, cx, then);
    }

    #[cfg(not(target_family = "wasm"))]
    fn save_then_confirmed(&mut self, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        if self.path.as_deref().is_some_and(is_database_workbook_path) {
            self.save_as_then_confirmed(window, cx, then);
            return;
        }
        {
            if let Some(path) = self.path.clone().filter(|_| self.can_overwrite_own_file() && !self.standard_read_only) {
                self.after_save_loss_confirmed(path.clone(), window, cx, Box::new(move |this, window, cx| {
                    this.save_to_then(path, window, cx, move |this, result, window, cx| {
                        let saved = result.is_ok();
                        this.report_save(result, cx);
                        if saved {
                            then(this, window, cx);
                        }
                    });
                }));
                return;
            }
            if self.source.is_none() {
                self.status = Some(crate::i18n::text("_shell.saving-new-documents-is-not-yet-supported").into());
                return cx.notify();
            }
            let directory = self.new_file_save_folder();
            let name = self.save_dialog_name();
            let picked = prompt_new_path(cx, &directory, Some(&name), &self.save_formats());
            cx.spawn_in(window, async move |this, cx| {
                // The dialog failing to open is told in a message box (not taken for a cancel).
                let path = match picked.await {
                    Ok(Ok(Some(path))) => path,
                    Ok(Err(error)) => {
                        this.update(cx, |this, cx| this.tell_save_failure(&error.to_string(), cx)).ok();
                        return;
                    }
                    _ => return,
                };
                this.update_in(cx, |this, window, cx| {
                    let remembered = path.clone();
                    this.after_save_loss_confirmed(path.clone(), window, cx, Box::new(move |this, window, cx| {
                        this.save_to_then(path, window, cx, move |this, result, window, cx| {
                            let saved = result.is_ok();
                            if saved {
                                crate::save_location::remember_save_folder(&remembered);
                            }
                            this.report_save(result, cx);
                            if saved {
                                then(this, window, cx);
                            }
                        });
                    }));
                })
                .ok();
            })
            .detach();
        }
    }

    /// The folder 名前を付けて保存 opens in: the file's own folder, or (a new file) `new_file_save_folder`.
    #[cfg(not(target_family = "wasm"))]
    pub fn save_dialog_folder(&self) -> std::path::PathBuf {
        self.path.as_deref().and_then(|p| p.parent()).map(std::path::Path::to_path_buf).unwrap_or_else(|| self.new_file_save_folder())
    }

    /// The folder the save dialog opens in for a file with no folder: the one a workbook's setting names (ツール > 設定,
    /// the user's own choice), else the folder saved to last, else the OS's documents folder (`save_location.rs`).
    #[cfg(not(target_family = "wasm"))]
    // limit-ok: not a call of itself: the macro hands the call to the open document's format (a different function of the same name)
    pub fn new_file_save_folder(&self) -> std::path::PathBuf {
        if let Some(custom) = crate::format::with_format!(self, new_file_save_folder(self)) {
            return custom;
        }
        crate::save_location::default_save_folder()
    }

    /// The formats the save dialog offers for the kind of the open file (the pop-up of the dialog; a name typed with another
    /// extension is kept). Each is one `save_to` writes by its extension.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn save_formats(&self) -> Vec<SaveFormat> {
        use crate::i18n::text;
        let format = |label: &str, extensions: &[&str]| SaveFormat { label: text(label), extensions: extensions.iter().map(|e| e.to_string()).collect() };
        if self.visio_draft {
            return vec![format("file.save-format.vsdx", &["vsdx"])];
        }
        if self.standard_read_only {
            return if self.is_workbook() {
                vec![format("file.save-format.xlsx", &["xlsx", "xlsm", "xltx", "xltm"])]
            } else if self.is_presentation() {
                vec![format("file.save-format.pptx", &["pptx", "pptm", "ppsx", "ppsm", "potx", "potm"])]
            } else {
                vec![format("file.save-format.docx", &["docx", "docm", "dotx", "dotm"])]
            };
        }
        let mut formats: Vec<SaveFormat> = self.format_info().save_formats.iter().map(|(label, extension)| SaveFormat { label: text(label), extensions: vec![extension.to_string()] }).collect();
        if self.kind() == ibis_formats::Kind::Document && self.is_markdown_path()
            && let Some(index) = formats.iter().position(|format| format.extensions.iter().any(|extension| extension == "md"))
        {
            let markdown = formats.remove(index);
            formats.insert(0, markdown);
        }
        // A document opened as a statute (法令: .lawtext, .law.txt, .xml in the 法令標準 XML, or a body that begins with 法令番号) can also be saved as Lawtext and as
        // 法令標準 XML (`ibis_doc_service::save_bytes` writes both by their extensions).
        if self.has_law_source() {
            formats.push(SaveFormat { label: text("file.save-format.lawtext"), extensions: vec!["lawtext".to_string()] });
            formats.push(SaveFormat { label: text("file.save-format.lawxml"), extensions: vec!["xml".to_string()] });
        }
        // A Marp deck can be saved as its Markdown again (GitHub #404).
        if self.presentation().marp.is_some() {
            formats.push(SaveFormat { label: text("file.save-format.md"), extensions: vec!["md".to_string()] });
        }
        formats
    }

    /// Save to `path`, and make it the file's path. All on this thread (the tests, the command line): the windows' saves are
    /// `save_to_then`, which writes on another thread and shows the box meanwhile.
    #[cfg(not(target_family = "wasm"))]
    pub fn save_to(&mut self, path: std::path::PathBuf, window: &mut Window) -> Result<(), String> {
        // Every sheet is fitted before the file is made, and before the step the saved file is marked at (#418).
        self.confirm_rows(None);
        let serial = self.document.change_serial();
        // Reported to this window's progress as a window's save is (nothing shows it: no box).
        self.progress.begin_save();
        if let Some(res) = self.try_save_database(&path, window) {
            self.progress.end();
            return res;
        }
        let written = self.prepare_save(&path).and_then(|job| self.progress.clone().run(|| job.run()));
        self.progress.end();
        self.finish_save(path, written?, serial, window);
        Ok(())
    }

    /// Save to `path` as `save_to` does, the file made and written on another thread while the window shows the box of the
    /// opening with this window's progress (K0200 R1, R10, R12); then `then` with the result, on the window's thread.
    #[cfg(not(target_family = "wasm"))]
    pub fn save_to_then(&mut self, path: std::path::PathBuf, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, Result<(), String>, &mut Window, &mut Context<Self>) + 'static) {
        self.confirm_rows(None);
        let serial = self.document.change_serial();
        // What is made on this thread (a format's own bytes) is the first half of the save too.
        self.progress.begin_save();
        if let Some(res) = self.try_save_database(&path, window) {
            self.progress.end();
            return then(self, res, window, cx);
        }
        let job = match self.prepare_save(&path) {
            Ok(job) => job,
            Err(error) => {
                self.progress.end();
                return then(self, Err(error), window, cx);
            }
        };
        let label = busy_label("file.saving-progress", &path);
        self.write_in_background(label, move || job.run(), window, cx, move |this, result, window, cx| {
            let result = result.map(|written| this.finish_save(path, written, serial, window));
            then(this, result, window, cx);
        });
    }

    /// Run `work` (the making and writing of a file, with nothing of the window in it) on another thread, the box saying `label`
    /// over the window with this window's progress meanwhile (K0200: every save and export of a window goes this way), then `then`
    /// with what it gave, on the window's thread, the box gone.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn write_in_background<T: Send + 'static>(
        &mut self,
        label: SharedString,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<T, String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.begin_busy(label, window, cx);
        let progress = self.progress.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move { progress.run(work) }).await;
            this.update_in(cx, |this, window, cx| {
                this.end_busy(cx);
                then(this, result, window, cx);
            })
            .ok();
        })
        .detach();
    }

    #[cfg(not(target_family = "wasm"))]
    fn try_save_database(&mut self, path: &std::path::Path, window: &mut Window) -> Option<Result<(), String>> {
        let saving_original = self.path.as_deref().is_some_and(|old| same_file(old, path));
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        let access_export = self.path.as_deref().filter(|source| {
            !saving_original
                && ibis_doc_model::query::is_jet_extension(source)
                && path.extension().and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ibis_doc_model::query::is_sqlite_extension(ext)
                        || (ibis_formats::mdbx::is_mdbx_extension(ext)
                            && std::fs::symlink_metadata(path).is_err()))
        });
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        let access_export: Option<&std::path::Path> = None;
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        let mdbx_export = self.path.as_deref().filter(|source| {
            !saving_original
                && source.extension().and_then(|ext| ext.to_str())
                    .is_some_and(ibis_formats::mdbx::is_mdbx_extension)
                && path.extension().and_then(|ext| ext.to_str())
                    .is_some_and(ibis_doc_model::query::is_sqlite_extension)
        });
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        let mdbx_export: Option<&std::path::Path> = None;

        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        if let Some(ext) = path.extension().and_then(|e| e.to_str())
            && ibis_formats::mdbx::is_mdbx_extension(ext)
        {
            let access_src = access_export;
            let report = match ibis_formats::mdbx::save_workbook_to_mdbx(
                path,
                &self.presentation_for_save(),
                access_src,
            ) {
                Ok(r) => r,
                Err(e) => return Some(Err(e)),
            };
            let note = if let Some(sync) = report.get("sync") {
                let ins = sync.get("total_inserted").and_then(|v| v.as_u64()).unwrap_or(0);
                let upd = sync.get("total_updated").and_then(|v| v.as_u64()).unwrap_or(0);
                let del = sync.get("total_deleted").and_then(|v| v.as_u64()).unwrap_or(0);
                format!(".mdbx に保存しました（追加 {ins}, 更新 {upd}, 削除 {del}）")
            } else {
                ".mdbx パッケージとして保存しました".to_string()
            };
            self.save_note = Some(note.into());
            let name: SharedString = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into();
            if self.manages_window_title() {
                window.set_window_title(&format!("{name} - Docs"));
            }
            self.file_name = Some(name);
            self.record_recent_file(path);
            self.set_file_path(Some(path.to_path_buf()));
            self.watch.known = crate::file_watch::DiskStamp::after_disk_write(path);
            self.watch.asked = None;
            self.document.mark_clean();
            self.cleanup_active_autorecover_file();
            self.is_recovered = false;
            self.is_repaired = false;
            return Some(Ok(()));
        }
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        if path.extension().and_then(|ext| ext.to_str())
            .is_some_and(ibis_doc_model::query::is_sqlite_extension)
        {
            if std::fs::symlink_metadata(path).is_ok() {
                return Some(Err(crate::i18n::text("file.sqlite-export-existing").to_string()));
            }
            let res = if let Some(source) = mdbx_export {
                let r = ibis_formats::mdbx::save_mdbx_as_sqlite(source, path, &self.presentation_for_save()).map(|_| ());
                if r.is_ok() {
                    self.save_note = Some(".mdbx から SQLite データベースとして保存しました".into());
                }
                r
            } else if let Some(source) = access_export {
                let r = ibis_doc_model::query::save_access_workbook_as_sqlite(source, path, &self.presentation_for_save()).map(|_| ());
                if r.is_ok() {
                    self.save_note = Some("Access から SQLite へ変換して保存しました".into());
                }
                r
            } else {
                let r = ibis_doc_model::query::workbook_to_sqlite_file(path, &self.presentation_for_save()).map(|_| ());
                if r.is_ok() {
                    self.save_note = Some("SQLite データベースとして保存しました".into());
                }
                r
            };
            if let Err(e) = res {
                return Some(Err(e));
            }
            let name: SharedString = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into();
            if self.manages_window_title() {
                window.set_window_title(&format!("{name} - Docs"));
            }
            self.file_name = Some(name);
            self.record_recent_file(path);
            self.set_file_path(Some(path.to_path_buf()));
            self.watch.known = crate::file_watch::DiskStamp::after_disk_write(path);
            self.watch.asked = None;
            self.document.mark_clean();
            self.cleanup_active_autorecover_file();
            self.is_recovered = false;
            self.is_repaired = false;
            return Some(Ok(()));
        }
        None
    }

    /// What the save writes, made on the window's thread (the checks, a format's own bytes for another extension, the backup:
    /// K0200 D5, the first half); the package itself is made by `SaveJob::run` from a copy of the model as it is now.
    #[cfg(not(target_family = "wasm"))]
    fn prepare_save(&mut self, path: &std::path::Path) -> Result<SaveJob, String> {
        if self.structured_preview { return Err(crate::i18n::text("structured-preview.read-only").to_string()); }
        if self.is_csv_streaming { return Err(crate::i18n::text("file.csv-loading-blocked").to_string()); }
        if path.extension().and_then(|ext| ext.to_str()).is_some_and(ibis_formats::production_image::supports_extension) {
            return Err("Choose a document extension to save the imported image".into());
        }
        let visio_path = crate::visio::is_visio_path(path);
        if self.visio_draft && !visio_path {
            return Err(crate::i18n::text("vsdx.export-extension").to_string());
        }
        if visio_path && !self.visio_draft && self.kind() != ibis_formats::Kind::Diagram {
            return Err(crate::i18n::text("vsdx.export-use-command").to_string());
        }
        self.check_standard_copy_format(path)?;
        if self.standard_source_path.as_deref().is_some_and(|original| same_file(original, path)) {
            return Err(crate::i18n::text("file.standard-source-protected").to_string());
        }
        if self.is_foreign_read_only() { return Err(self.foreign_read_only_message().to_string()); }
        if self.foreign_source_path.as_deref().is_some_and(|original| same_file(original, path) || path.extension().and_then(|ext| ext.to_str()).is_some_and(ibis_jtd::is_native_extension)) {
            return Err(crate::i18n::text("file.jtd-source-protected").to_string());
        }
        // The format may refuse for now (a presentation's master view is closed first: what is saved is the file, with what was made in it).
        if let Some(why) = crate::format::with_format!(self, save_refused(self)) {
            return Err(why);
        }
        // The password to modify not given: the file itself is not written over (another name is).
        if self.is_modify_locked() && self.path.as_deref().is_some_and(|own| same_file(own, path)) {
            return Err(crate::i18n::text("file.modify-locked-no-overwrite").to_string());
        }
        // An imported sheet is a bounded snapshot, not an authoritative list of
        // database rows. In particular, absence from the sheet is not a deletion.
        check_database_workbook_output(self.path.as_deref(), path)
            .map_err(|key| crate::i18n::text(key).to_string())?;
        let source = self.source.clone().ok_or(crate::i18n::text("_shell.saving-new-documents-is-not-yet-supported").to_string())?;
        // What is written under the name: the one choice of every save (`ibis_doc_service::save_bytes`, `ibis_formats::save_format`): the format's own package, or what
        // the name says (a workbook saved as .csv is the sheet shown, as Excel's 「CSV UTF-8」); a name of a format this document is not written as is refused.
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (made, may_protect) = if self.visio_draft {
            (Made::Bytes(self.visio_bytes()?), false)
        } else if let Some(source_bytes) = self.source_bytes_to_save(&name, &source) {
            let source_bytes = source_bytes?;
            if let Some(note) = source_bytes.note {
                self.save_note = note;
            }
            (Made::Bytes(source_bytes.bytes), source_bytes.protect)
        } else {
            let progress = self.progress.clone();
            let planned = {
                let model = self.presentation_for_save();
                let request = ibis_doc_service::save_bytes::SaveRequest { model: &model, source: Some(&source), name: &name, facts: self.save_facts(), sheet: self.save_sheet(), copy: false };
                progress.run(|| ibis_doc_service::save_bytes::plan(&request))
            };
            match planned.map_err(save_error_text)? {
                ibis_doc_service::save_bytes::Planned::Bytes(other) => {
                    if let Some(report) = &other.xls_report {
                        self.save_note = crate::xls_note::note(report);
                    }
                    (Made::Bytes(other.bytes), other.protect)
                }
                ibis_doc_service::save_bytes::Planned::Package => {
                    // A file read by position (#323 (d)) is saved by position too: what was not changed goes from the file to the new file as it is, and the saved file is never held in
                    // memory. Not when a step of the save works on the whole file (signatures to strip, a password to protect it with, a theme that changed): those are saved as before.
                    let streamed = source.is_file_backed() && !self.signature.present && self.protection_password.is_none();
                    (Made::Package { source, model: self.presentation_for_save().into_owned(), streamed }, true)
                }
            }
        };
        // A signed file that was edited (or is written as another kind of file): written without the signatures, as Office does.
        let other_kind = self.path.as_deref().and_then(|own| own.extension()).map(|e| e.to_ascii_lowercase()) != path.extension().map(|e| e.to_ascii_lowercase());
        let strip_signatures = self.signature.present && (other_kind || self.is_dirty());
        // 常にバックアップ コピーを作成する: what the file is now is kept, where the format has the option.
        if !crate::autorecover::should_skip_autorecover(
            Some(path),
            self.sensitivity_label.as_ref(),
            self.opened_from_encrypted_envelope,
        ) {
            crate::format::with_format!(self, backup_before_write(self, path));
        }
        // Protected with the password the file has (パスワードを使用して暗号化).
        let password = self.protection_password.clone().filter(|_| may_protect);
        Ok(SaveJob { path: path.to_path_buf(), made, strip_signatures, password })
    }

    /// The file is written: it is the window's file now, clean as far as it was when the save began (`serial`: what was changed
    /// while it was written stays unsaved).
    #[cfg(not(target_family = "wasm"))]
    fn finish_save(&mut self, path: std::path::PathBuf, written: Written, serial: u64, window: &mut Window) {
        if self.standard_read_only {
            self.standard_read_only = false;
            self.document.set_read_only(self.read_only || self.phone_view_only());
            self.save_note = Some(crate::i18n::text("file.standard-copy-saved"));
        }
        let name: SharedString = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into();
        self.file_name = Some(name);
        // A newly created file becomes recent as soon as its first save succeeds.
        // K0170 (recent_files_rule): the file saved (Save As, the first save) is a file to come back to.
        self.recent_files = crate::recent_files::add(&path);
        self.set_file_path(Some(path.clone()));
        self.image_provenance = None;
        if self.manages_window_title() {
            self.refresh_window_title(window);
        }
        // Saved in a current format: still Compatibility Mode, as Word keeps it (measured, `tasks/doc/reports/2026-11-29-k0122-word-saveas.md`: SaveAs2 of a .doc as .docx leaves CompatibilityMode
        // and the title's 互換モード). Only the bar's 最新の形式に変換 ends it (`run_infobar_action`), as Word's 変換 does.
        // The file as written here: the watching for other apps' changes (shell/file_watch.rs) does not take it for one.
        self.watch.known = match &written.stamp {
            Stamp::Hash(hash) => crate::file_watch::DiskStamp::after_write_hash(&path, *hash),
            Stamp::Bytes(bytes) => crate::file_watch::DiskStamp::after_write(&path, bytes),
        };
        self.watch.asked = None;
        if written.signatures_removed {
            self.signatures_removed();
        }
        if self.document.change_serial() == serial {
            self.document.mark_clean();
        }
        self.cleanup_active_autorecover_file();
        self.is_recovered = false;
        self.is_repaired = false;
    }

    /// Update tracked file metadata after an in-place rename (e.g., H1 auto-rename)
    /// without clearing `is_dirty()`.
    pub fn retarget_renamed_path(&mut self, new_path: std::path::PathBuf) {
        let name: SharedString = new_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into();
        self.file_name = Some(name);
        self.set_file_path(Some(new_path.clone()));
        #[cfg(not(target_family = "wasm"))]
        {
            self.watch.known = crate::file_watch::DiskStamp::after_disk_write(&new_path);
            self.watch.asked = None;
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn report_save(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        // A file saved for the first time is among the recent files: the system's menu lists them (macOS).
        if result.is_ok() {
            crate::app::set_app_menus(cx);
        }
        // A save that failed is told in a message box too (a status line is not noticed: the file is not written, and the window looks as it did).
        match result {
            Ok(()) => {
                self.status = Some(self.save_note.take().unwrap_or_else(|| crate::i18n::text("_shell.saved").into()));
                cx.notify();
            }
            Err(err) => self.tell_save_failure(&err, cx),
        }
    }

    /// A failure to write a file, of any save (save, save as, a copy, an export, an autosave, a host's save): one message box, "ファイルの保存に失敗しました。" and, on the next
    /// line, "詳細: " and the reason (the app's own when it knows one, else the system's error), and the status line.
    pub fn tell_save_failure(&mut self, detail: impl std::fmt::Display, cx: &mut Context<Self>) {
        let detail = detail.to_string();
        let detail = detail.as_str();
        self.show_alert(crate::i18n::text("shell.save-failed.title"), save_failure_message(detail).into(), cx);
        self.status = Some(crate::i18n::format("file.save-failed", &[("error", &detail)]).into());
        cx.notify();
    }
}

/// Write to an exclusively created sibling and check the original bytes just
/// before replacing it. A concurrent writer can still race after the check;
/// this is not a filesystem compare-and-swap.
#[cfg(not(target_family = "wasm"))]
fn write_checked_csv(path: &std::path::Path, expected: &[u8], bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().ok_or_else(|| std::io::Error::other(crate::i18n::text("file.csv-error.no-filename").to_string()))?.to_string_lossy();
    let (temporary, mut file) = loop {
        let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
        let temporary = path.with_file_name(format!(".{name}.ibis-csv-{}-{nonce}", std::process::id()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&temporary) {
            Ok(file) => break (temporary, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        let metadata = std::fs::symlink_metadata(path)?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(std::io::Error::other(crate::i18n::text("file.csv-error.type-changed").to_string()));
        }
        if metadata.permissions().readonly() {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() > 1 { return Err(std::io::Error::other(crate::i18n::text("file.csv-error.hardlink").to_string())); }
        }
        if std::fs::read(path)? != expected { return Err(std::io::Error::other(crate::i18n::text("file.csv-error.external-change").to_string())); }
        file.set_permissions(metadata.permissions())?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() { let _ = std::fs::remove_file(&temporary); }
    result
}

/// The dialog that asks where to write a file (with the formats to choose from where the platform has such a dialog, when `formats` is not empty). Every save, copy and export asks
/// here: a scenario answers it with a path of its own (`button_probe::answer_paths_with`).
#[cfg(not(target_family = "wasm"))]
pub fn prompt_new_path(cx: &gpui_kit::App, directory: &std::path::Path, suggested_name: Option<&str>, formats: &[SaveFormat]) -> futures::channel::oneshot::Receiver<anyhow::Result<Option<std::path::PathBuf>>> {
    #[cfg(feature = "scenarios")]
    if let Some(path) = crate::scenario::button_probe::answered_path() {
        let (sender, receiver) = futures::channel::oneshot::channel();
        let _ = sender.send(Ok(Some(path)));
        return receiver;
    }
    if formats.is_empty() { cx.prompt_for_new_path(directory, suggested_name) } else { cx.prompt_for_new_path_with_formats(directory, suggested_name, formats) }
}

/// The text of the message box of a failed save: the sentence, a line break and the reason.
pub fn save_failure_message(detail: &str) -> String {
    format!("{}
{}", crate::i18n::text("file.save-failed-dialog"), crate::i18n::format("file.save-failed-detail", &[("error", &detail)]))
}

/// `package` protected with `password`: an OOXML package kept encrypted in a compound file.
pub(crate) fn protect(package: &[u8], password: &str) -> Result<Vec<u8>, String> {
    // The OS's random generator (getrandom: BCryptGenRandom on Windows, which has no /dev/urandom; #M146).
    let mut failed = false;
    let encrypted = ibis_formats::encrypt(package, password, &mut |bytes: &mut [u8]| {
        if getrandom::fill(bytes).is_err() {
            failed = true;
        }
    });
    if failed {
        return Err(crate::i18n::text("_shell.passwords-cannot-be-set-in-this-environment").to_string());
    }
    Ok(encrypted)
}

/// The words of the box while the file `path` is written (K0200 D1): `key` is `file.saving-progress` or `file.exporting-progress`.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn busy_label(key: &str, path: &std::path::Path) -> SharedString {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    crate::i18n::format(key, &[("name", &name)]).into()
}

/// `bytes` without the signatures of the package when `strip` (a signed file written as another kind of file, as Office does); as
/// they are when they are not a package or have none.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn without_signatures_if(bytes: Vec<u8>, strip: bool) -> (Vec<u8>, bool) {
    if !strip {
        return (bytes, false);
    }
    match ibis_formats::ibis_ooxml::signature::strip_bytes(&bytes) {
        Ok(Some(stripped)) => (stripped, true),
        // Not a package, or none inside: as it is. A package that cannot be rewritten is written as it is, not lost.
        Ok(None) | Err(_) => (bytes, false),
    }
}

/// What a save makes the file from (`BaseEditor::prepare_save`).
#[cfg(not(target_family = "wasm"))]
enum Made {
    /// The format's own package from `model` (a copy of the model as the save began), by position when `streamed` (#323 (d)).
    Package { source: std::sync::Arc<ibis_formats::Source>, model: Presentation, streamed: bool },
    /// What the format wrote under the file's extension.
    Bytes(Vec<u8>),
}

/// A save, ready to be made and written on any thread (K0200 R10): nothing of the window is in it.
#[cfg(not(target_family = "wasm"))]
pub(crate) struct SaveJob {
    path: std::path::PathBuf,
    made: Made,
    strip_signatures: bool,
    password: Option<String>,
}

/// What a save wrote, for the window to know its file again (`file_watch`).
#[cfg(not(target_family = "wasm"))]
pub(crate) struct Written {
    stamp: Stamp,
    signatures_removed: bool,
}

#[cfg(not(target_family = "wasm"))]
enum Stamp {
    Bytes(Vec<u8>),
    Hash(u64),
}

#[cfg(not(target_family = "wasm"))]
impl SaveJob {
    /// Make the file and write it: the parts made are the first half of the progress of this thread, the bytes written the
    /// second (K0200 R2, R3).
    fn run(self) -> Result<Written, String> {
        let path = &self.path;
        let bytes = match self.made {
            Made::Package { source, model, streamed } => {
                if streamed && let Some(hash) = stream_save(&source, &model, path)? {
                    return Ok(Written { stamp: Stamp::Hash(hash), signatures_removed: false });
                }
                ibis_doc_service::save_bytes::package(&source, &model)?
            }
            Made::Bytes(bytes) => bytes,
        };
        let (bytes, signatures_removed) = without_signatures_if(bytes, self.strip_signatures);
        let bytes = match &self.password { Some(password) => protect(&bytes, password)?, None => bytes };
        write_replacing(path, &bytes).map_err(|e| crate::i18n::format("file.cannot-write", &[("path", &path.display()), ("error", &e)]))?;
        Ok(Written { stamp: Stamp::Bytes(bytes), signatures_removed })
    }
}

/// A writer that gives what it is written to a file and keeps the content hash of it (`file_watch::content_hash`) in `hash`.
#[cfg(not(target_family = "wasm"))]
struct HashingFile {
    file: std::fs::File,
    hash: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

#[cfg(not(target_family = "wasm"))]
impl std::io::Write for HashingFile {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let n = self.file.write(bytes)?;
        let hash = crate::file_watch::content_hash_update(self.hash.load(std::sync::atomic::Ordering::Relaxed), &bytes[..n]);
        self.hash.store(hash, std::sync::atomic::Ordering::Relaxed);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// `source` saved to `path` as a stream (#323 (d)): written to a new file next to `path` as the file is made, then moved over `path`. The content hash of the file, or `None` when this save is
/// not one to stream (a theme changed) or the move over `path` failed as `write_replacing` falls back from: the caller saves as before.
#[cfg(not(target_family = "wasm"))]
fn stream_save(source: &ibis_formats::Source, current: &ibis_doc_model::Presentation, path: &std::path::Path) -> Result<Option<u64>, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let temporary = path.with_file_name(format!(".{name}.ibis-saving"));
    let cannot = |e: &dyn std::fmt::Display| crate::i18n::format("file.cannot-write", &[("path", &path.display()), ("error", e)]);
    let file = std::fs::File::create(&temporary).map_err(|e| cannot(&e))?;
    let hash = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0xcbf2_9ce4_8422_2325));
    // save-bytes-ok: the package `save_bytes::plan` chose (Planned::Package), written part by part (#323 (d)).
    let written = source.save_streaming(current, ibis_formats::SaveOptions::default(), HashingFile { file, hash: hash.clone() });
    let size = match written {
        Ok(Some(size)) => size,
        Ok(None) => {
            let _ = std::fs::remove_file(&temporary);
            return Ok(None);
        }
        Err(e) => {
            let _ = std::fs::remove_file(&temporary);
            return Err(e.to_string());
        }
    };
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        // As `write_replacing`: only "not found" is met by the other way (writing in place); any other error is the save's.
        return if falls_back_to_writing_in_place(&error) { Ok(None) } else { Err(cannot(&error)) };
    }
    // Streamed, each part is written as it is made: the parts are the first half, and the bytes (all written by now, the size known only now) the second (K0200 T3).
    let progress = ibis_formats::progress::of_this_thread();
    progress.bytes_begin(size);
    progress.bytes_written(size);
    #[cfg(target_os = "android")]
    gpui_android::sync_saved_file(path);
    #[cfg(target_os = "ios")]
    gpui_ios::sync_saved_file(path);
    Ok(Some(hash.load(std::sync::atomic::Ordering::Relaxed)))
}

/// Write a complete copy atomically, leaving an existing destination untouched.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn write_new(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    use std::path::Path;

    let dir = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|error| error.to_string())?;
    file.write_all(bytes)
        .and_then(|()| file.as_file().sync_all())
        .map_err(|error| error.to_string())?;
    file.persist_noclobber(path)
        .map_err(|error| format!("Could not save {} ({})", path.display(), error.error))?;
    Ok(())
}

/// Write `bytes` to a new file next to `path`, then move it over `path`.
#[cfg(not(target_family = "wasm"))]
pub fn write_replacing(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let temporary = path.with_file_name(format!(".{name}.ibis-saving"));
    let moved = write_reporting(&temporary, bytes).and_then(|()| std::fs::rename(&temporary, path));
    let Err(error) = moved else {
        #[cfg(target_os = "android")]
        gpui_android::sync_saved_file(path);
        #[cfg(target_os = "ios")]
        gpui_ios::sync_saved_file(path);
        return Ok(());
    };
    let _ = std::fs::remove_file(&temporary);
    // Only "not found" is met by writing in place: a folder a sync client keeps (OneDrive) can take the new file away
    // before it is moved (os error 2, GitHub issue #144; the cause is a guess, not seen on OneDrive itself). Any other
    // error (a full disk, no permission, a lock) is returned: writing in place would start the file over.
    if !falls_back_to_writing_in_place(&error) {
        return Err(error);
    }
    write_in_place(path, bytes)?;
    #[cfg(target_os = "android")]
    gpui_android::sync_saved_file(path);
    #[cfg(target_os = "ios")]
    gpui_ios::sync_saved_file(path);
    Ok(())
}

/// Write `bytes` as the file `path` a piece at a time, each piece reported as written to the progress of this thread (the second
/// half of a save, K0200 R3; nothing is shown when no save is reported).
#[cfg(not(target_family = "wasm"))]
fn write_reporting(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    // A piece of 1 MiB: a few hundred pieces for the largest files, and one for most.
    const PIECE: usize = 1 << 20;
    let progress = ibis_formats::progress::of_this_thread();
    progress.bytes_begin(bytes.len() as u64);
    let mut file = std::fs::File::create(path)?;
    if bytes.is_empty() {
        progress.bytes_written(1);
    }
    for piece in bytes.chunks(PIECE) {
        file.write_all(piece)?;
        progress.bytes_written(piece.len() as u64);
    }
    file.flush()
}

/// Run `command`, this program's `--export` that makes the file of an export (K0200 T5): while a window's save is reported on this thread, the program writes how far it has got
/// (`ibis_formats::progress::CHILD_VARIABLE`) and that is the first half of the save; its other lines go to this program's error output as they would.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn run_export_program(command: &mut std::process::Command) -> std::io::Result<std::process::ExitStatus> {
    use std::io::BufRead as _;
    let progress = ibis_formats::progress::of_this_thread();
    if !progress.is_saving() {
        return command.status();
    }
    let mut child = command.env(ibis_formats::progress::CHILD_VARIABLE, "1").stderr(std::process::Stdio::piped()).spawn()?;
    if let Some(output) = child.stderr.take() {
        for line in std::io::BufReader::new(output).split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&line);
            match ibis_formats::progress::child_line(&line) {
                Some(thousandths) => progress.from_child(thousandths),
                None => eprintln!("{}", line.trim_end_matches('\r')),
            }
        }
    }
    child.wait()
}

/// Whether a failed save by a new file beside the target is tried again by writing the target itself.
#[cfg(not(target_family = "wasm"))]
fn falls_back_to_writing_in_place(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
}

/// Write `bytes` over `path` itself, after a copy of the file as it is (put back when the writing fails midway). When the
/// copy cannot be made nothing is written.
#[cfg(not(target_family = "wasm"))]
fn write_in_place(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let copy = path.with_file_name(format!(".{name}.ibis-previous"));
    let existed = path.exists();
    if existed {
        std::fs::copy(path, &copy)?;
    }
    match std::fs::write(path, bytes) {
        Ok(()) => {
            let _ = std::fs::remove_file(&copy);
            Ok(())
        }
        Err(error) => {
            // The copy stays when it cannot be put back.
            if existed && std::fs::copy(&copy, path).is_ok() {
                let _ = std::fs::remove_file(&copy);
            }
            Err(error)
        }
    }
}

/// Whether `a` and `b` are one file (the same path, or one that links to the other).
#[cfg(not(target_family = "wasm"))]
pub fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    a == b || same_file::is_same_file(a, b).unwrap_or(false) || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

#[cfg(all(test, not(target_family = "wasm")))]
mod write_tests {
    use super::write_replacing;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/save-tests")).join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn checked_csv_write_rejects_external_change_and_keeps_original() {
        let dir = folder("csv-checked-write");
        let path = dir.join("source.csv");
        std::fs::write(&path, b"old").unwrap();
        assert!(super::write_checked_csv(&path, b"different", b"new").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "failed write removes its temporary file");
        super::write_checked_csv(&path, b"old", b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn checked_csv_write_refuses_linked_files() {
        let dir = folder("csv-checked-links");
        let path = dir.join("source.csv");
        let alias = dir.join("alias.csv");
        std::fs::write(&path, b"old").unwrap();
        std::fs::hard_link(&path, &alias).unwrap();
        assert!(super::write_checked_csv(&path, b"old", b"new").is_err());
        assert_eq!(std::fs::read(&alias).unwrap(), b"old");
        std::fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        assert!(super::write_checked_csv(&alias, b"old", b"new").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
    }

    #[test]
    fn a_file_is_replaced_in_a_folder_of_a_japanese_name() {
        let dir = folder("\u{66f8}\u{304d}\u{8fbc}\u{307f}/\u{30c9}\u{30ad}\u{30e5}\u{30e1}\u{30f3}\u{30c8}");
        let path = dir.join("\u{30d5}\u{30a1}\u{30a4}\u{30eb}.xlsx");
        write_replacing(&path, b"old").unwrap();
        write_replacing(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert!(!dir.join(".\u{30d5}\u{30a1}\u{30a4}\u{30eb}.xlsx.ibis-saving").exists());
    }

    #[test]
    fn only_not_found_is_written_in_place() {
        use std::io::{Error, ErrorKind};
        assert!(super::falls_back_to_writing_in_place(&Error::from(ErrorKind::NotFound)));
        for kind in [ErrorKind::PermissionDenied, ErrorKind::StorageFull, ErrorKind::ReadOnlyFilesystem, ErrorKind::AlreadyExists, ErrorKind::Other] {
            assert!(!super::falls_back_to_writing_in_place(&Error::from(kind)), "{kind:?}");
        }
    }

    #[test]
    fn a_file_is_written_in_place_and_its_copy_removed() {
        let dir = folder("write-in-place");
        let path = dir.join("book.xlsx");
        std::fs::write(&path, b"old").unwrap();
        super::write_in_place(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert!(!dir.join(".book.xlsx.ibis-previous").exists());
        // A file that is not there yet is written too.
        let fresh = dir.join("fresh.xlsx");
        super::write_in_place(&fresh, b"new").unwrap();
        assert_eq!(std::fs::read(&fresh).unwrap(), b"new");
    }

    #[test]
    fn nothing_is_written_in_place_when_the_copy_cannot_be_made() {
        // The place of the copy is taken (by a folder): the file is left as it was and the error is returned.
        let dir = folder("write-in-place-no-copy");
        let path = dir.join("book.xlsx");
        std::fs::write(&path, b"old").unwrap();
        std::fs::create_dir(dir.join(".book.xlsx.ibis-previous")).unwrap();
        assert!(super::write_in_place(&path, b"new").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
    }

    #[test]
    fn another_error_leaves_the_file_as_it_was() {
        // The new file's place is taken (by a folder): the error is not "not found", so it is returned, the file stays.
        let dir = folder("write-other-error");
        let path = dir.join("book.xlsx");
        std::fs::write(&path, b"old").unwrap();
        std::fs::create_dir(dir.join(".book.xlsx.ibis-saving")).unwrap();
        assert!(write_replacing(&path, b"new").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod protect_tests {
    /// A password-protected save gets its random bytes from the OS on every OS (Windows has no /dev/urandom: #M146), and
    /// the result opens again with the password.
    #[test]
    fn a_protected_package_opens_with_its_password() {
        let package = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/editing/docx-report.docx")).expect("the sample");
        let locked = super::protect(&package, "ibis123").expect("random bytes from the OS");
        assert_ne!(locked, package);
        let opened = ibis_formats::decrypt(&locked, "ibis123").expect("opens with the password");
        assert_eq!(opened, package);
        assert!(ibis_formats::decrypt(&locked, "wrong").is_err());
    }
}

impl BaseEditor {
    /// The name the save dialogs suggest: the file's name, and for the update log's window (no file; K0125) `updater-log.docx`, never `updater.log`.
    pub fn save_dialog_name(&self) -> SharedString {
        #[cfg(not(target_family = "wasm"))]
        if let Some(path) = self.path.as_deref().filter(|p| is_database_workbook_path(p)) {
            return path.with_extension("xlsx").file_name().unwrap_or_default().to_string_lossy().into_owned().into();
        }
        if self.update_log { "updater-log.docx".into() } else { self.file_name.clone().unwrap_or_default() }
    }
}
