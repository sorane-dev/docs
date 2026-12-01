// SPDX-License-Identifier: AGPL-3.0-only
//! The OASYS/Win container and DOS text stream observed in the two PRTY samples.

use super::{INVALID, LIMIT, LIMIT_LINES};

const HEADER: &[u8] = &[0xf1, 0x10, 0x80, 0x00];
const DESCRIPTOR_START: &[u8] = &[0xf7, 0x7e, 0x80, 0x00];
const SECTION_START: &[u8] = &[0xf1, 0x04, 0x80, 0x00];
const DOS_TEXT: &[u8] = &[0x35, 0xc4, 0xd6, 0xe2, 0xe3, 0xe7, 0xe3, 0x40, 0x40];

pub(super) fn matches_header(data: &[u8]) -> bool {
    data.strip_prefix(HEADER)
        .is_some_and(|body| body.starts_with(DESCRIPTOR_START))
}

pub(super) fn lines(data: &[u8]) -> Result<Vec<String>, &'static str> {
    let mut remaining = data.strip_prefix(HEADER).ok_or(INVALID)?;
    let mut text = None;
    while !remaining.is_empty() {
        remaining = remaining.strip_prefix(DESCRIPTOR_START).ok_or(INVALID)?;
        let mut descriptor = take_record(&mut remaining, [0xf1, 0x11])?;
        let is_text = take_record(&mut descriptor, [0xf4, 0x00])? == DOS_TEXT;
        remaining = remaining.strip_prefix(SECTION_START).ok_or(INVALID)?;
        if !remaining.starts_with(&[0xf0, 0x04]) {
            return Err(INVALID);
        }
        if is_text && text.is_some() {
            return Err(INVALID);
        }
        let mut payload = Vec::new();
        while remaining.starts_with(&[0xf0, 0x04]) {
            let chunk = take_record(&mut remaining, [0xf0, 0x04])?;
            if is_text {
                payload.extend_from_slice(chunk);
            }
        }
        if is_text {
            text = Some(payload);
        }
        while let Some(rest) = remaining.strip_prefix(&[0xf0, 0x00, 0x00, 0x00]) {
            remaining = rest;
        }
    }

    let text = text.as_deref().ok_or(INVALID)?;
    let body = text.strip_suffix(&[0x1a]).ok_or(INVALID)?;
    if body.contains(&0x1a) {
        return Err(INVALID);
    }
    let body = body.strip_suffix(b"\r\n").unwrap_or(body);
    let mut lines = Vec::new();
    for line in body.split(|&byte| byte == b'\n') {
        if lines.len() == LIMIT_LINES {
            return Err(LIMIT);
        }
        lines.push(decode_line(line.strip_suffix(b"\r").unwrap_or(line)));
    }
    if lines
        .iter()
        .all(|line| line.trim_matches([' ', '\u{3000}', '\u{fffd}']).is_empty())
    {
        return Err(INVALID);
    }
    Ok(lines)
}

fn take_record<'a>(remaining: &mut &'a [u8], tag: [u8; 2]) -> Result<&'a [u8], &'static str> {
    let [high, low, rest @ ..] = remaining.strip_prefix(&tag).ok_or(INVALID)? else {
        return Err(INVALID);
    };
    let (record, tail) = rest
        .split_at_checked(usize::from(u16::from_be_bytes([*high, *low])))
        .ok_or(INVALID)?;
    *remaining = tail;
    Ok(record)
}

// These paired markers occur around inline text in the PRTY files. The values
// of the three style properties are opaque. Recognize only the observed encoding.
const STYLED_START: &[u8] = b"\xef\xc0\xa2\xef\xcc05\x27\x22 \xef\xcc05b\x22 \xef\xcc05b\x24 ";
const STYLED_END: &[u8] = b"\xef\xc0\xc1";
const SYMBOL_START: &[u8] = b"\xef\xc02";
const SYMBOL_END: &[u8] = b"\xef\xc03";

fn decode_line(mut bytes: &[u8]) -> String {
    let last_style_end = bytes
        .windows(STYLED_END.len())
        .rposition(|window| window == STYLED_END)
        .map_or(usize::MAX, |offset| bytes.len() - offset);
    let mut styled = false;
    let mut text = String::new();
    while let [first, rest @ ..] = bytes {
        if !styled
            && bytes.len() > last_style_end
            && let Some(body) = bytes.strip_prefix(STYLED_START)
        {
            styled = true;
            bytes = body;
            continue;
        }
        if styled && let Some(tail) = bytes.strip_prefix(STYLED_END) {
            styled = false;
            bytes = tail;
            continue;
        }
        if let Some(body) = bytes.strip_prefix(SYMBOL_START)
            && let [0x81, symbol @ (0x99 | 0x9a), tail @ ..] = body
            && let Some(tail) = tail.strip_prefix(SYMBOL_END)
        {
            text.push(if *symbol == 0x99 { '☆' } else { '★' });
            bytes = tail;
            continue;
        }
        let (end, ruling) = match (*first, rest.first()) {
            // Compare the top, sides and bottom of the frame in both samples.
            (0xfc, Some(code @ 0x9f..=0xa6)) => (
                2,
                Some(['─', '─', '│', '│', '┌', '┐', '└', '┘'][usize::from(*code - 0x9f)]),
            ),
            (0x81..=0x9f | 0xe0..=0xfc, Some(0x40..=0x7e | 0x80..=0xfc)) => (2, None),
            _ => (1, None),
        };
        if let Some(ruling) = ruling {
            text.push(ruling);
        } else if first.is_ascii_control() && *first != b'\t' {
            text.push('\u{fffd}');
        } else if let Some(decoded) = encoding_rs::SHIFT_JIS
            .decode_without_bom_handling_and_without_replacement(&bytes[..end])
        {
            text.push_str(&decoded);
        } else {
            text.push('\u{fffd}');
        }
        bytes = &bytes[end..];
    }
    text.truncate(text.trim_end_matches([' ', '\u{3000}']).len());
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_observed_inline_styles_without_losing_the_text() {
        let mut line = Vec::new();
        line.extend(SYMBOL_START);
        line.extend([0x81, 0x99]);
        line.extend(SYMBOL_END);
        line.extend(STYLED_START);
        line.extend([0x81, 0xf4, b'A']);
        line.extend(STYLED_END);
        line.extend(b"!");
        assert_eq!(decode_line(&line), "☆♪A!");
        assert_eq!(decode_line(&[0xec, 0xc8, b'A']), "�A");
        assert!(decode_line(STYLED_START).contains('�'));
        assert!(decode_line(&[0xef, 0xc0, b'2', 0x81, 0x99]).contains('�'));
    }
}
