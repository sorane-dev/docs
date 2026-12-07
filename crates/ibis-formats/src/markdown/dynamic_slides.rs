// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Dynamic, animation-choreographed and auto-Morph presentation blocks for Markdown slides:
//! - `wordcloud` / `tagcloud`: pure-Rust Archimedean-spiral collision-free tag cloud with
//!   center-outward staggered `Zoom` cascade + top-word `Emphasis::Scale` pulse
//! - `bar-race` -> `bar-race-frame`: 1-block multi-slide expansion with `Transition::morph`
//!   and deterministic `!!race-*` Morph names so overtaking bars glide smoothly across frames
//! - `animated-chart` / `waterfall`: native bar / waterfall / line charts with per-item
//!   staggered `Wipe` choreography, SLA target line, and peak callout pop-in
//! - `arch` `trace:` packet-flow helper: glowing packet dots flying along `AnimationLook::Motion`
//!   paths between architecture nodes

use std::collections::{BTreeMap, HashMap};

use ibis_doc_model::animation::{
    Animation, AnimationAfterEffect, AnimationClass, AnimationLook, AnimationRepeat,
    AnimationSide, AnimationStart, AnimationTrigger,
};
use ibis_doc_model::{
    AutoShape, Color, Emu, EmuRect, EmuSize, Fill, Geometry, Insets, LineDash, Paragraph, Rgb, Run,
    RunStyle, Shape, ShapeId, ShapeKind, TextAlign, VerticalAnchor,
};
use serde::Deserialize;

use super::slide_layout::{
    SlidePalette, autofit_paragraphs, make_text_body, solid_stroke, subtle_card_shadow,
};

fn blend_rgb(a: Rgb, b: Rgb, ratio_b: f64) -> Rgb {
    let t = ratio_b.clamp(0.0, 1.0);
    let mix = |ca: u8, cb: u8| -> u8 { ((ca as f64) * (1.0 - t) + (cb as f64) * t).round() as u8 };
    Rgb::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

fn estimate_text_width_emu(text: &str, font_size_100: u32) -> Emu {
    let units: f64 = text
        .chars()
        .map(|c| {
            if c.is_ascii() {
                if c.is_ascii_uppercase() { 0.64 } else { 0.56 }
            } else {
                1.02
            }
        })
        .sum();
    let pt = (font_size_100 as f64) / 100.0;
    (units * pt * 12_700.0).round() as i64
}

/// Output of a dynamic visual builder: native shapes plus choreographed OOXML animations
/// and optional explicit `!!...` Morph names (`Slide::shape_names`).
#[derive(Debug, Default)]
pub(super) struct DynamicVisualOutput {
    pub shapes: Vec<Shape>,
    pub animations: Vec<Animation>,
    pub morph_names: Vec<(ShapeId, String)>,
    pub auto_advance_ms: Option<u32>,
    pub morph_transition_ms: Option<u32>,
}

fn make_anim(
    shape: ShapeId,
    class: AnimationClass,
    look: AnimationLook,
    start: AnimationStart,
    delay: u32,
    duration: u32,
) -> Animation {
    let mut anim = Animation::effect(shape, class, look);
    anim.start = start;
    anim.delay = delay;
    anim.duration = duration;
    anim.after_effect = AnimationAfterEffect::Hold;
    anim.repeat_count = AnimationRepeat::None;
    anim.trigger = AnimationTrigger::None;
    anim
}

fn parse_hex_rgb(s: &str) -> Option<Rgb> {
    let hex = s.trim().trim_start_matches('#');
    if hex.len() == 6 {
        u32::from_str_radix(hex, 16).ok().map(Rgb)
    } else {
        None
    }
}

fn slugify(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "item".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn categorical_palette(palette: &SlidePalette) -> [Rgb; 8] {
    [
        palette.primary,
        palette.secondary,
        Rgb(0x0D9488), // teal
        Rgb(0xD97706), // amber
        Rgb(0x7C3AED), // violet
        Rgb(0xE11D48), // rose
        Rgb(0x2563EB), // blue
        Rgb(0x059669), // emerald
    ]
}

// ============================================================================
// 1. Dynamic Spiral Word Cloud / Tag Cloud (```wordcloud / ```tagcloud)
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
struct WordCloudSpec {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    stagger_ms: Option<u32>,
    #[serde(default)]
    pulse_top: Option<usize>,
    #[serde(default)]
    words: Vec<WordEntryInput>,
    #[serde(default)]
    items: Vec<WordEntryInput>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum WordEntryInput {
    Detailed {
        text: String,
        #[serde(default = "default_weight")]
        weight: f64,
        #[serde(default)]
        color: Option<String>,
    },
    Map(BTreeMap<String, f64>),
    Plain(String),
}

fn default_weight() -> f64 {
    50.0
}

#[derive(Debug, Clone)]
struct WordItem {
    text: String,
    weight: f64,
    color: Option<Rgb>,
}

fn parse_wordcloud(code: &str) -> Option<(Option<String>, u32, usize, Vec<WordItem>)> {
    let mut title = None;
    let mut stagger_ms = 55u32;
    let mut pulse_top = 3usize;
    let mut items: Vec<WordItem> = Vec::new();

    if let Ok(spec) = serde_saphyr::from_str::<WordCloudSpec>(code)
        && (!spec.words.is_empty() || !spec.items.is_empty())
    {
        title = spec.title;
        if let Some(s) = spec.stagger_ms {
            stagger_ms = s.clamp(15, 400);
        }
        if let Some(p) = spec.pulse_top {
            pulse_top = p.min(6);
        }
        for entry in spec.words.into_iter().chain(spec.items) {
            match entry {
                WordEntryInput::Detailed { text, weight, color } => {
                    if !text.trim().is_empty() {
                        items.push(WordItem {
                            text: text.trim().to_owned(),
                            weight: weight.max(1.0),
                            color: color.as_deref().and_then(parse_hex_rgb),
                        });
                    }
                }
                WordEntryInput::Map(map) => {
                    for (k, v) in map {
                        if !k.trim().is_empty() {
                            items.push(WordItem {
                                text: k.trim().to_owned(),
                                weight: v.max(1.0),
                                color: None,
                            });
                        }
                    }
                }
                WordEntryInput::Plain(s) => {
                    if let Some((k, v)) = s.split_once(':').or_else(|| s.split_once(','))
                        && let Ok(w) = v.trim().parse::<f64>()
                    {
                        items.push(WordItem {
                            text: k.trim().to_owned(),
                            weight: w.max(1.0),
                            color: None,
                        });
                    } else if !s.trim().is_empty() {
                        items.push(WordItem {
                            text: s.trim().to_owned(),
                            weight: 50.0,
                            color: None,
                        });
                    }
                }
            }
        }
    }

    // Fallback: simple `Word: 85` or `Word, 85` lines
    if items.is_empty() {
        for raw in code.lines() {
            let line = raw.trim().trim_start_matches('-').trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once(':').or_else(|| line.split_once(',')) {
                let key = k.trim().trim_matches('"').trim_matches('\'');
                let val_str = v.trim().trim_matches('"').trim_matches('\'');
                if key.eq_ignore_ascii_case("title") {
                    title = Some(val_str.to_owned());
                    continue;
                }
                if key.eq_ignore_ascii_case("stagger_ms")
                    && let Ok(ms) = val_str.parse::<u32>()
                {
                    stagger_ms = ms.clamp(15, 400);
                    continue;
                }
                if let Ok(w) = val_str.parse::<f64>()
                    && !key.is_empty()
                {
                    items.push(WordItem {
                        text: key.to_owned(),
                        weight: w.max(1.0),
                        color: None,
                    });
                }
            }
        }
    }

    if items.is_empty() {
        return None;
    }
    items.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    items.truncate(30);
    Some((title, stagger_ms, pulse_top, items))
}

fn rects_overlap_with_pad(a: EmuRect, b: EmuRect, pad: Emu) -> bool {
    a.x - pad < b.x + b.width
        && a.x + a.width + pad > b.x
        && a.y - pad < b.y + b.height
        && a.y + a.height + pad > b.y
}

fn rect_inside(inner: EmuRect, outer: EmuRect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.width <= outer.x + outer.width
        && inner.y + inner.height <= outer.y + outer.height
}

pub(super) fn build_wordcloud_shapes(
    frame: EmuRect,
    code: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<DynamicVisualOutput> {
    let (title, stagger_ms, pulse_top, items) = parse_wordcloud(code)?;
    let mut out = DynamicVisualOutput::default();

    let mut canvas = frame;
    if let Some(t) = title {
        let header_h: Emu = 380_000;
        let header_rect = EmuRect::new(frame.x, frame.y, frame.width, header_h);
        let paras = vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: t,
                style: RunStyle {
                    font_size: Some(1500),
                    bold: Some(true),
                    color: Some(palette.muted),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        out.shapes.push(Shape::new(
            fresh_shape_id(),
            header_rect,
            ShapeKind::TextBox(make_text_body(paras, VerticalAnchor::Middle, Insets::default())),
        ));
        canvas = EmuRect::new(
            frame.x,
            frame.y + header_h + 60_000,
            frame.width,
            (frame.height - header_h - 60_000).max(1_200_000),
        );
    }

    let min_w = items.last().map(|w| w.weight).unwrap_or(1.0);
    let max_w = items.first().map(|w| w.weight).unwrap_or(100.0);
    let span = (max_w - min_w).max(1.0);
    let colors = categorical_palette(palette);

    let cx = canvas.x + canvas.width / 2;
    let cy = canvas.y + canvas.height / 2;
    let aspect = (canvas.width as f64 / canvas.height.max(1) as f64).clamp(1.1, 2.4);
    let mut placed: Vec<EmuRect> = Vec::new();
    let mut placed_ids: Vec<ShapeId> = Vec::new();
    let pad: Emu = 55_000;

    for (idx, item) in items.iter().enumerate() {
        let norm = if items.len() == 1 {
            1.0
        } else {
            ((item.weight - min_w) / span).clamp(0.0, 1.0)
        };
        // Font size in hundredths of a point: 12pt .. 32pt
        let base_pt_100 = (1200.0 + norm.powf(0.85) * 2000.0).round() as u32;
        let base_color = item.color.unwrap_or(colors[idx % colors.len()]);

        // Try placing at base size; if tight, shrink slightly once so dense clouds pack cleanly.
        let mut chosen_rect = None;
        let mut chosen_pt = base_pt_100;
        for scale in [1.0f64, 0.86, 0.74] {
            let pt_100 = ((base_pt_100 as f64) * scale).round().max(1000.0) as u32;
            let text_w = estimate_text_width_emu(&item.text, pt_100);
            let pad_x: Emu = if idx < 5 { 180_000 } else { 130_000 };
            let pad_y: Emu = if idx < 5 { 95_000 } else { 70_000 };
            let box_w = (text_w + pad_x * 2).min(canvas.width - 80_000);
            let box_h = ((pt_100 as i64) * 127 * 145 / 100 + pad_y * 2).min(canvas.height / 2);

            let max_steps = 480usize;
            for step in 0..max_steps {
                let angle = (step as f64) * 0.42 + (idx as f64) * 0.7;
                let radius = (step as f64) * 16_500.0;
                let x = cx + (radius * angle.cos() * aspect).round() as i64 - box_w / 2;
                let y = cy + (radius * angle.sin()).round() as i64 - box_h / 2;
                let cand = EmuRect::new(x, y, box_w, box_h);
                if rect_inside(cand, canvas)
                    && !placed.iter().any(|p| rects_overlap_with_pad(cand, *p, pad))
                {
                    chosen_rect = Some(cand);
                    chosen_pt = pt_100;
                    break;
                }
            }
            if chosen_rect.is_some() {
                break;
            }
        }

        let Some(rect) = chosen_rect else {
            continue;
        };
        placed.push(rect);

        let is_hero = idx < 3;
        let pill_bg = if is_hero {
            base_color
        } else if palette.is_dark {
            blend_rgb(base_color, palette.surface, 0.76)
        } else {
            blend_rgb(base_color, Rgb(0xFFFFFF), 0.84)
        };
        let text_rgb = if is_hero {
            Rgb(0xFFFFFF)
        } else if palette.is_dark {
            blend_rgb(base_color, Rgb(0xFFFFFF), 0.45)
        } else {
            base_color
        };

        let mut paras = vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: item.text.clone(),
                style: RunStyle {
                    font_size: Some(chosen_pt),
                    bold: Some(idx < 10),
                    color: Some(text_rgb),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        let insets = Insets {
            left: 55_000,
            right: 55_000,
            top: 30_000,
            bottom: 30_000,
        };
        autofit_paragraphs(&mut paras, rect.width, rect.height, insets, 900);

        let mut pill = AutoShape::new(
            Geometry::RoundRect { radius: 48_000 },
            Fill::Solid(Color::opaque(pill_bg)),
            if is_hero {
                None
            } else {
                Some(solid_stroke(
                    blend_rgb(base_color, palette.surface, 0.35),
                    12_700,
                ))
            },
        );
        if is_hero {
            pill.shadow = Some(subtle_card_shadow(palette.is_dark));
        }
        pill.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));

        let sid = fresh_shape_id();
        out.shapes.push(Shape::new(sid, rect, ShapeKind::Auto(pill)));
        placed_ids.push(sid);

        // Center-outward Zoom ripple entrance
        let delay = (placed_ids.len().saturating_sub(1) as u32) * stagger_ms;
        let dur = if is_hero { 420 } else { 300 };
        out.animations.push(make_anim(
            sid,
            AnimationClass::Entrance,
            AnimationLook::Zoom,
            AnimationStart::WithPrevious,
            delay,
            dur,
        ));
    }

    // Subtle emphasis pulse on the top words after the cloud settles
    let settle_delay = (placed_ids.len() as u32) * stagger_ms + 240;
    for (rank, &sid) in placed_ids.iter().take(pulse_top).enumerate() {
        let mut pulse = make_anim(
            sid,
            AnimationClass::Emphasis,
            AnimationLook::Scale(108_000, 108_000),
            AnimationStart::WithPrevious,
            settle_delay + (rank as u32) * 160,
            360,
        );
        pulse.auto_reverse = true;
        out.animations.push(pulse);
    }

    if out.shapes.is_empty() {
        None
    } else {
        Some(out)
    }
}

// ============================================================================
// 2. Auto-Morph Multi-Slide Bar Chart Race (```bar-race -> ```bar-race-frame)
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
struct BarRaceSpec {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    max_bars: Option<usize>,
    #[serde(default)]
    auto_advance_ms: Option<u32>,
    #[serde(default)]
    frames: Vec<BarRaceFrameInput>,
}

#[derive(Debug, Clone, Deserialize)]
struct BarRaceFrameInput {
    label: String,
    #[serde(default)]
    subtitle: Option<String>,
    #[serde(default)]
    values: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Deserialize)]
struct BarRaceFrameRendered {
    #[serde(default)]
    title: Option<String>,
    label: String,
    #[serde(default)]
    subtitle: Option<String>,
    #[serde(default)]
    unit: String,
    frame_index: usize,
    frame_count: usize,
    max_value: f64,
    #[serde(default)]
    auto_advance_ms: Option<u32>,
    bars: Vec<BarRaceEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct BarRaceEntry {
    name: String,
    value: f64,
    color_idx: usize,
}

/// Expands any Markdown slide containing a ` ```bar-race ` fence (with >= 2 frames)
/// into N consecutive Marp slides linked by `<!-- _transition: morph 650ms -->`.
pub(super) fn expand_bar_race_slides(markdown: &str) -> Option<String> {
    if !markdown.contains("bar-race") {
        return None;
    }
    // Preserve leading YAML frontmatter verbatim so slide splitting only runs on the body.
    let (fm_prefix, body) = if markdown.starts_with("---\n") || markdown.starts_with("---\r\n") {
        let mut offset = 0usize;
        let mut found_end = None;
        for (idx, line) in markdown.split_inclusive('\n').enumerate() {
            offset += line.len();
            if idx > 0 && line.trim() == "---" {
                found_end = Some(offset);
                break;
            }
        }
        if let Some(end) = found_end {
            (&markdown[..end], &markdown[end..])
        } else {
            ("", markdown)
        }
    } else {
        ("", markdown)
    };

    // Split body into slide chunks on thematic `---` lines outside fenced code blocks.
    let mut slides: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_fence = false;
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            cur.push_str(line);
        } else if !in_fence && trimmed == "---" {
            slides.push(std::mem::take(&mut cur));
        } else {
            cur.push_str(line);
        }
    }
    slides.push(cur);

    let mut changed = false;
    let mut out_slides: Vec<String> = Vec::with_capacity(slides.len());

    for slide in slides {
        if let Some(expanded) = try_expand_single_bar_race_slide(&slide) {
            changed = true;
            out_slides.extend(expanded);
        } else {
            out_slides.push(slide);
        }
    }

    if !changed {
        return None;
    }

    let mut result = String::with_capacity(markdown.len() * 2);
    result.push_str(fm_prefix);
    for (idx, s) in out_slides.iter().enumerate() {
        if idx > 0 {
            if !result.ends_with('\n') {
                result.push('\n');
            }
            result.push_str("---\n");
        }
        result.push_str(s);
    }
    Some(result)
}

fn try_expand_single_bar_race_slide(slide: &str) -> Option<Vec<String>> {
    let lines: Vec<&str> = slide.lines().collect();
    let mut fence_start = None;
    let mut fence_end = None;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if fence_start.is_none() {
            if trimmed == "```bar-race" || trimmed.starts_with("```bar-race ") {
                fence_start = Some(i);
            }
        } else if trimmed == "```" {
            fence_end = Some(i);
            break;
        }
    }
    let (start, end) = (fence_start?, fence_end?);
    let yaml = lines[start + 1..end].join("\n");
    let spec: BarRaceSpec = serde_saphyr::from_str(&yaml).ok()?;
    if spec.frames.len() < 2 {
        return None;
    }

    let before = lines[..start].join("\n");
    let after = lines[end + 1..].join("\n");
    let max_bars = spec.max_bars.unwrap_or(6).clamp(2, 10);
    let unit = spec.unit.unwrap_or_default();

    // Assign stable color indices across all frames in alphabetical order of item names
    let mut all_names: Vec<String> = Vec::new();
    for frame in &spec.frames {
        for name in frame.values.keys() {
            if !all_names.contains(name) {
                all_names.push(name.clone());
            }
        }
    }
    all_names.sort();
    let color_map: HashMap<String, usize> = all_names
        .into_iter()
        .enumerate()
        .map(|(i, n)| (n, i))
        .collect();

    let mut generated = Vec::with_capacity(spec.frames.len());
    let total = spec.frames.len();
    for (f_idx, frame) in spec.frames.iter().enumerate() {
        let mut entries: Vec<(String, f64)> = frame
            .values
            .iter()
            .map(|(k, v)| (k.clone(), (*v).max(0.0)))
            .collect();
        entries.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        entries.truncate(max_bars);
        let frame_max = entries
            .iter()
            .map(|(_, v)| *v)
            .fold(1.0f64, f64::max);

        let mut frame_yaml = String::new();
        if let Some(ref t) = spec.title {
            frame_yaml.push_str(&format!("title: {:?}\n", t));
        }
        frame_yaml.push_str(&format!("label: {:?}\n", frame.label));
        if let Some(ref sub) = frame.subtitle {
            frame_yaml.push_str(&format!("subtitle: {:?}\n", sub));
        }
        frame_yaml.push_str(&format!("unit: {:?}\n", unit));
        frame_yaml.push_str(&format!("frame_index: {}\n", f_idx));
        frame_yaml.push_str(&format!("frame_count: {}\n", total));
        frame_yaml.push_str(&format!("max_value: {:.4}\n", frame_max));
        if let Some(ms) = spec.auto_advance_ms {
            frame_yaml.push_str(&format!("auto_advance_ms: {}\n", ms));
        }
        frame_yaml.push_str("bars:\n");
        for (name, val) in &entries {
            let cidx = color_map.get(name).copied().unwrap_or(0);
            frame_yaml.push_str(&format!(
                "  - {{ name: {:?}, value: {:.4}, color_idx: {} }}\n",
                name, val, cidx
            ));
        }

        let mut s = String::new();
        if f_idx > 0 {
            s.push_str("<!-- _transition: morph 650ms -->\n");
        }
        if !before.trim().is_empty() {
            s.push_str(before.trim_end());
            s.push('\n');
        }
        s.push_str("```bar-race-frame\n");
        s.push_str(&frame_yaml);
        s.push_str("```\n");
        if f_idx == 0 && !after.trim().is_empty() {
            s.push_str(after.trim_start_matches('\n'));
            if !s.ends_with('\n') {
                s.push('\n');
            }
        }
        generated.push(s);
    }

    Some(generated)
}

pub(super) fn build_bar_race_frame_shapes(
    frame: EmuRect,
    code: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<DynamicVisualOutput> {
    let spec: BarRaceFrameRendered = serde_saphyr::from_str(code).ok()?;
    if spec.bars.is_empty() {
        return None;
    }

    let mut out = DynamicVisualOutput::default();
    out.auto_advance_ms = spec.auto_advance_ms;
    if spec.frame_index > 0 {
        out.morph_transition_ms = Some(650);
    }
    let colors = categorical_palette(palette);

    // Header strip: optional title/subtitle on left + frame progress pill on right
    let header_h: Emu = 420_000;
    let progress_w: Emu = 1_550_000;
    let header_text = match (&spec.title, &spec.subtitle) {
        (Some(t), Some(s)) => format!("{t}  —  {s}"),
        (Some(t), None) => t.clone(),
        (None, Some(s)) => s.clone(),
        (None, None) => format!("Frame {} / {}", spec.frame_index + 1, spec.frame_count),
    };
    let title_id = fresh_shape_id();
    out.shapes.push(Shape::new(
        title_id,
        EmuRect::new(frame.x, frame.y, (frame.width - progress_w - 120_000).max(800_000), header_h),
        ShapeKind::TextBox(make_text_body(
            vec![Paragraph {
                runs: vec![Run {
                    text: header_text,
                    style: RunStyle {
                        font_size: Some(1400),
                        bold: Some(true),
                        color: Some(palette.muted),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Middle,
            Insets::default(),
        )),
    ));
    out.morph_names.push((title_id, "!!race-header".to_owned()));

    // Period badge pill in top-right (morphs cleanly across frames!)
    let badge_rect = EmuRect::new(
        frame.x + frame.width - progress_w,
        frame.y + 30_000,
        progress_w,
        header_h - 60_000,
    );
    let mut period_pill = AutoShape::new(
        Geometry::RoundRect { radius: 45_000 },
        Fill::Solid(Color::opaque(palette.primary)),
        None,
    );
    period_pill.text = Some(make_text_body(
        vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: format!("{}  ({}/{})", spec.label, spec.frame_index + 1, spec.frame_count),
                style: RunStyle {
                    font_size: Some(1250),
                    bold: Some(true),
                    color: Some(Rgb(0xFFFFFF)),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }],
        VerticalAnchor::Middle,
        Insets::default(),
    ));
    let badge_id = fresh_shape_id();
    out.shapes.push(Shape::new(badge_id, badge_rect, ShapeKind::Auto(period_pill)));
    out.morph_names.push((badge_id, "!!race-period".to_owned()));

    // Bars area
    let top_y = frame.y + header_h + 120_000;
    let avail_h = (frame.height - header_h - 140_000).max(1_200_000);
    let count = spec.bars.len() as i64;
    let gap: Emu = 120_000;
    let row_h = ((avail_h - gap * (count - 1).max(0)) / count.max(1)).clamp(300_000, 620_000);

    let rank_w: Emu = 420_000;
    let label_w: Emu = (frame.width * 21 / 100).clamp(1_400_000, 2_200_000);
    let val_w: Emu = 960_000;
    let bar_x = frame.x + rank_w + label_w + 140_000;
    let max_bar_w = (frame.width - rank_w - label_w - val_w - 280_000).max(1_500_000);
    let max_val = spec.max_value.max(1e-6);

    for (idx, entry) in spec.bars.iter().enumerate() {
        let slug = slugify(&entry.name);
        let y = top_y + (idx as i64) * (row_h + gap);
        let bar_color = colors[entry.color_idx % colors.len()];
        let ratio = (entry.value / max_val).clamp(0.05, 1.0);
        let bar_w = ((max_bar_w as f64) * ratio).round() as i64;

        // 1. Rank badge
        let rank_rect = EmuRect::new(frame.x, y + 35_000, rank_w - 40_000, row_h - 70_000);
        let rank_bg = if idx == 0 {
            Rgb(0xF59E0B)
        } else if palette.is_dark {
            blend_rgb(palette.surface, Rgb(0xFFFFFF), 0.14)
        } else {
            blend_rgb(palette.surface, palette.primary, 0.10)
        };
        let rank_fg = if idx == 0 { Rgb(0xFFFFFF) } else { palette.muted };
        let mut rank_box = AutoShape::new(
            Geometry::RoundRect { radius: 30_000 },
            Fill::Solid(Color::opaque(rank_bg)),
            None,
        );
        rank_box.text = Some(make_text_body(
            vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: format!("#{}", idx + 1),
                    style: RunStyle {
                        font_size: Some(1150),
                        bold: Some(true),
                        color: Some(rank_fg),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Middle,
            Insets::default(),
        ));
        let rank_id = fresh_shape_id();
        out.shapes.push(Shape::new(rank_id, rank_rect, ShapeKind::Auto(rank_box)));
        out.morph_names.push((rank_id, format!("!!race-rank-{slug}")));

        // 2. Item label
        let label_rect = EmuRect::new(frame.x + rank_w + 30_000, y, label_w, row_h);
        let mut label_paras = vec![Paragraph {
            align: Some(TextAlign::Right),
            runs: vec![Run {
                text: entry.name.clone(),
                style: RunStyle {
                    font_size: Some(1400),
                    bold: Some(idx == 0),
                    color: Some(palette.text),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut label_paras, label_rect.width, label_rect.height, Insets::default(), 1000);
        let label_id = fresh_shape_id();
        out.shapes.push(Shape::new(
            label_id,
            label_rect,
            ShapeKind::TextBox(make_text_body(label_paras, VerticalAnchor::Middle, Insets::default())),
        ));
        out.morph_names.push((label_id, format!("!!race-label-{slug}")));

        // 3. Morphing colored bar
        let bar_rect = EmuRect::new(bar_x, y + 30_000, bar_w.max(120_000), row_h - 60_000);
        let mut bar_shape = AutoShape::new(
            Geometry::RoundRect { radius: 22_000 },
            Fill::Solid(Color::opaque(bar_color)),
            None,
        );
        if idx == 0 {
            bar_shape.shadow = Some(subtle_card_shadow(palette.is_dark));
        }
        let bar_id = fresh_shape_id();
        out.shapes.push(Shape::new(bar_id, bar_rect, ShapeKind::Auto(bar_shape)));
        out.morph_names.push((bar_id, format!("!!race-bar-{slug}")));

        // 4. Value label gliding with bar tip
        let val_text = if (entry.value.fract()).abs() < 0.05 {
            format!("{:.0}{}", entry.value, spec.unit)
        } else {
            format!("{:.1}{}", entry.value, spec.unit)
        };
        let val_rect = EmuRect::new(bar_x + bar_w + 80_000, y, val_w, row_h);
        let val_id = fresh_shape_id();
        out.shapes.push(Shape::new(
            val_id,
            val_rect,
            ShapeKind::TextBox(make_text_body(
                vec![Paragraph {
                    runs: vec![Run {
                        text: val_text,
                        style: RunStyle {
                            font_size: Some(1350),
                            bold: Some(true),
                            color: Some(bar_color),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                }],
                VerticalAnchor::Middle,
                Insets::default(),
            )),
        ));
        out.morph_names.push((val_id, format!("!!race-val-{slug}")));
    }

    Some(out)
}

// ============================================================================
// 3. Staggered Native Animated Chart & Waterfall (```animated-chart / ```waterfall)
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
struct AnimatedChartSpec {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    highlight: Option<String>,
    #[serde(default)]
    target: Option<f64>,
    #[serde(default)]
    target_label: Option<String>,
    #[serde(default)]
    stagger_ms: Option<u32>,
    #[serde(default)]
    data: Vec<AnimatedDatum>,
    #[serde(default)]
    items: Vec<AnimatedDatum>,
}

#[derive(Debug, Clone, Deserialize)]
struct AnimatedDatum {
    label: String,
    value: f64,
    #[serde(default)]
    kind: Option<String>, // "start" | "delta" | "total" for waterfall
}

pub(super) fn build_animated_chart_shapes(
    frame: EmuRect,
    lang: &str,
    code: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<DynamicVisualOutput> {
    let spec: AnimatedChartSpec = serde_saphyr::from_str(code).ok()?;
    let data: Vec<AnimatedDatum> = if !spec.data.is_empty() {
        spec.data
    } else {
        spec.items
    };
    if data.is_empty() {
        return None;
    }

    let chart_kind = if lang == "waterfall" {
        "waterfall"
    } else {
        spec.kind.as_deref().unwrap_or("bar")
    };
    let unit = spec.unit.as_deref().unwrap_or("");
    let stagger_ms = spec.stagger_ms.unwrap_or(95).clamp(30, 350);

    let mut out = DynamicVisualOutput::default();
    let header_h: Emu = if spec.title.is_some() { 380_000 } else { 0 };
    if let Some(ref title) = spec.title {
        out.shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(frame.x, frame.y, frame.width, header_h),
            ShapeKind::TextBox(make_text_body(
                vec![Paragraph {
                    runs: vec![Run {
                        text: title.clone(),
                        style: RunStyle {
                            font_size: Some(1500),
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
    }

    let plot_x = frame.x + 220_000;
    let plot_y = frame.y + header_h + 380_000; // headroom for callout & value labels
    let label_h: Emu = 360_000;
    let plot_w = (frame.width - 360_000).max(1_800_000);
    let plot_h = (frame.height - header_h - 380_000 - label_h - 60_000).max(1_200_000);
    let baseline_y = plot_y + plot_h;

    // Subtle horizontal gridlines + baseline axis
    let grid_rgb = blend_rgb(palette.surface, palette.muted, 0.25);
    for step in 1..=3 {
        let gy = plot_y + (plot_h * step) / 4;
        let mut grid_stroke = solid_stroke(grid_rgb, 6_350);
        grid_stroke.dashed = true;
        grid_stroke.dash = LineDash::Dash;
        out.shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(plot_x, gy, plot_w, 0),
            ShapeKind::Line(grid_stroke),
        ));
    }
    out.shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(plot_x, baseline_y, plot_w, 0),
        ShapeKind::Line(solid_stroke(palette.muted, 12_700)),
    ));

    // Compute value range (supporting waterfall running totals!)
    let mut running = 0.0f64;
    let mut segments: Vec<(f64, f64, Rgb, String)> = Vec::with_capacity(data.len());
    let mut max_val = spec.target.unwrap_or(0.0).max(1.0);
    let mut peak_idx = 0usize;
    let mut peak_val = f64::NEG_INFINITY;

    for (idx, d) in data.iter().enumerate() {
        if chart_kind == "waterfall" {
            let k = d.kind.as_deref().unwrap_or(if idx == 0 { "start" } else { "delta" });
            let (lo, hi, rgb, disp) = if k == "total" || k == "start" {
                let top = if k == "total" && d.value == 0.0 { running } else { d.value };
                if k == "start" {
                    running = top;
                }
                (
                    0.0,
                    top.max(0.0),
                    palette.primary,
                    format!("{:.0}{unit}", top),
                )
            } else {
                let prev = running;
                running += d.value;
                let (lo, hi) = if d.value >= 0.0 {
                    (prev.max(0.0), running.max(0.0))
                } else {
                    (running.max(0.0), prev.max(0.0))
                };
                let rgb = if d.value >= 0.0 { Rgb(0x16A34A) } else { Rgb(0xDC2626) };
                let sign = if d.value >= 0.0 { "+" } else { "" };
                (lo, hi, rgb, format!("{sign}{:.0}{unit}", d.value))
            };
            max_val = max_val.max(hi);
            if hi > peak_val {
                peak_val = hi;
                peak_idx = idx;
            }
            segments.push((lo, hi, rgb, disp));
        } else {
            let v = d.value.max(0.0);
            max_val = max_val.max(v);
            if v > peak_val {
                peak_val = v;
                peak_idx = idx;
            }
            let disp = if v.fract().abs() < 0.05 {
                format!("{:.0}{unit}", v)
            } else {
                format!("{:.1}{unit}", v)
            };
            segments.push((0.0, v, palette.primary, disp));
        }
    }
    let scale_max = max_val * 1.12;

    let highlight_idx = match spec.highlight.as_deref() {
        Some("last") => Some(data.len().saturating_sub(1)),
        Some("peak") | None => Some(peak_idx),
        Some(lbl) => data.iter().position(|d| d.label == lbl),
    };

    let n = data.len() as i64;
    let slot_w = plot_w / n.max(1);
    let bar_w = (slot_w * 58 / 100).clamp(240_000, 1_150_000);
    let mut peak_rect_for_callout: Option<(EmuRect, String)> = None;

    for (idx, (d, (lo, hi, base_rgb, disp))) in data.iter().zip(segments.iter()).enumerate() {
        let cx = plot_x + (idx as i64) * slot_w + slot_w / 2;
        let is_hl = highlight_idx == Some(idx) && chart_kind != "waterfall";
        let color = if is_hl { palette.secondary } else { *base_rgb };

        let y_top = baseline_y - ((hi / scale_max) * (plot_h as f64)).round() as i64;
        let y_bot = baseline_y - ((lo / scale_max) * (plot_h as f64)).round() as i64;
        let h = (y_bot - y_top).max(60_000);
        let rect = EmuRect::new(cx - bar_w / 2, y_top, bar_w, h);

        let mut bar = AutoShape::new(
            Geometry::RoundRect { radius: 18_000 },
            Fill::Solid(Color::opaque(color)),
            None,
        );
        if is_hl {
            bar.shadow = Some(subtle_card_shadow(palette.is_dark));
        }
        let bar_id = fresh_shape_id();
        out.shapes.push(Shape::new(bar_id, rect, ShapeKind::Auto(bar)));

        let delay = (idx as u32) * stagger_ms;
        out.animations.push(make_anim(
            bar_id,
            AnimationClass::Entrance,
            AnimationLook::Wipe(AnimationSide::Bottom),
            AnimationStart::WithPrevious,
            delay,
            380,
        ));

        // Value label above bar
        let val_h: Emu = 300_000;
        let val_rect = EmuRect::new(
            cx - slot_w / 2,
            (y_top - val_h - 20_000).max(frame.y + header_h),
            slot_w,
            val_h,
        );
        let mut val_paras = vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: disp.clone(),
                style: RunStyle {
                    font_size: Some(if is_hl { 1150 } else { 1050 }),
                    bold: Some(true),
                    color: Some(color),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut val_paras, val_rect.width, val_rect.height, Insets::default(), 800);
        let val_id = fresh_shape_id();
        out.shapes.push(Shape::new(
            val_id,
            val_rect,
            ShapeKind::TextBox(make_text_body(
                val_paras,
                VerticalAnchor::Bottom,
                Insets::default(),
            )),
        ));
        out.animations.push(make_anim(
            val_id,
            AnimationClass::Entrance,
            AnimationLook::Fade,
            AnimationStart::WithPrevious,
            delay + 180,
            240,
        ));

        // X-axis label
        out.shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(cx - slot_w / 2, baseline_y + 30_000, slot_w, label_h - 30_000),
            ShapeKind::TextBox(make_text_body(
                vec![Paragraph {
                    align: Some(TextAlign::Center),
                    runs: vec![Run {
                        text: d.label.clone(),
                        style: RunStyle {
                            font_size: Some(1100),
                            bold: Some(is_hl),
                            color: Some(if is_hl { palette.text } else { palette.muted }),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                }],
                VerticalAnchor::Top,
                Insets::default(),
            )),
        ));

        if highlight_idx == Some(idx) {
            peak_rect_for_callout = Some((rect, format!("{}: {}", d.label, disp)));
        }
    }

    let bars_done_ms = (data.len() as u32) * stagger_ms + 320;

    // Optional SLA / target reference line wiping left-to-right
    if let Some(target) = spec.target {
        let ty = baseline_y - ((target / scale_max) * (plot_h as f64)).round() as i64;
        if ty > plot_y && ty < baseline_y {
            let mut t_stroke = solid_stroke(Rgb(0xDC2626), 19_050);
            t_stroke.dashed = true;
            t_stroke.dash = LineDash::Dash;
            let line_id = fresh_shape_id();
            out.shapes.push(Shape::new(
                line_id,
                EmuRect::new(plot_x, ty, plot_w, 0),
                ShapeKind::Line(t_stroke),
            ));
            out.animations.push(make_anim(
                line_id,
                AnimationClass::Entrance,
                AnimationLook::Wipe(AnimationSide::Left),
                AnimationStart::WithPrevious,
                bars_done_ms,
                420,
            ));

            let lbl = spec
                .target_label
                .clone()
                .unwrap_or_else(|| format!("Target: {:.0}{unit}", target));
            let lbl_w = (estimate_text_width_emu(&lbl, 950) + 280_000).clamp(1_200_000, plot_w * 55 / 100);
            let badge_h: Emu = 300_000;
            let badge_rect = EmuRect::new(plot_x + plot_w - lbl_w, ty - badge_h - 30_000, lbl_w, badge_h);
            let mut badge_paras = vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: lbl,
                    style: RunStyle {
                        font_size: Some(950),
                        bold: Some(true),
                        color: Some(Rgb(0xFFFFFF)),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }];
            autofit_paragraphs(&mut badge_paras, badge_rect.width, badge_rect.height, Insets::default(), 750);
            let mut badge = AutoShape::new(
                Geometry::RoundRect { radius: 24_000 },
                Fill::Solid(Color::opaque(Rgb(0xDC2626))),
                None,
            );
            badge.text = Some(make_text_body(
                badge_paras,
                VerticalAnchor::Middle,
                Insets::default(),
            ));
            let badge_id = fresh_shape_id();
            out.shapes.push(Shape::new(badge_id, badge_rect, ShapeKind::Auto(badge)));
            out.animations.push(make_anim(
                badge_id,
                AnimationClass::Entrance,
                AnimationLook::Zoom,
                AnimationStart::WithPrevious,
                bars_done_ms + 200,
                260,
            ));
        }
    }

    // Climax highlight callout badge
    if let Some((hl_rect, text)) = peak_rect_for_callout {
        let callout_text = format!("★ {text}");
        let badge_w = (estimate_text_width_emu(&callout_text, 1050) + 320_000).clamp(1_300_000, 3_000_000);
        let badge_h: Emu = 340_000;
        let bx = (hl_rect.x + hl_rect.width / 2 - badge_w / 2)
            .clamp(frame.x, frame.x + frame.width - badge_w);
        let by = (frame.y + header_h + 20_000).min(hl_rect.y - badge_h - 40_000).max(frame.y + header_h);
        let mut callout_paras = vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: callout_text,
                style: RunStyle {
                    font_size: Some(1050),
                    bold: Some(true),
                    color: Some(Rgb(0xFFFFFF)),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut callout_paras, badge_w, badge_h, Insets::default(), 800);
        let mut callout = AutoShape::new(
            Geometry::RoundRect { radius: 40_000 },
            Fill::Solid(Color::opaque(palette.secondary)),
            None,
        );
        callout.shadow = Some(subtle_card_shadow(palette.is_dark));
        callout.text = Some(make_text_body(
            callout_paras,
            VerticalAnchor::Middle,
            Insets::default(),
        ));
        let cid = fresh_shape_id();
        out.shapes.push(Shape::new(cid, EmuRect::new(bx, by, badge_w, badge_h), ShapeKind::Auto(callout)));
        out.animations.push(make_anim(
            cid,
            AnimationClass::Entrance,
            AnimationLook::Zoom,
            AnimationStart::WithPrevious,
            bars_done_ms + 260,
            340,
        ));
    }

    Some(out)
}

// ============================================================================
// 4. Architecture Packet / Request Flow Trace (```arch `trace:`)
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(super) enum ArchTraceInput {
    Shorthand(String),
    Detailed {
        path: Vec<String>,
        #[serde(default)]
        #[allow(dead_code)]
        label: Option<String>,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        duration_ms: Option<u32>,
    },
}

/// Builds glowing animated packet dots moving along `AnimationLook::Motion(dx, dy)`
/// between node centers in an `arch` diagram.
pub(super) fn build_arch_trace_flow(
    traces: &[ArchTraceInput],
    node_centers: &HashMap<String, (Emu, Emu)>,
    slide_size: EmuSize,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> (Vec<Shape>, Vec<Animation>) {
    let mut shapes = Vec::new();
    let mut animations = Vec::new();
    let slide_w = slide_size.width.max(1) as f64;
    let slide_h = slide_size.height.max(1) as f64;
    let dot_size: Emu = 190_000; // ~15pt glowing packet orb
    let trace_colors = [Rgb(0xF59E0B), Rgb(0x10B981), Rgb(0xEC4899), palette.secondary];

    let mut timeline_ms = 200u32;

    for (t_idx, trace) in traces.iter().enumerate() {
        let (hops, color, hop_dur) = match trace {
            ArchTraceInput::Shorthand(s) => {
                let nodes: Vec<String> = s
                    .split("->")
                    .map(|p| p.trim().to_owned())
                    .filter(|p| !p.is_empty())
                    .collect();
                (nodes, trace_colors[t_idx % trace_colors.len()], 560u32)
            }
            ArchTraceInput::Detailed {
                path,
                label: _,
                color,
                duration_ms,
            } => (
                path.clone(),
                color
                    .as_deref()
                    .and_then(parse_hex_rgb)
                    .unwrap_or(trace_colors[t_idx % trace_colors.len()]),
                duration_ms.unwrap_or(560).clamp(200, 1500),
            ),
        };

        for window in hops.windows(2) {
            let (Some(&(sx, sy)), Some(&(dx_pos, dy_pos))) =
                (node_centers.get(&window[0]), node_centers.get(&window[1]))
            else {
                continue;
            };
            let rel_x = (((dx_pos - sx) as f64) / slide_w * 100_000.0).round() as i32;
            let rel_y = (((dy_pos - sy) as f64) / slide_h * 100_000.0).round() as i32;

            let orb_rect = EmuRect::new(sx - dot_size / 2, sy - dot_size / 2, dot_size, dot_size);
            let mut orb = AutoShape::new(
                Geometry::Ellipse,
                Fill::Solid(Color::opaque(color)),
                Some(solid_stroke(Rgb(0xFFFFFF), 19_050)),
            );
            orb.shadow = Some(subtle_card_shadow(palette.is_dark));
            let oid = fresh_shape_id();
            shapes.push(Shape::new(oid, orb_rect, ShapeKind::Auto(orb)));

            // 1. Appear right as this hop starts
            animations.push(make_anim(
                oid,
                AnimationClass::Entrance,
                AnimationLook::Appear,
                AnimationStart::WithPrevious,
                timeline_ms,
                1,
            ));
            // 2. Glide along the exact vector to the destination node
            animations.push(make_anim(
                oid,
                AnimationClass::Path,
                AnimationLook::Motion(rel_x, rel_y),
                AnimationStart::WithPrevious,
                timeline_ms,
                hop_dur,
            ));
            // 3. Fade out as it reaches the next node
            animations.push(make_anim(
                oid,
                AnimationClass::Exit,
                AnimationLook::Fade,
                AnimationStart::WithPrevious,
                timeline_ms + hop_dur.saturating_sub(80),
                120,
            ));

            timeline_ms += hop_dur + 40;
        }
        timeline_ms += 180;
    }

    (shapes, animations)
}
