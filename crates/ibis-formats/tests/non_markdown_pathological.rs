// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Pathological & hostile input regression tests for non-Markdown parsers (CSV, OOXML/ZIP):
//! verifies bounded execution time and zero panics on extreme, malformed, or deeply nested inputs.

use std::time::{Duration, Instant};

#[test]
fn csv_pathological_inputs_complete_quickly_without_panic() {
    let budget = Duration::from_secs(10);

    // 1. 50,000-row CSV
    let mut rows_50k = String::with_capacity(50_000 * 24);
    rows_50k.push_str("id,name,amount\n");
    for i in 0..50_000 {
        rows_50k.push_str(&format!("{i},item_{i},{}.00\n", i % 997));
    }

    // 2. 500-column wide CSV
    let mut wide_500 = (0..500).map(|c| format!("col_{c}")).collect::<Vec<_>>().join(",");
    wide_500.push('\n');
    wide_500.push_str(&(0..500).map(|c| c.to_string()).collect::<Vec<_>>().join(","));
    wide_500.push('\n');

    // 3. Unclosed quotes + mixed CRLF/LF + UTF-8 BOM
    let unclosed_quotes = format!(
        "\u{FEFF}a,b,c\r\n\"unclosed,field,here\nnext,line,ok\r\n{}",
        "\"x,".repeat(5000)
    );

    for (name, bytes) in [
        ("50k_rows", rows_50k.into_bytes()),
        ("500_cols", wide_500.into_bytes()),
        ("unclosed_quotes_bom_crlf", unclosed_quotes.into_bytes()),
    ] {
        let start = Instant::now();
        let res = std::panic::catch_unwind(|| ibis_formats::open(bytes));
        let elapsed = start.elapsed();
        assert!(res.is_ok(), "panic on CSV pathological case '{name}'");
        eprintln!("{:>7.1} ms  csv:{name}", elapsed.as_secs_f64() * 1000.0);
        assert!(elapsed <= budget, "CSV case '{name}' took {elapsed:?} > {budget:?}");
    }
}

fn build_zip_docx(document_xml: &str, rels_xml: &str) -> Vec<u8> {
    let mut w = ibis_ooxml::zip::Writer::new();
    w.add(
        "[Content_Types].xml",
        ibis_ooxml::zip::EntryMeta::new(),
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
        ibis_ooxml::zip::EntryMeta::new(),
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
    )
    .unwrap();
    w.add(
        "word/_rels/document.xml.rels",
        ibis_ooxml::zip::EntryMeta::new(),
        rels_xml.as_bytes(),
    )
    .unwrap();
    w.add(
        "word/document.xml",
        ibis_ooxml::zip::EntryMeta::new(),
        document_xml.as_bytes(),
    )
    .unwrap();
    w.finish().unwrap()
}

#[test]
fn ooxml_hostile_and_deeply_nested_docx_never_panics_or_hangs() {
    let budget = Duration::from_secs(5);

    // 1. Deeply nested tables (depth 120)
    let mut deep_tbl = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    );
    for _ in 0..120 {
        deep_tbl.push_str("<w:tbl><w:tr><w:tc>");
    }
    deep_tbl.push_str("<w:p><w:r><w:t>leaf</w:t></w:r></w:p>");
    for _ in 0..120 {
        deep_tbl.push_str("</w:tc></w:tr></w:tbl>");
    }
    deep_tbl.push_str("</w:body></w:document>");

    // 2. Cyclic / missing relationship targets
    let cyclic_rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="document.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="missing-target.xml"/>
</Relationships>"#;
    let simple_doc = r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>ok</w:t></w:r></w:p></w:body></w:document>"#;

    // 3. Malformed / unclosed XML
    let malformed_doc = r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>broken"#;

    // 4. Oversized attribute (1 MB)
    let big_attr = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:bookmarkStart w:id="0" w:name="{}"/><w:r><w:t>hi</w:t></w:r></w:p></w:body></w:document>"#,
        "A".repeat(1_000_000)
    );

    let default_rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#;

    for (name, bytes) in [
        ("deep_tables_120", build_zip_docx(&deep_tbl, default_rels)),
        ("cyclic_rels", build_zip_docx(simple_doc, cyclic_rels)),
        ("malformed_xml", build_zip_docx(malformed_doc, default_rels)),
        ("oversized_attr_1mb", build_zip_docx(&big_attr, default_rels)),
    ] {
        let start = Instant::now();
        let res = std::panic::catch_unwind(|| ibis_formats::open(bytes));
        let elapsed = start.elapsed();
        assert!(res.is_ok(), "panic on OOXML hostile case '{name}'");
        eprintln!("{:>7.1} ms  ooxml:{name}", elapsed.as_secs_f64() * 1000.0);
        assert!(elapsed <= budget, "OOXML case '{name}' took {elapsed:?} > {budget:?}");
    }
}
