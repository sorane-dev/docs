// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Batch consolidation of multiple `.xlsx` / `.csv` files collected from
//! departments or municipalities:
//! 1. Table-append mode (`consolidate_tables`): vertically stack matching tables
//!    with a `_source_file` provenance column.
//! 2. Fixed-form cell-extraction mode (`consolidate_form_cells`): extract
//!    specific A1 cell coordinates from each `.xlsx` form into one summary table.

use std::collections::BTreeMap;

use ibis_doc_model::CellValue;
use ibis_doc_model::sheet::Sheet;
use ibis_doc_model::sheet_calc::sheet_of_slide;
use ibis_ooxml::zip::{EntryMeta, Writer};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConsolidateInput {
    pub name: String,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConsolidateReport {
    pub files_processed: usize,
    pub total_rows: usize,
    pub headers: Vec<String>,
    pub warnings: Vec<String>,
}

/// Parse an A1 cell reference (e.g. `"C4"`, `"AA12"`) into 0-based `(row, col)`.
pub fn parse_a1(a1: &str) -> Result<(u32, u32), String> {
    let s = a1.trim();
    let split = s
        .find(|c: char| c.is_ascii_digit())
        .ok_or_else(|| format!("invalid A1 reference: '{a1}'"))?;
    let (col_str, row_str) = s.split_at(split);
    if col_str.is_empty() || row_str.is_empty() {
        return Err(format!("invalid A1 reference: '{a1}'"));
    }
    let mut col: u32 = 0;
    for b in col_str.bytes() {
        if !b.is_ascii_alphabetic() {
            return Err(format!("invalid column in A1 reference: '{a1}'"));
        }
        col = col
            .checked_mul(26)
            .and_then(|v| v.checked_add((b.to_ascii_uppercase() - b'A') as u32 + 1))
            .ok_or_else(|| format!("column overflow in '{a1}'"))?;
    }
    let row: u32 = row_str
        .parse::<u32>()
        .map_err(|_| format!("invalid row in A1 reference: '{a1}'"))?;
    if row == 0 {
        return Err(format!("row must be >= 1 in '{a1}'"));
    }
    Ok((row - 1, col - 1))
}

fn col_name(mut col: u32) -> String {
    let mut out = Vec::new();
    loop {
        out.push((b'A' + (col % 26) as u8) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    out.into_iter().rev().collect()
}

fn cell_to_string(sheet: &Sheet, row: u32, col: u32) -> String {
    match sheet.cell(row, col).map(|c| &c.value) {
        Some(CellValue::Text(s)) => s.clone(),
        Some(CellValue::Number(n)) => {
            if n.fract() == 0.0 && n.abs() < 1e15 {
                format!("{}", *n as i64)
            } else {
                n.to_string()
            }
        }
        Some(CellValue::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn find_sheet_in_xlsx<'a>(
    pres: &'a ibis_doc_model::Presentation,
    sheet_name: Option<&str>,
) -> Option<&'a Sheet> {
    for slide in &pres.slides {
        if let Some(sheet) = sheet_of_slide(slide) {
            if let Some(target) = sheet_name {
                if slide.name.as_deref() == Some(target) {
                    return Some(sheet);
                }
            } else {
                return Some(sheet);
            }
        }
    }
    None
}

/// Consolidate multiple `.xlsx` or `.csv` files by stacking their table rows.
pub fn consolidate_tables(
    inputs: &[ConsolidateInput],
    sheet_name: Option<&str>,
    header_row_1based: u32,
    include_source_col: bool,
) -> Result<(Vec<Vec<String>>, ConsolidateReport), String> {
    if inputs.is_empty() {
        return Err("consolidate_tables requires at least one input file".to_string());
    }
    let header_row = header_row_1based.saturating_sub(1);
    let mut unified_headers: Vec<String> = Vec::new();
    let mut rows_out: Vec<Vec<String>> = Vec::new();
    let mut report = ConsolidateReport::default();

    for input in inputs {
        let lower = input.name.to_ascii_lowercase();
        let (file_headers, data_rows): (Vec<String>, Vec<Vec<String>>) = if lower.ends_with(".csv") {
            let recs = crate::mail_merge::read_merge_records_csv(&input.bytes)?;
            let mut hdrs: Vec<String> = Vec::new();
            if let Some(first) = recs.first() {
                hdrs = first.keys().cloned().collect();
            }
            let r = recs
                .into_iter()
                .map(|m| hdrs.iter().map(|h| m.get(h).cloned().unwrap_or_default()).collect())
                .collect();
            (hdrs, r)
        } else {
            let pres = match crate::read_xlsx(&input.bytes) {
                Ok(p) => p,
                Err(e) => {
                    report
                        .warnings
                        .push(format!("{}: failed to read xlsx ({e})", input.name));
                    continue;
                }
            };
            let Some(sheet) = find_sheet_in_xlsx(&pres, sheet_name) else {
                report
                    .warnings
                    .push(format!("{}: target worksheet not found", input.name));
                continue;
            };
            let max_row = sheet.cells.iter().map(|c| c.row).max().unwrap_or(0);
            let max_col = sheet.cells.iter().map(|c| c.column).max().unwrap_or(0);
            if max_row <= header_row {
                report
                    .warnings
                    .push(format!("{}: no data rows below header row", input.name));
                continue;
            }
            let hdrs: Vec<String> = (0..=max_col)
                .map(|c| cell_to_string(sheet, header_row, c).trim().to_string())
                .collect();
            let mut r_vec = Vec::new();
            for r in (header_row + 1)..=max_row {
                let row_vals: Vec<String> = (0..=max_col).map(|c| cell_to_string(sheet, r, c)).collect();
                if row_vals.iter().all(|v| v.trim().is_empty()) {
                    continue;
                }
                r_vec.push(row_vals);
            }
            (hdrs, r_vec)
        };

        if unified_headers.is_empty() {
            if include_source_col {
                unified_headers.push("_source_file".to_string());
            }
            for h in &file_headers {
                if !h.is_empty() {
                    unified_headers.push(h.clone());
                }
            }
        }

        // Map file_headers -> unified_headers indices
        let col_map: BTreeMap<usize, usize> = file_headers
            .iter()
            .enumerate()
            .filter_map(|(src_i, h)| {
                unified_headers
                    .iter()
                    .position(|uh| uh == h)
                    .map(|dst_i| (src_i, dst_i))
            })
            .collect();

        for row in data_rows {
            let mut out_row = vec![String::new(); unified_headers.len()];
            if include_source_col {
                out_row[0] = input.name.clone();
            }
            for (src_i, val) in row.into_iter().enumerate() {
                if let Some(&dst_i) = col_map.get(&src_i) {
                    out_row[dst_i] = val;
                }
            }
            rows_out.push(out_row);
            report.total_rows += 1;
        }
        report.files_processed += 1;
    }

    report.headers = unified_headers.clone();
    let mut table = Vec::with_capacity(rows_out.len() + 1);
    table.push(unified_headers);
    table.extend(rows_out);
    Ok((table, report))
}

/// Consolidate fixed-form `.xlsx` files by extracting specified A1 cell
/// coordinates from each file into one summary row per file.
pub fn consolidate_form_cells(
    inputs: &[ConsolidateInput],
    sheet_name: Option<&str>,
    cell_mappings: &[(String, String)],
    include_source_col: bool,
) -> Result<(Vec<Vec<String>>, ConsolidateReport), String> {
    if inputs.is_empty() {
        return Err("consolidate_form_cells requires at least one input file".to_string());
    }
    if cell_mappings.is_empty() {
        return Err("cell_mappings must not be empty".to_string());
    }

    let mut coords = Vec::with_capacity(cell_mappings.len());
    let mut headers = Vec::new();
    if include_source_col {
        headers.push("_source_file".to_string());
    }
    for (label, a1) in cell_mappings {
        coords.push(parse_a1(a1)?);
        headers.push(label.clone());
    }

    let mut table = Vec::with_capacity(inputs.len() + 1);
    table.push(headers.clone());
    let mut report = ConsolidateReport {
        headers,
        ..Default::default()
    };

    for input in inputs {
        let pres = match crate::read_xlsx(&input.bytes) {
            Ok(p) => p,
            Err(e) => {
                report
                    .warnings
                    .push(format!("{}: failed to read xlsx ({e})", input.name));
                continue;
            }
        };
        let Some(sheet) = find_sheet_in_xlsx(&pres, sheet_name) else {
            report
                .warnings
                .push(format!("{}: target worksheet not found", input.name));
            continue;
        };

        let mut row = Vec::with_capacity(report.headers.len());
        if include_source_col {
            row.push(input.name.clone());
        }
        for &(r, c) in &coords {
            row.push(cell_to_string(sheet, r, c));
        }
        table.push(row);
        report.files_processed += 1;
        report.total_rows += 1;
    }

    Ok((table, report))
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Write a 2D string table as a clean, valid `.xlsx` workbook.
pub fn table_to_xlsx_bytes(table: &[Vec<String>], sheet_title: &str) -> Result<Vec<u8>, String> {
    use std::fmt::Write as _;

    let mut sheet_xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );
    for (r_idx, row) in table.iter().enumerate() {
        let r1 = r_idx + 1;
        let _ = write!(sheet_xml, r#"<row r="{r1}">"#);
        for (c_idx, val) in row.iter().enumerate() {
            let cell_ref = format!("{}{}", col_name(c_idx as u32), r1);
            if r_idx > 0
                && !val.is_empty()
                && !val.starts_with('0')
                && val.parse::<f64>().is_ok()
            {
                let _ = write!(sheet_xml, r#"<c r="{cell_ref}"><v>{val}</v></c>"#);
            } else {
                let _ = write!(
                    sheet_xml,
                    r#"<c r="{cell_ref}" t="inlineStr"><is><t>{}</t></is></c>"#,
                    xml_escape(val)
                );
            }
        }
        sheet_xml.push_str("</row>");
    }
    sheet_xml.push_str("</sheetData></worksheet>");

    let wb_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="{}" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
        xml_escape(sheet_title)
    );

    let mut w = Writer::new();
    w.add(
        "[Content_Types].xml",
        EntryMeta::new(),
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#,
    )
    .map_err(|e| e.to_string())?;
    w.add(
        "_rels/.rels",
        EntryMeta::new(),
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#,
    )
    .map_err(|e| e.to_string())?;
    w.add("xl/workbook.xml", EntryMeta::new(), wb_xml.as_bytes())
        .map_err(|e| e.to_string())?;
    w.add(
        "xl/_rels/workbook.xml.rels",
        EntryMeta::new(),
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#,
    )
    .map_err(|e| e.to_string())?;
    w.add("xl/worksheets/sheet1.xml", EntryMeta::new(), sheet_xml.as_bytes())
        .map_err(|e| e.to_string())?;

    w.finish().map_err(|e| e.to_string())
}

/// Write a 2D string table as UTF-8 BOM CSV bytes.
pub fn table_to_csv_bytes(table: &[Vec<String>]) -> Vec<u8> {
    let mut out = vec![0xEF, 0xBB, 0xBF];
    for row in table {
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            if cell.contains([',', '"', '\n', '\r']) {
                out.push(b'"');
                for b in cell.as_bytes() {
                    if *b == b'"' {
                        out.push(b'"');
                    }
                    out.push(*b);
                }
                out.push(b'"');
            } else {
                out.extend_from_slice(cell.as_bytes());
            }
        }
        out.extend_from_slice(b"\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consolidate_forms_and_tables_to_xlsx() {
        let f1 = table_to_xlsx_bytes(
            &[
                vec!["部署".into(), "総務課".into()],
                vec!["金額".into(), "12000".into()],
            ],
            "回答",
        )
        .unwrap();
        let f2 = table_to_xlsx_bytes(
            &[
                vec!["部署".into(), "福祉課".into()],
                vec!["金額".into(), "34000".into()],
            ],
            "回答",
        )
        .unwrap();

        let inputs = vec![
            ConsolidateInput {
                name: "soumu.xlsx".into(),
                bytes: f1,
            },
            ConsolidateInput {
                name: "fukushi.xlsx".into(),
                bytes: f2,
            },
        ];

        let (table, rep) = consolidate_form_cells(
            &inputs,
            None,
            &[("部署".into(), "B1".into()), ("金額".into(), "B2".into())],
            true,
        )
        .unwrap();
        assert_eq!(rep.files_processed, 2);
        assert_eq!(rep.total_rows, 2);
        assert_eq!(table[0], vec!["_source_file", "部署", "金額"]);
        assert_eq!(table[1], vec!["soumu.xlsx", "総務課", "12000"]);
        assert_eq!(table[2], vec!["fukushi.xlsx", "福祉課", "34000"]);

        let out_xlsx = table_to_xlsx_bytes(&table, "集計").unwrap();
        let pres = crate::read_xlsx(&out_xlsx).unwrap();
        assert_eq!(pres.slides.len(), 1);
    }
}
