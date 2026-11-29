// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/249)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use ibis_ooxml::zip::{EntryMeta, Writer};

#[test]
fn a_part_that_expands_past_the_limit_is_skipped_and_the_rest_is_read() {
    let mut z = Writer::new();
    // About 33 KB of deflate that expands to 33 MiB (an entry may declare up to 4 GiB).
    z.add("Index/AAA-Huge.iwa", EntryMeta::new(), &vec![0u8; 33 << 20]).unwrap();
    z.add("Index/Document.iwa", EntryMeta::new(), b"\x0a\x0bhello world").unwrap();
    let data = z.finish().unwrap();
    assert!(data.len() < 1 << 20);
    let summary = ibis_formats::iwork::inspect_iwork(&data).unwrap();
    assert!(summary.extracted_texts.iter().any(|t| t.contains("hello world")), "{:?}", summary.extracted_texts);
}
