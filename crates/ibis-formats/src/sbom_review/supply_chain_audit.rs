// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Supply-chain risk mitigation & audit utilities:
//! 1. SLSA provenance (`.intoto.jsonl` / Sigstore bundle) x SBOM x artifact digest audit
//! 2. Lockfile diff (`Cargo.lock` / `package-lock.json`) with typosquatting detection
//! 3. GitHub Actions workflow static security audit -> SARIF v2.1.0 & Markdown
//! 4. License compliance & crypto export-control (EAR / FEFTA) triage XLSX

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::write_workbook;

// ---------------------------------------------------------------------------
// 1. SLSA Provenance x SBOM x Artifact Audit
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SlsaCheck {
    pub check: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SlsaAuditReport {
    pub estimated_level: String,
    pub builder_id: String,
    pub source_uri: String,
    pub subjects: Vec<String>,
    pub checks: Vec<SlsaCheck>,
}

impl SlsaAuditReport {
    pub fn to_markdown(&self) -> String {
        let mut out = format!(
            "# SLSA 来歴監査レポート（推定レベル: {}）\n\n",
            self.estimated_level
        );
        out.push_str(&format!(
            "- **Builder ID**: `{}`\n- **Source**: `{}`\n- **Subjects**: {}\n\n",
            self.builder_id,
            self.source_uri,
            if self.subjects.is_empty() {
                "—".to_string()
            } else {
                self.subjects.join(", ")
            }
        ));
        out.push_str("| 検査項目 | 結果 | 詳細 |\n| --- | --- | --- |\n");
        for c in &self.checks {
            out.push_str(&format!(
                "| {} | {} | {} |\n",
                c.check.replace('|', "\\|"),
                c.status,
                c.detail.replace('|', "\\|")
            ));
        }
        out
    }
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut rev = [255u8; 256];
    for (i, &b) in TABLE.iter().enumerate() {
        rev[b as usize] = i as u8;
    }
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u8;
    for &b in input.as_bytes() {
        if b == b'=' || b.is_ascii_whitespace() {
            continue;
        }
        let val = rev[b as usize];
        if val == 255 {
            return None;
        }
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

fn extract_in_toto_statement(bytes: &[u8]) -> Result<(Value, bool), String> {
    let text = std::str::from_utf8(bytes).map_err(|e| format!("UTF-8 error: {e}"))?;
    let first_line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .ok_or("Empty provenance file")?;
    let val: Value = serde_json::from_str(first_line).map_err(|e| format!("JSON error: {e}"))?;

    // Sigstore bundle / DSSE envelope
    if let Some(payload_b64) = val["dsseEnvelope"]["payload"].as_str() {
        let decoded = decode_base64(payload_b64).ok_or("Invalid DSSE base64 payload")?;
        let stmt: Value =
            serde_json::from_slice(&decoded).map_err(|e| format!("DSSE payload JSON: {e}"))?;
        let has_sig = val["dsseEnvelope"]["signatures"]
            .as_array()
            .is_some_and(|s| !s.is_empty());
        return Ok((stmt, has_sig));
    }
    Ok((val, false))
}

/// Audit an in-toto / Sigstore SLSA provenance bundle against an optional artifact SHA-256
/// and optional CycloneDX SBOM JSON.
pub fn audit_slsa_provenance(
    provenance_bytes: &[u8],
    artifact_sha256: Option<&str>,
    sbom_bytes: Option<&[u8]>,
) -> Result<SlsaAuditReport, String> {
    let (stmt, has_dsse_sig) = extract_in_toto_statement(provenance_bytes)?;
    let pred = &stmt["predicate"];
    let builder_id = pred["runDetails"]["builder"]["id"]
        .as_str()
        .or_else(|| pred["builder"]["id"].as_str())
        .unwrap_or("—")
        .to_string();

    let source_uri = pred["buildDefinition"]["resolvedDependencies"]
        .as_array()
        .and_then(|deps| deps.first())
        .and_then(|d| d["uri"].as_str())
        .or_else(|| {
            pred["buildDefinition"]["externalParameters"]["workflow"]["repository"].as_str()
        })
        .unwrap_or("—")
        .to_string();

    let mut subjects = Vec::new();
    let mut digest_matched = false;
    let mut has_sha256 = false;
    if let Some(subs) = stmt["subject"].as_array() {
        for s in subs {
            let name = s["name"].as_str().unwrap_or("unnamed");
            let sha = s["digest"]["sha256"].as_str().unwrap_or("");
            if !sha.is_empty() {
                has_sha256 = true;
                if let Some(expected) = artifact_sha256
                    && sha.eq_ignore_ascii_case(expected.trim())
                {
                    digest_matched = true;
                }
            }
            subjects.push(format!("{name} (sha256:{})", &sha.chars().take(12).collect::<String>()));
        }
    }

    let mut checks = Vec::new();
    checks.push(SlsaCheck {
        check: "in-toto Statement Subject".into(),
        status: if has_sha256 { "PASS" } else { "FAIL" }.into(),
        detail: if has_sha256 {
            format!("{} subject(s) with SHA-256 digest", subjects.len())
        } else {
            "Missing subject SHA-256 digest".into()
        },
    });
    if let Some(expected) = artifact_sha256 {
        checks.push(SlsaCheck {
            check: "Artifact SHA-256 Match".into(),
            status: if digest_matched { "PASS" } else { "FAIL" }.into(),
            detail: format!("Expected {expected}"),
        });
    }
    checks.push(SlsaCheck {
        check: "Builder Identity (L2+)".into(),
        status: if builder_id != "—" { "PASS" } else { "WARN" }.into(),
        detail: builder_id.clone(),
    });
    checks.push(SlsaCheck {
        check: "DSSE / Sigstore Envelope".into(),
        status: if has_dsse_sig { "PASS" } else { "WARN" }.into(),
        detail: if has_dsse_sig {
            "DSSE signature present (verify OIDC issuer & Rekor log offline/online)".into()
        } else {
            "Raw in-toto statement without DSSE signature".into()
        },
    });

    if let Some(sbom_raw) = sbom_bytes {
        let sbom: Value = serde_json::from_slice(sbom_raw).map_err(|e| format!("SBOM JSON: {e}"))?;
        let comp_count = sbom["components"].as_array().map_or(0, Vec::len);
        checks.push(SlsaCheck {
            check: "SBOM Cross-Check".into(),
            status: if comp_count > 0 { "PASS" } else { "WARN" }.into(),
            detail: format!("SBOM lists {comp_count} component(s)"),
        });
    }

    let estimated_level = if !has_sha256 {
        "L0 (Incomplete)"
    } else if !has_dsse_sig || builder_id == "—" {
        "L1 (Provenance Present)"
    } else if source_uri != "—" {
        "L2 / L3-Candidate (Signed + Builder + Source)"
    } else {
        "L2 (Signed Provenance)"
    }
    .to_string();

    Ok(SlsaAuditReport {
        estimated_level,
        builder_id,
        source_uri,
        subjects,
        checks,
    })
}

pub fn slsa_audit_xlsx(
    provenance_bytes: &[u8],
    artifact_sha256: Option<&str>,
    sbom_bytes: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let report = audit_slsa_provenance(provenance_bytes, artifact_sha256, sbom_bytes)?;
    let rows: Vec<Vec<String>> = report
        .checks
        .iter()
        .map(|c| vec![c.check.clone(), c.status.clone(), c.detail.clone()])
        .collect();
    let headers: &[&str] = &["Check", "Status", "Detail"];
    let meta_headers: &[&str] = &["Estimated SLSA Level", "Builder ID", "Source URI"];
    write_workbook([
        ("SLSA Checks", headers, rows),
        (
            "Provenance Summary",
            meta_headers,
            vec![vec![report.estimated_level, report.builder_id, report.source_uri]],
        ),
    ])
}

// ---------------------------------------------------------------------------
// 2. Lockfile Diff & Typosquatting Detection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockPkg {
    pub name: String,
    pub version: String,
    pub source: String,
    pub checksum: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockDiffEntry {
    pub name: String,
    pub change: String,
    pub old_version: String,
    pub new_version: String,
    pub risk_note: String,
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

fn check_typosquat_candidate(name: &str) -> Option<&'static str> {
    const POPULAR: &[&str] = &[
        "serde", "serde_json", "tokio", "reqwest", "clap", "rand", "regex", "sha2", "ring",
        "rustls", "openssl", "express", "lodash", "axios", "react", "typescript", "chalk",
    ];
    let lower = name.to_ascii_lowercase();
    for &pop in POPULAR {
        if lower != pop && lower.len() >= 4 && levenshtein(&lower, pop) <= 2 {
            return Some(pop);
        }
    }
    None
}

fn parse_cargo_lock(text: &str) -> BTreeMap<String, LockPkg> {
    let mut map = BTreeMap::new();
    let mut cur_name = String::new();
    let mut cur_ver = String::new();
    let mut cur_src = String::new();
    let mut cur_sum = String::new();

    let flush = |map: &mut BTreeMap<String, LockPkg>,
                 n: &mut String,
                 v: &mut String,
                 s: &mut String,
                 c: &mut String| {
        if !n.is_empty() {
            map.insert(
                format!("{n}@{v}"),
                LockPkg {
                    name: std::mem::take(n),
                    version: std::mem::take(v),
                    source: std::mem::take(s),
                    checksum: std::mem::take(c),
                },
            );
        }
        n.clear();
        v.clear();
        s.clear();
        c.clear();
    };

    for line in text.lines() {
        let t = line.trim();
        if t == "[[package]]" {
            flush(&mut map, &mut cur_name, &mut cur_ver, &mut cur_src, &mut cur_sum);
        } else if let Some((k, v)) = t.split_once('=') {
            let val = v.trim().trim_matches('"').to_string();
            match k.trim() {
                "name" => cur_name = val,
                "version" => cur_ver = val,
                "source" => cur_src = val,
                "checksum" => cur_sum = val,
                _ => {}
            }
        }
    }
    flush(&mut map, &mut cur_name, &mut cur_ver, &mut cur_src, &mut cur_sum);
    map
}

fn parse_package_lock(text: &str) -> Result<BTreeMap<String, LockPkg>, String> {
    let val: Value = serde_json::from_str(text).map_err(|e| format!("package-lock.json: {e}"))?;
    let mut map = BTreeMap::new();
    if let Some(pkgs) = val["packages"].as_object() {
        for (path, info) in pkgs {
            if path.is_empty() {
                continue;
            }
            let name = path.rsplit("node_modules/").next().unwrap_or(path).to_string();
            let version = info["version"].as_str().unwrap_or("").to_string();
            let source = info["resolved"].as_str().unwrap_or("").to_string();
            let checksum = info["integrity"].as_str().unwrap_or("").to_string();
            map.insert(
                format!("{name}@{version}"),
                LockPkg {
                    name,
                    version,
                    source,
                    checksum,
                },
            );
        }
    }
    Ok(map)
}

pub fn diff_lockfiles(old_bytes: &[u8], new_bytes: &[u8]) -> Result<Vec<LockDiffEntry>, String> {
    let old_text = std::str::from_utf8(old_bytes).map_err(|e| e.to_string())?;
    let new_text = std::str::from_utf8(new_bytes).map_err(|e| e.to_string())?;
    let is_json = new_text.trim_start().starts_with('{');

    let old_map = if is_json {
        parse_package_lock(old_text)?
    } else {
        parse_cargo_lock(old_text)
    };
    let new_map = if is_json {
        parse_package_lock(new_text)?
    } else {
        parse_cargo_lock(new_text)
    };

    let by_name = |m: &BTreeMap<String, LockPkg>| -> BTreeMap<String, Vec<LockPkg>> {
        let mut out: BTreeMap<String, Vec<LockPkg>> = BTreeMap::new();
        for pkg in m.values() {
            out.entry(pkg.name.clone()).or_default().push(pkg.clone());
        }
        out
    };
    let old_by_name = by_name(&old_map);
    let new_by_name = by_name(&new_map);

    let mut diffs = Vec::new();
    for (name, new_pkgs) in &new_by_name {
        match old_by_name.get(name) {
            None => {
                let risk = if let Some(pop) = check_typosquat_candidate(name) {
                    format!("Potential typosquatting (close to '{pop}')")
                } else if new_pkgs.iter().any(|p| p.source.contains("git+")) {
                    "New Git dependency (verify commit pin)".to_string()
                } else {
                    "New dependency".to_string()
                };
                diffs.push(LockDiffEntry {
                    name: name.clone(),
                    change: "Added".into(),
                    old_version: "—".into(),
                    new_version: new_pkgs
                        .iter()
                        .map(|p| p.version.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    risk_note: risk,
                });
            }
            Some(old_pkgs) => {
                let old_vers: BTreeSet<&str> = old_pkgs.iter().map(|p| p.version.as_str()).collect();
                let new_vers: BTreeSet<&str> = new_pkgs.iter().map(|p| p.version.as_str()).collect();
                let old_srcs: BTreeSet<&str> = old_pkgs.iter().map(|p| p.source.as_str()).collect();
                let new_srcs: BTreeSet<&str> = new_pkgs.iter().map(|p| p.source.as_str()).collect();
                if old_vers != new_vers || old_srcs != new_srcs {
                    let risk = if old_srcs != new_srcs {
                        "Source/registry URL changed"
                    } else {
                        "Version updated"
                    };
                    diffs.push(LockDiffEntry {
                        name: name.clone(),
                        change: "Updated".into(),
                        old_version: old_vers.into_iter().collect::<Vec<_>>().join(", "),
                        new_version: new_vers.into_iter().collect::<Vec<_>>().join(", "),
                        risk_note: risk.into(),
                    });
                }
            }
        }
    }
    for (name, old_pkgs) in &old_by_name {
        if !new_by_name.contains_key(name) {
            diffs.push(LockDiffEntry {
                name: name.clone(),
                change: "Removed".into(),
                old_version: old_pkgs
                    .iter()
                    .map(|p| p.version.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                new_version: "—".into(),
                risk_note: "Dependency removed".into(),
            });
        }
    }
    Ok(diffs)
}

pub fn diff_lockfiles_markdown(old_bytes: &[u8], new_bytes: &[u8]) -> Result<String, String> {
    let diffs = diff_lockfiles(old_bytes, new_bytes)?;
    let mut out = String::from("# ロックファイル差分レビュー\n\n");
    if diffs.is_empty() {
        out.push_str("変更された依存パッケージはありません。\n");
        return Ok(out);
    }
    out.push_str("| パッケージ | 変更 | 旧バージョン | 新バージョン | リスク注記 |\n| --- | --- | --- | --- | --- |\n");
    for d in diffs {
        out.push_str(&format!(
            "| `{}` | {} | {} | {} | {} |\n",
            d.name, d.change, d.old_version, d.new_version, d.risk_note
        ));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 3. GitHub Actions Workflow Static Security Audit -> SARIF v2.1.0 & Markdown
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowFinding {
    pub rule_id: &'static str,
    pub level: &'static str,
    pub line: usize,
    pub message: String,
}

pub fn audit_github_workflow(yaml_text: &str) -> Vec<WorkflowFinding> {
    let mut findings = Vec::new();
    for (idx, raw) in yaml_text.lines().enumerate() {
        let line_no = idx + 1;
        let t = raw.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t.contains("pull_request_target") {
            findings.push(WorkflowFinding {
                rule_id: "gha.pull-request-target",
                level: "error",
                line: line_no,
                message: "pull_request_target runs with write/secret privileges on untrusted PR context".into(),
            });
        }
        if t.contains("permissions:") && t.contains("write-all") {
            findings.push(WorkflowFinding {
                rule_id: "gha.write-all-permissions",
                level: "error",
                line: line_no,
                message: "Overly broad `permissions: write-all`; apply least-privilege scopes".into(),
            });
        }
        if let Some(rest) = t.strip_prefix("uses:").or_else(|| t.strip_prefix("- uses:")) {
            let action = rest.trim().trim_matches(['"', '\'']);
            if let Some((_, ref_part)) = action.rsplit_once('@') {
                let ref_clean = ref_part.split_whitespace().next().unwrap_or("");
                let is_40_hex =
                    ref_clean.len() == 40 && ref_clean.bytes().all(|b| b.is_ascii_hexdigit());
                if !is_40_hex && !action.starts_with("./") {
                    findings.push(WorkflowFinding {
                        rule_id: "gha.unpinned-action-ref",
                        level: "warning",
                        line: line_no,
                        message: format!("Action `{action}` is not pinned to a 40-char commit SHA"),
                    });
                }
            }
        }
    }
    findings
}

pub fn audit_github_workflow_sarif(workflow_path: &str, yaml_text: &str) -> String {
    let findings = audit_github_workflow(yaml_text);
    let results: Vec<Value> = findings
        .into_iter()
        .map(|f| {
            json!({
                "ruleId": f.rule_id,
                "level": f.level,
                "message": { "text": f.message },
                "locations": [{
                    "physicalLocation": {
                        "artifactLocation": { "uri": workflow_path },
                        "region": { "startLine": f.line }
                    }
                }],
                "partialFingerprints": {
                    "lineRule": format!("{workflow_path}:{}:{}", f.rule_id, f.line)
                }
            })
        })
        .collect();

    serde_json::to_string_pretty(&json!({
        "version": "2.1.0",
        "runs": [{
            "tool": { "driver": { "name": "sorane-gha-audit", "semanticVersion": "0.1.0" } },
            "results": results
        }]
    }))
    .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// 4. License Compliance & Export Control (EAR / FEFTA) Triage XLSX
// ---------------------------------------------------------------------------

pub fn triage_license_and_export_xlsx(sbom_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let doc: Value = serde_json::from_slice(sbom_bytes).map_err(|e| format!("SBOM JSON: {e}"))?;
    let mut rows = Vec::new();

    let classify_license = |lic: &str| -> &'static str {
        let u = lic.to_ascii_uppercase();
        if u.contains("AGPL") || u.contains("GPL") {
            "Copyleft Review Required"
        } else if u.is_empty() || u == "NOASSERTION" {
            "Unknown License"
        } else {
            "Permissive / Standard"
        }
    };
    let classify_crypto_export = |name: &str, is_crypto: bool| -> &'static str {
        let l = name.to_ascii_lowercase();
        if is_crypto
            || l.contains("openssl")
            || l.contains("rustls")
            || l.contains("ring")
            || l.contains("crypto")
            || l.contains("aes")
            || l.contains("ml-kem")
            || l.contains("ml-dsa")
        {
            "EAR Cat 5 Pt 2 / 外為法9項 要確認"
        } else {
            "—"
        }
    };

    if let Some(comps) = doc["components"].as_array() {
        for c in comps {
            let name = c["name"].as_str().unwrap_or("—").to_string();
            let ver = c["version"].as_str().unwrap_or("—").to_string();
            let lic = c["licenses"]
                .as_array()
                .and_then(|arr| arr.first())
                .and_then(|l| {
                    l["license"]["id"]
                        .as_str()
                        .or_else(|| l["license"]["name"].as_str())
                        .or_else(|| l["expression"].as_str())
                })
                .unwrap_or("")
                .to_string();
            let lic_flag = classify_license(&lic);
            let is_crypto = c["type"].as_str() == Some("cryptographic-asset")
                || c.get("cryptoProperties").is_some();
            let export_flag = classify_crypto_export(&name, is_crypto);
            rows.push(vec![
                name,
                ver,
                if lic.is_empty() { "—".into() } else { lic },
                lic_flag.to_string(),
                export_flag.to_string(),
            ]);
        }
    }

    let headers: &[&str] = &[
        "Component",
        "Version",
        "License",
        "License Compliance",
        "Export Control (Crypto)",
    ];
    write_workbook([("License & Export Triage", headers, rows)])
}

// ---------------------------------------------------------------------------
// 5. OSPO Notices, OSS Intake Review, and PQC Exception Request Export
// ---------------------------------------------------------------------------

/// Generate a `THIRD-PARTY-NOTICES.md` attribution document from a CycloneDX or SPDX 2.x/3.0 JSON.
pub fn generate_third_party_notices_markdown(sbom_bytes: &[u8]) -> Result<String, String> {
    let doc: Value = serde_json::from_slice(sbom_bytes).map_err(|e| format!("SBOM JSON: {e}"))?;
    let mut entries: Vec<(String, String, String, String)> = Vec::new();

    if let Some(comps) = doc["components"].as_array() {
        for c in comps {
            let name = c["name"].as_str().unwrap_or("—").to_string();
            let ver = c["version"].as_str().unwrap_or("—").to_string();
            let lic = c["licenses"]
                .as_array()
                .and_then(|arr| arr.first())
                .and_then(|l| {
                    l["license"]["id"]
                        .as_str()
                        .or_else(|| l["license"]["name"].as_str())
                        .or_else(|| l["expression"].as_str())
                })
                .unwrap_or("NOASSERTION")
                .to_string();
            let copyright = c["copyright"]
                .as_str()
                .or_else(|| c["supplier"]["name"].as_str())
                .unwrap_or("—")
                .to_string();
            entries.push((name, ver, lic, copyright));
        }
    } else if let Some(pkgs) = doc["packages"].as_array() {
        for p in pkgs {
            let name = p["name"].as_str().unwrap_or("—").to_string();
            let ver = p["versionInfo"].as_str().unwrap_or("—").to_string();
            let lic = p["licenseConcluded"]
                .as_str()
                .or_else(|| p["licenseDeclared"].as_str())
                .unwrap_or("NOASSERTION")
                .to_string();
            let copyright = p["copyrightText"].as_str().unwrap_or("—").to_string();
            entries.push((name, ver, lic, copyright));
        }
    }

    entries.sort();
    entries.dedup();

    let mut out = String::from("# Third-Party Software Notices\n\n");
    if entries.is_empty() {
        out.push_str("No third-party components found in the supplied SBOM.\n");
        return Ok(out);
    }
    out.push_str("| Component | Version | License | Copyright / Supplier |\n| --- | --- | --- | --- |\n");
    for (name, ver, lic, copy) in entries {
        out.push_str(&format!(
            "| `{}` | `{}` | {} | {} |\n",
            name.replace('`', ""),
            ver.replace('`', ""),
            lic.replace('|', "\\|"),
            copy.replace('|', "\\|")
        ));
    }
    Ok(out)
}

/// Extract PQC exception-candidate rows from a migration plan XLSX workbook into
/// a structured Markdown approval-request draft (CA-EXC-01).
pub fn export_exception_requests_markdown(ledger_xlsx_bytes: &[u8]) -> Result<String, String> {
    use ibis_doc_model::{CellValue, sheet_calc::sheet_of_slide};

    let opened = crate::open(ledger_xlsx_bytes.to_vec()).map_err(|e| format!("XLSX open: {e}"))?;
    let sheet_id = opened
        .presentation
        .workbook
        .as_ref()
        .and_then(|wb| wb.sheets.first())
        .and_then(|s| s.slide)
        .ok_or("Missing migration ledger sheet")?;
    let sheet = opened
        .presentation
        .slides
        .iter()
        .find(|s| s.id == sheet_id)
        .and_then(sheet_of_slide)
        .ok_or("Missing migration ledger slide")?;

    let mut col_idx = BTreeMap::new();
    for c in sheet.cells_in_rows(0, 0) {
        col_idx.insert(c.text.clone(), c.column);
    }
    let find_col = |names: &[&str]| names.iter().find_map(|n| col_idx.get(*n).copied());
    let ref_c = find_col(&["BOM reference", "BOM参照"]);
    let name_c = find_col(&["Name", "名称"]);
    let sys_c = find_col(&["システム名", "System Name"]);
    let exc_c = find_col(&["例外の候補", "Exception Candidate"]);
    let target_c = find_col(&["目標期限", "Target date"]);
    let strat_c = find_col(&["移行方針", "Migration strategy"]);
    let rat_c = find_col(&["判断理由", "Rationale"]);

    let row_ids: BTreeSet<u32> = sheet
        .cells
        .iter()
        .filter_map(|c| (c.row > 0).then_some(c.row))
        .collect();

    let mut out = String::from("# 暗号移行 例外資産申請書ドラフト（CA-EXC-01）\n\n");
    let mut count = 0usize;
    for r in row_ids {
        let text_at = |c: Option<u32>| -> String {
            c.and_then(|col| sheet.cell(r, col))
                .map_or(String::new(), |cell| match &cell.value {
                    CellValue::Text(s) if cell.formula.is_none() => s.clone(),
                    _ => cell.text.clone(),
                })
        };
        let exc = text_at(exc_c);
        if !(exc == "候補" || exc.eq_ignore_ascii_case("yes") || exc.eq_ignore_ascii_case("candidate")) {
            continue;
        }
        count += 1;
        out.push_str(&format!(
            "## 例外申請 #{count}: {} (`{}`)\n\n",
            text_at(name_c),
            text_at(ref_c)
        ));
        out.push_str(&format!("- **システム名**: {}\n", text_at(sys_c)));
        out.push_str(&format!("- **目標期限**: {}\n", text_at(target_c)));
        out.push_str(&format!("- **移行方針・補償統制**: {}\n", text_at(strat_c)));
        out.push_str(&format!("- **例外理由**: {}\n\n", text_at(rat_c)));
    }
    if count == 0 {
        out.push_str("例外の候補としてマークされた資産はありません。\n");
    }
    Ok(out)
}

/// Generate a combined OSPO OSS Intake Review XLSX workbook from old/new lockfiles and SBOM JSON.
pub fn generate_oss_intake_review_xlsx(
    old_lock_bytes: &[u8],
    new_lock_bytes: &[u8],
    sbom_bytes: &[u8],
) -> Result<Vec<u8>, String> {
    let diffs = diff_lockfiles(old_lock_bytes, new_lock_bytes)?;
    let diff_rows: Vec<Vec<String>> = diffs
        .into_iter()
        .map(|d| vec![d.name, d.change, d.old_version, d.new_version, d.risk_note])
        .collect();
    let diff_headers: &[&str] = &["Package", "Change", "Old Version", "New Version", "Risk Note"];

    let doc: Value = serde_json::from_slice(sbom_bytes).map_err(|e| format!("SBOM JSON: {e}"))?;
    let mut lic_rows = Vec::new();
    if let Some(comps) = doc["components"].as_array() {
        for c in comps {
            let name = c["name"].as_str().unwrap_or("—").to_string();
            let ver = c["version"].as_str().unwrap_or("—").to_string();
            let lic = c["licenses"]
                .as_array()
                .and_then(|arr| arr.first())
                .and_then(|l| {
                    l["license"]["id"]
                        .as_str()
                        .or_else(|| l["license"]["name"].as_str())
                        .or_else(|| l["expression"].as_str())
                })
                .unwrap_or("NOASSERTION")
                .to_string();
            lic_rows.push(vec![name, ver, lic]);
        }
    }
    let lic_headers: &[&str] = &["Component", "Version", "License"];
    write_workbook([
        ("Lockfile Changes", diff_headers, diff_rows),
        ("SBOM Licenses", lic_headers, lic_rows),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audits_slsa_provenance_and_sbom() {
        let stmt = json!({
            "_type": "https://in-toto.io/Statement/v1",
            "subject": [{ "name": "sorane.AppImage", "digest": { "sha256": "deadbeef1234" } }],
            "predicateType": "https://slsa.dev/provenance/v1",
            "predicate": {
                "buildDefinition": {
                    "resolvedDependencies": [{ "uri": "git+https://github.com/sorane-dev/docs" }]
                },
                "runDetails": {
                    "builder": { "id": "https://github.com/actions/runner" }
                }
            }
        });
        let sbom = json!({
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "components": [{ "name": "serde", "version": "1.0.210" }]
        });
        let report = audit_slsa_provenance(
            stmt.to_string().as_bytes(),
            Some("deadbeef1234"),
            Some(sbom.to_string().as_bytes()),
        )
        .unwrap();
        assert!(report.checks.iter().all(|c| c.status == "PASS" || c.status == "WARN"));
        assert!(report.to_markdown().contains("Artifact SHA-256 Match"));
    }

    #[test]
    fn diffs_lockfile_with_typosquat_and_audits_workflow_sarif() {
        let old_lock = "[[package]]\nname = \"serde\"\nversion = \"1.0.200\"\n";
        let new_lock = "[[package]]\nname = \"serde\"\nversion = \"1.0.210\"\n\n[[package]]\nname = \"sered\"\nversion = \"0.1.0\"\n";
        let md = diff_lockfiles_markdown(old_lock.as_bytes(), new_lock.as_bytes()).unwrap();
        assert!(md.contains("Updated"));
        assert!(md.contains("Potential typosquatting"));

        let wf = "\
on: pull_request_target
permissions: write-all
jobs:
  build:
    steps:
      - uses: actions/checkout@v4
";
        let sarif_str = audit_github_workflow_sarif(".github/workflows/ci.yml", wf);
        let sarif: Value = serde_json::from_str(&sarif_str).unwrap();
        assert_eq!(sarif["runs"][0]["results"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn triages_license_and_export_control_xlsx() {
        let sbom = json!({
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "components": [
                { "name": "openssl", "version": "3.0.1", "licenses": [{ "license": { "id": "Apache-2.0" } }] },
                { "name": "gpl-tool", "version": "1.0.0", "licenses": [{ "license": { "id": "AGPL-3.0-only" } }] }
            ]
        });
        let xlsx = triage_license_and_export_xlsx(sbom.to_string().as_bytes()).unwrap();
        let opened = crate::open(xlsx).unwrap();
        assert_eq!(
            opened.presentation.workbook.as_ref().unwrap().sheets[0].name,
            "License & Export Triage"
        );
    }

    #[test]
    fn generates_ospo_notices_intake_and_pqc_exceptions() {
        let sbom = json!({
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "components": [
                { "name": "serde", "version": "1.0.210", "licenses": [{ "license": { "id": "MIT OR Apache-2.0" } }], "copyright": "Serde Developers" }
            ]
        })
        .to_string();
        let notices = generate_third_party_notices_markdown(sbom.as_bytes()).unwrap();
        assert!(notices.contains("`serde`"));
        assert!(notices.contains("MIT OR Apache-2.0"));
        assert!(notices.contains("Serde Developers"));

        let old_lock = b"[[package]]\nname = \"serde\"\nversion = \"1.0.200\"\n";
        let new_lock = b"[[package]]\nname = \"serde\"\nversion = \"1.0.210\"\n";
        let intake = generate_oss_intake_review_xlsx(old_lock, new_lock, sbom.as_bytes()).unwrap();
        let opened_intake = crate::open(intake).unwrap();
        assert_eq!(
            opened_intake.presentation.workbook.as_ref().unwrap().sheets[0].name,
            "Lockfile Changes"
        );

        let lp = crate::sbom_review::LedgerProfile::from_yaml_str(include_str!(
            "../../../../docs/templates/pqc-ledger-ds5x1-example.yaml"
        ))
        .unwrap();
        let cbom = json!({
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "components": [{
                "type": "cryptographic-asset",
                "bom-ref": "rsa-legacy",
                "name": "RSA-2048",
                "cryptoProperties": { "assetType": "algorithm", "algorithmProperties": { "primitive": "signature" } }
            }]
        })
        .to_string();
        let mut ov = BTreeMap::new();
        ov.insert("system_name".into(), "HSM-Gateway".into());
        ov.insert("exception_candidate".into(), "候補".into());
        let plan = crate::sbom_review::generate_profile_ledger_xlsx(
            ("cbom.json", cbom.as_bytes()),
            &lp,
            &ov,
        )
        .unwrap();
        let exc_md = export_exception_requests_markdown(&plan).unwrap();
        assert!(exc_md.contains("例外申請 #1: RSA-2048 (`rsa-legacy`)"));
        assert!(exc_md.contains("HSM-Gateway"));
    }
}
