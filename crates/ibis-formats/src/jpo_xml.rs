// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for Japan Patent Office (JPO) electronic filing and
//! official gazette XML documents (WIPO ST.96 and ST.36).

use std::fmt::Write;

use roxmltree::{Document, Node};

use crate::format_util::{decode_text_auto, escape_md_cell};
use crate::{Error, Opened};

const MAX_XML_BYTES: usize = 32 * 1024 * 1024;

fn decode_xml(data: &[u8]) -> String {
    let head: String = data
        .iter()
        .take(512)
        .map(|&b| if b.is_ascii() { b as char } else { ' ' })
        .collect();
    let lower = head.to_ascii_lowercase();
    if lower.contains("encoding=\"shift_jis\"") || lower.contains("encoding=\"euc-jp\"") {
        let enc = if lower.contains("euc-jp") {
            encoding_rs::EUC_JP
        } else {
            encoding_rs::SHIFT_JIS
        };
        let (cow, _, _) = enc.decode(data);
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

/// Detect JPO / WIPO ST.96 or ST.36 patent/utility/design XML.
pub fn is_jpo_xml(data: &[u8]) -> bool {
    if data.is_empty() || data.len() > MAX_XML_BYTES || !looks_like_xml(data) {
        return false;
    }
    let text = decode_xml(data);
    let head: String = text.chars().take(4096).collect();
    head.contains("www.wipo.int/standards/XMLSchema/ST96")
        || head.contains("www.jpo.go.jp/standards/XMLSchema/ST96")
        || head.contains("<jp-official-gazette")
        || head.contains("RegisteredPatentPublication")
        || head.contains("UnexaminedPatentPublication")
        || (head.contains("<invention-title") && head.contains("<claims"))
}

fn collect_text(node: Node<'_, '_>) -> String {
    let mut out = String::new();
    for desc in node.descendants().filter(|n| n.is_text()) {
        if let Some(t) = desc.text() {
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(trimmed);
            }
        }
    }
    out
}

fn first_desc_text(node: Node<'_, '_>, names: &[&str]) -> Option<String> {
    node.descendants()
        .find(|n| n.is_element() && names.contains(&n.tag_name().name()))
        .map(collect_text)
        .filter(|s| !s.is_empty())
}

fn strip_external_doctype(text: &str) -> std::borrow::Cow<'_, str> {
    let trimmed = text.trim_start_matches('\u{FEFF}');
    if let Some(dt_start) = trimmed.find("<!DOCTYPE") {
        let after = &trimmed[dt_start..];
        if let Some(dt_end) = after.find('>') {
            let decl = &after[..=dt_end];
            if !decl.contains('[') {
                let mut out = String::with_capacity(trimmed.len() - decl.len());
                out.push_str(&trimmed[..dt_start]);
                out.push_str(&after[dt_end + 1..]);
                return std::borrow::Cow::Owned(out);
            }
        }
    }
    std::borrow::Cow::Borrowed(trimmed)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let text = decode_xml(data);
    let clean = strip_external_doctype(&text);
    let doc = Document::parse(&clean)
        .map_err(|e| Error::new(format!("Invalid JPO / WIPO XML: {e}")))?;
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
    }
}
