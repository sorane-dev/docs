//! Microsoft Publisher (`.pub` OLE2 CFB / Quill) inspector, page preview SVG renderer, and Markdown exporter.

use std::collections::HashSet;

use crate::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublisherImage {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublisherSummary {
    pub title: String,
    pub stream_count: usize,
    pub embedded_image_count: usize,
    pub has_quill_story: bool,
    pub paragraphs: Vec<String>,
    pub images: Vec<PublisherImage>,
}

/// Returns true when `data` is a Microsoft Publisher (`.pub`) CFB container.
/// The most all the streams read from one file may add up to. The directory entries of a CFB file may share their sectors,
/// so a file of a few MB could otherwise have each of thousands of entries read (and scanned) again.
const MAX_TOTAL_STREAM_BYTES: usize = 64 * 1024 * 1024;

pub fn is_publisher(data: &[u8]) -> bool {
    if !data.starts_with(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1") {
        return false;
    }
    let Ok(cfb) = ibis_ooxml::cfb::Reader::new(std::borrow::Cow::Borrowed(data)) else {
        return false;
    };
    let Ok(dir) = cfb.directory() else {
        return false;
    };
    let paths: Vec<&str> = dir.iter().map(|e| e.path.as_str()).collect();
    let has_quill = paths
        .iter()
        .any(|p| *p == "Quill" || p.starts_with("Quill/") || p.ends_with("/CONTENTS"));
    let has_contents = paths.iter().any(|p| *p == "Contents");
    let is_other_office = paths.iter().any(|p| {
        *p == "WordDocument"
            || *p == "Workbook"
            || *p == "PowerPoint Document"
            || p.ends_with("TBkndTask")
    });
    !is_other_office && (has_quill || has_contents)
}

fn extract_utf16le_paragraphs(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut cur = Vec::new();
    let mut i = 0usize;

    while i + 1 < bytes.len() {
        let u = u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        i += 2;
        if u == 0x000D || u == 0x000A {
            if cur.len() >= 2 {
                let s = String::from_utf16_lossy(&cur).trim().to_string();
                if s.chars().count() >= 2 && seen.insert(s.clone()) {
                    out.push(s);
                }
            }
            cur.clear();
            continue;
        }
        let ch = char::from_u32(u as u32);
        let printable = matches!(
            ch,
            Some(c) if (c.is_ascii_graphic() || c == ' ' || ('\u{3000}'..='\u{9FFF}').contains(&c) || ('\u{FF00}'..='\u{FFEF}').contains(&c))
        );
        if printable {
            cur.push(u);
        } else {
            if cur.len() >= 3 {
                let s = String::from_utf16_lossy(&cur).trim().to_string();
                if s.chars().count() >= 3 && seen.insert(s.clone()) {
                    out.push(s);
                }
            }
            cur.clear();
        }
    }
    if cur.len() >= 3 {
        let s = String::from_utf16_lossy(&cur).trim().to_string();
        if s.chars().count() >= 3 && seen.insert(s.clone()) {
            out.push(s);
        }
    }
    out
}

fn extract_embedded_images(bytes: &[u8], images: &mut Vec<PublisherImage>) -> usize {
    let mut count = 0usize;
    let mut i = 0usize;
    while i + 8 <= bytes.len() {
        if bytes[i..].starts_with(b"\x89PNG\r\n\x1a\n") {
            count += 1;
            if images.len() < 8 {
                let max_end = (i + 2 * 1024 * 1024).min(bytes.len());
                if let Some(iend_rel) = bytes[i..max_end]
                    .windows(12)
                    .position(|w| w == b"\x00\x00\x00\x00IEND\xAE\x42\x60\x82")
                {
                    let end = i + iend_rel + 12;
                    images.push(PublisherImage {
                        mime: "image/png",
                        bytes: bytes[i..end].to_vec(),
                    });
                    i = end;
                    continue;
                }
            }
        } else if bytes[i..].starts_with(b"\xFF\xD8\xFF") {
            count += 1;
            if images.len() < 8 {
                let max_end = (i + 2 * 1024 * 1024).min(bytes.len());
                if let Some(eoi_rel) = bytes[i + 3..max_end]
                    .windows(2)
                    .position(|w| w == b"\xFF\xD9")
                {
                    let end = i + 3 + eoi_rel + 2;
                    if end - i >= 64 {
                        images.push(PublisherImage {
                            mime: "image/jpeg",
                            bytes: bytes[i..end].to_vec(),
                        });
                        i = end;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    count
}

/// Inspects a Microsoft Publisher `.pub` file and extracts Quill text paragraphs, embedded images, and metadata.
pub fn inspect_publisher(data: &[u8]) -> Result<PublisherSummary, Error> {
    if !is_publisher(data) {
        return Err(Error::new("Not a Microsoft Publisher (.pub) file"));
    }
    let cfb = ibis_ooxml::cfb::Reader::new(std::borrow::Cow::Borrowed(data))
        .map_err(|e| Error::new(format!("Invalid Publisher CFB: {e}")))?;
    let dir = cfb
        .directory()
        .map_err(|e| Error::new(format!("Failed to read Publisher directory: {e}")))?;

    let mut stream_count = 0usize;
    let mut embedded_image_count = 0usize;
    let mut has_quill_story = false;
    let mut paragraphs = Vec::new();
    let mut images = Vec::new();
    let mut seen = HashSet::new();

    // Prioritize Quill/QuillSub/CONTENTS first
    let mut quill_paths = Vec::new();
    let mut other_paths = Vec::new();
    for entry in dir {
        if entry.is_storage {
            continue;
        }
        stream_count += 1;
        if entry.path.contains("Quill") || entry.path.ends_with("CONTENTS") {
            has_quill_story = true;
            quill_paths.push(entry.path.clone());
        } else {
            other_paths.push(entry.path.clone());
        }
    }

    let mut remaining = MAX_TOTAL_STREAM_BYTES;
    for path in quill_paths.into_iter().chain(other_paths) {
        let Ok(bytes) = cfb.stream_path_bounded(&path, (8 * 1024 * 1024).min(remaining)) else {
            continue;
        };
        remaining -= bytes.len();
        embedded_image_count += extract_embedded_images(&bytes, &mut images);
        if path.contains("Quill") || path.ends_with("CONTENTS") || (!has_quill_story && path == "Contents") {
            for p in extract_utf16le_paragraphs(&bytes) {
                if paragraphs.len() >= 200 {
                    break;
                }
                if seen.insert(p.clone()) {
                    paragraphs.push(p);
                }
            }
        }
    }

    let title = paragraphs
        .first()
        .cloned()
        .unwrap_or_else(|| "Microsoft Publisher ドキュメント".to_string());

    Ok(PublisherSummary {
        title,
        stream_count,
        embedded_image_count,
        has_quill_story,
        paragraphs,
        images,
    })
}

use crate::format_util::escape_xml;

/// Renders a page-card SVG preview of extracted Microsoft Publisher stories and embedded images.
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let summary = inspect_publisher(data)?;
    if summary.paragraphs.is_empty() && summary.images.is_empty() {
        return Ok(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string(),
        );
    }

    let vw = 680.0;
    let page_w = 595.0;
    let page_x = (vw - page_w) * 0.5;
    let visible: Vec<&String> = summary.paragraphs.iter().take(16).collect();
    let text_h = visible.len() as f64 * 32.0;
    let img_rows = if summary.images.is_empty() {
        0
    } else {
        (summary.images.len().min(6) + 2) / 3
    };
    let img_gallery_h = img_rows as f64 * 124.0;
    let page_h = (text_h + img_gallery_h + 96.0).max(320.0);
    let vh = page_h + 76.0;

    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {vw:.1} {vh:.1}\" width=\"{vw:.0}\" height=\"{vh:.0}\">\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#e2e8f0\"/>\n\
         <rect x=\"0\" y=\"0\" width=\"{vw:.1}\" height=\"36\" fill=\"#0f172a\"/>\n\
         <text x=\"16\" y=\"23\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\" fill=\"#f8fafc\">[Publisher] {} ({} 段落 / {} 画像)</text>\n\
         <rect x=\"{page_x:.1}\" y=\"54\" width=\"{page_w:.1}\" height=\"{page_h:.1}\" fill=\"#ffffff\" stroke=\"#64748b\" stroke-width=\"1.2\"/>\n\
         <rect x=\"{:.1}\" y=\"78\" width=\"{:.1}\" height=\"{:.1}\" fill=\"none\" stroke=\"#f472b6\" stroke-width=\"0.8\" stroke-dasharray=\"3,2\"/>\n",
        escape_xml(&summary.title.chars().take(32).collect::<String>()),
        summary.paragraphs.len(),
        summary.embedded_image_count,
        page_x + 28.0,
        page_w - 56.0,
        page_h - 48.0
    );

    for (idx, para) in visible.iter().enumerate() {
        let y = 92.0 + idx as f64 * 32.0;
        let snippet: String = para.chars().take(48).collect();
        let (fill, stroke, fsize, weight) = if idx == 0 {
            ("#eff6ff", "#2563eb", 13, "bold")
        } else {
            ("#f8fafc", "#cbd5e1", 11, "normal")
        };
        out.push_str(&format!(
            "<rect x=\"{:.1}\" y=\"{y:.1}\" width=\"{:.1}\" height=\"24\" rx=\"3\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"0.9\"/>\n\
             <text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"{fsize}\" font-weight=\"{weight}\" fill=\"#0f172a\">{}</text>\n",
            page_x + 36.0,
            page_w - 72.0,
            page_x + 44.0,
            y + 16.0,
            escape_xml(&snippet)
        ));
    }

    if !summary.images.is_empty() {
        let img_top = 104.0 + text_h;
        let cell_w = (page_w - 96.0) / 3.0;
        let cell_h = 108.0;
        for (idx, img) in summary.images.iter().take(6).enumerate() {
            let col = idx % 3;
            let row = idx / 3;
            let ix = page_x + 36.0 + col as f64 * (cell_w + 12.0);
            let iy = img_top + row as f64 * (cell_h + 12.0);
            let b64 = crate::markdown::encode_base64(&img.bytes);
            out.push_str(&format!(
                "<rect x=\"{ix:.1}\" y=\"{iy:.1}\" width=\"{cell_w:.1}\" height=\"{cell_h:.1}\" rx=\"4\" fill=\"#f1f5f9\" stroke=\"#94a3b8\" stroke-width=\"0.9\"/>\n\
                 <image x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" href=\"data:{};base64,{b64}\" preserveAspectRatio=\"xMidYMid meet\"/>\n",
                ix + 4.0,
                iy + 4.0,
                cell_w - 8.0,
                cell_h - 8.0,
                img.mime
            ));
        }
    }

    out.push_str("</svg>\n");
    Ok(out)
}

/// Renders a Microsoft Publisher `.pub` file as structured Markdown.
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let s = inspect_publisher(data)?;
    let mut out = format!("# {}\n\n", s.title);
    out.push_str("## ドキュメント概要\n\n");
    out.push_str("| 項目 | 内容 |\n| --- | --- |\n");
    out.push_str("| 形式 | Microsoft Publisher (`.pub` / OLE2 CFB) |\n");
    out.push_str(&format!("| CFB ストリーム数 | {} |\n", s.stream_count));
    out.push_str(&format!(
        "| Quill テキストストリーム | {} |\n",
        if s.has_quill_story { "あり" } else { "なし" }
    ));
    out.push_str(&format!("| 検出画像シグネチャ数 | {} |\n", s.embedded_image_count));
    out.push_str(&format!("| 抽出段落数 | {} |\n\n", s.paragraphs.len()));

    if !s.paragraphs.is_empty() {
        out.push_str("## 抽出テキスト\n\n");
        for p in &s.paragraphs {
            out.push_str(&format!("{p}\n\n"));
        }
    }

    Ok(out)
}

/// Opens a Microsoft Publisher `.pub` file as a [`crate::Opened`] Presentation with native editable shapes.
pub fn open_presentation(data: &[u8]) -> Result<crate::Opened, Error> {
    let summary = inspect_publisher(data)?;
    let md_notes = to_markdown(data).ok();
    if summary.paragraphs.is_empty() {
        let svg = to_svg(data)?;
        return crate::format_util::svg_to_presentation(&svg, md_notes);
    }

    let mut opened = crate::save::open(crate::blank::blank_file(crate::Kind::Presentation)?)?;
    let slide_size = opened.presentation.slide_size;
    let chunks: Vec<&[String]> = summary.paragraphs.chunks(8).take(16).collect();
    let total_pages = chunks.len();
    let template = opened.presentation.slides.first().cloned();
    let mut next_id = 1000u64;

    for (idx, chunk) in chunks.into_iter().enumerate() {
        if idx > 0
            && let Some(mut cloned) = template.clone()
        {
            cloned.id = ibis_doc_model::SlideId(256 + idx as u64);
            cloned.shapes.clear();
            cloned.notes.clear();
            opened.presentation.slides.push(cloned);
        }
        let header = format!(
            "[Microsoft Publisher] Page {}/{} ({} 段落 / {} 画像)",
            idx + 1,
            total_pages,
            summary.paragraphs.len(),
            summary.images.len()
        );
        let shapes = crate::format_util::build_card_shapes(
            &header,
            chunk,
            2,
            slide_size,
            &mut next_id,
            0x0F766E,
        );
        if let Some(slide) = opened.presentation.slides.get_mut(idx) {
            slide.shapes = shapes;
            if idx == 0
                && let Some(md) = &md_notes
            {
                slide.notes = md.clone();
            }
        }
    }
    Ok(opened)
}

/// Converts a Microsoft Publisher `.pub` file into `.pptx` bytes.
pub fn to_pptx_bytes(data: &[u8]) -> Result<Vec<u8>, Error> {
    let opened = open_presentation(data)?;
    opened
        .source
        .save(&opened.presentation, Default::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_publisher_cfb_to_markdown_and_svg() {
        let mut quill_bytes = Vec::new();
        for u in "令和8年度 地域防災パンフレット\r町内会連絡先一覧\r避難所マップ".encode_utf16() {
            quill_bytes.extend_from_slice(&u.to_le_bytes());
        }
        let mut contents = vec![0u8; 8];
        contents.extend_from_slice(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x00IEND\xAE\x42\x60\x82");
        let pub_bytes = ibis_ooxml::cfb::write(&[
            ibis_ooxml::cfb::Item::storage("Quill"),
            ibis_ooxml::cfb::Item::storage("Quill/QuillSub"),
            ibis_ooxml::cfb::Item::stream("Quill/QuillSub/CONTENTS", quill_bytes),
            ibis_ooxml::cfb::Item::stream("Contents", contents),
        ]);

        assert!(is_publisher(&pub_bytes));
        let summary = inspect_publisher(&pub_bytes).expect("inspect_publisher");
        assert!(summary.has_quill_story);
        assert_eq!(summary.paragraphs.len(), 3);
        assert_eq!(summary.embedded_image_count, 1);
        assert_eq!(summary.images.len(), 1);
        assert_eq!(summary.paragraphs[0], "令和8年度 地域防災パンフレット");

        let md = to_markdown(&pub_bytes).expect("to_markdown");
        assert!(md.contains("Microsoft Publisher"));
        assert!(md.contains("避難所マップ"));

        let svg = to_svg(&pub_bytes).expect("to_svg");
        assert!(svg.contains("[Publisher]"));
        assert!(svg.contains("町内会連絡先一覧"));
        assert!(svg.contains("data:image/png;base64,"));

        let opened = open_presentation(&pub_bytes).expect("open_presentation");
        assert_eq!(crate::Kind::of(&opened.presentation), crate::Kind::Presentation);
        let pptx = to_pptx_bytes(&pub_bytes).expect("to_pptx_bytes");
        assert!(pptx.starts_with(b"PK\x03\x04"));
    }
}
