// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Japanese ISMAP / ISMAP-LIU adapter proving reuse of the regime-agnostic
//! `sorane-compliance` core (`RuleSetSnapshot`, `DecisionRecord`, `SchemaStore`,
//! `EvidenceBundleManifest`, `trust`, and `submission`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::core::{
    DecisionRecord, ImplementationStatus, RULESET_SNAPSHOT_SCHEMA, RuleDecision, RuleEntry,
    RuleForce, RuleSetBinding, RuleSetSnapshot,
};
use crate::error::ComplianceError;
use crate::hash::{canonical_json_sha256, sha256_eq, sha256_hex};
use crate::render::RenderedDocument;
use crate::schema::SchemaStore;
use crate::validate::{ComplianceValidationReport, LayerResult, ValidationIssue, ValidationLayer};

pub const JP_ISMAP_REGIME: &str = "jp-ismap";
pub const JP_ISMAP_STATEMENT_SCHEMA_ID: &str =
    "https://sorane.dev/schemas/jp-ismap-statement-v1.schema.json";

/// Single profile artifact entry in an ISMAP ruleset manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsmapAssetEntry {
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
}

/// Versioned manifest for Japanese ISMAP / ISMAP-LIU control baselines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsmapManifest {
    pub release: String,
    pub baseline: String,
    pub version: String,
    pub last_updated: String,
    pub schema_url: String,
    #[serde(default)]
    pub profiles: BTreeMap<String, IsmapAssetEntry>,
}

/// Parameters for importing an ISMAP profile offline.
#[derive(Clone, Debug)]
pub struct IsmapImportRequest<'a> {
    pub manifest_bytes: &'a [u8],
    pub manifest_url: &'a str,
    /// Profile key inside `manifest.profiles`, e.g. `"ismap-liu"`, `"ismap-standard"`.
    pub profile_key: &'a str,
    pub profile_bytes: &'a [u8],
    pub schema_bytes: &'a [u8],
    pub expected_schema_sha256: Option<&'a str>,
    /// Explicit RFC 3339 retrieval timestamp (WASM/clock-safe).
    pub fetched_at: &'a str,
}

/// ISMAP-specific metadata attached when projecting a Statement of Applicability.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsmapStatementMetadata {
    pub target_fiscal_year: String,
    pub audit_period: String,
    pub cloud_service_name: String,
    pub provider_name: String,
}

/// Import an ISMAP profile JSON, verifying its SHA-256 against `manifest.json`
/// and validating its structure against the ISMAP ruleset JSON Schema.
pub fn import_ismap_profile(
    req: &IsmapImportRequest<'_>,
) -> Result<RuleSetSnapshot, ComplianceError> {
    let manifest: IsmapManifest = serde_json::from_slice(req.manifest_bytes)?;
    let manifest_sha256 = sha256_hex(req.manifest_bytes);

    let asset = manifest
        .profiles
        .get(req.profile_key)
        .ok_or_else(|| ComplianceError::ProfileNotFound {
            profile: req.profile_key.to_string(),
        })?;

    let actual_profile_sha256 = sha256_hex(req.profile_bytes);
    if !sha256_eq(&actual_profile_sha256, &asset.sha256) {
        return Err(ComplianceError::ChecksumMismatch {
            target: format!("ISMAP profile '{}'", req.profile_key),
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
            target: "ISMAP ruleset schema".to_string(),
            url: manifest.schema_url.clone(),
            expected_sha256: expected_schema.to_ascii_lowercase(),
            actual_sha256: actual_schema_sha256,
        });
    }

    let profile_val: Value = serde_json::from_slice(req.profile_bytes)?;
    let mut store = SchemaStore::new();
    let (schema_id, _) = store.register_bytes(&manifest.schema_url, req.schema_bytes)?;
    let errors = store.validate(&schema_id, &profile_val);
    if !errors.is_empty() {
        return Err(ComplianceError::SchemaValidationFailed {
            schema_url: manifest.schema_url.clone(),
            errors,
        });
    }

    let title = profile_val
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("ISMAP Controls Baseline")
        .to_string();
    let description = profile_val
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let last_updated = profile_val
        .get("last_updated")
        .and_then(Value::as_str)
        .unwrap_or(&manifest.last_updated)
        .to_string();

    let mut rules = Vec::new();
    if let Some(arr) = profile_val.get("controls").and_then(Value::as_array) {
        for item in arr {
            let Some(control_id) = item.get("control_id").and_then(Value::as_str) else {
                continue;
            };
            let domain = item
                .get("domain")
                .and_then(Value::as_str)
                .unwrap_or("CT")
                .to_string();
            let category_name = item
                .get("category_name")
                .and_then(Value::as_str)
                .unwrap_or(&domain)
                .to_string();
            let name = item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or(control_id)
                .to_string();
            let statement = item
                .get("statement")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let force_str = item.get("force").and_then(Value::as_str).unwrap_or("MUST");
            let criteria = item
                .get("verification_points")
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();

            rules.push(RuleEntry {
                rule_id: control_id.to_string(),
                category: domain,
                ruleset: category_name,
                subset: item.get("subset").and_then(Value::as_str).map(str::to_string),
                name,
                statement,
                force: RuleForce::from_str_lossy(force_str),
                following_information: criteria,
                schema_ref: None,
                last_updated: item
                    .get("last_updated")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
        }
    }
    rules.sort_by(|a, b| a.rule_id.cmp(&b.rule_id));

    let binding = RuleSetBinding {
        regime: JP_ISMAP_REGIME.to_string(),
        baseline: manifest.baseline,
        release: manifest.release,
        version: manifest.version,
        profile: req.profile_key.to_string(),
        certification_type: Some("ISMAP".to_string()),
        certification_class: Some(req.profile_key.to_string()),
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

fn ismap_status_str(status: ImplementationStatus) -> &'static str {
    match status {
        ImplementationStatus::Implemented => "Implemented",
        ImplementationStatus::PartiallyImplemented => "Partially Implemented",
        ImplementationStatus::NotImplemented => "Not Implemented",
        ImplementationStatus::NotApplicable => "Not Applicable",
    }
}

/// Project a canonical [`DecisionRecord`] into an ISMAP Statement of Applicability JSON.
pub fn to_ismap_statement_json(record: &DecisionRecord, extra: &IsmapStatementMetadata) -> Value {
    let record_sha256 =
        canonical_json_sha256(&serde_json::to_value(record).expect("record serializes"));
    let binding = &record.metadata.ruleset_binding;

    let controls: Vec<Value> = record
        .decisions
        .iter()
        .map(|d| {
            let evidence_uris: Vec<String> = d.evidence.iter().map(|e| e.uri.clone()).collect();
            let mut obj = json!({
                "controlId": d.rule_id,
                "domain": d.category,
                "force": d.force.as_str(),
                "implementationStatus": ismap_status_str(d.implementation_status),
                "implementationSummary": d.implementation_explanation,
                "evidenceUris": evidence_uris,
                "lastUpdated": d.last_updated,
                "updatedBy": d.updated_by,
            });
            if let Some(reason) = &d.not_implemented_reason {
                obj["exclusionRationale"] = Value::String(reason.clone());
            }
            if let Some(risk) = &d.customer_risk {
                obj["agencyResidualRisk"] = Value::String(risk.clone());
            }
            obj
        })
        .collect();

    json!({
        "schema": "sorane.compliance.jp_ismap_statement.v1",
        "metadata": {
            "version": record.metadata.version,
            "lastUpdated": record.metadata.last_updated,
            "updateSource": record.metadata.update_source,
            "targetFiscalYear": extra.target_fiscal_year,
            "auditPeriod": extra.audit_period,
            "cloudServiceName": extra.cloud_service_name,
            "providerName": extra.provider_name,
        },
        "x-sorane-ruleset": {
            "regime": binding.regime,
            "baseline": binding.baseline,
            "release": binding.release,
            "version": binding.version,
            "profile": binding.profile,
            "profileSha256": binding.profile_sha256,
            "schemaUrl": binding.schema_url,
            "schemaSha256": binding.schema_sha256,
            "decisionRecordSha256": record_sha256,
        },
        "controls": controls,
    })
}

/// Validate a projected ISMAP Statement of Applicability JSON across JSON Schema
/// and ISMAP rule-policy completeness layers, returning the shared
/// [`ComplianceValidationReport`].
pub fn validate_ismap_statement(
    snapshot: &RuleSetSnapshot,
    record: &DecisionRecord,
    statement_json: &Value,
    statement_schema_bytes: &[u8],
    executed_at: &str,
) -> ComplianceValidationReport {
    let mut store = SchemaStore::new();
    let (schema_id, schema_sha256) = store
        .register_bytes(JP_ISMAP_STATEMENT_SCHEMA_ID, statement_schema_bytes)
        .unwrap_or_else(|_| (JP_ISMAP_STATEMENT_SCHEMA_ID.to_string(), String::new()));

    let schema_issues: Vec<ValidationIssue> = store
        .validate(&schema_id, statement_json)
        .into_iter()
        .map(|err| {
            let rule_id = control_id_from_statement_path(statement_json, &err.instance_path);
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
        schema_url: Some(schema_id),
        schema_sha256: Some(schema_sha256),
        issues: schema_issues,
    };

    let policy_issues = validate_ismap_policy(snapshot, record);
    let rule_policy_validation = LayerResult {
        valid: policy_issues.is_empty(),
        schema_url: None,
        schema_sha256: None,
        issues: policy_issues,
    };

    let mut issues_by_rule_id: BTreeMap<String, Vec<ValidationIssue>> = BTreeMap::new();
    for issue in schema_validation
        .issues
        .iter()
        .chain(rule_policy_validation.issues.iter())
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
        web_compatibility_validation: None,
        cpo_schema_validation: None,
        issues_by_rule_id,
    }
}

fn validate_ismap_policy(
    snapshot: &RuleSetSnapshot,
    record: &DecisionRecord,
) -> Vec<ValidationIssue> {
    let mut issues = Vec::new();
    let by_id: BTreeMap<&str, &RuleDecision> = record
        .decisions
        .iter()
        .map(|d| (d.rule_id.as_str(), d))
        .collect();

    for rule in &snapshot.rules {
        if rule.force == RuleForce::Must && !by_id.contains_key(rule.rule_id.as_str()) {
            issues.push(ValidationIssue {
                layer: ValidationLayer::RulePolicy,
                rule_id: Some(rule.rule_id.clone()),
                path: "/controls".to_string(),
                code: "missing_required_control".to_string(),
                message: format!(
                    "必須の管理策 '{}' ({}) が言明書に含まれていません。",
                    rule.rule_id, rule.name
                ),
            });
        }
    }

    for d in &record.decisions {
        let base_path = format!("/controls/{}", d.rule_id);
        match d.implementation_status {
            ImplementationStatus::Implemented => {
                if d.implementation_explanation.trim().is_empty() {
                    issues.push(ValidationIssue {
                        layer: ValidationLayer::RulePolicy,
                        rule_id: Some(d.rule_id.clone()),
                        path: format!("{base_path}/implementationSummary"),
                        code: "missing_implementation_summary".to_string(),
                        message: "実施済みの管理策には実施内容の説明が必要です。".to_string(),
                    });
                }
                if d.evidence.is_empty() {
                    issues.push(ValidationIssue {
                        layer: ValidationLayer::RulePolicy,
                        rule_id: Some(d.rule_id.clone()),
                        path: format!("{base_path}/evidenceUris"),
                        code: "missing_evidence".to_string(),
                        message: "実施済みの管理策には少なくとも1件の証跡URIが必要です。".to_string(),
                    });
                }
            }
            ImplementationStatus::PartiallyImplemented => {
                if d.implementation_explanation.trim().is_empty() {
                    issues.push(ValidationIssue {
                        layer: ValidationLayer::RulePolicy,
                        rule_id: Some(d.rule_id.clone()),
                        path: format!("{base_path}/implementationSummary"),
                        code: "missing_implementation_summary".to_string(),
                        message: "一部実施の管理策には実施内容の説明が必要です。".to_string(),
                    });
                }
                if d.not_implemented_reason
                    .as_deref()
                    .is_none_or(|s| s.trim().is_empty())
                {
                    issues.push(ValidationIssue {
                        layer: ValidationLayer::RulePolicy,
                        rule_id: Some(d.rule_id.clone()),
                        path: format!("{base_path}/exclusionRationale"),
                        code: "missing_exclusion_rationale".to_string(),
                        message: "一部実施の管理策には未実施理由が必要です。".to_string(),
                    });
                }
                if d.customer_risk
                    .as_deref()
                    .is_none_or(|s| s.trim().is_empty())
                {
                    issues.push(ValidationIssue {
                        layer: ValidationLayer::RulePolicy,
                        rule_id: Some(d.rule_id.clone()),
                        path: format!("{base_path}/agencyResidualRisk"),
                        code: "missing_agency_residual_risk".to_string(),
                        message: "一部実施の管理策には利用府省庁の残余リスク説明が必要です。".to_string(),
                    });
                }
            }
            ImplementationStatus::NotImplemented | ImplementationStatus::NotApplicable => {
                if d.not_implemented_reason
                    .as_deref()
                    .is_none_or(|s| s.trim().is_empty())
                {
                    issues.push(ValidationIssue {
                        layer: ValidationLayer::RulePolicy,
                        rule_id: Some(d.rule_id.clone()),
                        path: format!("{base_path}/exclusionRationale"),
                        code: "missing_exclusion_rationale".to_string(),
                        message: "未実施／対象外の管理策には理由が必要です。".to_string(),
                    });
                }
                if d.customer_risk
                    .as_deref()
                    .is_none_or(|s| s.trim().is_empty())
                {
                    issues.push(ValidationIssue {
                        layer: ValidationLayer::RulePolicy,
                        rule_id: Some(d.rule_id.clone()),
                        path: format!("{base_path}/agencyResidualRisk"),
                        code: "missing_agency_residual_risk".to_string(),
                        message: "未実施／対象外の管理策には利用府省庁の残余リスク説明が必要です。"
                            .to_string(),
                    });
                }
            }
        }

        for (idx, ev) in d.evidence.iter().enumerate() {
            let valid_http = Url::parse(&ev.uri)
                .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some());
            if !valid_http {
                issues.push(ValidationIssue {
                    layer: ValidationLayer::RulePolicy,
                    rule_id: Some(d.rule_id.clone()),
                    path: format!("{base_path}/evidenceUris/{idx}"),
                    code: "unresolvable_evidence_uri".to_string(),
                    message: format!("証跡URI '{}' は有効な http(s) URI である必要があります。", ev.uri),
                });
            }
        }
    }

    issues
}

fn control_id_from_statement_path(statement_json: &Value, instance_path: &str) -> Option<String> {
    let rest = instance_path.strip_prefix("/controls/")?;
    let idx: usize = rest.split('/').next()?.parse().ok()?;
    statement_json
        .get("controls")
        .and_then(Value::as_array)
        .and_then(|arr| arr.get(idx))
        .and_then(|item| item.get("controlId"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Render a Japanese human-readable ISMAP Statement of Applicability Markdown
/// view derived from the canonical [`DecisionRecord`] and projected JSON.
pub fn render_ismap_statement_markdown(
    record: &DecisionRecord,
    statement_json: &Value,
    extra: &IsmapStatementMetadata,
    generated_at: &str,
    tool_version: &str,
) -> RenderedDocument {
    let record_sha256 =
        canonical_json_sha256(&serde_json::to_value(record).expect("record serializes"));
    let stmt_sha256 = canonical_json_sha256(statement_json);
    let binding = &record.metadata.ruleset_binding;

    let mut md = String::new();
    md.push_str("# ISMAP 管理基準 実施状況言明書（生成ビュー）\n\n");
    md.push_str(
        "> 本資料は機械可読な決定記録JSON（原本）から自動生成された人間可読版です。\
         直接編集せず、原本JSONを更新して再生成してください。\n\n",
    );

    md.push_str("## 基準版・原本ハッシュ情報\n\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    md.push_str(&format!("| 制度アダプタ | `{}` |\n", binding.regime));
    md.push_str(&format!("| 対象サービス | {}（{}） |\n", extra.cloud_service_name, extra.provider_name));
    md.push_str(&format!("| 対象年度 / 監査対象期間 | {} / {} |\n", extra.target_fiscal_year, extra.audit_period));
    md.push_str(&format!("| ベースライン / 版 | {} / {} |\n", binding.baseline, binding.release));
    md.push_str(&format!("| プロファイル | `{}` |\n", binding.profile));
    md.push_str(&format!("| プロファイルJSON SHA-256 | `{}` |\n", binding.profile_sha256));
    md.push_str(&format!("| スキーマ SHA-256 | `{}` |\n", binding.schema_sha256));
    md.push_str(&format!("| 決定記録原本 SHA-256 | `{record_sha256}` |\n"));
    md.push_str(&format!("| 言明書JSON SHA-256 | `{stmt_sha256}` |\n"));
    md.push_str(&format!("| 生成日時 | {generated_at} |\n"));
    md.push_str(&format!("| 生成ツール | {tool_version} |\n\n"));

    let mut implemented = 0usize;
    let mut partial = 0usize;
    let mut not_impl = 0usize;
    let mut na = 0usize;
    for d in &record.decisions {
        match d.implementation_status {
            ImplementationStatus::Implemented => implemented += 1,
            ImplementationStatus::PartiallyImplemented => partial += 1,
            ImplementationStatus::NotImplemented => not_impl += 1,
            ImplementationStatus::NotApplicable => na += 1,
        }
    }
    md.push_str("## 集計\n\n");
    md.push_str("| 実施状況 | 件数 |\n| --- | ---: |\n");
    md.push_str(&format!("| 実施済み (Implemented) | {implemented} |\n"));
    md.push_str(&format!("| 一部実施 (Partially Implemented) | {partial} |\n"));
    md.push_str(&format!("| 未実施 (Not Implemented) | {not_impl} |\n"));
    md.push_str(&format!("| 対象外 (Not Applicable) | {na} |\n"));
    md.push_str(&format!("| **合計** | **{}** |\n\n", record.decisions.len()));

    md.push_str("## 管理策別 実施状況\n\n");
    for d in &record.decisions {
        md.push_str(&format!("### {} — {}\n\n", d.rule_id, d.name));
        md.push_str(&format!(
            "- **区分**: `{}` | **要求水準**: `{}` | **実施状況**: `{}` | **更新**: `{}` ({})\n",
            d.category,
            d.force.as_str(),
            ismap_status_str(d.implementation_status),
            d.last_updated,
            d.updated_by
        ));
        if !d.statement.trim().is_empty() {
            md.push_str(&format!("\n> {}\n", d.statement.trim()));
        }
        if !d.implementation_explanation.trim().is_empty() {
            md.push_str(&format!("\n**実施内容**: {}\n", d.implementation_explanation.trim()));
        }
        if let Some(reason) = d.not_implemented_reason.as_deref().filter(|s| !s.trim().is_empty()) {
            md.push_str(&format!("\n**除外／未実施理由**: {}\n", reason.trim()));
        }
        if let Some(risk) = d.customer_risk.as_deref().filter(|s| !s.trim().is_empty()) {
            md.push_str(&format!("\n**利用府省庁の残余リスク**: {}\n", risk.trim()));
        }
        if !d.evidence.is_empty() {
            md.push_str("\n**証跡URI**:\n");
            for ev in &d.evidence {
                md.push_str(&format!("- [{}] {} — {}\n", ev.evidence_type, ev.description, ev.uri));
            }
        }
        md.push('\n');
    }

    let markdown_sha256 = sha256_hex(md.as_bytes());
    RenderedDocument {
        markdown: md,
        source_sha256: record_sha256,
        markdown_sha256,
        generated_at: generated_at.to_string(),
    }
}
