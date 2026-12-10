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
}
