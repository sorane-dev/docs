// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Cross-regime end-to-end test proving the untouched `sorane-compliance` core
//! (`core`, `bundle`, `submission`, `schema`, `trust`) powers Japanese ISMAP /
//! ISMAP-LIU identically to FedRAMP CR26.

use std::collections::BTreeMap;

use rsa::Pkcs1v15Sign;
use rsa::pkcs8::DecodePrivateKey;
use sha2::{Digest, Sha256};
use sorane_compliance::{
    ArtifactDigest, AsicBundleEntry, COMPLIANCE_RECEIPT_SCHEMA, ComplianceError,
    ComplianceReceiptRecord, DisclosureScope, EvidenceBundleMode, EvidenceReference, ImpactKind,
    ImplementationStatus, IsmapImportRequest, IsmapStatementMetadata, JP_ISMAP_REGIME,
    JP_ISMAP_STATEMENT_SCHEMA_ID, RuleDecisionUpdate, RuleEntry, RuleForce, SkeletonOptions,
    SubmissionStage, ValidationLayer, VerifiedSchemaRef, assess_decision_record_impact,
    build_compliance_asice_container, build_evidence_bundle_manifest, build_submission_binding,
    diff_rule_sets, generate_decision_record_skeleton, import_ismap_profile,
    render_ismap_statement_markdown, sha256_hex, sign_manifest_jades, sorane_trust, sorane_xml,
    to_ismap_statement_json, update_rule_decision, validate_ismap_statement,
    verify_compliance_asice_container, verify_evidence_bundle_manifest, verify_manifest_jades,
    verify_receipt_against_submission,
};
use sorane_trust::cms_sign::{CmsSigner, DigestAlgorithm, SignatureAlgorithm};
use sorane_trust::jades::{JadesAlgorithm, JadesSignOptions};
use sorane_xml::AsicContainerKind;

const MANIFEST_JSON: &[u8] = include_bytes!("fixtures/jp_ismap_synthetic/manifest.json");
const PROFILE_JSON: &[u8] = include_bytes!("fixtures/jp_ismap_synthetic/ismap-liu-profile.json");
const RULESET_SCHEMA: &[u8] =
    include_bytes!("fixtures/jp_ismap_synthetic/ismap-ruleset.schema.json");
const STATEMENT_SCHEMA: &[u8] =
    include_bytes!("fixtures/jp_ismap_synthetic/jp-ismap-statement-v1.schema.json");

const TEST_KEY_DER: &[u8] =
    include_bytes!("../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-key.der");
const TEST_CERT_DER: &[u8] =
    include_bytes!("../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-cert.der");
const SIGN_TIME_UNIX: u64 = 1_798_718_400;

struct TestRsaSigner {
    key: rsa::RsaPrivateKey,
    cert_der: Vec<u8>,
}

impl TestRsaSigner {
    fn new() -> Self {
        Self {
            key: rsa::RsaPrivateKey::from_pkcs8_der(TEST_KEY_DER).unwrap(),
            cert_der: TEST_CERT_DER.to_vec(),
        }
    }

    fn sign_rs256(&self, data: &[u8]) -> Result<Vec<u8>, sorane_trust::TrustError> {
        self.key
            .sign(Pkcs1v15Sign::new::<Sha256>(), &Sha256::digest(data))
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
    fn sign_signed_attrs(
        &self,
        signed_attrs_der: &[u8],
    ) -> Result<Vec<u8>, sorane_trust::TrustError> {
        self.sign_rs256(signed_attrs_der)
    }
}

#[test]
fn jp_ismap_reuses_core_pipeline_jades_asice_receipt_and_diff() {
    // 1. Import & tamper rejection.
    let snapshot = import_ismap_profile(&IsmapImportRequest {
        manifest_bytes: MANIFEST_JSON,
        manifest_url: "https://sorane.dev/rules/jp-ismap/manifest.json",
        profile_key: "ismap-liu",
        profile_bytes: PROFILE_JSON,
        schema_bytes: RULESET_SCHEMA,
        expected_schema_sha256: None,
        fetched_at: "2027-01-01T00:00:00Z",
    })
    .expect("import synthetic ISMAP-LIU");
    assert_eq!(snapshot.binding.regime, JP_ISMAP_REGIME);
    assert_eq!(snapshot.binding.profile, "ismap-liu");
    assert_eq!(snapshot.rules.len(), 6);

    let mut tampered = PROFILE_JSON.to_vec();
    tampered.push(b' ');
    let err = import_ismap_profile(&IsmapImportRequest {
        manifest_bytes: MANIFEST_JSON,
        manifest_url: "https://sorane.dev/rules/jp-ismap/manifest.json",
        profile_key: "ismap-liu",
        profile_bytes: &tampered,
        schema_bytes: RULESET_SCHEMA,
        expected_schema_sha256: None,
        fetched_at: "2027-01-01T00:00:00Z",
    })
    .expect_err("tampered ISMAP profile must be rejected");
    assert!(matches!(err, ComplianceError::ChecksumMismatch { .. }));

    // 2. Populate canonical DecisionRecord using the exact same core functions as CR26.
    let mut record = generate_decision_record_skeleton(
        &snapshot,
        &SkeletonOptions {
            version: "1.0.0".to_string(),
            last_updated: "2027-01-01T01:00:00Z".to_string(),
            update_source: "synthetic-ismap-team".to_string(),
            overview_uri: "https://trust.example.jp/ismap/overview.json".to_string(),
            selected_optional_rule_ids: None,
        },
    );
    let ids: Vec<(String, RuleForce)> = record
        .decisions
        .iter()
        .map(|d| (d.rule_id.clone(), d.force))
        .collect();
    for (rule_id, _force) in ids {
        let (status, expl, reason, risk) = match rule_id.as_str() {
            "CT-03-01" => (
                ImplementationStatus::PartiallyImplemented,
                "直近90日分のAPI監査ログを保全済み（合成説明）。".to_string(),
                Some("365日長期アーカイブ機能は次期リリースで提供予定。".to_string()),
                Some("91日以降の過去ログは利用府省庁側で退避が必要。".to_string()),
            ),
            "CT-04-01" => (
                ImplementationStatus::NotApplicable,
                String::new(),
                Some("外部IaaS基盤を利用し自社物理DCを保有しないため対象外。".to_string()),
                Some("物理セキュリティはIaaS事業者の監査結果に依存。".to_string()),
            ),
            _ => (
                ImplementationStatus::Implemented,
                format!("管理策 {rule_id} を自動運用統制により実施済み（合成説明）。"),
                None,
                None,
            ),
        };
        update_rule_decision(
            &mut record,
            RuleDecisionUpdate {
                rule_id: rule_id.clone(),
                implementation_status: status,
                implementation_explanation: expl,
                not_implemented_reason: reason,
                customer_risk: risk,
                validation_statements: Vec::new(),
                assessment_statements: Vec::new(),
                tests: Vec::new(),
                evidence: vec![EvidenceReference {
                    uri: format!("https://trust.example.jp/ismap/evidence/{rule_id}.json"),
                    evidence_type: "Policy".to_string(),
                    description: format!("{rule_id} 合成エビデンス"),
                    retrieved_at: Some("2027-01-01T00:30:00Z".to_string()),
                    sha256: Some(sha256_hex(rule_id.as_bytes())),
                    inline_text: None,
                    last_updated: Some("2027-01-01".to_string()),
                    disclosure: DisclosureScope::Public,
                }],
                last_updated: "2027-01-01T01:05:00Z".to_string(),
                updated_by: "synthetic-ismap-team".to_string(),
            },
        )
        .unwrap();
    }

    // 3. Project to ISMAP Statement JSON & validate across both layers.
    let extra = IsmapStatementMetadata {
        target_fiscal_year: "FY2026".to_string(),
        audit_period: "2026-04-01/2027-03-31".to_string(),
        cloud_service_name: "合成クラウドワークスペース".to_string(),
        provider_name: "サンプルクラウド株式会社".to_string(),
    };
    let statement_json = to_ismap_statement_json(&record, &extra);
    let report = validate_ismap_statement(
        &snapshot,
        &record,
        &statement_json,
        STATEMENT_SCHEMA,
        "2027-01-01T01:10:00Z",
    );
    assert!(
        report.schema_validation.valid,
        "schema errors: {:?}",
        report.schema_validation.issues
    );
    assert!(
        report.rule_policy_validation.valid,
        "policy errors: {:?}",
        report.rule_policy_validation.issues
    );

    // Negative check: omitting agencyResidualRisk on NotApplicable fails policy (not schema).
    let mut missing_risk = record.clone();
    missing_risk
        .decisions
        .iter_mut()
        .find(|d| d.rule_id == "CT-04-01")
        .unwrap()
        .customer_risk = None;
    let missing_risk_json = to_ismap_statement_json(&missing_risk, &extra);
    let bad_rep = validate_ismap_statement(
        &snapshot,
        &missing_risk,
        &missing_risk_json,
        STATEMENT_SCHEMA,
        "2027-01-01T01:11:00Z",
    );
    assert!(bad_rep.schema_validation.valid);
    assert!(!bad_rep.rule_policy_validation.valid);
    assert!(
        bad_rep.issues_by_rule_id["CT-04-01"]
            .iter()
            .any(|i| i.layer == ValidationLayer::RulePolicy)
    );

    // Negative check: schema violation inside controls[0] maps to controlId.
    let mut bad_stmt = statement_json.clone();
    bad_stmt["controls"][0]["implementationStatus"] = serde_json::json!("InvalidStatus");
    let bad_schema_rep = validate_ismap_statement(
        &snapshot,
        &record,
        &bad_stmt,
        STATEMENT_SCHEMA,
        "2027-01-01T01:12:00Z",
    );
    assert!(!bad_schema_rep.schema_validation.valid);
    let first_id = statement_json["controls"][0]["controlId"].as_str().unwrap();
    assert!(bad_schema_rep.issues_by_rule_id.contains_key(first_id));

    // 4. Japanese Markdown rendering with provenance hashes.
    let md = render_ismap_statement_markdown(
        &record,
        &statement_json,
        &extra,
        "2027-01-01T01:15:00Z",
        "0.8.0",
    );
    assert!(md.markdown.contains("ISMAP-LIU.2026.1"));
    assert!(md.markdown.contains("ismap-liu"));
    assert!(md.markdown.contains(&snapshot.binding.profile_sha256));
    assert!(md.markdown.contains(&md.source_sha256));
    assert!(md.markdown.contains("利用府省庁の残余リスク"));

    // 5. Evidence bundle manifest + JAdES + ASiC-E + submission/receipt verification.
    let rec_bytes = serde_json::to_vec(&record).unwrap();
    let stmt_bytes = serde_json::to_vec(&statement_json).unwrap();
    let manifest = build_evidence_bundle_manifest(
        "ismap-bundle-001",
        "2027-01-01T01:20:00Z",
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
                role: "ismap_statement".to_string(),
                path_or_uri: "statement.json".to_string(),
                media_type: "application/json".to_string(),
                sha256: sha256_hex(&stmt_bytes),
                bytes: stmt_bytes.len(),
                schema_url: Some(JP_ISMAP_STATEMENT_SCHEMA_ID.to_string()),
                schema_sha256: Some(sha256_hex(STATEMENT_SCHEMA)),
                bundled: true,
            },
            ArtifactDigest {
                role: "ismap_markdown".to_string(),
                path_or_uri: "statement.md".to_string(),
                media_type: "text/markdown".to_string(),
                sha256: md.markdown_sha256.clone(),
                bytes: md.markdown.len(),
                schema_url: None,
                schema_sha256: None,
                bundled: true,
            },
        ],
        None,
        &BTreeMap::new(),
    );
    let mut artifact_map: BTreeMap<String, &[u8]> = BTreeMap::new();
    artifact_map.insert("decision_record".to_string(), &rec_bytes);
    artifact_map.insert("ismap_statement".to_string(), &stmt_bytes);
    artifact_map.insert("ismap_markdown".to_string(), md.markdown.as_bytes());
    assert!(verify_evidence_bundle_manifest(&manifest, &artifact_map).valid);

    let signer = TestRsaSigner::new();
    let mut jades_opts = JadesSignOptions::new(JadesAlgorithm::Rs256);
    jades_opts.cty = Some("application/json".to_string());
    jades_opts.signing_time_unix = Some(SIGN_TIME_UNIX);
    let manifest_jades =
        sign_manifest_jades(&manifest, TEST_CERT_DER, &[], &jades_opts, |d| signer.sign_rs256(d))
            .unwrap();
    assert_eq!(
        verify_manifest_jades(&manifest_jades, &[TEST_CERT_DER])
            .unwrap()
            .manifest_sha256,
        manifest.canonical_sha256()
    );

    let asice = build_compliance_asice_container(
        &[
            AsicBundleEntry {
                path: "decision-record.json".to_string(),
                media_type: "application/json".to_string(),
                bytes: rec_bytes,
            },
            AsicBundleEntry {
                path: "statement.json".to_string(),
                media_type: "application/json".to_string(),
                bytes: stmt_bytes,
            },
            AsicBundleEntry {
                path: "statement.md".to_string(),
                media_type: "text/markdown".to_string(),
                bytes: md.markdown.into_bytes(),
            },
        ],
        &signer,
        Some(SIGN_TIME_UNIX),
        None,
    )
    .unwrap();
    let asice_rep =
        verify_compliance_asice_container(&asice.asice_bytes, &[], SIGN_TIME_UNIX).unwrap();
    assert!(asice_rep.valid_integrity);
    assert_eq!(asice_rep.container_kind, AsicContainerKind::AsicE);

    let submission = build_submission_binding(
        "ismap-sub-001",
        "2027-01-01T01:25:00Z",
        &manifest,
        SubmissionStage::Verified,
    );
    let receipt = ComplianceReceiptRecord {
        schema: COMPLIANCE_RECEIPT_SCHEMA.to_string(),
        receipt_id: "ismap-rcpt-001".to_string(),
        submission_id: submission.submission_id.clone(),
        evidence_bundle_manifest_sha256: submission.evidence_bundle_manifest_sha256.clone(),
        ruleset_baseline: snapshot.binding.baseline.clone(),
        ruleset_release: snapshot.binding.release.clone(),
        ruleset_version: snapshot.binding.version.clone(),
        ruleset_profile: snapshot.binding.profile.clone(),
        ruleset_profile_sha256: snapshot.binding.profile_sha256.clone(),
        verified_schemas: vec![VerifiedSchemaRef {
            role: "ismap_statement".to_string(),
            url: JP_ISMAP_STATEMENT_SCHEMA_ID.to_string(),
            sha256: sha256_hex(STATEMENT_SCHEMA),
        }],
        validation_passed: true,
        validation_report_sha256: None,
        attested_stage: SubmissionStage::Verified,
        issued_at: "2027-01-01T01:26:00Z".to_string(),
        issuer_did: "did:jwk:synthetic-ismap-verifier".to_string(),
    };
    assert!(verify_receipt_against_submission(&submission, &receipt).binding_valid);

    // 6. Diff & impact analysis works identically across ISMAP revisions.
    let mut updated_snap = snapshot.clone();
    updated_snap.binding.release = "ISMAP-LIU.2027.1".to_string();
    updated_snap.binding.version = "2027.1".to_string();
    updated_snap.rules.push(RuleEntry {
        rule_id: "CT-05-01".to_string(),
        category: "CT".to_string(),
        ruleset: "管理策基準".to_string(),
        subset: None,
        name: "耐量子暗号移行計画".to_string(),
        statement: "暗号移行計画を文書化する（合成規則）。".to_string(),
        force: RuleForce::Must,
        following_information: Vec::new(),
        schema_ref: None,
        last_updated: Some("2027-01-01".to_string()),
    });
    if let Some(r) = updated_snap.rules.iter_mut().find(|r| r.rule_id == "CT-03-01") {
        r.force = RuleForce::Must;
    }
    let diff = diff_rule_sets(&snapshot, &updated_snap);
    let impacts = assess_decision_record_impact(&diff, &record);
    assert!(
        impacts
            .iter()
            .any(|i| i.rule_id == "CT-05-01" && i.kind == ImpactKind::NewRuleMissingDecision)
    );
    assert!(
        impacts
            .iter()
            .any(|i| i.rule_id == "CT-03-01" && i.kind == ImpactKind::ForceEscalated)
    );
}
