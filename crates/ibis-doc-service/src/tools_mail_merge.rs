// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for generic DOCX mail merge from CSV (UTF-8 / Shift_JIS)
//! or XLSX rosters.

use std::fs;
use std::path::PathBuf;

use ibis_formats::mail_merge::{
    extract_docx_placeholders, mail_merge_docx_combined, mail_merge_docx_individual,
    read_merge_records_csv, read_merge_records_xlsx,
};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, object, string};
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

fn list_fields(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(&service.allow_dirs, args.str_arg("template_path")?, &["docx"], true)?;
    let bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let fields = extract_docx_placeholders(&bytes).map_err(ToolError::invalid)?;
    Ok(json!({
        "template_path": path.display().to_string(),
        "fields": fields,
    }))
}

fn mail_merge(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let tpl_path =
        paths::resolve(&service.allow_dirs, args.str_arg("template_path")?, &["docx"], true)?;
    let data_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("data_path")?,
        &["csv", "xlsx"],
        true,
    )?;
    let mode = args.opt_str("output_mode")?.unwrap_or("combined_docx");

    let tpl_bytes = fs::read(&tpl_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", tpl_path.display())))?;
    let data_bytes = fs::read(&data_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", data_path.display())))?;

    let ext = data_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let records = match ext.as_str() {
        "csv" => read_merge_records_csv(&data_bytes).map_err(ToolError::invalid)?,
        "xlsx" => {
            let sheet = args.opt_str("sheet")?;
            read_merge_records_xlsx(&data_bytes, sheet).map_err(ToolError::invalid)?
        }
        _ => return Err(ToolError::invalid("data_path must be .csv or .xlsx")),
    };

    match mode {
        "combined_docx" => {
            let out_path = paths::resolve(
                &service.allow_dirs,
                args.str_arg("output_path")?,
                &["docx"],
                false,
            )?;
            let (out_bytes, report) =
                mail_merge_docx_combined(&tpl_bytes, &records).map_err(ToolError::invalid)?;
            fs::write(&out_path, &out_bytes)
                .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_path.display())))?;
            Ok(json!({
                "mode": "combined_docx",
                "written": out_path.display().to_string(),
                "bytes": out_bytes.len(),
                "record_count": report.record_count,
                "fields_found": report.fields_found,
                "replacements_applied": report.replacements_applied,
            }))
        }
        "individual_docx" => {
            let out_dir_raw = args.str_arg("output_dir")?;
            let pattern = args
                .opt_str("filename_pattern")?
                .unwrap_or("merged_{index}.docx");
            let (docs, report) =
                mail_merge_docx_individual(&tpl_bytes, &records).map_err(ToolError::invalid)?;
            let mut written = Vec::with_capacity(docs.len());
            for (idx, (rec, bytes)) in records.iter().zip(docs.into_iter()).enumerate() {
                let mut fname = pattern.replace("{index}", &(idx + 1).to_string());
                for (k, v) in rec {
                    let safe_val: String = v
                        .chars()
                        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
                        .collect();
                    fname = fname.replace(&format!("{{{k}}}"), safe_val.trim());
                }
                if !fname.ends_with(".docx") {
                    fname.push_str(".docx");
                }
                let candidate = PathBuf::from(out_dir_raw).join(&fname);
                let out_path = paths::resolve(
                    &service.allow_dirs,
                    &candidate.display().to_string(),
                    &["docx"],
                    false,
                )?;
                if let Some(parent) = out_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                fs::write(&out_path, &bytes).map_err(|e| {
                    ToolError::new("internal", format!("{}: {e}", out_path.display()))
                })?;
                written.push(out_path.display().to_string());
            }
            Ok(json!({
                "mode": "individual_docx",
                "written_files": written,
                "record_count": report.record_count,
                "fields_found": report.fields_found,
                "replacements_applied": report.replacements_applied,
            }))
        }
        other => Err(ToolError::invalid(format!(
            "unsupported output_mode '{other}' (expected combined_docx or individual_docx)"
        ))),
    }
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "docx_list_merge_fields",
            description: "List all {{field}} mail-merge placeholders in a DOCX template (including split Word runs).",
            access: Access::Read,
            returns_content: true,
            schema: &|| object(&[("template_path", string("Readable .docx template path."))], &["template_path"]),
            run: list_fields,
        },
        Tool {
            name: "docx_mail_merge",
            description: "Generate merged DOCX document(s) from a .docx template with {{field}} placeholders (supports |wareki, |sama, |onchu) and a UTF-8/Shift_JIS .csv or .xlsx roster.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("template_path", string("Readable .docx template path.")),
                        ("data_path", string("Readable .csv (UTF-8/Shift_JIS) or .xlsx data path.")),
                        ("sheet", string("Optional worksheet name when data_path is .xlsx.")),
                        ("output_mode", json!({"enum": ["combined_docx", "individual_docx"], "description": "Output one combined DOCX with page breaks (default) or one DOCX per record."})),
                        ("output_path", string("Destination .docx file path for combined_docx mode.")),
                        ("output_dir", string("Destination directory for individual_docx mode.")),
                        ("filename_pattern", string("Filename pattern for individual_docx mode (default 'merged_{index}.docx'; supports {field} placeholders).")),
                    ],
                    &["template_path", "data_path"],
                )
            },
            run: mail_merge,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    #[test]
    fn tools_mail_merge_csv_combined() {
        let dir = tempfile::tempdir().unwrap();
        let tpl = dir.path().join("notice.docx");
        let csv = dir.path().join("roster.csv");
        let out = dir.path().join("merged.docx");

        let mut w = Writer::new();
        w.add("[Content_Types].xml", EntryMeta::new(), br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#).unwrap();
        w.add("_rels/.rels", EntryMeta::new(), br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#).unwrap();
        w.add("word/document.xml", EntryMeta::new(), br#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>{{name|sama}} ({{date|wareki}})</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#).unwrap();
        fs::write(&tpl, w.finish().unwrap()).unwrap();
        fs::write(&csv, "name,date\n田中,2026-12-01\n鈴木,2026-12-02\n").unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let f = list_fields(&mut svc, &json!({"template_path": tpl.to_str().unwrap()})).unwrap();
        assert_eq!(f["fields"], json!(["date", "name"]));

        let res = mail_merge(
            &mut svc,
            &json!({
                "template_path": tpl.to_str().unwrap(),
                "data_path": csv.to_str().unwrap(),
                "output_mode": "combined_docx",
                "output_path": out.to_str().unwrap(),
            }),
        )
        .unwrap();
        assert_eq!(res["record_count"], 2);
        assert!(out.exists());
    }
}
