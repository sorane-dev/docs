// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Three-layer compliance validation separating JSON Schema validity,
//! applicable rule policy completeness, and public JSON web compatibility.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::core::{
    DecisionRecord, ImplementationStatus, RuleDecision, RuleForce, RuleSetBinding, RuleSetSnapshot,
};
use crate::fedramp_cr26::{
    CLASS_A_OPTIONAL_KSI_MINIMUM, CLASS_A_REQUIRED_KSIS, FEDRAMP_COMMON_SCHEMA_ID,
    FEDRAMP_CPO_SCHEMA_ID, FEDRAMP_SDR_SCHEMA_ID,
};
use crate::schema::SchemaStore;

/// Validation layer tag keeping schema, rule policy, and HTTP compatibility distinct.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValidationLayer {
    Schema,
    RulePolicy,
    WebCompatibility,
}

/// Single validation issue enriched with rule ID when applicable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationIssue {
    pub layer: ValidationLayer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
    pub path: String,
    pub code: String,
    pub message: String,
}

/// Outcome for an individual validation layer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerResult {
    pub valid: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_sha256: Option<String>,
    pub issues: Vec<ValidationIssue>,
}

/// Full multi-layer validation report with issues grouped by rule ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComplianceValidationReport {
    pub executed_at: String,
    pub ruleset: RuleSetBinding,
    pub schema_validation: LayerResult,
    pub rule_policy_validation: LayerResult,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_compatibility_validation: Option<LayerResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpo_schema_validation: Option<LayerResult>,
    pub issues_by_rule_id: BTreeMap<String, Vec<ValidationIssue>>,
}

impl ComplianceValidationReport {
    pub fn all_valid(&self) -> bool {
        self.schema_validation.valid
            && self.rule_policy_validation.valid
            && self
                .web_compatibility_validation
                .as_ref()
                .is_none_or(|w| w.valid)
            && self
                .cpo_schema_validation
                .as_ref()
                .is_none_or(|c| c.valid)
    }

    pub fn total_issue_count(&self) -> usize {
        self.schema_validation.issues.len()
            + self.rule_policy_validation.issues.len()
            + self
                .web_compatibility_validation
                .as_ref()
                .map_or(0, |w| w.issues.len())
            + self
                .cpo_schema_validation
                .as_ref()
                .map_or(0, |c| c.issues.len())
    }
}

pub(crate) fn is_blank(opt: Option<&str>) -> bool {
    opt.is_none_or(|s| s.trim().is_empty())
}

pub(crate) fn is_resolvable_http_uri(uri: &str) -> bool {
    Url::parse(uri).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
}

pub(crate) fn group_issues_by_rule_id<'a>(
    issues: impl Iterator<Item = &'a ValidationIssue>,
) -> BTreeMap<String, Vec<ValidationIssue>> {
    let mut grouped: BTreeMap<String, Vec<ValidationIssue>> = BTreeMap::new();
    for issue in issues {
        if let Some(id) = &issue.rule_id {
            grouped.entry(id.clone()).or_default().push(issue.clone());
        }
    }
    grouped
}

pub(crate) fn item_id_from_array_path(
    doc: &Value,
    instance_path: &str,
    array_key: &str,
    id_field: &str,
) -> Option<String> {
    let rest = instance_path.strip_prefix('/')?.strip_prefix(array_key)?.strip_prefix('/')?;
    let idx: usize = rest.split('/').next()?.parse().ok()?;
    doc.get(array_key)
        .and_then(Value::as_array)
        .and_then(|arr| arr.get(idx))
        .and_then(|item| item.get(id_field))
        .and_then(Value::as_str)
        .map(str::to_string)
}

pub(crate) fn validate_schema_layer(
    store: &SchemaStore,
    schema_id: String,
    schema_sha256: String,
    doc: &Value,
    map_rule_id: impl Fn(&str) -> Option<String>,
) -> LayerResult {
    let issues: Vec<ValidationIssue> = store
        .validate(&schema_id, doc)
        .into_iter()
        .map(|err| ValidationIssue {
            layer: ValidationLayer::Schema,
            rule_id: map_rule_id(&err.instance_path),
            path: err.instance_path,
            code: err.keyword,
            message: err.message,
        })
        .collect();
    LayerResult {
        valid: issues.is_empty(),
        schema_url: Some(schema_id),
        schema_sha256: Some(schema_sha256),
        issues,
    }
}

/// Validate a FedRAMP SDR JSON document and its originating [`DecisionRecord`]
/// across all three layers:
/// 1. Official FedRAMP JSON Schema (with rule ID attribution from array indices)
/// 2. Applicable CR26 rule policy requirements (e.g. `SDR-CSO-MTD`, `SDR-CSO-FRR`,
///    `FRC-CLA-KSI`, `SDR-CSX-KSI`)
/// 3. Optional public JSON HTTP header checks (`FRC-CSO-JSN`)
#[allow(clippy::too_many_arguments)]
pub fn validate_fedramp_sdr(
    snapshot: &RuleSetSnapshot,
    record: &DecisionRecord,
    sdr_json: &Value,
    sdr_schema_bytes: &[u8],
    common_schema_bytes: &[u8],
    web_headers: Option<&BTreeMap<String, String>>,
    executed_at: &str,
) -> ComplianceValidationReport {
    let mut store = SchemaStore::new();
    let _ = store.register_bytes(FEDRAMP_COMMON_SCHEMA_ID, common_schema_bytes);
    let (sdr_schema_id, sdr_schema_sha256) = store
        .register_bytes(FEDRAMP_SDR_SCHEMA_ID, sdr_schema_bytes)
        .unwrap_or_else(|_| (FEDRAMP_SDR_SCHEMA_ID.to_string(), String::new()));

    let schema_validation =
        validate_schema_layer(&store, sdr_schema_id, sdr_schema_sha256, sdr_json, |path| {
            rule_id_from_sdr_path(sdr_json, path)
        });

    let policy_issues = validate_fedramp_rule_policy(snapshot, record, sdr_json);
    let rule_policy_validation = LayerResult {
        valid: policy_issues.is_empty(),
        schema_url: None,
        schema_sha256: None,
        issues: policy_issues,
    };

    let web_compatibility_validation = web_headers.map(validate_web_json_headers);
    let issues_by_rule_id = group_issues_by_rule_id(
        schema_validation
            .issues
            .iter()
            .chain(rule_policy_validation.issues.iter())
            .chain(
                web_compatibility_validation
                    .iter()
                    .flat_map(|w| w.issues.iter()),
            ),
    );

    ComplianceValidationReport {
        executed_at: executed_at.to_string(),
        ruleset: snapshot.binding.clone(),
        schema_validation,
        rule_policy_validation,
        web_compatibility_validation,
        cpo_schema_validation: None,
        issues_by_rule_id,
    }
}

/// Validate a FedRAMP Certification Package Overview JSON document against the
/// official CPO schema plus `CPO-CSO-MTD` rule checks.
pub fn validate_fedramp_cpo(
    cpo_json: &Value,
    cpo_schema_bytes: &[u8],
    common_schema_bytes: &[u8],
) -> LayerResult {
    let mut store = SchemaStore::new();
    let _ = store.register_bytes(FEDRAMP_COMMON_SCHEMA_ID, common_schema_bytes);
    let (cpo_schema_id, cpo_schema_sha256) = store
        .register_bytes(FEDRAMP_CPO_SCHEMA_ID, cpo_schema_bytes)
        .unwrap_or_else(|_| (FEDRAMP_CPO_SCHEMA_ID.to_string(), String::new()));

    let mut layer =
        validate_schema_layer(&store, cpo_schema_id, cpo_schema_sha256, cpo_json, |_| {
            Some("CPO-CSO-OVR".to_string())
        });

    if cpo_json
        .get("contactInformation")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty)
    {
        layer.issues.push(ValidationIssue {
            layer: ValidationLayer::RulePolicy,
            rule_id: Some("CPO-CSO-MTD".to_string()),
            path: "/contactInformation".to_string(),
            code: "missing_responsible_official".to_string(),
            message: "At least one contact entry is required by CPO-CSO-MTD".to_string(),
        });
        layer.valid = false;
    }

    layer
}

/// Check HTTP response headers required for public JSON data per `FRC-CSO-JSN`.
pub fn validate_web_json_headers(headers: &BTreeMap<String, String>) -> LayerResult {
    let normalized: BTreeMap<String, &str> = headers
        .iter()
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim()))
        .collect();
    let mut issues = Vec::new();
    let mut push_web = |path: &str, code: &str, message: String| {
        issues.push(ValidationIssue {
            layer: ValidationLayer::WebCompatibility,
            rule_id: Some("FRC-CSO-JSN".to_string()),
            path: path.to_string(),
            code: code.to_string(),
            message,
        });
    };

    match normalized.get("content-type") {
        Some(ct) if ct.to_ascii_lowercase().starts_with("application/json") => {}
        Some(ct) => push_web(
            "header:Content-Type",
            "invalid_content_type",
            format!("Content-Type must start with 'application/json', got '{ct}'"),
        ),
        None => push_web(
            "header:Content-Type",
            "missing_content_type",
            "Missing Content-Type: application/json header".to_string(),
        ),
    }

    match normalized.get("x-content-type-options") {
        Some(v) if v.eq_ignore_ascii_case("nosniff") => {}
        Some(v) => push_web(
            "header:X-Content-Type-Options",
            "invalid_nosniff",
            format!("X-Content-Type-Options must be 'nosniff', got '{v}'"),
        ),
        None => push_web(
            "header:X-Content-Type-Options",
            "missing_nosniff",
            "Missing X-Content-Type-Options: nosniff header".to_string(),
        ),
    }

    if normalized
        .get("access-control-allow-origin")
        .is_none_or(|v| v.is_empty())
    {
        push_web(
            "header:Access-Control-Allow-Origin",
            "missing_cors",
            "Missing Access-Control-Allow-Origin header for cross-origin JSON access".to_string(),
        );
    }

    LayerResult {
        valid: issues.is_empty(),
        schema_url: None,
        schema_sha256: None,
        issues,
    }
}

pub(crate) fn push_policy(
    issues: &mut Vec<ValidationIssue>,
    rule_id: &str,
    path: String,
    code: &str,
    message: impl Into<String>,
) {
    issues.push(ValidationIssue {
        layer: ValidationLayer::RulePolicy,
        rule_id: Some(rule_id.to_string()),
        path,
        code: code.to_string(),
        message: message.into(),
    });
}

fn validate_fedramp_rule_policy(
    snapshot: &RuleSetSnapshot,
    record: &DecisionRecord,
    sdr_json: &Value,
) -> Vec<ValidationIssue> {
    let mut issues = Vec::new();

    // SDR-CSO-MTD: metadata is optional in JSON Schema but mandatory by rule.
    match sdr_json.get("metadata").and_then(Value::as_object) {
        None => push_policy(
            &mut issues,
            "SDR-CSO-MTD",
            "/metadata".to_string(),
            "missing_metadata",
            "SDR-CSO-MTD requires metadata (version, lastUpdated, updateSource) even though it is optional in JSON Schema",
        ),
        Some(meta) => {
            for field in ["version", "lastUpdated", "updateSource"] {
                if is_blank(meta.get(field).and_then(Value::as_str)) {
                    push_policy(
                        &mut issues,
                        "SDR-CSO-MTD",
                        format!("/metadata/{field}"),
                        "missing_metadata_field",
                        format!("SDR-CSO-MTD requires non-empty metadata.{field}"),
                    );
                }
            }
        }
    }

    let decisions_by_id: BTreeMap<&str, &RuleDecision> = record
        .decisions
        .iter()
        .map(|d| (d.rule_id.as_str(), d))
        .collect();

    // Every MUST FRR rule and every MUST CTL control (Rev5 profiles) must be addressed.
    for rule in &snapshot.rules {
        if rule.force == RuleForce::Must
            && matches!(rule.category.as_str(), "FRR" | "CTL")
            && !decisions_by_id.contains_key(rule.rule_id.as_str())
        {
            let (path, code, label) = if rule.category == "CTL" {
                ("/securityControls", "missing_required_control", "control")
            } else {
                ("/fedRampRequirements", "missing_required_rule", "rule")
            };
            push_policy(
                &mut issues,
                &rule.rule_id,
                path.to_string(),
                code,
                format!(
                    "Applicable MUST {label} '{}' ({}) is missing from the decision record",
                    rule.rule_id, rule.name
                ),
            );
        }
    }

    // Check per-rule completeness requirements (SDR-CSO-FRR & SDR-CSX-KSI).
    for decision in &record.decisions {
        let section = match decision.category.as_str() {
            "KSI" => "keySecurityIndicators",
            "CTL" => "securityControls",
            _ => "fedRampRequirements",
        };
        let base_path = format!("/{section}/{}", decision.rule_id);

        if matches!(
            decision.implementation_status,
            ImplementationStatus::Implemented | ImplementationStatus::PartiallyImplemented
        ) && decision.implementation_explanation.trim().is_empty()
        {
            push_policy(
                &mut issues,
                &decision.rule_id,
                format!("{base_path}/implementation_explanation"),
                "missing_implementation_explanation",
                "Implemented or partially implemented rule requires an implementation explanation (SDR-CSO-FRR)",
            );
        }

        if matches!(
            decision.implementation_status,
            ImplementationStatus::NotImplemented | ImplementationStatus::PartiallyImplemented
        ) {
            if is_blank(decision.not_implemented_reason.as_deref()) {
                push_policy(
                    &mut issues,
                    &decision.rule_id,
                    format!("{base_path}/not_implemented_reason"),
                    "missing_not_implemented_reason",
                    "Not-implemented or partially implemented rule requires a reason (SDR-CSO-FRR)",
                );
            }
            if is_blank(decision.customer_risk.as_deref()) {
                push_policy(
                    &mut issues,
                    &decision.rule_id,
                    format!("{base_path}/customer_risk"),
                    "missing_customer_risk",
                    "Not-implemented or partially implemented rule requires resulting customer risk (SDR-CSO-FRR)",
                );
            }
        } else if decision.implementation_status == ImplementationStatus::NotApplicable
            && is_blank(decision.not_implemented_reason.as_deref())
        {
            push_policy(
                &mut issues,
                &decision.rule_id,
                format!("{base_path}/not_implemented_reason"),
                "missing_na_rationale",
                "Not-applicable rule requires a rationale",
            );
        }

        // Every referenced evidence item must be a resolvable http/https URI.
        for (idx, ev) in decision.evidence.iter().enumerate() {
            if !is_resolvable_http_uri(&ev.uri) {
                push_policy(
                    &mut issues,
                    &decision.rule_id,
                    format!("{base_path}/evidence/{idx}/uri"),
                    "unresolvable_evidence_uri",
                    format!(
                        "Supporting evidence URI '{}' must be a fully resolvable http(s) URI (SDR-CSO-FRR)",
                        ev.uri
                    ),
                );
            }
        }

        // SDR-CSX-KSI: addressed KSIs must include validation, assessment, and evidence.
        if decision.category == "KSI" {
            if decision.validation_statements.is_empty() {
                push_policy(
                    &mut issues,
                    &decision.rule_id,
                    format!("{base_path}/validation_statements"),
                    "missing_ksi_validation",
                    "SDR-CSX-KSI requires a validation statement for each addressed KSI",
                );
            }
            if decision.assessment_statements.is_empty() {
                push_policy(
                    &mut issues,
                    &decision.rule_id,
                    format!("{base_path}/assessment_statements"),
                    "missing_ksi_assessment",
                    "SDR-CSX-KSI requires an assessment/verification statement for each addressed KSI",
                );
            }
            if decision.evidence.is_empty() {
                push_policy(
                    &mut issues,
                    &decision.rule_id,
                    format!("{base_path}/evidence"),
                    "missing_ksi_evidence",
                    "SDR-CSX-KSI requires supporting evidence for each addressed KSI",
                );
            }
        }
    }

    // FRC-CLA-KSI: 20x Class A requires the 3 mandatory KSIs plus at least 5 optional KSIs.
    if snapshot.binding.profile == "20x-a" {
        let required_set: BTreeSet<&str> = CLASS_A_REQUIRED_KSIS.into_iter().collect();
        for req_ksi in &CLASS_A_REQUIRED_KSIS {
            if !decisions_by_id.contains_key(req_ksi) {
                push_policy(
                    &mut issues,
                    req_ksi,
                    "/keySecurityIndicators".to_string(),
                    "missing_required_class_a_ksi",
                    format!(
                        "FRC-CLA-KSI requires Class A KSI '{req_ksi}' in the Security Decision Record"
                    ),
                );
            }
        }

        let optional_count = record
            .decisions
            .iter()
            .filter(|d| d.category == "KSI" && !required_set.contains(d.rule_id.as_str()))
            .count();
        if optional_count < CLASS_A_OPTIONAL_KSI_MINIMUM {
            push_policy(
                &mut issues,
                "FRC-CLA-KSI",
                "/keySecurityIndicators".to_string(),
                "insufficient_optional_ksis",
                format!(
                    "FRC-CLA-KSI requires at least {CLASS_A_OPTIONAL_KSI_MINIMUM} optional KSIs in addition to the 3 required KSIs, found {optional_count}"
                ),
            );
        }
    }

    issues
}

/// Extract the `frrID`, `ksiId`, or `controlId` corresponding to a JSON Schema error's
/// `instance_path` so failures are reported per rule ID.
fn rule_id_from_sdr_path(sdr_json: &Value, instance_path: &str) -> Option<String> {
    if let Some(id) =
        item_id_from_array_path(sdr_json, instance_path, "fedRampRequirements", "frrID")
    {
        return Some(id);
    }
    if let Some(id) =
        item_id_from_array_path(sdr_json, instance_path, "keySecurityIndicators", "ksiId")
    {
        return Some(id);
    }
    if let Some(id) =
        item_id_from_array_path(sdr_json, instance_path, "securityControls", "controlId")
    {
        return Some(id);
    }
    if instance_path.starts_with("/metadata") {
        return Some("SDR-CSO-MTD".to_string());
    }
    None
}
