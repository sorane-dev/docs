// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Design-system-driven document template foundation for Markdown → DOCX & PPTX.
//!
//! Provides:
//! - [`DocumentMeta`]: format-agnostic metadata IR (document/DS number, series,
//!   title, subtitle, date, organization, Normative/Informative conformance, draft
//!   stage & label) shared across DOCX and PPTX generators.
//! - Theme- and profile-driven DOCX rendering (cover page with pluggable
//!   [`CoverAccentStyle`], badge bar, sensitivity handling card, TOC, chapter &
//!   section headings, table styles, running header & right-aligned page footer).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ibis_doc_model::{
    AltText, Block, BorderStyle, Emu, EmuRect, EmuSize, FloatingAnchor, FlowAlign, FlowBorder, FlowCell, FlowCommand, FlowDocument,
    FlowParagraph, FlowRow, FlowRun, FlowRunKind, FlowRunStyle, FlowStyle, FlowStyles, FlowTable,
    LineHeight, Media, MediaFormat, MediaId, ParaFormat, Picture, PictureLook, Rgb, RunFormat, Shape, ShapeId, ShapeKind, StyleKind,
    TabAlign, TabChange, TabLeader, TabStop, ThemeFontLang, Watermark,
};

use crate::design_system::{
    AiDisclosurePlacement, ChapterHeadingStyle, CoverAccentStyle, DesignSystemTheme, DocumentTemplateProfile,
    SectionRuleStyle, TableVisualStyle,
};
use crate::design_system_lint::wcag_contrast_ratio;
use crate::sensitivity::SensitivityLabel;

use ibis_doc_model::EMU_PER_POINT as EMU_PER_PT;

// Neutral UI & Draft badge colours shared across design systems.
// TABLE_BORDER (#8E95A0) achieves >= 3.0:1 against white (WCAG 2.1 SC 1.4.11 Non-text Contrast).
const TABLE_STRIPE: Rgb = Rgb(0xF8FAFC);
const TABLE_BORDER: Rgb = Rgb(0x8E95A0);
const TOC_RULE: Rgb = Rgb(0x64748B);
pub(super) const DRAFT_BG: Rgb = Rgb(0xFFF7ED);
pub(super) const DRAFT_BORDER: Rgb = Rgb(0xC2410C);
pub(super) const DRAFT_TEXT: Rgb = Rgb(0x9A3412);

/// Bookmark markers delimiting auto-generated cover/TOC chrome so DOCX → Markdown
/// round-trip export cleanly omits synthetic template blocks without duplicating them.
pub(super) const COVER_START_BOOKMARK: &str = "_sorane_cover_start";
pub(super) const COVER_END_BOOKMARK: &str = "_sorane_cover_end";
pub(super) const AI_DISCLOSURE_BOOKMARK: &str = "_sorane_ai_disclosure";
pub(super) const TOC_HEADING_BOOKMARK: &str = "_sorane_toc_heading";
pub(super) const TOC_BREAK_BOOKMARK: &str = "_sorane_toc_break";

/// Normative / Informative conformance classification shown on guideline covers & slides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NormativeStatus {
    Normative,
    Informative,
}

impl NormativeStatus {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Normative => "Normative",
            Self::Informative => "Informative",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "normative" | "規定" | "規範" | "mandatory" | "true" => Some(Self::Normative),
            "informative" | "参考" | "情報" | "解説" | "false" => Some(Self::Informative),
            _ => None,
        }
    }
}

/// Format-agnostic document metadata IR parsed from YAML frontmatter and shared by DOCX & PPTX.
#[derive(Clone, Debug)]
pub(super) struct DocumentMeta {
    pub(super) ds_number: Option<String>,
    pub(super) series: Option<String>,
    pub(super) title: Option<String>,
    pub(super) subtitle: Option<String>,
    pub(super) date: Option<String>,
    pub(super) organization: Option<String>,
    pub(super) lang: Option<String>,
    pub(super) normative_status: Option<NormativeStatus>,
    pub(super) is_draft: bool,
    pub(super) draft_label: Option<String>,
    pub(super) version: Option<String>,
    pub(super) draft_watermark: bool,
    transparent_tables: Option<bool>,
    pub(super) cover: bool,
    pub(super) default_design_system: &'static str,
    pub(super) has_explicit_page_size: bool,
    pub(super) has_explicit_margins: bool,
    pub(super) has_explicit_header: bool,
    pub(super) has_explicit_footer: bool,
    pub(super) has_explicit_watermark: bool,
}

impl DocumentMeta {
    /// Formatted draft badge text (e.g. `"DRAFT"` or `"DRAFT  v0.3"`).
    pub(super) fn effective_draft_badge(&self) -> Option<String> {
        if !self.is_draft {
            return None;
        }
        if let Some(custom) = self.draft_label.as_deref().filter(|s| !s.trim().is_empty()) {
            return Some(custom.trim().to_string());
        }
        if let Some(ver) = self.version.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(format!("DRAFT  {}", ver.trim()))
        } else {
            Some("DRAFT".to_string())
        }
    }

    /// Running footer/header document identifier (e.g. `"DS-671.1  ユーザビリティ導入ガイドブック"`).
    pub(super) fn running_doc_title(&self) -> String {
        match (self.ds_number.as_deref(), self.title.as_deref()) {
            (Some(ds), Some(t)) => format!("{ds}  {t}"),
            (Some(ds), None) => ds.to_string(),
            (None, Some(t)) => t.to_string(),
            (None, None) => String::new(),
        }
    }

    /// Whether any cover/slide badge metadata is present (useful for PPTX badge rendering).
    pub(super) fn has_slide_badges(&self) -> bool {
        self.ds_number.is_some() || self.normative_status.is_some() || self.is_draft
    }
}

/// Concrete palette & font set resolved from [`DesignSystemTheme`].
struct ResolvedStyle<'a> {
    primary: Rgb,
    secondary: Rgb,
    text: Rgb,
    muted: Rgb,
    tint: Rgb,
    border_accent: Rgb,
    heading_font: String,
    body_font: String,
    east_asian_font: String,
    profile: &'a DocumentTemplateProfile,
}

impl<'a> ResolvedStyle<'a> {
    fn from_theme(theme: &DesignSystemTheme, profile: &'a DocumentTemplateProfile) -> Self {
        let primary = theme.primary;
        let secondary = theme.secondary;
        let text = theme.text;
        let muted = ensure_contrast(blend_rgb(text, Rgb::WHITE, 40), theme.surface, 4.5);
        let tint = if theme.surface_subtle == Rgb::WHITE {
            blend_rgb(primary, Rgb::WHITE, 90)
        } else {
            theme.surface_subtle
        };
        let border_accent = blend_rgb(primary, Rgb::WHITE, 75);
        let body_font = theme
            .body_font
            .clone()
            .unwrap_or_else(|| "Noto Sans JP".to_string());
        let heading_font = theme
            .heading_font
            .clone()
            .unwrap_or_else(|| body_font.clone());
        let east_asian_font = theme
            .east_asian_font
            .clone()
            .unwrap_or_else(|| "Noto Sans JP".to_string());

        Self {
            primary,
            secondary,
            text,
            muted,
            tint,
            border_accent,
            heading_font,
            body_font,
            east_asian_font,
            profile,
        }
    }
}

fn blend_rgb(a: Rgb, b: Rgb, pct_b: u32) -> Rgb {
    let pct_a = 100u32.saturating_sub(pct_b);
    let mix = |ca: u8, cb: u8| -> u8 {
        ((u32::from(ca) * pct_a + u32::from(cb) * pct_b + 50) / 100).min(255) as u8
    };
    Rgb::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// Adjust `fg` toward black (on light backgrounds) or white (on dark backgrounds) until
/// the WCAG 2.1 contrast ratio against `bg` reaches at least `min_ratio`.
pub(crate) fn ensure_contrast(fg: Rgb, bg: Rgb, min_ratio: f64) -> Rgb {
    if wcag_contrast_ratio(fg, bg) >= min_ratio {
        return fg;
    }
    let target = if wcag_contrast_ratio(Rgb::BLACK, bg) >= wcag_contrast_ratio(Rgb::WHITE, bg) {
        Rgb::BLACK
    } else {
        Rgb::WHITE
    };
    for step in (5..=100).step_by(5) {
        let candidate = blend_rgb(fg, target, step);
        if wcag_contrast_ratio(candidate, bg) >= min_ratio {
            return candidate;
        }
    }
    target
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        s[1..s.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    } else {
        s.to_string()
    }
}

fn parse_optional_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

fn parse_bool_str(s: &str) -> bool {
    parse_optional_bool(s).unwrap_or(false)
}

fn is_dads_template_alias(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().replace('_', "-").as_str(),
        "ds-guideline"
            | "dads-guideline"
            | "digital-agency-guideline"
            | "ds671"
            | "ds-671"
            | "ds-guidebook"
    )
}

fn is_generic_template_alias(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().replace('_', "-").as_str(),
        "guideline" | "guidebook" | "standard" | "spec" | "specification" | "report" | "design-system"
    )
}

/// Parse top-level YAML frontmatter into a shared [`DocumentMeta`].
///
/// Activates templated rendering when:
/// - `doc_template` / `document_template` / `template` selects a guideline/spec/report template, OR
/// - `design_system` is specified AND at least one structured document metadata field
///   (`ds_number`, `doc_number`, `document_id`, `normative_status`, `conformance`, `normative`,
///   `series`, `document_series`, `draft`, or draft `status`) is present.
pub(super) fn parse_frontmatter(fm: &str, ds_name: Option<&str>) -> Option<DocumentMeta> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for raw_line in fm.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || raw_line.starts_with(char::is_whitespace)
        {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase().replace('-', "_");
            let val = unquote(v);
            if !val.is_empty() {
                map.insert(key, val);
            }
        }
    }

    let raw_template = map
        .get("doc_template")
        .or_else(|| map.get("document_template"))
        .or_else(|| map.get("template"))
        .map(String::as_str);

    let is_dads_alias = raw_template.is_some_and(is_dads_template_alias);
    let is_generic_alias = raw_template.is_some_and(is_generic_template_alias);
    let explicit_template = is_dads_alias || is_generic_alias;

    let ds_number = map
        .get("ds_number")
        .or_else(|| map.get("doc_number"))
        .or_else(|| map.get("document_id"))
        .or_else(|| map.get("文書番号"))
        .cloned();
    let series = map
        .get("series")
        .or_else(|| map.get("document_series"))
        .or_else(|| map.get("シリーズ"))
        .cloned();
    let normative_status = map
        .get("normative_status")
        .or_else(|| map.get("conformance"))
        .or_else(|| map.get("document_status"))
        .or_else(|| map.get("normative"))
        .or_else(|| map.get("位置づけ"))
        .and_then(|v| NormativeStatus::parse(v));

    let status_is_draft = map
        .get("status")
        .or_else(|| map.get("stage"))
        .or_else(|| map.get("ステータス"))
        .is_some_and(|s| {
            let low = s.trim().to_ascii_lowercase();
            low.contains("draft")
                || low.contains("wip")
                || low.contains("review")
                || low.contains("ドラフト")
                || low.contains("素案")
                || low.contains("案")
                || low.contains("作業中")
                || low.contains("検討中")
        });
    let flag_is_draft = map.get("draft").is_some_and(|v| parse_bool_str(v));
    let is_draft = flag_is_draft || status_is_draft;

    let has_structured_meta =
        ds_number.is_some() || normative_status.is_some() || series.is_some() || is_draft;

    if !explicit_template && !(ds_name.is_some() && has_structured_meta) {
        return None;
    }

    let title = map.get("title").cloned();
    let subtitle = map
        .get("subtitle")
        .or_else(|| map.get("english_title"))
        .or_else(|| map.get("title_en"))
        .or_else(|| map.get("subject"))
        .cloned();
    let date = map
        .get("date")
        .or_else(|| map.get("published_date"))
        .or_else(|| map.get("issue_date"))
        .or_else(|| map.get("発行日"))
        .cloned();
    let organization = map
        .get("organization")
        .or_else(|| map.get("publisher"))
        .or_else(|| map.get("author"))
        .or_else(|| map.get("creator"))
        .or_else(|| map.get("発行組織"))
        .cloned();
    let lang = map
        .get("lang")
        .or_else(|| map.get("language"))
        .or_else(|| map.get("言語"))
        .cloned();
    let version = map
        .get("version")
        .or_else(|| map.get("版"))
        .or_else(|| map.get("バージョン"))
        .cloned();
    let draft_label = map
        .get("draft_label")
        .or_else(|| map.get("status_label"))
        .or_else(|| map.get("ドラフトラベル"))
        .cloned();

    let draft_watermark = map
        .get("draft_watermark")
        .map_or(true, |v| parse_bool_str(v));
    let transparent_tables = map.get("transparent_tables").and_then(|v| parse_optional_bool(v));
    let cover = map.get("cover").map_or(true, |v| parse_bool_str(v));

    let has_explicit_page_size = map.contains_key("size")
        || map.contains_key("paper")
        || map.contains_key("page");
    let has_explicit_margins = map.contains_key("margins")
        || map.contains_key("margin_top")
        || map.contains_key("margin_bottom")
        || map.contains_key("margin_left")
        || map.contains_key("margin_right");
    let has_explicit_header = map.contains_key("header");
    let has_explicit_footer = map.contains_key("footer");
    let has_explicit_watermark = map.contains_key("watermark");

    Some(DocumentMeta {
        ds_number,
        series,
        title,
        subtitle,
        date,
        organization,
        lang,
        normative_status,
        is_draft,
        draft_label,
        version,
        draft_watermark,
        transparent_tables,
        cover,
        default_design_system: if is_dads_alias { "dads" } else { "dads" },
        has_explicit_page_size,
        has_explicit_margins,
        has_explicit_header,
        has_explicit_footer,
        has_explicit_watermark,
    })
}

/// Parse metadata for PPTX slides without requiring `doc_template` (any frontmatter with
/// `doc_number` / `ds_number` / `normative_status` / `draft` / `status: draft` works).
pub(super) fn parse_presentation_meta(fm: &str, ds_name: Option<&str>) -> Option<DocumentMeta> {
    if let Some(meta) = parse_frontmatter(fm, ds_name) {
        return Some(meta);
    }
    parse_frontmatter(fm, Some("default"))
}

pub(super) fn contains_cjk_char(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c,
            '\u{3000}'..='\u{30FF}'
                | '\u{3400}'..='\u{9FFF}'
                | '\u{AC00}'..='\u{D7AF}'
                | '\u{F900}'..='\u{FAFF}'
                | '\u{FF00}'..='\u{FFEF}'
        )
    })
}

fn flow_body_has_cjk(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| match block {
        Block::Paragraph(p) => contains_cjk_char(&p.text()),
        Block::Table(t) => t
            .rows
            .iter()
            .flat_map(|r| &r.cells)
            .any(|c| flow_body_has_cjk(&c.blocks)),
    })
}

fn effective_body_line_height_240(
    meta: &DocumentMeta,
    doc: &FlowDocument,
    rs: &ResolvedStyle<'_>,
    body_has_cjk: bool,
) -> u32 {
    if rs.profile.line_height_explicit {
        return rs.profile.line_height_240;
    }
    let is_cjk_tag = |s: &str| {
        let low = s.trim().to_ascii_lowercase();
        low.starts_with("ja") || low.starts_with("zh") || low.starts_with("ko")
    };
    let title_has_cjk = meta.title.as_deref().is_some_and(contains_cjk_char);
    let doc_lang_cjk = doc
        .theme_font_lang
        .as_ref()
        .and_then(|l| l.val.as_deref())
        .is_some_and(is_cjk_tag);
    let uses_east_asian = crate::design_system::is_east_asian_font_name(&rs.body_font)
        || meta.lang.as_deref().is_some_and(is_cjk_tag)
        || doc_lang_cjk
        || (meta.lang.is_none()
            && (body_has_cjk || title_has_cjk)
            && crate::design_system::is_east_asian_font_name(&rs.east_asian_font));
    if uses_east_asian {
        rs.profile.line_height_240.min(240)
    } else {
        rs.profile.line_height_240
    }
}

/// Apply page geometry, typography, heading rules, and optional draft watermark from
/// [`DesignSystemTheme`] + [`DocumentTemplateProfile`].
pub(super) fn apply_page_and_styles(
    meta: &DocumentMeta,
    theme: &DesignSystemTheme,
    doc: &mut FlowDocument,
    styles: &mut FlowStyles,
    body_has_cjk: bool,
) {
    let default_profile = DocumentTemplateProfile::default();
    let profile = theme.document_profile.as_ref().unwrap_or(&default_profile);
    let rs = ResolvedStyle::from_theme(theme, profile);

    // WCAG 2.4.2 (Page Titled) & 3.1.1 (Language of Page): propagate title, creator, and language
    if doc.properties.title.is_none()
        && let Some(title) = meta.title.as_deref().filter(|s| !s.trim().is_empty())
    {
        doc.properties.title = Some(title.trim().to_string());
    }
    if doc.properties.creator.is_none()
        && let Some(org) = meta.organization.as_deref().filter(|s| !s.trim().is_empty())
    {
        doc.properties.creator = Some(org.trim().to_string());
    }
    if doc.theme_font_lang.is_none() {
        let resolved_lang = meta.lang.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if let Some(lang) = resolved_lang {
            let lower = lang.to_ascii_lowercase();
            let (val, east_asia) = if lower.starts_with("ja") {
                (Some("en-US".to_string()), Some(if lang.eq_ignore_ascii_case("ja") { "ja-JP".to_string() } else { lang.to_string() }))
            } else if lower.starts_with("zh") || lower.starts_with("ko") {
                (Some("en-US".to_string()), Some(lang.to_string()))
            } else {
                (Some(lang.to_string()), Some("ja-JP".to_string()))
            };
            doc.theme_font_lang = Some(ThemeFontLang { val, east_asia, bidi: None });
        } else if meta.default_design_system == "dads"
            || meta.title.as_deref().is_some_and(|t| t.chars().any(|c| c >= '\u{3000}'))
        {
            doc.theme_font_lang = Some(ThemeFontLang {
                val: Some("en-US".to_string()),
                east_asia: Some("ja-JP".to_string()),
                bidi: None,
            });
        }
    }

    if !meta.has_explicit_page_size {
        doc.page.size = EmuSize::new(11_906 * 635, 16_838 * 635); // A4 portrait
    }
    if !meta.has_explicit_margins {
        doc.page.top = profile.margin_top_emu;
        doc.page.bottom = profile.margin_bottom_emu;
        doc.page.left = profile.margin_left_emu;
        doc.page.right = profile.margin_right_emu;
    }

    // Body defaults
    let body_hp = profile.body_size_hp;
    let body_line_height_240 = effective_body_line_height_240(meta, doc, &rs, body_has_cjk);
    styles.defaults_run.font = Some(rs.body_font.clone());
    styles.defaults_run.h_ansi_font = Some(rs.body_font.clone());
    styles.defaults_run.east_asian_font = Some(rs.east_asian_font.clone());
    styles.defaults_run.size = Some(body_hp);
    styles.defaults_run.cs_size = Some(body_hp);
    styles.defaults_run.color = Some(rs.text);

    if let Some(normal_id) = styles
        .default_paragraph
        .clone()
        .or_else(|| styles.paragraph_style_named("Normal").map(str::to_string))
        && let Some(st) = styles.styles.get_mut(&normal_id)
    {
        st.run.font = Some(rs.body_font.clone());
        st.run.h_ansi_font = Some(rs.body_font.clone());
        st.run.east_asian_font = Some(rs.east_asian_font.clone());
        st.run.size = Some(body_hp);
        st.run.cs_size = Some(body_hp);
        st.run.color = Some(rs.text);
        st.run.theme_color = None;
        st.para.line = Some(LineHeight::Auto(body_line_height_240));
        st.para.after = Some(6 * EMU_PER_PT);
    }

    let h1_border: (Option<FlowBorder>, Option<FlowBorder>) = match profile.chapter_heading {
        ChapterHeadingStyle::BottomRule => (
            Some(FlowBorder {
                width: (2.0 * EMU_PER_PT as f64) as Emu,
                color: rs.primary,
                style: BorderStyle::Single,
                space: 6 * EMU_PER_PT,
                art: None,

                auto: false,

                theme: None,
            }),
            None,
        ),
        ChapterHeadingStyle::LeftAccentBar => (
            None,
            Some(FlowBorder {
                width: (4.0 * EMU_PER_PT as f64) as Emu,
                color: rs.primary,
                style: BorderStyle::Single,
                space: 8 * EMU_PER_PT,
                art: None,

                auto: false,

                theme: None,
            }),
        ),
        ChapterHeadingStyle::OversizedNumeralStack | ChapterHeadingStyle::Plain => (None, None),
    };

    let (h2_top_border, h2_bottom_border) = match profile.section_rule {
        SectionRuleStyle::TopDotted => (
            Some(FlowBorder {
                width: (1.5 * EMU_PER_PT as f64) as Emu,
                color: rs.primary,
                style: BorderStyle::Dotted,
                space: 8 * EMU_PER_PT,
                art: None,

                auto: false,

                theme: None,
            }),
            None,
        ),
        SectionRuleStyle::TopSolid => (
            Some(FlowBorder {
                width: (1.0 * EMU_PER_PT as f64) as Emu,
                color: rs.primary,
                style: BorderStyle::Single,
                space: 8 * EMU_PER_PT,
                art: None,

                auto: false,

                theme: None,
            }),
            None,
        ),
        SectionRuleStyle::BottomThin => (
            None,
            Some(FlowBorder {
                width: (0.75 * EMU_PER_PT as f64) as Emu,
                color: rs.border_accent,
                style: BorderStyle::Single,
                space: 4 * EMU_PER_PT,
                art: None,

                auto: false,

                theme: None,
            }),
        ),
        SectionRuleStyle::None => (None, None),
    };

    let normal_id = styles.default_paragraph.clone();
    let heading_specs: [(u8, u32, Rgb, i64, i64); 6] = [
        (1, 2000, rs.primary, 18, 10),
        (2, 1400, rs.primary, 16, 8),
        (3, 1150, rs.primary, 12, 5),
        (4, 1050, rs.secondary, 8, 4),
        (5, 1000, rs.secondary, 6, 3),
        (6, 950, rs.muted, 6, 3),
    ];

    for (level, size_hp, color, before_pt, after_pt) in heading_specs {
        let name = format!("heading {level}");
        let id = styles
            .paragraph_style_named(&name)
            .map(str::to_string)
            .unwrap_or_else(|| format!("Heading{level}"));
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
            para: ParaFormat::default(),
            run: RunFormat::default(),
        });
        entry.para.before = Some(before_pt * EMU_PER_PT);
        entry.para.after = Some(after_pt * EMU_PER_PT);
        entry.para.keep_next = Some(true);
        entry.para.keep_lines = Some(true);
        entry.para.align = Some(FlowAlign::Left);
        if level == 1 {
            if let Some(b) = h1_border.0 {
                entry.para.borders[2] = Some(Some(b));
            }
            if let Some(b) = h1_border.1 {
                entry.para.borders[3] = Some(Some(b));
                entry.para.left = Some(4 * EMU_PER_PT);
            }
        } else if level == 2 {
            if let Some(b) = h2_top_border {
                entry.para.borders[0] = Some(Some(b));
            }
            if let Some(b) = h2_bottom_border {
                entry.para.borders[2] = Some(Some(b));
            }
        }
        entry.run.bold = Some(true);
        entry.run.size = Some(size_hp);
        entry.run.cs_size = Some(size_hp);
        entry.run.color = Some(color);
        entry.run.theme_color = None;
        entry.run.font = Some(rs.heading_font.clone());
        entry.run.h_ansi_font = Some(rs.heading_font.clone());
        entry.run.east_asian_font = Some(rs.east_asian_font.clone());
    }

    // Automatic subtle DRAFT watermark when in draft stage and user didn't specify one
    if meta.is_draft
        && meta.draft_watermark
        && !meta.has_explicit_watermark
        && doc.watermark.is_none()
    {
        doc.watermark = Some(Watermark {
            text: "DRAFT".to_string(),
            font: rs.heading_font,
            color: Rgb(0xD8DCE6),
            semitransparent: true,
            rotation: -45,
            size: None,
        });
    }
}

/// Apply post-parse design-system document layout:
/// - Style body tables according to [`TableVisualStyle`]
/// - Style TOC entries with configurable `toc_title` and chapter dividers
/// - Format chapter H1 headings according to [`ChapterHeadingStyle`]
/// - Prepend cover page with [`CoverAccentStyle`], badges, and handling notice card
/// - Set running header and right-aligned running footer (suppressed on cover via `title_page`)
pub(super) fn apply_postprocess(
    meta: &DocumentMeta,
    theme: &DesignSystemTheme,
    sensitivity: Option<&SensitivityLabel>,
    doc: &mut FlowDocument,
    media: &mut Vec<Media>,
    next_media_id: &mut u64,
) {
    let default_profile = DocumentTemplateProfile::default();
    let profile = theme.document_profile.as_ref().unwrap_or(&default_profile);
    let rs = ResolvedStyle::from_theme(theme, profile);

    let mut next_id = doc.new_id().max(1000);
    let mut fresh_id = || {
        let id = next_id;
        next_id += 1;
        id
    };

    // Use the effective mark here: a custom watermark can be present on a
    // published document, and a draft can explicitly suppress its mark.
    let transparent_tables = meta.transparent_tables.unwrap_or(doc.watermark.is_some());
    let body_line_height_240 =
        effective_body_line_height_240(meta, doc, &rs, flow_body_has_cjk(&doc.body));
    for block in &mut doc.body {
        if let Block::Table(table) = block {
            style_table(
                table,
                &rs,
                &doc.styles,
                true,
                transparent_tables,
                body_line_height_240,
            );
        }
    }

    // 1b. Harmonize GitHub Alert / callout accents with the theme's semantic palette
    apply_semantic_callout_colors(doc, theme);

    let content_width = (doc.page.size.width - doc.page.left - doc.page.right).max(1_000_000);
    // 2. Style TOC blocks if `::: toc` was expanded
    style_toc_section(doc, &rs, content_width, &mut fresh_id);

    // 3. Format H1 chapter headings
    format_chapter_headings(doc, &rs);

    // 4. Prepend cover page
    if meta.cover {
        let cover_blocks = build_cover_blocks(
            meta,
            &rs,
            sensitivity,
            content_width,
            doc,
            media,
            next_media_id,
            &mut fresh_id,
        );
        doc.body.splice(0..0, cover_blocks);
        doc.title_page = true;
        doc.header_first.clear();
        doc.footer_first.clear();
        doc.linked[2] = false;
        doc.linked[3] = false;
    }

    // 5. Running header (pages 2+)
    if !meta.has_explicit_header {
        if let Some(header_p) = build_running_header(meta, &rs, sensitivity, &doc.styles, &mut fresh_id) {
            doc.header = vec![Block::Paragraph(header_p)];
            doc.linked[0] = false;
        }
    }

    // 6. Running footer (pages 2+): left doc title, right `<prefix>{page}`
    if !meta.has_explicit_footer {
        let footer_p = build_running_footer(meta, &rs, content_width, &doc.styles, &mut fresh_id);
        doc.footer = vec![Block::Paragraph(footer_p)];
        doc.linked[1] = false;
    }
    match profile.ai_disclosure_placement {
        Some(AiDisclosurePlacement::Colophon) => {
            if let Some(notice) = disclosure_paragraph(meta, doc, &rs, fresh_id(), true) {
                doc.body.push(notice);
            }
        }
        Some(AiDisclosurePlacement::Footer) => {
            if let Some(notice) = disclosure_paragraph(meta, doc, &rs, fresh_id(), false) {
                doc.footer.push(notice);
                doc.linked[1] = false;
            }
        }
        _ => {}
    }
}

fn disclosure_paragraph(meta: &DocumentMeta, doc: &FlowDocument, rs: &ResolvedStyle<'_>, id: u32, include_note: bool) -> Option<Block> {
    let disclosure = crate::ai_disclosure::from_properties(&doc.properties)?;
    let japanese = meta.lang.as_deref().unwrap_or("ja").starts_with("ja");
    let label = match (disclosure.code, japanese) {
        ("trainedAlgorithmicMedia", true) => "AI生成",
        ("trainedAlgorithmicMedia", false) => "AI-generated",
        ("compositeWithTrainedAlgorithmicMedia" | "compositeSynthetic", true) => "一部にAIを使用",
        ("compositeWithTrainedAlgorithmicMedia" | "compositeSynthetic", false) => "AI-assisted",
        ("algorithmicMedia", true) => "アルゴリズムによる生成",
        ("algorithmicMedia", false) => "Algorithmically generated",
        ("humanEdits", true) => "人による編集",
        ("humanEdits", false) => "Human-edited",
        (_, true) => "デジタル制作",
        (_, false) => "Digitally created",
    };
    let text = match disclosure.note.as_deref().filter(|_| include_note) {
        Some(note) => format!("{label} — {note}"),
        None => label.into(),
    };
    let mut paragraph = FlowParagraph {
        id,
        style: doc.styles.default_paragraph.clone(),
        runs: vec![styled_run(&text, 900, false, rs.muted, rs, false)],
        bookmarks: vec![AI_DISCLOSURE_BOOKMARK.into()],
        ..FlowParagraph::default()
    };
    paragraph.resolve(&doc.styles);
    Some(Block::Paragraph(paragraph))
}

/// Changing a watermark after opening a generated DADS document must also
/// change its automatic row fills. Keep both changes in the same undo step.
/// Leave other Word files, manual fills and explicit template choices alone.
pub fn watermark_commands(doc: &FlowDocument, watermark: Option<Watermark>) -> Vec<FlowCommand> {
    let enabled = watermark.is_some();
    let mut commands = vec![FlowCommand::SetWatermark { watermark, sections: Vec::new() }];
    if (!enabled && doc.watermark.is_none()) || !doc.section_watermarks.is_empty() {
        return commands;
    }
    let Some(fm) = super::roundtrip::saved_unknown_frontmatter(&doc.properties) else { return commands };
    let ds = super::extract_design_system_name(&fm);
    let Some(meta) = parse_frontmatter(&fm, ds.as_deref()) else { return commands };
    let name = ds.as_deref().unwrap_or(meta.default_design_system).to_ascii_lowercase();
    if meta.transparent_tables.is_some() || !matches!(name.as_str(), "dads" | "digital-agency" | "digital_agency") {
        return commands;
    }

    let theme = super::slide_layout::builtin_design_system_theme("dads");
    for (index, block) in doc.body.iter().enumerate() {
        let Block::Table(table) = block else { continue };
        // The DADS table has a repeated heading with a 1.5 pt accent rule.
        // In particular, skip badge tables and tables inserted by the user.
        let Some(header) = table.rows.first().filter(|row| row.header) else { continue };
        let rule = header.cells.first().and_then(|cell| cell.own_borders[2].flatten());
        if !rule.is_some_and(|b| b.color == theme.primary && b.width == 3 * EMU_PER_PT / 2) {
            continue;
        }
        let mut updated = None;
        for (i, row) in table.rows.iter().enumerate() {
            let fill = if row.header {
                theme.surface_subtle
            } else if i % 2 == 0 {
                TABLE_STRIPE
            } else {
                continue;
            };
            let (before, after) = if enabled { (Some(fill), None) } else { (None, Some(fill)) };
            for (j, cell) in row.cells.iter().enumerate() {
                if cell.shading == before && cell.shading_pattern.is_none() && cell.style_fill.is_none() {
                    let copy = updated.get_or_insert_with(|| table.clone());
                    copy.rows[i].cells[j].shading = after;
                }
            }
        }
        if let Some(updated) = updated {
            commands.push(FlowCommand::ReplaceBlockRange {
                container: ibis_doc_model::Container::Body,
                index,
                remove: 1,
                blocks: vec![Block::Table(updated)],
            });
        }
    }
    commands
}

fn style_table(
    table: &mut FlowTable,
    rs: &ResolvedStyle<'_>,
    styles: &FlowStyles,
    update_table_borders: bool,
    transparent: bool,
    body_line_height_240: u32,
) {
    let thin_border = FlowBorder {
        width: (0.5 * EMU_PER_PT as f64) as Emu,
        color: TABLE_BORDER,
        style: BorderStyle::Single,
        space: 0,
        art: None,

        auto: false,

        theme: None,
    };
    let header_bottom = FlowBorder {
        width: (1.5 * EMU_PER_PT as f64) as Emu,
        color: rs.primary,
        style: BorderStyle::Single,
        space: 0,
        art: None,

        auto: false,

        theme: None,
    };
    let header_edge = FlowBorder {
        width: (0.5 * EMU_PER_PT as f64) as Emu,
        color: rs.border_accent,
        style: BorderStyle::Single,
        space: 0,
        art: None,

        auto: false,

        theme: None,
    };
    let booktabs_top = FlowBorder {
        width: (1.25 * EMU_PER_PT as f64) as Emu,
        color: rs.text,
        style: BorderStyle::Single,
        space: 0,
        art: None,

        auto: false,

        theme: None,
    };
    let booktabs_mid = FlowBorder {
        width: (0.75 * EMU_PER_PT as f64) as Emu,
        color: rs.text,
        style: BorderStyle::Single,
        space: 0,
        art: None,

        auto: false,

        theme: None,
    };

    if update_table_borders {
        match rs.profile.table_style {
            TableVisualStyle::MinimalHorizontal => {
                table.borders = [
                    Some(Some(booktabs_top)),
                    Some(None),
                    Some(Some(booktabs_top)),
                    Some(None),
                    Some(Some(thin_border)),
                    Some(None),
                ];
            }
            TableVisualStyle::TintHeaderAccentBottom | TableVisualStyle::SolidHeader => {
                table.borders = [
                    Some(Some(thin_border)),
                    Some(Some(thin_border)),
                    Some(Some(thin_border)),
                    Some(Some(thin_border)),
                    Some(Some(thin_border)),
                    Some(Some(thin_border)),
                ];
            }
        }
    }

    let row_count = table.rows.len();
    for (r_idx, row) in table.rows.iter_mut().enumerate() {
        let is_header = row.header || r_idx == 0;
        if r_idx == 0 {
            // WCAG 1.3.1 / PDF/UA: emit <w:tblHeader/> so Word, LibreOffice, and screen readers
            // treat the first row as semantic TH headers and repeat it across page breaks.
            row.header = true;
        }
        // Prevent table rows from splitting mid-line across page boundaries (<w:cantSplit/>).
        row.cant_split = true;
        let is_last = r_idx + 1 == row_count;
        let is_stripe = !is_header && r_idx % 2 == 0;

        for cell in &mut row.cells {
            cell.margins = [
                5 * EMU_PER_PT,
                7 * EMU_PER_PT,
                5 * EMU_PER_PT,
                7 * EMU_PER_PT,
            ];

            // Word cell shading is a solid fill. Omit it entirely so the
            // header watermark shows through both the editor and the DOCX.
            // In particular, clear the header fill from the Markdown parser.
            let fill = |color| (!transparent).then_some(color);
            cell.shading = match rs.profile.table_style {
                TableVisualStyle::MinimalHorizontal => None,
                TableVisualStyle::TintHeaderAccentBottom if is_header => fill(rs.tint),
                TableVisualStyle::SolidHeader if is_header => fill(rs.primary),
                _ if is_stripe => fill(TABLE_STRIPE),
                _ => cell.shading,
            };

            match rs.profile.table_style {
                TableVisualStyle::TintHeaderAccentBottom => {
                    if is_header {
                        cell.borders = [
                            Some(header_edge),
                            Some(header_edge),
                            Some(header_bottom),
                            Some(header_edge),
                        ];
                        cell.own_borders = [
                            Some(Some(header_edge)),
                            Some(Some(header_edge)),
                            Some(Some(header_bottom)),
                            Some(Some(header_edge)),
                        ];
                    } else {
                        cell.borders = [Some(thin_border); 4];
                    }
                }
                TableVisualStyle::SolidHeader => {
                    if is_header {
                        cell.borders = [Some(header_bottom); 4];
                        cell.own_borders = [Some(Some(header_bottom)); 4];
                    } else {
                        cell.borders = [Some(thin_border); 4];
                    }
                }
                TableVisualStyle::MinimalHorizontal => {
                    if is_header {
                        cell.borders = [Some(booktabs_top), None, Some(booktabs_mid), None];
                        cell.own_borders = [
                            Some(Some(booktabs_top)),
                            Some(None),
                            Some(Some(booktabs_mid)),
                            Some(None),
                        ];
                    } else if is_last {
                        cell.borders = [None, None, Some(booktabs_top), None];
                        cell.own_borders = [
                            Some(None),
                            Some(None),
                            Some(Some(booktabs_top)),
                            Some(None),
                        ];
                    } else {
                        cell.borders = [None, None, Some(thin_border), None];
                        cell.own_borders = [
                            Some(None),
                            Some(None),
                            Some(Some(thin_border)),
                            Some(None),
                        ];
                    }
                }
            }

            for blk in &mut cell.blocks {
                if let Block::Paragraph(p) = blk {
                    p.direct.before = Some(0);
                    p.direct.after = Some(0);
                    // Match the profile's body line height (already avoiding East Asian double-multiplication).
                    p.direct.line = Some(LineHeight::Auto(body_line_height_240));
                    if is_header {
                        let hdr_color = match rs.profile.table_style {
                            TableVisualStyle::MinimalHorizontal => rs.text,
                            _ if transparent => ensure_contrast(rs.primary, Rgb::WHITE, 4.5),
                            TableVisualStyle::SolidHeader => {
                                ensure_contrast(Rgb::WHITE, rs.primary, 4.5)
                            }
                            TableVisualStyle::TintHeaderAccentBottom => {
                                ensure_contrast(rs.primary, rs.tint, 4.5)
                            }
                        };
                        for run in &mut p.runs {
                            run.format.bold = Some(true);
                            run.format.color = Some(hdr_color);
                        }
                    }
                    p.resolve(styles);
                }
            }
        }
    }
}

fn style_toc_section(
    doc: &mut FlowDocument,
    rs: &ResolvedStyle<'_>,
    content_width: Emu,
    fresh_id: &mut impl FnMut() -> u32,
) {
    let Some(start_idx) = doc.body.iter().position(|b| {
        matches!(
            b,
            Block::Paragraph(p)
                if p.field_start
                    .as_deref()
                    .is_some_and(|f| f.trim_start().starts_with("TOC"))
        )
    }) else {
        return;
    };

    let end_idx = doc.body[start_idx..]
        .iter()
        .position(|b| matches!(b, Block::Paragraph(p) if p.field_end))
        .map(|rel| start_idx + rel)
        .unwrap_or(start_idx);

    let toc_width = doc.body[start_idx..]
        .iter()
        .find_map(|b| match b {
            Block::Paragraph(p) => p.section.as_ref().map(|s| s.page),
            _ => None,
        })
        .map(|page| {
            let usable = (page.size.width - page.left - page.right).max(super::EMU_PER_INCH);
            let cols = Emu::from(page.columns.count.max(1));
            let gap = page.columns.space.max(0);
            ((usable - gap * (cols - 1)) / cols).max(super::EMU_PER_INCH / 2)
        })
        .unwrap_or(content_width);
    let dads_layout = rs.profile.chapter_heading == ChapterHeadingStyle::OversizedNumeralStack;
    for index in start_idx..=end_idx {
        let has_subsection = index < end_idx && matches!(
            &doc.body[index + 1], Block::Paragraph(next) if next.direct.left.unwrap_or(0) > 0
        );
        let Block::Paragraph(p) = &mut doc.body[index] else { continue };
        let left = p.direct.left.unwrap_or(0);
        let is_chapter = left == 0;
        if is_chapter {
            let gap = if index == start_idx { 8 } else if dads_layout { 16 } else { 10 };
            p.direct.before = Some(gap * EMU_PER_PT);
            p.direct.after = Some(4 * EMU_PER_PT);
            if dads_layout && has_subsection {
                p.direct.keep_next = Some(true);
            }
            p.direct.borders[0] = Some(Some(FlowBorder {
                width: EMU_PER_PT / 2,
                color: if dads_layout { rs.text } else { TOC_RULE },
                style: BorderStyle::Single,
                space: 6 * EMU_PER_PT,
                art: None,

                auto: false,

                theme: None,
            }));
        } else {
            p.direct.before = Some(0);
            p.direct.after = Some(2 * EMU_PER_PT);
        }
        if dads_layout {
            let title_column = content_width * 18 / 100;
            let numeral_column = if is_chapter { 0 } else { content_width * 3 / 10 + left - 12 * EMU_PER_PT };
            let text_column = if is_chapter { title_column } else { content_width * 40 / 100 };
            let title_size = if is_chapter { 1300 } else { 900 };
            let mut chapter_number = false;
            if let Some(run) = p.runs.first().cloned()
                && let FlowRunKind::Text(text) = &run.kind
            {
                let color = if is_chapter { rs.primary } else { rs.text };
                let link = run.link.clone();
                let mut entry = Vec::new();
                if let Some((number, title)) = split_numbered_heading(text) {
                    chapter_number = is_chapter;
                    p.direct.left = Some(text_column);
                    p.direct.first_line = Some(numeral_column - text_column);
                    p.direct.tabs.push(toc_tab(text_column, TabAlign::Left, TabLeader::None));
                    entry.push(styled_run(number, if is_chapter { 4400 } else { 900 }, !is_chapter, rs.primary, rs, true));
                    entry.push(FlowRun::new(FlowRunKind::Tab, FlowRunStyle::default()));
                    let mut title_run = styled_run(title, title_size, is_chapter, color, rs, true);
                    if is_chapter {
                        title_run.format.raise = Some(40);
                    }
                    entry.push(title_run);
                } else {
                    p.direct.left = Some(text_column);
                    if is_chapter {
                        // Hang the first line at the margin, so its rule spans the page.
                        p.direct.first_line = Some(-text_column);
                        p.direct.tabs.push(toc_tab(text_column, TabAlign::Left, TabLeader::None));
                        entry.push(FlowRun::new(FlowRunKind::Tab, FlowRunStyle::default()));
                    }
                    entry.push(styled_run(text, title_size, is_chapter, color, rs, true));
                }
                for run in &mut entry {
                    run.link = link.clone();
                }
                if let Some(ibis_doc_model::Link::Anchor(bookmark)) = link {
                    p.direct.tabs.retain(|t| {
                        !t.stop
                            .as_ref()
                            .is_some_and(|s| s.align == TabAlign::Right)
                    });
                    p.direct.tabs.push(toc_tab(toc_width, TabAlign::Right, TabLeader::Dot));
                    let mut leader = styled_run("", 900, false, rs.primary, rs, false);
                    if chapter_number {
                        leader.format.raise = Some(40);
                    }
                    let mut page = leader.clone();
                    leader.kind = FlowRunKind::Tab;
                    entry.push(leader);
                    page.kind = FlowRunKind::PageRef { bookmark: bookmark.clone(), shown: String::new() };
                    page.link = Some(ibis_doc_model::Link::Anchor(bookmark));
                    entry.push(page);
                }
                p.runs = entry;
            }
            p.direct.keep_lines = Some(true);
            let line_pt = if chapter_number { 48 } else if is_chapter { 22 } else { 15 };
            p.direct.line = Some(LineHeight::Exact(line_pt * EMU_PER_PT));
        } else {
            for run in &mut p.runs {
                run.format.bold = is_chapter.then_some(true);
                run.format.size = Some(if is_chapter { 1100 } else { 900 });
                run.format.color = Some(if is_chapter { rs.primary } else { rs.text });
            }
        }
        p.resolve(&doc.styles);
    }

    let mut contents_p = FlowParagraph {
        id: fresh_id(),
        style: doc.styles.default_paragraph.clone(),
        direct: ParaFormat {
            align: Some(FlowAlign::Left),
            before: Some(4 * EMU_PER_PT),
            after: Some(if dads_layout { 72 } else { 12 } * EMU_PER_PT),
            keep_next: Some(true),
            ..ParaFormat::default()
        },
        runs: vec![styled_run(&rs.profile.toc_title, 1500, true, rs.primary, rs, true)],
        bookmarks: vec![TOC_HEADING_BOOKMARK.to_string()],
        ..FlowParagraph::default()
    };
    contents_p.resolve(&doc.styles);
    doc.body.insert(start_idx, Block::Paragraph(contents_p));

    let after_toc = end_idx + 2;
    let next_is_h1 = doc.body.get(after_toc).is_some_and(is_heading_1);
    if !next_is_h1 {
        let mut pb = FlowParagraph {
            id: fresh_id(),
            style: doc.styles.default_paragraph.clone(),
            runs: vec![FlowRun::new(FlowRunKind::PageBreak, FlowRunStyle::default())],
            bookmarks: vec![TOC_BREAK_BOOKMARK.to_string()],
            ..FlowParagraph::default()
        };
        pb.resolve(&doc.styles);
        doc.body.insert(after_toc, Block::Paragraph(pb));
    }
}

fn is_heading_1(block: &Block) -> bool {
    let Block::Paragraph(p) = block else {
        return false;
    };
    p.style.as_deref().is_some_and(|s| {
        s.eq_ignore_ascii_case("Heading1") || s.eq_ignore_ascii_case("heading 1")
    })
}

fn toc_tab(position: Emu, align: TabAlign, leader: TabLeader) -> TabChange {
    TabChange { position, stop: Some(TabStop { position, align, leader }) }
}

/// Accept a dotted section number or a chapter number with an optional trailing period.
fn split_numbered_heading(text: &str) -> Option<(&str, &str)> {
    let (number, title) = text.trim().split_once(char::is_whitespace)?;
    let number = number.trim_end_matches('.');
    let title = title.trim_start();
    if title.is_empty() || !number.split('.').all(|part| {
        !part.is_empty() && part.len() <= 3 && part.bytes().all(|b| b.is_ascii_digit())
    }) {
        return None;
    }
    Some((number, title))
}

fn format_chapter_headings(doc: &mut FlowDocument, rs: &ResolvedStyle<'_>) {
    let mut has_previous_block = false;

    for block in &mut doc.body {
        if is_heading_1(block) {
            if let Block::Paragraph(p) = block {
                if has_previous_block {
                    p.direct.page_break_before = Some(true);
                }

                if rs.profile.chapter_heading == ChapterHeadingStyle::OversizedNumeralStack {
                    let full_text = p.text();
                    if let Some((num, title)) = split_numbered_heading(&full_text) {
                        let num_owned = num.to_string();
                        let title_owned = title.to_string();
                        let num_run = styled_run(&num_owned, 5400, false, rs.primary, rs, true);
                        let br_run = FlowRun::new(FlowRunKind::LineBreak, FlowRunStyle::default());
                        let title_run = styled_run(&title_owned, 2000, true, rs.primary, rs, true);
                        p.runs = vec![num_run, br_run, title_run];
                        p.direct.line = Some(LineHeight::Auto(276));
                        p.direct.before = Some(0);
                        p.direct.after = Some(40 * EMU_PER_PT);
                    }
                }
                p.resolve(&doc.styles);
            }
        }
        has_previous_block = true;
    }
}

fn styled_run(
    text: &str,
    size_hp: u32,
    bold: bool,
    color: Rgb,
    rs: &ResolvedStyle<'_>,
    use_heading_font: bool,
) -> FlowRun {
    let font = if use_heading_font {
        &rs.heading_font
    } else {
        &rs.body_font
    };
    let mut r = FlowRun::new(FlowRunKind::Text(text.to_string()), FlowRunStyle::default());
    r.format = RunFormat {
        font: Some(font.clone()),
        h_ansi_font: Some(font.clone()),
        east_asian_font: Some(rs.east_asian_font.clone()),
        size: Some(size_hp),
        cs_size: Some(size_hp),
        bold: Some(bold),
        color: Some(color),
        ..RunFormat::default()
    };
    r
}

fn cover_has_handling_card(sensitivity: Option<&SensitivityLabel>) -> bool {
    sensitivity.is_some_and(|label| {
        label.distribution_scope.is_some()
            || label.distribution_purpose.is_some()
            || label.handling_notice.is_some()
            || label.owner.is_some()
            || label.contact.is_some()
            || label.valid_until.is_some()
            || !label.tags.is_empty()
    })
}

fn build_cover_blocks(
    meta: &DocumentMeta,
    rs: &ResolvedStyle<'_>,
    sensitivity: Option<&SensitivityLabel>,
    content_width: Emu,
    doc: &FlowDocument,
    media: &mut Vec<Media>,
    next_media_id: &mut u64,
    fresh_id: &mut impl FnMut() -> u32,
) -> Vec<Block> {
    let mut blocks = Vec::new();
    let styles = &doc.styles;
    let default_style = styles.default_paragraph.clone();

    let has_handling_card = cover_has_handling_card(sensitivity);
    let cover_leading = |points, auto| {
        if rs.profile.cover_accent == CoverAccentStyle::BottomGradientDither {
            LineHeight::Exact(points * EMU_PER_PT)
        } else {
            LineHeight::Auto(auto)
        }
    };

    // Optional organization logo declared in `styles.yaml` (`document.cover_logo`)
    if let Some(logo_path) = rs.profile.cover_logo.as_deref()
        && let Some((format, bytes, px_w, px_h)) = load_image_asset(logo_path)
    {
        let logo_h = rs.profile.cover_logo_height_emu;
        let logo_w = (((logo_h as f64) * (px_w as f64) / (px_h.max(1) as f64)).round() as Emu)
            .clamp(logo_h / 2, content_width * 60 / 100);
        let media_id = MediaId(*next_media_id);
        *next_media_id += 1;
        media.push(Media {
            id: media_id,
            format,
            data: bytes.into(),
        });
        let logo_alt = meta
            .organization
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|org| format!("{org} ロゴ"))
            .unwrap_or_else(|| "組織ロゴ".to_string());
        let mut logo_p = FlowParagraph {
            id: fresh_id(),
            style: default_style.clone(),
            direct: ParaFormat {
                align: Some(FlowAlign::Left),
                before: Some(0),
                after: Some(12 * EMU_PER_PT),
                ..ParaFormat::default()
            },
            runs: vec![FlowRun::new(
                FlowRunKind::Picture {
                    media: media_id,
                    size: EmuSize::new(logo_w, logo_h),
                    look: PictureLook {
                        alt_text: AltText {
                            title: String::new(),
                            description: logo_alt,
                        },
                        decorative: false,
                        ..PictureLook::default()
                    },
                },
                FlowRunStyle::default(),
            )],
            ..FlowParagraph::default()
        };
        logo_p.resolve(styles);
        blocks.push(Block::Paragraph(logo_p));
    }

    // Build header text paragraphs (DS number + series, title, subtitle, date & org)
    let mut header_blocks: Vec<Block> = Vec::new();

    if meta.ds_number.is_some() || meta.series.is_some() {
        let mut runs = Vec::new();
        if let Some(ds) = &meta.ds_number {
            runs.push(styled_run(ds, 2200, true, rs.primary, rs, true));
        }
        if let Some(series) = &meta.series {
            if !runs.is_empty() {
                runs.push(styled_run("   ", 1150, false, rs.primary, rs, true));
            }
            runs.push(styled_run(series, 1150, true, rs.primary, rs, true));
        }
        let mut p = FlowParagraph {
            id: fresh_id(),
            style: default_style.clone(),
            direct: ParaFormat {
                align: Some(FlowAlign::Left),
                before: Some(4 * EMU_PER_PT),
                after: Some(if has_handling_card { 6 } else { 10 } * EMU_PER_PT),
                line: Some(cover_leading(31, 264)),
                ..ParaFormat::default()
            },
            runs,
            ..FlowParagraph::default()
        };
        p.resolve(styles);
        header_blocks.push(Block::Paragraph(p));
    }

    if let Some(title) = &meta.title {
        let title_hp = if has_handling_card { 2400 } else { 2800 };
        let mut p = FlowParagraph {
            id: fresh_id(),
            style: default_style.clone(),
            direct: ParaFormat {
                align: Some(FlowAlign::Left),
                before: Some(2 * EMU_PER_PT),
                after: Some(if has_handling_card { 6 } else { 8 } * EMU_PER_PT),
                line: Some(cover_leading(if has_handling_card { 31 } else { 35 }, 288)),
                ..ParaFormat::default()
            },
            runs: vec![styled_run(title, title_hp, true, rs.primary, rs, true)],
            ..FlowParagraph::default()
        };
        p.resolve(styles);
        header_blocks.push(Block::Paragraph(p));
    }

    if let Some(subtitle) = &meta.subtitle {
        let sub_hp = if has_handling_card { 1600 } else { 1900 };
        let mut p = FlowParagraph {
            id: fresh_id(),
            style: default_style.clone(),
            direct: ParaFormat {
                align: Some(FlowAlign::Left),
                before: Some(0),
                after: Some(if has_handling_card { 10 } else { 16 } * EMU_PER_PT),
                line: Some(cover_leading(25, 264)),
                ..ParaFormat::default()
            },
            runs: vec![styled_run(subtitle, sub_hp, true, rs.primary, rs, true)],
            ..FlowParagraph::default()
        };
        p.resolve(styles);
        header_blocks.push(Block::Paragraph(p));
    }

    if meta.date.is_some() || meta.organization.is_some() {
        let mut runs = Vec::new();
        if let Some(date) = &meta.date {
            runs.push(styled_run(date, 1100, true, rs.primary, rs, false));
        }
        if let Some(org) = &meta.organization {
            if !runs.is_empty() {
                runs.push(FlowRun::new(FlowRunKind::LineBreak, FlowRunStyle::default()));
            }
            runs.push(styled_run(org, 1100, true, rs.primary, rs, false));
        }
        let mut p = FlowParagraph {
            id: fresh_id(),
            style: default_style.clone(),
            direct: ParaFormat {
                align: Some(FlowAlign::Left),
                before: Some(2 * EMU_PER_PT),
                after: Some(if has_handling_card { 12 } else { 18 } * EMU_PER_PT),
                line: Some(cover_leading(17, 300)),
                ..ParaFormat::default()
            },
            runs,
            ..FlowParagraph::default()
        };
        p.resolve(styles);
        header_blocks.push(Block::Paragraph(p));
    }

    // Apply LeftAccentStripe directly on header paragraphs (no 1x1 layout table / empty spacer)
    if rs.profile.cover_accent == CoverAccentStyle::LeftAccentStripe && !header_blocks.is_empty() {
        let left_stripe = FlowBorder {
            width: (4.5 * EMU_PER_PT as f64) as Emu,
            color: rs.primary,
            style: BorderStyle::Single,
            space: 10 * EMU_PER_PT,
            art: None,

            auto: false,

            theme: None,
        };
        let last_idx = header_blocks.len() - 1;
        for (idx, blk) in header_blocks.iter_mut().enumerate() {
            if let Block::Paragraph(p) = blk {
                p.direct.borders[3] = Some(Some(left_stripe));
                p.direct.left = Some(10 * EMU_PER_PT);
                if idx == last_idx {
                    p.direct.after = Some(16 * EMU_PER_PT);
                }
                p.resolve(styles);
            }
        }
    }

    blocks.extend(header_blocks);

    // Optional top solid brand bar (GOV.UK / Material style): apply thick top paragraph border
    // onto the first cover paragraph instead of inserting a 1x1 layout table and empty spacer.
    if rs.profile.cover_accent == CoverAccentStyle::TopSolidBar {
        let top_bar = FlowBorder {
            width: (8.0 * EMU_PER_PT as f64) as Emu,
            color: rs.primary,
            style: BorderStyle::Single,
            space: 14 * EMU_PER_PT,
            art: None,

            auto: false,

            theme: None,
        };
        if let Some(Block::Paragraph(first_p)) = blocks.first_mut() {
            first_p.direct.borders[0] = Some(Some(top_bar));
            first_p.direct.before = Some(14 * EMU_PER_PT);
            first_p.resolve(styles);
        }
    }

    // Badge bar: Normative/Informative + Draft + Sensitivity (enforce >= 4.5:1 text contrast)
    let mut badges: Vec<(String, Rgb, Rgb, Rgb, Emu)> = Vec::new();
    if let Some(status) = meta.normative_status {
        let outlined = status == NormativeStatus::Informative
            || rs.profile.chapter_heading == ChapterHeadingStyle::OversizedNumeralStack;
        let (background, ink) = if outlined { (Rgb::WHITE, rs.primary) } else { (rs.primary, Rgb::WHITE) };
        badges.push((
            status.label().to_string(),
            background,
            rs.primary,
            ensure_contrast(ink, background, 4.5),
            EMU_PER_PT,
        ));
    }
    if let Some(draft_text) = meta.effective_draft_badge() {
        badges.push((
            draft_text,
            DRAFT_BG,
            DRAFT_BORDER,
            ensure_contrast(DRAFT_TEXT, DRAFT_BG, 4.5),
            (1.5 * EMU_PER_PT as f64) as Emu,
        ));
    }
    if let Some(label) = sensitivity {
        let colors = label.badge_colors();
        badges.push((
            label.format_badge_text(),
            colors.bg,
            colors.border,
            ensure_contrast(colors.text, colors.bg, 4.5),
            (1.0 * EMU_PER_PT as f64) as Emu,
        ));
    }

    if !badges.is_empty() {
        let badge_table = build_cover_badge_table(&badges, rs, styles, doc.watermark.is_some(), fresh_id);
        blocks.push(Block::Table(badge_table));
    }
    if rs.profile.ai_disclosure_placement == Some(AiDisclosurePlacement::Cover)
        && let Some(notice) = disclosure_paragraph(meta, doc, rs, fresh_id(), true)
    {
        blocks.push(notice);
    }

    // Handling / classification notice card (bordered/shaded paragraphs — no 1x1 layout table)
    if let Some(label) = sensitivity.filter(|_| has_handling_card) {
        blocks.extend(build_handling_notice_card(label, rs, styles, doc.watermark.is_some(), fresh_id));
    }

    // Cover bottom/closing accent + page break (custom `cover_background` overrides built-in accent).
    // Decorative graphics are flagged `decorative: true` (a1611:decorative) and positioned via
    // paragraph `before` spacing rather than empty spacer paragraphs (WCAG 1.1.1 / DS-671-2).
    let mut use_gradient = false;
    if let Some(bg_path) = rs.profile.cover_background.as_deref()
        && let Some((format, bytes, _px_w, _px_h)) = load_image_asset(bg_path)
    {
        let bg_height_mm = if has_handling_card { 38.0 } else { 88.0 };
        let spacer_pt = if has_handling_card { 16 } else { 48 };
        let media_id = MediaId(*next_media_id);
        *next_media_id += 1;
        media.push(Media {
            id: media_id,
            format,
            data: bytes.into(),
        });
        let bg_size = EmuSize::new(content_width, (bg_height_mm * 36_000.0f64).round() as Emu);
        let mut bg_p = FlowParagraph {
            id: fresh_id(),
            style: default_style.clone(),
            direct: ParaFormat {
                before: Some(spacer_pt * EMU_PER_PT),
                after: Some(0),
                align: Some(FlowAlign::Center),
                ..ParaFormat::default()
            },
            runs: vec![
                FlowRun::new(
                    FlowRunKind::Picture {
                        media: media_id,
                        size: bg_size,
                        look: PictureLook {
                            decorative: true,
                            ..PictureLook::default()
                        },
                    },
                    FlowRunStyle::default(),
                ),
                FlowRun::new(FlowRunKind::PageBreak, FlowRunStyle::default()),
            ],
            ..FlowParagraph::default()
        };
        bg_p.resolve(styles);
        blocks.push(Block::Paragraph(bg_p));
    } else {
        match rs.profile.cover_accent {
            CoverAccentStyle::MinimalRule => {
                let mut rule_p = FlowParagraph {
                    id: fresh_id(),
                    style: default_style.clone(),
                    direct: ParaFormat {
                        before: Some(24 * EMU_PER_PT),
                        after: Some(0),
                        borders: [
                            Some(Some(FlowBorder {
                                width: (1.5 * EMU_PER_PT as f64) as Emu,
                                color: rs.primary,
                                style: BorderStyle::Single,
                                space: 4 * EMU_PER_PT,
                                art: None,

                                auto: false,

                                theme: None,
                            })),
                            None,
                            None,
                            None,
                        ],
                        ..ParaFormat::default()
                    },
                    runs: vec![FlowRun::new(FlowRunKind::PageBreak, FlowRunStyle::default())],
                    ..FlowParagraph::default()
                };
                rule_p.resolve(styles);
                blocks.push(Block::Paragraph(rule_p));
            }
            CoverAccentStyle::BottomGradientDither
            | CoverAccentStyle::TopSolidBar
            | CoverAccentStyle::LeftAccentStripe
            | CoverAccentStyle::None => {
                use_gradient = rs.profile.cover_accent == CoverAccentStyle::BottomGradientDither;
                let mut pb = FlowParagraph {
                    id: fresh_id(),
                    style: default_style.clone(),
                    runs: vec![FlowRun::new(FlowRunKind::PageBreak, FlowRunStyle::default())],
                    ..FlowParagraph::default()
                };
                pb.resolve(styles);
                blocks.push(Block::Paragraph(pb));
            }
        }
    }

    // Stamp roundtrip cover start/end bookmark markers so DOCX → Markdown export
    // can cleanly strip auto-generated cover chrome without duplicating it.
    match blocks.first_mut() {
        Some(Block::Paragraph(p)) => {
            p.bookmarks.push(COVER_START_BOOKMARK.to_string());
        }
        Some(_) => {
            let mut anchor = FlowParagraph {
                id: fresh_id(),
                style: default_style,
                direct: ParaFormat {
                    before: Some(0),
                    after: Some(0),
                    line: Some(LineHeight::Exact(EMU_PER_PT)),
                    ..ParaFormat::default()
                },
                bookmarks: vec![COVER_START_BOOKMARK.to_string()],
                ..FlowParagraph::default()
            };
            anchor.resolve(styles);
            blocks.insert(0, Block::Paragraph(anchor));
        }
        None => {}
    }
    // A page-relative, behind-text drawing reaches the paper edge without consuming body space.
    if use_gradient && let Some(Block::Paragraph(first_p)) = blocks.first_mut() {
        first_p.runs.insert(0, cover_gradient(doc.page.size, doc.new_shape_id(), has_handling_card, rs.primary, media, next_media_id));
        first_p.resolve(styles);
    }
    if let Some(Block::Paragraph(last_p)) = blocks.last_mut() {
        last_p.bookmarks.push(COVER_END_BOOKMARK.to_string());
    }

    blocks
}

fn build_cover_badge_table(
    badges: &[(String, Rgb, Rgb, Rgb, Emu)],
    rs: &ResolvedStyle<'_>,
    styles: &FlowStyles,
    transparent: bool,
    fresh_id: &mut impl FnMut() -> u32,
) -> FlowTable {
    let gap_width = (4.0f64 * 36_000.0f64).round() as Emu;
    let mut columns = Vec::new();
    let mut cells = Vec::new();

    for (idx, (text, bg, border_color, fg, border_w)) in badges.iter().enumerate() {
        if idx > 0 {
            columns.push(gap_width);
            let mut gap_p = FlowParagraph {
                id: fresh_id(),
                style: styles.default_paragraph.clone(),
                direct: ParaFormat {
                    before: Some(0),
                    after: Some(0),
                    ..ParaFormat::default()
                },
                ..FlowParagraph::default()
            };
            gap_p.resolve(styles);
            cells.push(FlowCell {
                blocks: vec![Block::Paragraph(gap_p)],
                borders: [None; 4],
                own_borders: [Some(None); 4],
                margins: [0; 4],
                ..FlowCell::default()
            });
        }

        let visual_units: usize = text
            .chars()
            .map(|c| if c.is_ascii() { 1 } else { 2 })
            .sum();
        let width_mm = ((visual_units as f64) * 2.5 + 14.0).clamp(34.0, 82.0);
        let col_w = (width_mm * 36_000.0).round() as Emu;
        columns.push(col_w);

        let border = FlowBorder {
            width: *border_w,
            color: *border_color,
            style: BorderStyle::Single,
            space: 0,
            art: None,

            auto: false,

            theme: None,
        };
        // Turn reverse type into an outlined badge with dark lettering.
        let ink = if transparent {
            ensure_contrast(if *fg == Rgb::WHITE { *bg } else { *fg }, Rgb::WHITE, 4.5)
        } else {
            *fg
        };
        let mut p = FlowParagraph {
            id: fresh_id(),
            style: styles.default_paragraph.clone(),
            direct: ParaFormat {
                before: Some(0),
                after: Some(0),
                align: Some(FlowAlign::Center),
                line: Some(if rs.profile.cover_accent == CoverAccentStyle::BottomGradientDither {
                    LineHeight::Exact(20 * EMU_PER_PT)
                } else {
                    LineHeight::Auto(264)
                }),
                ..ParaFormat::default()
            },
            runs: vec![styled_run(text, 1200, true, ink, rs, true)],
            ..FlowParagraph::default()
        };
        p.resolve(styles);

        cells.push(FlowCell {
            blocks: vec![Block::Paragraph(p)],
            shading: (!transparent).then_some(*bg),
            borders: [Some(border); 4],
            own_borders: [Some(Some(border)); 4],
            margins: [
                7 * EMU_PER_PT,
                10 * EMU_PER_PT,
                7 * EMU_PER_PT,
                10 * EMU_PER_PT,
            ],
            ..FlowCell::default()
        });
    }

    FlowTable {
        id: fresh_id(),
        columns,
        rows: vec![FlowRow {
            id: fresh_id(),
            cells,
            cant_split: true,
            ..FlowRow::default()
        }],
        indent: 0,
        align: FlowAlign::Left,
        borders: [Some(None); 6],
        ..FlowTable::default()
    }
}

fn build_handling_notice_card(
    label: &SensitivityLabel,
    rs: &ResolvedStyle<'_>,
    styles: &FlowStyles,
    transparent: bool,
    fresh_id: &mut impl FnMut() -> u32,
) -> Vec<Block> {
    let accent = label.badge_colors().bg;
    let left_accent = FlowBorder {
        width: (3.0 * EMU_PER_PT as f64) as Emu,
        color: accent,
        style: BorderStyle::Single,
        space: 8 * EMU_PER_PT,
        art: None,

        auto: false,

        theme: None,
    };
    let subtle_edge = FlowBorder {
        width: (0.5 * EMU_PER_PT as f64) as Emu,
        color: TABLE_BORDER,
        style: BorderStyle::Single,
        space: 6 * EMU_PER_PT,
        art: None,

        auto: false,

        theme: None,
    };

    let mut entries: Vec<(&str, String)> = Vec::new();
    if !label.tags.is_empty() {
        entries.push(("取扱制限", label.tags.join(" / ")));
    }
    if let Some(scope) = label.distribution_scope.as_deref() {
        entries.push(("配布範囲", scope.to_string()));
    }
    if let Some(purpose) = label.distribution_purpose.as_deref() {
        entries.push(("利用目的", purpose.to_string()));
    }
    if let Some(notice) = label.handling_notice.as_deref() {
        entries.push(("取扱注意", notice.to_string()));
    }
    if let Some(owner) = label.owner.as_deref() {
        entries.push(("管理部門", owner.to_string()));
    }
    if let Some(contact) = label.contact.as_deref() {
        entries.push(("連絡先", contact.to_string()));
    }
    if let Some(valid_until) = label.valid_until.as_deref() {
        entries.push(("有効期限", valid_until.to_string()));
    }

    let default_style = styles.default_paragraph.clone();
    let count = entries.len();
    let mut card_blocks = Vec::with_capacity(count);
    for (idx, (key, value)) in entries.into_iter().enumerate() {
        let is_first = idx == 0;
        let is_last = idx + 1 == count;
        let mut p = FlowParagraph {
            id: fresh_id(),
            style: default_style.clone(),
            direct: ParaFormat {
                align: Some(FlowAlign::Left),
                before: Some(if is_first { 10 } else { 1 } * EMU_PER_PT),
                after: Some(if is_last { 6 } else { 2 } * EMU_PER_PT),
                left: Some(8 * EMU_PER_PT),
                right: Some(8 * EMU_PER_PT),
                line: Some(LineHeight::Auto(336)),
                shading: (!transparent).then_some(Some(TABLE_STRIPE)),
                borders: [
                    if is_first { Some(Some(subtle_edge)) } else { None },
                    Some(Some(subtle_edge)),
                    if is_last { Some(Some(subtle_edge)) } else { None },
                    Some(Some(left_accent)),
                ],
                ..ParaFormat::default()
            },
            runs: vec![
                styled_run(&format!("{key}: "), 900, true, rs.text, rs, false),
                styled_run(&value, 900, false, rs.text, rs, false),
            ],
            ..FlowParagraph::default()
        };
        p.resolve(styles);
        card_blocks.push(Block::Paragraph(p));
    }
    card_blocks
}

fn build_running_header(
    meta: &DocumentMeta,
    rs: &ResolvedStyle<'_>,
    sensitivity: Option<&SensitivityLabel>,
    styles: &FlowStyles,
    fresh_id: &mut impl FnMut() -> u32,
) -> Option<FlowParagraph> {
    let mut runs = Vec::new();

    if let Some(label) = sensitivity {
        let color = label.badge_colors().bg;
        runs.push(styled_run(
            &format!("[{}]", label.format_badge_text()),
            850,
            true,
            color,
            rs,
            false,
        ));
    }

    if let Some(draft_badge) = meta.effective_draft_badge() {
        if !runs.is_empty() {
            runs.push(styled_run("  ", 850, false, rs.muted, rs, false));
        }
        runs.push(styled_run(
            &format!("[{draft_badge}]"),
            850,
            true,
            DRAFT_TEXT,
            rs,
            false,
        ));
    }

    let doc_id = meta.running_doc_title();
    if !doc_id.is_empty() {
        if !runs.is_empty() {
            runs.push(styled_run("  |  ", 800, false, rs.muted, rs, false));
        }
        runs.push(styled_run(&doc_id, 800, false, rs.muted, rs, false));
    }

    if runs.is_empty() {
        return None;
    }

    let style = styles
        .paragraph_style_named("header")
        .map(str::to_string)
        .or_else(|| styles.default_paragraph.clone());
    let mut p = FlowParagraph {
        id: fresh_id(),
        style,
        direct: ParaFormat {
            align: Some(FlowAlign::Right),
            before: Some(0),
            after: Some(0),
            ..ParaFormat::default()
        },
        runs,
        ..FlowParagraph::default()
    };
    p.resolve(styles);
    Some(p)
}

fn build_running_footer(
    meta: &DocumentMeta,
    rs: &ResolvedStyle<'_>,
    content_width: Emu,
    styles: &FlowStyles,
    fresh_id: &mut impl FnMut() -> u32,
) -> FlowParagraph {
    let mut runs = Vec::new();
    let left_label = meta.running_doc_title();
    if !left_label.is_empty() {
        runs.push(styled_run(&left_label, 800, false, rs.muted, rs, false));
    }
    runs.push(FlowRun::new(FlowRunKind::Tab, FlowRunStyle::default()));
    if !rs.profile.footer_page_prefix.is_empty() {
        runs.push(styled_run(
            &rs.profile.footer_page_prefix,
            850,
            false,
            rs.text,
            rs,
            false,
        ));
    }
    let mut page_run = FlowRun::new(FlowRunKind::PageNumber, FlowRunStyle::default());
    page_run.format = RunFormat {
        font: Some(rs.body_font.clone()),
        h_ansi_font: Some(rs.body_font.clone()),
        east_asian_font: Some(rs.east_asian_font.clone()),
        size: Some(850),
        cs_size: Some(850),
        bold: Some(true),
        color: Some(rs.text),
        ..RunFormat::default()
    };
    runs.push(page_run);

    let style = styles
        .paragraph_style_named("footer")
        .map(str::to_string)
        .or_else(|| styles.default_paragraph.clone());
    let mut p = FlowParagraph {
        id: fresh_id(),
        style,
        direct: ParaFormat {
            align: Some(FlowAlign::Left),
            before: Some(0),
            after: Some(0),
            tabs: vec![TabChange {
                position: content_width,
                stop: Some(TabStop {
                    position: content_width,
                    align: TabAlign::Right,
                    leader: TabLeader::None,
                }),
            }],
            ..ParaFormat::default()
        },
        runs,
        ..FlowParagraph::default()
    };
    p.resolve(styles);
    p
}

/// Page-aligned, 300 ppi artwork. Private handling notices get more white space.
fn cover_gradient(
    page: EmuSize,
    shape_id: u64,
    has_handling_card: bool,
    color: Rgb,
    media: &mut Vec<Media>,
    next_media_id: &mut u64,
) -> FlowRun {
    let height = if has_handling_card { page.height / 3 } else { page.height / 2 };
    let pixels = |emu: Emu| ((emu * 300 + 457_200) / 914_400).clamp(1, 3508) as u32;
    let (width_px, height_px) = (pixels(page.width), pixels(height));
    // Source editing reparses the template. Keep a single encoded gradient and reuse
    // its media entry so each keystroke does not add another image to the document.
    type Gradient = ((u32, u32, Rgb), Arc<[u8]>);
    static LAST_GRADIENT: Mutex<Option<Gradient>> = Mutex::new(None);
    let key = (width_px, height_px, color);
    let data = {
        let mut cache = LAST_GRADIENT.lock().unwrap_or_else(|err| err.into_inner());
        if cache.as_ref().is_none_or(|(cached, _)| *cached != key) {
            *cache = Some((key, generate_cover_gradient_png(width_px, height_px, color).into()));
        }
        cache.as_ref().expect("cached gradient").1.clone()
    };
    let media_id = if let Some(existing) = media.iter().find(|m| m.format == MediaFormat::Png && (Arc::ptr_eq(&m.data, &data) || m.data == data)) {
        existing.id
    } else {
        let id = MediaId(*next_media_id);
        *next_media_id += 1;
        media.push(Media { id, format: MediaFormat::Png, data });
        id
    };

    let mut picture = Picture::new(media_id);
    picture.name = "Cover gradient".into();
    picture.decorative = true;
    let mut shape = Shape::new(ShapeId(shape_id), EmuRect::new(0, 0, page.width, height), ShapeKind::Picture(picture));
    shape.floating = Some(FloatingAnchor {
        offset_y: page.height - height,
        relative_h: "page".into(),
        relative_v: "page".into(),
        wrap: "none".into(),
        behind_doc: true,
        locked: true,
        layout_in_cell: false,
        dist_l: 0,
        dist_r: 0,
        wrap_text: None,
        ..FloatingAnchor::default()
    });
    FlowRun::new(FlowRunKind::Shape(Box::new(shape)), FlowRunStyle::default())
}

fn generate_cover_gradient_png(width: u32, height: u32, target: Rgb) -> Vec<u8> {
    // PNG packs one palette index per bit, starting at the high bit of each byte.
    // Pad each scanline independently for page widths that are not a multiple of eight.
    let stride = width.div_ceil(8) as usize;
    let mut pixels = vec![0u8; stride * height as usize];
    for (y, row) in pixels.chunks_exact_mut(stride).enumerate() {
        let progress = y as f32 / height.saturating_sub(1).max(1) as f32;
        let density = (progress / 0.94).min(1.0).powf(2.25);
        let row_hash = (y as u32).wrapping_mul(668_265_263);
        for x in 0..width {
            let hash = x.wrapping_mul(374_761_393).wrapping_add(row_hash);
            let hash = (hash ^ (hash >> 13)).wrapping_mul(1_274_126_177);
            let threshold = ((hash ^ (hash >> 16)) & 0xFFFF) as f32 / 65_536.0;
            if threshold < density {
                row[(x / 8) as usize] |= 0x80 >> (x % 8);
            }
        }
    }

    let mut buf = Vec::new();
    let mut encoder = png::Encoder::new(&mut buf, width, height);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(png::BitDepth::One);
    encoder.set_palette(vec![255, 255, 255, target.r(), target.g(), target.b()]);
    // Index 0 is unprinted paper. Only the blue dots cover the watermark.
    encoder.set_trns(vec![0]);
    encoder.set_compression(png::Compression::Balanced);
    encoder.set_filter(png::Filter::NoFilter);
    let mut writer = encoder.write_header().expect("encode the cover PNG header");
    writer.write_image_data(&pixels).expect("encode the cover PNG pixels");
    writer.finish().expect("finish encoding the cover PNG");
    buf
}

pub(super) fn load_image_asset(path: &std::path::Path) -> Option<(MediaFormat, Vec<u8>, u32, u32)> {
    let bytes = std::fs::read(path).ok()?;
    let format = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => MediaFormat::Jpeg,
        Some("png") => MediaFormat::Png,
        _ => {
            if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
                MediaFormat::Png
            } else if bytes.starts_with(&[0xFF, 0xD8]) {
                MediaFormat::Jpeg
            } else {
                return None;
            }
        }
    };
    let (w, h) = image::image_dimensions(path)
        .or_else(|_| {
            image::load_from_memory(&bytes).map(|im| (im.width(), im.height()))
        })
        .unwrap_or((320, 100));
    Some((format, bytes, w.max(1), h.max(1)))
}

/// Apply a [`DesignSystemTheme`] and optional [`DocumentMeta`] / [`SensitivityLabel`]
/// to an Excel worksheet's base & header styles and print header/footer.
pub(super) fn apply_workbook_sheet_theme(
    content: &mut ibis_doc_model::Sheet,
    theme: Option<&DesignSystemTheme>,
    meta: Option<&DocumentMeta>,
    sensitivity: Option<&SensitivityLabel>,
) {
    if let Some(theme) = theme {
        let body_font = theme.body_font.clone().or_else(|| theme.east_asian_font.clone());
        let heading_font = theme
            .heading_font
            .clone()
            .or_else(|| body_font.clone());
        let header_bg = if theme.surface_subtle == Rgb::WHITE {
            blend_rgb(theme.primary, Rgb::WHITE, 88)
        } else {
            theme.surface_subtle
        };

        if let Some(base) = content.styles.get_mut(0) {
            if let Some(f) = &body_font {
                base.font = Some(f.clone());
            }
            base.color = theme.text;
        }
        if let Some(hdr) = content.styles.get_mut(1) {
            if let Some(f) = &heading_font {
                hdr.font = Some(f.clone());
            }
            hdr.bold = true;
            hdr.color = theme.primary;
            hdr.fill = Some(header_bg);
            hdr.bottom = Some(ibis_doc_model::Border {
                line: ibis_doc_model::BorderLine::Medium,
                color: theme.primary,
            });
        }
    }

    // Populate Excel print header/footer when DocumentMeta or SensitivityLabel is present
    let mut right_tags: Vec<String> = Vec::new();
    if let Some(label) = sensitivity {
        right_tags.push(format!("[{}]", label.format_badge_text()));
    }
    if let Some(draft) = meta.and_then(DocumentMeta::effective_draft_badge) {
        right_tags.push(format!("[{draft}]"));
    }
    let left_title = meta
        .map(DocumentMeta::running_doc_title)
        .filter(|s| !s.is_empty());

    if left_title.is_some() || !right_tags.is_empty() {
        let mut header = String::new();
        if let Some(ref title) = left_title {
            header.push_str("&L");
            header.push_str(title);
        }
        if !right_tags.is_empty() {
            header.push_str("&R");
            header.push_str(&right_tags.join(" "));
        }
        if content.print.header_footer.odd_header.is_none() {
            content.print.header_footer.odd_header = Some(header);
        }
        if content.print.header_footer.odd_footer.is_none() {
            let mut footer = String::new();
            if let Some(ref title) = left_title {
                footer.push_str("&L");
                footer.push_str(title);
            }
            footer.push_str("&Rpage &P / &N");
            content.print.header_footer.odd_footer = Some(footer);
        }
    }
}

/// Harmonize default GitHub-alert callout left borders & tints with [`DesignSystemTheme::semantic`],
/// guaranteeing WCAG 2.1 AA (>= 4.5:1) contrast for callout heading text on tinted backgrounds.
fn apply_semantic_callout_colors(doc: &mut FlowDocument, theme: &DesignSystemTheme) {
    let remap = |accent: Rgb| -> Option<(Rgb, Rgb, Rgb)> {
        let target = match accent.0 {
            0x0969DA => theme.semantic.info,    // NOTE
            0x1A7F37 => theme.semantic.success, // TIP
            0x9A6700 => theme.semantic.warning, // WARNING
            0xCF222E => theme.semantic.danger,  // CAUTION
            _ => return None,
        };
        let bg = blend_rgb(target, Rgb::WHITE, 91);
        let text = ensure_contrast(target, bg, 4.5);
        Some((target, bg, text))
    };

    for block in &mut doc.body {
        if let Block::Paragraph(p) = block
            && let Some(mut left_border) = p.direct.borders[3].flatten()
            && let Some((new_accent, new_bg, new_text)) = remap(left_border.color)
        {
            left_border.color = new_accent;
            p.direct.borders[3] = Some(Some(left_border));
            let effective_bg = if doc.watermark.is_some() {
                p.direct.shading = None;
                theme.surface
            } else if p.direct.shading.flatten().is_some() {
                p.direct.shading = Some(Some(new_bg));
                new_bg
            } else {
                theme.surface
            };
            let run_color = if effective_bg == new_bg {
                new_text
            } else {
                ensure_contrast(new_accent, effective_bg, 4.5)
            };
            for run in &mut p.runs {
                let effective = run.format.color.unwrap_or(run.style.color);
                if matches!(effective.0, 0x0969DA | 0x1A7F37 | 0x9A6700 | 0xCF222E) {
                    run.format.color = Some(run_color);
                }
            }
            p.resolve(&doc.styles);
        }
    }
}

/// Non-destructively restyle an existing [`FlowDocument`] (e.g. a legacy `.docx`) with a
/// [`DesignSystemTheme`] and its resolved [`DocumentTemplateProfile`].
///
/// Returns `(tables_restyled, runs_reset)`.
pub(crate) fn restyle_flow_document_with_theme(
    doc: &mut FlowDocument,
    theme: &DesignSystemTheme,
    reset_direct_run_formatting: bool,
) -> (usize, usize) {
    let default_profile = DocumentTemplateProfile::default();
    let profile = theme.document_profile.as_ref().unwrap_or(&default_profile);
    let rs = ResolvedStyle::from_theme(theme, profile);

    let mut styles = (*doc.styles).clone();
    theme.apply_to_flow_styles(&mut styles);

    // Apply profile heading rules & typography onto the existing style sheet
    let synthetic_meta = DocumentMeta {
        ds_number: None,
        series: None,
        title: None,
        subtitle: None,
        date: None,
        organization: None,
        lang: None,
        normative_status: None,
        is_draft: false,
        draft_label: None,
        version: None,
        draft_watermark: false,
        transparent_tables: None,
        cover: false,
        default_design_system: "dads",
        has_explicit_page_size: true,
        has_explicit_margins: true,
        has_explicit_header: true,
        has_explicit_footer: true,
        has_explicit_watermark: true,
    };
    let body_has_cjk = flow_body_has_cjk(&doc.body);
    apply_page_and_styles(&synthetic_meta, theme, doc, &mut styles, body_has_cjk);
    let body_line_height_240 =
        effective_body_line_height_240(&synthetic_meta, doc, &rs, body_has_cjk);
    doc.styles = std::sync::Arc::new(styles);

    let mut tables_restyled = 0usize;
    let mut runs_reset = 0usize;
    for block in &mut doc.body {
        match block {
            Block::Table(table) => {
                style_table(
                    table,
                    &rs,
                    &doc.styles,
                    false,
                    doc.watermark.is_some(),
                    body_line_height_240,
                );
                tables_restyled += 1;
            }
            Block::Paragraph(p) => {
                if reset_direct_run_formatting {
                    for run in &mut p.runs {
                        if run.format.font.take().is_some()
                            || run.format.h_ansi_font.take().is_some()
                            || run.format.east_asian_font.take().is_some()
                            || run.format.color.take().is_some()
                        {
                            runs_reset += 1;
                        }
                    }
                }
                p.resolve(&doc.styles);
            }
        }
    }

    apply_semantic_callout_colors(doc, theme);
    (tables_restyled, runs_reset)
}


