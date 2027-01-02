// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Evidence bundle manifest generation and digest verification.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::core::{DecisionRecord, DisclosureScope, RuleSetBinding};
use crate::hash::{canonical_json_sha256, sha256_eq, sha256_hex};

pub const EVIDENCE_BUNDLE_SCHEMA: &str = "sorane.compliance.evidence_bundle.v1";

/// Controls whether supporting evidence artifacts are referenced by URI,
/// bundled into the archive, or mixed according to disclosure scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EvidenceBundleMode {
    UriReferenceOnly,
    Bundled,
    Hybrid,
}

/// Cryptographic digest record for a single artifact in an evidence bundle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDigest {
    pub role: String,
    pub path_or_uri: String,
    pub media_type: String,
    pub sha256: String,
    pub bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_sha256: Option<String>,
    pub bundled: bool,
}

impl ArtifactDigest {
    /// Construct a bundled artifact digest directly from its raw bytes.
    pub fn bundled(
        role: impl Into<String>,
        path: impl Into<String>,
        media_type: impl Into<String>,
        bytes: &[u8],
        schema_url: Option<String>,
        schema_sha256: Option<String>,
    ) -> Self {
        Self {
            role: role.into(),
            path_or_uri: path.into(),
            media_type: media_type.into(),
            sha256: sha256_hex(bytes),
            bytes: bytes.len(),
            schema_url,
            schema_sha256,
            bundled: true,
        }
    }
}

/// Evidence item entry indexed in [`EvidenceBundleManifest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceManifestEntry {
    pub rule_ids: Vec<String>,
    pub uri: String,
    pub evidence_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retrieved_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundled_path: Option<String>,
    pub disclosure: DisclosureScope,
}

/// Compact summary of validation executed at bundle creation time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleValidationSummary {
    pub executed_at: String,
    pub schema_valid: bool,
    pub policy_valid: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_compat_valid: Option<bool>,
    pub validation_report_sha256: String,
    pub issue_count: usize,
}

impl BundleValidationSummary {
    /// Summarize a [`crate::validate::ComplianceValidationReport`] paired with its raw SHA-256.
    pub fn from_report(
        report: &crate::validate::ComplianceValidationReport,
        validation_report_sha256: String,
    ) -> Self {
        Self {
            executed_at: report.executed_at.clone(),
            schema_valid: report.schema_validation.valid,
            policy_valid: report.rule_policy_validation.valid,
            web_compat_valid: report
                .web_compatibility_validation
                .as_ref()
                .map(|w| w.valid),
            validation_report_sha256,
            issue_count: report.total_issue_count(),
        }
    }
}

/// Complete manifest binding ruleset version, schemas, SDR/CPO artifacts,
/// evidence references, validation summary, and generator version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceBundleManifest {
    pub schema: String,
    pub bundle_id: String,
    pub created_at: String,
    pub tool_name: String,
    pub tool_version: String,
    pub evidence_mode: EvidenceBundleMode,
    pub ruleset: RuleSetBinding,
    pub artifacts: Vec<ArtifactDigest>,
    pub evidence_items: Vec<EvidenceManifestEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_summary: Option<BundleValidationSummary>,
}

impl EvidenceBundleManifest {
    /// Compute deterministic canonical JSON SHA-256 of this manifest.
    pub fn canonical_sha256(&self) -> String {
        let value = serde_json::to_value(self).expect("manifest serialization cannot fail");
        canonical_json_sha256(&value)
    }
}

/// Construct an [`EvidenceBundleManifest`] from a decision record, artifact list,
/// and optional validation summary.
#[allow(clippy::too_many_arguments)]
pub fn build_evidence_bundle_manifest(
    bundle_id: &str,
    created_at: &str,
    tool_name: &str,
    tool_version: &str,
    evidence_mode: EvidenceBundleMode,
    record: &DecisionRecord,
    artifacts: Vec<ArtifactDigest>,
    validation_summary: Option<BundleValidationSummary>,
    bundled_evidence_paths: &BTreeMap<String, String>,
) -> EvidenceBundleManifest {
    // Group identical evidence URIs so multi-rule references appear once with all rule IDs.
    let mut by_uri: BTreeMap<String, EvidenceManifestEntry> = BTreeMap::new();
    for decision in &record.decisions {
        for ev in &decision.evidence {
            let entry = by_uri
                .entry(ev.uri.clone())
                .or_insert_with(|| EvidenceManifestEntry {
                    rule_ids: Vec::new(),
                    uri: ev.uri.clone(),
                    evidence_type: ev.evidence_type.clone(),
                    retrieved_at: ev.retrieved_at.clone(),
                    sha256: ev.sha256.clone(),
                    bundled_path: match evidence_mode {
                        EvidenceBundleMode::UriReferenceOnly => None,
                        EvidenceBundleMode::Bundled | EvidenceBundleMode::Hybrid => {
                            bundled_evidence_paths.get(&ev.uri).cloned()
                        }
                    },
                    disclosure: ev.disclosure,
                });
            if !entry.rule_ids.contains(&decision.rule_id) {
                entry.rule_ids.push(decision.rule_id.clone());
            }
        }
    }

    let evidence_items: Vec<EvidenceManifestEntry> = by_uri
        .into_values()
        .map(|mut e| {
            e.rule_ids.sort();
            e
        })
        .collect();

    EvidenceBundleManifest {
        schema: EVIDENCE_BUNDLE_SCHEMA.to_string(),
        bundle_id: bundle_id.to_string(),
        created_at: created_at.to_string(),
        tool_name: tool_name.to_string(),
        tool_version: tool_version.to_string(),
        evidence_mode,
        ruleset: record.metadata.ruleset_binding.clone(),
        artifacts,
        evidence_items,
        validation_summary,
    }
}

/// Outcome of verifying artifact bytes against an [`EvidenceBundleManifest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleVerificationResult {
    pub valid: bool,
    pub manifest_sha256: String,
    pub checked_roles: Vec<String>,
    pub missing_roles: Vec<String>,
    pub mismatched_roles: Vec<DigestMismatch>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DigestMismatch {
    pub role: String,
    pub expected_sha256: String,
    pub actual_sha256: String,
}

/// Re-hash supplied artifact bytes and verify every artifact entry in `manifest`.
pub fn verify_evidence_bundle_manifest(
    manifest: &EvidenceBundleManifest,
    artifact_bytes_by_role: &BTreeMap<String, &[u8]>,
) -> BundleVerificationResult {
    let mut checked_roles = Vec::new();
    let mut missing_roles = Vec::new();
    let mut mismatched_roles = Vec::new();

    for artifact in &manifest.artifacts {
        match artifact_bytes_by_role.get(&artifact.role) {
            None => missing_roles.push(artifact.role.clone()),
            Some(bytes) => {
                let actual = sha256_hex(bytes);
                if sha256_eq(&actual, &artifact.sha256) {
                    checked_roles.push(artifact.role.clone());
                } else {
                    mismatched_roles.push(DigestMismatch {
                        role: artifact.role.clone(),
                        expected_sha256: artifact.sha256.clone(),
                        actual_sha256: actual,
                    });
                }
            }
        }
    }

    BundleVerificationResult {
        valid: missing_roles.is_empty() && mismatched_roles.is_empty(),
        manifest_sha256: manifest.canonical_sha256(),
        checked_roles,
        missing_roles,
        mismatched_roles,
    }
}
