// SPDX-License-Identifier: AGPL-3.0-only
//! A broken central directory must be rejected when the archive is opened,
//! not panic later when an untouched part is copied on save.

use ibis_ooxml::package::{Package, SaveOptions};
use ibis_ooxml::zip::{Archive, EntryMeta, Writer};
use std::sync::Arc;

fn archive() -> Vec<u8> {
    let mut w = Writer::new();
    w.add(
        "[Content_Types].xml",
        EntryMeta::new(),
        br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#,
    )
    .unwrap();
    w.add("_rels/.rels", EntryMeta::new(), br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#)
        .unwrap();
    w.finish().unwrap()
}

/// Offset of the last central directory record (the second entry).
fn last_central_record(z: &[u8]) -> usize {
    let end = z.len() - 22;
    let mut at = u32::from_le_bytes(z[end + 16..end + 20].try_into().unwrap()) as usize;
    let len = |at: usize, o: usize| u16::from_le_bytes(z[at + o..at + o + 2].try_into().unwrap()) as usize;
    at += 46 + len(at, 28) + len(at, 30) + len(at, 32);
    at
}

#[test]
fn intact_archive_round_trips_through_package_save() {
    let z = archive();
    let package = Package::open(z).unwrap();
    assert!(package.save(SaveOptions::default()).is_ok());
}

#[test]
fn rejects_a_central_record_whose_extra_field_runs_past_the_end() {
    let mut z = archive();
    let cd = last_central_record(&z);
    z[cd + 30..cd + 32].copy_from_slice(&0xfff0u16.to_le_bytes());
    assert!(Archive::new(Arc::from(z.as_slice())).is_err());
    // Previously this opened and then panicked in Writer::copy during save.
    assert!(Package::open(z).is_err());
}

#[test]
fn rejects_a_central_record_whose_comment_runs_past_the_end() {
    let mut z = archive();
    let cd = last_central_record(&z);
    z[cd + 32..cd + 34].copy_from_slice(&0xfff0u16.to_le_bytes());
    assert!(Archive::new(Arc::from(z.as_slice())).is_err());
    assert!(Package::open(z).is_err());
}
