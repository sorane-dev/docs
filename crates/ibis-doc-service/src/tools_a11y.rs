// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for WCAG 2.1 AA / DS-671-2 accessibility linting
//! (Markdown, DOCX, PPTX, XLSX), non-destructive DOCX restyling, W3C DTCG token
//! import, and PDF/UA (ISO 14289) inspection & metadata stamping.

use std::fs;
use std::path::{Path, PathBuf};

use ibis_formats::design_system::import_dtcg_json;
use ibis_formats::design_system_lint::{
    RestyleOptions, lint_chart_palette_cud, lint_flow_document, lint_markdown_document,
    lint_presentation, lint_theme_contrast, lint_workbook, resolve_design_system_theme,
    restyle_docx_with_design_system,
};
use ibis_pdf::pdfua::{PdfUaStampOptions, inspect as inspect_pdfua_container, stamp_metadata};
use ibis_pdf::{PdfContainer, SaveMode};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, boolean, object, string};
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

const A11Y_LINT_EXTS: &[&str] = &["md", "markdown", "docx", "pptx", "xlsx"];
const DOCX_EXTS: &[&str] = &["docx"];
const PDF_EXTS: &[&str] = &["pdf"];
const JSON_EXTS: &[&str] = &["json"];

fn pdfua_report_json(report: &ibis_pdf::pdfua::PdfUaReport) -> Value {
    json!({
        "meets_baseline": report.meets_baseline(),
        "meets_tagged_pdfua": report.meets_tagged_pdfua(),
        "declared_profile": report.declared_profile(),
        "declared_part": report.declared_part,
        "lang": report.lang,
        "marked": report.marked,
        "has_struct_tree": report.has_struct_tree,
        "has_parent_tree": report.has_parent_tree,
        "struct_roles": report.struct_roles,
        "display_doc_title": report.display_doc_title,
        "has_outlines": report.has_outlines,
        "has_title": report.has_title,
        "issues": report.issues(),
    })
}

fn a11y_lint_document(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let ds_override = args.opt_str("design_system")?;

    if let Some(raw_md) = args.opt_str("markdown")? {
        let report = lint_markdown_document(raw_md, None, None)
            .map_err(|e| ToolError::invalid(format!("design-system lint failed: {e}")))?;
        return Ok(json!({
            "source": "<inline>",
            "format": "markdown",
            "compliant": report.is_compliant(),
            "report": report,
        }));
    }

    let path_str = args.str_arg("path")?;
    let real = paths::resolve(&service.allow_dirs, path_str, A11Y_LINT_EXTS, true)?;
    let ext = real
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let base_dir = real.parent().map(Path::to_path_buf);

    if matches!(ext.as_str(), "md" | "markdown") {
        let text = fs::read_to_string(&real)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", real.display())))?;
        let report = lint_markdown_document(&text, base_dir.as_deref(), None)
            .map_err(|e| ToolError::invalid(format!("design-system lint failed: {e}")))?;
        return Ok(json!({
            "source": real.display().to_string(),
            "format": "markdown",
            "compliant": report.is_compliant(),
            "report": report,
        }));
    }

    let ds_name = ds_override.unwrap_or("dads");
    let theme = resolve_design_system_theme(ds_name, base_dir.as_deref(), None)
        .map_err(|e| ToolError::invalid(format!("design system '{ds_name}': {e}")))?;
    let bytes = fs::read(&real)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", real.display())))?;
    let opened = ibis_formats::save::open(bytes)
        .map_err(|e| ToolError::invalid(format!("failed to open {}: {e}", real.display())))?;

    let (format_label, report) = match ext.as_str() {
        "docx" => {
            let flow = opened
                .presentation
                .flow
                .as_ref()
                .ok_or_else(|| ToolError::invalid("document does not contain flow content"))?;
            ("docx", lint_flow_document(flow, &theme, ds_name))
        }
        "pptx" => (
            "pptx",
            lint_presentation(&opened.presentation, Some(&theme), ds_name),
        ),
        "xlsx" => (
            "xlsx",
            lint_workbook(&opened.presentation, Some(&theme), ds_name),
        ),
        other => {
            return Err(ToolError::invalid(format!("unsupported format: {other}")));
        }
    };

    Ok(json!({
        "source": real.display().to_string(),
        "format": format_label,
        "compliant": report.is_compliant(),
        "report": report,
    }))
}

fn a11y_restyle_docx(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let input_path = paths::resolve(&service.allow_dirs, args.str_arg("input_path")?, DOCX_EXTS, true)?;
    let output_path = paths::resolve(&service.allow_dirs, args.str_arg("output_path")?, DOCX_EXTS, false)?;
    let ds_name = args.opt_str("design_system")?.unwrap_or("dads");
    let reset_runs = args.opt_bool("reset_direct_run_formatting")?.unwrap_or(false);

    let bytes = fs::read(&input_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", input_path.display())))?;
    let base_dir: Option<PathBuf> = input_path.parent().map(Path::to_path_buf);

    let (out_bytes, report) = restyle_docx_with_design_system(
        &bytes,
        ds_name,
        base_dir.as_deref(),
        None,
        &RestyleOptions {
            reset_direct_run_formatting: reset_runs,
        },
    )
    .map_err(|e| ToolError::invalid(format!("restyle failed: {e}")))?;

    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", parent.display())))?;
    }
    fs::write(&output_path, &out_bytes)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", output_path.display())))?;

    Ok(json!({
        "input_path": input_path.display().to_string(),
        "output_path": output_path.display().to_string(),
        "bytes_written": out_bytes.len(),
        "report": report,
    }))
}

fn a11y_inspect_pdfua(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let real = paths::resolve(&service.allow_dirs, args.str_arg("path")?, PDF_EXTS, true)?;
    let bytes = fs::read(&real)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", real.display())))?;
    let mut container = PdfContainer::from_bytes(bytes)
        .map_err(|e| ToolError::invalid(format!("failed to parse PDF: {e}")))?;
    let report = inspect_pdfua_container(&mut container)
        .map_err(|e| ToolError::invalid(format!("PDF/UA inspection failed: {e}")))?;
    Ok(json!({
        "path": real.display().to_string(),
        "pdfua": pdfua_report_json(&report),
    }))
}

fn a11y_stamp_pdfua(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let input_path = paths::resolve(&service.allow_dirs, args.str_arg("input_path")?, PDF_EXTS, true)?;
    let output_path = paths::resolve(&service.allow_dirs, args.str_arg("output_path")?, PDF_EXTS, false)?;
    let title = args.str_arg("title")?;
    let lang = args.opt_str("lang")?.unwrap_or("ja-JP");
    let pdfua_part = args.opt_str("pdfua_part")?.unwrap_or("1");
    let ensure_struct_tree = args.opt_bool("ensure_struct_tree")?.unwrap_or(true);

    let bytes = fs::read(&input_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", input_path.display())))?;
    let mut container = PdfContainer::from_bytes(bytes)
        .map_err(|e| ToolError::invalid(format!("failed to parse PDF: {e}")))?;
    let report = stamp_metadata(
        &mut container,
        &PdfUaStampOptions {
            title: title.to_string(),
            lang: lang.to_string(),
            pdfua_part: pdfua_part.to_string(),
            ensure_struct_tree,
        },
    )
    .map_err(|e| ToolError::invalid(format!("PDF/UA stamp failed: {e}")))?;

    let saved = container
        .save(SaveMode::Incremental)
        .map_err(|e| ToolError::invalid(format!("PDF save failed: {e}")))?;
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", parent.display())))?;
    }
    fs::write(&output_path, &saved)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", output_path.display())))?;

    Ok(json!({
        "input_path": input_path.display().to_string(),
        "output_path": output_path.display().to_string(),
        "bytes_written": saved.len(),
        "pdfua": pdfua_report_json(&report),
    }))
}

fn a11y_import_dtcg_tokens(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let (raw_json, source_label) = if let Some(p) = args.opt_str("path")? {
        let real = paths::resolve(&service.allow_dirs, p, JSON_EXTS, true)?;
        let text = fs::read_to_string(&real)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", real.display())))?;
        (text, real.display().to_string())
    } else if let Some(inline) = args.opt_str("json")? {
        (inline.to_string(), "<inline>".to_string())
    } else {
        return Err(ToolError::invalid("either 'path' or 'json' must be provided"));
    };

    let tokens = import_dtcg_json(&raw_json)
        .map_err(|e| ToolError::invalid(format!("DTCG token import failed: {e}")))?;
    let theme = tokens
        .to_theme()
        .map_err(|e| ToolError::invalid(format!("DTCG theme resolution failed: {e}")))?;

    let mut diagnostics = lint_theme_contrast(&theme);
    diagnostics.extend(lint_chart_palette_cud(&theme));

    Ok(json!({
        "source": source_label,
        "name": tokens.name,
        "colors": {
            "primary": format!("#{:06X}", theme.primary.0),
            "secondary": format!("#{:06X}", theme.secondary.0),
            "surface": format!("#{:06X}", theme.surface.0),
            "text": format!("#{:06X}", theme.text.0),
            "semantic": {
                "info": format!("#{:06X}", theme.semantic.info.0),
                "success": format!("#{:06X}", theme.semantic.success.0),
                "warning": format!("#{:06X}", theme.semantic.warning.0),
                "danger": format!("#{:06X}", theme.semantic.danger.0),
            },
        },
        "typography": {
            "body_font": theme.body_font,
            "heading_font": theme.heading_font,
            "body_size_pt": f64::from(theme.body_size_hp) / 100.0,
        },
        "diagnostics": diagnostics,
    }))
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "a11y_lint_document",
            description: "Lint a Markdown, DOCX, PPTX, or XLSX document against WCAG 2.1 AA, DS-671-2, CUD colour-blindness, and design-system governance rules.",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("path", string("Path to a .md, .docx, .pptx, or .xlsx file.")),
                        ("markdown", string("Inline Markdown text (alternative to 'path').")),
                        ("design_system", string("Design system name (e.g. 'dads', 'gov-uk', 'uswds', 'carbon', 'material', 'academic'). Defaults to frontmatter or 'dads'.")),
                    ],
                    &[],
                )
            },
            run: a11y_lint_document,
        },
        Tool {
            name: "a11y_restyle_docx",
            description: "Non-destructively restyle an existing .docx file onto a built-in or custom design system with WCAG 2.1 AA contrast & table header defaults.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("input_path", string("Source .docx file path.")),
                        ("output_path", string("Destination .docx file path.")),
                        ("design_system", string("Target design system name (default 'dads').")),
                        ("reset_direct_run_formatting", boolean("When true, clears direct run font/colour overrides on body paragraphs.")),
                    ],
                    &["input_path", "output_path"],
                )
            },
            run: a11y_restyle_docx,
        },
        Tool {
            name: "a11y_inspect_pdfua",
            description: "Inspect a PDF file for PDF/UA (ISO 14289) accessibility compliance (/Lang, /MarkInfo, /StructTreeRoot, /DisplayDocTitle, /Outlines, /Info /Title, XMP pdfuaid).",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(&[("path", string("Path to a .pdf file."))], &["path"])
            },
            run: a11y_inspect_pdfua,
        },
        Tool {
            name: "a11y_stamp_pdfua",
            description: "Stamp PDF/UA catalog accessibility metadata (/Lang, /ViewerPreferences /DisplayDocTitle, /MarkInfo /Marked, optional root /StructTreeRoot, XMP pdfuaid & dc:title) onto a PDF.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("input_path", string("Source .pdf file path.")),
                        ("output_path", string("Destination .pdf file path.")),
                        ("title", string("Document title written to XMP dc:title.")),
                        ("lang", string("BCP 47 document language (default 'ja-JP').")),
                        ("pdfua_part", string("PDF/UA part identifier in XMP (default '1').")),
                        ("ensure_struct_tree", boolean("When true (default), ensures /MarkInfo /Marked true and a root /StructTreeRoot.")),
                    ],
                    &["input_path", "output_path", "title"],
                )
            },
            run: a11y_stamp_pdfua,
        },
        Tool {
            name: "a11y_import_dtcg_tokens",
            description: "Import a W3C Design Tokens Community Group (.tokens.json) file and validate its WCAG 2.1 AA contrast and CUD chart palette.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Path to a W3C DTCG .json file.")),
                        ("json", string("Inline DTCG JSON string (alternative to 'path').")),
                    ],
                    &[],
                )
            },
            run: a11y_import_dtcg_tokens,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;

    #[test]
    fn mcp_a11y_tools_lint_dtcg_and_pdfua_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        // 1. Markdown WCAG lint
        let lint = svc
            .call(
                "a11y_lint_document",
                &json!({
                    "markdown": "---\ndesign_system: dads\nds_number: DS-671.2\n---\n\n## H2 start\n\n[こちら](https://example.go.jp)\n"
                }),
            )
            .expect("a11y_lint_document");
        assert_eq!(lint["format"], "markdown");
        let codes: Vec<&str> = lint["report"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(codes.contains(&"DS-STR-002"));
        assert!(codes.contains(&"DS-A11Y-003"));

        // 2. W3C DTCG import + WCAG/CUD validation
        let dtcg = svc
            .call(
                "a11y_import_dtcg_tokens",
                &json!({
                    "json": r##"{"$name":"gov","color":{"$type":"color","brand":{"primary":{"$value":"#0017C1"}},"surface":{"$value":"#FFFFFF"},"text":{"$value":"#1A1A1C"}}}"##
                }),
            )
            .expect("a11y_import_dtcg_tokens");
        assert_eq!(dtcg["colors"]["primary"], "#0017C1");

        // 3. PDF/UA stamp + inspect roundtrip
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>",
        ];
        let mut raw_pdf = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(raw_pdf.len());
            raw_pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
        }
        let xref_pos = raw_pdf.len();
        raw_pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
        for off in offsets {
            raw_pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        raw_pdf.extend_from_slice(
            format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n", objects.len() + 1)
                .as_bytes(),
        );
        let in_pdf = dir.path().join("raw.pdf");
        let out_pdf = dir.path().join("tagged.pdf");
        fs::write(&in_pdf, &raw_pdf).unwrap();

        let before = svc
            .call("a11y_inspect_pdfua", &json!({ "path": in_pdf.display().to_string() }))
            .expect("inspect raw pdf");
        assert_eq!(before["pdfua"]["meets_baseline"], false);

        let stamped = svc
            .call(
                "a11y_stamp_pdfua",
                &json!({
                    "input_path": in_pdf.display().to_string(),
                    "output_path": out_pdf.display().to_string(),
                    "title": "DS-671.2 ガイドブック",
                    "lang": "ja-JP",
                }),
            )
            .expect("stamp pdfua");
        assert_eq!(stamped["pdfua"]["meets_baseline"], true);
        assert_eq!(stamped["pdfua"]["declared_profile"], "PDF/UA-1");

        let after = svc
            .call("a11y_inspect_pdfua", &json!({ "path": out_pdf.display().to_string() }))
            .expect("inspect stamped pdf");
        assert_eq!(after["pdfua"]["meets_baseline"], true);
        assert_eq!(after["pdfua"]["lang"], "ja-JP");
    }
}
