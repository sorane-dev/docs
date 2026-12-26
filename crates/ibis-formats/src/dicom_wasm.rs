// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Lightweight pure-Rust DICOM Part 10 anonymizer and pixel extractor for Web/Wasm.
//!
//! Avoids pulling `dicom-object`, `dicom-dictionary-std`, `pure_jpegls`, or
//! `jxl-oxide` into the Wasm bundle while supporting in-memory PII stripping,
//! metadata extraction, ROI redaction, uncompressed/JPEG/JPEG2000 preview PNG
//! generation, and Office document embedding.

#![cfg_attr(not(target_family = "wasm"), allow(dead_code))]

use std::fmt::{self, Write as _};

use base64::Engine as _;

use crate::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Tag(pub u16, pub u16);

impl Tag {
    pub const fn group(self) -> u16 {
        self.0
    }

    pub const fn element(self) -> u16 {
        self.1
    }
}

impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({:04X},{:04X})", self.0, self.1)
    }
}

/// Most pixels decoded for a compressed preview: the same 8192 x 8192 bound as uncompressed pixel data. A few hundred
/// bytes of JPEG 2000 / JPEG XL can declare a far larger frame, and decoding it would allocate gigabytes.
const MAX_PREVIEW_PIXELS: u64 = 8192 * 8192;

pub const DEFAULT_PII_TAGS: &[(Tag, &str)] = &[
    (Tag(0x0010, 0x0010), "PatientName"),
    (Tag(0x0010, 0x0020), "PatientID"),
    (Tag(0x0010, 0x0030), "PatientBirthDate"),
    (Tag(0x0010, 0x0040), "PatientSex"),
    (Tag(0x0010, 0x1000), "OtherPatientIDs"),
    (Tag(0x0010, 0x1001), "OtherPatientNames"),
    (Tag(0x0010, 0x1040), "PatientAddress"),
    (Tag(0x0010, 0x2154), "PatientTelephoneNumbers"),
    (Tag(0x0008, 0x0050), "AccessionNumber"),
    (Tag(0x0008, 0x0080), "InstitutionName"),
    (Tag(0x0008, 0x0081), "InstitutionAddress"),
    (Tag(0x0008, 0x0090), "ReferringPhysicianName"),
    (Tag(0x0008, 0x1048), "PhysiciansOfRecord"),
    (Tag(0x0008, 0x1050), "PerformingPhysicianName"),
    (Tag(0x0008, 0x1070), "OperatorsName"),
];

const DATE_TAGS: &[(Tag, &str)] = &[
    (Tag(0x0008, 0x0020), "StudyDate"),
    (Tag(0x0008, 0x0021), "SeriesDate"),
    (Tag(0x0008, 0x0022), "AcquisitionDate"),
    (Tag(0x0008, 0x0023), "ContentDate"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RedactionRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone)]
pub struct DicomAnonymizationProfile {
    pub extra_strip_tags: Vec<Tag>,
    pub strip_dates: bool,
    pub roi_masks: Vec<RedactionRect>,
}

impl Default for DicomAnonymizationProfile {
    fn default() -> Self {
        Self {
            extra_strip_tags: Vec::new(),
            strip_dates: true,
            roi_masks: Vec::new(),
        }
    }
}

impl DicomAnonymizationProfile {
    pub fn from_json_str(json: &str) -> Result<Self, Error> {
        Self::from_json_bytes(json.as_bytes()).map(|read| read.profile)
    }

    pub fn from_json_bytes(data: &[u8]) -> Result<ProfileRead, Error> {
        let text = std::str::from_utf8(data).map_err(|e| Error::new(format!("DICOM anonymization profile is not UTF-8 text: {e}")))?;
        let text = text.trim_start_matches('\u{FEFF}');
        let v: serde_json::Value = serde_json::from_str(text).map_err(|e| Error::new(format!("DICOM anonymization profile is not JSON: {e}")))?;
        let Some(object) = v.as_object() else {
            return Err(Error::new("DICOM anonymization profile is not a JSON object"));
        };
        let mut read = ProfileRead { profile: Self::default(), names_dates: false, unreadable_tags: Vec::new() };
        if let Some(b) = object.get("strip_dates").and_then(serde_json::Value::as_bool) {
            read.profile.strip_dates = b;
            read.names_dates = true;
        }
        if let Some(tags) = object.get("extra_strip_tags").and_then(serde_json::Value::as_array) {
            for item in tags {
                match item.as_str().and_then(parse_hex_tag) {
                    Some(tag) if !read.profile.extra_strip_tags.contains(&tag) => read.profile.extra_strip_tags.push(tag),
                    Some(_) => {}
                    None => read.unreadable_tags.push(item.as_str().map_or_else(|| item.to_string(), str::to_string)),
                }
            }
        }
        if let Some(masks) = object.get("roi_masks").and_then(serde_json::Value::as_array) {
            let number = |m: &serde_json::Value, key: &str| m.get(key).and_then(serde_json::Value::as_u64).map(|n| n.min(u32::MAX as u64) as u32);
            for m in masks {
                if let (Some(x), Some(y), Some(width), Some(height)) = (number(m, "x"), number(m, "y"), number(m, "width"), number(m, "height"))
                    && width > 0
                    && height > 0
                {
                    read.profile.roi_masks.push(RedactionRect { x, y, width, height });
                }
            }
        }
        Ok(read)
    }
}

#[derive(Debug, Clone)]
pub struct ProfileRead {
    pub profile: DicomAnonymizationProfile,
    pub names_dates: bool,
    pub unreadable_tags: Vec<String>,
}

impl RedactionRect {
    pub fn clipped_to(self, size: (u32, u32)) -> Option<Self> {
        let (w, h) = size;
        if self.x >= w || self.y >= h || self.width == 0 || self.height == 0 {
            return None;
        }
        let right = (self.x as u64 + self.width as u64).min(w as u64) as u32;
        let bottom = (self.y as u64 + self.height as u64).min(h as u64) as u32;
        Some(Self { x: self.x, y: self.y, width: right - self.x, height: bottom - self.y })
    }
}

fn parse_hex_tag(s: &str) -> Option<Tag> {
    let cleaned = s.trim().trim_start_matches('(').trim_end_matches(')');
    if let Some((g, e)) = cleaned.split_once(',') {
        let group = u16::from_str_radix(g.trim().trim_start_matches("0x"), 16).ok()?;
        let elem = u16::from_str_radix(e.trim().trim_start_matches("0x"), 16).ok()?;
        return Some(Tag(group, elem));
    }
    if cleaned.len() == 8 && cleaned.chars().all(|c| c.is_ascii_hexdigit()) {
        let group = u16::from_str_radix(&cleaned[..4], 16).ok()?;
        let elem = u16::from_str_radix(&cleaned[4..], 16).ok()?;
        return Some(Tag(group, elem));
    }
    None
}

pub fn parse_tag_list(text: &str) -> (Vec<Tag>, Vec<String>) {
    let mut tags = Vec::new();
    let mut unreadable = Vec::new();
    for piece in text.split(|c: char| c.is_whitespace() || c == ';') {
        let piece = piece.trim();
        if piece.is_empty() {
            continue;
        }
        match parse_hex_tag(piece) {
            Some(tag) if !tags.contains(&tag) => tags.push(tag),
            Some(_) => {}
            None => unreadable.push(piece.to_string()),
        }
    }
    (tags, unreadable)
}

pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || &png[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    Some((
        u32::from_be_bytes(png[16..20].try_into().ok()?),
        u32::from_be_bytes(png[20..24].try_into().ok()?),
    ))
}

#[derive(Debug, Clone)]
pub struct DicomNonDiagnosticAsset {
    pub anonymized_dcm: Vec<u8>,
    pub stripped_tags: Vec<String>,
    pub metadata_rows: Vec<(String, String)>,
    pub png_bytes: Option<Vec<u8>>,
    pub warnings: Vec<String>,
    pub burned_in: bool,
}

pub fn is_dicom(data: &[u8]) -> bool {
    data.len() >= 132 && &data[128..132] == b"DICM"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Endian {
    Little,
    Big,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VrMode {
    Explicit,
    Implicit,
}

#[derive(Debug, Clone)]
struct RawElement<'a> {
    tag: Tag,
    vr: Option<[u8; 2]>,
    raw_slice: &'a [u8],
    value: &'a [u8],
}

fn read_u16(bytes: &[u8], off: usize, endian: Endian) -> Option<u16> {
    let slice: [u8; 2] = bytes.get(off..off + 2)?.try_into().ok()?;
    Some(match endian {
        Endian::Little => u16::from_le_bytes(slice),
        Endian::Big => u16::from_be_bytes(slice),
    })
}

fn read_u32(bytes: &[u8], off: usize, endian: Endian) -> Option<u32> {
    let slice: [u8; 4] = bytes.get(off..off + 4)?.try_into().ok()?;
    Some(match endian {
        Endian::Little => u32::from_le_bytes(slice),
        Endian::Big => u32::from_be_bytes(slice),
    })
}

fn is_long_explicit_vr(vr: [u8; 2]) -> bool {
    matches!(
        &vr,
        b"OB" | b"OD" | b"OF" | b"OL" | b"OV" | b"OW" | b"SQ" | b"SV" | b"UC" | b"UN" | b"UR" | b"UT" | b"UV"
    )
}

fn find_delimitation_end(data: &[u8], start: usize, endian: Endian) -> Option<(usize, usize)> {
    // Scan for Sequence Delimitation Item (FFFE,E0DD) with length 0, respecting nested undefined-length items/sequences.
    let mut pos = start;
    let mut depth: usize = 0;
    while pos + 8 <= data.len() {
        let g = read_u16(data, pos, endian)?;
        let e = read_u16(data, pos + 2, endian)?;
        if g == 0xFFFE && e == 0xE0DD {
            let len = read_u32(data, pos + 4, endian)?;
            if len == 0 {
                if depth == 0 {
                    return Some((pos, pos + 8));
                }
                depth -= 1;
                pos += 8;
                continue;
            }
        } else if g == 0xFFFE && e == 0xE000 {
            let len = read_u32(data, pos + 4, endian)?;
            pos += 8;
            if len == 0xFFFF_FFFF {
                depth += 1;
            } else {
                pos = pos.checked_add(len as usize)?;
            }
            continue;
        } else if g == 0xFFFE && e == 0xE00D {
            let len = read_u32(data, pos + 4, endian)?;
            if len == 0 && depth > 0 {
                depth -= 1;
                pos += 8;
                continue;
            }
        }
        // Inside an undefined-length sequence item, elements are encoded normally; advance by 2 bytes if scanning heuristically
        // when inside a nested SQ, or parse element header when not in item delimiters.
        if depth == 0 {
            // Encapsulated pixel data or top-level sequence: if not FFFE item, advance carefully.
            pos += 2;
        } else {
            // Parse regular element inside item to skip its payload safely.
            let vr_bytes = data.get(pos + 4..pos + 6);
            if let Some(vr) = vr_bytes
                && vr[0].is_ascii_uppercase()
                && vr[1].is_ascii_uppercase()
            {
                let vr_arr = [vr[0], vr[1]];
                if is_long_explicit_vr(vr_arr) {
                    let len = read_u32(data, pos + 8, endian)?;
                    pos += 12;
                    if len == 0xFFFF_FFFF {
                        depth += 1;
                    } else {
                        pos = pos.checked_add(len as usize)?;
                    }
                } else {
                    let len = read_u16(data, pos + 6, endian)? as usize;
                    pos = pos + 8 + len;
                }
            } else {
                let len = read_u32(data, pos + 4, endian)?;
                pos += 8;
                if len == 0xFFFF_FFFF {
                    depth += 1;
                } else {
                    pos = pos.checked_add(len as usize)?;
                }
            }
        }
    }
    None
}

fn parse_next_element<'a>(
    data: &'a [u8],
    pos: usize,
    endian: Endian,
    vr_mode: VrMode,
) -> Result<Option<(RawElement<'a>, usize)>, Error> {
    if pos >= data.len() {
        return Ok(None);
    }
    if pos + 8 > data.len() {
        return Err(Error::new("DICOM 要素ヘッダが途中で切れています"));
    }
    let group = read_u16(data, pos, endian).ok_or_else(|| Error::new("DICOM グループ番号の読み取りに失敗しました"))?;
    let elem = read_u16(data, pos + 2, endian).ok_or_else(|| Error::new("DICOM 要素番号の読み取りに失敗しました"))?;
    let tag = Tag(group, elem);

    if vr_mode == VrMode::Explicit && group != 0xFFFE {
        let vr = [data[pos + 4], data[pos + 5]];
        if is_long_explicit_vr(vr) {
            let len = read_u32(data, pos + 8, endian)
                .ok_or_else(|| Error::new("DICOM 要素長 (32bit) が途中で切れています"))?;
            let val_start = pos + 12;
            if len == 0xFFFF_FFFF {
                let (val_end, next_pos) = find_delimitation_end(data, val_start, endian)
                    .ok_or_else(|| Error::new("DICOM 未定義長要素の終端が見つかりません"))?;
                return Ok(Some((
                    RawElement {
                        tag,
                        vr: Some(vr),
                        raw_slice: &data[pos..next_pos],
                        value: &data[val_start..val_end],
                    },
                    next_pos,
                )));
            }
            let val_end = val_start
                .checked_add(len as usize)
                .filter(|&e| e <= data.len())
                .ok_or_else(|| Error::new("DICOM 要素のデータ長がファイル範囲外です"))?;
            return Ok(Some((
                RawElement {
                    tag,
                    vr: Some(vr),
                    raw_slice: &data[pos..val_end],
                    value: &data[val_start..val_end],
                },
                val_end,
            )));
        }
        let len = read_u16(data, pos + 6, endian)
            .ok_or_else(|| Error::new("DICOM 要素長 (16bit) が途中で切れています"))? as usize;
        let val_start = pos + 8;
        let val_end = val_start
            .checked_add(len)
            .filter(|&e| e <= data.len())
            .ok_or_else(|| Error::new("DICOM 要素のデータ長がファイル範囲外です"))?;
        return Ok(Some((
            RawElement {
                tag,
                vr: Some(vr),
                raw_slice: &data[pos..val_end],
                value: &data[val_start..val_end],
            },
            val_end,
        )));
    }

    let len = read_u32(data, pos + 4, endian)
        .ok_or_else(|| Error::new("DICOM 暗黙 VR 要素長が途中で切れています"))?;
    let val_start = pos + 8;
    if len == 0xFFFF_FFFF {
        let (val_end, next_pos) = find_delimitation_end(data, val_start, endian)
            .ok_or_else(|| Error::new("DICOM 未定義長要素の終端が見つかりません"))?;
        return Ok(Some((
            RawElement {
                tag,
                vr: None,
                raw_slice: &data[pos..next_pos],
                value: &data[val_start..val_end],
            },
            next_pos,
        )));
    }
    let val_end = val_start
        .checked_add(len as usize)
        .filter(|&e| e <= data.len())
        .ok_or_else(|| Error::new("DICOM 暗黙 VR 要素のデータ長がファイル範囲外です"))?;
    Ok(Some((
        RawElement {
            tag,
            vr: None,
            raw_slice: &data[pos..val_end],
            value: &data[val_start..val_end],
        },
        val_end,
    )))
}

fn element_str(el: &RawElement<'_>) -> Option<String> {
    let s = String::from_utf8_lossy(el.value);
    let trimmed = s.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn element_u32(el: &RawElement<'_>, endian: Endian) -> Option<u32> {
    match el.vr.as_ref() {
        Some(b"US") if el.value.len() >= 2 => read_u16(el.value, 0, endian).map(u32::from),
        Some(b"SS") if el.value.len() >= 2 => {
            let s = read_u16(el.value, 0, endian)? as i16;
            u32::try_from(s).ok()
        }
        Some(b"UL") if el.value.len() >= 4 => read_u32(el.value, 0, endian),
        Some(b"SL") if el.value.len() >= 4 => {
            let s = read_u32(el.value, 0, endian)? as i32;
            u32::try_from(s).ok()
        }
        None if el.value.len() == 2 => read_u16(el.value, 0, endian).map(u32::from),
        None if el.value.len() == 4 => read_u32(el.value, 0, endian),
        _ => element_str(el).and_then(|s| s.parse::<u32>().ok()),
    }
}

fn element_display_value(el: &RawElement<'_>, endian: Endian) -> Option<String> {
    if matches!(el.vr.as_ref(), Some(b"US") | Some(b"SS") | Some(b"UL") | Some(b"SL")) {
        return element_u32(el, endian).map(|v| v.to_string());
    }
    if el.vr.is_none() && (el.value.len() == 2 || el.value.len() == 4) && !el.value.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        return element_u32(el, endian).map(|v| v.to_string());
    }
    element_str(el)
}

fn extract_encapsulated_frame(value: &[u8], endian: Endian) -> Option<Vec<u8>> {
    // Encapsulated pixel data starts with a Basic Offset Table item (FFFE,E000), followed by one or more fragment items.
    let mut pos = 0;
    let mut first = true;
    let mut frame = Vec::new();
    while pos + 8 <= value.len() {
        let g = read_u16(value, pos, endian)?;
        let e = read_u16(value, pos + 2, endian)?;
        let len = read_u32(value, pos + 4, endian)? as usize;
        pos += 8;
        if g == 0xFFFE && e == 0xE0DD {
            break;
        }
        if g != 0xFFFE || e != 0xE000 || pos + len > value.len() {
            break;
        }
        if first {
            first = false;
        } else {
            frame.extend_from_slice(&value[pos..pos + len]);
        }
        pos += len;
    }
    if frame.is_empty() { None } else { Some(frame) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalCodecKind {
    JpegLs,
    JpegXl,
}

/// Inspect a DICOM Part 10 buffer on WASM; when its `TransferSyntaxUID` uses
/// JPEG-LS (`1.2.840.10008.1.2.4.80`/`.81`) or JPEG XL (`1.2.840.10008.1.2.4.110`/`.111`/`.112`),
/// extract the raw/encapsulated pixel bitstream so `www/codec-worker.ts` can decode it off-thread.
pub fn extract_external_codec_frame(data: &[u8]) -> Option<(ExternalCodecKind, Vec<u8>)> {
    if !is_dicom(data) {
        return None;
    }
    let mut pos = 132usize;
    let mut ts_uid = "1.2.840.10008.1.2.1".to_string();
    while pos < data.len() {
        let Ok(Some((el, next_pos))) = parse_next_element(data, pos, Endian::Little, VrMode::Explicit) else {
            break;
        };
        if el.tag.group() != 0x0002 {
            break;
        }
        if el.tag == Tag(0x0002, 0x0010)
            && let Some(s) = element_str(&el)
        {
            ts_uid = s;
        }
        pos = next_pos;
    }
    let kind = if is_jpegls_ts(&ts_uid) {
        ExternalCodecKind::JpegLs
    } else if is_jxl_ts(&ts_uid) {
        ExternalCodecKind::JpegXl
    } else {
        return None;
    };
    let (endian, vr_mode) = match ts_uid.as_str() {
        "1.2.840.10008.1.2" => (Endian::Little, VrMode::Implicit),
        "1.2.840.10008.1.2.2" => (Endian::Big, VrMode::Explicit),
        _ => (Endian::Little, VrMode::Explicit),
    };
    while pos < data.len() {
        let Ok(Some((el, next_pos))) = parse_next_element(data, pos, endian, vr_mode) else {
            break;
        };
        if el.tag == Tag(0x7FE0, 0x0010) {
            let frame = extract_encapsulated_frame(el.value, endian)
                .unwrap_or_else(|| el.value.to_vec());
            return (!frame.is_empty()).then_some((kind, frame));
        }
        pos = next_pos;
    }
    None
}

pub fn anonymize_and_extract(
    data: &[u8],
    profile: &DicomAnonymizationProfile,
) -> Result<DicomNonDiagnosticAsset, Error> {
    anonymize_and_extract_with_decoded_png(data, profile, None)
}

pub fn anonymize_and_extract_with_decoded_png(
    data: &[u8],
    profile: &DicomAnonymizationProfile,
    decoded_frame_png: Option<&[u8]>,
) -> Result<DicomNonDiagnosticAsset, Error> {
    if !is_dicom(data) {
        return Err(Error::new("DICOM Part 10 ヘッダ (DICM) が見つかりません"));
    }

    let mut pos = 132usize;
    let mut meta_elements: Vec<RawElement<'_>> = Vec::new();
    let mut ts_uid = "1.2.840.10008.1.2.1".to_string();

    while pos < data.len() {
        let Some((el, next_pos)) = parse_next_element(data, pos, Endian::Little, VrMode::Explicit)? else {
            break;
        };
        if el.tag.group() != 0x0002 {
            break;
        }
        if el.tag == Tag(0x0002, 0x0010)
            && let Some(s) = element_str(&el)
        {
            ts_uid = s;
        }
        if el.tag != Tag(0x0002, 0x0000) {
            meta_elements.push(el);
        }
        pos = next_pos;
    }

    let (endian, vr_mode) = match ts_uid.as_str() {
        "1.2.840.10008.1.2" => (Endian::Little, VrMode::Implicit),
        "1.2.840.10008.1.2.2" => (Endian::Big, VrMode::Explicit),
        _ => (Endian::Little, VrMode::Explicit),
    };

    let mut dataset_elements: Vec<RawElement<'_>> = Vec::new();
    while pos < data.len() {
        let Some((el, next_pos)) = parse_next_element(data, pos, endian, vr_mode)? else {
            break;
        };
        dataset_elements.push(el);
        pos = next_pos;
    }

    let mut stripped_tags = Vec::new();
    let mut kept_dataset: Vec<RawElement<'_>> = Vec::with_capacity(dataset_elements.len());
    for el in dataset_elements {
        if let Some(&(_, name)) = DEFAULT_PII_TAGS.iter().find(|&&(t, _)| t == el.tag) {
            stripped_tags.push(name.to_string());
            continue;
        }
        if profile.strip_dates
            && let Some(&(_, name)) = DATE_TAGS.iter().find(|&&(t, _)| t == el.tag)
        {
            stripped_tags.push(name.to_string());
            continue;
        }
        if profile.extra_strip_tags.contains(&el.tag) {
            stripped_tags.push(format!("{}", el.tag));
            continue;
        }
        kept_dataset.push(el);
    }

    let find_el = |tag: Tag| kept_dataset.iter().find(|el| el.tag == tag);

    let mut metadata_rows = Vec::new();
    for &(tag, label) in &[
        (Tag(0x0008, 0x0060), "modality"),
        (Tag(0x0008, 0x1030), "study-description"),
        (Tag(0x0008, 0x103E), "series-description"),
        (Tag(0x0018, 0x0050), "slice-thickness"),
        (Tag(0x0018, 0x0060), "kvp"),
        (Tag(0x0028, 0x0004), "photometric"),
        (Tag(0x0028, 0x0010), "rows"),
        (Tag(0x0028, 0x0011), "columns"),
        (Tag(0x0028, 0x0100), "bits-allocated"),
    ] {
        if let Some(el) = find_el(tag)
            && let Some(val) = element_display_value(el, endian)
        {
            metadata_rows.push((crate::words::text(&format!("medical.dicom.tag.{label}")), val));
        }
    }
    metadata_rows.push(("TransferSyntaxUID".to_string(), ts_uid.clone()));

    let mut warnings = Vec::new();
    let mut burned_in = false;
    if let Some(el) = find_el(Tag(0x0028, 0x0301))
        && let Some(val) = element_str(el)
        && val.eq_ignore_ascii_case("YES")
    {
        burned_in = true;
        warnings.push(crate::words::text("medical.dicom.warning.burned-in"));
    }

    let png_bytes = extract_preview_png(
        &kept_dataset,
        &ts_uid,
        endian,
        &profile.roi_masks,
        decoded_frame_png,
        &mut warnings,
    );

    let meta_body_len: usize = meta_elements.iter().map(|e| e.raw_slice.len()).sum();
    let dataset_len: usize = kept_dataset.iter().map(|e| e.raw_slice.len()).sum();
    let mut anonymized_dcm = Vec::with_capacity(132 + 12 + meta_body_len + dataset_len);
    anonymized_dcm.extend_from_slice(&data[..132]);
    // Write (0002,0000) FileMetaInformationGroupLength in Explicit VR Little Endian.
    anonymized_dcm.extend_from_slice(&0x0002u16.to_le_bytes());
    anonymized_dcm.extend_from_slice(&0x0000u16.to_le_bytes());
    anonymized_dcm.extend_from_slice(b"UL");
    anonymized_dcm.extend_from_slice(&4u16.to_le_bytes());
    anonymized_dcm.extend_from_slice(&(meta_body_len as u32).to_le_bytes());
    for el in &meta_elements {
        anonymized_dcm.extend_from_slice(el.raw_slice);
    }
    for el in &kept_dataset {
        anonymized_dcm.extend_from_slice(el.raw_slice);
    }

    Ok(DicomNonDiagnosticAsset {
        anonymized_dcm,
        stripped_tags,
        metadata_rows,
        png_bytes,
        warnings,
        burned_in,
    })
}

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
    /// The tag is always taken out ([`DEFAULT_PII_TAGS`]; the dates when asked).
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

fn standard_tag_name(tag: Tag) -> &'static str {
    if let Some(&(_, name)) = DEFAULT_PII_TAGS.iter().find(|&&(t, _)| t == tag) {
        return name;
    }
    if let Some(&(_, name)) = DATE_TAGS.iter().find(|&&(t, _)| t == tag) {
        return name;
    }
    match (tag.0, tag.1) {
        (0x0008, 0x0005) => "SpecificCharacterSet",
        (0x0008, 0x0008) => "ImageType",
        (0x0008, 0x0016) => "SOPClassUID",
        (0x0008, 0x0018) => "SOPInstanceUID",
        (0x0008, 0x0030) => "StudyTime",
        (0x0008, 0x0031) => "SeriesTime",
        (0x0008, 0x0032) => "AcquisitionTime",
        (0x0008, 0x0033) => "ContentTime",
        (0x0008, 0x0060) => "Modality",
        (0x0008, 0x0070) => "Manufacturer",
        (0x0008, 0x1010) => "StationName",
        (0x0008, 0x1030) => "StudyDescription",
        (0x0008, 0x103E) => "SeriesDescription",
        (0x0008, 0x1040) => "InstitutionalDepartmentName",
        (0x0008, 0x1090) => "ManufacturerModelName",
        (0x0010, 0x1010) => "PatientAge",
        (0x0010, 0x1020) => "PatientSize",
        (0x0010, 0x1030) => "PatientWeight",
        (0x0018, 0x0015) => "BodyPartExamined",
        (0x0018, 0x0050) => "SliceThickness",
        (0x0018, 0x0060) => "KVP",
        (0x0018, 0x1000) => "DeviceSerialNumber",
        (0x0018, 0x1020) => "SoftwareVersions",
        (0x0018, 0x1030) => "ProtocolName",
        (0x0020, 0x000D) => "StudyInstanceUID",
        (0x0020, 0x000E) => "SeriesInstanceUID",
        (0x0020, 0x0010) => "StudyID",
        (0x0020, 0x0011) => "SeriesNumber",
        (0x0020, 0x0013) => "InstanceNumber",
        (0x0028, 0x0002) => "SamplesPerPixel",
        (0x0028, 0x0004) => "PhotometricInterpretation",
        (0x0028, 0x0008) => "NumberOfFrames",
        (0x0028, 0x0010) => "Rows",
        (0x0028, 0x0011) => "Columns",
        (0x0028, 0x0030) => "PixelSpacing",
        (0x0028, 0x0100) => "BitsAllocated",
        (0x0028, 0x0101) => "BitsStored",
        (0x0028, 0x0102) => "HighBit",
        (0x0028, 0x0103) => "PixelRepresentation",
        (0x0028, 0x0301) => "BurnedInAnnotation",
        (0x0028, 0x1050) => "WindowCenter",
        (0x0028, 0x1051) => "WindowWidth",
        (0x0028, 0x1052) => "RescaleIntercept",
        (0x0028, 0x1053) => "RescaleSlope",
        (0x7FE0, 0x0010) => "PixelData",
        _ => "",
    }
}

/// The elements of the file's data set (not the file meta group), in tag order, for the table of tags to take out. Pixel data and other
/// long binary values are listed without their bytes.
pub fn list_tags(data: &[u8]) -> Result<Vec<TagInfo>, Error> {
    if !is_dicom(data) {
        return Err(Error::new("DICOM Part 10 ヘッダ (DICM) が見つかりません"));
    }

    let mut pos = 132usize;
    let mut ts_uid = "1.2.840.10008.1.2.1".to_string();
    while pos < data.len() {
        let Some((el, next_pos)) = parse_next_element(data, pos, Endian::Little, VrMode::Explicit)? else {
            break;
        };
        if el.tag.group() != 0x0002 {
            break;
        }
        if el.tag == Tag(0x0002, 0x0010)
            && let Some(s) = element_str(&el)
        {
            ts_uid = s;
        }
        pos = next_pos;
    }

    let (endian, vr_mode) = match ts_uid.as_str() {
        "1.2.840.10008.1.2" => (Endian::Little, VrMode::Implicit),
        "1.2.840.10008.1.2.2" => (Endian::Big, VrMode::Explicit),
        _ => (Endian::Little, VrMode::Explicit),
    };

    let always: Vec<Tag> = DEFAULT_PII_TAGS.iter().map(|(t, _)| *t).collect();
    let mut out = Vec::new();
    while pos < data.len() {
        let Some((el, next_pos)) = parse_next_element(data, pos, endian, vr_mode)? else {
            break;
        };
        pos = next_pos;
        let tag = el.tag;
        let vr = el
            .vr
            .and_then(|v| std::str::from_utf8(&v).ok().map(str::to_string))
            .unwrap_or_default();
        let name = standard_tag_name(tag).to_string();
        let binary = tag == Tag(0x7FE0, 0x0010)
            || matches!(vr.as_str(), "OB" | "OW" | "OF" | "OD" | "OL" | "UN" | "SQ");
        let value = if binary {
            "(binary)".to_string()
        } else {
            element_display_value(&el, endian)
                .unwrap_or_default()
                .chars()
                .take(40)
                .collect()
        };
        let category = tag_category(tag, &vr);
        let may_identify = matches!(
            category,
            TagCategory::Patient | TagCategory::Institution | TagCategory::Date
        ) || vr == "PN";
        out.push(TagInfo {
            tag,
            name,
            vr,
            value,
            category,
            may_identify,
            always_stripped: always.contains(&tag),
        });
    }
    out.sort_by_key(|t| (t.tag.0, t.tag.1));
    Ok(out)
}

fn is_uncompressed_le_ts(ts_uid: &str) -> bool {
    matches!(
        ts_uid,
        "1.2.840.10008.1.2" | "1.2.840.10008.1.2.1" | "1.2.840.10008.1.2.1.99"
    )
}

fn is_jpeg2000_ts(ts_uid: &str) -> bool {
    matches!(
        ts_uid,
        "1.2.840.10008.1.2.4.90"
            | "1.2.840.10008.1.2.4.91"
            | "1.2.840.10008.1.2.4.92"
            | "1.2.840.10008.1.2.4.93"
    )
}

fn is_jpeg_ts(ts_uid: &str) -> bool {
    matches!(ts_uid, "1.2.840.10008.1.2.4.50" | "1.2.840.10008.1.2.4.51")
}

fn is_jpegls_ts(ts_uid: &str) -> bool {
    matches!(ts_uid, "1.2.840.10008.1.2.4.80" | "1.2.840.10008.1.2.4.81")
}

fn is_jxl_ts(ts_uid: &str) -> bool {
    matches!(
        ts_uid,
        "1.2.840.10008.1.2.4.110" | "1.2.840.10008.1.2.4.111" | "1.2.840.10008.1.2.4.112"
    )
}

fn extract_preview_png(
    elements: &[RawElement<'_>],
    ts_uid: &str,
    endian: Endian,
    roi_masks: &[RedactionRect],
    decoded_frame_png: Option<&[u8]>,
    warnings: &mut Vec<String>,
) -> Option<Vec<u8>> {
    if let Some(png_bytes) = decoded_frame_png {
        if let Ok(img) = image::load_from_memory_with_format(png_bytes, image::ImageFormat::Png) {
            let rgba_img = img.to_rgba8();
            let (w, h) = rgba_img.dimensions();
            if w > 0 && h > 0 && u64::from(w) * u64::from(h) <= MAX_PREVIEW_PIXELS {
                let mut rgba = rgba_img.into_raw();
                apply_roi_masks(&mut rgba, w, h, roi_masks);
                return encode_rgba_png(w, h, &rgba);
            }
            warnings.push(crate::words::text("medical.dicom.warning.size"));
            return None;
        }
    }

    let find_el = |tag: Tag| elements.iter().find(|el| el.tag == tag);
    let pixel_el = find_el(Tag(0x7FE0, 0x0010))?;

    if is_jpeg2000_ts(ts_uid) {
        let j2k_bytes = extract_encapsulated_frame(pixel_el.value, endian)
            .unwrap_or_else(|| pixel_el.value.to_vec());
        let decoded = match j2k_rs::decode_with_pixel_limit(&j2k_bytes, MAX_PREVIEW_PIXELS) {
            Ok(d) => d,
            Err(e) => {
                warnings.push(crate::words::format("medical.dicom.warning.j2k-decode", &[("error", &e)]));
                return None;
            }
        };
        let px_count = (decoded.width as usize).checked_mul(decoded.height as usize)?;
        let mut rgba = match decoded.channels {
            1 => {
                let mut out = Vec::with_capacity(px_count * 4);
                for &g in decoded.data.iter().take(px_count) {
                    out.extend_from_slice(&[g, g, g, 255]);
                }
                out
            }
            3 => {
                let mut out = Vec::with_capacity(px_count * 4);
                for rgb in decoded.data.chunks_exact(3).take(px_count) {
                    out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
                }
                out
            }
            4 => decoded.data.into_iter().take(px_count * 4).collect(),
            other => {
                warnings.push(crate::words::format("medical.dicom.warning.j2k-channels", &[("count", &other)]));
                return None;
            }
        };
        apply_roi_masks(&mut rgba, decoded.width, decoded.height, roi_masks);
        return encode_rgba_png(decoded.width, decoded.height, &rgba);
    }

    if is_jpeg_ts(ts_uid) {
        let jpeg_bytes = extract_encapsulated_frame(pixel_el.value, endian)
            .unwrap_or_else(|| pixel_el.value.to_vec());
        if let Ok(img) = image::load_from_memory_with_format(&jpeg_bytes, image::ImageFormat::Jpeg) {
            let rgba_img = img.to_rgba8();
            let (w, h) = rgba_img.dimensions();
            let mut rgba = rgba_img.into_raw();
            apply_roi_masks(&mut rgba, w, h, roi_masks);
            return encode_rgba_png(w, h, &rgba);
        }
        warnings.push(crate::words::format("medical.dicom.warning.compressed", &[("ts_uid", &ts_uid)]));
        return None;
    }

    if !is_uncompressed_le_ts(ts_uid) {
        warnings.push(crate::words::format("medical.dicom.warning.compressed", &[("ts_uid", &ts_uid)]));
        return None;
    }

    let rows = find_el(Tag(0x0028, 0x0010)).and_then(|e| element_u32(e, endian))?;
    let cols = find_el(Tag(0x0028, 0x0011)).and_then(|e| element_u32(e, endian))?;
    let bits = find_el(Tag(0x0028, 0x0100)).and_then(|e| element_u32(e, endian)).unwrap_or(8);
    let samples = find_el(Tag(0x0028, 0x0002)).and_then(|e| element_u32(e, endian)).unwrap_or(1);
    let photometric = find_el(Tag(0x0028, 0x0004))
        .and_then(element_str)
        .unwrap_or_else(|| "MONOCHROME2".to_string());

    if rows == 0 || cols == 0 || rows > 8192 || cols > 8192 {
        warnings.push(crate::words::text("medical.dicom.warning.size"));
        return None;
    }

    let raw = pixel_el.value;
    let px_count = (rows as usize).checked_mul(cols as usize)?;
    let mut rgba: Vec<u8> = if samples == 3 && bits == 8 {
        let needed = px_count.checked_mul(3)?;
        if raw.len() < needed {
            return None;
        }
        let mut out = Vec::with_capacity(px_count * 4);
        for chunk in raw[..needed].chunks_exact(3) {
            out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
        }
        out
    } else if samples == 1 && bits == 8 {
        if raw.len() < px_count {
            return None;
        }
        let invert = photometric == "MONOCHROME1";
        let mut out = Vec::with_capacity(px_count * 4);
        for &v in &raw[..px_count] {
            let g = if invert { 255 - v } else { v };
            out.extend_from_slice(&[g, g, g, 255]);
        }
        out
    } else if samples == 1 && bits == 16 {
        let needed = px_count.checked_mul(2)?;
        if raw.len() < needed {
            return None;
        }
        let mut min_v = u16::MAX;
        let mut max_v = 0u16;
        let vals: Vec<u16> = raw[..needed]
            .chunks_exact(2)
            .map(|c| {
                let v = u16::from_le_bytes([c[0], c[1]]);
                min_v = min_v.min(v);
                max_v = max_v.max(v);
                v
            })
            .collect();
        let span = (max_v.saturating_sub(min_v)).max(1) as f32;
        let invert = photometric == "MONOCHROME1";
        let mut out = Vec::with_capacity(px_count * 4);
        for v in vals {
            let norm = (((v - min_v) as f32 / span) * 255.0).round().clamp(0.0, 255.0) as u8;
            let g = if invert { 255 - norm } else { norm };
            out.extend_from_slice(&[g, g, g, 255]);
        }
        out
    } else {
        warnings.push(crate::words::format("medical.dicom.warning.pixel-format", &[("samples", &samples), ("bits", &bits)]));
        return None;
    };

    apply_roi_masks(&mut rgba, cols, rows, roi_masks);
    encode_rgba_png(cols, rows, &rgba)
}

fn apply_roi_masks(rgba: &mut [u8], width: u32, height: u32, masks: &[RedactionRect]) {
    for mask in masks {
        let x0 = mask.x.min(width);
        let y0 = mask.y.min(height);
        let x1 = mask.x.saturating_add(mask.width).min(width);
        let y1 = mask.y.saturating_add(mask.height).min(height);
        for y in y0..y1 {
            for x in x0..x1 {
                let off = ((y as usize * width as usize) + x as usize) * 4;
                if off + 4 <= rgba.len() {
                    rgba[off..off + 4].copy_from_slice(&[0, 0, 0, 255]);
                }
            }
        }
    }
}

pub fn input_to_markdown(data: &[u8]) -> Result<Option<String>, Error> {
    input_to_markdown_with_decoded_png(data, None)
}

pub fn input_to_markdown_with_decoded_png(
    data: &[u8],
    decoded_frame_png: Option<&[u8]>,
) -> Result<Option<String>, Error> {
    if !is_dicom(data) {
        return Ok(None);
    }
    let asset = anonymize_and_extract_with_decoded_png(
        data,
        &DicomAnonymizationProfile::default(),
        decoded_frame_png,
    )?;
    Ok(Some(format_asset_markdown(&asset)))
}

pub fn format_asset_markdown(asset: &DicomNonDiagnosticAsset) -> String {
    let mut md = String::new();
    let _ = writeln!(md, "---");
    let _ = writeln!(md, "title: \"{}\"", crate::words::text("medical.dicom.title"));
    let _ = writeln!(md, "---\n");
    let _ = writeln!(md, "# {}\n", crate::words::text("medical.dicom.heading"));
    let _ = writeln!(md, "> {}\n", crate::words::text("medical.dicom.notice"));

    if !asset.stripped_tags.is_empty() {
        let _ = writeln!(
            md,
            "- {}",
            crate::words::format(
                "medical.dicom.stripped-tags",
                &[("count", &asset.stripped_tags.len()), ("tags", &asset.stripped_tags.join("`, `"))]
            )
        );
    } else {
        let _ = writeln!(md, "- {}", crate::words::text("medical.dicom.no-stripped-tags"));
    }
    for w in &asset.warnings {
        let _ = writeln!(md, "- {}", crate::words::format("medical.dicom.note", &[("text", w)]));
    }
    md.push('\n');

    if let Some(png) = &asset.png_bytes {
        let b64 = base64::engine::general_purpose::STANDARD.encode(png);
        let _ = writeln!(md, "## {}\n", crate::words::text("medical.dicom.preview-heading"));
        let _ = writeln!(md, "![DICOM Anonymized Preview](data:image/png;base64,{b64})\n");
    }

    let _ = writeln!(md, "## {}\n", crate::words::text("medical.dicom.params-heading"));
    let _ = writeln!(md, "{}", crate::words::text("medical.dicom.params-head"));
    let _ = writeln!(md, "| --- | --- |");
    for (k, v) in &asset.metadata_rows {
        let _ = writeln!(
            md,
            "| {} | {} |",
            k.replace('|', "\\|"),
            v.replace('|', "\\|")
        );
    }
    md
}

pub fn embed_dicom_into_pptx_slide(
    presentation: &mut ibis_doc_model::Presentation,
    slide_idx: usize,
    dcm_bytes: &[u8],
    profile: &DicomAnonymizationProfile,
) -> Result<DicomNonDiagnosticAsset, Error> {
    use ibis_doc_model::{EMU_PER_POINT, EmuRect, MediaFormat, Picture, Shape, ShapeKind};

    let asset = anonymize_and_extract(dcm_bytes, profile)?;
    let Some(png) = asset.png_bytes.clone() else {
        return Err(Error::new(
            "この DICOM ファイルからはプレビュー PNG を生成できないため、スライドへ埋め込めませんでした",
        ));
    };
    if slide_idx >= presentation.slides.len() {
        return Err(Error::new(format!(
            "スライド番号 {slide_idx} が範囲外です（総スライド数: {}）",
            presentation.slides.len()
        )));
    }
    let media_id = presentation.add_media(MediaFormat::Png, png);
    let shape_id = presentation.new_shape_id();
    let mut pic = Picture::new(media_id);
    pic.name = "DICOM Anonymized Asset".to_string();
    pic.alt_text.description =
        "Non-diagnostic anonymized DICOM asset (PII tags stripped in memory)".to_string();

    let frame = EmuRect::new(
        72 * EMU_PER_POINT,
        72 * EMU_PER_POINT,
        360 * EMU_PER_POINT,
        360 * EMU_PER_POINT,
    );
    presentation.slides[slide_idx]
        .shapes
        .push(Shape::new(shape_id, frame, ShapeKind::Picture(pic)));
    Ok(asset)
}

pub fn embed_dicom_into_docx_flow(
    presentation: &mut ibis_doc_model::Presentation,
    dcm_bytes: &[u8],
    profile: &DicomAnonymizationProfile,
) -> Result<DicomNonDiagnosticAsset, Error> {
    let asset = anonymize_and_extract(dcm_bytes, profile)?;
    let md = format_asset_markdown(&asset);
    let parsed = crate::markdown::open_markdown(md.into_bytes())?;
    let Some(new_flow) = parsed.presentation.flow else {
        return Err(Error::new("DICOM ブロックの DOCX 変換に失敗しました"));
    };
    if let Some(existing_flow) = presentation.flow.as_mut() {
        std::sync::Arc::make_mut(existing_flow)
            .body
            .extend(new_flow.body.iter().cloned());
    } else {
        presentation.flow = Some(new_flow);
    }
    Ok(asset)
}

/// PNG of `width` x `height` RGBA pixels, or `None` when `rgba` is shorter than that (a decoder returned fewer samples
/// than its header declared): slicing past the end would panic.
fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let needed = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
    if width == 0 || height == 0 || rgba.len() < needed {
        return None;
    }
    let mut raw_scanlines = Vec::with_capacity((width as usize * 4 + 1) * height as usize);
    let stride = width as usize * 4;
    for y in 0..height as usize {
        raw_scanlines.push(0);
        raw_scanlines.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }
    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&raw_scanlines, 6);

    let mut png = Vec::with_capacity(64 + compressed.len());
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = 6;
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &compressed);
    write_png_chunk(&mut png, b"IEND", &[]);
    Some(png)
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let mut crc_buf = Vec::with_capacity(4 + data.len());
    crc_buf.extend_from_slice(chunk_type);
    crc_buf.extend_from_slice(data);
    out.extend_from_slice(&ibis_ooxml::zip::crc32(&crc_buf).to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_explicit_el(buf: &mut Vec<u8>, group: u16, elem: u16, vr: &[u8; 2], val: &[u8]) {
        buf.extend_from_slice(&group.to_le_bytes());
        buf.extend_from_slice(&elem.to_le_bytes());
        buf.extend_from_slice(vr);
        let mut padded = val.to_vec();
        if padded.len() % 2 == 1 {
            padded.push(if vr == b"OB" || vr == b"OW" { 0 } else { b' ' });
        }
        if is_long_explicit_vr(*vr) {
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&(padded.len() as u32).to_le_bytes());
        } else {
            buf.extend_from_slice(&(padded.len() as u16).to_le_bytes());
        }
        buf.extend_from_slice(&padded);
    }

    #[test]
    fn wasm_dicom_anonymizes_pii_and_extracts_png() {
        let mut dcm = vec![0u8; 128];
        dcm.extend_from_slice(b"DICM");
        push_explicit_el(&mut dcm, 0x0002, 0x0010, b"UI", b"1.2.840.10008.1.2.1");
        push_explicit_el(&mut dcm, 0x0008, 0x0060, b"CS", b"CT");
        push_explicit_el(&mut dcm, 0x0010, 0x0010, b"PN", b"YAMADA^TARO");
        push_explicit_el(&mut dcm, 0x0010, 0x0020, b"LO", b"PT-99999");
        push_explicit_el(&mut dcm, 0x0028, 0x0002, b"US", &1u16.to_le_bytes());
        push_explicit_el(&mut dcm, 0x0028, 0x0004, b"CS", b"MONOCHROME2");
        push_explicit_el(&mut dcm, 0x0028, 0x0010, b"US", &4u16.to_le_bytes());
        push_explicit_el(&mut dcm, 0x0028, 0x0011, b"US", &4u16.to_le_bytes());
        push_explicit_el(&mut dcm, 0x0028, 0x0100, b"US", &8u16.to_le_bytes());
        push_explicit_el(&mut dcm, 0x7FE0, 0x0010, b"OB", &[128u8; 16]);

        let profile = DicomAnonymizationProfile {
            roi_masks: vec![RedactionRect { x: 0, y: 0, width: 2, height: 2 }],
            ..Default::default()
        };
        let asset = anonymize_and_extract(&dcm, &profile).expect("anonymize_and_extract");
        assert!(asset.stripped_tags.contains(&"PatientName".to_string()));
        assert!(asset.stripped_tags.contains(&"PatientID".to_string()));
        assert!(!asset.anonymized_dcm.windows(11).any(|w| w == b"YAMADA^TARO"));
        assert!(!asset.anonymized_dcm.windows(8).any(|w| w == b"PT-99999"));
        let png = asset.png_bytes.as_ref().expect("png_bytes");
        assert_eq!(png_size(png), Some((4, 4)));
        let md = format_asset_markdown(&asset);
        assert!(md.contains("CT"));
    }

    #[test]
    fn parse_tag_list_parses_hex_formats() {
        let (tags, bad) = parse_tag_list("0008,1040 (0010,0010) 00200010 invalid");
        assert_eq!(tags, vec![Tag(0x0008, 0x1040), Tag(0x0010, 0x0010), Tag(0x0020, 0x0010)]);
        assert_eq!(bad, vec!["invalid"]);
    }

    /// A tiny JPEG 2000 codestream whose SIZ header declares a `side` x `side` frame (one tile).
    fn oversized_j2k(side: u32) -> Vec<u8> {
        let options = j2k_rs::EncodeOptions::default();
        let mut j2k = j2k_rs::encode_j2k(&[37, 81, 205], 1, 1, j2k_rs::PixelFormat::Rgb8, &options).unwrap();
        let siz = j2k.windows(2).position(|w| w == [0xFF, 0x51]).unwrap();
        // Xsiz, Ysiz, XTsiz, YTsiz
        for offset in [6, 10, 22, 26] {
            j2k[siz + offset..siz + offset + 4].copy_from_slice(&side.to_be_bytes());
        }
        j2k
    }

    #[test]
    fn encode_rgba_png_refuses_short_pixel_data() {
        assert!(encode_rgba_png(2, 2, &[0; 16]).is_some());
        assert!(encode_rgba_png(2, 2, &[0; 15]).is_none());
        assert!(encode_rgba_png(0, 2, &[]).is_none());
    }

    #[test]
    fn wasm_dicom_skips_a_jpeg2000_frame_past_the_pixel_limit() {
        let mut dcm = vec![0u8; 128];
        dcm.extend_from_slice(b"DICM");
        push_explicit_el(&mut dcm, 0x0002, 0x0010, b"UI", b"1.2.840.10008.1.2.4.90");
        push_explicit_el(&mut dcm, 0x0008, 0x0060, b"CS", b"CT");
        // 20000 x 20000 declared in ~100 bytes: decoding it took several GB before the limit.
        push_explicit_el(&mut dcm, 0x7FE0, 0x0010, b"OB", &oversized_j2k(20_000));
        let started = std::time::Instant::now();
        let asset = anonymize_and_extract(&dcm, &DicomAnonymizationProfile::default()).unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert!(asset.png_bytes.is_none());
        assert!(!asset.warnings.is_empty());
    }

    #[test]
    fn list_tags_returns_sorted_elements_and_categories() {
        let mut dcm = vec![0u8; 128];
        dcm.extend_from_slice(b"DICM");
        push_explicit_el(&mut dcm, 0x0002, 0x0010, b"UI", b"1.2.840.10008.1.2.1");
        push_explicit_el(&mut dcm, 0x0010, 0x0010, b"PN", b"TANAKA^HANAKO");
        push_explicit_el(&mut dcm, 0x0008, 0x0060, b"CS", b"MR");
        push_explicit_el(&mut dcm, 0x0008, 0x0020, b"DA", b"20261209");
        push_explicit_el(&mut dcm, 0x7FE0, 0x0010, b"OB", &[0u8; 16]);

        let tags = list_tags(&dcm).expect("list_tags");
        assert_eq!(tags.len(), 4);
        assert_eq!(tags[0].tag, Tag(0x0008, 0x0020));
        assert_eq!(tags[0].name, "StudyDate");
        assert_eq!(tags[0].category, TagCategory::Date);
        assert!(tags[0].may_identify);
        assert_eq!(tags[1].tag, Tag(0x0008, 0x0060));
        assert_eq!(tags[1].name, "Modality");
        assert_eq!(tags[1].value, "MR");
        assert_eq!(tags[2].tag, Tag(0x0010, 0x0010));
        assert_eq!(tags[2].name, "PatientName");
        assert_eq!(tags[2].category, TagCategory::Patient);
        assert!(tags[2].always_stripped);
        assert_eq!(tags[3].tag, Tag(0x7FE0, 0x0010));
        assert_eq!(tags[3].value, "(binary)");
    }

    #[test]
    fn wasm_dicom_extracts_external_jpegls_frame_and_applies_roi_masks() {
        let mut dcm = vec![0u8; 128];
        dcm.extend_from_slice(b"DICM");
        push_explicit_el(&mut dcm, 0x0002, 0x0010, b"UI", b"1.2.840.10008.1.2.4.80");
        push_explicit_el(&mut dcm, 0x0008, 0x0060, b"CS", b"MR");
        push_explicit_el(&mut dcm, 0x0010, 0x0010, b"PN", b"SATO^ICHIRO");
        push_explicit_el(&mut dcm, 0x7FE0, 0x0010, b"OB", b"FAKE_JLS_PAYLOAD");

        let (kind, frame) = extract_external_codec_frame(&dcm).expect("external codec frame");
        assert_eq!(kind, ExternalCodecKind::JpegLs);
        assert_eq!(frame, b"FAKE_JLS_PAYLOAD");

        let worker_png =
            encode_rgba_png(2, 2, &[200, 200, 200, 255].repeat(4)).expect("worker png");
        let profile = DicomAnonymizationProfile {
            roi_masks: vec![RedactionRect { x: 0, y: 0, width: 1, height: 1 }],
            ..Default::default()
        };
        let asset =
            anonymize_and_extract_with_decoded_png(&dcm, &profile, Some(&worker_png)).unwrap();
        let out_png = asset.png_bytes.expect("masked png");
        let rgba = image::load_from_memory_with_format(&out_png, image::ImageFormat::Png)
            .unwrap()
            .into_rgba8();
        assert_eq!(rgba.get_pixel(0, 0).0, [0, 0, 0, 255]);
        assert_eq!(rgba.get_pixel(1, 1).0, [200, 200, 200, 255]);
    }
}
