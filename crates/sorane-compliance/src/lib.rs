// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Versioned rulesets, canonical decision records, evidence bundle manifests,
//! offline JSON Schema Draft 2020-12 validation, human-readable rendering, and
//! `soraneSend` submission/receipt bindings.
//!
//! Architecture:
//! - Regime-agnostic core: [`core`], [`bundle`], [`submission`], [`schema`], [`hash`], [`error`].
//! - FedRAMP CR26 adapter: [`fedramp_cr26`], [`validate`], [`render`].

#![forbid(unsafe_code)]

pub mod bundle;
pub mod core;
pub mod error;
pub mod fedramp_cr26;
#[cfg(feature = "fetch")]
pub mod fetch;
pub mod hash;
pub mod jp_ismap;
pub mod render;
pub mod schema;
pub mod submission;
pub mod trust;
pub mod validate;

pub use sorane_trust;
pub use sorane_xml;

pub use bundle::{
    ArtifactDigest, BundleValidationSummary, BundleVerificationResult, DigestMismatch,
    EVIDENCE_BUNDLE_SCHEMA, EvidenceBundleManifest, EvidenceBundleMode, EvidenceManifestEntry,
    build_evidence_bundle_manifest, verify_evidence_bundle_manifest,
};
pub use core::{
    DECISION_RECORD_SCHEMA, DecisionImpact, DecisionRecord, DecisionRecordMetadata,
    DisclosureScope, EvidenceReference, ForceChange, ImpactKind, ImplementationStatus,
    RULESET_SNAPSHOT_SCHEMA, RuleDecision, RuleDecisionUpdate, RuleEntry, RuleForce,
    RuleSchemaRef, RuleSetBinding, RuleSetDiff, RuleSetSnapshot, SkeletonOptions, StatementChange,
    assess_decision_record_impact, diff_rule_sets, generate_decision_record_skeleton,
    update_rule_decision,
};
pub use error::ComplianceError;
pub use fedramp_cr26::{
    CLASS_A_OPTIONAL_KSI_MINIMUM, CLASS_A_REQUIRED_KSIS, CertificationPackageOverview,
    CpoCertifiedService, CpoContact, CpoRepository, Cr26AssetEntry, Cr26ImportRequest,
    Cr26Manifest, Cr26VariantPair, FEDRAMP_COMMON_SCHEMA_ID, FEDRAMP_CPO_SCHEMA_ID,
    FEDRAMP_CR26_REGIME, FEDRAMP_SDR_SCHEMA_ID, import_cr26_profile, to_fedramp_sdr_json,
    validate_cr26_rules_against_schema,
};
#[cfg(feature = "fetch")]
pub use fetch::{
    DEFAULT_CR26_MANIFEST_URL, FetchedCr26Bundle, MAX_CR26_ASSET_BYTES,
    fetch_cr26_profile_with_transport,
};
#[cfg(all(feature = "fetch", not(target_family = "wasm")))]
pub use fetch::fetch_cr26_profile_online;
pub use hash::{canonical_json_bytes, canonical_json_sha256, sha256_eq, sha256_hex};
pub use jp_ismap::{
    IsmapAssetEntry, IsmapImportRequest, IsmapManifest, IsmapStatementMetadata, JP_ISMAP_REGIME,
    JP_ISMAP_STATEMENT_SCHEMA_ID, import_ismap_profile, render_ismap_statement_markdown,
    to_ismap_statement_json, validate_ismap_statement,
};
pub use render::{RenderedDocument, render_cpo_markdown, render_sdr_markdown};
pub use schema::{SchemaStore, SchemaValidationError};
pub use submission::{
    COMPLIANCE_RECEIPT_SCHEMA, COMPLIANCE_SUBMISSION_SCHEMA, ComplianceReceiptRecord,
    ComplianceSubmissionBinding, ReceiptVerificationResult, SubmissionStage, VerifiedSchemaRef,
    build_submission_binding, verify_receipt_against_submission,
};
pub use trust::{
    ASIC_E_MIMETYPE, AsicBundleEntry, AsicContainerOutput, AsicContainerVerificationReport,
    VerifiedManifestJades, VerifiedReceiptJades, build_compliance_asice_container,
    sign_manifest_jades, sign_receipt_jades, verify_compliance_asice_container,
    verify_manifest_jades, verify_receipt_jades,
};
pub use validate::{
    ComplianceValidationReport, LayerResult, ValidationIssue, ValidationLayer,
    validate_fedramp_cpo, validate_fedramp_sdr, validate_web_json_headers,
};
