// SPDX-License-Identifier: AGPL-3.0-only
//! Bridge between observed PKI / cryptographic artifacts and CycloneDX 1.6 CBOM:
//! 1. Generate a CycloneDX 1.6 CBOM draft JSON from real inspected PKI files.
//! 2. Reconcile a declared CBOM against observed files to surface undeclared algorithms.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::super::{
    Row, Table, comparison_input_artifacts, component_tree, inventory, parse, write_workbook,
};
use super::collect;
use crate::pki::{self, Kind, Object};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ObservedAlgorithm {
    /// Canonical matching key: OID if present, otherwise lowercased name.
    key: String,
    name: String,
    oid: String,
    primitive: &'static str,
}

#[derive(Clone, Debug)]
struct ObservedCert {
    file: String,
    subject: String,
    issuer: String,
    not_before: String,
    not_after: String,
    sig_alg: ObservedAlgorithm,
    key_alg: ObservedAlgorithm,
    sha256: String,
}

struct ObservedSet {
    algorithms: BTreeMap<String, (ObservedAlgorithm, BTreeSet<String>)>,
    certs: Vec<ObservedCert>,
}

fn field_val<'a>(obj: &'a Object, name: &str) -> &'a str {
    obj.fields
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
        .unwrap_or_default()
}

/// Extract `(name, oid)` from a PKI formatted label such as
/// `"sha256WithRSAEncryption (1.2.840.113549.1.1.11)"` or `"id-ecPublicKey (1.2.840.10045.2.1) · ..."`.
fn parse_alg_label(raw: &str, default_primitive: &'static str) -> Option<ObservedAlgorithm> {
    let primary = raw.split('·').next()?.trim();
    if primary.is_empty() {
        return None;
    }
    let (name, oid) = if let Some((left, rest)) = primary.rsplit_once('(') {
        let candidate = rest.trim_end_matches(')').trim();
        if candidate.chars().all(|c| c.is_ascii_digit() || c == '.') && candidate.contains('.') {
            (left.trim().to_owned(), candidate.to_owned())
        } else {
            (primary.to_owned(), String::new())
        }
    } else if primary.chars().all(|c| c.is_ascii_digit() || c == '.') && primary.contains('.') {
        (primary.to_owned(), primary.to_owned())
    } else {
        (primary.to_owned(), String::new())
    };

    let lower = name.to_ascii_lowercase();
    let primitive = if lower.contains("sha") || lower.contains("md5") || lower.contains("shake") {
        if lower.contains("with") || lower.contains("ecdsa") || lower.contains("rsa") {
            "signature"
        } else {
            "hash"
        }
    } else if lower.contains("kem") {
        "kem"
    } else if lower.contains("dsa")
        || lower.contains("ed25519")
        || lower.contains("ed448")
        || lower.contains("pss")
    {
        "signature"
    } else {
        default_primitive
    };

    let key = if !oid.is_empty() {
        oid.clone()
    } else {
        normalize_alg_name(&name)
    };
    Some(ObservedAlgorithm {
        key,
        name,
        oid,
        primitive,
    })
}

fn normalize_alg_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn record_alg(set: &mut ObservedSet, alg: ObservedAlgorithm, file: &str) {
    let entry = set
        .algorithms
        .entry(alg.key.clone())
        .or_insert_with(|| (alg, BTreeSet::new()));
    entry.1.insert(file.to_owned());
}

fn walk_object(obj: &Object, file: &str, set: &mut ObservedSet) {
    match obj.kind {
        Kind::Certificate => {
            let sig = parse_alg_label(field_val(obj, "Signature algorithm"), "signature");
            let key = parse_alg_label(field_val(obj, "Public key algorithm"), "pke");
            if let Some(ref s) = sig {
                record_alg(set, s.clone(), file);
            }
            if let Some(ref k) = key {
                record_alg(set, k.clone(), file);
            }
            if let (Some(sig_alg), Some(key_alg)) = (sig, key) {
                set.certs.push(ObservedCert {
                    file: file.to_owned(),
                    subject: field_val(obj, "Subject").to_owned(),
                    issuer: field_val(obj, "Issuer").to_owned(),
                    not_before: field_val(obj, "Not before (UTC)").to_owned(),
                    not_after: field_val(obj, "Not after (UTC)").to_owned(),
                    sig_alg,
                    key_alg,
                    sha256: field_val(obj, "SHA-256").to_owned(),
                });
            }
        }
        Kind::Crl | Kind::OcspResponse | Kind::OcspRequest => {
            if let Some(sig) = parse_alg_label(field_val(obj, "Signature algorithm"), "signature") {
                record_alg(set, sig, file);
            }
        }
        Kind::CertificateRequest | Kind::PublicKey => {
            if let Some(sig) = parse_alg_label(field_val(obj, "Signature algorithm"), "signature") {
                record_alg(set, sig, file);
            }
            if let Some(key) = parse_alg_label(field_val(obj, "Public key algorithm"), "pke") {
                record_alg(set, key, file);
            }
        }
        Kind::Cms | Kind::TimestampToken => {
            if let Some(signers) = obj.tables.iter().find(|t| t.title == "Signer information") {
                for row in &signers.rows {
                    if let Some(digest) = row.get(1).and_then(|s| parse_alg_label(s, "hash")) {
                        record_alg(set, digest, file);
                    }
                    if let Some(sig) = row.get(2).and_then(|s| parse_alg_label(s, "signature")) {
                        record_alg(set, sig, file);
                    }
                }
            }
            if let Some(imprint) =
                parse_alg_label(field_val(obj, "Message imprint algorithm"), "hash")
            {
                record_alg(set, imprint, file);
            }
        }
        _ => {}
    }
    for child in &obj.embedded {
        walk_object(child, file, set);
    }
}

fn collect_observed(inputs: &[(&str, &[u8])]) -> Result<ObservedSet, String> {
    let mut set = ObservedSet {
        algorithms: BTreeMap::new(),
        certs: Vec::new(),
    };
    for &(name, bytes) in inputs {
        let report = pki::inspect(bytes, Some(name), None)
            .map_err(|err| format!("{name}: {err}"))?
            .ok_or_else(|| format!("{name}: not a recognized PKI / cryptographic artifact"))?;
        for obj in &report.objects {
            walk_object(obj, name, &mut set);
        }
    }
    Ok(set)
}

fn alg_bom_ref(alg: &ObservedAlgorithm) -> String {
    if !alg.oid.is_empty() {
        format!("alg-oid-{}", alg.oid.replace('.', "-"))
    } else {
        format!("alg-{}", normalize_alg_name(&alg.name))
    }
}

/// Generate a CycloneDX 1.6 CBOM draft (JSON bytes) from real PKI / cryptographic files.
pub fn cbom_draft_from_files(inputs: &[(&str, &[u8])]) -> Result<Vec<u8>, String> {
    if inputs.is_empty() {
        return Err("Provide at least one PKI or cryptographic file".into());
    }
    let observed = collect_observed(inputs)?;
    let mut components: Vec<Value> = Vec::new();
    let mut dependencies: Vec<Value> = Vec::new();

    for (alg, files) in observed.algorithms.values() {
        let bom_ref = alg_bom_ref(alg);
        let mut crypto_props = json!({
            "assetType": "algorithm",
            "algorithmProperties": {
                "primitive": alg.primitive
            }
        });
        if !alg.oid.is_empty() {
            crypto_props["oid"] = json!(alg.oid);
        }
        let observed_in: Vec<&str> = files.iter().map(String::as_str).collect();
        components.push(json!({
            "type": "cryptographic-asset",
            "bom-ref": bom_ref,
            "name": alg.name,
            "cryptoProperties": crypto_props,
            "properties": [
                { "name": "sorane:observedIn", "value": observed_in.join(", ") }
            ]
        }));
    }

    let mut seen_certs = BTreeSet::new();
    for (idx, cert) in observed.certs.iter().enumerate() {
        if !cert.sha256.is_empty() && !seen_certs.insert(cert.sha256.clone()) {
            continue;
        }
        let cert_ref = if cert.sha256.is_empty() {
            format!("cert-{}", idx + 1)
        } else {
            format!("cert-{}", &cert.sha256[..cert.sha256.len().min(16)])
        };
        let sig_ref = alg_bom_ref(&cert.sig_alg);
        let key_ref = alg_bom_ref(&cert.key_alg);
        components.push(json!({
            "type": "cryptographic-asset",
            "bom-ref": cert_ref,
            "name": if cert.subject.is_empty() { cert.file.clone() } else { cert.subject.clone() },
            "cryptoProperties": {
                "assetType": "certificate",
                "certificateProperties": {
                    "subjectName": cert.subject,
                    "issuerName": cert.issuer,
                    "notValidBefore": cert.not_before,
                    "notValidAfter": cert.not_after,
                    "signatureAlgorithmRef": sig_ref,
                    "subjectPublicKeyRef": key_ref
                }
            },
            "properties": [
                { "name": "sorane:observedIn", "value": cert.file },
                { "name": "sorane:sha256", "value": cert.sha256 }
            ]
        }));
        dependencies.push(json!({
            "ref": cert_ref,
            "dependsOn": [sig_ref, key_ref]
        }));
    }

    let bom = json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.6",
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "bom-ref": "observed-artifacts",
                "name": "Observed cryptographic artifacts draft"
            }
        },
        "components": components,
        "dependencies": dependencies
    });

    serde_json::to_vec_pretty(&bom).map_err(|err| format!("Failed to serialize CBOM draft: {err}"))
}

/// Reconcile a declared CycloneDX CBOM against one or more real observed PKI files,
/// highlighting undeclared algorithms observed in artifacts.
pub fn reconcile_cbom_with_files_xlsx(
    declared_cbom: (&str, &[u8]),
    observed_files: &[(&str, &[u8])],
) -> Result<Vec<u8>, String> {
    if observed_files.is_empty() {
        return Err("Provide at least one observed artifact file".into());
    }
    let doc = parse(declared_cbom).map_err(|err| format!("{}: {err}", declared_cbom.0))?;
    inventory(&doc).map_err(|err| format!("{}: {err}", declared_cbom.0))?;
    let items = component_tree(&doc).map_err(|err| format!("{}: {err}", declared_cbom.0))?;
    let inv = collect(&doc, &items, false).map_err(|err| format!("{}: {err}", declared_cbom.0))?;
    let observed = collect_observed(observed_files)?;

    // Index declared algorithms by OID and by normalized name.
    let mut declared_by_oid: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut declared_by_name: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut all_declared_keys: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();

    for row in &inv.assets {
        let name = &row[0];
        let asset_type = &row[1];
        let bom_ref = &row[2];
        let oid = &row[4];
        if asset_type != "algorithm" && oid.is_empty() {
            continue;
        }
        let ref_label = if bom_ref.is_empty() {
            name.clone()
        } else {
            format!("{name} [{bom_ref}]")
        };
        if !oid.is_empty() {
            declared_by_oid
                .entry(oid.clone())
                .or_default()
                .push((name.clone(), ref_label.clone()));
            all_declared_keys
                .entry(oid.clone())
                .or_insert_with(|| (format!("{name} ({oid})"), Vec::new()))
                .1
                .push(ref_label.clone());
        } else if !name.is_empty() {
            let norm = normalize_alg_name(name);
            declared_by_name
                .entry(norm.clone())
                .or_default()
                .push((name.clone(), ref_label.clone()));
            all_declared_keys
                .entry(norm)
                .or_insert_with(|| (name.clone(), Vec::new()))
                .1
                .push(ref_label);
        }
    }

    let mut matched_declared_keys = BTreeSet::new();
    let mut recon_rows: Vec<Row> = Vec::new();
    let mut gap_count = 0usize;
    let mut matched_count = 0usize;

    for (alg, files) in observed.algorithms.values() {
        let mut matched_refs = Vec::new();
        if !alg.oid.is_empty()
            && let Some(hits) = declared_by_oid.get(&alg.oid)
        {
            matched_declared_keys.insert(alg.oid.clone());
            matched_refs.extend(hits.iter().map(|(_, r)| r.clone()));
        }
        let norm = normalize_alg_name(&alg.name);
        if matched_refs.is_empty()
            && let Some(hits) = declared_by_name.get(&norm)
        {
            matched_declared_keys.insert(norm);
            matched_refs.extend(hits.iter().map(|(_, r)| r.clone()));
        }

        let alg_label = if alg.oid.is_empty() {
            alg.name.clone()
        } else {
            format!("{} ({})", alg.name, alg.oid)
        };
        let files_str = files.iter().cloned().collect::<Vec<_>>().join(", ");

        if matched_refs.is_empty() {
            gap_count += 1;
            recon_rows.push(vec![
                "Observed but undeclared (gap)".into(),
                alg_label,
                files_str,
                String::new(),
            ]);
        } else {
            matched_count += 1;
            recon_rows.push(vec![
                "Declared & observed".into(),
                alg_label,
                files_str,
                matched_refs.join(" · "),
            ]);
        }
    }

    let mut declared_only_count = 0usize;
    for (key, (label, refs)) in &all_declared_keys {
        if !matched_declared_keys.contains(key) {
            declared_only_count += 1;
            recon_rows.push(vec![
                "Declared only (not in sample)".into(),
                label.clone(),
                String::new(),
                refs.join(" · "),
            ]);
        }
    }

    let cert_rows: Vec<Row> = observed
        .certs
        .iter()
        .map(|c| {
            vec![
                c.file.clone(),
                c.subject.clone(),
                c.issuer.clone(),
                c.not_after.clone(),
                c.sig_alg.name.clone(),
                c.key_alg.name.clone(),
                c.sha256.clone(),
            ]
        })
        .collect();

    let summary_rows = vec![
        vec![
            "Observed but undeclared (gap)".into(),
            gap_count.to_string(),
        ],
        vec!["Declared & observed".into(), matched_count.to_string()],
        vec![
            "Declared only (not in sample)".into(),
            declared_only_count.to_string(),
        ],
        vec![
            "Observed certificates".into(),
            observed.certs.len().to_string(),
        ],
    ];

    let mut artifact_inputs: Vec<(&str, (&str, &[u8]))> = vec![("Declared CBOM", declared_cbom)];
    for &file in observed_files {
        artifact_inputs.push(("Observed artifact", file));
    }

    let tables: Vec<Table> = vec![
        ("Reconciliation summary", &["Category", "Count"], summary_rows),
        (
            "Algorithm reconciliation",
            &[
                "Status",
                "Algorithm / OID",
                "Observed in files",
                "Declared in CBOM",
            ],
            recon_rows,
        ),
        (
            "Observed certificates",
            &[
                "Source file",
                "Subject",
                "Issuer",
                "Not after (UTC)",
                "Signature algorithm",
                "Public key algorithm",
                "SHA-256",
            ],
            cert_rows,
        ),
        comparison_input_artifacts(artifact_inputs),
        (
            "Reconciliation notes",
            &["Topic", "Details"],
            vec![
                vec![
                    "Matching rule".into(),
                    "Observed algorithms are matched to declared CBOM algorithm assets by exact OID first, then by normalized algorithm name.".into(),
                ],
                vec![
                    "Gap meaning".into(),
                    "'Observed but undeclared (gap)' indicates an algorithm present in inspected files that was not declared in the CBOM.".into(),
                ],
                vec![
                    "Sample boundary".into(),
                    "'Declared only (not in sample)' means the algorithm did not appear in the inspected files; it may still be used elsewhere at runtime.".into(),
                ],
            ],
        ),
    ];
    write_workbook(tables)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_doc_model::sheet_calc::sheet_of_slide;

    const SAMPLE_CERT: &[u8] = include_bytes!(
        "../../../../../crates/ibis-ooxml/tests/fixtures/signatures/ocsp-issuer.der"
    );

    #[test]
    fn generates_valid_cyclonedx_cbom_draft_from_pki_certificate() {
        let draft = cbom_draft_from_files(&[("ocsp-issuer.der", SAMPLE_CERT)]).unwrap();
        let doc: Value = serde_json::from_slice(&draft).unwrap();
        assert_eq!(doc["bomFormat"], "CycloneDX");
        assert_eq!(doc["specVersion"], "1.6");
        let components = doc["components"].as_array().unwrap();
        assert!(
            components
                .iter()
                .any(|c| c["cryptoProperties"]["assetType"] == "algorithm")
        );
        assert!(
            components
                .iter()
                .any(|c| c["cryptoProperties"]["assetType"] == "certificate")
        );

        // Draft must be directly accepted by the existing CBOM table importer.
        let xlsx = super::super::super::table_xlsx(("draft.cdx.json", &draft)).unwrap();
        let opened = crate::open(xlsx).unwrap();
        assert!(super::super::is_cbom_inventory(&opened.presentation));
    }

    #[test]
    fn reconciles_declared_cbom_against_observed_certificate_and_flags_gaps() {
        // Declared CBOM claims only ML-DSA-65, whereas the real certificate uses RSA/SHA-256.
        let declared = include_bytes!("../../../../../test/fixtures/cbom/payment-after.cdx.json");
        let xlsx = reconcile_cbom_with_files_xlsx(
            ("payment-after.cdx.json", declared),
            &[("ocsp-issuer.der", SAMPLE_CERT)],
        )
        .unwrap();
        let opened = crate::open(xlsx).unwrap();
        let book = &opened.presentation;
        let tab = book
            .workbook
            .as_ref()
            .unwrap()
            .sheets
            .iter()
            .find(|s| s.name == "Algorithm reconciliation")
            .unwrap();
        let sheet = sheet_of_slide(book.slide(tab.slide.unwrap()).unwrap()).unwrap();

        let statuses: Vec<String> = (1..10)
            .filter_map(|r| sheet.cell(r, 0).map(|c| c.text.clone()))
            .collect();
        assert!(
            statuses
                .iter()
                .any(|s| s == "Observed but undeclared (gap)")
        );
        assert!(
            statuses
                .iter()
                .any(|s| s == "Declared only (not in sample)")
        );
    }
}
