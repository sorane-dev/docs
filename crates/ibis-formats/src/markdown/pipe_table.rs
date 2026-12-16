// SPDX-License-Identifier: AGPL-3.0-only
use super::*;

// ============================================================================
// Pipe Table parsing
// ============================================================================

pub(super) fn has_unescaped_pipe(s: &str) -> bool {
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

pub(super) fn is_table_row(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty() && has_unescaped_pipe(s)
}

pub(super) fn is_table_separator(s: &str) -> bool {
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

pub(super) fn parse_table_alignments(sep: &str) -> Vec<Option<FlowAlign>> {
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

pub(super) fn table_colspan<'a>(cell: &'a str, row: &[String], column: usize) -> (&'a str, usize) {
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

pub(super) fn parse_nested_table(payload: &str, ctx: &mut ParseContext<'_>, depth: usize) -> Option<Block> {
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
pub(super) struct FormTableLayout {
    pub(super) columns: Vec<Emu>,
    pub(super) align: FlowAlign,
    pub(super) anchor: ibis_doc_model::CellAnchor,
    pub(super) first_row_header: bool,
}

pub(super) fn take_table_comment(cell: &mut String, prefix: &str) -> Option<String> {
    let (value, rest) = cell.strip_prefix(prefix)?.split_once(" -->")?;
    let value = value.to_owned();
    *cell = rest.trim_start().to_owned();
    Some(value)
}

pub(super) fn form_table_layout(cell: &mut String, column_count: usize) -> Option<FormTableLayout> {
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

pub(super) fn form_row_height(cell: &mut String) -> RowHeight {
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

pub(super) const FORM_PARAGRAPH: &str = "<!-- docx-p:";
pub(super) const FORM_RUN_SIZE: &str = "<!-- docx-size:";
pub(super) const FORM_RUN_END: &str = "<!-- /docx-size -->";

pub(super) fn form_paragraph_format(body: &str, fallback: Option<FlowAlign>) -> (&str, ParaFormat, RunFormat) {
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

pub(super) fn form_spacing(before: &str, after: &str, line_spacing: &str) -> Option<(Emu, Emu, LineHeight)> {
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

pub(super) fn form_spacing_value(paragraph: &FlowParagraph) -> String {
    let line = match paragraph.line {
        LineHeight::Auto(value) => format!("auto={value}"),
        LineHeight::AtLeast(value) => format!("min={}", value / 635),
        LineHeight::Exact(value) => format!("exact={}", value / 635),
    };
    format!("{};{};{line}", paragraph.space_before / 635, paragraph.space_after / 635)
}

pub(super) fn form_paragraph_comment(paragraph: &FlowParagraph) -> String {
    let align = match paragraph.align {
        FlowAlign::Left => "left", FlowAlign::Center => "center", FlowAlign::Right => "right",
        FlowAlign::Justify => "justify", FlowAlign::Distribute => "distribute",
    };
    format!("{FORM_PARAGRAPH}{align};{};{} -->", form_spacing_value(paragraph), paragraph.mark_format.size.unwrap_or(0))
}

pub(super) fn form_field_id(run: &FlowRun) -> Option<&str> {
    if !matches!(run.kind, FlowRunKind::PlainText { .. }) {
        return None;
    }
    let id = run.control.as_ref()?.tag.strip_prefix(crate::form_template::PREFIX)?;
    crate::form_template::valid_field_id(id).then_some(id)
}

pub(super) fn section_body_width_twips(page: &PageSetup) -> i64 {
    let tw = |emu: Emu| (emu + 317) / 635;
    let page_w = tw(page.size.width);
    let left = tw(page.left);
    let right = tw(page.right);
    let gutter = if page.gutter_at_top { 0 } else { tw(page.gutter) };
    let text_twips = (page_w - left - right - gutter).max(1440);
    if page.columns.count > 1 {
        let text_emu = text_twips * 635;
        let col_emu = page
            .columns
            .layout(text_emu)
            .into_iter()
            .map(|(_, w)| w)
            .min()
            .unwrap_or(text_emu);
        tw(col_emu).max(1440)
    } else {
        text_twips
    }
}

pub(super) fn equal_table_columns(total_twips: i64, col_count: usize) -> Vec<Emu> {
    let n = col_count.max(1) as i64;
    let base = total_twips / n;
    let rem = total_twips % n;
    (0..n).map(|i| (base + i64::from(i < rem)) * 635).collect()
}

pub(super) fn adjust_auto_width_tables_by_section(
    blocks: &mut [Block],
    trailing_page: &PageSetup,
    auto_width_tables: &std::collections::HashSet<u32>,
) {
    if auto_width_tables.is_empty() {
        return;
    }
    let mut section_start = 0usize;
    for idx in 0..blocks.len() {
        let section_page = match &blocks[idx] {
            Block::Paragraph(p) => p.section.as_ref().map(|s| s.page.clone()),
            _ => None,
        };
        if let Some(page) = section_page {
            let body_w = section_body_width_twips(&page);
            for block in &mut blocks[section_start..=idx] {
                if let Block::Table(table) = block
                    && auto_width_tables.contains(&table.id)
                {
                    table.columns = equal_table_columns(body_w, table.columns.len());
                }
            }
            section_start = idx + 1;
        }
    }
    if section_start < blocks.len() {
        let body_w = section_body_width_twips(trailing_page);
        for block in &mut blocks[section_start..] {
            if let Block::Table(table) = block
                && auto_width_tables.contains(&table.id)
            {
                table.columns = equal_table_columns(body_w, table.columns.len());
            }
        }
    }
}

pub(super) fn build_table_block(
    mut header_cells: Vec<String>,
    alignments: Vec<Option<FlowAlign>>,
    body_rows: Vec<Vec<String>>,
    ctx: &mut ParseContext<'_>,
    depth: usize,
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
    let first_row_header = layout.as_ref().map(|layout| layout.first_row_header).unwrap_or_else(|| !header_cells.first_mut().is_some_and(|cell| {
        let Some(text) = cell.strip_prefix(PPTX_NO_TABLE_HEADER) else { return false };
        *cell = text.trim_start().to_owned();
        true
    }));

    let columns = layout.as_ref().map_or_else(
        || {
            if depth == 0 {
                equal_table_columns(section_body_width_twips(&ctx.page), col_count)
            } else {
                let total_width: Emu = 6 * EMU_PER_INCH;
                let col_w = (total_width / col_count as Emu) / 635 * 635;
                vec![col_w; col_count]
            }
        },
        |layout| layout.columns.clone(),
    );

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
                shading: styled_header.then_some(Rgb(0xF2F4F8)),
                borders: [Some(line), Some(line), Some(line), Some(line)],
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
            cant_split: false,
            cells,
            ..FlowRow::default()
        }
    };

    let mut rows = Vec::with_capacity(1 + body_rows.len());
    rows.push(build_row(header_cells, first_row_header, ctx));
    for r in body_rows {
        rows.push(build_row(r, false, ctx));
    }

    let table_id = ctx.fresh_id();
    if layout.is_none() && depth == 0 {
        ctx.auto_width_tables.insert(table_id);
    }
    let mut table = FlowTable {
        id: table_id,
        columns,
        rows,
        indent: 0,
        align: layout.as_ref().map_or(FlowAlign::Left, |layout| layout.align),
        cell_spacing: None,
        borders: [Some(Some(line)); 6],
        style: Some(TableStyleRef { id: "TableGrid".to_string(), row_band: 1, col_band: 1 }),
        look: TableLook { first_row: first_row_header, last_row: false, first_column: false, last_column: false, no_hband: false, no_vband: true },
        autofit: None,
        floating: None,
        ..FlowTable::default()
    };
    table.apply_style(&ctx.styles);
    Block::Table(table)
}

