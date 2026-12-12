//! NTA e-Tax (`.xtx`) envelope builder, deduction certificate XML parser,
//! and pure-Rust XML-DSig signer built on top of `sorane-egov-filing`.

pub mod deduction;
pub mod xtx;

pub use deduction::{DeductionKind, DeductionSummary, parse_deduction_certificate};
pub use xtx::{EtaxHeader, TaxDomain, XtxContentForm, XtxPackage};
