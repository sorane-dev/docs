// SPDX-License-Identifier: AGPL-3.0-only

//! Thin shim re-exporting [`sorane_gov`] (ADR-0002).

pub use sorane_gov::{
    cals, catalog, client, error, jpo, mapping, moj, package, pmda, preflight, skeleton_form,
    xmldsig_sign, xsd,
};

pub use sorane_gov::cals::{
    CalsDeliveryPackage, CalsDrawingEntry, CalsPhotoEntry, CalsPreflightReport, CalsProjectMeta,
    CalsReportEntry,
};
pub use sorane_gov::catalog::{
    ProcedureProfile, builtin_procedure_profiles, find_procedure_profile,
    find_procedure_profile_by_name_or_root, search_procedure_profiles,
};
pub use sorane_gov::client::{
    ApplicationStatus, CorrectionNotice, DeliveryItem, EgovApiConfig, EgovAuthConfig,
    EgovFilingClient, ProcedureSummary, SubmissionReceipt, TokenResponse, build_authorize_url,
    exchange_authorization_code, pkce_s256_challenge, refresh_access_token,
};
pub use sorane_gov::error::FilingError;
pub use sorane_gov::jpo::{JpoFigure, JpoPatentDraft};
pub use sorane_gov::mapping::{
    ClaimMapping, infer_vc_claim, iso_to_wareki, resolve_claim_value, to_full_width,
};
pub use sorane_gov::moj::{
    MojAttachment, MojPreflightReport, MojRegistrationDraft, MojRegistrationKind,
};
pub use sorane_gov::package::{
    AttachmentEntry, BuiltPackage, FormEntry, MAX_FILENAME_WITH_EXT_BYTES, MAX_SUBDIRECTORIES,
    MAX_ZIP_BYTES, PackageManifest, SignatureMode,
};
pub use sorane_gov::pmda::{
    EctdLeaf, EctdModule, EctdPreflightReport, EctdSequencePackage, FdApplicationDraft,
};
pub use sorane_gov::preflight::{
    DetectedFormat, FilePreflightResult, IssueSeverity, PdfInspection, PreflightIssue,
    PreflightProfile, inspect_submission_file,
};
pub use sorane_gov::skeleton_form::{
    CharWidth, DynamicFormSchema, FieldConstraints, FieldMetadataOverride, FieldOption, FieldType,
    FormField, fill_skeleton_xml,
};
pub use sorane_gov::xmldsig_sign::{
    XmlSignatureProfile, XmlSigner, sign_enveloped_xml_sha256, sign_xml_sha256_with_target,
    sign_xml_with_profile,
};
pub use sorane_gov::xsd::{ValidationIssue, extract_xsd_overrides};
