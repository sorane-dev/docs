// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Full-stack automatic slide layout engine for Markdown presentations.
//!
//! Translates rich Markdown structures (headings, nested lists, inline/display
//! LaTeX math, callouts, quotes, fenced code blocks, GFM tables, Mermaid and
//! PlantUML diagrams, native charts, and images) into editable PowerPoint
//! shapes with automatic layout selection, CJK-aware text wrapping estimation,
//! and overflow autofit.

use std::borrow::Cow;
use std::collections::HashMap;

use ibis_doc_model::{
    AltText, Animation, AnimationAfterEffect, AnimationClass, AnimationLook, AnimationRepeat,
    AnimationStart, AnimationTrigger, AutoShape, Block, Bullet, CellBorders, Chart, ChartGroup,
    ChartText, ChartTitle, ChartType, Color, DataLabels, Emu, EmuRect, EmuSize, Fill, FlowAlign,
    FlowParagraph, FlowRunKind, FlowTable, FontSet, Geometry, GradientStop, Grouping, Insets,
    LabelPosition, LineAlignment, LineCap, LineCompound, LineDash, LineEnd, LineJoin, ListRef,
    MediaId, Number, Paragraph, Picture, Presentation, Rgb, Run, RunStyle, Series, Shadow, Shape,
    ShapeId, ShapeKind, SlideId, SlideLink, Strike, Stroke, Table, TableCell, TableRow,
    TableStyleOptions, TextAlign, TextAutofit, TextBody, ThemeFonts, TileAlign, VerticalAnchor,
    VerticalKind, VerticalMerge,
};

use crate::design_system::{
    DesignSystemTheme, PresentationTemplateProfile, SlideBackcoverStyle, SlideContentChrome,
    SlideCoverStyle, SlideSectionStyle,
};
use crate::save::Source;

const EMU_PER_HP: i64 = 127; // 1 pt = 12_700 EMU, 1 hp (1/100 pt) = 127 EMU
const STANDARD_W: i64 = EmuSize::WIDESCREEN.width; // 12_192_000
const STANDARD_H: i64 = EmuSize::WIDESCREEN.height; // 6_858_000

const MARGIN_X: i64 = 720_000;
const TITLE_Y: i64 = 320_000;
const TITLE_H: i64 = 960_000;
const CONTENT_TOP: i64 = 1_440_000;
const CONTENT_BOTTOM_MARGIN: i64 = 520_000;
pub(super) const BLOCK_GAP: i64 = 180_000;
pub(super) const COLUMN_GAP: i64 = 260_000;

/// Built-in visual palette resolved from design system tokens, theme presets,
/// and per-slide color/invert overrides.
#[derive(Clone, Debug)]
pub(super) struct SlidePalette {
    pub primary: Rgb,
    pub secondary: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    pub surface: Rgb,
    pub surface_subtle: Rgb,
    pub card_border: Rgb,
    pub code_bg: Rgb,
    pub code_text: Rgb,
    pub table_header_bg: Rgb,
    pub table_header_text: Rgb,
    pub table_stripe_bg: Rgb,
    pub table_border: Rgb,
    pub slide_bg: Option<Rgb>,
    pub heading_font: Option<String>,
    pub body_font: Option<String>,
    pub cover_title_hp: u32,
    pub title_hp: u32,
    pub body_hp: u32,
    pub is_dark: bool,
}

/// Returns true if `name` matches one of the built-in theme / design-system presets.
pub(crate) fn is_builtin_theme_name(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "modern"
            | "dark"
            | "editorial"
            | "minimal"
            | "dads"
            | "digital-agency"
            | "digital_agency"
            | "gov-uk"
            | "govuk"
            | "uswds"
            | "carbon"
            | "material"
            | "m3"
            | "nord"
            | "academic"
    )
}

impl SlidePalette {
    pub(super) fn resolve(
        ds_theme: Option<&DesignSystemTheme>,
        theme_name: Option<&str>,
        classes: &[String],
        explicit_bg: Option<Rgb>,
        explicit_text: Option<Rgb>,
    ) -> Self {
        let invert = classes.iter().any(|c| c == "invert");
        let preset = theme_name.map(|s| s.trim().to_ascii_lowercase());
        let is_dark_preset = matches!(preset.as_deref(), Some("dark" | "nord"));
        let is_dark = invert || is_dark_preset;

        let mut p = if preset.as_deref() == Some("nord") && !invert {
            // Nord (Arctic dark palette for developer & technical presentations)
            Self {
                primary: Rgb(0x88C0D0),
                secondary: Rgb(0xA3BE8C),
                text: Rgb(0xECEFF4),
                muted: Rgb(0xD8DEE9),
                surface: Rgb(0x2E3440),
                surface_subtle: Rgb(0x3B4252),
                card_border: Rgb(0x4C566A),
                code_bg: Rgb(0x242933),
                code_text: Rgb(0xECEFF4),
                table_header_bg: Rgb(0x434C5E),
                table_header_text: Rgb(0xECEFF4),
                table_stripe_bg: Rgb(0x3B4252),
                table_border: Rgb(0x4C566A),
                slide_bg: Some(Rgb(0x2E3440)),
                heading_font: None,
                body_font: None,
                cover_title_hp: 4200,
                title_hp: 2800,
                body_hp: 1800,
                is_dark: true,
            }
        } else if is_dark {
            Self {
                primary: Rgb(0x60A5FA),
                secondary: Rgb(0x34D399),
                text: Rgb(0xF8FAFC),
                muted: Rgb(0x94A3B8),
                surface: Rgb(0x0F172A),
                surface_subtle: Rgb(0x1E293B),
                card_border: Rgb(0x334155),
                code_bg: Rgb(0x1E293B),
                code_text: Rgb(0xE2E8F0),
                table_header_bg: Rgb(0x1D4ED8),
                table_header_text: Rgb::WHITE,
                table_stripe_bg: Rgb(0x1E293B),
                table_border: Rgb(0x334155),
                slide_bg: Some(Rgb(0x0F172A)),
                heading_font: None,
                body_font: None,
                cover_title_hp: 4200,
                title_hp: 2800,
                body_hp: 1800,
                is_dark: true,
            }
        } else {
            match preset.as_deref() {
                // Digital Agency Design System (DADS v2.1.0, @digital-go-jp/design-tokens, MIT)
                Some("dads" | "digital-agency" | "digital_agency") => Self {
                    primary: Rgb(0x0017C1),
                    secondary: Rgb(0x0066BE),
                    text: Rgb(0x1A1A1C),
                    muted: Rgb(0x626264),
                    surface: Rgb::WHITE,
                    surface_subtle: Rgb(0xE8F1FE),
                    card_border: Rgb(0xC5D7FB),
                    code_bg: Rgb(0xF2F2F4),
                    code_text: Rgb(0x1A1A1C),
                    table_header_bg: Rgb(0x0017C1),
                    table_header_text: Rgb::WHITE,
                    table_stripe_bg: Rgb(0xF4F7FE),
                    table_border: Rgb(0xD8D8DB),
                    slide_bg: Some(Rgb::WHITE),
                    heading_font: Some("Noto Sans JP".to_string()),
                    body_font: Some("Noto Sans JP".to_string()),
                    cover_title_hp: 4200,
                    title_hp: 2800,
                    body_hp: 1800,
                    is_dark: false,
                },
                // GOV.UK Design System (high-contrast civic standard)
                Some("gov-uk" | "govuk") => Self {
                    primary: Rgb(0x1D70B8),
                    secondary: Rgb(0x00703C),
                    text: Rgb(0x0B0C0C),
                    muted: Rgb(0x505A5F),
                    surface: Rgb::WHITE,
                    surface_subtle: Rgb(0xF3F2F1),
                    card_border: Rgb(0xB1B4B6),
                    code_bg: Rgb(0xF3F2F1),
                    code_text: Rgb(0x0B0C0C),
                    table_header_bg: Rgb(0x0B0C0C),
                    table_header_text: Rgb::WHITE,
                    table_stripe_bg: Rgb(0xF3F2F1),
                    table_border: Rgb(0xB1B4B6),
                    slide_bg: Some(Rgb::WHITE),
                    heading_font: None,
                    body_font: None,
                    cover_title_hp: 4200,
                    title_hp: 2800,
                    body_hp: 1800,
                    is_dark: false,
                },
                // U.S. Web Design System (USWDS)
                Some("uswds") => Self {
                    primary: Rgb(0x005EA2),
                    secondary: Rgb(0xD83933),
                    text: Rgb(0x1B1B1B),
                    muted: Rgb(0x565C65),
                    surface: Rgb::WHITE,
                    surface_subtle: Rgb(0xF0F0F0),
                    card_border: Rgb(0xC9C9C9),
                    code_bg: Rgb(0xF0F0F0),
                    code_text: Rgb(0x162E51),
                    table_header_bg: Rgb(0x162E51),
                    table_header_text: Rgb::WHITE,
                    table_stripe_bg: Rgb(0xF0F4F8),
                    table_border: Rgb(0xC9C9C9),
                    slide_bg: Some(Rgb::WHITE),
                    heading_font: None,
                    body_font: None,
                    cover_title_hp: 4200,
                    title_hp: 2800,
                    body_hp: 1800,
                    is_dark: false,
                },
                // IBM Carbon Design System
                Some("carbon") => Self {
                    primary: Rgb(0x0F62FE),
                    secondary: Rgb(0x007D79),
                    text: Rgb(0x161616),
                    muted: Rgb(0x525252),
                    surface: Rgb::WHITE,
                    surface_subtle: Rgb(0xF4F4F4),
                    card_border: Rgb(0xE0E0E0),
                    code_bg: Rgb(0xF4F4F4),
                    code_text: Rgb(0x161616),
                    table_header_bg: Rgb(0x161616),
                    table_header_text: Rgb::WHITE,
                    table_stripe_bg: Rgb(0xF4F4F4),
                    table_border: Rgb(0xE0E0E0),
                    slide_bg: Some(Rgb::WHITE),
                    heading_font: None,
                    body_font: None,
                    cover_title_hp: 4200,
                    title_hp: 2800,
                    body_hp: 1800,
                    is_dark: false,
                },
                // Material Design 3
                Some("material" | "m3") => Self {
                    primary: Rgb(0x6750A4),
                    secondary: Rgb(0x625B71),
                    text: Rgb(0x1D1B20),
                    muted: Rgb(0x49454F),
                    surface: Rgb(0xFEF7FF),
                    surface_subtle: Rgb(0xF3EDF7),
                    card_border: Rgb(0xCAC4D0),
                    code_bg: Rgb(0xF3EDF7),
                    code_text: Rgb(0x1D1B20),
                    table_header_bg: Rgb(0x6750A4),
                    table_header_text: Rgb::WHITE,
                    table_stripe_bg: Rgb(0xF3EDF7),
                    table_border: Rgb(0xCAC4D0),
                    slide_bg: Some(Rgb(0xFEF7FF)),
                    heading_font: None,
                    body_font: None,
                    cover_title_hp: 4200,
                    title_hp: 2800,
                    body_hp: 1800,
                    is_dark: false,
                },
                // Academic / Research (Beamer-inspired burgundy & navy)
                Some("academic") => Self {
                    primary: Rgb(0x7C1D2A),
                    secondary: Rgb(0x1E3A5F),
                    text: Rgb(0x1F2937),
                    muted: Rgb(0x4B5563),
                    surface: Rgb(0xFDFCF9),
                    surface_subtle: Rgb(0xF4EFE6),
                    card_border: Rgb(0xDDD5C7),
                    code_bg: Rgb(0xF4EFE6),
                    code_text: Rgb(0x1F2937),
                    table_header_bg: Rgb(0x7C1D2A),
                    table_header_text: Rgb::WHITE,
                    table_stripe_bg: Rgb(0xF8F5F0),
                    table_border: Rgb(0xDDD5C7),
                    slide_bg: Some(Rgb(0xFDFCF9)),
                    heading_font: None,
                    body_font: None,
                    cover_title_hp: 4000,
                    title_hp: 2700,
                    body_hp: 1750,
                    is_dark: false,
                },
                Some("editorial") => Self {
                    primary: Rgb(0x1E3A5F),
                    secondary: Rgb(0xB45309),
                    text: Rgb(0x1C1917),
                    muted: Rgb(0x57534E),
                    surface: Rgb(0xFAF9F6),
                    surface_subtle: Rgb(0xF3F0E8),
                    card_border: Rgb(0xDDD6C7),
                    code_bg: Rgb(0xF5F2EB),
                    code_text: Rgb(0x1E293B),
                    table_header_bg: Rgb(0x1E3A5F),
                    table_header_text: Rgb::WHITE,
                    table_stripe_bg: Rgb(0xF3F0E8),
                    table_border: Rgb(0xDDD6C7),
                    slide_bg: Some(Rgb(0xFAF9F6)),
                    heading_font: None,
                    body_font: None,
                    cover_title_hp: 4200,
                    title_hp: 2800,
                    body_hp: 1800,
                    is_dark: false,
                },
                Some("minimal") => Self {
                    primary: Rgb(0x111827),
                    secondary: Rgb(0x2563EB),
                    text: Rgb(0x111827),
                    muted: Rgb(0x6B7280),
                    surface: Rgb::WHITE,
                    surface_subtle: Rgb(0xF9FAFB),
                    card_border: Rgb(0xE5E7EB),
                    code_bg: Rgb(0xF3F4F6),
                    code_text: Rgb(0x111827),
                    table_header_bg: Rgb(0x111827),
                    table_header_text: Rgb::WHITE,
                    table_stripe_bg: Rgb(0xF9FAFB),
                    table_border: Rgb(0xE5E7EB),
                    slide_bg: None,
                    heading_font: None,
                    body_font: None,
                    cover_title_hp: 4000,
                    title_hp: 2800,
                    body_hp: 1800,
                    is_dark: false,
                },
                _ => Self {
                    // Default / modern slate-blue palette; keeps slide background transparent
                    // unless explicitly requested so master/default white stays intact.
                    primary: Rgb(0x1D4ED8),
                    secondary: Rgb(0x0F766E),
                    text: Rgb(0x0F172A),
                    muted: Rgb(0x475569),
                    surface: Rgb::WHITE,
                    surface_subtle: Rgb(0xF1F5F9),
                    card_border: Rgb(0xCBD5E1),
                    code_bg: Rgb(0xF8FAFC),
                    code_text: Rgb(0x1E293B),
                    table_header_bg: Rgb(0x1E3A8A),
                    table_header_text: Rgb::WHITE,
                    table_stripe_bg: Rgb(0xF8FAFC),
                    table_border: Rgb(0xCBD5E1),
                    slide_bg: None,
                    heading_font: None,
                    body_font: None,
                    cover_title_hp: 4000,
                    title_hp: 2800,
                    body_hp: 1800,
                    is_dark: false,
                },
            }
        };

        if let Some(theme) = ds_theme {
            p.primary = theme.primary;
            p.secondary = theme.secondary;
            if !is_dark {
                p.text = theme.text;
                p.surface = theme.surface;
                p.surface_subtle = theme.surface_subtle;
                p.table_header_bg = theme.primary;
                p.table_stripe_bg = theme.surface_subtle;
            }
            p.heading_font = theme.heading_font.clone();
            p.body_font = theme.body_font.clone();
            p.cover_title_hp = theme.slide_cover_title_hp;
            p.title_hp = theme.slide_title_hp;
            p.body_hp = theme.slide_body_hp;
        }

        if let Some(bg) = explicit_bg {
            p.slide_bg = Some(bg);
            if is_rgb_dark(bg) && explicit_text.is_none() {
                p.is_dark = true;
                p.text = Rgb(0xF8FAFC);
                p.muted = Rgb(0xCBD5E1);
                p.surface_subtle = blend_rgb(bg, Rgb::WHITE, 12);
                p.card_border = blend_rgb(bg, Rgb::WHITE, 25);
            }
        }
        if let Some(fg) = explicit_text {
            p.text = fg;
        }
        p
    }

    /// Derive a 12-slot OOXML theme colour scheme so charts and PowerPoint's
    /// native theme picker inherit the selected design system palette.
    pub(super) fn to_ooxml_theme_colors(&self) -> Vec<(String, Rgb)> {
        let mut colors = vec![
            ("accent1".to_string(), self.primary),
            ("accent2".to_string(), self.secondary),
            ("accent3".to_string(), blend_rgb(self.primary, self.secondary, 50)),
            ("accent4".to_string(), Rgb(0xD97706)),
            ("accent5".to_string(), Rgb(0x7C3AED)),
            ("accent6".to_string(), Rgb(0x059669)),
            ("dk1".to_string(), if self.is_dark { Rgb(0x0F172A) } else { self.text }),
            ("dk2".to_string(), self.muted),
            ("folHlink".to_string(), self.secondary),
            ("hlink".to_string(), self.primary),
            ("lt1".to_string(), if self.is_dark { Rgb::WHITE } else { self.surface }),
            ("lt2".to_string(), self.surface_subtle),
        ];
        colors.sort_by(|a, b| a.0.cmp(&b.0));
        colors
    }

    fn effective_text_color(&self, explicit_text: Option<Rgb>, ds_theme: Option<&DesignSystemTheme>) -> Option<Rgb> {
        if explicit_text.is_some() {
            explicit_text
        } else if self.is_dark {
            Some(self.text)
        } else if let Some(theme) = ds_theme {
            Some(theme.text)
        } else {
            None
        }
    }
}

/// Derive OOXML theme fonts (`majorFont` / `minorFont`) for a built-in design system preset.
pub(super) fn builtin_theme_fonts(name: &str) -> ThemeFonts {
    let (major_latin, major_ea, minor_latin, minor_ea) = match name.trim().to_ascii_lowercase().as_str() {
        "dads" | "digital-agency" | "digital_agency" => (
            "Noto Sans JP",
            "Noto Sans JP",
            "Noto Sans JP",
            "Noto Sans JP",
        ),
        "gov-uk" | "govuk" => ("Arial", "Noto Sans JP", "Arial", "Noto Sans JP"),
        "uswds" => ("Public Sans", "Noto Sans JP", "Source Sans 3", "Noto Sans JP"),
        "carbon" => ("IBM Plex Sans", "IBM Plex Sans JP", "IBM Plex Sans", "IBM Plex Sans JP"),
        "material" | "m3" => ("Roboto", "Noto Sans JP", "Roboto", "Noto Sans JP"),
        "nord" => ("Inter", "Noto Sans JP", "Inter", "Noto Sans JP"),
        "academic" | "editorial" => ("Georgia", "Noto Serif JP", "Georgia", "Noto Serif JP"),
        _ => ("Segoe UI", "Noto Sans JP", "Segoe UI", "Noto Sans JP"),
    };
    ThemeFonts {
        major: FontSet {
            latin: Some(major_latin.to_string()),
            east_asian: Some(major_ea.to_string()),
            complex: None,
        },
        minor: FontSet {
            latin: Some(minor_latin.to_string()),
            east_asian: Some(minor_ea.to_string()),
            complex: None,
        },
    }
}

/// Construct a full [`DesignSystemTheme`] from a built-in design system preset so
/// `design_system: dads` (and `gov-uk`, `uswds`, `carbon`, `material`, `nord`, `academic`)
/// works identically in both Word documents (`.docx`) and PowerPoint decks (`.pptx`)
/// without requiring an external folder on disk.
pub(crate) fn builtin_design_system_theme(name: &str) -> DesignSystemTheme {
    let palette = SlidePalette::resolve(None, Some(name), &[], None, None);
    let theme_colors = palette.to_ooxml_theme_colors();
    let theme_fonts = builtin_theme_fonts(name);
    let chart_colors = vec![
        palette.primary,
        palette.secondary,
        blend_rgb(palette.primary, palette.secondary, 50),
        Rgb(0xD97706),
        Rgb(0x7C3AED),
        Rgb(0x059669),
    ];
    DesignSystemTheme {
        theme_colors,
        theme_fonts: theme_fonts.clone(),
        chart_colors,
        primary: palette.primary,
        secondary: palette.secondary,
        text: if palette.is_dark { Rgb(0x1A1A1C) } else { palette.text },
        surface: if palette.is_dark { Rgb::WHITE } else { palette.surface },
        surface_subtle: if palette.is_dark { Rgb(0xF1F5F9) } else { palette.surface_subtle },
        semantic: crate::design_system::SemanticColors::from_primary(palette.primary),
        body_font: theme_fonts.minor.latin.clone(),
        heading_font: theme_fonts.major.latin.clone(),
        east_asian_font: theme_fonts.minor.east_asian.clone(),
        body_size_hp: 1050,
        heading_sizes_hp: [2000, 1600, 1300, 1150, 1050, 1000],
        slide_cover_title_hp: palette.cover_title_hp,
        slide_title_hp: palette.title_hp,
        slide_body_hp: palette.body_hp,
        line_height: None,
        paragraph_after: Some(101_600), // 8 pt
        heading_before: Some(203_200),  // 16 pt
        heading_after: Some(76_200),    // 6 pt
        slide_size: None,
        classification: None,
        document_profile: Some(crate::design_system::DocumentTemplateProfile::for_preset(name)),
        presentation_profile: Some(crate::design_system::PresentationTemplateProfile::for_preset(name)),
    }
}

fn is_rgb_dark(rgb: Rgb) -> bool {
    let luma = 299 * u32::from(rgb.r()) + 587 * u32::from(rgb.g()) + 114 * u32::from(rgb.b());
    luma < 128_000
}

pub(super) fn blend_rgb(a: Rgb, b: Rgb, pct_b: u32) -> Rgb {
    let pct_a = 100 - pct_b.min(100);
    let mix = |ca: u8, cb: u8| ((u32::from(ca) * pct_a + u32::from(cb) * pct_b) / 100) as u8;
    Rgb::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// Optional explicit layout override from `layout:` / `_layout:` or `class:` / `_class:`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LayoutHint {
    Auto,
    Cover,
    Section,
    Cards,
    Columns,
    Kpi,
    Timeline,
    Compare,
    Matrix,
    Layers,
    Funnel,
    Split,
    VisualLeft,
    VisualTop,
    Grid,
    Center,
    Vertical,
    Backcover,
    PolicyBrief,
    PointRows,
    Profile,
    Mvv,
    QuoteCase,
    PolicyClauses,
    KpiCharts,
}

impl LayoutHint {
    pub(super) fn resolve(layout: Option<&str>, classes: &[String]) -> Self {
        if let Some(raw) = layout {
            match raw.trim().to_ascii_lowercase().as_str() {
                "cover" | "title" => return Self::Cover,
                "section" | "divider" | "lead" => return Self::Section,
                "cards" | "card" => return Self::Cards,
                "columns" | "cols" | "cols-2" | "cols-3" => return Self::Columns,
                "kpi" | "stats" | "metrics" => return Self::Kpi,
                "timeline" | "steps" | "process" | "roadmap" => return Self::Timeline,
                "compare" | "versus" | "before-after" => return Self::Compare,
                "matrix" | "swot" | "quadrant" | "2x2" => return Self::Matrix,
                "layers" | "layer" | "architecture" => return Self::Layers,
                "funnel" | "conversion" | "pyramid" => return Self::Funnel,
                "split" | "visual-right" => return Self::Split,
                "visual-left" | "left" => return Self::VisualLeft,
                "visual-top" | "wide" | "stack" => return Self::VisualTop,
                "grid" => return Self::Grid,
                "center" | "centered" => return Self::Center,
                "vertical" | "tategaki" => return Self::Vertical,
                "backcover" | "end" | "closing" => return Self::Backcover,
                "policy-brief" | "brief" | "policy" => return Self::PolicyBrief,
                "point-rows" | "points" | "summary-rows" => return Self::PointRows,
                "profile" | "bio" | "speaker" => return Self::Profile,
                "mvv" | "mission" | "vision" => return Self::Mvv,
                "quote-case" | "quote" | "citation" => return Self::QuoteCase,
                "policy-clauses" | "clauses" | "statute" => return Self::PolicyClauses,
                "kpi-charts" | "kpi-chart" | "survey-dashboard" | "chart-cards"
                | "dashboard-charts" => return Self::KpiCharts,
                _ => {}
            }
        }
        for class in classes {
            match class.as_str() {
                "lead" => return Self::Section,
                "cards" => return Self::Cards,
                "columns" | "cols-2" | "cols-3" => return Self::Columns,
                "kpi" | "stats" => return Self::Kpi,
                "timeline" | "steps" => return Self::Timeline,
                "compare" => return Self::Compare,
                "matrix" | "swot" => return Self::Matrix,
                "layers" | "architecture" => return Self::Layers,
                "funnel" => return Self::Funnel,
                "visual-left" => return Self::VisualLeft,
                "visual-top" | "wide" => return Self::VisualTop,
                "grid" => return Self::Grid,
                "center" => return Self::Center,
                "vertical" | "tategaki" => return Self::Vertical,
                "backcover" | "end" | "closing" => return Self::Backcover,
                "policy-brief" | "brief" | "policy" => return Self::PolicyBrief,
                "point-rows" | "points" | "summary-rows" => return Self::PointRows,
                "profile" | "bio" | "speaker" => return Self::Profile,
                "mvv" | "mission" | "vision" => return Self::Mvv,
                "quote-case" | "quote" | "citation" => return Self::QuoteCase,
                "policy-clauses" | "clauses" | "statute" => return Self::PolicyClauses,
                "kpi-charts" | "kpi-chart" | "survey-dashboard" | "chart-cards"
                | "dashboard-charts" => return Self::KpiCharts,
                _ => {}
            }
        }
        Self::Auto
    }
}

/// Optional progressive reveal animation mode (`animate:` / `_animate:`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AnimateMode {
    None,
    Bullets,
    Cards,
    Fade,
}

impl AnimateMode {
    pub(super) fn resolve(raw: Option<&str>) -> Self {
        match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("bullets" | "list" | "items") => Self::Bullets,
            Some("cards" | "steps" | "columns") => Self::Cards,
            Some("fade" | "all" | "shapes") => Self::Fade,
            _ => Self::None,
        }
    }
}

/// Rich semantic block extracted from a slide's parsed `FlowDocument`.
pub(super) enum RichBlock<'a> {
    Subheading {
        level: u8,
        paragraph: Paragraph,
    },
    Text(Vec<Paragraph>),
    Callout {
        accent: Rgb,
        background: Rgb,
        paragraphs: Vec<Paragraph>,
    },
    Quote {
        paragraphs: Vec<Paragraph>,
    },
    Code {
        language: Option<String>,
        code: String,
    },
    DisplayMath {
        paragraph: Paragraph,
    },
    Table(&'a FlowTable),
    Picture {
        media: MediaId,
        size: EmuSize,
        alt_text: &'a AltText,
    },
    Chart(Cow<'a, Chart>),
}

impl RichBlock<'_> {
    fn is_visual(&self) -> bool {
        matches!(self, Self::Table(_) | Self::Picture { .. } | Self::Chart(_))
    }

    fn is_wide_visual(&self) -> bool {
        match self {
            Self::Table(tbl) => tbl.columns.len() >= 4,
            Self::Picture { size, .. } => {
                size.height > 0 && (size.width as f64 / size.height as f64) >= 1.45
            }
            Self::Chart(chart) => matches!(
                chart.groups.as_slice(),
                [g] if matches!(g.kind, ChartType::Line | ChartType::Bar { .. })
            ),
            _ => false,
        }
    }

    fn aspect_ratio(&self) -> f64 {
        match self {
            Self::Picture { size, .. } if size.height > 0 => {
                (size.width as f64 / size.height as f64).clamp(0.4, 3.5)
            }
            Self::Table(tbl) => {
                let cols = tbl.columns.len().max(1) as f64;
                let rows = tbl.rows.len().max(1) as f64;
                (cols * 2.2 / rows).clamp(0.6, 3.0)
            }
            Self::Chart(_) => 1.5,
            _ => 1.4,
        }
    }
}

fn scale_rect(frame: EmuRect, slide: EmuSize) -> EmuRect {
    let sx = |v: i64| v * slide.width / STANDARD_W;
    let sy = |v: i64| v * slide.height / STANDARD_H;
    EmuRect::new(sx(frame.x), sy(frame.y), sx(frame.width), sy(frame.height))
}

pub(super) fn scale_x(v: i64, slide: EmuSize) -> Emu {
    v * slide.width / STANDARD_W
}

pub(super) fn scale_y(v: i64, slide: EmuSize) -> Emu {
    v * slide.height / STANDARD_H
}

pub(super) fn solid_stroke(color: Rgb, width: Emu) -> Stroke {
    Stroke {
        color: Color::opaque(color),
        width,
        dashed: false,
        head: LineEnd::None,
        tail: LineEnd::None,
        dash: LineDash::Solid,
        cap: LineCap::Flat,
        join: LineJoin::Round,
        compound: LineCompound::Single,
        alignment: LineAlignment::Center,
        fill: None,
        min_drawn_width: 0,
    }
}

pub(super) fn subtle_card_shadow(is_dark: bool) -> Shadow {
    Shadow {
        color: Color {
            rgb: Rgb::BLACK,
            alpha: ibis_doc_model::Alpha::from_u8(if is_dark { 90 } else { 28 }),
            theme: None,
        },
        blur: 76_200,      // ~6 pt
        distance: 25_400,  // ~2 pt
        direction: 5_400_000, // 90 deg (downward)
        sx: 100_000,
        sy: 100_000,
        kx: 0,
        ky: 0,
        align: TileAlign::TopLeft,
        rot_with_shape: false,
    }
}

fn heading_level(style: Option<&str>) -> Option<u8> {
    let rest = style?.strip_prefix("Heading")?;
    rest.parse::<u8>().ok().filter(|lvl| (1..=6).contains(lvl))
}

fn is_code_style(style: Option<&str>) -> bool {
    style.is_some_and(|s| s.starts_with(super::MARKDOWN_CODE_STYLE_PREFIX))
}

fn code_language_from_style(style: Option<&str>) -> Option<String> {
    super::markdown_code_fence_info(style)
}

fn is_quote_style(style: Option<&str>) -> bool {
    style.is_some_and(|s| s.starts_with(super::MARKDOWN_QUOTE_STYLE))
}

fn is_display_math_paragraph(p: &FlowParagraph) -> bool {
    !p.runs.is_empty()
        && p.runs
            .iter()
            .all(|r| matches!(r.kind, FlowRunKind::Math { display: true, .. }))
}

fn flow_align_to_text_align(align: FlowAlign) -> Option<TextAlign> {
    match align {
        FlowAlign::Center => Some(TextAlign::Center),
        FlowAlign::Right => Some(TextAlign::Right),
        FlowAlign::Justify | FlowAlign::Distribute => Some(TextAlign::Justify),
        FlowAlign::Left => None,
    }
}

fn extract_link_url(link: &ibis_doc_model::Link) -> Option<&str> {
    match link {
        ibis_doc_model::Link::Url(url) => Some(url.as_str()),
        ibis_doc_model::Link::Titled { target, .. } => extract_link_url(target),
        ibis_doc_model::Link::Anchor(_) => None,
    }
}

/// Convert a [`FlowParagraph`] to a presentation [`Paragraph`] preserving
/// inline/display OMML math, bold/italic/strikethrough, inline code styling,
/// hyperlinks, list levels/indents, and alignment.
pub(super) fn convert_flow_paragraph(
    p: &FlowParagraph,
    palette: &SlidePalette,
    ds_theme: Option<&DesignSystemTheme>,
    explicit_text: Option<Rgb>,
    font_size_override: Option<u32>,
    bold_override: Option<bool>,
    italic_override: Option<bool>,
    color_override: Option<Rgb>,
) -> Option<Paragraph> {
    let mut code_check = String::new();
    for run in &p.runs {
        match &run.kind {
            FlowRunKind::Text(text) => code_check.push_str(text),
            FlowRunKind::LineBreak => code_check.push('\n'),
            FlowRunKind::Tab => code_check.push('\t'),
            _ => {}
        }
    }
    if super::is_literal_diagram_fence(&code_check) {
        return Some(Paragraph {
            runs: vec![Run {
                text: code_check,
                style: Default::default(),
            }],
            ..Default::default()
        });
    }

    let base_size = font_size_override.unwrap_or(palette.body_hp);
    let body_font = palette.body_font.clone();
    let default_color = color_override.or_else(|| palette.effective_text_color(explicit_text, ds_theme));

    let mut runs: Vec<Run> = Vec::new();
    for r in &p.runs {
        match &r.kind {
            FlowRunKind::Text(t) => {
                let is_inline_code = r.char_style.as_deref().is_some_and(|s| s.contains("Code"))
                    || r.format.font.as_deref().is_some_and(|f| {
                        let fl = f.to_ascii_lowercase();
                        fl.contains("mono") || fl.contains("consolas") || fl.contains("courier")
                    });
                let run_font = if is_inline_code {
                    Some("Consolas".to_string())
                } else {
                    body_font.clone()
                };
                let run_color = if r.link.is_some() {
                    Some(palette.primary)
                } else {
                    r.format.color.or(default_color)
                };
                let run_size = if is_inline_code {
                    (base_size * 90 / 100).max(1000)
                } else {
                    base_size
                };
                let link = r.link.as_ref().and_then(extract_link_url).and_then(|url| {
                    (url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:"))
                        .then(|| SlideLink::Url(url.to_string()))
                });
                runs.push(Run {
                    text: t.clone(),
                    style: RunStyle {
                        bold: bold_override.or(r.format.bold),
                        italic: italic_override.or(r.format.italic),
                        underline: link.is_some() || r.format.underline.unwrap_or(false),
                        strike: if r.format.strike.unwrap_or(false) {
                            Strike::Single
                        } else {
                            Strike::None
                        },
                        font_size: Some(run_size),
                        font: run_font,
                        color: run_color,
                        highlight: is_inline_code.then_some(palette.code_bg),
                        link,
                        ..RunStyle::default()
                    },
                });
            }
            FlowRunKind::LineBreak => {
                runs.push(Run {
                    text: "\n".to_string(),
                    style: RunStyle {
                        font_size: Some(base_size),
                        ..RunStyle::default()
                    },
                });
            }
            FlowRunKind::Tab => {
                runs.push(Run {
                    text: "    ".to_string(),
                    style: RunStyle {
                        font_size: Some(base_size),
                        ..RunStyle::default()
                    },
                });
            }
            FlowRunKind::Math { math, display, .. } => {
                let linear = math.linear();
                let plain = if linear.is_empty() {
                    math.run_text()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(" ")
                        .to_string()
                } else {
                    linear
                };
                let math_size = if *display {
                    (base_size * 135 / 100).clamp(2200, 2800)
                } else {
                    base_size
                };
                runs.push(Run {
                    text: plain,
                    style: RunStyle {
                        font_size: Some(math_size),
                        font: Some("Cambria Math".to_string()),
                        color: default_color,
                        math: Some(Box::new(math.clone())),
                        math_inline: !display,
                        ..RunStyle::default()
                    },
                });
            }
            FlowRunKind::Ruby { base, text, .. } => {
                runs.push(Run {
                    text: base.clone(),
                    style: RunStyle {
                        font_size: Some(base_size),
                        font: body_font.clone(),
                        color: default_color,
                        ..RunStyle::default()
                    },
                });
                runs.push(Run {
                    text: format!("({text})"),
                    style: RunStyle {
                        font_size: Some((base_size * 55 / 100).max(600)),
                        baseline: 30_000,
                        font: body_font.clone(),
                        color: Some(palette.muted),
                        ..RunStyle::default()
                    },
                });
            }
            FlowRunKind::CheckBox { checked, .. } => {
                let color = if *checked {
                    if palette.is_dark { Rgb(0x4ADE80) } else { Rgb(0x16A34A) }
                } else {
                    palette.muted
                };
                runs.push(Run {
                    text: if *checked { "☑ " } else { "☐ " }.to_string(),
                    style: RunStyle {
                        font_size: Some(base_size),
                        bold: checked.then_some(true),
                        color: Some(color),
                        ..RunStyle::default()
                    },
                });
            }
            _ => {}
        }
    }

    if runs.is_empty() {
        return None;
    }

    let starts_with_checkbox = p
        .runs
        .first()
        .is_some_and(|r| matches!(r.kind, FlowRunKind::CheckBox { .. }));
    let (bullet, level, margin_left, indent) = if starts_with_checkbox {
        (None, 0, 0, 0)
    } else if let Some(ListRef { num_id, level }) = p.list {
        let lvl = level.min(4) as u8;
        let glyph = if num_id == 2 {
            "1.".to_string()
        } else {
            match lvl {
                0 => "•",
                1 => "◦",
                _ => "▪",
            }
            .to_string()
        };
        let mar_l = 240_000 + i64::from(lvl) * 260_000;
        let ind = -200_000;
        (
            Some(Bullet {
                text: glyph,
                picture: None,
                size: 100_000,
                color: Some(palette.primary),
                color_theme: None,
                auto: None,
                symbol: None,
                font: None,
            }),
            lvl,
            mar_l,
            ind,
        )
    } else {
        (None, 0u8, 0, 0)
    };

    Some(Paragraph {
        runs,
        align: flow_align_to_text_align(p.align),
        margin_left,
        indent,
        bullet,
        level,
        space_after: 600,
        ..Paragraph::default()
    })
}

/// Extract rich semantic blocks from `body_blocks` of a non-positioned slide.
pub(super) fn extract_rich_blocks<'a>(
    body_blocks: &[&'a Block],
    media_remap: &HashMap<MediaId, MediaId>,
    palette: &SlidePalette,
    ds_theme: Option<&DesignSystemTheme>,
    explicit_text: Option<Rgb>,
) -> Vec<RichBlock<'a>> {
    let mut blocks: Vec<RichBlock<'a>> = Vec::new();
    let mut i = 0;

    while i < body_blocks.len() {
        match body_blocks[i] {
            Block::Table(tbl) => {
                blocks.push(RichBlock::Table(tbl));
                i += 1;
            }
            Block::Paragraph(p) => {
                // 1. Check embedded pictures/charts first
                let mut visuals: Vec<RichBlock<'a>> = Vec::new();
                for r in &p.runs {
                    match &r.kind {
                        FlowRunKind::Picture { media, size, look } => {
                            if let Some(&new_mid) = media_remap.get(media) {
                                visuals.push(RichBlock::Picture {
                                    media: new_mid,
                                    size: *size,
                                    alt_text: &look.alt_text,
                                });
                            }
                        }
                        FlowRunKind::Shape(shape) => match &shape.kind {
                            ShapeKind::Chart(chart) => visuals.push(RichBlock::Chart(Cow::Borrowed(chart))),
                            ShapeKind::Picture(picture) => {
                                if let Some(&media) = media_remap.get(&picture.media) {
                                    let size = EmuSize::new(shape.frame.width, shape.frame.height);
                                    visuals.push(RichBlock::Picture {
                                        media,
                                        size,
                                        alt_text: &picture.alt_text,
                                    });
                                }
                            }
                            _ => {}
                        },
                        _ => {}
                    }
                }
                if !visuals.is_empty() {
                    blocks.extend(visuals);
                    i += 1;
                    continue;
                }

                // 2. Callout block (title paragraph + following callout body paragraphs)
                if super::callout::callout_bookmark_id(p).is_some() {
                    let accent = p
                        .direct
                        .borders[3]
                        .as_ref()
                        .and_then(|b| b.as_ref())
                        .map(|b| b.color)
                        .unwrap_or_else(|| super::callout_colors("NOTE").0);
                    let background = if palette.is_dark {
                        blend_rgb(palette.surface_subtle, accent, 16)
                    } else {
                        p.direct
                            .shading
                            .flatten()
                            .unwrap_or_else(|| super::callout_colors("NOTE").1)
                    };
                    let mut paras = Vec::new();
                    if let Some(mut title_para) = convert_flow_paragraph(
                        p,
                        palette,
                        ds_theme,
                        explicit_text,
                        Some((palette.body_hp * 95 / 100).max(1400)),
                        Some(true),
                        None,
                        Some(accent),
                    ) {
                        title_para.space_after = 350;
                        paras.push(title_para);
                    }
                    let start_depth = p.style.as_deref().map(super::callout::callout_depth_of_style_id).unwrap_or(1).max(1);
                    i += 1;
                    while i < body_blocks.len() {
                        if let Block::Paragraph(next_p) = body_blocks[i]
                            && (is_quote_style(next_p.style.as_deref())
                                || next_p.style.as_deref().is_some_and(|s| super::callout::callout_depth_of_style_id(s) >= start_depth))
                            && !(super::callout::callout_bookmark_id(next_p).is_some()
                                && next_p.style.as_deref().map(super::callout::callout_depth_of_style_id).unwrap_or(1) == start_depth)
                        {
                            if let Some(mut body_p) = convert_flow_paragraph(
                                next_p,
                                palette,
                                ds_theme,
                                explicit_text,
                                Some((palette.body_hp * 90 / 100).max(1300)),
                                None,
                                None,
                                None,
                            ) {
                                body_p.space_after = 300;
                                paras.push(body_p);
                            }
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    if !paras.is_empty() {
                        blocks.push(RichBlock::Callout {
                            accent,
                            background,
                            paragraphs: paras,
                        });
                    }
                    continue;
                }

                // 3. Regular blockquote (structured or plain left-bordered quote)
                let is_plain_or_styled_quote = |para: &FlowParagraph| {
                    (is_quote_style(para.style.as_deref())
                        || (!is_code_style(para.style.as_deref())
                            && para.direct.borders[3].is_some()
                            && para.direct.borders[0].is_none()
                            && para.direct.borders[1].is_none()
                            && para.direct.borders[2].is_none()))
                        && super::callout::callout_bookmark_id(para).is_none()
                };
                if is_plain_or_styled_quote(p) {
                    let mut paras = Vec::new();
                    while i < body_blocks.len() {
                        if let Block::Paragraph(next_p) = body_blocks[i]
                            && is_plain_or_styled_quote(next_p)
                        {
                            if let Some(mut qp) = convert_flow_paragraph(
                                next_p,
                                palette,
                                ds_theme,
                                explicit_text,
                                Some((palette.body_hp * 95 / 100).max(1400)),
                                None,
                                Some(true),
                                Some(palette.muted),
                            ) {
                                qp.space_after = 350;
                                paras.push(qp);
                            }
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    if !paras.is_empty() {
                        blocks.push(RichBlock::Quote { paragraphs: paras });
                    }
                    continue;
                }

                // 4. Fenced code block (merge consecutive code paragraphs, preserving line breaks)
                if is_code_style(p.style.as_deref()) {
                    let extract_code_text = |para: &FlowParagraph| -> String {
                        let mut out = String::new();
                        for run in &para.runs {
                            match &run.kind {
                                FlowRunKind::Text(t) => out.push_str(t),
                                FlowRunKind::LineBreak => out.push('\n'),
                                FlowRunKind::Tab => out.push_str("    "),
                                _ => {}
                            }
                        }
                        out
                    };
                    let raw = extract_code_text(p);
                    if super::is_literal_diagram_fence(&raw) {
                        if let Some(para) = convert_flow_paragraph(
                            p, palette, ds_theme, explicit_text, None, None, None, None,
                        ) {
                            if let Some(RichBlock::Text(list)) = blocks.last_mut() {
                                list.push(para);
                            } else {
                                blocks.push(RichBlock::Text(vec![para]));
                            }
                        }
                        i += 1;
                        continue;
                    }
                    let language = code_language_from_style(p.style.as_deref());
                    let mut code_lines = vec![raw];
                    i += 1;
                    while i < body_blocks.len() {
                        if let Block::Paragraph(next_p) = body_blocks[i]
                            && is_code_style(next_p.style.as_deref())
                        {
                            let next_raw = extract_code_text(next_p);
                            if super::is_literal_diagram_fence(&next_raw) {
                                break;
                            }
                            code_lines.push(next_raw);
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    blocks.push(RichBlock::Code {
                        language,
                        code: code_lines.join("\n"),
                    });
                    continue;
                }

                // 5. Display math block
                if is_display_math_paragraph(p) {
                    if let Some(mut mp) = convert_flow_paragraph(
                        p, palette, ds_theme, explicit_text, None, None, None, None,
                    ) {
                        mp.align = Some(TextAlign::Center);
                        mp.space_after = 400;
                        blocks.push(RichBlock::DisplayMath { paragraph: mp });
                    }
                    i += 1;
                    continue;
                }

                // 6. Subheading (## / ### / #### inside the slide body)
                if let Some(level) = heading_level(p.style.as_deref()) {
                    let sub_size = match level {
                        1 | 2 => (palette.body_hp * 125 / 100).min(2600),
                        3 => (palette.body_hp * 112 / 100).min(2300),
                        _ => (palette.body_hp * 105 / 100).min(2100),
                    };
                    if let Some(mut hp) = convert_flow_paragraph(
                        p,
                        palette,
                        ds_theme,
                        explicit_text,
                        Some(sub_size),
                        Some(true),
                        None,
                        Some(explicit_text.unwrap_or(palette.primary)),
                    ) {
                        hp.space_before = 400;
                        hp.space_after = 350;
                        blocks.push(RichBlock::Subheading { level, paragraph: hp });
                    }
                    i += 1;
                    continue;
                }

                // 7. Regular paragraph / list item
                if let Some(para) = convert_flow_paragraph(
                    p, palette, ds_theme, explicit_text, None, None, None, None,
                ) {
                    if let Some(RichBlock::Text(list)) = blocks.last_mut() {
                        list.push(para);
                    } else {
                        blocks.push(RichBlock::Text(vec![para]));
                    }
                }
                i += 1;
            }
        }
    }

    blocks
}

// ============================================================================
// CJK-aware text measurement & autofit
// ============================================================================

pub(super) fn text_display_units(text: &str) -> f64 {
    text.chars()
        .map(|c| {
            if ibis_doc_model::text::is_east_asian(c) {
                1.0
            } else if c.is_ascii_uppercase() || c == 'W' || c == 'M' {
                0.68
            } else {
                0.55
            }
        })
        .sum()
}

fn estimate_paragraph_height(para: &Paragraph, box_width: Emu) -> Emu {
    let font_hp = para
        .runs
        .iter()
        .filter_map(|r| r.style.font_size)
        .max()
        .unwrap_or(1800);
    let font_emu = i64::from(font_hp) * EMU_PER_HP;
    let effective_width = (box_width - para.margin_left - para.margin_right).max(font_emu * 4);
    let chars_per_line = (effective_width as f64 / font_emu as f64).max(4.0);

    let mut total_lines: i64 = 0;
    let mut current_line_units = 0.0f64;
    let mut has_content = false;

    for run in &para.runs {
        if run.style.math.is_some() {
            has_content = true;
            current_line_units += text_display_units(&run.text).max(3.0);
            continue;
        }
        let mut segments = run.text.split('\n');
        if let Some(first) = segments.next() {
            if !first.is_empty() {
                has_content = true;
            }
            current_line_units += text_display_units(first);
        }
        for seg in segments {
            total_lines += (current_line_units / chars_per_line).ceil().max(1.0) as i64;
            current_line_units = text_display_units(seg);
            has_content = true;
        }
    }
    if has_content || total_lines == 0 {
        total_lines += (current_line_units / chars_per_line).ceil().max(1.0) as i64;
    }

    let line_height = font_emu * 130 / 100;
    let spacing = i64::from(para.space_before + para.space_after) * EMU_PER_HP;
    total_lines * line_height + spacing
}

pub(super) fn estimate_paragraphs_height(paragraphs: &[Paragraph], box_width: Emu, insets: Insets) -> Emu {
    let inner_w = (box_width - insets.left - insets.right).max(500_000);
    let content_h: Emu = paragraphs
        .iter()
        .map(|p| estimate_paragraph_height(p, inner_w))
        .sum();
    content_h + insets.top + insets.bottom
}

/// Shrink spacing and font sizes when estimated text height exceeds
/// `available_height`, preventing overflow while preserving readability.
pub(super) fn autofit_paragraphs(
    paragraphs: &mut [Paragraph],
    box_width: Emu,
    available_height: Emu,
    insets: Insets,
    min_font_hp: u32,
) {
    if paragraphs.is_empty() || available_height <= 0 {
        return;
    }
    let mut est = estimate_paragraphs_height(paragraphs, box_width, insets);
    if est <= available_height {
        return;
    }
    // Pass 1: tighten paragraph spacing
    for p in paragraphs.iter_mut() {
        p.space_before = p.space_before * 60 / 100;
        p.space_after = p.space_after * 60 / 100;
    }
    est = estimate_paragraphs_height(paragraphs, box_width, insets);
    if est <= available_height {
        return;
    }
    // Pass 2: scale font sizes proportionally down to min_font_hp
    let ratio = (available_height as f64 / est as f64).sqrt().clamp(0.58, 0.95);
    for p in paragraphs.iter_mut() {
        for r in &mut p.runs {
            if let Some(sz) = r.style.font_size {
                let scaled = ((f64::from(sz) * ratio).round() as u32).max(min_font_hp);
                r.style.font_size = Some(scaled);
            }
        }
        p.space_after = (f64::from(p.space_after) * ratio).round() as u32;
    }
}

pub(super) fn make_text_body(paragraphs: Vec<Paragraph>, anchor: VerticalAnchor, insets: Insets) -> TextBody {
    TextBody {
        paragraphs,
        insets,
        anchor,
        autofit: TextAutofit::Shrink,
        ..TextBody::default()
    }
}

// ============================================================================
// Smart Table conversion (content-proportional columns + modern styling)
// ============================================================================

pub(super) fn build_slide_table(
    tbl: &FlowTable,
    total_width: Emu,
    available_height: Emu,
    palette: &SlidePalette,
    ds_theme: Option<&DesignSystemTheme>,
    explicit_text: Option<Rgb>,
) -> Table {
    let cols = tbl.columns.len().max(1);
    let row_count = tbl.rows.len().max(1);

    // Measure max display width per column for proportional allocation
    // and detect numeric-only data columns for automatic right alignment.
    let mut col_max_units = vec![3.0f64; cols];
    let mut col_numeric_count = vec![0usize; cols];
    let mut col_data_count = vec![0usize; cols];
    let has_header = tbl.rows.first().is_some_and(|row| row.header);
    for (r_idx, row) in tbl.rows.iter().enumerate() {
        let is_header = has_header && r_idx == 0;
        let mut col_idx = 0usize;
        for cell in &row.cells {
            let span = cell.span.max(1) as usize;
            if span == 1 && col_idx < cols {
                let text = flow_cell_plain_text(cell);
                let trimmed = text.trim();
                let units = text_display_units(trimmed);
                if units > col_max_units[col_idx] {
                    col_max_units[col_idx] = units;
                }
                if !is_header && !trimmed.is_empty() {
                    col_data_count[col_idx] += 1;
                    if looks_numeric_cell(trimmed) {
                        col_numeric_count[col_idx] += 1;
                    }
                }
            }
            col_idx += span;
        }
    }
    let col_is_numeric: Vec<bool> = (0..cols)
        .map(|c| col_data_count[c] > 0 && col_numeric_count[c] == col_data_count[c])
        .collect();
    let weights: Vec<f64> = col_max_units
        .iter()
        .map(|u| u.sqrt().clamp(2.2, 16.0))
        .collect();
    let total_weight: f64 = weights.iter().sum::<f64>().max(1.0);
    let mut columns: Vec<Emu> = weights
        .iter()
        .map(|w| ((total_width as f64) * (*w / total_weight)).round() as Emu)
        .collect();
    // Adjust last column for rounding
    let sum_cols: Emu = columns.iter().sum();
    if let Some(last) = columns.last_mut() {
        *last += total_width - sum_cols;
    }

    let cell_font_hp: u32 = if row_count >= 10 || cols >= 7 {
        1100
    } else if row_count >= 7 || cols >= 5 {
        1300
    } else {
        1500
    };
    let row_height = (available_height / row_count as i64).clamp(320_000, 620_000);
    let border_stroke = solid_stroke(palette.table_border, 6_350); // 0.5 pt
    let header_border_stroke = solid_stroke(palette.table_header_bg, 12_700); // 1 pt

    let covered = TableCell {
        text: TextBody::default(),
        fill: Fill::None,
        borders: CellBorders::default(),
        column_span: 1,
        row_span: 1,
        merged: true,
    };

    let mut vertical: HashMap<usize, usize> = HashMap::new();
    let mut rows: Vec<TableRow> = Vec::new();

    for (r_idx, row) in tbl.rows.iter().enumerate() {
        let is_header = has_header && r_idx == 0;
        let is_stripe = !is_header && r_idx % 2 == 0;
        let row_fill = if is_header {
            Fill::Solid(Color::opaque(palette.table_header_bg))
        } else if is_stripe {
            Fill::Solid(Color::opaque(palette.table_stripe_bg))
        } else {
            Fill::Solid(Color::opaque(palette.surface))
        };
        let row_text_color = if is_header {
            Some(palette.table_header_text)
        } else {
            Some(explicit_text.unwrap_or(palette.text))
        };
        let borders = CellBorders {
            top: is_header.then(|| header_border_stroke.clone()),
            bottom: Some(if is_header {
                header_border_stroke.clone()
            } else {
                border_stroke.clone()
            }),
            left: None,
            right: None,
            tl_to_br: None,
            bl_to_tr: None,
        };

        let mut cells = Vec::new();
        let mut continuing = HashMap::new();
        for cell in &row.cells {
            let column = cells.len();
            let span = cell.span.max(1);
            if cell.merge == VerticalMerge::Continue
                && let Some(&origin) = vertical.get(&column)
            {
                rows[origin].cells[column].row_span += 1;
                continuing.insert(column, origin);
                cells.extend(std::iter::repeat_n(covered.clone(), span as usize));
                continue;
            }
            if cell.merge == VerticalMerge::Start {
                continuing.insert(column, rows.len());
            }
            let plain = flow_cell_plain_text(cell);
            let status_style = if !is_header && span == 1 {
                status_badge_colors(plain.trim(), palette.is_dark)
            } else {
                None
            };
            let cell_fill = status_style
                .map(|(bg, _)| Fill::Solid(Color::opaque(bg)))
                .unwrap_or_else(|| row_fill.clone());
            let cell_text_color = status_style.map(|(_, fg)| fg).or(row_text_color);
            let force_bold = if is_header || status_style.is_some() {
                Some(true)
            } else {
                None
            };
            let right_align_numeric =
                !is_header && span == 1 && col_is_numeric.get(column).copied().unwrap_or(false);
            let paragraphs: Vec<Paragraph> = cell
                .blocks
                .iter()
                .filter_map(|block| match block {
                    Block::Paragraph(paragraph) => {
                        let mut para = convert_flow_paragraph(
                            paragraph,
                            palette,
                            ds_theme,
                            explicit_text,
                            Some(cell_font_hp),
                            force_bold,
                            None,
                            cell_text_color,
                        )?;
                        if matches!(para.align, None | Some(TextAlign::Left | TextAlign::Justify)) {
                            if right_align_numeric {
                                para.align = Some(TextAlign::Right);
                            } else if status_style.is_some() {
                                para.align = Some(TextAlign::Center);
                            }
                        }
                        para.space_after = 100;
                        Some(para)
                    }
                    _ => None,
                })
                .collect();
            cells.push(TableCell {
                text: TextBody {
                    paragraphs,
                    insets: Insets {
                        left: 80_000,
                        right: 80_000,
                        top: 50_000,
                        bottom: 50_000,
                    },
                    anchor: VerticalAnchor::Middle,
                    autofit: TextAutofit::Shrink,
                    ..TextBody::default()
                },
                fill: cell_fill,
                borders: borders.clone(),
                column_span: span,
                row_span: 1,
                merged: false,
            });
            cells.extend(std::iter::repeat_n(covered.clone(), span as usize - 1));
        }
        vertical = continuing;
        rows.push(TableRow {
            height: row_height,
            cells,
            source: None,
        });
    }

    Table {
        columns,
        rows,
        column_sources: vec![None; cols],
        style_options: TableStyleOptions {
            first_row: has_header,
            band_row: true,
            ..TableStyleOptions::default()
        },
        style_id: None,
        right_to_left: false,
    }
}

fn flow_cell_plain_text(cell: &ibis_doc_model::FlowCell) -> String {
    cell.blocks
        .iter()
        .filter_map(|b| match b {
            Block::Paragraph(p) => Some(super::flow_paragraph_plain_text(p)),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn looks_numeric_cell(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.len() > 24 {
        return false;
    }
    let has_digit = trimmed.chars().any(|c| c.is_ascii_digit());
    if !has_digit {
        return false;
    }
    trimmed.chars().all(|c| {
        c.is_ascii_digit()
            || matches!(
                c,
                '.' | ',' | '+' | '-' | '−' | '%' | '¥' | '$' | '€' | '£' | ' ' | 'x' | 'X' | '倍' | '件' | '円' | '万' | '億'
            )
    })
}

fn status_badge_colors(text: &str, is_dark: bool) -> Option<(Rgb, Rgb)> {
    let upper = text.trim().to_ascii_uppercase();
    let raw = text.trim();
    if matches!(upper.as_str(), "OK" | "PASS" | "DONE" | "GOOD" | "YES")
        || matches!(raw, "完了" | "達成" | "良好" | "済" | "○" | "◎" | "✓" | "✅")
    {
        return Some(if is_dark {
            (Rgb(0x14532D), Rgb(0x86EFAC))
        } else {
            (Rgb(0xDCFCE7), Rgb(0x166534))
        });
    }
    if matches!(upper.as_str(), "WIP" | "WARN" | "WARNING" | "MEDIUM" | "PENDING")
        || matches!(raw, "進行中" | "注意" | "要確認" | "対応中" | "中" | "△" | "⚠")
    {
        return Some(if is_dark {
            (Rgb(0x78350F), Rgb(0xFDE68A))
        } else {
            (Rgb(0xFEF3C7), Rgb(0x92400E))
        });
    }
    if matches!(upper.as_str(), "NG" | "FAIL" | "ERROR" | "HIGH" | "BLOCKED" | "RISK")
        || matches!(raw, "未着手" | "リスク" | "遅延" | "要対応" | "高" | "×" | "✕")
    {
        return Some(if is_dark {
            (Rgb(0x7F1D1D), Rgb(0xFCA5A5))
        } else {
            (Rgb(0xFEE2E2), Rgb(0x991B1B))
        });
    }
    None
}

fn parse_table_number(raw: &str) -> Option<f64> {
    let cleaned: String = raw
        .trim()
        .replace('−', "-")
        .chars()
        .filter(|&c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    cleaned.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Convert a numeric Markdown table into a native editable OOXML [`Chart`] when
/// the slide specifies `<!-- _chart: bar | column | line | pie ["Title"] -->`.
fn flow_table_to_chart(tbl: &FlowTable, spec: &str) -> Option<Chart> {
    let mut tokens = spec.trim().splitn(2, char::is_whitespace);
    let kind_token = tokens.next()?.trim().to_ascii_lowercase().replace('_', "-");
    let mut rest = tokens.next().unwrap_or("").trim();
    let mut show_labels = false;
    if let Some(after) = rest
        .strip_prefix("labels")
        .or_else(|| rest.strip_prefix("data-labels"))
        .filter(|s| s.is_empty() || s.starts_with(char::is_whitespace))
    {
        show_labels = true;
        rest = after.trim();
    }
    let title_text = Some(rest.trim_matches(['"', '\'']).to_string()).filter(|s| !s.is_empty());

    let mut is_combo = false;
    let mut is_secondary = false;
    let (chart_type, grouping) = match kind_token.as_str() {
        "bar" | "hbar" | "clustered-bar" => (
            ChartType::Bar { horizontal: true, gap_width: 150, overlap: 0 },
            Grouping::Standard,
        ),
        "stacked-bar" | "stacked-hbar" => (
            ChartType::Bar { horizontal: true, gap_width: 150, overlap: 100 },
            Grouping::Stacked,
        ),
        "percent-stacked-bar" | "100%-stacked-bar" => (
            ChartType::Bar { horizontal: true, gap_width: 150, overlap: 100 },
            Grouping::PercentStacked,
        ),
        "col" | "column" | "vbar" | "clustered-column" => (
            ChartType::Bar { horizontal: false, gap_width: 150, overlap: 0 },
            Grouping::Standard,
        ),
        "stacked" | "stacked-col" | "stacked-column" => (
            ChartType::Bar { horizontal: false, gap_width: 150, overlap: 100 },
            Grouping::Stacked,
        ),
        "percent-stacked" | "100%-stacked" | "percent-stacked-col" | "percent-stacked-column" | "100%-stacked-column" => (
            ChartType::Bar { horizontal: false, gap_width: 150, overlap: 100 },
            Grouping::PercentStacked,
        ),
        "line" => (ChartType::Line, Grouping::Standard),
        "area" => (ChartType::Area, Grouping::Standard),
        "stacked-area" => (ChartType::Area, Grouping::Stacked),
        "pie" => (ChartType::Pie { first_angle: 0 }, Grouping::Standard),
        "doughnut" | "donut" => (ChartType::Doughnut { first_angle: 0, hole: 55 }, Grouping::Standard),
        "combo" | "bar-line" | "combo-column-line" => {
            is_combo = true;
            (
                ChartType::Bar { horizontal: false, gap_width: 219, overlap: -27 },
                Grouping::Standard,
            )
        }
        "combo-secondary" | "combo-2axis" | "combo-dual" => {
            is_combo = true;
            is_secondary = true;
            (
                ChartType::Bar { horizontal: false, gap_width: 219, overlap: -27 },
                Grouping::Standard,
            )
        }
        _ => return None,
    };

    if tbl.rows.len() < 2 || tbl.columns.len() < 2 {
        return None;
    }
    let has_header = tbl.rows[0].header;
    let header_row = if has_header { Some(&tbl.rows[0]) } else { None };
    let data_rows = if has_header { &tbl.rows[1..] } else { &tbl.rows[..] };
    if data_rows.is_empty() {
        return None;
    }
    let num_series = tbl.columns.len() - 1;
    let series_limit = if matches!(chart_type, ChartType::Pie { .. } | ChartType::Doughnut { .. }) {
        1
    } else {
        num_series
    };

    let mut categories = Vec::with_capacity(data_rows.len());
    let mut series_values: Vec<Vec<Option<Number>>> = vec![Vec::with_capacity(data_rows.len()); series_limit];
    let mut parsed_any = false;
    for row in data_rows {
        let cat = row
            .cells
            .first()
            .map(flow_cell_plain_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        categories.push(cat);
        for s_idx in 0..series_limit {
            let val = row
                .cells
                .get(s_idx + 1)
                .map(flow_cell_plain_text)
                .and_then(|t| parse_table_number(&t))
                .map(Number);
            if val.is_some() {
                parsed_any = true;
            }
            series_values[s_idx].push(val);
        }
    }
    if !parsed_any {
        return None;
    }

    let label_pos_for = |ct: ChartType, grp: Grouping| match (ct, grp) {
        (ChartType::Pie { .. } | ChartType::Doughnut { .. }, _) => LabelPosition::BestFit,
        (_, Grouping::Stacked | Grouping::PercentStacked) => LabelPosition::Center,
        (ChartType::Line | ChartType::Area, _) => LabelPosition::Above,
        _ => LabelPosition::OutsideEnd,
    };

    let mut series: Vec<Series> = series_values
        .into_iter()
        .enumerate()
        .map(|(s_idx, values)| {
            let name = header_row
                .and_then(|r| r.cells.get(s_idx + 1))
                .map(flow_cell_plain_text)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Series {}", s_idx + 1));
            Series {
                name,
                categories: categories.clone(),
                values,
                x_values: Vec::new(),
                bubble_sizes: Vec::new(),
                format: "General".to_string(),
                has_format: false,
                fill: Fill::None,
                stroke: None,
                has_outline: false,
                marker: None,
                explosion: 0,
                inner_shadow: None,
                point_fills: Vec::new(),
                point_strokes: Vec::new(),
                point_explosions: Vec::new(),
                labels: None,
                trendline: None,
                error_bars: None,
                bubble_3d: false,
            }
        })
        .collect();

    let groups = if is_combo && series.len() >= 2 {
        let mut line_s = series.pop().unwrap();
        if show_labels {
            line_s.labels = Some(DataLabels {
                show_value: true,
                position: Some(LabelPosition::Above),
                ..DataLabels::default()
            });
        }
        if show_labels {
            for s in &mut series {
                s.labels = Some(DataLabels {
                    show_value: true,
                    position: Some(LabelPosition::OutsideEnd),
                    ..DataLabels::default()
                });
            }
        }
        vec![
            ChartGroup {
                kind: chart_type,
                of_pie: None,
                grouping: Grouping::Standard,
                series,
                axes: vec![100_000_001, 100_000_002],
                three_d: None,
            },
            ChartGroup {
                kind: ChartType::Line,
                of_pie: None,
                grouping: Grouping::Standard,
                series: vec![line_s],
                axes: vec![100_000_001, if is_secondary { 100_000_003 } else { 100_000_002 }],
                three_d: None,
            },
        ]
    } else {
        if show_labels {
            let is_pie = matches!(chart_type, ChartType::Pie { .. } | ChartType::Doughnut { .. });
            let pos = label_pos_for(chart_type, grouping);
            for s in &mut series {
                s.labels = Some(DataLabels {
                    show_value: true,
                    show_percent: is_pie,
                    position: Some(pos),
                    ..DataLabels::default()
                });
            }
        }
        vec![ChartGroup {
            kind: chart_type,
            of_pie: None,
            grouping,
            series,
            axes: Vec::new(),
            three_d: None,
        }]
    };

    Some(Chart {
        groups,
        title: title_text.map(|text| ChartTitle {
            text,
            style: ChartText::default(),
            at: None,
        }),
        ..Chart::empty()
    })
}

// ============================================================================
// Shape builders for rich blocks (Callout, Code, Quote, Card, Header/Footer)
// ============================================================================

fn build_callout_shapes(
    frame: EmuRect,
    accent: Rgb,
    background: Rgb,
    mut paragraphs: Vec<Paragraph>,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Vec<Shape> {
    let bar_w = (frame.width / 80).clamp(48_000, 72_000);
    let insets = Insets {
        left: bar_w + 130_000,
        right: 140_000,
        top: 90_000,
        bottom: 90_000,
    };
    autofit_paragraphs(&mut paragraphs, frame.width, frame.height, insets, 1100);
    let mut card = AutoShape::new(
        Geometry::RoundRect { radius: 8_000 },
        Fill::Solid(Color::opaque(background)),
        Some(solid_stroke(blend_rgb(accent, background, 65), 9_525)),
    );
    card.text = Some(make_text_body(paragraphs, VerticalAnchor::Middle, insets));

    let bar = AutoShape::new(
        Geometry::Rect,
        Fill::Solid(Color::opaque(accent)),
        None,
    );
    let bar_frame = EmuRect::new(
        frame.x + 12_000,
        frame.y + 36_000,
        bar_w,
        (frame.height - 72_000).max(60_000),
    );
    vec![
        Shape::new(fresh_shape_id(), frame, ShapeKind::Auto(card)),
        Shape::new(fresh_shape_id(), bar_frame, ShapeKind::Auto(bar)),
    ]
}

fn build_quote_shapes(
    frame: EmuRect,
    mut paragraphs: Vec<Paragraph>,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Vec<Shape> {
    // If a single blockquote paragraph ends with ` — Author` / ` ― 出典`, split it
    // into a quote body paragraph and a right-aligned attribution paragraph.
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
                paragraphs = vec![
                    Paragraph {
                        align: Some(TextAlign::Left),
                        space_after: 200,
                        runs: vec![Run { text: body_text, style: base_style.clone() }],
                        ..Paragraph::default()
                    },
                    Paragraph {
                        align: Some(TextAlign::Right),
                        runs: vec![Run { text: attr_text, style: base_style }],
                        ..Paragraph::default()
                    },
                ];
            }
        }
    }
    for p in &mut paragraphs {
        if p.align.is_none() {
            p.align = Some(TextAlign::Left);
        }
    }
    // Style pull-quote attribution on the last paragraph (`— Author`, `― 出典`, `-- Author`)
    if paragraphs.len() >= 2
        && let Some(last) = paragraphs.last_mut()
    {
        let text: String = last.runs.iter().map(|r| r.text.as_str()).collect();
        let trimmed = text.trim();
        if trimmed.starts_with('—')
            || trimmed.starts_with('―')
            || trimmed.starts_with('–')
            || trimmed.starts_with("--")
        {
            last.align = Some(TextAlign::Right);
            last.space_before = 200;
            last.space_after = 0;
            for r in &mut last.runs {
                r.style.italic = Some(false);
                r.style.bold = Some(true);
                r.style.color = Some(palette.muted);
                r.style.font_size = Some(r.style.font_size.unwrap_or(1500).min(1500));
            }
        }
    }
    let bar_w = 50_000;
    let insets = Insets {
        left: bar_w + 140_000,
        right: 140_000,
        top: 70_000,
        bottom: 70_000,
    };
    autofit_paragraphs(&mut paragraphs, frame.width, frame.height, insets, 1100);
    let mut box_shape = AutoShape::new(
        Geometry::RoundRect { radius: 6_000 },
        Fill::Solid(Color::opaque(palette.surface_subtle)),
        None,
    );
    box_shape.text = Some(make_text_body(paragraphs, VerticalAnchor::Middle, insets));

    let bar = AutoShape::new(
        Geometry::Rect,
        Fill::Solid(Color::opaque(palette.primary)),
        None,
    );
    let bar_frame = EmuRect::new(frame.x, frame.y + 24_000, bar_w, (frame.height - 48_000).max(60_000));
    vec![
        Shape::new(fresh_shape_id(), frame, ShapeKind::Auto(box_shape)),
        Shape::new(fresh_shape_id(), bar_frame, ShapeKind::Auto(bar)),
    ]
}

/// Build native editable left/right speech bubbles + circular speaker avatar badges
/// from a fenced ```` ```chat ```` block (`< Name: msg` / `> Name: msg`).
fn build_chat_shapes(
    frame: EmuRect,
    code: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Vec<Shape> {
    struct Turn {
        is_right: bool,
        speaker: String,
        message: String,
    }
    let mut turns: Vec<Turn> = Vec::new();
    for (idx, raw) in code.lines().map(str::trim).filter(|l| !l.is_empty()).enumerate() {
        let (is_right, rest) = if let Some(r) = raw.strip_prefix('>') {
            (true, r.trim())
        } else if let Some(r) = raw.strip_prefix('<') {
            (false, r.trim())
        } else {
            (idx % 2 == 1, raw)
        };
        let (speaker, message) = if let Some((sp, msg)) = rest.split_once(':').or_else(|| rest.split_once('：')) {
            (sp.trim().to_string(), msg.trim().to_string())
        } else {
            (if is_right { "B" } else { "A" }.to_string(), rest.to_string())
        };
        if !message.is_empty() {
            turns.push(Turn { is_right, speaker, message });
        }
    }
    if turns.is_empty() {
        return Vec::new();
    }
    let n = turns.len() as i64;
    let gap_y = 140_000i64.min((frame.height / (n * 5).max(1)).max(60_000));
    let row_h = ((frame.height - gap_y * (n - 1)) / n).clamp(520_000, 1_150_000);
    let avatar_d = (row_h * 56 / 100).clamp(360_000, 520_000);
    let avatar_gap = 120_000i64;
    let bubble_w = (frame.width * 72 / 100).max(1_800_000);
    let total_h = row_h * n + gap_y * (n - 1);
    let start_y = frame.y + ((frame.height - total_h).max(0) / 2);

    let mut shapes = Vec::new();
    for (i, turn) in turns.into_iter().enumerate() {
        let y = start_y + i as i64 * (row_h + gap_y);
        let avatar_y = y + (row_h - avatar_d) / 2;
        let (avatar_x, bubble_x, avatar_fill, bubble_fill, bubble_border, speaker_col, msg_col) = if turn.is_right {
            let ax = frame.x + frame.width - avatar_d;
            let bx = ax - avatar_gap - bubble_w;
            (
                ax,
                bx,
                palette.primary,
                palette.primary,
                None,
                Rgb(0xDBEAFE),
                Rgb::WHITE,
            )
        } else {
            let ax = frame.x;
            let bx = ax + avatar_d + avatar_gap;
            (
                ax,
                bx,
                palette.secondary,
                palette.surface_subtle,
                Some(solid_stroke(palette.card_border, 9_525)),
                palette.primary,
                palette.text,
            )
        };

        // Circular avatar badge with speaker initial
        let initial = turn
            .speaker
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "?".to_string());
        let mut avatar = AutoShape::new(
            Geometry::Ellipse,
            Fill::Solid(Color::opaque(avatar_fill)),
            None,
        );
        avatar.text = Some(make_text_body(
            vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: initial,
                    style: RunStyle {
                        font_size: Some(1500),
                        bold: Some(true),
                        color: Some(Rgb::WHITE),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Middle,
            Insets { left: 20_000, right: 20_000, top: 20_000, bottom: 20_000 },
        ));
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(avatar_x, avatar_y, avatar_d, avatar_d),
            ShapeKind::Auto(avatar),
        ));

        // Speech bubble card
        let insets = Insets { left: 160_000, right: 160_000, top: 70_000, bottom: 70_000 };
        let mut paras = vec![
            Paragraph {
                space_after: 120,
                runs: vec![Run {
                    text: turn.speaker,
                    style: RunStyle {
                        font_size: Some(1200),
                        bold: Some(true),
                        color: Some(speaker_col),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            },
            Paragraph {
                runs: vec![Run {
                    text: turn.message,
                    style: RunStyle {
                        font_size: Some(1550),
                        color: Some(msg_col),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            },
        ];
        autofit_paragraphs(&mut paras, bubble_w, row_h, insets, 1050);
        let mut bubble = AutoShape::new(
            Geometry::RoundRect { radius: 14_000 },
            Fill::Solid(Color::opaque(bubble_fill)),
            bubble_border,
        );
        bubble.shadow = Some(subtle_card_shadow(palette.is_dark));
        bubble.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(bubble_x, y, bubble_w, row_h),
            ShapeKind::Auto(bubble),
        ));
    }
    shapes
}

/// Build native editable horizontal progress bars + percentage labels from a
/// fenced ```` ```progress ```` block (`Label: 85%`).
fn build_progress_shapes(
    frame: EmuRect,
    code: &str,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Vec<Shape> {
    let mut items: Vec<(String, f64)> = Vec::new();
    for raw in code.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some((lbl, val)) = raw
            .rsplit_once(':')
            .or_else(|| raw.rsplit_once('：'))
            .or_else(|| raw.rsplit_once('|'))
        {
            if let Some(pct) = parse_table_number(val) {
                items.push((lbl.trim().to_string(), pct.clamp(0.0, 100.0)));
            }
        }
    }
    if items.is_empty() {
        return Vec::new();
    }
    let n = items.len() as i64;
    let gap_y = 140_000i64.min((frame.height / (n * 5).max(1)).max(60_000));
    let row_h = ((frame.height - gap_y * (n - 1)) / n).clamp(520_000, 960_000);
    let label_h = (row_h * 45 / 100).max(260_000);
    let bar_h = (row_h * 38 / 100).clamp(180_000, 320_000);
    let pct_w = 1_100_000i64;
    let label_w = (frame.width - pct_w - 80_000).max(1_000_000);
    let total_h = row_h * n + gap_y * (n - 1);
    let start_y = frame.y + ((frame.height - total_h).max(0) / 2);

    let mut shapes = Vec::new();
    for (i, (label, pct)) in items.into_iter().enumerate() {
        let y = start_y + i as i64 * (row_h + gap_y);
        let bar_color = if pct >= 80.0 {
            if palette.is_dark { Rgb(0x4ADE80) } else { Rgb(0x16A34A) }
        } else if pct >= 40.0 {
            palette.primary
        } else {
            Rgb(0xD97706)
        };

        // Label text box
        let label_body = make_text_body(
            vec![Paragraph {
                runs: vec![Run {
                    text: label,
                    style: RunStyle {
                        font_size: Some(1500),
                        bold: Some(true),
                        color: Some(palette.text),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Bottom,
            Insets { left: 20_000, right: 20_000, top: 10_000, bottom: 20_000 },
        );
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(frame.x, y, label_w, label_h),
            ShapeKind::TextBox(label_body),
        ));

        // Right-aligned percentage text box
        let pct_body = make_text_body(
            vec![Paragraph {
                align: Some(TextAlign::Right),
                runs: vec![Run {
                    text: format!("{}%", pct.round() as i64),
                    style: RunStyle {
                        font_size: Some(1500),
                        bold: Some(true),
                        color: Some(bar_color),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            VerticalAnchor::Bottom,
            Insets { left: 20_000, right: 20_000, top: 10_000, bottom: 20_000 },
        );
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(frame.x + frame.width - pct_w, y, pct_w, label_h),
            ShapeKind::TextBox(pct_body),
        ));

        // Track background + filled progress bar
        let bar_y = y + label_h + 40_000;
        let track = AutoShape::new(
            Geometry::RoundRect { radius: 45_000 },
            Fill::Solid(Color::opaque(palette.surface_subtle)),
            Some(solid_stroke(palette.card_border, 6_350)),
        );
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(frame.x, bar_y, frame.width, bar_h),
            ShapeKind::Auto(track),
        ));
        let fill_w = ((frame.width as f64) * (pct / 100.0)).round() as Emu;
        if fill_w >= 80_000 {
            let fill_bar = AutoShape::new(
                Geometry::RoundRect { radius: 45_000 },
                Fill::Solid(Color::opaque(bar_color)),
                None,
            );
            shapes.push(Shape::new(
                fresh_shape_id(),
                EmuRect::new(frame.x, bar_y, fill_w.min(frame.width), bar_h),
                ShapeKind::Auto(fill_bar),
            ));
        }
    }
    shapes
}

fn is_code_keyword(word: &str, lang: &str) -> bool {
    match lang {
        "rust" | "rs" => matches!(
            word,
            "fn" | "let" | "mut" | "pub" | "struct" | "enum" | "impl" | "trait" | "match"
                | "if" | "else" | "for" | "while" | "loop" | "return" | "use" | "mod"
                | "const" | "static" | "async" | "await" | "where" | "type" | "in" | "as"
                | "true" | "false" | "self" | "Self" | "super"
        ),
        "ts" | "tsx" | "js" | "jsx" | "typescript" | "javascript" => matches!(
            word,
            "const" | "let" | "var" | "function" | "return" | "if" | "else" | "for" | "while"
                | "async" | "await" | "import" | "export" | "from" | "class" | "interface"
                | "type" | "new" | "try" | "catch" | "throw" | "true" | "false" | "null"
                | "undefined"
        ),
        "py" | "python" => matches!(
            word,
            "def" | "class" | "return" | "if" | "elif" | "else" | "for" | "while" | "import"
                | "from" | "as" | "with" | "try" | "except" | "async" | "await" | "in" | "not"
                | "and" | "or" | "True" | "False" | "None"
        ),
        "sql" => matches!(
            word.to_ascii_uppercase().as_str(),
            "SELECT" | "FROM" | "WHERE" | "JOIN" | "LEFT" | "INNER" | "ON" | "GROUP" | "BY"
                | "ORDER" | "LIMIT" | "INSERT" | "INTO" | "VALUES" | "UPDATE" | "SET"
                | "DELETE" | "AS" | "AND" | "OR" | "NOT" | "NULL" | "COUNT" | "SUM"
        ),
        _ => matches!(
            word,
            "fn" | "let" | "const" | "function" | "def" | "class" | "return" | "if" | "else"
                | "for" | "while" | "import" | "export" | "true" | "false"
        ),
    }
}

pub(super) fn highlight_code_line(line: &str, lang: &str, base_hp: u32, palette: &SlidePalette) -> Vec<Run> {
    if line.is_empty() {
        return vec![Run {
            text: " ".to_string(),
            style: RunStyle {
                font_size: Some(base_hp),
                font: Some("Consolas".to_string()),
                color: Some(palette.code_text),
                ..RunStyle::default()
            },
        }];
    }

    let (kw_col, str_col, cmt_col, num_col, type_col) = if palette.is_dark {
        (Rgb(0xC084FC), Rgb(0x34D399), Rgb(0x94A3B8), Rgb(0xFBBF24), Rgb(0x38BDF8))
    } else {
        (Rgb(0x7C3AED), Rgb(0x047857), Rgb(0x64748B), Rgb(0xB45309), Rgb(0x0369A1))
    };

    let make_run = |text: String, color: Rgb, bold: bool, italic: bool| Run {
        text,
        style: RunStyle {
            font_size: Some(base_hp),
            font: Some("Consolas".to_string()),
            color: Some(color),
            bold: bold.then_some(true),
            italic: italic.then_some(true),
            ..RunStyle::default()
        },
    };

    // Unified diff / patch highlighting
    if matches!(lang, "diff" | "patch") {
        let (add_col, del_col, hunk_col) = if palette.is_dark {
            (Rgb(0x4ADE80), Rgb(0xF87171), Rgb(0x38BDF8))
        } else {
            (Rgb(0x15803D), Rgb(0xB91C1C), Rgb(0x0369A1))
        };
        if line.starts_with("@@") {
            return vec![make_run(line.to_string(), hunk_col, true, false)];
        }
        if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") || line.starts_with("index ") {
            return vec![make_run(line.to_string(), cmt_col, true, false)];
        }
        if line.starts_with('+') {
            return vec![make_run(line.to_string(), add_col, true, false)];
        }
        if line.starts_with('-') {
            return vec![make_run(line.to_string(), del_col, true, false)];
        }
        return vec![make_run(line.to_string(), palette.code_text, false, false)];
    }

    // Whole-line comments (Markdown HTML comment, hash comment for py/sh/yaml, //, --)
    let trimmed = line.trim_start();
    if trimmed.starts_with("<!--")
        || trimmed.starts_with("//")
        || (matches!(lang, "py" | "python" | "sh" | "bash" | "yaml" | "yml" | "toml") && trimmed.starts_with('#'))
        || (lang == "sql" && trimmed.starts_with("--"))
    {
        return vec![make_run(line.to_string(), cmt_col, false, true)];
    }

    let mut runs = Vec::new();
    let chars: Vec<char> = line.chars().collect();
    let len = chars.len();
    let mut i = 0;

    while i < len {
        // Inline // comment
        if i + 1 < len && chars[i] == '/' && chars[i + 1] == '/' {
            let rest: String = chars[i..].iter().collect();
            runs.push(make_run(rest, cmt_col, false, true));
            break;
        }
        // String literal
        if matches!(chars[i], '"' | '\'' | '`') {
            let quote = chars[i];
            let start = i;
            i += 1;
            while i < len {
                if chars[i] == '\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if chars[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            let lit: String = chars[start..i].iter().collect();
            runs.push(make_run(lit, str_col, false, false));
            continue;
        }
        // Number literal
        if chars[i].is_ascii_digit()
            && (i == 0 || (!chars[i - 1].is_ascii_alphanumeric() && chars[i - 1] != '_'))
        {
            let start = i;
            while i < len && (chars[i].is_ascii_alphanumeric() || matches!(chars[i], '.' | '_')) {
                i += 1;
            }
            let num: String = chars[start..i].iter().collect();
            runs.push(make_run(num, num_col, false, false));
            continue;
        }
        // Identifier / keyword / type
        if chars[i].is_ascii_alphabetic() || chars[i] == '_' {
            let start = i;
            while i < len && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            if is_code_keyword(&word, lang) {
                runs.push(make_run(word, kw_col, true, false));
            } else if word.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                && word.chars().any(|c| c.is_ascii_lowercase())
            {
                runs.push(make_run(word, type_col, false, false));
            } else {
                runs.push(make_run(word, palette.code_text, false, false));
            }
            continue;
        }
        // Punctuation / whitespace run
        let start = i;
        while i < len
            && !matches!(chars[i], '"' | '\'' | '`')
            && !chars[i].is_ascii_alphanumeric()
            && chars[i] != '_'
            && !(i + 1 < len && chars[i] == '/' && chars[i + 1] == '/')
        {
            i += 1;
        }
        let plain: String = chars[start..i].iter().collect();
        runs.push(make_run(plain, palette.code_text, false, false));
    }
    runs
}

fn build_card_shapes(
    frame: EmuRect,
    mut paragraphs: Vec<Paragraph>,
    palette: &SlidePalette,
    with_border_card: bool,
    accent_color: Rgb,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Vec<Shape> {
    let insets = Insets {
        left: 170_000,
        right: 170_000,
        top: if with_border_card { 190_000 } else { 80_000 },
        bottom: 140_000,
    };
    autofit_paragraphs(&mut paragraphs, frame.width, frame.height, insets, 1150);

    if !with_border_card {
        let body = make_text_body(paragraphs, VerticalAnchor::Top, insets);
        return vec![Shape::new(fresh_shape_id(), frame, ShapeKind::TextBox(body))];
    }

    let mut card = AutoShape::new(
        Geometry::RoundRect { radius: 9_000 },
        Fill::Solid(Color::opaque(palette.surface_subtle)),
        Some(solid_stroke(palette.card_border, 9_525)),
    );
    card.shadow = Some(subtle_card_shadow(palette.is_dark));
    card.text = Some(make_text_body(paragraphs, VerticalAnchor::Top, insets));

    // Top accent bar inside the card
    let accent_bar = AutoShape::new(
        Geometry::Rect,
        Fill::Solid(Color::opaque(accent_color)),
        None,
    );
    let bar_frame = EmuRect::new(
        frame.x + 140_000,
        frame.y + 40_000,
        (frame.width - 280_000).max(100_000),
        48_000,
    );

    vec![
        Shape::new(fresh_shape_id(), frame, ShapeKind::Auto(card)),
        Shape::new(fresh_shape_id(), bar_frame, ShapeKind::Auto(accent_bar)),
    ]
}

pub(super) fn sidebar_width(slide_size: EmuSize) -> Emu {
    scale_x(1_800_000, slide_size)
}

pub(super) fn sidebar_content_left_x(slide_size: EmuSize) -> Emu {
    sidebar_width(slide_size) + scale_x(280_000, slide_size)
}

pub(super) fn header_shape(
    text: &str,
    slide_size: EmuSize,
    palette: &SlidePalette,
    left_x: Option<Emu>,
    has_top_right_org: bool,
    id: ShapeId,
) -> Shape {
    let x = left_x.unwrap_or_else(|| scale_x(MARGIN_X, slide_size));
    let right_reserve = if has_top_right_org {
        scale_x(2_680_000 + MARGIN_X, slide_size)
    } else {
        scale_x(MARGIN_X, slide_size)
    };
    let w = (slide_size.width - x - right_reserve).max(1_500_000);
    let frame = EmuRect::new(x, scale_y(60_000, slide_size), w, scale_y(280_000, slide_size));
    let body = TextBody {
        paragraphs: vec![Paragraph {
            align: Some(TextAlign::Left),
            runs: vec![Run {
                text: text.to_string(),
                style: RunStyle {
                    font_size: Some(1100),
                    font: palette.body_font.clone(),
                    color: Some(palette.muted),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }],
        insets: Insets { left: 0, right: 0, top: 20_000, bottom: 20_000 },
        ..TextBody::default()
    };
    Shape::new(id, frame, ShapeKind::TextBox(body))
}

pub(super) fn footer_shape(
    text: &str,
    slide_size: EmuSize,
    palette: &SlidePalette,
    left_x: Option<Emu>,
    id: ShapeId,
) -> Shape {
    let x = left_x.unwrap_or_else(|| scale_x(MARGIN_X, slide_size));
    let max_right = slide_size.width * 83 / 100;
    let w = (max_right - x).max(2_000_000);
    let frame = EmuRect::new(
        x,
        scale_y(STANDARD_H - 420_000, slide_size),
        w,
        scale_y(280_000, slide_size),
    );
    let body = TextBody {
        paragraphs: vec![Paragraph {
            align: Some(TextAlign::Left),
            runs: vec![Run {
                text: text.to_string(),
                style: RunStyle {
                    font_size: Some(1100),
                    font: palette.body_font.clone(),
                    color: Some(palette.muted),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }],
        insets: Insets { left: 0, right: 0, top: 20_000, bottom: 20_000 },
        ..TextBody::default()
    };
    Shape::new(id, frame, ShapeKind::TextBox(body))
}

pub(crate) const CLASSIFICATION_BADGE_SHAPE_NAME: &str = "sorane:classification-badge";
pub(crate) const CLASSIFICATION_HEADER_SHAPE_NAME: &str = "sorane:classification-header";
pub(crate) const CLASSIFICATION_FOOTER_SHAPE_NAME: &str = "sorane:classification-footer";

/// Estimate visual glyph width units (CJK/wide chars ≈ 1.85 units, ASCII ≈ 1.0 unit).
fn visual_text_units(text: &str) -> f64 {
    text.chars()
        .map(|c| if c.is_ascii() { 1.0 } else { 1.85 })
        .sum()
}

/// Top-right pill badge displaying the document's sensitivity classification level.
pub(crate) fn classification_badge_shape(
    label: &crate::sensitivity::SensitivityLabel,
    slide_size: EmuSize,
    font: Option<&str>,
    bg_override: Option<Rgb>,
    id: ShapeId,
) -> Shape {
    let badge_text = label.format_badge_text();
    let colors = label.badge_colors();
    let bg = bg_override.unwrap_or(colors.bg);
    let border = if bg_override.is_some() { bg } else { colors.border };

    let units = visual_text_units(&badge_text).max(4.0);
    let badge_w = ((units * 92_000.0) as i64 + 360_000).clamp(1_050_000, 3_800_000);
    let badge_h = 285_000;
    let frame = scale_rect(
        EmuRect::new(STANDARD_W - MARGIN_X - badge_w, 72_000, badge_w, badge_h),
        slide_size,
    );

    let body = TextBody {
        paragraphs: vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: badge_text,
                style: RunStyle {
                    font_size: Some(1000),
                    bold: Some(true),
                    font: font.map(str::to_string),
                    color: Some(colors.text),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }],
        anchor: VerticalAnchor::Middle,
        insets: Insets {
            left: 80_000,
            right: 80_000,
            top: 20_000,
            bottom: 20_000,
        },
        ..TextBody::default()
    };

    let mut pill = AutoShape::new(
        Geometry::RoundRect { radius: 48_000 },
        Fill::Solid(Color::opaque(bg)),
        Some(solid_stroke(border, 9_525)),
    );
    pill.text = Some(body);
    Shape::new(id, frame, ShapeKind::Auto(pill))
}

pub(crate) const DOCUMENT_META_BADGE_SHAPE_NAME: &str = "sorane:document-meta-badge";

/// Top-left pill badges on PPTX cover/content slides rendering shared [`DocumentMeta`]
/// (`doc_number`, `Normative`/`Informative`, `DRAFT`) with the active design system palette.
pub(super) fn document_meta_badge_shapes(
    meta: &super::document_template::DocumentMeta,
    profile: &crate::design_system::PresentationTemplateProfile,
    palette: &SlidePalette,
    slide_size: EmuSize,
    is_cover_slide: bool,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Vec<(ShapeId, Shape)> {
    let mut specs: Vec<(String, Rgb, Rgb, Rgb)> = Vec::new();
    if is_cover_slide {
        if profile.show_doc_number_badge
            && let Some(num) = meta.ds_number.as_deref()
        {
            specs.push((
                num.to_string(),
                palette.surface_subtle,
                palette.primary,
                palette.primary,
            ));
        }
        if profile.show_normative_badge
            && let Some(ns) = meta.normative_status
        {
            match ns {
                super::document_template::NormativeStatus::Normative => specs.push((
                    ns.label().to_string(),
                    palette.primary,
                    palette.primary,
                    Rgb::WHITE,
                )),
                super::document_template::NormativeStatus::Informative => specs.push((
                    ns.label().to_string(),
                    Rgb::WHITE,
                    palette.primary,
                    palette.primary,
                )),
            }
        }
        if profile.show_draft_badge
            && let Some(draft_text) = meta.effective_draft_badge()
        {
            specs.push((
                draft_text,
                super::document_template::DRAFT_BG,
                super::document_template::DRAFT_BORDER,
                super::document_template::DRAFT_TEXT,
            ));
        }
    } else if profile.show_draft_badge
        && let Some(draft_text) = meta.effective_draft_badge()
    {
        specs.push((
            draft_text,
            super::document_template::DRAFT_BG,
            super::document_template::DRAFT_BORDER,
            super::document_template::DRAFT_TEXT,
        ));
    }

    if specs.is_empty() {
        return Vec::new();
    }

    let font = palette.heading_font.as_deref().or(palette.body_font.as_deref());
    let badge_h = 270_000i64;
    let gap = 110_000i64;
    let mut cursor_x = MARGIN_X;
    let max_x = STANDARD_W - MARGIN_X - 2_200_000; // leave space on right for classification badge
    let mut out = Vec::with_capacity(specs.len());

    for (text, bg, border, fg) in specs {
        let units = visual_text_units(&text).max(3.5);
        let badge_w = ((units * 86_000.0) as i64 + 300_000).clamp(880_000, 3_400_000);
        if cursor_x + badge_w > max_x && !out.is_empty() {
            break;
        }
        let id = fresh_shape_id();
        let frame = scale_rect(EmuRect::new(cursor_x, 72_000, badge_w, badge_h), slide_size);
        let body = TextBody {
            paragraphs: vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text,
                    style: RunStyle {
                        font_size: Some(950),
                        bold: Some(true),
                        font: font.map(str::to_string),
                        color: Some(fg),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            anchor: VerticalAnchor::Middle,
            insets: Insets {
                left: 60_000,
                right: 60_000,
                top: 18_000,
                bottom: 18_000,
            },
            ..TextBody::default()
        };
        let mut pill = AutoShape::new(
            Geometry::RoundRect { radius: 48_000 },
            Fill::Solid(Color::opaque(bg)),
            Some(solid_stroke(border, 9_525)),
        );
        pill.text = Some(body);
        out.push((id, Shape::new(id, frame, ShapeKind::Auto(pill))));
        cursor_x += badge_w + gap;
    }

    out
}

pub(crate) const COVER_LOGO_SHAPE_NAME: &str = "sorane:cover-logo";

/// Bottom-right organization logo on PPTX cover slide declared via `layouts.yaml` (`presentation.cover_logo`).
pub(super) fn cover_logo_shape(
    logo_path: &std::path::Path,
    slide_size: EmuSize,
    media_list: &mut Vec<ibis_doc_model::Media>,
    id: ShapeId,
) -> Option<Shape> {
    let (format, bytes, px_w, px_h) = super::document_template::load_image_asset(logo_path)?;
    let next_media_id = media_list.iter().map(|m| m.id.0).max().unwrap_or(0) + 1;
    let media_id = ibis_doc_model::MediaId(next_media_id);
    media_list.push(ibis_doc_model::Media {
        id: media_id,
        format,
        data: bytes.into(),
    });
    let logo_h = 460_000i64;
    let logo_w = (((logo_h as f64) * (px_w as f64) / (px_h.max(1) as f64)).round() as i64)
        .clamp(320_000, 2_400_000);
    let frame = scale_rect(
        EmuRect::new(
            STANDARD_W - MARGIN_X - logo_w,
            STANDARD_H - 320_000 - logo_h,
            logo_w,
            logo_h,
        ),
        slide_size,
    );
    Some(Shape::new(
        id,
        frame,
        ShapeKind::Picture(Picture {
            media: media_id,
            crop: ibis_doc_model::Crop::default(),
            stroke: None,
            corner: 0,
            duotone: None,
            clear: None,
            luminance: None,
            clip: None,
            shadow: None,
            reflection: None,
            soft_edge: None,
            alt_text: ibis_doc_model::AltText::default(),
            decorative: true,
            name: COVER_LOGO_SHAPE_NAME.to_string(),
            geometry: None,
            effects: ibis_doc_model::BlipEffects::default(),
            tile: None,
            artistic_effect: None,
            fill_rect: None,
        }),
    ))
}

/// Compact classification header or footer bar displaying scope, purpose, and handling notice.
pub(crate) fn classification_banner_shape(
    text: &str,
    is_header: bool,
    slide_size: EmuSize,
    font: Option<&str>,
    color: Rgb,
    id: ShapeId,
) -> Shape {
    let frame = if is_header {
        scale_rect(
            EmuRect::new(MARGIN_X, 72_000, STANDARD_W - MARGIN_X * 2 - 2_000_000, 260_000),
            slide_size,
        )
    } else {
        scale_rect(
            EmuRect::new(MARGIN_X, STANDARD_H - 390_000, STANDARD_W * 78 / 100, 260_000),
            slide_size,
        )
    };
    let body = TextBody {
        paragraphs: vec![Paragraph {
            align: Some(TextAlign::Left),
            runs: vec![Run {
                text: text.to_string(),
                style: RunStyle {
                    font_size: Some(950),
                    bold: Some(is_header),
                    font: font.map(str::to_string),
                    color: Some(color),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }],
        anchor: VerticalAnchor::Middle,
        insets: Insets {
            left: 0,
            right: 0,
            top: 15_000,
            bottom: 15_000,
        },
        ..TextBody::default()
    };
    Shape::new(id, frame, ShapeKind::TextBox(body))
}

// ============================================================================
// Card section grouping & layout detection
// ============================================================================

/// Detect whether `blocks` form 2..=4 subheading-led card/column sections
/// (with no visual blocks mixed in).
fn group_card_sections(blocks: &[RichBlock<'_>]) -> Option<Vec<Vec<Paragraph>>> {
    if blocks.iter().any(RichBlock::is_visual) {
        return None;
    }
    let mut sections: Vec<Vec<Paragraph>> = Vec::new();
    for block in blocks {
        match block {
            RichBlock::Subheading { paragraph, .. } => {
                let mut head = paragraph.clone();
                head.space_before = 0;
                head.space_after = 450;
                sections.push(vec![head]);
            }
            RichBlock::Text(paras) => {
                if let Some(current) = sections.last_mut() {
                    current.extend(paras.iter().cloned());
                } else {
                    // Leading prose before first subheading: not pure cards
                    return None;
                }
            }
            RichBlock::Quote { paragraphs } | RichBlock::Callout { paragraphs, .. } => {
                if let Some(current) = sections.last_mut() {
                    current.extend(paragraphs.iter().cloned());
                } else {
                    return None;
                }
            }
            RichBlock::DisplayMath { paragraph } => {
                if let Some(current) = sections.last_mut() {
                    current.push(paragraph.clone());
                } else {
                    return None;
                }
            }
            RichBlock::Code { .. } | RichBlock::Table(_) | RichBlock::Picture { .. } | RichBlock::Chart(_) => {
                return None;
            }
        }
    }
    if (2..=5).contains(&sections.len()) && sections.iter().all(|s| s.len() >= 2) {
        Some(sections)
    } else {
        None
    }
}

fn section_heading_text(section: &[Paragraph]) -> String {
    section
        .first()
        .map(Paragraph::text)
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// Returns true when a heading looks like a KPI metric (e.g. `98.4%`, `+42%`,
/// `2.6x`, `1,200件`, `$5M`, `0ms`, `10枚`).
fn looks_like_kpi_heading(heading: &str) -> bool {
    let trimmed = heading.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 14 {
        return false;
    }
    let digits = trimmed.chars().filter(char::is_ascii_digit).count();
    let total = trimmed.chars().count();
    if digits == 0 {
        return false;
    }
    // Reject numbered list-like headings such as "1. Intro" or "Step 1"
    if trimmed.contains(". ") || trimmed.to_ascii_lowercase().starts_with("step ")
        || trimmed.to_ascii_lowercase().starts_with("phase ")
    {
        return false;
    }
    let starts_metric = trimmed.starts_with("最大")
        || trimmed.chars().next().is_some_and(|c| {
            c.is_ascii_digit() || matches!(c, '+' | '-' | '$' | '¥' | '€' | '約' | '<' | '>')
        });
    starts_metric && (digits * 3 >= total || (total <= 6 && digits * 4 >= total))
}

fn looks_like_kpi_sections(sections: &[Vec<Paragraph>]) -> bool {
    (2..=4).contains(&sections.len())
        && sections
            .iter()
            .all(|s| looks_like_kpi_heading(&section_heading_text(s)))
}

fn looks_like_timeline_sections(sections: &[Vec<Paragraph>]) -> bool {
    if !(3..=5).contains(&sections.len()) {
        return false;
    }
    let is_step_heading = |h: &str| {
        let low = h.trim().to_ascii_lowercase();
        low.starts_with("step ")
            || low.starts_with("phase ")
            || low.starts_with("stage ")
            || low.starts_with("q1")
            || low.starts_with("q2")
            || low.starts_with("q3")
            || low.starts_with("q4")
            || h.trim().starts_with("ステップ")
            || h.trim().starts_with("フェーズ")
            || h.trim().starts_with(['①', '②', '③', '④', '⑤'])
    };
    sections.iter().all(|s| is_step_heading(&section_heading_text(s)))
}

fn looks_like_compare_pair(sections: &[Vec<Paragraph>]) -> bool {
    if sections.len() != 2 {
        return false;
    }
    let left = section_heading_text(&sections[0]).to_ascii_lowercase();
    let right = section_heading_text(&sections[1]).to_ascii_lowercase();
    let pairs = [
        ("before", "after"),
        ("old", "new"),
        ("problem", "solution"),
        ("pros", "cons"),
        ("従来", "強化"),
        ("従来", "新"),
        ("従来", "自動"),
        ("課題", "解決"),
        ("現状", "理想"),
        ("現状", "目標"),
        ("問題", "対策"),
        ("メリット", "デメリット"),
    ];
    pairs
        .iter()
        .any(|(a, b)| (left.contains(a) && right.contains(b)) || (left.contains(b) && right.contains(a)))
}

fn looks_like_swot_matrix(sections: &[Vec<Paragraph>]) -> bool {
    if sections.len() != 4 {
        return false;
    }
    let headings: Vec<String> = sections
        .iter()
        .map(|s| section_heading_text(s).to_ascii_lowercase())
        .collect();
    let has = |kws: &[&str]| headings.iter().any(|h| kws.iter().any(|k| h.contains(k)));
    let en_swot = has(&["strength"]) && has(&["weakness"]) && has(&["opportunit"]) && has(&["threat"]);
    let ja_swot = has(&["強み"]) && has(&["弱み"]) && has(&["機会"]) && has(&["脅威"]);
    en_swot || ja_swot
}

fn build_arrow_line(
    x1: Emu,
    y: Emu,
    x2: Emu,
    color: Rgb,
    width: Emu,
    id: ShapeId,
) -> Shape {
    let mut stroke = solid_stroke(color, width);
    stroke.tail = LineEnd::Triangle(ibis_doc_model::EndSize { width: 1, length: 1 });
    let frame = EmuRect::new(x1, y, (x2 - x1).max(40_000), 1);
    Shape::new(id, frame, ShapeKind::Line(stroke))
}

fn build_kpi_card_shapes(
    frame: EmuRect,
    mut paragraphs: Vec<Paragraph>,
    palette: &SlidePalette,
    accent_color: Rgb,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Vec<Shape> {
    if let Some(metric) = paragraphs.first_mut() {
        metric.align = Some(TextAlign::Center);
        metric.space_before = 200;
        metric.space_after = 500;
        for r in &mut metric.runs {
            r.style.font_size = Some(4600);
            r.style.bold = Some(true);
            r.style.color = Some(accent_color);
        }
    }
    for body_p in paragraphs.iter_mut().skip(1) {
        body_p.align = Some(TextAlign::Center);
        body_p.bullet = None;
        body_p.margin_left = 0;
        body_p.indent = 0;
        body_p.space_after = 300;
        for r in &mut body_p.runs {
            if r.style.bold != Some(true) {
                r.style.color = Some(palette.muted);
            }
        }
    }
    let insets = Insets {
        left: 160_000,
        right: 160_000,
        top: 220_000,
        bottom: 180_000,
    };
    autofit_paragraphs(&mut paragraphs, frame.width, frame.height, insets, 1200);

    let mut card = AutoShape::new(
        Geometry::RoundRect { radius: 10_000 },
        Fill::Solid(Color::opaque(palette.surface_subtle)),
        Some(solid_stroke(palette.card_border, 9_525)),
    );
    card.shadow = Some(subtle_card_shadow(palette.is_dark));
    card.text = Some(make_text_body(paragraphs, VerticalAnchor::Middle, insets));

    let accent_bar = AutoShape::new(
        Geometry::Rect,
        Fill::Solid(Color::opaque(accent_color)),
        None,
    );
    let bar_frame = EmuRect::new(
        frame.x + 160_000,
        frame.y + 42_000,
        (frame.width - 320_000).max(100_000),
        56_000,
    );
    vec![
        Shape::new(fresh_shape_id(), frame, ShapeKind::Auto(card)),
        Shape::new(fresh_shape_id(), bar_frame, ShapeKind::Auto(accent_bar)),
    ]
}

fn layout_timeline_sections(
    sections: Vec<Vec<Paragraph>>,
    content_rect: EmuRect,
    slide_size: EmuSize,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Vec<Shape> {
    let n = sections.len() as i64;
    let gap = scale_x(200_000, slide_size);
    let col_w = (content_rect.width - gap * (n - 1)) / n;
    let badge_d = scale_y(540_000, slide_size).min(col_w / 2);
    let badge_y = content_rect.y + scale_y(60_000, slide_size);
    let card_y = badge_y + badge_d + scale_y(200_000, slide_size);
    let card_h = (content_rect.y + content_rect.height - card_y).max(1_000_000);

    let mut shapes = Vec::new();
    let accents = [palette.primary, palette.secondary, palette.primary, palette.secondary, palette.primary];

    for (i, paras) in sections.into_iter().enumerate() {
        let col_x = content_rect.x + i as i64 * (col_w + gap);
        let badge_x = col_x + (col_w - badge_d) / 2;
        let accent = accents[i % accents.len()];

        // Connector arrow to next step badge
        if (i as i64) + 1 < n {
            let next_col_x = content_rect.x + (i as i64 + 1) * (col_w + gap);
            let next_badge_x = next_col_x + (col_w - badge_d) / 2;
            let line_x1 = badge_x + badge_d + 40_000;
            let line_x2 = next_badge_x - 40_000;
            if line_x2 > line_x1 + 30_000 {
                shapes.push(build_arrow_line(
                    line_x1,
                    badge_y + badge_d / 2,
                    line_x2,
                    palette.muted,
                    19_050, // 1.5 pt
                    fresh_shape_id(),
                ));
            }
        }

        // Circular step badge
        let mut badge = AutoShape::new(
            Geometry::Ellipse,
            Fill::Solid(Color::opaque(accent)),
            None,
        );
        badge.text = Some(TextBody {
            paragraphs: vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: format!("{}", i + 1),
                    style: RunStyle {
                        font_size: Some(2000),
                        bold: Some(true),
                        color: Some(Rgb::WHITE),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }],
            anchor: VerticalAnchor::Middle,
            insets: Insets { left: 0, right: 0, top: 0, bottom: 0 },
            ..TextBody::default()
        });
        shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(badge_x, badge_y, badge_d, badge_d),
            ShapeKind::Auto(badge),
        ));

        // Step card below badge
        let card_rect = EmuRect::new(col_x, card_y, col_w, card_h);
        shapes.extend(build_card_shapes(
            card_rect,
            paras,
            palette,
            true,
            accent,
            fresh_shape_id,
        ));
    }
    shapes
}

fn layout_compare_sections(
    sections: Vec<Vec<Paragraph>>,
    content_rect: EmuRect,
    slide_size: EmuSize,
    palette: &SlidePalette,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Vec<Shape> {
    let arrow_gap = scale_x(520_000, slide_size);
    let col_w = (content_rect.width - arrow_gap) / 2;
    let left_rect = EmuRect::new(content_rect.x, content_rect.y, col_w, content_rect.height);
    let right_rect = EmuRect::new(
        content_rect.x + col_w + arrow_gap,
        content_rect.y,
        col_w,
        content_rect.height,
    );

    let left_accent = if palette.is_dark { Rgb(0xF59E0B) } else { Rgb(0xD97706) };
    let right_accent = palette.primary;

    let mut iter = sections.into_iter();
    let left_paras = iter.next().unwrap_or_default();
    let right_paras = iter.next().unwrap_or_default();

    let mut shapes = Vec::new();
    shapes.extend(build_card_shapes(
        left_rect,
        left_paras,
        palette,
        true,
        left_accent,
        fresh_shape_id,
    ));
    // Center transformation arrow
    let arrow_y = content_rect.y + content_rect.height / 2;
    let pad = arrow_gap / 5;
    shapes.push(build_arrow_line(
        left_rect.x + left_rect.width + pad,
        arrow_y,
        right_rect.x - pad,
        palette.primary,
        28_575, // 2.25 pt
        fresh_shape_id(),
    ));
    shapes.extend(build_card_shapes(
        right_rect,
        right_paras,
        palette,
        true,
        right_accent,
        fresh_shape_id,
    ));
    shapes
}

fn is_short_cover_or_section_body(blocks: &[RichBlock<'_>]) -> bool {
    if blocks.is_empty() {
        return false;
    }
    if blocks.iter().any(|b| !matches!(b, RichBlock::Text(_))) {
        return false;
    }
    let total_paras: usize = blocks
        .iter()
        .map(|b| match b {
            RichBlock::Text(ps) => ps.len(),
            _ => 0,
        })
        .sum();
    let total_chars: usize = blocks
        .iter()
        .flat_map(|b| match b {
            RichBlock::Text(ps) => ps.as_slice(),
            _ => &[],
        })
        .map(|p| p.runs.iter().map(|r| r.text.chars().count()).sum::<usize>())
        .sum();
    total_paras <= 3 && total_chars <= 140
}

fn has_interleaved_visuals(blocks: &[RichBlock<'_>]) -> bool {
    let mut seen_visual = false;
    let mut seen_text_after_visual = false;
    for b in blocks {
        if b.is_visual() {
            if seen_text_after_visual {
                return true;
            }
            seen_visual = true;
        } else if seen_visual {
            seen_text_after_visual = true;
        }
    }
    false
}

fn estimate_rich_block_height(block: &RichBlock<'_>, width: Emu) -> Emu {
    match block {
        RichBlock::Subheading { paragraph, .. } => estimate_paragraph_height(paragraph, width),
        RichBlock::Text(paras) => estimate_paragraphs_height(paras, width, Insets::default()),
        RichBlock::Callout { paragraphs, .. } => {
            estimate_paragraphs_height(
                paragraphs,
                width,
                Insets {
                    left: 200_000,
                    right: 140_000,
                    top: 100_000,
                    bottom: 100_000,
                },
            )
            .max(540_000)
        }
        RichBlock::Quote { paragraphs } => {
            estimate_paragraphs_height(
                paragraphs,
                width,
                Insets {
                    left: 190_000,
                    right: 120_000,
                    top: 80_000,
                    bottom: 80_000,
                },
            )
            .max(460_000)
        }
        RichBlock::Code { language, code } => {
            let lines = code.lines().count().max(1) as i64 + i64::from(language.is_some());
            (lines * 225_000 + 260_000).clamp(520_000, 3_600_000)
        }
        RichBlock::DisplayMath { paragraph } => {
            estimate_paragraph_height(paragraph, width).max(520_000)
        }
        RichBlock::Table(tbl) => ((tbl.rows.len().max(2) as i64) * 440_000).clamp(900_000, 4_200_000),
        RichBlock::Picture { size, .. } => {
            if size.width > 0 && size.height > 0 {
                ((width as f64) * (size.height as f64 / size.width as f64)).round() as Emu
            } else {
                2_400_000
            }
        }
        RichBlock::Chart(_) => 3_200_000,
    }
}

// ============================================================================
// Progressive animations, auto-morph naming, and layout diagnostics
// ============================================================================

fn fade_entrance_animation(shape: ShapeId, paragraph: Option<(u32, u32)>) -> Animation {
    Animation {
        shape,
        class: AnimationClass::Entrance,
        start: AnimationStart::OnClick,
        look: AnimationLook::Fade,
        delay: 0,
        duration: 350,
        preset: (10, 0),
        repeat_count: AnimationRepeat::None,
        auto_reverse: false,
        rewind: false,
        accel: 0,
        decel: 0,
        after_effect: AnimationAfterEffect::Hold,
        trigger: AnimationTrigger::None,
        paragraph,
        chars: None,
        text_unit: None,
        path: Vec::new(),
        chart_element: None,
        chart_build: None,
        dgm_element: None,
        dgm_build: None,
        behaviors: Vec::new(),
        group_pivot: None,
    }
}

pub(super) fn apply_slide_animations(slide: &mut ibis_doc_model::Slide, mode: AnimateMode) {
    match mode {
        AnimateMode::None => {}
        AnimateMode::Bullets => {
            for shape in slide.shapes.iter().skip(1) {
                if let Some(body) = shape.text_body() {
                    let bullet_indices: Vec<u32> = body
                        .paragraphs
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| p.bullet.is_some())
                        .map(|(i, _)| i as u32)
                        .collect();
                    if !bullet_indices.is_empty() {
                        for idx in bullet_indices {
                            slide
                                .animations
                                .push(fade_entrance_animation(shape.id, Some((idx, idx))));
                        }
                    } else if body.paragraphs.len() > 1 {
                        for idx in 0..body.paragraphs.len() as u32 {
                            slide
                                .animations
                                .push(fade_entrance_animation(shape.id, Some((idx, idx))));
                        }
                    }
                }
            }
        }
        AnimateMode::Cards => {
            for shape in slide.shapes.iter().skip(1) {
                let is_card = matches!(
                    &shape.kind,
                    ShapeKind::Auto(auto)
                        if matches!(auto.geometry, Geometry::RoundRect { .. }) && auto.text.is_some()
                );
                if is_card {
                    slide.animations.push(fade_entrance_animation(shape.id, None));
                }
            }
        }
        AnimateMode::Fade => {
            for shape in slide.shapes.iter().skip(1) {
                let is_decor = matches!(
                    &shape.kind,
                    ShapeKind::Auto(auto) if auto.text.is_none()
                );
                if !is_decor {
                    slide.animations.push(fade_entrance_animation(shape.id, None));
                }
            }
        }
    }
}

/// Assign deterministic `!!ibis-...` Morph shape names on `slides[idx]` and
/// `slides[idx - 1]` when `slides[idx]` uses a `"morph"` transition.
pub(super) fn assign_auto_morph_names(slides: &mut [ibis_doc_model::Slide], idx: usize) {
    let is_morph = slides
        .get(idx)
        .and_then(|s| s.transition.as_ref())
        .is_some_and(|t| t.effect == "morph");
    if !is_morph || idx == 0 {
        return;
    }
    let tag_slide = |slide: &mut ibis_doc_model::Slide| {
        let has_explicit_morph = |names: &HashMap<ShapeId, String>, id: ShapeId| {
            names.get(&id).is_some_and(|n| n.starts_with("!!"))
        };
        if let Some(first) = slide.shapes.first()
            && !has_explicit_morph(&slide.shape_names, first.id)
        {
            slide.shape_names.insert(first.id, "!!ibis-title".to_string());
        }
        let mut card_i = 0usize;
        let mut visual_i = 0usize;
        for shape in slide.shapes.iter().skip(1) {
            if has_explicit_morph(&slide.shape_names, shape.id) {
                continue;
            }
            match &shape.kind {
                ShapeKind::Auto(auto)
                    if matches!(auto.geometry, Geometry::RoundRect { .. }) && auto.text.is_some() =>
                {
                    slide
                        .shape_names
                        .insert(shape.id, format!("!!ibis-card-{card_i}"));
                    card_i += 1;
                }
                ShapeKind::Picture(_) | ShapeKind::Chart(_) | ShapeKind::Table(_) => {
                    slide
                        .shape_names
                        .insert(shape.id, format!("!!ibis-visual-{visual_i}"));
                    visual_i += 1;
                }
                _ => {}
            }
        }
    };
    tag_slide(&mut slides[idx - 1]);
    tag_slide(&mut slides[idx]);
}

/// Structured layout quality diagnostic for AI / Split-view feedback.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub struct SlideLayoutDiagnostic {
    pub slide_index: usize,
    pub kind: &'static str,
    pub message: String,
}

/// Inspect a laid-out slide (assuming widescreen 16:9) and report density,
/// readability, or geometric layout issues.
#[allow(dead_code)]
pub fn diagnose_slide_layout(slide: &ibis_doc_model::Slide, slide_index: usize) -> Vec<SlideLayoutDiagnostic> {
    diagnose_slide_layout_with_size(slide, slide_index, EmuSize::WIDESCREEN)
}

/// Inspect a laid-out slide against `slide_size` and report density, readability,
/// out-of-bounds, overlapping shape, or text overflow issues for AI feedback loops.
pub fn diagnose_slide_layout_with_size(
    slide: &ibis_doc_model::Slide,
    slide_index: usize,
    slide_size: EmuSize,
) -> Vec<SlideLayoutDiagnostic> {
    let mut diags = Vec::new();
    let mut total_chars = 0usize;
    let mut min_body_hp = u32::MAX;
    let tolerance: i64 = 40_000; // ~3 pt
    let mut content_boxes: Vec<(usize, EmuRect, bool)> = Vec::new();

    for (s_idx, shape) in slide.shapes.iter().enumerate() {
        let f = shape.frame;
        let is_full_bleed = f.width >= slide_size.width * 95 / 100
            && f.height >= slide_size.height * 95 / 100;
        let is_decorative_bar = matches!(shape.kind, ShapeKind::Auto(ref a) if a.text.is_none())
            && (f.width <= 90_000 || f.height <= 90_000);
        let is_scrim_or_backdrop = matches!(shape.kind, ShapeKind::Auto(ref a) if a.text.is_none());
        let is_empty_placeholder = shape.text_body().is_some_and(|b| {
            b.paragraphs.iter().all(|p| p.runs.iter().all(|r| r.text.trim().is_empty()))
        });

        if s_idx > 0 {
            if let Some(body) = shape.text_body() {
                let mut shape_chars = 0usize;
                for p in &body.paragraphs {
                    for r in &p.runs {
                        let c = r.text.chars().count();
                        total_chars += c;
                        shape_chars += c;
                        if let Some(sz) = r.style.font_size
                            && sz < min_body_hp
                        {
                            min_body_hp = sz;
                        }
                    }
                }
                if shape_chars > 0 && f.width > 200_000 && f.height > 200_000 {
                    let est_h = estimate_paragraphs_height(&body.paragraphs, f.width, body.insets);
                    if est_h > f.height * 118 / 100 {
                        diags.push(SlideLayoutDiagnostic {
                            slide_index,
                            kind: "text_overflow",
                            message: format!(
                                "Slide {} shape #{} text may overflow its frame (estimated {}pt > {}pt).",
                                slide_index + 1,
                                s_idx + 1,
                                est_h / 12_700,
                                f.height / 12_700,
                            ),
                        });
                    }
                }
            }
            if let ShapeKind::Table(tbl) = &shape.kind
                && (tbl.rows.len() > 9 || tbl.columns.len() > 7)
            {
                diags.push(SlideLayoutDiagnostic {
                    slide_index,
                    kind: "dense_table",
                    message: format!(
                        "Slide {} has a dense table ({}x{}); consider summarizing or splitting.",
                        slide_index + 1,
                        tbl.rows.len(),
                        tbl.columns.len()
                    ),
                });
            }
        }

        if !is_full_bleed && !is_decorative_bar && !is_empty_placeholder && f.width > 0 && f.height > 0 {
            if f.x < -tolerance
                || f.y < -tolerance
                || f.x + f.width > slide_size.width + tolerance
                || f.y + f.height > slide_size.height + tolerance
            {
                diags.push(SlideLayoutDiagnostic {
                    slide_index,
                    kind: "out_of_bounds",
                    message: format!(
                        "Slide {} shape #{} extends outside slide bounds ({}x{}).",
                        slide_index + 1,
                        s_idx + 1,
                        slide_size.width / 12_700,
                        slide_size.height / 12_700,
                    ),
                });
            }
            if !is_scrim_or_backdrop {
                let is_split_bg_pic = matches!(shape.kind, ShapeKind::Picture(_))
                    && f.height >= slide_size.height * 95 / 100;
                content_boxes.push((s_idx, f, is_split_bg_pic));
            }
        }
    }

    // Check pairwise bounding-box overlap among content shapes
    let mut reported_overlap = false;
    for i in 0..content_boxes.len() {
        if reported_overlap {
            break;
        }
        let (idx_a, a, bg_a) = content_boxes[i];
        for &(idx_b, b, bg_b) in &content_boxes[(i + 1)..] {
            if bg_a && bg_b {
                continue;
            }
            let ix0 = a.x.max(b.x);
            let iy0 = a.y.max(b.y);
            let ix1 = (a.x + a.width).min(b.x + b.width);
            let iy1 = (a.y + a.height).min(b.y + b.height);
            if ix1 <= ix0 || iy1 <= iy0 {
                continue;
            }
            let inter_area = (ix1 - ix0) as i128 * (iy1 - iy0) as i128;
            let area_a = (a.width as i128) * (a.height as i128);
            let area_b = (b.width as i128) * (b.height as i128);
            let min_area = area_a.min(area_b).max(1);
            // Ignore deliberate nesting (e.g. badge/icon inside a larger card)
            let a_inside_b = a.x >= b.x - tolerance
                && a.y >= b.y - tolerance
                && a.x + a.width <= b.x + b.width + tolerance
                && a.y + a.height <= b.y + b.height + tolerance;
            let b_inside_a = b.x >= a.x - tolerance
                && b.y >= a.y - tolerance
                && b.x + b.width <= a.x + a.width + tolerance
                && b.y + b.height <= a.y + a.height + tolerance;
            if !a_inside_b && !b_inside_a && inter_area * 100 > min_area * 18 {
                diags.push(SlideLayoutDiagnostic {
                    slide_index,
                    kind: "shape_overlap",
                    message: format!(
                        "Slide {} shapes #{} and #{} overlap significantly; consider simplifying or splitting.",
                        slide_index + 1,
                        idx_a + 1,
                        idx_b + 1,
                    ),
                });
                reported_overlap = true;
                break;
            }
        }
    }

    if min_body_hp < 1200 {
        diags.push(SlideLayoutDiagnostic {
            slide_index,
            kind: "font_shrunk",
            message: format!(
                "Slide {} shrank body text to {:.1}pt to avoid overflow; consider splitting content.",
                slide_index + 1,
                f64::from(min_body_hp) / 100.0
            ),
        });
    }
    if total_chars > 420 {
        diags.push(SlideLayoutDiagnostic {
            slide_index,
            kind: "high_text_density",
            message: format!(
                "Slide {} has {} characters; concise slides under ~300 characters read better.",
                slide_index + 1,
                total_chars
            ),
        });
    }
    diags
}

// ============================================================================
// Main auto-layout entry point
// ============================================================================

pub(super) struct AutoLayoutContext<'a> {
    pub slide_index: usize,
    pub slide_id: SlideId,
    pub slide_size: EmuSize,
    pub slide_title: Option<String>,
    pub layout_hint: LayoutHint,
    pub density_sheet: bool,
    pub animate_mode: AnimateMode,
    pub chart_hint: Option<&'a str>,
    pub palette: &'a SlidePalette,
    pub ds_theme: Option<&'a DesignSystemTheme>,
    pub pres_profile: &'a PresentationTemplateProfile,
    pub sidebar: Option<&'a str>,
    pub kicker: Option<&'a str>,
    pub organization: Option<&'a str>,
    pub cover_presenter: Option<&'a str>,
    pub cover_date: Option<&'a str>,
    pub cover_event: Option<&'a str>,
    pub has_classification_badge: bool,
    pub explicit_bg: Option<Rgb>,
    pub explicit_text: Option<Rgb>,
    pub has_explicit_theme: bool,
    pub has_header: bool,
    pub has_footer: bool,
    pub icon_pack_dirs: &'a [std::path::PathBuf],
    pub in_memory_icons: Option<&'a std::collections::BTreeMap<String, Vec<u8>>>,
    pub base_dir: Option<&'a std::path::Path>,
}

fn is_sheet_mode(ctx: &AutoLayoutContext<'_>, blocks: &[RichBlock<'_>]) -> bool {
    ctx.density_sheet
        || blocks.iter().any(|b| match b {
            RichBlock::Code { language, .. } => matches!(
                super::tech_slides::parse_code_fence_meta(language.as_deref())
                    .lang
                    .as_str(),
                "sheet" | "overview-sheet" | "policy-sheet"
            ),
            _ => false,
        })
}

/// Returns true if the slide will be rendered as a Cover or Section divider
/// (used to suppress deck-wide header/footer/page chrome on title slides).
pub(super) fn is_cover_or_section_slide(ctx: &AutoLayoutContext<'_>, blocks: &[RichBlock<'_>]) -> bool {
    if is_sheet_mode(ctx, blocks) {
        return false;
    }
    let has_split_bg = blocks.iter().any(|b| {
        matches!(
            b,
            RichBlock::Picture { alt_text, .. }
                if matches!(parse_bg_directive(alt_text), Some(BgKind::SplitLeft(_) | BgKind::SplitRight(_)))
        )
    });
    if has_split_bg {
        return false;
    }
    let non_bg_blocks: Vec<&RichBlock<'_>> = blocks
        .iter()
        .filter(|b| !matches!(b, RichBlock::Picture { alt_text, .. } if parse_bg_directive(alt_text).is_some()))
        .collect();
    let is_title_only = non_bg_blocks.is_empty();
    let is_short = non_bg_blocks.len() <= 2
        && non_bg_blocks.iter().all(|b| matches!(b, RichBlock::Text(_) | RichBlock::Subheading { .. } | RichBlock::Quote { .. }))
        && non_bg_blocks
            .iter()
            .filter_map(|b| match b {
                RichBlock::Text(ps) | RichBlock::Quote { paragraphs: ps } => Some(ps.len()),
                RichBlock::Subheading { .. } => Some(1),
                _ => None,
            })
            .sum::<usize>()
            <= 3;
    matches!(
        ctx.layout_hint,
        LayoutHint::Cover | LayoutHint::Section | LayoutHint::Center | LayoutHint::Backcover
    ) || (ctx.layout_hint == LayoutHint::Auto && ctx.slide_title.is_some() && (is_title_only || is_short))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BgKind {
    Full,
    SplitLeft(i64),
    SplitRight(i64),
}

fn parse_bg_directive(alt_text: &AltText) -> Option<BgKind> {
    let raw = if !alt_text.description.is_empty() {
        alt_text.description.as_str()
    } else {
        alt_text.title.as_str()
    };
    let mut tokens = raw.split_whitespace();
    if !tokens.next()?.eq_ignore_ascii_case("bg") {
        return None;
    }
    let mut kind = BgKind::Full;
    for tok in tokens {
        let low = tok.to_ascii_lowercase();
        if low == "left" {
            kind = BgKind::SplitLeft(45);
        } else if let Some(rest) = low.strip_prefix("left:") {
            let pct = rest.trim_end_matches('%').parse::<i64>().unwrap_or(45).clamp(25, 65);
            kind = BgKind::SplitLeft(pct);
        } else if low == "right" {
            kind = BgKind::SplitRight(45);
        } else if let Some(rest) = low.strip_prefix("right:") {
            let pct = rest.trim_end_matches('%').parse::<i64>().unwrap_or(45).clamp(25, 65);
            kind = BgKind::SplitRight(pct);
        }
    }
    Some(kind)
}

pub(super) fn make_picture_shape(
    id: ShapeId,
    frame: EmuRect,
    media: MediaId,
    alt_text: &AltText,
) -> Shape {
    Shape {
        id,
        frame,
        rotation: 0,
        flip_h: false,
        flip_v: false,
        kind: ShapeKind::Picture(Picture {
            media,
            crop: ibis_doc_model::Crop::default(),
            stroke: None,
            corner: 0,
            duotone: None,
            clear: None,
            luminance: None,
            clip: None,
            shadow: None,
            reflection: None,
            soft_edge: None,
            alt_text: alt_text.clone(),
            decorative: false,
            name: format!("Picture {}", id.0),
            geometry: None,
            effects: ibis_doc_model::BlipEffects::default(),
            tile: None,
            fill_rect: None,
            artistic_effect: None,
        }),
        floating: None,
    }
}

/// Fit `size` inside `rect`, allowing vector SVGs to scale up cleanly up to `max_scale`.
pub(super) fn fit_picture_in_rect(size: EmuSize, rect: EmuRect, max_scale: f64) -> EmuRect {
    let w = size.width.max(1) as f64;
    let h = size.height.max(1) as f64;
    let rw = rect.width.max(1) as f64;
    let rh = rect.height.max(1) as f64;
    let scale = (rw / w).min(rh / h).min(max_scale);
    let fw = (w * scale).round() as i64;
    let fh = (h * scale).round() as i64;
    EmuRect::new(
        rect.x + (rect.width - fw) / 2,
        rect.y + (rect.height - fh) / 2,
        fw.max(1),
        fh.max(1),
    )
}

#[inline(never)]
fn apply_sidebar_and_chrome(
    ctx: &AutoLayoutContext<'_>,
    is_split_bg: bool,
    sheet_mode: bool,
    slide: &mut ibis_doc_model::Slide,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let slide_size = ctx.slide_size;
    let palette = ctx.palette;
    if let Some(sidebar_text) = ctx.sidebar.filter(|_| !is_split_bg) {
        let sb_rect = EmuRect::new(0, 0, sidebar_width(slide_size), slide_size.height);
        let sb_insets = Insets {
            left: 140_000,
            right: 120_000,
            top: 320_000,
            bottom: 320_000,
        };
        let mut sb_paras: Vec<Paragraph> = sidebar_text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|line| Paragraph {
                space_after: 80,
                runs: vec![Run {
                    text: line.trim().to_string(),
                    style: RunStyle {
                        font_size: Some(1750),
                        bold: Some(true),
                        font: palette.heading_font.clone(),
                        color: Some(Rgb::WHITE),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            })
            .collect();
        if sb_paras.is_empty() {
            sb_paras.push(Paragraph::default());
        }
        autofit_paragraphs(&mut sb_paras, sb_rect.width, sb_rect.height, sb_insets, 1050);
        let mut sb_shape = AutoShape::new(
            Geometry::Rect,
            Fill::Solid(Color::opaque(palette.primary)),
            None,
        );
        sb_shape.text = Some(make_text_body(sb_paras, VerticalAnchor::Top, sb_insets));
        slide.shapes.push(Shape::new(
            fresh_shape_id(),
            sb_rect,
            ShapeKind::Auto(sb_shape),
        ));
    } else if ctx.pres_profile.content_chrome == SlideContentChrome::DadsEditorial
        && !palette.is_dark
        && !is_split_bg
        && !sheet_mode
    {
        slide.shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(0, 0, scale_x(55_000, slide_size), slide_size.height),
            ShapeKind::Auto(AutoShape::new(
                Geometry::Rect,
                Fill::Solid(Color::opaque(palette.primary)),
                None,
            )),
        ));
        slide.shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(0, 0, scale_x(480_000, slide_size), scale_y(120_000, slide_size)),
            ShapeKind::Auto(AutoShape::new(
                Geometry::Rect,
                Fill::Solid(Color::opaque(palette.primary)),
                None,
            )),
        ));
    }

    if let Some(org_text) = ctx.organization
        && !ctx.has_classification_badge
        && !sheet_mode
    {
        let org_w = scale_x(2_400_000, slide_size);
        let org_x = slide_size.width - scale_x(MARGIN_X, slide_size) - org_w;
        let org_rect = EmuRect::new(
            org_x,
            scale_y(55_000, slide_size),
            org_w,
            scale_y(260_000, slide_size),
        );
        slide.shapes.push(Shape::new(
            fresh_shape_id(),
            org_rect,
            ShapeKind::TextBox(make_text_body(
                vec![Paragraph {
                    align: Some(TextAlign::Right),
                    runs: vec![Run {
                        text: org_text.to_string(),
                        style: RunStyle {
                            font_size: Some(1050),
                            bold: Some(true),
                            font: palette.body_font.clone(),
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
    }
}

#[inline(never)]
fn extract_lead_summary_bar(
    ctx: &AutoLayoutContext<'_>,
    has_sidebar: bool,
    blocks: &mut Vec<RichBlock<'_>>,
    content_rect: &mut EmuRect,
    slide: &mut ibis_doc_model::Slide,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let palette = ctx.palette;
    let slide_size = ctx.slide_size;
    if blocks.len() >= 2
        && (has_sidebar || ctx.pres_profile.content_chrome == SlideContentChrome::DadsEditorial)
        && matches!(&blocks[0], RichBlock::Quote { paragraphs } if is_lead_summary_quote(paragraphs))
        && let RichBlock::Quote { mut paragraphs } = blocks.remove(0)
    {
        let lead_insets = Insets {
            left: 60_000,
            right: 60_000,
            top: 30_000,
            bottom: 30_000,
        };
        let bar_w: Emu = 45_000;
        let text_x = content_rect.x + bar_w + 80_000;
        let text_w = (content_rect.width - bar_w - 80_000).max(1_000_000);
        for p in &mut paragraphs {
            p.space_before = 0;
            p.space_after = 60;
            for r in &mut p.runs {
                r.style.italic = None;
                r.style.color = Some(palette.text);
                r.style.font_size = Some(1200);
            }
        }
        let est_h = estimate_paragraphs_height(&paragraphs, text_w, lead_insets);
        let summary_h = est_h.clamp(460_000, 860_000).min(content_rect.height / 3);
        autofit_paragraphs(&mut paragraphs, text_w, summary_h, lead_insets, 950);
        slide.shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(content_rect.x, content_rect.y, bar_w, summary_h),
            ShapeKind::Auto(AutoShape::new(
                Geometry::Rect,
                Fill::Solid(Color::opaque(palette.primary)),
                None,
            )),
        ));
        slide.shapes.push(Shape::new(
            fresh_shape_id(),
            EmuRect::new(text_x, content_rect.y, text_w, summary_h),
            ShapeKind::TextBox(make_text_body(paragraphs, VerticalAnchor::Middle, lead_insets)),
        ));
        let advance = summary_h + scale_y(110_000, slide_size);
        content_rect.y += advance;
        content_rect.height = (content_rect.height - advance).max(1_000_000);
    }
}

/// Lay out a non-positioned slide using the full-stack automatic layout engine.
#[inline(never)]
pub(super) fn layout_auto_slide(
    ctx: &AutoLayoutContext<'_>,
    mut blocks: Vec<RichBlock<'_>>,
    presentation: &mut Presentation,
    source: &mut Source,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Result<(), crate::Error> {
    let idx = ctx.slide_index;
    let slide_size = ctx.slide_size;
    let palette = ctx.palette;

    // 0. Extract optional Marp-style background / split background image (`![bg ...](...)`)
    let mut bg_image: Option<(BgKind, MediaId, EmuSize, AltText)> = None;
    if let Some(pos) = blocks.iter().position(|b| {
        matches!(b, RichBlock::Picture { alt_text, .. } if parse_bg_directive(alt_text).is_some())
    }) {
        if let RichBlock::Picture { media, size, alt_text } = blocks.remove(pos)
            && let Some(kind) = parse_bg_directive(alt_text)
        {
            bg_image = Some((kind, media, size, alt_text.clone()));
        }
    }

    // 0b. Convert Markdown tables to native editable charts when `<!-- _chart: ... -->` is set.
    if let Some(chart_spec) = ctx.chart_hint {
        for block in &mut blocks {
            if let RichBlock::Table(tbl) = block
                && let Some(chart) = flow_table_to_chart(tbl, chart_spec)
            {
                *block = RichBlock::Chart(Cow::Owned(chart));
            }
        }
    }

    // 1. Cover / Section / Backcover handling (skipped when split-background or sheet mode is active)
    let sheet_mode = is_sheet_mode(ctx, &blocks);
    let is_split_bg = matches!(bg_image, Some((BgKind::SplitLeft(_) | BgKind::SplitRight(_), ..)));
    if !is_split_bg && !sheet_mode && ctx.layout_hint == LayoutHint::Backcover {
        layout_backcover(ctx, blocks, presentation, fresh_shape_id);
        if let Some((BgKind::Full, media, _size, alt_text)) = bg_image {
            apply_full_bg_with_scrim(
                &mut presentation.slides[idx],
                slide_size,
                media,
                &alt_text,
                fresh_shape_id,
            );
        }
        apply_slide_animations(&mut presentation.slides[idx], ctx.animate_mode);
        return Ok(());
    }
    let is_title_only = blocks.is_empty();
    let is_cover = !is_split_bg
        && !sheet_mode
        && (ctx.layout_hint == LayoutHint::Cover
            || (ctx.layout_hint == LayoutHint::Auto
                && idx == 0
                && ctx.slide_title.is_some()
                && (is_title_only || is_short_cover_or_section_body(&blocks))));
    let is_section = !is_split_bg
        && !sheet_mode
        && !is_cover
        && (ctx.layout_hint == LayoutHint::Section
            || ctx.layout_hint == LayoutHint::Center
            || (ctx.layout_hint == LayoutHint::Auto
                && idx > 0
                && ctx.slide_title.is_some()
                && (is_title_only || is_short_cover_or_section_body(&blocks))));

    if is_cover || is_section {
        layout_cover_or_section(ctx, blocks, is_cover, presentation, fresh_shape_id);
        if let Some((BgKind::Full, media, _size, alt_text)) = bg_image {
            apply_full_bg_with_scrim(
                &mut presentation.slides[idx],
                slide_size,
                media,
                &alt_text,
                fresh_shape_id,
            );
        }
        apply_slide_animations(&mut presentation.slides[idx], ctx.animate_mode);
        return Ok(());
    }

    // 2. Compute horizontal bounds (narrowed when split background or left sidebar is active)
    let top_offset = if ctx.has_header {
        if sheet_mode { 140_000 } else { 180_000 }
    } else {
        0
    };
    let bottom_margin = if sheet_mode {
        if ctx.has_footer { 460_000 } else { 420_000 }
    } else if ctx.has_footer {
        620_000
    } else {
        CONTENT_BOTTOM_MARGIN
    };
    let kicker_offset = if ctx.kicker.is_some() && ctx.slide_title.is_some() && !sheet_mode {
        250_000
    } else {
        0
    };
    let content_y = if sheet_mode {
        if ctx.slide_title.is_some() {
            600_000 + top_offset
        } else {
            240_000 + top_offset
        }
    } else if ctx.slide_title.is_some() {
        CONTENT_TOP + top_offset + kicker_offset
    } else {
        480_000 + top_offset
    };
    let active_margin_x = if sheet_mode { 240_000 } else { MARGIN_X };
    let has_sidebar = ctx.sidebar.is_some() && !is_split_bg;

    let (area_x, area_w, split_bg_shape) = match &bg_image {
        Some((BgKind::SplitLeft(pct), media, size, alt_text)) => {
            let bg_w = slide_size.width * *pct / 100;
            let bg_rect = EmuRect::new(0, 0, bg_w, slide_size.height);
            let is_svg = presentation.media(*media).is_some_and(|m| m.format == ibis_doc_model::MediaFormat::Svg);
            let frame = if is_svg {
                fit_picture_in_rect(*size, bg_rect, 2.2)
            } else {
                bg_rect
            };
            let pad = scale_x(420_000, slide_size);
            let margin_r = scale_x(active_margin_x, slide_size);
            (
                bg_w + pad,
                (slide_size.width - bg_w - pad - margin_r).max(2_000_000),
                Some(make_picture_shape(fresh_shape_id(), frame, *media, alt_text)),
            )
        }
        Some((BgKind::SplitRight(pct), media, size, alt_text)) => {
            let bg_w = slide_size.width * *pct / 100;
            let bg_rect = EmuRect::new(slide_size.width - bg_w, 0, bg_w, slide_size.height);
            let is_svg = presentation.media(*media).is_some_and(|m| m.format == ibis_doc_model::MediaFormat::Svg);
            let frame = if is_svg {
                fit_picture_in_rect(*size, bg_rect, 2.2)
            } else {
                bg_rect
            };
            let margin_l = scale_x(active_margin_x, slide_size);
            let pad = scale_x(420_000, slide_size);
            (
                margin_l,
                (slide_size.width - bg_w - margin_l - pad).max(2_000_000),
                Some(make_picture_shape(fresh_shape_id(), frame, *media, alt_text)),
            )
        }
        _ if has_sidebar => {
            let left_x = sidebar_content_left_x(slide_size);
            let right_m = scale_x(active_margin_x, slide_size);
            (
                left_x,
                (slide_size.width - left_x - right_m).max(2_000_000),
                None,
            )
        }
        _ => (
            scale_x(active_margin_x, slide_size),
            slide_size.width - scale_x(active_margin_x * 2, slide_size),
            None,
        ),
    };

    let mut content_rect = EmuRect::new(
        area_x,
        scale_y(content_y, slide_size),
        area_w,
        scale_y((STANDARD_H - content_y - bottom_margin).max(1_200_000), slide_size),
    );

    if let Some(title_text) = &ctx.slide_title {
        let title_frame = EmuRect::new(
            area_x,
            scale_y((if sheet_mode { 140_000 } else { TITLE_Y }) + top_offset, slide_size),
            area_w,
            scale_y(if sheet_mode { 400_000 } else { TITLE_H }, slide_size),
        );
        place_standard_title(
            &mut presentation.slides[idx],
            title_text,
            title_frame,
            if sheet_mode {
                1700
            } else if idx == 0 {
                palette.cover_title_hp
            } else {
                palette.title_hp
            },
            palette,
            ctx.explicit_text,
            ctx.ds_theme,
        );
        if let Some(kicker_text) = ctx.kicker.filter(|_| !sheet_mode) {
            let kicker_frame = EmuRect::new(
                area_x,
                title_frame.y + title_frame.height + scale_y(10_000, slide_size),
                area_w,
                scale_y(280_000, slide_size),
            );
            presentation.slides[idx].shapes.push(Shape::new(
                fresh_shape_id(),
                kicker_frame,
                ShapeKind::TextBox(make_text_body(
                    vec![Paragraph {
                        runs: vec![Run {
                            text: kicker_text.to_string(),
                            style: RunStyle {
                                font_size: Some(1050),
                                bold: Some(true),
                                font: palette.body_font.clone(),
                                color: Some(palette.muted),
                                ..RunStyle::default()
                            },
                        }],
                        ..Paragraph::default()
                    }],
                    VerticalAnchor::Middle,
                    Insets { left: 0, right: 0, top: 0, bottom: 0 },
                )),
            ));
            let div_frame = EmuRect::new(
                area_x,
                kicker_frame.y + kicker_frame.height + scale_y(15_000, slide_size),
                scale_x(960_000, slide_size).min(area_w / 3),
                scale_y(28_000, slide_size).max(22_000),
            );
            presentation.slides[idx].shapes.push(Shape::new(
                fresh_shape_id(),
                div_frame,
                ShapeKind::Auto(AutoShape::new(
                    Geometry::Rect,
                    Fill::Solid(Color::opaque(palette.primary)),
                    None,
                )),
            ));
        } else {
            // Subtle accent divider bar beneath the content title
            let div_frame = EmuRect::new(
                area_x,
                title_frame.y + title_frame.height + scale_y(30_000, slide_size),
                scale_x(960_000, slide_size).min(area_w / 3),
                scale_y(36_000, slide_size).max(24_000),
            );
            presentation.slides[idx].shapes.push(Shape::new(
                fresh_shape_id(),
                div_frame,
                ShapeKind::Auto(AutoShape::new(
                    Geometry::Rect,
                    Fill::Solid(Color::opaque(palette.primary)),
                    None,
                )),
            ));
        }
    }

    if let Some(bg_sh) = split_bg_shape {
        presentation.slides[idx].shapes.push(bg_sh);
    }

    // Remove unused body placeholder so we manage clean shapes
    let mut body_placeholder = {
        let slide = &mut presentation.slides[idx];
        let ph_pos = slide.shapes.iter().enumerate().skip(1).find_map(|(i, sh)| {
            slide.placeholders.contains_key(&sh.id).then_some(i)
        });
        ph_pos.map(|i| slide.shapes.remove(i))
    };

    // Apply left full-height category sidebar or DADS editorial chrome + top-right org label
    apply_sidebar_and_chrome(
        ctx,
        is_split_bg,
        sheet_mode,
        &mut presentation.slides[idx],
        fresh_shape_id,
    );

    // Full-slide background image + scrim for non-cover slides
    let apply_full_bg = match bg_image {
        Some((BgKind::Full, media, _size, alt_text)) => Some((media, alt_text)),
        _ => None,
    };

    if let Some((media, alt_text)) = apply_full_bg {
        apply_full_bg_with_scrim(
            &mut presentation.slides[idx],
            slide_size,
            media,
            &alt_text,
            fresh_shape_id,
        );
    }

    // Extract optional lead summary bar (`>` quote at blocks[0] followed by more content)
    extract_lead_summary_bar(
        ctx,
        has_sidebar,
        &mut blocks,
        &mut content_rect,
        &mut presentation.slides[idx],
        fresh_shape_id,
    );

    // 3. Vertical Japanese writing mode (`layout: vertical`)
    if ctx.layout_hint == LayoutHint::Vertical {
        let mut all_paras: Vec<Paragraph> = Vec::new();
        for b in blocks {
            match b {
                RichBlock::Subheading { paragraph, .. } => all_paras.push(paragraph),
                RichBlock::Text(ps) | RichBlock::Callout { paragraphs: ps, .. } | RichBlock::Quote { paragraphs: ps } => {
                    all_paras.extend(ps);
                }
                RichBlock::DisplayMath { paragraph } => all_paras.push(paragraph),
                RichBlock::Code { code, .. } => {
                    all_paras.push(Paragraph {
                        runs: vec![Run {
                            text: code,
                            style: RunStyle {
                                font_size: Some(1500),
                                font: Some("Consolas".to_string()),
                                color: Some(palette.code_text),
                                ..RunStyle::default()
                            },
                        }],
                        ..Paragraph::default()
                    });
                }
                _ => {}
            }
        }
        let mut body = make_text_body(all_paras, VerticalAnchor::Top, Insets::default());
        body.vertical = true;
        body.vertical_kind = VerticalKind::EastAsian;
        let shape = take_or_new_textbox(
            &mut body_placeholder,
            content_rect,
            body,
            &mut presentation.slides[idx],
            fresh_shape_id,
        );
        presentation.slides[idx].shapes.push(shape);
        apply_slide_animations(&mut presentation.slides[idx], ctx.animate_mode);
        return Ok(());
    }

    // 4. Phase 2 DADS executive/policy slide layouts (explicit or auto-detected)
    let fallback_blocks = match ctx.layout_hint {
        LayoutHint::PolicyBrief => super::dads_layouts::layout_policy_brief(
            blocks,
            content_rect,
            ctx,
            presentation,
            source,
            fresh_shape_id,
        )?,
        LayoutHint::PointRows => super::dads_layouts::layout_point_rows(
            blocks,
            content_rect,
            ctx,
            presentation,
            source,
            fresh_shape_id,
        )?,
        LayoutHint::Profile => super::dads_layouts::layout_profile(
            blocks,
            content_rect,
            ctx,
            presentation,
            fresh_shape_id,
        )?,
        LayoutHint::Mvv => super::dads_layouts::layout_mvv(
            blocks,
            content_rect,
            ctx,
            presentation,
            fresh_shape_id,
        )?,
        LayoutHint::QuoteCase => super::dads_layouts::layout_quote_case(
            blocks,
            content_rect,
            ctx,
            presentation,
            fresh_shape_id,
        )?,
        LayoutHint::PolicyClauses => super::dads_layouts::layout_policy_clauses(
            blocks,
            content_rect,
            ctx,
            presentation,
            fresh_shape_id,
        )?,
        LayoutHint::KpiCharts => super::dads_layouts::layout_kpi_charts(
            blocks,
            content_rect,
            ctx,
            presentation,
            source,
            fresh_shape_id,
        )?,
        LayoutHint::Auto if super::dads_layouts::looks_like_policy_brief(ctx, &blocks) => {
            super::dads_layouts::layout_policy_brief(
                blocks,
                content_rect,
                ctx,
                presentation,
                source,
                fresh_shape_id,
            )?
        }
        _ => Some(blocks),
    };
    let Some(blocks) = fallback_blocks else {
        apply_slide_animations(&mut presentation.slides[idx], ctx.animate_mode);
        return Ok(());
    };

    // 5. Structured multi-section layouts: KPI / Matrix / Layers / Timeline / Compare / Auto-Cards / Columns
    if matches!(
        ctx.layout_hint,
        LayoutHint::Auto
            | LayoutHint::Cards
            | LayoutHint::Columns
            | LayoutHint::Kpi
            | LayoutHint::Timeline
            | LayoutHint::Compare
            | LayoutHint::Matrix
            | LayoutHint::Layers
            | LayoutHint::Funnel
    ) && let Some(sections) = group_card_sections(&blocks)
    {
        if ctx.layout_hint == LayoutHint::Funnel {
            let n = sections.len() as i64;
            let gap_y = scale_y(BLOCK_GAP * 70 / 100, slide_size);
            let band_h = ((content_rect.height - gap_y * (n - 1)) / n).max(600_000);
            for (i, mut paras) in sections.into_iter().enumerate() {
                let y = content_rect.y + i as i64 * (band_h + gap_y);
                let width_pct = if n <= 1 {
                    100
                } else {
                    100 - (i as i64 * 46) / (n - 1)
                };
                let band_w = (content_rect.width * width_pct / 100).max(content_rect.width * 45 / 100);
                let band_x = content_rect.x + (content_rect.width - band_w) / 2;
                let color_pct = if n <= 1 { 0 } else { (i as u32 * 80) / (n as u32 - 1) };
                let band_fill = blend_rgb(palette.primary, palette.secondary, color_pct);
                for (p_idx, p) in paras.iter_mut().enumerate() {
                    p.align = Some(TextAlign::Center);
                    p.bullet = None;
                    p.space_before = 0;
                    p.space_after = if p_idx == 0 { 80 } else { 40 };
                    for r in &mut p.runs {
                        r.style.color = Some(Rgb::WHITE);
                        if p_idx == 0 {
                            r.style.bold = Some(true);
                            r.style.font_size = Some(r.style.font_size.unwrap_or(1800).min(1900));
                        } else {
                            r.style.font_size = Some(r.style.font_size.unwrap_or(1400).min(1450));
                        }
                    }
                }
                let band_rect = EmuRect::new(band_x, y, band_w, band_h);
                let insets = Insets { left: 160_000, right: 160_000, top: 60_000, bottom: 60_000 };
                autofit_paragraphs(&mut paras, band_rect.width, band_rect.height, insets, 1050);
                let mut band = AutoShape::new(
                    Geometry::RoundRect { radius: 10_000 },
                    Fill::Solid(Color::opaque(band_fill)),
                    None,
                );
                band.shadow = Some(subtle_card_shadow(palette.is_dark));
                band.text = Some(make_text_body(paras, VerticalAnchor::Middle, insets));
                presentation.slides[idx].shapes.push(Shape::new(
                    fresh_shape_id(),
                    band_rect,
                    ShapeKind::Auto(band),
                ));
            }
            apply_slide_animations(&mut presentation.slides[idx], ctx.animate_mode);
            return Ok(());
        }

        if (ctx.layout_hint == LayoutHint::Matrix && sections.len() == 4)
            || (ctx.layout_hint == LayoutHint::Auto && looks_like_swot_matrix(&sections))
        {
            let gap_x = scale_x(COLUMN_GAP, slide_size);
            let gap_y = scale_y(BLOCK_GAP, slide_size);
            let cell_w = (content_rect.width - gap_x) / 2;
            let cell_h = (content_rect.height - gap_y) / 2;
            let accents = [
                palette.primary,
                Rgb(0xD97706),
                palette.secondary,
                Rgb(0xDC2626),
            ];
            for (i, paras) in sections.into_iter().enumerate() {
                let col = (i % 2) as i64;
                let row = (i / 2) as i64;
                let card_rect = EmuRect::new(
                    content_rect.x + col * (cell_w + gap_x),
                    content_rect.y + row * (cell_h + gap_y),
                    cell_w,
                    cell_h,
                );
                let shapes = build_card_shapes(
                    card_rect,
                    paras,
                    palette,
                    true,
                    accents[i % accents.len()],
                    fresh_shape_id,
                );
                presentation.slides[idx].shapes.extend(shapes);
            }
            apply_slide_animations(&mut presentation.slides[idx], ctx.animate_mode);
            return Ok(());
        }

        if ctx.layout_hint == LayoutHint::Layers {
            let n = sections.len() as i64;
            let gap_y = scale_y(BLOCK_GAP * 75 / 100, slide_size);
            let band_h = ((content_rect.height - gap_y * (n - 1)) / n).max(600_000);
            let label_w = (content_rect.width * 26 / 100).clamp(2_200_000, 3_400_000);
            let body_w = (content_rect.width - label_w - 80_000).max(1_000_000);
            for (i, mut paras) in sections.into_iter().enumerate() {
                let y = content_rect.y + i as i64 * (band_h + gap_y);
                let pct = if n <= 1 { 0 } else { (i as u32 * 70) / (n as u32 - 1) };
                let band_accent = blend_rgb(palette.primary, palette.secondary, pct);

                let heading_para = if !paras.is_empty() {
                    let mut h = paras.remove(0);
                    h.align = Some(TextAlign::Center);
                    h.space_before = 0;
                    h.space_after = 0;
                    for r in &mut h.runs {
                        r.style.color = Some(Rgb::WHITE);
                        r.style.bold = Some(true);
                        r.style.font_size = Some(r.style.font_size.unwrap_or(1800).min(1900));
                    }
                    h
                } else {
                    Paragraph::default()
                };

                let label_rect = EmuRect::new(content_rect.x, y, label_w, band_h);
                let mut label_card = AutoShape::new(
                    Geometry::RoundRect { radius: 8_000 },
                    Fill::Solid(Color::opaque(band_accent)),
                    None,
                );
                let mut label_paras = vec![heading_para];
                let label_insets = Insets { left: 100_000, right: 100_000, top: 60_000, bottom: 60_000 };
                autofit_paragraphs(&mut label_paras, label_rect.width, label_rect.height, label_insets, 1100);
                label_card.text = Some(make_text_body(label_paras, VerticalAnchor::Middle, label_insets));
                presentation.slides[idx].shapes.push(Shape::new(
                    fresh_shape_id(),
                    label_rect,
                    ShapeKind::Auto(label_card),
                ));

                let body_rect = EmuRect::new(content_rect.x + label_w + 80_000, y, body_w, band_h);
                let body_insets = Insets { left: 160_000, right: 160_000, top: 70_000, bottom: 70_000 };
                autofit_paragraphs(&mut paras, body_rect.width, body_rect.height, body_insets, 1100);
                let mut body_card = AutoShape::new(
                    Geometry::RoundRect { radius: 8_000 },
                    Fill::Solid(Color::opaque(palette.surface_subtle)),
                    Some(solid_stroke(palette.card_border, 9_525)),
                );
                body_card.text = Some(make_text_body(paras, VerticalAnchor::Middle, body_insets));
                presentation.slides[idx].shapes.push(Shape::new(
                    fresh_shape_id(),
                    body_rect,
                    ShapeKind::Auto(body_card),
                ));
            }
            apply_slide_animations(&mut presentation.slides[idx], ctx.animate_mode);
            return Ok(());
        }

        if ctx.layout_hint == LayoutHint::Kpi
            || (ctx.layout_hint == LayoutHint::Auto && looks_like_kpi_sections(&sections))
        {
            let n = sections.len() as i64;
            let gap = scale_x(COLUMN_GAP, slide_size);
            let col_w = (content_rect.width - gap * (n - 1)) / n;
            let card_h = (content_rect.height * 78 / 100).max(2_400_000);
            let card_y = content_rect.y + (content_rect.height - card_h) / 2;
            let accents = [palette.primary, palette.secondary, palette.primary, palette.secondary];
            for (i, paras) in sections.into_iter().enumerate() {
                let x = content_rect.x + i as i64 * (col_w + gap);
                let card_rect = EmuRect::new(x, card_y, col_w, card_h);
                let shapes = build_kpi_card_shapes(
                    card_rect,
                    paras,
                    palette,
                    accents[i % accents.len()],
                    fresh_shape_id,
                );
                presentation.slides[idx].shapes.extend(shapes);
            }
            apply_slide_animations(&mut presentation.slides[idx], ctx.animate_mode);
            return Ok(());
        }

        if ctx.layout_hint == LayoutHint::Timeline
            || (ctx.layout_hint == LayoutHint::Auto && looks_like_timeline_sections(&sections))
        {
            let shapes = layout_timeline_sections(
                sections,
                content_rect,
                slide_size,
                palette,
                fresh_shape_id,
            );
            presentation.slides[idx].shapes.extend(shapes);
            apply_slide_animations(&mut presentation.slides[idx], ctx.animate_mode);
            return Ok(());
        }

        if (ctx.layout_hint == LayoutHint::Compare && sections.len() == 2)
            || (ctx.layout_hint == LayoutHint::Auto && looks_like_compare_pair(&sections))
        {
            let shapes = layout_compare_sections(
                sections,
                content_rect,
                slide_size,
                palette,
                fresh_shape_id,
            );
            presentation.slides[idx].shapes.extend(shapes);
            apply_slide_animations(&mut presentation.slides[idx], ctx.animate_mode);
            return Ok(());
        }

        if sections.len() <= 4 {
            let use_cards = ctx.layout_hint != LayoutHint::Columns;
            let n = sections.len() as i64;
            let gap = scale_x(COLUMN_GAP, slide_size);
            let col_w = (content_rect.width - gap * (n - 1)) / n;
            let accents = [palette.primary, palette.secondary, palette.primary, palette.secondary];
            for (i, paras) in sections.into_iter().enumerate() {
                let x = content_rect.x + i as i64 * (col_w + gap);
                let card_rect = EmuRect::new(x, content_rect.y, col_w, content_rect.height);
                let shapes = build_card_shapes(
                    card_rect,
                    paras,
                    palette,
                    use_cards,
                    accents[i % accents.len()],
                    fresh_shape_id,
                );
                presentation.slides[idx].shapes.extend(shapes);
            }
            apply_slide_animations(&mut presentation.slides[idx], ctx.animate_mode);
            return Ok(());
        }
    }

    // 5. Partition into non-visual (text/callout/code/math) and visual blocks
    let visual_count = blocks.iter().filter(|b| b.is_visual()).count();
    let text_count = blocks.len() - visual_count;

    // 5a. No visuals -> Smart Vertical Stack
    if visual_count == 0 {
        layout_vertical_stack(
            blocks,
            content_rect,
            &mut body_placeholder,
            ctx,
            presentation,
            source,
            fresh_shape_id,
        );
        return Ok(());
    }

    // 5b. Visuals only (no text blocks) -> Single full-width or Grid
    if text_count == 0 {
        layout_visual_grid(
            blocks,
            content_rect,
            ctx,
            presentation,
            source,
            fresh_shape_id,
        )?;
        return Ok(());
    }

    // 5c. Both text and visuals: choose between Top-Lead + Wide Visual / Grid vs Adaptive Split
    let interleaved = has_interleaved_visuals(&blocks);
    let text_blocks_est_h: Emu = blocks
        .iter()
        .filter(|b| !b.is_visual())
        .map(|b| estimate_rich_block_height(b, content_rect.width))
        .sum();
    let is_short_lead = !interleaved && text_blocks_est_h <= content_rect.height * 24 / 100;
    let first_visual_wide = visual_count == 1
        && blocks.iter().find(|b| b.is_visual()).is_some_and(RichBlock::is_wide_visual);

    let use_top_bottom = match ctx.layout_hint {
        LayoutHint::VisualTop => true,
        LayoutHint::Split | LayoutHint::VisualLeft => false,
        LayoutHint::Grid => !interleaved,
        _ => is_short_lead && (first_visual_wide || visual_count >= 2),
    };

    if use_top_bottom {
        let mut text_blocks = Vec::new();
        let mut visual_blocks = Vec::new();
        for b in blocks {
            if b.is_visual() {
                visual_blocks.push(b);
            } else {
                text_blocks.push(b);
            }
        }
        let gap = scale_y(BLOCK_GAP, slide_size);
        let lead_h = (text_blocks_est_h + 120_000).clamp(480_000, content_rect.height * 32 / 100);
        let lead_rect = EmuRect::new(content_rect.x, content_rect.y, content_rect.width, lead_h);
        let vis_rect = EmuRect::new(
            content_rect.x,
            content_rect.y + lead_h + gap,
            content_rect.width,
            (content_rect.height - lead_h - gap).max(1_000_000),
        );
        layout_vertical_stack(
            text_blocks,
            lead_rect,
            &mut body_placeholder,
            ctx,
            presentation,
            source,
            fresh_shape_id,
        );
        layout_visual_grid(visual_blocks, vis_rect, ctx, presentation, source, fresh_shape_id)?;
        return Ok(());
    }

    // 5d. Adaptive Split (left text / right visuals, or swapped for VisualLeft).
    // Keep source order in slide.shapes when text and visuals are interleaved so
    // round-trip export preserves exact Markdown block ordering.
    let gap = scale_x(COLUMN_GAP, slide_size);
    let avg_aspect: f64 = blocks
        .iter()
        .filter(|b| b.is_visual())
        .map(RichBlock::aspect_ratio)
        .sum::<f64>()
        / visual_count.max(1) as f64;
    let text_pct: i64 = if text_blocks_est_h < content_rect.height * 45 / 100 && avg_aspect >= 1.3 {
        42
    } else if avg_aspect < 0.9 {
        54
    } else {
        48
    };
    let usable_w = content_rect.width - gap;
    let text_w = usable_w * text_pct / 100;
    let vis_w = usable_w - text_w;

    let (text_rect, vis_rect) = if ctx.layout_hint == LayoutHint::VisualLeft {
        (
            EmuRect::new(content_rect.x + vis_w + gap, content_rect.y, text_w, content_rect.height),
            EmuRect::new(content_rect.x, content_rect.y, vis_w, content_rect.height),
        )
    } else {
        (
            EmuRect::new(content_rect.x, content_rect.y, text_w, content_rect.height),
            EmuRect::new(content_rect.x + text_w + gap, content_rect.y, vis_w, content_rect.height),
        )
    };

    let vis_count = visual_count as i64;
    let v_gap = (vis_rect.height / 25).min(vis_rect.height / vis_count.max(1) / 4);
    let total_v_h = vis_rect.height - v_gap * (vis_count - 1);

    if !interleaved {
        let mut text_blocks = Vec::new();
        let mut visual_blocks = Vec::new();
        for b in blocks {
            if b.is_visual() {
                visual_blocks.push(b);
            } else {
                text_blocks.push(b);
            }
        }
        layout_vertical_stack(
            text_blocks,
            text_rect,
            &mut body_placeholder,
            ctx,
            presentation,
            source,
            fresh_shape_id,
        );
        for (vi, vblock) in visual_blocks.into_iter().enumerate() {
            let top = total_v_h * vi as i64 / vis_count;
            let bottom = total_v_h * (vi as i64 + 1) / vis_count;
            let frame = EmuRect::new(
                vis_rect.x,
                vis_rect.y + top + v_gap * vi as i64,
                vis_rect.width,
                bottom - top,
            );
            emit_visual_block(vblock, frame, ctx, presentation, source, fresh_shape_id)?;
        }
        return Ok(());
    }

    // Interleaved text and visuals: compute vertical slices for text column and
    // visual column independently, then emit in original source order.
    let t_heights: Vec<Emu> = blocks
        .iter()
        .filter(|b| !b.is_visual())
        .map(|b| estimate_rich_block_height(b, text_rect.width).max(320_000))
        .collect();
    let t_count = t_heights.len() as i64;
    let t_gap = scale_y(BLOCK_GAP, slide_size).min(text_rect.height / (t_count * 4).max(1));
    let t_usable_h = (text_rect.height - t_gap * (t_count - 1).max(0)).max(300_000);
    let t_sum: Emu = t_heights.iter().sum::<Emu>().max(1);
    let t_scale = if t_sum > t_usable_h {
        t_usable_h as f64 / t_sum as f64
    } else {
        1.0
    };

    let mut t_y = text_rect.y;
    let mut t_idx = 0usize;
    let mut v_idx = 0i64;
    for block in blocks {
        if block.is_visual() {
            let top = total_v_h * v_idx / vis_count;
            let bottom = total_v_h * (v_idx + 1) / vis_count;
            let frame = EmuRect::new(
                vis_rect.x,
                vis_rect.y + top + v_gap * v_idx,
                vis_rect.width,
                bottom - top,
            );
            v_idx += 1;
            emit_visual_block(block, frame, ctx, presentation, source, fresh_shape_id)?;
        } else {
            let h = ((t_heights[t_idx] as f64) * t_scale).round() as Emu;
            let h = h.min(text_rect.y + text_rect.height - t_y).max(200_000);
            t_idx += 1;
            let frame = EmuRect::new(text_rect.x, t_y, text_rect.width, h);
            t_y += h + t_gap;
            layout_vertical_stack(
                vec![block],
                frame,
                &mut body_placeholder,
                ctx,
                presentation,
                source,
                fresh_shape_id,
            );
        }
    }

    Ok(())
}

fn is_lead_summary_quote(paragraphs: &[Paragraph]) -> bool {
    if paragraphs.is_empty() || paragraphs.len() > 2 {
        return false;
    }
    let full: String = paragraphs
        .iter()
        .flat_map(|p| p.runs.iter())
        .map(|r| r.text.as_str())
        .collect();
    let trimmed = full.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 260 {
        return false;
    }
    !["\n—", "\n―", "\n--", " — ", " ― ", " -- "]
        .iter()
        .any(|sep| trimmed.contains(sep))
}

#[inline(never)]
fn layout_backcover(
    ctx: &AutoLayoutContext<'_>,
    blocks: Vec<RichBlock<'_>>,
    presentation: &mut Presentation,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let idx = ctx.slide_index;
    let slide_size = ctx.slide_size;
    let palette = ctx.palette;
    let slide = &mut presentation.slides[idx];

    if ctx.explicit_bg.is_none() {
        slide.background = Fill::Solid(Color::opaque(palette.surface));
    }

    let mut body_ph = (slide.shapes.len() > 1).then(|| slide.shapes.remove(1));

    if ctx.pres_profile.backcover_style == SlideBackcoverStyle::BottomGradient
        && ctx.explicit_bg.is_none()
    {
        let band_y = slide_size.height * 74 / 100;
        let band_rect = EmuRect::new(0, band_y, slide_size.width, slide_size.height - band_y);
        let grad_fill = Fill::Linear {
            angle: 5_400_000, // 90 deg top -> bottom
            scaled: true,
            stops: vec![
                GradientStop {
                    position: 0,
                    color: Color::opaque(palette.surface),
                },
                GradientStop {
                    position: 100_000,
                    color: Color::opaque(palette.primary),
                },
            ],
        };
        slide.shapes.insert(
            0,
            Shape::new(
                fresh_shape_id(),
                band_rect,
                ShapeKind::Auto(AutoShape::new(Geometry::Rect, grad_fill, None)),
            ),
        );
    }

    let heading_text = ctx
        .slide_title
        .as_deref()
        .or(ctx.organization)
        .unwrap_or("")
        .to_string();
    let title_rect = EmuRect::new(
        scale_x(MARGIN_X * 2, slide_size),
        slide_size.height * 26 / 100,
        slide_size.width - scale_x(MARGIN_X * 4, slide_size),
        scale_y(1_300_000, slide_size),
    );
    let title_idx = usize::from(
        ctx.pres_profile.backcover_style == SlideBackcoverStyle::BottomGradient
            && ctx.explicit_bg.is_none(),
    );
    if !heading_text.is_empty()
        && let Some(sh) = slide.shapes.get_mut(title_idx)
    {
        sh.frame = title_rect;
        if let Some(ph) = slide.placeholders.get_mut(&sh.id) {
            ph.own_frame = true;
        }
        if let Some(body) = super::shape_text_body_mut(&mut sh.kind) {
            let mut paras = vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: heading_text,
                    style: RunStyle {
                        font_size: Some(3000),
                        bold: Some(true),
                        font: palette.heading_font.clone(),
                        color: Some(ctx.explicit_text.unwrap_or(palette.text)),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }];
            autofit_paragraphs(&mut paras, title_rect.width, title_rect.height, Insets::default(), 1600);
            body.anchor = VerticalAnchor::Middle;
            body.autofit = TextAutofit::Shrink;
            body.paragraphs = paras;
        }
    } else if title_idx < slide.shapes.len() {
        slide.shapes.remove(title_idx);
    }

    let mut sub_paras: Vec<Paragraph> = Vec::new();
    for b in blocks {
        if let RichBlock::Text(ps) = b {
            for mut p in ps {
                p.align = Some(TextAlign::Center);
                for r in &mut p.runs {
                    if r.style.color.is_none() {
                        r.style.color = Some(palette.muted);
                    }
                }
                sub_paras.push(p);
            }
        }
    }
    if !sub_paras.is_empty() {
        let sub_rect = EmuRect::new(
            scale_x(MARGIN_X * 2, slide_size),
            title_rect.y + title_rect.height + scale_y(120_000, slide_size),
            slide_size.width - scale_x(MARGIN_X * 4, slide_size),
            scale_y(1_100_000, slide_size),
        );
        autofit_paragraphs(&mut sub_paras, sub_rect.width, sub_rect.height, Insets::default(), 1100);
        let sub_shape = take_or_new_textbox(
            &mut body_ph,
            sub_rect,
            make_text_body(sub_paras, VerticalAnchor::Top, Insets::default()),
            slide,
            fresh_shape_id,
        );
        slide.shapes.push(sub_shape);
    }
}

#[inline(never)]
fn layout_split_band_cover(
    ctx: &AutoLayoutContext<'_>,
    blocks: Vec<RichBlock<'_>>,
    presentation: &mut Presentation,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let idx = ctx.slide_index;
    let slide_size = ctx.slide_size;
    let palette = ctx.palette;
    let slide = &mut presentation.slides[idx];

    slide.background = Fill::Solid(Color::opaque(palette.surface));
    let mut body_ph = (slide.shapes.len() > 1).then(|| slide.shapes.remove(1));

    let split_w = slide_size.width * 46 / 100;
    let left_pad = scale_x(420_000, slide_size);
    let inner_w = (split_w - left_pad * 2).max(2_000_000);

    // Full-height left primary panel inserted at index 0 behind title placeholder
    slide.shapes.insert(
        0,
        Shape::new(
            fresh_shape_id(),
            EmuRect::new(0, 0, split_w, slide_size.height),
            ShapeKind::Auto(AutoShape::new(
                Geometry::Rect,
                Fill::Solid(Color::opaque(palette.primary)),
                None,
            )),
        ),
    );
    // Thin vertical accent rule outside the right edge of the primary band
    slide.shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(split_w + scale_x(45_000, slide_size), 0, 18_000, slide_size.height),
        ShapeKind::Auto(AutoShape::new(
            Geometry::Rect,
            Fill::Solid(Color::opaque(palette.primary)),
            None,
        )),
    ));
    // Short white accent rule near top-left
    slide.shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(
            left_pad,
            scale_y(680_000, slide_size),
            scale_x(920_000, slide_size).min(inner_w / 2),
            scale_y(42_000, slide_size).max(28_000),
        ),
        ShapeKind::Auto(AutoShape::new(
            Geometry::Rect,
            Fill::Solid(Color::opaque(Rgb::WHITE)),
            None,
        )),
    ));

    // Title inside left primary band (now at slide.shapes[1])
    let title_frame = EmuRect::new(
        left_pad,
        scale_y(1_020_000, slide_size),
        inner_w,
        scale_y(2_200_000, slide_size),
    );
    if let Some(title_text) = &ctx.slide_title
        && let Some(sh) = slide.shapes.get_mut(1)
    {
        sh.frame = title_frame;
        if let Some(ph) = slide.placeholders.get_mut(&sh.id) {
            ph.own_frame = true;
        }
        if let Some(body) = super::shape_text_body_mut(&mut sh.kind) {
            let mut paras = vec![Paragraph {
                align: Some(TextAlign::Left),
                runs: vec![Run {
                    text: title_text.clone(),
                    style: RunStyle {
                        font_size: Some(palette.cover_title_hp.min(3400)),
                        bold: Some(true),
                        font: palette.heading_font.clone(),
                        color: Some(ctx.explicit_text.unwrap_or(Rgb::WHITE)),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }];
            autofit_paragraphs(&mut paras, title_frame.width, title_frame.height, Insets::default(), 1800);
            body.anchor = VerticalAnchor::Top;
            body.autofit = TextAutofit::Shrink;
            body.paragraphs = paras;
        }
    }

    // Subtitle paragraphs below title inside left band
    let mut sub_paras: Vec<Paragraph> = Vec::new();
    for b in blocks {
        if let RichBlock::Text(ps) = b {
            for mut p in ps {
                p.align = Some(TextAlign::Left);
                for r in &mut p.runs {
                    r.style.color = Some(Rgb(0xE8F1FE));
                    if r.style.font_size.is_none() {
                        r.style.font_size = Some(1650);
                    } else if let Some(sz) = r.style.font_size {
                        r.style.font_size = Some(sz.min(1800));
                    }
                }
                sub_paras.push(p);
            }
        }
    }
    if !sub_paras.is_empty() {
        let sub_frame = EmuRect::new(
            left_pad,
            scale_y(3_380_000, slide_size),
            inner_w,
            scale_y(1_950_000, slide_size),
        );
        autofit_paragraphs(&mut sub_paras, sub_frame.width, sub_frame.height, Insets::default(), 1050);
        let sub_shape = take_or_new_textbox(
            &mut body_ph,
            sub_frame,
            make_text_body(sub_paras, VerticalAnchor::Top, Insets::default()),
            slide,
            fresh_shape_id,
        );
        slide.shapes.push(sub_shape);
    }

    // Optional cover date / event at bottom-left inside primary band
    let mut meta_lines: Vec<Paragraph> = Vec::new();
    for line in [ctx.cover_date, ctx.cover_event].into_iter().flatten() {
        meta_lines.push(Paragraph {
            align: Some(TextAlign::Left),
            space_after: 40,
            runs: vec![Run {
                text: line.to_string(),
                style: RunStyle {
                    font_size: Some(1350),
                    font: palette.body_font.clone(),
                    color: Some(Rgb::WHITE),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        });
    }
    if !meta_lines.is_empty() {
        let meta_frame = EmuRect::new(
            left_pad,
            scale_y(5_520_000, slide_size),
            inner_w,
            scale_y(920_000, slide_size),
        );
        autofit_paragraphs(&mut meta_lines, meta_frame.width, meta_frame.height, Insets::default(), 950);
        slide.shapes.push(Shape::new(
            fresh_shape_id(),
            meta_frame,
            ShapeKind::TextBox(make_text_body(meta_lines, VerticalAnchor::Bottom, Insets::default())),
        ));
    }

    // Right white panel: presenter & organization
    let right_x = split_w + scale_x(420_000, slide_size);
    let right_w = (slide_size.width - right_x - scale_x(480_000, slide_size)).max(1_500_000);
    if let Some(presenter) = ctx.cover_presenter {
        let pres_frame = EmuRect::new(
            right_x,
            scale_y(3_850_000, slide_size),
            right_w,
            scale_y(900_000, slide_size),
        );
        let mut paras = vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: presenter.to_string(),
                style: RunStyle {
                    font_size: Some(2400),
                    bold: Some(true),
                    font: palette.heading_font.clone(),
                    color: Some(palette.text),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut paras, pres_frame.width, pres_frame.height, Insets::default(), 1400);
        slide.shapes.push(Shape::new(
            fresh_shape_id(),
            pres_frame,
            ShapeKind::TextBox(make_text_body(paras, VerticalAnchor::Middle, Insets::default())),
        ));
    }
    if let Some(org) = ctx.organization
        && ctx.pres_profile.cover_logo.is_none()
    {
        let org_frame = EmuRect::new(
            right_x,
            scale_y(5_400_000, slide_size),
            right_w,
            scale_y(720_000, slide_size),
        );
        let mut paras = vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: org.to_string(),
                style: RunStyle {
                    font_size: Some(1800),
                    bold: Some(true),
                    font: palette.heading_font.clone(),
                    color: Some(palette.text),
                    ..RunStyle::default()
                },
            }],
            ..Paragraph::default()
        }];
        autofit_paragraphs(&mut paras, org_frame.width, org_frame.height, Insets::default(), 1200);
        slide.shapes.push(Shape::new(
            fresh_shape_id(),
            org_frame,
            ShapeKind::TextBox(make_text_body(paras, VerticalAnchor::Middle, Insets::default())),
        ));
    }
}

#[inline(never)]
fn layout_warm_band_section(
    ctx: &AutoLayoutContext<'_>,
    blocks: Vec<RichBlock<'_>>,
    presentation: &mut Presentation,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let idx = ctx.slide_index;
    let slide_size = ctx.slide_size;
    let palette = ctx.palette;
    let slide = &mut presentation.slides[idx];

    slide.background = Fill::Solid(Color::opaque(ctx.pres_profile.surface_warm));
    let mut body_ph = (slide.shapes.len() > 1).then(|| slide.shapes.remove(1));

    // Top-left primary accent tab (`text: None`)
    slide.shapes.push(Shape::new(
        fresh_shape_id(),
        EmuRect::new(0, 0, scale_x(540_000, slide_size), scale_y(140_000, slide_size)),
        ShapeKind::Auto(AutoShape::new(
            Geometry::Rect,
            Fill::Solid(Color::opaque(palette.primary)),
            None,
        )),
    ));

    let title_frame = scale_rect(
        EmuRect::new(1_100_000, 2_200_000, STANDARD_W - 2_200_000, 1_700_000),
        slide_size,
    );
    if let Some(title_text) = &ctx.slide_title
        && let Some(sh) = slide.shapes.first_mut()
    {
        sh.frame = title_frame;
        if let Some(ph) = slide.placeholders.get_mut(&sh.id) {
            ph.own_frame = true;
        }
        if let Some(body) = super::shape_text_body_mut(&mut sh.kind) {
            let mut paras = vec![Paragraph {
                align: Some(TextAlign::Left),
                runs: vec![Run {
                    text: title_text.clone(),
                    style: RunStyle {
                        font_size: Some(3000),
                        bold: Some(true),
                        font: palette.heading_font.clone(),
                        color: Some(ctx.explicit_text.unwrap_or(palette.text)),
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }];
            autofit_paragraphs(&mut paras, title_frame.width, title_frame.height, Insets::default(), 1600);
            body.anchor = VerticalAnchor::Middle;
            body.autofit = TextAutofit::Shrink;
            body.paragraphs = paras;
        }
    }

    let mut sub_paras: Vec<Paragraph> = Vec::new();
    for b in blocks {
        if let RichBlock::Text(ps) = b {
            for mut p in ps {
                p.align = Some(TextAlign::Left);
                for r in &mut p.runs {
                    if r.style.color.is_none() {
                        r.style.color = Some(palette.muted);
                    }
                }
                sub_paras.push(p);
            }
        }
    }
    if !sub_paras.is_empty() {
        let sub_frame = scale_rect(
            EmuRect::new(1_100_000, 4_050_000, STANDARD_W - 2_200_000, 1_400_000),
            slide_size,
        );
        autofit_paragraphs(&mut sub_paras, sub_frame.width, sub_frame.height, Insets::default(), 1200);
        let sub_shape = take_or_new_textbox(
            &mut body_ph,
            sub_frame,
            make_text_body(sub_paras, VerticalAnchor::Top, Insets::default()),
            slide,
            fresh_shape_id,
        );
        slide.shapes.push(sub_shape);
    }
}

#[inline(never)]
fn layout_cover_or_section(
    ctx: &AutoLayoutContext<'_>,
    blocks: Vec<RichBlock<'_>>,
    is_cover: bool,
    presentation: &mut Presentation,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let idx = ctx.slide_index;
    let slide_size = ctx.slide_size;
    let palette = ctx.palette;

    // 1. DADS-style SplitBand Cover (`cover_style: split_band`)
    if is_cover
        && ctx.pres_profile.cover_style == SlideCoverStyle::SplitBand
        && !palette.is_dark
        && ctx.explicit_bg.is_none()
    {
        layout_split_band_cover(ctx, blocks, presentation, fresh_shape_id);
        return;
    }

    // 2. DADS-style WarmBand Section Divider (`section_style: warm_band`)
    if !is_cover
        && ctx.layout_hint != LayoutHint::Center
        && ctx.pres_profile.section_style == SlideSectionStyle::WarmBand
        && !palette.is_dark
        && ctx.explicit_bg.is_none()
    {
        layout_warm_band_section(ctx, blocks, presentation, fresh_shape_id);
        return;
    }

    let slide = &mut presentation.slides[idx];

    // Apply a subtle linear gradient backdrop on themed covers/sections when
    // no explicit solid backgroundColor was specified.
    if ctx.explicit_bg.is_none() && ctx.has_explicit_theme && !blocks.is_empty() {
        let (start_rgb, end_rgb) = if palette.is_dark {
            (palette.surface, blend_rgb(palette.surface, palette.primary, 18))
        } else {
            (palette.surface, blend_rgb(palette.surface, palette.primary, 8))
        };
        slide.background = Fill::Linear {
            angle: 8_100_000, // 135 deg
            scaled: true,
            stops: vec![
                GradientStop { position: 0, color: Color::opaque(start_rgb) },
                GradientStop { position: 100_000, color: Color::opaque(end_rgb) },
            ],
        };
    }

    // Title-only cover/section preserves the placeholder frame for full
    // compatibility with existing Marp title-only slides and round-trip tests.
    if blocks.is_empty() {
        if let Some(title_text) = &ctx.slide_title
            && let Some(sh) = slide.shapes.first_mut()
        {
            let title_rect = if is_cover {
                sh.frame
            } else {
                scale_rect(EmuRect::new(MARGIN_X, 2_350_000, STANDARD_W - MARGIN_X * 2, 1_500_000), slide_size)
            };
            if title_rect != sh.frame {
                sh.frame = title_rect;
                if let Some(ph) = slide.placeholders.get_mut(&sh.id) {
                    ph.own_frame = true;
                }
            }
            if let Some(body) = super::shape_text_body_mut(&mut sh.kind) {
                let title_hp = if is_cover { palette.cover_title_hp } else { palette.title_hp + 600 };
                let title_color = ctx.explicit_text.or_else(|| {
                    if palette.is_dark {
                        Some(palette.text)
                    } else {
                        ctx.ds_theme.map(|t| t.primary)
                    }
                });
                body.anchor = VerticalAnchor::Middle;
                body.paragraphs = vec![Paragraph {
                    align: (!is_cover).then_some(TextAlign::Center),
                    runs: vec![Run {
                        text: title_text.clone(),
                        style: RunStyle {
                            font_size: Some(title_hp),
                            bold: Some(true),
                            font: palette.heading_font.clone(),
                            color: title_color,
                            ..RunStyle::default()
                        },
                    }],
                    ..Paragraph::default()
                }];
            }
        }
        // Drop empty body placeholder on title-only cover/section
        if slide.shapes.len() > 1 {
            slide.shapes.remove(1);
        }
        return;
    }

    // Cover or Section with short subtitle/metadata
    let title_frame = scale_rect(
        EmuRect::new(MARGIN_X, 1_900_000, STANDARD_W - MARGIN_X * 2, 1_450_000),
        slide_size,
    );
    if let Some(title_text) = &ctx.slide_title
        && let Some(sh) = slide.shapes.first_mut()
    {
        sh.frame = title_frame;
        if let Some(ph) = slide.placeholders.get_mut(&sh.id) {
            ph.own_frame = true;
        }
        if let Some(body) = super::shape_text_body_mut(&mut sh.kind) {
            let title_hp = if is_cover { palette.cover_title_hp } else { palette.title_hp + 600 };
            let title_color = ctx.explicit_text.or(Some(palette.primary));
            body.anchor = VerticalAnchor::Bottom;
            body.autofit = TextAutofit::Shrink;
            body.paragraphs = vec![Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![Run {
                    text: title_text.clone(),
                    style: RunStyle {
                        font_size: Some(title_hp),
                        bold: Some(true),
                        font: palette.heading_font.clone(),
                        color: title_color,
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }];
        }
    }

    // Subtle accent divider bar (no text, so text-count assertions stay clean)
    let bar_w = scale_x(1_800_000, slide_size);
    let bar_frame = EmuRect::new(
        (slide_size.width - bar_w) / 2,
        scale_y(3_520_000, slide_size),
        bar_w,
        scale_y(55_000, slide_size).max(36_000),
    );
    let bar_shape = Shape::new(
        fresh_shape_id(),
        bar_frame,
        ShapeKind::Auto(AutoShape::new(
            Geometry::Rect,
            Fill::Solid(Color::opaque(palette.primary)),
            None,
        )),
    );

    let mut sub_paras: Vec<Paragraph> = Vec::new();
    for b in blocks {
        if let RichBlock::Text(ps) = b {
            for mut p in ps {
                p.align = Some(TextAlign::Center);
                for r in &mut p.runs {
                    if r.style.color.is_none() {
                        r.style.color = Some(palette.muted);
                    }
                    if let Some(sz) = r.style.font_size {
                        r.style.font_size = Some((sz * 105 / 100).min(2200));
                    }
                }
                sub_paras.push(p);
            }
        }
    }

    let sub_frame = scale_rect(
        EmuRect::new(MARGIN_X * 2, 3_760_000, STANDARD_W - MARGIN_X * 4, 1_800_000),
        slide_size,
    );
    autofit_paragraphs(&mut sub_paras, sub_frame.width, sub_frame.height, Insets::default(), 1300);

    let mut body_ph = (slide.shapes.len() > 1).then(|| slide.shapes.remove(1));
    let sub_shape = take_or_new_textbox(
        &mut body_ph,
        sub_frame,
        make_text_body(sub_paras, VerticalAnchor::Top, Insets::default()),
        slide,
        fresh_shape_id,
    );
    slide.shapes.push(bar_shape);
    slide.shapes.push(sub_shape);
}

fn place_standard_title(
    slide: &mut ibis_doc_model::Slide,
    title_text: &str,
    frame: EmuRect,
    title_hp: u32,
    palette: &SlidePalette,
    explicit_text: Option<Rgb>,
    ds_theme: Option<&DesignSystemTheme>,
) {
    if let Some(sh) = slide.shapes.first_mut() {
        if frame != sh.frame {
            sh.frame = frame;
            if let Some(placeholder) = slide.placeholders.get_mut(&sh.id) {
                placeholder.own_frame = true;
            }
        }
        if let Some(body) = super::shape_text_body_mut(&mut sh.kind) {
            let title_color = explicit_text
                .or_else(|| ds_theme.map(|theme| theme.primary))
                .or_else(|| palette.is_dark.then_some(palette.text));
            body.autofit = TextAutofit::Shrink;
            body.paragraphs = vec![Paragraph {
                runs: vec![Run {
                    text: title_text.to_string(),
                    style: RunStyle {
                        font_size: Some(title_hp),
                        bold: Some(true),
                        font: palette.heading_font.clone(),
                        color: title_color,
                        ..RunStyle::default()
                    },
                }],
                ..Paragraph::default()
            }];
        }
    }
}

fn take_or_new_textbox(
    body_placeholder: &mut Option<Shape>,
    frame: EmuRect,
    body: TextBody,
    slide: &mut ibis_doc_model::Slide,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Shape {
    if let Some(mut shape) = body_placeholder.take() {
        if shape.frame != frame {
            shape.frame = frame;
            if let Some(ph) = slide.placeholders.get_mut(&shape.id) {
                ph.own_frame = true;
            }
        }
        if let Some(existing) = super::shape_text_body_mut(&mut shape.kind) {
            *existing = body;
        } else {
            shape.kind = ShapeKind::TextBox(body);
        }
        shape
    } else {
        Shape::new(fresh_shape_id(), frame, ShapeKind::TextBox(body))
    }
}

#[inline(never)]
fn layout_vertical_stack(
    blocks: Vec<RichBlock<'_>>,
    area: EmuRect,
    body_placeholder: &mut Option<Shape>,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    source: &mut Source,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    if blocks.is_empty() {
        return;
    }
    let idx = ctx.slide_index;
    let palette = ctx.palette;

    // Merge consecutive Subheading + Text blocks into a single flowing TextBox
    // so text wraps naturally without hard artificial splits, while keeping
    // Callout / Code / Quote / DisplayMath as distinct styled shapes.
    enum FlowItem {
        TextFlow(Vec<Paragraph>),
        Callout { accent: Rgb, background: Rgb, paragraphs: Vec<Paragraph> },
        Quote { paragraphs: Vec<Paragraph> },
        Code { language: Option<String>, code: String },
        DisplayMath { paragraph: Paragraph },
    }

    let mut items: Vec<FlowItem> = Vec::new();
    for b in blocks {
        match b {
            RichBlock::Subheading { paragraph, .. } => {
                if let Some(FlowItem::TextFlow(ps)) = items.last_mut() {
                    ps.push(paragraph);
                } else {
                    items.push(FlowItem::TextFlow(vec![paragraph]));
                }
            }
            RichBlock::Text(ps) => {
                if let Some(FlowItem::TextFlow(existing)) = items.last_mut() {
                    existing.extend(ps);
                } else {
                    items.push(FlowItem::TextFlow(ps));
                }
            }
            RichBlock::Callout { accent, background, paragraphs } => {
                items.push(FlowItem::Callout { accent, background, paragraphs });
            }
            RichBlock::Quote { paragraphs } => {
                items.push(FlowItem::Quote { paragraphs });
            }
            RichBlock::Code { language, code } => {
                items.push(FlowItem::Code { language, code });
            }
            RichBlock::DisplayMath { paragraph } => {
                items.push(FlowItem::DisplayMath { paragraph });
            }
            _ => {}
        }
    }

    if items.is_empty() {
        return;
    }

    let default_box_insets = Insets {
        left: 91_440,
        right: 91_440,
        top: 45_720,
        bottom: 45_720,
    };

    // Fast path: single text flow occupies the entire area with autofit
    if items.len() == 1 && matches!(items[0], FlowItem::TextFlow(_))
        && let Some(FlowItem::TextFlow(mut paras)) = items.pop()
    {
        autofit_paragraphs(&mut paras, area.width, area.height, default_box_insets, 1100);
        let shape = take_or_new_textbox(
            body_placeholder,
            area,
            make_text_body(paras, VerticalAnchor::Top, default_box_insets),
            &mut presentation.slides[idx],
            fresh_shape_id,
        );
        presentation.slides[idx].shapes.push(shape);
        return;
    }

    // Multi-block vertical stack: estimate natural heights and scale to fit `area.height`
    let gap = scale_y(BLOCK_GAP, ctx.slide_size).min(area.height / (items.len() as i64 * 4).max(1));
    let raw_heights: Vec<Emu> = items
        .iter()
        .map(|item| match item {
            FlowItem::TextFlow(ps) => {
                estimate_paragraphs_height(ps, area.width, default_box_insets).max(360_000)
            }
            FlowItem::Callout { paragraphs, .. } => estimate_paragraphs_height(
                paragraphs,
                area.width,
                Insets { left: 200_000, right: 140_000, top: 90_000, bottom: 90_000 },
            )
            .max(540_000),
            FlowItem::Quote { paragraphs } => estimate_paragraphs_height(
                paragraphs,
                area.width,
                Insets { left: 190_000, right: 140_000, top: 70_000, bottom: 70_000 },
            )
            .max(840_000),
            FlowItem::Code { language, code } => {
                let meta = super::tech_slides::parse_code_fence_meta(language.as_deref());
                estimate_visual_code_height(&meta, language.is_some(), code, area.height)
            }
            FlowItem::DisplayMath { paragraph } => {
                estimate_paragraph_height(paragraph, area.width).max(500_000)
            }
        })
        .collect();

    let total_gaps = gap * (items.len() as i64 - 1);
    let usable_h = (area.height - total_gaps).max(400_000);
    let sum_h: Emu = raw_heights.iter().sum::<Emu>().max(1);
    let scale = if sum_h > usable_h {
        usable_h as f64 / sum_h as f64
    } else {
        1.0
    };

    let mut y = area.y;
    for (item, raw_h) in items.into_iter().zip(raw_heights) {
        let h = ((raw_h as f64) * scale).round() as Emu;
        let h = h.min(area.y + area.height - y).max(200_000);
        let frame = EmuRect::new(area.x, y, area.width, h);
        match item {
            FlowItem::TextFlow(mut paras) => {
                autofit_paragraphs(&mut paras, frame.width, frame.height, default_box_insets, 1100);
                let has_math = paras.iter().any(|p| p.runs.iter().any(|r| r.style.math.is_some()));
                let body = make_text_body(paras, VerticalAnchor::Top, default_box_insets);
                let shape = if has_math {
                    Shape::new(fresh_shape_id(), frame, ShapeKind::TextBox(body))
                } else {
                    take_or_new_textbox(
                        body_placeholder,
                        frame,
                        body,
                        &mut presentation.slides[idx],
                        fresh_shape_id,
                    )
                };
                presentation.slides[idx].shapes.push(shape);
            }
            FlowItem::Callout { accent, background, paragraphs } => {
                let shapes = build_callout_shapes(frame, accent, background, paragraphs, fresh_shape_id);
                presentation.slides[idx].shapes.extend(shapes);
            }
            FlowItem::Quote { paragraphs } => {
                let shapes = build_quote_shapes(frame, paragraphs, palette, fresh_shape_id);
                presentation.slides[idx].shapes.extend(shapes);
            }
            FlowItem::Code { language, code } => {
                emit_visual_code_block(
                    language.as_deref(),
                    &code,
                    frame,
                    ctx,
                    presentation,
                    source,
                    fresh_shape_id,
                );
            }
            FlowItem::DisplayMath { mut paragraph } => {
                let math_hp = paragraph
                    .runs
                    .iter()
                    .filter_map(|r| r.style.font_size)
                    .max()
                    .unwrap_or(2400);
                paragraph.end_style.font_size = Some(math_hp);
                let mut paras = vec![paragraph];
                autofit_paragraphs(&mut paras, frame.width, frame.height, Insets::default(), 1400);
                let mut body = make_text_body(paras, VerticalAnchor::Middle, Insets::default());
                body.style.font_size = math_hp;
                body.style.align = TextAlign::Center;
                presentation.slides[idx]
                    .shapes
                    .push(Shape::new(fresh_shape_id(), frame, ShapeKind::TextBox(body)));
            }
        }
        y += h + gap;
    }
}

#[inline(never)]
fn layout_visual_grid(
    visuals: Vec<RichBlock<'_>>,
    area: EmuRect,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    source: &mut Source,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Result<(), crate::Error> {
    let n = visuals.len();
    if n == 0 {
        return Ok(());
    }
    if n == 1 {
        let block = visuals.into_iter().next().unwrap();
        return emit_visual_block(block, area, ctx, presentation, source, fresh_shape_id);
    }

    let (cols, rows) = match n {
        2 => (2usize, 1usize),
        3 => (3, 1),
        4 => (2, 2),
        _ => (2, n.div_ceil(2)),
    };
    let h_gap = scale_x(COLUMN_GAP, ctx.slide_size);
    let v_gap = scale_y(BLOCK_GAP, ctx.slide_size);
    let cell_w = (area.width - h_gap * (cols as i64 - 1)) / cols as i64;
    let cell_h = (area.height - v_gap * (rows as i64 - 1)) / rows as i64;

    for (i, vblock) in visuals.into_iter().enumerate() {
        let col = (i % cols) as i64;
        let row = (i / cols) as i64;
        let frame = EmuRect::new(
            area.x + col * (cell_w + h_gap),
            area.y + row * (cell_h + v_gap),
            cell_w,
            cell_h,
        );
        emit_visual_block(vblock, frame, ctx, presentation, source, fresh_shape_id)?;
    }
    Ok(())
}

/// Single source of truth for native editable PPTX visual code fence kinds.
/// Adding a new slide visual block only requires adding one variant here and handling its
/// exhaustive match arms in [`SlideVisualKind::is_layout_visual`],
/// [`estimate_visual_code_height`], and [`emit_visual_code_block`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlideVisualKind {
    Chat,
    Progress,
    Terminal,
    CodeMorphFrame,
    Quiz,
    Sankey,
    Arch,
    WordCloud,
    BarRaceFrame,
    AnimatedChart,
    OverviewSheet,
    EraTimeline,
    AnnotatedImage,
    Roadmap,
    Bitfield,
    Api,
    Agenda,
    Tree,
    Incident,
    Adr,
    Bench,
}

impl SlideVisualKind {
    fn from_lang(lang: &str) -> Option<Self> {
        match lang {
            "chat" => Some(Self::Chat),
            "progress" => Some(Self::Progress),
            "terminal" | "console" | "shell-session" => Some(Self::Terminal),
            "code-morph-frame" => Some(Self::CodeMorphFrame),
            "quiz" => Some(Self::Quiz),
            "sankey" => Some(Self::Sankey),
            "arch" | "c4" => Some(Self::Arch),
            "wordcloud" | "tagcloud" => Some(Self::WordCloud),
            "bar-race-frame" => Some(Self::BarRaceFrame),
            "animated-chart" | "waterfall" => Some(Self::AnimatedChart),
            "sheet" | "overview-sheet" | "policy-sheet" => Some(Self::OverviewSheet),
            "era-timeline" | "policy-timeline" => Some(Self::EraTimeline),
            "annotated-image" | "callout-image" => Some(Self::AnnotatedImage),
            "roadmap" | "gantt" => Some(Self::Roadmap),
            "bitfield" | "packet" => Some(Self::Bitfield),
            "api" | "http" => Some(Self::Api),
            "agenda" => Some(Self::Agenda),
            "tree" | "filetree" => Some(Self::Tree),
            "incident" | "postmortem" => Some(Self::Incident),
            "adr" => Some(Self::Adr),
            "bench" => Some(Self::Bench),
            _ => None,
        }
    }

    /// Whether two-column / DADS slide layouts treat this block as a visual-pane element.
    const fn is_layout_visual(self) -> bool {
        !matches!(
            self,
            Self::Terminal | Self::CodeMorphFrame | Self::BarRaceFrame | Self::Quiz | Self::Agenda
        )
    }
}

fn estimate_visual_code_height(
    meta: &super::tech_slides::CodeFenceMeta,
    has_language: bool,
    code: &str,
    area_height: Emu,
) -> Emu {
    match SlideVisualKind::from_lang(&meta.lang) {
        Some(SlideVisualKind::Chat | SlideVisualKind::Progress) => {
            let count = code.lines().filter(|l| !l.trim().is_empty()).count().max(1) as i64;
            (count * 900_000).clamp(1_200_000, area_height)
        }
        Some(
            SlideVisualKind::OverviewSheet
            | SlideVisualKind::EraTimeline
            | SlideVisualKind::AnnotatedImage,
        ) => area_height,
        Some(
            SlideVisualKind::Arch
            | SlideVisualKind::Adr
            | SlideVisualKind::Bitfield
            | SlideVisualKind::Api
            | SlideVisualKind::Agenda
            | SlideVisualKind::Incident
            | SlideVisualKind::Roadmap
            | SlideVisualKind::WordCloud
            | SlideVisualKind::BarRaceFrame
            | SlideVisualKind::AnimatedChart
            | SlideVisualKind::CodeMorphFrame
            | SlideVisualKind::Quiz
            | SlideVisualKind::Sankey,
        ) => area_height.clamp(2_400_000, 4_800_000),
        Some(SlideVisualKind::Tree) => {
            let lines = code.lines().count().max(1) as i64;
            (lines * 230_000 + 680_000).clamp(1_000_000, 4_200_000)
        }
        Some(SlideVisualKind::Bench) => {
            let count = code.lines().filter(|l| !l.trim().is_empty()).count().max(2) as i64;
            (count * 520_000 + 600_000).clamp(1_600_000, area_height)
        }
        Some(SlideVisualKind::Terminal) => {
            let lines = code.lines().count().max(1) as i64;
            (lines * 230_000 + 680_000).clamp(900_000, 4_000_000)
        }
        None if matches!(meta.lang.as_str(), "bar-race" | "code-morph") => {
            area_height.clamp(2_400_000, 4_800_000)
        }
        None => {
            let lines = code.lines().count().max(1) as i64 + i64::from(has_language);
            let header_extra = if meta.title.is_some() { 380_000 } else { 0 };
            (lines * 220_000 + 240_000 + header_extra).clamp(520_000, 3_800_000)
        }
    }
}

#[inline(never)]
pub(super) fn is_visual_code_lang(lang: &str) -> bool {
    SlideVisualKind::from_lang(lang).is_some_and(SlideVisualKind::is_layout_visual)
}

/// Returns `true` for every fenced language that `slide_layout` renders natively as editable
/// PowerPoint AutoShapes (including layout-non-visual kinds like `terminal`, `quiz`, `agenda`,
/// and multi-slide animation source fences `code-morph` / `bar-race`).
pub(super) fn is_slide_native_code_lang(lang: &str) -> bool {
    SlideVisualKind::from_lang(lang).is_some() || matches!(lang, "bar-race" | "code-morph")
}

#[inline(never)]
pub(super) fn emit_visual_code_block(
    language: Option<&str>,
    code: &str,
    frame: EmuRect,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    source: &mut Source,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let idx = ctx.slide_index;
    let palette = ctx.palette;
    let meta = super::tech_slides::parse_code_fence_meta(language);
    let push_fallback = |presentation: &mut Presentation, fresh_shape_id: &mut _| {
        let shapes = super::tech_slides::build_enhanced_code_shapes(
            frame,
            language,
            code,
            palette,
            fresh_shape_id,
        );
        presentation.slides[idx].shapes.extend(shapes);
    };
    let Some(kind) = SlideVisualKind::from_lang(&meta.lang) else {
        push_fallback(presentation, fresh_shape_id);
        return;
    };
    match kind {
        SlideVisualKind::Chat => {
            let shapes = build_chat_shapes(frame, code, palette, fresh_shape_id);
            presentation.slides[idx].shapes.extend(shapes);
        }
        SlideVisualKind::Progress => {
            let shapes = build_progress_shapes(frame, code, palette, fresh_shape_id);
            presentation.slides[idx].shapes.extend(shapes);
        }
        SlideVisualKind::Terminal => {
            let (shapes, animations) = super::tech_slides::build_terminal_shapes(
                frame,
                language,
                code,
                fresh_shape_id,
            );
            presentation.slides[idx].shapes.extend(shapes);
            presentation.slides[idx].animations.extend(animations);
        }
        SlideVisualKind::CodeMorphFrame => {
            if let Some(dyn_out) = super::dynamic_slides::build_code_morph_frame_shapes(
                frame,
                code,
                palette,
                fresh_shape_id,
            ) {
                let slide = &mut presentation.slides[idx];
                slide.shapes.extend(dyn_out.shapes);
                slide.animations.extend(dyn_out.animations);
                for (sid, name) in dyn_out.morph_names {
                    slide.shape_names.insert(sid, name);
                }
                if dyn_out.morph_transition_ms.is_some() || dyn_out.auto_advance_ms.is_some() {
                    let tr = slide
                        .transition
                        .get_or_insert_with(|| ibis_doc_model::model::Transition::new(""));
                    if let Some(dur) = dyn_out.morph_transition_ms {
                        tr.effect = "morph".to_owned();
                        tr.duration = dur;
                    }
                    if let Some(ms) = dyn_out.auto_advance_ms {
                        tr.after = Some(ms);
                    }
                }
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::Quiz => {
            if let Some(dyn_out) =
                super::dynamic_slides::build_quiz_shapes(frame, code, palette, fresh_shape_id)
            {
                let slide = &mut presentation.slides[idx];
                slide.shapes.extend(dyn_out.shapes);
                slide.animations.extend(dyn_out.animations);
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::Sankey => {
            if let Some(dyn_out) =
                super::dynamic_slides::build_sankey_shapes(frame, code, palette, fresh_shape_id)
            {
                let slide = &mut presentation.slides[idx];
                slide.shapes.extend(dyn_out.shapes);
                slide.animations.extend(dyn_out.animations);
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::Arch => {
            if let Some(dyn_out) = super::tech_slides::build_arch_shapes(
                frame,
                code,
                palette,
                ctx.icon_pack_dirs,
                ctx.in_memory_icons,
                presentation,
                fresh_shape_id,
            ) {
                let slide = &mut presentation.slides[idx];
                slide.shapes.extend(dyn_out.shapes);
                slide.animations.extend(dyn_out.animations);
                for (sid, name) in dyn_out.morph_names {
                    slide.shape_names.insert(sid, name);
                }
                if let Some(dur) = dyn_out.morph_transition_ms {
                    let tr = slide
                        .transition
                        .get_or_insert_with(|| ibis_doc_model::model::Transition::new(""));
                    tr.effect = "morph".to_owned();
                    tr.duration = dur;
                }
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::WordCloud => {
            if let Some(dyn_out) =
                super::dynamic_slides::build_wordcloud_shapes(frame, code, palette, fresh_shape_id)
            {
                let slide = &mut presentation.slides[idx];
                slide.shapes.extend(dyn_out.shapes);
                slide.animations.extend(dyn_out.animations);
                for (sid, name) in dyn_out.morph_names {
                    slide.shape_names.insert(sid, name);
                }
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::BarRaceFrame => {
            if let Some(dyn_out) = super::dynamic_slides::build_bar_race_frame_shapes(
                frame,
                code,
                palette,
                fresh_shape_id,
            ) {
                let slide = &mut presentation.slides[idx];
                slide.shapes.extend(dyn_out.shapes);
                slide.animations.extend(dyn_out.animations);
                for (sid, name) in dyn_out.morph_names {
                    slide.shape_names.insert(sid, name);
                }
                if dyn_out.morph_transition_ms.is_some() || dyn_out.auto_advance_ms.is_some() {
                    let tr = slide
                        .transition
                        .get_or_insert_with(|| ibis_doc_model::model::Transition::new(""));
                    if let Some(dur) = dyn_out.morph_transition_ms {
                        tr.effect = "morph".to_owned();
                        tr.duration = dur;
                    }
                    if let Some(ms) = dyn_out.auto_advance_ms {
                        tr.after = Some(ms);
                    }
                }
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::AnimatedChart => {
            if let Some(dyn_out) = super::dynamic_slides::build_animated_chart_shapes(
                frame,
                &meta.lang,
                code,
                palette,
                fresh_shape_id,
            ) {
                let slide = &mut presentation.slides[idx];
                slide.shapes.extend(dyn_out.shapes);
                slide.animations.extend(dyn_out.animations);
                for (sid, name) in dyn_out.morph_names {
                    slide.shape_names.insert(sid, name);
                }
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::OverviewSheet => {
            if let Some(shapes) = super::overview_sheet::build_overview_sheet_shapes(
                frame,
                code,
                ctx,
                presentation,
                source,
                fresh_shape_id,
            ) {
                presentation.slides[idx].shapes.extend(shapes);
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::EraTimeline => {
            if let Some(shapes) = super::dads_layouts::build_era_timeline_shapes(
                frame,
                code,
                ctx,
                fresh_shape_id,
            ) {
                presentation.slides[idx].shapes.extend(shapes);
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::AnnotatedImage => {
            if let Some(shapes) = super::dads_layouts::build_annotated_image_shapes(
                frame,
                code,
                ctx,
                presentation,
                fresh_shape_id,
            ) {
                presentation.slides[idx].shapes.extend(shapes);
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::Roadmap => {
            if let Some(shapes) =
                super::tech_slides::build_roadmap_shapes(frame, code, palette, fresh_shape_id)
            {
                presentation.slides[idx].shapes.extend(shapes);
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::Bitfield => {
            if let Some(shapes) =
                super::tech_slides::build_bitfield_shapes(frame, code, palette, fresh_shape_id)
            {
                presentation.slides[idx].shapes.extend(shapes);
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::Api => {
            if let Some(shapes) =
                super::tech_slides::build_api_shapes(frame, code, palette, fresh_shape_id)
            {
                presentation.slides[idx].shapes.extend(shapes);
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::Agenda => {
            if let Some(shapes) = super::tech_slides::build_agenda_shapes(
                frame,
                code,
                palette,
                ctx.pres_profile.agenda_style,
                fresh_shape_id,
            ) {
                presentation.slides[idx].shapes.extend(shapes);
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::Tree => {
            if let Some(shapes) =
                super::tech_slides::build_tree_shapes(frame, language, code, palette, fresh_shape_id)
            {
                presentation.slides[idx].shapes.extend(shapes);
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::Incident => {
            if let Some(shapes) =
                super::tech_slides::build_incident_shapes(frame, code, palette, fresh_shape_id)
            {
                presentation.slides[idx].shapes.extend(shapes);
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::Adr => {
            if let Some(shapes) =
                super::tech_slides::build_adr_shapes(frame, code, palette, fresh_shape_id)
            {
                presentation.slides[idx].shapes.extend(shapes);
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
        SlideVisualKind::Bench => {
            if let Some(shapes) =
                super::tech_slides::build_bench_shapes(frame, code, palette, fresh_shape_id)
            {
                presentation.slides[idx].shapes.extend(shapes);
            } else {
                push_fallback(presentation, fresh_shape_id);
            }
        }
    }
}

#[inline(never)]
pub(super) fn emit_visual_block(
    block: RichBlock<'_>,
    visual_frame: EmuRect,
    ctx: &AutoLayoutContext<'_>,
    presentation: &mut Presentation,
    source: &mut Source,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Result<(), crate::Error> {
    let idx = ctx.slide_index;
    match block {
        RichBlock::Table(tbl) => {
            let sid = fresh_shape_id();
            let slide_tbl = build_slide_table(
                tbl,
                visual_frame.width,
                visual_frame.height,
                ctx.palette,
                ctx.ds_theme,
                ctx.explicit_text,
            );
            let actual_h: Emu = slide_tbl.rows.iter().map(|r| r.height).sum::<Emu>().min(visual_frame.height);
            let frame = EmuRect::new(visual_frame.x, visual_frame.y, visual_frame.width, actual_h.max(300_000));
            presentation.slides[idx].shapes.push(Shape {
                id: sid,
                frame,
                rotation: 0,
                flip_h: false,
                flip_v: false,
                kind: ShapeKind::Table(Box::new(slide_tbl)),
                floating: None,
            });
        }
        RichBlock::Picture { media, size, alt_text } => {
            let sid = fresh_shape_id();
            let is_svg = presentation
                .media(media)
                .is_some_and(|m| m.format == ibis_doc_model::MediaFormat::Svg);
            let inner_frame = if ctx.palette.is_dark && is_svg {
                let pad = 100_000;
                EmuRect::new(
                    visual_frame.x + pad,
                    visual_frame.y + pad,
                    (visual_frame.width - pad * 2).max(200_000),
                    (visual_frame.height - pad * 2).max(200_000),
                )
            } else {
                visual_frame
            };
            let frame = fit_picture_in_rect(size, inner_frame, if is_svg { 2.2 } else { 1.0 });
            if ctx.palette.is_dark && is_svg {
                let pad = 80_000;
                let card_frame = EmuRect::new(
                    (frame.x - pad).max(visual_frame.x),
                    (frame.y - pad).max(visual_frame.y),
                    (frame.width + pad * 2).min(visual_frame.width),
                    (frame.height + pad * 2).min(visual_frame.height),
                );
                let backdrop = AutoShape::new(
                    Geometry::RoundRect { radius: 8_000 },
                    Fill::Solid(Color::opaque(Rgb(0xF8FAFC))),
                    Some(solid_stroke(ctx.palette.card_border, 9_525)),
                );
                presentation.slides[idx].shapes.push(Shape::new(
                    fresh_shape_id(),
                    card_frame,
                    ShapeKind::Auto(backdrop),
                ));
            }
            if !alt_text.title.is_empty() || !alt_text.description.is_empty() {
                presentation.slides[idx]
                    .shape_alt_texts
                    .insert(sid, alt_text.clone());
            }
            presentation.slides[idx]
                .shapes
                .push(make_picture_shape(sid, frame, media, alt_text));
        }
        RichBlock::Chart(src_chart) => {
            let src_chart = src_chart.as_ref();
            let chart_frame = if let Some(src_text) = src_chart.mermaid_source.as_str() {
                let meta = super::dads_layouts::parse_chart_overlay_meta(src_text);
                super::dads_layouts::emit_chart_overlay(
                    &meta,
                    visual_frame,
                    ctx,
                    presentation,
                    fresh_shape_id,
                )
            } else {
                visual_frame
            };
            let sid = fresh_shape_id();
            let kind = super::infer_new_chart_kind(src_chart);
            let mut chart_shape = source.new_chart_kind(
                presentation,
                ctx.slide_id,
                sid,
                chart_frame,
                kind,
            )?;
            if let ShapeKind::Chart(cbox) = &mut chart_shape.kind {
                let mut chart = (**cbox).clone();
                super::prepare_chart_group_sizes(&mut chart, src_chart);
                let is_mermaid = src_chart.mermaid_source.as_str().is_some();
                let chart_data = if is_mermaid {
                    crate::save::pptx_chart_data::workbook_from_mermaid_chart(src_chart)
                } else {
                    crate::save::pptx_chart_data::workbook_from_chart(src_chart)
                };
                if let Ok(chart_data) = chart_data
                    && let Ok(wb_pres) = crate::read(&chart_data.workbook)
                {
                    chart = crate::save::pptx_chart_data::chart_from_data(
                        &chart,
                        &wb_pres,
                        &chart_data.series,
                    );
                    chart.title = match (chart.title.take(), &src_chart.title) {
                        (Some(mut existing), Some(src_t)) => {
                            existing.text = src_t.text.clone();
                            existing.at = src_t.at;
                            Some(existing)
                        }
                        (_, other) => other.clone(),
                    };
                    super::apply_source_chart_formatting(&mut chart, src_chart);
                    source.set_chart_data(sid, chart.clone(), chart_data);
                }
                chart.mermaid_source = src_chart.mermaid_source.clone();
                *cbox = Box::new(chart);
            }
            if let ShapeKind::Chart(chart) = &chart_shape.kind
                && let Some(source_text) = chart.mermaid_source.as_str()
            {
                presentation.slides[idx].shape_alt_texts.insert(
                    sid,
                    AltText {
                        title: "__mermaid__".to_string(),
                        description: source_text.to_string(),
                    },
                );
            }
            presentation.slides[idx].shapes.push(chart_shape);
        }
        _ => {}
    }
    Ok(())
}

/// Place a full-bleed background picture behind all slide content with a
/// translucent dark scrim so foreground text remains legible.
fn apply_full_bg_with_scrim(
    slide: &mut ibis_doc_model::Slide,
    slide_size: EmuSize,
    media: MediaId,
    alt_text: &AltText,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) {
    let full_rect = EmuRect::new(0, 0, slide_size.width, slide_size.height);
    // Ensure foreground text on top of the scrim has light high-contrast color
    for sh in &mut slide.shapes {
        if let Some(body) = super::shape_text_body_mut(&mut sh.kind) {
            for p in &mut body.paragraphs {
                for r in &mut p.runs {
                    r.style.color = Some(Rgb::WHITE);
                }
            }
        }
    }
    let pic = make_picture_shape(fresh_shape_id(), full_rect, media, alt_text);
    let scrim = Shape::new(
        fresh_shape_id(),
        full_rect,
        ShapeKind::Auto(AutoShape::new(
            Geometry::Rect,
            Fill::Solid(Color {
                rgb: Rgb(0x0F172A),
                alpha: ibis_doc_model::Alpha::from_u8(145),
                theme: None,
            }),
            None,
        )),
    );
    slide.shapes.insert(0, pic);
    slide.shapes.insert(1, scrim);
}

