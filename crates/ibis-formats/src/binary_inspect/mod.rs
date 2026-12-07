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


mod analysis;
mod container;
mod rescue;
mod schema;

pub use analysis::*;
pub use container::*;
pub use rescue::*;
pub use schema::*;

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
        assert!(container::decode_ole_summary_properties(&stream).is_empty());
        let mut far = stream.clone();
        far[44..48].copy_from_slice(&(u32::MAX - 3).to_le_bytes());
        assert!(container::decode_ole_summary_properties(&far).is_empty());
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
