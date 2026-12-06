// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Pure-Rust, Wasm-compatible format sniffing, container inspection (CFB/OLE, ZIP),
//! encoding-aware hex dump, string extraction, and scalar data inspector.
use super::*;
use super::analysis::{decode_line_text, format_hex_slice};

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

