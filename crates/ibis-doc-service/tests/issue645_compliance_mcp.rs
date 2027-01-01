// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / `ibis-doc-service` end-to-end test for issue #645 compliance tools.

use ibis_doc_service::{Limits, Service};
use serde_json::json;

const MANIFEST_JSON: &str =
    include_str!("../../sorane-compliance/tests/fixtures/cr26_v33/manifest.json");
const PROFILE_20X_A: &str = include_str!(
    "../../sorane-compliance/tests/fixtures/cr26_v33/fedramp-providers-20x-class-a-rules.json"
);
const RULES_SCHEMA: &str = include_str!(
    "../../sorane-compliance/tests/fixtures/cr26_v33/fedramp-consolidated-rules.schema.json"
);
const SDR_SCHEMA: &str = include_str!(
    "../../sorane-compliance/tests/fixtures/cr26_v33/fedramp-security-decision-record-schema-2026-06-24.json"
);
const COMMON_SCHEMA: &str = include_str!(
    "../../sorane-compliance/tests/fixtures/cr26_v33/fedramp-common-definitions-schema-2026-06-24.json"
);

#[test]
fn compliance_mcp_tools_run_end_to_end() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut service = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

    // 1. Import CR26.v33 20x-a profile.
    let snapshot = service
        .call(
            "app_import_cr26_ruleset",
            &json!({
                "manifest_json": MANIFEST_JSON,
                "manifest_url": "https://www.fedramp.gov/2026/sources/latest/manifest.json",
                "profile": "20x-a",
                "profile_json": PROFILE_20X_A,
                "schema_json": RULES_SCHEMA,
                "fetched_at": "2026-12-31T12:00:00Z"
            }),
        )
        .expect("import CR26 profile");
    assert_eq!(snapshot["binding"]["release"], "CR26.v33");
    let snapshot_json = serde_json::to_string(&snapshot).unwrap();

    // 2. Generate canonical decision record & SDR skeleton.
    let generated = service
        .call(
            "app_generate_compliance_sdr",
            &json!({
                "snapshot_json": snapshot_json,
                "overview_uri": "https://trust.example.com/scw/cpo.json",
                "version": "1.0.0",
                "update_source": "mcp-test",
                "selected_optional_rule_ids": [
                    "KSI-CED-RAT",
                    "KSI-CMT-BKC",
                    "KSI-CNA-RNT",
                    "KSI-IAM-MFA",
                    "KSI-INR-RIR",
                    "KSI-MLA-OSM"
                ],
                "updated_at": "2026-12-31T12:01:00Z"
            }),
        )
        .expect("generate SDR");
    let rec_json = serde_json::to_string(&generated["decision_record"]).unwrap();

    // 3. Update one rule decision.
    let updated = service
        .call(
            "app_update_compliance_decision",
            &json!({
                "decision_record_json": rec_json,
                "rule_id": "SDR-CSO-FRR",
                "implementation_status": "implemented",
                "implementation_explanation": "Synthetic SDR generated from canonical JSON.",
                "updated_by": "mcp-test",
                "last_updated": "2026-12-31T12:02:00Z",
                "evidence_json": serde_json::to_string(&json!([{
                    "uri": "https://trust.example.com/scw/evidence/sdr-policy.json",
                    "evidence_type": "Policy",
                    "description": "Synthetic SDR policy"
                }])).unwrap()
            }),
        )
        .expect("update decision");
    let updated_rec_json = serde_json::to_string(&updated["decision_record"]).unwrap();
    let updated_sdr_json = serde_json::to_string(&updated["fedramp_sdr_json"]).unwrap();

    // 4. Validate (schema valid, policy issues expected for untouched skeleton rules).
    let validation = service
        .call(
            "app_validate_compliance_package",
            &json!({
                "snapshot_json": snapshot_json,
                "decision_record_json": updated_rec_json,
                "sdr_json": updated_sdr_json,
                "sdr_schema_json": SDR_SCHEMA,
                "common_schema_json": COMMON_SCHEMA,
                "web_headers": {
                    "Content-Type": "application/json",
                    "X-Content-Type-Options": "nosniff",
                    "Access-Control-Allow-Origin": "*"
                },
                "executed_at": "2026-12-31T12:03:00Z"
            }),
        )
        .expect("validate package");
    assert_eq!(validation["schema_validation"]["valid"], true);
    assert_eq!(validation["rule_policy_validation"]["valid"], false);
    assert_eq!(validation["web_compatibility_validation"]["valid"], true);
    let validation_json = serde_json::to_string(&validation).unwrap();

    // 5. Render Markdown.
    let rendered = service
        .call(
            "app_render_compliance_markdown",
            &json!({
                "decision_record_json": updated_rec_json,
                "sdr_json": updated_sdr_json,
                "generated_at": "2026-12-31T12:04:00Z"
            }),
        )
        .expect("render markdown");
    let md = rendered["sdr"]["markdown"].as_str().unwrap();
    assert!(md.contains("CR26.v33"));

    // 6. Build manifest & submission binding.
    let built = service
        .call(
            "app_build_evidence_bundle_manifest",
            &json!({
                "bundle_id": "mcp-bundle-001",
                "submission_id": "mcp-sub-001",
                "decision_record_json": updated_rec_json,
                "sdr_json": updated_sdr_json,
                "markdown": md,
                "validation_report_json": validation_json,
                "evidence_mode": "uri-reference-only",
                "stage": "verified",
                "created_at": "2026-12-31T12:05:00Z"
            }),
        )
        .expect("build manifest");
    assert_eq!(
        built["submission_binding"]["evidence_bundle_manifest_sha256"],
        built["manifest_sha256"]
    );

    // 7. Export bundle directory to allow_dir.
    let out_dir = dir.path().join("bundle");
    std::fs::create_dir_all(&out_dir).unwrap();
    let exported = service
        .call(
            "app_export_compliance_bundle",
            &json!({
                "output_dir_path": out_dir.to_string_lossy(),
                "bundle_id": "mcp-bundle-001",
                "decision_record_json": updated_rec_json,
                "sdr_json": updated_sdr_json,
                "validation_report_json": validation_json,
                "created_at": "2026-12-31T12:06:00Z"
            }),
        )
        .expect("export bundle");
    assert!(out_dir.join("decision-record.json").is_file());
    assert!(out_dir.join("sdr.json").is_file());
    assert!(out_dir.join("sdr.md").is_file());
    assert!(out_dir.join("validation-report.json").is_file());
    assert!(out_dir.join("evidence-bundle-manifest.json").is_file());
    assert_eq!(exported["manifest_sha256"].as_str().unwrap().len(), 64);

    // 8. Diff snapshots.
    let diff_res = service
        .call(
            "app_diff_compliance_rulesets",
            &json!({
                "old_snapshot_json": snapshot_json,
                "new_snapshot_json": snapshot_json,
                "decision_record_json": updated_rec_json
            }),
        )
        .expect("diff rulesets");
    assert_eq!(diff_res["diff"]["added"].as_array().unwrap().len(), 0);

    // 9. Export with PDF (when system/bundled fonts are available) and verify SHA-256 + text extraction.
    #[cfg(not(target_arch = "wasm32"))]
    if !ibis_formats::typeset::load_auto_fonts().is_empty() {
        let pdf_dir = dir.path().join("bundle-pdf");
        std::fs::create_dir_all(&pdf_dir).unwrap();
        let pdf_exported = service
            .call(
                "app_export_compliance_bundle",
                &json!({
                    "output_dir_path": pdf_dir.to_string_lossy(),
                    "bundle_id": "mcp-bundle-pdf-001",
                    "decision_record_json": updated_rec_json,
                    "sdr_json": updated_sdr_json,
                    "validation_report_json": validation_json,
                    "export_pdf": true,
                    "created_at": "2026-12-31T12:06:00Z"
                }),
            )
            .expect("export bundle with PDF");
        let pdf_bytes = std::fs::read(pdf_dir.join("sdr.pdf")).expect("sdr.pdf exists");
        assert!(pdf_bytes.starts_with(b"%PDF-"));
        assert!(pdf_exported["sdr_pdf_page_count"].as_u64().unwrap() >= 1);

        let manifest: serde_json::Value = serde_json::from_slice(
            &std::fs::read(pdf_dir.join("evidence-bundle-manifest.json")).unwrap(),
        )
        .unwrap();
        let pdf_entry = manifest["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["role"] == "sdr_pdf")
            .expect("sdr_pdf entry in manifest");
        assert_eq!(
            pdf_entry["sha256"].as_str().unwrap(),
            sorane_compliance::sha256_hex(&pdf_bytes)
        );
        let extracted = ibis_doc_service::tools_app::pdf_text(&pdf_bytes).expect("extract pdf text");
        assert!(extracted.contains("CR26.v33"), "PDF text missing CR26.v33");
        assert!(
            extracted.contains("Security Decision Record"),
            "PDF text missing Security Decision Record"
        );
    }

    // 10. Verify JAdES and ASiC-E verification tools reject malformed/unsigned inputs cleanly.
    let bad_jades = service.call(
        "app_verify_compliance_jades",
        &json!({
            "compact_jades": "not.a.jades",
            "kind": "manifest",
            "authorized_certs_b64": ["AAAA"]
        }),
    );
    assert!(bad_jades.is_err());

    let asice_path = dir.path().join("invalid.asice");
    std::fs::write(&asice_path, b"not-a-zip").unwrap();
    let bad_asice = service.call(
        "app_verify_compliance_asice",
        &json!({
            "path": asice_path.to_string_lossy(),
            "validation_time_unix": 1798718400
        }),
    );
    assert!(bad_asice.is_err());
}

#[test]
fn compliance_mcp_reuses_core_tools_for_jp_ismap() {
    const ISMAP_MANIFEST: &str =
        include_str!("../../sorane-compliance/tests/fixtures/jp_ismap_synthetic/manifest.json");
    const ISMAP_PROFILE: &str = include_str!(
        "../../sorane-compliance/tests/fixtures/jp_ismap_synthetic/ismap-liu-profile.json"
    );
    const ISMAP_SCHEMA: &str = include_str!(
        "../../sorane-compliance/tests/fixtures/jp_ismap_synthetic/ismap-ruleset.schema.json"
    );

    let dir = tempfile::tempdir().expect("tempdir");
    let mut service = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

    let snapshot = service
        .call(
            "app_import_ismap_ruleset",
            &json!({
                "manifest_json": ISMAP_MANIFEST,
                "manifest_url": "https://sorane.dev/rules/jp-ismap/manifest.json",
                "profile": "ismap-liu",
                "profile_json": ISMAP_PROFILE,
                "schema_json": ISMAP_SCHEMA,
                "fetched_at": "2027-01-01T00:00:00Z"
            }),
        )
        .expect("import ISMAP-LIU");
    assert_eq!(snapshot["binding"]["regime"], "jp-ismap");
    let snapshot_json = serde_json::to_string(&snapshot).unwrap();

    let generated = service
        .call(
            "app_generate_compliance_sdr",
            &json!({
                "snapshot_json": snapshot_json,
                "overview_uri": "https://trust.example.jp/ismap/overview.json",
                "version": "1.0.0",
                "update_source": "ismap-mcp-test",
                "updated_at": "2027-01-01T00:01:00Z"
            }),
        )
        .expect("generate decision record from ISMAP snapshot");
    let rec_json = serde_json::to_string(&generated["decision_record"]).unwrap();

    let updated = service
        .call(
            "app_update_compliance_decision",
            &json!({
                "decision_record_json": rec_json,
                "rule_id": "CT-01-01",
                "implementation_status": "implemented",
                "implementation_explanation": "MFA applied across privileged consoles.",
                "updated_by": "ismap-mcp-test",
                "last_updated": "2027-01-01T00:02:00Z"
            }),
        )
        .expect("update ISMAP decision");
    let updated_rec_json = serde_json::to_string(&updated["decision_record"]).unwrap();

    let diff = service
        .call(
            "app_diff_compliance_rulesets",
            &json!({
                "old_snapshot_json": snapshot_json,
                "new_snapshot_json": snapshot_json,
                "decision_record_json": updated_rec_json
            }),
        )
        .expect("diff ISMAP snapshots");
    assert_eq!(diff["diff"]["added"].as_array().unwrap().len(), 0);
}
