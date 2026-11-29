// SPDX-License-Identifier: AGPL-3.0-only
//! Unified read-only Markdown extraction tool across Office, PDF, and legacy document formats.

use serde_json::{Value, json};

use crate::catalog::{Access, Tool, integer, object, string};
use crate::service::{Args, Service};
use crate::{ToolError, paths};

const EXTRACTABLE_EXTENSIONS: &[&str] = &[
    "pdf", "jtd", "jtt", "jttc", "hwp", "hwpx", "wpd", "wp6", "uot", "epub", "odt", "ott", "ods",
    "ots", "odp", "otp", "docx", "docm", "dotx", "dotm", "doc", "dot", "xlsx", "xlsm", "xlsb",
    "xls", "csv", "tsv", "tab", "pptx", "pptm", "ppsx", "ppsm", "ppt", "md", "markdown",
    "ifc", "gml", "citygml", "idml", "etax", "xtx", "mpp", "mpx", "mspdi", "xsn", "xml",
    "pub", "kml", "kmz", "gpx", "vsd", "one", "onepkg", "onetoc2", "pages", "numbers", "key",
    "stl", "obj", "glb", "ics", "vcf", "p7s", "lzh", "7z", "eml", "dat",
];

const CONVERTIBLE_INPUT_EXTENSIONS: &[&str] = &[
    "mpp", "mpx", "mspdi", "xml", "idml", "pub", "vsd", "pages", "numbers", "key",
    "jhd", "hanako", "jsd", "sanshiro",
];

const OFFICE_OUTPUT_EXTENSIONS: &[&str] = &["docx", "xlsx", "pptx"];

const DEFAULT_MAX_CHARS: usize = 32_000;
const MAX_CHARS_LIMIT: usize = 120_000;

const TOOLS: &[Tool] = &[
    Tool {
        name: "doc_extract_markdown",
        description: "Extract readable Markdown/text from Office, PDF, Ichitaro (.jtd), HWP/HWPX, WordPerfect (.wpd), UOF (.uot), EPUB, ODF, BIM/GIS (.ifc/.gml/.kml/.kmz/.gpx), DTP (.idml/.pub/.vsd), MS Project (.mpp/.mpx), InfoPath (.xsn/.xml), e-Tax (.xtx), OneNote (.one/.onepkg), iWork (.pages/.numbers/.key), 3D (.stl/.obj/.glb), PIM/signatures (.ics/.vcf/.p7s), archives (.lzh/.7z), or emails (.eml/.dat) with character pagination.",
        access: Access::Read,
        returns_content: true,
        schema: &|| {
            object(
                &[
                    (
                        "path",
                        string("Path to a local document file under an allowed folder."),
                    ),
                    (
                        "offset",
                        integer("Starting character offset (default 0). Pass next_offset for the next page."),
                    ),
                    (
                        "max_chars",
                        integer("Maximum characters to return (default 32000, maximum 120000)."),
                    ),
                ],
                &["path"],
            )
        },
        run: extract_markdown,
    },
    Tool {
        name: "doc_convert_to_office",
        description: "Convert an extended format (.mpp/.mpx/MSPDI .xml -> .xlsx, .idml/.pub/.vsd/.key -> .pptx, .numbers -> .xlsx, .pages -> .docx, etc.) into a native OOXML file.",
        access: Access::File,
        returns_content: false,
        schema: &|| {
            object(
                &[
                    (
                        "path",
                        string("Path to the source file under an allowed folder."),
                    ),
                    (
                        "output_path",
                        string("Destination path ending in .docx, .xlsx, or .pptx under an allowed folder."),
                    ),
                ],
                &["path", "output_path"],
            )
        },
        run: convert_to_office,
    },
];

pub(crate) fn tools() -> &'static [Tool] {
    TOOLS
}

fn extract_markdown(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &["path", "offset", "max_chars"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, EXTRACTABLE_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path)
        .map_err(|e| ToolError::new("io_error", e.to_string()))?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a regular document file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Document exceeds the file size limit",
        ));
    }
    let offset = args
        .get("offset")
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(0);
    let max_chars = args
        .get("max_chars")
        .and_then(Value::as_u64)
        .map(|v| (v as usize).clamp(1, MAX_CHARS_LIMIT))
        .unwrap_or(DEFAULT_MAX_CHARS);

    let data = std::fs::read(&path).map_err(|e| ToolError::new("io_error", e.to_string()))?;
    let ext = path.extension().and_then(|e| e.to_str());

    let (format, full_markdown, page_count) =
        if ext.is_some_and(|e| e.eq_ignore_ascii_case("pdf")) || data.starts_with(b"%PDF-") {
            let mut container = ibis_pdf::PdfContainer::from_bytes(std::sync::Arc::<[u8]>::from(data))
                .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
            let mut page_count = 0usize;
            let mut out = String::new();
            ibis_pdf::interpret::visit_text_scenes(&mut container, |scene| {
                if page_count > 0 {
                    out.push_str("\n\n---\n\n");
                }
                let text = scene.text_index.plain_text();
                out.push_str(text.trim_end());
                page_count += 1;
                Ok(())
            })
            .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
            ("pdf", out, Some(page_count))
        } else if ext.is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "odt" | "ott" | "ods" | "ots" | "odp" | "otp")) {
            let pres = ibis_odf::read(&data)
                .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
            let md = ibis_formats::markdown::export_presentation_to_markdown(&pres)
                .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
            ("odf", md, None)
        } else if ext.is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "jtd" | "jtt" | "jttc")) {
            let pres = ibis_jtd::read(&data)
                .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
            let md = ibis_formats::markdown::export_presentation_to_markdown(&pres)
                .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
            ("jtd", md, None)
        } else {
            let extracted = ibis_formats::extract::extract_to_markdown(ext, &data)
                .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
            (extracted.format, extracted.markdown, extracted.page_count)
        };

    let total_chars = full_markdown.chars().count();
    let slice: String = full_markdown
        .chars()
        .skip(offset)
        .take(max_chars)
        .collect();
    let returned_chars = slice.chars().count();
    let next_offset = offset.saturating_add(returned_chars);
    let truncated = next_offset < total_chars;

    let mut out = json!({
        "format": format,
        "total_chars": total_chars,
        "offset": offset,
        "next_offset": if truncated { Value::from(next_offset) } else { Value::Null },
        "truncated": truncated,
        "markdown": slice,
    });
    if let Some(pages) = page_count {
        out["page_count"] = json!(pages);
    }
    Ok(out)
}

fn convert_to_office(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &["path", "output_path", "expected_revision"])?;
    let src_path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, CONVERTIBLE_INPUT_EXTENSIONS, true)?;
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("output_path")?, OFFICE_OUTPUT_EXTENSIONS, false)?;
    let metadata = std::fs::metadata(&src_path)
        .map_err(|e| ToolError::new("io_error", e.to_string()))?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a regular source file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Document exceeds the file size limit",
        ));
    }

    let data = std::fs::read(&src_path).map_err(|e| ToolError::new("io_error", e.to_string()))?;
    let opened = if ibis_formats::ms_project::is_ms_project(&data) {
        ibis_formats::ms_project::open_workbook(&data)
    } else if ibis_formats::idml::is_idml(&data) {
        ibis_formats::idml::open_presentation(&data)
    } else if ibis_formats::publisher::is_publisher(&data) {
        ibis_formats::publisher::open_presentation(&data)
    } else if ibis_formats::vsd::is_vsd(&data) {
        ibis_formats::vsd::open_presentation(&data)
    } else if ibis_formats::iwork::is_iwork(&data) {
        ibis_formats::iwork::open_iwork(&data)
    } else {
        ibis_formats::open(data)
    }
    .map_err(|e| ToolError::new("convert_error", e.to_string()))?;
    let kind = ibis_formats::Kind::of(&opened.presentation);
    let expected_ext = match kind {
        ibis_formats::Kind::Document => "docx",
        ibis_formats::Kind::Workbook => "xlsx",
        ibis_formats::Kind::Presentation => "pptx",
        ibis_formats::Kind::Pdf => {
            return Err(ToolError::new(
                "unsupported_operation",
                "cannot convert PDF source directly to OOXML",
            ));
        }
    };
    let out_ext = out_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if out_ext != expected_ext {
        return Err(ToolError::invalid(format!(
            "source converts to .{expected_ext}, but output_path has .{out_ext}"
        )));
    }
    let bytes = opened
        .source
        .save(&opened.presentation, ibis_formats::SaveOptions::default())
        .map_err(|e| ToolError::new("convert_error", e.to_string()))?;
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| ToolError::new("io_error", e.to_string()))?;
    }
    std::fs::write(&out_path, &bytes).map_err(|e| ToolError::new("io_error", e.to_string()))?;

    Ok(json!({
        "source": src_path.display().to_string(),
        "output": out_path.display().to_string(),
        "target_format": expected_ext,
        "bytes": bytes.len(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_and_convert_extended_formats() {
        let dir = tempfile::tempdir().unwrap();
        let ifc_path = dir.path().join("model.ifc");
        std::fs::write(
            &ifc_path,
            "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n#1=IFCPROJECT('0',$,'MCP Tower',$,$,$,$,$,$);\nENDSEC;\nEND-ISO-10303-21;\n",
        )
        .unwrap();

        let mspdi_path = dir.path().join("plan.xml");
        std::fs::write(
            &mspdi_path,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Project xmlns="http://schemas.microsoft.com/project">
  <Title>MCP Schedule</Title>
  <Tasks>
    <Task><UID>1</UID><ID>1</ID><Name>Design</Name><Start>2026-05-01T09:00:00</Start><Finish>2026-05-03T18:00:00</Finish><PercentComplete>50</PercentComplete></Task>
  </Tasks>
</Project>"#,
        )
        .unwrap();

        let xlsx_out = dir.path().join("plan.xlsx");

        let mut service = Service::new(&[dir.path().to_path_buf()], false, crate::Limits::default());
        let extracted = service
            .call(
                "doc_extract_markdown",
                &json!({ "path": ifc_path.to_str().unwrap() }),
            )
            .unwrap();
        assert_eq!(extracted["format"], "ifc");
        assert!(extracted["markdown"].as_str().unwrap().contains("MCP Tower"));

        let converted = service
            .call(
                "doc_convert_to_office",
                &json!({
                    "path": mspdi_path.to_str().unwrap(),
                    "output_path": xlsx_out.to_str().unwrap(),
                }),
            )
            .unwrap();
        assert_eq!(converted["target_format"], "xlsx");
        assert!(xlsx_out.is_file());
        let opened = ibis_formats::open(std::fs::read(&xlsx_out).unwrap()).unwrap();
        assert_eq!(ibis_formats::Kind::of(&opened.presentation), ibis_formats::Kind::Workbook);
    }
}
