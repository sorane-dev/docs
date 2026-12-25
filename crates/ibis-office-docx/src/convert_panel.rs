// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Document import/export backend. Format choice lives in File > Export;
//! filenames are selected by the operating system, without a conversion dialog.
use std::path::Path;
use gpui_kit::*;
use ibis_formats::docx_convert::DocxConvertFormat;
use crate::markdown_source::MarkdownSourceCrate as _;
use crate::shell::editor::BaseEditor;
use crate::shell::i18n::text;

/// `ibis_formats::docx_convert::export_docx_format`; `.odt` is written by `ibis-odf` (which sits above `ibis-formats`).
fn export_docx_format(presentation: &ibis_doc_model::Presentation, format: DocxConvertFormat) -> Result<Vec<u8>, ibis_formats::Error> {
    match format {
        DocxConvertFormat::Odt => ibis_odf::export_docx_to_odt(presentation),
        _ => ibis_formats::docx_convert::export_docx_format(presentation, format),
    }
}

/// `ibis_formats::docx_convert::import_docx_format`; `.odt` is read by `ibis-odf`.
fn import_docx_format(data: &[u8], format: DocxConvertFormat) -> Result<ibis_formats::Opened, ibis_formats::Error> {
    match format {
        DocxConvertFormat::Odt => ibis_odf::import_odt(data),
        _ => ibis_formats::docx_convert::import_docx_format_for_locale(data, format, crate::shell::i18n::language().code()),
    }
}

#[ibis_office_macros::editor_ext(ConvertPanel)]
impl BaseEditor {
    /// File > Export > a supported text-document format.
    pub(crate) fn export_docx_format_dialog(&mut self, format: DocxConvertFormat, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition(window, cx);
        self.commit_edit(window, cx);
        if format == DocxConvertFormat::Docx && !self.sync_markdown_source_if_dirty(cx) {
            return;
        }
        if format == DocxConvertFormat::Html && self.is_markdown_path() {
            let _ = self.sync_markdown_source_if_dirty(cx);
        }
        #[cfg(not(target_family = "wasm"))]
        if format == DocxConvertFormat::Docx {
            let (stem, _) = self.name_parts();
            self.ask_path(format!("{stem}.docx"), window, cx, |editor, path, _, cx| {
                if let Err(error) = editor.export_docx_to_file(DocxConvertFormat::Docx, &path, cx) {
                    editor.tell_save_failure(error, cx);
                }
            });
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let (stem, _) = self.name_parts();
            let name = format!("{stem}.{}", format.extension());
            let directory = self.file_path().and_then(|p| p.parent().map(Path::to_path_buf))
                .or_else(|| std::env::var_os("HOME").map(Into::into)).unwrap_or_else(|| ".".into());
            let picked = crate::shell::save::prompt_new_path(cx, &directory, Some(&name), &[]);
            cx.spawn_in(window, async move |editor, cx| {
                let Ok(Ok(Some(path))) = picked.await else { return };
                if format == DocxConvertFormat::Html {
                    let is_markdown = editor.update(cx, |editor, _| editor.is_markdown_path()).unwrap_or(false);
                    if !is_markdown {
                        // The page with its charts and SmartArt as pictures: `--export html` of the document (#208), the way of the presentation and the workbook; without the program, the text page below.
                        let job = editor.update(cx, |editor, _| editor.write_html_with_pictures(path.clone(), None)).ok().and_then(Result::ok);
                        if let Some(job) = job {
                            let result = cx.background_executor().spawn(async move { job() }).await;
                            let _ = editor.update_in(cx, |editor, _, cx| {
                                match result {
                                    Ok(written) => editor.set_status(format!("{}: {}", text("docx.convert.exported"), crate::shell::save::shown_path(&written)), cx),
                                    Err(error) => editor.tell_save_failure(&error, cx),
                                }
                            });
                            return;
                        }
                    }
                }
                let _ = editor.update_in(cx, |editor, _, cx| {
                    if let Err(error) = editor.export_docx_to_file(format, &path, cx) { editor.tell_save_failure(&error, cx); }
                });
            }).detach();
        }
        #[cfg(target_family = "wasm")]
        {
            let (stem, _) = self.name_parts();
            let name = format!("{stem}.{}", format.extension());
            let mime = match format {
                DocxConvertFormat::Html => "text/html;charset=utf-8",
                DocxConvertFormat::Txt => "text/plain;charset=utf-8",
                DocxConvertFormat::Rtf => "application/rtf",
                DocxConvertFormat::Markdown => "text/markdown;charset=utf-8",
                DocxConvertFormat::Docx => crate::shell::web::mime_for_file_name(&name),
                _ => "application/octet-stream",
            };
            if format == DocxConvertFormat::Html && !self.is_markdown_path() && self.presentation().flow.is_some() {
                // The charts and SmartArt as pictures drawn in this window into textures (`shell::html_raster`, #208).
                let presentation = self.presentation().clone();
                self.html_with_pictures(
                    move |raster| ibis_formats::docx_convert::export_html_with(presentation.flow.as_ref().expect("a document"), raster),
                    move |this, html, window, cx| {
                        if !this.browser_export(name.clone(), mime, html.into_bytes(), window, cx) {
                            this.set_status(format!("{}: {name}", text("docx.convert.exported")), cx);
                        }
                    },
                    window,
                    cx,
                );
                return;
            }
            match self.document_export_bytes(format) {
                Ok(bytes) => {
                    // A host that keeps the files takes the export in its file window; else it is downloaded.
                    if !self.browser_export(name.clone(), mime, bytes, window, cx) {
                        self.set_status(format!("{}: {name}", text("docx.convert.exported")), cx);
                    }
                }
                Err(error) => self.tell_save_failure(error, cx),
            }
        }
    }

    /// Export the current Markdown with supported Mermaid flowcharts as editable Word shapes.
    pub(crate) fn export_editable_mermaid_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition(window, cx);
        self.commit_edit(window, cx);
        if !self.is_markdown_path() || !self.sync_markdown_source_if_dirty(cx) {
            return;
        }
        let (stem, _) = self.name_parts();
        let name = format!("{stem}.docx");
        #[cfg(not(target_family = "wasm"))]
        self.ask_path(name, window, cx, |editor, path, _, cx| {
            if let Err(error) = editor.write_docx_export(DocxConvertFormat::Docx, &path, true, cx) {
                editor.tell_save_failure(error, cx);
            }
        });
        #[cfg(target_family = "wasm")]
        match self.markdown_word_bytes(true) {
            Ok(bytes) => {
                let mime = crate::shell::web::mime_for_file_name(&name);
                if !self.browser_export(name.clone(), mime, bytes, window, cx) {
                    self.set_status(format!("{}: {name}", text("docx.convert.exported")), cx);
                }
            }
            Err(error) => self.tell_save_failure(error, cx),
        }
    }

    fn markdown_word_bytes(&self, editable_mermaid: bool) -> Result<Vec<u8>, String> {
        let source = self.source.as_ref().ok_or_else(|| text("_shell.this-file-cannot-be-saved-yet").to_string())?;
        let mut presentation = self.presentation().clone();
        if let Some(doc) = &mut presentation.flow {
            if editable_mermaid {
                ibis_formats::mermaid::convert_mermaid_for_word(std::sync::Arc::make_mut(doc));
            }
            crate::flow_layout::update_guideline_toc_pages(doc, &self.resources);
        }
        source.save(&presentation, Default::default()).map_err(|error| error.to_string())
    }

    /// Export the current DOCX document to the given format and file path.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn export_docx_to_file(
        &mut self,
        format: DocxConvertFormat,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        self.write_docx_export(format, path, false, cx)
    }

    #[cfg(not(target_family = "wasm"))]
    fn write_docx_export(
        &mut self,
        format: DocxConvertFormat,
        path: &Path,
        editable_mermaid: bool,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        self.check_standard_output(path).map_err(|e| e.to_string())?;
        if format == DocxConvertFormat::Docx {
            let extension = path.extension().and_then(|part| part.to_str()).unwrap_or("");
            if !extension.eq_ignore_ascii_case("docx") {
                return Err(crate::shell::i18n::format("file.save-extension-not-written", &[("ext", &extension)]));
            }
        }
        let bytes = if editable_mermaid {
            self.markdown_word_bytes(true)?
        } else {
            self.document_export_bytes(format)?
        };
        let len = bytes.len();
        crate::shell::save::write_replacing(path, &bytes).map_err(|e| crate::shell::save::cannot_write(path, &e))?;
        self.set_status(
            format!("{}: {}", text("docx.convert.exported"), crate::shell::save::shown_path(path)),
            cx,
        );
        Ok(len)
    }

    fn document_export_bytes(&self, format: DocxConvertFormat) -> Result<Vec<u8>, String> {
        match format {
            DocxConvertFormat::Markdown if self.is_markdown_path() => self.current_bytes(),
            DocxConvertFormat::Html if self.is_markdown_path() => {
                let bytes = self.current_bytes()?;
                if !ibis_formats::markdown::is_presentation_markdown(&bytes)
                    && !ibis_formats::markdown::is_workbook_markdown(&bytes)
                    && let Ok(source) = std::str::from_utf8(&bytes)
                {
                    let (stem, _) = self.name_parts();
                    #[cfg(not(target_family = "wasm"))]
                    let file_path = self.file_path();
                    #[cfg(not(target_family = "wasm"))]
                    let base_dir = file_path.as_deref().and_then(Path::parent);
                    #[cfg(target_family = "wasm")]
                    let base_dir: Option<&Path> = None;
                    #[cfg(not(target_family = "wasm"))]
                    let system_dir = ibis_office_base::app_data::design_systems_dir();
                    #[cfg(target_family = "wasm")]
                    let system_dir: Option<std::path::PathBuf> = None;
                    let out = ibis_formats::markdown::render_markdown_to_html(
                        source,
                        &ibis_formats::markdown::MarkdownHtmlOptions {
                            title: Some(&stem),
                            base_dir,
                            system_design_systems_dir: system_dir.as_deref(),
                            highlight_code: true,
                            ..Default::default()
                        },
                    )
                    .map_err(|error| error.to_string())?;
                    return Ok(out.html.into_bytes());
                }
                export_docx_format(self.presentation(), format).map_err(|error| error.to_string())
            }
            DocxConvertFormat::Docx if self.is_markdown_path() => self.markdown_word_bytes(false),
            DocxConvertFormat::Odt => ibis_odf::export_docx_to_odt(self.presentation()).map_err(|error| error.to_string()),
            _ => export_docx_format(self.presentation(), format).map_err(|error| error.to_string()),
        }
    }

    /// Import an external document (`.doc`, `.rtf`, `.txt`, `.html`, `.odt`, `.pdf`) into the editor as a DOCX document.
    pub(crate) fn import_docx_from_file(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<DocxConvertFormat, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {}", path.display(), e))?;
        let format = DocxConvertFormat::from_path(path)
            .or_else(|| DocxConvertFormat::sniff(&bytes))
            .unwrap_or(DocxConvertFormat::Txt);
        let opened = match format {
            DocxConvertFormat::Odt => ibis_odf::import_odt(&bytes).map_err(|e| e.to_string())?,
            _ => import_docx_format(&bytes, format).map_err(|e| e.to_string())?,
        };
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Imported".to_string());
        let doc_name: SharedString = format!("{stem}.docx").into();
        self.load(opened.presentation, doc_name, window, cx);
        self.source = Some(std::sync::Arc::new(opened.source));
        self.set_file_path(Some(path.with_extension(ibis_formats::document_types::EXT_DOCX)));
        self.set_status(
            format!("{}: {}", text("docx.convert.imported"), path.display()),
            cx,
        );
        Ok(format)
    }

}
