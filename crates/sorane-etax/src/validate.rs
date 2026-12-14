use roxmltree::Document;
use serde::{Deserialize, Serialize};
use sorane_egov_filing::FilingError;

const DS_NS: &str = "http://www.w3.org/2000/09/xmldsig#";
const ETAX_NS_PREFIX: &str = "http://xml.e-tax.nta.go.jp/XSD/";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XtxValidationIssue {
    pub severity: IssueSeverity,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XtxValidationReport {
    pub valid: bool,
    pub has_signature: bool,
    pub domain: Option<String>,
    pub form_tags: Vec<String>,
    pub issues: Vec<XtxValidationIssue>,
}

/// Validate an e-Tax `.xtx` `<DATA>` XML document before submission / handoff to e-Tax WEB.
pub fn validate_xtx_xml(xml: &[u8]) -> Result<XtxValidationReport, FilingError> {
    let xml_str = std::str::from_utf8(xml.strip_prefix(b"\xef\xbb\xbf").unwrap_or(xml))
        .map_err(|e| FilingError::Xml(format!("e-Tax .xtx is not valid UTF-8: {e}")))?;
    let doc = Document::parse(xml_str)
        .map_err(|e| FilingError::Xml(format!("failed to parse e-Tax .xtx XML: {e}")))?;
    let root = doc.root_element();

    let mut issues = Vec::new();
    let domain = root
        .tag_name()
        .namespace()
        .and_then(|ns| ns.strip_prefix(ETAX_NS_PREFIX))
        .map(str::to_string);

    if root.tag_name().name() != "DATA" {
        issues.push(XtxValidationIssue {
            severity: IssueSeverity::Error,
            code: "ETAX_ROOT_NOT_DATA".into(),
            message: format!("ルート要素が <DATA> ではありません: <{}>", root.tag_name().name()),
        });
    }
    if domain.is_none() {
        issues.push(XtxValidationIssue {
            severity: IssueSeverity::Error,
            code: "ETAX_NAMESPACE_MISSING".into(),
            message: "e-Tax 名前空間 (http://xml.e-tax.nta.go.jp/XSD/...) がありません".into(),
        });
    }

    let it_node = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "IT");
    match it_node {
        None => issues.push(XtxValidationIssue {
            severity: IssueSeverity::Error,
            code: "ETAX_IT_MISSING".into(),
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
                    code: "ETAX_NOZEISHA_NM_EMPTY".into(),
                    message: "<NOZEISHA_NM>（納税者氏名・名称）が空です".into(),
                });
            }

            let nid = it
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "NOZEISHA_ID")
                .and_then(|n| n.text())
                .map(str::trim)
                .unwrap_or("");
            if nid.is_empty() {
                issues.push(XtxValidationIssue {
                    severity: IssueSeverity::Warning,
                    code: "ETAX_NOZEISHA_ID_MISSING".into(),
                    message: "<NOZEISHA_ID>（16桁の利用者識別番号）が未設定です".into(),
                });
            } else if nid.len() != 16 || !nid.chars().all(|c| c.is_ascii_digit()) {
                issues.push(XtxValidationIssue {
                    severity: IssueSeverity::Error,
                    code: "ETAX_NOZEISHA_ID_INVALID".into(),
                    message: format!("利用者識別番号は半角数字16桁である必要があります: {nid}"),
                });
            }

            if let Some(zeimusho) = it
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "ZEIMUSHO")
                && let Some(cd) = zeimusho.attribute("zeimusho_CD")
                && (cd.len() != 5 || !cd.chars().all(|c| c.is_ascii_digit()))
            {
                issues.push(XtxValidationIssue {
                    severity: IssueSeverity::Error,
                    code: "ETAX_ZEIMUSHO_CD_INVALID".into(),
                    message: format!("税務署コードは5桁の半角数字である必要があります: {cd}"),
                });
            }
        }
    }

    let catalog_node = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "CATALOG");
    let mut catalog_refs = Vec::new();
    if let Some(cat) = catalog_node {
        for desc in cat.descendants().filter(|n| n.is_element()) {
            if desc.tag_name().name() == "Description"
                && let Some(about) = desc
                    .attributes()
                    .find(|a| a.name() == "about")
                    .map(|a| a.value().trim_start_matches('#'))
                && !about.is_empty()
            {
                catalog_refs.push(about.to_string());
            }
        }
    } else {
        issues.push(XtxValidationIssue {
            severity: IssueSeverity::Warning,
            code: "ETAX_CATALOG_MISSING".into(),
            message: "<CATALOG> 要素がありません".into(),
        });
    }

    let mut form_tags = Vec::new();
    let mut content_ids = Vec::new();
    match root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "CONTENTS")
    {
        None => issues.push(XtxValidationIssue {
            severity: IssueSeverity::Error,
            code: "ETAX_CONTENTS_MISSING".into(),
            message: "<CONTENTS> 要素がありません".into(),
        }),
        Some(contents) => {
            for child in contents.children().filter(|n| n.is_element()) {
                let tag = child.tag_name().name().to_string();
                content_ids.push(tag.clone());
                if let Some(id_attr) = child.attribute("Id").or_else(|| child.attribute("id")) {
                    content_ids.push(id_attr.to_string());
                }
                form_tags.push(tag);
            }
            if form_tags.is_empty() {
                issues.push(XtxValidationIssue {
                    severity: IssueSeverity::Error,
                    code: "ETAX_CONTENTS_EMPTY".into(),
                    message: "<CONTENTS> 内に申告様式が含まれていません".into(),
                });
            }
        }
    }

    for ref_id in &catalog_refs {
        if !content_ids.iter().any(|c| c == ref_id) {
            issues.push(XtxValidationIssue {
                severity: IssueSeverity::Error,
                code: "ETAX_CATALOG_ORPHAN_REF".into(),
                message: format!("<CATALOG> が参照する様式 '#{ref_id}' が <CONTENTS> 内に存在しません"),
            });
        }
    }
    if !catalog_refs.is_empty() {
        for tag in &form_tags {
            if !catalog_refs.iter().any(|r| r == tag) {
                issues.push(XtxValidationIssue {
                    severity: IssueSeverity::Warning,
                    code: "ETAX_CATALOG_UNLISTED_FORM".into(),
                    message: format!("<CONTENTS> 内の様式 <{tag}> が <CATALOG> に記載されていません"),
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
            code: "ETAX_UNSIGNED".into(),
            message: "電子署名 (<ds:Signature>) が未付与です（e-Tax WEB 版で署名するか JPKI 署名を付与してください）".into(),
        });
    }

    let valid = !issues.iter().any(|i| i.severity == IssueSeverity::Error);
    Ok(XtxValidationReport {
        valid,
        has_signature,
        domain,
        form_tags,
        issues,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EtaxHeader, TaxDomain, XtxContentForm, XtxPackage};

    #[test]
    fn validates_well_formed_unsigned_and_invalid_xtx() {
        let pkg = XtxPackage {
            domain: TaxDomain::Shotoku,
            header: EtaxHeader {
                nozeisha_id: Some("1234567890123456".into()),
                nozeisha_nm: "空音 太郎".into(),
                nozeisha_kana: None,
                nozeisha_adr: None,
                zeimusho_cd: Some("01101".into()),
                zeimusho_nm: Some("麹町".into()),
                teisyutsu_date: Some("2026-12-11".into()),
                tetsuzuki_cd: None,
                tetsuzuki_nm: None,
            },
            forms: vec![XtxContentForm {
                form_id: "KOA110".into(),
                xml_fragment: "<KOA110 VR=\"1.0\"/>".into(),
            }],
        };

        let bytes = pkg.build_unsigned_xml().unwrap();
        let report = validate_xtx_xml(&bytes).unwrap();
        assert!(report.valid);
        assert!(!report.has_signature);
        assert_eq!(report.domain.as_deref(), Some("shotoku"));
        assert_eq!(report.form_tags, vec!["KOA110"]);
        assert!(report.issues.iter().any(|i| i.code == "ETAX_UNSIGNED"));

        let bad_xml = r#"<DATA xmlns="http://xml.e-tax.nta.go.jp/XSD/shotoku"><IT><NOZEISHA_ID>123</NOZEISHA_ID><NOZEISHA_NM/></IT></DATA>"#.as_bytes();
        let bad_report = validate_xtx_xml(bad_xml).unwrap();
        assert!(!bad_report.valid);
        assert!(bad_report.issues.iter().any(|i| i.code == "ETAX_NOZEISHA_ID_INVALID"));
        assert!(bad_report.issues.iter().any(|i| i.code == "ETAX_NOZEISHA_NM_EMPTY"));
        assert!(bad_report.issues.iter().any(|i| i.code == "ETAX_CONTENTS_MISSING"));

        let mismatch_xml = r##"<DATA xmlns="http://xml.e-tax.nta.go.jp/XSD/shotoku">
          <IT><NOZEISHA_NM>空音 太郎</NOZEISHA_NM></IT>
          <CATALOG><RDF:RDF xmlns:RDF="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><RDF:Description RDF:about="#MISSING"/></RDF:RDF></CATALOG>
          <CONTENTS><KOA110 VR="1.0"/></CONTENTS>
        </DATA>"##.as_bytes();
        let mismatch_report = validate_xtx_xml(mismatch_xml).unwrap();
        assert!(!mismatch_report.valid);
        assert!(mismatch_report.issues.iter().any(|i| i.code == "ETAX_CATALOG_ORPHAN_REF"));
        assert!(mismatch_report.issues.iter().any(|i| i.code == "ETAX_CATALOG_UNLISTED_FORM"));
    }
}
