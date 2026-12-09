// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Automatic field attribute inference and variant-tolerant cell reconciliation
//! backed by `ibis_calc::functions::field_match_grade`.

use std::sync::LazyLock;

use ibis_calc::eval::Book;
use ibis_calc::functions::{
    field_match_grade, is_valid_email_text, is_valid_phone_text, normalize_postal_text,
};
use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use crate::{CellRange, CellValue, Sheet};

const MAX_REVIEW_ROWS: u32 = 10_000;
const MAX_SAMPLE_ROWS: u32 = 32;

/// Inferred `SORANE.FIELDMATCH` mode for a table column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InferredFieldMode {
    Name,
    Kana,
    Date,
    Address,
    Phone,
    Postal,
    Email,
    CorporateNumber,
    CorporateName,
    Gender,
    MyNumber,
    DriversLicense,
    PassportJp,
}

impl InferredFieldMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Kana => "kana",
            Self::Date => "date",
            Self::Address => "address",
            Self::Phone => "phone",
            Self::Postal => "postal",
            Self::Email => "email",
            Self::CorporateNumber => "corporate-number",
            Self::CorporateName => "corporate-name",
            Self::Gender => "gender",
            Self::MyNumber => "mynumber",
            Self::DriversLicense => "drivers-license",
            Self::PassportJp => "passport-jp",
        }
    }
}

/// Visual match grade matching `SORANE.FIELDMATCH` (`2` / `1` / `0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchGrade {
    /// Exact or normalized match (`2`) — green.
    Match = 2,
    /// Needs human review (`1`) — yellow.
    Review = 1,
    /// Mismatch (`0`) — red.
    Mismatch = 0,
}

/// Result of running field-match review on a sheet table range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldMatchReviewResult {
    pub range: CellRange,
    pub header_row: u32,
    pub reference_row: u32,
    pub columns: Vec<(u32, InferredFieldMode)>,
    pub cell_grades: Vec<((u32, u32), MatchGrade)>,
    pub match_count: usize,
    pub review_count: usize,
    pub mismatch_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderHint {
    Mode(InferredFieldMode),
    Ignore,
}

fn parse_explicit_header_hint(header: &str) -> Option<HeaderHint> {
    let start = header.rfind('[')?;
    let rest = &header[start + 1..];
    let end = rest.find(']')?;
    let tag = rest[..end].trim().to_ascii_lowercase();
    let tag = tag.strip_prefix("match:").unwrap_or(&tag);
    match tag {
        "name" => Some(HeaderHint::Mode(InferredFieldMode::Name)),
        "kana" | "furigana" => Some(HeaderHint::Mode(InferredFieldMode::Kana)),
        "date" | "birthday" | "dob" => Some(HeaderHint::Mode(InferredFieldMode::Date)),
        "address" => Some(HeaderHint::Mode(InferredFieldMode::Address)),
        "phone" | "tel" => Some(HeaderHint::Mode(InferredFieldMode::Phone)),
        "postal" | "zip" => Some(HeaderHint::Mode(InferredFieldMode::Postal)),
        "email" | "mail" => Some(HeaderHint::Mode(InferredFieldMode::Email)),
        "corporate-number" | "corp-number" => Some(HeaderHint::Mode(InferredFieldMode::CorporateNumber)),
        "corporate-name" | "corp-name" => Some(HeaderHint::Mode(InferredFieldMode::CorporateName)),
        "gender" | "sex" => Some(HeaderHint::Mode(InferredFieldMode::Gender)),
        "mynumber" => Some(HeaderHint::Mode(InferredFieldMode::MyNumber)),
        "drivers-license" => Some(HeaderHint::Mode(InferredFieldMode::DriversLicense)),
        "passport-jp" | "passport" => Some(HeaderHint::Mode(InferredFieldMode::PassportJp)),
        "id" | "ignore" | "key" | "none" => Some(HeaderHint::Ignore),
        _ => None,
    }
}

fn normalize_header_text(header: &str) -> String {
    let stripped = match (header.rfind('['), header.rfind(']')) {
        (Some(s), Some(e)) if s < e => &header[..s],
        _ => header,
    };
    stripped
        .nfkc()
        .collect::<String>()
        .trim()
        .to_ascii_lowercase()
}

fn is_identifier_header(norm: &str) -> bool {
    matches!(
        norm,
        "管理番号"
            | "id"
            | "no"
            | "no."
            | "番号"
            | "コード"
            | "code"
            | "行番号"
            | "連番"
            | "受付番号"
            | "整理番号"
            | "seq"
    )
}

fn infer_from_header_name(norm: &str) -> Option<InferredFieldMode> {
    if norm.is_empty() || is_identifier_header(norm) {
        return None;
    }
    if norm.contains("振り仮名")
        || norm.contains("ふりがな")
        || norm.contains("フリガナ")
        || norm.contains("furigana")
        || norm.contains("phonetic")
        || norm == "カナ"
        || norm == "かな"
        || norm == "読み"
        || norm == "よみ"
        || norm == "kana"
    {
        return Some(InferredFieldMode::Kana);
    }
    if norm.contains("法人番号") || norm.contains("corporate_number") || norm.contains("corporate-number") {
        return Some(InferredFieldMode::CorporateNumber);
    }
    if norm.contains("個人番号") || norm.contains("マイナンバー") || norm.contains("mynumber") {
        return Some(InferredFieldMode::MyNumber);
    }
    if norm.contains("免許証番号") || norm.contains("drivers_license") || norm.contains("drivers-license") {
        return Some(InferredFieldMode::DriversLicense);
    }
    if norm.contains("旅券番号") || norm.contains("パスポート番号") || norm.contains("passport") {
        return Some(InferredFieldMode::PassportJp);
    }
    if norm.contains("郵便番号") || norm == "〒" || norm.contains("postal") || norm == "zip" || norm == "zipcode" {
        return Some(InferredFieldMode::Postal);
    }
    if norm.contains("電話") || norm == "tel" || norm.contains("phone") || norm == "mobile" || norm.contains("携帯") {
        return Some(InferredFieldMode::Phone);
    }
    if norm.contains("メール") || norm.contains("email") || norm.contains("e-mail") || norm == "mail" {
        return Some(InferredFieldMode::Email);
    }
    if norm.contains("生年月日")
        || norm.contains("誕生日")
        || norm.contains("年月日")
        || norm == "日付"
        || norm == "date"
        || norm == "birthday"
        || norm == "birth_date"
        || norm == "dob"
    {
        return Some(InferredFieldMode::Date);
    }
    if norm.contains("住所") || norm.contains("所在地") || norm == "address" || norm == "addr" {
        return Some(InferredFieldMode::Address);
    }
    if norm.contains("会社名")
        || norm.contains("法人名")
        || norm.contains("商号")
        || norm.contains("組織名")
        || norm.contains("団体名")
        || norm == "company"
        || norm == "organization"
    {
        return Some(InferredFieldMode::CorporateName);
    }
    if norm.contains("性別") || norm == "gender" || norm == "sex" {
        return Some(InferredFieldMode::Gender);
    }
    if norm.contains("氏名")
        || norm == "名前"
        || norm == "お名前"
        || norm == "姓名"
        || norm == "代表者名"
        || norm == "担当者名"
        || norm == "name"
        || norm == "full_name"
        || norm == "fullname"
    {
        return Some(InferredFieldMode::Name);
    }
    None
}

static ADDRESS_HINT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(北海道|東京都|京都府|大阪府|.{2,3}県).*(市|区|町|村)|([0-9０-９一二三四五六七八九十]+(丁目|番地?|号))").unwrap()
});

static DATE_HINT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(\d{4}[-/年]\d{1,2}([-/月]\d{1,2}日?)?|(明治|大正|昭和|平成|令和|M|T|S|H|R)\d{1,2}[年.]\d{1,2})").unwrap()
});

fn infer_from_samples(samples: &[&CellValue]) -> Option<InferredFieldMode> {
    let mut non_empty = 0usize;
    let mut postal_hits = 0usize;
    let mut email_hits = 0usize;
    let mut phone_hits = 0usize;
    let mut date_hits = 0usize;
    let mut address_hits = 0usize;

    for val in samples {
        let text = match val {
            CellValue::Text(s) => {
                let t = s.trim();
                if t.is_empty() {
                    continue;
                }
                t
            }
            CellValue::Empty => continue,
            _ => continue,
        };
        non_empty += 1;
        if normalize_postal_text(text).is_some() {
            postal_hits += 1;
        }
        if is_valid_email_text(text) {
            email_hits += 1;
        }
        if is_valid_phone_text(text) && text.contains('-') {
            phone_hits += 1;
        }
        if DATE_HINT_RE.is_match(text) {
            date_hits += 1;
        }
        if ADDRESS_HINT_RE.is_match(text) {
            address_hits += 1;
        }
    }

    if non_empty < 2 {
        return None;
    }
    let threshold = (non_empty + 1) / 2;
    if postal_hits >= threshold {
        Some(InferredFieldMode::Postal)
    } else if email_hits >= threshold {
        Some(InferredFieldMode::Email)
    } else if phone_hits >= threshold {
        Some(InferredFieldMode::Phone)
    } else if date_hits >= threshold {
        Some(InferredFieldMode::Date)
    } else if address_hits >= threshold {
        Some(InferredFieldMode::Address)
    } else {
        None
    }
}

/// Infer the `SORANE.FIELDMATCH` mode for a column from its header and sample cell values.
pub fn infer_column_mode(header: &str, samples: &[&CellValue]) -> Option<InferredFieldMode> {
    if let Some(hint) = parse_explicit_header_hint(header) {
        return match hint {
            HeaderHint::Mode(mode) => Some(mode),
            HeaderHint::Ignore => None,
        };
    }
    let norm = normalize_header_text(header);
    if is_identifier_header(&norm) {
        return None;
    }
    infer_from_header_name(&norm).or_else(|| infer_from_samples(samples))
}

fn cell_is_non_empty(sheet: &Sheet, row: u32, col: u32) -> bool {
    sheet.cell(row, col).is_some_and(|c| match &c.value {
        CellValue::Empty => false,
        CellValue::Text(s) => !s.trim().is_empty(),
        _ => true,
    })
}

/// Detect the contiguous populated table region containing `(active_col, active_row)`
/// (similar to Excel's `CurrentRegion`).
pub fn detect_table_range(sheet: &Sheet, active_col: u32, active_row: u32) -> Option<CellRange> {
    let mut populated_rows = Vec::new();
    let mut populated_cols = Vec::new();
    for c in &sheet.cells {
        let non_empty = match &c.value {
            CellValue::Empty => false,
            CellValue::Text(s) => !s.trim().is_empty(),
            _ => true,
        };
        if non_empty {
            populated_rows.push(c.row);
            populated_cols.push(c.column);
        }
    }
    let (&min_r, &max_r) = populated_rows.iter().min().zip(populated_rows.iter().max())?;
    let (&min_c, &max_c) = populated_cols.iter().min().zip(populated_cols.iter().max())?;

    let mut r0 = active_row.clamp(min_r, max_r);
    let mut r1 = r0;
    let mut c0 = active_col.clamp(min_c, max_c);
    let mut c1 = c0;

    // If the active cell is empty, fall back to the full used sheet bounds.
    if !cell_is_non_empty(sheet, r0, c0) {
        return Some(CellRange {
            first_row: min_r,
            last_row: max_r.min(min_r.saturating_add(MAX_REVIEW_ROWS)),
            first_column: min_c,
            last_column: max_c,
        });
    }

    loop {
        let mut expanded = false;
        if r0 > min_r && (c0..=c1).any(|c| cell_is_non_empty(sheet, r0 - 1, c)) {
            r0 -= 1;
            expanded = true;
        }
        if r1 < max_r
            && r1 - r0 < MAX_REVIEW_ROWS
            && (c0..=c1).any(|c| cell_is_non_empty(sheet, r1 + 1, c))
        {
            r1 += 1;
            expanded = true;
        }
        if c0 > min_c && (r0..=r1).any(|r| cell_is_non_empty(sheet, r, c0 - 1)) {
            c0 -= 1;
            expanded = true;
        }
        if c1 < max_c && (r0..=r1).any(|r| cell_is_non_empty(sheet, r, c1 + 1)) {
            c1 += 1;
            expanded = true;
        }
        if !expanded {
            break;
        }
    }

    Some(CellRange {
        first_row: r0,
        last_row: r1,
        first_column: c0,
        last_column: c1,
    })
}

fn cell_text_for_header(sheet: &Sheet, row: u32, col: u32) -> String {
    match sheet.cell(row, col).map(|c| &c.value) {
        Some(CellValue::Text(s)) => s.clone(),
        Some(_) => sheet
            .cell(row, col)
            .map(|c| c.text.clone())
            .unwrap_or_default(),
        None => String::new(),
    }
}

/// Evaluate all inferred columns in `range` against a reference row using `SORANE.FIELDMATCH`.
pub fn evaluate_sheet_field_match(
    sheet: &Sheet,
    book: &dyn Book,
    date1904: bool,
    range: CellRange,
    active_row: Option<u32>,
) -> Option<FieldMatchReviewResult> {
    if range.last_row <= range.first_row {
        return None;
    }
    let header_row = range.first_row;
    let data_start = header_row + 1;
    let data_end = range.last_row.min(header_row.saturating_add(MAX_REVIEW_ROWS));

    let mut columns = Vec::new();
    for col in range.first_column..=range.last_column {
        let header = cell_text_for_header(sheet, header_row, col);
        let sample_end = data_end.min(data_start.saturating_add(MAX_SAMPLE_ROWS - 1));
        let samples: Vec<&CellValue> = (data_start..=sample_end)
            .filter_map(|r| sheet.cell(r, col).map(|c| &c.value))
            .collect();
        if let Some(mode) = infer_column_mode(&header, &samples) {
            columns.push((col, mode));
        }
    }
    if columns.is_empty() {
        return None;
    }

    let row_has_inferred_data = |r: u32| -> bool {
        columns.iter().any(|&(col, _)| cell_is_non_empty(sheet, r, col))
    };

    let reference_row = active_row
        .filter(|&r| r >= data_start && r <= data_end && row_has_inferred_data(r))
        .or_else(|| (data_start..=data_end).find(|&r| row_has_inferred_data(r)))?;

    let mut cell_grades = Vec::new();
    let mut match_count = 0usize;
    let mut review_count = 0usize;
    let mut mismatch_count = 0usize;

    for row in data_start..=data_end {
        for &(col, mode) in &columns {
            let Some(ref_cell) = sheet.cell(reference_row, col) else {
                continue;
            };
            let Some(cand_cell) = sheet.cell(row, col) else {
                continue;
            };
            if matches!(ref_cell.value, CellValue::Empty)
                || matches!(cand_cell.value, CellValue::Empty)
            {
                continue;
            }
            if let Ok(Some(rank)) = field_match_grade(
                book,
                date1904,
                mode.as_str(),
                &ref_cell.value,
                &cand_cell.value,
            ) {
                let grade = match rank {
                    2 => {
                        match_count += 1;
                        MatchGrade::Match
                    }
                    1 => {
                        review_count += 1;
                        MatchGrade::Review
                    }
                    _ => {
                        mismatch_count += 1;
                        MatchGrade::Mismatch
                    }
                };
                cell_grades.push(((row, col), grade));
            }
        }
    }

    Some(FieldMatchReviewResult {
        range: CellRange {
            first_row: range.first_row,
            last_row: data_end,
            first_column: range.first_column,
            last_column: range.last_column,
        },
        header_row,
        reference_row,
        columns,
        cell_grades,
        match_count,
        review_count,
        mismatch_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellKind, SheetCell};

    struct TestBook;
    impl Book for TestBook {
        fn sheet_count(&self) -> usize {
            1
        }
        fn sheet_name(&self, _: usize) -> &str {
            "Sheet1"
        }
        fn sheet_index(&self, _: &str) -> Option<usize> {
            Some(0)
        }
        fn value(&self, _: usize, _: u32, _: u32) -> CellValue {
            CellValue::Empty
        }
        fn formula(&self, _: usize, _: u32, _: u32) -> Option<&str> {
            None
        }
        fn for_each_cell(
            &self,
            _: usize,
            _: (u32, u32, u32, u32),
            _: &mut dyn FnMut(u32, u32, &CellValue),
        ) {
        }
        fn extent(&self, _: usize) -> (u32, u32) {
            (0, 0)
        }
        fn defined_name(&self, _: &str, _: Option<usize>) -> Option<String> {
            None
        }
        fn name_variant_cluster(&self, ch: char) -> Option<u32> {
            crate::variant_clusters::embedded().and_then(|d| d.cluster_index(ch))
        }
    }

    fn text_cell(row: u32, column: u32, s: &str) -> SheetCell {
        SheetCell {
            row,
            column,
            value: if s.is_empty() {
                CellValue::Empty
            } else {
                CellValue::Text(s.into())
            },
            text: s.into(),
            kind: CellKind::Text,
            formula: None,
            style: 0,
            phonetic: None,
            runs: None,
        }
    }

    #[test]
    fn infers_explicit_tags_and_japanese_headers() {
        assert_eq!(infer_column_mode("管理番号", &[]), None);
        assert_eq!(infer_column_mode("氏名", &[]), Some(InferredFieldMode::Name));
        assert_eq!(infer_column_mode("振り仮名", &[]), Some(InferredFieldMode::Kana));
        assert_eq!(infer_column_mode("生年月日", &[]), Some(InferredFieldMode::Date));
        assert_eq!(infer_column_mode("住所", &[]), Some(InferredFieldMode::Address));
        assert_eq!(infer_column_mode("担当者 [name]", &[]), Some(InferredFieldMode::Name));
        assert_eq!(infer_column_mode("氏名 [ignore]", &[]), None);
    }

    #[test]
    fn evaluates_field_match_candidates_csv_rows() {
        let rows = [
            ["管理番号", "氏名", "振り仮名", "生年月日", "住所"],
            ["1", "髙橋花子", "タカハシ ハナコ", "1985-04-15", "千代田区霞が関2-1-2"],
            ["2", "高橋花子", "たかはしはなこ", "1985-04-15", "千代田区霞が関2-1-2"],
            ["3", "髙橋花子", "たかはしはなこ", "1985-04-15", "千代田区霞が関2-1-3"],
            ["4", "髙橋花子", "", "", "千代田区霞が関2-1-2"],
            ["5", "髙橋花子", "たかはしはなこ", "昭和60年4月", "千代田区霞ヶ関2-1-2"],
            ["6", "", "", "", ""],
            ["7", "髙橋花子", "たかはしはなこ", "昭和60年4月15日", "千代田区霞が関2-1-2"],
            ["8", "髙橋花子", "たかはしはなこ", "1985-04-15", "千代田区霞が関二丁目１番２号"],
            ["9", "髙●花子", "たかはしはなこ", "1985-04-15", "千代田区霞が関2-1-2"],
            ["10", "髙橋花子", "たかはしはなこ", "1985-04-15", "千代田区●が関2-1-2"],
            ["11", "高橋花子", "たかはしはなこ", "昭和60年4月15日", "千代田区●が関2-1-2"],
            ["12", "髙橋花子", "たかはしはなこ", "1985-04-15", "千代田区●が関2-1-3"],
            ["13", "髙橋花子", "たかはしはなこ", "1985-04-15", "千代田区霞ヶ関2-1-2"],
        ];
        let mut sheet = Sheet::default();
        for (r, row) in rows.iter().enumerate() {
            for (c, val) in row.iter().enumerate() {
                sheet.cells.push(text_cell(r as u32, c as u32, val));
            }
        }
        let range = detect_table_range(&sheet, 0, 0).expect("table range");
        assert_eq!(range.first_row, 0);
        assert_eq!(range.last_row, 13);
        assert_eq!(range.first_column, 0);
        assert_eq!(range.last_column, 4);

        let result = evaluate_sheet_field_match(&sheet, &TestBook, false, range, Some(0))
            .expect("field match result");
        assert_eq!(result.reference_row, 1);
        assert_eq!(
            result.columns,
            vec![
                (1, InferredFieldMode::Name),
                (2, InferredFieldMode::Kana),
                (3, InferredFieldMode::Date),
                (4, InferredFieldMode::Address),
            ]
        );
        let grade = |r: u32, c: u32| {
            result
                .cell_grades
                .iter()
                .find(|&&((rr, cc), _)| rr == r && cc == c)
                .map(|&(_, g)| g)
        };
        // Row 2 (高橋 vs 髙橋 -> Review, kana/date/addr -> Match)
        assert_eq!(grade(2, 1), Some(MatchGrade::Review));
        assert_eq!(grade(2, 2), Some(MatchGrade::Match));
        assert_eq!(grade(2, 3), Some(MatchGrade::Match));
        assert_eq!(grade(2, 4), Some(MatchGrade::Match));
        // Row 3 (2-1-3 -> Mismatch)
        assert_eq!(grade(3, 4), Some(MatchGrade::Mismatch));
        // Row 5 (昭和60年4月 -> Review, 霞ヶ関 -> Review)
        assert_eq!(grade(5, 3), Some(MatchGrade::Review));
        assert_eq!(grade(5, 4), Some(MatchGrade::Review));
        // Row 6 (all empty -> None)
        assert_eq!(grade(6, 1), None);
        // Row 7 (昭和60年4月15日 -> Match)
        assert_eq!(grade(7, 3), Some(MatchGrade::Match));
        // Row 8 (二丁目１番２号 -> Match)
        assert_eq!(grade(8, 4), Some(MatchGrade::Match));
        // Row 9 (髙●花子 -> Review)
        assert_eq!(grade(9, 1), Some(MatchGrade::Review));
        // Row 12 (●が関2-1-3 -> Mismatch)
        assert_eq!(grade(12, 4), Some(MatchGrade::Mismatch));
    }
}
