// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for Japanese e-Gov electronic filing application XMLs,
//! official document ZIPs (`XML + XSL + XMLDSig`), and Japan Pension Service
//! XML notification packages.

use std::collections::BTreeMap;
use std::fmt::Write;

use roxmltree::{Document, Node};

use crate::format_util::{decode_text_auto, escape_md_cell};
use crate::xmldsig::inspect_signatures;
use crate::zip::Archive;
use crate::{Error, Opened};

const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;
const MAX_XML_BYTES: usize = 16 * 1024 * 1024;
const MAX_FIELDS: usize = 300;

fn decode_xml_bytes(data: &[u8]) -> String {
    let head: String = data
        .iter()
        .take(512)
        .map(|&b| if b.is_ascii() { b as char } else { ' ' })
        .collect();
    let lower = head.to_ascii_lowercase();
    if lower.contains("encoding=\"shift_jis\"")
        || lower.contains("encoding='shift_jis'")
        || lower.contains("encoding=\"windows-31j\"")
        || lower.contains("encoding=\"ms932\"")
    {
        let (cow, _, _) = encoding_rs::SHIFT_JIS.decode(data);
        return cow.into_owned();
    }
    if lower.contains("encoding=\"euc-jp\"") || lower.contains("encoding='euc-jp'") {
        let (cow, _, _) = encoding_rs::EUC_JP.decode(data);
        return cow.into_owned();
    }
    decode_text_auto(data)
        .trim_start_matches('\u{FEFF}')
        .to_string()
}

fn looks_like_xml(data: &[u8]) -> bool {
    let head = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    head.iter()
        .copied()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| b == b'<')
}

fn has_egov_markers(text: &str) -> bool {
    let head: String = text.chars().take(4096).collect();
    const MARKERS: [&str; 14] = [
        "e-gov.go.jp",
        "nenkin.go.jp",
        "<申請書様式名称",
        "<申請データ",
        "<様式情報",
        "<到達番号",
        "<受付番号",
        "<公文書",
        "<通知書",
        "<事業所整理記号",
        "<被保険者整理番号",
        "<手続名称",
        "<提出先行政機関",
        "<電子公文書",
    ];
    if MARKERS.iter().any(|m| head.contains(m)) {
        return true;
    }
    // `<?xml-stylesheet ... .xsl` combined with Japanese official tags
    head.contains("xml-stylesheet")
        && (head.contains(".xsl") || head.contains("text/xsl"))
        && (head.contains("様式")
            || head.contains("申請")
            || head.contains("通知")
            || head.contains("届出")
            || head.contains("機構"))
}

/// Returns `true` if `data` is an e-Gov / Japan Pension Service XML document.
pub fn is_egov_xml(data: &[u8]) -> bool {
    if data.is_empty() || data.len() > MAX_XML_BYTES || !looks_like_xml(data) {
        return false;
    }
    let text = decode_xml_bytes(data);
    has_egov_markers(&text)
}

/// Returns `true` if `data` is an e-Gov official document ZIP (`XML + XSL` or e-Gov XML package).
pub fn is_egov_zip(data: &[u8]) -> bool {
    if !data.starts_with(b"PK\x03\x04") || data.len() > MAX_ARCHIVE_BYTES {
        return false;
    }
    let Ok(archive) = Archive::new(data) else {
        return false;
    };
    let mut has_xml = false;
    let mut has_xsl = false;
    let mut xml_matches_egov = false;
    for name in archive.names().into_iter().take(256) {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".xml") {
            has_xml = true;
            if let Ok(Some(bytes)) = archive.read(&name)
                && is_egov_xml(&bytes)
            {
                xml_matches_egov = true;
            }
        } else if lower.ends_with(".xsl") || lower.ends_with(".xslt") {
            has_xsl = true;
        }
    }
    xml_matches_egov || (has_xml && has_xsl)
}

fn extract_stylesheet_href(text: &str) -> Option<String> {
    let pi_start = text.find("<?xml-stylesheet")?;
    let pi_end = text[pi_start..].find("?>")?;
    let pi = &text[pi_start..pi_start + pi_end];
    for quote in ['"', '\''] {
        let key = format!("href={quote}");
        if let Some(pos) = pi.find(&key) {
            let rest = &pi[pos + key.len()..];
            if let Some(end) = rest.find(quote) {
                return Some(rest[..end].to_string());
            }
        }
    }
    None
}

fn collect_fields(node: Node<'_, '_>, prefix: &str, out: &mut Vec<(String, String)>) {
    if out.len() >= MAX_FIELDS {
        return;
    }
    let name = node.tag_name().name();
    if matches!(name, "Signature" | "QualifyingProperties") {
        return;
    }
    let path = if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}/{name}")
    };
    let children: Vec<_> = node.children().filter(|n| n.is_element()).collect();
    if children.is_empty() {
        let val = node.text().map(str::trim).unwrap_or("");
        if !val.is_empty() {
            out.push((path, val.to_string()));
        }
        return;
    }
    for child in children {
        collect_fields(child, &path, out);
    }
}

fn format_xml_report(name: Option<&str>, data: &[u8]) -> Result<String, Error> {
    let text = decode_xml_bytes(data);
    let stylesheet_href = extract_stylesheet_href(&text);
    let doc = Document::parse(&text).map_err(|e| Error::new(format!("Invalid e-Gov XML: {e}")))?;
    let root = doc.root_element();
    let mut fields = Vec::new();
    for child in root.children().filter(|n| n.is_element()) {
        collect_fields(child, "", &mut fields);
    }
    let sigs = inspect_signatures(&doc);

    let mut md = String::new();
    let title = name.unwrap_or("e-Gov 電子申請・公文書 XML");
    let _ = writeln!(md, "# {title}\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| ルート要素 | `{}` |", root.tag_name().name());
    if let Some(ns) = root.default_namespace() {
        let _ = writeln!(md, "| 名前空間 | `{}` |", escape_md_cell(ns));
    }
    if let Some(href) = stylesheet_href {
        let _ = writeln!(md, "| 参照スタイルシート (XSL) | `{}` |", escape_md_cell(&href));
    }
    let _ = writeln!(md, "| 抽出フィールド数 | {} |", fields.len());
    let _ = writeln!(md, "| 電子署名 (XMLDSig) | {} 件 |", sigs.len());

    // Highlight key administrative metadata if present
    let key_names = [
        "申請書様式名称",
        "手続名称",
        "到達番号",
        "受付番号",
        "到達日時",
        "提出先行政機関",
        "発行機関",
        "作成日",
        "通知書名称",
        "件名",
        "宛名",
        "事業所名称",
        "事業所整理記号",
    ];
    let mut highlights: BTreeMap<&str, String> = BTreeMap::new();
    for (path, val) in &fields {
        let leaf = path.rsplit('/').next().unwrap_or(path);
        if key_names.contains(&leaf) && !highlights.contains_key(leaf) {
            highlights.insert(leaf, val.clone());
        }
    }
    if !highlights.is_empty() {
        md.push_str("\n## 主要メタデータ\n\n| 項目 | 値 |\n| --- | --- |\n");
        for (k, v) in highlights {
            let _ = writeln!(md, "| {} | {} |", escape_md_cell(k), escape_md_cell(&v));
        }
    }

    let sig_checks = crate::xmldsig::verify_xml_signatures(text.as_bytes());
    crate::xmldsig::append_signature_markdown_with_checks(&mut md, &sigs, &sig_checks);

    if !fields.is_empty() {
        md.push_str("\n## 記載項目一覧\n\n| パス | 値 |\n| --- | --- |\n");
        for (path, val) in fields.iter().take(MAX_FIELDS) {
            let _ = writeln!(
                md,
                "| `{}` | {} |",
                escape_md_cell(path),
                escape_md_cell(val)
            );
        }
    }
    Ok(md)
}

fn inspect_xsl_summary(bytes: &[u8]) -> Option<(Option<String>, usize)> {
    let text = decode_xml_bytes(bytes);
    let doc = Document::parse(&text).ok()?;
    let root = doc.root_element();
    let version = root.attribute("version").map(str::to_string);
    let templates = doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "template")
        .count();
    Some((version, templates))
}

/// Convert an e-Gov XML or official document ZIP (`XML + XSL`) into Markdown.
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    if data.starts_with(b"PK\x03\x04") {
        let archive = Archive::new(data)?;
        let mut entries = Vec::new();
        let mut xml_reports = Vec::new();
        let mut xsl_summaries = Vec::new();

        let mut names = archive.names();
        names.sort();
        for name in names.into_iter().take(256) {
            let size = archive.declared_size(&name).unwrap_or(0);
            entries.push((name.clone(), size));
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".xml") {
                if let Ok(Some(bytes)) = archive.read(&name)
                    && bytes.len() <= MAX_XML_BYTES
                {
                    if let Ok(report) = format_xml_report(Some(&name), &bytes) {
                        xml_reports.push(report);
                    }
                }
            } else if (lower.ends_with(".xsl") || lower.ends_with(".xslt"))
                && let Ok(Some(bytes)) = archive.read(&name)
                && let Some((ver, tpl_count)) = inspect_xsl_summary(&bytes)
            {
                xsl_summaries.push((name, ver, tpl_count));
            }
        }

        if xml_reports.is_empty() {
            return Err(Error::new("e-Gov ZIP archive contains no readable XML documents"));
        }

        let mut md = String::from("# e-Gov 電子公文書・申請パッケージ (ZIP)\n\n");
        md.push_str("> スタイルシート (XSL) はスクリプトを実行せず安全にメタデータのみ検査しています。\n\n");
        md.push_str("## 同梱ファイル一覧\n\n| ファイル名 | サイズ (bytes) |\n| --- | ---: |\n");
        for (name, size) in &entries {
            let _ = writeln!(md, "| `{}` | {} |", escape_md_cell(name), size);
        }
        if !xsl_summaries.is_empty() {
            md.push_str("\n## 同梱スタイルシート (XSL)\n\n| ファイル | XSLT 版 | テンプレート数 |\n| --- | --- | ---: |\n");
            for (name, ver, cnt) in xsl_summaries {
                let _ = writeln!(
                    md,
                    "| `{}` | {} | {} |",
                    escape_md_cell(&name),
                    ver.as_deref().unwrap_or("-"),
                    cnt
                );
            }
        }
        for report in xml_reports {
            md.push_str("\n---\n\n");
            md.push_str(&report);
        }
        Ok(md)
    } else {
        format_xml_report(None, data)
    }
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_extracts_egov_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<?xml-stylesheet type="text/xsl" href="notice.xsl"?>
<公文書>
  <到達番号>2026120100001234</到達番号>
  <手続名称>算定基礎届</手続名称>
  <発行機関>日本年金機構</発行機関>
  <事業所名称>テスト株式会社</事業所名称>
</公文書>"#
        .as_bytes();
        assert!(is_egov_xml(xml));
        let md = to_markdown(xml).unwrap();
        assert!(md.contains("2026120100001234"));
        assert!(md.contains("算定基礎届"));
        assert!(md.contains("notice.xsl"));
    }

    #[test]
    fn detects_and_extracts_egov_official_zip() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<申請データ>
  <申請書様式名称>雇用保険被保険者資格取得届</申請書様式名称>
  <受付番号>9876543210</受付番号>
</申請データ>"#
        .as_bytes();
        let xsl = br#"<?xml version="1.0" encoding="UTF-8"?>
<xsl:stylesheet version="1.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:template match="/"><html><body/></html></xsl:template>
</xsl:stylesheet>"#;
        let mut writer = ibis_ooxml::zip::Writer::new();
        writer
            .add("koubunsho.xml", ibis_ooxml::zip::EntryMeta::new(), xml)
            .unwrap();
        writer
            .add("koubunsho.xsl", ibis_ooxml::zip::EntryMeta::new(), xsl)
            .unwrap();
        let zip = writer.finish().unwrap();

        assert!(is_egov_zip(&zip));
        let md = to_markdown(&zip).unwrap();
        assert!(md.contains("koubunsho.xml"));
        assert!(md.contains("koubunsho.xsl"));
        assert!(md.contains("雇用保険被保険者資格取得届"));
        assert!(md.contains("テンプレート数"));
    }
}
