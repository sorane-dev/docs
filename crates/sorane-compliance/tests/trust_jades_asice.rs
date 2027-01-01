// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! End-to-end verification of `sorane-trust` JAdES signing and ETSI ASiC-E
//! container packaging/verification for CR26.v33 compliance bundles.

use std::collections::{BTreeMap, BTreeSet};

use rsa::Pkcs1v15Sign;
use rsa::pkcs8::DecodePrivateKey;
use sha2::{Digest, Sha256};
use sorane_compliance::{
    ArtifactDigest, AsicBundleEntry, COMPLIANCE_RECEIPT_SCHEMA, ComplianceReceiptRecord,
    Cr26ImportRequest, EvidenceBundleMode, SkeletonOptions, SubmissionStage, VerifiedSchemaRef,
    build_compliance_asice_container, build_evidence_bundle_manifest, build_submission_binding,
    generate_decision_record_skeleton, import_cr26_profile, render_sdr_markdown, sha256_hex,
    sign_manifest_jades, sign_receipt_jades, sorane_trust, sorane_xml, to_fedramp_sdr_json,
    verify_compliance_asice_container, verify_manifest_jades, verify_receipt_against_submission,
    verify_receipt_jades,
};
use sorane_trust::cms_sign::{CmsSigner, DigestAlgorithm, SignatureAlgorithm};
use sorane_trust::jades::{JadesAlgorithm, JadesSignOptions};
use sorane_xml::AsicContainerKind;

const TEST_KEY_DER: &[u8] =
    include_bytes!("../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-key.der");
const TEST_CERT_DER: &[u8] =
    include_bytes!("../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-cert.der");

const MANIFEST_JSON: &[u8] = include_bytes!("fixtures/cr26_v33/manifest.json");
const PROFILE_20X_A: &[u8] =
    include_bytes!("fixtures/cr26_v33/fedramp-providers-20x-class-a-rules.json");
const RULES_SCHEMA: &[u8] =
    include_bytes!("fixtures/cr26_v33/fedramp-consolidated-rules.schema.json");
const SDR_SCHEMA: &[u8] =
    include_bytes!("fixtures/cr26_v33/fedramp-security-decision-record-schema-2026-06-24.json");

// 2026-12-31T12:00:00Z (inside synthetic cert validity 2026-12-04..2036-12-01)
const SIGN_TIME_UNIX: u64 = 1_798_718_400;

struct TestRsaSigner {
    key: rsa::RsaPrivateKey,
    cert_der: Vec<u8>,
}

impl TestRsaSigner {
    fn new() -> Self {
        let key = rsa::RsaPrivateKey::from_pkcs8_der(TEST_KEY_DER).expect("valid synthetic key");
        Self {
            key,
            cert_der: TEST_CERT_DER.to_vec(),
        }
    }

    fn sign_rs256(&self, data: &[u8]) -> Result<Vec<u8>, sorane_trust::TrustError> {
        let digest = Sha256::digest(data);
        self.key
            .sign(Pkcs1v15Sign::new::<Sha256>(), &digest)
            .map_err(|e| sorane_trust::TrustError::CertificateValidation(e.to_string()))
    }
}

impl CmsSigner for TestRsaSigner {
    fn certificate_der(&self) -> &[u8] {
        &self.cert_der
    }

    fn digest_algorithm(&self) -> DigestAlgorithm {
        DigestAlgorithm::Sha256
    }

    fn signature_algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::RsaPkcs1v15Sha256
    }

    fn sign_signed_attrs(&self, signed_attrs_der: &[u8]) -> Result<Vec<u8>, sorane_trust::TrustError> {
        self.sign_rs256(signed_attrs_der)
    }
}

fn build_synthetic_bundle() -> (
    sorane_compliance::EvidenceBundleManifest,
    sorane_compliance::ComplianceSubmissionBinding,
    sorane_compliance::ComplianceReceiptRecord,
    Vec<u8>,
    Vec<u8>,
    String,
) {
    let snapshot = import_cr26_profile(&Cr26ImportRequest {
        manifest_bytes: MANIFEST_JSON,
        manifest_url: "https://www.fedramp.gov/2026/sources/latest/manifest.json",
        profile_key: "20x-a",
        profile_bytes: PROFILE_20X_A,
        use_minified: false,
        schema_bytes: RULES_SCHEMA,
        expected_schema_sha256: None,
        fetched_at: "2026-12-31T12:00:00Z",
    })
    .expect("import CR26.v33 20x-a");

    let record = generate_decision_record_skeleton(
        &snapshot,
        &SkeletonOptions {
            version: "1.0.0".to_string(),
            last_updated: "2026-12-31T12:00:00Z".to_string(),
            update_source: "synthetic-trust-test".to_string(),
            overview_uri: "https://trust.example.com/scw/cpo.json".to_string(),
            selected_optional_rule_ids: Some(BTreeSet::new()),
        },
    );
    let sdr_json = to_fedramp_sdr_json(&record);
    let rec_bytes = serde_json::to_vec(&record).unwrap();
    let sdr_bytes = serde_json::to_vec(&sdr_json).unwrap();
    let rendered = render_sdr_markdown(&record, &sdr_json, "2026-12-31T12:00:00Z", "0.8.0");

    let manifest = build_evidence_bundle_manifest(
        "bundle-trust-001",
        "2026-12-31T12:00:00Z",
        "sorane-compliance",
        "0.8.0",
        EvidenceBundleMode::UriReferenceOnly,
        &record,
        vec![
            ArtifactDigest {
                role: "decision_record".to_string(),
                path_or_uri: "decision-record.json".to_string(),
                media_type: "application/json".to_string(),
                sha256: sha256_hex(&rec_bytes),
                bytes: rec_bytes.len(),
                schema_url: None,
                schema_sha256: None,
                bundled: true,
            },
            ArtifactDigest {
                role: "fedramp_sdr".to_string(),
                path_or_uri: "sdr.json".to_string(),
                media_type: "application/json".to_string(),
                sha256: sha256_hex(&sdr_bytes),
                bytes: sdr_bytes.len(),
                schema_url: Some(sorane_compliance::FEDRAMP_SDR_SCHEMA_ID.to_string()),
                schema_sha256: Some(sha256_hex(SDR_SCHEMA)),
                bundled: true,
            },
            ArtifactDigest {
                role: "sdr_markdown".to_string(),
                path_or_uri: "sdr.md".to_string(),
                media_type: "text/markdown".to_string(),
                sha256: rendered.markdown_sha256.clone(),
                bytes: rendered.markdown.len(),
                schema_url: None,
                schema_sha256: None,
                bundled: true,
            },
        ],
        None,
        &BTreeMap::new(),
    );
    let submission = build_submission_binding(
        "sub-trust-001",
        "2026-12-31T12:00:00Z",
        &manifest,
        SubmissionStage::Verified,
    );
    let receipt = ComplianceReceiptRecord {
        schema: COMPLIANCE_RECEIPT_SCHEMA.to_string(),
        receipt_id: "rcpt-trust-001".to_string(),
        submission_id: submission.submission_id.clone(),
        evidence_bundle_manifest_sha256: submission.evidence_bundle_manifest_sha256.clone(),
        ruleset_baseline: "CR26".to_string(),
        ruleset_release: "CR26.v33".to_string(),
        ruleset_version: "33".to_string(),
        ruleset_profile: "20x-a".to_string(),
        ruleset_profile_sha256: snapshot.binding.profile_sha256.clone(),
        verified_schemas: vec![VerifiedSchemaRef {
            role: "sdr".to_string(),
            url: sorane_compliance::FEDRAMP_SDR_SCHEMA_ID.to_string(),
            sha256: sha256_hex(SDR_SCHEMA),
        }],
        validation_passed: true,
        validation_report_sha256: None,
        attested_stage: SubmissionStage::Verified,
        issued_at: "2026-12-31T12:01:00Z".to_string(),
        issuer_did: "did:jwk:synthetic-verifier".to_string(),
    };
    (manifest, submission, receipt, rec_bytes, sdr_bytes, rendered.markdown)
}

#[test]
fn jades_manifest_and_receipt_roundtrip_and_reject_tampering() {
    let signer = TestRsaSigner::new();
    let (manifest, submission, receipt, _, _, _) = build_synthetic_bundle();

    let mut jades_opts = JadesSignOptions::new(JadesAlgorithm::Rs256);
    jades_opts.cty = Some("application/json".to_string());
    jades_opts.signing_time_unix = Some(SIGN_TIME_UNIX);

    let manifest_jades = sign_manifest_jades(&manifest, TEST_CERT_DER, &[], &jades_opts, |data| {
        signer.sign_rs256(data)
    })
    .expect("sign manifest JAdES");
    let verified_m = verify_manifest_jades(&manifest_jades, &[TEST_CERT_DER])
        .expect("verify manifest JAdES");
    assert_eq!(verified_m.manifest_sha256, manifest.canonical_sha256());
    assert_eq!(verified_m.signer_cert_sha256, sha256_hex(TEST_CERT_DER));

    // Wrong authorized certificate must fail.
    let mut wrong_cert = TEST_CERT_DER.to_vec();
    let last = wrong_cert.len() - 1;
    wrong_cert[last] ^= 0xff;
    assert!(verify_manifest_jades(&manifest_jades, &[wrong_cert.as_slice()]).is_err());

    // Tampered payload segment must fail.
    let mut parts: Vec<&str> = manifest_jades.split('.').collect();
    let mut payload_bytes = sorane_trust::decode_base64url(parts[1]).unwrap();
    payload_bytes[2] ^= 0x01;
    let tampered_payload = sorane_trust::encode_base64url(&payload_bytes);
    parts[1] = &tampered_payload;
    let tampered_jades = parts.join(".");
    assert!(verify_manifest_jades(&tampered_jades, &[TEST_CERT_DER]).is_err());

    // Receipt JAdES round-trip + binding check.
    let receipt_jades = sign_receipt_jades(&receipt, TEST_CERT_DER, &[], &jades_opts, |data| {
        signer.sign_rs256(data)
    })
    .expect("sign receipt JAdES");
    let verified_r =
        verify_receipt_jades(&receipt_jades, &[TEST_CERT_DER]).expect("verify receipt JAdES");
    let check = verify_receipt_against_submission(&submission, &verified_r.receipt);
    assert!(check.binding_valid);
    assert_eq!(check.attested_stage, SubmissionStage::Verified);
}

#[test]
fn asice_container_builds_verifies_and_detects_tampering() {
    let signer = TestRsaSigner::new();
    let (manifest, _, receipt, rec_bytes, sdr_bytes, sdr_md) = build_synthetic_bundle();

    let mut jades_opts = JadesSignOptions::new(JadesAlgorithm::Rs256);
    jades_opts.cty = Some("application/json".to_string());
    jades_opts.signing_time_unix = Some(SIGN_TIME_UNIX);
    let manifest_jades = sign_manifest_jades(&manifest, TEST_CERT_DER, &[], &jades_opts, |data| {
        signer.sign_rs256(data)
    })
    .unwrap();
    let receipt_jades = sign_receipt_jades(&receipt, TEST_CERT_DER, &[], &jades_opts, |data| {
        signer.sign_rs256(data)
    })
    .unwrap();
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).unwrap();

    let entries = vec![
        AsicBundleEntry {
            path: "decision-record.json".to_string(),
            media_type: "application/json".to_string(),
            bytes: rec_bytes,
        },
        AsicBundleEntry {
            path: "sdr.json".to_string(),
            media_type: "application/json".to_string(),
            bytes: sdr_bytes,
        },
        AsicBundleEntry {
            path: "sdr.md".to_string(),
            media_type: "text/markdown".to_string(),
            bytes: sdr_md.into_bytes(),
        },
        AsicBundleEntry {
            path: "evidence-bundle-manifest.json".to_string(),
            media_type: "application/json".to_string(),
            bytes: manifest_bytes,
        },
        AsicBundleEntry {
            path: "evidence-bundle-manifest.jades".to_string(),
            media_type: "application/jose".to_string(),
            bytes: manifest_jades.into_bytes(),
        },
        AsicBundleEntry {
            path: "receipt.jades".to_string(),
            media_type: "application/jose".to_string(),
            bytes: receipt_jades.into_bytes(),
        },
    ];

    let built = build_compliance_asice_container(&entries, &signer, Some(SIGN_TIME_UNIX), None)
        .expect("build ASiC-E container");
    assert_eq!(built.covered_paths.len(), entries.len());

    let report = verify_compliance_asice_container(
        &built.asice_bytes,
        &[],
        SIGN_TIME_UNIX,
    )
    .expect("verify ASiC-E container");
    assert!(
        report.valid_integrity,
        "ASiC-E integrity failed: {:?}",
        report.asic_report
    );
    assert_eq!(report.container_kind, AsicContainerKind::AsicE);
    assert_eq!(report.signature_count, 1);
    for entry in &entries {
        assert!(
            report.covered_entries.contains(&entry.path),
            "missing covered entry: {}",
            entry.path
        );
    }
    assert!(
        report
            .etsi_validation_report_xml
            .contains("ValidationReport"),
        "expected ETSI ValidationReport XML, got: {}",
        report.etsi_validation_report_xml
    );

    // Tamper 1 byte of sdr.json inside the ASiC-E container and confirm verification fails.
    let archive = ibis_ooxml::zip::Archive::new(built.asice_bytes.into()).unwrap();
    let mut writer = ibis_ooxml::zip::Writer::new();
    for entry in archive.entries() {
        let mut data = archive.read(entry).unwrap();
        if entry.name == "sdr.json" {
            data.push(b' ');
        }
        let method = if entry.name == "mimetype" { 0 } else { 8 };
        if method == 0 {
            writer
                .add_raw(
                    &entry.name,
                    ibis_ooxml::zip::EntryMeta::default(),
                    0,
                    ibis_ooxml::zip::crc32(&data),
                    data.len(),
                    &data,
                )
                .unwrap();
        } else {
            writer
                .add(&entry.name, ibis_ooxml::zip::EntryMeta::default(), &data)
                .unwrap();
        }
    }
    let tampered_zip = writer.finish().unwrap();
    let bad = verify_compliance_asice_container(&tampered_zip, &[], SIGN_TIME_UNIX)
        .expect("tampered ASiC-E should parse and report failure");
    assert!(!bad.valid_integrity);
}
