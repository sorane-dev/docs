// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for open data catalog, packaging, and procurement formats:
//! - Frictionless Data Package (`datapackage.json`)
//! - CKAN API `package_show` JSON (e-Gov Data Portal / municipal open data catalogs)
//! - DCAT / DCAT-AP (JSON-LD and RDF/XML)
//! - OCDS (Open Contracting Data Standard) JSON

use std::fmt::Write;

use serde_json::Value;

use crate::format_util::{
    DEFAULT_MAX_XML_BYTES, DEFAULT_MAX_XML_NODES, decode_xml_bytes, escape_md_cell,
    looks_like_json, looks_like_xml, parse_xml_bounded, xml_sniff_head,
};
use crate::{Error, Opened};

const DCAT_NS: &str = "http://www.w3.org/ns/dcat#";

fn strip_bom(data: &[u8]) -> &[u8] {
    data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data)
}

pub fn is_open_data_json(data: &[u8]) -> bool {
    if data.is_empty() || data.len() > DEFAULT_MAX_XML_BYTES || !looks_like_json(data) {
        return false;
    }
    let Ok(val) = serde_json::from_slice::<Value>(strip_bom(data)) else {
        return false;
    };
    is_ocds(&val) || is_ckan(&val) || is_datapackage(&val) || is_dcat_jsonld(&val)
}

pub fn is_dcat_rdf_xml(data: &[u8]) -> bool {
    if data.is_empty() || data.len() > DEFAULT_MAX_XML_BYTES || !looks_like_xml(data) {
        return false;
    }
    let head = xml_sniff_head(data, 4096);
    head.contains(DCAT_NS) && (head.contains("Dataset") || head.contains("Catalog"))
}

pub fn is_open_data(data: &[u8]) -> bool {
    is_open_data_json(data) || is_dcat_rdf_xml(data)
}

fn is_ocds(val: &Value) -> bool {
    (val.get("releases").is_some() || val.get("records").is_some())
        && (val.get("uri").is_some() || val.get("version").is_some() || val.get("publisher").is_some())
        && val
            .get("releases")
            .and_then(|r| r.as_array())
            .and_then(|a| a.first())
            .is_some_and(|r| r.get("ocid").is_some())
}

fn is_ckan(val: &Value) -> bool {
    val.get("success").and_then(|v| v.as_bool()) == Some(true)
        && val
            .get("result")
            .and_then(|r| r.get("resources"))
            .is_some_and(|r| r.is_array())
}

fn is_datapackage(val: &Value) -> bool {
    val.get("resources").is_some_and(|r| r.is_array())
        && (val.get("name").is_some() || val.get("profile").is_some() || val.get("title").is_some())
        && !is_ckan(val)
}

fn contains_dcat_marker(val: &Value, depth: usize) -> bool {
    if depth > 6 {
        return false;
    }
    match val {
        Value::String(s) => s == "dcat:Dataset" || s == "dcat:Catalog" || s.contains(DCAT_NS),
        Value::Array(arr) => arr.iter().take(64).any(|v| contains_dcat_marker(v, depth + 1)),
        Value::Object(map) => map.iter().any(|(k, v)| {
            k.contains("dcat:") || k.contains(DCAT_NS) || contains_dcat_marker(v, depth + 1)
        }),
        _ => false,
    }
}

fn is_dcat_jsonld(val: &Value) -> bool {
    contains_dcat_marker(val, 0)
}

fn render_ocds(val: &Value) -> Result<String, Error> {
    let publisher = val
        .get("publisher")
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .unwrap_or("-");
    let version = val.get("version").and_then(|v| v.as_str()).unwrap_or("-");
    let releases = val
        .get("releases")
        .and_then(|r| r.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut md = String::from("# OCDS 公共調達データ (Open Contracting Data Standard)\n\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| 公開機関 (Publisher) | {} |", escape_md_cell(publisher));
    let _ = writeln!(md, "| OCDS 版 | `{}` |", escape_md_cell(version));
    let _ = writeln!(md, "| リリース件数 | {} 件 |", releases.len());

    if !releases.is_empty() {
        md.push_str("\n## 調達案件一覧 (先頭 100 件)\n\n| OCID | 発注機関 (Buyer) | 案件名 (Tender) | 金額 | 通貨 |\n| --- | --- | --- | ---: | --- |\n");
        for rel in releases.iter().take(100) {
            let ocid = rel.get("ocid").and_then(|v| v.as_str()).unwrap_or("-");
            let buyer = rel
                .get("buyer")
                .and_then(|b| b.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("-");
            let tender = rel.get("tender");
            let title = tender
                .and_then(|t| t.get("title"))
                .and_then(|v| v.as_str())
                .unwrap_or("-");
            let val_obj = tender.and_then(|t| t.get("value"));
            let amount = val_obj
                .and_then(|v| v.get("amount"))
                .map(|a| a.to_string())
                .unwrap_or_else(|| "-".to_string());
            let currency = val_obj
                .and_then(|v| v.get("currency"))
                .and_then(|c| c.as_str())
                .unwrap_or("-");
            let _ = writeln!(
                md,
                "| `{}` | {} | {} | {} | `{}` |",
                escape_md_cell(ocid),
                escape_md_cell(buyer),
                escape_md_cell(title),
                escape_md_cell(&amount),
                escape_md_cell(currency)
            );
        }
    }
    Ok(md)
}

fn render_ckan(val: &Value) -> Result<String, Error> {
    let res = val
        .get("result")
        .ok_or_else(|| Error::new("Missing CKAN result"))?;
    let title = res
        .get("title")
        .or_else(|| res.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("CKAN データセット");
    let org = res
        .get("organization")
        .and_then(|o| o.get("title").or_else(|| o.get("name")))
        .and_then(|v| v.as_str())
        .unwrap_or("-");
    let license = res
        .get("license_title")
        .or_else(|| res.get("license_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("-");
    let resources = res
        .get("resources")
        .and_then(|r| r.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut md = String::new();
    let _ = writeln!(md, "# {title} (CKAN メタデータ)\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| 公開組織 | {} |", escape_md_cell(org));
    let _ = writeln!(md, "| ライセンス | {} |", escape_md_cell(license));
    let _ = writeln!(md, "| リソース数 | {} 件 |", resources.len());

    if !resources.is_empty() {
        md.push_str("\n## 配布リソース一覧\n\n| 名称 | 形式 | URL |\n| --- | --- | --- |\n");
        for r in resources.iter().take(100) {
            let name = r.get("name").and_then(|v| v.as_str()).unwrap_or("-");
            let fmt = r.get("format").and_then(|v| v.as_str()).unwrap_or("-");
            let url = r.get("url").and_then(|v| v.as_str()).unwrap_or("-");
            let _ = writeln!(
                md,
                "| {} | `{}` | `{}` |",
                escape_md_cell(name),
                escape_md_cell(fmt),
                escape_md_cell(url)
            );
        }
    }
    Ok(md)
}

fn render_datapackage(val: &Value) -> Result<String, Error> {
    let title = val
        .get("title")
        .or_else(|| val.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("Frictionless Data Package");
    let profile = val
        .get("profile")
        .and_then(|v| v.as_str())
        .unwrap_or("data-package");
    let resources = val
        .get("resources")
        .and_then(|r| r.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut md = String::new();
    let _ = writeln!(md, "# {title} (`datapackage.json`)\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| プロファイル | `{}` |", escape_md_cell(profile));
    let _ = writeln!(md, "| リソース数 | {} 件 |", resources.len());

    if !resources.is_empty() {
        md.push_str("\n## リソース & Table Schema\n\n| リソース名 | パス / URL | 形式 | フィールド数 |\n| --- | --- | --- | ---: |\n");
        for r in resources.iter().take(100) {
            let name = r.get("name").and_then(|v| v.as_str()).unwrap_or("-");
            let path = r
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("-");
            let fmt = r.get("format").and_then(|v| v.as_str()).unwrap_or("-");
            let fields_cnt = r
                .get("schema")
                .and_then(|s| s.get("fields"))
                .and_then(|f| f.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            let _ = writeln!(
                md,
                "| `{}` | `{}` | `{}` | {} |",
                escape_md_cell(name),
                escape_md_cell(path),
                escape_md_cell(fmt),
                fields_cnt
            );
        }
    }
    Ok(md)
}

fn render_dcat_rdf(data: &[u8]) -> Result<String, Error> {
    let text = decode_xml_bytes(data);
    let doc = parse_xml_bounded(
        &text,
        "DCAT RDF/XML",
        DEFAULT_MAX_XML_BYTES,
        DEFAULT_MAX_XML_NODES,
    )?;
    let root = doc.root_element();
    let mut datasets = Vec::new();
    for ds in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "Dataset")
    {
        let title = ds
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "title")
            .and_then(|n| n.text())
            .map(str::trim)
            .unwrap_or("-");
        let dist_count = ds
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "Distribution")
            .count();
        datasets.push((title.to_string(), dist_count));
        if datasets.len() >= 100 {
            break;
        }
    }
    let mut md = String::from("# DCAT / DCAT-AP データカタログ (RDF/XML)\n\n");
    let _ = writeln!(md, "検出データセット数: {} 件\n", datasets.len());
    if !datasets.is_empty() {
        md.push_str("| データセット名 | 配布 (Distribution) 数 |\n| --- | ---: |\n");
        for (t, c) in datasets {
            let _ = writeln!(md, "| {} | {} |", escape_md_cell(&t), c);
        }
    }
    Ok(md)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    if is_dcat_rdf_xml(data) {
        return render_dcat_rdf(data);
    }
    let val: Value = serde_json::from_slice(strip_bom(data))
        .map_err(|e| Error::new(format!("Invalid open data JSON: {e}")))?;
    if is_ocds(&val) {
        render_ocds(&val)
    } else if is_ckan(&val) {
        render_ckan(&val)
    } else if is_datapackage(&val) {
        render_datapackage(&val)
    } else if is_dcat_jsonld(&val) {
        let mut md = String::from("# DCAT / DCAT-AP (JSON-LD)\n\n");
        let title = val
            .get("dct:title")
            .or_else(|| val.get("dcterms:title"))
            .and_then(|v| v.as_str())
            .unwrap_or("-");
        let _ = writeln!(md, "| 項目 | 値 |\n| --- | --- |\n| タイトル | {} |", escape_md_cell(title));
        Ok(md)
    } else {
        Err(Error::new("Unsupported open data catalog/contracting JSON"))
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
    fn parses_ckan_and_datapackage_and_ocds() {
        let ckan = r#"{"success":true,"result":{"title":"指定緊急避難場所一覧","organization":{"title":"デジタル庁"},"license_title":"CC BY 4.0","resources":[{"name":"避難場所CSV","format":"CSV","url":"https://example.go.jp/shelter.csv"}]}}"#.as_bytes();
        assert!(is_open_data(ckan));
        let md = to_markdown(ckan).unwrap();
        assert!(md.contains("指定緊急避難場所一覧"));
        assert!(md.contains("CC BY 4.0"));

        let dp = r#"{"name":"municipal-budget","title":"自治体予算データ","profile":"tabular-data-package","resources":[{"name":"budget","path":"budget.csv","format":"csv","schema":{"fields":[{"name":"year","type":"integer"}]}}]}"#.as_bytes();
        assert!(is_open_data(dp));
        assert!(to_markdown(dp).unwrap().contains("自治体予算データ"));

        let ocds = r#"{"version":"1.1","publisher":{"name":"Example Ministry"},"releases":[{"ocid":"ocds-213czf-0001","buyer":{"name":"総務省"},"tender":{"title":"庁舎ネットワーク更新","value":{"amount":15000000,"currency":"JPY"}}}]}"#.as_bytes();
        assert!(is_open_data(ocds));
        assert!(to_markdown(ocds).unwrap().contains("ocds-213czf-0001"));
    }
}
