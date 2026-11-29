// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/249)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use ibis_ooxml::zip::{EntryMeta, Writer};

/// A document that names one page part `pages` times.
fn ofd(pages: usize) -> Vec<u8> {
    let list: String = (0..pages).map(|i| format!(r#"<ofd:Page ID="{i}" BaseLoc="Pages/Page_0/Content.xml"/>"#)).collect();
    let ns = r#"xmlns:ofd="http://www.ofdspec.org/2016""#;
    let mut z = Writer::new();
    z.add("OFD.xml", EntryMeta::new(), format!(r#"<ofd:OFD {ns}><ofd:DocBody><ofd:DocRoot>Doc_0/Document.xml</ofd:DocRoot></ofd:DocBody></ofd:OFD>"#).as_bytes()).unwrap();
    z.add("Doc_0/Document.xml", EntryMeta::new(), format!(r#"<ofd:Document {ns}><ofd:CommonData><ofd:PageArea><ofd:PhysicalBox>0 0 210 297</ofd:PhysicalBox></ofd:PageArea></ofd:CommonData><ofd:Pages>{list}</ofd:Pages></ofd:Document>"#).as_bytes()).unwrap();
    z.add("Doc_0/Pages/Page_0/Content.xml", EntryMeta::new(), format!(r#"<ofd:Page {ns}><ofd:Area><ofd:PhysicalBox>0 0 100 150</ofd:PhysicalBox></ofd:Area></ofd:Page>"#).as_bytes()).unwrap();
    z.finish().unwrap()
}

#[test]
fn a_page_part_named_again_is_a_page_again_with_its_area() {
    let c = ibis_ofd::OfdContainer::from_bytes(ofd(3)).unwrap();
    assert_eq!(c.page_count(), 3);
}

#[test]
fn a_document_that_lists_too_many_pages_is_refused() {
    let error = ibis_ofd::OfdContainer::from_bytes(ofd(100_001)).err().expect("refused");
    assert!(error.to_string().contains("pages"), "{error}");
}
