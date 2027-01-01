// SPDX-License-Identifier: AGPL-3.0-only

//! Thin shim re-exporting [`sorane_gov::etax`] (ADR-0002).

pub use sorane_gov::etax::{
    AggregatedDeductions, BlueReturnFinancialDraft, CertificateInspectionReport,
    ConsumptionTaxDraft, CorporateTaxDraft, DeductionKind, DeductionSummary, EltaxHeader,
    EltaxPackage, EtaxFormDraft, EtaxHeader, IncomeExpenseStatementDraft, IncomeTaxDraft,
    IncomeTaxEstimate, IssueSeverity, LocalCorporateTaxDraft, MedicalExpenseSummary,
    SalaryPaymentReportDraft, TaxDomain, WithholdingSummary, XtxContentForm, XtxPackage,
    XtxValidationIssue, XtxValidationReport, aggregate_deduction_certificates, deduction, eltax,
    forms, inspect_etax_certificates, parse_deduction_certificate, parse_medical_notice,
    parse_withholding_slip, validate, validate_eltax_xml, validate_xtx_xml, xtx,
};
