//! Apple iWork (`.pages`, `.numbers`, `.key`) inspector and QuickLook PDF / metadata opener.

use std::collections::HashSet;

use crate::{Error, Opened, zip::Archive};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IworkSummary {
    pub app_kind: &'static str,
    pub has_preview_pdf: bool,
    pub entry_count: usize,
    pub extracted_texts: Vec<String>,
}

/// Returns true when `data` is an Apple iWork ZIP package (`.pages`, `.numbers`, `.key`).
pub fn is_iwork(data: &[u8]) -> bool {
    if !data.starts_with(b"PK\x03\x04") {
        return false;
    }
    let Ok(archive) = Archive::new(data) else {
        return false;
    };
    let names = archive.names();
    let has_index_iwa = names
        .iter()
        .any(|n| n.starts_with("Index/") && n.ends_with(".iwa"));
    let has_quicklook_meta = names.iter().any(|n| n == "QuickLook/Preview.pdf")
        && names
            .iter()
            .any(|n| n == "Metadata/Properties.plist" || n == "index.apxl" || n == "index.xml");
    has_index_iwa || has_quicklook_meta
}

fn read_varint(src: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val = 0u64;
    let mut shift = 0u32;
    while *pos < src.len() && shift < 64 {
        let b = src[*pos];
        *pos += 1;
        val |= ((b & 0x7f) as u64) << shift;
        if (b & 0x80) == 0 {
            return Some(val);
        }
        shift += 7;
    }
    None
}

fn decompress_snappy_raw(src: &[u8], max_out: usize) -> Option<Vec<u8>> {
    let mut pos = 0usize;
    let uncompressed_len = read_varint(src, &mut pos)? as usize;
    if uncompressed_len > max_out {
        return None;
    }
    let mut out = Vec::with_capacity(uncompressed_len.min(65536));
    while pos < src.len() && out.len() < uncompressed_len {
        let tag = src[pos];
        pos += 1;
        match tag & 0x03 {
            0 => {
                let len_code = (tag >> 2) as usize;
                let lit_len = if len_code < 60 {
                    len_code + 1
                } else {
                    let extra = len_code - 59;
                    if pos + extra > src.len() {
                        return None;
                    }
                    let mut n = 0usize;
                    for i in 0..extra {
                        n |= (src[pos + i] as usize) << (i * 8);
                    }
                    pos += extra;
                    n + 1
                };
                if pos + lit_len > src.len() || out.len() + lit_len > uncompressed_len {
                    return None;
                }
                out.extend_from_slice(&src[pos..pos + lit_len]);
                pos += lit_len;
            }
            1 => {
                if pos >= src.len() {
                    return None;
                }
                let len = ((tag >> 2) & 0x07) as usize + 4;
                let offset = (((tag >> 5) as usize) << 8) | (src[pos] as usize);
                pos += 1;
                if offset == 0 || offset > out.len() || out.len() + len > uncompressed_len {
                    return None;
                }
                for _ in 0..len {
                    let b = out[out.len() - offset];
                    out.push(b);
                }
            }
            2 | 3 => {
                let off_bytes = if (tag & 0x03) == 2 { 2 } else { 4 };
                if pos + off_bytes > src.len() {
                    return None;
                }
                let len = (tag >> 2) as usize + 1;
                let mut offset = 0usize;
                for i in 0..off_bytes {
                    offset |= (src[pos + i] as usize) << (i * 8);
                }
                pos += off_bytes;
                if offset == 0 || offset > out.len() || out.len() + len > uncompressed_len {
                    return None;
                }
                for _ in 0..len {
                    let b = out[out.len() - offset];
                    out.push(b);
                }
            }
            _ => unreachable!(),
        }
    }
    Some(out)
}

/// The most one part of a package (`Metadata/Properties.plist`, an `.iwa`) may expand to, the most the Quick Look preview
/// may, and all the parts read together: a package of a few hundred KB could otherwise expand to gigabytes (each entry
/// may declare up to 4 GiB).
const MAX_PART_BYTES: usize = 32 * 1024 * 1024;
const MAX_PREVIEW_BYTES: usize = 128 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 256 * 1024 * 1024;

fn decompress_iwa(data: &[u8]) -> Vec<u8> {
    const MAX_IWA_OUT: usize = 8 * 1024 * 1024;
    let mut out = Vec::new();
    let mut pos = 0usize;
    let mut decoded_any = false;
    while pos + 4 <= data.len() {
        let chunk_type = data[pos];
        let chunk_len =
            (data[pos + 1] as usize) | ((data[pos + 2] as usize) << 8) | ((data[pos + 3] as usize) << 16);
        if chunk_type == 0x00 && chunk_len > 0 && pos + 4 + chunk_len <= data.len() {
            if let Some(chunk_out) =
                decompress_snappy_raw(&data[pos + 4..pos + 4 + chunk_len], MAX_IWA_OUT.saturating_sub(out.len()))
            {
                out.extend_from_slice(&chunk_out);
                decoded_any = true;
                pos += 4 + chunk_len;
                continue;
            }
        }
        break;
    }
    if decoded_any && !out.is_empty() {
        out
    } else {
        data.to_vec()
    }
}

fn is_clean_utf8_text(s: &str) -> bool {
    let t = s.trim();
    if t.chars().count() < 2 || t.starts_with("TSP.") {
        return false;
    }
    !t.chars().any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
}

fn extract_protobuf_utf8_strings(bytes: &[u8], depth: usize, out: &mut Vec<String>, seen: &mut HashSet<String>) {
    if depth > 4 || out.len() >= 120 {
        return;
    }
    let mut pos = 0usize;
    while pos < bytes.len() && out.len() < 120 {
        let Some(tag) = read_varint(bytes, &mut pos) else {
            break;
        };
        let wire_type = (tag & 0x07) as u8;
        let field_num = tag >> 3;
        if field_num == 0 {
            break;
        }
        match wire_type {
            0 => {
                if read_varint(bytes, &mut pos).is_none() {
                    break;
                }
            }
            1 => {
                if pos + 8 > bytes.len() {
                    break;
                }
                pos += 8;
            }
            2 => {
                let Some(len) = read_varint(bytes, &mut pos) else {
                    break;
                };
                let len = len as usize;
                if pos + len > bytes.len() {
                    break;
                }
                let slice = &bytes[pos..pos + len];
                pos += len;
                if let Ok(s) = std::str::from_utf8(slice) {
                    if is_clean_utf8_text(s) {
                        let t = s.trim().to_string();
                        if seen.insert(t.clone()) {
                            out.push(t);
                        }
                        continue;
                    }
                }
                if len >= 2 {
                    extract_protobuf_utf8_strings(slice, depth + 1, out, seen);
                }
            }
            5 => {
                if pos + 4 > bytes.len() {
                    break;
                }
                pos += 4;
            }
            _ => break,
        }
    }
}

fn extract_ascii_and_utf8_runs(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    extract_protobuf_utf8_strings(bytes, 0, &mut out, &mut seen);
    let mut cur = Vec::new();
    for &b in bytes {
        if (0x20..=0x7E).contains(&b) {
            cur.push(b);
        } else {
            if cur.len() >= 4 {
                if let Ok(s) = std::str::from_utf8(&cur) {
                    let t = s.trim();
                    if t.len() >= 4 && !t.starts_with("TSP.") && seen.insert(t.to_string()) {
                        out.push(t.to_string());
                    }
                }
            }
            cur.clear();
        }
    }
    if cur.len() >= 4 {
        if let Ok(s) = std::str::from_utf8(&cur) {
            let t = s.trim();
            if t.len() >= 4 && !t.starts_with("TSP.") && seen.insert(t.to_string()) {
                out.push(t.to_string());
            }
        }
    }
    out
}

/// Inspects an Apple iWork package.
pub fn inspect_iwork(data: &[u8]) -> Result<IworkSummary, Error> {
    if !is_iwork(data) {
        return Err(Error::new("Not an Apple iWork (.pages/.numbers/.key) package"));
    }
    let archive = Archive::new(data)?;
    let names = archive.names();
    let has_preview_pdf = names.iter().any(|n| n == "QuickLook/Preview.pdf");
    let app_kind = if names.iter().any(|n| n.contains("CalculationEngine")) {
        "Apple Numbers (.numbers)"
    } else if names.iter().any(|n| n.contains("Slide")) {
        "Apple Keynote (.key)"
    } else {
        "Apple Pages (.pages)"
    };

    let mut extracted_texts = Vec::new();
    let mut remaining = MAX_TOTAL_BYTES;
    if let Ok(Some(props)) = archive.read_bounded("Metadata/Properties.plist", MAX_PART_BYTES) {
        remaining -= props.len();
        extracted_texts.extend(extract_ascii_and_utf8_runs(&props));
    }
    for name in &names {
        if extracted_texts.len() >= 80 {
            break;
        }
        if name.ends_with(".iwa") {
            // A part that is too large (or past what the package may still expand to) is skipped like a broken one.
            if let Ok(Some(bytes)) = archive.read_bounded(name, MAX_PART_BYTES.min(remaining)) {
                remaining -= bytes.len();
                let decompressed = decompress_iwa(&bytes);
                for t in extract_ascii_and_utf8_runs(&decompressed) {
                    if extracted_texts.len() >= 80 {
                        break;
                    }
                    if !extracted_texts.contains(&t) {
                        extracted_texts.push(t);
                    }
                }
            }
        }
    }

    Ok(IworkSummary {
        app_kind,
        has_preview_pdf,
        entry_count: names.len(),
        extracted_texts,
    })
}

/// Opens an Apple iWork package: prefers `QuickLook/Preview.pdf` as `Kind::Pdf`, falling back to Markdown.
pub fn open_iwork(data: &[u8]) -> Result<Opened, Error> {
    let archive = Archive::new(data)?;
    if let Ok(Some(pdf_bytes)) = archive.read_bounded("QuickLook/Preview.pdf", MAX_PREVIEW_BYTES) {
        if pdf_bytes.starts_with(b"%PDF-") {
            return crate::save::open(pdf_bytes);
        }
    }
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

/// Renders an Apple iWork package summary as Markdown.
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let s = inspect_iwork(data)?;
    let mut out = format!("# {}\n\n", s.app_kind);
    out.push_str("## パッケージ概要\n\n");
    out.push_str("| 項目 | 内容 |\n| --- | --- |\n");
    out.push_str(&format!("| アプリケーション | {} |\n", s.app_kind));
    out.push_str(&format!("| 収録ファイル数 | {} |\n", s.entry_count));
    out.push_str(&format!(
        "| QuickLook Preview.pdf | {} |\n\n",
        if s.has_preview_pdf { "あり" } else { "なし" }
    ));

    if !s.extracted_texts.is_empty() {
        out.push_str("## 抽出メタデータ・テキスト\n\n");
        for t in &s.extracted_texts {
            out.push_str(&format!("- {t}\n"));
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for &(name, content) in files {
            let offset = out.len() as u32;
            let nb = name.as_bytes();
            let sz = content.len() as u32;
            out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&[0u8; 12]);
            out.extend_from_slice(&sz.to_le_bytes());
            out.extend_from_slice(&sz.to_le_bytes());
            out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(nb);
            out.extend_from_slice(content);

            central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&[0u8; 12]);
            central.extend_from_slice(&sz.to_le_bytes());
            central.extend_from_slice(&sz.to_le_bytes());
            central.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0u8; 12]);
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(nb);
        }
        let cd_off = out.len() as u32;
        let cd_sz = central.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_sz.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn detects_and_inspects_iwork_package() {
        let zip = build_stored_zip(&[
            ("Index/Document.iwa", b"\x00\x01Hello iWork Pages Document\x00"),
            ("Metadata/Properties.plist", b"Pages 14.0"),
        ]);
        assert!(is_iwork(&zip));
        let summary = inspect_iwork(&zip).expect("inspect_iwork");
        assert_eq!(summary.app_kind, "Apple Pages (.pages)");
        let md = to_markdown(&zip).expect("to_markdown");
        assert!(md.contains("Hello iWork Pages Document"));
    }

    #[test]
    fn detects_and_extracts_snappy_protobuf_iwa() {
        // Protobuf field #1 (tag 0x0A), length-delimited UTF-8 string
        let text = "令和8年度 業務計画書".as_bytes();
        let mut proto = vec![0x0A, text.len() as u8];
        proto.extend_from_slice(text);
        // Raw Snappy block: varint uncompressed length + literal tag ((len - 1) << 2)
        let mut snappy = vec![proto.len() as u8, ((proto.len() as u8 - 1) << 2)];
        snappy.extend_from_slice(&proto);
        // IWA framing: 0x00 + 24-bit LE compressed chunk length
        let len = snappy.len() as u32;
        let mut iwa = vec![0x00, (len & 0xFF) as u8, ((len >> 8) & 0xFF) as u8, ((len >> 16) & 0xFF) as u8];
        iwa.extend_from_slice(&snappy);

        let zip = build_stored_zip(&[
            ("Index/Document.iwa", &iwa),
            ("Metadata/Properties.plist", b"Pages 14.2"),
        ]);
        let md = to_markdown(&zip).expect("to_markdown");
        assert!(md.contains("令和8年度 業務計画書"));
    }
}
