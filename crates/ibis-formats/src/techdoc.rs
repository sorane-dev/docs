// SPDX-License-Identifier: AGPL-3.0-only
//! Technical markup (`.tex`, `.adoc`, `.rst`) and SFNT font (`.ttf`, `.otf`) inspector, Markdown converter, and specimen SVG renderer.

use crate::format_util::{decode_text_auto, escape_xml};
use crate::Error;

pub fn is_sfnt_font(data: &[u8]) -> bool {
    data.len() >= 12
        && (data.starts_with(&[0x00, 0x01, 0x00, 0x00])
            || data.starts_with(b"OTTO")
            || data.starts_with(b"true"))
}

pub fn is_latex(data: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&data[..data.len().min(4096)]);
    head.contains("\\documentclass")
        || (head.contains("\\begin{document}") && head.contains("\\end{document}"))
        || head.contains("\\section{")
}

pub fn is_asciidoc(data: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&data[..data.len().min(2048)]);
    let mut has_title = false;
    let mut has_sec = false;
    for line in head.lines().take(40) {
        let t = line.trim();
        if t.starts_with("= ") {
            has_title = true;
        } else if t.starts_with("== ") || t.starts_with("=== ") || t.starts_with("[source") {
            has_sec = true;
        }
    }
    has_title && has_sec
}

pub fn is_rst(data: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&data[..data.len().min(2048)]);
    let lines: Vec<&str> = head.lines().take(40).collect();
    for win in lines.windows(2) {
        let a = win[0].trim();
        let b = win[1].trim();
        if !a.is_empty()
            && b.len() >= 3
            && (b.chars().all(|c| c == '=') || b.chars().all(|c| c == '-'))
        {
            return true;
        }
    }
    head.contains(".. code-block::") || head.contains(".. toctree::")
}

pub fn is_techdoc_or_font(data: &[u8]) -> bool {
    is_sfnt_font(data) || is_latex(data) || is_asciidoc(data) || is_rst(data)
}

#[derive(Debug, Clone)]
pub struct FontSummary {
    pub sfnt_kind: &'static str,
    pub family: String,
    pub subfamily: String,
    pub version: String,
    pub num_glyphs: u16,
}

fn read_u16_be(b: &[u8], off: usize) -> Option<u16> {
    b.get(off..off + 2).map(|s| u16::from_be_bytes([s[0], s[1]]))
}

fn read_u32_be(b: &[u8], off: usize) -> Option<u32> {
    b.get(off..off + 4)
        .map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

pub fn inspect_font(data: &[u8]) -> Result<FontSummary, Error> {
    if !is_sfnt_font(data) {
        return Err(Error::new("Not an OpenType/TrueType SFNT font"));
    }
    let sfnt_kind = if data.starts_with(b"OTTO") {
        "OpenType CFF (.otf)"
    } else {
        "TrueType (.ttf)"
    };
    let num_tables = read_u16_be(data, 4).unwrap_or(0) as usize;
    let mut name_off = None;
    let mut name_len = 0usize;
    let mut maxp_off = None;

    for i in 0..num_tables.min(64) {
        let rec = 12 + i * 16;
        if rec + 16 > data.len() {
            break;
        }
        let tag = &data[rec..rec + 4];
        let off = read_u32_be(data, rec + 8).unwrap_or(0) as usize;
        let len = read_u32_be(data, rec + 12).unwrap_or(0) as usize;
        if tag == b"name" {
            name_off = Some(off);
            name_len = len;
        } else if tag == b"maxp" {
            maxp_off = Some(off);
        }
    }

    let num_glyphs = maxp_off
        .and_then(|o| read_u16_be(data, o + 4))
        .unwrap_or(0);

    let mut family = String::new();
    let mut subfamily = String::new();
    let mut version = String::new();

    if let Some(noff) = name_off
        && noff + 6 <= data.len()
    {
        let count = read_u16_be(data, noff + 2).unwrap_or(0) as usize;
        let str_off = noff + read_u16_be(data, noff + 4).unwrap_or(0) as usize;
        let end_bound = (noff + name_len).min(data.len());
        for i in 0..count.min(128) {
            let r = noff + 6 + i * 12;
            if r + 12 > end_bound {
                break;
            }
            let platform_id = read_u16_be(data, r).unwrap_or(0);
            let name_id = read_u16_be(data, r + 6).unwrap_or(0);
            let len = read_u16_be(data, r + 8).unwrap_or(0) as usize;
            let off = read_u16_be(data, r + 10).unwrap_or(0) as usize;
            let s_start = str_off + off;
            let s_end = s_start + len;
            if s_end > end_bound {
                continue;
            }
            let raw = &data[s_start..s_end];
            let decoded = if platform_id == 3 || platform_id == 0 {
                let units: Vec<u16> = raw
                    .chunks_exact(2)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16_lossy(&units).trim().to_string()
            } else {
                String::from_utf8_lossy(raw).trim().to_string()
            };
            if decoded.is_empty() {
                continue;
            }
            match name_id {
                1 if family.is_empty() || platform_id == 3 => family = decoded,
                2 if subfamily.is_empty() || platform_id == 3 => subfamily = decoded,
                5 if version.is_empty() || platform_id == 3 => version = decoded,
                _ => {}
            }
        }
    }

    if family.is_empty() {
        family = "Unknown Font".to_string();
    }
    Ok(FontSummary {
        sfnt_kind,
        family,
        subfamily,
        version,
        num_glyphs,
    })
}

fn latex_to_markdown(text: &str) -> String {
    let mut out = String::new();
    let mut in_verbatim = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with("\\begin{verbatim}") || line.starts_with("\\begin{lstlisting}") {
            in_verbatim = true;
            out.push_str("\n```\n");
            continue;
        }
        if line.starts_with("\\end{verbatim}") || line.starts_with("\\end{lstlisting}") {
            in_verbatim = false;
            out.push_str("```\n\n");
            continue;
        }
        if in_verbatim {
            out.push_str(raw);
            out.push('\n');
            continue;
        }
        if let Some(rest) = line.strip_prefix("\\title{").and_then(|s| s.strip_suffix('}')) {
            out.push_str(&format!("# {rest}\n\n"));
        } else if let Some(rest) = line.strip_prefix("\\section{").and_then(|s| s.strip_suffix('}')) {
            out.push_str(&format!("## {rest}\n\n"));
        } else if let Some(rest) = line.strip_prefix("\\subsection{").and_then(|s| s.strip_suffix('}')) {
            out.push_str(&format!("### {rest}\n\n"));
        } else if let Some(rest) = line.strip_prefix("\\item ") {
            out.push_str(&format!("- {rest}\n"));
        } else if !line.starts_with("\\documentclass")
            && !line.starts_with("\\usepackage")
            && !line.starts_with("\\begin{document}")
            && !line.starts_with("\\end{document}")
            && !line.starts_with("\\maketitle")
            && !line.starts_with("\\begin{itemize}")
            && !line.starts_with("\\end{itemize}")
        {
            out.push_str(raw);
            out.push('\n');
        }
    }
    out
}

fn asciidoc_to_markdown(text: &str) -> String {
    let mut out = String::new();
    let mut in_code = false;
    for raw in text.lines() {
        let t = raw.trim();
        if t == "----" {
            in_code = !in_code;
            out.push_str("```\n");
            continue;
        }
        if in_code {
            out.push_str(raw);
            out.push('\n');
            continue;
        }
        if t.starts_with("[source") {
            continue;
        }
        if let Some(h) = t.strip_prefix("= ") {
            out.push_str(&format!("# {h}\n"));
        } else if let Some(h) = t.strip_prefix("== ") {
            out.push_str(&format!("## {h}\n"));
        } else if let Some(h) = t.strip_prefix("=== ") {
            out.push_str(&format!("### {h}\n"));
        } else {
            out.push_str(raw);
            out.push('\n');
        }
    }
    out
}

fn rst_to_markdown(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < lines.len() {
        let cur = lines[i].trim();
        if i + 1 < lines.len() {
            let next = lines[i + 1].trim();
            if !cur.is_empty() && next.len() >= 3 && next.chars().all(|c| c == '=') {
                out.push_str(&format!("# {cur}\n\n"));
                i += 2;
                continue;
            }
            if !cur.is_empty() && next.len() >= 3 && next.chars().all(|c| c == '-') {
                out.push_str(&format!("## {cur}\n\n"));
                i += 2;
                continue;
            }
        }
        out.push_str(lines[i]);
        out.push('\n');
        i += 1;
    }
    out
}

pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    if is_sfnt_font(data) {
        let s = inspect_font(data)?;
        let vw = 780.0;
        let vh = 320.0;
        return Ok(format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {vw:.1} {vh:.1}\" width=\"{vw:.0}\" height=\"{vh:.0}\">\n\
             <rect width=\"100%\" height=\"100%\" fill=\"#f8fafc\"/>\n\
             <rect x=\"0\" y=\"0\" width=\"{vw:.1}\" height=\"42\" fill=\"#0f172a\"/>\n\
             <text x=\"16\" y=\"26\" font-family=\"sans-serif\" font-size=\"14\" font-weight=\"bold\" fill=\"#f8fafc\">[Font Specimen] {} {} ({} グリフ)</text>\n\
             <rect x=\"20\" y=\"60\" width=\"740\" height=\"236\" rx=\"8\" fill=\"#ffffff\" stroke=\"#cbd5e1\" stroke-width=\"1.2\"/>\n\
             <text x=\"38\" y=\"102\" font-family=\"sans-serif\" font-size=\"22\" font-weight=\"bold\" fill=\"#0f172a\">AaBbCcDdEeFfGg 0123456789</text>\n\
             <text x=\"38\" y=\"148\" font-family=\"sans-serif\" font-size=\"20\" fill=\"#1e293b\">いろはにほへと ちりぬるを 日本語見本帳</text>\n\
             <text x=\"38\" y=\"196\" font-family=\"sans-serif\" font-size=\"14\" fill=\"#475569\">The quick brown fox jumps over the lazy dog.</text>\n\
             <text x=\"38\" y=\"236\" font-family=\"sans-serif\" font-size=\"12\" fill=\"#64748b\">Format: {} | Version: {}</text>\n\
             </svg>\n",
            escape_xml(&s.family),
            escape_xml(&s.subfamily),
            s.num_glyphs,
            escape_xml(s.sfnt_kind),
            escape_xml(&s.version)
        ));
    }
    Err(Error::new("SVG preview is only generated for SFNT fonts in techdoc"))
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    if is_sfnt_font(data) {
        let s = inspect_font(data)?;
        return Ok(format!(
            "# {} {}\n\n| 項目 | 内容 |\n| --- | --- |\n| 形式 | {} |\n| ファミリ | {} |\n| スタイル | {} |\n| バージョン | {} |\n| グリフ数 | {} |\n",
            s.family, s.subfamily, s.sfnt_kind, s.family, s.subfamily, s.version, s.num_glyphs
        ));
    }
    let text = decode_text_auto(data);
    if is_latex(data) {
        Ok(latex_to_markdown(&text))
    } else if is_asciidoc(data) {
        Ok(asciidoc_to_markdown(&text))
    } else if is_rst(data) {
        Ok(rst_to_markdown(&text))
    } else {
        Err(Error::new("Unsupported technical document or font format"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_latex_asciidoc_rst_and_sfnt_font() {
        let tex = b"\\documentclass{article}\n\\title{Spec}\n\\begin{document}\n\\section{Intro}\nHello\\end{document}\n";
        assert!(is_latex(tex));
        assert!(to_markdown(tex).unwrap().contains("## Intro"));

        let adoc = b"= Guide\n\n== Overview\n\nBody\n";
        assert!(is_asciidoc(adoc));
        assert!(to_markdown(adoc).unwrap().contains("## Overview"));

        let rst = b"Title\n=====\n\nSection\n-------\nText\n";
        assert!(is_rst(rst));
        assert!(to_markdown(rst).unwrap().contains("# Title"));

        // Minimal synthetic TrueType font with 'maxp' (650 glyphs) and 'name' ("SoraneSans")
        let mut ttf = vec![0x00, 0x01, 0x00, 0x00, 0x00, 0x02, 0, 0, 0, 0, 0, 0];
        let maxp_off = 12 + 32;
        let name_off = maxp_off + 6;
        let family_utf16: Vec<u8> = "SoraneSans".encode_utf16().flat_map(|u| u.to_be_bytes()).collect();
        // Table records: maxp, name
        ttf.extend_from_slice(b"maxp");
        ttf.extend_from_slice(&0u32.to_be_bytes());
        ttf.extend_from_slice(&(maxp_off as u32).to_be_bytes());
        ttf.extend_from_slice(&6u32.to_be_bytes());
        ttf.extend_from_slice(b"name");
        ttf.extend_from_slice(&0u32.to_be_bytes());
        ttf.extend_from_slice(&(name_off as u32).to_be_bytes());
        ttf.extend_from_slice(&((6 + 12 + family_utf16.len()) as u32).to_be_bytes());
        // maxp
        ttf.extend_from_slice(&0x00010000u32.to_be_bytes());
        ttf.extend_from_slice(&650u16.to_be_bytes());
        // name header + 1 record
        ttf.extend_from_slice(&0u16.to_be_bytes());
        ttf.extend_from_slice(&1u16.to_be_bytes());
        ttf.extend_from_slice(&18u16.to_be_bytes());
        ttf.extend_from_slice(&3u16.to_be_bytes()); // platform 3 (Windows)
        ttf.extend_from_slice(&1u16.to_be_bytes());
        ttf.extend_from_slice(&0x0409u16.to_be_bytes());
        ttf.extend_from_slice(&1u16.to_be_bytes()); // nameID 1 (Family)
        ttf.extend_from_slice(&(family_utf16.len() as u16).to_be_bytes());
        ttf.extend_from_slice(&0u16.to_be_bytes());
        ttf.extend_from_slice(&family_utf16);

        assert!(is_sfnt_font(&ttf));
        let svg = to_svg(&ttf).unwrap();
        assert!(svg.contains("SoraneSans"));
        assert!(svg.contains("650"));
    }
}
