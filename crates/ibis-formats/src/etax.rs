//! 国税電子申告 (e-Tax `.xtx`/`.xml`)・地方税 (eLTAX) XML の判定と Markdown サマリ出力。

use roxmltree::{Document, Node};

use crate::Error;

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

fn decode_xml_bytes(data: &[u8]) -> String {
    let head_ascii: String = data
        .iter()
        .take(256)
        .map(|&b| if b.is_ascii() { b as char } else { ' ' })
        .collect();
    let lower = head_ascii.to_ascii_lowercase();
    if lower.contains("encoding=\"shift_jis\"")
        || lower.contains("encoding='shift_jis'")
        || lower.contains("encoding=\"windows-31j\"")
    {
        let (cow, _, _) = encoding_rs::SHIFT_JIS.decode(data);
        return cow.into_owned();
    }
    String::from_utf8_lossy(data)
        .trim_start_matches('\u{FEFF}')
        .to_string()
}

/// バイト列が e-Tax (`.xtx`/`.xml`) または eLTAX XML かどうかを判定する。
pub fn is_etax(data: &[u8]) -> bool {
    crate::format_util::matches_xml_root(data, |_, namespace| {
        [b"http://xml.e-tax.nta.go.jp/".as_slice(), b"http://www.eltax.jp/", b"http://eltax.jp/"]
            .iter().any(|base| {
                namespace.starts_with(base)
                    || namespace.strip_prefix(b"https://")
                        .is_some_and(|rest| rest.starts_with(&base[b"http://".len()..]))
            })
    })
}

fn format_date_node(node: Node<'_, '_>) -> Option<String> {
    let mut yyyy = None;
    let mut era = None;
    let mut yy = None;
    let mut mm = None;
    let mut dd = None;
    let mut other_child = false;

    for child in node.children().filter(|n| n.is_element()) {
        let name = child.tag_name().name();
        let val = child.text().map(str::trim).unwrap_or("");
        match name {
            "yyyy" => yyyy = Some(val.to_string()),
            "era" => era = Some(val.to_string()),
            "yy" => yy = Some(val.to_string()),
            "mm" => mm = Some(val.to_string()),
            "dd" => dd = Some(val.to_string()),
            _ => other_child = true,
        }
    }
    if other_child {
        return None;
    }
    if let Some(y) = yyyy {
        return match (mm, dd) {
            (Some(m), Some(d)) => Some(format!("{y}-{m:0>2}-{d:0>2}")),
            (Some(m), None) => Some(format!("{y}-{m:0>2}")),
            _ => Some(y),
        };
    }
    if let (Some(e), Some(y)) = (era, yy) {
        let era_label = match e.as_str() {
            "1" => "明治",
            "2" => "大正",
            "3" => "昭和",
            "4" => "平成",
            "5" => "令和",
            _ => "元号",
        };
        return match (mm, dd) {
            (Some(m), Some(d)) => Some(format!("{era_label}{y}年{m}月{d}日")),
            _ => Some(format!("{era_label}{y}年")),
        };
    }
    None
}

fn collect_fields(node: Node<'_, '_>, prefix: &str, out: &mut Vec<EtaxField>) {
    if out.len() >= 300 {
        return;
    }
    let name = node.tag_name().name();
    if name == "Signature" {
        return;
    }
    let path = if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}/{name}")
    };

    if let Some(date_str) = format_date_node(node) {
        out.push(EtaxField {
            path,
            value: date_str,
        });
        return;
    }

    let elem_children: Vec<Node<'_, '_>> = node.children().filter(|n| n.is_element()).collect();
    if elem_children.is_empty() {
        if let Some(txt) = node.text().map(str::trim).filter(|s| !s.is_empty()) {
            out.push(EtaxField {
                path,
                value: txt.to_string(),
            });
        }
        return;
    }

    for child in elem_children {
        collect_fields(child, &path, out);
    }
}

/// e-Tax / eLTAX XML を解析して構造化レポートを返す。
pub fn inspect_etax(data: &[u8]) -> Result<EtaxReport, Error> {
    let text = decode_xml_bytes(data);
    let doc = Document::parse(&text).map_err(|e| Error::xml("e-Tax XML", e))?;
    let root = doc.root_element();
    let namespace = root.default_namespace().unwrap_or("").to_string();
    let system_name = if namespace.contains("eltax.jp") {
        "eLTAX (地方税電子申告 XML)".to_string()
    } else {
        "e-Tax (国税電子申告・申請 XML)".to_string()
    };

    let version = root.attribute("VR").map(str::to_string);
    let software = root.attribute("softNM").map(str::to_string);
    let author = root.attribute("sakuseiNM").map(str::to_string);
    let created_day = root.attribute("sakuseiDay").map(str::to_string);

    let mut forms = Vec::new();
    for child in root.children().filter(|n| n.is_element()) {
        let tag = child.tag_name().name();
        if tag != "Signature" {
            if let Some(vr) = child.attribute("VR") {
                forms.push((tag.to_string(), Some(vr.to_string())));
            } else if tag == "IT" {
                forms.push(("IT (基本メタ情報)".to_string(), None));
            }
        }
    }

    let sig_node = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "Signature");
    let signature = sig_node.map(|sn| {
        let signature_method = sn
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "SignatureMethod")
            .and_then(|n| n.attribute("Algorithm"))
            .map(str::to_string);
        let digest_method = sn
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "DigestMethod")
            .and_then(|n| n.attribute("Algorithm"))
            .map(str::to_string);
        let reference_uri = sn
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "Reference")
            .and_then(|n| n.attribute("URI"))
            .map(str::to_string);
        let x509_node = sn
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "X509Certificate");
        let has_x509 = x509_node.is_some();
        let (cert_issuer, cert_subject, cert_validity) = x509_node
            .and_then(|n| n.text())
            .and_then(parse_x509_summary)
            .unwrap_or((None, None, None));
        EtaxSignatureInfo {
            signature_method,
            digest_method,
            reference_uri,
            has_x509,
            cert_issuer,
            cert_subject,
            cert_validity,
        }
    });

    let mut fields = Vec::new();
    for child in root.children().filter(|n| n.is_element()) {
        collect_fields(child, "", &mut fields);
    }

    Ok(EtaxReport {
        system_name,
        root_tag: root.tag_name().name().to_string(),
        namespace,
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

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\r' | b'\n' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
}

fn read_der_len(bytes: &[u8], pos: usize) -> Option<(usize, usize)> {
    let first = *bytes.get(pos)?;
    if first < 0x80 {
        Some((first as usize, pos + 1))
    } else {
        let num = (first & 0x7f) as usize;
        if num == 0 || num > 4 || pos + 1 + num > bytes.len() {
            return None;
        }
        let mut len = 0usize;
        for &b in &bytes[pos + 1..pos + 1 + num] {
            len = (len << 8) | (b as usize);
        }
        Some((len, pos + 1 + num))
    }
}

fn format_asn1_time(tag: u8, val: &str) -> Option<String> {
    if tag == 0x17 && val.len() >= 6 {
        let yy: u16 = val[0..2].parse().ok()?;
        let year = if yy >= 50 { 1900 + yy } else { 2000 + yy };
        return Some(format!("{year:04}-{}-{}", &val[2..4], &val[4..6]));
    }
    if tag == 0x18 && val.len() >= 8 {
        return Some(format!("{}-{}-{}", &val[0..4], &val[4..6], &val[6..8]));
    }
    None
}

fn parse_x509_summary(b64: &str) -> Option<(Option<String>, Option<String>, Option<String>)> {
    let der = decode_base64(b64)?;
    // Scan for OID 2.5.4.3 (CommonName: 06 03 55 04 03)
    let mut cns = Vec::new();
    let mut i = 0usize;
    while i + 7 < der.len() {
        if der[i..i + 5] == [0x06, 0x03, 0x55, 0x04, 0x03] {
            let tag = der[i + 5];
            if matches!(tag, 0x0c | 0x13 | 0x16 | 0x1e) {
                if let Some((len, start)) = read_der_len(&der, i + 6) {
                    if start + len <= der.len() {
                        if let Ok(s) = std::str::from_utf8(&der[start..start + len]) {
                            cns.push(s.to_string());
                        }
                        i = start + len;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }

    // Scan for UTCTime (0x17) / GeneralizedTime (0x18) pairs
    let mut times = Vec::new();
    let mut j = 0usize;
    while j + 2 < der.len() && times.len() < 2 {
        let tag = der[j];
        if tag == 0x17 || tag == 0x18 {
            if let Some((len, start)) = read_der_len(&der, j + 1) {
                if (10..=20).contains(&len) && start + len <= der.len() {
                    if let Ok(s) = std::str::from_utf8(&der[start..start + len]) {
                        if s.ends_with('Z') {
                            if let Some(fmt) = format_asn1_time(tag, s) {
                                times.push(fmt);
                                j = start + len;
                                continue;
                            }
                        }
                    }
                }
            }
        }
        j += 1;
    }

    let issuer = cns.first().cloned();
    let subject = cns.get(1).cloned().or_else(|| issuer.clone());
    let validity = if times.len() >= 2 {
        Some(format!("{} 〜 {}", times[0], times[1]))
    } else {
        None
    };
    Some((issuer, subject, validity))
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
    }
}
