// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/80#issuecomment-6868471583)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Pairwise comparison of explicitly typed fields.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use super::{array_value, err, number};
use crate::eval::convert::{date_from_serial, serial_from_date};
use crate::eval::{Ctx, Value};
use crate::formula::Expr;
use crate::japanese_date::{DateRange, parse_date};
use crate::value::CellError;

// The Unicode code charts cross-reference REPLACEMENT CHARACTER and SUB.
const ENCODING_SUBSTITUTES: &[char] = &['\u{fffd}', '\u{001a}'];

// Geta and black circle are used by some legacy Japanese conversions,
// including exports of Juki data. JPKI carries substitution positions separately.
const LEGACY_JAPANESE_SUBSTITUTES: &[char] = &['\u{3013}', '\u{25cf}'];

// Other conventional placeholders accepted by field matching.
const FIELD_PLACEHOLDERS: &[char] = &['\u{25a0}', '\u{003f}', '\u{ff1f}'];

pub(super) fn field_match(ctx: &mut Ctx, args: &[Expr]) -> Value {
    let args: Vec<_> = args.iter().map(|arg| ctx.eval_scalar_or_array(arg)).collect();
    // A single address is broadcast unchanged across the other argument.
    // Keep even a failed normalization, so it is not retried for each row.
    let fixed_addresses = if stable_text(&args[2]).is_some_and(|mode| mode.eq_ignore_ascii_case("address"))
        && args.iter().any(|value| matches!(value, Value::Array(_)))
    {
        [stable_text(&args[0]).map(address_key), stable_text(&args[1]).map(address_key)]
    } else {
        [None, None]
    };
    ctx.map_values(args, &mut |ctx, values| {
        if let Some(error) = values.iter().find_map(|value| match value {
            Value::Error(error) => Some(*error),
            _ => None,
        }) {
            return err(error);
        }
        let Value::Text(mode) = &values[2] else {
            return err(CellError::Value);
        };
        let (left, right) = (&values[0], &values[1]);
        let rest = &values[3..];
        match compare_field_values(ctx.book, ctx.date1904(), mode, left, right, rest, &fixed_addresses) {
            Ok(Some(rank)) => number(f64::from(rank)),
            Ok(None) => err(CellError::NA),
            Err(error) => err(error),
        }
    })
}

/// Compare two cell values using `SORANE.FIELDMATCH` semantics without formula evaluation.
/// Returns `Ok(Some(2))` for match, `Ok(Some(1))` for review/fuzzy match, `Ok(Some(0))` for mismatch,
/// `Ok(None)` when not comparable (`#N/A`), or `Err(CellError)` for invalid mode/input.
pub fn field_match_grade(
    book: &dyn crate::eval::Book,
    date1904: bool,
    mode: &str,
    left: &crate::CellValue,
    right: &crate::CellValue,
) -> Result<Option<u8>, CellError> {
    let left_val = Value::from(left.clone());
    let right_val = Value::from(right.clone());
    compare_field_values(book, date1904, mode, &left_val, &right_val, &[], &[None, None])
}

fn compare_field_values(
    book: &dyn crate::eval::Book,
    date1904: bool,
    mode: &str,
    left: &Value,
    right: &Value,
    rest: &[Value],
    fixed_addresses: &[Option<Option<String>>; 2],
) -> Result<Option<u8>, CellError> {
    if mode.eq_ignore_ascii_case("name-with-kana") {
        let [left_kana, right_kana] = rest else {
            return Err(CellError::Value);
        };
        let name = super::name_match::compare(left, right, is_default_wildcard, |c| book.name_variant_cluster(c));
        let kana = super::kana_match::compare_optional(left_kana, right_kana);
        Ok(name.zip(kana).map(|(name, kana)| name.min(kana)))
    } else if rest.len() > 1 {
        Err(CellError::Value)
    } else if mode.eq_ignore_ascii_case("address") || mode.eq_ignore_ascii_case("name") {
        let extra = match rest.first() {
            None | Some(Value::Empty) => "",
            Some(Value::Text(text)) => text,
            _ => return Err(CellError::Value),
        };
        let extra: HashSet<char> = extra.chars().collect();
        let wildcard = |c| is_wildcard(c, &extra);
        if mode.eq_ignore_ascii_case("name") {
            Ok(super::name_match::compare(left, right, wildcard, |c| book.name_variant_cluster(c)))
        } else {
            Ok(match_addresses(book, text_value(left).unwrap_or(""), text_value(right).unwrap_or(""), fixed_addresses, wildcard))
        }
    } else if !rest.is_empty() {
        Err(CellError::Value)
    } else if mode.eq_ignore_ascii_case("date") {
        Ok(compare_dates(left, right, date1904))
    } else if mode.eq_ignore_ascii_case("phone") {
        Ok(super::contact_match::compare_phones(left, right))
    } else if mode.eq_ignore_ascii_case("postal") {
        Ok(super::contact_match::compare_postal_codes(left, right))
    } else if mode.eq_ignore_ascii_case("email") {
        Ok(compare_keys(left, right, |v| super::identifier_match::email_key(text_value(v)?)))
    } else if mode.eq_ignore_ascii_case("corporate-number") {
        use super::identifier_match::corporate_number;
        let pair = corporate_number(left).zip(corporate_number(right));
        Ok(pair.and_then(|(a, b)| {
            if a != b {
                Some(0)
            } else if book.corporate_number_is_listed(&a) == Some(false) {
                None
            } else {
                Some(2)
            }
        }))
    } else if mode.eq_ignore_ascii_case("invoice-registration") {
        Ok(invoice_registration(book, left, right, date1904))
    } else if mode.eq_ignore_ascii_case("corporate-address") {
        Ok(super::identifier_match::corporate_number(left).zip(text_value(right)).and_then(|(number, supplied)| {
            let official = book.registered_corporate_address(&number)?;
            match_addresses(book, &official, supplied, &[None, None], is_default_wildcard)
        }))
    } else if mode.eq_ignore_ascii_case("corporate-name") {
        Ok(corporate_name_match(book, left, right))
    } else if mode.eq_ignore_ascii_case("mynumber") {
        Ok(compare_keys(left, right, super::identifier_match::mynumber))
    } else if mode.eq_ignore_ascii_case("drivers-license") {
        Ok(super::identifier_match::compare_drivers_licenses(left, right))
    } else if mode.eq_ignore_ascii_case("passport-jp") {
        Ok(compare_keys(left, right, super::identifier_match::japanese_passport_number))
    } else if mode.eq_ignore_ascii_case("kana") {
        Ok(text_value(left).zip(text_value(right)).and_then(|(a, b)| super::kana_match::compare(a, b)))
    } else if mode.eq_ignore_ascii_case("gender") {
        Ok(compare_keys(left, right, |v| gender_key(text_value(v)?)))
    } else {
        Err(CellError::Value)
    }
}

/// Combine explicit field grades, retaining conflicts and missing evidence.
pub(super) fn record_match(ctx: &mut Ctx, args: &[Expr]) -> Value {
    if let [range] = args {
        return match ctx.eval_array(range) {
            Value::Array(a) if a.rows == 1 => record_grade(&a.data),
            Value::Array(a) if a.columns != 0 => {
                let grades = a.data.chunks_exact(a.columns).map(record_grade).collect();
                array_value(a.rows, 1, grades)
            }
            Value::Array(_) => err(CellError::Calc),
            value => record_grade(std::slice::from_ref(&value)),
        };
    }
    ctx.map_args(args, |_, values| record_grade(values))
}

fn record_grade(values: &[Value]) -> Value {
    let mut rank = 2.0_f64;
    let mut compared = false;
    for value in values {
        match value {
            Value::Number(n @ (0.0 | 1.0 | 2.0)) => {
                compared = true;
                rank = rank.min(*n);
            }
            Value::Empty | Value::Error(CellError::NA) => rank = rank.min(1.0),
            Value::Text(text) if text.trim().is_empty() => rank = rank.min(1.0),
            Value::Error(error) => return err(*error),
            _ => return err(CellError::Value),
        }
    }
    if compared { number(rank) } else { err(CellError::NA) }
}

fn corporate_name_match(book: &dyn crate::eval::Book, number: &Value, name: &Value) -> Option<u8> {
    let number = super::identifier_match::corporate_number(number)?;
    let supplied = text_value(name)?.trim();
    let official = book.registered_corporate_name(&number)?;
    let official = official.trim();
    if supplied.is_empty() || official.is_empty() {
        return None;
    }
    if supplied == official {
        return Some(2);
    }
    let normalize = |text: &str| {
        text.chars().filter(|c| !c.is_whitespace()).map(fold_ascii_width).collect::<String>()
            .replace("(株)", "株式会社").replace("㈱", "株式会社")
            .replace("(有)", "有限会社").replace("㈲", "有限会社")
    };
    Some(u8::from(normalize(supplied) == normalize(official)))
}

fn compare_keys<T: Eq>(left: &Value, right: &Value, key: impl Fn(&Value) -> Option<T>) -> Option<u8> {
    Some(if key(left)? == key(right)? { 2 } else { 0 })
}

fn text_value(value: &Value) -> Option<&str> {
    match value {
        Value::Text(text) => Some(text),
        _ => None,
    }
}

fn compare_dates(left: &Value, right: &Value, date1904: bool) -> Option<u8> {
    let left = date_range(left, date1904)?;
    let right = date_range(right, date1904)?;
    Some(if left.last < right.first || right.last < left.first {
        0
    } else if left.complete && right.complete && !left.inferred && !right.inferred {
        2
    } else {
        1
    })
}

fn invoice_registration(book: &dyn crate::eval::Book, number: &Value, date: &Value, date1904: bool) -> Option<u8> {
    let folded: String = text_value(number)?.trim().chars().map(fold_ascii_width).collect();
    let digits = folded.strip_prefix(['T', 't'])?;
    if digits.len() != 13 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let date = date_range(date, date1904)?;
    if !date.complete || date.inferred {
        return None;
    }
    let (year, month, day) = date.first;
    let day = u32::try_from(year).ok()? * 10_000 + month * 100 + day;
    book.invoice_registration_on(digits.parse().ok()?, day)
        .map(|active| if active { 2 } else { 0 })
}

fn date_range(value: &Value, date1904: bool) -> Option<DateRange> {
    match value {
        Value::Text(text) => parse_date(text, true).ok(),
        Value::Number(serial) => {
            let last_serial = serial_from_date(9999, 12, 31, date1904);
            if !(0.0..=last_serial as f64).contains(serial) || serial.fract() != 0.0 {
                return None;
            }
            if !date1904 && matches!(*serial as i64, 0 | 60) {
                return None;
            }
            let day = date_from_serial(*serial as i64, date1904);
            Some(DateRange {
                first: day,
                last: day,
                inferred: false,
                complete: true,
            })
        }
        _ => None,
    }
}

pub(super) fn fold_ascii_width(c: char) -> char {
    match c {
        '！'..='～' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
        _ => c,
    }
}

fn gender_key(text: &str) -> Option<bool> {
    let text: String = text.trim().chars().map(|c| fold_ascii_width(c).to_ascii_lowercase()).collect();
    match text.as_str() {
        "男" | "男性" | "m" | "male" => Some(true),
        "女" | "女性" | "f" | "female" => Some(false),
        _ => None,
    }
}

fn is_default_wildcard(c: char) -> bool {
    ENCODING_SUBSTITUTES.contains(&c) || LEGACY_JAPANESE_SUBSTITUTES.contains(&c) || FIELD_PLACEHOLDERS.contains(&c)
}

fn is_wildcard(c: char, extra: &HashSet<char>) -> bool {
    is_default_wildcard(c)
        || (c.is_alphabetic() || matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{ffffd}' | '\u{100000}'..='\u{10fffd}')) && extra.contains(&c)
}

fn stable_text(value: &Value) -> Option<&str> {
    match value {
        Value::Array(array) if array.rows == 1 && array.columns == 1 => text_value(array.get(0, 0)),
        value => text_value(value),
    }
}

fn address_with_fixed<'a>(text: &'a str, fixed: &'a Option<Option<String>>) -> Option<Cow<'a, str>> {
    match fixed {
        Some(key) => key.as_deref().map(Cow::Borrowed),
        None => address_key(text).map(Cow::Owned),
    }
}

fn match_addresses(
    book: &dyn crate::eval::Book,
    left: &str,
    right: &str,
    fixed: &[Option<Option<String>>; 2],
    wildcard: impl Fn(char) -> bool + Copy,
) -> Option<u8> {
    let left_norm = address_with_fixed(left, &fixed[0])?;
    let right_norm = address_with_fixed(right, &fixed[1])?;
    let heuristic = compare_addresses(&left_norm, &right_norm, wildcard);
    if heuristic != Some(0) || left_norm.chars().chain(right_norm.chars()).any(wildcard) {
        return heuristic;
    }
    let pair = book.reconcile_address(&left_norm).zip(book.reconcile_address(&right_norm));
    match pair {
        Some((a, b)) if a.town_key == b.town_key && a.residual == b.residual => Some(1),
        _ => compare_addresses_external(book, left, right, wildcard).or(heuristic),
    }
}

fn compare_addresses(left: &str, right: &str, wildcard: impl Fn(char) -> bool + Copy) -> Option<u8> {
    let (left_place, left_tail) = address_parts(left);
    let (right_place, right_tail) = address_parts(right);
    if left == right && !left_place.chars().any(wildcard) {
        return Some(2);
    }
    if left_tail != right_tail {
        return Some(0);
    }

    let left = fuzzy_place(left_place, wildcard);
    let right = fuzzy_place(right_place, wildcard);
    if left.chars().count() != right.chars().count() {
        return Some(0);
    }
    let mut shared_letter = false;
    for (a, b) in left.chars().zip(right.chars()) {
        match (wildcard(a), wildcard(b)) {
            (false, false) if a == b => shared_letter |= a.is_alphabetic(),
            (true, true) => (),
            (true, false) if b.is_alphabetic() => (),
            (false, true) if a.is_alphabetic() => (),
            _ => return Some(0),
        }
    }
    Some(u8::from(shared_letter))
}

fn compare_addresses_external(
    book: &dyn crate::eval::Book,
    left_raw: &str,
    right_raw: &str,
    wildcard: impl Fn(char) -> bool + Copy,
) -> Option<u8> {
    if left_raw.chars().any(wildcard) || right_raw.chars().any(wildcard) {
        return None;
    }
    let left_lu = lookup_address_with_postal(book, left_raw)?;
    let right_lu = lookup_address_with_postal(book, right_raw)?;
    if left_lu.lasdec_code != right_lu.lasdec_code || left_lu.machiaza_id != right_lu.machiaza_id {
        return Some(0);
    }
    let left_rem = normalize_remainder(&left_lu.remainder);
    let right_rem = normalize_remainder(&right_lu.remainder);
    Some(u8::from(left_rem == right_rem))
}

fn lookup_address_with_postal(book: &dyn crate::eval::Book, raw: &str) -> Option<crate::eval::AddressLookup> {
    let trimmed = raw.trim();
    if let Some((postal, rest)) = strip_leading_postal_code(trimmed) {
        let rest_trimmed = rest.trim();
        if !rest_trimmed.is_empty()
            && let Some(lu) = book.address_lookup(rest_trimmed)
        {
            return Some(lu);
        }
        if let Some(pl) = book.postal_lookup(&postal) {
            let combined = format!("{}{}", pl.address_prefix, rest_trimmed);
            if let Some(lu) = book.address_lookup(&combined) {
                return Some(lu);
            }
        }
        return None;
    }
    book.address_lookup(trimmed)
}

fn strip_leading_postal_code(text: &str) -> Option<(String, &str)> {
    let rest = text.trim_start();
    let rest = rest.strip_prefix('〒').map(str::trim_start).unwrap_or(rest);
    let mut digits = String::with_capacity(7);
    let mut byte_end = 0;
    for (idx, ch) in rest.char_indices() {
        let folded = fold_ascii_width(ch);
        if folded.is_ascii_digit() {
            digits.push(folded);
            byte_end = idx + ch.len_utf8();
            if digits.len() == 7 {
                break;
            }
        } else if digits.len() == 3 && matches!(folded, '-' | '‐' | '‑' | '−' | 'ー') {
            byte_end = idx + ch.len_utf8();
        } else {
            return None;
        }
    }
    if digits.len() == 7 {
        Some((digits, &rest[byte_end..]))
    } else {
        None
    }
}

fn normalize_remainder(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let folded: String = trimmed
        .chars()
        .map(|c| match c {
            '０'..='９' | '－' => fold_ascii_width(c),
            '‐' | '‑' | '−' => '-',
            _ => c,
        })
        .collect();
    static LABELED_REM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\A\s*([0-9〇零一二三四五六七八九十百千]+)丁目\s*([0-9〇零一二三四五六七八九十百千]+)番\s*([0-9〇零一二三四五六七八九十百千]+)号\s*\z")
            .expect("valid labeled remainder pattern")
    });
    static LABELED_BLOCK_LOT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\A\s*([0-9〇零一二三四五六七八九十百千]+)番(?:地)?\s*([0-9〇零一二三四五六七八九十百千]+)号\s*\z")
            .expect("valid labeled block-lot remainder pattern")
    });
    static HYPHEN_REM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\A\s*([0-9]+)\s*-\s*([0-9]+)\s*-\s*([0-9]+)\s*\z").expect("valid hyphen remainder pattern")
    });
    static HYPHEN_TWO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\A\s*([0-9]+)\s*-\s*([0-9]+)\s*\z").expect("valid 2-part hyphen remainder pattern")
    });
    if let Some(caps) = LABELED_REM.captures(&folded).or_else(|| HYPHEN_REM.captures(&folded))
        && let (Some(c), Some(b), Some(l)) = (
            address_number(&caps[1]),
            address_number(&caps[2]),
            address_number(&caps[3]),
        )
    {
        return format!("{c}-{b}-{l}");
    }
    if let Some(caps) = LABELED_BLOCK_LOT.captures(&folded).or_else(|| HYPHEN_TWO.captures(&folded))
        && let (Some(b), Some(l)) = (address_number(&caps[1]), address_number(&caps[2]))
    {
        return format!("{b}-{l}");
    }
    // Collapse whitespace around hyphens for building/room suffixes as well.
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn address_parts(key: &str) -> (&str, &str) {
    // Protect the numeric suffix and any building/room text that follows it.
    static NUMBER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[0-9]|[〇零一二三四五六七八九十百千]+(?:丁目|番地|番|号)").expect("valid address number pattern"));
    let boundary = NUMBER.find(key).map_or(key.len(), |m| m.start());
    let (place, tail) = key.split_at(boundary);
    (place.trim_end(), tail)
}

fn fuzzy_place(place: &str, wildcard: impl Fn(char) -> bool) -> String {
    // Keep the municipality itself in the comparison.
    let islands = [
        ("三宅島", "三宅村"),
        ("八丈島", "八丈町"),
        ("種子島", "西之表市"),
        ("種子島", "熊毛郡中種子町"),
        ("種子島", "熊毛郡南種子町"),
        ("種子島", "中種子町"),
        ("種子島", "南種子町"),
        ("奄美大島", "奄美市"),
        ("伊豆大島", "大島町"),
    ];
    let mut place = place.to_owned();
    for (island, municipality) in islands {
        if let Some(at) = place.find(island)
            && (at == 0 || place[..at].ends_with(['都', '県', '郡']))
            && place[at + island.len()..].starts_with(municipality)
            && !island.chars().any(&wildcard)
        {
            place.replace_range(at..at + island.len(), "");
            break;
        }
    }
    let mut after_oaza = false;
    let mut result = String::new();
    let mut rest = place.as_str();
    while let Some(c) = rest.chars().next() {
        if rest.starts_with("大字") && !wildcard('大') && !wildcard('字') {
            after_oaza = true;
            rest = &rest["大字".len()..];
            continue;
        }
        rest = &rest[c.len_utf8()..];
        if c == '字' && !wildcard(c) && (after_oaza || result.ends_with(['市', '区', '町', '村']) || result.is_empty()) {
            after_oaza = false;
            continue;
        }
        result.push(match c {
            'ヶ' | 'ケ' | 'ヵ' | 'が' if !wildcard(c) => 'が',
            _ => c,
        });
    }
    result
}

fn address_key(text: &str) -> Option<String> {
    // Anchor the pattern to the whole address. Only an explicit, complete
    // 丁目/番/号 sequence is interchangeable with the three-number form.
    // The prefix must end outside the numeral run and contain a Han or kana
    // character, so bare numeric identifiers do not take this path.
    static LABELED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\A(.*?[^0-9〇零一二三四五六七八九十百千\-‐‑−\s])\s*([0-9〇零一二三四五六七八九十百千]+)丁目\s*([0-9〇零一二三四五六七八九十百千]+)番\s*([0-9〇零一二三四五六七八九十百千]+)号\z")
            .expect("valid labeled address pattern")
    });
    static HYPHENATED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\A(.*?[^0-9〇零一二三四五六七八九十百千\-‐‑−\s])\s*([0-9]+)\s*[-‐‑−]\s*([0-9]+)\s*[-‐‑−]\s*([0-9]+)\z")
            .expect("valid hyphenated address pattern")
    });
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let folded: String = text
        .chars()
        .map(|c| match c {
            '０'..='９' | '－' => fold_ascii_width(c),
            _ => c,
        })
        .collect();
    if let Some(fields) = LABELED.captures(&folded).or_else(|| HYPHENATED.captures(&folded)) {
        let prefix = fields[1].trim_end();
        if prefix.chars().any(|c| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}'))
            && let (Some(chome), Some(block), Some(lot)) = (address_number(&fields[2]), address_number(&fields[3]), address_number(&fields[4]))
        {
            return Some(format!("{prefix}{chome}-{block}-{lot}"));
        }
    }
    Some(folded)
}

pub(crate) fn address_number(text: &str) -> Option<String> {
    if text.bytes().all(|b| b.is_ascii_digit()) {
        return Some(text.to_owned());
    }
    // Japanese positional units, in strictly descending order. Limit the
    // conversion to the small numerals used in these explicit address fields.
    let mut total = 0;
    let mut pending = None;
    let mut previous_unit = 10_000;
    for c in text.chars() {
        let c = if c == '零' { '〇' } else { c };
        if let Some(digit) = "〇一二三四五六七八九".chars().position(|d| d == c) {
            if pending.replace(digit).is_some() {
                return None;
            }
        } else {
            let unit = match c {
                '十' => 10,
                '百' => 100,
                '千' => 1000,
                _ => return None,
            };
            if unit >= previous_unit || pending == Some(0) {
                return None;
            }
            total += pending.take().unwrap_or(1) * unit;
            previous_unit = unit;
        }
    }
    Some((total + pending.unwrap_or(0)).to_string())
}
