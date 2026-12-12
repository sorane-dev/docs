// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for SecOps workflows:
//! - `app_get_static_triage`: pre-open static security triage for OOXML, CSV, and PDF
//! - `app_export_sarif_review`: export SARIF v2.1.0 scan into a reviewable XLSX ledger
//! - `app_refresh_sarif_review`: refresh an existing SARIF XLSX ledger with a newer scan
//! - `app_export_openvex`: export OpenVEX v0.2.0 JSON from a reviewed SBOM/OSV XLSX

use std::collections::BTreeMap;
use std::fs;

use ibis_formats::sbom_review::{
    ComplianceProfile, LedgerProfile, aggregate_migration_ledgers, audit_signed_documents_xlsx,
    cbom_compliance_with_diff_xlsx, certificate_expiry_alerts_xlsx, check_cbom_compliance,
    enrich_hosts_from_csv, export_exception_requests_markdown, export_openvex_from_workbook,
    generate_oss_intake_review_xlsx, generate_profile_ledger_xlsx,
    generate_third_party_notices_markdown, parse_crypto_config_to_cbom, parse_tls_scan_bytes,
    pqc_milestone_progress_markdown, pre_share_sanitization_checklist_markdown,
    refresh_profile_ledger_xlsx, refresh_sarif_review_xlsx, rollup_snapshot_csv,
    cbom_sshsig_public_key, rollup_snapshot_xlsx, sarif_review_xlsx, sign_cbom_sshsig,
    tls_hosts_to_cbom_json,
    tls_posture_summary_xlsx, triage_license_and_export_xlsx, verify_cbom_sshsig,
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

fn export_tls_cbom(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let scan_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("scan_path")?,
        &["json", "xml"],
        true,
    )?;
    let out_cbom_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("out_cbom_path")?,
        &["json"],
        false,
    )?;
    let scan_bytes = fs::read(&scan_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", scan_path.display())))?;
    let mut hosts = parse_tls_scan_bytes(&scan_bytes).map_err(ToolError::invalid)?;

    if let Some(csv_arg) = args.get("hosts_csv_path").and_then(|v| v.as_str()) {
        let csv_path = paths::resolve(&service.allow_dirs, csv_arg, &["csv"], true)?;
        let csv_bytes = fs::read(&csv_path)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", csv_path.display())))?;
        enrich_hosts_from_csv(&mut hosts, &csv_bytes).map_err(ToolError::invalid)?;
    }

    let label = scan_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("tls-scan");
    let cbom = tls_hosts_to_cbom_json(&hosts, label).map_err(ToolError::invalid)?;
    fs::write(&out_cbom_path, &cbom)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", out_cbom_path.display())))?;

    let mut summary_written = None;
    if let Some(xlsx_arg) = args.get("out_summary_xlsx").and_then(|v| v.as_str()) {
        let xlsx_path = paths::resolve(&service.allow_dirs, xlsx_arg, &["xlsx"], false)?;
        let xlsx = tls_posture_summary_xlsx(&hosts).map_err(ToolError::invalid)?;
        fs::write(&xlsx_path, &xlsx)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", xlsx_path.display())))?;
        summary_written = Some(xlsx_path.to_string_lossy().to_string());
    }

    Ok(json!({
        "hosts": hosts.len(),
        "out_cbom_path": out_cbom_path.to_string_lossy(),
        "out_summary_xlsx": summary_written,
    }))
}

fn export_pqc_plan(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let cbom_path = paths::resolve(&service.allow_dirs, args.str_arg("cbom_path")?, &["json"], true)?;
    let profile_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("profile_path")?,
        &["yaml", "yml", "json"],
        true,
    )?;
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("out_path")?, &["xlsx"], false)?;

    let cbom_bytes = fs::read(&cbom_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", cbom_path.display())))?;
    let profile_yaml = fs::read_to_string(&profile_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", profile_path.display())))?;
    let profile = LedgerProfile::from_yaml_str(&profile_yaml).map_err(ToolError::invalid)?;

    let mut overrides = BTreeMap::new();
    if let Some(sys) = args.get("system_name").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        overrides.insert("system_name".to_string(), sys.to_string());
    }
    if let Some(crit) = args.get("critical_system").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        overrides.insert("critical_system".to_string(), crit.to_string());
    }

    let name = cbom_path.file_name().and_then(|n| n.to_str()).unwrap_or("cbom.json");
    let xlsx = generate_profile_ledger_xlsx((name, &cbom_bytes), &profile, &overrides)
        .map_err(ToolError::invalid)?;
    fs::write(&out_path, &xlsx)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", out_path.display())))?;

    Ok(json!({
        "out_path": out_path.to_string_lossy(),
        "bytes": xlsx.len(),
    }))
}

fn refresh_pqc_plan(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let wb_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("workbook_path")?,
        &["xlsx"],
        true,
    )?;
    let cbom_path = paths::resolve(&service.allow_dirs, args.str_arg("cbom_path")?, &["json"], true)?;
    let profile_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("profile_path")?,
        &["yaml", "yml", "json"],
        true,
    )?;
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("out_path")?, &["xlsx"], false)?;

    let wb_bytes = fs::read(&wb_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", wb_path.display())))?;
    let opened = ibis_formats::open(wb_bytes).map_err(|e| ToolError::invalid(e.to_string()))?;
    let cbom_bytes = fs::read(&cbom_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", cbom_path.display())))?;
    let profile_yaml = fs::read_to_string(&profile_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", profile_path.display())))?;
    let profile = LedgerProfile::from_yaml_str(&profile_yaml).map_err(ToolError::invalid)?;

    let name = cbom_path.file_name().and_then(|n| n.to_str()).unwrap_or("cbom.json");
    let xlsx = refresh_profile_ledger_xlsx(&opened.presentation, (name, &cbom_bytes), &profile)
        .map_err(ToolError::invalid)?;
    fs::write(&out_path, &xlsx)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", out_path.display())))?;

    Ok(json!({
        "out_path": out_path.to_string_lossy(),
        "bytes": xlsx.len(),
    }))
}

fn export_cbom_check(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let cbom_path = paths::resolve(&service.allow_dirs, args.str_arg("cbom_path")?, &["json"], true)?;
    let profile_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("profile_path")?,
        &["yaml", "yml", "json"],
        true,
    )?;
    let cbom_bytes = fs::read(&cbom_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", cbom_path.display())))?;
    let prev_bytes = if let Some(prev_arg) = args.get("prev_cbom_path").and_then(|v| v.as_str()) {
        let p = paths::resolve(&service.allow_dirs, prev_arg, &["json"], true)?;
        Some(fs::read(&p).map_err(|e| ToolError::invalid(format!("{}: {e}", p.display())))?)
    } else {
        None
    };
    let profile_yaml = fs::read_to_string(&profile_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", profile_path.display())))?;
    let profile = ComplianceProfile::from_yaml_str(&profile_yaml).map_err(ToolError::invalid)?;

    let report = check_cbom_compliance(&cbom_bytes, &profile).map_err(ToolError::invalid)?;
    let mut xlsx_written = None;
    if let Some(out_arg) = args.get("out_xlsx_path").and_then(|v| v.as_str()) {
        let out_path = paths::resolve(&service.allow_dirs, out_arg, &["xlsx"], false)?;
        let xlsx = cbom_compliance_with_diff_xlsx(&cbom_bytes, prev_bytes.as_deref(), &profile)
            .map_err(ToolError::invalid)?;
        fs::write(&out_path, &xlsx)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", out_path.display())))?;
        xlsx_written = Some(out_path.to_string_lossy().to_string());
    }

    let markdown = report.to_markdown();
    let mut val = serde_json::to_value(&report).map_err(|e| ToolError::new("internal", e.to_string()))?;
    val["markdown"] = json!(markdown);
    val["out_xlsx_path"] = json!(xlsx_written);
    Ok(val)
}

fn export_pqc_rollup(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let paths_arr = args
        .get("workbook_paths")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ToolError::invalid("workbook_paths array is required"))?;
    let out_xlsx = paths::resolve(
        &service.allow_dirs,
        args.str_arg("out_xlsx_path")?,
        &["xlsx"],
        false,
    )?;
    let as_of = args
        .get("as_of_date")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("2027-07-01");

    let mut loaded: Vec<(String, Vec<u8>)> = Vec::with_capacity(paths_arr.len());
    for item in paths_arr {
        let raw = item
            .as_str()
            .ok_or_else(|| ToolError::invalid("workbook_paths entries must be strings"))?;
        let p = paths::resolve(&service.allow_dirs, raw, &["xlsx"], true)?;
        let bytes = fs::read(&p).map_err(|e| ToolError::invalid(format!("{}: {e}", p.display())))?;
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("ledger.xlsx").to_string();
        loaded.push((name, bytes));
    }
    let refs: Vec<(&str, &[u8])> = loaded.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
    let snap = aggregate_migration_ledgers(&refs, as_of).map_err(ToolError::invalid)?;
    let xlsx = rollup_snapshot_xlsx(&snap, None).map_err(ToolError::invalid)?;
    fs::write(&out_xlsx, &xlsx)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", out_xlsx.display())))?;

    let mut csv_written = None;
    if let Some(csv_arg) = args.get("out_csv_path").and_then(|v| v.as_str()) {
        let csv_path = paths::resolve(&service.allow_dirs, csv_arg, &["csv"], false)?;
        let csv = rollup_snapshot_csv(&snap);
        fs::write(&csv_path, csv.as_bytes())
            .map_err(|e| ToolError::invalid(format!("{}: {e}", csv_path.display())))?;
        csv_written = Some(csv_path.to_string_lossy().to_string());
    }

    Ok(json!({
        "total_systems": snap.total_systems,
        "total_assets": snap.total_assets,
        "out_xlsx_path": out_xlsx.to_string_lossy(),
        "out_csv_path": csv_written,
    }))
}

fn export_third_party_notices(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let sbom_path = paths::resolve(&service.allow_dirs, args.str_arg("sbom_path")?, &["json"], true)?;
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("out_path")?, &["md"], false)?;
    let sbom_bytes = fs::read(&sbom_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", sbom_path.display())))?;
    let md = generate_third_party_notices_markdown(&sbom_bytes).map_err(ToolError::invalid)?;
    fs::write(&out_path, md.as_bytes())
        .map_err(|e| ToolError::invalid(format!("{}: {e}", out_path.display())))?;
    Ok(json!({
        "out_path": out_path.to_string_lossy(),
        "bytes": md.len(),
    }))
}

fn export_pqc_exceptions(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let wb_path = paths::resolve(&service.allow_dirs, args.str_arg("workbook_path")?, &["xlsx"], true)?;
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("out_path")?, &["md"], false)?;
    let wb_bytes = fs::read(&wb_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", wb_path.display())))?;
    let md = export_exception_requests_markdown(&wb_bytes).map_err(ToolError::invalid)?;
    fs::write(&out_path, md.as_bytes())
        .map_err(|e| ToolError::invalid(format!("{}: {e}", out_path.display())))?;
    Ok(json!({
        "out_path": out_path.to_string_lossy(),
        "bytes": md.len(),
    }))
}

fn export_oss_intake(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let old_path = paths::resolve(&service.allow_dirs, args.str_arg("old_lock_path")?, &["lock", "json", "txt"], true)?;
    let new_path = paths::resolve(&service.allow_dirs, args.str_arg("new_lock_path")?, &["lock", "json", "txt"], true)?;
    let sbom_path = paths::resolve(&service.allow_dirs, args.str_arg("sbom_path")?, &["json"], true)?;
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("out_path")?, &["xlsx"], false)?;
    let old_bytes = fs::read(&old_path).map_err(|e| ToolError::invalid(format!("{}: {e}", old_path.display())))?;
    let new_bytes = fs::read(&new_path).map_err(|e| ToolError::invalid(format!("{}: {e}", new_path.display())))?;
    let sbom_bytes = fs::read(&sbom_path).map_err(|e| ToolError::invalid(format!("{}: {e}", sbom_path.display())))?;
    let xlsx = generate_oss_intake_review_xlsx(&old_bytes, &new_bytes, &sbom_bytes).map_err(ToolError::invalid)?;
    fs::write(&out_path, &xlsx).map_err(|e| ToolError::invalid(format!("{}: {e}", out_path.display())))?;
    Ok(json!({ "out_path": out_path.to_string_lossy(), "bytes": xlsx.len() }))
}

fn export_license_triage(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let sbom_path = paths::resolve(&service.allow_dirs, args.str_arg("sbom_path")?, &["json"], true)?;
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("out_path")?, &["xlsx"], false)?;
    let sbom_bytes = fs::read(&sbom_path).map_err(|e| ToolError::invalid(format!("{}: {e}", sbom_path.display())))?;
    let xlsx = triage_license_and_export_xlsx(&sbom_bytes).map_err(ToolError::invalid)?;
    fs::write(&out_path, &xlsx).map_err(|e| ToolError::invalid(format!("{}: {e}", out_path.display())))?;
    Ok(json!({ "out_path": out_path.to_string_lossy(), "bytes": xlsx.len() }))
}

fn export_signed_doc_audit(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let doc_list = args
        .get("doc_paths")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ToolError::invalid("doc_paths must be an array of file paths"))?;
    if doc_list.is_empty() {
        return Err(ToolError::invalid("doc_paths must not be empty"));
    }
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("out_path")?, &["xlsx"], false)?;
    let mut loaded: Vec<(String, Vec<u8>)> = Vec::with_capacity(doc_list.len());
    for item in doc_list {
        let raw = item.as_str().ok_or_else(|| ToolError::invalid("doc_paths entries must be strings"))?;
        let p = paths::resolve(&service.allow_dirs, raw, &["pdf", "docx", "xlsx", "pptx", "p7s", "sig"], true)?;
        let bytes = fs::read(&p).map_err(|e| ToolError::invalid(format!("{}: {e}", p.display())))?;
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("doc").to_string();
        loaded.push((name, bytes));
    }
    let refs: Vec<(&str, &[u8])> = loaded.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
    let xlsx = audit_signed_documents_xlsx(&refs).map_err(ToolError::invalid)?;
    fs::write(&out_path, &xlsx).map_err(|e| ToolError::invalid(format!("{}: {e}", out_path.display())))?;
    Ok(json!({ "out_path": out_path.to_string_lossy(), "documents": refs.len(), "bytes": xlsx.len() }))
}

fn get_pqc_milestone(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let cbom_path = paths::resolve(&service.allow_dirs, args.str_arg("cbom_path")?, &["json"], true)?;
    let cbom_bytes = fs::read(&cbom_path).map_err(|e| ToolError::invalid(format!("{}: {e}", cbom_path.display())))?;
    let md = pqc_milestone_progress_markdown(&cbom_bytes).map_err(ToolError::invalid)?;
    let mut out_written = None;
    if let Some(out_arg) = args.get("out_path").and_then(|v| v.as_str()) {
        let out_path = paths::resolve(&service.allow_dirs, out_arg, &["md"], false)?;
        fs::write(&out_path, md.as_bytes()).map_err(|e| ToolError::invalid(format!("{}: {e}", out_path.display())))?;
        out_written = Some(out_path.to_string_lossy().to_string());
    }
    Ok(json!({ "markdown": md, "out_path": out_written }))
}

fn parse_ed25519_seed32(raw: &[u8]) -> Result<[u8; 32], ToolError> {
    if raw.len() == 32 {
        let mut out = [0u8; 32];
        out.copy_from_slice(raw);
        return Ok(out);
    }
    let text = std::str::from_utf8(raw)
        .map_err(|_| ToolError::invalid("key_seed_path must contain 32 raw bytes or 64 hex chars"))?
        .trim();
    if text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut out = [0u8; 32];
        for i in 0..32 {
            out[i] = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16)
                .map_err(|e| ToolError::invalid(format!("invalid hex seed: {e}")))?;
        }
        return Ok(out);
    }
    Err(ToolError::invalid("key_seed_path must contain 32 raw bytes or 64 hex chars"))
}

fn export_cbom_sshsig(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let cbom_path = paths::resolve(&service.allow_dirs, args.str_arg("cbom_path")?, &["json"], true)?;
    let seed_path = paths::resolve(&service.allow_dirs, args.str_arg("key_seed_path")?, &["key", "seed", "txt", "bin"], true)?;
    let out_sig_path = paths::resolve(&service.allow_dirs, args.str_arg("out_sig_path")?, &["sig"], false)?;
    let cbom_bytes = fs::read(&cbom_path).map_err(|e| ToolError::invalid(format!("{}: {e}", cbom_path.display())))?;
    let seed_raw = fs::read(&seed_path).map_err(|e| ToolError::invalid(format!("{}: {e}", seed_path.display())))?;
    let seed = parse_ed25519_seed32(&seed_raw)?;
    let (sig, fingerprint) = sign_cbom_sshsig(&cbom_bytes, &seed).map_err(ToolError::invalid)?;
    let pubkey = cbom_sshsig_public_key(&seed);
    fs::write(&out_sig_path, sig.as_bytes()).map_err(|e| ToolError::invalid(format!("{}: {e}", out_sig_path.display())))?;
    let mut out_pub_written = None;
    if let Some(pub_arg) = args.get("out_pub_path").and_then(|v| v.as_str()) {
        let pub_path = paths::resolve(&service.allow_dirs, pub_arg, &["pub", "txt"], false)?;
        fs::write(&pub_path, format!("{pubkey}\n").as_bytes())
            .map_err(|e| ToolError::invalid(format!("{}: {e}", pub_path.display())))?;
        out_pub_written = Some(pub_path.to_string_lossy().to_string());
    }
    Ok(json!({
        "out_sig_path": out_sig_path.to_string_lossy(),
        "out_pub_path": out_pub_written,
        "pubkey": pubkey,
        "fingerprint": fingerprint,
    }))
}

fn get_cbom_sshsig_verify(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let cbom_path = paths::resolve(&service.allow_dirs, args.str_arg("cbom_path")?, &["json"], true)?;
    let sig_path = paths::resolve(&service.allow_dirs, args.str_arg("sig_path")?, &["sig"], true)?;
    let cbom_bytes = fs::read(&cbom_path).map_err(|e| ToolError::invalid(format!("{}: {e}", cbom_path.display())))?;
    let sig_bytes = fs::read(&sig_path).map_err(|e| ToolError::invalid(format!("{}: {e}", sig_path.display())))?;
    let allowed = match args.get("allowed_signers_path").and_then(|v| v.as_str()) {
        Some(raw) => {
            let p = paths::resolve(&service.allow_dirs, raw, &["txt", "pub", "allowed_signers"], true)?;
            Some(fs::read_to_string(&p).map_err(|e| ToolError::invalid(format!("{}: {e}", p.display())))?)
        }
        None => None,
    };
    let verified = verify_cbom_sshsig(&cbom_bytes, &sig_bytes, allowed.as_deref()).map_err(ToolError::invalid)?;
    Ok(json!({ "verified": verified }))
}

fn export_config_cbom(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let cfg_path = paths::resolve(&service.allow_dirs, args.str_arg("config_path")?, &["conf", "cnf", "txt", "cfg"], true)?;
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("out_path")?, &["json"], false)?;
    let text = fs::read_to_string(&cfg_path).map_err(|e| ToolError::invalid(format!("{}: {e}", cfg_path.display())))?;
    let name = cfg_path.file_name().and_then(|n| n.to_str()).unwrap_or("crypto.conf");
    let cbom = parse_crypto_config_to_cbom(name, &text).map_err(ToolError::invalid)?;
    fs::write(&out_path, &cbom).map_err(|e| ToolError::invalid(format!("{}: {e}", out_path.display())))?;
    Ok(json!({ "out_path": out_path.to_string_lossy(), "bytes": cbom.len() }))
}

fn export_cert_expiry(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let cbom_path = paths::resolve(&service.allow_dirs, args.str_arg("cbom_path")?, &["json"], true)?;
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("out_path")?, &["xlsx"], false)?;
    let as_of = args.get("as_of_date").and_then(|v| v.as_str()).unwrap_or("2026-12-10");
    let cbom_bytes = fs::read(&cbom_path).map_err(|e| ToolError::invalid(format!("{}: {e}", cbom_path.display())))?;
    let xlsx = certificate_expiry_alerts_xlsx(&cbom_bytes, as_of).map_err(ToolError::invalid)?;
    fs::write(&out_path, &xlsx).map_err(|e| ToolError::invalid(format!("{}: {e}", out_path.display())))?;
    Ok(json!({ "out_path": out_path.to_string_lossy(), "bytes": xlsx.len() }))
}

fn get_preshare_sanitize(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, &["json", "xlsx"], true)?;
    let bytes = fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("artifact");
    let md = pre_share_sanitization_checklist_markdown(name, &bytes).map_err(ToolError::invalid)?;
    Ok(json!({ "markdown": md }))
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
        Tool {
            name: "app_export_tls_cbom",
            description: "Normalize sslyze JSON, testssl.sh JSON, or sslscan XML into a CycloneDX 1.6 CBOM JSON and optional TLS posture summary XLSX, enriched with an optional host metadata CSV.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("scan_path", string("Path to sslyze JSON, testssl.sh JSON, or sslscan XML.")),
                        ("out_cbom_path", string("Destination CycloneDX 1.6 CBOM .json path.")),
                        ("hosts_csv_path", string("Optional host metadata .csv path (host, system_name, owner, group).")),
                        ("out_summary_xlsx", string("Optional TLS posture summary .xlsx output path.")),
                    ],
                    &["scan_path", "out_cbom_path"],
                )
            },
            run: export_tls_cbom,
        },
        Tool {
            name: "app_export_pqc_plan",
            description: "Generate a data-driven PQC migration plan XLSX workbook from a CycloneDX CBOM JSON and an external LedgerProfile YAML.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("cbom_path", string("Path to CycloneDX 1.6 CBOM .json.")),
                        ("profile_path", string("Path to LedgerProfile .yaml/.yml/.json.")),
                        ("out_path", string("Destination .xlsx file path.")),
                        ("system_name", string("Optional system_name initial value.")),
                        ("critical_system", string("Optional critical_system initial value.")),
                    ],
                    &["cbom_path", "profile_path", "out_path"],
                )
            },
            run: export_pqc_plan,
        },
        Tool {
            name: "app_refresh_pqc_plan",
            description: "Refresh an existing PQC migration plan XLSX workbook with a newer CycloneDX CBOM while preserving carried-forward annotations.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("workbook_path", string("Path to the existing PQC migration plan .xlsx workbook.")),
                        ("cbom_path", string("Path to the newer CycloneDX 1.6 CBOM .json.")),
                        ("profile_path", string("Path to LedgerProfile .yaml/.yml/.json.")),
                        ("out_path", string("Destination .xlsx file path.")),
                    ],
                    &["workbook_path", "cbom_path", "profile_path", "out_path"],
                )
            },
            run: refresh_pqc_plan,
        },
        Tool {
            name: "app_export_cbom_check",
            description: "Validate a CycloneDX CBOM JSON against an external ComplianceProfile YAML and optionally write a findings XLSX workbook.",
            access: Access::File,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("cbom_path", string("Path to CycloneDX CBOM .json.")),
                        ("profile_path", string("Path to ComplianceProfile .yaml/.yml/.json.")),
                        ("prev_cbom_path", string("Optional previous CBOM .json to include a CBOM Diff sheet.")),
                        ("out_xlsx_path", string("Optional destination .xlsx findings report path.")),
                    ],
                    &["cbom_path", "profile_path"],
                )
            },
            run: export_cbom_check,
        },
        Tool {
            name: "app_export_pqc_rollup",
            description: "Aggregate multiple PQC migration plan XLSX workbooks into a cross-system KPI summary XLSX and optional CSV.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        (
                            "workbook_paths",
                            json!({
                                "type": "array",
                                "description": "Array of migration plan .xlsx file paths.",
                                "items": string("Path to .xlsx")
                            }),
                        ),
                        ("out_xlsx_path", string("Destination rollup .xlsx path.")),
                        ("out_csv_path", string("Optional destination rollup .csv path.")),
                        ("as_of_date", string("Optional YYYY-MM-DD cutoff date for overdue checks.")),
                    ],
                    &["workbook_paths", "out_xlsx_path"],
                )
            },
            run: export_pqc_rollup,
        },
        Tool {
            name: "app_export_third_party_notices",
            description: "Generate a THIRD-PARTY-NOTICES.md attribution file from a CycloneDX or SPDX JSON SBOM.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("sbom_path", string("Path to CycloneDX or SPDX .json SBOM.")),
                        ("out_path", string("Destination .md file path.")),
                    ],
                    &["sbom_path", "out_path"],
                )
            },
            run: export_third_party_notices,
        },
        Tool {
            name: "app_export_pqc_exceptions",
            description: "Extract PQC exception-candidate rows from a migration plan .xlsx workbook into a Markdown approval request draft.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("workbook_path", string("Path to a PQC migration plan .xlsx workbook.")),
                        ("out_path", string("Destination .md file path.")),
                    ],
                    &["workbook_path", "out_path"],
                )
            },
            run: export_pqc_exceptions,
        },
        Tool {
            name: "app_export_oss_intake",
            description: "Generate an OSPO OSS intake review XLSX workbook combining lockfile diff and SBOM license triage.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("old_lock_path", string("Path to previous Cargo.lock or package-lock.json.")),
                        ("new_lock_path", string("Path to new Cargo.lock or package-lock.json.")),
                        ("sbom_path", string("Path to CycloneDX SBOM .json.")),
                        ("out_path", string("Destination .xlsx file path.")),
                    ],
                    &["old_lock_path", "new_lock_path", "sbom_path", "out_path"],
                )
            },
            run: export_oss_intake,
        },
        Tool {
            name: "app_export_license_triage",
            description: "Triage SPDX licenses in a CycloneDX SBOM JSON (Permissive / Weak-Copyleft / Copyleft / Unknown) into an XLSX workbook.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("sbom_path", string("Path to CycloneDX SBOM .json.")),
                        ("out_path", string("Destination .xlsx file path.")),
                    ],
                    &["sbom_path", "out_path"],
                )
            },
            run: export_license_triage,
        },
        Tool {
            name: "app_export_signed_doc_audit",
            description: "Audit signed PDF / OOXML / CMS documents for PQC re-signing and long-term validation (LTV) readiness into an XLSX workbook.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        (
                            "doc_paths",
                            json!({
                                "type": "array",
                                "description": "Array of signed PDF/OOXML/CMS file paths.",
                                "items": string("Path to document")
                            }),
                        ),
                        ("out_path", string("Destination .xlsx file path.")),
                    ],
                    &["doc_paths", "out_path"],
                )
            },
            run: export_signed_doc_audit,
        },
        Tool {
            name: "app_get_pqc_milestone",
            description: "Compute a PQC migration milestone readiness summary in Markdown from a CycloneDX CBOM JSON.",
            access: Access::File,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("cbom_path", string("Path to CycloneDX CBOM .json.")),
                        ("out_path", string("Optional destination .md file path.")),
                    ],
                    &["cbom_path"],
                )
            },
            run: get_pqc_milestone,
        },
        Tool {
            name: "app_export_cbom_sshsig",
            description: "Sign a CycloneDX CBOM JSON with an Ed25519 SSHSIG detached signature (namespace = cbom).",
            access: Access::File,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("cbom_path", string("Path to CycloneDX CBOM .json.")),
                        ("key_seed_path", string("Path to 32-byte raw or 64-char hex Ed25519 seed file.")),
                        ("out_sig_path", string("Destination .sig file path.")),
                        ("out_pub_path", string("Optional destination .pub OpenSSH public key path.")),
                    ],
                    &["cbom_path", "key_seed_path", "out_sig_path"],
                )
            },
            run: export_cbom_sshsig,
        },
        Tool {
            name: "app_get_cbom_sshsig_verify",
            description: "Verify an Ed25519 SSHSIG detached signature (namespace = cbom) over a CycloneDX CBOM JSON.",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("cbom_path", string("Path to CycloneDX CBOM .json.")),
                        ("sig_path", string("Path to .sig SSHSIG detached signature.")),
                        ("allowed_signers_path", string("Optional allowed_signers file path.")),
                    ],
                    &["cbom_path", "sig_path"],
                )
            },
            run: get_cbom_sshsig_verify,
        },
        Tool {
            name: "app_export_config_cbom",
            description: "Parse sshd_config, nginx.conf, or openssl.cnf into a CycloneDX 1.6 CBOM JSON.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("config_path", string("Path to sshd_config, nginx.conf, or openssl.cnf.")),
                        ("out_path", string("Destination CycloneDX 1.6 CBOM .json file path.")),
                    ],
                    &["config_path", "out_path"],
                )
            },
            run: export_config_cbom,
        },
        Tool {
            name: "app_export_cert_expiry",
            description: "Generate a Certificate Expiry & PQC Renewal Timeline XLSX workbook from a CycloneDX CBOM JSON.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("cbom_path", string("Path to CycloneDX CBOM .json.")),
                        ("out_path", string("Destination .xlsx file path.")),
                        ("as_of_date", string("Optional YYYY-MM-DD cutoff date.")),
                    ],
                    &["cbom_path", "out_path"],
                )
            },
            run: export_cert_expiry,
        },
        Tool {
            name: "app_get_preshare_sanitize",
            description: "Run a pre-share sanitization checklist on a CBOM JSON or PQC migration plan XLSX before external distribution.",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[("path", string("Path to CBOM .json or migration plan .xlsx."))],
                    &["path"],
                )
            },
            run: get_preshare_sanitize,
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

    #[test]
    fn secops_tools_pqc_plan_check_and_rollup_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let cbom_path = dir.path().join("app.cdx.json");
        let ledger_prof = dir.path().join("ledger.yaml");
        let comp_prof = dir.path().join("compliance.yaml");
        let plan_xlsx = dir.path().join("plan.xlsx");
        let rollup_xlsx = dir.path().join("rollup.xlsx");
        let rollup_csv = dir.path().join("rollup.csv");

        fs::write(
            &cbom_path,
            json!({
                "bomFormat": "CycloneDX",
                "specVersion": "1.6",
                "components": [{
                    "type": "cryptographic-asset",
                    "bom-ref": "rsa-1",
                    "name": "RSA-2048",
                    "cryptoProperties": {
                        "assetType": "algorithm",
                        "algorithmProperties": { "primitive": "signature", "parameterSetIdentifier": "2048" }
                    }
                }]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            &ledger_prof,
            include_str!("../../../docs/templates/pqc-ledger-nist.yaml"),
        )
        .unwrap();
        fs::write(
            &comp_prof,
            include_str!("../../../docs/templates/pqc-compliance-nist.yaml"),
        )
        .unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        export_pqc_plan(
            &mut svc,
            &json!({
                "cbom_path": cbom_path.to_str().unwrap(),
                "profile_path": ledger_prof.to_str().unwrap(),
                "out_path": plan_xlsx.to_str().unwrap(),
                "system_name": "Demo-App"
            }),
        )
        .unwrap();
        assert!(plan_xlsx.exists());

        let chk = export_cbom_check(
            &mut svc,
            &json!({
                "cbom_path": cbom_path.to_str().unwrap(),
                "profile_path": comp_prof.to_str().unwrap()
            }),
        )
        .unwrap();
        assert_eq!(chk["passed"], true);
        assert_eq!(chk["warning_count"], 1);

        let ru = export_pqc_rollup(
            &mut svc,
            &json!({
                "workbook_paths": [plan_xlsx.to_str().unwrap()],
                "out_xlsx_path": rollup_xlsx.to_str().unwrap(),
                "out_csv_path": rollup_csv.to_str().unwrap()
            }),
        )
        .unwrap();
        assert_eq!(ru["total_systems"], 1);
        assert!(rollup_csv.exists());
    }

    #[test]
    fn ospo_and_cbom_sshsig_tools_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let cbom_path = dir.path().join("cbom.json");
        let seed_path = dir.path().join("ed25519.seed");
        let sig_path = dir.path().join("cbom.sig");
        let pub_path = dir.path().join("cbom.pub");
        let allowed_path = dir.path().join("allowed_signers.txt");
        let lic_xlsx = dir.path().join("licenses.xlsx");
        let milestone_md = dir.path().join("milestone.md");

        fs::write(
            &cbom_path,
            json!({
                "bomFormat": "CycloneDX",
                "specVersion": "1.6",
                "components": [{
                    "type": "cryptographic-asset",
                    "bom-ref": "rsa-1",
                    "name": "RSA-2048",
                    "licenses": [{ "license": { "id": "MIT" } }],
                    "cryptoProperties": {
                        "assetType": "algorithm",
                        "algorithmProperties": { "primitive": "signature", "parameterSetIdentifier": "2048" }
                    }
                }]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(&seed_path, "01".repeat(32)).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let ms = get_pqc_milestone(
            &mut svc,
            &json!({
                "cbom_path": cbom_path.to_str().unwrap(),
                "out_path": milestone_md.to_str().unwrap()
            }),
        )
        .unwrap();
        assert!(ms["markdown"].as_str().unwrap().contains("PQC"));
        assert!(milestone_md.exists());

        export_license_triage(
            &mut svc,
            &json!({
                "sbom_path": cbom_path.to_str().unwrap(),
                "out_path": lic_xlsx.to_str().unwrap()
            }),
        )
        .unwrap();
        assert!(lic_xlsx.exists());

        let signed = export_cbom_sshsig(
            &mut svc,
            &json!({
                "cbom_path": cbom_path.to_str().unwrap(),
                "key_seed_path": seed_path.to_str().unwrap(),
                "out_sig_path": sig_path.to_str().unwrap(),
                "out_pub_path": pub_path.to_str().unwrap()
            }),
        )
        .unwrap();
        let pubkey = signed["pubkey"].as_str().unwrap();
        fs::write(&allowed_path, format!("ci@sorane.dev {pubkey}\n")).unwrap();

        let verified = get_cbom_sshsig_verify(
            &mut svc,
            &json!({
                "cbom_path": cbom_path.to_str().unwrap(),
                "sig_path": sig_path.to_str().unwrap(),
                "allowed_signers_path": allowed_path.to_str().unwrap()
            }),
        )
        .unwrap();
        assert_eq!(verified["verified"], true);
    }
}
