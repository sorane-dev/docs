// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Native PowerPoint shape builders for technical design & architecture slides:
//! - Enhanced code blocks (`title="..."`, `{3,7-9}` line highlights, line numbers)
//! - Native terminal session windows (```terminal / ```console)
//! - YAML-declarative architecture diagrams (```arch / ```c4) with pluggable CSP icon taxonomy
//! - Architecture Decision Record cards (```adr)
//! - Benchmark / performance comparison charts (```bench)

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use ibis_doc_model::{
    AltText, AutoShape, BlipEffects, Color, Crop, Emu, EmuRect, EmuSize, EndSize, Fill, Geometry,
    Insets, LineDash, LineEnd, MediaFormat, MediaId, Paragraph, Picture, Presentation, Rgb, Run,
    RunStyle, Shape, ShapeId, ShapeKind, TextAlign, VerticalAnchor,
};
use serde::Deserialize;

use super::slide_layout::{
    SlidePalette, autofit_paragraphs, highlight_code_line, make_text_body, solid_stroke,
    subtle_card_shadow,
};

// ---------------------------------------------------------------------------
// 1. Code fence metadata + enhanced code block
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct CodeFenceMeta {
    pub lang: String,
    pub title: Option<String>,
    pub highlight_lines: BTreeSet<usize>,
    pub show_line_numbers: bool,
}

/// Parses a Markdown fenced code info string such as:
/// `rust title="slide_layout.rs" {3,7-9}` or `ts file="main.ts" linenos`.
pub(super) fn parse_code_fence_meta(info: Option<&str>) -> CodeFenceMeta {
    let Some(raw) = info else {
        return CodeFenceMeta::default();
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return CodeFenceMeta::default();
    }

    let mut meta = CodeFenceMeta::default();
    let mut chars = trimmed.chars().peekable();
    let mut tokens: Vec<String> = Vec::new();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        let mut tok = String::new();
        let mut in_quote: Option<char> = None;
        while let Some(&c) = chars.peek() {
            if let Some(q) = in_quote {
                tok.push(c);
                chars.next();
                if c == q {
                    in_quote = None;
                }
            } else if c.is_whitespace() {
                break;
            } else {
                if c == '"' || c == '\'' {
                    in_quote = Some(c);
                }
                tok.push(c);
                chars.next();
            }
        }
        if !tok.is_empty() {
            tokens.push(tok);
        }
    }

    for (idx, tok) in tokens.iter().enumerate() {
        if idx == 0 && !tok.starts_with('{') && !tok.contains('=') {
            meta.lang = tok.to_ascii_lowercase();
            continue;
        }
        if let Some(val) = tok
            .strip_prefix("title=")
            .or_else(|| tok.strip_prefix("file="))
            .or_else(|| tok.strip_prefix("path="))
        {
            let unquoted = val.trim_matches(|c| c == '"' || c == '\'').trim();
            if !unquoted.is_empty() {
                meta.title = Some(unquoted.to_owned());
            }
        } else if tok.starts_with('{') && tok.ends_with('}') && tok.len() >= 3 {
            let inner = &tok[1..tok.len() - 1];
            for part in inner.split(',') {
                let part = part.trim();
                if let Some((a, b)) = part.split_once('-') {
                    if let (Ok(start), Ok(end)) =
                        (a.trim().parse::<usize>(), b.trim().parse::<usize>())
                    {
                        let (lo, hi) = if start <= end { (start, end) } else { (end, start) };
                        for n in lo..=hi.min(lo + 500) {
                            if n > 0 {
                                meta.highlight_lines.insert(n);
                            }
                        }
                    }
                } else if let Ok(n) = part.parse::<usize>()
                    && n > 0
                {
                    meta.highlight_lines.insert(n);
                }
            }
        } else if matches!(
            tok.to_ascii_lowercase().as_str(),
            "linenos" | "numbers" | "showlinenumbers" | "line-numbers"
        ) {
            meta.show_line_numbers = true;
        }
    }

    if !meta.highlight_lines.is_empty() || meta.title.is_some() {
        meta.show_line_numbers = true;
    }
    meta
}

/// Renders an enhanced native code block with optional header bar (`title="..."`),
/// muted line numbers, and highlighted focus lines (`{3,7-9}`).
pub(super) fn build_enhanced_code_shapes(
    frame: EmuRect,
    info: Option<&str>,
    code: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Vec<Shape> {
    let meta = parse_code_fence_meta(info);
    let has_header = meta.title.is_some();
    let header_h: Emu = if has_header {
        (frame.height / 7).clamp(320_000, 420_000)
    } else {
        0
    };
    let line_count = code.lines().count().max(1);
    let base_hp = if line_count > 14 {
        1100
    } else if line_count > 9 {
        1250
    } else {
        1400
    };
    let line_num_width = line_count.to_string().len().max(2);
    let mut shapes = Vec::new();

    if has_header {
        // Outer decorative backdrop (text: None so geometric overlap checks ignore it)
        let mut backdrop = AutoShape::new(
            Geometry::RoundRect { radius: 8_000 },
            Fill::Solid(Color::opaque(palette.code_bg)),
            Some(solid_stroke(palette.card_border, 9_525)),
        );
        backdrop.shadow = Some(subtle_card_shadow(palette.is_dark));
        shapes.push(Shape::new(fresh_shape_id(), frame, ShapeKind::Auto(backdrop)));

        // Top title bar
        let header_bg = if palette.is_dark {
            Rgb::from_rgb(30, 41, 59)
        } else {
            Rgb::from_rgb(226, 232, 240)
        };
        let header_fg = if palette.is_dark {
            Rgb::from_rgb(226, 232, 240)
        } else {
            Rgb::from_rgb(15, 23, 42)
        };
        let header_frame = EmuRect::new(frame.x, frame.y, frame.width, header_h);
        let mut header_bar = AutoShape::new(
            Geometry::Rect,
            Fill::Solid(Color::opaque(header_bg)),
            Some(solid_stroke(palette.card_border, 9_525)),
        );
        let mut header_runs = vec![Run {
            text: meta.title.clone().unwrap_or_default(),
            style: RunStyle {
                font_size: Some(1150),
                bold: Some(true),
                font: Some("Consolas".to_string()),
                color: Some(header_fg),
                ..RunStyle::default()
            },
        }];
        if !meta.lang.is_empty() {
            header_runs.push(Run {
                text: format!("   [{}]", meta.lang.to_uppercase()),
                style: RunStyle {
                    font_size: Some(1000),
                    bold: Some(true),
                    font: Some("Consolas".to_string()),
                    color: Some(palette.primary),
                    ..RunStyle::default()
                },
            });
        }
        header_bar.text = Some(make_text_body(
            vec![Paragraph {
                runs: header_runs,
                ..Paragraph::default()
            }],
            VerticalAnchor::Middle,
            Insets {
                left: 160_000,
                right: 160_000,
                top: 30_000,
                bottom: 30_000,
            },
        ));
        shapes.push(Shape::new(
            fresh_shape_id(),
            header_frame,
            ShapeKind::Auto(header_bar),
        ));
    }

    let mut paragraphs = Vec::new();
    if !has_header && !meta.lang.is_empty() {
        paragraphs.push(Paragraph {
            runs: vec![Run {
                text: meta.lang.to_uppercase(),
                style: RunStyle {
                    font_size: Some(1000),
                    bold: Some(true),
                    font: Some("Consolas".to_string()),
                    color: Some(palette.primary),
                    ..RunStyle::default()
                },
            }],
            space_after: 220,
            ..Paragraph::default()
        });
    }

    let gutter_color = if palette.is_dark {
        Rgb::from_rgb(100, 116, 139)
    } else {
        Rgb::from_rgb(148, 163, 184)
    };
    let highlight_marker_color = palette.secondary;

    for (idx, line) in code.lines().enumerate() {
        let line_no = idx + 1;
        let is_hl = meta.highlight_lines.contains(&line_no);
        let mut runs = Vec::new();
        if meta.show_line_numbers {
            let marker = if is_hl { "▸" } else { " " };
            runs.push(Run {
                text: format!("{marker}{line_no:>line_num_width$} │ "),
                style: RunStyle {
                    font_size: Some(base_hp),
                    bold: Some(is_hl),
                    font: Some("Consolas".to_string()),
                    color: Some(if is_hl {
                        highlight_marker_color
                    } else {
                        gutter_color
                    }),
                    ..RunStyle::default()
                },
            });
        }
        let mut line_runs = highlight_code_line(line, &meta.lang, base_hp, palette);
        if is_hl {
            for r in &mut line_runs {
                r.style.bold = Some(true);
            }
        }
        runs.extend(line_runs);
        paragraphs.push(Paragraph {
            runs,
            space_after: 75,
            ..Paragraph::default()
        });
    }

    let body_frame = EmuRect::new(
        frame.x,
        frame.y + header_h,
        frame.width,
        (frame.height - header_h).max(240_000),
    );
    let insets = Insets {
        left: 160_000,
        right: 160_000,
        top: 100_000,
        bottom: 100_000,
    };
    autofit_paragraphs(&mut paragraphs, body_frame.width, body_frame.height, insets, 950);

    if has_header {
        let body = make_text_body(paragraphs, VerticalAnchor::Top, insets);
        shapes.push(Shape::new(
            fresh_shape_id(),
            body_frame,
            ShapeKind::TextBox(body),
        ));
    } else {
        let mut card = AutoShape::new(
            Geometry::RoundRect { radius: 8_000 },
            Fill::Solid(Color::opaque(palette.code_bg)),
            Some(solid_stroke(palette.card_border, 9_525)),
        );
        card.text = Some(make_text_body(paragraphs, VerticalAnchor::Top, insets));
        shapes.push(Shape::new(fresh_shape_id(), frame, ShapeKind::Auto(card)));
    }

    shapes
}

// ---------------------------------------------------------------------------
// 2. Native terminal session window (```terminal / ```console)
// ---------------------------------------------------------------------------

pub(super) fn build_terminal_shapes(
    frame: EmuRect,
    info: Option<&str>,
    code: &str,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> (Vec<Shape>, Vec<ibis_doc_model::animation::Animation>) {
    let meta = parse_code_fence_meta(info);
    let title = meta.title.unwrap_or_else(|| "zsh — terminal".to_string());

    let term_bg = Rgb::from_rgb(15, 23, 42);
    let chrome_bg = Rgb::from_rgb(30, 41, 59);
    let border_col = Rgb::from_rgb(51, 65, 85);
    let header_h: Emu = (frame.height / 7).clamp(320_000, 420_000);

    let mut shapes = Vec::new();

    // Window backdrop (decorative, text: None)
    let mut backdrop = AutoShape::new(
        Geometry::RoundRect { radius: 10_000 },
        Fill::Solid(Color::opaque(term_bg)),
        Some(solid_stroke(border_col, 12_700)),
    );
    backdrop.shadow = Some(subtle_card_shadow(true));
    shapes.push(Shape::new(fresh_shape_id(), frame, ShapeKind::Auto(backdrop)));

    // Top chrome bar (decorative, text: None)
    let bar_frame = EmuRect::new(frame.x, frame.y, frame.width, header_h);
    let bar = AutoShape::new(
        Geometry::Rect,
        Fill::Solid(Color::opaque(chrome_bg)),
        Some(solid_stroke(border_col, 9_525)),
    );
    shapes.push(Shape::new(fresh_shape_id(), bar_frame, ShapeKind::Auto(bar)));

    // Traffic-light dots (decorative, text: None)
    let dot_d: Emu = 110_000;
    let dot_y = frame.y + (header_h - dot_d) / 2;
    for (i, rgb) in [
        Rgb::from_rgb(239, 68, 68),
        Rgb::from_rgb(245, 158, 11),
        Rgb::from_rgb(34, 197, 94),
    ]
    .iter()
    .enumerate()
    {
        let dot_x = frame.x + 150_000 + (i as i64) * 165_000;
        let dot = AutoShape::new(Geometry::Ellipse, Fill::Solid(Color::opaque(*rgb)), None);
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(dot_x, dot_y, dot_d, dot_d),
            ShapeKind::Auto(dot),
        ));
    }

    // Centered window title
    let title_frame = EmuRect::new(
        frame.x + 680_000,
        frame.y,
        (frame.width - 1_360_000).max(400_000),
        header_h,
    );
    let title_body = make_text_body(
        vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: title,
                style: RunStyle {
                    font_size: Some(1100),
                    bold: Some(true),
                    font: Some("Consolas".to_string()),
                    color: Some(Rgb::from_rgb(148, 163, 184)),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }],
        VerticalAnchor::Middle,
        Insets::default(),
    );
    shapes.push(Shape::new(
        fresh_shape_id(),
        title_frame,
        ShapeKind::TextBox(title_body),
    ));

    // Terminal lines
    let line_count = code.lines().count().max(1);
    let base_hp = if line_count > 12 {
        1100
    } else if line_count > 8 {
        1250
    } else {
        1350
    };
    let mut paragraphs = Vec::new();
    for line in code.lines() {
        let trimmed = line.trim_start();
        let runs = if let Some(cmd) = trimmed
            .strip_prefix("$ ")
            .or_else(|| trimmed.strip_prefix("% "))
            .or_else(|| trimmed.strip_prefix("> "))
        {
            let prompt = &trimmed[..2];
            vec![
                Run {
                    text: prompt.to_string(),
                    style: RunStyle {
                        font_size: Some(base_hp),
                        bold: Some(true),
                        font: Some("Consolas".to_string()),
                        color: Some(Rgb::from_rgb(52, 211, 153)),
                        ..RunStyle::default()
                    },
                },
                Run {
                    text: cmd.to_string(),
                    style: RunStyle {
                        font_size: Some(base_hp),
                        bold: Some(true),
                        font: Some("Consolas".to_string()),
                        color: Some(Rgb::from_rgb(248, 250, 252)),
                        ..RunStyle::default()
                    },
                },
            ]
        } else {
            let low = trimmed.to_ascii_lowercase();
            let color = if trimmed.starts_with('#') {
                Rgb::from_rgb(100, 116, 139)
            } else if trimmed.contains("FAIL")
                || trimmed.contains("ERROR")
                || low.starts_with("error")
                || trimmed.contains('✗')
            {
                Rgb::from_rgb(248, 113, 113)
            } else if trimmed.contains("PASS")
                || trimmed.contains("OK")
                || trimmed.contains('✓')
                || trimmed.starts_with("Finished ")
                || trimmed.starts_with("test result: ok")
            {
                Rgb::from_rgb(52, 211, 153)
            } else {
                Rgb::from_rgb(203, 213, 225)
            };
            vec![Run {
                text: line.to_string(),
                style: RunStyle {
                    font_size: Some(base_hp),
                    font: Some("Consolas".to_string()),
                    color: Some(color),
                    ..RunStyle::default()
                },
            }]
        };
        paragraphs.push(Paragraph {
            runs,
            space_after: 70,
            ..Paragraph::default()
        });
    }

    let body_frame = EmuRect::new(
        frame.x,
        frame.y + header_h,
        frame.width,
        (frame.height - header_h).max(240_000),
    );
    let insets = Insets {
        left: 180_000,
        right: 180_000,
        top: 110_000,
        bottom: 110_000,
    };
    autofit_paragraphs(&mut paragraphs, body_frame.width, body_frame.height, insets, 950);
    let body_id = fresh_shape_id();
    shapes.push(Shape::new(
        body_id,
        body_frame,
        ShapeKind::TextBox(make_text_body(paragraphs, VerticalAnchor::Top, insets)),
    ));

    let mut animations = Vec::new();
    let animate = info.is_some_and(|s| {
        s.split_whitespace().any(|tok| {
            let t = tok.trim();
            t.eq_ignore_ascii_case("animate")
                || t.eq_ignore_ascii_case("animate=true")
                || t.eq_ignore_ascii_case("typewriter")
        })
    });
    if animate {
        use ibis_doc_model::animation::{
            Animation, AnimationClass, AnimationLook, AnimationSide, AnimationStart,
        };
        let mut delay_ms = 120u32;
        for (p_idx, line) in code.lines().enumerate() {
            let trimmed = line.trim_start();
            let is_cmd = trimmed.starts_with("$ ")
                || trimmed.starts_with("% ")
                || trimmed.starts_with("> ");
            let (look, dur, step_gap) = if is_cmd {
                (AnimationLook::Wipe(AnimationSide::Left), 380, 480)
            } else {
                (AnimationLook::Fade, 180, 170)
            };
            let mut anim = Animation::effect(body_id, AnimationClass::Entrance, look);
            anim.start = AnimationStart::WithPrevious;
            anim.delay = delay_ms;
            anim.duration = dur;
            anim.paragraph = Some((p_idx as u32, p_idx as u32));
            animations.push(anim);
            delay_ms += step_gap;
        }
    }

    (shapes, animations)
}

// ---------------------------------------------------------------------------
// 3. YAML-declarative Architecture Diagram (```arch / ```c4) + CSP Icon Taxonomy
// ---------------------------------------------------------------------------

/// Provider-qualified icon reference (e.g. `aws:lambda`, `gcp:cloud-run`, `cf:workers`, `db`).
/// Designed so external official CSP SVG icon packs can be resolved by `(provider, service)`
/// later without changing any Markdown/YAML source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CspIconRef {
    pub provider: Option<String>,
    pub service: String,
}

impl CspIconRef {
    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim().to_ascii_lowercase();
        if let Some((prov, svc)) = trimmed.split_once(':') {
            Self {
                provider: Some(prov.trim().to_owned()),
                service: svc.trim().to_owned(),
            }
        } else {
            Self {
                provider: None,
                service: trimmed,
            }
        }
    }

    /// Resolves an official CSP SVG icon first from an in-memory map (WASM / GitHub Vault),
    /// then from local filesystem icon pack directories.
    pub fn resolve_svg_with_memory(
        &self,
        icon_pack_dirs: &[PathBuf],
        in_memory: Option<&BTreeMap<String, Vec<u8>>>,
    ) -> Option<Vec<u8>> {
        if !Self::is_safe_slug(&self.service) {
            return None;
        }
        if let Some(prov) = &self.provider
            && !Self::is_safe_slug(prov)
        {
            return None;
        }
        const MAX_ICON_BYTES: usize = 512 * 1024;
        if let Some(map) = in_memory {
            let mut keys = Vec::new();
            if let Some(prov) = &self.provider {
                keys.push(format!("{prov}:{}", self.service));
                keys.push(format!("{prov}/{}.svg", self.service));
                keys.push(format!(".sorane/icons/{prov}/{}.svg", self.service));
                keys.push(format!("icons/{prov}/{}.svg", self.service));
            } else {
                keys.push(self.service.clone());
                keys.push(format!("{}.svg", self.service));
                keys.push(format!(".sorane/icons/{}.svg", self.service));
                keys.push(format!("icons/{}.svg", self.service));
            }
            for k in keys {
                if let Some(bytes) = map.get(&k)
                    && !bytes.is_empty()
                    && bytes.len() <= MAX_ICON_BYTES
                    && bytes.windows(4).any(|w| w.eq_ignore_ascii_case(b"<svg"))
                {
                    return Some(bytes.clone());
                }
            }
        }
        if let Some(bytes) = self.resolve_svg(icon_pack_dirs) {
            return Some(bytes);
        }
        let is_civic_provider = matches!(self.provider.as_deref(), Some("gov" | "dads" | "civic"));
        if is_civic_provider || self.provider.is_none() {
            let (_, brand) = self.badge_style(Rgb(0x0017C1));
            let hex = format!("#{:06X}", brand.0 & 0x00FF_FFFF);
            if let Some(svg) = builtin_gov_pictogram_svg(&self.service, &hex) {
                return Some(svg.into_bytes());
            }
            if is_civic_provider
                && let Some(svg) = builtin_gov_pictogram_svg("agency", &hex)
            {
                return Some(svg.into_bytes());
            }
        }
        None
    }

    /// Safely resolves an official CSP SVG icon from user-mounted icon pack directories
    /// (e.g. `.sorane/icons/aws/lambda.svg`, `.sorane/icons/gcp/bigquery.svg`, `.sorane/icons/cf/workers.svg`).
    pub fn resolve_svg(&self, icon_pack_dirs: &[PathBuf]) -> Option<Vec<u8>> {
        if icon_pack_dirs.is_empty() || !Self::is_safe_slug(&self.service) {
            return None;
        }
        if let Some(prov) = &self.provider
            && !Self::is_safe_slug(prov)
        {
            return None;
        }
        const MAX_ICON_BYTES: u64 = 512 * 1024;
        for dir in icon_pack_dirs {
            let mut candidates = Vec::new();
            if let Some(prov) = &self.provider {
                candidates.push(dir.join(prov).join(format!("{}.svg", self.service)));
                candidates.push(dir.join(format!("{prov}_{}.svg", self.service)));
                candidates.push(dir.join(format!("{prov}-{}.svg", self.service)));
            } else {
                candidates.push(dir.join(format!("{}.svg", self.service)));
            }
            for path in candidates {
                let Ok(meta) = std::fs::metadata(&path) else {
                    continue;
                };
                if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_ICON_BYTES {
                    continue;
                }
                if let Ok(bytes) = std::fs::read(&path)
                    && bytes
                        .windows(4)
                        .any(|w| w.eq_ignore_ascii_case(b"<svg"))
                {
                    return Some(bytes);
                }
            }
        }
        None
    }

    fn is_safe_slug(s: &str) -> bool {
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    }

    /// Returns `(short_badge_label, brand_rgb)` for built-in vector/shape rendering.
    pub fn badge_style(&self, fallback: Rgb) -> (&'static str, Rgb) {
        if let Some(prov) = self.provider.as_deref() {
            if matches!(prov, "gov" | "dads" | "civic") {
                return match self.service.as_str() {
                    "agency" | "digital" | "building" => ("庁", Rgb(0x0017C1)),
                    "ministry" | "gov" => ("省庁", Rgb(0x00118F)),
                    "municipality" | "city" | "pref" | "local" => ("自治体", Rgb(0x0066BE)),
                    "mynumber" | "card" | "id" => ("マイナ", Rgb(0x0031D8)),
                    "citizen" | "resident" | "people" | "family" => ("国民", Rgb(0x475569)),
                    "enterprise" | "business" => ("民間", Rgb(0xB45309)),
                    "cloud" | "govcloud" | "gov-cloud" => ("GovCloud", Rgb(0x0066BE)),
                    "ai" | "brain" => ("AI", Rgb(0x4F46E5)),
                    "data" | "registry" | "base-registry" => ("データ", Rgb(0x059669)),
                    "security" | "shield" | "cyber" => ("安全", Rgb(0xB91C1C)),
                    "disaster" | "alert" | "bousai" => ("防災", Rgb(0xC2410C)),
                    "medical" | "hospital" | "health" => ("医療", Rgb(0x0284C7)),
                    "mobility" | "car" | "autonomous" => ("移動", Rgb(0x0017C1)),
                    "law" | "statute" | "justice" => ("法令", Rgb(0x1E3A8A)),
                    _ => ("行政", Rgb(0x0017C1)),
                };
            }
            return match prov {
                "aws" => ("AWS", Rgb::from_rgb(234, 138, 0)),
                "gcp" | "google" => ("GCP", Rgb::from_rgb(66, 133, 244)),
                "azure" | "az" => ("AZ", Rgb::from_rgb(0, 120, 212)),
                "oci" | "oracle" => ("OCI", Rgb::from_rgb(248, 0, 0)),
                "sakura" | "sakuracloud" => ("SAKURA", Rgb::from_rgb(230, 80, 140)),
                "cf" | "cloudflare" => ("CF", Rgb::from_rgb(243, 128, 32)),
                "k8s" | "cncf" | "kubernetes" => ("K8S", Rgb::from_rgb(50, 108, 229)),
                "github" | "gh" => ("GH", Rgb::from_rgb(36, 41, 47)),
                _ => ("CSP", fallback),
            };
        }
        match self.service.as_str() {
            "browser" | "web" | "ui" | "frontend" => ("WEB", Rgb::from_rgb(37, 99, 235)),
            "api" | "gateway" | "rest" | "grpc" => ("API", Rgb::from_rgb(14, 165, 233)),
            "db" | "database" | "sql" | "postgres" | "sqlite" => ("DB", Rgb::from_rgb(124, 58, 237)),
            "cache" | "redis" | "mem" => ("MEM", Rgb::from_rgb(220, 38, 38)),
            "queue" | "mq" | "kafka" | "pubsub" | "event" => ("MQ", Rgb::from_rgb(217, 119, 6)),
            "worker" | "job" | "fn" | "lambda" | "compute" => ("RUN", Rgb::from_rgb(234, 88, 12)),
            "auth" | "lock" | "security" | "pki" | "kms" => ("SEC", Rgb::from_rgb(5, 150, 105)),
            "storage" | "bucket" | "s3" | "r2" | "blob" => ("OBJ", Rgb::from_rgb(16, 185, 129)),
            "cdn" | "edge" => ("EDGE", Rgb::from_rgb(243, 128, 32)),
            "ai" | "llm" | "mcp" | "agent" => ("AI", Rgb::from_rgb(147, 51, 234)),
            "user" | "client" | "person" => ("USR", Rgb::from_rgb(71, 85, 105)),
            "code" | "engine" | "rust" | "wasm" => ("ENG", Rgb::from_rgb(180, 83, 9)),
            "doc" | "pptx" | "ooxml" | "pdf" => ("DOC", Rgb::from_rgb(29, 78, 216)),
            _ => ("SVC", fallback),
        }
    }
}

/// Crisp 48×48 DADS/government vector SVG pictograms (pure geometry, no text elements).
fn builtin_gov_pictogram_svg(service: &str, hex: &str) -> Option<String> {
    let body = match service {
        "agency" | "ministry" | "building" | "gov" | "digital" => format!(
            r#"<polygon points="24,6 6,16 42,16" fill="{hex}" opacity="0.9"/><rect x="8" y="18" width="5" height="18" rx="1" fill="{hex}"/><rect x="17" y="18" width="5" height="18" rx="1" fill="{hex}"/><rect x="26" y="18" width="5" height="18" rx="1" fill="{hex}"/><rect x="35" y="18" width="5" height="18" rx="1" fill="{hex}"/><rect x="5" y="38" width="38" height="4" rx="1.5" fill="{hex}"/>"#
        ),
        "municipality" | "city" | "pref" | "local" | "enterprise" | "business" => format!(
            r#"<rect x="8" y="10" width="18" height="30" rx="2" fill="none" stroke="{hex}" stroke-width="2.5"/><rect x="26" y="20" width="14" height="20" rx="2" fill="none" stroke="{hex}" stroke-width="2.5"/><rect x="12" y="15" width="4" height="4" fill="{hex}"/><rect x="18" y="15" width="4" height="4" fill="{hex}"/><rect x="12" y="23" width="4" height="4" fill="{hex}"/><rect x="18" y="23" width="4" height="4" fill="{hex}"/><rect x="30" y="25" width="6" height="4" fill="{hex}"/><rect x="14" y="32" width="6" height="8" fill="{hex}"/>"#
        ),
        "card" | "mynumber" | "id" => format!(
            r#"<rect x="5" y="10" width="38" height="28" rx="4" fill="none" stroke="{hex}" stroke-width="2.6"/><circle cx="15" cy="21" r="4" fill="{hex}"/><path d="M9,32 C9,28 21,28 21,32" fill="{hex}"/><line x1="25" y1="19" x2="37" y2="19" stroke="{hex}" stroke-width="2.5" stroke-linecap="round"/><line x1="25" y1="25" x2="35" y2="25" stroke="{hex}" stroke-width="2.5" stroke-linecap="round"/><line x1="25" y1="31" x2="32" y2="31" stroke="{hex}" stroke-width="2.5" stroke-linecap="round"/>"#
        ),
        "citizen" | "resident" | "people" | "family" => format!(
            r#"<circle cx="18" cy="14" r="5" fill="{hex}"/><path d="M8,36 C8,27 28,27 28,36" fill="{hex}"/><circle cx="32" cy="17" r="4" fill="{hex}" opacity="0.72"/><path d="M26,36 C26,30 40,30 40,36" fill="{hex}" opacity="0.72"/>"#
        ),
        "cloud" | "govcloud" | "gov-cloud" => format!(
            r#"<path d="M14,35 H35 C39.5,35 43,31.5 43,27 C43,23 40,19.8 36.2,19.2 C35.2,13.5 30.2,9 24,9 C18.3,9 13.5,12.8 12.1,18 C8.5,18.6 5,21.9 5,26.2 C5,31.1 9,35 14,35 Z" fill="none" stroke="{hex}" stroke-width="2.8" stroke-linejoin="round"/>"#
        ),
        "ai" | "brain" => format!(
            r#"<circle cx="24" cy="24" r="6" fill="{hex}"/><circle cx="10" cy="14" r="3" fill="{hex}" opacity="0.85"/><circle cx="38" cy="14" r="3" fill="{hex}" opacity="0.85"/><circle cx="10" cy="34" r="3" fill="{hex}" opacity="0.85"/><circle cx="38" cy="34" r="3" fill="{hex}" opacity="0.85"/><line x1="13" y1="16" x2="19" y2="20" stroke="{hex}" stroke-width="2"/><line x1="35" y1="16" x2="29" y2="20" stroke="{hex}" stroke-width="2"/><line x1="13" y1="32" x2="19" y2="28" stroke="{hex}" stroke-width="2"/><line x1="35" y1="32" x2="29" y2="28" stroke="{hex}" stroke-width="2"/>"#
        ),
        "medical" | "hospital" | "health" => format!(
            r#"<rect x="8" y="8" width="32" height="32" rx="5" fill="none" stroke="{hex}" stroke-width="2.6"/><rect x="21" y="14" width="6" height="20" rx="1" fill="{hex}"/><rect x="14" y="21" width="20" height="6" rx="1" fill="{hex}"/>"#
        ),
        "disaster" | "alert" | "bousai" => format!(
            r#"<polygon points="24,8 42,38 6,38" fill="none" stroke="{hex}" stroke-width="2.8" stroke-linejoin="round"/><line x1="24" y1="18" x2="24" y2="28" stroke="{hex}" stroke-width="3" stroke-linecap="round"/><circle cx="24" cy="33" r="2" fill="{hex}"/>"#
        ),
        "mobility" | "car" | "autonomous" => format!(
            r#"<path d="M10,27 L14,17 H34 L38,27 Z" fill="none" stroke="{hex}" stroke-width="2.5" stroke-linejoin="round"/><rect x="7" y="27" width="34" height="9" rx="3" fill="none" stroke="{hex}" stroke-width="2.5"/><circle cx="15" cy="38" r="3.2" fill="{hex}"/><circle cx="33" cy="38" r="3.2" fill="{hex}"/><path d="M17,11 Q24,7 31,11" fill="none" stroke="{hex}" stroke-width="2" stroke-linecap="round"/>"#
        ),
        "law" | "statute" | "justice" => format!(
            r#"<rect x="10" y="7" width="28" height="34" rx="3" fill="none" stroke="{hex}" stroke-width="2.5"/><line x1="16" y1="16" x2="32" y2="16" stroke="{hex}" stroke-width="2.4" stroke-linecap="round"/><line x1="16" y1="23" x2="32" y2="23" stroke="{hex}" stroke-width="2.4" stroke-linecap="round"/><line x1="16" y1="30" x2="26" y2="30" stroke="{hex}" stroke-width="2.4" stroke-linecap="round"/>"#
        ),
        "security" | "shield" | "cyber" => format!(
            r#"<path d="M24,7 L39,13 V24 C39,33 32,39 24,42 C16,39 9,33 9,24 V13 Z" fill="none" stroke="{hex}" stroke-width="2.6" stroke-linejoin="round"/><polyline points="17,24 22,29 31,19" fill="none" stroke="{hex}" stroke-width="2.8" stroke-linecap="round" stroke-linejoin="round"/>"#
        ),
        "data" | "registry" | "base-registry" => format!(
            r#"<ellipse cx="24" cy="13" rx="14" ry="5" fill="none" stroke="{hex}" stroke-width="2.5"/><path d="M10,13 V23 C10,25.8 16.3,28 24,28 C31.7,28 38,25.8 38,23 V13" fill="none" stroke="{hex}" stroke-width="2.5"/><path d="M10,23 V33 C10,35.8 16.3,38 24,38 C31.7,38 38,35.8 38,33 V23" fill="none" stroke="{hex}" stroke-width="2.5"/>"#
        ),
        _ => return None,
    };
    Some(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48" width="48" height="48">{body}</svg>"#
    ))
}

/// Resolve an icon reference (external pack or built-in civic/gov SVG pictogram)
/// and register it in `presentation` as an SVG `MediaId`.
pub(super) fn resolve_icon_svg_media(
    icon_spec: &str,
    fallback: Rgb,
    icon_pack_dirs: &[PathBuf],
    in_memory_icons: Option<&BTreeMap<String, Vec<u8>>>,
    presentation: &mut Presentation,
) -> Option<(MediaId, EmuSize)> {
    let icon_ref = CspIconRef::parse(icon_spec);
    let bytes = icon_ref
        .resolve_svg_with_memory(icon_pack_dirs, in_memory_icons)
        .or_else(|| {
            let hex = format!("#{:06X}", fallback.0 & 0x00FF_FFFF);
            builtin_gov_pictogram_svg(&icon_ref.service, &hex).map(|s| s.into_bytes())
        })?;
    let mid = presentation.add_media(MediaFormat::Svg, bytes);
    Some((mid, EmuSize::new(457_200, 457_200)))
}

#[derive(Debug, Clone, Deserialize)]
struct ArchSpec {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    direction: Option<String>,
    #[serde(default)]
    zones: Vec<ArchZoneSpec>,
    #[serde(default)]
    nodes: Vec<ArchNodeSpec>,
    #[serde(default)]
    edges: Vec<ArchEdgeInput>,
    #[serde(default)]
    trace: Vec<super::dynamic_slides::ArchTraceInput>,
    #[serde(default)]
    focus_zone: Option<String>,
    #[serde(default)]
    tour_step: Option<String>,
    #[serde(default)]
    notes: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ArchZoneSpec {
    #[serde(default)]
    #[allow(dead_code)]
    id: String,
    label: String,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    boundary: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    region: Option<String>,
    #[serde(default)]
    cidr: Option<String>,
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    nodes: Vec<ArchNodeSpec>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum ArchNodeSpec {
    Detailed {
        id: String,
        label: String,
        #[serde(default)]
        sub: Option<String>,
        #[serde(default)]
        icon: Option<String>,
        #[serde(default)]
        shape: Option<String>,
    },
    Mapping(BTreeMap<String, String>),
    Compact(String),
}

impl ArchNodeSpec {
    fn into_parts(self) -> (String, String, Option<String>, Option<String>, Option<String>) {
        match self {
            ArchNodeSpec::Detailed { id, label, sub, icon, shape } => (id, label, sub, icon, shape),
            ArchNodeSpec::Mapping(map) => {
                if let Some((id, label)) = map.into_iter().next() {
                    (id.trim().to_owned(), label.trim().to_owned(), None, None, None)
                } else {
                    (String::new(), String::new(), None, None, None)
                }
            }
            ArchNodeSpec::Compact(s) => {
                if let Some((id, rest)) = s.split_once(':') {
                    (id.trim().to_owned(), rest.trim().to_owned(), None, None, None)
                } else {
                    let t = s.trim().to_owned();
                    (t.clone(), t, None, None, None)
                }
            }
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum ArchEdgeInput {
    Detailed {
        from: String,
        to: String,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        style: Option<String>,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        bidirectional: bool,
    },
    Mapping(BTreeMap<String, String>),
    Compact(String),
}

#[derive(Debug, Clone)]
struct ArchEdge {
    from: String,
    to: String,
    label: Option<String>,
    dashed: bool,
    bidirectional: bool,
    color: Option<String>,
}

fn push_edge_chain(chain: &str, label: Option<String>, out: &mut Vec<ArchEdge>) {
    // Support `<-->` (bidirectional dashed), `<->` (bidirectional solid),
    // `-->` (dashed), and `->` (solid), including chained segments.
    let mut rest = chain.trim();
    let mut nodes: Vec<String> = Vec::new();
    let mut ops: Vec<(bool, bool)> = Vec::new(); // (dashed, bidirectional)

    while !rest.is_empty() {
        let next_op = ["<-->", "<->", "-->", "->"]
            .iter()
            .filter_map(|op| rest.find(op).map(|pos| (pos, *op)))
            .min_by_key(|(pos, op)| (*pos, std::cmp::Reverse(op.len())));
        if let Some((pos, op)) = next_op {
            let left = rest[..pos].trim();
            if !left.is_empty() {
                nodes.push(left.to_owned());
            }
            let dashed = op == "-->" || op == "<-->";
            let bidirectional = op == "<->" || op == "<-->";
            ops.push((dashed, bidirectional));
            rest = rest[pos + op.len()..].trim();
        } else {
            if !rest.is_empty() {
                nodes.push(rest.to_owned());
            }
            break;
        }
    }

    for (idx, pair) in nodes.windows(2).enumerate() {
        let (dashed, bidirectional) = ops.get(idx).copied().unwrap_or((false, false));
        out.push(ArchEdge {
            from: pair[0].clone(),
            to: pair[1].clone(),
            label: label.clone(),
            dashed,
            bidirectional,
            color: None,
        });
    }
}

fn parse_arch_edges(inputs: Vec<ArchEdgeInput>) -> Vec<ArchEdge> {
    let mut out = Vec::new();
    for item in inputs {
        match item {
            ArchEdgeInput::Detailed {
                from,
                to,
                label,
                style,
                color,
                bidirectional,
            } => out.push(ArchEdge {
                from: from.trim().to_owned(),
                to: to.trim().to_owned(),
                label: label.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
                dashed: style
                    .as_deref()
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case("dashed")),
                bidirectional,
                color,
            }),
            ArchEdgeInput::Mapping(map) => {
                for (chain, label) in map {
                    let lbl = (!label.trim().is_empty()).then(|| label.trim().to_owned());
                    push_edge_chain(&chain, lbl, &mut out);
                }
            }
            ArchEdgeInput::Compact(line) => {
                let (chain, label) = match line.split_once(':') {
                    Some((lhs, rhs)) => (
                        lhs.trim(),
                        Some(rhs.trim().to_owned()).filter(|s| !s.is_empty()),
                    ),
                    None => (line.trim(), None),
                };
                push_edge_chain(chain, label, &mut out);
            }
        }
    }
    out
}

pub(super) fn zone_accent_color(name: Option<&str>, idx: usize, palette: &SlidePalette) -> Rgb {
    if let Some(raw) = name {
        let trimmed = raw.trim();
        if trimmed.starts_with('#')
            && let Some(rgb) = crate::design_system::parse_hex_color(trimmed)
        {
            return rgb;
        }
        return match trimmed.to_ascii_lowercase().as_str() {
            "orange" | "amber" | "aws" | "cf" | "cloudflare" => Rgb::from_rgb(234, 88, 12),
            "blue" | "gcp" | "azure" | "k8s" => Rgb::from_rgb(37, 99, 235),
            "navy" => Rgb::from_rgb(15, 65, 165),
            "teal" => Rgb::from_rgb(13, 148, 136),
            "green" | "emerald" | "security" => Rgb::from_rgb(5, 150, 105),
            "purple" | "violet" | "ai" => Rgb::from_rgb(124, 58, 237),
            "red" | "rose" => Rgb::from_rgb(220, 38, 38),
            "slate" | "gray" => Rgb::from_rgb(71, 85, 105),
            _ => palette.primary,
        };
    }
    let cycle = [
        palette.primary,
        palette.secondary,
        Rgb::from_rgb(124, 58, 237),
        Rgb::from_rgb(5, 150, 105),
    ];
    cycle[idx % cycle.len()]
}

pub(super) fn tint_rgb(base: Rgb, is_dark: bool) -> Rgb {
    if is_dark {
        Rgb::from_rgb(
            (base.r() as u16 / 6 + 22).min(255) as u8,
            (base.g() as u16 / 6 + 28).min(255) as u8,
            (base.b() as u16 / 6 + 38).min(255) as u8,
        )
    } else {
        Rgb::from_rgb(
            (255 - (255 - base.r() as u16) / 10) as u8,
            (255 - (255 - base.g() as u16) / 10) as u8,
            (255 - (255 - base.b() as u16) / 10) as u8,
        )
    }
}

/// Renders a YAML-declarative architecture diagram (` ```arch ` / ` ```c4 `) as
/// native editable PowerPoint shapes (zone backdrops, node cards with CSP badges,
/// and directional arrow connectors with protocol pills).
pub(super) fn build_arch_shapes(
    frame: EmuRect,
    yaml: &str,
    palette: &SlidePalette,
    icon_pack_dirs: &[PathBuf],
    in_memory_icons: Option<&BTreeMap<String, Vec<u8>>>,
    presentation: &mut Presentation,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<super::dynamic_slides::DynamicVisualOutput> {
    let mut spec: ArchSpec = serde_saphyr::from_str(yaml).ok()?;
    if spec.zones.is_empty() && !spec.nodes.is_empty() {
        spec.zones.push(ArchZoneSpec {
            id: "default".to_string(),
            label: spec.title.clone().unwrap_or_else(|| "System".to_string()),
            color: None,
            boundary: None,
            provider: None,
            region: None,
            cidr: None,
            account: None,
            nodes: std::mem::take(&mut spec.nodes),
        });
    }
    if spec.zones.is_empty() {
        return None;
    }

    let is_tour = spec.focus_zone.is_some();
    let focused_idx: Option<usize> = spec.focus_zone.as_deref().and_then(|fz| {
        if fz.eq_ignore_ascii_case("all") {
            None
        } else {
            let needle = fz.trim().to_ascii_lowercase();
            spec.zones.iter().position(|z| {
                z.id.trim().to_ascii_lowercase() == needle
                    || z.label.trim().to_ascii_lowercase() == needle
                    || z.label.to_ascii_lowercase().contains(&needle)
            })
        }
    });

    let edges = parse_arch_edges(spec.edges);
    let mut shapes = Vec::new();
    let mut morph_names: Vec<(ShapeId, String)> = Vec::new();

    // Optional top diagram title strip (with tour step badge when touring!)
    let title_text = match (&spec.title, &spec.tour_step, &spec.focus_zone) {
        (Some(t), Some(step), Some(fz)) if !fz.eq_ignore_ascii_case("all") => {
            Some(format!("{t}  —  Focus: {fz} ({step})"))
        }
        (Some(t), Some(step), _) => Some(format!("{t}  —  Overview ({step})")),
        (Some(t), None, _) => Some(t.clone()),
        (None, Some(step), Some(fz)) if !fz.eq_ignore_ascii_case("all") => {
            Some(format!("Focus: {fz} ({step})"))
        }
        (None, Some(step), _) => Some(format!("Architecture Overview ({step})")),
        (None, None, _) => None,
    };
    let title_h: Emu = if title_text.is_some() { 320_000 } else { 0 };
    if let Some(title) = title_text {
        let title_frame = EmuRect::new(frame.x, frame.y, frame.width, title_h);
        let body = make_text_body(
            vec![Paragraph {
                runs: vec![Run {
                    text: title,
                    style: RunStyle {
                        font_size: Some(1300),
                        bold: Some(true),
                        color: Some(palette.muted),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Middle,
            Insets::default(),
        );
        let tid = fresh_shape_id();
        shapes.push(Shape::new(tid, title_frame, ShapeKind::TextBox(body)));
        if is_tour {
            morph_names.push((tid, "!!arch-title".to_owned()));
        }
    }

    let arch_notes_h: Emu = if spec.notes.is_empty() {
        0
    } else {
        ((spec.notes.len() as i64) * 145_000 + 50_000).clamp(200_000, 440_000)
    };
    let canvas = EmuRect::new(
        frame.x,
        frame.y + title_h,
        frame.width,
        (frame.height - title_h - arch_notes_h - if arch_notes_h > 0 { 40_000 } else { 0 }).max(800_000),
    );

    let is_tb = spec
        .direction
        .as_deref()
        .is_some_and(|d| matches!(d.trim().to_ascii_lowercase().as_str(), "tb" | "td" | "down" | "vertical"));

    let zone_count = spec.zones.len();
    let zone_header_h: Emu = 300_000;
    let zone_pad: Emu = 100_000;

    let gutter_w: Emu = if !is_tb && zone_count > 1 {
        (canvas.width / (zone_count as i64 * 4)).clamp(560_000, 900_000)
    } else {
        0
    };
    let gutter_h: Emu = if is_tb && zone_count > 1 {
        (canvas.height / (zone_count as i64 * 4)).clamp(360_000, 560_000)
    } else {
        0
    };
    let total_zone_w = (canvas.width - gutter_w * (zone_count.saturating_sub(1) as i64))
        .max(900_000 * zone_count as i64);
    let mut zone_ws: Vec<Emu> = Vec::with_capacity(zone_count);
    let mut zone_xs: Vec<Emu> = Vec::with_capacity(zone_count);
    if is_tb {
        for _ in 0..zone_count {
            zone_ws.push(canvas.width);
            zone_xs.push(canvas.x);
        }
    } else if let Some(fi) = focused_idx
        && zone_count >= 2
    {
        let other_min: Emu = 1_400_000;
        let focus_w = (total_zone_w * 50 / 100)
            .min(total_zone_w - other_min * (zone_count as i64 - 1))
            .max(total_zone_w / zone_count as i64);
        let other_w = ((total_zone_w - focus_w) / (zone_count as i64 - 1)).max(900_000);
        let mut cur_x = canvas.x;
        for z_idx in 0..zone_count {
            let w = if z_idx == fi { focus_w } else { other_w };
            zone_xs.push(cur_x);
            zone_ws.push(w);
            cur_x += w + gutter_w;
        }
    } else {
        let eq_w = (total_zone_w / zone_count as i64).max(900_000);
        for z_idx in 0..zone_count {
            zone_xs.push(canvas.x + (z_idx as i64) * (eq_w + gutter_w));
            zone_ws.push(eq_w);
        }
    }

    let zone_h = if is_tb {
        ((canvas.height - gutter_h * (zone_count.saturating_sub(1) as i64)) / zone_count as i64)
            .max(760_000)
    } else {
        canvas.height
    };

    // Map node id -> (zone_index, rect) for inter-zone and same-zone edge routing
    let mut node_rects: BTreeMap<String, (usize, EmuRect)> = BTreeMap::new();

    for (z_idx, zone) in spec.zones.into_iter().enumerate() {
        let zone_w = zone_ws[z_idx];
        let (zx, zy) = if is_tb {
            (canvas.x, canvas.y + (z_idx as i64) * (zone_h + gutter_h))
        } else {
            (zone_xs[z_idx], canvas.y)
        };
        let z_rect = EmuRect::new(zx, zy, zone_w, zone_h);
        let is_focused = focused_idx == Some(z_idx);
        let is_dimmed = focused_idx.is_some() && !is_focused;
        let base_accent = zone_accent_color(zone.color.as_deref(), z_idx, palette);
        let accent = if is_dimmed { palette.muted } else { base_accent };

        // Zone backdrop (solid bold border + shadow when spotlighted in tour!)
        let mut stroke = solid_stroke(accent, if is_focused { 25_400 } else { 12_700 });
        if !is_focused {
            stroke.dashed = true;
            stroke.dash = LineDash::Dash;
        }
        let mut zone_box = AutoShape::new(
            Geometry::RoundRect { radius: 9_000 },
            Fill::Solid(Color::opaque(tint_rgb(accent, palette.is_dark))),
            Some(stroke),
        );
        if is_focused {
            zone_box.shadow = Some(subtle_card_shadow(palette.is_dark));
        }
        let zid = fresh_shape_id();
        shapes.push(Shape::new(zid, z_rect, ShapeKind::Auto(zone_box)));
        if is_tour {
            morph_names.push((zid, format!("!!arch-zone-{z_idx}")));
        }

        // Zone header label (strictly in reserved top band above nodes)
        let header_frame = EmuRect::new(
            zx + 90_000,
            zy + 30_000,
            (zone_w - 180_000).max(400_000),
            zone_header_h - 30_000,
        );
        let mut zone_meta_parts: Vec<String> = Vec::new();
        if let Some(b) = zone.boundary.as_deref().filter(|s| !s.trim().is_empty()) {
            zone_meta_parts.push(b.trim().to_owned());
        }
        if let Some(p) = zone.provider.as_deref().filter(|s| !s.trim().is_empty()) {
            zone_meta_parts.push(p.trim().to_owned());
        }
        if let Some(r) = zone.region.as_deref().filter(|s| !s.trim().is_empty()) {
            zone_meta_parts.push(r.trim().to_owned());
        }
        if let Some(c) = zone.cidr.as_deref().filter(|s| !s.trim().is_empty()) {
            zone_meta_parts.push(c.trim().to_owned());
        }
        if let Some(a) = zone.account.as_deref().filter(|s| !s.trim().is_empty()) {
            zone_meta_parts.push(a.trim().to_owned());
        }
        let mut header_runs = vec![Run {
            text: zone.label,
            style: RunStyle {
                font_size: Some(if is_focused { 1250 } else { 1150 }),
                bold: Some(true),
                color: Some(accent),
                ..RunStyle::default()
            },
        }];
        if !zone_meta_parts.is_empty() {
            header_runs.push(Run {
                text: format!("  [{}]", zone_meta_parts.join(" · ")),
                style: RunStyle {
                    font_size: Some(850),
                    bold: Some(false),
                    color: Some(palette.muted),
                    ..RunStyle::default()
                },
            });
        }
        let mut header_paras = vec![Paragraph {
            runs: header_runs,
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut header_paras, header_frame.width, header_frame.height, Insets::default(), 850);
        let header_body = make_text_body(header_paras, VerticalAnchor::Middle, Insets::default());
        let zhid = fresh_shape_id();
        shapes.push(Shape::new(zhid, header_frame, ShapeKind::TextBox(header_body)));
        if is_tour {
            morph_names.push((zhid, format!("!!arch-zhead-{z_idx}")));
        }

        let n_count = zone.nodes.len();
        if n_count == 0 {
            continue;
        }
        let body_y = zy + zone_header_h + 30_000;
        let body_h = (zone_h - zone_header_h - 110_000).max(340_000);

        let (node_w, node_h, node_gap, start_x, start_y) = if is_tb {
            let gap: Emu = if n_count > 1 { 180_000 } else { 0 };
            let avail_w = (zone_w - zone_pad * 2).max(600_000);
            let nw = ((avail_w - gap * (n_count as i64 - 1)) / n_count as i64)
                .clamp(600_000, 2_800_000);
            let nh = body_h.clamp(340_000, 880_000);
            let used_w = nw * n_count as i64 + gap * (n_count as i64 - 1);
            let sx = zx + zone_pad + ((avail_w - used_w) / 2).max(0);
            let sy = body_y + ((body_h - nh) / 2).max(0);
            (nw, nh, gap, sx, sy)
        } else {
            let gap: Emu = if n_count > 1 { 160_000 } else { 0 };
            let nh = ((body_h - gap * (n_count as i64 - 1)) / n_count as i64)
                .clamp(380_000, 1_150_000);
            let used_h = nh * n_count as i64 + gap * (n_count as i64 - 1);
            let sy = body_y + ((body_h - used_h) / 2).max(0);
            let nw = (zone_w - zone_pad * 2).max(600_000);
            (nw, nh, gap, zx + zone_pad, sy)
        };

        for (n_idx, node_spec) in zone.nodes.into_iter().enumerate() {
            let (id, label, sub, icon, node_shape) = node_spec.into_parts();
            let (nx, ny) = if is_tb {
                (start_x + (n_idx as i64) * (node_w + node_gap), start_y)
            } else {
                (start_x, start_y + (n_idx as i64) * (node_h + node_gap))
            };
            let n_rect = EmuRect::new(nx, ny, node_w, node_h);
            let node_morph_id = format!("!!arch-node-{id}");
            node_rects.insert(id, (z_idx, n_rect));

            let icon_ref = icon.as_deref().map(CspIconRef::parse);
            let resolved_svg = icon_ref
                .as_ref()
                .and_then(|r| r.resolve_svg_with_memory(icon_pack_dirs, in_memory_icons));
            let (badge_txt, badge_rgb) = icon_ref
                .as_ref()
                .map(|r| r.badge_style(accent))
                .unwrap_or(("SVC", accent));

            let card_bg = if palette.is_dark {
                Rgb::from_rgb(30, 41, 59)
            } else {
                Rgb::from_rgb(255, 255, 255)
            };

            if let Some(svg_bytes) = resolved_svg {
                let node_geom = match node_shape.as_deref().map(|s| s.trim().to_ascii_lowercase()).as_deref() {
                    Some("cloud" | "callout" | "cloud-callout") => crate::geometry::preset("cloudCallout")
                        .or_else(|| crate::geometry::preset("cloud"))
                        .unwrap_or(Geometry::RoundRect { radius: 24_000 }),
                    _ => Geometry::RoundRect { radius: 8_000 },
                };
                let mut card = AutoShape::new(
                    node_geom,
                    Fill::Solid(Color::opaque(card_bg)),
                    Some(solid_stroke(badge_rgb, 15_875)),
                );
                card.shadow = Some(subtle_card_shadow(palette.is_dark));
                shapes.push(Shape::new(fresh_shape_id(), n_rect, ShapeKind::Auto(card)));

                let icon_pad: Emu = 90_000;
                let icon_side = (n_rect.height - icon_pad * 2).clamp(240_000, 440_000);
                let icon_rect = EmuRect::new(
                    n_rect.x + icon_pad,
                    n_rect.y + (n_rect.height - icon_side) / 2,
                    icon_side,
                    icon_side,
                );
                let mid = presentation.add_media(MediaFormat::Svg, svg_bytes);
                let icon_sid = fresh_shape_id();
                let icon_name = icon.clone().unwrap_or_else(|| badge_txt.to_string());
                shapes.push(Shape::new(
                    icon_sid,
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
                            title: icon_name.clone(),
                            description: format!("CSP icon {icon_name}"),
                        },
                        decorative: false,
                        name: format!("CSP Icon {icon_name}"),
                        geometry: None,
                        effects: BlipEffects::default(),
                        tile: None,
                        fill_rect: None,
                        artistic_effect: None,
                    }),
                ));

                let text_x = icon_rect.x + icon_rect.width + 70_000;
                let text_w = (n_rect.x + n_rect.width - text_x - 80_000).max(300_000);
                let text_rect = EmuRect::new(
                    text_x,
                    n_rect.y + 30_000,
                    text_w,
                    (n_rect.height - 60_000).max(240_000),
                );
                let mut paras = vec![Paragraph {
                    runs: vec![Run {
                        text: label,
                        style: RunStyle {
                            font_size: Some(1250),
                            bold: Some(true),
                            color: Some(palette.text),
                            ..RunStyle::default()
                        },
                    }],
                    space_after: if sub.is_some() { 50 } else { 0 },
                    ..Paragraph::default()
                }];
                if let Some(sub_txt) = sub {
                    paras.push(Paragraph {
                        runs: vec![Run {
                            text: sub_txt,
                            style: RunStyle {
                                font_size: Some(1000),
                                color: Some(palette.muted),
                                ..RunStyle::default()
                            },
                        }],
                        ..Paragraph::default()
                    });
                }
                let insets = Insets {
                    left: 30_000,
                    right: 40_000,
                    top: 30_000,
                    bottom: 30_000,
                };
                autofit_paragraphs(&mut paras, text_rect.width, text_rect.height, insets, 850);
                shapes.push(Shape::new(
                    fresh_shape_id(),
                    text_rect,
                    ShapeKind::TextBox(make_text_body(paras, VerticalAnchor::Middle, insets)),
                ));
            } else {
                let mut paras = vec![Paragraph {
                    runs: vec![
                        Run {
                            text: format!("[{badge_txt}] "),
                            style: RunStyle {
                                font_size: Some(1050),
                                bold: Some(true),
                                font: Some("Consolas".to_string()),
                                color: Some(badge_rgb),
                                ..RunStyle::default()
                            },
                        },
                        Run {
                            text: label,
                            style: RunStyle {
                                font_size: Some(1250),
                                bold: Some(true),
                                color: Some(palette.text),
                                ..RunStyle::default()
                            },
                        },
                    ],
                    space_after: if sub.is_some() { 60 } else { 0 },
                    ..Paragraph::default()
                }];
                if let Some(sub_txt) = sub {
                    paras.push(Paragraph {
                        runs: vec![Run {
                            text: sub_txt,
                            style: RunStyle {
                                font_size: Some(1000),
                                color: Some(palette.muted),
                                ..RunStyle::default()
                            },
                        }],
                        ..Paragraph::default()
                    });
                }
                let insets = Insets {
                    left: 120_000,
                    right: 110_000,
                    top: 60_000,
                    bottom: 60_000,
                };
                autofit_paragraphs(&mut paras, n_rect.width, n_rect.height, insets, 900);

                let node_geom = match node_shape.as_deref().map(|s| s.trim().to_ascii_lowercase()).as_deref() {
                    Some("cloud" | "callout" | "cloud-callout") => crate::geometry::preset("cloudCallout")
                        .or_else(|| crate::geometry::preset("cloud"))
                        .unwrap_or(Geometry::RoundRect { radius: 24_000 }),
                    _ => Geometry::RoundRect { radius: 8_000 },
                };
                let mut card = AutoShape::new(
                    node_geom,
                    Fill::Solid(Color::opaque(card_bg)),
                    Some(solid_stroke(badge_rgb, 15_875)),
                );
                card.shadow = Some(subtle_card_shadow(palette.is_dark));
                card.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
                let nid = fresh_shape_id();
                shapes.push(Shape::new(nid, n_rect, ShapeKind::Auto(card)));
                if is_tour {
                    morph_names.push((nid, node_morph_id));
                }
            }
        }
    }

    let make_arrow_stroke = |dashed: bool, bidirectional: bool, color: Option<&str>| {
        let rgb = color
            .map(|c| zone_accent_color(Some(c), 0, palette))
            .unwrap_or(palette.primary);
        let mut s = solid_stroke(rgb, 19_050);
        s.tail = LineEnd::Triangle(EndSize { width: 1, length: 1 });
        if bidirectional {
            s.head = LineEnd::Triangle(EndSize { width: 1, length: 1 });
        }
        if dashed {
            s.dashed = true;
            s.dash = LineDash::Dash;
        }
        s
    };

    // Draw inter-zone arrows + protocol labels inside reserved gutters, plus same-zone arrows!
    let mut gutter_edges: BTreeMap<usize, Vec<(Emu, Option<String>, bool, bool, Option<String>)>> = BTreeMap::new();
    for edge in &edges {
        let (Some(&(z_from, r_from)), Some(&(z_to, r_to))) =
            (node_rects.get(&edge.from), node_rects.get(&edge.to))
        else {
            continue;
        };
        if z_from != z_to {
            let g_idx = z_from.min(z_to);
            let mid = if is_tb {
                (r_from.x + r_from.width / 2 + r_to.x + r_to.width / 2) / 2
            } else {
                (r_from.y + r_from.height / 2 + r_to.y + r_to.height / 2) / 2
            };
            gutter_edges.entry(g_idx).or_default().push((
                mid,
                edge.label.clone(),
                edge.dashed,
                edge.bidirectional,
                edge.color.clone(),
            ));
        } else {
            // Same-zone connector in the gap between nodes (zero overlap!)
            let arrow_stroke = make_arrow_stroke(edge.dashed, edge.bidirectional, edge.color.as_deref());
            if is_tb {
                let (left_r, right_r) = if r_from.x <= r_to.x {
                    (r_from, r_to)
                } else {
                    (r_to, r_from)
                };
                let gap_start = left_r.x + left_r.width;
                let gap_len = right_r.x - gap_start;
                if gap_len > 40_000 {
                    let cy = left_r.y + left_r.height / 2;
                    shapes.push(Shape::new(
                        fresh_shape_id(),
                        EmuRect::new(gap_start + 15_000, cy, (gap_len - 30_000).max(20_000), 0),
                        ShapeKind::Line(arrow_stroke),
                    ));
                }
            } else {
                let (top_r, bot_r) = if r_from.y <= r_to.y {
                    (r_from, r_to)
                } else {
                    (r_to, r_from)
                };
                let gap_start = top_r.y + top_r.height;
                let gap_len = bot_r.y - gap_start;
                if gap_len > 40_000 {
                    let cx = top_r.x + top_r.width / 2;
                    shapes.push(Shape::new(
                        fresh_shape_id(),
                        EmuRect::new(cx, gap_start + 15_000, 0, (gap_len - 30_000).max(20_000)),
                        ShapeKind::Line(arrow_stroke),
                    ));
                }
            }
        }
    }

    for (g_idx, items) in gutter_edges {
        let count = items.len();
        for (i, (raw_pos, label, dashed, bidirectional, color)) in items.into_iter().enumerate() {
            let arrow_stroke = make_arrow_stroke(dashed, bidirectional, color.as_deref());
            if is_tb {
                let gy = canvas.y + (g_idx as i64) * (zone_h + gutter_h) + zone_h;
                let x = if count == 1 {
                    raw_pos
                } else {
                    canvas.x + (canvas.width * (i as i64 + 1)) / (count as i64 + 1)
                };
                let arrow_y = gy + 30_000;
                let arrow_h = (gutter_h - 60_000).max(120_000);
                shapes.push(Shape::new(
                    fresh_shape_id(),
                    EmuRect::new(x, arrow_y, 0, arrow_h),
                    ShapeKind::Line(arrow_stroke),
                ));

                if let Some(proto) = label {
                    let pill_w: Emu = 1_100_000;
                    let pill_h: Emu = (gutter_h - 40_000).clamp(220_000, 300_000);
                    let pill_x = (x + 40_000).min(canvas.x + canvas.width - pill_w);
                    let pill_frame = EmuRect::new(
                        pill_x,
                        gy + (gutter_h - pill_h) / 2,
                        pill_w,
                        pill_h,
                    );
                    let mut pill_paras = vec![Paragraph {
                        runs: vec![Run {
                            text: proto,
                            style: RunStyle {
                                font_size: Some(850),
                                bold: Some(true),
                                font: Some("Consolas".to_string()),
                                color: Some(palette.primary),
                                ..RunStyle::default()
                            },
                        }],
                        ..Paragraph::default()
                    }];
                    autofit_paragraphs(
                        &mut pill_paras,
                        pill_frame.width,
                        pill_frame.height,
                        Insets::default(),
                        700,
                    );
                    shapes.push(Shape::new(
                        fresh_shape_id(),
                        pill_frame,
                        ShapeKind::TextBox(make_text_body(
                            pill_paras,
                            VerticalAnchor::Middle,
                            Insets::default(),
                        )),
                    ));
                }
            } else {
                let gx = zone_xs[g_idx] + zone_ws[g_idx];
                let y = if count == 1 {
                    raw_pos
                } else {
                    canvas.y
                        + zone_header_h
                        + ((canvas.height - zone_header_h) * (i as i64 + 1)) / (count as i64 + 1)
                };
                let arrow_x = gx + 35_000;
                let arrow_w = (gutter_w - 70_000).max(120_000);
                shapes.push(Shape::new(
                    fresh_shape_id(),
                    EmuRect::new(arrow_x, y, arrow_w, 0),
                    ShapeKind::Line(arrow_stroke),
                ));

                if let Some(proto) = label {
                    let pill_h: Emu = 280_000;
                    let pill_frame = EmuRect::new(
                        gx + 10_000,
                        y - pill_h - 20_000,
                        (gutter_w - 20_000).max(200_000),
                        pill_h,
                    );
                    let mut pill_paras = vec![Paragraph {
                        align: Some(TextAlign::Center),
                        runs: vec![Run {
                            text: proto,
                            style: RunStyle {
                                font_size: Some(850),
                                bold: Some(true),
                                font: Some("Consolas".to_string()),
                                color: Some(palette.primary),
                                ..RunStyle::default()
                            },
                        }],
                        ..Paragraph::default()
                    }];
                    autofit_paragraphs(
                        &mut pill_paras,
                        pill_frame.width,
                        pill_frame.height,
                        Insets::default(),
                        700,
                    );
                    shapes.push(Shape::new(
                        fresh_shape_id(),
                        pill_frame,
                        ShapeKind::TextBox(make_text_body(
                            pill_paras,
                            VerticalAnchor::Middle,
                            Insets::default(),
                        )),
                    ));
                }
            }
        }
    }

    if arch_notes_h > 0 {
        let nr = EmuRect::new(
            frame.x,
            canvas.y + canvas.height + 40_000,
            frame.width,
            arch_notes_h,
        );
        let mut nbox = AutoShape::new(
            Geometry::RoundRect { radius: 4_000 },
            Fill::Solid(Color::opaque(palette.surface_subtle)),
            Some(solid_stroke(palette.card_border, 9_525)),
        );
        let mut paras: Vec<Paragraph> = spec
            .notes
            .iter()
            .map(|n| Paragraph {
                runs: vec![Run {
                    text: n.clone(),
                    style: RunStyle {
                        font_size: Some(850),
                        color: Some(palette.muted),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            })
            .collect();
        let insets = Insets { left: 70_000, right: 70_000, top: 25_000, bottom: 25_000 };
        autofit_paragraphs(&mut paras, nr.width, nr.height, insets, 700);
        nbox.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
        shapes.push(Shape::new(fresh_shape_id(), nr, ShapeKind::Auto(nbox)));
    }

    let mut animations = Vec::new();
    if !spec.trace.is_empty() {
        let node_centers: std::collections::HashMap<String, (Emu, Emu)> = node_rects
            .iter()
            .map(|(k, (_, r))| (k.clone(), (r.x + r.width / 2, r.y + r.height / 2)))
            .collect();
        let (trace_shapes, trace_anims) = super::dynamic_slides::build_arch_trace_flow(
            &spec.trace,
            &node_centers,
            presentation.slide_size,
            palette,
            fresh_shape_id,
        );
        shapes.extend(trace_shapes);
        animations.extend(trace_anims);
    }

    let morph_transition_ms = if spec
        .tour_step
        .as_deref()
        .is_some_and(|s| !s.starts_with("1/"))
    {
        Some(700)
    } else {
        None
    };

    Some(super::dynamic_slides::DynamicVisualOutput {
        shapes,
        animations,
        morph_names,
        auto_advance_ms: None,
        morph_transition_ms,
    })
}

// ---------------------------------------------------------------------------
// 4. Native ADR Decision Card (```adr)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct AdrSpec {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    context: Option<String>,
    #[serde(default)]
    decision: Option<String>,
    #[serde(default)]
    options: Vec<AdrOption>,
    #[serde(default)]
    consequences: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct AdrOption {
    name: String,
    #[serde(default)]
    chosen: bool,
    #[serde(default)]
    pros: Option<String>,
    #[serde(default)]
    cons: Option<String>,
}

pub(super) fn build_adr_shapes(
    frame: EmuRect,
    yaml: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<Vec<Shape>> {
    let spec: AdrSpec = serde_saphyr::from_str(yaml).ok()?;
    let status = spec
        .status
        .as_deref()
        .unwrap_or("PROPOSED")
        .trim()
        .to_ascii_uppercase();
    let status_rgb = match status.as_str() {
        "ACCEPTED" | "APPROVED" => Rgb::from_rgb(5, 150, 105),
        "DEPRECATED" | "REJECTED" => Rgb::from_rgb(220, 38, 38),
        "SUPERSEDED" => Rgb::from_rgb(100, 116, 139),
        _ => Rgb::from_rgb(217, 119, 6),
    };

    let mut shapes = Vec::new();
    let gap: Emu = 110_000;
    let mut y = frame.y;

    // 1. Header row: Status pill + ADR ID/Title
    let header_h: Emu = 380_000;
    let badge_w: Emu = 1_550_000;
    let mut badge = AutoShape::new(
        Geometry::RoundRect { radius: 45_000 },
        Fill::Solid(Color::opaque(status_rgb)),
        None,
    );
    badge.text = Some(make_text_body(
        vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: status,
                style: RunStyle {
                    font_size: Some(1100),
                    bold: Some(true),
                    font: Some("Consolas".to_string()),
                    color: Some(Rgb::from_rgb(255, 255, 255)),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }],
        VerticalAnchor::Middle,
        Insets::default(),
    ));
    shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(frame.x, y, badge_w, header_h),
        ShapeKind::Auto(badge),
    ));

    let heading_text = match (&spec.id, &spec.title) {
        (Some(id), Some(t)) => format!("{id}: {t}"),
        (Some(id), None) => id.clone(),
        (None, Some(t)) => t.clone(),
        (None, None) => "Architecture Decision Record".to_string(),
    };
    let title_box = make_text_body(
        vec![Paragraph {
            runs: vec![Run {
                text: heading_text,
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
    );
    shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(
            frame.x + badge_w + 140_000,
            y,
            (frame.width - badge_w - 140_000).max(500_000),
            header_h,
        ),
        ShapeKind::TextBox(title_box),
    ));
    y += header_h + gap;

    // 2. Context & Decision band
    let has_summary = spec.context.is_some() || spec.decision.is_some();
    let has_conseq = spec.consequences.is_some();
    let conseq_h: Emu = if has_conseq { 520_000 } else { 0 };
    let remaining_after_header = (frame.y + frame.height - y).max(600_000);

    if has_summary {
        let sum_h = if spec.options.is_empty() {
            (remaining_after_header - conseq_h - if has_conseq { gap } else { 0 }).max(480_000)
        } else {
            (remaining_after_header * 28 / 100).clamp(560_000, 1_100_000)
        };
        let mut paras = Vec::new();
        if let Some(ctx_txt) = &spec.context {
            paras.push(Paragraph {
                runs: vec![
                    Run {
                        text: "Context: ".to_string(),
                        style: RunStyle {
                            font_size: Some(1200),
                            bold: Some(true),
                            color: Some(palette.primary),
                            ..RunStyle::default()
                        },
                    },
                    Run {
                        text: ctx_txt.clone(),
                        style: RunStyle {
                            font_size: Some(1200),
                            color: Some(palette.text),
                            ..RunStyle::default()
                        },
                    },
                ],
                space_after: 90,
                ..Paragraph::default()
            });
        }
        if let Some(dec_txt) = &spec.decision {
            paras.push(Paragraph {
                runs: vec![
                    Run {
                        text: "Decision: ".to_string(),
                        style: RunStyle {
                            font_size: Some(1200),
                            bold: Some(true),
                            color: Some(status_rgb),
                            ..RunStyle::default()
                        },
                    },
                    Run {
                        text: dec_txt.clone(),
                        style: RunStyle {
                            font_size: Some(1200),
                            bold: Some(true),
                            color: Some(palette.text),
                            ..RunStyle::default()
                        },
                    },
                ],
                ..Paragraph::default()
            });
        }
        let insets = Insets {
            left: 160_000,
            right: 140_000,
            top: 80_000,
            bottom: 80_000,
        };
        autofit_paragraphs(&mut paras, frame.width, sum_h, insets, 950);
        let mut card = AutoShape::new(
            Geometry::RoundRect { radius: 8_000 },
            Fill::Solid(Color::opaque(palette.surface_subtle)),
            Some(solid_stroke(palette.card_border, 9_525)),
        );
        card.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(frame.x, y, frame.width, sum_h),
            ShapeKind::Auto(card),
        ));
        y += sum_h + gap;
    }

    // 3. Side-by-side Option comparison cards
    if !spec.options.is_empty() {
        let opt_h = (frame.y + frame.height - y - conseq_h - if has_conseq { gap } else { 0 })
            .max(700_000);
        let n = spec.options.len();
        let col_gap: Emu = 140_000;
        let col_w = ((frame.width - col_gap * (n as i64 - 1)) / n as i64).max(700_000);
        for (i, opt) in spec.options.into_iter().enumerate() {
            let ox = frame.x + (i as i64) * (col_w + col_gap);
            let o_rect = EmuRect::new(ox, y, col_w, opt_h);
            let border_col = if opt.chosen {
                status_rgb
            } else {
                palette.card_border
            };
            let border_w = if opt.chosen { 22_225 } else { 9_525 };
            let tag = if opt.chosen { "✓ CHOSEN  " } else { "OPTION  " };

            let mut paras = vec![Paragraph {
                runs: vec![
                    Run {
                        text: tag.to_string(),
                        style: RunStyle {
                            font_size: Some(1050),
                            bold: Some(true),
                            font: Some("Consolas".to_string()),
                            color: Some(if opt.chosen { status_rgb } else { palette.muted }),
                            ..RunStyle::default()
                        },
                    },
                    Run {
                        text: opt.name,
                        style: RunStyle {
                            font_size: Some(1300),
                            bold: Some(true),
                            color: Some(palette.text),
                            ..RunStyle::default()
                        },
                    },
                ],
                space_after: 110,
                ..Paragraph::default()
            }];
            if let Some(pros) = opt.pros {
                paras.push(Paragraph {
                    runs: vec![
                        Run {
                            text: "+ ".to_string(),
                            style: RunStyle {
                                font_size: Some(1150),
                                bold: Some(true),
                                color: Some(Rgb::from_rgb(5, 150, 105)),
                                ..RunStyle::default()
                            },
                        },
                        Run {
                            text: pros,
                            style: RunStyle {
                                font_size: Some(1150),
                                color: Some(palette.text),
                                ..RunStyle::default()
                            },
                        },
                    ],
                    space_after: 80,
                    ..Paragraph::default()
                });
            }
            if let Some(cons) = opt.cons {
                paras.push(Paragraph {
                    runs: vec![
                        Run {
                            text: "− ".to_string(),
                            style: RunStyle {
                                font_size: Some(1150),
                                bold: Some(true),
                                color: Some(Rgb::from_rgb(220, 38, 38)),
                                ..RunStyle::default()
                            },
                        },
                        Run {
                            text: cons,
                            style: RunStyle {
                                font_size: Some(1150),
                                color: Some(palette.muted),
                                ..RunStyle::default()
                            },
                        },
                    ],
                    ..Paragraph::default()
                });
            }

            let insets = Insets {
                left: 150_000,
                right: 140_000,
                top: 110_000,
                bottom: 100_000,
            };
            autofit_paragraphs(&mut paras, o_rect.width, o_rect.height, insets, 950);
            let card_bg = if opt.chosen {
                tint_rgb(status_rgb, palette.is_dark)
            } else {
                palette.surface_subtle
            };
            let mut card = AutoShape::new(
                Geometry::RoundRect { radius: 8_000 },
                Fill::Solid(Color::opaque(card_bg)),
                Some(solid_stroke(border_col, border_w)),
            );
            card.shadow = Some(subtle_card_shadow(palette.is_dark));
            card.text = Some(make_text_body(paras, VerticalAnchor::Top, insets));
            shapes.push(Shape::new(fresh_shape_id(), o_rect, ShapeKind::Auto(card)));
        }
        y += opt_h + gap;
    }

    // 4. Consequences strip
    if let Some(conseq) = spec.consequences {
        let rem_h = (frame.y + frame.height - y).max(340_000);
        let mut paras = vec![Paragraph {
            runs: vec![
                Run {
                    text: "Consequences: ".to_string(),
                    style: RunStyle {
                        font_size: Some(1150),
                        bold: Some(true),
                        color: Some(palette.secondary),
                        ..RunStyle::default()
                    },
                },
                Run {
                    text: conseq,
                    style: RunStyle {
                        font_size: Some(1150),
                        color: Some(palette.text),
                        ..RunStyle::default()
                    },
                },
            ],
            ..Paragraph::default()
        }];
        let insets = Insets {
            left: 150_000,
            right: 140_000,
            top: 60_000,
            bottom: 60_000,
        };
        autofit_paragraphs(&mut paras, frame.width, rem_h, insets, 950);
        let mut strip = AutoShape::new(
            Geometry::RoundRect { radius: 6_000 },
            Fill::Solid(Color::opaque(palette.surface_subtle)),
            Some(solid_stroke(palette.card_border, 9_525)),
        );
        strip.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(frame.x, y, frame.width, rem_h),
            ShapeKind::Auto(strip),
        ));
    }

    Some(shapes)
}

// ---------------------------------------------------------------------------
// 5. Native Benchmark Comparison (```bench)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct BenchSpec {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default = "default_true")]
    lower_is_better: bool,
    #[serde(default)]
    items: Vec<BenchItem>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
struct BenchItem {
    label: String,
    value: f64,
    #[serde(default)]
    baseline: bool,
    #[serde(default)]
    highlight: bool,
}

fn parse_bench_spec(raw: &str) -> Option<BenchSpec> {
    if let Ok(spec) = serde_saphyr::from_str::<BenchSpec>(raw)
        && !spec.items.is_empty()
    {
        return Some(spec);
    }
    // Fallback simple syntax: `Label: 420ms` per line
    let mut items = Vec::new();
    let mut detected_unit: Option<String> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((lhs, rhs)) = trimmed.split_once(':') else {
            continue;
        };
        let rhs = rhs.trim();
        let num_end = rhs
            .find(|c: char| !c.is_ascii_digit() && c != '.' && c != ',')
            .unwrap_or(rhs.len());
        let num_str = rhs[..num_end].replace(',', "");
        if let Ok(val) = num_str.parse::<f64>() {
            let unit = rhs[num_end..].trim();
            if detected_unit.is_none() && !unit.is_empty() {
                detected_unit = Some(unit.to_owned());
            }
            items.push(BenchItem {
                label: lhs.trim().to_owned(),
                value: val,
                baseline: items.is_empty(),
                highlight: false,
            });
        }
    }
    if items.is_empty() {
        return None;
    }
    Some(BenchSpec {
        title: None,
        unit: detected_unit,
        lower_is_better: true,
        items,
    })
}

fn format_bench_value(v: f64, unit: &str) -> String {
    let num = if (v.fract()).abs() < 1e-6 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.1}")
    };
    if unit.is_empty() {
        num
    } else {
        format!("{num} {unit}")
    }
}

pub(super) fn build_bench_shapes(
    frame: EmuRect,
    raw: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<Vec<Shape>> {
    let spec = parse_bench_spec(raw)?;
    let unit = spec.unit.as_deref().unwrap_or("");
    let max_val = spec
        .items
        .iter()
        .map(|it| it.value.abs())
        .fold(0.0_f64, f64::max)
        .max(1e-9);

    let baseline_val = spec
        .items
        .iter()
        .find(|it| it.baseline)
        .or_else(|| spec.items.first())
        .map(|it| it.value)
        .unwrap_or(max_val);
    let best_idx = spec
        .items
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            if spec.lower_is_better {
                a.value.total_cmp(&b.value)
            } else {
                b.value.total_cmp(&a.value)
            }
        })
        .map(|(i, _)| i)
        .unwrap_or(0);
    let best_val = spec.items[best_idx].value;

    let speedup_badge = if spec.items.len() >= 2 && baseline_val > 0.0 && best_val > 0.0 {
        if spec.lower_is_better && baseline_val > best_val {
            let ratio = baseline_val / best_val;
            Some(format!("{ratio:.1}x faster"))
        } else if !spec.lower_is_better && best_val > baseline_val {
            let ratio = best_val / baseline_val;
            Some(format!("{ratio:.1}x higher"))
        } else {
            None
        }
    } else {
        None
    };

    let mut shapes = Vec::new();
    let mut y = frame.y;
    let header_h: Emu = if spec.title.is_some() || speedup_badge.is_some() {
        380_000
    } else {
        0
    };

    if header_h > 0 {
        let badge_w: Emu = if speedup_badge.is_some() { 1_650_000 } else { 0 };
        if let Some(title) = &spec.title {
            let title_body = make_text_body(
                vec![Paragraph {
                    runs: vec![Run {
                        text: title.clone(),
                        style: RunStyle {
                            font_size: Some(1400),
                            bold: Some(true),
                            color: Some(palette.text),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                }],
                VerticalAnchor::Middle,
                Insets::default(),
            );
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(
                    frame.x,
                    y,
                    (frame.width - badge_w - 100_000).max(500_000),
                    header_h,
                ),
                ShapeKind::TextBox(title_body),
            ));
        }
        if let Some(badge_txt) = speedup_badge {
            let mut pill = AutoShape::new(
                Geometry::RoundRect { radius: 45_000 },
                Fill::Solid(Color::opaque(Rgb::from_rgb(5, 150, 105))),
                None,
            );
            pill.text = Some(make_text_body(
                vec![Paragraph {
                    align: Some(TextAlign::Center),
                    runs: vec![Run {
                        text: badge_txt,
                        style: RunStyle {
                            font_size: Some(1150),
                            bold: Some(true),
                            font: Some("Consolas".to_string()),
                            color: Some(Rgb::from_rgb(255, 255, 255)),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                }],
                VerticalAnchor::Middle,
                Insets::default(),
            ));
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(frame.x + frame.width - badge_w, y, badge_w, header_h),
                ShapeKind::Auto(pill),
            ));
        }
        y += header_h + 120_000;
    }

    let n = spec.items.len();
    let avail_h = (frame.y + frame.height - y).max(400_000);
    let row_gap: Emu = if n > 1 { 120_000 } else { 0 };
    let row_h = ((avail_h - row_gap * (n as i64 - 1)) / n as i64).clamp(320_000, 680_000);
    let label_w: Emu = (frame.width * 28 / 100).clamp(1_300_000, 2_500_000);
    let value_w: Emu = 1_250_000;
    let bar_x = frame.x + label_w + 100_000;
    let bar_max_w = (frame.width - label_w - value_w - 200_000).max(600_000);
    let track_h = (row_h * 56 / 100).clamp(180_000, 320_000);
    let track_bg = if palette.is_dark {
        Rgb::from_rgb(30, 41, 59)
    } else {
        Rgb::from_rgb(226, 232, 240)
    };

    for (idx, item) in spec.items.into_iter().enumerate() {
        let ry = y + (idx as i64) * (row_h + row_gap);
        let is_best = item.highlight || idx == best_idx;
        let bar_color = if is_best {
            Rgb::from_rgb(5, 150, 105)
        } else {
            palette.primary
        };

        // Label
        let lbl_body = make_text_body(
            vec![Paragraph {
                runs: vec![Run {
                    text: item.label,
                    style: RunStyle {
                        font_size: Some(1250),
                        bold: Some(is_best),
                        color: Some(if is_best { palette.text } else { palette.muted }),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Middle,
            Insets::default(),
        );
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(frame.x, ry, label_w, row_h),
            ShapeKind::TextBox(lbl_body),
        ));

        // Track (decorative, text: None)
        let ty = ry + (row_h - track_h) / 2;
        let track = AutoShape::new(
            Geometry::RoundRect { radius: 45_000 },
            Fill::Solid(Color::opaque(track_bg)),
            None,
        );
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(bar_x, ty, bar_max_w, track_h),
            ShapeKind::Auto(track),
        ));

        // Proportional bar (decorative, text: None)
        let frac = (item.value.abs() / max_val).clamp(0.04, 1.0);
        let fill_w = ((bar_max_w as f64) * frac).round() as Emu;
        let bar = AutoShape::new(
            Geometry::RoundRect { radius: 45_000 },
            Fill::Solid(Color::opaque(bar_color)),
            None,
        );
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(bar_x, ty, fill_w.max(120_000), track_h),
            ShapeKind::Auto(bar),
        ));

        // Value text
        let val_body = make_text_body(
            vec![Paragraph {
                align: Some(TextAlign::Right),
                runs: vec![Run {
                    text: format_bench_value(item.value, unit),
                    style: RunStyle {
                        font_size: Some(1250),
                        bold: Some(is_best),
                        font: Some("Consolas".to_string()),
                        color: Some(if is_best { bar_color } else { palette.text }),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Middle,
            Insets::default(),
        );
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(bar_x + bar_max_w + 80_000, ry, value_w, row_h),
            ShapeKind::TextBox(val_body),
        ));
    }

    Some(shapes)
}

// ---------------------------------------------------------------------------
// 6. Native Bitfield / Packet / Binary Protocol Diagram (```bitfield / ```packet)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct BitfieldSpec {
    #[serde(default)]
    title: Option<String>,
    #[serde(default = "default_word_bits")]
    bits: u32,
    #[serde(default)]
    fields: Vec<BitfieldField>,
}

fn default_word_bits() -> u32 {
    32
}

#[derive(Debug, Clone, Deserialize)]
struct BitfieldField {
    name: String,
    bits: u32,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    note: Option<String>,
}

/// Renders a YAML-declarative bitfield / binary packet header diagram as
/// proportional native editable PowerPoint shapes wrapped into `bits`-wide rows.
pub(super) fn build_bitfield_shapes(
    frame: EmuRect,
    yaml: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<Vec<Shape>> {
    let spec: BitfieldSpec = serde_saphyr::from_str(yaml).ok()?;
    if spec.fields.is_empty() {
        return None;
    }
    let word_bits = spec.bits.clamp(4, 128);

    // Pack fields into rows of `word_bits`, splitting fields that span row boundaries.
    let mut rows: Vec<Vec<(String, u32, Option<String>, Option<String>)>> = Vec::new();
    let mut cur_row = Vec::new();
    let mut cur_used: u32 = 0;
    for field in spec.fields {
        let mut remaining = field.bits.max(1);
        let mut cont = false;
        while remaining > 0 {
            let space = word_bits - cur_used;
            if space == 0 {
                rows.push(std::mem::take(&mut cur_row));
                cur_used = 0;
                continue;
            }
            let take = remaining.min(space);
            let label = if cont {
                format!("{} (cont.)", field.name)
            } else {
                field.name.clone()
            };
            cur_row.push((label, take, field.color.clone(), field.note.clone()));
            cur_used += take;
            remaining -= take;
            cont = true;
            if cur_used == word_bits {
                rows.push(std::mem::take(&mut cur_row));
                cur_used = 0;
            }
        }
    }
    if !cur_row.is_empty() {
        rows.push(cur_row);
    }

    let mut shapes = Vec::new();
    let mut y = frame.y;

    // Optional title
    if let Some(title) = &spec.title {
        let th: Emu = 320_000;
        let title_body = make_text_body(
            vec![Paragraph {
                runs: vec![Run {
                    text: title.clone(),
                    style: RunStyle {
                        font_size: Some(1350),
                        bold: Some(true),
                        color: Some(palette.text),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Middle,
            Insets::default(),
        );
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(frame.x, y, frame.width, th),
            ShapeKind::TextBox(title_body),
        ));
        y += th + 70_000;
    }

    // Bit ruler strip (0, 8, 16, 24, ..., word_bits-1)
    let ruler_h: Emu = 240_000;
    let tick_step = if word_bits >= 32 {
        8
    } else if word_bits >= 16 {
        4
    } else {
        2
    };
    let mut ticks = Vec::new();
    let mut b = 0u32;
    while b < word_bits {
        ticks.push(b);
        b += tick_step;
    }
    let tick_count = ticks.len().max(1);
    let tick_w = frame.width / tick_count as i64;
    for (ti, bit_idx) in ticks.into_iter().enumerate() {
        let tx = frame.x + (ti as i64) * tick_w;
        let ruler_body = make_text_body(
            vec![Paragraph {
                runs: vec![Run {
                    text: format!("bit {bit_idx}"),
                    style: RunStyle {
                        font_size: Some(900),
                        bold: Some(true),
                        font: Some("Consolas".to_string()),
                        color: Some(palette.muted),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Bottom,
            Insets::default(),
        );
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(tx, y, tick_w.max(200_000), ruler_h),
            ShapeKind::TextBox(ruler_body),
        ));
    }
    y += ruler_h + 40_000;

    let n_rows = rows.len().max(1);
    let avail_h = (frame.y + frame.height - y).max(400_000);
    let row_gap: Emu = if n_rows > 1 { 110_000 } else { 0 };
    let row_h = ((avail_h - row_gap * (n_rows as i64 - 1)) / n_rows as i64).clamp(480_000, 920_000);
    let cell_gap: Emu = 36_000;

    let mut color_idx = 0usize;
    for (r_idx, row) in rows.into_iter().enumerate() {
        let ry = y + (r_idx as i64) * (row_h + row_gap);
        let mut x = frame.x;
        let field_count = row.len();
        let usable_w = frame.width - cell_gap * (field_count.saturating_sub(1) as i64);
        for (f_idx, (name, bits, color_opt, note)) in row.into_iter().enumerate() {
            let fw = if f_idx + 1 == field_count && bits == word_bits {
                frame.x + frame.width - x
            } else {
                ((usable_w as f64) * (bits as f64 / word_bits as f64)).round() as Emu
            };
            let fw = fw.clamp(220_000, (frame.x + frame.width - x).max(220_000));
            let accent = zone_accent_color(color_opt.as_deref(), color_idx, palette);
            color_idx += 1;

            let mut paras = vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: name,
                    style: RunStyle {
                        font_size: Some(1200),
                        bold: Some(true),
                        color: Some(palette.text),
                        ..RunStyle::default()
                    },
                }],
                space_after: 40,
                ..Paragraph::default()
            }];
            let sub_line = match note {
                Some(n) if !n.trim().is_empty() => format!("{bits}b · {n}"),
                _ => format!("{bits} bits"),
            };
            paras.push(Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: sub_line,
                    style: RunStyle {
                        font_size: Some(950),
                        font: Some("Consolas".to_string()),
                        color: Some(accent),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            });
            let insets = Insets {
                left: 45_000,
                right: 45_000,
                top: 40_000,
                bottom: 40_000,
            };
            autofit_paragraphs(&mut paras, fw, row_h, insets, 750);

            let mut cell = AutoShape::new(
                Geometry::RoundRect { radius: 6_000 },
                Fill::Solid(Color::opaque(tint_rgb(accent, palette.is_dark))),
                Some(solid_stroke(accent, 15_875)),
            );
            cell.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(x, ry, fw, row_h),
                ShapeKind::Auto(cell),
            ));
            x += fw + cell_gap;
        }
    }

    Some(shapes)
}

// ---------------------------------------------------------------------------
// 7. Native API Endpoint Contract Card (```api / ```http)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct ApiSpec {
    method: String,
    path: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    request: Option<String>,
    #[serde(default)]
    response: Option<String>,
}

/// Renders an API endpoint contract card (` ```api ` / ` ```http `) with
/// color-coded HTTP method badge, path bar, status pill, and side-by-side
/// Request / Response native code panels.
pub(super) fn build_api_shapes(
    frame: EmuRect,
    yaml: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<Vec<Shape>> {
    let spec: ApiSpec = serde_saphyr::from_str(yaml).ok()?;
    let method = spec.method.trim().to_ascii_uppercase();
    if method.is_empty() || spec.path.trim().is_empty() {
        return None;
    }

    let method_rgb = match method.as_str() {
        "GET" => Rgb::from_rgb(37, 99, 235),
        "POST" => Rgb::from_rgb(5, 150, 105),
        "PUT" | "PATCH" => Rgb::from_rgb(217, 119, 6),
        "DELETE" => Rgb::from_rgb(220, 38, 38),
        _ => palette.primary,
    };

    let mut shapes = Vec::new();
    let gap: Emu = 110_000;
    let mut y = frame.y;

    // 1. Endpoint header bar: [METHOD]  /v1/path  [200 OK]
    let header_h: Emu = 420_000;
    let method_w: Emu = 1_150_000;
    let status_w: Emu = if spec.status.is_some() { 1_350_000 } else { 0 };

    let mut m_pill = AutoShape::new(
        Geometry::RoundRect { radius: 45_000 },
        Fill::Solid(Color::opaque(method_rgb)),
        None,
    );
    m_pill.text = Some(make_text_body(
        vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: method,
                style: RunStyle {
                    font_size: Some(1200),
                    bold: Some(true),
                    font: Some("Consolas".to_string()),
                    color: Some(Rgb::from_rgb(255, 255, 255)),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }],
        VerticalAnchor::Middle,
        Insets::default(),
    ));
    shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(frame.x, y, method_w, header_h),
        ShapeKind::Auto(m_pill),
    ));

    let path_x = frame.x + method_w + 110_000;
    let path_w = (frame.width - method_w - status_w - if status_w > 0 { 220_000 } else { 110_000 }).max(600_000);
    let mut path_bar = AutoShape::new(
        Geometry::RoundRect { radius: 8_000 },
        Fill::Solid(Color::opaque(palette.surface_subtle)),
        Some(solid_stroke(palette.card_border, 9_525)),
    );
    path_bar.text = Some(make_text_body(
        vec![Paragraph {
            runs: vec![Run {
                text: spec.path.trim().to_owned(),
                style: RunStyle {
                    font_size: Some(1300),
                    bold: Some(true),
                    font: Some("Consolas".to_string()),
                    color: Some(palette.text),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }],
        VerticalAnchor::Middle,
        Insets {
            left: 140_000,
            right: 120_000,
            top: 30_000,
            bottom: 30_000,
        },
    ));
    shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(path_x, y, path_w, header_h),
        ShapeKind::Auto(path_bar),
    ));

    if let Some(st) = &spec.status {
        let st_trim = st.trim();
        let st_rgb = if st_trim.starts_with('2') {
            Rgb::from_rgb(5, 150, 105)
        } else if st_trim.starts_with('4') || st_trim.starts_with('5') {
            Rgb::from_rgb(220, 38, 38)
        } else {
            palette.primary
        };
        let mut s_pill = AutoShape::new(
            Geometry::RoundRect { radius: 45_000 },
            Fill::Solid(Color::opaque(tint_rgb(st_rgb, palette.is_dark))),
            Some(solid_stroke(st_rgb, 12_700)),
        );
        s_pill.text = Some(make_text_body(
            vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: st_trim.to_owned(),
                    style: RunStyle {
                        font_size: Some(1100),
                        bold: Some(true),
                        font: Some("Consolas".to_string()),
                        color: Some(st_rgb),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Middle,
            Insets::default(),
        ));
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(frame.x + frame.width - status_w, y, status_w, header_h),
            ShapeKind::Auto(s_pill),
        ));
    }
    y += header_h + gap;

    // 2. Optional summary line
    if let Some(summary) = &spec.summary {
        let sh: Emu = 320_000;
        let sum_body = make_text_body(
            vec![Paragraph {
                runs: vec![Run {
                    text: summary.trim().to_owned(),
                    style: RunStyle {
                        font_size: Some(1250),
                        color: Some(palette.muted),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Middle,
            Insets::default(),
        );
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(frame.x, y, frame.width, sh),
            ShapeKind::TextBox(sum_body),
        ));
        y += sh + gap;
    }

    // 3. Side-by-side Request & Response panels
    let body_h = (frame.y + frame.height - y).max(600_000);
    let panels: Vec<(&str, &str)> = [
        spec.request.as_deref().map(|s| ("Request", s)),
        spec.response.as_deref().map(|s| ("Response", s)),
    ]
    .into_iter()
    .flatten()
    .collect();

    if !panels.is_empty() {
        let col_gap: Emu = 140_000;
        let n = panels.len();
        let col_w = ((frame.width - col_gap * (n as i64 - 1)) / n as i64).max(700_000);
        for (i, (title, payload)) in panels.into_iter().enumerate() {
            let px = frame.x + (i as i64) * (col_w + col_gap);
            let p_rect = EmuRect::new(px, y, col_w, body_h);
            let info = format!("json title=\"{title}\"");
            shapes.extend(build_enhanced_code_shapes(
                p_rect,
                Some(&info),
                payload.trim(),
                palette,
                fresh_shape_id,
            ));
        }
    }

    Some(shapes)
}

// ---------------------------------------------------------------------------
// 8. Frontmatter YAML Variables (`vars:` + `{{vars.key}}` / `{{key}}`)
// ---------------------------------------------------------------------------

/// Parses an optional `vars:` mapping from YAML frontmatter and expands
/// `{{vars.key}}` / `{{key}}` placeholders across the Markdown document.
/// Unknown placeholders are preserved verbatim so template code samples never break.
pub(super) fn expand_frontmatter_vars(frontmatter: Option<&str>, raw_text: &str) -> Option<String> {
    let fm = frontmatter?;
    if !fm.contains("vars:") {
        return None;
    }
    let vars = parse_frontmatter_vars_map(fm);
    if vars.is_empty() {
        return None;
    }
    let mut out = raw_text.to_owned();
    // Replace longer keys first to avoid partial shadowing if any
    let mut pairs: Vec<(&String, &String)> = vars.iter().collect();
    pairs.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    for (k, v) in pairs {
        let p1 = format!("{{{{vars.{k}}}}}");
        let p2 = format!("{{{{ vars.{k} }}}}");
        let p3 = format!("{{{{{k}}}}}");
        let p4 = format!("{{{{ {k} }}}}");
        if out.contains(&p1) {
            out = out.replace(&p1, v);
        }
        if out.contains(&p2) {
            out = out.replace(&p2, v);
        }
        if out.contains(&p3) {
            out = out.replace(&p3, v);
        }
        if out.contains(&p4) {
            out = out.replace(&p4, v);
        }
    }
    (out != raw_text).then_some(out)
}

fn parse_frontmatter_vars_map(fm: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Ok(val) = serde_saphyr::from_str::<serde_json::Value>(fm) else {
        return map;
    };
    let Some(obj) = val.get("vars").and_then(|v| v.as_object()) else {
        return map;
    };
    fn flatten(prefix: &str, v: &serde_json::Value, out: &mut BTreeMap<String, String>) {
        match v {
            serde_json::Value::Object(m) => {
                for (k, child) in m {
                    let key = if prefix.is_empty() {
                        k.clone()
                    } else {
                        format!("{prefix}.{k}")
                    };
                    flatten(&key, child, out);
                }
            }
            serde_json::Value::String(s) => {
                if !prefix.is_empty() {
                    out.insert(prefix.to_owned(), s.clone());
                }
            }
            serde_json::Value::Number(n) => {
                if !prefix.is_empty() {
                    out.insert(prefix.to_owned(), n.to_string());
                }
            }
            serde_json::Value::Bool(b) => {
                if !prefix.is_empty() {
                    out.insert(prefix.to_owned(), b.to_string());
                }
            }
            _ => {}
        }
    }
    for (k, v) in obj {
        flatten(k, v, &mut map);
    }
    map
}

// ---------------------------------------------------------------------------
// 9. Automatic Agenda (`<!-- _agenda -->`) + Native Agenda Renderer (` ```agenda `)
// ---------------------------------------------------------------------------

fn first_h1_in_chunk(chunk: &str) -> Option<String> {
    let mut in_fence = false;
    for line in chunk.lines() {
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(rest) = t.strip_prefix("# ") {
            let title = rest.trim();
            if !title.is_empty() {
                return Some(title.to_owned());
            }
        }
    }
    None
}

fn find_agenda_directive(chunk: &str) -> Option<(String, Option<usize>)> {
    let mut in_fence = false;
    for line in chunk.lines() {
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(inner) = t.strip_prefix("<!--").and_then(|s| s.strip_suffix("-->")) {
            let inner = inner.trim();
            if inner == "_agenda" || inner == "agenda" {
                return Some((line.to_owned(), None));
            }
            if let Some(val) = inner
                .strip_prefix("_agenda:")
                .or_else(|| inner.strip_prefix("agenda:"))
            {
                let v = val.trim().trim_matches(['"', '\'']);
                let active = v.parse::<usize>().ok().filter(|n| *n > 0);
                return Some((line.to_owned(), active));
            }
        }
    }
    None
}

fn is_backcover_chunk(chunk: &str) -> bool {
    chunk.lines().any(|line| {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        lower.contains("_layout: backcover")
            || lower.contains("layout: backcover")
            || lower.contains("_layout: end")
            || lower.contains("layout: end")
            || lower.contains("_layout: closing")
            || lower.contains("layout: closing")
    })
}

/// Expands `<!-- _agenda -->` / `<!-- _agenda: N -->` directives across slide chunks
/// into native ` ```agenda ` YAML blocks populated from the deck's section headings.
pub(super) fn expand_agenda_directives(chunks: &mut [String]) {
    if !chunks.iter().any(|c| find_agenda_directive(c).is_some()) {
        return;
    }

    // Prefer explicit `_layout: section` slides if present; otherwise collect all non-cover, non-agenda, non-backcover H1 slides.
    let explicit_sections: Vec<(usize, String)> = chunks
        .iter()
        .enumerate()
        .filter(|(_, c)| c.contains("_layout: section") || c.contains("layout: section"))
        .filter_map(|(i, c)| first_h1_in_chunk(c).map(|t| (i, t)))
        .collect();

    let entries: Vec<(usize, String)> = if explicit_sections.len() >= 2 {
        explicit_sections
    } else {
        chunks
            .iter()
            .enumerate()
            .skip(1) // skip cover slide
            .filter(|(_, c)| find_agenda_directive(c).is_none() && !is_backcover_chunk(c))
            .filter_map(|(i, c)| first_h1_in_chunk(c).map(|t| (i, t)))
            .take(8)
            .collect()
    };

    if entries.is_empty() {
        return;
    }

    for chunk in chunks.iter_mut() {
        let Some((directive_line, active_opt)) = find_agenda_directive(chunk) else {
            continue;
        };
        let mut yaml = String::from("```agenda\n");
        if let Some(active) = active_opt {
            yaml.push_str(&format!("active: {active}\n"));
        }
        yaml.push_str("items:\n");
        for (_, title) in &entries {
            let escaped = title.replace('"', "\\\"");
            yaml.push_str(&format!("  - \"{escaped}\"\n"));
        }
        yaml.push_str("```");
        *chunk = chunk.replacen(&directive_line, &yaml, 1);
    }
}

#[derive(Debug, Clone, Deserialize)]
struct AgendaSpec {
    #[serde(default)]
    active: Option<usize>,
    #[serde(default)]
    items: Vec<AgendaItemInput>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum AgendaItemInput {
    Detailed {
        title: String,
        #[serde(default)]
        sub: Option<String>,
    },
    Plain(String),
}

/// Renders a native numbered agenda list (` ```agenda ` or expanded `<!-- _agenda -->`)
/// with numbered pill badges or DADS circular step badges and optional active-section highlighting.
#[inline(never)]
pub(super) fn build_agenda_shapes(
    frame: EmuRect,
    yaml: &str,
    palette: &SlidePalette,
    agenda_style: crate::design_system::SlideAgendaStyle,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<Vec<Shape>> {
    let spec: AgendaSpec = serde_saphyr::from_str(yaml).ok()?;
    if spec.items.is_empty() {
        return None;
    }

    let n = spec.items.len();
    if agenda_style == crate::design_system::SlideAgendaStyle::DadsCircles {
        let gap: Emu = if n > 1 { 120_000 } else { 0 };
        let row_h = ((frame.height - gap * (n as i64 - 1)) / n as i64).clamp(440_000, 860_000);
        let used_h = row_h * n as i64 + gap * (n as i64 - 1);
        let start_y = frame.y + ((frame.height - used_h) / 2).max(0);
        let circle_d: Emu = (row_h * 68 / 100).clamp(320_000, 500_000);
        let title_x = frame.x + circle_d + 220_000;
        let title_w = (frame.width - circle_d - 220_000).max(800_000);
        let inactive_bg = if palette.is_dark {
            palette.surface_subtle
        } else {
            Rgb::from_rgb(229, 231, 235)
        };
        let inactive_fg = Rgb::from_rgb(156, 163, 175);

        let mut shapes = Vec::new();
        for (i, item) in spec.items.into_iter().enumerate() {
            let num = i + 1;
            let is_active = spec.active.is_none() || spec.active == Some(num);
            let ry = start_y + (i as i64) * (row_h + gap);
            let (title, sub) = match item {
                AgendaItemInput::Detailed { title, sub } => (title, sub),
                AgendaItemInput::Plain(t) => (t, None),
            };

            let circle_y = ry + (row_h - circle_d) / 2;
            let mut circle = AutoShape::new(
                Geometry::Ellipse,
                Fill::Solid(Color::opaque(if is_active {
                    palette.primary
                } else {
                    inactive_bg
                })),
                None,
            );
            circle.text = Some(make_text_body(
                vec![Paragraph {
                    align: Some(TextAlign::Center),
                    runs: vec![Run {
                        text: num.to_string(),
                        style: RunStyle {
                            font_size: Some(1550),
                            bold: Some(true),
                            font: palette.heading_font.clone(),
                            color: Some(if is_active { Rgb::WHITE } else { inactive_fg }),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                }],
                VerticalAnchor::Middle,
                Insets::default(),
            ));
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(frame.x, circle_y, circle_d, circle_d),
                ShapeKind::Auto(circle),
            ));

            let mut paras = vec![Paragraph {
                runs: vec![Run {
                    text: title,
                    style: RunStyle {
                        font_size: Some(1750),
                        bold: Some(is_active),
                        font: palette.heading_font.clone(),
                        color: Some(if is_active { palette.text } else { inactive_fg }),
                        ..RunStyle::default()
                    },
                }],
                space_after: if sub.is_some() { 30 } else { 0 },
                ..Paragraph::default()
            }];
            if let Some(sub_txt) = sub {
                paras.push(Paragraph {
                    runs: vec![Run {
                        text: sub_txt,
                        style: RunStyle {
                            font_size: Some(1050),
                            color: Some(if is_active { palette.muted } else { inactive_fg }),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                });
            }
            let text_h = (row_h - 60_000).max(280_000);
            let insets = Insets {
                left: 0,
                right: 40_000,
                top: 15_000,
                bottom: 15_000,
            };
            autofit_paragraphs(&mut paras, title_w, text_h, insets, 1050);
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(title_x, ry, title_w, text_h),
                ShapeKind::TextBox(make_text_body(paras, VerticalAnchor::Middle, insets)),
            ));

            // Horizontal underline below each agenda row (`text: None`)
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(title_x, ry + text_h + 15_000, title_w, 22_000),
                ShapeKind::Auto(AutoShape::new(
                    Geometry::Rect,
                    Fill::Solid(Color::opaque(if is_active {
                        palette.primary
                    } else {
                        inactive_bg
                    })),
                    None,
                )),
            ));
        }
        return Some(shapes);
    }

    let gap: Emu = if n > 1 { 95_000 } else { 0 };
    let row_h = ((frame.height - gap * (n as i64 - 1)) / n as i64).clamp(380_000, 740_000);
    let used_h = row_h * n as i64 + gap * (n as i64 - 1);
    let start_y = frame.y + ((frame.height - used_h) / 2).max(0);
    let badge_w: Emu = 620_000;
    let card_x = frame.x + badge_w + 120_000;
    let card_w = (frame.width - badge_w - 120_000).max(800_000);

    let mut shapes = Vec::new();
    for (i, item) in spec.items.into_iter().enumerate() {
        let num = i + 1;
        let is_active = spec.active == Some(num);
        let ry = start_y + (i as i64) * (row_h + gap);
        let (title, sub) = match item {
            AgendaItemInput::Detailed { title, sub } => (title, sub),
            AgendaItemInput::Plain(t) => (t, None),
        };

        // Numbered pill badge (`01`, `02`, ...)
        let badge_bg = if is_active || spec.active.is_none() {
            palette.primary
        } else {
            palette.surface_subtle
        };
        let badge_fg = if is_active || spec.active.is_none() {
            Rgb::from_rgb(255, 255, 255)
        } else {
            palette.muted
        };
        let mut pill = AutoShape::new(
            Geometry::RoundRect { radius: 45_000 },
            Fill::Solid(Color::opaque(badge_bg)),
            if is_active || spec.active.is_none() {
                None
            } else {
                Some(solid_stroke(palette.card_border, 9_525))
            },
        );
        pill.text = Some(make_text_body(
            vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: format!("{num:02}"),
                    style: RunStyle {
                        font_size: Some(1300),
                        bold: Some(true),
                        font: Some("Consolas".to_string()),
                        color: Some(badge_fg),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Middle,
            Insets::default(),
        ));
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(frame.x, ry, badge_w, row_h),
            ShapeKind::Auto(pill),
        ));

        // Item card
        let mut title_runs = Vec::new();
        if is_active {
            title_runs.push(Run {
                text: "▶ ".to_string(),
                style: RunStyle {
                    font_size: Some(1350),
                    bold: Some(true),
                    color: Some(palette.primary),
                    ..RunStyle::default()
                },
            });
        }
        title_runs.push(Run {
            text: title,
            style: RunStyle {
                font_size: Some(1400),
                bold: Some(is_active || spec.active.is_none()),
                color: Some(if is_active || spec.active.is_none() {
                    palette.text
                } else {
                    palette.muted
                }),
                ..RunStyle::default()
            },
        });
        let mut paras = vec![Paragraph {
            runs: title_runs,
            space_after: if sub.is_some() { 40 } else { 0 },
            ..Paragraph::default()
        }];
        if let Some(sub_txt) = sub {
            paras.push(Paragraph {
                runs: vec![Run {
                    text: sub_txt,
                    style: RunStyle {
                        font_size: Some(1050),
                        color: Some(palette.muted),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            });
        }
        let insets = Insets {
            left: 150_000,
            right: 140_000,
            top: 40_000,
            bottom: 40_000,
        };
        autofit_paragraphs(&mut paras, card_w, row_h, insets, 950);

        let card_bg = if is_active {
            tint_rgb(palette.primary, palette.is_dark)
        } else {
            palette.surface_subtle
        };
        let border = if is_active {
            solid_stroke(palette.primary, 19_050)
        } else {
            solid_stroke(palette.card_border, 9_525)
        };
        let mut card = AutoShape::new(
            Geometry::RoundRect { radius: 8_000 },
            Fill::Solid(Color::opaque(card_bg)),
            Some(border),
        );
        card.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(card_x, ry, card_w, row_h),
            ShapeKind::Auto(card),
        ));
    }

    Some(shapes)
}

// ---------------------------------------------------------------------------
// 10. Native Repository / Crate Tree (` ```tree ` / ` ```filetree `)
// ---------------------------------------------------------------------------

/// Renders an indented or box-drawn repository / crate tree (` ```tree `) with
/// optional `# comment` descriptions aligned in a clean second column.
pub(super) fn build_tree_shapes(
    frame: EmuRect,
    info: Option<&str>,
    raw: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<Vec<Shape>> {
    let entries: Vec<(String, String)> = raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            if let Some(pos) = line.find(" # ") {
                (line[..pos].trim_end().to_owned(), line[pos + 3..].trim().to_owned())
            } else if let Some(pos) = line.find("  #") {
                (
                    line[..pos].trim_end().to_owned(),
                    line[pos + 3..].trim().to_owned(),
                )
            } else {
                (line.trim_end().to_owned(), String::new())
            }
        })
        .collect();
    if entries.is_empty() {
        return None;
    }

    let meta = parse_code_fence_meta(info);
    let title = meta.title.unwrap_or_else(|| "Repository Structure".to_string());
    let header_h: Emu = (frame.height / 7).clamp(320_000, 420_000);
    let mut shapes = Vec::new();

    // Decorative backdrop (text: None)
    let mut backdrop = AutoShape::new(
        Geometry::RoundRect { radius: 8_000 },
        Fill::Solid(Color::opaque(palette.code_bg)),
        Some(solid_stroke(palette.card_border, 9_525)),
    );
    backdrop.shadow = Some(subtle_card_shadow(palette.is_dark));
    shapes.push(Shape::new(fresh_shape_id(), frame, ShapeKind::Auto(backdrop)));

    // Header bar
    let header_bg = if palette.is_dark {
        Rgb::from_rgb(30, 41, 59)
    } else {
        Rgb::from_rgb(226, 232, 240)
    };
    let mut header_bar = AutoShape::new(
        Geometry::Rect,
        Fill::Solid(Color::opaque(header_bg)),
        Some(solid_stroke(palette.card_border, 9_525)),
    );
    header_bar.text = Some(make_text_body(
        vec![Paragraph {
            runs: vec![
                Run {
                    text: title,
                    style: RunStyle {
                        font_size: Some(1150),
                        bold: Some(true),
                        font: Some("Consolas".to_string()),
                        color: Some(palette.text),
                        ..RunStyle::default()
                    },
                },
                Run {
                    text: "   [TREE]".to_string(),
                    style: RunStyle {
                        font_size: Some(1000),
                        bold: Some(true),
                        font: Some("Consolas".to_string()),
                        color: Some(palette.primary),
                        ..RunStyle::default()
                    },
                },
            ],
            ..Paragraph::default()
        }],
        VerticalAnchor::Middle,
        Insets {
            left: 160_000,
            right: 160_000,
            top: 30_000,
            bottom: 30_000,
        },
    ));
    shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(frame.x, frame.y, frame.width, header_h),
        ShapeKind::Auto(header_bar),
    ));

    let max_lhs = entries
        .iter()
        .map(|(l, _)| l.chars().count())
        .max()
        .unwrap_or(16)
        .min(34);
    let line_count = entries.len();
    let base_hp = if line_count > 12 {
        1050
    } else if line_count > 8 {
        1200
    } else {
        1300
    };

    let mut paragraphs = Vec::new();
    for (lhs, comment) in entries {
        let is_dir = lhs.trim_end().ends_with('/');
        let mut runs = Vec::new();
        // Split leading indent / box-drawing characters from the entry name
        let name_start = lhs
            .char_indices()
            .find(|&(_, c)| !matches!(c, ' ' | '\t' | '│' | '├' | '└' | '─' | '|' | '+' | '-'))
            .map(|(idx, _)| idx)
            .unwrap_or(lhs.len());
        let (prefix, name) = lhs.split_at(name_start);
        if !prefix.is_empty() {
            runs.push(Run {
                text: prefix.to_owned(),
                style: RunStyle {
                    font_size: Some(base_hp),
                    font: Some("Consolas".to_string()),
                    color: Some(palette.muted),
                    ..RunStyle::default()
                },
            });
        }
        runs.push(Run {
            text: name.to_owned(),
            style: RunStyle {
                font_size: Some(base_hp),
                bold: Some(is_dir),
                font: Some("Consolas".to_string()),
                color: Some(if is_dir {
                    palette.primary
                } else {
                    palette.code_text
                }),
                ..RunStyle::default()
            },
        });
        if !comment.is_empty() {
            let pad = max_lhs.saturating_sub(lhs.chars().count()) + 3;
            runs.push(Run {
                text: format!("{}# {comment}", " ".repeat(pad)),
                style: RunStyle {
                    font_size: Some(base_hp.saturating_sub(50).max(950)),
                    font: Some("Consolas".to_string()),
                    color: Some(palette.muted),
                    ..RunStyle::default()
                },
            });
        }
        paragraphs.push(Paragraph {
            runs,
            space_after: 75,
            ..Paragraph::default()
        });
    }

    let body_frame = EmuRect::new(
        frame.x,
        frame.y + header_h,
        frame.width,
        (frame.height - header_h).max(240_000),
    );
    let insets = Insets {
        left: 160_000,
        right: 160_000,
        top: 100_000,
        bottom: 100_000,
    };
    autofit_paragraphs(&mut paragraphs, body_frame.width, body_frame.height, insets, 900);
    shapes.push(Shape::new(
        fresh_shape_id(),
        body_frame,
        ShapeKind::TextBox(make_text_body(paragraphs, VerticalAnchor::Top, insets)),
    ));

    Some(shapes)
}

// ---------------------------------------------------------------------------
// 11. Native Incident Postmortem (` ```incident ` / ` ```postmortem `)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct IncidentSpec {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    severity: Option<String>,
    #[serde(default)]
    metrics: Vec<IncidentMetric>,
    #[serde(default)]
    timeline: Vec<IncidentEvent>,
    #[serde(default)]
    action: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct IncidentMetric {
    label: String,
    value: String,
}

#[derive(Debug, Clone, Deserialize)]
struct IncidentEvent {
    time: String,
    #[serde(default)]
    tag: Option<String>,
    text: String,
}

/// Renders an Incident Postmortem card (` ```incident ` / ` ```postmortem `) with
/// severity badge, MTTD/MTTR KPI chips, color-coded event timeline, and preventive action strip.
pub(super) fn build_incident_shapes(
    frame: EmuRect,
    yaml: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<Vec<Shape>> {
    let spec: IncidentSpec = serde_saphyr::from_str(yaml).ok()?;
    if spec.timeline.is_empty() && spec.metrics.is_empty() && spec.title.is_none() {
        return None;
    }

    let sev = spec
        .severity
        .as_deref()
        .unwrap_or("SEV-2")
        .trim()
        .to_ascii_uppercase();
    let sev_rgb = if sev.contains('1') || sev.contains("CRIT") {
        Rgb::from_rgb(220, 38, 38)
    } else if sev.contains('2') || sev.contains("HIGH") {
        Rgb::from_rgb(217, 119, 6)
    } else {
        Rgb::from_rgb(37, 99, 235)
    };

    let mut shapes = Vec::new();
    let gap: Emu = 100_000;
    let mut y = frame.y;

    // 1. Header row: Severity badge + Incident ID/Title
    let header_h: Emu = 380_000;
    let badge_w: Emu = 1_150_000;
    let mut badge = AutoShape::new(
        Geometry::RoundRect { radius: 45_000 },
        Fill::Solid(Color::opaque(sev_rgb)),
        None,
    );
    badge.text = Some(make_text_body(
        vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: sev,
                style: RunStyle {
                    font_size: Some(1150),
                    bold: Some(true),
                    font: Some("Consolas".to_string()),
                    color: Some(Rgb::from_rgb(255, 255, 255)),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }],
        VerticalAnchor::Middle,
        Insets::default(),
    ));
    shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(frame.x, y, badge_w, header_h),
        ShapeKind::Auto(badge),
    ));

    let heading = match (&spec.id, &spec.title) {
        (Some(id), Some(t)) => format!("{id}: {t}"),
        (Some(id), None) => id.clone(),
        (None, Some(t)) => t.clone(),
        (None, None) => "Incident Postmortem".to_string(),
    };
    shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(
            frame.x + badge_w + 130_000,
            y,
            (frame.width - badge_w - 130_000).max(500_000),
            header_h,
        ),
        ShapeKind::TextBox(make_text_body(
            vec![Paragraph {
                runs: vec![Run {
                    text: heading,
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
    y += header_h + gap;

    // 2. Metrics KPI strip (MTTD / MTTR / Impact)
    if !spec.metrics.is_empty() {
        let mh: Emu = 620_000;
        let m_count = spec.metrics.len();
        let m_gap: Emu = 120_000;
        let mw = ((frame.width - m_gap * (m_count as i64 - 1)) / m_count as i64).max(700_000);
        for (i, metric) in spec.metrics.into_iter().enumerate() {
            let mx = frame.x + (i as i64) * (mw + m_gap);
            let mut m_card = AutoShape::new(
                Geometry::RoundRect { radius: 8_000 },
                Fill::Solid(Color::opaque(palette.surface_subtle)),
                Some(solid_stroke(palette.card_border, 9_525)),
            );
            m_card.text = Some(make_text_body(
                vec![
                    Paragraph {
                        align: Some(TextAlign::Center),
                        runs: vec![Run {
                            text: metric.value,
                            style: RunStyle {
                                font_size: Some(1800),
                                bold: Some(true),
                                color: Some(if i == 0 { sev_rgb } else { palette.primary }),
                                ..RunStyle::default()
                            },
                        }],
                        space_after: 30,
                        ..Paragraph::default()
                    },
                    Paragraph {
                        align: Some(TextAlign::Center),
                        runs: vec![Run {
                            text: metric.label,
                            style: RunStyle {
                                font_size: Some(1000),
                                bold: Some(true),
                                color: Some(palette.muted),
                                ..RunStyle::default()
                            },
                        }],
                        ..Paragraph::default()
                    },
                ],
                VerticalAnchor::Middle,
                Insets {
                    left: 60_000,
                    right: 60_000,
                    top: 40_000,
                    bottom: 40_000,
                },
            ));
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(mx, y, mw, mh),
                ShapeKind::Auto(m_card),
            ));
        }
        y += mh + gap;
    }

    // 3. Event timeline rows
    let has_action = spec.action.is_some();
    let action_h: Emu = if has_action { 460_000 } else { 0 };
    if !spec.timeline.is_empty() {
        let tl_avail = (frame.y + frame.height - y - action_h - if has_action { gap } else { 0 })
            .max(500_000);
        let n = spec.timeline.len();
        let row_gap: Emu = if n > 1 { 85_000 } else { 0 };
        let row_h = ((tl_avail - row_gap * (n as i64 - 1)) / n as i64).clamp(340_000, 620_000);
        let time_w: Emu = 1_350_000;
        let desc_x = frame.x + time_w + 110_000;
        let desc_w = (frame.width - time_w - 110_000).max(700_000);

        for (i, ev) in spec.timeline.into_iter().enumerate() {
            let ry = y + (i as i64) * (row_h + row_gap);
            let tag_upper = ev.tag.as_deref().unwrap_or("EVENT").trim().to_ascii_uppercase();
            let tag_rgb = match tag_upper.as_str() {
                "DETECT" | "ALERT" => Rgb::from_rgb(217, 119, 6),
                "ROOT CAUSE" | "OUTAGE" => Rgb::from_rgb(220, 38, 38),
                "MITIGATE" | "ACTION" => Rgb::from_rgb(37, 99, 235),
                "RESOLVE" | "RECOVER" => Rgb::from_rgb(5, 150, 105),
                _ => palette.primary,
            };

            // Timestamp pill
            let mut t_pill = AutoShape::new(
                Geometry::RoundRect { radius: 45_000 },
                Fill::Solid(Color::opaque(tint_rgb(tag_rgb, palette.is_dark))),
                Some(solid_stroke(tag_rgb, 12_700)),
            );
            t_pill.text = Some(make_text_body(
                vec![Paragraph {
                    align: Some(TextAlign::Center),
                    runs: vec![Run {
                        text: ev.time,
                        style: RunStyle {
                            font_size: Some(1050),
                            bold: Some(true),
                            font: Some("Consolas".to_string()),
                            color: Some(tag_rgb),
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                }],
                VerticalAnchor::Middle,
                Insets::default(),
            ));
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(frame.x, ry, time_w, row_h),
                ShapeKind::Auto(t_pill),
            ));

            // Event description card
            let mut paras = vec![Paragraph {
                runs: vec![
                    Run {
                        text: format!("[{tag_upper}] "),
                        style: RunStyle {
                            font_size: Some(1100),
                            bold: Some(true),
                            font: Some("Consolas".to_string()),
                            color: Some(tag_rgb),
                            ..RunStyle::default()
                        },
                    },
                    Run {
                        text: ev.text,
                        style: RunStyle {
                            font_size: Some(1150),
                            color: Some(palette.text),
                            ..RunStyle::default()
                        },
                    },
                ],
                ..Paragraph::default()
            }];
            let insets = Insets {
                left: 130_000,
                right: 120_000,
                top: 35_000,
                bottom: 35_000,
            };
            autofit_paragraphs(&mut paras, desc_w, row_h, insets, 900);
            let mut ev_card = AutoShape::new(
                Geometry::RoundRect { radius: 6_000 },
                Fill::Solid(Color::opaque(palette.surface_subtle)),
                Some(solid_stroke(palette.card_border, 9_525)),
            );
            ev_card.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(desc_x, ry, desc_w, row_h),
                ShapeKind::Auto(ev_card),
            ));
        }
        y += row_h * n as i64 + row_gap * (n as i64 - 1) + gap;
    }

    // 4. Preventive action strip
    if let Some(action_txt) = spec.action {
        let rem_h = (frame.y + frame.height - y).max(340_000);
        let mut paras = vec![Paragraph {
            runs: vec![
                Run {
                    text: "Preventive Action: ".to_string(),
                    style: RunStyle {
                        font_size: Some(1150),
                        bold: Some(true),
                        color: Some(Rgb::from_rgb(5, 150, 105)),
                        ..RunStyle::default()
                    },
                },
                Run {
                    text: action_txt,
                    style: RunStyle {
                        font_size: Some(1150),
                        color: Some(palette.text),
                        ..RunStyle::default()
                    },
                },
            ],
            ..Paragraph::default()
        }];
        let insets = Insets {
            left: 150_000,
            right: 140_000,
            top: 50_000,
            bottom: 50_000,
        };
        autofit_paragraphs(&mut paras, frame.width, rem_h, insets, 900);
        let mut strip = AutoShape::new(
            Geometry::RoundRect { radius: 6_000 },
            Fill::Solid(Color::opaque(tint_rgb(Rgb::from_rgb(5, 150, 105), palette.is_dark))),
            Some(solid_stroke(Rgb::from_rgb(5, 150, 105), 12_700)),
        );
        strip.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(frame.x, y, frame.width, rem_h),
            ShapeKind::Auto(strip),
        ));
    }

    Some(shapes)
}

// ---------------------------------------------------------------------------
// 12. Surgical Single-Slide Markdown Patching & Auto-Split Self-Healing
// ---------------------------------------------------------------------------

/// Single-slide surgical edit operation for fast AI self-healing loops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlidePatchAction<'a> {
    /// Replace slide `N`'s Markdown content with the given text.
    Replace(&'a str),
    /// Insert a new slide immediately after slide `N`.
    InsertAfter(&'a str),
    /// Remove slide `N` from the deck.
    Delete,
    /// Split an overcrowded slide `N` into two balanced continuation slides `(1/2)` and `(2/2)`.
    AutoSplit,
}

/// Splits a Markdown slide deck into `(optional_frontmatter_with_delimiters, slide_bodies)`
/// without splitting inside fenced code blocks.
fn split_deck_preserving_frontmatter(source: &str) -> (Option<String>, Vec<String>) {
    let normalized = source.replace("\r\n", "\n");
    let mut lines = normalized.lines().peekable();
    let mut frontmatter: Option<String> = None;

    if lines.peek().is_some_and(|l| l.trim() == "---") {
        let mut fm_lines = vec![lines.next().unwrap()];
        let mut closed = false;
        for line in lines.by_ref() {
            fm_lines.push(line);
            if line.trim() == "---" {
                closed = true;
                break;
            }
        }
        if closed {
            frontmatter = Some(fm_lines.join("\n"));
        } else {
            // Unclosed frontmatter: treat whole input as a single slide
            return (None, vec![normalized]);
        }
    }

    let mut slides: Vec<String> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut in_fence = false;
    let mut fence_char = '`';

    for line in lines {
        let trimmed = line.trim();
        if let Some(ch) = trimmed.chars().next()
            && (ch == '`' || ch == '~')
            && trimmed.chars().take_while(|&c| c == ch).count() >= 3
        {
            if !in_fence {
                in_fence = true;
                fence_char = ch;
            } else if ch == fence_char && trimmed.chars().all(|c| c == ch) {
                in_fence = false;
            }
            cur.push(line);
            continue;
        }
        if !in_fence && trimmed == "---" {
            slides.push(cur.join("\n").trim().to_owned());
            cur.clear();
        } else {
            cur.push(line);
        }
    }
    let tail = cur.join("\n").trim().to_owned();
    if !tail.is_empty() || slides.is_empty() {
        slides.push(tail);
    }

    (frontmatter, slides)
}

/// Reassembles `(optional_frontmatter, slide_bodies)` back into a clean Markdown deck.
fn join_deck_with_frontmatter(frontmatter: Option<&str>, slides: &[String]) -> String {
    let mut out = String::new();
    if let Some(fm) = frontmatter {
        out.push_str(fm.trim_end());
        out.push_str("\n\n");
    }
    for (idx, slide) in slides.iter().enumerate() {
        if idx > 0 {
            out.push_str("\n\n---\n\n");
        }
        out.push_str(slide.trim());
    }
    out.push('\n');
    out
}

/// Splits a single overcrowded slide Markdown body into two balanced continuation slides.
/// Prefers splitting at a `### ` subsection boundary, or at the midpoint of top-level
/// lines/bullets outside fenced code blocks, preserving `:::notes` on slide 1.
fn auto_split_single_slide(slide_md: &str) -> Result<(String, String), crate::Error> {
    let mut title_line: Option<String> = None;
    let mut directive_lines: Vec<String> = Vec::new();
    let mut notes_lines: Vec<String> = Vec::new();
    let mut body_units: Vec<String> = Vec::new();

    let mut in_fence = false;
    let mut fence_buf: Vec<String> = Vec::new();
    let mut in_notes = false;

    for line in slide_md.lines() {
        let trimmed = line.trim();
        if !in_fence {
            if in_notes {
                notes_lines.push(line.to_owned());
                if trimmed == ":::" {
                    in_notes = false;
                }
                continue;
            }
            if let Some(after) = trimmed.strip_prefix(":::")
                && matches!(after.trim().to_ascii_lowercase().as_str(), "notes" | "note" | "speaker-notes")
            {
                in_notes = true;
                notes_lines.push(line.to_owned());
                continue;
            }
        }

        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            if !in_fence {
                in_fence = true;
                fence_buf.clear();
                fence_buf.push(line.to_owned());
            } else {
                fence_buf.push(line.to_owned());
                body_units.push(fence_buf.join("\n"));
                fence_buf.clear();
                in_fence = false;
            }
            continue;
        }
        if in_fence {
            fence_buf.push(line.to_owned());
            continue;
        }

        if title_line.is_none() && trimmed.starts_with("# ") {
            title_line = Some(trimmed.to_owned());
            continue;
        }
        if trimmed.starts_with("<!--") && trimmed.ends_with("-->") {
            directive_lines.push(line.to_owned());
            continue;
        }
        if !trimmed.is_empty() {
            body_units.push(line.to_owned());
        }
    }
    if !fence_buf.is_empty() {
        body_units.push(fence_buf.join("\n"));
    }

    if body_units.len() < 2 {
        return Err(crate::Error::new(
            "Slide does not have enough distinct items to auto-split.",
        ));
    }

    // Prefer splitting at a `### ` subsection boundary near the midpoint.
    let subheading_indices: Vec<usize> = body_units
        .iter()
        .enumerate()
        .filter(|(i, u)| *i > 0 && u.trim_start().starts_with("### "))
        .map(|(i, _)| i)
        .collect();
    let split_at = if !subheading_indices.is_empty() {
        let mid = body_units.len() / 2;
        subheading_indices
            .into_iter()
            .min_by_key(|&i| i.abs_diff(mid))
            .unwrap_or(mid)
    } else {
        body_units.len() / 2
    };

    let (left_units, right_units) = body_units.split_at(split_at);

    let build_half = |suffix: &str, units: &[String], include_notes: bool| -> String {
        let mut out = Vec::new();
        for d in &directive_lines {
            out.push(d.clone());
        }
        if let Some(t) = &title_line {
            let clean_t = t
                .trim_end_matches(" (1/2)")
                .trim_end_matches(" (2/2)")
                .trim_end();
            out.push(format!("{clean_t} {suffix}"));
            out.push(String::new());
        }
        for u in units {
            out.push(u.clone());
        }
        if include_notes && !notes_lines.is_empty() {
            out.push(String::new());
            out.extend(notes_lines.iter().cloned());
        }
        out.join("\n")
    };

    Ok((
        build_half("(1/2)", left_units, true),
        build_half("(2/2)", right_units, false),
    ))
}

/// Applies a single-slide surgical edit to a Markdown slide deck without touching
/// unrelated slides. Returns `(updated_markdown, affected_1based_slide_numbers)`.
pub fn patch_markdown_slide(
    source: &str,
    slide_number: usize,
    action: SlidePatchAction<'_>,
) -> Result<(String, Vec<usize>), crate::Error> {
    if slide_number == 0 {
        return Err(crate::Error::new("slide number is 1-based"));
    }
    let (frontmatter, mut slides) = split_deck_preserving_frontmatter(source);
    let idx = slide_number - 1;
    if idx >= slides.len() {
        return Err(crate::Error::new(format!(
            "slide {slide_number} is out of range (deck has {} slides)",
            slides.len()
        )));
    }

    let affected = match action {
        SlidePatchAction::Replace(new_md) => {
            slides[idx] = new_md.trim().to_owned();
            vec![slide_number]
        }
        SlidePatchAction::InsertAfter(new_md) => {
            slides.insert(idx + 1, new_md.trim().to_owned());
            vec![slide_number + 1]
        }
        SlidePatchAction::Delete => {
            if slides.len() <= 1 {
                return Err(crate::Error::new("cannot delete the only slide in a deck"));
            }
            slides.remove(idx);
            vec![]
        }
        SlidePatchAction::AutoSplit => {
            let (first, second) = auto_split_single_slide(&slides[idx])?;
            slides[idx] = first;
            slides.insert(idx + 1, second);
            vec![slide_number, slide_number + 1]
        }
    };

    Ok((
        join_deck_with_frontmatter(frontmatter.as_deref(), &slides),
        affected,
    ))
}

/// Produces actionable remediation suggestions for a slide's layout diagnostics
/// so AI assistants can self-heal in a single tool call.
pub(super) fn remediation_suggestions_for_slide(
    slide: &ibis_doc_model::Slide,
    slide_idx: usize,
    diags: &[super::slide_layout::SlideLayoutDiagnostic],
) -> Vec<serde_json::Value> {
    use serde_json::json;
    if diags.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let slide_num = slide_idx + 1;
    let has_density_or_overflow = diags
        .iter()
        .any(|d| matches!(d.kind, "text_overflow" | "high_text_density" | "font_shrunk"));
    if has_density_or_overflow {
        let total_paras: usize = slide
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .map(|b| b.paragraphs.len())
            .sum();
        if total_paras >= 5 {
            out.push(json!({
                "slide": slide_num,
                "action": "auto_split",
                "tool": "pptx_replace_markdown_slide",
                "reason": format!("Slide {slide_num} has {total_paras} paragraphs causing overflow or shrinkage; call pptx_replace_markdown_slide with action=\"auto_split\" to divide it into (1/2) and (2/2)."),
            }));
        } else {
            out.push(json!({
                "slide": slide_num,
                "action": "move_detail_to_notes",
                "reason": format!("Move verbose prose on slide {slide_num} into a :::notes ... ::: speaker notes block and keep 3-5 concise bullets on the slide."),
            }));
        }
    }

    if diags.iter().any(|d| d.kind == "dense_table") {
        out.push(json!({
            "slide": slide_num,
            "action": "convert_to_chart_or_split_table",
            "reason": format!("Add `<!-- _chart: column -->` above the table on slide {slide_num} or split rows across two slides."),
        }));
    }

    if diags
        .iter()
        .any(|d| matches!(d.kind, "shape_overlap" | "out_of_bounds"))
    {
        out.push(json!({
            "slide": slide_num,
            "action": "simplify_layout",
            "reason": format!("Reduce concurrent visuals on slide {slide_num} or set an explicit `<!-- _layout: split | grid | cards -->` directive."),
        }));
    }

    out
}

// ---------------------------------------------------------------------------
// 13. Single-Source Multi-Output (`:::handout` / `:::notes` for DOCX Handouts)
// ---------------------------------------------------------------------------

/// Prepares a Single-Source Markdown file for DOCX/PDF handout export:
/// - Expands frontmatter `vars:` placeholders if present
/// - Unwraps `:::handout` / `:::doc-only` containers (keeping all detailed content)
/// - Strips `:::notes` / `:::speaker-notes` presentation-only blocks
/// Returns `None` when none of these markers are present (zero-cost fast path).
pub(super) fn prepare_markdown_for_handout_docx(raw_text: &str) -> Option<String> {
    let has_markers = raw_text.contains(":::handout")
        || raw_text.contains("::: handout")
        || raw_text.contains(":::doc-only")
        || raw_text.contains(":::notes")
        || raw_text.contains("::: notes")
        || raw_text.contains(":::speaker-notes")
        || raw_text.contains("vars:");
    if !has_markers {
        return None;
    }

    let initial_fm = super::roundtrip::frontmatter(raw_text.trim_start()).map(|(m, _)| m);
    let expanded = expand_frontmatter_vars(initial_fm, raw_text);
    let src = expanded.as_deref().unwrap_or(raw_text);

    let mut out = Vec::new();
    let mut in_fence = false;
    let mut in_notes = false;
    let mut in_handout = false;

    for line in src.lines() {
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_fence = !in_fence;
            if !in_notes {
                out.push(line);
            }
            continue;
        }
        if !in_fence {
            if in_notes {
                if t == ":::" {
                    in_notes = false;
                }
                continue;
            }
            if in_handout && t == ":::" {
                in_handout = false;
                continue;
            }
            if let Some(after) = t.strip_prefix(":::") {
                let kind = after.trim().to_ascii_lowercase();
                if matches!(kind.as_str(), "notes" | "note" | "speaker-notes") {
                    in_notes = true;
                    continue;
                }
                if matches!(kind.as_str(), "handout" | "doc-only" | "details") {
                    in_handout = true;
                    continue;
                }
            }
        }
        out.push(line);
    }

    let mut joined = out.join("\n");
    if src.ends_with('\n') {
        joined.push('\n');
    }
    (joined != raw_text).then_some(joined)
}

// ---------------------------------------------------------------------------
// 14. Native Quarterly / Milestone Roadmap (` ```roadmap ` / ` ```gantt `)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct RoadmapSpec {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    periods: Vec<String>,
    #[serde(default)]
    lanes: Vec<RoadmapLane>,
    #[serde(default)]
    releases: Vec<RoadmapRelease>,
    #[serde(default)]
    dependencies: Vec<RoadmapDependency>,
}

#[derive(Debug, Clone, Deserialize)]
struct RoadmapRelease {
    #[serde(default = "default_one")]
    period: usize,
    label: String,
    #[serde(default)]
    color: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct RoadmapDependency {
    #[serde(default = "default_one")]
    from_lane: usize,
    #[serde(default = "default_one")]
    from_period: usize,
    #[serde(default = "default_one")]
    to_lane: usize,
    #[serde(default = "default_one")]
    to_period: usize,
    #[serde(default)]
    color: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct RoadmapLane {
    label: String,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    items: Vec<RoadmapItem>,
}

#[derive(Debug, Clone, Deserialize)]
struct RoadmapItem {
    label: String,
    #[serde(default = "default_one")]
    start: usize, // 1-based period index
    #[serde(default = "default_one")]
    span: usize,
    #[serde(default)]
    milestone: bool,
    #[serde(default)]
    row: Option<usize>,
    #[serde(default)]
    style: Option<String>,
}

fn default_one() -> usize {
    1
}

/// Renders a YAML-declarative roadmap / Gantt timeline (` ```roadmap `) as
/// native editable PowerPoint swimlanes, period headers, and proportional phase bars.
pub(super) fn build_roadmap_shapes(
    frame: EmuRect,
    yaml: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Option<Vec<Shape>> {
    let spec: RoadmapSpec = serde_saphyr::from_str(yaml).ok()?;
    if spec.lanes.is_empty() {
        return None;
    }
    let periods = if spec.periods.is_empty() {
        vec!["Q1".into(), "Q2".into(), "Q3".into(), "Q4".into()]
    } else {
        spec.periods
    };
    let p_count = periods.len().max(1);
    let mut shapes = Vec::new();
    let mut y = frame.y;

    // Optional top title
    if let Some(title) = &spec.title {
        let th: Emu = 320_000;
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(frame.x, y, frame.width, th),
            ShapeKind::TextBox(make_text_body(
                vec![Paragraph {
                    runs: vec![Run {
                        text: title.clone(),
                        style: RunStyle {
                            font_size: Some(1350),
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
        y += th + 70_000;
    }

    let lane_label_w: Emu = (frame.width * 20 / 100).clamp(1_250_000, 2_100_000);
    let grid_x = frame.x + lane_label_w + 90_000;
    let grid_w = (frame.width - lane_label_w - 90_000).max(1_200_000);
    let col_gap: Emu = 55_000;
    let col_w = ((grid_w - col_gap * (p_count.saturating_sub(1) as i64)) / p_count as i64)
        .max(300_000);

    // Period header pills
    let header_h: Emu = 320_000;
    for (pi, period) in periods.iter().enumerate() {
        let px = grid_x + (pi as i64) * (col_w + col_gap);
        let mut p_pill = AutoShape::new(
            Geometry::RoundRect { radius: 6_000 },
            Fill::Solid(Color::opaque(palette.surface_subtle)),
            Some(solid_stroke(palette.card_border, 9_525)),
        );
        p_pill.text = Some(make_text_body(
            vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: period.clone(),
                    style: RunStyle {
                        font_size: Some(1150),
                        bold: Some(true),
                        font: Some("Consolas".to_string()),
                        color: Some(palette.primary),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Middle,
            Insets::default(),
        ));
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(px, y, col_w, header_h),
            ShapeKind::Auto(p_pill),
        ));
    }
    y += header_h + 90_000;

    let rel_band_h: Emu = if spec.releases.is_empty() { 0 } else { 240_000 };
    if rel_band_h > 0 {
        y += rel_band_h;
    }

    let n_lanes = spec.lanes.len();
    let avail_h = (frame.y + frame.height - y).max(500_000);
    let lane_gap: Emu = if n_lanes > 1 { 110_000 } else { 0 };
    let lane_h = ((avail_h - lane_gap * (n_lanes as i64 - 1)) / n_lanes as i64)
        .clamp(480_000, 1_350_000);
    let lanes_top = y;
    let mut lane_centers: Vec<(Emu, Emu)> = Vec::with_capacity(n_lanes);

    for (l_idx, lane) in spec.lanes.into_iter().enumerate() {
        let ly = y + (l_idx as i64) * (lane_h + lane_gap);
        lane_centers.push((ly, lane_h));
        let accent = zone_accent_color(lane.color.as_deref(), l_idx, palette);

        // Swimlane backdrop (decorative: text = None)
        let track = AutoShape::new(
            Geometry::RoundRect { radius: 8_000 },
            Fill::Solid(Color::opaque(tint_rgb(accent, palette.is_dark))),
            Some(solid_stroke(palette.card_border, 9_525)),
        );
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(grid_x, ly, grid_w, lane_h),
            ShapeKind::Auto(track),
        ));

        // Lane label on the left
        let mut lbl_card = AutoShape::new(
            Geometry::RoundRect { radius: 8_000 },
            Fill::Solid(Color::opaque(palette.surface_subtle)),
            Some(solid_stroke(accent, 15_875)),
        );
        let mut l_paras = vec![Paragraph {
            runs: vec![Run {
                text: lane.label,
                style: RunStyle {
                    font_size: Some(1200),
                    bold: Some(true),
                    color: Some(palette.text),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        let l_insets = Insets {
            left: 110_000,
            right: 80_000,
            top: 40_000,
            bottom: 40_000,
        };
        autofit_paragraphs(&mut l_paras, lane_label_w, lane_h, l_insets, 900);
        lbl_card.text = Some(make_text_body(l_paras, VerticalAnchor::Middle, l_insets));
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(frame.x, ly, lane_label_w, lane_h),
            ShapeKind::Auto(lbl_card),
        ));

        // Phase bars inside the lane (supports stacked `row: 1..N` and `style: chevron`)
        let max_rows = lane
            .items
            .iter()
            .filter_map(|it| it.row)
            .max()
            .unwrap_or(1)
            .max(1);
        let row_gap: Emu = if max_rows > 1 { 36_000 } else { 0 };
        let inner_pad: Emu = 45_000;
        let row_h = if max_rows == 1 {
            (lane_h * 66 / 100).clamp(300_000, 620_000)
        } else {
            ((lane_h - inner_pad * 2 - row_gap * (max_rows as i64 - 1)) / max_rows as i64)
                .clamp(200_000, 520_000)
        };
        let row_top = if max_rows == 1 {
            ly + (lane_h - row_h) / 2
        } else {
            ly + inner_pad
        };
        for item in lane.items {
            let start_idx = item.start.saturating_sub(1).min(p_count - 1);
            let span = item.span.max(1).min(p_count - start_idx);
            let sub_row = item.row.unwrap_or(1).saturating_sub(1).min(max_rows - 1);
            let bx = grid_x + (start_idx as i64) * (col_w + col_gap) + 24_000;
            let bw = (col_w * span as i64 + col_gap * (span as i64 - 1) - 48_000).max(260_000);
            let by = row_top + (sub_row as i64) * (row_h + row_gap);

            let display_txt = if item.milestone {
                format!("◆ {}", item.label)
            } else {
                item.label
            };
            let mut paras = vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: display_txt,
                    style: RunStyle {
                        font_size: Some(1100),
                        bold: Some(true),
                        color: Some(Rgb::from_rgb(255, 255, 255)),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }];
            let b_insets = Insets {
                left: 60_000,
                right: 60_000,
                top: 20_000,
                bottom: 20_000,
            };
            autofit_paragraphs(&mut paras, bw, row_h, b_insets, 700);

            let is_chevron = item
                .style
                .as_deref()
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("chevron"));
            let geom = if is_chevron {
                crate::geometry::preset("chevron")
                    .unwrap_or(Geometry::RoundRect { radius: 22_000 })
            } else {
                Geometry::RoundRect { radius: 22_000 }
            };
            let mut bar = AutoShape::new(geom, Fill::Solid(Color::opaque(accent)), None);
            bar.shadow = Some(subtle_card_shadow(palette.is_dark));
            bar.text = Some(make_text_body(paras, VerticalAnchor::Middle, b_insets));
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(bx, by, bw, row_h),
                ShapeKind::Auto(bar),
            ));
        }
    }

    if !spec.releases.is_empty() && n_lanes > 0 {
        let total_lanes_h = (lane_h * n_lanes as i64) + lane_gap * (n_lanes as i64 - 1);
        for (ri, rel) in spec.releases.iter().enumerate() {
            let pi = rel.period.saturating_sub(1).min(p_count - 1);
            let rx = grid_x + (pi as i64) * (col_w + col_gap) + col_w / 2;
            let rel_color = zone_accent_color(rel.color.as_deref().or(Some("red")), ri, palette);
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(rx - 9_525, lanes_top - 30_000, 19_050, total_lanes_h + 40_000),
                ShapeKind::Auto(AutoShape::new(
                    Geometry::Rect,
                    Fill::Solid(Color::opaque(rel_color)),
                    None,
                )),
            ));
            let badge_w = 1_450_000.min((col_w * 3 / 2).max(800_000));
            let badge_x = (rx - badge_w / 2).clamp(grid_x, grid_x + grid_w - badge_w);
            let mut badge = AutoShape::new(
                Geometry::RoundRect { radius: 8_000 },
                Fill::Solid(Color::opaque(rel_color)),
                None,
            );
            let mut bp = vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: format!("★ {}", rel.label),
                    style: RunStyle {
                        font_size: Some(850),
                        bold: Some(true),
                        color: Some(Rgb::WHITE),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }];
            autofit_paragraphs(&mut bp, badge_w, 210_000, Insets::default(), 700);
            badge.text = Some(make_text_body(bp, VerticalAnchor::Middle, Insets::default()));
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(badge_x, lanes_top - rel_band_h + 10_000, badge_w, 200_000),
                ShapeKind::Auto(badge),
            ));
        }
    }

    for dep in &spec.dependencies {
        let Some(&(y_from, h_from)) = lane_centers.get(dep.from_lane.saturating_sub(1)) else {
            continue;
        };
        let Some(&(y_to, h_to)) = lane_centers.get(dep.to_lane.saturating_sub(1)) else {
            continue;
        };
        let p_from = dep.from_period.saturating_sub(1).min(p_count - 1);
        let p_to = dep.to_period.saturating_sub(1).min(p_count - 1);
        let x1 = grid_x + (p_from as i64) * (col_w + col_gap) + col_w / 2;
        let y1 = y_from + h_from / 2;
        let x2 = grid_x + (p_to as i64) * (col_w + col_gap) + col_w / 2;
        let y2 = y_to + h_to / 2;
        let dep_color = zone_accent_color(dep.color.as_deref().or(Some("slate")), 0, palette);
        let mut arrow = solid_stroke(dep_color, 19_050);
        arrow.tail = LineEnd::Triangle(EndSize { width: 1, length: 1 });
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(x1.min(x2), y1, (x2 - x1).abs().max(20_000), 0),
            ShapeKind::Line(solid_stroke(dep_color, 19_050)),
        ));
        let min_y = y1.min(y2);
        let seg_h = (y2 - y1).abs();
        if seg_h > 0 {
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(x2, min_y, 0, seg_h),
                ShapeKind::Line(arrow),
            ));
        }
    }

    Some(shapes)
}
