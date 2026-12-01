// SPDX-License-Identifier: AGPL-3.0-only
//! Text preview for OASYS online and OASYS/Win documents.
//!
//! The record layout is described in https://w.atwiki.jp/ooooasys/pages/12.html
//! and https://note.com/ja7rhk/n/nd9b44bba8108. The LODE 0.26 archive
//! contains an original document with this layout.

use ibis_doc_model::{Block, FlowParagraph, FlowRun, FlowRunKind, FlowRunStyle, ParaFormat};

use crate::{Kind, Opened};

mod oa2;

const BODY_OFFSET: usize = 0x300;
const COLUMNS_OFFSET: usize = 0x274;
const BLOCK_BYTES: usize = 1024;
const LINE_ATTRIBUTES: usize = 5;
const LIMIT_BYTES: usize = 4 * 1024 * 1024;
const LIMIT_LINES: usize = 20_000;

const INVALID: &str = "Unsupported or damaged OASYS document";
const LIMIT: &str = "OASYS document exceeds the text preview size limit";

pub fn open(data: &[u8], notice: &str) -> Result<Opened, String> {
    let fixed_width = oa2::matches_header(data);
    let pages = text_pages(data).map_err(str::to_owned)?;
    let bytes = crate::blank_file(Kind::Document).map_err(|error| error.to_string())?;
    let mut opened = crate::open(bytes).map_err(|error| error.to_string())?;
    let flow = opened.presentation.flow.as_mut().ok_or(INVALID)?;
    let mut body = vec![paragraph(1, notice.to_owned(), false, false)];
    for (page_index, page) in pages.into_iter().enumerate() {
        for (line_index, line) in page.into_iter().enumerate() {
            body.push(paragraph(
                body.len() as u32 + 1,
                line,
                page_index > 0 && line_index == 0,
                fixed_width,
            ));
        }
    }
    std::sync::Arc::make_mut(flow).body = body;
    Ok(opened)
}

fn paragraph(id: u32, text: String, page_break: bool, fixed_width: bool) -> Block {
    let mut style = FlowRunStyle::default();
    if fixed_width {
        // Use the document renderer's existing full-/half-width advance metrics.
        style.font = Some("MS Gothic".into());
        style.east_asian_font = style.font.clone();
        style.h_ansi_font = style.font.clone();
    }

    Block::Paragraph(FlowParagraph {
        id,
        runs: vec![FlowRun::new(FlowRunKind::Text(text), style)],
        page_break_before: page_break,
        direct: ParaFormat {
            page_break_before: page_break.then_some(true),
            before: Some(0),
            after: Some(0),
            auto_space_letters: fixed_width.then_some(false),
            auto_space_digits: fixed_width.then_some(false),
            ..Default::default()
        },
        ..Default::default()
    })
}

/// Identify the DOS online wrapper, including files exported with a .BIN suffix.
pub fn has_online_signature(data: &[u8]) -> bool {
    matches!(data.get(..5), Some([0xf0, 0xf2, _, 0xd6, 0xc1]))
}

pub fn text_pages(data: &[u8]) -> Result<Vec<Vec<String>>, &'static str> {
    if data.len() > LIMIT_BYTES {
        return Err(LIMIT);
    }
    if oa2::matches_header(data) {
        return oa2::lines(data).map(|lines| vec![lines]);
    }
    let body = data.get(BODY_OFFSET..).ok_or(INVALID)?;
    if !has_online_signature(data) || body.is_empty() || body.len() % BLOCK_BYTES != 0 {
        return Err(INVALID);
    }
    let columns = usize::from(data[COLUMNS_OFFSET]);
    if !(10..=200).contains(&columns) || data[COLUMNS_OFFSET + 1] != data[COLUMNS_OFFSET] {
        return Err(INVALID);
    }

    let text_bytes = columns * 2;
    let mut pages = Vec::new();
    let mut page = Vec::new();
    let mut lines = 0;
    for block in body.chunks_exact(BLOCK_BYTES) {
        let records = block.chunks_exact(text_bytes + LINE_ATTRIBUTES);
        if records.remainder().iter().any(|&byte| byte != 0) {
            return Err(INVALID);
        }
        for record in records {
            if record.iter().all(|&byte| byte == 0) {
                continue;
            }
            let (text, attributes) = record.split_at(text_bytes);
            let page_break = match attributes {
                [0, 0, 0, 0, 0] => false,
                [0x81, 0, 0, 0, 0] => true,
                _ => return Err(INVALID),
            };
            if lines == LIMIT_LINES {
                return Err(LIMIT);
            }
            lines += 1;
            page.push(decode_line(text));
            if page_break {
                pages.push(std::mem::take(&mut page));
            }
        }
    }
    if !page.is_empty() {
        pages.push(page);
    }
    if pages
        .iter()
        .flatten()
        .all(|line| line.trim_matches([' ', '\u{3000}', '\u{fffd}']).is_empty())
    {
        return Err(INVALID);
    }
    Ok(pages)
}

fn decode_line(bytes: &[u8]) -> String {
    let mut text = String::new();
    for pair in bytes.chunks_exact(2) {
        let high = pair[0] & 0x7f;
        let low = pair[1] & 0x7f;
        match (pair[0] & 0x80, pair[1] & 0x80, high, low) {
            (0, 0, 0x2f, 0x22) | (0, 0, 0, 0) => break,
            (0, 0, 0x2f, 0x24 | 0x25) => text.push('\u{3000}'),
            (0, 0x80, 0x20..=0x7e, 0x20..=0x7e) => {
                text.push(char::from(high));
                if low != b'_' {
                    text.push(char::from(low));
                }
            }
            // The 30AX converter maps this extension range to circled numbers 1–20.
            (_, 0, 0x29, 0x49..=0x5c) => {
                let codepoint = u32::from('①') + u32::from(low - 0x49);
                text.push(char::from_u32(codepoint).unwrap_or('\u{fffd}'));
            }
            (_, 0, 0x21..=0x27 | 0x30..=0x74, 0x21..=0x7e) => {
                let euc = [high | 0x80, low | 0x80];
                match encoding_rs::EUC_JP.decode_without_bom_handling_and_without_replacement(&euc)
                {
                    Some(decoded) => text.push_str(&decoded),
                    None => text.push('\u{fffd}'),
                }
            }
            _ => text.push('\u{fffd}'),
        }
    }
    text.truncate(text.trim_end_matches([' ', '\u{3000}']).len());
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYNTHETIC: &[u8] = include_bytes!("../../../test/fixtures/oasys/synthetic.oas");

    #[test]
    fn extracts_literal_lines_and_explicit_page_breaks() {
        assert_eq!(
            text_pages(SYNTHETIC).unwrap(),
            [vec!["日本"], vec!["ABC\u{fffd}"]]
        );
        let opened = open(SYNTHETIC, "Text preview").unwrap();
        let flow = opened.presentation.flow.unwrap();
        assert_eq!(flow.body.len(), 3);
        assert!(matches!(&flow.body[2], Block::Paragraph(line) if line.page_break_before));
    }

    #[test]
    fn decodes_online_circled_numbers() {
        assert_eq!(
            decode_line(&[0x29, 0x48, 0x29, 0x49, 0xa9, 0x52, 0x29, 0x5c, 0x29, 0x5d]),
            "�①⑩⑳�"
        );
    }

    #[test]
    fn extracts_oa2_text_and_frame_codes() {
        let data = include_bytes!("../../../test/fixtures/oasys/synthetic.oa2");
        assert_eq!(
            text_pages(data).unwrap(),
            [vec!["┌─┐", "│日本ｵｱｼｽABC│", "└─┘", "�Z"]]
        );
        assert!(open(data, "Text preview").is_ok());

        // Truncate the final marker, corrupt a declared length, or lose DOS EOF.
        assert!(text_pages(&data[..data.len() - 1]).is_err());
        let mut malformed = data.to_vec();
        malformed[10..12].copy_from_slice(&u16::MAX.to_be_bytes());
        assert!(text_pages(&malformed).is_err());
        let mut missing_eof = data.to_vec();
        missing_eof[data.len() - 13] = b'X';
        assert!(text_pages(&missing_eof).is_err());
    }

    #[test]
    fn rejects_invalid_and_unrecognized_records() {
        let mut data = SYNTHETIC.to_vec();
        assert!(text_pages(&data[..data.len() - 1]).is_err());
        data[BODY_OFFSET + 20] = 1;
        assert!(text_pages(&data).is_err());
        data[COLUMNS_OFFSET] = 0;
        assert!(text_pages(&data).is_err());
        assert!(text_pages(&[0xf0, 0xf2]).is_err());
    }
}
