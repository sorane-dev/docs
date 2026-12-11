// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! PQC migration insights:
//! 1. CBOM x SBOM dependency path & crypto-agility size-overhead analysis
//! 2. Long-term signed document (PDF / OOXML / CMS) PQC re-signing audit ledger
//! 3. TLS scan (`testssl.sh` JSON / `sslscan` XML) -> CycloneDX 1.6 CBOM JSON
//! 4. PQC milestone readiness report (NIST IR 8547 / CNSA 2.0 / CRYPTREC)

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ibis_ooxml::package::Package;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::super::write_workbook;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CryptoAgilityPath {
    pub path: Vec<String>,
    pub crypto_asset: String,
    pub primitive: String,
    pub risk: String,
    pub recommended_replacement: String,
    pub size_overhead_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CryptoAgilityReport {
    pub total_crypto_assets: usize,
    pub vulnerable_assets: usize,
    pub paths: Vec<CryptoAgilityPath>,
}

impl CryptoAgilityReport {
    pub fn to_mermaid(&self) -> String {
        let mut out = String::from("flowchart LR\n");
        if self.paths.is_empty() {
            out.push_str("  clean[\"No quantum-vulnerable crypto paths detected\"]\n");
            return out;
        }
        let mut edges: BTreeSet<(String, String)> = BTreeSet::new();
        for p in &self.paths {
            for win in p.path.windows(2) {
                edges.insert((win[0].clone(), win[1].clone()));
            }
            if let Some(last) = p.path.last() {
                edges.insert((
                    last.clone(),
                    format!("{} [{}]", p.crypto_asset, p.risk),
                ));
            }
        }
        let mut node_ids: BTreeMap<String, String> = BTreeMap::new();
        let mut idx = 0usize;
        let mut get_id = |label: &str| -> String {
            if let Some(id) = node_ids.get(label) {
                return id.clone();
            }
            let id = format!("n{idx}");
            idx += 1;
            node_ids.insert(label.to_string(), id.clone());
            id
        };
        for (a, b) in edges {
            let ida = get_id(&a);
            let idb = get_id(&b);
            let la = a.replace('"', "'");
            let lb = b.replace('"', "'");
            out.push_str(&format!("  {ida}[\"{la}\"] --> {idb}[\"{lb}\"]\n"));
        }
        out
    }
}

fn classify_crypto_for_agility(name: &str, primitive: &str, algo: &Value) -> (&'static str, &'static str, &'static str) {
    let lower = format!(
        "{} {} {}",
        name.to_ascii_lowercase(),
        primitive.to_ascii_lowercase(),
        algo["parameterSetIdentifier"].as_str().unwrap_or("").to_ascii_lowercase()
    );
    if lower.contains("ml-kem") || lower.contains("mlkem") || lower.contains("ml-dsa") || lower.contains("mldsa") || lower.contains("slh-dsa") {
        if lower.contains("x25519") || lower.contains("p256") || lower.contains("hybrid") {
            return ("Hybrid-PQC", "Already PQC hybrid", "0 B (already hybrid)");
        }
        return ("PQC-Ready", "Already PQC", "0 B (already PQC)");
    }
    if lower.contains("sha-1") || lower.contains("sha1") || lower.contains("md5") || lower.contains("3des") || lower.contains("rc4") {
        return (
            "Immediate (Legacy)",
            "SHA-256/384 or AES-256-GCM",
            "Minimal (0-16 B)",
        );
    }
    if lower.contains("rsa") {
        return (
            "Quantum-Vulnerable (NIST 2030/2035)",
            "ML-DSA-65 (sig) / ML-KEM-768 (kem)",
            "Sig: ~256 B -> ~3,309 B (+3,053 B); Key: ~270 B -> ~1,952 B",
        );
    }
    if lower.contains("ecdsa") || lower.contains("ed25519") || lower.contains("p-256") || lower.contains("p-384") {
        return (
            "Quantum-Vulnerable (NIST 2030/2035)",
            "ML-DSA-44/65 or Composite",
            "Sig: ~64 B -> ~2,420-3,309 B (+2,356-3,245 B)",
        );
    }
    if lower.contains("ecdh") || lower.contains("x25519") || lower.contains("dh") {
        return (
            "Quantum-Vulnerable (HNDL)",
            "X25519MLKEM768 or ML-KEM-768",
            "KEM share: 32 B -> 1,216 B (+1,184 B)",
        );
    }
    ("Classical-Symmetric/Hash", "Keep / verify >=128-bit PQ security", "0 B")
}

/// Join CycloneDX SBOM dependency graph with CBOM crypto assets to trace
/// which packages introduce quantum-vulnerable cryptography.
pub fn analyze_crypto_dependency_paths(
    sbom_bytes: &[u8],
    cbom_bytes: &[u8],
) -> Result<CryptoAgilityReport, String> {
    let sbom: Value = serde_json::from_slice(sbom_bytes).map_err(|e| format!("SBOM JSON: {e}"))?;
    let cbom: Value = serde_json::from_slice(cbom_bytes).map_err(|e| format!("CBOM JSON: {e}"))?;

    let mut labels: BTreeMap<String, String> = BTreeMap::new();
    let mut adj: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut in_degree: BTreeMap<String, usize> = BTreeMap::new();

    for doc in [&sbom, &cbom] {
        if let Some(root_ref) = doc["metadata"]["component"]["bom-ref"].as_str() {
            let name = doc["metadata"]["component"]["name"]
                .as_str()
                .unwrap_or(root_ref);
            labels.entry(root_ref.to_string()).or_insert_with(|| name.to_string());
            in_degree.entry(root_ref.to_string()).or_insert(0);
        }
        if let Some(comps) = doc["components"].as_array() {
            for c in comps {
                if let Some(r) = c["bom-ref"].as_str() {
                    let name = c["name"].as_str().unwrap_or(r);
                    let ver = c["version"].as_str().unwrap_or("");
                    let label = if ver.is_empty() {
                        name.to_string()
                    } else {
                        format!("{name}@{ver}")
                    };
                    labels.entry(r.to_string()).or_insert(label);
                    in_degree.entry(r.to_string()).or_insert(0);
                }
            }
        }
        if let Some(deps) = doc["dependencies"].as_array() {
            for d in deps {
                let Some(src) = d["ref"].as_str() else { continue };
                in_degree.entry(src.to_string()).or_insert(0);
                for key in ["dependsOn", "provides"] {
                    if let Some(targets) = d[key].as_array() {
                        for t in targets {
                            if let Some(dst) = t.as_str() {
                                adj.entry(src.to_string()).or_default().insert(dst.to_string());
                                *in_degree.entry(dst.to_string()).or_insert(0) += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    let roots: Vec<String> = in_degree
        .iter()
        .filter(|&(_, &deg)| deg == 0)
        .map(|(k, _)| k.clone())
        .collect();

    let mut total_crypto_assets = 0usize;
    let mut vulnerable_assets = 0usize;
    let mut crypto_nodes: BTreeMap<String, (String, String, &'static str, &'static str, &'static str)> = BTreeMap::new();

    if let Some(comps) = cbom["components"].as_array() {
        for c in comps {
            if c["type"].as_str() == Some("cryptographic-asset") || c.get("cryptoProperties").is_some() {
                total_crypto_assets += 1;
                let r = c["bom-ref"].as_str().unwrap_or("").to_string();
                let name = c["name"].as_str().unwrap_or(&r).to_string();
                let cp = &c["cryptoProperties"];
                let algo = &cp["algorithmProperties"];
                let primitive = algo["primitive"].as_str().unwrap_or("unspecified").to_string();
                let (risk, repl, overhead) = classify_crypto_for_agility(&name, &primitive, algo);
                if risk.starts_with("Quantum-Vulnerable") || risk.starts_with("Immediate") {
                    vulnerable_assets += 1;
                    if !r.is_empty() {
                        crypto_nodes.insert(r, (name, primitive, risk, repl, overhead));
                    }
                }
            }
        }
    }

    let mut paths = Vec::new();
    for (target_ref, (cname, prim, risk, repl, overhead)) in &crypto_nodes {
        // BFS from each root (or direct parent) to target_ref
        let mut found_path: Option<Vec<String>> = None;
        for root in &roots {
            let mut q = VecDeque::new();
            let mut parent: BTreeMap<String, Option<String>> = BTreeMap::new();
            q.push_back(root.clone());
            parent.insert(root.clone(), None);
            while let Some(cur) = q.pop_front() {
                if &cur == target_ref {
                    let mut rev = Vec::new();
                    let mut p = Some(cur);
                    while let Some(node) = p {
                        rev.push(labels.get(&node).cloned().unwrap_or(node.clone()));
                        p = parent.get(&node).and_then(|x| x.clone());
                    }
                    rev.reverse();
                    found_path = Some(rev);
                    break;
                }
                if let Some(nexts) = adj.get(&cur) {
                    for nxt in nexts {
                        if !parent.contains_key(nxt) {
                            parent.insert(nxt.clone(), Some(cur.clone()));
                            q.push_back(nxt.clone());
                        }
                    }
                }
            }
            if found_path.is_some() {
                break;
            }
        }
        let path = found_path.unwrap_or_else(|| {
            vec![labels.get(target_ref).cloned().unwrap_or_else(|| cname.clone())]
        });
        paths.push(CryptoAgilityPath {
            path,
            crypto_asset: cname.clone(),
            primitive: prim.clone(),
            risk: (*risk).to_string(),
            recommended_replacement: (*repl).to_string(),
            size_overhead_note: (*overhead).to_string(),
        });
    }

    Ok(CryptoAgilityReport {
        total_crypto_assets,
        vulnerable_assets,
        paths,
    })
}

/// Export CBOM x SBOM crypto-agility dependency paths as an XLSX workbook.
pub fn crypto_agility_xlsx(sbom_bytes: &[u8], cbom_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let report = analyze_crypto_dependency_paths(sbom_bytes, cbom_bytes)?;
    let rows: Vec<Vec<String>> = report
        .paths
        .iter()
        .map(|p| {
            vec![
                p.path.join(" -> "),
                p.crypto_asset.clone(),
                p.primitive.clone(),
                p.risk.clone(),
                p.recommended_replacement.clone(),
                p.size_overhead_note.clone(),
            ]
        })
        .collect();
    let headers: &[&str] = &[
        "Dependency Path",
        "Crypto Asset",
        "Primitive",
        "Risk",
        "Recommended PQC Replacement",
        "Estimated Size Overhead",
    ];
    let summary_headers: &[&str] = &["Total Crypto Assets", "Vulnerable / Legacy Assets", "Traced Paths"];
    write_workbook([
        ("Dependency Paths", headers, rows),
        (
            "Summary",
            summary_headers,
            vec![vec![
                report.total_crypto_assets.to_string(),
                report.vulnerable_assets.to_string(),
                report.paths.len().to_string(),
            ]],
        ),
    ])
}

/// Audit signed PDF / OOXML / CMS documents for PQC re-signing & LTV readiness.
pub fn audit_signed_documents_xlsx(inputs: &[(&str, &[u8])]) -> Result<Vec<u8>, String> {
    let mut rows = Vec::with_capacity(inputs.len());
    for (name, bytes) in inputs {
        let lower_name = name.to_ascii_lowercase();
        let (kind, sig_status, weakest_algo, deadline, action) = if bytes.starts_with(b"%PDF-") {
            let text = String::from_utf8_lossy(bytes);
            let has_sig = text.contains("/ByteRange") || text.contains("/adbe.pkcs7");
            let has_tsa = text.contains("/DocTimeStamp") || text.contains("ETSI.RFC3161");
            if !has_sig {
                ("PDF", "Unsigned", "—", "—", "No signature found")
            } else if has_tsa {
                (
                    "PDF (PAdES/TSA)",
                    "Signed + Timestamped",
                    "Classical CMS (verify RSA/ECDSA)",
                    "NIST 2030/2035",
                    "Plan Archive Time-Stamp / ML-DSA re-signing before 2030",
                )
            } else {
                (
                    "PDF",
                    "Signed (No DocTimeStamp)",
                    "Classical CMS",
                    "Immediate / Before 2030",
                    "Add RFC 3161 LTV timestamp and plan PQC re-signing",
                )
            }
        } else if lower_name.ends_with(".docx")
            || lower_name.ends_with(".xlsx")
            || lower_name.ends_with(".pptx")
        {
            match Package::open(bytes.to_vec()) {
                Ok(pkg) => {
                    let sig_parts: Vec<&str> = pkg
                        .names()
                        .into_iter()
                        .filter(|n| n.to_ascii_lowercase().contains("_xmlsignatures/"))
                        .collect();
                    if sig_parts.is_empty() {
                        ("OOXML", "Unsigned", "—", "—", "No XMLDSig parts found")
                    } else {
                        let mut weakest = "XMLDSig (RSA/ECDSA)";
                        let mut urgent = false;
                        for part in sig_parts {
                            if let Ok(raw) = pkg.read(part) {
                                let xml = String::from_utf8_lossy(&raw);
                                if xml.contains("xmldsig#rsa-sha1") || xml.contains("xmldsig#sha1") {
                                    weakest = "RSA-SHA1 (Weak Legacy)";
                                    urgent = true;
                                }
                            }
                        }
                        if urgent {
                            (
                                "OOXML",
                                "Signed (Legacy SHA-1)",
                                weakest,
                                "Immediate",
                                "Re-sign with SHA-256+ and plan PQC transition",
                            )
                        } else {
                            (
                                "OOXML",
                                "Signed",
                                weakest,
                                "NIST 2030/2035",
                                "Track for PQC XMLDSig / Detached COSE migration",
                            )
                        }
                    }
                }
                Err(_) => ("OOXML", "Unreadable", "—", "—", "Failed to open OOXML ZIP"),
            }
        } else {
            let text = String::from_utf8_lossy(bytes);
            if text.contains("BEGIN PKCS7") || text.contains("BEGIN CMS") || lower_name.ends_with(".p7s") {
                (
                    "CMS / P7S",
                    "Detached/Embedded CMS",
                    "Classical PKCS#7 / CMS",
                    "NIST 2030/2035",
                    "Verify signer cert with sorane-pki & plan ML-DSA re-signing",
                )
            } else {
                ("Unknown", "Not inspected", "—", "—", "Unsupported artifact type")
            }
        };

        rows.push(vec![
            (*name).to_string(),
            kind.to_string(),
            sig_status.to_string(),
            weakest_algo.to_string(),
            deadline.to_string(),
            action.to_string(),
        ]);
    }

    let headers: &[&str] = &[
        "Document",
        "Format",
        "Signature Status",
        "Weakest Observed Primitive",
        "Target Deadline",
        "Recommended Action",
    ];
    write_workbook([("PQC Document Audit", headers, rows)])
}

/// Convert a `testssl.sh` JSON or `sslscan` XML report into a CycloneDX 1.6 CBOM JSON.
pub fn cbom_from_tls_scan(input: (&str, &[u8])) -> Result<Vec<u8>, String> {
    let trimmed = std::str::from_utf8(input.1)
        .map_err(|e| format!("{}: {e}", input.0))?
        .trim();
    let mut components = Vec::new();
    let mut seen = BTreeSet::new();

    let mut push_tls_asset = |name: String, protocol_ver: &str, primitive: &str| {
        if !seen.insert((name.clone(), protocol_ver.to_string())) {
            return;
        }
        let bom_ref = format!("tls-{}", seen.len());
        components.push(json!({
            "type": "cryptographic-asset",
            "bom-ref": bom_ref,
            "name": name,
            "cryptoProperties": {
                "assetType": "protocol",
                "protocolProperties": {
                    "type": "tls",
                    "version": protocol_ver
                },
                "algorithmProperties": {
                    "primitive": primitive
                }
            }
        }));
    };

    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        let val: Value = serde_json::from_str(trimmed).map_err(|e| format!("{}: {e}", input.0))?;
        let entries = if let Some(arr) = val.as_array() {
            arr.as_slice()
        } else if let Some(arr) = val["scanResult"].as_array() {
            arr.as_slice()
        } else {
            return Err("Expected testssl.sh JSON array or scanResult".into());
        };
        for item in entries {
            let id = item["id"].as_str().unwrap_or("");
            let finding = item["finding"].as_str().unwrap_or("");
            if finding.is_empty() {
                continue;
            }
            if id.starts_with("TLS") || id.contains("cipher") || id.contains("FS_") || id.contains("KEM") {
                let ver = if id.contains("1_3") || finding.contains("TLSv1.3") {
                    "1.3"
                } else if id.contains("1_2") || finding.contains("TLSv1.2") {
                    "1.2"
                } else {
                    "unknown"
                };
                let prim = if finding.to_ascii_uppercase().contains("MLKEM") {
                    "kem"
                } else {
                    "other"
                };
                push_tls_asset(format!("{id}: {finding}"), ver, prim);
            }
        }
    } else if trimmed.starts_with('<') {
        for chunk in trimmed.split("<cipher ").skip(1) {
            let tag = chunk.split('>').next().unwrap_or("");
            let attr = |k: &str| -> Option<String> {
                let needle = format!("{k}=\"");
                let start = tag.find(&needle)? + needle.len();
                let end = tag[start..].find('"')?;
                Some(tag[start..start + end].to_string())
            };
            let ver = attr("sslversion").unwrap_or_else(|| "unknown".into());
            let cipher = attr("cipher").unwrap_or_else(|| "unknown".into());
            push_tls_asset(cipher, &ver, "other");
        }
    } else {
        return Err("Expected testssl.sh JSON or sslscan XML".into());
    }

    let cbom = json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.6",
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "name": input.0,
                "bom-ref": "tls-target"
            }
        },
        "components": components
    });
    serde_json::to_vec_pretty(&cbom).map_err(|e| e.to_string())
}

/// Generate a PQC milestone readiness report in Markdown from a CycloneDX 1.6 CBOM JSON.
pub fn pqc_milestone_progress_markdown(cbom_bytes: &[u8]) -> Result<String, String> {
    let cbom: Value = serde_json::from_slice(cbom_bytes).map_err(|e| format!("CBOM JSON: {e}"))?;
    let comps = cbom["components"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut total = 0usize;
    let mut pqc_ready = 0usize;
    let mut hybrid = 0usize;
    let mut immediate = 0usize;
    let mut classical_2030_2035 = 0usize;

    for c in comps {
        if c["type"].as_str() != Some("cryptographic-asset") && c.get("cryptoProperties").is_none() {
            continue;
        }
        total += 1;
        let name = c["name"].as_str().unwrap_or("");
        let algo = &c["cryptoProperties"]["algorithmProperties"];
        let prim = algo["primitive"].as_str().unwrap_or("");
        let (risk, _, _) = classify_crypto_for_agility(name, prim, algo);
        match risk {
            "PQC-Ready" => pqc_ready += 1,
            "Hybrid-PQC" => hybrid += 1,
            "Immediate (Legacy)" => immediate += 1,
            r if r.starts_with("Quantum-Vulnerable") => classical_2030_2035 += 1,
            _ => pqc_ready += 1,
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
    out.push_str(&format!("| Classical Asymmetric | {classical_2030_2035} | NIST IR 8547 (2030/2035) / CNSA 2.0 |\n"));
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
    // Howard Hinnant civil-from-days / days-from-civil
    let y_adj = y - if m <= 2 { 1 } else { 0 };
    let era = y_adj.div_euclid(400);
    let yoe = y_adj.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe - 719468)
}

/// Generate a Certificate Expiry & PQC Renewal Timeline XLSX workbook from a CycloneDX CBOM.
pub fn certificate_expiry_alerts_xlsx(cbom_bytes: &[u8], as_of_date: &str) -> Result<Vec<u8>, String> {
    let doc: Value = serde_json::from_slice(cbom_bytes).map_err(|e| format!("CBOM JSON: {e}"))?;
    let as_of_days = parse_ymd_days(as_of_date);
    let mut rows = Vec::new();
    let mut expired = 0usize;
    let mut soon_30 = 0usize;
    let mut soon_90 = 0usize;

    if let Some(comps) = doc["components"].as_array() {
        for c in comps {
            let asset_type = c["cryptoProperties"]["assetType"].as_str().unwrap_or("");
            if asset_type != "certificate" && c.get("cryptoProperties").and_then(|cp| cp.get("certificateProperties")).is_none() {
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
        let has_internal_host = text.contains(".local") || text.contains(".internal") || text.contains("10.") || text.contains("192.168.");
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
                        if c.text.contains("Rationale") || c.text.contains("Evidence") || c.text.contains("internal") {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traces_cbom_sbom_dependency_paths_and_exports_agility_xlsx() {
        let sbom = json!({
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "metadata": { "component": { "bom-ref": "app", "name": "sorane-app" } },
            "components": [
                { "bom-ref": "tls-lib", "name": "rustls", "version": "0.23.0" },
                { "bom-ref": "crypto-core", "name": "ring", "version": "0.17.8" }
            ],
            "dependencies": [
                { "ref": "app", "dependsOn": ["tls-lib"] },
                { "ref": "tls-lib", "dependsOn": ["crypto-core"] }
            ]
        })
        .to_string();
        let cbom = json!({
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "components": [
                {
                    "type": "cryptographic-asset",
                    "bom-ref": "rsa-2048",
                    "name": "RSA-2048",
                    "cryptoProperties": {
                        "assetType": "algorithm",
                        "algorithmProperties": { "primitive": "signature" }
                    }
                },
                {
                    "type": "cryptographic-asset",
                    "bom-ref": "ml-kem-768",
                    "name": "ML-KEM-768",
                    "cryptoProperties": {
                        "assetType": "algorithm",
                        "algorithmProperties": { "primitive": "kem" }
                    }
                }
            ],
            "dependencies": [
                { "ref": "crypto-core", "provides": ["rsa-2048"] }
            ]
        })
        .to_string();

        let report = analyze_crypto_dependency_paths(sbom.as_bytes(), cbom.as_bytes()).unwrap();
        assert_eq!(report.total_crypto_assets, 2);
        assert_eq!(report.vulnerable_assets, 1);
        assert_eq!(
            report.paths[0].path,
            vec!["sorane-app", "rustls@0.23.0", "ring@0.17.8", "RSA-2048"]
        );
        assert!(report.to_mermaid().contains("flowchart LR"));

        let xlsx = crypto_agility_xlsx(sbom.as_bytes(), cbom.as_bytes()).unwrap();
        let opened = crate::open(xlsx).unwrap();
        assert_eq!(
            opened.presentation.workbook.as_ref().unwrap().sheets[0].name,
            "Dependency Paths"
        );

        let md = pqc_milestone_progress_markdown(cbom.as_bytes()).unwrap();
        assert!(md.contains("50.0%"));
    }

    #[test]
    fn converts_tls_scan_to_cbom_and_audits_signed_documents() {
        let testssl = json!([
            { "id": "TLS1_3", "finding": "offered (TLSv1.3)" },
            { "id": "FS_KEM", "finding": "X25519MLKEM768" }
        ])
        .to_string();
        let cbom_bytes = cbom_from_tls_scan(("testssl.json", testssl.as_bytes())).unwrap();
        let cbom: Value = serde_json::from_slice(&cbom_bytes).unwrap();
        assert_eq!(cbom["bomFormat"], "CycloneDX");
        assert_eq!(cbom["components"].as_array().unwrap().len(), 2);

        let pdf = b"%PDF-1.7\n1 0 obj << /ByteRange [0 10 20 30] >> endobj\n";
        let xlsx = audit_signed_documents_xlsx(&[("contract.pdf", pdf)]).unwrap();
        let opened = crate::open(xlsx).unwrap();
        assert_eq!(
            opened.presentation.workbook.as_ref().unwrap().sheets[0].name,
            "PQC Document Audit"
        );
    }

    #[test]
    fn crypto_config_cert_expiry_and_preshare_sanitization() {
        let sshd = "KexAlgorithms sntrup761x25519-sha512@openssh.com,curve25519-sha256\nCiphers aes256-gcm@openssh.com\nHostKeyAlgorithms ssh-ed25519,ssh-rsa\n";
        let cfg_cbom = parse_crypto_config_to_cbom("sshd_config", sshd).unwrap();
        let cfg_val: Value = serde_json::from_slice(&cfg_cbom).unwrap();
        assert_eq!(cfg_val["bomFormat"], "CycloneDX");
        assert!(cfg_val["components"].as_array().unwrap().len() >= 5);

        let cert_cbom = json!({
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "components": [
                {
                    "type": "cryptographic-asset",
                    "bom-ref": "cert-expired",
                    "name": "legacy.example.invalid",
                    "cryptoProperties": {
                        "assetType": "certificate",
                        "certificateProperties": {
                            "subjectName": "CN=legacy.example.invalid",
                            "notValidAfter": "2026-12-01T00:00:00Z",
                            "signatureAlgorithmRef": "rsa-2048"
                        }
                    }
                },
                {
                    "type": "cryptographic-asset",
                    "bom-ref": "cert-soon",
                    "name": "api.example.invalid",
                    "cryptoProperties": {
                        "assetType": "certificate",
                        "certificateProperties": {
                            "subjectName": "CN=api.example.invalid",
                            "notValidAfter": "2026-12-25T00:00:00Z",
                            "signatureAlgorithmRef": "ecdsa-p256"
                        }
                    }
                }
            ]
        })
        .to_string();
        let cert_xlsx = certificate_expiry_alerts_xlsx(cert_cbom.as_bytes(), "2026-12-10").unwrap();
        let opened = crate::open(cert_xlsx).unwrap();
        assert_eq!(
            opened.presentation.workbook.as_ref().unwrap().sheets[0].name,
            "Certificate Expiry Alerts"
        );

        let dirty_cbom = r#"{"bomFormat":"CycloneDX","specVersion":"1.6","components":[{"name":"alice@internal.local"}]}"#;
        let checklist = pre_share_sanitization_checklist_markdown("vendor-cbom.json", dirty_cbom.as_bytes()).unwrap();
        assert!(checklist.contains("REVIEW"));
        assert!(checklist.contains("Contact emails"));
    }
}
