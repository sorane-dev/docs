//! Microsoft OneNote (`.one` MS-ONESTORE, `.onetoc2`, `.onepkg` CAB) inspector, note-card SVG renderer, and Markdown exporter.

use std::collections::HashSet;

use crate::Error;

const ONENOTE_SECTION_GUID: [u8; 16] = [
    0xE4, 0x52, 0x5C, 0x7B, 0x8C, 0xD8, 0xA7, 0x4D,
    0xAE, 0xB1, 0x53, 0x78, 0xD0, 0x29, 0x96, 0xD3,
];

const ONENOTE_TOC_GUID: [u8; 16] = [
    0xA1, 0x2F, 0xFF, 0x43, 0xD9, 0xEF, 0x76, 0x4C,
    0x9E, 0xE2, 0x10, 0xEA, 0x57, 0x22, 0x76, 0x5F,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OneNoteSummary {
    pub format_label: String,
    pub sections: Vec<String>,
    pub embedded_image_count: usize,
    pub paragraphs: Vec<String>,
}

fn u16_le(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(off..off + 2)?.try_into().ok()?))
}

fn u32_le(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(off..off + 4)?.try_into().ok()?))
}

fn list_cab_names(data: &[u8]) -> Vec<String> {
    if !data.starts_with(b"MSCF") || data.len() < 36 {
        return Vec::new();
    }
    let coff_files = u32_le(data, 16).unwrap_or(0) as usize;
    let c_files = u16_le(data, 28).unwrap_or(0) as usize;
    let mut fpos = coff_files;
    let mut names = Vec::with_capacity(c_files.min(256));
    for _ in 0..c_files {
        if fpos + 16 > data.len() {
            break;
        }
        fpos += 16;
        let start = fpos;
        while fpos < data.len() && data[fpos] != 0 {
            fpos += 1;
        }
        names.push(String::from_utf8_lossy(&data[start..fpos]).to_string());
        fpos += 1;
    }
    names
}

/// Returns true when `data` is a Microsoft OneNote `.one`, `.onetoc2`, or `.onepkg` file.
pub fn is_onenote(data: &[u8]) -> bool {
    if data.len() >= 16 && (data[..16] == ONENOTE_SECTION_GUID || data[..16] == ONENOTE_TOC_GUID) {
        return true;
    }
    if data.starts_with(b"MSCF") {
        let names = list_cab_names(data);
        return names.iter().any(|n| {
            let lower = n.to_ascii_lowercase();
            lower.ends_with(".one") || lower.ends_with(".onetoc2")
        });
    }
    false
}

fn extract_utf16le_notes(bytes: &[u8]) -> Vec<String> {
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

/// Inspects a Microsoft OneNote `.one` / `.onetoc2` / `.onepkg` file.
pub fn inspect_onenote(data: &[u8]) -> Result<OneNoteSummary, Error> {
    if !is_onenote(data) {
        return Err(Error::new("Not a Microsoft OneNote (.one/.onepkg) file"));
    }

    if data.starts_with(b"MSCF") {
        let sections = list_cab_names(data);
        return Ok(OneNoteSummary {
            format_label: "Microsoft OneNote パッケージ (.onepkg / MS-CAB)".to_string(),
            sections,
            embedded_image_count: 0,
            paragraphs: Vec::new(),
        });
    }

    let format_label = if data.len() >= 16 && data[..16] == ONENOTE_TOC_GUID {
        "Microsoft OneNote 目次 (.onetoc2)".to_string()
    } else {
        "Microsoft OneNote セクション (.one / MS-ONESTORE)".to_string()
    };

    let scan_slice = if data.len() > 1024 {
        &data[1024..]
    } else if data.len() > 16 {
        &data[16..]
    } else {
        &[]
    };

    let embedded_image_count = count_embedded_images(scan_slice);
    let mut paragraphs = extract_utf16le_notes(scan_slice);
    paragraphs.truncate(200);

    Ok(OneNoteSummary {
        format_label,
        sections: Vec::new(),
        embedded_image_count,
        paragraphs,
    })
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Renders a OneNote note-card SVG preview.
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let s = inspect_onenote(data)?;
    let items: Vec<&String> = if !s.paragraphs.is_empty() {
        s.paragraphs.iter().take(16).collect()
    } else {
        s.sections.iter().take(16).collect()
    };
    if items.is_empty() {
        return Ok(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string(),
        );
    }

    let vw = 720.0;
    let header_h = 48.0;
    let row_h = 30.0;
    let pad = 20.0;
    let vh = header_h + items.len() as f64 * row_h + pad * 2.0;
    let title = items
        .first()
        .map(|x| x.chars().take(30).collect::<String>())
        .unwrap_or_else(|| "OneNote".to_string());

    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {vw:.1} {vh:.1}\" width=\"{vw:.0}\" height=\"{vh:.0}\">\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#faf5ff\"/>\n\
         <rect x=\"0\" y=\"0\" width=\"{vw:.1}\" height=\"38\" fill=\"#7719aa\"/>\n\
         <text x=\"16\" y=\"24\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\" fill=\"#ffffff\">[OneNote] {} ({} 項目)</text>\n",
        escape_xml(&title),
        items.len()
    );

    for (idx, item) in items.iter().enumerate() {
        let y = header_h + pad + idx as f64 * row_h;
        let snippet: String = item.chars().take(54).collect();
        let (fill, stroke, weight) = if idx == 0 {
            ("#f3e8ff", "#7719aa", "bold")
        } else {
            ("#ffffff", "#d8b4fe", "normal")
        };
        out.push_str(&format!(
            "<rect x=\"20\" y=\"{y:.1}\" width=\"680\" height=\"24\" rx=\"4\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"1\"/>\n\
             <text x=\"30\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"{weight}\" fill=\"#1e1b4b\">{}</text>\n",
            y + 16.0,
            escape_xml(&snippet)
        ));
    }

    out.push_str("</svg>\n");
    Ok(out)
}

/// Renders a Microsoft OneNote file as structured Markdown.
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let s = inspect_onenote(data)?;
    let title = s
        .paragraphs
        .first()
        .cloned()
        .unwrap_or_else(|| "Microsoft OneNote ノート".to_string());
    let mut out = format!("# {title}\n\n");
    out.push_str("## ノート概要\n\n");
    out.push_str("| 項目 | 内容 |\n| --- | --- |\n");
    out.push_str(&format!("| 形式 | {} |\n", s.format_label));
    if !s.sections.is_empty() {
        out.push_str(&format!("| 収録セクション数 | {} |\n", s.sections.len()));
    }
    if s.embedded_image_count > 0 {
        out.push_str(&format!("| 検出画像シグネチャ数 | {} |\n", s.embedded_image_count));
    }
    out.push_str(&format!("| 抽出段落数 | {} |\n\n", s.paragraphs.len()));

    if !s.sections.is_empty() {
        out.push_str("## 収録セクション (`.onepkg`)\n\n");
        for sec in &s.sections {
            out.push_str(&format!("- `{sec}`\n"));
        }
        out.push('\n');
    }

    if !s.paragraphs.is_empty() {
        out.push_str("## 抽出ノート本文\n\n");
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
    fn parses_onenote_section_to_markdown_and_svg() {
        let mut one = vec![0u8; 1024];
        one[..16].copy_from_slice(&ONENOTE_SECTION_GUID);
        for u in "定例会議メモ\r議題1: 移行計画\r議題2: スケジュール\r".encode_utf16() {
            one.extend_from_slice(&u.to_le_bytes());
        }

        assert!(is_onenote(&one));
        let summary = inspect_onenote(&one).expect("inspect_onenote");
        assert_eq!(summary.paragraphs.len(), 3);
        assert_eq!(summary.paragraphs[0], "定例会議メモ");

        let md = to_markdown(&one).expect("to_markdown");
        assert!(md.contains("定例会議メモ"));
        assert!(md.contains("議題1: 移行計画"));

        let svg = to_svg(&one).expect("to_svg");
        assert!(svg.contains("[OneNote]"));
        assert!(svg.contains("議題2: スケジュール"));
    }
}
