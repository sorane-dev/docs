// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Theme-agnostic DADS-inspired executive & policy slide layouts:
//! - `policy-brief`: left stacked past/future policy bands + right visual(s)
//! - `point-rows`: 2–4 horizontal summary rows (heading card | ✓ bullets + ※ notes | optional visual + ▲ caption)
//! - `profile`: left portrait/monogram + right ruby-aware name, role, and 2-col badge pills
//! - `mvv`: 2-pane Mission / Vision / Values layout
//! - `quote-case`: photo + oversized `“` quote + attribution + optional bottom reference cards
//! - `policy-clauses`: 2–3 column solid-header statute/clause cards OR Issue → Measure pairs
//! - `kpi-charts`: 2–5 column survey/KPI chart dashboard cards + optional hero figure & footnote
//! - Chart overlays: optional top `unit` / vector `trend` arrow + `badge` pill & bottom `note`

use ibis_doc_model::{
    AltText, AutoShape, Color, Emu, EmuRect, Fill, Geometry, Insets, Paragraph, Presentation, Rgb,
    Run, RunStyle, Shape, ShapeId, ShapeKind, TextAlign, VerticalAnchor,
};

use super::slide_layout::{
    AutoLayoutContext, COLUMN_GAP, RichBlock, autofit_paragraphs, blend_rgb, emit_visual_block,
    emit_visual_code_block, estimate_paragraphs_height, fit_picture_in_rect, is_visual_code_lang,
    make_picture_shape, make_text_body, scale_x, scale_y, solid_stroke, subtle_card_shadow,
    text_display_units,
};
use super::tech_slides::{tint_rgb, zone_accent_color};
use crate::save::Source;

// ============================================================================
// Shared Helpers
// ============================================================================

fn is_visual_or_diagram(block: &RichBlock<'_>) -> bool {
    match block {
        RichBlock::Table(_) | RichBlock::Picture { .. } | RichBlock::Chart(_) => true,
        RichBlock::Code { language, .. } => {
            let meta = super::tech_slides::parse_code_fence_meta(language.as_deref());
            is_visual_code_lang(&meta.lang)
        }
        _ => false,
    }
}

fn emit_any_visual(
    block: RichBlock<'_>,
    frame: EmuRect,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    source: &mut Source,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Result<(), crate::Error> {
    match block {
        RichBlock::Code { language, code } => {
            emit_visual_code_block(
                language.as_deref(),
                &code,
                frame,
                ctx,
                presentation,
                source,
                fresh_shape_id,
            );
            Ok(())
        }
        other => emit_visual_block(other, frame, ctx, presentation, source, fresh_shape_id),
    }
}

fn has_metric_digit(text: &str) -> bool {
    text.chars().any(|c| c.is_ascii_digit() || ('０'..='９').contains(&c))
}

fn has_metric_unit(text: &str) -> bool {
    const INDICATORS: &[&str] = &[
        "%", "％", "pt", "PT", "倍", "万", "億", "兆", "件", "人", "枚", "個", "割", "円", "社",
        "団体", "自治体", "府省庁", "資格", "箇所", "ms", "x", "X", "GB", "TB", "bps", "+", "▲",
    ];
    INDICATORS.iter().any(|u| text.contains(u))
}

/// Highlight short bold numeric KPI tokens (`**10.5万人**`, `**99%**`, `**約11倍**`)
/// with the active theme's primary accent color and a modest size boost.
fn emphasize_numeric_bold_runs(paragraphs: &mut [Paragraph], accent: Rgb) {
    for p in paragraphs {
        for r in &mut p.runs {
            let trimmed = r.text.trim();
            if r.style.bold == Some(true)
                && !trimmed.is_empty()
                && trimmed.chars().count() <= 24
                && has_metric_digit(trimmed)
                && has_metric_unit(trimmed)
            {
                r.style.color = Some(accent);
                let base = r.style.font_size.unwrap_or(1150);
                r.style.font_size = Some((base * 118 / 100).min(1850));
            }
        }
    }
}

/// Extract `(base_name, Some(reading))` from either `{漢字|かな}` literals
/// or `convert_flow_paragraph` ruby runs (`baseline > 0` with `"(reading)"`).
fn extract_profile_name_and_reading(para: &Paragraph) -> (String, Option<String>) {
    let has_baseline_ruby = para.runs.iter().any(|r| r.style.baseline > 0);
    if has_baseline_ruby {
        let mut base = String::new();
        let mut readings = Vec::new();
        for r in &para.runs {
            if r.style.baseline > 0 {
                let inner = r
                    .text
                    .trim()
                    .strip_prefix('(')
                    .and_then(|s| s.strip_suffix(')'))
                    .unwrap_or(r.text.trim());
                if !inner.is_empty() {
                    readings.push(inner.to_string());
                }
            } else {
                base.push_str(&r.text);
            }
        }
        let base_clean = base.trim().to_string();
        let reading = (!readings.is_empty()).then(|| readings.join(" "));
        return (base_clean, reading);
    }
    parse_ruby_name_and_reading(&para.text())
}
/// Parse `{漢字|かな}` ruby tokens into `(base_name, Some(reading))`.
fn parse_ruby_name_and_reading(raw: &str) -> (String, Option<String>) {
    let mut base = String::new();
    let mut reading = String::new();
    let mut has_ruby = false;
    let mut rest = raw;
    while let Some(open) = rest.find('{') {
        base.push_str(&rest[..open]);
        reading.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        if let Some(close) = after.find('}')
            && let Some((b, r)) = after[..close].split_once('|')
            && !b.is_empty()
            && !r.is_empty()
        {
            has_ruby = true;
            base.push_str(b);
            reading.push_str(r);
            rest = &after[close + 1..];
        } else {
            base.push('{');
            reading.push('{');
            rest = after;
        }
    }
    base.push_str(rest);
    reading.push_str(rest);
    let base_clean = base.trim().to_string();
    let reading_clean = reading.trim().to_string();
    if has_ruby && !reading_clean.is_empty() {
        (base_clean, Some(reading_clean))
    } else {
        (raw.trim().to_string(), None)
    }
}

fn append_block_to_paras(block: RichBlock<'_>, out: &mut Vec<Paragraph>) {
    match block {
        RichBlock::Text(ps) | RichBlock::Quote { paragraphs: ps } | RichBlock::Callout { paragraphs: ps, .. } => {
            out.extend(ps);
        }
        RichBlock::DisplayMath { paragraph } => out.push(paragraph),
        RichBlock::Code { code, .. } => {
            out.push(Paragraph {
                runs: vec![Run {
                    text: code,
                    style: RunStyle::default(),
                }],
                ..Paragraph::default()
            });
        }
        _ => {}
    }
}

fn extract_picture_caption(alt_text: &ibis_doc_model::AltText) -> Option<String> {
    let desc = alt_text.description.trim();
    if !desc.is_empty() && !desc.starts_with("__") {
        return Some(desc.to_string());
    }
    let title = alt_text.title.trim();
    if !title.is_empty() && !title.starts_with("__") {
        return Some(title.to_string());
    }
    None
}

// ============================================================================
// 1. Policy Brief (`_layout: policy-brief` or auto on `_sidebar` + 2 sections + visual)
// ============================================================================

pub(super) fn looks_like_policy_brief(
    ctx: &AutoLayoutContext<'_>,
    blocks: &[RichBlock<'_>],
) -> bool {
    if ctx.sidebar.is_none() {
        return false;
    }
    let mut section_count = 0usize;
    let mut visual_count = 0usize;
    for b in blocks {
        if is_visual_or_diagram(b) {
            visual_count += 1;
            continue;
        }
        match b {
            RichBlock::Subheading { .. } => section_count += 1,
            RichBlock::Text(_) | RichBlock::Quote { .. } | RichBlock::Callout { .. } | RichBlock::DisplayMath { .. } => {
                if section_count == 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    section_count == 2 && visual_count >= 1
}

#[inline(never)]
pub(super) fn layout_policy_brief<'a>(
    blocks: Vec<RichBlock<'a>>,
    content_rect: EmuRect,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    source: &mut Source,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Result<Option<Vec<RichBlock<'a>>>, crate::Error> {
    if !blocks.iter().any(|b| matches!(b, RichBlock::Subheading { .. })) {
        return Ok(Some(blocks));
    }
    let mut sections: Vec<(Paragraph, Vec<Paragraph>)> = Vec::new();
    let mut visuals: Vec<RichBlock<'a>> = Vec::new();

    for b in blocks {
        if is_visual_or_diagram(&b) {
            visuals.push(b);
            continue;
        }
        match b {
            RichBlock::Subheading { paragraph, .. } => {
                sections.push((paragraph, Vec::new()));
            }
            other => {
                if let Some((_, body)) = sections.last_mut() {
                    append_block_to_paras(other, body);
                } else {
                    sections.push((Paragraph::default(), Vec::new()));
                    if let Some((_, body)) = sections.last_mut() {
                        append_block_to_paras(other, body);
                    }
                }
            }
        }
    }

    let idx = ctx.slide_index;
    let slide_size = ctx.slide_size;
    let palette = ctx.palette;

    let has_visuals = !visuals.is_empty();
    let gap_x = scale_x(220_000, slide_size);
    let left_w = if has_visuals {
        content_rect.width * 47 / 100
    } else {
        content_rect.width
    };

    let n = sections.len();
    let row_gap = if n > 1 { scale_y(130_000, slide_size) } else { 0 };
    let usable_h = (content_rect.height - row_gap * (n as i64 - 1)).max(800_000);
    let weights: Vec<i64> = sections
        .iter()
        .map(|(_, body)| (body.len() as i64).clamp(2, 6))
        .collect();
    let total_w: i64 = weights.iter().sum::<i64>().max(1);

    let mut cur_y = content_rect.y;
    for (s_idx, ((mut head, mut body), weight)) in sections.into_iter().zip(weights).enumerate() {
        let band_h = if s_idx + 1 == n {
            (content_rect.y + content_rect.height - cur_y).max(600_000)
        } else {
            ((usable_h * weight) / total_w).clamp(usable_h * 34 / 100, usable_h * 64 / 100)
        };
        let hdr_h = scale_y(320_000, slide_size).min(band_h * 35 / 100);
        let is_past = s_idx == 0 && n >= 2;
        let hdr_bg = if is_past {
            if palette.is_dark {
                palette.surface_subtle
            } else {
                blend_rgb(palette.surface, palette.primary, 13)
            }
        } else {
            palette.primary
        };
        let hdr_fg = if is_past { palette.primary } else { Rgb::WHITE };

        head.align = Some(TextAlign::Left);
        head.space_before = 0;
        head.space_after = 0;
        for r in &mut head.runs {
            r.style.font_size = Some(1250);
            r.style.bold = Some(true);
            r.style.font = palette.heading_font.clone();
            r.style.color = Some(hdr_fg);
        }
        let hdr_insets = Insets {
            left: 110_000,
            right: 110_000,
            top: 25_000,
            bottom: 25_000,
        };
        let mut head_paras = vec![head];
        autofit_paragraphs(&mut head_paras, left_w, hdr_h, hdr_insets, 950);
        let mut hdr_shape = AutoShape::new(
            Geometry::Rect,
            Fill::Solid(Color::opaque(hdr_bg)),
            None,
        );
        hdr_shape.text = Some(make_text_body(head_paras, VerticalAnchor::Middle, hdr_insets));
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(content_rect.x, cur_y, left_w, hdr_h),
            ShapeKind::Auto(hdr_shape),
        ));

        let body_y = cur_y + hdr_h;
        let body_h = (band_h - hdr_h).max(320_000);
        let body_bg = if palette.is_dark {
            palette.surface_subtle
        } else {
            blend_rgb(palette.surface, palette.primary, 3)
        };
        for p in &mut body {
            p.space_before = 0;
            p.space_after = 90;
            for r in &mut p.runs {
                if r.style.color.is_none() || r.style.color == Some(palette.primary) {
                    r.style.color = Some(palette.text);
                }
                let cur = r.style.font_size.unwrap_or(1200);
                r.style.font_size = Some(cur.clamp(1050, 1250));
            }
        }
        emphasize_numeric_bold_runs(&mut body, palette.primary);
        let body_insets = Insets {
            left: 110_000,
            right: 110_000,
            top: 70_000,
            bottom: 70_000,
        };
        autofit_paragraphs(&mut body, left_w, body_h, body_insets, 880);
        let mut body_card = AutoShape::new(
            Geometry::Rect,
            Fill::Solid(Color::opaque(body_bg)),
            Some(solid_stroke(palette.card_border, 6_350)),
        );
        body_card.text = Some(make_text_body(body, VerticalAnchor::Top, body_insets));
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(content_rect.x, body_y, left_w, body_h),
            ShapeKind::Auto(body_card),
        ));

        cur_y += band_h + row_gap;
    }

    if has_visuals {
        let right_x = content_rect.x + left_w + gap_x;
        let right_w = (content_rect.width - left_w - gap_x).max(1_000_000);
        let v_count = visuals.len().min(3);
        let v_gap = if v_count > 1 { scale_y(140_000, slide_size) } else { 0 };
        let cell_h = ((content_rect.height - v_gap * (v_count as i64 - 1)) / v_count as i64).max(500_000);
        for (v_idx, v) in visuals.into_iter().take(3).enumerate() {
            let vy = content_rect.y + (v_idx as i64) * (cell_h + v_gap);
            let frame = EmuRect::new(right_x, vy, right_w, cell_h);
            emit_any_visual(v, frame, ctx, presentation, source, fresh_shape_id)?;
        }
    }

    Ok(None)
}

// ============================================================================
// 2. Point Rows (`_layout: point-rows`)
// ============================================================================

#[inline(never)]
pub(super) fn layout_point_rows<'a>(
    blocks: Vec<RichBlock<'a>>,
    content_rect: EmuRect,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    source: &mut Source,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Result<Option<Vec<RichBlock<'a>>>, crate::Error> {
    struct PointRow<'r> {
        heading: Paragraph,
        body: Vec<Paragraph>,
        visual: Option<RichBlock<'r>>,
    }

    if !blocks.iter().any(|b| matches!(b, RichBlock::Subheading { .. })) {
        return Ok(Some(blocks));
    }

    let mut rows: Vec<PointRow<'a>> = Vec::new();
    for b in blocks {
        match b {
            RichBlock::Subheading { paragraph, .. } => {
                rows.push(PointRow {
                    heading: paragraph,
                    body: Vec::new(),
                    visual: None,
                });
            }
            other if is_visual_or_diagram(&other) => {
                if let Some(cur) = rows.last_mut()
                    && cur.visual.is_none()
                {
                    cur.visual = Some(other);
                }
            }
            other => {
                if let Some(cur) = rows.last_mut() {
                    append_block_to_paras(other, &mut cur.body);
                }
            }
        }
    }

    rows.truncate(4);
    if rows.is_empty() {
        return Ok(None);
    }

    let idx = ctx.slide_index;
    let slide_size = ctx.slide_size;
    let palette = ctx.palette;
    let n = rows.len();
    let any_visual = rows.iter().any(|r| r.visual.is_some());

    let gap_y = if n > 1 { scale_y(140_000, slide_size) } else { 0 };
    let row_h = ((content_rect.height - gap_y * (n as i64 - 1)) / n as i64).max(750_000);
    let gap_x = scale_x(180_000, slide_size);
    let (left_w, mid_w, right_w) = if any_visual {
        let lw = content_rect.width * 24 / 100;
        let rw = content_rect.width * 29 / 100;
        let mw = (content_rect.width - lw - rw - gap_x * 2).max(1_500_000);
        (lw, mw, rw)
    } else {
        let lw = content_rect.width * 29 / 100;
        let mw = (content_rect.width - lw - gap_x).max(1_500_000);
        (lw, mw, 0)
    };

    for (r_idx, mut row) in rows.into_iter().enumerate() {
        let ry = content_rect.y + (r_idx as i64) * (row_h + gap_y);
        let is_primary = r_idx == 0;
        let card_fill = if is_primary {
            palette.primary
        } else if palette.is_dark {
            palette.surface_subtle
        } else {
            ctx.pres_profile.surface_warm
        };
        let card_stroke = (!is_primary).then(|| solid_stroke(palette.card_border, 9_525));
        let head_fg = if is_primary { Rgb::WHITE } else { palette.text };

        row.heading.align = Some(TextAlign::Center);
        row.heading.space_before = 0;
        row.heading.space_after = 0;
        for r in &mut row.heading.runs {
            r.style.font_size = Some(1400);
            r.style.bold = Some(true);
            r.style.font = palette.heading_font.clone();
            r.style.color = Some(head_fg);
        }
        let card_insets = Insets {
            left: 110_000,
            right: 110_000,
            top: 60_000,
            bottom: 60_000,
        };
        let mut head_paras = vec![row.heading];
        autofit_paragraphs(&mut head_paras, left_w, row_h, card_insets, 950);
        let mut head_card = AutoShape::new(
            Geometry::RoundRect { radius: 8_000 },
            Fill::Solid(Color::opaque(card_fill)),
            card_stroke,
        );
        head_card.text = Some(make_text_body(head_paras, VerticalAnchor::Middle, card_insets));
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(content_rect.x, ry, left_w, row_h),
            ShapeKind::Auto(head_card),
        ));

        // Middle bullets (`✓`) and footnotes (`※`)
        let mid_x = content_rect.x + left_w + gap_x;
        let mut body_paras = Vec::with_capacity(row.body.len());
        for mut p in row.body {
            let plain = p.text();
            let trimmed = plain.trim();
            if trimmed.starts_with('※') {
                p.bullet = None;
                p.margin_left = 0;
                p.indent = 0;
                p.space_before = 40;
                p.space_after = 30;
                for r in &mut p.runs {
                    r.style.font_size = Some(900);
                    r.style.color = Some(palette.muted);
                }
                body_paras.push(p);
                continue;
            }
            p.bullet = None;
            p.margin_left = 0;
            p.indent = 0;
            p.space_before = 0;
            p.space_after = 80;
            for r in &mut p.runs {
                if r.style.color.is_none() || r.style.color == Some(palette.primary) {
                    r.style.color = Some(palette.text);
                }
                r.style.font_size = Some(r.style.font_size.unwrap_or(1180).clamp(1050, 1250));
            }
            let already_checked = trimmed.starts_with('✓') || trimmed.starts_with('✔');
            if !already_checked && !trimmed.is_empty() {
                p.runs.insert(
                    0,
                    Run {
                        text: "✓ ".to_string(),
                        style: RunStyle {
                            font_size: Some(1180),
                            bold: Some(true),
                            color: Some(palette.primary),
                            ..RunStyle::default()
                        },
                    },
                );
            }
            body_paras.push(p);
        }
        emphasize_numeric_bold_runs(&mut body_paras, palette.primary);
        let mid_insets = Insets {
            left: 40_000,
            right: 40_000,
            top: 30_000,
            bottom: 30_000,
        };
        autofit_paragraphs(&mut body_paras, mid_w, row_h, mid_insets, 850);
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(mid_x, ry, mid_w, row_h),
            ShapeKind::TextBox(make_text_body(body_paras, VerticalAnchor::Middle, mid_insets)),
        ));

        // Optional Right visual + `▲` caption
        if let Some(vis) = row.visual {
            let right_x = mid_x + mid_w + gap_x;
            let caption = match &vis {
                RichBlock::Picture { alt_text, .. } => extract_picture_caption(alt_text),
                _ => None,
            };
            if let Some(cap) = caption {
                let cap_h = scale_y(250_000, slide_size).min(row_h * 28 / 100);
                let vis_h = (row_h - cap_h - 30_000).max(260_000);
                emit_any_visual(
                    vis,
                    EmuRect::new(right_x, ry, right_w, vis_h),
                    ctx,
                    presentation,
                    source,
                    fresh_shape_id,
                )?;
                let cap_text = if cap.starts_with('▲') {
                    cap
                } else {
                    format!("▲ {cap}")
                };
                let mut cap_paras = vec![Paragraph {
                    align: Some(TextAlign::Left),
                    runs: vec![Run {
                        text: cap_text,
                        style: RunStyle {
                            font_size: Some(900),
                            color: Some(palette.muted),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                }];
                let cap_insets = Insets::default();
                autofit_paragraphs(&mut cap_paras, right_w, cap_h, cap_insets, 750);
                presentation.slides[idx].shapes.push(Shape::new(
                    fresh_shape_id(),
                    EmuRect::new(right_x, ry + vis_h + 30_000, right_w, cap_h),
                    ShapeKind::TextBox(make_text_body(cap_paras, VerticalAnchor::Top, cap_insets)),
                ));
            } else {
                emit_any_visual(
                    vis,
                    EmuRect::new(right_x, ry, right_w, row_h),
                    ctx,
                    presentation,
                    source,
                    fresh_shape_id,
                )?;
            }
        }
    }

    Ok(None)
}

// ============================================================================
// 3. Speaker Profile (`_layout: profile`)
// ============================================================================

#[inline(never)]
pub(super) fn layout_profile<'a>(
    blocks: Vec<RichBlock<'a>>,
    content_rect: EmuRect,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Result<Option<Vec<RichBlock<'a>>>, crate::Error> {
    let mut portrait: Option<(ibis_doc_model::MediaId, ibis_doc_model::EmuSize, &ibis_doc_model::AltText)> =
        None;
    let mut name_para: Option<Paragraph> = None;
    let mut role_lines: Vec<String> = Vec::new();
    let mut pill_heading: Option<String> = None;
    let mut pills: Vec<String> = Vec::new();

    let mut seen_pill_section = false;
    for b in &blocks {
        match b {
            RichBlock::Picture { media, size, alt_text } if portrait.is_none() => {
                portrait = Some((*media, *size, alt_text));
            }
            RichBlock::Subheading { paragraph, .. } => {
                let t = paragraph.text().trim().to_string();
                if name_para.is_none() {
                    name_para = Some(paragraph.clone());
                } else if !seen_pill_section {
                    seen_pill_section = true;
                    pill_heading = Some(t);
                }
            }
            RichBlock::Text(ps) => {
                for p in ps {
                    let t = p.text().trim().to_string();
                    if t.is_empty() {
                        continue;
                    }
                    if name_para.is_none() {
                        name_para = Some(p.clone());
                    } else if p.bullet.is_some() || seen_pill_section {
                        seen_pill_section = true;
                        pills.push(t);
                    } else {
                        role_lines.push(t);
                    }
                }
            }
            _ => {}
        }
    }

    let Some(raw_name_para) = name_para else {
        return Ok(Some(blocks));
    };
    let (base_name, reading) = extract_profile_name_and_reading(&raw_name_para);
    let idx = ctx.slide_index;
    let slide_size = ctx.slide_size;
    let palette = ctx.palette;

    let left_w = content_rect.width * 33 / 100;
    let left_rect = EmuRect::new(
        content_rect.x,
        content_rect.y,
        left_w,
        content_rect.height * 86 / 100,
    );
    if let Some((media, size, alt_text)) = portrait {
        let is_svg = presentation
            .media(media)
            .is_some_and(|m| m.format == ibis_doc_model::MediaFormat::Svg);
        let frame = fit_picture_in_rect(size, left_rect, if is_svg { 2.2 } else { 1.0 });
        presentation.slides[idx]
            .shapes
            .push(make_picture_shape(fresh_shape_id(), frame, media, alt_text));
    } else {
        let initial: String = base_name.chars().take(1).collect();
        let mut monogram = AutoShape::new(
            Geometry::RoundRect { radius: 14_000 },
            Fill::Solid(Color::opaque(palette.surface_subtle)),
            Some(solid_stroke(palette.card_border, 9_525)),
        );
        monogram.text = Some(make_text_body(
            vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: initial,
                    style: RunStyle {
                        font_size: Some(6400),
                        bold: Some(true),
                        font: palette.heading_font.clone(),
                        color: Some(palette.primary),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Middle,
            Insets::default(),
        ));
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            left_rect,
            ShapeKind::Auto(monogram),
        ));
    }

    let gap_x = scale_x(360_000, slide_size);
    let right_x = content_rect.x + left_w + gap_x;
    let right_w = (content_rect.width - left_w - gap_x).max(2_000_000);
    let mut cur_y = content_rect.y;

    let name_h = scale_y(760_000, slide_size);
    let mut name_paras = vec![Paragraph {
        runs: vec![Run {
            text: base_name,
            style: RunStyle {
                font_size: Some(3600),
                bold: Some(true),
                font: palette.heading_font.clone(),
                color: Some(palette.text),
                ..RunStyle::default()
            },
        }],
        ..Paragraph::default()
    }];
    autofit_paragraphs(&mut name_paras, right_w, name_h, Insets::default(), 2000);
    presentation.slides[idx].shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(right_x, cur_y, right_w, name_h),
        ShapeKind::TextBox(make_text_body(name_paras, VerticalAnchor::Middle, Insets::default())),
    ));
    cur_y += name_h;

    if let Some(read_str) = reading {
        let read_h = scale_y(280_000, slide_size);
        let mut read_paras = vec![Paragraph {
            runs: vec![Run {
                text: read_str,
                style: RunStyle {
                    font_size: Some(1150),
                    color: Some(palette.muted),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut read_paras, right_w, read_h, Insets::default(), 850);
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(right_x, cur_y, right_w, read_h),
            ShapeKind::TextBox(make_text_body(read_paras, VerticalAnchor::Middle, Insets::default())),
        ));
        cur_y += read_h + scale_y(40_000, slide_size);
    }

    if !role_lines.is_empty() {
        let role_h = scale_y(440_000, slide_size);
        let mut role_paras: Vec<Paragraph> = role_lines
            .into_iter()
            .map(|line| Paragraph {
                space_after: 40,
                runs: vec![Run {
                    text: line,
                    style: RunStyle {
                        font_size: Some(1750),
                        bold: Some(true),
                        font: palette.heading_font.clone(),
                        color: Some(palette.primary),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            })
            .collect();
        autofit_paragraphs(&mut role_paras, right_w, role_h, Insets::default(), 1100);
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(right_x, cur_y, right_w, role_h),
            ShapeKind::TextBox(make_text_body(role_paras, VerticalAnchor::Middle, Insets::default())),
        ));
        cur_y += role_h + scale_y(80_000, slide_size);
    }

    // Thin horizontal hairline (`text: None`)
    presentation.slides[idx].shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(right_x, cur_y, right_w, 22_000),
        ShapeKind::Auto(AutoShape::new(
            Geometry::Rect,
            Fill::Solid(Color::opaque(palette.card_border)),
            None,
        )),
    ));
    cur_y += scale_y(110_000, slide_size);

    if let Some(sec_hdr) = pill_heading {
        let hdr_h = scale_y(300_000, slide_size);
        let mut hdr_paras = vec![Paragraph {
            runs: vec![Run {
                text: sec_hdr,
                style: RunStyle {
                    font_size: Some(1250),
                    bold: Some(true),
                    color: Some(palette.muted),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut hdr_paras, right_w, hdr_h, Insets::default(), 900);
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(right_x, cur_y, right_w, hdr_h),
            ShapeKind::TextBox(make_text_body(hdr_paras, VerticalAnchor::Middle, Insets::default())),
        ));
        cur_y += hdr_h + scale_y(70_000, slide_size);
    }

    if !pills.is_empty() {
        let rem_h = (content_rect.y + content_rect.height - cur_y).max(400_000);
        let cols = 2i64;
        let rows = (pills.len().div_ceil(2)) as i64;
        let p_gap_x = scale_x(130_000, slide_size);
        let p_gap_y = scale_y(100_000, slide_size);
        let pill_w = (right_w - p_gap_x) / cols;
        let pill_h = ((rem_h - p_gap_y * (rows - 1).max(0)) / rows).clamp(320_000, 520_000);
        let pill_insets = Insets {
            left: 90_000,
            right: 90_000,
            top: 25_000,
            bottom: 25_000,
        };
        for (p_idx, text) in pills.into_iter().enumerate() {
            let col = (p_idx as i64) % cols;
            let row = (p_idx as i64) / cols;
            let py = cur_y + row * (pill_h + p_gap_y);
            if py + pill_h > content_rect.y + content_rect.height + 20_000 {
                break;
            }
            let mut pill_paras = vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text,
                    style: RunStyle {
                        font_size: Some(1150),
                        bold: Some(true),
                        color: Some(palette.text),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }];
            autofit_paragraphs(&mut pill_paras, pill_w, pill_h, pill_insets, 800);
            let mut pill = AutoShape::new(
                Geometry::RoundRect { radius: 8_000 },
                Fill::Solid(Color::opaque(palette.surface_subtle)),
                Some(solid_stroke(palette.card_border, 9_525)),
            );
            pill.text = Some(make_text_body(pill_paras, VerticalAnchor::Middle, pill_insets));
            presentation.slides[idx].shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(right_x + col * (pill_w + p_gap_x), py, pill_w, pill_h),
                ShapeKind::Auto(pill),
            ));
        }
    }

    Ok(None)
}

// ============================================================================
// 4. Mission / Vision / Values (`_layout: mvv`)
// ============================================================================

#[inline(never)]
pub(super) fn layout_mvv<'a>(
    blocks: Vec<RichBlock<'a>>,
    content_rect: EmuRect,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Result<Option<Vec<RichBlock<'a>>>, crate::Error> {
    if blocks.iter().filter(|b| matches!(b, RichBlock::Subheading { .. })).count() < 2 {
        return Ok(Some(blocks));
    }
    let mut groups: Vec<(Paragraph, Vec<Paragraph>)> = Vec::new();
    for b in blocks {
        match b {
            RichBlock::Subheading { paragraph, .. } => {
                groups.push((paragraph, Vec::new()));
            }
            other => {
                if let Some((_, body)) = groups.last_mut() {
                    append_block_to_paras(other, body);
                }
            }
        }
    }

    let idx = ctx.slide_index;
    let slide_size = ctx.slide_size;
    let palette = ctx.palette;

    let mut iter = groups.into_iter();
    let (mut mission_head, mission_body) = iter.next().unwrap();
    let right_groups: Vec<(Paragraph, Vec<Paragraph>)> = iter.collect();

    let gap_x = scale_x(300_000, slide_size);
    let left_w = content_rect.width * 42 / 100;
    let right_x = content_rect.x + left_w + gap_x;
    let right_w = (content_rect.width - left_w - gap_x).max(1_500_000);

    // Left hero mission card backdrop (`text: None`)
    let card_bg = if palette.is_dark {
        palette.surface_subtle
    } else {
        ctx.pres_profile.surface_warm
    };
    let mut backdrop = AutoShape::new(
        Geometry::RoundRect { radius: 10_000 },
        Fill::Solid(Color::opaque(card_bg)),
        Some(solid_stroke(palette.card_border, 9_525)),
    );
    backdrop.shadow = Some(subtle_card_shadow(palette.is_dark));
    presentation.slides[idx].shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(content_rect.x, content_rect.y, left_w, content_rect.height),
        ShapeKind::Auto(backdrop),
    ));

    let mut mission_paras = Vec::new();
    mission_head.align = Some(TextAlign::Left);
    mission_head.space_before = 0;
    mission_head.space_after = 180;
    for r in &mut mission_head.runs {
        r.style.font_size = Some(1200);
        r.style.bold = Some(true);
        r.style.color = Some(palette.primary);
    }
    mission_paras.push(mission_head);

    for (p_idx, mut p) in mission_body.into_iter().enumerate() {
        p.bullet = None;
        p.margin_left = 0;
        p.indent = 0;
        p.space_before = 0;
        p.space_after = if p_idx == 0 { 200 } else { 100 };
        for r in &mut p.runs {
            if p_idx == 0 {
                r.style.font_size = Some(2400);
                r.style.bold = Some(true);
                r.style.font = palette.heading_font.clone();
                r.style.color = Some(palette.text);
            } else {
                r.style.font_size = Some(1200);
                r.style.color = Some(palette.muted);
            }
        }
        mission_paras.push(p);
    }
    let m_insets = Insets {
        left: 220_000,
        right: 220_000,
        top: 180_000,
        bottom: 180_000,
    };
    autofit_paragraphs(&mut mission_paras, left_w, content_rect.height, m_insets, 1050);
    presentation.slides[idx].shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(content_rect.x, content_rect.y, left_w, content_rect.height),
        ShapeKind::TextBox(make_text_body(mission_paras, VerticalAnchor::Middle, m_insets)),
    ));

    // Thin vertical divider (`text: None`)
    presentation.slides[idx].shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(
            content_rect.x + left_w + gap_x / 2,
            content_rect.y,
            18_000,
            content_rect.height,
        ),
        ShapeKind::Auto(AutoShape::new(
            Geometry::Rect,
            Fill::Solid(Color::opaque(palette.card_border)),
            None,
        )),
    ));

    // Right stacked Vision / Values sections
    let rn = right_groups.len();
    let r_gap = if rn > 1 { scale_y(160_000, slide_size) } else { 0 };
    let usable_h = (content_rect.height - r_gap * (rn as i64 - 1)).max(600_000);
    let weights: Vec<i64> = right_groups
        .iter()
        .map(|(_, b)| (b.len() as i64).clamp(1, 5))
        .collect();
    let total_w: i64 = weights.iter().sum::<i64>().max(1);
    let mut cur_y = content_rect.y;
    for (g_idx, ((mut g_head, g_body), w)) in right_groups.into_iter().zip(weights).enumerate() {
        let gh = if g_idx + 1 == rn {
            (content_rect.y + content_rect.height - cur_y).max(400_000)
        } else {
            ((usable_h * w) / total_w).max(400_000)
        };
        let hdr_h = scale_y(290_000, slide_size);
        g_head.space_before = 0;
        g_head.space_after = 0;
        for r in &mut g_head.runs {
            r.style.font_size = Some(1200);
            r.style.bold = Some(true);
            r.style.color = Some(palette.primary);
        }
        let mut h_paras = vec![g_head];
        autofit_paragraphs(&mut h_paras, right_w, hdr_h, Insets::default(), 950);
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(right_x, cur_y, right_w, hdr_h),
            ShapeKind::TextBox(make_text_body(h_paras, VerticalAnchor::Middle, Insets::default())),
        ));
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(right_x, cur_y + hdr_h, right_w, 18_000),
            ShapeKind::Auto(AutoShape::new(
                Geometry::Rect,
                Fill::Solid(Color::opaque(palette.primary)),
                None,
            )),
        ));

        let body_y = cur_y + hdr_h + scale_y(50_000, slide_size);
        let body_h = (gh - hdr_h - scale_y(50_000, slide_size)).max(240_000);
        let mut b_paras: Vec<Paragraph> = g_body
            .into_iter()
            .map(|mut p| {
                p.space_before = 0;
                p.space_after = 80;
                for r in &mut p.runs {
                    if r.style.color.is_none() || r.style.color == Some(palette.primary) {
                        r.style.color = Some(palette.text);
                    }
                    r.style.font_size = Some(r.style.font_size.unwrap_or(1150).clamp(1000, 1250));
                }
                p
            })
            .collect();
        autofit_paragraphs(&mut b_paras, right_w, body_h, Insets::default(), 880);
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(right_x, body_y, right_w, body_h),
            ShapeKind::TextBox(make_text_body(b_paras, VerticalAnchor::Top, Insets::default())),
        ));
        cur_y += gh + r_gap;
    }

    Ok(None)
}

// ============================================================================
// 5. Quote + Case Study (`_layout: quote-case`)
// ============================================================================

fn split_quote_attribution(mut paragraphs: Vec<Paragraph>) -> (Vec<Paragraph>, Option<String>) {
    if paragraphs.len() == 1 {
        let full: String = paragraphs[0].runs.iter().map(|r| r.text.as_str()).collect();
        let split_at = ["\n—", "\n―", "\n--", " — ", " ― ", " -- "]
            .iter()
            .filter_map(|sep| full.rfind(sep).map(|pos| (pos, sep.trim_start())))
            .next();
        if let Some((pos, _)) = split_at {
            let body_text = full[..pos].trim().to_string();
            let attr_text = full[pos..].trim().to_string();
            if !body_text.is_empty() && !attr_text.is_empty() {
                let base_style = paragraphs[0]
                    .runs
                    .first()
                    .map(|r| r.style.clone())
                    .unwrap_or_default();
                paragraphs = vec![Paragraph {
                    align: Some(TextAlign::Left),
                    runs: vec![Run { text: body_text, style: base_style }],
                    ..Paragraph::default()
                }];
                return (paragraphs, Some(attr_text));
            }
        }
    }
    (paragraphs, None)
}

#[inline(never)]
pub(super) fn layout_quote_case<'a>(
    blocks: Vec<RichBlock<'a>>,
    content_rect: EmuRect,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Result<Option<Vec<RichBlock<'a>>>, crate::Error> {
    let has_any_quote_or_text = blocks.iter().any(|b| {
        matches!(
            b,
            RichBlock::Quote { .. } | RichBlock::Text(_) | RichBlock::Callout { .. }
        )
    });
    if !has_any_quote_or_text {
        return Ok(Some(blocks));
    }

    let mut photo: Option<(ibis_doc_model::MediaId, ibis_doc_model::EmuSize, &ibis_doc_model::AltText)> =
        None;
    let mut quote_paras: Option<Vec<Paragraph>> = None;
    let mut ref_sections: Vec<(Paragraph, Vec<Paragraph>)> = Vec::new();

    for b in blocks {
        match b {
            RichBlock::Picture { media, size, alt_text } if photo.is_none() && ref_sections.is_empty() => {
                photo = Some((media, size, alt_text));
            }
            RichBlock::Quote { paragraphs } if quote_paras.is_none() && ref_sections.is_empty() => {
                quote_paras = Some(paragraphs);
            }
            RichBlock::Subheading { paragraph, .. } => {
                ref_sections.push((paragraph, Vec::new()));
            }
            other => {
                if let Some((_, body)) = ref_sections.last_mut() {
                    append_block_to_paras(other, body);
                } else if quote_paras.is_none() {
                    let mut ps = Vec::new();
                    append_block_to_paras(other, &mut ps);
                    if !ps.is_empty() {
                        quote_paras = Some(ps);
                    }
                }
            }
        }
    }

    let Some(raw_quote) = quote_paras else {
        return Ok(None);
    };

    let idx = ctx.slide_index;
    let slide_size = ctx.slide_size;
    let palette = ctx.palette;

    let has_refs = !ref_sections.is_empty();
    let ref_gap = if has_refs { scale_y(160_000, slide_size) } else { 0 };
    let top_h = if has_refs {
        content_rect.height * 54 / 100
    } else {
        content_rect.height
    };

    // Top zone: optional left photo + right oversized `“` quote
    let quote_rect = if let Some((media, size, alt_text)) = photo {
        let photo_w = content_rect.width * 40 / 100;
        let gap_x = scale_x(260_000, slide_size);
        let photo_rect = EmuRect::new(content_rect.x, content_rect.y, photo_w, top_h);
        let is_svg = presentation
            .media(media)
            .is_some_and(|m| m.format == ibis_doc_model::MediaFormat::Svg);
        let fitted = fit_picture_in_rect(size, photo_rect, if is_svg { 2.0 } else { 1.0 });
        presentation.slides[idx]
            .shapes
            .push(make_picture_shape(fresh_shape_id(), fitted, media, alt_text));
        EmuRect::new(
            content_rect.x + photo_w + gap_x,
            content_rect.y,
            (content_rect.width - photo_w - gap_x).max(1_500_000),
            top_h,
        )
    } else {
        content_rect.with_height(top_h)
    };

    let glyph_w = scale_x(560_000, slide_size);
    let glyph_h = scale_y(900_000, slide_size).min(quote_rect.height);
    let glyph_insets = Insets {
        left: 0,
        right: 0,
        top: 0,
        bottom: 0,
    };
    presentation.slides[idx].shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(quote_rect.x, quote_rect.y, glyph_w, glyph_h),
        ShapeKind::TextBox(make_text_body(
            vec![Paragraph {
                runs: vec![Run {
                    text: "“".to_string(),
                    style: RunStyle {
                        font_size: Some(4000),
                        bold: Some(true),
                        color: Some(palette.primary),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Top,
            glyph_insets,
        )),
    ));

    let (mut body_paras, attr) = split_quote_attribution(raw_quote);
    for p in &mut body_paras {
        p.space_before = 0;
        p.space_after = 90;
        for r in &mut p.runs {
            r.style.italic = None;
            r.style.color = Some(palette.text);
            r.style.font_size = Some(r.style.font_size.unwrap_or(1450).clamp(1200, 1650));
        }
    }
    let text_x = quote_rect.x + glyph_w + scale_x(60_000, slide_size);
    let text_w = (quote_rect.width - glyph_w - scale_x(60_000, slide_size)).max(1_200_000);
    let attr_h = if attr.is_some() { scale_y(300_000, slide_size) } else { 0 };
    let body_h = (quote_rect.height - attr_h - 40_000).max(400_000);
    let q_insets = Insets {
        left: 20_000,
        right: 40_000,
        top: 60_000,
        bottom: 40_000,
    };
    autofit_paragraphs(&mut body_paras, text_w, body_h, q_insets, 1000);
    presentation.slides[idx].shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(text_x, quote_rect.y, text_w, body_h),
        ShapeKind::TextBox(make_text_body(body_paras, VerticalAnchor::Middle, q_insets)),
    ));

    if let Some(attr_text) = attr {
        let mut attr_paras = vec![Paragraph {
            align: Some(TextAlign::Right),
            runs: vec![Run {
                text: attr_text,
                style: RunStyle {
                    font_size: Some(1050),
                    color: Some(palette.muted),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut attr_paras, text_w, attr_h, Insets::default(), 800);
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(text_x, quote_rect.y + body_h + 40_000, text_w, attr_h),
            ShapeKind::TextBox(make_text_body(attr_paras, VerticalAnchor::Middle, Insets::default())),
        ));
    }

    // Bottom reference / case-study cards (up to 2)
    if has_refs {
        ref_sections.truncate(2);
        let rn = ref_sections.len() as i64;
        let ref_y = content_rect.y + top_h + ref_gap;
        let ref_h = (content_rect.height - top_h - ref_gap).max(500_000);
        let col_gap = if rn > 1 { scale_x(COLUMN_GAP, slide_size) } else { 0 };
        let card_w = (content_rect.width - col_gap * (rn - 1)) / rn;

        for (r_idx, (mut r_head, r_body)) in ref_sections.into_iter().enumerate() {
            let cx = content_rect.x + (r_idx as i64) * (card_w + col_gap);
            let mut card_paras = Vec::new();
            r_head.space_before = 0;
            r_head.space_after = 90;
            for r in &mut r_head.runs {
                r.style.font_size = Some(1300);
                r.style.bold = Some(true);
                r.style.color = Some(palette.primary);
            }
            card_paras.push(r_head);
            for mut p in r_body {
                p.space_before = 0;
                p.space_after = 60;
                for r in &mut p.runs {
                    if r.style.color.is_none() || r.style.color == Some(palette.primary) {
                        r.style.color = Some(palette.text);
                    }
                    r.style.font_size = Some(r.style.font_size.unwrap_or(1100).clamp(950, 1200));
                }
                card_paras.push(p);
            }
            let c_insets = Insets {
                left: 140_000,
                right: 140_000,
                top: 90_000,
                bottom: 90_000,
            };
            autofit_paragraphs(&mut card_paras, card_w, ref_h, c_insets, 850);
            let mut card = AutoShape::new(
                Geometry::RoundRect { radius: 8_000 },
                Fill::Solid(Color::opaque(palette.surface_subtle)),
                Some(solid_stroke(palette.card_border, 9_525)),
            );
            card.text = Some(make_text_body(card_paras, VerticalAnchor::Top, c_insets));
            presentation.slides[idx].shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(cx, ref_y, card_w, ref_h),
                ShapeKind::Auto(card),
            ));
        }
    }

    Ok(None)
}

// ============================================================================
// 6. Policy Clauses & Issue → Measure Pairs (`_layout: policy-clauses`)
// ============================================================================

fn looks_like_issue_label(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    text.contains("課題")
        || text.contains("ボトルネック")
        || text.contains("問題")
        || text.contains("現状")
        || lower.contains("issue")
        || lower.contains("challenge")
        || lower.contains("bottleneck")
}

fn looks_like_measure_label(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    text.contains("施策")
        || text.contains("対策")
        || text.contains("解決")
        || text.contains("対応")
        || lower.contains("measure")
        || lower.contains("action")
        || lower.contains("solution")
}

trait RectExt {
    fn with_height(self, height: Emu) -> Self;
}

impl RectExt for EmuRect {
    fn with_height(mut self, height: Emu) -> Self {
        self.height = height;
        self
    }
}

#[inline(never)]
pub(super) fn layout_policy_clauses<'a>(
    blocks: Vec<RichBlock<'a>>,
    content_rect: EmuRect,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Result<Option<Vec<RichBlock<'a>>>, crate::Error> {
    struct ClauseItem {
        title: Paragraph,
        body: Vec<Paragraph>,
    }
    struct MajorGroup {
        title: Paragraph,
        clauses: Vec<ClauseItem>,
    }

    if !blocks.iter().any(|b| matches!(b, RichBlock::Subheading { .. })) {
        return Ok(Some(blocks));
    }

    let has_h2 = blocks
        .iter()
        .any(|b| matches!(b, RichBlock::Subheading { level: 2, .. }));

    let mut groups: Vec<MajorGroup> = Vec::new();
    for b in blocks {
        match b {
            RichBlock::Subheading { level, paragraph } => {
                if !has_h2 || level <= 2 {
                    groups.push(MajorGroup {
                        title: paragraph,
                        clauses: Vec::new(),
                    });
                } else if let Some(cur) = groups.last_mut() {
                    cur.clauses.push(ClauseItem {
                        title: paragraph,
                        body: Vec::new(),
                    });
                }
            }
            other => {
                if let Some(cur) = groups.last_mut() {
                    if let Some(last_clause) = cur.clauses.last_mut() {
                        append_block_to_paras(other, &mut last_clause.body);
                    } else {
                        let mut ps = Vec::new();
                        append_block_to_paras(other, &mut ps);
                        if !ps.is_empty() {
                            cur.clauses.push(ClauseItem {
                                title: Paragraph::default(),
                                body: ps,
                            });
                        }
                    }
                }
            }
        }
    }

    groups.truncate(3);
    if groups.is_empty() {
        return Ok(None);
    }

    let idx = ctx.slide_index;
    let slide_size = ctx.slide_size;
    let palette = ctx.palette;

    // Mode B: Stacked Issue -> Measure rows when every group has paired challenge/measure sub-clauses
    let is_issue_measure = groups.iter().all(|g| {
        g.clauses.len() == 2
            && looks_like_issue_label(&g.clauses[0].title.text())
            && looks_like_measure_label(&g.clauses[1].title.text())
    });

    if is_issue_measure {
        let rn = groups.len();
        let row_gap = if rn > 1 { scale_y(160_000, slide_size) } else { 0 };
        let row_h = ((content_rect.height - row_gap * (rn as i64 - 1)) / rn as i64).max(900_000);
        let arrow_w = scale_x(320_000, slide_size);
        let card_gap = scale_x(80_000, slide_size);
        let left_w = (content_rect.width - arrow_w - card_gap * 2) * 42 / 100;
        let right_w = (content_rect.width - left_w - arrow_w - card_gap * 2).max(1_500_000);

        let issue_accent = if palette.is_dark { Rgb(0xF59E0B) } else { Rgb(0xB45309) };
        let issue_bg = if palette.is_dark {
            palette.surface_subtle
        } else {
            blend_rgb(palette.surface, issue_accent, 8)
        };
        let measure_bg = if palette.is_dark {
            palette.surface_subtle
        } else {
            blend_rgb(palette.surface, palette.primary, 7)
        };

        for (r_idx, mut grp) in groups.into_iter().enumerate() {
            let ry = content_rect.y + (r_idx as i64) * (row_h + row_gap);
            let hdr_h = scale_y(300_000, slide_size);
            grp.title.space_before = 0;
            grp.title.space_after = 0;
            for r in &mut grp.title.runs {
                r.style.font_size = Some(1350);
                r.style.bold = Some(true);
                r.style.font = palette.heading_font.clone();
                r.style.color = Some(palette.primary);
            }
            let mut h_paras = vec![grp.title];
            autofit_paragraphs(&mut h_paras, content_rect.width, hdr_h, Insets::default(), 950);
            presentation.slides[idx].shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(content_rect.x, ry, content_rect.width, hdr_h),
                ShapeKind::TextBox(make_text_body(h_paras, VerticalAnchor::Middle, Insets::default())),
            ));

            let body_y = ry + hdr_h + scale_y(40_000, slide_size);
            let body_h = (row_h - hdr_h - scale_y(40_000, slide_size)).max(450_000);
            let mut clauses_iter = grp.clauses.into_iter();
            let issue = clauses_iter.next().unwrap();
            let measure = clauses_iter.next().unwrap();

            for (c_idx, (mut item, x, w, accent, bg)) in [
                (issue, content_rect.x, left_w, issue_accent, issue_bg),
                (
                    measure,
                    content_rect.x + left_w + arrow_w + card_gap * 2,
                    right_w,
                    palette.primary,
                    measure_bg,
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let mut paras = Vec::new();
                item.title.space_before = 0;
                item.title.space_after = 70;
                for r in &mut item.title.runs {
                    r.style.font_size = Some(1150);
                    r.style.bold = Some(true);
                    r.style.color = Some(accent);
                }
                paras.push(item.title);
                for mut p in item.body {
                    p.space_before = 0;
                    p.space_after = 50;
                    for r in &mut p.runs {
                        if r.style.color.is_none() || r.style.color == Some(palette.primary) {
                            r.style.color = Some(palette.text);
                        }
                        r.style.font_size = Some(r.style.font_size.unwrap_or(1080).clamp(900, 1150));
                    }
                    paras.push(p);
                }
                emphasize_numeric_bold_runs(&mut paras[1..], palette.primary);
                let insets = Insets {
                    left: 110_000,
                    right: 110_000,
                    top: 70_000,
                    bottom: 70_000,
                };
                autofit_paragraphs(&mut paras, w, body_h, insets, 820);
                let mut card = AutoShape::new(
                    Geometry::RoundRect { radius: 8_000 },
                    Fill::Solid(Color::opaque(bg)),
                    Some(solid_stroke(accent, 12_700)),
                );
                card.text = Some(make_text_body(paras, VerticalAnchor::Top, insets));
                presentation.slides[idx].shapes.push(Shape::new(
                    fresh_shape_id(),
                    EmuRect::new(x, body_y, w, body_h),
                    ShapeKind::Auto(card),
                ));

                if c_idx == 0 {
                    let arrow_geom =
                        crate::geometry::preset("rightArrow").unwrap_or(Geometry::Rect);
                    let arrow_h = (body_h / 4).clamp(160_000, 320_000);
                    presentation.slides[idx].shapes.push(Shape::new(
                        fresh_shape_id(),
                        EmuRect::new(
                            content_rect.x + left_w + card_gap,
                            body_y + (body_h - arrow_h) / 2,
                            arrow_w,
                            arrow_h,
                        ),
                        ShapeKind::Auto(AutoShape::new(
                            arrow_geom,
                            Fill::Solid(Color::opaque(palette.primary)),
                            None,
                        )),
                    ));
                }
            }
        }
        return Ok(None);
    }

    // Mode A: 1–3 columns with solid primary header + stacked numbered sub-clause bands
    let cn = groups.len() as i64;
    let col_gap = if cn > 1 { scale_x(COLUMN_GAP, slide_size) } else { 0 };
    let col_w = (content_rect.width - col_gap * (cn - 1)) / cn;
    let col_hdr_h = scale_y(420_000, slide_size);
    let inner_pad = scale_x(90_000, slide_size);

    for (g_idx, mut grp) in groups.into_iter().enumerate() {
        let cx = content_rect.x + (g_idx as i64) * (col_w + col_gap);

        // Outer border backdrop (`text: None`)
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(cx, content_rect.y, col_w, content_rect.height),
            ShapeKind::Auto(AutoShape::new(
                Geometry::Rect,
                Fill::Solid(Color::opaque(palette.surface)),
                Some(solid_stroke(palette.primary, 12_700)),
            )),
        ));

        // Solid primary column header bar
        grp.title.align = Some(TextAlign::Center);
        grp.title.space_before = 0;
        grp.title.space_after = 0;
        for r in &mut grp.title.runs {
            r.style.font_size = Some(1300);
            r.style.bold = Some(true);
            r.style.font = palette.heading_font.clone();
            r.style.color = Some(Rgb::WHITE);
        }
        let h_insets = Insets {
            left: 100_000,
            right: 100_000,
            top: 30_000,
            bottom: 30_000,
        };
        let mut h_paras = vec![grp.title];
        autofit_paragraphs(&mut h_paras, col_w, col_hdr_h, h_insets, 900);
        let mut hdr_bar = AutoShape::new(
            Geometry::Rect,
            Fill::Solid(Color::opaque(palette.primary)),
            None,
        );
        hdr_bar.text = Some(make_text_body(h_paras, VerticalAnchor::Middle, h_insets));
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(cx, content_rect.y, col_w, col_hdr_h),
            ShapeKind::Auto(hdr_bar),
        ));

        let inner_x = cx + inner_pad;
        let inner_w = (col_w - inner_pad * 2).max(800_000);
        let start_y = content_rect.y + col_hdr_h + scale_y(90_000, slide_size);
        let avail_h = (content_rect.y + content_rect.height - start_y - scale_y(80_000, slide_size))
            .max(400_000);
        let kn = grp.clauses.len().max(1);
        let c_gap = if kn > 1 { scale_y(80_000, slide_size) } else { 0 };
        let usable_h = (avail_h - c_gap * (kn as i64 - 1)).max(300_000);
        let weights: Vec<i64> = grp
            .clauses
            .iter()
            .map(|c| (c.body.len() as i64).clamp(1, 5))
            .collect();
        let total_w: i64 = weights.iter().sum::<i64>().max(1);

        let mut cur_y = start_y;
        for (c_idx, (mut clause, w)) in grp.clauses.into_iter().zip(weights).enumerate() {
            let ch = if c_idx + 1 == kn {
                (start_y + avail_h - cur_y).max(260_000)
            } else {
                ((usable_h * w) / total_w).max(260_000)
            };
            let has_clause_title = !clause.title.text().trim().is_empty();
            let sub_hdr_h = if has_clause_title {
                scale_y(250_000, slide_size).min(ch * 38 / 100)
            } else {
                0
            };
            if has_clause_title {
                let tint = if palette.is_dark {
                    palette.surface_subtle
                } else {
                    blend_rgb(palette.surface, palette.primary, 13)
                };
                clause.title.space_before = 0;
                clause.title.space_after = 0;
                for r in &mut clause.title.runs {
                    r.style.font_size = Some(1080);
                    r.style.bold = Some(true);
                    r.style.color = Some(palette.primary);
                }
                let s_insets = Insets {
                    left: 80_000,
                    right: 80_000,
                    top: 15_000,
                    bottom: 15_000,
                };
                let mut s_paras = vec![clause.title];
                autofit_paragraphs(&mut s_paras, inner_w, sub_hdr_h, s_insets, 800);
                let mut sub_bar = AutoShape::new(
                    Geometry::Rect,
                    Fill::Solid(Color::opaque(tint)),
                    None,
                );
                sub_bar.text = Some(make_text_body(s_paras, VerticalAnchor::Middle, s_insets));
                presentation.slides[idx].shapes.push(Shape::new(
                    fresh_shape_id(),
                    EmuRect::new(inner_x, cur_y, inner_w, sub_hdr_h),
                    ShapeKind::Auto(sub_bar),
                ));
            }
            let body_y = cur_y + sub_hdr_h;
            let body_h = (ch - sub_hdr_h).max(180_000);
            for p in &mut clause.body {
                p.space_before = 0;
                p.space_after = 50;
                for r in &mut p.runs {
                    if r.style.color.is_none() || r.style.color == Some(palette.primary) {
                        r.style.color = Some(palette.text);
                    }
                    r.style.font_size = Some(r.style.font_size.unwrap_or(1050).clamp(850, 1120));
                }
            }
            emphasize_numeric_bold_runs(&mut clause.body, palette.primary);
            let b_insets = Insets {
                left: 80_000,
                right: 60_000,
                top: 35_000,
                bottom: 25_000,
            };
            autofit_paragraphs(&mut clause.body, inner_w, body_h, b_insets, 780);
            if !clause.body.is_empty() {
                presentation.slides[idx].shapes.push(Shape::new(
                    fresh_shape_id(),
                    EmuRect::new(inner_x, body_y, inner_w, body_h),
                    ShapeKind::TextBox(make_text_body(clause.body, VerticalAnchor::Top, b_insets)),
                ));
            }
            cur_y += ch + c_gap;
        }
    }

    Ok(None)
}

// ============================================================================
// 7. Native Chart Trend / Growth Badge / Unit / Note Overlay
// ============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TrendDir {
    Up,
    Down,
    Flat,
}

#[derive(Default)]
pub(super) struct ChartOverlayMeta {
    pub unit: Option<String>,
    pub badge: Option<String>,
    pub trend_dir: Option<TrendDir>,
    pub note: Option<String>,
}

fn parse_trend_dir(s: &str) -> Option<TrendDir> {
    match s.trim().to_ascii_lowercase().as_str() {
        "up" | "increase" | "increasing" | "rising" | "growth" | "+" | "↑" => Some(TrendDir::Up),
        "down" | "decrease" | "decreasing" | "falling" | "decline" | "-" | "↓" => Some(TrendDir::Down),
        "flat" | "steady" | "stable" | "right" | "neutral" | "→" => Some(TrendDir::Flat),
        _ => None,
    }
}

/// Extract optional DADS chart annotation metadata (`unit`, `badge`, `trend`, `note`)
/// stored alongside a ` ```chart ` YAML block.
pub(super) fn parse_chart_overlay_meta(source: &str) -> ChartOverlayMeta {
    let trimmed = source.trim_start();
    if trimmed.is_empty()
        || trimmed.starts_with("pie")
        || trimmed.starts_with("xychart")
        || trimmed.starts_with("%%")
        || trimmed.starts_with("graph")
        || trimmed.starts_with("flowchart")
    {
        return ChartOverlayMeta::default();
    }
    let Ok(serde_json::Value::Object(map)) = serde_saphyr::from_str::<serde_json::Value>(source) else {
        return ChartOverlayMeta::default();
    };
    let as_non_empty = |v: &serde_json::Value| -> Option<String> {
        match v {
            serde_json::Value::String(s) => {
                let t = s.trim();
                (!t.is_empty()).then(|| t.to_string())
            }
            serde_json::Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    };

    let unit = map
        .get("unit")
        .or_else(|| map.get("y_unit"))
        .and_then(as_non_empty);
    let mut badge = map
        .get("badge")
        .or_else(|| map.get("callout"))
        .or_else(|| map.get("trend_label"))
        .and_then(as_non_empty);
    let mut trend_dir = None;
    if let Some(tv) = map.get("trend") {
        match tv {
            serde_json::Value::String(s) => {
                trend_dir = parse_trend_dir(s);
            }
            serde_json::Value::Object(obj) => {
                trend_dir = obj
                    .get("direction")
                    .or_else(|| obj.get("dir"))
                    .and_then(|v| v.as_str())
                    .and_then(parse_trend_dir);
                if badge.is_none() {
                    badge = obj.get("label").and_then(as_non_empty);
                }
            }
            _ => {}
        }
    }
    if trend_dir.is_none() && badge.is_some() {
        trend_dir = Some(TrendDir::Up);
    }
    let note = map
        .get("note")
        .or_else(|| map.get("source"))
        .and_then(as_non_empty);

    ChartOverlayMeta {
        unit,
        badge,
        trend_dir,
        note,
    }
}

/// Reserve non-overlapping header (`unit` / arrow / `badge`) and footer (`note`) strips
/// around a chart frame, emit those vector/text shapes, and return the inner chart rect.
pub(super) fn emit_chart_overlay(
    meta: &ChartOverlayMeta,
    frame: EmuRect,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> EmuRect {
    let mut inner = frame;
    let idx = ctx.slide_index;
    let slide_size = ctx.slide_size;
    let palette = ctx.palette;

    if meta.unit.is_some() || meta.badge.is_some() || meta.trend_dir.is_some() {
        let strip_h = scale_y(300_000, slide_size).min(frame.height * 18 / 100).max(200_000);
        let gap_y = scale_y(45_000, slide_size);
        if inner.height > strip_h + gap_y + 650_000 {
            let strip_y = inner.y;
            inner.y += strip_h + gap_y;
            inner.height -= strip_h + gap_y;

            let accent = match meta.trend_dir {
                Some(TrendDir::Down) => Rgb(0xB45309),
                Some(TrendDir::Flat) => Rgb(0x475569),
                Some(TrendDir::Up) | None => palette.primary,
            };

            let arrow_w = if meta.trend_dir.is_some() {
                scale_x(200_000, slide_size).min(strip_h * 90 / 100)
            } else {
                0
            };
            let arrow_h = (strip_h - 30_000).max(160_000);
            let arrow_gap = if meta.trend_dir.is_some() && meta.badge.is_some() {
                scale_x(40_000, slide_size)
            } else {
                0
            };

            let mut badge_left = inner.x + inner.width;
            if let Some(badge_text) = &meta.badge {
                let units = text_display_units(badge_text).max(3.0);
                let base_hp: i64 = if inner.width < 3_000_000 { 880 } else { 1000 };
                let max_ratio = if meta.unit.is_some() { 60 } else { 82 };
                let max_badge_w =
                    ((inner.width * max_ratio / 100) - arrow_w - arrow_gap).max(520_000);
                let est_w = (units * base_hp as f64 * 127.0 * 1.12) as i64 + 170_000;
                let badge_w = est_w.clamp(520_000, max_badge_w);
                let badge_x = inner.x + inner.width - badge_w;
                badge_left = badge_x;

                let pill_insets = Insets {
                    left: 80_000,
                    right: 80_000,
                    top: 15_000,
                    bottom: 15_000,
                };
                let mut pill_paras = vec![Paragraph {
                    align: Some(TextAlign::Center),
                    runs: vec![Run {
                        text: badge_text.clone(),
                        style: RunStyle {
                            font_size: Some(base_hp as u32),
                            bold: Some(true),
                            font: palette.heading_font.clone(),
                            color: Some(Rgb::WHITE),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                }];
                autofit_paragraphs(&mut pill_paras, badge_w, strip_h, pill_insets, 700);
                let mut pill = AutoShape::new(
                    Geometry::RoundRect { radius: 45_000 },
                    Fill::Solid(Color::opaque(accent)),
                    None,
                );
                pill.text = Some(make_text_body(pill_paras, VerticalAnchor::Middle, pill_insets));
                presentation.slides[idx].shapes.push(Shape::new(
                    fresh_shape_id(),
                    EmuRect::new(badge_x, strip_y, badge_w, strip_h),
                    ShapeKind::Auto(pill),
                ));
            }

            if let Some(dir) = meta.trend_dir {
                let preset_name = match dir {
                    TrendDir::Up => "upArrow",
                    TrendDir::Down => "downArrow",
                    TrendDir::Flat => "rightArrow",
                };
                let geom = crate::geometry::preset(preset_name).unwrap_or(Geometry::Rect);
                let arrow_x = badge_left - arrow_gap - arrow_w;
                badge_left = arrow_x;
                let arrow_shape = AutoShape::new(geom, Fill::Solid(Color::opaque(accent)), None);
                presentation.slides[idx].shapes.push(Shape::new(
                    fresh_shape_id(),
                    EmuRect::new(arrow_x, strip_y + (strip_h - arrow_h) / 2, arrow_w, arrow_h),
                    ShapeKind::Auto(arrow_shape),
                ));
            }

            if let Some(unit_text) = &meta.unit {
                let avail_w = badge_left - inner.x - 50_000;
                if avail_w >= 360_000 {
                    let u_insets = Insets {
                        left: 10_000,
                        right: 10_000,
                        top: 10_000,
                        bottom: 10_000,
                    };
                    let mut u_paras = vec![Paragraph {
                        align: Some(TextAlign::Left),
                        runs: vec![Run {
                            text: unit_text.clone(),
                            style: RunStyle {
                                font_size: Some(900),
                                color: Some(palette.muted),
                                font: palette.body_font.clone(),
                                ..RunStyle::default()
                            },
                        }],
                        ..Paragraph::default()
                    }];
                    autofit_paragraphs(&mut u_paras, avail_w, strip_h, u_insets, 700);
                    presentation.slides[idx].shapes.push(Shape::new(
                        fresh_shape_id(),
                        EmuRect::new(inner.x, strip_y, avail_w, strip_h),
                        ShapeKind::TextBox(make_text_body(u_paras, VerticalAnchor::Bottom, u_insets)),
                    ));
                }
            }
        }
    }

    if let Some(note_text) = &meta.note {
        let note_h = scale_y(240_000, slide_size);
        let note_gap = scale_y(30_000, slide_size);
        if inner.height > note_h + note_gap + 650_000 {
            inner.height -= note_h + note_gap;
            let note_y = inner.y + inner.height + note_gap;
            let n_insets = Insets {
                left: 20_000,
                right: 20_000,
                top: 10_000,
                bottom: 10_000,
            };
            let mut n_paras = vec![Paragraph {
                align: Some(TextAlign::Left),
                runs: vec![Run {
                    text: note_text.clone(),
                    style: RunStyle {
                        font_size: Some(850),
                        color: Some(palette.muted),
                        font: palette.body_font.clone(),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }];
            autofit_paragraphs(&mut n_paras, inner.width, note_h, n_insets, 680);
            presentation.slides[idx].shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(inner.x, note_y, inner.width, note_h),
                ShapeKind::TextBox(make_text_body(n_paras, VerticalAnchor::Top, n_insets)),
            ));
        }
    }

    inner
}

// ============================================================================
// 8. KPI Charts Survey Dashboard (`_layout: kpi-charts`)
// ============================================================================

#[inline(never)]
pub(super) fn layout_kpi_charts<'a>(
    blocks: Vec<RichBlock<'a>>,
    content_rect: EmuRect,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    source: &mut Source,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Result<Option<Vec<RichBlock<'a>>>, crate::Error> {
    struct KpiChartCol<'c> {
        heading: Paragraph,
        hero_texts: Vec<Paragraph>,
        notes: Vec<Paragraph>,
        visual: Option<RichBlock<'c>>,
    }

    if blocks
        .iter()
        .filter(|b| matches!(b, RichBlock::Subheading { .. }))
        .count()
        < 2
    {
        return Ok(Some(blocks));
    }

    let mut cols: Vec<KpiChartCol<'a>> = Vec::new();
    for b in blocks {
        match b {
            RichBlock::Subheading { paragraph, .. } => {
                cols.push(KpiChartCol {
                    heading: paragraph,
                    hero_texts: Vec::new(),
                    notes: Vec::new(),
                    visual: None,
                });
            }
            other if is_visual_or_diagram(&other) => {
                if let Some(last) = cols.last_mut()
                    && last.visual.is_none()
                {
                    last.visual = Some(other);
                }
            }
            other => {
                if let Some(last) = cols.last_mut() {
                    let mut tmp = Vec::new();
                    append_block_to_paras(other, &mut tmp);
                    for p in tmp {
                        let txt = p.text();
                        let t = txt.trim_start();
                        if t.starts_with('※') || t.starts_with("出典") || t.starts_with("注:") || t.starts_with("注：") {
                            last.notes.push(p);
                        } else if !t.is_empty() {
                            last.hero_texts.push(p);
                        }
                    }
                }
            }
        }
    }

    cols.truncate(5);
    let n = cols.len();
    if n < 2 {
        return Ok(None);
    }

    let idx = ctx.slide_index;
    let slide_size = ctx.slide_size;
    let palette = ctx.palette;

    let col_gap = if n >= 4 {
        scale_x(130_000, slide_size)
    } else {
        scale_x(190_000, slide_size)
    };
    let col_w = ((content_rect.width - col_gap * (n as i64 - 1)) / n as i64).max(1_400_000);
    let hdr_h = scale_y(370_000, slide_size);
    let pad_x = scale_x(70_000, slide_size);
    let pad_y = scale_y(70_000, slide_size);
    let card_bg = if palette.is_dark {
        palette.surface_subtle
    } else {
        palette.surface
    };

    for (c_idx, mut col) in cols.into_iter().enumerate() {
        let cx = content_rect.x + (c_idx as i64) * (col_w + col_gap);

        // Column card container (`text: None`)
        let mut card = AutoShape::new(
            Geometry::RoundRect { radius: 8_000 },
            Fill::Solid(Color::opaque(card_bg)),
            Some(solid_stroke(palette.card_border, 6_350)),
        );
        card.shadow = Some(subtle_card_shadow(palette.is_dark));
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(cx, content_rect.y, col_w, content_rect.height),
            ShapeKind::Auto(card),
        ));

        // Top solid header band
        col.heading.align = Some(TextAlign::Center);
        col.heading.space_before = 0;
        col.heading.space_after = 0;
        let hdr_hp = if n >= 4 { 1020 } else { 1150 };
        for r in &mut col.heading.runs {
            r.style.font_size = Some(hdr_hp);
            r.style.bold = Some(true);
            r.style.font = palette.heading_font.clone();
            r.style.color = Some(Rgb::WHITE);
        }
        let h_insets = Insets {
            left: 50_000,
            right: 50_000,
            top: 20_000,
            bottom: 20_000,
        };
        let mut h_paras = vec![col.heading];
        autofit_paragraphs(&mut h_paras, col_w, hdr_h, h_insets, 780);
        let mut hdr_bar = AutoShape::new(
            Geometry::Rect,
            Fill::Solid(Color::opaque(palette.primary)),
            None,
        );
        hdr_bar.text = Some(make_text_body(h_paras, VerticalAnchor::Middle, h_insets));
        presentation.slides[idx].shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(cx, content_rect.y, col_w, hdr_h),
            ShapeKind::Auto(hdr_bar),
        ));

        let inner_x = cx + pad_x;
        let inner_w = (col_w - pad_x * 2).max(600_000);
        let mut cur_y = content_rect.y + hdr_h + pad_y;
        let bottom_limit = content_rect.y + content_rect.height - pad_y;

        // Reserve optional bottom note per column
        let vis_bottom = if !col.notes.is_empty() {
            let note_h = scale_y(280_000, slide_size);
            let note_gap = scale_y(45_000, slide_size);
            if bottom_limit - cur_y > note_h + note_gap + 900_000 {
                let note_y = bottom_limit - note_h;
                for p in &mut col.notes {
                    p.bullet = None;
                    p.margin_left = 0;
                    p.indent = 0;
                    p.space_before = 0;
                    p.space_after = 20;
                    for r in &mut p.runs {
                        r.style.color = Some(palette.muted);
                        r.style.font_size = Some(820);
                    }
                }
                let n_insets = Insets {
                    left: 15_000,
                    right: 15_000,
                    top: 10_000,
                    bottom: 10_000,
                };
                autofit_paragraphs(&mut col.notes, inner_w, note_h, n_insets, 660);
                presentation.slides[idx].shapes.push(Shape::new(
                    fresh_shape_id(),
                    EmuRect::new(inner_x, note_y, inner_w, note_h),
                    ShapeKind::TextBox(make_text_body(col.notes, VerticalAnchor::Top, n_insets)),
                ));
                note_y - note_gap
            } else {
                bottom_limit
            }
        } else {
            bottom_limit
        };

        // Hero KPI readout + optional delta line
        if !col.hero_texts.is_empty() {
            let hero_hp = if n >= 4 { 1800 } else { 2100 };
            let sub_hp = if n >= 4 { 880 } else { 960 };
            for (p_idx, p) in col.hero_texts.iter_mut().enumerate() {
                p.bullet = None;
                p.margin_left = 0;
                p.indent = 0;
                p.align = Some(TextAlign::Center);
                p.space_before = 0;
                p.space_after = if p_idx == 0 { 30 } else { 20 };
                for r in &mut p.runs {
                    if p_idx == 0 {
                        r.style.font_size = Some(hero_hp);
                        r.style.bold = Some(true);
                        r.style.font = palette.heading_font.clone();
                        r.style.color = Some(palette.primary);
                    } else {
                        r.style.font_size = Some(sub_hp);
                        r.style.color = Some(palette.muted);
                    }
                }
            }
            let kpi_insets = Insets {
                left: 15_000,
                right: 15_000,
                top: 10_000,
                bottom: 10_000,
            };
            let est_h = estimate_paragraphs_height(&col.hero_texts, inner_w, kpi_insets);
            let kpi_h = est_h.clamp(scale_y(360_000, slide_size), scale_y(720_000, slide_size));
            if vis_bottom - cur_y > kpi_h + 650_000 {
                autofit_paragraphs(&mut col.hero_texts, inner_w, kpi_h, kpi_insets, 900);
                presentation.slides[idx].shapes.push(Shape::new(
                    fresh_shape_id(),
                    EmuRect::new(inner_x, cur_y, inner_w, kpi_h),
                    ShapeKind::TextBox(make_text_body(col.hero_texts, VerticalAnchor::Middle, kpi_insets)),
                ));
                cur_y += kpi_h + scale_y(50_000, slide_size);
            }
        }

        if let Some(vis) = col.visual {
            let vis_h = (vis_bottom - cur_y).max(550_000);
            let vis_frame = EmuRect::new(inner_x, cur_y, inner_w, vis_h);
            emit_any_visual(vis, vis_frame, ctx, presentation, source, fresh_shape_id)?;
        }
    }

    Ok(None)
}

// ============================================================================
// 9. Multi-Era Timeline (` ```era-timeline ` / ` ```policy-timeline `)
// ============================================================================

#[inline(never)]
pub(super) fn build_era_timeline_shapes(
    frame: EmuRect,
    code: &str,
    ctx: &AutoLayoutContext<'_>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<Vec<Shape>> {
    let spec = sorane_mark::parse_era_timeline_fence(code).ok()?;
    let palette = ctx.palette;
    let slide_size = ctx.slide_size;
    let mut shapes = Vec::new();
    let mut work = frame;

    if let Some(title) = spec.title.as_deref().filter(|s| !s.trim().is_empty())
        && work.height > 900_000
    {
        let th = scale_y(290_000, slide_size);
        let t_insets = Insets {
            left: 20_000,
            right: 20_000,
            top: 10_000,
            bottom: 10_000,
        };
        let mut t_paras = vec![Paragraph {
            runs: vec![Run {
                text: title.trim().to_string(),
                style: RunStyle {
                    font_size: Some(1250),
                    bold: Some(true),
                    font: palette.heading_font.clone(),
                    color: Some(palette.text),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut t_paras, work.width, th, t_insets, 900);
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(work.x, work.y, work.width, th),
            ShapeKind::TextBox(make_text_body(t_paras, VerticalAnchor::Middle, t_insets)),
        ));
        work.y += th + scale_y(55_000, slide_size);
        work.height = (work.height - th - scale_y(55_000, slide_size)).max(600_000);
    }

    if let Some(note) = spec.note.as_deref().filter(|s| !s.trim().is_empty())
        && work.height > 900_000
    {
        let nh = scale_y(230_000, slide_size);
        let n_insets = Insets {
            left: 20_000,
            right: 20_000,
            top: 10_000,
            bottom: 10_000,
        };
        let mut n_paras = vec![Paragraph {
            runs: vec![Run {
                text: note.trim().to_string(),
                style: RunStyle {
                    font_size: Some(850),
                    color: Some(palette.muted),
                    font: palette.body_font.clone(),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut n_paras, work.width, nh, n_insets, 680);
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(work.x, work.y + work.height - nh, work.width, nh),
            ShapeKind::TextBox(make_text_body(n_paras, VerticalAnchor::Middle, n_insets)),
        ));
        work.height = (work.height - nh - scale_y(45_000, slide_size)).max(550_000);
    }

    let n = spec.eras.len().min(5);
    if n == 0 {
        return None;
    }
    let col_gap = scale_x(95_000, slide_size);
    let col_w = ((work.width - col_gap * (n as i64 - 1)) / n as i64).max(1_200_000);
    let chev_h = scale_y(520_000, slide_size).min(work.height * 22 / 100);
    let lane_gap = scale_y(70_000, slide_size);
    let lane_y = work.y + chev_h + lane_gap;
    let lane_h = (work.y + work.height - lane_y).max(600_000);
    let chev_geom = crate::geometry::preset("chevron")
        .unwrap_or(Geometry::RoundRect { radius: 8_000 });
    let lane_bg = if palette.is_dark {
        palette.surface_subtle
    } else {
        palette.surface
    };

    for (i, era) in spec.eras.iter().take(5).enumerate() {
        let cx = work.x + (i as i64) * (col_w + col_gap);
        let accent = if let Some(c) = era.color.as_deref() {
            zone_accent_color(Some(c), i, palette)
        } else {
            let pct = if n <= 1 {
                100
            } else {
                ((i * 100) / (n - 1)).clamp(0, 100) as u8
            };
            blend_rgb(palette.secondary, palette.primary, pct as u32)
        };

        // Top progressive chevron header
        let mut head_paras = Vec::new();
        if let Some(period) = era.period.as_deref().filter(|s| !s.trim().is_empty()) {
            head_paras.push(Paragraph {
                align: Some(TextAlign::Center),
                space_after: 15,
                runs: vec![Run {
                    text: period.trim().to_string(),
                    style: RunStyle {
                        font_size: Some(850),
                        color: Some(Rgb(0xE8F1FE)),
                        font: palette.body_font.clone(),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            });
        }
        head_paras.push(Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: era.title.clone(),
                style: RunStyle {
                    font_size: Some(1120),
                    bold: Some(true),
                    font: palette.heading_font.clone(),
                    color: Some(Rgb::WHITE),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        });
        let h_insets = Insets {
            left: 140_000,
            right: 140_000,
            top: 20_000,
            bottom: 20_000,
        };
        autofit_paragraphs(&mut head_paras, col_w, chev_h, h_insets, 720);
        let mut chev = AutoShape::new(chev_geom.clone(), Fill::Solid(Color::opaque(accent)), None);
        chev.text = Some(make_text_body(head_paras, VerticalAnchor::Middle, h_insets));
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(cx, work.y, col_w, chev_h),
            ShapeKind::Auto(chev),
        ));

        // Vertical lane backdrop (`text: None`)
        let mut lane = AutoShape::new(
            Geometry::RoundRect { radius: 8_000 },
            Fill::Solid(Color::opaque(lane_bg)),
            Some(solid_stroke(palette.card_border, 6_350)),
        );
        lane.shadow = Some(subtle_card_shadow(palette.is_dark));
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(cx, lane_y, col_w, lane_h),
            ShapeKind::Auto(lane),
        ));

        let pad_x = scale_x(75_000, slide_size);
        let pad_y = scale_y(70_000, slide_size);
        let inner_x = cx + pad_x;
        let inner_w = (col_w - pad_x * 2).max(500_000);
        let mut cur_y = lane_y + pad_y;
        let lane_bottom = lane_y + lane_h - pad_y;

        if let Some(summary) = era.summary.as_deref().filter(|s| !s.trim().is_empty()) {
            let s_insets = Insets {
                left: 55_000,
                right: 55_000,
                top: 25_000,
                bottom: 25_000,
            };
            let mut s_paras = vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: summary.trim().to_string(),
                    style: RunStyle {
                        font_size: Some(920),
                        bold: Some(true),
                        color: Some(accent),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }];
            let sh = estimate_paragraphs_height(&s_paras, inner_w, s_insets)
                .clamp(220_000, 420_000);
            if lane_bottom - cur_y > sh + 250_000 {
                autofit_paragraphs(&mut s_paras, inner_w, sh, s_insets, 700);
                let mut s_card = AutoShape::new(
                    Geometry::RoundRect { radius: 6_000 },
                    Fill::Solid(Color::opaque(tint_rgb(accent, palette.is_dark))),
                    None,
                );
                s_card.text = Some(make_text_body(s_paras, VerticalAnchor::Middle, s_insets));
                shapes.push(Shape::new(
                    fresh_shape_id(),
                    EmuRect::new(inner_x, cur_y, inner_w, sh),
                    ShapeKind::Auto(s_card),
                ));
                cur_y += sh + scale_y(65_000, slide_size);
            }
        }

        let m_count = era.milestones.len();
        let has_items = !era.items.is_empty();
        let items_reserve = if has_items {
            ((lane_bottom - cur_y) * 30 / 100).max(260_000)
        } else {
            0
        };
        if m_count > 0 {
            let m_gap = if m_count > 1 { scale_y(60_000, slide_size) } else { 0 };
            let m_avail = (lane_bottom - cur_y - items_reserve - m_gap * (m_count as i64 - 1))
                .max(240_000);
            let card_h = (m_avail / m_count as i64).clamp(240_000, 620_000);
            for m in &era.milestones {
                if cur_y + card_h > lane_bottom + 20_000 {
                    break;
                }
                let mut m_paras = Vec::new();
                let mut head_runs = Vec::new();
                if let Some(y) = m.year.as_deref().filter(|s| !s.trim().is_empty()) {
                    head_runs.push(Run {
                        text: format!("[{}] ", y.trim()),
                        style: RunStyle {
                            font_size: Some(880),
                            bold: Some(true),
                            color: Some(accent),
                            ..RunStyle::default()
                        },
                    });
                }
                head_runs.push(Run {
                    text: m.label.clone(),
                    style: RunStyle {
                        font_size: Some(950),
                        bold: Some(m.highlight),
                        color: Some(if m.highlight { accent } else { palette.text }),
                        ..RunStyle::default()
                    },
                });
                m_paras.push(Paragraph {
                    runs: head_runs,
                    space_after: if m.detail.is_some() { 20 } else { 0 },
                    ..Paragraph::default()
                });
                if let Some(d) = m.detail.as_deref().filter(|s| !s.trim().is_empty()) {
                    m_paras.push(Paragraph {
                        runs: vec![Run {
                            text: d.trim().to_string(),
                            style: RunStyle {
                                font_size: Some(800),
                                color: Some(palette.muted),
                                ..RunStyle::default()
                            },
                        }],
                        ..Paragraph::default()
                    });
                }
                let m_insets = Insets {
                    left: 65_000,
                    right: 55_000,
                    top: 25_000,
                    bottom: 25_000,
                };
                autofit_paragraphs(&mut m_paras, inner_w, card_h, m_insets, 660);
                let fill_c = if m.highlight {
                    tint_rgb(accent, palette.is_dark)
                } else {
                    palette.surface
                };
                let stroke = if m.highlight {
                    solid_stroke(accent, 11_430)
                } else {
                    solid_stroke(palette.card_border, 6_350)
                };
                let mut m_card = AutoShape::new(
                    Geometry::RoundRect { radius: 6_000 },
                    Fill::Solid(Color::opaque(fill_c)),
                    Some(stroke),
                );
                m_card.text = Some(make_text_body(m_paras, VerticalAnchor::Middle, m_insets));
                shapes.push(Shape::new(
                    fresh_shape_id(),
                    EmuRect::new(inner_x, cur_y, inner_w, card_h),
                    ShapeKind::Auto(m_card),
                ));
                cur_y += card_h + m_gap;
            }
        }

        if has_items && lane_bottom > cur_y + 180_000 {
            let rem_h = lane_bottom - cur_y;
            let mut b_paras: Vec<Paragraph> = era
                .items
                .iter()
                .map(|it| Paragraph {
                    space_after: 40,
                    runs: vec![Run {
                        text: format!("• {it}"),
                        style: RunStyle {
                            font_size: Some(880),
                            color: Some(palette.text),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                })
                .collect();
            let b_insets = Insets {
                left: 35_000,
                right: 35_000,
                top: 20_000,
                bottom: 20_000,
            };
            autofit_paragraphs(&mut b_paras, inner_w, rem_h, b_insets, 680);
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(inner_x, cur_y, inner_w, rem_h),
                ShapeKind::TextBox(make_text_body(b_paras, VerticalAnchor::Top, b_insets)),
            ));
        }
    }

    Some(shapes)
}

// ============================================================================
// 10. Annotated Image with Numbered Pins & Leader Lines (` ```annotated-image `)
// ============================================================================

#[inline(never)]
pub(super) fn build_annotated_image_shapes(
    frame: EmuRect,
    code: &str,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<Vec<Shape>> {
    let spec = sorane_mark::parse_annotated_image_fence(code).ok()?;
    let (mid, img_size) = super::load_slide_image_media(
        &spec.src,
        ctx.base_dir,
        ctx.in_memory_icons,
        presentation,
    )?;
    let palette = ctx.palette;
    let slide_size = ctx.slide_size;
    let mut shapes = Vec::new();
    let mut work = frame;

    if let Some(cap) = spec.caption.as_deref().filter(|s| !s.trim().is_empty())
        && work.height > 750_000
    {
        let ch = scale_y(240_000, slide_size);
        let c_insets = Insets {
            left: 20_000,
            right: 20_000,
            top: 10_000,
            bottom: 10_000,
        };
        let mut c_paras = vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: cap.trim().to_string(),
                style: RunStyle {
                    font_size: Some(880),
                    color: Some(palette.muted),
                    font: palette.body_font.clone(),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut c_paras, work.width, ch, c_insets, 700);
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(work.x, work.y + work.height - ch, work.width, ch),
            ShapeKind::TextBox(make_text_body(c_paras, VerticalAnchor::Middle, c_insets)),
        ));
        work.height = (work.height - ch - scale_y(40_000, slide_size)).max(500_000);
    }

    let mut left_items: Vec<(usize, &sorane_mark::ImageCallout)> = Vec::new();
    let mut right_items: Vec<(usize, &sorane_mark::ImageCallout)> = Vec::new();
    for (idx, c) in spec.callouts.iter().enumerate() {
        let is_left = match c.side.as_deref().map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("left" | "l") => true,
            Some("right" | "r") => false,
            _ => c.x < 50.0,
        };
        if is_left {
            left_items.push((idx, c));
        } else {
            right_items.push((idx, c));
        }
    }
    left_items.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
    right_items.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));

    let has_left = !left_items.is_empty();
    let has_right = !right_items.is_empty();
    let gap_x = scale_x(180_000, slide_size);
    let side_w = match (has_left, has_right) {
        (true, true) => (work.width * 26 / 100).clamp(1_600_000, 2_900_000),
        (true, false) | (false, true) => (work.width * 32 / 100).clamp(1_800_000, 3_600_000),
        (false, false) => 0,
    };

    let left_col = has_left.then(|| EmuRect::new(work.x, work.y, side_w, work.height));
    let right_col = has_right.then(|| {
        EmuRect::new(
            work.x + work.width - side_w,
            work.y,
            side_w,
            work.height,
        )
    });

    let img_x = work.x + if has_left { side_w + gap_x } else { 0 };
    let img_w = (work.width
        - if has_left { side_w + gap_x } else { 0 }
        - if has_right { side_w + gap_x } else { 0 })
    .max(1_200_000);
    let img_area = EmuRect::new(img_x, work.y, img_w, work.height);
    let fitted = fit_picture_in_rect(img_size, img_area, 1.0);

    let alt = AltText {
        title: spec.alt.clone().unwrap_or_default(),
        description: spec.caption.clone().unwrap_or_default(),
    };
    shapes.push(make_picture_shape(fresh_shape_id(), fitted, mid, &alt));

    let line_w: Emu = 22_000;
    let pin_d: Emu = scale_x(210_000, slide_size).clamp(190_000, 240_000);
    let pin_r = pin_d / 2;

    let mut emit_side = |items: &[(usize, &sorane_mark::ImageCallout)],
                         col: EmuRect,
                         is_left: bool| {
        let count = items.len();
        if count == 0 {
            return;
        }
        let gap_y = if count > 1 { scale_y(90_000, slide_size) } else { 0 };
        let max_ch = scale_y(960_000, slide_size);
        let card_h = ((col.height - gap_y * (count as i64 - 1)) / count as i64)
            .clamp(360_000, max_ch);
        let total_h = card_h * (count as i64) + gap_y * (count as i64 - 1);
        let mut cy = col.y + ((col.height - total_h) / 2).max(0);

        for (i, (orig_idx, c)) in items.iter().enumerate() {
            let num_text = c
                .number
                .clone()
                .unwrap_or_else(|| (orig_idx + 1).to_string());
            let accent = zone_accent_color(c.color.as_deref(), *orig_idx, palette);

            // Pin target clamped strictly inside `fitted` image bounds
            let raw_px =
                fitted.x + ((fitted.width as f64) * (c.x.clamp(5.0, 95.0) / 100.0)).round() as i64;
            let raw_py =
                fitted.y + ((fitted.height as f64) * (c.y.clamp(5.0, 95.0) / 100.0)).round() as i64;
            let px = raw_px.clamp(
                fitted.x + pin_r + 12_000,
                (fitted.x + fitted.width - pin_r - 12_000).max(fitted.x + pin_r + 12_000),
            );
            let py = raw_py.clamp(
                fitted.y + pin_r + 12_000,
                (fitted.y + fitted.height - pin_r - 12_000).max(fitted.y + pin_r + 12_000),
            );

            // Card edge midpoint facing the image
            let card_edge_x = if is_left { col.x + col.width } else { col.x };
            let card_mid_y = cy + card_h / 2;

            // Orthogonal L-shaped leader (text: None -> no shape_overlap)
            let (hx, hw) = if px >= card_edge_x {
                (card_edge_x, (px - card_edge_x + line_w / 2).max(line_w))
            } else {
                (px - line_w / 2, (card_edge_x - px + line_w / 2).max(line_w))
            };
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(hx, card_mid_y - line_w / 2, hw, line_w),
                ShapeKind::Auto(AutoShape::new(
                    Geometry::Rect,
                    Fill::Solid(Color::opaque(accent)),
                    None,
                )),
            ));
            let v_top = card_mid_y.min(py);
            let v_h = (card_mid_y - py).abs();
            if v_h > line_w / 2 {
                shapes.push(Shape::new(
                    fresh_shape_id(),
                    EmuRect::new(px - line_w / 2, v_top, line_w, v_h),
                    ShapeKind::Auto(AutoShape::new(
                        Geometry::Rect,
                        Fill::Solid(Color::opaque(accent)),
                        None,
                    )),
                ));
            }

            // Numbered pin strictly inside `fitted`
            let mut pin = AutoShape::new(
                Geometry::Ellipse,
                Fill::Solid(Color::opaque(accent)),
                Some(solid_stroke(Rgb::WHITE, 12_700)),
            );
            let p_insets = Insets {
                left: 0,
                right: 0,
                top: 0,
                bottom: 0,
            };
            pin.text = Some(make_text_body(
                vec![Paragraph {
                    align: Some(TextAlign::Center),
                    runs: vec![Run {
                        text: num_text.clone(),
                        style: RunStyle {
                            font_size: Some(850),
                            bold: Some(true),
                            color: Some(Rgb::WHITE),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                }],
                VerticalAnchor::Middle,
                p_insets,
            ));
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(px - pin_r, py - pin_r, pin_d, pin_d),
                ShapeKind::Auto(pin),
            ));

            // Callout card
            let mut c_paras = vec![Paragraph {
                runs: vec![
                    Run {
                        text: format!("[{num_text}] "),
                        style: RunStyle {
                            font_size: Some(980),
                            bold: Some(true),
                            color: Some(accent),
                            ..RunStyle::default()
                        },
                    },
                    Run {
                        text: c.label.clone(),
                        style: RunStyle {
                            font_size: Some(980),
                            bold: Some(true),
                            color: Some(palette.text),
                            ..RunStyle::default()
                        },
                    },
                ],
                space_after: if c.detail.is_some() { 25 } else { 0 },
                ..Paragraph::default()
            }];
            if let Some(d) = c.detail.as_deref().filter(|s| !s.trim().is_empty()) {
                c_paras.push(Paragraph {
                    runs: vec![Run {
                        text: d.trim().to_string(),
                        style: RunStyle {
                            font_size: Some(820),
                            color: Some(palette.muted),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                });
            }
            let c_insets = Insets {
                left: 75_000,
                right: 75_000,
                top: 30_000,
                bottom: 30_000,
            };
            autofit_paragraphs(&mut c_paras, col.width, card_h, c_insets, 680);
            let mut card = AutoShape::new(
                Geometry::RoundRect { radius: 8_000 },
                Fill::Solid(Color::opaque(palette.surface_subtle)),
                Some(solid_stroke(accent, 9_525)),
            );
            card.shadow = Some(subtle_card_shadow(palette.is_dark));
            card.text = Some(make_text_body(c_paras, VerticalAnchor::Middle, c_insets));
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(col.x, cy, col.width, card_h),
                ShapeKind::Auto(card),
            ));

            if i + 1 < count {
                cy += card_h + gap_y;
            }
        }
    };

    if let Some(lc) = left_col {
        emit_side(&left_items, lc, true);
    }
    if let Some(rc) = right_col {
        emit_side(&right_items, rc, false);
    }

    Some(shapes)
}
