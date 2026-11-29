// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Pure-Rust, Wasm-compatible format sniffing, container inspection (CFB/OLE, ZIP),
//! encoding-aware hex dump, string extraction, and scalar data inspector.

use std::sync::Arc;

use serde::Serialize;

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
            Self::Sqlite => &["sqlite", "sqlite3", "db"],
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
    let sec_offset = u32::from_le_bytes([stream[44], stream[45], stream[46], stream[47]]) as usize;
    if sec_offset + 8 > stream.len() {
        return out;
    }
    let prop_count = u32::from_le_bytes([
        stream[sec_offset + 4],
        stream[sec_offset + 5],
        stream[sec_offset + 6],
        stream[sec_offset + 7],
    ]) as usize;

    let label_for_pid = |pid: u32| -> Option<&'static str> {
        match pid {
            2 => Some("Title"),
            3 => Some("Subject"),
            4 => Some("Author"),
            5 => Some("Keywords"),
            6 => Some("Comments"),
            8 => Some("LastSavedBy"),
            18 => Some("Application"),
            _ => None,
        }
    };

    for i in 0..prop_count.min(64) {
        let entry_off = sec_offset + 8 + i * 8;
        if entry_off + 8 > stream.len() {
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
        let val_off = sec_offset + rel_off;
        if val_off + 8 > stream.len() {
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
        if vt == 30 && data_off + count <= stream.len() {
            let raw = &stream[data_off..data_off + count];
            let trimmed = raw.split(|&b| b == 0).next().unwrap_or(raw);
            let (cow, _, _) = encoding_rs::SHIFT_JIS.decode(trimmed);
            let val = cow.trim().to_string();
            if !val.is_empty() {
                out.push((label.to_string(), val));
            }
        } else if vt == 31 && data_off + count * 2 <= stream.len() {
            let raw = &stream[data_off..data_off + count * 2];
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
                reader.stream_path_bounded(&e.path, 16 * 1024 * 1024).map(|b| b.len()).unwrap_or(0)
            };
            entries.push(ContainerEntry {
                path: e.path.clone(),
                is_dir: e.is_storage,
                size,
                compressed_size: None,
            });
        }
        let ole_properties = reader
            .stream_path_bounded("\u{5}SummaryInformation", 512 * 1024)
            .map(|b| decode_ole_summary_properties(&b))
            .unwrap_or_default();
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

#[cfg(test)]
mod tests {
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
}
