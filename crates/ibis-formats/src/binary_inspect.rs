// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Pure-Rust, Wasm-compatible format sniffing, container inspection (CFB/OLE, ZIP),
//! encoding-aware hex dump, string extraction, and scalar data inspector.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// High-level detected file format from bytes and container structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectedFormat {
    Docx,
    Xlsx,
    Pptx,
    Vsdx,
    Odt,
    Ods,
    Odp,
    Hwpx,
    Epub,
    ZipArchive,
    DocBinary,
    XlsBinary,
    PptBinary,
    Jtd,
    HwpBinary,
    VsdBinary,
    MppBinary,
    EncryptedOoxml,
    CfbCompound,
    Pdf,
    Sqlite,
    Parquet,
    ArrowIpc,
    Png,
    Jpeg,
    Gif,
    Webp,
    Tiff,
    Bmp,
    Wpd,
    Rtf,
    Json,
    Xml,
    Html,
    Csv,
    Tsv,
    PlainText,
    Pki(crate::pki::Kind),
    UnknownBinary,
}

impl DetectedFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Docx => "Word (OOXML .docx)",
            Self::Xlsx => "Excel (OOXML .xlsx)",
            Self::Pptx => "PowerPoint (OOXML .pptx)",
            Self::Vsdx => "Visio (OOXML .vsdx)",
            Self::Odt => "OpenDocument Text (.odt)",
            Self::Ods => "OpenDocument Spreadsheet (.ods)",
            Self::Odp => "OpenDocument Presentation (.odp)",
            Self::Hwpx => "Hancom HWPX (.hwpx)",
            Self::Epub => "EPUB (.epub)",
            Self::ZipArchive => "ZIP Archive (.zip)",
            Self::DocBinary => "Word 97-2003 (.doc CFB)",
            Self::XlsBinary => "Excel 97-2003 (.xls CFB)",
            Self::PptBinary => "PowerPoint 97-2003 (.ppt CFB)",
            Self::Jtd => "Ichitaro (.jtd CFB)",
            Self::HwpBinary => "Hancom HWP (.hwp CFB)",
            Self::VsdBinary => "Visio (.vsd CFB)",
            Self::MppBinary => "Microsoft Project (.mpp CFB)",
            Self::EncryptedOoxml => "Encrypted Office Package (CFB)",
            Self::CfbCompound => "OLE Compound File (CFB)",
            Self::Pdf => "PDF Document (.pdf)",
            Self::Sqlite => "SQLite 3 Database (.sqlite)",
            Self::Parquet => "Apache Parquet (.parquet)",
            Self::ArrowIpc => "Apache Arrow IPC (.arrow)",
            Self::Png => "PNG Image (.png)",
            Self::Jpeg => "JPEG Image (.jpg)",
            Self::Gif => "GIF Image (.gif)",
            Self::Webp => "WebP Image (.webp)",
            Self::Tiff => "TIFF Image (.tiff)",
            Self::Bmp => "BMP Image (.bmp)",
            Self::Wpd => "WordPerfect (.wpd)",
            Self::Rtf => "Rich Text Format (.rtf)",
            Self::Json => "JSON (.json)",
            Self::Xml => "XML (.xml)",
            Self::Html => "HTML (.html)",
            Self::Csv => "CSV (.csv)",
            Self::Tsv => "TSV (.tsv)",
            Self::PlainText => "Plain Text / Markdown",
            Self::Pki(kind) => kind.label(),
            Self::UnknownBinary => "Unknown Binary",
        }
    }

    pub fn expected_extensions(self) -> &'static [&'static str] {
        match self {
            Self::Docx => &["docx", "docm", "dotx", "dotm"],
            Self::Xlsx => &["xlsx", "xlsm", "xltx", "xltm"],
            Self::Pptx => &["pptx", "pptm", "potx", "ppsx"],
            Self::Vsdx => &["vsdx", "vsdm"],
            Self::Odt => &["odt", "ott"],
            Self::Ods => &["ods", "ots"],
            Self::Odp => &["odp", "otp"],
            Self::Hwpx => &["hwpx"],
            Self::Epub => &["epub"],
            Self::ZipArchive => &["zip"],
            Self::DocBinary => &["doc", "dot"],
            Self::XlsBinary => &["xls", "xlt"],
            Self::PptBinary => &["ppt", "pps", "pot"],
            Self::Jtd => &["jtd", "jtt", "jttc"],
            Self::HwpBinary => &["hwp"],
            Self::VsdBinary => &["vsd"],
            Self::MppBinary => &["mpp"],
            Self::EncryptedOoxml => &["docx", "xlsx", "pptx"],
            Self::CfbCompound => &["cfb", "ole", "doc", "xls", "ppt", "vsd", "mpp", "jtd", "hwp"],
            Self::Pdf => &["pdf"],
            Self::Sqlite => &["sqlite", "sqlite3", "db", "gpkg"],
            Self::Parquet => &["parquet"],
            Self::ArrowIpc => &["arrow", "ipc"],
            Self::Png => &["png"],
            Self::Jpeg => &["jpg", "jpeg"],
            Self::Gif => &["gif"],
            Self::Webp => &["webp"],
            Self::Tiff => &["tif", "tiff"],
            Self::Bmp => &["bmp"],
            Self::Wpd => &["wpd"],
            Self::Rtf => &["rtf"],
            Self::Json => &["json", "jsonl", "ndjson"],
            Self::Xml => &["xml", "svg", "xhtml"],
            Self::Html => &["html", "htm"],
            Self::Csv => &["csv"],
            Self::Tsv => &["tsv"],
            Self::PlainText => &["txt", "md", "markdown", "log", "yaml", "yml", "toml"],
            Self::Pki(kind) => kind.extensions(),
            Self::UnknownBinary => &[],
        }
    }
}

/// Result of [`sniff_format`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SniffResult {
    pub format: DetectedFormat,
    pub label: &'static str,
    pub encoding_guess: Option<&'static str>,
    pub extension_mismatch: bool,
    pub notes: Vec<String>,
}

fn extension_of(filename: &str) -> Option<String> {
    let (_, ext) = filename.rsplit_once('.')?;
    let trimmed = ext.trim().to_ascii_lowercase();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn sniff_zip(data: &[u8], notes: &mut Vec<String>) -> DetectedFormat {
    let Ok(archive) = ibis_ooxml::zip::Archive::new(Arc::from(data)) else {
        return DetectedFormat::ZipArchive;
    };
    let entries = archive.entries();
    let has_prefix = |prefix: &str| entries.iter().any(|e| e.name.starts_with(prefix));
    let has_exact = |name: &str| entries.iter().any(|e| e.name == name);

    if let Some(mime_entry) = entries.iter().find(|e| e.name == "mimetype") {
        if let Ok(bytes) = archive.read(mime_entry) {
            let mime = String::from_utf8_lossy(&bytes).trim().to_string();
            notes.push(format!("ZIP mimetype: {mime}"));
            if mime.contains("opendocument.text") {
                return DetectedFormat::Odt;
            }
            if mime.contains("opendocument.spreadsheet") {
                return DetectedFormat::Ods;
            }
            if mime.contains("opendocument.presentation") {
                return DetectedFormat::Odp;
            }
            if mime == "application/epub+zip" {
                return DetectedFormat::Epub;
            }
            if mime.contains("hwp") {
                return DetectedFormat::Hwpx;
            }
        }
    }

    if has_exact("[Content_Types].xml") {
        if has_prefix("word/") {
            return DetectedFormat::Docx;
        }
        if has_prefix("xl/") {
            return DetectedFormat::Xlsx;
        }
        if has_prefix("ppt/") {
            return DetectedFormat::Pptx;
        }
        if has_prefix("visio/") {
            return DetectedFormat::Vsdx;
        }
    }
    if has_exact("META-INF/container.xml") && has_prefix("OEBPS/") {
        return DetectedFormat::Epub;
    }
    if has_prefix("Contents/") && has_exact("version.xml") {
        return DetectedFormat::Hwpx;
    }
    DetectedFormat::ZipArchive
}

fn sniff_cfb(data: &[u8], notes: &mut Vec<String>) -> DetectedFormat {
    let Ok(entries) = ibis_ooxml::cfb::directory(data) else {
        return DetectedFormat::CfbCompound;
    };
    let has_stream = |name: &str| entries.iter().any(|e| !e.is_storage && e.path == name);
    let has_any = |needle: &str| entries.iter().any(|e| e.path.contains(needle));

    if has_stream("EncryptedPackage") && has_stream("EncryptionInfo") {
        notes.push("Encrypted OOXML package streams detected".into());
        return DetectedFormat::EncryptedOoxml;
    }
    if has_stream("Workbook") || has_stream("Book") {
        if has_any("WorkSheet") {
            notes.push("Sanshiro/JustSystems spreadsheet streams detected".into());
            return DetectedFormat::CfbCompound;
        }
        return DetectedFormat::XlsBinary;
    }
    if has_stream("WordDocument") {
        return DetectedFormat::DocBinary;
    }
    if has_stream("PowerPoint Document") {
        return DetectedFormat::PptBinary;
    }
    if has_stream("VisioDocument") {
        return DetectedFormat::VsdBinary;
    }
    if has_stream("FileHeader") && has_any("BodyText") {
        return DetectedFormat::HwpBinary;
    }
    if has_stream("Props12") || has_any("TBkndTask") {
        return DetectedFormat::MppBinary;
    }
    if has_any("JTD") || has_stream("DocumentSummary") || has_stream("Current/Text") {
        return DetectedFormat::Jtd;
    }
    DetectedFormat::CfbCompound
}

fn detect_text_encoding(data: &[u8]) -> Option<(&'static str, String)> {
    if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let s = std::str::from_utf8(&data[3..]).ok()?;
        return Some(("UTF-8 (BOM)", s.to_string()));
    }
    if data.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, had_err) = encoding_rs::UTF_16LE.decode(&data[2..]);
        if !had_err {
            return Some(("UTF-16LE (BOM)", cow.into_owned()));
        }
    }
    if data.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, had_err) = encoding_rs::UTF_16BE.decode(&data[2..]);
        if !had_err {
            return Some(("UTF-16BE (BOM)", cow.into_owned()));
        }
    }

    let sample = &data[..data.len().min(32 * 1024)];
    if let Ok(s) = std::str::from_utf8(sample) {
        if !s.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
            return Some(("UTF-8", s.to_string()));
        }
    }

    // Try Shift-JIS (CP932) and EUC-JP when non-ASCII bytes are present.
    if !sample.contains(&0x00) {
        let (sjis, _, sjis_err) = encoding_rs::SHIFT_JIS.decode(sample);
        if !sjis_err && !sjis.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
            return Some(("Shift-JIS (CP932)", sjis.into_owned()));
        }
        let (euc, _, euc_err) = encoding_rs::EUC_JP.decode(sample);
        if !euc_err && !euc.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
            return Some(("EUC-JP", euc.into_owned()));
        }
    }

    None
}

fn classify_text(text: &str) -> DetectedFormat {
    let trimmed = text.trim_start();
    if trimmed.is_empty() {
        return DetectedFormat::PlainText;
    }
    let lower_head: String = trimmed.chars().take(128).collect::<String>().to_ascii_lowercase();
    if lower_head.starts_with("<!doctype html") || lower_head.starts_with("<html") || lower_head.contains("<table") {
        return DetectedFormat::Html;
    }
    if trimmed.starts_with("<?xml") || (trimmed.starts_with('<') && trimmed.contains('>')) {
        return DetectedFormat::Xml;
    }
    if (trimmed.starts_with('{') || trimmed.starts_with('[')) && serde_json::from_str::<serde_json::Value>(trimmed).is_ok() {
        return DetectedFormat::Json;
    }

    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).take(5).collect();
    if lines.len() >= 2 {
        let tab_counts: Vec<usize> = lines.iter().map(|l| l.matches('\t').count()).collect();
        if tab_counts[0] >= 1 && tab_counts.iter().all(|&c| c == tab_counts[0]) {
            return DetectedFormat::Tsv;
        }
        let comma_counts: Vec<usize> = lines.iter().map(|l| l.matches(',').count()).collect();
        if comma_counts[0] >= 1 && comma_counts.iter().all(|&c| c == comma_counts[0]) {
            return DetectedFormat::Csv;
        }
    }
    DetectedFormat::PlainText
}

/// Sniff the actual file format from raw bytes and compare against an optional filename extension.
pub fn sniff_format(data: &[u8], filename_hint: Option<&str>) -> SniffResult {
    let pki = crate::pki::inspect(data, filename_hint, None).ok().flatten();
    sniff_format_with_pki(data, filename_hint, pki.as_ref())
}

pub fn sniff_format_with_pki(data: &[u8], filename_hint: Option<&str>, pki: Option<&crate::pki::Inspection>) -> SniffResult {
    let mut notes = Vec::new();
    let mut encoding_guess = None;

    let format = if data.starts_with(b"PK\x03\x04") || data.starts_with(b"PK\x05\x06") {
        sniff_zip(data, &mut notes)
    } else if data.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        sniff_cfb(data, &mut notes)
    } else if data.starts_with(b"%PDF-") {
        DetectedFormat::Pdf
    } else if data.starts_with(b"SQLite format 3\0") {
        DetectedFormat::Sqlite
    } else if data.starts_with(b"PAR1") && data.ends_with(b"PAR1") {
        DetectedFormat::Parquet
    } else if data.starts_with(b"ARROW1") {
        DetectedFormat::ArrowIpc
    } else if data.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        DetectedFormat::Png
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        DetectedFormat::Jpeg
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        DetectedFormat::Gif
    } else if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        DetectedFormat::Webp
    } else if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") {
        DetectedFormat::Tiff
    } else if data.starts_with(b"BM") {
        DetectedFormat::Bmp
    } else if data.starts_with(b"\xFFWPC") {
        DetectedFormat::Wpd
    } else if data.starts_with(b"{\\rtf") {
        DetectedFormat::Rtf
    } else if let Some(object) = pki.and_then(|report| report.objects.first()) {
        DetectedFormat::Pki(object.kind)
    } else if let Some((enc, decoded)) = detect_text_encoding(data) {
        encoding_guess = Some(enc);
        classify_text(&decoded)
    } else {
        DetectedFormat::UnknownBinary
    };

    let extension_mismatch = filename_hint
        .and_then(extension_of)
        .is_some_and(|ext| {
            let expected = format.expected_extensions();
            !expected.is_empty() && !expected.contains(&ext.as_str())
        });

    if extension_mismatch {
        if let Some(ext) = filename_hint.and_then(extension_of) {
            notes.push(format!(
                "Extension '.{ext}' does not match detected content ({})",
                format.label()
            ));
        }
    }

    SniffResult {
        format,
        label: format.label(),
        encoding_guess,
        extension_mismatch,
        notes,
    }
}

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

fn decode_ole_summary_properties(stream: &[u8]) -> Vec<(String, String)> {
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

/// Text column encoding for [`format_hexdump`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextEncodingView {
    #[default]
    Ascii,
    Utf8,
    ShiftJis,
    Utf16Le,
}

/// One 16-byte line of a hex dump.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HexLine {
    pub offset: usize,
    pub hex: String,
    pub text: String,
}

fn decode_line_text(chunk: &[u8], enc: TextEncodingView) -> String {
    let sanitize = |s: &str| -> String {
        s.chars()
            .map(|c| if c.is_control() || c == '\u{FFFD}' { '.' } else { c })
            .collect()
    };
    match enc {
        TextEncodingView::Ascii => chunk
            .iter()
            .map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' })
            .collect(),
        TextEncodingView::Utf8 => sanitize(&String::from_utf8_lossy(chunk)),
        TextEncodingView::ShiftJis => {
            let (cow, _, _) = encoding_rs::SHIFT_JIS.decode(chunk);
            sanitize(&cow)
        }
        TextEncodingView::Utf16Le => {
            let even_len = chunk.len() & !1;
            let (cow, _, _) = encoding_rs::UTF_16LE.decode(&chunk[..even_len]);
            sanitize(&cow)
        }
    }
}

/// Format a slice of `data` as 16-byte hex dump lines.
pub fn format_hexdump(
    data: &[u8],
    offset: usize,
    len: usize,
    text_encoding: TextEncodingView,
) -> Vec<HexLine> {
    let start = offset.min(data.len());
    let end = start.saturating_add(len).min(data.len());
    let mut lines = Vec::new();
    for (idx, chunk) in data[start..end].chunks(16).enumerate() {
        let line_off = start + idx * 16;
        let hex = chunk
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(" ");
        let text = decode_line_text(chunk, text_encoding);
        lines.push(HexLine { offset: line_off, hex, text });
    }
    lines
}

/// Multi-type scalar interpretation at a selected byte offset.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScalarValues {
    pub u8_val: Option<u8>,
    pub i16_le: Option<i16>,
    pub u16_le: Option<u16>,
    pub i32_le: Option<i32>,
    pub u32_le: Option<u32>,
    pub u32_be: Option<u32>,
    pub u64_le: Option<u64>,
    pub f32_le: Option<f32>,
    pub f64_le: Option<f64>,
}

/// Interpret up to 8 bytes from `slice` as common little/big-endian scalar types.
pub fn inspect_scalars(slice: &[u8]) -> ScalarValues {
    ScalarValues {
        u8_val: slice.first().copied(),
        i16_le: (slice.len() >= 2).then(|| i16::from_le_bytes([slice[0], slice[1]])),
        u16_le: (slice.len() >= 2).then(|| u16::from_le_bytes([slice[0], slice[1]])),
        i32_le: (slice.len() >= 4).then(|| i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])),
        u32_le: (slice.len() >= 4).then(|| u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])),
        u32_be: (slice.len() >= 4).then(|| u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]])),
        u64_le: (slice.len() >= 8).then(|| {
            u64::from_le_bytes([
                slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
            ])
        }),
        f32_le: (slice.len() >= 4).then(|| f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])),
        f64_le: (slice.len() >= 8).then(|| {
            f64::from_le_bytes([
                slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
            ])
        }),
    }
}

/// Extracted printable string with its byte offset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExtractedString {
    pub offset: usize,
    pub encoding: &'static str,
    pub value: String,
}

/// Extract printable ASCII and UTF-16LE strings of at least `min_len` characters.
pub fn extract_strings(data: &[u8], min_len: usize, limit: usize) -> Vec<ExtractedString> {
    let min_len = min_len.max(3);
    let mut out = Vec::new();
    let scan_limit = data.len().min(2 * 1024 * 1024);
    let bytes = &data[..scan_limit];

    // ASCII runs
    let mut i = 0;
    while i < bytes.len() && out.len() < limit {
        if bytes[i].is_ascii_graphic() || bytes[i] == b' ' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_graphic() || bytes[i] == b' ') {
                i += 1;
            }
            if i - start >= min_len {
                let value = String::from_utf8_lossy(&bytes[start..i]).to_string();
                out.push(ExtractedString {
                    offset: start,
                    encoding: "ASCII",
                    value,
                });
            }
        } else {
            i += 1;
        }
    }

    // UTF-16LE printable ASCII/BMP runs
    let mut j = 0;
    while j + 1 < bytes.len() && out.len() < limit {
        let code = u16::from_le_bytes([bytes[j], bytes[j + 1]]);
        if (0x0020..=0x007E).contains(&code) {
            let start = j;
            let mut chars = Vec::new();
            while j + 1 < bytes.len() {
                let c = u16::from_le_bytes([bytes[j], bytes[j + 1]]);
                if (0x0020..=0x007E).contains(&c) {
                    chars.push(c as u8 as char);
                    j += 2;
                } else {
                    break;
                }
            }
            if chars.len() >= min_len {
                out.push(ExtractedString {
                    offset: start,
                    encoding: "UTF-16LE",
                    value: chars.into_iter().collect(),
                });
            }
        } else {
            j += 2;
        }
    }

    out.sort_by_key(|s| s.offset);
    out.truncate(limit);
    out
}

impl DetectedFormat {
    pub fn category(self) -> &'static str {
        match self {
            Self::Docx | Self::Xlsx | Self::Pptx | Self::Vsdx => "OOXML",
            Self::Odt | Self::Ods | Self::Odp => "ODF",
            Self::DocBinary
            | Self::XlsBinary
            | Self::PptBinary
            | Self::Jtd
            | Self::HwpBinary
            | Self::VsdBinary
            | Self::MppBinary
            | Self::EncryptedOoxml
            | Self::CfbCompound => "CFB/OLE",
            Self::Hwpx | Self::Epub | Self::ZipArchive => "Archive",
            Self::Pdf | Self::Wpd | Self::Rtf => "Document",
            Self::Sqlite | Self::Parquet | Self::ArrowIpc => "Data",
            Self::Png | Self::Jpeg | Self::Gif | Self::Webp | Self::Tiff | Self::Bmp => "Image",
            Self::Json | Self::Xml | Self::Html | Self::Csv | Self::Tsv | Self::PlainText => {
                "Text"
            }
            Self::Pki(_) => "PKI",
            Self::UnknownBinary => "Binary",
        }
    }
}

/// Byte composition percentages (0.0..=100.0).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ByteProfile {
    pub ascii_printable_pct: f32,
    pub null_pct: f32,
    pub high_byte_pct: f32,
    pub control_pct: f32,
}

/// Statistical and forensic summary of a binary buffer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BinaryStats {
    pub magic_hex: String,
    pub entropy: f64,
    pub entropy_level: &'static str,
    pub entropy_label: &'static str,
    pub byte_profile: ByteProfile,
    pub anomalies: Vec<String>,
}

/// Compute Shannon entropy, byte composition profile, magic signature, and anomaly hints.
pub fn compute_binary_stats(
    data: &[u8],
    sniff: &SniffResult,
    container: Option<&ContainerSummary>,
) -> BinaryStats {
    let magic_hex = data
        .iter()
        .take(16)
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ");

    let sample = &data[..data.len().min(512 * 1024)];
    let mut counts = [0usize; 256];
    let mut ascii_printable = 0usize;
    let mut nulls = 0usize;
    let mut high_bytes = 0usize;
    let mut controls = 0usize;

    for &b in sample {
        counts[b as usize] += 1;
        if b == 0 {
            nulls += 1;
        } else if b.is_ascii_graphic() || b == b' ' || b == b'\t' || b == b'\n' || b == b'\r' {
            ascii_printable += 1;
        } else if b >= 0x80 {
            high_bytes += 1;
        } else {
            controls += 1;
        }
    }

    let total = sample.len().max(1) as f64;
    let mut entropy = 0.0f64;
    if !sample.is_empty() {
        for &c in &counts {
            if c > 0 {
                let p = (c as f64) / total;
                entropy -= p * p.log2();
            }
        }
    }
    let entropy = (entropy * 100.0).round() / 100.0;

    let (entropy_level, entropy_label) = if entropy < 4.5 {
        ("low", "低 (テキスト / 疎)")
    } else if entropy < 7.2 {
        ("medium", "中 (構造化データ)")
    } else {
        ("high", "高 (圧縮 / 暗号化)")
    };

    let pct = |n: usize| -> f32 { ((n as f64 / total) * 1000.0).round() as f32 / 10.0 };
    let byte_profile = ByteProfile {
        ascii_printable_pct: pct(ascii_printable),
        null_pct: pct(nulls),
        high_byte_pct: pct(high_bytes),
        control_pct: pct(controls),
    };

    let mut anomalies = Vec::new();
    if sniff.extension_mismatch {
        anomalies.push("拡張子と実際のファイル形式が一致しません".to_string());
    }
    if sniff.format == DetectedFormat::EncryptedOoxml {
        anomalies.push("暗号化 OOXML パッケージ (EncryptedPackage) を検出".to_string());
    }
    if let Some(c) = container {
        if c.entries.iter().any(|e| {
            let low = e.path.to_ascii_lowercase();
            low.contains("vbaproject") || low.contains("macros") || low.ends_with("/vba")
        }) {
            anomalies.push("VBA マクロ関連ストリーム/エントリを検出".to_string());
        }
    }
    let expected_compressed = matches!(
        sniff.format,
        DetectedFormat::Docx
            | DetectedFormat::Xlsx
            | DetectedFormat::Pptx
            | DetectedFormat::Vsdx
            | DetectedFormat::Odt
            | DetectedFormat::Ods
            | DetectedFormat::Odp
            | DetectedFormat::Hwpx
            | DetectedFormat::Epub
            | DetectedFormat::ZipArchive
            | DetectedFormat::Png
            | DetectedFormat::Jpeg
            | DetectedFormat::Gif
            | DetectedFormat::Webp
    );
    if entropy >= 7.2 && !expected_compressed && !sample.is_empty() {
        anomalies.push(format!(
            "高エントロピー ({entropy:.2} bits/byte): 圧縮または暗号化ペイロードの可能性"
        ));
    }

    BinaryStats {
        magic_hex,
        entropy,
        entropy_level,
        entropy_label,
        byte_profile,
        anomalies,
    }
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

/// Format a concise, AI- and human-readable Markdown brief for binary inspection results.
pub fn format_inspect_markdown(
    name: &str,
    total_bytes: usize,
    sniff: &SniffResult,
    stats: &BinaryStats,
    container: Option<&ContainerSummary>,
    strings: &[ExtractedString],
) -> String {
    let mut md = String::new();
    md.push_str(&format!("### {name} ({total_bytes} bytes)\n"));
    md.push_str(&format!(
        "- **Format**: {} [`{}`]\n",
        sniff.label,
        sniff.format.category()
    ));
    if let Some(enc) = sniff.encoding_guess {
        md.push_str(&format!("- **Encoding**: {enc}\n"));
    }
    if !stats.magic_hex.is_empty() {
        md.push_str(&format!("- **Magic**: `{}`\n", stats.magic_hex));
    }
    md.push_str(&format!(
        "- **Entropy**: {:.2} bits/byte ({})\n",
        stats.entropy, stats.entropy_label
    ));
    md.push_str(&format!(
        "- **Byte Profile**: ASCII {:.1}% | Null {:.1}% | High {:.1}% | Ctrl {:.1}%\n",
        stats.byte_profile.ascii_printable_pct,
        stats.byte_profile.null_pct,
        stats.byte_profile.high_byte_pct,
        stats.byte_profile.control_pct
    ));
    if !stats.anomalies.is_empty() {
        md.push_str("- **Anomalies**:\n");
        for a in &stats.anomalies {
            md.push_str(&format!("  - ⚠️ {a}\n"));
        }
    }
    if let Some(c) = container {
        md.push_str(&format!(
            "- **Container**: {} ({} entries)\n",
            c.container_kind,
            c.entries.len()
        ));
        for (k, v) in &c.ole_properties {
            md.push_str(&format!("  - `{k}`: {v}\n"));
        }
    }
    if !strings.is_empty() {
        md.push_str("- **Sample Strings**:\n");
        for s in strings.iter().take(5) {
            md.push_str(&format!(
                "  - `0x{:06X}` [{}] `{}`\n",
                s.offset, s.encoding, s.value
            ));
        }
    }
    md
}

/// Classification of a single byte for color-coded hex dump and minimap rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ByteKind {
    Null,
    Ascii,
    High,
    Control,
}

impl ByteKind {
    pub fn classify(b: u8) -> Self {
        if b == 0 {
            Self::Null
        } else if b.is_ascii_graphic() || b == b' ' {
            Self::Ascii
        } else if b >= 0x80 {
            Self::High
        } else {
            Self::Control
        }
    }
}

/// A single byte cell in a detailed hex dump line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HexByteCell {
    pub offset: usize,
    pub byte: u8,
    pub kind: ByteKind,
}

/// A 16-byte hex dump line with per-byte cells for interactive UI rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HexLineDetailed {
    pub offset: usize,
    pub cells: Vec<HexByteCell>,
    pub text: String,
}

/// Format a slice of `data` as 16-byte hex dump lines with per-byte metadata.
pub fn format_hexdump_cells(
    data: &[u8],
    offset: usize,
    len: usize,
    text_encoding: TextEncodingView,
) -> Vec<HexLineDetailed> {
    let start = offset.min(data.len());
    let end = start.saturating_add(len).min(data.len());
    let mut lines = Vec::new();
    for (idx, chunk) in data[start..end].chunks(16).enumerate() {
        let line_off = start + idx * 16;
        let cells = chunk
            .iter()
            .enumerate()
            .map(|(i, &b)| HexByteCell {
                offset: line_off + i,
                byte: b,
                kind: ByteKind::classify(b),
            })
            .collect();
        let text = decode_line_text(chunk, text_encoding);
        lines.push(HexLineDetailed {
            offset: line_off,
            cells,
            text,
        });
    }
    lines
}

/// One bucket of a file-wide byte heatmap / minimap.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MinimapBucket {
    pub offset: usize,
    pub len: usize,
    pub dominant_kind: ByteKind,
    pub entropy: f32,
}

/// Partition `data` into up to `buckets` buckets for a file-wide minimap.
pub fn compute_minimap(data: &[u8], buckets: usize) -> Vec<MinimapBucket> {
    if data.is_empty() || buckets == 0 {
        return Vec::new();
    }
    let count = buckets.min(data.len()).max(1);
    let step = (data.len() + count - 1) / count;
    let mut out = Vec::with_capacity(count);
    for idx in 0..count {
        let start = idx * step;
        if start >= data.len() {
            break;
        }
        let end = (start + step).min(data.len());
        let slice = &data[start..end];
        let mut counts = [0usize; 256];
        let mut n_null = 0usize;
        let mut n_ascii = 0usize;
        let mut n_high = 0usize;
        let mut n_ctrl = 0usize;
        for &b in slice {
            counts[b as usize] += 1;
            match ByteKind::classify(b) {
                ByteKind::Null => n_null += 1,
                ByteKind::Ascii => n_ascii += 1,
                ByteKind::High => n_high += 1,
                ByteKind::Control => n_ctrl += 1,
            }
        }
        let total = slice.len() as f64;
        let mut ent = 0.0f64;
        for &c in &counts {
            if c > 0 {
                let p = (c as f64) / total;
                ent -= p * p.log2();
            }
        }
        let dominant_kind = if n_null >= n_ascii && n_null >= n_high && n_null >= n_ctrl {
            ByteKind::Null
        } else if n_ascii >= n_high && n_ascii >= n_ctrl {
            ByteKind::Ascii
        } else if n_high >= n_ctrl {
            ByteKind::High
        } else {
            ByteKind::Control
        };
        out.push(MinimapBucket {
            offset: start,
            len: slice.len(),
            dominant_kind,
            entropy: ((ent * 100.0).round() / 100.0) as f32,
        });
    }
    out
}

/// A match found by [`search_binary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchHit {
    pub offset: usize,
    pub matched_len: usize,
    pub mode: &'static str,
    pub preview: String,
}

fn parse_hex_pattern(raw: &str) -> Result<Vec<u8>, String> {
    let cleaned: String = raw.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if cleaned.is_empty() || cleaned.len() % 2 != 0 {
        return Err("Hex pattern must contain an even number of hex digits".to_string());
    }
    let mut bytes = Vec::with_capacity(cleaned.len() / 2);
    for i in (0..cleaned.len()).step_by(2) {
        let byte = u8::from_str_radix(&cleaned[i..i + 2], 16)
            .map_err(|_| format!("Invalid hex byte '{}'", &cleaned[i..i + 2]))?;
        bytes.push(byte);
    }
    Ok(bytes)
}

/// Search `data` from `start_offset` for `hex:...` byte sequences or UTF-8 / UTF-16LE text.
pub fn search_binary(
    data: &[u8],
    query: &str,
    start_offset: usize,
    limit: usize,
) -> Result<Vec<SearchHit>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let start = start_offset.min(data.len());
    let scan = &data[start..data.len().min(start.saturating_add(4 * 1024 * 1024))];
    let mut hits = Vec::new();

    if let Some(hex_body) = trimmed
        .strip_prefix("hex:")
        .or_else(|| trimmed.strip_prefix("HEX:"))
    {
        let needle = parse_hex_pattern(hex_body)?;
        for (idx, win) in scan.windows(needle.len()).enumerate() {
            if win == needle.as_slice() {
                hits.push(SearchHit {
                    offset: start + idx,
                    matched_len: needle.len(),
                    mode: "hex",
                    preview: needle
                        .iter()
                        .map(|b| format!("{b:02X}"))
                        .collect::<Vec<_>>()
                        .join(" "),
                });
                if hits.len() >= limit {
                    break;
                }
            }
        }
        return Ok(hits);
    }

    let utf8_needle = trimmed.as_bytes();
    for (idx, win) in scan.windows(utf8_needle.len()).enumerate() {
        if win == utf8_needle {
            hits.push(SearchHit {
                offset: start + idx,
                matched_len: utf8_needle.len(),
                mode: "utf8",
                preview: trimmed.to_string(),
            });
            if hits.len() >= limit {
                return Ok(hits);
            }
        }
    }

    let utf16_needle: Vec<u8> = trimmed
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    if !utf16_needle.is_empty() {
        for (idx, win) in scan.windows(utf16_needle.len()).enumerate() {
            if win == utf16_needle.as_slice() {
                hits.push(SearchHit {
                    offset: start + idx,
                    matched_len: utf16_needle.len(),
                    mode: "utf16le",
                    preview: trimmed.to_string(),
                });
                if hits.len() >= limit {
                    break;
                }
            }
        }
    }

    hits.sort_by_key(|h| h.offset);
    hits.truncate(limit);
    Ok(hits)
}

/// One contiguous run of differing bytes between two binary buffers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiffRun {
    pub offset: usize,
    pub len: usize,
    pub hex_a: String,
    pub hex_b: String,
    pub ascii_a: String,
    pub ascii_b: String,
    pub context_before_hex: String,
    pub context_after_hex: String,
}

/// Result of [`diff_binary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BinaryDiffResult {
    pub len_a: usize,
    pub len_b: usize,
    pub common_prefix_len: usize,
    pub total_diff_bytes: usize,
    pub truncated: bool,
    pub diff_runs: Vec<DiffRun>,
    pub markdown_summary: String,
}

fn format_hex_slice(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Compare two byte buffers and group differing offsets into contiguous runs with context.
pub fn diff_binary(a: &[u8], b: &[u8], max_runs: usize) -> BinaryDiffResult {
    let min_len = a.len().min(b.len());
    let max_len = a.len().max(b.len());
    let common_prefix_len = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();

    let mut runs = Vec::new();
    let mut total_diff_bytes = 0usize;
    let mut truncated = false;
    let mut i = common_prefix_len;

    while i < max_len {
        let differs = if i < min_len { a[i] != b[i] } else { true };
        if !differs {
            i += 1;
            continue;
        }
        let start = i;
        while i < max_len && (i - start) < 64 {
            let d = if i < min_len { a[i] != b[i] } else { true };
            if !d {
                break;
            }
            i += 1;
        }
        let run_len = i - start;
        total_diff_bytes += run_len;

        if runs.len() < max_runs {
            let slice_a = if start < a.len() {
                &a[start..i.min(a.len())]
            } else {
                &[]
            };
            let slice_b = if start < b.len() {
                &b[start..i.min(b.len())]
            } else {
                &[]
            };
            let ctx_start = start.saturating_sub(4);
            let ctx_before = if start <= a.len() {
                format_hex_slice(&a[ctx_start..start])
            } else {
                String::new()
            };
            let ctx_after_end = i.saturating_add(4).min(min_len);
            let ctx_after = if i < min_len {
                format_hex_slice(&a[i..ctx_after_end])
            } else {
                String::new()
            };
            runs.push(DiffRun {
                offset: start,
                len: run_len,
                hex_a: format_hex_slice(slice_a),
                hex_b: format_hex_slice(slice_b),
                ascii_a: decode_line_text(slice_a, TextEncodingView::Ascii),
                ascii_b: decode_line_text(slice_b, TextEncodingView::Ascii),
                context_before_hex: ctx_before,
                context_after_hex: ctx_after,
            });
        } else {
            truncated = true;
        }
    }

    let mut md = String::new();
    md.push_str(&format!(
        "### Binary Diff (A: {} B, B: {} B)\n",
        a.len(),
        b.len()
    ));
    md.push_str(&format!(
        "- **Common Prefix**: {} bytes (`0x{:06X}`)\n",
        common_prefix_len, common_prefix_len
    ));
    md.push_str(&format!(
        "- **Total Diff Bytes**: {} (runs: {}{})\n",
        total_diff_bytes,
        runs.len(),
        if truncated { "+" } else { "" }
    ));
    for r in runs.iter().take(12) {
        md.push_str(&format!(
            "  - `0x{:06X}` ({} B): A=`{}` (`{}`) vs B=`{}` (`{}`)\n",
            r.offset, r.len, r.hex_a, r.ascii_a, r.hex_b, r.ascii_b
        ));
    }

    BinaryDiffResult {
        len_a: a.len(),
        len_b: b.len(),
        common_prefix_len,
        total_diff_bytes,
        truncated,
        diff_runs: runs,
        markdown_summary: md,
    }
}

/// Field type for lightweight schema overlays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaFieldType {
    Bytes,
    U8,
    I16Le,
    U16Le,
    I32Le,
    U32Le,
    U32Be,
    U64Le,
    F32Le,
    F64Le,
    Ascii,
    Utf8,
    Utf16Le,
}

/// Declarative field specification for [`evaluate_schema_overlay`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaFieldSpec {
    pub name: String,
    pub offset: usize,
    pub len: usize,
    pub field_type: SchemaFieldType,
    #[serde(default)]
    pub note: Option<String>,
}

/// Evaluated field value from [`evaluate_schema_overlay`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EvaluatedSchemaField {
    pub name: String,
    pub offset: usize,
    pub len: usize,
    pub field_type: SchemaFieldType,
    pub raw_hex: String,
    pub value: String,
    pub out_of_bounds: bool,
    pub note: Option<String>,
}

/// Built-in header/structure schema presets for common binary formats.
pub fn builtin_schema_for_format(format: DetectedFormat, data: &[u8]) -> Vec<SchemaFieldSpec> {
    let field = |name: &str, offset: usize, len: usize, field_type: SchemaFieldType, note: &str| {
        SchemaFieldSpec {
            name: name.to_string(),
            offset,
            len,
            field_type,
            note: Some(note.to_string()),
        }
    };
    match format {
        DetectedFormat::DocBinary
        | DetectedFormat::XlsBinary
        | DetectedFormat::PptBinary
        | DetectedFormat::Jtd
        | DetectedFormat::HwpBinary
        | DetectedFormat::VsdBinary
        | DetectedFormat::MppBinary
        | DetectedFormat::EncryptedOoxml
        | DetectedFormat::CfbCompound => vec![
            field("Signature", 0, 8, SchemaFieldType::Bytes, "CFB magic D0 CF 11 E0"),
            field("MinorVersion", 24, 2, SchemaFieldType::U16Le, "Format minor version"),
            field("MajorVersion", 26, 2, SchemaFieldType::U16Le, "3=512B sector, 4=4KB"),
            field("ByteOrder", 28, 2, SchemaFieldType::U16Le, "0xFFFE = little-endian"),
            field("SectorShift", 30, 2, SchemaFieldType::U16Le, "2^n bytes per sector"),
            field("NumFatSectors", 44, 4, SchemaFieldType::U32Le, "FAT sector count"),
            field("FirstDirSector", 48, 4, SchemaFieldType::U32Le, "Directory start sector"),
        ],
        DetectedFormat::Docx
        | DetectedFormat::Xlsx
        | DetectedFormat::Pptx
        | DetectedFormat::Vsdx
        | DetectedFormat::Odt
        | DetectedFormat::Ods
        | DetectedFormat::Odp
        | DetectedFormat::Hwpx
        | DetectedFormat::Epub
        | DetectedFormat::ZipArchive => {
            let mut specs = vec![
                field("LocalHeaderSig", 0, 4, SchemaFieldType::Bytes, "PK\\x03\\x04"),
                field("VersionNeeded", 4, 2, SchemaFieldType::U16Le, "Min PKZIP version"),
                field("Flags", 6, 2, SchemaFieldType::U16Le, "Bit 0 = encrypted"),
                field("Compression", 8, 2, SchemaFieldType::U16Le, "0=Stored, 8=Deflate"),
                field("CRC32", 14, 4, SchemaFieldType::U32Le, "Uncompressed CRC-32"),
                field("CompressedSize", 18, 4, SchemaFieldType::U32Le, "Payload size"),
                field("UncompressedSize", 22, 4, SchemaFieldType::U32Le, "Original size"),
                field("FileNameLen", 26, 2, SchemaFieldType::U16Le, "Entry name length"),
            ];
            if data.len() >= 28 {
                let fn_len = u16::from_le_bytes([data[26], data[27]]) as usize;
                if fn_len > 0 && fn_len <= 128 {
                    specs.push(field(
                        "FirstEntryName",
                        30,
                        fn_len,
                        SchemaFieldType::Utf8,
                        "First ZIP entry path",
                    ));
                }
            }
            specs
        }
        DetectedFormat::Png => vec![
            field("PNGSignature", 0, 8, SchemaFieldType::Bytes, "89 50 4E 47 0D 0A 1A 0A"),
            field("IHDRLength", 8, 4, SchemaFieldType::U32Be, "Should be 13"),
            field("IHDRType", 12, 4, SchemaFieldType::Ascii, "IHDR"),
            field("Width", 16, 4, SchemaFieldType::U32Be, "Image width (px)"),
            field("Height", 20, 4, SchemaFieldType::U32Be, "Image height (px)"),
            field("BitDepth", 24, 1, SchemaFieldType::U8, "Bits per channel"),
            field("ColorType", 25, 1, SchemaFieldType::U8, "0=G,2=RGB,3=Idx,6=RGBA"),
        ],
        DetectedFormat::Sqlite => vec![
            field("HeaderString", 0, 16, SchemaFieldType::Ascii, "SQLite format 3"),
            field("PageSize", 16, 2, SchemaFieldType::U16Le, "Big-endian page size"),
            field("FileChangeCounter", 24, 4, SchemaFieldType::U32Be, "Header change counter"),
            field("PageCount", 28, 4, SchemaFieldType::U32Be, "Database size in pages"),
        ],
        DetectedFormat::Pdf => vec![
            field("PDFHeader", 0, 8, SchemaFieldType::Ascii, "%PDF-x.y version"),
        ],
        _ => Vec::new(),
    }
}

/// Evaluate a list of [`SchemaFieldSpec`] overlays against `data`.
pub fn evaluate_schema_overlay(
    data: &[u8],
    fields: &[SchemaFieldSpec],
) -> Vec<EvaluatedSchemaField> {
    fields
        .iter()
        .map(|spec| {
            let end = spec.offset.saturating_add(spec.len);
            if spec.offset >= data.len() || end > data.len() || spec.len == 0 {
                return EvaluatedSchemaField {
                    name: spec.name.clone(),
                    offset: spec.offset,
                    len: spec.len,
                    field_type: spec.field_type,
                    raw_hex: String::new(),
                    value: "<out of bounds>".to_string(),
                    out_of_bounds: true,
                    note: spec.note.clone(),
                };
            }
            let slice = &data[spec.offset..end];
            let raw_hex = format_hex_slice(&slice[..slice.len().min(16)]);
            let value = match spec.field_type {
                SchemaFieldType::Bytes => raw_hex.clone(),
                SchemaFieldType::U8 => format!("{} (0x{:02X})", slice[0], slice[0]),
                SchemaFieldType::I16Le if slice.len() >= 2 => {
                    i16::from_le_bytes([slice[0], slice[1]]).to_string()
                }
                SchemaFieldType::U16Le if slice.len() >= 2 => {
                    let v = u16::from_le_bytes([slice[0], slice[1]]);
                    format!("{v} (0x{v:04X})")
                }
                SchemaFieldType::I32Le if slice.len() >= 4 => {
                    i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]).to_string()
                }
                SchemaFieldType::U32Le if slice.len() >= 4 => {
                    let v = u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]);
                    format!("{v} (0x{v:08X})")
                }
                SchemaFieldType::U32Be if slice.len() >= 4 => {
                    let v = u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
                    format!("{v} (0x{v:08X})")
                }
                SchemaFieldType::U64Le if slice.len() >= 8 => {
                    u64::from_le_bytes([
                        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6],
                        slice[7],
                    ])
                    .to_string()
                }
                SchemaFieldType::F32Le if slice.len() >= 4 => {
                    format!("{:.4}", f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
                }
                SchemaFieldType::F64Le if slice.len() >= 8 => {
                    format!(
                        "{:.4}",
                        f64::from_le_bytes([
                            slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6],
                            slice[7],
                        ])
                    )
                }
                SchemaFieldType::Ascii => decode_line_text(slice, TextEncodingView::Ascii),
                SchemaFieldType::Utf8 => decode_line_text(slice, TextEncodingView::Utf8),
                SchemaFieldType::Utf16Le => decode_line_text(slice, TextEncodingView::Utf16Le),
                _ => "<insufficient bytes>".to_string(),
            };
            EvaluatedSchemaField {
                name: spec.name.clone(),
                offset: spec.offset,
                len: spec.len,
                field_type: spec.field_type,
                raw_hex,
                value,
                out_of_bounds: false,
                note: spec.note.clone(),
            }
        })
        .collect()
}

/// Rescue or normalization action for mismatched, legacy-encoded, or damaged files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RescueActionKind {
    FixExtension,
    ConvertToUtf8,
    HtmlTableToCsv,
    ExtractContainerText,
}

/// Recommended rescue action presented to the user or AI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RescueSuggestion {
    pub kind: RescueActionKind,
    pub label: String,
    pub description: String,
    pub suggested_filename: String,
}

/// Output bytes and metadata produced by [`execute_rescue`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RescuedArtifact {
    pub suggested_filename: String,
    pub bytes: Vec<u8>,
    pub summary: String,
}

fn stem_of(filename: &str) -> &str {
    match filename.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => filename,
    }
}

fn decode_text_bytes(data: &[u8]) -> Option<String> {
    if let Some((_, text)) = detect_text_encoding(data) {
        return Some(text);
    }
    if let Ok(s) = std::str::from_utf8(data) {
        return Some(s.to_string());
    }
    None
}

fn strip_html_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .trim()
        .to_string()
}

fn html_tables_to_csv(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut rows_out: Vec<String> = Vec::new();
    let mut pos = 0usize;
    while let Some(tr_rel) = lower[pos..].find("<tr") {
        let tr_start = pos + tr_rel;
        let Some(tr_gt) = lower[tr_start..].find('>') else {
            break;
        };
        let row_body_start = tr_start + tr_gt + 1;
        let row_end = lower[row_body_start..]
            .find("</tr>")
            .map(|e| row_body_start + e)
            .unwrap_or(html.len());
        let row_html = &html[row_body_start..row_end];
        let row_lower = &lower[row_body_start..row_end];

        let mut cells: Vec<String> = Vec::new();
        let mut cpos = 0usize;
        while cpos < row_lower.len() {
            let td_off = row_lower[cpos..].find("<td");
            let th_off = row_lower[cpos..].find("<th");
            let next = match (td_off, th_off) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            let Some(rel) = next else {
                break;
            };
            let cell_start = cpos + rel;
            let Some(gt) = row_lower[cell_start..].find('>') else {
                break;
            };
            let val_start = cell_start + gt + 1;
            let end_td = row_lower[val_start..].find("</td>");
            let end_th = row_lower[val_start..].find("</th>");
            let val_end = match (end_td, end_th) {
                (Some(a), Some(b)) => val_start + a.min(b),
                (Some(a), None) => val_start + a,
                (None, Some(b)) => val_start + b,
                (None, None) => row_html.len(),
            };
            let text = strip_html_tags(&row_html[val_start..val_end]);
            let escaped = if text.contains(',') || text.contains('"') || text.contains('\n') {
                format!("\"{}\"", text.replace('"', "\"\""))
            } else {
                text
            };
            cells.push(escaped);
            cpos = val_end.saturating_add(5).min(row_lower.len());
        }
        if !cells.is_empty() {
            rows_out.push(cells.join(","));
        }
        pos = row_end.saturating_add(5).min(html.len());
    }
    (!rows_out.is_empty()).then(|| rows_out.join("\n"))
}

/// Suggest rescue or normalization actions for a file based on [`SniffResult`].
pub fn suggest_rescue_actions(
    data: &[u8],
    sniff: &SniffResult,
    filename: Option<&str>,
) -> Vec<RescueSuggestion> {
    let base = stem_of(filename.unwrap_or("rescued"));
    let mut out = Vec::new();

    if sniff.format == DetectedFormat::Html {
        if let Some(text) = decode_text_bytes(data) {
            let low = text.to_ascii_lowercase();
            if low.contains("<table") && low.contains("<tr") {
                out.push(RescueSuggestion {
                    kind: RescueActionKind::HtmlTableToCsv,
                    label: "HTMLテーブルを UTF-8 CSV に変換".to_string(),
                    description: "偽装/HTML形式の表データを正規の UTF-8 CSV として抽出します".to_string(),
                    suggested_filename: format!("{base}.rescued.csv"),
                });
            }
        }
    }

    if let Some(enc) = sniff.encoding_guess {
        if !enc.starts_with("UTF-8") {
            let ext = sniff
                .format
                .expected_extensions()
                .first()
                .copied()
                .unwrap_or("txt");
            out.push(RescueSuggestion {
                kind: RescueActionKind::ConvertToUtf8,
                label: format!("{enc} → UTF-8 に変換"),
                description: "文字化け防止のため UTF-8 (BOMなし) へ正規化します".to_string(),
                suggested_filename: format!("{base}.utf8.{ext}"),
            });
        }
    }

    if sniff.extension_mismatch {
        if let Some(ext) = sniff.format.expected_extensions().first() {
            out.push(RescueSuggestion {
                kind: RescueActionKind::FixExtension,
                label: format!("正しい拡張子 (.{ext}) で保存"),
                description: format!("中身 ({}) に合わせた拡張子へ正規化します", sniff.label),
                suggested_filename: format!("{base}.fixed.{ext}"),
            });
        }
    }

    if data.starts_with(b"PK\x03\x04")
        || data.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1])
    {
        out.push(RescueSuggestion {
            kind: RescueActionKind::ExtractContainerText,
            label: "コンテナ内テキストを救出 (.md)".to_string(),
            description: "読めるエントリ/ストリームから可読文字列を抽出します".to_string(),
            suggested_filename: format!("{base}.rescued.md"),
        });
    }

    out
}

/// Execute a rescue or normalization action on `data`.
pub fn execute_rescue(
    data: &[u8],
    sniff: &SniffResult,
    kind: RescueActionKind,
    original_name: &str,
) -> Result<RescuedArtifact, String> {
    let base = stem_of(original_name);
    match kind {
        RescueActionKind::FixExtension => {
            let ext = sniff
                .format
                .expected_extensions()
                .first()
                .copied()
                .ok_or_else(|| "No expected extension for this format".to_string())?;
            Ok(RescuedArtifact {
                suggested_filename: format!("{base}.fixed.{ext}"),
                bytes: data.to_vec(),
                summary: format!("Saved with normalized extension .{ext} ({} bytes)", data.len()),
            })
        }
        RescueActionKind::ConvertToUtf8 => {
            let text = decode_text_bytes(data)
                .ok_or_else(|| "Could not decode input as text".to_string())?;
            let ext = sniff
                .format
                .expected_extensions()
                .first()
                .copied()
                .unwrap_or("txt");
            let bytes = text.into_bytes();
            let len = bytes.len();
            Ok(RescuedArtifact {
                suggested_filename: format!("{base}.utf8.{ext}"),
                bytes,
                summary: format!("Converted to UTF-8 ({len} bytes)"),
            })
        }
        RescueActionKind::HtmlTableToCsv => {
            let text = decode_text_bytes(data)
                .ok_or_else(|| "Could not decode HTML bytes as text".to_string())?;
            let csv = html_tables_to_csv(&text)
                .ok_or_else(|| "No <table><tr><td> cells found in HTML".to_string())?;
            let bytes = csv.into_bytes();
            let len = bytes.len();
            Ok(RescuedArtifact {
                suggested_filename: format!("{base}.rescued.csv"),
                bytes,
                summary: format!("Extracted HTML table to UTF-8 CSV ({len} bytes)"),
            })
        }
        RescueActionKind::ExtractContainerText => {
            let mut md = format!("# Rescued Content: {original_name}\n\n");
            if let Some(c) = inspect_container(data) {
                md.push_str(&format!("Container: {} ({} entries)\n\n", c.container_kind, c.entries.len()));
                for entry in c.entries.iter().filter(|e| !e.is_dir && e.size > 0).take(24) {
                    if let Ok(inner) = extract_container_entry(data, &entry.path, 512 * 1024) {
                        let strs = extract_strings(&inner, 4, 30);
                        if !strs.is_empty() {
                            md.push_str(&format!("## {}\n", entry.path));
                            for s in strs {
                                md.push_str(&format!("- {}\n", s.value));
                            }
                            md.push('\n');
                        }
                    }
                }
            } else {
                let strs = extract_strings(data, 4, 100);
                for s in strs {
                    md.push_str(&format!("- {}\n", s.value));
                }
            }
            let bytes = md.into_bytes();
            let len = bytes.len();
            Ok(RescuedArtifact {
                suggested_filename: format!("{base}.rescued.md"),
                bytes,
                summary: format!("Extracted container readable strings ({len} bytes)"),
            })
        }
    }
}

/// Format-specific structural record, chunk, or object entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StructuredRecord {
    pub offset: usize,
    pub len: usize,
    pub kind: String,
    pub detail: String,
}

fn walk_biff8_stream(stream: &[u8], out: &mut Vec<StructuredRecord>) {
    let mut off = 0usize;
    while off + 4 <= stream.len() && out.len() < 80 {
        let rec_id = u16::from_le_bytes([stream[off], stream[off + 1]]);
        let rec_len = u16::from_le_bytes([stream[off + 2], stream[off + 3]]) as usize;
        let payload_start = off + 4;
        let payload_end = payload_start.saturating_add(rec_len).min(stream.len());
        let payload = &stream[payload_start..payload_end];

        let (kind, detail) = match rec_id {
            0x0809 => {
                let stype = if payload.len() >= 4 {
                    match u16::from_le_bytes([payload[2], payload[3]]) {
                        0x0005 => "WorkbookGlobals",
                        0x0010 => "Worksheet",
                        0x0020 => "Chart",
                        0x0040 => "Macro",
                        other => {
                            let _ = other;
                            "Substream"
                        }
                    }
                } else {
                    "BOF"
                };
                ("BIFF8 BOF".to_string(), format!("{stype} ({rec_len} B)"))
            }
            0x000A => ("BIFF8 EOF".to_string(), "End of substream".to_string()),
            0x0042 => {
                let cp = if payload.len() >= 2 {
                    u16::from_le_bytes([payload[0], payload[1]])
                } else {
                    0
                };
                ("CodePage".to_string(), format!("CP {cp}"))
            }
            0x0085 => {
                let name = if payload.len() >= 8 {
                    let cch = payload[6] as usize;
                    let flags = payload[7];
                    let raw = &payload[8..];
                    if flags & 0x01 != 0 {
                        let byte_len = (cch * 2).min(raw.len());
                        let (cow, _, _) = encoding_rs::UTF_16LE.decode(&raw[..byte_len]);
                        cow.into_owned()
                    } else {
                        let byte_len = cch.min(raw.len());
                        String::from_utf8_lossy(&raw[..byte_len]).into_owned()
                    }
                } else {
                    String::new()
                };
                ("BoundSheet".to_string(), format!("Sheet '{name}'"))
            }
            0x00FC => {
                let unique = if payload.len() >= 8 {
                    u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]])
                } else {
                    0
                };
                ("SST".to_string(), format!("{unique} unique strings ({rec_len} B)"))
            }
            0x00FD => ("LabelSst".to_string(), "Shared string cell".to_string()),
            0x0203 => ("Number".to_string(), "IEEE754 numeric cell".to_string()),
            0x0006 => ("Formula".to_string(), format!("Formula cell ({rec_len} B)")),
            _ => (format!("Rec 0x{rec_id:04X}"), format!("{rec_len} B")),
        };

        out.push(StructuredRecord {
            offset: off,
            len: 4 + rec_len,
            kind,
            detail,
        });
        if payload_end <= off {
            break;
        }
        off = payload_end;
    }
}

fn walk_png_chunks(data: &[u8], out: &mut Vec<StructuredRecord>) {
    if data.len() < 8 {
        return;
    }
    let mut off = 8usize;
    while off + 12 <= data.len() && out.len() < 80 {
        let len = u32::from_be_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]]) as usize;
        let ctype = String::from_utf8_lossy(&data[off + 4..off + 8]).to_string();
        let data_start = off + 8;
        let data_end = data_start.saturating_add(len).min(data.len());
        let detail = if ctype == "IHDR" && data_start + 13 <= data.len() {
            let w = u32::from_be_bytes([
                data[data_start],
                data[data_start + 1],
                data[data_start + 2],
                data[data_start + 3],
            ]);
            let h = u32::from_be_bytes([
                data[data_start + 4],
                data[data_start + 5],
                data[data_start + 6],
                data[data_start + 7],
            ]);
            format!("{w}x{h} px, depth={}, color={}", data[data_start + 8], data[data_start + 9])
        } else if ctype == "tEXt" {
            let txt = String::from_utf8_lossy(&data[data_start..data_end]).replace('\0', " = ");
            txt.chars().take(60).collect()
        } else {
            format!("{len} B")
        };
        out.push(StructuredRecord {
            offset: off,
            len: 12usize.saturating_add(len),
            kind: format!("PNG {ctype}"),
            detail,
        });
        if ctype == "IEND" {
            break;
        }
        let next = data_end.saturating_add(4);
        if next <= off {
            break;
        }
        off = next;
    }
}

/// The first offset of `needle` in `haystack`.
fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// A PDF delimiter or white-space byte: where a name or a keyword ends.
fn is_pdf_boundary(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | 0 | b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

/// Where the token `token` (a name such as `/Encrypt`, or a keyword such as `xref`) starts and ends in `scan`: a whole
/// token only, so `/Encrypt` is not found in `/EncryptMetadata` nor `xref` in `startxref`.
fn pdf_tokens(scan: &[u8], token: &[u8]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut start = 0usize;
    while let Some(rel) = find_bytes(&scan[start..], token) {
        let pos = start + rel;
        let end = pos + token.len();
        let before_ok = token[0] == b'/' || pos == 0 || is_pdf_boundary(scan[pos - 1]);
        let after_ok = scan.get(end).is_none_or(|&b| is_pdf_boundary(b));
        if before_ok && after_ok {
            found.push((pos, end));
        }
        start = end;
    }
    found
}

fn walk_pdf_structure(data: &[u8], out: &mut Vec<StructuredRecord>) {
    const MAX_RECORDS: usize = 80;
    let scan = &data[..data.len().min(2 * 1024 * 1024)];
    // `/Type /Catalog` and `/Type /Page`, with any white space (or none) between the key and the value, and a value that
    // is the whole name (not `/Pages`, the page tree).
    let types: Vec<(usize, usize, &[u8])> = pdf_tokens(scan, b"/Type")
        .into_iter()
        .filter_map(|(pos, mut end)| {
            while scan.get(end).is_some_and(|&b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | 0)) {
                end += 1;
            }
            let value = scan.get(end..)?.strip_prefix(b"/")?;
            let len = value.iter().position(|&b| is_pdf_boundary(b)).unwrap_or(value.len());
            Some((pos, end + 1 + len, &value[..len]))
        })
        .collect();
    let typed = |name: &'static [u8]| types.iter().filter(move |t| t.2 == name).map(|t| (t.0, t.1)).collect::<Vec<_>>();
    let groups: [(Vec<(usize, usize)>, &str, &str); 7] = [
        (typed(b"Catalog"), "PDF Catalog", "Document root object"),
        (typed(b"Page"), "PDF Page", "Page dictionary"),
        (pdf_tokens(scan, b"/Encrypt"), "PDF Encrypt", "Encrypted PDF dictionary"),
        (pdf_tokens(scan, b"/JavaScript"), "PDF JavaScript", "Embedded JavaScript action"),
        (pdf_tokens(scan, b"/EmbeddedFile"), "PDF EmbeddedFile", "Embedded file stream"),
        (pdf_tokens(scan, b"xref"), "PDF XRef", "Cross-reference table"),
        (pdf_tokens(scan, b"startxref"), "PDF StartXRef", "Trailer offset pointer"),
    ];
    'groups: for (found, kind, detail) in groups {
        for (pos, end) in found {
            if out.len() >= MAX_RECORDS {
                break 'groups;
            }
            out.push(StructuredRecord { offset: pos, len: end - pos, kind: kind.to_string(), detail: detail.to_string() });
        }
    }
    out.sort_by_key(|r| r.offset);
}

fn walk_sqlite_schema(data: &[u8], out: &mut Vec<StructuredRecord>) {
    if data.len() < 100 {
        return;
    }
    let page_size_raw = u16::from_be_bytes([data[16], data[17]]);
    let page_size = if page_size_raw == 1 { 65536 } else { page_size_raw as usize };
    let enc = match u32::from_be_bytes([data[56], data[57], data[58], data[59]]) {
        1 => "UTF-8",
        2 => "UTF-16LE",
        3 => "UTF-16BE",
        _ => "Unknown",
    };
    out.push(StructuredRecord {
        offset: 0,
        len: 100,
        kind: "SQLite Header".to_string(),
        detail: format!("page_size={page_size}, encoding={enc}"),
    });

    let scan = &data[..data.len().min(512 * 1024)];
    for kw in ["CREATE TABLE", "CREATE INDEX", "CREATE VIEW"] {
        let mut pos = 0usize;
        while let Some(rel) = find_bytes(&scan[pos..], kw.as_bytes()) {
            // Offsets are of the file's bytes, and the snippet is cut on bytes before it is decoded (not inside a character
            // of a lossily decoded text, which panicked).
            let abs = pos + rel;
            let raw = &scan[abs..scan.len().min(abs + 80)];
            let end = raw.iter().position(|&b| matches!(b, 0 | b'\n' | b'\r')).unwrap_or(raw.len());
            let snippet = String::from_utf8_lossy(&raw[..end]).into_owned();
            out.push(StructuredRecord {
                offset: abs,
                len: end,
                kind: "SQLite DDL".to_string(),
                detail: snippet,
            });
            if out.len() >= 80 {
                return;
            }
            pos = abs + kw.len();
        }
    }
}

/// Decode format-specific structural records/chunks (BIFF8, PNG, PDF, SQLite).
pub fn decode_structured_records(data: &[u8], format: DetectedFormat) -> Vec<StructuredRecord> {
    let mut out = Vec::new();
    if data.starts_with(&[0x09, 0x08]) {
        walk_biff8_stream(data, &mut out);
        return out;
    }
    match format {
        DetectedFormat::Png => walk_png_chunks(data, &mut out),
        DetectedFormat::Pdf => walk_pdf_structure(data, &mut out),
        DetectedFormat::Sqlite => walk_sqlite_schema(data, &mut out),
        DetectedFormat::XlsBinary => {
            if let Ok(wb) = extract_container_entry(data, "Workbook", 2 * 1024 * 1024)
                .or_else(|_| extract_container_entry(data, "Book", 2 * 1024 * 1024))
            {
                walk_biff8_stream(&wb, &mut out);
            }
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {

    /// A SQLite file whose DDL is followed by bytes that are not UTF-8: the snippet and the offsets are of the file's bytes,
    /// and no snippet is cut inside a character.
    #[test]
    fn sqlite_ddl_next_to_invalid_utf8_is_read_without_panicking_at_its_byte_offset() {
        for pad in 0..4 {
            let mut db = b"SQLite format 3\0".to_vec();
            db.resize(100, 0);
            db[16..18].copy_from_slice(&4096u16.to_be_bytes());
            db[56..60].copy_from_slice(&1u32.to_be_bytes());
            db.extend(std::iter::repeat_n(0xFFu8, 5));
            let at = db.len();
            db.extend_from_slice(b"CREATE TABLE t(a)");
            db.extend(std::iter::repeat_n(b'x', 60 + pad));
            db.extend(std::iter::repeat_n(0xFFu8, 8));
            let records = decode_structured_records(&db, DetectedFormat::Sqlite);
            let ddl = records.iter().find(|r| r.kind == "SQLite DDL").expect("the CREATE TABLE is found");
            assert_eq!(ddl.offset, at, "the offset is the DDL's offset in the file");
            assert!(ddl.detail.starts_with("CREATE TABLE t(a)"));
        }
        // The same for PDF keywords after bytes that are not UTF-8.
        let mut pdf = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let at = pdf.len();
        pdf.extend_from_slice(b"1 0 obj << /Type /Catalog >> endobj");
        let recs = decode_structured_records(&pdf, DetectedFormat::Pdf);
        assert_eq!(recs.iter().find(|r| r.kind == "PDF Catalog").unwrap().offset, at + 11);
    }

    /// Offsets and counts at the ends of their ranges are skipped, not summed past `usize` (on 32-bit targets) or past the stream.
    #[test]
    fn ole_property_offsets_and_counts_at_their_limits_are_skipped() {
        let mut stream = vec![0u8; 48];
        stream[0..2].copy_from_slice(&0xFFFEu16.to_le_bytes());
        stream[24..28].copy_from_slice(&1u32.to_le_bytes());
        stream[44..48].copy_from_slice(&48u32.to_le_bytes());
        // Section: size, 3 properties (Title, Author, Subject) with offsets past the stream and huge string counts.
        stream.extend_from_slice(&0u32.to_le_bytes());
        stream.extend_from_slice(&3u32.to_le_bytes());
        for (pid, off) in [(2u32, u32::MAX), (4, u32::MAX - 7), (3, 32)] {
            stream.extend_from_slice(&pid.to_le_bytes());
            stream.extend_from_slice(&off.to_le_bytes());
        }
        stream.extend_from_slice(&31u32.to_le_bytes());
        stream.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_ole_summary_properties(&stream).is_empty());
        let mut far = stream.clone();
        far[44..48].copy_from_slice(&(u32::MAX - 3).to_le_bytes());
        assert!(decode_ole_summary_properties(&far).is_empty());
    }

    use super::*;

    #[test]
    fn sniffs_extension_mismatch_and_encodings() {
        let html_table = b"<html><body><table><tr><td>A</td></tr></table></body></html>";
        let res = sniff_format(html_table, Some("report.xls"));
        assert_eq!(res.format, DetectedFormat::Html);
        assert!(res.extension_mismatch);

        let (sjis_bytes, _, _) = encoding_rs::SHIFT_JIS.encode("氏名,住所\n山田,東京\n");
        let csv_res = sniff_format(&sjis_bytes, Some("roster.csv"));
        assert_eq!(csv_res.format, DetectedFormat::Csv);
        assert_eq!(csv_res.encoding_guess, Some("Shift-JIS (CP932)"));
        assert!(!csv_res.extension_mismatch);
    }

    #[test]
    fn sniffs_and_inspects_cfb_and_zip_containers() {
        let cfb_bytes = ibis_ooxml::cfb::write(&[
            ibis_ooxml::cfb::Item::stream("Workbook", vec![1, 2, 3, 4]),
        ]);
        let res = sniff_format(&cfb_bytes, Some("unknown.bin"));
        assert_eq!(res.format, DetectedFormat::XlsBinary);
        assert!(res.extension_mismatch);

        let summary = inspect_container(&cfb_bytes).unwrap();
        assert_eq!(summary.container_kind, "CFB/OLE");
        assert!(summary.entries.iter().any(|e| e.path == "Workbook" && e.size == 4));
    }

    #[test]
    fn formats_hexdump_scalars_and_strings() {
        let mut buf = b"HEAD".to_vec();
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&[0x54, 0x00, 0x45, 0x00, 0x53, 0x00, 0x54, 0x00]); // "TEST" UTF-16LE

        let lines = format_hexdump(&buf, 0, buf.len(), TextEncodingView::Ascii);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].hex.starts_with("48 45 41 44"));

        let scalars = inspect_scalars(&buf[4..]);
        assert_eq!(scalars.u32_le, Some(16));

        let strings = extract_strings(&buf, 4, 20);
        assert!(strings.iter().any(|s| s.encoding == "ASCII" && s.value == "HEAD"));
        assert!(strings.iter().any(|s| s.encoding == "UTF-16LE" && s.value == "TEST"));
    }

    #[test]
    fn computes_stats_extracts_entry_and_formats_markdown() {
        let cfb_bytes = ibis_ooxml::cfb::write(&[
            ibis_ooxml::cfb::Item::stream("Workbook", b"BIFF8-STREAM-DATA".to_vec()),
            ibis_ooxml::cfb::Item::stream("vbaProject.bin", vec![0xFF; 64]),
        ]);
        let sniff = sniff_format(&cfb_bytes, Some("macro.xls"));
        let container = inspect_container(&cfb_bytes);
        let stats = compute_binary_stats(&cfb_bytes, &sniff, container.as_ref());
        assert!(stats.magic_hex.starts_with("D0 CF 11 E0"));
        assert!(stats.entropy > 0.0);
        assert!(stats.anomalies.iter().any(|a| a.contains("VBA")));

        let inner = extract_container_entry(&cfb_bytes, "Workbook", 1024).unwrap();
        assert_eq!(inner, b"BIFF8-STREAM-DATA");

        let strings = extract_strings(&inner, 4, 10);
        let md = format_inspect_markdown(
            "macro.xls",
            cfb_bytes.len(),
            &sniff,
            &stats,
            container.as_ref(),
            &strings,
        );
        assert!(md.contains("CFB/OLE"));
        assert!(md.contains("Anomalies"));
    }

    #[test]
    fn computes_minimap_and_hex_cells() {
        let mut buf = vec![0u8; 64];
        buf[0..8].copy_from_slice(b"ABCD1234");
        buf[32..40].fill(0xFF);
        let minimap = compute_minimap(&buf, 4);
        assert_eq!(minimap.len(), 4);
        assert_eq!(minimap[0].offset, 0);

        let cells = format_hexdump_cells(&buf, 0, 16, TextEncodingView::Ascii);
        assert_eq!(cells.len(), 1);
        assert_eq!(cells[0].cells[0].kind, ByteKind::Ascii);
        assert_eq!(cells[0].cells[8].kind, ByteKind::Null);
    }

    #[test]
    fn searches_hex_utf8_and_utf16le() {
        let mut buf = b"PREFIX_MAGIC_".to_vec();
        buf.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
        buf.extend_from_slice(&[0x48, 0x00, 0x49, 0x00]); // "HI" UTF-16LE

        let hex_hits = search_binary(&buf, "hex:DE AD BE EF", 0, 10).unwrap();
        assert_eq!(hex_hits.len(), 1);
        assert_eq!(hex_hits[0].offset, 13);

        let text_hits = search_binary(&buf, "MAGIC", 0, 10).unwrap();
        assert_eq!(text_hits.len(), 1);
        assert_eq!(text_hits[0].mode, "utf8");

        let utf16_hits = search_binary(&buf, "HI", 0, 10).unwrap();
        assert!(utf16_hits.iter().any(|h| h.mode == "utf16le" && h.offset == 17));
    }

    #[test]
    fn diffs_two_binary_buffers_with_context() {
        let a = b"HEADER_0001_BODY_TAIL";
        let b = b"HEADER_0002_BODY_TAIL_EXTRA";
        let diff = diff_binary(a, b, 20);
        assert_eq!(diff.common_prefix_len, 10);
        assert_eq!(diff.diff_runs.len(), 2);
        assert_eq!(diff.diff_runs[0].offset, 10);
        assert_eq!(diff.diff_runs[0].ascii_a, "1");
        assert_eq!(diff.diff_runs[0].ascii_b, "2");
        assert!(diff.markdown_summary.contains("Binary Diff"));
    }

    #[test]
    fn evaluates_builtin_and_custom_schema_overlay() {
        let cfb = ibis_ooxml::cfb::write(&[
            ibis_ooxml::cfb::Item::stream("Workbook", vec![1, 2, 3, 4]),
        ]);
        let specs = builtin_schema_for_format(DetectedFormat::XlsBinary, &cfb);
        let eval = evaluate_schema_overlay(&cfb, &specs);
        assert!(eval.iter().any(|f| f.name == "Signature" && f.raw_hex.starts_with("D0 CF 11 E0")));
        assert!(eval.iter().any(|f| f.name == "ByteOrder" && f.value.contains("0xFFFE")));
    }

    #[test]
    fn suggests_and_executes_rescue_actions() {
        let html = b"<html><body><table><tr><th>Name</th><th>City</th></tr><tr><td>Yamada</td><td>Tokyo</td></tr></table></body></html>";
        let sniff = sniff_format(html, Some("fake.xls"));
        let actions = suggest_rescue_actions(html, &sniff, Some("fake.xls"));
        assert!(actions.iter().any(|a| a.kind == RescueActionKind::HtmlTableToCsv));
        assert!(actions.iter().any(|a| a.kind == RescueActionKind::FixExtension));

        let csv = execute_rescue(html, &sniff, RescueActionKind::HtmlTableToCsv, "fake.xls").unwrap();
        assert_eq!(csv.suggested_filename, "fake.rescued.csv");
        assert_eq!(String::from_utf8(csv.bytes).unwrap(), "Name,City\nYamada,Tokyo");

        let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("氏名,部署\n佐藤,開発\n");
        let csv_sniff = sniff_format(&sjis, Some("roster.csv"));
        let utf8_res = execute_rescue(&sjis, &csv_sniff, RescueActionKind::ConvertToUtf8, "roster.csv").unwrap();
        assert_eq!(utf8_res.suggested_filename, "roster.utf8.csv");
        assert_eq!(String::from_utf8(utf8_res.bytes).unwrap(), "氏名,部署\n佐藤,開発\n");
    }

    /// A page is `/Type /Page` (also written `/Type/Page`), not the page tree `/Type /Pages`; `xref` is not the end of
    /// `startxref`, nor `/Encrypt` the start of `/EncryptMetadata`; and the records are in file order even when cut.
    #[test]
    fn pdf_records_match_whole_tokens() {
        let pdf = b"%PDF-1.7\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type /Pages/Kids[3 0 R]/Count 1>>endobj\n\
3 0 obj<</Type/Page/Parent 2 0 R>>endobj\n4 0 obj<</EncryptMetadata false>>endobj\nxref\n0 1\nstartxref\n9\n%%EOF";
        let recs = decode_structured_records(pdf, DetectedFormat::Pdf);
        let kinds = |k: &str| recs.iter().filter(|r| r.kind == k).count();
        assert_eq!(kinds("PDF Page"), 1);
        assert_eq!(kinds("PDF Catalog"), 1);
        assert_eq!(kinds("PDF XRef"), 1);
        assert_eq!(kinds("PDF StartXRef"), 1);
        assert_eq!(kinds("PDF Encrypt"), 0);
        let page = recs.iter().find(|r| r.kind == "PDF Page").unwrap();
        assert_eq!(&pdf[page.offset..page.offset + page.len], b"/Type/Page");

        let mut many = b"%PDF-1.7\n".to_vec();
        for i in 0..100 {
            many.extend_from_slice(format!("{i} 0 obj<</Type /Page>>endobj\n").as_bytes());
        }
        many.extend_from_slice(b"1 0 obj<</Type /Catalog>>endobj\n");
        let recs = decode_structured_records(&many, DetectedFormat::Pdf);
        assert_eq!(recs.len(), 80);
        assert!(recs.windows(2).all(|w| w[0].offset <= w[1].offset));
    }

    #[test]
    fn decodes_biff8_png_and_pdf_records() {
        // BIFF8 BOF (0x0809, len=4, WorkbookGlobals) + BoundSheet (0x0085, "Sheet1") + EOF (0x000A)
        let mut biff = Vec::new();
        biff.extend_from_slice(&0x0809u16.to_le_bytes());
        biff.extend_from_slice(&4u16.to_le_bytes());
        biff.extend_from_slice(&[0x00, 0x06, 0x05, 0x00]);
        biff.extend_from_slice(&0x0085u16.to_le_bytes());
        biff.extend_from_slice(&14u16.to_le_bytes());
        biff.extend_from_slice(&[0, 0, 0, 0, 0, 0, 6, 0]);
        biff.extend_from_slice(b"Sheet1");
        biff.extend_from_slice(&0x000Au16.to_le_bytes());
        biff.extend_from_slice(&0u16.to_le_bytes());

        let biff_recs = decode_structured_records(&biff, DetectedFormat::XlsBinary);
        assert!(biff_recs.iter().any(|r| r.kind == "BIFF8 BOF" && r.detail.contains("WorkbookGlobals")));
        assert!(biff_recs.iter().any(|r| r.kind == "BoundSheet" && r.detail.contains("Sheet1")));
        assert!(biff_recs.iter().any(|r| r.kind == "BIFF8 EOF"));

        // Minimal PNG with IHDR (16x8) + IEND
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&16u32.to_be_bytes());
        png.extend_from_slice(&8u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        png.extend_from_slice(&[0, 0, 0, 0]); // dummy CRC
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(b"IEND");
        png.extend_from_slice(&[0, 0, 0, 0]);

        let png_recs = decode_structured_records(&png, DetectedFormat::Png);
        assert!(png_recs.iter().any(|r| r.kind == "PNG IHDR" && r.detail.contains("16x8")));
        assert!(png_recs.iter().any(|r| r.kind == "PNG IEND"));

        // Minimal PDF with Catalog + JavaScript
        let pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /JavaScript 2 0 R >> endobj\nxref\n%%EOF";
        let pdf_recs = decode_structured_records(pdf, DetectedFormat::Pdf);
        assert!(pdf_recs.iter().any(|r| r.kind == "PDF Catalog"));
        assert!(pdf_recs.iter().any(|r| r.kind == "PDF JavaScript"));
    }
}
