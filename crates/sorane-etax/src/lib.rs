//! NTA e-Tax (`.xtx`) envelope builder, deduction certificate XML parser,
//! and pure-Rust XML-DSig signer built on top of `sorane-egov-filing`.

pub mod deduction;
pub mod forms;
pub mod validate;
pub mod xtx;

pub use deduction::{DeductionKind, DeductionSummary, parse_deduction_certificate};
pub use forms::{
    AggregatedDeductions, ConsumptionTaxDraft, CorporateTaxDraft, IncomeTaxDraft,
    aggregate_deduction_certificates,
};
pub use validate::{IssueSeverity, XtxValidationIssue, XtxValidationReport, validate_xtx_xml};
pub use xtx::{EtaxHeader, TaxDomain, XtxContentForm, XtxPackage};
