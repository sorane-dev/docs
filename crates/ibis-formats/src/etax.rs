//! 国税電子申告 (e-Tax `.xtx`/`.xml`)・地方税 (eLTAX) XML の判定と Markdown サマリ出力。

use crate::{Error, format_util::decode_xml_bytes};

#[derive(Debug, Clone)]
pub struct EtaxField {
    pub path: String,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct EtaxSignatureInfo {
    pub signature_method: Option<String>,
    pub digest_method: Option<String>,
    pub reference_uri: Option<String>,
    pub has_x509: bool,
    pub cert_issuer: Option<String>,
    pub cert_subject: Option<String>,
    pub cert_validity: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EtaxReport {
    pub system_name: String,
    pub root_tag: String,
    pub namespace: String,
    pub version: Option<String>,
    pub software: Option<String>,
    pub author: Option<String>,
    pub created_day: Option<String>,
    pub forms: Vec<(String, Option<String>)>,
    pub signature: Option<EtaxSignatureInfo>,
    pub fields: Vec<EtaxField>,
}

/// バイト列が e-Tax (`.xtx`/`.xml`) または eLTAX XML かどうかを判定する。
pub fn is_etax(data: &[u8]) -> bool {
    sorane_gov_xml::formats::etax::is_etax_xml(data)
        || sorane_gov_xml::formats::etax::is_eltax_xml(data)
}

/// e-Tax / eLTAX XML を解析して構造化レポートを返す。
pub fn inspect_etax(data: &[u8]) -> Result<EtaxReport, Error> {
    let doc = sorane_gov_xml::formats::etax::inspect(data)
        .map_err(|e| Error::new(e.to_string()))?;
    let system_name = if doc.kind == sorane_gov_xml::DocKind::Eltax {
        "eLTAX (地方税電子申告 XML)".to_string()
    } else {
        "e-Tax (国税電子申告・申請 XML)".to_string()
    };
    let meta = |label: &str| {
        doc.metadata
            .iter()
            .find(|kv| kv.label == label)
            .map(|kv| kv.value.clone())
    };
    let version = meta("様式バージョン (VR)");
    let software = meta("作成ソフト");
    let author = meta("作成者");
    let created_day = meta("作成日");

    let mut forms = Vec::new();
    if let Some(sec) = doc.sections.iter().find(|s| s.title == "収録帳票一覧") {
        for row in &sec.rows {
            let code = row.first().map(String::as_str).unwrap_or("");
            let vr = row.get(2).map(String::as_str).unwrap_or("-");
            if code == "IT" {
                forms.push(("IT (基本メタ情報)".to_string(), None));
            } else if !code.is_empty() {
                forms.push((code.to_string(), (vr != "-").then(|| vr.to_string())));
            }
        }
    }

    let mut signature = doc.signatures.first().map(|sig| {
        let (mut cert_issuer, mut cert_subject, mut cert_validity) =
            if let Some(cert) = sig.x509_cert.as_ref() {
                let issuer = cert.issuer_cn.clone().or_else(|| cert.issuer.clone());
                let subject = cert.subject_cn.clone().or_else(|| cert.subject.clone());
                let validity = match (&cert.not_before, &cert.not_after) {
                    (Some(nb), Some(na)) => Some(format!(
                        "{} 〜 {}",
                        &nb[..nb.len().min(10)],
                        &na[..na.len().min(10)]
                    )),
                    _ => None,
                };
                (issuer, subject, validity)
            } else {
                (None, None, None)
            };

        // Fallback for minimal synthetic DER snippets that lack full X.509 framing.
        if sig.has_x509_certificate
            && (cert_issuer.is_none() || cert_subject.is_none() || cert_validity.is_none())
        {
            let text = decode_xml_bytes(data);
            if let Ok(parsed) = crate::format_util::parse_xml_bounded(
                &text,
                "e-Tax XML",
                crate::format_util::DEFAULT_MAX_XML_BYTES,
                crate::format_util::DEFAULT_MAX_XML_NODES,
            ) && let Some(b64) = parsed
                .descendants()
                .find(|n| n.is_element() && n.tag_name().name() == "X509Certificate")
                .and_then(|n| n.text())
                && let Some((iss, subj, val)) = crate::xmldsig::parse_x509_summary(b64)
            {
                if cert_issuer.is_none() {
                    cert_issuer = iss;
                }
                if cert_subject.is_none() {
                    cert_subject = subj;
                }
                if cert_validity.is_none() {
                    cert_validity = val;
                }
            }
        }

        EtaxSignatureInfo {
            signature_method: sig.signature_method.clone(),
            digest_method: sig.references.first().and_then(|r| r.digest_method.clone()),
            reference_uri: sig.references.first().and_then(|r| r.uri.clone()),
            has_x509: sig.has_x509_certificate,
            cert_issuer,
            cert_subject,
            cert_validity,
        }
    });

    // Workaround for sorane-gov-xml 0.8.0: `is_xmldsig_or_local` skips `<Signature>`
    // elements that inherit a non-XMLDSig default namespace (e.g. e-Tax `XSD/hojin`).
    if signature.is_none() && data.windows(9).any(|w| w == b"Signature") {
        let text = decode_xml_bytes(data);
        if let Ok(parsed) = crate::format_util::parse_xml_bounded(
            &text,
            "e-Tax XML",
            crate::format_util::DEFAULT_MAX_XML_BYTES,
            crate::format_util::DEFAULT_MAX_XML_NODES,
        ) && let Some(sig_node) = parsed
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "Signature")
        {
            let signature_method = sig_node
                .descendants()
                .find(|n| n.is_element() && n.tag_name().name() == "SignatureMethod")
                .and_then(|n| n.attribute("Algorithm"))
                .map(str::to_owned);
            let digest_method = sig_node
                .descendants()
                .find(|n| n.is_element() && n.tag_name().name() == "DigestMethod")
                .and_then(|n| n.attribute("Algorithm"))
                .map(str::to_owned);
            let reference_uri = sig_node
                .descendants()
                .find(|n| n.is_element() && n.tag_name().name() == "Reference")
                .and_then(|n| n.attribute("URI"))
                .map(str::to_owned);
            let x509_b64 = sig_node
                .descendants()
                .find(|n| n.is_element() && n.tag_name().name() == "X509Certificate")
                .and_then(|n| n.text());
            let has_x509 = x509_b64.is_some();
            let (mut cert_issuer, mut cert_subject, mut cert_validity) = (None, None, None);
            if let Some(b64) = x509_b64 {
                if let Some(cert) = sorane_gov_xml::x509::parse_x509_base64(b64) {
                    cert_issuer = cert.issuer_cn.or(cert.issuer);
                    cert_subject = cert.subject_cn.or(cert.subject);
                    cert_validity = match (&cert.not_before, &cert.not_after) {
                        (Some(nb), Some(na)) => Some(format!(
                            "{} 〜 {}",
                            &nb[..nb.len().min(10)],
                            &na[..na.len().min(10)]
                        )),
                        _ => None,
                    };
                }
                if (cert_issuer.is_none() || cert_subject.is_none() || cert_validity.is_none())
                    && let Some((iss, subj, val)) = crate::xmldsig::parse_x509_summary(b64)
                {
                    if cert_issuer.is_none() {
                        cert_issuer = iss;
                    }
                    if cert_subject.is_none() {
                        cert_subject = subj;
                    }
                    if cert_validity.is_none() {
                        cert_validity = val;
                    }
                }
            }
            signature = Some(EtaxSignatureInfo {
                signature_method,
                digest_method,
                reference_uri,
                has_x509,
                cert_issuer,
                cert_subject,
                cert_validity,
            });
        }
    }

    let fields = doc
        .fields
        .into_iter()
        .take(300)
        .map(|f| EtaxField {
            path: f.path,
            value: f.value,
        })
        .collect();

    Ok(EtaxReport {
        system_name,
        root_tag: doc.root_element,
        namespace: doc.namespace.unwrap_or_default(),
        version,
        software,
        author,
        created_day,
        forms,
        signature,
        fields,
    })
}

fn etax_label(path: &str) -> Option<&'static str> {
    let leaf = path.rsplit('/').next().unwrap_or(path);
    match leaf {
        "NOZEISHA_NM" => Some("納税者氏名・名称"),
        "NOZEISHA_ADR" => Some("納税者住所"),
        "NOZEISHA_ID" => Some("利用者識別番号"),
        "NOZEISHA_TEL" => Some("電話番号"),
        "NOZEISHA_BANGO" => Some("法人番号・個人番号"),
        "ZEIMUSHO_NM" => Some("提出先税務署"),
        "TEISYUTSU_DAY" => Some("提出年月日"),
        "NENBUN" => Some("年分"),
        "JIGYO_NENDO_FROM" => Some("事業年度（自）"),
        "JIGYO_NENDO_TO" => Some("事業年度（至）"),
        "DAIRI_NM" => Some("税理士等氏名"),
        "KANPU_KIN" => Some("還付金額"),
        "NOFU_KIN" => Some("納付税額"),
        "SYOTOKU_ZEI" => Some("所得税額"),
        "HOJIN_ZEI" => Some("法人税額"),
        "SHOHI_ZEI" => Some("消費税額"),
        "KAZEI_HYOJUN" => Some("課税標準額"),
        "ZEIGAKU" => Some("税額"),
        "KOUJO_KNG" | "KOJO_KNG" => Some("控除額"),
        "HKG_SYOKEN_NO" => Some("証券番号"),
        "HKG_KAISHA_NM" => Some("保険会社名"),
        "HKG_KEIYAKU_NM" => Some("契約者名"),
        "HKG_SHURUI" => Some("保険種類"),
        "HKG_KINGAKU" => Some("証明額"),
        _ => None,
    }
}


/// e-Tax / eLTAX XML の概要と抽出項目を Markdown で返す。
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let r = inspect_etax(data)?;
    let mut out = format!("# {}\n\n", r.system_name);
    out.push_str(&format!("- **ルート要素**: `<{}>`\n", r.root_tag));
    if !r.namespace.is_empty() {
        out.push_str(&format!("- **名前空間**: `{}`\n", r.namespace));
    }
    if let Some(vr) = &r.version {
        out.push_str(&format!("- **様式バージョン (`VR`)**: `{vr}`\n"));
    }
    if let Some(sw) = &r.software {
        out.push_str(&format!("- **作成ソフト (`softNM`)**: {sw}\n"));
    }
    if let Some(author) = &r.author {
        out.push_str(&format!("- **作成者 (`sakuseiNM`)**: {author}\n"));
    }
    if let Some(day) = &r.created_day {
        out.push_str(&format!("- **作成日 (`sakuseiDay`)**: {day}\n"));
    }

    if !r.forms.is_empty() {
        let form_list: Vec<String> = r
            .forms
            .iter()
            .map(|(name, vr)| match vr {
                Some(v) => format!("`{name}` (VR {v})"),
                None => format!("`{name}`"),
            })
            .collect();
        out.push_str(&format!("- **収録様式**: {}\n", form_list.join(", ")));
    }

    if let Some(sig) = &r.signature {
        out.push_str("- **電子署名 (XMLDSig)**: 付与あり");
        if sig.has_x509 {
            out.push_str(" (X.509 証明書含む)");
        }
        out.push('\n');
        if let Some(sm) = &sig.signature_method {
            out.push_str(&format!("  - 署名方式: `{sm}`\n"));
        }
        if let Some(dm) = &sig.digest_method {
            out.push_str(&format!("  - ダイジェスト: `{dm}`\n"));
        }
        if let Some(subj) = &sig.cert_subject {
            out.push_str(&format!("  - 証明書 Subject (CN): {subj}\n"));
        }
        if let Some(iss) = &sig.cert_issuer {
            out.push_str(&format!("  - 証明書 Issuer (CN): {iss}\n"));
        }
        if let Some(val) = &sig.cert_validity {
            out.push_str(&format!("  - 証明書 有効期間: {val}\n"));
        }
    } else {
        out.push_str("- **電子署名 (XMLDSig)**: なし\n");
    }

    if !r.fields.is_empty() {
        out.push_str("\n## 抽出項目一覧\n\n");
        let mut current_group = String::new();
        for f in &r.fields {
            let group = f.path.split('/').next().unwrap_or("");
            if group != current_group {
                current_group = group.to_string();
                out.push_str(&format!("\n### 様式 / セクション: `{current_group}`\n\n"));
                out.push_str("| 項目名 / パス | 値 |\n|---|---|\n");
            }
            let path_esc = f.path.replace('|', "\\|");
            let label_cell = match etax_label(&f.path) {
                Some(lbl) => format!("{lbl} (`{path_esc}`)"),
                None => format!("`{path_esc}`"),
            };
            out.push_str(&format!(
                "| {} | {} |\n",
                label_cell,
                f.value.replace('|', "\\|").replace(['\r', '\n'], " ")
            ));
        }
    }

    Ok(out)
}

fn etax_truncate(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

/// e-Tax / eLTAX XML を帳票レイアウトの SVG プレビューとして描画する。
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    use std::fmt::Write as _;

    let r = inspect_etax(data)?;
    let text = decode_xml_bytes(data);
    let checks = crate::xmldsig::verify_xml_signatures(text.as_bytes());

    let (badge_bg, badge_text) = if r.signature.is_none() && checks.is_empty() {
        ("#475569", "XML署名なし".to_string())
    } else if checks
        .iter()
        .any(|c| matches!(c.signature_check, crate::xmldsig::XmlSigCheck::Mismatch))
    {
        ("#dc2626", "XML署名: 不一致".to_string())
    } else if checks
        .iter()
        .any(|c| matches!(c.signature_check, crate::xmldsig::XmlSigCheck::Match))
    {
        ("#15803d", "XML署名: 一致".to_string())
    } else {
        ("#b45309", "XML署名あり (要確認)".to_string())
    };

    let find_val = |leaf_name: &str| -> Option<&str> {
        r.fields
            .iter()
            .find(|f| f.path.rsplit('/').next() == Some(leaf_name))
            .map(|f| f.value.as_str())
    };

    let taxpayer = find_val("NOZEISHA_NM").unwrap_or("-");
    let tax_office = find_val("ZEIMUSHO_NM").unwrap_or("-");
    let submit_day = find_val("TEISYUTSU_DAY")
        .or(r.created_day.as_deref())
        .unwrap_or("-");
    let forms_summary = if r.forms.is_empty() {
        r.root_tag.clone()
    } else {
        r.forms
            .iter()
            .take(4)
            .map(|(f, v)| match v {
                Some(ver) => format!("{f} (v{ver})"),
                None => f.clone(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    };

    let visible: Vec<&EtaxField> = r.fields.iter().take(16).collect();
    let rows = visible.len().max(1);
    let width = 800.0;
    let table_top = 188.0;
    let row_h = 28.0;
    let height = (table_top + rows as f64 * row_h + 44.0).max(320.0);

    let title = format!("{} ({})", r.system_name, r.root_tag);
    let mut canvas = crate::format_util::SvgCanvas::new(width, height, "#f8fafc")
        .with_header(&etax_truncate(&title, 54), 40.0, "#0f172a");
    let body = canvas.body_mut();

    let _ = writeln!(
        body,
        "<rect x=\"604\" y=\"8\" width=\"180\" height=\"24\" rx=\"12\" fill=\"{badge_bg}\"/>\n\
         <text x=\"694\" y=\"24\" text-anchor=\"middle\" fill=\"#ffffff\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">{}</text>",
        crate::format_util::escape_xml(&badge_text)
    );
    let _ = writeln!(
        body,
        "<rect x=\"20\" y=\"54\" width=\"760\" height=\"116\" rx=\"6\" fill=\"#ffffff\" stroke=\"#cbd5e1\" stroke-width=\"1\"/>"
    );
    let _ = writeln!(
        body,
        "<text x=\"36\" y=\"80\" fill=\"#0f172a\" font-family=\"sans-serif\" font-size=\"16\" font-weight=\"bold\">{}</text>",
        crate::format_util::escape_xml(&etax_truncate(&format!("様式: {forms_summary}"), 46))
    );
    let _ = writeln!(
        body,
        "<text x=\"36\" y=\"106\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>\n\
         <text x=\"36\" y=\"128\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>\n\
         <text x=\"420\" y=\"106\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>\n\
         <text x=\"420\" y=\"128\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>",
        crate::format_util::escape_xml(&etax_truncate(&format!("納税者: {taxpayer}"), 34)),
        crate::format_util::escape_xml(&etax_truncate(&format!("提出先: {tax_office}"), 34)),
        crate::format_util::escape_xml(&etax_truncate(&format!("提出/作成日: {submit_day}"), 32)),
        crate::format_util::escape_xml(&etax_truncate(
            &format!("ソフト: {}", r.software.as_deref().unwrap_or("-")),
            32
        ))
    );
    let _ = writeln!(
        body,
        "<text x=\"36\" y=\"154\" fill=\"#64748b\" font-family=\"sans-serif\" font-size=\"11\">{}</text>",
        crate::format_util::escape_xml(&etax_truncate(
            &format!("NS: {} / 抽出項目: {}件", r.namespace, r.fields.len()),
            72
        ))
    );
    let _ = writeln!(
        body,
        "<rect x=\"20\" y=\"{table_top:.0}\" width=\"760\" height=\"26\" fill=\"#e2e8f0\"/>\n\
         <text x=\"32\" y=\"{:.0}\" fill=\"#1e293b\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">項目名 / パス</text>\n\
         <text x=\"340\" y=\"{:.0}\" fill=\"#1e293b\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">値</text>",
        table_top + 17.0,
        table_top + 17.0
    );

    if visible.is_empty() {
        let y = table_top + 26.0;
        let _ = writeln!(
            body,
            "<rect x=\"20\" y=\"{y:.0}\" width=\"760\" height=\"{row_h:.0}\" fill=\"#ffffff\" stroke=\"#e2e8f0\" stroke-width=\"1\"/>\n\
             <text x=\"32\" y=\"{:.0}\" fill=\"#64748b\" font-family=\"sans-serif\" font-size=\"11\">(表示可能な記載項目がありません)</text>",
            y + 18.0
        );
    } else {
        for (idx, field) in visible.iter().enumerate() {
            let y = table_top + 26.0 + idx as f64 * row_h;
            let fill = if idx % 2 == 0 { "#ffffff" } else { "#f8fafc" };
            let label = match etax_label(&field.path) {
                Some(lbl) => format!("{lbl} ({})", field.path),
                None => field.path.clone(),
            };
            let _ = writeln!(
                body,
                "<rect x=\"20\" y=\"{y:.0}\" width=\"760\" height=\"{row_h:.0}\" fill=\"{fill}\" stroke=\"#e2e8f0\" stroke-width=\"1\"/>\n\
                 <text x=\"32\" y=\"{:.0}\" fill=\"#475569\" font-family=\"sans-serif\" font-size=\"11\">{}</text>\n\
                 <text x=\"340\" y=\"{:.0}\" fill=\"#0f172a\" font-family=\"sans-serif\" font-size=\"11\">{}</text>",
                y + 18.0,
                crate::format_util::escape_xml(&etax_truncate(&label, 36)),
                y + 18.0,
                crate::format_util::escape_xml(&etax_truncate(&field.value, 40))
            );
        }
    }

    Ok(canvas.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_namespace_declaration_alone_does_not_make_an_etax_document() {
        assert!(!is_etax(br#"<memo xmlns:tax="http://xml.e-tax.nta.go.jp/XSD/kyotsu">
            <link>https://xml.e-tax.nta.go.jp/</link></memo>"#));
    }

    #[test]
    fn parses_etax_life_insurance_fixture_and_renders_markdown() {
        let xml = include_bytes!("../../../test/fixtures/structured-preview/etax/life-insurance.xml");
        assert!(is_etax(xml));
        let report = inspect_etax(xml).unwrap();
        assert_eq!(report.root_tag, "TEG800");
        assert_eq!(report.version.as_deref(), Some("1.1"));
        assert!(report.signature.is_some());
        assert!(report.fields.iter().any(|f| f.value == "架空保険株式会社"));
        assert!(report.fields.iter().any(|f| f.value == "2026-10-01"));

        let md = to_markdown(xml).unwrap();
        assert!(md.contains("e-Tax"));
        assert!(md.contains("生命保険料控除証明書"));
        assert!(md.contains("電子署名 (XMLDSig)"));
    }

    #[test]
    fn parses_etax_data_envelope_with_it_labels_and_x509() {
        // Minimal synthetic DER snippet containing two CNs and two UTCTimes
        let der: Vec<u8> = vec![
            0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x07, b'T', b'e', b's', b't', b' ', b'C', b'A',
            0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x06, b'S', b'i', b'g', b'n', b'e', b'r',
            0x17, 0x0d, b'2', b'6', b'0', b'1', b'0', b'1', b'0', b'0', b'0', b'0', b'0', b'0', b'Z',
            0x17, 0x0d, b'2', b'9', b'1', b'2', b'3', b'1', b'2', b'3', b'5', b'9', b'5', b'9', b'Z',
        ];
        let b64 = crate::markdown::encode_base64(&der);
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<DATA xmlns="http://xml.e-tax.nta.go.jp/XSD/hojin" xmlns:gen="http://xml.e-tax.nta.go.jp/XSD/general">
  <IT>
    <NOZEISHA_NM>テスト株式会社</NOZEISHA_NM>
    <TEISYUTSU_DAY><gen:era>5</gen:era><gen:yy>08</gen:yy><gen:mm>05</gen:mm><gen:dd>31</gen:dd></TEISYUTSU_DAY>
  </IT>
  <HOZ600 VR="9.0"><HOJIN_ZEI>100000</HOJIN_ZEI></HOZ600>
  <Signature><KeyInfo><X509Data><X509Certificate>{b64}</X509Certificate></X509Data></KeyInfo></Signature>
</DATA>"#
        );
        assert!(is_etax(xml.as_bytes()));
        let md = to_markdown(xml.as_bytes()).unwrap();
        assert!(md.contains("納税者氏名・名称 (`IT/NOZEISHA_NM`)"));
        assert!(md.contains("提出年月日 (`IT/TEISYUTSU_DAY`)"));
        assert!(md.contains("法人税額 (`HOZ600/HOJIN_ZEI`)"));
        assert!(md.contains("令和08年05月31日"));
        assert!(md.contains("証明書 Subject (CN): Signer"));
        assert!(md.contains("証明書 Issuer (CN): Test CA"));
        assert!(md.contains("2026-01-01 〜 2029-12-31"));

        let svg = to_svg(xml.as_bytes()).unwrap();
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("テスト株式会社"));
        assert!(svg.contains("HOZ600"));
    }
}
