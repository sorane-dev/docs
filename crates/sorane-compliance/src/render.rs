// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Deterministic human-readable Markdown generation from canonical machine-readable
//! compliance records, embedding ruleset version and source SHA-256 provenance.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::core::{DecisionRecord, ImplementationStatus, RuleDecision, RuleSetBinding};
use crate::fedramp_cr26::CertificationPackageOverview;
use crate::hash::{canonical_json_sha256, sha256_hex};

/// Human-readable Markdown output bound back to its canonical JSON source digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderedDocument {
    pub markdown: String,
    pub source_sha256: String,
    pub markdown_sha256: String,
    pub generated_at: String,
}

/// Render a human-readable Security Decision Record Markdown document from the
/// canonical [`DecisionRecord`] and its projected FedRAMP SDR JSON.
pub fn render_sdr_markdown(
    record: &DecisionRecord,
    sdr_json: &Value,
    generated_at: &str,
    tool_version: &str,
) -> RenderedDocument {
    let record_sha256 =
        canonical_json_sha256(&serde_json::to_value(record).expect("record serializes"));
    let sdr_sha256 = canonical_json_sha256(sdr_json);
    let binding = &record.metadata.ruleset_binding;

    let mut md = String::new();
    md.push_str("# Security Decision Record (Generated View)\n\n");
    md.push_str(
        "> Generated from the canonical machine-readable decision record JSON. \
         Do not edit this document directly; update the JSON source and regenerate.\n\n",
    );

    md.push_str("## Ruleset & Source Provenance\n\n");
    md.push_str("| Field | Value |\n| --- | --- |\n");
    push_kv(&mut md, "Baseline", &binding.baseline);
    push_kv(&mut md, "Rules Release", &binding.release);
    push_kv(&mut md, "Rules Version", &binding.version);
    push_kv(&mut md, "Profile", &binding.profile);
    push_kv(&mut md, "Source URL", &binding.source_url);
    push_kv(&mut md, "Manifest URL", &binding.manifest_url);
    push_kv(&mut md, "Manifest SHA-256", &format!("`{}`", binding.manifest_sha256));
    push_kv(&mut md, "Profile JSON SHA-256", &format!("`{}`", binding.profile_sha256));
    push_kv(&mut md, "Rules Schema URL", &binding.schema_url);
    push_kv(&mut md, "Rules Schema SHA-256", &format!("`{}`", binding.schema_sha256));
    push_kv(&mut md, "Rules Fetched At", &binding.fetched_at);
    push_kv(&mut md, "SDR Version", &record.metadata.version);
    push_kv(&mut md, "SDR Last Updated", &record.metadata.last_updated);
    push_kv(&mut md, "SDR Update Source", &record.metadata.update_source);
    push_kv(&mut md, "Package Overview URI", &record.metadata.overview_uri);
    push_kv(
        &mut md,
        "Canonical Decision Record SHA-256",
        &format!("`{record_sha256}`"),
    );
    push_kv(
        &mut md,
        "FedRAMP SDR JSON SHA-256",
        &format!("`{sdr_sha256}`"),
    );
    push_kv(&mut md, "Generated At", generated_at);
    push_kv(&mut md, "Generator", tool_version);
    md.push('\n');

    // Implementation status summary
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

    md.push_str("## Summary\n\n");
    md.push_str("| Status | Count |\n| --- | ---: |\n");
    md.push_str(&format!("| Implemented | {implemented} |\n"));
    md.push_str(&format!("| Partially Implemented | {partial} |\n"));
    md.push_str(&format!("| Not Implemented | {not_impl} |\n"));
    md.push_str(&format!("| Not Applicable | {na} |\n"));
    md.push_str(&format!("| **Total** | **{}** |\n\n", record.decisions.len()));

    let frr: Vec<&RuleDecision> = record
        .decisions
        .iter()
        .filter(|d| d.category == "FRR")
        .collect();
    if !frr.is_empty() {
        md.push_str("## FedRAMP Rules (FRR)\n\n");
        for d in frr {
            push_decision_section(&mut md, d);
        }
    }

    let ksi: Vec<&RuleDecision> = record
        .decisions
        .iter()
        .filter(|d| d.category == "KSI")
        .collect();
    if !ksi.is_empty() {
        md.push_str("## Key Security Indicators (KSI)\n\n");
        for d in ksi {
            push_decision_section(&mut md, d);
        }
    }

    let other: Vec<&RuleDecision> = record
        .decisions
        .iter()
        .filter(|d| d.category != "FRR" && d.category != "KSI")
        .collect();
    if !other.is_empty() {
        md.push_str("## Additional Controls\n\n");
        for d in other {
            push_decision_section(&mut md, d);
        }
    }

    let markdown_sha256 = sha256_hex(md.as_bytes());
    RenderedDocument {
        markdown: md,
        source_sha256: record_sha256,
        markdown_sha256,
        generated_at: generated_at.to_string(),
    }
}

/// Render a human-readable Certification Package Overview Markdown document.
pub fn render_cpo_markdown(
    cpo: &CertificationPackageOverview,
    cpo_json: &Value,
    binding: &RuleSetBinding,
    generated_at: &str,
    tool_version: &str,
) -> RenderedDocument {
    let source_sha256 = canonical_json_sha256(cpo_json);
    let mut md = String::new();
    md.push_str(&format!(
        "# Certification Package Overview: {} (Generated View)\n\n",
        cpo.service_name
    ));
    md.push_str(
        "> Generated from the canonical Certification Package Overview JSON. \
         Do not edit this document directly; update the JSON source and regenerate.\n\n",
    );

    md.push_str("## Ruleset & Source Provenance\n\n");
    md.push_str("| Field | Value |\n| --- | --- |\n");
    push_kv(&mut md, "Baseline", &binding.baseline);
    push_kv(&mut md, "Rules Release", &binding.release);
    push_kv(&mut md, "Profile", &binding.profile);
    push_kv(&mut md, "Profile JSON SHA-256", &format!("`{}`", binding.profile_sha256));
    push_kv(&mut md, "CPO JSON SHA-256", &format!("`{source_sha256}`"));
    push_kv(&mut md, "Generated At", generated_at);
    push_kv(&mut md, "Generator", tool_version);
    md.push('\n');

    md.push_str("## Service Identification\n\n");
    md.push_str("| Field | Value |\n| --- | --- |\n");
    push_kv(&mut md, "FedRAMP ID", &cpo.fedramp_package_id);
    push_kv(&mut md, "Provider", &cpo.provider_name);
    push_kv(&mut md, "Service", &format!("{} ({})", cpo.service_name, cpo.service_acronym));
    push_kv(
        &mut md,
        "Certification Profile",
        &format!(
            "{} {} Class {}",
            cpo.certification_type, cpo.certification_path, cpo.certification_class
        ),
    );
    push_kv(&mut md, "Service Model", &cpo.service_type.join(", "));
    push_kv(&mut md, "Deployment Model", &cpo.deployment_model);
    push_kv(&mut md, "Website", &cpo.website);
    md.push('\n');

    md.push_str(&format!("{}\n\n", cpo.service_description));

    if !cpo.contacts.is_empty() {
        md.push_str("## Contacts\n\n");
        md.push_str("| Type | Name | Email |\n| --- | --- | --- |\n");
        for c in &cpo.contacts {
            md.push_str(&format!(
                "| {} | {} | {} |\n",
                escape_cell(&c.contact_type),
                escape_cell(&c.contact_name),
                escape_cell(&c.contact_email)
            ));
        }
        md.push('\n');
    }

    if !cpo.certified_services.is_empty() {
        md.push_str("## Certified Services\n\n");
        for s in &cpo.certified_services {
            md.push_str(&format!("### {}\n\n{}\n\n", s.service_name, s.service_description));
        }
    }

    let markdown_sha256 = sha256_hex(md.as_bytes());
    RenderedDocument {
        markdown: md,
        source_sha256,
        markdown_sha256,
        generated_at: generated_at.to_string(),
    }
}

fn push_kv(md: &mut String, key: &str, value: &str) {
    md.push_str(&format!("| {} | {} |\n", escape_cell(key), escape_cell(value)));
}

fn escape_cell(value: &str) -> String {
    value.replace('|', "\\|").replace('\n', " ")
}

fn push_decision_section(md: &mut String, d: &RuleDecision) {
    md.push_str(&format!("### {} — {}\n\n", d.rule_id, d.name));
    md.push_str(&format!(
        "- **Force**: `{}` | **Status**: `{}` | **Updated**: `{}` by `{}`\n",
        d.force.as_str(),
        d.implementation_status.as_label(),
        d.last_updated,
        d.updated_by
    ));
    if !d.statement.trim().is_empty() {
        md.push_str(&format!("\n> {}\n", d.statement.trim().replace('\n', "\n> ")));
    }
    if !d.implementation_explanation.trim().is_empty() {
        md.push_str(&format!(
            "\n**Implementation**: {}\n",
            d.implementation_explanation.trim()
        ));
    }
    if let Some(reason) = d
        .not_implemented_reason
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        md.push_str(&format!("\n**Reason / Gap**: {}\n", reason.trim()));
    }
    if let Some(risk) = d.customer_risk.as_deref().filter(|s| !s.trim().is_empty()) {
        md.push_str(&format!("\n**Customer Risk**: {}\n", risk.trim()));
    }
    if !d.validation_statements.is_empty() {
        md.push_str("\n**Validation**:\n");
        for v in &d.validation_statements {
            md.push_str(&format!("- {v}\n"));
        }
    }
    if !d.assessment_statements.is_empty() {
        md.push_str("\n**Assessment / Verification**:\n");
        for a in &d.assessment_statements {
            md.push_str(&format!("- {a}\n"));
        }
    }
    if !d.evidence.is_empty() {
        md.push_str("\n**Evidence**:\n");
        for ev in &d.evidence {
            let hash_note = ev
                .sha256
                .as_deref()
                .map(|h| format!(" (sha256: `{h}`)"))
                .unwrap_or_default();
            md.push_str(&format!(
                "- [{}] {} — {}{}\n",
                ev.evidence_type, ev.description, ev.uri, hash_note
            ));
        }
    }
    md.push('\n');
}
