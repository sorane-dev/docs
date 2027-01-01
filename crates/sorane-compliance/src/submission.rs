// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! `soraneSend` submission binding and receipt verification contracts.
//!
//! Boundary (`docs/design/soranesend-integration.md`):
//! - `sorane-dev/send` owns transport, relay storage, COSE Sign-then-Encrypt,
//!   and cryptographic receipt issuance.
//! - `sorane-compliance` defines the payload binding that ties a submission
//!   package and its receipt/verification record to an exact ruleset version,
//!   schemas, and evidence bundle manifest SHA-256 without conflating delivery,
//!   validation, and formal submission.

use serde::{Deserialize, Serialize};

use crate::bundle::{ArtifactDigest, BundleValidationSummary, EvidenceBundleManifest};
use crate::core::RuleSetBinding;
use crate::hash::sha256_eq;

pub const COMPLIANCE_SUBMISSION_SCHEMA: &str = "sorane.send.compliance_submission.v1";
pub const COMPLIANCE_RECEIPT_SCHEMA: &str = "sorane.send.compliance_receipt.v1";

/// Explicitly distinct attestation stages so receipt, verification, and
/// formal submission are never conflated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionStage {
    /// Bytes were received by the relay or recipient inbox. Does NOT imply
    /// schema/policy validation passed or that a formal filing was accepted.
    Received,
    /// Schema and/or policy validation was executed and recorded against the
    /// bound ruleset version. Does NOT imply formal regulatory acceptance.
    Verified,
    /// Formal submission was recorded by the accepting authority/program.
    FormallySubmitted,
}

impl SubmissionStage {
    /// Human-readable description explaining what this stage does and does not prove.
    pub fn stage_semantics(self) -> &'static str {
        match self {
            Self::Received => {
                "Package bytes received only; does not attest validation success or formal acceptance."
            }
            Self::Verified => {
                "Package verified against the bound ruleset and schema; does not attest formal submission acceptance."
            }
            Self::FormallySubmitted => {
                "Formal submission acknowledged by the receiving authority for the bound ruleset and manifest."
            }
        }
    }
}

/// Reference to a schema verified during receipt/verification record issuance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedSchemaRef {
    pub role: String,
    pub url: String,
    pub sha256: String,
}

/// Payload carried inside a `soraneSend` envelope binding a submission package
/// to its ruleset version and evidence bundle manifest SHA-256.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComplianceSubmissionBinding {
    pub schema: String,
    pub submission_id: String,
    pub created_at: String,
    pub evidence_bundle_manifest_sha256: String,
    pub ruleset: RuleSetBinding,
    pub artifact_digests: Vec<ArtifactDigest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_summary: Option<BundleValidationSummary>,
    pub stage: SubmissionStage,
}

/// Receipt or verification record issued after receiving, verifying, or
/// formally accepting a compliance submission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComplianceReceiptRecord {
    pub schema: String,
    pub receipt_id: String,
    pub submission_id: String,
    pub evidence_bundle_manifest_sha256: String,
    pub ruleset_baseline: String,
    pub ruleset_release: String,
    pub ruleset_version: String,
    pub ruleset_profile: String,
    pub ruleset_profile_sha256: String,
    pub verified_schemas: Vec<VerifiedSchemaRef>,
    pub validation_passed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_report_sha256: Option<String>,
    pub attested_stage: SubmissionStage,
    pub issued_at: String,
    pub issuer_did: String,
}

/// Build a [`ComplianceSubmissionBinding`] from an [`EvidenceBundleManifest`].
pub fn build_submission_binding(
    submission_id: &str,
    created_at: &str,
    manifest: &EvidenceBundleManifest,
    stage: SubmissionStage,
) -> ComplianceSubmissionBinding {
    ComplianceSubmissionBinding {
        schema: COMPLIANCE_SUBMISSION_SCHEMA.to_string(),
        submission_id: submission_id.to_string(),
        created_at: created_at.to_string(),
        evidence_bundle_manifest_sha256: manifest.canonical_sha256(),
        ruleset: manifest.ruleset.clone(),
        artifact_digests: manifest.artifacts.clone(),
        validation_summary: manifest.validation_summary.clone(),
        stage,
    }
}

/// Result of checking a [`ComplianceReceiptRecord`] against its originating
/// [`ComplianceSubmissionBinding`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptVerificationResult {
    pub binding_valid: bool,
    pub attested_stage: SubmissionStage,
    pub stage_semantics: String,
    pub validation_passed: bool,
    pub mismatches: Vec<String>,
}

/// Verify that a receipt record binds to the exact same submission ID,
/// evidence bundle manifest SHA-256, ruleset baseline/version/profile, and
/// profile JSON SHA-256 as the originating submission.
pub fn verify_receipt_against_submission(
    submission: &ComplianceSubmissionBinding,
    receipt: &ComplianceReceiptRecord,
) -> ReceiptVerificationResult {
    let mut mismatches = Vec::new();

    if receipt.submission_id != submission.submission_id {
        mismatches.push(format!(
            "submission_id mismatch: expected '{}', got '{}'",
            submission.submission_id, receipt.submission_id
        ));
    }
    if !sha256_eq(
        &receipt.evidence_bundle_manifest_sha256,
        &submission.evidence_bundle_manifest_sha256,
    ) {
        mismatches.push(format!(
            "evidence_bundle_manifest_sha256 mismatch: expected '{}', got '{}'",
            submission.evidence_bundle_manifest_sha256, receipt.evidence_bundle_manifest_sha256
        ));
    }
    if receipt.ruleset_baseline != submission.ruleset.baseline {
        mismatches.push(format!(
            "ruleset_baseline mismatch: expected '{}', got '{}'",
            submission.ruleset.baseline, receipt.ruleset_baseline
        ));
    }
    if receipt.ruleset_version != submission.ruleset.version {
        mismatches.push(format!(
            "ruleset_version mismatch: expected '{}', got '{}'",
            submission.ruleset.version, receipt.ruleset_version
        ));
    }
    if receipt.ruleset_profile != submission.ruleset.profile {
        mismatches.push(format!(
            "ruleset_profile mismatch: expected '{}', got '{}'",
            submission.ruleset.profile, receipt.ruleset_profile
        ));
    }
    if !sha256_eq(
        &receipt.ruleset_profile_sha256,
        &submission.ruleset.profile_sha256,
    ) {
        mismatches.push(format!(
            "ruleset_profile_sha256 mismatch: expected '{}', got '{}'",
            submission.ruleset.profile_sha256, receipt.ruleset_profile_sha256
        ));
    }

    ReceiptVerificationResult {
        binding_valid: mismatches.is_empty(),
        attested_stage: receipt.attested_stage,
        stage_semantics: receipt.attested_stage.stage_semantics().to_string(),
        validation_passed: receipt.validation_passed,
        mismatches,
    }
}
