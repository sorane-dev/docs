// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Digital Agency Design System (DADS) DS-671.1-inspired guideline document
//! layout, cover page, badge bar (Normative / Informative, Draft, Sensitivity),
//! section typography, and running header/footer generation for Markdown → DOCX/PDF.

use std::collections::BTreeMap;
use std::io::Cursor;

use ibis_doc_model::{
    Block, BorderStyle, Emu, EmuSize, FlowAlign, FlowBorder, FlowCell, FlowDocument, FlowParagraph,
    FlowRow, FlowRun, FlowRunKind, FlowRunStyle, FlowStyle, FlowStyles, FlowTable, LineHeight,
    Media, MediaFormat, MediaId, ParaFormat, PictureLook, Rgb, RunFormat, StyleKind, TabAlign,
    TabChange, TabLeader, TabStop, Watermark,
};

use crate::sensitivity::SensitivityLabel;

const EMU_PER_PT: i64 = 12_700;
const EMU_PER_MM: f64 = 36_000.0;

// Digital Agency Design System (DS-671.1 / DADS v2.1.0) palette
const DADS_BLUE: Rgb = Rgb(0x0017C1);
const DADS_BLUE_SECONDARY: Rgb = Rgb(0x3345CD);
const DADS_BLUE_TINT: Rgb = Rgb(0xE8EEFF);
const DADS_BLUE_BORDER: Rgb = Rgb(0xC5D7FB);
const DADS_TEXT: Rgb = Rgb(0x1A1A1C);
const DADS_MUTED: Rgb = Rgb(0x616164);
const DADS_TABLE_STRIPE: Rgb = Rgb(0xF8FAFC);
const DADS_TABLE_BORDER: Rgb = Rgb(0xD8D8DB);
const DADS_TOC_RULE: Rgb = Rgb(0x94A3B8);

// Draft badge palette (high-contrast amber)
const DRAFT_BG: Rgb = Rgb(0xFFF7ED);
const DRAFT_BORDER: Rgb = Rgb(0xC2410C);
const DRAFT_TEXT: Rgb = Rgb(0x9A3412);

/// Normative / Informative conformance classification shown on DS guideline covers.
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

/// Parsed frontmatter configuration for DS-671.1-style DADS guideline documents.
#[derive(Clone, Debug)]
pub(super) struct DadsGuidelineSpec {
    pub(super) ds_number: Option<String>,
    pub(super) series: Option<String>,
    pub(super) title: Option<String>,
    pub(super) subtitle: Option<String>,
    pub(super) date: Option<String>,
    pub(super) organization: Option<String>,
    pub(super) normative_status: Option<NormativeStatus>,
    pub(super) is_draft: bool,
    pub(super) draft_label: Option<String>,
    pub(super) version: Option<String>,
    pub(super) draft_watermark: bool,
    pub(super) cover: bool,
    pub(super) has_explicit_page_size: bool,
    pub(super) has_explicit_margins: bool,
    pub(super) has_explicit_header: bool,
    pub(super) has_explicit_footer: bool,
    pub(super) has_explicit_watermark: bool,
}

impl DadsGuidelineSpec {
    /// Formatted draft badge text (e.g. `"DRAFT"` or `"DRAFT (v0.3)"`).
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
    fn running_doc_title(&self) -> String {
        match (self.ds_number.as_deref(), self.title.as_deref()) {
            (Some(ds), Some(t)) => format!("{ds}  {t}"),
            (Some(ds), None) => ds.to_string(),
            (None, Some(t)) => t.to_string(),
            (None, None) => String::new(),
        }
    }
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

fn parse_bool_str(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "true" | "yes" | "on" | "1"
    )
}

fn is_ds_guideline_template_name(name: &str) -> bool {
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

fn is_dads_design_system_name(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().replace('_', "-").as_str(),
        "dads" | "digital-agency"
    )
}

/// Parse top-level frontmatter key-value pairs for DS-671.1 guideline styling.
///
/// Activates when:
/// - `doc_template` / `document_template` / `template` is `"ds-guideline"` (or alias), OR
/// - `design_system` is `"dads"` / `"digital-agency"` AND at least one DS guideline
///   metadata key (`ds_number`, `doc_number`, `normative_status`, `conformance`, `normative`,
///   `document_series`, `series`) is present.
pub(super) fn parse_frontmatter(fm: &str, ds_name: Option<&str>) -> Option<DadsGuidelineSpec> {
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

    let explicit_template = map
        .get("doc_template")
        .or_else(|| map.get("document_template"))
        .or_else(|| map.get("template"))
        .is_some_and(|v| is_ds_guideline_template_name(v));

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

    let dads_with_ds_meta = ds_name.is_some_and(is_dads_design_system_name)
        && (ds_number.is_some() || normative_status.is_some() || series.is_some());

    if !explicit_template && !dads_with_ds_meta {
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
    let version = map
        .get("version")
        .or_else(|| map.get("版"))
        .or_else(|| map.get("バージョン"))
        .cloned();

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

    let draft_label = map
        .get("draft_label")
        .or_else(|| map.get("status_label"))
        .or_else(|| map.get("ドラフトラベル"))
        .cloned();

    let draft_watermark = map
        .get("draft_watermark")
        .map_or(true, |v| parse_bool_str(v));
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

    Some(DadsGuidelineSpec {
        ds_number,
        series,
        title,
        subtitle,
        date,
        organization,
        normative_status,
        is_draft,
        draft_label,
        version,
        draft_watermark,
        cover,
        has_explicit_page_size,
        has_explicit_margins,
        has_explicit_header,
        has_explicit_footer,
        has_explicit_watermark,
    })
}

/// Apply DS-671.1 page geometry, typography, dotted H2 top border, and optional draft watermark.
pub(super) fn apply_page_and_styles(
    spec: &DadsGuidelineSpec,
    doc: &mut FlowDocument,
    styles: &mut FlowStyles,
) {
    // A4 portrait with generous, balanced margins matching DS-671.1 (~18mm sides, ~22mm top/bottom)
    if !spec.has_explicit_page_size {
        doc.page.size = EmuSize::new(11_906 * 635, 16_838 * 635);
    }
    if !spec.has_explicit_margins {
        doc.page.top = (22.0 * EMU_PER_MM).round() as Emu;
        doc.page.bottom = (22.0 * EMU_PER_MM).round() as Emu;
        doc.page.left = (18.0 * EMU_PER_MM).round() as Emu;
        doc.page.right = (18.0 * EMU_PER_MM).round() as Emu;
    }

    // Body text: Noto Sans JP 9.5pt, 1.5x line height, crisp dark ink
    let body_hp = 950u32;
    styles.defaults_run.font = Some("Noto Sans JP".to_string());
    styles.defaults_run.h_ansi_font = Some("Noto Sans JP".to_string());
    styles.defaults_run.east_asian_font = Some("Noto Sans JP".to_string());
    styles.defaults_run.size = Some(body_hp);
    styles.defaults_run.cs_size = Some(body_hp);
    styles.defaults_run.color = Some(DADS_TEXT);

    if let Some(normal_id) = styles
        .default_paragraph
        .clone()
        .or_else(|| styles.paragraph_style_named("Normal").map(str::to_string))
        && let Some(st) = styles.styles.get_mut(&normal_id)
    {
        st.run.font = Some("Noto Sans JP".to_string());
        st.run.h_ansi_font = Some("Noto Sans JP".to_string());
        st.run.east_asian_font = Some("Noto Sans JP".to_string());
        st.run.size = Some(body_hp);
        st.run.cs_size = Some(body_hp);
        st.run.color = Some(DADS_TEXT);
        st.run.theme_color = None;
        st.para.line = Some(LineHeight::Auto(360)); // 1.5x
        st.para.after = Some(6 * EMU_PER_PT);
    }

    let normal_id = styles.default_paragraph.clone();
    let heading_specs: [(u8, u32, Rgb, i64, i64, Option<FlowBorder>); 6] = [
        // H1: Chapter title
        (1, 2000, DADS_BLUE, 18, 10, None),
        // H2: Section heading with DS-671.1 signature blue dotted top rule
        (
            2,
            1400,
            DADS_BLUE,
            16,
            8,
            Some(FlowBorder {
                width: (1.5 * EMU_PER_PT as f64) as Emu,
                color: DADS_BLUE,
                style: BorderStyle::Dotted,
                space: 8 * EMU_PER_PT,
                art: None,
            }),
        ),
        // H3: Subsection heading
        (3, 1150, DADS_BLUE, 12, 5, None),
        // H4: Minor heading
        (4, 1050, DADS_BLUE_SECONDARY, 8, 4, None),
        (5, 1000, DADS_BLUE_SECONDARY, 6, 3, None),
        (6, 950, DADS_MUTED, 6, 3, None),
    ];

    for (level, size_hp, color, before_pt, after_pt, top_border) in heading_specs {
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
        if let Some(border) = top_border {
            entry.para.borders[0] = Some(Some(border));
        }
        entry.run.bold = Some(true);
        entry.run.size = Some(size_hp);
        entry.run.cs_size = Some(size_hp);
        entry.run.color = Some(color);
        entry.run.theme_color = None;
        entry.run.font = Some("Noto Sans JP".to_string());
        entry.run.h_ansi_font = Some("Noto Sans JP".to_string());
        entry.run.east_asian_font = Some("Noto Sans JP".to_string());
    }

    // Automatic subtle DRAFT watermark when in draft stage and user didn't specify one
    if spec.is_draft && spec.draft_watermark && !spec.has_explicit_watermark && doc.watermark.is_none()
    {
        doc.watermark = Some(Watermark {
            text: "DRAFT".to_string(),
            font: "Noto Sans JP".to_string(),
            color: Rgb(0xD8DCE6),
            semitransparent: true,
            rotation: -45,
            size: None,
        });
    }
}

/// Apply post-parse DS-671.1 layout enhancements:
/// - Style body tables with DADS blue-tint header & subtle zebra striping
/// - Style TOC entries with `CONTENTS` header and chapter dividers
/// - Format chapter H1 headings (`"1 概要"` → large chapter numeral + title + page break)
/// - Prepend cover page (DS number, series, title, subtitle, date, org, Normative/Informative,
///   Draft, Sensitivity badges & handling card, bottom blue gradient graphic)
/// - Set DS-671.1 running header and `page {page}` footer (suppressed on cover via `title_page`)
pub(super) fn apply_postprocess(
    spec: &DadsGuidelineSpec,
    sensitivity: Option<&SensitivityLabel>,
    doc: &mut FlowDocument,
    media: &mut Vec<Media>,
    next_media_id: &mut u64,
) {
    let mut next_id = doc.new_id().max(1000);
    let mut fresh_id = || {
        let id = next_id;
        next_id += 1;
        id
    };

    // 1. Style GFM tables in body with DADS palette
    for block in &mut doc.body {
        if let Block::Table(table) = block {
            style_dads_table(table, &doc.styles);
        }
    }

    // 2. Style TOC blocks if `::: toc` was expanded
    style_toc_section(doc, &mut fresh_id);

    // 3. Format H1 chapter headings (page break before chapters after the first, large numeral split)
    format_chapter_headings(doc, spec.cover);

    let content_width = (doc.page.size.width - doc.page.left - doc.page.right).max(1_000_000);

    // 4. Prepend cover page
    if spec.cover {
        let cover_blocks = build_cover_blocks(
            spec,
            sensitivity,
            content_width,
            &doc.styles,
            media,
            next_media_id,
            &mut fresh_id,
        );
        doc.body.splice(0..0, cover_blocks);
        doc.title_page = true;
        // Keep cover page header & footer clean
        doc.header_first.clear();
        doc.footer_first.clear();
        doc.linked[2] = false;
        doc.linked[3] = false;
    }

    // 5. Running header (pages 2+)
    if !spec.has_explicit_header {
        let header_p = build_running_header(spec, sensitivity, &doc.styles, &mut fresh_id);
        if let Some(p) = header_p {
            doc.header = vec![Block::Paragraph(p)];
            doc.linked[0] = false;
        }
    }

    // 6. Running footer (pages 2+): left doc title, right `page {page}`
    if !spec.has_explicit_footer {
        let footer_p = build_running_footer(spec, content_width, &doc.styles, &mut fresh_id);
        doc.footer = vec![Block::Paragraph(footer_p)];
        doc.linked[1] = false;
    }
}

fn style_dads_table(table: &mut FlowTable, styles: &FlowStyles) {
    let thin_border = FlowBorder {
        width: (0.5 * EMU_PER_PT as f64) as Emu,
        color: DADS_TABLE_BORDER,
        style: BorderStyle::Single,
        space: 0,
        art: None,
    };
    let header_bottom = FlowBorder {
        width: (1.5 * EMU_PER_PT as f64) as Emu,
        color: DADS_BLUE,
        style: BorderStyle::Single,
        space: 0,
        art: None,
    };
    let header_edge = FlowBorder {
        width: (0.5 * EMU_PER_PT as f64) as Emu,
        color: DADS_BLUE_BORDER,
        style: BorderStyle::Single,
        space: 0,
        art: None,
    };

    table.borders = [
        Some(Some(thin_border)),
        Some(Some(thin_border)),
        Some(Some(thin_border)),
        Some(Some(thin_border)),
        Some(Some(thin_border)),
        Some(Some(thin_border)),
    ];

    for (r_idx, row) in table.rows.iter_mut().enumerate() {
        let is_header = row.header || r_idx == 0;
        let is_stripe = !is_header && r_idx % 2 == 0;
        for cell in &mut row.cells {
            cell.margins = [
                5 * EMU_PER_PT,
                7 * EMU_PER_PT,
                5 * EMU_PER_PT,
                7 * EMU_PER_PT,
            ];
            if is_header {
                cell.shading = Some(DADS_BLUE_TINT);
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
                if is_stripe {
                    cell.shading = Some(DADS_TABLE_STRIPE);
                }
                cell.borders = [
                    Some(thin_border),
                    Some(thin_border),
                    Some(thin_border),
                    Some(thin_border),
                ];
            }
            for blk in &mut cell.blocks {
                if let Block::Paragraph(p) = blk {
                    p.direct.before = Some(0);
                    p.direct.after = Some(0);
                    p.direct.line = Some(LineHeight::Auto(312)); // 1.3x inside tables
                    if is_header {
                        for run in &mut p.runs {
                            run.format.bold = Some(true);
                            run.format.color = Some(DADS_BLUE);
                        }
                    }
                    p.resolve(styles);
                }
            }
        }
    }
}

fn style_toc_section(doc: &mut FlowDocument, fresh_id: &mut impl FnMut() -> u32) {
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

    for (offset, block) in doc.body[start_idx..=end_idx].iter_mut().enumerate() {
        if let Block::Paragraph(p) = block {
            let left_emu = p.direct.left.unwrap_or(0);
            let is_chapter = left_emu == 0;
            if is_chapter {
                p.direct.before = Some(if offset == 0 { 8 } else { 10 } * EMU_PER_PT);
                p.direct.after = Some(4 * EMU_PER_PT);
                p.direct.borders[0] = Some(Some(FlowBorder {
                    width: (0.75 * EMU_PER_PT as f64) as Emu,
                    color: DADS_TOC_RULE,
                    style: BorderStyle::Single,
                    space: 6 * EMU_PER_PT,
                    art: None,
                }));
                for run in &mut p.runs {
                    run.format.bold = Some(true);
                    run.format.size = Some(1100);
                    run.format.color = Some(DADS_BLUE);
                }
            } else {
                p.direct.before = Some(1 * EMU_PER_PT);
                p.direct.after = Some(2 * EMU_PER_PT);
                for run in &mut p.runs {
                    run.format.size = Some(900);
                    run.format.color = Some(DADS_TEXT);
                }
            }
            p.resolve(&doc.styles);
        }
    }

    // Insert "CONTENTS" heading right before the TOC entries
    let mut contents_p = FlowParagraph {
        id: fresh_id(),
        style: doc.styles.default_paragraph.clone(),
        direct: ParaFormat {
            before: Some(4 * EMU_PER_PT),
            after: Some(12 * EMU_PER_PT),
            keep_next: Some(true),
            ..ParaFormat::default()
        },
        runs: vec![styled_text_run("CONTENTS", 1500, true, DADS_BLUE)],
        ..FlowParagraph::default()
    };
    contents_p.resolve(&doc.styles);
    doc.body.insert(start_idx, Block::Paragraph(contents_p));

    // Add a page break right after the TOC so chapter 1 starts cleanly on the next page
    let after_toc = end_idx + 2;
    let next_is_h1 = doc.body.get(after_toc).is_some_and(is_heading_1);
    if !next_is_h1 {
        let mut pb = FlowParagraph {
            id: fresh_id(),
            style: doc.styles.default_paragraph.clone(),
            runs: vec![FlowRun::new(FlowRunKind::PageBreak, FlowRunStyle::default())],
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

/// Split `"1 概要"` or `"1. 概要"` into `Some(("1", "概要"))` for DS-671.1 large chapter numerals.
fn split_chapter_heading(text: &str) -> Option<(&str, &str)> {
    let trimmed = text.trim();
    let num_end = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if num_end == 0 || num_end > 2 {
        return None;
    }
    let num = &trimmed[..num_end];
    let rest = &trimmed[num_end..];
    let rest = rest.strip_prefix('.').unwrap_or(rest);
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let title = rest.trim();
    if title.is_empty() {
        return None;
    }
    Some((num, title))
}

fn format_chapter_headings(doc: &mut FlowDocument, has_cover: bool) {
    let mut seen_h1 = 0usize;
    let mut seen_non_empty_before_h1 = false;

    for block in &mut doc.body {
        if is_heading_1(block) {
            if let Block::Paragraph(p) = block {
                // Start every chapter on a new page (except the very first block right after cover
                // which already ends with a page break).
                if seen_h1 > 0 || (seen_non_empty_before_h1 && !has_cover) || seen_non_empty_before_h1
                {
                    p.direct.page_break_before = Some(true);
                }

                // Format "1 概要" / "1. 概要" into DS-671.1 oversized blue chapter numeral + title
                let full_text = p.text();
                if let Some((num, title)) = split_chapter_heading(&full_text) {
                    let num_owned = num.to_string();
                    let title_owned = title.to_string();
                    let mut num_run = styled_text_run(&num_owned, 4800, false, DADS_BLUE);
                    num_run.format.bold = Some(false);
                    let br_run = FlowRun::new(FlowRunKind::LineBreak, FlowRunStyle::default());
                    let title_run = styled_text_run(&title_owned, 2000, true, DADS_BLUE);
                    p.runs = vec![num_run, br_run, title_run];
                    p.direct.line = Some(LineHeight::Auto(276)); // 1.15x tight chapter lockup
                    p.direct.before = Some(0);
                    p.direct.after = Some(16 * EMU_PER_PT);
                }
                p.resolve(&doc.styles);
            }
            seen_h1 += 1;
        } else {
            seen_non_empty_before_h1 = true;
        }
    }
}

fn styled_text_run(text: &str, size_hp: u32, bold: bool, color: Rgb) -> FlowRun {
    let mut r = FlowRun::new(
        FlowRunKind::Text(text.to_string()),
        FlowRunStyle::default(),
    );
    r.format = RunFormat {
        font: Some("Noto Sans JP".to_string()),
        h_ansi_font: Some("Noto Sans JP".to_string()),
        east_asian_font: Some("Noto Sans JP".to_string()),
        size: Some(size_hp),
        cs_size: Some(size_hp),
        bold: Some(bold),
        color: Some(color),
        ..RunFormat::default()
    };
    r
}

fn build_cover_blocks(
    spec: &DadsGuidelineSpec,
    sensitivity: Option<&SensitivityLabel>,
    content_width: Emu,
    styles: &FlowStyles,
    media: &mut Vec<Media>,
    next_media_id: &mut u64,
    fresh_id: &mut impl FnMut() -> u32,
) -> Vec<Block> {
    let mut blocks = Vec::new();
    let default_style = styles.default_paragraph.clone();

    let has_handling_card = sensitivity.is_some_and(|l| {
        l.distribution_scope.is_some()
            || l.distribution_purpose.is_some()
            || l.handling_notice.is_some()
            || l.owner.is_some()
            || l.contact.is_some()
            || l.valid_until.is_some()
            || !l.tags.is_empty()
    });

    // 1. DS number + series line (e.g. "DS-671.1   デジタル社会推進実践ガイドブック")
    if spec.ds_number.is_some() || spec.series.is_some() {
        let mut runs = Vec::new();
        if let Some(ds) = &spec.ds_number {
            runs.push(styled_text_run(ds, 2200, true, DADS_BLUE));
        }
        if let Some(series) = &spec.series {
            if !runs.is_empty() {
                runs.push(styled_text_run("   ", 1150, false, DADS_BLUE));
            }
            runs.push(styled_text_run(series, 1150, true, DADS_BLUE));
        }
        let mut p = FlowParagraph {
            id: fresh_id(),
            style: default_style.clone(),
            direct: ParaFormat {
                align: Some(FlowAlign::Left),
                before: Some(4 * EMU_PER_PT),
                after: Some(if has_handling_card { 6 } else { 10 } * EMU_PER_PT),
                line: Some(LineHeight::Auto(264)),
                ..ParaFormat::default()
            },
            runs,
            ..FlowParagraph::default()
        };
        p.resolve(styles);
        blocks.push(Block::Paragraph(p));
    }

    // 2. Main Japanese title (28pt Bold DADS Blue, 24pt when handling card is shown)
    if let Some(title) = &spec.title {
        let title_hp = if has_handling_card { 2400 } else { 2800 };
        let mut p = FlowParagraph {
            id: fresh_id(),
            style: default_style.clone(),
            direct: ParaFormat {
                align: Some(FlowAlign::Left),
                before: Some(2 * EMU_PER_PT),
                after: Some(if has_handling_card { 6 } else { 8 } * EMU_PER_PT),
                line: Some(LineHeight::Auto(288)), // 1.2x
                ..ParaFormat::default()
            },
            runs: vec![styled_text_run(title, title_hp, true, DADS_BLUE)],
            ..FlowParagraph::default()
        };
        p.resolve(styles);
        blocks.push(Block::Paragraph(p));
    }

    // 3. English subtitle (19pt Bold DADS Blue, 16pt when handling card is shown)
    if let Some(subtitle) = &spec.subtitle {
        let sub_hp = if has_handling_card { 1600 } else { 1900 };
        let mut p = FlowParagraph {
            id: fresh_id(),
            style: default_style.clone(),
            direct: ParaFormat {
                align: Some(FlowAlign::Left),
                before: Some(0),
                after: Some(if has_handling_card { 10 } else { 16 } * EMU_PER_PT),
                line: Some(LineHeight::Auto(264)),
                ..ParaFormat::default()
            },
            runs: vec![styled_text_run(subtitle, sub_hp, true, DADS_BLUE)],
            ..FlowParagraph::default()
        };
        p.resolve(styles);
        blocks.push(Block::Paragraph(p));
    }

    // 4. Published date & organization (11pt Bold DADS Blue)
    if spec.date.is_some() || spec.organization.is_some() {
        let mut runs = Vec::new();
        if let Some(date) = &spec.date {
            runs.push(styled_text_run(date, 1100, true, DADS_BLUE));
        }
        if let Some(org) = &spec.organization {
            if !runs.is_empty() {
                runs.push(FlowRun::new(FlowRunKind::LineBreak, FlowRunStyle::default()));
            }
            runs.push(styled_text_run(org, 1100, true, DADS_BLUE));
        }
        let mut p = FlowParagraph {
            id: fresh_id(),
            style: default_style.clone(),
            direct: ParaFormat {
                align: Some(FlowAlign::Left),
                before: Some(2 * EMU_PER_PT),
                after: Some(if has_handling_card { 12 } else { 18 } * EMU_PER_PT),
                line: Some(LineHeight::Auto(300)),
                ..ParaFormat::default()
            },
            runs,
            ..FlowParagraph::default()
        };
        p.resolve(styles);
        blocks.push(Block::Paragraph(p));
    }

    // 5. Badge bar: Normative/Informative + Draft + Sensitivity badges side by side
    let mut badges: Vec<(String, Rgb, Rgb, Rgb, Emu)> = Vec::new();
    if let Some(ns) = spec.normative_status {
        match ns {
            NormativeStatus::Informative => badges.push((
                ns.label().to_string(),
                Rgb::WHITE,
                DADS_BLUE,
                DADS_BLUE,
                (1.0 * EMU_PER_PT as f64) as Emu,
            )),
            NormativeStatus::Normative => badges.push((
                ns.label().to_string(),
                DADS_BLUE,
                DADS_BLUE,
                Rgb::WHITE,
                (1.0 * EMU_PER_PT as f64) as Emu,
            )),
        }
    }
    if let Some(draft_text) = spec.effective_draft_badge() {
        badges.push((
            draft_text,
            DRAFT_BG,
            DRAFT_BORDER,
            DRAFT_TEXT,
            (1.5 * EMU_PER_PT as f64) as Emu,
        ));
    }
    if let Some(label) = sensitivity {
        let colors = label.badge_colors();
        badges.push((
            label.format_badge_text(),
            colors.bg,
            colors.border,
            colors.text,
            (1.0 * EMU_PER_PT as f64) as Emu,
        ));
    }

    if !badges.is_empty() {
        let badge_table = build_cover_badge_table(&badges, styles, fresh_id);
        blocks.push(Block::Table(badge_table));
    }

    // 6. Handling / classification notice card (when sensitivity details or draft metadata exist)
    if let Some(label) = sensitivity.filter(|_| has_handling_card) {
        let mut spacer = FlowParagraph {
            id: fresh_id(),
            style: default_style.clone(),
            direct: ParaFormat {
                before: Some(0),
                after: Some(4 * EMU_PER_PT),
                line: Some(LineHeight::Exact(4 * EMU_PER_PT)),
                ..ParaFormat::default()
            },
            ..FlowParagraph::default()
        };
        spacer.resolve(styles);
        blocks.push(Block::Paragraph(spacer));

        let card = build_handling_notice_card(label, content_width, styles, fresh_id);
        blocks.push(Block::Table(card));
    }

    // 7. Bottom DS-671.1 blue gradient graphic
    // Adjust height dynamically so the cover always fits cleanly on Page 1.
    let gradient_height_mm = if has_handling_card { 38.0 } else { 88.0 };
    let spacer_pt = if has_handling_card { 12 } else { 64 };
    let mut grad_spacer = FlowParagraph {
        id: fresh_id(),
        style: default_style.clone(),
        direct: ParaFormat {
            before: Some(spacer_pt * EMU_PER_PT),
            after: Some(0),
            line: Some(LineHeight::Exact(4 * EMU_PER_PT)),
            ..ParaFormat::default()
        },
        ..FlowParagraph::default()
    };
    grad_spacer.resolve(styles);
    blocks.push(Block::Paragraph(grad_spacer));

    let png_bytes = generate_dads_cover_gradient_png(640, 320);
    let media_id = MediaId(*next_media_id);
    *next_media_id += 1;
    media.push(Media {
        id: media_id,
        format: MediaFormat::Png,
        data: png_bytes.into(),
    });
    let grad_size = EmuSize::new(content_width, (gradient_height_mm * EMU_PER_MM).round() as Emu);
    let mut grad_p = FlowParagraph {
        id: fresh_id(),
        style: default_style.clone(),
        direct: ParaFormat {
            before: Some(0),
            after: Some(0),
            align: Some(FlowAlign::Center),
            ..ParaFormat::default()
        },
        runs: vec![
            FlowRun::new(
                FlowRunKind::Picture {
                    media: media_id,
                    size: grad_size,
                    look: PictureLook::default(),
                },
                FlowRunStyle::default(),
            ),
            FlowRun::new(FlowRunKind::PageBreak, FlowRunStyle::default()),
        ],
        ..FlowParagraph::default()
    };
    grad_p.resolve(styles);
    blocks.push(Block::Paragraph(grad_p));

    blocks
}

fn build_cover_badge_table(
    badges: &[(String, Rgb, Rgb, Rgb, Emu)],
    styles: &FlowStyles,
    fresh_id: &mut impl FnMut() -> u32,
) -> FlowTable {
    let gap_width = (4.0 * EMU_PER_MM).round() as Emu;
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

        // Estimate badge cell width cleanly based on text display width
        let visual_units: usize = text
            .chars()
            .map(|c| if c.is_ascii() { 1 } else { 2 })
            .sum();
        let width_mm = ((visual_units as f64) * 2.5 + 14.0).clamp(34.0, 82.0);
        let col_w = (width_mm * EMU_PER_MM).round() as Emu;
        columns.push(col_w);

        let border = FlowBorder {
            width: *border_w,
            color: *border_color,
            style: BorderStyle::Single,
            space: 0,
            art: None,
        };
        let mut p = FlowParagraph {
            id: fresh_id(),
            style: styles.default_paragraph.clone(),
            direct: ParaFormat {
                before: Some(0),
                after: Some(0),
                align: Some(FlowAlign::Center),
                line: Some(LineHeight::Auto(264)),
                ..ParaFormat::default()
            },
            runs: vec![styled_text_run(text, 1200, true, *fg)],
            ..FlowParagraph::default()
        };
        p.resolve(styles);

        cells.push(FlowCell {
            blocks: vec![Block::Paragraph(p)],
            shading: Some(*bg),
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
    content_width: Emu,
    styles: &FlowStyles,
    fresh_id: &mut impl FnMut() -> u32,
) -> FlowTable {
    let accent = label.badge_colors().bg;
    let mut card_blocks = Vec::new();
    let default_style = styles.default_paragraph.clone();

    let mut add_line = |key: &str, value: &str| {
        let mut p = FlowParagraph {
            id: fresh_id(),
            style: default_style.clone(),
            direct: ParaFormat {
                before: Some(1 * EMU_PER_PT),
                after: Some(2 * EMU_PER_PT),
                line: Some(LineHeight::Auto(300)),
                ..ParaFormat::default()
            },
            runs: vec![
                styled_text_run(&format!("{key}: "), 850, true, DADS_TEXT),
                styled_text_run(value, 850, false, DADS_TEXT),
            ],
            ..FlowParagraph::default()
        };
        p.resolve(styles);
        card_blocks.push(Block::Paragraph(p));
    };

    if !label.tags.is_empty() {
        add_line("取扱制限", &label.tags.join(" / "));
    }
    if let Some(scope) = label.distribution_scope.as_deref() {
        add_line("配布範囲", scope);
    }
    if let Some(purpose) = label.distribution_purpose.as_deref() {
        add_line("利用目的", purpose);
    }
    if let Some(notice) = label.handling_notice.as_deref() {
        add_line("取扱注意", notice);
    }
    if let Some(owner) = label.owner.as_deref() {
        add_line("管理部門", owner);
    }
    if let Some(contact) = label.contact.as_deref() {
        add_line("連絡先", contact);
    }
    if let Some(valid_until) = label.valid_until.as_deref() {
        add_line("有効期限", valid_until);
    }

    let left_accent = FlowBorder {
        width: (3.0 * EMU_PER_PT as f64) as Emu,
        color: accent,
        style: BorderStyle::Single,
        space: 0,
        art: None,
    };
    let subtle_edge = FlowBorder {
        width: (0.5 * EMU_PER_PT as f64) as Emu,
        color: DADS_TABLE_BORDER,
        style: BorderStyle::Single,
        space: 0,
        art: None,
    };

    let cell = FlowCell {
        blocks: card_blocks,
        shading: Some(DADS_TABLE_STRIPE),
        borders: [
            Some(subtle_edge),
            Some(subtle_edge),
            Some(subtle_edge),
            Some(left_accent),
        ],
        own_borders: [
            Some(Some(subtle_edge)),
            Some(Some(subtle_edge)),
            Some(Some(subtle_edge)),
            Some(Some(left_accent)),
        ],
        margins: [
            7 * EMU_PER_PT,
            10 * EMU_PER_PT,
            7 * EMU_PER_PT,
            10 * EMU_PER_PT,
        ],
        ..FlowCell::default()
    };

    FlowTable {
        id: fresh_id(),
        columns: vec![content_width],
        rows: vec![FlowRow {
            id: fresh_id(),
            cells: vec![cell],
            cant_split: true,
            ..FlowRow::default()
        }],
        indent: 0,
        align: FlowAlign::Left,
        borders: [Some(None); 6],
        ..FlowTable::default()
    }
}

fn build_running_header(
    spec: &DadsGuidelineSpec,
    sensitivity: Option<&SensitivityLabel>,
    styles: &FlowStyles,
    fresh_id: &mut impl FnMut() -> u32,
) -> Option<FlowParagraph> {
    let mut runs = Vec::new();

    if let Some(label) = sensitivity {
        let color = label.badge_colors().bg;
        runs.push(styled_text_run(
            &format!("[{}]", label.format_badge_text()),
            850,
            true,
            color,
        ));
    }

    if let Some(draft_badge) = spec.effective_draft_badge() {
        if !runs.is_empty() {
            runs.push(styled_text_run("  ", 850, false, DADS_MUTED));
        }
        runs.push(styled_text_run(
            &format!("[{draft_badge}]"),
            850,
            true,
            DRAFT_TEXT,
        ));
    }

    let doc_id = spec.running_doc_title();
    if !doc_id.is_empty() {
        if !runs.is_empty() {
            runs.push(styled_text_run("  |  ", 800, false, DADS_MUTED));
        }
        runs.push(styled_text_run(&doc_id, 800, false, DADS_MUTED));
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
    spec: &DadsGuidelineSpec,
    content_width: Emu,
    styles: &FlowStyles,
    fresh_id: &mut impl FnMut() -> u32,
) -> FlowParagraph {
    let mut runs = Vec::new();
    let left_label = spec.running_doc_title();
    if !left_label.is_empty() {
        runs.push(styled_text_run(&left_label, 800, false, DADS_MUTED));
    }
    runs.push(FlowRun::new(FlowRunKind::Tab, FlowRunStyle::default()));
    runs.push(styled_text_run("page ", 850, false, DADS_TEXT));
    let mut page_run = FlowRun::new(FlowRunKind::PageNumber, FlowRunStyle::default());
    page_run.format = RunFormat {
        font: Some("Noto Sans JP".to_string()),
        h_ansi_font: Some("Noto Sans JP".to_string()),
        east_asian_font: Some("Noto Sans JP".to_string()),
        size: Some(850),
        cs_size: Some(850),
        bold: Some(true),
        color: Some(DADS_TEXT),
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

/// Generate a DS-671.1-inspired vertical gradient PNG (pure white at top fading smoothly
/// with subtle organic grain into Digital Agency Blue `#0017C1` at the bottom).
fn generate_dads_cover_gradient_png(width: u32, height: u32) -> Vec<u8> {
    let mut img = image::RgbaImage::new(width, height);
    let target_r = 0.0f32;
    let target_g = 23.0f32;
    let target_b = 193.0f32;

    for y in 0..height {
        // Ease-in quadratic curve so the top stays bright white and bottom saturates to #0017C1
        let t = (y as f32) / (height.saturating_sub(1).max(1) as f32);
        let base_alpha = t * t;
        for x in 0..width {
            // Deterministic hash noise for subtle DS-671.1 risograph-like dither texture
            let mut h = x
                .wrapping_mul(374_761_393)
                .wrapping_add(y.wrapping_mul(668_265_263));
            h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
            let noise = ((h ^ (h >> 16)) & 0xFF) as f32 / 255.0 - 0.5;
            // Attenuate grain near pure white top and pure blue bottom
            let grain_env = 4.0 * base_alpha * (1.0 - base_alpha);
            let blend = (base_alpha + noise * 0.14 * grain_env).clamp(0.0, 1.0);

            let r = (255.0 * (1.0 - blend) + target_r * blend).round() as u8;
            let g = (255.0 * (1.0 - blend) + target_g * blend).round() as u8;
            let b = (255.0 * (1.0 - blend) + target_b * blend).round() as u8;
            img.put_pixel(x, y, image::Rgba([r, g, b, 255]));
        }
    }

    let mut buf = Cursor::new(Vec::new());
    let _ = image::DynamicImage::ImageRgba8(img).write_to(&mut buf, image::ImageFormat::Png);
    buf.into_inner()
}
