// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Sorane-specific CBOM helpers layered on top of [`crate::sbom_review::cbom`]:
//! - Ed25519 SSHSIG detached signing/verification for CBOM payloads
//! - PQC milestone readiness Markdown summary
//! - `sshd_config` / `nginx.conf` / `openssl.cnf` -> CycloneDX 1.6 CBOM extraction
//! - Certificate expiry & PQC renewal timeline XLSX
//! - Pre-share operational sanitization checklist

use serde_json::{Value, json};

use crate::sbom_review::cbom::{
    QuantumClass, classify_algorithm_default, extract_crypto_assets, parse_json_bounded,
};
use crate::sbom_review::write_workbook;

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

/// Generate a PQC milestone readiness report in Markdown from a CycloneDX 1.6 CBOM JSON.
pub fn pqc_milestone_progress_markdown(cbom_bytes: &[u8]) -> Result<String, String> {
    let cbom = parse_json_bounded("CBOM JSON", cbom_bytes)?;
    let assets = extract_crypto_assets(&cbom)?;

    let mut total = 0usize;
    let mut pqc_ready = 0usize;
    let mut hybrid = 0usize;
    let mut immediate = 0usize;
    let mut classical_2030_2035 = 0usize;

    for asset in &assets {
        total += 1;
        match classify_algorithm_default(
            &asset.name,
            &asset.primitive,
            &asset.curve,
            &asset.parameter_set,
            asset.nist_quantum_security_level,
        ) {
            QuantumClass::QuantumSafe => pqc_ready += 1,
            QuantumClass::HybridPqc => hybrid += 1,
            QuantumClass::Deprecated => immediate += 1,
            QuantumClass::QuantumVulnerable => classical_2030_2035 += 1,
            QuantumClass::Unknown => pqc_ready += 1,
        }
    }

    let readiness_pct = if total == 0 {
        100.0
    } else {
        ((pqc_ready + hybrid) as f64 / total as f64) * 100.0
    };

    let mut out = String::from("# PQC 移行マイルストーン進捗レポート\n\n");
    out.push_str(&format!(
        "- **総暗号資産数**: {total}\n- **PQC / Hybrid 対応済み**: {} ({readiness_pct:.1}%)\n- **即時対応（Legacy/SHA-1 等）**: {immediate}\n- **2030/2035 期限対象（RSA/ECDSA/ECDH 等）**: {classical_2030_2035}\n\n",
        pqc_ready + hybrid
    ));
    out.push_str("| 区分 | 件数 | 基準・期限 |\n| --- | ---: | --- |\n");
    out.push_str(&format!("| PQC-Ready | {pqc_ready} | FIPS 203/204/205 準拠 |\n"));
    out.push_str(&format!("| Hybrid-PQC | {hybrid} | 移行期ハイブリッド |\n"));
    out.push_str(&format!("| Immediate (Legacy) | {immediate} | 即時廃止（SHA-1/MD5/3DES） |\n"));
    out.push_str(&format!(
        "| Classical Asymmetric | {classical_2030_2035} | NIST IR 8547 (2030/2035) / CNSA 2.0 |\n"
    ));
    Ok(out)
}

/// Parse `sshd_config`, `nginx.conf`, or `openssl.cnf` into a CycloneDX 1.6 CBOM JSON.
pub fn parse_crypto_config_to_cbom(filename: &str, text: &str) -> Result<Vec<u8>, String> {
    let lower_name = filename.to_ascii_lowercase();
    let kind = if lower_name.contains("sshd") {
        "sshd_config"
    } else if lower_name.contains("nginx") {
        "nginx.conf"
    } else if lower_name.contains("openssl") {
        "openssl.cnf"
    } else if text.contains("KexAlgorithms") || text.contains("HostKeyAlgorithms") {
        "sshd_config"
    } else if text.contains("ssl_protocols") || text.contains("ssl_ciphers") {
        "nginx.conf"
    } else {
        "openssl.cnf"
    };

    let mut components = Vec::<Value>::new();
    let mut push_algo = |directive: &str, token: &str, primitive: &str| {
        let clean = token.trim().trim_end_matches(';').trim_matches('"').trim_matches('\'');
        if clean.is_empty() || clean.starts_with('#') {
            return;
        }
        let idx = components.len() + 1;
        components.push(json!({
            "type": "cryptographic-asset",
            "bom-ref": format!("cfg-{idx}"),
            "name": clean,
            "cryptoProperties": {
                "assetType": "algorithm",
                "algorithmProperties": {
                    "primitive": primitive,
                }
            },
            "properties": [
                { "name": "sorane:config:source", "value": filename },
                { "name": "sorane:config:kind", "value": kind },
                { "name": "sorane:config:directive", "value": directive }
            ]
        }));
    };

    for raw_line in text.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if kind == "sshd_config" {
            let mut parts = line.split_whitespace();
            let key = parts.next().unwrap_or("");
            let rest = parts.collect::<Vec<_>>().join(" ");
            let prim = match key.to_ascii_lowercase().as_str() {
                "kexalgorithms" => Some("key-agree"),
                "ciphers" => Some("ae"),
                "macs" => Some("mac"),
                "hostkeyalgorithms" | "pubkeyacceptedalgorithms" | "pubkeyacceptedkeytypes" => {
                    Some("signature")
                }
                _ => None,
            };
            if let Some(p) = prim {
                for tok in rest.split(',') {
                    push_algo(key, tok.trim_start_matches('+').trim_start_matches('-'), p);
                }
            }
        } else if kind == "nginx.conf" {
            let trimmed = line.trim_end_matches(';').trim();
            let mut parts = trimmed.split_whitespace();
            let key = parts.next().unwrap_or("");
            match key.to_ascii_lowercase().as_str() {
                "ssl_protocols" => {
                    for tok in parts {
                        push_algo("ssl_protocols", tok, "protocol");
                    }
                }
                "ssl_ciphers" => {
                    for tok in parts.collect::<Vec<_>>().join("").split(':') {
                        push_algo("ssl_ciphers", tok, "ae");
                    }
                }
                "ssl_ecdh_curve" => {
                    for tok in parts.collect::<Vec<_>>().join("").split(':') {
                        push_algo("ssl_ecdh_curve", tok, "key-agree");
                    }
                }
                _ => {}
            }
        } else if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            match key.to_ascii_lowercase().as_str() {
                "minprotocol" | "maxprotocol" => push_algo(key, val, "protocol"),
                "cipherstring" | "ciphersuites" => {
                    for tok in val.split(':') {
                        push_algo(key, tok, "ae");
                    }
                }
                "groups" => {
                    for tok in val.split(':') {
                        push_algo(key, tok, "key-agree");
                    }
                }
                "signaturealgorithms" => {
                    for tok in val.split(':') {
                        push_algo(key, tok, "signature");
                    }
                }
                _ => {}
            }
        }
    }

    let doc = json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.6",
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "name": filename,
                "bom-ref": format!("config:{filename}")
            }
        },
        "components": components
    });
    serde_json::to_vec_pretty(&doc).map_err(|e| format!("serialize CBOM JSON: {e}"))
}

fn parse_ymd_days(date_str: &str) -> Option<i64> {
    let date_part = date_str.get(0..10)?;
    let mut parts = date_part.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    let y_adj = y - if m <= 2 { 1 } else { 0 };
    let era = y_adj.div_euclid(400);
    let yoe = y_adj.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe - 719468)
}

/// Generate a Certificate Expiry & PQC Renewal Timeline XLSX workbook from a CycloneDX CBOM.
pub fn certificate_expiry_alerts_xlsx(cbom_bytes: &[u8], as_of_date: &str) -> Result<Vec<u8>, String> {
    let doc = parse_json_bounded("CBOM JSON", cbom_bytes)?;
    let as_of_days = parse_ymd_days(as_of_date);
    let mut rows = Vec::new();
    let mut expired = 0usize;
    let mut soon_30 = 0usize;
    let mut soon_90 = 0usize;

    if let Some(comps) = doc["components"].as_array() {
        for c in comps {
            let asset_type = c["cryptoProperties"]["assetType"].as_str().unwrap_or("");
            if asset_type != "certificate"
                && c.get("cryptoProperties")
                    .and_then(|cp| cp.get("certificateProperties"))
                    .is_none()
            {
                continue;
            }
            let bom_ref = c["bom-ref"].as_str().unwrap_or("—").to_string();
            let name = c["name"].as_str().unwrap_or("—").to_string();
            let cert = &c["cryptoProperties"]["certificateProperties"];
            let subject = cert["subjectName"].as_str().unwrap_or(&name).to_string();
            let not_after = cert["notValidAfter"].as_str().unwrap_or("").to_string();
            let sig_ref = cert["signatureAlgorithmRef"].as_str().unwrap_or("—").to_string();

            let (bucket, days_left, action) = match (as_of_days, parse_ymd_days(&not_after)) {
                (Some(now), Some(exp)) => {
                    let diff = exp - now;
                    if diff < 0 {
                        expired += 1;
                        ("Expired", diff.to_string(), "Immediate renewal; migrate to ML-DSA / dual-cert if supported")
                    } else if diff <= 30 {
                        soon_30 += 1;
                        ("Expiring <=30d", diff.to_string(), "Urgent renewal; verify PQC/hybrid chain compatibility")
                    } else if diff <= 90 {
                        soon_90 += 1;
                        ("Expiring <=90d", diff.to_string(), "Schedule renewal and test PQC-capable CA profile")
                    } else {
                        ("Valid >90d", diff.to_string(), "Monitor against PQC migration target date")
                    }
                }
                _ => ("Unknown", "—".to_string(), "Populate certificateProperties.notValidAfter (ISO-8601)"),
            };
            rows.push(vec![
                bom_ref,
                subject,
                if not_after.is_empty() { "—".into() } else { not_after },
                days_left,
                bucket.to_string(),
                sig_ref,
                action.to_string(),
            ]);
        }
    }

    let headers: &[&str] = &[
        "BOM reference",
        "Subject / Certificate",
        "Not Valid After",
        "Days Remaining",
        "Alert Status",
        "Signature Ref",
        "Recommended Action",
    ];
    let sum_headers: &[&str] = &["As-Of Date", "Total Certificates", "Expired", "Expiring <=30d", "Expiring <=90d"];
    let sum_rows = vec![vec![
        as_of_date.to_string(),
        rows.len().to_string(),
        expired.to_string(),
        soon_30.to_string(),
        soon_90.to_string(),
    ]];
    write_workbook([
        ("Certificate Expiry Alerts", headers, rows),
        ("Summary", sum_headers, sum_rows),
    ])
}

/// Inspect a CBOM JSON or migration plan XLSX for sensitive operational fields before external sharing.
pub fn pre_share_sanitization_checklist_markdown(filename: &str, bytes: &[u8]) -> Result<String, String> {
    let mut findings: Vec<(&'static str, &'static str, String)> = Vec::new();
    let lower_name = filename.to_ascii_lowercase();

    if lower_name.ends_with(".json") {
        let text = std::str::from_utf8(bytes).map_err(|e| format!("UTF-8: {e}"))?;
        let doc: Value = serde_json::from_str(text).map_err(|e| format!("JSON: {e}"))?;
        let has_private_key = text.contains("private-key")
            || text.contains("BEGIN PRIVATE KEY")
            || text.contains("BEGIN RSA PRIVATE KEY");
        findings.push((
            if has_private_key { "REDACT" } else { "PASS" },
            "Private key material",
            if has_private_key {
                "Detected private-key indicator or PEM header; strip before sharing".into()
            } else {
                "No private key material markers found".into()
            },
        ));
        let has_email = text.contains('@');
        findings.push((
            if has_email { "REVIEW" } else { "PASS" },
            "Contact emails / personal identifiers",
            if has_email {
                "Contains '@' (possible email addresses or author metadata); verify external shareability".into()
            } else {
                "No '@' email markers found".into()
            },
        ));
        let has_internal_host = text.contains(".local")
            || text.contains(".internal")
            || text.contains("10.")
            || text.contains("192.168.");
        findings.push((
            if has_internal_host { "REVIEW" } else { "PASS" },
            "Internal hostnames / RFC1918 IPs",
            if has_internal_host {
                "Contains internal domain/IP patterns (.local / .internal / 10.* / 192.168.*)".into()
            } else {
                "No obvious internal hostname/IP patterns found".into()
            },
        ));
        let comp_count = doc["components"].as_array().map_or(0, Vec::len);
        findings.push(("INFO", "Component count", format!("{comp_count} component(s) in JSON")));
    } else {
        let opened = crate::open(bytes.to_vec()).map_err(|e| format!("Workbook: {e}"))?;
        let mut sheet_count = 0usize;
        let mut email_cells = 0usize;
        let mut note_cells = 0usize;
        if let Some(wb) = opened.presentation.workbook.as_ref() {
            sheet_count = wb.sheets.len();
            for s in &wb.sheets {
                if let Some(id) = s.slide
                    && let Some(sl) = opened.presentation.slides.iter().find(|sl| sl.id == id)
                    && let Some(sheet) = ibis_doc_model::sheet_calc::sheet_of_slide(sl)
                {
                    for c in sheet.cells_in_rows(0, 5000) {
                        if c.text.contains('@') {
                            email_cells += 1;
                        }
                        if c.text.contains("Rationale")
                            || c.text.contains("Evidence")
                            || c.text.contains("internal")
                        {
                            note_cells += 1;
                        }
                    }
                }
            }
        }
        findings.push((
            if email_cells > 0 { "REVIEW" } else { "PASS" },
            "Owner / email cells",
            format!("{email_cells} cell(s) containing '@' (consider anonymizing Owner before external sharing)"),
        ));
        findings.push((
            if note_cells > 0 { "REVIEW" } else { "PASS" },
            "Rationale / Evidence / internal notes",
            format!("{note_cells} cell(s) referencing Rationale/Evidence/internal; verify TLP clearance"),
        ));
        findings.push(("INFO", "Worksheet count", format!("{sheet_count} sheet(s) inspected")));
    }

    let mut out = format!("# Pre-Share Sanitization Checklist: `{filename}`\n\n");
    out.push_str("| Status | Check | Detail |\n| --- | --- | --- |\n");
    for (status, check, detail) in findings {
        out.push_str(&format!("| {status} | {check} | {detail} |\n"));
    }
    Ok(out)
}
