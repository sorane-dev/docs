// SPDX-License-Identifier: AGPL-3.0-only
use super::*;

// ============================================================================
// Block parsing
// ============================================================================

pub(crate) const SECTION_MARKER: &str = "::: section ";
pub(super) const SECTION_PART_KEYS: [&str; 6] = [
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

pub(super) fn parse_section_marker(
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

pub(super) fn write_section_marker(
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

pub(super) fn note_body_line(line: &str) -> Option<&str> {
    line.strip_prefix("    ").or_else(|| line.strip_prefix('\t'))
}

pub(super) fn myst_heading_target<'a>(lines: &[&'a str], index: usize) -> Option<&'a str> {
    let target = myst::target(lines[index].trim())?;
    let (_, heading) = parse_atx_heading(lines.get(index + 1)?.trim())?;
    strip_trailing_block_attrs(heading).1.id.is_none().then_some(target)
}

pub(super) fn document_block_field(line: &str) -> Option<String> {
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

pub(super) fn append_myst_figure(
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
pub(super) struct QuotedList {
    pub(super) offset: usize,
    pub(super) start: Option<u32>,
    pub(super) level: u32,
}

pub(super) fn needs_markdown_list_spec(raw: &str, item: &ListMarker<'_>, spec: &QuotedList) -> bool {
    item.delimiter == ')' || spec.start == Some(0)
        || u32::from(item.level) != spec.level
        || markdown_indent(raw) != spec.level as usize * 2
}

pub(super) fn markdown_indent(line: &str) -> usize {
    line.bytes().take_while(|byte| matches!(byte, b' ' | b'\t')).fold(0, |column, byte| {
        if byte == b'\t' { column + 4 - column % 4 } else { column + 1 }
    })
}

pub(super) const MARKDOWN_QUOTED_LIST_STYLE: &str = "IbisMarkdownQuotedList";

pub(super) fn markdown_quoted_list_style(style: Option<&str>) -> Option<(usize, char, bool)> {
    let data = style?.strip_prefix(MARKDOWN_QUOTED_LIST_STYLE)?;
    let (indent, rest) = data.split_once('-')?;
    let (marker, blank) = rest.split_once('-')?;
    let indent = indent.parse().ok()?;
    let marker = char::from_u32(marker.parse().ok()?)?;
    (indent <= 64 && matches!(marker, '-' | '+' | '*' | '.' | ')') && matches!(blank, "0" | "1"))
        .then_some((indent, marker, blank == "1"))
}

pub(super) enum MarkdownContinuation<'a> {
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
pub(super) fn markdown_continuations<'a>(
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

pub(super) const MARKDOWN_HTML_BLOCK_STYLE: &str = "IbisMarkdownHtmlBlock";
pub(super) const MARKDOWN_REFERENCE_BLOCK_STYLE: &str = "IbisMarkdownReferenceBlock";
pub(super) const MARKDOWN_HTML_LIST_ITEM_STYLE: &str = "IbisMarkdownHtmlListItem";
pub(super) const MARKDOWN_HTML_LIST_ITEM_BLANK_STYLE: &str = "IbisMarkdownHtmlListItemBlankBefore";

pub(super) fn is_preserved_html_block(line: &str) -> bool {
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

pub(super) fn markdown_html_boundaries(style: Option<&str>) -> Option<u8> {
    let suffix = style?.strip_prefix(MARKDOWN_HTML_BLOCK_STYLE)?;
    if suffix.is_empty() {
        Some(0)
    } else {
        suffix.strip_prefix('-')?.parse().ok().filter(|flags| *flags <= 3)
    }
}

pub(super) fn tight_markdown_html_boundary(current: Option<&str>, next: Option<&str>) -> bool {
    markdown_html_boundaries(current).is_some_and(|flags| flags & 2 != 0)
        || markdown_html_boundaries(next).is_some_and(|flags| flags & 1 != 0)
}

pub(super) fn build_html_block(source: &str, flags: u8, ctx: &mut ParseContext<'_>) -> Block {
    let style = if flags == 0 {
        MARKDOWN_HTML_BLOCK_STYLE.to_owned()
    } else {
        format!("{MARKDOWN_HTML_BLOCK_STYLE}-{flags}")
    };
    build_markdown_source_block(source, &style, "Markdown HTML source", ctx)
}

pub(super) fn build_markdown_source_block(source: &str, style: &str, name: &str, ctx: &mut ParseContext<'_>) -> Block {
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

pub(super) const MARKDOWN_LIST_CONTINUATION_STYLE: &str = "IbisMarkdownListContinuation";

pub(super) fn markdown_continuation_style(style: Option<&str>) -> Option<(usize, Option<&str>, Option<bool>, Option<bool>)> {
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

pub(super) fn apply_markdown_continuation(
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

pub(super) const MARKDOWN_ITEM_QUOTE_STYLE: &str = "IbisMarkdownItemQuote";

pub(super) fn markdown_item_quote_style(style: Option<&str>) -> Option<(usize, bool, bool, &str)> {
    let encoded = style?.strip_prefix(MARKDOWN_ITEM_QUOTE_STYLE)?;
    let (indent, rest) = encoded.split_once('-')?;
    let (flags, base) = rest.split_once('-')?;
    let indent = indent.parse().ok()?;
    let flags: u8 = flags.parse().ok()?;
    (indent <= 64 && flags <= 3 && markdown_quote_style(Some(base)).is_some())
        .then_some((indent, flags & 1 != 0, flags & 2 != 0, base))
}

pub(super) fn markdown_item_content_indent(raw: &str, marker: &ListMarker<'_>) -> usize {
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

pub(super) const MARKDOWN_ITEM_TABLE_STYLE: &str = "IbisMarkdownListTable";

pub(super) fn markdown_item_table_style(table: &FlowTable) -> Option<(usize, bool)> {
    markdown_item_table_style_id(&table.style.as_ref()?.id)
}

pub(super) fn markdown_item_table_style_id(style: &str) -> Option<(usize, bool)> {
    let id = style.strip_prefix(MARKDOWN_ITEM_TABLE_STYLE)?;
    let (indent, first) = id.strip_suffix("First").map_or((id, false), |indent| (indent, true));
    let indent = indent.parse().ok()?;
    (2..=64).contains(&indent).then_some((indent, first))
}

pub(super) fn starts_item_table(block: &Block) -> bool {
    matches!(block, Block::Table(table) if matches!(markdown_item_table_style(table), Some((_, true))))
}

pub(super) fn strip_list_item_indent(line: &str, indent: usize) -> &str {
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

pub(super) fn markdown_quote_line(line: &str, fenced: bool) -> std::borrow::Cow<'_, str> {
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

pub(super) fn markdown_quote_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<std::borrow::Cow<'a, str>> {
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

pub(super) fn parse_blocks(
    body_text: &str,
    ctx: &mut ParseContext<'_>,
    footnote_defs: &mut HashMap<String, String>,
) -> Result<Vec<Block>, Error> {
    parse_blocks_with_lines(body_text, ctx, footnote_defs, None)
}

pub(super) fn parse_blocks_with_lines(
    body_text: &str,
    ctx: &mut ParseContext<'_>,
    footnote_defs: &mut HashMap<String, String>,
    block_lines: Option<&mut Vec<std::ops::Range<usize>>>,
) -> Result<Vec<Block>, Error> {
    let mut blocks = parse_blocks_at_quote_depth(body_text, ctx, footnote_defs, 0, 0, block_lines)?;
    if !ctx.pending_plantuml.is_empty() {
        render_plantuml_in_sections(&mut blocks, ctx);
    }
    Ok(blocks)
}

pub(super) fn parse_blocks_at_quote_depth(
    body_text: &str,
    ctx: &mut ParseContext<'_>,
    footnote_defs: &mut HashMap<String, String>,
    quote_depth: usize,
    callout_depth: u8,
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
            if !starts_item
                && callout_depth < callout::MAX_CALLOUT_DEPTH
                && quote_lines.first().is_some_and(|l| callout::parse_callout_header(l).is_some())
            {
                let level = parse_list_marker(lines[item_line]).map_or(0, |m| m.level);
                blocks.extend(build_blockquote_blocks(
                    &quote_lines,
                    ctx,
                    footnote_defs,
                    quote_depth,
                    callout_depth,
                    Some((level, blank_before)),
                )?);
                i = next;
                continue;
            }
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
                    blocks.extend(build_blockquote_blocks(&quote, ctx, footnote_defs, quote_depth, callout_depth, None)?);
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
                blocks.extend(build_blockquote_blocks(&quote, ctx, footnote_defs, quote_depth, callout_depth, None)?);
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
            push_fenced_block(fence_info, &content, ctx, &mut blocks)?;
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
                callout_depth,
                current_table_opts,
            ));
            continue;
        }

        // Blockquote, GitHub Alert, or Obsidian Callout: `> ...`
        if trimmed.starts_with('>') {
            let first = i;
            while i < lines.len()
                && quote_end.map_or_else(|| lines[i].trim_start().starts_with('>'), |end| i < end)
            {
                i += 1;
            }
            let quote_lines = markdown_quote_lines(lines[first..i].iter().copied());
            let quote_lines = quote_lines.iter().map(|line| line.as_ref()).collect::<Vec<_>>();
            blocks.extend(build_blockquote_blocks(&quote_lines, ctx, footnote_defs, quote_depth, callout_depth, None)?);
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

pub(super) fn starts_markdown_block(lines: &[&str], i: usize) -> bool {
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

pub(super) fn is_table_header_pair(lines: &[&str], i: usize) -> bool {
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

pub(super) fn append_markdown_paragraph_lines(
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

pub(super) fn markdown_paragraph_lines(source: &str) -> (Vec<&str>, bool) {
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

pub(super) fn ends_with_markdown_break_escape(line: &str) -> bool {
    line.bytes().rev().take_while(|&byte| byte == b'\\').count() % 2 == 1
}

#[derive(Default)]
pub(super) struct BlockAttrs {
    pub(super) id: Option<String>,
    pub(super) align: Option<FlowAlign>,
    pub(super) spacing: Option<(Emu, Emu, LineHeight)>,
    pub(super) extra: Vec<String>,
    pub(super) literal_brace: bool,
}

impl BlockAttrs {
    pub(super) fn paragraph_format(&self) -> ParaFormat {
        let mut format = ParaFormat { align: self.align, ..Default::default() };
        if let Some((before, after, line)) = self.spacing {
            format.before = Some(before);
            format.after = Some(after);
            format.line = Some(line);
        }
        format
    }

    pub(super) fn bookmarks(&self) -> Vec<String> {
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

pub(super) fn strip_trailing_block_attrs(text: &str) -> (&str, BlockAttrs) {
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

pub(super) fn is_horizontal_rule(s: &str) -> bool {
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
pub(super) fn is_setext_heading(lines: &[&str]) -> bool {
    use pulldown_cmark::{Event, Parser, Tag};

    let candidate = lines.join("\n");
    matches!(Parser::new(&candidate).next(), Some(Event::Start(Tag::Heading { .. })))
}

pub(super) fn parse_setext_underline(line: &str) -> Option<u8> {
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

pub(super) fn strip_atx_closing_hashes(trimmed: &str) -> (&str, bool) {
    let before_hashes = trimmed.trim_end_matches('#');
    if before_hashes.len() < trimmed.len()
        && (before_hashes.is_empty() || before_hashes.ends_with([' ', '\t']))
    {
        (before_hashes.trim_end(), true)
    } else {
        (trimmed, false)
    }
}

pub(super) fn parse_atx_heading_raw(s: &str) -> Option<(u8, &str, bool)> {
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

pub(super) fn parse_atx_heading(s: &str) -> Option<(u8, &str)> {
    parse_atx_heading_raw(s).map(|(level, text, _)| (level, text))
}

pub(super) struct ListMarker<'a> {
    pub(super) ordered: bool,
    pub(super) start: u32,
    pub(super) level: u8,
    pub(super) task_checked: Option<bool>,
    pub(super) delimiter: char,
    pub(super) text: &'a str,
}

pub(super) const MARKDOWN_LIST_BLANK_STYLE: &str = "IbisMarkdownListBlankBefore";

pub(super) fn is_markdown_list_item(block: &Block) -> bool {
    matches!(block, Block::Paragraph(p) if p.list.is_some()
        || p.runs.first().is_some_and(|run| matches!(run.kind, FlowRunKind::CheckBox { .. })))
}

pub(super) fn list_interrupts_paragraph(line: &str) -> bool {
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

pub(super) fn parse_list_marker(raw_line: &str) -> Option<ListMarker<'_>> {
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

pub(super) const MARKDOWN_CODE_STYLE_PREFIX: &str = "IbisMarkdownCode";

pub(super) fn ordinary_code_fence(info: &str) -> bool {
    !info.trim_start().starts_with('{')
        && !info.split_whitespace().next().is_some_and(|language| {
            ["math", "latex", "tex", "chart", "mermaid"].iter()
                .any(|special| language.eq_ignore_ascii_case(special))
        })
}

pub(super) fn is_code_language(language: &str) -> bool {
    !language.is_empty() && language.len() <= 32
        && language.chars().all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '+' | '#' | ';'))
}

pub(super) const MARKDOWN_CODE_INFO_STYLE_PREFIX: &str = "IbisMarkdownCodeInfo";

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

pub(super) fn markdown_code_fence_info(style: Option<&str>) -> Option<String> {
    let s = style?;
    if let Some(encoded) = s.strip_prefix(MARKDOWN_CODE_INFO_STYLE_PREFIX) {
        return decode_hex_utf8(encoded, 320);
    }
    markdown_code_language(Some(s))
}

pub(super) fn markdown_code_language(style: Option<&str>) -> Option<String> {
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

pub(super) fn build_code_block(code: &str, ctx: &mut ParseContext<'_>) -> Block {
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

pub(super) fn is_word_bookmark(label: &str) -> bool {
    label.len() <= 40
        && label.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

pub(super) fn build_display_math_block(latex: &str, bookmark: Option<&str>, ctx: &mut ParseContext<'_>) -> Block {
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
                ole: None,
            },
            FlowRunStyle::default(),
        )],
        ..FlowParagraph::default()
    };
    p.resolve(&ctx.styles);
    Block::Paragraph(p)
}

pub(super) const MARKDOWN_QUOTED_CODE_STYLE: &str = "IbisMarkdownQuotedCode";

pub(super) const MARKDOWN_QUOTE_STYLE: &str = "IbisMarkdownQuoteBlock";

pub(super) fn markdown_quote_style(style: Option<&str>) -> Option<(bool, Option<&str>)> {
    let encoded = style?.strip_prefix(MARKDOWN_QUOTE_STYLE)?;
    let (kind, base) = encoded.split_once('-')?;
    match kind {
        "First" => Some((false, (!base.is_empty()).then_some(base))),
        "Next" => Some((true, (!base.is_empty()).then_some(base))),
        _ => None,
    }
}

pub(super) fn parse_structured_quote(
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

    let mut blocks = parse_blocks_at_quote_depth(&source, ctx, footnote_defs, quote_depth + 1, 0, None)?;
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

pub(super) fn apply_quote_paragraph_style(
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

pub(super) fn markdown_quote_border(color: Rgb) -> FlowBorder {
    FlowBorder {
        width: 635 * 18,
        color,
        style: BorderStyle::Single,
        space: 8 * EMU_PER_PT,
        art: None, auto: false, theme: None,
    }
}

pub(super) fn callout_colors(tone: &str) -> (Rgb, Rgb) {
    let t = callout::CalloutTone::from_name_ci(tone).unwrap_or(callout::CalloutTone::Note);
    (t.accent(), t.bg())
}

pub(super) fn heading_level_of_style(style: Option<&str>, styles: &FlowStyles) -> Option<u8> {
    let s = style?;
    if let Some(lvl) = callout::callout_heading_level_of_style_id(s) {
        return Some(lvl);
    }
    s.strip_prefix("Heading")
        .or_else(|| s.strip_prefix("heading "))
        .and_then(|n| n.trim().parse::<u8>().ok())
        .or_else(|| {
            styles
                .styles
                .get(s)
                .and_then(|st| st.name.strip_prefix("heading "))
                .and_then(|n| n.trim().parse::<u8>().ok())
        })
        .filter(|&l| (1..=6).contains(&l))
}

fn decorate_callout_body_block(
    block: &mut Block,
    tone: callout::CalloutTone,
    depth: u8,
    list_indent_level: Option<u8>,
    list_indent_emu: i64,
    ctx: &mut ParseContext<'_>,
) {
    // Nested callout blocks already carry a strictly deeper callout depth: only add outer list indent if needed.
    if callout::callout_depth_of_block(block) > depth {
        if list_indent_emu > 0 {
            match block {
                Block::Paragraph(p) => {
                    let base = p.direct.left.unwrap_or(p.left);
                    p.direct.left = Some(base + list_indent_emu);
                    p.resolve(&ctx.styles);
                }
                Block::Table(t) => {
                    t.indent += list_indent_emu;
                }
            }
        }
        return;
    }

    match block {
        Block::Paragraph(p) => {
            let is_code_block = p.direct.shading.is_some_and(|s| s.is_some())
                && p.direct.borders[0].is_some_and(|b| b.is_some())
                && p.direct.borders[2].is_some_and(|b| b.is_some());
            let is_plain_quote =
                p.direct.borders[3].is_some_and(|b| b.is_some()) && p.direct.borders[0].is_none();
            let heading_lvl = heading_level_of_style(p.style.as_deref(), &ctx.styles);
            let is_list_item = p.list.is_some()
                || p.runs
                    .first()
                    .is_some_and(|r| matches!(r.kind, FlowRunKind::CheckBox { .. }));
            let list_cont_lvl = p
                .style
                .as_deref()
                .and_then(|id| ctx.styles.styles.get(id))
                .and_then(|st| {
                    st.name.strip_prefix("List Continue").map(|rest| {
                        let clean = rest.strip_suffix(" Loose").unwrap_or(rest).trim();
                        let lvl = clean
                            .parse::<u8>()
                            .ok()
                            .map(|n| n.saturating_sub(1))
                            .unwrap_or(0);
                        (lvl, st.name.ends_with(" Loose"))
                    })
                });

            if is_code_block {
                let lang_base = p.style.clone().filter(|s| markdown_code_language(Some(s.as_str())).is_some());
                p.style = Some(ctx.ensure_callout_code_style(depth, lang_base.as_deref()));
                p.direct.left = Some(14 * EMU_PER_PT * depth as i64 + 8 * EMU_PER_PT + list_indent_emu);
            } else if is_plain_quote {
                p.style = Some(ctx.ensure_callout_quote_style(depth));
                p.direct.left = Some(14 * EMU_PER_PT * (depth as i64 + 1) + list_indent_emu);
            } else if let Some(lvl) = heading_lvl {
                p.style = Some(ctx.ensure_callout_heading_style(lvl, tone, depth, list_indent_level));
            } else if is_list_item {
                let loose = is_loose_paragraph(&ctx.styles, p);
                p.style = Some(ctx.ensure_callout_list_style(tone, depth, loose, list_indent_level));
            } else if let Some((inner_lvl, loose)) = list_cont_lvl {
                p.style = Some(ctx.ensure_callout_list_continue_style(
                    tone,
                    depth,
                    inner_lvl,
                    loose,
                    list_indent_level,
                ));
            } else {
                p.style = Some(ctx.ensure_callout_body_style(tone, depth, list_indent_level));
            }
            p.resolve(&ctx.styles);
        }
        Block::Table(t) => {
            t.indent += 14 * EMU_PER_PT * depth as i64 + list_indent_emu;
            let cell_style = ctx.ensure_callout_table_cell_style(depth);
            for row in &mut t.rows {
                for cell in &mut row.cells {
                    for cb in &mut cell.blocks {
                        if let Block::Paragraph(p) = cb {
                            let is_default_cell = p.style.is_none()
                                || p.style.as_deref() == ctx.styles.default_paragraph.as_deref()
                                || p.style.as_deref()
                                    == Some(ibis_doc_model::flow::MARKDOWN_TABLE_CELL_STYLE);
                            if is_default_cell {
                                p.style = Some(cell_style.clone());
                                p.resolve(&ctx.styles);
                            }
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn build_blockquote_blocks(
    lines: &[&str],
    ctx: &mut ParseContext<'_>,
    footnote_defs: &mut HashMap<String, String>,
    quote_depth: usize,
    callout_depth: u8,
    list_continuation: Option<(u8, bool)>,
) -> Result<Vec<Block>, Error> {
    let first = lines.first().copied().unwrap_or("");
    if callout_depth < callout::MAX_CALLOUT_DEPTH
        && let Some(header) = callout::parse_callout_header(first)
    {
        let depth = callout_depth + 1;
        let (tone, default_title) = callout::resolve_kind_look(header.kind, &ctx.callout_defs);
        let default_title = default_title.to_string();
        let list_indent_level = (depth == 1).then_some(list_continuation).flatten().map(|(l, _)| l);
        let list_indent_emu = list_indent_level.map_or(0, |l| (l as i64 + 1) * 18 * EMU_PER_PT);

        let body_slice = &lines[1..];
        let has_body_content = body_slice.iter().any(|l| !l.trim().is_empty());
        let blank_after_title =
            has_body_content && body_slice.first().is_some_and(|l| l.trim().is_empty());

        let (title_runs, implicit_title) = match header.explicit_title {
            Some(t) => (parse_inlines(t, ctx, &RunFormat::default()), None),
            None => (
                vec![FlowRun::new(
                    FlowRunKind::Text(default_title.clone()),
                    FlowRunStyle::default(),
                )],
                Some(default_title),
            ),
        };

        let callout_id = ctx.fresh_callout_id();
        ctx.callouts.push(callout::CalloutMeta {
            id: callout_id,
            depth,
            kind: header.kind.to_string(),
            fold: header.fold,
            blank_after_title,
            list_continue: (depth == 1).then_some(list_continuation).flatten(),
            implicit_title,
        });

        let title_style = ctx.ensure_callout_title_style(tone, depth, list_indent_level);
        let mut title_p = FlowParagraph {
            id: ctx.fresh_id(),
            style: Some(title_style),
            direct: ParaFormat {
                shading: Some(Some(tone.bg())),
                borders: [None, None, None, Some(Some(tone.left_border()))],
                ..ParaFormat::default()
            },
            bookmarks: vec![format!("{}{callout_id}", callout::CALLOUT_BOOKMARK_PREFIX)],
            runs: title_runs,
            ..FlowParagraph::default()
        };
        title_p.resolve(&ctx.styles);
        title_p.normalize();

        let mut out = vec![Block::Paragraph(title_p)];
        if has_body_content {
            let body_md = body_slice.join("\n");
            let mut body_blocks = parse_blocks_at_quote_depth(&body_md, ctx, footnote_defs, quote_depth, depth, None)?;
            for block in &mut body_blocks {
                decorate_callout_body_block(
                    block,
                    tone,
                    depth,
                    list_indent_level,
                    list_indent_emu,
                    ctx,
                );
            }
            out.extend(body_blocks);
        }
        return Ok(out);
    }

    if list_continuation.is_none()
        && callout_depth == 0
        && let Some(blocks) = parse_structured_quote(lines, ctx, footnote_defs, quote_depth, None)?
    {
        return Ok(blocks);
    }
    let mut p = plain_quote_paragraph(lines, ctx);
    if let Some((level, loose)) = list_continuation {
        p.direct.left = Some(14 * EMU_PER_PT + (level as i64 + 1) * 18 * EMU_PER_PT);
        p.style = Some(ctx.ensure_list_continue_style(level, loose));
        p.resolve(&ctx.styles);
    }
    Ok(vec![Block::Paragraph(p)])
}

pub(super) fn plain_quote_paragraph(lines: &[&str], ctx: &mut ParseContext<'_>) -> FlowParagraph {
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

