// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Many sheet records of a binary workbook may name one sheet part: the part
//! is read and converted once, not once per record.
use ibis_ooxml::zip::{EntryMeta, Writer};

fn rec(out: &mut Vec<u8>, id: u32, body: &[u8]) {
    if id < 0x80 {
        out.push(id as u8);
    } else {
        out.push((id & 0x7F) as u8 | 0x80);
        out.push((id >> 7) as u8);
    }
    let mut n = body.len();
    loop {
        let b = (n & 0x7F) as u8;
        n >>= 7;
        if n == 0 {
            out.push(b);
            break;
        }
        out.push(b | 0x80);
    }
    out.extend_from_slice(body);
}

fn wstr(s: &str) -> Vec<u8> {
    let mut v = (s.encode_utf16().count() as u32).to_le_bytes().to_vec();
    for c in s.encode_utf16() {
        v.extend_from_slice(&c.to_le_bytes());
    }
    v
}

/// A workbook whose `sheets` records (BrtBundleSh) all name `rId1`, one sheet
/// part of `sheet_bytes` bytes of empty records.
fn workbook(sheets: usize, sheet_bytes: usize) -> Vec<u8> {
    let mut wb = Vec::new();
    for i in 0..sheets {
        let mut b = 0u32.to_le_bytes().to_vec();
        b.extend((i as u32 + 1).to_le_bytes());
        b.extend(wstr("rId1"));
        b.extend(wstr(&format!("S{i}")));
        rec(&mut wb, 156, &b);
    }
    let mut sheet = Vec::new();
    while sheet.len() < sheet_bytes {
        rec(&mut sheet, 1, &[]);
    }
    let rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.bin"/></Relationships>"#;
    let root = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.bin"/></Relationships>"#;
    let types = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="bin" ContentType="application/vnd.ms-excel.sheet.binary.macroEnabled.main"/></Types>"#;
    let mut z = Writer::new();
    z.add("[Content_Types].xml", EntryMeta::new(), types.as_bytes()).unwrap();
    z.add("_rels/.rels", EntryMeta::new(), root.as_bytes()).unwrap();
    z.add("xl/workbook.bin", EntryMeta::new(), &wb).unwrap();
    z.add("xl/_rels/workbook.bin.rels", EntryMeta::new(), rels.as_bytes()).unwrap();
    z.add("xl/worksheets/sheet1.bin", EntryMeta::new(), &sheet).unwrap();
    z.finish().unwrap()
}

#[test]
fn sheets_naming_one_part_are_still_listed() {
    let p = ibis_formats::read(&workbook(3, 64)).unwrap();
    let names: Vec<_> = p.slides.iter().map(|s| s.name.clone().unwrap_or_default()).collect();
    assert_eq!(names, ["S0", "S1", "S2"]);
}

#[test]
fn a_shared_sheet_part_is_converted_once() {
    // Before: every record read and converted the 2 MiB part again (about 70 ms
    // each in a debug build, so minutes for these 3000 records).
    let data = workbook(3000, 2 << 20);
    let t = std::time::Instant::now();
    ibis_formats::xlsb_to_xlsx(&data).unwrap();
    assert!(t.elapsed() < std::time::Duration::from_secs(20), "took {:?}", t.elapsed());
}
