use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use sorane_egov_filing::FilingError;

use crate::deduction::{
    DeductionKind, DeductionSummary, parse_deduction_certificate, parse_medical_notice,
    parse_withholding_slip,
};

/// Aggregated NTA deduction totals grouped by certificate category.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AggregatedDeductions {
    pub life_insurance_yen: u64,
    pub earthquake_insurance_yen: u64,
    pub donation_yen: u64,
    pub medical_expense_yen: u64,
    pub other_yen: u64,
    pub certificates: Vec<DeductionSummary>,
}

/// Unified inspection report across deduction certificates, withholding slips, and medical notices.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertificateInspectionReport {
    pub count: usize,
    pub salary_income_yen: u64,
    pub withheld_tax_yen: u64,
    pub social_insurance_yen: u64,
    pub life_insurance_yen: u64,
    pub earthquake_insurance_yen: u64,
    pub donation_yen: u64,
    pub medical_expense_yen: u64,
    pub medical_deduction_yen: u64,
    pub other_yen: u64,
    pub certificates: Vec<DeductionSummary>,
    pub withholding_slips: Vec<crate::deduction::WithholdingSummary>,
    pub medical_notices: Vec<crate::deduction::MedicalExpenseSummary>,
    pub tax_estimate: IncomeTaxEstimate,
}

/// Inspect mixed e-Tax XML documents (TEG800/810/700, withholding slips, medical notices)
/// and return both per-document summaries and aggregated totals.
pub fn inspect_etax_certificates(
    xml_docs: &[&[u8]],
) -> Result<CertificateInspectionReport, FilingError> {
    let mut report = CertificateInspectionReport {
        count: xml_docs.len(),
        ..Default::default()
    };
    for bytes in xml_docs {
        let summary = parse_deduction_certificate(bytes)?;
        match summary.kind {
            DeductionKind::LifeInsurance => {
                report.life_insurance_yen = report
                    .life_insurance_yen
                    .saturating_add(summary.total_amount_yen);
            }
            DeductionKind::EarthquakeInsurance => {
                report.earthquake_insurance_yen = report
                    .earthquake_insurance_yen
                    .saturating_add(summary.total_amount_yen);
            }
            DeductionKind::Donation => {
                report.donation_yen = report.donation_yen.saturating_add(summary.total_amount_yen);
            }
            DeductionKind::WithholdingSlip => {
                let w = parse_withholding_slip(bytes)?;
                report.salary_income_yen =
                    report.salary_income_yen.saturating_add(w.payment_amount_yen);
                report.withheld_tax_yen =
                    report.withheld_tax_yen.saturating_add(w.withheld_tax_yen);
                report.social_insurance_yen = report
                    .social_insurance_yen
                    .saturating_add(w.social_insurance_yen);
                report.withholding_slips.push(w);
            }
            DeductionKind::MedicalExpense => {
                let m = parse_medical_notice(bytes)?;
                report.medical_expense_yen =
                    report.medical_expense_yen.saturating_add(m.net_medical_yen);
                report.medical_notices.push(m);
            }
            DeductionKind::Other => {
                report.other_yen = report.other_yen.saturating_add(summary.total_amount_yen);
            }
        }
        report.certificates.push(summary);
    }
    report.medical_deduction_yen = report.medical_expense_yen.saturating_sub(100_000);
    let draft = IncomeTaxDraft {
        tax_year: 0,
        salary_income_yen: report.salary_income_yen,
        withheld_tax_yen: report.withheld_tax_yen,
        social_insurance_yen: report.social_insurance_yen,
        medical_deduction_yen: report.medical_deduction_yen,
        deductions: AggregatedDeductions {
            life_insurance_yen: report.life_insurance_yen,
            earthquake_insurance_yen: report.earthquake_insurance_yen,
            donation_yen: report.donation_yen,
            medical_expense_yen: report.medical_expense_yen,
            other_yen: report.other_yen,
            certificates: Vec::new(),
        },
    };
    report.tax_estimate = draft.estimate_tax();
    Ok(report)
}

/// Parse and aggregate multiple deduction certificate XMLs (`TEG800`, `TEG810`, `TEG700`).
pub fn aggregate_deduction_certificates(
    xml_docs: &[&[u8]],
) -> Result<AggregatedDeductions, FilingError> {
    let mut agg = AggregatedDeductions::default();
    for bytes in xml_docs {
        let summary = parse_deduction_certificate(bytes)?;
        match summary.kind {
            DeductionKind::LifeInsurance => {
                agg.life_insurance_yen = agg
                    .life_insurance_yen
                    .saturating_add(summary.total_amount_yen);
            }
            DeductionKind::EarthquakeInsurance => {
                agg.earthquake_insurance_yen = agg
                    .earthquake_insurance_yen
                    .saturating_add(summary.total_amount_yen);
            }
            DeductionKind::Donation => {
                agg.donation_yen = agg.donation_yen.saturating_add(summary.total_amount_yen);
            }
            DeductionKind::MedicalExpense => {
                agg.medical_expense_yen = agg
                    .medical_expense_yen
                    .saturating_add(summary.total_amount_yen);
            }
            DeductionKind::WithholdingSlip | DeductionKind::Other => {
                agg.other_yen = agg.other_yen.saturating_add(summary.total_amount_yen);
            }
        }
        agg.certificates.push(summary);
    }
    Ok(agg)
}

/// Income tax return form draft (`KOA110` 所得税及び復興特別所得税の確定申告書).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomeTaxDraft {
    pub tax_year: u16,
    pub salary_income_yen: u64,
    pub withheld_tax_yen: u64,
    #[serde(default)]
    pub social_insurance_yen: u64,
    #[serde(default)]
    pub medical_deduction_yen: u64,
    #[serde(default)]
    pub deductions: AggregatedDeductions,
}

impl IncomeTaxDraft {
    /// Build an [`IncomeTaxDraft`] automatically from withholding slips, deduction certificates,
    /// and medical expense notices (applying the 100,000 JPY medical deduction threshold).
    pub fn from_certificates(
        tax_year: u16,
        withholding_xmls: &[&[u8]],
        deduction_xmls: &[&[u8]],
        medical_xmls: &[&[u8]],
    ) -> Result<Self, FilingError> {
        let mut salary_income_yen: u64 = 0;
        let mut withheld_tax_yen: u64 = 0;
        let mut social_insurance_yen: u64 = 0;
        for w_xml in withholding_xmls {
            let w = parse_withholding_slip(w_xml)?;
            salary_income_yen = salary_income_yen.saturating_add(w.payment_amount_yen);
            withheld_tax_yen = withheld_tax_yen.saturating_add(w.withheld_tax_yen);
            social_insurance_yen = social_insurance_yen.saturating_add(w.social_insurance_yen);
        }

        let mut deductions = aggregate_deduction_certificates(deduction_xmls)?;
        let mut total_net_medical: u64 = 0;
        for m_xml in medical_xmls {
            let m = parse_medical_notice(m_xml)?;
            total_net_medical = total_net_medical.saturating_add(m.net_medical_yen);
        }
        deductions.medical_expense_yen = deductions
            .medical_expense_yen
            .saturating_add(total_net_medical);
        let medical_deduction_yen = deductions.medical_expense_yen.saturating_sub(100_000);

        Ok(Self {
            tax_year,
            salary_income_yen,
            withheld_tax_yen,
            social_insurance_yen,
            medical_deduction_yen,
            deductions,
        })
    }

    /// Build an [`IncomeTaxDraft`] from a mixed slice of certificate XMLs
    /// (withholding slips, deduction certificates, and medical notices).
    pub fn from_mixed_xmls(tax_year: u16, xml_docs: &[&[u8]]) -> Result<Self, FilingError> {
        let mut withholding_xmls = Vec::new();
        let mut deduction_xmls = Vec::new();
        let mut medical_xmls = Vec::new();
        for &bytes in xml_docs {
            let summary = parse_deduction_certificate(bytes)?;
            match summary.kind {
                DeductionKind::WithholdingSlip => withholding_xmls.push(bytes),
                DeductionKind::MedicalExpense => medical_xmls.push(bytes),
                _ => deduction_xmls.push(bytes),
            }
        }
        Self::from_certificates(tax_year, &withholding_xmls, &deduction_xmls, &medical_xmls)
    }

    /// Estimate salary income, statutory deductions, taxable income, and net tax due/refund.
    /// Note: This is a deterministic local draft estimate (概算試算) for pre-filing review.
    pub fn estimate_tax(&self) -> IncomeTaxEstimate {
        let salary_deduction_yen = calc_salary_income_deduction(self.salary_income_yen);
        let salary_income_after_deduction_yen =
            self.salary_income_yen.saturating_sub(salary_deduction_yen);
        let basic_deduction_yen: u64 = if salary_income_after_deduction_yen <= 23_500_000 {
            580_000
        } else if salary_income_after_deduction_yen <= 24_000_000 {
            480_000
        } else if salary_income_after_deduction_yen <= 24_500_000 {
            320_000
        } else if salary_income_after_deduction_yen <= 25_000_000 {
            160_000
        } else {
            0
        };
        let life_insurance_deduction_yen = self.deductions.life_insurance_yen.min(120_000);
        let earthquake_deduction_yen = self.deductions.earthquake_insurance_yen.min(50_000);
        let donation_deduction_yen = self.deductions.donation_yen.saturating_sub(2_000);
        let total_deductions_yen = basic_deduction_yen
            .saturating_add(self.social_insurance_yen)
            .saturating_add(life_insurance_deduction_yen)
            .saturating_add(earthquake_deduction_yen)
            .saturating_add(donation_deduction_yen)
            .saturating_add(self.medical_deduction_yen);

        let raw_taxable = salary_income_after_deduction_yen.saturating_sub(total_deductions_yen);
        let taxable_income_yen = (raw_taxable / 1_000) * 1_000;
        let base_income_tax_yen = calc_progressive_income_tax(taxable_income_yen);
        // 復興特別所得税 2.1% (102.1%)
        let total_tax_yen = (base_income_tax_yen * 1021) / 1000;
        let net_tax_delta_yen = total_tax_yen as i64 - self.withheld_tax_yen as i64;

        IncomeTaxEstimate {
            salary_deduction_yen,
            salary_income_after_deduction_yen,
            basic_deduction_yen,
            life_insurance_deduction_yen,
            earthquake_deduction_yen,
            donation_deduction_yen,
            total_deductions_yen,
            taxable_income_yen,
            total_tax_yen,
            net_tax_delta_yen,
        }
    }

    /// Render `<KOA110>` XML fragment ready for embedding in [`crate::XtxPackage`].
    pub fn build_koa110_fragment(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "<KOA110 VR=\"1.0\">");
        let _ = writeln!(out, "  <NENDO>{}</NENDO>", self.tax_year);
        let _ = writeln!(out, "  <KYUYO_SYUNYU>{}</KYUYO_SYUNYU>", self.salary_income_yen);
        if self.social_insurance_yen > 0 {
            let _ = writeln!(
                out,
                "  <SHAKAI_HOKEN_KOJO>{}</SHAKAI_HOKEN_KOJO>",
                self.social_insurance_yen
            );
        }
        let _ = writeln!(
            out,
            "  <SEIMEI_HOKEN_KOJO>{}</SEIMEI_HOKEN_KOJO>",
            self.deductions.life_insurance_yen
        );
        let _ = writeln!(
            out,
            "  <JISHIN_HOKEN_KOJO>{}</JISHIN_HOKEN_KOJO>",
            self.deductions.earthquake_insurance_yen
        );
        let _ = writeln!(
            out,
            "  <KIFUKIN_KOJO>{}</KIFUKIN_KOJO>",
            self.deductions.donation_yen
        );
        if self.medical_deduction_yen > 0 {
            let _ = writeln!(
                out,
                "  <IRYO_HI_KOJO>{}</IRYO_HI_KOJO>",
                self.medical_deduction_yen
            );
        }
        let _ = writeln!(out, "  <GENSEN_CHOSHU>{}</GENSEN_CHOSHU>", self.withheld_tax_yen);
        out.push_str("</KOA110>");
        out
    }
}

/// Deterministic draft income-tax estimate (概算試算) derived from [`IncomeTaxDraft`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomeTaxEstimate {
    pub salary_deduction_yen: u64,
    pub salary_income_after_deduction_yen: u64,
    pub basic_deduction_yen: u64,
    pub life_insurance_deduction_yen: u64,
    pub earthquake_deduction_yen: u64,
    pub donation_deduction_yen: u64,
    pub total_deductions_yen: u64,
    pub taxable_income_yen: u64,
    /// Income tax + 2.1% reconstruction surtax.
    pub total_tax_yen: u64,
    /// Positive = additional tax payable (納付見込), Negative = refund expected (還付見込).
    pub net_tax_delta_yen: i64,
}

fn calc_salary_income_deduction(salary_yen: u64) -> u64 {
    if salary_yen <= 1_900_000 {
        650_000.min(salary_yen)
    } else if salary_yen <= 3_600_000 {
        (salary_yen * 30 / 100).saturating_add(80_000)
    } else if salary_yen <= 6_600_000 {
        (salary_yen * 20 / 100).saturating_add(440_000)
    } else if salary_yen <= 8_500_000 {
        (salary_yen * 10 / 100).saturating_add(1_100_000)
    } else {
        1_950_000
    }
}

fn calc_progressive_income_tax(taxable_yen: u64) -> u64 {
    if taxable_yen <= 1_949_000 {
        taxable_yen * 5 / 100
    } else if taxable_yen <= 3_299_000 {
        (taxable_yen * 10 / 100).saturating_sub(97_500)
    } else if taxable_yen <= 6_949_000 {
        (taxable_yen * 20 / 100).saturating_sub(427_500)
    } else if taxable_yen <= 8_999_000 {
        (taxable_yen * 23 / 100).saturating_sub(636_000)
    } else if taxable_yen <= 17_999_000 {
        (taxable_yen * 33 / 100).saturating_sub(1_536_000)
    } else if taxable_yen <= 39_999_000 {
        (taxable_yen * 40 / 100).saturating_sub(2_796_000)
    } else {
        (taxable_yen * 45 / 100).saturating_sub(4_796_000)
    }
}

/// Consumption tax return draft (`SHZ010` 消費税及び地方消費税の確定申告書).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsumptionTaxDraft {
    pub taxable_sales_yen: u64,
    pub taxable_purchases_yen: u64,
    #[serde(default)]
    pub invoice_reg_number: Option<String>,
}

impl ConsumptionTaxDraft {
    /// Render `<SHZ010>` XML fragment ready for embedding in [`crate::XtxPackage`].
    pub fn build_shz010_fragment(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "<SHZ010 VR=\"1.0\">");
        if let Some(reg) = &self.invoice_reg_number
            && !reg.trim().is_empty()
        {
            let _ = writeln!(out, "  <TOUROKU_NO>{}</TOUROKU_NO>", reg.trim());
        }
        let _ = writeln!(out, "  <KAZEI_URIAGE>{}</KAZEI_URIAGE>", self.taxable_sales_yen);
        let _ = writeln!(out, "  <KAZEI_SHIIRE>{}</KAZEI_SHIIRE>", self.taxable_purchases_yen);
        out.push_str("</SHZ010>");
        out
    }
}

/// Corporate tax return draft (`HOZ600` 法人税申告書).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorporateTaxDraft {
    #[serde(default)]
    pub corporate_number: Option<String>,
    pub taxable_income_yen: u64,
    pub corporate_tax_yen: u64,
}

impl CorporateTaxDraft {
    /// Render `<HOZ600>` XML fragment ready for embedding in [`crate::XtxPackage`].
    pub fn build_hoz600_fragment(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "<HOZ600 VR=\"9.0\">");
        if let Some(cn) = &self.corporate_number
            && !cn.trim().is_empty()
        {
            let _ = writeln!(out, "  <HOJIN_NO>{}</HOJIN_NO>", cn.trim());
        }
        let _ = writeln!(out, "  <SHOTOKU_KINGAKU>{}</SHOTOKU_KINGAKU>", self.taxable_income_yen);
        let _ = writeln!(out, "  <HOJIN_ZEI>{}</HOJIN_ZEI>", self.corporate_tax_yen);
        out.push_str("</HOZ600>");
        out
    }
}

/// Blue return financial statement draft (`KOA210` 青色申告決算書).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlueReturnFinancialDraft {
    pub tax_year: u16,
    pub business_revenue_yen: u64,
    #[serde(default)]
    pub cost_of_sales_yen: u64,
    #[serde(default)]
    pub expenses_yen: u64,
    #[serde(default)]
    pub blue_return_deduction_yen: u64,
}

impl BlueReturnFinancialDraft {
    pub fn net_business_income_yen(&self) -> u64 {
        self.business_revenue_yen
            .saturating_sub(self.cost_of_sales_yen)
            .saturating_sub(self.expenses_yen)
            .saturating_sub(self.blue_return_deduction_yen)
    }

    /// Render `<KOA210>` XML fragment ready for embedding in [`crate::XtxPackage`].
    pub fn build_koa210_fragment(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "<KOA210 VR=\"1.0\">");
        let _ = writeln!(out, "  <NENDO>{}</NENDO>", self.tax_year);
        let _ = writeln!(out, "  <URIAGE_KINGAKU>{}</URIAGE_KINGAKU>", self.business_revenue_yen);
        let _ = writeln!(out, "  <SHIIRE_KINGAKU>{}</SHIIRE_KINGAKU>", self.cost_of_sales_yen);
        let _ = writeln!(out, "  <KEIHI_KEI>{}</KEIHI_KEI>", self.expenses_yen);
        let _ = writeln!(out, "  <AOIRO_KOUJO>{}</AOIRO_KOUJO>", self.blue_return_deduction_yen);
        let _ = writeln!(
            out,
            "  <SHOTOKU_KINGAKU>{}</SHOTOKU_KINGAKU>",
            self.net_business_income_yen()
        );
        out.push_str("</KOA210>");
        out
    }
}

/// Income and expense statement draft (`KOA220` 収支内訳書・白色申告).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomeExpenseStatementDraft {
    pub tax_year: u16,
    pub business_revenue_yen: u64,
    #[serde(default)]
    pub cost_of_sales_yen: u64,
    #[serde(default)]
    pub expenses_yen: u64,
}

impl IncomeExpenseStatementDraft {
    pub fn net_business_income_yen(&self) -> u64 {
        self.business_revenue_yen
            .saturating_sub(self.cost_of_sales_yen)
            .saturating_sub(self.expenses_yen)
    }

    /// Render `<KOA220>` XML fragment ready for embedding in [`crate::XtxPackage`].
    pub fn build_koa220_fragment(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "<KOA220 VR=\"1.0\">");
        let _ = writeln!(out, "  <NENDO>{}</NENDO>", self.tax_year);
        let _ = writeln!(out, "  <URIAGE_KINGAKU>{}</URIAGE_KINGAKU>", self.business_revenue_yen);
        let _ = writeln!(out, "  <SHIIRE_KINGAKU>{}</SHIIRE_KINGAKU>", self.cost_of_sales_yen);
        let _ = writeln!(out, "  <KEIHI_KEI>{}</KEIHI_KEI>", self.expenses_yen);
        let _ = writeln!(
            out,
            "  <SHOTOKU_KINGAKU>{}</SHOTOKU_KINGAKU>",
            self.net_business_income_yen()
        );
        out.push_str("</KOA220>");
        out
    }
}

/// Typed e-Tax form draft that renders into an [`crate::XtxContentForm`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EtaxFormDraft {
    Koa110(IncomeTaxDraft),
    Koa210(BlueReturnFinancialDraft),
    Koa220(IncomeExpenseStatementDraft),
    Shz010(ConsumptionTaxDraft),
    Hoz600(CorporateTaxDraft),
    R0100(crate::eltax::SalaryPaymentReportDraft),
    C2000(crate::eltax::LocalCorporateTaxDraft),
}

impl EtaxFormDraft {
    pub fn form_id(&self) -> &'static str {
        match self {
            Self::Koa110(_) => "KOA110",
            Self::Koa210(_) => "KOA210",
            Self::Koa220(_) => "KOA220",
            Self::Shz010(_) => "SHZ010",
            Self::Hoz600(_) => "HOZ600",
            Self::R0100(_) => "R0100",
            Self::C2000(_) => "C2000",
        }
    }

    pub fn to_xtx_content_form(&self) -> crate::XtxContentForm {
        let xml_fragment = match self {
            Self::Koa110(d) => d.build_koa110_fragment(),
            Self::Koa210(d) => d.build_koa210_fragment(),
            Self::Koa220(d) => d.build_koa220_fragment(),
            Self::Shz010(d) => d.build_shz010_fragment(),
            Self::Hoz600(d) => d.build_hoz600_fragment(),
            Self::R0100(d) => d.build_r0100_fragment(),
            Self::C2000(d) => d.build_c2000_fragment(),
        };
        crate::XtxContentForm {
            form_id: self.form_id().to_string(),
            xml_fragment,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EtaxHeader, TaxDomain, XtxContentForm, XtxPackage, validate_xtx_xml};
    use ibis_ooxml::signature::{Check, verify_standalone_xml_signatures};
    use rsa::Pkcs1v15Sign;
    use rsa::pkcs8::DecodePrivateKey;
    use sha2::{Digest, Sha256};

    const TEST_KEY_DER: &[u8] =
        include_bytes!("../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-key.der");
    const TEST_CERT_DER: &[u8] =
        include_bytes!("../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-cert.der");

    struct TestSigner(rsa::RsaPrivateKey);
    impl sorane_egov_filing::XmlSigner for TestSigner {
        fn sign_rsa_sha256(&self, signed_info_c14n: &[u8]) -> Result<Vec<u8>, FilingError> {
            let digest = Sha256::digest(signed_info_c14n);
            self.0
                .sign(Pkcs1v15Sign::new::<Sha256>(), &digest)
                .map_err(|e| FilingError::Signing(e.to_string()))
        }
        fn certificate_der(&self) -> &[u8] {
            TEST_CERT_DER
        }
    }

    #[test]
    fn aggregates_withholding_medical_and_deductions_into_signed_koa110_xtx() {
        let life_xml =
            include_bytes!("../../../test/fixtures/structured-preview/etax/life-insurance.xml");
        let quake_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<TEG810 xmlns="http://xml.e-tax.nta.go.jp/XSD/kyotsu">
  <KOFUSHA_NM>架空損保株式会社</KOFUSHA_NM>
  <WCF00350>32000</WCF00350>
</TEG810>"#
            .as_bytes();
        let gen_xml = r#"<GENSEN>
  <SHIHARAI_KINGAKU>6500000</SHIHARAI_KINGAKU>
  <GENSEN_CHOSHU>210000</GENSEN_CHOSHU>
  <SHAKAI_HOKEN>920000</SHAKAI_HOKEN>
</GENSEN>"#
            .as_bytes();
        let iryo_xml = r#"<IRYO>
  <MEISAI><IRYO_HI>150000</IRYO_HI><HOTEN_GAKU>10000</HOTEN_GAKU></MEISAI>
</IRYO>"#
            .as_bytes();

        let draft = IncomeTaxDraft::from_certificates(
            2026,
            &[gen_xml],
            &[life_xml, quake_xml],
            &[iryo_xml],
        )
        .unwrap();
        assert_eq!(draft.salary_income_yen, 6_500_000);
        assert_eq!(draft.withheld_tax_yen, 210_000);
        assert_eq!(draft.social_insurance_yen, 920_000);
        assert_eq!(draft.medical_deduction_yen, 40_000); // 140,000 - 100,000
        assert_eq!(draft.deductions.life_insurance_yen, 172_500);
        assert_eq!(draft.deductions.earthquake_insurance_yen, 32_000);

        let koa110 = draft.build_koa110_fragment();
        assert!(koa110.contains("<SHAKAI_HOKEN_KOJO>920000</SHAKAI_HOKEN_KOJO>"));
        assert!(koa110.contains("<IRYO_HI_KOJO>40000</IRYO_HI_KOJO>"));

        let pkg = XtxPackage {
            domain: TaxDomain::Shotoku,
            header: EtaxHeader {
                nozeisha_id: Some("1234567890123456".into()),
                nozeisha_nm: "空音 太郎".into(),
                nozeisha_kana: None,
                nozeisha_adr: Some("東京都千代田区1-1-1".into()),
                zeimusho_cd: Some("01101".into()),
                zeimusho_nm: Some("麹町".into()),
                teisyutsu_date: Some("2026-12-11".into()),
                tetsuzuki_cd: Some("RSH0010".into()),
                tetsuzuki_nm: Some("所得税及び復興特別所得税の確定申告".into()),
            },
            forms: vec![XtxContentForm {
                form_id: "KOA110".into(),
                xml_fragment: koa110,
            }],
        };

        let key = rsa::RsaPrivateKey::from_pkcs8_der(TEST_KEY_DER).unwrap();
        let signed = pkg.build_signed_xml(&TestSigner(key), Some("SigKOA")).unwrap();

        let report = validate_xtx_xml(&signed).unwrap();
        assert!(report.valid);
        assert!(report.has_signature);

        let checks = verify_standalone_xml_signatures(&signed);
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].signature_check, Check::Match);
        assert_eq!(checks[0].reference_checks[0].1, Check::Match);
    }

    #[test]
    fn builds_shz010_and_hoz600_fragments() {
        let shz = ConsumptionTaxDraft {
            taxable_sales_yen: 22_000_000,
            taxable_purchases_yen: 11_000_000,
            invoice_reg_number: Some("T1234567890123".into()),
        }
        .build_shz010_fragment();
        assert!(shz.contains("<TOUROKU_NO>T1234567890123</TOUROKU_NO>"));
        assert!(shz.contains("<KAZEI_URIAGE>22000000</KAZEI_URIAGE>"));

        let hoz = CorporateTaxDraft {
            corporate_number: Some("1234567890123".into()),
            taxable_income_yen: 10_000_000,
            corporate_tax_yen: 1_500_000,
        }
        .build_hoz600_fragment();
        assert!(hoz.contains("<HOJIN_NO>1234567890123</HOJIN_NO>"));
        assert!(hoz.contains("<HOJIN_ZEI>1500000</HOJIN_ZEI>"));
    }

    #[test]
    fn estimate_tax_handles_medical_threshold_high_income_and_refund_vs_due() {
        // Medical expense below 100,000 JPY -> 0 medical deduction, over-withheld -> negative delta (refund)
        let refund_draft = IncomeTaxDraft {
            tax_year: 2026,
            salary_income_yen: 3_000_000,
            withheld_tax_yen: 200_000,
            social_insurance_yen: 450_000,
            medical_deduction_yen: 80_000u64.saturating_sub(100_000),
            deductions: AggregatedDeductions::default(),
        };
        assert_eq!(refund_draft.medical_deduction_yen, 0);
        let refund_est = refund_draft.estimate_tax();
        assert_eq!(refund_est.basic_deduction_yen, 580_000);
        assert!(refund_est.net_tax_delta_yen < 0);

        // High income (> 25M after salary deduction) -> 0 basic deduction, under-withheld -> positive delta (due)
        let high_draft = IncomeTaxDraft {
            tax_year: 2026,
            salary_income_yen: 30_000_000,
            withheld_tax_yen: 1_000_000,
            social_insurance_yen: 2_000_000,
            medical_deduction_yen: 0,
            deductions: AggregatedDeductions::default(),
        };
        let high_est = high_draft.estimate_tax();
        assert_eq!(high_est.basic_deduction_yen, 0);
        assert!(high_est.net_tax_delta_yen > 0);
    }
}
