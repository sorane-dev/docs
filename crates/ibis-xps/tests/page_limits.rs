// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/249)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use ibis_ooxml::zip::{EntryMeta, Writer};

/// A package whose sequence names one fixed document `docs` times, which names one page `pages` times.
fn xps(docs: usize, pages: usize) -> Vec<u8> {
    let refs: String = (0..docs).map(|_| r#"<DocumentReference Source="/Documents/1/FixedDoc.fdoc"/>"#).collect();
    let contents: String = (0..pages).map(|_| r#"<PageContent Source="Pages/1.fpage"/>"#).collect();
    let mut z = Writer::new();
    z.add("FixedDocSeq.fdseq", EntryMeta::new(), format!(r#"<FixedDocumentSequence xmlns="http://schemas.microsoft.com/xps/2005/06">{refs}</FixedDocumentSequence>"#).as_bytes()).unwrap();
    z.add("Documents/1/FixedDoc.fdoc", EntryMeta::new(), format!(r#"<FixedDocument xmlns="http://schemas.microsoft.com/xps/2005/06">{contents}</FixedDocument>"#).as_bytes()).unwrap();
    z.add("Documents/1/Pages/1.fpage", EntryMeta::new(), br#"<FixedPage xmlns="http://schemas.microsoft.com/xps/2005/06" Width="816" Height="1056"/>"#).unwrap();
    z.finish().unwrap()
}

#[test]
fn a_document_and_a_page_named_again_are_listed_again() {
    let c = ibis_xps::XpsContainer::from_bytes(xps(3, 4)).unwrap();
    assert_eq!(c.page_count(), 12);
}

#[test]
fn a_small_package_that_lists_millions_of_pages_is_refused_quickly() {
    // 2000 x 2000 = 4 million pages from about a kilobyte (took minutes and gigabytes before the limit).
    let start = std::time::Instant::now();
    let error = ibis_xps::XpsContainer::from_bytes(xps(2000, 2000)).err().expect("refused");
    assert!(error.to_string().contains("pages"), "{error}");
    assert!(start.elapsed() < std::time::Duration::from_secs(20), "{:?}", start.elapsed());
}
