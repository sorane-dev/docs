// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Legacy database & binary store inspectors: MongoDB BSON (`.bson`),
//! Windows ESE / JET Blue (`.edb`), and Microsoft Outlook (`.pst` / `.ost`).

use crate::{Error, Opened};
use std::collections::{BTreeMap, BTreeSet};

const ESE_MAGIC: [u8; 4] = [0xEF, 0xCD, 0xAB, 0x89];
const PST_MAGIC: &[u8; 4] = b"!BDN";
const MAX_BSON_DOC_BYTES: usize = 16 * 1024 * 1024;
const MAX_BSON_DOCS: usize = 1_000;

pub fn is_ese(data: &[u8]) -> bool {
    data.len() >= 16 && data[4..8] == ESE_MAGIC
}

pub fn is_pst(data: &[u8]) -> bool {
    data.len() >= 16 && data.starts_with(PST_MAGIC)
}

pub fn is_bson(data: &[u8]) -> bool {
    if data.len() < 5 {
        return false;
    }
    let doc_len = i32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    if doc_len < 5 || (doc_len as usize) > data.len() || (doc_len as usize) > MAX_BSON_DOC_BYTES {
        return false;
    }
    let end = doc_len as usize;
    if data[end - 1] != 0 {
        return false;
    }
    if end == 5 {
        return true;
    }
    let tag = data[4];
    let valid_tag = matches!(tag, 0x01..=0x13 | 0x7F | 0xFF);
    if !valid_tag {
        return false;
    }
    let rest = &data[5..end - 1];
    let Some(nul) = rest.iter().position(|&b| b == 0) else {
        return false;
    };
    std::str::from_utf8(&rest[..nul]).is_ok()
}

pub fn is_legacy_db(data: &[u8]) -> bool {
    is_ese(data) || is_pst(data) || is_bson(data)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    if is_ese(data) {
        return ese_to_markdown(data);
    }
    if is_pst(data) {
        return pst_to_markdown(data);
    }
    if is_bson(data) {
        return bson_to_markdown(data);
    }
    Err(Error::new("unsupported legacy database format"))
}

pub fn open_workbook(data: &[u8]) -> Result<Opened, Error> {
    if is_ese(data) {
        return open_ese_workbook(data);
    }
    if is_pst(data) {
        return open_pst_workbook(data);
    }
    if is_bson(data) {
        return open_bson_workbook(data);
    }
    Err(Error::new("unsupported legacy database format"))
}

fn text_cell(s: &str) -> ibis_doc_model::CellValue {
    ibis_doc_model::CellValue::Text(s.to_string().into())
}

// ---------------------------------------------------------------------------
// ESE (.edb)
// ---------------------------------------------------------------------------

fn ese_to_markdown(data: &[u8]) -> Result<String, Error> {
    let mut md = String::from("# Windows ESE / JET Blue Database (`.edb`)\n\n");
    md.push_str(&format!("- **File size:** {} bytes\n", data.len()));
    if data.len() >= 0xF0 {
        let page_size = u32::from_le_bytes([data[0xEC], data[0xED], data[0xEE], data[0xEF]]);
        if page_size.is_power_of_two() && (2048..=32768).contains(&page_size) {
            md.push_str(&format!("- **Page size:** {} bytes\n", page_size));
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    if data.len() <= 256 * 1024 * 1024
        && let Ok(mut tmp) = tempfile::Builder::new().suffix(".edb").tempfile()
    {
        use std::io::Write as _;
        if tmp.write_all(data).is_ok()
            && tmp.flush().is_ok()
            && let Ok(tables) = ibis_doc_model::query::ese_tables(tmp.path())
            && !tables.is_empty()
        {
            md.push_str(&format!("\n## Tables ({})\n\n", tables.len()));
            for t in tables.iter().take(100) {
                md.push_str(&format!("- `{t}`\n"));
            }
        }
    }

    Ok(md)
}

fn open_ese_workbook(data: &[u8]) -> Result<Opened, Error> {
    crate::workbook_assembly::assemble(|tpl| {
        #[cfg_attr(not(any(target_os = "macos", target_os = "windows", target_os = "linux")), allow(unused_mut))]
        let mut sheets = vec![(
            "概要".to_string(),
            crate::workbook_assembly::table_sheet(
                tpl,
                vec![
                    vec![text_cell("項目"), text_cell("値")],
                    vec![text_cell("Format"), text_cell("Windows ESE / JET Blue (.edb)")],
                    vec![
                        text_cell("File size (bytes)"),
                        ibis_doc_model::CellValue::Number(data.len() as f64),
                    ],
                ],
            )?,
        )];

        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        if data.len() <= 256 * 1024 * 1024
            && let Ok(mut tmp) = tempfile::Builder::new().suffix(".edb").tempfile()
        {
            use std::io::Write as _;
            if tmp.write_all(data).is_ok()
                && tmp.flush().is_ok()
                && let Ok(tables) = ibis_doc_model::query::ese_tables(tmp.path())
                && !tables.is_empty()
            {
                let mut rows = vec![vec![text_cell("テーブル名")]];
                for t in tables.into_iter().take(500) {
                    rows.push(vec![text_cell(&t)]);
                }
                sheets.push((
                    "テーブル一覧".to_string(),
                    crate::workbook_assembly::table_sheet(tpl, rows)?,
                ));
            }
        }

        Ok(sheets)
    })
}

// ---------------------------------------------------------------------------
// Outlook (.pst / .ost)
// ---------------------------------------------------------------------------

fn pst_format_label(data: &[u8]) -> &'static str {
    match data.get(10).copied() {
        Some(0x0E | 0x0F) => "Microsoft Outlook ANSI (.pst / .ost)",
        Some(0x17 | 0x24) => "Microsoft Outlook Unicode (.pst / .ost)",
        _ => "Microsoft Outlook (.pst / .ost)",
    }
}

fn pst_to_markdown(data: &[u8]) -> Result<String, Error> {
    let mut md = String::from("# Microsoft Outlook Store (`.pst` / `.ost`)\n\n");
    md.push_str(&format!("- **Format:** {}\n", pst_format_label(data)));
    md.push_str(&format!("- **File size:** {} bytes\n", data.len()));

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    if data.len() <= 256 * 1024 * 1024
        && let Ok(mut tmp) = tempfile::Builder::new().suffix(".pst").tempfile()
    {
        use std::io::Write as _;
        if tmp.write_all(data).is_ok()
            && tmp.flush().is_ok()
            && let Ok(info) = ibis_doc_model::query::pst_list_folders(tmp.path())
            && let Some(folders) = info.get("folders").and_then(|v| v.as_array())
            && !folders.is_empty()
        {
            md.push_str(&format!("\n## Folders ({})\n\n", folders.len()));
            md.push_str("| Folder | Items |\n| --- | --- |\n");
            for f in folders.iter().take(100) {
                let name = f.get("path").and_then(|v| v.as_str()).unwrap_or("-");
                let count = f.get("content_count").and_then(|v| v.as_u64()).unwrap_or(0);
                md.push_str(&format!("| `{}` | {} |\n", name.replace('|', "\\|"), count));
            }
        }
    }

    Ok(md)
}

fn open_pst_workbook(data: &[u8]) -> Result<Opened, Error> {
    crate::workbook_assembly::assemble(|tpl| {
        #[cfg_attr(not(any(target_os = "macos", target_os = "windows", target_os = "linux")), allow(unused_mut))]
        let mut sheets = vec![(
            "概要".to_string(),
            crate::workbook_assembly::table_sheet(
                tpl,
                vec![
                    vec![text_cell("項目"), text_cell("値")],
                    vec![text_cell("Format"), text_cell(pst_format_label(data))],
                    vec![
                        text_cell("File size (bytes)"),
                        ibis_doc_model::CellValue::Number(data.len() as f64),
                    ],
                ],
            )?,
        )];

        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        if data.len() <= 256 * 1024 * 1024
            && let Ok(mut tmp) = tempfile::Builder::new().suffix(".pst").tempfile()
        {
            use std::io::Write as _;
            if tmp.write_all(data).is_ok()
                && tmp.flush().is_ok()
                && let Ok(info) = ibis_doc_model::query::pst_list_folders(tmp.path())
                && let Some(folders) = info.get("folders").and_then(|v| v.as_array())
                && !folders.is_empty()
            {
                let mut rows = vec![vec![text_cell("フォルダ"), text_cell("件数")]];
                for f in folders.iter().take(500) {
                    let name = f.get("path").and_then(|v| v.as_str()).unwrap_or("-");
                    let count = f.get("content_count").and_then(|v| v.as_u64()).unwrap_or(0);
                    rows.push(vec![
                        text_cell(name),
                        ibis_doc_model::CellValue::Number(count as f64),
                    ]);
                }
                sheets.push((
                    "フォルダ一覧".to_string(),
                    crate::workbook_assembly::table_sheet(tpl, rows)?,
                ));
            }
        }

        Ok(sheets)
    })
}

// ---------------------------------------------------------------------------
// MongoDB BSON (.bson)
// ---------------------------------------------------------------------------

fn read_cstring<'a>(buf: &'a [u8], pos: &mut usize) -> Result<&'a str, Error> {
    let rel = buf[*pos..]
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| Error::new("unterminated BSON key"))?;
    let s = std::str::from_utf8(&buf[*pos..*pos + rel])
        .map_err(|_| Error::new("invalid UTF-8 in BSON key"))?;
    *pos += rel + 1;
    Ok(s)
}

fn read_i32(buf: &[u8], pos: &mut usize) -> Result<i32, Error> {
    if *pos + 4 > buf.len() {
        return Err(Error::new("unexpected EOF in BSON i32"));
    }
    let v = i32::from_le_bytes([buf[*pos], buf[*pos + 1], buf[*pos + 2], buf[*pos + 3]]);
    *pos += 4;
    Ok(v)
}

fn read_i64(buf: &[u8], pos: &mut usize) -> Result<i64, Error> {
    if *pos + 8 > buf.len() {
        return Err(Error::new("unexpected EOF in BSON i64"));
    }
    let mut b = [0u8; 8];
    b.copy_from_slice(&buf[*pos..*pos + 8]);
    *pos += 8;
    Ok(i64::from_le_bytes(b))
}

fn parse_bson_doc(buf: &[u8]) -> Result<BTreeMap<String, String>, Error> {
    parse_bson_doc_depth(buf, 0)
}

fn parse_bson_doc_depth(buf: &[u8], depth: usize) -> Result<BTreeMap<String, String>, Error> {
    let mut pos = 4;
    let mut map = BTreeMap::new();
    while pos < buf.len().saturating_sub(1) {
        let tag = buf[pos];
        pos += 1;
        if tag == 0 {
            break;
        }
        let key = read_cstring(buf, &mut pos)?.to_string();
        let val = match tag {
            0x01 => {
                let bits = read_i64(buf, &mut pos)? as u64;
                f64::from_bits(bits).to_string()
            }
            0x02 | 0x0D | 0x0E => {
                let slen = read_i32(buf, &mut pos)?;
                if slen < 1 || pos + (slen as usize) > buf.len() {
                    return Err(Error::new("invalid BSON string length"));
                }
                let raw = &buf[pos..pos + (slen as usize) - 1];
                pos += slen as usize;
                String::from_utf8_lossy(raw).into_owned()
            }
            0x03 | 0x04 => {
                let sub_len = read_i32(buf, &mut pos)?;
                if sub_len < 5 || pos - 4 + (sub_len as usize) > buf.len() {
                    return Err(Error::new("invalid BSON embedded document"));
                }
                let end = pos - 4 + (sub_len as usize);
                let bytes = &buf[pos - 4..end];
                pos = end;
                if depth < 6
                    && let Ok(sub) = parse_bson_doc_depth(bytes, depth + 1)
                {
                    if tag == 0x04 {
                        let items: Vec<String> = sub.into_values().collect();
                        format!("[{}]", items.join(", "))
                    } else {
                        let pairs: Vec<String> =
                            sub.into_iter().map(|(k, v)| format!("{k}: {v}")).collect();
                        format!("{{{}}}", pairs.join(", "))
                    }
                } else {
                    format!("[{} bytes]", bytes.len())
                }
            }
            0x05 => {
                let blen = read_i32(buf, &mut pos)?;
                if blen < 0 || pos + 1 + (blen as usize) > buf.len() {
                    return Err(Error::new("invalid BSON binary length"));
                }
                pos += 1 + (blen as usize);
                format!("[{blen} bytes]")
            }
            0x06 | 0x0A | 0x7F | 0xFF => String::new(),
            0x07 => {
                if pos + 12 > buf.len() {
                    return Err(Error::new("invalid BSON ObjectId"));
                }
                let oid: String = buf[pos..pos + 12].iter().map(|b| format!("{b:02x}")).collect();
                pos += 12;
                oid
            }
            0x08 => {
                if pos >= buf.len() {
                    return Err(Error::new("invalid BSON bool"));
                }
                let b = buf[pos] != 0;
                pos += 1;
                b.to_string()
            }
            0x09 | 0x11 | 0x12 => read_i64(buf, &mut pos)?.to_string(),
            0x10 => read_i32(buf, &mut pos)?.to_string(),
            0x13 => {
                if pos + 16 > buf.len() {
                    return Err(Error::new("invalid BSON Decimal128"));
                }
                pos += 16;
                "[decimal128]".to_string()
            }
            _ => return Err(Error::new("unsupported BSON element tag")),
        };
        map.insert(key, val);
    }
    Ok(map)
}

fn parse_bson_stream(data: &[u8], max_docs: usize) -> Result<(Vec<String>, Vec<BTreeMap<String, String>>), Error> {
    let mut offset = 0usize;
    let mut keys = BTreeSet::new();
    let mut docs = Vec::new();
    while offset + 5 <= data.len() && docs.len() < max_docs {
        let len = i32::from_le_bytes([
            data[offset],
            data[offset + 1],
            data[offset + 2],
            data[offset + 3],
        ]);
        if len < 5 || offset + (len as usize) > data.len() || (len as usize) > MAX_BSON_DOC_BYTES {
            break;
        }
        let slice = &data[offset..offset + (len as usize)];
        let doc = parse_bson_doc(slice)?;
        for k in doc.keys() {
            keys.insert(k.clone());
        }
        docs.push(doc);
        offset += len as usize;
    }
    Ok((keys.into_iter().collect(), docs))
}

fn bson_to_markdown(data: &[u8]) -> Result<String, Error> {
    let (keys, docs) = parse_bson_stream(data, 100)?;
    let mut md = String::from("# MongoDB BSON Dump (`.bson`)\n\n");
    md.push_str(&format!("- **Documents (sampled):** {}\n", docs.len()));
    md.push_str(&format!("- **Fields:** {}\n\n", keys.len()));
    if !keys.is_empty() && !docs.is_empty() {
        md.push('|');
        for k in &keys {
            md.push_str(&format!(" {} |", k.replace('|', "\\|")));
        }
        md.push_str("\n|");
        for _ in &keys {
            md.push_str(" --- |");
        }
        md.push('\n');
        for doc in docs.iter().take(50) {
            md.push('|');
            for k in &keys {
                let v = doc.get(k).map(String::as_str).unwrap_or("");
                md.push_str(&format!(" {} |", v.replace('|', "\\|").replace('\n', " ")));
            }
            md.push('\n');
        }
    }
    Ok(md)
}

fn open_bson_workbook(data: &[u8]) -> Result<Opened, Error> {
    let (keys, docs) = parse_bson_stream(data, MAX_BSON_DOCS)?;
    crate::workbook_assembly::assemble(|tpl| {
        let mut sheets = vec![(
            "概要".to_string(),
            crate::workbook_assembly::table_sheet(
                tpl,
                vec![
                    vec![text_cell("項目"), text_cell("値")],
                    vec![text_cell("Format"), text_cell("MongoDB BSON (.bson)")],
                    vec![
                        text_cell("Documents"),
                        ibis_doc_model::CellValue::Number(docs.len() as f64),
                    ],
                    vec![
                        text_cell("Fields"),
                        ibis_doc_model::CellValue::Number(keys.len() as f64),
                    ],
                ],
            )?,
        )];
        if !keys.is_empty() {
            let mut rows = Vec::with_capacity(docs.len() + 1);
            rows.push(keys.iter().map(|k| text_cell(k)).collect());
            for doc in &docs {
                rows.push(
                    keys.iter()
                        .map(|k| text_cell(doc.get(k).map(String::as_str).unwrap_or("")))
                        .collect(),
                );
            }
            sheets.push((
                "ドキュメント".to_string(),
                crate::workbook_assembly::table_sheet(tpl, rows)?,
            ));
        }
        Ok(sheets)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_bson() -> Vec<u8> {
        let mut body = Vec::new();
        // string "name" = "sorane"
        body.push(0x02);
        body.extend_from_slice(b"name\0");
        body.extend_from_slice(&(7i32).to_le_bytes());
        body.extend_from_slice(b"sorane\0");
        // int32 "count" = 42
        body.push(0x10);
        body.extend_from_slice(b"count\0");
        body.extend_from_slice(&(42i32).to_le_bytes());
        body.push(0x00);
        let total = (4 + body.len()) as i32;
        let mut doc = total.to_le_bytes().to_vec();
        doc.extend_from_slice(&body);
        doc
    }

    #[test]
    fn sniffs_and_opens_bson_pst_ese() {
        let bson = sample_bson();
        assert!(is_bson(&bson));
        let md = to_markdown(&bson).unwrap();
        assert!(md.contains("sorane") && md.contains("42"));
        let wb = open_workbook(&bson).unwrap();
        assert_eq!(wb.presentation.slides.len(), 2);

        let mut pst = vec![0u8; 32];
        pst[..4].copy_from_slice(b"!BDN");
        pst[10] = 0x17;
        assert!(is_pst(&pst));
        assert!(to_markdown(&pst).unwrap().contains("Unicode"));

        let mut ese = vec![0u8; 32];
        ese[4..8].copy_from_slice(&ESE_MAGIC);
        assert!(is_ese(&ese));
        assert!(to_markdown(&ese).unwrap().contains("Windows ESE"));
    }
}
