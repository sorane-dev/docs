use std::fmt::Write as _;

use roxmltree::Document;
use serde::{Deserialize, Serialize};
use sorane_egov_filing::{FilingError, XmlSigner, iso_to_wareki, sign_xml_sha256_with_target};

use crate::deduction::WithholdingSummary;
use crate::validate::{IssueSeverity, XtxValidationIssue, XtxValidationReport};

const ELTAX_NS: &str = "http://www.eltax.jp/XSD/kyotsu";
const DS_NS: &str = "http://www.w3.org/2000/09/xmldsig#";

/// Header metadata for an eLTAX (地方税電子申告) `<IT>` block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EltaxHeader {
    /// 11-digit eLTAX user ID (利用者ID), if assigned.
    pub riyosha_id: Option<String>,
    /// Taxpayer / filer name.
    pub name: String,
    /// Taxpayer address.
    pub address: Option<String>,
    /// 6-digit local government code (地方公共団体コード).
    pub municipality_code: Option<String>,
    /// Municipality name.
    pub municipality_name: Option<String>,
    /// Submission date in ISO `YYYY-MM-DD`.
    pub teisyutsu_date: Option<String>,
}

impl EltaxHeader {
    pub fn from_etax_header(h: &crate::EtaxHeader) -> Self {
        Self {
            riyosha_id: h.nozeisha_id.clone(),
            name: h.nozeisha_nm.clone(),
            address: h.nozeisha_adr.clone(),
            municipality_code: h.zeimusho_cd.clone(),
            municipality_name: h.zeimusho_nm.clone(),
            teisyutsu_date: h.teisyutsu_date.clone(),
        }
    }
}

/// Salary payment report draft (`R0100` 給与支払報告書).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SalaryPaymentReportDraft {
    pub tax_year: u16,
    pub payer_name: String,
    pub recipient_name: String,
    pub payment_amount_yen: u64,
    pub withheld_tax_yen: u64,
    pub social_insurance_yen: u64,
}

impl SalaryPaymentReportDraft {
    /// Build a salary payment report directly from a parsed withholding slip (源泉徴収票).
    pub fn from_withholding_slip(
        tax_year: u16,
        recipient_name: impl Into<String>,
        slip: &WithholdingSummary,
    ) -> Self {
        Self {
            tax_year,
            payer_name: slip
                .payer_name
                .clone()
                .unwrap_or_else(|| "支払者未設定".to_string()),
            recipient_name: recipient_name.into(),
            payment_amount_yen: slip.payment_amount_yen,
            withheld_tax_yen: slip.withheld_tax_yen,
            social_insurance_yen: slip.social_insurance_yen,
        }
    }

    /// Render `<R0100>` XML fragment.
    pub fn build_r0100_fragment(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "<R0100 VR=\"1.0\">");
        let _ = writeln!(out, "  <NENBUN>{}</NENBUN>", self.tax_year);
        let _ = writeln!(out, "  <SHIHARAISHA_NM>{}</SHIHARAISHA_NM>", escape_xml(&self.payer_name));
        let _ = writeln!(out, "  <JUHIMUSHA_NM>{}</JUHIMUSHA_NM>", escape_xml(&self.recipient_name));
        let _ = writeln!(out, "  <SHIHARAI_KINGAKU>{}</SHIHARAI_KINGAKU>", self.payment_amount_yen);
        let _ = writeln!(out, "  <GENSEN_CHOSHU>{}</GENSEN_CHOSHU>", self.withheld_tax_yen);
        let _ = writeln!(out, "  <SHAKAI_HOKEN>{}</SHAKAI_HOKEN>", self.social_insurance_yen);
        out.push_str("</R0100>");
        out
    }
}

/// Local corporate inhabitant/enterprise tax draft (`C2000` 法人住民税申告書).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalCorporateTaxDraft {
    pub corporate_number: Option<String>,
    pub taxable_income_yen: u64,
    pub local_tax_yen: u64,
}

impl LocalCorporateTaxDraft {
    /// Render `<C2000>` XML fragment.
    pub fn build_c2000_fragment(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "<C2000 VR=\"1.0\">");
        if let Some(cn) = &self.corporate_number
            && !cn.trim().is_empty()
        {
            let _ = writeln!(out, "  <HOJIN_NO>{}</HOJIN_NO>", escape_xml(cn.trim()));
        }
        let _ = writeln!(out, "  <SHOTOKU_KINGAKU>{}</SHOTOKU_KINGAKU>", self.taxable_income_yen);
        let _ = writeln!(out, "  <HOJIN_JUMIN_ZEI>{}</HOJIN_JUMIN_ZEI>", self.local_tax_yen);
        out.push_str("</C2000>");
        out
    }
}

/// Complete eLTAX `<DATA>` package ready for serialization and optional XML-DSig signing.
#[derive(Debug, Clone)]
pub struct EltaxPackage {
    pub header: EltaxHeader,
    pub forms: Vec<crate::XtxContentForm>,
}

impl EltaxPackage {
    pub fn build_unsigned_xml(&self) -> Result<Vec<u8>, FilingError> {
        if self.header.name.trim().is_empty() {
            return Err(FilingError::Xml(
                "eLTAX header requires non-empty name".into(),
            ));
        }
        if self.forms.is_empty() {
            return Err(FilingError::Xml(
                "eLTAX package requires at least one form".into(),
            ));
        }

        let mut xml = String::with_capacity(2048);
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        let _ = writeln!(xml, "<DATA xmlns=\"{ELTAX_NS}\">");
        xml.push_str("  <IT Id=\"IT\">\n");
        if let Some(id) = &self.header.riyosha_id
            && !id.trim().is_empty()
        {
            let _ = writeln!(xml, "    <RIYOSHA_ID>{}</RIYOSHA_ID>", escape_xml(id.trim()));
        }
        let _ = writeln!(xml, "    <NOZEISHA_NM>{}</NOZEISHA_NM>", escape_xml(self.header.name.trim()));
        if let Some(adr) = &self.header.address
            && !adr.trim().is_empty()
        {
            let _ = writeln!(xml, "    <NOZEISHA_ADR>{}</NOZEISHA_ADR>", escape_xml(adr.trim()));
        }
        if let Some(mname) = &self.header.municipality_name
            && !mname.trim().is_empty()
        {
            if let Some(mcode) = &self.header.municipality_code {
                let _ = writeln!(
                    xml,
                    "    <DANTAI dantai_CD=\"{}\">{}</DANTAI>",
                    escape_xml(mcode.trim()),
                    escape_xml(mname.trim())
                );
            } else {
                let _ = writeln!(xml, "    <DANTAI>{}</DANTAI>", escape_xml(mname.trim()));
            }
        }
        if let Some(day) = &self.header.teisyutsu_date
            && let Some((era, yy, mm, dd)) = iso_to_wareki(day)
        {
            let _ = writeln!(
                xml,
                "    <TEISYUTSU_DAY><era>{era}</era><yy>{yy:02}</yy><mm>{mm:02}</mm><dd>{dd:02}</dd></TEISYUTSU_DAY>"
            );
        }
        xml.push_str("  </IT>\n");
        xml.push_str("  <CONTENTS Id=\"CONTENTS\">\n");
        for f in &self.forms {
            let trimmed = f
                .xml_fragment
                .trim()
                .strip_prefix("<?xml")
                .and_then(|rest| rest.split_once("?>").map(|(_, after)| after.trim_start()))
                .unwrap_or_else(|| f.xml_fragment.trim());
            let _ = writeln!(xml, "    {trimmed}");
        }
        xml.push_str("  </CONTENTS>\n");
        xml.push_str("</DATA>");
        Ok(xml.into_bytes())
    }

    pub fn build_signed_xml(
        &self,
        signer: &dyn XmlSigner,
        signature_id: Option<&str>,
    ) -> Result<Vec<u8>, FilingError> {
        let unsigned = self.build_unsigned_xml()?;
        sign_xml_sha256_with_target(&unsigned, Some("CONTENTS"), signer, signature_id)
    }
}

/// Validate an eLTAX XML document.
pub fn validate_eltax_xml(xml: &[u8]) -> Result<XtxValidationReport, FilingError> {
    let xml_str = std::str::from_utf8(xml.strip_prefix(b"\xef\xbb\xbf").unwrap_or(xml))
        .map_err(|e| FilingError::Xml(format!("eLTAX XML is not valid UTF-8: {e}")))?;
    let doc = Document::parse(xml_str)
        .map_err(|e| FilingError::Xml(format!("failed to parse eLTAX XML: {e}")))?;
    let root = doc.root_element();

    let mut issues = Vec::new();
    let ns = root.tag_name().namespace().unwrap_or("");
    let is_eltax_ns = ns.contains("eltax.jp/");
    if root.tag_name().name() != "DATA" {
        issues.push(XtxValidationIssue {
            severity: IssueSeverity::Error,
            code: "ELTAX_ROOT_NOT_DATA".into(),
            message: format!("ルート要素が <DATA> ではありません: <{}>", root.tag_name().name()),
        });
    }
    if !is_eltax_ns {
        issues.push(XtxValidationIssue {
            severity: IssueSeverity::Error,
            code: "ELTAX_NAMESPACE_MISSING".into(),
            message: "eLTAX 名前空間 (http://www.eltax.jp/...) がありません".into(),
        });
    }

    match root.children().find(|n| n.is_element() && n.tag_name().name() == "IT") {
        None => issues.push(XtxValidationIssue {
            severity: IssueSeverity::Error,
            code: "ELTAX_IT_MISSING".into(),
            message: "<IT> ヘッダ要素がありません".into(),
        }),
        Some(it) => {
            let nm = it
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "NOZEISHA_NM")
                .and_then(|n| n.text())
                .map(str::trim)
                .unwrap_or("");
            if nm.is_empty() {
                issues.push(XtxValidationIssue {
                    severity: IssueSeverity::Error,
                    code: "ELTAX_NOZEISHA_NM_EMPTY".into(),
                    message: "<NOZEISHA_NM> が空です".into(),
                });
            }
        }
    }

    let mut form_tags = Vec::new();
    match root.children().find(|n| n.is_element() && n.tag_name().name() == "CONTENTS") {
        None => issues.push(XtxValidationIssue {
            severity: IssueSeverity::Error,
            code: "ELTAX_CONTENTS_MISSING".into(),
            message: "<CONTENTS> 要素がありません".into(),
        }),
        Some(contents) => {
            for child in contents.children().filter(|n| n.is_element()) {
                form_tags.push(child.tag_name().name().to_string());
            }
            if form_tags.is_empty() {
                issues.push(XtxValidationIssue {
                    severity: IssueSeverity::Error,
                    code: "ELTAX_CONTENTS_EMPTY".into(),
                    message: "<CONTENTS> 内に様式が含まれていません".into(),
                });
            }
        }
    }

    let has_signature = root.descendants().any(|n| {
        n.is_element()
            && n.tag_name().name() == "Signature"
            && n.tag_name().namespace() == Some(DS_NS)
    });
    if !has_signature {
        issues.push(XtxValidationIssue {
            severity: IssueSeverity::Warning,
            code: "ELTAX_UNSIGNED".into(),
            message: "電子署名 (<ds:Signature>) が未付与です".into(),
        });
    }

    let valid = !issues.iter().any(|i| i.severity == IssueSeverity::Error);
    Ok(XtxValidationReport {
        valid,
        has_signature,
        domain: is_eltax_ns.then(|| "eltax".to_string()),
        form_tags,
        issues,
    })
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deduction::parse_withholding_slip;

    #[test]
    fn builds_and_validates_eltax_salary_payment_report_from_withholding_slip() {
        let gen_xml = r#"<GENSEN>
  <SHIHARAISHA_NM>空音株式会社</SHIHARAISHA_NM>
  <SHIHARAI_KINGAKU>5000000</SHIHARAI_KINGAKU>
  <GENSEN_CHOSHU>150000</GENSEN_CHOSHU>
  <SHAKAI_HOKEN>720000</SHAKAI_HOKEN>
</GENSEN>"#;
        let slip = parse_withholding_slip(gen_xml.as_bytes()).unwrap();
        let report_draft = SalaryPaymentReportDraft::from_withholding_slip(2026, "空音 太郎", &slip);
        let pkg = EltaxPackage {
            header: EltaxHeader {
                riyosha_id: Some("12345678901".into()),
                name: "空音株式会社".into(),
                address: Some("東京都千代田区1-1-1".into()),
                municipality_code: Some("131016".into()),
                municipality_name: Some("東京都千代田区".into()),
                teisyutsu_date: Some("2026-01-31".into()),
            },
            forms: vec![crate::XtxContentForm {
                form_id: "R0100".into(),
                xml_fragment: report_draft.build_r0100_fragment(),
            }],
        };

        let bytes = pkg.build_unsigned_xml().unwrap();
        let val = validate_eltax_xml(&bytes).unwrap();
        assert!(val.valid, "issues: {:?}", val.issues);
        assert_eq!(val.domain.as_deref(), Some("eltax"));
        assert_eq!(val.form_tags, vec!["R0100"]);

        let bad_ns = b"<DATA xmlns=\"http://example.com\"><IT><NOZEISHA_NM>A</NOZEISHA_NM></IT><CONTENTS><R0100/></CONTENTS></DATA>";
        let bad_val = validate_eltax_xml(bad_ns).unwrap();
        assert!(!bad_val.valid);
        assert!(bad_val.issues.iter().any(|i| i.code == "ELTAX_NAMESPACE_MISSING"));

        let missing_it = b"<DATA xmlns=\"http://www.eltax.jp/XSD/kyotsu\"><CONTENTS/></DATA>";
        let missing_val = validate_eltax_xml(missing_it).unwrap();
        assert!(!missing_val.valid);
        assert!(missing_val.issues.iter().any(|i| i.code == "ELTAX_IT_MISSING"));
        assert!(missing_val.issues.iter().any(|i| i.code == "ELTAX_CONTENTS_EMPTY"));
    }
}
