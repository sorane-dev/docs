// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

use std::io::{Read, Write};
use std::sync::Arc;

use ibis_formats::embedded_objects::editable_word_copy;
use ibis_formats::form_assist::sha256_hex;
use ibis_formats::sanitization_text::{
    MAX_INPUT_BYTES, MAX_TEXT_BYTES, SanitizationLevel, markdown_to_text, ooxml_to_text, plain_text,
};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, object, string};
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

const TEXT_INPUTS: &[&str] = &[
    "docx", "docm", "xlsx", "xlsm", "pptx", "pptm", "pdf", "md", "markdown", "txt",
];
const EDITABLE_POLICY_VERSION: &str = "sorane-docs-editable-docx-v1";
const TEXT_POLICY_VERSION: &str = "sorane-docs-text-v1";

pub(crate) fn tool() -> Tool {
    Tool {
        name: "doc_sanitize_copy",
        description: "Create a new document copy at the requested sanitization level. Level 1 writes an editable DOCX for supported inputs. Level 4 writes UTF-8 plain text.",
        access: Access::File,
        returns_content: false,
        schema: &|| {
            object(
                &[
                    ("path", string("Source document under an allowed folder.")),
                    (
                        "output_path",
                        string(
                            "New .docx path for level 1 or .txt path for level 4, under an allowed folder.",
                        ),
                    ),
                    (
                        "level",
                        json!({
                            "type": "integer",
                            "enum": [1, 2, 3, 4],
                            "description": "1 keeps editing, 2 keeps values and appearance, 3 is viewing only, 4 is plain text. Currently available: 1 (DOCX) and 4."
                        }),
                    ),
                ],
                &["path", "output_path", "level"],
            )
        },
        run: sanitize_copy,
    }
}

fn extract_pdf(bytes: &[u8]) -> Result<String, ToolError> {
    let needs_password = || ToolError::new("needs_password", "Unlock the PDF locally first");
    let mut pdf =
        ibis_pdf::PdfContainer::from_bytes(Arc::<[u8]>::from(bytes)).map_err(|error| {
            if error.message() == "PDF requires a password to open" {
                needs_password()
            } else {
                extract_error(error)
            }
        })?;
    if pdf.is_encrypted() {
        return Err(needs_password());
    }
    let mut extracted = String::new();
    let mut pages = 0;
    ibis_pdf::interpret::visit_text_scenes(&mut pdf, |scene| {
        pages += 1;
        if pages > 2000 {
            return Err(ibis_pdf::Error::new(
                "Plain-text extraction exceeds the page limit",
            ));
        }
        let text = scene.text_index.plain_text();
        let text = text.trim_end();
        if extracted.len().saturating_add(text.len()).saturating_add(2) > MAX_TEXT_BYTES {
            return Err(ibis_pdf::Error::new(
                "Plain-text output exceeds its size limit",
            ));
        }
        if !extracted.is_empty() && !text.is_empty() {
            extracted.push_str("\n\n");
        }
        extracted.push_str(text);
        Ok(())
    })
    .map_err(extract_error)?;
    plain_text(&extracted).map_err(extract_error)
}

fn extract_error(error: impl std::fmt::Display) -> ToolError {
    ToolError::new("sanitization_error", error.to_string())
}

fn sanitize_copy(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &["path", "output_path", "level"])?;
    let number = args
        .get("level")
        .and_then(Value::as_u64)
        .ok_or_else(|| ToolError::invalid("Sanitization level must be an integer"))?;
    let level = SanitizationLevel::try_from(number).map_err(ToolError::invalid)?;
    let (input_extensions, output_extension): (&[&str], _) = match level {
        SanitizationLevel::Editable => (&["docx"], "docx"),
        SanitizationLevel::TextOnly => (TEXT_INPUTS, "txt"),
        _ => {
            return Err(ToolError::new(
                "unsupported_profile",
                "This copy tool currently implements levels 1 (DOCX) and 4",
            ));
        }
    };

    let source = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        input_extensions,
        true,
    )?;
    let destination = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        &[output_extension],
        false,
    )?;
    if destination.exists() {
        return Err(ToolError::new(
            "file_exists",
            "The destination already exists",
        ));
    }
    if !source.metadata().map_err(extract_error)?.is_file() {
        return Err(ToolError::invalid("Select a regular document file"));
    }
    let limit = service.limits.max_file_size.min(MAX_INPUT_BYTES as u64);
    let mut bytes = Vec::new();
    std::fs::File::open(&source)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(extract_error)?;
    if bytes.len() as u64 > limit {
        return Err(ToolError::new(
            "file_too_large",
            "Document exceeds the copy profile's file size limit",
        ));
    }
    let (copy, policy_version, content_type, changes) = if level == SanitizationLevel::Editable {
        if ibis_ooxml::encryption::is_encrypted(&bytes) {
            return Err(ToolError::new(
                "needs_password",
                "Unlock the Word document locally first",
            ));
        }
        let (copy, changes) = editable_word_copy(&bytes).map_err(extract_error)?;
        (
            copy,
            EDITABLE_POLICY_VERSION,
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            Some(changes),
        )
    } else {
        (
            extract_text(&source, &bytes)?.into_bytes(),
            TEXT_POLICY_VERSION,
            "text/plain; charset=utf-8",
            None,
        )
    };

    let parent = destination
        .parent()
        .ok_or_else(|| ToolError::invalid("Invalid output directory"))?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(extract_error)?;
    file.write_all(&copy).map_err(extract_error)?;
    file.persist_noclobber(&destination)
        .map_err(extract_error)?;
    let mut report = json!({
        "output_path": destination.to_string_lossy(),
        "level": level as u8,
        "policy_version": policy_version,
        "content_type": content_type,
        "bytes": copy.len(),
        "input_sha256": sha256_hex(&bytes),
        "output_sha256": sha256_hex(&copy),
    });
    if let Some(changes) = changes {
        report["changes"] = json!(changes);
    }
    Ok(report)
}

fn extract_text(source: &std::path::Path, bytes: &[u8]) -> Result<String, ToolError> {
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "txt" => {
            plain_text(std::str::from_utf8(bytes).map_err(extract_error)?).map_err(extract_error)
        }
        "md" | "markdown" => markdown_to_text(std::str::from_utf8(bytes).map_err(extract_error)?)
            .map_err(extract_error),
        "pdf" => extract_pdf(bytes),
        _ => ooxml_to_text(bytes, &extension).map_err(extract_error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_copy_reports_provenance_and_keeps_existing_files() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("original.md");
        let output = directory.path().join("copy.txt");
        let original = "# 帳票\n\n[表示する名前](https://example.invalid/private)\n";
        std::fs::write(&source, original).unwrap();
        let mut service = Service::new(
            &[directory.path().to_path_buf()],
            false,
            crate::Limits::default(),
        );
        let args = json!({ "path": source, "output_path": output, "level": 4 });
        let result = service.call("doc_sanitize_copy", &args).unwrap();
        let bytes = std::fs::read(&output).unwrap();
        assert_eq!(bytes, "帳票\n表示する名前\n".as_bytes());
        assert_eq!(result["level"], 4);
        assert_eq!(result["input_sha256"], sha256_hex(original.as_bytes()));
        assert_eq!(result["output_sha256"], sha256_hex(&bytes));
        assert!(service.call("doc_sanitize_copy", &args).is_err());
        assert_eq!(std::fs::read(&output).unwrap(), bytes);
        assert_eq!(std::fs::read(&source).unwrap(), original.as_bytes());
    }

    #[test]
    fn editable_copy_disables_external_links_and_keeps_the_document_editable() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("original.docx");
        let output = directory.path().join("copy.docx");
        let original = ibis_formats::markdown::import_markdown_to_docx_bytes(
            "# 配送票\n\n[表示名](https://example.invalid/source) **太字**\n".as_bytes(),
        )
        .unwrap();
        std::fs::write(&source, &original).unwrap();
        let mut service = Service::new(
            &[directory.path().to_path_buf()],
            false,
            crate::Limits::default(),
        );
        let args = json!({ "path": source, "output_path": output, "level": 1 });
        let report = service.call("doc_sanitize_copy", &args).unwrap();
        let bytes = std::fs::read(&output).unwrap();
        assert_eq!(report["changes"]["disabled_external_links"], 1);
        assert_eq!(report["policy_version"], EDITABLE_POLICY_VERSION);
        assert_eq!(report["input_sha256"], sha256_hex(&original));
        assert_eq!(report["output_sha256"], sha256_hex(&bytes));
        let document = ibis_formats::open(bytes).unwrap();
        let markdown =
            ibis_formats::markdown::export_presentation_to_markdown(&document.presentation)
                .unwrap();
        assert!(
            markdown.contains("配送票")
                && markdown.contains("表示名")
                && markdown.contains("**太字**"),
            "{markdown}"
        );
        assert!(!markdown.contains("example.invalid"));
        assert!(service.call("doc_sanitize_copy", &args).is_err());
        assert_eq!(std::fs::read(&source).unwrap(), original);
    }

    #[test]
    fn editable_copy_refuses_an_external_template_without_creating_output() {
        use ibis_ooxml::package::{Package, SaveOptions};
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("original.docx");
        let output = directory.path().join("copy.docx");
        let bytes = ibis_formats::markdown::import_markdown_to_docx_bytes(b"# Archive").unwrap();
        let mut package = Package::open(bytes).unwrap();
        package.add_relationship("word/document.xml",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate",
            "https://example.invalid/template", true).unwrap();
        std::fs::write(&source, package.save(SaveOptions::default()).unwrap()).unwrap();
        let mut service = Service::new(
            &[directory.path().to_path_buf()],
            false,
            crate::Limits::default(),
        );
        let args = json!({ "path": source, "output_path": output, "level": 1 });
        let error = service.call("doc_sanitize_copy", &args).unwrap_err();
        assert!(
            error.message.contains("Unsupported external relationship"),
            "{error}"
        );
        assert!(!output.exists());
    }

    #[test]
    fn editable_copy_checks_the_word_namespace_of_field_instructions() {
        use ibis_ooxml::package::{Package, SaveOptions};
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("original.docx");
        let output = directory.path().join("copy.docx");
        let bytes = ibis_formats::markdown::import_markdown_to_docx_bytes(b"# Archive").unwrap();
        let mut package = Package::open(bytes).unwrap();
        package.set_bytes("word/document.xml", br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:other="urn:fixture"><w:body><w:p><w:fldSimple other:instr="PAGE" w:instr="UNSUPPORTED"><w:r><w:t>Cached</w:t></w:r></w:fldSimple></w:p></w:body></w:document>"#.to_vec());
        std::fs::write(&source, package.save(SaveOptions::default()).unwrap()).unwrap();
        let mut service = Service::new(
            &[directory.path().to_path_buf()],
            false,
            crate::Limits::default(),
        );
        let args = json!({ "path": source, "output_path": output, "level": 1 });
        let error = service.call("doc_sanitize_copy", &args).unwrap_err();
        assert!(error.message.contains("Unsupported Word field"), "{error}");
        assert!(!output.exists());
    }

    #[test]
    fn unavailable_level_produces_no_file() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("original.txt");
        let output = directory.path().join("copy.txt");
        std::fs::write(&source, "Original").unwrap();
        let mut service = Service::new(
            &[directory.path().to_path_buf()],
            false,
            crate::Limits::default(),
        );
        for level in [2, 3] {
            let args = json!({ "path": source, "output_path": output, "level": level });
            assert!(service.call("doc_sanitize_copy", &args).is_err());
            assert!(!output.exists());
        }
    }

    #[test]
    fn extracts_word_content_through_the_existing_reader() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("original.docx");
        let output = directory.path().join("copy.txt");
        let original = ibis_formats::markdown::import_markdown_to_docx_bytes(
            "# 配送票\n\n[表示名](https://example.invalid/source)\n".as_bytes(),
        )
        .unwrap();
        std::fs::write(&source, &original).unwrap();
        let mut service = Service::new(
            &[directory.path().to_path_buf()],
            false,
            crate::Limits::default(),
        );
        service
            .call(
                "doc_sanitize_copy",
                &json!({ "path": source, "output_path": output, "level": 4 }),
            )
            .unwrap();
        let text = std::fs::read_to_string(&output).unwrap();
        assert!(
            text.contains("配送票") && text.contains("表示名"),
            "{text:?}"
        );
        assert!(!text.contains("example.invalid"), "{text:?}");
        assert_eq!(std::fs::read(&source).unwrap(), original);
    }

    #[test]
    fn extracts_pdf_text_layer_and_rejects_locked_pdfs_without_output() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("original.pdf");
        let output = directory.path().join("copy.txt");
        let locked_output = directory.path().join("locked.txt");
        let mut service = Service::new(
            &[directory.path().to_path_buf()],
            false,
            crate::Limits::default(),
        );
        let text_pdf = include_bytes!("../../ibis-pdf/tests/fixtures/non-embedded-cjk-fonts.pdf");
        std::fs::write(&source, text_pdf).unwrap();
        service
            .call(
                "doc_sanitize_copy",
                &json!({ "path": source, "output_path": output, "level": 4 }),
            )
            .unwrap();
        let extracted = std::fs::read_to_string(&output).unwrap();
        assert!(
            extracted.contains("日本語の文字が表示されるか確認します。"),
            "{extracted:?}"
        );

        let locked_pdf =
            include_bytes!("../../ibis-pdf/tests/fixtures/encrypted/aes-256-user-password.pdf");
        std::fs::write(&source, locked_pdf).unwrap();
        let error = service
            .call(
                "doc_sanitize_copy",
                &json!({ "path": source, "output_path": locked_output, "level": 4 }),
            )
            .unwrap_err();
        assert_eq!(error.code, "needs_password");
        assert!(!locked_output.exists());
    }

    #[test]
    fn extracts_workbook_cells_and_slide_text() {
        let directory = tempfile::tempdir().unwrap();
        let mut service = Service::new(
            &[directory.path().to_path_buf()],
            false,
            crate::Limits::default(),
        );
        let workbook = ibis_formats::markdown::import_markdown_to_xlsx_bytes(
            b"| Header | Amount |\n| --- | --- |\n| Item | 42 |\n",
        )
        .unwrap();
        let slides = ibis_formats::markdown::import_markdown_to_pptx_bytes(
            b"---\nmarp: true\n---\n# Slide title\n\nSlide text\n",
        )
        .unwrap();
        for (extension, bytes, first, second) in [
            ("xlsx", workbook, "Header", "42"),
            ("pptx", slides, "Slide title", "Slide text"),
        ] {
            let source = directory.path().join(format!("input.{extension}"));
            let output = directory.path().join(format!("{extension}.txt"));
            std::fs::write(&source, bytes).unwrap();
            service
                .call(
                    "doc_sanitize_copy",
                    &json!({ "path": source, "output_path": output, "level": 4 }),
                )
                .unwrap();
            let extracted = std::fs::read_to_string(&output).unwrap();
            assert!(
                extracted.contains(first) && extracted.contains(second),
                "{extracted:?}"
            );
        }
    }
}
