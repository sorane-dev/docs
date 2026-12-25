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

mod document_template;
mod design_spec;
mod marp;
mod metafile_preview;

pub use crate::markdown_source_map::{
    MarkdownBlockSpan, MarkdownSourceMap, patch_markdown_from_visual_edit,
    try_patch_markdown_from_visual_edit,
};
mod fence_routing;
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
    AiMarkdownDocument, AiMarkdownExportOptions, AiMarkdownOptions, AppliedFix, Audience,
    ChartSeriesSpec, ChartSpec, CriticChange, CriticChangeKind, DocumentSourceMap,
    EditionContainerMode, ExtensionFenceSpec, FenceBlock, FenceBlockDocument, FenceCapabilities,
    FenceCellTone, FenceDocumentMode, FenceInline, FenceOutputKind, FenceTableAlign,
    FenceTableCell, FixReport, LintIssue, LintProfile, LintReport, LintSeverity, LintSummary,
    LlmsEntry, LlmsExportOutput, LlmsOptions, ManualProfile, MarkdownHtmlOptions,
    MarkdownHtmlOutput, PublicationConfig, PublicationEntry, PublicationSelectionOptions,
    RuleLevel, SourceBlock, SourceBlockKind, SpecDiffReport, SpecGraph, TypesettingFont,
    TypesettingGrid, TypesettingProfile, TypesettingSettings, TypstExportOptions, WritingMode,
    build_markdown_source_map, build_markdown_spec_graph, detect_lint_profile,
    diff_markdown_specs, estimate_markdown_tokens, export_ai_markdown_document,
    export_directory_llms_txt, export_entries_llms_txt, export_markdown_chunks_json,
    export_markdown_chunks_jsonl, export_markdown_to_html, export_markdown_typst,
    export_markdown_webpub_manifest, extension_fence_specs, extract_markdown_critic_markup,
    fix_markdown_lint, lint_markdown_sarif, lint_markdown_with_profile, lookup_extension_fence_spec,
    render_markdown_to_html, select_publication_markdown, select_publication_markdown_with_options,
    unified_fence_capabilities,
};
pub mod roundtrip;

/// What a picture held in the text itself (a `data:` URI; a picture of a book, which the EPUB reader writes as one) is taken as, or `None` when it is refused (K0188 T10): a raster's
/// bytes have to start as one, and the size they declare has to be inside `image_limit`. The size is the one the decoders would read, or the one in the header when they cannot read it.
/// One that declares no size at all is kept, as a picture in a .docx is (`image_limit::bytes_within`): no decoder here makes pixels of it, and the saved document still has the picture
/// for a program that can.
pub(crate) fn embedded_image_format(bytes: &[u8], format: MediaFormat) -> Option<MediaFormat> {
    if !matches!(format, MediaFormat::Png | MediaFormat::Jpeg | MediaFormat::Gif | MediaFormat::Bmp | MediaFormat::Webp) {
        return Some(format);
    }
    let sniffed = crate::eml_fetch::sniff_raster_media_format(bytes)?;
    let size = crate::image_limit::declared_size(bytes).or_else(|| infer_image_dimensions_px(bytes, sniffed));
    // K0298: the one gate: over the limit is kept when the data can fill its size (it is read shrunk when it is shown).
    size.is_none_or(|(w, h)| crate::image_limit::within(w, h) || crate::image_limit::readable_size(bytes).is_some()).then_some(sniffed)
}

/// ASCII case-insensitive substring check without allocating a lowercase copy.
fn contains_ascii_case_insensitive(haystack: &str, needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    haystack
        .as_bytes()
        .windows(needle_lower.len())
        .any(|w| w.iter().zip(needle_lower).all(|(&a, &b)| a.to_ascii_lowercase() == b))
}

/// Parse an SVG XML document safely (rejecting NUL bytes and `<!ENTITY` declarations, allowing benign
/// `<!DOCTYPE svg PUBLIC ...>` headers found in standard vector editors without network fetches).
pub(crate) fn parse_safe_svg_xml(bytes: &[u8]) -> Option<roxmltree::Document<'_>> {
    if bytes.is_empty() || bytes.contains(&0) {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let trimmed = text.strip_prefix('\u{FEFF}').unwrap_or(text).trim_start();
    if !trimmed.starts_with('<') {
        return None;
    }
    if contains_ascii_case_insensitive(trimmed, b"<!entity") {
        return None;
    }
    let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(trimmed, opts).ok()?;
    if doc.root_element().tag_name().name() != "svg" {
        return None;
    }
    Some(doc)
}

/// `line` without the attributes a block ends with (`{#anchor align=center}`), for a reader that wants its text alone.
pub fn without_block_attrs(line: &str) -> &str {
    strip_trailing_block_attrs(line).0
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
    EMU_PER_PX, EmphasisMark, Emu, EmuRect, EmuSize, ExternalResourceRef, Fill, FlowAlign,
    FlowBorder, FlowCell, FlowDocument, FlowParagraph, FlowPos, FlowRow, FlowRun, FlowRunKind,
    FlowRunStyle, FlowStyle, FlowStyles, FlowTable, Grouping, LabelPosition, LegendPosition,
    LineHeight, LineNumberRestart, LineNumbers, Link, ListRef, Media, MediaFormat, MediaId, Note,
    Number, PageSetup, ParaFormat, ParagraphSpacingPreset, PictureLook, Presentation, Revision,
    RevisionKind, Rgb, RowHeight, RubyAlign, RunFormat, Series, Shape, ShapeId, ShapeKind, Side,
    StyleKind, StyleSetPreset, TableLook, TableStyleRef, UnitlessLength, VerticalMerge,
    VerticalPosition, Watermark, parse_length_emu,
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
    open_markdown_file_for_locale(data, base_dir, "ja")
}

/// As [`open_markdown_file`], with the non-Marp document base tailored to UI `locale` (#434).
pub fn open_markdown_file_for_locale(data: Vec<u8>, base_dir: Option<&std::path::Path>, locale: &str) -> Result<Opened, Error> {
    if crate::marp::is_marp(&data) {
        return crate::marp::open(&data, base_dir);
    }
    // The file as it is, for the source pane and a save that writes it back unchanged (K0282). Only a Markdown file keeps it: what other
    // formats make into Markdown to open (DICOM, FHIR, EPUB, Lawtext...) goes through `open_markdown` and has no Markdown file behind it.
    let raw = std::str::from_utf8(&data).ok().map(str::to_owned);
    let mut opened = open_markdown_with_base_dir_for_locale(data, base_dir, locale)?;
    if let Some(raw) = raw {
        opened.source.set_raw_markdown(raw);
    }
    crate::apply_pageless_default_view(&mut opened);
    Ok(opened)
}

/// Open a Markdown document with a `.docx`-backed [`crate::Source`] so it can be edited and saved
/// either back to `.md` or directly to `.docx` (preserving native charts, math, tables, footnotes, comments, and page setup).
pub fn open_markdown(data: Vec<u8>) -> Result<Opened, Error> {
    open_markdown_with_base_dir_for_locale(data, None, "ja")
}

/// As [`open_markdown`], with the blank document base tailored to UI `locale` (#434).
pub fn open_markdown_for_locale(data: Vec<u8>, locale: &str) -> Result<Opened, Error> {
    open_markdown_with_base_dir_for_locale(data, None, locale)
}

/// Open a Markdown document resolving relative image paths against `base_dir` (when provided).
pub fn open_markdown_with_base_dir(data: Vec<u8>, base_dir: Option<&std::path::Path>) -> Result<Opened, Error> {
    open_markdown_with_design_system_dirs(data, base_dir, None)
}

/// Open a Markdown document resolving relative image paths against `base_dir`, using the blank
/// document base for UI `locale` (#434).
pub fn open_markdown_with_base_dir_for_locale(
    data: Vec<u8>,
    base_dir: Option<&std::path::Path>,
    locale: &str,
) -> Result<Opened, Error> {
    open_markdown_flow_for_locale(data, base_dir, None, MarkdownTarget::Document, locale)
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

    // Pass A: Sorane <kbd> keycaps and training-manual blocks (:::answer / :::instructor-only with manual_profile).
    // Standard OSS alert containers (:::info/tip/warning/danger/caution/note/message),
    // BibTeX citations, and Quarto cross-references are handled upstream by `ext::preprocess_markdown`.
    {
        let cur = owned.as_deref().unwrap_or(raw_text);
        if cur.contains("<kbd>") || cur.contains(":::answer") || cur.contains(":::instructor-only") {
            let profile = extract_simple_frontmatter_str(cur, "manual_profile");
            let res = oss_manual::normalize_markdown_dialects(cur, profile.as_deref());
            if res.keycaps_converted > 0 || res.training_blocks_processed > 0 {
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
    open_markdown_flow_for_locale(data, base_dir, system_design_systems_dir, target, "ja")
}

fn open_markdown_flow_for_locale(
    data: Vec<u8>,
    base_dir: Option<&std::path::Path>,
    system_design_systems_dir: Option<&std::path::Path>,
    target: MarkdownTarget,
    locale: &str,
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
        None => crate::blank::blank_markdown_file_for_locale(locale)?,
    };
    let mut opened = crate::save::open_blank_for_import(base_bytes)?;
    let baseline_pres = opened.presentation.clone();
    let mut doc = (**opened
        .presentation
        .flow
        .as_ref()
        .ok_or_else(|| Error::new("白紙文書を開けません"))?)
    .clone();

    let mut media_list: Vec<Media> = opened.presentation.media.clone();
    let mut external_resources: Vec<ExternalResourceRef> = Vec::new();
    let (source_map, ds_theme) = parse_markdown_into(
        text,
        &mut doc,
        &mut media_list,
        &mut external_resources,
        Some(&opened.source),
        Some(&baseline_pres),
        base_dir,
        system_design_systems_dir,
        target,
    )?;

    let page_size = doc.page.size;
    let document = Arc::new(doc);
    opened.presentation.media = media_list;
    opened.presentation.external_resources = external_resources;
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
    let opened = crate::save::open(crate::blank::blank_markdown_file()?)?;
    let fallback_baseline = opened.presentation;
    let mut doc = (**fallback_baseline
        .flow
        .as_ref()
        .ok_or_else(|| Error::new("白紙文書を開けません"))?)
    .clone();
    doc.view_mode = current_doc.view_mode;
    doc.interaction_mode = current_doc.interaction_mode;

    let mut external_resources: Vec<ExternalResourceRef> = Vec::new();
    let (source_map, _) = parse_markdown_into(
        text,
        &mut doc,
        media,
        &mut external_resources,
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
    let existing_callouts = callout::decode_callout_metas(doc);
    let next_callout_id = existing_callouts.keys().copied().max().unwrap_or(0) + 1;
    let callout_defs = callout::get_custom_text_prop(doc, callout::FRONTMATTER_CUSTOM_PROP)
        .map(callout::parse_x_ibis_blocks)
        .unwrap_or_default();
    let mut ctx = ParseContext {
        target: MarkdownTarget::Document,
        section_default_direction: doc.page.direction,
        page: doc.page,
        pending_plantuml: HashMap::new(),
        next_id: doc.new_id().max(10),
        next_shape_id: doc.new_shape_id().max(10),
        next_media_id: media.iter().map(|m| m.id.0).max().unwrap_or(0) + 1,
        next_comment_id: doc.comments.iter().map(|c| c.id).max().unwrap_or(0) + 1,
        next_callout_id,
        styles: (*doc.styles).clone(),
        bullet_num_id: None,
        ordered_num_id: None,
        markdown_links: HashMap::new(),
        reference_images: HashMap::new(),
        footnote_ids: HashMap::new(),
        footnote_order: Vec::new(),
        next_footnote_id: 1,
        defined_footnote_labels: None,
        comments: Vec::new(),
        callout_defs,
        callouts: Vec::new(),
        policy_titles: None,
        gov_cabinet: false,
        indent_paragraphs: None,
        hanging_indent: None,
        cover: false,
        doc_date: None,
        has_explicit_footer: false,
        media,
        external_resources: None,
        source: None,
        baseline_pres: None,
        base_dir: None,
        sorane_mark_theme: None,
        auto_width_tables: std::collections::HashSet::new(),
    };
    let mut footnote_defs: HashMap<String, String> = HashMap::new();
    let text = collect_markdown_links(text, &mut ctx);
    let mut blocks = parse_blocks(&text, &mut ctx, &mut footnote_defs)?;
    if !ctx.callouts.is_empty() {
        let mut all_callouts: Vec<callout::CalloutMeta> = existing_callouts.into_values().collect();
        all_callouts.extend(ctx.callouts);
        all_callouts.sort_by_key(|m| m.id);
        callout::set_custom_text_prop(
            doc,
            callout::CALLOUTS_CUSTOM_PROP,
            callout::encode_callout_metas(&all_callouts),
        );
    }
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
    let callout_map = callout::decode_callout_metas(doc);
    serialize_body_blocks(
        blocks,
        doc,
        media,
        &comments_by_id,
        &callout_map,
        &mut out,
        &mut Vec::new(),
        false,
        None,
        0,
    );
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


mod anchors;
mod callout;
mod ext;
mod frontmatter;
mod guard;
mod hidden;
mod html;
pub use html::IMG_FALLBACK_COLOR;
mod migrate;

/// Fetch an external HTTP(S) image referenced by a Markdown `<img src="https://...">` using the shared
/// `eml_fetch` safety pipeline (SSRF protection, per-hop redirect validation, size/MIME/pixel-limit guards; K0188 R5-6 / T12).
pub fn fetch_markdown_external_image_with_transport(
    url: &str,
    limits: crate::eml_fetch::FetchLimits,
    transport: &dyn crate::eml_fetch::HttpHopTransport,
) -> Result<crate::eml_fetch::FetchedImage, String> {
    let normalized = html::normalize_external_img_url(url)
        .ok_or_else(|| format!("unsupported external image URL scheme: {url}"))?;
    crate::eml_fetch::fetch_external_image_with_transport(&normalized, limits, transport)
}

pub use migrate::{
    ExportedAsset, MarkdownCompareOptions, StructuredMarkdownOptions, StructuredMarkdownOutput,
    StructuredMarkdownReport, TrackChangesMode, compare_markdown_to_docx,
    export_structured_markdown,
};

mod block_parser;
mod chart;
mod inline_parser;
mod parser;
mod pipe_table;
mod pptx;
mod serializer;

#[allow(unused_imports)]
use block_parser::*;
#[allow(unused_imports)]
use chart::*;
#[allow(unused_imports)]
use frontmatter::*;
#[allow(unused_imports)]
use inline_parser::*;
#[allow(unused_imports)]
use parser::*;
#[allow(unused_imports)]
use pipe_table::*;
#[allow(unused_imports)]
use pptx::*;
#[allow(unused_imports)]
use serializer::*;

pub use parser::guideline_toc_entries;
pub use pipe_table::split_table_row;
pub use pptx::{
    export_presentation_markdown, open_markdown_presentation,
    open_markdown_presentation_with_base_dir, open_markdown_presentation_with_design_system_dirs,
    open_markdown_presentation_with_in_memory_assets,
};
pub use serializer::{
    apply_ai_edit, apply_ai_edit_with_receipt, diagnose_presentation_layout,
    document_markdown_source_diagnostics, export_ai_document, export_ai_presentation,
    export_ai_source, export_ai_workbook, export_markdown, export_markdown_with_source_map,
    locate_ai_paragraph, locate_ai_source, preview_ai_edit, workbook_markdown_omissions,
};
pub(crate) use inline_parser::{encode_base64, infer_image_dimensions_px, load_image_file};
pub(crate) use pipe_table::{
    NESTED_TABLE_END, NESTED_TABLE_START, PPTX_NO_TABLE_HEADER, TABLE_BOOKMARK_MARKER,
};
pub(crate) use pptx::flow_paragraph_plain_text;
pub(crate) use serializer::write_named_fence;

#[cfg(test)]
mod tests;

/// The HTML of a Markdown text with whitespace outside `<pre>` made one space: what the CommonMark guard and the CommonMark test compare.
#[doc(hidden)]
pub fn normalised_html(markdown: &str) -> String {
    guard::normalised_html(markdown)
}

#[cfg(test)]
mod k0282_raw_source_tests {
    /// K0282: a Markdown file keeps its bytes as they are (the BOM and the line ends included) for the source pane; what another format makes
    /// into Markdown to open (`open_markdown`: DICOM, FHIR, EPUB, Lawtext) has no Markdown file behind it and keeps none.
    #[test]
    fn only_a_markdown_file_keeps_its_text() {
        let file = "\u{feff}# 見出し\r\n\r\n本文 **太字**\r\n";
        let opened = super::open_markdown_file(file.as_bytes().to_vec(), None).unwrap();
        assert_eq!(opened.source.raw_markdown(), Some(file));
        let made = super::open_markdown(file.as_bytes().to_vec()).unwrap();
        assert_eq!(made.source.raw_markdown(), None);
    }
}
