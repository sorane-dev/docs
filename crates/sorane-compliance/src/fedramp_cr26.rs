// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! FedRAMP Consolidated Rules for 2026 (CR26) adapter.
//!
//! Translates between FedRAMP CR26 manifest/profile/SDR/CPO formats and the
//! regime-agnostic `sorane-compliance` core model.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::core::{
    DecisionRecord, ImplementationStatus, RULESET_SNAPSHOT_SCHEMA, RuleEntry, RuleForce,
    RuleSchemaRef, RuleSetBinding, RuleSetSnapshot,
};
use crate::error::ComplianceError;
use crate::hash::{canonical_json_sha256, sha256_eq, sha256_hex};
use crate::schema::{SchemaStore, SchemaValidationError};

pub const FEDRAMP_CR26_REGIME: &str = "fedramp-cr26";

/// Required Key Security Indicators for FedRAMP 20x Class A under CR26.v33
/// (`FRC-CLA-KSI`).
pub const CLASS_A_REQUIRED_KSIS: [&str; 3] = ["KSI-CMT-LMC", "KSI-CNA-RNT", "KSI-SVC-SIN"];

/// Number of additional optional KSIs required for FedRAMP 20x Class A
/// (`FRC-CLA-KSI`).
pub const CLASS_A_OPTIONAL_KSI_MINIMUM: usize = 5;

/// Official FedRAMP JSON Schema identifiers for SDR, CPO, and common definitions.
pub const FEDRAMP_SDR_SCHEMA_ID: &str =
    "https://fedramp.gov/schemas/fedramp-security-decision-record-schema-2026-06-24.json";
pub const FEDRAMP_CPO_SCHEMA_ID: &str =
    "https://fedramp.gov/schemas/fedramp-certification-package-overview-schema-2026-06-24.json";
pub const FEDRAMP_COMMON_SCHEMA_ID: &str =
    "https://fedramp.gov/schemas/fedramp-common-definitions-schema-2026-06-24.json";

/// Single downloadable file entry in CR26 `manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cr26AssetEntry {
    pub url: String,
    pub bytes: u64,
    #[serde(default)]
    pub approx_tokens: Option<u64>,
    pub sha256: String,
}

/// Pair of formatted and minified variants in CR26 `manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cr26VariantPair {
    pub formatted: Cr26AssetEntry,
    pub minified: Cr26AssetEntry,
}

/// FedRAMP CR26 `manifest.json` structure.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cr26Manifest {
    pub release: String,
    pub baseline: String,
    pub version: String,
    pub last_updated: String,
    pub schema_url: String,
    #[serde(default)]
    pub definitions: Option<Cr26VariantPair>,
    #[serde(default)]
    pub consolidated: Option<Cr26VariantPair>,
    #[serde(default)]
    pub profiles: BTreeMap<String, Cr26VariantPair>,
}

/// Parameters for importing a single CR26 provider profile offline.
#[derive(Clone, Debug)]
pub struct Cr26ImportRequest<'a> {
    pub manifest_bytes: &'a [u8],
    pub manifest_url: &'a str,
    /// Profile key inside `manifest.profiles`, e.g. `"20x-a"`, `"rev5-d"`.
    pub profile_key: &'a str,
    pub profile_bytes: &'a [u8],
    pub use_minified: bool,
    pub schema_bytes: &'a [u8],
    /// Optional pinned SHA-256 for the rules schema itself.
    pub expected_schema_sha256: Option<&'a str>,
    /// Explicit RFC 3339 retrieval timestamp (keeps this crate WASM/clock-safe).
    pub fetched_at: &'a str,
}

/// Import a CR26 profile JSON, verifying its SHA-256 against `manifest.json`
/// and validating its structure against the CR26 consolidated rules schema.
pub fn import_cr26_profile(req: &Cr26ImportRequest<'_>) -> Result<RuleSetSnapshot, ComplianceError> {
    let manifest: Cr26Manifest = serde_json::from_slice(req.manifest_bytes)?;
    let manifest_sha256 = sha256_hex(req.manifest_bytes);

    let pair = manifest
        .profiles
        .get(req.profile_key)
        .ok_or_else(|| ComplianceError::ProfileNotFound {
            profile: req.profile_key.to_string(),
        })?;
    let asset = if req.use_minified {
        &pair.minified
    } else {
        &pair.formatted
    };

    let actual_profile_sha256 = sha256_hex(req.profile_bytes);
    if !sha256_eq(&actual_profile_sha256, &asset.sha256) {
        return Err(ComplianceError::ChecksumMismatch {
            target: format!("profile '{}'", req.profile_key),
            url: asset.url.clone(),
            expected_sha256: asset.sha256.to_ascii_lowercase(),
            actual_sha256: actual_profile_sha256,
        });
    }

    let actual_schema_sha256 = sha256_hex(req.schema_bytes);
    if let Some(expected_schema) = req.expected_schema_sha256
        && !sha256_eq(&actual_schema_sha256, expected_schema)
    {
        return Err(ComplianceError::ChecksumMismatch {
            target: "rules schema".to_string(),
            url: manifest.schema_url.clone(),
            expected_sha256: expected_schema.to_ascii_lowercase(),
            actual_sha256: actual_schema_sha256,
        });
    }

    let profile_val: Value = serde_json::from_slice(req.profile_bytes)?;
    let schema_val: Value = serde_json::from_slice(req.schema_bytes)?;
    let schema_errors = validate_cr26_rules_against_schema(&profile_val, &schema_val, true);
    if !schema_errors.is_empty() {
        return Err(ComplianceError::SchemaValidationFailed {
            schema_url: manifest.schema_url.clone(),
            errors: schema_errors,
        });
    }

    let (cert_type, cert_class) = parse_profile_type_and_class(req.profile_key);

    let info = profile_val.get("info").ok_or_else(|| {
        ComplianceError::InvalidInput("CR26 profile JSON is missing top-level 'info'".to_string())
    })?;
    let title = info
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("FedRAMP Consolidated Rules")
        .to_string();
    let description = info
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let last_updated = info
        .get("last_updated")
        .and_then(Value::as_str)
        .unwrap_or(&manifest.last_updated)
        .to_string();

    let rules = extract_cr26_rules(&profile_val, cert_class.as_deref());

    let binding = RuleSetBinding {
        regime: FEDRAMP_CR26_REGIME.to_string(),
        baseline: manifest.baseline,
        release: manifest.release,
        version: manifest.version,
        profile: req.profile_key.to_string(),
        certification_type: cert_type,
        certification_class: cert_class,
        source_url: asset.url.clone(),
        manifest_url: req.manifest_url.to_string(),
        manifest_sha256,
        profile_sha256: actual_profile_sha256,
        schema_url: manifest.schema_url,
        schema_sha256: actual_schema_sha256,
        fetched_at: req.fetched_at.to_string(),
    };

    Ok(RuleSetSnapshot {
        schema: RULESET_SNAPSHOT_SCHEMA.to_string(),
        binding,
        title,
        description,
        last_updated,
        rules,
    })
}

/// Validate a CR26 consolidated or profile-slice JSON document against the
/// official `fedramp-consolidated-rules.schema.json`.
///
/// Provider profile slices (such as `fedramp-providers-20x-class-a-rules.json`)
/// intentionally omit `FRD` and the opposite certification type block (`rev5`
/// for `20x` profiles, `20x` for `rev5` profiles). When `is_profile_slice` is
/// `true`, a cloned copy of the schema relaxes only those slice-level
/// requirements while preserving all field, pattern, enum, and
/// `additionalProperties: false` checks.
pub fn validate_cr26_rules_against_schema(
    rules_val: &Value,
    schema_val: &Value,
    is_profile_slice: bool,
) -> Vec<SchemaValidationError> {
    let effective_schema = if is_profile_slice {
        adapt_schema_for_profile_slice(schema_val)
    } else {
        schema_val.clone()
    };
    let mut store = SchemaStore::new();
    let (schema_id, _) =
        store.register_value("https://fedramp.gov/schema/documentation.json", effective_schema);
    store.validate(&schema_id, rules_val)
}

fn adapt_schema_for_profile_slice(schema_val: &Value) -> Value {
    let mut cloned = schema_val.clone();
    if let Some(root) = cloned.as_object_mut() {
        if let Some(Value::Array(req)) = root.get_mut("required") {
            req.retain(|v| !matches!(v.as_str(), Some("FRD" | "KSI")));
        }
        if let Some(Value::Object(defs)) = root.get_mut("$defs")
            && defs.contains_key("document_info_effective_rules")
        {
            defs.insert(
                "document_info_effective_rules".to_string(),
                json!({
                    "type": "object",
                    "anyOf": [
                        { "required": ["effective"] },
                        {
                            "required": ["20x"],
                            "properties": {
                                "20x": { "type": "object", "required": ["effective"] }
                            }
                        },
                        {
                            "required": ["rev5"],
                            "properties": {
                                "rev5": { "type": "object", "required": ["effective"] }
                            }
                        }
                    ]
                }),
            );
        }
        // Single-class Rev5 profile slices (rev5-b, rev5-c, rev5-d) include only
        // their own class key inside CTL.varies_by_class and assess_yearly_by_class.
        if let Some(ctl_props) = root
            .get_mut("properties")
            .and_then(Value::as_object_mut)
            .and_then(|p| p.get_mut("CTL"))
            .and_then(Value::as_object_mut)
            .and_then(|c| c.get_mut("additionalProperties"))
            .and_then(Value::as_object_mut)
            .and_then(|f| f.get_mut("additionalProperties"))
            .and_then(Value::as_object_mut)
            .and_then(|ctl| ctl.get_mut("properties"))
            .and_then(Value::as_object_mut)
        {
            for field in ["varies_by_class", "assess_yearly_by_class"] {
                if let Some(obj) = ctl_props.get_mut(field).and_then(Value::as_object_mut) {
                    obj.insert("required".to_string(), json!([]));
                    obj.insert("minProperties".to_string(), json!(1));
                }
            }
        }
    }
    cloned
}

fn parse_profile_type_and_class(profile_key: &str) -> (Option<String>, Option<String>) {
    match profile_key.split_once('-') {
        Some((t, c)) => (Some(t.to_string()), Some(c.to_ascii_uppercase())),
        None => (None, None),
    }
}

fn extract_cr26_rules(profile_val: &Value, cert_class: Option<&str>) -> Vec<RuleEntry> {
    let mut entries = Vec::new();

    // 1. FRR rulesets
    if let Some(frr_map) = profile_val.get("FRR").and_then(Value::as_object) {
        for (ruleset_key, ruleset_obj) in frr_map {
            let Some(data_map) = ruleset_obj.get("data").and_then(Value::as_object) else {
                continue;
            };
            for (_scope, subsets_val) in data_map {
                let Some(subsets_map) = subsets_val.as_object() else {
                    continue;
                };
                for (subset_key, rules_val) in subsets_map {
                    let Some(rules_map) = rules_val.as_object() else {
                        continue;
                    };
                    for (rule_id, rule_obj) in rules_map {
                        let name = rule_obj
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or(rule_id)
                            .to_string();
                        let statement = rule_obj
                            .get("statement")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let force_str = rule_obj
                            .get("force")
                            .and_then(Value::as_str)
                            .unwrap_or("MUST");
                        let following_information = rule_obj
                            .get("following_information")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_string)
                                    .collect()
                            })
                            .unwrap_or_default();
                        let schema_ref = rule_obj.get("schema").and_then(|s| {
                            let name = s.get("name").and_then(Value::as_str)?.to_string();
                            let url = s.get("url").and_then(Value::as_str)?.to_string();
                            Some(RuleSchemaRef { name, url })
                        });
                        let last_updated = latest_updated_date(rule_obj);

                        entries.push(RuleEntry {
                            rule_id: rule_id.clone(),
                            category: "FRR".to_string(),
                            ruleset: ruleset_key.clone(),
                            subset: Some(subset_key.clone()),
                            name,
                            statement,
                            force: RuleForce::from_str_lossy(force_str),
                            following_information,
                            schema_ref,
                            last_updated,
                        });
                    }
                }
            }
        }
    }

    // 2. KSI indicators (20x profiles)
    if let Some(ksi_map) = profile_val.get("KSI").and_then(Value::as_object) {
        for (theme_key, theme_obj) in ksi_map {
            let Some(indicators) = theme_obj.get("indicators").and_then(Value::as_object) else {
                continue;
            };
            for (ksi_id, ind_obj) in indicators {
                let name = ind_obj
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(ksi_id)
                    .to_string();
                let statement = ind_obj
                    .get("statement")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let force_str = ind_obj
                    .get("force")
                    .and_then(Value::as_str)
                    .unwrap_or("MAY");
                entries.push(RuleEntry {
                    rule_id: ksi_id.clone(),
                    category: "KSI".to_string(),
                    ruleset: theme_key.clone(),
                    subset: None,
                    name,
                    statement,
                    force: RuleForce::from_str_lossy(force_str),
                    following_information: Vec::new(),
                    schema_ref: None,
                    last_updated: latest_updated_date(ind_obj),
                });
            }
        }
    }

    // 3. CTL controls (Rev5 profiles)
    if let Some(ctl_map) = profile_val.get("CTL").and_then(Value::as_object) {
        let class_key = cert_class
            .map(|c| c.to_ascii_lowercase())
            .unwrap_or_else(|| "d".to_string());
        for (family_key, controls_val) in ctl_map {
            let Some(controls) = controls_val.as_object() else {
                continue;
            };
            for (control_id, ctl_obj) in controls {
                let class_data = ctl_obj
                    .get("varies_by_class")
                    .and_then(|v| v.get(&class_key));
                let force_str = class_data
                    .and_then(|d| d.get("force"))
                    .and_then(Value::as_str)
                    .unwrap_or("MAY");
                let mut guidance: Vec<String> = ctl_obj
                    .get("guidance")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(cg) = class_data
                    .and_then(|d| d.get("guidance"))
                    .and_then(Value::as_array)
                {
                    for item in cg.iter().filter_map(Value::as_str) {
                        guidance.push(item.to_string());
                    }
                }
                if let Some(params) = ctl_obj.get("parameters").and_then(Value::as_array) {
                    for p in params {
                        if let (Some(pid), Some(val)) = (
                            p.get("parameterId").and_then(Value::as_str),
                            p.get("value").and_then(Value::as_str),
                        ) {
                            guidance.push(format!("{pid}={val}"));
                        }
                    }
                }
                let statement = guidance
                    .first()
                    .cloned()
                    .unwrap_or_else(|| format!("NIST 800-53 control {control_id}"));
                entries.push(RuleEntry {
                    rule_id: control_id.clone(),
                    category: "CTL".to_string(),
                    ruleset: family_key.clone(),
                    subset: None,
                    name: control_id.clone(),
                    statement,
                    force: RuleForce::from_str_lossy(force_str),
                    following_information: guidance,
                    schema_ref: None,
                    last_updated: latest_updated_date(ctl_obj),
                });
            }
        }
    }

    entries.sort_by(|a, b| a.rule_id.cmp(&b.rule_id));
    entries
}

fn latest_updated_date(obj: &Value) -> Option<String> {
    obj.get("updated")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("date"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn fedramp_status_str(status: ImplementationStatus) -> &'static str {
    match status {
        ImplementationStatus::Implemented => "Implemented",
        ImplementationStatus::PartiallyImplemented => "Partially Implemented",
        // FedRAMP SDR JSON Schema allows only Implemented | Not Implemented | Partially Implemented.
        ImplementationStatus::NotImplemented | ImplementationStatus::NotApplicable => {
            "Not Implemented"
        }
    }
}

fn normalize_evidence_type(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "log" => "Log",
        "report" => "Report",
        "screenshot" => "Screenshot",
        "configuration" | "config" => "Configuration",
        "policy" => "Policy",
        "procedure" => "Procedure",
        "audit record" | "audit_record" | "audit-record" => "Audit Record",
        _ => "Report",
    }
}

fn normalize_date_only(raw: &str) -> Option<String> {
    if raw.len() >= 10 {
        let candidate = &raw[..10];
        if chrono::NaiveDate::parse_from_str(candidate, "%Y-%m-%d").is_ok() {
            return Some(candidate.to_string());
        }
    }
    None
}

/// Project a canonical [`DecisionRecord`] into FedRAMP SDR JSON conforming to
/// `fedramp-security-decision-record-schema-2026-06-24.json`.
pub fn to_fedramp_sdr_json(record: &DecisionRecord) -> Value {
    let record_sha256 =
        canonical_json_sha256(&serde_json::to_value(record).expect("record serializes"));
    let binding = &record.metadata.ruleset_binding;

    let mut frr_items = Vec::new();
    let mut ksi_items = Vec::new();
    let mut ctl_items = Vec::new();

    for decision in &record.decisions {
        let mut impl_statements: Vec<String> = Vec::new();
        if !decision.implementation_explanation.trim().is_empty() {
            impl_statements.push(decision.implementation_explanation.trim().to_string());
        }
        if decision.implementation_status == ImplementationStatus::NotApplicable {
            let reason = decision
                .not_implemented_reason
                .as_deref()
                .unwrap_or("Not applicable to this cloud service offering.");
            impl_statements.push(format!("Not Applicable: {reason}"));
        } else {
            if let Some(reason) = decision
                .not_implemented_reason
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                impl_statements.push(format!("Reason not fully implemented: {}", reason.trim()));
            }
            if let Some(risk) = decision
                .customer_risk
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                impl_statements.push(format!("Customer risk: {}", risk.trim()));
            }
        }

        // Preserve resolvable supporting document URIs in implementation statements for FRR.
        for ev in &decision.evidence {
            if decision.category != "KSI" {
                impl_statements.push(format!(
                    "Supporting evidence ({}): {} - {}",
                    ev.evidence_type, ev.description, ev.uri
                ));
            }
        }

        match decision.category.as_str() {
            "KSI" => {
                let evidence_arr: Vec<Value> = decision
                    .evidence
                    .iter()
                    .map(|ev| {
                        let mut obj = json!({
                            "evidenceType": normalize_evidence_type(&ev.evidence_type),
                            "evidenceDescription": ev.description,
                            "evidenceLocation": ev.uri,
                        });
                        if let Some(text) = &ev.inline_text {
                            obj["evidenceText"] = Value::String(text.clone());
                        }
                        if let Some(date) = ev
                            .last_updated
                            .as_deref()
                            .or(ev.retrieved_at.as_deref())
                            .and_then(normalize_date_only)
                        {
                            obj["lastUpdated"] = Value::String(date);
                        }
                        obj
                    })
                    .collect();

                ksi_items.push(json!({
                    "ksiId": decision.rule_id,
                    "ksiImplementationStatus": fedramp_status_str(decision.implementation_status),
                    "ksiImplementation": impl_statements,
                    "ksiValidation": decision.validation_statements,
                    "ksiAssessment": decision.assessment_statements,
                    "ksiTests": decision.tests,
                    "ksiEvidence": evidence_arr,
                }));
            }
            "CTL" => {
                let status = match decision.implementation_status {
                    ImplementationStatus::Implemented => "Implemented",
                    ImplementationStatus::PartiallyImplemented => "Partially Implemented",
                    ImplementationStatus::NotImplemented => "Planned",
                    ImplementationStatus::NotApplicable => "Not Applicable",
                };
                ctl_items.push(json!({
                    "controlId": decision.rule_id,
                    "controlImplementationStatus": status,
                    "controlImplementationDescription": impl_statements.join("\n\n"),
                }));
            }
            _ => {
                let mut item = json!({
                    "frrID": decision.rule_id,
                    "frrImplementationStatus": fedramp_status_str(decision.implementation_status),
                    "frrImplementation": impl_statements,
                });
                if !decision.validation_statements.is_empty() {
                    item["frrValidation"] = json!(decision.validation_statements);
                }
                if !decision.assessment_statements.is_empty() {
                    item["frrAssessment"] = json!(decision.assessment_statements);
                }
                frr_items.push(item);
            }
        }
    }

    let mut out = json!({
        "certificationPackageOverviewUri": record.metadata.overview_uri,
        "metadata": {
            "version": record.metadata.version,
            "lastUpdated": record.metadata.last_updated,
            "updateSource": record.metadata.update_source,
        },
        "x-sorane-ruleset": {
            "regime": binding.regime,
            "baseline": binding.baseline,
            "release": binding.release,
            "version": binding.version,
            "profile": binding.profile,
            "sourceUrl": binding.source_url,
            "manifestUrl": binding.manifest_url,
            "manifestSha256": binding.manifest_sha256,
            "profileSha256": binding.profile_sha256,
            "schemaUrl": binding.schema_url,
            "schemaSha256": binding.schema_sha256,
            "decisionRecordSha256": record_sha256,
        },
        "fedRampRequirements": frr_items,
    });

    if !ksi_items.is_empty() {
        out["keySecurityIndicators"] = Value::Array(ksi_items);
    }
    if !ctl_items.is_empty() {
        out["securityControls"] = Value::Array(ctl_items);
    }
    out
}

/// Synthetic/real metadata describing a Cloud Service Offering for the
/// FedRAMP Certification Package Overview (`CPO-CSO-OVR`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpoContact {
    pub contact_type: String,
    pub contact_name: String,
    pub contact_email: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact_phone: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpoCertifiedService {
    pub service_name: String,
    pub service_description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_available: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpoRepository {
    pub repository_type: Vec<String>,
    pub url: String,
    pub repository_description: String,
    pub authentication_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_request_instructions: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertificationPackageOverview {
    pub fedramp_package_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uei_number: Option<String>,
    pub provider_name: String,
    pub service_name: String,
    pub service_acronym: String,
    pub service_description: String,
    pub certification_type: String,
    pub certification_path: String,
    pub certification_class: String,
    pub website: String,
    pub logo: String,
    pub service_type: Vec<String>,
    pub deployment_model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_center: Option<CpoRepository>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_ongoing_certification_report_date: Option<String>,
    pub contacts: Vec<CpoContact>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub certified_services: Vec<CpoCertifiedService>,
}

impl CertificationPackageOverview {
    /// Project this overview into official FedRAMP CPO JSON conforming to
    /// `fedramp-certification-package-overview-schema-2026-06-24.json`.
    pub fn to_fedramp_cpo_json(&self, binding: &RuleSetBinding) -> Value {
        let mut service_id = json!({
            "fedRampPackageId": self.fedramp_package_id,
            "providerName": self.provider_name,
            "serviceName": self.service_name,
            "serviceAcronym": self.service_acronym,
            "serviceDescription": self.service_description,
            "certificationType": self.certification_type,
            "certificationPath": self.certification_path,
            "certificationClass": self.certification_class,
            "website": self.website,
            "logo": self.logo,
        });
        if let Some(uei) = &self.uei_number {
            service_id["ueiNumber"] = Value::String(uei.clone());
        }

        let mut service_props = json!({
            "serviceType": self.service_type,
            "deploymentModel": self.deployment_model,
        });
        if let Some(tc) = &self.trust_center {
            let mut tc_obj = json!({
                "repositoryType": tc.repository_type,
                "url": tc.url,
                "repositoryDescription": tc.repository_description,
                "authenticationRequired": tc.authentication_required,
            });
            if let Some(instr) = &tc.access_request_instructions {
                tc_obj["accessRequestInstructions"] = Value::String(instr.clone());
            }
            service_props["trustCenter"] = tc_obj;
        }
        if let Some(next_date) = &self.next_ongoing_certification_report_date {
            service_props["nextOngoingCertificationReportDate"] = Value::String(next_date.clone());
        }

        let contacts: Vec<Value> = self
            .contacts
            .iter()
            .map(|c| {
                let mut obj = json!({
                    "contactType": c.contact_type,
                    "contactName": c.contact_name,
                    "contactEmail": c.contact_email,
                });
                if let Some(phone) = &c.contact_phone {
                    obj["contactPhone"] = Value::String(phone.clone());
                }
                obj
            })
            .collect();

        let services: Vec<Value> = self
            .certified_services
            .iter()
            .map(|s| {
                let mut obj = json!({
                    "serviceName": s.service_name,
                    "serviceDescription": s.service_description,
                });
                if let Some(d) = &s.date_available {
                    obj["dateAvailable"] = Value::String(d.clone());
                }
                obj
            })
            .collect();

        let mut out = json!({
            "serviceIdentification": service_id,
            "serviceProperties": service_props,
            "contactInformation": contacts,
            "x-sorane-ruleset": {
                "regime": binding.regime,
                "baseline": binding.baseline,
                "release": binding.release,
                "version": binding.version,
                "profile": binding.profile,
                "profileSha256": binding.profile_sha256,
                "schemaUrl": binding.schema_url,
                "schemaSha256": binding.schema_sha256,
            },
        });
        if !services.is_empty() {
            out["certifiedServices"] = Value::Array(services);
        }
        out
    }
}
