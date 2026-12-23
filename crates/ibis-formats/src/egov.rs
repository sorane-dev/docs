// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for Japanese e-Gov electronic filing application XMLs,
//! official document ZIPs (`XML + XSL + XMLDSig`), and Japan Pension Service
//! XML notification packages.

use std::collections::BTreeMap;
use std::fmt::Write;

use roxmltree::Node;

use crate::format_util::{
    DEFAULT_MAX_XML_BYTES, DEFAULT_MAX_XML_NODES, SvgCanvas, decode_xml_bytes, escape_md_cell,
    escape_xml, looks_like_xml, parse_xml_bounded, xml_sniff_head,
};
use crate::xmldsig::{
    StandaloneXmlSigCheck, XmlSigCheck, XmlSignatureInfo, inspect_signatures, verify_xml_signatures,
};
use crate::zip::Archive;
use crate::{Error, Opened};

const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;
const MAX_XML_BYTES: usize = 16 * 1024 * 1024;
const MAX_FIELDS: usize = 300;

fn has_egov_markers(head: &str) -> bool {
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
    let head = xml_sniff_head(data, 4096);
    has_egov_markers(&head)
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

struct EgovXmlPreview {
    root_name: String,
    namespace: Option<String>,
    stylesheet_href: Option<String>,
    fields: Vec<(String, String)>,
    signatures: Vec<XmlSignatureInfo>,
    signature_checks: Vec<StandaloneXmlSigCheck>,
}

fn inspect_xml_preview(data: &[u8]) -> Result<EgovXmlPreview, Error> {
    let text = decode_xml_bytes(data);
    let doc = parse_xml_bounded(
        &text,
        "e-Gov XML",
        DEFAULT_MAX_XML_BYTES,
        DEFAULT_MAX_XML_NODES,
    )?;
    let root = doc.root_element();
    let mut fields = Vec::new();
    for child in root.children().filter(Node::is_element) {
        collect_fields(child, "", &mut fields);
    }
    Ok(EgovXmlPreview {
        root_name: root.tag_name().name().to_owned(),
        namespace: root.default_namespace().map(str::to_owned),
        stylesheet_href: extract_stylesheet_href(&text),
        fields,
        signatures: inspect_signatures(&doc),
        signature_checks: verify_xml_signatures(text.as_bytes()),
    })
}

fn format_xml_report(name: Option<&str>, data: &[u8]) -> Result<String, Error> {
    let EgovXmlPreview {
        root_name,
        namespace,
        stylesheet_href,
        fields,
        signatures,
        signature_checks,
    } = inspect_xml_preview(data)?;

    let mut md = String::new();
    let title = name.unwrap_or("e-Gov 電子申請・公文書 XML");
    let _ = writeln!(md, "# {title}\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| ルート要素 | `{root_name}` |");
    if let Some(ns) = namespace {
        let _ = writeln!(md, "| 名前空間 | `{}` |", escape_md_cell(&ns));
    }
    if let Some(href) = stylesheet_href {
        let _ = writeln!(md, "| 参照スタイルシート (XSL) | `{}` |", escape_md_cell(&href));
    }
    let _ = writeln!(md, "| 抽出フィールド数 | {} |", fields.len());
    let _ = writeln!(md, "| 電子署名 (XMLDSig) | {} 件 |", signatures.len());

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

    crate::xmldsig::append_signature_markdown_with_checks(&mut md, &signatures, &signature_checks);
    if !signatures.is_empty()
        && let Ok(official) = crate::xml_signature::verify_official_document_signatures(
            data,
            &crate::xml_signature::OfflineTrustPolicy::default(),
            1,
        )
    {
        crate::xml_signature::append_official_signature_markdown(&mut md, &official);
    }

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
    let doc = parse_xml_bounded(
        &text,
        "e-Gov XSL",
        DEFAULT_MAX_XML_BYTES,
        DEFAULT_MAX_XML_NODES,
    )
    .ok()?;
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
            let size = archive.size_of(&name).and_then(|s| usize::try_from(s).ok()).unwrap_or(0);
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
        if let Ok(official_zip) = crate::xml_signature::verify_official_document_signatures(
            data,
            &crate::xml_signature::OfflineTrustPolicy::default(),
            1,
        ) {
            crate::xml_signature::append_official_signature_markdown(&mut md, &official_zip);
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

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn render_xml_form_svg(
    source_name: Option<&str>,
    data: &[u8],
    zip_stats: Option<(usize, usize)>,
) -> Result<String, Error> {
    let EgovXmlPreview {
        root_name,
        stylesheet_href,
        fields,
        signatures: sigs,
        signature_checks: sig_checks,
        ..
    } = inspect_xml_preview(data)?;

    let find_meta = |names: &[&str]| -> Option<String> {
        for wanted in names {
            for (path, val) in &fields {
                let leaf = path.rsplit('/').next().unwrap_or(path);
                if leaf == *wanted {
                    return Some(val.clone());
                }
            }
        }
        None
    };

    let form_title = find_meta(&["通知書名称", "手続名称", "申請書様式名称", "件名"])
        .unwrap_or_else(|| root_name.clone());
    let agency = find_meta(&["発行機関", "提出先行政機関"]);
    let arrival_no = find_meta(&["到達番号", "受付番号"]);
    let arrival_dt = find_meta(&["到達日時", "作成日"]);
    let recipient = find_meta(&["宛名", "事業所名称"]);

    let (badge_bg, badge_fg, badge_text) = if sigs.is_empty() {
        ("#475569", "#f8fafc", "XML署名なし".to_string())
    } else if sig_checks
        .iter()
        .any(|c| matches!(c.signature_check, XmlSigCheck::Mismatch))
    {
        ("#dc2626", "#ffffff", "XML署名: 不一致".to_string())
    } else if sig_checks
        .iter()
        .any(|c| matches!(c.signature_check, XmlSigCheck::Match))
    {
        let ca_hint = sigs
            .iter()
            .find_map(|s| s.cert_ca_classification.as_deref())
            .map(|ca| {
                if ca.starts_with("GPKI") {
                    "GPKI"
                } else if ca.starts_with("JPKI") {
                    "JPKI"
                } else if ca.starts_with("LGPKI") {
                    "LGPKI"
                } else {
                    "PKI"
                }
            });
        let label = match ca_hint {
            Some(ca) => format!("XML署名: 一致 ({ca})"),
            None => format!("XML署名: 一致 ({}件)", sigs.len()),
        };
        ("#15803d", "#ffffff", label)
    } else {
        (
            "#b45309",
            "#ffffff",
            format!("XML署名あり ({}件・要確認)", sigs.len()),
        )
    };

    let visible_fields: Vec<&(String, String)> = fields.iter().take(16).collect();
    let rows = visible_fields.len().max(1);
    let width = 800.0;
    let table_top = 188.0;
    let row_h = 28.0;
    let footer_h = 44.0;
    let height = (table_top + rows as f64 * row_h + footer_h).max(320.0);

    let header_title = source_name
        .map(|n| format!("e-Gov 電子公文書 / 申請書 ({n})"))
        .unwrap_or_else(|| "e-Gov 電子公文書 / 申請書".to_string());
    let mut canvas = SvgCanvas::new(width, height, "#f8fafc")
        .with_header(&truncate_chars(&header_title, 56), 40.0, "#0f172a");

    let body = canvas.body_mut();
    // Signature status badge in header
    let _ = writeln!(
        body,
        "<rect x=\"596\" y=\"8\" width=\"188\" height=\"24\" rx=\"12\" fill=\"{badge_bg}\"/>\n\
         <text x=\"690\" y=\"24\" text-anchor=\"middle\" fill=\"{badge_fg}\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">{}</text>",
        escape_xml(&badge_text)
    );

    // Form summary card
    let _ = writeln!(
        body,
        "<rect x=\"20\" y=\"54\" width=\"760\" height=\"116\" rx=\"6\" fill=\"#ffffff\" stroke=\"#cbd5e1\" stroke-width=\"1\"/>"
    );
    let _ = writeln!(
        body,
        "<text x=\"36\" y=\"80\" fill=\"#0f172a\" font-family=\"sans-serif\" font-size=\"16\" font-weight=\"bold\">{}</text>",
        escape_xml(&truncate_chars(&form_title, 44))
    );

    let meta_left_1 = format!(
        "機関: {}",
        agency.as_deref().unwrap_or("-")
    );
    let meta_left_2 = format!(
        "宛名・事業所: {}",
        recipient.as_deref().unwrap_or("-")
    );
    let meta_right_1 = format!(
        "到達/受付番号: {}",
        arrival_no.as_deref().unwrap_or("-")
    );
    let meta_right_2 = format!(
        "日時/作成日: {}",
        arrival_dt.as_deref().unwrap_or("-")
    );
    let _ = writeln!(
        body,
        "<text x=\"36\" y=\"106\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>",
        escape_xml(&truncate_chars(&meta_left_1, 34))
    );
    let _ = writeln!(
        body,
        "<text x=\"36\" y=\"128\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>",
        escape_xml(&truncate_chars(&meta_left_2, 34))
    );
    let _ = writeln!(
        body,
        "<text x=\"420\" y=\"106\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>",
        escape_xml(&truncate_chars(&meta_right_1, 32))
    );
    let _ = writeln!(
        body,
        "<text x=\"420\" y=\"128\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>",
        escape_xml(&truncate_chars(&meta_right_2, 32))
    );

    let sub_info = match (zip_stats, stylesheet_href.as_deref()) {
        (Some((files, xsls)), Some(xsl)) => {
            format!("ZIP同梱: {files}件 (XSL {xsls}件) / 参照XSL: {xsl}")
        }
        (Some((files, xsls)), None) => format!("ZIP同梱: {files}件 (XSL {xsls}件)"),
        (None, Some(xsl)) => format!("参照XSL: {xsl} / 抽出項目: {}件", fields.len()),
        (None, None) => format!("ルート: <{root_name}> / 抽出項目: {}件", fields.len()),
    };
    let _ = writeln!(
        body,
        "<text x=\"36\" y=\"154\" fill=\"#64748b\" font-family=\"sans-serif\" font-size=\"11\">{}</text>",
        escape_xml(&truncate_chars(&sub_info, 72))
    );

    // Table header
    let _ = writeln!(
        body,
        "<rect x=\"20\" y=\"{table_top:.0}\" width=\"760\" height=\"26\" fill=\"#e2e8f0\"/>\n\
         <text x=\"32\" y=\"{:.0}\" fill=\"#1e293b\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">項目パス</text>\n\
         <text x=\"320\" y=\"{:.0}\" fill=\"#1e293b\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">記載値</text>",
        table_top + 17.0,
        table_top + 17.0
    );

    if visible_fields.is_empty() {
        let y = table_top + 26.0;
        let _ = writeln!(
            body,
            "<rect x=\"20\" y=\"{y:.0}\" width=\"760\" height=\"{row_h:.0}\" fill=\"#ffffff\" stroke=\"#e2e8f0\" stroke-width=\"1\"/>\n\
             <text x=\"32\" y=\"{:.0}\" fill=\"#64748b\" font-family=\"sans-serif\" font-size=\"11\">(表示可能な記載項目がありません)</text>",
            y + 18.0
        );
    } else {
        for (idx, (path, val)) in visible_fields.iter().enumerate() {
            let y = table_top + 26.0 + idx as f64 * row_h;
            let fill = if idx % 2 == 0 { "#ffffff" } else { "#f8fafc" };
            let _ = writeln!(
                body,
                "<rect x=\"20\" y=\"{y:.0}\" width=\"760\" height=\"{row_h:.0}\" fill=\"{fill}\" stroke=\"#e2e8f0\" stroke-width=\"1\"/>\n\
                 <text x=\"32\" y=\"{:.0}\" fill=\"#475569\" font-family=\"monospace\" font-size=\"11\">{}</text>\n\
                 <text x=\"320\" y=\"{:.0}\" fill=\"#0f172a\" font-family=\"sans-serif\" font-size=\"11\">{}</text>",
                y + 18.0,
                escape_xml(&truncate_chars(path, 34)),
                y + 18.0,
                escape_xml(&truncate_chars(val, 42))
            );
        }
    }

    Ok(canvas.finish())
}

/// Render an e-Gov XML or official document ZIP (`XML + XSL`) as a form-layout SVG preview.
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    if data.starts_with(b"PK\x03\x04") {
        let archive = Archive::new(data)?;
        let mut names = archive.names();
        names.sort();
        let total_files = names.len();
        let xsl_count = names
            .iter()
            .filter(|n| {
                let lower = n.to_ascii_lowercase();
                lower.ends_with(".xsl") || lower.ends_with(".xslt")
            })
            .count();
        for name in names.into_iter().take(256) {
            if name.to_ascii_lowercase().ends_with(".xml")
                && let Ok(Some(bytes)) = archive.read(&name)
                && bytes.len() <= MAX_XML_BYTES
                && let Ok(svg) = render_xml_form_svg(Some(&name), &bytes, Some((total_files, xsl_count)))
            {
                return Ok(svg);
            }
        }
        Err(Error::new("e-Gov ZIP archive contains no readable XML documents"))
    } else {
        render_xml_form_svg(None, data, None)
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

        let svg = to_svg(&zip).unwrap();
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("雇用保険被保険者資格取得届"));
        assert!(svg.contains("XML署名なし"));
        assert!(svg.contains("ZIP同梱: 2件 (XSL 1件)"));
    }

    #[test]
    fn renders_egov_xml_svg_with_agency_and_fields() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<公文書>
  <通知書名称>決定通知書</通知書名称>
  <発行機関>日本年金機構</発行機関>
  <到達番号>2026120100009999</到達番号>
  <事業所名称>そらね株式会社</事業所名称>
</公文書>"#
            .as_bytes();
        let svg = to_svg(xml).unwrap();
        assert!(svg.contains("決定通知書"));
        assert!(svg.contains("日本年金機構"));
        assert!(svg.contains("2026120100009999"));
        assert!(svg.contains("そらね株式会社"));
    }
}
