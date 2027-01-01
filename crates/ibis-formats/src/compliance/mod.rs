// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Versioned-ruleset compliance pipeline and FedRAMP CR26 demonstration adapter (#645).
//!
//! Architecture split:
//! - [`core`] + [`schema`]: Regime-agnostic ruleset provenance, fail-closed
//!   manifest SHA-256 checks, Security Decision Record (SDR) skeleton &
//!   diffing, two-layer validation (JSON Schema vs. rule completeness),
//!   deterministic Markdown rendering, evidence bundle manifests, and
//!   `soraneSend` submission/receipt binding types.
//! - [`fedramp_cr26`]: FedRAMP `CR26.v33` (`20x Class A`) adapter and
//!   synthetic demonstration fixtures.

pub mod core;
pub mod fedramp_cr26;
pub mod schema;

pub use self::core::*;
pub use self::fedramp_cr26::*;
pub use self::schema::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_cr26_profile_and_rejects_manifest_sha256_mismatch() {
        let fixture = synthetic_cr26_20x_class_a_fixture();
        let verified = import_cr26_profile(
            &fixture.manifest,
            &fixture.profile_bytes,
            &fixture.ruleset_schema_bytes,
            "2026-12-31T00:00:00Z",
        )
        .expect("valid synthetic CR26.v33 profile should import");

        assert_eq!(verified.provenance.baseline, "CR26");
        assert_eq!(verified.provenance.version, "CR26.v33");
        assert_eq!(verified.provenance.profile, "20x Class A");
        assert_eq!(verified.provenance.fetched_at, "2026-12-31T00:00:00Z");
        assert_eq!(verified.rules.len(), 4);

        // Tamper one byte in profile JSON -> fail-closed HashMismatch.
        let mut tampered = fixture.profile_bytes.clone();
        tampered.push(b' ');
        let err = import_cr26_profile(
            &fixture.manifest,
            &tampered,
            &fixture.ruleset_schema_bytes,
            "2026-12-31T00:00:00Z",
        )
        .expect_err("tampered profile bytes must fail SHA-256 verification");
        assert!(matches!(err, ComplianceError::HashMismatch { ref artifact, .. } if artifact == "profile_json"));

        // Tamper schema JSON -> fail-closed HashMismatch.
        let mut tampered_schema = fixture.ruleset_schema_bytes.clone();
        tampered_schema.push(b' ');
        let err = import_cr26_profile(
            &fixture.manifest,
            &fixture.profile_bytes,
            &tampered_schema,
            "2026-12-31T00:00:00Z",
        )
        .expect_err("tampered schema bytes must fail SHA-256 verification");
        assert!(matches!(err, ComplianceError::HashMismatch { ref artifact, .. } if artifact == "ruleset_schema_json"));
    }

    #[test]
    fn generates_sdr_skeleton_and_separates_schema_from_rule_completeness() {
        let fixture = synthetic_cr26_20x_class_a_fixture();
        let ruleset = import_cr26_profile(
            &fixture.manifest,
            &fixture.profile_bytes,
            &fixture.ruleset_schema_bytes,
            "2026-12-31T00:00:00Z",
        )
        .expect("import ruleset");

        let mut sdr = generate_sdr_skeleton(
            &ruleset,
            "0.1.0-draft",
            "2026-12-31T01:00:00Z",
            "synthetic-secops@example.invalid",
            FEDRAMP_CR26_SDR_SCHEMA_URL,
        );
        assert_eq!(sdr.decisions.len(), 4);
        assert_eq!(sdr.metadata.ruleset_sha256, fixture.manifest.profile_sha256);

        // Fresh skeleton conforms to JSON Schema, yet fails rule-completeness on mandatory rules.
        let sdr_schema = fedramp_cr26_sdr_schema();
        let skeleton_json = export_fedramp_sdr_json(&sdr).expect("export skeleton JSON");
        let report = validate_sdr_two_layer(
            &sdr,
            &skeleton_json,
            &sdr_schema,
            &ruleset,
            "2026-12-31T01:05:00Z",
        );
        assert!(report.schema_valid, "skeleton should satisfy JSON Schema: {:?}", report.schema_report);
        assert!(!report.rule_completeness_valid, "not_started MUST rules must fail completeness");
        assert!(!report.findings_for_rule("CR26-IAM-01").is_empty());
        assert!(!report.findings_for_rule("CR26-CRY-01").is_empty());

        // Populate all rules cleanly: implemented + partially_implemented with reason & risk.
        sdr.decisions[0].implementation_status = ImplementationStatus::Implemented;
        sdr.decisions[0].implementation_notes = "All operators authenticate via Mikaki WebAuthn passkeys.".to_string();
        sdr.decisions[0].evidence_uris.push("https://example.invalid/evidence/iam-passkey-audit.json".to_string());

        sdr.decisions[1].implementation_status = ImplementationStatus::Implemented;
        sdr.decisions[1].implementation_notes = "CNSA 2.0 strict COSE envelopes (ML-DSA-87 + ML-KEM-1024).".to_string();
        sdr.decisions[1].evidence_uris.push("https://example.invalid/evidence/cose-pqc-test-report.json".to_string());

        sdr.decisions[2].implementation_status = ImplementationStatus::PartiallyImplemented;
        sdr.decisions[2].implementation_notes = "Bundle manifests are SHA-256 pinned; RFC 3161 TSA scheduled for phase 2.".to_string();
        sdr.decisions[2].unimplemented_reason = Some("External RFC 3161 timestamping authority integration is pending.".to_string());
        sdr.decisions[2].customer_risk = Some("Time-of-signing relies on relay receipt timestamps until TSA is enabled.".to_string());
        sdr.decisions[2].evidence_uris.push("https://example.invalid/evidence/manifest-verifier-log.json".to_string());

        sdr.decisions[3].implementation_status = ImplementationStatus::Implemented;
        sdr.decisions[3].implementation_notes = "Static JSON served with application/json, CORS, and nosniff.".to_string();
        sdr.decisions[3].evidence_uris.push("https://example.invalid/evidence/web-headers-check.json".to_string());

        let populated_json = export_fedramp_sdr_json(&sdr).expect("export populated JSON");
        let passed = validate_sdr_two_layer(
            &sdr,
            &populated_json,
            &sdr_schema,
            &ruleset,
            "2026-12-31T02:00:00Z",
        );
        assert!(passed.schema_valid, "unexpected schema violations: {:?}", passed.schema_report);
        assert!(passed.rule_completeness_valid, "unexpected rule findings: {:?}", passed.findings);

        // Corrupt an evidence URI scheme -> Layer 1 schema format check catches it with rule_id attribution.
        let mut bad_json = populated_json.clone();
        bad_json["decisions"][0]["evidence_uris"][0] = serde_json::json!("javascript:alert(1)");
        let bad_report = validate_sdr_two_layer(
            &sdr,
            &bad_json,
            &sdr_schema,
            &ruleset,
            "2026-12-31T02:05:00Z",
        );
        assert!(!bad_report.schema_valid);
        assert!(
            bad_report
                .findings_for_rule("CR26-IAM-01")
                .iter()
                .any(|f| f.layer == ValidationLayer::Schema)
        );
    }

    #[test]
    fn diffs_ruleset_revisions_and_assesses_sdr_impact() {
        let v33_fix = synthetic_cr26_20x_class_a_fixture();
        let v34_fix = synthetic_cr26_v34_updated_fixture();
        let v33 = import_cr26_profile(
            &v33_fix.manifest,
            &v33_fix.profile_bytes,
            &v33_fix.ruleset_schema_bytes,
            "2026-12-31T00:00:00Z",
        )
        .expect("import v33");
        let v34 = import_cr26_profile(
            &v34_fix.manifest,
            &v34_fix.profile_bytes,
            &v34_fix.ruleset_schema_bytes,
            "2026-12-31T03:00:00Z",
        )
        .expect("import v34");

        let diff = diff_rulesets(&v33, &v34);
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.added[0].rule_id, "CR26-SBOM-01");
        assert_eq!(diff.removed.len(), 1);
        assert_eq!(diff.removed[0].rule_id, "CR26-WEB-01");
        assert_eq!(diff.statement_changed.len(), 1);
        assert_eq!(diff.statement_changed[0].rule_id, "CR26-IAM-01");
        assert_eq!(diff.force_changed.len(), 1);
        assert_eq!(diff.force_changed[0].rule_id, "CR26-LOG-01");
        assert_eq!(diff.force_changed[0].before, RuleForce::Should);
        assert_eq!(diff.force_changed[0].after, RuleForce::Must);

        let sdr = generate_sdr_skeleton(
            &v33,
            "1.0.0",
            "2026-12-31T01:00:00Z",
            "synthetic-secops@example.invalid",
            FEDRAMP_CR26_SDR_SCHEMA_URL,
        );
        let impact = assess_sdr_impact(&sdr, &diff);
        assert_eq!(impact.rules_to_add, vec!["CR26-SBOM-01"]);
        assert_eq!(impact.rules_obsoleted, vec!["CR26-WEB-01"]);
        assert_eq!(
            impact.rules_requiring_re_review,
            vec!["CR26-IAM-01", "CR26-LOG-01"]
        );
    }

    #[test]
    fn renders_markdown_audits_web_headers_and_builds_evidence_bundle_manifest() {
        let fixture = synthetic_cr26_20x_class_a_fixture();
        let ruleset = import_cr26_profile(
            &fixture.manifest,
            &fixture.profile_bytes,
            &fixture.ruleset_schema_bytes,
            "2026-12-31T00:00:00Z",
        )
        .expect("import ruleset");

        let mut sdr = generate_sdr_skeleton(
            &ruleset,
            "1.0.0",
            "2026-12-31T01:00:00Z",
            "synthetic-secops@example.invalid",
            FEDRAMP_CR26_SDR_SCHEMA_URL,
        );
        for d in &mut sdr.decisions {
            d.implementation_status = ImplementationStatus::Implemented;
            d.implementation_notes = "Implemented in synthetic reference deployment.".to_string();
            d.evidence_uris
                .push(format!("https://example.invalid/evidence/{}.json", d.rule_id));
        }

        let overview = OverviewDocument {
            system_name: "Synthetic Sorane Cloud Demo".to_string(),
            system_id: "SYN-20X-0001".to_string(),
            summary: "Synthetic demonstration package for FedRAMP CR26.v33 20x Class A.".to_string(),
            contact_uri: "https://example.invalid/security-contact".to_string(),
        };

        let md = render_sdr_markdown(&sdr, &overview, "2026-12-31T02:00:00Z")
            .expect("render markdown");
        assert!(md.contains("`CR26.v33`"));
        assert!(md.contains("`20x Class A`"));
        assert!(md.contains(&fixture.manifest.profile_sha256));
        assert!(md.contains(&canonical_json_sha256(&sdr).expect("sdr sha256")));
        assert!(md.contains("Do not hand-edit this Markdown"));

        let good_headers = audit_web_publication_headers(&[
            ("Content-Type", "application/json; charset=utf-8"),
            ("Access-Control-Allow-Origin", "*"),
            ("X-Content-Type-Options", "nosniff"),
            ("Cache-Control", "public, max-age=300"),
        ]);
        assert!(good_headers.passed);
        assert!(good_headers.errors.is_empty());

        let bad_headers = audit_web_publication_headers(&[("Content-Type", "text/plain")]);
        assert!(!bad_headers.passed);
        assert_eq!(bad_headers.errors.len(), 3);

        let sdr_schema = fedramp_cr26_sdr_schema();
        let sdr_schema_bytes = serde_json::to_vec_pretty(&sdr_schema).expect("sdr schema bytes");
        let sdr_json = export_fedramp_sdr_json(&sdr).expect("sdr json");
        let sdr_bytes = serde_json::to_vec_pretty(&sdr_json).expect("sdr bytes");
        let overview_bytes = serde_json::to_vec_pretty(&overview).expect("overview bytes");
        let validation = validate_sdr_two_layer(
            &sdr,
            &sdr_json,
            &sdr_schema,
            &ruleset,
            "2026-12-31T02:00:00Z",
        );
        assert!(validation.schema_valid && validation.rule_completeness_valid);

        let manifest = build_evidence_bundle_manifest(EvidenceBundleInputs {
            generated_at: "2026-12-31T02:01:00Z",
            ruleset: &ruleset,
            ruleset_json_bytes: &fixture.profile_bytes,
            ruleset_schema_bytes: &fixture.ruleset_schema_bytes,
            sdr: &sdr,
            sdr_json_bytes: &sdr_bytes,
            sdr_schema_url: FEDRAMP_CR26_SDR_SCHEMA_URL,
            sdr_schema_bytes: &sdr_schema_bytes,
            overview_json_bytes: &overview_bytes,
            human_readable_markdown: &md,
            evidence_mode: EvidenceMode::UriReference,
            evidence_items: vec![EvidenceItem {
                uri: "https://example.invalid/evidence/CR26-IAM-01.json".to_string(),
                fetched_at: "2026-12-31T01:50:00Z".to_string(),
                sha256: Some(sha256_hex(b"synthetic-evidence-bytes")),
                content_type: "application/json".to_string(),
                embedded_base64: None,
            }],
            validation: &validation,
            web_audit: Some(&good_headers),
            tool_name: "soraneDocs",
            tool_version: env!("CARGO_PKG_VERSION"),
        })
        .expect("build uri-reference bundle manifest");

        assert_eq!(manifest.schema, EVIDENCE_BUNDLE_SCHEMA);
        assert_eq!(manifest.artifacts.ruleset_json_sha256, fixture.manifest.profile_sha256);
        assert_eq!(manifest.artifacts.sdr_json_sha256, sha256_hex(&sdr_bytes));
        assert_eq!(
            manifest.artifacts.human_readable_markdown_sha256,
            sha256_hex(md.as_bytes())
        );

        let binding = build_submission_binding(
            "sub-cr26-001",
            &manifest,
            ComplianceProofStage::Validated,
            "2026-12-31T02:02:00Z",
        )
        .expect("build submission binding");
        assert_eq!(binding.ruleset_version, "CR26.v33");
        assert_eq!(binding.proof_stage, ComplianceProofStage::Validated);
        assert_eq!(
            binding.bundle_manifest_sha256,
            canonical_json_sha256(&manifest).expect("manifest sha256")
        );
    }
}
