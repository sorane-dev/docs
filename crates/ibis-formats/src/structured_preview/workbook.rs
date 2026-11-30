// SPDX-License-Identifier: AGPL-3.0-only
//! Convert a [`super::Preview`] into an editable XLSX [`crate::Opened`] workbook.

use std::collections::HashSet;

use ibis_doc_model::{
    AutoFilter, CellRange, CellStyle, CellValue,
    sheet::{CellKind, SheetCell},
};

use super::{Preview, PreviewBlock, TableCellValue, ValueKind};

const MAX_XLSX_ROWS: usize = 1_048_576;
const MAX_XLSX_COLS: usize = 16_384;
const MAX_CELL_UTF16: usize = 32_767;
const MAX_SHEET_NAME_CHARS: usize = 31;
/// The most cells (columns × data rows) a JSON or XML export writes. Every row is written out to the last used column, so a
/// sheet with one cell far to the right and many rows (a few kilobytes of xlsx) would otherwise make gigabytes of output.
const MAX_EXPORT_CELLS: usize = 10_000_000;

struct PreparedSheet {
    name: String,
    headers: Vec<String>,
    rows: Vec<Vec<TableCellValue>>,
}

/// Convert supported structured file bytes into an editable spreadsheet workbook.
///
/// Returns `Ok(None)` when the extension is unsupported or the parsed preview
/// contains neither tables nor fields.
pub fn open_as_workbook(extension: &str, bytes: &[u8]) -> Result<Option<crate::Opened>, String> {
    if !super::supports_extension(extension) {
        return Ok(None);
    }
    let preview = super::read(extension, bytes)?;
    preview_to_workbook(&preview)
}

/// Convert a parsed [`Preview`] into an editable spreadsheet workbook.
pub fn preview_to_workbook(preview: &Preview) -> Result<Option<crate::Opened>, String> {
    let sheets = collect_sheets(preview);
    if sheets.is_empty() {
        return Ok(None);
    }
    let opened = assemble_workbook(sheets)?;
    let xlsx_bytes = opened
        .source
        .save(&opened.presentation, crate::SaveOptions::default())
        .map_err(|e| e.to_string())?;
    crate::open(xlsx_bytes)
        .map(Some)
        .map_err(|e| e.to_string())
}

fn collect_sheets(preview: &Preview) -> Vec<PreparedSheet> {
    let mut used_names = HashSet::new();
    let mut prepared = Vec::new();
    let mut kv_rows: Vec<Vec<TableCellValue>> = Vec::new();
    let mut table_index = 0usize;

    for block in &preview.blocks {
        match block {
            PreviewBlock::Table {
                title,
                headers,
                rows,
                ..
            } => {
                if headers.is_empty() {
                    continue;
                }
                table_index += 1;
                let base_name = title
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| format!("Table {table_index}"));
                let name = unique_sheet_name(&base_name, &mut used_names);
                prepared.push(PreparedSheet {
                    name,
                    headers: headers.clone(),
                    rows: rows.clone(),
                });
            }
            PreviewBlock::KeyValue {
                key,
                path,
                value,
                kind,
                ..
            } => {
                kv_rows.push(vec![
                    TableCellValue {
                        text: key.clone(),
                        kind: ValueKind::String,
                    },
                    TableCellValue {
                        text: path.clone(),
                        kind: ValueKind::String,
                    },
                    TableCellValue {
                        text: value.clone(),
                        kind: *kind,
                    },
                ]);
            }
            _ => {}
        }
    }

    if !kv_rows.is_empty() {
        let base_name = if prepared.is_empty() {
            "Data"
        } else {
            "Fields"
        };
        let name = unique_sheet_name(base_name, &mut used_names);
        prepared.push(PreparedSheet {
            name,
            headers: vec!["Name".into(), "Path".into(), "Value".into()],
            rows: kv_rows,
        });
    } else if prepared.is_empty() && !preview.fields.is_empty() {
        let name = unique_sheet_name("Data", &mut used_names);
        let rows = preview
            .fields
            .iter()
            .map(|field| {
                vec![
                    TableCellValue {
                        text: field.name.clone(),
                        kind: ValueKind::String,
                    },
                    TableCellValue {
                        text: field.path.clone(),
                        kind: ValueKind::String,
                    },
                    TableCellValue {
                        text: field.value.clone(),
                        kind: ValueKind::String,
                    },
                ]
            })
            .collect();
        prepared.push(PreparedSheet {
            name,
            headers: vec!["Name".into(), "Path".into(), "Value".into()],
            rows,
        });
    }

    prepared
}

fn sanitize_sheet_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| match ch {
            '\\' | '/' | '?' | '*' | '[' | ']' | ':' | '\n' | '\r' | '\t' => '_',
            _ => ch,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('\'');
    if trimmed.is_empty() {
        "Sheet".to_string()
    } else {
        trimmed.chars().take(MAX_SHEET_NAME_CHARS).collect()
    }
}

fn unique_sheet_name(raw: &str, used: &mut HashSet<String>) -> String {
    let base = sanitize_sheet_name(raw);
    if used.insert(base.to_ascii_lowercase()) {
        return base;
    }
    for suffix_num in 2..=999 {
        let suffix = format!(" ({suffix_num})");
        let max_base_chars = MAX_SHEET_NAME_CHARS.saturating_sub(suffix.chars().count());
        let prefix: String = base.chars().take(max_base_chars).collect();
        let candidate = format!("{prefix}{suffix}");
        if used.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    base
}

fn sanitize_xml_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut utf16_len = 0usize;
    for ch in raw.chars() {
        let mapped = match ch {
            '\t' | '\n' | '\r' => ch,
            '\u{0}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => '\u{fffd}',
            _ => ch,
        };
        let unit_len = mapped.len_utf16();
        if utf16_len + unit_len > MAX_CELL_UTF16 {
            break;
        }
        out.push(mapped);
        utf16_len += unit_len;
    }
    out
}

fn cell_value_from_preview(cell: &TableCellValue) -> Option<(CellValue, String)> {
    match cell.kind {
        ValueKind::Null | ValueKind::Empty => None,
        ValueKind::Number => {
            if let Ok(num) = cell.text.trim().parse::<f64>()
                && num.is_finite()
            {
                return Some((CellValue::Number(num), cell.text.clone()));
            }
            let text = sanitize_xml_text(&cell.text);
            if text.is_empty() {
                None
            } else {
                Some((CellValue::Text(text.clone()), text))
            }
        }
        ValueKind::Boolean => {
            if cell.text.eq_ignore_ascii_case("true") {
                Some((CellValue::Bool(true), "TRUE".into()))
            } else if cell.text.eq_ignore_ascii_case("false") {
                Some((CellValue::Bool(false), "FALSE".into()))
            } else {
                let text = sanitize_xml_text(&cell.text);
                if text.is_empty() {
                    None
                } else {
                    Some((CellValue::Text(text.clone()), text))
                }
            }
        }
        ValueKind::String | ValueKind::Attribute | ValueKind::Container => {
            let text = sanitize_xml_text(&cell.text);
            if text.is_empty() {
                None
            } else {
                Some((CellValue::Text(text.clone()), text))
            }
        }
    }
}

fn assemble_workbook(prepared: Vec<PreparedSheet>) -> Result<crate::Opened, String> {
    crate::workbook_assembly::assemble(|template| {
        let mut sheets = Vec::with_capacity(prepared.len());
        for item in prepared {
            let col_count = item.headers.len().min(MAX_XLSX_COLS);
            let max_data_rows = MAX_XLSX_ROWS - 1;
            let data_rows: Vec<&Vec<TableCellValue>> =
                item.rows.iter().take(max_data_rows).collect();
            let last_row = data_rows.len();

            let mut sheet = template.clone();
            let header_style = sheet.styles.len() as u32;
            sheet.styles.push(CellStyle {
                bold: true,
                ..sheet.styles.first().cloned().unwrap_or_default()
            });

            let mut widths = vec![12usize; col_count];
            let mut cells = Vec::new();

            for (col, header) in item.headers.iter().take(col_count).enumerate() {
                let text = sanitize_xml_text(header);
                if text.is_empty() {
                    continue;
                }
                widths[col] = widths[col].max((text.chars().count() + 3).min(70));
                let value = CellValue::Text(text.clone());
                cells.push(SheetCell {
                    row: 0,
                    column: col as u32,
                    kind: CellKind::of(&value),
                    value,
                    text,
                    style: header_style,
                    formula: None,
                    phonetic: None,
                    runs: None,
                });
            }

            for (row_idx, row_values) in data_rows.iter().enumerate() {
                let row_num = (row_idx + 1) as u32;
                for (col, cell_val) in row_values.iter().take(col_count).enumerate() {
                    let Some((value, display_text)) = cell_value_from_preview(cell_val) else {
                        continue;
                    };
                    widths[col] = widths[col].max((display_text.chars().count() + 3).min(70));
                    cells.push(SheetCell {
                        row: row_num,
                        column: col as u32,
                        kind: CellKind::of(&value),
                        value,
                        text: display_text,
                        style: 0,
                        formula: None,
                        phonetic: None,
                        runs: None,
                    });
                }
            }

            sheet.cells = cells.into();
            sheet.columns = widths
                .into_iter()
                .map(|width| width as i64 * 76_200)
                .collect();
            sheet.custom_columns = (0..col_count as u32).collect();
            sheet.frozen = Some((0, 1));
            if last_row > 0 && col_count > 1 {
                sheet.auto_filter = Some(AutoFilter {
                    range: CellRange {
                        first_row: 0,
                        first_column: 0,
                        last_row: last_row as u32,
                        last_column: col_count as u32 - 1,
                    },
                    columns: Vec::new(),
                });
            }
            sheets.push((item.name, sheet));
        }
        Ok(sheets)
    })
    .map_err(|e| e.to_string())
}

/// Export a worksheet (first row as headers) into a pretty-printed JSON array of objects.
pub fn sheet_to_json(
    presentation: &ibis_doc_model::Presentation,
    slide: usize,
) -> Result<String, String> {
    let (headers, rows) = extract_sheet_records(presentation, slide)?;
    let mut records = Vec::with_capacity(rows.len());
    for row in rows {
        let mut obj = serde_json::Map::new();
        for (col_idx, header) in headers.iter().enumerate() {
            let value = match row.get(col_idx) {
                Some(Some(cell)) => cell_to_json_value(cell),
                _ => serde_json::Value::Null,
            };
            obj.insert(header.clone(), value);
        }
        records.push(serde_json::Value::Object(obj));
    }
    serde_json::to_string_pretty(&records).map_err(|e| e.to_string())
}

/// Export a worksheet (first row as element names) into formatted UTF-8 XML.
pub fn sheet_to_xml(
    presentation: &ibis_doc_model::Presentation,
    slide: usize,
) -> Result<String, String> {
    let (headers, rows) = extract_sheet_records(presentation, slide)?;
    let tags: Vec<String> = headers
        .iter()
        .enumerate()
        .map(|(idx, h)| sanitize_xml_tag(h, idx))
        .collect();

    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<records>\n");
    for row in rows {
        out.push_str("  <record>\n");
        for (col_idx, tag) in tags.iter().enumerate() {
            let text = match row.get(col_idx) {
                Some(Some(cell)) => cell_display_text(cell),
                _ => String::new(),
            };
            if text.is_empty() {
                out.push_str(&format!("    <{tag}/>\n"));
            } else {
                out.push_str(&format!("    <{tag}>{}</{tag}>\n", escape_xml_text(&text)));
            }
        }
        out.push_str("  </record>\n");
    }
    out.push_str("</records>\n");
    Ok(out)
}

fn extract_sheet_records<'a>(
    presentation: &'a ibis_doc_model::Presentation,
    slide: usize,
) -> Result<(Vec<String>, Vec<Vec<Option<&'a SheetCell>>>), String> {
    use std::collections::BTreeMap;

    let slide_ref = presentation
        .slides
        .get(slide)
        .ok_or_else(|| "Worksheet not found".to_string())?;
    let sheet = ibis_doc_model::sheet_calc::sheet_of_slide(slide_ref)
        .ok_or_else(|| "Selected slide is not a worksheet".to_string())?;

    let mut max_col = 0usize;
    let mut by_row: BTreeMap<u32, BTreeMap<usize, &'a SheetCell>> = BTreeMap::new();
    for cell in sheet.cells.iter() {
        let is_empty = matches!(cell.value, CellValue::Empty) && cell.text.is_empty();
        if is_empty {
            continue;
        }
        let col = cell.column as usize;
        max_col = max_col.max(col);
        by_row.entry(cell.row).or_default().insert(col, cell);
    }

    if by_row.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }

    let col_count = max_col + 1;
    let data_rows = by_row.len() - usize::from(by_row.contains_key(&0));
    if col_count.saturating_mul(data_rows) > MAX_EXPORT_CELLS {
        return Err(format!(
            "The sheet is too large to export ({col_count} columns × {data_rows} rows; at most {MAX_EXPORT_CELLS} cells)"
        ));
    }
    let header_row = by_row.get(&0);
    let mut seen_headers = HashSet::new();
    let mut headers = Vec::with_capacity(col_count);
    for col in 0..col_count {
        let raw = header_row
            .and_then(|row| row.get(&col))
            .map(|c| cell_display_text(c))
            .unwrap_or_default();
        let base = if raw.trim().is_empty() {
            format!("col_{}", col + 1)
        } else {
            raw.trim().to_string()
        };
        let mut unique = base.clone();
        let mut n = 2usize;
        while !seen_headers.insert(unique.clone()) {
            unique = format!("{base}_{n}");
            n += 1;
        }
        headers.push(unique);
    }

    let mut rows = Vec::new();
    for (row_idx, cols) in by_row {
        if row_idx == 0 {
            continue;
        }
        let mut row_cells = vec![None; col_count];
        for (col, cell) in cols {
            if col < col_count {
                row_cells[col] = Some(cell);
            }
        }
        rows.push(row_cells);
    }
    Ok((headers, rows))
}

fn cell_display_text(cell: &SheetCell) -> String {
    if !cell.text.is_empty() {
        return cell.text.clone();
    }
    match &cell.value {
        CellValue::Empty => String::new(),
        CellValue::Number(n) => {
            if n.fract() == 0.0 && *n >= (i64::MIN as f64) && *n <= (i64::MAX as f64) {
                format!("{}", *n as i64)
            } else {
                n.to_string()
            }
        }
        CellValue::Text(s) => s.clone(),
        CellValue::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        CellValue::Error(e) => format!("{e:?}"),
    }
}

fn cell_to_json_value(cell: &SheetCell) -> serde_json::Value {
    match &cell.value {
        CellValue::Empty => serde_json::Value::Null,
        CellValue::Number(n) => {
            if n.fract() == 0.0 && *n >= (i64::MIN as f64) && *n <= (i64::MAX as f64) {
                serde_json::Value::Number(serde_json::Number::from(*n as i64))
            } else if let Some(num) = serde_json::Number::from_f64(*n) {
                serde_json::Value::Number(num)
            } else {
                serde_json::Value::String(cell_display_text(cell))
            }
        }
        CellValue::Bool(b) => serde_json::Value::Bool(*b),
        CellValue::Text(s) => serde_json::Value::String(s.clone()),
        CellValue::Error(_) => serde_json::Value::String(cell_display_text(cell)),
    }
}

fn sanitize_xml_tag(raw: &str, col_idx: usize) -> String {
    let mut out = String::new();
    for (i, ch) in raw.trim().chars().enumerate() {
        let valid = ch.is_alphanumeric() || ch == '_' || ch == '-' || ch == '.';
        if i == 0 {
            if ch.is_alphabetic() || ch == '_' {
                out.push(ch);
            } else {
                out.push('_');
                if valid {
                    out.push(ch);
                }
            }
        } else if valid {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || out.to_ascii_lowercase().starts_with("xml") {
        format!("field_{}", col_idx + 1)
    } else {
        out
    }
}

/// `raw` as XML 1.0 character data: the markup characters escaped, and the characters XML 1.0 does not allow at all (the C0
/// controls other than tab, line feed and carriage return, U+FFFE and U+FFFF; a cell of an xlsx can hold them as `_x0001_`)
/// replaced by U+FFFD, as `sanitize_xml_text` does on import, so the export always parses.
fn escape_xml_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' | '\n' | '\r' => out.push(ch),
            '\u{0}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => out.push('\u{fffd}'),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_doc_model::sheet_calc::sheet_of_slide;

    #[test]
    fn json_array_converts_to_editable_workbook_preserving_leading_zeros() {
        let json = r#"[
            {"code": "01101", "name": "札幌市", "pop": 1973395, "active": true},
            {"code": "01202", "name": "函館市", "pop": 251084, "active": false}
        ]"#
        .as_bytes();
        let opened = open_as_workbook("json", json)
            .expect("conversion should succeed")
            .expect("should produce a workbook");
        assert_eq!(crate::Kind::of(&opened.presentation), crate::Kind::Workbook);
        let sheet = sheet_of_slide(&opened.presentation.slides[0]).expect("first sheet");
        let cell = |r: u32, c: u32| sheet.cells.iter().find(|cell| cell.row == r && cell.column == c);

        assert_eq!(cell(0, 0).map(|c| c.text.as_str()), Some("code"));
        assert_eq!(
            cell(1, 0).map(|c| &c.value),
            Some(&CellValue::Text("01101".to_string()))
        );
        assert_eq!(
            cell(1, 2).map(|c| &c.value),
            Some(&CellValue::Number(1973395.0))
        );
        assert_eq!(
            cell(1, 3).map(|c| &c.value),
            Some(&CellValue::Bool(true))
        );
    }

    #[test]
    fn xml_converts_to_workbook_with_table_or_fields() {
        let xml = r#"<facilities>
            <facility id="001"><name>中央図書館</name><capacity>120</capacity></facility>
            <facility id="002"><name>市民会館</name><capacity>500</capacity></facility>
        </facilities>"#
            .as_bytes();
        let opened = open_as_workbook("xml", xml)
            .expect("conversion should succeed")
            .expect("should produce a workbook");
        assert_eq!(crate::Kind::of(&opened.presentation), crate::Kind::Workbook);
        assert!(!opened.presentation.slides.is_empty());
    }

    /// A workbook of one sheet with `cells` (row, column, text), as a file opened from xlsx would give (no import sanitizing).
    fn workbook_of(cells: &[(u32, u32, &str)]) -> crate::Opened {
        let cells: Vec<SheetCell> = cells
            .iter()
            .map(|&(row, column, text)| {
                let value = CellValue::Text(text.to_string());
                SheetCell { row, column, kind: CellKind::of(&value), value, text: text.to_string(), style: 0, formula: None, phonetic: None, runs: None }
            })
            .collect();
        crate::workbook_assembly::assemble(|template| {
            let mut sheet = template.clone();
            sheet.cells = cells.into();
            Ok(vec![("Sheet1".to_string(), sheet)])
        })
        .expect("workbook")
    }

    /// Control characters a cell can hold (xlsx `_x0001_`, `_x000B_`) are not allowed in XML 1.0: the export replaces them,
    /// so it still parses, and keeps tab and line feed.
    #[test]
    fn xml_export_of_control_characters_is_well_formed() {
        let opened = workbook_of(&[(0, 0, "name"), (1, 0, "a\u{1}b\u{b}c\td\ne\u{ffff}")]);
        let xml = sheet_to_xml(&opened.presentation, 0).expect("xml export");
        let doc = roxmltree::Document::parse(&xml).expect("well-formed xml");
        let name = doc.descendants().find(|n| n.has_tag_name("name")).and_then(|n| n.text());
        assert_eq!(name, Some("a\u{fffd}b\u{fffd}c\td\ne\u{fffd}"));
    }

    /// One cell in the last column over many rows would make every row as wide: the export refuses instead of writing
    /// columns × rows empty fields.
    #[test]
    fn export_of_a_sparse_wide_sheet_is_refused() {
        let mut cells = vec![(0, 16_383, "far")];
        for row in 1..=700 {
            cells.push((row, 0, "x"));
        }
        let opened = workbook_of(&cells);
        let err = sheet_to_xml(&opened.presentation, 0).unwrap_err();
        assert!(err.contains("too large"), "{err}");
        assert!(sheet_to_json(&opened.presentation, 0).is_err());
        // A narrow sheet of the same rows exports.
        let narrow: Vec<_> = cells.iter().map(|&(r, c, t)| (r, c.min(3), t)).collect();
        assert!(sheet_to_json(&workbook_of(&narrow).presentation, 0).is_ok());
    }

    #[test]
    fn sheet_roundtrips_to_json_and_xml_preserving_types() {
        let json = r#"[
            {"code": "01101", "name": "札幌市 & 周辺", "pop": 1973395, "active": true},
            {"code": "01202", "name": "函館市", "pop": 251084, "active": false}
        ]"#
        .as_bytes();
        let opened = open_as_workbook("json", json)
            .expect("conversion should succeed")
            .expect("should produce a workbook");

        let exported_json = sheet_to_json(&opened.presentation, 0).expect("json export");
        let parsed: serde_json::Value = serde_json::from_str(&exported_json).expect("valid json");
        assert_eq!(parsed[0]["code"], serde_json::json!("01101"));
        assert_eq!(parsed[0]["pop"], serde_json::json!(1973395));
        assert_eq!(parsed[0]["active"], serde_json::json!(true));

        let exported_xml = sheet_to_xml(&opened.presentation, 0).expect("xml export");
        assert!(exported_xml.contains("<code>01101</code>"));
        assert!(exported_xml.contains("<name>札幌市 &amp; 周辺</name>"));
        assert!(roxmltree::Document::parse(&exported_xml).is_ok());
    }
}
