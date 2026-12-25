// SPDX-License-Identifier: AGPL-3.0-only
use super::*;

// ============================================================================
// Parser implementation
// ============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MarkdownTarget {
    Document,
    Presentation,
}


pub(super) struct ParseContext<'a> {
    pub(super) target: MarkdownTarget,
    pub(super) section_default_direction: CellDirection,
    pub(super) page: PageSetup,
    pub(super) pending_plantuml: HashMap<u32, PendingPlantUml>,
    pub(super) next_id: u32,
    pub(super) next_shape_id: u64,
    pub(super) next_media_id: u64,
    pub(super) next_comment_id: u32,
    pub(super) next_callout_id: u32,
    pub(super) styles: FlowStyles,
    pub(super) bullet_num_id: Option<u32>,
    pub(super) ordered_num_id: Option<u32>,
    pub(super) markdown_links: HashMap<String, Vec<MarkdownLink>>,
    pub(super) reference_images: HashMap<String, Vec<MarkdownReferenceImage>>,
    pub(super) footnote_ids: HashMap<String, u32>,
    pub(super) footnote_order: Vec<(String, u32)>,
    pub(super) next_footnote_id: u32,
    pub(super) defined_footnote_labels: Option<std::collections::HashSet<String>>,
    pub(super) comments: Vec<Comment>,
    pub(super) callout_defs: HashMap<String, callout::CalloutDef>,
    pub(super) callouts: Vec<callout::CalloutMeta>,
    pub(super) policy_titles: Option<Box<HashMap<String, String>>>,
    pub(super) gov_cabinet: bool,
    pub(super) indent_paragraphs: Option<bool>,
    pub(super) hanging_indent: Option<bool>,
    pub(super) cover: bool,
    pub(super) doc_date: Option<String>,
    pub(super) has_explicit_footer: bool,
    pub(super) media: &'a mut Vec<Media>,
    pub(super) external_resources: Option<&'a mut Vec<ExternalResourceRef>>,
    pub(super) source: Option<&'a crate::Source>,
    pub(super) baseline_pres: Option<&'a Presentation>,
    pub(super) base_dir: Option<&'a std::path::Path>,
    pub(super) sorane_mark_theme: Option<sorane_mark::Theme>,
    pub(super) auto_width_tables: std::collections::HashSet<u32>,
}

impl<'a> ParseContext<'a> {
    pub(super) fn fresh_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub(super) fn fresh_shape_id(&mut self) -> ShapeId {
        let id = self.next_shape_id;
        self.next_shape_id += 1;
        ShapeId(id)
    }

    pub(super) fn fresh_media_id(&mut self) -> MediaId {
        let id = self.next_media_id;
        self.next_media_id += 1;
        MediaId(id)
    }

    pub(super) fn fresh_comment_id(&mut self) -> u32 {
        let id = self.next_comment_id;
        self.next_comment_id += 1;
        id
    }

    pub(super) fn fresh_callout_id(&mut self) -> u32 {
        let id = self.next_callout_id;
        self.next_callout_id += 1;
        id
    }

    pub(super) fn ensure_callout_body_style(&mut self, tone: callout::CalloutTone, depth: u8, list_level: Option<u8>) -> String {
        let id = callout::body_style_id(tone, depth, list_level);
        if !self.styles.styles.contains_key(&id) {
            let list_indent = list_level.map_or(0, |lvl| (lvl as i64 + 1) * 18 * EMU_PER_PT);
            let para = ParaFormat {
                left: Some(14 * EMU_PER_PT * depth as i64 + list_indent),
                before: Some(4 * EMU_PER_PT),
                after: Some(4 * EMU_PER_PT),
                shading: Some(Some(tone.bg())),
                borders: [None, None, None, Some(Some(tone.left_border()))],
                ..ParaFormat::default()
            };
            let style = callout::make_callout_style(
                format!("Markdown Callout Body {} D{}", tone.slug(), depth),
                self.styles.default_paragraph.clone(),
                None,
                para,
                RunFormat::default(),
            );
            self.styles.styles.insert(id.clone(), style);
        }
        id
    }

    pub(super) fn ensure_callout_title_style(&mut self, tone: callout::CalloutTone, depth: u8, list_level: Option<u8>) -> String {
        let body_id = self.ensure_callout_body_style(tone, depth, list_level);
        let id = callout::title_style_id(tone, depth, list_level);
        if !self.styles.styles.contains_key(&id) {
            let list_indent = list_level.map_or(0, |lvl| (lvl as i64 + 1) * 18 * EMU_PER_PT);
            let para = ParaFormat {
                left: Some(14 * EMU_PER_PT * depth as i64 + list_indent),
                before: Some(4 * EMU_PER_PT),
                after: Some(4 * EMU_PER_PT),
                shading: Some(Some(tone.bg())),
                borders: [None, None, None, Some(Some(tone.left_border()))],
                ..ParaFormat::default()
            };
            let run = RunFormat {
                bold: Some(true),
                color: Some(tone.accent()),
                ..RunFormat::default()
            };
            let style = callout::make_callout_style(
                format!("Markdown Callout Title {} D{}", tone.slug(), depth),
                self.styles.default_paragraph.clone(),
                Some(body_id),
                para,
                run,
            );
            self.styles.styles.insert(id.clone(), style);
        }
        id
    }

    pub(super) fn ensure_callout_list_style(&mut self, tone: callout::CalloutTone, depth: u8, loose: bool, list_level: Option<u8>) -> String {
        let id = callout::list_style_id(tone, depth, loose, list_level);
        if !self.styles.styles.contains_key(&id) {
            let list_indent = list_level.map_or(0, |lvl| (lvl as i64 + 1) * 18 * EMU_PER_PT);
            let para = ParaFormat {
                left: Some(14 * EMU_PER_PT * depth as i64 + list_indent),
                contextual_spacing: (!loose).then_some(true),
                after: loose.then_some(LOOSE_SPACE_AFTER),
                shading: Some(Some(tone.bg())),
                borders: [None, None, None, Some(Some(tone.left_border()))],
                ..ParaFormat::default()
            };
            let style = callout::make_callout_style(
                format!("Markdown Callout List {}{} D{}", tone.slug(), if loose { " Loose" } else { "" }, depth),
                self.styles.default_paragraph.clone(),
                None,
                para,
                RunFormat::default(),
            );
            self.styles.styles.insert(id.clone(), style);
        }
        id
    }

    pub(super) fn ensure_callout_heading_style(&mut self, heading_level: u8, tone: callout::CalloutTone, depth: u8, list_level: Option<u8>) -> String {
        let base_heading = self.ensure_heading_style(heading_level);
        let id = callout::heading_style_id(heading_level, tone, depth, list_level);
        if !self.styles.styles.contains_key(&id) {
            let list_indent = list_level.map_or(0, |lvl| (lvl as i64 + 1) * 18 * EMU_PER_PT);
            let para = ParaFormat {
                left: Some(14 * EMU_PER_PT * depth as i64 + list_indent),
                shading: Some(Some(tone.bg())),
                borders: [None, None, None, Some(Some(tone.left_border()))],
                ..ParaFormat::default()
            };
            let style = callout::make_callout_style(
                format!("Markdown Callout H{} {} D{}", heading_level, tone.slug(), depth),
                Some(base_heading),
                Some(self.ensure_callout_body_style(tone, depth, list_level)),
                para,
                RunFormat::default(),
            );
            self.styles.styles.insert(id.clone(), style);
        }
        id
    }

    pub(super) fn ensure_callout_code_style(&mut self, depth: u8, lang_base: Option<&str>) -> String {
        let (id, based_on) = match lang_base {
            Some(base) => (format!("MarkdownCalloutCode_{base}_D{depth}"), Some(base.to_string())),
            None => (callout::code_style_id(depth), self.styles.default_paragraph.clone()),
        };
        if !self.styles.styles.contains_key(&id) {
            let style = callout::make_callout_style(
                format!("Markdown Callout Code D{depth}"),
                based_on,
                None,
                ParaFormat::default(),
                RunFormat::default(),
            );
            self.styles.styles.insert(id.clone(), style);
        }
        id
    }

    pub(super) fn ensure_callout_quote_style(&mut self, depth: u8) -> String {
        let id = callout::quote_style_id(depth);
        if !self.styles.styles.contains_key(&id) {
            let style = callout::make_callout_style(
                format!("Markdown Callout Quote D{depth}"),
                self.styles.default_paragraph.clone(),
                None,
                ParaFormat::default(),
                RunFormat::default(),
            );
            self.styles.styles.insert(id.clone(), style);
        }
        id
    }

    pub(super) fn ensure_callout_table_cell_style(&mut self, depth: u8) -> String {
        let base = self.ensure_table_cell_style();
        let id = callout::table_cell_style_id(depth);
        if !self.styles.styles.contains_key(&id) {
            let style = callout::make_callout_style(
                format!("Markdown Callout Table Cell D{depth}"),
                Some(base),
                None,
                ParaFormat { before: Some(0), after: Some(0), ..ParaFormat::default() },
                RunFormat::default(),
            );
            self.styles.styles.insert(id.clone(), style);
        }
        id
    }

    pub(super) fn ensure_callout_table_header_cell_style(&mut self, depth: u8) -> String {
        let base = self.ensure_callout_table_cell_style(depth);
        let id = callout::table_header_cell_style_id(depth);
        if !self.styles.styles.contains_key(&id) {
            let style = callout::make_callout_style(
                format!("Markdown Callout Table Header Cell D{depth}"),
                Some(base),
                None,
                ParaFormat { before: Some(0), after: Some(0), ..ParaFormat::default() },
                RunFormat { bold: Some(true), ..RunFormat::default() },
            );
            self.styles.styles.insert(id.clone(), style);
        }
        id
    }

    pub(super) fn ensure_callout_list_continue_style(&mut self, tone: callout::CalloutTone, depth: u8, inner_level: u8, loose: bool, list_level: Option<u8>) -> String {
        let id = callout::list_continue_style_id(tone, depth, inner_level, loose);
        if !self.styles.styles.contains_key(&id) {
            let list_indent = list_level.map_or(0, |lvl| (lvl as i64 + 1) * 18 * EMU_PER_PT);
            let para = ParaFormat {
                left: Some(14 * EMU_PER_PT * depth as i64 + list_indent + (inner_level as i64 + 1) * 18 * EMU_PER_PT),
                after: loose.then_some(LOOSE_SPACE_AFTER),
                shading: Some(Some(tone.bg())),
                borders: [None, None, None, Some(Some(tone.left_border()))],
                ..ParaFormat::default()
            };
            let style = callout::make_callout_style(
                format!("Markdown Callout Cont {} {}{} D{}", inner_level, tone.slug(), if loose { " Loose" } else { "" }, depth),
                self.styles.default_paragraph.clone(),
                None,
                para,
                RunFormat::default(),
            );
            self.styles.styles.insert(id.clone(), style);
        }
        id
    }

    pub(super) fn ensure_list_continue_style(&mut self, level: u8, loose: bool) -> String {
        let level = level.min(4);
        let mut id = if level == 0 { "ListContinue".to_string() } else { format!("ListContinue{}", level + 1) };
        let mut name = if level == 0 { LIST_CONTINUE_NAME.to_string() } else { format!("{LIST_CONTINUE_NAME} {}", level + 1) };
        if loose {
            id.push_str("Loose");
            name.push_str(LOOSE_SUFFIX);
        }
        let para = ParaFormat { left: Some((level as i64 + 1) * 18 * EMU_PER_PT), after: loose.then_some(LOOSE_SPACE_AFTER), ..ParaFormat::default() };
        self.ensure_own_paragraph_style(&id, &name, para)
    }

    pub(super) fn ensure_heading_style(&mut self, level: u8) -> String {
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
    pub(super) fn ensure_source_style(&mut self) -> String {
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

    /// Table style tagging HTML `<table>` elements so they survive `.docx` reload cleanly (K0188 R5-8 / T38).
    pub(super) fn ensure_html_table_style(&mut self) -> String {
        const ID: &str = html::HTML_TABLE_STYLE_ID;
        if !self.styles.styles.contains_key(ID) {
            let style = FlowStyle {
                name: "Markdown HTML Table".to_string(),
                kind: StyleKind::Table,
                based_on: Some("TableNormal".to_string()),
                next: None,
                quick: false,
                ui_priority: None,
                auto_update: false,
                conditional: Vec::new(),
                num_id: None,
                para: ParaFormat::default(),
                run: RunFormat::default(),
            };
            self.styles.styles.insert(ID.to_string(), style);
        }
        ID.to_string()
    }

    /// A paragraph style of this reader's own, based on Normal with `para` over it: made when first needed. Not among the quick styles.
    pub(super) fn ensure_own_paragraph_style(&mut self, id: &str, name: &str, para: ParaFormat) -> String {
        if !self.styles.styles.contains_key(id) {
            let style = FlowStyle {
                name: name.to_string(),
                kind: StyleKind::Paragraph,
                based_on: self.styles.default_paragraph.clone(),
                next: None,
                quick: false,
                ui_priority: Some(99),
                auto_update: false,
                conditional: Vec::new(),
                num_id: None,
                para,
                run: RunFormat::default(),
            };
            self.styles.styles.insert(id.to_string(), style);
        }
        id.to_string()
    }

    /// The style of an item of a tight list (no blank lines between its items), `Markdown List Item` (K0272 D3).
    pub(super) fn ensure_tight_list_item_style(&mut self) -> String {
        self.ensure_own_paragraph_style(
            ibis_doc_model::flow::MARKDOWN_LIST_ITEM_STYLE,
            "Markdown List Item",
            ParaFormat { contextual_spacing: Some(true), ..ParaFormat::default() },
        )
    }

    /// The style of the paragraphs in the cells of a table (`Markdown Table Cell`, K0272 D2).
    pub(crate) fn ensure_table_cell_style(&mut self) -> String {
        self.ensure_own_paragraph_style(
            ibis_doc_model::flow::MARKDOWN_TABLE_CELL_STYLE,
            "Markdown Table Cell",
            ParaFormat { before: Some(0), after: Some(0), ..ParaFormat::default() },
        )
    }

    /// The style of a list item of a loose list (blank lines between its items), `Markdown Loose Item`.
    pub(super) fn ensure_loose_item_style(&mut self) -> String {
        self.ensure_own_paragraph_style(
            "MarkdownLooseItem",
            LOOSE_ITEM_STYLE_NAME,
            ParaFormat { after: Some(LOOSE_SPACE_AFTER), ..ParaFormat::default() },
        )
    }

    pub(super) fn code_language_style(&mut self, info: &str) -> Option<String> {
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

    pub(super) fn ensure_bullet_list(&mut self) -> u32 {
        if let Some(id) = self.bullet_num_id {
            return id;
        }
        let (numbering, num_id) = self.styles.numbering.with_new_list(true);
        self.styles.numbering = numbering;
        self.bullet_num_id = Some(num_id);
        num_id
    }

    pub(super) fn ensure_ordered_list(&mut self) -> u32 {
        if let Some(id) = self.ordered_num_id {
            return id;
        }
        let (numbering, num_id) = self.styles.numbering.with_new_list(false);
        self.styles.numbering = numbering;
        self.ordered_num_id = Some(num_id);
        num_id
    }

    pub(super) fn ordered_list_for(&mut self, item: &ListMarker<'_>, blocks: &[Block]) -> u32 {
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

    pub(super) fn new_quoted_list(&mut self, spec: QuotedList) -> u32 {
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

    pub(super) fn footnote_id_for(&mut self, label: &str) -> u32 {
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

pub(super) fn parse_markdown_into(
    text: &str,
    doc: &mut FlowDocument,
    media: &mut Vec<Media>,
    external_resources: &mut Vec<ExternalResourceRef>,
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
    let frontmatter_meta = frontmatter.as_ref().filter(|f| !f.damaged).map(|f| f.metadata);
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
        next_callout_id: 1,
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
        callout_defs: HashMap::new(),
        callouts: Vec::new(),
        policy_titles: None,
        gov_cabinet: false,
        indent_paragraphs: None,
        hanging_indent: None,
        cover: false,
        doc_date: None,
        has_explicit_footer: false,
        media,
        external_resources: Some(external_resources),
        source,
        baseline_pres,
        base_dir,
        sorane_mark_theme: if frontmatter.as_ref().is_some_and(|frame| frame.damaged) {
            None
        } else {
            sorane_mark_bridge::load_theme_for_source(trimmed_start, base_dir, system_design_systems_dir)
        },
        auto_width_tables: std::collections::HashSet::new(),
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
                let body_has_cjk = document_template::contains_cjk_char(body_text);
                document_template::apply_page_and_styles(&meta, theme, doc, &mut ctx.styles, body_has_cjk);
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
    // Preprocess #421 extended Markdown conventions (fast guard returns Cow::Borrowed on plain CommonMark).
    let ext_preprocessed = ext::preprocess_markdown(body_text, frontmatter_meta, base_dir);
    let body_text = ext_preprocessed.as_ref();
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
    if !ctx.callouts.is_empty() {
        callout::set_custom_text_prop(
            doc,
            callout::CALLOUTS_CUSTOM_PROP,
            callout::encode_callout_metas(&ctx.callouts),
        );
    }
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

    adjust_auto_width_tables_by_section(&mut blocks, &doc.page, &ctx.auto_width_tables);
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
pub(super) const PENDING_MYST_REFERENCE: &str = "\0myst-ref:";

pub(super) fn resolve_myst_references(blocks: &mut [Block], targets: &HashMap<String, usize>) {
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
pub(super) fn is_loose_paragraph(styles: &FlowStyles, p: &FlowParagraph) -> bool {
    if p.style.as_deref().is_some_and(callout::is_callout_loose_style_id) {
        return true;
    }
    p.style.as_deref().and_then(|id| styles.styles.get(id)).is_some_and(|s| s.name == LOOSE_ITEM_STYLE_NAME || (s.name.starts_with(LIST_CONTINUE_NAME) && s.name.ends_with(LOOSE_SUFFIX)))
}

/// The name of the paragraph style of a block kept as source.
const SOURCE_STYLE_NAME: &str = "Markdown Source";
pub(super) const SOURCE_STYLE_ID: &str = "MarkdownSource";

/// A paragraph that holds Markdown source as it was written (lines as line breaks), shown in the source style and written back verbatim.
pub(super) fn source_paragraph(source: &str, style: &str, id: u32) -> FlowParagraph {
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
pub(super) fn hide_paragraph(p: &mut FlowParagraph) {
    for run in &mut p.runs {
        run.format.hidden = Some(true);
    }
    p.mark_format.hidden = Some(true);
}

/// Whether a top-level block of a CommonMark text comes out of the reader and the writer as the same HTML (the guard's test).
#[allow(dead_code)]
pub(super) fn unit_round_trips(
    unit: &str,
    definitions: &str,
    styles: &FlowStyles,
    callout_defs: &HashMap<String, callout::CalloutDef>,
) -> bool {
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
        next_callout_id: 1,
        styles: styles.clone(),
        bullet_num_id: None,
        ordered_num_id: None,
        markdown_links: HashMap::new(),
        reference_images: HashMap::new(),
        footnote_ids: HashMap::new(),
        footnote_order: Vec::new(),
        next_footnote_id: 1,
        defined_footnote_labels: None,
        comments: Vec::new(),
        callout_defs: callout_defs.clone(),
        callouts: Vec::new(),
        policy_titles: None,
        gov_cabinet: false,
        indent_paragraphs: None,
        hanging_indent: None,
        cover: false,
        doc_date: None,
        has_explicit_footer: false,
        media: &mut media,
        external_resources: None,
        source: None,
        baseline_pres: None,
        base_dir: None,
        sorane_mark_theme: None,
        auto_width_tables: std::collections::HashSet::new(),
    };
    let mut footnote_defs: HashMap<String, String> = HashMap::new();
    let Ok(mut blocks) = parse_blocks(unit, &mut ctx, &mut footnote_defs) else { return false };
    resolve_all_blocks(&mut blocks, &ctx.styles);
    let resolved = Arc::new(ctx.styles.clone());
    let mut doc = FlowDocument::default();
    doc.styles = resolved;
    if !ctx.callouts.is_empty() {
        callout::set_custom_text_prop(
            &mut doc,
            callout::CALLOUTS_CUSTOM_PROP,
            callout::encode_callout_metas(&ctx.callouts),
        );
    }
    let written = export_blocks_to_markdown(&blocks, &doc, &media);
    let same = guard::normalised_html(&format!("{unit}\n\n{definitions}")) == guard::normalised_html(&format!("{written}\n\n{definitions}"));
    if !same && std::env::var_os("IBIS_MD_GUARD_TRACE").is_some() {
        eprintln!("markdown guard: kept as source {unit:?}, the reader wrote {written:?}");
    }
    same
}

pub(super) fn imported_ruby(base: &str, ruby: &str, base_size: u32) -> FlowRunKind {
    let (size, raise, align) = ibis_doc_model::new_ruby_defaults(base_size);
    FlowRunKind::Ruby { base: base.to_string(), text: ruby.to_string(), align, size, raise, font: None }
}

pub(super) fn rubies_over_their_base(p: &mut FlowParagraph) {
    for run in &mut p.runs {
        if let FlowRunKind::Ruby { base, text, .. } = &run.kind {
            run.kind = imported_ruby(base, text, run.style.size);
        }
    }
}

// limit-ok: the text nests at most as the tests of limits_nesting.rs show (quotes, lists, emphasis nested 20,000 deep are read in 2 MiB)
pub(super) fn resolve_all_blocks(blocks: &mut [Block], styles: &FlowStyles) {
    for block in blocks {
        match block {
            Block::Paragraph(p) => {
                p.resolve(styles);
                rubies_over_their_base(p);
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
pub(super) fn populate_toc_blocks(doc: &mut FlowDocument) {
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

