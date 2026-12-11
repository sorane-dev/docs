// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

#[cfg(not(target_family = "wasm"))]
use std::io::{Read, Write};
#[cfg(not(target_family = "wasm"))]
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::*;
use ibis_formats::Kind;
use ibis_formats::embedded_objects::{editable_word_copy, workbook_values_copy};
use ibis_formats::pii_preflight::{
    PiiPreflightReport, inspect_egov_submission_package, inspect_presentation_pii,
};
use ibis_formats::sanitization_text::MAX_INPUT_BYTES;

use crate::chrome::MenuItem;
use crate::editor::BaseEditor;
use crate::i18n::{format, text};

pub fn menu_item() -> MenuItem {
    MenuItem::tr("submission-copy.title")
        .icon("security")
        .on(|editor, _, cx| editor.prepare_submission_copy(cx))
}

enum Changes {
    Word {
        embeddings: usize,
        links: usize,
    },
    Workbook {
        cells: usize,
        calculation_chain: bool,
    },
}

struct PreparedCopy {
    bytes: Arc<[u8]>,
    changes: Changes,
    pii: PiiPreflightReport,
    embedded_fonts: usize,
}

fn prepare_copy_bytes(bytes: &[u8], kind: Kind) -> Result<PreparedCopy, String> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(text("submission-copy.size-limit").to_string());
    }
    if ibis_formats::is_encrypted(bytes) {
        return Err(text("submission-copy.encrypted").to_string());
    }
    let (output, changes) = match kind {
        Kind::Document => {
            let (output, report) = editable_word_copy(bytes)?;
            (
                output,
                Changes::Word {
                    embeddings: report.removed_embeddings.len(),
                    links: report.disabled_external_links,
                },
            )
        }
        Kind::Workbook => {
            let (output, report) = workbook_values_copy(bytes)?;
            (
                output,
                Changes::Workbook {
                    cells: report.frozen_cells,
                    calculation_chain: report.removed_calculation_chain,
                },
            )
        }
        _ => return Err(text("submission-copy.saved-file").to_string()),
    };
    let bytes = Arc::<[u8]>::from(output);
    let reopened = ibis_formats::open(bytes.clone()).map_err(|error| error.to_string())?;
    let pii = inspect_presentation_pii(&reopened.presentation);
    let embedded_fonts = reopened.presentation.fonts.len();
    Ok(PreparedCopy {
        bytes,
        changes,
        pii,
        embedded_fonts,
    })
}

#[cfg(not(target_family = "wasm"))]
fn prepare_copy(path: &Path, kind: Kind) -> Result<PreparedCopy, String> {
    if !path
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err(text("submission-copy.saved-file").to_string());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| {
            file.take((MAX_INPUT_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
        })
        .map_err(|error| error.to_string())?;
    prepare_copy_bytes(&bytes, kind)
}

#[cfg(not(target_family = "wasm"))]
fn write_new_copy(path: &Path, extension: &str, bytes: &[u8]) -> Result<(), String> {
    if !path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case(extension))
    {
        return Err(format(
            "submission-copy.extension",
            &[("extension", &extension)],
        ));
    }
    let directory = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(|| text("submission-copy.save-folder").to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(directory).map_err(|error| error.to_string())?;
    file.write_all(bytes).map_err(|error| error.to_string())?;
    file.persist_noclobber(path).map_err(|error| {
        if error.error.kind() == std::io::ErrorKind::AlreadyExists {
            text("submission-copy.exists").to_string()
        } else {
            error.error.to_string()
        }
    })?;
    Ok(())
}

impl BaseEditor {
    fn prepare_submission_copy(&mut self, cx: &mut Context<Self>) {
        let title = text("submission-copy.title");
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(path) = self.file_path() else {
                self.show_alert(title, text("submission-copy.saved-file"), cx);
                return;
            };
            let (extension, kind, format_key) = match path.extension().and_then(|ext| ext.to_str()) {
                Some(ext) if ext.eq_ignore_ascii_case("docx") => {
                    ("docx", Kind::Document, "file.save-format.docx")
                }
                Some(ext) if ext.eq_ignore_ascii_case("xlsx") => {
                    ("xlsx", Kind::Workbook, "file.save-format.xlsx")
                }
                _ => {
                    self.show_alert(title, text("submission-copy.saved-file"), cx);
                    return;
                }
            };
            if self.is_dirty() {
                self.show_alert(title, text("submission-copy.dirty"), cx);
                return;
            }

            let source = path.clone();
            let revision = self.document.revision();
            let task = cx
                .background_executor()
                .spawn(async move { prepare_copy(&source, kind) });
            self.set_status(text("submission-copy.preparing").to_string(), cx);
            cx.spawn(async move |editor, cx| {
                let result = task.await;
                editor
                    .update(cx, |editor, cx| {
                        if editor.path.as_ref() != Some(&path)
                            || editor.document.revision() != revision
                            || editor.is_dirty()
                        {
                            editor.set_status(text("submission-copy.changed").to_string(), cx);
                            return;
                        }
                        let file_name = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        let stem = path
                            .file_stem()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        match result {
                            Ok(copy) => editor.confirm_submission_copy(
                                &file_name,
                                &stem,
                                extension,
                                format_key,
                                copy,
                                cx,
                            ),
                            Err(error) => {
                                editor.set_status(text("submission-copy.unavailable").to_string(), cx);
                                editor.show_alert(
                                    title,
                                    format("submission-copy.failure", &[("error", &error)]).into(),
                                    cx,
                                );
                            }
                        }
                    })
                    .ok();
            })
            .detach();
        }

        #[cfg(target_family = "wasm")]
        {
            if !self.has_document {
                self.show_alert(title, text("submission-copy.saved-file"), cx);
                return;
            }
            let kind = self.kind();
            let (extension, format_key) = match kind {
                Kind::Document => ("docx", "file.save-format.docx"),
                Kind::Workbook => ("xlsx", "file.save-format.xlsx"),
                _ => {
                    self.show_alert(title, text("submission-copy.saved-file"), cx);
                    return;
                }
            };
            let raw_bytes = match self.current_bytes() {
                Ok(bytes) => bytes,
                Err(error) => {
                    self.show_alert(
                        title,
                        format("submission-copy.failure", &[("error", &error)]).into(),
                        cx,
                    );
                    return;
                }
            };
            let (raw_stem, _) = self.name_parts();
            let stem = if raw_stem.is_empty() {
                if kind == Kind::Workbook {
                    "workbook".to_string()
                } else {
                    "document".to_string()
                }
            } else {
                raw_stem
            };
            let file_name = self
                .file_name
                .as_ref()
                .map(|n| n.to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("{stem}.{extension}"));
            self.set_status(text("submission-copy.preparing").to_string(), cx);
            match prepare_copy_bytes(&raw_bytes, kind) {
                Ok(copy) => {
                    self.confirm_submission_copy(&file_name, &stem, extension, format_key, copy, cx)
                }
                Err(error) => {
                    self.set_status(text("submission-copy.unavailable").to_string(), cx);
                    self.show_alert(
                        title,
                        format("submission-copy.failure", &[("error", &error)]).into(),
                        cx,
                    );
                }
            }
        }
    }

    fn confirm_submission_copy(
        &mut self,
        source_name: &str,
        stem: &str,
        extension: &'static str,
        format_key: &'static str,
        copy: PreparedCopy,
        cx: &mut Context<Self>,
    ) {
        let (details, retained) = match copy.changes {
            Changes::Word { embeddings, links } => (
                format(
                    "submission-copy.word-removed",
                    &[("embeddings", &embeddings), ("links", &links)],
                ),
                text("submission-copy.word-retained"),
            ),
            Changes::Workbook {
                cells,
                calculation_chain,
            } => (
                format(
                    if calculation_chain {
                        "submission-copy.xlsx-chain"
                    } else {
                        "submission-copy.xlsx-removed"
                    },
                    &[("cells", &cells)],
                ),
                text("submission-copy.xlsx-retained"),
            ),
        };
        let from = format("submission-copy.source", &[("file", &source_name)]);
        let findings = format(
            "submission-copy.findings",
            &[
                ("hidden", &copy.pii.hidden_sheets),
                ("comments", &copy.pii.comments_count),
                ("patterns", &copy.pii.sensitive_pattern_hits),
            ],
        );
        let suggested = format!("{stem}-{}.{extension}", text("submission-copy.suffix"));
        let egov_issues = inspect_egov_submission_package(
            &suggested,
            copy.bytes.len(),
            10 * 1024 * 1024,
        );
        let mut extra_warnings = Vec::new();
        if copy.pii.cloud_identifier_hits > 0 {
            extra_warnings.push(format!(
                "• クラウド識別子（ARN / OCID / Access Key / Subscription ID）を {} 件検知しました。",
                copy.pii.cloud_identifier_hits
            ));
        }
        for issue in egov_issues {
            extra_warnings.push(format!("• e-Gov / 電子申請チェック: {issue}"));
        }
        if copy.embedded_fonts == 0 {
            extra_warnings.push(
                "• 埋め込みフォント: なし（PDF 提出時は環境依存文字・外字のフォント埋め込みを確認してください）"
                    .to_string(),
            );
        } else {
            extra_warnings.push(format!(
                "• 埋め込みフォント: {} 種類（確認済み）",
                copy.embedded_fonts
            ));
        }
        let extra_block = if extra_warnings.is_empty() {
            String::new()
        } else {
            format!("\n\n{}", extra_warnings.join("\n"))
        };
        let message = format!(
            "{from}\n\n{details}\n{retained}\n\n{findings}\n{}{extra_block}",
            text("submission-copy.scope"),
        );
        self.set_status(text("submission-copy.review").to_string(), cx);
        self.ask_with_buttons(
            text("submission-copy.title"),
            message.into(),
            text("submission-copy.save"),
            text("shell.action.cancel"),
            Rc::new(move |editor, cx| {
                editor.save_submission_copy(
                    extension,
                    format_key,
                    &suggested,
                    copy.bytes.clone(),
                    cx,
                );
            }),
            cx,
        );
    }

    fn save_submission_copy(
        &mut self,
        extension: &'static str,
        format_key: &'static str,
        suggested: &str,
        bytes: Arc<[u8]>,
        cx: &mut Context<Self>,
    ) {
        #[cfg(not(target_family = "wasm"))]
        {
            let formats = [SaveFormat {
                label: text(format_key),
                extensions: vec![extension.to_owned()],
            }];
            let picked = cx.prompt_for_new_path_with_formats(
                &self.save_dialog_folder(),
                Some(suggested),
                &formats,
            );
            let executor = cx.background_executor().clone();
            cx.spawn(async move |editor, cx| {
                let result = match picked.await {
                    Ok(Ok(Some(path))) => {
                        executor
                            .spawn(
                                async move { write_new_copy(&path, extension, &bytes).map(|()| path) },
                            )
                            .await
                    }
                    Ok(Err(error)) => Err(error.to_string()),
                    _ => return,
                };
                editor
                    .update(cx, |editor, cx| match result {
                        Ok(path) => {
                            crate::save_location::remember_save_folder(&path);
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            editor.set_status(format("submission-copy.saved", &[("file", &name)]), cx);
                        }
                        Err(error) => {
                            editor.show_alert(text("shell.save-failed.title"), error.into(), cx)
                        }
                    })
                    .ok();
            })
            .detach();
        }

        #[cfg(target_family = "wasm")]
        {
            let _ = format_key;
            if !crate::host::export_allowed(extension) {
                self.set_status(text("shell.host.export-not-allowed").to_string(), cx);
                return;
            }
            let name = suggested.to_owned();
            let raw = bytes.to_vec();
            cx.spawn(async move |editor, cx| {
                let window_handle = cx.update(|app| app.windows().first().copied());
                if let Some(handle) = window_handle {
                    let _ = cx.update_window(handle, |_, window, cx| {
                        let _ = editor.update(cx, |editor, cx| {
                            if !editor.browser_export(
                                name.clone(),
                                crate::web::mime_for_file_name(&name),
                                raw,
                                window,
                                cx,
                            ) {
                                editor.set_status(
                                    format("submission-copy.saved", &[("file", &name)]),
                                    cx,
                                );
                            }
                        });
                    });
                } else {
                    let _ = editor.update(cx, |editor, cx| {
                        crate::web::download_bytes(&name, crate::web::mime_for_file_name(&name), &raw);
                        editor.set_status(format("submission-copy.saved", &[("file", &name)]), cx);
                    });
                }
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::package::{Package, SaveOptions};
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn document_copy_matches_mcp_and_keeps_the_original() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("original.docx");
        let original = ibis_formats::markdown::import_markdown_to_docx_bytes(
            b"# Submission\n\n[Link label](https://example.invalid/source)\n",
        )
        .unwrap();
        std::fs::write(&source, &original).unwrap();

        let prepared = prepare_copy(&source, Kind::Document).unwrap();
        assert!(matches!(
            prepared.changes,
            Changes::Word {
                embeddings: 0,
                links: 1
            }
        ));
        let output = directory.path().join("submission.docx");
        write_new_copy(&output, "docx", &prepared.bytes).unwrap();
        let reopened = ibis_formats::open(std::fs::read(&output).unwrap()).unwrap();
        let markdown =
            ibis_formats::markdown::export_presentation_to_markdown(&reopened.presentation)
                .unwrap();
        assert!(markdown.contains("Link label"));
        assert!(!markdown.contains("example.invalid"));

        let mcp_output = directory.path().join("mcp.docx");
        let mut service = ibis_doc_service::Service::new(
            &[directory.path().to_path_buf()],
            false,
            ibis_doc_service::Limits::default(),
        );
        let report = service
            .call(
                "doc_sanitize_copy",
                &json!({
                    "path": source, "output_path": mcp_output, "level": 1,
                }),
            )
            .unwrap();
        assert_eq!(report["changes"]["disabled_external_links"], 1);
        assert_eq!(std::fs::read(&mcp_output).unwrap(), prepared.bytes.as_ref());
        assert!(write_new_copy(&source, "docx", &prepared.bytes).is_err());
        assert!(write_new_copy(&output, "docx", b"different output").is_err());
        assert_eq!(std::fs::read(&source).unwrap(), original);
        assert_eq!(std::fs::read(&output).unwrap(), prepared.bytes.as_ref());
    }

    #[::core::prelude::v1::test]
    fn workbook_copy_preserves_the_cached_value_and_refuses_missing_caches() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("original.xlsx");
        let mut package = Package::open(ibis_formats::blank_file(Kind::Workbook).unwrap()).unwrap();
        let sheet = package
            .names()
            .find(|name| name.starts_with("xl/worksheets/") && name.ends_with(".xml"))
            .unwrap()
            .to_owned();
        let worksheet = |cell: &str| {
            format!(
                r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1">{cell}</row></sheetData></worksheet>"#
            )
        };
        package.set_bytes(
            &sheet,
            worksheet(r#"<c r="A1"><f>1+2</f><v>42</v></c>"#).into_bytes(),
        );
        let original = package.save(SaveOptions::default()).unwrap();
        std::fs::write(&source, &original).unwrap();

        let prepared = prepare_copy(&source, Kind::Workbook).unwrap();
        assert!(matches!(
            prepared.changes,
            Changes::Workbook {
                cells: 1,
                calculation_chain: false
            }
        ));
        let output = directory.path().join("submission.xlsx");
        write_new_copy(&output, "xlsx", &prepared.bytes).unwrap();
        let reopened = std::fs::read(&output).unwrap();
        let transformed = Package::open(reopened).unwrap();
        let xml = transformed.xml(&sheet).unwrap();
        let root = xml.root_element().unwrap();
        let cell = xml.path(root, &["sheetData", "row", "c"]).unwrap();
        assert!(xml.child(cell, "f").is_none());
        assert_eq!(xml.text(xml.child(cell, "v").unwrap()), "42");
        assert_eq!(std::fs::read(&source).unwrap(), original);

        package.set_bytes(
            &sheet,
            worksheet(r#"<c r="A1"><f>1+2</f></c>"#).into_bytes(),
        );
        let uncached = directory.path().join("uncached.xlsx");
        std::fs::write(&uncached, package.save(SaveOptions::default()).unwrap()).unwrap();
        assert!(prepare_copy(&uncached, Kind::Workbook).is_err());
        let wrong_extension = directory.path().join("copy.docx");
        assert!(write_new_copy(&wrong_extension, "xlsx", &prepared.bytes).is_err());
        assert!(!wrong_extension.exists());
    }
}
