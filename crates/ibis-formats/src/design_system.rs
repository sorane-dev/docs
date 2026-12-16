// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Design-system resolution, token loading, and DADS CSS token import for Markdown single-source generation.
//!
//! ## Folder convention
//!
//! A design system is stored in a directory named `<name>` under `DesignSystems/`, resolved in order:
//! 1. **Project folder**: `<project-dir>/DesignSystems/<name>/` (inside the opened project/document directory,
//!    so teams can Git-manage design systems alongside their Markdown documents).
//! 2. **System folder**: `<app-data>/ibisOffice/DesignSystems/<name>/` (sibling to `ChartTemplates/`,
//!    overridable via `IBIS_DATA_DIR`).
//!
//! Each `<name>/` directory contains:
//! - `tokens.yaml` (required): colours, fonts, typography scale, spacing, and optional PPTX `slide_size`.
//! - `layouts.yaml` (optional, format-only in this increment): named slide layout declarations.
//! - `styles.yaml` (optional, format-only in this increment): DOCX style mapping declarations.
//! - `base.pptx` / `base.docx` (optional, allowed to exist; not applied as generation bases in this increment).
//!
//! ## DADS importer input format choice
//!
//! The Digital Agency Design System (DADS, `digital-go-jp/design-tokens`, MIT) authors tokens in
//! Tokens Studio JSON and publishes Style Dictionary-built CSS custom properties (`tokens.css` /
//! `tokens-simple.css`) in `@digital-go-jp/design-tokens` (v2.1.0).
//!
//! **Chosen format: built CSS custom properties (`tokens.css` / `tokens-simple.css`).**
//!
//! **Rationale:**
//! - Style Dictionary has already flattened the multi-file Tokens Studio hierarchy and resolved alias
//!   chains (`{color.primitive.blue.900}` → concrete CSS values), avoiding a brittle re-implementation
//!   of Tokens Studio's `$themes.json` / `$metadata.json` merge semantics.
//! - Parsing CSS custom properties (`--name: value;`, including `var(--...)` references) requires zero
//!   extra crate dependencies and accepts a single self-contained file directly from the published npm
//!   package without Figma or Node build tooling.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use ibis_doc_model::{
    EMU_PER_MM, EMU_PER_POINT as EMU_PER_PT, Emu, EmuSize, FlowStyle, FlowStyles, FontSet,
    LineHeight, ParaFormat, Rgb, RunFormat, StyleKind, ThemeFonts, UnitlessLength,
    parse_length_emu,
};
use serde::Deserialize;

use crate::Error;

/// Directory name holding design systems in both project folders and `<app-data>/ibisOffice/`.
pub const DESIGN_SYSTEMS_DIR_NAME: &str = "DesignSystems";
pub const TOKENS_FILE_NAME: &str = "tokens.yaml";
pub const LAYOUTS_FILE_NAME: &str = "layouts.yaml";
pub const STYLES_FILE_NAME: &str = "styles.yaml";
pub const BASE_PPTX_FILE_NAME: &str = "base.pptx";
pub const BASE_DOCX_FILE_NAME: &str = "base.docx";

/// Where a design system was discovered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesignSystemScope {
    Project,
    System,
}

/// Summary entry returned when scanning available design systems.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesignSystemInfo {
    pub name: String,
    pub path: PathBuf,
    pub scope: DesignSystemScope,
}

/// Metadata recording the origin of an imported token set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct TokenSourceMeta {
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub package: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// Colour tokens in `tokens.yaml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct ColorTokens {
    #[serde(default)]
    pub primary: Option<String>,
    #[serde(default)]
    pub secondary: Option<String>,
    #[serde(default)]
    pub surface: Option<String>,
    #[serde(default)]
    pub surface_subtle: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub text_muted: Option<String>,
    #[serde(default)]
    pub link: Option<String>,
    #[serde(default)]
    pub visited_link: Option<String>,
    /// Optional semantic status colours for callouts, alerts, and status badges.
    #[serde(default)]
    pub info: Option<String>,
    #[serde(default)]
    pub success: Option<String>,
    #[serde(default)]
    pub warning: Option<String>,
    #[serde(default)]
    pub danger: Option<String>,
    /// Ordered accent palette mapped to OOXML `accent1`..`accent6`.
    #[serde(default)]
    pub accents: Vec<String>,
    /// Optional chart series colour sequence override (falls back to `accents`).
    #[serde(default)]
    pub chart: Vec<String>,
}

/// Resolved semantic status colours (info / success / warning / danger) derived from design tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SemanticColors {
    pub info: Rgb,
    pub success: Rgb,
    pub warning: Rgb,
    pub danger: Rgb,
}

impl SemanticColors {
    pub fn from_primary(primary: Rgb) -> Self {
        Self {
            info: primary,
            success: Rgb(0x197A4B),
            warning: Rgb(0xB45309),
            danger: Rgb(0xC62828),
        }
    }
}

/// Typography size scale (values in points; YAML also accepts `pt`, `px`, `rem` strings).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct TypeScaleTokens {
    #[serde(default, deserialize_with = "de_opt_pt")]
    pub body: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_pt")]
    pub h1: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_pt")]
    pub h2: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_pt")]
    pub h3: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_pt")]
    pub h4: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_pt")]
    pub h5: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_pt")]
    pub h6: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_pt")]
    pub slide_cover_title: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_pt")]
    pub slide_title: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_pt")]
    pub slide_body: Option<f64>,
}

/// Typography tokens in `tokens.yaml`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct TypographyTokens {
    #[serde(default)]
    pub font_family: Option<String>,
    #[serde(default)]
    pub heading_font_family: Option<String>,
    #[serde(default)]
    pub east_asian_font: Option<String>,
    #[serde(default)]
    pub mono_font_family: Option<String>,
    #[serde(default)]
    pub sizes: TypeScaleTokens,
    #[serde(default)]
    pub line_height: Option<f64>,
}

/// Spacing tokens in `tokens.yaml` (points; YAML also accepts `pt`, `px`, `rem`, `mm` strings).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct SpacingTokens {
    #[serde(default, deserialize_with = "de_opt_pt")]
    pub paragraph_after: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_pt")]
    pub heading_before: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_pt")]
    pub heading_after: Option<f64>,
    #[serde(default, deserialize_with = "de_pt_map")]
    pub scale: BTreeMap<String, f64>,
}

/// Optional PPTX slide size token in `tokens.yaml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct SlideSizeToken {
    /// Preset aspect ratio: `"16:9"` (widescreen) or `"4:3"` (standard).
    #[serde(default)]
    pub preset: Option<String>,
    /// Explicit width (e.g. `"338.67mm"`, `"13.333in"`, `"960pt"`, or EMU integer).
    #[serde(default, deserialize_with = "de_opt_string_or_number")]
    pub width: Option<String>,
    /// Explicit height (e.g. `"190.5mm"`, `"7.5in"`, `"540pt"`, or EMU integer).
    #[serde(default, deserialize_with = "de_opt_string_or_number")]
    pub height: Option<String>,
}

/// Optional classification label template & badge style defaults in `tokens.yaml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct ClassificationLabelTokens {
    /// Optional classification profile name (`nco-gov`, `corporate`, `tlp`, or custom).
    #[serde(default)]
    pub profile: Option<String>,
    /// Visual placement mode (`auto`, `badge`, `header`, `footer`, `header_and_footer`, `metadata_only`, `none`).
    #[serde(default)]
    pub placement: Option<String>,
    /// Whether to display the classification badge on cover/title slides (default `true`).
    #[serde(default)]
    pub show_on_cover: Option<bool>,
    /// Optional header template string supporting `{sensitivity}`, `{tags}`, `{distribution_scope}`, `{distribution_purpose}`, etc.
    #[serde(default)]
    pub header_template: Option<String>,
    /// Optional footer template string supporting `{sensitivity}`, `{tags}`, `{distribution_scope}`, `{distribution_purpose}`, etc.
    #[serde(default)]
    pub footer_template: Option<String>,
    /// Optional per-level badge background hex color overrides (`restricted`, `confidential`, `internal`, `public`).
    #[serde(default)]
    pub badge_colors: BTreeMap<String, String>,
    /// Optional organization-specific classification/restriction tag definitions.
    #[serde(default)]
    pub tags: Vec<crate::classification_taxonomy::TagDefinition>,
}

/// Resolved classification label theme style derived from [`ClassificationLabelTokens`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClassificationThemeStyle {
    pub profile: Option<String>,
    pub placement: Option<crate::sensitivity::LabelPlacement>,
    pub show_on_cover: Option<bool>,
    pub header_template: Option<String>,
    pub footer_template: Option<String>,
    pub badge_bg_overrides: BTreeMap<crate::sensitivity::SensitivityLevel, Rgb>,
    pub custom_tags: Vec<crate::classification_taxonomy::TagDefinition>,
}

/// Full `tokens.yaml` payload.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct DesignTokens {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub source: Option<TokenSourceMeta>,
    #[serde(default)]
    pub colors: ColorTokens,
    #[serde(default)]
    pub typography: TypographyTokens,
    #[serde(default)]
    pub spacing: SpacingTokens,
    #[serde(default)]
    pub slide_size: Option<SlideSizeToken>,
    #[serde(default)]
    pub classification: Option<ClassificationLabelTokens>,
}

/// Cover-page decorative accent style for templated DOCX documents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverAccentStyle {
    /// DS-671.1-inspired vertical white-to-primary gradient graphic with organic dither at bottom.
    #[default]
    BottomGradientDither,
    /// Full-width solid brand bar along the top of the cover page (GOV.UK / Material style).
    TopSolidBar,
    /// Vertical primary accent stripe on the left side of the cover header block (USWDS / Carbon style).
    LeftAccentStripe,
    /// Clean horizontal accent rule below the cover metadata block (Academic / Minimal style).
    MinimalRule,
    /// No cover accent graphic.
    None,
}

/// Chapter heading (H1) decorative layout style for templated DOCX documents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChapterHeadingStyle {
    /// DS-671.1-inspired oversized chapter numeral stacked above the bold chapter title.
    #[default]
    OversizedNumeralStack,
    /// Bold chapter title underlined with a solid primary accent rule (GOV.UK / USWDS style).
    BottomRule,
    /// Bold chapter title with a vertical primary accent bar on the left (Carbon style).
    LeftAccentBar,
    /// Clean typographic chapter heading without extra borders.
    Plain,
}

/// Section heading (H2) rule style for templated DOCX documents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionRuleStyle {
    /// DS-671.1 signature dotted primary rule above H2.
    #[default]
    TopDotted,
    /// Solid primary rule above H2.
    TopSolid,
    /// Subtle solid rule below H2.
    BottomThin,
    /// No border rule on H2.
    None,
}

/// Visual styling preset for Markdown tables in templated DOCX documents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableVisualStyle {
    /// Subtle primary-tinted header with bold primary text and 1.5pt primary bottom accent line.
    #[default]
    TintHeaderAccentBottom,
    /// High-contrast solid primary header with white bold text (GOV.UK / Carbon style).
    SolidHeader,
    /// Clean booktabs-style horizontal rules only without vertical borders (Academic / Editorial style).
    MinimalHorizontal,
}

/// Optional visible disclosure in a document template.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiDisclosurePlacement {
    Cover,
    Colophon,
    Footer,
}

/// Declarative DOCX document template profile in `styles.yaml` (`document:` section).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct DocumentProfileConfig {
    pub ai_disclosure_placement: Option<AiDisclosurePlacement>,
    #[serde(default)]
    pub cover_accent: Option<CoverAccentStyle>,
    #[serde(default)]
    pub chapter_heading: Option<ChapterHeadingStyle>,
    #[serde(default)]
    pub section_rule: Option<SectionRuleStyle>,
    #[serde(default)]
    pub table_style: Option<TableVisualStyle>,
    #[serde(default)]
    pub toc_title: Option<String>,
    #[serde(default)]
    pub footer_page_prefix: Option<String>,
    #[serde(default)]
    pub margin_top_mm: Option<f64>,
    #[serde(default)]
    pub margin_bottom_mm: Option<f64>,
    #[serde(default)]
    pub margin_left_mm: Option<f64>,
    #[serde(default)]
    pub margin_right_mm: Option<f64>,
    #[serde(default)]
    pub body_size_pt: Option<f64>,
    #[serde(default)]
    pub line_height: Option<f64>,
    /// Optional relative path (inside the design system directory) to a cover logo image (PNG/JPEG).
    #[serde(default)]
    pub cover_logo: Option<String>,
    /// Optional cover logo display height in millimetres (default 12mm).
    #[serde(default)]
    pub cover_logo_height_mm: Option<f64>,
    /// Optional relative path (inside the design system directory) to a custom cover bottom/accent graphic (PNG/JPEG).
    #[serde(default)]
    pub cover_background: Option<String>,
}

/// Resolved DOCX document template profile combining built-in preset defaults and `styles.yaml` overrides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentTemplateProfile {
    pub ai_disclosure_placement: Option<AiDisclosurePlacement>,
    pub cover_accent: CoverAccentStyle,
    pub chapter_heading: ChapterHeadingStyle,
    pub section_rule: SectionRuleStyle,
    pub table_style: TableVisualStyle,
    pub toc_title: String,
    pub footer_page_prefix: String,
    pub margin_top_emu: Emu,
    pub margin_bottom_emu: Emu,
    pub margin_left_emu: Emu,
    pub margin_right_emu: Emu,
    pub body_size_hp: u32,
    pub line_height_240: u32,
    pub line_height_explicit: bool,
    pub cover_logo: Option<PathBuf>,
    pub cover_logo_height_emu: Emu,
    pub cover_background: Option<PathBuf>,
}

impl Default for DocumentTemplateProfile {
    fn default() -> Self {
        Self::for_preset("dads")
    }
}

impl DocumentTemplateProfile {
    /// Built-in document template profile tailored to each design system preset.
    pub fn for_preset(name: &str) -> Self {
        let mm = |v: f64| -> Emu { (v * EMU_PER_MM as f64).round() as Emu };
        let default_logo_h = mm(12.0);
        match name.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "dads" | "digital-agency" => Self {
                cover_accent: CoverAccentStyle::BottomGradientDither,
                chapter_heading: ChapterHeadingStyle::OversizedNumeralStack,
                section_rule: SectionRuleStyle::TopDotted,
                table_style: TableVisualStyle::TintHeaderAccentBottom,
                toc_title: "CONTENTS".to_string(),
                footer_page_prefix: "page ".to_string(),
                margin_top_emu: mm(18.0),
                margin_bottom_emu: mm(22.0),
                margin_left_emu: mm(18.0),
                margin_right_emu: mm(18.0),
                body_size_hp: 950,
                // Word applies 1.3x lead to East Asian fonts on top of `w:line`; keep 1.0x (240) to avoid double scaling.
                line_height_240: 240,
                line_height_explicit: false,
                cover_logo: None,
                cover_logo_height_emu: default_logo_h,
                cover_background: None,
                ai_disclosure_placement: None,
            },
            "gov-uk" | "govuk" => Self {
                cover_accent: CoverAccentStyle::TopSolidBar,
                chapter_heading: ChapterHeadingStyle::BottomRule,
                section_rule: SectionRuleStyle::BottomThin,
                table_style: TableVisualStyle::SolidHeader,
                toc_title: "Contents".to_string(),
                footer_page_prefix: "Page ".to_string(),
                margin_top_emu: mm(22.0),
                margin_bottom_emu: mm(22.0),
                margin_left_emu: mm(20.0),
                margin_right_emu: mm(20.0),
                body_size_hp: 1050,
                line_height_240: 348,
                line_height_explicit: false,
                cover_logo: None,
                cover_logo_height_emu: default_logo_h,
                cover_background: None,
                ai_disclosure_placement: None,
            },
            "uswds" => Self {
                cover_accent: CoverAccentStyle::LeftAccentStripe,
                chapter_heading: ChapterHeadingStyle::BottomRule,
                section_rule: SectionRuleStyle::TopSolid,
                table_style: TableVisualStyle::TintHeaderAccentBottom,
                toc_title: "Contents".to_string(),
                footer_page_prefix: "Page ".to_string(),
                margin_top_emu: mm(22.0),
                margin_bottom_emu: mm(22.0),
                margin_left_emu: mm(20.0),
                margin_right_emu: mm(20.0),
                body_size_hp: 1000,
                line_height_240: 348,
                line_height_explicit: false,
                cover_logo: None,
                cover_logo_height_emu: default_logo_h,
                cover_background: None,
                ai_disclosure_placement: None,
            },
            "carbon" => Self {
                cover_accent: CoverAccentStyle::LeftAccentStripe,
                chapter_heading: ChapterHeadingStyle::LeftAccentBar,
                section_rule: SectionRuleStyle::TopSolid,
                table_style: TableVisualStyle::SolidHeader,
                toc_title: "Contents".to_string(),
                footer_page_prefix: String::new(),
                margin_top_emu: mm(20.0),
                margin_bottom_emu: mm(20.0),
                margin_left_emu: mm(18.0),
                margin_right_emu: mm(18.0),
                body_size_hp: 950,
                line_height_240: 348,
                line_height_explicit: false,
                cover_logo: None,
                cover_logo_height_emu: default_logo_h,
                cover_background: None,
                ai_disclosure_placement: None,
            },
            "material" | "m3" => Self {
                cover_accent: CoverAccentStyle::TopSolidBar,
                chapter_heading: ChapterHeadingStyle::Plain,
                section_rule: SectionRuleStyle::BottomThin,
                table_style: TableVisualStyle::TintHeaderAccentBottom,
                toc_title: "Contents".to_string(),
                footer_page_prefix: String::new(),
                margin_top_emu: mm(22.0),
                margin_bottom_emu: mm(22.0),
                margin_left_emu: mm(20.0),
                margin_right_emu: mm(20.0),
                body_size_hp: 1000,
                line_height_240: 348,
                line_height_explicit: false,
                cover_logo: None,
                cover_logo_height_emu: default_logo_h,
                cover_background: None,
                ai_disclosure_placement: None,
            },
            "academic" | "editorial" => Self {
                cover_accent: CoverAccentStyle::MinimalRule,
                chapter_heading: ChapterHeadingStyle::BottomRule,
                section_rule: SectionRuleStyle::None,
                table_style: TableVisualStyle::MinimalHorizontal,
                toc_title: "Table of Contents".to_string(),
                footer_page_prefix: String::new(),
                margin_top_emu: mm(25.0),
                margin_bottom_emu: mm(25.0),
                margin_left_emu: mm(22.0),
                margin_right_emu: mm(22.0),
                body_size_hp: 1050,
                line_height_240: 360,
                line_height_explicit: false,
                cover_logo: None,
                cover_logo_height_emu: default_logo_h,
                cover_background: None,
                ai_disclosure_placement: None,
            },
            _ => Self {
                cover_accent: CoverAccentStyle::MinimalRule,
                chapter_heading: ChapterHeadingStyle::BottomRule,
                section_rule: SectionRuleStyle::TopSolid,
                table_style: TableVisualStyle::TintHeaderAccentBottom,
                toc_title: "CONTENTS".to_string(),
                footer_page_prefix: "page ".to_string(),
                margin_top_emu: mm(22.0),
                margin_bottom_emu: mm(22.0),
                margin_left_emu: mm(18.0),
                margin_right_emu: mm(18.0),
                body_size_hp: 1000,
                line_height_240: 360,
                line_height_explicit: false,
                cover_logo: None,
                cover_logo_height_emu: default_logo_h,
                cover_background: None,
                ai_disclosure_placement: None,
            },
        }
    }

    /// Overlay declarative overrides from `styles.yaml`, resolving relative asset paths against `root`.
    pub fn apply_override_with_root(
        &mut self,
        cfg: &DocumentProfileConfig,
        root: &Path,
    ) -> Result<(), Error> {
        if let Some(placement) = cfg.ai_disclosure_placement {
            self.ai_disclosure_placement = Some(placement);
        }
        if let Some(v) = cfg.cover_accent {
            self.cover_accent = v;
        }
        if let Some(v) = cfg.chapter_heading {
            self.chapter_heading = v;
        }
        if let Some(v) = cfg.section_rule {
            self.section_rule = v;
        }
        if let Some(v) = cfg.table_style {
            self.table_style = v;
        }
        if let Some(v) = cfg.toc_title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            self.toc_title = v.to_string();
        }
        if let Some(v) = &cfg.footer_page_prefix {
            self.footer_page_prefix = v.clone();
        }
        if let Some(v) = cfg.margin_top_mm.filter(|&m| m >= 5.0 && m <= 60.0) {
            self.margin_top_emu = (v * EMU_PER_MM as f64).round() as Emu;
        }
        if let Some(v) = cfg.margin_bottom_mm.filter(|&m| m >= 5.0 && m <= 60.0) {
            self.margin_bottom_emu = (v * EMU_PER_MM as f64).round() as Emu;
        }
        if let Some(v) = cfg.margin_left_mm.filter(|&m| m >= 5.0 && m <= 60.0) {
            self.margin_left_emu = (v * EMU_PER_MM as f64).round() as Emu;
        }
        if let Some(v) = cfg.margin_right_mm.filter(|&m| m >= 5.0 && m <= 60.0) {
            self.margin_right_emu = (v * EMU_PER_MM as f64).round() as Emu;
        }
        if let Some(v) = cfg.body_size_pt.filter(|&p| p >= 6.0 && p <= 24.0) {
            self.body_size_hp = (v * 100.0).round() as u32;
        }
        if let Some(v) = cfg.line_height.filter(|&l| l >= 1.0 && l <= 3.0) {
            self.line_height_240 = (v * 240.0).round() as u32;
            self.line_height_explicit = true;
        }
        if let Some(h) = cfg.cover_logo_height_mm.filter(|&mm| mm >= 4.0 && mm <= 40.0) {
            self.cover_logo_height_emu = (h * EMU_PER_MM as f64).round() as Emu;
        }
        if let Some(rel) = cfg.cover_logo.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            self.cover_logo = Some(resolve_design_system_asset(root, rel, "styles.yaml:document.cover_logo")?);
        }
        if let Some(rel) = cfg.cover_background.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            self.cover_background = Some(resolve_design_system_asset(
                root,
                rel,
                "styles.yaml:document.cover_background",
            )?);
        }
        Ok(())
    }
}

/// Cover slide layout style for PPTX presentations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlideCoverStyle {
    #[default]
    Centered,
    SplitBand,
}

/// Section divider slide layout style for PPTX presentations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlideSectionStyle {
    #[default]
    Centered,
    WarmBand,
}

/// Content slide chrome decoration style for PPTX presentations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlideContentChrome {
    #[default]
    Underline,
    DadsEditorial,
}

/// Backcover slide layout style for PPTX presentations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlideBackcoverStyle {
    #[default]
    Minimal,
    BottomGradient,
}

/// Agenda slide visual style for `<!-- _agenda -->` / ```` ```agenda ````.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlideAgendaStyle {
    #[default]
    PillCards,
    DadsCircles,
}

/// Declarative PPTX presentation template profile in `layouts.yaml` (`presentation:` section).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct PresentationProfileConfig {
    #[serde(default)]
    pub show_doc_number_badge: Option<bool>,
    #[serde(default)]
    pub show_normative_badge: Option<bool>,
    #[serde(default)]
    pub show_draft_badge: Option<bool>,
    #[serde(default)]
    pub footer_doc_title: Option<bool>,
    /// Optional relative path (inside the design system directory) to a cover logo image (PNG/JPEG).
    #[serde(default)]
    pub cover_logo: Option<String>,
    #[serde(default)]
    pub cover_style: Option<SlideCoverStyle>,
    #[serde(default)]
    pub section_style: Option<SlideSectionStyle>,
    #[serde(default)]
    pub content_chrome: Option<SlideContentChrome>,
    #[serde(default)]
    pub backcover_style: Option<SlideBackcoverStyle>,
    #[serde(default)]
    pub agenda_style: Option<SlideAgendaStyle>,
    #[serde(default)]
    pub surface_warm: Option<String>,
}

/// Resolved PPTX presentation template profile combining defaults and `layouts.yaml` overrides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentationTemplateProfile {
    pub show_doc_number_badge: bool,
    pub show_normative_badge: bool,
    pub show_draft_badge: bool,
    pub footer_doc_title: bool,
    pub cover_logo: Option<PathBuf>,
    pub cover_style: SlideCoverStyle,
    pub section_style: SlideSectionStyle,
    pub content_chrome: SlideContentChrome,
    pub backcover_style: SlideBackcoverStyle,
    pub agenda_style: SlideAgendaStyle,
    pub surface_warm: Rgb,
}

impl Default for PresentationTemplateProfile {
    fn default() -> Self {
        Self {
            show_doc_number_badge: true,
            show_normative_badge: true,
            show_draft_badge: true,
            footer_doc_title: true,
            cover_logo: None,
            cover_style: SlideCoverStyle::Centered,
            section_style: SlideSectionStyle::Centered,
            content_chrome: SlideContentChrome::Underline,
            backcover_style: SlideBackcoverStyle::Minimal,
            agenda_style: SlideAgendaStyle::PillCards,
            surface_warm: Rgb(0xF3EEE5),
        }
    }
}

impl PresentationTemplateProfile {
    /// Built-in presentation chrome profile tailored to each design system preset.
    pub fn for_preset(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "dads" | "digital-agency" => Self {
                cover_style: SlideCoverStyle::SplitBand,
                section_style: SlideSectionStyle::WarmBand,
                content_chrome: SlideContentChrome::DadsEditorial,
                backcover_style: SlideBackcoverStyle::BottomGradient,
                agenda_style: SlideAgendaStyle::DadsCircles,
                surface_warm: Rgb(0xF3EEE5),
                ..Self::default()
            },
            _ => Self::default(),
        }
    }

    pub fn apply_override_with_root(
        &mut self,
        cfg: &PresentationProfileConfig,
        root: &Path,
    ) -> Result<(), Error> {
        if let Some(v) = cfg.show_doc_number_badge {
            self.show_doc_number_badge = v;
        }
        if let Some(v) = cfg.show_normative_badge {
            self.show_normative_badge = v;
        }
        if let Some(v) = cfg.show_draft_badge {
            self.show_draft_badge = v;
        }
        if let Some(v) = cfg.footer_doc_title {
            self.footer_doc_title = v;
        }
        if let Some(rel) = cfg.cover_logo.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            self.cover_logo = Some(resolve_design_system_asset(
                root,
                rel,
                "layouts.yaml:presentation.cover_logo",
            )?);
        }
        if let Some(v) = cfg.cover_style {
            self.cover_style = v;
        }
        if let Some(v) = cfg.section_style {
            self.section_style = v;
        }
        if let Some(v) = cfg.content_chrome {
            self.content_chrome = v;
        }
        if let Some(v) = cfg.backcover_style {
            self.backcover_style = v;
        }
        if let Some(v) = cfg.agenda_style {
            self.agenda_style = v;
        }
        if let Some(hex) = cfg.surface_warm.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            self.surface_warm = parse_hex_color(hex).ok_or_else(|| {
                Error::new(format!(
                    "layouts.yaml:presentation.surface_warm の色指定が不正です: '{hex}'"
                ))
            })?;
        }
        Ok(())
    }
}

fn resolve_design_system_asset(root: &Path, rel: &str, field: &str) -> Result<PathBuf, Error> {
    let p = Path::new(rel);
    if p.is_absolute()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::RootDir))
    {
        return Err(Error::new(format!(
            "{field} のパスはデザインシステムディレクトリ内の相対パスで指定してください: '{rel}'"
        )));
    }
    let full = root.join(p);
    if !full.is_file() {
        return Err(Error::new(format!(
            "{field} で指定されたアセットが見つかりません: {}",
            full.display()
        )));
    }
    Ok(full)
}

/// Slide layout declaration entry (`layouts.yaml`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct LayoutEntry {
    pub name: String,
    #[serde(default)]
    pub master_layout: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

/// `layouts.yaml` schema (supports slide layout declarations and optional `presentation:` template profile).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct LayoutsConfig {
    #[serde(default)]
    pub layouts: Vec<LayoutEntry>,
    #[serde(default)]
    pub presentation: Option<PresentationProfileConfig>,
}

/// DOCX style mapping entry (`styles.yaml`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct StyleMappingEntry {
    #[serde(default)]
    pub docx_style: Option<String>,
    #[serde(default)]
    pub based_on: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

/// `styles.yaml` schema (supports DOCX style mappings and optional `document:` template profile).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct StylesConfig {
    #[serde(default)]
    pub styles: BTreeMap<String, StyleMappingEntry>,
    #[serde(default)]
    pub document: Option<DocumentProfileConfig>,
}

/// A resolved, loaded design system directory.
#[derive(Clone, Debug, PartialEq)]
pub struct DesignSystem {
    pub name: String,
    pub root: PathBuf,
    pub scope: DesignSystemScope,
    pub tokens: DesignTokens,
    /// Loaded from `layouts.yaml` if present.
    pub layouts: Option<LayoutsConfig>,
    /// Loaded from `styles.yaml` if present.
    pub styles: Option<StylesConfig>,
    /// Path to optional `base.pptx` if present (not applied as a generation base in this increment).
    pub base_pptx: Option<PathBuf>,
    /// Path to optional `base.docx` if present (not applied as a generation base in this increment).
    pub base_docx: Option<PathBuf>,
}

/// Concrete OOXML theme, DOCX style, PPTX typography, and chart colour values derived from [`DesignTokens`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesignSystemTheme {
    /// OOXML 12-slot theme colour scheme sorted by scheme name (`accent1`..`accent6`, `dk1`, `dk2`, `folHlink`, `hlink`, `lt1`, `lt2`).
    pub theme_colors: Vec<(String, Rgb)>,
    /// OOXML theme fonts (`majorFont` / `minorFont`).
    pub theme_fonts: ThemeFonts,
    /// Ordered 6-colour sequence used for chart series (`accent1`..`accent6`).
    pub chart_colors: Vec<Rgb>,
    pub primary: Rgb,
    pub secondary: Rgb,
    pub text: Rgb,
    pub surface: Rgb,
    pub surface_subtle: Rgb,
    pub semantic: SemanticColors,
    pub body_font: Option<String>,
    pub heading_font: Option<String>,
    pub east_asian_font: Option<String>,
    /// Body text size in hundredths of a point.
    pub body_size_hp: u32,
    /// Heading H1..H6 sizes in hundredths of a point.
    pub heading_sizes_hp: [u32; 6],
    /// Slide cover (first slide) title size in hundredths of a point.
    pub slide_cover_title_hp: u32,
    /// Slide content title size in hundredths of a point.
    pub slide_title_hp: u32,
    /// Slide body text size in hundredths of a point.
    pub slide_body_hp: u32,
    pub line_height: Option<LineHeight>,
    pub paragraph_after: Option<Emu>,
    pub heading_before: Option<Emu>,
    pub heading_after: Option<Emu>,
    pub slide_size: Option<EmuSize>,
    pub classification: Option<ClassificationThemeStyle>,
    /// Resolved DOCX document template profile (built-in preset + optional `styles.yaml` overrides).
    pub document_profile: Option<DocumentTemplateProfile>,
    /// Resolved PPTX presentation template profile (defaults + optional `layouts.yaml` overrides).
    pub presentation_profile: Option<PresentationTemplateProfile>,
}

// ============================================================================
// Folder discovery & resolution
// ============================================================================

/// Returns the default system design-systems directory (`<app-data>/ibisOffice/DesignSystems`),
/// mirroring `ibis_office_base::app_data::base()` (`IBIS_DATA_DIR` first, then platform data dir).
#[cfg(not(target_family = "wasm"))]
pub fn default_system_dir() -> Option<PathBuf> {
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = env("IBIS_DATA_DIR").or_else(|| {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            env("HOME").map(|home| home.join("Library/Application Support"))
        }
        #[cfg(target_os = "windows")]
        {
            env("APPDATA")
        }
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "windows")))]
        {
            env("XDG_DATA_HOME").or_else(|| env("HOME").map(|home| home.join(".local/share")))
        }
    })?;
    Some(base.join("ibisOffice").join(DESIGN_SYSTEMS_DIR_NAME))
}

#[cfg(target_family = "wasm")]
pub fn default_system_dir() -> Option<PathBuf> {
    None
}

/// Validates a design system name so it cannot escape `DesignSystems/`.
pub fn validate_name(name: &str) -> Result<&str, Error> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|', '\0'])
    {
        return Err(Error::new(format!(
            "無効なデザインシステム名です (invalid design system name): '{name}'"
        )));
    }
    Ok(trimmed)
}

/// Resolves a design system folder by name: project `<project_dir>/DesignSystems/<name>/` first,
/// then system `<system_dir>/<name>/` (defaulting to [`default_system_dir`]).
///
/// Never falls back to a default design; if unresolved, returns an error listing every searched path.
#[cfg(not(target_family = "wasm"))]
pub fn resolve_dir(
    name: &str,
    project_dir: Option<&Path>,
    system_dir: Option<&Path>,
) -> Result<(PathBuf, DesignSystemScope), Error> {
    let name = validate_name(name)?;
    let mut searched: Vec<(PathBuf, DesignSystemScope)> = Vec::new();
    if let Some(proj) = project_dir {
        searched.push((proj.join(DESIGN_SYSTEMS_DIR_NAME).join(name), DesignSystemScope::Project));
    }
    let effective_system = system_dir.map(Path::to_path_buf).or_else(default_system_dir);
    if let Some(sys) = effective_system {
        let candidate = sys.join(name);
        if !searched.iter().any(|(p, _)| p == &candidate) {
            searched.push((candidate, DesignSystemScope::System));
        }
    }

    for (candidate, scope) in &searched {
        if candidate.is_dir() {
            return Ok((candidate.clone(), *scope));
        }
    }

    let locations = if searched.is_empty() {
        "(検索可能な場所がありません / no search directories configured)".to_string()
    } else {
        searched
            .iter()
            .map(|(p, _)| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    Err(Error::new(format!(
        "デザインシステム '{name}' が見つかりません (design system '{name}' not found). 検索した場所 (searched): {locations}"
    )))
}

#[cfg(target_family = "wasm")]
pub fn resolve_dir(
    name: &str,
    _project_dir: Option<&Path>,
    _system_dir: Option<&Path>,
) -> Result<(PathBuf, DesignSystemScope), Error> {
    let name = validate_name(name)?;
    Err(Error::new(format!(
        "デザインシステム '{name}' はこの環境（WASM）のファイルシステムから読み込めません"
    )))
}

/// Scans project and system `DesignSystems/` folders in `ChartTemplates`-style, returning sorted entries
/// with project-level design systems taking precedence over system-level ones of the same name.
#[cfg(not(target_family = "wasm"))]
pub fn list(project_dir: Option<&Path>, system_dir: Option<&Path>) -> Vec<DesignSystemInfo> {
    let mut roots: Vec<(PathBuf, DesignSystemScope)> = Vec::new();
    if let Some(proj) = project_dir {
        roots.push((proj.join(DESIGN_SYSTEMS_DIR_NAME), DesignSystemScope::Project));
    }
    if let Some(sys) = system_dir.map(Path::to_path_buf).or_else(default_system_dir) {
        if !roots.iter().any(|(p, _)| p == &sys) {
            roots.push((sys, DesignSystemScope::System));
        }
    }

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (root, scope) in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                continue;
            };
            if validate_name(&name).is_err() || !path.join(TOKENS_FILE_NAME).is_file() {
                continue;
            }
            if seen.insert(name.clone()) {
                out.push(DesignSystemInfo { name, path, scope });
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

#[cfg(target_family = "wasm")]
pub fn list(_project_dir: Option<&Path>, _system_dir: Option<&Path>) -> Vec<DesignSystemInfo> {
    Vec::new()
}

impl DesignSystem {
    /// Parses a single-file brand / design-system YAML (either full `DesignTokens` YAML
    /// or concise flat shorthand: `primary`, `secondary`, `text`, `surface`, `heading_font`, `body_font`).
    /// Works identically on native and WASM targets without filesystem access.
    pub fn from_single_yaml(name: &str, yaml: &str) -> Result<Self, Error> {
        let tokens = if let Ok(t) = DesignTokens::from_yaml(yaml)
            && (t.colors.primary.is_some()
                || t.colors.secondary.is_some()
                || t.colors.text.is_some()
                || t.typography.font_family.is_some()
                || t.typography.heading_font_family.is_some())
        {
            t
        } else {
            let val: serde_json::Value = serde_saphyr::from_str(yaml)
                .map_err(|e| Error::new(format!("brand.yaml の解析に失敗しました: {e}")))?;
            let get_str = |k: &str| {
                val.get(k)
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
            };
            let mut normalized = String::new();
            normalized.push_str(&format!("name: \"{}\"\n", name.replace('"', "\\\"")));
            normalized.push_str("colors:\n");
            for (src, dst) in [
                ("primary", "primary"),
                ("secondary", "secondary"),
                ("accent", "secondary"),
                ("text", "text"),
                ("surface", "surface"),
                ("background", "surface"),
                ("surface_subtle", "surface_subtle"),
            ] {
                if let Some(hex) = get_str(src) {
                    normalized.push_str(&format!("  {dst}: \"{hex}\"\n"));
                }
            }
            normalized.push_str("typography:\n");
            if let Some(f) = get_str("heading_font_family")
                .or_else(|| get_str("heading_font"))
                .or_else(|| get_str("font_heading"))
            {
                normalized.push_str(&format!("  heading_font_family: \"{f}\"\n"));
            }
            if let Some(f) = get_str("font_family")
                .or_else(|| get_str("body_font"))
                .or_else(|| get_str("font_body"))
            {
                normalized.push_str(&format!("  font_family: \"{f}\"\n"));
            }
            if let Some(f) = get_str("east_asian_font") {
                normalized.push_str(&format!("  east_asian_font: \"{f}\"\n"));
            }
            if let Some(f) = get_str("mono_font_family").or_else(|| get_str("mono_font")) {
                normalized.push_str(&format!("  mono_font_family: \"{f}\"\n"));
            }
            DesignTokens::from_yaml(&normalized)?
        };
        Ok(DesignSystem {
            name: name.to_owned(),
            root: PathBuf::new(),
            scope: DesignSystemScope::Project,
            tokens,
            layouts: None,
            styles: None,
            base_pptx: None,
            base_docx: None,
        })
    }
}

/// Resolves and loads a design system by name or relative single-file `.yaml`/`.yml` path.
#[cfg(not(target_family = "wasm"))]
pub fn load(
    name: &str,
    project_dir: Option<&Path>,
    system_dir: Option<&Path>,
) -> Result<DesignSystem, Error> {
    let trimmed = name.trim();
    if trimmed.ends_with(".yaml") || trimmed.ends_with(".yml") {
        let rel = trimmed.trim_start_matches("./");
        let rel_path = Path::new(rel);
        if rel_path.is_absolute()
            || rel_path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(Error::new(format!(
                "不正なデザインシステムパスです: {trimmed}"
            )));
        }
        if let Some(base) = project_dir {
            let full = base.join(rel_path);
            if full.is_file() {
                let raw = std::fs::read_to_string(&full)
                    .map_err(|e| Error::new(format!("{}: {e}", full.display())))?;
                let mut ds = DesignSystem::from_single_yaml(trimmed, &raw)?;
                ds.root = base.to_path_buf();
                return Ok(ds);
            }
        }
    }
    let (root, scope) = resolve_dir(name, project_dir, system_dir)?;
    load_from_dir(trimmed, &root, scope)
}

#[cfg(target_family = "wasm")]
pub fn load(
    name: &str,
    project_dir: Option<&Path>,
    system_dir: Option<&Path>,
) -> Result<DesignSystem, Error> {
    let _ = resolve_dir(name, project_dir, system_dir)?;
    unreachable!()
}

/// Loads a design system directly from a resolved folder path.
#[cfg(not(target_family = "wasm"))]
pub fn load_from_dir(name: &str, root: &Path, scope: DesignSystemScope) -> Result<DesignSystem, Error> {
    let tokens_path = root.join(TOKENS_FILE_NAME);
    if !tokens_path.is_file() {
        return Err(Error::new(format!(
            "デザインシステム '{name}' に {TOKENS_FILE_NAME} がありません: {}",
            tokens_path.display()
        )));
    }
    let tokens_raw = std::fs::read_to_string(&tokens_path).map_err(|e| {
        Error::new(format!("{}: {e}", tokens_path.display()))
    })?;
    let tokens = DesignTokens::from_yaml(&tokens_raw).map_err(|e| {
        Error::new(format!("{}: {e}", tokens_path.display()))
    })?;

    let layouts_path = root.join(LAYOUTS_FILE_NAME);
    let layouts = if layouts_path.is_file() {
        let raw = std::fs::read_to_string(&layouts_path)
            .map_err(|e| Error::new(format!("{}: {e}", layouts_path.display())))?;
        let parsed = LayoutsConfig::from_yaml(&raw)
            .map_err(|e| Error::new(format!("{}: {e}", layouts_path.display())))?;
        Some(parsed)
    } else {
        None
    };

    let styles_path = root.join(STYLES_FILE_NAME);
    let styles = if styles_path.is_file() {
        let raw = std::fs::read_to_string(&styles_path)
            .map_err(|e| Error::new(format!("{}: {e}", styles_path.display())))?;
        let parsed = StylesConfig::from_yaml(&raw)
            .map_err(|e| Error::new(format!("{}: {e}", styles_path.display())))?;
        Some(parsed)
    } else {
        None
    };

    let base_pptx = root.join(BASE_PPTX_FILE_NAME);
    let base_pptx = base_pptx.is_file().then_some(base_pptx);
    let base_docx = root.join(BASE_DOCX_FILE_NAME);
    let base_docx = base_docx.is_file().then_some(base_docx);

    Ok(DesignSystem {
        name: name.to_string(),
        root: root.to_path_buf(),
        scope,
        tokens,
        layouts,
        styles,
        base_pptx,
        base_docx,
    })
}

impl DesignSystem {
    /// Computes the OOXML theme, DOCX style, PPTX typography, and chart colour mapping for this design system.
    pub fn theme(&self) -> Result<DesignSystemTheme, Error> {
        let mut theme = self.tokens.to_theme()?;
        let mut doc_profile = DocumentTemplateProfile::for_preset(&self.name);
        if let Some(cfg) = self.styles.as_ref().and_then(|s| s.document.as_ref()) {
            doc_profile.apply_override_with_root(cfg, &self.root)?;
        }
        theme.document_profile = Some(doc_profile);

        let mut pres_profile = PresentationTemplateProfile::for_preset(&self.name);
        if let Some(cfg) = self.layouts.as_ref().and_then(|l| l.presentation.as_ref()) {
            pres_profile.apply_override_with_root(cfg, &self.root)?;
        }
        theme.presentation_profile = Some(pres_profile);
        Ok(theme)
    }
}

// ============================================================================
// Parsing, validation & serialization
// ============================================================================

impl LayoutsConfig {
    pub fn from_yaml(yaml: &str) -> Result<Self, Error> {
        if yaml.trim().is_empty() {
            return Ok(Self::default());
        }
        serde_saphyr::from_str(yaml)
            .map_err(|e| Error::new(format!("{LAYOUTS_FILE_NAME} の YAML が不正です: {e}")))
    }
}

impl StylesConfig {
    pub fn from_yaml(yaml: &str) -> Result<Self, Error> {
        if yaml.trim().is_empty() {
            return Ok(Self::default());
        }
        serde_saphyr::from_str(yaml)
            .map_err(|e| Error::new(format!("{STYLES_FILE_NAME} の YAML が不正です: {e}")))
    }
}

impl DesignTokens {
    /// Parses `tokens.yaml` and validates all colour and slide-size values.
    pub fn from_yaml(yaml: &str) -> Result<Self, Error> {
        let tokens: Self = serde_saphyr::from_str(yaml)
            .map_err(|e| Error::new(format!("{TOKENS_FILE_NAME} の YAML が不正です: {e}")))?;
        // Validate eagerly so malformed hex codes or slide sizes fail fast.
        let _ = tokens.to_theme()?;
        Ok(tokens)
    }

    /// Serializes tokens into canonical `tokens.yaml` text.
    pub fn to_yaml(&self) -> String {
        let mut out = String::new();
        if let Some(name) = &self.name {
            out.push_str(&format!("name: {}\n", yaml_str(name)));
        }
        if let Some(src) = &self.source {
            out.push_str("source:\n");
            if let Some(v) = &src.repository {
                out.push_str(&format!("  repository: {}\n", yaml_str(v)));
            }
            if let Some(v) = &src.package {
                out.push_str(&format!("  package: {}\n", yaml_str(v)));
            }
            if let Some(v) = &src.version {
                out.push_str(&format!("  version: {}\n", yaml_str(v)));
            }
            if let Some(v) = &src.license {
                out.push_str(&format!("  license: {}\n", yaml_str(v)));
            }
            if let Some(v) = &src.note {
                out.push_str(&format!("  note: {}\n", yaml_str(v)));
            }
        }
        out.push_str("colors:\n");
        let push_opt_str = |buf: &mut String, indent: &str, key: &str, val: &Option<String>| {
            if let Some(v) = val {
                buf.push_str(&format!("{indent}{key}: {}\n", yaml_str(v)));
            }
        };
        push_opt_str(&mut out, "  ", "primary", &self.colors.primary);
        push_opt_str(&mut out, "  ", "secondary", &self.colors.secondary);
        push_opt_str(&mut out, "  ", "surface", &self.colors.surface);
        push_opt_str(&mut out, "  ", "surface_subtle", &self.colors.surface_subtle);
        push_opt_str(&mut out, "  ", "text", &self.colors.text);
        push_opt_str(&mut out, "  ", "text_muted", &self.colors.text_muted);
        push_opt_str(&mut out, "  ", "link", &self.colors.link);
        push_opt_str(&mut out, "  ", "visited_link", &self.colors.visited_link);
        if !self.colors.accents.is_empty() {
            out.push_str("  accents:\n");
            for c in &self.colors.accents {
                out.push_str(&format!("    - {}\n", yaml_str(c)));
            }
        }
        if !self.colors.chart.is_empty() {
            out.push_str("  chart:\n");
            for c in &self.colors.chart {
                out.push_str(&format!("    - {}\n", yaml_str(c)));
            }
        }

        out.push_str("typography:\n");
        push_opt_str(&mut out, "  ", "font_family", &self.typography.font_family);
        push_opt_str(&mut out, "  ", "heading_font_family", &self.typography.heading_font_family);
        push_opt_str(&mut out, "  ", "east_asian_font", &self.typography.east_asian_font);
        push_opt_str(&mut out, "  ", "mono_font_family", &self.typography.mono_font_family);
        let push_opt_num = |buf: &mut String, indent: &str, key: &str, val: Option<f64>| {
            if let Some(v) = val {
                buf.push_str(&format!("{indent}{key}: {}\n", fmt_num(v)));
            }
        };
        let s = &self.typography.sizes;
        if s.body.is_some()
            || s.h1.is_some()
            || s.h2.is_some()
            || s.h3.is_some()
            || s.h4.is_some()
            || s.h5.is_some()
            || s.h6.is_some()
            || s.slide_cover_title.is_some()
            || s.slide_title.is_some()
            || s.slide_body.is_some()
        {
            out.push_str("  sizes:\n");
            push_opt_num(&mut out, "    ", "body", s.body);
            push_opt_num(&mut out, "    ", "h1", s.h1);
            push_opt_num(&mut out, "    ", "h2", s.h2);
            push_opt_num(&mut out, "    ", "h3", s.h3);
            push_opt_num(&mut out, "    ", "h4", s.h4);
            push_opt_num(&mut out, "    ", "h5", s.h5);
            push_opt_num(&mut out, "    ", "h6", s.h6);
            push_opt_num(&mut out, "    ", "slide_cover_title", s.slide_cover_title);
            push_opt_num(&mut out, "    ", "slide_title", s.slide_title);
            push_opt_num(&mut out, "    ", "slide_body", s.slide_body);
        }
        push_opt_num(&mut out, "  ", "line_height", self.typography.line_height);

        if self.spacing.paragraph_after.is_some()
            || self.spacing.heading_before.is_some()
            || self.spacing.heading_after.is_some()
            || !self.spacing.scale.is_empty()
        {
            out.push_str("spacing:\n");
            push_opt_num(&mut out, "  ", "paragraph_after", self.spacing.paragraph_after);
            push_opt_num(&mut out, "  ", "heading_before", self.spacing.heading_before);
            push_opt_num(&mut out, "  ", "heading_after", self.spacing.heading_after);
            if !self.spacing.scale.is_empty() {
                out.push_str("  scale:\n");
                for (k, v) in &self.spacing.scale {
                    out.push_str(&format!("    {k}: {}\n", fmt_num(*v)));
                }
            }
        }

        if let Some(sz) = &self.slide_size {
            out.push_str("slide_size:\n");
            push_opt_str(&mut out, "  ", "preset", &sz.preset);
            push_opt_str(&mut out, "  ", "width", &sz.width);
            push_opt_str(&mut out, "  ", "height", &sz.height);
        }
        if let Some(cl) = &self.classification {
            out.push_str("classification:\n");
            push_opt_str(&mut out, "  ", "profile", &cl.profile);
            push_opt_str(&mut out, "  ", "placement", &cl.placement);
            if let Some(show) = cl.show_on_cover {
                out.push_str(&format!("  show_on_cover: {show}\n"));
            }
            push_opt_str(&mut out, "  ", "header_template", &cl.header_template);
            push_opt_str(&mut out, "  ", "footer_template", &cl.footer_template);
            if !cl.badge_colors.is_empty() {
                out.push_str("  badge_colors:\n");
                for (level, hex) in &cl.badge_colors {
                    out.push_str(&format!("    {level}: {}\n", yaml_str(hex)));
                }
            }
            if !cl.tags.is_empty() {
                out.push_str("  tags:\n");
                for tag in &cl.tags {
                    out.push_str(&format!("    - id: {}\n", yaml_str(&tag.id)));
                    out.push_str(&format!("      label: {}\n", yaml_str(&tag.label)));
                    if !tag.aliases.is_empty() {
                        out.push_str("      aliases:\n");
                        for a in &tag.aliases {
                            out.push_str(&format!("        - {}\n", yaml_str(a)));
                        }
                    }
                    out.push_str(&format!("      category: {}\n", tag.category.as_str()));
                    if let Some(lvl) = tag.sensitivity_level {
                        out.push_str(&format!("      sensitivity_level: {}\n", lvl.as_str()));
                    }
                    push_opt_str(&mut out, "      ", "badge_bg", &tag.badge_bg);
                    push_opt_str(&mut out, "      ", "badge_text", &tag.badge_text);
                    push_opt_str(&mut out, "      ", "filename_prefix", &tag.filename_prefix);
                    if tag.policy != crate::classification_taxonomy::TagPolicy::default() {
                        out.push_str("      policy:\n");
                        if tag.policy.block_external_ai {
                            out.push_str("        block_external_ai: true\n");
                        }
                        if tag.policy.require_encryption {
                            out.push_str("        require_encryption: true\n");
                        }
                        if tag.policy.recommend_signature {
                            out.push_str("        recommend_signature: true\n");
                        }
                        if tag.policy.strip_on_publish {
                            out.push_str("        strip_on_publish: true\n");
                        }
                    }
                    push_opt_str(&mut out, "      ", "description", &tag.description);
                }
            }
        }
        out
    }

    /// Maps design tokens into OOXML theme colours, theme fonts, DOCX styles, PPTX sizes, and chart palette.
    pub fn to_theme(&self) -> Result<DesignSystemTheme, Error> {
        let parse_opt = |field: &str, value: &Option<String>| -> Result<Option<Rgb>, Error> {
            match value {
                Some(raw) => parse_hex_color(raw)
                    .map(Some)
                    .ok_or_else(|| Error::new(format!("tokens.yaml の色 '{field}' が不正です: '{raw}'"))),
                None => Ok(None),
            }
        };

        let parsed_accents: Vec<Rgb> = self
            .colors
            .accents
            .iter()
            .enumerate()
            .map(|(i, raw)| {
                parse_hex_color(raw).ok_or_else(|| {
                    Error::new(format!("tokens.yaml の色 'colors.accents[{i}]' が不正です: '{raw}'"))
                })
            })
            .collect::<Result<_, _>>()?;

        let parsed_chart: Vec<Rgb> = self
            .colors
            .chart
            .iter()
            .enumerate()
            .map(|(i, raw)| {
                parse_hex_color(raw).ok_or_else(|| {
                    Error::new(format!("tokens.yaml の色 'colors.chart[{i}]' が不正です: '{raw}'"))
                })
            })
            .collect::<Result<_, _>>()?;

        let primary = parse_opt("colors.primary", &self.colors.primary)?
            .or_else(|| parsed_accents.first().copied())
            .or_else(|| parsed_chart.first().copied())
            .unwrap_or(Rgb(0x0017C1));
        let text = parse_opt("colors.text", &self.colors.text)?.unwrap_or(Rgb(0x1A1A1C));
        let text_muted = parse_opt("colors.text_muted", &self.colors.text_muted)?;
        let secondary = parse_opt("colors.secondary", &self.colors.secondary)?
            .or(text_muted)
            .unwrap_or(primary);
        let surface = parse_opt("colors.surface", &self.colors.surface)?.unwrap_or(Rgb(0xFFFFFF));
        let surface_subtle =
            parse_opt("colors.surface_subtle", &self.colors.surface_subtle)?.unwrap_or(Rgb(0xE8F1FE));
        let link = parse_opt("colors.link", &self.colors.link)?.unwrap_or(primary);
        let visited_link =
            parse_opt("colors.visited_link", &self.colors.visited_link)?.unwrap_or(Rgb(0x6F2DBD));

        // Chart sequence drives OOXML accent1..accent6 so native charts (whose series reference
        // `a:schemeClr val="accent1"`..`accent6`) automatically adopt the design system's palette.
        const FALLBACK_ACCENTS: [Rgb; 6] = [
            Rgb(0x0017C1),
            Rgb(0x00825A),
            Rgb(0xD93025),
            Rgb(0xB76E00),
            Rgb(0x0066B3),
            Rgb(0x6F2DBD),
        ];
        let mut chart_colors: Vec<Rgb> = if !parsed_chart.is_empty() {
            parsed_chart
        } else if !parsed_accents.is_empty() {
            parsed_accents
        } else {
            vec![primary]
        };
        if chart_colors.len() < 6 {
            for &fallback in &FALLBACK_ACCENTS {
                if chart_colors.len() >= 6 {
                    break;
                }
                if !chart_colors.contains(&fallback) {
                    chart_colors.push(fallback);
                }
            }
            while chart_colors.len() < 6 {
                chart_colors.push(primary);
            }
        }
        chart_colors.truncate(6);

        let mut theme_colors = vec![
            ("dk1".to_string(), text),
            ("lt1".to_string(), surface),
            ("dk2".to_string(), secondary),
            ("lt2".to_string(), surface_subtle),
            ("accent1".to_string(), chart_colors[0]),
            ("accent2".to_string(), chart_colors[1]),
            ("accent3".to_string(), chart_colors[2]),
            ("accent4".to_string(), chart_colors[3]),
            ("accent5".to_string(), chart_colors[4]),
            ("accent6".to_string(), chart_colors[5]),
            ("hlink".to_string(), link),
            ("folHlink".to_string(), visited_link),
        ];
        theme_colors.sort_by(|a, b| a.0.cmp(&b.0));

        let body_font = self
            .typography
            .font_family
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let heading_font = self
            .typography
            .heading_font_family
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| body_font.clone());
        let east_asian_font = self
            .typography
            .east_asian_font
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| body_font.clone());

        let theme_fonts = ThemeFonts {
            major: FontSet {
                latin: heading_font.clone(),
                east_asian: heading_font.clone().or_else(|| east_asian_font.clone()),
                complex: None,
            },
            minor: FontSet {
                latin: body_font.clone(),
                east_asian: east_asian_font.clone(),
                complex: None,
            },
        };

        let sizes = &self.typography.sizes;
        let body_pt = sizes.body.unwrap_or(11.0);
        let h1_pt = sizes.h1.unwrap_or(20.0);
        let h2_pt = sizes.h2.unwrap_or(16.0);
        let h3_pt = sizes.h3.unwrap_or(13.5);
        let h4_pt = sizes.h4.unwrap_or(12.0);
        let h5_pt = sizes.h5.unwrap_or(11.0);
        let h6_pt = sizes.h6.unwrap_or(body_pt);
        let slide_cover_title_pt = sizes.slide_cover_title.unwrap_or(40.0);
        let slide_title_pt = sizes.slide_title.unwrap_or(28.0);
        let slide_body_pt = sizes.slide_body.unwrap_or(18.0);

        let to_hp = |pt: f64| -> u32 { (pt.clamp(4.0, 144.0) * 100.0).round() as u32 };

        let line_height = self
            .typography
            .line_height
            .filter(|lh| lh.is_finite() && *lh > 0.5 && *lh <= 4.0)
            .map(|lh| LineHeight::Auto((lh * 240.0).round() as u32));

        let pt_to_emu = |pt: f64| -> Emu { (pt.max(0.0) * EMU_PER_PT as f64).round() as Emu };
        let paragraph_after = self.spacing.paragraph_after.map(pt_to_emu);
        let heading_before = self.spacing.heading_before.map(pt_to_emu);
        let heading_after = self.spacing.heading_after.map(pt_to_emu);

        let slide_size = match &self.slide_size {
            Some(sz) => Some(parse_slide_size_token(sz)?),
            None => None,
        };

        let classification = match &self.classification {
            Some(cl) => {
                let placement = match cl.placement.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(raw) => Some(crate::sensitivity::LabelPlacement::parse(raw).ok_or_else(|| {
                        Error::new(format!("tokens.yaml の classification.placement が不正です: '{raw}'"))
                    })?),
                    None => None,
                };
                let mut badge_bg_overrides = BTreeMap::new();
                for (k, raw_hex) in &cl.badge_colors {
                    let level = crate::sensitivity::SensitivityLevel::parse_exact(k).ok_or_else(|| {
                        Error::new(format!(
                            "tokens.yaml の classification.badge_colors キーが不正です: '{k}'"
                        ))
                    })?;
                    let rgb = parse_hex_color(raw_hex).ok_or_else(|| {
                        Error::new(format!(
                            "tokens.yaml の色 'classification.badge_colors.{k}' が不正です: '{raw_hex}'"
                        ))
                    })?;
                    badge_bg_overrides.insert(level, rgb);
                }
                for tag in &cl.tags {
                    if let Some(bg) = tag.badge_bg.as_deref()
                        && parse_hex_color(bg).is_none()
                    {
                        return Err(Error::new(format!(
                            "tokens.yaml の色 'classification.tags[{}].badge_bg' が不正です: '{bg}'",
                            tag.id
                        )));
                    }
                    if let Some(fg) = tag.badge_text.as_deref()
                        && parse_hex_color(fg).is_none()
                    {
                        return Err(Error::new(format!(
                            "tokens.yaml の色 'classification.tags[{}].badge_text' が不正です: '{fg}'",
                            tag.id
                        )));
                    }
                }
                Some(ClassificationThemeStyle {
                    profile: cl.profile.clone().filter(|s| !s.trim().is_empty()),
                    placement,
                    show_on_cover: cl.show_on_cover,
                    header_template: cl.header_template.clone().filter(|s| !s.trim().is_empty()),
                    footer_template: cl.footer_template.clone().filter(|s| !s.trim().is_empty()),
                    badge_bg_overrides,
                    custom_tags: cl.tags.clone(),
                })
            }
            None => None,
        };

        let parse_opt_sem = |field: &str, raw: &Option<String>, fallback: Rgb| -> Result<Rgb, Error> {
            match raw.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(hex) => parse_hex_color(hex)
                    .ok_or_else(|| Error::new(format!("tokens.yaml の色 '{field}' が不正です: '{hex}'"))),
                None => Ok(fallback),
            }
        };
        let default_sem = SemanticColors::from_primary(primary);
        let semantic = SemanticColors {
            info: parse_opt_sem("colors.info", &self.colors.info, default_sem.info)?,
            success: parse_opt_sem("colors.success", &self.colors.success, default_sem.success)?,
            warning: parse_opt_sem("colors.warning", &self.colors.warning, default_sem.warning)?,
            danger: parse_opt_sem("colors.danger", &self.colors.danger, default_sem.danger)?,
        };

        Ok(DesignSystemTheme {
            theme_colors,
            theme_fonts,
            chart_colors,
            primary,
            secondary,
            text,
            surface,
            surface_subtle,
            semantic,
            body_font,
            heading_font,
            east_asian_font,
            body_size_hp: to_hp(body_pt),
            heading_sizes_hp: [
                to_hp(h1_pt),
                to_hp(h2_pt),
                to_hp(h3_pt),
                to_hp(h4_pt),
                to_hp(h5_pt),
                to_hp(h6_pt),
            ],
            slide_cover_title_hp: to_hp(slide_cover_title_pt),
            slide_title_hp: to_hp(slide_title_pt),
            slide_body_hp: to_hp(slide_body_pt),
            line_height,
            paragraph_after,
            heading_before,
            heading_after,
            slide_size,
            classification,
            document_profile: None,
            presentation_profile: None,
        })
    }
}

impl DesignSystemTheme {
    /// Applies typography, colours, and spacing tokens to DOCX [`FlowStyles`].
    ///
    /// Modifies `defaults_run`, the default `Normal` paragraph style, and `Heading1`..`Heading6`
    /// (preserving `FlowStyles::defaults_para` so `save/docx.rs` writes all changes cleanly).
    pub fn apply_to_flow_styles(&self, styles: &mut FlowStyles) {
        if let Some(font) = &self.body_font {
            styles.defaults_run.font = Some(font.clone());
            styles.defaults_run.h_ansi_font = Some(font.clone());
        }
        if let Some(ea) = &self.east_asian_font {
            styles.defaults_run.east_asian_font = Some(ea.clone());
        }
        styles.defaults_run.size = Some(self.body_size_hp);
        styles.defaults_run.cs_size = Some(self.body_size_hp);
        styles.defaults_run.color = Some(self.text);

        if let Some(normal_id) = styles
            .default_paragraph
            .clone()
            .or_else(|| styles.paragraph_style_named("Normal").map(str::to_string))
            && let Some(st) = styles.styles.get_mut(&normal_id)
        {
            if let Some(font) = &self.body_font {
                st.run.font = Some(font.clone());
                st.run.h_ansi_font = Some(font.clone());
            }
            if let Some(ea) = &self.east_asian_font {
                st.run.east_asian_font = Some(ea.clone());
            }
            st.run.size = Some(self.body_size_hp);
            st.run.cs_size = Some(self.body_size_hp);
            st.run.color = Some(self.text);
            st.run.theme_color = None;
            if let Some(after) = self.paragraph_after {
                st.para.after = Some(after);
            }
            if let Some(lh) = self.line_height {
                st.para.line = Some(lh);
            } else if self.body_font.as_deref().is_some_and(is_east_asian_font_name)
                && (st.para.line.is_none() || matches!(st.para.line, Some(LineHeight::Auto(m)) if m > 240))
            {
                st.para.line = Some(LineHeight::Auto(240));
            }
        }

        let normal_id = styles.default_paragraph.clone();
        for level in 1..=6u8 {
            let name = format!("heading {level}");
            let id = styles
                .paragraph_style_named(&name)
                .map(str::to_string)
                .unwrap_or_else(|| format!("Heading{level}"));
            let size_hp = self.heading_sizes_hp[(level - 1) as usize];
            let heading_color = if level <= 2 { self.primary } else { self.secondary };
            let default_before = match level {
                1 => 14 * EMU_PER_PT,
                2 => 12 * EMU_PER_PT,
                3 => 10 * EMU_PER_PT,
                _ => 6 * EMU_PER_PT,
            };
            let default_after = if level <= 2 { 6 * EMU_PER_PT } else { 4 * EMU_PER_PT };
            let before = self.heading_before.unwrap_or(default_before);
            let after = self.heading_after.unwrap_or(default_after);

            let entry = styles.styles.entry(id).or_insert_with(|| FlowStyle {
                name: name.clone(),
                kind: StyleKind::Paragraph,
                based_on: normal_id.clone(),
                next: normal_id.clone(),
                quick: true,
                ui_priority: Some(u32::from(level)),
                auto_update: false,
                conditional: Vec::new(),
                num_id: None,
                para: ParaFormat {
                    keep_next: Some(true),
                    keep_lines: Some(true),
                    ..ParaFormat::default()
                },
                run: RunFormat::default(),
            });
            entry.para.before = Some(before);
            entry.para.after = Some(after);
            entry.para.keep_next = Some(true);
            entry.para.keep_lines = Some(true);
            entry.run.bold = Some(true);
            entry.run.size = Some(size_hp);
            entry.run.cs_size = Some(size_hp);
            entry.run.color = Some(heading_color);
            entry.run.theme_color = None;
            if let Some(font) = &self.heading_font {
                entry.run.font = Some(font.clone());
                entry.run.h_ansi_font = Some(font.clone());
            }
            if let Some(ea) = self.heading_font.as_ref().or(self.east_asian_font.as_ref()) {
                entry.run.east_asian_font = Some(ea.clone());
            }
        }
    }

    /// Look up a named theme colour (`accent1`, `dk1`, `lt2`, …).
    pub fn color(&self, scheme_name: &str) -> Option<Rgb> {
        self.theme_colors
            .iter()
            .find(|(k, _)| k == scheme_name)
            .map(|(_, rgb)| *rgb)
    }
}

pub(crate) fn is_east_asian_font_name(name: &str) -> bool {
    let trimmed = name.trim();
    let lower = trimmed.to_ascii_lowercase();
    [
        "noto sans jp",
        "noto serif jp",
        "noto sans cjk",
        "noto serif cjk",
        "ibm plex sans jp",
        "biz ud",
        "yu gothic",
        "yugothic",
        "yu mincho",
        "yumincho",
        "meiryo",
        "hiragino",
        "ms gothic",
        "ms mincho",
        "ms pgothic",
        "ms pmincho",
        "ipagothic",
        "ipamincho",
        "ipapgothic",
        "ipapmincho",
        "source han",
        "malgun",
        "simsun",
        "simhei",
        "mingliu",
        "pmingliu",
        "gulim",
        "dotum",
        "batang",
        "gungsuh",
        "kaiti",
        "fangsong",
    ]
    .iter()
    .any(|pat| lower.contains(pat))
        || ["游", "メイリオ", "ＭＳ", "ヒラギノ", "源ノ", "小塚"]
            .iter()
            .any(|prefix| trimmed.starts_with(prefix))
}

// ============================================================================
// DADS CSS custom properties importer (`@digital-go-jp/design-tokens` v2.1.0)
// ============================================================================

/// Parses CSS custom property declarations (`--name: value;`) from a CSS stylesheet,
/// stripping block comments and resolving `var(--ref)` aliases.
pub fn parse_css_custom_properties(css: &str) -> BTreeMap<String, String> {
    let stripped = strip_css_comments(css);
    let mut raw: BTreeMap<String, String> = BTreeMap::new();

    // Scan for `--<name> : <value> ;` (or until `}`) across the stylesheet.
    let bytes = stripped.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'-' && bytes.get(i + 1) == Some(&b'-') {
            // Ensure this is a declaration start (not inside a value or `var(--...)`).
            let prev = stripped[..i].chars().next_back();
            let valid_start = prev.is_none_or(|c| c.is_whitespace() || matches!(c, '{' | ';' | '}'));
            if valid_start {
                let name_start = i;
                i += 2;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_'))
                {
                    i += 1;
                }
                let name = &stripped[name_start..i];
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b':' {
                    i += 1;
                    let val_start = i;
                    let mut in_quote: Option<u8> = None;
                    let mut paren_depth: usize = 0;
                    while i < bytes.len() {
                        let b = bytes[i];
                        if let Some(q) = in_quote {
                            if b == b'\\' {
                                i = (i + 2).min(bytes.len());
                                continue;
                            }
                            if b == q {
                                in_quote = None;
                            }
                            i += 1;
                            continue;
                        }
                        match b {
                            b'"' | b'\'' => {
                                in_quote = Some(b);
                                i += 1;
                            }
                            b'(' => {
                                paren_depth += 1;
                                i += 1;
                            }
                            b')' => {
                                paren_depth = paren_depth.saturating_sub(1);
                                i += 1;
                            }
                            b';' | b'}' if paren_depth == 0 => break,
                            _ => i += 1,
                        }
                    }
                    let val = stripped[val_start..i]
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !name.is_empty() && !val.is_empty() {
                        raw.insert(name.to_string(), val);
                    }
                    continue;
                }
            }
        }
        i += 1;
    }

    // Resolve `var(--other[, fallback])` references (up to 16 hops to prevent cycles).
    let mut resolved = BTreeMap::new();
    for (k, v) in &raw {
        resolved.insert(k.clone(), resolve_css_vars(v, &raw, 0));
    }
    resolved
}

fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("*/") {
            rest = &after[end + 2..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn resolve_css_vars(value: &str, vars: &BTreeMap<String, String>, depth: usize) -> String {
    if depth >= 16 || !value.contains("var(") {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(pos) = rest.find("var(") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 4..];
        let mut paren = 1usize;
        let mut end = None;
        for (idx, ch) in after.char_indices() {
            match ch {
                '(' => paren += 1,
                ')' => {
                    paren -= 1;
                    if paren == 0 {
                        end = Some(idx);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end_idx) = end else {
            out.push_str(&rest[pos..]);
            return out;
        };
        let inner = after[..end_idx].trim();
        let (target, fallback) = match inner.split_once(',') {
            Some((t, fb)) => (t.trim(), Some(fb.trim())),
            None => (inner, None),
        };
        if let Some(found) = vars.get(target) {
            out.push_str(&resolve_css_vars(found, vars, depth + 1));
        } else if let Some(fb) = fallback {
            out.push_str(&resolve_css_vars(fb, vars, depth + 1));
        } else {
            out.push_str(&rest[pos..pos + 4 + end_idx + 1]);
        }
        rest = &after[end_idx + 1..];
    }
    out.push_str(rest);
    out
}

/// Imports a Digital Agency Design System (DADS) CSS custom-properties stylesheet
/// (`tokens.css` / `tokens-simple.css` from `@digital-go-jp/design-tokens` v2.1.0) into [`DesignTokens`].
pub fn import_dads_css(css: &str) -> Result<DesignTokens, Error> {
    let props = parse_css_custom_properties(css);
    if props.is_empty() {
        return Err(Error::new(
            "CSS カスタムプロパティ (--token: value;) が見つかりません",
        ));
    }

    let pick_color = |keys: &[&str]| -> Option<String> {
        keys.iter().find_map(|k| {
            let val = props.get(*k)?;
            let rgb = parse_hex_color(val)?;
            Some(format_hex_rgb(rgb))
        })
    };

    let primary = pick_color(&[
        "--color-semantic-accent-primary",
        "--color-primitive-blue-900",
        "--color-primitive-blue-800",
        "--color-primitive-blue-700",
        "--color-primitive-blue-600",
    ]);
    let secondary = pick_color(&[
        "--color-semantic-accent-secondary",
        "--color-primitive-blue-1000",
        "--color-primitive-blue-1100",
        "--color-primitive-blue-1200",
        "--color-neutral-solid-gray-700",
        "--color-neutral-solid-gray-600",
    ]);
    let surface = pick_color(&[
        "--color-semantic-background-base",
        "--color-neutral-white",
    ]);
    let surface_subtle = pick_color(&[
        "--color-semantic-background-subtle",
        "--color-primitive-blue-50",
        "--color-neutral-solid-gray-50",
    ]);
    let text = pick_color(&[
        "--color-semantic-text-body",
        "--color-neutral-solid-gray-900",
        "--color-neutral-solid-gray-800",
        "--color-neutral-black",
    ]);
    let text_muted = pick_color(&[
        "--color-semantic-text-description",
        "--color-neutral-solid-gray-700",
        "--color-neutral-solid-gray-600",
        "--color-neutral-solid-gray-536",
    ]);
    let link = pick_color(&[
        "--color-semantic-link-default",
        "--color-primitive-blue-900",
        "--color-primitive-blue-1000",
    ])
    .or_else(|| primary.clone());
    let visited_link = pick_color(&[
        "--color-semantic-link-visited",
        "--color-primitive-purple-900",
        "--color-primitive-purple-800",
        "--color-primitive-magenta-900",
    ]);

    // Build a high-contrast 6-colour accent / chart sequence from DADS primitive hues.
    let accent_candidates: [&[&str]; 6] = [
        &[
            "--color-semantic-accent-primary",
            "--color-primitive-blue-900",
            "--color-primitive-blue-800",
        ],
        &[
            "--color-primitive-green-800",
            "--color-primitive-green-700",
            "--color-primitive-sea-800",
            "--color-primitive-sea-700",
        ],
        &[
            "--color-primitive-red-800",
            "--color-primitive-red-700",
            "--color-primitive-magenta-800",
        ],
        &[
            "--color-primitive-orange-800",
            "--color-primitive-orange-700",
            "--color-primitive-yellow-900",
            "--color-primitive-yellow-800",
        ],
        &[
            "--color-primitive-cyan-800",
            "--color-primitive-cyan-700",
            "--color-primitive-light-blue-800",
            "--color-primitive-blue-600",
        ],
        &[
            "--color-primitive-purple-800",
            "--color-primitive-purple-700",
            "--color-primitive-lime-800",
        ],
    ];
    let mut accents = Vec::new();
    for group in accent_candidates {
        if let Some(hex) = pick_color(group)
            && !accents.contains(&hex)
        {
            accents.push(hex);
        }
    }

    // Typography
    let font_family = props
        .get("--font-family-sans")
        .and_then(|v| primary_css_font_family(v));
    let heading_font_family = props
        .get("--font-family-heading")
        .and_then(|v| primary_css_font_family(v))
        .or_else(|| font_family.clone());
    let east_asian_font = font_family.clone();
    let mono_font_family = props
        .get("--font-family-mono")
        .and_then(|v| primary_css_font_family(v));

    let pick_pt = |keys: &[&str]| -> Option<f64> {
        keys.iter()
            .find_map(|k| props.get(*k).and_then(|v| parse_size_pt(v)))
    };

    let sizes = TypeScaleTokens {
        body: pick_pt(&["--font-size-16", "--font-size-14"]),
        h1: pick_pt(&["--font-size-32", "--font-size-36", "--font-size-28"]),
        h2: pick_pt(&["--font-size-24", "--font-size-28", "--font-size-22"]),
        h3: pick_pt(&["--font-size-20", "--font-size-22", "--font-size-18"]),
        h4: pick_pt(&["--font-size-18", "--font-size-16"]),
        h5: pick_pt(&["--font-size-16", "--font-size-14"]),
        h6: pick_pt(&["--font-size-14", "--font-size-16"]),
        slide_cover_title: pick_pt(&["--font-size-57", "--font-size-45", "--font-size-48", "--font-size-36"]),
        slide_title: pick_pt(&["--font-size-36", "--font-size-32", "--font-size-28"]),
        slide_body: pick_pt(&["--font-size-24", "--font-size-20", "--font-size-18", "--font-size-16"]),
    };

    let line_height = ["--line-height-150", "--line-height-170", "--line-height-140"]
        .iter()
        .find_map(|k| props.get(*k)?.trim().parse::<f64>().ok());

    // Spacing tokens (`--spacing-*` if present)
    let mut scale = BTreeMap::new();
    for (k, v) in &props {
        if let Some(suffix) = k.strip_prefix("--spacing-")
            && let Some(pt) = parse_size_pt(v)
        {
            scale.insert(suffix.to_string(), pt);
        }
    }

    let has_any_recognized = primary.is_some()
        || surface.is_some()
        || surface_subtle.is_some()
        || text.is_some()
        || font_family.is_some()
        || sizes.body.is_some()
        || sizes.h1.is_some();
    if !has_any_recognized {
        return Err(Error::new(
            "DADS の色またはタイポグラフィトークンが CSS から見つかりませんでした",
        ));
    }

    let chart = accents.clone();
    Ok(DesignTokens {
        name: Some("dads".to_string()),
        source: Some(TokenSourceMeta {
            repository: Some("digital-go-jp/design-tokens".to_string()),
            package: Some("@digital-go-jp/design-tokens".to_string()),
            version: Some("2.1.0".to_string()),
            license: Some("MIT".to_string()),
            note: Some("Imported from DADS CSS custom properties".to_string()),
        }),
        colors: ColorTokens {
            primary,
            secondary,
            surface,
            surface_subtle,
            text,
            text_muted,
            link,
            visited_link,
            accents,
            chart,
            ..ColorTokens::default()
        },
        typography: TypographyTokens {
            font_family,
            heading_font_family,
            east_asian_font,
            mono_font_family,
            sizes,
            line_height,
        },
        spacing: SpacingTokens {
            paragraph_after: scale.get("2").copied().or(Some(6.0)),
            heading_before: scale.get("4").copied().or(Some(14.0)),
            heading_after: scale.get("2").copied().or(Some(6.0)),
            scale,
        },
        slide_size: None,
        classification: None,
    })
}

// ============================================================================
// Parsing helpers
// ============================================================================

/// Parses `#RRGGBB`, `RRGGBB`, or `#RGB` hex colours into [`Rgb`].
pub fn parse_hex_color(raw: &str) -> Option<Rgb> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok().map(Rgb),
        3 => {
            let mut chars = hex.chars();
            let r = chars.next()?.to_digit(16)?;
            let g = chars.next()?.to_digit(16)?;
            let b = chars.next()?.to_digit(16)?;
            Some(Rgb(((r * 17) << 16) | ((g * 17) << 8) | (b * 17)))
        }
        _ => None,
    }
}

fn format_hex_rgb(rgb: Rgb) -> String {
    format!("#{:06X}", rgb.0 & 0xFFFFFF)
}

fn primary_css_font_family(value: &str) -> Option<String> {
    let first = value.split(',').next()?.trim();
    let unquoted = first.trim_matches(|c| c == '"' || c == '\'').trim();
    (!unquoted.is_empty()).then(|| unquoted.to_string())
}

/// Converts a CSS or YAML size token into typographic points (`pt`):
/// - plain number or `<n>pt`: points as-is
/// - `<n>px`: `n * 0.75` (CSS standard 96 dpi = 72 pt/in)
/// - `<n>rem` / `<n>em`: `n * 12.0` (16px root = 12pt)
/// - `<n>mm`: `n * (72.0 / 25.4)`
pub fn parse_size_pt(raw: &str) -> Option<f64> {
    let s = raw.trim();
    let val = if let Some(n) = s.strip_suffix("pt") {
        n.trim().parse::<f64>().ok()?
    } else if let Some(n) = s.strip_suffix("px") {
        n.trim().parse::<f64>().ok()? * 0.75
    } else if let Some(n) = s.strip_suffix("rem") {
        n.trim().parse::<f64>().ok()? * 12.0
    } else if let Some(n) = s.strip_suffix("em") {
        n.trim().parse::<f64>().ok()? * 12.0
    } else if let Some(n) = s.strip_suffix("mm") {
        n.trim().parse::<f64>().ok()? * (72.0 / 25.4)
    } else {
        s.parse::<f64>().ok()?
    };
    val.is_finite().then_some(val)
}

fn parse_slide_size_token(sz: &SlideSizeToken) -> Result<EmuSize, Error> {
    if let (Some(w_raw), Some(h_raw)) = (&sz.width, &sz.height) {
        let w = parse_length_emu(w_raw, UnitlessLength::Emu).ok_or_else(|| {
            Error::new(format!("tokens.yaml の slide_size.width が不正です: '{w_raw}'"))
        })?;
        let h = parse_length_emu(h_raw, UnitlessLength::Emu).ok_or_else(|| {
            Error::new(format!("tokens.yaml の slide_size.height が不正です: '{h_raw}'"))
        })?;
        if !(1..=i64::from(i32::MAX)).contains(&w) || !(1..=i64::from(i32::MAX)).contains(&h) {
            return Err(Error::new("tokens.yaml の slide_size が有効範囲外です"));
        }
        return Ok(EmuSize::new(w, h));
    }
    if sz.width.is_some() || sz.height.is_some() {
        return Err(Error::new(
            "tokens.yaml の slide_size は width と height の両方を指定してください",
        ));
    }
    if let Some(preset) = &sz.preset {
        return match preset.trim().to_ascii_lowercase().as_str() {
            "16:9" | "widescreen" => Ok(EmuSize::new(12_192_000, 6_858_000)),
            "4:3" | "standard" => Ok(EmuSize::new(9_144_000, 6_858_000)),
            other => Err(Error::new(format!(
                "tokens.yaml の slide_size.preset が未対応です: '{other}'"
            ))),
        };
    }
    Err(Error::new(
        "tokens.yaml の slide_size には preset または width/height を指定してください",
    ))
}

fn de_opt_pt<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let opt = Option::<serde_json::Value>::deserialize(deserializer)?;
    match opt {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Number(n)) => n
            .as_f64()
            .map(Some)
            .ok_or_else(|| serde::de::Error::custom("invalid numeric size")),
        Some(serde_json::Value::String(s)) => parse_size_pt(&s)
            .map(Some)
            .ok_or_else(|| serde::de::Error::custom(format!("invalid size value: '{s}'"))),
        Some(other) => Err(serde::de::Error::custom(format!(
            "expected number or size string, got {other}"
        ))),
    }
}

fn de_pt_map<'de, D>(deserializer: D) -> Result<BTreeMap<String, f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = BTreeMap::<String, serde_json::Value>::deserialize(deserializer)?;
    let mut out = BTreeMap::new();
    for (k, v) in raw {
        let pt = match v {
            serde_json::Value::Number(n) => n
                .as_f64()
                .ok_or_else(|| serde::de::Error::custom(format!("invalid numeric spacing for '{k}'")))?,
            serde_json::Value::String(s) => parse_size_pt(&s)
                .ok_or_else(|| serde::de::Error::custom(format!("invalid spacing '{s}' for '{k}'")))?,
            other => {
                return Err(serde::de::Error::custom(format!(
                    "expected number or size string for '{k}', got {other}"
                )));
            }
        };
        out.insert(k, pt);
    }
    Ok(out)
}

fn de_opt_string_or_number<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let opt = Option::<serde_json::Value>::deserialize(deserializer)?;
    match opt {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(s)) => Ok(Some(s)),
        Some(serde_json::Value::Number(n)) => Ok(Some(n.to_string())),
        Some(other) => Err(serde::de::Error::custom(format!(
            "expected string or number, got {other}"
        ))),
    }
}

fn yaml_str(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn fmt_num(v: f64) -> String {
    if (v - v.round()).abs() < 1e-6 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

// ============================================================================
// W3C Design Tokens Community Group (DTCG `.tokens.json`) importer
// ============================================================================

/// Import a W3C Design Tokens Community Group (DTCG) `.tokens.json` document into [`DesignTokens`].
///
/// Supports:
/// - Nested token groups with `$type` inheritance
/// - Alias references (`"{color.brand.primary}"`) with cycle detection
/// - Both string values (`"#0017C1"`, `"16px"`) and DTCG structured objects
///   (`{ "hex": "#0017C1" }`, `{ "value": 16, "unit": "px" }`)
pub fn import_dtcg_json(json: &str) -> Result<DesignTokens, Error> {
    let root: serde_json::Value = serde_json::from_str(json)
        .map_err(|e| Error::new(format!("DTCG JSON の解析に失敗しました: {e}")))?;
    let Some(obj) = root.as_object() else {
        return Err(Error::new("DTCG JSON のルートはオブジェクトである必要があります"));
    };

    // Flatten leaf tokens into `dot.path -> (effective_type, raw_value)`
    let mut flat: BTreeMap<String, (Option<String>, serde_json::Value)> = BTreeMap::new();
    collect_dtcg_tokens(obj, "", None, &mut flat);

    if flat.is_empty() {
        return Err(Error::new(
            "DTCG JSON から `$value` を持つトークンが見つかりませんでした",
        ));
    }

    let resolve_val = |key: &str| -> Option<(Option<String>, serde_json::Value)> {
        let mut cur_key = key.to_string();
        let mut seen = HashSet::new();
        for _ in 0..16 {
            if !seen.insert(cur_key.clone()) {
                return None;
            }
            let (ty, val) = flat.get(&cur_key)?;
            if let Some(s) = val.as_str()
                && let Some(inner) = s.trim().strip_prefix('{').and_then(|r| r.strip_suffix('}'))
            {
                cur_key = inner.trim().to_string();
                continue;
            }
            return Some((ty.clone(), val.clone()));
        }
        None
    };

    let mut tokens = DesignTokens {
        name: obj
            .get("$name")
            .or_else(|| obj.get("name"))
            .and_then(|v| v.as_str())
            .map(str::to_string),
        source: Some(TokenSourceMeta {
            note: Some("Imported from W3C DTCG .tokens.json".to_string()),
            ..TokenSourceMeta::default()
        }),
        ..DesignTokens::default()
    };

    let mut accent_candidates: Vec<String> = Vec::new();
    for path in flat.keys() {
        let Some((ty, val)) = resolve_val(path) else {
            continue;
        };
        let low = path.to_ascii_lowercase().replace(['-', ' '], "_");
        let is_color = ty.as_deref() == Some("color") || low.contains("color");
        let is_font = ty.as_deref() == Some("fontFamily") || low.contains("font_family") || low.ends_with(".font");
        let is_dim = matches!(ty.as_deref(), Some("dimension" | "fontSize"))
            || low.contains("font_size")
            || low.contains("spacing");

        if is_color && let Some(hex) = dtcg_extract_color(&val) {
            if tokens.colors.primary.is_none()
                && (low.ends_with("primary") || low.contains("brand_primary") || low.contains("color.primary"))
            {
                tokens.colors.primary = Some(hex);
            } else if tokens.colors.secondary.is_none()
                && (low.ends_with("secondary") || low.contains("brand_secondary"))
            {
                tokens.colors.secondary = Some(hex);
            } else if tokens.colors.surface_subtle.is_none()
                && (low.contains("surface_subtle") || low.contains("bg_subtle") || low.contains("background_subtle"))
            {
                tokens.colors.surface_subtle = Some(hex);
            } else if tokens.colors.surface.is_none()
                && (low.ends_with("surface") || low.ends_with("background") || low.ends_with("bg"))
            {
                tokens.colors.surface = Some(hex);
            } else if tokens.colors.text_muted.is_none()
                && (low.contains("text_muted") || low.contains("text_secondary") || low.contains("muted"))
            {
                tokens.colors.text_muted = Some(hex);
            } else if tokens.colors.text.is_none()
                && (low.ends_with(".text") || low.ends_with("text_primary") || low.ends_with("foreground"))
            {
                tokens.colors.text = Some(hex);
            } else if tokens.colors.info.is_none() && low.contains("info") {
                tokens.colors.info = Some(hex);
            } else if tokens.colors.success.is_none() && low.contains("success") {
                tokens.colors.success = Some(hex);
            } else if tokens.colors.warning.is_none() && low.contains("warning") {
                tokens.colors.warning = Some(hex);
            } else if tokens.colors.danger.is_none()
                && (low.contains("danger") || low.contains("error"))
            {
                tokens.colors.danger = Some(hex);
            } else if low.contains("accent") {
                accent_candidates.push(hex);
            }
            continue;
        }

        if is_font && let Some(font_name) = dtcg_extract_font_family(&val) {
            if tokens.typography.heading_font_family.is_none()
                && (low.contains("heading") || low.contains("display"))
            {
                tokens.typography.heading_font_family = Some(font_name);
            } else if tokens.typography.mono_font_family.is_none()
                && (low.contains("mono") || low.contains("code"))
            {
                tokens.typography.mono_font_family = Some(font_name);
            } else if tokens.typography.font_family.is_none() {
                tokens.typography.font_family = Some(font_name);
            }
            continue;
        }

        if is_dim && let Some(pt) = dtcg_extract_pt(&val) {
            if low.contains("body") && tokens.typography.sizes.body.is_none() {
                tokens.typography.sizes.body = Some(pt);
            } else if low.ends_with("h1") && tokens.typography.sizes.h1.is_none() {
                tokens.typography.sizes.h1 = Some(pt);
            } else if low.ends_with("h2") && tokens.typography.sizes.h2.is_none() {
                tokens.typography.sizes.h2 = Some(pt);
            } else if low.ends_with("h3") && tokens.typography.sizes.h3.is_none() {
                tokens.typography.sizes.h3 = Some(pt);
            } else if low.contains("spacing") {
                tokens.spacing.scale.insert(path.clone(), pt);
            }
            continue;
        }

        if (low.contains("line_height") || low.contains("lineheight"))
            && tokens.typography.line_height.is_none()
            && let Some(n) = val.as_f64().filter(|&x| (1.0..=3.0).contains(&x))
        {
            tokens.typography.line_height = Some(n);
        }
    }

    if !accent_candidates.is_empty() {
        tokens.colors.accents = accent_candidates;
    }

    Ok(tokens)
}

fn collect_dtcg_tokens(
    obj: &serde_json::Map<String, serde_json::Value>,
    prefix: &str,
    inherited_type: Option<&str>,
    out: &mut BTreeMap<String, (Option<String>, serde_json::Value)>,
) {
    let group_type = obj
        .get("$type")
        .and_then(|v| v.as_str())
        .or(inherited_type);

    if let Some(val) = obj.get("$value") {
        if !prefix.is_empty() {
            out.insert(
                prefix.to_string(),
                (group_type.map(str::to_string), val.clone()),
            );
        }
        return;
    }

    for (k, v) in obj {
        if k.starts_with('$') {
            continue;
        }
        if let Some(child) = v.as_object() {
            let next_prefix = if prefix.is_empty() {
                k.clone()
            } else {
                format!("{prefix}.{k}")
            };
            collect_dtcg_tokens(child, &next_prefix, group_type, out);
        }
    }
}

fn dtcg_extract_color(val: &serde_json::Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if parse_hex_color(trimmed).is_some() {
            return Some(trimmed.to_string());
        }
    }
    if let Some(obj) = val.as_object()
        && let Some(hex) = obj.get("hex").and_then(|v| v.as_str())
        && parse_hex_color(hex.trim()).is_some()
    {
        return Some(hex.trim().to_string());
    }
    None
}

fn dtcg_extract_font_family(val: &serde_json::Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        let first = s.split(',').next()?.trim().trim_matches(['"', '\'']);
        return (!first.is_empty()).then(|| first.to_string());
    }
    if let Some(arr) = val.as_array()
        && let Some(first) = arr.first().and_then(|v| v.as_str())
    {
        let trimmed = first.trim().trim_matches(['"', '\'']);
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    None
}

fn dtcg_extract_pt(val: &serde_json::Value) -> Option<f64> {
    if let Some(n) = val.as_f64() {
        return Some(n);
    }
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if let Some(v) = trimmed.strip_suffix("pt") {
            return v.trim().parse::<f64>().ok();
        }
        if let Some(v) = trimmed.strip_suffix("px") {
            return v.trim().parse::<f64>().ok().map(|n| n * 0.75);
        }
        if let Some(v) = trimmed.strip_suffix("rem") {
            return v.trim().parse::<f64>().ok().map(|n| n * 12.0);
        }
        if let Some(v) = trimmed.strip_suffix("mm") {
            return v.trim().parse::<f64>().ok().map(|n| n * 72.0 / 25.4);
        }
        return trimmed.parse::<f64>().ok();
    }
    if let Some(obj) = val.as_object()
        && let Some(n) = obj.get("value").and_then(|v| v.as_f64())
    {
        let unit = obj.get("unit").and_then(|v| v.as_str()).unwrap_or("pt");
        return match unit {
            "px" => Some(n * 0.75),
            "rem" => Some(n * 12.0),
            "mm" => Some(n * 72.0 / 25.4),
            _ => Some(n),
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_DADS_CSS: &str = r#"
/* Excerpt from @digital-go-jp/design-tokens v2.1.0 (MIT) */
:root {
  --color-primitive-blue-50: #e8f1fe;
  --color-primitive-blue-900: #0017c1;
  --color-primitive-blue-1000: #00118f;
  --color-primitive-green-800: #197a4b;
  --color-primitive-red-800: #ec0000;
  --color-primitive-orange-800: #c74700;
  --color-primitive-cyan-800: #006f83;
  --color-primitive-purple-800: #6f2dbd;
  --color-neutral-white: #ffffff;
  --color-neutral-solid-gray-900: #1a1a1c;
  --color-semantic-accent-primary: var(--color-primitive-blue-900);
  --font-family-sans: "Noto Sans JP", -apple-system, BlinkMacSystemFont, sans-serif;
  --font-family-mono: "Noto Sans Mono", monospace;
  --font-size-16: 1rem;
  --font-size-20: 1.25rem;
  --font-size-24: 1.5rem;
  --font-size-32: 2rem;
  --font-size-36: 2.25rem;
  --font-size-57: 3.5625rem;
  --line-height-150: 1.5;
  --spacing-2: 8px;
  --spacing-4: 16px;
}
"#;

    #[test]
    fn imports_dads_css_and_maps_to_theme() {
        let tokens = import_dads_css(SAMPLE_DADS_CSS).expect("import dads css");
        assert_eq!(tokens.colors.primary.as_deref(), Some("#0017C1"));
        assert_eq!(tokens.colors.surface_subtle.as_deref(), Some("#E8F1FE"));
        assert_eq!(tokens.typography.font_family.as_deref(), Some("Noto Sans JP"));
        assert_eq!(tokens.typography.sizes.body, Some(12.0));
        assert_eq!(tokens.typography.sizes.h1, Some(24.0));
        assert_eq!(tokens.typography.sizes.slide_title, Some(27.0));
        assert_eq!(tokens.typography.sizes.slide_cover_title, Some(42.75));

        let theme = tokens.to_theme().expect("to_theme");
        assert_eq!(theme.color("accent1"), Some(Rgb(0x0017C1)));
        assert_eq!(theme.color("lt2"), Some(Rgb(0xE8F1FE)));
        assert_eq!(theme.color("dk1"), Some(Rgb(0x1A1A1C)));
        assert_eq!(theme.color("lt1"), Some(Rgb(0xFFFFFF)));
        assert_eq!(theme.color("hlink"), Some(Rgb(0x0017C1)));
        assert_eq!(theme.chart_colors.len(), 6);
        assert_eq!(theme.chart_colors[0], Rgb(0x0017C1));
        assert_eq!(theme.chart_colors[1], Rgb(0x197A4B));
        assert_eq!(theme.theme_fonts.minor.latin.as_deref(), Some("Noto Sans JP"));
        assert_eq!(theme.theme_fonts.major.east_asian.as_deref(), Some("Noto Sans JP"));
        assert_eq!(theme.body_size_hp, 1200);
        assert_eq!(theme.heading_sizes_hp[0], 2400);
        assert_eq!(theme.slide_title_hp, 2700);

        // Round-trip through generated YAML.
        let yaml = tokens.to_yaml();
        let reparsed = DesignTokens::from_yaml(&yaml).expect("reparse yaml");
        assert_eq!(reparsed.to_theme().unwrap(), theme);
    }

    #[test]
    fn parses_tokens_layouts_styles_and_slide_size() {
        let tokens = DesignTokens::from_yaml(
            r##"
name: test-ds
colors:
  primary: "#0017C1"
  surface_subtle: "#E8F1FE"
typography:
  font_family: "Noto Sans JP"
  sizes:
    body: "14px"
    h1: "28pt"
    slide_title: "32pt"
slide_size:
  preset: "4:3"
"##,
        )
        .expect("parse tokens");
        let theme = tokens.to_theme().unwrap();
        assert_eq!(theme.body_size_hp, 1050);
        assert_eq!(theme.heading_sizes_hp[0], 2800);
        assert_eq!(theme.slide_title_hp, 3200);
        assert_eq!(theme.slide_size, Some(EmuSize::new(9_144_000, 6_858_000)));

        let layouts = LayoutsConfig::from_yaml(
            r#"
layouts:
  - name: title
    master_layout: "タイトル スライド"
    role: cover
  - name: content
    master_layout: "タイトルとコンテンツ"
"#,
        )
        .expect("parse layouts");
        assert_eq!(layouts.layouts.len(), 2);
        assert_eq!(layouts.layouts[0].name, "title");

        let styles = StylesConfig::from_yaml(
            r#"
styles:
  heading_1:
    docx_style: "Heading1"
    based_on: "Normal"
"#,
        )
        .expect("parse styles");
        assert_eq!(
            styles.styles.get("heading_1").and_then(|s| s.docx_style.as_deref()),
            Some("Heading1")
        );
    }

    #[test]
    fn rejects_invalid_hex_and_invalid_names() {
        assert!(DesignTokens::from_yaml("colors:\n  primary: \"not-a-color\"\n").is_err());
        assert!(validate_name("").is_err());
        assert!(validate_name("../escape").is_err());
        assert!(validate_name("a/b").is_err());
    }

    #[test]
    fn parses_explicit_slide_size_tokens() {
        let parse_size = |w: &str, h: &str| {
            let yaml = format!("slide_size:\n  width: {w}\n  height: {h}\n");
            DesignTokens::from_yaml(&yaml)?.to_theme().map(|t| t.slide_size)
        };
        assert_eq!(
            parse_size("\"338.67mm\"", "\"190.5mm\"").unwrap(),
            Some(EmuSize::new(12_192_120, 6_858_000))
        );
        assert_eq!(
            parse_size("\"13.333in\"", "\"7.5in\"").unwrap(),
            Some(EmuSize::new(12_191_695, 6_858_000))
        );
        assert_eq!(
            parse_size("\"960pt\"", "\"540pt\"").unwrap(),
            Some(EmuSize::new(12_192_000, 6_858_000))
        );
        assert_eq!(
            parse_size("\"12192000emu\"", "\"6858000emu\"").unwrap(),
            Some(EmuSize::new(12_192_000, 6_858_000))
        );
        assert_eq!(
            parse_size("12192000", "6858000").unwrap(),
            Some(EmuSize::new(12_192_000, 6_858_000))
        );
        assert!(parse_size("\"25.4\"", "\"10\"").is_err());
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn resolves_project_before_system_and_errors_with_searched_locations() {
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("project");
        let system_dir = tmp.path().join("system-data/ibisOffice/DesignSystems");

        let proj_ds = project_dir.join("DesignSystems/brand");
        let sys_ds = system_dir.join("brand");
        let sys_only = system_dir.join("shared");
        std::fs::create_dir_all(&proj_ds).unwrap();
        std::fs::create_dir_all(&sys_ds).unwrap();
        std::fs::create_dir_all(&sys_only).unwrap();

        std::fs::write(
            proj_ds.join("tokens.yaml"),
            "colors:\n  primary: \"#0017C1\"\n",
        )
        .unwrap();
        std::fs::write(
            sys_ds.join("tokens.yaml"),
            "colors:\n  primary: \"#FF0000\"\n",
        )
        .unwrap();
        std::fs::write(
            sys_only.join("tokens.yaml"),
            "colors:\n  primary: \"#00825A\"\n",
        )
        .unwrap();
        // Optional base files are allowed to exist.
        std::fs::write(proj_ds.join("base.pptx"), b"placeholder").unwrap();
        std::fs::write(proj_ds.join("base.docx"), b"placeholder").unwrap();

        // Project wins over system when both exist.
        let loaded = load("brand", Some(&project_dir), Some(&system_dir)).unwrap();
        assert_eq!(loaded.scope, DesignSystemScope::Project);
        assert_eq!(loaded.theme().unwrap().primary, Rgb(0x0017C1));
        assert!(loaded.base_pptx.is_some());
        assert!(loaded.base_docx.is_some());

        // Falls through to system when not in project.
        let shared = load("shared", Some(&project_dir), Some(&system_dir)).unwrap();
        assert_eq!(shared.scope, DesignSystemScope::System);
        assert_eq!(shared.theme().unwrap().primary, Rgb(0x00825A));

        // Listing merges both with project taking precedence.
        let listed = list(Some(&project_dir), Some(&system_dir));
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].name, "brand");
        assert_eq!(listed[0].scope, DesignSystemScope::Project);
        assert_eq!(listed[1].name, "shared");
        assert_eq!(listed[1].scope, DesignSystemScope::System);

        // Missing design system errors clearly with both searched paths (never falls back).
        let err = load("missing-theme", Some(&project_dir), Some(&system_dir))
            .unwrap_err()
            .to_string();
        assert!(err.contains("missing-theme"), "{err}");
        assert!(
            err.contains(&project_dir.join("DesignSystems/missing-theme").display().to_string()),
            "{err}"
        );
        assert!(
            err.contains(&system_dir.join("missing-theme").display().to_string()),
            "{err}"
        );
    }
}
