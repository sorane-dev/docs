//! Corrupt sizes and indexes in an XLSX or DOCX (found by fuzzing): reading and saving must not overflow, and a
//! row number past Excel's limit must not make a sheet of billions of rows.

use std::path::Path;

fn fixture(rel: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)).unwrap()
}

fn patched(rel: &str, part: &str, edit: impl Fn(&str) -> String) -> Vec<u8> {
    let mut pkg = ibis_ooxml::Package::open(fixture(rel)).unwrap();
    let xml = String::from_utf8(pkg.read(part).unwrap()).unwrap();
    let edited = edit(&xml);
    assert_ne!(edited, xml, "the edit applies to {part}");
    pkg.set_bytes(part, edited.into_bytes());
    pkg.save(Default::default()).unwrap()
}

fn read_and_save(bytes: Vec<u8>) {
    let _ = ibis_formats::read(&bytes);
    let opened = ibis_formats::open(bytes).expect("opens");
    let _ = opened.source.save(&opened.presentation, ibis_formats::SaveOptions::default());
}

const SHEET: &str = "test/fixtures/machine-readability/structure.xlsx";

#[test]
fn xlsx_row_past_the_limit_is_not_read() {
    let started = std::time::Instant::now();
    read_and_save(patched(SHEET, "xl/worksheets/sheet1.xml", |x| {
        x.replacen(
            "</sheetData>",
            r#"<row r="4294967296" ht="20" customHeight="1"><c r="A4294967296"><v>1</v></c></row><row r="400000000" ht="20" customHeight="1"><c r="A400000000"><v>1</v></c></row><row r="5"><c r="ZZZZZZZZZZ5"><v>1</v></c></row></sheetData>"#,
            1,
        )
    }));
    assert!(started.elapsed() < std::time::Duration::from_secs(60), "no sheet of billions of rows");
}

#[test]
fn xlsx_huge_heights_and_widths_do_not_overflow() {
    read_and_save(patched(SHEET, "xl/worksheets/sheet1.xml", |x| {
        x.replacen(r#"<sheetFormatPr baseColWidth="8" defaultRowHeight="15" />"#, r#"<sheetFormatPr baseColWidth="1e300" defaultColWidth="1e300" defaultRowHeight="15" />"#, 1)
            .replacen(r#"<pageMargins left="0.75" right="0.75" top="1" bottom="1" header="0.5" footer="0.5" />"#, r#"<pageMargins left="1e300" right="1e300" top="1e300" bottom="1e300" header="1e300" footer="1e300" />"#, 1)
            .replacen(r#"<row r="1">"#, r#"<row r="1" ht="1e300" customHeight="1">"#, 1)
            .replacen(r#"<row r="2">"#, r#"<row r="2" ht="9e18" customHeight="1">"#, 1)
            .replacen(
                r#"<col hidden="1" width="13" customWidth="1" min="2" max="2" />"#,
                r#"<col width="1e300" customWidth="1" min="1" max="1" /><col width="1e300" customWidth="1" min="2" max="3" /><col width="5" min="4294967297" max="4" />"#,
                1,
            )
    }));
}

#[test]
fn docx_huge_font_size_does_not_overflow() {
    read_and_save(patched("test/fixtures/docx-form/k0086-word-made-styles.docx", "word/document.xml", |x| {
        let r = x.find("<w:r>").or_else(|| x.find("<w:r ")).expect("a run");
        let end = r + x[r..].find('>').unwrap() + 1;
        format!(r#"{}<w:rPr><w:sz w:val="4294967295"/><w:szCs w:val="4000000000"/></w:rPr>{}"#, &x[..end], &x[end..])
    }));
}
