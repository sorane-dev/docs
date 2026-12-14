//! NTA e-Tax (`.xtx`) envelope builder, deduction certificate XML parser,
//! and pure-Rust XML-DSig signer built on top of `sorane-egov-filing`.

pub mod deduction;
pub mod eltax;
pub mod forms;
pub mod validate;
pub mod xtx;

pub use deduction::{
    DeductionKind, DeductionSummary, MedicalExpenseSummary, WithholdingSummary,
    parse_deduction_certificate, parse_medical_notice, parse_withholding_slip,
};
pub use eltax::{
    EltaxHeader, EltaxPackage, LocalCorporateTaxDraft, SalaryPaymentReportDraft, validate_eltax_xml,
};
pub use forms::{
    AggregatedDeductions, BlueReturnFinancialDraft, CertificateInspectionReport, ConsumptionTaxDraft,
    CorporateTaxDraft, EtaxFormDraft, IncomeExpenseStatementDraft, IncomeTaxDraft,
    IncomeTaxEstimate, aggregate_deduction_certificates, inspect_etax_certificates,
};
pub use validate::{IssueSeverity, XtxValidationIssue, XtxValidationReport, validate_xtx_xml};
pub use xtx::{EtaxHeader, TaxDomain, XtxContentForm, XtxPackage};
