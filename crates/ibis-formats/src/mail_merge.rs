// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Generic DOCX mail merge from CSV (UTF-8 / Shift_JIS) or XLSX rosters,
//! supporting split Word runs (`{{field}}`), Japanese era (`|wareki`), and
//! honorific (`|sama`, `|onchu`) filters.

use std::collections::{BTreeMap, BTreeSet};

use ibis_doc_model::CellValue;
use ibis_doc_model::sheet_calc::sheet_of_slide;
use ibis_ooxml::package::{Package, SaveOptions};
use ibis_ooxml::xml::{Document, NodeId};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MailMergeReport {
    pub record_count: usize,
    pub fields_found: Vec<String>,
    pub replacements_applied: usize,
}

/// Format an ISO/slash date `YYYY-MM-DD` or `YYYY/MM/DD` into Japanese Wareki.
pub fn format_wareki(input: &str) -> String {
    let trimmed = input.trim();
    let parts: Vec<&str> = trimmed.split(['-', '/']).collect();
    if parts.len() != 3 {
        return trimmed.to_string();
    }
    let (Ok(y), Ok(m), Ok(d)) = (
        parts[0].parse::<i32>(),
        parts[1].parse::<u32>(),
        parts[2].parse::<u32>(),
    ) else {
        return trimmed.to_string();
    };
    let ymd = y * 10000 + (m as i32) * 100 + (d as i32);
    let (era, year_num) = if ymd >= 2019_05_01 {
        ("令和", y - 2018)
    } else if ymd >= 1989_01_08 {
        ("平成", y - 1988)
    } else if ymd >= 1926_12_25 {
        ("昭和", y - 1925)
    } else if ymd >= 1912_07_30 {
        ("大正", y - 1911)
    } else {
        return format!("{y}年{m}月{d}日");
    };
    if year_num == 1 {
        format!("{era}元年{m}月{d}日")
    } else {
        format!("{era}{year_num}年{m}月{d}日")
    }
}

fn apply_filter(raw: &str, filter: Option<&str>) -> String {
    match filter.map(str::trim) {
        Some("wareki") => format_wareki(raw),
        Some("sama") => {
            let t = raw.trim();
            if t.is_empty() { String::new() } else { format!("{t} 様") }
        }
        Some("onchu") => {
            let t = raw.trim();
            if t.is_empty() { String::new() } else { format!("{t} 御中") }
        }
        Some("trim") => raw.trim().to_string(),
        _ => raw.to_string(),
    }
}

fn resolve_placeholder(expr: &str, record: &BTreeMap<String, String>) -> Option<String> {
    let (key, filter) = match expr.split_once('|') {
        Some((k, f)) => (k.trim(), Some(f)),
        None => (expr.trim(), None),
    };
    record.get(key).map(|v| apply_filter(v, filter))
}

fn target_xml_parts(pkg: &Package) -> Vec<String> {
    pkg.names()
        .filter(|n| {
            *n == "word/document.xml"
                || (n.starts_with("word/header") && n.ends_with(".xml"))
                || (n.starts_with("word/footer") && n.ends_with(".xml"))
        })
        .map(str::to_string)
        .collect()
}

/// Extract all `{{field}}` placeholder expressions from a `.docx` template.
pub fn extract_docx_placeholders(docx_bytes: &[u8]) -> Result<Vec<String>, String> {
    let pkg = Package::open(docx_bytes.to_vec()).map_err(|e| e.to_string())?;
    let mut fields = BTreeSet::new();

    for part in target_xml_parts(&pkg) {
        let doc = pkg.xml(&part).map_err(|e| e.to_string())?;
        for p in doc.descendants(Document::ROOT) {
            if doc.local_name(p) != "p" {
                continue;
            }
            let text = paragraph_text(&doc, p);
            let mut rest = text.as_str();
            while let Some(start) = rest.find("{{") {
                let after = &rest[start + 2..];
                if let Some(end) = after.find("}}") {
                    let expr = after[..end].trim();
                    if !expr.is_empty() {
                        let key = expr.split('|').next().unwrap_or(expr).trim();
                        fields.insert(key.to_string());
                    }
                    rest = &after[end + 2..];
                } else {
                    break;
                }
            }
        }
    }

    Ok(fields.into_iter().collect())
}

fn paragraph_t_nodes(doc: &Document, p_id: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    for id in doc.descendants(p_id) {
        if doc.local_name(id) == "t" {
            out.push(id);
        }
    }
    out
}

fn paragraph_text(doc: &Document, p_id: NodeId) -> String {
    let mut out = String::new();
    for t in paragraph_t_nodes(doc, p_id) {
        out.push_str(&doc.text(t));
    }
    out
}

fn replace_placeholders_in_doc(
    doc: &mut Document,
    record: &BTreeMap<String, String>,
) -> usize {
    let mut replacements = 0usize;
    let p_ids: Vec<NodeId> = doc
        .descendants(Document::ROOT)
        .into_iter()
        .filter(|&id| doc.local_name(id) == "p")
        .collect();

    for p_id in p_ids {
        let t_nodes = paragraph_t_nodes(doc, p_id);
        if t_nodes.is_empty() {
            continue;
        }
        let mut texts: Vec<String> = t_nodes.iter().map(|&id| doc.text(id)).collect();
        let full: String = texts.concat();
        if !full.contains("{{") {
            continue;
        }

        // Map each character byte range in `full` to (node_idx, local_byte_start, local_byte_end)
        // Re-evaluate iteratively from the end or rebuild per-node strings cleanly:
        let mut changed = false;
        let mut new_full = String::with_capacity(full.len());
        let mut spans: Vec<(usize, usize, String)> = Vec::new();
        let mut cursor = 0usize;
        while let Some(rel_s) = full[cursor..].find("{{") {
            let abs_s = cursor + rel_s;
            let after = abs_s + 2;
            if let Some(rel_e) = full[after..].find("}}") {
                let abs_e = after + rel_e + 2;
                let expr = &full[after..after + rel_e];
                if let Some(val) = resolve_placeholder(expr, record) {
                    spans.push((abs_s, abs_e, val));
                    replacements += 1;
                    changed = true;
                }
                cursor = abs_e;
            } else {
                break;
            }
        }
        if !changed {
            continue;
        }

        // Apply replacements into `texts` while preserving run boundaries for untouched text.
        // Process spans in reverse order so byte offsets in `full` stay valid.
        for (abs_s, abs_e, val) in spans.into_iter().rev() {
            let mut off = 0usize;
            let mut inserted = false;
            for t in &mut texts {
                let len = t.len();
                let node_start = off;
                let node_end = off + len;
                off = node_end;

                if abs_e <= node_start || abs_s >= node_end {
                    continue;
                }
                let cut_s = abs_s.saturating_sub(node_start);
                let cut_e = (abs_e - node_start).min(len);
                let mut updated = String::with_capacity(len);
                updated.push_str(&t[..cut_s]);
                if !inserted {
                    updated.push_str(&val);
                    inserted = true;
                }
                updated.push_str(&t[cut_e..]);
                *t = updated;
            }
            let _ = &mut new_full;
        }

        for (node_id, new_text) in t_nodes.into_iter().zip(texts.into_iter()) {
            doc.set_text(node_id, &new_text);
        }
    }

    replacements
}

/// Render one `.docx` byte buffer per record.
pub fn mail_merge_docx_individual(
    template_docx: &[u8],
    records: &[BTreeMap<String, String>],
) -> Result<(Vec<Vec<u8>>, MailMergeReport), String> {
    if records.is_empty() {
        return Err("mail merge requires at least one data record".to_string());
    }
    let fields_found = extract_docx_placeholders(template_docx)?;
    let mut outputs = Vec::with_capacity(records.len());
    let mut total_replacements = 0usize;

    for rec in records {
        let mut pkg = Package::open(template_docx.to_vec()).map_err(|e| e.to_string())?;
        for part in target_xml_parts(&pkg) {
            let doc = pkg.xml_mut(&part).map_err(|e| e.to_string())?;
            total_replacements += replace_placeholders_in_doc(doc, rec);
        }
        let bytes = pkg.save(SaveOptions::default()).map_err(|e| e.to_string())?;
        outputs.push(bytes);
    }

    Ok((
        outputs,
        MailMergeReport {
            record_count: records.len(),
            fields_found,
            replacements_applied: total_replacements,
        },
    ))
}

/// Render all records into a single combined `.docx` separated by page breaks.
pub fn mail_merge_docx_combined(
    template_docx: &[u8],
    records: &[BTreeMap<String, String>],
) -> Result<(Vec<u8>, MailMergeReport), String> {
    let (individuals, report) = mail_merge_docx_individual(template_docx, records)?;
    if individuals.len() == 1 {
        return Ok((individuals.into_iter().next().unwrap(), report));
    }

    let mut base_pkg = Package::open(individuals[0].clone()).map_err(|e| e.to_string())?;
    let mut other_docs = Vec::with_capacity(individuals.len() - 1);
    for doc_bytes in &individuals[1..] {
        let pkg = Package::open(doc_bytes.clone()).map_err(|e| e.to_string())?;
        let doc = pkg.xml("word/document.xml").map_err(|e| e.to_string())?;
        other_docs.push(doc);
    }

    // Insert page break + imported body children before <w:sectPr> in base_pkg's word/document.xml
    {
        let base_doc = base_pkg
            .xml_mut("word/document.xml")
            .map_err(|e| e.to_string())?;
        let root = base_doc
            .root_element()
            .ok_or_else(|| "word/document.xml missing root".to_string())?;
        let body = base_doc
            .children_named(root, "body")
            .next()
            .ok_or_else(|| "word/document.xml missing body".to_string())?;
        let sect_pr = base_doc.children_named(body, "sectPr").next();

        for other_doc in &other_docs {
            let Some(o_root) = other_doc.root_element() else {
                continue;
            };
            let Some(o_body) = other_doc.children_named(o_root, "body").next() else {
                continue;
            };

            let p_break = base_doc.append_element(body, "w:p");
            let r_break = base_doc.append_element(p_break, "w:r");
            let br = base_doc.append_element(r_break, "w:br");
            base_doc.set_attr(br, "w:type", "page");
            if let Some(sp) = sect_pr {
                base_doc.insert_before(sp, p_break);
            }

            for &child in other_doc.children(o_body) {
                if other_doc.local_name(child) == "sectPr" {
                    continue;
                }
                let imported = base_doc.import(other_doc, child);
                if let Some(sp) = sect_pr {
                    base_doc.insert_before(sp, imported);
                } else {
                    let idx = base_doc.children(body).len();
                    base_doc.insert(body, idx, imported);
                }
            }
        }
    }

    let out = base_pkg.save(SaveOptions::default()).map_err(|e| e.to_string())?;
    Ok((out, report))
}

/// Decode CSV bytes (UTF-8 with/without BOM or Shift_JIS/CP932) into records.
pub fn read_merge_records_csv(bytes: &[u8]) -> Result<Vec<BTreeMap<String, String>>, String> {
    let text = if let Some(stripped) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        std::str::from_utf8(stripped)
            .map(str::to_string)
            .map_err(|e| e.to_string())?
    } else if let Ok(s) = std::str::from_utf8(bytes) {
        s.to_string()
    } else {
        let (decoded, _, _) = encoding_rs::SHIFT_JIS.decode(bytes);
        decoded.into_owned()
    };

    let rows = parse_csv_rows(&text);
    if rows.len() < 2 {
        return Err("CSV must have a header row and at least one data row".to_string());
    }
    let headers: Vec<String> = rows[0].iter().map(|h| h.trim().to_string()).collect();
    let mut records = Vec::with_capacity(rows.len() - 1);
    for row in &rows[1..] {
        if row.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        let mut map = BTreeMap::new();
        for (i, h) in headers.iter().enumerate() {
            if h.is_empty() {
                continue;
            }
            let val = row.get(i).map(|s| s.as_str()).unwrap_or("");
            map.insert(h.clone(), val.to_string());
        }
        records.push(map);
    }
    Ok(records)
}

/// Read records from an XLSX workbook sheet (first visible sheet if `sheet_name` is `None`).
pub fn read_merge_records_xlsx(
    bytes: &[u8],
    sheet_name: Option<&str>,
) -> Result<Vec<BTreeMap<String, String>>, String> {
    let pres = crate::read_xlsx(bytes).map_err(|e| e.to_string())?;
    let mut target_slide = None;
    for slide in &pres.slides {
        if let Some(sheet) = sheet_of_slide(slide) {
            if let Some(name) = sheet_name {
                if slide.name.as_deref() == Some(name) {
                    target_slide = Some(sheet);
                    break;
                }
            } else {
                target_slide = Some(sheet);
                break;
            }
        }
    }
    let sheet = target_slide.ok_or_else(|| "target worksheet not found".to_string())?;
    if sheet.cells.is_empty() {
        return Err("worksheet is empty".to_string());
    }

    let max_row = sheet.cells.iter().map(|c| c.row).max().unwrap_or(0);
    let max_col = sheet.cells.iter().map(|c| c.column).max().unwrap_or(0);
    if max_row < 1 {
        return Err("worksheet must have a header row and at least one data row".to_string());
    }

    let cell_str = |r: u32, c: u32| -> String {
        match sheet.cell(r, c).map(|cell| &cell.value) {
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
    };

    let headers: Vec<String> = (0..=max_col).map(|c| cell_str(0, c).trim().to_string()).collect();
    let mut records = Vec::new();
    for r in 1..=max_row {
        let mut map = BTreeMap::new();
        let mut any = false;
        for (c, h) in headers.iter().enumerate() {
            if h.is_empty() {
                continue;
            }
            let v = cell_str(r, c as u32);
            if !v.trim().is_empty() {
                any = true;
            }
            map.insert(h.clone(), v);
        }
        if any {
            records.push(map);
        }
    }
    Ok(records)
}

fn parse_csv_rows(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
        } else {
            match c {
                '"' => in_quotes = true,
                ',' => {
                    row.push(std::mem::take(&mut field));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                _ => field.push(c),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    fn make_template_docx() -> Vec<u8> {
        let mut w = Writer::new();
        w.add(
            "[Content_Types].xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#,
        )
        .unwrap();
        w.add(
            "_rels/.rels",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
        )
        .unwrap();
        // Deliberately split {{name|sama}} across multiple <w:r><w:t> runs!
        w.add(
            "word/document.xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>{{date|wareki}}</w:t></w:r></w:p>
    <w:p><w:r><w:t>{{</w:t></w:r><w:r><w:t>name</w:t></w:r><w:r><w:t>|sama}}</w:t></w:r></w:p>
    <w:sectPr/>
  </w:body>
</w:document>"#,
        )
        .unwrap();
        w.finish().unwrap()
    }

    #[test]
    fn extract_and_merge_split_runs_with_wareki_and_sjis_csv() {
        let tpl = make_template_docx();
        let fields = extract_docx_placeholders(&tpl).unwrap();
        assert_eq!(fields, vec!["date", "name"]);

        let csv_utf8 = "name,date\n山田太郎,2026-12-01\n佐藤花子,2019-05-01\n";
        let (sjis_bytes, _, _) = encoding_rs::SHIFT_JIS.encode(csv_utf8);
        let records = read_merge_records_csv(&sjis_bytes).unwrap();
        assert_eq!(records.len(), 2);

        let (combined, report) = mail_merge_docx_combined(&tpl, &records).unwrap();
        assert_eq!(report.record_count, 2);
        assert_eq!(report.replacements_applied, 4);

        let pkg = Package::open(combined).unwrap();
        let doc = pkg.xml("word/document.xml").unwrap();
        let text = doc.root_element().map(|r| doc.text(r)).unwrap_or_default();
        assert!(text.contains("令和8年12月1日"));
        assert!(text.contains("令和元年5月1日"));
        assert!(text.contains("山田太郎 様"));
        assert!(text.contains("佐藤花子 様"));
    }
}
