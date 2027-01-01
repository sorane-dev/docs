// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for versioned rulesets, canonical decision records,
//! JSON Schema validation, human-readable rendering, evidence bundle manifests,
//! and `soraneSend` submission bindings (issue #645 / FedRAMP CR26 PoC).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use sorane_compliance::{
    ArtifactDigest, BundleValidationSummary, CertificationPackageOverview, Cr26ImportRequest,
    DecisionRecord, EvidenceBundleMode, EvidenceReference, ImplementationStatus,
    IsmapImportRequest, RuleDecisionUpdate, RuleSetSnapshot, SkeletonOptions, SubmissionStage,
    assess_decision_record_impact, build_evidence_bundle_manifest, build_submission_binding,
    diff_rule_sets, generate_decision_record_skeleton, import_cr26_profile, import_ismap_profile,
    render_cpo_markdown,
    render_sdr_markdown, sha256_hex, sorane_trust, to_fedramp_sdr_json, update_rule_decision,
    verify_compliance_asice_container, verify_manifest_jades, verify_receipt_jades,
    validate_fedramp_cpo, validate_fedramp_sdr,
};

use crate::catalog::{Access, Tool, boolean, object, string};
use crate::clock;
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

const TOOL_NAME: &str = "soraneDocs/ibis-doc-service";
const TOOL_VERSION: &str = env!("CARGO_PKG_VERSION");

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "app_import_cr26_ruleset",
            description: "Import a FedRAMP CR26 provider profile JSON, verifying its SHA-256 against manifest.json and validating against the CR26 consolidated rules JSON Schema.",
            access: Access::Read,
            returns_content: true,
            schema: &import_cr26_schema,
            run: run_import_cr26,
        },
        Tool {
            name: "app_import_ismap_ruleset",
            description: "Import a Japanese ISMAP / ISMAP-LIU profile JSON, verifying its SHA-256 against manifest.json and validating against the ISMAP ruleset JSON Schema.",
            access: Access::Read,
            returns_content: true,
            schema: &import_ismap_schema,
            run: run_import_ismap,
        },
        Tool {
            name: "app_generate_compliance_sdr",
            description: "Generate a canonical DecisionRecord skeleton and projected FedRAMP SDR JSON from an imported RuleSetSnapshot.",
            access: Access::Read,
            returns_content: true,
            schema: &generate_sdr_schema,
            run: run_generate_sdr,
        },
        Tool {
            name: "app_update_compliance_decision",
            description: "Update a single rule decision inside a canonical DecisionRecord and return the updated record plus projected FedRAMP SDR JSON.",
            access: Access::Read,
            returns_content: true,
            schema: &update_decision_schema,
            run: run_update_decision,
        },
        Tool {
            name: "app_validate_compliance_package",
            description: "Validate a compliance package across three distinct layers: official JSON Schema (grouped by rule ID), rule policy completeness, and public JSON HTTP headers (FRC-CSO-JSN).",
            access: Access::Read,
            returns_content: true,
            schema: &validate_package_schema,
            run: run_validate_package,
        },
        Tool {
            name: "app_render_compliance_markdown",
            description: "Render human-readable Markdown views from canonical SDR JSON (and optional CPO JSON) with ruleset version and source SHA-256 provenance.",
            access: Access::Read,
            returns_content: true,
            schema: &render_markdown_schema,
            run: run_render_markdown,
        },
        Tool {
            name: "app_build_evidence_bundle_manifest",
            description: "Build an EvidenceBundleManifest and soraneSend ComplianceSubmissionBinding linking ruleset version, schemas, artifacts, evidence URIs, and validation summary.",
            access: Access::Read,
            returns_content: true,
            schema: &build_manifest_schema,
            run: run_build_manifest,
        },
        Tool {
            name: "app_diff_compliance_rulesets",
            description: "Diff two RuleSetSnapshot versions (added, removed, statement changes, force changes) and optionally assess impact against a DecisionRecord.",
            access: Access::Read,
            returns_content: true,
            schema: &diff_rulesets_schema,
            run: run_diff_rulesets,
        },
        Tool {
            name: "app_export_compliance_bundle",
            description: "Export a compliance bundle directory (decision record JSON, FedRAMP SDR JSON, optional CPO JSON, rendered Markdown, validation report JSON, evidence bundle manifest JSON, and optional PDF).",
            access: Access::File,
            returns_content: true,
            schema: &export_bundle_schema,
            run: run_export_bundle,
        },
        Tool {
            name: "app_verify_compliance_jades",
            description: "Verify a Compact JAdES Baseline B signature wrapping an EvidenceBundleManifest or ComplianceReceiptRecord against authorized X.509 DER certificates.",
            access: Access::Read,
            returns_content: true,
            schema: &verify_jades_schema,
            run: run_verify_jades,
        },
        Tool {
            name: "app_verify_compliance_asice",
            description: "Verify an ETSI ASiC-E/S compliance bundle container (.asice/.zip) and optionally emit an ETSI TS 119 102-2 <ValidationReport> XML.",
            access: Access::Read,
            returns_content: true,
            schema: &verify_asice_schema,
            run: run_verify_asice,
        },
    ]
}

fn verify_jades_schema() -> Value {
    object(
        &[
            ("compact_jades", string("Compact JAdES JWS string to verify.")),
            (
                "kind",
                json!({ "type": "string", "enum": ["manifest", "receipt"] }),
            ),
            (
                "authorized_certs_b64",
                json!({
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Authorized signer X.509 certificates as standard Base64 DER strings."
                }),
            ),
        ],
        &["compact_jades", "kind", "authorized_certs_b64"],
    )
}

fn verify_asice_schema() -> Value {
    object(
        &[
            ("path", string("Readable .asice or .zip compliance container path inside allow_dirs.")),
            (
                "trust_anchor_paths",
                json!({
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional DER X.509 trust anchor certificate paths inside allow_dirs."
                }),
            ),
            (
                "validation_time_unix",
                json!({
                    "type": "integer",
                    "minimum": 0,
                    "description": "Optional validation time in UTC Unix seconds (defaults to current clock)."
                }),
            ),
            (
                "include_etsi_report_xml",
                boolean("Include ETSI TS 119 102-2 <ValidationReport> XML in output (default: true)."),
            ),
        ],
        &["path"],
    )
}

fn import_ismap_schema() -> Value {
    object(
        &[
            ("manifest_json", string("Raw text of ISMAP manifest.json.")),
            ("manifest_url", string("Source URL of manifest.json.")),
            ("profile", string("Profile key inside manifest.profiles (default: 'ismap-liu').")),
            ("profile_json", string("Raw text of the ISMAP profile rules JSON file.")),
            ("schema_json", string("Raw text of the ISMAP ruleset JSON Schema.")),
            ("expected_schema_sha256", string("Optional pinned SHA-256 for schema_json.")),
            ("fetched_at", string("Optional RFC 3339 retrieval timestamp.")),
        ],
        &["manifest_json", "manifest_url", "profile_json", "schema_json"],
    )
}

fn import_cr26_schema() -> Value {
    object(
        &[
            ("manifest_json", string("Raw text of CR26 manifest.json.")),
            ("manifest_url", string("Source URL of manifest.json.")),
            ("profile", string("Profile key inside manifest.profiles (default: '20x-a').")),
            ("profile_json", string("Raw text of the profile rules JSON file.")),
            ("schema_json", string("Raw text of fedramp-consolidated-rules.schema.json.")),
            ("minified", boolean("Whether profile_json is the minified variant (default: false).")),
            ("expected_schema_sha256", string("Optional pinned SHA-256 for schema_json.")),
            ("fetched_at", string("Optional RFC 3339 retrieval timestamp.")),
        ],
        &["manifest_json", "manifest_url", "profile_json", "schema_json"],
    )
}

fn generate_sdr_schema() -> Value {
    object(
        &[
            ("snapshot_json", string("JSON string of RuleSetSnapshot.")),
            ("overview_uri", string("Full URI of the Certification Package Overview document.")),
            ("version", string("Decision record / SDR version string.")),
            ("update_source", string("Author, team, or tool generating the record.")),
            (
                "selected_optional_rule_ids",
                json!({
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional list of MAY KSI rule IDs to include in the skeleton."
                }),
            ),
            ("updated_at", string("Optional RFC 3339 timestamp.")),
        ],
        &["snapshot_json", "overview_uri", "version", "update_source"],
    )
}

fn update_decision_schema() -> Value {
    object(
        &[
            ("decision_record_json", string("JSON string of DecisionRecord.")),
            ("rule_id", string("Rule ID to update (e.g. 'SDR-CSO-FRR' or 'KSI-CMT-LMC').")),
            (
                "implementation_status",
                json!({
                    "type": "string",
                    "enum": ["implemented", "partially_implemented", "not_implemented", "not_applicable"]
                }),
            ),
            ("implementation_explanation", string("Explanation of how the rule is implemented.")),
            ("not_implemented_reason", string("Optional reason if not or partially implemented.")),
            ("customer_risk", string("Optional resulting customer risk if not or partially implemented.")),
            (
                "validation_statements",
                json!({ "type": "array", "items": { "type": "string" } }),
            ),
            (
                "assessment_statements",
                json!({ "type": "array", "items": { "type": "string" } }),
            ),
            (
                "tests",
                json!({ "type": "array", "items": { "type": "string" } }),
            ),
            (
                "evidence_json",
                string("Optional JSON array of EvidenceReference objects."),
            ),
            ("updated_by", string("Author or source performing the update.")),
            ("last_updated", string("Optional RFC 3339 timestamp.")),
        ],
        &[
            "decision_record_json",
            "rule_id",
            "implementation_status",
            "implementation_explanation",
            "updated_by",
        ],
    )
}

fn validate_package_schema() -> Value {
    object(
        &[
            ("snapshot_json", string("JSON string of RuleSetSnapshot.")),
            ("decision_record_json", string("JSON string of DecisionRecord.")),
            ("sdr_json", string("JSON string of projected FedRAMP SDR JSON.")),
            ("sdr_schema_json", string("Raw text of fedramp-security-decision-record-schema-2026-06-24.json.")),
            ("common_schema_json", string("Raw text of fedramp-common-definitions-schema-2026-06-24.json.")),
            ("cpo_json", string("Optional JSON string of FedRAMP CPO JSON.")),
            ("cpo_schema_json", string("Optional raw text of fedramp-certification-package-overview-schema-2026-06-24.json.")),
            (
                "web_headers",
                json!({
                    "type": "object",
                    "description": "Optional HTTP response headers to verify FRC-CSO-JSN web compatibility."
                }),
            ),
            ("executed_at", string("Optional RFC 3339 timestamp.")),
        ],
        &[
            "snapshot_json",
            "decision_record_json",
            "sdr_json",
            "sdr_schema_json",
            "common_schema_json",
        ],
    )
}

fn render_markdown_schema() -> Value {
    object(
        &[
            ("decision_record_json", string("JSON string of DecisionRecord.")),
            ("sdr_json", string("JSON string of FedRAMP SDR JSON.")),
            ("cpo_json", string("Optional JSON string of CertificationPackageOverview struct.")),
            ("generated_at", string("Optional RFC 3339 generation timestamp.")),
        ],
        &["decision_record_json", "sdr_json"],
    )
}

fn build_manifest_schema() -> Value {
    object(
        &[
            ("bundle_id", string("Unique bundle identifier.")),
            ("submission_id", string("Optional submission ID for soraneSend binding.")),
            ("decision_record_json", string("JSON string of DecisionRecord.")),
            ("sdr_json", string("JSON string of projected FedRAMP SDR JSON.")),
            ("markdown", string("Rendered Markdown string derived from the SDR.")),
            ("validation_report_json", string("Optional JSON string of ComplianceValidationReport.")),
            (
                "evidence_mode",
                json!({
                    "type": "string",
                    "enum": ["uri-reference-only", "bundled", "hybrid"]
                }),
            ),
            (
                "stage",
                json!({
                    "type": "string",
                    "enum": ["received", "verified", "formally_submitted"]
                }),
            ),
            ("created_at", string("Optional RFC 3339 timestamp.")),
        ],
        &["bundle_id", "decision_record_json", "sdr_json", "markdown"],
    )
}

fn diff_rulesets_schema() -> Value {
    object(
        &[
            ("old_snapshot_json", string("JSON string of the previous RuleSetSnapshot.")),
            ("new_snapshot_json", string("JSON string of the new RuleSetSnapshot.")),
            ("decision_record_json", string("Optional JSON string of an existing DecisionRecord for impact assessment.")),
        ],
        &["old_snapshot_json", "new_snapshot_json"],
    )
}

fn export_bundle_schema() -> Value {
    object(
        &[
            ("output_dir_path", string("Output directory inside allow_dirs for the exported bundle files.")),
            ("bundle_id", string("Unique bundle identifier.")),
            ("decision_record_json", string("JSON string of DecisionRecord.")),
            ("sdr_json", string("JSON string of projected FedRAMP SDR JSON.")),
            ("cpo_struct_json", string("Optional JSON string of CertificationPackageOverview struct.")),
            ("validation_report_json", string("Optional JSON string of ComplianceValidationReport.")),
            (
                "evidence_mode",
                json!({
                    "type": "string",
                    "enum": ["uri-reference-only", "bundled", "hybrid"]
                }),
            ),
            ("export_pdf", boolean("If true on native targets, also render sdr.pdf via typeset PDF export.")),
            ("created_at", string("Optional RFC 3339 timestamp.")),
        ],
        &["output_dir_path", "bundle_id", "decision_record_json", "sdr_json"],
    )
}

fn parse_str_list(args: &Value, key: &str) -> Result<Vec<String>, ToolError> {
    let Some(raw) = args.get(key) else {
        return Ok(Vec::new());
    };
    let arr = raw
        .as_array()
        .ok_or_else(|| ToolError::invalid(format!("{key} must be an array of strings")))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item
            .as_str()
            .ok_or_else(|| ToolError::invalid(format!("{key} entries must be strings")))?;
        out.push(s.to_string());
    }
    Ok(out)
}

fn parse_evidence_mode(raw: Option<&str>) -> Result<EvidenceBundleMode, ToolError> {
    match raw.unwrap_or("uri-reference-only") {
        "uri-reference-only" => Ok(EvidenceBundleMode::UriReferenceOnly),
        "bundled" => Ok(EvidenceBundleMode::Bundled),
        "hybrid" => Ok(EvidenceBundleMode::Hybrid),
        other => Err(ToolError::invalid(format!(
            "unsupported evidence_mode '{other}'"
        ))),
    }
}

fn parse_stage(raw: Option<&str>) -> Result<SubmissionStage, ToolError> {
    match raw.unwrap_or("verified") {
        "received" => Ok(SubmissionStage::Received),
        "verified" => Ok(SubmissionStage::Verified),
        "formally_submitted" => Ok(SubmissionStage::FormallySubmitted),
        other => Err(ToolError::invalid(format!("unsupported stage '{other}'"))),
    }
}

fn run_import_ismap(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let manifest_json = args.str_arg("manifest_json")?;
    let manifest_url = args.str_arg("manifest_url")?;
    let profile_key = args.opt_str("profile")?.unwrap_or("ismap-liu");
    let profile_json = args.str_arg("profile_json")?;
    let schema_json = args.str_arg("schema_json")?;
    let expected_schema_sha256 = args.opt_str("expected_schema_sha256")?;
    let now = clock::now_utc();
    let fetched_at = args.opt_str("fetched_at")?.unwrap_or(&now);

    let snapshot = import_ismap_profile(&IsmapImportRequest {
        manifest_bytes: manifest_json.as_bytes(),
        manifest_url,
        profile_key,
        profile_bytes: profile_json.as_bytes(),
        schema_bytes: schema_json.as_bytes(),
        expected_schema_sha256,
        fetched_at,
    })
    .map_err(|e| ToolError::invalid(e.to_string()))?;

    serde_json::to_value(snapshot).map_err(|e| ToolError::new("internal", e.to_string()))
}

fn run_import_cr26(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let manifest_json = args.str_arg("manifest_json")?;
    let manifest_url = args.str_arg("manifest_url")?;
    let profile_key = args.opt_str("profile")?.unwrap_or("20x-a");
    let profile_json = args.str_arg("profile_json")?;
    let schema_json = args.str_arg("schema_json")?;
    let use_minified = args.opt_bool("minified")?.unwrap_or(false);
    let expected_schema_sha256 = args.opt_str("expected_schema_sha256")?;
    let now = clock::now_utc();
    let fetched_at = args.opt_str("fetched_at")?.unwrap_or(&now);

    let snapshot = import_cr26_profile(&Cr26ImportRequest {
        manifest_bytes: manifest_json.as_bytes(),
        manifest_url,
        profile_key,
        profile_bytes: profile_json.as_bytes(),
        use_minified,
        schema_bytes: schema_json.as_bytes(),
        expected_schema_sha256,
        fetched_at,
    })
    .map_err(|e| ToolError::invalid(e.to_string()))?;

    serde_json::to_value(snapshot).map_err(|e| ToolError::new("internal", e.to_string()))
}

fn run_generate_sdr(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let snapshot: RuleSetSnapshot = serde_json::from_str(args.str_arg("snapshot_json")?)
        .map_err(|e| ToolError::invalid(format!("invalid snapshot_json: {e}")))?;
    let overview_uri = args.str_arg("overview_uri")?;
    let version = args.str_arg("version")?;
    let update_source = args.str_arg("update_source")?;
    let now = clock::now_utc();
    let updated_at = args.opt_str("updated_at")?.unwrap_or(&now);
    let selected_optional_rule_ids = args.get("selected_optional_rule_ids").map(|_| {
        parse_str_list(args, "selected_optional_rule_ids")
            .map(|list| list.into_iter().collect::<BTreeSet<String>>())
    }).transpose()?;

    let record = generate_decision_record_skeleton(
        &snapshot,
        &SkeletonOptions {
            version: version.to_string(),
            last_updated: updated_at.to_string(),
            update_source: update_source.to_string(),
            overview_uri: overview_uri.to_string(),
            selected_optional_rule_ids,
        },
    );
    let sdr_json = to_fedramp_sdr_json(&record);
    Ok(json!({
        "decision_record": record,
        "fedramp_sdr_json": sdr_json,
    }))
}

fn run_update_decision(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let mut record: DecisionRecord = serde_json::from_str(args.str_arg("decision_record_json")?)
        .map_err(|e| ToolError::invalid(format!("invalid decision_record_json: {e}")))?;
    let rule_id = args.str_arg("rule_id")?.to_string();
    let status: ImplementationStatus =
        serde_json::from_value(Value::String(args.str_arg("implementation_status")?.to_string()))
            .map_err(|e| ToolError::invalid(format!("invalid implementation_status: {e}")))?;
    let implementation_explanation = args.str_arg("implementation_explanation")?.to_string();
    let not_implemented_reason = args.opt_str("not_implemented_reason")?.map(str::to_string);
    let customer_risk = args.opt_str("customer_risk")?.map(str::to_string);
    let validation_statements = parse_str_list(args, "validation_statements")?;
    let assessment_statements = parse_str_list(args, "assessment_statements")?;
    let tests = parse_str_list(args, "tests")?;
    let evidence: Vec<EvidenceReference> = if let Some(ev_raw) = args.opt_str("evidence_json")? {
        serde_json::from_str(ev_raw)
            .map_err(|e| ToolError::invalid(format!("invalid evidence_json: {e}")))?
    } else {
        Vec::new()
    };
    let updated_by = args.str_arg("updated_by")?.to_string();
    let now = clock::now_utc();
    let last_updated = args.opt_str("last_updated")?.unwrap_or(&now).to_string();

    update_rule_decision(
        &mut record,
        RuleDecisionUpdate {
            rule_id,
            implementation_status: status,
            implementation_explanation,
            not_implemented_reason,
            customer_risk,
            validation_statements,
            assessment_statements,
            tests,
            evidence,
            last_updated,
            updated_by,
        },
    )
    .map_err(|e| ToolError::invalid(e.to_string()))?;

    let sdr_json = to_fedramp_sdr_json(&record);
    Ok(json!({
        "decision_record": record,
        "fedramp_sdr_json": sdr_json,
    }))
}

fn run_validate_package(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let snapshot: RuleSetSnapshot = serde_json::from_str(args.str_arg("snapshot_json")?)
        .map_err(|e| ToolError::invalid(format!("invalid snapshot_json: {e}")))?;
    let record: DecisionRecord = serde_json::from_str(args.str_arg("decision_record_json")?)
        .map_err(|e| ToolError::invalid(format!("invalid decision_record_json: {e}")))?;
    let sdr_json: Value = serde_json::from_str(args.str_arg("sdr_json")?)
        .map_err(|e| ToolError::invalid(format!("invalid sdr_json: {e}")))?;
    let sdr_schema_json = args.str_arg("sdr_schema_json")?;
    let common_schema_json = args.str_arg("common_schema_json")?;
    let now = clock::now_utc();
    let executed_at = args.opt_str("executed_at")?.unwrap_or(&now);

    let web_headers: Option<BTreeMap<String, String>> =
        if let Some(obj) = args.get("web_headers").and_then(Value::as_object) {
            let mut map = BTreeMap::new();
            for (k, v) in obj {
                if let Some(vs) = v.as_str() {
                    map.insert(k.clone(), vs.to_string());
                }
            }
            Some(map)
        } else {
            None
        };

    let mut report = validate_fedramp_sdr(
        &snapshot,
        &record,
        &sdr_json,
        sdr_schema_json.as_bytes(),
        common_schema_json.as_bytes(),
        web_headers.as_ref(),
        executed_at,
    );

    if let (Some(cpo_raw), Some(cpo_schema_raw)) =
        (args.opt_str("cpo_json")?, args.opt_str("cpo_schema_json")?)
    {
        let cpo_json: Value = serde_json::from_str(cpo_raw)
            .map_err(|e| ToolError::invalid(format!("invalid cpo_json: {e}")))?;
        let cpo_res = validate_fedramp_cpo(
            &cpo_json,
            cpo_schema_raw.as_bytes(),
            common_schema_json.as_bytes(),
        );
        for issue in &cpo_res.issues {
            if let Some(id) = &issue.rule_id {
                report
                    .issues_by_rule_id
                    .entry(id.clone())
                    .or_default()
                    .push(issue.clone());
            }
        }
        report.cpo_schema_validation = Some(cpo_res);
    }

    serde_json::to_value(report).map_err(|e| ToolError::new("internal", e.to_string()))
}

fn run_render_markdown(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let record: DecisionRecord = serde_json::from_str(args.str_arg("decision_record_json")?)
        .map_err(|e| ToolError::invalid(format!("invalid decision_record_json: {e}")))?;
    let sdr_json: Value = serde_json::from_str(args.str_arg("sdr_json")?)
        .map_err(|e| ToolError::invalid(format!("invalid sdr_json: {e}")))?;
    let now = clock::now_utc();
    let generated_at = args.opt_str("generated_at")?.unwrap_or(&now);

    let sdr_doc = render_sdr_markdown(&record, &sdr_json, generated_at, TOOL_VERSION);
    let mut out = json!({
        "sdr": sdr_doc,
    });
    if let Some(cpo_raw) = args.opt_str("cpo_json")? {
        let cpo: CertificationPackageOverview = serde_json::from_str(cpo_raw)
            .map_err(|e| ToolError::invalid(format!("invalid cpo_json: {e}")))?;
        let cpo_json = cpo.to_fedramp_cpo_json(&record.metadata.ruleset_binding);
        let cpo_doc = render_cpo_markdown(
            &cpo,
            &cpo_json,
            &record.metadata.ruleset_binding,
            generated_at,
            TOOL_VERSION,
        );
        out["cpo"] = serde_json::to_value(cpo_doc)
            .map_err(|e| ToolError::new("internal", e.to_string()))?;
    }
    Ok(out)
}

fn run_build_manifest(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let bundle_id = args.str_arg("bundle_id")?;
    let record_raw = args.str_arg("decision_record_json")?;
    let sdr_raw = args.str_arg("sdr_json")?;
    let markdown = args.str_arg("markdown")?;
    let evidence_mode = parse_evidence_mode(args.opt_str("evidence_mode")?)?;
    let stage = parse_stage(args.opt_str("stage")?)?;
    let now = clock::now_utc();
    let created_at = args.opt_str("created_at")?.unwrap_or(&now);

    let record: DecisionRecord = serde_json::from_str(record_raw)
        .map_err(|e| ToolError::invalid(format!("invalid decision_record_json: {e}")))?;
    let binding = &record.metadata.ruleset_binding;

    let mut artifacts = vec![
        ArtifactDigest {
            role: "decision_record".to_string(),
            path_or_uri: "decision-record.json".to_string(),
            media_type: "application/json".to_string(),
            sha256: sha256_hex(record_raw.as_bytes()),
            bytes: record_raw.len(),
            schema_url: None,
            schema_sha256: None,
            bundled: true,
        },
        ArtifactDigest {
            role: "fedramp_sdr".to_string(),
            path_or_uri: "sdr.json".to_string(),
            media_type: "application/json".to_string(),
            sha256: sha256_hex(sdr_raw.as_bytes()),
            bytes: sdr_raw.len(),
            schema_url: Some(sorane_compliance::FEDRAMP_SDR_SCHEMA_ID.to_string()),
            schema_sha256: None,
            bundled: true,
        },
        ArtifactDigest {
            role: "sdr_markdown".to_string(),
            path_or_uri: "sdr.md".to_string(),
            media_type: "text/markdown".to_string(),
            sha256: sha256_hex(markdown.as_bytes()),
            bytes: markdown.len(),
            schema_url: None,
            schema_sha256: None,
            bundled: true,
        },
        ArtifactDigest {
            role: "ruleset_profile".to_string(),
            path_or_uri: binding.source_url.clone(),
            media_type: "application/json".to_string(),
            sha256: binding.profile_sha256.clone(),
            bytes: 0,
            schema_url: Some(binding.schema_url.clone()),
            schema_sha256: Some(binding.schema_sha256.clone()),
            bundled: false,
        },
    ];

    let validation_summary = if let Some(rep_raw) = args.opt_str("validation_report_json")? {
        let rep: sorane_compliance::ComplianceValidationReport = serde_json::from_str(rep_raw)
            .map_err(|e| ToolError::invalid(format!("invalid validation_report_json: {e}")))?;
        let rep_sha = sha256_hex(rep_raw.as_bytes());
        artifacts.push(ArtifactDigest {
            role: "validation_report".to_string(),
            path_or_uri: "validation-report.json".to_string(),
            media_type: "application/json".to_string(),
            sha256: rep_sha.clone(),
            bytes: rep_raw.len(),
            schema_url: None,
            schema_sha256: None,
            bundled: true,
        });
        Some(BundleValidationSummary {
            executed_at: rep.executed_at.clone(),
            schema_valid: rep.schema_validation.valid,
            policy_valid: rep.rule_policy_validation.valid,
            web_compat_valid: rep.web_compatibility_validation.as_ref().map(|w| w.valid),
            validation_report_sha256: rep_sha,
            issue_count: rep.total_issue_count(),
        })
    } else {
        None
    };

    let manifest = build_evidence_bundle_manifest(
        bundle_id,
        created_at,
        TOOL_NAME,
        TOOL_VERSION,
        evidence_mode,
        &record,
        artifacts,
        validation_summary,
        &BTreeMap::new(),
    );
    let manifest_sha256 = manifest.canonical_sha256();
    let submission_id = args.opt_str("submission_id")?.unwrap_or(bundle_id);
    let submission = build_submission_binding(submission_id, created_at, &manifest, stage);

    Ok(json!({
        "manifest": manifest,
        "manifest_sha256": manifest_sha256,
        "submission_binding": submission,
    }))
}

fn run_diff_rulesets(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let old: RuleSetSnapshot = serde_json::from_str(args.str_arg("old_snapshot_json")?)
        .map_err(|e| ToolError::invalid(format!("invalid old_snapshot_json: {e}")))?;
    let new: RuleSetSnapshot = serde_json::from_str(args.str_arg("new_snapshot_json")?)
        .map_err(|e| ToolError::invalid(format!("invalid new_snapshot_json: {e}")))?;
    let diff = diff_rule_sets(&old, &new);
    let mut out = json!({ "diff": diff });
    if let Some(rec_raw) = args.opt_str("decision_record_json")? {
        let record: DecisionRecord = serde_json::from_str(rec_raw)
            .map_err(|e| ToolError::invalid(format!("invalid decision_record_json: {e}")))?;
        let impacts = assess_decision_record_impact(&diff, &record);
        out["impacts"] = serde_json::to_value(impacts)
            .map_err(|e| ToolError::new("internal", e.to_string()))?;
    }
    Ok(out)
}

fn write_bundle_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<String, ToolError> {
    let path = dir.join(name);
    fs::write(&path, bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", path.display())))?;
    Ok(paths::shown(&path))
}

fn run_export_bundle(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let raw_dir = args.str_arg("output_dir_path")?;
    let out_dir = paths::resolve_output_dir(&service.allow_dirs, raw_dir)?;
    fs::create_dir_all(&out_dir)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_dir.display())))?;
    let bundle_id = args.str_arg("bundle_id")?;
    let record_raw = args.str_arg("decision_record_json")?;
    let sdr_raw = args.str_arg("sdr_json")?;
    let evidence_mode = parse_evidence_mode(args.opt_str("evidence_mode")?)?;
    let export_pdf = args.opt_bool("export_pdf")?.unwrap_or(false);
    let now = clock::now_utc();
    let created_at = args.opt_str("created_at")?.unwrap_or(&now);

    let record: DecisionRecord = serde_json::from_str(record_raw)
        .map_err(|e| ToolError::invalid(format!("invalid decision_record_json: {e}")))?;
    let sdr_val: Value = serde_json::from_str(sdr_raw)
        .map_err(|e| ToolError::invalid(format!("invalid sdr_json: {e}")))?;
    let sdr_rendered = render_sdr_markdown(&record, &sdr_val, created_at, TOOL_VERSION);

    let mut written_files = Vec::new();
    let mut artifacts = Vec::new();

    written_files.push(write_bundle_file(
        &out_dir,
        "decision-record.json",
        record_raw.as_bytes(),
    )?);
    artifacts.push(ArtifactDigest {
        role: "decision_record".to_string(),
        path_or_uri: "decision-record.json".to_string(),
        media_type: "application/json".to_string(),
        sha256: sha256_hex(record_raw.as_bytes()),
        bytes: record_raw.len(),
        schema_url: None,
        schema_sha256: None,
        bundled: true,
    });

    written_files.push(write_bundle_file(&out_dir, "sdr.json", sdr_raw.as_bytes())?);
    artifacts.push(ArtifactDigest {
        role: "fedramp_sdr".to_string(),
        path_or_uri: "sdr.json".to_string(),
        media_type: "application/json".to_string(),
        sha256: sha256_hex(sdr_raw.as_bytes()),
        bytes: sdr_raw.len(),
        schema_url: Some(sorane_compliance::FEDRAMP_SDR_SCHEMA_ID.to_string()),
        schema_sha256: None,
        bundled: true,
    });

    written_files.push(write_bundle_file(
        &out_dir,
        "sdr.md",
        sdr_rendered.markdown.as_bytes(),
    )?);
    artifacts.push(ArtifactDigest {
        role: "sdr_markdown".to_string(),
        path_or_uri: "sdr.md".to_string(),
        media_type: "text/markdown".to_string(),
        sha256: sdr_rendered.markdown_sha256.clone(),
        bytes: sdr_rendered.markdown.len(),
        schema_url: None,
        schema_sha256: None,
        bundled: true,
    });

    if let Some(cpo_struct_raw) = args.opt_str("cpo_struct_json")? {
        let cpo: CertificationPackageOverview = serde_json::from_str(cpo_struct_raw)
            .map_err(|e| ToolError::invalid(format!("invalid cpo_struct_json: {e}")))?;
        let cpo_json = cpo.to_fedramp_cpo_json(&record.metadata.ruleset_binding);
        let cpo_bytes = serde_json::to_vec_pretty(&cpo_json)
            .map_err(|e| ToolError::new("internal", e.to_string()))?;
        let cpo_md = render_cpo_markdown(
            &cpo,
            &cpo_json,
            &record.metadata.ruleset_binding,
            created_at,
            TOOL_VERSION,
        );
        written_files.push(write_bundle_file(&out_dir, "cpo.json", &cpo_bytes)?);
        written_files.push(write_bundle_file(
            &out_dir,
            "cpo.md",
            cpo_md.markdown.as_bytes(),
        )?);
        artifacts.push(ArtifactDigest {
            role: "fedramp_cpo".to_string(),
            path_or_uri: "cpo.json".to_string(),
            media_type: "application/json".to_string(),
            sha256: sha256_hex(&cpo_bytes),
            bytes: cpo_bytes.len(),
            schema_url: Some(sorane_compliance::FEDRAMP_CPO_SCHEMA_ID.to_string()),
            schema_sha256: None,
            bundled: true,
        });
        artifacts.push(ArtifactDigest {
            role: "cpo_markdown".to_string(),
            path_or_uri: "cpo.md".to_string(),
            media_type: "text/markdown".to_string(),
            sha256: cpo_md.markdown_sha256,
            bytes: cpo_md.markdown.len(),
            schema_url: None,
            schema_sha256: None,
            bundled: true,
        });
    }

    let validation_summary = if let Some(rep_raw) = args.opt_str("validation_report_json")? {
        let rep: sorane_compliance::ComplianceValidationReport = serde_json::from_str(rep_raw)
            .map_err(|e| ToolError::invalid(format!("invalid validation_report_json: {e}")))?;
        let rep_sha = sha256_hex(rep_raw.as_bytes());
        written_files.push(write_bundle_file(
            &out_dir,
            "validation-report.json",
            rep_raw.as_bytes(),
        )?);
        artifacts.push(ArtifactDigest {
            role: "validation_report".to_string(),
            path_or_uri: "validation-report.json".to_string(),
            media_type: "application/json".to_string(),
            sha256: rep_sha.clone(),
            bytes: rep_raw.len(),
            schema_url: None,
            schema_sha256: None,
            bundled: true,
        });
        Some(BundleValidationSummary {
            executed_at: rep.executed_at.clone(),
            schema_valid: rep.schema_validation.valid,
            policy_valid: rep.rule_policy_validation.valid,
            web_compat_valid: rep.web_compatibility_validation.as_ref().map(|w| w.valid),
            validation_report_sha256: rep_sha,
            issue_count: rep.total_issue_count(),
        })
    } else {
        None
    };

    let mut sdr_pdf_page_count: Option<usize> = None;
    #[cfg(not(target_arch = "wasm32"))]
    if export_pdf {
        let fonts = ibis_formats::typeset::load_auto_fonts();
        if fonts.is_empty() {
            return Err(ToolError::invalid(
                "SDR PDF export requires available system/bundled fonts, but load_auto_fonts() returned empty",
            ));
        }
        let opts = ibis_formats::typeset::TypesetPdfOptions {
            title: Some("Security Decision Record"),
            lang: Some("en"),
            ..ibis_formats::typeset::TypesetPdfOptions::default()
        };
        let pdf_out = ibis_formats::typeset::render_markdown_to_typeset_pdf(
            &sdr_rendered.markdown,
            &fonts,
            &opts,
        )
        .map_err(|e| ToolError::invalid(format!("SDR PDF export failed: {e}")))?;
        sdr_pdf_page_count = Some(pdf_out.page_count);
        written_files.push(write_bundle_file(&out_dir, "sdr.pdf", &pdf_out.pdf_bytes)?);
        artifacts.push(ArtifactDigest {
            role: "sdr_pdf".to_string(),
            path_or_uri: "sdr.pdf".to_string(),
            media_type: "application/pdf".to_string(),
            sha256: sha256_hex(&pdf_out.pdf_bytes),
            bytes: pdf_out.pdf_bytes.len(),
            schema_url: None,
            schema_sha256: None,
            bundled: true,
        });
    }
    #[cfg(target_arch = "wasm32")]
    if export_pdf {
        let _ = &mut sdr_pdf_page_count;
        return Err(ToolError::invalid("PDF export is unavailable in the browser build"));
    }

    let manifest = build_evidence_bundle_manifest(
        bundle_id,
        created_at,
        TOOL_NAME,
        TOOL_VERSION,
        evidence_mode,
        &record,
        artifacts,
        validation_summary,
        &BTreeMap::new(),
    );
    let manifest_sha256 = manifest.canonical_sha256();
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| ToolError::new("internal", e.to_string()))?;
    written_files.push(write_bundle_file(
        &out_dir,
        "evidence-bundle-manifest.json",
        &manifest_bytes,
    )?);

    let mut out = json!({
        "output_dir": paths::shown(&out_dir),
        "manifest_sha256": manifest_sha256,
        "written_files": written_files,
    });
    if let Some(pages) = sdr_pdf_page_count {
        out["sdr_pdf_page_count"] = json!(pages);
    }
    Ok(out)
}

fn run_verify_jades(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let compact_jades = args.str_arg("compact_jades")?;
    let kind = args.str_arg("kind")?;
    let cert_b64s = parse_str_list(args, "authorized_certs_b64")?;
    let mut cert_ders = Vec::with_capacity(cert_b64s.len());
    for (idx, b64) in cert_b64s.iter().enumerate() {
        let der = sorane_trust::decode_standard_base64(b64).ok_or_else(|| {
            ToolError::invalid(format!("authorized_certs_b64[{idx}] is not valid Base64"))
        })?;
        cert_ders.push(der);
    }
    let cert_refs: Vec<&[u8]> = cert_ders.iter().map(Vec::as_slice).collect();

    match kind {
        "manifest" => {
            let verified = verify_manifest_jades(compact_jades, &cert_refs)
                .map_err(|e| ToolError::invalid(e.to_string()))?;
            serde_json::to_value(verified).map_err(|e| ToolError::new("internal", e.to_string()))
        }
        "receipt" => {
            let verified = verify_receipt_jades(compact_jades, &cert_refs)
                .map_err(|e| ToolError::invalid(e.to_string()))?;
            serde_json::to_value(verified).map_err(|e| ToolError::new("internal", e.to_string()))
        }
        other => Err(ToolError::invalid(format!(
            "unsupported JAdES kind '{other}' (expected 'manifest' or 'receipt')"
        ))),
    }
}

fn run_verify_asice(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let asice_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["asice", "asics", "zip"],
        true,
    )?;
    let asice_bytes = fs::read(&asice_path)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", asice_path.display())))?;

    let anchor_paths = parse_str_list(args, "trust_anchor_paths")?;
    let mut anchors = Vec::with_capacity(anchor_paths.len());
    for raw in &anchor_paths {
        let p = paths::resolve(&service.allow_dirs, raw, &["der", "cer", "crt"], true)?;
        let der = fs::read(&p)
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", p.display())))?;
        anchors.push(der);
    }

    let validation_time_unix = args
        .get("validation_time_unix")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| clock::unix_seconds().max(0) as u64);
    let include_etsi = args.opt_bool("include_etsi_report_xml")?.unwrap_or(true);

    let report = verify_compliance_asice_container(&asice_bytes, &anchors, validation_time_unix)
        .map_err(|e| ToolError::invalid(e.to_string()))?;

    let mut out = json!({
        "valid_integrity": report.valid_integrity,
        "container_kind": report.container_kind,
        "signature_count": report.signature_count,
        "covered_entries": report.covered_entries,
        "uncovered_entries": report.uncovered_entries,
        "asic_report": report.asic_report,
    });
    if include_etsi {
        out["etsi_validation_report_xml"] = Value::String(report.etsi_validation_report_xml);
    }
    Ok(out)
}
