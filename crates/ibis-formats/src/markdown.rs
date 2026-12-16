// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Rich Markdown (`.md`) native reader, writer, and `.docx` converter for `ibisOffice`.
//!
//! Supports:
//! - YAML Frontmatter (`--- ... ---`): document properties (`title`, `subtitle`, `author`, `keywords`, `description`, `company`),
//!   page setup (`size`/`paper`, `orientation`, `margins`, `columns`, `column_separator`, `direction`),
//!   typography (`font`, `east_asian_font`, `font_size`, `style_set`, `paragraph_spacing`),
//!   header & footer (`header`, `footer` with `{page}` and `{filename}` fields),
//!   `watermark`, `page_color`, `line_numbers`, and `track_changes`.
//! - Block elements:
//!   - ATX headings (`#` .. `######`) with optional attribute blocks `{#anchor align=center}`
//!   - Paragraphs with optional `{align=left|center|right|justify|distribute}`
//!   - Blockquotes (`> ...`) and GitHub Alerts (`> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`, `> [!WARNING]`, `> [!CAUTION]`)
//!   - Bullet lists (`- `, `* `, `+ `) and ordered lists (`1. `) with nested levels (`0..8`)
//!   - Task lists (`- [ ] `, `- [x] `) mapped to `FlowRunKind::CheckBox`
//!   - Fenced code blocks (` ```lang ... ``` `) with monospace styling, shading, and border
//!   - Display math (`$$ ... $$` and ` ```math ` / ` ```latex `) via `ibis_doc_model::latex::parse_latex`
//!   - Native Office charts (` ```chart `) with `type`, `title`, `width`, `height`, and CSV or YAML series data
//!   - GFM Pipe tables (`| ... |`) with column alignment (`:---`, `:---:`, `---:`), header shading, and inline formatting
//!   - Page breaks (`\newpage`, `::: pagebreak`, `<!-- pagebreak -->`), column breaks (`\columnbreak`, `::: columnbreak`),
//!     horizontal rules (`---`, `***`), Table of Contents (`::: toc`, `[TOC]`), and Footnote definitions (`[^id]: ...`)
//! - Inline elements:
//!   - `**bold**`, `*italic*`, `***bold italic***`, `~~strikethrough~~`, `++underline++`, `==highlight==`, `^superscript^`, `~subscript~`, `` `code` ``
//!   - Inline math `$...$`
//!   - Links `[text](url)` and `[text](#bookmark)`
//!   - Footnote references `[^id]`
//!   - Japanese Ruby `{漢字|かんじ}` and `｜漢字《かんじ》`
//!   - Tate-chu-yoko `[25]{.tcy}` and Emphasis marks `《《強調》》` / `[強調]{.em}`
//!   - CriticMarkup Tracked Changes & Comments: `{++insert++}`, `{--delete--}`, `{~~old~>new~~}`, `{>>author: comment<<}`
//!   - Inline Data URI images `![alt](data:image/png;base64,...){width=... height=...}`

mod browser_html;
mod document_template;
mod diagrams;
mod design_spec;
mod marp;
mod metafile_preview;

pub use crate::markdown_source_map::{
    MarkdownBlockSpan, MarkdownSourceMap, patch_markdown_from_visual_edit,
    try_patch_markdown_from_visual_edit,
};
mod myst;
mod obsidian;
mod okf_metadata;
mod qr;
mod shape_text;
pub mod sorane_mark_bridge;
pub(crate) mod slide_layout;
mod dads_layouts;
mod overview_sheet;
mod ascii_art;
mod dynamic_slides;
pub mod academic;
pub mod docx_migrate;
pub mod faq_dataset;
pub mod legal_policy;
pub mod oss_manual;
pub mod reproducible;
pub mod security_blocks;
mod spec_blocks;
pub mod standards;
pub mod vault_impact;
pub mod vault_tasks;
mod tech_slides;
pub use spec_blocks::{
    SpecDiagnostic, SpecDiagnosticsReport, diagnose_markdown_specification,
    export_markdown_spec_redline_docx, inline_external_spec_sources,
};
pub use tech_slides::{SlidePatchAction, patch_markdown_slide};
pub use document_template::watermark_commands;
pub(crate) use document_template::restyle_flow_document_with_theme;
pub use sorane_mark_bridge::{
    MarkdownHtmlOptions, MarkdownHtmlOutput, export_markdown_to_html, render_markdown_to_html,
    select_publication_markdown,
};
pub mod roundtrip;

/// The HTML of a text as a reader sees it: whitespace does not matter outside `<pre>` (a soft line break is a space), and between tags.
#[doc(hidden)]
pub fn normalised_html(text: &str) -> String {
    use pulldown_cmark::{Options, Parser, html};
    let mut out = String::new();
    html::push_html(&mut out, Parser::new_ext(text, Options::empty()));
    let mut normalised = String::new();
    let mut rest = out.as_str();
    while !rest.is_empty() {
        let (flow, pre, after) = match rest.find("<pre") {
            Some(start) => match rest[start..].find("</pre>") {
                Some(end) => (&rest[..start], &rest[start..start + end + 6], &rest[start + end + 6..]),
                None => (&rest[..start], &rest[start..], ""),
            },
            None => (rest, "", ""),
        };
        let mut previous_space = false;
        for c in flow.chars() {
            if c.is_whitespace() {
                if !previous_space {
                    normalised.push(' ');
                }
                previous_space = true;
            } else {
                normalised.push(c);
                previous_space = false;
            }
        }
        normalised.push_str(pre);
        rest = after;
    }
    // A space next to a tag is not told from none.
    normalised.replace("> ", ">").replace(" <", "<")
}

/// Same as [`normalised_html`] with GFM extensions (tables, strikethrough, tasklists, footnotes) enabled.
#[doc(hidden)]
pub fn normalised_gfm_html(text: &str) -> String {
    normalised_pulldown_html(text, false, false)
}

/// Same as [`normalised_gfm_html`] with optional `ENABLE_MATH` and `ENABLE_HEADING_ATTRIBUTES`.
#[doc(hidden)]
pub fn normalised_pulldown_html(text: &str, enable_math: bool, enable_heading_attrs: bool) -> String {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, html};
    let mut opts = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;
    if enable_math {
        opts |= Options::ENABLE_MATH;
    }
    if enable_heading_attrs {
        opts |= Options::ENABLE_HEADING_ATTRIBUTES;
    }
    let mut body_events = Vec::new();
    let mut def_events: HashMap<String, Vec<Event<'_>>> = HashMap::new();
    let mut ref_order: Vec<String> = Vec::new();
    let mut active_def: Option<(String, usize, Vec<Event<'_>>)> = None;
    for event in Parser::new_ext(text, opts) {
        if let Some((_label, depth, buf)) = active_def.as_mut() {
            match &event {
                Event::Start(Tag::FootnoteDefinition(_)) => *depth += 1,
                Event::End(TagEnd::FootnoteDefinition) => {
                    *depth -= 1;
                    if *depth == 0 {
                        buf.push(event);
                        let (label, _, events) = active_def.take().unwrap();
                        def_events.entry(label).or_insert(events);
                        continue;
                    }
                }
                Event::FootnoteReference(ref_label) => {
                    let s = ref_label.to_string();
                    if !ref_order.contains(&s) {
                        ref_order.push(s);
                    }
                }
                _ => {}
            }
            buf.push(event);
        } else {
            match &event {
                Event::Start(Tag::FootnoteDefinition(label)) => {
                    active_def = Some((label.to_string(), 1, vec![event]));
                }
                Event::FootnoteReference(label) => {
                    let s = label.to_string();
                    if !ref_order.contains(&s) {
                        ref_order.push(s);
                    }
                    body_events.push(event);
                }
                _ => body_events.push(event),
            }
        }
    }
    for label in ref_order {
        if let Some(events) = def_events.remove(&label) {
            body_events.extend(events);
        }
    }
    let mut out = String::new();
    html::push_html(&mut out, body_events.into_iter());
    let mut normalised = String::new();
    let mut rest = out.as_str();
    while !rest.is_empty() {
        let (flow, pre, after) = match rest.find("<pre") {
            Some(start) => match rest[start..].find("</pre>") {
                Some(end) => (&rest[..start], &rest[start..start + end + 6], &rest[start + end + 6..]),
                None => (&rest[..start], &rest[start..], ""),
            },
            None => (rest, "", ""),
        };
        let mut previous_space = false;
        for c in flow.chars() {
            if c.is_whitespace() {
                if !previous_space {
                    normalised.push(' ');
                }
                previous_space = true;
            } else {
                normalised.push(c);
                previous_space = false;
            }
        }
        normalised.push_str(pre);
        rest = after;
    }
    normalised.replace("> ", ">").replace(" <", "<")
}

/// The typeface used when typing an inline code span.
pub const CODE_FONT: &str = "Courier New";

/// Both the current code font and the font saved by earlier versions.
pub fn is_code_font(font: Option<&str>) -> bool {
    matches!(font, Some(CODE_FONT | "Consolas"))
}

pub const LAW_SENTENCE_COMMENT: &str = "<!-- ibis-law-sentences ";

fn is_law_profile(metadata: &str) -> bool {
    roundtrip::law_profile_is_declared(metadata)
}

fn markdown_profile(metadata: &str) -> Option<String> {
    if !is_law_profile(metadata) {
        return None;
    }
    Some(metadata.lines().filter(|line| {
        !line.starts_with(char::is_whitespace) && line.split_once(':').is_some_and(|(key, _)| {
            let key = key.trim_end();
            key.starts_with("law_") || matches!(
                key, "type" | "x-ibis-format" | "era" | "year" | "promulgate_month" | "promulgate_day" | "num" | "lang"
            )
        })
    }).collect::<Vec<_>>().join("\n"))
}
pub use roundtrip::{SourceDiagnostic, SourceIssue};
mod picture_anchor;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use ibis_doc_model::latex::parse_latex;
use ibis_doc_model::{
    AxisKind, Block, BorderStyle, CellDirection, Chart, ChartGroup, ChartText, ChartTitle, ChartType,
    Comment, DataLabels, DocProperties, EMU_PER_INCH, EMU_PER_MM, EMU_PER_POINT as EMU_PER_PT,
    EMU_PER_PX, EmphasisMark, Emu, EmuRect, EmuSize, Fill, FlowAlign, FlowBorder, FlowCell,
    FlowDocument, FlowParagraph, FlowPos, FlowRow, FlowRun, FlowRunKind, FlowRunStyle, FlowStyle,
    FlowStyles, FlowTable, Grouping, LineHeight, LineNumberRestart, LineNumbers, Link, LabelPosition,
    LegendPosition, ListRef, Media, MediaFormat, MediaId, Note, Number, PageSetup, ParaFormat,
    ParagraphSpacingPreset, PictureLook, Presentation, Revision, RevisionKind, Rgb, RowHeight,
    RubyAlign, RunFormat, Series, Shape, ShapeId, ShapeKind, Side, StyleKind, StyleSetPreset,
    TableLook, TableStyleRef, UnitlessLength, VerticalMerge, VerticalPosition, Watermark,
    parse_length_emu,
};

use crate::save::pptx_new_chart::NewChartKind;
use crate::{Error, Opened, SaveOptions};

const DEFAULT_CHART_SIZE: EmuSize = EmuSize::new(5_486_400, 3_200_400);

/// Returns `true` when `data` looks like a UTF-8 Markdown document rather than a binary archive or plain CSV.
pub fn is_markdown(data: &[u8]) -> bool {
    if data.starts_with(b"PK\x03\x04") || data.starts_with(b"\xD0\xCF\x11\xE0") || data.starts_with(b"%PDF-") {
        return false;
    }
    if data.contains(&0) {
        return false;
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let trimmed = text.trim_start();
    if trimmed.is_empty() {
        return false;
    }

    // Check YAML frontmatter at top of file.
    if let Some(frame) = roundtrip::document_frontmatter(trimmed) {
        if frame.lawtext || frame.metadata.lines().any(|l| {
            let l = l.trim();
            !l.is_empty()
                && !l.starts_with('#')
                && l.split_once(':').is_some_and(|(k, _)| {
                    !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                })
        }) {
            return true;
        }
    }

    // Text of a table (a CSV or a TSV: the same number of commas, or of tabs, in each of its lines) is no Markdown for the markers a cell may start with: a bullet (`- note`, `+81-90-...`, `* x`), a
    // quotation or a number and a point. Only what a table does not have (headings, fences, pipes, emphasis, links) says Markdown then.
    let tabular = looks_tabular(trimmed);
    for line in trimmed.lines().take(200) {
        let l = line.trim_start();
        let weak = l.starts_with("- ") || l.starts_with("* ") || l.starts_with("+ ") || l.starts_with("> ") || l == ">" || is_ordered_list_line(l);
        if tabular && weak {
            continue;
        }
        if let Some(rest) = l.strip_prefix('#') {
            let hashes = 1 + rest.chars().take_while(|&c| c == '#').count();
            if hashes <= 6 && rest[hashes - 1..].starts_with(' ') {
                return true;
            }
        }
        if l.starts_with("```")
            || l.starts_with("> ")
            || l == ">"
            || l.starts_with("- [ ] ")
            || l.starts_with("- [x] ")
            || l.starts_with("- [X] ")
            || l.starts_with("- ")
            || l.starts_with("* ")
            || l.starts_with("+ ")
            || l.starts_with(":::")
            || l.starts_with("[^")
            || l == "\\newpage"
            || l == "\\columnbreak"
            || l.trim_end() == "[TOC]"
            || myst::reference(l).is_some()
            || obsidian::image_embed(l).is_some()
            || obsidian::local_link(l).is_some()
            || obsidian::file_link(l).is_some()
            || l.starts_with("$$")
            || is_horizontal_rule(l)
            || is_ordered_list_line(l)
        {
            return true;
        }
        if l.starts_with('|') && l.ends_with('|') && l.len() >= 3 {
            return true;
        }
        if l.contains("**")
            || l.contains("](")
            || l.contains("~~")
            || l.contains("==")
            || l.contains("{++")
            || l.contains("{--")
            || l.contains("{~~")
            || l.contains("{>>")
            || l.contains("[^")
            || has_inline_code_pair(l)
        {
            return true;
        }
    }

    false
}

/// Whether the first lines have the same number (one or more) of commas, or of tabs: the lines of a CSV or a TSV.
fn looks_tabular(text: &str) -> bool {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).take(20).collect();
    if lines.len() < 2 {
        return false;
    }
    [',', '\t'].iter().any(|d| {
        let n = lines[0].matches(*d).count();
        n >= 1 && lines.iter().all(|l| l.matches(*d).count() == n)
    })
}

fn is_ordered_list_line(l: &str) -> bool {
    let digits = l.bytes().take_while(|b| b.is_ascii_digit()).count();
    (1..=4).contains(&digits) && l.as_bytes().get(digits) == Some(&b'.') && l.as_bytes().get(digits + 1) == Some(&b' ')
}

fn has_inline_code_pair(l: &str) -> bool {
    if let Some(first) = l.find('`') {
        let rest = &l[first + 1..];
        rest.contains('`')
    } else {
        false
    }
}

fn split_frontmatter_body(after_open: &str) -> Option<(&str, &str)> {
    let mut offset = 0;
    for line in after_open.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == "---" || trimmed == "..." {
            let fm = &after_open[..offset];
            let rest = &after_open[offset + line.len()..];
            return Some((fm, rest));
        }
        offset += line.len();
    }
    None
}

/// Return `true` when the Markdown bytes contain presentation-mode YAML frontmatter
/// (`marp: true`, `slides: true`, `type: presentation`, or `type: slides`).
pub fn is_presentation_markdown(data: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    let Some((fm, _)) = roundtrip::frontmatter(trimmed) else {
        return false;
    };
    if let Some(format) = roundtrip::metadata_value(fm, "x-ibis-format") {
        return matches!(format, "presentation" | "slides" | "pptx");
    }
    marp::enabled(fm) || fm.lines().any(|line| {
        let Some((key, value)) = line.split_once(':') else {
            return false;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().trim_matches(|c| c == '"' || c == '\'').to_ascii_lowercase();
        matches!(
            (key.as_str(), value.as_str()),
            ("slides", "true")
                | ("type", "presentation" | "slides" | "pptx")
        )
    })
}

/// Return `true` when the Markdown bytes represent a spreadsheet workbook:
/// either via YAML frontmatter (`type: workbook`, `type: spreadsheet`, `type: xlsx`,
/// `workbook: true`, `ibis-workbook: true`, `x-ibis-format: workbook|spreadsheet|xlsx`) or via
/// workbook sheet/metadata markers (`<!-- xlsx-sheet ... -->`, `<!-- ibis-sheet: ... -->`,
/// `<!-- xlsx-date-system:1904 -->`, `<!-- xlsx-defined-names ... -->`) outside fenced code blocks.
pub fn is_workbook_markdown(data: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if let Some((fm, _)) = roundtrip::frontmatter(trimmed) {
        if let Some(format) = roundtrip::metadata_value(fm, "x-ibis-format") {
            return matches!(format, "workbook" | "spreadsheet" | "xlsx");
        }
        if fm.lines().any(|line| {
            let Some((key, value)) = line.split_once(':') else {
                return false;
            };
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim().trim_matches(|c| c == '"' || c == '\'').to_ascii_lowercase();
            matches!(
                (key.as_str(), value.as_str()),
                ("workbook", "true")
                    | ("ibis-workbook", "true")
                    | ("type", "workbook" | "spreadsheet" | "xlsx")
            )
        }) {
            return true;
        }
        if is_presentation_markdown(data) {
            return false;
        }
    }
    let mut fence = None;
    for line in trimmed.lines() {
        let line_trimmed = line.trim_end();
        if is_fenced_line(line_trimmed, &mut fence) {
            continue;
        }
        if line_trimmed.starts_with(XLSX_SHEET_MARKER)
            || parse_ibis_sheet_marker(line_trimmed).is_some()
            || line_trimmed == XLSX_1904_MARKER
            || line_trimmed.starts_with(XLSX_DEFINED_NAMES_MARKER)
        {
            return true;
        }
    }
    false
}

/// Return the source body after a recognized frontmatter block, without rewriting it.
pub fn body_without_frontmatter(text: &str) -> &str {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    roundtrip::document_frontmatter(text.trim_start_matches(['\n', '\r']))
        .map_or(text, |frame| frame.body)
}

/// Resolve a Markdown heading fragment in the loaded document.
pub fn heading_fragment(doc: &FlowDocument, fragment: &str) -> Option<u32> {
    HeadingFragments::new(doc).resolve(fragment)
}

/// Bookmark and generated heading IDs in the same precedence as desktop navigation.
pub struct HeadingFragments(HashMap<String, u32>);

impl HeadingFragments {
    pub fn new(doc: &FlowDocument) -> Self {
        let paragraphs = ibis_doc_model::flow_command::all_paragraphs(doc);
        let mut targets = HashMap::new();
        for paragraph in &paragraphs {
            for bookmark in &paragraph.bookmarks {
                targets.entry(bookmark.clone()).or_insert(paragraph.id);
            }
        }

        let mut used = std::collections::HashSet::new();
        let mut next_suffix = HashMap::new();
        let mut exact = Vec::new();
        for paragraph in paragraphs {
            if ibis_doc_model::flow_command::heading_level(&doc.styles, paragraph).is_none() {
                continue;
            }
            let heading = paragraph.text();
            let heading = heading.trim();
            let slug: String = heading.chars()
                .flat_map(char::to_lowercase)
                .filter_map(|ch| match ch {
                    ' ' | '\t' => Some('-'),
                    '-' | '_' => Some(ch),
                    ch if ch.is_alphanumeric() => Some(ch),
                    _ => None,
                })
                .collect();
            exact.push((heading.to_owned(), paragraph.id));
            if slug.is_empty() {
                continue;
            }
            let mut candidate = slug.clone();
            let suffix = next_suffix.entry(slug.clone()).or_insert(1);
            while !used.insert(candidate.clone()) {
                candidate = format!("{slug}-{suffix}");
                *suffix += 1;
            }
            targets.entry(candidate).or_insert(paragraph.id);
        }
        for (heading, id) in exact {
            targets.entry(heading).or_insert(id);
        }
        Self(targets)
    }

    pub fn resolve(&self, fragment: &str) -> Option<u32> {
        let fragment = percent_encoding::percent_decode_str(fragment).decode_utf8().ok()?;
        if fragment.is_empty() {
            return None;
        }
        self.0.get(fragment.as_ref()).copied()
    }
}

/// Read a Markdown document into a [`Presentation`] whose `flow` is the rich [`FlowDocument`].
pub fn read_markdown(data: &[u8]) -> Result<Presentation, Error> {
    Ok(open_markdown(data.to_vec())?.presentation)
}

/// Open a Markdown file as every way of opening one does: a Marp deck (`marp::is_marp`, GitHub #404) as a presentation, any other as a document
/// ([`open_markdown_with_base_dir`]). Its pictures are read from `base_dir`.
pub fn open_markdown_file(data: Vec<u8>, base_dir: Option<&std::path::Path>) -> Result<Opened, Error> {
    if crate::marp::is_marp(&data) {
        return crate::marp::open(&data, base_dir);
    }
    open_markdown_with_base_dir(data, base_dir)
}

/// Open a Markdown document with a `.docx`-backed [`crate::Source`] so it can be edited and saved
/// either back to `.md` or directly to `.docx` (preserving native charts, math, tables, footnotes, comments, and page setup).
pub fn open_markdown(data: Vec<u8>) -> Result<Opened, Error> {
    open_markdown_with_base_dir(data, None)
}

/// Open a Markdown document resolving relative image paths against `base_dir` (when provided).
pub fn open_markdown_with_base_dir(data: Vec<u8>, base_dir: Option<&std::path::Path>) -> Result<Opened, Error> {
    open_markdown_with_design_system_dirs(data, base_dir, None)
}

/// Open a Markdown document resolving relative image paths and project design systems against `base_dir`,
/// and system design systems against `system_design_systems_dir` (defaulting to `<app-data>/ibisOffice/DesignSystems`).
pub fn open_markdown_with_design_system_dirs(
    data: Vec<u8>,
    base_dir: Option<&std::path::Path>,
    system_design_systems_dir: Option<&std::path::Path>,
) -> Result<Opened, Error> {
    open_markdown_flow(data, base_dir, system_design_systems_dir, MarkdownTarget::Document)
}

fn extract_simple_frontmatter_str(raw_text: &str, key: &str) -> Option<String> {
    let trimmed = raw_text.trim_start_matches(['\u{feff}', '\n', '\r']);
    let (fm, _) = roundtrip::frontmatter(trimmed)?;
    let prefix = format!("{key}:");
    for line in fm.lines() {
        if let Some(rest) = line.trim().strip_prefix(&prefix) {
            let val = rest.trim().trim_matches('"').trim_matches('\'').trim();
            if !val.is_empty() {
                return Some(val.to_owned());
            }
        }
    }
    None
}

fn preprocess_extended_markdown(
    raw_text: &str,
    base_dir: Option<&std::path::Path>,
) -> Option<String> {
    let mut owned: Option<String> = sorane_mark_bridge::preprocess_publication_edition(raw_text, base_dir)
        .or_else(|| tech_slides::prepare_markdown_for_handout_docx(raw_text));

    // Pass A: OSS dialects (Docusaurus/VitePress/Zenn), <kbd>, and :::answer/:::instructor-only manual_profile
    {
        let cur = owned.as_deref().unwrap_or(raw_text);
        let has_oss_or_manual = cur.contains("<kbd>")
            || cur.contains(":::info")
            || cur.contains(":::tip")
            || cur.contains(":::warning")
            || cur.contains(":::danger")
            || cur.contains(":::caution")
            || cur.contains(":::message")
            || cur.contains(":::answer")
            || cur.contains(":::instructor-only")
            || cur
                .lines()
                .any(|l| {
                    let lt = l.trim();
                    lt == ":::note" || lt.starts_with(":::note ")
                });
        if has_oss_or_manual {
            let profile = extract_simple_frontmatter_str(cur, "manual_profile");
            let res = oss_manual::normalize_markdown_dialects(cur, profile.as_deref());
            if res.containers_converted > 0
                || res.keycaps_converted > 0
                || res.training_blocks_processed > 0
            {
                owned = Some(res.markdown);
            }
        }
    }

    // Pass A2: Security engineering blocks (:::finding, :::finding-summary, :::ioc, :::timeline, :::internal-only, :::redacted)
    {
        let cur = owned.as_deref().unwrap_or(raw_text);
        let audience = extract_simple_frontmatter_str(cur, "audience");
        if let Some(sec_md) =
            security_blocks::preprocess_security_markdown_with_audience(cur, audience.as_deref())
        {
            owned = Some(sec_md);
        }
    }

    // Pass B: Academic BibTeX (inline ```bibtex or frontmatter bibliography:) + Quarto cross-references
    {
        let cur = owned.as_deref().unwrap_or(raw_text);
        let bib_rel = extract_simple_frontmatter_str(cur, "bibliography");
        let ext_bib = bib_rel.as_deref().and_then(|rel| {
            let p = std::path::Path::new(rel);
            if p.components()
                .any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::RootDir))
            {
                return None;
            }
            base_dir.and_then(|dir| std::fs::read_to_string(dir.join(p)).ok())
        });
        let has_academic = ext_bib.is_some()
            || cur.contains("```bibtex")
            || cur.contains("```bib\n")
            || cur.contains("```bib\r")
            || cur.contains("{#fig:")
            || cur.contains("{#tbl:")
            || cur.contains("{#eq:")
            || cur.contains("{#sec:");
        if has_academic {
            let res = academic::process_academic_markdown(cur, ext_bib.as_deref(), None);
            if res.citations_resolved > 0
                || res.crossrefs_resolved > 0
                || res.bib_entries_loaded > 0
                || res.markdown != cur
            {
                owned = Some(res.markdown);
            }
        }
    }

    // Pass C: Reproducible SQL data blocks (only when base_dir is available)
    if let Some(dir) = base_dir {
        let cur = owned.as_deref().unwrap_or(raw_text);
        if (cur.contains("```sql ") || cur.contains("```data-query")) && cur.contains("source=") {
            let preloaded = std::collections::BTreeMap::new();
            let res = reproducible::render_reproducible_markdown(cur, Some(dir), &preloaded);
            if res.queries_executed > 0 {
                owned = Some(res.markdown);
            }
        }
    }

    owned
}

fn open_markdown_flow(
    data: Vec<u8>,
    base_dir: Option<&std::path::Path>,
    system_design_systems_dir: Option<&std::path::Path>,
    target: MarkdownTarget,
) -> Result<Opened, Error> {
    let raw_text = std::str::from_utf8(&data).map_err(|_| Error::new("Markdown ファイルが UTF-8 ではありません"))?;
    let raw_text = raw_text.strip_prefix('\u{feff}').unwrap_or(raw_text);
    let preprocessed_buf = preprocess_extended_markdown(raw_text, base_dir);
    let text = preprocessed_buf.as_deref().unwrap_or(raw_text);

    let base_docx_bytes = roundtrip::document_frontmatter(text.trim_start_matches(['\n', '\r']))
        .filter(|frame| !frame.damaged)
        .and_then(|frame| extract_design_system_name(frame.metadata))
        .and_then(|ds_name| crate::design_system::load(&ds_name, base_dir, system_design_systems_dir).ok())
        .and_then(|ds| ds.base_docx)
        .and_then(|path| std::fs::read(path).ok());
    let base_bytes = match base_docx_bytes {
        Some(bytes) => bytes,
        None => crate::blank::blank_markdown_file()?,
    };
    let mut opened = crate::save::open(base_bytes)?;
    let baseline_pres = opened.presentation.clone();
    let mut doc = (**opened
        .presentation
        .flow
        .as_ref()
        .ok_or_else(|| Error::new("白紙文書を開けません"))?)
    .clone();

    let mut media_list: Vec<Media> = opened.presentation.media.clone();
    let (source_map, ds_theme) = parse_markdown_into(
        text,
        &mut doc,
        &mut media_list,
        Some(&opened.source),
        Some(&baseline_pres),
        base_dir,
        system_design_systems_dir,
        target,
    )?;

    let page_size = doc.page.size;
    let document = Arc::new(doc);
    opened.presentation.media = media_list;
    opened.presentation.slide_size = page_size;
    if let Some(theme) = ds_theme {
        opened.presentation.theme_colors = theme.theme_colors;
        opened.presentation.theme_fonts = Some(theme.theme_fonts);
    }
    if let Some(slide) = opened.presentation.slides.first_mut() {
        if let Some(shape) = slide.shapes.first_mut() {
            shape.frame = EmuRect::new(0, 0, page_size.width, page_size.height);
            shape.kind = ShapeKind::Page {
                document: document.clone(),
                index: 0,
            };
        }
    }
    opened.presentation.flow = Some(document.clone());
    opened.source.mark_generated_from_markdown();
    opened.source.set_original_markdown(text.to_owned(), source_map, document);
    Ok(opened)
}

/// Re-parse a full Markdown document (including optional YAML frontmatter) into a fresh
/// [`FlowDocument`], preserving the caller's `view_mode` and `interaction_mode` and appending any
/// newly decoded inline/Mermaid/local images to `media`.
pub fn reparse_markdown_document(
    text: &str,
    current_doc: &FlowDocument,
    media: &mut Vec<Media>,
    source: Option<&crate::Source>,
    baseline_pres: Option<&Presentation>,
    base_dir: Option<&std::path::Path>,
) -> Result<FlowDocument, Error> {
    reparse_markdown_document_with_source_map(
        text,
        current_doc,
        media,
        source,
        baseline_pres,
        base_dir,
    )
    .map(|(doc, _)| doc)
}

/// Like [`reparse_markdown_document`], also returning the block-level [`MarkdownSourceMap`]
/// mapping each top-level `FlowDocument::body` block back to its line/byte span in `text`.
pub fn reparse_markdown_document_with_source_map(
    text: &str,
    current_doc: &FlowDocument,
    media: &mut Vec<Media>,
    source: Option<&crate::Source>,
    baseline_pres: Option<&Presentation>,
    base_dir: Option<&std::path::Path>,
) -> Result<(FlowDocument, MarkdownSourceMap), Error> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let preprocessed_buf = preprocess_extended_markdown(text, base_dir);
    let text = preprocessed_buf.as_deref().unwrap_or(text);
    let opened = crate::save::open(crate::blank::blank_file(crate::Kind::Document)?)?;
    let fallback_baseline = opened.presentation;
    let mut doc = (**fallback_baseline
        .flow
        .as_ref()
        .ok_or_else(|| Error::new("白紙文書を開けません"))?)
    .clone();
    doc.view_mode = current_doc.view_mode;
    doc.interaction_mode = current_doc.interaction_mode;

    let (source_map, _) = parse_markdown_into(
        text,
        &mut doc,
        media,
        source.or(Some(&opened.source)),
        baseline_pres.or(Some(&fallback_baseline)),
        base_dir,
        None,
        MarkdownTarget::Document,
    )?;
    Ok((doc, source_map))
}

/// Parse a Markdown text fragment into [`Block`]s using `doc`'s styles/numbering (e.g. for clipboard paste).
pub fn parse_markdown_fragment_blocks(
    text: &str,
    doc: &mut FlowDocument,
    media: &mut Vec<Media>,
) -> Result<Vec<Block>, Error> {
    let mut ctx = ParseContext {
        target: MarkdownTarget::Document,
        section_default_direction: doc.page.direction,
        page: doc.page,
        pending_plantuml: HashMap::new(),
        next_id: doc.new_id().max(10),
        next_shape_id: doc.new_shape_id().max(10),
        next_media_id: media.iter().map(|m| m.id.0).max().unwrap_or(0) + 1,
        next_comment_id: doc.comments.iter().map(|c| c.id).max().unwrap_or(0) + 1,
        styles: (*doc.styles).clone(),
        bullet_num_id: None,
        ordered_num_id: None,
        markdown_links: HashMap::new(),
        callout_definitions: serde_json::Value::Null,
        reference_images: HashMap::new(),
        footnote_ids: HashMap::new(),
        footnote_order: Vec::new(),
        next_footnote_id: 1,
        defined_footnote_labels: None,
        comments: Vec::new(),
        policy_titles: None,
        gov_cabinet: false,
        indent_paragraphs: None,
        hanging_indent: None,
        cover: false,
        doc_date: None,
        has_explicit_footer: false,
        media,
        source: None,
        baseline_pres: None,
        base_dir: None,
        sorane_mark_theme: None,
    };
    let mut footnote_defs: HashMap<String, String> = HashMap::new();
    let text = collect_markdown_links(text, &mut ctx);
    let mut blocks = parse_blocks(&text, &mut ctx, &mut footnote_defs)?;
    doc.styles = Arc::new(ctx.styles);
    resolve_myst_references(&mut blocks, &HashMap::new());
    resolve_all_blocks(&mut blocks, &doc.styles);
    Ok(blocks)
}

/// Export a slice of [`Block`]s (such as a selection) to Markdown without YAML frontmatter.
pub fn export_blocks_to_markdown(
    blocks: &[Block],
    doc: &FlowDocument,
    media: &[Media],
) -> String {
    let mut out = String::new();
    let comments_by_id: HashMap<u32, &Comment> = doc.comments.iter().map(|c| (c.id, c)).collect();
    let mut prev_was_list = false;
    for (index, block) in blocks.iter().enumerate() {
        let is_list = is_markdown_list_item(block)
            && !matches!(block, Block::Paragraph(p) if markdown_quote_style(p.style.as_deref()).is_some());
        if prev_was_list && !is_list && !starts_tight_item_quote(block) && !starts_tight_list_continuation(block) && !starts_item_table(block) && !out.ends_with("\n\n") {
            out.push('\n');
        }
        serialize_block(block, doc, media, &comments_by_id, &mut out, &mut Vec::new());
        finish_markdown_quote(block, blocks.get(index + 1), &mut out);
        prev_was_list = is_list;
    }
    out.trim_end().to_string()
}

/// Convert Markdown bytes directly into a `.docx` file's bytes.
pub fn import_markdown_to_docx_bytes(data: &[u8]) -> Result<Vec<u8>, Error> {
    let opened = open_markdown(data.to_vec())?;
    opened
        .source
        .save(&opened.presentation, SaveOptions::default())
}

/// Convert Markdown bytes directly into a `.pptx` presentation's bytes.
pub fn import_markdown_to_pptx_bytes(data: &[u8]) -> Result<Vec<u8>, Error> {
    let opened = open_markdown_presentation(data.to_vec())?;
    opened
        .source
        .save(&opened.presentation, SaveOptions::default())
}

/// Convert Markdown bytes (GFM tables) directly into an `.xlsx` workbook's bytes.
pub fn import_markdown_to_xlsx_bytes(data: &[u8]) -> Result<Vec<u8>, Error> {
    let opened = open_markdown_workbook(data.to_vec())?;
    opened
        .source
        .save(&opened.presentation, SaveOptions::default())
}

/// Open a Markdown document's GFM tables as an Excel workbook (`.xlsx` model).
pub fn open_markdown_workbook(data: Vec<u8>) -> Result<Opened, Error> {
    open_markdown_workbook_with_design_system_dirs(data, None, None)
}

/// Open a Markdown document's GFM tables as an Excel workbook, resolving optional
/// `design_system`, `DocumentMeta`, and `sensitivity` metadata from YAML frontmatter.
pub fn open_markdown_workbook_with_design_system_dirs(
    data: Vec<u8>,
    base_dir: Option<&std::path::Path>,
    system_design_systems_dir: Option<&std::path::Path>,
) -> Result<Opened, Error> {
    use ibis_doc_model::sheet_ops::valid_sheet_name;

    let text = std::str::from_utf8(&data).map_err(|_| Error::new("Markdown ファイルが UTF-8 ではありません"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (frontmatter, text) = match roundtrip::frontmatter(text.trim_start()) {
        Some((fm, body)) => (Some(fm), body.trim_start_matches(['\r', '\n'])),
        None => (None, text),
    };

    // Resolve optional design_system theme, DocumentMeta, and SensitivityLabel from frontmatter
    let ds_name = frontmatter.and_then(extract_design_system_name);
    let ds_theme = match ds_name.as_deref() {
        Some(name) => match crate::design_system::load(name, base_dir, system_design_systems_dir) {
            Ok(ds) => Some(ds.theme()?),
            Err(_) if slide_layout::is_builtin_theme_name(name) => {
                Some(slide_layout::builtin_design_system_theme(name))
            }
            Err(err) => return Err(err),
        },
        None => None,
    };
    let doc_meta = frontmatter.and_then(|fm| {
        document_template::parse_presentation_meta(fm, ds_name.as_deref())
    });
    let mut fm_class = frontmatter
        .map(crate::sensitivity::parse_frontmatter_classification)
        .unwrap_or_default();
    if let Some(ref mut label) = fm_class.label {
        let taxonomy = crate::sensitivity::ClassificationTaxonomy::resolve_for_dir(
            base_dir,
            label.profile.as_deref(),
        );
        label.resolve_with_taxonomy(&taxonomy);
    }

    let date1904 = text.lines().next().is_some_and(|line| line == XLSX_1904_MARKER);
    let (defined_names, text) = parse_markdown_defined_names(text)?;
    let sections = markdown_workbook_sections(text)?;
    let sheet_states: Vec<_> = sections.iter().enumerate().filter_map(|(index, (marker, _))| {
        marker.as_ref().and_then(|marker| marker.state).map(|state| (index, state))
    }).collect();
    let active_tab = sections.iter().position(|(marker, _)| {
        marker.as_ref().is_none_or(|marker| marker.state.is_none())
    }).ok_or_else(|| Error::new("少なくとも1枚の表示シートが必要です"))?;
    let blank = if date1904 {
        crate::csv::blank_workbook_with_1904_dates()?
    } else {
        crate::blank::blank_file(crate::Kind::Workbook)?
    };
    let mut opened = crate::save::open(blank)?;
    let presentation = &mut opened.presentation;
    if let Some(ref theme) = ds_theme {
        presentation.theme_colors = theme.theme_colors.clone();
        presentation.theme_fonts = Some(theme.theme_fonts.clone());
    }
    if let Some(ref label) = fm_class.label {
        label.apply_to_doc_properties(&mut presentation.properties);
    }
    let template = presentation.slides.first().and_then(ibis_doc_model::sheet_calc::sheet_of_slide)
        .ok_or_else(|| Error::new("白紙のシートが見つかりません"))?.clone();

    for (index, (marker, markdown)) in sections.into_iter().enumerate() {
        let parsed = open_markdown(markdown.as_bytes().to_vec())?;
        let flow = parsed.presentation.flow.as_ref().ok_or_else(|| Error::new("Markdown のパースに失敗しました"))?;
        let mut content = (*template).clone();
        if content.styles.len() < 2 {
            let base = content.styles.first().cloned().unwrap_or_default();
            if content.styles.is_empty() {
                content.styles.push(base.clone());
            }
            content.styles.push(ibis_doc_model::CellStyle { bold: true, ..base });
        }
        document_template::apply_workbook_sheet_theme(
            &mut content,
            ds_theme.as_ref(),
            doc_meta.as_ref(),
            fm_class.label.as_ref(),
        );
        let origin = match marker.as_ref().and_then(|marker| marker.origin.as_deref()) {
            Some(origin) => ibis_doc_model::ai_sheet::parse_cell_ref(origin)
                .ok_or_else(|| Error::new(format!("xlsx-sheet の開始セルが不正です: {origin}")))?,
            None => (0, 0),
        };
        content.cells = markdown_workbook_cells(flow, marker.is_some(), &mut content, date1904, origin)?.into();
        let name = if let Some(MarkdownSheetMarker { name, validations, hidden_rows, hidden_columns, .. }) = marker {
            content.validations = validations;
            apply_markdown_hidden_axis(&hidden_rows, &mut content.rows, &mut content.hidden_rows, content.default_row);
            apply_markdown_hidden_axis(&hidden_columns, &mut content.columns, &mut content.hidden_columns, content.default_column);
            if !valid_sheet_name(presentation, &name, (index == 0).then_some(0)) {
                return Err(Error::new(format!("無効または重複したシート名です: {name}")));
            }
            Some(name)
        } else {
            None
        };
        crate::workbook_assembly::install_sheet(presentation, index, name, content)?;
    }
    let workbook = Arc::make_mut(presentation.workbook.as_mut().unwrap());
    let preserve_name_formulas = !defined_names.is_empty();
    if preserve_name_formulas {
        workbook.names = resolve_markdown_defined_names(defined_names, workbook)?;
    }
    workbook.active_tab = active_tab;
    ibis_doc_model::sheet_command::sync_sheet_book_context(presentation);
    let _ = ibis_doc_model::calculate_missing_values(presentation);
    if sheet_states.is_empty() && !preserve_name_formulas {
        return Ok(opened);
    }
    let settings = crate::save::WorkbookImportSettings { sheet_states: &sheet_states, preserve_name_formulas };
    let bytes = opened.source.save_with_workbook_import_settings(&opened.presentation, SaveOptions::default(), settings)?;
    crate::save::open(bytes)
}

const XLSX_1904_MARKER: &str = "<!-- xlsx-date-system:1904 -->";
const XLSX_SHEET_MARKER: &str = "<!-- xlsx-sheet ";
const IBIS_SHEET_MARKER: &str = "<!-- ibis-sheet:";

const XLSX_DEFINED_NAMES_MARKER: &str = "<!-- xlsx-defined-names ";

struct MarkdownDefinedName {
    name: ibis_doc_model::DefinedName,
    scope: Option<String>,
}

fn parse_markdown_defined_names(text: &str) -> Result<(Vec<MarkdownDefinedName>, &str), Error> {
    let header = match text.split_once('\n') {
        Some((line, rest)) if line.trim_end_matches('\r') == XLSX_1904_MARKER => rest,
        _ => text,
    };
    let header = header.trim_start_matches(['\n', '\r']);
    let Some(line) = header.lines().next() else { return Ok((Vec::new(), text)) };
    let Some(encoded) = line.trim_end().strip_prefix(XLSX_DEFINED_NAMES_MARKER) else {
        return Ok((Vec::new(), text));
    };
    let malformed = || Error::new("xlsx-defined-names の指定が不正です");
    let value: serde_json::Value = serde_json::from_str(encoded.strip_suffix(" -->").ok_or_else(malformed)?)
        .map_err(|_| malformed())?;
    let names = value.as_array().ok_or_else(malformed)?.iter()
        .map(|value| parse_markdown_defined_name(value).ok_or_else(malformed))
        .collect::<Result<Vec<_>, _>>()?;
    let (_, body) = header.split_once('\n').unwrap_or((header, ""));
    Ok((names, body))
}

fn parse_markdown_defined_name(value: &serde_json::Value) -> Option<MarkdownDefinedName> {
    if value.as_object()?.keys().any(|key| !matches!(key.as_str(), "name" | "formula" | "sheet" | "hidden")) {
        return None;
    }
    let name = value["name"].as_str()?;
    let first = name.chars().next()?;
    if !(first.is_alphabetic() || matches!(first, '_' | '\\'))
        || name.chars().count() > 255
        || ibis_calc::formula::parser::parse_cell(name).is_some()
        || matches!(name.to_ascii_uppercase().as_str(), "TRUE" | "FALSE" | "R" | "C")
        || !name.chars().all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '.' | '\\' | '?'))
    {
        return None;
    }
    let formula = value["formula"].as_str()?;
    if formula.starts_with('=') || !is_xml_text(formula) {
        return None;
    }
    let scope = match value.get("sheet") {
        None => None,
        Some(scope) => Some(scope.as_str()?.to_owned()),
    };
    let hidden = match value.get("hidden") {
        None => false,
        Some(hidden) => hidden.as_bool()?,
    };
    Some(MarkdownDefinedName {
        name: ibis_doc_model::DefinedName { name: name.to_owned(), sheet: None, formula: formula.to_owned(), hidden },
        scope,
    })
}

fn resolve_markdown_defined_names(
    names: Vec<MarkdownDefinedName>,
    workbook: &ibis_doc_model::Workbook,
) -> Result<Vec<ibis_doc_model::DefinedName>, Error> {
    let mut existing = std::collections::HashSet::new();
    names.into_iter().map(|entry| {
        let mut name = entry.name;
        if let Some(scope) = entry.scope {
            name.sheet = Some(workbook.sheet_index(&scope)
                .ok_or_else(|| Error::new(format!("定義名のシートが見つかりません: {scope}")))?);
        }
        if !existing.insert((name.name.to_lowercase(), name.sheet)) {
            return Err(Error::new(format!("定義名が重複しています: {}", name.name)));
        }
        Ok(name)
    }).collect()
}

fn workbook_markdown_names(
    p: &Presentation,
    workbook: &ibis_doc_model::Workbook,
    options: WorkbookMarkdownOptions,
) -> Result<Vec<serde_json::Value>, Error> {
    let mut names = Vec::new();
    for name in &workbook.names {
        let mut entry = serde_json::json!({"name": name.name, "formula": name.formula, "hidden": name.hidden});
        if let Some(index) = name.sheet {
            let Some(sheet) = workbook.sheets.get(index) else { continue };
            if workbook_markdown_sheet(p, sheet, options.include_hidden_sheets).is_none() {
                continue;
            }
            entry["sheet"] = serde_json::json!(sheet.name);
        }
        if parse_markdown_defined_name(&entry).is_none() {
            return Err(Error::new(format!("定義名を Markdown に変換できません: {}", name.name)));
        }
        names.push(entry);
    }
    Ok(names)
}

fn is_xml_text(value: &str) -> bool {
    !value.chars().any(|ch| {
        matches!(ch, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}')
    })
}

struct MarkdownSheetMarker {
    name: String,
    origin: Option<String>,
    state: Option<ibis_doc_model::SheetState>,
    validations: Vec<ibis_doc_model::Validation>,
    hidden_rows: Vec<(u32, u32)>,
    hidden_columns: Vec<(u32, u32)>,
}

fn parse_markdown_sheet_marker(encoded: &str) -> Option<MarkdownSheetMarker> {
    let value: serde_json::Value = serde_json::from_str(encoded).ok()?;
    if let Some(name) = value.as_str() {
        return Some(MarkdownSheetMarker {
            name: name.to_owned(), origin: None, state: None, validations: Vec::new(),
            hidden_rows: Vec::new(), hidden_columns: Vec::new(),
        });
    }
    let object = value.as_object()?;
    if object.keys().any(|key| !matches!(key.as_str(), "name" | "origin" | "state" | "validations" | "hiddenRows" | "hiddenColumns")) {
        return None;
    }
    let name = object.get("name")?.as_str()?.to_owned();
    let origin = match object.get("origin") {
        Some(value) => Some(value.as_str()?.to_owned()),
        None => None,
    };
    let state = match object.get("state").map(serde_json::Value::as_str) {
        None | Some(Some("visible")) => None,
        Some(Some("hidden")) => Some(ibis_doc_model::SheetState::Hidden),
        Some(Some("veryHidden")) => Some(ibis_doc_model::SheetState::VeryHidden),
        _ => return None,
    };
    let validations = match object.get("validations") {
        Some(value) => value.as_array()?.iter().map(parse_markdown_validation).collect::<Option<_>>()?,
        None => Vec::new(),
    };
    let hidden_rows = parse_markdown_hidden_axis(object.get("hiddenRows"), |label| {
        label.parse::<u32>().ok()?.checked_sub(1).filter(|&row| row <= ibis_calc::formula::MAX_ROW)
    })?;
    let hidden_columns = parse_markdown_hidden_axis(object.get("hiddenColumns"), |label| {
        (label.len() <= 3).then(|| ibis_calc::formula::parser::column_index(label)).flatten()
    })?;
    Some(MarkdownSheetMarker { name, origin, state, validations, hidden_rows, hidden_columns })
}

fn parse_markdown_hidden_axis(
    value: Option<&serde_json::Value>,
    index: impl Fn(&str) -> Option<u32>,
) -> Option<Vec<(u32, u32)>> {
    let Some(value) = value else { return Some(Vec::new()) };
    let mut ranges = Vec::new();
    for range in value.as_array()? {
        let (first, last) = range.as_str()?.split_once(':')?;
        let (first, last) = (index(first)?, index(last)?);
        if first > last || ranges.last().is_some_and(|&(_, previous_last)| previous_last >= first) {
            return None;
        }
        ranges.push((first, last));
    }
    Some(ranges)
}

fn apply_markdown_hidden_axis(
    ranges: &[(u32, u32)],
    sizes: &mut Vec<ibis_doc_model::Emu>,
    hidden: &mut std::collections::BTreeMap<u32, ibis_doc_model::Emu>,
    default_size: ibis_doc_model::Emu,
) {
    let Some(&(_, last)) = ranges.last() else { return };
    sizes.resize(sizes.len().max(last as usize + 1), default_size);
    for &(first, last) in ranges {
        for index in first..=last {
            let size = &mut sizes[index as usize];
            hidden.insert(index, *size);
            *size = 0;
        }
    }
}

fn parse_markdown_validation(value: &serde_json::Value) -> Option<ibis_doc_model::Validation> {
    let ranges = value["ranges"].as_array()?.iter().map(|range| {
        ibis_doc_model::ai_sheet::parse_cell_range(range.as_str()?)
    }).collect::<Option<Vec<_>>>()?;
    let kind = value["type"].as_str()?;
    let operator = value["operator"].as_str()?;
    if ranges.is_empty()
        || !matches!(kind, "none" | "whole" | "decimal" | "list" | "date" | "time" | "textLength" | "custom")
        || !matches!(operator, "between" | "notBetween" | "equal" | "notEqual" | "lessThan" | "lessThanOrEqual" | "greaterThan" | "greaterThanOrEqual")
    {
        return None;
    }
    let rule = ibis_doc_model::Validation {
        ranges,
        kind: kind.to_owned(),
        operator: operator.to_owned(),
        formula1: serde_json::from_value(value["formula1"].clone()).ok()?,
        formula2: serde_json::from_value(value["formula2"].clone()).ok()?,
        allow_blank: value["allowBlank"].as_bool()?,
        dropdown: value["dropdown"].as_bool()?,
        prompt: serde_json::from_value(value["prompt"].clone()).ok()?,
        error: serde_json::from_value(value["error"].clone()).ok()?,
    };
    let text = rule.formula1.iter().chain(&rule.formula2)
        .chain(rule.prompt.iter().flat_map(|(title, message)| [title, message]))
        .chain(rule.error.iter().flat_map(|(_, title, message)| [title, message]));
    if rule.error.as_ref().is_some_and(|(style, _, _)| !matches!(style.as_str(), "stop" | "warning" | "information"))
        || text.into_iter().any(|value| !is_xml_text(value))
    {
        return None;
    }
    Some(rule)
}

fn validation_range_label(range: &ibis_doc_model::CellRange) -> String {
    use ibis_calc::formula::{MAX_COLUMN, MAX_ROW};
    use ibis_doc_model::cell_name;

    let first = cell_name(range.first_column, range.first_row);
    let last = cell_name(range.last_column.min(MAX_COLUMN), range.last_row.min(MAX_ROW));
    if first == last { first } else { format!("{first}:{last}") }
}

fn markdown_validation(rule: &ibis_doc_model::Validation) -> serde_json::Value {
    serde_json::json!({
        "ranges": rule.ranges.iter().map(validation_range_label).collect::<Vec<_>>(),
        "type": rule.kind,
        "operator": rule.operator,
        "formula1": rule.formula1,
        "formula2": rule.formula2,
        "allowBlank": rule.allow_blank,
        "dropdown": rule.dropdown,
        "prompt": rule.prompt,
        "error": rule.error,
    })
}

fn parse_ibis_sheet_marker(trimmed: &str) -> Option<MarkdownSheetMarker> {
    let encoded = trimmed.strip_prefix(IBIS_SHEET_MARKER)?.strip_suffix("-->")?.trim();
    if encoded.is_empty() {
        return None;
    }
    if let Some(marker) = parse_markdown_sheet_marker(encoded) {
        return Some(marker);
    }
    Some(MarkdownSheetMarker {
        name: encoded.to_owned(),
        origin: None,
        state: None,
        validations: Vec::new(),
        hidden_rows: Vec::new(),
        hidden_columns: Vec::new(),
    })
}

fn markdown_workbook_sections(text: &str) -> Result<Vec<(Option<MarkdownSheetMarker>, &str)>, Error> {
    let mut sections = Vec::new();
    let mut current = None;
    let mut fence = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_end();
        let fenced = is_fenced_line(trimmed, &mut fence);
        if !fenced && trimmed.starts_with(XLSX_DEFINED_NAMES_MARKER) {
            return Err(Error::new("xlsx-defined-names はブックの先頭に1回だけ指定できます"));
        }
        if !fenced {
            let parsed_marker = if let Some(encoded) = trimmed.strip_prefix(XLSX_SHEET_MARKER) {
                Some(encoded.strip_suffix(" -->").and_then(parse_markdown_sheet_marker)
                    .ok_or_else(|| Error::new("xlsx-sheet の指定が不正です"))?)
            } else if trimmed.starts_with(IBIS_SHEET_MARKER) {
                Some(parse_ibis_sheet_marker(trimmed)
                    .ok_or_else(|| Error::new("ibis-sheet の指定が不正です"))?)
            } else {
                None
            };
            if let Some(marker) = parsed_marker
                && let Some((previous, start)) = current.replace((marker, offset + line.len()))
            {
                sections.push((Some(previous), &text[start..offset]));
            }
        }
        offset += line.len();
    }
    if let Some((name, start)) = current {
        sections.push((Some(name), &text[start..]));
    } else {
        sections.push((None, text));
    }
    Ok(sections)
}

const XLSX_TEXT_CELL_MARKER: &str = "<!-- xlsx-text -->";

const XLSX_FORMULA_CELL_MARKER: &str = "<!-- xlsx-formula:";
const XLSX_FORMAT_CELL_MARKER: &str = "<!-- xlsx-format:";
const XLSX_NUMBER_CELL_MARKER: &str = "<!-- xlsx-number:";
const XLSX_CELL_MARKER_END: &str = " -->";

fn push_xlsx_string_marker(out: &mut String, marker: &str, value: &str) {
    push_xlsx_json_marker(out, marker, &serde_json::Value::from(value));
}

fn push_xlsx_json_marker(out: &mut String, marker: &str, value: &serde_json::Value) {
    let encoded = value.to_string();
    out.push(' ');
    out.push_str(marker);
    out.push_str(&encoded.replace('|', r"\u007c").replace('<', r"\u003c").replace('>', r"\u003e").replace("--", r"-\u002d"));
    out.push_str(XLSX_CELL_MARKER_END);
}

fn numeric_cell_marker(text: &str) -> Option<(&str, &str)> {
    text.strip_suffix(XLSX_CELL_MARKER_END)?.rsplit_once(XLSX_NUMBER_CELL_MARKER)
}

fn infer_markdown_cell_value(text: &str) -> ibis_doc_model::CellValue {
    use ibis_doc_model::CellValue;
    if let Ok(number) = text.replace(',', "").parse::<f64>() {
        CellValue::Number(number)
    } else if text.eq_ignore_ascii_case("true") {
        CellValue::Bool(true)
    } else if text.eq_ignore_ascii_case("false") {
        CellValue::Bool(false)
    } else {
        CellValue::Text(text.to_owned())
    }
}

fn markdown_workbook_cells(
    flow: &FlowDocument,
    named: bool,
    sheet: &mut ibis_doc_model::Sheet,
    date1904: bool,
    (origin_row, origin_column): (u32, u32),
) -> Result<Vec<ibis_doc_model::SheetCell>, Error> {
    use ibis_doc_model::{CellError, CellKind, CellRange, CellValue, SheetCell};

    let styles = &mut sheet.styles;

    let mut cells: Vec<SheetCell> = Vec::new();
    let mut formats = std::collections::HashMap::new();
    let mut cur_row: u32 = 0;
    let mut pending_heading: Option<String> = None;
    let mut table_count = 0usize;

    for block in &flow.body {
        match block {
            Block::Paragraph(p) => {
                if !named && p.style.as_deref().is_some_and(|s| s.starts_with("Heading")) {
                    let t = flow_paragraph_plain_text(p);
                    if !t.trim().is_empty() {
                        pending_heading = Some(t.trim().to_string());
                    }
                }
            }
            Block::Table(tbl) => {
                if table_count > 0 {
                    cur_row += 1; // blank separator row between tables
                }
                if let Some(h) = pending_heading.take() {
                    if table_count > 0 || tbl.rows.len() > 1 {
                        let val = CellValue::Text(h.clone());
                        cells.push(SheetCell {
                            row: cur_row,
                            column: 0,
                            kind: CellKind::of(&val),
                            value: val,
                            text: h,
                            style: 1,
                            formula: None,
                            phonetic: None,
                            runs: None,
                        });
                        cur_row += 1;
                    }
                }
                for (ri, row) in tbl.rows.iter().enumerate() {
                    for (ci, cell) in row.cells.iter().enumerate() {
                        let txt: String = cell
                            .blocks
                            .iter()
                            .filter_map(|b| match b {
                                Block::Paragraph(p) => Some(flow_paragraph_plain_text(p)),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                            .join(" ");
                        let mut trimmed = txt.trim();
                        let mut formula = None;
                        let mut spill_end = None;
                        let mut fixed_end = None;
                        if named && !trimmed.ends_with(XLSX_TEXT_CELL_MARKER)
                            && let Some((display, encoded)) = trimmed.strip_suffix(XLSX_CELL_MARKER_END)
                            .and_then(|text| text.rsplit_once(XLSX_FORMULA_CELL_MARKER))
                            .filter(|(_, encoded)| !encoded.contains(XLSX_CELL_MARKER_END))
                        {
                            let invalid = || Error::new("xlsx-formula の数式または配列範囲が不正です");
                            let value: serde_json::Value = serde_json::from_str(encoded.trim()).map_err(|_| invalid())?;
                            let expression = if let Some(object) = value.as_object().filter(|object| object.len() == 2) {
                                let end = |key| object.get(key).and_then(serde_json::Value::as_str)
                                    .and_then(ibis_doc_model::ai_sheet::parse_cell_ref);
                                spill_end = end("spill");
                                fixed_end = end("fixedArray");
                                if spill_end.is_none() && fixed_end.is_none() {
                                    return Err(invalid());
                                }
                                object.get("formula").and_then(serde_json::Value::as_str)
                            } else {
                                value.as_str()
                            };
                            formula = Some(expression.and_then(|text| text.strip_prefix('='))
                                .filter(|text| !text.trim().is_empty()).ok_or_else(invalid)?.to_owned());
                            trimmed = display.trim_end();
                        }
                        let mut style = usize::from(ri == 0);
                        let mut number_format = None;
                        if named && !trimmed.ends_with(XLSX_TEXT_CELL_MARKER)
                            && let Some((display, encoded)) = trimmed.strip_suffix(XLSX_CELL_MARKER_END)
                                .and_then(|text| text.rsplit_once(XLSX_FORMAT_CELL_MARKER))
                                .filter(|(_, encoded)| !encoded.contains(XLSX_CELL_MARKER_END))
                        {
                            let code = serde_json::from_str::<String>(encoded.trim()).ok()
                                .filter(|code| !code.trim().is_empty() && !code.chars().any(char::is_control))
                                .ok_or_else(|| Error::new("xlsx-format の表示形式が不正です"))?;
                            trimmed = display.trim_end();
                            number_format = Some(code);
                        }
                        let explicit_text = named.then(|| trimmed.strip_suffix(XLSX_TEXT_CELL_MARKER)).flatten();
                        let mut direct_formula = false;
                        if formula.is_none()
                            && explicit_text.is_none()
                            && let Some(expr) = trimmed.strip_prefix('=').map(str::trim).filter(|s| !s.is_empty())
                        {
                            formula = Some(expr.to_owned());
                            direct_formula = true;
                        }
                        let (trimmed, value) = if let Some(text) = explicit_text {
                            let text = text.trim_end();
                            (text, CellValue::Text(text.to_owned()))
                        } else if let Some((display, number)) = named.then(|| numeric_cell_marker(trimmed)).flatten() {
                            let value = number.trim().parse::<f64>().ok().filter(|value| value.is_finite())
                                .ok_or_else(|| Error::new(format!("xlsx-number の数値が不正です: {number}")))?;
                            (display.trim_end(), CellValue::Number(value))
                        } else if spill_end.is_some() && trimmed == "#SPILL!" {
                            (trimmed, CellValue::Error(CellError::Spill))
                        } else if direct_formula {
                            ("", CellValue::Empty)
                        } else {
                            if trimmed.is_empty() {
                                if formula.is_none() {
                                    continue;
                                }
                                (trimmed, CellValue::Empty)
                            } else {
                                (trimmed, infer_markdown_cell_value(trimmed))
                            }
                        };
                        let text = if let Some(code) = number_format {
                            let display = crate::xlsx::display(&value, &code, date1904);
                            style = *formats.entry((style, code)).or_insert_with_key(|(base, code)| {
                                let index = styles.len();
                                styles.push(ibis_doc_model::CellStyle {
                                    number_format: code.clone(),
                                    ..styles[*base].clone()
                                });
                                index
                            });
                            display
                        } else {
                            trimmed.to_string()
                        };
                        let row = cur_row.checked_add(origin_row).filter(|&value| value <= ibis_calc::formula::MAX_ROW)
                            .ok_or_else(|| Error::new("Markdown の表がワークシートの行範囲を超えています"))?;
                        let column = (ci as u32).checked_add(origin_column).filter(|&value| value <= ibis_calc::formula::MAX_COLUMN)
                            .ok_or_else(|| Error::new("Markdown の表がワークシートの列範囲を超えています"))?;
                        if let Some((last_row, last_column)) = spill_end {
                            if last_row < row || last_column < column
                                || (value == CellValue::Error(CellError::Spill) && (last_row, last_column) != (row, column))
                            {
                                return Err(Error::new("xlsx-formula のスピル範囲が不正です"));
                            }
                            sheet.spills.insert((row, column), CellRange {
                                first_row: row, first_column: column, last_row, last_column,
                            });
                        }
                        if let Some((last_row, last_column)) = fixed_end {
                            if last_row < row || last_column < column {
                                return Err(Error::new("xlsx-formula の固定配列範囲が不正です"));
                            }
                            sheet.fixed_arrays.insert((row, column), CellRange {
                                first_row: row, first_column: column, last_row, last_column,
                            });
                        }
                        cells.push(SheetCell {
                            row,
                            column,
                            kind: CellKind::of(&value),
                            value,
                            text,
                            style: style as u32,
                            formula,
                            phonetic: None,
                            runs: None,
                        });
                    }
                    cur_row += 1;
                }
                table_count += 1;
            }
        }
    }

    if !sheet.fixed_arrays.is_empty() {
        validate_markdown_array_ranges(&cells, sheet)?;
    }
    Ok(cells)
}

fn validate_markdown_array_ranges(
    cells: &[ibis_doc_model::SheetCell],
    sheet: &ibis_doc_model::Sheet,
) -> Result<(), Error> {
    use ibis_doc_model::CellRange;
    use std::{cmp::Reverse, collections::{BTreeMap, BinaryHeap}};

    // Each ordinary formula occupies just its own cell. Include it so
    // an imported array cannot claim a second formula as a cached result.
    let ranges = cells.iter().filter(|cell| cell.formula.is_some()).map(|cell| {
        let (row, column) = (cell.row, cell.column);
        sheet.fixed_arrays.get(&(row, column)).or_else(|| sheet.spills.get(&(row, column)))
            .copied().unwrap_or(CellRange {
                first_row: row, first_column: column, last_row: row, last_column: column,
            })
    });
    let mut columns = BTreeMap::<u32, u32>::new();
    let mut expires = BinaryHeap::<Reverse<(u32, u32)>>::new();
    // Markdown tables yield cells in row-major order.
    for range in ranges {
        while let Some(&Reverse((last_row, start_column))) = expires.peek() {
            if last_row >= range.first_row {
                break;
            }
            expires.pop();
            columns.remove(&start_column);
        }
        if columns.range(..=range.last_column).next_back()
            .is_some_and(|(_, &end)| end >= range.first_column)
        {
            return Err(Error::new("配列数式の範囲が別の数式と重複しています"));
        }
        columns.insert(range.first_column, range.last_column);
        expires.push(Reverse((range.last_row, range.first_column)));
    }
    Ok(())
}

/// Export a `.docx` file's bytes to deterministic Rich Markdown.
pub fn export_docx_to_markdown(docx_bytes: &[u8]) -> Result<String, Error> {
    let pres = crate::read_docx(docx_bytes)?;
    export_presentation_to_markdown(&pres)
}

/// Export a [`Presentation`] (Word `flow`, Excel `workbook`, or PowerPoint `slides`) to deterministic Rich Markdown.
pub fn export_presentation_to_markdown(presentation: &Presentation) -> Result<String, Error> {
    if let Some(flow) = presentation.flow.as_ref() {
        return Ok(export_markdown(flow, &presentation.media));
    }
    if presentation.workbook.is_some() {
        return export_workbook_markdown(presentation);
    }
    if !presentation.slides.is_empty() {
        return Ok(export_presentation_markdown(presentation));
    }
    Err(Error::new("ワード文書・表計算・プレゼンテーションのいずれでもありません"))
}

/// Export a word-processing document with optional SVG and text previews of its metafiles.
pub fn export_document_markdown_with_metafile_previews(presentation: &Presentation) -> Result<String, Error> {
    export_document_markdown_with(presentation, DocumentMarkdownOptions { metafile_previews: true, ..Default::default() })
}

/// Appendices a word-processing document's Markdown may carry after the body; the import skips them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DocumentMarkdownOptions {
    /// SVG and text previews of the EMF and WMF pictures.
    pub metafile_previews: bool,
    /// The text of the text boxes and other shapes, which the body keeps out.
    pub shape_text: bool,
}

/// Export a word-processing document with the appendices `options` ask for.
pub fn export_document_markdown_with(presentation: &Presentation, options: DocumentMarkdownOptions) -> Result<String, Error> {
    export_document_markdown_with_diagnostics(presentation, options).map(|export| export.markdown)
}

/// Markdown text and source diagnostics produced by the same export.
pub struct DocumentMarkdownExport {
    pub markdown: String,
    pub diagnostics: Vec<SourceDiagnostic>,
}

/// Export a document and report the authored sources that required a fallback.
pub fn export_document_markdown_with_diagnostics(
    presentation: &Presentation,
    options: DocumentMarkdownOptions,
) -> Result<DocumentMarkdownExport, Error> {
    let flow = presentation.flow.as_ref().ok_or_else(|| Error::new("These Markdown options require a word-processing document"))?;
    let mut diagnostics = Vec::new();
    let mut markdown = export_markdown_with_positions(flow, &presentation.media, &mut diagnostics, |_, _, _| {});
    // The shape text before the previews: each import strip takes the appendix at the end, the previews first.
    if options.shape_text {
        shape_text::append(&mut markdown, flow);
    }
    if options.metafile_previews {
        metafile_preview::append(&mut markdown);
    }
    Ok(DocumentMarkdownExport { markdown, diagnostics })
}

/// Export visible worksheets in a workbook [`Presentation`] as GFM Markdown tables.
pub fn export_workbook_markdown(p: &Presentation) -> Result<String, Error> {
    export_workbook_markdown_with_options(p, WorkbookMarkdownOptions::default())
}

/// Workbook metadata explicitly included in a Markdown export.
#[derive(Clone, Copy, Default)]
pub struct WorkbookMarkdownOptions {
    pub include_validations: bool,
    pub include_hidden_axes: bool,
    pub include_hidden_sheets: bool,
    pub include_defined_names: bool,
}

/// Export visible worksheets with the requested metadata for XLSX reconstruction.
pub fn export_workbook_markdown_with_options(
    p: &Presentation,
    options: WorkbookMarkdownOptions,
) -> Result<String, Error> {
    export_workbook_markdown_with_positions(p, options, |_, _, _, _, _, _| {})
}

fn push_workbook_metadata(out: &mut String, value: &serde_json::Value) {
    out.push_str(&value.to_string().replace('<', r"\u003c").replace('>', r"\u003e").replace("--", r"-\u002d"));
    out.push_str(" -->\n\n");
}

fn workbook_markdown_sheet<'a>(
    p: &'a Presentation,
    entry: &'a ibis_doc_model::WorkbookSheet,
    include_hidden: bool,
) -> Option<&'a ibis_doc_model::Sheet> {
    if entry.other {
        return None;
    }
    if entry.state == ibis_doc_model::SheetState::Visible {
        return entry.slide.and_then(|id| p.slide(id)).and_then(ibis_doc_model::sheet_calc::sheet_of_slide).map(|sheet| &**sheet);
    }
    if include_hidden { entry.hidden.as_deref() } else { None }
}

fn export_workbook_markdown_with_positions(
    p: &Presentation,
    options: WorkbookMarkdownOptions,
    mut record: impl FnMut(&str, u32, u32, Option<&ibis_doc_model::SheetCell>, usize, usize),
) -> Result<String, Error> {
    use ibis_doc_model::{CellAlign, SheetState};
    let book = p
        .workbook
        .as_ref()
        .ok_or_else(|| Error::new("ワークブックデータがありません"))?;
    let mut out = String::new();
    if book.date1904 {
        out.push_str(XLSX_1904_MARKER);
        out.push('\n');
    }
    if options.include_defined_names {
        let names = workbook_markdown_names(p, book, options)?;
        if !names.is_empty() {
            out.push_str(XLSX_DEFINED_NAMES_MARKER);
            push_workbook_metadata(&mut out, &serde_json::json!(names));
        }
    }
    let mut total_cells = 0u64;

    let mut has_visible_sheet = false;
    let mut has_hidden_sheet = false;
    for sheet_ref in &book.sheets {
        let Some(sheet) = workbook_markdown_sheet(p, sheet_ref, options.include_hidden_sheets) else {
            continue;
        };
        let state = match sheet_ref.state {
            SheetState::Visible => {
                has_visible_sheet = true;
                None
            }
            SheetState::Hidden => Some("hidden"),
            SheetState::VeryHidden => Some("veryHidden"),
        };
        has_hidden_sheet |= state.is_some();
        let row_vis = |r: u32| {
            options.include_hidden_axes
                || (!sheet.hidden_rows.contains_key(&r) && sheet.rows.get(r as usize).is_none_or(|v| *v != 0))
        };
        let col_vis = |c: u32| {
            options.include_hidden_axes || (!sheet.hidden_columns.contains_key(&c)
                && sheet.columns.get(c as usize).is_none_or(|v| *v != 0))
        };
        let occupied = sheet.cells.iter().filter(|cell| row_vis(cell.row) && col_vis(cell.column));
        let bounds = occupied
            .map(|cell| (cell.row, cell.row, cell.column, cell.column))
            .reduce(|(minr, maxr, minc, maxc), (row, _, column, _)| {
                (minr.min(row), maxr.max(row), minc.min(column), maxc.max(column))
            });
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(XLSX_SHEET_MARKER);
        let origin = bounds
            .filter(|&(row, _, column, _)| (row, column) != (0, 0))
            .map(|(row, _, column, _)| ibis_doc_model::cell_name(column, row));
        let mut metadata = serde_json::Map::new();
        if let Some(state) = state {
            metadata.insert("state".to_owned(), serde_json::json!(state));
        }
        if let Some(origin) = origin {
            metadata.insert("origin".to_owned(), serde_json::json!(origin));
        }
        if options.include_validations && !sheet.validations.is_empty() {
            let rules: Vec<_> = sheet.validations.iter().map(markdown_validation).collect();
            if rules.iter().any(|rule| parse_markdown_validation(rule).is_none()) {
                return Err(Error::new(format!("シート {} の入力規則を Markdown に変換できません", sheet_ref.name)));
            }
            metadata.insert("validations".to_owned(), serde_json::json!(rules));
        }
        if options.include_hidden_axes {
            let (rows, columns) = workbook_hidden_axis_ranges(sheet);
            if !rows.is_empty() {
                metadata.insert("hiddenRows".to_owned(), serde_json::json!(rows));
            }
            if !columns.is_empty() {
                metadata.insert("hiddenColumns".to_owned(), serde_json::json!(columns));
            }
        }
        let marker = if metadata.is_empty() {
            serde_json::json!(sheet_ref.name)
        } else {
            let mut ordered = serde_json::Map::new();
            ordered.insert("name".to_owned(), serde_json::json!(sheet_ref.name));
            ordered.extend(metadata);
            serde_json::Value::Object(ordered)
        };
        push_workbook_metadata(&mut out, &marker);
        out.push_str("## ");
        out.push_str(&sheet_ref.name);
        out.push_str("\n\n");

        let Some((minr, maxr, minc, maxc)) = bounds else {
            continue;
        };
        let area = u64::from(maxr - minr + 1).saturating_mul(u64::from(maxc - minc + 1));
        total_cells = total_cells.saturating_add(area);
        if total_cells > 50_000 {
            return Err(Error::new("ワークブックが大きすぎて Markdown に変換できません"));
        }

        for r in minr..=maxr {
            out.push('|');
            let row_visible = row_vis(r);
            for c in minc..=maxc {
                if !row_visible || !col_vis(c) {
                    out.push_str("  |");
                    continue;
                }
                let cell = sheet.cell(r, c);
                let spill = sheet.spills.get(&(r, c));
                let raw = cell.map(|cell| cell.text.as_str()).unwrap_or("");
                let escaped = raw.replace('|', "\\|").replace('$', "\\$").replace('\n', "<br>");
                out.push(' ');
                let start = out.len();
                out.push_str(escaped.trim());
                record(&sheet_ref.name, r, c, cell, start, out.len());
                match cell.map(|cell| &cell.value) {
                    Some(ibis_doc_model::CellValue::Text(_))
                        if raw.trim_end().ends_with(XLSX_TEXT_CELL_MARKER)
                            || (spill.is_some() && raw.trim() == "#SPILL!")
                            || numeric_cell_marker(raw.trim()).is_some()
                            || ((raw.contains(XLSX_FORMULA_CELL_MARKER) || raw.contains(XLSX_FORMAT_CELL_MARKER)) && raw.trim_end().ends_with(XLSX_CELL_MARKER_END))
                            || !matches!(infer_markdown_cell_value(raw.trim()), ibis_doc_model::CellValue::Text(_)) =>
                    {
                        out.push(' ');
                        out.push_str(XLSX_TEXT_CELL_MARKER);
                    }
                    Some(ibis_doc_model::CellValue::Number(value))
                        if value.is_finite() && !matches!(
                            infer_markdown_cell_value(raw.trim()),
                            ibis_doc_model::CellValue::Number(inferred) if inferred.to_bits() == value.to_bits()
                        ) =>
                    {
                        use std::fmt::Write;
                        let _ = write!(out, " {XLSX_NUMBER_CELL_MARKER}{value}{XLSX_CELL_MARKER_END}");
                    }
                    _ => {}
                }
                if let Some(format) = cell.and_then(|cell| sheet.styles.get(cell.style as usize))
                    .map(|style| style.number_format.as_str())
                    .filter(|code| !code.is_empty() && !code.eq_ignore_ascii_case("General"))
                {
                    push_xlsx_string_marker(&mut out, XLSX_FORMAT_CELL_MARKER, format);
                }
                if let Some(formula) = cell.and_then(|cell| cell.formula.as_deref()) {
                    let formula = format!("={}", formula.strip_prefix('=').unwrap_or(formula));
                    if let Some(range) = spill {
                        let end = if cell.is_some_and(|cell| cell.value == ibis_doc_model::CellValue::Error(ibis_doc_model::CellError::Spill)) {
                            ibis_doc_model::cell_name(c, r)
                        } else {
                            ibis_doc_model::cell_name(range.last_column, range.last_row)
                        };
                        push_xlsx_json_marker(&mut out, XLSX_FORMULA_CELL_MARKER, &serde_json::json!({
                            "formula": formula,
                            "spill": end,
                        }));
                    } else if let Some(range) = sheet.fixed_arrays.get(&(r, c)) {
                        push_xlsx_json_marker(&mut out, XLSX_FORMULA_CELL_MARKER, &serde_json::json!({
                            "fixedArray": ibis_doc_model::cell_name(range.last_column, range.last_row),
                            "formula": formula,
                        }));
                    } else {
                        push_xlsx_string_marker(&mut out, XLSX_FORMULA_CELL_MARKER, &formula);
                    }
                }
                out.push_str(" |");
            }
            out.push('\n');
            if r == minr {
                out.push('|');
                for c in minc..=maxc {
                    let align = col_vis(c).then(|| sheet.cell(r, c)).flatten()
                        .and_then(|cell| sheet.styles.get(cell.style as usize))
                        .map(|st| match st.align {
                            CellAlign::Center | CellAlign::CenterAcross => " :---: |",
                            CellAlign::Right => " ---: |",
                            _ => " :--- |",
                        })
                        .unwrap_or(" :--- |");
                    out.push_str(align);
                }
                out.push('\n');
            }
        }
    }
    if has_hidden_sheet && !has_visible_sheet {
        return Err(Error::new("少なくとも1枚の表示シートが必要です"));
    }
    Ok(out)
}

// ============================================================================
// Parser implementation
// ============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum MarkdownTarget {
    Document,
    Presentation,
}

mod anchors;
mod guard;
mod hidden;

struct ParseContext<'a> {
    target: MarkdownTarget,
    section_default_direction: CellDirection,
    page: PageSetup,
    pending_plantuml: HashMap<u32, PendingPlantUml>,
    next_id: u32,
    next_shape_id: u64,
    next_media_id: u64,
    next_comment_id: u32,
    styles: FlowStyles,
    bullet_num_id: Option<u32>,
    ordered_num_id: Option<u32>,
    markdown_links: HashMap<String, Vec<MarkdownLink>>,
    callout_definitions: serde_json::Value,
    reference_images: HashMap<String, Vec<MarkdownReferenceImage>>,
    footnote_ids: HashMap<String, u32>,
    footnote_order: Vec<(String, u32)>,
    next_footnote_id: u32,
    defined_footnote_labels: Option<std::collections::HashSet<String>>,
    comments: Vec<Comment>,
    policy_titles: Option<Box<HashMap<String, String>>>,
    gov_cabinet: bool,
    indent_paragraphs: Option<bool>,
    hanging_indent: Option<bool>,
    cover: bool,
    doc_date: Option<String>,
    has_explicit_footer: bool,
    media: &'a mut Vec<Media>,
    source: Option<&'a crate::Source>,
    baseline_pres: Option<&'a Presentation>,
    base_dir: Option<&'a std::path::Path>,
    sorane_mark_theme: Option<sorane_mark::Theme>,
}

impl<'a> ParseContext<'a> {
    fn fresh_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn fresh_shape_id(&mut self) -> ShapeId {
        let id = self.next_shape_id;
        self.next_shape_id += 1;
        ShapeId(id)
    }

    fn fresh_media_id(&mut self) -> MediaId {
        let id = self.next_media_id;
        self.next_media_id += 1;
        MediaId(id)
    }

    fn fresh_comment_id(&mut self) -> u32 {
        let id = self.next_comment_id;
        self.next_comment_id += 1;
        id
    }

    fn ensure_heading_style(&mut self, level: u8) -> String {
        let level = level.clamp(1, 6);
        let id = format!("Heading{level}");
        let name = format!("heading {level}");
        if let Some(existing) = self.styles.paragraph_style_named(&name) {
            return existing.to_string();
        }
        if self.styles.styles.contains_key(&id) {
            return id;
        }
        let size_pt = match level {
            1 => 20.0,
            2 => 16.0,
            3 => 13.5,
            4 => 12.0,
            5 => 11.0,
            _ => 10.5,
        };
        let before_pt = match level {
            1 => 14.0,
            2 => 12.0,
            3 => 10.0,
            _ => 6.0,
        };
        let after_pt = match level {
            1 | 2 => 6.0,
            _ => 4.0,
        };
        let size_hp = (size_pt * 100.0) as u32;
        let style = FlowStyle {
            name,
            kind: StyleKind::Paragraph,
            based_on: self.styles.default_paragraph.clone(),
            next: self.styles.default_paragraph.clone(),
            quick: true,
            ui_priority: Some(9),
            auto_update: false,
            conditional: Vec::new(),
            num_id: None,
            para: ParaFormat {
                before: Some((before_pt * EMU_PER_PT as f64) as Emu),
                after: Some((after_pt * EMU_PER_PT as f64) as Emu),
                keep_next: Some(true),
                keep_lines: Some(true),
                ..ParaFormat::default()
            },
            run: RunFormat {
                bold: Some(true),
                size: Some(size_hp),
                cs_size: Some(size_hp),
                ..RunFormat::default()
            },
        };
        self.styles.styles.insert(id.clone(), style);
        id
    }

    /// The paragraph style of a block kept as Markdown source (see `guard`): the id of the style, made when it is first needed.
    fn ensure_source_style(&mut self) -> String {
        const ID: &str = SOURCE_STYLE_ID;
        if !self.styles.styles.contains_key(ID) {
            let style = FlowStyle {
                name: SOURCE_STYLE_NAME.to_string(),
                kind: StyleKind::Paragraph,
                based_on: self.styles.default_paragraph.clone(),
                next: self.styles.default_paragraph.clone(),
                quick: false,
                ui_priority: None,
                auto_update: false,
                conditional: Vec::new(),
                num_id: None,
                para: ParaFormat { shading: Some(Some(Rgb(0xF3F4F8))), before: Some(3 * EMU_PER_PT), after: Some(3 * EMU_PER_PT), ..ParaFormat::default() },
                run: RunFormat {
                    font: Some(CODE_FONT.to_string()),
                    h_ansi_font: Some(CODE_FONT.to_string()),
                    east_asian_font: Some("ＭＳ ゴシック".to_string()),
                    size: Some(950),
                    cs_size: Some(950),
                    no_proof: Some(true),
                    ..RunFormat::default()
                },
            };
            self.styles.styles.insert(ID.to_string(), style);
        }
        ID.to_string()
    }

    fn code_language_style(&mut self, info: &str) -> Option<String> {
        let decoded;
        let info = if info.contains(['&', '\\']) {
            use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag};
            let source = format!("~~~ {info}\n~~~\n");
            let Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) = Parser::new(&source).next()? else {
                return None;
            };
            decoded = info.into_string();
            decoded.as_str()
        } else {
            info
        };
        let language = info.split_whitespace().next()?;
        if !is_code_language(language) {
            return None;
        }
        let full_trimmed = info.trim();
        let has_slide_meta = full_trimmed.len() > language.len()
            && full_trimmed.len() <= 160
            && (full_trimmed.contains("title=")
                || full_trimmed.contains("file=")
                || full_trimmed.contains("path=")
                || full_trimmed.contains('{')
                || full_trimmed.contains("linenos"));
        use std::fmt::Write;
        let (prefix, payload) = if has_slide_meta {
            (MARKDOWN_CODE_INFO_STYLE_PREFIX, full_trimmed)
        } else {
            (MARKDOWN_CODE_STYLE_PREFIX, language)
        };
        let mut id = prefix.to_owned();
        for byte in payload.bytes() {
            let _ = write!(id, "{byte:02x}");
        }
        self.styles.styles.entry(id.clone()).or_insert_with(|| FlowStyle {
            name: format!("Markdown code ({language})"),
            kind: StyleKind::Paragraph,
            based_on: self.styles.default_paragraph.clone(),
            next: self.styles.default_paragraph.clone(),
            ..FlowStyle::default()
        });
        Some(id)
    }

    fn ensure_bullet_list(&mut self) -> u32 {
        if let Some(id) = self.bullet_num_id {
            return id;
        }
        let (numbering, num_id) = self.styles.numbering.with_new_list(true);
        self.styles.numbering = numbering;
        self.bullet_num_id = Some(num_id);
        num_id
    }

    fn ensure_ordered_list(&mut self) -> u32 {
        if let Some(id) = self.ordered_num_id {
            return id;
        }
        let (numbering, num_id) = self.styles.numbering.with_new_list(false);
        self.styles.numbering = numbering;
        self.ordered_num_id = Some(num_id);
        num_id
    }

    fn ordered_list_for(&mut self, item: &ListMarker<'_>, blocks: &[Block]) -> u32 {
        let default = self.ensure_ordered_list();
        if item.level != 0 {
            return default;
        }
        let previous = blocks.iter().rev().filter(|block| {
            !matches!(block, Block::Table(table) if markdown_item_table_style(table).is_some())
                && (markdown_item_quote_style(block_markdown_style(block)).is_none() || is_markdown_list_item(block))
        }).map_while(|block| match block {
            Block::Paragraph(paragraph) => paragraph.list.map(|list| (list, paragraph.style.as_deref())),
            _ => None,
        }).find(|(list, _)| list.level == 0);
        if let Some((list, _)) = previous.filter(|(list, style)| {
            markdown_quoted_list_style(*style).is_none_or(|(_, delimiter, _)| delimiter == item.delimiter)
                && self.styles.numbering.level(list.num_id, 0).is_some_and(|level| level.format != "bullet")
        }) {
            return list.num_id;
        }
        let instances = &mut self.styles.numbering.nums;
        let mut list = instances[&default].clone();
        list.start_overrides.insert(0, item.start);
        let id = instances.keys().next_back().copied().unwrap_or(0) + 1;
        instances.insert(id, list);
        id
    }

    fn new_quoted_list(&mut self, spec: QuotedList) -> u32 {
        let base = if spec.start.is_some() {
            self.ensure_ordered_list()
        } else {
            self.ensure_bullet_list()
        };
        let numbering = &mut self.styles.numbering;
        let mut instance = numbering.nums[&base].clone();
        let mut definition = numbering.abstracts[&instance.abstract_id].clone();
        if let Some(start) = spec.start {
            let level = &mut definition.levels[spec.level as usize];
            level.format = "decimal".to_owned();
            level.text = format!("%{}.", spec.level + 1);
            instance.start_overrides.insert(spec.level, start);
        }
        let id = numbering.nums.keys().next_back().copied().unwrap_or(0) + 1;
        let abstract_id = numbering.abstracts.keys().next_back().copied().unwrap_or(0) + 1;
        instance.abstract_id = abstract_id;
        numbering.abstracts.insert(abstract_id, definition);
        numbering.nums.insert(id, instance);
        id
    }

    fn footnote_id_for(&mut self, label: &str) -> u32 {
        if let Some(&id) = self.footnote_ids.get(label) {
            return id;
        }
        let id = markdown_endnote_id(label).unwrap_or_else(|| {
            let id = self.next_footnote_id;
            self.next_footnote_id += 1;
            id
        });
        self.footnote_ids.insert(label.to_string(), id);
        self.footnote_order.push((label.to_string(), id));
        id
    }
}

fn parse_markdown_into(
    text: &str,
    doc: &mut FlowDocument,
    media: &mut Vec<Media>,
    source: Option<&crate::Source>,
    baseline_pres: Option<&Presentation>,
    base_dir: Option<&std::path::Path>,
    system_design_systems_dir: Option<&std::path::Path>,
    target: MarkdownTarget,
) -> Result<(MarkdownSourceMap, Option<crate::design_system::DesignSystemTheme>), Error> {
    let original_text = text;
    let sanitized: std::borrow::Cow<'_, str> = if text
        .bytes()
        .any(|b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r'))
    {
        let mut out = String::with_capacity(text.len());
        for ch in text.chars() {
            if ch == '\0' {
                out.push('\u{FFFD}');
            } else if (ch as u32) < 0x20 && !matches!(ch, '\t' | '\n' | '\r') {
                continue;
            } else {
                out.push(ch);
            }
        }
        std::borrow::Cow::Owned(out)
    } else {
        std::borrow::Cow::Borrowed(text)
    };
    let text = shape_text::strip(metafile_preview::strip(sanitized.as_ref()));
    let text_unmodified = std::ptr::eq(text.as_ptr(), original_text.as_ptr()) && text.len() == original_text.len();
    let trimmed_start = text.trim_start_matches(['\n', '\r']);
    let frontmatter = roundtrip::document_frontmatter(trimmed_start);
    crate::ai_disclosure::clear_properties(&mut doc.properties);
    let mut body_text = frontmatter.as_ref().map_or(text, |frame| frame.body);

    let mut ctx = ParseContext {
        target,
        section_default_direction: doc.page.direction,
        page: doc.page,
        pending_plantuml: HashMap::new(),
        next_id: doc.new_id().max(10),
        next_shape_id: doc.new_shape_id().max(10),
        next_media_id: media.iter().map(|m| m.id.0).max().unwrap_or(0) + 1,
        next_comment_id: 0,
        styles: (*doc.styles).clone(),
        bullet_num_id: None,
        ordered_num_id: None,
        markdown_links: HashMap::new(),
        callout_definitions: serde_json::Value::Null,
        reference_images: HashMap::new(),
        footnote_ids: HashMap::new(),
        footnote_order: Vec::new(),
        next_footnote_id: 1,
        defined_footnote_labels: None,
        comments: Vec::new(),
        policy_titles: None,
        gov_cabinet: false,
        indent_paragraphs: None,
        hanging_indent: None,
        cover: false,
        doc_date: None,
        has_explicit_footer: false,
        media,
        source,
        baseline_pres,
        base_dir,
        sorane_mark_theme: if frontmatter.as_ref().is_some_and(|frame| frame.damaged) {
            None
        } else {
            sorane_mark_bridge::load_theme_for_source(trimmed_start, base_dir, system_design_systems_dir)
        },
    };

    let mut resolved_design_system = None;
    let mut resolved_doc_meta = None;
    let mut resolved_sensitivity: Option<crate::sensitivity::SensitivityLabel> = None;
    if let Some(frame) = frontmatter {
        if frame.damaged {
            // Do not apply unvalidated YAML to the generic document. Keep
            // the original profile for a later format-specific diagnosis.
            roundtrip::store_profile(frame.metadata.trim_end_matches(['\r', '\n']).to_owned(), &mut doc.properties);
        } else {
            let ds_name = extract_design_system_name(frame.metadata);
            let doc_meta = document_template::parse_frontmatter(frame.metadata, ds_name.as_deref());
            if let Some(ds_name) = ds_name {
                let theme = match crate::design_system::load(&ds_name, base_dir, system_design_systems_dir) {
                    Ok(ds) => ds.theme()?,
                    Err(_) if slide_layout::is_builtin_theme_name(&ds_name) => {
                        slide_layout::builtin_design_system_theme(&ds_name)
                    }
                    Err(err) => return Err(err),
                };
                theme.apply_to_flow_styles(&mut ctx.styles);
                resolved_design_system = Some(theme);
            } else if let Some(ref meta) = doc_meta {
                let theme = slide_layout::builtin_design_system_theme(meta.default_design_system);
                theme.apply_to_flow_styles(&mut ctx.styles);
                resolved_design_system = Some(theme);
            }
            apply_frontmatter(frame.metadata, doc, &mut ctx);
            if let Some(meta) = doc_meta {
                let mut fm_class = crate::sensitivity::parse_frontmatter_classification(frame.metadata);
                if let Some(ref mut label) = fm_class.label {
                    let taxonomy = crate::sensitivity::ClassificationTaxonomy::resolve_for_dir(
                        ctx.base_dir,
                        label.profile.as_deref(),
                    );
                    label.resolve_with_taxonomy(&taxonomy);

                }
                resolved_sensitivity = fm_class.label;
                let theme = resolved_design_system
                    .get_or_insert_with(|| slide_layout::builtin_design_system_theme(meta.default_design_system));
                document_template::apply_page_and_styles(&meta, theme, doc, &mut ctx.styles);
                resolved_doc_meta = Some(meta);
            }
        }
    }

    ctx.section_default_direction = doc.page.direction;
    ctx.page = doc.page;

    while let Some((xml, rest)) = bibliography_fence(body_text) {
        doc.bibliography_sources.push(xml.to_owned());
        body_text = rest;
    }
    let body_line_offset = if text_unmodified
        && body_text.as_ptr() as usize >= original_text.as_ptr() as usize
        && (body_text.as_ptr() as usize - original_text.as_ptr() as usize) <= original_text.len()
    {
        let byte_offset = body_text.as_ptr() as usize - original_text.as_ptr() as usize;
        original_text[..byte_offset].bytes().filter(|&b| b == b'\n').count()
    } else {
        0
    };
    let mut footnote_defs: HashMap<String, String> = HashMap::new();
    let body_text_cow = collect_markdown_links(body_text, &mut ctx);
    let body_borrowed = matches!(body_text_cow, std::borrow::Cow::Borrowed(_));
    let mut defined_labels = std::collections::HashSet::new();
    for line in body_text_cow.lines() {
        let trimmed = line.trim();
        if markdown_indent(line) <= 3
            && let Some(after_bracket) = trimmed.strip_prefix("[^")
            && let Some((label, _rest)) = after_bracket.split_once("]:")
            && !label.is_empty()
            && !label.contains(' ')
        {
            defined_labels.insert(label.to_string());
        }
    }
    ctx.defined_footnote_labels = Some(defined_labels);
    ctx.policy_titles = collect_policy_titles_from_markdown(&body_text_cow);
    let mut raw_block_lines: Vec<std::ops::Range<usize>> = Vec::new();
    let mut blocks = parse_blocks_with_lines(&body_text_cow, &mut ctx, &mut footnote_defs, Some(&mut raw_block_lines))?;
    if let Some(Block::Paragraph(paragraph)) = blocks.last()
        && paragraph.section_break == ibis_doc_model::SectionBreak::None
        && let Some(section) = &paragraph.section
    {
        doc.page = PageSetup {
            size: section.page.size,
            top: section.page.top,
            right: section.page.right,
            bottom: section.page.bottom,
            left: section.page.left,
            header: section.page.header,
            footer: section.page.footer,
            gutter: section.page.gutter,
            columns: section.page.columns,
            first_page: section.page.first_page,
            direction: section.page.direction,
            ..doc.page
        };
        doc.restart_numbering = section.restart_numbering;
        doc.title_page = section.title_page;
        for (index, target) in [
            &mut doc.header, &mut doc.footer, &mut doc.header_first, &mut doc.footer_first,
            &mut doc.header_even, &mut doc.footer_even,
        ].into_iter().enumerate() {
            doc.linked[index] = section.parts[index].is_none();
            *target = section.parts[index].clone().unwrap_or_default();
        }
        blocks.pop();
        raw_block_lines.truncate(blocks.len());
    }
    if blocks.iter().any(|block| matches!(block, Block::Paragraph(p)
        if p.section.is_some() && p.section_break == ibis_doc_model::SectionBreak::None))
    {
        return Err(Error::new("最後のセクション設定は本文の末尾に置いてください"));
    }

    ctx.page = doc.page;
    anchors::assign(&mut blocks);

    let first_existing_para_id = doc.body.iter().find_map(|b| match b {
        Block::Paragraph(p) => Some(p.id),
        _ => None,
    });

    let blocks_were_nonempty = !blocks.is_empty();
    doc.styles = Arc::new(ctx.styles.clone());
    doc.body = if blocks.is_empty() {
        let mut p = FlowParagraph {
            id: ctx.fresh_id(),
            style: doc.styles.default_paragraph.clone(),
            ..FlowParagraph::default()
        };
        p.resolve(&doc.styles);
        vec![Block::Paragraph(p)]
    } else {
        blocks
    };
    if let Some(existing_id) = first_existing_para_id {
        if let Some(first_para) = doc.body.iter_mut().find_map(|b| match b {
            Block::Paragraph(p) => Some(p),
            _ => None,
        }) {
            first_para.id = existing_id;
        } else {
            let mut p = FlowParagraph {
                id: existing_id,
                style: doc.styles.default_paragraph.clone(),
                ..FlowParagraph::default()
            };
            p.resolve(&doc.styles);
            doc.body.push(Block::Paragraph(p));
        }
    }

    // Build notes in order of reference (including transitive references inside note bodies).
    let mut note_idx = 0;
    while note_idx < ctx.footnote_order.len() {
        let (label, note_id) = ctx.footnote_order[note_idx].clone();
        note_idx += 1;
        let endnote = markdown_endnote_id(&label).is_some();
        let content = footnote_defs
            .get(&label)
            .map(String::as_str)
            .unwrap_or(&label);
        let mut blocks = if let Some(markdown) = content.strip_prefix('\n') {
            // Note bodies use the same block grammar as the main story.
            parse_blocks(markdown, &mut ctx, &mut HashMap::new())?
        } else {
            let mut paragraph = FlowParagraph { id: ctx.fresh_id(), ..FlowParagraph::default() };
            paragraph.runs = parse_inlines(content, &mut ctx, &RunFormat::default());
            vec![Block::Paragraph(paragraph)]
        };
        let text_style = ctx
            .styles
            .paragraph_style_named(if endnote { "endnote text" } else { "footnote text" })
            .map(str::to_string)
            .or_else(|| ctx.styles.default_paragraph.clone());
        let mark_style = ctx
            .styles
            .styles
            .iter()
            .find(|(_, s)| {
                s.kind == StyleKind::Character
                    && s.name.eq_ignore_ascii_case(if endnote { "endnote reference" } else { "footnote reference" })
            })
            .map(|(id, _)| id.clone());
        let superscript = RunFormat {
            position: Some(VerticalPosition::Superscript),
            ..RunFormat::default()
        };
        let mark_format = if mark_style.is_some() {
            RunFormat::default()
        } else {
            superscript
        };
        if !matches!(blocks.first(), Some(Block::Paragraph(_))) {
            blocks.insert(0, Block::Paragraph(FlowParagraph {
                id: ctx.fresh_id(),
                ..FlowParagraph::default()
            }));
        }
        let Block::Paragraph(p) = &mut blocks[0] else { unreachable!() };
        if p.style.is_none() || p.style == ctx.styles.default_paragraph {
            p.style = text_style;
        }
        let mark = FlowRun {
            kind: FlowRunKind::NoteMark,
            style: FlowRunStyle::default(),
            format: mark_format,
            char_style: mark_style,
            link: None,
            revision: None,
            show_field_code: false,
            field_locked: false,
            control: None,
        };
        p.runs.splice(0..0, [mark, FlowRun::new(FlowRunKind::Text(" ".into()), FlowRunStyle::default())]);
        p.resolve(&ctx.styles);
        p.normalize();
        let notes = if endnote { &mut doc.endnotes } else { &mut doc.footnotes };
        notes.push(Note {
            id: note_id,
            blocks,
            label: (!endnote && label != note_id.to_string()).then_some(label),
            ..Default::default()
        });
    }

    // Ensure watermark has a header part so saving to .docx succeeds.
    if doc.watermark.is_some() && doc.linked[0] {
        doc.linked[0] = false;
        if doc.header.is_empty() {
            let mut hp = FlowParagraph {
                id: ctx.fresh_id(),
                style: doc
                    .styles
                    .paragraph_style_named("header")
                    .map(str::to_string)
                    .or_else(|| doc.styles.default_paragraph.clone()),
                ..FlowParagraph::default()
            };
            hp.resolve(&doc.styles);
            doc.header.push(Block::Paragraph(hp));
        }
    }

    if ctx.gov_cabinet && !ctx.has_explicit_footer && doc.footer.is_empty() {
        let fp = build_header_footer_paragraph("{page}", true, &mut ctx);
        doc.footer = vec![Block::Paragraph(fp)];
        doc.linked[1] = false;
    }

    let indent_body = ctx.indent_paragraphs.unwrap_or(ctx.gov_cabinet);
    let hanging = ctx.hanging_indent.unwrap_or(ctx.gov_cabinet);
    if indent_body || hanging {
        apply_gov_cabinet_indentation(&mut doc.body, &ctx.styles, indent_body, hanging);
    }

    if ctx.cover {
        doc.title_page = true;
        if let Some(first_sec) = doc.body.iter_mut().find_map(|b| match b {
            Block::Paragraph(p) => p.section.as_mut(),
            _ => None,
        }) {
            Arc::make_mut(first_sec).title_page = true;
        }
        let cover_blocks = build_gov_cabinet_cover_blocks(doc, &mut ctx);
        if !cover_blocks.is_empty() {
            doc.body.splice(0..0, cover_blocks);
        }
    }

    doc.comments = ctx.comments;
    let mut next_media_id = ctx.next_media_id;
    let media = ctx.media;

    // Resolve all paragraphs against final styles.
    doc.styles = Arc::new(ctx.styles);
    let mut targets = HashMap::new();
    for paragraph in ibis_doc_model::flow_command::all_paragraphs(doc) {
        for bookmark in &paragraph.bookmarks {
            *targets.entry(bookmark.clone()).or_insert(0) += 1;
        }
    }
    resolve_myst_references(&mut doc.body, &targets);
    for blocks in doc.footnotes.iter_mut().chain(&mut doc.endnotes).map(|note| &mut note.blocks)
        .chain(doc.comments.iter_mut().map(|comment| &mut comment.blocks))
    {
        resolve_myst_references(blocks, &targets);
    }
    resolve_all_blocks(&mut doc.body, &doc.styles);
    for part in [
        &mut doc.header, &mut doc.footer, &mut doc.header_first, &mut doc.footer_first,
        &mut doc.header_even, &mut doc.footer_even,
    ] {
        resolve_myst_references(part, &targets);
        resolve_all_blocks(part, &doc.styles);
    }

    // If a TOC placeholder was inserted, populate its entries from the document headings.
    populate_toc_blocks(doc);

    if let Some(ref meta) = resolved_doc_meta
        && let Some(ref theme) = resolved_design_system
    {
        document_template::apply_postprocess(
            meta,
            theme,
            resolved_sensitivity.as_ref(),
            doc,
            media,
            &mut next_media_id,
        );
    }

    for command in ibis_doc_model::flow_command::updated_fields(doc) {
        let _ = ibis_doc_model::flow_command::apply_to(doc, command);
    }

    let patchable = text_unmodified
        && body_borrowed
        && blocks_were_nonempty
        && doc.body.len() == raw_block_lines.len();
    let source_map = MarkdownSourceMap::from_line_spans(
        original_text,
        doc,
        body_line_offset,
        raw_block_lines,
        patchable,
    );

    Ok((source_map, resolved_design_system))
}

// Private anchor namespace used only while a MyST reference awaits a target.
const PENDING_MYST_REFERENCE: &str = "\0myst-ref:";

fn resolve_myst_references(blocks: &mut [Block], targets: &HashMap<String, usize>) {
    for block in blocks {
        match block {
            Block::Paragraph(paragraph) => {
                for run in &mut paragraph.runs {
                    if let Some(Link::Anchor(anchor)) = &run.link
                        && let Some(label) = anchor.strip_prefix(PENDING_MYST_REFERENCE)
                        && let FlowRunKind::Text(source) = &run.kind
                    {
                        if targets.get(label) == Some(&1)
                            && let Some(title) = myst::reference_title(source, label)
                        {
                            run.kind = FlowRunKind::Text(title);
                            run.link = Some(Link::Anchor(label.to_owned()));
                            run.format = link_format(&run.format);
                        } else {
                            run.link = None;
                        }
                    }
                }
            }
            Block::Table(table) => {
                for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
                    resolve_myst_references(&mut cell.blocks, targets);
                }
            }
        }
    }
}

/// The space after a paragraph of a loose list (blank lines between its items), the look of the styles `Markdown Loose Item` and `List Continue ... Loose`.
/// What makes a paragraph one of a loose list is its style, not this value: the writer puts a blank line after the paragraphs of those styles.
const LOOSE_SPACE_AFTER: Emu = 9 * EMU_PER_PT;

/// The name of the style of an item of a loose list, and the end of the names of the styles of what is under such an item.
const LOOSE_ITEM_STYLE_NAME: &str = "Markdown Loose Item";
const LIST_CONTINUE_NAME: &str = "List Continue";
const LOOSE_SUFFIX: &str = " Loose";

/// Whether a paragraph is an item of a loose list, or goes on under one (by its style).
fn is_loose_paragraph(styles: &FlowStyles, p: &FlowParagraph) -> bool {
    p.style.as_deref().and_then(|id| styles.styles.get(id)).is_some_and(|s| s.name == LOOSE_ITEM_STYLE_NAME || (s.name.starts_with(LIST_CONTINUE_NAME) && s.name.ends_with(LOOSE_SUFFIX)))
}

/// The name of the paragraph style of a block kept as source.
const SOURCE_STYLE_NAME: &str = "Markdown Source";
const SOURCE_STYLE_ID: &str = "MarkdownSource";

/// A paragraph that holds Markdown source as it was written (lines as line breaks), shown in the source style and written back verbatim.
fn source_paragraph(source: &str, style: &str, id: u32) -> FlowParagraph {
    let mut p = FlowParagraph { id, style: Some(style.to_string()), ..FlowParagraph::default() };
    for (index, line) in source.split('\n').enumerate() {
        if index > 0 {
            p.runs.push(FlowRun::new(FlowRunKind::LineBreak, FlowRunStyle::default()));
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        if !line.is_empty() {
            p.runs.push(FlowRun::new(FlowRunKind::Text(line.to_string()), FlowRunStyle::default()));
        }
    }
    p
}

/// Make the paragraph not drawn (`w:vanish` on its text and its mark; Word's hidden text): a comment or a style element kept as written (K0188).
fn hide_paragraph(p: &mut FlowParagraph) {
    for run in &mut p.runs {
        run.format.hidden = Some(true);
    }
    p.mark_format.hidden = Some(true);
}

/// Whether a top-level block of a CommonMark text comes out of the reader and the writer as the same HTML (the guard's test).
fn unit_round_trips(unit: &str, definitions: &str, styles: &FlowStyles) -> bool {
    let mut media = Vec::new();
    let mut ctx = ParseContext {
        target: MarkdownTarget::Document,
        section_default_direction: CellDirection::LrTb,
        page: PageSetup::default(),
        pending_plantuml: HashMap::new(),
        next_id: 10,
        next_shape_id: 10,
        next_media_id: 1,
        next_comment_id: 0,
        styles: styles.clone(),
        bullet_num_id: None,
        ordered_num_id: None,
        markdown_links: HashMap::new(),
        callout_definitions: serde_json::Value::Null,
        reference_images: HashMap::new(),
        footnote_ids: HashMap::new(),
        footnote_order: Vec::new(),
        next_footnote_id: 1,
        defined_footnote_labels: None,
        comments: Vec::new(),
        policy_titles: None,
        gov_cabinet: false,
        indent_paragraphs: None,
        hanging_indent: None,
        cover: false,
        doc_date: None,
        has_explicit_footer: false,
        media: &mut media,
        source: None,
        baseline_pres: None,
        base_dir: None,
        sorane_mark_theme: None,
    };
    let mut footnote_defs: HashMap<String, String> = HashMap::new();
    let Ok(mut blocks) = parse_blocks(unit, &mut ctx, &mut footnote_defs) else { return false };
    resolve_all_blocks(&mut blocks, &ctx.styles);
    let resolved = Arc::new(ctx.styles.clone());
    let mut doc = FlowDocument::default();
    doc.styles = resolved;
    let written = export_blocks_to_markdown(&blocks, &doc, &media);
    let same = guard::normalised_html(&format!("{unit}\n\n{definitions}")) == guard::normalised_html(&format!("{written}\n\n{definitions}"));
    if !same && std::env::var_os("IBIS_MD_GUARD_TRACE").is_some() {
        eprintln!("markdown guard: kept as source {unit:?}, the reader wrote {written:?}");
    }
    same
}

// limit-ok: the text nests at most as the tests of limits_nesting.rs show (quotes, lists, emphasis nested 20,000 deep are read in 2 MiB)
fn resolve_all_blocks(blocks: &mut [Block], styles: &FlowStyles) {
    for block in blocks {
        match block {
            Block::Paragraph(p) => {
                p.resolve(styles);
                p.normalize();
            }
            Block::Table(t) => {
                t.apply_style(styles);
                for row in &mut t.rows {
                    for cell in &mut row.cells {
                        resolve_all_blocks(&mut cell.blocks, styles);
                    }
                }
            }
        }
    }
}

/// Entries of the generated guideline TOC, whose page fields can be refreshed
/// independently of its template-specific layout once pagination is available.
pub fn guideline_toc_entries(doc: &FlowDocument) -> Option<std::ops::RangeInclusive<usize>> {
    let start = doc.body.iter().position(|block| matches!(block, Block::Paragraph(p)
        if p.bookmarks.iter().any(|name| name == document_template::TOC_HEADING_BOOKMARK)))? + 1;
    let Block::Paragraph(first) = doc.body.get(start)? else { return None };
    if !first.field_start.as_deref().is_some_and(|code| code.trim_start().starts_with("TOC")) {
        return None;
    }
    let end = start + doc.body[start..].iter().position(|block| matches!(block, Block::Paragraph(p) if p.field_end))?;
    doc.body[start..=end].iter().any(|block| matches!(block, Block::Paragraph(p)
        if p.runs.iter().any(|run| matches!(run.kind, FlowRunKind::PageRef { .. })))).then_some(start..=end)
}

fn toc_max_depth(field: &str) -> u8 {
    if let Some((_, after)) = field.split_once(r"\o") {
        let after = after.trim_start().trim_start_matches('"');
        if let Some(range) = after.split(['"', ' ']).next()
            && let Some((_, end)) = range.split_once('-')
            && let Ok(d) = end.parse::<u8>()
            && (1..=6).contains(&d)
        {
            return d;
        }
    }
    3
}

fn section_page_for_block(doc: &FlowDocument, block_idx: usize) -> PageSetup {
    for block in &doc.body[block_idx..] {
        if let Block::Paragraph(p) = block
            && let Some(section) = &p.section
        {
            return section.page;
        }
    }
    doc.page
}

fn effective_column_width(page: &PageSetup) -> Emu {
    let usable = (page.size.width - page.left - page.right).max(EMU_PER_INCH);
    let cols = Emu::from(page.columns.count.max(1));
    let gap = page.columns.space.max(0);
    ((usable - gap * (cols - 1)) / cols).max(EMU_PER_INCH / 2)
}

#[inline(never)]
fn populate_toc_blocks(doc: &mut FlowDocument) {
    use ibis_doc_model::{TabAlign, TabChange, TabLeader, TabStop};
    // Collect headings in body (levels 1..=6; each TOC placeholder filters to its own depth).
    let mut headings: Vec<(u8, String, String)> = Vec::new();
    let mut bm_counter = 1usize;
    for block in &mut doc.body {
        if let Block::Paragraph(p) = block {
            let level = p
                .style
                .as_deref()
                .and_then(|s| s.strip_prefix("Heading").or_else(|| s.strip_prefix("heading ")))
                .and_then(|n| n.trim().parse::<u8>().ok());
            if let Some(lvl) = level.filter(|&l| (1..=6).contains(&l)) {
                let text = anchors::visible_text(p).trim().to_string();
                if !text.is_empty() {
                    let bm = if let Some(existing) = p.bookmarks.first() {
                        existing.clone()
                    } else {
                        let name = format!("_TocMd{bm_counter}");
                        bm_counter += 1;
                        p.bookmarks.push(name.clone());
                        name
                    };
                    headings.push((lvl, text, bm));
                }
            }
        }
    }
    if headings.is_empty() {
        return;
    }

    let mut idx = 0;
    while idx < doc.body.len() {
        if let Block::Paragraph(placeholder) = &doc.body[idx]
            && placeholder.field_start.as_deref().is_some_and(|f| f.trim_start().starts_with("TOC"))
            && placeholder.runs.is_empty()
        {
            let field_instr = placeholder
                .field_start
                .clone()
                .unwrap_or_else(|| r#"TOC \o "1-3" \h \z \u"#.to_string());
            let max_depth = toc_max_depth(&field_instr);
            let filtered: Vec<_> = headings
                .iter()
                .filter(|(lvl, _, _)| *lvl <= max_depth)
                .collect();
            if filtered.is_empty() {
                idx += 1;
                continue;
            }
            let col_width = effective_column_width(&section_page_for_block(doc, idx));
            let placeholder_id = placeholder.id;
            let mut entries = Vec::new();
            let mut next_id = doc.new_id();
            for (i, (lvl, title, bm)) in filtered.iter().enumerate() {
                let mut p = FlowParagraph {
                    id: if i == 0 { placeholder_id } else { next_id },
                    style: doc.styles.default_paragraph.clone(),
                    direct: ParaFormat {
                        left: Some(((lvl.saturating_sub(1) as i64) * 12) * EMU_PER_PT),
                        tabs: vec![TabChange {
                            position: col_width,
                            stop: Some(TabStop {
                                position: col_width,
                                align: TabAlign::Right,
                                leader: TabLeader::Dot,
                            }),
                        }],
                        ..ParaFormat::default()
                    },
                    field_start: (i == 0).then(|| field_instr.clone()),
                    field_end: i + 1 == filtered.len(),
                    ..FlowParagraph::default()
                };
                next_id += u32::from(i != 0);
                let mut run = FlowRun::new(FlowRunKind::Text(title.clone()), FlowRunStyle::default());
                run.link = Some(Link::Anchor((*bm).clone()));
                p.runs.push(run);
                let mut tab_run = FlowRun::new(FlowRunKind::Tab, FlowRunStyle::default());
                tab_run.link = Some(Link::Anchor((*bm).clone()));
                p.runs.push(tab_run);
                let mut page_run = FlowRun::new(
                    FlowRunKind::PageRef {
                        bookmark: (*bm).clone(),
                        shown: String::new(),
                    },
                    FlowRunStyle::default(),
                );
                page_run.link = Some(Link::Anchor((*bm).clone()));
                p.runs.push(page_run);
                p.resolve(&doc.styles);
                entries.push(Block::Paragraph(p));
            }
            let count = entries.len();
            doc.body.splice(idx..idx + 1, entries);
            idx += count;
        } else {
            idx += 1;
        }
    }
}

// ============================================================================
// Frontmatter parsing
// ============================================================================

fn frontmatter_entries(source: &str) -> impl Iterator<Item = (&str, &str)> {
    let starts = source.split_inclusive('\n').scan(0, |offset, line| {
        let start = *offset;
        *offset += line.len();
        Some((start, line))
    }).filter_map(|(start, line)| {
        if line.starts_with(char::is_whitespace) || line.starts_with('#')
            || line.strip_prefix('-').is_some_and(|rest| rest.starts_with(char::is_whitespace))
        {
            return None;
        }
        let (key, _) = line.split_once(':')?;
        Some((start, key.trim_end()))
    });
    let mut starts = starts.peekable();
    std::iter::from_fn(move || {
        let (start, key) = starts.next()?;
        let end = starts.peek().map_or(source.len(), |(start, _)| *start);
        Some((key, &source[start..end]))
    })
}

fn extract_design_system_name(fm: &str) -> Option<String> {
    for raw_line in fm.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || raw_line.starts_with(char::is_whitespace) {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase().replace('-', "_");
            if key == "design_system" {
                return Some(unquote_yaml(v.trim()));
            }
        }
    }
    None
}

fn is_document_frontmatter_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase().replace('-', "_");
    matches!(
        key.as_str(),
        "title" | "subtitle" | "subject" | "author" | "creator" | "keywords" | "tags" |
        "description" | "summary" | "category" | "company" | "size" | "paper" | "page" |
        "orientation" | "margins" | "margin_top" | "margin_bottom" | "margin_left" |
        "margin_right" | "page_grid" | "page_line_pitch" | "page_char_space_4096pt" |
        "columns" | "column_separator" | "direction" | "text_direction" | "line_numbers" |
        "font" | "font_family" | "east_asian_font" | "font_size" | "style_set" |
        "paragraph_spacing" | "even_and_odd_headers" | "header" | "footer" | "watermark" |
        "page_color" | "track_changes" |
        "page.size" | "page.paper" | "page.orientation" | "page.margins" |
        "page.margins.top" | "page.margins.bottom" | "page.margins.left" | "page.margins.right" |
        "margins.top" | "margins.bottom" | "margins.left" | "margins.right" |
        "page.columns" | "page.column_separator" | "page.direction" | "page.line_numbers" |
        "sensitivity" | "confidentiality" | "classification" | "security_classification" |
        "securityclassification" | "sensitivity_level" | "classification_profile" | "tlp" |
        "classification_tags" | "handling_tags" | "restriction_tags" | "distribution_scope" |
        "scope" | "audience" | "distribution_purpose" | "purpose" | "handling_notice" |
        "handling" | "classification_owner" | "label_owner" | "owner" |
        "classification_contact" | "contact" | "valid_until" | "label_placement" |
        "classification_placement" | "label_on_cover" | "classification_on_cover" |
        "show_label_on_cover" |
        "document_profile" | "indent_paragraphs" | "hanging_indent" | "cover" | "date" |
        "vars_file" | "vars_files" | "target" | "targets" |
        "機密区分" | "秘密度" | "機密レベル" | "分類" | "格付" | "取扱制限" |
        "配布範囲" | "配布先" | "共有範囲" | "配布目的" | "利用目的" | "目的" |
        "取扱注意" | "取扱条件" | "注意事項" | "管理部門" | "文書管理部門" |
        "担当課" | "所管課" | "所属" | "連絡先" | "問合せ先" | "有効期限" | "保管期限"
    )
}

fn apply_frontmatter(fm: &str, doc: &mut FlowDocument, ctx: &mut ParseContext<'_>) {
    crate::ai_disclosure::apply_frontmatter(fm, &mut doc.properties);
    ctx.callout_definitions = frontmatter_entries(fm)
        .find(|(key, _)| key.trim_matches(['"', '\'']) == "x-ibis-blocks")
        .and_then(|(_, source)| serde_saphyr::from_str::<serde_json::Value>(source).ok())
        .and_then(|mut yaml| yaml.as_object_mut()?.remove("x-ibis-blocks"))
        .unwrap_or_default();
    let mut okf_source = false;
    let law_profile = markdown_profile(fm);
    if let Some(profile) = law_profile.as_ref() {
        roundtrip::store_profile(profile.clone(), &mut doc.properties);
    } else {
        let metadata = format!("---\n{fm}---\n");
        if crate::okf::concept("document.md", &metadata).ok().flatten().is_some() {
            roundtrip::store_okf_source(fm, &mut doc.properties);
            okf_source = true;
        }
    }
    if !okf_source {
        let unknown: String = frontmatter_entries(fm)
            .filter(|(key, _)| !is_document_frontmatter_key(key))
            .filter(|(key, _)| !law_profile.as_ref().is_some_and(|profile| {
                frontmatter_entries(profile).any(|(law_key, _)| key == &law_key)
            }))
            .map(|(_, source)| source)
            .collect();
        roundtrip::store_unknown_frontmatter(&unknown, &mut doc.properties);
    }
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    let mut current_section: Option<String> = None;

    for raw_line in fm.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw_line.chars().take_while(|&c| c == ' ' || c == '\t').count();
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase().replace('-', "_");
            let val = unquote_yaml(v.trim());
            if indent == 0 {
                if val.is_empty() {
                    current_section = Some(key);
                } else {
                    current_section = None;
                    if let Some(inner) = val.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                        for part in inner.split(',') {
                            if let Some((ik, iv)) = part.split_once(':') {
                                map.insert(
                                    format!("{key}.{}", ik.trim().to_ascii_lowercase().replace('-', "_")),
                                    unquote_yaml(iv.trim()),
                                );
                            }
                        }
                    }
                    map.insert(key, val);
                }
            } else if let Some(sec) = &current_section {
                map.insert(format!("{sec}.{key}"), val);
            }
        }
    }

    // Document properties
    if let Some(v) = map.get("title") {
        doc.properties.title = Some(v.clone());
    }
    if let Some(v) = map.get("subtitle").or_else(|| map.get("subject")) {
        doc.properties.subject = Some(v.clone());
    }
    if let Some(v) = map.get("author").or_else(|| map.get("creator")) {
        doc.properties.creator = Some(v.clone());
    }
    if let Some(v) = map.get("keywords").or_else(|| map.get("tags")) {
        let cleaned = v.trim_start_matches('[').trim_end_matches(']');
        let joined = cleaned
            .split(',')
            .map(|s| unquote_yaml(s.trim()))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        doc.properties.keywords = (!joined.is_empty()).then_some(joined);
    }
    if let Some(v) = map.get("description").or_else(|| map.get("summary")) {
        doc.properties.description = Some(v.clone());
    }
    if let Some(v) = map.get("category") {
        doc.properties.category = Some(v.clone());
    }
    if let Some(v) = map.get("company") {
        doc.properties.company = Some(v.clone());
    }

    if okf_source {
        okf_metadata::import(fm, &mut doc.properties);
    }

    // Page size & orientation
    if let Some(size_name) = map
        .get("size")
        .or_else(|| map.get("paper"))
        .or_else(|| map.get("page.size"))
        .or_else(|| map.get("page.paper"))
    {
        if let Some((w, h)) = parse_paper_size(size_name) {
            doc.page.size = EmuSize::new(w, h);
        }
    }
    if let Some(orient) = map
        .get("orientation")
        .or_else(|| map.get("page.orientation"))
    {
        let (w, h) = (
            doc.page.size.width.min(doc.page.size.height),
            doc.page.size.width.max(doc.page.size.height),
        );
        match orient.to_ascii_lowercase().as_str() {
            "landscape" | "横" => doc.page.size = EmuSize::new(h, w),
            "portrait" | "縦" => doc.page.size = EmuSize::new(w, h),
            _ => {}
        }
    }

    // Margins
    if let Some(margin_preset) = map.get("margins").or_else(|| map.get("page.margins")) {
        match margin_preset.to_ascii_lowercase().as_str() {
            "narrow" | "狭い" => {
                let m = (12.7 * EMU_PER_MM as f64).round() as Emu;
                doc.page.top = m;
                doc.page.bottom = m;
                doc.page.left = m;
                doc.page.right = m;
            }
            "wide" | "広い" => {
                doc.page.top = (25.4 * EMU_PER_MM as f64).round() as Emu;
                doc.page.bottom = (25.4 * EMU_PER_MM as f64).round() as Emu;
                doc.page.left = (50.8 * EMU_PER_MM as f64).round() as Emu;
                doc.page.right = (50.8 * EMU_PER_MM as f64).round() as Emu;
            }
            "normal" | "標準" => {
                doc.page.top = (35.0 * EMU_PER_MM as f64).round() as Emu;
                doc.page.bottom = (30.0 * EMU_PER_MM as f64).round() as Emu;
                doc.page.left = (30.0 * EMU_PER_MM as f64).round() as Emu;
                doc.page.right = (30.0 * EMU_PER_MM as f64).round() as Emu;
            }
            other => {
                if let Some(emu) = parse_length_emu(other, UnitlessLength::Millimeters) {
                    doc.page.top = emu;
                    doc.page.bottom = emu;
                    doc.page.left = emu;
                    doc.page.right = emu;
                }
            }
        }
    }
    for (keys, field) in [
        (["margins.top", "page.margins.top", "margin_top"], &mut doc.page.top),
        (["margins.bottom", "page.margins.bottom", "margin_bottom"], &mut doc.page.bottom),
        (["margins.left", "page.margins.left", "margin_left"], &mut doc.page.left),
        (["margins.right", "page.margins.right", "margin_right"], &mut doc.page.right),
    ] {
        for k in keys {
            if let Some(v) = map
                .get(k)
                .and_then(|s| parse_length_emu(s, UnitlessLength::Millimeters))
            {
                *field = v;
            }
        }
    }

    if let Some(grid) = map.get("page_grid").and_then(|value| match value.as_str() {
        "default" => Some(ibis_doc_model::DocGridType::Default),
        "lines" => Some(ibis_doc_model::DocGridType::Lines),
        "linesAndChars" => Some(ibis_doc_model::DocGridType::LinesAndChars),
        "snapToChars" => Some(ibis_doc_model::DocGridType::SnapToChars),
        _ => None,
    }) {
        doc.page.doc_grid_type = grid;
        doc.page.line_pitch = map
            .get("page_line_pitch")
            .and_then(|value| parse_length_emu(value, UnitlessLength::Millimeters));
        doc.page.char_space = map.get("page_char_space_4096pt")
            .and_then(|value| value.parse::<i32>().ok()).map(|units| i64::from(units) * 12700 / 4096);
    }

    // Columns
    if let Some(cols) = map
        .get("columns")
        .or_else(|| map.get("page.columns"))
        .and_then(|v| v.parse::<u32>().ok())
    {
        doc.page.columns.count = cols.clamp(1, 12) as u8;
    }
    if let Some(sep) = map
        .get("column_separator")
        .or_else(|| map.get("page.column_separator"))
    {
        doc.page.columns.separator = parse_bool(sep);
    }

    // Text direction (horizontal / vertical)
    if let Some(dir) = map
        .get("direction")
        .or_else(|| map.get("text_direction"))
        .or_else(|| map.get("page.direction"))
    {
        match dir.to_ascii_lowercase().as_str() {
            "vertical" | "tbrl" | "縦書き" => doc.page.direction = CellDirection::TbRl,
            "horizontal" | "lrtb" | "横書き" => doc.page.direction = CellDirection::LrTb,
            _ => {}
        }
    }

    // Line numbers
    if let Some(ln) = map.get("line_numbers").or_else(|| map.get("page.line_numbers")) {
        if parse_bool(ln) || ln.eq_ignore_ascii_case("continuous") || ln.eq_ignore_ascii_case("page") {
            let restart = if ln.eq_ignore_ascii_case("continuous") {
                LineNumberRestart::Continuous
            } else {
                LineNumberRestart::NewPage
            };
            doc.page.line_numbers = Some(LineNumbers {
                start: 1,
                count_by: 1,
                distance: 0,
                restart,
            });
        }
    }

    // Typography & Presets
    if let Some(font) = map.get("font").or_else(|| map.get("font_family")) {
        ctx.styles.defaults_run.font = Some(font.clone());
        ctx.styles.defaults_run.h_ansi_font = Some(font.clone());
        ctx.styles.defaults_run.east_asian_font = Some(font.clone());
        if let Some(normal_id) = ctx.styles.default_paragraph.clone() {
            if let Some(st) = ctx.styles.styles.get_mut(&normal_id) {
                st.run.font = Some(font.clone());
                st.run.h_ansi_font = Some(font.clone());
                st.run.east_asian_font = Some(font.clone());
            }
        }
    }
    if let Some(ea_font) = map.get("east_asian_font") {
        ctx.styles.defaults_run.east_asian_font = Some(ea_font.clone());
        if let Some(normal_id) = ctx.styles.default_paragraph.clone() {
            if let Some(st) = ctx.styles.styles.get_mut(&normal_id) {
                st.run.east_asian_font = Some(ea_font.clone());
            }
        }
    }
    if let Some(fs) = map.get("font_size") {
        let pt = fs.trim_end_matches("pt").trim().parse::<f64>().ok();
        if let Some(pt) = pt.filter(|&p| p >= 4.0 && p <= 144.0) {
            let hp = (pt * 100.0).round() as u32;
            ctx.styles.defaults_run.size = Some(hp);
            ctx.styles.defaults_run.cs_size = Some(hp);
            if let Some(normal_id) = ctx.styles.default_paragraph.clone() {
                if let Some(st) = ctx.styles.styles.get_mut(&normal_id) {
                    st.run.size = Some(hp);
                    st.run.cs_size = Some(hp);
                }
            }
        }
    }
    if let Some(preset_name) = map.get("style_set") {
        let preset = match preset_name.to_ascii_lowercase().replace('-', "_").as_str() {
            "default" | "既定" => Some(StyleSetPreset::Default),
            "casual" | "カジュアル" => Some(StyleSetPreset::Casual),
            "centered" | "中央揃え" => Some(StyleSetPreset::Centered),
            "formal" | "フォーマル" => Some(StyleSetPreset::Formal),
            "elegant" | "エレガント" => Some(StyleSetPreset::Elegant),
            "modern" | "モダン" => Some(StyleSetPreset::Modern),
            "simple" | "シンプル" => Some(StyleSetPreset::Simple),
            "minimalist" | "ミニマリスト" => Some(StyleSetPreset::Minimalist),
            _ => None,
        };
        if let Some(p) = preset {
            p.apply(&mut ctx.styles);
            doc.style_set_preset = Some(p);
        }
    }
    if let Some(spacing_name) = map.get("paragraph_spacing") {
        let preset = match spacing_name.to_ascii_lowercase().replace('-', "_").as_str() {
            "default" | "既定" => Some(ParagraphSpacingPreset::Default),
            "no_space" | "no_paragraph_space" | "none" | "段落間にスペースを入れない" => {
                Some(ParagraphSpacingPreset::NoSpace)
            }
            "compact" | "コンパクト" => Some(ParagraphSpacingPreset::Compact),
            "tight" | "狭い" => Some(ParagraphSpacingPreset::Tight),
            "open" | "開放的" => Some(ParagraphSpacingPreset::Open),
            "relaxed" | "やや広い" => Some(ParagraphSpacingPreset::Relaxed),
            "double" | "2倍" | "広い" => Some(ParagraphSpacingPreset::Double),
            _ => None,
        };
        if let Some(p) = preset {
            let (before, after, line) = p.spacing();
            if let Some(normal_id) = ctx.styles.default_paragraph.clone() {
                if let Some(st) = ctx.styles.styles.get_mut(&normal_id) {
                    st.para.before = Some(before);
                    st.para.after = Some(after);
                    st.para.line = Some(line);
                }
            }
            doc.paragraph_spacing_preset = Some(p);
        }
    }

    // Classification & handling metadata (sensitivity, classification_profile, classification_tags, distribution_scope, etc.)
    let mut fm_class = crate::sensitivity::parse_frontmatter_classification(fm);
    if let Some(ref mut label) = fm_class.label {
        let taxonomy = crate::sensitivity::ClassificationTaxonomy::resolve_for_dir(
            ctx.base_dir,
            label.profile.as_deref(),
        );
        label.resolve_with_taxonomy(&taxonomy);
        label.apply_to_doc_properties(&mut doc.properties);
    }
    let expand_classification = |raw: &str| -> String {
        match fm_class.label.as_ref() {
            Some(label) => label.expand_template(raw),
            None => raw.to_string(),
        }
    };

    // Header & Footer
    if let Some(value) = map.get("even_and_odd_headers") {
        doc.even_and_odd = parse_bool(value);
    }
    let mut has_explicit_header = false;
    if let Some(h) = map.get("header") {
        if !h.is_empty() {
            let expanded = expand_classification(h);
            let p = build_header_footer_paragraph(&expanded, false, ctx);
            doc.header = vec![Block::Paragraph(p)];
            doc.linked[0] = false;
            has_explicit_header = true;
        }
    }
    let mut has_explicit_footer = false;
    if let Some(f) = map.get("footer") {
        if !f.is_empty() {
            let expanded = expand_classification(f);
            let p = build_header_footer_paragraph(&expanded, true, ctx);
            doc.footer = vec![Block::Paragraph(p)];
            doc.linked[1] = false;
            has_explicit_footer = true;
        }
    }

    if let Some(ref label) = fm_class.label {
        use crate::sensitivity::LabelPlacement;
        let placement = fm_class.placement.unwrap_or(LabelPlacement::Auto);
        if placement.renders_visual() {
            let want_header = matches!(
                placement,
                LabelPlacement::Auto
                    | LabelPlacement::Badge
                    | LabelPlacement::Header
                    | LabelPlacement::HeaderAndFooter
            );
            let want_footer = matches!(
                placement,
                LabelPlacement::Footer | LabelPlacement::HeaderAndFooter
            );
            if want_header && !has_explicit_header {
                let p = build_classification_docx_paragraph(label, false, ctx);
                doc.header = vec![Block::Paragraph(p)];
                doc.linked[0] = false;
            }
            if want_footer && !has_explicit_footer {
                let p = build_classification_docx_paragraph(label, true, ctx);
                doc.footer = vec![Block::Paragraph(p)];
                doc.linked[1] = false;
            }
        }
    }

    // Watermark
    if let Some(wm) = map.get("watermark") {
        if !wm.is_empty() {
            let expanded = expand_classification(wm);
            doc.watermark = Some(Watermark {
                text: expanded,
                font: ctx
                    .styles
                    .defaults_run
                    .east_asian_font
                    .clone()
                    .unwrap_or_else(|| "游明朝".to_string()),
                color: Rgb(0xC0C0C0),
                semitransparent: true,
                rotation: -45,
                size: None,
            });
        }
    }

    // Page color
    if let Some(pc) = map.get("page_color").and_then(|s| parse_hex_rgb(s)) {
        doc.page_color = Some(pc);
    }

    // Track changes
    if let Some(tc) = map.get("track_changes") {
        doc.track_changes = parse_bool(tc);
    }

    if let Some(v) = map.get("indent_paragraphs") {
        ctx.indent_paragraphs = Some(parse_bool(v));
    }
    if let Some(v) = map.get("hanging_indent") {
        ctx.hanging_indent = Some(parse_bool(v));
    }
    if let Some(v) = map.get("cover") {
        ctx.cover = parse_bool(v);
    }
    if let Some(v) = map.get("date")
        && !v.is_empty()
    {
        ctx.doc_date = Some(v.clone());
    }
    ctx.has_explicit_footer = has_explicit_footer;

    let profile_name = map
        .get("document_profile")
        .or_else(|| map.get("style_set"))
        .map(|s| s.trim().to_ascii_lowercase().replace('-', "_"));
    if matches!(
        profile_name.as_deref(),
        Some("gov_cabinet" | "cabinet" | "koubunsho" | "公文書" | "閣議決定")
    ) {
        let has_explicit_margins = [
            "margins",
            "page.margins",
            "margins.top",
            "page.margins.top",
            "margin_top",
            "margins.bottom",
            "page.margins.bottom",
            "margin_bottom",
            "margins.left",
            "page.margins.left",
            "margin_left",
            "margins.right",
            "page.margins.right",
            "margin_right",
        ]
        .iter()
        .any(|k| map.contains_key(*k));
        let has_explicit_font = map.contains_key("font") || map.contains_key("font_family");
        let has_explicit_ea_font = map.contains_key("east_asian_font");
        let has_explicit_font_size = map.contains_key("font_size");
        apply_gov_cabinet_profile(
            doc,
            ctx,
            has_explicit_margins,
            has_explicit_font,
            has_explicit_ea_font,
            has_explicit_font_size,
        );
    }
}

#[inline(never)]
fn apply_gov_cabinet_profile(
    doc: &mut FlowDocument,
    ctx: &mut ParseContext<'_>,
    has_explicit_margins: bool,
    has_explicit_font: bool,
    has_explicit_ea_font: bool,
    has_explicit_font_size: bool,
) {
    use ibis_doc_model::{FlowStyle, LineHeight, StyleKind};
    ctx.gov_cabinet = true;
    if !has_explicit_margins {
        let m = (25.0 * EMU_PER_MM as f64).round() as Emu;
        doc.page.top = m;
        doc.page.bottom = m;
        doc.page.left = m;
        doc.page.right = m;
    }

    let mincho = "BIZ UDMincho";
    let gothic = "BIZ UDGothic";
    if !has_explicit_font {
        ctx.styles.defaults_run.font = Some(mincho.to_string());
        ctx.styles.defaults_run.h_ansi_font = Some(mincho.to_string());
    }
    if !has_explicit_font && !has_explicit_ea_font {
        ctx.styles.defaults_run.east_asian_font = Some(mincho.to_string());
    }
    if !has_explicit_font_size {
        ctx.styles.defaults_run.size = Some(1050);
        ctx.styles.defaults_run.cs_size = Some(1050);
    }

    if let Some(normal_id) = ctx.styles.default_paragraph.clone()
        && let Some(st) = ctx.styles.styles.get_mut(&normal_id)
    {
        if !has_explicit_font {
            st.run.font = Some(mincho.to_string());
            st.run.h_ansi_font = Some(mincho.to_string());
        }
        if !has_explicit_font && !has_explicit_ea_font {
            st.run.east_asian_font = Some(mincho.to_string());
        }
        if !has_explicit_font_size {
            st.run.size = Some(1050);
            st.run.cs_size = Some(1050);
        }
        st.run.color = Some(Rgb::BLACK);
        st.para.after = Some(0);
        st.para.line = Some(LineHeight::Auto(276));
    }

    for level in 1u8..=6 {
        let style_id = ctx.ensure_heading_style(level);
        if let Some(st) = ctx.styles.styles.get_mut(&style_id) {
            let size_hp = match level {
                1 => 1400,
                2 => 1200,
                3 => 1100,
                _ => 1050,
            };
            let (before_pt, after_pt) = match level {
                1 => (14, 6),
                2 => (10, 4),
                3 => (8, 2),
                _ => (4, 2),
            };
            st.run.font = Some(gothic.to_string());
            st.run.h_ansi_font = Some(gothic.to_string());
            st.run.east_asian_font = Some(gothic.to_string());
            st.run.bold = Some(true);
            st.run.color = Some(Rgb::BLACK);
            st.run.size = Some(size_hp);
            st.run.cs_size = Some(size_hp);
            st.para.before = Some(before_pt * EMU_PER_PT);
            st.para.after = Some(after_pt * EMU_PER_PT);
            st.para.keep_next = Some(true);
            st.para.keep_lines = Some(true);
        }
    }

    let fn_id = ctx
        .styles
        .paragraph_style_named("footnote text")
        .map(str::to_string)
        .unwrap_or_else(|| "FootnoteText".to_string());
    let fn_style = ctx
        .styles
        .styles
        .entry(fn_id)
        .or_insert_with(|| FlowStyle {
            name: "footnote text".to_string(),
            kind: StyleKind::Paragraph,
            based_on: ctx.styles.default_paragraph.clone(),
            next: None,
            quick: false,
            ui_priority: Some(99),
            auto_update: false,
            conditional: Vec::new(),
            num_id: None,
            para: ParaFormat::default(),
            run: RunFormat::default(),
        });
    fn_style.run.font = Some(mincho.to_string());
    fn_style.run.h_ansi_font = Some(mincho.to_string());
    fn_style.run.east_asian_font = Some(mincho.to_string());
    fn_style.run.size = Some(850);
    fn_style.run.cs_size = Some(850);
    fn_style.run.color = Some(Rgb::BLACK);
    fn_style.para.left = Some(10 * EMU_PER_PT);
    fn_style.para.first_line = Some(-10 * EMU_PER_PT);
    fn_style.para.after = Some(2 * EMU_PER_PT);
}

#[inline(never)]
fn japanese_hanging_indent_emu(text: &str) -> Option<Emu> {
    if text.starts_with("（注）") || text.starts_with("(注)") {
        return Some((31.5 * EMU_PER_PT as f64).round() as Emu);
    }
    let mut chars = text.chars();
    let first = chars.next()?;
    if matches!(first, '○' | '●' | '・' | '※') {
        return Some((10.5 * EMU_PER_PT as f64).round() as Emu);
    }
    if ('①'..='⑳').contains(&first) {
        return Some(16 * EMU_PER_PT);
    }
    if matches!(first, '（' | '(') {
        let mut digit_count = 0usize;
        for ch in chars {
            if ch.is_ascii_digit() || ('０'..='９').contains(&ch) {
                digit_count += 1;
                if digit_count > 3 {
                    break;
                }
            } else if matches!(ch, '）' | ')') && digit_count > 0 {
                return Some(26 * EMU_PER_PT);
            } else {
                break;
            }
        }
    }
    if ('ア'..='ン').contains(&first)
        && let Some(second) = text.chars().nth(1)
        && matches!(second, '　' | ' ')
    {
        return Some(16 * EMU_PER_PT);
    }
    None
}

#[inline(never)]
fn apply_gov_cabinet_indentation(
    blocks: &mut [Block],
    styles: &FlowStyles,
    indent_body: bool,
    hanging: bool,
) {
    let body_indent = (10.5 * EMU_PER_PT as f64).round() as Emu;
    for block in blocks {
        let Block::Paragraph(p) = block else { continue };
        if p.style != styles.default_paragraph
            || p.list.is_some()
            || p.direct.left.is_some()
            || p.direct.first_line.is_some()
            || matches!(p.direct.align, Some(FlowAlign::Center | FlowAlign::Right))
            || p.field_start.is_some()
            || p.field_end
            || p.runs
                .iter()
                .any(|r| matches!(r.kind, FlowRunKind::PageBreak | FlowRunKind::ColumnBreak))
        {
            continue;
        }
        let visible = anchors::visible_text(p);
        let trimmed = visible.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() {
            continue;
        }
        if hanging && let Some(hang) = japanese_hanging_indent_emu(trimmed) {
            p.direct.left = Some(hang);
            p.direct.first_line = Some(-hang);
            p.resolve(styles);
        } else if indent_body
            && !trimmed.starts_with(['　', '[', '(', '（', '<'])
        {
            p.direct.first_line = Some(body_indent);
            p.resolve(styles);
        }
    }
}

#[inline(never)]
fn build_gov_cabinet_cover_blocks(doc: &FlowDocument, ctx: &mut ParseContext<'_>) -> Vec<Block> {
    let Some(title) = doc.properties.title.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    let gothic = "BIZ UDGothic";
    let mut out = Vec::new();
    let make_center_p = |text: &str, size_hp: u32, bold: bool, before_pt: i64, after_pt: i64, ctx: &mut ParseContext<'_>| {
        let mut run = FlowRun::new(FlowRunKind::Text(text.to_string()), FlowRunStyle::default());
        run.format = RunFormat {
            font: Some(gothic.to_string()),
            h_ansi_font: Some(gothic.to_string()),
            east_asian_font: Some(gothic.to_string()),
            bold: bold.then_some(true),
            size: Some(size_hp),
            cs_size: Some(size_hp),
            color: Some(Rgb::BLACK),
            ..RunFormat::default()
        };
        let mut p = FlowParagraph {
            id: ctx.fresh_id(),
            style: ctx.styles.default_paragraph.clone(),
            direct: ParaFormat {
                align: Some(FlowAlign::Center),
                before: Some(before_pt * EMU_PER_PT),
                after: Some(after_pt * EMU_PER_PT),
                ..ParaFormat::default()
            },
            runs: vec![run],
            ..FlowParagraph::default()
        };
        p.resolve(&ctx.styles);
        Block::Paragraph(p)
    };

    out.push(make_center_p(title.trim(), 2000, true, 120, 12, ctx));
    if let Some(sub) = doc.properties.subject.as_deref().filter(|s| !s.trim().is_empty()) {
        out.push(make_center_p(sub.trim(), 1300, false, 6, 18, ctx));
    }
    let doc_date = ctx.doc_date.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if let Some(date) = doc_date {
        out.push(make_center_p(&date, 1100, false, 72, 6, ctx));
    }
    if let Some(author) = doc.properties.creator.as_deref().filter(|s| !s.trim().is_empty()) {
        out.push(make_center_p(author.trim(), 1100, false, 6, 12, ctx));
    }
    let mut pb = FlowParagraph {
        id: ctx.fresh_id(),
        style: ctx.styles.default_paragraph.clone(),
        runs: vec![FlowRun::new(FlowRunKind::PageBreak, FlowRunStyle::default())],
        ..FlowParagraph::default()
    };
    pb.resolve(&ctx.styles);
    out.push(Block::Paragraph(pb));
    out
}

fn build_classification_docx_paragraph(
    label: &crate::sensitivity::SensitivityLabel,
    footer: bool,
    ctx: &mut ParseContext<'_>,
) -> FlowParagraph {
    let style_name = if footer { "footer" } else { "header" };
    let style = ctx
        .styles
        .paragraph_style_named(style_name)
        .map(str::to_string)
        .or_else(|| ctx.styles.default_paragraph.clone());
    let badge_color = label.badge_colors().bg;
    let mut badge_run = FlowRun::new(
        FlowRunKind::Text(format!("[{}]", label.format_badge_text())),
        FlowRunStyle::default(),
    );
    badge_run.format = RunFormat {
        bold: Some(true),
        size: Some(900),
        color: Some(badge_color),
        ..RunFormat::default()
    };
    let mut runs = vec![badge_run];
    if let Some(detail) = label.format_scope_purpose_line() {
        let mut detail_run = FlowRun::new(
            FlowRunKind::Text(format!(" {detail}")),
            FlowRunStyle::default(),
        );
        detail_run.format = RunFormat {
            size: Some(850),
            color: Some(Rgb(0x4B5563)),
            ..RunFormat::default()
        };
        runs.push(detail_run);
    }
    let mut p = FlowParagraph {
        id: ctx.fresh_id(),
        style,
        direct: ParaFormat {
            align: Some(if footer { FlowAlign::Center } else { FlowAlign::Right }),
            ..ParaFormat::default()
        },
        runs,
        ..FlowParagraph::default()
    };
    p.resolve(&ctx.styles);
    p
}

fn build_header_footer_paragraph(
    template: &str,
    footer: bool,
    ctx: &mut ParseContext<'_>,
) -> FlowParagraph {
    let style_name = if footer { "footer" } else { "header" };
    let style = ctx
        .styles
        .paragraph_style_named(style_name)
        .map(str::to_string)
        .or_else(|| ctx.styles.default_paragraph.clone());
    let mut p = FlowParagraph {
        id: ctx.fresh_id(),
        style,
        direct: ParaFormat {
            align: if footer && template.trim() == "{page}" {
                Some(FlowAlign::Center)
            } else {
                None
            },
            ..ParaFormat::default()
        },
        ..FlowParagraph::default()
    };

    let mut rest = template;
    while !rest.is_empty() {
        let next_page = rest.find("{page}");
        let next_file = rest.find("{filename}");
        match (next_page, next_file) {
            (Some(pi), Some(fi)) if fi < pi => {
                if fi > 0 {
                    p.runs.extend(parse_inlines(&rest[..fi], ctx, &RunFormat::default()));
                }
                p.runs.push(FlowRun::new(
                    FlowRunKind::FileName("document.md".into()),
                    FlowRunStyle::default(),
                ));
                rest = &rest[fi + "{filename}".len()..];
            }
            (Some(pi), _) => {
                if pi > 0 {
                    p.runs.extend(parse_inlines(&rest[..pi], ctx, &RunFormat::default()));
                }
                p.runs.push(FlowRun::new(FlowRunKind::PageNumber, FlowRunStyle::default()));
                rest = &rest[pi + "{page}".len()..];
            }
            (None, Some(fi)) => {
                if fi > 0 {
                    p.runs.extend(parse_inlines(&rest[..fi], ctx, &RunFormat::default()));
                }
                p.runs.push(FlowRun::new(
                    FlowRunKind::FileName("document.md".into()),
                    FlowRunStyle::default(),
                ));
                rest = &rest[fi + "{filename}".len()..];
            }
            (None, None) => {
                p.runs.extend(parse_inlines(rest, ctx, &RunFormat::default()));
                break;
            }
        }
    }
    p
}

fn unquote_yaml(s: &str) -> String {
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

fn parse_bool(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "true" | "yes" | "on" | "1"
    )
}

fn parse_paper_size(name: &str) -> Option<(Emu, Emu)> {
    let mm = |w: f64, h: f64| ((w * EMU_PER_MM as f64).round() as Emu, (h * EMU_PER_MM as f64).round() as Emu);
    match name.trim().to_ascii_lowercase().as_str() {
        "a3" => Some(mm(297.0, 420.0)),
        "a4" => Some((11_906 * 635, 16_838 * 635)),
        "a5" => Some(mm(148.0, 210.0)),
        "b4" => Some(mm(257.0, 364.0)),
        "b5" => Some(mm(182.0, 257.0)),
        "letter" => Some((8 * EMU_PER_INCH + EMU_PER_INCH / 2, 11 * EMU_PER_INCH)),
        "legal" => Some((8 * EMU_PER_INCH + EMU_PER_INCH / 2, 14 * EMU_PER_INCH)),
        _ => None,
    }
}

fn parse_hex_rgb(s: &str) -> Option<Rgb> {
    let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        u32::from_str_radix(hex, 16).ok().map(Rgb)
    } else {
        None
    }
}

// ============================================================================
// Block parsing
// ============================================================================

pub(crate) const SECTION_MARKER: &str = "::: section ";
const SECTION_PART_KEYS: [&str; 6] = [
    "header", "footer", "header_first", "footer_first", "header_even", "footer_even",
];

#[inline(never)]
fn tokenize_section_key_values(input: &str) -> Result<Vec<(String, String)>, Error> {
    let mut pairs = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let key_start = i;
        while i < chars.len() && chars[i] != '=' && !chars[i].is_whitespace() {
            i += 1;
        }
        let token: String = chars[key_start..i].iter().collect();
        if i < chars.len() && chars[i] == '=' {
            i += 1;
            let val = if i < chars.len() && (chars[i] == '"' || chars[i] == '\'') {
                let quote = chars[i];
                i += 1;
                let mut buf = String::new();
                let mut closed = false;
                while i < chars.len() {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        i += 1;
                        buf.push(chars[i]);
                    } else if chars[i] == quote {
                        i += 1;
                        closed = true;
                        break;
                    } else {
                        buf.push(chars[i]);
                    }
                    i += 1;
                }
                if !closed {
                    return Err(Error::new("Markdown の section 指定で引用符が閉じていません"));
                }
                buf
            } else {
                let val_start = i;
                while i < chars.len() && !chars[i].is_whitespace() {
                    i += 1;
                }
                chars[val_start..i].iter().collect()
            };
            pairs.push((token.to_ascii_lowercase().replace('-', "_"), val));
        } else if !token.is_empty() {
            let low = token.to_ascii_lowercase();
            match low.as_str() {
                "landscape" | "portrait" => pairs.push(("orientation".to_string(), low)),
                "end" | "next-page" | "continuous" | "next-column" | "odd-page" | "even-page" => {
                    pairs.push(("break".to_string(), low));
                }
                _ => return Err(Error::new("Markdown の section 指定が不正です")),
            }
        }
    }
    Ok(pairs)
}

#[inline(never)]
fn parse_section_key_value_marker(
    input: &str,
    ctx: &mut ParseContext<'_>,
) -> Result<(ibis_doc_model::SectionBreak, ibis_doc_model::SectionSetup), Error> {
    use ibis_doc_model::{PageColumns, SectionBreak, SectionSetup};
    let invalid = || Error::new("Markdown の section 指定が不正です");
    let pairs = tokenize_section_key_values(input)?;
    if pairs.is_empty() {
        return Err(invalid());
    }
    let mut kind = SectionBreak::NextPage;
    let mut section = SectionSetup {
        page: ctx.page,
        ..SectionSetup::default()
    };
    section.page.columns = PageColumns::default();
    section.page.direction = ctx.section_default_direction;
    let mut orientation_arg: Option<String> = None;

    for (key, val) in pairs {
        match key.as_str() {
            "break" => {
                kind = match val.to_ascii_lowercase().as_str() {
                    "end" => SectionBreak::None,
                    "next-page" => SectionBreak::NextPage,
                    "continuous" => SectionBreak::Continuous,
                    "next-column" => SectionBreak::NextColumn,
                    "odd-page" => SectionBreak::OddPage,
                    "even-page" => SectionBreak::EvenPage,
                    _ => return Err(invalid()),
                };
            }
            "paper" | "size" => {
                let (w, h) = parse_paper_size(&val).ok_or_else(invalid)?;
                section.page.size = EmuSize::new(w, h);
            }
            "orientation" => {
                orientation_arg = Some(val);
            }
            "margins" => match val.to_ascii_lowercase().as_str() {
                "narrow" | "狭い" => {
                    let m = (12.7 * EMU_PER_MM as f64).round() as Emu;
                    section.page.top = m;
                    section.page.bottom = m;
                    section.page.left = m;
                    section.page.right = m;
                }
                "wide" | "広い" => {
                    section.page.top = (25.4 * EMU_PER_MM as f64).round() as Emu;
                    section.page.bottom = (25.4 * EMU_PER_MM as f64).round() as Emu;
                    section.page.left = (50.8 * EMU_PER_MM as f64).round() as Emu;
                    section.page.right = (50.8 * EMU_PER_MM as f64).round() as Emu;
                }
                "normal" | "標準" => {
                    section.page.top = (35.0 * EMU_PER_MM as f64).round() as Emu;
                    section.page.bottom = (30.0 * EMU_PER_MM as f64).round() as Emu;
                    section.page.left = (30.0 * EMU_PER_MM as f64).round() as Emu;
                    section.page.right = (30.0 * EMU_PER_MM as f64).round() as Emu;
                }
                other => {
                    let m = parse_length_emu(other, UnitlessLength::Millimeters)
                        .ok_or_else(invalid)?;
                    section.page.top = m;
                    section.page.bottom = m;
                    section.page.left = m;
                    section.page.right = m;
                }
            },
            "margin_top" | "top" => {
                section.page.top =
                    parse_length_emu(&val, UnitlessLength::Millimeters).ok_or_else(invalid)?
            }
            "margin_bottom" | "bottom" => {
                section.page.bottom =
                    parse_length_emu(&val, UnitlessLength::Millimeters).ok_or_else(invalid)?
            }
            "margin_left" | "left" => {
                section.page.left =
                    parse_length_emu(&val, UnitlessLength::Millimeters).ok_or_else(invalid)?
            }
            "margin_right" | "right" => {
                section.page.right =
                    parse_length_emu(&val, UnitlessLength::Millimeters).ok_or_else(invalid)?
            }
            "margin_header" => {
                section.page.header =
                    parse_length_emu(&val, UnitlessLength::Millimeters).ok_or_else(invalid)?
            }
            "margin_footer" => {
                section.page.footer =
                    parse_length_emu(&val, UnitlessLength::Millimeters).ok_or_else(invalid)?
            }
            "margin_gutter" => {
                section.page.gutter =
                    parse_length_emu(&val, UnitlessLength::Millimeters).ok_or_else(invalid)?
            }
            "columns" => {
                let c = val
                    .parse::<usize>()
                    .ok()
                    .filter(|v| (1..=PageColumns::MAX).contains(v))
                    .ok_or_else(invalid)?;
                section.page.columns.count = c as u8;
            }
            "column_gap" => {
                let g = parse_length_emu(&val, UnitlessLength::Millimeters)
                    .filter(|&v| v >= 0)
                    .ok_or_else(invalid)?;
                section.page.columns.space = g;
            }
            "column_separator" => {
                section.page.columns.separator = parse_bool(&val);
            }
            "direction" => {
                section.page.direction = match val.as_str() {
                    "vertical" | "縦書き" => CellDirection::TbRl,
                    "horizontal" | "横書き" => CellDirection::LrTb,
                    name @ ("tbRl" | "tbRlV" | "btLr" | "tbLrV" | "lrTbV" | "lrTb") => {
                        CellDirection::from_section_name(name)
                    }
                    _ => return Err(invalid()),
                };
            }
            "first_page" | "page_number" => {
                section.page.first_page = val.parse::<u32>().map_err(|_| invalid())?;
                section.restart_numbering = true;
            }
            "title_page" | "first_page_different" => {
                section.title_page = parse_bool(&val);
            }
            other => {
                if let Some((part_kind, _)) = ibis_doc_model::PartKind::ALL
                    .into_iter()
                    .zip(SECTION_PART_KEYS)
                    .find(|(_, k)| *k == other)
                {
                    section.parts[part_kind.index()] = Some(vec![Block::Paragraph(
                        build_header_footer_paragraph(&val, part_kind.is_footer(), ctx),
                    )]);
                } else {
                    return Err(invalid());
                }
            }
        }
    }

    if let Some(orient) = orientation_arg {
        let (w, h) = (
            section.page.size.width.min(section.page.size.height),
            section.page.size.width.max(section.page.size.height),
        );
        match orient.to_ascii_lowercase().as_str() {
            "landscape" | "横" => section.page.size = EmuSize::new(h, w),
            "portrait" | "縦" => section.page.size = EmuSize::new(w, h),
            _ => return Err(invalid()),
        }
    }

    Ok((kind, section))
}

fn parse_section_marker(
    input: &str,
    ctx: &mut ParseContext<'_>,
) -> Result<(ibis_doc_model::SectionBreak, ibis_doc_model::SectionSetup), Error> {
    use ibis_doc_model::{PageColumns, SectionBreak, SectionSetup};
    if !input.trim_start().starts_with('{') {
        return parse_section_key_value_marker(input, ctx);
    }
    let invalid = || Error::new("Markdown の section 指定が不正です");
    let data: serde_json::Value = serde_json::from_str(input).map_err(|_| invalid())?;
    let kind = match data["break"].as_str() {
        Some("end") => SectionBreak::None,
        Some("next-page") => SectionBreak::NextPage,
        Some("continuous") => SectionBreak::Continuous,
        Some("next-column") => SectionBreak::NextColumn,
        Some("odd-page") => SectionBreak::OddPage,
        Some("even-page") => SectionBreak::EvenPage,
        _ => return Err(invalid()),
    };
    let mut section = SectionSetup::default();
    section.page.direction = ctx.section_default_direction;
    let twips = |value: &serde_json::Value| value.as_i64()
        .filter(|value| (-31680..=31680).contains(value)).map(|value| value * 635);
    if let Some(size) = data.get("size") {
        let [width, height] = size.as_array().map(Vec::as_slice).ok_or_else(invalid)? else { return Err(invalid()); };
        let size = [width, height].map(|value| twips(value).filter(|value| *value > 0).ok_or_else(invalid));
        let [width, height] = size;
        section.page.size = EmuSize::new(width?, height?);
    }
    if let Some(margins) = data.get("margins") {
        let [top, right, bottom, left, header, footer, gutter] = margins.as_array().map(Vec::as_slice).ok_or_else(invalid)? else { return Err(invalid()); };
        section.page.top = twips(top).ok_or_else(invalid)?;
        section.page.right = twips(right).ok_or_else(invalid)?;
        section.page.bottom = twips(bottom).ok_or_else(invalid)?;
        section.page.left = twips(left).ok_or_else(invalid)?;
        section.page.header = twips(header).ok_or_else(invalid)?;
        section.page.footer = twips(footer).ok_or_else(invalid)?;
        section.page.gutter = twips(gutter).ok_or_else(invalid)?;
    }
    if let Some(count) = data.get("columns") {
        section.page.columns.count = count.as_u64().filter(|value| (1..=PageColumns::MAX as u64).contains(value))
            .ok_or_else(invalid)? as u8;
    }
    if let Some(gap) = data.get("column_gap") {
        section.page.columns.space = twips(gap).filter(|value| *value >= 0).ok_or_else(invalid)?;
    }
    if let Some(separator) = data.get("column_separator") {
        section.page.columns.separator = separator.as_bool().ok_or_else(invalid)?;
    }
    if let Some(direction) = data.get("direction") {
        section.page.direction = match direction.as_str() {
            Some("vertical") => CellDirection::TbRl,
            Some("horizontal") => CellDirection::LrTb,
            Some(name @ ("tbRl" | "tbRlV" | "btLr" | "tbLrV" | "lrTbV" | "lrTb")) =>
                CellDirection::from_section_name(name),
            _ => return Err(invalid()),
        };
    }
    if let Some(first_page) = data.get("first_page") {
        section.page.first_page = first_page.as_u64().and_then(|value| u32::try_from(value).ok()).ok_or_else(invalid)?;
        section.restart_numbering = true;
    }
    if let Some(value) = data.get("title_page") {
        section.title_page = value.as_bool().ok_or_else(invalid)?;
    }
    for (kind, key) in ibis_doc_model::PartKind::ALL.into_iter().zip(SECTION_PART_KEYS) {
        if let Some(part) = data.get(key) {
            let text = part.as_str().ok_or_else(invalid)?;
            section.parts[kind.index()] = Some(vec![Block::Paragraph(build_header_footer_paragraph(text, kind.is_footer(), ctx))]);
        }
    }
    Ok((kind, section))
}

fn write_section_marker(
    out: &mut String,
    kind: ibis_doc_model::SectionBreak,
    page: &PageSetup,
    restart_numbering: bool,
    title_page: bool,
    parts: [Option<&[Block]>; 6],
) {
    use ibis_doc_model::SectionBreak;
    let kind = match kind {
        SectionBreak::None => "end",
        SectionBreak::NextPage => "next-page",
        SectionBreak::Continuous => "continuous",
        SectionBreak::NextColumn => "next-column",
        SectionBreak::OddPage => "odd-page",
        SectionBreak::EvenPage => "even-page",
    };
    let mut data = serde_json::json!({
        "break": kind,
        "size": [page.size.width / 635, page.size.height / 635],
        "margins": ([page.top, page.right, page.bottom, page.left, page.header, page.footer, page.gutter]
            .map(|value| value / 635)),
        "columns": page.columns.count,
        "column_gap": page.columns.space / 635,
        "column_separator": page.columns.separator,
    });
    data["direction"] = match page.direction {
        CellDirection::TbRl => "vertical",
        CellDirection::LrTb => "horizontal",
        other => other.name(),
    }.into();
    if restart_numbering {
        data["first_page"] = page.first_page.into();
    }
    if title_page {
        data["title_page"] = true.into();
    }
    for (key, blocks) in SECTION_PART_KEYS.into_iter().zip(parts) {
        if let Some(blocks) = blocks {
            data[key] = serialize_header_footer(blocks).into();
        }
    }
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
    out.push_str(SECTION_MARKER);
    out.push_str(&data.to_string());
    out.push_str("\n\n");
}

fn note_body_line(line: &str) -> Option<&str> {
    line.strip_prefix("    ").or_else(|| line.strip_prefix('\t'))
}

fn myst_heading_target<'a>(lines: &[&'a str], index: usize) -> Option<&'a str> {
    let target = myst::target(lines[index].trim())?;
    let (_, heading) = parse_atx_heading(lines.get(index + 1)?.trim())?;
    strip_trailing_block_attrs(heading).1.id.is_none().then_some(target)
}

fn document_block_field(line: &str) -> Option<String> {
    if matches!(line, "[TOC]" | "::: toc") {
        Some(r#"TOC \o "1-3" \h \z \u"#.to_owned())
    } else if let Some(rest) = line
        .strip_prefix("::: toc")
        .or_else(|| line.strip_prefix("[TOC").and_then(|s| s.strip_suffix(']')))
        && rest.starts_with(char::is_whitespace)
    {
        let mut depth = None;
        for tok in rest.split_whitespace() {
            if let Some(val) = tok.strip_prefix("depth=")
                && let Ok(d) = val.parse::<u8>()
                && (1..=6).contains(&d)
            {
                depth = Some(d);
            }
        }
        depth.map(|d| format!(r#"TOC \o "1-{d}" \h \z \u"#))
    } else {
        markdown_bibliography_field(line)
    }
}

fn append_myst_figure(
    figure: myst::Figure<'_>,
    blocks: &mut Vec<Block>,
    ctx: &mut ParseContext<'_>,
) -> bool {
    let runs = parse_inlines(&figure.image, ctx, &RunFormat::default());
    if !matches!(runs.as_slice(), [run] if matches!(run.kind, FlowRunKind::Picture { .. })) {
        return false;
    }
    let mut picture = FlowParagraph {
        id: ctx.fresh_id(),
        style: ctx.styles.default_paragraph.clone(),
        runs,
        direct: ParaFormat { align: figure.align, ..ParaFormat::default() },
        ..FlowParagraph::default()
    };
    let mut caption = (!figure.caption.is_empty()).then(|| FlowParagraph {
        id: ctx.fresh_id(),
        style: ctx.styles.default_paragraph.clone(),
        runs: parse_inlines(&figure.caption, ctx, &RunFormat::default()),
        direct: ParaFormat { align: figure.align, ..ParaFormat::default() },
        ..FlowParagraph::default()
    });
    if let Some(label) = figure.label {
        caption.as_mut().unwrap_or(&mut picture).bookmarks.push(label.into());
    }
    picture.resolve(&ctx.styles);
    blocks.push(Block::Paragraph(picture));
    if let Some(mut caption) = caption {
        caption.resolve(&ctx.styles);
        blocks.push(Block::Paragraph(caption));
    }
    true
}

#[derive(Clone, Copy)]
struct QuotedList {
    offset: usize,
    start: Option<u32>,
    level: u32,
}

fn needs_markdown_list_spec(raw: &str, item: &ListMarker<'_>, spec: &QuotedList) -> bool {
    item.delimiter == ')' || spec.start == Some(0)
        || u32::from(item.level) != spec.level
        || markdown_indent(raw) != spec.level as usize * 2
}

fn markdown_indent(line: &str) -> usize {
    line.bytes().take_while(|byte| matches!(byte, b' ' | b'\t')).fold(0, |column, byte| {
        if byte == b'\t' { column + 4 - column % 4 } else { column + 1 }
    })
}

const MARKDOWN_QUOTED_LIST_STYLE: &str = "IbisMarkdownQuotedList";

fn markdown_quoted_list_style(style: Option<&str>) -> Option<(usize, char, bool)> {
    let data = style?.strip_prefix(MARKDOWN_QUOTED_LIST_STYLE)?;
    let (indent, rest) = data.split_once('-')?;
    let (marker, blank) = rest.split_once('-')?;
    let indent = indent.parse().ok()?;
    let marker = char::from_u32(marker.parse().ok()?)?;
    (indent <= 64 && matches!(marker, '-' | '+' | '*' | '.' | ')') && matches!(blank, "0" | "1"))
        .then_some((indent, marker, blank == "1"))
}

enum MarkdownContinuation<'a> {
    Paragraph { indent: usize },
    Heading { indent: usize, level: u8, column: usize, starts_item: bool },
    Reference { indent: usize },
    Code { indent: Option<usize>, starts_item: bool, text: String, info: &'a str },
    Html { item: Option<(usize, bool, String)> },
    Quote,
    ItemQuote { item_line: usize, indent: usize, start_column: usize },
    ItemTable { indent: usize, first_content: bool, first_column: usize },
}

// Use CommonMark's container boundaries to distinguish paragraphs and code
// belonging to an item from ordinary indentation outside that item.
fn markdown_continuations<'a>(
    text: &'a str,
    lines: &[&'a str],
    list_items: &mut HashMap<usize, QuotedList>,
    in_quote: bool,
    item_paragraph_ends: &mut HashMap<usize, usize>,
) -> HashMap<usize, (usize, MarkdownContinuation<'a>)> {
    use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

    let mut blocks = HashMap::new();
    if !in_quote && !lines.iter().any(|line| line.starts_with([' ', '\t', '<', '>', '[']) || line.contains('>') || parse_list_marker(line).is_some()) {
        return blocks;
    }

    let line_starts: Vec<_> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let mut parents = Vec::new();
    let mut code = None;
    let mut html = None;
    let mut heading_ends = HashMap::new();
    let parser = Parser::new_ext(text, Options::ENABLE_TABLES | Options::ENABLE_FOOTNOTES);
    let reference_lines: BTreeMap<_, _> = parser.reference_definitions().iter().filter_map(|(_, definition)| {
        let span = &definition.span;
        let first = line_starts.partition_point(|&start| start <= span.start) - 1;
        let next = line_starts.partition_point(|&start| start < span.end);
        (first < next).then_some((first, (next, span.start - line_starts[first])))
    }).collect();
    for (&first, &(next, column)) in &reference_lines {
        if column <= 3 && (next > first + 1 || lines.get(next).is_some_and(|line| !line.trim().is_empty())) {
            blocks.insert(first, (next, MarkdownContinuation::Reference { indent: 0 }));
        }
    }
    for (event, span) in parser.into_offset_iter() {
        match event {
            Event::Start(tag) => {
                let first = line_starts.partition_point(|&start| start <= span.start) - 1;
                let next = line_starts.partition_point(|&start| start < span.end);
                let item_start = match parents.last() {
                    Some((TagEnd::Item, item, _)) => *item,
                    _ => None,
                };
                let item = item_start;
                let follows_empty_marker = |item_line: usize| first == item_line + 1
                    && parse_list_marker(lines[item_line]).is_some_and(|marker| marker.text.trim().is_empty());
                let continuation_indent = item
                    .filter(|&(item_line, _)| first > item_line && lines[first].starts_with([' ', '\t']))
                    .map(|(_, indent)| indent);
                match &tag {
                    Tag::BlockQuote(_) if parents.is_empty() => {
                        blocks.insert(first, (next, MarkdownContinuation::Quote));
                    }
                    Tag::BlockQuote(_) if let Some((item_line, _)) = item_start
                        && let Some(marker) = parse_list_marker(lines[item_line])
                        && marker.task_checked.is_none() =>
                    {
                        let indent = markdown_item_content_indent(lines[item_line], &marker);
                        if indent <= 64 {
                            blocks.insert(first, (next, MarkdownContinuation::ItemQuote {
                                item_line, indent, start_column: span.start - line_starts[first],
                            }));
                        }
                    }
                    Tag::Table(_) if parents.is_empty() && in_quote => {
                        blocks.insert(first, (next, MarkdownContinuation::ItemTable {
                            indent: 0, first_content: false, first_column: 0,
                        }));
                    }
                    Tag::Table(_) if let Some((item_line, _)) = item_start
                        && let Some(marker) = parse_list_marker(lines[item_line]) =>
                    {
                        let indent = markdown_item_content_indent(lines[item_line], &marker);
                        if (2..=64).contains(&indent) {
                            let first_content = first == item_line || (first == item_line + 1 && marker.text.trim().is_empty());
                            let first_column = if first == item_line { span.start - line_starts[first] } else { 0 };
                            blocks.insert(first, (next, MarkdownContinuation::ItemTable { indent, first_content, first_column }));
                        }
                    }
                    Tag::HtmlBlock if parents.is_empty() && is_preserved_html_block(lines[first]) => {
                        blocks.insert(first, (next, MarkdownContinuation::Html { item: None }));
                    }
                    Tag::HtmlBlock if is_preserved_html_block(&text[span.start..span.end])
                        && let Some((item_line, indent)) = item =>
                    {
                        html = Some((first, next, indent, first == item_line, String::new()));
                    }
                    Tag::Paragraph if let Some((item_line, _)) = item
                        && (item_line == first || follows_empty_marker(item_line)) =>
                    {
                        item_paragraph_ends.insert(item_line, next);
                    }
                    Tag::Paragraph if let Some(indent) = continuation_indent => {
                        blocks.insert(first, (next, MarkdownContinuation::Paragraph { indent }));
                    }
                    Tag::Heading { level, .. } if let Some((item_line, indent)) = item => {
                        let starts_item = first == item_line || follows_empty_marker(item_line);
                        let line = if starts_item { item_line } else { first };
                        let column = span.start - line_starts[first];
                        blocks.insert(line, (next, MarkdownContinuation::Heading {
                            indent, level: *level as u8, column, starts_item,
                        }));
                        heading_ends.insert(item_line, (next, indent));
                    }
                    Tag::CodeBlock(kind) => {
                        let first_item_block = item.filter(|&(item_line, _)| first == item_line || follows_empty_marker(item_line));
                        let details = match kind {
                            CodeBlockKind::Indented if parents.is_empty() => Some((None, "")),
                            CodeBlockKind::Indented => first_item_block.map(|(_, indent)| indent)
                                .or(continuation_indent).map(|indent| (Some(indent), "")),
                            CodeBlockKind::Fenced(_) => item.and_then(|(item_line, indent)| {
                                let fence = &text[span.start..line_starts.get(first + 1).copied().unwrap_or(text.len())];
                                let (_, info) = opening_fence(fence.trim_end())?;
                                (ordinary_code_fence(info) && (first == item_line || continuation_indent.is_some()))
                                    .then_some((Some(indent), info))
                            }),
                        };
                        if let Some((indent, info)) = details {
                            let line = first_item_block.map_or(first, |(item_line, _)| item_line);
                            code = Some((line, next, indent, first_item_block.is_some(), info, String::new()));
                        }
                    }
                    _ => {}
                }
                let list_spec = match tag {
                    Tag::List(start) if parents.iter().all(|(tag, _, _)| matches!(tag, TagEnd::List(_) | TagEnd::Item)) => {
                        Some(QuotedList {
                            offset: span.start,
                            start: start.map(|n| n as u32),
                            level: parents.iter().filter(|(tag, _, _)| matches!(tag, TagEnd::List(_))).count().min(8) as u32,
                        })
                    }
                    _ => None,
                };
                if matches!(tag, Tag::Item)
                    && let Some((TagEnd::List(_), _, Some(spec))) = parents.last()
                {
                    list_items.entry(first).or_insert(*spec);
                }
                let item = if matches!(tag, Tag::Item)
                    && parents.iter().all(|(tag, _, _)| matches!(tag, TagEnd::List(_) | TagEnd::Item))
                {
                    parse_list_marker(lines[first]).map(|item| {
                            let indent = if item.task_checked.is_some() {
                                2
                            } else {
                                markdown_item_content_indent(lines[first], &item)
                            };
                            (first, indent)
                        })
                } else {
                    None
                };
                if let Some((item_line, indent)) = item {
                    for (&line, &(end, column)) in reference_lines.range(item_line + 1..next) {
                        if column >= indent && end <= next {
                            blocks.insert(line, (end, MarkdownContinuation::Reference { indent }));
                        }
                    }
                }
                parents.push((tag.to_end(), item, list_spec));
            }
            Event::SoftBreak | Event::HardBreak if let Some((TagEnd::Item, Some((item_line, _)), _)) = parents.last() => {
                let next = line_starts.partition_point(|&start| start <= span.end);
                item_paragraph_ends.insert(*item_line, next.min(lines.len()));
            }
            Event::Text(text) => {
                if let Some((TagEnd::Item, Some((item_line, _)), _)) = parents.last()
                    && let Some(&(first, indent)) = heading_ends.get(item_line)
                    && line_starts.get(first).is_some_and(|&start| span.start >= start)
                {
                    let line = line_starts.partition_point(|&start| start <= span.start) - 1;
                    if lines[line].starts_with([' ', '\t']) {
                        blocks.entry(line).or_insert((line + 1, MarkdownContinuation::Paragraph { indent }));
                    }
                }
                if let Some((TagEnd::Item, Some((item_line, _)), _)) = parents.last()
                    && parse_list_marker(lines[*item_line]).is_some_and(|marker| marker.text.trim().is_empty())
                    && line_starts.get(*item_line + 1).is_some_and(|&start| span.start >= start)
                {
                    let next = line_starts.partition_point(|&start| start < span.end).min(lines.len());
                    item_paragraph_ends.entry(*item_line).and_modify(|end| *end = (*end).max(next)).or_insert(next);
                }
                if let Some((_, _, _, _, _, content)) = &mut code {
                    content.push_str(&text);
                }
                if let Some((_, _, _, _, content)) = &mut html {
                    content.push_str(&text);
                }
            }
            Event::Html(text) => {
                if let Some((_, _, _, _, content)) = &mut html {
                    content.push_str(&text);
                }
            }
            Event::End(tag) => {
                parents.pop();
                if tag == TagEnd::HtmlBlock && let Some((first, next, indent, starts_item, mut text)) = html.take() {
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    blocks.insert(first, (next, MarkdownContinuation::Html { item: Some((indent, starts_item, text)) }));
                }
                if tag == TagEnd::CodeBlock && let Some((first, next, indent, starts_item, info, mut text)) = code.take() {
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    blocks.insert(first, (next, MarkdownContinuation::Code { indent, starts_item, text, info }));
                }
            }
            _ => {}
        }
    }
    blocks
}

const MARKDOWN_HTML_BLOCK_STYLE: &str = "IbisMarkdownHtmlBlock";
const MARKDOWN_REFERENCE_BLOCK_STYLE: &str = "IbisMarkdownReferenceBlock";
const MARKDOWN_HTML_LIST_ITEM_STYLE: &str = "IbisMarkdownHtmlListItem";
const MARKDOWN_HTML_LIST_ITEM_BLANK_STYLE: &str = "IbisMarkdownHtmlListItemBlankBefore";

fn is_preserved_html_block(line: &str) -> bool {
    let Some(tag) = line.trim_start().strip_prefix('<') else {
        return false;
    };
    if let Some(comment) = tag.strip_prefix("!--") {
        let comment = comment.trim_start();
        return !["fixed-layout-", "pptx-", "xlsx-", "docx-", "ibis-law-", "nested-table:",
            "colspan:", "vmerge:", "pagebreak -->", "columnbreak -->", "/docx-size"]
            .iter().any(|prefix| comment.starts_with(prefix));
    }
    true
}

fn markdown_html_boundaries(style: Option<&str>) -> Option<u8> {
    let suffix = style?.strip_prefix(MARKDOWN_HTML_BLOCK_STYLE)?;
    if suffix.is_empty() {
        Some(0)
    } else {
        suffix.strip_prefix('-')?.parse().ok().filter(|flags| *flags <= 3)
    }
}

fn tight_markdown_html_boundary(current: Option<&str>, next: Option<&str>) -> bool {
    markdown_html_boundaries(current).is_some_and(|flags| flags & 2 != 0)
        || markdown_html_boundaries(next).is_some_and(|flags| flags & 1 != 0)
}

fn build_html_block(source: &str, flags: u8, ctx: &mut ParseContext<'_>) -> Block {
    let style = if flags == 0 {
        MARKDOWN_HTML_BLOCK_STYLE.to_owned()
    } else {
        format!("{MARKDOWN_HTML_BLOCK_STYLE}-{flags}")
    };
    build_markdown_source_block(source, &style, "Markdown HTML source", ctx)
}

fn build_markdown_source_block(source: &str, style: &str, name: &str, ctx: &mut ParseContext<'_>) -> Block {
    let id = style.to_owned();
    ctx.styles.styles.entry(id.clone()).or_insert_with(|| FlowStyle {
        name: name.to_owned(),
        kind: StyleKind::Paragraph,
        based_on: ctx.styles.default_paragraph.clone(),
        next: ctx.styles.default_paragraph.clone(),
        ..FlowStyle::default()
    });
    let Block::Paragraph(mut paragraph) = build_code_block(source, ctx) else {
        unreachable!("code blocks are paragraphs");
    };
    paragraph.style = Some(id);
    paragraph.resolve(&ctx.styles);
    Block::Paragraph(paragraph)
}

const MARKDOWN_LIST_CONTINUATION_STYLE: &str = "IbisMarkdownListContinuation";

fn markdown_continuation_style(style: Option<&str>) -> Option<(usize, Option<&str>, Option<bool>, Option<bool>)> {
    let encoded = style?.strip_prefix(MARKDOWN_LIST_CONTINUATION_STYLE)?;
    let (encoded, tight) = if let Some(base) = encoded.strip_suffix("-Tight") {
        (base, Some(true))
    } else if let Some(base) = encoded.strip_suffix("-Loose") {
        (base, Some(false))
    } else {
        (encoded, None)
    };
    let (encoded, first) = if let Some(base) = encoded.strip_suffix("-FirstBlank") {
        (base, Some(true))
    } else if let Some(base) = encoded.strip_suffix("-First") {
        (base, Some(false))
    } else {
        (encoded, None)
    };
    let (indent, code_style) = encoded.split_once('-')
        .map_or((encoded, None), |(indent, code_style)| (indent, Some(code_style)));
    let indent = indent.parse().ok()?;
    (2..=64).contains(&indent).then_some((indent, code_style, first, tight))
}

fn apply_markdown_continuation(
    paragraph: &mut FlowParagraph,
    indent: usize,
    info: &str,
    first: Option<bool>,
    tight: bool,
    ctx: &mut ParseContext<'_>,
) {
    let mut id = format!("{MARKDOWN_LIST_CONTINUATION_STYLE}{indent}");
    let base_style = ctx.code_language_style(info).or_else(|| paragraph.style.clone());
    if let Some(style) = &base_style {
        id.push('-');
        id.push_str(style);
    }
    if let Some(blank_before) = first {
        id.push_str(if blank_before { "-FirstBlank" } else { "-First" });
    }
    if first.is_none() {
        id.push_str(if tight { "-Tight" } else { "-Loose" });
    }
    ctx.styles.styles.entry(id.clone()).or_insert_with(|| FlowStyle {
        name: match base_style.as_deref() {
            Some(MARKDOWN_HTML_BLOCK_STYLE) => format!("Markdown list continuation ({indent}, HTML)"),
            style => markdown_code_language(style).map_or_else(
                || format!("Markdown list continuation ({indent})"),
                |lang| format!("Markdown list continuation ({indent}, {lang})"),
            ),
        },
        kind: StyleKind::Paragraph,
        based_on: base_style.or_else(|| ctx.styles.default_paragraph.clone()),
        next: ctx.styles.default_paragraph.clone(),
        ..FlowStyle::default()
    });
    paragraph.style = Some(id);
    paragraph.direct.left = Some(indent as i64 * 9 * EMU_PER_PT);
}

const MARKDOWN_ITEM_QUOTE_STYLE: &str = "IbisMarkdownItemQuote";

fn markdown_item_quote_style(style: Option<&str>) -> Option<(usize, bool, bool, &str)> {
    let encoded = style?.strip_prefix(MARKDOWN_ITEM_QUOTE_STYLE)?;
    let (indent, rest) = encoded.split_once('-')?;
    let (flags, base) = rest.split_once('-')?;
    let indent = indent.parse().ok()?;
    let flags: u8 = flags.parse().ok()?;
    (indent <= 64 && flags <= 3 && markdown_quote_style(Some(base)).is_some())
        .then_some((indent, flags & 1 != 0, flags & 2 != 0, base))
}

fn markdown_item_content_indent(raw: &str, marker: &ListMarker<'_>) -> usize {
    let content = marker.text.trim_start_matches([' ', '\t']);
    let prefix = &raw[..raw.len() - content.len()];
    let marker_end = prefix.trim_end_matches([' ', '\t']).len();
    let column = |text: &str| {
        text.bytes().fold(0, |column, byte| {
            if byte == b'\t' { column + 4 - column % 4 } else { column + 1 }
        })
    };
    let marker_column = column(&prefix[..marker_end]);
    let content_column = column(prefix);
    // Five or more columns after the marker begin indented code. Only
    // the first column belongs to the item's continuation indentation.
    if content.is_empty() || content_column > marker_column + 4 {
        marker_column + 1
    } else {
        content_column
    }
}

const MARKDOWN_ITEM_TABLE_STYLE: &str = "IbisMarkdownListTable";

fn markdown_item_table_style(table: &FlowTable) -> Option<(usize, bool)> {
    markdown_item_table_style_id(&table.style.as_ref()?.id)
}

fn markdown_item_table_style_id(style: &str) -> Option<(usize, bool)> {
    let id = style.strip_prefix(MARKDOWN_ITEM_TABLE_STYLE)?;
    let (indent, first) = id.strip_suffix("First").map_or((id, false), |indent| (indent, true));
    let indent = indent.parse().ok()?;
    (2..=64).contains(&indent).then_some((indent, first))
}

fn starts_item_table(block: &Block) -> bool {
    matches!(block, Block::Table(table) if matches!(markdown_item_table_style(table), Some((_, true))))
}

fn strip_list_item_indent(line: &str, indent: usize) -> &str {
    let mut column = 0;
    let mut bytes = 0;
    for byte in line.bytes() {
        if column >= indent {
            break;
        }
        match byte {
            b' ' => column += 1,
            b'\t' => column += 4 - column % 4,
            _ => break,
        }
        bytes += 1;
    }
    &line[bytes..]
}

fn markdown_quote_line(line: &str, fenced: bool) -> std::borrow::Cow<'_, str> {
    if let Some(after_marker) = line.trim_start().strip_prefix('>') {
        let marker_end = markdown_indent(line) + 1;
        if fenced {
            if let Some(rest) = after_marker.strip_prefix('\t') {
                return format!("{}{rest}", " ".repeat(3 - marker_end % 4)).into();
            }
            return after_marker.strip_prefix(' ').unwrap_or(after_marker).into();
        }
        let content = after_marker.trim_start_matches([' ', '\t']);
        let whitespace = &after_marker[..after_marker.len() - content.len()];
        if whitespace.contains('\t') {
            // The optional space after > can consume only one column of a tab.
            let mut column = marker_end;
            let mut consumed = 0;
            // Keep tabs beyond the four columns of code indentation literal.
            for byte in whitespace.bytes() {
                column += if byte == b'\t' { 4 - column % 4 } else { 1 };
                consumed += 1;
                if column >= marker_end + 5 {
                    break;
                }
            }
            return format!("{}{}", " ".repeat(column - marker_end - 1), &after_marker[consumed..]).into();
        }
        return after_marker.strip_prefix(' ').unwrap_or(after_marker).into();
    }
    if !fenced && parse_setext_underline(line).is_some() {
        // The container parser admitted this as a lazy continuation. Once we
        // add the quote marker back, it must stay literal paragraph text.
        let text = line.trim_start_matches(' ');
        let indent = &line[..line.len() - text.len()];
        return format!("{indent}\\{text}").into();
    }
    line.into()
}

fn markdown_quote_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<std::borrow::Cow<'a, str>> {
    let mut fence = None::<String>;
    lines.into_iter().map(|source| {
        let line = markdown_quote_line(source, fence.is_some());
        if markdown_indent(&line) <= 3 {
            let trimmed = line.trim_start();
            if let Some(marker) = &fence {
                if closes_fence(trimmed, marker) {
                    fence = None;
                }
            } else if let Some((marker, _)) = opening_fence(trimmed) {
                fence = Some(marker.to_owned());
            }
        }
        line
    }).collect()
}

fn parse_blocks(
    body_text: &str,
    ctx: &mut ParseContext<'_>,
    footnote_defs: &mut HashMap<String, String>,
) -> Result<Vec<Block>, Error> {
    parse_blocks_with_lines(body_text, ctx, footnote_defs, None)
}

fn parse_blocks_with_lines(
    body_text: &str,
    ctx: &mut ParseContext<'_>,
    footnote_defs: &mut HashMap<String, String>,
    block_lines: Option<&mut Vec<std::ops::Range<usize>>>,
) -> Result<Vec<Block>, Error> {
    let mut blocks = parse_blocks_at_quote_depth(body_text, ctx, footnote_defs, 0, block_lines)?;
    if !ctx.pending_plantuml.is_empty() {
        render_plantuml_in_sections(&mut blocks, ctx);
    }
    Ok(blocks)
}

fn parse_blocks_at_quote_depth(
    body_text: &str,
    ctx: &mut ParseContext<'_>,
    footnote_defs: &mut HashMap<String, String>,
    quote_depth: usize,
    mut block_lines: Option<&mut Vec<std::ops::Range<usize>>>,
) -> Result<Vec<Block>, Error> {
    let lines: Vec<&str> = body_text.lines().collect();
    let mut quoted_items = HashMap::new();
    let mut quoted_numbering = HashMap::new();
    let mut item_paragraph_ends = HashMap::new();
    let mut continuations = markdown_continuations(body_text, &lines, &mut quoted_items, quote_depth > 0, &mut item_paragraph_ends);
    let mut blocks: Vec<Block> = Vec::new();
    let mut i = 0;
    let mut last_start_line = 0usize;
    let mut last_block_len = 0usize;
    let mut pending_table_opts: Option<TableCommentOptions> = None;

    while i < lines.len() {
        if let Some(spans) = block_lines.as_deref_mut()
            && blocks.len() > last_block_len
        {
            spans.resize(blocks.len(), last_start_line..i);
            last_block_len = blocks.len();
        }
        last_start_line = i;
        let raw = lines[i];
        let trimmed = raw.trim();

        // Skip empty lines
        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        if let Some(opts) = parse_table_comment_directive(trimmed) {
            pending_table_opts = Some(opts);
            i += 1;
            continue;
        }
        let current_table_opts = pending_table_opts.take();

        let mut quote_end = None;
        if let Some((next, MarkdownContinuation::Quote)) = continuations.get(&i) {
            quote_end = Some(*next);
            continuations.remove(&i);
        }
        if let Some((next, MarkdownContinuation::ItemQuote { item_line, indent, start_column })) = continuations.get(&i) {
            let (next, item_line, indent, start_column) = (*next, *item_line, *indent, *start_column);
            continuations.remove(&i);
            let starts_item = i == item_line;
            let blank_before = i > 0 && lines[i - 1].trim().is_empty();
            let quote_lines = markdown_quote_lines(std::iter::once(&raw[start_column..])
                .chain(lines[i + 1..next].iter().map(|line| strip_list_item_indent(line, indent))));
            let quote_lines = quote_lines.iter().map(|line| line.as_ref()).collect::<Vec<_>>();
            if let Some(mut quoted) = parse_structured_quote(&quote_lines, ctx, footnote_defs, quote_depth.max(1), None)? {
                let list = if starts_item && let Some(item) = parse_list_marker(raw) {
                    if let Some(spec) = quoted_items.get(&i) {
                        let num_id = *quoted_numbering.entry(spec.offset).or_insert_with(|| ctx.new_quoted_list(*spec));
                        Some(ListRef { num_id, level: spec.level })
                    } else {
                        let num_id = if item.ordered { ctx.ordered_list_for(&item, &blocks) } else { ctx.ensure_bullet_list() };
                        Some(ListRef { num_id, level: u32::from(item.level) })
                    }
                } else {
                    None
                };
                let table_first = matches!(quoted.first(), Some(Block::Table(_)));
                if table_first && let Some(list) = list {
                    let mut paragraph = FlowParagraph {
                        id: ctx.fresh_id(),
                        style: ctx.styles.default_paragraph.clone(),
                        direct: ParaFormat {
                            num_id: Some(list.num_id),
                            level: Some(list.level),
                            ..ParaFormat::default()
                        },
                        ..FlowParagraph::default()
                    };
                    paragraph.resolve(&ctx.styles);
                    blocks.push(Block::Paragraph(paragraph));
                }
                for (index, block) in quoted.iter_mut().enumerate() {
                    let kind = if matches!(block, Block::Table(_)) { StyleKind::Table } else { StyleKind::Paragraph };
                    let base = block_markdown_style(block).unwrap_or_default().to_owned();
                    let flags = u8::from(index == 0 && starts_item && !table_first)
                        | (u8::from(index == 0 && blank_before && !(starts_item && table_first)) << 1);
                    let id = format!("{MARKDOWN_ITEM_QUOTE_STYLE}{indent}-{flags}-{base}");
                    ctx.styles.styles.entry(id.clone()).or_insert_with(|| FlowStyle {
                        name: format!("Markdown list item quote ({indent}, {flags}, {base})"),
                        kind,
                        based_on: Some(base),
                        next: (kind == StyleKind::Paragraph).then(|| ctx.styles.default_paragraph.clone()).flatten(),
                        ..FlowStyle::default()
                    });
                    let Block::Paragraph(paragraph) = block else {
                        if let Block::Table(table) = block
                            && let Some(style) = &mut table.style
                        {
                            style.id = id;
                            table.indent += indent as i64 * 9 * EMU_PER_PT;
                        }
                        continue;
                    };
                    paragraph.style = Some(id);
                    if index == 0 && let Some(list) = list {
                        paragraph.direct.num_id = Some(list.num_id);
                        paragraph.direct.level = Some(list.level);
                    }
                    paragraph.direct.left = Some(paragraph.left + indent as i64 * 9 * EMU_PER_PT);
                    paragraph.resolve(&ctx.styles);
                }
                blocks.extend(quoted);
                i = next;
                continue;
            }
        }
        if let Some((next, continuation)) = continuations.remove(&i) {
            let (mut block, indent, info, starts_item) = match continuation {
                MarkdownContinuation::Quote | MarkdownContinuation::ItemQuote { .. } => {
                    unreachable!("quote boundaries are consumed separately")
                }
                MarkdownContinuation::ItemTable { indent, first_content, first_column } => {
                    let rows: Vec<_> = lines[i..next].iter().enumerate()
                        .map(|(index, line)| {
                            if index == 0 && first_column != 0 {
                                line[first_column..].trim()
                            } else {
                                strip_list_item_indent(line, indent).trim()
                            }
                        }).collect();
                    if first_column != 0 && let Some(item) = parse_list_marker(raw) {
                        let num_id = if item.ordered { ctx.ordered_list_for(&item, &blocks) } else { ctx.ensure_bullet_list() };
                        let mut paragraph = FlowParagraph {
                            id: ctx.fresh_id(),
                            style: ctx.styles.default_paragraph.clone(),
                            direct: ParaFormat {
                                num_id: Some(num_id),
                                level: Some(u32::from(item.level)),
                                ..ParaFormat::default()
                            },
                            ..FlowParagraph::default()
                        };
                        paragraph.resolve(&ctx.styles);
                        blocks.push(Block::Paragraph(paragraph));
                    }
                    let mut block = build_table_block(
                        split_table_row(rows[0]), parse_table_alignments(rows[1]),
                        rows[2..].iter().map(|row| split_table_row(row)).collect(), ctx, 0,
                    );
                    if indent != 0
                        && let Block::Table(table) = &mut block
                        && let Some(style) = &mut table.style
                    {
                        let suffix = if first_content { "First" } else { "" };
                        let id = format!("{MARKDOWN_ITEM_TABLE_STYLE}{indent}{suffix}");
                        ctx.styles.styles.entry(id.clone()).or_insert_with(|| FlowStyle {
                            name: format!("Markdown list table ({indent}{suffix})"),
                            kind: StyleKind::Table,
                            based_on: Some(style.id.clone()),
                            ..FlowStyle::default()
                        });
                        style.id = id;
                        table.indent = indent as i64 * 9 * EMU_PER_PT;
                    }
                    (block, None, "", false)
                }
                MarkdownContinuation::Code { indent, starts_item, text, info } => {
                    (build_code_block(&text, ctx), indent, info, starts_item)
                }
                MarkdownContinuation::Heading { indent, level, column, starts_item } => {
                    let first = i + usize::from(starts_item && parse_list_marker(raw)
                        .is_some_and(|item| item.text.trim().is_empty()));
                    let text = &lines[first][column..];
                    let setext;
                    let text = if let Some((_, text)) = parse_atx_heading(text) {
                        text
                    } else {
                        setext = std::iter::once(text).chain(lines[first + 1..next.saturating_sub(1).max(first + 1)].iter().copied())
                            .map(str::trim).collect::<Vec<_>>().join(" ");
                        &setext
                    };
                    let (text, attrs) = strip_trailing_block_attrs(text);
                    let style = ctx.ensure_heading_style(level);
                    (Block::Paragraph(FlowParagraph {
                        id: ctx.fresh_id(),
                        style: Some(style),
                        direct: attrs.paragraph_format(),
                        bookmarks: attrs.id.into_iter().collect(),
                        runs: parse_inlines(text, ctx, &RunFormat::default()),
                        ..FlowParagraph::default()
                    }), Some(indent), "", starts_item)
                }
                MarkdownContinuation::Reference { indent } => {
                    let source = lines[i..next].iter().map(|line| strip_list_item_indent(line, indent))
                        .collect::<Vec<_>>().join("\n");
                    (build_markdown_source_block(&source, MARKDOWN_REFERENCE_BLOCK_STYLE, "Markdown reference definition", ctx),
                        (indent != 0).then_some(indent), "", false)
                }
                MarkdownContinuation::Html { item: None } => {
                    let flags = u8::from(i > 0 && !lines[i - 1].trim().is_empty())
                        | (u8::from(lines.get(next).is_some_and(|line| !line.trim().is_empty())) << 1);
                    (build_html_block(&lines[i..next].join("\n"), flags, ctx), None, "", false)
                }
                MarkdownContinuation::Html { item: Some((indent, starts_item, text)) } => {
                    let mut block = build_html_block(&text, 0, ctx);
                    if starts_item
                        && let Block::Paragraph(paragraph) = &mut block
                        && let Some(item) = parse_list_marker(raw)
                    {
                        let num_id = if item.ordered {
                            ctx.ordered_list_for(&item, &blocks)
                        } else {
                            ctx.ensure_bullet_list()
                        };
                        let blank_before = i > 0 && lines[i - 1].trim().is_empty()
                            && blocks.last().is_some_and(is_markdown_list_item);
                        let id = if blank_before { MARKDOWN_HTML_LIST_ITEM_BLANK_STYLE } else { MARKDOWN_HTML_LIST_ITEM_STYLE };
                        ctx.styles.styles.entry(id.to_owned()).or_insert_with(|| FlowStyle {
                            name: if blank_before { "Markdown HTML list item after a blank line" } else { "Markdown HTML list item" }.to_owned(),
                            kind: StyleKind::Paragraph,
                            based_on: Some(MARKDOWN_HTML_BLOCK_STYLE.to_owned()),
                            next: ctx.styles.default_paragraph.clone(),
                            ..FlowStyle::default()
                        });
                        paragraph.style = Some(id.to_owned());
                        paragraph.direct.num_id = Some(num_id);
                        paragraph.direct.level = Some(u32::from(item.level));
                        paragraph.direct.left = None;
                        paragraph.resolve(&ctx.styles);
                        (block, None, "", false)
                    } else {
                        (block, Some(indent), "", false)
                    }
                }
                MarkdownContinuation::Paragraph { indent } => {
                    let mut runs = Vec::new();
                    let mut attrs = BlockAttrs::default();
                    append_markdown_paragraph_lines(&lines[i..next], ctx, &mut runs, &mut attrs);
                    (Block::Paragraph(FlowParagraph {
                        id: ctx.fresh_id(),
                        direct: attrs.paragraph_format(),
                        bookmarks: attrs.id.into_iter().collect(),
                        runs,
                        ..FlowParagraph::default()
                    }), Some(indent), "", false)
                }
            };
            if let Block::Paragraph(paragraph) = &mut block
                && let Some(indent) = indent
            {
                let blank_before = i > 0 && lines[i - 1].trim().is_empty();
                if starts_item && let Some(item) = parse_list_marker(raw) {
                    let (num_id, level) = if let Some(spec) = quoted_items.get(&i)
                        && (quote_depth > 0 || needs_markdown_list_spec(raw, &item, spec))
                    {
                        let num_id = *quoted_numbering.entry(spec.offset).or_insert_with(|| ctx.new_quoted_list(*spec));
                        (num_id, spec.level)
                    } else {
                        let num_id = if item.ordered { ctx.ordered_list_for(&item, &blocks) } else { ctx.ensure_bullet_list() };
                        (num_id, u32::from(item.level))
                    };
                    paragraph.direct.num_id = Some(num_id);
                    paragraph.direct.level = Some(level);
                }
                apply_markdown_continuation(paragraph, indent, info, starts_item.then_some(blank_before),
                    !starts_item && !blank_before, ctx);
                paragraph.resolve(&ctx.styles);
                paragraph.normalize();
            }
            blocks.push(block);
            i = next;
            continue;
        }

        // Footnote definition: `[^id]: text...`
        if markdown_indent(raw) <= 3
            && let Some(after_bracket) = trimmed.strip_prefix("[^")
        {
            if let Some((label, rest)) = after_bracket.split_once("]:") {
                if !label.is_empty() && !label.contains(' ') {
                    let mut def = rest.trim().to_string();
                    i += 1;
                    let mut blank_probe = i;
                    while lines.get(blank_probe).is_some_and(|line| line.trim().is_empty()) {
                        blank_probe += 1;
                    }
                    if def.is_empty() && lines.get(blank_probe).is_some_and(|line| note_body_line(line).is_some()) {
                        i = blank_probe;
                        while let Some(raw) = lines.get(i) {
                            if let Some(line) = note_body_line(raw) {
                                def.push('\n');
                                def.push_str(line);
                                i += 1;
                            } else if raw.trim().is_empty() {
                                let start = i;
                                while lines.get(i).is_some_and(|line| line.trim().is_empty()) {
                                    i += 1;
                                }
                                if lines.get(i).and_then(|line| note_body_line(line)).is_none() {
                                    break;
                                }
                                def.extend(std::iter::repeat_n('\n', i - start));
                            } else {
                                break;
                            }
                        }
                    } else {
                        while let Some(next_raw) = lines.get(i).filter(|line| line.starts_with("  ") || line.starts_with('\t')) {
                            if !def.is_empty() {
                                def.push(' ');
                            }
                            def.push_str(next_raw.trim());
                            i += 1;
                        }
                        let mut next_non_blank = i;
                        while lines.get(next_non_blank).is_some_and(|line| line.trim().is_empty()) {
                            next_non_blank += 1;
                        }
                        if next_non_blank > i && lines.get(next_non_blank).is_some_and(|line| note_body_line(line).is_some()) {
                            def = format!("\n{def}\n\n");
                            i = next_non_blank;
                            while let Some(raw) = lines.get(i) {
                                if let Some(line) = note_body_line(raw) {
                                    def.push('\n');
                                    def.push_str(line);
                                    i += 1;
                                } else if raw.trim().is_empty() {
                                    let start = i;
                                    while lines.get(i).is_some_and(|line| line.trim().is_empty()) {
                                        i += 1;
                                    }
                                    if lines.get(i).and_then(|line| note_body_line(line)).is_none() {
                                        break;
                                    }
                                    def.extend(std::iter::repeat_n('\n', i - start));
                                } else {
                                    break;
                                }
                            }
                        }
                    }
                    footnote_defs.insert(label.to_string(), def);
                    continue;
                }
            }
        }

        if trimmed.ends_with(" -->")
            && (trimmed.starts_with("<!-- fixed-layout-page: ")
                || trimmed.starts_with("<!-- fixed-layout-diagnostic: "))
        {
            i += 1;
            continue;
        }

        if trimmed.starts_with(PPTX_SHAPE_MARKER) && trimmed.ends_with(" -->") {
            let paragraph = FlowParagraph {
                id: ctx.fresh_id(),
                runs: vec![FlowRun::new(FlowRunKind::Text(trimmed.to_owned()), FlowRunStyle::default())],
                ..Default::default()
            };
            blocks.push(Block::Paragraph(paragraph));
            i += 1;
            continue;
        }

        if let Some((col_count, widths)) = parse_columns_directive_open(trimmed)
            && let Some(close_idx) = find_columns_directive_close(&lines, i + 1)
        {
            let col_table = build_columns_container_block(
                &lines[i + 1..close_idx],
                col_count,
                widths.as_deref(),
                ctx,
                footnote_defs,
            )?;
            blocks.push(col_table);
            i = close_idx + 1;
            continue;
        }

        if let Some(input) = trimmed.strip_prefix(SECTION_MARKER) {
            let (kind, setup) = parse_section_marker(input, ctx)?;
            if kind != ibis_doc_model::SectionBreak::None
                && let Some(Block::Paragraph(previous)) = blocks.last_mut()
                && previous.section.is_none()
                && previous.field_start.is_none()
                && !previous.field_end
            {
                previous.section_break = kind;
                previous.section = Some(Arc::new(setup));
            } else {
                blocks.push(Block::Paragraph(FlowParagraph {
                    id: ctx.fresh_id(),
                    style: ctx.styles.default_paragraph.clone(),
                    section_break: kind,
                    section: Some(Arc::new(setup)),
                    ..FlowParagraph::default()
                }));
            }
            i += 1;
            continue;
        }

        // Page break & Column break & TOC directives
        if matches!(
            trimmed,
            "\\newpage" | "\\pagebreak" | "::: pagebreak" | "<!-- pagebreak -->"
        ) {
            let mut p = FlowParagraph {
                id: ctx.fresh_id(),
                style: ctx.styles.default_paragraph.clone(),
                runs: vec![FlowRun::new(FlowRunKind::PageBreak, FlowRunStyle::default())],
                ..FlowParagraph::default()
            };
            p.resolve(&ctx.styles);
            blocks.push(Block::Paragraph(p));
            i += 1;
            continue;
        }
        if matches!(
            trimmed,
            "\\columnbreak" | "::: columnbreak" | "<!-- columnbreak -->"
        ) {
            let mut p = FlowParagraph {
                id: ctx.fresh_id(),
                style: ctx.styles.default_paragraph.clone(),
                runs: vec![FlowRun::new(
                    FlowRunKind::ColumnBreak,
                    FlowRunStyle::default(),
                )],
                ..FlowParagraph::default()
            };
            p.resolve(&ctx.styles);
            blocks.push(Block::Paragraph(p));
            i += 1;
            continue;
        }
        let field = document_block_field(trimmed);
        if let Some(instruction) = field {
            let p = FlowParagraph {
                id: ctx.fresh_id(),
                style: ctx.styles.default_paragraph.clone(),
                field_start: Some(instruction),
                field_end: true,
                ..FlowParagraph::default()
            };
            blocks.push(Block::Paragraph(p));
            i += 1;
            continue;
        }

        // Horizontal rule: `---`, `***`, `___`
        if is_horizontal_rule(trimmed) {
            let border = FlowBorder {
                width: 635 * 6,
                color: Rgb(0xBFBFBF),
                style: BorderStyle::Single,
                space: 12_700,
                art: None, auto: false, theme: None
            };
            let mut p = FlowParagraph {
                id: ctx.fresh_id(),
                style: ctx.styles.default_paragraph.clone(),
                direct: ParaFormat {
                    borders: [None, None, Some(Some(border)), None],
                    after: Some(6 * EMU_PER_PT),
                    ..ParaFormat::default()
                },
                ..FlowParagraph::default()
            };
            p.resolve(&ctx.styles);
            blocks.push(Block::Paragraph(p));
            i += 1;
            continue;
        }

        if let Some((directive, consumed)) = myst::colon_directive(&lines[i..]) {
            match directive {
                myst::Directive::Alert(alert, body) => {
                    let quote: Vec<_> = std::iter::once(alert).chain(body.iter().copied()).collect();
                    blocks.extend(build_blockquote_blocks(&quote, ctx, footnote_defs, quote_depth)?);
                }
                myst::Directive::Equation { label, latex } => {
                    blocks.push(build_display_math_block(&latex, Some(label), ctx));
                }
                myst::Directive::Figure(figure) => {
                    if !append_myst_figure(figure, &mut blocks, ctx) {
                        blocks.push(build_code_block(&lines[i..i + consumed].join("\n"), ctx));
                    }
                }
            }
            i += consumed;
            continue;
        }

        // Fenced code / math / chart block: ```lang ... ```
        if let Some((fence_marker, fence_info)) = opening_fence(trimmed) {
            let lang = fence_info.trim().to_ascii_lowercase();
            let ordinary = ordinary_code_fence(&lang);
            let indent = raw.bytes().take_while(|&byte| byte == b' ').count();
            let commonmark_indent = ordinary && indent <= 3 && !raw[indent..].starts_with('\t');
            i += 1;
            let start = i;
            while i < lines.len() {
                let line = lines[i];
                let candidate = if commonmark_indent {
                    let unindented = line.trim_start_matches(' ');
                    if line.len() - unindented.len() <= 3 { unindented } else { line }
                } else {
                    line.trim()
                };
                if closes_fence(candidate, fence_marker) {
                    break;
                }
                i += 1;
            }
            let content_lines = &lines[start..i];
            let closed = i < lines.len();
            i += usize::from(closed);
            if closed
                && let Some(alert) = myst::alert_kind(fence_info.trim())
            {
                let quote: Vec<_> = std::iter::once(alert).chain(content_lines.iter().copied()).collect();
                blocks.extend(build_blockquote_blocks(&quote, ctx, footnote_defs, quote_depth)?);
                continue;
            }
            if closed
                && let Some(figure) = myst::figure(fence_info.trim(), content_lines)
                && append_myst_figure(figure, &mut blocks, ctx)
            {
                continue;
            }
            if closed
                && let Some((label, latex)) = myst::equation(fence_info.trim(), content_lines)
            {
                blocks.push(build_display_math_block(&latex, Some(label), ctx));
                continue;
            }
            let content = if commonmark_indent && indent != 0 {
                content_lines.iter().map(|line| {
                    let spaces = line.bytes().take(indent).take_while(|&byte| byte == b' ').count();
                    &line[spaces..]
                }).collect::<Vec<_>>().join("\n")
            } else {
                content_lines.join("\n")
            };
            if ctx.target == MarkdownTarget::Document
                && lang == "policy-refs"
                && try_push_policy_refs_blocks(&content, fence_info, ctx, &mut blocks)
            {
                continue;
            }
            blocks.push(build_fenced_block(&lang, fence_info, &content, ctx)?);
            continue;
        }

        // Display math block: $$ ... $$
        if trimmed.starts_with("$$") {
            if let Some((inner, bookmark)) = display_math_close(&trimmed[2..])
                && !inner.trim().is_empty()
            {
                blocks.push(build_display_math_block(inner, bookmark, ctx));
                i += 1;
                continue;
            }
            let mut math_lines = Vec::new();
            let mut bookmark = None;
            let first_after = trimmed.strip_prefix("$$").unwrap_or("").trim();
            if !first_after.is_empty() {
                math_lines.push(first_after.to_string());
            }
            i += 1;
            while i < lines.len() {
                let l = lines[i].trim();
                if let Some((before_close, id)) = display_math_close(l) {
                    bookmark = id;
                    if !before_close.trim().is_empty() {
                        math_lines.push(before_close.trim().to_string());
                    }
                    i += 1;
                    break;
                }
                math_lines.push(lines[i].to_string());
                i += 1;
            }
            blocks.push(build_display_math_block(&math_lines.join("\n"), bookmark, ctx));
            continue;
        }

        // ATX Heading: `#` .. `######`
        let target = myst_heading_target(&lines, i);
        let heading = target.map_or(trimmed, |_| lines[i + 1].trim());
        if let Some((level, heading_text, had_trailing_hashes)) = parse_atx_heading_raw(heading) {
            let (clean_text, mut attrs) = if had_trailing_hashes {
                let mut attrs = BlockAttrs::default();
                if heading_text.trim_end().ends_with('}') && heading_text.rfind('{').is_some() {
                    attrs.literal_brace = true;
                }
                (heading_text, attrs)
            } else {
                let (clean_text, attrs) = strip_trailing_block_attrs(heading_text);
                let (clean_text, _) = strip_atx_closing_hashes(clean_text);
                (clean_text, attrs)
            };
            if let Some(target) = target {
                attrs.id = Some(target.to_owned());
                i += 1;
            }
            let style_id = ctx.ensure_heading_style(level);
            let mut p = FlowParagraph {
                id: ctx.fresh_id(),
                style: Some(style_id),
                direct: attrs.paragraph_format(),
                bookmarks: attrs.bookmarks(),
                runs: parse_inlines(clean_text, ctx, &RunFormat::default()),
                ..FlowParagraph::default()
            };
            p.resolve(&ctx.styles);
            p.normalize();
            blocks.push(Block::Paragraph(p));
            i += 1;
            continue;
        }

        // Pipe table: row followed by separator row `| --- | --- |`
        if is_table_header_pair(&lines, i) {
            let header_cells = split_table_row(trimmed);
            let alignments = parse_table_alignments(lines[i + 1].trim());
            i += 2;
            let mut body_rows = Vec::new();
            while i < lines.len() {
                let row_trimmed = lines[i].trim();
                if row_trimmed.is_empty()
                    || row_trimmed == "|"
                    || row_trimmed.starts_with('>')
                    || row_trimmed.starts_with("```")
                    || row_trimmed.starts_with("~~~")
                    || is_horizontal_rule(row_trimmed)
                    || parse_atx_heading(row_trimmed).is_some()
                    || parse_list_marker(lines[i]).is_some()
                {
                    break;
                }
                body_rows.push(split_table_row(row_trimmed));
                i += 1;
            }
            blocks.push(build_table_block_with_options(
                header_cells,
                alignments,
                body_rows,
                ctx,
                0,
                current_table_opts,
            ));
            continue;
        }

        // Blockquote or GitHub Alert: `> ...`
        if trimmed.starts_with('>') {
            let first = i;
            while i < lines.len()
                && quote_end.map_or_else(|| lines[i].trim_start().starts_with('>'), |end| i < end)
            {
                i += 1;
            }
            let quote_lines = markdown_quote_lines(lines[first..i].iter().copied());
            let quote_lines = quote_lines.iter().map(|line| line.as_ref()).collect::<Vec<_>>();
            blocks.extend(build_blockquote_blocks(&quote_lines, ctx, footnote_defs, quote_depth)?);
            continue;
        }

        // Bullet / Ordered / Task List item
        if let Some(item) = parse_list_marker(raw)
            && (!item.text.trim().is_empty() || quoted_items.contains_key(&i))
        {
            let quoted = quoted_items.get(&i).filter(|spec| item.task_checked.is_none()
                && (quote_depth > 0 || needs_markdown_list_spec(raw, &item, spec)));
            let (num_id, level) = if let Some(spec) = quoted {
                let num_id = *quoted_numbering.entry(spec.offset).or_insert_with(|| ctx.new_quoted_list(*spec));
                (num_id, spec.level)
            } else if item.ordered {
                (ctx.ordered_list_for(&item, &blocks), u32::from(item.level))
            } else {
                (ctx.ensure_bullet_list(), u32::from(item.level))
            };
            let paragraph_end = item_paragraph_ends.remove(&i).unwrap_or(i + 1);
            let next = (i + 1..paragraph_end).find(|&line| {
                continuations.contains_key(&line) || starts_markdown_block(&lines, line)
            }).unwrap_or(paragraph_end);
            let (clean_text, mut attrs) = strip_trailing_block_attrs(item.text);
            let mut runs = Vec::new();
            if let Some(checked) = item.task_checked {
                runs.push(FlowRun::new(
                    FlowRunKind::CheckBox {
                        checked,
                        checked_char: '☑',
                        unchecked_char: '☐',
                    },
                    FlowRunStyle::default(),
                ));
                runs.push(FlowRun::new(
                    FlowRunKind::Text(" ".into()),
                    FlowRunStyle::default(),
                ));
            }
            if next > i + 1 {
                let mut paragraph_lines = vec![item.text];
                paragraph_lines.extend_from_slice(&lines[i + 1..next]);
                let padding = item.text.len() - item.text.trim_start_matches(' ').len();
                let mut text_runs = Vec::new();
                append_markdown_paragraph_lines(&paragraph_lines, ctx, &mut text_runs, &mut attrs);
                if padding > 0 {
                    runs.push(FlowRun::new(FlowRunKind::Text(" ".repeat(padding)), FlowRunStyle::default()));
                }
                runs.extend(text_runs);
            } else {
                runs.extend(parse_inlines(clean_text, ctx, &RunFormat::default()));
            }
            let mut style = ctx.styles.default_paragraph.clone();
            let blank_before = i > 0 && lines[i - 1].trim().is_empty()
                && blocks.last().is_some_and(|block| is_markdown_list_item(block) || is_markdown_item_quote(block)
                    || markdown_continuation_style(block_markdown_style(block)).is_some());
            if quoted.is_some() || (item.task_checked.is_none()
                && (item.text.trim().is_empty() || matches!(item.delimiter, '+' | '*'))) {
                let indent = markdown_indent(raw).min(64);
                let marker = u32::from(item.delimiter);
                let id = format!("{MARKDOWN_QUOTED_LIST_STYLE}{indent}-{marker}-{}", u8::from(blank_before));
                ctx.styles.styles.entry(id.clone()).or_insert_with(|| FlowStyle {
                    name: format!("Markdown quoted list ({indent}, {marker}, {})", u8::from(blank_before)),
                    kind: StyleKind::Paragraph,
                    based_on: style.clone(),
                    next: style.clone(),
                    ..FlowStyle::default()
                });
                style = Some(id);
            } else if blank_before {
                let id = MARKDOWN_LIST_BLANK_STYLE.to_owned();
                ctx.styles.styles.entry(id.clone()).or_insert_with(|| FlowStyle {
                    name: "Markdown list item after a blank line".to_owned(),
                    kind: StyleKind::Paragraph,
                    based_on: style.clone(),
                    next: style.clone(),
                    ..FlowStyle::default()
                });
                style = Some(id);
            }
            let mut p = FlowParagraph {
                id: ctx.fresh_id(),
                style,
                direct: ParaFormat {
                    align: attrs.align,
                    num_id: if item.task_checked.is_some() { None } else { Some(num_id) },
                    level: if item.task_checked.is_some() { None } else { Some(level) },
                    ..ParaFormat::default()
                },
                bookmarks: attrs.id.into_iter().collect(),
                list: if item.task_checked.is_some() {
                    None
                } else {
                    Some(ListRef {
                        num_id,
                        level: level,
                    })
                },
                runs,
                ..FlowParagraph::default()
            };
            if item.task_checked.is_some() && item.level > 0 {
                p.direct.left = Some((item.level as i64) * 18 * EMU_PER_PT);
            }
            p.resolve(&ctx.styles);
            p.normalize();
            blocks.push(Block::Paragraph(p));
            i = next;
            continue;
        }

        // Normal paragraph (accumulate consecutive non-blank, non-special lines)
        let paragraph_start = i;
        let mut para_lines: Vec<&str> = Vec::new();
        let mut setext_eligible = true;
        let mut setext_level = None;
        while i < lines.len() {
            if setext_eligible
                && !para_lines.is_empty()
                && let Some(level) = parse_setext_underline(lines[i])
            {
                if is_setext_heading(&lines[paragraph_start..=i]) {
                    setext_level = Some(level);
                    i += 1;
                    break;
                }
                setext_eligible = false;
            }
            let l_raw = lines[i];
            if continuations.contains_key(&i) || starts_markdown_block(&lines, i) {
                break;
            }
            para_lines.push(l_raw);
            i += 1;
        }

        if !para_lines.is_empty() {
            let mut runs = Vec::new();
            let mut para_attrs = BlockAttrs::default();
            let multiline_setext_brace = setext_level.is_some()
                && para_lines.len() > 1
                && para_lines.last().is_some_and(|line| {
                    let t = line.trim_end();
                    t.ends_with('}') && !t.contains('{')
                });
            let joined_heading;
            if setext_level.is_some()
                && para_lines.len() > 1
                && !para_lines[..para_lines.len() - 1].iter().any(|line|
                    line.ends_with("  ") || ends_with_markdown_break_escape(line))
            {
                joined_heading = para_lines.iter().map(|line| line.trim()).collect::<Vec<_>>().join(" ");
                para_lines = vec![&joined_heading];
            }
            if multiline_setext_brace {
                let mut ignored = BlockAttrs::default();
                append_markdown_paragraph_lines(&para_lines, ctx, &mut runs, &mut ignored);
                // Re-parse without stripping trailing attrs so multiline `{...}` stays literal text.
                runs = parse_inlines(para_lines[0], ctx, &RunFormat::default());
                para_attrs.literal_brace = true;
            } else {
                append_markdown_paragraph_lines(&para_lines, ctx, &mut runs, &mut para_attrs);
            }
            let style = setext_level
                .map(|level| ctx.ensure_heading_style(level))
                .or_else(|| ctx.styles.default_paragraph.clone());
            let mut p = FlowParagraph {
                id: ctx.fresh_id(),
                style,
                direct: para_attrs.paragraph_format(),
                bookmarks: para_attrs.bookmarks(),
                runs,
                ..FlowParagraph::default()
            };
            p.resolve(&ctx.styles);
            p.normalize();
            blocks.push(Block::Paragraph(p));
        }
    }

    if let Some(spans) = block_lines.as_deref_mut()
        && blocks.len() > last_block_len
    {
        spans.resize(blocks.len(), last_start_line..i);
    }

    Ok(blocks)
}

fn starts_markdown_block(lines: &[&str], i: usize) -> bool {
    let l_raw = lines[i];
    let l_trim = l_raw.trim();
    l_trim.is_empty()
        || opening_fence(l_trim).is_some()
        || l_trim.starts_with("$$")
        || l_trim.starts_with('>')
        || matches!(l_trim, "::: pagebreak" | "::: columnbreak")
        || l_trim == "\\newpage"
        || l_trim == "\\pagebreak"
        || l_trim == "\\columnbreak"
        || document_block_field(l_trim).is_some()
        || parse_table_comment_directive(l_trim).is_some()
        || parse_columns_directive_open(l_trim).is_some()
        || myst_heading_target(lines, i).is_some()
        || myst::colon_directive(&lines[i..]).is_some()
        || (markdown_indent(l_raw) <= 3 && (is_horizontal_rule(l_trim) || parse_atx_heading(l_trim).is_some()))
        || list_interrupts_paragraph(l_raw)
        || is_table_header_pair(lines, i)
        || (l_trim.starts_with("[^") && l_trim.contains("]:"))
}

fn is_table_header_pair(lines: &[&str], i: usize) -> bool {
    if i + 1 >= lines.len()
        || markdown_indent(lines[i]) > 3
        || markdown_indent(lines[i + 1]) > 3
    {
        return false;
    }
    let header = lines[i].trim();
    let sep = lines[i + 1].trim();
    !ends_with_markdown_break_escape(header)
        && is_table_row(header)
        && is_table_separator(sep)
        && split_table_row(header).len() == split_table_row(sep).len()
}

fn append_markdown_paragraph_lines(
    para_lines: &[&str],
    ctx: &mut ParseContext<'_>,
    runs: &mut Vec<FlowRun>,
    para_attrs: &mut BlockAttrs,
) {
    let joined;
    let joined_lines;
    let mut preserve_soft_breaks = false;
    let para_lines = if para_lines.len() > 1 && para_lines.iter().any(|line| line.contains(['`', '<', '['])) {
        joined = para_lines.join("\n");
        (joined_lines, preserve_soft_breaks) = markdown_paragraph_lines(&joined);
        &joined_lines
    } else {
        para_lines
    };
    for (li, pline) in para_lines.iter().enumerate() {
        let has_next_line = li + 1 < para_lines.len();
        let content = if has_next_line && ends_with_markdown_break_escape(pline) {
            &pline[..pline.len() - 1]
        } else {
            pline.trim_end()
        };
        let content = content.trim();
        let content = if li + 1 == para_lines.len() {
            let (c, a) = strip_trailing_block_attrs(content);
            *para_attrs = a;
            c
        } else {
            content
        };
        if li > 0 && !runs.is_empty() {
            let prev_hard = para_lines[li - 1].ends_with("  ")
                || ends_with_markdown_break_escape(para_lines[li - 1]);
            if prev_hard {
                runs.push(FlowRun::new(
                    FlowRunKind::LineBreak,
                    FlowRunStyle::default(),
                ));
            } else if preserve_soft_breaks {
                append_markdown_html_runs("\n", &RunFormat::default(), ctx, runs);
            } else {
                runs.push(FlowRun::new(
                    FlowRunKind::Text(" ".into()),
                    FlowRunStyle::default(),
                ));
            }
        }
        runs.extend(parse_inlines(content, ctx, &RunFormat::default()));
    }
}

fn markdown_paragraph_lines(source: &str) -> (Vec<&str>, bool) {
    use pulldown_cmark::{Event, LinkType, Parser, Tag};
    let inline = format!("x {source}");
    let mut preserve_soft_breaks = false;
    let mut protected = Vec::new();
    for (event, span) in Parser::new(&inline).into_offset_iter() {
        let html = matches!(event, Event::InlineHtml(_)) && is_preserved_html_block(&inline[span.clone()]);
        preserve_soft_breaks |= html;
        if (html
            || matches!(
                event,
                Event::Code(_) | Event::Start(Tag::Link { link_type: LinkType::Inline, .. })
            ))
            && inline[span.clone()].contains('\n')
        {
            protected.push(span.start - 2..span.end - 2);
        }
    }
    let mut protected = protected.into_iter().peekable();
    let mut lines = Vec::new();
    let mut begin = 0;
    for (position, _) in source.match_indices('\n') {
        while protected.peek().is_some_and(|span| span.end <= position) {
            protected.next();
        }
        if !protected.peek().is_some_and(|span| span.contains(&position)) {
            lines.push(&source[begin..position]);
            begin = position + 1;
        }
    }
    lines.push(&source[begin..]);
    (lines, preserve_soft_breaks)
}

fn ends_with_markdown_break_escape(line: &str) -> bool {
    line.bytes().rev().take_while(|&byte| byte == b'\\').count() % 2 == 1
}

#[derive(Default)]
struct BlockAttrs {
    id: Option<String>,
    align: Option<FlowAlign>,
    spacing: Option<(Emu, Emu, LineHeight)>,
    extra: Vec<String>,
    literal_brace: bool,
}

impl BlockAttrs {
    fn paragraph_format(&self) -> ParaFormat {
        let mut format = ParaFormat { align: self.align, ..Default::default() };
        if let Some((before, after, line)) = self.spacing {
            format.before = Some(before);
            format.after = Some(after);
            format.line = Some(line);
        }
        format
    }

    fn bookmarks(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(id) = &self.id {
            out.push(id.clone());
        }
        if !self.extra.is_empty() {
            out.push(format!("__ibis_attr__:{}", self.extra.join(" ")));
        }
        if self.literal_brace {
            out.push("__ibis_literal_brace__".to_string());
        }
        out
    }
}

fn strip_trailing_block_attrs(text: &str) -> (&str, BlockAttrs) {
    let trimmed = text.trim_end();
    if let Some(open) = trimmed.rfind('{') {
        if trimmed.ends_with('}') && open > 0 {
            // Do not mistake CriticMarkup `{++...++}` or ruby `{漢字|かな}` for block attributes.
            let inner = &trimmed[open + 1..trimmed.len() - 1];
            if !inner.contains('|')
                && !inner.starts_with('+')
                && !inner.starts_with('-')
                && !inner.starts_with('~')
                && !inner.starts_with('>')
                && !inner.starts_with('=')
            {
                let mut attrs = BlockAttrs::default();
                let mut recognized = false;
                for token in inner
                    .split(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C'))
                    .filter(|t| !t.is_empty())
                {
                    if let Some(id) = token.strip_prefix('#') {
                        if !id.is_empty() {
                            attrs.id = Some(id.to_string());
                            recognized = true;
                        }
                    } else if let Some(al) = token.strip_prefix("align=").or_else(|| token.strip_prefix("text-align=")) {
                        attrs.align = match al.trim_matches('"').to_ascii_lowercase().as_str() {
                            "center" => Some(FlowAlign::Center),
                            "right" => Some(FlowAlign::Right),
                            "justify" | "both" => Some(FlowAlign::Justify),
                            "distribute" => Some(FlowAlign::Distribute),
                            "left" => Some(FlowAlign::Left),
                            _ => None,
                        };
                        if attrs.align.is_some() {
                            recognized = true;
                        } else {
                            attrs.extra.push(token.to_string());
                        }
                    } else if let Some(value) = token.strip_prefix("docx-spacing=") {
                        let parts: Vec<_> = value.split(';').collect();
                        if let [before, after, line] = parts.as_slice() {
                            attrs.spacing = form_spacing(before, after, line);
                            recognized |= attrs.spacing.is_some();
                        }
                    } else if matches!(token, ".center" | ".right" | ".justify" | ".distribute") {
                        attrs.align = match token {
                            ".center" => Some(FlowAlign::Center),
                            ".right" => Some(FlowAlign::Right),
                            ".justify" => Some(FlowAlign::Justify),
                            ".distribute" => Some(FlowAlign::Distribute),
                            _ => None,
                        };
                        recognized = true;
                    } else {
                        attrs.extra.push(token.to_string());
                    }
                }
                if recognized {
                    return (trimmed[..open].trim_end(), attrs);
                }
            }
        }
    }
    (trimmed, BlockAttrs::default())
}

fn is_horizontal_rule(s: &str) -> bool {
    if s.len() < 3 {
        return false;
    }
    let chars: Vec<char> = s.chars().filter(|&c| !matches!(c, ' ' | '\t')).collect();
    if chars.len() < 3 {
        return false;
    }
    let first = chars[0];
    matches!(first, '-' | '*' | '_') && chars.iter().all(|&c| c == first)
}

// Validate paragraph eligibility using the CommonMark block parser. For example,
// an HTML block or a standalone link definition cannot become a Setext heading.
fn is_setext_heading(lines: &[&str]) -> bool {
    use pulldown_cmark::{Event, Parser, Tag};

    let candidate = lines.join("\n");
    matches!(Parser::new(&candidate).next(), Some(Event::Start(Tag::Heading { .. })))
}

fn parse_setext_underline(line: &str) -> Option<u8> {
    let marker = line.trim_start_matches(' ');
    if line.len() - marker.len() > 3 {
        return None;
    }
    let marker = marker.trim_end_matches([' ', '\t']);
    match marker.as_bytes().first()? {
        b'=' if marker.bytes().all(|byte| byte == b'=') => Some(1),
        b'-' if marker.bytes().all(|byte| byte == b'-') => Some(2),
        _ => None,
    }
}

fn strip_atx_closing_hashes(trimmed: &str) -> (&str, bool) {
    let before_hashes = trimmed.trim_end_matches('#');
    if before_hashes.len() < trimmed.len()
        && (before_hashes.is_empty() || before_hashes.ends_with([' ', '\t']))
    {
        (before_hashes.trim_end(), true)
    } else {
        (trimmed, false)
    }
}

fn parse_atx_heading_raw(s: &str) -> Option<(u8, &str, bool)> {
    let hashes = s.chars().take_while(|&c| c == '#').count();
    if (1..=6).contains(&hashes) {
        let rest = &s[hashes..];
        if rest.is_empty() {
            return Some((hashes as u8, "", false));
        }
        if let Some(stripped) = rest.strip_prefix([' ', '\t']) {
            let trimmed = stripped.trim();
            let (text, had_trailing_hashes) = strip_atx_closing_hashes(trimmed);
            return Some((hashes as u8, text, had_trailing_hashes));
        }
    }
    None
}

fn parse_atx_heading(s: &str) -> Option<(u8, &str)> {
    parse_atx_heading_raw(s).map(|(level, text, _)| (level, text))
}

struct ListMarker<'a> {
    ordered: bool,
    start: u32,
    level: u8,
    task_checked: Option<bool>,
    delimiter: char,
    text: &'a str,
}

const MARKDOWN_LIST_BLANK_STYLE: &str = "IbisMarkdownListBlankBefore";

fn is_markdown_list_item(block: &Block) -> bool {
    matches!(block, Block::Paragraph(p) if p.list.is_some()
        || p.runs.first().is_some_and(|run| matches!(run.kind, FlowRunKind::CheckBox { .. })))
}

fn list_interrupts_paragraph(line: &str) -> bool {
    let Some(item) = parse_list_marker(line) else {
        return false;
    };
    if item.text.trim().is_empty() {
        return false;
    }
    if !item.ordered {
        return true;
    }

    // CommonMark only allows a list starting at 1 to interrupt prose.
    let digits = line.trim_start().split(['.', ')']).next().unwrap_or_default();
    digits.len() <= 9 && digits.parse::<u32>() == Ok(1)
}

fn parse_list_marker(raw_line: &str) -> Option<ListMarker<'_>> {
    let mut indent_spaces = 0usize;
    let mut byte_idx = 0usize;
    for ch in raw_line.chars() {
        match ch {
            ' ' => {
                indent_spaces += 1;
                byte_idx += 1;
            }
            '\t' => {
                indent_spaces += 2;
                byte_idx += 1;
            }
            _ => break,
        }
    }
    let level = ((indent_spaces / 2) as u8).min(8);
    let rest = &raw_line[byte_idx..];

    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 9 {
        return None;
    }
    let marker = rest[digits..].chars().next()?;
    let ordered = digits != 0;
    if (ordered && !matches!(marker, '.' | ')')) || (!ordered && !matches!(marker, '-' | '*' | '+')) {
        return None;
    }
    let after_marker = &rest[digits + 1..];
    let text = if after_marker.is_empty() {
        after_marker
    } else {
        after_marker.strip_prefix([' ', '\t'])?
    };
    let (task_checked, text) = if ordered {
        (None, text)
    } else if let Some(text) = text.strip_prefix("[ ] ") {
        (Some(false), text)
    } else if let Some(text) = text.strip_prefix("[x] ").or_else(|| text.strip_prefix("[X] ")) {
        (Some(true), text)
    } else {
        (None, text)
    };
    Some(ListMarker {
        ordered,
        start: if ordered { rest[..digits].parse().ok()? } else { 1 },
        level,
        task_checked,
        delimiter: marker,
        text,
    })

}

const MARKDOWN_CODE_STYLE_PREFIX: &str = "IbisMarkdownCode";

fn ordinary_code_fence(info: &str) -> bool {
    !info.trim_start().starts_with('{')
        && !info.split_whitespace().next().is_some_and(|language| {
            ["math", "latex", "tex", "chart", "mermaid"].iter()
                .any(|special| language.eq_ignore_ascii_case(special))
        })
}

fn is_code_language(language: &str) -> bool {
    !language.is_empty() && language.len() <= 32
        && language.chars().all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '+' | '#' | ';'))
}

const MARKDOWN_CODE_INFO_STYLE_PREFIX: &str = "IbisMarkdownCodeInfo";

fn decode_hex_utf8(encoded: &str, max_hex_len: usize) -> Option<String> {
    if encoded.is_empty() || encoded.len() > max_hex_len || !encoded.is_ascii() || encoded.len() % 2 != 0 {
        return None;
    }
    let bytes = (0..encoded.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&encoded[i..i + 2], 16).ok())
        .collect::<Option<Vec<_>>>()?;
    String::from_utf8(bytes).ok()
}

fn markdown_code_fence_info(style: Option<&str>) -> Option<String> {
    let s = style?;
    if let Some(encoded) = s.strip_prefix(MARKDOWN_CODE_INFO_STYLE_PREFIX) {
        return decode_hex_utf8(encoded, 320);
    }
    markdown_code_language(Some(s))
}

fn markdown_code_language(style: Option<&str>) -> Option<String> {
    let s = style?;
    if let Some(encoded) = s.strip_prefix(MARKDOWN_CODE_INFO_STYLE_PREFIX) {
        let full = decode_hex_utf8(encoded, 320)?;
        let language = full.split_whitespace().next()?.to_owned();
        return is_code_language(&language).then_some(language);
    }
    let encoded = s.strip_prefix(MARKDOWN_CODE_STYLE_PREFIX)?;
    let language = decode_hex_utf8(encoded, 64)?;
    is_code_language(&language).then_some(language)
}

fn build_code_block(code: &str, ctx: &mut ParseContext<'_>) -> Block {
    let border = FlowBorder {
        width: 635 * 4,
        color: Rgb(0xD9D9D9),
        style: BorderStyle::Single,
        space: 4 * EMU_PER_PT,
        art: None, auto: false, theme: None
    };
    let mono_format = RunFormat {
        font: Some("Consolas".to_string()),
        h_ansi_font: Some("Consolas".to_string()),
        east_asian_font: Some("ＭＳ ゴシック".to_string()),
        size: Some(950),
        cs_size: Some(950),
        no_proof: Some(true),
        ..RunFormat::default()
    };
    let mut runs = Vec::new();
    for (idx, line) in code.split('\n').enumerate() {
        if idx > 0 {
            runs.push(FlowRun {
                kind: FlowRunKind::LineBreak,
                style: FlowRunStyle::default(),
                format: mono_format.clone(),
                char_style: None,
                link: None,
                revision: None,
                show_field_code: false,
                field_locked: false,
                control: None,
            });
        }
        let line_clean = line.strip_suffix('\r').unwrap_or(line);
        if !line_clean.is_empty() {
            runs.push(FlowRun {
                kind: FlowRunKind::Text(line_clean.to_string()),
                style: FlowRunStyle::default(),
                format: mono_format.clone(),
                char_style: None,
                link: None,
                revision: None,
                show_field_code: false,
                field_locked: false,
                control: None,
            });
        }
    }
    let mut p = FlowParagraph {
        id: ctx.fresh_id(),
        style: ctx.styles.default_paragraph.clone(),
        direct: ParaFormat {
            shading: Some(Some(Rgb(0xF6F8FA))),
            borders: [
                Some(Some(border)),
                Some(Some(border)),
                Some(Some(border)),
                Some(Some(border)),
            ],
            left: Some(8 * EMU_PER_PT),
            right: Some(8 * EMU_PER_PT),
            before: Some(6 * EMU_PER_PT),
            after: Some(6 * EMU_PER_PT),
            line: Some(LineHeight::Auto(276)),
            ..ParaFormat::default()
        },
        runs,
        ..FlowParagraph::default()
    };
    p.resolve(&ctx.styles);
    Block::Paragraph(p)
}

/// Split a closing math delimiter from an optional Word-compatible bookmark.
fn display_math_close(line: &str) -> Option<(&str, Option<&str>)> {
    if let Some(math) = line.strip_suffix("$$") {
        return Some((math, None));
    }
    let (math, label) = line.strip_suffix('}')?.rsplit_once("{#")?;
    let math = math.trim_end().strip_suffix("$$")?;
    is_word_bookmark(label).then_some((math, Some(label)))
}

fn is_word_bookmark(label: &str) -> bool {
    label.len() <= 40
        && label.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn build_display_math_block(latex: &str, bookmark: Option<&str>, ctx: &mut ParseContext<'_>) -> Block {
    let math = parse_latex(latex.trim());
    let mut p = FlowParagraph {
        id: ctx.fresh_id(),
        style: ctx.styles.default_paragraph.clone(),
        direct: ParaFormat {
            align: Some(FlowAlign::Center),
            before: Some(6 * EMU_PER_PT),
            after: Some(6 * EMU_PER_PT),
            ..ParaFormat::default()
        },
        bookmarks: bookmark.map(str::to_owned).into_iter().collect(),
        runs: vec![FlowRun::new(
            FlowRunKind::Math {
                math,
                display: true,
            },
            FlowRunStyle::default(),
        )],
        ..FlowParagraph::default()
    };
    p.resolve(&ctx.styles);
    Block::Paragraph(p)
}

const MARKDOWN_QUOTED_CODE_STYLE: &str = "IbisMarkdownQuotedCode";

const MARKDOWN_QUOTE_STYLE: &str = "IbisMarkdownQuoteBlock";

fn markdown_quote_style(style: Option<&str>) -> Option<(bool, Option<&str>)> {
    let encoded = style?.strip_prefix(MARKDOWN_QUOTE_STYLE)?;
    let (kind, base) = encoded.split_once('-')?;
    match kind {
        "First" => Some((false, (!base.is_empty()).then_some(base))),
        "Next" => Some((true, (!base.is_empty()).then_some(base))),
        _ => None,
    }
}

fn parse_structured_quote(
    lines: &[&str],
    ctx: &mut ParseContext<'_>,
    footnote_defs: &mut HashMap<String, String>,
    quote_depth: usize,
    callout_style: Option<(Rgb, Rgb)>,
) -> Result<Option<Vec<Block>>, Error> {
    use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag};

    // Bound nested style IDs so they fit Word's paragraph style identifiers.
    if quote_depth >= 8 {
        return Ok(None);
    }
    let source = lines.join("\n");
    let mut count = 0;
    let mut structured = quote_depth > 0 || callout_style.is_some();
    let mut has_nested = false;
    let mut depth = 0;
    for (event, span) in Parser::new_ext(&source, Options::ENABLE_TABLES | Options::ENABLE_FOOTNOTES).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    count += 1;
                    match tag {
                        Tag::Paragraph => {}
                        Tag::BlockQuote(_) | Tag::List(_) | Tag::FootnoteDefinition(_) => {
                            structured = true;
                            has_nested = true;
                        }
                        Tag::Heading { .. } | Tag::CodeBlock(CodeBlockKind::Indented) | Tag::Table(_) => structured = true,
                        Tag::HtmlBlock if is_preserved_html_block(&source[span]) => structured = true,
                        Tag::CodeBlock(CodeBlockKind::Fenced(info)) if ordinary_code_fence(&info) => structured = true,
                        _ => return Ok(None),
                    }
                }
                depth += 1;
            }
            Event::End(_) => depth -= 1,
            _ => {}
        }
    }
    let empty_quote = source.trim().is_empty();
    if !structured && count < 2 && !empty_quote {
        return Ok(None);
    }

    let mut blocks = parse_blocks_at_quote_depth(&source, ctx, footnote_defs, quote_depth + 1, None)?;
    if !has_nested && blocks.len() != count {
        return Ok(None);
    }
    if blocks.is_empty() && (quote_depth > 0 || empty_quote) && callout_style.is_none() {
        blocks.push(Block::Paragraph(FlowParagraph {
            id: ctx.fresh_id(),
            style: ctx.styles.default_paragraph.clone(),
            ..FlowParagraph::default()
        }));
    }
    for (index, block) in blocks.iter_mut().enumerate() {
        let kind = if index == 0 && callout_style.is_none() { "First" } else { "Next" };
        match block {
            Block::Paragraph(paragraph) => apply_quote_paragraph_style(paragraph, kind, callout_style, ctx),
            Block::Table(table) => {
                let base = table.style.as_ref().map(|style| style.id.clone());
                let id = format!("{MARKDOWN_QUOTE_STYLE}{kind}-{}", base.as_deref().unwrap_or(""));
                ctx.styles.styles.entry(id.clone()).or_insert_with(|| FlowStyle {
                    name: format!("Markdown quote {kind} ({})", base.as_deref().unwrap_or("default")),
                    kind: StyleKind::Table,
                    based_on: base,
                    next: ctx.styles.default_paragraph.clone(),
                    ..FlowStyle::default()
                });
                if let Some(style) = &mut table.style {
                    style.id = id;
                }
                table.indent += 14 * EMU_PER_PT;
            }
        }
    }
    Ok(Some(blocks))
}

fn apply_quote_paragraph_style(
    paragraph: &mut FlowParagraph,
    kind: &str,
    callout_style: Option<(Rgb, Rgb)>,
    ctx: &mut ParseContext<'_>,
) {
    let base = paragraph.style.clone();
    let id = format!("{MARKDOWN_QUOTE_STYLE}{kind}-{}", base.as_deref().unwrap_or(""));
    ctx.styles.styles.entry(id.clone()).or_insert_with(|| FlowStyle {
        name: format!("Markdown quote {kind} ({})", base.as_deref().unwrap_or("default")),
        kind: StyleKind::Paragraph,
        based_on: base,
        next: ctx.styles.default_paragraph.clone(),
        ..FlowStyle::default()
    });
    paragraph.style = Some(id);
    let left = if paragraph.list.is_some() { paragraph.left } else { paragraph.direct.left.unwrap_or(0) };
    paragraph.direct.left = Some(left + 14 * EMU_PER_PT);
    if paragraph.direct.borders[3].is_none() || (callout_style.is_some() && paragraph.direct.borders[0].is_none()) {
        let accent = callout_style.map_or(Rgb(0xD0D7DE), |(accent, _)| accent);
        paragraph.direct.borders[3] = Some(Some(markdown_quote_border(accent)));
    }
    if let Some((_, background)) = callout_style {
        paragraph.direct.shading.get_or_insert(Some(background));
    }
    paragraph.resolve(&ctx.styles);
}

fn markdown_quote_border(color: Rgb) -> FlowBorder {
    FlowBorder {
        width: 635 * 18,
        color,
        style: BorderStyle::Single,
        space: 8 * EMU_PER_PT,
        art: None, auto: false, theme: None,
    }
}

const MARKDOWN_CALLOUT_TITLE_STYLE: &str = "IbisMarkdownCalloutTitle-";

// Three flags encode folding, an explicit title, and a blank before the body.
// Keep the kind last so it can contain hyphens.
fn markdown_callout_title(style: Option<&str>) -> Option<(&str, &str, bool, bool)> {
    let encoded = style?.strip_prefix(MARKDOWN_CALLOUT_TITLE_STYLE)?;
    let (flags, kind) = encoded.split_once('-')?;
    let [fold, title, blank] = *flags.as_bytes() else { return None };
    let fold = match fold {
        b'o' => "+",
        b'c' => "-",
        b'n' => "",
        _ => return None,
    };
    Some((kind, fold, title == b'1', blank == b'1'))
}

fn callout_colors(tone: &str) -> (Rgb, Rgb) {
    match tone {
        "TIP" => (Rgb(0x1A7F37), Rgb(0xEEFAF2)),
        "IMPORTANT" => (Rgb(0x8250DF), Rgb(0xF6F0FF)),
        "WARNING" => (Rgb(0x9A6700), Rgb(0xFFF8E6)),
        "CAUTION" => (Rgb(0xCF222E), Rgb(0xFFECEB)),
        _ => (Rgb(0x0969DA), Rgb(0xEDF5FF)),
    }
}

fn build_blockquote_blocks(
    lines: &[&str],
    ctx: &mut ParseContext<'_>,
    footnote_defs: &mut HashMap<String, String>,
    quote_depth: usize,
) -> Result<Vec<Block>, Error> {
    let Some((authored_kind, fold, title)) = lines.first()
        .and_then(|line| obsidian::callout(line))
    else {
        if let Some(blocks) = parse_structured_quote(lines, ctx, footnote_defs, quote_depth, None)? {
            return Ok(blocks);
        }
        return Ok(vec![Block::Paragraph(plain_quote_paragraph(lines, ctx))]);
    };
    let canonical = obsidian::canonical_callout_kind(authored_kind);
    let kind = canonical.unwrap_or(authored_kind);
    let definition = canonical.is_none().then(|| ctx.callout_definitions.get(authored_kind)).flatten();
    let displayed_title = title.or_else(|| definition?.get("title")?.as_str()).unwrap_or(kind);
    let tone = canonical.or_else(|| {
        obsidian::canonical_callout_kind(definition?.get("tone")?.as_str()?)
    }).unwrap_or("NOTE");
    let (accent, background) = callout_colors(tone);
    let body = &lines[1..];
    let blank_before_body = body.first().is_some_and(|line| line.trim().is_empty());
    let fold_flag = match fold { "+" => 'o', "-" => 'c', _ => 'n' };
    let id = format!("{MARKDOWN_CALLOUT_TITLE_STYLE}{fold_flag}{}{}-{kind}",
        u8::from(title.is_some()), u8::from(blank_before_body));
    ctx.styles.styles.entry(id.clone()).or_insert_with(|| FlowStyle {
        name: id.clone(),
        kind: StyleKind::Paragraph,
        based_on: ctx.styles.default_paragraph.clone(),
        next: ctx.styles.default_paragraph.clone(),
        run: RunFormat { bold: Some(true), color: Some(accent), ..RunFormat::default() },
        ..FlowStyle::default()
    });
    let displayed_title = displayed_title.to_owned();
    let mut heading = FlowParagraph {
        id: ctx.fresh_id(),
        style: Some(id),
        direct: ParaFormat {
            left: Some(14 * EMU_PER_PT),
            before: Some(4 * EMU_PER_PT),
            after: Some(4 * EMU_PER_PT),
            shading: Some(Some(background)),
            borders: [None, None, None, Some(Some(markdown_quote_border(accent)))],
            ..ParaFormat::default()
        },
        runs: if title.is_some() {
            parse_inlines(&displayed_title, ctx, &RunFormat::default())
        } else {
            vec![FlowRun::new(FlowRunKind::Text(displayed_title), FlowRunStyle::default())]
        },
        ..FlowParagraph::default()
    };
    heading.resolve(&ctx.styles);
    heading.normalize();
    let mut blocks = vec![Block::Paragraph(heading)];
    if body.iter().any(|line| !line.trim().is_empty()) {
        if let Some(body) = parse_structured_quote(body, ctx, footnote_defs, quote_depth, Some((accent, background)))? {
            blocks.extend(body);
        } else {
            let mut paragraph = plain_quote_paragraph(body, ctx);
            paragraph.direct.left = None;
            apply_quote_paragraph_style(&mut paragraph, "Next", Some((accent, background)), ctx);
            blocks.push(Block::Paragraph(paragraph));
        }
    }
    Ok(blocks)
}

fn plain_quote_paragraph(lines: &[&str], ctx: &mut ParseContext<'_>) -> FlowParagraph {
    let joined = lines.iter().map(|line| line.trim()).filter(|line| !line.is_empty())
        .collect::<Vec<_>>().join(" ");
    let mut paragraph = FlowParagraph {
        id: ctx.fresh_id(),
        style: ctx.styles.default_paragraph.clone(),
        direct: ParaFormat {
            left: Some(14 * EMU_PER_PT),
            before: Some(4 * EMU_PER_PT),
            after: Some(4 * EMU_PER_PT),
            borders: [None, None, None, Some(Some(markdown_quote_border(Rgb(0xD0D7DE))))],
            ..ParaFormat::default()
        },
        runs: parse_inlines(&joined, ctx, &RunFormat::default()),
        ..FlowParagraph::default()
    };
    paragraph.resolve(&ctx.styles);
    paragraph.normalize();
    paragraph
}

// ============================================================================
// Pipe Table parsing
// ============================================================================

fn has_unescaped_pipe(s: &str) -> bool {
    let mut escaped = false;
    for ch in s.chars() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '|' {
            return true;
        }
    }
    false
}

fn is_table_row(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty() && has_unescaped_pipe(s)
}

fn is_table_separator(s: &str) -> bool {
    if !is_table_row(s) {
        return false;
    }
    let cells = split_table_row(s);
    !cells.is_empty()
        && cells.iter().all(|c| {
            let t = c.trim().trim_start_matches(':').trim_end_matches(':');
            !t.is_empty() && t.chars().all(|ch| ch == '-')
        })
}

pub fn split_table_row(s: &str) -> Vec<String> {
    let trimmed = s.trim();
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = if inner.ends_with('|') && !inner.ends_with("\\|") {
        &inner[..inner.len() - 1]
    } else {
        inner
    };
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&'|') {
            cur.push('|');
            chars.next();
        } else if ch == '|' {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

fn parse_table_alignments(sep: &str) -> Vec<Option<FlowAlign>> {
    split_table_row(sep)
        .into_iter()
        .map(|c| {
            let t = c.trim();
            match (t.starts_with(':'), t.ends_with(':')) {
                (true, true) => Some(FlowAlign::Center),
                (false, true) => Some(FlowAlign::Right),
                (true, false) => Some(FlowAlign::Left),
                (false, false) => None,
            }
        })
        .collect()
}

fn table_colspan<'a>(cell: &'a str, row: &[String], column: usize) -> (&'a str, usize) {
    if let Some((text, marker)) = cell.strip_suffix(" -->").and_then(|cell| cell.rsplit_once("<!-- colspan:"))
        && let Ok(span) = marker.parse::<u32>()
        && span > 1
        && let Some(end) = column.checked_add(span as usize)
        && row.get(column + 1..end).is_some_and(|covered| covered.iter().all(String::is_empty))
    {
        return (text.trim_end(), span as usize);
    }
    (cell, 1)
}

pub(crate) const TABLE_BOOKMARK_MARKER: &str = "<!-- docx-bookmark:";
pub(crate) const NESTED_TABLE_START: &str = "<!-- nested-table: ";
pub(crate) const NESTED_TABLE_END: &str = " -->";

fn parse_nested_table(payload: &str, ctx: &mut ParseContext<'_>, depth: usize) -> Option<Block> {
    let decode_line = |line: &str| line.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
    let rows: Vec<_> = payload.split("<br>").map(decode_line).collect();
    let mut lines = rows.iter().map(String::as_str);
    let header = lines.next()?;
    let separator = lines.next()?;
    if !is_table_row(header) || !is_table_separator(separator) || !lines.clone().all(is_table_row) {
        return None;
    }
    Some(build_table_block(
        split_table_row(header),
        parse_table_alignments(separator),
        lines.map(split_table_row).collect(),
        ctx,
        depth,
    ))
}

pub(crate) const PPTX_NO_TABLE_HEADER: &str = "<!-- pptx-no-header -->";

/// Optional table geometry attached to the first cell of a form table.
struct FormTableLayout {
    columns: Vec<Emu>,
    align: FlowAlign,
    anchor: ibis_doc_model::CellAnchor,
    first_row_header: bool,
}

fn take_table_comment(cell: &mut String, prefix: &str) -> Option<String> {
    let (value, rest) = cell.strip_prefix(prefix)?.split_once(" -->")?;
    let value = value.to_owned();
    *cell = rest.trim_start().to_owned();
    Some(value)
}

fn form_table_layout(cell: &mut String, column_count: usize) -> Option<FormTableLayout> {
    let comment = take_table_comment(cell, "<!-- docx-table:")?;
    let [widths, align, anchor, header] = comment.split(';').collect::<Vec<_>>().try_into().ok()?;
    let columns = widths.split(',').map(|value: &str| {
        value.parse::<i64>().ok().filter(|twips| (1..=31680).contains(twips)).map(|twips| twips * 635)
    }).collect::<Option<Vec<_>>>()?;
    if columns.len() != column_count {
        return None;
    }
    Some(FormTableLayout {
        columns,
        align: match align { "left" => FlowAlign::Left, "center" => FlowAlign::Center, "right" => FlowAlign::Right, _ => return None },
        anchor: match anchor {
            "top" => ibis_doc_model::CellAnchor::Top,
            "center" => ibis_doc_model::CellAnchor::Center,
            "bottom" => ibis_doc_model::CellAnchor::Bottom,
            _ => return None,
        },
        first_row_header: header.parse().ok()?,
    })
}

fn form_row_height(cell: &mut String) -> RowHeight {
    let Some(comment) = take_table_comment(cell, "<!-- docx-row:") else { return RowHeight::Auto };
    let Some((rule, height)) = comment.split_once('=') else { return RowHeight::Auto };
    let Ok(height) = height.parse::<i64>() else { return RowHeight::Auto };
    if !(1..=31680).contains(&height) {
        return RowHeight::Auto;
    }
    match rule {
        "min" => RowHeight::AtLeast(height * 635),
        "exact" => RowHeight::Exact(height * 635),
        _ => RowHeight::Auto,
    }
}

const FORM_PARAGRAPH: &str = "<!-- docx-p:";
const FORM_RUN_SIZE: &str = "<!-- docx-size:";
const FORM_RUN_END: &str = "<!-- /docx-size -->";

fn form_paragraph_format(body: &str, fallback: Option<FlowAlign>) -> (&str, ParaFormat, RunFormat) {
    let mut paragraph = ParaFormat { align: fallback, ..Default::default() };
    let mut mark = RunFormat::default();
    let Some((properties, text)) = body.strip_prefix(FORM_PARAGRAPH).and_then(|s| s.split_once(" -->")) else {
        return (body, paragraph, mark);
    };
    let parts: Vec<_> = properties.split(';').collect();
    if let [align, before, after, line_spacing, size] = parts.as_slice() {
        paragraph.align = match *align {
            "left" => Some(FlowAlign::Left), "center" => Some(FlowAlign::Center), "right" => Some(FlowAlign::Right),
            "justify" => Some(FlowAlign::Justify), "distribute" => Some(FlowAlign::Distribute), _ => fallback,
        };
        if let Some((before, after, line)) = form_spacing(before, after, line_spacing) {
            paragraph.before = Some(before);
            paragraph.after = Some(after);
            paragraph.line = Some(line);
        }
        mark.size = size.parse().ok().filter(|n| (1..=14400).contains(n));
    }
    (text, paragraph, mark)
}

fn form_spacing(before: &str, after: &str, line_spacing: &str) -> Option<(Emu, Emu, LineHeight)> {
    let twips = |value: &str| value.parse::<i64>().ok().filter(|n| (0..=31680).contains(n)).map(|n| n * 635);
    let (rule, value) = line_spacing.split_once('=')?;
    let line = match rule {
        "auto" => value.parse().ok().filter(|n| (1..=31680).contains(n)).map(LineHeight::Auto),
        "min" => twips(value).map(LineHeight::AtLeast),
        "exact" => twips(value).map(LineHeight::Exact),
        _ => None,
    }?;
    Some((twips(before)?, twips(after)?, line))
}

fn form_spacing_value(paragraph: &FlowParagraph) -> String {
    let line = match paragraph.line {
        LineHeight::Auto(value) => format!("auto={value}"),
        LineHeight::AtLeast(value) => format!("min={}", value / 635),
        LineHeight::Exact(value) => format!("exact={}", value / 635),
    };
    format!("{};{};{line}", paragraph.space_before / 635, paragraph.space_after / 635)
}

fn form_paragraph_comment(paragraph: &FlowParagraph) -> String {
    let align = match paragraph.align {
        FlowAlign::Left => "left", FlowAlign::Center => "center", FlowAlign::Right => "right",
        FlowAlign::Justify => "justify", FlowAlign::Distribute => "distribute",
    };
    format!("{FORM_PARAGRAPH}{align};{};{} -->", form_spacing_value(paragraph), paragraph.mark_format.size.unwrap_or(0))
}

fn form_field_id(run: &FlowRun) -> Option<&str> {
    if !matches!(run.kind, FlowRunKind::PlainText { .. }) {
        return None;
    }
    let id = run.control.as_ref()?.tag.strip_prefix(crate::form_template::PREFIX)?;
    crate::form_template::valid_field_id(id).then_some(id)
}

#[derive(Clone, Default)]
struct TableCommentOptions {
    cant_split: bool,
    borderless: bool,
    no_header: bool,
    widths: Option<Vec<f64>>,
}

#[inline(never)]
fn parse_table_comment_directive(trimmed: &str) -> Option<TableCommentOptions> {
    let inner = trimmed
        .strip_prefix("<!--")?
        .strip_suffix("-->")?
        .trim();
    let spec = inner.strip_prefix("table:")?.trim();
    let mut opts = TableCommentOptions::default();
    for tok in spec.split_whitespace() {
        let low = tok.to_ascii_lowercase();
        match low.as_str() {
            "cant-split" | "cant_split" | "no-split" => opts.cant_split = true,
            "borderless" | "no-border" | "no-borders" => opts.borderless = true,
            "no-header" | "no_header" => opts.no_header = true,
            _ => {
                if let Some(raw_w) = low.strip_prefix("widths=") {
                    let parsed: Option<Vec<f64>> = raw_w
                        .split(',')
                        .map(|part| part.trim().trim_end_matches('%').parse::<f64>().ok())
                        .collect();
                    if let Some(ws) = parsed.filter(|v| !v.is_empty() && v.iter().all(|w| *w > 0.0)) {
                        opts.widths = Some(ws);
                    }
                }
            }
        }
    }
    Some(opts)
}

#[inline(never)]
fn parse_columns_directive_open(trimmed: &str) -> Option<(usize, Option<Vec<f64>>)> {
    let rest = trimmed
        .strip_prefix("::: columns")
        .or_else(|| trimmed.strip_prefix(":::columns"))?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let mut count = 2usize;
    let mut widths = None;
    for tok in rest.split_whitespace() {
        if let Ok(n) = tok.parse::<usize>()
            && (1..=6).contains(&n)
        {
            count = n;
        } else if let Some(raw_w) = tok.strip_prefix("widths=") {
            let parsed: Option<Vec<f64>> = raw_w
                .split(',')
                .map(|part| part.trim().trim_end_matches('%').parse::<f64>().ok())
                .collect();
            if let Some(ws) = parsed.filter(|v| !v.is_empty() && v.iter().all(|w| *w > 0.0)) {
                widths = Some(ws);
            }
        }
    }
    Some((count, widths))
}

#[inline(never)]
fn find_columns_directive_close(lines: &[&str], start: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut fence: Option<(char, usize)> = None;
    for (offset, raw) in lines[start..].iter().enumerate() {
        let trimmed = raw.trim();
        if let Some((fc, flen)) = fence {
            if trimmed.chars().take_while(|&c| c == fc).count() >= flen
                && trimmed.chars().all(|c| c == fc || c.is_whitespace())
            {
                fence = None;
            }
            continue;
        }
        if let Some((marker, _)) = opening_fence(trimmed) {
            if let Some(fc) = marker.chars().next() {
                fence = Some((fc, marker.chars().count()));
            }
            continue;
        }
        if trimmed == ":::" {
            depth -= 1;
            if depth == 0 {
                return Some(start + offset);
            }
        } else if parse_columns_directive_open(trimmed).is_some() {
            depth += 1;
        }
    }
    None
}

#[inline(never)]
fn build_columns_container_block(
    inner_lines: &[&str],
    declared_count: usize,
    widths: Option<&[f64]>,
    ctx: &mut ParseContext<'_>,
    footnote_defs: &mut HashMap<String, String>,
) -> Result<Block, Error> {
    use ibis_doc_model::{CellAnchor, FlowCell, FlowRow, FlowTable, RowHeight, TableLook};
    let mut chunks: Vec<Vec<&str>> = vec![Vec::new()];
    let mut fence: Option<(char, usize)> = None;
    for &line in inner_lines {
        let trimmed = line.trim();
        if let Some((fc, flen)) = fence {
            if trimmed.chars().take_while(|&c| c == fc).count() >= flen
                && trimmed.chars().all(|c| c == fc || c.is_whitespace())
            {
                fence = None;
            }
            chunks.last_mut().unwrap().push(line);
            continue;
        }
        if let Some((marker, _)) = opening_fence(trimmed) {
            if let Some(fc) = marker.chars().next() {
                fence = Some((fc, marker.chars().count()));
            }
            chunks.last_mut().unwrap().push(line);
            continue;
        }
        if matches!(trimmed, "|||" | "---col---") {
            chunks.push(Vec::new());
        } else {
            chunks.last_mut().unwrap().push(line);
        }
    }

    let col_count = declared_count.max(chunks.len()).clamp(1, 6);
    while chunks.len() < col_count {
        chunks.push(Vec::new());
    }

    let usable_width = (ctx.page.size.width - ctx.page.left - ctx.page.right).max(EMU_PER_INCH);
    let columns = if let Some(ws) = widths.filter(|w| w.len() == col_count) {
        let sum: f64 = ws.iter().sum();
        ws.iter()
            .map(|w| (((usable_width as f64) * (*w / sum)) / 635.0).round() as Emu * 635)
            .collect()
    } else {
        let col_w = (usable_width / col_count as Emu) / 635 * 635;
        vec![col_w; col_count]
    };

    let mut cells = Vec::with_capacity(col_count);
    for chunk in chunks.into_iter().take(col_count) {
        let col_md = chunk.join("\n");
        let mut col_blocks = if col_md.trim().is_empty() {
            Vec::new()
        } else {
            parse_blocks(&col_md, ctx, footnote_defs)?
        };
        if !matches!(col_blocks.last(), Some(Block::Paragraph(_))) {
            let mut empty = FlowParagraph {
                id: ctx.fresh_id(),
                style: ctx.styles.default_paragraph.clone(),
                ..FlowParagraph::default()
            };
            empty.resolve(&ctx.styles);
            col_blocks.push(Block::Paragraph(empty));
        }
        cells.push(FlowCell {
            id: ctx.fresh_id(),
            blocks: col_blocks,
            span: 1,
            borders: [None; 4],
            own_borders: [None; 4],
            diagonals: [None; 2],
            anchor: CellAnchor::Top,
            direction: ibis_doc_model::CellDirection::LrTb,
            margins: [40 * 635, 108 * 635, 40 * 635, 108 * 635],
            ..FlowCell::default()
        });
    }

    let row = FlowRow {
        id: ctx.fresh_id(),
        height: RowHeight::Auto,
        header: false,
        cant_split: true,
        cells,
        ..FlowRow::default()
    };

    Ok(Block::Table(FlowTable {
        id: ctx.fresh_id(),
        columns,
        rows: vec![row],
        indent: 0,
        align: FlowAlign::Left,
        cell_spacing: None,
        borders: [Some(None); 6],
        style: None,
        look: TableLook {
            first_row: false,
            last_row: false,
            first_column: false,
            last_column: false,
            no_hband: true,
            no_vband: true,
        },
        autofit: None,
        floating: None,
        ..FlowTable::default()
    }))
}

fn build_table_block(
    header_cells: Vec<String>,
    alignments: Vec<Option<FlowAlign>>,
    body_rows: Vec<Vec<String>>,
    ctx: &mut ParseContext<'_>,
    depth: usize,
) -> Block {
    build_table_block_with_options(header_cells, alignments, body_rows, ctx, depth, None)
}

#[inline(never)]
fn build_table_block_with_options(
    mut header_cells: Vec<String>,
    alignments: Vec<Option<FlowAlign>>,
    body_rows: Vec<Vec<String>>,
    ctx: &mut ParseContext<'_>,
    depth: usize,
    table_opts: Option<TableCommentOptions>,
) -> Block {
    let gfm_col_count = (!header_cells.is_empty()
        && header_cells.len() == alignments.len()
        && !header_cells.first().is_some_and(|cell| cell.contains("<!-- docx-table:")))
    .then_some(header_cells.len());
    let col_count = gfm_col_count.unwrap_or_else(|| {
        header_cells
            .len()
            .max(alignments.len())
            .max(body_rows.iter().map(Vec::len).max().unwrap_or(0))
            .max(1)
    });

    let layout = header_cells.first_mut().and_then(|cell| form_table_layout(cell, col_count));
    let first_row_header = if table_opts.as_ref().is_some_and(|o| o.no_header) {
        false
    } else {
        layout.as_ref().map(|layout| layout.first_row_header).unwrap_or_else(|| !header_cells.first_mut().is_some_and(|cell| {
            let Some(text) = cell.strip_prefix(PPTX_NO_TABLE_HEADER) else { return false };
            *cell = text.trim_start().to_owned();
            true
        }))
    };

    let borderless = table_opts.as_ref().is_some_and(|o| o.borderless);
    let force_cant_split = table_opts.as_ref().is_some_and(|o| o.cant_split);
    let total_width: Emu = if table_opts.as_ref().and_then(|o| o.widths.as_ref()).is_some() {
        (ctx.page.size.width - ctx.page.left - ctx.page.right).max(EMU_PER_INCH)
    } else {
        6 * EMU_PER_INCH
    };
    let col_w = (total_width / col_count as Emu) / 635 * 635;
    let columns = if let Some(ref opts) = table_opts
        && let Some(ref ws) = opts.widths
        && ws.len() == col_count
    {
        let sum: f64 = ws.iter().sum();
        ws.iter()
            .map(|w| (((total_width as f64) * (*w / sum)) / 635.0).round() as Emu * 635)
            .collect()
    } else {
        layout.as_ref().map_or_else(|| vec![col_w; col_count], |layout| layout.columns.clone())
    };

    let line = FlowBorder {
        width: 12_700 / 2,
        color: if layout.is_some() { Rgb::BLACK } else { Rgb(0xBFBFBF) },
        style: BorderStyle::Single,
        space: 0,
        art: None, auto: false, theme: None
    };

    let mut previous_merges = HashMap::new();
    let mut build_row = |mut cells_text: Vec<String>, is_header: bool, ctx: &mut ParseContext<'_>| -> FlowRow {
        let height = cells_text.first_mut().map_or(RowHeight::Auto, form_row_height);
        let styled_header = is_header && layout.is_none();
        let mut cells = Vec::with_capacity(col_count);
        let mut active_merges = HashMap::new();
        let mut c_idx = 0;
        while c_idx < col_count {
            let raw_cell = cells_text.get(c_idx).map(String::as_str).unwrap_or("");
            let (raw_cell, requested_merge) = if let Some(cell) = raw_cell.strip_suffix("<!-- vmerge:start -->") {
                (cell.trim_end(), VerticalMerge::Start)
            } else if let Some(cell) = raw_cell.strip_suffix("<!-- vmerge:continue -->") {
                (cell.trim_end(), VerticalMerge::Continue)
            } else {
                (raw_cell, VerticalMerge::None)
            };
            let (raw_cell, span) = table_colspan(raw_cell, &cells_text, c_idx);
            let (raw_cell, anchor) = raw_cell.strip_prefix("<!-- docx-anchor:")
                .and_then(|rest| rest.split_once(" -->"))
                .and_then(|(anchor, body)| Some((body.trim_start(), match anchor {
                    "top" => ibis_doc_model::CellAnchor::Top,
                    "center" => ibis_doc_model::CellAnchor::Center,
                    "bottom" => ibis_doc_model::CellAnchor::Bottom,
                    _ => return None,
                })))
                .unwrap_or_else(|| (raw_cell, layout.as_ref().map_or(ibis_doc_model::CellAnchor::Top, |layout| layout.anchor)));
            let merge = match requested_merge {
                VerticalMerge::Continue
                    if !form_paragraph_format(raw_cell, None).0.trim().is_empty() || previous_merges.get(&c_idx) != Some(&span) => VerticalMerge::None,
                merge => merge,
            };
            if merge != VerticalMerge::None {
                active_merges.insert(c_idx, span);
            }
            let align = alignments.get(c_idx).copied().flatten();
            let base_fmt = if styled_header {
                RunFormat {
                    bold: Some(true),
                    ..RunFormat::default()
                }
            } else {
                RunFormat::default()
            };
            let paragraph = |text: &str, ctx: &mut ParseContext<'_>| {
                let mut text = text.trim_start();
                let mut bookmarks = Vec::new();
                while let Some((name, tail)) = text.strip_prefix(TABLE_BOOKMARK_MARKER).and_then(|s| s.split_once(" -->")) {
                    if !is_word_bookmark(name) { break; }
                    bookmarks.push(name.to_owned());
                    text = tail.trim_start();
                }
                let (text, direct, mark_format) = form_paragraph_format(text, align);
                let parts: Vec<&str> = text.split("<br>").collect();
                let mut runs = Vec::new();
                for (pi, part) in parts.iter().enumerate() {
                    if pi > 0 {
                        runs.push(FlowRun::new(
                            FlowRunKind::LineBreak,
                            FlowRunStyle::default(),
                        ));
                    }
                    runs.extend(parse_inlines(part.trim(), ctx, &base_fmt));
                }
                let mut p = FlowParagraph {
                    id: ctx.fresh_id(),
                    style: ctx.styles.default_paragraph.clone(),
                    bookmarks,
                    table_style: Some("TableGrid".to_string()),
                    direct,
                    mark_format,
                    runs,
                    ..FlowParagraph::default()
                };
                p.resolve(&ctx.styles);
                p.normalize();
                Block::Paragraph(p)
            };
            let append_paragraphs = |text: &str, ctx: &mut ParseContext<'_>, blocks: &mut Vec<Block>| {
                let separator = format!("<br>{FORM_PARAGRAPH}");
                let mut tail = text;
                while let Some(position) = tail.find(&separator) {
                    blocks.push(paragraph(&tail[..position], ctx));
                    tail = &tail[position + "<br>".len()..];
                }
                blocks.push(paragraph(tail, ctx));
            };
            let mut blocks = Vec::new();
            let mut remaining = raw_cell;
            while depth < 8 {
                let Some((before, payload)) = remaining.split_once(NESTED_TABLE_START) else { break };
                let Some((payload, after)) = payload.split_once(NESTED_TABLE_END) else { break };
                let Some(table) = parse_nested_table(payload, ctx, depth + 1) else { break };
                let before = before.strip_suffix("<br>").unwrap_or(before);
                if !before.is_empty() {
                    append_paragraphs(before, ctx, &mut blocks);
                }
                blocks.push(table);
                remaining = after.strip_prefix("<br>").unwrap_or(after);
            }
            // Word requires a paragraph at the end of a table cell.
            append_paragraphs(remaining, ctx, &mut blocks);
            cells.push(FlowCell {
                id: ctx.fresh_id(),
                blocks,
                span: span as u32,
                merge,
                shading: (!borderless && styled_header).then_some(Rgb(0xF2F4F8)),
                borders: if borderless {
                    [None; 4]
                } else {
                    [Some(line), Some(line), Some(line), Some(line)]
                },
                own_borders: [None; 4],
                diagonals: [None; 2],
                anchor,
                direction: ibis_doc_model::CellDirection::LrTb,
                margins: [0, 108 * 635, 0, 108 * 635],
                no_wrap: false,
                ..FlowCell::default()
            });
            c_idx += span;
        }
        previous_merges = active_merges;
        FlowRow {
            id: ctx.fresh_id(),
            height,
            header: is_header,
            cant_split: force_cant_split,
            cells,
            ..FlowRow::default()
        }
    };

    let mut rows = Vec::with_capacity(1 + body_rows.len());
    rows.push(build_row(header_cells, first_row_header, ctx));
    for r in body_rows {
        rows.push(build_row(r, false, ctx));
    }

    let mut table = FlowTable {
        id: ctx.fresh_id(),
        columns,
        rows,
        indent: 0,
        align: layout.as_ref().map_or(FlowAlign::Left, |layout| layout.align),
        cell_spacing: None,
        borders: if borderless {
            [Some(None); 6]
        } else {
            [Some(Some(line)); 6]
        },
        style: if borderless {
            None
        } else {
            Some(TableStyleRef { id: "TableGrid".to_string(), row_band: 1, col_band: 1 })
        },
        look: TableLook { first_row: first_row_header, last_row: false, first_column: false, last_column: false, no_hband: borderless, no_vband: true },
        autofit: None,
        floating: None,
        ..FlowTable::default()
    };
    if !borderless {
        table.apply_style(&ctx.styles);
    }
    Block::Table(table)
}

// ============================================================================
// Native Office Chart block (` ```chart `)
// ============================================================================

#[derive(Clone, Default)]
struct ChartDataLabelSpec {
    show_value: bool,
    show_percent: bool,
    show_category: bool,
    show_series_name: bool,
    position: Option<LabelPosition>,
}

#[derive(Clone, Default)]
pub(super) struct ChartFenceOptions {
    series_colors: Vec<Option<Rgb>>,
    palette: Vec<Rgb>,
    data_labels: Option<ChartDataLabelSpec>,
    legend: Option<Option<Side>>,
    y_range: Option<(Option<f64>, Option<f64>)>,
    y2_range: Option<(Option<f64>, Option<f64>)>,
    combo_counts: Option<(usize, usize)>,
}

fn json_val_to_string(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => Some(s.trim().to_string()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn json_val_to_f64(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn parse_label_position(s: &str) -> Option<LabelPosition> {
    match s.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "center" | "ctr" => Some(LabelPosition::Center),
        "outside" | "outside-end" | "out-end" => Some(LabelPosition::OutsideEnd),
        "inside" | "inside-end" | "in-end" => Some(LabelPosition::InsideEnd),
        "inside-base" | "in-base" => Some(LabelPosition::InsideBase),
        "above" | "top" | "t" => Some(LabelPosition::Above),
        "below" | "bottom" | "b" => Some(LabelPosition::Below),
        "left" | "l" => Some(LabelPosition::Left),
        "right" | "r" => Some(LabelPosition::Right),
        "best-fit" | "auto" => Some(LabelPosition::BestFit),
        _ => None,
    }
}

fn parse_legend_option(v: &serde_json::Value) -> Option<Option<Side>> {
    match v {
        serde_json::Value::Bool(false) => Some(None),
        serde_json::Value::Bool(true) => Some(Some(Side::Bottom)),
        serde_json::Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "none" | "off" | "false" | "hidden" | "hide" => Some(None),
            "top" | "t" => Some(Some(Side::Top)),
            "bottom" | "b" => Some(Some(Side::Bottom)),
            "left" | "l" => Some(Some(Side::Left)),
            "right" | "r" => Some(Some(Side::Right)),
            _ => None,
        },
        _ => None,
    }
}

fn parse_axis_range_pair(v: &serde_json::Value) -> Option<(Option<f64>, Option<f64>)> {
    let arr = v.as_array()?;
    let min = arr.first().and_then(json_val_to_f64);
    let max = arr.get(1).and_then(json_val_to_f64);
    if min.is_some() || max.is_some() {
        Some((min, max))
    } else {
        None
    }
}

struct ParsedChartSeriesItem {
    name: String,
    values: Vec<Option<Number>>,
    is_line: Option<bool>,
    secondary_axis: bool,
    color: Option<Rgb>,
}

fn parse_chart_series_array(arr: &[serde_json::Value]) -> Vec<ParsedChartSeriesItem> {
    let mut out = Vec::new();
    for item in arr {
        match item {
            serde_json::Value::Object(obj) => {
                if let Some(vals_v) = obj.get("values").and_then(|v| v.as_array()) {
                    let name = obj
                        .get("name")
                        .or_else(|| obj.get("label"))
                        .and_then(json_val_to_string)
                        .unwrap_or_default();
                    let values = vals_v.iter().map(|x| json_val_to_f64(x).map(Number)).collect();
                    let is_line = obj
                        .get("type")
                        .or_else(|| obj.get("kind"))
                        .and_then(|v| v.as_str())
                        .and_then(|t| match t.trim().to_ascii_lowercase().as_str() {
                            "line" => Some(true),
                            "bar" | "column" | "col" => Some(false),
                            _ => None,
                        });
                    let secondary_axis = obj
                        .get("y2")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                        || obj
                            .get("axis")
                            .and_then(|v| v.as_str())
                            .is_some_and(|a| {
                                matches!(
                                    a.trim().to_ascii_lowercase().as_str(),
                                    "secondary" | "right" | "y2" | "2"
                                )
                            });
                    let color = obj.get("color").and_then(|v| v.as_str()).and_then(parse_hex_rgb);
                    out.push(ParsedChartSeriesItem {
                        name,
                        values,
                        is_line,
                        secondary_axis,
                        color,
                    });
                } else if obj.len() == 1
                    && let Some((k, v)) = obj.iter().next()
                    && let Some(vals_v) = v.as_array()
                {
                    let values = vals_v.iter().map(|x| json_val_to_f64(x).map(Number)).collect();
                    out.push(ParsedChartSeriesItem {
                        name: k.trim().to_string(),
                        values,
                        is_line: None,
                        secondary_axis: false,
                        color: None,
                    });
                }
            }
            serde_json::Value::String(s) => {
                if let Some((name, values)) = parse_yaml_series_item(s) {
                    out.push(ParsedChartSeriesItem {
                        name,
                        values,
                        is_line: None,
                        secondary_axis: false,
                        color: None,
                    });
                }
            }
            _ => {}
        }
    }
    out
}

struct ParsedChartBlockSpec {
    kind: NewChartKind,
    title: Option<String>,
    size: EmuSize,
    categories: Vec<String>,
    parsed_series: Vec<ParsedChartSeriesItem>,
    opts: ChartFenceOptions,
}

fn parse_chart_spec_from_map(map: &serde_json::Map<String, serde_json::Value>) -> ParsedChartBlockSpec {
    let mut kind = NewChartKind::ClusteredColumn;
    let mut title = None;
    let mut size = DEFAULT_CHART_SIZE;
    let mut categories = Vec::new();
    let mut parsed_series = Vec::new();
    let mut opts = ChartFenceOptions::default();

    if let Some(v) = map.get("type").or_else(|| map.get("kind")).or_else(|| map.get("chart")).and_then(|v| v.as_str()) {
        kind = parse_chart_kind(v);
    }
    if let Some(t) = map.get("title").and_then(json_val_to_string).filter(|s| !s.is_empty()) {
        title = Some(t);
    }
    if let Some(w_val) = map.get("width").and_then(json_val_to_string)
        && let Some(w) = parse_length_emu(&w_val, UnitlessLength::Millimeters)
    {
        size.width = w.max(EMU_PER_INCH);
    }
    if let Some(h_val) = map.get("height").and_then(json_val_to_string)
        && let Some(h) = parse_length_emu(&h_val, UnitlessLength::Millimeters)
    {
        size.height = h.max(EMU_PER_INCH);
    }
    if let Some(cats_v) = map
        .get("categories")
        .or_else(|| map.get("labels"))
        .or_else(|| map.get("x"))
    {
        match cats_v {
            serde_json::Value::Array(arr) => {
                categories = arr.iter().filter_map(json_val_to_string).collect();
            }
            serde_json::Value::String(s) => {
                categories = parse_yaml_string_list(s);
            }
            _ => {}
        }
    }
    if let Some(series_v) = map.get("series").or_else(|| map.get("data")).and_then(|v| v.as_array()) {
        parsed_series = parse_chart_series_array(series_v);
    }
    if let Some(dl_v) = map
        .get("data_labels")
        .or_else(|| map.get("show_values"))
        .or_else(|| map.get("show_data"))
    {
        let mut spec = ChartDataLabelSpec::default();
        let mut enabled = true;
        match dl_v {
            serde_json::Value::Bool(true) => {
                spec.show_value = true;
            }
            serde_json::Value::Bool(false) => enabled = false,
            serde_json::Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                "false" | "off" | "none" => enabled = false,
                "percent" | "pct" => spec.show_percent = true,
                "both" | "all" => {
                    spec.show_value = true;
                    spec.show_percent = true;
                }
                "category" | "cat" => spec.show_category = true,
                _ => spec.show_value = true,
            },
            _ => enabled = false,
        }
        if enabled {
            if map.get("show_percent").and_then(|v| v.as_bool()) == Some(true) {
                spec.show_percent = true;
            }
            if let Some(pos) = map
                .get("label_position")
                .or_else(|| map.get("data_label_position"))
                .and_then(|v| v.as_str())
                .and_then(parse_label_position)
            {
                spec.position = Some(pos);
            }
            opts.data_labels = Some(spec);
        }
    }
    if let Some(lv) = map.get("legend") {
        opts.legend = parse_legend_option(lv);
    }
    if let Some(cv) = map.get("colors").or_else(|| map.get("palette")).and_then(|v| v.as_array()) {
        opts.palette = cv.iter().filter_map(|v| v.as_str()).filter_map(parse_hex_rgb).collect();
    }
    let mut y_r = map.get("y_range").and_then(parse_axis_range_pair).unwrap_or((None, None));
    if let Some(ymin) = map.get("y_min").and_then(json_val_to_f64) {
        y_r.0 = Some(ymin);
    }
    if let Some(ymax) = map.get("y_max").and_then(json_val_to_f64) {
        y_r.1 = Some(ymax);
    }
    if y_r.0.is_some() || y_r.1.is_some() {
        opts.y_range = Some(y_r);
    }
    let mut y2_r = map.get("y2_range").and_then(parse_axis_range_pair).unwrap_or((None, None));
    if let Some(ymin) = map.get("y2_min").and_then(json_val_to_f64) {
        y2_r.0 = Some(ymin);
    }
    if let Some(ymax) = map.get("y2_max").and_then(json_val_to_f64) {
        y2_r.1 = Some(ymax);
    }
    if y2_r.0.is_some() || y2_r.1.is_some() {
        opts.y2_range = Some(y2_r);
    }

    ParsedChartBlockSpec {
        kind,
        title,
        size,
        categories,
        parsed_series,
        opts,
    }
}

fn finalize_combo_chart_series(
    kind: &mut NewChartKind,
    parsed_series: &mut Vec<ParsedChartSeriesItem>,
    opts: &mut ChartFenceOptions,
) {
    let any_line = parsed_series.iter().any(|s| s.is_line == Some(true));
    let any_bar = parsed_series.iter().any(|s| s.is_line == Some(false));
    let any_secondary = parsed_series.iter().any(|s| s.secondary_axis) || opts.y2_range.is_some();
    if matches!(
        *kind,
        NewChartKind::ComboColumnLine | NewChartKind::ComboColumnLineSecondaryAxis
    ) || (any_line
        && (any_bar
            || !matches!(
                *kind,
                NewChartKind::Line | NewChartKind::StackedLine | NewChartKind::PercentStackedLine
            )))
    {
        if any_secondary {
            *kind = NewChartKind::ComboColumnLineSecondaryAxis;
        } else if !matches!(
            *kind,
            NewChartKind::ComboColumnLine | NewChartKind::ComboColumnLineSecondaryAxis
        ) {
            *kind = NewChartKind::ComboColumnLine;
        }
    }

    if matches!(
        *kind,
        NewChartKind::ComboColumnLine | NewChartKind::ComboColumnLineSecondaryAxis
    ) && parsed_series.len() >= 2
    {
        let items = std::mem::take(parsed_series);
        let explicit_types = items.iter().any(|s| s.is_line.is_some());
        let mut bars = Vec::new();
        let mut lines = Vec::new();
        if explicit_types {
            for s in items {
                if s.is_line == Some(true) {
                    lines.push(s);
                } else {
                    bars.push(s);
                }
            }
        } else {
            let split_at = items.len() - 1;
            let mut it = items.into_iter();
            bars.extend(it.by_ref().take(split_at));
            lines.extend(it);
        }
        if !bars.is_empty() && !lines.is_empty() {
            opts.combo_counts = Some((bars.len(), lines.len()));
            *parsed_series = bars;
            parsed_series.extend(lines);
        } else if bars.is_empty() {
            *kind = NewChartKind::Line;
            *parsed_series = lines;
        } else {
            *kind = NewChartKind::ClusteredColumn;
            *parsed_series = bars;
        }
    }
    opts.series_colors = parsed_series.iter().map(|s| s.color).collect();
}

/// Build and register an editable native PPTX chart directly from a structured YAML `Value`
/// (e.g. a composite `policy-sheet` cell with `chart:`).
pub(super) fn emit_chart_from_yaml_value(
    val: &serde_json::Value,
    frame: EmuRect,
    slide_id: ibis_doc_model::SlideId,
    presentation: &mut Presentation,
    source: &mut crate::save::Source,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Result<Option<Shape>, Error> {
    let Some(map) = val.as_object() else {
        return Ok(None);
    };
    let mut parsed = parse_chart_spec_from_map(map);
    if parsed.parsed_series.is_empty() {
        return Ok(None);
    }
    finalize_combo_chart_series(&mut parsed.kind, &mut parsed.parsed_series, &mut parsed.opts);

    let temp_series: Vec<Series> = parsed
        .parsed_series
        .iter()
        .map(|s| Series {
            name: s.name.clone(),
            categories: parsed.categories.clone(),
            values: s.values.clone(),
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
        })
        .collect();
    let temp_chart = Chart {
        groups: vec![ChartGroup {
            kind: ChartType::Bar {
                horizontal: false,
                gap_width: 150,
                overlap: 0,
            },
            of_pie: None,
            grouping: Grouping::Standard,
            series: temp_series,
            axes: Vec::new(),
            three_d: None,
        }],
        ..Chart::empty()
    };
    let chart_data = crate::save::pptx_chart_data::workbook_from_chart(&temp_chart)?;
    let wb_pres = crate::read(&chart_data.workbook)?;

    let sid = fresh_shape_id();
    let mut chart_shape = source.new_chart_kind(presentation, slide_id, sid, frame, parsed.kind)?;
    if let ShapeKind::Chart(cbox) = &mut chart_shape.kind {
        let mut chart = (**cbox).clone();
        if let Some((bar_cnt, line_cnt)) = parsed.opts.combo_counts
            && chart.groups.len() >= 2
        {
            for (g_idx, want) in [bar_cnt, line_cnt].into_iter().enumerate() {
                let g = &mut chart.groups[g_idx];
                if !g.series.is_empty() {
                    while g.series.len() < want {
                        let mut extra = g.series.last().cloned().expect("group series");
                        extra.point_fills.clear();
                        g.series.push(extra);
                    }
                    g.series.truncate(want.max(1));
                }
            }
        }
        chart = crate::save::pptx_chart_data::chart_from_data(&chart, &wb_pres, &chart_data.series);
        if let Some(t) = &parsed.title {
            chart.title = match chart.title.take() {
                Some(mut existing) => {
                    existing.text = t.clone();
                    Some(existing)
                }
                None => Some(ChartTitle {
                    text: t.clone(),
                    style: ChartText::default(),
                    at: None,
                }),
            };
        }
        apply_chart_fence_options(&mut chart, &parsed.opts, parsed.categories.len());
        source.set_chart_data(sid, chart.clone(), chart_data);
        *cbox = Box::new(chart);
    }
    Ok(Some(chart_shape))
}

fn build_chart_block(content: &str, ctx: &mut ParseContext<'_>) -> Result<Block, Error> {
    let mut kind = NewChartKind::ClusteredColumn;
    let mut title: Option<String> = None;
    let mut size = DEFAULT_CHART_SIZE;
    let mut categories: Vec<String> = Vec::new();
    let mut parsed_series: Vec<ParsedChartSeriesItem> = Vec::new();
    let mut opts = ChartFenceOptions::default();

    // Try structured YAML mapping first (`serde_saphyr`), keeping compatibility with line/CSV fallback.
    if let Ok(serde_json::Value::Object(map)) = serde_saphyr::from_str::<serde_json::Value>(content) {
        let spec = parse_chart_spec_from_map(&map);
        kind = spec.kind;
        title = spec.title;
        size = spec.size;
        categories = spec.categories;
        parsed_series = spec.parsed_series;
        opts = spec.opts;
    }

    // Line-by-line + CSV fallback (handles `- name: X, values: [..]` without `{}` or CSV bodies).
    if parsed_series.is_empty() {
        let mut csv_lines: Vec<&str> = Vec::new();
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("- ") {
                if let Some((sname, svals)) = parse_yaml_series_item(rest) {
                    parsed_series.push(ParsedChartSeriesItem {
                        name: sname,
                        values: svals,
                        is_line: None,
                        secondary_axis: false,
                        color: None,
                    });
                    continue;
                }
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim();
                match key.as_str() {
                    "type" | "kind" | "chart" => {
                        kind = parse_chart_kind(val);
                        continue;
                    }
                    "title" => {
                        let t = unquote_yaml(val);
                        if !t.is_empty() {
                            title = Some(t);
                        }
                        continue;
                    }
                    "width" => {
                        if let Some(w) = parse_length_emu(val, UnitlessLength::Millimeters) {
                            size.width = w.max(EMU_PER_INCH);
                        }
                        continue;
                    }
                    "height" => {
                        if let Some(h) = parse_length_emu(val, UnitlessLength::Millimeters) {
                            size.height = h.max(EMU_PER_INCH);
                        }
                        continue;
                    }
                    "categories" | "labels" | "x" => {
                        if categories.is_empty() {
                            categories = parse_yaml_string_list(val);
                        }
                        continue;
                    }
                    "series" | "data" | "legend" | "colors" | "palette" | "data_labels" | "show_values"
                    | "label_position" | "y_range" | "y_min" | "y_max" | "y2_range" | "y2_min" | "y2_max"
                    | "badge" | "trend" | "trend_label" | "unit" | "y_unit" | "note" | "source" | "callout" => {
                        continue;
                    }
                    _ => {}
                }
            }
            if trimmed.contains(',') {
                csv_lines.push(trimmed);
            }
        }

        if parsed_series.is_empty() && !csv_lines.is_empty() {
            let rows: Vec<Vec<String>> = csv_lines
                .iter()
                .map(|l| l.split(',').map(|c| unquote_yaml(c.trim())).collect())
                .collect();
            if rows.len() >= 2 && rows[0].len() >= 2 {
                let header = &rows[0];
                categories = rows[1..]
                    .iter()
                    .map(|r| r.first().cloned().unwrap_or_default())
                    .collect();
                for col in 1..header.len() {
                    let name = header[col].clone();
                    let values = rows[1..]
                        .iter()
                        .map(|r| r.get(col).and_then(|s| s.trim().parse::<f64>().ok()).map(Number))
                        .collect();
                    parsed_series.push(ParsedChartSeriesItem {
                        name,
                        values,
                        is_line: None,
                        secondary_axis: false,
                        color: None,
                    });
                }
            }
        }
    }

    finalize_combo_chart_series(&mut kind, &mut parsed_series, &mut opts);
    let series_list = parsed_series
        .into_iter()
        .map(|s| (s.name, s.values))
        .collect();

    build_chart_block_from_spec(
        kind,
        title,
        size,
        categories,
        series_list,
        &[],
        false,
        None,
        None,
        Some(&opts),
        content,
        ctx,
    )
}

/// `pie showData` labels the slices. A mix of `bar` and `line` becomes one
/// group per series, in source order, so a later `bar` stays a column.
fn apply_mermaid_series_layout(chart: &mut Chart, series_kinds: &[NewChartKind], show_data: bool) {
    if show_data {
        for group in &mut chart.groups {
            if matches!(group.kind, ChartType::Pie { .. } | ChartType::Doughnut { .. }) {
                for series in &mut group.series {
                    series.labels = Some(DataLabels {
                        show_value: true,
                        show_percent: true,
                        position: Some(LabelPosition::BestFit),
                        ..DataLabels::default()
                    });
                }
            }
        }
    }
    let has_line = series_kinds.iter().any(|kind| *kind == NewChartKind::Line);
    let has_column = series_kinds.iter().any(|kind| *kind != NewChartKind::Line);
    if !has_line || !has_column {
        return;
    }
    let flat: Vec<Series> = chart.groups.iter().flat_map(|group| group.series.clone()).collect();
    if flat.len() != series_kinds.len() {
        return;
    }
    let bar_kind = chart
        .groups
        .iter()
        .find_map(|group| match group.kind {
            ChartType::Bar { horizontal: false, gap_width, overlap } => {
                Some(ChartType::Bar { horizontal: false, gap_width, overlap })
            }
            _ => None,
        })
        .unwrap_or(ChartType::Bar { horizontal: false, gap_width: 219, overlap: -27 });
    let axes = chart.groups.first().map(|group| group.axes.clone()).unwrap_or_default();
    let grouping = chart.groups.first().map(|group| group.grouping).unwrap_or_default();
    chart.groups = flat
        .into_iter()
        .enumerate()
        .map(|(index, series)| ChartGroup {
            kind: if series_kinds.get(index) == Some(&NewChartKind::Line) { ChartType::Line } else { bar_kind },
            of_pie: None,
            grouping,
            series: vec![series],
            axes: axes.clone(),
            three_d: None,
        })
        .collect();
}

/// The frontmatter `config` of a Mermaid `pie` / `xychart` on the native chart: series or slice
/// colours, value labels, the doughnut hole and the highlighted slice.
fn apply_mermaid_chart_style(chart: &mut Chart, style: &crate::mermaid::MermaidChartStyle, categories: &[String]) {
    if let Some(crate::mermaid::PieLegendPosition::Side(side)) = style.pie_legend
        && let Some(legend) = &mut chart.legend
    {
        legend.side = side;
        legend.source_position = Some(match side {
            Side::Top => LegendPosition::Top,
            Side::Bottom => LegendPosition::Bottom,
            Side::Left => LegendPosition::Left,
            Side::Right => LegendPosition::Right,
        });
    }
    let solid = |hex: &str| parse_hex_rgb(hex).map(|rgb| Fill::Solid(ibis_doc_model::Color::opaque(rgb)));
    let mut series_index = 0usize;
    for group in &mut chart.groups {
        let is_pie = matches!(group.kind, ChartType::Pie { .. } | ChartType::Doughnut { .. });
        if let (ChartType::Doughnut { hole, .. }, Some(ratio)) = (&mut group.kind, style.donut_hole) {
            *hole = ((ratio * 100.0).round() as u32).clamp(10, 90);
        }
        let is_line = matches!(group.kind, ChartType::Line);
        for series in &mut group.series {
            if is_pie {
                if !style.palette.is_empty() {
                    series.point_fills = (0..categories.len())
                        .filter_map(|i| solid(&style.palette[i % style.palette.len()]).map(|fill| (i, fill)))
                        .collect();
                }
                if let Some(at) = style.highlight.as_ref().and_then(|h| categories.iter().position(|c| c == h)) {
                    series.point_explosions = vec![(at, 15)];
                }
            } else {
                let color = style
                    .palette
                    .get(series_index % style.palette.len().max(1))
                    .and_then(|hex| parse_hex_rgb(hex))
                    .map(ibis_doc_model::Color::opaque);
                if let Some(color) = color {
                    if is_line {
                        match &mut series.stroke {
                            Some(stroke) => stroke.color = color,
                            None => series.stroke = Some(ibis_doc_model::Stroke::solid(color, 28_575)),
                        }
                    }
                    series.fill = Fill::Solid(color);
                }
                if style.data_labels {
                    series.labels = Some(DataLabels {
                        show_value: true,
                        position: Some(if is_line {
                            LabelPosition::Above
                        } else if style.data_labels_outside {
                            LabelPosition::OutsideEnd
                        } else {
                            LabelPosition::InsideEnd
                        }),
                        ..DataLabels::default()
                    });
                }
                series_index += 1;
            }
        }
    }
}

/// `xychart` `y-axis min --> max` fixes the value axis' scale.
fn apply_mermaid_value_range(chart: &mut Chart, y_range: Option<(f64, f64)>) {
    let Some((min, max)) = y_range else { return };
    for axis in chart.axes.iter_mut().filter(|axis| axis.kind == AxisKind::Value) {
        axis.min = Some(Number(min));
        axis.max = Some(Number(max));
    }
}

/// The value axis' fixed range, when the chart has one.
fn chart_value_range(chart: &Chart) -> Option<(f64, f64)> {
    let axis = chart.axes.iter().find(|axis| axis.kind == AxisKind::Value)?;
    Some((axis.min?.0, axis.max?.0))
}

/// Infer `NewChartKind` from a parsed or table-derived `Chart` model.
pub(super) fn infer_new_chart_kind(chart: &Chart) -> NewChartKind {
    if chart.groups.len() >= 2 {
        let g0 = &chart.groups[0];
        let g1 = &chart.groups[1];
        if matches!(g0.kind, ChartType::Bar { horizontal: false, .. })
            && matches!(g1.kind, ChartType::Line)
        {
            let has_two_val_axes = chart
                .axes
                .iter()
                .filter(|a| a.kind == AxisKind::Value)
                .count()
                >= 2;
            let diff_val_axis = !g0.axes.is_empty()
                && !g1.axes.is_empty()
                && g0.axes.get(1) != g1.axes.get(1);
            return if has_two_val_axes || diff_val_axis {
                NewChartKind::ComboColumnLineSecondaryAxis
            } else {
                NewChartKind::ComboColumnLine
            };
        }
        if matches!(g0.kind, ChartType::Area)
            && matches!(g1.kind, ChartType::Bar { horizontal: false, .. })
        {
            return NewChartKind::ComboAreaColumn;
        }
    }
    match chart.groups.as_slice() {
        [group] => match (group.kind, group.grouping) {
            (ChartType::Pie { .. }, _) => NewChartKind::Pie,
            (ChartType::Doughnut { .. }, _) => NewChartKind::Doughnut,
            (ChartType::Bar { horizontal: true, .. }, Grouping::PercentStacked) => {
                NewChartKind::PercentStackedBar
            }
            (ChartType::Bar { horizontal: true, .. }, Grouping::Stacked) => {
                NewChartKind::StackedBar
            }
            (ChartType::Bar { horizontal: true, .. }, _) => NewChartKind::ClusteredBar,
            (ChartType::Bar { horizontal: false, .. }, Grouping::PercentStacked) => {
                NewChartKind::PercentStackedColumn
            }
            (ChartType::Bar { horizontal: false, .. }, Grouping::Stacked) => {
                NewChartKind::StackedColumn
            }
            (ChartType::Bar { horizontal: false, .. }, _) => NewChartKind::ClusteredColumn,
            (ChartType::Line, Grouping::PercentStacked) => NewChartKind::PercentStackedLine,
            (ChartType::Line, Grouping::Stacked) => NewChartKind::StackedLine,
            (ChartType::Line, _) => NewChartKind::Line,
            (ChartType::Area, Grouping::PercentStacked) => NewChartKind::PercentStackedArea,
            (ChartType::Area, Grouping::Stacked) => NewChartKind::StackedArea,
            (ChartType::Area, _) => NewChartKind::Area,
            (ChartType::Radar { .. }, _) => NewChartKind::Radar,
            (ChartType::Scatter { .. }, _) => NewChartKind::Scatter,
            _ => NewChartKind::ClusteredColumn,
        },
        _ => NewChartKind::ClusteredColumn,
    }
}

/// Match each template group's series slot count to `src` before calling
/// `chart_from_data` so multi-group combo charts assign series to the right group.
pub(super) fn prepare_chart_group_sizes(template: &mut Chart, src: &Chart) {
    if template.groups.len() != src.groups.len() || src.groups.len() <= 1 {
        return;
    }
    for (dst_g, src_g) in template.groups.iter_mut().zip(&src.groups) {
        let want = src_g.series.len().max(1);
        if dst_g.series.is_empty() {
            continue;
        }
        while dst_g.series.len() < want {
            let mut extra = dst_g.series.last().cloned().expect("template group series");
            extra.point_fills.clear();
            extra.point_strokes.clear();
            extra.point_explosions.clear();
            if let Some(labels) = extra.labels.as_mut() {
                labels.points.clear();
            }
            dst_g.series.push(extra);
        }
        dst_g.series.truncate(want);
    }
}

/// Propagate labels, explicit RGB colors, markers, legend visibility/position, and
/// axis ranges from a source `Chart` onto a freshly instantiated slide `Chart`.
pub(super) fn apply_source_chart_formatting(chart: &mut Chart, src: &Chart) {
    if chart.groups.len() != src.groups.len() {
        copy_chart_group_topology(chart, src);
    } else if let (
        [ChartGroup { kind: ChartType::Doughnut { hole: dst_h, .. }, .. }],
        [ChartGroup { kind: ChartType::Doughnut { hole: src_h, .. }, .. }],
    ) = (chart.groups.as_mut_slice(), src.groups.as_slice())
    {
        *dst_h = *src_h;
    }

    for (dst_s, src_s) in chart
        .groups
        .iter_mut()
        .flat_map(|g| g.series.iter_mut())
        .zip(src.groups.iter().flat_map(|g| g.series.iter()))
    {
        if let Some(labels) = &src_s.labels {
            dst_s.labels = Some(labels.clone());
        }
        if matches!(src_s.fill, Fill::Solid(c) if c.theme.is_none()) {
            dst_s.fill = src_s.fill.clone();
            dst_s.has_format = true;
        }
        if !src_s.point_fills.is_empty() {
            dst_s.point_fills = src_s.point_fills.clone();
        }
        if !src_s.point_explosions.is_empty() {
            dst_s.point_explosions = src_s.point_explosions.clone();
        }
        if let Some(stroke) = &src_s.stroke
            && stroke.color.theme.is_none()
        {
            dst_s.stroke = Some(stroke.clone());
            dst_s.has_format = true;
        }
        if let Some(marker) = &src_s.marker {
            dst_s.marker = Some(marker.clone());
        }
    }

    if src.legend.is_none() && (!src.axes.is_empty() || src.mermaid_source.as_str().is_some()) {
        chart.legend = None;
    } else if let (Some(existing), Some(src_l)) = (&mut chart.legend, &src.legend)
        && src_l.source_position.is_some()
    {
        existing.side = src_l.side;
        existing.source_position = src_l.source_position;
        existing.layout = None;
    }

    for (dst_ax, src_ax) in chart
        .axes
        .iter_mut()
        .filter(|a| a.kind == AxisKind::Value)
        .zip(src.axes.iter().filter(|a| a.kind == AxisKind::Value))
    {
        if src_ax.min.is_some() {
            dst_ax.min = src_ax.min;
        }
        if src_ax.max.is_some() {
            dst_ax.max = src_ax.max;
        }
        if src_ax.major_unit.is_some() {
            dst_ax.major_unit = src_ax.major_unit;
        }
    }
}

/// A slide copy of a combo keeps each source group's kind and series count.
fn copy_chart_group_topology(chart: &mut Chart, src: &Chart) {
    if src.groups.len() <= 1 {
        return;
    }
    let flat: Vec<Series> = chart.groups.iter().flat_map(|group| group.series.clone()).collect();
    let src_count: usize = src.groups.iter().map(|group| group.series.len()).sum();
    if flat.len() != src_count {
        return;
    }
    let axes = chart.groups.first().map(|group| group.axes.clone()).unwrap_or_default();
    let mut offset = 0;
    let mut groups = Vec::new();
    for src_group in &src.groups {
        let count = src_group.series.len();
        groups.push(ChartGroup {
            kind: src_group.kind,
            of_pie: src_group.of_pie.clone(),
            grouping: src_group.grouping,
            series: flat[offset..offset + count].to_vec(),
            axes: if axes.is_empty() { src_group.axes.clone() } else { axes.clone() },
            three_d: src_group.three_d,
        });
        offset += count;
    }
    chart.groups = groups;
}

fn build_mermaid_block(content: &str, ctx: &mut ParseContext<'_>) -> Result<Block, Error> {
    match crate::mermaid::render_mermaid(content) {
        Some(crate::mermaid::MermaidOutput::Chart(spec)) => {
            if ctx.source.is_some() && ctx.baseline_pres.is_some() {
                // `xyChart.width` / `height` keep their aspect ratio at the default chart width.
                let size = match spec.style.size_px {
                    Some((w, h)) if w > 0 && h > 0 => EmuSize::new(
                        DEFAULT_CHART_SIZE.width,
                        DEFAULT_CHART_SIZE.width * h as Emu / w as Emu,
                    ),
                    _ => DEFAULT_CHART_SIZE,
                };
                build_chart_block_from_spec(
                    spec.kind,
                    spec.title,
                    size,
                    spec.categories,
                    spec.series,
                    &spec.series_kinds,
                    spec.show_data,
                    spec.y_range,
                    Some(&spec.style),
                    None,
                    content,
                    ctx,
                )
            } else if let Some((bytes, width_px, height_px)) =
                crate::mermaid::render_chart_spec_svg(&spec)
            {
                Ok(build_mermaid_svg_paragraph(bytes, width_px, height_px, content, ctx))
            } else {
                Ok(build_literal_diagram_code_block("mermaid", content, ctx))
            }
        }
        Some(crate::mermaid::MermaidOutput::Svg {
            bytes,
            width_px,
            height_px,
        }) => Ok(build_mermaid_svg_paragraph(
            bytes,
            width_px,
            height_px,
            content,
            ctx,
        )),
        None => Ok(build_literal_diagram_code_block("mermaid", content, ctx)),
    }
}

// Keep the delimiters in editable text so both Office formats can store the
// language and the source together, including edits made to the code.
fn build_literal_diagram_code_block(language: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    let mut fenced = String::new();
    write_named_fence(language, content, &mut fenced);
    build_code_block(fenced.trim_end_matches('\n'), ctx)
}

const BIBLIOGRAPHY_FENCE: &str = "word-bibliography";

fn bibliography_fence(text: &str) -> Option<(&str, &str)> {
    let (first, body) = text.trim_start_matches(['\n', '\r']).split_once('\n')?;
    let (marker, info) = opening_fence(first.trim_end())?;
    if info.trim() != BIBLIOGRAPHY_FENCE {
        return None;
    }
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        if closes_fence(line.trim(), marker) {
            let xml = body[..offset].trim();
            return crate::bibliography::is_sources(xml).then_some((xml, &body[offset + line.len()..]));
        }
        offset += line.len();
    }
    None
}

fn opening_fence(line: &str) -> Option<(&str, &str)> {
    let marker = *line.as_bytes().first()?;
    if !matches!(marker, b'`' | b'~') {
        return None;
    }
    let count = line.bytes().take_while(|&byte| byte == marker).count();
    let (fence, info) = line.split_at(count);
    (count >= 3 && (marker != b'`' || !info.contains('`'))).then_some((fence, info))
}

fn closes_fence(line: &str, marker: &str) -> bool {
    line.strip_prefix(marker).is_some_and(|tail| {
        tail.trim_end().bytes().all(|byte| byte == marker.as_bytes()[0])
    })
}

/// Track fenced content when scanning slide separators or speaker notes.
fn is_fenced_line<'a>(line: &'a str, fence: &mut Option<&'a str>) -> bool {
    if let Some(marker) = *fence {
        if closes_fence(line, marker) {
            *fence = None;
        }
        true
    } else if let Some((marker, _)) = opening_fence(line) {
        *fence = Some(marker);
        true
    } else {
        false
    }
}

const BPMN_YAML_DIAGNOSTIC_PREFIX: &str = "BPMN YAML: ";
const PLANTUML_DIAGNOSTIC_PREFIX: &str = "PlantUML: ";

/// Recover the editable fence, omitting the derived diagnostic shown in Office.
fn literal_diagram_fence(text: &str) -> Option<&str> {
    let (text, languages): (_, &[&str]) = if text.starts_with(BPMN_YAML_DIAGNOSTIC_PREFIX) {
        (text.split_once('\n')?.1, &["bpmn-yaml"])
    } else if text.starts_with(PLANTUML_DIAGNOSTIC_PREFIX) {
        (text.split_once('\n')?.1, &["plantuml", "puml"])
    } else {
        (text, &["bpmn-yaml", "mermaid"])
    };
    let (first, remaining) = text.split_once('\n')?;
    let (marker, info) = opening_fence(first)?;
    if !languages.contains(&info) {
        return None;
    }
    let mut lines = remaining.lines();
    let last = lines.next_back()?;
    (closes_fence(last, marker) && !lines.any(|line| closes_fence(line.trim(), marker)))
        .then_some(text)
}

fn is_literal_diagram_fence(text: &str) -> bool {
    literal_diagram_fence(text).is_some()
}

struct PendingPlantUml {
    fence_lang: String,
    fence_info: String,
    content: String,
}

const DIAGRAM_SPACING: i64 = 6 * EMU_PER_PT;

fn plantuml_body_area(page: &PageSetup) -> EmuSize {
    let width = page.size.width - page.left - page.right - if page.gutter_at_top { 0 } else { page.gutter };
    let width = page.columns.layout(width).into_iter().map(|(_, width)| width).min().unwrap_or(width);
    let height = page.size.height - page.top - page.bottom - if page.gutter_at_top { page.gutter } else { 0 };
    EmuSize::new(width.max(1), (height - 2 * DIAGRAM_SPACING).max(1))
}

fn build_plantuml_block(
    fence_lang: &str,
    fence_info: &str,
    content: &str,
    ctx: &mut ParseContext<'_>,
) -> Block {
    if ctx.target == MarkdownTarget::Document {
        let id = ctx.fresh_id();
        ctx.pending_plantuml.insert(id, PendingPlantUml {
            fence_lang: fence_lang.to_owned(), fence_info: fence_info.to_owned(), content: content.to_owned(),
        });
        return Block::Paragraph(FlowParagraph { id, ..FlowParagraph::default() });
    }
    render_plantuml_block(fence_lang, fence_info, content, None, ctx)
}

fn render_plantuml_in_sections(blocks: &mut [Block], ctx: &mut ParseContext<'_>) {
    let mut area = plantuml_body_area(&ctx.page);
    // Section properties belong to the preceding content and may sit on the diagram itself.
    for block in blocks.iter_mut().rev() {
        let Block::Paragraph(paragraph) = block else { continue };
        if let Some(section) = &paragraph.section {
            area = plantuml_body_area(&section.page);
        }
        let Some(pending) = ctx.pending_plantuml.remove(&paragraph.id) else { continue };
        let Block::Paragraph(mut rendered) = render_plantuml_block(
            &pending.fence_lang, &pending.fence_info, &pending.content, Some(area), ctx,
        ) else { unreachable!("PlantUML produces a picture or code paragraph") };
        rendered.id = paragraph.id;
        rendered.section = paragraph.section.take();
        rendered.section_break = paragraph.section_break;
        *paragraph = rendered;
    }
}

fn render_plantuml_block(
    fence_lang: &str,
    fence_info: &str,
    content: &str,
    area: Option<EmuSize>,
    ctx: &mut ParseContext<'_>,
) -> Block {
    let to_px = |emu: i64| (emu / EMU_PER_PX).clamp(1, u32::MAX as i64) as u32;
    let viewport = area.map(|area| (to_px(area.width), to_px(area.height)));
    let rendered = crate::mermaid::render_plantuml_in_viewport(content, viewport);
    let has_blocking = rendered.unsupported.iter().any(|u| matches!(u.kind, "macro" | "timing" | "diagram-type"));
    if !has_blocking {
        if let Some(issue) = rendered.unsupported.iter().find(|u| u.kind == "fit") {
            let mut text = format!("{PLANTUML_DIAGNOSTIC_PREFIX}{}\n", issue.reason);
            write_named_fence(fence_lang, content, &mut text);
            return build_code_block(text.trim_end_matches('\n'), ctx);
        }
        if let Some(crate::mermaid::MermaidOutput::Svg { bytes, width_px, height_px }) = rendered.output {
            let marker = format!("__plantuml__:{fence_lang}");
            let size = diagram_picture_size(width_px, height_px, area);
            return build_sized_picture_paragraph(MediaFormat::Svg, bytes, size, &marker, content, ctx);
        }
    }
    build_styled_code_block(content, fence_info, ctx)
}

fn build_mermaid_svg_paragraph(
    bytes: Vec<u8>,
    width_px: u32,
    height_px: u32,
    content: &str,
    ctx: &mut ParseContext<'_>,
) -> Block {
    build_diagram_svg_paragraph(bytes, width_px, height_px, "__mermaid__", content, ctx)
}

fn build_diagram_svg_paragraph(
    bytes: Vec<u8>,
    width_px: u32,
    height_px: u32,
    marker_title: &str,
    content: &str,
    ctx: &mut ParseContext<'_>,
) -> Block {
    build_picture_paragraph(MediaFormat::Svg, bytes, width_px, height_px, marker_title, content, ctx)
}

fn build_picture_paragraph(
    format: MediaFormat,
    bytes: Vec<u8>,
    width_px: u32,
    height_px: u32,
    marker_title: &str,
    content: &str,
    ctx: &mut ParseContext<'_>,
) -> Block {
    let size = diagram_picture_size(width_px, height_px, None);
    build_sized_picture_paragraph(format, bytes, size, marker_title, content, ctx)
}

fn diagram_picture_size(width_px: u32, height_px: u32, area: Option<EmuSize>) -> EmuSize {
    let raw_w = width_px.max(1) as i64 * EMU_PER_PX;
    let raw_h = height_px.max(1) as i64 * EMU_PER_PX;
    if let Some(area) = area {
        let scale = (area.width as f64 / raw_w as f64).min(area.height as f64 / raw_h as f64).min(1.0);
        return EmuSize::new(((raw_w as f64 * scale).floor() as i64).max(1), ((raw_h as f64 * scale).floor() as i64).max(1));
    }
    let max_w = 6 * EMU_PER_INCH;
    if raw_w > max_w {
        EmuSize::new(max_w, (raw_h * max_w / raw_w).max(EMU_PER_PT * 10))
    } else {
        EmuSize::new(raw_w, raw_h)
    }
}

fn build_sized_picture_paragraph(
    format: MediaFormat,
    bytes: Vec<u8>,
    size: EmuSize,
    marker_title: &str,
    content: &str,
    ctx: &mut ParseContext<'_>,
) -> Block {
    let media_id = ctx.fresh_media_id();
    ctx.media.push(Media {
        id: media_id,
        format,
        data: bytes.into(),
    });
    let mut look = PictureLook::default();
    look.alt_text.title = marker_title.to_string();
    look.alt_text.description = content.to_string();
    let mut p = FlowParagraph {
        id: ctx.fresh_id(),
        style: ctx.styles.default_paragraph.clone(),
        direct: ParaFormat {
            align: Some(FlowAlign::Center),
            before: Some(DIAGRAM_SPACING),
            after: Some(DIAGRAM_SPACING),
            ..ParaFormat::default()
        },
        runs: vec![FlowRun::new(
            FlowRunKind::Picture {
                media: media_id,
                size,
                look,
            },
            FlowRunStyle::default(),
        )],
        ..FlowParagraph::default()
    };
    p.resolve(&ctx.styles);
    Block::Paragraph(p)
}

fn parse_svg_dimensions(svg: &str) -> (u32, u32) {
    let tag_end = svg.find('>').unwrap_or(svg.len());
    let header = &svg[..tag_end];
    let extract_attr = |name: &str| -> Option<f64> {
        let needle = format!("{name}=");
        let pos = header.find(&needle)?;
        let rest = &header[pos + needle.len()..];
        let quote = rest.chars().next()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        let val = rest[1..].split(quote).next()?;
        let num: String = val
            .trim()
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        num.parse::<f64>().ok().filter(|v| *v > 0.0 && v.is_finite())
    };
    if let (Some(w), Some(h)) = (extract_attr("width"), extract_attr("height")) {
        return ((w.round() as u32).clamp(64, 2400), (h.round() as u32).clamp(64, 2400));
    }
    if let Some(pos) = header.find("viewBox=") {
        let rest = &header[pos + "viewBox=".len()..];
        if let Some(quote) = rest.chars().next().filter(|&c| c == '"' || c == '\'') {
            if let Some(val) = rest[1..].split(quote).next() {
                let nums: Vec<f64> = val
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .filter(|s| !s.is_empty())
                    .filter_map(|s| s.parse::<f64>().ok())
                    .collect();
                if nums.len() == 4 && nums[2] > 0.0 && nums[3] > 0.0 {
                    return (
                        (nums[2].round() as u32).clamp(64, 2400),
                        (nums[3].round() as u32).clamp(64, 2400),
                    );
                }
            }
        }
    }
    (720, 420)
}

#[inline(never)]
fn build_fenced_block(
    lang: &str,
    fence_info: &str,
    content: &str,
    ctx: &mut ParseContext<'_>,
) -> Result<Block, Error> {
    let first = lang.split_whitespace().next().unwrap_or("");
    let block = match first {
        "math" | "latex" | "tex" => build_display_math_block(content, None, ctx),
        "chart" => build_chart_block(content, ctx)?,
        "mermaid" => build_mermaid_block(content, ctx)?,
        "plantuml" | "puml" => build_plantuml_block(first, fence_info, content, ctx),
        "svg" => build_svg_block(content, ctx),
        "qr" | "qrcode" => build_qr_block(fence_info, content, ctx),
        "link" | "url" => build_link_card_block(content, ctx),
        "browser" | "window" => build_browser_block(fence_info, content, ctx),
        "dot" | "graphviz" => build_dot_block(fence_info, content, ctx),
        "d2" => build_d2_block(fence_info, content, ctx),
        "ascii-art" | "aasvg" | "ditaa" | "rfc-diagram" => build_ascii_art_block(fence_info, content, ctx),
        "bpmn" | "bpmn-yaml" => build_bpmn_block(first, fence_info, content, ctx),
        "policy" | "policy-list" if ctx.target == MarkdownTarget::Document => {
            if let Some(tbl) = build_policy_table_block(first, fence_info, content, ctx) {
                tbl
            } else {
                build_styled_code_block(content, fence_info, ctx)
            }
        }
        _ if sorane_mark_bridge::is_delegated_svg_fence(
            fence_info,
            ctx.target == MarkdownTarget::Document,
        ) => {
            build_sorane_mark_svg_block(fence_info, content, ctx)
        }
        kind if design_spec::is_spec(kind) => build_design_spec_block(fence_info, content, ctx),
        kind if ctx.target == MarkdownTarget::Document && spec_blocks::is_docx_spec_table_block(kind) => {
            if let Some(tbl) = spec_blocks::render_docx_spec_table(kind, content) {
                build_table_block(tbl.headers, tbl.alignments, tbl.rows, ctx, 0)
            } else {
                build_styled_code_block(content, fence_info, ctx)
            }
        }
        kind if standards::is_standards_table_block(kind) => {
            if let Some(tbl) = standards::render_standards_docx_table(kind, content) {
                build_table_block(tbl.headers, tbl.alignments, tbl.rows, ctx, 0)
            } else {
                build_styled_code_block(content, fence_info, ctx)
            }
        }
        "csv" | "tsv" => {
            let delim = if first == "tsv" { '\t' } else { ',' };
            if let Some(tbl) = build_csv_table_block(content, delim, ctx, 0) {
                tbl
            } else {
                build_styled_code_block(content, fence_info, ctx)
            }
        }
        _ => build_styled_code_block(content, fence_info, ctx),
    };
    Ok(block)
}

#[inline(never)]
fn build_bpmn_block(language: &str, fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    use crate::bpmn;
    let (result, marker) = if language == "bpmn-yaml" {
        (bpmn::yaml_to_xml(content).and_then(|xml| bpmn::render(xml.as_bytes())), bpmn::YAML_MARKER)
    } else {
        (bpmn::render(content.as_bytes()), bpmn::XML_MARKER)
    };
    match result {
        Ok((svg, width, height)) => {
            build_diagram_svg_paragraph(svg.into_bytes(), width, height, marker, content, ctx)
        }
        Err(error) if language == "bpmn-yaml" => {
            let message = error.to_string().lines().collect::<Vec<_>>().join(" ");
            let mut source = format!("{BPMN_YAML_DIAGNOSTIC_PREFIX}{message}\n");
            write_named_fence(language, content, &mut source);
            build_code_block(source.trim_end_matches('\n'), ctx)
        }
        Err(_) => build_styled_code_block(content, fence_info, ctx),
    }
}

#[inline(never)]
fn collect_policy_titles_from_markdown(source: &str) -> Option<Box<HashMap<String, String>>> {
    if !source.contains("policy") {
        return None;
    }
    let mut titles = HashMap::new();
    let mut in_fence: Option<(char, usize, String)> = None;
    let mut buf = String::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some((ch, width, ref lang)) = in_fence {
            let close_w = trimmed.chars().take_while(|&c| c == ch).count();
            if close_w >= width && trimmed[close_w * ch.len_utf8()..].trim().is_empty() {
                if matches!(lang.as_str(), "policy" | "policy-list")
                    && let Ok(items) = sorane_mark::parse_policy_fence(&buf)
                {
                    for item in items {
                        titles.entry(item.id).or_insert(item.title);
                    }
                }
                buf.clear();
                in_fence = None;
            } else {
                buf.push_str(line);
                buf.push('\n');
            }
            continue;
        }
        let first = trimmed.chars().next();
        if matches!(first, Some('`' | '~')) {
            let ch = first.unwrap();
            let width = trimmed.chars().take_while(|&c| c == ch).count();
            if width >= 3 {
                let info = trimmed[width * ch.len_utf8()..].trim();
                let lang = info
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                buf.clear();
                in_fence = Some((ch, width, lang));
            }
        }
    }
    (!titles.is_empty()).then(|| Box::new(titles))
}

#[inline(never)]
fn build_policy_table_block(
    lang: &str,
    fence_info: &str,
    content: &str,
    ctx: &mut ParseContext<'_>,
) -> Option<Block> {
    let items = sorane_mark::parse_policy_fence(content).ok()?;
    if items.is_empty() {
        return None;
    }
    let explicit_cols = fence_info
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("columns="))
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&c| c == 1 || c == 2);
    let cols = explicit_cols.unwrap_or(if lang == "policy-list" || items.len() > 1 { 2 } else { 1 });

    let usable_width = ctx
        .page
        .size
        .width
        .saturating_sub(ctx.page.left)
        .saturating_sub(ctx.page.right);
    let total_width: Emu = if usable_width >= 4 * EMU_PER_INCH {
        usable_width
    } else {
        6 * EMU_PER_INCH
    };
    let col_w = (total_width / cols as Emu) / 635 * 635;
    let columns = vec![col_w; cols];
    let line = FlowBorder {
        width: 12_700 / 2,
        color: Rgb::BLACK,
        style: BorderStyle::Single,
        space: 0,
        art: None,
        auto: false,
        theme: None,
    };

    let mut rows = Vec::new();
    for chunk in items.chunks(cols) {
        let mut cells = Vec::with_capacity(cols);
        for c_idx in 0..cols {
            cells.push(build_policy_cell(chunk.get(c_idx), line, ctx));
        }
        rows.push(FlowRow {
            id: ctx.fresh_id(),
            height: ibis_doc_model::RowHeight::Auto,
            header: false,
            cant_split: true,
            cells,
            ..FlowRow::default()
        });
    }

    let mut table = FlowTable {
        id: ctx.fresh_id(),
        columns,
        rows,
        indent: 0,
        align: FlowAlign::Left,
        cell_spacing: None,
        borders: [Some(Some(line)); 6],
        style: Some(TableStyleRef {
            id: "TableGrid".to_string(),
            row_band: 1,
            col_band: 1,
        }),
        look: TableLook {
            first_row: false,
            last_row: false,
            first_column: false,
            last_column: false,
            no_hband: true,
            no_vband: true,
        },
        autofit: None,
        floating: None,
        ..FlowTable::default()
    };
    table.apply_style(&ctx.styles);
    Some(Block::Table(table))
}

#[inline(never)]
fn make_policy_para(
    runs: Vec<FlowRun>,
    left_emu: Option<Emu>,
    first_line_emu: Option<Emu>,
    after_pt: i64,
    ctx: &mut ParseContext<'_>,
) -> Block {
    let mut p = FlowParagraph {
        id: ctx.fresh_id(),
        style: ctx.styles.default_paragraph.clone(),
        table_style: Some("TableGrid".to_string()),
        direct: ParaFormat {
            left: left_emu,
            first_line: first_line_emu,
            before: Some(0),
            after: Some(after_pt * EMU_PER_PT),
            ..ParaFormat::default()
        },
        runs,
        ..FlowParagraph::default()
    };
    p.resolve(&ctx.styles);
    p.normalize();
    Block::Paragraph(p)
}

#[inline(never)]
fn build_policy_cell(
    item: Option<&sorane_mark::PolicyItem>,
    line: FlowBorder,
    ctx: &mut ParseContext<'_>,
) -> FlowCell {
    let mut blocks = Vec::new();
    if let Some(item) = item {
        let bold_fmt = RunFormat {
            bold: Some(true),
            ..RunFormat::default()
        };
        let title_runs = parse_inlines(&format!("{}　{}", item.id, item.title), ctx, &bold_fmt);
        blocks.push(make_policy_para(title_runs, None, None, 2, ctx));

        if !item.overview.is_empty() {
            let hdr = parse_inlines("【取組概要】", ctx, &bold_fmt);
            blocks.push(make_policy_para(hdr, None, None, 1, ctx));
            for entry in &item.overview {
                let mut runs = vec![FlowRun::new(
                    FlowRunKind::Text("・ ".to_string()),
                    FlowRunStyle::default(),
                )];
                runs.extend(parse_inlines(entry, ctx, &RunFormat::default()));
                blocks.push(make_policy_para(
                    runs,
                    Some(10 * EMU_PER_PT),
                    Some(-10 * EMU_PER_PT),
                    1,
                    ctx,
                ));
            }
        }

        if !item.goals.is_empty() {
            let hdr = parse_inlines("【目標と取組期限】", ctx, &bold_fmt);
            blocks.push(make_policy_para(hdr, None, None, 1, ctx));
            for entry in &item.goals {
                let mut runs = vec![FlowRun::new(
                    FlowRunKind::Text("・ ".to_string()),
                    FlowRunStyle::default(),
                )];
                runs.extend(parse_inlines(entry, ctx, &RunFormat::default()));
                blocks.push(make_policy_para(
                    runs,
                    Some(10 * EMU_PER_PT),
                    Some(-10 * EMU_PER_PT),
                    1,
                    ctx,
                ));
            }
        }

        let lead = item.lead_ministry.as_deref().unwrap_or("—");
        let related = if item.related_ministries.is_empty() {
            "—".to_string()
        } else {
            item.related_ministries.join("　")
        };
        let mut min_runs = parse_inlines("【主担当府省庁】 ", ctx, &bold_fmt);
        min_runs.extend(parse_inlines(&format!("{lead}　"), ctx, &RunFormat::default()));
        min_runs.extend(parse_inlines("【関係府省庁】 ", ctx, &bold_fmt));
        min_runs.extend(parse_inlines(&related, ctx, &RunFormat::default()));
        blocks.push(make_policy_para(min_runs, None, None, 0, ctx));
    } else {
        blocks.push(make_policy_para(Vec::new(), None, None, 0, ctx));
    }

    FlowCell {
        id: ctx.fresh_id(),
        blocks,
        span: 1,
        merge: ibis_doc_model::VerticalMerge::None,
        shading: None,
        borders: [Some(line), Some(line), Some(line), Some(line)],
        own_borders: [None; 4],
        diagonals: [None; 2],
        anchor: ibis_doc_model::CellAnchor::Top,
        direction: ibis_doc_model::CellDirection::LrTb,
        margins: [60 * 635, 110 * 635, 60 * 635, 110 * 635],
        no_wrap: false,
        ..FlowCell::default()
    }
}

#[inline(never)]
fn try_push_policy_refs_blocks(
    content: &str,
    fence_info: &str,
    ctx: &mut ParseContext<'_>,
    blocks: &mut Vec<Block>,
) -> bool {
    let Some(mut built) = build_policy_refs_blocks(content, fence_info, ctx) else {
        return false;
    };
    blocks.append(&mut built);
    true
}

#[inline(never)]
fn build_policy_refs_blocks(
    content: &str,
    fence_info: &str,
    ctx: &mut ParseContext<'_>,
) -> Option<Vec<Block>> {
    let ids = sorane_mark::parse_policy_refs_fence(content).ok()?;
    if ids.is_empty() {
        return None;
    }
    let heading = fence_info
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("title="))
        .map(|s| s.trim_matches(['"', '\'']).to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "【施策例】".to_string());

    let bold_fmt = RunFormat {
        bold: Some(true),
        ..RunFormat::default()
    };
    let mut blocks = Vec::with_capacity(1 + ids.len());

    let mut hdr_p = FlowParagraph {
        id: ctx.fresh_id(),
        style: ctx.styles.default_paragraph.clone(),
        direct: ParaFormat {
            before: Some(4 * EMU_PER_PT),
            after: Some(1 * EMU_PER_PT),
            keep_next: Some(true),
            ..ParaFormat::default()
        },
        runs: parse_inlines(&heading, ctx, &bold_fmt),
        ..FlowParagraph::default()
    };
    hdr_p.resolve(&ctx.styles);
    hdr_p.normalize();
    blocks.push(Block::Paragraph(hdr_p));

    for id in ids {
        let title = ctx
            .policy_titles
            .as_deref()
            .and_then(|map| map.get(&id))
            .cloned();
        let line_text = match title {
            Some(t) if !t.is_empty() => format!("・ {id}　{t}"),
            _ => format!("・ {id}"),
        };
        let mut p = FlowParagraph {
            id: ctx.fresh_id(),
            style: ctx.styles.default_paragraph.clone(),
            direct: ParaFormat {
                left: Some(12 * EMU_PER_PT),
                first_line: Some(-12 * EMU_PER_PT),
                before: Some(0),
                after: Some(1 * EMU_PER_PT),
                ..ParaFormat::default()
            },
            runs: parse_inlines(&line_text, ctx, &RunFormat::default()),
            ..FlowParagraph::default()
        };
        p.resolve(&ctx.styles);
        p.normalize();
        blocks.push(Block::Paragraph(p));
    }
    Some(blocks)
}

#[inline(never)]
fn build_design_spec_block(fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    let (svg, width, height) = match design_spec::render(fence_info, content, ctx.base_dir) {
        Ok(spec) => spec,
        Err(error) => design_spec::diagnostic(&error),
    };
    let source = format!("{}\n{content}", fence_info.trim());
    build_diagram_svg_paragraph(svg.into_bytes(), width, height, design_spec::MARKER, &source, ctx)
}

#[inline(never)]
fn build_styled_code_block(content: &str, fence_info: &str, ctx: &mut ParseContext<'_>) -> Block {
    let mut block = build_code_block(content, ctx);
    if let Block::Paragraph(paragraph) = &mut block
        && let Some(style) = ctx.code_language_style(fence_info)
    {
        paragraph.style = Some(style);
        paragraph.resolve(&ctx.styles);
    }
    block
}

#[inline(never)]
fn build_svg_block(content: &str, ctx: &mut ParseContext<'_>) -> Block {
    let trimmed = content.trim();
    if !trimmed.contains("<svg") {
        return build_code_block(content, ctx);
    }
    let (w, h) = parse_svg_dimensions(trimmed);
    build_diagram_svg_paragraph(trimmed.as_bytes().to_vec(), w, h, "__svg__", trimmed, ctx)
}

#[inline(never)]
fn build_sorane_mark_or_fallback(
    fence_info: &str,
    content: &str,
    fallback: impl FnOnce(&mut ParseContext<'_>) -> Block,
    ctx: &mut ParseContext<'_>,
) -> Block {
    if let Some((bytes, w, h)) =
        sorane_mark_bridge::render_svg_fence(fence_info, content, ctx.sorane_mark_theme.as_ref())
    {
        let source = format!("{}\n{}", fence_info.trim(), content.trim_end_matches('\n'));
        build_diagram_svg_paragraph(bytes, w, h, sorane_mark_bridge::MARKER, &source, ctx)
    } else {
        fallback(ctx)
    }
}

#[inline(never)]
fn build_sorane_mark_svg_block(fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    build_sorane_mark_or_fallback(
        fence_info,
        content,
        |ctx| build_styled_code_block(content, fence_info, ctx),
        ctx,
    )
}

#[inline(never)]
fn build_qr_block(fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    if sorane_mark_bridge::should_delegate_qr(fence_info) {
        return build_sorane_mark_or_fallback(
            fence_info,
            content,
            |ctx| build_code_block(content, ctx),
            ctx,
        );
    }
    if let Some((bytes, w, h)) = qr::render_qr_svg(content) {
        build_diagram_svg_paragraph(bytes, w, h, "__qr__", content.trim(), ctx)
    } else {
        build_sorane_mark_or_fallback(
            fence_info,
            content,
            |ctx| build_code_block(content, ctx),
            ctx,
        )
    }
}

#[inline(never)]
fn build_link_card_block(content: &str, ctx: &mut ParseContext<'_>) -> Block {
    if let Some((bytes, w, h)) = qr::render_link_card_svg(content) {
        build_diagram_svg_paragraph(bytes, w, h, "__link__", content.trim(), ctx)
    } else {
        build_code_block(content, ctx)
    }
}

#[inline(never)]
fn build_browser_block(fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    if let Some(args) = browser_html::arguments(fence_info) {
        let mut source = format!("{}\n{content}", fence_info.trim());
        if !content.is_empty() {
            source.push('\n');
        }
        return match browser_html::render(args, content) {
            Ok((png, viewport)) => build_picture_paragraph(
                MediaFormat::Png, png, viewport.width, viewport.height, browser_html::SOURCE_MARKER, &source, ctx,
            ),
            Err(message) => {
                let svg = format!(
                    r##"<svg xmlns="http://www.w3.org/2000/svg" width="560" height="76" viewBox="0 0 560 76"><rect width="560" height="76" rx="8" fill="#F8FAFC"/><text x="16" y="30" font-family="sans-serif" font-size="16" fill="#0F172A">Browser HTML preview unavailable</text><text x="16" y="54" font-family="sans-serif" font-size="14" fill="#475569">{}</text></svg>"##,
                    crate::docx_convert::xml_escape(message),
                );
                build_diagram_svg_paragraph(svg.into_bytes(), 560, 76, browser_html::SOURCE_MARKER, &source, ctx)
            }
        };
    }
    if let Some((bytes, w, h)) = qr::render_browser_mock_svg(content) {
        build_diagram_svg_paragraph(bytes, w, h, "__browser__", content.trim(), ctx)
    } else {
        build_code_block(content, ctx)
    }
}

#[inline(never)]
fn build_dot_block(fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    build_sorane_mark_or_fallback(
        fence_info,
        content,
        |ctx| {
            if let Some((bytes, w, h)) = diagrams::render_dot_svg(content) {
                build_diagram_svg_paragraph(bytes, w, h, "__dot__", content.trim(), ctx)
            } else {
                build_code_block(content, ctx)
            }
        },
        ctx,
    )
}

#[inline(never)]
fn build_d2_block(fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    build_sorane_mark_or_fallback(
        fence_info,
        content,
        |ctx| {
            if let Some((bytes, w, h)) = diagrams::render_d2_svg(content) {
                build_diagram_svg_paragraph(bytes, w, h, "__d2__", content.trim(), ctx)
            } else {
                build_code_block(content, ctx)
            }
        },
        ctx,
    )
}

#[inline(never)]
fn build_ascii_art_block(fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    if let Some((bytes, w, h)) = ascii_art::render_ascii_art_svg(content) {
        build_diagram_svg_paragraph(bytes, w, h, "__ascii_art__", content.trim(), ctx)
    } else {
        build_sorane_mark_or_fallback(
            fence_info,
            content,
            |ctx| build_code_block(content, ctx),
            ctx,
        )
    }
}

fn parse_delimited_line(line: &str, delim: char) -> Vec<String> {
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' && cur.is_empty() {
            in_quotes = true;
        } else if c == delim {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

#[inline(never)]
fn build_csv_table_block(
    content: &str,
    delim: char,
    ctx: &mut ParseContext<'_>,
    depth: usize,
) -> Option<Block> {
    let rows: Vec<Vec<String>> = content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| parse_delimited_line(l, delim))
        .collect();
    if rows.len() < 2 || rows[0].len() < 2 {
        return None;
    }
    let header_cells = rows[0].clone();
    let body_rows = rows[1..].to_vec();
    let alignments = vec![None; header_cells.len()];
    Some(build_table_block(header_cells, alignments, body_rows, ctx, depth))
}

fn apply_chart_fence_options(
    chart: &mut Chart,
    opts: &ChartFenceOptions,
    categories_len: usize,
) {
    let is_combo = chart.groups.len() >= 2;
    let mut flat_idx = 0usize;
    for group in &mut chart.groups {
        let is_pie = matches!(group.kind, ChartType::Pie { .. } | ChartType::Doughnut { .. });
        let is_line = matches!(group.kind, ChartType::Line);
        let default_label_pos = match (group.kind, group.grouping) {
            (ChartType::Pie { .. } | ChartType::Doughnut { .. }, _) => LabelPosition::BestFit,
            (_, Grouping::Stacked | Grouping::PercentStacked) => LabelPosition::Center,
            (ChartType::Line | ChartType::Area, _) => LabelPosition::Above,
            (ChartType::Bar { .. }, _) => LabelPosition::OutsideEnd,
            _ => LabelPosition::Center,
        };
        for series in &mut group.series {
            if is_pie && !opts.palette.is_empty() && flat_idx == 0 {
                series.point_fills = (0..categories_len)
                    .map(|i| {
                        let rgb = opts.palette[i % opts.palette.len()];
                        (i, Fill::Solid(ibis_doc_model::Color::opaque(rgb)))
                    })
                    .collect();
            } else {
                let chosen = opts
                    .series_colors
                    .get(flat_idx)
                    .copied()
                    .flatten()
                    .or_else(|| (!opts.palette.is_empty()).then(|| opts.palette[flat_idx % opts.palette.len()]));
                if let Some(rgb) = chosen {
                    let color = ibis_doc_model::Color::opaque(rgb);
                    series.fill = Fill::Solid(color);
                    series.has_format = true;
                    if is_line {
                        match &mut series.stroke {
                            Some(st) => st.color = color,
                            None => series.stroke = Some(ibis_doc_model::Stroke::solid(color, 28_575)),
                        }
                    }
                }
            }
            if is_line && is_combo {
                let marker_fill = match (&series.stroke, &series.fill) {
                    (Some(st), _) => Fill::Solid(st.color),
                    (_, Fill::Solid(c)) => Fill::Solid(*c),
                    _ => Fill::None,
                };
                series.marker = Some(ibis_doc_model::chart::Marker {
                    source: None,
                    symbol: ibis_doc_model::chart::MarkerSymbol::Circle,
                    size: 6,
                    fill: marker_fill,
                    edge: None,
                });
            }
            if let Some(dl) = &opts.data_labels {
                series.labels = Some(DataLabels {
                    show_value: dl.show_value,
                    show_percent: dl.show_percent && is_pie,
                    show_category: dl.show_category,
                    show_series_name: dl.show_series_name,
                    position: Some(dl.position.unwrap_or(default_label_pos)),
                    ..DataLabels::default()
                });
            }
            flat_idx += 1;
        }
    }

    match opts.legend {
        Some(None) => chart.legend = None,
        Some(Some(side)) => {
            if let Some(legend) = &mut chart.legend {
                legend.side = side;
                legend.source_position = Some(match side {
                    Side::Top => LegendPosition::Top,
                    Side::Bottom => LegendPosition::Bottom,
                    Side::Left => LegendPosition::Left,
                    Side::Right => LegendPosition::Right,
                });
                legend.layout = None;
            }
        }
        None => {}
    }

    let apply_range = |axis: &mut ibis_doc_model::chart::Axis, range: (Option<f64>, Option<f64>)| {
        if let Some(min) = range.0 {
            axis.min = Some(Number(min));
        }
        if let Some(max) = range.1 {
            axis.max = Some(Number(max));
        }
    };
    let mut val_axes = chart.axes.iter_mut().filter(|a| a.kind == AxisKind::Value);
    if let (Some(ax), Some(r)) = (val_axes.next(), opts.y_range) {
        apply_range(ax, r);
    }
    if let (Some(ax), Some(r)) = (val_axes.next(), opts.y2_range) {
        apply_range(ax, r);
    }
}

fn build_chart_block_from_spec(
    kind: NewChartKind,
    title: Option<String>,
    size: EmuSize,
    categories: Vec<String>,
    series_list: Vec<(String, Vec<Option<Number>>)>,
    series_kinds: &[NewChartKind],
    show_data: bool,
    y_range: Option<(f64, f64)>,
    style: Option<&crate::mermaid::MermaidChartStyle>,
    fence_opts: Option<&ChartFenceOptions>,
    raw_fallback: &str,
    ctx: &mut ParseContext<'_>,
) -> Result<Block, Error> {
    let shape_id = ctx.fresh_shape_id();
    let (Some(source), Some(baseline_pres)) = (ctx.source, ctx.baseline_pres) else {
        // Without a DOCX source (e.g. clipboard fragment paste), render as a fenced code fallback.
        return Ok(build_code_block(raw_fallback, ctx));
    };
    let base_para_id = baseline_pres
        .flow
        .as_ref()
        .and_then(|f| {
            f.body.iter().find_map(|b| match b {
                Block::Paragraph(p) => Some(p.id),
                _ => None,
            })
        })
        .unwrap_or(1);

    let mut shape = source.new_doc_chart(
        baseline_pres,
        FlowPos::new(base_para_id, 0),
        shape_id,
        size,
        kind,
    )?;

    if let ShapeKind::Chart(chart_box) = &mut shape.kind {
        let mut chart = (**chart_box).clone();
        let has_custom_data = !series_list.is_empty();
        if has_custom_data {
            let temp_series: Vec<Series> = series_list
                .iter()
                .map(|(name, values)| Series {
                    name: name.clone(),
                    categories: categories.clone(),
                    values: values.clone(),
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
                })
                .collect();
            let temp_chart = Chart {
                groups: vec![ChartGroup {
                    kind: ChartType::Bar {
                        horizontal: false,
                        gap_width: 150,
                        overlap: 0,
                    },
                    of_pie: None,
                    grouping: Grouping::Standard,
                    series: temp_series,
                    axes: Vec::new(),
                    three_d: None,
                }],
                ..Chart::empty()
            };
            let chart_data = if style.is_some() {
                crate::save::pptx_chart_data::workbook_from_mermaid_chart(&temp_chart)?
            } else {
                crate::save::pptx_chart_data::workbook_from_chart(&temp_chart)?
            };
            let wb_pres = crate::read(&chart_data.workbook)?;
            if let Some((bar_cnt, line_cnt)) = fence_opts.and_then(|o| o.combo_counts)
                && chart.groups.len() >= 2
            {
                for (g_idx, want) in [bar_cnt, line_cnt].into_iter().enumerate() {
                    let g = &mut chart.groups[g_idx];
                    if !g.series.is_empty() {
                        while g.series.len() < want {
                            let mut extra = g.series.last().cloned().expect("group series");
                            extra.point_fills.clear();
                            g.series.push(extra);
                        }
                        g.series.truncate(want.max(1));
                    }
                }
            }
            chart = crate::save::pptx_chart_data::chart_from_data(
                &chart,
                &wb_pres,
                &chart_data.series,
            );
            if let Some(t) = &title {
                chart.title = Some(ChartTitle {
                    text: t.clone(),
                    style: ChartText::default(),
                    at: None,
                });
            }
            apply_mermaid_series_layout(&mut chart, series_kinds, show_data);
            apply_mermaid_value_range(&mut chart, y_range);
            if let Some(style) = style {
                apply_mermaid_chart_style(&mut chart, style, &categories);
            }
            if let Some(opts) = fence_opts {
                apply_chart_fence_options(&mut chart, opts, categories.len());
            }
            chart.mermaid_source = ibis_doc_model::MermaidFence::new(raw_fallback);
            source.set_chart_data(shape_id, chart.clone(), chart_data);
        } else if let Some(t) = &title {
            chart.title = Some(ChartTitle {
                text: t.clone(),
                style: ChartText::default(),
                at: None,
            });
        }
        chart.mermaid_source = ibis_doc_model::MermaidFence::new(raw_fallback);
        *chart_box = Box::new(chart);
    }

    let mut p = FlowParagraph {
        id: ctx.fresh_id(),
        style: ctx.styles.default_paragraph.clone(),
        direct: ParaFormat {
            align: Some(FlowAlign::Center),
            before: Some(6 * EMU_PER_PT),
            after: Some(6 * EMU_PER_PT),
            ..ParaFormat::default()
        },
        runs: vec![FlowRun::new(
            FlowRunKind::Shape(Box::new(shape)),
            FlowRunStyle::default(),
        )],
        ..FlowParagraph::default()
    };
    p.resolve(&ctx.styles);
    Ok(Block::Paragraph(p))
}

fn parse_chart_kind(s: &str) -> NewChartKind {
    match s.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "column" | "clustered-column" | "col" | "縦棒" => NewChartKind::ClusteredColumn,
        "stacked" | "stacked-col" | "stacked-column" | "積み上げ" | "積み上げ縦棒" => {
            NewChartKind::StackedColumn
        }
        "percent-stacked" | "100%-stacked" | "percent-stacked-column" | "100%-stacked-column"
        | "100%積み上げ縦棒" => NewChartKind::PercentStackedColumn,
        "bar" | "clustered-bar" | "hbar" | "横棒" => NewChartKind::ClusteredBar,
        "stacked-bar" | "stacked-hbar" | "積み上げ横棒" => NewChartKind::StackedBar,
        "percent-stacked-bar" | "100%-stacked-bar" | "100%積み上げ横棒" => {
            NewChartKind::PercentStackedBar
        }
        "line" | "折れ線" => NewChartKind::Line,
        "stacked-line" => NewChartKind::StackedLine,
        "percent-stacked-line" | "100%-stacked-line" => NewChartKind::PercentStackedLine,
        "area" | "面" => NewChartKind::Area,
        "stacked-area" => NewChartKind::StackedArea,
        "percent-stacked-area" | "100%-stacked-area" => NewChartKind::PercentStackedArea,
        "pie" | "円" => NewChartKind::Pie,
        "doughnut" | "donut" | "ドーナツ" => NewChartKind::Doughnut,
        "radar" | "レーダー" => NewChartKind::Radar,
        "scatter" | "散布図" => NewChartKind::Scatter,
        "combo" | "combo-column-line" | "bar-line" | "複合" => NewChartKind::ComboColumnLine,
        "combo-secondary" | "combo-2axis" | "combo-dual" | "combo-column-line-secondary"
        | "combo-column-line-secondary-axis" | "2軸複合" | "複合2軸" => {
            NewChartKind::ComboColumnLineSecondaryAxis
        }
        "combo-area-column" => NewChartKind::ComboAreaColumn,
        _ => NewChartKind::ClusteredColumn,
    }
}

fn parse_yaml_string_list(s: &str) -> Vec<String> {
    let inner = s.trim().trim_start_matches('[').trim_end_matches(']');
    inner
        .split(',')
        .map(|item| unquote_yaml(item.trim()))
        .filter(|item| !item.is_empty())
        .collect()
}

fn parse_yaml_number_list(s: &str) -> Vec<Option<Number>> {
    let inner = s.trim().trim_start_matches('[').trim_end_matches(']');
    inner
        .split(',')
        .map(|item| item.trim().parse::<f64>().ok().map(Number))
        .collect()
}

fn parse_yaml_series_item(s: &str) -> Option<(String, Vec<Option<Number>>)> {
    let s = s.trim().trim_start_matches('{').trim_end_matches('}');
    if let Some(vals_idx) = s.find("values:") {
        let before = s[..vals_idx].trim().trim_end_matches(',');
        let name = before
            .strip_prefix("name:")
            .map(|n| unquote_yaml(n.trim()))
            .unwrap_or_else(|| unquote_yaml(before));
        let vals_str = s[vals_idx + "values:".len()..].trim();
        return Some((name, parse_yaml_number_list(vals_str)));
    }
    if let Some((k, v)) = s.split_once(':') {
        let name = unquote_yaml(k.trim());
        let vals = parse_yaml_number_list(v.trim());
        if !vals.is_empty() {
            return Some((name, vals));
        }
    }
    None
}

// ============================================================================
// Inline parsing
// ============================================================================

fn markdown_sequence(name: &str) -> Option<(&'static str, &'static str)> {
    [("equation", "Equation"), ("figure", "Figure"), ("table", "Table")]
        .into_iter()
        .find(|(markdown, _)| name.eq_ignore_ascii_case(markdown))
}

fn markdown_bibliography_field(line: &str) -> Option<String> {
    if line == "::: bibliography" {
        return Some("BIBLIOGRAPHY".into());
    }
    let locale = line.strip_prefix("::: bibliography ")?.trim_start();
    locale.parse::<u16>().ok()?;
    Some(format!(r"BIBLIOGRAPHY \l {locale}"))
}

fn format_markdown_bibliography(instruction: &str) -> Option<String> {
    let words = ibis_doc_model::flow_command::field_words(instruction);
    let [command, switches @ ..] = words.as_slice() else { return None };
    if !command.eq_ignore_ascii_case("BIBLIOGRAPHY") {
        return None;
    }
    match switches {
        [] => Some("::: bibliography".into()),
        [r"\l", locale] if locale.parse::<u16>().is_ok() => Some(format!("::: bibliography {locale}")),
        _ => None,
    }
}

fn generated_bibliography_end(body: &[Block], start: usize) -> Option<usize> {
    for (index, block) in body.iter().enumerate().skip(start) {
        let Block::Paragraph(paragraph) = block else { return None };
        if index != start && paragraph.field_start.is_some() {
            return None;
        }
        if paragraph.field_end {
            return Some(index);
        }
    }
    None
}

/// A run that is not drawn (`w:vanish`) and holds a piece of the text as it was written: a comment, a style element, an anchor tag (K0188). A save writes it back as it was.
fn hidden_raw_run(raw: &str, base: &RunFormat) -> FlowRun {
    FlowRun {
        kind: FlowRunKind::Text(raw.to_string()),
        style: FlowRunStyle::default(),
        format: RunFormat { hidden: Some(true), ..base.clone() },
        char_style: None,
        link: None,
        revision: None,
        show_field_code: false,
        field_locked: false,
        control: None,
    }
}

/// Where the inline math that opens just before `after` (the text after its `$`) closes: the byte index of the closing `$` in `after`. The one place that reads inline math (.md files,
/// pasted Markdown and the Markdown view all go through `parse_inlines`), #397:
/// - `$$` is not inline math, and a body of nothing but spaces or tabs is not a formula (`$ $`);
/// - spaces and tabs just inside either `$` are allowed (`$ \alpha $`), as MathJax reads it;
/// - a `\$` inside is the character, not the closing `$` (LaTeX's `\$`);
/// - a `$` followed by a digit does not close (`$20,000 and $30,000` and `$x$1` stay text, as in Pandoc and GitHub).
fn inline_math_end(after: &str) -> Option<usize> {
    if after.starts_with('$') {
        return None;
    }
    let mut chars = after.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '$' => {
                if after[at + 1..].starts_with(|d: char| d.is_ascii_digit()) {
                    continue;
                }
                return if after[..at].trim_matches([' ', '\t']).is_empty() { None } else { Some(at) };
            }
            _ => {}
        }
    }
    None
}

fn citation_tag(tag: &str) -> bool {
    !tag.is_empty() && tag.bytes().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'_' | b'-' | b'.'))
}

fn citation_pages(pages: &str) -> bool {
    let number = |value: &str| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
    match pages.split_once(['-', '–']) {
        Some((first, last)) => number(first) && number(last),
        None => number(pages),
    }
}

fn markdown_citation_instruction(value: &str) -> Option<String> {
    let mut sources = value.split(';').map(str::trim);
    let mut instruction = String::from("CITATION ");
    instruction.push_str(&markdown_citation_source(sources.next()?)?);
    for source in sources {
        instruction.push_str(r" \m ");
        instruction.push_str(&markdown_citation_source(source)?);
    }
    Some(instruction)
}

fn markdown_citation_source(value: &str) -> Option<String> {
    let (source, pages) = value.split_once('#').map_or((value, None), |(source, pages)| (source, Some(pages)));
    let (tag, locale) = source.split_once(':').map_or((source, None), |(tag, locale)| (tag, Some(locale)));
    if !citation_tag(tag) || locale.is_some_and(|value| value.parse::<u16>().is_err())
        || pages.is_some_and(|value| !citation_pages(value))
    {
        return None;
    }
    let mut instruction = tag.to_owned();
    if let Some(locale) = locale {
        instruction.push_str(&format!(r" \l {locale}"));
    }
    if let Some(pages) = pages {
        instruction.push_str(&format!(r#" \p "{pages}""#));
    }
    Some(instruction)
}

fn format_markdown_citation<'a>(mut tag: &'a str, switches: &[&'a str]) -> Option<String> {
    let mut marker = String::from("{{cite:");
    let mut start = 0;
    for (index, pair) in switches.chunks(2).enumerate() {
        if let [r"\m", next_tag] = pair {
            let end = index * 2;
            marker.push_str(&format_markdown_citation_source(tag, &switches[start..end])?);
            marker.push(';');
            tag = next_tag;
            start = end + 2;
        }
    }
    marker.push_str(&format_markdown_citation_source(tag, &switches[start..])?);
    marker.push_str("}}");
    Some(marker)
}

fn format_markdown_citation_source(tag: &str, switches: &[&str]) -> Option<String> {
    fn unquote(value: &str) -> &str {
        value.strip_prefix('"').and_then(|value| value.strip_suffix('"')).unwrap_or(value)
    }
    let tag = unquote(tag);
    if !citation_tag(tag) {
        return None;
    }
    let mut locale = None;
    let mut pages = None;
    for pair in switches.chunks(2) {
        match pair {
            [r"\l", value] if locale.is_none() && value.parse::<u16>().is_ok() => locale = Some(*value),
            [r"\p", value] if pages.is_none() && citation_pages(unquote(value)) => pages = Some(unquote(value)),
            _ => return None,
        }
    }
    let mut marker = tag.to_owned();
    if let Some(locale) = locale {
        marker.push(':');
        marker.push_str(locale);
    }
    if let Some(pages) = pages {
        marker.push('#');
        marker.push_str(pages);
    }
    Some(marker)
}

const PAGE_FIELDS: [(&str, &str); 4] = [
    ("page", "PAGE"),
    ("pages", "NUMPAGES"),
    ("section", "SECTION"),
    ("section-pages", "SECTIONPAGES"),
];

fn markdown_page_field(value: &str) -> Option<String> {
    let (name, format) = value.split_once(':').map_or((value, None), |(name, format)| (name, Some(format)));
    if name == "page-ref" {
        let bookmark = format.filter(|name| is_word_bookmark(name))?;
        return Some(format!(r"PAGEREF {bookmark} \h"));
    }
    let (_, command) = PAGE_FIELDS.iter().find(|(label, _)| *label == name)?;
    match format {
        Some(format) if matches!(format, "Arabic" | "ROMAN" | "roman" | "ALPHABETIC" | "alphabetic") => {
            Some(format!(r"{command} \* {format}"))
        }
        None => Some((*command).to_owned()),
        _ => None,
    }
}

fn format_markdown_page_field(words: &[&str]) -> Option<String> {
    let command = words.first()?;
    let (label, _) = PAGE_FIELDS.iter().find(|(_, keyword)| keyword.eq_ignore_ascii_case(command))?;
    match words {
        [_] => Some(format!("{{{{field:{label}}}}}")),
        [_, r"\*", format] if matches!(*format, "Arabic" | "ROMAN" | "roman" | "ALPHABETIC" | "alphabetic") => {
            Some(format!("{{{{field:{label}:{format}}}}}"))
        }
        _ => None,
    }
}

fn format_markdown_page_ref(bookmark: &str, shown: &str, locked: bool) -> String {
    if !locked && is_word_bookmark(bookmark) {
        format!("{{{{field:page-ref:{bookmark}}}}}")
    } else {
        shown.to_owned()
    }
}

fn markdown_inline_field(rest: &str) -> Option<(usize, String)> {
    let field = rest.strip_prefix("{{")?;
    let (token, _) = field.split_once("}}")?;
    let (kind, value) = token.split_once(':')?;
    let instruction = match kind {
        "seq" => format!("SEQ {}", markdown_sequence(value)?.1),
        "ref" if is_word_bookmark(value) => format!("REF {value} \\h"),
        "cite" => markdown_citation_instruction(value)?,
        "field" => markdown_page_field(value)?,
        _ => return None,
    };
    Some((token.len() + 4, instruction))
}

fn format_markdown_inline_field(instruction: &str, shown: &str) -> String {
    let words = ibis_doc_model::flow_command::field_words(instruction);
    match words.as_slice() {
        [seq, name] if seq.eq_ignore_ascii_case("SEQ") => {
            markdown_sequence(name).map_or_else(|| shown.to_owned(), |(label, _)| format!("{{{{seq:{label}}}}}"))
        }
        [reference, name, r"\h"] if reference.eq_ignore_ascii_case("REF") && is_word_bookmark(name) => {
            format!("{{{{ref:{name}}}}}")
        }
        [citation, tag, switches @ ..] if citation.eq_ignore_ascii_case("CITATION") => {
            format_markdown_citation(tag, switches).unwrap_or_else(|| shown.to_owned())
        }
        _ => format_markdown_page_field(&words).unwrap_or_else(|| shown.to_owned()),
    }
}

fn link_format(base: &RunFormat) -> RunFormat {
    let mut format = base.clone();
    format.color.get_or_insert(Rgb(0x0563C1));
    format.underline.get_or_insert(true);
    format
}

struct MarkdownLink {
    source: String,
    link: Link,
}

struct MarkdownReferenceImage {
    source: String,
    format: MediaFormat,
    data: Arc<[u8]>,
    alt_text: ibis_doc_model::AltText,
}

fn markdown_reference_image_label(source: &str) -> Option<&str> {
    let after = source.strip_prefix("![")?;
    let close = find_matching_bracket(after)?;
    Some(&source[..close + 3])
}

fn collect_markdown_links<'a>(
    source: &'a str,
    ctx: &mut ParseContext<'_>,
) -> std::borrow::Cow<'a, str> {
    use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};

    if !source.contains('[') {
        return source.into();
    }
    let parser = Parser::new_ext(source, Options::ENABLE_TABLES | Options::ENABLE_FOOTNOTES | Options::ENABLE_MATH);
    let mut parser = parser.into_offset_iter();
    let mut references = 0;
    let mut unsupported_reference = false;
    let mut nested_reference_line = None;
    for (event, span) in parser.by_ref() {
        let (image, link_type, dest_url, title) = match event {
            Event::Start(Tag::Link { link_type, dest_url, title, .. }) => (false, link_type, dest_url, title),
            Event::Start(Tag::Image { link_type, dest_url, title, .. }) => (true, link_type, dest_url, title),
            _ => continue,
        };
        let reference = matches!(link_type, LinkType::Reference | LinkType::Collapsed | LinkType::Shortcut);
        let start = span.start;
        let mut end = span.end;
        if link_type == LinkType::Collapsed && !source[start..end].ends_with("[]") && source[end..].starts_with("[]") {
            end += 2;
        }
        let raw = &source[start..end];
        if image {
            if !reference {
                continue;
            }
            let label = (!raw.contains(['\r', '\n']) && !raw.starts_with("![[") && !source[..start].ends_with('['))
                .then(|| markdown_reference_image_label(raw)).flatten();
            let Some(key) = label else {
                unsupported_reference = true;
                continue;
            };
            let candidates = ctx.reference_images.entry(key.to_owned()).or_default();
            if candidates.iter().any(|entry| entry.source == raw) {
                continue;
            }
            let Some((format, data)) = decode_data_uri_image(&dest_url)
                .or_else(|| load_local_image(&dest_url, ctx.base_dir))
            else {
                unsupported_reference = true;
                continue;
            };
            // Keep the label in inline image context, even if it starts with a block marker.
            let inline_image = format!("{key}(about:blank)");
            let mut description = String::new();
            for event in Parser::new(&inline_image) {
                match event {
                    Event::Text(text) | Event::Code(text) => description.push_str(&text),
                    Event::SoftBreak | Event::HardBreak => description.push(' '),
                    _ => {}
                }
            }
            candidates.push(MarkdownReferenceImage {
                source: raw.to_owned(),
                format,
                data: data.into(),
                alt_text: ibis_doc_model::AltText { title: title.into_string(), description },
            });
            references += 1;
            continue;
        }
        let label = raw.strip_prefix('[').and_then(|after| {
            find_matching_bracket(after).map(|close| &raw[..close + 2])
        });
        let Some(label) = label.filter(|_| !raw.contains(['\r', '\n']) && !raw.starts_with("[[")) else {
            unsupported_reference |= reference;
            continue;
        };
        if reference {
            let line_start = source[..start].rfind('\n').map_or(0, |pos| pos + 1);
            let prefix = &source[line_start..start];
            let mut depth = 0usize;
            let mut escaped = false;
            for ch in prefix.chars() {
                if escaped {
                    escaped = false;
                    continue;
                }
                match ch {
                    '\\' => escaped = true,
                    '[' => depth += 1,
                    ']' => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            if depth > 0 {
                nested_reference_line = Some(line_start);
            }
            if nested_reference_line == Some(line_start) {
                unsupported_reference = true;
                continue;
            }
        }
        if reference && (
            label[1..label.len() - 1].contains('[')
                || source[..start].ends_with(['[', '!', '*', '_'])
                || (title.is_empty() && dest_url.contains(|ch: char| ch.is_whitespace() || matches!(ch, '(' | ')' | '<' | '>' | '\\')))
        ) {
            unsupported_reference = true;
            continue;
        }
        if !reference && !(link_type == LinkType::Inline && !title.is_empty()) {
            continue;
        }

        if reference {
            references += 1;
        }
        let link = if let Some(anchor) = dest_url.strip_prefix('#') {
            Link::Anchor(anchor.to_owned())
        } else {
            Link::Url(dest_url.into_string())
        };
        let link = if title.is_empty() { link } else { link.with_title(title.into_string()) };
        let candidates = ctx.markdown_links.entry(label.to_owned()).or_default();
        if !candidates.iter().any(|entry| entry.source == raw) {
            candidates.push(MarkdownLink { source: raw.to_owned(), link });
        }
    }
    for candidates in ctx.markdown_links.values_mut() {
        candidates.sort_by_key(|entry| std::cmp::Reverse(entry.source.len()));
    }
    for candidates in ctx.reference_images.values_mut() {
        candidates.sort_by_key(|entry| std::cmp::Reverse(entry.source.len()));
    }

    // Keep definitions if an unsupported reference may still use them.
    if references == 0 || unsupported_reference {
        return source.into();
    }
    let mut definitions: Vec<_> = parser.reference_definitions().iter().filter_map(|(_, definition)| {
        let span = &definition.span;
        let start = source[..span.start].rfind('\n').map_or(0, |pos| pos + 1);
        let end = source[span.end..].find('\n').map_or(source.len(), |pos| span.end + pos);
        (source[start..span.start].trim().is_empty() && source[span.end..end].trim().is_empty())
            .then_some(start..end)
    }).collect();
    definitions.sort_unstable_by_key(|span| span.start);
    let mut output = String::with_capacity(source.len());
    let mut end = 0;
    for span in definitions {
        if span.start >= end {
            output.push_str(&source[end..span.start]);
            end = span.end;
        }
    }
    output.push_str(&source[end..]);
    output.into()
}

const MARKDOWN_ESCAPED_PUNCTUATION_STYLE: &str = "IbisMarkdownEscapedPunctuation";

fn markdown_literal_punctuation(character: char, format: &RunFormat, ctx: &mut ParseContext<'_>) -> FlowRun {
    ctx.styles.styles.entry(MARKDOWN_ESCAPED_PUNCTUATION_STYLE.to_owned()).or_insert_with(|| FlowStyle {
        name: "Markdown escaped punctuation".to_owned(),
        kind: StyleKind::Character,
        ..FlowStyle::default()
    });
    let mut run = FlowRun::new(FlowRunKind::Text(character.to_string()), FlowRunStyle::default());
    run.format = format.clone();
    run.char_style = Some(MARKDOWN_ESCAPED_PUNCTUATION_STYLE.to_owned());
    run
}

const MARKDOWN_LINK_START_STYLE: &str = "IbisMarkdownLinkStart";
const MARKDOWN_EMPTY_LINK: u8 = 16;
const MARKDOWN_HTML_LINK: u8 = 32;
const MARKDOWN_INLINE_HTML_STYLE: &str = "IbisMarkdownInlineHtml";
const MARKDOWN_EMPTY_LINK_TEXT: &str = "\u{200b}";

fn markdown_link_start(style: Option<&str>) -> Option<u8> {
    style?.strip_prefix(MARKDOWN_LINK_START_STYLE)?.parse::<u8>().ok().filter(|flags| *flags < 64)
}

fn apply_markdown_link(runs: &mut Vec<FlowRun>, link: Link, base: &RunFormat, previous: Option<&FlowRun>, ctx: &mut ParseContext<'_>) {
    let empty = runs.is_empty();
    if empty {
        let mut run = FlowRun::new(FlowRunKind::Text(MARKDOWN_EMPTY_LINK_TEXT.to_owned()), FlowRunStyle::default());
        run.format = link_format(base);
        runs.push(run);
    }
    if let Some(first) = runs.first_mut() {
        // Record emphasis inherited from outside the label separately.
        let flags = u8::from(base.bold == Some(true))
            | (u8::from(base.italic == Some(true)) << 1)
            | (u8::from(first.char_style.as_deref() == Some(MARKDOWN_ESCAPED_PUNCTUATION_STYLE)) << 2)
            | if empty { MARKDOWN_EMPTY_LINK } else { 0 }
            | if first.char_style.as_deref() == Some(MARKDOWN_INLINE_HTML_STYLE) { MARKDOWN_HTML_LINK } else { 0 };
        // A distinct first run keeps two adjacent links to the same address separate.
        let alternate = previous.and_then(|run| markdown_link_start(run.char_style.as_deref())) == Some(flags);
        let id = format!("{MARKDOWN_LINK_START_STYLE}{}", flags | (u8::from(alternate) << 3));
        ctx.styles.styles.entry(id.clone()).or_insert_with(|| FlowStyle {
            name: id.clone(),
            kind: StyleKind::Character,
            ..FlowStyle::default()
        });
        first.char_style = Some(id);
    }
    for run in runs {
        run.link = Some(link.clone());
    }
}

fn append_markdown_html_runs(source: &str, format: &RunFormat, ctx: &mut ParseContext<'_>, runs: &mut Vec<FlowRun>) {
    ctx.styles.styles.entry(MARKDOWN_INLINE_HTML_STYLE.to_owned()).or_insert_with(|| FlowStyle {
        name: "Markdown inline HTML".to_owned(),
        kind: StyleKind::Character,
        ..FlowStyle::default()
    });
    let mut push = |kind| {
        let mut run = FlowRun::new(kind, FlowRunStyle::default());
        run.format = format.clone();
        run.char_style = Some(MARKDOWN_INLINE_HTML_STYLE.to_owned());
        runs.push(run);
    };
    for (index, line) in source.split('\n').enumerate() {
        if index != 0 {
            push(FlowRunKind::LineBreak);
        }
        if !line.is_empty() {
            push(FlowRunKind::Text(line.to_owned()));
        }
    }
}

#[derive(Default)]
struct MarkdownInlineRanges {
    emphasis: HashMap<usize, (usize, Option<usize>)>,
    code: BTreeMap<usize, (usize, String)>,
    literal: HashMap<usize, usize>,
    html: HashMap<usize, usize>,
    links: BTreeMap<usize, (usize, String, String)>,
    images: HashMap<usize, (usize, String, ibis_doc_model::AltText)>,
}

fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x3040..=0x309F
            | 0x30A0..=0x30FF
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF66..=0xFF9F
    )
}

fn is_cjk_opening_punct(c: char) -> bool {
    matches!(
        c,
        '「' | '『' | '（' | '【' | '〔' | '〈' | '《' | '〝' | '“' | '‘' | '(' | '[' | '{' | '"' | '\''
    )
}

fn is_cjk_closing_punct(c: char) -> bool {
    matches!(
        c,
        '」' | '』' | '）' | '】' | '〕' | '〉' | '》' | '〟' | '”' | '’' | ')' | ']' | '}' | '"' | '\'' | '！' | '？' | '!' | '?' | '。' | '．' | '.'
    )
}

/// Build `"x " + text` with synthetic ASCII spaces around `*` runs where strict
/// CommonMark flanking rules fail for CJK text adjacent to opening/closing
/// punctuation (e.g. `日本語**「太字」**テスト` or `**申請書（様式第1号）**を提出`),
/// returning both the normalized string and a byte-offset table mapping each
/// byte index in the normalized string back to the original byte index in `text`.
fn cjk_friendly_inline_with_map(text: &str) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(text.len() + 16);
    let mut map = Vec::with_capacity(text.len() + 17);
    // Force inline context, even for a label starting with a block marker.
    out.push_str("x ");
    map.push(0);
    map.push(0);

    if !text.contains('*') {
        out.push_str(text);
        map.extend(0..=text.len());
        return (out, map);
    }

    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Copy backtick code spans verbatim so `*` inside code is untouched.
        if bytes[i] == b'`' {
            let tick_start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let tick_len = i - tick_start;
            let mut close = None;
            let mut j = i;
            while j < bytes.len() {
                if bytes[j] == b'`' {
                    let s = j;
                    while j < bytes.len() && bytes[j] == b'`' {
                        j += 1;
                    }
                    if j - s == tick_len {
                        close = Some(j);
                        break;
                    }
                } else {
                    j += 1;
                }
            }
            let end = close.unwrap_or(i);
            out.push_str(&text[tick_start..end]);
            for idx in tick_start..end {
                map.push(idx);
            }
            i = end;
            continue;
        }

        if bytes[i] == b'*' {
            let run_start = i;
            while i < bytes.len() && bytes[i] == b'*' {
                i += 1;
            }
            let run_end = i;
            let prev_char = text[..run_start].chars().next_back();
            let next_char = text[run_end..].chars().next();

            if prev_char.is_some_and(is_cjk_char) && next_char.is_some_and(is_cjk_opening_punct) {
                out.push(' ');
                map.push(run_start);
            }
            out.push_str(&text[run_start..run_end]);
            for idx in run_start..run_end {
                map.push(idx);
            }
            if prev_char.is_some_and(is_cjk_closing_punct) && next_char.is_some_and(is_cjk_char) {
                out.push(' ');
                map.push(run_end);
            }
            continue;
        }

        let ch = text[i..].chars().next().unwrap();
        let ch_len = ch.len_utf8();
        out.push(ch);
        for idx in i..i + ch_len {
            map.push(idx);
        }
        i += ch_len;
    }
    map.push(text.len());
    (out, map)
}

fn markdown_inline_ranges(text: &str) -> MarkdownInlineRanges {
    use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};
    let mut ranges = MarkdownInlineRanges::default();
    if !text.contains(['*', '_', '`', '[', '<']) {
        return ranges;
    }
    let (inline, map) = cjk_friendly_inline_with_map(text);
    let mut stack = Vec::new();
    let mut outer = None;
    let mut images = Vec::new();
    for (event, span) in Parser::new(&inline).into_offset_iter() {
        match event {
            Event::Start(tag @ (Tag::Strong | Tag::Emphasis)) => {
                let delimiter = if tag == Tag::Strong { 2 } else { 1 };
                let native = inline.as_bytes()[span.start] == b'*' && !stack.contains(&delimiter);
                if stack.is_empty() {
                    outer = Some((span.start, span.end, native.then_some(delimiter)));
                } else if !native && let Some((_, _, delimiter)) = &mut outer {
                    // Word can express bold and italic together, but not two
                    // nested layers of the same formatting. Preserve the markup.
                    *delimiter = None;
                }
                stack.push(delimiter);
            }
            Event::End(TagEnd::Strong | TagEnd::Emphasis) => {
                stack.pop();
                if stack.is_empty() && let Some((start, end, delimiter)) = outer.take() {
                    ranges.emphasis.insert(map[start], (map[end], delimiter));
                }
            }
            Event::InlineHtml(_) if is_preserved_html_block(&inline[span.clone()]) => {
                ranges.html.insert(map[span.start], map[span.end]);
            }
            Event::Start(Tag::Link { link_type: LinkType::Autolink | LinkType::Email, .. })
                if inline[span.clone()].contains('`') =>
            {
                ranges.literal.insert(map[span.start], map[span.end]);
            }
            Event::Start(Tag::Link { link_type: LinkType::Inline, dest_url, title, .. }) => {
                ranges.links.insert(map[span.start], (map[span.end], dest_url.into_string(), title.into_string()));
            }
            Event::Start(Tag::Image { dest_url, title, .. }) => {
                images.push(map[span.start]);
                ranges.images.insert(map[span.start], (map[span.end], dest_url.into_string(), ibis_doc_model::AltText {
                    title: title.into_string(),
                    description: String::new(),
                }));
            }
            Event::End(TagEnd::Image) => { images.pop(); }
            Event::Text(text) if !images.is_empty() => {
                for start in &images {
                    ranges.images.get_mut(start).unwrap().2.description.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak if !images.is_empty() => {
                for start in &images {
                    ranges.images.get_mut(start).unwrap().2.description.push(' ');
                }
            }
            Event::Code(code) => {
                for start in &images {
                    ranges.images.get_mut(start).unwrap().2.description.push_str(&code);
                }
                ranges.code.insert(map[span.start], (map[span.end], code.into_string()));
            }
            _ => {}
        }
    }
    ranges
}

// limit-ok: the text nests at most as the tests of limits_nesting.rs show (quotes, lists, emphasis nested 20,000 deep are read in 2 MiB)
fn parse_inlines(text: &str, ctx: &mut ParseContext<'_>, base_fmt: &RunFormat) -> Vec<FlowRun> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut open_anchors = 0usize;
    let mut i = 0;
    let bytes = text.as_bytes();
    let inline = markdown_inline_ranges(text);
    let bracket_matches = if text.contains('[') && text.contains(']') {
        let mut matches = HashMap::new();
        let mut stack = Vec::new();
        let mut escaped = false;
        for (pos, ch) in text.char_indices() {
            if inline.code.range(..=pos).next_back().is_some_and(|(_, (end, _))| pos < *end) {
                continue;
            }
            if escaped {
                escaped = false;
                continue;
            }
            match ch {
                '\\' => escaped = true,
                '[' => stack.push(pos),
                ']' => {
                    if let Some(open) = stack.pop() {
                        matches.insert(open, pos);
                    }
                }
                _ => {}
            }
        }
        matches
    } else {
        HashMap::new()
    };
    let last_gt = text.rfind('>');

    let flush_plain = |plain: &mut String, out: &mut Vec<FlowRun>, fmt: &RunFormat| {
        if !plain.is_empty() {
            out.push(FlowRun {
                kind: FlowRunKind::Text(std::mem::take(plain)),
                style: FlowRunStyle::default(),
                format: fmt.clone(),
                char_style: None,
                link: None,
                revision: None,
                show_field_code: false,
                field_locked: false,
                control: None,
            });
        }
    };

    let mut open_anchors = 0usize;
    while i < text.len() {
        let rest = &text[i..];
        let bytes = text.as_bytes();

        if let Some(length) = [XLSX_FORMULA_CELL_MARKER, XLSX_FORMAT_CELL_MARKER].into_iter()
            .find_map(|marker| {
                let (payload, _) = rest.strip_prefix(marker)?.split_once(XLSX_CELL_MARKER_END)?;
                Some(marker.len() + payload.len() + XLSX_CELL_MARKER_END.len())
            })
        {
            plain.push_str(&rest[..length]);
            i += length;
            continue;
        }

        if let Some(comment) = rest.strip_prefix(LAW_SENTENCE_COMMENT)
            && let Some((payload, _)) = comment.split_once(" -->")
        {
            i += LAW_SENTENCE_COMMENT.len() + payload.len() + " -->".len();
            continue;
        }

        // An anchor `<a name="x">` / `<a id="x">` and its `</a>`: kept as written in hidden runs, not drawn; the text between them is drawn (K0188 A3).
        if bytes[i] == b'<' {
            let len = match hidden::anchor_tag(rest) {
                Some((len, _)) => {
                    open_anchors += 1;
                    len
                }
                None if open_anchors > 0 => {
                    let closing = hidden::closing_anchor_len(rest);
                    if closing > 0 {
                        open_anchors -= 1;
                    }
                    closing
                }
                None => 0,
            };
            if len > 0 {
                flush_plain(&mut plain, &mut out, base_fmt);
                out.push(hidden_raw_run(&rest[..len], base_fmt));
                i += len;
                continue;
            }
        }

        if let Some((size, body)) = rest.strip_prefix(FORM_RUN_SIZE).and_then(|s| s.split_once(" -->"))
            && let Ok(size) = size.parse::<u32>()
            && (1..=14400).contains(&size)
            && let Some((quoted, _)) = body.split_once(FORM_RUN_END)
            && !quoted.contains(FORM_RUN_SIZE)
        {
            flush_plain(&mut plain, &mut out, base_fmt);
            let format = RunFormat { size: Some(size), ..base_fmt.clone() };
            out.extend(parse_inlines(quoted, ctx, &format));
            i += rest.len() - body.len() + quoted.len() + FORM_RUN_END.len();
            continue;
        }

        // A comment or a style element inside a line: kept as written in a hidden run, not drawn (K0188). A space that follows one that comes after a space goes with it.
        if bytes[i] == b'<' {
            let mut len = hidden::span_len(rest);
            if len > 0 {
                if plain.ends_with(' ') && rest[len..].starts_with(' ') {
                    len += 1;
                }
                flush_plain(&mut plain, &mut out, base_fmt);
                out.push(hidden_raw_run(&rest[..len], base_fmt));
                i += len;
                continue;
            }
        }

        // Escape sequence `\*`, `\[`, etc.
        if bytes[i] == b'\\' && i + 1 < text.len() {
            let next_ch = text[i + 1..].chars().next().unwrap();
            if next_ch.is_ascii_punctuation() {
                flush_plain(&mut plain, &mut out, base_fmt);
                out.push(markdown_literal_punctuation(next_ch, base_fmt, ctx));
                i += 1 + next_ch.len_utf8();
                continue;
            }
        }

        if let Some((id, _)) = rest.strip_prefix("{{form:").and_then(|body| body.split_once("}}"))
            && crate::form_template::valid_field_id(id)
        {
            flush_plain(&mut plain, &mut out, base_fmt);
            let mut run = FlowRun::new(
                FlowRunKind::PlainText { text: "…".into(), placeholder: false },
                FlowRunStyle::default(),
            );
            run.format = base_fmt.clone();
            run.control = Some(Box::new(ibis_doc_model::ControlInfo {
                tag: format!("{}{id}", crate::form_template::PREFIX),
                ..Default::default()
            }));
            out.push(run);
            i += "{{form:".len() + id.len() + "}}".len();
            continue;
        }

        if let Some((consumed, instruction)) = markdown_inline_field(rest) {
            flush_plain(&mut plain, &mut out, base_fmt);
            let kind = if instruction == "PAGE" {
                FlowRunKind::PageNumber
            } else if let Some(bookmark) = instruction.strip_prefix("PAGEREF ").and_then(|rest| rest.strip_suffix(r" \h")) {
                FlowRunKind::PageRef { bookmark: bookmark.to_owned(), shown: "?".into() }
            } else {
                FlowRunKind::Field { instruction, shown: "?".into() }
            };
            let mut run = FlowRun::new(kind, FlowRunStyle::default());
            run.format = base_fmt.clone();
            out.push(run);
            i += consumed;
            continue;
        }

        // CriticMarkup Insertion: `{++text++}`
        if let Some(after) = rest.strip_prefix("{++") {
            if let Some(end) = after.find("++}") {
                flush_plain(&mut plain, &mut out, base_fmt);
                let inner = &after[..end];
                let (author, body) = split_critic_author(inner);
                let mut runs = parse_inlines(body, ctx, base_fmt);
                for r in &mut runs {
                    r.revision = Some(Revision {
                        kind: RevisionKind::Insert,
                        author: author.clone(),
                        date: "2026-01-01T00:00:00Z".to_string(),
                    });
                }
                out.extend(runs);
                i += 3 + end + 3;
                continue;
            }
        }

        // CriticMarkup Deletion: `{--text--}`
        if let Some(after) = rest.strip_prefix("{--") {
            if let Some(end) = after.find("--}") {
                flush_plain(&mut plain, &mut out, base_fmt);
                let inner = &after[..end];
                let (author, body) = split_critic_author(inner);
                let mut runs = parse_inlines(body, ctx, base_fmt);
                for r in &mut runs {
                    r.revision = Some(Revision {
                        kind: RevisionKind::Delete,
                        author: author.clone(),
                        date: "2026-01-01T00:00:00Z".to_string(),
                    });
                }
                out.extend(runs);
                i += 3 + end + 3;
                continue;
            }
        }

        // CriticMarkup Substitution: `{~~old~>new~~}`
        if let Some(after) = rest.strip_prefix("{~~") {
            if let Some(end) = after.find("~~}") {
                let inner = &after[..end];
                if let Some((old_part, new_part)) = inner.split_once("~>") {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let mut del_runs = parse_inlines(old_part, ctx, base_fmt);
                    for r in &mut del_runs {
                        r.revision = Some(Revision {
                            kind: RevisionKind::Delete,
                            author: "Author".to_string(),
                            date: "2026-01-01T00:00:00Z".to_string(),
                        });
                    }
                    let mut ins_runs = parse_inlines(new_part, ctx, base_fmt);
                    for r in &mut ins_runs {
                        r.revision = Some(Revision {
                            kind: RevisionKind::Insert,
                            author: "Author".to_string(),
                            date: "2026-01-01T00:00:00Z".to_string(),
                        });
                    }
                    out.extend(del_runs);
                    out.extend(ins_runs);
                    i += 3 + end + 3;
                    continue;
                }
            }
        }

        // CriticMarkup Comment: `{>>author: comment<<}`
        if let Some(after) = rest.strip_prefix("{>>") {
            if let Some(end) = after.find("<<}") {
                flush_plain(&mut plain, &mut out, base_fmt);
                let inner = after[..end].trim();
                let (author, comment_text) = split_critic_author(inner);
                let cid = ctx.fresh_comment_id();
                let mut cp = FlowParagraph {
                    id: ctx.fresh_id(),
                    style: ctx
                        .styles
                        .paragraph_style_named("annotation text")
                        .map(str::to_string)
                        .or_else(|| ctx.styles.default_paragraph.clone()),
                    runs: vec![FlowRun::new(
                        FlowRunKind::Text(comment_text.to_string()),
                        FlowRunStyle::default(),
                    )],
                    ..FlowParagraph::default()
                };
                cp.resolve(&ctx.styles);
                let initials: String = author.chars().take(2).collect();
                ctx.comments.push(Comment {
                    id: cid,
                    author,
                    initials,
                    date: "2026-01-01T00:00:00Z".to_string(),
                    blocks: vec![Block::Paragraph(cp)],
                    parent: None,
                    done: false,
                    para_id: Some(format!(
                        "{:08X}",
                        0x1C00_0000u32.wrapping_add(cid.wrapping_mul(0x0001_0101)) & 0x7FFF_FFFF
                    )),
                });
                // Wrap the preceding run in CommentStart..CommentEnd if available.
                let start_run = FlowRun {
                    kind: FlowRunKind::CommentStart(cid),
                    style: FlowRunStyle::default(),
                    format: RunFormat::default(),
                    char_style: None,
                    link: None,
                    revision: None,
                    show_field_code: false,
                    field_locked: false,
                    control: None,
                };
                let end_run = FlowRun {
                    kind: FlowRunKind::CommentEnd(cid),
                    style: FlowRunStyle::default(),
                    format: RunFormat::default(),
                    char_style: None,
                    link: None,
                    revision: None,
                    show_field_code: false,
                    field_locked: false,
                    control: None,
                };
                let ref_run = FlowRun::new(FlowRunKind::CommentRef(cid), FlowRunStyle::default());
                if let Some(last) = out.pop() {
                    out.push(start_run);
                    out.push(last);
                    out.push(end_run);
                    out.push(ref_run);
                } else {
                    out.push(start_run);
                    out.push(end_run);
                    out.push(ref_run);
                }
                i += 3 + end + 3;
                continue;
            }
        }

        // Japanese Ruby: `{漢字|かんじ}`
        if let Some(after) = rest.strip_prefix('{') {
            if let Some(close) = after.find('}') {
                let inner = &after[..close];
                if !inner.contains('\n')
                    && let Some((base, ruby)) = inner.split_once('|')
                    && !base.is_empty()
                    && !ruby.is_empty()
                {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    out.push(FlowRun {
                        kind: FlowRunKind::Ruby {
                            base: base.to_string(),
                            text: ruby.to_string(),
                            align: RubyAlign::DistributeSpace,
                            size: 0,
                            raise: 0,
                            font: None,
                        },
                        style: FlowRunStyle::default(),
                        format: base_fmt.clone(),
                        char_style: None,
                        link: None,
                        revision: None,
                        show_field_code: false,
                        field_locked: false,
                        control: None,
                    });
                    i += 1 + close + 1;
                    continue;
                }
            }
        }

        // Narou / Aozora Ruby: `｜漢字《かんじ》`
        if let Some(after) = rest.strip_prefix('｜') {
            if let Some(open_rt) = after.find('《') {
                if !after[open_rt + '《'.len_utf8()..].starts_with('《') {
                    if let Some(close_rt) = after[open_rt + '《'.len_utf8()..].find('》') {
                        let base = &after[..open_rt];
                        let ruby = &after[open_rt + '《'.len_utf8()..open_rt + '《'.len_utf8() + close_rt];
                        if !base.is_empty() && !ruby.is_empty() {
                            flush_plain(&mut plain, &mut out, base_fmt);
                            out.push(FlowRun {
                                kind: FlowRunKind::Ruby {
                                    base: base.to_string(),
                                    text: ruby.to_string(),
                                    align: RubyAlign::DistributeSpace,
                                    size: 0,
                                    raise: 0,
                                    font: None,
                                },
                                style: FlowRunStyle::default(),
                                format: base_fmt.clone(),
                                char_style: None,
                                link: None,
                                revision: None,
                                show_field_code: false,
                                field_locked: false,
                                control: None,
                            });
                            i += '｜'.len_utf8() + open_rt + '《'.len_utf8() + close_rt + '》'.len_utf8();
                            continue;
                        }
                    }
                }
            }
        }

        // Emphasis dots: `《《強調》》`
        if let Some(after) = rest.strip_prefix("《《") {
            if let Some(end) = after.find("》》") {
                let inner = &after[..end];
                if !inner.is_empty() {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let mut fmt = base_fmt.clone();
                    fmt.emphasis = Some(EmphasisMark::Dot);
                    out.extend(parse_inlines(inner, ctx, &fmt));
                    i += "《《".len() + end + "》》".len();
                    continue;
                }
            }
        }

        if let Some((length, path, width, height)) = obsidian::image_embed(rest)
            && let Some((format, data)) = load_local_image(path, ctx.base_dir)
        {
            flush_plain(&mut plain, &mut out, base_fmt);
            let size = resolve_image_size(&data, format, width, height);
            let media = ctx.fresh_media_id();
            ctx.media.push(Media { id: media, format, data: data.into() });
            let mut run = FlowRun::new(
                FlowRunKind::Picture { media, size, look: PictureLook::default() },
                FlowRunStyle::default(),
            );
            run.format = base_fmt.clone();
            out.push(run);
            i += length;
            continue;
        }

        if !ctx.reference_images.is_empty()
            && let Some(key) = markdown_reference_image_label(rest)
            && let Some(image) = ctx.reference_images.get(key)
                .and_then(|candidates| candidates.iter().find(|entry| rest.starts_with(&entry.source)))
        {
            let (len, format, data, alt_text) = (
                image.source.len(), image.format, image.data.clone(), image.alt_text.clone(),
            );
            flush_plain(&mut plain, &mut out, base_fmt);
            let size = resolve_image_size(&data, format, None, None);
            let media = ctx.fresh_media_id();
            ctx.media.push(Media { id: media, format, data });
            let look = PictureLook { alt_text, ..PictureLook::default() };
            let mut run = FlowRun::new(FlowRunKind::Picture { media, size, look }, FlowRunStyle::default());
            run.format = base_fmt.clone();
            out.push(run);
            i += len;
            continue;
        }

        // Images without available media still retain their Markdown source.
        if let Some((end, url, alt_text)) = inline.images.get(&i) {
            let mut total_consumed = end - i;
            let mut explicit_w: Option<Emu> = None;
            let mut explicit_h: Option<Emu> = None;
            let mut anchor = None;
            let mut look = PictureLook { alt_text: alt_text.clone(), ..PictureLook::default() };
            let mut title_only = false;
            let after_paren = &text[*end..];
            if let Some(attr_open) = after_paren.strip_prefix('{') {
                if let Some(attr_close) = attr_open.find('}') {
                    let attr_str = &attr_open[..attr_close];
                    for part in attr_str.split_whitespace() {
                        if let Some(w) = part
                            .strip_prefix("width=")
                            .and_then(|s| parse_length_emu(s, UnitlessLength::Millimeters))
                            .filter(|w| *w > 0)
                        {
                            explicit_w = Some(w);
                        } else if let Some(h) = part
                            .strip_prefix("height=")
                            .and_then(|s| parse_length_emu(s, UnitlessLength::Millimeters))
                            .filter(|h| *h > 0)
                        {
                            explicit_h = Some(h);
                        } else if let Some(encoded) = part.strip_prefix(picture_anchor::ATTRIBUTE) {
                            anchor = picture_anchor::decode(encoded);
                        } else if let Some(crop) = part.strip_prefix("docx-crop=").and_then(parse_picture_crop) {
                            look.crop = crop;
                        } else if let Some((rotation, flip_h, flip_v)) =
                            part.strip_prefix("docx-transform=").and_then(parse_picture_transform)
                        {
                            look.rotation = rotation;
                            look.flip_h = flip_h;
                            look.flip_v = flip_v;
                        } else if let Some((bright, contrast)) =
                            part.strip_prefix("docx-lum=").and_then(|value| value.split_once(','))
                                .and_then(|(bright, contrast)| {
                                    let bright: i32 = bright.parse().ok()?;
                                    let contrast: i32 = contrast.parse().ok()?;
                                    (-100_000..=100_000).contains(&bright)
                                        .then_some(())?;
                                    (-100_000..=100_000).contains(&contrast)
                                        .then_some((bright, contrast))
                                })
                        {
                            look.luminance = Some((bright, contrast));
                        } else if let Some((dark, light)) =
                            part.strip_prefix("docx-duotone=").and_then(|value| value.split_once(','))
                                .and_then(|(dark, light)| Some((parse_hex_rgb(dark)?, parse_hex_rgb(light)?)))
                        {
                            look.duotone = Some((dark, light));
                        } else if let Some(clear) = part.strip_prefix("docx-clear=").and_then(parse_hex_rgb) {
                            look.clear = Some(clear);
                        } else if let Some(opacity) = part.strip_prefix("docx-opacity=")
                            .and_then(|value| value.parse().ok()).filter(|value| (0..=100_000).contains(value))
                        {
                            look.effects.opacity = Some(opacity);
                        } else if let Some(saturation) = part.strip_prefix("docx-saturation=")
                            .and_then(|value| value.parse().ok()).filter(|value| (0..=400_000).contains(value))
                        {
                            look.effects.saturation = Some(saturation);
                        } else if let Some(threshold) = part.strip_prefix("docx-bilevel=")
                            .and_then(|value| value.parse().ok()).filter(|value| (0..=100_000).contains(value))
                        {
                            look.effects.bilevel = Some(threshold);
                        } else if part == "docx-grayscale=true" {
                            look.effects.grayscale = true;
                        } else if let Some(title) = part.strip_prefix("docx-title=")
                            .and_then(decode_base64).and_then(|bytes| String::from_utf8(bytes).ok())
                        {
                            look.alt_text.title = title;
                        } else if part == "docx-alt=title" {
                            title_only = true;
                        } else if part == "docx-decorative=true" {
                            look.decorative = true;
                        }
                    }
                    total_consumed += 1 + attr_close + 1;
                }
            }
            if let Some((format, data)) = decode_data_uri_image(url).or_else(|| load_local_image(url, ctx.base_dir)) {
                let img_size = resolve_image_size(&data, format, explicit_w, explicit_h);
                flush_plain(&mut plain, &mut out, base_fmt);
                let media_id = ctx.fresh_media_id();
                ctx.media.push(Media {
                    id: media_id,
                    format,
                    data: data.into(),
                });
                if title_only {
                    look.alt_text.title = std::mem::take(&mut look.alt_text.description);
                }
                let kind = if let Some(anchor) = anchor {
                    let mut picture = ibis_doc_model::Picture::new(media_id);
                    picture.alt_text = look.alt_text;
                    picture.decorative = look.decorative;
                    picture.crop = look.crop;
                    picture.luminance = look.luminance;
                    picture.duotone = look.duotone;
                    picture.clear = look.clear;
                    picture.effects = look.effects;
                    let mut shape = Shape::new(
                        ctx.fresh_shape_id(),
                        EmuRect::new(anchor.offset_x, anchor.offset_y, img_size.width, img_size.height),
                        ShapeKind::Picture(picture),
                    );
                    shape.floating = Some(anchor);
                    shape.rotation = look.rotation;
                    shape.flip_h = look.flip_h;
                    shape.flip_v = look.flip_v;
                    FlowRunKind::Shape(Box::new(shape))
                } else {
                    FlowRunKind::Picture { media: media_id, size: img_size, look }
                };
                out.push(FlowRun {
                    kind,
                    style: FlowRunStyle::default(),
                    format: base_fmt.clone(),
                    char_style: None,
                    link: None,
                    revision: None,
                    show_field_code: false,
                    field_locked: false,
                    control: None,
                });
                i += total_consumed;
                continue;
            }
            plain.push_str(&rest[..total_consumed]);
            i += total_consumed;
            continue;
        }


        // Footnote reference: `[^id]`
        if let Some(after) = rest.strip_prefix("[^") {
            if let Some(close) = after.find(']') {
                let label = &after[..close];
                if !label.is_empty()
                    && !label.contains(' ')
                    && !after[close + 1..].starts_with(':')
                    && ctx
                        .defined_footnote_labels
                        .as_ref()
                        .is_none_or(|defs| defs.contains(label))
                {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let id = ctx.footnote_id_for(label);
                    let mut fmt = base_fmt.clone();
                    fmt.position = Some(VerticalPosition::Superscript);
                    out.push(FlowRun {
                        kind: FlowRunKind::NoteRef {
                            endnote: markdown_endnote_id(label).is_some(),
                            id,
                        },
                        style: FlowRunStyle::default(),
                        format: fmt,
                        char_style: None,
                        link: None,
                        revision: None,
                        show_field_code: false,
                        field_locked: false,
                        control: None,
                    });
                    i += 2 + close + 1;
                    continue;
                }
            }
        }

        // Span attributes or Link: `[text]{.tcy}` / `[text]{.em}` / `[text](url)`
        if let Some(after_open) = rest.strip_prefix('[') {
            if let Some(close_bracket) = bracket_matches.get(&i).map(|&close_pos| close_pos - (i + 1)) {
                let inner_text = &after_open[..close_bracket];
                let after_bracket = &after_open[close_bracket + 1..];

                // `[text]{.tcy}` or `[text]{.em}`
                if let Some(attr_after) = after_bracket.strip_prefix('{') {
                    if let Some(attr_close) = attr_after.find('}') {
                        let attr_body = attr_after[..attr_close].trim();
                        if matches!(attr_body, ".tcy" | "tcy") {
                            flush_plain(&mut plain, &mut out, base_fmt);
                            let mut fmt = base_fmt.clone();
                            fmt.tate_chu_yoko = Some(true);
                            out.extend(parse_inlines(inner_text, ctx, &fmt));
                            i += 1 + close_bracket + 1 + 1 + attr_close + 1;
                            continue;
                        } else if matches!(attr_body, ".em" | ".emphasis" | "em") {
                            flush_plain(&mut plain, &mut out, base_fmt);
                            let mut fmt = base_fmt.clone();
                            fmt.emphasis = Some(EmphasisMark::Dot);
                            out.extend(parse_inlines(inner_text, ctx, &fmt));
                            i += 1 + close_bracket + 1 + 1 + attr_close + 1;
                            continue;
                        }
                    }
                }

                let label = &rest[..close_bracket + 2];
                if !after_bracket.starts_with(':')
                    && let Some(entry) = ctx.markdown_links.get(label)
                    .and_then(|candidates| candidates.iter().find(|entry| rest.starts_with(&entry.source)))
                {
                    let link = entry.link.clone();
                    let len = entry.source.len();
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let mut runs = parse_inlines(inner_text, ctx, &link_format(base_fmt));
                    apply_markdown_link(&mut runs, link, base_fmt, out.last(), ctx);
                    out.extend(runs);
                    i += len;
                    continue;
                }

                if let Some((end, target, title)) = inline.links.get(&i) {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let link = if let Some(anchor) = target.strip_prefix('#') {
                        Link::Anchor(anchors::link_target(anchor))
                    } else {
                        Link::Url(target.clone())
                    };
                    let link = if title.is_empty() { link } else { link.with_title(title.clone()) };
                    let mut runs = parse_inlines(inner_text, ctx, &link_format(base_fmt));
                    apply_markdown_link(&mut runs, link, base_fmt, out.last(), ctx);
                    out.extend(runs);
                    i = *end;
                    continue;
                }
                if after_bracket.starts_with("(<")
                    && last_gt.is_none_or(|pos| i + 1 + close_bracket + 2 > pos)
                {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    out.push(markdown_literal_punctuation('[', base_fmt, ctx));
                    i += 1;
                    continue;

                }
            }
        }

        if rest.starts_with("[[") && !text[..i].ends_with(['!', '[']) {
            let link = obsidian::local_link(rest).map(|(len, anchor, label)| {
                let escaped = if is_word_bookmark(anchor) {
                    anchor.to_owned()
                } else {
                    percent_encoding::utf8_percent_encode(anchor, percent_encoding::NON_ALPHANUMERIC)
                        .to_string()
                };
                (len, Link::Anchor(escaped), label)
            }).or_else(|| obsidian::file_link(rest).map(|(len, target, label)| {
                (len, Link::Url(format!("[[{target}]]")), label)
            }));
            if let Some((len, link, label)) = link {
                flush_plain(&mut plain, &mut out, base_fmt);
                let mut run = FlowRun::new(FlowRunKind::Text(label.into()), FlowRunStyle::default());
                run.format = link_format(base_fmt);
                run.link = Some(link);
                out.push(run);
                i += len;
                continue;
            }
        }

        if let Some((len, _, label)) = myst::reference(rest) {
            flush_plain(&mut plain, &mut out, base_fmt);
            let mut run = FlowRun::new(FlowRunKind::Text(rest[..len].into()), FlowRunStyle::default());
            run.format = base_fmt.clone();
            run.link = Some(Link::Anchor(format!("{PENDING_MYST_REFERENCE}{label}")));
            out.push(run);
            i += len;
            continue;
        }

        if let Some(&end) = inline.html.get(&i) {
            flush_plain(&mut plain, &mut out, base_fmt);
            append_markdown_html_runs(&text[i..end], base_fmt, ctx, &mut out);
            i = end;
            continue;
        }
        if let Some(&end) = inline.literal.get(&i) {
            plain.push_str(&text[i..end]);
            i = end;
            continue;
        }
        if let Some((end, code)) = inline.code.get(&i) {
            flush_plain(&mut plain, &mut out, base_fmt);
            let mut format = base_fmt.clone();
            format.font = Some("Consolas".to_owned());
            format.h_ansi_font = Some("Consolas".to_owned());
            format.east_asian_font = Some("ＭＳ ゴシック".to_owned());
            format.highlight = Some(Some(Rgb(0xF2F4F8)));
            let mut run = FlowRun::new(FlowRunKind::Text(code.clone()), FlowRunStyle::default());
            run.format = format;
            out.push(run);
            i = *end;
            continue;
        }
        if bytes[i] == b'`' {
            let run_len = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            flush_plain(&mut plain, &mut out, base_fmt);
            let mut run = markdown_literal_punctuation('`', base_fmt, ctx);
            if run_len > 1 {
                run.kind = FlowRunKind::Text("`".repeat(run_len));
            }
            out.push(run);
            i += run_len;
            continue;
        }

        // Inline math: `$math$`
        if let Some(after) = rest.strip_prefix('$')
            && !after.starts_with('$')
        {
            let mut search_from = 0usize;
            let mut found_end = None;
            while let Some(rel) = after[search_from..].find('$') {
                let candidate = search_from + rel;
                let abs_pos = i + 1 + candidate;
                if inline
                    .code
                    .range(..=abs_pos)
                    .next_back()
                    .is_some_and(|(_, (end, _))| abs_pos < *end)
                {
                    search_from = candidate + 1;
                    continue;
                }
                found_end = Some(candidate);
                break;
            }
            if let Some(end) = found_end {
                let latex = &after[..end];
                if !latex.is_empty() && !latex.starts_with(' ') && !latex.ends_with(' ') {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let math = parse_latex(latex);
                    out.push(FlowRun {
                        kind: FlowRunKind::Math {
                            math,
                            display: false,
                        },
                        style: FlowRunStyle::default(),
                        format: base_fmt.clone(),
                        char_style: None,
                        link: None,
                        revision: None,
                        show_field_code: false,
                        field_locked: false,
                        control: None,
                    });
                    i += 1 + end + 1;
                    continue;
                }
            }
        }

        // Inline math: `$math$` (#397: spaces just inside the dollars are allowed, as in MathJax; see `inline_math_end`).
        if let Some(after) = rest.strip_prefix('$') {
            if let Some(end) = inline_math_end(after) {
                flush_plain(&mut plain, &mut out, base_fmt);
                let math = parse_latex(after[..end].trim_matches([' ', '\t']));
                out.push(FlowRun {
                    kind: FlowRunKind::Math { math, display: false },
                    style: FlowRunStyle::default(),
                    format: base_fmt.clone(),
                    char_style: None,
                    link: None,
                    revision: None,
                    show_field_code: false,
                    field_locked: false,
                    control: None,
                });
                i += 1 + end + 1;
                continue;
            }
        }

        if let Some(&(end, delimiter)) = inline.emphasis.get(&i) {
            if let Some(delimiter) = delimiter {
                flush_plain(&mut plain, &mut out, base_fmt);
                let mut fmt = base_fmt.clone();
                if delimiter == 2 {
                    fmt.bold = Some(true);
                } else {
                    fmt.italic = Some(true);
                }
                out.extend(parse_inlines(&text[i + delimiter..end - delimiter], ctx, &fmt));
            } else {
                plain.push_str(&text[i..end]);
            }
            i = end;
            continue;
        }

        // Strikethrough: `~~text~~`
        if let Some(after) = rest.strip_prefix("~~") {
            if let Some(end) = find_unescaped_markdown_delimiter(after, "~~") {
                if end > 0 {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let mut fmt = base_fmt.clone();
                    fmt.strike = Some(true);
                    out.extend(parse_inlines(&after[..end], ctx, &fmt));
                    i += 2 + end + 2;
                    continue;
                }
            }
        }

        // Underline: `++text++`
        if let Some(after) = rest.strip_prefix("++") {
            if let Some(end) = find_unescaped_markdown_delimiter(after, "++") {
                if end > 0 {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let mut fmt = base_fmt.clone();
                    fmt.underline = Some(true);
                    out.extend(parse_inlines(&after[..end], ctx, &fmt));
                    i += 2 + end + 2;
                    continue;
                }
            }
        }

        // Highlight: `==text==`
        if let Some(after) = rest.strip_prefix("==") {
            if let Some(end) = find_unescaped_markdown_delimiter(after, "==") {
                if end > 0 {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let mut fmt = base_fmt.clone();
                    fmt.highlight = Some(Some(Rgb(0xFFFF00)));
                    out.extend(parse_inlines(&after[..end], ctx, &fmt));
                    i += 2 + end + 2;
                    continue;
                }
            }
        }

        // Superscript: `^text^`
        if let Some(after) = rest.strip_prefix('^') {
            if let Some(end) = find_unescaped_markdown_delimiter(after, "^") {
                if end > 0 && !after[..end].contains(' ') {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let mut fmt = base_fmt.clone();
                    fmt.position = Some(VerticalPosition::Superscript);
                    out.extend(parse_inlines(&after[..end], ctx, &fmt));
                    i += 1 + end + 1;
                    continue;
                }
            }
        }

        // Subscript: `~text~`
        if let Some(after) = rest.strip_prefix('~') {
            if !after.starts_with('~') {
                if let Some(end) = find_unescaped_markdown_delimiter(after, "~") {
                    if end > 0 && !after[..end].contains(' ') {
                        flush_plain(&mut plain, &mut out, base_fmt);
                        let mut fmt = base_fmt.clone();
                        fmt.position = Some(VerticalPosition::Subscript);
                        out.extend(parse_inlines(&after[..end], ctx, &fmt));
                        i += 1 + end + 1;
                        continue;
                    }
                }
            }
        }

        let ch = rest.chars().next().unwrap();
        plain.push(ch);
        i += ch.len_utf8();
    }

    flush_plain(&mut plain, &mut out, base_fmt);
    out
}

fn find_unescaped_markdown_delimiter(text: &str, delimiter: &str) -> Option<usize> {
    text.match_indices(&delimiter[..1]).map(|(index, _)| index).find(|&index| {
        text[index..].starts_with(delimiter) && !ends_with_markdown_break_escape(&text[..index])
    })
}

fn find_matching_bracket(s: &str) -> Option<usize> {
    find_matching_bracket_outside(s, |_| false)
}

fn find_matching_bracket_outside(s: &str, ignored: impl Fn(usize) -> bool) -> Option<usize> {
    let mut depth = 1usize;
    let mut escaped = false;
    for (idx, ch) in s.char_indices() {
        if ignored(idx) {
            continue;
        }
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn split_critic_author(s: &str) -> (String, &str) {
    if let Some((author, rest)) = s.split_once(':') {
        let a = author.trim();
        if !a.is_empty() && a.len() <= 32 && !a.contains('\n') {
            return (a.to_string(), rest.trim());
        }
    }
    ("Author".to_string(), s)
}

fn decode_data_uri_image(uri: &str) -> Option<(MediaFormat, Vec<u8>)> {
    let after_data = uri.strip_prefix("data:image/")?;
    let (mime_sub, b64) = after_data.split_once(";base64,")?;
    let format = match mime_sub.to_ascii_lowercase().as_str() {
        "png" => MediaFormat::Png,
        "jpeg" | "jpg" => MediaFormat::Jpeg,
        "gif" => MediaFormat::Gif,
        "bmp" => MediaFormat::Bmp,
        "tiff" => MediaFormat::Tiff,
        "webp" => MediaFormat::Webp,
        "svg+xml" | "svg" => MediaFormat::Svg,
        "x-emf" | "emf" => MediaFormat::Emf,
        "x-wmf" | "wmf" => MediaFormat::Wmf,
        _ => return None,
    };
    let bytes = decode_base64(b64.trim())?;
    Some((format, bytes))
}

/// Locate the enclosing Obsidian Vault root (a directory containing `.obsidian/`) for `base_dir`.
#[cfg(not(target_family = "wasm"))]
fn find_obsidian_vault_root(base_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut current = std::fs::canonicalize(base_dir).ok()?;
    for _ in 0..16 {
        if current.join(".obsidian").is_dir() {
            return Some(current);
        }
        if !current.pop() {
            break;
        }
    }
    None
}

#[cfg(not(target_family = "wasm"))]
fn obsidian_attachment_folder(vault_root: &std::path::Path) -> Option<String> {
    let app_json = vault_root.join(".obsidian").join("app.json");
    let raw = std::fs::read_to_string(app_json).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    value
        .get("attachmentFolderPath")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[cfg(not(target_family = "wasm"))]
fn resolve_confined_file(
    candidate: &std::path::Path,
    boundary: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let canon = std::fs::canonicalize(candidate).ok()?;
    if canon.starts_with(boundary) && canon.is_file() {
        Some(canon)
    } else {
        None
    }
}

#[cfg(not(target_family = "wasm"))]
fn find_image_in_vault(
    vault_root: &std::path::Path,
    canon_base: &std::path::Path,
    file_name: &str,
) -> Option<std::path::PathBuf> {
    use std::cmp::Reverse;

    const MAX_ENTRIES: usize = 10_000;
    let target_lower = file_name.to_lowercase();
    let mut exact = Vec::new();
    let mut ci = Vec::new();
    let mut remaining = MAX_ENTRIES;
    let mut dirs = vec![vault_root.to_path_buf()];

    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if remaining == 0 {
                break;
            }
            remaining -= 1;
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if name_str.starts_with('.') || name_str.starts_with("~$") {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let path = entry.path();
            if file_type.is_dir() {
                dirs.push(path);
            } else if file_type.is_file() {
                if name_str == file_name {
                    exact.push(path);
                } else if exact.is_empty() && name_str.to_lowercase() == target_lower {
                    ci.push(path);
                }
            }
        }
        if remaining == 0 {
            break;
        }
    }

    let candidates = if !exact.is_empty() { exact } else { ci };
    if candidates.is_empty() {
        return None;
    }
    let base_rel = canon_base.strip_prefix(vault_root).unwrap_or(std::path::Path::new(""));
    let base_parts: Vec<&std::ffi::OsStr> = base_rel.iter().collect();
    candidates
        .into_iter()
        .filter_map(|path| resolve_confined_file(&path, vault_root))
        .max_by_key(|canon| {
            let rel = canon.strip_prefix(vault_root).unwrap_or(std::path::Path::new(""));
            let parent = rel.parent().unwrap_or(std::path::Path::new(""));
            let same_dir = parent == base_rel;
            let common = base_parts
                .iter()
                .zip(parent.iter())
                .take_while(|(a, b)| **a == *b)
                .count();
            let depth = rel.components().count();
            (same_dir, common, Reverse(depth))
        })
}

/// Load a relative local image path against `base_dir` (non-WASM only, confined within `base_dir`
/// or the enclosing Obsidian Vault root when present).
/// A picture the Markdown names (`load_local_image`): the Marp deck reads its pictures as the document does (GitHub #404).
pub(crate) fn load_image_file(url: &str, base_dir: Option<&std::path::Path>) -> Option<(MediaFormat, Vec<u8>)> {
    load_local_image(url, base_dir)
}

/// Resolve an image reference (data URI, in-memory asset map, or path relative to `base_dir`)
/// and register it in `presentation` as media, returning `(MediaId, natural_size_emu)`.
pub(super) fn load_slide_image_media(
    src: &str,
    base_dir: Option<&std::path::Path>,
    in_memory: Option<&std::collections::BTreeMap<String, Vec<u8>>>,
    presentation: &mut Presentation,
) -> Option<(MediaId, EmuSize)> {
    let clean = src.trim();
    if clean.is_empty() {
        return None;
    }
    let (format, bytes) = if clean.starts_with("data:image/") {
        decode_data_uri_image(clean)?
    } else if let Some(map) = in_memory
        && let Some(raw) = map.get(clean)
    {
        let fmt = detect_image_format(raw, std::path::Path::new(clean)).unwrap_or_else(|| {
            if raw.windows(4).any(|w| w.eq_ignore_ascii_case(b"<svg")) {
                MediaFormat::Svg
            } else {
                MediaFormat::Png
            }
        });
        (fmt, raw.clone())
    } else {
        load_image_file(clean, base_dir)?
    };
    let size = if format == MediaFormat::Svg {
        let (pw, ph) = parse_svg_dimensions(&String::from_utf8_lossy(&bytes));
        EmuSize::new(
            (pw as Emu * 9_525).max(EMU_PER_PT * 10),
            (ph as Emu * 9_525).max(EMU_PER_PT * 10),
        )
    } else if infer_image_dimensions_px(&bytes, format).is_some() {
        resolve_image_size(&bytes, format, None, None)
    } else if let Ok(img) = image::load_from_memory(&bytes) {
        let (pw, ph) = (img.width(), img.height());
        let max_w = 5 * EMU_PER_INCH;
        let mut w = pw as Emu * 9_525;
        let mut h = ph as Emu * 9_525;
        if w > max_w && w > 0 {
            h = ((h as f64) * (max_w as f64) / (w as f64)).round() as Emu;
            w = max_w;
        }
        EmuSize::new(w.max(EMU_PER_PT * 10), h.max(EMU_PER_PT * 10))
    } else {
        resolve_image_size(&bytes, format, None, None)
    };
    let mid = presentation.add_media(format, bytes);
    Some((mid, size))
}
#[cfg(not(target_family = "wasm"))]
fn load_local_image(url: &str, base_dir: Option<&std::path::Path>) -> Option<(MediaFormat, Vec<u8>)> {
    let base_dir = base_dir?;
    let clean = url.split(['?', '#']).next().unwrap_or(url).trim();
    if clean.is_empty()
        || clean.starts_with("http://")
        || clean.starts_with("https://")
        || clean.starts_with("data:")
        || clean.starts_with("file:")
    {
        return None;
    }
    let rel = std::path::Path::new(clean);
    if rel.is_absolute() {
        return None;
    }
    let canon_base = std::fs::canonicalize(base_dir).ok()?;
    let mut resolved = resolve_confined_file(&base_dir.join(rel), &canon_base);

    if resolved.is_none()
        && let Some(vault_root) = find_obsidian_vault_root(&canon_base)
    {
        // 1. Relative to the note inside the vault (e.g. `../attachments/pic.png`).
        resolved = resolve_confined_file(&base_dir.join(rel), &vault_root);

        // 2. Configured Obsidian attachmentFolderPath in `.obsidian/app.json`.
        if resolved.is_none()
            && let Some(folder) = obsidian_attachment_folder(&vault_root)
        {
            let folder_base = if folder == "/" {
                vault_root.clone()
            } else if let Some(sub) = folder.strip_prefix("./") {
                canon_base.join(sub)
            } else if folder == "." {
                canon_base.clone()
            } else {
                vault_root.join(folder.trim_start_matches('/'))
            };
            resolved = resolve_confined_file(&folder_base.join(rel), &vault_root);
        }

        // 3. Vault-root relative path (e.g. `![[assets/pic.png]]` or root-level `![[pic.png]]`).
        if resolved.is_none() {
            resolved = resolve_confined_file(&vault_root.join(rel), &vault_root);
        }

        // 4. Bare file name resolved anywhere inside the vault (nearest folder preferred).
        if resolved.is_none() && !clean.contains('/') && !clean.contains('\\') {
            resolved = find_image_in_vault(&vault_root, &canon_base, clean);
        }
    }

    let canon_file = resolved?;
    let bytes = std::fs::read(&canon_file).ok()?;
    let format = detect_image_format(&bytes, &canon_file)?;
    Some((format, bytes))
}

#[cfg(target_family = "wasm")]
fn load_local_image(_url: &str, _base_dir: Option<&std::path::Path>) -> Option<(MediaFormat, Vec<u8>)> {
    None
}

fn detect_image_format(bytes: &[u8], path: &std::path::Path) -> Option<MediaFormat> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(MediaFormat::Png);
    }
    if bytes.starts_with(b"\xFF\xD8\xFF") {
        return Some(MediaFormat::Jpeg);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(MediaFormat::Gif);
    }
    if bytes.starts_with(b"BM") {
        return Some(MediaFormat::Bmp);
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some(MediaFormat::Webp);
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return Some(MediaFormat::Tiff);
    }
    let ext = path.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => Some(MediaFormat::Png),
        Some("jpg" | "jpeg") => Some(MediaFormat::Jpeg),
        Some("gif") => Some(MediaFormat::Gif),
        Some("bmp") => Some(MediaFormat::Bmp),
        Some("webp") => Some(MediaFormat::Webp),
        Some("tif" | "tiff") => Some(MediaFormat::Tiff),
        Some("svg") => Some(MediaFormat::Svg),
        Some("emf") => Some(MediaFormat::Emf),
        Some("wmf") => Some(MediaFormat::Wmf),
        _ => None,
    }
}

pub(crate) fn infer_image_dimensions_px(data: &[u8], format: MediaFormat) -> Option<(u32, u32)> {
    match format {
        MediaFormat::Png if data.len() >= 24 && data.starts_with(b"\x89PNG\r\n\x1a\n") => {
            let w = u32::from_be_bytes(data[16..20].try_into().ok()?);
            let h = u32::from_be_bytes(data[20..24].try_into().ok()?);
            (w > 0 && h > 0).then_some((w, h))
        }
        MediaFormat::Gif if data.len() >= 10 && (data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) => {
            let w = u16::from_le_bytes(data[6..8].try_into().ok()?) as u32;
            let h = u16::from_le_bytes(data[8..10].try_into().ok()?) as u32;
            (w > 0 && h > 0).then_some((w, h))
        }
        MediaFormat::Bmp if data.len() >= 26 && data.starts_with(b"BM") => {
            let w = i32::from_le_bytes(data[18..22].try_into().ok()?).unsigned_abs();
            let h = i32::from_le_bytes(data[22..26].try_into().ok()?).unsigned_abs();
            (w > 0 && h > 0).then_some((w, h))
        }
        _ => None,
    }
}

fn resolve_image_size(data: &[u8], format: MediaFormat, explicit_w: Option<Emu>, explicit_h: Option<Emu>) -> EmuSize {
    match (explicit_w, explicit_h) {
        (Some(w), Some(h)) => EmuSize::new(w, h),
        (Some(w), None) => {
            let h = infer_image_dimensions_px(data, format)
                .map(|(pw, ph)| ((w as f64) * (ph as f64) / (pw as f64)).round() as Emu)
                .unwrap_or(w * 2 / 3);
            EmuSize::new(w, h.max(EMU_PER_PT * 10))
        }
        (None, Some(h)) => {
            let w = infer_image_dimensions_px(data, format)
                .map(|(pw, ph)| ((h as f64) * (pw as f64) / (ph as f64)).round() as Emu)
                .unwrap_or(h * 3 / 2);
            EmuSize::new(w.max(EMU_PER_PT * 10), h)
        }
        (None, None) => {
            if let Some((pw, ph)) = infer_image_dimensions_px(data, format) {
                // Assume 96 DPI (9525 EMU per px), capped to 5 inches wide.
                let max_w = 5 * EMU_PER_INCH;
                let mut w = pw as Emu * 9_525;
                let mut h = ph as Emu * 9_525;
                if w > max_w {
                    h = ((h as f64) * (max_w as f64) / (w as f64)).round() as Emu;
                    w = max_w;
                }
                EmuSize::new(w.max(EMU_PER_PT * 10), h.max(EMU_PER_PT * 10))
            } else {
                EmuSize::new(3 * EMU_PER_INCH, 2 * EMU_PER_INCH)
            }
        }
    }
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let cleaned: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'=')
        .collect();
    let mut out = Vec::with_capacity(cleaned.len() * 3 / 4);
    let mut chunks = cleaned.chunks(4);
    for chunk in &mut chunks {
        match chunk.len() {
            4 => {
                let (a, b, c, d) = (val(chunk[0])?, val(chunk[1])?, val(chunk[2])?, val(chunk[3])?);
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
                out.push((c << 6) | d);
            }
            3 => {
                let (a, b, c) = (val(chunk[0])?, val(chunk[1])?, val(chunk[2])?);
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
            }
            2 => {
                let (a, b) = (val(chunk[0])?, val(chunk[1])?);
                out.push((a << 2) | (b >> 4));
            }
            _ => return None,
        }
    }
    Some(out)
}

pub(crate) fn encode_base64(data: &[u8]) -> String {
    ibis_ooxml::base64::encode(data)
}

// ============================================================================
// Serializer (FlowDocument -> Deterministic Rich Markdown)
// ============================================================================

/// Export a [`FlowDocument`] and its media to deterministic Rich Markdown.
pub fn export_markdown(doc: &FlowDocument, media: &[Media]) -> String {
    export_markdown_with_positions(doc, media, &mut Vec::new(), |_, _, _| {})
}

/// Export a [`FlowDocument`] and its media to deterministic Rich Markdown together with a
/// block-level [`MarkdownSourceMap`] covering every top-level `doc.body` block.
pub fn export_markdown_with_source_map(
    doc: &FlowDocument,
    media: &[Media],
) -> (String, MarkdownSourceMap) {
    let mut spans: Vec<(usize, usize, usize)> = Vec::with_capacity(doc.body.len());
    let text = export_markdown_with_positions(doc, media, &mut Vec::new(), |source, start, end| {
        if let MarkdownSource::Body(index, _) = source {
            spans.push((index, start, end));
        }
    });
    let map = MarkdownSourceMap::from_byte_spans(&text, doc, spans, true);
    (text, map)
}

enum MarkdownSource<'a> {
    Body(usize, &'a Block),
    Note { note: &'a Note, endnote: bool },
    TableCell { index: usize, table: &'a FlowTable, row: usize, column: usize, cell: &'a FlowCell },
}

fn export_markdown_with_positions<'a>(
    doc: &'a FlowDocument,
    media: &[Media],
    source_diagnostics: &mut Vec<SourceDiagnostic>,
    mut record: impl FnMut(MarkdownSource<'a>, usize, usize),
) -> String {
    let mut out = String::new();
    let list_labels = (doc.styles.numbering.nums.values()
        .any(|list| list.start_overrides.values().any(|&start| start != 1))
        || doc.body.iter().any(|block| matches!(block, Block::Paragraph(p) if p.list.is_some()
            && (markdown_quote_style(p.style.as_deref()).is_some() || markdown_quoted_list_style(p.style.as_deref()).is_some()))))
        .then(|| ibis_doc_model::flow::list_labels(doc));


    // 1. YAML Frontmatter (written when metadata, non-default page setup, headers/footers, or watermark exist)
    let fm = serialize_frontmatter(doc, source_diagnostics);
    if !fm.is_empty() {
        out.push_str("---\n");
        out.push_str(&fm);
        out.push_str("---\n\n");
    }

    for xml in &doc.bibliography_sources {
        write_named_fence(BIBLIOGRAPHY_FENCE, xml, &mut out);
    }

    let comments_by_id: HashMap<u32, &Comment> = doc.comments.iter().map(|c| (c.id, c)).collect();

    // 2. Body blocks
    let mut prev_was_list = false;
    let mut has_sections = false;
    let form_layout = document_has_form_fields(doc);
    let mut i = 0;
    while i < doc.body.len() {
        let block = &doc.body[i];

        // Skip auto-generated cover page chrome delimited by `_sorane_cover_start`..`_sorane_cover_end`.
        if let Block::Paragraph(p) = block
            && p.bookmarks.iter().any(|b| b == document_template::COVER_START_BOOKMARK)
        {
            if let Some(end_rel) = doc.body[i..].iter().position(|b| {
                matches!(
                    b,
                    Block::Paragraph(ep)
                        if ep.bookmarks.iter().any(|bm| bm == document_template::COVER_END_BOOKMARK)
                )
            }) {
                i += end_rel + 1;
                continue;
            }
        }

        // Skip auto-generated TOC heading (`CONTENTS`) and trailing page break chrome.
        if let Block::Paragraph(p) = block
            && p.bookmarks.iter().any(|b| {
                b == document_template::TOC_HEADING_BOOKMARK
                    || b == document_template::TOC_BREAK_BOOKMARK
                    || b == document_template::AI_DISCLOSURE_BOOKMARK
            })
        {
            i += 1;
            continue;
        }

        // A bibliography result can span several paragraphs. Only consume
        // a complete field so a malformed document cannot hide later text.
        if let Block::Paragraph(paragraph) = block
            && let Some(marker) = paragraph.field_start.as_deref().and_then(format_markdown_bibliography)
            && let Some(end) = generated_bibliography_end(&doc.body, i)
        {
            if prev_was_list && !out.ends_with("\n\n") {
                out.push('\n');
            }
            let start = out.len();
            out.push_str(&marker);
            out.push_str("\n\n");
            record(MarkdownSource::Body(i, block), start, out.len());
            prev_was_list = false;
            i = end + 1;
            continue;
        }

        // Collapse TOC field blocks back to the Markdown directive.
        if let Block::Paragraph(p) = block {
            if p.field_start
                .as_deref()
                .is_some_and(|f| f.trim_start().starts_with("TOC"))
            {
                if prev_was_list {
                    out.push('\n');
                    prev_was_list = false;
                }
                let start = out.len();
                out.push_str("::: toc\n\n");
                record(MarkdownSource::Body(i, block), start, out.len());
                while i < doc.body.len() {
                    let is_end = matches!(&doc.body[i], Block::Paragraph(ep) if ep.field_end);
                    i += 1;
                    if is_end {
                        break;
                    }
                }
                continue;
            }
        }

        let is_list = is_markdown_list_item(block)
            && !matches!(block, Block::Paragraph(p) if markdown_quote_style(p.style.as_deref()).is_some());
        if prev_was_list && !is_list && !starts_tight_item_quote(block) && !starts_tight_list_continuation(block) && !starts_item_table(block) && !out.ends_with("\n\n") {
            out.push('\n');
        }

        let start = out.len();
        match block {
            Block::Table(table) => serialize_table(table, media, &comments_by_id, &mut out, &mut |row, column, cell, start, end| {
                record(MarkdownSource::TableCell { index: i, table, row, column, cell }, start, end);
            }),
            Block::Paragraph(p) => serialize_paragraph(
                p, doc, media, &comments_by_id, &mut out, form_layout, source_diagnostics,
                list_labels.as_ref().and_then(|labels| labels.get(&p.id)).map(String::as_str),
            ),
        }
        finish_markdown_quote(block, doc.body.get(i + 1), &mut out);
        record(MarkdownSource::Body(i, block), start, out.len());
        prev_was_list = is_list;
        if let Block::Paragraph(paragraph) = block
            && let Some(section) = &paragraph.section
        {
            write_section_marker(&mut out, paragraph.section_break, &section.page, section.restart_numbering,
                section.title_page, section.parts.each_ref().map(Option::as_deref));
            has_sections = true;
            prev_was_list = false;
        }
        i += 1;
    }

    let parts = [
        &doc.header, &doc.footer, &doc.header_first, &doc.footer_first,
        &doc.header_even, &doc.footer_even,
    ];
    if has_sections || doc.title_page || parts[2..].iter().any(|blocks| !blocks.is_empty()) {
        let parts = std::array::from_fn(|index| (!doc.linked[index]).then_some(parts[index].as_slice()));
        write_section_marker(&mut out, ibis_doc_model::SectionBreak::None, &doc.page, doc.restart_numbering,
            doc.title_page, parts);
    }

    // 3. Footnotes and endnotes have independent OOXML ID spaces.
    if !(doc.footnotes.is_empty() && doc.endnotes.is_empty()) && !out.ends_with("\n\n") && !out.is_empty() {
        out.push('\n');
    }
    for (notes, endnote) in [(&doc.footnotes, false), (&doc.endnotes, true)] {
        for note in notes {
            let start = out.len();
            let label = note
                .label
                .clone()
                .unwrap_or_else(|| markdown_note_label(note.id, endnote));
            let mut blocks = note.blocks.clone();
            if let Some(Block::Paragraph(paragraph)) = blocks.first_mut() {
                let marker_runs = paragraph.runs.iter().take_while(|run| {
                    matches!(run.kind, FlowRunKind::NoteMark)
                        || matches!(&run.kind, FlowRunKind::Text(text) if text == " ")
                }).count();
                paragraph.runs.drain(..marker_runs);
                if paragraph.runs.is_empty() && paragraph.list.is_none() && blocks.len() > 1 {
                    blocks.remove(0);
                }
            }

            if let [Block::Paragraph(paragraph)] = blocks.as_slice()
                && paragraph.list.is_none()
                && !(paragraph.direct.shading.is_some_and(|s| s.is_some())
                    && paragraph.direct.borders[0].is_some_and(|b| b.is_some())
                    && paragraph.direct.borders[2].is_some_and(|b| b.is_some()))
                && !(paragraph.direct.borders[3].is_some_and(|b| b.is_some())
                    && paragraph.direct.borders[0].is_none())
                && !paragraph.style.as_deref().is_some_and(|s| {
                    s.starts_with(MARKDOWN_CODE_STYLE_PREFIX)
                        || markdown_quote_style(Some(s)).is_some()
                        || s.starts_with("Heading")
                        || s.starts_with("heading ")
                })
                && !paragraph.runs.iter().any(|run| matches!(run.kind, FlowRunKind::LineBreak | FlowRunKind::Math { display: true, .. }))
            {
                let text = serialize_runs_with_notes(&paragraph.runs, media, &comments_by_id, Some(doc));
                if !text.contains('\n') {
                    out.push_str(&format!("[^{label}]: {}\n", text.trim()));
                    record(MarkdownSource::Note { note, endnote }, start, out.len());
                    continue;
                }
            }

            out.push_str(&format!("[^{label}]:\n"));
            let mut body = String::new();
            for (index, block) in blocks.iter().enumerate() {
                serialize_block(block, doc, media, &comments_by_id, &mut body, source_diagnostics);
                finish_markdown_quote(block, blocks.get(index + 1), &mut body);
            }
            for line in body.trim_end().lines() {
                if !line.is_empty() {
                    out.push_str("    ");
                    out.push_str(line);
                }
                out.push('\n');
            }
            record(MarkdownSource::Note { note, endnote }, start, out.len());
        }
    }

    let trimmed = out.trim_end();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}\n")
    }
}

fn source_sha256(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(data))
}

/// Create a versioned AI export tied to the exact input snapshot.
pub fn export_ai_source(data: &[u8]) -> Result<serde_json::Value, Error> {
    let presentation = if is_presentation_markdown(data) {
        open_markdown_presentation(data.to_vec())?.presentation
    } else {
        crate::read(data)?
    };
    let mut result = if presentation.workbook.is_some() {
        export_ai_workbook(&presentation)?
    } else if presentation.flow.is_some() {
        export_ai_document(&presentation)?
    } else {
        export_ai_presentation(&presentation)?
    };
    result["sourceSha256"] = serde_json::json!(source_sha256(data));
    Ok(result)
}

/// Export presentation structure, Markdown, and automatic layout quality
/// diagnostics (`font_shrunk`, `dense_table`, `high_text_density`) for AI loops.
pub fn export_ai_presentation(presentation: &Presentation) -> Result<serde_json::Value, Error> {
    use serde_json::json;

    let markdown = export_presentation_markdown(presentation);
    let mut slides = Vec::with_capacity(presentation.slides.len());
    let mut diagnostics = Vec::new();
    for (idx, slide) in presentation.slides.iter().enumerate() {
        let title = slide
            .shapes
            .first()
            .and_then(|sh| sh.text_body())
            .map(|b| b.text().trim().to_string())
            .filter(|s| !s.is_empty());
        slides.push(json!({
            "index": idx,
            "title": title,
            "shapeCount": slide.shapes.len(),
            "animationCount": slide.animations.len(),
            "hasNotes": !slide.notes.trim().is_empty(),
        }));
        for diag in slide_layout::diagnose_slide_layout_with_size(slide, idx, presentation.slide_size) {
            diagnostics.push(json!({
                "code": diag.kind,
                "slideIndex": diag.slide_index,
                "message": diag.message,
            }));
        }
    }
    Ok(json!({
        "version": 1,
        "kind": "presentation",
        "slideCount": presentation.slides.len(),
        "slideSize": [presentation.slide_size.width, presentation.slide_size.height],
        "markdown": markdown,
        "slides": slides,
        "diagnostics": diagnostics,
    }))
}

/// Run geometric (`out_of_bounds`, `shape_overlap`, `text_overflow`) and
/// readability (`font_shrunk`, `dense_table`, `high_text_density`) diagnostics
/// on a presentation (or a single 0-based `slide_filter` slide).
pub fn diagnose_presentation_layout(
    presentation: &Presentation,
    slide_filter: Option<usize>,
) -> serde_json::Value {
    use serde_json::json;

    let mut diagnostics = Vec::new();
    let mut suggestions = Vec::new();
    for (idx, slide) in presentation.slides.iter().enumerate() {
        if slide_filter.is_some_and(|want| want != idx) {
            continue;
        }
        let slide_diags =
            slide_layout::diagnose_slide_layout_with_size(slide, idx, presentation.slide_size);
        suggestions.extend(tech_slides::remediation_suggestions_for_slide(
            slide,
            idx,
            &slide_diags,
        ));
        for diag in slide_diags {
            diagnostics.push(json!({
                "code": diag.kind,
                "slide": diag.slide_index + 1,
                "slideIndex": diag.slide_index,
                "message": diag.message,
            }));
        }
    }
    json!({
        "slideCount": presentation.slides.len(),
        "slideSize": [presentation.slide_size.width, presentation.slide_size.height],
        "issueCount": diagnostics.len(),
        "healthy": diagnostics.is_empty(),
        "diagnostics": diagnostics,
        "suggestions": suggestions,
    })
}

/// Resolve an AI citation against a fresh export of the exact original input.
pub fn locate_ai_source(data: &[u8], query: &serde_json::Value) -> Result<serde_json::Value, Error> {
    if query["version"].as_u64() != Some(1) {
        return Err(Error::new("AI citation version must be 1"));
    }
    let expected = query["sourceSha256"].as_str().ok_or_else(|| Error::new("AI citation requires sourceSha256"))?;
    if source_sha256(data) != expected {
        return Err(Error::new("Source SHA-256 differs from the AI citation"));
    }
    let export = export_ai_source(data)?;
    locate_ai_export(&export, query)
}

fn locate_ai_export(export: &serde_json::Value, query: &serde_json::Value) -> Result<serde_json::Value, Error> {
    use serde_json::json;

    if query["version"].as_u64() != Some(1) {
        return Err(Error::new("AI citation version must be 1"));
    }
    let expected = query["sourceSha256"].as_str().ok_or_else(|| Error::new("AI citation requires sourceSha256"))?;
    if export["sourceSha256"] != expected {
        return Err(Error::new("Source SHA-256 differs from the AI citation"));
    }
    let (start, end) = ai_byte_range(&query["markdownBytes"]).ok_or_else(|| Error::new("AI citation requires a nonempty markdownBytes range"))?;
    let quote = query["quote"].as_str().ok_or_else(|| Error::new("AI citation requires the exact Markdown quote"))?;
    let markdown = export["markdown"].as_str().ok_or_else(|| Error::new("AI export has no Markdown"))?;
    if markdown.get(start..end) != Some(quote) {
        return Err(Error::new("Markdown range and quote do not match the regenerated export"));
    }
    let matches: Vec<_> = ["blocks", "articles", "cells"].into_iter()
        .filter_map(|key| export[key].as_array())
        .flatten()
        .filter(|entry| ai_byte_range(&entry["markdownBytes"])
            .is_some_and(|(left, right)| start < right && left < end))
        .collect();
    let mut result = json!({
        "version": 1,
        "kind": export["kind"],
        "sourceSha256": expected,
        "markdownBytes": [start, end],
        "quote": quote,
        "matches": matches,
    });
    if let Some(cells) = export["tableCells"].as_array() {
        let cell_matches: Vec<_> = cells.iter()
            .filter(|entry| ai_byte_range(&entry["markdownBytes"])
                .is_some_and(|(left, right)| start < right && left < end))
            .collect();
        result["tableCellMatches"] = json!(cell_matches);
    }
    Ok(result)
}

/// Locate the paragraph to reveal for a verified desktop citation.
pub fn locate_ai_paragraph(data: &[u8], query: &serde_json::Value) -> Result<u32, Error> {
    let citation = locate_ai_source(data, query)?;
    let matches = citation["matches"].as_array().map(Vec::as_slice).unwrap_or_default();
    let paragraph_id = match matches {
        [entry] if entry["source"]["part"] == "body" && entry["source"]["kind"] == "paragraph" => {
            &entry["source"]["modelId"]
        }
        [entry] if entry["source"]["part"] == "body" && entry["source"]["kind"] == "table" => {
            let cells = citation["tableCellMatches"].as_array().map(Vec::as_slice).unwrap_or_default();
            let [cell] = cells else {
                return Err(Error::new("The AI citation must identify one table cell"));
            };
            let ranges = ai_byte_range(&citation["markdownBytes"]).zip(ai_byte_range(&cell["markdownBytes"]));
            if !ranges.is_some_and(|((start, end), (left, right))| left <= start && end <= right) {
                return Err(Error::new("The AI citation extends outside the table cell"));
            }
            &cell["source"]["paragraphModelId"]
        }
        _ => return Err(Error::new("The AI citation must identify one body paragraph or table cell")),
    };
    paragraph_id.as_u64().and_then(|id| u32::try_from(id).ok())
        .ok_or_else(|| Error::new("The AI citation has no paragraph ID"))
}

fn ai_body_paragraph_entry(citation: &serde_json::Value) -> Result<&serde_json::Value, Error> {
    let matches = citation["matches"].as_array().map(Vec::as_slice).unwrap_or_default();
    let [entry] = matches else {
        return Err(Error::new("The AI citation must identify one body paragraph"));
    };
    let source = &entry["source"];
    if source["part"] != "body" || source["kind"] != "paragraph" {
        return Err(Error::new("The AI citation does not point to a body paragraph"));
    }
    Ok(entry)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum AiEditTarget {
    Paragraph(usize),
    TableCell { table: usize, row: usize, cell: usize },
}

struct PreparedAiEdit {
    target: AiEditTarget,
    run_index: usize,
    range: std::ops::Range<usize>,
    paragraph_start: usize,
    replacement: String,
    preview: serde_json::Value,
}

fn ai_edit_preview_digest(proposal: &serde_json::Value, edits: &[PreparedAiEdit]) -> String {
    let entries: Vec<_> = edits.iter().map(|edit| {
        let preview = &edit.preview;
        let source = &preview["source"];
        serde_json::json!([
            source["kind"], source["index"], source["modelId"],
            preview["operation"], preview["markdownBytes"], preview["quote"],
            preview["affectedParagraphBytes"], preview["before"], preview["replacement"],
        ])
    }).collect();
    let snapshot = serde_json::json!([
        "ibisOffice DOCX edit preview v1",
        proposal["sourceSha256"],
        entries,
    ]);
    source_sha256(snapshot.to_string().as_bytes())
}

/// Validate a single edit or a batch and return before/after text.
pub fn preview_ai_edit(data: &[u8], proposal: &serde_json::Value) -> Result<serde_json::Value, Error> {
    let (_, mut edits) = prepare_ai_edits(data, proposal)?;
    let digest = ai_edit_preview_digest(proposal, &edits);
    if proposal.get("edits").is_none() {
        let mut preview = edits.remove(0).preview;
        preview["previewSha256"] = digest.into();
        return Ok(preview);
    }
    let mut target_indices = HashMap::new();
    let mut target_edits: Vec<Vec<(usize, &PreparedAiEdit)>> = Vec::new();
    for (index, edit) in edits.iter().enumerate() {
        let target_index = *target_indices.entry(edit.target).or_insert_with(|| {
            target_edits.push(Vec::new());
            target_edits.len() - 1
        });
        target_edits[target_index].push((index, edit));
    }
    let targets: Vec<_> = target_edits.into_iter().map(|mut group| {
        let preview = &group[0].1.preview;
        let before = preview["before"].as_str().unwrap();
        let mut after = before.to_owned();
        let edit_indices: Vec<_> = group.iter().map(|(index, _)| index + 1).collect();
        group.sort_unstable_by_key(|(_, edit)| std::cmp::Reverse(edit.paragraph_start));
        for (_, edit) in group {
            let end = edit.paragraph_start + edit.range.len();
            after.replace_range(edit.paragraph_start..end, &edit.replacement);
        }
        serde_json::json!({
            "source": preview["source"],
            "before": before,
            "after": after,
            "editIndices": edit_indices,
        })
    }).collect();
    Ok(serde_json::json!({
        "version": 1,
        "sourceSha256": proposal["sourceSha256"],
        "previewSha256": digest,
        "edits": edits.into_iter().map(|edit| edit.preview).collect::<Vec<_>>(),
        "targets": targets,
    }))
}

/// Validate every edit against the original snapshot and write one DOCX.
pub fn apply_ai_edit(data: &[u8], proposal: &serde_json::Value) -> Result<Vec<u8>, Error> {
    let (bytes, _) = apply_ai_edit_inner(data, proposal, false)?;
    Ok(bytes)
}

/// Apply an edit and describe the generated bytes. The caller publishes the
/// receipt only after it has successfully saved those bytes.
pub fn apply_ai_edit_with_receipt(
    data: &[u8],
    proposal: &serde_json::Value,
) -> Result<(Vec<u8>, serde_json::Value), Error> {
    let (bytes, receipt) = apply_ai_edit_inner(data, proposal, true)?;
    Ok((bytes, receipt.unwrap()))
}

fn apply_ai_edit_inner(
    data: &[u8],
    proposal: &serde_json::Value,
    receipt: bool,
) -> Result<(Vec<u8>, Option<serde_json::Value>), Error> {
    let (mut opened, mut edits) = prepare_ai_edits(data, proposal)?;
    let expected = proposal.get("previewSha256");
    let digest = (receipt || expected.is_some()).then(|| ai_edit_preview_digest(proposal, &edits));
    if let Some(expected) = expected
        && expected.as_str() != digest.as_deref()
    {
        return Err(Error::new("AI edit differs from the checked preview SHA-256"));
    }
    // Each range refers to the original run. Changes to its right do not
    // shift the offsets of changes to its left.
    let edit_count = edits.len();
    edits.sort_unstable_by_key(|edit| std::cmp::Reverse(edit.range.start));
    let doc = std::sync::Arc::make_mut(opened.presentation.flow.as_mut().unwrap());
    for PreparedAiEdit { target, run_index, range, replacement, .. } in edits {
        let block = match target {
            AiEditTarget::Paragraph(index) => &mut doc.body[index],
            AiEditTarget::TableCell { table, row, cell } => {
                let Block::Table(table) = &mut doc.body[table] else { unreachable!() };
                &mut table.rows[row].cells[cell].blocks[0]
            }
        };
        let Block::Paragraph(paragraph) = block else { unreachable!() };
        let FlowRunKind::Text(text) = &mut paragraph.runs[run_index].kind else { unreachable!() };
        text.replace_range(range, &replacement);
    }
    let bytes = opened.source.save(&opened.presentation, SaveOptions::default())?;
    let report = receipt.then(|| serde_json::json!({
        "version": 1,
        "sourceSha256": proposal["sourceSha256"],
        "previewSha256": digest,
        "previewVerified": expected.is_some(),
        "outputSha256": source_sha256(&bytes),
        "editCount": edit_count,
    }));
    Ok((bytes, report))
}

fn prepare_ai_edits(data: &[u8], proposal: &serde_json::Value) -> Result<(Opened, Vec<PreparedAiEdit>), Error> {
    let batch = proposal.get("edits");
    let proposals = match batch {
        Some(edits) => edits.as_array().filter(|edits| !edits.is_empty())
            .map(Vec::as_slice).ok_or_else(|| Error::new("AI edit batch requires a nonempty edits array"))?,
        None => std::slice::from_ref(proposal),
    };
    if proposal["version"].as_u64() != Some(1) || proposal["sourceSha256"] != source_sha256(data) {
        return Err(Error::new("AI edit requires version 1 and the original source SHA-256"));
    }
    let export = export_ai_source(data)?;
    let opened = crate::open(data.to_vec())?;
    if opened.source.signature_presence().map_err(|error| Error::new(error.to_string()))? {
        return Err(Error::new("AI editing does not support signed documents"));
    }
    let doc = opened.presentation.flow.as_ref().ok_or_else(|| Error::new("AI editing requires a DOCX document"))?;
    if doc.protection != ibis_doc_model::flow::DocumentProtection::None || doc.formatting_protection || doc.track_changes {
        return Err(Error::new("AI editing does not support protected documents or active change tracking"));
    }

    let mut ranges: HashMap<_, BTreeMap<usize, usize>> = HashMap::new();
    let mut edits = Vec::with_capacity(proposals.len());
    for (index, edit) in proposals.iter().enumerate() {
        let prepared = if batch.is_some() {
            let mut edit = edit.clone();
            let entry = edit.as_object_mut().ok_or_else(|| Error::new(format!("Edit {} must be an object", index + 1)))?;
            if entry.contains_key("previewSha256") {
                return Err(Error::new("previewSha256 belongs on the batch, not on an individual edit"));
            }
            for key in ["version", "sourceSha256"] {
                if entry.get(key).is_some_and(|value| value != &proposal[key]) {
                    return Err(Error::new(format!("Edit {} conflicts with the batch {key}", index + 1)));
                }
                entry.insert(key.into(), proposal[key].clone());
            }
            prepare_ai_edit(&opened, doc, &export, &edit)
                .map_err(|error| Error::new(format!("Edit {}: {error}", index + 1)))?
        } else {
            prepare_ai_edit(&opened, doc, &export, edit)?
        };
        let ranges = ranges.entry(prepared.target).or_default();
        let start = prepared.paragraph_start;
        let end = start + prepared.range.len();
        let overlaps_previous = ranges.range(..start).next_back().is_some_and(|(_, &right)| {
            right > start || (start == end && right == start)
        });
        let overlaps_next = ranges.range(start..=end).next().is_some_and(|(&left, &right)| {
            left < end || left == right || start == end
        });
        if overlaps_previous || overlaps_next {
            return Err(Error::new(format!("Edit {} overlaps or shares an insertion boundary with an earlier edit", index + 1)));
        }
        ranges.insert(start, end);
        edits.push(prepared);
    }
    Ok((opened, edits))
}

fn prepare_ai_edit(
    opened: &Opened,
    doc: &FlowDocument,
    export: &serde_json::Value,
    proposal: &serde_json::Value,
) -> Result<PreparedAiEdit, Error> {
    use serde_json::json;

    let citation = locate_ai_export(export, proposal)?;
    let cell_edit = match proposal.get("target") {
        None => false,
        Some(target) if target == "tableCell" => true,
        Some(_) => return Err(Error::new("Unsupported AI edit target")),
    };
    let entry = if cell_edit {
        let cells = citation["tableCellMatches"].as_array().map(Vec::as_slice).unwrap_or_default();
        let [entry] = cells else {
            return Err(Error::new("AI cell editing requires exactly one cited table cell"));
        };
        if proposal.get("paragraphBytes").is_none() && entry["markdownBytes"] != citation["markdownBytes"] {
            return Err(Error::new("AI cell editing requires the entire cell Markdown range"));
        }
        entry
    } else {
        ai_body_paragraph_entry(&citation)?
    };
    let before = proposal["before"].as_str().ok_or_else(|| Error::new("AI edit requires the original paragraph text in before"))?;
    let replacement = proposal["replacement"].as_str()
        .filter(|text| !text.chars().any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}')))
        .ok_or_else(|| Error::new("AI replacement must be a single-line string"))?;
    if replacement.is_empty() && proposal.get("paragraphBytes").is_none() {
        return Err(Error::new("AI deletion requires an explicit paragraphBytes range"));
    }
    let insert_before = match proposal.get("insert") {
        None => None,
        Some(value) => match value.as_str() {
            Some("before") => Some(true),
            Some("after") => Some(false),
            _ => return Err(Error::new("AI insert must be before or after")),
        },
    };
    if insert_before.is_some() && (proposal.get("paragraphBytes").is_none() || replacement.is_empty()) {
        return Err(Error::new("AI insertion requires an explicit paragraphBytes range and nonempty text"));
    }
    let source = &entry["source"];
    let index = source["index"].as_u64().and_then(|index| usize::try_from(index).ok())
        .ok_or_else(|| Error::new("The AI citation has no body block index"))?;
    let (target, paragraph) = match doc.body.get(index) {
        Some(Block::Paragraph(paragraph)) if !cell_edit && source["modelId"] == paragraph.id => {
            (AiEditTarget::Paragraph(index), paragraph)
        }
        Some(Block::Table(table)) if cell_edit && source["tableModelId"] == table.id => {
            let row = source["row"].as_u64().and_then(|row| row.checked_sub(1))
                .and_then(|row| usize::try_from(row).ok())
                .ok_or_else(|| Error::new("The AI citation has no row index"))?;
            let (cell_index, cell) = table.rows.get(row).and_then(|row| {
                row.cells.iter().enumerate().find(|(_, cell)| source["modelId"] == cell.id)
            }).ok_or_else(|| Error::new("AI edit cell was not found in the original document"))?;
            let [Block::Paragraph(paragraph)] = cell.blocks.as_slice() else {
                return Err(Error::new("AI cell editing requires one paragraph in the cell"));
            };
            if cell.span != 1 || cell.merge != VerticalMerge::None {
                return Err(Error::new("AI cell editing requires an unmerged cell"));
            }
            (AiEditTarget::TableCell { table: index, row, cell: cell_index }, paragraph)
        }
        _ => return Err(Error::new("AI edit target was not found in the original document")),
    };
    if paragraph.runs.iter().any(|run| run.link.is_some() || run.control.is_some() || run.revision.is_some())
        || paragraph.mark_revision.is_some() || !paragraph.bookmarks.is_empty()
        || !paragraph.bookmark_ends.is_empty() || paragraph.field_start.is_some()
        || paragraph.field_end || paragraph.subdoc.is_some()
    {
        return Err(Error::new("AI editing does not support this paragraph's annotations"));
    }
    let mut plain = String::new();
    let mut runs = Vec::with_capacity(paragraph.runs.len());
    for run in &paragraph.runs {
        let FlowRunKind::Text(text) = &run.kind else {
            return Err(Error::new("AI editing requires a paragraph containing only text runs"));
        };
        runs.push((plain.len(), text.as_str()));
        plain.push_str(text);
    }
    if plain != before {
        return Err(Error::new("Original paragraph text does not match before"));
    }
    let (run_index, range, paragraph_start, after) = if let Some(range) = proposal.get("paragraphBytes") {
        let (start, end) = ai_byte_range(range)
            .ok_or_else(|| Error::new("AI edit requires a nonempty paragraphBytes range"))?;
        let quote = citation["quote"].as_str().unwrap();
        let selected = before.get(start..end)
            .ok_or_else(|| Error::new("paragraphBytes must be within the original UTF-8 text"))?;
        let matches_quote = if cell_edit {
            escape_table_paragraph(selected.to_owned()) == quote
        } else {
            selected == quote
        };
        if !matches_quote {
            return Err(Error::new("paragraphBytes does not identify the exact cited text"));
        }
        let (run_index, &(run_start, text)) = runs.iter().enumerate()
            .find(|(_, (offset, text))| *offset <= start && end <= *offset + text.len())
            .ok_or_else(|| Error::new("AI replacement must stay within one text run"))?;
        let local = start - run_start..end - run_start;

        // Compare the actual Markdown positions by substituting a marker in a
        // temporary paragraph. This disambiguates repeated text and rejects
        // citations of generated markup, even when it matches literal text.
        let media = &opened.presentation.media;
        let comments = HashMap::new();
        let render = |paragraph: &FlowParagraph| {
            if cell_edit {
                return serialize_table_paragraph(paragraph, media, &comments, false);
            }
            let mut out = String::new();
            serialize_paragraph(paragraph, doc, media, &comments, &mut out, false, &mut Vec::new(), None);
            out
        };
        let original = render(paragraph);
        let mut marker = String::from("IbisAiEditMarker");
        while original.contains(&marker) {
            marker.push('X');
        }
        let mut marked = paragraph.clone();
        let mut marked_text = text.to_owned();
        marked_text.replace_range(local.clone(), &marker);
        marked.runs[run_index].kind = FlowRunKind::Text(marked_text.into());
        let rendered = render(&marked);
        let (block_start, _) = ai_byte_range(&entry["markdownBytes"]).unwrap();
        let (citation_start, citation_end) = ai_byte_range(&citation["markdownBytes"]).unwrap();
        let expected = citation_start.checked_sub(block_start).zip(citation_end.checked_sub(block_start))
            .and_then(|(left, right)| {
                (original.get(left..right) == Some(quote))
                    .then(|| format!("{}{}{}", &original[..left], marker, &original[right..]))
            });
        if expected.as_deref() != Some(&rendered) {
            return Err(Error::new("paragraphBytes and markdownBytes point to different text"));
        }

        let paragraph_range = match insert_before {
            Some(true) => start..start,
            Some(false) => end..end,
            None => start..end,
        };
        let local = paragraph_range.start - run_start..paragraph_range.end - run_start;
        let paragraph_start = paragraph_range.start;
        let mut after = plain;
        after.replace_range(paragraph_range, replacement);
        (run_index, local, paragraph_start, after)
    } else {
        if runs.len() != 1 {
            return Err(Error::new("Replacing a whole paragraph requires a single text run"));
        }
        (0, 0..plain.len(), 0, replacement.to_owned())
    };
    if before == after {
        return Err(Error::new("AI replacement does not change the paragraph"));
    }
    let operation = if insert_before.is_some() {
        "insert"
    } else if replacement.is_empty() {
        "delete"
    } else {
        "replace"
    };
    let preview = json!({
        "version": 1,
        "sourceSha256": proposal["sourceSha256"],
        "source": source,
        "operation": operation,
        "markdownBytes": citation["markdownBytes"],
        "quote": citation["quote"],
        "affectedParagraphBytes": [paragraph_start, paragraph_start + range.len()],
        "replacement": replacement,
        "before": before,
        "after": after,
    });
    Ok(PreparedAiEdit { target, run_index, range, paragraph_start, replacement: replacement.to_owned(), preview })
}

fn ai_byte_range(value: &serde_json::Value) -> Option<(usize, usize)> {
    let [left, right] = value.as_array()?.as_slice() else { return None };
    let left = usize::try_from(left.as_u64()?).ok()?;
    let right = usize::try_from(right.as_u64()?).ok()?;
    (left < right).then_some((left, right))
}

/// Known workbook omissions from Markdown export. Reports locations without cell contents.
pub fn workbook_markdown_omissions(p: &Presentation, options: WorkbookMarkdownOptions) -> Vec<serde_json::Value> {
    use ibis_doc_model::SheetState;
    use serde_json::json;

    let mut diagnostics = Vec::new();
    let Some(book) = &p.workbook else {
        return diagnostics;
    };
    let omitted_names = book.names.iter().filter(|name| {
        !options.include_defined_names || name.sheet.is_some_and(|index| {
            book.sheets.get(index).and_then(|sheet| workbook_markdown_sheet(p, sheet, options.include_hidden_sheets)).is_none()
        })
    }).count();
    if omitted_names > 0 {
        diagnostics.push(json!({"code": "defined_names_omitted", "count": omitted_names}));
    }
    for sheet_ref in &book.sheets {
        let name = &sheet_ref.name;
        if sheet_ref.other {
            diagnostics.push(json!({"code": "non_worksheet_omitted", "source": {"sheet": name}}));
            continue;
        }
        let Some(sheet) = workbook_markdown_sheet(p, sheet_ref, options.include_hidden_sheets) else {
            if sheet_ref.state != SheetState::Visible {
                diagnostics.push(json!({"code": "hidden_sheet_omitted", "source": {"sheet": name}}));
            }
            continue;
        };

        if !options.include_hidden_axes {
            let (rows, columns) = workbook_hidden_axis_ranges(sheet);
            for (code, ranges) in [("hidden_rows_omitted", rows), ("hidden_columns_omitted", columns)] {
                if !ranges.is_empty() {
                    diagnostics.push(json!({"code": code, "source": {"sheet": name, "ranges": ranges}}));
                }
            }
        }

        if !options.include_validations && !sheet.validations.is_empty() {
            let ranges: Vec<_> = sheet.validations.iter().flat_map(|rule| &rule.ranges)
                .map(validation_range_label).collect();
            diagnostics.push(json!({
                "code": "data_validation_omitted",
                "source": {"sheet": name, "ranges": ranges},
            }));
        }
    }
    diagnostics
}

fn workbook_hidden_axis_ranges(sheet: &ibis_doc_model::Sheet) -> (Vec<String>, Vec<String>) {
    (
        hidden_axis_ranges(&sheet.hidden_rows, &sheet.rows, |row| (row + 1).to_string()),
        hidden_axis_ranges(&sheet.hidden_columns, &sheet.columns, crate::xls_formula::column_letters),
    )
}

fn hidden_axis_ranges(
    hidden: &std::collections::BTreeMap<u32, ibis_doc_model::Emu>,
    sizes: &[ibis_doc_model::Emu],
    label: impl Fn(u32) -> String,
) -> Vec<String> {
    let zero_sizes = sizes.iter().enumerate()
        .filter(|&(_, size)| *size == 0)
        .map(|(index, _)| index as u32);
    let mut indices: Vec<_> = hidden.keys().copied().chain(zero_sizes).collect();
    indices.sort_unstable();
    indices.dedup();

    let mut ranges = Vec::new();
    for run in indices.chunk_by(|left, right| *right - *left == 1) {
        let first = run[0];
        let last = run[run.len() - 1];
        ranges.push(format!("{}:{}", label(first), label(last)));
    }
    ranges
}

/// Markdown and original sheet coordinates, with display text and stored values kept separate.
pub fn export_ai_workbook(p: &Presentation) -> Result<serde_json::Value, Error> {
    use ibis_doc_model::CellValue;
    use serde_json::json;

    let mut cells = Vec::new();
    let markdown = export_workbook_markdown_with_positions(p, WorkbookMarkdownOptions::default(), |sheet, row, column, cell, start, end| {
        let (kind, value) = match cell.map(|cell| &cell.value) {
            None | Some(CellValue::Empty) => ("empty", json!(null)),
            Some(CellValue::Number(number)) if number.is_finite() => ("number", json!(number)),
            Some(CellValue::Number(number)) => ("nonfinite_number", json!(number.to_string())),
            Some(CellValue::Text(text)) => ("text", json!(text)),
            Some(CellValue::Bool(value)) => ("boolean", json!(value)),
            Some(CellValue::Error(error)) => ("error", json!(error.to_string())),
        };
        cells.push(json!({
            "source": { "sheet": sheet, "row": row + 1, "column": column + 1 },
            "markdownBytes": [start, end],
            "display": cell.map(|cell| cell.text.as_str()).unwrap_or(""),
            "valueType": kind,
            "value": value,
            "formula": cell.and_then(|cell| cell.formula.as_deref()),
        }));
    })?;
    let mut diagnostics = vec![
        json!({ "code": "visible_sheet_cells_only" }),
        json!({ "code": "first_exported_row_used_as_markdown_header" }),
    ];
    diagnostics.extend(workbook_markdown_omissions(p, WorkbookMarkdownOptions::default()));
    Ok(json!({
        "version": 1,
        "kind": "workbook",
        "markdown": markdown,
        "cells": cells,
        "diagnostics": diagnostics,
    }))
}

fn ai_table_structure(
    table: &FlowTable,
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
) -> serde_json::Value {
    use serde_json::json;

    let rows: Vec<_> = table.rows.iter().enumerate().map(|(index, row)| {
        let mut column = 1usize;
        let cells: Vec<_> = row.cells.iter().map(|cell| {
            let blocks: Vec<_> = cell.blocks.iter().map(|block| match block {
                Block::Paragraph(p) => json!({
                    "kind": "paragraph",
                    "modelId": p.id,
                    "markdown": serialize_runs(&p.runs, media, comments),
                }),
                Block::Table(table) => ai_table_structure(table, media, comments),
            }).collect();
            let merge = match cell.merge {
                VerticalMerge::None => "none",
                VerticalMerge::Start => "start",
                VerticalMerge::Continue => "continue",
            };
            let span = cell.span.max(1);
            let value = json!({
                "modelId": cell.id,
                "column": column,
                "columnSpan": span,
                "verticalMerge": merge,
                "blocks": blocks,
            });
            column = column.saturating_add(span as usize);
            value
        }).collect();
        json!({ "modelId": row.id, "row": index + 1, "header": row.header, "cells": cells })
    }).collect();
    json!({
        "kind": "table",
        "modelId": table.id,
        "columnCount": table.columns.len(),
        "rows": rows,
    })
}

fn first_paragraph_in_blocks(blocks: &[Block]) -> Option<&FlowParagraph> {
    blocks.iter().find_map(|block| match block {
        Block::Paragraph(paragraph) => Some(paragraph),
        Block::Table(table) => table.rows.iter().flat_map(|row| &row.cells)
            .find_map(|cell| first_paragraph_in_blocks(&cell.blocks)),
    })
}

/// Markdown, table structure, and snapshot-relative locations for DOCX body blocks and notes.
pub fn export_ai_document(presentation: &Presentation) -> Result<serde_json::Value, Error> {
    use serde_json::json;

    let doc = presentation.flow.as_ref().ok_or_else(|| Error::new("AI document export requires a word-processing document"))?;
    let mut blocks = Vec::new();
    let mut diagnostics = Vec::new();
    let mut table_cells = Vec::new();
    let markdown = export_markdown_with_positions(doc, &presentation.media, &mut Vec::new(), |source, start, end| {
        if let MarkdownSource::TableCell { index, table, row, column, cell } = source {
            table_cells.push(json!({
                "source": {
                    "part": "body", "kind": "tableCell", "index": index, "tableModelId": table.id,
                    "modelId": cell.id, "row": row, "column": column,
                    "paragraphModelId": first_paragraph_in_blocks(&cell.blocks).map(|p| p.id),
                },
                "markdownBytes": [start, end],
            }));
            return;
        }
        let locator = match source {
            MarkdownSource::Body(index, Block::Paragraph(p)) =>
                json!({ "part": "body", "kind": "paragraph", "index": index, "modelId": p.id }),
            MarkdownSource::Body(index, Block::Table(t)) =>
                json!({ "part": "body", "kind": "table", "index": index, "modelId": t.id }),
            MarkdownSource::Note { note, endnote: false } =>
                json!({ "part": "footnotes", "kind": "footnote", "id": note.id }),
            MarkdownSource::Note { note, endnote: true } =>
                json!({ "part": "endnotes", "kind": "endnote", "id": note.id }),
            MarkdownSource::TableCell { .. } => unreachable!(),
        };
        blocks.push((locator.clone(), start, end));
        let mut warn = |code| diagnostics.push(json!({ "code": code, "source": locator }));
        match source {
            MarkdownSource::TableCell { .. } => unreachable!(),
            MarkdownSource::Body(_, Block::Table(table)) => {
                let columns = markdown_table_columns(table);
                if table.rows.iter().any(|row| {
                    row.cells.iter().map(|cell| cell.span.max(1) as usize).sum::<usize>() > columns
                }) {
                    warn("table_merge_not_preserved");
                }
            }
            MarkdownSource::Body(_, Block::Paragraph(p)) => {
                if p.runs.iter().any(|run| match &run.kind {
                    FlowRunKind::Shape(shape) => match &shape.kind {
                        ShapeKind::Picture(picture) => !presentation.media(picture.media).is_some_and(|m| m.format.is_image()),
                        ShapeKind::Chart(_) => p.runs.len() != 1,
                        _ => true,
                    },
                    _ => false,
                }) {
                    warn("drawing_shape_omitted");
                }
            }
            MarkdownSource::Note { note, endnote } => {
                if note.blocks.iter().any(|block| matches!(block, Block::Table(_))) {
                    warn(if endnote { "endnote_table_omitted" } else { "footnote_table_omitted" });
                }
            }
        }
    });
    // The Markdown exporter trims the document's final blank lines.
    let blocks: Vec<_> = blocks.into_iter().map(|(source, start, end)| {
        json!({ "source": source, "markdownBytes": [start.min(markdown.len()), end.min(markdown.len())] })
    }).collect();
    let comments = doc.comments.iter().map(|comment| (comment.id, comment)).collect();
    let tables: Vec<_> = doc.body.iter().enumerate().filter_map(|(index, block)| {
        let Block::Table(table) = block else { return None };
        Some(json!({
            "source": { "part": "body", "kind": "table", "index": index, "modelId": table.id },
            "structure": ai_table_structure(table, &presentation.media, &comments),
        }))
    }).collect();
    Ok(json!({
        "version": 1,
        "kind": "document",
        "markdown": markdown,
        "blocks": blocks,
        "tables": tables,
        "tableCells": table_cells,
        "diagnostics": diagnostics,
    }))
}

fn document_has_form_fields(doc: &FlowDocument) -> bool {
    ibis_doc_model::flow_command::all_paragraphs(doc).iter()
        .any(|paragraph| paragraph.runs.iter().any(|run| form_field_id(run).is_some()))
}

fn serialize_frontmatter(doc: &FlowDocument, diagnostics: &mut Vec<SourceDiagnostic>) -> String {
    let mut lines = Vec::new();
    if doc.even_and_odd {
        lines.push("even_and_odd_headers: true".to_owned());
    }
    let props: &DocProperties = &doc.properties;
    if let Some(profile) = roundtrip::saved_profile(props) {
        if let Some((source, editable)) = roundtrip::decode_okf_source(profile) {
            let extra = crate::ai_disclosure::missing_frontmatter(&source, props);
            let mut output = if editable { okf_metadata::update(source, props, diagnostics) } else { source };
            if !extra.is_empty() {
                if !output.ends_with('\n') {
                    output.push('\n');
                }
                output.push_str(&extra);
            }
            return output;
        }
        if is_law_profile(profile) {
            lines.extend(profile.lines().map(str::to_owned));
        }
    }
    if let Some(title) = props.title.as_deref().filter(|s| !s.is_empty()) {
        lines.push(format!("title: {}", quote_yaml_if_needed(title)));
    }
    if let Some(subject) = props.subject.as_deref().filter(|s| !s.is_empty()) {
        lines.push(format!("subtitle: {}", quote_yaml_if_needed(subject)));
    }
    if let Some(creator) = props.creator.as_deref().filter(|s| !s.is_empty()) {
        lines.push(format!("author: {}", quote_yaml_if_needed(creator)));
    }
    if let Some(keywords) = props.keywords.as_deref().filter(|s| !s.is_empty()) {
        lines.push(format!("keywords: {}", quote_yaml_if_needed(keywords)));
    }
    if let Some(description) = props.description.as_deref().filter(|s| !s.is_empty()) {
        lines.push(format!(
            "description: {}",
            quote_yaml_if_needed(description)
        ));
    }
    if let Some(company) = props.company.as_deref().filter(|s| !s.is_empty()) {
        lines.push(format!("company: {}", quote_yaml_if_needed(company)));
    }
    if let Some(label) = crate::sensitivity::SensitivityLabel::from_doc_properties(props) {
        if let Some(profile) = label.profile.as_deref().filter(|s| !s.is_empty()) {
            lines.push(format!(
                "classification_profile: {}",
                quote_yaml_if_needed(profile)
            ));
        }
        lines.push(format!(
            "sensitivity: {}",
            quote_yaml_if_needed(&label.display_name)
        ));
        let clean_tags: Vec<String> = label
            .tags
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .map(quote_yaml_if_needed)
            .collect();
        if !clean_tags.is_empty() {
            lines.push(format!("classification_tags: [{}]", clean_tags.join(", ")));
        }
        if let Some(scope) = label.distribution_scope.as_deref().filter(|s| !s.is_empty()) {
            lines.push(format!(
                "distribution_scope: {}",
                quote_yaml_if_needed(scope)
            ));
        }
        if let Some(purpose) = label.distribution_purpose.as_deref().filter(|s| !s.is_empty()) {
            lines.push(format!(
                "distribution_purpose: {}",
                quote_yaml_if_needed(purpose)
            ));
        }
        if let Some(notice) = label.handling_notice.as_deref().filter(|s| !s.is_empty()) {
            lines.push(format!(
                "handling_notice: {}",
                quote_yaml_if_needed(notice)
            ));
        }
        if let Some(owner) = label.owner.as_deref().filter(|s| !s.is_empty()) {
            lines.push(format!(
                "classification_owner: {}",
                quote_yaml_if_needed(owner)
            ));
        }
        if let Some(contact) = label.contact.as_deref().filter(|s| !s.is_empty()) {
            lines.push(format!(
                "classification_contact: {}",
                quote_yaml_if_needed(contact)
            ));
        }
        if let Some(until) = label.valid_until.as_deref().filter(|s| !s.is_empty()) {
            lines.push(format!(
                "valid_until: {}",
                quote_yaml_if_needed(until)
            ));
        }
    }

    if document_has_form_fields(doc) {
        lines.push(format!("page_grid: {}", doc.page.doc_grid_type.ooxml()));
        if let Some(pitch) = doc.page.line_pitch {
            lines.push(format!("page_line_pitch: {:.2}pt", pitch as f64 / 12700.0));
        }
        if let Some(space) = doc.page.char_space {
            lines.push(format!("page_char_space_4096pt: {}", (space as f64 * 4096.0 / 12700.0).round() as i64));
        }
        for (side, length) in [
            ("top", doc.page.top), ("right", doc.page.right),
            ("bottom", doc.page.bottom), ("left", doc.page.left),
        ] {
            lines.push(format!("margin_{side}: {:.2}pt", length as f64 / 12700.0));
        }
        if let Some(normal) = doc.styles.default_paragraph.as_ref().and_then(|id| doc.styles.styles.get(id)) {
            if let Some(font) = &normal.run.font {
                lines.push(format!("font: {}", quote_yaml_if_needed(font)));
            }
            if let Some(font) = &normal.run.east_asian_font {
                lines.push(format!("east_asian_font: {}", quote_yaml_if_needed(font)));
            }
            if let Some(size) = normal.run.size {
                lines.push(format!("font_size: {:.2}pt", f64::from(size) / 100.0));
            }
        }
    }

    let default_page = PageSetup::default();
    let is_landscape = doc.page.size.width > doc.page.size.height;
    let (short_side, long_side) = (
        doc.page.size.width.min(doc.page.size.height),
        doc.page.size.width.max(doc.page.size.height),
    );
    if (short_side, long_side) != (default_page.size.width, default_page.size.height) {
        if let Some(name) = paper_size_name(short_side, long_side) {
            lines.push(format!("size: {name}"));
        }
    }
    if is_landscape {
        lines.push("orientation: landscape".to_string());
    }
    if doc.page.columns.count > 1 {
        lines.push(format!("columns: {}", doc.page.columns.count));
        if doc.page.columns.separator {
            lines.push("column_separator: true".to_string());
        }
    }
    if doc.page.direction == CellDirection::TbRl {
        lines.push("direction: vertical".to_string());
    }
    if let Some(ln) = &doc.page.line_numbers {
        let mode = if ln.restart == LineNumberRestart::Continuous {
            "continuous"
        } else {
            "true"
        };
        lines.push(format!("line_numbers: {mode}"));
    }
    if let Some(preset) = doc.style_set_preset {
        let name = match preset {
            StyleSetPreset::Default => "default",
            StyleSetPreset::Casual => "casual",
            StyleSetPreset::Centered => "centered",
            StyleSetPreset::Formal => "formal",
            StyleSetPreset::Elegant => "elegant",
            StyleSetPreset::Modern => "modern",
            StyleSetPreset::Simple => "simple",
            StyleSetPreset::Minimalist => "minimalist",
        };
        lines.push(format!("style_set: {name}"));
    }
    if let Some(preset) = doc.paragraph_spacing_preset {
        let name = match preset {
            ParagraphSpacingPreset::Default => "default",
            ParagraphSpacingPreset::NoSpace => "no_space",
            ParagraphSpacingPreset::Compact => "compact",
            ParagraphSpacingPreset::Tight => "tight",
            ParagraphSpacingPreset::Open => "open",
            ParagraphSpacingPreset::Relaxed => "relaxed",
            ParagraphSpacingPreset::Double => "double",
        };
        lines.push(format!("paragraph_spacing: {name}"));
    }
    if !doc.linked[0] && !doc.header.is_empty() {
        let h_text = serialize_header_footer(&doc.header);
        if !h_text.is_empty() {
            lines.push(format!("header: {}", quote_yaml_if_needed(&h_text)));
        }
    }
    if !doc.linked[1] && !doc.footer.is_empty() {
        let f_text = serialize_header_footer(&doc.footer);
        if !f_text.is_empty() {
            lines.push(format!("footer: {}", quote_yaml_if_needed(&f_text)));
        }
    }
    if let Some(wm) = &doc.watermark {
        lines.push(format!("watermark: {}", quote_yaml_if_needed(&wm.text)));
    }
    if let Some(pc) = doc.page_color {
        lines.push(format!("page_color: \"#{:06X}\"", pc.0));
    }
    if doc.track_changes {
        lines.push("track_changes: true".to_string());
    }

    let mut output = lines.join("\n");
    if !output.is_empty() {
        output.push('\n');
    }
    if let Some(source) = roundtrip::saved_unknown_frontmatter(props) {
        output.push_str(&source);
    }
    let extra = crate::ai_disclosure::missing_frontmatter(&output, props);
    if !extra.is_empty() && !output.is_empty() && !output.ends_with('\n') {
        output.push('\n');
    }
    output.push_str(&extra);
    output
}

fn serialize_header_footer(blocks: &[Block]) -> String {
    let mut s = String::new();
    for b in blocks {
        if let Block::Paragraph(p) = b {
            if p.bookmarks.iter().any(|name| name == document_template::AI_DISCLOSURE_BOOKMARK) {
                continue;
            }
            for r in &p.runs {
                match &r.kind {
                    FlowRunKind::Text(t) => s.push_str(t),
                    FlowRunKind::Field { instruction, shown } => {
                        if r.field_locked {
                            s.push_str(shown);
                        } else if let Some(marker) = format_markdown_page_field(&ibis_doc_model::flow_command::field_words(instruction)) {
                            s.push_str(&marker);
                        }
                    }
                    FlowRunKind::PageRef { bookmark, shown } => {
                        s.push_str(&format_markdown_page_ref(bookmark, shown, r.field_locked));
                    }
                    FlowRunKind::PageNumber => s.push_str("{page}"),
                    FlowRunKind::FileName(_) => s.push_str("{filename}"),
                    _ => {}
                }
            }
        }
    }
    s
}

fn quote_yaml_if_needed(s: &str) -> String {
    if s.contains(':')
        || s.contains('#')
        || s.contains('{')
        || s.contains('}')
        || s.contains('[')
        || s.contains(']')
        || s.starts_with(' ')
        || s.ends_with(' ')
    {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        s.to_string()
    }
}

fn paper_size_name(short: Emu, long: Emu) -> Option<&'static str> {
    let near = |a: Emu, b: Emu| (a - b).abs() < 50_000;
    let mm = |v: f64| (v * EMU_PER_MM as f64).round() as Emu;
    if near(short, mm(297.0)) && near(long, mm(420.0)) {
        Some("A3")
    } else if near(short, 11_906 * 635) && near(long, 16_838 * 635) {
        Some("A4")
    } else if near(short, mm(148.0)) && near(long, mm(210.0)) {
        Some("A5")
    } else if near(short, mm(182.0)) && near(long, mm(257.0)) {
        Some("B5")
    } else if near(short, 8 * EMU_PER_INCH + EMU_PER_INCH / 2) && near(long, 11 * EMU_PER_INCH) {
        Some("Letter")
    } else if near(short, 8 * EMU_PER_INCH + EMU_PER_INCH / 2) && near(long, 14 * EMU_PER_INCH) {
        Some("Legal")
    } else {
        None
    }
}

fn block_markdown_style(block: &Block) -> Option<&str> {
    match block {
        Block::Paragraph(paragraph) => paragraph.style.as_deref(),
        Block::Table(table) => table.style.as_ref().map(|style| style.id.as_str()),
    }
}

fn is_markdown_item_quote(block: &Block) -> bool {
    let mut style = block_markdown_style(block);
    while let Some((_, base)) = markdown_quote_style(style) {
        style = base;
    }
    markdown_item_quote_style(style).is_some()
}

fn starts_tight_item_quote(block: &Block) -> bool {
    let mut style = block_markdown_style(block);
    while let Some((_, base)) = markdown_quote_style(style) {
        style = base;
    }
    matches!(markdown_item_quote_style(style), Some((_, false, false, _)))
}

fn starts_tight_list_continuation(block: &Block) -> bool {
    markdown_continuation_style(block_markdown_style(block)).is_some_and(|(_, _, _, tight)| tight == Some(true))
}

fn finish_markdown_quote(block: &Block, next: Option<&Block>, out: &mut String) {
    if markdown_continuation_style(block_markdown_style(block)).is_some_and(|(_, _, first, _)| first.is_none())
        && next.is_some_and(|next| !is_markdown_list_item(next) && !is_markdown_item_quote(next)
            && !starts_item_table(next) && markdown_continuation_style(block_markdown_style(next)).is_none())
        && !out.ends_with("\n\n")
    {
        out.push('\n');
    }
    if next.is_some() && tight_markdown_html_boundary(block_markdown_style(block), next.and_then(block_markdown_style))
        && out.ends_with("\n\n")
    {
        out.pop();
    }
    let mut current_base = block_markdown_style(block);
    let mut next_base = next.and_then(block_markdown_style);
    let mut prefix = String::new();
    let mut shared_quote = false;
    let mut item_indent = 0;
    loop {
        if let (Some((_, current_inner)), Some((true, next_inner))) =
            (markdown_quote_style(current_base), markdown_quote_style(next_base))
        {
            if shared_quote {
                prefix.push(' ');
            }
            prefix.extend(std::iter::repeat_n(' ', item_indent));
            prefix.push('>');
            shared_quote = true;
            current_base = current_inner;
            next_base = next_inner;
            item_indent = 0;
            continue;
        }
        if let (Some((current_indent, _, _, current_inner)), Some((next_indent, false, false, next_inner))) =
            (markdown_item_quote_style(current_base), markdown_item_quote_style(next_base))
            && current_indent == next_indent
        {
            item_indent = current_indent;
            current_base = Some(current_inner);
            next_base = Some(next_inner);
            continue;
        }
        break;
    }
    if shared_quote && tight_markdown_html_boundary(current_base, next_base) {
        return;
    }
    if let Some((_, _, _, blank)) = markdown_callout_title(current_base)
        && matches!(markdown_quote_style(next_base), Some((true, _)))
    {
        if blank {
            if shared_quote {
                prefix.push(' ');
            }
            prefix.extend(std::iter::repeat_n(' ', item_indent));
            prefix.push('>');
            out.push_str(&prefix);
            out.push('\n');
        }
        return;
    }
    if shared_quote && (
        (markdown_quoted_list_style(current_base).is_some()
            || markdown_continuation_style(current_base).is_some_and(|(_, _, first, _)| first.is_some()))
            && (matches!(markdown_quoted_list_style(next_base), Some((_, _, false)))
                || markdown_continuation_style(next_base).is_some_and(|(_, _, first, _)| first == Some(false)))
        || block_is_plain_list_item(block, current_base)
            && matches!(markdown_item_quote_style(next_base), Some((_, false, false, _)))
    ) {
        return;
    }
    if shared_quote || markdown_quote_style(block_markdown_style(block)).is_some()
        || markdown_callout_title(block_markdown_style(block)).is_some()
        || is_markdown_item_quote(block)
            && next.is_some_and(|next| !is_markdown_list_item(next) && !is_markdown_item_quote(next)
                && !starts_tight_list_continuation(next))
    {
        out.push_str(&prefix);
        out.push('\n');
    }
}

fn block_is_plain_list_item(block: &Block, style: Option<&str>) -> bool {
    markdown_quote_style(style).is_none()
        && markdown_item_quote_style(style).is_none()
        && is_markdown_list_item(block)
}

fn serialize_block(
    block: &Block,
    doc: &FlowDocument,
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    out: &mut String,
    source_diagnostics: &mut Vec<SourceDiagnostic>,
) {
    match block {
        Block::Paragraph(p) => serialize_paragraph(p, doc, media, comments, out, false, source_diagnostics, None),
        Block::Table(t) => serialize_table(t, media, comments, out, &mut |_, _, _, _, _| {}),
    }
}

fn serialize_paragraph(
    p: &FlowParagraph,
    doc: &FlowDocument,
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    out: &mut String,
    form_layout: bool,
    source_diagnostics: &mut Vec<SourceDiagnostic>,
    list_label: Option<&str>,
) {
    if let Some((_, base)) = markdown_quote_style(p.style.as_deref()) {
        let mut paragraph = p.clone();
        paragraph.style = base.map(str::to_owned);
        if paragraph.direct.borders[0].is_none() {
            paragraph.direct.borders[3] = None;
        }
        let mut fragment = String::new();
        serialize_paragraph(&paragraph, doc, media, comments, &mut fragment, form_layout, source_diagnostics, list_label);
        for line in fragment.trim_end_matches('\n').split('\n') {
            out.push('>');
            if !line.is_empty() {
                out.push(' ');
                out.push_str(line);
            }
            out.push('\n');
        }
        return;
    }

    if let Some((indent, starts_item, blank_before, base)) = markdown_item_quote_style(p.style.as_deref()) {
        let mut paragraph = p.clone();
        paragraph.style = Some(base.to_owned());
        let list = if starts_item { paragraph.list.take() } else { None };
        let mut fragment = String::new();
        serialize_paragraph(&paragraph, doc, media, comments, &mut fragment, form_layout, source_diagnostics, list_label);
        if blank_before && !out.is_empty() && !out.ends_with("\n\n") {
            out.push('\n');
        }
        let indentation = " ".repeat(indent);
        let first_prefix = list.map(|list| markdown_list_prefix(doc, list, list_label, None));
        for (index, line) in fragment.trim_end_matches('\n').lines().enumerate() {
            out.push_str(if index == 0 { first_prefix.as_deref().unwrap_or(&indentation) } else { &indentation });
            out.push_str(line);
            out.push('\n');
        }
        return;
    }

    if let Some((kind, fold, explicit, _)) = markdown_callout_title(p.style.as_deref()) {
        out.push_str(&format!("> [!{kind}]{fold}"));
        if explicit {
            out.push(' ');
            out.push_str(&serialize_runs(&p.runs, media, comments));
        }
        out.push('\n');
        return;
    }

    if let Some((indent, base_style, first, tight)) = markdown_continuation_style(p.style.as_deref()) {
        let mut paragraph = p.clone();
        let list = first.and_then(|_| paragraph.list.take());
        paragraph.style = base_style.map(str::to_owned);
        let mut fragment = String::new();
        serialize_paragraph(&paragraph, doc, media, comments, &mut fragment, form_layout, source_diagnostics, list_label);
        if !fragment.is_empty() {
            if tight != Some(true) && first != Some(false) && !out.is_empty() && !out.ends_with("\n\n") {
                out.push('\n');
            }
            let prefix = " ".repeat(indent);
            let marker = list.map(|list| markdown_list_prefix(doc, list, list_label, None));
            for (index, line) in fragment.trim_end_matches('\n').lines().enumerate() {
                if index == 0 && let Some(marker) = &marker {
                    out.push_str(marker);
                    out.push_str(&" ".repeat(indent.saturating_sub(marker.len())));
                } else if !line.is_empty() {
                    out.push_str(&prefix);
                }
                out.push_str(line);
                out.push('\n');
            }
            if first.is_none() && tight.is_none() {
                out.push('\n');
            }
        }
        return;
    }

    // 1. Standalone PageBreak / ColumnBreak
    if p.runs.len() == 1 {
        match &p.runs[0].kind {
            FlowRunKind::PageBreak => {
                out.push_str("\\newpage\n\n");
                return;
            }
            FlowRunKind::ColumnBreak => {
                out.push_str("\\columnbreak\n\n");
                return;
            }
            FlowRunKind::Math { math, display: true } => {
                out.push_str("$$\n");
                out.push_str(&math.to_latex());
                out.push_str("\n$$");
                if let Some(bookmark) = p.bookmarks.iter().find(|name| is_word_bookmark(name)) {
                    out.push_str(&format!(" {{#{bookmark}}}"));
                }
                out.push_str("\n\n");
                return;
            }
            FlowRunKind::Shape(shape) => {
                if let ShapeKind::Chart(chart) = &shape.kind {
                    if let Some(issue) = serialize_chart(chart, None, out) {
                        source_diagnostics.push(SourceDiagnostic {
                            extension: "mermaid",
                            location: chart.title.as_ref().map_or_else(
                                || format!("#{:?}", shape.id),
                                |title| title.text.clone(),
                            ),
                            issue,
                        });
                    }
                    return;
                }
            }
            FlowRunKind::Picture { look, .. } if look.alt_text.title == "__mermaid__" => {
                write_mermaid_fence(&look.alt_text.description, out);
                return;
            }
            FlowRunKind::Picture { look, .. }
                if look.alt_text.title == "__plantuml__"
                    || look.alt_text.title.starts_with("__plantuml__:") =>
            {
                let fence = look
                    .alt_text
                    .title
                    .strip_prefix("__plantuml__:")
                    .filter(|lang| !lang.is_empty())
                    .unwrap_or("plantuml");
                write_named_fence(fence, &look.alt_text.description, out);
                return;
            }
            FlowRunKind::Picture { look, .. } => {
                if let Some(fence) = crate::bpmn::source_fence(&look.alt_text.title) {
                    write_named_fence(fence, &look.alt_text.description, out);
                    return;
                }
                if let Some((info, source)) = browser_html::source_parts(&look.alt_text)
                    .or_else(|| design_spec::source_parts(&look.alt_text))
                    .or_else(|| sorane_mark_bridge::source_parts(&look.alt_text))
                {
                    write_named_fence(info, source, out);
                    return;
                }
            }
            _ => {}
        }
    }

    // 2. Horizontal rule (empty paragraph with bottom border only)
    if p.runs.is_empty()
        && p.direct.borders[2].is_some_and(|b| b.is_some())
        && p.direct.borders[0].is_none()
        && p.direct.borders[3].is_none()
    {
        out.push_str("---\n\n");
        return;
    }

    // 3. Fenced code block (shaded + 4 borders + Consolas font)
    if p.direct.shading.is_some_and(|s| s.is_some())
        && p.direct.borders[0].is_some_and(|b| b.is_some())
        && p.direct.borders[2].is_some_and(|b| b.is_some())
    {
        let mut code = String::new();
        for r in &p.runs {
            match &r.kind {
                FlowRunKind::Text(t) => code.push_str(t),
                FlowRunKind::LineBreak => code.push('\n'),
                FlowRunKind::Tab => code.push('\t'),
                _ => {}
            }
        }
        let style = p.style.as_deref();
        if matches!(style, Some(MARKDOWN_HTML_LIST_ITEM_STYLE | MARKDOWN_HTML_LIST_ITEM_BLANK_STYLE)) {
            if let Some(list) = p.list {
                if style == Some(MARKDOWN_HTML_LIST_ITEM_BLANK_STYLE) && !out.is_empty() && !out.ends_with("\n\n") {
                    out.push('\n');
                }
                let prefix = markdown_list_prefix(doc, list, list_label, markdown_quoted_list_style(p.style.as_deref()));
                let indent = " ".repeat(prefix.len());
                for (index, line) in code.split('\n').enumerate() {
                    out.push_str(if index == 0 { &prefix } else if !line.is_empty() { &indent } else { "" });
                    out.push_str(line);
                    out.push('\n');
                }
            } else {
                out.push_str(&code);
                out.push_str("\n\n");
            }
        } else if markdown_html_boundaries(style).is_some() || style == Some(MARKDOWN_REFERENCE_BLOCK_STYLE) {
            out.push_str(&code);
            out.push_str("\n\n");
        } else if p.style.as_deref() == Some(MARKDOWN_QUOTED_CODE_STYLE) {
            if !p.runs.is_empty() {
                code.push('\n');
            }
            let mut fenced = String::new();
            write_named_fence("", &code, &mut fenced);
            for line in fenced.strip_suffix("\n").unwrap_or(&fenced).lines() {
                if line.is_empty() {
                    out.push('>');
                } else {
                    out.push_str("> ");
                    out.push_str(line);
                }
                out.push('\n');
            }
            out.push('\n');
        } else if let Some(fence) = literal_diagram_fence(&code) {
            out.push_str(fence);
            out.push_str("\n\n");
        } else {
            if !p.runs.is_empty() {
                code.push('\n');
            }
            let language = markdown_code_language(p.style.as_deref()).unwrap_or_default();
            if ordinary_code_fence(&language) {
                write_named_fence(&language, &code, out);
            } else if let Some(first) = language.chars().next() {
                // An entity-escaped extension name was imported as ordinary code.
                let info = format!("&#{};{}", u32::from(first), &language[first.len_utf8()..]);
                write_named_fence(&info, &code, out);
            }
        }
        return;
    }

    // 4. Blockquote / Alert (left border only)
    if p.direct.borders[3].is_some_and(|b| b.is_some()) && p.direct.borders[0].is_none() {
        if let Some(first_run) = p.runs.first()
            && let FlowRunKind::Text(label) = &first_run.kind
            && matches!(
                label.as_str(),
                "NOTE" | "TIP" | "IMPORTANT" | "WARNING" | "CAUTION"
            )
            && first_run.format.bold == Some(true)
        {
            out.push_str(&format!("> [!{label}]\n"));
            let rest_runs: Vec<FlowRun> = p
                .runs
                .iter()
                .skip(1)
                .skip_while(|r| matches!(r.kind, FlowRunKind::LineBreak))
                .cloned()
                .collect();
            let body = serialize_runs_with_notes(&rest_runs, media, comments, Some(doc));
            for line in body.lines() {
                out.push_str("> ");
                out.push_str(line);
                out.push('\n');
            }
            out.push('\n');
            return;
        }
        let body = serialize_runs_with_notes(&p.runs, media, comments, Some(doc));
        for line in body.lines() {
            out.push_str("> ");
            out.push_str(line);
            out.push('\n');
        }
        out.push('\n');
        return;
    }

    let attr_suffix = format_block_attrs(p, form_layout && !p.runs.is_empty() && p.list.is_none());
    let serialize_text = || {
        if form_layout {
            serialize_form_runs(p, media, comments, true)
        } else {
            serialize_runs_with_notes(&p.runs, media, comments, Some(doc))
        }
    };

    // 5. Heading
    let heading_level = p
        .style
        .as_deref()
        .and_then(|s| {
            s.strip_prefix("Heading")
                .or_else(|| s.strip_prefix("heading "))
                .and_then(|n| n.trim().parse::<u8>().ok())
                .or_else(|| {
                    doc.styles
                        .styles
                        .get(s)
                        .and_then(|st| st.name.strip_prefix("heading "))
                        .and_then(|n| n.trim().parse::<u8>().ok())
                })
        });

    if let Some(lvl) = heading_level.filter(|&l| (1..=6).contains(&l)) {
        let hashes = "#".repeat(lvl as usize);
        let text = serialize_text();
        let closing = if attr_suffix.is_empty()
            && p.bookmarks.iter().any(|b| b == "__ibis_literal_brace__")
            && text.trim_end().ends_with('}')
        {
            format!(" {hashes}")
        } else {
            String::new()
        };
        out.push_str(&format!("{hashes} {text}{closing}{attr_suffix}\n\n"));
        return;
    }

    if (p.style.as_deref() == Some(MARKDOWN_LIST_BLANK_STYLE)
        || matches!(markdown_quoted_list_style(p.style.as_deref()), Some((_, _, true))))
        && (p.list.is_some() || p.runs.first().is_some_and(|run| matches!(run.kind, FlowRunKind::CheckBox { .. })))
        && !out.is_empty() && !out.ends_with("\n\n")
    {
        out.push('\n');
    }

    // 6. Task list item (`FlowRunKind::CheckBox` at start of paragraph)
    if let Some(FlowRun {
        kind: FlowRunKind::CheckBox { checked, .. },
        ..
    }) = p.runs.first()
    {
        let level = p.list.map(|l| l.level as usize).unwrap_or_else(|| {
            p.direct
                .left
                .map(|left| (left / (18 * EMU_PER_PT)).max(0) as usize)
                .unwrap_or(0)
        });
        let indent = " ".repeat(
            markdown_quoted_list_style(p.style.as_deref())
                .map_or(level * 2, |(indent, _, _)| indent),
        );
        let rest_runs: Vec<FlowRun> = p.runs[1..].to_vec();
        let text = serialize_runs_with_notes(&rest_runs, media, comments, Some(doc));
        let text = text.strip_prefix(' ').unwrap_or(&text);
        let mark = if *checked { "[x]" } else { "[ ]" };
        out.push_str(&format!("{indent}- {mark} {text}{attr_suffix}\n"));
        return;
    }

    // 7. Bullet or Ordered list item
    if let Some(list) = p.list {
        let prefix = markdown_list_prefix(doc, list, list_label, markdown_quoted_list_style(p.style.as_deref()));
        let text = serialize_text();
        out.push_str(&format!("{prefix}{text}{attr_suffix}\n"));
        return;
    }

    // 8. Normal paragraph
    let text = serialize_text();
    if !text.is_empty() || !attr_suffix.is_empty() {
        out.push_str(&format!("{text}{attr_suffix}\n\n"));
    }
}

fn markdown_list_prefix(
    doc: &FlowDocument, list: ListRef, list_label: Option<&str>, quoted: Option<(usize, char, bool)>,
) -> String {
    let ListRef { num_id, level } = list;
    let indent = " ".repeat(quoted.map_or(level as usize * 2, |(indent, _, _)| indent));
    let is_ordered = doc
        .styles
        .numbering
        .level(num_id, level)
        .is_some_and(|lvl| lvl.format != "bullet");
    let marker = if is_ordered {
        let start = doc.styles.numbering.nums.get(&num_id)
            .and_then(|list| list.start_overrides.get(&level)).copied().unwrap_or(1);
        let number = list_label.and_then(|label| label.strip_suffix('.'))
            .filter(|_| start != 1 || quoted.is_some())
            .and_then(|number| number.parse::<u32>().ok())
            .filter(|&number| number <= 999_999_999)
            .unwrap_or(start);
        let delimiter = quoted.map(|(_, marker, _)| marker).filter(|marker| *marker == ')').unwrap_or('.');
        format!("{number}{delimiter}")
    } else {
        quoted.map(|(_, marker, _)| marker).filter(|marker| matches!(marker, '-' | '*' | '+')).unwrap_or('-').to_string()
    };
    format!("{indent}{marker} ")
}

fn format_block_attrs(p: &FlowParagraph, form_layout: bool) -> String {
    let mut parts = Vec::new();
    let by_tag = anchors::tag_names(p);
    if let Some(bm) = p.bookmarks.iter().find(|b| !b.starts_with("_Toc") && !b.starts_with("__ibis_") && !by_tag.contains(b) && !(anchors::is_heading(p) && anchors::is_automatic(b, anchors::visible_text(p).trim()))) {
        parts.push(format!("#{bm}"));
    }
    for extra in p
        .bookmarks
        .iter()
        .filter_map(|b| b.strip_prefix("__ibis_attr__:"))
        .filter(|s| !s.is_empty())
    {
        parts.push(extra.to_string());
    }
    if let Some(align) = p.direct.align {
        match align {
            FlowAlign::Center => parts.push("align=center".to_string()),
            FlowAlign::Right => parts.push("align=right".to_string()),
            FlowAlign::Justify => parts.push("align=justify".to_string()),
            FlowAlign::Distribute => parts.push("align=distribute".to_string()),
            FlowAlign::Left => {}
        }
    }
    if form_layout {
        parts.push(format!("docx-spacing={}", form_spacing_value(p)));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" {{{}}}", parts.join(" "))
    }
}

fn escape_table_paragraph(text: String) -> String {
    text.replace('\n', "<br>").replace('|', "\\|")
}

fn serialize_form_runs(
    paragraph: &FlowParagraph, media: &[Media], comments: &HashMap<u32, &Comment>, resolved: bool,
) -> String {
    let mut text = String::new();
    for run in &paragraph.runs {
        let mut run = run.clone();
        if resolved {
            run.format.size = Some(run.style.size);
            run.format.bold = Some(run.style.bold);
            run.format.italic = Some(run.style.italic);
        }
        let piece = serialize_runs(std::slice::from_ref(&run), media, comments);
        if let Some(size) = run.format.size.filter(|_| !piece.is_empty() && !piece.contains('\n')) {
            use std::fmt::Write;
            let _ = write!(text, "{FORM_RUN_SIZE}{size} -->{piece}{FORM_RUN_END}");
        } else {
            text.push_str(&piece);
        }
    }
    text
}

fn serialize_table_paragraph(
    p: &FlowParagraph,
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    strip_header_bold: bool,
) -> String {
    let mut text = String::new();
    for bookmark in p.bookmarks.iter().filter(|b| is_word_bookmark(b)) {
        text.push_str(&format!("{TABLE_BOOKMARK_MARKER}{bookmark} --> "));
    }
    let mut stripped;
    let runs = if strip_header_bold
        && !p.runs.is_empty()
        && p.runs.iter().all(|r| r.format.bold == Some(true))
    {
        stripped = FlowParagraph { runs: p.runs.clone(), ..FlowParagraph::default() };
        for run in &mut stripped.runs {
            run.format.bold = None;
        }
        stripped.normalize();
        &stripped.runs
    } else {
        &p.runs
    };
    text.push_str(&serialize_runs(runs, media, comments));
    escape_table_paragraph(text)
}

fn markdown_table_columns(table: &FlowTable) -> usize {
    table.rows.iter().map(|row| row.cells.len()).max().unwrap_or(0).max(table.columns.len())
}

fn serialize_table<'a>(
    t: &'a FlowTable,
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    out: &mut String,
    record_cell: &mut dyn FnMut(usize, usize, &'a FlowCell, usize, usize),
) {
    if t.rows.is_empty() {
        return;
    }
    let col_count = markdown_table_columns(t);
    if col_count == 0 {
        return;
    }

    let form_layout = t.columns.len() == col_count && t.columns.iter().all(|width| (635..=31680 * 635).contains(width))
        && t.rows.iter().flat_map(|row| &row.cells).flat_map(|cell| &cell.blocks).any(|block| {
            matches!(block, Block::Paragraph(paragraph) if paragraph.runs.iter().any(|run| form_field_id(run).is_some()))
        });
    let anchor = t.rows.iter().flat_map(|row| &row.cells).next()
        .map_or(ibis_doc_model::CellAnchor::Top, |cell| cell.anchor);

    let mut base = t.style.as_ref().map(|style| style.id.as_str());
    let mut prefix = String::new();
    let mut quoted = false;
    loop {
        if let Some((_, inner)) = markdown_quote_style(base) {
            prefix.push_str("> ");
            quoted = true;
            base = inner;
        } else if let Some((indent, _, blank_before, inner)) = markdown_item_quote_style(base) {
            if blank_before && !quoted && !out.is_empty() && !out.ends_with("\n\n") {
                out.push('\n');
            }
            prefix.extend(std::iter::repeat_n(' ', indent));
            base = Some(inner);
        } else {
            break;
        }
    }
    if let Some(indent) = base.and_then(markdown_item_table_style_id).map(|(indent, _)| indent) {
        prefix.extend(std::iter::repeat_n(' ', indent));
    }
    let mut write_row = |row_index: usize, row: &'a FlowRow, out: &mut String| {
        out.push_str(&prefix);
        out.push_str("| ");
        if form_layout {
            use std::fmt::Write;
            if row_index == 1 {
                let widths = t.columns.iter().map(|width| (width / 635).to_string()).collect::<Vec<_>>().join(",");
                let align = match t.align { FlowAlign::Center => "center", FlowAlign::Right => "right", _ => "left" };
                let anchor = match anchor {
                    ibis_doc_model::CellAnchor::Top => "top",
                    ibis_doc_model::CellAnchor::Center => "center",
                    ibis_doc_model::CellAnchor::Bottom => "bottom",
                };
                let _ = write!(out, "<!-- docx-table:{widths};{align};{anchor};{} --> ", row.header);
            }
            match row.height {
                RowHeight::Auto => {}
                RowHeight::AtLeast(height) => { let _ = write!(out, "<!-- docx-row:min={} --> ", height / 635); }
                RowHeight::Exact(height) => { let _ = write!(out, "<!-- docx-row:exact={} --> ", height / 635); }
            }
        }

        let mut column = 0;
        for (index, cell) in row.cells.iter().enumerate() {
            let span = (cell.span.max(1) as usize).min(col_count - column - (row.cells.len() - index - 1));
            if form_layout && cell.anchor != anchor {
                let name = match cell.anchor {
                    ibis_doc_model::CellAnchor::Top => "top",
                    ibis_doc_model::CellAnchor::Center => "center",
                    ibis_doc_model::CellAnchor::Bottom => "bottom",
                };
                out.push_str(&format!("<!-- docx-anchor:{name} --> "));
            }
            let mut cell_parts = Vec::new();
            for block in &cell.blocks {
                match block {
                    Block::Paragraph(paragraph) if form_layout => {
                        let mut text = form_paragraph_comment(paragraph);
                        text.push_str(&serialize_form_runs(paragraph, media, comments, false));
                        cell_parts.push(escape_table_paragraph(text));
                    }
                    Block::Paragraph(paragraph) => cell_parts.push(serialize_table_paragraph(
                        paragraph,
                        media,
                        comments,
                        row.header && !form_layout,
                    )),
                    Block::Table(table) => {
                        let mut source = String::new();
                        serialize_table(table, media, comments, &mut source, &mut |_, _, _, _, _| {});
                        let payload = escape_table_paragraph(source.trim_end()
                            .replace('&', "&amp;")
                            .replace('<', "&lt;")
                            .replace('>', "&gt;"));
                        if !payload.is_empty() {
                            cell_parts.push(format!("{NESTED_TABLE_START}{payload}{NESTED_TABLE_END}"));
                        }
                    }
                }
            }
            let start = out.len();
            out.push_str(&cell_parts.join("<br>"));
            if start != out.len() {
                record_cell(row_index, column + 1, cell, start, out.len());
            }
            if span > 1 {
                use std::fmt::Write;
                let _ = write!(out, " <!-- colspan:{span} -->");
            }
            match cell.merge {
                VerticalMerge::Start => out.push_str(" <!-- vmerge:start -->"),
                VerticalMerge::Continue => out.push_str(" <!-- vmerge:continue -->"),
                VerticalMerge::None => {}
            }
            for _ in 0..span {
                out.push_str(" |");
                column += 1;
                if column < col_count {
                    out.push(' ');
                }
            }
        }
        while column < col_count {
            out.push_str(" |");
            column += 1;
            if column < col_count {
                out.push(' ');
            }
        }
        out.push('\n');
    };

    write_row(1, &t.rows[0], out);

    // Alignment separator row
    let mut sep_cells = Vec::with_capacity(col_count);
    for (index, cell) in t.rows[0].cells.iter().enumerate() {
        let span = (cell.span.max(1) as usize).min(col_count - sep_cells.len() - (t.rows[0].cells.len() - index - 1));
        let align = match cell.blocks.first() {
            Some(Block::Paragraph(paragraph)) => paragraph.direct.align,
            _ => None,
        };
        let marker = match align {
            Some(FlowAlign::Center) => ":---:",
            Some(FlowAlign::Right) => "---:",
            Some(FlowAlign::Left) => ":---",
            _ => "---",
        };
        sep_cells.push(marker);
        sep_cells.resize(sep_cells.len() + span - 1, "---");
    }
    sep_cells.resize(col_count, "---");
    out.push_str(&format!("{prefix}| {} |\n", sep_cells.join(" | ")));

    for (index, row) in t.rows.iter().enumerate().skip(1) {
        write_row(index + 1, row, out);
    }
    if !quoted {
        out.push('\n');
    }
}

/// The Mermaid fence still describes `chart`: same title, categories, values, and chart kind.
fn mermaid_source_matches(chart: &Chart, source: &str) -> bool {
    let Some(crate::mermaid::MermaidOutput::Chart(spec)) = crate::mermaid::render_mermaid(source) else {
        return false;
    };
    let live_title = chart.title.as_ref().map(|t| t.text.trim()).filter(|s| !s.is_empty());
    let spec_title = spec.title.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if live_title != spec_title {
        return false;
    }
    let live: Vec<_> = chart.groups.iter().flat_map(|g| g.series.iter()).collect();
    if live.len() != spec.series.len() {
        return false;
    }
    let categories = live.first().map(|s| s.categories.as_slice()).unwrap_or(&[]);
    if categories != spec.categories.as_slice() {
        return false;
    }
    for (series, (_, values)) in live.iter().zip(&spec.series) {
        if series.values.len() != values.len() {
            return false;
        }
        for (live_v, spec_v) in series.values.iter().zip(values) {
            match (live_v, spec_v) {
                (None, None) => {}
                (Some(Number(a)), Some(Number(b))) if (a - b).abs() < 1e-6 => {}
                _ => return false,
            }
        }
    }
    if spec.y_range.is_some() && chart_value_range(chart) != spec.y_range {
        return false;
    }
    let pie = chart.groups.iter().any(|g| matches!(g.kind, ChartType::Pie { .. } | ChartType::Doughnut { .. }));
    let line_only = chart.groups.len() == 1 && matches!(chart.groups[0].kind, ChartType::Line);
    match spec.kind {
        NewChartKind::Pie | NewChartKind::Doughnut => pie,
        NewChartKind::Line => line_only,
        NewChartKind::ClusteredBar => chart.groups.iter().all(|group| {
            matches!(group.kind, ChartType::Bar { horizontal: true, .. })
        }),
        NewChartKind::ClusteredColumn => chart.groups.iter().any(|group| {
            matches!(group.kind, ChartType::Bar { horizontal: false, .. })
        }),
        _ => false,
    }
}

fn write_mermaid_fence(source: &str, out: &mut String) {
    write_named_fence("mermaid", source, out);
}

pub(crate) fn write_named_fence(language: &str, source: &str, out: &mut String) {
    let delimiter = if language.contains('`') { '~' } else { '`' };
    let longest = source.lines().map(|line| {
        line.trim_start().chars().take_while(|&ch| ch == delimiter).count()
    }).max().unwrap_or(0);
    let marker = delimiter.to_string().repeat(3.max(longest + 1));
    out.push_str(&marker);
    out.push_str(language);
    out.push('\n');
    out.push_str(source);
    if !source.is_empty() && !source.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&marker);
    out.push_str("\n\n");
}

fn mermaid_chart_source<'a>(chart: &'a Chart, alternate: Option<&'a str>) -> Result<&'a str, SourceIssue> {
    let validate = |source| mermaid_source_matches(chart, source).then_some(source);
    roundtrip::reconcile_source(alternate, validate)
        .or_else(|issue| match chart.mermaid_source.as_str() {
            Some(source) if Some(source) != alternate => roundtrip::reconcile_source(Some(source), validate),
            _ => Err(issue),
        })
}

/// Report Mermaid chart sources that no longer describe the exported document charts.
pub fn document_markdown_source_diagnostics(presentation: &Presentation) -> Vec<SourceDiagnostic> {
    export_document_markdown_with_diagnostics(presentation, DocumentMarkdownOptions::default())
        .map_or_else(|_| Vec::new(), |export| export.diagnostics)
}

fn serialize_chart(chart: &Chart, alternate_source: Option<&str>, out: &mut String) -> Option<SourceIssue> {
    let issue = match mermaid_chart_source(chart, alternate_source) {
        Ok(source) => {
            write_mermaid_fence(source, out);
            return None;
        }
        Err(issue) => issue,
    };
    out.push_str("```chart\n");
    let kind_name = match chart.groups.first().map(|g| (&g.kind, g.grouping)) {
        Some((ChartType::Bar { horizontal: false, .. }, Grouping::Standard)) => "column",
        Some((ChartType::Bar { horizontal: false, .. }, Grouping::Stacked)) => "stacked-column",
        Some((ChartType::Bar { horizontal: false, .. }, Grouping::PercentStacked)) => {
            "percent-stacked-column"
        }
        Some((ChartType::Bar { horizontal: true, .. }, Grouping::Standard)) => "bar",
        Some((ChartType::Bar { horizontal: true, .. }, Grouping::Stacked)) => "stacked-bar",
        Some((ChartType::Bar { horizontal: true, .. }, Grouping::PercentStacked)) => {
            "percent-stacked-bar"
        }
        Some((ChartType::Line, _)) => "line",
        Some((ChartType::Area, Grouping::Stacked | Grouping::PercentStacked)) => "stacked-area",
        Some((ChartType::Area, Grouping::Standard)) => "area",
        Some((ChartType::Pie { .. }, _)) => "pie",
        Some((ChartType::Doughnut { .. }, _)) => "doughnut",
        Some((ChartType::Radar { .. }, _)) => "radar",
        Some((ChartType::Scatter { .. }, _)) => "scatter",
        _ => "column",
    };
    out.push_str(&format!("type: {kind_name}\n"));
    if let Some(title) = &chart.title
        && !title.text.is_empty()
    {
        out.push_str(&format!("title: {}\n", quote_yaml_if_needed(&title.text)));
    }
    let all_series: Vec<&Series> = chart.groups.iter().flat_map(|g| &g.series).collect();
    if let Some(first) = all_series.first()
        && !first.categories.is_empty()
    {
        let cats: Vec<String> = first
            .categories
            .iter()
            .map(|c| quote_yaml_if_needed(c))
            .collect();
        out.push_str(&format!("categories: [{}]\n", cats.join(", ")));
    }
    if !all_series.is_empty() {
        out.push_str("series:\n");
        for s in all_series {
            let vals: Vec<String> = s
                .values
                .iter()
                .map(|v| match v {
                    Some(Number(n)) => {
                        if (*n - n.round()).abs() < 1e-9 {
                            format!("{}", *n as i64)
                        } else {
                            format!("{n}")
                        }
                    }
                    None => "0".to_string(),
                })
                .collect();
            out.push_str(&format!(
                "  - name: {}, values: [{}]\n",
                quote_yaml_if_needed(&s.name),
                vals.join(", ")
            ));
        }
    }
    out.push_str("```\n\n");
    (issue != SourceIssue::Missing).then_some(issue)
}

fn markdown_note_label(id: u32, endnote: bool) -> String {
    if endnote {
        format!("endnote-{id}")
    } else {
        id.to_string()
    }
}

fn markdown_endnote_id(label: &str) -> Option<u32> {
    let id = label.strip_prefix("endnote-")?;
    if id.starts_with('0') || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    id.parse().ok()
}

fn parse_picture_crop(value: &str) -> Option<ibis_doc_model::Crop> {
    let mut sides = value.split(',');
    let mut next = || sides.next()?.parse().ok();
    let crop = ibis_doc_model::Crop {
        left: next()?,
        top: next()?,
        right: next()?,
        bottom: next()?,
    };
    sides.next().is_none().then_some(crop)
}

fn parse_picture_transform(value: &str) -> Option<(i32, bool, bool)> {
    let mut parts = value.split(',');
    let rotation = parts.next()?.parse().ok()?;
    let flip_h = parts.next()?.parse().ok()?;
    let flip_v = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((rotation, flip_h, flip_v))
}

// Numeric entities keep image labels on one Markdown line, including in tables.
fn encode_picture_label(label: &str) -> String {
    use std::fmt::Write as _;
    let mut output = String::new();
    for c in label.chars() {
        if matches!(c, '&' | '[' | ']' | '<' | '>' | '|' | '*' | '_' | '`' | '\\' | '\r' | '\n' | '\t') {
            let _ = write!(output, "&#{};", u32::from(c));
        } else {
            output.push(c);
        }
    }
    output
}

fn picture_attributes(
    mut image: String,
    look: &PictureLook,
    anchor: Option<&ibis_doc_model::FloatingAnchor>,
) -> String {
    use std::fmt::Write as _;

    if !image.ends_with('}') {
        return image;
    }
    image.pop();
    let PictureLook { crop, rotation, flip_h, flip_v, luminance, duotone, .. } = *look;
    if crop != ibis_doc_model::Crop::default() {
        let _ = write!(image, " docx-crop={},{},{},{}", crop.left, crop.top, crop.right, crop.bottom);
    }
    if rotation != 0 || flip_h || flip_v {
        let _ = write!(image, " docx-transform={rotation},{flip_h},{flip_v}");
    }
    if let Some((bright, contrast)) = luminance {
        let _ = write!(image, " docx-lum={bright},{contrast}");
    }
    if let Some((dark, light)) = duotone {
        let _ = write!(image, " docx-duotone={:06x},{:06x}", dark.0, light.0);
    }
    if let Some(color) = look.clear {
        let _ = write!(image, " docx-clear={:06x}", color.0);
    }
    if let Some(opacity) = look.effects.opacity {
        let _ = write!(image, " docx-opacity={opacity}");
    }
    if let Some(saturation) = look.effects.saturation {
        let _ = write!(image, " docx-saturation={saturation}");
    }
    if let Some(threshold) = look.effects.bilevel {
        let _ = write!(image, " docx-bilevel={threshold}");
    }
    if look.effects.grayscale {
        image.push_str(" docx-grayscale=true");
    }
    if let Some(anchor) = anchor {
        image.push(' ');
        image.push_str(picture_anchor::ATTRIBUTE);
        image.push_str(&picture_anchor::encode(anchor));
    }
    image.push('}');
    image
}

fn serialize_picture(
    media: &[Media],
    id: MediaId,
    size: EmuSize,
    alt_text: &ibis_doc_model::AltText,
    decorative: bool,
) -> String {
    let Some(media) = media.iter().find(|media| media.id == id) else {
        return String::new();
    };
    let mime = match media.format {
        MediaFormat::Png => "png",
        MediaFormat::Jpeg => "jpeg",
        MediaFormat::Gif => "gif",
        MediaFormat::Bmp => "bmp",
        MediaFormat::Tiff => "tiff",
        MediaFormat::Webp => "webp",
        MediaFormat::Svg => "svg+xml",
        MediaFormat::Emf => "x-emf",
        MediaFormat::Wmf => "x-wmf",
        _ => return String::new(),
    };
    let alt = encode_picture_label(&alt_text.description);
    let b64 = encode_base64(&media.data);
    let mm = |length: Emu| {
        let value = format!("{:.5}", length as f64 / EMU_PER_MM as f64);
        value.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    let width = mm(size.width);
    let height = mm(size.height);
    use std::fmt::Write as _;
    let mut attributes = format!("width={width}mm height={height}mm");
    if decorative {
        attributes.push_str(" docx-decorative=true");
    } else if !alt_text.title.is_empty() {
        let _ = write!(attributes, " docx-title={}", encode_base64(alt_text.title.as_bytes()));
    }
    format!("![{alt}](data:image/{mime};base64,{b64}){{{attributes}}}")
}

fn format_markdown_link(text: &str, link: &Link) -> String {
    let address = link.address();
    let title = link.title();
    if title.is_none() {
        if let Some(wiki) = link.external_url().and_then(|url| obsidian::format_file_link(url, text)) {
            return wiki;
        }
        if !address.contains(['(', ')', '<', '>', '\\', '&']) && !address.chars().any(char::is_whitespace) {
            return format!("[{text}]({address})");
        }
    }
    let address = address.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        .replace('\\', "&#92;").replace('\n', "&#10;").replace('\r', "&#13;");
    let Some(title) = title else {
        return format!("[{text}](<{address}>)");
    };
    let title = title.replace('&', "&amp;").replace('\\', "&#92;").replace('"', "&quot;")
        .replace('\n', "&#10;").replace('\r', "&#13;");
    format!("[{text}](<{address}> \"{title}\")")
}

fn serialize_runs(
    runs: &[FlowRun],
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
) -> String {
    serialize_runs_with_notes(runs, media, comments, None)
}

fn serialize_runs_with_notes(
    runs: &[FlowRun],
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    doc: Option<&FlowDocument>,
) -> String {
    // Drop the escape-only style before joining text with the same formatting.
    let mut escaped_paragraph;
    let runs = if runs.iter().any(markdown_run_has_escape) {
        escaped_paragraph = FlowParagraph { runs: runs.to_vec(), ..FlowParagraph::default() };
        for run in &mut escaped_paragraph.runs {
            if markdown_run_has_escape(run) {
                run.char_style = markdown_link_start(run.char_style.as_deref())
                    .map(|flags| format!("{MARKDOWN_LINK_START_STYLE}{flags}"));
                if let FlowRunKind::Text(text) = &mut run.kind
                    && !(run.format.font.as_deref() == Some("Consolas") && run.format.highlight.is_some_and(|h| h.is_some()))
                {
                    let mut escaped = String::with_capacity(text.len());
                    for character in text.chars() {
                        if character.is_ascii_punctuation() {
                            escaped.push('\\');
                        }
                        escaped.push(character);
                    }
                    *text = escaped;
                }
            }
        }
        escaped_paragraph.normalize();
        escaped_paragraph.runs.as_slice()
    } else {
        runs
    };
    let mut pieces = Vec::new();
    let mut index = 0;
    while index < runs.len() {
        let run = &runs[index];
        let (mut end, mut flags) = (index + 1, markdown_emphasis_flags(run));
        if let Some(link) = &run.link
            && run.revision.is_none()
        {
            while let Some(next) = runs.get(end)
                && next.link.as_ref() == Some(link)
                && next.revision.is_none()
                && markdown_link_start(next.char_style.as_deref()).is_none()
            {
                end += 1;
            }
            let common = runs[index..end].iter().fold(3, |flags, run| flags & markdown_emphasis_flags(run));
            flags = markdown_link_start(run.char_style.as_deref()).unwrap_or(0) & common;
            let label = write_markdown_emphasis(runs[index..end].iter().map(|run| {
                (markdown_emphasis_flags(run) & !flags, serialize_run_piece(run, media, comments, doc))
            }).collect());
            if !label.is_empty() || is_markdown_empty_link(run) {
                pieces.push((flags, format_markdown_link(&label, link)));
            }
        } else {
            let mut piece = serialize_run_piece(run, media, comments, doc);
            if let Some(link) = &run.link && !piece.is_empty() {
                piece = format_markdown_link(&piece, link);
            }
            if let Some(rev) = &run.revision && !piece.is_empty() {
                match rev.kind {
                    RevisionKind::Insert | RevisionKind::MoveTo => piece = format!("{{++{piece}++}}"),
                    RevisionKind::Delete | RevisionKind::MoveFrom => piece = format!("{{--{piece}--}}"),
                    _ => {}
                }
            }
            pieces.push((flags, piece));
        }
        index = end;
    }
    write_markdown_emphasis(pieces)
}

fn is_markdown_empty_link(run: &FlowRun) -> bool {
    markdown_link_start(run.char_style.as_deref()).is_some_and(|flags| flags & MARKDOWN_EMPTY_LINK != 0)
        && matches!(&run.kind, FlowRunKind::Text(text) if text == MARKDOWN_EMPTY_LINK_TEXT)
}

fn markdown_run_has_escape(run: &FlowRun) -> bool {
    run.char_style.as_deref() == Some(MARKDOWN_ESCAPED_PUNCTUATION_STYLE)
        || markdown_link_start(run.char_style.as_deref()).is_some_and(|flags| flags & 4 != 0)
}

fn is_markdown_inline_html(run: &FlowRun) -> bool {
    run.char_style.as_deref() == Some(MARKDOWN_INLINE_HTML_STYLE)
        || markdown_link_start(run.char_style.as_deref()).is_some_and(|flags| flags & MARKDOWN_HTML_LINK != 0)
}

fn markdown_emphasis_flags(run: &FlowRun) -> u8 {
    if run.revision.is_some() || (!matches!(run.kind, FlowRunKind::Text(_)) && !is_markdown_inline_html(run)) {
        return 0;
    }
    u8::from(run.format.bold == Some(true))
        | (u8::from(run.format.italic == Some(true)) << 1)
        | (u8::from(run.format.strike == Some(true)) << 2)
}

fn write_markdown_emphasis(pieces: Vec<(u8, String)>) -> String {
    let mut output = String::new();
    let pieces: Vec<_> = pieces.into_iter().filter(|(_, text)| !text.is_empty()).collect();
    let mut active: Vec<u8> = Vec::new();
    let marker = |flag| match flag {
        1 => "**",
        2 => "*",
        4 => "~~",
        _ => "",
    };
    for (index, (flags, text)) in pieces.iter().enumerate() {
        let has_strike = (flags & 4) != 0;
        let em_flags = flags & 3;
        let mut desired = Vec::with_capacity(3);
        if has_strike && !matches!(active.first(), Some(1 | 2)) {
            desired.push(4);
        }
        match em_flags {
            1 => desired.push(1),
            2 => desired.push(2),
            3 => {
                let outer = active
                    .iter()
                    .copied()
                    .find(|&f| f == 1 || f == 2)
                    .or_else(|| {
                        pieces[index + 1..]
                            .iter()
                            .map(|(f, _)| f & 3)
                            .find(|&f| f != 0 && f != 3)
                    });
                if outer == Some(1) {
                    desired.extend_from_slice(&[1, 2]);
                } else {
                    desired.extend_from_slice(&[2, 1]);
                }
            }
            _ => {}
        }
        if has_strike && !desired.contains(&4) {
            desired.push(4);
        }
        let shared = active.iter().zip(&desired).take_while(|(left, right)| left == right).count();
        for &flag in active[shared..].iter().rev() {
            output.push_str(marker(flag));
        }
        for &flag in &desired[shared..] {
            output.push_str(marker(flag));
        }
        output.push_str(text);
        active = desired;
    }
    for &flag in active.iter().rev() {
        output.push_str(marker(flag));
    }
    output
}

fn serialize_run_piece(
    run: &FlowRun,
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    doc: Option<&FlowDocument>,
) -> String {
    if is_markdown_empty_link(run) {
        return String::new();
    }
    if is_markdown_inline_html(run) {
        match &run.kind {
            FlowRunKind::Text(text) => return text.clone(),
            FlowRunKind::LineBreak => return "\n".to_owned(),
            _ => {}
        }
    }
    let mut format = run.format.clone();
    if markdown_emphasis_flags(run) != 0 {
        format.bold = None;
        format.italic = None;
        format.strike = None;
    }
    match &run.kind {
        FlowRunKind::Text(t) if t.contains("{{form:")
            && !(run.format.font.as_deref() == Some("Consolas") && run.format.highlight.is_some_and(|h| h.is_some())) =>
        {
            format_text_run(&escape_literal_form_markers(t), &format, run.link.is_some())
        }
        FlowRunKind::Text(t) => format_text_run(t, &format, run.link.is_some()),
        FlowRunKind::PlainText { .. }
            if let Some(id) = form_field_id(run) =>
        {
            format_text_run(&format!("{{{{form:{id}}}}}"), &format, run.link.is_some())
        }
        FlowRunKind::Field { instruction, shown } => {
            if run.field_locked {
                shown.clone()
            } else {
                format_markdown_inline_field(instruction, shown)
            }
        }
        FlowRunKind::LineBreak => "  \n".to_string(),
        FlowRunKind::Tab => "\t".to_string(),
        FlowRunKind::PageBreak => "\\newpage".to_string(),
        FlowRunKind::ColumnBreak => "\\columnbreak".to_string(),
        FlowRunKind::PageNumber => "{{field:page}}".to_string(),
        FlowRunKind::PageRef { bookmark, shown } => format_markdown_page_ref(bookmark, shown, run.field_locked),
        FlowRunKind::FileName(_) => "{filename}".to_string(),
        FlowRunKind::Math { math, display } => {
            let l = math.to_latex();
            if *display {
                format!("$${l}$$")
            } else {
                format!("${l}$")
            }
        }
        FlowRunKind::Ruby { base, text, .. } => format!("{{{base}|{text}}}"),
        FlowRunKind::NoteRef { id, endnote } => {
            let label = doc
                .and_then(|d| {
                    let notes = if *endnote { &d.endnotes } else { &d.footnotes };
                    notes.iter().find(|n| n.id == *id).and_then(|n| n.label.as_deref())
                })
                .map(str::to_string)
                .unwrap_or_else(|| markdown_note_label(*id, *endnote));
            format!("[^{label}]")
        }
        FlowRunKind::CommentRef(cid) => {
            if let Some(c) = comments.get(cid) {
                let body: String = c
                    .blocks
                    .iter()
                    .filter_map(|b| match b {
                        Block::Paragraph(p) => Some(p.text()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                if c.author.is_empty() || c.author == "Author" {
                    format!("{{>>{body}<<}}")
                } else {
                    format!("{{>>{}: {body}<<}}", c.author)
                }
            } else {
                String::new()
            }
        }
        FlowRunKind::Picture { media: mid, size, look } => picture_attributes(
            serialize_picture(media, *mid, *size, &look.alt_text, look.decorative),
            look, None,
        ),
        FlowRunKind::Shape(shape) => match &shape.kind {
            ShapeKind::Picture(picture) => picture_attributes(
                serialize_picture(
                    media, picture.media,
                    EmuSize::new(shape.frame.width, shape.frame.height),
                    &picture.alt_text, picture.decorative,
                ),
                &PictureLook {
                    crop: picture.crop,
                    rotation: shape.rotation,
                    flip_h: shape.flip_h,
                    flip_v: shape.flip_v,
                    luminance: picture.luminance,
                    duotone: picture.duotone,
                    clear: picture.clear,
                    effects: picture.effects,
                    ..Default::default()
                },
                shape.floating.as_ref(),
            ),
            ShapeKind::Auto(auto) => auto.text_box_pictures.iter()
                .map(|picture| serialize_picture(media, picture.media, picture.size, &picture.alt_text, false))
                .filter(|image| !image.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

fn escape_literal_form_markers(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut start = 0;
    for (index, _) in text.match_indices("{{form:") {
        output.push_str(&text[start..index]);
        if !ends_with_markdown_break_escape(&text[..index]) {
            output.push('\\');
        }
        start = index;
    }
    output.push_str(&text[start..]);
    output
}

fn format_markdown_code_span(text: &str) -> String {
    let longest = text.split(|character| character != '`').map(str::len).max().unwrap_or(0);
    let delimiter = "`".repeat(longest + 1);
    let needs_padding = text.starts_with('`') || text.ends_with('`')
        || (text.starts_with(' ') && text.ends_with(' ') && text.bytes().any(|byte| byte != b' '));
    if needs_padding {
        format!("{delimiter} {text} {delimiter}")
    } else {
        format!("{delimiter}{text}{delimiter}")
    }
}

fn format_text_run(text: &str, fmt: &RunFormat, is_link: bool) -> String {
    if text.is_empty() {
        return String::new();
    }
    // Inline code detection
    if is_code_font(fmt.font.as_deref()) && fmt.highlight.is_some_and(|h| h.is_some()) {
        return format_markdown_code_span(text);
    }

    let mut s = text.to_string();
    if fmt.tate_chu_yoko == Some(true) {
        s = format!("[{s}]{{.tcy}}");
    }
    if fmt.emphasis.is_some() {
        s = format!("《《{s}》》");
    }
    match fmt.position {
        Some(VerticalPosition::Superscript) => s = format!("^{s}^"),
        Some(VerticalPosition::Subscript) => s = format!("~{s}~"),
        _ => {}
    }
    if fmt.highlight.is_some_and(|h| h.is_some()) {
        s = format!("=={s}==");
    }
    if fmt.underline == Some(true) && !is_link {
        s = format!("++{s}++");
    }
    if fmt.strike == Some(true) || fmt.double_strike == Some(true) {
        s = format!("~~{s}~~");
    }
    match (fmt.bold == Some(true), fmt.italic == Some(true)) {
        (true, true) => s = format!("***{s}***"),
        (true, false) => s = format!("**{s}**"),
        (false, true) => s = format!("*{s}*"),
        (false, false) => {}
    }
    s
}

// ============================================================================
// Presentation (PPTX) Markdown Import & Export
// ============================================================================

/// Open a Markdown document as a PowerPoint presentation (`.pptx` model).
///
/// Slides are split on thematic breaks (`---` / `***` / `___`) outside fenced code blocks,
/// or on top-level `# Heading` sections when no thematic break is present.
pub fn open_markdown_presentation(data: Vec<u8>) -> Result<Opened, Error> {
    open_markdown_presentation_with_in_memory_assets(data, None, None, None, None)
}

const PPTX_SLIDE_MARKER: &str = "<!-- pptx-slide -->";
const PPTX_SHAPE_MARKER: &str = "<!-- pptx-shape:";

struct MarkdownShapePlacement {
    frame: EmuRect,
    rotation: i32,
    flip_h: bool,
    flip_v: bool,
    auto_shape: Option<ibis_doc_model::AutoShape>,
    morph_name: Option<String>,
}

fn parse_markdown_shape_placement(text: &str) -> Result<MarkdownShapePlacement, Error> {
    use ibis_doc_model::{AutoShape, Color, Geometry};
    let invalid = || Error::new("pptx-shape の配置指定が不正です");
    let encoded = text.strip_prefix(PPTX_SHAPE_MARKER)
        .and_then(|text| text.strip_suffix(" -->")).ok_or_else(invalid)?;
    let data: serde_json::Value = serde_json::from_str(encoded).map_err(|_| invalid())?;
    let Some([x, y, width, height]) = data["frame"].as_array().map(Vec::as_slice) else {
        return Err(invalid());
    };
    const MAX_EMU: i64 = 27_273_042_316_900;
    let coord = |v: &serde_json::Value| v.as_i64().filter(|n| (-MAX_EMU..=MAX_EMU).contains(n)).ok_or_else(invalid);
    let extent = |v: &serde_json::Value| coord(v).and_then(|n| if n >= 0 { Ok(n) } else { Err(invalid()) });
    let frame = EmuRect::new(coord(x)?, coord(y)?, extent(width)?, extent(height)?);
    let rotation = data.get("rotation").map_or(Ok(0), |v| v.as_i64()
        .and_then(|n| i32::try_from(n).ok()).ok_or_else(invalid))?;
    let flip = |key| data.get(key).map_or(Ok(false), |v| v.as_bool().ok_or_else(invalid));
    let auto_shape = if let Some(preset) = data.get("preset") {
        let geometry = match preset.as_str() {
            Some("rect") => Geometry::Rect,
            Some("ellipse") => Geometry::Ellipse,
            Some("roundRect") => Geometry::RoundRect {
                radius: data.get("radius").map_or(Ok(16_667), |v| v.as_u64()
                    .filter(|n| *n <= 50_000).map(|n| n as u32).ok_or_else(invalid))?,
            },
            _ => return Err(invalid()),
        };
        let fill = if let Some(fill) = data.get("fill") {
            let Some([rgb, alpha]) = fill.as_array().map(Vec::as_slice) else { return Err(invalid()); };
            let rgb = rgb.as_u64().filter(|n| *n <= 0xffffff).ok_or_else(invalid)?;
            let alpha = alpha.as_u64().and_then(|n| u8::try_from(n).ok()).ok_or_else(invalid)?;
            Fill::Solid(Color { rgb: Rgb(rgb as u32), alpha: ibis_doc_model::Alpha::from_u8(alpha), theme: None })
        } else {
            Fill::None
        };
        Some(AutoShape::new(geometry, fill, None))
    } else {
        None
    };
    let morph_name = data.get("morph_name").map(|name| {
        name.as_str().filter(|name| name.starts_with("!!")).map(str::to_owned).ok_or_else(invalid)
    }).transpose()?;
    Ok(MarkdownShapePlacement {
        frame, rotation, flip_h: flip("flip_h")?, flip_v: flip("flip_v")?, auto_shape, morph_name,
    })
}

fn write_markdown_shape_placement(
    out: &mut String,
    shape: &ibis_doc_model::Shape,
    name: Option<&String>,
) {
    use ibis_doc_model::Geometry;
    let EmuRect { x, y, width, height } = shape.frame;
    let mut data = serde_json::json!({ "frame": [x, y, width, height] });
    if shape.rotation != 0 {
        data["rotation"] = shape.rotation.into();
    }
    if shape.flip_h {
        data["flip_h"] = true.into();
    }
    if shape.flip_v {
        data["flip_v"] = true.into();
    }
    if let ShapeKind::Auto(auto) = &shape.kind {
        let preset = match auto.geometry {
            Geometry::Rect => Some("rect"),
            Geometry::Ellipse => Some("ellipse"),
            Geometry::RoundRect { radius } => {
                data["radius"] = radius.into();
                Some("roundRect")
            }
            Geometry::Formula(_) => None,
        };
        if let Some(preset) = preset {
            data["preset"] = preset.into();
            if let Fill::Solid(color) = &auto.fill {
                data["fill"] = serde_json::json!([color.rgb.0, color.alpha.u8()]);
            }
        }
    }
    if let Some(name) = name.filter(|name| name.starts_with("!!")) {
        data["morph_name"] = name.as_str().into();
    }
    out.push_str(PPTX_SHAPE_MARKER);
    out.push_str(&data.to_string().replace("-->", "\\u002d->"));
    out.push_str(" -->\n\n");
}

/// Scale the default slide layout to the document canvas, leaving positioned
/// shapes (explicit Markdown coordinates) in their original units.
fn scale_auto_slide_frame(frame: EmuRect, slide: EmuSize) -> EmuRect {
    let standard = EmuSize::WIDESCREEN;
    let x = |value| value * slide.width / standard.width;
    let y = |value| value * slide.height / standard.height;
    EmuRect::new(x(frame.x), y(frame.y), x(frame.width), y(frame.height))
}

/// Open a Markdown document as a PowerPoint presentation, resolving relative image paths against `base_dir`.
pub fn open_markdown_presentation_with_base_dir(
    data: Vec<u8>,
    base_dir: Option<&std::path::Path>,
) -> Result<Opened, Error> {
    open_markdown_presentation_with_in_memory_assets(data, base_dir, None, None, None)
}

/// Open a Markdown document as a PowerPoint presentation, resolving relative image paths and project
/// design systems against `base_dir`, and system design systems against `system_design_systems_dir`.
pub fn open_markdown_presentation_with_design_system_dirs(
    data: Vec<u8>,
    base_dir: Option<&std::path::Path>,
    system_design_systems_dir: Option<&std::path::Path>,
) -> Result<Opened, Error> {
    open_markdown_presentation_with_in_memory_assets(
        data,
        base_dir,
        system_design_systems_dir,
        None,
        None,
    )
}

/// Open a Markdown document as a PowerPoint presentation with optional in-memory CSP SVG icon packs
/// (`path/key -> svg bytes`) and an optional in-memory single-file `brand.yaml` (ideal for WASM / GitHub Vault).
pub fn open_markdown_presentation_with_in_memory_assets(
    data: Vec<u8>,
    base_dir: Option<&std::path::Path>,
    system_design_systems_dir: Option<&std::path::Path>,
    in_memory_icons: Option<&std::collections::BTreeMap<String, Vec<u8>>>,
    in_memory_brand_yaml: Option<&str>,
) -> Result<Opened, Error> {
    let raw_text_buf = String::from_utf8(data)
        .map_err(|_| Error::new("Markdown ファイルが有効な UTF-8 ではありません"))?;
    let raw_trimmed = raw_text_buf.trim_start_matches('\u{feff}');
    let presentation_buf = sorane_mark_bridge::preprocess_presentation_edition(raw_trimmed, base_dir);
    let after_presentation = presentation_buf.as_deref().unwrap_or(raw_trimmed);
    let initial_fm = roundtrip::frontmatter(after_presentation.trim_start()).map(|(m, _)| m);
    let expanded_buf = tech_slides::expand_frontmatter_vars(initial_fm, after_presentation);
    let after_vars = expanded_buf.as_deref().unwrap_or(after_presentation);
    let bar_race_buf = dynamic_slides::expand_bar_race_slides(after_vars);
    let after_race = bar_race_buf.as_deref().unwrap_or(after_vars);
    let code_morph_buf = dynamic_slides::expand_code_morph_slides(after_race);
    let after_code_morph = code_morph_buf.as_deref().unwrap_or(after_race);
    let arch_tour_buf = dynamic_slides::expand_arch_tour_slides(after_code_morph);
    let raw_text = arch_tour_buf.as_deref().unwrap_or(after_code_morph);
    let (frontmatter, body) = roundtrip::frontmatter(raw_text.trim_start())
        .map_or((None, raw_text), |(metadata, body)| (Some(metadata), body));
    let mut builtin_ds_name: Option<String> = None;
    let mut base_pptx_path: Option<std::path::PathBuf> = None;
    let ds_theme = if let Some(brand_yaml) = in_memory_brand_yaml {
        Some(crate::design_system::DesignSystem::from_single_yaml("brand.yaml", brand_yaml)?.theme()?)
    } else {
        match frontmatter.and_then(extract_design_system_name) {
            Some(ds_name) => match crate::design_system::load(&ds_name, base_dir, system_design_systems_dir) {
                Ok(ds) => {
                    base_pptx_path = ds.base_pptx.clone();
                    Some(ds.theme()?)
                }
                Err(_) if slide_layout::is_builtin_theme_name(&ds_name) => {
                    builtin_ds_name = Some(ds_name);
                    None
                }
                Err(err) => return Err(err),
            },
            None => None,
        }
    };
    let is_marp = frontmatter.is_some_and(marp::enabled);
    let heading_dividers = frontmatter.filter(|_| is_marp)
        .map_or_else(Vec::new, |metadata| marp::heading_dividers(metadata, body));
    let mut slide_chunks = split_markdown_slides(raw_text, is_marp, &heading_dividers);
    tech_slides::expand_agenda_directives(&mut slide_chunks);
    let base_pptx_bytes = base_pptx_path
        .as_deref()
        .and_then(|path| std::fs::read(path).ok());
    let has_base_pptx = base_pptx_bytes.is_some();
    let blank = match base_pptx_bytes {
        Some(bytes) => bytes,
        None => crate::blank::blank_file(crate::Kind::Presentation)?,
    };
    let mut opened = crate::save::open(blank)?;
    if has_base_pptx && opened.presentation.slides.len() > slide_chunks.len() {
        opened.presentation.slides.truncate(slide_chunks.len());
    }
    if let Some(theme) = &ds_theme {
        opened.presentation.theme_colors = theme.theme_colors.clone();
        opened.presentation.theme_fonts = Some(theme.theme_fonts.clone());
    } else if let Some(preset) = builtin_ds_name.as_deref().or_else(|| {
        frontmatter.and_then(|fm| {
            fm.lines().find_map(|line| {
                let (k, v) = line.split_once(':')?;
                (k.trim() == "theme").then(|| v.trim().trim_matches(['"', '\'']))
            })
        })
    }) && slide_layout::is_builtin_theme_name(preset)
    {
        let deck_palette = slide_layout::SlidePalette::resolve(None, Some(preset), &[], None, None);
        opened.presentation.theme_colors = deck_palette.to_ooxml_theme_colors();
        opened.presentation.theme_fonts = Some(slide_layout::builtin_theme_fonts(preset));
    }
    if let Some(size) = frontmatter.and_then(|fm| fm.lines().find_map(|line| line.strip_prefix("pptx_size:"))) {
        let [width, height]: [i64; 2] = serde_json::from_str(size)
            .map_err(|_| Error::new("pptx_size の指定が不正です"))?;
        if !(1..=i64::from(i32::MAX)).contains(&width) || !(1..=i64::from(i32::MAX)).contains(&height) {
            return Err(Error::new("pptx_size の指定が不正です"));
        }
        opened.presentation.slide_size = EmuSize::new(width, height);
    } else if is_marp
        && let Some(size) = marp::comment_size(body).or_else(|| frontmatter.and_then(marp::size))
    {
        opened.presentation.slide_size = size;
    } else if let Some(size) = frontmatter
        .and_then(marp::size)
        .filter(|s| s.width != 10_692_000 || frontmatter.is_some_and(|fm| fm.to_ascii_lowercase().contains("landscape") || fm.contains('x') || fm.contains('×')))
    {
        opened.presentation.slide_size = size;
    } else if let Some(size) = ds_theme.as_ref().and_then(|theme| theme.slide_size) {
        opened.presentation.slide_size = size;
    }

    let mut next_shape_id: u64 = 100;
    let mut fresh_shape_id = || {
        next_shape_id += 1;
        ShapeId(next_shape_id)
    };
    let mut next_slide_id: u64 = 256;
    let mut fresh_slide_id = || {
        next_slide_id += 1;
        ibis_doc_model::SlideId(next_slide_id)
    };

    let title_layout = opened
        .presentation
        .layouts
        .first()
        .map(|l| l.id)
        .ok_or_else(|| Error::new("プレゼンテーションレイアウトが見つかりません"))?;
    let content_layout = opened
        .presentation
        .layouts
        .get(1)
        .map(|l| l.id)
        .unwrap_or(title_layout);

    let mut fm_class = frontmatter
        .map(crate::sensitivity::parse_frontmatter_classification)
        .unwrap_or_default();
    let ds_class = ds_theme.as_ref().and_then(|t| t.classification.as_ref());
    if let Some(ref mut label) = fm_class.label {
        let profile_hint = label
            .profile
            .as_deref()
            .or_else(|| ds_class.and_then(|c| c.profile.as_deref()));
        let mut taxonomy =
            crate::sensitivity::ClassificationTaxonomy::resolve_for_dir(base_dir, profile_hint);
        if let Some(c) = ds_class
            && !c.custom_tags.is_empty()
        {
            taxonomy.merge_tag_defs(&c.custom_tags);
        }
        label.resolve_with_taxonomy(&taxonomy);
        label.apply_to_doc_properties(&mut opened.presentation.properties);
    }
    let effective_placement = fm_class
        .placement
        .or_else(|| ds_class.and_then(|c| c.placement))
        .unwrap_or(crate::sensitivity::LabelPlacement::Auto);
    let show_label_on_cover = fm_class
        .show_on_cover
        .or_else(|| ds_class.and_then(|c| c.show_on_cover))
        .unwrap_or(true);
    let doc_meta = frontmatter.and_then(|fm| {
        document_template::parse_presentation_meta(fm, builtin_ds_name.as_deref())
    });
    let pres_profile = ds_theme
        .as_ref()
        .and_then(|t| t.presentation_profile.clone())
        .unwrap_or_default();

    let mut directives = Box::new(marp::Directives::new(frontmatter.unwrap_or_default()));
    let mut outgoing_transition = None;
    for (idx, chunk) in slide_chunks.iter().enumerate() {
        let positioned = chunk.starts_with(PPTX_SLIDE_MARKER);
        let chunk = chunk.strip_prefix(PPTX_SLIDE_MARKER).unwrap_or(chunk);
        let slide_dir = Box::new(directives.parse_slide(chunk, is_marp)?);
        let marp::SlideDirectives {
            body,
            notes,
            page,
            outgoing_transition: next_transition,
            pptx_transition,
            background_color,
            text_color,
            header,
            footer,
            theme,
            layout,
            density,
            animate,
            chart,
            sidebar,
            kicker,
            organization,
            presenter,
            date,
            event,
            classes,
        } = *slide_dir;
        let header = header.map(|h| match fm_class.label.as_ref() {
            Some(label) => label.expand_template(&h),
            None => h,
        });
        let footer = footer.map(|f| match fm_class.label.as_ref() {
            Some(label) => label.expand_template(&f),
            None => f,
        });
        // Marp describes the outgoing boundary. A PPTX transition belongs to
        // the slide entering across that boundary.
        let incoming_transition = std::mem::replace(&mut outgoing_transition, next_transition);
        // The slide layout needs the original fences for diagrams, animations and native shapes.
        let parsed = open_markdown_flow(body.into_bytes(), base_dir, None, MarkdownTarget::Presentation)?;
        let Some(flow) = parsed.presentation.flow.as_ref() else {
            continue;
        };

        let effective_theme = theme.as_deref().or(builtin_ds_name.as_deref());
        let palette = slide_layout::SlidePalette::resolve(
            ds_theme.as_ref(),
            effective_theme,
            &classes,
            background_color,
            text_color,
        );

        // Ensure slide `idx` exists as a writable `NewSlide` in `opened.presentation`.
        let layout_for_slide = if idx == 0 { title_layout } else { content_layout };
        let sid = fresh_slide_id();
        let new_slide = opened.source.new_slide(
            &opened.presentation,
            idx,
            sid,
            layout_for_slide,
            &mut fresh_shape_id,
        )?;
        let mut new_slide = new_slide;
        new_slide.transition = pptx_transition.or(incoming_transition);
        if let Some(color) = if positioned { background_color } else { palette.slide_bg } {
            new_slide.background = Fill::Solid(ibis_doc_model::Color::opaque(color));
        }
        if positioned {
            new_slide.shapes.clear();
            new_slide.placeholders.clear();
        }
        if idx < opened.presentation.slides.len() {
            opened.presentation.slides[idx] = new_slide;
        } else {
            opened.presentation.slides.push(new_slide);
        }

        // Copy media from the parsed chunk into the presentation, remapping MediaId.
        let mut media_remap: HashMap<MediaId, MediaId> = HashMap::new();
        for m in &parsed.presentation.media {
            let new_mid = opened.presentation.add_media(m.format, m.data.to_vec());
            media_remap.insert(m.id, new_mid);
        }

        let mut slide_title: Option<String> = None;
        let mut body_blocks: Vec<&Block> = Vec::new();
        for b in &flow.body {
            if !positioned && slide_title.is_none() {
                if let Block::Paragraph(p) = b {
                    let is_heading = p
                        .style
                        .as_deref()
                        .is_some_and(|s| s.starts_with("Heading"));
                    if is_heading {
                        let t = flow_paragraph_plain_text(p);
                        if !t.trim().is_empty() {
                            slide_title = Some(t.trim().to_string());
                            continue;
                        }
                    }
                }
            }
            body_blocks.push(b);
        }

        let slide_id = opened.presentation.slides[idx].id;
        let slide_size = opened.presentation.slide_size;

        if !positioned {
            run_auto_layout_slide(
                idx,
                slide_id,
                slide_size,
                slide_title,
                &body_blocks,
                &media_remap,
                &mut opened,
                &mut fresh_shape_id,
                base_dir,
                system_design_systems_dir,
                in_memory_icons,
                &palette,
                ds_theme.as_ref(),
                ds_class,
                &fm_class,
                effective_placement,
                show_label_on_cover,
                doc_meta.as_ref(),
                &pres_profile,
                effective_theme,
                background_color,
                text_color,
                header.as_deref(),
                footer.as_deref(),
                page,
                notes,
                layout.as_deref(),
                density.as_deref(),
                animate.as_deref(),
                chart.as_deref(),
                sidebar.as_deref(),
                kicker.as_deref(),
                organization.as_deref(),
                presenter.as_deref(),
                date.as_deref(),
                event.as_deref(),
                &classes,
            )?;
            continue;
        }

        // Positioned slide (`<!-- pptx-slide -->`): keep exact explicit shape coordinates and stack order.
        run_positioned_slide(
            idx,
            slide_id,
            slide_size,
            &body_blocks,
            &media_remap,
            &mut opened,
            &mut fresh_shape_id,
            ds_theme.as_ref(),
            text_color,
            notes,
        )?;
    }

    opened.source.mark_generated_from_markdown();
    Ok(opened)
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn run_auto_layout_slide(
    idx: usize,
    slide_id: ibis_doc_model::SlideId,
    slide_size: EmuSize,
    slide_title: Option<String>,
    body_blocks: &[&Block],
    media_remap: &HashMap<MediaId, MediaId>,
    opened: &mut Opened,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
    base_dir: Option<&std::path::Path>,
    system_design_systems_dir: Option<&std::path::Path>,
    in_memory_icons: Option<&std::collections::BTreeMap<String, Vec<u8>>>,
    palette: &slide_layout::SlidePalette,
    ds_theme: Option<&crate::design_system::DesignSystemTheme>,
    ds_class: Option<&crate::design_system::ClassificationThemeStyle>,
    fm_class: &crate::sensitivity::FrontmatterClassification,
    effective_placement: crate::sensitivity::LabelPlacement,
    show_label_on_cover: bool,
    doc_meta: Option<&document_template::DocumentMeta>,
    pres_profile: &crate::design_system::PresentationTemplateProfile,
    effective_theme: Option<&str>,
    background_color: Option<Rgb>,
    text_color: Option<Rgb>,
    header: Option<&str>,
    footer: Option<&str>,
    page: Option<usize>,
    notes: Option<String>,
    layout: Option<&str>,
    density: Option<&str>,
    animate: Option<&str>,
    chart: Option<&str>,
    sidebar: Option<&str>,
    kicker: Option<&str>,
    organization: Option<&str>,
    presenter: Option<&str>,
    date: Option<&str>,
    event: Option<&str>,
    classes: &[String],
) -> Result<(), Error> {
    let rich_blocks = slide_layout::extract_rich_blocks(
        body_blocks,
        media_remap,
        palette,
        ds_theme,
        text_color,
    );
    let layout_hint = slide_layout::LayoutHint::resolve(layout, classes);
    let animate_mode = slide_layout::AnimateMode::resolve(animate);
    let has_explicit_theme = effective_theme.is_some_and(slide_layout::is_builtin_theme_name);
    let will_have_auto_class_header = fm_class.label.is_some()
        && effective_placement.renders_visual()
        && matches!(
            effective_placement,
            crate::sensitivity::LabelPlacement::Auto
                | crate::sensitivity::LabelPlacement::Badge
                | crate::sensitivity::LabelPlacement::Header
                | crate::sensitivity::LabelPlacement::HeaderAndFooter
        );
    let will_have_auto_class_footer = fm_class.label.as_ref().is_some_and(|l| {
        effective_placement.renders_visual()
            && matches!(
                effective_placement,
                crate::sensitivity::LabelPlacement::Auto
                    | crate::sensitivity::LabelPlacement::Footer
                    | crate::sensitivity::LabelPlacement::HeaderAndFooter
            )
            && (l.format_scope_purpose_line().is_some()
                || ds_class.and_then(|c| c.footer_template.as_ref()).is_some()
                || matches!(
                    effective_placement,
                    crate::sensitivity::LabelPlacement::Footer
                        | crate::sensitivity::LabelPlacement::HeaderAndFooter
                ))
    });
    let mut icon_pack_dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(dir) = base_dir {
        icon_pack_dirs.push(dir.join(".sorane").join("icons"));
        icon_pack_dirs.push(dir.join("icons"));
    }
    if let Some(d) = system_design_systems_dir {
        icon_pack_dirs.push(d.join("icons"));
    }
    let effective_profile = ds_theme
        .and_then(|t| t.presentation_profile.clone())
        .or_else(|| {
            effective_theme.map(crate::design_system::PresentationTemplateProfile::for_preset)
        })
        .unwrap_or_default();
    let effective_org = organization
        .or_else(|| doc_meta.and_then(|m| m.organization.as_deref()));
    let has_classification_badge = fm_class.label.is_some()
        && effective_placement.renders_visual()
        && matches!(
            effective_placement,
            crate::sensitivity::LabelPlacement::Auto
                | crate::sensitivity::LabelPlacement::Badge
                | crate::sensitivity::LabelPlacement::Header
                | crate::sensitivity::LabelPlacement::HeaderAndFooter
        );
    let ctx = slide_layout::AutoLayoutContext {
        slide_index: idx,
        slide_id,
        slide_size,
        slide_title,
        layout_hint,
        density_sheet: density.is_some_and(|d| {
            matches!(
                d.trim().to_ascii_lowercase().as_str(),
                "sheet" | "high" | "dense" | "overview"
            )
        }),
        animate_mode,
        chart_hint: chart,
        palette,
        ds_theme,
        pres_profile: &effective_profile,
        sidebar,
        kicker,
        organization: effective_org,
        cover_presenter: presenter,
        cover_date: date,
        cover_event: event,
        has_classification_badge,
        explicit_bg: background_color,
        explicit_text: text_color,
        has_explicit_theme,
        has_header: header.is_some() || will_have_auto_class_header,
        has_footer: footer.is_some() || will_have_auto_class_footer,
        icon_pack_dirs: &icon_pack_dirs,
        in_memory_icons,
        base_dir,
    };
    let suppress_chrome = (has_explicit_theme
        || matches!(
            layout_hint,
            slide_layout::LayoutHint::Cover
                | slide_layout::LayoutHint::Section
                | slide_layout::LayoutHint::Backcover
        ))
        && slide_layout::is_cover_or_section_slide(&ctx, &rich_blocks);
    slide_layout::layout_auto_slide(
        &ctx,
        rich_blocks,
        &mut opened.presentation,
        &mut opened.source,
        fresh_shape_id,
    )?;
    if opened.presentation.slides[idx].animations.is_empty() {
        slide_layout::apply_slide_animations(
            &mut opened.presentation.slides[idx],
            animate_mode,
        );
    }
    slide_layout::assign_auto_morph_names(&mut opened.presentation.slides, idx);
    let chrome_left_x = sidebar
        .is_some()
        .then(|| slide_layout::sidebar_content_left_x(slide_size));
    let has_top_right_org = effective_org.is_some() && !has_classification_badge;
    if !suppress_chrome && let Some(header_text) = header {
        opened.presentation.slides[idx].shapes.push(slide_layout::header_shape(
            header_text,
            slide_size,
            palette,
            chrome_left_x,
            has_top_right_org,
            fresh_shape_id(),
        ));
    }
    if !suppress_chrome {
        if let Some(footer_text) = footer {
            opened.presentation.slides[idx].shapes.push(slide_layout::footer_shape(
                footer_text,
                slide_size,
                palette,
                chrome_left_x,
                fresh_shape_id(),
            ));
        } else if pres_profile.footer_doc_title
            && let Some(meta) = doc_meta
        {
            let doc_footer = meta.running_doc_title();
            if !doc_footer.is_empty() {
                opened.presentation.slides[idx].shapes.push(slide_layout::footer_shape(
                    &doc_footer,
                    slide_size,
                    palette,
                    chrome_left_x,
                    fresh_shape_id(),
                ));
            }
        }
    }
    if let Some(meta) = doc_meta
        && meta.has_slide_badges()
    {
        let is_cover_slide = idx == 0;
        for (badge_id, badge_shape) in slide_layout::document_meta_badge_shapes(
            meta,
            pres_profile,
            palette,
            slide_size,
            is_cover_slide,
            fresh_shape_id,
        ) {
            opened.presentation.slides[idx].shapes.push(badge_shape);
            opened.presentation.slides[idx].shape_names.insert(
                badge_id,
                slide_layout::DOCUMENT_META_BADGE_SHAPE_NAME.to_string(),
            );
        }
    }
    if idx == 0
        && let Some(logo_path) = pres_profile.cover_logo.as_deref()
    {
        let logo_id = fresh_shape_id();
        if let Some(logo_shape) = slide_layout::cover_logo_shape(
            logo_path,
            slide_size,
            &mut opened.presentation.media,
            logo_id,
        ) {
            opened.presentation.slides[idx].shapes.push(logo_shape);
            opened.presentation.slides[idx].shape_names.insert(
                logo_id,
                slide_layout::COVER_LOGO_SHAPE_NAME.to_string(),
            );
        }
    }
    if let Some(ref label) = fm_class.label
        && effective_placement.renders_visual()
        && (!suppress_chrome || show_label_on_cover)
    {
        use crate::sensitivity::LabelPlacement;
        let bg_override = ds_class
            .and_then(|c| c.badge_bg_overrides.get(&label.level).copied());
        let font_ref = palette.body_font.as_deref();
        if matches!(
            effective_placement,
            LabelPlacement::Auto
                | LabelPlacement::Badge
                | LabelPlacement::Header
                | LabelPlacement::HeaderAndFooter
        ) {
            let badge_id = fresh_shape_id();
            opened.presentation.slides[idx].shapes.push(
                slide_layout::classification_badge_shape(
                    label,
                    slide_size,
                    font_ref,
                    bg_override,
                    badge_id,
                ),
            );
            opened.presentation.slides[idx].shape_names.insert(
                badge_id,
                slide_layout::CLASSIFICATION_BADGE_SHAPE_NAME.to_string(),
            );
        }
        if header.is_none()
            && matches!(
                effective_placement,
                LabelPlacement::Header | LabelPlacement::HeaderAndFooter
            )
        {
            let hdr_text = ds_class
                .and_then(|c| c.header_template.as_deref())
                .map(|t| label.expand_template(t))
                .or_else(|| label.format_scope_purpose_line())
                .unwrap_or_else(|| label.format_banner_text());
            if !hdr_text.trim().is_empty() {
                let hdr_id = fresh_shape_id();
                let color = bg_override.unwrap_or_else(|| label.badge_colors().bg);
                opened.presentation.slides[idx].shapes.push(
                    slide_layout::classification_banner_shape(
                        &hdr_text,
                        true,
                        slide_size,
                        font_ref,
                        color,
                        hdr_id,
                    ),
                );
                opened.presentation.slides[idx].shape_names.insert(
                    hdr_id,
                    slide_layout::CLASSIFICATION_HEADER_SHAPE_NAME.to_string(),
                );
            }
        }
        if footer.is_none()
            && matches!(
                effective_placement,
                LabelPlacement::Auto
                    | LabelPlacement::Footer
                    | LabelPlacement::HeaderAndFooter
            )
        {
            let ftr_text = ds_class
                .and_then(|c| c.footer_template.as_deref())
                .map(|t| label.expand_template(t))
                .or_else(|| {
                    if effective_placement == LabelPlacement::Footer {
                        Some(label.format_banner_text())
                    } else {
                        label.format_scope_purpose_line()
                    }
                });
            if let Some(ftr_text) = ftr_text.filter(|s| !s.trim().is_empty()) {
                let ftr_id = fresh_shape_id();
                opened.presentation.slides[idx].shapes.push(
                    slide_layout::classification_banner_shape(
                        &ftr_text,
                        false,
                        slide_size,
                        font_ref,
                        palette.muted,
                        ftr_id,
                    ),
                );
                opened.presentation.slides[idx].shape_names.insert(
                    ftr_id,
                    slide_layout::CLASSIFICATION_FOOTER_SHAPE_NAME.to_string(),
                );
            }
        }
    }
    if !suppress_chrome && let Some(page) = page {
        let page_color = text_color.or_else(|| palette.is_dark.then_some(palette.text));
        opened.presentation.slides[idx].shapes.push(marp::page_number_shape(
            page,
            slide_size,
            fresh_shape_id(),
            page_color,
        ));
    }
    if let Some(notes) = notes {
        opened.presentation.slides[idx].notes = notes;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn run_positioned_slide(
    idx: usize,
    slide_id: ibis_doc_model::SlideId,
    slide_size: EmuSize,
    body_blocks: &[&Block],
    media_remap: &HashMap<MediaId, MediaId>,
    opened: &mut Opened,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
    ds_theme: Option<&crate::design_system::DesignSystemTheme>,
    text_color: Option<Rgb>,
    notes: Option<String>,
) -> Result<(), Error> {
    enum SlideBlock<'a> {
        Text(Vec<ibis_doc_model::Paragraph>),
        Table(&'a FlowTable),
        Picture(MediaId, EmuSize, &'a ibis_doc_model::AltText),
        Chart(&'a Chart),
    }

    let mut blocks: Vec<(SlideBlock<'_>, Option<MarkdownShapePlacement>)> = Vec::new();
    for b in body_blocks {
        let mut visuals = Vec::new();
        match b {
            Block::Paragraph(p) => {
                let text = flow_paragraph_plain_text(p);
                if text.starts_with(PPTX_SHAPE_MARKER) {
                    blocks.push((SlideBlock::Text(Vec::new()), Some(parse_markdown_shape_placement(&text)?)));
                    continue;
                }
                for r in &p.runs {
                    match &r.kind {
                        FlowRunKind::Picture { media, size, look } => {
                            if let Some(&new_mid) = media_remap.get(media) {
                                visuals.push(SlideBlock::Picture(new_mid, *size, &look.alt_text));
                            }
                        }
                        FlowRunKind::Shape(shape) => {
                            match &shape.kind {
                                ShapeKind::Chart(chart) => visuals.push(SlideBlock::Chart(chart)),
                                ShapeKind::Picture(picture) => {
                                    if let Some(&media) = media_remap.get(&picture.media) {
                                        let size = EmuSize::new(shape.frame.width, shape.frame.height);
                                        visuals.push(SlideBlock::Picture(media, size, &picture.alt_text));
                                    }
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
                if visuals.is_empty()
                    && let Some(paragraph) = flow_paragraph_to_slide_paragraph(p, ds_theme, text_color)
                {
                    if let Some((SlideBlock::Text(paragraphs), _)) = blocks.last_mut() {
                        paragraphs.push(paragraph);
                    } else {
                        blocks.push((SlideBlock::Text(vec![paragraph]), None));
                    }
                }
            }
            Block::Table(tbl) => visuals.push(SlideBlock::Table(tbl)),
        }
        for visual in visuals {
            match blocks.last_mut() {
                Some((slot @ SlideBlock::Text(_), Some(placement)))
                    if matches!(&*slot, SlideBlock::Text(text) if text.is_empty())
                        && placement.auto_shape.is_none() => *slot = visual,
                _ => blocks.push((visual, None)),
            }
        }
    }

    let line_count = |paragraphs: &[ibis_doc_model::Paragraph]| -> i64 {
        paragraphs
            .iter()
            .map(|para| 1 + para.runs.iter().map(|run| run.text.matches('\n').count()).sum::<usize>())
            .sum::<usize>() as i64
    };
    let text_lines: i64 = blocks
        .iter()
        .filter_map(|(block, _)| match block {
            SlideBlock::Text(paragraphs) => Some(line_count(paragraphs)),
            _ => None,
        })
        .sum();
    let visual_count = blocks.iter().filter(|(block, placement)| {
        placement.is_none() && !matches!(block, SlideBlock::Text(_))
    }).count() as i64;

    let text_width = if visual_count > 0 { 5_100_000 } else { 10_668_000 };
    let visual_column = scale_auto_slide_frame(if text_lines == 0 {
        EmuRect::new(762_000, 1_550_000, 10_668_000, 4_750_000)
    } else {
        EmuRect::new(6_160_000, 1_550_000, 5_270_000, 4_750_000)
    }, slide_size);
    let visual_count = visual_count.max(1);
    let visual_gap = (visual_column.height / 25).min(visual_column.height / visual_count / 4);
    let visual_height = visual_column.height - visual_gap * (visual_count - 1);
    let mut used_lines = 0;
    let mut visual_index = 0;
    for (block, mut placement) in blocks {
        let before = opened.presentation.slides[idx].shapes.len();
        let visual_frame = if let Some(placement) = &placement {
            placement.frame
        } else if matches!(block, SlideBlock::Text(_)) {
            visual_column
        } else {
            let top = visual_height * visual_index / visual_count;
            visual_index += 1;
            let bottom = visual_height * visual_index / visual_count;
            EmuRect::new(
                visual_column.x, visual_column.y + top + visual_gap * (visual_index - 1),
                visual_column.width, bottom - top,
            )
        };
        match block {
            SlideBlock::Text(paragraphs) => {
                let top = 4_750_000 * used_lines / text_lines.max(1);
                used_lines += line_count(&paragraphs);
                let bottom = 4_750_000 * used_lines / text_lines.max(1);
                let frame = scale_auto_slide_frame(
                    EmuRect::new(762_000, 1_550_000 + top, text_width, bottom - top),
                    slide_size,
                );
                let mut shape = ibis_doc_model::Shape {
                    id: fresh_shape_id(),
                    frame,
                    rotation: 0,
                    flip_h: false,
                    flip_v: false,
                    kind: ShapeKind::TextBox(Default::default()),
                    floating: None,
                };
                if let Some(mut auto) = placement.as_mut().and_then(|place| place.auto_shape.take()) {
                    if !paragraphs.is_empty() {
                        auto.text = Some(ibis_doc_model::TextBody { paragraphs, ..Default::default() });
                    }
                    shape.kind = ShapeKind::Auto(auto);
                } else if let Some(body) = shape_text_body_mut(&mut shape.kind) {
                    body.paragraphs = paragraphs;
                }
                opened.presentation.slides[idx].shapes.push(shape);
            }
            SlideBlock::Table(tbl) => {
                let sid = fresh_shape_id();
                let slide_tbl = flow_table_to_slide_table(tbl, visual_frame.width, ds_theme);
                opened.presentation.slides[idx].shapes.push(ibis_doc_model::Shape {
                    id: sid,
                    frame: visual_frame,
                    rotation: 0,
                    flip_h: false,
                    flip_v: false,
                    kind: ShapeKind::Table(Box::new(slide_tbl)),
                    floating: None,
                });
            }
            SlideBlock::Picture(mid, size, alt_text) => {
                let sid = fresh_shape_id();
                let frame = fit_size_in_rect(size, visual_frame);
                if !alt_text.title.is_empty() || !alt_text.description.is_empty() {
                    opened.presentation.slides[idx]
                        .shape_alt_texts
                        .insert(sid, alt_text.clone());
                }
                opened.presentation.slides[idx].shapes.push(ibis_doc_model::Shape {
                    id: sid,
                    frame,
                    rotation: 0,
                    flip_h: false,
                    flip_v: false,
                    kind: ShapeKind::Picture(ibis_doc_model::Picture {
                        media: mid,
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
                        name: format!("Picture {}", sid.0),
                        geometry: None,
                        effects: ibis_doc_model::BlipEffects::default(),
                        tile: None,
                        fill_rect: None,
                        artistic_effect: None,
                    }),
                    floating: None,
                });
            }
            SlideBlock::Chart(src_chart) => {
                let sid = fresh_shape_id();
                let kind = infer_new_chart_kind(src_chart);
                let mut chart_shape = opened.source.new_chart_kind(
                    &opened.presentation,
                    slide_id,
                    sid,
                    visual_frame,
                    kind,
                )?;
                if let ShapeKind::Chart(cbox) = &mut chart_shape.kind {
                    let mut chart = (**cbox).clone();
                    prepare_chart_group_sizes(&mut chart, src_chart);
                    let is_mermaid = src_chart.mermaid_source.as_str().is_some();
                    let chart_data = if is_mermaid {
                        crate::save::pptx_chart_data::workbook_from_mermaid_chart(src_chart)
                    } else {
                        crate::save::pptx_chart_data::workbook_from_chart(src_chart)
                    };
                    if let Ok(chart_data) = chart_data {
                        if let Ok(wb_pres) = crate::read(&chart_data.workbook) {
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
                            apply_source_chart_formatting(&mut chart, src_chart);
                            opened.source.set_chart_data(sid, chart.clone(), chart_data);
                        }
                    }
                    chart.mermaid_source = src_chart.mermaid_source.clone();
                    *cbox = Box::new(chart);
                }
                if let ShapeKind::Chart(chart) = &chart_shape.kind
                    && let Some(source) = chart.mermaid_source.as_str()
                {
                    opened.presentation.slides[idx].shape_alt_texts.insert(
                        sid,
                        ibis_doc_model::AltText {
                            title: "__mermaid__".to_string(),
                            description: source.to_string(),
                        },
                    );
                }
                opened.presentation.slides[idx].shapes.push(chart_shape);
            }
        }
        if let Some(placement) = placement {
            let slide = &mut opened.presentation.slides[idx];
            let shape = &mut slide.shapes[before];
            if let Some(name) = placement.morph_name {
                slide.shape_names.insert(shape.id, name);
            }
            shape.frame = placement.frame;
            shape.rotation = placement.rotation;
            shape.flip_h = placement.flip_h;
            shape.flip_v = placement.flip_v;
        }
    }

    if let Some(notes) = notes {
        opened.presentation.slides[idx].notes = notes;
    }
    Ok(())
}

/// Export a PowerPoint `Presentation` to Markdown (`---`-separated slides).
pub fn export_presentation_markdown(p: &Presentation) -> String {
    let mut out = String::from("---\nmarp: true\nx-ibis-format: presentation\n");
    if let Some(preset) = marp::size_preset(p.slide_size) {
        out.push_str(&format!("size: {preset}\n"));
    }
    if let Some(label) = crate::sensitivity::SensitivityLabel::from_doc_properties(&p.properties) {
        if let Some(profile) = label.profile.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(
                "classification_profile: {}\n",
                quote_yaml_if_needed(profile)
            ));
        }
        out.push_str(&format!(
            "sensitivity: {}\n",
            quote_yaml_if_needed(&label.display_name)
        ));
        let clean_tags: Vec<String> = label
            .tags
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .map(quote_yaml_if_needed)
            .collect();
        if !clean_tags.is_empty() {
            out.push_str(&format!("classification_tags: [{}]\n", clean_tags.join(", ")));
        }
        if let Some(scope) = label.distribution_scope.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(
                "distribution_scope: {}\n",
                quote_yaml_if_needed(scope)
            ));
        }
        if let Some(purpose) = label.distribution_purpose.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(
                "distribution_purpose: {}\n",
                quote_yaml_if_needed(purpose)
            ));
        }
        if let Some(notice) = label.handling_notice.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(
                "handling_notice: {}\n",
                quote_yaml_if_needed(notice)
            ));
        }
        if let Some(owner) = label.owner.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(
                "classification_owner: {}\n",
                quote_yaml_if_needed(owner)
            ));
        }
        if let Some(contact) = label.contact.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(
                "classification_contact: {}\n",
                quote_yaml_if_needed(contact)
            ));
        }
        if let Some(until) = label.valid_until.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(
                "valid_until: {}\n",
                quote_yaml_if_needed(until)
            ));
        }
    }
    out.push_str(&format!("pptx_size: [{},{}]\n---\n\n", p.slide_size.width, p.slide_size.height));
    for (idx, slide) in p.slides.iter().enumerate() {
        if idx > 0 {
            out.push_str("\n---\n\n");
        }
        out.push_str(PPTX_SLIDE_MARKER);
        out.push_str("\n\n");
        if let Some(transition) = slide.transition.as_ref()
            && (idx == 0 || marp::needs_pptx_transition(transition))
        {
            marp::write_pptx_transition(transition, &mut out);
        }
        if let Some(transition) = p.slides.get(idx + 1).and_then(|next| next.transition.as_ref())
            && !marp::needs_pptx_transition(transition)
        {
            marp::write_transition(transition, &mut out);
        }
        if let Fill::Solid(color) = &slide.background
            && color.alpha.is_opaque() && color.rgb != Rgb::WHITE
        {
            out.push_str(&format!("<!-- _backgroundColor: #{:06X} -->\n\n", color.rgb.0));
        }
        let mut text_colors = slide.shapes.iter()
            .filter_map(|shape| shape.text_body())
            .flat_map(|body| &body.paragraphs)
            .flat_map(|paragraph| &paragraph.runs)
            .filter(|run| !run.text.trim().is_empty())
            .map(|run| if run.style.fill.is_none() { run.style.color } else { None });
        if let Some(Some(color)) = text_colors.next()
            && color != Rgb::BLACK
            && text_colors.all(|candidate| candidate == Some(color))
        {
            out.push_str(&format!("<!-- _color: #{:06X} -->\n\n", color.0));
        }
        let mut emitted_title = false;
        for shape in &slide.shapes {
            let position = out.len();
            write_markdown_shape_placement(&mut out, shape, slide.shape_names.get(&shape.id));
            match &shape.kind {
                ShapeKind::TextBox(body) | ShapeKind::Auto(ibis_doc_model::AutoShape { text: Some(body), .. }) => {
                    let mut paragraphs = body.paragraphs.as_slice();
                    if !emitted_title
                        && let Some((first, remaining)) = paragraphs.split_first()
                    {
                        let first_line: String = first.runs.iter().map(|run| run.text.as_str()).collect();
                        if !first_line.trim().is_empty() && !is_literal_diagram_fence(&first_line) {
                            out.push_str("# ");
                            out.push_str(first_line.trim());
                            out.push_str("\n\n");
                            emitted_title = true;
                            paragraphs = remaining;
                        }
                    }
                    for para in paragraphs {
                        serialize_slide_paragraph(para, &mut out);
                    }
                }
                ShapeKind::Auto(auto) if !matches!(auto.geometry, ibis_doc_model::Geometry::Formula(_)) => {}
                ShapeKind::Table(tbl) => serialize_slide_table(tbl, &mut out),
                ShapeKind::Picture(pic) => {
                    let alt = slide
                        .shape_alt_texts
                        .get(&shape.id)
                        .unwrap_or(&pic.alt_text);
                    if alt.title == "__mermaid__" {
                        write_mermaid_fence(&alt.description, &mut out);
                    } else if let Some(fence) = crate::bpmn::source_fence(&alt.title) {
                        write_named_fence(fence, &alt.description, &mut out);
                    } else if let Some((info, source)) = browser_html::source_parts(alt)
                        .or_else(|| design_spec::source_parts(alt))
                        .or_else(|| sorane_mark_bridge::source_parts(alt))
                    {
                        write_named_fence(info, source, &mut out);
                    } else if alt.title == "__plantuml__" || alt.title.starts_with("__plantuml__:") {
                        let fence = alt
                            .title
                            .strip_prefix("__plantuml__:")
                            .filter(|lang| !lang.is_empty())
                            .unwrap_or("plantuml");
                        write_named_fence(fence, &alt.description, &mut out);
                    } else if let Some(media) = p.media(pic.media) {
                        use base64::Engine as _;
                        let mime = match media.format {
                            MediaFormat::Png => "image/png",
                            MediaFormat::Jpeg => "image/jpeg",
                            MediaFormat::Gif => "image/gif",
                            MediaFormat::Webp => "image/webp",
                            MediaFormat::Svg => "image/svg+xml",
                            MediaFormat::Emf => "image/x-emf",
                            MediaFormat::Wmf => "image/x-wmf",
                            _ => "application/octet-stream",
                        };
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&media.data);
                        out.push_str(&format!("![{}](data:{mime};base64,{b64})\n\n", encode_picture_label(&alt.description)));
                    } else {
                        out.truncate(position);
                    }
                }
                ShapeKind::Chart(chart) => {
                    let from_alt = slide
                        .shape_alt_texts
                        .get(&shape.id)
                        .filter(|alt| alt.title == "__mermaid__")
                        .map(|alt| alt.description.as_str());
                    let _ = serialize_chart(chart, from_alt, &mut out);
                }
                _ => out.truncate(position),
            }
        }
        marp::write_notes(&slide.notes, &mut out);
    }
    out
}

fn serialize_slide_paragraph(para: &ibis_doc_model::Paragraph, out: &mut String) {
    let text: String = para.runs.iter().map(|r| r.text.as_str()).collect();
    if let Some(fence) = literal_diagram_fence(&text) {
        out.push_str(fence);
        out.push_str("\n\n");
        return;
    }
    if text.trim().is_empty() {
        return;
    }
    if let Some(b) = &para.bullet {
        if b.auto.is_some() {
            out.push_str("1. ");
        } else {
            out.push_str("- ");
        }
    }
    out.push_str(text.trim());
    out.push('\n');
    if para.bullet.is_none() {
        out.push('\n');
    }
}

fn split_markdown_slides(text: &str, is_marp: bool, heading_dividers: &[u8]) -> Vec<String> {
    let text = text.trim();
    let body = roundtrip::frontmatter(text).map_or(text, |(_, body)| body.trim());

    let mut chunks: Vec<String> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut has_content = false;
    let mut in_fence = None;
    let mut lines = body.lines();
    while let Some(line) = lines.next() {
        let t = line.trim();
        if is_fenced_line(t, &mut in_fence) {
            cur.push(line);
            has_content = true;
            continue;
        }
        if let Some(comment) = marp::block_comment(line, lines.clone()) {
            cur.push(line);
            cur.extend(lines.by_ref().take(comment.following_lines));
            continue;
        }
        let ruler = matches!(t, "---" | "***" | "___") || (is_marp && is_horizontal_rule(t));
        let divided_heading = has_content && parse_atx_heading(line)
            .is_some_and(|(level, _)| heading_dividers.contains(&level));
        if ruler || divided_heading {
            let joined = cur.join("\n").trim().to_string();
            if !joined.is_empty() {
                chunks.push(joined);
            }
            cur.clear();
            has_content = false;
        }
        if !ruler {
            cur.push(line);
            has_content |= !t.is_empty();
        }
    }
    let last = cur.join("\n").trim().to_string();
    if !last.is_empty() {
        chunks.push(last);
    }

    if !is_marp && chunks.len() <= 1 && !body.starts_with(PPTX_SLIDE_MARKER) {
        // Fallback: split on top-level `# ` headings if multiple exist.
        let mut h_chunks: Vec<String> = Vec::new();
        let mut h_cur: Vec<&str> = Vec::new();
        let mut in_fence = None;
        let mut lines = body.lines();
        while let Some(line) = lines.next() {
            if is_fenced_line(line.trim(), &mut in_fence) {
                h_cur.push(line);
                continue;
            }
            if let Some(comment) = marp::block_comment(line, lines.clone()) {
                h_cur.push(line);
                h_cur.extend(lines.by_ref().take(comment.following_lines));
                continue;
            }
            if line.starts_with("# ") && !h_cur.is_empty() {
                let s = h_cur.join("\n").trim().to_string();
                if !s.is_empty() {
                    h_chunks.push(s);
                }
                h_cur.clear();
            }
            h_cur.push(line);
        }
        let s = h_cur.join("\n").trim().to_string();
        if !s.is_empty() {
            h_chunks.push(s);
        }
        if h_chunks.len() > 1 {
            return h_chunks;
        }
    }

    if chunks.is_empty() {
        vec![String::new()]
    } else {
        chunks
    }
}

fn shape_text_body_mut(kind: &mut ShapeKind) -> Option<&mut ibis_doc_model::TextBody> {
    match kind {
        ShapeKind::TextBox(body) => Some(body),
        ShapeKind::Auto(auto) => {
            if auto.text.is_none() {
                auto.text = Some(ibis_doc_model::TextBody::default());
            }
            auto.text.as_mut()
        }
        _ => None,
    }
}

pub(crate) fn flow_paragraph_plain_text(p: &FlowParagraph) -> String {
    let mut out = String::new();
    for r in &p.runs {
        if let FlowRunKind::Text(t) = &r.kind {
            out.push_str(t);
        }
    }
    out
}

fn flow_paragraph_to_slide_paragraph(
    p: &FlowParagraph,
    ds_theme: Option<&crate::design_system::DesignSystemTheme>,
    text_color: Option<Rgb>,
) -> Option<ibis_doc_model::Paragraph> {
    let mut code = String::new();
    for run in &p.runs {
        match &run.kind {
            FlowRunKind::Text(text) => code.push_str(text),
            FlowRunKind::LineBreak => code.push('\n'),
            FlowRunKind::Tab => code.push('\t'),
            _ => {}
        }
    }
    if is_literal_diagram_fence(&code) {
        return Some(ibis_doc_model::Paragraph {
            runs: vec![ibis_doc_model::Run { text: code, style: Default::default() }],
            ..Default::default()
        });
    }

    let body_size = ds_theme.map_or(1800, |theme| theme.slide_body_hp);
    let body_font = ds_theme.and_then(|theme| theme.body_font.clone());
    let body_color = text_color.or_else(|| ds_theme.map(|theme| theme.text));
    let mut runs: Vec<ibis_doc_model::Run> = Vec::new();
    for r in &p.runs {
        if let FlowRunKind::Text(t) = &r.kind {
            runs.push(ibis_doc_model::Run {
                text: t.clone(),
                style: ibis_doc_model::RunStyle {
                    bold: r.format.bold,
                    italic: r.format.italic,
                    font_size: Some(body_size),
                    font: body_font.clone(),
                    color: r.format.color.or(body_color),
                    ..ibis_doc_model::RunStyle::default()
                },
            });
        }
    }
    if runs.is_empty() {
        return None;
    }
    let bullet = p.list.map(|ListRef { num_id, .. }| ibis_doc_model::Bullet {
        text: if num_id == 2 { "1.".to_string() } else { "•".to_string() },
        picture: None,
        size: 100_000,
        color: None,
        color_theme: None,
        auto: None,
        symbol: None,
        font: None,
    });
    Some(ibis_doc_model::Paragraph {
        runs,
        bullet,
        space_after: 600,
        ..ibis_doc_model::Paragraph::default()
    })
}

fn serialize_slide_table(table: &ibis_doc_model::Table, out: &mut String) {
    if table.rows.is_empty() || table.columns.is_empty() {
        return;
    }
    let columns = table.columns.len();
    let mut vertical = HashMap::new();
    for (r, row) in table.rows.iter().enumerate() {
        out.push('|');
        for c in 0..columns {
            out.push(' ');
            if (r, c) == (0, 0) && !table.style_options.first_row {
                out.push_str(PPTX_NO_TABLE_HEADER);
                out.push(' ');
            }
            if let Some(cell) = row.cells.get(c).filter(|cell| !cell.merged) {
                let text = cell.text.paragraphs.iter()
                    .map(|paragraph| paragraph.runs.iter().map(|run| run.text.as_str()).collect::<String>())
                    .collect::<Vec<_>>().join(" ");
                out.push_str(&text.trim().replace('|', "\\|").replace('\n', "<br>"));
                let span = (cell.column_span as usize).max(1).min(columns - c);
                let row_span = (cell.row_span as usize).max(1).min(table.rows.len() - r);
                if span > 1 {
                    out.push_str(&format!(" <!-- colspan:{span} -->"));
                }
                if row_span > 1 {
                    vertical.insert(c, (r + row_span, span));
                    out.push_str(" <!-- vmerge:start -->");
                }
            } else if let Some(&(end, span)) = vertical.get(&c).filter(|&&(end, _)| r < end) {
                if span > 1 {
                    out.push_str(&format!("<!-- colspan:{span} --> "));
                }
                out.push_str("<!-- vmerge:continue -->");
                if r + 1 == end {
                    vertical.remove(&c);
                }
            }
            out.push_str(" |");
        }
        out.push('\n');
        if r == 0 {
            out.push('|');
            for _ in 0..columns {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }
    out.push('\n');
}

fn flow_table_to_slide_table(
    tbl: &FlowTable,
    total_width: Emu,
    ds_theme: Option<&crate::design_system::DesignSystemTheme>,
) -> ibis_doc_model::Table {
    let cols = tbl.columns.len().max(1);
    let columns = vec![total_width / cols as i64; cols];
    let covered = ibis_doc_model::TableCell {
        text: ibis_doc_model::TextBody::default(),
        fill: Fill::None,
        borders: ibis_doc_model::CellBorders::default(),
        column_span: 1,
        row_span: 1,
        merged: true,
    };
    let mut vertical: HashMap<usize, usize> = HashMap::new();
    let mut rows: Vec<ibis_doc_model::TableRow> = Vec::new();
    for row in &tbl.rows {
        let mut cells = Vec::new();
        let mut continuing = HashMap::new();
        for cell in &row.cells {
            let column = cells.len();
            let span = cell.span.max(1);
            if cell.merge == VerticalMerge::Continue && let Some(&origin) = vertical.get(&column) {
                rows[origin].cells[column].row_span += 1;
                continuing.insert(column, origin);
                cells.extend(std::iter::repeat_n(covered.clone(), span as usize));
                continue;
            }
            if cell.merge == VerticalMerge::Start {
                continuing.insert(column, rows.len());
            }
            cells.push(ibis_doc_model::TableCell {
                text: ibis_doc_model::TextBody {
                    paragraphs: cell.blocks.iter().filter_map(|block| match block {
                        Block::Paragraph(paragraph) => flow_paragraph_to_slide_paragraph(paragraph, ds_theme, None),
                        _ => None,
                    }).collect(),
                    ..ibis_doc_model::TextBody::default()
                },
                fill: Fill::None,
                borders: ibis_doc_model::CellBorders::default(),
                column_span: span,
                row_span: 1,
                merged: false,
            });
            cells.extend(std::iter::repeat_n(covered.clone(), (span - 1) as usize));
        }
        rows.push(ibis_doc_model::TableRow { height: 370_840, cells, source: None });
        vertical = continuing;
    }
    ibis_doc_model::Table {
        columns,
        rows,
        column_sources: Vec::new(),
        style_options: ibis_doc_model::TableStyleOptions {
            first_row: tbl.rows.first().is_some_and(|row| row.header),
            ..Default::default()
        },
        style_id: None,
        right_to_left: false,
    }
}

fn fit_size_in_rect(size: EmuSize, rect: EmuRect) -> EmuRect {
    let w = size.width.max(1);
    let h = size.height.max(1);
    let rw = rect.width.max(1);
    let rh = rect.height.max(1);
    let scale = (rw as f64 / w as f64).min(rh as f64 / h as f64).min(1.0);
    let fw = (w as f64 * scale) as i64;
    let fh = (h as f64 * scale) as i64;
    EmuRect::new(
        rect.x + (rw - fw) / 2,
        rect.y + (rh - fh) / 2,
        fw,
        fh,
    )
}

#[cfg(test)]
mod tests;
