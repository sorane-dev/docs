// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::{component_tree, parse, validate_cyclonedx, write_workbook};
use ibis_doc_model::{
    CellValue,
    query::{DiskDataset, QColumn, QTable, QType, SqliteQuerySession, SqliteScalar},
};
use sha2::{Digest, Sha256};

const HEADERS: &[&str] = &[
    "Input file",
    "SHA-256",
    "Subject",
    "Subject version",
    "Component",
    "Component version",
    "Package URL",
    "BOM reference",
];

fn package_key(purl: &str) -> &str {
    let path = purl.split(['?', '#']).next().unwrap_or(purl);
    let last_segment = path.rsplit('/').next().unwrap_or(path);
    match last_segment.split_once('@') {
        Some((_, version)) => &path[..path.len() - version.len() - 1],
        None => path,
    }
}

/// Search local CycloneDX snapshots by exact PURL or its versionless package coordinate.
/// Retains each matching occurrence with its source filename and digest.
pub fn search_xlsx(inputs: &[(&str, &[u8])], purl: &str) -> Result<Vec<u8>, String> {
    const MAX_INPUT_BYTES: usize = 32 * 1024 * 1024;
    const MAX_COMPONENTS: usize = 100_000;
    if !purl.starts_with("pkg:") || purl.len() <= 4 || purl.chars().any(char::is_whitespace) {
        return Err("Supply a Package URL starting with pkg:".into());
    }
    if inputs.is_empty() {
        return Err("Supply at least one CycloneDX SBOM".into());
    }
    if inputs
        .iter()
        .map(|(_, bytes)| bytes.len())
        .fold(0usize, usize::saturating_add)
        > MAX_INPUT_BYTES
    {
        return Err("The combined SBOM inputs exceed 32 MiB".into());
    }

    let columns = [
        "file",
        "sha256",
        "subject",
        "subject_version",
        "component",
        "component_version",
        "purl",
        "bom_reference",
        "package_key",
    ];
    let mut data = QTable {
        columns: columns
            .into_iter()
            .map(|name| QColumn {
                name: name.into(),
                ty: QType::Text,
            })
            .collect(),
        rows: Vec::new(),
    };
    let mut remaining_text = 64 * 1024 * 1024usize;
    for &(name, bytes) in inputs {
        let doc = parse((name, bytes))?;
        validate_cyclonedx(&doc).map_err(|error| format!("{name}: {error}"))?;
        let components = component_tree(&doc).map_err(|error| format!("{name}: {error}"))?;
        if components.len() > MAX_COMPONENTS - data.rows.len() {
            return Err("The SBOM inputs exceed 100,000 component occurrences".into());
        }
        let sha256 = format!("{:x}", Sha256::digest(bytes));
        let subject = &doc["metadata"]["component"];
        for (component, _) in components {
            let purl = component["purl"].as_str().unwrap_or_default();
            let fields = [
                name,
                &sha256,
                subject["name"].as_str().unwrap_or_default(),
                subject["version"].as_str().unwrap_or_default(),
                component["name"].as_str().unwrap_or_default(),
                component["version"].as_str().unwrap_or_default(),
                purl,
                component["bom-ref"].as_str().unwrap_or_default(),
                package_key(purl),
            ];
            let bytes = fields.iter().map(|field| field.len()).sum();
            remaining_text = remaining_text
                .checked_sub(bytes)
                .ok_or("The projected SBOM data exceeds 64 MiB of text")?;
            data.rows.push(
                fields
                    .into_iter()
                    .map(|field| CellValue::Text(field.into()))
                    .collect(),
            );
        }
    }

    let session =
        SqliteQuerySession::from_disk_datasets(&[("components".into(), DiskDataset::Table(data))])?;
    let result = session.query(
        "SELECT file, sha256, subject, subject_version, component, component_version, purl, bom_reference
         FROM components WHERE purl = ?1 OR package_key = ?1
         ORDER BY file, sha256, purl, bom_reference, component, component_version",
        &[Some(SqliteScalar::Text(purl))],
        10_000,
        16 * 1024 * 1024,
    )?;
    if result.truncated {
        return Err(
            "Search results exceed the export limit. Try a version-specific Package URL.".into(),
        );
    }
    let rows = result
        .rows
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|value| {
                    value
                        .as_str()
                        .map(str::to_owned)
                        .ok_or("Expected text in SBOM search result")
                })
                .collect::<Result<_, _>>()
        })
        .collect::<Result<_, _>>()?;
    write_workbook([("Matches", HEADERS, rows)])
}

const CRYPTO_HEADERS: &[&str] = &[
    "Input file",
    "SHA-256",
    "Subject",
    "Subject version",
    "Name",
    "Asset type",
    "BOM reference",
    "OID",
    "Primitive",
    "Parameter set",
    "Curve",
    "Classical security level",
    "NIST quantum level",
    "Protocol",
    "Protocol version",
    "Expiry",
];

fn scalar_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Number(num) => num.to_string(),
        _ => String::new(),
    }
}

/// Search local CycloneDX CBOM snapshots across builds/systems by OID, algorithm/protocol name
/// substring (case-insensitive), primitive, or preset (`*`, `quantum-vulnerable`, `pqc`).
pub fn search_crypto_xlsx(inputs: &[(&str, &[u8])], query: &str) -> Result<Vec<u8>, String> {
    const MAX_INPUT_BYTES: usize = 32 * 1024 * 1024;
    const MAX_COMPONENTS: usize = 100_000;
    if inputs.is_empty() {
        return Err("Supply at least one CycloneDX CBOM".into());
    }
    if inputs
        .iter()
        .map(|(_, bytes)| bytes.len())
        .fold(0usize, usize::saturating_add)
        > MAX_INPUT_BYTES
    {
        return Err("The combined CBOM inputs exceed 32 MiB".into());
    }

    let columns = [
        "file",
        "sha256",
        "subject",
        "subject_version",
        "name",
        "asset_type",
        "bom_reference",
        "oid",
        "primitive",
        "parameter_set",
        "curve",
        "classical_bits",
        "nist_quantum_level",
        "protocol",
        "protocol_version",
        "expiry",
        "name_lower",
        "primitive_lower",
    ];
    let mut data = QTable {
        columns: columns
            .into_iter()
            .map(|name| QColumn {
                name: name.into(),
                ty: QType::Text,
            })
            .collect(),
        rows: Vec::new(),
    };
    let mut remaining_text = 64 * 1024 * 1024usize;
    let mut snapshots: Vec<(String, String, String)> = Vec::new();

    for &(file_name, bytes) in inputs {
        let doc = parse((file_name, bytes))?;
        validate_cyclonedx(&doc).map_err(|error| format!("{file_name}: {error}"))?;
        let components = component_tree(&doc).map_err(|error| format!("{file_name}: {error}"))?;
        if components.len() > MAX_COMPONENTS - data.rows.len() {
            return Err("The CBOM inputs exceed 100,000 component occurrences".into());
        }
        let sha256 = format!("{:x}", Sha256::digest(bytes));
        let subject = &doc["metadata"]["component"];
        let subj_name = subject["name"].as_str().unwrap_or_default().to_owned();
        let subj_ver = subject["version"].as_str().unwrap_or_default().to_owned();
        snapshots.push((file_name.to_owned(), subj_name.clone(), subj_ver.clone()));

        for (component, _) in components {
            if component["type"] != "cryptographic-asset" {
                continue;
            }
            let crypto = &component["cryptoProperties"];
            let alg = &crypto["algorithmProperties"];
            let proto = &crypto["protocolProperties"];
            let cert = &crypto["certificateProperties"];
            let mat = &crypto["relatedCryptoMaterialProperties"];
            let name = scalar_text(&component["name"]);
            let primitive = scalar_text(&alg["primitive"]);
            let expiry = {
                let c = scalar_text(&cert["notValidAfter"]);
                if !c.is_empty() {
                    c
                } else {
                    scalar_text(&mat["expirationDate"])
                }
            };
            let fields = [
                file_name.to_owned(),
                sha256.clone(),
                subj_name.clone(),
                subj_ver.clone(),
                name.clone(),
                scalar_text(&crypto["assetType"]),
                scalar_text(&component["bom-ref"]),
                scalar_text(&crypto["oid"]),
                primitive.clone(),
                scalar_text(&alg["parameterSetIdentifier"]),
                scalar_text(&alg["curve"]),
                scalar_text(&alg["classicalSecurityLevel"]),
                scalar_text(&alg["nistQuantumSecurityLevel"]),
                scalar_text(&proto["type"]),
                scalar_text(&proto["version"]),
                expiry,
                name.to_ascii_lowercase(),
                primitive.to_ascii_lowercase(),
            ];
            let byte_len: usize = fields.iter().map(String::len).sum();
            remaining_text = remaining_text
                .checked_sub(byte_len)
                .ok_or("The projected CBOM data exceeds 64 MiB of text")?;
            data.rows
                .push(fields.into_iter().map(CellValue::Text).collect());
        }
    }

    let session = SqliteQuerySession::from_disk_datasets(&[(
        "crypto_assets".into(),
        DiskDataset::Table(data),
    )])?;

    let q = query.trim();
    let q_lower = q.to_ascii_lowercase();
    let (sql, params): (&str, Vec<Option<SqliteScalar<'_>>>) = match q_lower.as_str() {
        "" | "*" => (
            "SELECT file, sha256, subject, subject_version, name, asset_type, bom_reference,
                    oid, primitive, parameter_set, curve, classical_bits, nist_quantum_level,
                    protocol, protocol_version, expiry
             FROM crypto_assets
             ORDER BY file, subject, name, bom_reference",
            Vec::new(),
        ),
        "quantum-vulnerable" | "classical" => (
            "SELECT file, sha256, subject, subject_version, name, asset_type, bom_reference,
                    oid, primitive, parameter_set, curve, classical_bits, nist_quantum_level,
                    protocol, protocol_version, expiry
             FROM crypto_assets
             WHERE nist_quantum_level = '0'
                OR name_lower LIKE '%rsa%'
                OR name_lower LIKE '%ecdsa%'
                OR name_lower LIKE '%ecdh%'
                OR name_lower LIKE '%ed25519%'
                OR name_lower LIKE '%x25519%'
                OR name_lower LIKE '%sha-1%'
                OR name_lower LIKE '%sha1%'
                OR name_lower LIKE '%md5%'
             ORDER BY file, subject, name, bom_reference",
            Vec::new(),
        ),
        "pqc" => (
            "SELECT file, sha256, subject, subject_version, name, asset_type, bom_reference,
                    oid, primitive, parameter_set, curve, classical_bits, nist_quantum_level,
                    protocol, protocol_version, expiry
             FROM crypto_assets
             WHERE (nist_quantum_level <> '' AND nist_quantum_level <> '0')
                OR name_lower LIKE '%ml-dsa%'
                OR name_lower LIKE '%ml-kem%'
                OR name_lower LIKE '%slh-dsa%'
                OR name_lower LIKE '%lms%'
                OR name_lower LIKE '%xmss%'
             ORDER BY file, subject, name, bom_reference",
            Vec::new(),
        ),
        _ => {
            let pattern = format!("%{q_lower}%");
            return run_crypto_param_query(&session, &snapshots, q, &q_lower, &pattern);
        }
    };

    let result = session.query(sql, &params, 10_000, 16 * 1024 * 1024)?;
    finalize_crypto_search(result.truncated, result.rows, &snapshots)
}

fn run_crypto_param_query(
    session: &SqliteQuerySession,
    snapshots: &[(String, String, String)],
    exact: &str,
    lower: &str,
    like_pattern: &str,
) -> Result<Vec<u8>, String> {
    let result = session.query(
        "SELECT file, sha256, subject, subject_version, name, asset_type, bom_reference,
                oid, primitive, parameter_set, curve, classical_bits, nist_quantum_level,
                protocol, protocol_version, expiry
         FROM crypto_assets
         WHERE oid = ?1 OR primitive_lower = ?2 OR name_lower LIKE ?3
         ORDER BY file, subject, name, bom_reference",
        &[
            Some(SqliteScalar::Text(exact)),
            Some(SqliteScalar::Text(lower)),
            Some(SqliteScalar::Text(like_pattern)),
        ],
        10_000,
        16 * 1024 * 1024,
    )?;
    finalize_crypto_search(result.truncated, result.rows, snapshots)
}

fn finalize_crypto_search(
    truncated: bool,
    raw_rows: Vec<Vec<serde_json::Value>>,
    snapshots: &[(String, String, String)],
) -> Result<Vec<u8>, String> {
    if truncated {
        return Err("Search results exceed the export limit. Try a narrower query.".into());
    }
    let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let rows: Vec<Vec<String>> = raw_rows
        .into_iter()
        .map(|row| {
            let values: Vec<String> = row
                .into_iter()
                .map(|value| {
                    value
                        .as_str()
                        .map(str::to_owned)
                        .ok_or("Expected text in CBOM search result")
                })
                .collect::<Result<_, _>>()?;
            if let Some(file) = values.first() {
                *counts.entry(file.clone()).or_default() += 1;
            }
            Ok(values)
        })
        .collect::<Result<_, String>>()?;

    let summary_rows: Vec<Vec<String>> = snapshots
        .iter()
        .map(|(file, subject, version)| {
            vec![
                file.clone(),
                subject.clone(),
                version.clone(),
                counts.get(file).copied().unwrap_or(0).to_string(),
            ]
        })
        .collect();

    write_workbook([
        ("Crypto matches", CRYPTO_HEADERS, rows),
        (
            "Snapshot summary",
            &[
                "Input file",
                "Subject",
                "Subject version",
                "Matching assets",
            ],
            summary_rows,
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_doc_model::sheet_calc::sheet_of_slide;
    use serde_json::json;

    fn snapshot(release: &str, dependency: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "metadata": {"component": {"name": "Checkout", "version": release}},
            "components": [
                {"name": "widget", "version": dependency, "bom-ref": "dep",
                 "purl": format!("pkg:npm/widget@{dependency}")},
                {"name": "widget", "version": dependency, "bom-ref": "unknown"},
                {"name": "unrelated", "purl": format!("pkg:npm/widget-extra@{dependency}")}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn finds_each_snapshot_and_excludes_components_without_purl() {
        let a = snapshot("build-1", "1.0.0");
        let b = snapshot("build-2", "1.0.0");
        let c = snapshot("build-3", "2.0.0");
        let inputs = [
            ("a.json", a.as_slice()),
            ("b.json", b.as_slice()),
            ("c.json", c.as_slice()),
        ];
        for (purl, expected_count) in [
            ("pkg:npm/widget", 3),
            ("pkg:npm/widget@1.0.0", 2),
            ("pkg:npm/widget@0.0.0", 0),
        ] {
            let bytes = search_xlsx(&inputs, purl).unwrap();
            let book = crate::open(bytes).unwrap().presentation;
            assert_eq!(book.workbook.as_ref().unwrap().sheets[0].name, "Matches");
            let sheet = sheet_of_slide(&book.slides[0]).unwrap();
            for (index, (file, source)) in inputs[..expected_count].iter().enumerate() {
                let row = index as u32 + 1;
                let text = |column| sheet.cell(row, column).unwrap().text.as_str();
                assert_eq!(text(0), *file);
                assert_eq!(text(1), format!("{:x}", Sha256::digest(source)));
                assert_eq!(text(3), format!("build-{}", index + 1));
                assert_eq!(text(5), if index == 2 { "2.0.0" } else { "1.0.0" });
                assert_eq!(text(7), "dep");
            }
            assert!(sheet.cell(expected_count as u32 + 1, 0).is_none());
        }
        assert!(search_xlsx(&[("other.json", b"{}")], "pkg:npm/widget").is_err());
    }

    #[test]
    fn searches_crypto_assets_across_cbom_snapshots() {
        let before = include_bytes!("../../../../test/fixtures/cbom/payment-before.cdx.json");
        let after = include_bytes!("../../../../test/fixtures/cbom/payment-after.cdx.json");
        let inputs = [
            ("payment-before.cdx.json", before.as_slice()),
            ("payment-after.cdx.json", after.as_slice()),
        ];

        // Preset: quantum-vulnerable finds RSA-2048 in before only.
        let qv_bytes = search_crypto_xlsx(&inputs, "quantum-vulnerable").unwrap();
        let qv_book = crate::open(qv_bytes).unwrap().presentation;
        let matches = sheet_of_slide(&qv_book.slides[0]).unwrap();
        assert_eq!(matches.cell(1, 0).unwrap().text, "payment-before.cdx.json");
        assert_eq!(matches.cell(1, 4).unwrap().text, "RSA-2048");
        assert!(matches.cell(2, 0).is_none());

        // Preset: pqc finds ML-DSA-65 in after only.
        let pqc_bytes = search_crypto_xlsx(&inputs, "pqc").unwrap();
        let pqc_book = crate::open(pqc_bytes).unwrap().presentation;
        let pqc_matches = sheet_of_slide(&pqc_book.slides[0]).unwrap();
        assert_eq!(
            pqc_matches.cell(1, 0).unwrap().text,
            "payment-after.cdx.json"
        );
        assert_eq!(pqc_matches.cell(1, 4).unwrap().text, "ML-DSA-65");

        // Snapshot summary reports 0 for before and 1 for after.
        let summary = sheet_of_slide(&pqc_book.slides[1]).unwrap();
        assert_eq!(summary.cell(1, 3).unwrap().text, "0");
        assert_eq!(summary.cell(2, 3).unwrap().text, "1");
    }
}
