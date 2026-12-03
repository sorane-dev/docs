// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Deterministic text-only projection for a sanitized copy.

use ibis_ooxml::zip::Archive;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::sync::Arc;

pub const MAX_INPUT_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_TEXT_BYTES: usize = 8 * 1024 * 1024;

/// Copy profiles for the document service. IDs are stable across clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SanitizationLevel {
    Editable = 1,
    ValuesAndAppearance = 2,
    ViewOnly = 3,
    TextOnly = 4,
}

impl TryFrom<u64> for SanitizationLevel {
    type Error = &'static str;

    fn try_from(value: u64) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::Editable),
            2 => Ok(Self::ValuesAndAppearance),
            3 => Ok(Self::ViewOnly),
            4 => Ok(Self::TextOnly),
            _ => Err("Sanitization level must be 1, 2, 3, or 4"),
        }
    }
}

fn normalize(in_text: &str, output: &mut String) -> Result<(), crate::Error> {
    let mut chars = in_text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                output.push('\n');
            }
            ch if ch.is_control() && !matches!(ch, '\n' | '\t') => {}
            _ => output.push(ch),
        }
        if output.len() > MAX_TEXT_BYTES {
            return Err(crate::Error::new(
                "Plain-text output exceeds its size limit",
            ));
        }
    }
    Ok(())
}

fn finish(mut output: String) -> Result<String, crate::Error> {
    if output.trim().is_empty() {
        return Err(crate::Error::new("No readable text was extracted"));
    }
    if !output.ends_with('\n') {
        output.push('\n');
    }
    if output.len() > MAX_TEXT_BYTES {
        return Err(crate::Error::new(
            "Plain-text output exceeds its size limit",
        ));
    }
    Ok(output)
}

/// Keep Unicode text and line boundaries while removing control characters.
/// The output is for storage and display as plain text.
pub fn plain_text(input: &str) -> Result<String, crate::Error> {
    let mut output = String::new();
    normalize(input.strip_prefix('\u{feff}').unwrap_or(input), &mut output)?;
    finish(output)
}

/// Project Markdown to text, retaining link labels and table separators.
/// Raw HTML, metadata and resource URLs are excluded.
pub fn markdown_to_text(input: &str) -> Result<String, crate::Error> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut output = String::new();
    let mut cells = 0;
    let mut metadata = false;
    for event in Parser::new_ext(input.strip_prefix('\u{feff}').unwrap_or(input), options) {
        match event {
            Event::Start(Tag::MetadataBlock(_)) => metadata = true,
            Event::End(TagEnd::MetadataBlock(_)) => metadata = false,
            _ if metadata => continue,
            Event::Text(text) | Event::Code(text) => normalize(&text, &mut output)?,
            Event::Start(Tag::TableHead | Tag::TableRow) => cells = 0,
            Event::Start(Tag::TableCell) => {
                if cells > 0 {
                    output.push('\t');
                }
                cells += 1;
            }
            Event::SoftBreak
            | Event::HardBreak
            | Event::Rule
            | Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::Item
                | TagEnd::CodeBlock
                | TagEnd::TableHead
                | TagEnd::TableRow,
            ) => {
                if !output.is_empty() && !output.ends_with('\n') {
                    output.push('\n');
                }
            }
            _ => {}
        }
        if output.len() > MAX_TEXT_BYTES {
            return Err(crate::Error::new(
                "Plain-text output exceeds its size limit",
            ));
        }
    }
    finish(output)
}

/// Validate archive budgets and the claimed family before using the ordinary
/// Office reader. Accept only the OOXML packages selected by this profile.
pub fn ooxml_to_text(data: &[u8], extension: &str) -> Result<String, crate::Error> {
    if data.len() > MAX_INPUT_BYTES {
        return Err(crate::Error::new("Office input exceeds its size limit"));
    }
    if ibis_ooxml::encryption::is_encrypted(data) {
        return Err(crate::Error::new(
            "Unlock the Office document locally first",
        ));
    }
    let expected = match extension {
        "docx" | "docm" => "word/document.xml",
        "xlsx" | "xlsm" => "xl/workbook.xml",
        "pptx" | "pptm" => "ppt/presentation.xml",
        _ => return Err(crate::Error::new("No text profile for this Office format")),
    };
    let archive =
        Archive::new(Arc::from(data)).map_err(|error| crate::Error::new(error.to_string()))?;
    let has = |name: &str| archive.entries().iter().any(|entry| entry.name == name);
    let families = [
        "word/document.xml",
        "xl/workbook.xml",
        "ppt/presentation.xml",
    ];
    if !has("[Content_Types].xml")
        || !has(expected)
        || families.iter().filter(|name| has(name)).count() != 1
    {
        return Err(crate::Error::new(
            "The Office package does not match the declared format",
        ));
    }
    let mut total = 0usize;
    for entry in archive.entries() {
        total = total
            .checked_add(entry.size)
            .ok_or_else(|| crate::Error::new("Office archive expansion limit exceeded"))?;
        if archive.entries().len() > 8192
            || total > 128 * 1024 * 1024
            || entry.size > 16 * 1024 * 1024
            || entry.meta.flags & 1 != 0
            || entry.method == 0 && entry.compressed_size != entry.size
        {
            return Err(crate::Error::new(
                "An Office part exceeds the expansion policy or is encrypted",
            ));
        }
    }
    drop(archive);
    let opened = crate::open(data.to_vec())?;
    if matches!(extension, "xlsx" | "xlsm") {
        return workbook_to_text(&opened.presentation);
    }
    let markdown = crate::markdown::export_presentation_to_markdown(&opened.presentation)?;
    markdown_to_text(&markdown)
}

fn workbook_to_text(presentation: &ibis_doc_model::Presentation) -> Result<String, crate::Error> {
    let book = presentation
        .workbook
        .as_ref()
        .ok_or_else(|| crate::Error::new("Workbook has no worksheet metadata"))?;
    let mut output = String::new();
    for sheet in &book.sheets {
        if sheet.other || sheet.state != ibis_doc_model::SheetState::Visible {
            continue;
        }
        let Some(sheet_data) = sheet
            .slide
            .and_then(|slide| presentation.slide(slide))
            .and_then(ibis_doc_model::sheet_calc::sheet_of_slide)
        else {
            continue;
        };
        let mut cells: Vec<_> = sheet_data
            .cells
            .iter()
            .filter(|cell| {
                !cell.text.is_empty()
                    && !sheet_data.hidden_rows.contains_key(&cell.row)
                    && !sheet_data.hidden_columns.contains_key(&cell.column)
                    && sheet_data
                        .rows
                        .get(cell.row as usize)
                        .is_none_or(|extent| *extent != 0)
                    && sheet_data
                        .columns
                        .get(cell.column as usize)
                        .is_none_or(|extent| *extent != 0)
            })
            .collect();
        if cells.is_empty() {
            continue;
        }
        cells.sort_by_key(|cell| (cell.row, cell.column));
        if !output.is_empty() {
            output.push('\n');
        }
        normalize(&sheet.name, &mut output)?;
        output.push('\n');
        for cell in cells {
            output.push_str(&ibis_doc_model::cell_name(cell.column, cell.row));
            output.push('\t');
            normalize(&cell.text, &mut output)?;
            output.push('\n');
        }
    }
    finish(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_projection_keeps_text_without_metadata_or_resource_targets() {
        let text = "---\ntitle: Hidden metadata\n---\n# 見出し\n\n[表示名](https://example.invalid/private)\n\n![図の説明](https://example.invalid/image)\n\n<script>discard_me</script>\n\n| 列 A | 列 B |\n| --- | --- |\n| 値 | 42 |\n";
        let projected = markdown_to_text(text).unwrap();
        for expected in ["見出し", "表示名", "図の説明", "列 A\t列 B", "値\t42"] {
            assert!(projected.contains(expected), "{projected:?}");
        }
        for removed in [
            "Hidden metadata",
            "example.invalid",
            "discard_me",
            "<script",
            "| ---",
        ] {
            assert!(!projected.contains(removed), "{projected:?}");
        }
        assert_eq!(markdown_to_text(text).unwrap(), projected);
    }

    #[test]
    fn raw_text_retains_unicode_but_strips_terminal_controls() {
        assert_eq!(
            plain_text("\u{feff}日本語\r\nA\u{1b}B\0").unwrap(),
            "日本語\nAB\n"
        );
        assert!(plain_text("\u{1b}\n").is_err());
    }

    #[test]
    fn a_zip_with_multiple_office_families_is_rejected() {
        use ibis_ooxml::zip::{EntryMeta, Writer};
        let mut zip = Writer::new();
        for part in [
            "[Content_Types].xml",
            "word/document.xml",
            "xl/workbook.xml",
        ] {
            zip.add(part, EntryMeta::new(), b"<document/>").unwrap();
        }
        assert!(ooxml_to_text(&zip.finish().unwrap(), "docx").is_err());
    }
}
