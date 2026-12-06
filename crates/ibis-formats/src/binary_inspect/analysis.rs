// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Pure-Rust, Wasm-compatible format sniffing, container inspection (CFB/OLE, ZIP),
//! encoding-aware hex dump, string extraction, and scalar data inspector.
use super::*;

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

pub(super) fn decode_line_text(chunk: &[u8], enc: TextEncodingView) -> String {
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

pub(super) fn format_hex_slice(bytes: &[u8]) -> String {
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

