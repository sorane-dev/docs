// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for Japan Patent Office (JPO) electronic filing and
//! official gazette XML documents (WIPO ST.96 and ST.36).

use std::fmt::Write;

use roxmltree::Node;

use crate::format_util::{
    DEFAULT_MAX_XML_BYTES, DEFAULT_MAX_XML_NODES, collect_xml_text as collect_text,
    decode_xml_bytes, escape_md_cell, parse_xml_bounded, strip_external_doctype,
};
use crate::{Error, Opened};

/// Detect JPO / WIPO ST.96 or ST.36 patent/utility/design XML.
pub fn is_jpo_xml(data: &[u8]) -> bool {
    !data.is_empty()
        && data.len() <= DEFAULT_MAX_XML_BYTES
        && sorane_gov_xml::formats::jpo::is_jpo_xml(data)
}

fn first_desc_text(node: Node<'_, '_>, names: &[&str]) -> Option<String> {
    node.descendants()
        .find(|n| n.is_element() && names.contains(&n.tag_name().name()))
        .map(crate::format_util::collect_xml_text)
        .filter(|s| !s.is_empty())
}

struct JpoSummary {
    title: String,
    root_name: String,
    is_st96: bool,
    doc_number: Option<String>,
    app_number: Option<String>,
    filing_date: Option<String>,
    pub_date: Option<String>,
    applicants: Vec<String>,
    inventors: Vec<String>,
    ipc_codes: Vec<String>,
    abstract_text: Option<String>,
    claims: Vec<(String, String)>,
}

fn inspect_jpo(data: &[u8]) -> Result<JpoSummary, Error> {
    let base = sorane_gov_xml::formats::jpo::inspect(data)
        .map_err(|e| Error::new(e.to_string()))?;
    let meta = |label: &str| {
        base.metadata
            .iter()
            .find(|kv| kv.label == label)
            .map(|kv| kv.value.clone())
    };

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

    let applicants = meta("出願人")
        .map(|v| v.split(" / ").map(str::to_owned).collect())
        .unwrap_or_default();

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
        n.is_element()
            && matches!(
                n.tag_name().name(),
                "MainClassification" | "classification-ipc" | "PatentClassificationText"
            )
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

    Ok(JpoSummary {
        title: base.title,
        root_name: base.root_element,
        is_st96,
        doc_number: meta("公報番号"),
        app_number: meta("出願番号"),
        filing_date: meta("出願日"),
        pub_date: meta("発行日"),
        applicants,
        inventors,
        ipc_codes,
        abstract_text,
        claims,
    })
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let summary = inspect_jpo(data)?;

    let mut md = String::new();
    let _ = writeln!(md, "# {}\n", summary.title);
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(
        md,
        "| 規格 / ルート要素 | {} (`{}`) |",
        if summary.is_st96 {
            "WIPO ST.96"
        } else {
            "WIPO ST.36"
        },
        summary.root_name
    );
    if let Some(dn) = summary.doc_number {
        let _ = writeln!(md, "| 公報・文書番号 | `{}` |", escape_md_cell(&dn));
    }
    if let Some(an) = summary.app_number {
        let _ = writeln!(md, "| 出願番号 | `{}` |", escape_md_cell(&an));
    }
    if let Some(fd) = summary.filing_date {
        let _ = writeln!(md, "| 出願日 | `{}` |", escape_md_cell(&fd));
    }
    if let Some(pd) = summary.pub_date {
        let _ = writeln!(md, "| 公開・発行日 | `{}` |", escape_md_cell(&pd));
    }
    if !summary.applicants.is_empty() {
        let _ = writeln!(
            md,
            "| 出願人 | {} |",
            escape_md_cell(&summary.applicants.join(", "))
        );
    }
    if !summary.inventors.is_empty() {
        let _ = writeln!(
            md,
            "| 発明者 | {} |",
            escape_md_cell(&summary.inventors.join(", "))
        );
    }
    if !summary.ipc_codes.is_empty() {
        let _ = writeln!(
            md,
            "| 分類 (IPC/FI) | `{}` |",
            escape_md_cell(&summary.ipc_codes.join(", "))
        );
    }
    let _ = writeln!(md, "| 請求項数 | {} |", summary.claims.len());

    if let Some(abs) = summary.abstract_text {
        md.push_str("\n## 要約\n\n");
        md.push_str(&abs);
        md.push('\n');
    }

    if !summary.claims.is_empty() {
        md.push_str("\n## 特許請求の範囲\n\n");
        for (num, body) in summary.claims {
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
    let summary = inspect_jpo(data)?;
    let std_label = if summary.is_st96 {
        "WIPO ST.96"
    } else {
        "WIPO ST.36"
    };
    let doc_number = summary.doc_number.as_deref().unwrap_or("-");
    let app_number = summary.app_number.as_deref().unwrap_or("-");
    let filing_date = summary.filing_date.as_deref().unwrap_or("-");
    let applicant = summary
        .applicants
        .first()
        .map(String::as_str)
        .unwrap_or("-");
    let claims: Vec<&(String, String)> = summary.claims.iter().take(12).collect();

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
        crate::format_util::escape_xml(&jpo_truncate(doc_number, 22))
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
        crate::format_util::escape_xml(&jpo_truncate(&summary.title, 44)),
        crate::format_util::escape_xml(&jpo_truncate(&format!("出願人: {applicant}"), 34)),
        crate::format_util::escape_xml(&jpo_truncate(&format!("出願番号: {app_number}"), 34)),
        crate::format_util::escape_xml(&jpo_truncate(&format!("文献番号: {doc_number}"), 32)),
        crate::format_util::escape_xml(&jpo_truncate(&format!("出願日: {filing_date}"), 32)),
        crate::format_util::escape_xml(&jpo_truncate(
            &format!("ルート要素: <{}> / 請求項: {}件", summary.root_name, claims.len()),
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
