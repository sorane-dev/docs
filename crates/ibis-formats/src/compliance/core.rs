// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Generic versioned-ruleset compliance core (#645).
//!
//! This layer is intentionally regime-agnostic so it can be reused across
//! FedRAMP CR26, Japanese ISMAP / FISC / e-Gov procedures, ISO/IEC 27001, and
//! EU CRA without duplicating ruleset provenance, Security Decision Record
//! (SDR) skeleton generation, ruleset diffing, two-layer validation,
//! deterministic Markdown rendering, evidence bundle manifests, or
//! `soraneSend` submission/receipt bindings.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::schema::{SchemaValidationReport, validate_json_schema};

/// Canonical schema identifier for evidence bundle manifests.
pub const EVIDENCE_BUNDLE_SCHEMA: &str = "sorane.compliance.evidence_bundle.v1";

/// Canonical `soraneSend` payload kind for compliance submission bindings.
pub const SORANESEND_COMPLIANCE_CONTENT_TYPE: &str = "sorane.send.compliance_submission.v1";

/// Canonical schema identifier for compliance receipt / verification records.
pub const COMPLIANCE_RECEIPT_SCHEMA: &str = "sorane.send.compliance_receipt.v1";

/// Errors returned by compliance ruleset import and bundle verification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComplianceError {
    /// Manifest SHA-256 did not match the actual bytes of an artifact (fail-closed).
    HashMismatch {
        artifact: String,
        expected: String,
        actual: String,
    },
    /// Invalid JSON payload.
    InvalidJson {
        artifact: String,
        message: String,
    },
    /// Ruleset JSON failed its published JSON Schema.
    RulesetSchemaInvalid {
        violations: Vec<String>,
    },
    /// Domain or structural validation error.
    InvalidData(String),
}

impl std::fmt::Display for ComplianceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HashMismatch {
                artifact,
                expected,
                actual,
            } => write!(
                f,
                "SHA-256 mismatch for {artifact}: manifest expected {expected}, computed {actual}"
            ),
            Self::InvalidJson { artifact, message } => {
                write!(f, "invalid JSON for {artifact}: {message}")
            }
            Self::RulesetSchemaInvalid { violations } => {
                write!(f, "ruleset JSON failed schema validation: {}", violations.join("; "))
            }
            Self::InvalidData(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for ComplianceError {}

/// Compute lowercase hex SHA-256 of arbitrary bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Fail-closed SHA-256 check against a manifest-declared hex digest.
pub fn verify_sha256(artifact: &str, bytes: &[u8], expected_hex: &str) -> Result<String, ComplianceError> {
    let actual = sha256_hex(bytes);
    let expected_norm = expected_hex.trim().to_ascii_lowercase();
    if actual != expected_norm {
        return Err(ComplianceError::HashMismatch {
            artifact: artifact.to_string(),
            expected: expected_norm,
            actual,
        });
    }
    Ok(actual)
}

/// Deterministically serialize a value with recursively sorted JSON object keys.
pub fn canonical_json_bytes<T: Serialize>(value: &T) -> Result<Vec<u8>, ComplianceError> {
    let raw = serde_json::to_value(value)
        .map_err(|e| ComplianceError::InvalidData(format!("failed to serialize JSON: {e}")))?;
    let sorted = sort_json_value(raw);
    serde_json::to_vec(&sorted)
        .map_err(|e| ComplianceError::InvalidData(format!("failed to encode canonical JSON: {e}")))
}

/// Compute SHA-256 of a value's canonical JSON encoding.
pub fn canonical_json_sha256<T: Serialize>(value: &T) -> Result<String, ComplianceError> {
    Ok(sha256_hex(&canonical_json_bytes(value)?))
}

fn sort_json_value(v: Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut ordered: BTreeMap<String, Value> = BTreeMap::new();
            for (k, val) in map {
                ordered.insert(k, sort_json_value(val));
            }
            let mut out = serde_json::Map::new();
            for (k, val) in ordered {
                out.insert(k, val);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sort_json_value).collect()),
        other => other,
    }
}

/// Published manifest pinning the ruleset profile JSON and its schema SHA-256.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulesetManifest {
    pub baseline: String,
    pub version: String,
    pub profile: String,
    pub certification_type: String,
    pub class: String,
    pub source_url: String,
    pub manifest_url: String,
    pub profile_sha256: String,
    pub schema_url: String,
    pub schema_sha256: String,
}

/// Recorded provenance of an imported, hash-verified ruleset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulesetProvenance {
    pub baseline: String,
    pub version: String,
    pub profile: String,
    pub certification_type: String,
    pub class: String,
    pub source_url: String,
    pub manifest_url: String,
    pub profile_sha256: String,
    pub schema_url: String,
    pub schema_sha256: String,
    pub fetched_at: String,
}

/// Normative force of a requirement rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RuleForce {
    Must,
    MustNot,
    Should,
    ShouldNot,
    May,
}

impl RuleForce {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Must => "MUST",
            Self::MustNot => "MUST_NOT",
            Self::Should => "SHOULD",
            Self::ShouldNot => "SHOULD_NOT",
            Self::May => "MAY",
        }
    }

    pub fn is_mandatory(self) -> bool {
        matches!(self, Self::Must | Self::MustNot)
    }
}

/// A single normative rule inside an applicable profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleSpec {
    pub rule_id: String,
    pub title: String,
    pub statement: String,
    pub force: RuleForce,
    #[serde(default)]
    pub category: String,
}

/// Hash-verified, schema-validated ruleset ready for SDR generation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedRuleset {
    pub provenance: RulesetProvenance,
    pub rules: Vec<RuleSpec>,
}

/// Implementation status for a single rule in a Security Decision Record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImplementationStatus {
    NotStarted,
    Implemented,
    PartiallyImplemented,
    NotApplicable,
    Planned,
}

impl ImplementationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotStarted => "not_started",
            Self::Implemented => "implemented",
            Self::PartiallyImplemented => "partially_implemented",
            Self::NotApplicable => "not_applicable",
            Self::Planned => "planned",
        }
    }
}

/// SDR-level metadata pinning the exact ruleset version and hashes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SdrMetadata {
    pub sdr_version: String,
    pub updated_at: String,
    pub updated_by: String,
    pub baseline: String,
    pub ruleset_version: String,
    pub profile: String,
    pub certification_type: String,
    pub class: String,
    pub source_url: String,
    pub manifest_url: String,
    pub ruleset_sha256: String,
    pub schema_url: String,
    pub schema_sha256: String,
}

/// Decision entry for one applicable rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleDecision {
    pub rule_id: String,
    pub statement: String,
    pub force: RuleForce,
    pub implementation_status: ImplementationStatus,
    pub implementation_notes: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unimplemented_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub customer_risk: Option<String>,
    pub evidence_uris: Vec<String>,
    pub updated_at: String,
    pub updated_by: String,
}

/// Canonical machine-readable Security Decision Record (source of truth).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityDecisionRecord {
    pub schema: String,
    pub metadata: SdrMetadata,
    pub decisions: Vec<RuleDecision>,
}

/// High-level package overview paired with the SDR.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewDocument {
    pub system_name: String,
    pub system_id: String,
    pub summary: String,
    pub contact_uri: String,
}

/// Generate an SDR skeleton from a hash-verified ruleset.
pub fn generate_sdr_skeleton(
    ruleset: &VerifiedRuleset,
    sdr_version: &str,
    updated_at: &str,
    updated_by: &str,
    sdr_schema_id: &str,
) -> SecurityDecisionRecord {
    let p = &ruleset.provenance;
    let decisions = ruleset
        .rules
        .iter()
        .map(|r| RuleDecision {
            rule_id: r.rule_id.clone(),
            statement: r.statement.clone(),
            force: r.force,
            implementation_status: ImplementationStatus::NotStarted,
            implementation_notes: String::new(),
            unimplemented_reason: None,
            customer_risk: None,
            evidence_uris: Vec::new(),
            updated_at: updated_at.to_string(),
            updated_by: updated_by.to_string(),
        })
        .collect();

    SecurityDecisionRecord {
        schema: sdr_schema_id.to_string(),
        metadata: SdrMetadata {
            sdr_version: sdr_version.to_string(),
            updated_at: updated_at.to_string(),
            updated_by: updated_by.to_string(),
            baseline: p.baseline.clone(),
            ruleset_version: p.version.clone(),
            profile: p.profile.clone(),
            certification_type: p.certification_type.clone(),
            class: p.class.clone(),
            source_url: p.source_url.clone(),
            manifest_url: p.manifest_url.clone(),
            ruleset_sha256: p.profile_sha256.clone(),
            schema_url: p.schema_url.clone(),
            schema_sha256: p.schema_sha256.clone(),
        },
        decisions,
    }
}

/// Change in a rule's normative statement between two ruleset revisions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleStatementChange {
    pub rule_id: String,
    pub before: String,
    pub after: String,
}

/// Change in a rule's normative force between two ruleset revisions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleForceChange {
    pub rule_id: String,
    pub before: RuleForce,
    pub after: RuleForce,
}

/// Diff between an older and newer version of a ruleset.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulesetDiff {
    pub from_version: String,
    pub to_version: String,
    pub added: Vec<RuleSpec>,
    pub removed: Vec<RuleSpec>,
    pub statement_changed: Vec<RuleStatementChange>,
    pub force_changed: Vec<RuleForceChange>,
}

/// Compare two verified rulesets and return deterministic rule-level differences.
pub fn diff_rulesets(old: &VerifiedRuleset, new: &VerifiedRuleset) -> RulesetDiff {
    let old_map: BTreeMap<&str, &RuleSpec> = old.rules.iter().map(|r| (r.rule_id.as_str(), r)).collect();
    let new_map: BTreeMap<&str, &RuleSpec> = new.rules.iter().map(|r| (r.rule_id.as_str(), r)).collect();

    let mut diff = RulesetDiff {
        from_version: old.provenance.version.clone(),
        to_version: new.provenance.version.clone(),
        ..Default::default()
    };

    for (id, new_rule) in &new_map {
        match old_map.get(id) {
            None => diff.added.push((*new_rule).clone()),
            Some(old_rule) => {
                if old_rule.statement != new_rule.statement {
                    diff.statement_changed.push(RuleStatementChange {
                        rule_id: (*id).to_string(),
                        before: old_rule.statement.clone(),
                        after: new_rule.statement.clone(),
                    });
                }
                if old_rule.force != new_rule.force {
                    diff.force_changed.push(RuleForceChange {
                        rule_id: (*id).to_string(),
                        before: old_rule.force,
                        after: new_rule.force,
                    });
                }
            }
        }
    }

    for (id, old_rule) in &old_map {
        if !new_map.contains_key(id) {
            diff.removed.push((*old_rule).clone());
        }
    }

    diff
}

/// Impact of a ruleset update on an existing SDR.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SdrImpactSummary {
    pub rules_to_add: Vec<String>,
    pub rules_obsoleted: Vec<String>,
    pub rules_requiring_re_review: Vec<String>,
}

/// Assess which existing SDR entries require updates after a ruleset diff.
pub fn assess_sdr_impact(sdr: &SecurityDecisionRecord, diff: &RulesetDiff) -> SdrImpactSummary {
    let existing: BTreeMap<&str, &RuleDecision> =
        sdr.decisions.iter().map(|d| (d.rule_id.as_str(), d)).collect();

    let rules_to_add = diff
        .added
        .iter()
        .filter(|r| !existing.contains_key(r.rule_id.as_str()))
        .map(|r| r.rule_id.clone())
        .collect();

    let rules_obsoleted = diff
        .removed
        .iter()
        .filter(|r| existing.contains_key(r.rule_id.as_str()))
        .map(|r| r.rule_id.clone())
        .collect();

    let mut re_review = Vec::new();
    for ch in &diff.statement_changed {
        if existing.contains_key(ch.rule_id.as_str()) && !re_review.contains(&ch.rule_id) {
            re_review.push(ch.rule_id.clone());
        }
    }
    for ch in &diff.force_changed {
        if existing.contains_key(ch.rule_id.as_str()) && !re_review.contains(&ch.rule_id) {
            re_review.push(ch.rule_id.clone());
        }
    }
    re_review.sort();

    SdrImpactSummary {
        rules_to_add,
        rules_obsoleted,
        rules_requiring_re_review: re_review,
    }
}

/// Distinguishes JSON Schema conformance from rule-level completeness (#645 MVP §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValidationLayer {
    Schema,
    RuleCompleteness,
}

/// Single diagnostic entry with explicit `rule_id` attribution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationFinding {
    pub layer: ValidationLayer,
    pub rule_id: Option<String>,
    pub field: String,
    pub message: String,
}

/// Combined two-layer validation result keeping schema and rule checks distinct.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DualValidationReport {
    pub executed_at: String,
    pub schema_valid: bool,
    pub rule_completeness_valid: bool,
    pub schema_report: SchemaValidationReport,
    pub findings: Vec<ValidationFinding>,
}

impl DualValidationReport {
    pub fn findings_for_rule(&self, rule_id: &str) -> Vec<&ValidationFinding> {
        self.findings
            .iter()
            .filter(|f| f.rule_id.as_deref() == Some(rule_id))
            .collect()
    }
}

/// Run Layer 1 (JSON Schema) and Layer 2 (Rule-level completeness) independently.
pub fn validate_sdr_two_layer(
    sdr: &SecurityDecisionRecord,
    sdr_json: &Value,
    sdr_schema: &Value,
    ruleset: &VerifiedRuleset,
    executed_at: &str,
) -> DualValidationReport {
    let schema_report = validate_json_schema(sdr_schema, sdr_json);
    let mut findings: Vec<ValidationFinding> = schema_report
        .violations
        .iter()
        .map(|v| ValidationFinding {
            layer: ValidationLayer::Schema,
            rule_id: v.rule_id.clone(),
            field: v.path.clone(),
            message: format!("[{}] {}", v.keyword, v.message),
        })
        .collect();

    let mut rule_findings = Vec::new();

    if sdr.metadata.ruleset_sha256 != ruleset.provenance.profile_sha256 {
        rule_findings.push(ValidationFinding {
            layer: ValidationLayer::RuleCompleteness,
            rule_id: None,
            field: "metadata.ruleset_sha256".to_string(),
            message: format!(
                "SDR ruleset_sha256 ({}) does not match verified ruleset ({})",
                sdr.metadata.ruleset_sha256, ruleset.provenance.profile_sha256
            ),
        });
    }

    let decision_map: BTreeMap<&str, &RuleDecision> = sdr
        .decisions
        .iter()
        .map(|d| (d.rule_id.as_str(), d))
        .collect();

    for rule in &ruleset.rules {
        let Some(decision) = decision_map.get(rule.rule_id.as_str()) else {
            rule_findings.push(ValidationFinding {
                layer: ValidationLayer::RuleCompleteness,
                rule_id: Some(rule.rule_id.clone()),
                field: "decisions".to_string(),
                message: "applicable rule from profile is missing in SDR".to_string(),
            });
            continue;
        };

        if decision.force != rule.force {
            rule_findings.push(ValidationFinding {
                layer: ValidationLayer::RuleCompleteness,
                rule_id: Some(rule.rule_id.clone()),
                field: "force".to_string(),
                message: format!(
                    "SDR force ({}) differs from profile rule force ({})",
                    decision.force.as_str(),
                    rule.force.as_str()
                ),
            });
        }

        match decision.implementation_status {
            ImplementationStatus::NotStarted => {
                if rule.force.is_mandatory() {
                    rule_findings.push(ValidationFinding {
                        layer: ValidationLayer::RuleCompleteness,
                        rule_id: Some(rule.rule_id.clone()),
                        field: "implementation_status".to_string(),
                        message: "mandatory rule cannot remain not_started".to_string(),
                    });
                }
            }
            ImplementationStatus::Implemented => {
                if decision.implementation_notes.trim().is_empty() {
                    rule_findings.push(ValidationFinding {
                        layer: ValidationLayer::RuleCompleteness,
                        rule_id: Some(rule.rule_id.clone()),
                        field: "implementation_notes".to_string(),
                        message: "implemented rule requires non-empty implementation_notes".to_string(),
                    });
                }
                if decision.evidence_uris.is_empty() {
                    rule_findings.push(ValidationFinding {
                        layer: ValidationLayer::RuleCompleteness,
                        rule_id: Some(rule.rule_id.clone()),
                        field: "evidence_uris".to_string(),
                        message: "implemented rule requires at least one evidence URI".to_string(),
                    });
                }
            }
            ImplementationStatus::PartiallyImplemented
            | ImplementationStatus::Planned
            | ImplementationStatus::NotApplicable => {
                if decision
                    .unimplemented_reason
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    rule_findings.push(ValidationFinding {
                        layer: ValidationLayer::RuleCompleteness,
                        rule_id: Some(rule.rule_id.clone()),
                        field: "unimplemented_reason".to_string(),
                        message: format!(
                            "status '{}' requires unimplemented_reason",
                            decision.implementation_status.as_str()
                        ),
                    });
                }
                if decision
                    .customer_risk
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    rule_findings.push(ValidationFinding {
                        layer: ValidationLayer::RuleCompleteness,
                        rule_id: Some(rule.rule_id.clone()),
                        field: "customer_risk".to_string(),
                        message: format!(
                            "status '{}' requires customer_risk disclosure",
                            decision.implementation_status.as_str()
                        ),
                    });
                }
                if decision.implementation_status == ImplementationStatus::PartiallyImplemented
                    && decision.implementation_notes.trim().is_empty()
                {
                    rule_findings.push(ValidationFinding {
                        layer: ValidationLayer::RuleCompleteness,
                        rule_id: Some(rule.rule_id.clone()),
                        field: "implementation_notes".to_string(),
                        message: "partially_implemented rule requires implementation_notes".to_string(),
                    });
                }
            }
        }
    }

    let rule_completeness_valid = rule_findings.is_empty();
    findings.extend(rule_findings);

    DualValidationReport {
        executed_at: executed_at.to_string(),
        schema_valid: schema_report.valid,
        rule_completeness_valid,
        schema_report,
        findings,
    }
}

/// Web-publication HTTP header compatibility audit (CR26 published JSON requirements).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebHeaderAudit {
    pub passed: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// Audit HTTP response headers for published machine-readable JSON compliance artifacts.
pub fn audit_web_publication_headers(headers: &[(&str, &str)]) -> WebHeaderAudit {
    let mut normalized: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in headers {
        normalized.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
    }

    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    match normalized.get("content-type") {
        Some(ct) => {
            let media_type = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
            let valid_json_ct = media_type == "application/json"
                || (media_type.starts_with("application/") && media_type.ends_with("+json"));
            if !valid_json_ct {
                errors.push(format!(
                    "Content-Type must be application/json or application/*+json, got '{ct}'"
                ));
            }
        }
        None => errors.push("missing required Content-Type header".to_string()),
    }

    match normalized.get("access-control-allow-origin") {
        Some(acao) if !acao.is_empty() => {}
        _ => errors.push("missing required Access-Control-Allow-Origin (CORS) header".to_string()),
    }

    match normalized.get("x-content-type-options") {
        Some(v) if v.eq_ignore_ascii_case("nosniff") => {}
        Some(v) => errors.push(format!(
            "X-Content-Type-Options must be 'nosniff', got '{v}'"
        )),
        None => errors.push("missing required X-Content-Type-Options: nosniff header".to_string()),
    }

    if !normalized.contains_key("cache-control") && !normalized.contains_key("etag") {
        warnings.push("consider setting Cache-Control or ETag for reproducible polling".to_string());
    }

    WebHeaderAudit {
        passed: errors.is_empty(),
        errors,
        warnings,
    }
}

/// Deterministically render a human-readable Markdown view from the machine-readable SDR.
///
/// The generated Markdown displays the pinned baseline, version, profile,
/// generation timestamp, and SHA-256 digests of the source ruleset, schema,
/// and canonical SDR JSON, and instructs reviewers to edit the machine-readable
/// source rather than patching Markdown directly.
pub fn render_sdr_markdown(
    sdr: &SecurityDecisionRecord,
    overview: &OverviewDocument,
    generated_at: &str,
) -> Result<String, ComplianceError> {
    let sdr_sha256 = canonical_json_sha256(sdr)?;
    let mut out = String::new();
    use std::fmt::Write as _;

    let _ = writeln!(out, "# Security Decision Record — {}", overview.system_name);
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "> Generated from machine-readable SDR (`{}`). Do not hand-edit this Markdown; update the source SDR and regenerate.",
        sdr.metadata.sdr_version
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "## Provenance");
    let _ = writeln!(out);
    let _ = writeln!(out, "| Field | Value |");
    let _ = writeln!(out, "| --- | --- |");
    let _ = writeln!(out, "| System ID | `{}` |", overview.system_id);
    let _ = writeln!(out, "| Baseline | `{}` |", sdr.metadata.baseline);
    let _ = writeln!(out, "| Ruleset Version | `{}` |", sdr.metadata.ruleset_version);
    let _ = writeln!(
        out,
        "| Profile | `{}` ({} / {}) |",
        sdr.metadata.profile, sdr.metadata.certification_type, sdr.metadata.class
    );
    let _ = writeln!(out, "| SDR Version | `{}` |", sdr.metadata.sdr_version);
    let _ = writeln!(out, "| Generated At | `{generated_at}` |");
    let _ = writeln!(out, "| SDR Last Updated | `{}` by `{}` |", sdr.metadata.updated_at, sdr.metadata.updated_by);
    let _ = writeln!(out, "| Source Ruleset SHA-256 | `{}` |", sdr.metadata.ruleset_sha256);
    let _ = writeln!(out, "| Ruleset Schema SHA-256 | `{}` |", sdr.metadata.schema_sha256);
    let _ = writeln!(out, "| Canonical SDR SHA-256 | `{sdr_sha256}` |");
    let _ = writeln!(out, "| Source URL | {} |", sdr.metadata.source_url);
    let _ = writeln!(out, "| Manifest URL | {} |", sdr.metadata.manifest_url);
    let _ = writeln!(out);
    let _ = writeln!(out, "## System Overview");
    let _ = writeln!(out);
    let _ = writeln!(out, "{}", overview.summary);
    let _ = writeln!(out);
    let _ = writeln!(out, "Contact: {}", overview.contact_uri);
    let _ = writeln!(out);

    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    for d in &sdr.decisions {
        *counts.entry(d.implementation_status.as_str()).or_insert(0) += 1;
    }

    let _ = writeln!(out, "## Implementation Summary");
    let _ = writeln!(out);
    let _ = writeln!(out, "| Status | Count |");
    let _ = writeln!(out, "| --- | ---: |");
    for (status, count) in counts {
        let _ = writeln!(out, "| `{status}` | {count} |");
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "## Rule Decisions");
    let _ = writeln!(out);

    for d in &sdr.decisions {
        let _ = writeln!(out, "### {} (`{}` — `{}`)", d.rule_id, d.force.as_str(), d.implementation_status.as_str());
        let _ = writeln!(out);
        let _ = writeln!(out, "- **Statement**: {}", d.statement);
        if !d.implementation_notes.trim().is_empty() {
            let _ = writeln!(out, "- **Implementation**: {}", d.implementation_notes);
        }
        if let Some(reason) = d.unimplemented_reason.as_deref().filter(|s| !s.trim().is_empty()) {
            let _ = writeln!(out, "- **Unimplemented / Deviation Reason**: {reason}");
        }
        if let Some(risk) = d.customer_risk.as_deref().filter(|s| !s.trim().is_empty()) {
            let _ = writeln!(out, "- **Customer Risk**: {risk}");
        }
        if !d.evidence_uris.is_empty() {
            let _ = writeln!(out, "- **Evidence URIs**:");
            for uri in &d.evidence_uris {
                let _ = writeln!(out, "  - {uri}");
            }
        }
        let _ = writeln!(out, "- **Updated**: `{}` by `{}`", d.updated_at, d.updated_by);
        let _ = writeln!(out);
    }

    Ok(out)
}

/// Controls whether evidence artifacts are referenced by URI+hash or embedded in the bundle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EvidenceMode {
    UriReference,
    Embedded,
}

/// Evidence entry recorded in the evidence bundle manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceItem {
    pub uri: String,
    pub fetched_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    pub content_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embedded_base64: Option<String>,
}

/// SHA-256 digests of every core artifact bound by the evidence bundle manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleArtifactHashes {
    pub ruleset_json_sha256: String,
    pub ruleset_schema_sha256: String,
    pub sdr_json_sha256: String,
    pub sdr_schema_sha256: String,
    pub overview_json_sha256: String,
    pub human_readable_markdown_sha256: String,
}

/// Generator tool provenance embedded in the bundle manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolProvenance {
    pub name: String,
    pub version: String,
}

/// Compact validation summary included in the evidence bundle manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleValidationSummary {
    pub executed_at: String,
    pub schema_valid: bool,
    pub rule_completeness_valid: bool,
    pub web_headers_valid: Option<bool>,
    pub finding_count: usize,
    pub findings: Vec<ValidationFinding>,
}

/// Evidence bundle manifest tying ruleset, schemas, SDR, overview, rendered Markdown,
/// evidence pointers/hashes, validation results, and generator version together.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceBundleManifest {
    pub schema: String,
    pub generated_at: String,
    pub ruleset: RulesetProvenance,
    pub sdr_version: String,
    pub sdr_schema_url: String,
    pub artifacts: BundleArtifactHashes,
    pub evidence_mode: EvidenceMode,
    pub evidence_items: Vec<EvidenceItem>,
    pub validation: BundleValidationSummary,
    pub generator_tool: ToolProvenance,
}

/// Inputs for building an [`EvidenceBundleManifest`].
pub struct EvidenceBundleInputs<'a> {
    pub generated_at: &'a str,
    pub ruleset: &'a VerifiedRuleset,
    pub ruleset_json_bytes: &'a [u8],
    pub ruleset_schema_bytes: &'a [u8],
    pub sdr: &'a SecurityDecisionRecord,
    pub sdr_json_bytes: &'a [u8],
    pub sdr_schema_url: &'a str,
    pub sdr_schema_bytes: &'a [u8],
    pub overview_json_bytes: &'a [u8],
    pub human_readable_markdown: &'a str,
    pub evidence_mode: EvidenceMode,
    pub evidence_items: Vec<EvidenceItem>,
    pub validation: &'a DualValidationReport,
    pub web_audit: Option<&'a WebHeaderAudit>,
    pub tool_name: &'a str,
    pub tool_version: &'a str,
}

/// Build an [`EvidenceBundleManifest`] enforcing evidence-mode invariants.
pub fn build_evidence_bundle_manifest(
    inputs: EvidenceBundleInputs<'_>,
) -> Result<EvidenceBundleManifest, ComplianceError> {
    verify_sha256(
        "ruleset_json",
        inputs.ruleset_json_bytes,
        &inputs.ruleset.provenance.profile_sha256,
    )?;
    verify_sha256(
        "ruleset_schema",
        inputs.ruleset_schema_bytes,
        &inputs.ruleset.provenance.schema_sha256,
    )?;

    for item in &inputs.evidence_items {
        match inputs.evidence_mode {
            EvidenceMode::UriReference => {
                if item.embedded_base64.is_some() {
                    return Err(ComplianceError::InvalidData(format!(
                        "evidence item '{}' must not carry embedded_base64 in uri-reference mode",
                        item.uri
                    )));
                }
            }
            EvidenceMode::Embedded => {
                if item.embedded_base64.as_deref().unwrap_or("").is_empty() {
                    return Err(ComplianceError::InvalidData(format!(
                        "evidence item '{}' requires embedded_base64 in embedded mode",
                        item.uri
                    )));
                }
            }
        }
    }

    Ok(EvidenceBundleManifest {
        schema: EVIDENCE_BUNDLE_SCHEMA.to_string(),
        generated_at: inputs.generated_at.to_string(),
        ruleset: inputs.ruleset.provenance.clone(),
        sdr_version: inputs.sdr.metadata.sdr_version.clone(),
        sdr_schema_url: inputs.sdr_schema_url.to_string(),
        artifacts: BundleArtifactHashes {
            ruleset_json_sha256: sha256_hex(inputs.ruleset_json_bytes),
            ruleset_schema_sha256: sha256_hex(inputs.ruleset_schema_bytes),
            sdr_json_sha256: sha256_hex(inputs.sdr_json_bytes),
            sdr_schema_sha256: sha256_hex(inputs.sdr_schema_bytes),
            overview_json_sha256: sha256_hex(inputs.overview_json_bytes),
            human_readable_markdown_sha256: sha256_hex(inputs.human_readable_markdown.as_bytes()),
        },
        evidence_mode: inputs.evidence_mode,
        evidence_items: inputs.evidence_items,
        validation: BundleValidationSummary {
            executed_at: inputs.validation.executed_at.clone(),
            schema_valid: inputs.validation.schema_valid,
            rule_completeness_valid: inputs.validation.rule_completeness_valid,
            web_headers_valid: inputs.web_audit.map(|w| w.passed),
            finding_count: inputs.validation.findings.len(),
            findings: inputs.validation.findings.clone(),
        },
        generator_tool: ToolProvenance {
            name: inputs.tool_name.to_string(),
            version: inputs.tool_version.to_string(),
        },
    })
}

/// Explicit attestation stage separating receipt, validation, and formal submission (#645 MVP §6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComplianceProofStage {
    /// Transport / relay or recipient received the encrypted package bytes.
    Received,
    /// Schema and rule-completeness validation were executed against the pinned ruleset.
    Validated,
    /// Formal submission package was accepted into the target workflow.
    Submitted,
}

/// Binding payload placed inside a `soraneSend` delivery envelope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComplianceSubmissionBinding {
    pub schema: String,
    pub submission_id: String,
    pub bundle_manifest_sha256: String,
    pub ruleset_baseline: String,
    pub ruleset_version: String,
    pub ruleset_profile: String,
    pub ruleset_sha256: String,
    pub schema_url: String,
    pub schema_sha256: String,
    pub validation_executed_at: String,
    pub validation_passed_schema: bool,
    pub validation_passed_rules: bool,
    pub proof_stage: ComplianceProofStage,
    pub created_at: String,
}

/// Construct a [`ComplianceSubmissionBinding`] from a built [`EvidenceBundleManifest`].
pub fn build_submission_binding(
    submission_id: &str,
    manifest: &EvidenceBundleManifest,
    proof_stage: ComplianceProofStage,
    created_at: &str,
) -> Result<ComplianceSubmissionBinding, ComplianceError> {
    let manifest_sha256 = canonical_json_sha256(manifest)?;
    Ok(ComplianceSubmissionBinding {
        schema: SORANESEND_COMPLIANCE_CONTENT_TYPE.to_string(),
        submission_id: submission_id.to_string(),
        bundle_manifest_sha256: manifest_sha256,
        ruleset_baseline: manifest.ruleset.baseline.clone(),
        ruleset_version: manifest.ruleset.version.clone(),
        ruleset_profile: manifest.ruleset.profile.clone(),
        ruleset_sha256: manifest.artifacts.ruleset_json_sha256.clone(),
        schema_url: manifest.sdr_schema_url.clone(),
        schema_sha256: manifest.artifacts.sdr_schema_sha256.clone(),
        validation_executed_at: manifest.validation.executed_at.clone(),
        validation_passed_schema: manifest.validation.schema_valid,
        validation_passed_rules: manifest.validation.rule_completeness_valid,
        proof_stage,
        created_at: created_at.to_string(),
    })
}

/// Receipt / verification record issued after transport or verification, preserving
/// the exact ruleset, schema, validation outcome, and non-conflated [`ComplianceProofStage`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComplianceReceiptRecord {
    pub schema: String,
    pub envelope_id: String,
    pub submission_id: String,
    pub bundle_manifest_sha256: String,
    pub ruleset_baseline: String,
    pub ruleset_version: String,
    pub ruleset_profile: String,
    pub ruleset_sha256: String,
    pub schema_url: String,
    pub schema_sha256: String,
    pub validation_executed_at: String,
    pub validation_passed_schema: bool,
    pub validation_passed_rules: bool,
    pub proof_stage: ComplianceProofStage,
    pub recorded_at: String,
    pub issuer_did: String,
}
