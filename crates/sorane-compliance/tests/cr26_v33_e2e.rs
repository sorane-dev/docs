// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! End-to-end verification of issue #645 against the real CR26.v33 fixtures
//! using 100% synthetic Cloud Service Provider data.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;
use sorane_compliance::{
    ArtifactDigest, BundleValidationSummary, CLASS_A_REQUIRED_KSIS, COMPLIANCE_RECEIPT_SCHEMA,
    CertificationPackageOverview, ComplianceError, ComplianceReceiptRecord, CpoCertifiedService,
    CpoContact, CpoRepository, Cr26ImportRequest, DecisionRecord, DisclosureScope,
    EvidenceBundleMode, EvidenceReference, FEDRAMP_COMMON_SCHEMA_ID, FEDRAMP_CPO_SCHEMA_ID,
    FEDRAMP_SDR_SCHEMA_ID, ImpactKind, ImplementationStatus, RuleDecisionUpdate, RuleEntry,
    RuleForce, SkeletonOptions, SubmissionStage, ValidationLayer, VerifiedSchemaRef,
    assess_decision_record_impact, build_evidence_bundle_manifest, build_submission_binding,
    diff_rule_sets, generate_decision_record_skeleton, import_cr26_profile, render_cpo_markdown,
    render_sdr_markdown, sha256_hex, to_fedramp_sdr_json, update_rule_decision,
    validate_fedramp_cpo, validate_fedramp_sdr, validate_web_json_headers,
    verify_evidence_bundle_manifest, verify_receipt_against_submission,
};

const MANIFEST_JSON: &[u8] = include_bytes!("fixtures/cr26_v33/manifest.json");
const PROFILE_20X_A: &[u8] =
    include_bytes!("fixtures/cr26_v33/fedramp-providers-20x-class-a-rules.json");
const RULES_SCHEMA: &[u8] =
    include_bytes!("fixtures/cr26_v33/fedramp-consolidated-rules.schema.json");
const SDR_SCHEMA: &[u8] =
    include_bytes!("fixtures/cr26_v33/fedramp-security-decision-record-schema-2026-06-24.json");
const CPO_SCHEMA: &[u8] =
    include_bytes!("fixtures/cr26_v33/fedramp-certification-package-overview-schema-2026-06-24.json");
const COMMON_SCHEMA: &[u8] =
    include_bytes!("fixtures/cr26_v33/fedramp-common-definitions-schema-2026-06-24.json");

const MANIFEST_URL: &str = "https://www.fedramp.gov/2026/sources/latest/manifest.json";

fn import_20x_a() -> sorane_compliance::RuleSetSnapshot {
    import_cr26_profile(&Cr26ImportRequest {
        manifest_bytes: MANIFEST_JSON,
        manifest_url: MANIFEST_URL,
        profile_key: "20x-a",
        profile_bytes: PROFILE_20X_A,
        use_minified: false,
        schema_bytes: RULES_SCHEMA,
        expected_schema_sha256: None,
        fetched_at: "2026-12-31T10:00:00Z",
    })
    .expect("CR26.v33 20x-a profile should import cleanly")
}

fn synthetic_cpo() -> CertificationPackageOverview {
    CertificationPackageOverview {
        fedramp_package_id: "FR-SYNTH-0001".to_string(),
        uei_number: Some("SYNTH0000001".to_string()),
        provider_name: "Example Synthetic Cloud Corp".to_string(),
        service_name: "Synthetix Cloud Workspace".to_string(),
        service_acronym: "SCW".to_string(),
        service_description: "Synthetic cloud document workspace used strictly for issue #645 proof-of-concept testing.".to_string(),
        certification_type: "20x".to_string(),
        certification_path: "Program".to_string(),
        certification_class: "A".to_string(),
        website: "https://scw.example.com".to_string(),
        logo: "https://scw.example.com/assets/logo.png".to_string(),
        service_type: vec!["SaaS".to_string()],
        deployment_model: "Public Cloud".to_string(),
        trust_center: Some(CpoRepository {
            repository_type: vec!["Trust Center".to_string()],
            url: "https://trust.example.com/scw".to_string(),
            repository_description: "Synthetic trust center containing public compliance records.".to_string(),
            authentication_required: false,
            access_request_instructions: None,
        }),
        next_ongoing_certification_report_date: Some("2027-03-31".to_string()),
        contacts: vec![
            CpoContact {
                contact_type: "Security".to_string(),
                contact_name: "Alex Synthetic".to_string(),
                contact_email: "security@example.com".to_string(),
                contact_phone: Some("202-555-0142".to_string()),
            },
            CpoContact {
                contact_type: "Sales".to_string(),
                contact_name: "Jordan Synthetic".to_string(),
                contact_email: "sales@example.com".to_string(),
                contact_phone: Some("202-555-0143".to_string()),
            },
        ],
        certified_services: vec![CpoCertifiedService {
            service_name: "SCW Core".to_string(),
            service_description: "Document collaboration and signed evidence bundling service.".to_string(),
            date_available: Some("2026-12-01".to_string()),
        }],
    }
}

fn build_populated_record(snapshot: &sorane_compliance::RuleSetSnapshot) -> DecisionRecord {
    // Pick 5 optional MAY KSIs to satisfy FRC-CLA-KSI.
    let optional_ksis: BTreeSet<String> = snapshot
        .rules
        .iter()
        .filter(|r| r.category == "KSI" && r.force == RuleForce::May)
        .take(5)
        .map(|r| r.rule_id.clone())
        .collect();
    assert_eq!(optional_ksis.len(), 5);

    let mut record = generate_decision_record_skeleton(
        snapshot,
        &SkeletonOptions {
            version: "1.0.0".to_string(),
            last_updated: "2026-12-31T10:05:00Z".to_string(),
            update_source: "synthetic-compliance-bot".to_string(),
            overview_uri: "https://trust.example.com/scw/cpo.json".to_string(),
            selected_optional_rule_ids: Some(optional_ksis),
        },
    );

    let rule_ids: Vec<(String, String, RuleForce)> = record
        .decisions
        .iter()
        .map(|d| (d.rule_id.clone(), d.category.clone(), d.force))
        .collect();

    for (rule_id, category, force) in rule_ids {
        let ev = EvidenceReference {
            uri: format!("https://trust.example.com/scw/evidence/{rule_id}.json"),
            evidence_type: if category == "KSI" {
                "Audit Record".to_string()
            } else {
                "Policy".to_string()
            },
            description: format!("Synthetic supporting evidence for {rule_id}"),
            retrieved_at: Some("2026-12-31T10:02:00Z".to_string()),
            sha256: Some(sha256_hex(format!("synthetic-evidence-{rule_id}").as_bytes())),
            inline_text: None,
            last_updated: Some("2026-12-31".to_string()),
            disclosure: if rule_id == "CMU-CSO-UVM" {
                DisclosureScope::Restricted
            } else {
                DisclosureScope::Public
            },
        };

        let (status, explanation, reason, risk) = if rule_id == "CDS-CSO-AVR" {
            (
                ImplementationStatus::PartiallyImplemented,
                "Core uptime status page publishes current status and 14-day synthetic history.".to_string(),
                Some("30-day rolling availability archive export is scheduled for Q1 2027.".to_string()),
                Some("Customers cannot yet inspect 15-30 day availability trends via automated API.".to_string()),
            )
        } else if force == RuleForce::May && category == "FRR" {
            (
                ImplementationStatus::NotImplemented,
                String::new(),
                Some("Optional capability deferred in synthetic MVP baseline.".to_string()),
                Some("No direct security exposure; customers must review current snapshot only.".to_string()),
            )
        } else {
            (
                ImplementationStatus::Implemented,
                format!("Synthetic implementation note satisfying {rule_id} via automated policy controls."),
                None,
                None,
            )
        };

        update_rule_decision(
            &mut record,
            RuleDecisionUpdate {
                rule_id: rule_id.clone(),
                implementation_status: status,
                implementation_explanation: explanation,
                not_implemented_reason: reason,
                customer_risk: risk,
                validation_statements: if category == "KSI" {
                    vec!["Automated daily check confirms indicator telemetry is collected.".to_string()]
                } else {
                    Vec::new()
                },
                assessment_statements: if category == "KSI" {
                    vec!["Verified against synthetic audit trail snapshot.".to_string()]
                } else {
                    Vec::new()
                },
                tests: if category == "KSI" {
                    vec![format!("test_{}_synthetic", rule_id.to_ascii_lowercase().replace('-', "_"))]
                } else {
                    Vec::new()
                },
                evidence: vec![ev],
                last_updated: "2026-12-31T10:10:00Z".to_string(),
                updated_by: "synthetic-security-team".to_string(),
            },
        )
        .expect("update decision should succeed");
    }

    record
}

#[test]
fn imports_cr26_v33_20x_a_and_rejects_tampered_profile() {
    let snapshot = import_20x_a();
    assert_eq!(snapshot.binding.baseline, "CR26");
    assert_eq!(snapshot.binding.release, "CR26.v33");
    assert_eq!(snapshot.binding.version, "33");
    assert_eq!(snapshot.binding.profile, "20x-a");
    assert_eq!(snapshot.binding.certification_type.as_deref(), Some("20x"));
    assert_eq!(snapshot.binding.certification_class.as_deref(), Some("A"));
    assert_eq!(
        snapshot.binding.profile_sha256,
        "e13a0a389274f6616732b6b84d929394b566b5ff6b957f972ad8cdd7627b9f7a"
    );
    assert_eq!(snapshot.binding.fetched_at, "2026-12-31T10:00:00Z");
    assert!(!snapshot.binding.schema_sha256.is_empty());
    assert!(!snapshot.binding.manifest_sha256.is_empty());

    let frr_count = snapshot.rules.iter().filter(|r| r.category == "FRR").count();
    let must_ksi_count = snapshot
        .rules
        .iter()
        .filter(|r| r.category == "KSI" && r.force == RuleForce::Must)
        .count();
    let may_ksi_count = snapshot
        .rules
        .iter()
        .filter(|r| r.category == "KSI" && r.force == RuleForce::May)
        .count();
    assert_eq!(frr_count, 71);
    assert_eq!(must_ksi_count, 3);
    assert_eq!(may_ksi_count, 43);

    // Tamper 1 byte -> must abort with ChecksumMismatch.
    let mut tampered = PROFILE_20X_A.to_vec();
    tampered.push(b' ');
    let err = import_cr26_profile(&Cr26ImportRequest {
        manifest_bytes: MANIFEST_JSON,
        manifest_url: MANIFEST_URL,
        profile_key: "20x-a",
        profile_bytes: &tampered,
        use_minified: false,
        schema_bytes: RULES_SCHEMA,
        expected_schema_sha256: None,
        fetched_at: "2026-12-31T10:00:00Z",
    })
    .expect_err("tampered profile must be rejected");
    match err {
        ComplianceError::ChecksumMismatch {
            expected_sha256,
            actual_sha256,
            ..
        } => {
            assert_eq!(
                expected_sha256,
                "e13a0a389274f6616732b6b84d929394b566b5ff6b957f972ad8cdd7627b9f7a"
            );
            assert_ne!(expected_sha256, actual_sha256);
        }
        other => panic!("expected ChecksumMismatch, got {other:?}"),
    }
}

#[test]
fn full_pipeline_sdr_cpo_validation_rendering_bundle_and_receipt() {
    let snapshot = import_20x_a();
    let record = build_populated_record(&snapshot);
    let frr_decisions = record.decisions.iter().filter(|d| d.category == "FRR").count();
    let ksi_decisions = record.decisions.iter().filter(|d| d.category == "KSI").count();
    assert_eq!(frr_decisions, 71);
    assert_eq!(ksi_decisions, 8); // 3 required + 5 selected optional
    for req_ksi in CLASS_A_REQUIRED_KSIS {
        assert!(record.decisions.iter().any(|d| d.rule_id == req_ksi));
    }

    let sdr_json = to_fedramp_sdr_json(&record);
    let cpo = synthetic_cpo();
    let cpo_json = cpo.to_fedramp_cpo_json(&snapshot.binding);

    let mut headers = BTreeMap::new();
    headers.insert("Content-Type".to_string(), "application/json; charset=utf-8".to_string());
    headers.insert("X-Content-Type-Options".to_string(), "nosniff".to_string());
    headers.insert("Access-Control-Allow-Origin".to_string(), "*".to_string());

    let report = validate_fedramp_sdr(
        &snapshot,
        &record,
        &sdr_json,
        SDR_SCHEMA,
        COMMON_SCHEMA,
        Some(&headers),
        "2026-12-31T10:15:00Z",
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
    assert!(
        report
            .web_compatibility_validation
            .as_ref()
            .expect("web headers checked")
            .valid
    );
    assert!(report.all_valid());

    let cpo_res = validate_fedramp_cpo(&cpo_json, CPO_SCHEMA, COMMON_SCHEMA);
    assert!(cpo_res.valid, "CPO errors: {:?}", cpo_res.issues);

    // Human-readable Markdown generation carries ruleset version & source SHA-256.
    let sdr_md = render_sdr_markdown(&record, &sdr_json, "2026-12-31T10:16:00Z", "test-1.0");
    assert!(sdr_md.markdown.contains("CR26.v33"));
    assert!(sdr_md.markdown.contains("20x-a"));
    assert!(sdr_md.markdown.contains(&snapshot.binding.profile_sha256));
    assert!(sdr_md.markdown.contains(&sdr_md.source_sha256));
    assert!(sdr_md.markdown.contains("CDS-CSO-AVR"));
    assert!(sdr_md.markdown.contains("Customer Risk"));

    let cpo_md = render_cpo_markdown(
        &cpo,
        &cpo_json,
        &snapshot.binding,
        "2026-12-31T10:16:00Z",
        "test-1.0",
    );
    assert!(cpo_md.markdown.contains("Synthetix Cloud Workspace"));
    assert!(cpo_md.markdown.contains("CR26.v33"));

    // Evidence bundle manifest (Hybrid mode) + verification + tamper detection.
    let rec_bytes = serde_json::to_vec(&record).unwrap();
    let sdr_bytes = serde_json::to_vec(&sdr_json).unwrap();
    let cpo_bytes = serde_json::to_vec(&cpo_json).unwrap();
    let rep_bytes = serde_json::to_vec(&report).unwrap();
    let artifacts = vec![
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
            schema_url: Some(FEDRAMP_SDR_SCHEMA_ID.to_string()),
            schema_sha256: Some(sha256_hex(SDR_SCHEMA)),
            bundled: true,
        },
        ArtifactDigest {
            role: "fedramp_cpo".to_string(),
            path_or_uri: "cpo.json".to_string(),
            media_type: "application/json".to_string(),
            sha256: sha256_hex(&cpo_bytes),
            bytes: cpo_bytes.len(),
            schema_url: Some(FEDRAMP_CPO_SCHEMA_ID.to_string()),
            schema_sha256: Some(sha256_hex(CPO_SCHEMA)),
            bundled: true,
        },
        ArtifactDigest {
            role: "sdr_markdown".to_string(),
            path_or_uri: "sdr.md".to_string(),
            media_type: "text/markdown".to_string(),
            sha256: sdr_md.markdown_sha256.clone(),
            bytes: sdr_md.markdown.len(),
            schema_url: None,
            schema_sha256: None,
            bundled: true,
        },
        ArtifactDigest {
            role: "validation_report".to_string(),
            path_or_uri: "validation-report.json".to_string(),
            media_type: "application/json".to_string(),
            sha256: sha256_hex(&rep_bytes),
            bytes: rep_bytes.len(),
            schema_url: None,
            schema_sha256: None,
            bundled: true,
        },
    ];
    let mut bundled_paths = BTreeMap::new();
    bundled_paths.insert(
        "https://trust.example.com/scw/evidence/CMU-CSO-UVM.json".to_string(),
        "evidence/CMU-CSO-UVM.json".to_string(),
    );
    let manifest = build_evidence_bundle_manifest(
        "bundle-scw-001",
        "2026-12-31T10:20:00Z",
        "sorane-compliance",
        "0.8.0",
        EvidenceBundleMode::Hybrid,
        &record,
        artifacts,
        Some(BundleValidationSummary {
            executed_at: report.executed_at.clone(),
            schema_valid: report.schema_validation.valid,
            policy_valid: report.rule_policy_validation.valid,
            web_compat_valid: Some(true),
            validation_report_sha256: sha256_hex(&rep_bytes),
            issue_count: report.total_issue_count(),
        }),
        &bundled_paths,
    );
    assert!(
        manifest
            .evidence_items
            .iter()
            .any(|e| e.bundled_path.as_deref() == Some("evidence/CMU-CSO-UVM.json"))
    );

    let mut map: BTreeMap<String, &[u8]> = BTreeMap::new();
    map.insert("decision_record".to_string(), &rec_bytes);
    map.insert("fedramp_sdr".to_string(), &sdr_bytes);
    map.insert("fedramp_cpo".to_string(), &cpo_bytes);
    map.insert("sdr_markdown".to_string(), sdr_md.markdown.as_bytes());
    map.insert("validation_report".to_string(), &rep_bytes);
    assert!(verify_evidence_bundle_manifest(&manifest, &map).valid);

    let tampered_sdr = b"{\"tampered\":true}";
    map.insert("fedramp_sdr".to_string(), tampered_sdr);
    let bad_bundle = verify_evidence_bundle_manifest(&manifest, &map);
    assert!(!bad_bundle.valid);
    assert_eq!(bad_bundle.mismatched_roles.len(), 1);
    assert_eq!(bad_bundle.mismatched_roles[0].role, "fedramp_sdr");

    // Submission binding & receipt stage separation.
    let submission = build_submission_binding(
        "sub-scw-001",
        "2026-12-31T10:25:00Z",
        &manifest,
        SubmissionStage::Verified,
    );
    let receipt = ComplianceReceiptRecord {
        schema: COMPLIANCE_RECEIPT_SCHEMA.to_string(),
        receipt_id: "rcpt-scw-001".to_string(),
        submission_id: submission.submission_id.clone(),
        evidence_bundle_manifest_sha256: submission.evidence_bundle_manifest_sha256.clone(),
        ruleset_baseline: "CR26".to_string(),
        ruleset_release: "CR26.v33".to_string(),
        ruleset_version: "33".to_string(),
        ruleset_profile: "20x-a".to_string(),
        ruleset_profile_sha256: snapshot.binding.profile_sha256.clone(),
        verified_schemas: vec![
            VerifiedSchemaRef {
                role: "sdr".to_string(),
                url: FEDRAMP_SDR_SCHEMA_ID.to_string(),
                sha256: sha256_hex(SDR_SCHEMA),
            },
            VerifiedSchemaRef {
                role: "common".to_string(),
                url: FEDRAMP_COMMON_SCHEMA_ID.to_string(),
                sha256: sha256_hex(COMMON_SCHEMA),
            },
        ],
        validation_passed: true,
        validation_report_sha256: Some(sha256_hex(&rep_bytes)),
        attested_stage: SubmissionStage::Verified,
        issued_at: "2026-12-31T10:26:00Z".to_string(),
        issuer_did: "did:jwk:synthetic-verifier".to_string(),
    };
    let rcpt_check = verify_receipt_against_submission(&submission, &receipt);
    assert!(rcpt_check.binding_valid);
    assert_eq!(rcpt_check.attested_stage, SubmissionStage::Verified);
    assert!(rcpt_check.stage_semantics.contains("does not attest formal"));
}

#[test]
fn separates_schema_errors_from_rule_policy_and_web_compat_errors() {
    let snapshot = import_20x_a();
    let mut record = build_populated_record(&snapshot);

    // 1. Schema-valid SDR omitting metadata (SDR-CSO-MTD) and missing customer_risk.
    let mut sdr_missing_meta = to_fedramp_sdr_json(&record);
    sdr_missing_meta.as_object_mut().unwrap().remove("metadata");
    if let Some(d) = record.decisions.iter_mut().find(|d| d.rule_id == "CDS-CSO-AVR") {
        d.customer_risk = None;
    }
    // Remove one optional KSI to trigger FRC-CLA-KSI.
    let optional_id = record
        .decisions
        .iter()
        .find(|d| d.category == "KSI" && d.force == RuleForce::May)
        .unwrap()
        .rule_id
        .clone();
    record.decisions.retain(|d| d.rule_id != optional_id);

    let report = validate_fedramp_sdr(
        &snapshot,
        &record,
        &sdr_missing_meta,
        SDR_SCHEMA,
        COMMON_SCHEMA,
        None,
        "2026-12-31T11:00:00Z",
    );
    assert!(
        report.schema_validation.valid,
        "omitting optional metadata must still pass JSON Schema"
    );
    assert!(!report.rule_policy_validation.valid);
    assert!(report.issues_by_rule_id.contains_key("SDR-CSO-MTD"));
    assert!(report.issues_by_rule_id.contains_key("CDS-CSO-AVR"));
    assert!(report.issues_by_rule_id.contains_key("FRC-CLA-KSI"));

    // 2. Schema violation inside FRR & KSI array items maps back to rule ID.
    let mut bad_sdr = json!({
        "certificationPackageOverviewUri": "https://trust.example.com/scw/cpo.json",
        "fedRampRequirements": [
            {
                "frrID": "SDR-CSO-FRR",
                "frrImplementationStatus": "InvalidStatus",
                "frrImplementation": ["ok"]
            }
        ],
        "keySecurityIndicators": [
            {
                "ksiId": "KSI-CMT-LMC",
                "ksiImplementationStatus": "Implemented",
                "ksiImplementation": ["ok"],
                "ksiValidation": ["ok"],
                "ksiAssessment": ["ok"],
                "ksiTests": ["t1"],
                "ksiEvidence": [
                    {
                        "evidenceType": "Log",
                        "evidenceDescription": "bad date",
                        "lastUpdated": "not-a-date"
                    }
                ]
            }
        ]
    });
    bad_sdr["metadata"] = json!({
        "version": "1.0",
        "lastUpdated": "2026-12-31T11:00:00Z",
        "updateSource": "test"
    });
    let bad_rep = validate_fedramp_sdr(
        &snapshot,
        &build_populated_record(&snapshot),
        &bad_sdr,
        SDR_SCHEMA,
        COMMON_SCHEMA,
        None,
        "2026-12-31T11:00:00Z",
    );
    assert!(!bad_rep.schema_validation.valid);
    assert!(
        bad_rep.issues_by_rule_id["SDR-CSO-FRR"]
            .iter()
            .any(|i| i.layer == ValidationLayer::Schema)
    );
    assert!(
        bad_rep.issues_by_rule_id["KSI-CMT-LMC"]
            .iter()
            .any(|i| i.layer == ValidationLayer::Schema && i.code == "format")
    );

    // 3. Web compatibility checks (FRC-CSO-JSN).
    let mut bad_headers = BTreeMap::new();
    bad_headers.insert("Content-Type".to_string(), "text/plain".to_string());
    let web_res = validate_web_json_headers(&bad_headers);
    assert!(!web_res.valid);
    assert_eq!(web_res.issues.len(), 3);
}

#[test]
fn diffs_ruleset_updates_and_assesses_decision_record_impact() {
    let old = import_20x_a();
    let record = build_populated_record(&old);

    let mut new = old.clone();
    new.binding.release = "CR26.v34".to_string();
    new.binding.version = "34".to_string();
    // Add a new rule.
    new.rules.push(RuleEntry {
        rule_id: "SDR-CSO-NEW".to_string(),
        category: "FRR".to_string(),
        ruleset: "SDR".to_string(),
        subset: Some("CSO".to_string()),
        name: "Synthetic New Rule".to_string(),
        statement: "Providers MUST record synthetic rule metadata.".to_string(),
        force: RuleForce::Must,
        following_information: Vec::new(),
        schema_ref: None,
        last_updated: Some("2027-01-15".to_string()),
    });
    // Remove a rule.
    new.rules.retain(|r| r.rule_id != "CDS-CSO-HAD");
    // Edit a statement.
    if let Some(r) = new.rules.iter_mut().find(|r| r.rule_id == "SDR-CSO-FRR") {
        r.statement.push_str(" Updated synthetic requirement.");
    }
    // Escalate CDS-CSO-AVR from SHOULD -> MUST.
    if let Some(r) = new.rules.iter_mut().find(|r| r.rule_id == "CDS-CSO-AVR") {
        r.force = RuleForce::Must;
    }

    let diff = diff_rule_sets(&old, &new);
    assert_eq!(diff.added.len(), 1);
    assert_eq!(diff.removed.len(), 1);
    assert_eq!(diff.statement_changed.len(), 1);
    assert_eq!(diff.force_changed.len(), 1);
    assert!(diff.force_changed[0].escalated);

    let impacts = assess_decision_record_impact(&diff, &record);
    assert!(
        impacts
            .iter()
            .any(|i| i.rule_id == "SDR-CSO-NEW" && i.kind == ImpactKind::NewRuleMissingDecision)
    );
    assert!(impacts.iter().any(|i| {
        i.rule_id == "CDS-CSO-HAD" && i.kind == ImpactKind::ExistingDecisionRemovedFromRuleset
    }));
    assert!(
        impacts
            .iter()
            .any(|i| i.rule_id == "SDR-CSO-FRR" && i.kind == ImpactKind::StatementNeedsReview)
    );
    assert!(
        impacts
            .iter()
            .any(|i| i.rule_id == "CDS-CSO-AVR" && i.kind == ImpactKind::ForceEscalated)
    );
}
