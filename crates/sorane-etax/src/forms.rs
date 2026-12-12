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
}
