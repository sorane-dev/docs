// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for statistical open data formats:
//! - SDMX-ML 2.0 / 2.1 / 3.0 (`GenericData`, `StructureSpecificData`, `CompactData`)
//! - SDMX-JSON (`dataSets` + `structure`)
//! - Japanese e-Stat API (`GET_STATS_DATA` XML and JSON)

use std::collections::BTreeMap;
use std::fmt::Write;

use roxmltree::{Document, Node};
use serde_json::Value;

use crate::format_util::{decode_text_auto, escape_md_cell};
use crate::{Error, Opened};

const MAX_OBS_ROWS: usize = 200;

fn looks_like_xml(data: &[u8]) -> bool {
    let head = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    head.iter()
        .copied()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| b == b'<')
}

fn looks_like_json(data: &[u8]) -> bool {
    let head = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    head.iter()
        .copied()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| b == b'{')
}

pub fn is_sdmx_or_estat_xml(data: &[u8]) -> bool {
    if data.is_empty() || !looks_like_xml(data) {
        return false;
    }
    let text = decode_text_auto(data);
    let head: String = text.chars().take(4096).collect();
    head.contains("www.sdmx.org/resources/sdmxml")
        || head.contains("<GET_STATS_DATA")
        || (head.contains("<STATISTICAL_DATA") && head.contains("<DATA_INF"))
}

pub fn is_sdmx_or_estat_json(data: &[u8]) -> bool {
    if data.is_empty() || !looks_like_json(data) {
        return false;
    }
    let Ok(val) = serde_json::from_slice::<Value>(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data))
    else {
        return false;
    };
    if val.get("GET_STATS_DATA").is_some() {
        return true;
    }
    // SDMX-JSON 1.0 / 2.0
    let has_ds = val.get("dataSets").is_some()
        || val.get("data").and_then(|d| d.get("dataSets")).is_some();
    let has_struct = val.get("structure").is_some()
        || val
            .get("data")
            .and_then(|d| d.get("structures"))
            .is_some();
    has_ds && has_struct
}

pub fn is_sdmx_or_estat(data: &[u8]) -> bool {
    is_sdmx_or_estat_xml(data) || is_sdmx_or_estat_json(data)
}

fn first_text(node: Node<'_, '_>, tag: &str) -> Option<String> {
    node.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == tag)
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_estat_xml(doc: &Document<'_>) -> Result<String, Error> {
    let root = doc.root_element();
    let stat_name = first_text(root, "STAT_NAME").unwrap_or_else(|| "e-Stat 統計データ".to_string());
    let title = first_text(root, "TITLE").unwrap_or_else(|| "-".to_string());
    let gov_org = first_text(root, "GOV_ORG").unwrap_or_else(|| "-".to_string());
    let survey_date = first_text(root, "SURVEY_DATE").unwrap_or_else(|| "-".to_string());
    let total_num = first_text(root, "TOTAL_NUMBER").unwrap_or_else(|| "-".to_string());

    // Build code lookup: class_id -> (code -> name)
    let mut class_names: BTreeMap<String, String> = BTreeMap::new();
    let mut code_map: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for class_obj in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "CLASS_OBJ")
    {
        if let Some(cid) = class_obj.attribute("id") {
            let cname = class_obj.attribute("name").unwrap_or(cid);
            class_names.insert(cid.to_string(), cname.to_string());
            let map = code_map.entry(cid.to_string()).or_default();
            for cls in class_obj
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "CLASS")
            {
                if let (Some(code), Some(name)) = (cls.attribute("code"), cls.attribute("name")) {
                    map.insert(code.to_string(), name.to_string());
                }
            }
        }
    }

    let mut md = String::new();
    let _ = writeln!(md, "# {stat_name} (e-Stat XML)\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| 統計表題 | {} |", escape_md_cell(&title));
    let _ = writeln!(md, "| 作成機関 | {} |", escape_md_cell(&gov_org));
    let _ = writeln!(md, "| 調査年月 | `{}` |", escape_md_cell(&survey_date));
    let _ = writeln!(md, "| 総件数 | `{}` |", escape_md_cell(&total_num));

    let values: Vec<_> = root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "VALUE")
        .take(MAX_OBS_ROWS)
        .collect();
    if !values.is_empty() {
        md.push_str("\n## 観測データ (先頭抜粋)\n\n| 分類キー | 値 | 単位 |\n| --- | ---: | --- |\n");
        for v in values {
            let mut dims = Vec::new();
            for attr in v.attributes() {
                let aname = attr.name();
                if aname == "unit" {
                    continue;
                }
                let label = code_map
                    .get(aname)
                    .and_then(|m| m.get(attr.value()))
                    .map(String::as_str)
                    .unwrap_or(attr.value());
                let cname = class_names
                    .get(aname)
                    .map(String::as_str)
                    .unwrap_or(aname);
                dims.push(format!("{cname}:{label}"));
            }
            let unit = v.attribute("unit").unwrap_or("-");
            let val = v.text().map(str::trim).unwrap_or("-");
            let _ = writeln!(
                md,
                "| {} | {} | {} |",
                escape_md_cell(&dims.join(" / ")),
                escape_md_cell(val),
                escape_md_cell(unit)
            );
        }
    }
    Ok(md)
}

fn parse_sdmx_xml(doc: &Document<'_>) -> Result<String, Error> {
    let root = doc.root_element();
    let root_name = root.tag_name().name();
    let msg_id = first_text(root, "ID").unwrap_or_else(|| "-".to_string());
    let sender = root
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "Sender")
        .and_then(|n| n.attribute("id").map(str::to_string))
        .unwrap_or_else(|| "-".to_string());
    let prepared = first_text(root, "Prepared").unwrap_or_else(|| "-".to_string());

    let mut rows: Vec<(String, String, String)> = Vec::new();
    for series in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "Series")
    {
        let mut series_dims = Vec::new();
        for attr in series.attributes() {
            series_dims.push(format!("{}={}", attr.name(), attr.value()));
        }
        for val_node in series
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "Value")
        {
            if let (Some(id), Some(val)) = (val_node.attribute("id"), val_node.attribute("value")) {
                series_dims.push(format!("{id}={val}"));
            }
        }
        let series_key = series_dims.join(", ");

        for obs in series
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "Obs")
        {
            let period = obs
                .attribute("TIME_PERIOD")
                .map(str::to_string)
                .or_else(|| {
                    obs.descendants()
                        .find(|n| n.is_element() && n.tag_name().name() == "ObsDimension")
                        .and_then(|n| n.attribute("value").map(str::to_string))
                })
                .unwrap_or_else(|| "-".to_string());
            let value = obs
                .attribute("OBS_VALUE")
                .map(str::to_string)
                .or_else(|| {
                    obs.descendants()
                        .find(|n| n.is_element() && n.tag_name().name() == "ObsValue")
                        .and_then(|n| n.attribute("value").map(str::to_string))
                })
                .unwrap_or_else(|| "-".to_string());
            rows.push((series_key.clone(), period, value));
            if rows.len() >= MAX_OBS_ROWS {
                break;
            }
        }
        if rows.len() >= MAX_OBS_ROWS {
            break;
        }
    }

    let mut md = String::new();
    let _ = writeln!(md, "# SDMX-ML 統計データ (`{root_name}`)\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| メッセージ ID | `{}` |", escape_md_cell(&msg_id));
    let _ = writeln!(md, "| 送信機関 (Sender) | `{}` |", escape_md_cell(&sender));
    let _ = writeln!(md, "| 作成日時 (Prepared) | `{}` |", escape_md_cell(&prepared));
    let _ = writeln!(md, "| 抽出観測値数 | {} 件 |", rows.len());

    if !rows.is_empty() {
        md.push_str("\n## 観測系列 (先頭抜粋)\n\n| 系列キー | 時点 (TIME_PERIOD) | 値 (OBS_VALUE) |\n| --- | --- | ---: |\n");
        for (k, p, v) in rows {
            let _ = writeln!(
                md,
                "| `{}` | `{}` | {} |",
                escape_md_cell(&k),
                escape_md_cell(&p),
                escape_md_cell(&v)
            );
        }
    }
    Ok(md)
}

fn parse_estat_json(val: &Value) -> Result<String, Error> {
    let root = val
        .get("GET_STATS_DATA")
        .ok_or_else(|| Error::new("Missing GET_STATS_DATA"))?;
    let stat_data = root.get("STATISTICAL_DATA").unwrap_or(root);
    let table_inf = stat_data.get("TABLE_INF");
    let stat_name = table_inf
        .and_then(|t| t.get("STAT_NAME"))
        .and_then(|s| s.get("$").or(Some(s)))
        .and_then(|s| s.as_str())
        .unwrap_or("e-Stat 統計データ");
    let title = table_inf
        .and_then(|t| t.get("TITLE"))
        .and_then(|s| s.get("$").or(Some(s)))
        .and_then(|s| s.as_str())
        .unwrap_or("-");
    let values = stat_data
        .get("DATA_INF")
        .and_then(|d| d.get("VALUE"))
        .and_then(|v| v.as_array());

    let mut md = String::new();
    let _ = writeln!(md, "# {stat_name} (e-Stat JSON)\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| 統計表題 | {} |", escape_md_cell(title));
    if let Some(arr) = values {
        let _ = writeln!(md, "| 取得件数 | {} 件 |", arr.len());
        md.push_str("\n## 観測データ (先頭抜粋)\n\n| 属性 | 値 | 単位 |\n| --- | ---: | --- |\n");
        for item in arr.iter().take(MAX_OBS_ROWS) {
            let val_str = item.get("$").and_then(|v| v.as_str()).unwrap_or("-");
            let unit = item.get("@unit").and_then(|v| v.as_str()).unwrap_or("-");
            let dims: Vec<String> = item
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(k, _)| k.starts_with('@') && k.as_str() != "@unit")
                .map(|(k, v)| format!("{}:{}", k.trim_start_matches('@'), v.as_str().unwrap_or("")))
                .collect();
            let _ = writeln!(
                md,
                "| {} | {} | {} |",
                escape_md_cell(&dims.join(" / ")),
                escape_md_cell(val_str),
                escape_md_cell(unit)
            );
        }
    }
    Ok(md)
}

fn parse_sdmx_json(val: &Value) -> Result<String, Error> {
    let structure = val
        .get("structure")
        .or_else(|| val.get("data").and_then(|d| d.get("structures")).and_then(|s| s.get(0)));
    let name = structure
        .and_then(|s| s.get("name"))
        .and_then(|n| n.as_str())
        .unwrap_or("SDMX-JSON 統計データ");
    let datasets = val
        .get("dataSets")
        .or_else(|| val.get("data").and_then(|d| d.get("dataSets")))
        .and_then(|d| d.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut md = String::new();
    let _ = writeln!(md, "# {name} (SDMX-JSON)\n");
    let _ = writeln!(md, "| 項目 | 値 |\n| --- | --- |\n| データセット数 | {} |", datasets.len());
    if let Some(dims) = structure
        .and_then(|s| s.get("dimensions"))
        .and_then(|d| d.get("observation"))
        .and_then(|o| o.as_array())
    {
        md.push_str("\n## ディメンション定義\n\n| ID | 名称 | 値の数 |\n| --- | --- | ---: |\n");
        for d in dims {
            let id = d.get("id").and_then(|v| v.as_str()).unwrap_or("-");
            let dname = d.get("name").and_then(|v| v.as_str()).unwrap_or("-");
            let cnt = d
                .get("values")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            let _ = writeln!(md, "| `{}` | {} | {} |", escape_md_cell(id), escape_md_cell(dname), cnt);
        }
    }
    Ok(md)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    if is_sdmx_or_estat_xml(data) {
        let text = decode_text_auto(data);
        let text = text.trim_start_matches('\u{FEFF}');
        let doc = Document::parse(text)
            .map_err(|e| Error::new(format!("Invalid SDMX / e-Stat XML: {e}")))?;
        let root_name = doc.root_element().tag_name().name();
        if matches!(root_name, "GET_STATS_DATA" | "STATISTICAL_DATA") {
            parse_estat_xml(&doc)
        } else {
            parse_sdmx_xml(&doc)
        }
    } else if is_sdmx_or_estat_json(data) {
        let val: Value = serde_json::from_slice(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data))
            .map_err(|e| Error::new(format!("Invalid SDMX / e-Stat JSON: {e}")))?;
        if val.get("GET_STATS_DATA").is_some() {
            parse_estat_json(&val)
        } else {
            parse_sdmx_json(&val)
        }
    } else {
        Err(Error::new("Not an SDMX or e-Stat document"))
    }
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

fn text_cell(s: &str) -> ibis_doc_model::CellValue {
    ibis_doc_model::CellValue::Text(s.to_string().into())
}

fn num_or_text(s: &str) -> ibis_doc_model::CellValue {
    s.trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(ibis_doc_model::CellValue::Number)
        .unwrap_or_else(|| text_cell(s))
}

/// Open an SDMX-ML, SDMX-JSON, or e-Stat XML/JSON dataset as an editable workbook.
pub fn open_workbook(data: &[u8]) -> Result<Opened, Error> {
    if is_sdmx_or_estat_xml(data) {
        let text = decode_text_auto(data);
        let doc = Document::parse(text.trim_start_matches('\u{FEFF}'))
            .map_err(|e| Error::new(format!("Invalid SDMX / e-Stat XML: {e}")))?;
        let root = doc.root_element();
        if matches!(root.tag_name().name(), "GET_STATS_DATA" | "STATISTICAL_DATA") {
            let mut rows = vec![vec![
                text_cell("分類キー"),
                text_cell("値"),
                text_cell("単位"),
            ]];
            for v in root
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "VALUE")
                .take(10_000)
            {
                let dims: Vec<String> = v
                    .attributes()
                    .filter(|a| a.name() != "unit")
                    .map(|a| format!("{}:{}", a.name(), a.value()))
                    .collect();
                let unit = v.attribute("unit").unwrap_or("");
                let val = v.text().map(str::trim).unwrap_or("");
                rows.push(vec![
                    text_cell(&dims.join(" / ")),
                    num_or_text(val),
                    text_cell(unit),
                ]);
            }
            return crate::workbook_assembly::assemble(|tpl| {
                Ok(vec![(
                    "e-Stat".to_string(),
                    crate::workbook_assembly::table_sheet(tpl, rows)?,
                )])
            });
        }
        let mut rows = vec![vec![
            text_cell("系列キー"),
            text_cell("時点"),
            text_cell("値"),
        ]];
        for series in root
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "Series")
        {
            let mut dims = Vec::new();
            for attr in series.attributes() {
                dims.push(format!("{}={}", attr.name(), attr.value()));
            }
            for vn in series
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "Value")
            {
                if let (Some(id), Some(val)) = (vn.attribute("id"), vn.attribute("value")) {
                    dims.push(format!("{id}={val}"));
                }
            }
            let key = dims.join(", ");
            for obs in series
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "Obs")
            {
                let period = obs
                    .attribute("TIME_PERIOD")
                    .map(str::to_string)
                    .or_else(|| {
                        obs.descendants()
                            .find(|n| n.is_element() && n.tag_name().name() == "ObsDimension")
                            .and_then(|n| n.attribute("value").map(str::to_string))
                    })
                    .unwrap_or_default();
                let val = obs
                    .attribute("OBS_VALUE")
                    .map(str::to_string)
                    .or_else(|| {
                        obs.descendants()
                            .find(|n| n.is_element() && n.tag_name().name() == "ObsValue")
                            .and_then(|n| n.attribute("value").map(str::to_string))
                    })
                    .unwrap_or_default();
                rows.push(vec![text_cell(&key), text_cell(&period), num_or_text(&val)]);
                if rows.len() > 10_000 {
                    break;
                }
            }
            if rows.len() > 10_000 {
                break;
            }
        }
        return crate::workbook_assembly::assemble(|tpl| {
            Ok(vec![(
                "SDMX".to_string(),
                crate::workbook_assembly::table_sheet(tpl, rows)?,
            )])
        });
    }
    if is_sdmx_or_estat_json(data) {
        let val: Value = serde_json::from_slice(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data))
            .map_err(|e| Error::new(format!("Invalid SDMX / e-Stat JSON: {e}")))?;
        let mut rows = vec![vec![
            text_cell("属性"),
            text_cell("値"),
            text_cell("単位"),
        ]];
        if let Some(arr) = val
            .get("GET_STATS_DATA")
            .and_then(|g| g.get("STATISTICAL_DATA"))
            .and_then(|s| s.get("DATA_INF"))
            .and_then(|d| d.get("VALUE"))
            .and_then(|v| v.as_array())
        {
            for item in arr.iter().take(10_000) {
                let val_str = item.get("$").and_then(|v| v.as_str()).unwrap_or("");
                let unit = item.get("@unit").and_then(|v| v.as_str()).unwrap_or("");
                let dims: Vec<String> = item
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(k, _)| k.starts_with('@') && k.as_str() != "@unit")
                    .map(|(k, v)| format!("{}:{}", k.trim_start_matches('@'), v.as_str().unwrap_or("")))
                    .collect();
                rows.push(vec![
                    text_cell(&dims.join(" / ")),
                    num_or_text(val_str),
                    text_cell(unit),
                ]);
            }
        }
        return crate::workbook_assembly::assemble(|tpl| {
            Ok(vec![(
                "SDMX_eStat".to_string(),
                crate::workbook_assembly::table_sheet(tpl, rows)?,
            )])
        });
    }
    Err(Error::new("Not an SDMX or e-Stat document"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sdmx_ml_2_1_generic_data() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<message:GenericData xmlns:message="http://www.sdmx.org/resources/sdmxml/schemas/v2_1/message" xmlns:generic="http://www.sdmx.org/resources/sdmxml/schemas/v2_1/data/generic">
  <message:Header>
    <message:ID>MSG-2026-01</message:ID>
    <message:Prepared>2026-12-01T00:00:00Z</message:Prepared>
    <message:Sender id="STAT-JP"/>
  </message:Header>
  <message:DataSet>
    <generic:Series>
      <generic:SeriesKey><generic:Value id="FREQ" value="A"/><generic:Value id="REF_AREA" value="JP"/></generic:SeriesKey>
      <generic:Obs><generic:ObsDimension value="2024"/><generic:ObsValue value="123800"/></generic:Obs>
      <generic:Obs><generic:ObsDimension value="2025"/><generic:ObsValue value="123300"/></generic:Obs>
    </generic:Series>
  </message:DataSet>
</message:GenericData>"#
        .as_bytes();
        assert!(is_sdmx_or_estat(xml));
        let md = to_markdown(xml).unwrap();
        assert!(md.contains("MSG-2026-01"));
        assert!(md.contains("STAT-JP"));
        assert!(md.contains("FREQ=A, REF_AREA=JP"));
        assert!(md.contains("123800"));
    }

    #[test]
    fn parses_estat_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<GET_STATS_DATA>
  <STATISTICAL_DATA>
    <TABLE_INF>
      <STAT_NAME>人口推計</STAT_NAME>
      <TITLE>年齢（5歳階級）、男女別人口</TITLE>
      <GOV_ORG>総務省</GOV_ORG>
      <SURVEY_DATE>202510</SURVEY_DATE>
      <TOTAL_NUMBER>1</TOTAL_NUMBER>
    </TABLE_INF>
    <CLASS_INF>
      <CLASS_OBJ id="area" name="地域">
        <CLASS code="00000" name="全国"/>
      </CLASS_OBJ>
    </CLASS_INF>
    <DATA_INF>
      <VALUE area="00000" unit="千人">123300</VALUE>
    </DATA_INF>
  </STATISTICAL_DATA>
</GET_STATS_DATA>"#
        .as_bytes();
        assert!(is_sdmx_or_estat(xml));
        let md = to_markdown(xml).unwrap();
        assert!(md.contains("人口推計"));
        assert!(md.contains("地域:全国"));
        assert!(md.contains("123300"));
    }
}
