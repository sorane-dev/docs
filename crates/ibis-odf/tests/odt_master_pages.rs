// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/249)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use ibis_ooxml::zip::{EntryMeta, STORED, Writer, crc32};

const MIME: &[u8] = b"application/vnd.oasis.opendocument.text";
const NS: &str = r#"xmlns:o="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:t="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:st="urn:oasis:names:tc:opendocument:xmlns:style:1.0""#;

/// Paragraphs whose styles name `names` master pages no master page has: each name is the first master page (with its header).
fn odt(names: usize) -> Vec<u8> {
    let auto: String = (0..names).map(|i| format!(r#"<st:style st:name="P{i}" st:family="paragraph" st:master-page-name="Missing{i}"/>"#)).collect();
    let body: String = (0..names).map(|i| format!(r#"<t:p t:style-name="P{i}">本文{i}</t:p>"#)).collect();
    let content = format!(r#"<o:document-content {NS} o:version="1.3"><o:automatic-styles>{auto}</o:automatic-styles><o:body><o:text>{body}</o:text></o:body></o:document-content>"#);
    let styles = format!(
        r#"<o:document-styles {NS} o:version="1.3"><o:master-styles><st:master-page st:name="Standard"><st:header><t:p>ヘッダー<t:s t:c="1000"/></t:p></st:header></st:master-page></o:master-styles></o:document-styles>"#
    );
    let mut zip = Writer::new();
    zip.add_raw("mimetype", EntryMeta::new(), STORED, crc32(MIME), MIME.len(), MIME).unwrap();
    zip.add("content.xml", EntryMeta::new(), content.as_bytes()).unwrap();
    zip.add("styles.xml", EntryMeta::new(), styles.as_bytes()).unwrap();
    zip.finish().unwrap()
}

#[test]
fn master_page_names_that_fall_back_to_one_master_page_share_its_header() {
    let docx = ibis_odf::import_odt_to_docx_bytes(&odt(200)).unwrap();
    let archive = ibis_formats::zip::Archive::new(&docx).unwrap();
    let headers: Vec<String> = archive.names().into_iter().filter(|n| n.starts_with("word/header") && n.ends_with(".xml")).collect();
    // The header is written once, not once per name (a small file would otherwise expand without bound).
    assert_eq!(headers, ["word/header1.xml"]);
    let document = String::from_utf8(archive.read("word/document.xml").unwrap().unwrap()).unwrap();
    assert!(document.contains("本文199"));
    assert!(!document.contains("rIdHdr2"));
}
