// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

//! Shared lightweight text, XML, Markdown, and SVG preview helpers for
//! soraneDocs extended format crates.
//!
//! Kept intentionally dependency-minimal (`quick-xml` + `encoding_rs` only)
//! so both core `ibis-formats` and standalone domain crates can depend on it
//! without pulling in `ibis-doc-model` or heavy format parsers.

#![forbid(unsafe_code)]

/// Test the expanded name at the document root without decoding or parsing
/// the rest of a text file (or trying to interpret an unrelated binary file).
pub fn matches_xml_root(data: &[u8], matches: impl FnOnce(&str, &str) -> bool) -> bool {
    use quick_xml::{NsReader, events::Event, name::ResolveResult};

    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    if data
        .iter()
        .copied()
        .find(|byte| !byte.is_ascii_whitespace())
        != Some(b'<')
    {
        return false;
    }
    let mut reader = NsReader::from_reader(data);
    loop {
        match reader.read_resolved_event() {
            Ok((namespace, Event::Start(root) | Event::Empty(root))) => {
                let namespace = match namespace {
                    ResolveResult::Bound(namespace) => namespace.into_inner(),
                    ResolveResult::Unbound => "",
                    ResolveResult::Unknown(_) => return false,
                };
                return matches(root.local_name().into_inner(), namespace);
            }
            Ok((_, Event::Decl(_) | Event::PI(_) | Event::Comment(_))) => {}
            Ok((_, Event::Text(text)))
                if text.as_ref().as_bytes().iter().all(u8::is_ascii_whitespace) => {}
            _ => return false,
        }
    }
}

/// Escape XML/SVG special characters and strip illegal XML 1.0 control bytes.
pub fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && c != '\n' && c != '\r' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// Escape pipes and line breaks for Markdown table cells.
pub fn escape_md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace(['\r', '\n'], " ")
}

/// Decode UTF-8 (stripping optional BOM), ISO-2022-JP, or Shift_JIS / CP932 text.
pub fn decode_text_auto(data: &[u8]) -> String {
    if let Some(rest) = data.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        if let Ok(s) = std::str::from_utf8(rest) {
            return s.to_string();
        }
        return encoding_rs::SHIFT_JIS.decode(rest).0.into_owned();
    }
    if data
        .windows(3)
        .any(|w| w == b"\x1b$B" || w == b"\x1b(B" || w == b"\x1b$@")
    {
        return encoding_rs::ISO_2022_JP.decode(data).0.into_owned();
    }
    if let Ok(s) = std::str::from_utf8(data) {
        return s.to_string();
    }
    encoding_rs::SHIFT_JIS.decode(data).0.into_owned()
}

/// 2D axis-aligned bounding box accumulator shared by vector/GIS/CAD/BIM SVG renderers.
#[derive(Debug, Clone, Copy)]
pub struct BBox2D {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl Default for BBox2D {
    fn default() -> Self {
        Self::new()
    }
}

impl BBox2D {
    pub fn new() -> Self {
        Self {
            min_x: f64::INFINITY,
            min_y: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            max_y: f64::NEG_INFINITY,
        }
    }

    pub fn expand(&mut self, x: f64, y: f64) {
        if x.is_finite() && y.is_finite() {
            if x < self.min_x {
                self.min_x = x;
            }
            if x > self.max_x {
                self.max_x = x;
            }
            if y < self.min_y {
                self.min_y = y;
            }
            if y > self.max_y {
                self.max_y = y;
            }
        }
    }

    pub fn is_valid(&self) -> bool {
        self.min_x.is_finite()
            && self.min_y.is_finite()
            && self.max_x.is_finite()
            && self.max_y.is_finite()
    }

    pub fn width(&self) -> f64 {
        (self.max_x - self.min_x).max(1e-9)
    }

    pub fn height(&self) -> f64 {
        (self.max_y - self.min_y).max(1e-9)
    }
}

/// Lightweight SVG preview canvas builder with a consistent header banner
/// and automatic XML escaping.
pub struct SvgCanvas {
    buf: String,
    width: f64,
}

impl SvgCanvas {
    pub fn empty_placeholder() -> String {
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string()
    }

    pub fn new(width: f64, height: f64, background: &str) -> Self {
        let mut buf = String::with_capacity(2048);
        buf.push_str(&format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width:.0} {height:.0}\" width=\"{width:.0}\" height=\"{height:.0}\">\n"
        ));
        buf.push_str(&format!(
            "<rect width=\"{width:.0}\" height=\"{height:.0}\" fill=\"{background}\"/>\n"
        ));
        Self { buf, width }
    }

    pub fn with_dark_header(self, title: &str) -> Self {
        self.with_header(title, 36.0, "#0f172a")
    }

    pub fn with_header(mut self, title: &str, height: f64, fill: &str) -> Self {
        self.buf.push_str(&format!(
            "<rect x=\"0\" y=\"0\" width=\"{:.0}\" height=\"{height:.0}\" fill=\"{fill}\"/>\n",
            self.width
        ));
        let text_y = (height * 0.64).round();
        self.buf.push_str(&format!(
            "<text x=\"16\" y=\"{text_y:.0}\" fill=\"#f8fafc\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\">{}</text>\n",
            escape_xml(title)
        ));
        self
    }

    pub fn push_raw(&mut self, fragment: &str) {
        self.buf.push_str(fragment);
    }

    pub fn body_mut(&mut self) -> &mut String {
        &mut self.buf
    }

    pub fn finish(mut self) -> String {
        self.buf.push_str("</svg>\n");
        self.buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_xml_and_markdown_cells() {
        assert_eq!(escape_xml("a&b<c>\"d\"'e'\x00"), "a&amp;b&lt;c&gt;&quot;d&quot;&apos;e&apos;");
        assert_eq!(escape_md_cell("foo|bar\nbaz\r\nqux"), "foo\\|bar baz  qux");
    }

    #[test]
    fn decodes_utf8_bom_and_shift_jis() {
        let bom_utf8 = b"\xEF\xBB\xBFhello";
        assert_eq!(decode_text_auto(bom_utf8), "hello");
        let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("日本語");
        assert_eq!(decode_text_auto(&sjis), "日本語");
    }

    #[test]
    fn matches_xml_root_with_namespace_and_bom() {
        let xml = b"\xEF\xBB\xBF<?xml version=\"1.0\"?><g:Root xmlns:g=\"urn:test\"/>";
        assert!(matches_xml_root(xml, |name, ns| name == "Root" && ns == "urn:test"));
        assert!(!matches_xml_root(b"not xml", |_, _| true));
    }

    #[test]
    fn accumulates_bbox_and_builds_svg_canvas() {
        let mut bbox = BBox2D::new();
        assert!(!bbox.is_valid());
        bbox.expand(10.0, 20.0);
        bbox.expand(50.0, 80.0);
        bbox.expand(f64::NAN, 0.0);
        assert!(bbox.is_valid());
        assert_eq!((bbox.width(), bbox.height()), (40.0, 60.0));

        let mut canvas = SvgCanvas::new(800.0, 600.0, "#f8fafc").with_dark_header("A & B");
        canvas.push_raw("<rect x=\"10\" y=\"50\" width=\"20\" height=\"20\"/>\n");
        canvas.body_mut().push_str("<circle cx=\"5\" cy=\"5\" r=\"2\"/>\n");
        let svg = canvas.finish();
        assert!(svg.contains("A &amp; B"));
        assert!(svg.contains("<circle "));
        assert!(svg.ends_with("</svg>\n"));
        assert!(SvgCanvas::empty_placeholder().starts_with("<svg "));
    }

    #[test]
    fn decodes_iso2022jp_and_plain_utf8_and_preserves_whitespace_controls() {
        let (jis, _, _) = encoding_rs::ISO_2022_JP.encode("東京都庁");
        assert_eq!(decode_text_auto(&jis), "東京都庁");
        assert_eq!(decode_text_auto(b"plain utf8"), "plain utf8");
        assert_eq!(decode_text_auto(b""), "");
        assert_eq!(escape_xml("a\tb\nc\rd\x01\x1fe"), "a\tb\nc\rde");
    }

    #[test]
    fn matches_xml_root_handles_comments_pis_unbound_and_unknown_prefixes() {
        let with_comment = b"  <!-- comment --><?pi target?><Root/>";
        assert!(matches_xml_root(with_comment, |name, ns| name == "Root" && ns.is_empty()));
        assert!(!matches_xml_root(b"<unbound:Root/>", |_, _| true));
        assert!(!matches_xml_root(b"   ", |_, _| true));
    }

    #[test]
    fn bbox_default_ignores_infinities_and_clamps_degenerate_dimensions() {
        let mut bbox = BBox2D::default();
        bbox.expand(f64::INFINITY, 1.0);
        bbox.expand(1.0, f64::NEG_INFINITY);
        assert!(!bbox.is_valid());
        bbox.expand(42.0, -3.5);
        assert!(bbox.is_valid());
        assert_eq!(bbox.width(), 1e-9);
        assert_eq!(bbox.height(), 1e-9);
    }
}
