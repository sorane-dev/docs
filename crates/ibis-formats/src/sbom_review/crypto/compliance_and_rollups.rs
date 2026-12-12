// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Policy-agnostic CBOM compliance checker (`sorane.cbom.compliance.v1`) and
//! multi-workbook PQC migration KPI rollup aggregator (XLSX + CSV + snapshot diff).

use std::collections::{BTreeMap, BTreeSet};

use ibis_doc_model::{CellValue, sheet::Sheet, sheet_calc::sheet_of_slide};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::super::write_workbook;

pub const COMPLIANCE_PROFILE_SCHEMA_V1: &str = "sorane.cbom.compliance.v1";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RequiredPropertyRule {
    pub namespace: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FlagAlgorithmRule {
    #[serde(default)]
    pub match_any: Vec<String>,
    pub severity: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComplianceProfile {
    pub schema: String,
    #[serde(default)]
    pub require_cyclonedx_version: Option<String>,
    #[serde(default)]
    pub require_algorithm_parameters: bool,
    #[serde(default)]
    pub required_asset_types: Vec<String>,
    #[serde(default)]
    pub required_properties: Vec<RequiredPropertyRule>,
    #[serde(default)]
    pub flag_algorithms: Vec<FlagAlgorithmRule>,
}

impl ComplianceProfile {
    pub fn from_yaml_str(yaml: &str) -> Result<Self, String> {
        let p: Self =
            serde_saphyr::from_str(yaml).map_err(|e| format!("ComplianceProfile YAML: {e}"))?;
        if p.schema != COMPLIANCE_PROFILE_SCHEMA_V1 {
            return Err(format!(
                "Expected schema {COMPLIANCE_PROFILE_SCHEMA_V1}, got {:?}",
                p.schema
            ));
        }
        Ok(p)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComplianceFinding {
    pub severity: String,
    pub rule: String,
    pub target: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComplianceReport {
    pub passed: bool,
    pub error_count: usize,
    pub warning_count: usize,
    pub findings: Vec<ComplianceFinding>,
}

impl ComplianceReport {
    pub fn to_markdown(&self) -> String {
        let status = if self.passed { "PASS" } else { "FAIL" };
        let mut out = format!(
            "# CBOM Compliance Check ({status})\n\n- **Errors**: {}\n- **Warnings**: {}\n\n",
            self.error_count, self.warning_count
        );
        if self.findings.is_empty() {
            out.push_str("All checks passed with zero findings.\n");
            return out;
        }
        out.push_str("| Severity | Rule | Target | Message |\n| --- | --- | --- | --- |\n");
        for f in &self.findings {
            out.push_str(&format!(
                "| {} | `{}` | `{}` | {} |\n",
                f.severity,
                f.rule,
                f.target.replace('`', ""),
                f.message.replace('|', "\\|")
            ));
        }
        out
    }
}

/// Evaluate a CycloneDX CBOM JSON against an external `ComplianceProfile`.
/// Returns `passed = true` when `error_count == 0`.
pub fn check_cbom_compliance(
    cbom_bytes: &[u8],
    profile: &ComplianceProfile,
) -> Result<ComplianceReport, String> {
    let doc: Value = serde_json::from_slice(cbom_bytes).map_err(|e| format!("CBOM JSON: {e}"))?;
    let mut findings = Vec::new();

    if doc["bomFormat"].as_str() != Some("CycloneDX") {
        findings.push(ComplianceFinding {
            severity: "error".into(),
            rule: "cyclonedx.format".into(),
            target: "bomFormat".into(),
            message: "Expected bomFormat == \"CycloneDX\"".into(),
        });
    }
    if let Some(req_ver) = &profile.require_cyclonedx_version
        && doc["specVersion"].as_str() != Some(req_ver.as_str())
    {
        findings.push(ComplianceFinding {
            severity: "error".into(),
            rule: "cyclonedx.version".into(),
            target: "specVersion".into(),
            message: format!("Expected specVersion == {req_ver:?}"),
        });
    }

    let comps = doc["components"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut observed_asset_types: BTreeSet<String> = BTreeSet::new();
    let mut observed_props: BTreeSet<String> = BTreeSet::new();
    if let Some(meta_props) = doc["metadata"]["properties"].as_array() {
        for p in meta_props {
            if let Some(n) = p["name"].as_str() {
                observed_props.insert(n.to_string());
            }
        }
    }

    let mut crypto_count = 0usize;
    for c in comps {
        if c["type"].as_str() != Some("cryptographic-asset") && c.get("cryptoProperties").is_none() {
            continue;
        }
        crypto_count += 1;
        let bom_ref = c["bom-ref"]
            .as_str()
            .or_else(|| c["name"].as_str())
            .unwrap_or("unknown");
        let name = c["name"].as_str().unwrap_or(bom_ref);
        let cp = &c["cryptoProperties"];
        if let Some(at) = cp["assetType"].as_str() {
            observed_asset_types.insert(at.to_string());
        }
        if let Some(props) = c["properties"].as_array() {
            for p in props {
                if let Some(n) = p["name"].as_str() {
                    observed_props.insert(n.to_string());
                }
            }
        }

        if profile.require_algorithm_parameters
            && cp["assetType"].as_str() == Some("algorithm")
            && cp["algorithmProperties"]["parameterSetIdentifier"]
                .as_str()
                .is_none_or(|s| s.trim().is_empty())
        {
            findings.push(ComplianceFinding {
                severity: "error".into(),
                rule: "cbom.algorithm.parameters".into(),
                target: bom_ref.to_string(),
                message: format!("Algorithm asset '{name}' is missing parameterSetIdentifier"),
            });
        }

        let hay = format!(
            "{name} {} {}",
            cp["algorithmProperties"]["primitive"].as_str().unwrap_or(""),
            cp["algorithmProperties"]["parameterSetIdentifier"]
                .as_str()
                .unwrap_or("")
        )
        .to_ascii_uppercase();
        for rule in &profile.flag_algorithms {
            if rule
                .match_any
                .iter()
                .any(|pat| hay.contains(&pat.to_ascii_uppercase()))
            {
                findings.push(ComplianceFinding {
                    severity: rule.severity.clone(),
                    rule: "cbom.algorithm.policy".into(),
                    target: bom_ref.to_string(),
                    message: format!("{name}: {}", rule.message),
                });
            }
        }
    }

    if crypto_count == 0 {
        findings.push(ComplianceFinding {
            severity: "error".into(),
            rule: "cbom.empty".into(),
            target: "components".into(),
            message: "No cryptographic-asset components found in CBOM".into(),
        });
    }

    for req_at in &profile.required_asset_types {
        if !observed_asset_types.contains(req_at) {
            findings.push(ComplianceFinding {
                severity: "error".into(),
                rule: "cbom.asset_type.missing".into(),
                target: req_at.clone(),
                message: format!("Missing required cryptoProperties.assetType '{req_at}'"),
            });
        }
    }

    for req_prop in &profile.required_properties {
        if !observed_props.contains(&req_prop.namespace) {
            let desc = req_prop.description.as_deref().unwrap_or("");
            findings.push(ComplianceFinding {
                severity: "error".into(),
                rule: "cbom.property.missing".into(),
                target: req_prop.namespace.clone(),
                message: if desc.is_empty() {
                    format!("Missing required property '{}'", req_prop.namespace)
                } else {
                    format!("Missing required property '{}' ({desc})", req_prop.namespace)
                },
            });
        }
    }

    let error_count = findings.iter().filter(|f| f.severity == "error").count();
    let warning_count = findings.iter().filter(|f| f.severity != "error").count();
    Ok(ComplianceReport {
        passed: error_count == 0,
        error_count,
        warning_count,
        findings,
    })
}

pub fn cbom_compliance_xlsx(
    cbom_bytes: &[u8],
    profile: &ComplianceProfile,
) -> Result<Vec<u8>, String> {
    cbom_compliance_with_diff_xlsx(cbom_bytes, None, profile)
}

/// Export CBOM compliance findings XLSX, optionally including a `CBOM Diff` sheet
/// comparing `prev_cbom_bytes` -> `cbom_bytes` by `bom-ref`.
pub fn cbom_compliance_with_diff_xlsx(
    cbom_bytes: &[u8],
    prev_cbom_bytes: Option<&[u8]>,
    profile: &ComplianceProfile,
) -> Result<Vec<u8>, String> {
    let report = check_cbom_compliance(cbom_bytes, profile)?;
    let rows: Vec<Vec<String>> = report
        .findings
        .iter()
        .map(|f| {
            vec![
                f.severity.clone(),
                f.rule.clone(),
                f.target.clone(),
                f.message.clone(),
            ]
        })
        .collect();
    let headers: &[&str] = &["Severity", "Rule", "Target", "Message"];
    let summary_headers: &[&str] = &["Result", "Errors", "Warnings"];
    let summary_rows = vec![vec![
        if report.passed { "PASS" } else { "FAIL" }.to_string(),
        report.error_count.to_string(),
        report.warning_count.to_string(),
    ]];

    if let Some(prev_raw) = prev_cbom_bytes {
        let prev_doc: Value =
            serde_json::from_slice(prev_raw).map_err(|e| format!("Prev CBOM JSON: {e}"))?;
        let cur_doc: Value =
            serde_json::from_slice(cbom_bytes).map_err(|e| format!("CBOM JSON: {e}"))?;
        let collect_map = |doc: &Value| -> BTreeMap<String, String> {
            let mut m = BTreeMap::new();
            if let Some(comps) = doc["components"].as_array() {
                for c in comps {
                    if c["type"].as_str() == Some("cryptographic-asset")
                        || c.get("cryptoProperties").is_some()
                    {
                        let r = c["bom-ref"].as_str().unwrap_or("").to_string();
                        let n = c["name"].as_str().unwrap_or(&r).to_string();
                        if !r.is_empty() {
                            m.insert(r, n);
                        }
                    }
                }
            }
            m
        };
        let old_m = collect_map(&prev_doc);
        let new_m = collect_map(&cur_doc);
        let mut diff_rows = Vec::new();
        for (r, n) in &new_m {
            match old_m.get(r) {
                None => diff_rows.push(vec!["Added".into(), r.clone(), "—".into(), n.clone()]),
                Some(old_n) if old_n != n => {
                    diff_rows.push(vec!["Changed".into(), r.clone(), old_n.clone(), n.clone()])
                }
                _ => {}
            }
        }
        for (r, old_n) in &old_m {
            if !new_m.contains_key(r) {
                diff_rows.push(vec!["Removed".into(), r.clone(), old_n.clone(), "—".into()]);
            }
        }
        let diff_headers: &[&str] = &["Change", "BOM reference", "Previous", "Current"];
        return write_workbook([
            ("Compliance Findings", headers, rows),
            ("Summary", summary_headers, summary_rows),
            ("CBOM Diff", diff_headers, diff_rows),
        ]);
    }

    write_workbook([
        ("Compliance Findings", headers, rows),
        ("Summary", summary_headers, summary_rows),
    ])
}

/// Sign a CBOM payload using Ed25519 SSHSIG (`namespace = "cbom"`) via `sorane-pki`.
/// Returns `(armored_sshsig, openssh_pubkey_line)`.
pub fn sign_cbom_sshsig(cbom_bytes: &[u8], seed32: &[u8; 32]) -> Result<(String, String), String> {
    sorane_pki::detached_sig::sign_sshsig_ed25519(cbom_bytes, seed32, "cbom")
}

/// Format the OpenSSH public key line (`ssh-ed25519 <base64>`) for a CBOM SSHSIG seed.
pub fn cbom_sshsig_public_key(seed32: &[u8; 32]) -> String {
    sorane_pki::detached_sig::ed25519_ssh_public_key(seed32)
}

/// Verify a CBOM SSHSIG detached signature (`namespace = "cbom"`) via `sorane-pki`.
pub fn verify_cbom_sshsig(
    cbom_bytes: &[u8],
    sig_bytes: &[u8],
    allowed_signers: Option<&str>,
) -> Result<bool, String> {
    let res = sorane_pki::detached_sig::verify_sshsig(
        cbom_bytes,
        sig_bytes,
        Some("cbom"),
        allowed_signers,
    );
    if !res.errors.is_empty() {
        return Err(res.errors.join("; "));
    }
    Ok(res.verified)
}

// ---------------------------------------------------------------------------
// Step 4 (R4): Multi-Workbook KPI Rollup & Snapshot Diff (XLSX + CSV)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SystemRollupRow {
    pub source_file: String,
    pub system_name: String,
    pub total_assets: usize,
    pub quantum_vulnerable: usize,
    pub hndl_high: usize,
    pub overdue_targets: usize,
    pub exception_candidates: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RollupSnapshot {
    pub as_of_date: String,
    pub total_systems: usize,
    pub total_assets: usize,
    pub total_quantum_vulnerable: usize,
    pub total_hndl_high: usize,
    pub total_overdue: usize,
    pub total_exceptions: usize,
    pub systems: Vec<SystemRollupRow>,
}

fn first_sheet(book: &ibis_doc_model::Presentation) -> Option<&Sheet> {
    let s = book.workbook.as_ref()?.sheets.first()?;
    let id = s.slide?;
    book.slides
        .iter()
        .find(|sl| sl.id == id)
        .and_then(sheet_of_slide)
        .map(AsRef::as_ref)
}

/// Aggregate multiple migration ledger XLSX workbooks into a cross-system KPI snapshot.
pub fn aggregate_migration_ledgers(
    inputs: &[(&str, &[u8])],
    as_of_date: &str,
) -> Result<RollupSnapshot, String> {
    let mut systems = Vec::new();
    let mut total_assets = 0usize;
    let mut total_qv = 0usize;
    let mut total_hndl = 0usize;
    let mut total_overdue = 0usize;
    let mut total_exc = 0usize;

    for (name, bytes) in inputs {
        let opened = crate::open(bytes.to_vec()).map_err(|e| format!("{name}: {e}"))?;
        let sheet = first_sheet(&opened.presentation)
            .ok_or_else(|| format!("{name}: missing ledger sheet"))?;

        let mut col_idx = BTreeMap::new();
        for c in sheet.cells_in_rows(0, 0) {
            col_idx.insert(c.text.clone(), c.column);
        }
        let find_col = |names: &[&str]| names.iter().find_map(|n| col_idx.get(*n).copied());

        let sys_c = find_col(&["システム名", "System Name", "Affected systems"]);
        let tier_c = find_col(&["移行区分", "Migration tier"]);
        let hndl_c = find_col(&["HNDL優先度", "HNDL priority"]);
        let target_c = find_col(&["目標期限", "Target date"]);
        let exc_c = find_col(&["例外の候補", "Exception Candidate"]);

        let row_ids: BTreeSet<u32> = sheet
            .cells
            .iter()
            .filter_map(|c| (c.row > 0).then_some(c.row))
            .collect();

        let mut per_sys: BTreeMap<String, SystemRollupRow> = BTreeMap::new();
        for r in row_ids {
            let text_at = |c: Option<u32>| -> String {
                c.and_then(|col| sheet.cell(r, col))
                    .map_or(String::new(), |cell| match &cell.value {
                        CellValue::Text(s) if cell.formula.is_none() => s.clone(),
                        _ => cell.text.clone(),
                    })
            };
            let sys_name = {
                let s = text_at(sys_c);
                if s.is_empty() { (*name).to_string() } else { s }
            };
            let entry = per_sys.entry(sys_name.clone()).or_insert_with(|| SystemRollupRow {
                source_file: (*name).to_string(),
                system_name: sys_name,
                ..Default::default()
            });

            entry.total_assets += 1;
            total_assets += 1;

            let tier = text_at(tier_c);
            if !tier.eq_ignore_ascii_case("Quantum-resistant") && !tier.is_empty() {
                entry.quantum_vulnerable += 1;
                total_qv += 1;
            }
            if text_at(hndl_c).eq_ignore_ascii_case("High") {
                entry.hndl_high += 1;
                total_hndl += 1;
            }
            let target = text_at(target_c);
            if target.len() >= 10 && target.as_str() < as_of_date {
                entry.overdue_targets += 1;
                total_overdue += 1;
            }
            let exc = text_at(exc_c);
            if exc == "候補" || exc.eq_ignore_ascii_case("yes") || exc.eq_ignore_ascii_case("candidate") {
                entry.exception_candidates += 1;
                total_exc += 1;
            }
        }
        systems.extend(per_sys.into_values());
    }

    Ok(RollupSnapshot {
        as_of_date: as_of_date.to_string(),
        total_systems: systems.len(),
        total_assets,
        total_quantum_vulnerable: total_qv,
        total_hndl_high: total_hndl,
        total_overdue,
        total_exceptions: total_exc,
        systems,
    })
}

pub fn rollup_snapshot_xlsx(
    current: &RollupSnapshot,
    previous: Option<&RollupSnapshot>,
) -> Result<Vec<u8>, String> {
    let sys_rows: Vec<Vec<String>> = current
        .systems
        .iter()
        .map(|s| {
            vec![
                s.system_name.clone(),
                s.source_file.clone(),
                s.total_assets.to_string(),
                s.quantum_vulnerable.to_string(),
                s.hndl_high.to_string(),
                s.overdue_targets.to_string(),
                s.exception_candidates.to_string(),
            ]
        })
        .collect();

    let delta = |cur: usize, prev: Option<usize>| -> String {
        match prev {
            Some(p) => {
                let d = cur as isize - p as isize;
                if d > 0 { format!("+{d}") } else { format!("{d}") }
            }
            None => "—".to_string(),
        }
    };

    let overall_rows = vec![vec![
        current.as_of_date.clone(),
        current.total_systems.to_string(),
        current.total_assets.to_string(),
        current.total_quantum_vulnerable.to_string(),
        delta(
            current.total_quantum_vulnerable,
            previous.map(|p| p.total_quantum_vulnerable),
        ),
        current.total_hndl_high.to_string(),
        delta(current.total_hndl_high, previous.map(|p| p.total_hndl_high)),
        current.total_overdue.to_string(),
        current.total_exceptions.to_string(),
    ]];

    let sys_headers: &[&str] = &[
        "System Name",
        "Source Workbook",
        "Total Assets",
        "Quantum-Vulnerable",
        "HNDL High",
        "Overdue Targets",
        "Exception Candidates",
    ];
    let overall_headers: &[&str] = &[
        "As Of",
        "Systems",
        "Total Assets",
        "Quantum-Vulnerable",
        "QV Delta",
        "HNDL High",
        "HNDL High Delta",
        "Overdue Targets",
        "Exception Candidates",
    ];

    write_workbook([
        ("Overall Summary", overall_headers, overall_rows),
        ("System Rollup", sys_headers, sys_rows),
    ])
}

pub fn rollup_snapshot_csv(current: &RollupSnapshot) -> String {
    let mut out = String::from(
        "system_name,source_file,total_assets,quantum_vulnerable,hndl_high,overdue_targets,exception_candidates\n",
    );
    for s in &current.systems {
        out.push_str(&format!(
            "\"{}\",\"{}\",{},{},{},{},{}\n",
            s.system_name.replace('"', "\"\""),
            s.source_file.replace('"', "\"\""),
            s.total_assets,
            s.quantum_vulnerable,
            s.hndl_high,
            s.overdue_targets,
            s.exception_candidates
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sbom_review::crypto::ledger_profile::{LedgerProfile, generate_profile_ledger_xlsx};
    use serde_json::json;

    #[test]
    fn compliance_profile_rejects_missing_properties_and_accepts_complete_cbom() {
        let yaml = include_str!("../../../../../docs/templates/pqc-compliance-ds5x1-example.yaml");
        let profile = ComplianceProfile::from_yaml_str(yaml).unwrap();

        let incomplete = json!({
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "components": [{
                "type": "cryptographic-asset",
                "bom-ref": "alg-1",
                "name": "RSA-2048",
                "cryptoProperties": { "assetType": "algorithm", "algorithmProperties": { "primitive": "signature" } }
            }]
        })
        .to_string();
        let rep_fail = check_cbom_compliance(incomplete.as_bytes(), &profile).unwrap();
        assert!(!rep_fail.passed);
        assert!(rep_fail.error_count >= 3);

        let complete = json!({
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "metadata": {
                "properties": [
                    { "name": "ca-inv:storage_location", "value": "HSM" },
                    { "name": "ca-inv:retention_period", "value": "10y" },
                    { "name": "ca-inv:modifiability", "value": "configurable" },
                    { "name": "ca-inv:implementation_status", "value": "ready" }
                ]
            },
            "components": [
                {
                    "type": "cryptographic-asset",
                    "bom-ref": "alg-pqc",
                    "name": "ML-KEM-768",
                    "cryptoProperties": {
                        "assetType": "algorithm",
                        "algorithmProperties": { "primitive": "kem", "parameterSetIdentifier": "ML-KEM-768" }
                    }
                },
                {
                    "type": "cryptographic-asset",
                    "bom-ref": "proto-1",
                    "name": "TLS 1.3",
                    "cryptoProperties": { "assetType": "protocol" }
                },
                {
                    "type": "cryptographic-asset",
                    "bom-ref": "cert-1",
                    "name": "Gateway Cert",
                    "cryptoProperties": { "assetType": "certificate" }
                }
            ]
        })
        .to_string();
        let rep_ok = check_cbom_compliance(complete.as_bytes(), &profile).unwrap();
        assert!(rep_ok.passed, "findings={:?}", rep_ok.findings);
    }

    #[test]
    fn aggregates_three_ledgers_and_computes_snapshot_delta() {
        let lp = LedgerProfile::from_yaml_str(include_str!(
            "../../../../../docs/templates/pqc-ledger-ds5x1-example.yaml"
        ))
        .unwrap();
        let cbom = json!({
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "components": [{
                "type": "cryptographic-asset",
                "bom-ref": "rsa-1",
                "name": "RSA-2048",
                "cryptoProperties": { "assetType": "algorithm", "algorithmProperties": { "primitive": "signature" } }
            }]
        })
        .to_string();

        let mk = |sys: &str| {
            let mut ov = BTreeMap::new();
            ov.insert("system_name".into(), sys.into());
            ov.insert("critical_system".into(), "該当".into());
            generate_profile_ledger_xlsx(("cbom.json", cbom.as_bytes()), &lp, &ov).unwrap()
        };
        let b1 = mk("Sys-A");
        let b2 = mk("Sys-B");
        let b3 = mk("Sys-C");

        let snap = aggregate_migration_ledgers(
            &[("a.xlsx", &b1), ("b.xlsx", &b2), ("c.xlsx", &b3)],
            "2027-07-01",
        )
        .unwrap();
        assert_eq!(snap.total_systems, 3);
        assert_eq!(snap.total_assets, 3);
        assert_eq!(snap.total_quantum_vulnerable, 3);
        assert_eq!(snap.total_hndl_high, 3);

        let xlsx = rollup_snapshot_xlsx(&snap, None).unwrap();
        let opened = crate::open(xlsx).unwrap();
        assert_eq!(
            opened.presentation.workbook.as_ref().unwrap().sheets[0].name,
            "Overall Summary"
        );
        let csv = rollup_snapshot_csv(&snap);
        assert!(csv.contains("Sys-A"));
        assert!(csv.contains("Sys-C"));
    }

    #[test]
    fn signs_and_verifies_cbom_sshsig_and_exports_diff_compliance() {
        let yaml = include_str!("../../../../../docs/templates/pqc-compliance-nist.yaml");
        let profile = ComplianceProfile::from_yaml_str(yaml).unwrap();
        let prev = json!({
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "components": [{
                "type": "cryptographic-asset",
                "bom-ref": "alg-1",
                "name": "RSA-2048",
                "cryptoProperties": { "assetType": "algorithm", "algorithmProperties": { "primitive": "signature", "parameterSetIdentifier": "2048" } }
            }]
        })
        .to_string();
        let cur = json!({
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "components": [{
                "type": "cryptographic-asset",
                "bom-ref": "alg-2",
                "name": "ML-DSA-65",
                "cryptoProperties": { "assetType": "algorithm", "algorithmProperties": { "primitive": "signature", "parameterSetIdentifier": "ML-DSA-65" } }
            }]
        })
        .to_string();

        let xlsx = cbom_compliance_with_diff_xlsx(cur.as_bytes(), Some(prev.as_bytes()), &profile).unwrap();
        let opened = crate::open(xlsx).unwrap();
        assert_eq!(
            opened.presentation.workbook.as_ref().unwrap().sheets[2].name,
            "CBOM Diff"
        );

        let seed = [7u8; 32];
        let (sig, _fp) = sign_cbom_sshsig(cur.as_bytes(), &seed).unwrap();
        let (pub_line, _) = sorane_pki::detached_sig::export_ssh_ed25519_public_key(&seed, "vendor@example.test").unwrap();
        let allowed = format!("vendor@example.test {pub_line}");
        assert!(verify_cbom_sshsig(cur.as_bytes(), sig.as_bytes(), Some(&allowed)).unwrap());
        assert!(!verify_cbom_sshsig(prev.as_bytes(), sig.as_bytes(), Some(&allowed)).unwrap_or(false));
    }
}
