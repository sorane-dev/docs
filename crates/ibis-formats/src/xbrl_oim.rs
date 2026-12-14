// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for XBRL Open Information Model (OIM):
//! - XBRL-JSON (`https://xbrl.org/2021/xbrl-json`)
//! - XBRL-CSV (`https://xbrl.org/2021/xbrl-csv` metadata JSON & ZIP packages)

use std::fmt::Write;

use serde_json::Value;

use crate::format_util::{escape_md_cell, looks_like_json};
use crate::zip::Archive;
use crate::{Error, Opened};

const MAX_OIM_JSON_BYTES: usize = 32 * 1024 * 1024;
const MAX_OIM_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;
const MAX_FACTS: usize = 500;

fn parse_oim_json(data: &[u8]) -> Option<Value> {
    if data.is_empty() || data.len() > MAX_OIM_JSON_BYTES || !looks_like_json(data) {
        return None;
    }
    let slice = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let val: Value = serde_json::from_slice(slice).ok()?;
    let doc_type = val
        .get("documentInfo")
        .and_then(|d| d.get("documentType"))
        .and_then(Value::as_str)?;
    if doc_type.contains("xbrl-json") || doc_type.contains("xbrl-csv") {
        Some(val)
    } else {
        None
    }
}

/// Returns `true` if `data` is an XBRL-JSON or XBRL-CSV metadata JSON document.
pub fn is_xbrl_oim_json(data: &[u8]) -> bool {
    parse_oim_json(data).is_some()
}

/// Returns `true` if `data` is a ZIP archive containing an XBRL-CSV metadata JSON.
pub fn is_xbrl_oim_zip(data: &[u8]) -> bool {
    if !data.starts_with(b"PK\x03\x04") || data.len() > MAX_OIM_ARCHIVE_BYTES {
        return false;
    }
    let Ok(archive) = Archive::new(data) else {
        return false;
    };
    for name in archive.names().into_iter().take(256) {
        if name.to_ascii_lowercase().ends_with(".json")
            && let Ok(Some(bytes)) = archive.read(&name)
            && is_xbrl_oim_json(&bytes)
        {
            return true;
        }
    }
    false
}

pub fn is_xbrl_oim(data: &[u8]) -> bool {
    is_xbrl_oim_json(data) || is_xbrl_oim_zip(data)
}

struct OimFactRow {
    id: String,
    concept: String,
    entity: String,
    period: String,
    unit: String,
    value: String,
}

fn extract_oim_facts(val: &Value) -> Vec<OimFactRow> {
    let mut rows = Vec::new();
    let Some(facts) = val.get("facts").and_then(Value::as_object) else {
        return rows;
    };
    for (fid, fobj) in facts.iter().take(MAX_FACTS) {
        let dims = fobj.get("dimensions");
        let concept = dims
            .and_then(|d| d.get("concept"))
            .and_then(Value::as_str)
            .unwrap_or("-");
        let entity = dims
            .and_then(|d| d.get("entity"))
            .and_then(Value::as_str)
            .unwrap_or("-");
        let period = dims
            .and_then(|d| d.get("period"))
            .and_then(Value::as_str)
            .unwrap_or("-");
        let unit = dims
            .and_then(|d| d.get("unit"))
            .and_then(Value::as_str)
            .unwrap_or("-");
        let value = match fobj.get("value") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            Some(Value::Null) | None => "nil".to_string(),
            Some(other) => other.to_string(),
        };
        rows.push(OimFactRow {
            id: fid.clone(),
            concept: concept.to_string(),
            entity: entity.to_string(),
            period: period.to_string(),
            unit: unit.to_string(),
            value,
        });
    }
    rows
}

fn render_oim_json_md(val: &Value, csv_tables: &[(String, Vec<Vec<String>>)]) -> String {
    let doc_info = val.get("documentInfo");
    let doc_type = doc_info
        .and_then(|d| d.get("documentType"))
        .and_then(Value::as_str)
        .unwrap_or("-");
    let ns_count = doc_info
        .and_then(|d| d.get("namespaces"))
        .and_then(Value::as_object)
        .map_or(0, |m| m.len());
    let tax_count = doc_info
        .and_then(|d| d.get("taxonomy"))
        .and_then(Value::as_array)
        .map_or(0, |a| a.len());

    let title = if doc_type.contains("xbrl-csv") {
        "XBRL-CSV (OIM)"
    } else {
        "XBRL-JSON (OIM)"
    };
    let mut md = format!("# {title} レポート\n\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| documentType | `{}` |", escape_md_cell(doc_type));
    let _ = writeln!(md, "| 名前空間数 | {ns_count} |");
    let _ = writeln!(md, "| タクソノミ参照数 | {tax_count} |");

    let facts = extract_oim_facts(val);
    if !facts.is_empty() {
        md.push_str("\n## ファクト一覧\n\n| Fact ID | Concept | Entity | Period | Unit | Value |\n| --- | --- | --- | --- | --- | ---: |\n");
        for f in facts.iter().take(200) {
            let _ = writeln!(
                md,
                "| `{}` | `{}` | `{}` | {} | `{}` | {} |",
                escape_md_cell(&f.id),
                escape_md_cell(&f.concept),
                escape_md_cell(&f.entity),
                escape_md_cell(&f.period),
                escape_md_cell(&f.unit),
                escape_md_cell(&f.value),
            );
        }
    }

    if let Some(tables) = val.get("tables").and_then(Value::as_object) {
        md.push_str("\n## XBRL-CSV テーブル定義\n\n| テーブル名 | URL |\n| --- | --- |\n");
        for (tname, tobj) in tables.iter().take(64) {
            let url = tobj.get("url").and_then(Value::as_str).unwrap_or("-");
            let _ = writeln!(md, "| `{}` | `{}` |", escape_md_cell(tname), escape_md_cell(url));
        }
    }

    for (tname, rows) in csv_tables {
        if rows.is_empty() {
            continue;
        }
        let _ = writeln!(md, "\n## CSV テーブル: `{}` ({}行)\n", escape_md_cell(tname), rows.len().saturating_sub(1));
        if let Some(headers) = rows.first() {
            md.push('|');
            for h in headers {
                let _ = write!(md, " {} |", escape_md_cell(h));
            }
            md.push_str("\n|");
            for _ in headers {
                md.push_str(" --- |");
            }
            md.push('\n');
            for row in rows.iter().skip(1).take(50) {
                md.push('|');
                for cell in row {
                    let _ = write!(md, " {} |", escape_md_cell(cell));
                }
                md.push('\n');
            }
        }
    }
    md
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' && cur.is_empty() {
            in_quotes = true;
        } else if c == ',' {
            fields.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    fields.push(cur);
    fields
}

fn parse_csv_rows(bytes: &[u8]) -> Vec<Vec<String>> {
    let text = crate::format_util::decode_text_auto(bytes);
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .take(1_000)
        .map(parse_csv_line)
        .collect()
}

fn load_oim_package(data: &[u8]) -> Result<(Value, Vec<(String, Vec<Vec<String>>)>), Error> {
    if let Some(val) = parse_oim_json(data) {
        return Ok((val, Vec::new()));
    }
    if data.starts_with(b"PK\x03\x04") {
        let archive = Archive::new(data)?;
        let mut meta_val = None;
        let mut names = archive.names();
        names.sort();
        for name in &names {
            if name.to_ascii_lowercase().ends_with(".json")
                && let Ok(Some(bytes)) = archive.read(name)
                && let Some(val) = parse_oim_json(&bytes)
            {
                meta_val = Some(val);
                break;
            }
        }
        let val = meta_val.ok_or_else(|| Error::new("ZIP does not contain XBRL-CSV metadata JSON"))?;
        let mut csv_tables = Vec::new();
        for name in names.into_iter().take(64) {
            if name.to_ascii_lowercase().ends_with(".csv")
                && let Ok(Some(bytes)) = archive.read(&name)
            {
                let rows = parse_csv_rows(&bytes);
                if !rows.is_empty() {
                    csv_tables.push((name, rows));
                }
            }
        }
        return Ok((val, csv_tables));
    }
    Err(Error::new("Not an XBRL-JSON or XBRL-CSV (OIM) document"))
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let (val, csv_tables) = load_oim_package(data)?;
    Ok(render_oim_json_md(&val, &csv_tables))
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

/// Open an XBRL-JSON or XBRL-CSV (OIM) package as an editable XLSX workbook.
pub fn open_workbook(data: &[u8]) -> Result<Opened, Error> {
    let (val, csv_tables) = load_oim_package(data)?;
    let doc_type = val
        .get("documentInfo")
        .and_then(|d| d.get("documentType"))
        .and_then(Value::as_str)
        .unwrap_or("-");
    let facts = extract_oim_facts(&val);

    crate::workbook_assembly::assemble(|tpl| {
        let mut sheets = Vec::new();
        let info_rows = vec![
            vec![text_cell("項目"), text_cell("値")],
            vec![text_cell("documentType"), text_cell(doc_type)],
            vec![
                text_cell("ファクト数"),
                ibis_doc_model::CellValue::Number(facts.len() as f64),
            ],
            vec![
                text_cell("CSVテーブル数"),
                ibis_doc_model::CellValue::Number(csv_tables.len() as f64),
            ],
        ];
        sheets.push((
            "概要".to_string(),
            crate::workbook_assembly::table_sheet(tpl, info_rows)?,
        ));

        if !facts.is_empty() {
            let mut fact_rows = vec![vec![
                text_cell("Fact ID"),
                text_cell("Concept"),
                text_cell("Entity"),
                text_cell("Period"),
                text_cell("Unit"),
                text_cell("Value"),
            ]];
            for f in &facts {
                fact_rows.push(vec![
                    text_cell(&f.id),
                    text_cell(&f.concept),
                    text_cell(&f.entity),
                    text_cell(&f.period),
                    text_cell(&f.unit),
                    num_or_text(&f.value),
                ]);
            }
            sheets.push((
                "ファクト一覧".to_string(),
                crate::workbook_assembly::table_sheet(tpl, fact_rows)?,
            ));
        }

        for (tname, rows) in &csv_tables {
            let cell_rows: Vec<Vec<ibis_doc_model::CellValue>> = rows
                .iter()
                .enumerate()
                .map(|(idx, r)| {
                    r.iter()
                        .map(|c| if idx == 0 { text_cell(c) } else { num_or_text(c) })
                        .collect()
                })
                .collect();
            let base = tname.rsplit('/').next().unwrap_or(tname);
            let sheet_name: String = base.chars().take(31).collect();
            sheets.push((
                sheet_name,
                crate::workbook_assembly::table_sheet(tpl, cell_rows)?,
            ));
        }
        Ok(sheets)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xbrl_json_and_xbrl_csv_zip() {
        let xbrl_json = br#"{
          "documentInfo": {
            "documentType": "https://xbrl.org/2021/xbrl-json",
            "namespaces": { "eg": "http://example.com/xbrl" },
            "taxonomy": ["http://example.com/tax.xsd"]
          },
          "facts": {
            "f1": {
              "value": 1250000,
              "dimensions": {
                "concept": "eg:Revenue",
                "entity": "eg:ACME",
                "period": "2026-01-01T00:00:00/2026-12-31T00:00:00",
                "unit": "iso4217:JPY"
              }
            }
          }
        }"#;
        assert!(is_xbrl_oim(xbrl_json));
        let md = to_markdown(xbrl_json).unwrap();
        assert!(md.contains("XBRL-JSON (OIM)"));
        assert!(md.contains("eg:Revenue"));
        assert!(md.contains("1250000"));
        let wb = open_workbook(xbrl_json).unwrap();
        assert_eq!(wb.presentation.slides.len(), 2);

        let meta = br#"{
          "documentInfo": { "documentType": "https://xbrl.org/2021/xbrl-csv" },
          "tables": { "sales": { "url": "sales.csv" } }
        }"#;
        let csv_bytes = b"entity,period,amount\nACME,2026,1250000\n";
        let mut zw = ibis_ooxml::zip::Writer::new();
        zw.add("report.json", ibis_ooxml::zip::EntryMeta::new(), meta)
            .unwrap();
        zw.add("sales.csv", ibis_ooxml::zip::EntryMeta::new(), csv_bytes)
            .unwrap();
        let zip_buf = zw.finish().unwrap();
        assert!(is_xbrl_oim_zip(&zip_buf));
        let zmd = to_markdown(&zip_buf).unwrap();
        assert!(zmd.contains("XBRL-CSV (OIM)"));
        assert!(zmd.contains("sales.csv"));
        let zwb = open_workbook(&zip_buf).unwrap();
        assert_eq!(zwb.presentation.slides.len(), 2);
    }
}
