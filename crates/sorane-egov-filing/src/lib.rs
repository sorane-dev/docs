//! Sans-I/O e-Gov electronic filing (API v2) client, `DataRoot` ZIP packager,
//! pure-Rust enveloped XML-DSig signer, and skeleton XML dynamic form IR.

pub mod cals;
pub mod catalog;
pub mod client;
pub mod error;
pub mod jpo;
pub mod mapping;
pub mod moj;
pub mod package;
pub mod pmda;
pub mod preflight;
pub mod skeleton_form;
pub mod xmldsig_sign;
pub mod xsd;

pub use cals::{
    CalsDeliveryPackage, CalsDrawingEntry, CalsPhotoEntry, CalsPreflightReport, CalsProjectMeta,
    CalsReportEntry,
};
pub use catalog::{
    ProcedureProfile, builtin_procedure_profiles, find_procedure_profile,
    find_procedure_profile_by_name_or_root, search_procedure_profiles,
};

pub use client::{
    ApplicationStatus, CorrectionNotice, DeliveryItem, EgovApiConfig, EgovAuthConfig,
    EgovFilingClient, ProcedureSummary, SubmissionReceipt, TokenResponse, build_authorize_url,
    exchange_authorization_code, pkce_s256_challenge, refresh_access_token,
};
pub use error::FilingError;
pub use jpo::{JpoFigure, JpoPatentDraft};
pub use mapping::{ClaimMapping, infer_vc_claim, iso_to_wareki, resolve_claim_value, to_full_width};
pub use moj::{MojAttachment, MojPreflightReport, MojRegistrationDraft, MojRegistrationKind};
pub use package::{
    AttachmentEntry, BuiltPackage, FormEntry, MAX_FILENAME_WITH_EXT_BYTES, MAX_SUBDIRECTORIES,
    MAX_ZIP_BYTES, PackageManifest, SignatureMode,
};
pub use pmda::{EctdLeaf, EctdModule, EctdPreflightReport, EctdSequencePackage, FdApplicationDraft};
pub use preflight::{
    DetectedFormat, FilePreflightResult, IssueSeverity, PdfInspection, PreflightIssue,
    PreflightProfile, inspect_submission_file,
};
pub use skeleton_form::{
    CharWidth, DynamicFormSchema, FieldConstraints, FieldMetadataOverride, FieldOption, FieldType,
    FormField, fill_skeleton_xml,
};
pub use xmldsig_sign::{XmlSigner, sign_enveloped_xml_sha256, sign_xml_sha256_with_target};
pub use xsd::{ValidationIssue, extract_xsd_overrides};
