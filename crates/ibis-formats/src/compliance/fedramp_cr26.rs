// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! FedRAMP CR26.v33 adapter on top of the generic compliance core (#645).
//!
//! This module owns only FedRAMP-specific conventions:
//! - Initial target profile: `CR26.v33` / `20x Class A` (chosen over Rev5 Class D
//!   because 20x is machine-readable-first and maps cleanly to rule-level SDRs).
//! - FedRAMP CR26 ruleset and SDR JSON Schemas (Draft 2020-12 subset).
//! - Parsing profile JSON into [`VerifiedRuleset`] after fail-closed SHA-256 and
//!   schema checks.
//! - 100% synthetic demonstration fixtures (no real vendor data or secrets).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::core::{
    ComplianceError, RuleForce, RuleSpec, RulesetManifest, RulesetProvenance,
    SecurityDecisionRecord, VerifiedRuleset, sha256_hex, verify_sha256,
};
use super::schema::validate_json_schema;

pub const FEDRAMP_CR26_BASELINE: &str = "CR26";
pub const FEDRAMP_CR26_VERSION: &str = "CR26.v33";
pub const FEDRAMP_CR26_PROFILE_20X_CLASS_A: &str = "20x Class A";
pub const FEDRAMP_CR26_SDR_SCHEMA_URL: &str =
    "https://fedramp.gov/schemas/cr26/v33/security-decision-record.schema.json";

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Cr26ProfileJson {
    baseline: String,
    version: String,
    profile: String,
    certification_type: String,
    class: String,
    rules: Vec<RuleSpec>,
}

/// JSON Schema (Draft 2020-12 subset) for a FedRAMP CR26 profile ruleset JSON.
pub fn fedramp_cr26_ruleset_schema() -> Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "https://fedramp.gov/schemas/cr26/v33/profile-ruleset.schema.json",
        "type": "object",
        "additionalProperties": false,
        "required": ["baseline", "version", "profile", "certification_type", "class", "rules"],
        "properties": {
            "baseline": { "type": "string", "const": "CR26" },
            "version": { "type": "string", "minLength": 1 },
            "profile": { "type": "string", "minLength": 1 },
            "certification_type": { "type": "string", "enum": ["20x", "Rev5"] },
            "class": { "type": "string", "enum": ["Class A", "Class B", "Class C", "Class D"] },
            "rules": {
                "type": "array",
                "minItems": 1,
                "items": { "$ref": "#/$defs/rule" }
            }
        },
        "$defs": {
            "rule": {
                "type": "object",
                "additionalProperties": false,
                "required": ["rule_id", "title", "statement", "force"],
                "properties": {
                    "rule_id": { "type": "string", "minLength": 3 },
                    "title": { "type": "string", "minLength": 1 },
                    "statement": { "type": "string", "minLength": 1 },
                    "force": {
                        "type": "string",
                        "enum": ["MUST", "MUST_NOT", "SHOULD", "SHOULD_NOT", "MAY"]
                    },
                    "category": { "type": "string" }
                }
            }
        }
    })
}

/// JSON Schema (Draft 2020-12 subset) for a FedRAMP CR26 machine-readable SDR.
///
/// Notice that `implementation_notes`, `unimplemented_reason`, `customer_risk`,
/// and `evidence_uris` are syntactically optional/empty-allowed at the schema
/// layer so that Layer 2 (rule-level completeness) can be verified and reported
/// independently from Layer 1 (schema conformance), as required by #645 MVP §3.
pub fn fedramp_cr26_sdr_schema() -> Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": FEDRAMP_CR26_SDR_SCHEMA_URL,
        "type": "object",
        "additionalProperties": false,
        "required": ["schema", "metadata", "decisions"],
        "properties": {
            "schema": { "type": "string", "const": FEDRAMP_CR26_SDR_SCHEMA_URL },
            "metadata": {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "sdr_version",
                    "updated_at",
                    "updated_by",
                    "baseline",
                    "ruleset_version",
                    "profile",
                    "certification_type",
                    "class",
                    "source_url",
                    "manifest_url",
                    "ruleset_sha256",
                    "schema_url",
                    "schema_sha256"
                ],
                "properties": {
                    "sdr_version": { "type": "string", "minLength": 1 },
                    "updated_at": { "type": "string", "format": "date-time" },
                    "updated_by": { "type": "string", "minLength": 1 },
                    "baseline": { "type": "string", "const": "CR26" },
                    "ruleset_version": { "type": "string", "minLength": 1 },
                    "profile": { "type": "string", "minLength": 1 },
                    "certification_type": { "type": "string", "enum": ["20x", "Rev5"] },
                    "class": { "type": "string", "enum": ["Class A", "Class B", "Class C", "Class D"] },
                    "source_url": { "type": "string", "format": "uri" },
                    "manifest_url": { "type": "string", "format": "uri" },
                    "ruleset_sha256": { "type": "string", "format": "sha256" },
                    "schema_url": { "type": "string", "format": "uri" },
                    "schema_sha256": { "type": "string", "format": "sha256" }
                }
            },
            "decisions": {
                "type": "array",
                "minItems": 1,
                "items": { "$ref": "#/$defs/decision" }
            }
        },
        "$defs": {
            "decision": {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "rule_id",
                    "statement",
                    "force",
                    "implementation_status",
                    "implementation_notes",
                    "evidence_uris",
                    "updated_at",
                    "updated_by"
                ],
                "properties": {
                    "rule_id": { "type": "string", "minLength": 3 },
                    "statement": { "type": "string", "minLength": 1 },
                    "force": {
                        "type": "string",
                        "enum": ["MUST", "MUST_NOT", "SHOULD", "SHOULD_NOT", "MAY"]
                    },
                    "implementation_status": {
                        "type": "string",
                        "enum": [
                            "not_started",
                            "implemented",
                            "partially_implemented",
                            "not_applicable",
                            "planned"
                        ]
                    },
                    "implementation_notes": { "type": "string" },
                    "unimplemented_reason": { "type": "string" },
                    "customer_risk": { "type": "string" },
                    "evidence_uris": {
                        "type": "array",
                        "items": { "type": "string", "format": "uri" }
                    },
                    "updated_at": { "type": "string", "format": "date-time" },
                    "updated_by": { "type": "string", "minLength": 1 }
                }
            }
        }
    })
}

/// Fail-closed import of a FedRAMP CR26 profile JSON:
/// 1. Verifies `profile_bytes` SHA-256 against `manifest.profile_sha256`.
/// 2. Verifies `ruleset_schema_bytes` SHA-256 against `manifest.schema_sha256`.
/// 3. Validates `profile_bytes` against `ruleset_schema_bytes` (JSON Schema).
/// 4. Parses and returns [`VerifiedRuleset`] with complete provenance metadata.
pub fn import_cr26_profile(
    manifest: &RulesetManifest,
    profile_bytes: &[u8],
    ruleset_schema_bytes: &[u8],
    fetched_at: &str,
) -> Result<VerifiedRuleset, ComplianceError> {
    let profile_sha256 = verify_sha256("profile_json", profile_bytes, &manifest.profile_sha256)?;
    let schema_sha256 = verify_sha256(
        "ruleset_schema_json",
        ruleset_schema_bytes,
        &manifest.schema_sha256,
    )?;

    let schema_value: Value =
        serde_json::from_slice(ruleset_schema_bytes).map_err(|e| ComplianceError::InvalidJson {
            artifact: "ruleset_schema_json".to_string(),
            message: e.to_string(),
        })?;
    let profile_value: Value =
        serde_json::from_slice(profile_bytes).map_err(|e| ComplianceError::InvalidJson {
            artifact: "profile_json".to_string(),
            message: e.to_string(),
        })?;

    let schema_report = validate_json_schema(&schema_value, &profile_value);
    if !schema_report.valid {
        return Err(ComplianceError::RulesetSchemaInvalid {
            violations: schema_report
                .violations
                .into_iter()
                .map(|v| format!("{} [{}]: {}", v.path, v.keyword, v.message))
                .collect(),
        });
    }

    let parsed: Cr26ProfileJson =
        serde_json::from_value(profile_value).map_err(|e| ComplianceError::InvalidJson {
            artifact: "profile_json".to_string(),
            message: e.to_string(),
        })?;

    if parsed.baseline != manifest.baseline
        || parsed.version != manifest.version
        || parsed.profile != manifest.profile
    {
        return Err(ComplianceError::InvalidData(format!(
            "profile header ({}/{}/{}) does not match manifest ({}/{}/{})",
            parsed.baseline,
            parsed.version,
            parsed.profile,
            manifest.baseline,
            manifest.version,
            manifest.profile
        )));
    }

    Ok(VerifiedRuleset {
        provenance: RulesetProvenance {
            baseline: manifest.baseline.clone(),
            version: manifest.version.clone(),
            profile: manifest.profile.clone(),
            certification_type: manifest.certification_type.clone(),
            class: manifest.class.clone(),
            source_url: manifest.source_url.clone(),
            manifest_url: manifest.manifest_url.clone(),
            profile_sha256,
            schema_url: manifest.schema_url.clone(),
            schema_sha256,
            fetched_at: fetched_at.to_string(),
        },
        rules: parsed.rules,
    })
}

/// Serialize a canonical [`SecurityDecisionRecord`] into FedRAMP CR26 JSON.
pub fn export_fedramp_sdr_json(sdr: &SecurityDecisionRecord) -> Result<Value, ComplianceError> {
    serde_json::to_value(sdr)
        .map_err(|e| ComplianceError::InvalidData(format!("failed to serialize SDR JSON: {e}")))
}

/// Synthetic demonstration bundle for FedRAMP CR26.v33 `20x Class A`.
/// Contains synthetic rules and example URLs only; zero real vendor data.
pub struct SyntheticCr26Fixture {
    pub manifest: RulesetManifest,
    pub profile_bytes: Vec<u8>,
    pub ruleset_schema_bytes: Vec<u8>,
}

pub fn synthetic_cr26_20x_class_a_fixture() -> SyntheticCr26Fixture {
    let profile = Cr26ProfileJson {
        baseline: FEDRAMP_CR26_BASELINE.to_string(),
        version: FEDRAMP_CR26_VERSION.to_string(),
        profile: FEDRAMP_CR26_PROFILE_20X_CLASS_A.to_string(),
        certification_type: "20x".to_string(),
        class: "Class A".to_string(),
        rules: vec![
            RuleSpec {
                rule_id: "CR26-IAM-01".to_string(),
                title: "Phishing-Resistant MFA".to_string(),
                statement: "All interactive operator access MUST require phishing-resistant WebAuthn/FIDO2 MFA.".to_string(),
                force: RuleForce::Must,
                category: "IAM".to_string(),
            },
            RuleSpec {
                rule_id: "CR26-CRY-01".to_string(),
                title: "FIPS-Validated & PQC-Ready Transport".to_string(),
                statement: "Data in transit MUST use TLS 1.3 or PQC-hybrid COSE envelopes with verified key pinning.".to_string(),
                force: RuleForce::Must,
                category: "Cryptography".to_string(),
            },
            RuleSpec {
                rule_id: "CR26-LOG-01".to_string(),
                title: "Tamper-Evident Audit Trail".to_string(),
                statement: "Security-relevant decisions and submissions SHOULD be linked to immutable SHA-256 manifests.".to_string(),
                force: RuleForce::Should,
                category: "Logging".to_string(),
            },
            RuleSpec {
                rule_id: "CR26-WEB-01".to_string(),
                title: "Machine-Readable Public JSON Headers".to_string(),
                statement: "Published machine-readable compliance JSON MAY be mirrored over HTTPS with CORS and nosniff.".to_string(),
                force: RuleForce::May,
                category: "Publication".to_string(),
            },
        ],
    };

    let profile_bytes = serde_json::to_vec_pretty(&profile).expect("synthetic CR26 profile JSON");
    let ruleset_schema_bytes =
        serde_json::to_vec_pretty(&fedramp_cr26_ruleset_schema()).expect("CR26 ruleset schema JSON");

    let manifest = RulesetManifest {
        baseline: FEDRAMP_CR26_BASELINE.to_string(),
        version: FEDRAMP_CR26_VERSION.to_string(),
        profile: FEDRAMP_CR26_PROFILE_20X_CLASS_A.to_string(),
        certification_type: "20x".to_string(),
        class: "Class A".to_string(),
        source_url: "https://example.invalid/fedramp/cr26/v33/20x-class-a.json".to_string(),
        manifest_url: "https://example.invalid/fedramp/cr26/v33/manifest.json".to_string(),
        profile_sha256: sha256_hex(&profile_bytes),
        schema_url: "https://fedramp.gov/schemas/cr26/v33/profile-ruleset.schema.json".to_string(),
        schema_sha256: sha256_hex(&ruleset_schema_bytes),
    };

    SyntheticCr26Fixture {
        manifest,
        profile_bytes,
        ruleset_schema_bytes,
    }
}

/// Synthetic updated ruleset (`CR26.v34`) demonstrating rule addition, removal,
/// statement revision, and force escalation for diff / SDR-impact testing.
pub fn synthetic_cr26_v34_updated_fixture() -> SyntheticCr26Fixture {
    let profile = Cr26ProfileJson {
        baseline: FEDRAMP_CR26_BASELINE.to_string(),
        version: "CR26.v34".to_string(),
        profile: FEDRAMP_CR26_PROFILE_20X_CLASS_A.to_string(),
        certification_type: "20x".to_string(),
        class: "Class A".to_string(),
        rules: vec![
            RuleSpec {
                rule_id: "CR26-IAM-01".to_string(),
                title: "Phishing-Resistant MFA".to_string(),
                statement: "All interactive operator and API break-glass access MUST require phishing-resistant WebAuthn/FIDO2 MFA.".to_string(),
                force: RuleForce::Must,
                category: "IAM".to_string(),
            },
            RuleSpec {
                rule_id: "CR26-CRY-01".to_string(),
                title: "FIPS-Validated & PQC-Ready Transport".to_string(),
                statement: "Data in transit MUST use TLS 1.3 or PQC-hybrid COSE envelopes with verified key pinning.".to_string(),
                force: RuleForce::Must,
                category: "Cryptography".to_string(),
            },
            RuleSpec {
                rule_id: "CR26-LOG-01".to_string(),
                title: "Tamper-Evident Audit Trail".to_string(),
                statement: "Security-relevant decisions and submissions SHOULD be linked to immutable SHA-256 manifests.".to_string(),
                force: RuleForce::Must, // Escalated SHOULD -> MUST
                category: "Logging".to_string(),
            },
            // CR26-WEB-01 removed; CR26-SBOM-01 added.
            RuleSpec {
                rule_id: "CR26-SBOM-01".to_string(),
                title: "Machine-Readable CBOM / SBOM".to_string(),
                statement: "Releases MUST publish a CycloneDX SBOM and cryptographic bill of materials.".to_string(),
                force: RuleForce::Must,
                category: "SupplyChain".to_string(),
            },
        ],
    };

    let profile_bytes = serde_json::to_vec_pretty(&profile).expect("synthetic CR26 v34 JSON");
    let ruleset_schema_bytes =
        serde_json::to_vec_pretty(&fedramp_cr26_ruleset_schema()).expect("CR26 ruleset schema JSON");

    let manifest = RulesetManifest {
        baseline: FEDRAMP_CR26_BASELINE.to_string(),
        version: "CR26.v34".to_string(),
        profile: FEDRAMP_CR26_PROFILE_20X_CLASS_A.to_string(),
        certification_type: "20x".to_string(),
        class: "Class A".to_string(),
        source_url: "https://example.invalid/fedramp/cr26/v34/20x-class-a.json".to_string(),
        manifest_url: "https://example.invalid/fedramp/cr26/v34/manifest.json".to_string(),
        profile_sha256: sha256_hex(&profile_bytes),
        schema_url: "https://fedramp.gov/schemas/cr26/v33/profile-ruleset.schema.json".to_string(),
        schema_sha256: sha256_hex(&ruleset_schema_bytes),
    };

    SyntheticCr26Fixture {
        manifest,
        profile_bytes,
        ruleset_schema_bytes,
    }
}
