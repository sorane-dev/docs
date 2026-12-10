// SPDX-License-Identifier: AGPL-3.0-only
//! EDINET / XBRL (`.xbrl`) financial instance parser, KPI SVG chart, Markdown summary, and multi-sheet Workbook opener.

pub mod edinet;
mod schema_refs;
pub use schema_refs::schema_references;

use std::collections::BTreeMap;

use crate::format_util::escape_xml;
use crate::xml;
use crate::{Error, Opened};

const INSTANCE_NS: &str = "http://www.xbrl.org/2003/instance";

#[derive(Debug, Clone)]
pub struct XbrlContext {
    pub id: String,
    pub entity: String,
    pub period: String,
}

#[derive(Debug, Clone)]
pub struct XbrlFact {
    pub concept: String,
    pub ja_label: String,
    pub category: &'static str,
    pub context_ref: String,
    pub unit_ref: String,
    pub value: String,
    pub numeric: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct XbrlSummary {
    pub entity_name: String,
    pub contexts: Vec<XbrlContext>,
    pub facts: Vec<XbrlFact>,
    pub omitted_facts: usize,
}

pub fn is_xbrl(data: &[u8]) -> bool {
    crate::format_util::matches_xml_root(data, |name, namespace| {
        name == "xbrl" && namespace == "http://www.xbrl.org/2003/instance"
    })
}

fn edinet_ja_label(local: &str) -> (&'static str, &'static str) {
    match local {
        "Assets" | "TotalAssets" => ("総資産", "BS"),
        "CurrentAssets" => ("流動資産", "BS"),
        "NoncurrentAssets" => ("固定資産", "BS"),
        "CashAndDeposits" => ("現金及び預金", "BS"),
        "Liabilities" | "TotalLiabilities" => ("負債合計", "BS"),
        "CurrentLiabilities" => ("流動負債", "BS"),
        "NetAssets" => ("純資産合計", "BS"),
        "ShareholdersEquity" => ("株主資本", "BS"),
        "NetSales" | "Revenue" | "Revenues" => ("売上高", "PL"),
        "CostOfSales" => ("売上原価", "PL"),
        "GrossProfit" => ("売上総利益", "PL"),
        "OperatingIncome" | "OperatingProfit" => ("営業利益", "PL"),
        "OrdinaryIncome" => ("経常利益", "PL"),
        "ProfitLoss" | "NetIncome" | "ProfitLossAttributableToOwnersOfParent" => ("当期純利益", "PL"),
        "NetCashProvidedByUsedInOperatingActivities" => ("営業活動によるCF", "CF"),
        "NetCashProvidedByUsedInInvestingActivities" => ("投資活動によるCF", "CF"),
        "NetCashProvidedByUsedInFinancingActivities" => ("財務活動によるCF", "CF"),
        "CompanyName" | "FilerNameInJapaneseDEI" => ("提出者名", "DEI"),
        "EDINETCodeDEI" => ("EDINETコード", "DEI"),
        "SecurityCodeDEI" => ("証券コード", "DEI"),
        _ => ("", "その他"),
    }
}

pub fn inspect_xbrl(data: &[u8]) -> Result<XbrlSummary, Error> {
    if !is_xbrl(data) {
        return Err(Error::new("Not an XBRL / EDINET instance document"));
    }
    let doc = crate::xml::parse_format(data, "XBRL file is not valid UTF-8", |error| {
        Error::new(format!("Invalid XBRL XML: {error}"))
    })?;

    if !xml::has_element_name(doc.root_element(), (INSTANCE_NS, "xbrl").into()) {
        return Err(Error::new("Not an XBRL / EDINET instance document"));
    }

    let mut contexts = Vec::new();
    let mut facts = Vec::new();
    let mut omitted_facts = 0;
    let mut entity_name = String::new();

    for node in doc.descendants().filter(|n| n.is_element()) {
        let local = node.tag_name().name();
        if xml::has_element_name(node, (INSTANCE_NS, "context").into()) {
            let id = xml::attr_exact(node, "id".into()).unwrap_or("").to_string();
            let mut entity = String::new();
            let mut instant = String::new();
            let mut start = String::new();
            let mut end = String::new();
            for ch in node
                .descendants()
                .filter(|node| node.is_element() && node.tag_name().namespace() == Some(INSTANCE_NS))
            {
                match ch.tag_name().name() {
                    "identifier" => {
                        if let Some(t) = ch.text() {
                            entity = t.trim().to_string();
                        }
                    }
                    "instant" => {
                        if let Some(t) = ch.text() {
                            instant = t.trim().to_string();
                        }
                    }
                    "startDate" => {
                        if let Some(t) = ch.text() {
                            start = t.trim().to_string();
                        }
                    }
                    "endDate" => {
                        if let Some(t) = ch.text() {
                            end = t.trim().to_string();
                        }
                    }
                    _ => {}
                }
            }
            let period = if !instant.is_empty() {
                instant
            } else if !start.is_empty() || !end.is_empty() {
                format!("{start} .. {end}")
            } else {
                String::new()
            };
            if !id.is_empty() {
                contexts.push(XbrlContext { id, entity, period });
            }
            continue;
        }

        if let Some(ctx_ref) = xml::attr_exact(node, "contextRef".into()) {
            let raw_val = node.text().unwrap_or("").trim();
            if raw_val.is_empty() || raw_val.len() > 240 {
                omitted_facts += 1;
                continue;
            }
            let (ja, cat) = edinet_ja_label(local);
            let ja_label = if ja.is_empty() {
                local.to_string()
            } else {
                ja.to_string()
            };
            if (local == "CompanyName" || local == "FilerNameInJapaneseDEI") && entity_name.is_empty() {
                entity_name = raw_val.to_string();
            }
            let numeric = raw_val.replace(',', "").parse::<f64>().ok()
                .filter(|value| value.is_finite());
            let unit_ref = node.attribute("unitRef").unwrap_or("").to_string();
            facts.push(XbrlFact {
                concept: local.to_string(),
                ja_label,
                category: cat,
                context_ref: ctx_ref.to_string(),
                unit_ref,
                value: raw_val.to_string(),
                numeric,
            });
        }
    }

    if entity_name.is_empty() {
        entity_name = contexts
            .first()
            .map(|c| c.entity.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "EDINET XBRL".to_string());
    }

    Ok(XbrlSummary {
        entity_name,
        contexts,
        facts,
        omitted_facts,
    })
}

pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let s = inspect_xbrl(data)?;
    // A financial chart has one period/entity context and one unit. The
    // workbook still retains the facts from all contexts for review.
    let mut groups: BTreeMap<(&str, &str), Vec<(&XbrlFact, f64)>> = BTreeMap::new();
    for fact in &s.facts {
        if fact.category != "DEI" && !fact.unit_ref.is_empty()
            && let Some(value) = fact.numeric.filter(|value| *value != 0.0)
        {
            groups.entry((&fact.context_ref, &fact.unit_ref)).or_default().push((fact, value));
        }
    }
    let Some(((context, unit), mut kpis)) = groups.into_iter().max_by_key(|(_, facts)| facts.len()) else {
        return Ok(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string());
    };
    let period = s.contexts.iter().find(|item| item.id == context)
        .filter(|item| !item.period.is_empty()).map_or(context, |item| &item.period);
    kpis.truncate(10);
    let max_abs = kpis.iter().map(|(_, v)| v.abs()).fold(1.0f64, f64::max);

    let vw = 840.0;
    let row_h = 34.0;
    let vh = 70.0 + kpis.len() as f64 * row_h + 24.0;
    let label_w = 240.0;
    let bar_w = 430.0;

    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {vw:.1} {vh:.1}\" width=\"{vw:.0}\" height=\"{vh:.0}\">\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#f8fafc\"/>\n\
         <rect x=\"0\" y=\"0\" width=\"{vw:.1}\" height=\"38\" fill=\"#0f172a\"/>\n\
         <text x=\"14\" y=\"24\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\" fill=\"#f8fafc\">[XBRL] {} / {} / {}</text>\n",
        escape_xml(&s.entity_name),
        escape_xml(period),
        escape_xml(unit)
    );

    for (i, (f, val)) in kpis.iter().enumerate() {
        let y = 58.0 + i as f64 * row_h;
        let w = (val.abs() / max_abs) * bar_w;
        let fill = if *val >= 0.0 { "#2563eb" } else { "#dc2626" };
        let lbl: String = f.ja_label.chars().take(20).collect();
        out.push_str(&format!(
            "<text x=\"16\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"11\" fill=\"#0f172a\">{}</text>\n\
             <rect x=\"{label_w:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"20\" rx=\"3\" fill=\"{fill}\" fill-opacity=\"0.85\"/>\n\
             <text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"11\" fill=\"#334155\">{:.0}</text>\n",
            y + 14.0,
            escape_xml(&lbl),
            y,
            w.max(3.0),
            label_w + w.max(3.0) + 8.0,
            y + 14.0,
            val
        ));
    }
    out.push_str("</svg>\n");
    Ok(out)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let s = inspect_xbrl(data)?;
    let mut out = format!("# {} — EDINET / XBRL 財務インスタンス\n\n", s.entity_name);
    out.push_str(&format!("- **コンテキスト数:** {}\n- **抽出ファクト数:** {}\n\n", s.contexts.len(), s.facts.len()));

    if s.omitted_facts > 0 {
        out.push_str(&format!("プレビューでは空値や長い値を含む {} 件を省略しています。表ビューで元の値を確認できます。\n\n", s.omitted_facts));
    }

    let mut by_cat: BTreeMap<&'static str, Vec<&XbrlFact>> = BTreeMap::new();
    for f in &s.facts {
        by_cat.entry(f.category).or_default().push(f);
    }
    for (cat, items) in by_cat {
        out.push_str(&format!("## {cat}\n\n| 勘定科目 | タグ | コンテキスト | 値 | 単位 |\n| --- | --- | --- | ---: | --- |\n"));
        let omitted = items.len().saturating_sub(60);
        for f in items.into_iter().take(60) {
            out.push_str(&format!(
                "| {} | `{}` | `{}` | {} | {} |\n",
                f.ja_label.replace('|', "\\|"),
                f.concept,
                f.context_ref,
                f.value.replace('|', "\\|"),
                f.unit_ref
            ));
        }
        out.push('\n');
        if omitted > 0 {
            out.push_str(&format!("この区分では {omitted} 件を省略しています。\n\n"));
        }
    }
    Ok(out)
}

pub fn to_workbook_markdown(data: &[u8]) -> Result<String, Error> {
    let workbook = open_workbook(data)?;
    crate::markdown::export_workbook_markdown(&workbook.presentation)
}

pub fn open_workbook(data: &[u8]) -> Result<Opened, Error> {
    open_named_workbook("instance.xbrl", data)
}

pub fn open_named_workbook(filename: &str, data: &[u8]) -> Result<Opened, Error> {
    edinet::open_instance_workbook(filename, data)
}

/// Returns `true` if `data` is a standalone Inline XBRL (`.xhtml` / `.htm`) document.
pub fn is_inline_xbrl(data: &[u8]) -> bool {
    let head = std::str::from_utf8(&data[..data.len().min(4096)]).unwrap_or("");
    (head.contains("http://www.xbrl.org/2013/inlineXBRL")
        || head.contains("http://www.xbrl.org/2008/inlineXBRL"))
        && (head.contains("<html") || head.contains(":html"))
}

/// Returns `true` if `data` is a TDnet timely disclosure XBRL ZIP (`XBRLData/Summary/*.htm` or `*.xbrl`).
pub fn is_tdnet_zip(data: &[u8]) -> bool {
    if !data.starts_with(b"PK\x03\x04") {
        return false;
    }
    let Ok(archive) = crate::zip::Archive::new(data) else {
        return false;
    };
    archive
        .names()
        .iter()
        .any(|n| n.starts_with("XBRLData/") && (n.ends_with(".htm") || n.ends_with(".xbrl")))
}

fn parse_inline_xbrl_facts(data: &[u8], out: &mut Vec<(String, String, String, String)>) -> Result<(), Error> {
    let text = crate::format_util::decode_xml_bytes(data);
    let doc = crate::format_util::parse_xml_bounded(
        &text,
        "Inline XBRL",
        crate::format_util::DEFAULT_MAX_XML_BYTES,
        crate::format_util::DEFAULT_MAX_XML_NODES,
    )?;
    for node in doc.descendants().filter(|n| n.is_element()) {
        let local = node.tag_name().name();
        let ns = node.tag_name().namespace().unwrap_or("");
        if (ns == "http://www.xbrl.org/2013/inlineXBRL"
            || ns == "http://www.xbrl.org/2008/inlineXBRL")
            && matches!(local, "nonFraction" | "nonNumeric")
        {
            let name = node.attribute("name").unwrap_or("-");
            let ctx = node.attribute("contextRef").unwrap_or("-");
            let unit = node.attribute("unitRef").unwrap_or("-");
            let val: String = node
                .descendants()
                .filter(|n| n.is_text())
                .filter_map(|n| n.text())
                .collect::<Vec<_>>()
                .join(" ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !val.is_empty() {
                out.push((name.to_string(), ctx.to_string(), unit.to_string(), val));
            }
            if out.len() >= 200 {
                break;
            }
        }
    }
    Ok(())
}

pub fn inline_or_tdnet_to_markdown(data: &[u8]) -> Result<String, Error> {
    use std::fmt::Write;
    let mut facts = Vec::new();
    let mut title = "Inline XBRL (iXBRL)";
    if data.starts_with(b"PK\x03\x04") {
        title = "TDnet 適時開示 XBRL パッケージ (ZIP)";
        let archive = crate::zip::Archive::new(data)?;
        let mut names = archive.names();
        names.sort();
        for name in names {
            if name.starts_with("XBRLData/") && (name.ends_with(".htm") || name.ends_with(".xhtml"))
                && let Ok(Some(bytes)) = archive.read(&name)
            {
                let _ = parse_inline_xbrl_facts(&bytes, &mut facts);
                if facts.len() >= 200 {
                    break;
                }
            }
        }
    } else {
        parse_inline_xbrl_facts(data, &mut facts)?;
    }

    let mut md = format!("# {title}\n\n抽出ファクト数: {} 件\n\n", facts.len());
    if !facts.is_empty() {
        md.push_str("| タグ | コンテキスト | 単位 | 値 |\n| --- | --- | --- | --- |\n");
        for (name, ctx, unit, val) in facts {
            let _ = writeln!(
                md,
                "| `{}` | `{}` | `{}` | {} |",
                crate::format_util::escape_md_cell(&name),
                crate::format_util::escape_md_cell(&ctx),
                crate::format_util::escape_md_cell(&unit),
                crate::format_util::escape_md_cell(&val)
            );
        }
    }
    Ok(md)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_an_instance_root_under_any_prefix() {
        assert!(is_xbrl(br#"<instance:xbrl xmlns:instance="http://www.xbrl.org/2003/instance"/>"#));
        assert!(!is_xbrl(br#"<html xmlns:xbrli="http://www.xbrl.org/2003/instance"/>"#));
        assert!(!is_xbrl(br#"<xbrl xmlns="urn:other"/>"#));
        assert!(!is_xbrl(b"<document>https://disclosure.edinet-fsa.go.jp/</document>"));
    }

    #[test]
    fn financial_chart_keeps_periods_and_units_separate() {
        let data = include_bytes!("../../../www/samples/financial-report-sample.xbrl");
        let svg = to_svg(data).unwrap();
        assert!(svg.contains("2025-04-01 .. 2026-03-31") && svg.contains("JPY"));
        assert!(svg.contains("売上高") && svg.contains("営業利益"));
        assert!(!svg.contains("総資産"));
        let workbook = to_workbook_markdown(data).unwrap();
        assert!(workbook.contains("Assets") && workbook.contains("NetSales"));
        assert!(!workbook.contains("SUM("));
    }

    #[test]
    fn parses_edinet_xbrl_to_svg_markdown_and_xlsx() {
        let xbrl = br#"<?xml version="1.0" encoding="UTF-8"?>
<xbrli:xbrl xmlns:xbrli="http://www.xbrl.org/2003/instance" xmlns:jppfs_cor="http://disclosure.edinet-fsa.go.jp/taxonomy/jppfs/2024-11-01/jppfs_cor">
  <xbrli:context id="CurrentYearInstant">
    <xbrli:entity><xbrli:identifier scheme="http://disclosure.edinet-fsa.go.jp">E00001</xbrli:identifier></xbrli:entity>
    <xbrli:period><xbrli:instant>2026-03-31</xbrli:instant></xbrli:period>
  </xbrli:context>
  <jppfs_cor:Assets contextRef="CurrentYearInstant" unitRef="JPY">1500000000</jppfs_cor:Assets>
  <jppfs_cor:NetAssets contextRef="CurrentYearInstant" unitRef="JPY">900000000</jppfs_cor:NetAssets>
  <jppfs_cor:NetSales contextRef="CurrentYearInstant" unitRef="JPY">2400000000</jppfs_cor:NetSales>
  <jppfs_cor:OperatingIncome contextRef="CurrentYearInstant" unitRef="JPY">320000000</jppfs_cor:OperatingIncome>
</xbrli:xbrl>"#;
        assert!(is_xbrl(xbrl));
        let md = to_markdown(xbrl).unwrap();
        assert!(md.contains("総資産"));
        assert!(md.contains("売上高"));
        assert!(to_svg(xbrl).unwrap().contains("営業利益"));
        let wb = open_workbook(xbrl).unwrap();
        let xlsx = wb.source.save(&wb.presentation, Default::default()).unwrap();
        assert!(xlsx.starts_with(b"PK\x03\x04"));
    }

    #[test]
    fn instance_metadata_uses_expanded_names() {
        let report = br#"<x:xbrl xmlns:x="http://www.xbrl.org/2003/instance"
            xmlns:external="urn:another-vocabulary">
          <x:context external:id="wrong" id="actual">
            <x:entity><x:identifier>actual-entity</x:identifier></x:entity>
            <x:period><x:instant>2025-01-01</x:instant><external:instant>2099-01-01</external:instant></x:period>
          </x:context>
          <external:context id="extra"/>
          <external:Revenue external:contextRef="ignored" contextRef="actual" unitRef="JPY">100</external:Revenue>
          <external:Revenue external:contextRef="ignored">999</external:Revenue>
        </x:xbrl>"#;
        let summary = inspect_xbrl(report).unwrap();
        assert_eq!(summary.contexts.len(), 1);
        assert_eq!(summary.contexts[0].id, "actual");
        assert_eq!(summary.contexts[0].period, "2025-01-01");
        assert_eq!(summary.facts.len(), 1);
        assert_eq!(summary.facts[0].context_ref, "actual");
    }
}
