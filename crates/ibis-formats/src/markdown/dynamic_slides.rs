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

// ============================================================================
// 5. Code Evolution Auto-Morph (```code-morph -> ```code-morph-frame)
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
struct CodeMorphSpec {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    lang: Option<String>,
    #[serde(default)]
    auto_advance_ms: Option<u32>,
    #[serde(default)]
    steps: Vec<CodeMorphStepInput>,
}

#[derive(Debug, Clone, Deserialize)]
struct CodeMorphStepInput {
    label: String,
    code: String,
}

#[derive(Debug, Clone, Deserialize)]
struct CodeMorphFrameRendered {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    lang: Option<String>,
    label: String,
    step_index: usize,
    step_count: usize,
    #[serde(default)]
    auto_advance_ms: Option<u32>,
    lines: Vec<CodeMorphLine>,
}

#[derive(Debug, Clone, Deserialize)]
struct CodeMorphLine {
    text: String,
    morph_key: String,
    #[serde(default)]
    added: bool,
}

fn fnv1a_hex(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:012x}")
}

/// Expands any Markdown slide containing a ` ```code-morph ` fence (with >= 2 steps)
/// into N consecutive Marp slides linked by `<!-- _transition: morph 600ms -->`.
pub(super) fn expand_code_morph_slides(markdown: &str) -> Option<String> {
    if !markdown.contains("code-morph") {
        return None;
    }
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
        if let Some(expanded) = try_expand_single_code_morph_slide(&slide) {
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

fn try_expand_single_code_morph_slide(slide: &str) -> Option<Vec<String>> {
    let lines: Vec<&str> = slide.lines().collect();
    let mut fence_start = None;
    let mut fence_end = None;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if fence_start.is_none() {
            if trimmed == "```code-morph" || trimmed.starts_with("```code-morph ") {
                fence_start = Some(i);
            }
        } else if trimmed == "```" {
            fence_end = Some(i);
            break;
        }
    }
    let (start, end) = (fence_start?, fence_end?);
    let yaml = lines[start + 1..end].join("\n");
    let spec: CodeMorphSpec = serde_saphyr::from_str(&yaml).ok()?;
    if spec.steps.len() < 2 {
        return None;
    }

    let before = lines[..start].join("\n");
    let after = lines[end + 1..].join("\n");
    let total = spec.steps.len();
    let mut prev_keys: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut generated = Vec::with_capacity(total);

    for (s_idx, step) in spec.steps.iter().enumerate() {
        let mut occ: HashMap<String, usize> = HashMap::new();
        let mut step_lines: Vec<CodeMorphLine> = Vec::new();
        let mut cur_keys: std::collections::HashSet<String> = std::collections::HashSet::new();

        for raw_line in step.code.lines() {
            let norm = raw_line.trim().to_owned();
            let count = occ.entry(norm.clone()).or_insert(0);
            let key = format!("!!code-{}-{}", fnv1a_hex(&norm), *count);
            *count += 1;
            let added = s_idx > 0 && !norm.is_empty() && !prev_keys.contains(&key);
            cur_keys.insert(key.clone());
            step_lines.push(CodeMorphLine {
                text: raw_line.to_owned(),
                morph_key: key,
                added,
            });
        }
        prev_keys = cur_keys;

        let mut frame_yaml = String::new();
        if let Some(ref t) = spec.title {
            frame_yaml.push_str(&format!("title: {:?}\n", t));
        }
        if let Some(ref l) = spec.lang {
            frame_yaml.push_str(&format!("lang: {:?}\n", l));
        }
        frame_yaml.push_str(&format!("label: {:?}\n", step.label));
        frame_yaml.push_str(&format!("step_index: {}\n", s_idx));
        frame_yaml.push_str(&format!("step_count: {}\n", total));
        if let Some(ms) = spec.auto_advance_ms {
            frame_yaml.push_str(&format!("auto_advance_ms: {}\n", ms));
        }
        frame_yaml.push_str("lines:\n");
        for cl in &step_lines {
            frame_yaml.push_str(&format!(
                "  - {{ text: {:?}, morph_key: {:?}, added: {} }}\n",
                cl.text, cl.morph_key, cl.added
            ));
        }

        let mut s = String::new();
        if s_idx > 0 {
            s.push_str("<!-- _transition: morph 600ms -->\n");
        }
        if !before.trim().is_empty() {
            s.push_str(before.trim_end());
            s.push('\n');
        }
        s.push_str("```code-morph-frame\n");
        s.push_str(&frame_yaml);
        s.push_str("```\n");
        if s_idx == 0 && !after.trim().is_empty() {
            s.push_str(after.trim_start_matches('\n'));
            if !s.ends_with('\n') {
                s.push('\n');
            }
        }
        generated.push(s);
    }

    Some(generated)
}

pub(super) fn build_code_morph_frame_shapes(
    frame: EmuRect,
    code: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<DynamicVisualOutput> {
    let spec: CodeMorphFrameRendered = serde_saphyr::from_str(code).ok()?;
    if spec.lines.is_empty() {
        return None;
    }
    let mut out = DynamicVisualOutput::default();
    out.auto_advance_ms = spec.auto_advance_ms;
    if spec.step_index > 0 {
        out.morph_transition_ms = Some(600);
    }

    let bg = Rgb::from_rgb(15, 23, 42);
    let chrome_bg = Rgb::from_rgb(30, 41, 59);
    let border_col = Rgb::from_rgb(51, 65, 85);
    let header_h: Emu = 420_000;

    // Window backdrop (decorative, morphs in place)
    let mut backdrop = AutoShape::new(
        Geometry::RoundRect { radius: 10_000 },
        Fill::Solid(Color::opaque(bg)),
        Some(solid_stroke(border_col, 12_700)),
    );
    backdrop.shadow = Some(subtle_card_shadow(true));
    let bg_id = fresh_shape_id();
    out.shapes.push(Shape::new(bg_id, frame, ShapeKind::Auto(backdrop)));
    out.morph_names.push((bg_id, "!!code-window".to_owned()));

    // Header chrome bar
    let bar_id = fresh_shape_id();
    out.shapes.push(Shape::new(
        bar_id,
        EmuRect::new(frame.x, frame.y, frame.width, header_h),
        ShapeKind::Auto(AutoShape::new(
            Geometry::Rect,
            Fill::Solid(Color::opaque(chrome_bg)),
            Some(solid_stroke(border_col, 9_525)),
        )),
    ));
    out.morph_names.push((bar_id, "!!code-chrome".to_owned()));

    // Traffic lights
    let dot_d: Emu = 105_000;
    let dot_y = frame.y + (header_h - dot_d) / 2;
    for (i, rgb) in [
        Rgb::from_rgb(239, 68, 68),
        Rgb::from_rgb(245, 158, 11),
        Rgb::from_rgb(34, 197, 94),
    ]
    .into_iter()
    .enumerate()
    {
        let did = fresh_shape_id();
        out.shapes.push(Shape::new(
            did,
            EmuRect::new(frame.x + 150_000 + (i as i64) * 175_000, dot_y, dot_d, dot_d),
            ShapeKind::Auto(AutoShape::new(
                Geometry::Ellipse,
                Fill::Solid(Color::opaque(rgb)),
                None,
            )),
        ));
        out.morph_names.push((did, format!("!!code-dot-{i}")));
    }

    // Window title + Step badge (non-overlapping)
    let badge_w: Emu = 3_100_000;
    let title_str = spec
        .title
        .clone()
        .or_else(|| spec.lang.as_ref().map(|l| format!("source.{l}")))
        .unwrap_or_else(|| "code".to_owned());
    let title_id = fresh_shape_id();
    out.shapes.push(Shape::new(
        title_id,
        EmuRect::new(
            frame.x + 740_000,
            frame.y,
            (frame.width - 740_000 - badge_w - 160_000).max(800_000),
            header_h,
        ),
        ShapeKind::TextBox(make_text_body(
            vec![Paragraph {
                runs: vec![Run {
                    text: title_str,
                    style: RunStyle {
                        font_size: Some(1100),
                        bold: Some(true),
                        font: Some("Consolas".to_owned()),
                        color: Some(Rgb::from_rgb(148, 163, 184)),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Middle,
            Insets::default(),
        )),
    ));
    out.morph_names.push((title_id, "!!code-title".to_owned()));

    let step_badge_rect = EmuRect::new(
        frame.x + frame.width - badge_w - 100_000,
        frame.y + 45_000,
        badge_w,
        header_h - 90_000,
    );
    let mut step_paras = vec![Paragraph {
        align: Some(TextAlign::Center),
        runs: vec![Run {
            text: format!(
                "Step {}/{} — {}",
                spec.step_index + 1,
                spec.step_count,
                spec.label
            ),
            style: RunStyle {
                font_size: Some(1000),
                bold: Some(true),
                color: Some(Rgb(0xFFFFFF)),
                ..RunStyle::default()
            },
        }],
        ..Paragraph::default()
    }];
    autofit_paragraphs(&mut step_paras, step_badge_rect.width, step_badge_rect.height, Insets::default(), 750);
    let mut step_pill = AutoShape::new(
        Geometry::RoundRect { radius: 30_000 },
        Fill::Solid(Color::opaque(palette.primary)),
        None,
    );
    step_pill.text = Some(make_text_body(step_paras, VerticalAnchor::Middle, Insets::default()));
    let step_id = fresh_shape_id();
    out.shapes.push(Shape::new(step_id, step_badge_rect, ShapeKind::Auto(step_pill)));
    out.morph_names.push((step_id, "!!code-step-badge".to_owned()));

    // Individual code lines (each gets its own Morph ID so unchanged lines glide vertically!)
    let body_y = frame.y + header_h + 110_000;
    let body_h = (frame.height - header_h - 200_000).max(800_000);
    let n = spec.lines.len().min(16);
    let row_h = (body_h / (n.max(1) as i64)).clamp(230_000, 360_000);
    let font_pt = if row_h >= 310_000 { 1250 } else if row_h >= 260_000 { 1100 } else { 950 };

    for (idx, cl) in spec.lines.iter().take(n).enumerate() {
        let y = body_y + (idx as i64) * row_h;
        if cl.added {
            // Subtle green accent bar on left for newly introduced lines (decorative, text: None)
            let hl_rect = EmuRect::new(frame.x + 80_000, y + 10_000, frame.width - 160_000, row_h - 20_000);
            let hl = AutoShape::new(
                Geometry::RoundRect { radius: 8_000 },
                Fill::Solid(Color::opaque(Rgb::from_rgb(20, 53, 44))),
                None,
            );
            out.shapes.push(Shape::new(fresh_shape_id(), hl_rect, ShapeKind::Auto(hl)));
        }

        let line_rect = EmuRect::new(frame.x + 150_000, y, frame.width - 300_000, row_h);
        let prefix = if cl.added { "+ " } else { "  " };
        let line_color = if cl.added {
            Rgb::from_rgb(134, 239, 172)
        } else if cl.text.trim_start().starts_with("//") || cl.text.trim_start().starts_with('#') {
            Rgb::from_rgb(148, 163, 184)
        } else {
            Rgb::from_rgb(241, 245, 249)
        };
        let mut paras = vec![Paragraph {
            runs: vec![
                Run {
                    text: format!("{:>2} {prefix}", idx + 1),
                    style: RunStyle {
                        font_size: Some(font_pt),
                        font: Some("Consolas".to_owned()),
                        color: Some(if cl.added {
                            Rgb::from_rgb(52, 211, 153)
                        } else {
                            Rgb::from_rgb(100, 116, 139)
                        }),
                        ..RunStyle::default()
                    },
                },
                Run {
                    text: cl.text.clone(),
                    style: RunStyle {
                        font_size: Some(font_pt),
                        bold: Some(cl.added),
                        font: Some("Consolas".to_owned()),
                        color: Some(line_color),
                        ..RunStyle::default()
                    },
                },
            ],
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut paras, line_rect.width, line_rect.height, Insets::default(), 750);
        let lid = fresh_shape_id();
        out.shapes.push(Shape::new(
            lid,
            line_rect,
            ShapeKind::TextBox(make_text_body(paras, VerticalAnchor::Middle, Insets::default())),
        ));
        out.morph_names.push((lid, cl.morph_key.clone()));
    }

    Some(out)
}

// ============================================================================
// 6. Interactive Click-Triggered Live Quiz (```quiz)
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
struct QuizSpec {
    question: String,
    #[serde(default)]
    explanation: Option<String>,
    #[serde(default)]
    options: Vec<QuizOptionInput>,
}

#[derive(Debug, Clone, Deserialize)]
struct QuizOptionInput {
    #[serde(default)]
    label: Option<String>,
    text: String,
    #[serde(default)]
    correct: bool,
    #[serde(default)]
    feedback: Option<String>,
}

pub(super) fn build_quiz_shapes(
    frame: EmuRect,
    code: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<DynamicVisualOutput> {
    let spec: QuizSpec = serde_saphyr::from_str(code).ok()?;
    if spec.options.is_empty() {
        return None;
    }

    let mut out = DynamicVisualOutput::default();
    let q_h: Emu = 620_000;
    let expl_h: Emu = if spec.explanation.is_some() { 540_000 } else { 0 };
    let gap: Emu = 140_000;

    // 1. Question banner
    let q_rect = EmuRect::new(frame.x, frame.y, frame.width, q_h);
    let q_bg = if palette.is_dark {
        blend_rgb(palette.primary, palette.surface, 0.72)
    } else {
        blend_rgb(palette.primary, Rgb(0xFFFFFF), 0.88)
    };
    let mut q_paras = vec![Paragraph {
        runs: vec![
            Run {
                text: "Q. ".to_owned(),
                style: RunStyle {
                    font_size: Some(1600),
                    bold: Some(true),
                    color: Some(palette.primary),
                    ..RunStyle::default()
                },
            },
            Run {
                text: spec.question.clone(),
                style: RunStyle {
                    font_size: Some(1500),
                    bold: Some(true),
                    color: Some(palette.text),
                    ..RunStyle::default()
                },
            },
        ],
        ..Paragraph::default()
    }];
    let q_insets = Insets { left: 160_000, right: 160_000, top: 80_000, bottom: 80_000 };
    autofit_paragraphs(&mut q_paras, q_rect.width, q_rect.height, q_insets, 1000);
    let mut q_card = AutoShape::new(
        Geometry::RoundRect { radius: 20_000 },
        Fill::Solid(Color::opaque(q_bg)),
        Some(solid_stroke(palette.primary, 15_875)),
    );
    q_card.text = Some(make_text_body(q_paras, VerticalAnchor::Middle, q_insets));
    out.shapes.push(Shape::new(fresh_shape_id(), q_rect, ShapeKind::Auto(q_card)));

    // 2. Option cards grid (2 columns when >= 4 options, else 1 column)
    let grid_y = frame.y + q_h + gap;
    let grid_h = (frame.height - q_h - expl_h - gap * if expl_h > 0 { 2 } else { 1 }).max(1_200_000);
    let opts = &spec.options[..spec.options.len().min(6)];
    let cols: i64 = if opts.len() >= 4 { 2 } else { 1 };
    let rows: i64 = ((opts.len() as i64) + cols - 1) / cols;
    let col_gap: Emu = 160_000;
    let row_gap: Emu = 120_000;
    let cell_w = (frame.width - col_gap * (cols - 1)) / cols;
    let cell_h = ((grid_h - row_gap * (rows - 1).max(0)) / rows.max(1)).clamp(420_000, 920_000);
    let badge_w: Emu = 760_000;
    let inner_gap: Emu = 70_000;

    let mut correct_card_ids: Vec<ShapeId> = Vec::new();
    let letters = ["A", "B", "C", "D", "E", "F"];

    for (idx, opt) in opts.iter().enumerate() {
        let col = (idx as i64) % cols;
        let row = (idx as i64) / cols;
        let cx = frame.x + col * (cell_w + col_gap);
        let cy = grid_y + row * (cell_h + row_gap);

        let card_w = (cell_w - badge_w - inner_gap).max(1_000_000);
        let card_rect = EmuRect::new(cx, cy, card_w, cell_h);
        let badge_rect = EmuRect::new(cx + card_w + inner_gap, cy + 40_000, badge_w, cell_h - 80_000);

        let lbl = opt
            .label
            .clone()
            .unwrap_or_else(|| letters.get(idx).copied().unwrap_or("?").to_owned());
        let card_bg = if palette.is_dark {
            Rgb::from_rgb(30, 41, 59)
        } else {
            Rgb(0xFFFFFF)
        };
        let mut opt_paras = vec![Paragraph {
            runs: vec![
                Run {
                    text: format!("[{lbl}] "),
                    style: RunStyle {
                        font_size: Some(1350),
                        bold: Some(true),
                        color: Some(palette.primary),
                        ..RunStyle::default()
                    },
                },
                Run {
                    text: opt.text.clone(),
                    style: RunStyle {
                        font_size: Some(1300),
                        color: Some(palette.text),
                        ..RunStyle::default()
                    },
                },
            ],
            ..Paragraph::default()
        }];
        let c_insets = Insets { left: 130_000, right: 110_000, top: 60_000, bottom: 60_000 };
        autofit_paragraphs(&mut opt_paras, card_rect.width, card_rect.height, c_insets, 950);
        let mut opt_card = AutoShape::new(
            Geometry::RoundRect { radius: 18_000 },
            Fill::Solid(Color::opaque(card_bg)),
            Some(solid_stroke(blend_rgb(palette.muted, palette.surface, 0.35), 12_700)),
        );
        opt_card.shadow = Some(subtle_card_shadow(palette.is_dark));
        opt_card.text = Some(make_text_body(opt_paras, VerticalAnchor::Middle, c_insets));
        let card_id = fresh_shape_id();
        out.shapes.push(Shape::new(card_id, card_rect, ShapeKind::Auto(opt_card)));

        if opt.correct {
            correct_card_ids.push(card_id);
        }

        // Click-triggered feedback badge beside the option card (non-overlapping!)
        let (fb_bg, fb_text) = if opt.correct {
            (Rgb(0x16A34A), opt.feedback.clone().unwrap_or_else(|| "✓ 正解".to_owned()))
        } else {
            (Rgb(0x64748B), opt.feedback.clone().unwrap_or_else(|| "✗ 残念".to_owned()))
        };
        let mut fb_paras = vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: fb_text,
                style: RunStyle {
                    font_size: Some(1100),
                    bold: Some(true),
                    color: Some(Rgb(0xFFFFFF)),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut fb_paras, badge_rect.width, badge_rect.height, Insets::default(), 800);
        let mut fb_badge = AutoShape::new(
            Geometry::RoundRect { radius: 22_000 },
            Fill::Solid(Color::opaque(fb_bg)),
            None,
        );
        fb_badge.text = Some(make_text_body(fb_paras, VerticalAnchor::Middle, Insets::default()));
        let fb_id = fresh_shape_id();
        out.shapes.push(Shape::new(fb_id, badge_rect, ShapeKind::Auto(fb_badge)));

        // Clicking this option card reveals its feedback badge via OnShapeClick!
        let mut reveal = make_anim(
            fb_id,
            AnimationClass::Entrance,
            AnimationLook::Zoom,
            AnimationStart::OnClick,
            0,
            280,
        );
        reveal.trigger = AnimationTrigger::OnShapeClick(card_id);
        out.animations.push(reveal);

        // Celebration pulse on correct card, or dim on wrong card
        if opt.correct {
            let mut pulse = make_anim(
                card_id,
                AnimationClass::Emphasis,
                AnimationLook::Scale(105_000, 105_000),
                AnimationStart::WithPrevious,
                0,
                320,
            );
            pulse.auto_reverse = true;
            pulse.trigger = AnimationTrigger::OnShapeClick(card_id);
            out.animations.push(pulse);
        } else {
            let mut dim = make_anim(
                card_id,
                AnimationClass::Emphasis,
                AnimationLook::Scale(96_000, 96_000),
                AnimationStart::WithPrevious,
                0,
                220,
            );
            dim.after_effect = AnimationAfterEffect::Dim(Rgb(0x94A3B8));
            dim.trigger = AnimationTrigger::OnShapeClick(card_id);
            out.animations.push(dim);
        }
    }

    // 3. Explanation reveal banner (triggered when the correct option card is clicked!)
    if let Some(ref expl) = spec.explanation {
        let expl_rect = EmuRect::new(frame.x, frame.y + frame.height - expl_h, frame.width, expl_h);
        let expl_bg = if palette.is_dark {
            Rgb::from_rgb(20, 53, 44)
        } else {
            Rgb::from_rgb(236, 253, 245)
        };
        let mut expl_paras = vec![Paragraph {
            runs: vec![
                Run {
                    text: "解説: ".to_owned(),
                    style: RunStyle {
                        font_size: Some(1200),
                        bold: Some(true),
                        color: Some(Rgb(0x16A34A)),
                        ..RunStyle::default()
                    },
                },
                Run {
                    text: expl.clone(),
                    style: RunStyle {
                        font_size: Some(1150),
                        color: Some(palette.text),
                        ..RunStyle::default()
                    },
                },
            ],
            ..Paragraph::default()
        }];
        let e_insets = Insets { left: 150_000, right: 150_000, top: 60_000, bottom: 60_000 };
        autofit_paragraphs(&mut expl_paras, expl_rect.width, expl_rect.height, e_insets, 850);
        let mut expl_card = AutoShape::new(
            Geometry::RoundRect { radius: 18_000 },
            Fill::Solid(Color::opaque(expl_bg)),
            Some(solid_stroke(Rgb(0x16A34A), 12_700)),
        );
        expl_card.text = Some(make_text_body(expl_paras, VerticalAnchor::Middle, e_insets));
        let expl_id = fresh_shape_id();
        out.shapes.push(Shape::new(expl_id, expl_rect, ShapeKind::Auto(expl_card)));

        let mut reveal_expl = make_anim(
            expl_id,
            AnimationClass::Entrance,
            AnimationLook::Float(AnimationSide::Bottom),
            AnimationStart::WithPrevious,
            120,
            340,
        );
        if let Some(&cid) = correct_card_ids.first() {
            reveal_expl.trigger = AnimationTrigger::OnShapeClick(cid);
        }
        out.animations.push(reveal_expl);
    }

    Some(out)
}

// ============================================================================
// 7. Animated Sankey / Flow Diagram (```sankey)
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
struct SankeySpec {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    stages: Vec<SankeyStageInput>,
    #[serde(default)]
    flows: Vec<SankeyFlowInput>,
}

#[derive(Debug, Clone, Deserialize)]
struct SankeyStageInput {
    name: String,
    #[serde(default)]
    nodes: Vec<SankeyNodeInput>,
}

#[derive(Debug, Clone, Deserialize)]
struct SankeyNodeInput {
    id: String,
    label: String,
    value: f64,
    #[serde(default)]
    color: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum SankeyFlowInput {
    Detailed {
        from: String,
        to: String,
        value: f64,
    },
    Shorthand(String), // "visit -> trial: 420"
}

pub(super) fn build_sankey_shapes(
    frame: EmuRect,
    code: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<DynamicVisualOutput> {
    let spec: SankeySpec = serde_saphyr::from_str(code).ok()?;
    if spec.stages.len() < 2 {
        return None;
    }

    let mut out = DynamicVisualOutput::default();
    let unit = spec.unit.as_deref().unwrap_or("");
    let colors = categorical_palette(palette);

    let title_h: Emu = if spec.title.is_some() { 360_000 } else { 0 };
    if let Some(ref title) = spec.title {
        out.shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(frame.x, frame.y, frame.width, title_h),
            ShapeKind::TextBox(make_text_body(
                vec![Paragraph {
                    runs: vec![Run {
                        text: title.clone(),
                        style: RunStyle {
                            font_size: Some(1450),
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

    let stage_header_h: Emu = 320_000;
    let body_y = frame.y + title_h + stage_header_h + 60_000;
    let body_h = (frame.height - title_h - stage_header_h - 100_000).max(1_200_000);
    let n_stages = spec.stages.len() as i64;
    let col_w: Emu = (frame.width * 22 / 100).clamp(1_300_000, 2_100_000);
    let gutter_w: Emu = ((frame.width - col_w * n_stages) / (n_stages - 1).max(1)).max(450_000);

    let max_stage_total = spec
        .stages
        .iter()
        .map(|s| s.nodes.iter().map(|n| n.value.max(0.0)).sum::<f64>())
        .fold(1.0f64, f64::max);

    // Track node rectangles and color for drawing flows
    let mut node_info: HashMap<String, (usize, EmuRect, Rgb, f64)> = HashMap::new();
    let node_gap: Emu = 110_000;

    for (s_idx, stage) in spec.stages.iter().enumerate() {
        let sx = frame.x + (s_idx as i64) * (col_w + gutter_w);
        // Stage header
        out.shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(sx, frame.y + title_h, col_w, stage_header_h),
            ShapeKind::TextBox(make_text_body(
                vec![Paragraph {
                    align: Some(TextAlign::Center),
                    runs: vec![Run {
                        text: stage.name.clone(),
                        style: RunStyle {
                            font_size: Some(1200),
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

        let n_nodes = stage.nodes.len() as i64;
        let usable_h = (body_h - node_gap * (n_nodes - 1).max(0)).max(600_000);
        let mut cur_y = body_y;
        let stage_delay = (s_idx as u32) * 340;

        for (n_idx, node) in stage.nodes.iter().enumerate() {
            let ratio = (node.value.max(0.0) / max_stage_total).clamp(0.14, 1.0);
            let remaining = (body_y + body_h - cur_y).max(300_000);
            let h = ((usable_h as f64 * ratio).round() as i64)
                .clamp(340_000, remaining);
            let rect = EmuRect::new(sx, cur_y, col_w, h);
            let rgb = node
                .color
                .as_deref()
                .and_then(parse_hex_rgb)
                .unwrap_or(colors[(s_idx * 2 + n_idx) % colors.len()]);

            let val_str = format!("{:.0}{unit}", node.value);
            let mut paras = vec![
                Paragraph {
                    align: Some(TextAlign::Center),
                    runs: vec![Run {
                        text: node.label.clone(),
                        style: RunStyle {
                            font_size: Some(1150),
                            bold: Some(true),
                            color: Some(Rgb(0xFFFFFF)),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                },
                Paragraph {
                    align: Some(TextAlign::Center),
                    runs: vec![Run {
                        text: val_str,
                        style: RunStyle {
                            font_size: Some(1000),
                            color: Some(Rgb::from_rgb(241, 245, 249)),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                },
            ];
            let insets = Insets { left: 70_000, right: 70_000, top: 40_000, bottom: 40_000 };
            autofit_paragraphs(&mut paras, rect.width, rect.height, insets, 800);

            let mut bar = AutoShape::new(
                Geometry::RoundRect { radius: 14_000 },
                Fill::Solid(Color::opaque(rgb)),
                None,
            );
            bar.shadow = Some(subtle_card_shadow(palette.is_dark));
            bar.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
            let nid = fresh_shape_id();
            out.shapes.push(Shape::new(nid, rect, ShapeKind::Auto(bar)));
            out.animations.push(make_anim(
                nid,
                AnimationClass::Entrance,
                AnimationLook::Wipe(AnimationSide::Bottom),
                AnimationStart::WithPrevious,
                stage_delay + (n_idx as u32) * 80,
                340,
            ));

            node_info.insert(node.id.clone(), (s_idx, rect, rgb, node.value.max(1.0)));
            cur_y += h + node_gap;
            if cur_y >= body_y + body_h {
                break;
            }
        }
    }

    // Draw proportional flow ribbons between adjacent stages with Wipe(Left)!
    let mut parsed_flows: Vec<(String, String, f64)> = Vec::new();
    for f in &spec.flows {
        match f {
            SankeyFlowInput::Detailed { from, to, value } => {
                parsed_flows.push((from.clone(), to.clone(), value.max(0.0)));
            }
            SankeyFlowInput::Shorthand(s) => {
                if let Some((edge, val_s)) = s.split_once(':')
                    && let Some((from, to)) = edge.split_once("->")
                    && let Ok(v) = val_s.trim().parse::<f64>()
                {
                    parsed_flows.push((from.trim().to_owned(), to.trim().to_owned(), v.max(0.0)));
                }
            }
        }
    }

    // Track per-gutter flow index so conversion labels never overlap
    let mut gutter_counts: HashMap<usize, usize> = HashMap::new();
    for (from, to, val) in parsed_flows {
        let (Some(&(s_from, r_from, rgb_from, from_total)), Some(&(_, r_to, _, _))) =
            (node_info.get(&from), node_info.get(&to))
        else {
            continue;
        };
        let gx = r_from.x + r_from.width + 25_000;
        let gw = (r_to.x - gx - 25_000).max(160_000);
        let mid_y = ((r_from.y + r_from.height / 2) + (r_to.y + r_to.height / 2)) / 2;
        let band_h = ((val / max_stage_total) * (body_h as f64) * 0.45)
            .round()
            .clamp(70_000.0, 260_000.0) as i64;
        let band_rect = EmuRect::new(gx, mid_y - band_h / 2, gw, band_h);
        let band_color = blend_rgb(rgb_from, palette.surface, 0.55);

        let band = AutoShape::new(
            Geometry::RoundRect { radius: 24_000 },
            Fill::Solid(Color::opaque(band_color)),
            None,
        );
        let bid = fresh_shape_id();
        out.shapes.push(Shape::new(bid, band_rect, ShapeKind::Auto(band)));

        let g_idx = *gutter_counts.entry(s_from).or_insert(0);
        *gutter_counts.get_mut(&s_from).unwrap() += 1;
        let flow_delay = (s_from as u32) * 340 + 220 + (g_idx as u32) * 90;
        out.animations.push(make_anim(
            bid,
            AnimationClass::Entrance,
            AnimationLook::Wipe(AnimationSide::Left),
            AnimationStart::WithPrevious,
            flow_delay,
            360,
        ));

        // Conversion rate badge centered on the flow ribbon (if gutter is wide enough)
        let pct = (val / from_total * 100.0).round();
        let pill_w = gw.min(680_000);
        let pill_h: Emu = 240_000;
        let pill_y = (mid_y - pill_h / 2).clamp(body_y, body_y + body_h - pill_h);
        let pill_rect = EmuRect::new(gx + (gw - pill_w) / 2, pill_y, pill_w, pill_h);
        let mut p_paras = vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: format!("{pct:.0}%"),
                style: RunStyle {
                    font_size: Some(950),
                    bold: Some(true),
                    color: Some(rgb_from),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut p_paras, pill_rect.width, pill_rect.height, Insets::default(), 750);
        let pid = fresh_shape_id();
        out.shapes.push(Shape::new(
            pid,
            pill_rect,
            ShapeKind::TextBox(make_text_body(p_paras, VerticalAnchor::Middle, Insets::default())),
        ));
        out.animations.push(make_anim(
            pid,
            AnimationClass::Entrance,
            AnimationLook::Fade,
            AnimationStart::WithPrevious,
            flow_delay + 180,
            220,
        ));
    }

    Some(out)
}

// ============================================================================
// 8. Architecture Camera Pan & Zoom Tour (```arch `tour: [...]`)
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
struct ArchTourProbe {
    #[serde(default)]
    tour: Vec<String>,
}

/// Expands any Markdown slide containing a ` ```arch ` / ` ```c4 ` fence with `tour: [...]`
/// into N consecutive slides linked by `<!-- _transition: morph 700ms -->`, injecting
/// `focus_zone:` and `tour_step:` into each frame so Morph smoothly pans & zooms per zone.
pub(super) fn expand_arch_tour_slides(markdown: &str) -> Option<String> {
    if !markdown.contains("tour:") {
        return None;
    }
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
        if let Some(expanded) = try_expand_single_arch_tour_slide(&slide) {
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

fn try_expand_single_arch_tour_slide(slide: &str) -> Option<Vec<String>> {
    let lines: Vec<&str> = slide.lines().collect();
    let mut fence_start = None;
    let mut fence_end = None;
    let mut fence_tag = "arch";
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if fence_start.is_none() {
            if trimmed == "```arch" || trimmed.starts_with("```arch ") {
                fence_start = Some(i);
                fence_tag = "arch";
            } else if trimmed == "```c4" || trimmed.starts_with("```c4 ") {
                fence_start = Some(i);
                fence_tag = "c4";
            }
        } else if trimmed == "```" {
            fence_end = Some(i);
            break;
        }
    }
    let (start, end) = (fence_start?, fence_end?);
    let yaml_lines = &lines[start + 1..end];
    let yaml = yaml_lines.join("\n");
    let probe: ArchTourProbe = serde_saphyr::from_str(&yaml).ok()?;
    if probe.tour.is_empty() {
        return None;
    }

    let mut steps = probe.tour;
    if !steps
        .first()
        .is_some_and(|s| s.eq_ignore_ascii_case("all"))
    {
        steps.insert(0, "all".to_owned());
    }
    if steps.len() < 2 {
        return None;
    }

    // Strip the `tour:` top-level key block from the YAML so expanded frames don't re-expand
    let mut base_yaml_lines: Vec<&str> = Vec::with_capacity(yaml_lines.len());
    let mut skipping_tour = false;
    for &l in yaml_lines {
        let trimmed = l.trim_start();
        let indent = l.len() - trimmed.len();
        if indent == 0 && trimmed.starts_with("tour:") {
            skipping_tour = true;
            continue;
        }
        if skipping_tour {
            if !trimmed.is_empty() && indent == 0 && !trimmed.starts_with('-') {
                skipping_tour = false;
            } else {
                continue;
            }
        }
        base_yaml_lines.push(l);
    }
    let base_yaml = base_yaml_lines.join("\n");

    let before = lines[..start].join("\n");
    let after = lines[end + 1..].join("\n");
    let total = steps.len();
    let mut generated = Vec::with_capacity(total);

    for (s_idx, focus) in steps.iter().enumerate() {
        let mut s = String::new();
        if s_idx > 0 {
            s.push_str("<!-- _transition: morph 700ms -->\n");
        }
        if !before.trim().is_empty() {
            s.push_str(before.trim_end());
            s.push('\n');
        }
        s.push_str(&format!("```{fence_tag}\n"));
        s.push_str(&format!("focus_zone: {:?}\n", focus));
        s.push_str(&format!("tour_step: \"{}/{}\"\n", s_idx + 1, total));
        s.push_str(&base_yaml);
        if !base_yaml.ends_with('\n') {
            s.push('\n');
        }
        s.push_str("```\n");
        if s_idx == 0 && !after.trim().is_empty() {
            s.push_str(after.trim_start_matches('\n'));
            if !s.ends_with('\n') {
                s.push('\n');
            }
        }
        generated.push(s);
    }

    Some(generated)
}


