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

    let raw_schema_errors = store.validate(&sdr_schema_id, sdr_json);
    let schema_issues: Vec<ValidationIssue> = raw_schema_errors
        .into_iter()
        .map(|err| {
            let rule_id = rule_id_from_sdr_path(sdr_json, &err.instance_path);
            ValidationIssue {
                layer: ValidationLayer::Schema,
                rule_id,
                path: err.instance_path,
                code: err.keyword,
                message: err.message,
            }
        })
        .collect();

    let schema_validation = LayerResult {
        valid: schema_issues.is_empty(),
        schema_url: Some(sdr_schema_id),
        schema_sha256: Some(sdr_schema_sha256),
        issues: schema_issues,
    };

    let policy_issues = validate_fedramp_rule_policy(snapshot, record, sdr_json);
    let rule_policy_validation = LayerResult {
        valid: policy_issues.is_empty(),
        schema_url: None,
        schema_sha256: None,
        issues: policy_issues,
    };

    let web_compatibility_validation = web_headers.map(validate_web_json_headers);

    let mut issues_by_rule_id: BTreeMap<String, Vec<ValidationIssue>> = BTreeMap::new();
    for issue in schema_validation
        .issues
        .iter()
        .chain(rule_policy_validation.issues.iter())
        .chain(
            web_compatibility_validation
                .iter()
                .flat_map(|w| w.issues.iter()),
        )
    {
        if let Some(id) = &issue.rule_id {
            issues_by_rule_id
                .entry(id.clone())
                .or_default()
                .push(issue.clone());
        }
    }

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

    let mut issues: Vec<ValidationIssue> = store
        .validate(&cpo_schema_id, cpo_json)
        .into_iter()
        .map(|err| ValidationIssue {
            layer: ValidationLayer::Schema,
            rule_id: Some("CPO-CSO-OVR".to_string()),
            path: err.instance_path,
            code: err.keyword,
            message: err.message,
        })
        .collect();

    if cpo_json
        .get("contactInformation")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty)
    {
        issues.push(ValidationIssue {
            layer: ValidationLayer::RulePolicy,
            rule_id: Some("CPO-CSO-MTD".to_string()),
            path: "/contactInformation".to_string(),
            code: "missing_responsible_official".to_string(),
            message: "At least one contact entry is required by CPO-CSO-MTD".to_string(),
        });
    }

    LayerResult {
        valid: issues.is_empty(),
        schema_url: Some(cpo_schema_id),
        schema_sha256: Some(cpo_schema_sha256),
        issues,
    }
}

/// Check HTTP response headers required for public JSON data per `FRC-CSO-JSN`.
pub fn validate_web_json_headers(headers: &BTreeMap<String, String>) -> LayerResult {
    let normalized: BTreeMap<String, &str> = headers
        .iter()
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim()))
        .collect();
    let mut issues = Vec::new();

    match normalized.get("content-type") {
        Some(ct) if ct.to_ascii_lowercase().starts_with("application/json") => {}
        Some(ct) => issues.push(ValidationIssue {
            layer: ValidationLayer::WebCompatibility,
            rule_id: Some("FRC-CSO-JSN".to_string()),
            path: "header:Content-Type".to_string(),
            code: "invalid_content_type".to_string(),
            message: format!("Content-Type must start with 'application/json', got '{ct}'"),
        }),
        None => issues.push(ValidationIssue {
            layer: ValidationLayer::WebCompatibility,
            rule_id: Some("FRC-CSO-JSN".to_string()),
            path: "header:Content-Type".to_string(),
            code: "missing_content_type".to_string(),
            message: "Missing Content-Type: application/json header".to_string(),
        }),
    }

    match normalized.get("x-content-type-options") {
        Some(v) if v.eq_ignore_ascii_case("nosniff") => {}
        Some(v) => issues.push(ValidationIssue {
            layer: ValidationLayer::WebCompatibility,
            rule_id: Some("FRC-CSO-JSN".to_string()),
            path: "header:X-Content-Type-Options".to_string(),
            code: "invalid_nosniff".to_string(),
            message: format!("X-Content-Type-Options must be 'nosniff', got '{v}'"),
        }),
        None => issues.push(ValidationIssue {
            layer: ValidationLayer::WebCompatibility,
            rule_id: Some("FRC-CSO-JSN".to_string()),
            path: "header:X-Content-Type-Options".to_string(),
            code: "missing_nosniff".to_string(),
            message: "Missing X-Content-Type-Options: nosniff header".to_string(),
        }),
    }

    match normalized.get("access-control-allow-origin") {
        Some(v) if !v.is_empty() => {}
        _ => issues.push(ValidationIssue {
            layer: ValidationLayer::WebCompatibility,
            rule_id: Some("FRC-CSO-JSN".to_string()),
            path: "header:Access-Control-Allow-Origin".to_string(),
            code: "missing_cors".to_string(),
            message: "Missing Access-Control-Allow-Origin header for cross-origin JSON access"
                .to_string(),
        }),
    }

    LayerResult {
        valid: issues.is_empty(),
        schema_url: None,
        schema_sha256: None,
        issues,
    }
}

fn validate_fedramp_rule_policy(
    snapshot: &RuleSetSnapshot,
    record: &DecisionRecord,
    sdr_json: &Value,
) -> Vec<ValidationIssue> {
    let mut issues = Vec::new();

    // SDR-CSO-MTD: metadata is optional in JSON Schema but mandatory by rule.
    match sdr_json.get("metadata").and_then(Value::as_object) {
        None => issues.push(ValidationIssue {
            layer: ValidationLayer::RulePolicy,
            rule_id: Some("SDR-CSO-MTD".to_string()),
            path: "/metadata".to_string(),
            code: "missing_metadata".to_string(),
            message:
                "SDR-CSO-MTD requires metadata (version, lastUpdated, updateSource) even though it is optional in JSON Schema"
                    .to_string(),
        }),
        Some(meta) => {
            for field in ["version", "lastUpdated", "updateSource"] {
                if meta
                    .get(field)
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
                {
                    issues.push(ValidationIssue {
                        layer: ValidationLayer::RulePolicy,
                        rule_id: Some("SDR-CSO-MTD".to_string()),
                        path: format!("/metadata/{field}"),
                        code: "missing_metadata_field".to_string(),
                        message: format!("SDR-CSO-MTD requires non-empty metadata.{field}"),
                    });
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
            issues.push(ValidationIssue {
                layer: ValidationLayer::RulePolicy,
                rule_id: Some(rule.rule_id.clone()),
                path: path.to_string(),
                code: code.to_string(),
                message: format!(
                    "Applicable MUST {label} '{}' ({}) is missing from the decision record",
                    rule.rule_id, rule.name
                ),
            });
        }
    }

    // Check per-rule completeness requirements (SDR-CSO-FRR & SDR-CSX-KSI).
    for decision in &record.decisions {
        let base_path = if decision.category == "KSI" {
            format!("/keySecurityIndicators/{}", decision.rule_id)
        } else {
            format!("/fedRampRequirements/{}", decision.rule_id)
        };

        match decision.implementation_status {
            ImplementationStatus::Implemented => {
                if decision.implementation_explanation.trim().is_empty() {
                    issues.push(ValidationIssue {
                        layer: ValidationLayer::RulePolicy,
                        rule_id: Some(decision.rule_id.clone()),
                        path: format!("{base_path}/implementation_explanation"),
                        code: "missing_implementation_explanation".to_string(),
                        message: "Implemented rule requires an explanation of how it is implemented (SDR-CSO-FRR)".to_string(),
                    });
                }
            }
            ImplementationStatus::NotImplemented => {
                if decision
                    .not_implemented_reason
                    .as_deref()
                    .is_none_or(|s| s.trim().is_empty())
                {
                    issues.push(ValidationIssue {
                        layer: ValidationLayer::RulePolicy,
                        rule_id: Some(decision.rule_id.clone()),
                        path: format!("{base_path}/not_implemented_reason"),
                        code: "missing_not_implemented_reason".to_string(),
                        message: "Not-implemented rule requires a reason (SDR-CSO-FRR)".to_string(),
                    });
                }
                if decision
                    .customer_risk
                    .as_deref()
                    .is_none_or(|s| s.trim().is_empty())
                {
                    issues.push(ValidationIssue {
                        layer: ValidationLayer::RulePolicy,
                        rule_id: Some(decision.rule_id.clone()),
                        path: format!("{base_path}/customer_risk"),
                        code: "missing_customer_risk".to_string(),
                        message: "Not-implemented rule requires resulting customer risk (SDR-CSO-FRR)".to_string(),
                    });
                }
            }
            ImplementationStatus::PartiallyImplemented => {
                if decision.implementation_explanation.trim().is_empty() {
                    issues.push(ValidationIssue {
                        layer: ValidationLayer::RulePolicy,
                        rule_id: Some(decision.rule_id.clone()),
                        path: format!("{base_path}/implementation_explanation"),
                        code: "missing_implementation_explanation".to_string(),
                        message: "Partially implemented rule requires an implementation explanation (SDR-CSO-FRR)".to_string(),
                    });
                }
                if decision
                    .not_implemented_reason
                    .as_deref()
                    .is_none_or(|s| s.trim().is_empty())
                {
                    issues.push(ValidationIssue {
                        layer: ValidationLayer::RulePolicy,
                        rule_id: Some(decision.rule_id.clone()),
                        path: format!("{base_path}/not_implemented_reason"),
                        code: "missing_not_implemented_reason".to_string(),
                        message: "Partially implemented rule requires a reason for the gap (SDR-CSO-FRR)".to_string(),
                    });
                }
                if decision
                    .customer_risk
                    .as_deref()
                    .is_none_or(|s| s.trim().is_empty())
                {
                    issues.push(ValidationIssue {
                        layer: ValidationLayer::RulePolicy,
                        rule_id: Some(decision.rule_id.clone()),
                        path: format!("{base_path}/customer_risk"),
                        code: "missing_customer_risk".to_string(),
                        message: "Partially implemented rule requires customer risk explanation (SDR-CSO-FRR)".to_string(),
                    });
                }
            }
            ImplementationStatus::NotApplicable => {
                if decision
                    .not_implemented_reason
                    .as_deref()
                    .is_none_or(|s| s.trim().is_empty())
                {
                    issues.push(ValidationIssue {
                        layer: ValidationLayer::RulePolicy,
                        rule_id: Some(decision.rule_id.clone()),
                        path: format!("{base_path}/not_implemented_reason"),
                        code: "missing_na_rationale".to_string(),
                        message: "Not-applicable rule requires a rationale".to_string(),
                    });
                }
            }
        }

        // Every referenced evidence item must be a resolvable http/https URI.
        for (idx, ev) in decision.evidence.iter().enumerate() {
            let valid_http_uri = Url::parse(&ev.uri)
                .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some());
            if !valid_http_uri {
                issues.push(ValidationIssue {
                    layer: ValidationLayer::RulePolicy,
                    rule_id: Some(decision.rule_id.clone()),
                    path: format!("{base_path}/evidence/{idx}/uri"),
                    code: "unresolvable_evidence_uri".to_string(),
                    message: format!(
                        "Supporting evidence URI '{}' must be a fully resolvable http(s) URI (SDR-CSO-FRR)",
                        ev.uri
                    ),
                });
            }
        }

        // SDR-CSX-KSI: addressed KSIs must include validation, assessment, and evidence.
        if decision.category == "KSI" {
            if decision.validation_statements.is_empty() {
                issues.push(ValidationIssue {
                    layer: ValidationLayer::RulePolicy,
                    rule_id: Some(decision.rule_id.clone()),
                    path: format!("{base_path}/validation_statements"),
                    code: "missing_ksi_validation".to_string(),
                    message: "SDR-CSX-KSI requires a validation statement for each addressed KSI"
                        .to_string(),
                });
            }
            if decision.assessment_statements.is_empty() {
                issues.push(ValidationIssue {
                    layer: ValidationLayer::RulePolicy,
                    rule_id: Some(decision.rule_id.clone()),
                    path: format!("{base_path}/assessment_statements"),
                    code: "missing_ksi_assessment".to_string(),
                    message: "SDR-CSX-KSI requires an assessment/verification statement for each addressed KSI"
                        .to_string(),
                });
            }
            if decision.evidence.is_empty() {
                issues.push(ValidationIssue {
                    layer: ValidationLayer::RulePolicy,
                    rule_id: Some(decision.rule_id.clone()),
                    path: format!("{base_path}/evidence"),
                    code: "missing_ksi_evidence".to_string(),
                    message: "SDR-CSX-KSI requires supporting evidence for each addressed KSI"
                        .to_string(),
                });
            }
        }
    }

    // FRC-CLA-KSI: 20x Class A requires the 3 mandatory KSIs plus at least 5 optional KSIs.
    if snapshot.binding.profile == "20x-a" {
        let required_set: BTreeSet<&str> = CLASS_A_REQUIRED_KSIS.into_iter().collect();
        for req_ksi in &CLASS_A_REQUIRED_KSIS {
            if !decisions_by_id.contains_key(req_ksi) {
                issues.push(ValidationIssue {
                    layer: ValidationLayer::RulePolicy,
                    rule_id: Some((*req_ksi).to_string()),
                    path: "/keySecurityIndicators".to_string(),
                    code: "missing_required_class_a_ksi".to_string(),
                    message: format!(
                        "FRC-CLA-KSI requires Class A KSI '{req_ksi}' in the Security Decision Record"
                    ),
                });
            }
        }

        let optional_count = record
            .decisions
            .iter()
            .filter(|d| d.category == "KSI" && !required_set.contains(d.rule_id.as_str()))
            .count();
        if optional_count < CLASS_A_OPTIONAL_KSI_MINIMUM {
            issues.push(ValidationIssue {
                layer: ValidationLayer::RulePolicy,
                rule_id: Some("FRC-CLA-KSI".to_string()),
                path: "/keySecurityIndicators".to_string(),
                code: "insufficient_optional_ksis".to_string(),
                message: format!(
                    "FRC-CLA-KSI requires at least {CLASS_A_OPTIONAL_KSI_MINIMUM} optional KSIs in addition to the 3 required KSIs, found {optional_count}"
                ),
            });
        }
    }

    issues
}

/// Extract the `frrID` or `ksiId` corresponding to a JSON Schema error's
/// `instance_path` so failures are reported per rule ID.
fn rule_id_from_sdr_path(sdr_json: &Value, instance_path: &str) -> Option<String> {
    if let Some(rest) = instance_path.strip_prefix("/fedRampRequirements/") {
        let idx_str = rest.split('/').next()?;
        let idx: usize = idx_str.parse().ok()?;
        return sdr_json
            .get("fedRampRequirements")
            .and_then(Value::as_array)
            .and_then(|arr| arr.get(idx))
            .and_then(|item| item.get("frrID"))
            .and_then(Value::as_str)
            .map(str::to_string);
    }
    if let Some(rest) = instance_path.strip_prefix("/keySecurityIndicators/") {
        let idx_str = rest.split('/').next()?;
        let idx: usize = idx_str.parse().ok()?;
        return sdr_json
            .get("keySecurityIndicators")
            .and_then(Value::as_array)
            .and_then(|arr| arr.get(idx))
            .and_then(|item| item.get("ksiId"))
            .and_then(Value::as_str)
            .map(str::to_string);
    }
    if instance_path.starts_with("/metadata") {
        return Some("SDR-CSO-MTD".to_string());
    }
    None
}
