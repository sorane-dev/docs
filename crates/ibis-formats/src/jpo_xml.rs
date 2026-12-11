// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for Japan Patent Office (JPO) electronic filing and
//! official gazette XML documents (WIPO ST.96 and ST.36).

use std::fmt::Write;

use roxmltree::Node;

use crate::format_util::{
    DEFAULT_MAX_XML_BYTES, DEFAULT_MAX_XML_NODES, collect_xml_text as collect_text,
    decode_xml_bytes, escape_md_cell, looks_like_xml, parse_xml_bounded, strip_external_doctype,
    xml_sniff_head,
};
use crate::{Error, Opened};

/// Detect JPO / WIPO ST.96 or ST.36 patent/utility/design XML.
pub fn is_jpo_xml(data: &[u8]) -> bool {
    if data.is_empty() || data.len() > DEFAULT_MAX_XML_BYTES || !looks_like_xml(data) {
        return false;
    }
    let head = xml_sniff_head(data, 4096);
    head.contains("www.wipo.int/standards/XMLSchema/ST96")
        || head.contains("www.jpo.go.jp/standards/XMLSchema/ST96")
        || head.contains("<jp-official-gazette")
        || head.contains("RegisteredPatentPublication")
        || head.contains("UnexaminedPatentPublication")
        || (head.contains("<invention-title") && head.contains("<claims"))
}

fn first_desc_text(node: Node<'_, '_>, names: &[&str]) -> Option<String> {
    node.descendants()
        .find(|n| n.is_element() && names.contains(&n.tag_name().name()))
        .map(crate::format_util::collect_xml_text)
        .filter(|s| !s.is_empty())
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let text = decode_xml_bytes(data);
    let clean = strip_external_doctype(&text);
    let doc = parse_xml_bounded(
        &clean,
        "JPO / WIPO XML",
        DEFAULT_MAX_XML_BYTES,
        DEFAULT_MAX_XML_NODES,
    )?;
    let root = doc.root_element();
    let root_name = root.tag_name().name();
    let is_st96 = root
        .namespaces()
        .any(|ns| ns.uri().contains("ST96"));

    let title = first_desc_text(root, &["InventionTitle", "invention-title"])
        .unwrap_or_else(|| "特許・実用新案 XML 文書".to_string());
    let doc_number = first_desc_text(root, &["DocumentNumber", "doc-number", "PublicationNumber"]);
    let app_number = first_desc_text(root, &["ApplicationNumberText", "ApplicationNumber"]);
    let filing_date = first_desc_text(root, &["FilingDate", "date"]);
    let pub_date = first_desc_text(root, &["PublicationDate", "date-publ"]);

    let mut applicants = Vec::new();
    for app in root.descendants().filter(|n| {
        n.is_element() && matches!(n.tag_name().name(), "Applicant" | "applicant")
    }) {
        let name = first_desc_text(app, &["OrganizationStandardName", "PersonFullName", "name", "last-name"])
            .unwrap_or_else(|| collect_text(app));
        if !name.is_empty() && !applicants.contains(&name) {
            applicants.push(name);
        }
        if applicants.len() >= 10 {
            break;
        }
    }

    let mut inventors = Vec::new();
    for inv in root.descendants().filter(|n| {
        n.is_element() && matches!(n.tag_name().name(), "Inventor" | "inventor")
    }) {
        let name = first_desc_text(inv, &["PersonFullName", "name", "last-name"])
            .unwrap_or_else(|| collect_text(inv));
        if !name.is_empty() && !inventors.contains(&name) {
            inventors.push(name);
        }
        if inventors.len() >= 10 {
            break;
        }
    }

    let mut ipc_codes = Vec::new();
    for ipc in root.descendants().filter(|n| {
        n.is_element() && matches!(n.tag_name().name(), "MainClassification" | "classification-ipc" | "PatentClassificationText")
    }) {
        let code = collect_text(ipc);
        if !code.is_empty() && !ipc_codes.contains(&code) {
            ipc_codes.push(code);
        }
        if ipc_codes.len() >= 12 {
            break;
        }
    }

    let abstract_text = first_desc_text(root, &["Abstract", "abstract"]);

    let mut claims = Vec::new();
    for claim in root.descendants().filter(|n| {
        n.is_element() && matches!(n.tag_name().name(), "Claim" | "claim")
    }) {
        let num = claim
            .attribute("num")
            .map(str::to_string)
            .or_else(|| first_desc_text(claim, &["ClaimNumber"]))
            .unwrap_or_else(|| (claims.len() + 1).to_string());
        let body = first_desc_text(claim, &["ClaimText", "claim-text"])
            .unwrap_or_else(|| collect_text(claim));
        if !body.is_empty() {
            claims.push((num, body));
        }
        if claims.len() >= 50 {
            break;
        }
    }

    let mut md = String::new();
    let _ = writeln!(md, "# {title}\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(
        md,
        "| 規格 / ルート要素 | {} (`{root_name}`) |",
        if is_st96 { "WIPO ST.96" } else { "WIPO ST.36" }
    );
    if let Some(dn) = doc_number {
        let _ = writeln!(md, "| 公報・文書番号 | `{}` |", escape_md_cell(&dn));
    }
    if let Some(an) = app_number {
        let _ = writeln!(md, "| 出願番号 | `{}` |", escape_md_cell(&an));
    }
    if let Some(fd) = filing_date {
        let _ = writeln!(md, "| 出願日 | `{}` |", escape_md_cell(&fd));
    }
    if let Some(pd) = pub_date {
        let _ = writeln!(md, "| 公開・発行日 | `{}` |", escape_md_cell(&pd));
    }
    if !applicants.is_empty() {
        let _ = writeln!(md, "| 出願人 | {} |", escape_md_cell(&applicants.join(", ")));
    }
    if !inventors.is_empty() {
        let _ = writeln!(md, "| 発明者 | {} |", escape_md_cell(&inventors.join(", ")));
    }
    if !ipc_codes.is_empty() {
        let _ = writeln!(md, "| 分類 (IPC/FI) | `{}` |", escape_md_cell(&ipc_codes.join(", ")));
    }
    let _ = writeln!(md, "| 請求項数 | {} |", claims.len());

    if let Some(abs) = abstract_text {
        md.push_str("\n## 要約\n\n");
        md.push_str(&abs);
        md.push('\n');
    }

    if !claims.is_empty() {
        md.push_str("\n## 特許請求の範囲\n\n");
        for (num, body) in claims {
            let _ = writeln!(md, "### 請求項 {num}\n\n{body}\n");
        }
    }

    Ok(md)
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

fn jpo_truncate(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

/// Render a JPO / WIPO ST.96 or ST.36 patent XML document as a gazette-style SVG preview.
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let text = decode_xml_bytes(data);
    let clean = strip_external_doctype(&text);
    let doc = parse_xml_bounded(
        &clean,
        "JPO / WIPO XML",
        DEFAULT_MAX_XML_BYTES,
        DEFAULT_MAX_XML_NODES,
    )?;
    let root = doc.root_element();
    let is_st96 = root.namespaces().any(|ns| ns.uri().contains("ST96"));
    let std_label = if is_st96 { "WIPO ST.96" } else { "WIPO ST.36" };

    let title = first_desc_text(root, &["InventionTitle", "invention-title"])
        .unwrap_or_else(|| "特許・実用新案 XML 文書".to_string());
    let doc_number = first_desc_text(root, &["DocumentNumber", "doc-number", "PublicationNumber"])
        .unwrap_or_else(|| "-".to_string());
    let app_number = first_desc_text(root, &["ApplicationNumberText", "ApplicationNumber"])
        .unwrap_or_else(|| "-".to_string());
    let filing_date = first_desc_text(root, &["FilingDate", "date"]).unwrap_or_else(|| "-".to_string());
    let applicant = first_desc_text(
        root,
        &["OrganizationStandardName", "PersonFullName", "name", "last-name"],
    )
    .unwrap_or_else(|| "-".to_string());

    let mut claims = Vec::new();
    for claim in root.descendants().filter(|n| {
        n.is_element() && matches!(n.tag_name().name(), "Claim" | "claim")
    }) {
        let num = claim
            .attribute("num")
            .map(str::to_string)
            .or_else(|| first_desc_text(claim, &["ClaimNumber"]))
            .unwrap_or_else(|| (claims.len() + 1).to_string());
        let body = first_desc_text(claim, &["ClaimText", "claim-text"])
            .unwrap_or_else(|| collect_text(claim));
        if !body.is_empty() {
            claims.push((num, body));
        }
        if claims.len() >= 12 {
            break;
        }
    }

    let rows = claims.len().max(1);
    let width = 800.0;
    let table_top = 188.0;
    let row_h = 30.0;
    let height = (table_top + rows as f64 * row_h + 44.0).max(320.0);

    let mut canvas = crate::format_util::SvgCanvas::new(width, height, "#f8fafc")
        .with_header(&format!("特許庁公報・出願 XML ({std_label})"), 40.0, "#0f172a");
    let body = canvas.body_mut();

    let _ = writeln!(
        body,
        "<rect x=\"604\" y=\"8\" width=\"180\" height=\"24\" rx=\"12\" fill=\"#1d4ed8\"/>\n\
         <text x=\"694\" y=\"24\" text-anchor=\"middle\" fill=\"#ffffff\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">{}</text>",
        crate::format_util::escape_xml(&jpo_truncate(&doc_number, 22))
    );
    let _ = writeln!(
        body,
        "<rect x=\"20\" y=\"54\" width=\"760\" height=\"116\" rx=\"6\" fill=\"#ffffff\" stroke=\"#cbd5e1\" stroke-width=\"1\"/>\n\
         <text x=\"36\" y=\"80\" fill=\"#0f172a\" font-family=\"sans-serif\" font-size=\"16\" font-weight=\"bold\">{}</text>\n\
         <text x=\"36\" y=\"106\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>\n\
         <text x=\"36\" y=\"128\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>\n\
         <text x=\"420\" y=\"106\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>\n\
         <text x=\"420\" y=\"128\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>\n\
         <text x=\"36\" y=\"154\" fill=\"#64748b\" font-family=\"sans-serif\" font-size=\"11\">{}</text>",
        crate::format_util::escape_xml(&jpo_truncate(&title, 44)),
        crate::format_util::escape_xml(&jpo_truncate(&format!("出願人: {applicant}"), 34)),
        crate::format_util::escape_xml(&jpo_truncate(&format!("出願番号: {app_number}"), 34)),
        crate::format_util::escape_xml(&jpo_truncate(&format!("文献番号: {doc_number}"), 32)),
        crate::format_util::escape_xml(&jpo_truncate(&format!("出願日: {filing_date}"), 32)),
        crate::format_util::escape_xml(&jpo_truncate(
            &format!("ルート要素: <{}> / 請求項: {}件", root.tag_name().name(), claims.len()),
            72
        ))
    );
    let _ = writeln!(
        body,
        "<rect x=\"20\" y=\"{table_top:.0}\" width=\"760\" height=\"26\" fill=\"#e2e8f0\"/>\n\
         <text x=\"32\" y=\"{:.0}\" fill=\"#1e293b\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">請求項</text>\n\
         <text x=\"120\" y=\"{:.0}\" fill=\"#1e293b\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">請求内容（抜粋）</text>",
        table_top + 17.0,
        table_top + 17.0
    );

    if claims.is_empty() {
        let y = table_top + 26.0;
        let _ = writeln!(
            body,
            "<rect x=\"20\" y=\"{y:.0}\" width=\"760\" height=\"{row_h:.0}\" fill=\"#ffffff\" stroke=\"#e2e8f0\" stroke-width=\"1\"/>\n\
             <text x=\"32\" y=\"{:.0}\" fill=\"#64748b\" font-family=\"sans-serif\" font-size=\"11\">(請求項が見つかりませんでした)</text>",
            y + 19.0
        );
    } else {
        for (idx, (num, cbody)) in claims.iter().enumerate() {
            let y = table_top + 26.0 + idx as f64 * row_h;
            let fill = if idx % 2 == 0 { "#ffffff" } else { "#f8fafc" };
            let _ = writeln!(
                body,
                "<rect x=\"20\" y=\"{y:.0}\" width=\"760\" height=\"{row_h:.0}\" fill=\"{fill}\" stroke=\"#e2e8f0\" stroke-width=\"1\"/>\n\
                 <text x=\"32\" y=\"{:.0}\" fill=\"#475569\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">{}</text>\n\
                 <text x=\"120\" y=\"{:.0}\" fill=\"#0f172a\" font-family=\"sans-serif\" font-size=\"11\">{}</text>",
                y + 19.0,
                crate::format_util::escape_xml(&format!("請求項 {num}")),
                y + 19.0,
                crate::format_util::escape_xml(&jpo_truncate(cbody, 62))
            );
        }
    }

    Ok(canvas.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_st96_patent_publication() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<jppat:RegisteredPatentPublication xmlns:jppat="http://www.jpo.go.jp/standards/XMLSchema/ST96/JPPatent" xmlns:pat="http://www.wipo.int/standards/XMLSchema/ST96/Patent" xmlns:com="http://www.wipo.int/standards/XMLSchema/ST96/Common">
  <jppat:RegisteredPatentPublicationBag>
    <pat:DocumentNumber>JP-7654321-B2</pat:DocumentNumber>
    <pat:InventionTitle>文書構造解析装置およびプログラム</pat:InventionTitle>
    <pat:ApplicationIdentification>
      <com:ApplicationNumber><com:ApplicationNumberText>2025-123456</com:ApplicationNumberText></com:ApplicationNumber>
      <pat:FilingDate>2025-04-01</pat:FilingDate>
    </pat:ApplicationIdentification>
    <jppat:ApplicantBag>
      <jppat:Applicant><com:OrganizationStandardName>ソラネ株式会社</com:OrganizationStandardName></jppat:Applicant>
    </jppat:ApplicantBag>
  </jppat:RegisteredPatentPublicationBag>
  <pat:Abstract><com:P>XML文書を安全に解析する。</com:P></pat:Abstract>
  <pat:Claims>
    <pat:Claim><pat:ClaimNumber>1</pat:ClaimNumber><pat:ClaimText>XMLを読み取る手段を備える装置。</pat:ClaimText></pat:Claim>
  </pat:Claims>
</jppat:RegisteredPatentPublication>"#
        .as_bytes();
        assert!(is_jpo_xml(xml));
        let md = to_markdown(xml).unwrap();
        assert!(md.contains("WIPO ST.96"));
        assert!(md.contains("文書構造解析装置およびプログラム"));
        assert!(md.contains("JP-7654321-B2"));
        assert!(md.contains("ソラネ株式会社"));
        assert!(md.contains("請求項 1"));

        let svg = to_svg(xml).unwrap();
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("文書構造解析装置およびプログラム"));
        assert!(svg.contains("JP-7654321-B2"));
    }
}
