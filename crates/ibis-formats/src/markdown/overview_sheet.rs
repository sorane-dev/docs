// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Native PowerPoint renderer for declarative A4-landscape overview sheets
//! (` ```sheet `, ` ```overview-sheet `, ` ```policy-sheet `).

use ibis_doc_model::{
    AutoShape, Color, Emu, EmuRect, Fill, Geometry, Insets, Paragraph, Rgb, Run, RunStyle, Shape,
    ShapeId, ShapeKind, TextAlign, VerticalAnchor,
};
use sorane_mark::{SheetBanner, SheetCol, SheetPanel, SheetRow, SheetSpec, parse_sheet_fence};

use super::slide_layout::{SlidePalette, autofit_paragraphs, make_text_body, solid_stroke};
use super::tech_slides::{tint_rgb, zone_accent_color};

/// Renders a YAML-declarative overview sheet ("ポンチ絵") into native editable PowerPoint shapes.
#[inline(never)]
pub(super) fn build_overview_sheet_shapes(
    frame: EmuRect,
    yaml: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<Vec<Shape>> {
    let spec: SheetSpec = parse_sheet_fence(yaml).ok()?;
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
            palette,
            &mut shapes,
            fresh_shape_id,
        );
        work.x += side_w + gap;
        work.width = (work.width - side_w - gap).max(1_000_000);
    }

    let mut rows = Vec::new();
    if !spec.cols.is_empty() {
        rows.push(SheetRow {
            height_ratio: None,
            banner: None,
            arrow_between: false,
            cols: spec.cols,
        });
    }
    rows.extend(spec.rows);
    render_rows_stack(work, &rows, palette, &mut shapes, fresh_shape_id);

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
    palette: &SlidePalette,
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
            palette,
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
    palette: &SlidePalette,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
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
        175_000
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
            palette,
            shapes,
            fresh_shape_id,
        );
        if row.arrow_between && c_idx + 1 < n {
            let arrow_geom = crate::geometry::preset("rightArrow").unwrap_or(Geometry::Rect);
            let arrow_h = (body.height / 4).clamp(140_000, 260_000);
            let arrow_rect = EmuRect::new(
                cur_x + cw + 20_000,
                body.y + (body.height - arrow_h) / 2,
                (gap - 40_000).max(80_000),
                arrow_h,
            );
            shapes.push(Shape::new(
                fresh_shape_id(),
                arrow_rect,
                ShapeKind::Auto(AutoShape::new(
                    arrow_geom,
                    Fill::Solid(Color::opaque(palette.primary)),
                    None,
                )),
            ));
        }
        cur_x += cw + gap;
    }
}

#[inline(never)]
fn render_col_into(
    rect: EmuRect,
    col: &SheetCol,
    idx: usize,
    palette: &SlidePalette,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let accent = zone_accent_color(col.color.as_deref(), idx, palette);
    let kind = col.kind.as_deref().unwrap_or("card").to_ascii_lowercase();

    if kind == "legend" {
        let title = col.title.as_deref().unwrap_or("凡例");
        let inner = draw_legend_frame(rect, title, accent, palette, shapes, fresh_shape_id);
        if !col.rows.is_empty() {
            render_rows_stack(inner, &col.rows, palette, shapes, fresh_shape_id);
        } else if !col.panels.is_empty() {
            draw_panels_grid(inner, &col.panels, idx, false, palette, shapes, fresh_shape_id);
        } else {
            draw_leaf_body(inner, &col.items, col.note.as_deref(), None, palette, shapes, fresh_shape_id);
        }
        return;
    }

    if kind == "callout-cloud" || kind == "cloud" {
        let cloud_geom = crate::geometry::preset("cloudCallout")
            .or_else(|| crate::geometry::preset("cloud"))
            .unwrap_or(Geometry::RoundRect { radius: 24_000 });
        let mut cloud = AutoShape::new(
            cloud_geom,
            Fill::Solid(Color::opaque(tint_rgb(accent, palette.is_dark))),
            Some(solid_stroke(accent, 15_875)),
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
    let backdrop = AutoShape::new(
        Geometry::RoundRect { radius: 5_000 },
        Fill::Solid(Color::opaque(if palette.is_dark {
            palette.surface_subtle
        } else {
            Rgb::WHITE
        })),
        Some(solid_stroke(accent, 12_700)),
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
            left: 55_000,
            right: 55_000,
            top: 20_000,
            bottom: 20_000,
        };
        autofit_paragraphs(&mut paras, rect.width, hdr_h, insets, 750);
        hdr.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(rect.x, rect.y, rect.width, hdr_h),
            ShapeKind::Auto(hdr),
        ));
        content.y = rect.y + hdr_h + 45_000;
        content.height = (rect.y + rect.height - content.y - 40_000).max(120_000);
    }

    if !col.rows.is_empty() {
        render_rows_stack(content, &col.rows, palette, shapes, fresh_shape_id);
    } else if !col.panels.is_empty() {
        draw_panels_grid(
            content,
            &col.panels,
            idx,
            kind == "matrix",
            palette,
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

fn draw_panels_grid(
    area: EmuRect,
    panels: &[SheetPanel],
    base_idx: usize,
    matrix_grid: bool,
    palette: &SlidePalette,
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
        draw_panel_box(rect, panel, base_idx + i, palette, shapes, fresh_shape_id);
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
    palette: &SlidePalette,
    shapes: &mut Vec<Shape>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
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
    let insets = Insets {
        left: 55_000,
        right: 55_000,
        top: 30_000,
        bottom: 30_000,
    };
    autofit_paragraphs(&mut paras, rect.width, rect.height, insets, 700);
    box_shape.text = Some(make_text_body(paras, VerticalAnchor::Top, insets));
    shapes.push(Shape::new(fresh_shape_id(), rect, ShapeKind::Auto(box_shape)));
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
