// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Native PowerPoint renderer for declarative A4-landscape overview sheets
//! (` ```sheet `, ` ```overview-sheet `, ` ```policy-sheet `).

use ibis_doc_model::{
    AltText, AutoShape, BlipEffects, Color, Crop, Emu, EmuRect, Fill, Geometry, Insets, LineDash,
    Paragraph, Picture, Presentation, Rgb, Run, RunStyle, Shape, ShapeId, ShapeKind, TextAlign,
    VerticalAnchor,
};
use sorane_mark::{
    SheetBanner, SheetCol, SheetCompareSide, SheetPanel, SheetRow, SheetSpec, parse_sheet_fence,
};

use super::slide_layout::{
    AutoLayoutContext, SlidePalette, autofit_paragraphs, blend_rgb, fit_picture_in_rect,
    make_picture_shape, make_text_body, solid_stroke,
};
use super::tech_slides::{resolve_icon_svg_media, tint_rgb, zone_accent_color};
use crate::save::Source;

const MAX_PPTX_SHEET_DEPTH: usize = 8;

fn is_safe_pptx_sheet_image_src(src: &str) -> bool {
    let trimmed = src.trim();
    if trimmed.is_empty() || trimmed.chars().any(|ch| ch.is_ascii_control() || ch == '\\') {
        return false;
    }
    if trimmed.starts_with("data:image/") {
        return true;
    }
    let first = trimmed.split(['/', '?', '#']).next().unwrap_or_default();
    match first.split_once(':') {
        None => true,
        Some((scheme, _)) => {
            scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
        }
    }
}

fn validate_pptx_sheet_cols(cols: &[SheetCol], depth: usize) -> bool {
    if depth > MAX_PPTX_SHEET_DEPTH {
        return false;
    }
    for col in cols {
        if let Some(img) = &col.image
            && !is_safe_pptx_sheet_image_src(img.src())
        {
            return false;
        }
        if !col.rows.is_empty()
            && !col
                .rows
                .iter()
                .all(|row| validate_pptx_sheet_cols(&row.cols, depth + 1))
        {
            return false;
        }
    }
    true
}

fn parse_sheet_spec_for_pptx(yaml: &str) -> Option<SheetSpec> {
    if let Ok(spec) = parse_sheet_fence(yaml) {
        return Some(spec);
    }
    // `sorane-mark` 0.4.1+ rejects `data:` image URLs in `parse_sheet_fence` to harden HTML output.
    // PPTX sheet rendering decodes `data:image/` payloads directly via `load_slide_image_media`,
    // so accept them here while keeping the same nesting limit and non-image scheme rejection.
    let val = serde_saphyr::from_str::<serde_json::Value>(yaml).ok()?;
    let spec: SheetSpec = serde_json::from_value(val).ok()?;
    if spec.rows.is_empty()
        && spec.cols.is_empty()
        && spec.banner.is_none()
        && spec.sidebar.is_none()
    {
        return None;
    }
    if !validate_pptx_sheet_cols(&spec.cols, 0)
        || !spec
            .rows
            .iter()
            .all(|row| validate_pptx_sheet_cols(&row.cols, 0))
    {
        return None;
    }
    Some(spec)
}

/// Renders a YAML-declarative overview sheet ("ポンチ絵") into native editable PowerPoint shapes.
#[inline(never)]
pub(super) fn build_overview_sheet_shapes(
    frame: EmuRect,
    yaml: &str,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    source: &mut Source,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<Vec<Shape>> {
    let spec: SheetSpec = parse_sheet_spec_for_pptx(yaml)?;
    let palette = ctx.palette;
    let mut shapes = Vec::new();
    let mut work = frame;

    if let Some(frame_title) = &spec.legend_frame {
        work = draw_legend_frame(
            work,
            frame_title,
            palette.primary,
            palette,
            &mut shapes,
            fresh_shape_id,
        );
    }

    if let Some(title) = &spec.title {
        let th = 260_000.min(work.height / 6);
        let title_rect = EmuRect::new(work.x, work.y, work.width, th);
        let sub_suffix = spec
            .subtitle
            .as_deref()
            .map(|s| format!(" — {s}"))
            .unwrap_or_default();
        shapes.push(Shape::new(
            fresh_shape_id(),
            title_rect,
            ShapeKind::TextBox(make_text_body(
                vec![Paragraph {
                    runs: vec![Run {
                        text: format!("{title}{sub_suffix}"),
                        style: RunStyle {
                            font_size: Some(1200),
                            bold: Some(true),
                            color: Some(palette.text),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                }],
                VerticalAnchor::Middle,
                Insets::default(),
            )),
        ));
        work.y += th + 40_000;
        work.height = (work.height - th - 40_000).max(400_000);
    }

    if let Some(banner) = &spec.banner {
        let bh = (work.height * 12 / 100).clamp(240_000, 380_000);
        draw_banner_shape(
            EmuRect::new(work.x, work.y, work.width, bh),
            banner,
            0,
            palette,
            &mut shapes,
            fresh_shape_id,
        );
        work.y += bh + 60_000;
        work.height = (work.height - bh - 60_000).max(400_000);
    }

    let all_notes: Vec<&str> = spec
        .notes
        .iter()
        .map(String::as_str)
        .chain(spec.note.as_deref())
        .filter(|s| !s.trim().is_empty())
        .collect();
    if !all_notes.is_empty() && work.height > 650_000 {
        let note_h = ((all_notes.len() as i64) * 145_000 + 60_000)
            .clamp(200_000, 480_000)
            .min(work.height / 4);
        let note_rect = EmuRect::new(
            work.x,
            work.y + work.height - note_h,
            work.width,
            note_h,
        );
        draw_notes_strip(note_rect, &all_notes, palette, &mut shapes, fresh_shape_id);
        work.height = (work.height - note_h - 50_000).max(350_000);
    }

    if let Some(sidebar) = &spec.sidebar {
        let side_w = (work.width * 18 / 100).clamp(1_100_000, 1_900_000);
        let gap = 75_000;
        draw_panel_box(
            EmuRect::new(work.x, work.y, side_w, work.height),
            sidebar,
            0,
            ctx,
            presentation,
            &mut shapes,
            fresh_shape_id,
        );
        work.x += side_w + gap;
        work.width = (work.width - side_w - gap).max(1_000_000);
    }

    let mut rows = Vec::new();
    if !spec.cols.is_empty() {
        rows.push(SheetRow {
            cols: spec.cols,
            ..SheetRow::default()
        });
    }
    rows.extend(spec.rows);
    render_rows_stack(work, &rows, ctx, presentation, source, &mut shapes, fresh_shape_id);

    Some(shapes)
}

#[inline(never)]
fn draw_legend_frame(
    rect: EmuRect,
    title: &str,
    accent: Rgb,
    palette: &SlidePalette,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> EmuRect {
    let pill_h = 220_000;
    let frame_top = rect.y + pill_h / 2;
    let frame_h = (rect.height - pill_h / 2).max(400_000);
    let border_box = AutoShape::new(
        Geometry::RoundRect { radius: 6_000 },
        Fill::None,
        Some(solid_stroke(accent, 19_050)),
    );
    shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(rect.x, frame_top, rect.width, frame_h),
        ShapeKind::Auto(border_box),
    ));

    let char_count = title.chars().count().max(4) as i64;
    let pill_w = (char_count * 125_000 + 220_000).clamp(1_100_000, rect.width * 65 / 100);
    let mut pill = AutoShape::new(
        Geometry::RoundRect { radius: 4_000 },
        Fill::Solid(Color::opaque(if palette.is_dark {
            palette.surface_subtle
        } else {
            Rgb::WHITE
        })),
        Some(solid_stroke(accent, 12_700)),
    );
    let mut paras = vec![Paragraph {
        align: Some(TextAlign::Center),
        runs: vec![Run {
            text: title.to_string(),
            style: RunStyle {
                font_size: Some(1050),
                bold: Some(true),
                color: Some(accent),
                ..RunStyle::default()
            },
        }],
        ..Paragraph::default()
    }];
    let insets = Insets {
        left: 70_000,
        right: 70_000,
        top: 15_000,
        bottom: 15_000,
    };
    autofit_paragraphs(&mut paras, pill_w, pill_h, insets, 750);
    pill.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
    shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(rect.x + 140_000, rect.y, pill_w, pill_h),
        ShapeKind::Auto(pill),
    ));

    let pad_x = 110_000;
    let pad_top = pill_h + 45_000;
    let pad_bottom = 90_000;
    EmuRect::new(
        rect.x + pad_x,
        rect.y + pad_top,
        (rect.width - pad_x * 2).max(500_000),
        (rect.height - pad_top - pad_bottom).max(300_000),
    )
}

fn draw_banner_shape(
    rect: EmuRect,
    banner: &SheetBanner,
    idx: usize,
    palette: &SlidePalette,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let accent = zone_accent_color(banner.color.as_deref(), idx, palette);
    let mut shape = AutoShape::new(
        Geometry::RoundRect { radius: 6_000 },
        Fill::Solid(Color::opaque(accent)),
        None,
    );
    let mut runs = vec![Run {
        text: banner.text.clone(),
        style: RunStyle {
            font_size: Some(1100),
            bold: Some(true),
            color: Some(Rgb::WHITE),
            ..RunStyle::default()
        },
    }];
    if let Some(sub) = &banner.sub {
        runs.push(Run {
            text: format!("   {sub}"),
            style: RunStyle {
                font_size: Some(950),
                color: Some(Rgb::from_rgb(241, 245, 249)),
                ..RunStyle::default()
            },
        });
    }
    let mut paras = vec![Paragraph {
        align: Some(TextAlign::Center),
        runs,
        ..Paragraph::default()
    }];
    let insets = Insets {
        left: 90_000,
        right: 90_000,
        top: 25_000,
        bottom: 25_000,
    };
    autofit_paragraphs(&mut paras, rect.width, rect.height, insets, 750);
    shape.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
    shapes.push(Shape::new(fresh_shape_id(), rect, ShapeKind::Auto(shape)));
}

fn draw_notes_strip(
    rect: EmuRect,
    notes: &[&str],
    palette: &SlidePalette,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let mut bg = AutoShape::new(
        Geometry::RoundRect { radius: 4_000 },
        Fill::Solid(Color::opaque(palette.surface_subtle)),
        Some(solid_stroke(palette.card_border, 9_525)),
    );
    let mut paras: Vec<Paragraph> = notes
        .iter()
        .map(|n| Paragraph {
            runs: vec![Run {
                text: (*n).to_string(),
                style: RunStyle {
                    font_size: Some(800),
                    color: Some(palette.muted),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        })
        .collect();
    let insets = Insets {
        left: 70_000,
        right: 70_000,
        top: 25_000,
        bottom: 25_000,
    };
    autofit_paragraphs(&mut paras, rect.width, rect.height, insets, 700);
    bg.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
    shapes.push(Shape::new(fresh_shape_id(), rect, ShapeKind::Auto(bg)));
}

#[inline(never)]
fn render_rows_stack(
    area: EmuRect,
    rows: &[SheetRow],
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    source: &mut Source,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    if rows.is_empty() {
        return;
    }
    let gap = if rows.len() > 1 { 65_000 } else { 0 };
    let usable_h = (area.height - gap * (rows.len() as i64 - 1)).max(250_000);
    let weights: Vec<f64> = rows
        .iter()
        .map(|r| r.height_ratio.filter(|w| *w > 0.0).unwrap_or(1.0))
        .collect();
    let total_w: f64 = weights.iter().sum::<f64>().max(1.0);
    let mut cur_y = area.y;
    for (r_idx, (row, w)) in rows.iter().zip(weights).enumerate() {
        let rh = if r_idx + 1 == rows.len() {
            (area.y + area.height - cur_y).max(160_000)
        } else {
            ((usable_h as f64) * (w / total_w)).round() as Emu
        }
        .max(160_000);
        render_row_into(
            EmuRect::new(area.x, cur_y, area.width, rh),
            row,
            r_idx,
            ctx,
            presentation,
            source,
            shapes,
            fresh_shape_id,
        );
        cur_y += rh + gap;
    }
}

#[inline(never)]
fn render_row_into(
    rect: EmuRect,
    row: &SheetRow,
    row_idx: usize,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    source: &mut Source,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let palette = ctx.palette;
    let mut body = rect;
    if let Some(banner) = &row.banner {
        let bh = (body.height * 16 / 100).clamp(210_000, 300_000);
        draw_banner_shape(
            EmuRect::new(body.x, body.y, body.width, bh),
            banner,
            row_idx,
            palette,
            shapes,
            fresh_shape_id,
        );
        body.y += bh + 45_000;
        body.height = (body.height - bh - 45_000).max(180_000);
    }
    if row.cols.is_empty() {
        return;
    }
    let gap = if row.arrow_between {
        if row.arrow_label.is_some() { 260_000 } else { 175_000 }
    } else if row.cols.len() > 1 {
        70_000
    } else {
        0
    };
    let n = row.cols.len();
    let usable_w = (body.width - gap * (n as i64 - 1)).max(300_000);
    let weights: Vec<f64> = row
        .cols
        .iter()
        .map(|c| c.width_ratio.filter(|w| *w > 0.0).unwrap_or(1.0))
        .collect();
    let total_w: f64 = weights.iter().sum::<f64>().max(1.0);
    let mut cur_x = body.x;

    for (c_idx, (col, w)) in row.cols.iter().zip(weights).enumerate() {
        let cw = if c_idx + 1 == n {
            (body.x + body.width - cur_x).max(200_000)
        } else {
            ((usable_w as f64) * (w / total_w)).round() as Emu
        }
        .max(200_000);
        render_col_into(
            EmuRect::new(cur_x, body.y, cw, body.height),
            col,
            row_idx * 4 + c_idx,
            ctx,
            presentation,
            source,
            shapes,
            fresh_shape_id,
        );
        if row.arrow_between && c_idx + 1 < n {
            let arrow_geom = crate::geometry::preset("rightArrow").unwrap_or(Geometry::Rect);
            let arrow_h = (body.height / 4).clamp(140_000, 240_000);
            let arrow_x = cur_x + cw + 20_000;
            let arrow_w = (gap - 40_000).max(80_000);
            let arrow_y = body.y + (body.height - arrow_h) / 2;
            let arrow_rect = EmuRect::new(arrow_x, arrow_y, arrow_w, arrow_h);
            shapes.push(Shape::new(
                fresh_shape_id(),
                arrow_rect,
                ShapeKind::Auto(AutoShape::new(
                    arrow_geom,
                    Fill::Solid(Color::opaque(palette.primary)),
                    None,
                )),
            ));
            if let Some(lbl) = &row.arrow_label
                && !lbl.trim().is_empty()
                && arrow_y - body.y >= 170_000
            {
                let lbl_h = 160_000;
                let lbl_rect = EmuRect::new(
                    cur_x + cw + 5_000,
                    arrow_y - lbl_h - 10_000,
                    (gap - 10_000).max(120_000),
                    lbl_h,
                );
                let l_insets = Insets {
                    left: 0,
                    right: 0,
                    top: 0,
                    bottom: 0,
                };
                let mut l_paras = vec![Paragraph {
                    align: Some(TextAlign::Center),
                    runs: vec![Run {
                        text: lbl.trim().to_string(),
                        style: RunStyle {
                            font_size: Some(720),
                            bold: Some(true),
                            color: Some(palette.primary),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                }];
                autofit_paragraphs(&mut l_paras, lbl_rect.width, lbl_h, l_insets, 580);
                shapes.push(Shape::new(
                    fresh_shape_id(),
                    lbl_rect,
                    ShapeKind::TextBox(make_text_body(l_paras, VerticalAnchor::Bottom, l_insets)),
                ));
            }
        }
        cur_x += cw + gap;
    }
}

fn push_icon_picture_media(
    icon_rect: EmuRect,
    icon_spec: &str,
    mid: ibis_doc_model::MediaId,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    shapes.push(Shape::new(
        fresh_shape_id(),
        icon_rect,
        ShapeKind::Picture(Picture {
            media: mid,
            crop: Crop::default(),
            stroke: None,
            corner: 0,
            duotone: None,
            clear: None,
            luminance: None,
            clip: None,
            shadow: None,
            reflection: None,
            soft_edge: None,
            alt_text: AltText {
                title: icon_spec.to_string(),
                description: format!("Sheet icon {icon_spec}"),
            },
            decorative: false,
            name: format!("Sheet Icon {icon_spec}"),
            geometry: None,
            effects: BlipEffects::default(),
            tile: None,
            fill_rect: None,
            artistic_effect: None,
        }),
    ));
}

fn push_icon_picture(
    icon_rect: EmuRect,
    icon_spec: &str,
    accent: Rgb,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> bool {
    let Some((mid, _)) = resolve_icon_svg_media(
        icon_spec,
        accent,
        ctx.icon_pack_dirs,
        ctx.in_memory_icons,
        presentation,
    ) else {
        return false;
    };
    push_icon_picture_media(icon_rect, icon_spec, mid, shapes, fresh_shape_id);
    true
}

#[inline(never)]
fn render_col_into(
    rect: EmuRect,
    col: &SheetCol,
    idx: usize,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    source: &mut Source,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let palette = ctx.palette;
    let style_lower = col
        .style
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let is_bottleneck = style_lower == "bottleneck";
    let is_dashed = matches!(
        style_lower.as_str(),
        "dashed" | "bottleneck" | "alert" | "warning"
    );
    let is_highlight = matches!(style_lower.as_str(), "highlight" | "primary");

    let accent = if is_bottleneck && col.color.is_none() {
        Rgb::from_rgb(180, 83, 9)
    } else {
        zone_accent_color(col.color.as_deref(), idx, palette)
    };
    let kind = col.kind.as_deref().unwrap_or("card").to_ascii_lowercase();

    if kind == "legend" {
        let title = col.title.as_deref().unwrap_or("凡例");
        let inner = draw_legend_frame(rect, title, accent, palette, shapes, fresh_shape_id);
        if !col.rows.is_empty() {
            render_rows_stack(inner, &col.rows, ctx, presentation, source, shapes, fresh_shape_id);
        } else if !col.panels.is_empty() {
            draw_panels_grid(
                inner,
                &col.panels,
                idx,
                false,
                ctx,
                presentation,
                shapes,
                fresh_shape_id,
            );
        } else {
            draw_leaf_body(inner, &col.items, col.note.as_deref(), None, palette, shapes, fresh_shape_id);
        }
        return;
    }

    if kind == "callout-cloud" || kind == "cloud" {
        let cloud_geom = crate::geometry::preset("cloudCallout")
            .or_else(|| crate::geometry::preset("cloud"))
            .unwrap_or(Geometry::RoundRect { radius: 24_000 });
        let mut cloud_stroke = solid_stroke(accent, 15_875);
        if is_dashed {
            cloud_stroke.dash = LineDash::Dash;
        }
        let mut cloud = AutoShape::new(
            cloud_geom,
            Fill::Solid(Color::opaque(tint_rgb(accent, palette.is_dark))),
            Some(cloud_stroke),
        );
        let mut paras = Vec::new();
        if let Some(title) = &col.title {
            paras.push(Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: title.clone(),
                    style: RunStyle {
                        font_size: Some(1000),
                        bold: Some(true),
                        color: Some(accent),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            });
        }
        for item in &col.items {
            paras.push(Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: item.clone(),
                    style: RunStyle {
                        font_size: Some(850),
                        color: Some(palette.text),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            });
        }
        let insets = Insets {
            left: 90_000,
            right: 90_000,
            top: 50_000,
            bottom: 50_000,
        };
        autofit_paragraphs(&mut paras, rect.width, rect.height, insets, 700);
        cloud.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
        shapes.push(Shape::new(fresh_shape_id(), rect, ShapeKind::Auto(cloud)));
        return;
    }

    // Outer container card border
    let card_fill = if is_bottleneck {
        if palette.is_dark {
            palette.surface_subtle
        } else {
            Rgb(0xFFFBEB)
        }
    } else if is_highlight {
        tint_rgb(accent, palette.is_dark)
    } else if palette.is_dark {
        palette.surface_subtle
    } else {
        Rgb::WHITE
    };
    let mut card_stroke = solid_stroke(accent, if is_dashed { 15_875 } else { 12_700 });
    if is_dashed {
        card_stroke.dash = LineDash::Dash;
    }
    let backdrop = AutoShape::new(
        Geometry::RoundRect { radius: 5_000 },
        Fill::Solid(Color::opaque(card_fill)),
        Some(card_stroke),
    );
    shapes.push(Shape::new(fresh_shape_id(), rect, ShapeKind::Auto(backdrop)));

    let mut content = EmuRect::new(
        rect.x + 55_000,
        rect.y + 45_000,
        (rect.width - 110_000).max(160_000),
        (rect.height - 90_000).max(160_000),
    );

    if col.title.is_some() || col.badge.is_some() {
        let hdr_h = (rect.height * 16 / 100).clamp(220_000, 300_000);
        let hdr_geom = if kind == "arrow-step" {
            crate::geometry::preset("chevron")
                .unwrap_or(Geometry::RoundRect { radius: 4_000 })
        } else {
            Geometry::RoundRect { radius: 4_000 }
        };
        let mut hdr = AutoShape::new(
            hdr_geom,
            Fill::Solid(Color::opaque(accent)),
            None,
        );
        let icon_side = (hdr_h - 60_000).clamp(140_000, 210_000);
        let resolved_icon = col.icon.as_deref().and_then(|spec| {
            resolve_icon_svg_media(
                spec,
                accent,
                ctx.icon_pack_dirs,
                ctx.in_memory_icons,
                presentation,
            )
            .map(|(mid, _)| (spec, mid))
        });
        let has_icon = resolved_icon.is_some();
        let left_inset = if has_icon { icon_side + 95_000 } else { 55_000 };
        let mut label = String::new();
        if let Some(b) = &col.badge {
            label.push('[');
            label.push_str(b);
            label.push_str("] ");
        }
        if let Some(t) = &col.title {
            label.push_str(t);
        }
        let mut paras = vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: label,
                style: RunStyle {
                    font_size: Some(950),
                    bold: Some(true),
                    color: Some(Rgb::WHITE),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        let insets = Insets {
            left: left_inset,
            right: 55_000,
            top: 20_000,
            bottom: 20_000,
        };
        autofit_paragraphs(&mut paras, rect.width, hdr_h, insets, 720);
        hdr.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(rect.x, rect.y, rect.width, hdr_h),
            ShapeKind::Auto(hdr),
        ));
        if let Some((icon_spec, mid)) = resolved_icon {
            let badge_pad = 45_000;
            let white_sq = EmuRect::new(
                rect.x + badge_pad,
                rect.y + (hdr_h - icon_side - 20_000) / 2,
                icon_side + 20_000,
                icon_side + 20_000,
            );
            shapes.push(Shape::new(
                fresh_shape_id(),
                white_sq,
                ShapeKind::Auto(AutoShape::new(
                    Geometry::RoundRect { radius: 12_000 },
                    Fill::Solid(Color::opaque(Rgb::WHITE)),
                    None,
                )),
            ));
            let inner_icon = EmuRect::new(
                white_sq.x + 10_000,
                white_sq.y + 10_000,
                icon_side,
                icon_side,
            );
            push_icon_picture_media(inner_icon, icon_spec, mid, shapes, fresh_shape_id);
        }
        content.y = rect.y + hdr_h + 45_000;
        content.height = (rect.y + rect.height - content.y - 40_000).max(120_000);
    }

    if !col.rows.is_empty() {
        render_rows_stack(content, &col.rows, ctx, presentation, source, shapes, fresh_shape_id);
    } else if kind == "chevron-flow" {
        render_chevron_flow(
            content,
            col,
            accent,
            palette,
            shapes,
            fresh_shape_id,
        );
    } else if let Some(cmp) = &col.compare {
        render_compare_into(
            content,
            cmp,
            col.note.as_deref(),
            accent,
            ctx,
            presentation,
            shapes,
            fresh_shape_id,
        );
    } else if let Some(chart_val) = &col.chart {
        let mut chart_area = content;
        if let Some(note_text) = col.note.as_deref().filter(|s| !s.trim().is_empty())
            && chart_area.height > 480_000
        {
            let nh = 185_000;
            let note_rect = EmuRect::new(
                chart_area.x,
                chart_area.y + chart_area.height - nh,
                chart_area.width,
                nh,
            );
            chart_area.height -= nh + 25_000;
            draw_leaf_body(note_rect, &[], Some(note_text), None, palette, shapes, fresh_shape_id);
        }
        if let Ok(Some(chart_shape)) = super::emit_chart_from_yaml_value(
            chart_val,
            chart_area,
            ctx.slide_id,
            presentation,
            source,
            fresh_shape_id,
        ) {
            shapes.push(chart_shape);
        }
    } else if let Some(arch_val) = &col.arch {
        let mut arch_area = content;
        if let Some(note_text) = col.note.as_deref().filter(|s| !s.trim().is_empty())
            && arch_area.height > 480_000
        {
            let nh = 185_000;
            let note_rect = EmuRect::new(
                arch_area.x,
                arch_area.y + arch_area.height - nh,
                arch_area.width,
                nh,
            );
            arch_area.height -= nh + 25_000;
            draw_leaf_body(note_rect, &[], Some(note_text), None, palette, shapes, fresh_shape_id);
        }
        if let Ok(yaml_str) = serde_json::to_string(arch_val)
            && let Some(dyn_out) = super::tech_slides::build_arch_shapes(
                arch_area,
                &yaml_str,
                palette,
                ctx.icon_pack_dirs,
                ctx.in_memory_icons,
                presentation,
                fresh_shape_id,
            )
        {
            shapes.extend(dyn_out.shapes);
        }
    } else if let Some(img) = &col.image {
        let mut img_area = content;
        let cap_text = img.caption().map(str::trim).filter(|s| !s.is_empty());
        if cap_text.is_some() && img_area.height > 420_000 {
            let cap_h = 200_000;
            let cap_rect = EmuRect::new(
                img_area.x,
                img_area.y + img_area.height - cap_h,
                img_area.width,
                cap_h,
            );
            img_area.height -= cap_h + 25_000;
            let mut c_paras = vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: cap_text.unwrap_or_default().to_string(),
                    style: RunStyle {
                        font_size: Some(780),
                        color: Some(palette.muted),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }];
            let c_insets = Insets {
                left: 15_000,
                right: 15_000,
                top: 10_000,
                bottom: 10_000,
            };
            autofit_paragraphs(&mut c_paras, cap_rect.width, cap_h, c_insets, 640);
            shapes.push(Shape::new(
                fresh_shape_id(),
                cap_rect,
                ShapeKind::TextBox(make_text_body(c_paras, VerticalAnchor::Middle, c_insets)),
            ));
        }
        if let Some((mid, img_size)) = super::load_slide_image_media(
            img.src(),
            ctx.base_dir,
            ctx.in_memory_icons,
            presentation,
        ) {
            let fitted = fit_picture_in_rect(img_size, img_area, 1.0);
            let alt = AltText {
                title: img.alt().unwrap_or("").to_string(),
                description: img.caption().unwrap_or("").to_string(),
            };
            shapes.push(make_picture_shape(fresh_shape_id(), fitted, mid, &alt));
        } else {
            draw_leaf_body(
                img_area,
                &col.items,
                col.note.as_deref(),
                Some(accent),
                palette,
                shapes,
                fresh_shape_id,
            );
        }
    } else if !col.panels.is_empty() {
        draw_panels_grid(
            content,
            &col.panels,
            idx,
            kind == "matrix",
            ctx,
            presentation,
            shapes,
            fresh_shape_id,
        );
    } else {
        draw_leaf_body(
            content,
            &col.items,
            col.note.as_deref(),
            Some(accent),
            palette,
            shapes,
            fresh_shape_id,
        );
    }
}

fn render_chevron_flow(
    area: EmuRect,
    col: &SheetCol,
    accent: Rgb,
    palette: &SlidePalette,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let mut flow_rect = area;
    if let Some(note_text) = col.note.as_deref().filter(|s| !s.trim().is_empty())
        && flow_rect.height > 440_000
    {
        let nh = 180_000;
        let note_rect = EmuRect::new(
            flow_rect.x,
            flow_rect.y + flow_rect.height - nh,
            flow_rect.width,
            nh,
        );
        flow_rect.height -= nh + 30_000;
        draw_leaf_body(note_rect, &[], Some(note_text), None, palette, shapes, fresh_shape_id);
    }

    let labels: Vec<String> = if !col.items.is_empty() {
        col.items.clone()
    } else {
        col.panels
            .iter()
            .filter_map(|p| p.title.clone())
            .collect()
    };
    if labels.is_empty() {
        return;
    }

    let m = labels.len();
    let gap = if m > 1 { 35_000 } else { 0 };
    let chev_w = ((flow_rect.width - gap * (m as i64 - 1)) / m as i64).max(240_000);
    let chev_h = flow_rect.height.min(480_000);
    let chev_y = flow_rect.y + (flow_rect.height - chev_h) / 2;
    let chev_geom = crate::geometry::preset("chevron")
        .unwrap_or(Geometry::RoundRect { radius: 8_000 });

    for (i, label) in labels.iter().enumerate() {
        let cx = flow_rect.x + (i as i64) * (chev_w + gap);
        let pct = if m <= 1 {
            0
        } else {
            ((i * 70) / (m - 1)).clamp(0, 75) as u8
        };
        let fill_rgb = blend_rgb(accent, palette.secondary, pct as u32);
        let mut chev = AutoShape::new(chev_geom.clone(), Fill::Solid(Color::opaque(fill_rgb)), None);
        let c_insets = Insets {
            left: 110_000,
            right: 110_000,
            top: 20_000,
            bottom: 20_000,
        };
        let mut paras = vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: parse_sheet_inline_runs(label, 900, Some(true), Some(Rgb::WHITE), palette),
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut paras, chev_w, chev_h, c_insets, 680);
        chev.text = Some(make_text_body(paras, VerticalAnchor::Middle, c_insets));
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(cx, chev_y, chev_w, chev_h),
            ShapeKind::Auto(chev),
        ));
    }
}

fn render_compare_side_card(
    side: &SheetCompareSide,
    s_rect: EmuRect,
    default_border: Rgb,
    default_fill: Rgb,
    default_label: &str,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let palette = ctx.palette;
    let side_accent = match side.color.as_deref() {
        Some(c) => zone_accent_color(Some(c), 0, palette),
        None => default_border,
    };
    let fill_bg = if palette.is_dark {
        palette.surface_subtle
    } else {
        default_fill
    };
    let mut card = AutoShape::new(
        Geometry::RoundRect { radius: 6_000 },
        Fill::Solid(Color::opaque(fill_bg)),
        Some(solid_stroke(side_accent, 9_525)),
    );
    let mut paras = Vec::new();
    let heading = side.title.as_deref().unwrap_or(default_label);
    let mut head = String::new();
    if let Some(b) = &side.badge {
        head.push('[');
        head.push_str(b);
        head.push_str("] ");
    }
    head.push_str(heading);
    paras.push(Paragraph {
        runs: vec![Run {
            text: head,
            style: RunStyle {
                font_size: Some(920),
                bold: Some(true),
                color: Some(side_accent),
                ..RunStyle::default()
            },
        }],
        ..Paragraph::default()
    });
    for item in &side.items {
        let mut runs = vec![Run {
            text: "・".to_string(),
            style: RunStyle {
                font_size: Some(820),
                color: Some(palette.text),
                ..RunStyle::default()
            },
        }];
        runs.extend(parse_sheet_inline_runs(
            item,
            820,
            None,
            Some(palette.text),
            palette,
        ));
        paras.push(Paragraph {
            runs,
            ..Paragraph::default()
        });
    }
    if let Some(n) = &side.note {
        paras.push(Paragraph {
            runs: vec![Run {
                text: n.clone(),
                style: RunStyle {
                    font_size: Some(740),
                    color: Some(palette.muted),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        });
    }
    let icon_side = 180_000;
    let has_icon = side.icon.is_some();
    let insets = Insets {
        left: 55_000,
        right: if has_icon { icon_side + 65_000 } else { 55_000 },
        top: 35_000,
        bottom: 35_000,
    };
    autofit_paragraphs(&mut paras, s_rect.width, s_rect.height, insets, 650);
    card.text = Some(make_text_body(paras, VerticalAnchor::Top, insets));
    shapes.push(Shape::new(fresh_shape_id(), s_rect, ShapeKind::Auto(card)));
    if let Some(icon_spec) = &side.icon {
        let icon_rect = EmuRect::new(
            s_rect.x + s_rect.width - icon_side - 40_000,
            s_rect.y + 35_000,
            icon_side,
            icon_side,
        );
        push_icon_picture(
            icon_rect,
            icon_spec,
            side_accent,
            ctx,
            presentation,
            shapes,
            fresh_shape_id,
        );
    }
}

fn render_compare_into(
    area: EmuRect,
    cmp: &sorane_mark::SheetCompare,
    col_note: Option<&str>,
    accent: Rgb,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let palette = ctx.palette;
    let mut work = area;
    if let Some(note_text) = col_note.filter(|s| !s.trim().is_empty())
        && work.height > 480_000
    {
        let nh = 180_000;
        let note_rect = EmuRect::new(work.x, work.y + work.height - nh, work.width, nh);
        work.height -= nh + 25_000;
        draw_leaf_body(note_rect, &[], Some(note_text), None, palette, shapes, fresh_shape_id);
    }

    let arrow_gap = if cmp.arrow_label.is_some() { 260_000 } else { 190_000 };
    let card_w = ((work.width - arrow_gap) / 2).max(260_000);
    let left_rect = EmuRect::new(work.x, work.y, card_w, work.height);
    let right_rect = EmuRect::new(work.x + card_w + arrow_gap, work.y, card_w, work.height);

    render_compare_side_card(
        &cmp.before,
        left_rect,
        Rgb::from_rgb(180, 83, 9),
        Rgb(0xF9F1EB),
        "Before",
        ctx,
        presentation,
        shapes,
        fresh_shape_id,
    );
    render_compare_side_card(
        &cmp.after,
        right_rect,
        accent,
        tint_rgb(accent, false),
        "After",
        ctx,
        presentation,
        shapes,
        fresh_shape_id,
    );

    let arrow_geom = crate::geometry::preset("rightArrow").unwrap_or(Geometry::Rect);
    let arrow_h = (work.height / 4).clamp(130_000, 220_000);
    let arrow_w = (arrow_gap - 50_000).max(90_000);
    let arrow_x = work.x + card_w + 25_000;
    let arrow_y = work.y + (work.height - arrow_h) / 2;
    shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(arrow_x, arrow_y, arrow_w, arrow_h),
        ShapeKind::Auto(AutoShape::new(
            arrow_geom,
            Fill::Solid(Color::opaque(accent)),
            None,
        )),
    ));
    if let Some(lbl) = &cmp.arrow_label
        && !lbl.trim().is_empty()
        && arrow_y - work.y >= 165_000
    {
        let lh = 155_000;
        let lrect = EmuRect::new(work.x + card_w + 5_000, arrow_y - lh - 10_000, arrow_gap - 10_000, lh);
        let l_insets = Insets {
            left: 0,
            right: 0,
            top: 0,
            bottom: 0,
        };
        let mut l_paras = vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: lbl.trim().to_string(),
                style: RunStyle {
                    font_size: Some(720),
                    bold: Some(true),
                    color: Some(accent),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut l_paras, lrect.width, lh, l_insets, 580);
        shapes.push(Shape::new(
            fresh_shape_id(),
            lrect,
            ShapeKind::TextBox(make_text_body(l_paras, VerticalAnchor::Bottom, l_insets)),
        ));
    }
}

fn draw_panels_grid(
    area: EmuRect,
    panels: &[SheetPanel],
    base_idx: usize,
    matrix_grid: bool,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    if panels.is_empty() {
        return;
    }
    let cols = if matrix_grid && panels.len() == 3 {
        3
    } else if matrix_grid && panels.len() >= 2 {
        2
    } else {
        1
    };
    let rows = panels.len().div_ceil(cols);
    let gap_x = if cols > 1 { 55_000 } else { 0 };
    let gap_y = if rows > 1 { 55_000 } else { 0 };
    let cell_w = ((area.width - gap_x * (cols as i64 - 1)) / cols as i64).max(150_000);
    let cell_h = ((area.height - gap_y * (rows as i64 - 1)) / rows as i64).max(130_000);
    for (i, panel) in panels.iter().enumerate() {
        let r = i / cols;
        let c = i % cols;
        let rect = EmuRect::new(
            area.x + (c as i64) * (cell_w + gap_x),
            area.y + (r as i64) * (cell_h + gap_y),
            cell_w,
            cell_h,
        );
        draw_panel_box(
            rect,
            panel,
            base_idx + i,
            ctx,
            presentation,
            shapes,
            fresh_shape_id,
        );
    }
}

fn parse_sheet_inline_runs(
    text: &str,
    font_size: u32,
    bold: Option<bool>,
    color: Option<Rgb>,
    palette: &SlidePalette,
) -> Vec<Run> {
    let mut runs = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        if open > 0 {
            runs.push(Run {
                text: rest[..open].to_string(),
                style: RunStyle {
                    font_size: Some(font_size),
                    bold,
                    color,
                    ..RunStyle::default()
                },
            });
        }
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find('}')
            && let Some((base, ruby)) = after_open[..close].split_once('|')
            && !base.is_empty()
            && !ruby.is_empty()
            && !base.contains('\n')
            && !ruby.contains('\n')
        {
            runs.push(Run {
                text: base.to_string(),
                style: RunStyle {
                    font_size: Some(font_size),
                    bold,
                    color,
                    ..RunStyle::default()
                },
            });
            runs.push(Run {
                text: format!("({ruby})"),
                style: RunStyle {
                    font_size: Some((font_size * 55 / 100).max(550)),
                    baseline: 30_000,
                    color: color.or(Some(palette.muted)),
                    ..RunStyle::default()
                },
            });
            rest = &after_open[close + 1..];
        } else {
            runs.push(Run {
                text: "{".to_string(),
                style: RunStyle {
                    font_size: Some(font_size),
                    bold,
                    color,
                    ..RunStyle::default()
                },
            });
            rest = after_open;
        }
    }
    if !rest.is_empty() || runs.is_empty() {
        runs.push(Run {
            text: rest.to_string(),
            style: RunStyle {
                font_size: Some(font_size),
                bold,
                color,
                ..RunStyle::default()
            },
        });
    }
    runs
}

fn draw_panel_box(
    rect: EmuRect,
    panel: &SheetPanel,
    idx: usize,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let palette = ctx.palette;
    let accent = zone_accent_color(panel.color.as_deref(), idx, palette);
    let mut box_shape = AutoShape::new(
        Geometry::RoundRect { radius: 4_000 },
        Fill::Solid(Color::opaque(tint_rgb(accent, palette.is_dark))),
        Some(solid_stroke(accent, 9_525)),
    );
    let mut paras = Vec::new();
    if panel.title.is_some() || panel.badge.is_some() {
        let mut head = String::new();
        if let Some(b) = &panel.badge {
            head.push('[');
            head.push_str(b);
            head.push_str("] ");
        }
        if let Some(t) = &panel.title {
            head.push_str(t);
        }
        paras.push(Paragraph {
            runs: vec![Run {
                text: head,
                style: RunStyle {
                    font_size: Some(900),
                    bold: Some(true),
                    color: Some(accent),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        });
    }
    for item in &panel.items {
        let mut runs = vec![Run {
            text: "・".to_string(),
            style: RunStyle {
                font_size: Some(850),
                color: Some(palette.text),
                ..RunStyle::default()
            },
        }];
        runs.extend(parse_sheet_inline_runs(item, 850, None, Some(palette.text), palette));
        paras.push(Paragraph {
            runs,
            ..Paragraph::default()
        });
    }
    if let Some(note) = &panel.note {
        paras.push(Paragraph {
            runs: vec![Run {
                text: note.clone(),
                style: RunStyle {
                    font_size: Some(750),
                    color: Some(palette.muted),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        });
    }
    let icon_side = 180_000;
    let has_icon = panel.icon.is_some();
    let insets = Insets {
        left: 55_000,
        right: if has_icon { icon_side + 70_000 } else { 55_000 },
        top: 30_000,
        bottom: 30_000,
    };
    autofit_paragraphs(&mut paras, rect.width, rect.height, insets, 680);
    box_shape.text = Some(make_text_body(paras, VerticalAnchor::Top, insets));
    shapes.push(Shape::new(fresh_shape_id(), rect, ShapeKind::Auto(box_shape)));
    if let Some(icon_spec) = &panel.icon {
        let icon_rect = EmuRect::new(
            rect.x + rect.width - icon_side - 45_000,
            rect.y + 35_000,
            icon_side,
            icon_side,
        );
        push_icon_picture(
            icon_rect,
            icon_spec,
            accent,
            ctx,
            presentation,
            shapes,
            fresh_shape_id,
        );
    }
}

fn draw_leaf_body(
    rect: EmuRect,
    items: &[String],
    note: Option<&str>,
    _accent: Option<Rgb>,
    palette: &SlidePalette,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let mut paras = Vec::new();
    for item in items {
        let mut runs = vec![Run {
            text: "・".to_string(),
            style: RunStyle {
                font_size: Some(900),
                color: Some(palette.text),
                ..RunStyle::default()
            },
        }];
        runs.extend(parse_sheet_inline_runs(item, 900, None, Some(palette.text), palette));
        paras.push(Paragraph {
            runs,
            ..Paragraph::default()
        });
    }
    if let Some(n) = note {
        paras.push(Paragraph {
            runs: vec![Run {
                text: n.to_string(),
                style: RunStyle {
                    font_size: Some(750),
                    color: Some(palette.muted),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        });
    }
    if paras.is_empty() {
        return;
    }
    let insets = Insets {
        left: 35_000,
        right: 35_000,
        top: 20_000,
        bottom: 20_000,
    };
    autofit_paragraphs(&mut paras, rect.width, rect.height, insets, 700);
    shapes.push(Shape::new(
        fresh_shape_id(),
        rect,
        ShapeKind::TextBox(make_text_body(paras, VerticalAnchor::Top, insets)),
    ));
}
