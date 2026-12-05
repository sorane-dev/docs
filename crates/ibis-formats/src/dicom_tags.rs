// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/246)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::Tag;

/// What kind of information a tag holds, for the table in the medical image dialog (K0103).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagCategory {
    Patient,
    Institution,
    Date,
    Device,
    Other,
}

/// One element of a DICOM file as the tag table shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct TagInfo {
    pub tag: Tag,
    /// The standard keyword (`PatientName`), or empty for a private or unknown tag.
    pub name: String,
    /// The value representation (`PN`, `DA`, ...).
    pub vr: String,
    /// The value as text, cut at 40 characters (`(binary)` for pixel data and the like).
    pub value: String,
    pub category: TagCategory,
    /// The tag may identify a person or a place (patient, institution, dates, names of people).
    pub may_identify: bool,
    /// The tag is always taken out ([`super::DEFAULT_PII_TAGS`]; the dates when asked).
    pub always_stripped: bool,
}

/// The category of `tag` (by its place in the standard).
pub fn tag_category(tag: Tag, vr: &str) -> TagCategory {
    match (tag.0, tag.1) {
        (0x0010, _) => TagCategory::Patient,
        (0x0008, 0x0080 | 0x0081 | 0x0090 | 0x0092 | 0x0094 | 0x1040 | 0x1048 | 0x1050 | 0x1060 | 0x1070) => TagCategory::Institution,
        (0x0008, 0x0070 | 0x1010 | 0x1090) | (0x0018, _) | (0x0050, _) => TagCategory::Device,
        _ if matches!(vr, "DA" | "TM" | "DT") => TagCategory::Date,
        _ => TagCategory::Other,
    }
}
