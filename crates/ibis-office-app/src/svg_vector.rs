// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Standalone SVG 1.1 page writer from GPUI `PaintRecord`s, plus CPU SVG rasterization
//! via `usvg` + `resvg` + `tiny-skia` for GPU-free transparency flattening (PDF/X-1a / X-3).

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write as _;

use gpui_kit::{Background, BorderStyle, Bounds, Corners, FontId, Hsla, OutlineVerb, PaintRecord, Pixels, Rgba};

use crate::export_print::{PaintKind, PrintColor};
use crate::pdf_vector::{
    HAIRLINE_PT, Layer, LinkTo, PdfFont, PendingPage, SYNTHETIC_BOLD_STROKE, SYNTHETIC_SLANT,
    Variations, apply_color_transform, bounds_of, color_hash, cropped_pixels, dot_is_black,
    glyph_reaches_clip, inner_shadow_rgba, part_of_pixels, pixel_hash, printed_line_width,
    shadow_rgba, shows, shrink, turn_about, verb_points, within,
};

/// Render all collected pages into standalone SVG 1.1 documents (one string per page).
pub(crate) fn render_pages_svg(
    pages: &[PendingPage],
    fonts: &HashMap<FontId, Option<PdfFont>>,
    print_color: PrintColor,
    round_lines: bool,
) -> Vec<String> {
    pages
        .iter()
        .map(|page| render_page_svg(page, fonts, print_color, round_lines, true))
        .collect()
}

/// Render a single collected [`PendingPage`] into a standalone SVG 1.1 document.
pub(crate) fn render_page_svg(
    page: &PendingPage,
    fonts: &HashMap<FontId, Option<PdfFont>>,
    print_color: PrintColor,
    round_lines: bool,
    include_links: bool,
) -> String {
    let mut builder = SvgPageBuilder::new(page.page_pt, fonts, print_color, round_lines);
    for layer in &page.layers {
        builder.write_layer(layer);
    }
    if include_links {
        builder.write_links(page);
    }
    builder.finish()
}

/// Rasterize an SVG document to opaque RGB8 pixels over white using pure-CPU `usvg` + `resvg`.
#[cfg(headless_export)]
pub(crate) fn rasterize_svg_to_rgb(svg: &str, width_px: u32, height_px: u32) -> Result<Vec<u8>, String> {
    let w = width_px.max(1);
    let h = height_px.max(1);
    let opt = usvg::Options::default();
    let tree = usvg::Tree::from_str(svg, &opt).map_err(|e| format!("SVG parse for rasterization failed: {e}"))?;
    let mut pixmap = tiny_skia::Pixmap::new(w, h)
        .ok_or_else(|| format!("cannot allocate {w}x{h} pixmap for transparency flattening"))?;
    pixmap.fill(tiny_skia::Color::WHITE);
    let tree_size = tree.size();
    let sx = w as f32 / tree_size.width().max(1e-3);
    let sy = h as f32 / tree_size.height().max(1e-3);
    let transform = tiny_skia::Transform::from_scale(sx, sy);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    // Pixmap stores premultiplied RGBA over an opaque white background, so alpha is 255 everywhere.
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for px in pixmap.data().chunks_exact(4) {
        let a = px[3];
        if a == 255 {
            rgb.extend_from_slice(&[px[0], px[1], px[2]]);
        } else {
            let inv = 255u16 - a as u16;
            rgb.push((px[0] as u16 + inv).min(255) as u8);
            rgb.push((px[1] as u16 + inv).min(255) as u8);
            rgb.push((px[2] as u16 + inv).min(255) as u8);
        }
    }
    Ok(rgb)
}

struct SvgPageBuilder<'a> {
    page_pt: (f32, f32),
    fonts: &'a HashMap<FontId, Option<PdfFont>>,
    print_color: PrintColor,
    round_lines: bool,
    defs: String,
    body: String,
    next_id: usize,
    glyph_defs: HashMap<(FontId, u32), Option<String>>,
    image_defs: HashMap<(u32, u32, u64), String>,
    pattern_defs: HashMap<(u8, u32), String>,
}

impl<'a> SvgPageBuilder<'a> {
    fn new(
        page_pt: (f32, f32),
        fonts: &'a HashMap<FontId, Option<PdfFont>>,
        print_color: PrintColor,
        round_lines: bool,
    ) -> Self {
        Self {
            page_pt,
            fonts,
            print_color,
            round_lines,
            defs: String::new(),
            body: String::new(),
            next_id: 1,
            glyph_defs: HashMap::new(),
            image_defs: HashMap::new(),
            pattern_defs: HashMap::new(),
        }
    }

    fn alloc_id(&mut self, prefix: &str) -> String {
        let id = self.next_id;
        self.next_id += 1;
        format!("{prefix}{id}")
    }

    fn map_color(&self, c: Hsla, kind: PaintKind, in_chart: bool) -> ((u8, u8, u8), f32) {
        let Rgba { r, g, b, a } = Rgba::from(c);
        let u = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let opacity = a.clamp(0.0, 1.0);
        let in_chart_bw = self.print_color == PrintColor::BlackWhite && in_chart;
        let rgb = match kind {
            PaintKind::Fill | PaintKind::Line if in_chart_bw => {
                PrintColor::Gray.map_for(PaintKind::Fill, (u(r), u(g), u(b)))
            }
            _ => self.print_color.map_for(kind, (u(r), u(g), u(b))),
        };
        (rgb, opacity)
    }

    fn push_clip_rect(&mut self, x: f32, y: f32, w: f32, h: f32) -> String {
        let id = self.alloc_id("c");
        let _ = write!(
            self.defs,
            r#"<clipPath id="{id}"><rect x="{x:.3}" y="{y:.3}" width="{w:.3}" height="{h:.3}"/></clipPath>"#,
            w = w.max(0.001),
            h = h.max(0.001),
        );
        id
    }

    fn push_clip_path_d(&mut self, d: &str, even_odd: bool) -> String {
        let id = self.alloc_id("c");
        let rule = if even_odd { r#" clip-rule="evenodd""# } else { "" };
        let _ = write!(self.defs, r#"<clipPath id="{id}"><path d="{d}"{rule}/></clipPath>"#);
        id
    }

    fn write_layer(&mut self, layer: &Layer) {
        let (records, scale_factor, k, shift) = (layer.records.as_slice(), layer.scale_factor, layer.k, layer.origin);
        let hairline = self.print_color == PrintColor::BlackWhite;
        let in_chart = |bounds: &Bounds<Pixels>| {
            layer.charts.iter().any(|f| {
                f32::from(bounds.left()) >= f.0 - 1.5
                    && f32::from(bounds.top()) >= f.1 - 1.5
                    && f32::from(bounds.right()) <= f.0 + f.2 + 1.5
                    && f32::from(bounds.bottom()) <= f.1 + f.3 + 1.5
            })
        };
        let edge = |bounds: &Bounds<Pixels>| {
            hairline
                && layer.hairline.iter().any(|f| {
                    (f.0 - f32::from(bounds.left())).abs() < 1.5
                        && (f.1 - f32::from(bounds.top())).abs() < 1.5
                        && (f.2 - f32::from(bounds.size.width)).abs() < 1.5
                        && (f.3 - f32::from(bounds.size.height)).abs() < 1.5
                })
        };

        let layer_clip_id = layer.clip.map(|(x, y, w, h)| self.push_clip_rect(x, y, w, h));
        if let Some(cid) = &layer_clip_id {
            let _ = write!(self.body, r#"<g clip-path="url(#{cid})">"#);
        }
        let _ = write!(
            self.body,
            r#"<g transform="translate({:.4},{:.4}) scale({:.6})">"#,
            shift.0, shift.1, k
        );

        let mut next = 0;
        while let Some(record) = records.get(next) {
            next += 1;
            if !shows(record) {
                continue;
            }
            match record {
                PaintRecord::Quad {
                    bounds,
                    clip,
                    background,
                    border_color,
                    border_widths,
                    corner_radii,
                    border_style,
                } => {
                    let chart = in_chart(bounds);
                    let clip_id = (!within(bounds, clip)).then(|| {
                        self.push_clip_rect(
                            f32::from(clip.left()),
                            f32::from(clip.top()),
                            f32::from(clip.size.width),
                            f32::from(clip.size.height),
                        )
                    });
                    if let Some(cid) = &clip_id {
                        let _ = write!(self.body, r#"<g clip-path="url(#{cid})">"#);
                    }
                    if let Some(d) = rounded_rect_d(bounds, corner_radii) {
                        if let Some((fill_attr, fill_opacity)) =
                            self.svg_fill(background, bounds, PaintKind::Fill, chart, k)
                        {
                            let op = opacity_attr("fill-opacity", fill_opacity);
                            let _ = write!(self.body, r#"<path d="{d}" fill="{fill_attr}"{op}/>"#);
                            if background.as_solid().is_some() && edge(bounds) {
                                let hw = HAIRLINE_PT / k.max(1e-6);
                                let _ = write!(
                                    self.body,
                                    r##"<path d="{d}" fill="none" stroke="#000000" stroke-width="{hw:.4}" stroke-linecap="round" stroke-linejoin="round"/>"##
                                );
                            }
                        }
                    }
                    let rounded = self.round_lines && !layer.fixed_lines;
                    let widths = [
                        border_widths.top,
                        border_widths.right,
                        border_widths.bottom,
                        border_widths.left,
                    ]
                    .map(f32::from)
                    .map(|w| if rounded && w > 0.0 { printed_line_width(w, k) } else { w });
                    if widths.iter().any(|w| *w > 0.0) && border_color.a > 0.0 {
                        let (rgb, opacity) = self.map_color(*border_color, PaintKind::Line, chart);
                        let hex = hex_rgb(rgb);
                        if widths.iter().all(|w| (*w - widths[0]).abs() < 0.01) {
                            let w = widths[0];
                            let inset = Bounds::from_corners(
                                gpui_kit::point(
                                    bounds.left() + gpui_kit::px(w / 2.0),
                                    bounds.top() + gpui_kit::px(w / 2.0),
                                ),
                                gpui_kit::point(
                                    bounds.right() - gpui_kit::px(w / 2.0),
                                    bounds.bottom() - gpui_kit::px(w / 2.0),
                                ),
                            );
                            let radii = shrink(corner_radii, w / 2.0);
                            if let Some(d) = rounded_rect_d(&inset, &radii) {
                                let op = opacity_attr("stroke-opacity", opacity);
                                let dash = if *border_style == BorderStyle::Dashed {
                                    format!(r#" stroke-dasharray="{:.3} {:.3}""#, w * 3.0, w * 3.0)
                                } else {
                                    String::new()
                                };
                                let _ = write!(
                                    self.body,
                                    r#"<path d="{d}" fill="none" stroke="{hex}" stroke-width="{w:.4}"{op}{dash}/>"#
                                );
                            }
                        } else {
                            let (l, t, r, b) = (
                                f32::from(bounds.left()),
                                f32::from(bounds.top()),
                                f32::from(bounds.right()),
                                f32::from(bounds.bottom()),
                            );
                            let op = opacity_attr("fill-opacity", opacity);
                            for (x0, y0, x1, y1) in [
                                (l, t, r, t + widths[0]),
                                (r - widths[1], t, r, b),
                                (l, b - widths[2], r, b),
                                (l, t, l + widths[3], b),
                            ] {
                                let rw = x1 - x0;
                                let rh = y1 - y0;
                                if rw > 0.0 && rh > 0.0 {
                                    let _ = write!(
                                        self.body,
                                        r#"<rect x="{x0:.3}" y="{y0:.3}" width="{rw:.3}" height="{rh:.3}" fill="{hex}"{op}/>"#
                                    );
                                }
                            }
                        }
                    }
                    if clip_id.is_some() {
                        self.body.push_str("</g>");
                    }
                }
                PaintRecord::Path {
                    outline,
                    triangles,
                    color: background,
                    clip,
                } => {
                    let points: Vec<gpui_kit::Point<Pixels>> = match outline {
                        Some(o) => o.verbs.iter().flat_map(verb_points).collect(),
                        None => triangles.iter().flatten().copied().collect(),
                    };
                    let Some(bounds) = bounds_of(&points) else { continue };
                    let chart = in_chart(&bounds);
                    let reach = outline.as_ref().and_then(|o| o.stroke).map_or(Pixels::ZERO, |s| s.width);
                    let clip_id = (!within(&bounds.dilate(reach), clip)).then(|| {
                        self.push_clip_rect(
                            f32::from(clip.left()),
                            f32::from(clip.top()),
                            f32::from(clip.size.width),
                            f32::from(clip.size.height),
                        )
                    });
                    let d = match outline {
                        Some(o) => outline_verbs_d(&o.verbs),
                        None => triangles_d(triangles),
                    };
                    if d.is_empty() {
                        continue;
                    }
                    let stroked = outline.as_ref().and_then(|o| o.stroke);
                    let kind = if stroked.is_some() { PaintKind::Line } else { PaintKind::Fill };
                    let Some((paint_attr, opacity)) = self.svg_fill(background, &bounds, kind, chart, k) else {
                        continue;
                    };
                    if let Some(cid) = &clip_id {
                        let _ = write!(self.body, r#"<g clip-path="url(#{cid})">"#);
                    }
                    match stroked {
                        Some(stroke) => {
                            let w = if chart || self.round_lines {
                                printed_line_width(f32::from(stroke.width), k)
                            } else {
                                f32::from(stroke.width)
                            };
                            let cap = if stroke.round_caps { "round" } else { "butt" };
                            let join = if stroke.round_joins { "round" } else { "miter" };
                            let op = opacity_attr("stroke-opacity", opacity);
                            let dash = stroke.dash.map_or_else(String::new, |ds| {
                                let pat: Vec<String> = ds.pattern().iter().map(|v| format!("{v:.3}")).collect();
                                format!(
                                    r#" stroke-dasharray="{}" stroke-dashoffset="{:.3}""#,
                                    pat.join(" "),
                                    ds.phase
                                )
                            });
                            let _ = write!(
                                self.body,
                                r#"<path d="{d}" fill="none" stroke="{paint_attr}" stroke-width="{w:.4}" stroke-linecap="{cap}" stroke-linejoin="{join}"{op}{dash}/>"#
                            );
                        }
                        None => {
                            let op = opacity_attr("fill-opacity", opacity);
                            let _ = write!(self.body, r#"<path d="{d}" fill="{paint_attr}"{op}/>"#);
                            if background.as_solid().is_some() && edge(&bounds) {
                                let hw = HAIRLINE_PT / k.max(1e-6);
                                let _ = write!(
                                    self.body,
                                    r##"<path d="{d}" fill="none" stroke="#000000" stroke-width="{hw:.4}" stroke-linecap="round" stroke-linejoin="round"/>"##
                                );
                            }
                        }
                    }
                    if clip_id.is_some() {
                        self.body.push_str("</g>");
                    }
                }
                PaintRecord::Glyph {
                    origin,
                    font_id,
                    glyph_id,
                    font_size,
                    color: glyph_color,
                    transformation,
                    clip,
                    emoji,
                    turned_clip,
                } => {
                    let Some(Some(pdf_font)) = self.fonts.get(font_id) else {
                        continue;
                    };
                    if glyph_id.0 >= pdf_font.glyph_count {
                        continue;
                    }
                    let size = f32::from(*font_size);
                    let (ascent, descent) = pdf_font.extent;
                    let (bold, italic) = pdf_font.synthetic;
                    let mut run = vec![(*glyph_id, origin.x)];
                    if transformation.is_none() && !emoji {
                        while let Some(PaintRecord::Glyph {
                            origin: o,
                            font_id: f,
                            glyph_id: g,
                            font_size: z,
                            color: c,
                            transformation: None,
                            clip: k_clip,
                            emoji: false,
                            turned_clip: t,
                        }) = records.get(next)
                            && f == font_id
                            && z == font_size
                            && c == glyph_color
                            && k_clip == clip
                            && t == turned_clip
                            && o.y == origin.y
                            && o.x > run.last().map_or(o.x, |(_, x)| *x)
                            && g.0 < pdf_font.glyph_count
                        {
                            run.push((*g, o.x));
                            next += 1;
                        }
                    }
                    let (last_id, last_x) = run.last().copied().unwrap_or((*glyph_id, origin.x));
                    let last_advance = pdf_font.advances.get(last_id.0 as usize).copied().unwrap_or(1.2);
                    let reach = Bounds::from_corners(
                        gpui_kit::point(origin.x - gpui_kit::px(0.5), origin.y - *font_size * ascent),
                        gpui_kit::point(last_x + *font_size * last_advance + gpui_kit::px(0.5), origin.y + *font_size * descent),
                    );
                    if transformation.is_none() && !glyph_reaches_clip(&reach, *font_size, italic, clip) {
                        continue;
                    }
                    let (rgb, opacity) = self.map_color(*glyph_color, PaintKind::Text, false);
                    let hex = hex_rgb(rgb);
                    let inside = transformation.is_none() && !italic && within(&reach.dilate(*font_size * 0.05), clip);
                    let clip_id = (!inside).then(|| {
                        self.push_clip_rect(
                            f32::from(clip.left()),
                            f32::from(clip.top()),
                            f32::from(clip.size.width),
                            f32::from(clip.size.height),
                        )
                    });
                    let turned_id = turned_clip
                        .and_then(|t| turned_clip_d(&t))
                        .map(|d| self.push_clip_path_d(&d, false));

                    let mut wrapper_opened = 0usize;
                    if let Some(cid) = &clip_id {
                        let _ = write!(self.body, r#"<g clip-path="url(#{cid})">"#);
                        wrapper_opened += 1;
                    }
                    if let Some(tid) = &turned_id {
                        let _ = write!(self.body, r#"<g clip-path="url(#{tid})">"#);
                        wrapper_opened += 1;
                    }
                    if let Some(m) = transformation {
                        let [[a, b], [c, d]] = m.rotation_scale;
                        let tx = m.translation[0] / scale_factor;
                        let ty = m.translation[1] / scale_factor;
                        let _ = write!(
                            self.body,
                            r#"<g transform="matrix({a:.5} {c:.5} {b:.5} {d:.5} {tx:.3} {ty:.3})">"#
                        );
                        wrapper_opened += 1;
                    }
                    if italic {
                        let y0 = f32::from(origin.y);
                        let tx = SYNTHETIC_SLANT * y0;
                        let _ = write!(
                            self.body,
                            r#"<g transform="matrix(1 0 {:.5} 1 {tx:.3} 0)">"#,
                            -SYNTHETIC_SLANT
                        );
                        wrapper_opened += 1;
                    }

                    // Collect textual representation for accessibility / inspection.
                    let mut run_text = String::new();
                    for (gid, x) in &run {
                        let noted = gpui_kit::point(*x, origin.y);
                        match (
                            pdf_font.characters.get(&gid.0),
                            crate::render::glyph_text::noted(*font_id, *gid, noted),
                        ) {
                            (Some(c), Some(n)) if c.chars().count() == 1 && c.chars().next() != Some(n) => {
                                run_text.push(n);
                            }
                            (Some(c), _) => run_text.push_str(c),
                            (None, Some(n)) => run_text.push(n),
                            (None, None) => {}
                        }
                    }

                    let fill_op = opacity_attr("fill-opacity", opacity);
                    let stroke_attrs = if bold {
                        let sw = SYNTHETIC_BOLD_STROKE;
                        let sop = opacity_attr("stroke-opacity", opacity);
                        format!(r#" stroke="{hex}" stroke-width="{sw:.4}" stroke-linejoin="round"{sop}"#)
                    } else {
                        String::new()
                    };
                    if !run_text.is_empty() {
                        let _ = write!(
                            self.body,
                            r#"<g aria-label="{}" fill="{hex}"{fill_op}{stroke_attrs}>"#,
                            escape_xml_attr(&run_text)
                        );
                    } else {
                        let _ = write!(self.body, r#"<g fill="{hex}"{fill_op}{stroke_attrs}>"#);
                    }
                    let y = f32::from(origin.y);
                    for (gid, gx) in &run {
                        if let Some(def_id) = self.ensure_glyph_def(*font_id, gid.0, pdf_font) {
                            let x = f32::from(*gx);
                            let _ = write!(
                                self.body,
                                r##"<use href="#{def_id}" xlink:href="#{def_id}" transform="translate({x:.3},{y:.3}) scale({size:.4})"/>"##
                            );
                        }
                    }
                    self.body.push_str("</g>");
                    for _ in 0..wrapper_opened {
                        self.body.push_str("</g>");
                    }
                }
                PaintRecord::Image {
                    bounds,
                    clip,
                    crop,
                    rotation,
                    flip_h,
                    flip_v,
                    color,
                    elliptical,
                    outline,
                    grayscale,
                    corner_radii,
                    image,
                    frame_index,
                    opacity,
                    ..
                } => {
                    let color = if *grayscale && color.kind == 0 {
                        gpui_kit::ColorTransform::grayscale()
                    } else {
                        *color
                    };
                    let color_key = color_hash(&color);
                    let size = image.size(*frame_index);
                    let (w, h) = (size.width.0.max(1) as u32, size.height.0.max(1) as u32);
                    let part = cropped_pixels(bounds, crop, (w, h));
                    let Some(pixel_bytes) = image.pixels(*frame_index) else { continue };
                    let shown: Cow<[u8]> = match part {
                        Some(p) => Cow::Owned(part_of_pixels(&pixel_bytes, w, p)),
                        None => Cow::Borrowed(&pixel_bytes),
                    };
                    let (pw, ph) = part.map_or((w, h), |(_, _, pw, ph)| (pw, ph));
                    let content_key = (pw, ph, pixel_hash(&shown) ^ color_key);
                    let img_id = if let Some(existing) = self.image_defs.get(&content_key) {
                        existing.clone()
                    } else {
                        let mut rgba = vec![0u8; shown.len()];
                        for (to, from) in rgba.chunks_exact_mut(4).zip(shown.chunks_exact(4)) {
                            let (r, g, b) = self.print_color.map((from[2], from[1], from[0]));
                            to[0] = r;
                            to[1] = g;
                            to[2] = b;
                            to[3] = from[3];
                        }
                        apply_color_transform(&mut rgba, &color);
                        let Some(id) = self.register_rgba_image(pw, ph, &rgba) else {
                            continue;
                        };
                        self.image_defs.insert(content_key, id.clone());
                        id
                    };

                    let area = if part.is_some() { crop } else { bounds };
                    let (aw, ah) = (f32::from(area.size.width), f32::from(area.size.height));
                    if aw <= 0.0 || ah <= 0.0 {
                        continue;
                    }
                    let turn = (*rotation != 0.0 || *flip_h || *flip_v)
                        .then(|| turn_about(crop, *rotation, *flip_h, *flip_v));
                    let inside = turn.is_none() && within(area, clip);
                    let mut opened = 0usize;
                    if !inside {
                        let cid = self.push_clip_rect(
                            f32::from(clip.left()),
                            f32::from(clip.top()),
                            f32::from(clip.size.width),
                            f32::from(clip.size.height),
                        );
                        let _ = write!(self.body, r#"<g clip-path="url(#{cid})">"#);
                        opened += 1;
                    }
                    if let Some(t) = turn {
                        let _ = write!(
                            self.body,
                            r#"<g transform="matrix({:.5} {:.5} {:.5} {:.5} {:.3} {:.3})">"#,
                            t.sx(), t.ky(), t.kx(), t.sy(), t.tx(), t.ty()
                        );
                        opened += 1;
                        let cid = self.push_clip_rect(
                            f32::from(crop.left()),
                            f32::from(crop.top()),
                            f32::from(crop.size.width),
                            f32::from(crop.size.height),
                        );
                        let _ = write!(self.body, r#"<g clip-path="url(#{cid})">"#);
                        opened += 1;
                    }
                    let rounded = corner_radii.top_left > Pixels::ZERO
                        || corner_radii.top_right > Pixels::ZERO
                        || corner_radii.bottom_left > Pixels::ZERO
                        || corner_radii.bottom_right > Pixels::ZERO;
                    let shape_clip = if let Some(out) = outline {
                        cut_outline_d(out, crop).map(|d| (d, true))
                    } else if *elliptical {
                        ellipse_d(crop).map(|d| (d, false))
                    } else if rounded {
                        rounded_rect_d(crop, corner_radii).map(|d| (d, false))
                    } else {
                        None
                    };
                    if let Some((d, even_odd)) = shape_clip {
                        let cid = self.push_clip_path_d(&d, even_odd);
                        let _ = write!(self.body, r#"<g clip-path="url(#{cid})">"#);
                        opened += 1;
                    }
                    let op = opacity_attr("opacity", opacity.clamp(0.0, 1.0));
                    let (ax, ay) = (f32::from(area.left()), f32::from(area.top()));
                    let sx = aw / pw.max(1) as f32;
                    let sy = ah / ph.max(1) as f32;
                    let _ = write!(
                        self.body,
                        r##"<use href="#{img_id}" xlink:href="#{img_id}" transform="translate({ax:.3},{ay:.3}) scale({sx:.6},{sy:.6})"{op}/>"##
                    );
                    for _ in 0..opened {
                        self.body.push_str("</g>");
                    }
                }
                PaintRecord::Line {
                    bounds,
                    color: line_color,
                    clip,
                    ..
                } => {
                    let (rgb, opacity) = self.map_color(*line_color, PaintKind::Line, false);
                    let hex = hex_rgb(rgb);
                    let op = opacity_attr("fill-opacity", opacity);
                    let clip_id = (!within(bounds, clip)).then(|| {
                        self.push_clip_rect(
                            f32::from(clip.left()),
                            f32::from(clip.top()),
                            f32::from(clip.size.width),
                            f32::from(clip.size.height),
                        )
                    });
                    if let Some(cid) = &clip_id {
                        let _ = write!(self.body, r#"<g clip-path="url(#{cid})">"#);
                    }
                    let (x, y, w, h) = (
                        f32::from(bounds.left()),
                        f32::from(bounds.top()),
                        f32::from(bounds.size.width).max(0.001),
                        f32::from(bounds.size.height).max(0.001),
                    );
                    let _ = write!(
                        self.body,
                        r#"<rect x="{x:.3}" y="{y:.3}" width="{w:.3}" height="{h:.3}" fill="{hex}"{op}/>"#
                    );
                    if clip_id.is_some() {
                        self.body.push_str("</g>");
                    }
                }
                PaintRecord::Shadow {
                    bounds,
                    corner_radii,
                    color: shadow_color,
                    blur_radius,
                    inset,
                    element,
                    element_radii,
                    clip,
                } => {
                    let sigma = f32::from(*blur_radius);
                    let made = if *inset {
                        inner_shadow_rgba(element, element_radii, bounds, corner_radii, *shadow_color, sigma, self.print_color)
                    } else {
                        shadow_rgba(bounds, corner_radii, *shadow_color, sigma, self.print_color)
                    };
                    let Some((rgba, pw, ph, rect)) = made else { continue };
                    let Some(img_id) = self.register_rgba_image(pw, ph, &rgba) else { continue };
                    let clip_id = (!within(&rect, clip)).then(|| {
                        self.push_clip_rect(
                            f32::from(clip.left()),
                            f32::from(clip.top()),
                            f32::from(clip.size.width),
                            f32::from(clip.size.height),
                        )
                    });
                    if let Some(cid) = &clip_id {
                        let _ = write!(self.body, r#"<g clip-path="url(#{cid})">"#);
                    }
                    let (x, y, w, h) = (
                        f32::from(rect.left()),
                        f32::from(rect.top()),
                        f32::from(rect.size.width),
                        f32::from(rect.size.height),
                    );
                    let sx = w / pw.max(1) as f32;
                    let sy = h / ph.max(1) as f32;
                    let _ = write!(
                        self.body,
                        r##"<use href="#{img_id}" xlink:href="#{img_id}" transform="translate({x:.3},{y:.3}) scale({sx:.6},{sy:.6})"/>"##
                    );
                    if clip_id.is_some() {
                        self.body.push_str("</g>");
                    }
                }
            }
        }

        self.body.push_str("</g>");
        if layer_clip_id.is_some() {
            self.body.push_str("</g>");
        }
    }

    fn write_links(&mut self, page: &PendingPage) {
        for link in &page.links {
            if let LinkTo::Url(url) = &link.to {
                let (x, y, w, h) = link.rect;
                let esc = escape_xml_attr(url);
                let _ = write!(
                    self.body,
                    r#"<a href="{esc}" xlink:href="{esc}"><rect x="{x:.3}" y="{y:.3}" width="{w:.3}" height="{h:.3}" fill="none" pointer-events="all"/></a>"#,
                    w = w.max(0.1),
                    h = h.max(0.1),
                );
            }
        }
    }

    fn svg_fill(
        &mut self,
        background: &Background,
        bounds: &Bounds<Pixels>,
        kind: PaintKind,
        in_chart: bool,
        k: f32,
    ) -> Option<(String, f32)> {
        if let Some((angle, _)) = background.as_linear_gradient()
            && let Some(n) = crate::render::shape_view::print_dots_series(angle)
        {
            let id = self.ensure_dots_pattern(n, k);
            return Some((format!("url(#{id})"), 1.0));
        }
        if let Some(c) = background.as_solid() {
            if c.a <= 0.0 {
                return None;
            }
            let (rgb, opacity) = self.map_color(c, kind, in_chart);
            return Some((hex_rgb(rgb), opacity));
        }
        let (angle, stops) = background.as_linear_gradient()?;
        let (cx, cy) = (f32::from(bounds.center().x), f32::from(bounds.center().y));
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let a = angle.to_radians();
        let (dx, dy) = (a.sin(), -a.cos());
        let half = ((w * a.sin()).abs() + (h * a.cos()).abs()) / 2.0;
        let id = self.alloc_id("lg");
        let _ = write!(
            self.defs,
            r#"<linearGradient id="{id}" gradientUnits="userSpaceOnUse" x1="{:.3}" y1="{:.3}" x2="{:.3}" y2="{:.3}">"#,
            cx - dx * half,
            cy - dy * half,
            cx + dx * half,
            cy + dy * half
        );
        for s in stops {
            let (rgb, opacity) = self.map_color(s.color, PaintKind::Fill, in_chart);
            let pct = s.percentage.clamp(0.0, 1.0) * 100.0;
            let op = opacity_attr("stop-opacity", opacity);
            let _ = write!(
                self.defs,
                r#"<stop offset="{pct:.2}%" stop-color="{}"{op}/>"#,
                hex_rgb(rgb)
            );
        }
        self.defs.push_str("</linearGradient>");
        Some((format!("url(#{id})"), 1.0))
    }

    fn ensure_dots_pattern(&mut self, n: u8, k: f32) -> String {
        let key = (n, k.to_bits());
        if let Some(id) = self.pattern_defs.get(&key) {
            return id.clone();
        }
        const UNIT_PT: f32 = 0.75;
        const SIDE: u32 = 8;
        let unit = UNIT_PT / k.max(1e-6);
        let side = SIDE as f32 * unit;
        let id = self.alloc_id("pat");
        let _ = write!(
            self.defs,
            r##"<pattern id="{id}" patternUnits="userSpaceOnUse" x="0" y="{:.4}" width="{side:.4}" height="{side:.4}"><rect width="{side:.4}" height="{side:.4}" fill="#ffffff"/>"##,
            -unit
        );
        for y in 0..SIDE {
            for x in 0..SIDE {
                if dot_is_black(n, x, y) {
                    let _ = write!(
                        self.defs,
                        r##"<rect x="{:.4}" y="{:.4}" width="{unit:.4}" height="{unit:.4}" fill="#000000"/>"##,
                        x as f32 * unit,
                        y as f32 * unit
                    );
                }
            }
        }
        self.defs.push_str("</pattern>");
        self.pattern_defs.insert(key, id.clone());
        id
    }

    fn ensure_glyph_def(&mut self, font_id: FontId, glyph_id: u32, font: &PdfFont) -> Option<String> {
        let key = (font_id, glyph_id);
        if let Some(cached) = self.glyph_defs.get(&key) {
            return cached.clone();
        }
        let d = glyph_svg_path(&font.data, font.index, glyph_id, &font.variations);
        let entry = d.filter(|s| !s.is_empty()).map(|path_d| {
            let id = self.alloc_id("g");
            let _ = write!(self.defs, r#"<path id="{id}" d="{path_d}"/>"#);
            id
        });
        self.glyph_defs.insert(key, entry.clone());
        entry
    }

    fn register_rgba_image(&mut self, w: u32, h: u32, rgba: &[u8]) -> Option<String> {
        let img = image::RgbaImage::from_raw(w, h, rgba.to_vec())?;
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .ok()?;
        let b64 = base64_encode(&png);
        let id = self.alloc_id("im");
        let _ = write!(
            self.defs,
            r#"<image id="{id}" width="{w}" height="{h}" preserveAspectRatio="none" href="data:image/png;base64,{b64}" xlink:href="data:image/png;base64,{b64}"/>"#
        );
        Some(id)
    }

    fn finish(self) -> String {
        let (pw, ph) = self.page_pt;
        let mut out = String::with_capacity(self.defs.len() + self.body.len() + 256);
        let _ = write!(
            out,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{pw:.2}pt" height="{ph:.2}pt" viewBox="0 0 {pw:.2} {ph:.2}">
"#
        );
        if !self.defs.is_empty() {
            out.push_str("<defs>");
            out.push_str(&self.defs);
            out.push_str("</defs>\n");
        }
        let _ = writeln!(out, r##"<rect width="{pw:.2}" height="{ph:.2}" fill="#ffffff"/>"##);
        out.push_str(&self.body);
        out.push_str("\n</svg>\n");
        out
    }
}

/// Extract an SVG path `d` string for `glyph_id` normalized to 1.0 em (y pointing down).
fn glyph_svg_path(data: &[u8], index: u32, glyph_id: u32, variations: &Variations) -> Option<String> {
    use skrifa::MetadataProvider as _;
    use skrifa::instance::Size;
    use skrifa::outline::{DrawSettings, OutlinePen};

    struct SvgPen(String);
    impl OutlinePen for SvgPen {
        fn move_to(&mut self, x: f32, y: f32) {
            let _ = write!(self.0, "M{:.4} {:.4}", x, -y);
        }
        fn line_to(&mut self, x: f32, y: f32) {
            let _ = write!(self.0, "L{:.4} {:.4}", x, -y);
        }
        fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
            let _ = write!(self.0, "Q{:.4} {:.4} {:.4} {:.4}", cx0, -cy0, x, -y);
        }
        fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
            let _ = write!(
                self.0,
                "C{:.4} {:.4} {:.4} {:.4} {:.4} {:.4}",
                cx0, -cy0, cx1, -cy1, x, -y
            );
        }
        fn close(&mut self) {
            self.0.push('Z');
        }
    }

    let font = skrifa::FontRef::from_index(data, index).ok()?;
    let location = font
        .axes()
        .location(variations.iter().map(|(tag, val)| (skrifa::Tag::new(tag), *val)));
    let outline = font.outline_glyphs().get(skrifa::GlyphId::new(glyph_id))?;
    let mut pen = SvgPen(String::new());
    outline
        .draw(DrawSettings::unhinted(Size::new(1.0), &location), &mut pen)
        .ok()?;
    Some(pen.0)
}

fn hex_rgb((r, g, b): (u8, u8, u8)) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn opacity_attr(name: &str, opacity: f32) -> String {
    if opacity >= 0.999 {
        String::new()
    } else {
        format!(r#" {name}="{opacity:.4}""#)
    }
}

fn escape_xml_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn rounded_rect_d(bounds: &Bounds<Pixels>, radii: &Corners<Pixels>) -> Option<String> {
    let (l, t, r, b) = (
        f32::from(bounds.left()),
        f32::from(bounds.top()),
        f32::from(bounds.right()),
        f32::from(bounds.bottom()),
    );
    let (w, h) = (r - l, b - t);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let cap = |v: Pixels| f32::from(v).clamp(0.0, w.min(h) / 2.0);
    let (tl, tr, br, bl) = (
        cap(radii.top_left),
        cap(radii.top_right),
        cap(radii.bottom_right),
        cap(radii.bottom_left),
    );
    if tl + tr + br + bl <= 0.0 {
        return Some(format!("M{l:.3} {t:.3}H{r:.3}V{b:.3}H{l:.3}Z"));
    }
    const K: f32 = 0.552_284_8;
    let mut d = String::new();
    let _ = write!(
        d,
        "M{:.3} {:.3}L{:.3} {:.3}C{:.3} {:.3} {:.3} {:.3} {:.3} {:.3}\
         L{:.3} {:.3}C{:.3} {:.3} {:.3} {:.3} {:.3} {:.3}\
         L{:.3} {:.3}C{:.3} {:.3} {:.3} {:.3} {:.3} {:.3}\
         L{:.3} {:.3}C{:.3} {:.3} {:.3} {:.3} {:.3} {:.3}Z",
        l + tl, t, r - tr, t,
        r - tr + tr * K, t, r, t + tr - tr * K, r, t + tr,
        r, b - br,
        r, b - br + br * K, r - br + br * K, b, r - br, b,
        l + bl, b,
        l + bl - bl * K, b, l, b - bl + bl * K, l, b - bl,
        l, t + tl,
        l, t + tl - tl * K, l + tl - tl * K, t, l + tl, t,
    );
    Some(d)
}

fn outline_verbs_d(verbs: &[OutlineVerb]) -> String {
    let f = f32::from;
    let mut d = String::new();
    for verb in verbs {
        match *verb {
            OutlineVerb::MoveTo(p) => {
                let _ = write!(d, "M{:.3} {:.3}", f(p.x), f(p.y));
            }
            OutlineVerb::LineTo(p) => {
                let _ = write!(d, "L{:.3} {:.3}", f(p.x), f(p.y));
            }
            OutlineVerb::QuadTo(c, p) => {
                let _ = write!(d, "Q{:.3} {:.3} {:.3} {:.3}", f(c.x), f(c.y), f(p.x), f(p.y));
            }
            OutlineVerb::CubicTo(c1, c2, p) => {
                let _ = write!(
                    d,
                    "C{:.3} {:.3} {:.3} {:.3} {:.3} {:.3}",
                    f(c1.x), f(c1.y), f(c2.x), f(c2.y), f(p.x), f(p.y)
                );
            }
            OutlineVerb::Close => d.push('Z'),
        }
    }
    d
}

fn triangles_d(triangles: &[[gpui_kit::Point<Pixels>; 3]]) -> String {
    let f = f32::from;
    let mut d = String::new();
    for [a, b, c] in triangles {
        let _ = write!(
            d,
            "M{:.3} {:.3}L{:.3} {:.3}L{:.3} {:.3}Z",
            f(a.x), f(a.y), f(b.x), f(b.y), f(c.x), f(c.y)
        );
    }
    d
}

fn turned_clip_d(t: &gpui_kit::TurnedClip) -> Option<String> {
    if t.is_none() {
        return None;
    }
    let ([cx, cy], [hw, hh], [cos, sin]) = (t.center, t.half_size, t.turn);
    let corner = |u: f32, v: f32| (cx + cos * u - sin * v, cy + sin * u + cos * v);
    let (x0, y0) = corner(-hw, -hh);
    let (x1, y1) = corner(hw, -hh);
    let (x2, y2) = corner(hw, hh);
    let (x3, y3) = corner(-hw, hh);
    Some(format!(
        "M{x0:.3} {y0:.3}L{x1:.3} {y1:.3}L{x2:.3} {y2:.3}L{x3:.3} {y3:.3}Z"
    ))
}

fn cut_outline_d(outline: &gpui_kit::ShapeOutline, area: &Bounds<Pixels>) -> Option<String> {
    let (x0, y0, w, h) = (
        f32::from(area.left()),
        f32::from(area.top()),
        f32::from(area.size.width),
        f32::from(area.size.height),
    );
    let mut d = String::new();
    for contour in outline.contours.iter().filter(|c| c.len() >= 3) {
        for (i, p) in contour.iter().enumerate() {
            let (x, y) = (x0 + p[0] * w, y0 + p[1] * h);
            if i == 0 {
                let _ = write!(d, "M{x:.3} {y:.3}");
            } else {
                let _ = write!(d, "L{x:.3} {y:.3}");
            }
        }
        d.push('Z');
    }
    (!d.is_empty()).then_some(d)
}

fn ellipse_d(area: &Bounds<Pixels>) -> Option<String> {
    let (x0, y0, x1, y1) = (
        f32::from(area.left()),
        f32::from(area.top()),
        f32::from(area.right()),
        f32::from(area.bottom()),
    );
    let (cx, cy, rx, ry) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0, (x1 - x0) / 2.0, (y1 - y0) / 2.0);
    if rx <= 0.0 || ry <= 0.0 {
        return None;
    }
    let k = 0.552_284_75_f32;
    Some(format!(
        "M{:.3} {:.3}C{:.3} {:.3} {:.3} {:.3} {:.3} {:.3}\
         C{:.3} {:.3} {:.3} {:.3} {:.3} {:.3}\
         C{:.3} {:.3} {:.3} {:.3} {:.3} {:.3}\
         C{:.3} {:.3} {:.3} {:.3} {:.3} {:.3}Z",
        cx + rx, cy,
        cx + rx, cy + k * ry, cx + k * rx, cy + ry, cx, cy + ry,
        cx - k * rx, cy + ry, cx - rx, cy + k * ry, cx - rx, cy,
        cx - rx, cy - k * ry, cx - k * rx, cy - ry, cx, cy - ry,
        cx + k * rx, cy - ry, cx + rx, cy - k * ry, cx + rx, cy,
    ))
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut chunks = input.chunks_exact(3);
    for c in &mut chunks {
        let n = ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
    }
    let rem = chunks.remainder();
    if rem.len() == 1 {
        let n = (rem[0] as u32) << 16;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem.len() == 2 {
        let n = ((rem[0] as u32) << 16) | ((rem[1] as u32) << 8);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push('=');
    }
    out
}
