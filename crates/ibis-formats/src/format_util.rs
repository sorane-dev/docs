// SPDX-License-Identifier: AGPL-3.0-only
//! Shared text, XML, and SVG-to-Presentation helpers for extended document formats.

use crate::{Error, Opened};

pub(crate) use sorane_format_kit::{
    BBox2D, SvgCanvas, decode_text_auto, escape_md_cell, escape_xml, matches_xml_root,
};

mod xml;

pub(crate) use xml::{
    DEFAULT_MAX_XML_BYTES, DEFAULT_MAX_XML_NODES, collect_xml_text, decode_xml_bytes,
    looks_like_xml, parse_xml_bounded, strip_external_doctype, xml_sniff_head,
};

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
            text_box: false,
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
                text_box: false,
            }),
            floating: None,
        });
    }
    shapes
}

pub(crate) fn looks_like_json(data: &[u8]) -> bool {
    let head = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    head.iter()
        .copied()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| b == b'{')
}

/// Return `true` if `data` is a ZIP archive containing at least one `.xml` entry matching `pred`.
pub(crate) fn zip_any_xml_entry(
    data: &[u8],
    max_archive_bytes: usize,
    max_entries: usize,
    pred: impl Fn(&[u8]) -> bool,
) -> bool {
    if !data.starts_with(b"PK\x03\x04") || data.len() > max_archive_bytes {
        return false;
    }
    let Ok(archive) = crate::zip::Archive::new(data) else {
        return false;
    };
    for name in archive.names().into_iter().take(max_entries) {
        if name.to_ascii_lowercase().ends_with(".xml")
            && let Ok(Some(bytes)) = archive.read(&name)
            && pred(&bytes)
        {
            return true;
        }
    }
    false
}
