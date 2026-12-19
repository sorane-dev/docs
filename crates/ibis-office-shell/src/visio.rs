// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::HashMap;
use std::sync::Arc;

use ibis_doc_model::{EMU_PER_POINT, Fill, LineEnd, Presentation, ShapeKind};
use ibis_pdf::PdfRect;
use ibis_vsdx::write::{Drawing, PictureFormat, PictureMedia, ShapeKind as DiagramShape, Side};
pub use ibis_vsdx::stencil::{VssxMaster, parse_vssx_masters};

#[cfg(not(target_family = "wasm"))]
pub(crate) fn is_visio_path(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("vsdx"))
}

pub(crate) fn from_presentation(presentation: &Presentation) -> Result<Vec<u8>, String> {
    let unsupported = || crate::i18n::text("vsdx.draft-unsupported").to_string();
    let [slide] = presentation.slides.as_slice() else {
        return Err(unsupported());
    };
    if !slide.groups.is_empty() || !slide.backdrop.is_empty() {
        return Err(unsupported());
    }
    let points = |emu: i64| emu as f64 / EMU_PER_POINT as f64;
    let size = slide.size.unwrap_or(presentation.slide_size);
    let mut drawing =
        Drawing::new(points(size.width), points(size.height)).map_err(|e| e.to_string())?;
    let mut ids = HashMap::new();
    for shape in &slide.shapes {
        if slide.hidden_shapes.contains(&shape.id) {
            return Err(unsupported());
        }
        if matches!(shape.kind, ShapeKind::Line(_)) {
            continue;
        }
        let (kind, sites, fill_rgb, label, picture_media): (
            _,
            &[Option<Side>],
            [u8; 3],
            String,
            Option<PictureMedia>,
        ) = match &shape.kind {
            ShapeKind::Auto(auto) => {
                if shape.rotation != 0 || shape.flip_h || shape.flip_v {
                    return Err(unsupported());
                }
                let (kind, sites): (_, &[Option<Side>]) = match auto.geometry.preset_name() {
                    Some("rect" | "flowChartProcess") => (DiagramShape::Rectangle, &CARDINAL),
                    Some("roundRect" | "flowChartAlternateProcess" | "flowChartTerminator") => {
                        (DiagramShape::RoundedRectangle, &CARDINAL)
                    }
                    Some("diamond" | "flowChartDecision") => (DiagramShape::Diamond, &CARDINAL),
                    Some("parallelogram" | "flowChartInputOutput") => {
                        (DiagramShape::Parallelogram, &CARDINAL)
                    }
                    Some("ellipse") => (DiagramShape::Ellipse, &ELLIPSE),
                    _ => return Err(unsupported()),
                };
                let Fill::Solid(fill) = auto.fill else {
                    return Err(unsupported());
                };
                if !fill.alpha.is_opaque() {
                    return Err(unsupported());
                }
                let label = auto
                    .text
                    .as_ref()
                    .map(|body| body.text())
                    .unwrap_or_default();
                (kind, sites, [fill.rgb.r(), fill.rgb.g(), fill.rgb.b()], label, None)
            }
            ShapeKind::Picture(pic) => {
                if shape.rotation != 0 || shape.flip_h || shape.flip_v {
                    return Err(unsupported());
                }
                let label = if !pic.name.trim().is_empty() {
                    pic.name.clone()
                } else if !pic.alt_text.title.trim().is_empty() {
                    pic.alt_text.title.clone()
                } else {
                    pic.alt_text.description.clone()
                };
                let media_payload = presentation
                    .media
                    .iter()
                    .find(|m| m.id == pic.media)
                    .and_then(|m| {
                        let format = match m.format {
                            ibis_doc_model::MediaFormat::Png => PictureFormat::Png,
                            ibis_doc_model::MediaFormat::Jpeg => PictureFormat::Jpeg,
                            _ => return None,
                        };
                        let pixels = ibis_formats::image_limit::declared_size(&m.data)?;
                        Some(PictureMedia {
                            bytes: Arc::clone(&m.data),
                            format,
                            pixels,
                        })
                    });
                (DiagramShape::RoundedRectangle, &CARDINAL, [226, 232, 240], label, media_payload)
            }
            _ => return Err(unsupported()),
        };
        let frame = shape.frame;
        let rect = PdfRect {
            x0: points(frame.x) as f32,
            y0: points(frame.y) as f32,
            x1: (points(frame.x) + points(frame.width)) as f32,
            y1: (points(frame.y) + points(frame.height)) as f32,
        };
        let id = if let Some(media) = picture_media {
            drawing
                .add_picture(rect, media)
                .map_err(|e| e.to_string())?
        } else {
            drawing
                .add_shape(kind, rect, label, fill_rgb)
                .map_err(|e| e.to_string())?
        };
        ids.insert(shape.id.0, (id, sites));
    }
    for shape in &slide.shapes {
        if let ShapeKind::Line(stroke) = &shape.kind {
            let arrow = |end| match end {
                LineEnd::None => Ok(false),
                LineEnd::Triangle(_) => Ok(true),
                _ => Err(unsupported()),
            };
            let glue = slide.shape_glues.get(&shape.id).ok_or_else(unsupported)?;
            let end = |value: Option<(u64, u32)>| {
                let (shape, index) = value?;
                let (id, sites) = ids.get(&shape)?;
                Some((*id, sites.get(index as usize).copied().flatten()?))
            };
            drawing
                .connect_with_arrows(
                    end(glue.start).ok_or_else(unsupported)?,
                    end(glue.end).ok_or_else(unsupported)?,
                    (arrow(stroke.head)?, arrow(stroke.tail)?),
                )
                .map_err(|e| e.to_string())?;
        }
    }
    drawing.to_vsdx().map_err(|e| e.to_string())
}

const CARDINAL: [Option<Side>; 4] = [
    Some(Side::Top),
    Some(Side::Left),
    Some(Side::Bottom),
    Some(Side::Right),
];
const ELLIPSE: [Option<Side>; 8] = [
    Some(Side::Top),
    None,
    Some(Side::Left),
    None,
    Some(Side::Bottom),
    None,
    Some(Side::Right),
    None,
];

pub(crate) fn editable_presentation(drawing: &Drawing) -> Result<ibis_formats::Opened, String> {
    use ibis_doc_model::{Color, EmuPoint, EmuRect, EmuSize, EndSize, Glue, Rgb, ShapeId};
    let mut opened = ibis_formats::blank_file(ibis_formats::Kind::Presentation)
        .and_then(ibis_formats::open)
        .map_err(|e| e.to_string())?;
    let emu = |value: f64| (value * EMU_PER_POINT as f64).round() as i64;
    let (width, height) = drawing.page_size();
    opened.presentation.slide_size = EmuSize {
        width: emu(width),
        height: emu(height),
    };
    let layout = opened
        .presentation
        .layouts
        .iter()
        .find(|layout| layout.placeholders.is_empty())
        .map(|layout| layout.id);
    let slide = &mut opened.presentation.slides[0];
    slide.layout = layout;
    slide.shapes.clear();
    slide.placeholders.clear();
    slide.backdrop.clear();
    for (index, (kind, frame, [r, g, b], _text_color, label)) in drawing.shapes().enumerate() {
        let frame = EmuRect::from_corners(
            EmuPoint {
                x: emu(frame.x0.into()),
                y: emu(frame.y0.into()),
            },
            EmuPoint {
                x: emu(frame.x1.into()),
                y: emu(frame.y1.into()),
            },
        );
        let preset = match kind {
            DiagramShape::Rectangle => "rect",
            DiagramShape::RoundedRectangle => "roundRect",
            DiagramShape::Ellipse => "ellipse",
            DiagramShape::Diamond => "diamond",
            DiagramShape::Parallelogram => "parallelogram",
        };
        let mut shape = crate::shape_items::new_shape(ShapeId(index as u64 + 1), preset, frame, &ibis_formats::workbook_theme_colors_from_slice(&opened.presentation.theme_colors));
        if let ShapeKind::Auto(auto) = &mut shape.kind {
            auto.fill = Fill::Solid(Color::opaque(Rgb(u32::from_be_bytes([0, r, g, b]))));
            if let Some(text) = auto.text.as_mut() {
                text.set_text(label);
            }
        }
        slide.shapes.push(shape);
    }
    for (start, end, (head, tail)) in drawing.connectors() {
        let endpoint = |(index, side): (usize, Side)| {
            let shape = &slide.shapes[index];
            let frame = shape.frame;
            let (x, y) = match side {
                Side::Left => (frame.x, frame.y + frame.height / 2),
                Side::Right => (frame.right(), frame.y + frame.height / 2),
                Side::Top => (frame.x + frame.width / 2, frame.y),
                Side::Bottom => (frame.x + frame.width / 2, frame.bottom()),
            };
            let sites: &[Option<Side>] = if matches!(&shape.kind, ShapeKind::Auto(auto) if auto.geometry.preset_name() == Some("ellipse"))
            {
                &ELLIPSE
            } else {
                &CARDINAL
            };
            let site = sites
                .iter()
                .position(|candidate| *candidate == Some(side))
                .unwrap() as u32;
            (EmuPoint { x, y }, (shape.id.0, site))
        };
        let (a, from) = endpoint(start);
        let (b, to) = endpoint(end);
        let id = ShapeId(slide.shapes.len() as u64 + 1);
        let mut shape = crate::shape_items::new_line(
            id,
            EmuRect::from_corners(a, b),
            a.x > b.x,
            a.y > b.y,
            tail,
        );
        if head && let ShapeKind::Line(stroke) = &mut shape.kind {
            stroke.head = LineEnd::Triangle(EndSize {
                width: 1,
                length: 1,
            });
        }
        slide.shapes.push(shape);
        slide.shape_glues.insert(
            id,
            Glue {
                start: Some(from),
                end: Some(to),
            },
        );
    }
    Ok(opened)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_picture_shape_with_glued_connector_to_vsdx() {
        use ibis_doc_model::{
            EmuPoint, EmuRect, Glue, MediaId, Picture, Shape, ShapeId, ShapeKind,
        };

        let blank = ibis_formats::blank_file(ibis_formats::Kind::Presentation).unwrap();
        let mut opened = ibis_formats::open(blank).unwrap();
        let slide = &mut opened.presentation.slides[0];
        slide.shapes.clear();
        slide.shape_glues.clear();

        let pic = Shape::new(
            ShapeId(1),
            EmuRect {
                x: 914_400,
                y: 914_400,
                width: 914_400,
                height: 914_400,
            },
            ShapeKind::Picture(Picture::new(MediaId(1))),
        );
        let target = crate::shape_items::new_shape(
            ShapeId(2),
            "roundRect",
            EmuRect {
                x: 2_743_200,
                y: 914_400,
                width: 1_371_600,
                height: 914_400,
            },
            &[ibis_doc_model::Rgb::BLACK; 10],
        );
        let line_id = ShapeId(3);
        let line = crate::shape_items::new_line(
            line_id,
            EmuRect::from_corners(
                EmuPoint {
                    x: 1_828_800,
                    y: 1_371_600,
                },
                EmuPoint {
                    x: 2_743_200,
                    y: 1_371_600,
                },
            ),
            false,
            false,
            false,
        );
        slide.shapes.push(pic);
        slide.shapes.push(target);
        slide.shapes.push(line);
        slide.shape_glues.insert(
            line_id,
            Glue {
                start: Some((1, 3)),
                end: Some((2, 1)),
            },
        );

        let vsdx = from_presentation(&opened.presentation).expect("Picture should export");
        assert!(!vsdx.is_empty());
        let drawing = Drawing::from_vsdx(&vsdx).expect("VSDX round-trip should parse");
        assert_eq!(drawing.shapes().count(), 2);
        assert_eq!(drawing.connectors().count(), 1);
    }
}
