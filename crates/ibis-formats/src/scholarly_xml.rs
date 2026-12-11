// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for scholarly and digital-archive XML standards:
//! - JATS XML (Journal Article Tag Suite, used by J-STAGE / PubMed Central)
//! - TEI P5 XML (`http://www.tei-c.org/ns/1.0`)
//! - National Diet Library (NDL) Search OAI-PMH / SRU / DC-NDL RDF/XML

use std::fmt::Write;

use roxmltree::{Document, Node};

use crate::format_util::{
    DEFAULT_MAX_XML_BYTES, DEFAULT_MAX_XML_NODES, collect_xml_text as collect_text,
    decode_xml_bytes, escape_md_cell, looks_like_xml, parse_xml_bounded, strip_external_doctype,
    xml_sniff_head,
};
use crate::{Error, Opened};

const TEI_NS: &str = "http://www.tei-c.org/ns/1.0";
const DCNDL_NS: &str = "http://ndl.go.jp/dcndl/terms/";
const OAIPMH_NS: &str = "http://www.openarchives.org/OAI/2.0/";

pub fn is_jats_xml(data: &[u8]) -> bool {
    if data.is_empty() || !looks_like_xml(data) {
        return false;
    }
    let head = xml_sniff_head(data, 4096);
    head.contains("<article")
        && (head.contains("<article-meta") || head.contains("jats.nlm.nih.gov") || head.contains("JATS"))
}

pub fn is_tei_xml(data: &[u8]) -> bool {
    crate::format_util::matches_xml_root(data, |name, ns| {
        (name == "TEI" || name == "teiCorpus") && ns == TEI_NS
    })
}

pub fn is_ndl_xml(data: &[u8]) -> bool {
    if data.is_empty() || !looks_like_xml(data) {
        return false;
    }
    let head = xml_sniff_head(data, 4096);
    head.contains(DCNDL_NS)
        || head.contains(OAIPMH_NS)
        || head.contains("searchRetrieveResponse")
}

pub fn is_dita_xml(data: &[u8]) -> bool {
    if data.is_empty() || !looks_like_xml(data) {
        return false;
    }
    let head = xml_sniff_head(data, 4096);
    head.contains("ditaarch")
        || head.contains("DITAArchVersion")
        || ((head.contains("<topic")
            || head.contains("<concept")
            || head.contains("<task")
            || head.contains("<reference")
            || head.contains("<map"))
            && (head.contains("<conbody")
                || head.contains("<taskbody")
                || head.contains("<refbody")
                || head.contains("<shortdesc")
                || head.contains("<topicref")))
}

pub fn is_docbook_xml(data: &[u8]) -> bool {
    if data.is_empty() || !looks_like_xml(data) {
        return false;
    }
    let head = xml_sniff_head(data, 4096);
    head.contains("http://docbook.org/ns/docbook")
        || ((head.contains("<book") || head.contains("<article"))
            && (head.contains("<chapter")
                || head.contains("<sect1")
                || head.contains("<section")
                || head.contains("<para>")))
}

pub fn is_scholarly_xml(data: &[u8]) -> bool {
    is_jats_xml(data)
        || is_tei_xml(data)
        || is_ndl_xml(data)
        || is_dita_xml(data)
        || is_docbook_xml(data)
}

fn first_desc_text(node: Node<'_, '_>, name: &str) -> Option<String> {
    node.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == name)
        .map(crate::format_util::collect_xml_text)
        .filter(|s| !s.is_empty())
}

fn render_jats(doc: &Document<'_>) -> Result<String, Error> {
    let root = doc.root_element();
    let title = first_desc_text(root, "article-title").unwrap_or_else(|| "JATS 学術論文".to_string());
    let journal = first_desc_text(root, "journal-title");
    let doi = root
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "article-id" && n.attribute("pub-id-type") == Some("doi"))
        .map(collect_text);

    let mut authors = Vec::new();
    for contrib in root.descendants().filter(|n| {
        n.is_element()
            && n.tag_name().name() == "contrib"
            && n.attribute("contrib-type").unwrap_or("author") == "author"
    }) {
        let s = collect_text(contrib);
        if !s.is_empty() {
            authors.push(s);
        }
        if authors.len() >= 20 {
            break;
        }
    }

    let abstract_text = first_desc_text(root, "abstract");
    let sections: Vec<String> = root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "sec")
        .filter_map(|sec| {
            sec.children()
                .find(|c| c.is_element() && c.tag_name().name() == "title")
                .map(collect_text)
        })
        .take(40)
        .collect();
    let ref_count = root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "ref")
        .count();

    let mut md = String::new();
    let _ = writeln!(md, "# {title} (JATS XML)\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    if let Some(j) = journal {
        let _ = writeln!(md, "| 収録誌 (Journal) | {} |", escape_md_cell(&j));
    }
    if let Some(d) = doi {
        let _ = writeln!(md, "| DOI | `{}` |", escape_md_cell(&d));
    }
    if !authors.is_empty() {
        let _ = writeln!(md, "| 著者 | {} |", escape_md_cell(&authors.join(", ")));
    }
    let _ = writeln!(md, "| 参考文献数 | {} 件 |", ref_count);

    if let Some(abs) = abstract_text {
        md.push_str("\n## 要旨 (Abstract)\n\n");
        md.push_str(&abs);
        md.push('\n');
    }
    if !sections.is_empty() {
        md.push_str("\n## 章構成\n\n");
        for sec in sections {
            let _ = writeln!(md, "- {sec}");
        }
    }
    Ok(md)
}

fn render_tei(doc: &Document<'_>) -> Result<String, Error> {
    let root = doc.root_element();
    let title = first_desc_text(root, "title").unwrap_or_else(|| "TEI デジタルアーカイブ文書".to_string());
    let author = first_desc_text(root, "author");
    let publisher = first_desc_text(root, "publisher");

    let mut md = String::new();
    let _ = writeln!(md, "# {title} (TEI P5 XML)\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    if let Some(a) = author {
        let _ = writeln!(md, "| 著者 / 作成者 | {} |", escape_md_cell(&a));
    }
    if let Some(p) = publisher {
        let _ = writeln!(md, "| 公開 / 発行 | {} |", escape_md_cell(&p));
    }
    let heads: Vec<String> = root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "head")
        .map(collect_text)
        .filter(|s| !s.is_empty())
        .take(30)
        .collect();
    if !heads.is_empty() {
        md.push_str("\n## 本文見出し\n\n");
        for h in heads {
            let _ = writeln!(md, "- {h}");
        }
    }
    Ok(md)
}

fn render_ndl(doc: &Document<'_>) -> Result<String, Error> {
    let root = doc.root_element();
    let mut records = Vec::new();
    for rec in root.descendants().filter(|n| {
        n.is_element() && matches!(n.tag_name().name(), "BibResource" | "record" | "dc")
    }) {
        if let Some(title) = first_desc_text(rec, "title") {
            let creator = first_desc_text(rec, "creator").unwrap_or_else(|| "-".to_string());
            let publisher = first_desc_text(rec, "publisher").unwrap_or_else(|| "-".to_string());
            records.push((title, creator, publisher));
        }
        if records.len() >= 100 {
            break;
        }
    }
    let mut md = String::from("# 国立国会図書館 (NDL Search) / OAI-PMH 書誌データ\n\n");
    let _ = writeln!(md, "抽出レコード数: {} 件\n", records.len());
    if !records.is_empty() {
        md.push_str("| タイトル | 著者・作成者 | 出版者 |\n| --- | --- | --- |\n");
        for (t, c, p) in records {
            let _ = writeln!(
                md,
                "| {} | {} | {} |",
                escape_md_cell(&t),
                escape_md_cell(&c),
                escape_md_cell(&p)
            );
        }
    }
    Ok(md)
}

fn render_dita(doc: &Document<'_>) -> Result<String, Error> {
    let root = doc.root_element();
    let title = first_desc_text(root, "title").unwrap_or_else(|| "DITA 文書".to_string());
    let shortdesc = first_desc_text(root, "shortdesc");
    let mut md = format!("# {title}\n\n");
    if let Some(sd) = shortdesc {
        let _ = writeln!(md, "> {sd}\n");
    }
    for el in root.descendants().filter(|n| n.is_element()) {
        match el.tag_name().name() {
            "section" => {
                if let Some(st) = el
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "title")
                    .map(collect_text)
                    .filter(|s| !s.is_empty())
                {
                    let _ = writeln!(md, "## {st}\n");
                }
            }
            "p" => {
                let t = collect_text(el);
                if !t.is_empty() {
                    let _ = writeln!(md, "{t}\n");
                }
            }
            "codeblock" => {
                let t = collect_text(el);
                if !t.is_empty() {
                    let _ = writeln!(md, "```\n{t}\n```\n");
                }
            }
            "topicref" => {
                if let Some(href) = el.attribute("href") {
                    let nav = el.attribute("navtitle").unwrap_or(href);
                    let _ = writeln!(md, "- [{nav}]({href})");
                }
            }
            _ => {}
        }
    }
    Ok(md)
}

fn render_docbook(doc: &Document<'_>) -> Result<String, Error> {
    let root = doc.root_element();
    let title = first_desc_text(root, "title").unwrap_or_else(|| "DocBook 文書".to_string());
    let mut md = format!("# {title}\n\n");
    for el in root.descendants().filter(|n| n.is_element()) {
        match el.tag_name().name() {
            "chapter" | "section" | "sect1" | "sect2" => {
                if let Some(st) = el
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "title")
                    .map(collect_text)
                    .filter(|s| !s.is_empty())
                {
                    let hashes = if el.tag_name().name() == "sect2" { "###" } else { "##" };
                    let _ = writeln!(md, "{hashes} {st}\n");
                }
            }
            "para" => {
                let t = collect_text(el);
                if !t.is_empty() {
                    let _ = writeln!(md, "{t}\n");
                }
            }
            "programlisting" => {
                let t = collect_text(el);
                if !t.is_empty() {
                    let _ = writeln!(md, "```\n{t}\n```\n");
                }
            }
            _ => {}
        }
    }
    Ok(md)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let text = decode_xml_bytes(data);
    let clean = strip_external_doctype(&text);
    let doc = parse_xml_bounded(
        &clean,
        "scholarly/archive XML",
        DEFAULT_MAX_XML_BYTES,
        DEFAULT_MAX_XML_NODES,
    )?;
    if is_jats_xml(data) {
        render_jats(&doc)
    } else if is_tei_xml(data) {
        render_tei(&doc)
    } else if is_ndl_xml(data) {
        render_ndl(&doc)
    } else if is_dita_xml(data) {
        render_dita(&doc)
    } else if is_docbook_xml(data) {
        render_docbook(&doc)
    } else {
        Err(Error::new("Not a recognized JATS, TEI, NDL, DITA, or DocBook XML"))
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
    fn parses_jats_and_tei_and_ndl() {
        let jats = r#"<?xml version="1.0" encoding="UTF-8"?>
<article xmlns:xlink="http://www.w3.org/1999/xlink">
  <front>
    <journal-meta><journal-title-group><journal-title>情報処理学会論文誌</journal-title></journal-title-group></journal-meta>
    <article-meta>
      <article-id pub-id-type="doi">10.1234/example.2026</article-id>
      <title-group><article-title>行政オープンデータの標準化動向</article-title></title-group>
      <contrib-group><contrib contrib-type="author"><name><surname>山田</surname><given-names>花子</given-names></name></contrib></contrib-group>
      <abstract><p>本稿ではオープンデータ形式を整理する。</p></abstract>
    </article-meta>
  </front>
  <body><sec><title>1. はじめに</title><p>本文</p></sec></body>
</article>"#
        .as_bytes();
        assert!(is_jats_xml(jats));
        let md = to_markdown(jats).unwrap();
        assert!(md.contains("行政オープンデータの標準化動向"));
        assert!(md.contains("10.1234/example.2026"));

        let tei = r#"<?xml version="1.0" encoding="UTF-8"?>
<TEI xmlns="http://www.tei-c.org/ns/1.0">
  <teiHeader><fileDesc><titleStmt><title>古典籍デジタル翻刻</title><author>紫式部</author></titleStmt></fileDesc></teiHeader>
  <text><body><div><head>第一帖</head><p>本文</p></div></body></text>
</TEI>"#
        .as_bytes();
        assert!(is_tei_xml(tei));
        assert!(to_markdown(tei).unwrap().contains("古典籍デジタル翻刻"));

        let dita = r#"<?xml version="1.0" encoding="UTF-8"?>
<concept id="c1">
  <title>DITA アーキテクチャ概要</title>
  <shortdesc>再利用可能なトピック指向文書。</shortdesc>
  <conbody><section><title>利点</title><p>構造化と変換が容易。</p></section></conbody>
</concept>"#
        .as_bytes();
        assert!(is_dita_xml(dita));
        let dmd = to_markdown(dita).unwrap();
        assert!(dmd.contains("DITA アーキテクチャ概要"));
        assert!(dmd.contains("## 利点"));

        let docbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<article xmlns="http://docbook.org/ns/docbook" version="5.0">
  <title>DocBook 技術マニュアル</title>
  <section><title>導入</title><para>手順を説明する。</para></section>
</article>"#
        .as_bytes();
        assert!(is_docbook_xml(docbook));
        let dbmd = to_markdown(docbook).unwrap();
        assert!(dbmd.contains("DocBook 技術マニュアル"));
        assert!(dbmd.contains("## 導入"));
    }
}
