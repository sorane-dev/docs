// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for pre-publication risk inspection and sanitization
//! of OOXML (`.docx`, `.xlsx`, `.pptx`) and PDF files.

use std::fs;

use ibis_formats::sanitize::{SanitizeOptions, inspect_ooxml_risks, sanitize_ooxml};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, boolean, object, string};
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

fn inspect_risks(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["xlsx", "docx", "pptx"],
        true,
    )?;
    let bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let report = inspect_ooxml_risks(&bytes).map_err(ToolError::invalid)?;
    serde_json::to_value(report).map_err(|e| ToolError::new("internal", e.to_string()))
}

fn sanitize(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["xlsx", "docx", "pptx"],
        true,
    )?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("xlsx");
    let out_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        &[ext],
        false,
    )?;

    let defaults = SanitizeOptions::default();
    let opts = SanitizeOptions {
        strip_metadata: args
            .get("strip_metadata")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.strip_metadata),
        remove_comments: args
            .get("remove_comments")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.remove_comments),
        remove_hidden_sheets: args
            .get("remove_hidden_sheets")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.remove_hidden_sheets),
        remove_hidden_rows_cols: args
            .get("remove_hidden_rows_cols")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.remove_hidden_rows_cols),
        accept_tracked_changes: args
            .get("accept_tracked_changes")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.accept_tracked_changes),
        remove_speaker_notes: args
            .get("remove_speaker_notes")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.remove_speaker_notes),
    };

    let bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let (out_bytes, res) = sanitize_ooxml(&bytes, opts).map_err(ToolError::invalid)?;
    fs::write(&out_path, &out_bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_path.display())))?;

    Ok(json!({
        "written": out_path.display().to_string(),
        "bytes": out_bytes.len(),
        "result": res,
    }))
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "doc_inspect_risks",
            description: "Inspect an OOXML file (.xlsx, .docx, .pptx) before external publication for author/company metadata, hidden sheets/rows/columns, comments, tracked changes, speaker notes, and masked PII candidates (email, JP phone, My Number).",
            access: Access::Read,
            returns_content: true,
            schema: &|| object(&[("path", string("Readable .xlsx, .docx, or .pptx file path."))], &["path"]),
            run: inspect_risks,
        },
        Tool {
            name: "doc_sanitize",
            description: "Sanitize an OOXML file (.xlsx, .docx, .pptx) before external publication by stripping metadata, comments, hidden sheets/rows/columns, tracked changes, and/or speaker notes.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source .xlsx, .docx, or .pptx file path.")),
                        ("output_path", string("Destination file path (same extension).")),
                        ("strip_metadata", boolean("Clear creator, lastModifiedBy, company, manager, and custom props (default true).")),
                        ("remove_comments", boolean("Remove comments and threaded comments (default true).")),
                        ("remove_hidden_sheets", boolean("Remove hidden and veryHidden worksheets in XLSX (default true).")),
                        ("remove_hidden_rows_cols", boolean("Remove hidden rows and columns in XLSX (default false).")),
                        ("accept_tracked_changes", boolean("Accept insertions and remove deletions in DOCX (default true).")),
                        ("remove_speaker_notes", boolean("Remove speaker notes in PPTX (default false).")),
                    ],
                    &["path", "output_path"],
                )
            },
            run: sanitize,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    #[test]
    fn tools_sanitize_inspect_and_clean() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("in.xlsx");
        let dst = dir.path().join("out.xlsx");

        let mut w = Writer::new();
        w.add("[Content_Types].xml", EntryMeta::new(), br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#).unwrap();
        w.add("docProps/core.xml", EntryMeta::new(), br#"<?xml version="1.0"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>Clerk</dc:creator></cp:coreProperties>"#).unwrap();
        w.add("xl/workbook.xml", EntryMeta::new(), br#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheets><sheet name="A" sheetId="1"/><sheet name="B" sheetId="2" state="hidden"/></sheets></workbook>"#).unwrap();
        fs::write(&src, w.finish().unwrap()).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let r1 = inspect_risks(&mut svc, &json!({"path": src.to_str().unwrap()})).unwrap();
        assert_eq!(r1["hidden_sheets"], json!(["B"]));
        assert_eq!(r1["metadata"]["creator"], "Clerk");

        let s1 = sanitize(&mut svc, &json!({"path": src.to_str().unwrap(), "output_path": dst.to_str().unwrap()})).unwrap();
        assert_eq!(s1["result"]["removed_hidden_sheets"], 1);

        let r2 = inspect_risks(&mut svc, &json!({"path": dst.to_str().unwrap()})).unwrap();
        assert_eq!(r2["hidden_sheets"], json!([]));
        assert!(r2["metadata"]["creator"].is_null());
    }
}
