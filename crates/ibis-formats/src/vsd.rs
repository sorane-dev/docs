//! Legacy Microsoft Visio binary (`.vsd` OLE2 CFB / `VisioDocument`) inspector, diagram SVG renderer, and Markdown exporter.

use std::collections::HashSet;

use crate::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VsdSummary {
    pub format_version: String,
    pub stream_count: usize,
    pub labels: Vec<String>,
}

/// Returns true when `data` is a legacy binary Microsoft Visio (`.vsd`) CFB container.
pub fn is_vsd(data: &[u8]) -> bool {
    if !data.starts_with(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1") {
        return false;
    }
    let Ok(cfb) = ibis_ooxml::cfb::Reader::new(std::borrow::Cow::Borrowed(data)) else {
        return false;
    };
    let Ok(dir) = cfb.directory() else {
        return false;
    };
    dir.iter().any(|e| e.path == "VisioDocument")
}

fn extract_utf16le_labels(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut cur = Vec::new();
    let mut i = 0usize;

    while i + 1 < bytes.len() {
        let u = u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        i += 2;
        if u == 0x000D || u == 0x000A || u == 0x0000 {
            if cur.len() >= 2 {
                let s = String::from_utf16_lossy(&cur).trim().to_string();
                if s.chars().count() >= 2 && !s.starts_with("Visio (TM)") && seen.insert(s.clone()) {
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
                if s.chars().count() >= 3 && !s.starts_with("Visio (TM)") && seen.insert(s.clone()) {
                    out.push(s);
                }
            }
            cur.clear();
        }
    }
    out
}

/// Inspects a legacy `.vsd` binary file and extracts version and diagram shape text labels.
pub fn inspect_vsd(data: &[u8]) -> Result<VsdSummary, Error> {
    if !is_vsd(data) {
        return Err(Error::new("Not a Microsoft Visio (.vsd) file"));
    }
    let cfb = ibis_ooxml::cfb::Reader::new(std::borrow::Cow::Borrowed(data))
        .map_err(|e| Error::new(format!("Invalid VSD CFB: {e}")))?;
    let dir = cfb
        .directory()
        .map_err(|e| Error::new(format!("Failed to read VSD directory: {e}")))?;

    let mut stream_count = 0usize;
    let mut labels = Vec::new();
    let mut seen = HashSet::new();
    let mut format_version = "Visio Binary (.vsd)".to_string();

    for entry in dir {
        if entry.is_storage {
            continue;
        }
        stream_count += 1;
        let Ok(bytes) = cfb.stream_path_bounded(&entry.path, 8 * 1024 * 1024) else {
            continue;
        };
        if entry.path == "VisioDocument" && bytes.len() >= 28 {
            let ver = bytes[26];
            format_version = match ver {
                11 => "Visio 2003-2010 Binary (v11)".to_string(),
                6 => "Visio 2000/2002 Binary (v6)".to_string(),
                v => format!("Visio Binary (v{v})"),
            };
        }
        let scan_slice = if entry.path == "VisioDocument"
            && bytes.starts_with(b"Visio (TM) Drawing")
            && bytes.len() > 28
        {
            &bytes[28..]
        } else {
            &bytes[..]
        };
        for lbl in extract_utf16le_labels(scan_slice) {
            if labels.len() >= 150 {
                break;
            }
            if seen.insert(lbl.clone()) {
                labels.push(lbl);
            }
        }
    }

    Ok(VsdSummary {
        format_version,
        stream_count,
        labels,
    })
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Renders a Visio node-grid SVG preview of extracted shape labels.
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let s = inspect_vsd(data)?;
    if s.labels.is_empty() {
        return Ok(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string(),
        );
    }

    let visible: Vec<&String> = s.labels.iter().take(18).collect();
    let cols = 3usize;
    let rows = (visible.len() + cols - 1) / cols;
    let cell_w = 220.0;
    let cell_h = 54.0;
    let gap_x = 28.0;
    let gap_y = 28.0;
    let pad = 24.0;
    let header_h = 48.0;
    let vw = pad * 2.0 + cols as f64 * cell_w + (cols - 1) as f64 * gap_x;
    let vh = header_h + pad * 2.0 + rows as f64 * cell_h + (rows.saturating_sub(1)) as f64 * gap_y;

    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {vw:.1} {vh:.1}\" width=\"{vw:.0}\" height=\"{vh:.0}\">\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#f8fafc\"/>\n\
         <rect x=\"0\" y=\"0\" width=\"{vw:.1}\" height=\"36\" fill=\"#0f172a\"/>\n\
         <text x=\"16\" y=\"23\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\" fill=\"#f8fafc\">[Visio VSD] {} ({} 要素テキスト)</text>\n",
        escape_xml(&s.format_version),
        s.labels.len()
    );

    for (idx, label) in visible.iter().enumerate() {
        let col = idx % cols;
        let row = idx / cols;
        let x = pad + col as f64 * (cell_w + gap_x);
        let y = header_h + pad + row as f64 * (cell_h + gap_y);
        let snippet: String = label.chars().take(24).collect();
        out.push_str(&format!(
            "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{cell_w:.1}\" height=\"{cell_h:.1}\" rx=\"6\" fill=\"#ffffff\" stroke=\"#2563eb\" stroke-width=\"1.4\"/>\n\
             <text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"12\" text-anchor=\"middle\" fill=\"#0f172a\">{}</text>\n",
            x + cell_w * 0.5,
            y + cell_h * 0.5 + 4.0,
            escape_xml(&snippet)
        ));
    }

    out.push_str("</svg>\n");
    Ok(out)
}

/// Renders a legacy Visio `.vsd` file as structured Markdown.
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let s = inspect_vsd(data)?;
    let mut out = String::from("# Microsoft Visio バイナリ図面 (`.vsd`)\n\n");
    out.push_str("## ドキュメント概要\n\n");
    out.push_str("| 項目 | 内容 |\n| --- | --- |\n");
    out.push_str(&format!("| 形式 | {} |\n", s.format_version));
    out.push_str(&format!("| CFB ストリーム数 | {} |\n", s.stream_count));
    out.push_str(&format!("| 抽出図形テキスト数 | {} |\n\n", s.labels.len()));

    if !s.labels.is_empty() {
        out.push_str("## 抽出図形・テキスト一覧\n\n");
        for lbl in &s.labels {
            out.push_str(&format!("- {}\n", lbl.replace('\n', " ")));
        }
    }

    Ok(out)
}

fn render_vsd_page_svg(version: &str, stream_count: usize, page_idx: usize, total_pages: usize, labels: &[String]) -> String {
    let vw = 760.0;
    let vh = 480.0;
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {vw:.1} {vh:.1}\" width=\"{vw:.0}\" height=\"{vh:.0}\">\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#f8fafc\"/>\n\
         <rect x=\"0\" y=\"0\" width=\"{vw:.1}\" height=\"36\" fill=\"#0f172a\"/>\n\
         <text x=\"14\" y=\"23\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\" fill=\"#f8fafc\">[Visio VSD] {} ({} streams, Page {}/{})</text>\n",
        escape_xml(version),
        stream_count,
        page_idx + 1,
        total_pages
    );
    let cols = 3usize;
    let cell_w = 220.0;
    let cell_h = 74.0;
    let gap_x = 24.0;
    let gap_y = 22.0;
    for (i, lbl) in labels.iter().enumerate() {
        let r = i / cols;
        let c = i % cols;
        let x = 28.0 + c as f64 * (cell_w + gap_x);
        let y = 56.0 + r as f64 * (cell_h + gap_y);
        let snippet: String = lbl.replace('\n', " ").chars().take(26).collect();
        out.push_str(&format!(
            "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{cell_w:.1}\" height=\"{cell_h:.1}\" rx=\"6\" fill=\"#ffffff\" stroke=\"#2563eb\" stroke-width=\"1.4\"/>\n\
             <text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"12\" text-anchor=\"middle\" fill=\"#0f172a\">{}</text>\n",
            x + cell_w * 0.5,
            y + cell_h * 0.5 + 4.0,
            escape_xml(&snippet)
        ));
    }
    out.push_str("</svg>\n");
    out
}

/// Opens a legacy Visio `.vsd` file as a [`crate::Opened`] Presentation (multi-slide when > 12 shapes).
pub fn open_presentation(data: &[u8]) -> Result<crate::Opened, Error> {
    let summary = inspect_vsd(data)?;
    let mut opened = crate::save::open(crate::blank::blank_file(crate::Kind::Presentation)?)?;
    let slide_size = opened.presentation.slide_size;
    let frame = ibis_doc_model::EmuRect {
        x: 0,
        y: 0,
        width: slide_size.width,
        height: slide_size.height,
    };
    let md_notes = to_markdown(data).ok();
    let mut next_id = 1000u64;

    if summary.labels.len() <= 12 {
        let svg = to_svg(data)?;
        if let Ok(shapes) = crate::svg_convert::convert_svg_to_shapes(
            || {
                let id = next_id;
                next_id += 1;
                ibis_doc_model::ShapeId(id)
            },
            svg.as_bytes(),
            frame,
        ) && !shapes.is_empty()
            && let Some(slide) = opened.presentation.slides.first_mut()
        {
            slide.shapes = shapes;
            if let Some(md) = md_notes {
                slide.notes = md;
            }
        }
        return Ok(opened);
    }

    let chunks: Vec<&[String]> = summary.labels.chunks(12).take(16).collect();
    let total_pages = chunks.len();
    let template = opened.presentation.slides.first().cloned();
    for (idx, chunk) in chunks.into_iter().enumerate() {
        if idx > 0
            && let Some(mut cloned) = template.clone()
        {
            cloned.id = ibis_doc_model::SlideId(256 + idx as u64);
            cloned.shapes.clear();
            cloned.notes.clear();
            opened.presentation.slides.push(cloned);
        }
        let svg = render_vsd_page_svg(&summary.format_version, summary.stream_count, idx, total_pages, chunk);
        if let Ok(shapes) = crate::svg_convert::convert_svg_to_shapes(
            || {
                let id = next_id;
                next_id += 1;
                ibis_doc_model::ShapeId(id)
            },
            svg.as_bytes(),
            frame,
        ) && !shapes.is_empty()
            && let Some(slide) = opened.presentation.slides.get_mut(idx)
        {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_visio_vsd_cfb_to_markdown_and_svg() {
        let mut visio_doc = b"Visio (TM) Drawing\r\n\x00\x00\x00\x00\x00\x00\x0b\x00".to_vec();
        for u in "庁舎ネットワーク構成\0ルータA\0L2スイッチ\0".encode_utf16() {
            visio_doc.extend_from_slice(&u.to_le_bytes());
        }
        let vsd = ibis_ooxml::cfb::write(&[ibis_ooxml::cfb::Item::stream(
            "VisioDocument",
            visio_doc,
        )]);

        assert!(is_vsd(&vsd));
        let summary = inspect_vsd(&vsd).expect("inspect_vsd");
        assert!(summary.format_version.contains("v11"));
        assert_eq!(summary.labels.len(), 3);

        let md = to_markdown(&vsd).expect("to_markdown");
        assert!(md.contains("庁舎ネットワーク構成"));
        assert!(md.contains("L2スイッチ"));

        let svg = to_svg(&vsd).expect("to_svg");
        assert!(svg.contains("[Visio VSD]"));
        assert!(svg.contains("ルータA"));

        let opened = open_presentation(&vsd).expect("open_presentation");
        let pptx = opened.source.save(&opened.presentation, Default::default()).expect("save pptx");
        assert!(pptx.starts_with(b"PK\x03\x04"));
    }
}
