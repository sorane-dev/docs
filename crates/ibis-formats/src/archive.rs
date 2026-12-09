// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Bounded archive inspection and extraction for `.lzh` (LHA), `.zip`, and `.7z` detection.

#[cfg(feature = "archive-lzh")]
use delharc::Read as _;

use crate::{Error, Opened};

const MAX_ENTRIES: usize = 1024;
const MAX_ENTRY_BYTES: usize = 64 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveEntry {
    pub path: String,
    pub bytes: Vec<u8>,
}

pub fn is_7z(data: &[u8]) -> bool {
    data.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C])
}

pub fn is_zip(data: &[u8]) -> bool {
    data.starts_with(b"PK\x03\x04") || data.starts_with(b"PK\x05\x06")
}

pub fn is_lzh(data: &[u8]) -> bool {
    if data.len() < 22 {
        return false;
    }
    let method = &data[2..7];
    matches!(
        method,
        b"-lh0-"
            | b"-lh1-"
            | b"-lh2-"
            | b"-lh3-"
            | b"-lh4-"
            | b"-lh5-"
            | b"-lh6-"
            | b"-lh7-"
            | b"-lhd-"
            | b"-lzs-"
            | b"-lz4-"
            | b"-lz5-"
    )
}

pub fn sanitize_rel_path(raw: &str) -> Option<String> {
    let replaced = raw.replace('\\', "/");
    let mut parts = Vec::new();
    for seg in replaced.split('/') {
        let seg = seg.trim_matches('\0');
        if seg.is_empty() || seg == "." || seg == ".." {
            continue;
        }
        if seg.contains(':') {
            continue;
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

#[cfg(not(feature = "archive-lzh"))]
pub fn extract_lzh(_data: &[u8]) -> Result<Vec<ArchiveEntry>, Error> {
    Err(Error::new("LZH archive extraction is disabled (enable `archive-lzh` feature)"))
}

#[cfg(feature = "archive-lzh")]
pub fn extract_lzh(data: &[u8]) -> Result<Vec<ArchiveEntry>, Error> {
    let mut reader = delharc::LhaDecodeReader::new(data)
        .map_err(|e| Error::new(format!("invalid LZH archive: {e:?}")))?;
    let mut entries = Vec::new();
    let mut total_bytes = 0usize;
    loop {
        if entries.len() >= MAX_ENTRIES {
            return Err(Error::new("LZH archive exceeds 1024 entries"));
        }
        let header = reader.header();
        let is_dir = header.is_directory();
        let orig_size = header.original_size;
        let raw_name = header.parse_pathname_to_str();
        if !is_dir && let Some(path) = sanitize_rel_path(&raw_name) {
            if orig_size > MAX_ENTRY_BYTES as u64 {
                return Err(Error::new(format!("LZH entry {path} exceeds 64 MiB")));
            }
            if !reader.is_decoder_supported() {
                return Err(Error::new(format!("LZH entry {path} uses unsupported compression")));
            }
            let mut buf = vec![0u8; orig_size as usize];
            reader
                .read_exact(&mut buf)
                .map_err(|e| Error::new(format!("LZH read error for {path}: {e:?}")))?;
            reader
                .crc_check()
                .map_err(|e| Error::new(format!("LZH CRC error for {path}: {e:?}")))?;
            total_bytes = total_bytes.saturating_add(buf.len());
            if total_bytes > MAX_TOTAL_BYTES {
                return Err(Error::new("LZH archive exceeds 128 MiB total extracted size"));
            }
            entries.push(ArchiveEntry { path, bytes: buf });
        }
        if !reader
            .next_file()
            .map_err(|e| Error::new(format!("LZH header error: {e:?}")))?
        {
            break;
        }
    }
    Ok(entries)
}

pub fn extract_zip(data: &[u8]) -> Result<Vec<ArchiveEntry>, Error> {
    let archive = crate::zip::Archive::new(data)?;
    let mut entries = Vec::new();
    let mut total_bytes = 0usize;
    // `zip::Archive::names` is in no particular order (a hash map's): sort by path so the listing, the preview and which entries
    // the limits stop at are the same on every run.
    let mut names = archive.names();
    names.sort();
    for name in names {
        if entries.len() >= MAX_ENTRIES {
            return Err(Error::new("ZIP archive exceeds 1024 entries"));
        }
        if name.ends_with('/') {
            continue;
        }
        let Some(path) = sanitize_rel_path(&name) else { continue };
        let Some(bytes) = archive.read(&name)? else { continue };
        if bytes.len() > MAX_ENTRY_BYTES {
            return Err(Error::new(format!("ZIP entry {path} exceeds 64 MiB")));
        }
        total_bytes = total_bytes.saturating_add(bytes.len());
        if total_bytes > MAX_TOTAL_BYTES {
            return Err(Error::new("ZIP archive exceeds 128 MiB total extracted size"));
        }
        entries.push(ArchiveEntry { path, bytes });
    }
    Ok(entries)
}

#[cfg(not(all(not(target_family = "wasm"), feature = "archive-7z")))]
pub fn extract_7z(_data: &[u8]) -> Result<Vec<ArchiveEntry>, Error> {
    Err(Error::new("7z archive extraction is not supported in this build"))
}

#[cfg(all(not(target_family = "wasm"), feature = "archive-7z"))]
pub fn extract_7z(data: &[u8]) -> Result<Vec<ArchiveEntry>, Error> {
    let mut cursor = std::io::Cursor::new(data);
    let mut reader = sevenz_rust2::ArchiveReader::new(&mut cursor, sevenz_rust2::Password::empty())
        .map_err(|e| Error::new(format!("invalid 7z archive: {e}")))?;
    let mut entries = Vec::new();
    let mut total_bytes = 0usize;
    let mut limit_err: Option<Error> = None;

    reader
        .for_each_entries(|entry, r| {
            if entry.is_directory() {
                return Ok(true);
            }
            if entries.len() >= MAX_ENTRIES {
                limit_err = Some(Error::new("7z archive exceeds 1024 entries"));
                return Ok(false);
            }
            let Some(path) = sanitize_rel_path(entry.name()) else {
                return Ok(true);
            };
            if entry.size() > MAX_ENTRY_BYTES as u64 {
                limit_err = Some(Error::new(format!("7z entry {path} exceeds 64 MiB")));
                return Ok(false);
            }
            let mut buf = Vec::with_capacity(entry.size() as usize);
            std::io::Read::read_to_end(r, &mut buf)?;
            if buf.len() > MAX_ENTRY_BYTES {
                limit_err = Some(Error::new(format!("7z entry {path} exceeds 64 MiB")));
                return Ok(false);
            }
            total_bytes = total_bytes.saturating_add(buf.len());
            if total_bytes > MAX_TOTAL_BYTES {
                limit_err = Some(Error::new("7z archive exceeds 128 MiB total extracted size"));
                return Ok(false);
            }
            entries.push(ArchiveEntry { path, bytes: buf });
            Ok(true)
        })
        .map_err(|e| Error::new(format!("7z read error: {e}")))?;

    if let Some(err) = limit_err {
        return Err(err);
    }
    Ok(entries)
}

pub fn extract(data: &[u8]) -> Result<Vec<ArchiveEntry>, Error> {
    if is_lzh(data) {
        extract_lzh(data)
    } else if is_zip(data) {
        extract_zip(data)
    } else if is_7z(data) {
        extract_7z(data)
    } else {
        Err(Error::new("unsupported archive format"))
    }
}

pub(crate) fn append_entry_previews(md: &mut String, entries: &[ArchiveEntry]) {
    use base64::Engine as _;

    const MAX_IMAGE_PREVIEW_BYTES: usize = 2 * 1024 * 1024;
    const MAX_TEXT_PREVIEW_BYTES: usize = 64 * 1024;
    const MAX_DOC_PREVIEW_BYTES: usize = 4 * 1024 * 1024;
    const MAX_IMAGE_PREVIEWS: usize = 6;
    const MAX_TEXT_PREVIEWS: usize = 4;
    const MAX_DOC_PREVIEWS: usize = 3;
    const MAX_TEXT_CHARS: usize = 1500;

    let mut image_count = 0usize;
    let mut text_count = 0usize;
    let mut doc_count = 0usize;

    for entry in entries {
        let lower = entry.path.to_ascii_lowercase();
        let image_mime = if lower.ends_with(".png") {
            Some("image/png")
        } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
            Some("image/jpeg")
        } else if lower.ends_with(".gif") {
            Some("image/gif")
        } else if lower.ends_with(".webp") {
            Some("image/webp")
        } else if lower.ends_with(".svg") {
            Some("image/svg+xml")
        } else {
            None
        };

        if let Some(mime) = image_mime {
            if image_count < MAX_IMAGE_PREVIEWS && !entry.bytes.is_empty() && entry.bytes.len() <= MAX_IMAGE_PREVIEW_BYTES {
                let encoded = base64::engine::general_purpose::STANDARD.encode(&entry.bytes);
                md.push_str(&format!(
                    "\n### Preview: `{}`\n\n![{}](data:{};base64,{})\n",
                    entry.path,
                    entry.path,
                    mime,
                    encoded
                ));
                image_count += 1;
            }
            continue;
        }

        let is_text_like = lower.ends_with(".txt")
            || lower.ends_with(".md")
            || lower.ends_with(".csv")
            || lower.ends_with(".tsv")
            || lower.ends_with(".json")
            || lower.ends_with(".xml")
            || lower.ends_with(".log")
            || lower.ends_with(".ini")
            || lower.ends_with(".yaml")
            || lower.ends_with(".yml");

        if is_text_like && text_count < MAX_TEXT_PREVIEWS && !entry.bytes.is_empty() && entry.bytes.len() <= MAX_TEXT_PREVIEW_BYTES {
            let text = String::from_utf8_lossy(&entry.bytes);
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let mut preview: String = trimmed.chars().take(MAX_TEXT_CHARS).collect();
                if trimmed.chars().count() > MAX_TEXT_CHARS {
                    preview.push_str("\n... (truncated)");
                }
                let lang = lower.rsplit('.').next().unwrap_or("");
                md.push_str(&format!(
                    "\n### Content: `{}`\n\n```{}\n{}\n```\n",
                    entry.path,
                    lang,
                    preview
                ));
                text_count += 1;
            }
            continue;
        }

        let ext = lower.rsplit('.').next().unwrap_or("");
        let is_nested_doc = matches!(
            ext,
            "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "ifc" | "gml" | "citygml"
                | "idml" | "xtx" | "etax" | "mpp" | "mpx" | "xsn" | "pub" | "vsd" | "one"
                | "pages" | "numbers" | "key" | "stl" | "obj" | "glb" | "ics" | "vcf" | "p7s"
                | "kml" | "kmz" | "gpx"
        );
        if is_nested_doc
            && doc_count < MAX_DOC_PREVIEWS
            && !entry.bytes.is_empty()
            && entry.bytes.len() <= MAX_DOC_PREVIEW_BYTES
            && let Ok(extracted) = crate::extract::extract_to_markdown(Some(ext), &entry.bytes)
        {
            let trimmed = extracted.markdown.trim();
            if !trimmed.is_empty() {
                let mut preview: String = trimmed.chars().take(1200).collect();
                if trimmed.chars().count() > 1200 {
                    preview.push_str("\n... (truncated)");
                }
                md.push_str(&format!(
                    "\n### Document Preview: `{}`\n\n{}\n",
                    entry.path,
                    preview
                ));
                doc_count += 1;
            }
        }
    }
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let kind = if is_lzh(data) {
        "LZH"
    } else if is_zip(data) {
        "ZIP"
    } else if is_7z(data) {
        "7z"
    } else {
        return Err(Error::new("not a supported archive"));
    };
    let entries = extract(data)?;
    let mut md = format!(
        "# {kind} Archive ({} files)\n\n| File | Size (bytes) |\n| --- | ---: |\n",
        entries.len()
    );
    for entry in &entries {
        md.push_str(&format!(
            "| `{}` | {} |\n",
            entry.path.replace('|', "\\|"),
            entry.bytes.len()
        ));
    }
    append_entry_previews(&mut md, &entries);
    Ok(md)
}

pub fn open_lzh(data: &[u8]) -> Result<Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

pub fn open_transcoded_7z_zip(zip_bytes: &[u8]) -> Result<Opened, Error> {
    let entries = extract_zip(zip_bytes)?;
    let mut md = format!(
        "# 7z Archive ({} files)\n\n| File | Size (bytes) |\n| --- | ---: |\n",
        entries.len()
    );
    for entry in &entries {
        md.push_str(&format!(
            "| `{}` | {} |\n",
            entry.path.replace('|', "\\|"),
            entry.bytes.len()
        ));
    }
    append_entry_previews(&mut md, &entries);
    crate::markdown::open_markdown(md.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_archive_signatures() {
        assert!(is_7z(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C, 0x00, 0x04]));
        assert!(is_zip(b"PK\x03\x04rest"));
        let mut lzh = vec![0u8; 24];
        lzh[2..7].copy_from_slice(b"-lh5-");
        assert!(is_lzh(&lzh));
        assert!(!is_lzh(b"plain text"));
    }

    #[test]
    fn sanitizes_path_traversal() {
        assert_eq!(sanitize_rel_path("../../etc/passwd"), Some("etc/passwd".into()));
        assert_eq!(sanitize_rel_path("C:\\temp\\a.docx"), Some("temp/a.docx".into()));
        assert_eq!(sanitize_rel_path("/../.."), None);
    }

    #[test]
    fn zip_entries_come_out_sorted_by_path_whatever_the_archive_order() {
        let mut w = ibis_ooxml::zip::Writer::new();
        for name in ["z/last.txt", "b.txt", "a/first.txt", "m.txt", "c/d/e.txt"] {
            w.add(name, ibis_ooxml::zip::EntryMeta::default(), name.as_bytes()).unwrap();
        }
        let bytes = w.finish().unwrap();
        for _ in 0..20 {
            let paths: Vec<String> = extract(&bytes).unwrap().into_iter().map(|e| e.path).collect();
            assert_eq!(paths, ["a/first.txt", "b.txt", "c/d/e.txt", "m.txt", "z/last.txt"]);
        }
    }

    #[test]
    fn extracts_zip_and_renders_markdown() {
        let mut w = ibis_ooxml::zip::Writer::new();
        w.add("docs/hello.txt", ibis_ooxml::zip::EntryMeta::default(), b"hello").unwrap();
        w.add("img/icon.svg", ibis_ooxml::zip::EntryMeta::default(), b"<svg/>").unwrap();
        let bytes = w.finish().unwrap();
        let entries = extract(&bytes).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].path, "docs/hello.txt");
        assert_eq!(entries[0].bytes, b"hello");
        let md = to_markdown(&bytes).unwrap();
        assert!(md.contains("docs/hello.txt"));
        assert!(md.contains("### Content: `docs/hello.txt`"));
        assert!(md.contains("hello"));
        assert!(md.contains("data:image/svg+xml;base64,PHN2Zy8+"));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn extracts_7z_and_renders_markdown() {
        let mut out = Vec::new();
        {
            let mut writer = sevenz_rust2::ArchiveWriter::new(std::io::Cursor::new(&mut out)).unwrap();
            let entry = sevenz_rust2::ArchiveEntry::new_file("notes/info.txt");
            writer
                .push_archive_entry(entry, Some(std::io::Cursor::new(b"sevenz body".as_slice())))
                .unwrap();
            writer.finish().unwrap();
        }
        assert!(is_7z(&out));
        let entries = extract(&out).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "notes/info.txt");
        assert_eq!(entries[0].bytes, b"sevenz body");
        let md = to_markdown(&out).unwrap();
        assert!(md.contains("# 7z Archive"));
        assert!(md.contains("notes/info.txt"));
    }
}
