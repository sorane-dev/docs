//! Microsoft Publisher (`.pub` OLE2 CFB / Quill) inspector, page preview SVG renderer, and Markdown exporter.

use std::collections::HashSet;

use crate::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublisherSummary {
    pub title: String,
    pub stream_count: usize,
    pub embedded_image_count: usize,
    pub has_quill_story: bool,
    pub paragraphs: Vec<String>,
}

/// Returns true when `data` is a Microsoft Publisher (`.pub`) CFB container.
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

fn count_embedded_images(bytes: &[u8]) -> usize {
    let mut count = 0usize;
    count += bytes.windows(8).filter(|w| *w == b"\x89PNG\r\n\x1a\n").count();
    count += bytes.windows(3).filter(|w| *w == b"\xFF\xD8\xFF").count();
    count
}

/// Inspects a Microsoft Publisher `.pub` file and extracts Quill text paragraphs and metadata.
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

    for path in quill_paths.into_iter().chain(other_paths) {
        let Ok(bytes) = cfb.stream_path_bounded(&path, 8 * 1024 * 1024) else {
            continue;
        };
        embedded_image_count += count_embedded_images(&bytes);
        if path.contains("Quill") || path.ends_with("CONTENTS") || path == "Contents" {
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
    })
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Renders a page-card SVG preview of extracted Microsoft Publisher stories.
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let summary = inspect_publisher(data)?;
    if summary.paragraphs.is_empty() {
        return Ok(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string(),
        );
    }

    let vw = 680.0;
    let page_w = 595.0;
    let page_x = (vw - page_w) * 0.5;
    let visible: Vec<&String> = summary.paragraphs.iter().take(18).collect();
    let page_h = (visible.len() as f64 * 32.0 + 96.0).max(320.0);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_publisher_cfb_to_markdown_and_svg() {
        let mut quill_bytes = Vec::new();
        for u in "令和8年度 地域防災パンフレット\r町内会連絡先一覧\r避難所マップ".encode_utf16() {
            quill_bytes.extend_from_slice(&u.to_le_bytes());
        }
        let pub_bytes = ibis_ooxml::cfb::write(&[
            ibis_ooxml::cfb::Item::storage("Quill"),
            ibis_ooxml::cfb::Item::storage("Quill/QuillSub"),
            ibis_ooxml::cfb::Item::stream("Quill/QuillSub/CONTENTS", quill_bytes),
            ibis_ooxml::cfb::Item::stream("Contents", vec![0u8; 32]),
        ]);

        assert!(is_publisher(&pub_bytes));
        let summary = inspect_publisher(&pub_bytes).expect("inspect_publisher");
        assert!(summary.has_quill_story);
        assert_eq!(summary.paragraphs.len(), 3);
        assert_eq!(summary.paragraphs[0], "令和8年度 地域防災パンフレット");

        let md = to_markdown(&pub_bytes).expect("to_markdown");
        assert!(md.contains("Microsoft Publisher"));
        assert!(md.contains("避難所マップ"));

        let svg = to_svg(&pub_bytes).expect("to_svg");
        assert!(svg.contains("[Publisher]"));
        assert!(svg.contains("町内会連絡先一覧"));
    }
}
