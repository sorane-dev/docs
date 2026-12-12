use roxmltree::Document;
use serde::{Deserialize, Serialize};
use sorane_egov_filing::FilingError;

/// Category of an NTA e-Tax deduction certificate XML.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeductionKind {
    /// 生命保険料控除証明書 (`TEG800`)
    LifeInsurance,
    /// 地震保険料控除証明書 (`TEG810`)
    EarthquakeInsurance,
    /// 寄附金控除証明書 (`TEG700`)
    Donation,
    /// その他の控除証明書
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
            let digits: String = text.chars().filter(char::is_ascii_digit).collect();
            if let Ok(val) = digits.parse::<u64>() {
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
}
