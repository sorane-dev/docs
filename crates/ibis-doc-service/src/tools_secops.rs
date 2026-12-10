// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for SecOps workflows:
//! - `app_get_static_triage`: pre-open static security triage for OOXML, CSV, and PDF
//! - `app_export_sarif_review`: export SARIF v2.1.0 scan into a reviewable XLSX ledger
//! - `app_refresh_sarif_review`: refresh an existing SARIF XLSX ledger with a newer scan
//! - `app_export_openvex`: export OpenVEX v0.2.0 JSON from a reviewed SBOM/OSV XLSX

use std::fs;

use ibis_formats::sbom_review::{
    export_openvex_from_workbook, refresh_sarif_review_xlsx, sarif_review_xlsx,
};
use ibis_formats::static_triage::{triage_csv_bytes, triage_ooxml_bytes, triage_pdf_bytes};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, object, string};
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

fn get_static_triage(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["docx", "xlsx", "pptx", "docm", "xlsm", "pptm", "csv", "pdf"],
        true,
    )?;
    let bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let report = match ext.as_str() {
        "csv" => triage_csv_bytes(&bytes),
        "pdf" => triage_pdf_bytes(&bytes),
        _ => triage_ooxml_bytes(&bytes).map_err(ToolError::invalid)?,
    };
    let markdown = report.to_markdown();
    let mut val =
        serde_json::to_value(&report).map_err(|e| ToolError::new("internal", e.to_string()))?;
    val["markdown"] = json!(markdown);
    Ok(val)
}

fn export_sarif_review(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let sarif_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("sarif_path")?,
        &["sarif", "json"],
        true,
    )?;
    let out_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("out_path")?,
        &["xlsx"],
        false,
    )?;
    let bytes = fs::read(&sarif_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", sarif_path.display())))?;
    let name = sarif_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("scan.sarif");
    let xlsx = sarif_review_xlsx((name, &bytes)).map_err(ToolError::invalid)?;
    fs::write(&out_path, &xlsx)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", out_path.display())))?;
    Ok(json!({
        "out_path": out_path.to_string_lossy(),
        "bytes": xlsx.len(),
    }))
}

fn refresh_sarif_review(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let wb_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("workbook_path")?,
        &["xlsx"],
        true,
    )?;
    let sarif_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("sarif_path")?,
        &["sarif", "json"],
        true,
    )?;
    let out_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("out_path")?,
        &["xlsx"],
        false,
    )?;
    let wb_bytes = fs::read(&wb_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", wb_path.display())))?;
    let opened = ibis_formats::open(wb_bytes).map_err(|e| ToolError::invalid(e.to_string()))?;
    let sarif_bytes = fs::read(&sarif_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", sarif_path.display())))?;
    let name = sarif_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("scan.sarif");
    let xlsx = refresh_sarif_review_xlsx(&opened.presentation, (name, &sarif_bytes))
        .map_err(ToolError::invalid)?;
    fs::write(&out_path, &xlsx)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", out_path.display())))?;
    Ok(json!({
        "out_path": out_path.to_string_lossy(),
        "bytes": xlsx.len(),
    }))
}

fn export_openvex(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let wb_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("workbook_path")?,
        &["xlsx"],
        true,
    )?;
    let out_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("out_path")?,
        &["json"],
        false,
    )?;
    let author = args
        .get("author")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("soraneDocs");
    let timestamp = args
        .get("timestamp")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("2026-01-01T00:00:00Z");

    let wb_bytes = fs::read(&wb_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", wb_path.display())))?;
    let opened = ibis_formats::open(wb_bytes).map_err(|e| ToolError::invalid(e.to_string()))?;
    let vex_json = export_openvex_from_workbook(&opened.presentation, author, timestamp)
        .map_err(ToolError::invalid)?;
    fs::write(&out_path, vex_json.as_bytes())
        .map_err(|e| ToolError::invalid(format!("{}: {e}", out_path.display())))?;
    Ok(json!({
        "out_path": out_path.to_string_lossy(),
        "bytes": vex_json.len(),
    }))
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "app_get_static_triage",
            description: "Statically inspect an untrusted OOXML, CSV, or PDF file before opening: detects remote templates, VBA/OLE/ActiveX, veryHidden sheets, formula injection, and PDF JavaScript/Launch/OpenAction.",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[(
                        "path",
                        string("Path to a .docx, .xlsx, .pptx, .docm, .xlsm, .pptm, .csv, or .pdf file."),
                    )],
                    &["path"],
                )
            },
            run: get_static_triage,
        },
        Tool {
            name: "app_export_sarif_review",
            description: "Export a SARIF v2.1.0 scan JSON into a reviewable XLSX workbook with Owner/Due date/Decision/Rationale/Evidence tracking columns.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("sarif_path", string("Path to a SARIF v2.1.0 .sarif or .json file.")),
                        ("out_path", string("Destination .xlsx file path.")),
                    ],
                    &["sarif_path", "out_path"],
                )
            },
            run: export_sarif_review,
        },
        Tool {
            name: "app_refresh_sarif_review",
            description: "Refresh an existing SARIF review XLSX workbook with a newer SARIF v2.1.0 scan while preserving human triage annotations.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("workbook_path", string("Path to the existing SARIF review .xlsx workbook.")),
                        ("sarif_path", string("Path to the newer SARIF v2.1.0 .sarif or .json file.")),
                        ("out_path", string("Destination .xlsx file path.")),
                    ],
                    &["workbook_path", "sarif_path", "out_path"],
                )
            },
            run: refresh_sarif_review,
        },
        Tool {
            name: "app_export_openvex",
            description: "Export an OpenVEX v0.2.0 JSON document from a reviewed SBOM/OSV XLSX workbook.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("workbook_path", string("Path to a reviewed SBOM/OSV .xlsx workbook.")),
                        ("out_path", string("Destination OpenVEX .json file path.")),
                        ("author", string("Optional VEX author identifier.")),
                        ("timestamp", string("Optional RFC 3339 timestamp.")),
                    ],
                    &["workbook_path", "out_path"],
                )
            },
            run: export_openvex,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;

    #[test]
    fn secops_tools_triage_csv_and_export_sarif() {
        let dir = tempfile::tempdir().unwrap();
        let csv_path = dir.path().join("evil.csv");
        fs::write(&csv_path, b"col\n=cmd|'/C calc'!A0\n").unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let triage = get_static_triage(&mut svc, &json!({"path": csv_path.to_str().unwrap()})).unwrap();
        assert_eq!(triage["risk_level"], "High");
        assert!(triage["markdown"].as_str().unwrap().contains("CSV Formula Injection"));

        let sarif_path = dir.path().join("scan.sarif");
        let out_xlsx = dir.path().join("review.xlsx");
        fs::write(
            &sarif_path,
            json!({
                "version": "2.1.0",
                "runs": [{
                    "tool": {"driver": {"name": "Trivy"}},
                    "results": [{"ruleId": "CVE-2026-1", "message": {"text": "Test"}}]
                }]
            })
            .to_string(),
        )
        .unwrap();
        let res = export_sarif_review(
            &mut svc,
            &json!({
                "sarif_path": sarif_path.to_str().unwrap(),
                "out_path": out_xlsx.to_str().unwrap()
            }),
        )
        .unwrap();
        assert!(res["bytes"].as_u64().unwrap() > 1000);
        assert!(out_xlsx.exists());
    }
}
