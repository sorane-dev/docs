use roxmltree::Document;
use serde::{Deserialize, Serialize};
use sorane_egov_filing::FilingError;

/// Category of an NTA e-Tax deduction or income certificate XML.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeductionKind {
    /// 生命保険料控除証明書 (`TEG800`)
    LifeInsurance,
    /// 地震保険料控除証明書 (`TEG810`)
    EarthquakeInsurance,
    /// 寄附金控除証明書 (`TEG700`)
    Donation,
    /// 医療費通知 XML (`IRYO` / `TEG900` 等)
    MedicalExpense,
    /// 給与所得の源泉徴収票 XML (`GEN` / `GENSEN` 等)
    WithholdingSlip,
    /// その他の証明書
    Other,
}

/// Structured summary extracted from an NTA deduction certificate XML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeductionSummary {
    pub kind: DeductionKind,
    pub root_tag: String,
    pub issuer_name: Option<String>,
    pub issue_date: Option<String>,
    pub total_amount_yen: u64,
}

/// Structured summary extracted from a salary withholding slip (源泉徴収票) XML.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WithholdingSummary {
    pub payer_name: Option<String>,
    pub payment_amount_yen: u64,
    pub withheld_tax_yen: u64,
    pub social_insurance_yen: u64,
}

/// Structured summary extracted from a medical expense notice (医療費通知) XML.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MedicalExpenseSummary {
    pub total_paid_yen: u64,
    pub reimbursed_yen: u64,
    pub net_medical_yen: u64,
    pub item_count: usize,
}

/// Parse an NTA deduction certificate XML (e.g. `TEG800`, `TEG810`, `TEG700`)
/// and extract issuer, date, and numeric deduction amounts.
pub fn parse_deduction_certificate(xml: &[u8]) -> Result<DeductionSummary, FilingError> {
    let xml_str = std::str::from_utf8(xml.strip_prefix(b"\xef\xbb\xbf").unwrap_or(xml))
        .map_err(|e| FilingError::Xml(format!("deduction XML is not valid UTF-8: {e}")))?;
    let doc = Document::parse(xml_str)
        .map_err(|e| FilingError::Xml(format!("failed to parse deduction XML: {e}")))?;
    let root = doc.root_element();
    let root_tag = root.tag_name().name().to_string();

    let kind = match root_tag.as_str() {
        "TEG800" => DeductionKind::LifeInsurance,
        "TEG810" => DeductionKind::EarthquakeInsurance,
        "TEG700" => DeductionKind::Donation,
        t if t.contains("IRYO") || t == "TEG900" => DeductionKind::MedicalExpense,
        t if t.contains("GENSEN") || t.starts_with("GEN") => DeductionKind::WithholdingSlip,
        _ => DeductionKind::Other,
    };

    let mut issuer_name = None;
    let mut issue_date = root.attribute("sakuseiDay").map(str::to_string);
    let mut total_amount_yen: u64 = 0;

    for node in root.descendants().filter(|n| n.is_element()) {
        let name = node.tag_name().name();
        let text = node.text().map(str::trim).unwrap_or("");
        if text.is_empty() {
            continue;
        }
        if issuer_name.is_none()
            && matches!(
                name,
                "WCA00000"
                    | "KOFUSHA_NM"
                    | "HOKENGAISHA_NM"
                    | "HAKKOUSHA_NM"
                    | "SHIHARAISHA_NM"
                    | "SHIMEI_NM"
                    | "MEISHO"
            )
        {
            issuer_name = Some(text.to_string());
        } else if issue_date.is_none() && (name.ends_with("_DAY") || name.contains("DATE")) {
            issue_date = Some(text.to_string());
        } else if matches!(name, "WCE00350" | "WCF00350")
            || name.contains("KINGAKU")
            || name.contains("HOKENRYO")
            || name.contains("AMOUNT")
        {
            if let Some(val) = parse_yen_digits(text) {
                total_amount_yen = total_amount_yen.saturating_add(val);
            }
        }
    }

    Ok(DeductionSummary {
        kind,
        root_tag,
        issuer_name,
        issue_date,
        total_amount_yen,
    })
}

/// Parse a salary withholding slip (給与所得の源泉徴収票) XML.
pub fn parse_withholding_slip(xml: &[u8]) -> Result<WithholdingSummary, FilingError> {
    let xml_str = std::str::from_utf8(xml.strip_prefix(b"\xef\xbb\xbf").unwrap_or(xml))
        .map_err(|e| FilingError::Xml(format!("withholding XML is not valid UTF-8: {e}")))?;
    let doc = Document::parse(xml_str)
        .map_err(|e| FilingError::Xml(format!("failed to parse withholding XML: {e}")))?;
    let root = doc.root_element();

    let mut summary = WithholdingSummary::default();
    for node in root.descendants().filter(|n| n.is_element()) {
        let name = node.tag_name().name();
        let text = node.text().map(str::trim).unwrap_or("");
        if text.is_empty() {
            continue;
        }
        if summary.payer_name.is_none()
            && matches!(name, "SHIHARAISHA_NM" | "KOFUSHA_NM" | "MEISHO")
        {
            summary.payer_name = Some(text.to_string());
        } else if matches!(name, "SHIHARAI_KINGAKU" | "KYUYO_SYUNYU") {
            if let Some(v) = parse_yen_digits(text) {
                summary.payment_amount_yen = summary.payment_amount_yen.saturating_add(v);
            }
        } else if matches!(name, "GENSEN_CHOSHU" | "CHOSHU_ZEIGAKU") {
            if let Some(v) = parse_yen_digits(text) {
                summary.withheld_tax_yen = summary.withheld_tax_yen.saturating_add(v);
            }
        } else if matches!(name, "SHAKAI_HOKEN" | "SHAKAI_HOKEN_KOJO")
            && let Some(v) = parse_yen_digits(text)
        {
            summary.social_insurance_yen = summary.social_insurance_yen.saturating_add(v);
        }
    }
    Ok(summary)
}

/// Parse a medical expense notice (医療費通知) XML and compute net paid medical expenses.
pub fn parse_medical_notice(xml: &[u8]) -> Result<MedicalExpenseSummary, FilingError> {
    let xml_str = std::str::from_utf8(xml.strip_prefix(b"\xef\xbb\xbf").unwrap_or(xml))
        .map_err(|e| FilingError::Xml(format!("medical XML is not valid UTF-8: {e}")))?;
    let doc = Document::parse(xml_str)
        .map_err(|e| FilingError::Xml(format!("failed to parse medical XML: {e}")))?;
    let root = doc.root_element();

    let mut summary = MedicalExpenseSummary::default();
    for node in root.descendants().filter(|n| n.is_element()) {
        let name = node.tag_name().name();
        let text = node.text().map(str::trim).unwrap_or("");
        if text.is_empty() {
            continue;
        }
        if matches!(name, "IRYO_HI" | "SHIHARAI_GAKU" | "IRYO_KINGAKU") {
            if let Some(v) = parse_yen_digits(text) {
                summary.total_paid_yen = summary.total_paid_yen.saturating_add(v);
                summary.item_count += 1;
            }
        } else if matches!(name, "HOTEN_GAKU" | "HOJO_GAKU")
            && let Some(v) = parse_yen_digits(text)
        {
            summary.reimbursed_yen = summary.reimbursed_yen.saturating_add(v);
        }
    }
    summary.net_medical_yen = summary.total_paid_yen.saturating_sub(summary.reimbursed_yen);
    Ok(summary)
}

fn parse_yen_digits(text: &str) -> Option<u64> {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<u64>().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_life_insurance_fixture_teg800() {
        let xml = include_bytes!("../../../test/fixtures/structured-preview/etax/life-insurance.xml");
        let summary = parse_deduction_certificate(xml).unwrap();
        assert_eq!(summary.kind, DeductionKind::LifeInsurance);
        assert_eq!(summary.root_tag, "TEG800");
        assert_eq!(summary.issuer_name.as_deref(), Some("架空保険株式会社"));
        assert_eq!(summary.issue_date.as_deref(), Some("2026-10-01"));
    }

    #[test]
    fn parses_withholding_slip_and_medical_notice() {
        let gen_xml = r#"<GENSEN>
  <SHIHARAISHA_NM>株式会社空音</SHIHARAISHA_NM>
  <SHIHARAI_KINGAKU>6500000</SHIHARAI_KINGAKU>
  <GENSEN_CHOSHU>210000</GENSEN_CHOSHU>
  <SHAKAI_HOKEN>920000</SHAKAI_HOKEN>
</GENSEN>"#
            .as_bytes();
        let w = parse_withholding_slip(gen_xml).unwrap();
        assert_eq!(w.payer_name.as_deref(), Some("株式会社空音"));
        assert_eq!(w.payment_amount_yen, 6_500_000);
        assert_eq!(w.withheld_tax_yen, 210_000);
        assert_eq!(w.social_insurance_yen, 920_000);

        let iryo_xml = r#"<IRYO>
  <MEISAI><IRYO_HI>85000</IRYO_HI></MEISAI>
  <MEISAI><IRYO_HI>65000</IRYO_HI><HOTEN_GAKU>10000</HOTEN_GAKU></MEISAI>
</IRYO>"#
            .as_bytes();
        let m = parse_medical_notice(iryo_xml).unwrap();
        assert_eq!(m.item_count, 2);
        assert_eq!(m.total_paid_yen, 150_000);
        assert_eq!(m.reimbursed_yen, 10_000);
        assert_eq!(m.net_medical_yen, 140_000);
    }
}
