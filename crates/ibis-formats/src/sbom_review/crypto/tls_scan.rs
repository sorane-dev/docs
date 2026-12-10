// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Policy-agnostic TLS scan normalization (`sslyze` JSON, `testssl.sh` JSON,
//! `sslscan` XML), host metadata CSV enrichment, CycloneDX 1.6 CBOM export,
//! and TLS posture summary XLSX generation.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::super::write_workbook;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ObservedTlsHost {
    pub host: String,
    pub port: Option<u16>,
    pub tls_versions: BTreeSet<String>,
    pub key_exchange_groups: BTreeSet<String>,
    pub ciphers: BTreeSet<String>,
    pub cert_sig_alg: Option<String>,
    pub cert_key_bits: Option<u32>,
    pub cert_not_after: Option<String>,
    pub system_name: Option<String>,
    pub owner: Option<String>,
    pub group: Option<String>,
}

impl ObservedTlsHost {
    pub fn has_legacy_tls_11_or_older(&self) -> bool {
        self.tls_versions
            .iter()
            .any(|v| matches!(v.as_str(), "1.0" | "1.1" | "SSLv3" | "SSLv2"))
    }

    pub fn supports_tls_13(&self) -> bool {
        self.tls_versions.iter().any(|v| v == "1.3")
    }

    pub fn supports_hybrid_pqc_kex(&self) -> bool {
        self.key_exchange_groups.iter().any(|g| {
            let u = g.to_ascii_uppercase();
            u.contains("MLKEM") || u.contains("0X11EC") || u.contains("0X11EB") || u.contains("0X11ED") || u.contains("KYBER")
        })
    }
}

/// Normalize IANA TLS Supported Group names / codepoints (including PQC hybrids).
pub fn normalize_kex_group(raw: &str) -> String {
    let trimmed = raw.trim();
    let upper = trimmed.to_ascii_uppercase();
    if upper == "0X11EC" || upper == "11EC" || upper.contains("X25519MLKEM768") {
        "X25519MLKEM768 (0x11EC)".to_string()
    } else if upper == "0X11EB" || upper == "11EB" || upper.contains("SECP256R1MLKEM768") {
        "SecP256r1MLKEM768 (0x11EB)".to_string()
    } else if upper == "0X11ED" || upper == "11ED" || upper.contains("SECP384R1MLKEM1024") {
        "SecP384r1MLKEM1024 (0x11ED)".to_string()
    } else {
        trimmed.to_string()
    }
}

fn parse_sslyze_json(val: &Value) -> Result<Vec<ObservedTlsHost>, String> {
    let results = val["server_scan_results"]
        .as_array()
        .ok_or("Expected sslyze `server_scan_results` array")?;
    let mut hosts = Vec::with_capacity(results.len());

    let proto_keys = [
        ("ssl_3_0_cipher_suites", "SSLv3"),
        ("tls_1_0_cipher_suites", "1.0"),
        ("tls_1_1_cipher_suites", "1.1"),
        ("tls_1_2_cipher_suites", "1.2"),
        ("tls_1_3_cipher_suites", "1.3"),
    ];

    for entry in results {
        let loc = &entry["server_location"];
        let host = loc["hostname"]
            .as_str()
            .or_else(|| loc["ip_address"].as_str())
            .unwrap_or("unknown-host")
            .to_string();
        let port = loc["port"].as_u64().and_then(|p| u16::try_from(p).ok());
        let mut h = ObservedTlsHost {
            host,
            port,
            ..Default::default()
        };

        let scan = &entry["scan_result"];
        for (key, ver_label) in proto_keys {
            if let Some(accepted) = scan[key]["result"]["accepted_cipher_suites"].as_array()
                && !accepted.is_empty()
            {
                h.tls_versions.insert(ver_label.to_string());
                for cs in accepted {
                    if let Some(name) = cs["cipher_suite"]["name"].as_str() {
                        h.ciphers.insert(name.to_string());
                    }
                    if let Some(grp) = cs["ephemeral_key"]["group_name"]
                        .as_str()
                        .or_else(|| cs["ephemeral_key"]["curve_name"].as_str())
                    {
                        h.key_exchange_groups.insert(normalize_kex_group(grp));
                    }
                }
            }
        }

        if let Some(curves) = scan["elliptic_curves"]["result"]["supported_curves"].as_array() {
            for c in curves {
                if let Some(name) = c["name"].as_str() {
                    h.key_exchange_groups.insert(normalize_kex_group(name));
                }
            }
        }
        if let Some(groups) = scan["key_exchange_groups"]["result"]["supported_groups"].as_array() {
            for g in groups {
                if let Some(name) = g["name"].as_str() {
                    h.key_exchange_groups.insert(normalize_kex_group(name));
                }
            }
        }

        if let Some(cert) = scan["certificate_info"]["result"]["certificate_deployments"]
            .as_array()
            .and_then(|d| d.first())
            .and_then(|d| d["received_certificate_chain"].as_array())
            .and_then(|c| c.first())
        {
            h.cert_sig_alg = cert["signature_algorithm_oid"]["name"]
                .as_str()
                .map(str::to_owned);
            h.cert_key_bits = cert["public_key"]["key_size"]
                .as_u64()
                .and_then(|b| u32::try_from(b).ok());
            h.cert_not_after = cert["not_valid_after"].as_str().map(str::to_owned);
        }

        hosts.push(h);
    }
    Ok(hosts)
}

fn parse_testssl_json(val: &Value) -> Result<Vec<ObservedTlsHost>, String> {
    let entries = if let Some(arr) = val.as_array() {
        arr.as_slice()
    } else if let Some(arr) = val["scanResult"].as_array() {
        arr.as_slice()
    } else {
        return Err("Expected testssl.sh JSON array or `scanResult`".into());
    };

    let mut by_host: BTreeMap<String, ObservedTlsHost> = BTreeMap::new();
    for item in entries {
        let host_key = item["targetHost"]
            .as_str()
            .or_else(|| item["fqdn/ip"].as_str())
            .or_else(|| item["ip"].as_str())
            .unwrap_or("default-target")
            .to_string();
        let entry = by_host.entry(host_key.clone()).or_insert_with(|| ObservedTlsHost {
            host: host_key,
            port: item["port"].as_str().and_then(|p| p.parse().ok()),
            ..Default::default()
        });

        let id = item["id"].as_str().unwrap_or("");
        let finding = item["finding"].as_str().unwrap_or("").trim();
        if finding.is_empty() {
            continue;
        }
        let offered = !finding.to_ascii_lowercase().contains("not offered");
        match id {
            "TLS1" if offered => {
                entry.tls_versions.insert("1.0".into());
            }
            "TLS1_1" if offered => {
                entry.tls_versions.insert("1.1".into());
            }
            "TLS1_2" if offered => {
                entry.tls_versions.insert("1.2".into());
            }
            "TLS1_3" if offered => {
                entry.tls_versions.insert("1.3".into());
            }
            "FS_KEM" | "PFS_curves" | "FS_ECDHE_curves" => {
                for tok in finding.split(|c: char| c.is_whitespace() || c == ',') {
                    let clean = tok.trim();
                    if !clean.is_empty() {
                        entry.key_exchange_groups.insert(normalize_kex_group(clean));
                    }
                }
            }
            "cert_signatureAlgorithm" => {
                entry.cert_sig_alg = Some(finding.to_string());
            }
            "cert_keySize" => {
                let digits: String = finding.chars().filter(|c| c.is_ascii_digit()).collect();
                if let Ok(bits) = digits.parse::<u32>() {
                    entry.cert_key_bits = Some(bits);
                }
            }
            "cert_notAfter" => {
                entry.cert_not_after = Some(finding.to_string());
            }
            _ if id.starts_with("cipher") && offered => {
                entry.ciphers.insert(finding.to_string());
            }
            _ => {}
        }
    }
    Ok(by_host.into_values().collect())
}

fn parse_sslscan_xml(xml: &str) -> Result<Vec<ObservedTlsHost>, String> {
    let mut host = ObservedTlsHost {
        host: "sslscan-target".to_string(),
        ..Default::default()
    };
    let attr = |tag: &str, k: &str| -> Option<String> {
        let needle = format!("{k}=\"");
        let start = tag.find(&needle)? + needle.len();
        let end = tag[start..].find('"')?;
        Some(tag[start..start + end].to_string())
    };
    if let Some(chunk) = xml.split("<ssltest ").nth(1) {
        let tag = chunk.split('>').next().unwrap_or("");
        if let Some(h) = attr(tag, "host") {
            host.host = h;
        }
        host.port = attr(tag, "port").and_then(|p| p.parse().ok());
    }
    for chunk in xml.split("<cipher ").skip(1) {
        let tag = chunk.split('>').next().unwrap_or("");
        if let Some(ver) = attr(tag, "sslversion") {
            let norm = ver.trim_start_matches("TLSv").to_string();
            host.tls_versions.insert(norm);
        }
        if let Some(cipher) = attr(tag, "cipher") {
            host.ciphers.insert(cipher);
        }
        if let Some(curve) = attr(tag, "curve") {
            host.key_exchange_groups.insert(normalize_kex_group(&curve));
        }
    }
    Ok(vec![host])
}

/// Parse `sslyze` JSON, `testssl.sh` JSON, or `sslscan` XML into normalized `ObservedTlsHost` records.
pub fn parse_tls_scan_bytes(bytes: &[u8]) -> Result<Vec<ObservedTlsHost>, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| format!("UTF-8 error: {e}"))?;
    let trimmed = text.trim();
    if trimmed.starts_with('{') {
        let val: Value = serde_json::from_str(trimmed).map_err(|e| format!("JSON error: {e}"))?;
        if val.get("server_scan_results").is_some() {
            return parse_sslyze_json(&val);
        }
        return parse_testssl_json(&val);
    }
    if trimmed.starts_with('[') {
        let val: Value = serde_json::from_str(trimmed).map_err(|e| format!("JSON error: {e}"))?;
        return parse_testssl_json(&val);
    }
    if trimmed.starts_with('<') {
        return parse_sslscan_xml(trimmed);
    }
    Err("Unsupported TLS scan format (expected sslyze JSON, testssl.sh JSON, or sslscan XML)".into())
}

/// Enrich `ObservedTlsHost` records with `system_name`, `owner`, and `group` from a host CSV.
pub fn enrich_hosts_from_csv(hosts: &mut [ObservedTlsHost], csv_bytes: &[u8]) -> Result<(), String> {
    let text = std::str::from_utf8(csv_bytes).map_err(|e| format!("CSV UTF-8 error: {e}"))?;
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let Some(header_line) = lines.next() else {
        return Ok(());
    };
    let headers: Vec<String> = header_line
        .split(',')
        .map(|s| s.trim().trim_matches('"').to_ascii_lowercase())
        .collect();
    let idx_of = |names: &[&str]| headers.iter().position(|h| names.contains(&h.as_str()));

    let host_idx = idx_of(&["host", "hostname", "fqdn"]).ok_or("Host CSV missing `host` column")?;
    let sys_idx = idx_of(&["system_name", "system", "システム名"]);
    let owner_idx = idx_of(&["owner", "所管", "担当"]);
    let group_idx = idx_of(&["group", "org", "organization", "府省", "組織"]);

    let mut lookup: BTreeMap<String, (Option<String>, Option<String>, Option<String>)> = BTreeMap::new();
    for line in lines {
        let cols: Vec<String> = line
            .split(',')
            .map(|s| s.trim().trim_matches('"').to_string())
            .collect();
        let Some(h) = cols.get(host_idx).filter(|s| !s.is_empty()) else {
            continue;
        };
        let get_opt = |i: Option<usize>| i.and_then(|k| cols.get(k)).filter(|s| !s.is_empty()).cloned();
        lookup.insert(
            h.to_ascii_lowercase(),
            (get_opt(sys_idx), get_opt(owner_idx), get_opt(group_idx)),
        );
    }

    for h in hosts {
        if let Some((sys, owner, grp)) = lookup.get(&h.host.to_ascii_lowercase()) {
            if sys.is_some() {
                h.system_name = sys.clone();
            }
            if owner.is_some() {
                h.owner = owner.clone();
            }
            if grp.is_some() {
                h.group = grp.clone();
            }
        }
    }
    Ok(())
}

/// Convert normalized `ObservedTlsHost` records into a CycloneDX 1.6 CBOM JSON document.
pub fn tls_hosts_to_cbom_json(hosts: &[ObservedTlsHost], source_label: &str) -> Result<Vec<u8>, String> {
    let mut components = Vec::new();
    for (idx, h) in hosts.iter().enumerate() {
        let mut props = Vec::new();
        props.push(json!({ "name": "tls:host", "value": h.host }));
        if let Some(sys) = &h.system_name {
            props.push(json!({ "name": "tls:system_name", "value": sys }));
        }
        if let Some(owner) = &h.owner {
            props.push(json!({ "name": "tls:owner", "value": owner }));
        }
        if let Some(grp) = &h.group {
            props.push(json!({ "name": "tls:group", "value": grp }));
        }

        for ver in &h.tls_versions {
            components.push(json!({
                "type": "cryptographic-asset",
                "bom-ref": format!("tls-proto-{idx}-{}", ver.replace('.', "_")),
                "name": format!("{} TLS {ver}", h.host),
                "properties": props,
                "cryptoProperties": {
                    "assetType": "protocol",
                    "protocolProperties": {
                        "type": "tls",
                        "version": ver,
                        "cipherSuites": h.ciphers.iter().map(|c| json!({ "name": c })).collect::<Vec<_>>()
                    }
                }
            }));
        }

        for grp in &h.key_exchange_groups {
            let prim = if grp.to_ascii_uppercase().contains("MLKEM") {
                "kem"
            } else {
                "key-agreement"
            };
            components.push(json!({
                "type": "cryptographic-asset",
                "bom-ref": format!("tls-kex-{idx}-{}", components.len()),
                "name": format!("{} KEX {grp}", h.host),
                "properties": props,
                "cryptoProperties": {
                    "assetType": "algorithm",
                    "algorithmProperties": {
                        "primitive": prim,
                        "parameterSetIdentifier": grp
                    }
                }
            }));
        }

        if h.cert_sig_alg.is_some() || h.cert_not_after.is_some() {
            components.push(json!({
                "type": "cryptographic-asset",
                "bom-ref": format!("tls-cert-{idx}"),
                "name": format!("{} Certificate", h.host),
                "properties": props,
                "cryptoProperties": {
                    "assetType": "certificate",
                    "certificateProperties": {
                        "subjectName": h.host,
                        "notValidAfter": h.cert_not_after.as_deref().unwrap_or(""),
                        "signatureAlgorithmRef": h.cert_sig_alg.as_deref().unwrap_or("")
                    }
                }
            }));
        }
    }

    let doc = json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.6",
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "name": source_label,
                "bom-ref": "tls-observation"
            }
        },
        "components": components
    });
    serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())
}

/// Generate a policy-agnostic TLS Posture Summary XLSX from normalized hosts.
pub fn tls_posture_summary_xlsx(hosts: &[ObservedTlsHost]) -> Result<Vec<u8>, String> {
    let mut host_rows = Vec::with_capacity(hosts.len());
    let mut by_group: BTreeMap<String, [usize; 4]> = BTreeMap::new();

    for h in hosts {
        let grp = h.group.as_deref().unwrap_or("(Unassigned)").to_string();
        let legacy = h.has_legacy_tls_11_or_older();
        let tls13 = h.supports_tls_13();
        let hybrid = h.supports_hybrid_pqc_kex();

        let stats = by_group.entry(grp.clone()).or_insert([0; 4]);
        stats[0] += 1;
        if legacy {
            stats[1] += 1;
        }
        if !tls13 {
            stats[2] += 1;
        }
        if hybrid {
            stats[3] += 1;
        }

        host_rows.push(vec![
            h.host.clone(),
            grp,
            h.system_name.as_deref().unwrap_or("—").to_string(),
            h.owner.as_deref().unwrap_or("—").to_string(),
            h.tls_versions.iter().cloned().collect::<Vec<_>>().join(", "),
            if legacy { "Yes" } else { "No" }.to_string(),
            if tls13 { "Yes" } else { "No" }.to_string(),
            if hybrid { "Yes" } else { "No" }.to_string(),
            h.key_exchange_groups.iter().cloned().collect::<Vec<_>>().join(", "),
            h.cert_sig_alg.as_deref().unwrap_or("—").to_string(),
            h.cert_key_bits.map_or_else(|| "—".into(), |b| b.to_string()),
            h.cert_not_after.as_deref().unwrap_or("—").to_string(),
        ]);
    }

    let summary_rows: Vec<Vec<String>> = by_group
        .into_iter()
        .map(|(grp, [total, legacy, no_13, hybrid])| {
            vec![
                grp,
                total.to_string(),
                legacy.to_string(),
                no_13.to_string(),
                hybrid.to_string(),
            ]
        })
        .collect();

    let host_headers: &[&str] = &[
        "Host",
        "Group",
        "System Name",
        "Owner",
        "TLS Versions",
        "Legacy <= TLS 1.1",
        "TLS 1.3",
        "Hybrid PQC KEX",
        "KEX Groups",
        "Cert Signature",
        "Cert Bits",
        "Cert Expiry",
    ];
    let summary_headers: &[&str] = &[
        "Group",
        "Total Hosts",
        "Legacy <= TLS 1.1",
        "No TLS 1.3",
        "Hybrid PQC KEX",
    ];

    write_workbook([
        ("TLS Hosts", host_headers, host_rows),
        ("Group Summary", summary_headers, summary_rows),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sslyze_enriches_csv_and_classifies_tls_and_hybrid_pqc() {
        let sslyze = json!({
            "server_scan_results": [
                {
                    "server_location": { "hostname": "legacy.example.test", "port": 443 },
                    "scan_result": {
                        "tls_1_0_cipher_suites": {
                            "result": { "accepted_cipher_suites": [{ "cipher_suite": { "name": "TLS_RSA_WITH_AES_128_CBC_SHA" } }] }
                        },
                        "certificate_info": {
                            "result": {
                                "certificate_deployments": [{
                                    "received_certificate_chain": [{
                                        "signature_algorithm_oid": { "name": "sha256WithRSAEncryption" },
                                        "public_key": { "key_size": 2048 },
                                        "not_valid_after": "2027-06-01T00:00:00Z"
                                    }]
                                }]
                            }
                        }
                    }
                },
                {
                    "server_location": { "hostname": "pqc.example.test", "port": 443 },
                    "scan_result": {
                        "tls_1_3_cipher_suites": {
                            "result": {
                                "accepted_cipher_suites": [{
                                    "cipher_suite": { "name": "TLS_AES_256_GCM_SHA384" },
                                    "ephemeral_key": { "group_name": "0x11EC" }
                                }]
                            }
                        }
                    }
                }
            ]
        });
        let csv = b"host,system_name,owner,group\nlegacy.example.test,Legacy App,alice@example.test,Org-A\npqc.example.test,PQC Gateway,bob@example.test,Org-B\n";

        let mut hosts = parse_tls_scan_bytes(sslyze.to_string().as_bytes()).unwrap();
        enrich_hosts_from_csv(&mut hosts, csv).unwrap();

        assert!(hosts[0].has_legacy_tls_11_or_older());
        assert!(!hosts[0].supports_tls_13());
        assert_eq!(hosts[0].owner.as_deref(), Some("alice@example.test"));

        assert!(!hosts[1].has_legacy_tls_11_or_older());
        assert!(hosts[1].supports_tls_13());
        assert!(hosts[1].supports_hybrid_pqc_kex());
        assert!(hosts[1].key_exchange_groups.contains("X25519MLKEM768 (0x11EC)"));

        let cbom_bytes = tls_hosts_to_cbom_json(&hosts, "sslyze-scan.json").unwrap();
        let cbom: Value = serde_json::from_slice(&cbom_bytes).unwrap();
        assert_eq!(cbom["bomFormat"], "CycloneDX");
        assert_eq!(cbom["specVersion"], "1.6");

        let xlsx = tls_posture_summary_xlsx(&hosts).unwrap();
        let opened = crate::open(xlsx).unwrap();
        assert_eq!(
            opened.presentation.workbook.as_ref().unwrap().sheets[1].name,
            "Group Summary"
        );
    }
}
