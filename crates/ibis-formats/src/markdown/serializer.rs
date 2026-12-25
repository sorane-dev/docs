// SPDX-License-Identifier: AGPL-3.0-only
use super::*;

// ============================================================================
// Serializer (FlowDocument -> Deterministic Rich Markdown)
// ============================================================================

/// Export a [`FlowDocument`] and its media to deterministic Rich Markdown.
pub fn export_markdown(doc: &FlowDocument, media: &[Media]) -> String {
    export_markdown_with_sink(doc, media, None)
}

fn is_unchanged_implicit_callout_title(p: &FlowParagraph, implicit: &str) -> bool {
    if p.text() != implicit {
        return false;
    }
    p.runs.iter().all(|r| {
        let is_code = r.format.font.as_deref().is_some_and(|f| f.eq_ignore_ascii_case(CODE_FONT));
        let is_kbd = r.format.border.is_some();
        matches!(r.kind, FlowRunKind::Text(_))
            && r.link.is_none()
            && r.format.bold.is_none()
            && r.format.italic.is_none()
            && r.format.strike.is_none()
            && r.format.underline.is_none()
            && !is_code
            && !is_kbd
    })
}

#[allow(clippy::too_many_arguments)]
fn serialize_callout_group(
    blocks: &[Block],
    i: usize,
    p: &FlowParagraph,
    meta: &callout::CalloutMeta,
    doc: &FlowDocument,
    media: &[Media],
    comments_by_id: &HashMap<u32, &Comment>,
    callout_map: &HashMap<u32, callout::CalloutMeta>,
    out: &mut String,
    source_diagnostics: &mut Vec<SourceDiagnostic>,
    form_layout: bool,
    mut sink: Option<&mut migrate::StructuredExportSink>,
    prev_was_list: bool,
) -> (usize, bool) {
    let is_list_cont = meta.list_continue.is_some();
    let loose_cont = meta.list_continue.is_none_or(|(_, loose)| loose);
    if prev_was_list && loose_cont && !out.ends_with("\n\n") {
        out.push('\n');
    }
    let under = meta
        .list_continue
        .map_or_else(String::new, |(lvl, _)| "  ".repeat(lvl as usize + 1));
    let mut callout_md = String::new();
    callout_md.push_str("> [!");
    callout_md.push_str(&meta.kind);
    callout_md.push(']');
    if let Some(f) = meta.fold {
        callout_md.push(f);
    }
    let omit_title = meta
        .implicit_title
        .as_deref()
        .is_some_and(|imp| is_unchanged_implicit_callout_title(p, imp));
    if !omit_title {
        let title_str = serialize_runs_with_notes_and_sink(&p.runs, media, comments_by_id, Some(doc), sink.as_deref_mut());
        let title_trimmed = title_str.trim();
        if !title_trimmed.is_empty() {
            callout_md.push(' ');
            callout_md.push_str(title_trimmed);
        }
    }
    callout_md.push('\n');

    let body_start = i + 1;
    let mut end = body_start;
    while end < blocks.len() {
        let b = &blocks[end];
        let d = callout::callout_depth_of_block(b);
        if d < meta.depth {
            break;
        }
        if let Block::Paragraph(bp) = b
            && let Some(next_cid) = callout::callout_bookmark_id(bp)
            && callout_map
                .get(&next_cid)
                .is_some_and(|nm| nm.depth == meta.depth)
        {
            break;
        }
        end += 1;
    }

    if end > body_start {
        let mut inner = String::new();
        serialize_body_blocks(
            &blocks[body_start..end],
            doc,
            media,
            comments_by_id,
            callout_map,
            &mut inner,
            source_diagnostics,
            form_layout,
            sink.as_deref_mut(),
            meta.depth + 1,
        );
        let inner_trimmed = inner.trim_end_matches(['\n', '\r']);
        if !inner_trimmed.is_empty() {
            if meta.blank_after_title {
                callout_md.push_str(">\n");
            }
            for line in inner_trimmed.split('\n') {
                if line.is_empty() {
                    callout_md.push_str(">\n");
                } else {
                    callout_md.push_str("> ");
                    callout_md.push_str(line);
                    callout_md.push('\n');
                }
            }
        }
    }

    for line in callout_md.lines() {
        if !under.is_empty() {
            out.push_str(&under);
        }
        out.push_str(line);
        out.push('\n');
    }
    let loose_cont = meta.list_continue.is_none_or(|(_, loose)| loose);
    if !is_list_cont || loose_cont {
        out.push('\n');
    }
    (end, is_list_cont)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn serialize_body_blocks(
    blocks: &[Block],
    doc: &FlowDocument,
    media: &[Media],
    comments_by_id: &HashMap<u32, &Comment>,
    callout_map: &HashMap<u32, callout::CalloutMeta>,
    out: &mut String,
    source_diagnostics: &mut Vec<SourceDiagnostic>,
    form_layout: bool,
    mut sink: Option<&mut migrate::StructuredExportSink>,
    min_callout_depth: u8,
) {
    let mut prev_was_list = false;
    let mut i = 0;
    while i < blocks.len() {
        let block = &blocks[i];
        if let Block::Paragraph(p) = block
            && let Some(cid) = callout::callout_bookmark_id(p)
            && let Some(meta) = callout_map.get(&cid)
            && meta.depth >= min_callout_depth
        {
            let (next_i, is_list_cont) = serialize_callout_group(
                blocks,
                i,
                p,
                meta,
                doc,
                media,
                comments_by_id,
                callout_map,
                out,
                source_diagnostics,
                form_layout,
                sink.as_deref_mut(),
                prev_was_list,
            );
            prev_was_list = is_list_cont;
            i = next_i;
            continue;
        }
        let is_list = is_markdown_list_item(block)
            && !matches!(block, Block::Paragraph(p) if markdown_quote_style(p.style.as_deref()).is_some());
        if prev_was_list && !is_list && !starts_tight_item_quote(block) && !starts_tight_list_continuation(block) && !starts_item_table(block) && !out.ends_with("\n\n") {
            out.push('\n');
        }
        serialize_block(block, doc, media, comments_by_id, out, source_diagnostics, form_layout, sink.as_deref_mut());
        finish_markdown_quote(block, blocks.get(i + 1), out);
        prev_was_list = is_list;
        i += 1;
    }
}

pub(super) fn export_markdown_with_sink(
    doc: &FlowDocument,
    media: &[Media],
    mut sink: Option<&mut migrate::StructuredExportSink>,
) -> String {
    if sink.is_none() {
        return export_markdown_with_positions(doc, media, &mut Vec::new(), |_, _, _| {});
    }
    let mut out = String::new();
    let comments_by_id: HashMap<u32, &Comment> = doc.comments.iter().map(|c| (c.id, c)).collect();
    let callout_map = callout::decode_callout_metas(doc);
    serialize_body_blocks(
        &doc.body,
        doc,
        media,
        &comments_by_id,
        &callout_map,
        &mut out,
        &mut Vec::new(),
        false,
        sink.as_deref_mut(),
        0,
    );
    out.trim_end().to_string()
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

pub(super) enum MarkdownSource<'a> {
    Body(usize, &'a Block),
    Note { note: &'a Note, endnote: bool },
    TableCell { index: usize, table: &'a FlowTable, row: usize, column: usize, cell: &'a FlowCell },
}

pub(super) fn export_markdown_with_positions<'a>(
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
    let callout_map = callout::decode_callout_metas(doc);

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

        // Obsidian / GitHub callout group (`_ibis_callout_<id>` bookmark + `_ibis_md_callouts` metadata)
        if let Block::Paragraph(p) = block
            && let Some(cid) = callout::callout_bookmark_id(p)
            && let Some(meta) = callout_map.get(&cid)
        {
            let start = out.len();
            let (next_i, is_list_cont) = serialize_callout_group(
                &doc.body,
                i,
                p,
                meta,
                doc,
                media,
                &comments_by_id,
                &callout_map,
                &mut out,
                source_diagnostics,
                form_layout,
                None,
                prev_was_list,
            );
            let end_pos = out.len();
            for idx in i..next_i {
                record(MarkdownSource::Body(idx, &doc.body[idx]), start, end_pos);
            }
            prev_was_list = is_list_cont;
            i = next_i;
            continue;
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
                serialize_block(block, doc, media, &comments_by_id, &mut body, source_diagnostics, false, None);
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

pub(super) fn source_sha256(data: &[u8]) -> String {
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

pub(super) fn locate_ai_export(export: &serde_json::Value, query: &serde_json::Value) -> Result<serde_json::Value, Error> {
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

pub(super) fn ai_body_paragraph_entry(citation: &serde_json::Value) -> Result<&serde_json::Value, Error> {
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
pub(super) enum AiEditTarget {
    Paragraph(usize),
    TableCell { table: usize, row: usize, cell: usize },
}

pub(super) struct PreparedAiEdit {
    pub(super) target: AiEditTarget,
    pub(super) run_index: usize,
    pub(super) range: std::ops::Range<usize>,
    pub(super) paragraph_start: usize,
    pub(super) replacement: String,
    pub(super) preview: serde_json::Value,
}

pub(super) fn ai_edit_preview_digest(proposal: &serde_json::Value, edits: &[PreparedAiEdit]) -> String {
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

pub(super) fn apply_ai_edit_inner(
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

pub(super) fn prepare_ai_edits(data: &[u8], proposal: &serde_json::Value) -> Result<(Opened, Vec<PreparedAiEdit>), Error> {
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

pub(super) fn prepare_ai_edit(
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

pub(super) fn ai_byte_range(value: &serde_json::Value) -> Option<(usize, usize)> {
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

pub(super) fn workbook_hidden_axis_ranges(sheet: &ibis_doc_model::Sheet) -> (Vec<String>, Vec<String>) {
    (
        hidden_axis_ranges(&sheet.hidden_rows, &sheet.rows, |row| (row + 1).to_string()),
        hidden_axis_ranges(&sheet.hidden_columns, &sheet.columns, crate::xls_formula::column_letters),
    )
}

pub(super) fn hidden_axis_ranges(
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

pub(super) fn ai_table_structure(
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

pub(super) fn first_paragraph_in_blocks(blocks: &[Block]) -> Option<&FlowParagraph> {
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

pub(super) fn document_has_form_fields(doc: &FlowDocument) -> bool {
    ibis_doc_model::flow_command::all_paragraphs(doc).iter()
        .any(|paragraph| paragraph.runs.iter().any(|run| form_field_id(run).is_some()))
}

pub(super) fn serialize_frontmatter(doc: &FlowDocument, diagnostics: &mut Vec<SourceDiagnostic>) -> String {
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
    } else if let Some(raw) = callout::get_custom_text_prop(doc, callout::FRONTMATTER_CUSTOM_PROP).filter(|s| !s.is_empty())
        && let Ok(read) = open_markdown(format!("---\n{raw}\n---\n").into_bytes())
        && let Some(read) = read.presentation.flow.as_deref()
    {
        let mut output = frontmatter::updated(raw, read, doc, document_has_form_fields(doc));
        let extra = crate::ai_disclosure::missing_frontmatter(&output, props);
        if !extra.is_empty() {
            if !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            output.push_str(&extra);
        }
        return output;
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
    if let Some(category) = props.category.as_deref().filter(|s| !s.is_empty()) {
        lines.push(format!("category: {}", quote_yaml_if_needed(category)));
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

pub(super) fn serialize_header_footer(blocks: &[Block]) -> String {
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

pub(super) fn quote_yaml_if_needed(s: &str) -> String {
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

pub(super) fn style_set_name(preset: StyleSetPreset) -> &'static str {
    match preset {
        StyleSetPreset::Default => "default",
        StyleSetPreset::Casual => "casual",
        StyleSetPreset::Centered => "centered",
        StyleSetPreset::Formal => "formal",
        StyleSetPreset::Elegant => "elegant",
        StyleSetPreset::Modern => "modern",
        StyleSetPreset::Simple => "simple",
        StyleSetPreset::Minimalist => "minimalist",
    }
}

pub(super) fn paragraph_spacing_name(preset: ParagraphSpacingPreset) -> &'static str {
    match preset {
        ParagraphSpacingPreset::Default => "default",
        ParagraphSpacingPreset::NoSpace => "no_space",
        ParagraphSpacingPreset::Compact => "compact",
        ParagraphSpacingPreset::Tight => "tight",
        ParagraphSpacingPreset::Open => "open",
        ParagraphSpacingPreset::Relaxed => "relaxed",
        ParagraphSpacingPreset::Double => "double",
    }
}

pub(super) fn paper_size_name(short: Emu, long: Emu) -> Option<&'static str> {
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
    } else if near(short, mm(257.0)) && near(long, mm(364.0)) {
        Some("B4")
    } else if near(short, 8 * EMU_PER_INCH + EMU_PER_INCH / 2) && near(long, 11 * EMU_PER_INCH) {
        Some("Letter")
    } else if near(short, 8 * EMU_PER_INCH + EMU_PER_INCH / 2) && near(long, 14 * EMU_PER_INCH) {
        Some("Legal")
    } else {
        None
    }
}

pub(super) fn block_markdown_style(block: &Block) -> Option<&str> {
    match block {
        Block::Paragraph(paragraph) => paragraph.style.as_deref(),
        Block::Table(table) => table.style.as_ref().map(|style| style.id.as_str()),
    }
}

pub(super) fn is_markdown_item_quote(block: &Block) -> bool {
    let mut style = block_markdown_style(block);
    while let Some((_, base)) = markdown_quote_style(style) {
        style = base;
    }
    markdown_item_quote_style(style).is_some()
}

pub(super) fn starts_tight_item_quote(block: &Block) -> bool {
    let mut style = block_markdown_style(block);
    while let Some((_, base)) = markdown_quote_style(style) {
        style = base;
    }
    matches!(markdown_item_quote_style(style), Some((_, false, false, _)))
}

pub(super) fn starts_tight_list_continuation(block: &Block) -> bool {
    markdown_continuation_style(block_markdown_style(block)).is_some_and(|(_, _, _, tight)| tight == Some(true))
}

pub(super) fn finish_markdown_quote(block: &Block, next: Option<&Block>, out: &mut String) {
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
        || is_markdown_item_quote(block)
            && next.is_some_and(|next| !is_markdown_list_item(next) && !is_markdown_item_quote(next)
                && !starts_tight_list_continuation(next))
    {
        out.push_str(&prefix);
        out.push('\n');
    }
}

pub(super) fn block_is_plain_list_item(block: &Block, style: Option<&str>) -> bool {
    markdown_quote_style(style).is_none()
        && markdown_item_quote_style(style).is_none()
        && is_markdown_list_item(block)
}

pub(super) fn serialize_block(
    block: &Block,
    doc: &FlowDocument,
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    out: &mut String,
    source_diagnostics: &mut Vec<SourceDiagnostic>,
    form_layout: bool,
    mut sink: Option<&mut migrate::StructuredExportSink>,
) {
    match block {
        Block::Paragraph(p) => serialize_paragraph_with_sink(p, doc, media, comments, out, form_layout, source_diagnostics, None, sink),
        Block::Table(t) => {
            if !form_layout && html::serialize_html_table(t, media, comments, out, sink.as_deref_mut()) {
                return;
            }
            serialize_table_with_sink(t, media, comments, out, &mut |_, _, _, _, _| {}, sink);
        }
    }
}

pub(super) fn serialize_paragraph(
    p: &FlowParagraph,
    doc: &FlowDocument,
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    out: &mut String,
    form_layout: bool,
    source_diagnostics: &mut Vec<SourceDiagnostic>,
    list_label: Option<&str>,
) {
    serialize_paragraph_with_sink(p, doc, media, comments, out, form_layout, source_diagnostics, list_label, None);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn serialize_paragraph_with_sink(
    p: &FlowParagraph,
    doc: &FlowDocument,
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    out: &mut String,
    form_layout: bool,
    source_diagnostics: &mut Vec<SourceDiagnostic>,
    list_label: Option<&str>,
    mut sink: Option<&mut migrate::StructuredExportSink>,
) {
    if let Some((_, base)) = markdown_quote_style(p.style.as_deref()) {
        let mut paragraph = p.clone();
        paragraph.style = base.map(str::to_owned);
        if paragraph.direct.borders[0].is_none() {
            paragraph.direct.borders[3] = None;
        }
        let mut fragment = String::new();
        serialize_paragraph_with_sink(&paragraph, doc, media, comments, &mut fragment, form_layout, source_diagnostics, list_label, sink);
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
        serialize_paragraph_with_sink(&paragraph, doc, media, comments, &mut fragment, form_layout, source_diagnostics, list_label, sink);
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

    if let Some((indent, base_style, first, tight)) = markdown_continuation_style(p.style.as_deref()) {
        let mut paragraph = p.clone();
        let list = first.and_then(|_| paragraph.list.take());
        paragraph.style = base_style.map(str::to_owned);
        let mut fragment = String::new();
        serialize_paragraph_with_sink(&paragraph, doc, media, comments, &mut fragment, form_layout, source_diagnostics, list_label, sink);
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
            FlowRunKind::Math { math, display: true, .. } => {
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
                    || look.alt_text.title.starts_with("__plantuml__:")
                    || look.alt_text.title.strip_prefix("__diagram__:").is_some_and(crate::mermaid::is_diagram_language) =>
            {
                let fence = look
                    .alt_text
                    .title
                    .strip_prefix("__plantuml__:")
                    .or_else(|| look.alt_text.title.strip_prefix("__diagram__:"))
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
                if let Some((info, source)) = sorane_mark_bridge::legacy_browser_html_source_parts(&look.alt_text)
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
            let language = markdown_code_language(p.style.as_deref())
                .or_else(|| {
                    p.style
                        .as_deref()
                        .and_then(|id| doc.styles.styles.get(id))
                        .and_then(|st| markdown_code_language(st.based_on.as_deref()))
                })
                .unwrap_or_default();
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
            let body = serialize_runs_with_notes_and_sink(&rest_runs, media, comments, Some(doc), sink);
            for line in body.lines() {
                out.push_str("> ");
                out.push_str(line);
                out.push('\n');
            }
            out.push('\n');
            return;
        }
        let body = serialize_runs_with_notes_and_sink(&p.runs, media, comments, Some(doc), sink);
        for line in body.lines() {
            out.push_str("> ");
            out.push_str(line);
            out.push('\n');
        }
        out.push('\n');
        return;
    }

    let attr_suffix = format_block_attrs(p, form_layout && !p.runs.is_empty() && p.list.is_none());

    // 5. Heading
    let heading_level = heading_level_of_style(p.style.as_deref(), &doc.styles);

    if let Some(lvl) = heading_level {
        let hashes = "#".repeat(lvl as usize);
        let text = if form_layout {
            serialize_form_runs(p, media, comments, true)
        } else {
            serialize_runs_with_notes_and_sink(&p.runs, media, comments, Some(doc), sink)
        };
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
        let text = serialize_runs_with_notes_and_sink(&rest_runs, media, comments, Some(doc), sink);
        let text = text.strip_prefix(' ').unwrap_or(&text);
        let mark = if *checked { "[x]" } else { "[ ]" };
        out.push_str(&format!("{indent}- {mark} {text}{attr_suffix}\n"));
        return;
    }

    // 7. Bullet or Ordered list item
    if let Some(list) = p.list {
        let prefix = markdown_list_prefix(doc, list, list_label, markdown_quoted_list_style(p.style.as_deref()));
        let text = if form_layout {
            serialize_form_runs(p, media, comments, true)
        } else {
            serialize_runs_with_notes_and_sink(&p.runs, media, comments, Some(doc), sink)
        };
        out.push_str(&format!("{prefix}{text}{attr_suffix}\n"));
        return;
    }

    // 7b. Optional heading promotion for standalone numbered/article bold paragraphs (#420)
    let in_callout = p.style.as_deref().is_some_and(|id| callout::callout_depth_of_style_id(id) > 0);
    if !form_layout
        && !in_callout
        && sink.as_deref().is_some_and(|s| s.promote_headings)
        && let Some(level) = migrate::promoted_heading_level(p, doc)
    {
        if let Some(s) = sink.as_deref_mut() {
            s.headings_promoted += 1;
        }
        let promoted_runs = migrate::runs_without_heading_bold(&p.runs);
        let text = serialize_runs_with_notes_and_sink(&promoted_runs, media, comments, Some(doc), sink);
        let hashes = "#".repeat(level as usize);
        out.push_str(&format!("{hashes} {}{attr_suffix}\n\n", text.trim()));
        return;
    }

    // 8. Normal paragraph
    let text = if form_layout {
        serialize_form_runs(p, media, comments, true)
    } else {
        serialize_runs_with_notes_and_sink(&p.runs, media, comments, Some(doc), sink)
    };
    if !text.is_empty() || !attr_suffix.is_empty() {
        out.push_str(&format!("{text}{attr_suffix}\n\n"));
    }
}

pub(super) fn markdown_list_prefix(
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

pub(super) fn format_block_attrs(p: &FlowParagraph, form_layout: bool) -> String {
    let mut parts = Vec::new();
    let by_tag = anchors::tag_names(p);
    if let Some(bm) = p.bookmarks.iter().find(|b| {
        !b.starts_with("_Toc")
            && !b.starts_with("__ibis_")
            && !b.starts_with(callout::CALLOUT_BOOKMARK_PREFIX)
            && !by_tag.contains(b)
            && !(anchors::is_heading(p) && anchors::is_automatic(b, anchors::visible_text(p).trim()))
    }) {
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

pub(super) fn escape_table_paragraph(text: String) -> String {
    text.replace('\n', "<br>").replace('|', "\\|")
}

pub(super) fn serialize_form_runs(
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

pub(super) fn serialize_table_paragraph(
    p: &FlowParagraph,
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    strip_header_bold: bool,
) -> String {
    serialize_table_paragraph_with_sink(p, media, comments, strip_header_bold, None)
}

pub(super) fn serialize_table_paragraph_with_sink(
    p: &FlowParagraph,
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    strip_header_bold: bool,
    sink: Option<&mut migrate::StructuredExportSink>,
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
    text.push_str(&serialize_runs_with_sink(runs, media, comments, sink));
    escape_table_paragraph(text)
}

pub(super) fn markdown_table_columns(table: &FlowTable) -> usize {
    table.rows.iter().map(|row| row.cells.len()).max().unwrap_or(0).max(table.columns.len())
}

pub(super) fn serialize_table<'a>(
    t: &'a FlowTable,
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    out: &mut String,
    record_cell: &mut dyn FnMut(usize, usize, &'a FlowCell, usize, usize),
) {
    serialize_table_with_sink(t, media, comments, out, record_cell, None);
}

pub(super) fn serialize_table_with_sink<'a>(
    t: &'a FlowTable,
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    out: &mut String,
    record_cell: &mut dyn FnMut(usize, usize, &'a FlowCell, usize, usize),
    mut sink: Option<&mut migrate::StructuredExportSink>,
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
                    Block::Paragraph(paragraph) => cell_parts.push(serialize_table_paragraph_with_sink(
                        paragraph,
                        media,
                        comments,
                        row.header && !form_layout,
                        sink.as_deref_mut(),
                    )),
                    Block::Table(table) => {
                        let mut source = String::new();
                        serialize_table_with_sink(
                            table,
                            media,
                            comments,
                            &mut source,
                            &mut |_, _, _, _, _| {},
                            sink.as_deref_mut(),
                        );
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
pub(super) fn mermaid_source_matches(chart: &Chart, source: &str) -> bool {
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

pub(super) fn write_mermaid_fence(source: &str, out: &mut String) {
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

pub(super) fn mermaid_chart_source<'a>(chart: &'a Chart, alternate: Option<&'a str>) -> Result<&'a str, SourceIssue> {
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

pub(super) fn serialize_chart(chart: &Chart, alternate_source: Option<&str>, out: &mut String) -> Option<SourceIssue> {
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

pub(super) fn markdown_note_label(id: u32, endnote: bool) -> String {
    if endnote {
        format!("endnote-{id}")
    } else {
        id.to_string()
    }
}

pub(super) fn markdown_endnote_id(label: &str) -> Option<u32> {
    let id = label.strip_prefix("endnote-")?;
    if id.starts_with('0') || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    id.parse().ok()
}

pub(super) fn parse_picture_crop(value: &str) -> Option<ibis_doc_model::Crop> {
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

pub(super) fn parse_picture_transform(value: &str) -> Option<(i32, bool, bool)> {
    let mut parts = value.split(',');
    let rotation = parts.next()?.parse().ok()?;
    let flip_h = parts.next()?.parse().ok()?;
    let flip_v = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((rotation, flip_h, flip_v))
}

// Numeric entities keep image labels on one Markdown line, including in tables.
pub(super) fn encode_picture_label(label: &str) -> String {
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

pub(super) fn picture_attributes(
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

pub(super) fn serialize_picture(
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

pub(super) fn format_markdown_link(text: &str, link: &Link) -> String {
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

pub(super) fn serialize_runs(
    runs: &[FlowRun],
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
) -> String {
    serialize_runs_with_sink(runs, media, comments, None)
}

pub(super) fn serialize_runs_with_sink(
    runs: &[FlowRun],
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    sink: Option<&mut migrate::StructuredExportSink>,
) -> String {
    serialize_runs_with_notes_and_sink(runs, media, comments, None, sink)
}

pub(super) fn serialize_runs_with_notes(
    runs: &[FlowRun],
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    doc: Option<&FlowDocument>,
) -> String {
    serialize_runs_with_notes_and_sink(runs, media, comments, doc, None)
}

pub(super) fn serialize_runs_with_notes_and_sink(
    runs: &[FlowRun],
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    doc: Option<&FlowDocument>,
    mut sink: Option<&mut migrate::StructuredExportSink>,
) -> String {
    let normalize_critic = sink.as_deref().is_some_and(|s| s.normalize_critic);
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
    let mut pieces: Vec<(u8, String)> = Vec::new();
    let mut critic_pieces: Vec<(Option<RevisionKind>, String)> = Vec::new();
    let flush_plain = |pieces: &mut Vec<(u8, String)>, critic: &mut Vec<(Option<RevisionKind>, String)>| {
        if !pieces.is_empty() {
            let rendered = write_markdown_emphasis(std::mem::take(pieces));
            if !rendered.is_empty() {
                critic.push((None, rendered));
            }
        }
    };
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
            let mut sub_pieces = Vec::with_capacity(end - index);
            for r in &runs[index..end] {
                sub_pieces.push((
                    markdown_emphasis_flags(r) & !flags,
                    serialize_run_piece_with_sink(r, media, comments, doc, sink.as_deref_mut()),
                ));
            }
            let label = write_markdown_emphasis(sub_pieces);
            if !label.is_empty() || is_markdown_empty_link(run) {
                pieces.push((flags, format_markdown_link(&label, link)));
            }
        } else {
            let mut piece = serialize_run_piece_with_sink(run, media, comments, doc, sink.as_deref_mut());
            if let Some(link) = &run.link && !piece.is_empty() {
                piece = format_markdown_link(&piece, link);
            }
            if normalize_critic {
                if let Some(rev) = &run.revision {
                    if !piece.is_empty() {
                        flush_plain(&mut pieces, &mut critic_pieces);
                        critic_pieces.push((Some(rev.kind.clone()), piece));
                    }
                } else {
                    pieces.push((flags, piece));
                }
            } else {
                if let Some(rev) = &run.revision && !piece.is_empty() {
                    match rev.kind {
                        RevisionKind::Insert | RevisionKind::MoveTo => piece = format!("{{++{piece}++}}"),
                        RevisionKind::Delete | RevisionKind::MoveFrom => piece = format!("{{--{piece}--}}"),
                        _ => {}
                    }
                }
                pieces.push((flags, piece));
            }
        }
        index = end;
    }
    if normalize_critic {
        flush_plain(&mut pieces, &mut critic_pieces);
        let (rendered, merged) = migrate::emit_critic_pieces_counting(critic_pieces);
        if let Some(s) = sink.as_deref_mut() {
            s.critic_substitutions_merged += merged;
        }
        rendered
    } else {
        write_markdown_emphasis(pieces)
    }
}

pub(super) fn is_markdown_empty_link(run: &FlowRun) -> bool {
    markdown_link_start(run.char_style.as_deref()).is_some_and(|flags| flags & MARKDOWN_EMPTY_LINK != 0)
        && matches!(&run.kind, FlowRunKind::Text(text) if text == MARKDOWN_EMPTY_LINK_TEXT)
}

pub(super) fn markdown_run_has_escape(run: &FlowRun) -> bool {
    run.char_style.as_deref() == Some(MARKDOWN_ESCAPED_PUNCTUATION_STYLE)
        || markdown_link_start(run.char_style.as_deref()).is_some_and(|flags| flags & 4 != 0)
}

pub(super) fn is_markdown_inline_html(run: &FlowRun) -> bool {
    run.char_style.as_deref() == Some(MARKDOWN_INLINE_HTML_STYLE)
        || markdown_link_start(run.char_style.as_deref()).is_some_and(|flags| flags & MARKDOWN_HTML_LINK != 0)
}

pub(super) fn markdown_emphasis_flags(run: &FlowRun) -> u8 {
    if run.revision.is_some() || (!matches!(run.kind, FlowRunKind::Text(_)) && !is_markdown_inline_html(run)) {
        return 0;
    }
    u8::from(run.format.bold == Some(true))
        | (u8::from(run.format.italic == Some(true)) << 1)
        | (u8::from(run.format.strike == Some(true)) << 2)
}

pub(super) fn write_markdown_emphasis(pieces: Vec<(u8, String)>) -> String {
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

pub(super) fn serialize_run_piece_with_sink(
    run: &FlowRun,
    media: &[Media],
    comments: &HashMap<u32, &Comment>,
    doc: Option<&FlowDocument>,
    mut sink: Option<&mut migrate::StructuredExportSink>,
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
        FlowRunKind::Math { math, display, .. } => {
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
        FlowRunKind::Picture { media: mid, size, look } => {
            if let Some(s) = sink.as_deref_mut() {
                media
                    .iter()
                    .find(|m| m.id == *mid)
                    .map(|m| s.format_picture(m, *size, look))
                    .unwrap_or_default()
            } else {
                picture_attributes(
                    serialize_picture(media, *mid, *size, &look.alt_text, look.decorative),
                    look, None,
                )
            }
        }
        FlowRunKind::Shape(shape) => match &shape.kind {
            ShapeKind::Picture(picture) => {
                let size = EmuSize::new(shape.frame.width, shape.frame.height);
                let look = PictureLook {
                    crop: picture.crop,
                    rotation: shape.rotation,
                    flip_h: shape.flip_h,
                    flip_v: shape.flip_v,
                    luminance: picture.luminance,
                    duotone: picture.duotone,
                    clear: picture.clear,
                    effects: picture.effects,
                    alt_text: picture.alt_text.clone(),
                    decorative: picture.decorative,
                    ..Default::default()
                };
                if let Some(s) = sink.as_deref_mut() {
                    media
                        .iter()
                        .find(|m| m.id == picture.media)
                        .map(|m| s.format_picture(m, size, &look))
                        .unwrap_or_default()
                } else {
                    picture_attributes(
                        serialize_picture(
                            media, picture.media, size,
                            &picture.alt_text, picture.decorative,
                        ),
                        &look,
                        shape.floating.as_ref(),
                    )
                }
            }
            ShapeKind::Auto(auto) => {
                let mut imgs = Vec::new();
                for picture in &auto.text_box_pictures {
                    let rendered = if let Some(s) = sink.as_deref_mut() {
                        let look = PictureLook {
                            alt_text: picture.alt_text.clone(),
                            ..Default::default()
                        };
                        media
                            .iter()
                            .find(|m| m.id == picture.media)
                            .map(|m| s.format_picture(m, picture.size, &look))
                            .unwrap_or_default()
                    } else {
                        serialize_picture(media, picture.media, picture.size, &picture.alt_text, false)
                    };
                    if !rendered.is_empty() {
                        imgs.push(rendered);
                    }
                }
                imgs.join(" ")
            }
            _ => String::new(),
        },
        _ => String::new(),
    }
}

pub(super) fn escape_literal_form_markers(text: &str) -> String {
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

pub(super) fn format_markdown_code_span(text: &str) -> String {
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

pub(super) fn format_text_run(text: &str, fmt: &RunFormat, is_link: bool) -> String {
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

