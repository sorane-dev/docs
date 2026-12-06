// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Pure-Rust, Wasm-compatible format sniffing, container inspection (CFB/OLE, ZIP),
//! encoding-aware hex dump, string extraction, and scalar data inspector.
use super::*;

/// One entry in a ZIP or CFB container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContainerEntry {
    pub path: String,
    pub is_dir: bool,
    pub size: usize,
    pub compressed_size: Option<usize>,
}

/// Summary of container structure and decoded OLE summary metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct ContainerSummary {
    pub container_kind: &'static str,
    pub entries: Vec<ContainerEntry>,
    pub ole_properties: Vec<(String, String)>,
}

pub(super) fn decode_ole_summary_properties(stream: &[u8]) -> Vec<(String, String)> {
    // Minimal OLE PropertySetStream reader (little-endian): checks byte order 0xFFFE and reads VT_LPSTR (30) / VT_LPWSTR (31).
    let mut out = Vec::new();
    if stream.len() < 48 || u16::from_le_bytes([stream[0], stream[1]]) != 0xFFFE {
        return out;
    }
    let section_count = u32::from_le_bytes([stream[24], stream[25], stream[26], stream[27]]) as usize;
    if section_count == 0 || stream.len() < 48 {
        return out;
    }
    // Offsets and counts come from the file: every sum is checked (on a 32-bit target such as wasm32 a `usize` sum of two
    // u32 values from the file can overflow) and every range is read with `get`.
    let sec_offset = u32::from_le_bytes([stream[44], stream[45], stream[46], stream[47]]) as usize;
    if sec_offset.checked_add(8).is_none_or(|end| end > stream.len()) {
        return out;
    }
    let prop_count = u32::from_le_bytes([
        stream[sec_offset + 4],
        stream[sec_offset + 5],
        stream[sec_offset + 6],
        stream[sec_offset + 7],
    ]) as usize;

    let format_filetime = |ft: u64| -> Option<String> {
        const EPOCH_DIFF_SECS: u64 = 11_644_473_600;
        let secs = ft / 10_000_000;
        if secs <= EPOCH_DIFF_SECS {
            return None;
        }
        let unix = secs - EPOCH_DIFF_SECS;
        let days = (unix / 86_400) as i64;
        let rem = unix % 86_400;
        let hh = rem / 3_600;
        let mm = (rem % 3_600) / 60;
        let ss = rem % 60;
        // Howard Hinnant civil-from-days algorithm (UTC)
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = (z - era * 146_097) as u64;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = (yoe as i64) + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = if m <= 2 { y + 1 } else { y };
        Some(format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02} UTC"))
    };

    let label_for_pid = |pid: u32| -> Option<&'static str> {
        match pid {
            2 => Some("Title"),
            3 => Some("Subject"),
            4 => Some("Author"),
            5 => Some("Keywords"),
            6 => Some("Comments"),
            8 => Some("LastSavedBy"),
            12 => Some("Created"),
            13 => Some("LastSaved"),
            14 => Some("Pages/Manager"),
            15 => Some("Words/Company"),
            16 => Some("Chars"),
            18 => Some("Application"),
            _ => None,
        }
    };

    for i in 0..prop_count.min(64) {
        let Some(entry_off) = sec_offset.checked_add(8 + i * 8) else { break };
        if entry_off.checked_add(8).is_none_or(|end| end > stream.len()) {
            break;
        }
        let pid = u32::from_le_bytes([
            stream[entry_off],
            stream[entry_off + 1],
            stream[entry_off + 2],
            stream[entry_off + 3],
        ]);
        let rel_off = u32::from_le_bytes([
            stream[entry_off + 4],
            stream[entry_off + 5],
            stream[entry_off + 6],
            stream[entry_off + 7],
        ]) as usize;
        let Some(label) = label_for_pid(pid) else {
            continue;
        };
        let Some(val_off) = sec_offset.checked_add(rel_off) else { continue };
        if val_off.checked_add(8).is_none_or(|end| end > stream.len()) {
            continue;
        }
        let vt = u32::from_le_bytes([
            stream[val_off],
            stream[val_off + 1],
            stream[val_off + 2],
            stream[val_off + 3],
        ]);
        let count = u32::from_le_bytes([
            stream[val_off + 4],
            stream[val_off + 5],
            stream[val_off + 6],
            stream[val_off + 7],
        ]) as usize;
        let data_off = val_off + 8;
        if vt == 3 && val_off + 8 <= stream.len() {
            let num = i32::from_le_bytes([
                stream[val_off + 4],
                stream[val_off + 5],
                stream[val_off + 6],
                stream[val_off + 7],
            ]);
            out.push((label.to_string(), num.to_string()));
        } else if vt == 64 && val_off.checked_add(12).is_some_and(|end| end <= stream.len()) {
            let ft = u64::from_le_bytes([
                stream[val_off + 4],
                stream[val_off + 5],
                stream[val_off + 6],
                stream[val_off + 7],
                stream[val_off + 8],
                stream[val_off + 9],
                stream[val_off + 10],
                stream[val_off + 11],
            ]);
            if let Some(ts) = format_filetime(ft) {
                out.push((label.to_string(), ts));
            }
        } else if vt == 30
            && let Some(raw) = data_off.checked_add(count).and_then(|end| stream.get(data_off..end))
        {
            let trimmed = raw.split(|&b| b == 0).next().unwrap_or(raw);
            let (cow, _, _) = encoding_rs::SHIFT_JIS.decode(trimmed);
            let val = cow.trim().to_string();
            if !val.is_empty() {
                out.push((label.to_string(), val));
            }
        } else if vt == 31
            && let Some(raw) = count.checked_mul(2).and_then(|n| data_off.checked_add(n)).and_then(|end| stream.get(data_off..end))
        {
            let (cow, _, _) = encoding_rs::UTF_16LE.decode(raw);
            let val = cow.trim_end_matches('\0').trim().to_string();
            if !val.is_empty() {
                out.push((label.to_string(), val));
            }
        }
    }
    out
}

/// Inspect CFB/OLE or ZIP container entries and OLE summary properties.
pub fn inspect_container(data: &[u8]) -> Option<ContainerSummary> {
    if data.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        let reader = ibis_ooxml::cfb::Reader::new(data).ok()?;
        let dir = reader.directory().ok()?;
        let mut entries = Vec::new();
        for e in dir.iter().take(500) {
            let size = if e.is_storage {
                0
            } else {
                // The declared size, without reading the stream: streams may share sectors, so reading each one (up to 16 MiB,
                // 500 entries) could copy gigabytes out of a small file.
                reader.stream_size(&e.path).ok().and_then(|n| usize::try_from(n).ok()).unwrap_or(0)
            };
            entries.push(ContainerEntry {
                path: e.path.clone(),
                is_dir: e.is_storage,
                size,
                compressed_size: None,
            });
        }
        let mut ole_properties = reader
            .stream_path_bounded("\u{5}SummaryInformation", 512 * 1024)
            .map(|b| decode_ole_summary_properties(&b))
            .unwrap_or_default();
        if let Ok(doc_sum) = reader.stream_path_bounded("\u{5}DocumentSummaryInformation", 512 * 1024) {
            ole_properties.extend(decode_ole_summary_properties(&doc_sum));
        }
        return Some(ContainerSummary {
            container_kind: "CFB/OLE",
            entries,
            ole_properties,
        });
    }

    if data.starts_with(b"PK\x03\x04") || data.starts_with(b"PK\x05\x06") {
        let archive = ibis_ooxml::zip::Archive::new(Arc::from(data)).ok()?;
        let entries = archive
            .entries()
            .iter()
            .take(500)
            .map(|e| ContainerEntry {
                path: e.name.clone(),
                is_dir: e.name.ends_with('/'),
                size: e.size,
                compressed_size: Some(e.compressed_size),
            })
            .collect();
        return Some(ContainerSummary {
            container_kind: "ZIP",
            entries,
            ole_properties: Vec::new(),
        });
    }

    None
}


/// Extract a single stream or entry from a CFB/OLE or ZIP container.
pub fn extract_container_entry(
    data: &[u8],
    entry_path: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    if data.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        let reader = ibis_ooxml::cfb::Reader::new(data)
            .map_err(|e| format!("CFB open error: {e}"))?;
        let bytes = reader
            .stream_path_bounded(entry_path, max_bytes)
            .map_err(|e| format!("CFB stream '{entry_path}' not found: {e}"))?;
        return Ok(bytes);
    }

    if data.starts_with(b"PK\x03\x04") || data.starts_with(b"PK\x05\x06") {
        let archive = ibis_ooxml::zip::Archive::new(Arc::from(data))
            .map_err(|e| format!("ZIP open error: {e}"))?;
        let entry = archive
            .entries()
            .iter()
            .find(|e| e.name == entry_path)
            .ok_or_else(|| format!("ZIP entry '{entry_path}' not found"))?;
        let mut bytes = archive
            .read(entry)
            .map_err(|e| format!("ZIP read '{entry_path}' error: {e}"))?;
        if bytes.len() > max_bytes {
            bytes.truncate(max_bytes);
        }
        return Ok(bytes);
    }

    Err("Supported container (CFB/OLE or ZIP) not detected".to_string())
}

