// SPDX-License-Identifier: AGPL-3.0-only
//! Standalone, structured HTML for visible workbook sheets.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use crate::Error;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ibis_doc_model::{
    CellAlign, CellKind, MediaFormat, MediaId, Placeholder, Presentation, Shape, ShapeId,
    ShapeKind, Sheet, SheetState, Slide,
};

// Bound the rendered grid before allocating or looping over sparse worksheets.
pub const MAX_GRID_CELLS: u64 = 250_000;
/// Maximum cells for single-sheet HTML export.
pub const MAX_SHEET_CELLS: u64 = 1_000_000;

/// Why a single sheet was not exported as HTML.
#[derive(Debug, PartialEq, Eq)]
pub enum SheetHtmlError {
    NoSheet,
    TooLarge { cells: u64 },
}

/// Escape HTML text or attribute values, stripping disallowed ASCII control characters.
/// When `attribute` is false and `newlines_as_br` is true, `\n` (and `\u{b}`) becomes `<br>`.
pub fn escape_html_with_breaks(text: &str, attribute: bool, newlines_as_br: bool) -> String {
    // limit-ok: sized by what is already in memory (a length of something read, not a number the file declares)
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            '\'' if attribute => out.push_str("&#39;"),
            '\r' => {}
            '\n' | '\u{b}' if attribute => out.push(' '),
            '\n' | '\u{b}' if newlines_as_br => out.push_str("<br>"),
            '\u{b}' => out.push('\n'),
            c if (c as u32) < 0x20 && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// Escape HTML text or attribute values, converting line breaks in text to `<br>`.
pub fn escape_html(text: &str, attribute: bool) -> String {
    escape_html_with_breaks(text, attribute, true)
}

fn start_html(title: &str, css: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"UTF-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><meta name=\"generator\" content=\"ibisOffice\"><title>{}</title><style>{css}</style></head><body>",
        escape_html_with_breaks(title, false, false)
    )
}
fn row_visible(s: &Sheet, r: u32) -> bool {
    !s.hidden_rows.contains_key(&r)
        && !s.filtered_rows.contains(&r)
        && s.rows.get(r as usize).is_none_or(|v| *v != 0)
}
fn col_visible(s: &Sheet, c: u32) -> bool {
    !s.hidden_columns.contains_key(&c) && s.columns.get(c as usize).is_none_or(|v| *v != 0)
}

/// Exports the displayed values of every visible worksheet, along with embedded
/// pictures (deduplicated per media ID) and explicit counts of any unsupported
/// floating objects. Hidden sheets, rows and columns are omitted.
pub fn export_workbook_html(p: &Presentation, title: &str) -> Result<Vec<u8>, Error> {
    export_workbook_html_with(p, title, &|_, _| None)
}

/// Exports visible worksheets as HTML, calling `raster` for charts and other
/// worksheet objects (SmartArt, slicers, timelines, controls) and noting any
/// remaining unrendered objects on each sheet.
pub fn export_workbook_html_with(
    p: &Presentation,
    title: &str,
    raster: crate::slides_html::Raster<'_>,
) -> Result<Vec<u8>, Error> {
    let book = p
        .workbook
        .as_ref()
        .ok_or_else(|| Error::new("Workbook data is unavailable"))?;
    let mut body = String::new();
    let mut media_map: BTreeMap<MediaId, &'static str> = BTreeMap::new();
    let mut total = 0u64;
    for sheet_ref in &book.sheets {
        if sheet_ref.state != SheetState::Visible || sheet_ref.other {
            continue;
        }
        let Some(slide) = sheet_ref.slide.and_then(|id| p.slide(id)) else {
            return Err(Error::new("A visible worksheet could not be exported"));
        };
        let Some(sheet) = ibis_doc_model::sheet_calc::sheet_of_slide(slide) else {
            return Err(Error::new("A visible worksheet could not be exported"));
        };
        render_sheet_section(
            p,
            slide,
            sheet,
            Some(&sheet_ref.name),
            MAX_GRID_CELLS,
            &mut total,
            &mut media_map,
            raster,
            &mut body,
        )
        .map_err(|err| match err {
            SheetHtmlError::TooLarge { .. } => {
                Error::new("The workbook is too large or sparse to export as HTML")
            }
            SheetHtmlError::NoSheet => Error::new("A visible worksheet could not be exported"),
        })?;
    }
    finish_html(p, title, body, &media_map).map(String::into_bytes)
}

/// Exports a single worksheet at `slide` index as a standalone HTML page (UTF-8).
pub fn export_sheet_html(p: &Presentation, slide: usize) -> Result<String, SheetHtmlError> {
    export_sheet_html_with(p, slide, &|_, _| None)
}

/// Exports a single worksheet at `slide` index as a standalone HTML page, calling `raster` for charts and objects.
pub fn export_sheet_html_with(
    p: &Presentation,
    slide: usize,
    raster: crate::slides_html::Raster<'_>,
) -> Result<String, SheetHtmlError> {
    export_sheet_html_with_limit(p, slide, MAX_SHEET_CELLS, raster)
}

/// Exports a single worksheet at `slide` index with a caller-specified maximum rendered cell grid limit.
pub fn export_sheet_html_with_limit(
    p: &Presentation,
    slide: usize,
    max_cells: u64,
    raster: crate::slides_html::Raster<'_>,
) -> Result<String, SheetHtmlError> {
    let page = p.slides.get(slide).ok_or(SheetHtmlError::NoSheet)?;
    let sheet = ibis_doc_model::sheet_calc::sheet_of_slide(page).ok_or(SheetHtmlError::NoSheet)?;
    let title = page.name.as_deref().unwrap_or("");
    let mut body = String::new();
    let mut media_map: BTreeMap<MediaId, &'static str> = BTreeMap::new();
    let mut total = 0u64;
    render_sheet_section(
        p,
        page,
        sheet,
        None,
        max_cells,
        &mut total,
        &mut media_map,
        raster,
        &mut body,
    )?;
    finish_html(p, title, body, &media_map).map_err(|_| SheetHtmlError::NoSheet)
}

fn finish_html(
    p: &Presentation,
    title: &str,
    body: String,
    media_map: &BTreeMap<MediaId, &'static str>,
) -> Result<String, Error> {
    let mut css = String::from(
        "body{font:14px system-ui,sans-serif;margin:1.5em}section{margin-bottom:2em}.sheet{overflow:auto}table{border-collapse:collapse}td,th{border:1px solid #aaa;padding:.3em .5em;min-width:3em;white-space:pre-wrap}th{background:#eee}.sheet-pic{background-size:contain;background-repeat:no-repeat;margin:.5em 0}.sheet-object img{max-width:100%;height:auto}.omitted-objects{color:#555;font-size:.9em}",
    );
    let mut media_bytes = 0usize;
    for (id, mime) in media_map {
        if let Some(media) = p.media(*id) {
            media_bytes = media_bytes.saturating_add(media.data.len());
            if media_bytes > crate::slides_html::MAX_MEDIA_BYTES {
                return Err(Error::new(
                    "The workbook media is too large to export as HTML",
                ));
            }
            write!(
                css,
                ".m{}{{background-image:url(data:{mime};base64,{})}}",
                id.0,
                STANDARD.encode(&media.data),
            )
            .unwrap();
        }
    }
    let mut out = start_html(title, &css);
    out.push_str(&body);
    out.push_str("</body></html>");
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn render_sheet_section(
    p: &Presentation,
    slide: &Slide,
    sheet: &Sheet,
    heading: Option<&str>,
    max_cells: u64,
    total: &mut u64,
    media_map: &mut BTreeMap<MediaId, &'static str>,
    raster: crate::slides_html::Raster<'_>,
    body: &mut String,
) -> Result<(), SheetHtmlError> {
    if sheet
        .cells
        .iter()
        .any(|cell| cell.row >= 1_048_576 || cell.column >= 16_384)
        || sheet.merges.iter().any(|m| {
            m.first_row > m.last_row
                || m.first_column > m.last_column
                || m.last_row >= 1_048_576
                || m.last_column >= 16_384
        })
    {
        return Err(SheetHtmlError::TooLarge { cells: u64::MAX });
    }
    body.push_str("<section>");
    if let Some(name) = heading {
        write!(body, "<h2>{}</h2>", escape_html(name, false)).unwrap();
    }
    body.push_str("<div class=\"sheet\"><table>");
    let mut occupied = sheet
        .cells
        .iter()
        .filter(|cell| (!cell.text.is_empty() || cell.style != 0) && row_visible(sheet, cell.row) && col_visible(sheet, cell.column));
    if let Some(first) = occupied.next() {
        let (mut minr, mut maxr, mut minc, mut maxc) =
            (first.row, first.row, first.column, first.column);
        for c in occupied {
            minr = minr.min(c.row);
            maxr = maxr.max(c.row);
            minc = minc.min(c.column);
            maxc = maxc.max(c.column);
        }
        // Include a merged region only if its anchor is visible and present.
        for m in &sheet.merges {
            if row_visible(sheet, m.first_row)
                && col_visible(sheet, m.first_column)
                && sheet.cell(m.first_row, m.first_column).is_some()
            {
                minr = minr.min(m.first_row);
                maxr = maxr.max(m.last_row);
                minc = minc.min(m.first_column);
                maxc = maxc.max(m.last_column);
            }
        }
        let area = (u64::from(maxr) - u64::from(minr) + 1)
            .saturating_mul(u64::from(maxc) - u64::from(minc) + 1);
        *total = total.saturating_add(area);
        if *total > max_cells {
            return Err(SheetHtmlError::TooLarge { cells: *total });
        }
        let rows: Vec<_> = (minr..=maxr).filter(|&r| row_visible(sheet, r)).collect();
        let cols: Vec<_> = (minc..=maxc).filter(|&c| col_visible(sheet, c)).collect();
        let mut covered = BTreeSet::new();
        let mut spans = BTreeMap::new();
        for m in &sheet.merges {
            if !row_visible(sheet, m.first_row)
                    || !col_visible(sheet, m.first_column)
                    || sheet.cell(m.first_row, m.first_column).is_none()
                {
                    continue;
                }
                let mr: Vec<_> = rows
                    .iter()
                    .copied()
                    .filter(|r| *r >= m.first_row && *r <= m.last_row)
                    .collect();
                let mc: Vec<_> = cols
                    .iter()
                    .copied()
                    .filter(|c| *c >= m.first_column && *c <= m.last_column)
                    .collect();
                if mr.is_empty() || mc.is_empty() {
                    continue;
                }
                spans.insert((mr[0], mc[0]), (mr.len(), mc.len()));
                for &r in &mr {
                    for &c in &mc {
                        if (r, c) != (mr[0], mc[0]) {
                            covered.insert((r, c));
                        }
                    }
                }
            }
            body.push_str("<thead><tr><th></th>");
            for &c in &cols {
                write!(
                    body,
                    "<th scope=\"col\">{}</th>",
                    ibis_doc_model::sheet::cell_name(c, 0).trim_end_matches('1')
                )
                .unwrap();
            }
            body.push_str("</tr></thead><tbody>");
            for &r in &rows {
                write!(body, "<tr><th scope=\"row\">{}</th>", r + 1).unwrap();
                for &c in &cols {
                    if covered.contains(&(r, c)) {
                        continue;
                    }
                    let cell = sheet.cell(r, c);
                    write!(
                        body,
                        "<td data-cell=\"{}\"",
                        ibis_doc_model::sheet::cell_name(c, r)
                    )
                    .unwrap();
                    if let Some(&(rs, cs)) = spans.get(&(r, c)) {
                        if rs > 1 {
                            write!(body, " rowspan=\"{rs}\"").unwrap();
                        }
                        if cs > 1 {
                            write!(body, " colspan=\"{cs}\"").unwrap();
                        }
                    }
                    if let Some(cell) = cell {
                        if let Some(st) = sheet.styles.get(cell.style as usize) {
                            let align = match st.align {
                                CellAlign::Left => "left",
                                CellAlign::Center | CellAlign::CenterAcross => "center",
                                CellAlign::Right => "right",
                                _ => match cell.kind {
                                    CellKind::Number => "right",
                                    CellKind::Boolean | CellKind::Error => "center",
                                    _ => "left",
                                },
                            };
                            write!(
                                body,
                                " style=\"text-align:{align};color:#{:06X};",
                                st.color.0 & 0xffffff
                            )
                            .unwrap();
                            if let Some(color) = st.fill {
                                write!(body, "background-color:#{:06X};", color.0 & 0xffffff)
                                    .unwrap();
                            }
                            if st.bold {
                                body.push_str("font-weight:bold;");
                            }
                            if st.italic {
                                body.push_str("font-style:italic;");
                            }
                            if st.underline.enabled() {
                                body.push_str("text-decoration:underline;");
                            }
                            body.push('"');
                        }
                        write!(body, ">{}</td>", escape_html(&cell.text, false)).unwrap();
                    } else {
                        body.push_str("></td>");
                    }
                }
                body.push_str("</tr>");
            }
            body.push_str("</tbody>");
        }
    body.push_str("</table></div>");

    let mut skip: BTreeSet<ShapeId> = BTreeSet::new();
    for shape in &slide.shapes {
        if !slide.hidden_shapes.contains(&shape.id)
            && matches!(shape.kind, ShapeKind::Placeholder(Placeholder::Diagram))
        {
            for id in slide.attached_to(shape.id) {
                skip.insert(id);
            }
        }
    }
    let mut omitted_objects = 0usize;
    for shape in &slide.shapes {
        if slide.hidden_shapes.contains(&shape.id) || skip.contains(&shape.id) {
            continue;
        }
        match &shape.kind {
            ShapeKind::Sheet(_) => {}
            ShapeKind::Chart(_)
            | ShapeKind::Placeholder(_)
            | ShapeKind::Slicer(_)
            | ShapeKind::Timeline(_)
            | ShapeKind::Control(_) => {
                let members: Vec<Shape> =
                    if matches!(shape.kind, ShapeKind::Placeholder(Placeholder::Diagram)) {
                        slide
                            .attached_to(shape.id)
                            .into_iter()
                            .filter_map(|id| slide.shape(id).cloned())
                            .collect()
                    } else {
                        Vec::new()
                    };
                if let Some(png) = raster(shape, &members) {
                    let alt = shape
                        .picture_label(&members)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| match &shape.kind {
                            ShapeKind::Chart(_)
                            | ShapeKind::Placeholder(Placeholder::Chart) => "Chart".to_string(),
                            ShapeKind::Placeholder(Placeholder::Diagram) => {
                                "SmartArt".to_string()
                            }
                            _ => "Object".to_string(),
                        });
                    write!(
                        body,
                        "<p class=\"sheet-object\"><img alt=\"{}\" src=\"data:image/png;base64,{}\"></p>",
                        escape_html(&alt, true),
                        STANDARD.encode(&png),
                    )
                    .unwrap();
                } else {
                    omitted_objects += 1;
                }
            }
            ShapeKind::Picture(pic) => {
                let mime = p.media(pic.media).and_then(|media| match media.format {
                    MediaFormat::Png => Some("image/png"),
                    MediaFormat::Jpeg => Some("image/jpeg"),
                    MediaFormat::Gif => Some("image/gif"),
                    MediaFormat::Webp => Some("image/webp"),
                    MediaFormat::Svg => Some("image/svg+xml"),
                    _ => None,
                });
                if let Some(mime) = mime {
                    media_map.insert(pic.media, mime);
                    let alt = slide
                        .shape_alt_texts
                        .get(&shape.id)
                        .map(|a| a.description.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| pic.alt_text.description.as_str());
                    let w = (shape.frame.width as f64 / 9525.0).round().max(1.0) as u32;
                    let h = (shape.frame.height as f64 / 9525.0).round().max(1.0) as u32;
                    write!(
                        body,
                        "<div class=\"sheet-pic m{}\" role=\"img\" aria-label=\"{}\" style=\"width:{w}px;height:{h}px\"></div>",
                        pic.media.0,
                        escape_html(alt, true),
                    )
                    .unwrap();
                } else {
                    omitted_objects += 1;
                }
            }
            _ => {
                omitted_objects += 1;
            }
        }
    }
    if omitted_objects > 0 {
        write!(
            body,
            "<p class=\"omitted-objects\" data-omitted-objects=\"{omitted_objects}\">{omitted_objects} worksheet object(s) (charts, shapes, or drawings) are not included in this HTML export.</p>",
        )
        .unwrap();
    }
    body.push_str("</section>");
    Ok(())
}
