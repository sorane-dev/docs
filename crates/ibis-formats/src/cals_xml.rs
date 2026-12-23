// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Pure-Rust reader for Japanese MLIT/MAFF/municipal CALS/EC electronic delivery XML files
//! (`INDEX_D.XML`, `INDEX_C.XML`, `DRAWING.XML`, `PHOTO.XML`, etc.).

use crate::format_util::escape_md_cell;
use crate::{Error, Opened};

pub fn is_cals_xml(data: &[u8]) -> bool {
    let xml = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let declaration = xml.iter().position(|byte| !byte.is_ascii_whitespace());
    if !declaration.is_some_and(|start| xml[start..].starts_with(b"<?xml")) {
        return false;
    }
    sorane_gov_xml::formats::cals::is_cals_xml(data)
}

type CalsStructure = (
    String,
    Vec<(String, String)>,
    Vec<(String, Vec<Vec<(String, String)>>)>,
);

fn inspect_cals(data: &[u8]) -> Result<sorane_gov_xml::GovDocument, Error> {
    sorane_gov_xml::formats::cals::inspect(data).map_err(|e| Error::new(e.to_string()))
}

fn classify_cals_document(doc: sorane_gov_xml::GovDocument) -> CalsStructure {
    let mut kv_rows: Vec<(String, String)> = doc
        .metadata
        .into_iter()
        .map(|kv| (kv.label, kv.value))
        .collect();
    let mut list_groups: Vec<(String, Vec<Vec<(String, String)>>)> = Vec::new();

    for sec in doc.sections {
        if !is_repeating_tag(&sec.title) && sec.rows.len() == 1 {
            let row = &sec.rows[0];
            for (h, v) in sec.headers.iter().zip(row.iter()) {
                if !v.is_empty() {
                    kv_rows.push((format!("{}/{h}", sec.title), v.clone()));
                }
            }
        } else {
            let rows = sec
                .rows
                .into_iter()
                .map(|row| {
                    sec.headers
                        .iter()
                        .zip(row)
                        .filter(|(_, v)| !v.is_empty())
                        .map(|(h, v)| (h.clone(), v))
                        .collect::<Vec<_>>()
                })
                .filter(|pairs| !pairs.is_empty())
                .collect::<Vec<_>>();
            if !rows.is_empty() {
                list_groups.push((sec.title, rows));
            }
        }
    }

    (doc.root_element, kv_rows, list_groups)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let (root_tag, kv_rows, list_groups) = classify_cals_document(inspect_cals(data)?);
    let mut md = format!("# 電子納品管理XML ({root_tag})\n\n");

    if !kv_rows.is_empty() {
        md.push_str("## 基本情報\n\n| 項目 | 内容 |\n| --- | --- |\n");
        for (k, v) in kv_rows {
            md.push_str(&format!("| {} | {} |\n", escape_md_cell(&k), escape_md_cell(&v)));
        }
        md.push('\n');
    }

    for (group, rows) in list_groups {
        if rows.is_empty() {
            continue;
        }
        let mut headers: Vec<String> = Vec::new();
        for row in &rows {
            for (k, _) in row {
                if !headers.contains(k) {
                    headers.push(k.clone());
                }
            }
        }
        if headers.is_empty() {
            continue;
        }
        md.push_str(&format!("## {group} ({}件)\n\n", rows.len()));
        md.push('|');
        for h in &headers {
            md.push_str(&format!(" {} |", escape_md_cell(h)));
        }
        md.push_str("\n|");
        for _ in &headers {
            md.push_str(" --- |");
        }
        md.push('\n');
        for row in &rows {
            md.push('|');
            for h in &headers {
                let val = row
                    .iter()
                    .find(|(k, _)| k == h)
                    .map(|(_, v)| v.as_str())
                    .unwrap_or("");
                md.push_str(&format!(" {} |", escape_md_cell(val)));
            }
            md.push('\n');
        }
        md.push('\n');
    }

    Ok(md)
}

fn is_repeating_tag(tag: &str) -> bool {
    tag.ends_with("情報") || tag.ends_with("ファイル")
}

fn text_cell(s: &str) -> ibis_doc_model::CellValue {
    ibis_doc_model::CellValue::Text(s.to_string().into())
}

/// Open a CALS/EC electronic delivery XML as a multi-sheet XLSX workbook (`基本情報` + repeating tables).
pub fn open_workbook(data: &[u8]) -> Result<Opened, Error> {
    let (root_tag, kv_rows, list_groups) = classify_cals_document(inspect_cals(data)?);
    crate::workbook_assembly::assemble(|tpl| {
        let mut sheets = Vec::new();
        let mut info_rows = vec![vec![text_cell("項目"), text_cell("内容")]];
        info_rows.push(vec![text_cell("ルート要素"), text_cell(&root_tag)]);
        for (k, v) in kv_rows {
            info_rows.push(vec![text_cell(&k), text_cell(&v)]);
        }
        sheets.push((
            "基本情報".to_string(),
            crate::workbook_assembly::table_sheet(tpl, info_rows)?,
        ));

        for (group, rows) in list_groups {
            if rows.is_empty() {
                continue;
            }
            let mut headers: Vec<String> = Vec::new();
            for row in &rows {
                for (k, _) in row {
                    if !headers.contains(k) {
                        headers.push(k.clone());
                    }
                }
            }
            if headers.is_empty() {
                continue;
            }
            let mut sheet_rows = vec![headers.iter().map(|h| text_cell(h)).collect::<Vec<_>>()];
            for row in &rows {
                let cells = headers
                    .iter()
                    .map(|h| {
                        let val = row
                            .iter()
                            .find(|(k, _)| k == h)
                            .map(|(_, v)| v.as_str())
                            .unwrap_or("");
                        text_cell(val)
                    })
                    .collect();
                sheet_rows.push(cells);
            }
            let sheet_name: String = group.chars().take(31).collect();
            sheets.push((
                sheet_name,
                crate::workbook_assembly::table_sheet(tpl, sheet_rows)?,
            ));
        }
        Ok(sheets)
    })
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_sniff_requires_a_declaration_at_the_start() {
        let declaration = br#"<?xml version="1.0"?><INDEX_D/>"#;
        assert!(is_cals_xml(declaration));
        let bom = [b"\xef\xbb\xbf".as_slice(), declaration].concat();
        assert!(is_cals_xml(&bom));
        let zip = [b"PK\x03\x04".as_slice(), declaration].concat();
        assert!(!is_cals_xml(&zip));
    }

    #[test]
    fn parses_shift_jis_cals_index_xml_with_dtd() {
        let xml = concat!(
            "<?xml version=\"1.0\" encoding=\"Shift_JIS\"?>\n",
            "<!DOCTYPE INDEX_D SYSTEM \"INDEX_D05.DTD\">\n",
            "<INDEX_D>\n",
            "  <基礎情報>\n",
            "    <業務名>橋梁詳細設計業務</業務名>\n",
            "    <発注機関名>国土交通省</発注機関名>\n",
            "  </基礎情報>\n",
            "  <図面情報>\n",
            "    <図面番号>01</図面番号>\n",
            "    <図面名称>一般図</図面名称>\n",
            "    <図面ファイル名>01一般図.SFC</図面ファイル名>\n",
            "  </図面情報>\n",
            "  <図面情報>\n",
            "    <図面番号>02</図面番号>\n",
            "    <図面名称>構造図</図面名称>\n",
            "    <図面ファイル名>02構造図.SFC</図面ファイル名>\n",
            "  </図面情報>\n",
            "</INDEX_D>\n",
        );
        let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode(xml);
        assert!(is_cals_xml(&sjis));
        let md = to_markdown(&sjis).unwrap();
        assert!(md.contains("橋梁詳細設計業務"), "{md}");
        assert!(md.contains("01一般図.SFC"), "{md}");
        assert!(md.contains("図面情報 (2件)"), "{md}");

        let wb = open_workbook(&sjis).unwrap();
        let names: Vec<_> = wb
            .presentation
            .slides
            .iter()
            .filter_map(|s| s.name.as_deref())
            .collect();
        assert!(names.contains(&"基本情報"), "{names:?}");
        assert!(names.contains(&"図面情報"), "{names:?}");
    }
}
