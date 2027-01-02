// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Verification of CR26.v33 `rev5-d` profile import/validation, sans-I/O
//! HTTPS fetching, and the `sorane-cr26` CLI binary.

#[cfg(feature = "fetch")]
use std::collections::BTreeMap;
#[cfg(feature = "fetch")]
use std::process::Command;

#[cfg(feature = "fetch")]
use sorane_compliance::{ComplianceError, DEFAULT_CR26_MANIFEST_URL, fetch_cr26_profile_with_transport};
use sorane_compliance::{
    Cr26ImportRequest, EvidenceReference, ImplementationStatus, RuleDecisionUpdate, RuleForce,
    SkeletonOptions, generate_decision_record_skeleton, import_cr26_profile, sha256_hex,
    to_fedramp_sdr_json, update_rule_decision, validate_fedramp_sdr,
};
#[cfg(feature = "fetch")]
use sorane_http::{HttpRequest, HttpResponse, SyncHttpTransport};

#[cfg(not(feature = "fetch"))]
const DEFAULT_CR26_MANIFEST_URL: &str = "https://www.fedramp.gov/2026/sources/latest/manifest.json";

const MANIFEST_JSON: &[u8] = include_bytes!("fixtures/cr26_v33/manifest.json");
#[cfg(feature = "fetch")]
const PROFILE_20X_A: &[u8] =
    include_bytes!("fixtures/cr26_v33/fedramp-providers-20x-class-a-rules.json");
const PROFILE_REV5_D: &[u8] =
    include_bytes!("fixtures/cr26_v33/fedramp-providers-rev5-class-d-rules.json");
const RULES_SCHEMA: &[u8] =
    include_bytes!("fixtures/cr26_v33/fedramp-consolidated-rules.schema.json");
const SDR_SCHEMA: &[u8] =
    include_bytes!("fixtures/cr26_v33/fedramp-security-decision-record-schema-2026-06-24.json");
const COMMON_SCHEMA: &[u8] =
    include_bytes!("fixtures/cr26_v33/fedramp-common-definitions-schema-2026-06-24.json");

#[cfg(feature = "fetch")]
struct MockTransport {
    routes: BTreeMap<String, Vec<u8>>,
}

#[cfg(feature = "fetch")]
impl SyncHttpTransport for MockTransport {
    fn send(&self, req: &HttpRequest<'_>) -> Result<HttpResponse, String> {
        match self.routes.get(req.url) {
            Some(bytes) => Ok(HttpResponse {
                status: 200,
                body: bytes.clone(),
            }),
            None => Ok(HttpResponse {
                status: 404,
                body: b"not found".to_vec(),
            }),
        }
    }
}

#[test]
fn imports_cr26_v33_rev5_d_and_validates_sdr_with_controls() {
    let snapshot = import_cr26_profile(&Cr26ImportRequest {
        manifest_bytes: MANIFEST_JSON,
        manifest_url: DEFAULT_CR26_MANIFEST_URL,
        profile_key: "rev5-d",
        profile_bytes: PROFILE_REV5_D,
        use_minified: false,
        schema_bytes: RULES_SCHEMA,
        expected_schema_sha256: None,
        fetched_at: "2027-01-01T00:00:00Z",
    })
    .expect("CR26.v33 rev5-d profile should import cleanly");

    assert_eq!(snapshot.binding.profile, "rev5-d");
    assert_eq!(snapshot.binding.certification_type.as_deref(), Some("rev5"));
    assert_eq!(snapshot.binding.certification_class.as_deref(), Some("D"));
    assert_eq!(
        snapshot.binding.profile_sha256,
        "93833fab4ceb8f123d4ebac75edf141a85cac31056f97c9e599444c37cdf8886"
    );

    let frr_count = snapshot.rules.iter().filter(|r| r.category == "FRR").count();
    let ctl_count = snapshot.rules.iter().filter(|r| r.category == "CTL").count();
    let ksi_count = snapshot.rules.iter().filter(|r| r.category == "KSI").count();
    assert_eq!(frr_count, 166);
    assert_eq!(ctl_count, 409);
    assert_eq!(ksi_count, 0);

    // Ensure CTL parameter assignments were preserved in following_information.
    let ac_06_01 = snapshot
        .rules
        .iter()
        .find(|r| r.rule_id == "AC-06-01")
        .expect("AC-06-01 present");
    assert!(
        ac_06_01
            .following_information
            .iter()
            .any(|s| s.contains("ac-06.01_odp.02="))
    );

    let mut record = generate_decision_record_skeleton(
        &snapshot,
        &SkeletonOptions {
            version: "1.0.0".to_string(),
            last_updated: "2027-01-01T00:05:00Z".to_string(),
            update_source: "synthetic-rev5-d-test".to_string(),
            overview_uri: "https://trust.example.com/scw-high/cpo.json".to_string(),
            selected_optional_rule_ids: None,
        },
    );

    let ids: Vec<(String, String, RuleForce)> = record
        .decisions
        .iter()
        .map(|d| (d.rule_id.clone(), d.category.clone(), d.force))
        .collect();
    for (rule_id, category, _force) in ids {
        update_rule_decision(
            &mut record,
            RuleDecisionUpdate {
                rule_id: rule_id.clone(),
                implementation_status: ImplementationStatus::Implemented,
                implementation_explanation: format!(
                    "Synthetic High-baseline implementation for {category} {rule_id}."
                ),
                not_implemented_reason: None,
                customer_risk: None,
                validation_statements: Vec::new(),
                assessment_statements: Vec::new(),
                tests: Vec::new(),
                evidence: vec![EvidenceReference {
                    uri: format!("https://trust.example.com/scw-high/evidence/{rule_id}.json"),
                    evidence_type: "Policy".to_string(),
                    description: format!("Synthetic evidence for {rule_id}"),
                    retrieved_at: Some("2027-01-01T00:02:00Z".to_string()),
                    sha256: Some(sha256_hex(rule_id.as_bytes())),
                    inline_text: None,
                    last_updated: Some("2027-01-01".to_string()),
                    disclosure: sorane_compliance::DisclosureScope::Public,
                }],
                last_updated: "2027-01-01T00:10:00Z".to_string(),
                updated_by: "synthetic-security-team".to_string(),
            },
        )
        .unwrap();
    }

    let sdr_json = to_fedramp_sdr_json(&record);
    assert_eq!(sdr_json["fedRampRequirements"].as_array().unwrap().len(), 166);
    assert_eq!(sdr_json["securityControls"].as_array().unwrap().len(), 409);

    let report = validate_fedramp_sdr(
        &snapshot,
        &record,
        &sdr_json,
        SDR_SCHEMA,
        COMMON_SCHEMA,
        None,
        "2027-01-01T00:15:00Z",
    );
    assert!(
        report.schema_validation.valid,
        "rev5-d SDR schema errors: {:?}",
        report.schema_validation.issues
    );
    assert!(
        report.rule_policy_validation.valid,
        "rev5-d SDR policy errors: {:?}",
        report.rule_policy_validation.issues
    );

    // Removing one MUST CTL control must trigger a rule_policy_validation error for that control ID.
    let must_ctl = snapshot
        .rules
        .iter()
        .find(|r| r.category == "CTL" && r.force == RuleForce::Must)
        .expect("at least one MUST CTL")
        .rule_id
        .clone();
    record.decisions.retain(|d| d.rule_id != must_ctl);
    let bad = validate_fedramp_sdr(
        &snapshot,
        &record,
        &sdr_json,
        SDR_SCHEMA,
        COMMON_SCHEMA,
        None,
        "2027-01-01T00:16:00Z",
    );
    assert!(!bad.rule_policy_validation.valid);
    assert!(bad.issues_by_rule_id.contains_key(&must_ctl));
}

#[cfg(feature = "fetch")]
#[test]
fn fetches_cr26_profile_over_mock_transport_and_rejects_tampering() {
    let manifest_val: serde_json::Value = serde_json::from_slice(MANIFEST_JSON).unwrap();
    let url_20x_a = manifest_val["profiles"]["20x-a"]["formatted"]["url"]
        .as_str()
        .unwrap()
        .to_string();
    let url_rev5_d = manifest_val["profiles"]["rev5-d"]["formatted"]["url"]
        .as_str()
        .unwrap()
        .to_string();
    let schema_url = manifest_val["schema_url"].as_str().unwrap().to_string();

    let mut routes = BTreeMap::new();
    routes.insert(DEFAULT_CR26_MANIFEST_URL.to_string(), MANIFEST_JSON.to_vec());
    routes.insert(url_20x_a.clone(), PROFILE_20X_A.to_vec());
    routes.insert(url_rev5_d.clone(), PROFILE_REV5_D.to_vec());
    routes.insert(schema_url.clone(), RULES_SCHEMA.to_vec());

    let transport = MockTransport { routes };
    let fetched_a = fetch_cr26_profile_with_transport(
        &transport,
        DEFAULT_CR26_MANIFEST_URL,
        "20x-a",
        false,
        None,
        "2027-01-01T00:00:00Z",
    )
    .expect("fetch 20x-a");
    assert_eq!(fetched_a.snapshot.binding.profile, "20x-a");

    let fetched_d = fetch_cr26_profile_with_transport(
        &transport,
        DEFAULT_CR26_MANIFEST_URL,
        "rev5-d",
        false,
        None,
        "2027-01-01T00:00:00Z",
    )
    .expect("fetch rev5-d");
    assert_eq!(fetched_d.snapshot.binding.profile, "rev5-d");

    // Non-HTTPS URL rejected.
    let err_http = fetch_cr26_profile_with_transport(
        &transport,
        "http://example.invalid/manifest.json",
        "20x-a",
        false,
        None,
        "2027-01-01T00:00:00Z",
    )
    .expect_err("non-HTTPS must fail");
    assert!(matches!(err_http, ComplianceError::Http(_)));

    // 404 rejected.
    let err_404 = fetch_cr26_profile_with_transport(
        &transport,
        "https://example.invalid/missing/manifest.json",
        "20x-a",
        false,
        None,
        "2027-01-01T00:00:00Z",
    )
    .expect_err("404 must fail");
    assert!(matches!(err_404, ComplianceError::Http(_)));

    // Tampered profile bytes rejected with ChecksumMismatch.
    let mut bad_routes = BTreeMap::new();
    bad_routes.insert(DEFAULT_CR26_MANIFEST_URL.to_string(), MANIFEST_JSON.to_vec());
    let mut tampered = PROFILE_REV5_D.to_vec();
    tampered.push(b' ');
    bad_routes.insert(url_rev5_d, tampered);
    bad_routes.insert(schema_url, RULES_SCHEMA.to_vec());
    let bad_transport = MockTransport { routes: bad_routes };
    let err_sha = fetch_cr26_profile_with_transport(
        &bad_transport,
        DEFAULT_CR26_MANIFEST_URL,
        "rev5-d",
        false,
        None,
        "2027-01-01T00:00:00Z",
    )
    .expect_err("tampered profile must fail SHA-256 check");
    assert!(matches!(err_sha, ComplianceError::ChecksumMismatch { .. }));
}

#[cfg(feature = "fetch")]
#[test]
fn sorane_cr26_cli_import_and_diff_smoke() {
    let bin = env!("CARGO_BIN_EXE_sorane-cr26");
    let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/cr26_v33");
    let dir = std::env::temp_dir().join(format!("sorane-cr26-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let snap_path = dir.join("rev5-d-snapshot.json");

    let out = Command::new(bin)
        .args([
            "import",
            "--manifest",
            &format!("{fixtures}/manifest.json"),
            "--manifest-url",
            DEFAULT_CR26_MANIFEST_URL,
            "--profile",
            "rev5-d",
            "--profile-file",
            &format!("{fixtures}/fedramp-providers-rev5-class-d-rules.json"),
            "--schema",
            &format!("{fixtures}/fedramp-consolidated-rules.schema.json"),
            "--fetched-at",
            "2027-01-01T00:00:00Z",
            "--out",
            snap_path.to_str().unwrap(),
        ])
        .output()
        .expect("run sorane-cr26 import");
    assert!(
        out.status.success(),
        "sorane-cr26 import failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let snap_text = std::fs::read_to_string(&snap_path).unwrap();
    assert!(snap_text.contains("CR26.v33"));
    assert!(snap_text.contains("rev5-d"));

    let diff_out = Command::new(bin)
        .args([
            "diff",
            "--old",
            snap_path.to_str().unwrap(),
            "--new",
            snap_path.to_str().unwrap(),
        ])
        .output()
        .expect("run sorane-cr26 diff");
    assert!(
        diff_out.status.success(),
        "sorane-cr26 diff failed: {}",
        String::from_utf8_lossy(&diff_out.stderr)
    );
    let diff_val: serde_json::Value = serde_json::from_slice(&diff_out.stdout).unwrap();
    assert_eq!(diff_val["diff"]["added"].as_array().unwrap().len(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}
