// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/249)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use ibis_ooxml::cfb::{Item, write};
/// One 8 MB stream of text-like UTF-16 and `n` other streams whose directory entries are patched to the same sectors.
fn shared(n: usize, big_name: &str) -> Vec<u8> {
    let mut big = Vec::new();
    while big.len() < 8 * 1024 * 1024 - 64 { for c in "Label text ".encode_utf16() { big.extend_from_slice(&c.to_le_bytes()); } big.extend_from_slice(&[0, 0]); }
    let mut items = vec![Item::stream(big_name, big.clone())];
    for i in 0..n { items.push(Item::stream(&format!("S{i:05}"), vec![1u8; 8])); }
    let mut f = write(&items);
    let find = |f: &[u8], name: &str| -> Option<usize> {
        let u: Vec<u8> = name.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        (0..f.len().saturating_sub(128)).step_by(128).find(|&o| f[o..].starts_with(&u) && f[o + 64] as usize == u.len() + 2)
    };
    let b = find(&f, big_name).expect("big entry");
    let (start, size) = (f[b + 116..b + 120].to_vec(), f[b + 120..b + 128].to_vec());
    for i in 0..n {
        let e = find(&f, &format!("S{i:05}")).expect("entry");
        f[e + 116..e + 120].copy_from_slice(&start);
        f[e + 120..e + 128].copy_from_slice(&size);
    }
    f
}

#[test]
fn streams_that_share_their_sectors_are_read_only_up_to_the_total_limit() {
    // 300 directory entries all pointing at one 8 MB stream: 2.4 GB of reads (about 96 s in a debug build) before the limit.
    let data = shared(300, "VisioDocument");
    let start = std::time::Instant::now();
    let summary = ibis_formats::vsd::inspect_vsd(&data).unwrap();
    assert_eq!(summary.stream_count, 301);
    assert!(start.elapsed() < std::time::Duration::from_secs(30), "{:?}", start.elapsed());
}
