// SPDX-License-Identifier: AGPL-3.0-only
//! Shared text, XML, and SVG-to-Presentation helpers for extended document formats.

use std::collections::HashSet;

use crate::{Error, Opened};

/// Test the expanded name at the document root without decoding or parsing
/// the rest of a text file (or trying to interpret an unrelated binary file).
pub(crate) fn matches_xml_root(
    data: &[u8],
    matches: impl FnOnce(&str, &str) -> bool,
) -> bool {
    use quick_xml::{NsReader, events::Event, name::ResolveResult};

    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    if data.iter().copied().find(|byte| !byte.is_ascii_whitespace()) != Some(b'<') {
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

pub(crate) fn escape_xml(s: &str) -> String {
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
pub(crate) fn escape_md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace(['\r', '\n'], " ")
}

/// 2D axis-aligned bounding box accumulator shared by vector/GIS/CAD/BIM SVG renderers.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BBox2D {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl BBox2D {
    pub(crate) fn new() -> Self {
        Self {
            min_x: f64::INFINITY,
            min_y: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            max_y: f64::NEG_INFINITY,
        }
    }

    pub(crate) fn expand(&mut self, x: f64, y: f64) {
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

    pub(crate) fn is_valid(&self) -> bool {
        self.min_x.is_finite()
            && self.min_y.is_finite()
            && self.max_x.is_finite()
            && self.max_y.is_finite()
    }

    pub(crate) fn width(&self) -> f64 {
        (self.max_x - self.min_x).max(1e-9)
    }

    pub(crate) fn height(&self) -> f64 {
        (self.max_y - self.min_y).max(1e-9)
    }
}

/// Lightweight SVG preview canvas builder with a consistent dark header banner
/// and automatic XML escaping.
pub(crate) struct SvgCanvas {
    buf: String,
    width: f64,
}

impl SvgCanvas {
    pub(crate) fn empty_placeholder() -> String {
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string()
    }

    pub(crate) fn new(width: f64, height: f64, background: &str) -> Self {
        let mut buf = String::with_capacity(2048);
        buf.push_str(&format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width:.0} {height:.0}\" width=\"{width:.0}\" height=\"{height:.0}\">\n"
        ));
        buf.push_str(&format!(
            "<rect width=\"{width:.0}\" height=\"{height:.0}\" fill=\"{background}\"/>\n"
        ));
        Self { buf, width }
    }

    pub(crate) fn with_dark_header(self, title: &str) -> Self {
        self.with_header(title, 36.0, "#0f172a")
    }

    pub(crate) fn with_header(mut self, title: &str, height: f64, fill: &str) -> Self {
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

    pub(crate) fn push_raw(&mut self, fragment: &str) {
        self.buf.push_str(fragment);
    }

    pub(crate) fn body_mut(&mut self) -> &mut String {
        &mut self.buf
    }

    pub(crate) fn finish(mut self) -> String {
        self.buf.push_str("</svg>\n");
        self.buf
    }
}

pub(crate) fn decode_text_auto(data: &[u8]) -> String {
    let data = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(data);
    if let Ok(s) = std::str::from_utf8(data) {
        return s.to_string();
    }
    if data
        .windows(3)
        .any(|w| w == b"\x1b$B" || w == b"\x1b(B" || w == b"\x1b$@")
    {
        return encoding_rs::ISO_2022_JP.decode(data).0.into_owned();
    }
    encoding_rs::SHIFT_JIS.decode(data).0.into_owned()
}

pub(crate) fn extract_utf16le_strings(bytes: &[u8], min_chars: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut cur = String::new();

    for chunk in bytes.chunks_exact(2) {
        let u = u16::from_le_bytes([chunk[0], chunk[1]]);
        if let Some(ch) = char::from_u32(u as u32)
            && !ch.is_control()
            && ch != '\u{FFFD}'
            && (ch.is_ascii_graphic() || ch == ' ' || !ch.is_ascii())
        {
            cur.push(ch);
            continue;
        }
        let trimmed = cur.trim();
        if trimmed.chars().count() >= min_chars && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
        cur.clear();
    }
    let trimmed = cur.trim();
    if trimmed.chars().count() >= min_chars && seen.insert(trimmed.to_string()) {
        out.push(trimmed.to_string());
    }
    out
}

pub(crate) fn svg_to_presentation(svg: &str, notes: Option<String>) -> Result<Opened, Error> {
    let mut opened = crate::save::open(crate::blank::blank_file(crate::Kind::Presentation)?)?;
    let slide_size = opened.presentation.slide_size;
    let frame = ibis_doc_model::EmuRect {
        x: 0,
        y: 0,
        width: slide_size.width,
        height: slide_size.height,
    };
    let mut next_id = 1000u64;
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
        if let Some(md) = notes {
            slide.notes = md;
        }
    }
    Ok(opened)
}

pub(crate) fn build_card_shapes(
    header: &str,
    items: &[String],
    cols: usize,
    slide_size: ibis_doc_model::EmuSize,
    next_id: &mut u64,
    accent_rgb: u32,
) -> Vec<ibis_doc_model::Shape> {
    use ibis_doc_model::{
        AutoShape, Color, EmuRect, Fill, Geometry, Rgb, Shape, ShapeId, ShapeKind, Stroke,
        TextBody, TextStyle,
    };

    let mut shapes = Vec::new();
    let pad_x = 320_000i64;
    let header_h = 520_000i64;
    let top_y = 240_000i64;
    let id = *next_id;
    *next_id += 1;
    let mut header_tb = TextBody::plain(header, TextStyle::default());
    header_tb.wrap = true;
    shapes.push(Shape {
        id: ShapeId(id),
        frame: EmuRect {
            x: pad_x,
            y: top_y,
            width: (slide_size.width - pad_x * 2).max(100_000),
            height: header_h,
        },
        rotation: 0,
        flip_h: false,
        flip_v: false,
        kind: ShapeKind::Auto(AutoShape {
            geometry: Geometry::Rect,
            fill: Fill::Solid(Color::opaque(Rgb(0xF1F5F9))),
            stroke: Some(Stroke::solid(Color::opaque(Rgb(accent_rgb)), 12700)),
            text: Some(header_tb),
            text_box_pictures: Vec::new(),
            tilt: None,
            shadow: None,
            glow: None,
            inner_shadow: None,
            soft_edge: None,
            reflection: None,
            bevel: None,
        }),
        floating: None,
    });

    if items.is_empty() {
        return shapes;
    }

    let cols = cols.max(1);
    let rows = items.len().div_ceil(cols).max(1);
    let gap_x = 180_000i64;
    let gap_y = 140_000i64;
    let grid_y = top_y + header_h + 180_000;
    let avail_w = (slide_size.width - pad_x * 2 - gap_x * (cols as i64 - 1)).max(100_000);
    let avail_h = (slide_size.height - grid_y - 240_000 - gap_y * (rows as i64 - 1)).max(100_000);
    let cell_w = avail_w / cols as i64;
    let cell_h = (avail_h / rows as i64).min(1_200_000);

    for (i, item) in items.iter().enumerate() {
        let r = i / cols;
        let c = i % cols;
        let cid = *next_id;
        *next_id += 1;
        let mut tb = TextBody::plain(item, TextStyle::default());
        tb.wrap = true;
        shapes.push(Shape {
            id: ShapeId(cid),
            frame: EmuRect {
                x: pad_x + c as i64 * (cell_w + gap_x),
                y: grid_y + r as i64 * (cell_h + gap_y),
                width: cell_w,
                height: cell_h,
            },
            rotation: 0,
            flip_h: false,
            flip_v: false,
            kind: ShapeKind::Auto(AutoShape {
                geometry: Geometry::Rect,
                fill: Fill::Solid(Color::opaque(Rgb(0xFFFFFF))),
                stroke: Some(Stroke::solid(Color::opaque(Rgb(accent_rgb)), 12700)),
                text: Some(tb),
                text_box_pictures: Vec::new(),
                tilt: None,
                shadow: None,
                glow: None,
                inner_shadow: None,
                soft_edge: None,
                reflection: None,
                bevel: None,
            }),
            floating: None,
        });
    }
    shapes
}
