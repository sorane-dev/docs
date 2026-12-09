// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Pure-Rust privacy-preserving tabular anonymization, generalization, keyed
//! pseudonymization, and `k`-anonymity / `l`-diversity risk assessment for
//! `.csv` and `.xlsx` datasets.
//!
//! Design guarantees:
//! - Pure Rust (`wasm32-unknown-unknown` compatible; no network or external binaries).
//! - Diagnostic reports and audit certificates never echo raw cell values, raw PII,
//!   or raw pseudonymization salts.
//! - XLSX export writes cells via `csv::workbook_from_literal_fields` so formula-like
//!   strings (`=cmd|...`) are always emitted as literal text, never active formulas.

use std::collections::{BTreeMap, BTreeSet};

use ibis_doc_model::CellValue;
use ibis_doc_model::sheet::Sheet;
use ibis_doc_model::sheet_calc::sheet_of_slide;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::content_dlp::{ContentDlpCategory, scan_content_dlp};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabularFormat {
    Csv,
    Xlsx,
}

impl TabularFormat {
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.trim().trim_start_matches('.').to_ascii_lowercase().as_str() {
            "csv" | "tsv" => Some(Self::Csv),
            "xlsx" => Some(Self::Xlsx),
            _ => None,
        }
    }

    pub fn from_path(path: &std::path::Path) -> Option<Self> {
        path.extension()
            .and_then(|e| e.to_str())
            .and_then(Self::from_extension)
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Xlsx => "xlsx",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabularDataset {
    pub sheet_name: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnRole {
    DirectIdentifier,
    QuasiIdentifier,
    SensitiveAttribute,
    NonSensitive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectedIdentifierKind {
    MyNumber,
    Name,
    Email,
    Phone,
    BankAccount,
    CreditCard,
    EmployeeOrCustomerId,
    BirthDateOrDate,
    PostalCode,
    Address,
    Age,
    Gender,
    OccupationOrDepartment,
    IncomeOrAmount,
    DiagnosisOrMedical,
    CredentialOrSecret,
    None,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ColumnTransform {
    Keep,
    Drop,
    Redact {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replacement: Option<String>,
    },
    Mask {
        #[serde(default = "default_mask_keep")]
        keep_prefix: usize,
        #[serde(default = "default_mask_keep")]
        keep_suffix: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mask_char: Option<char>,
    },
    Pseudonymize {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefix: Option<String>,
    },
    AgeBand {
        #[serde(default = "default_age_band_width")]
        width: u32,
    },
    DateYearOnly,
    DateYearMonth,
    PostalPrefix {
        #[serde(default = "default_postal_prefix_digits")]
        digits: usize,
    },
    PrefectureOnly,
    NumericBucket {
        step: f64,
    },
}

const fn default_mask_keep() -> usize {
    1
}

const fn default_age_band_width() -> u32 {
    10
}

const fn default_postal_prefix_digits() -> usize {
    3
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColumnRisk {
    pub index: usize,
    pub header: String,
    pub role: ColumnRole,
    pub identifier_kind: DetectedIdentifierKind,
    pub non_empty_count: usize,
    pub distinct_count: usize,
    pub uniqueness_ratio: f64,
    pub detected_dlp_categories: BTreeMap<String, usize>,
    pub recommended_transform: ColumnTransform,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrivacyMetrics {
    pub total_rows: usize,
    pub quasi_identifier_columns: Vec<String>,
    pub sensitive_columns: Vec<String>,
    pub equivalence_class_count: usize,
    pub min_k: usize,
    pub target_k: usize,
    pub satisfies_k_anonymity: bool,
    pub rows_below_k: usize,
    pub classes_below_k: usize,
    pub reidentification_risk_max: f64,
    pub min_l_by_sensitive_col: BTreeMap<String, usize>,
    pub min_l: Option<usize>,
    pub target_l: usize,
    pub satisfies_l_diversity: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TabularRiskReport {
    pub sheet_name: String,
    pub row_count: usize,
    pub column_count: usize,
    pub columns: Vec<ColumnRisk>,
    pub privacy_metrics: PrivacyMetrics,
}

#[derive(Clone, Debug, Default)]
pub struct AnonymizeOptions {
    pub target_k: usize,
    pub target_l: usize,
    pub suppress_below_k: bool,
    pub salt: Option<String>,
    pub quasi_identifier_columns: Option<Vec<String>>,
    pub sensitive_columns: Option<Vec<String>>,
    pub column_rules: BTreeMap<String, ColumnTransform>,
}

impl AnonymizeOptions {
    pub fn safe_default() -> Self {
        Self {
            target_k: 5,
            target_l: 2,
            suppress_below_k: true,
            salt: None,
            quasi_identifier_columns: None,
            sensitive_columns: None,
            column_rules: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppliedColumnRule {
    pub header: String,
    pub detected_role: ColumnRole,
    pub identifier_kind: DetectedIdentifierKind,
    pub applied_transform: ColumnTransform,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TabularAnonymizationAudit {
    pub schema: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_sha256: Option<String>,
    pub sheet_name: String,
    pub rows_in: usize,
    pub rows_out: usize,
    pub suppressed_rows: usize,
    pub columns_in: usize,
    pub columns_out: usize,
    pub column_plan: Vec<AppliedColumnRule>,
    pub salt_mode: String,
    pub salt_fingerprint_sha256_prefix: String,
    pub metrics_before: PrivacyMetrics,
    pub metrics_after: PrivacyMetrics,
    pub residual_dlp_counts: BTreeMap<String, usize>,
    pub passed_post_check: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnonymizeResult {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub audit: TabularAnonymizationAudit,
}

const PREFECTURES_47: [&str; 47] = [
    "北海道", "青森県", "岩手県", "宮城県", "秋田県", "山形県", "福島県",
    "茨城県", "栃木県", "群馬県", "埼玉県", "千葉県", "東京都", "神奈川県",
    "新潟県", "富山県", "石川県", "福井県", "山梨県", "長野県", "岐阜県",
    "静岡県", "愛知県", "三重県", "滋賀県", "京都府", "大阪府", "兵庫県",
    "奈良県", "和歌山県", "鳥取県", "島根県", "岡山県", "広島県", "山口県",
    "徳島県", "香川県", "愛媛県", "高知県", "福岡県", "佐賀県", "長崎県",
    "熊本県", "大分県", "宮崎県", "鹿児島県", "沖縄県",
];

fn normalize_digits_and_space(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '０'..='９' => out.push(char::from_u32(('0' as u32) + (ch as u32 - '０' as u32)).unwrap_or(ch)),
            '－' | 'ー' | '―' | '‐' | '−' => out.push('-'),
            '　' => out.push(' '),
            _ => out.push(ch),
        }
    }
    out
}

fn find_sheet_in_xlsx<'a>(
    pres: &'a ibis_doc_model::Presentation,
    sheet_name: Option<&str>,
) -> Option<(String, &'a Sheet)> {
    for (idx, slide) in pres.slides.iter().enumerate() {
        if let Some(sheet) = sheet_of_slide(slide) {
            let name = slide
                .name
                .clone()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| format!("Sheet{}", idx + 1));
            if let Some(target) = sheet_name {
                if name == target {
                    return Some((name, sheet));
                }
            } else {
                return Some((name, sheet));
            }
        }
    }
    None
}

fn cell_to_string(sheet: &Sheet, row: u32, col: u32) -> String {
    let Some(cell) = sheet.cell(row, col) else {
        return String::new();
    };
    if !cell.text.is_empty() {
        return cell.text.clone();
    }
    match &cell.value {
        CellValue::Text(s) => s.clone(),
        CellValue::Number(n) => {
            if n.fract() == 0.0 && n.abs() < 1e15 {
                format!("{}", *n as i64)
            } else {
                n.to_string()
            }
        }
        CellValue::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn normalize_headers(raw: Vec<String>) -> Vec<String> {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    raw.into_iter()
        .enumerate()
        .map(|(i, h)| {
            let trimmed = h.trim();
            let base = if trimmed.is_empty() {
                format!("column_{}", i + 1)
            } else {
                trimmed.to_string()
            };
            let count = seen.entry(base.clone()).or_insert(0);
            *count += 1;
            if *count == 1 {
                base
            } else {
                format!("{base}_{}", *count)
            }
        })
        .collect()
}

/// List worksheet names in `pres` that back spreadsheet grids, in slide order.
pub fn list_presentation_sheet_names(pres: &ibis_doc_model::Presentation) -> Vec<String> {
    pres.slides
        .iter()
        .enumerate()
        .filter_map(|(idx, slide)| {
            sheet_of_slide(slide)?;
            Some(
                slide
                    .name
                    .clone()
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| format!("Sheet{}", idx + 1)),
            )
        })
        .collect()
}

/// Extract a [`TabularDataset`] directly from an already-loaded [`ibis_doc_model::Presentation`].
pub fn dataset_from_presentation(
    pres: &ibis_doc_model::Presentation,
    sheet_name: Option<&str>,
    header_row_1based: usize,
) -> Result<TabularDataset, String> {
    let header_idx = header_row_1based.max(1) - 1;
    let (resolved_name, sheet) = find_sheet_in_xlsx(pres, sheet_name)
        .ok_or_else(|| "target worksheet not found in workbook".to_string())?;
    if sheet.cells.is_empty() {
        return Err("worksheet is empty".to_string());
    }
    let max_row = sheet.cells.iter().map(|c| c.row).max().unwrap_or(0);
    let max_col = sheet.cells.iter().map(|c| c.column).max().unwrap_or(0);
    let hdr_row = header_idx as u32;
    if max_row < hdr_row {
        return Err(format!(
            "worksheet has max row {}, cannot read header at 1-based row {}",
            max_row + 1,
            hdr_row + 1
        ));
    }
    let mut raw_headers: Vec<String> = (0..=max_col)
        .map(|c| cell_to_string(sheet, hdr_row, c))
        .collect();
    while raw_headers.last().is_some_and(|h| h.trim().is_empty()) {
        raw_headers.pop();
    }
    if raw_headers.is_empty() {
        return Err("header row in worksheet is empty".to_string());
    }
    let width = raw_headers.len();
    let headers = normalize_headers(raw_headers);
    let mut rows = Vec::new();
    for r in (hdr_row + 1)..=max_row {
        let row: Vec<String> = (0..width)
            .map(|c| cell_to_string(sheet, r, c as u32))
            .collect();
        if row.iter().all(|v| v.trim().is_empty()) {
            continue;
        }
        rows.push(row);
    }
    Ok(TabularDataset {
        sheet_name: resolved_name,
        headers,
        rows,
    })
}

pub fn read_table_bytes(
    bytes: &[u8],
    format: TabularFormat,
    sheet_name: Option<&str>,
    header_row_1based: usize,
) -> Result<TabularDataset, String> {
    let header_idx = header_row_1based.max(1) - 1;
    match format {
        TabularFormat::Csv => {
            let text = crate::csv::decode(bytes).map_err(|e| e.to_string())?;
            let delimiter = crate::csv::detect_delimiter(&text);
            let parsed = crate::csv::parse_with_delimiter(&text, delimiter);
            if parsed.len() <= header_idx {
                return Err(format!(
                    "CSV has {} row(s), cannot read header at 1-based row {}",
                    parsed.len(),
                    header_idx + 1
                ));
            }
            let raw_headers = parsed[header_idx].clone();
            if raw_headers.is_empty() {
                return Err("header row has no columns".to_string());
            }
            let headers = normalize_headers(raw_headers);
            let width = headers.len();
            let mut rows = Vec::new();
            for raw in parsed.into_iter().skip(header_idx + 1) {
                if raw.iter().all(|v| v.trim().is_empty()) {
                    continue;
                }
                let mut row = raw;
                row.resize(width, String::new());
                rows.push(row);
            }
            Ok(TabularDataset {
                sheet_name: sheet_name.unwrap_or("Sheet1").to_string(),
                headers,
                rows,
            })
        }
        TabularFormat::Xlsx => {
            let pres = crate::read_xlsx(bytes).map_err(|e| e.to_string())?;
            dataset_from_presentation(&pres, sheet_name, header_row_1based)
        }
    }
}

fn push_csv_escaped(out: &mut String, field: &str) {
    if field.contains([',', '"', '\n', '\r']) {
        out.push('"');
        for ch in field.chars() {
            if ch == '"' {
                out.push('"');
            }
            out.push(ch);
        }
        out.push('"');
    } else {
        out.push_str(field);
    }
}

pub fn render_csv_string(headers: &[String], rows: &[Vec<String>]) -> String {
    let mut out = String::new();
    for (i, h) in headers.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_csv_escaped(&mut out, h);
    }
    out.push_str("\r\n");
    for row in rows {
        for i in 0..headers.len() {
            if i > 0 {
                out.push(',');
            }
            let val = row.get(i).map(String::as_str).unwrap_or("");
            push_csv_escaped(&mut out, val);
        }
        out.push_str("\r\n");
    }
    out
}

pub fn write_table_bytes(
    headers: &[String],
    rows: &[Vec<String>],
    format: TabularFormat,
    sheet_name: &str,
) -> Result<Vec<u8>, String> {
    if headers.is_empty() {
        return Err("cannot write table without columns".to_string());
    }
    let csv_text = render_csv_string(headers, rows);
    match format {
        TabularFormat::Csv => {
            let mut out = Vec::with_capacity(3 + csv_text.len());
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            out.extend_from_slice(csv_text.as_bytes());
            Ok(out)
        }
        TabularFormat::Xlsx => {
            let title = if sheet_name.trim().is_empty() {
                "Sheet1"
            } else {
                sheet_name.trim()
            };
            crate::csv::workbook_from_literal_fields(&csv_text, title, None)
                .map_err(|e| e.to_string())
        }
    }
}

fn looks_like_postal_code(s: &str) -> bool {
    let norm = normalize_digits_and_space(s);
    let trimmed = norm.trim().trim_start_matches('〒').trim();
    let digits: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() != 7 {
        return false;
    }
    trimmed.len() == 7
        || (trimmed.len() == 8 && trimmed.as_bytes().get(3) == Some(&b'-'))
}

fn extract_prefecture(s: &str) -> Option<&'static str> {
    let trimmed = s.trim();
    PREFECTURES_47
        .iter()
        .copied()
        .filter_map(|pref| trimmed.find(pref).map(|pos| (pos, pref)))
        .min_by_key(|(pos, _)| *pos)
        .map(|(_, pref)| pref)
}

fn looks_like_detailed_address(s: &str) -> bool {
    let Some(pref) = extract_prefecture(s) else {
        return false;
    };
    let rest_len = s.trim().chars().count().saturating_sub(pref.chars().count());
    rest_len >= 2
}

pub fn parse_flexible_date(raw: &str) -> Option<(i32, Option<u32>)> {
    let norm = normalize_digits_and_space(raw);
    let s = norm.trim();
    if s.is_empty() {
        return None;
    }

    // Japanese eras (full kanji and single-letter + numeric prefix)
    let era_offsets: [(&[&str], i32); 5] = [
        (&["令和", "R", "r"], 2018),
        (&["平成", "H", "h"], 1988),
        (&["昭和", "S", "s"], 1925),
        (&["大正", "T", "t"], 1911),
        (&["明治", "M", "m"], 1867),
    ];

    for (prefixes, offset) in era_offsets {
        for &prefix in prefixes {
            if let Some(rest) = s.strip_prefix(prefix) {
                let rest = rest.trim_start();
                let is_short = prefix.len() == 1;
                if is_short && !rest.starts_with(|c: char| c.is_ascii_digit()) {
                    continue;
                }
                let (era_year, after_year) = if let Some(after_gan) = rest.strip_prefix("元") {
                    (1i32, after_gan.trim_start_matches(['年', '-', '/', '.']))
                } else {
                    let end = rest
                        .find(|c: char| !c.is_ascii_digit())
                        .unwrap_or(rest.len());
                    if end == 0 {
                        continue;
                    }
                    let y: i32 = rest[..end].parse().ok()?;
                    if !(1..=100).contains(&y) {
                        continue;
                    }
                    (y, rest[end..].trim_start_matches(['年', '-', '/', '.']))
                };
                let western_year = offset + era_year;
                let month = parse_optional_month(after_year);
                return Some((western_year, month));
            }
        }
    }

    // Standard Gregorian YYYY-MM-DD / YYYY/M/D / YYYY年M月D日 / YYYY.M.D / YYYY-MM
    let parts: Vec<&str> = s
        .split(['-', '/', '.', '年', '月', '日'])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    if !parts.is_empty() && parts[0].len() == 4 && parts[0].bytes().all(|b| b.is_ascii_digit()) {
        let year: i32 = parts[0].parse().ok()?;
        if !(1850..=2150).contains(&year) {
            return None;
        }
        let month = parts.get(1).and_then(|m| {
            let mv: u32 = m.parse().ok()?;
            (1..=12).contains(&mv).then_some(mv)
        });
        if parts.len() >= 2 && month.is_none() {
            return None;
        }
        return Some((year, month));
    }

    None
}

fn parse_optional_month(after_year: &str) -> Option<u32> {
    let trimmed = after_year.trim();
    if trimmed.is_empty() {
        return None;
    }
    let end = trimmed
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(trimmed.len());
    if end == 0 {
        return None;
    }
    let m: u32 = trimmed[..end].parse().ok()?;
    (1..=12).contains(&m).then_some(m)
}

fn parse_age(raw: &str) -> Option<u32> {
    let norm = normalize_digits_and_space(raw);
    let trimmed = norm
        .trim()
        .trim_end_matches("years old")
        .trim_end_matches("years")
        .trim_end_matches("yrs")
        .trim_end_matches('歳')
        .trim_end_matches('才')
        .trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let age: u32 = trimmed.parse().ok()?;
    (age <= 140).then_some(age)
}

fn format_bucket_number(n: f64) -> String {
    if !n.is_finite() {
        return "0".to_string();
    }
    let rounded = n.round();
    if (n - rounded).abs() < 1e-6 && rounded.abs() < 1e15 {
        format!("{}", rounded as i64)
    } else {
        format!("{n:.2}")
    }
}

fn classify_column_header(header: &str) -> Option<(ColumnRole, DetectedIdentifierKind)> {
    let trimmed = header.trim();
    let lower = trimmed.to_ascii_lowercase();

    if trimmed.contains("パスワード")
        || trimmed.contains("秘密鍵")
        || trimmed.contains("トークン")
        || lower.contains("password")
        || lower.contains("secret")
        || lower.contains("api_key")
        || lower.contains("token")
    {
        return Some((
            ColumnRole::DirectIdentifier,
            DetectedIdentifierKind::CredentialOrSecret,
        ));
    }
    if trimmed.contains("マイナンバー")
        || trimmed.contains("個人番号")
        || lower.contains("my_number")
        || lower.contains("mynumber")
    {
        return Some((ColumnRole::DirectIdentifier, DetectedIdentifierKind::MyNumber));
    }
    if trimmed.contains("クレジットカード")
        || trimmed.contains("カード番号")
        || lower.contains("credit_card")
        || lower.contains("card_no")
    {
        return Some((ColumnRole::DirectIdentifier, DetectedIdentifierKind::CreditCard));
    }
    if trimmed.contains("口座")
        || lower.contains("bank_account")
        || lower.contains("account_no")
        || lower.contains("iban")
    {
        return Some((ColumnRole::DirectIdentifier, DetectedIdentifierKind::BankAccount));
    }
    if trimmed.contains("メール") || lower.contains("email") || lower.contains("e-mail") {
        return Some((ColumnRole::DirectIdentifier, DetectedIdentifierKind::Email));
    }
    if trimmed.contains("電話")
        || trimmed.contains("携帯")
        || lower.contains("phone")
        || lower.contains("mobile")
        || lower == "tel"
        || lower.starts_with("tel_")
        || lower.ends_with("_tel")
    {
        return Some((ColumnRole::DirectIdentifier, DetectedIdentifierKind::Phone));
    }
    if (trimmed.contains("氏名")
        || trimmed.contains("名前")
        || trimmed.contains("患者名")
        || trimmed.contains("職員名")
        || trimmed.contains("顧客名")
        || trimmed.contains("本名")
        || lower == "name"
        || lower == "full_name")
        && !trimmed.contains("部署")
        && !trimmed.contains("会社")
        && !trimmed.contains("病名")
        && !lower.contains("department")
        && !lower.contains("company")
    {
        return Some((ColumnRole::DirectIdentifier, DetectedIdentifierKind::Name));
    }
    if trimmed.contains("社員番号")
        || trimmed.contains("職員番号")
        || trimmed.contains("社員ID")
        || trimmed.contains("社員id")
        || trimmed.contains("職員ID")
        || trimmed.contains("職員id")
        || trimmed.contains("顧客ID")
        || trimmed.contains("顧客id")
        || trimmed.contains("顧客番号")
        || trimmed.contains("会員番号")
        || trimmed.contains("患者ID")
        || trimmed.contains("患者id")
        || trimmed.contains("被保険者")
        || trimmed.contains("学籍番号")
        || lower.contains("employee_id")
        || lower.contains("emp_id")
        || lower.contains("customer_id")
        || lower.contains("user_id")
        || lower.contains("patient_id")
        || lower.contains("member_id")
        || lower == "id"
    {
        return Some((
            ColumnRole::DirectIdentifier,
            DetectedIdentifierKind::EmployeeOrCustomerId,
        ));
    }
    if trimmed.contains("生年月日")
        || trimmed.contains("誕生日")
        || lower.contains("birth")
        || lower == "dob"
        || lower.ends_with("_dob")
    {
        return Some((
            ColumnRole::QuasiIdentifier,
            DetectedIdentifierKind::BirthDateOrDate,
        ));
    }
    if trimmed.contains("郵便") || lower.contains("postal") || lower.contains("zip") {
        return Some((ColumnRole::QuasiIdentifier, DetectedIdentifierKind::PostalCode));
    }
    if trimmed.contains("住所") || trimmed.contains("所在地") || lower.contains("address") {
        return Some((ColumnRole::QuasiIdentifier, DetectedIdentifierKind::Address));
    }
    if trimmed.contains("年齢") || trimmed.contains("年令") || lower == "age" || lower.ends_with("_age") {
        return Some((ColumnRole::QuasiIdentifier, DetectedIdentifierKind::Age));
    }
    if trimmed == "性別" || trimmed.contains("性別") || lower == "gender" || lower == "sex" {
        return Some((ColumnRole::QuasiIdentifier, DetectedIdentifierKind::Gender));
    }
    if trimmed.contains("部署")
        || trimmed.contains("所属")
        || trimmed.contains("職業")
        || trimmed.contains("部門")
        || lower.contains("department")
        || lower == "dept"
        || lower.contains("occupation")
        || lower.contains("division")
    {
        return Some((
            ColumnRole::QuasiIdentifier,
            DetectedIdentifierKind::OccupationOrDepartment,
        ));
    }
    if trimmed.contains("病名")
        || trimmed.contains("傷病")
        || trimmed.contains("診断")
        || trimmed.contains("疾患")
        || trimmed.contains("障害")
        || trimmed.contains("要介護")
        || lower.contains("diagnosis")
        || lower.contains("medical")
        || lower.contains("disease")
    {
        return Some((
            ColumnRole::SensitiveAttribute,
            DetectedIdentifierKind::DiagnosisOrMedical,
        ));
    }
    if trimmed.contains("年収")
        || trimmed.contains("所得")
        || trimmed.contains("給与")
        || trimmed.contains("年俸")
        || trimmed.contains("賃金")
        || trimmed.contains("手当")
        || lower.contains("salary")
        || lower.contains("income")
        || lower.contains("payroll")
    {
        return Some((
            ColumnRole::SensitiveAttribute,
            DetectedIdentifierKind::IncomeOrAmount,
        ));
    }
    None
}

fn default_transform_for(role: ColumnRole, kind: DetectedIdentifierKind) -> ColumnTransform {
    match kind {
        DetectedIdentifierKind::CredentialOrSecret
        | DetectedIdentifierKind::MyNumber
        | DetectedIdentifierKind::CreditCard
        | DetectedIdentifierKind::BankAccount
        | DetectedIdentifierKind::Name
        | DetectedIdentifierKind::Email
        | DetectedIdentifierKind::Phone => ColumnTransform::Drop,
        DetectedIdentifierKind::EmployeeOrCustomerId => ColumnTransform::Pseudonymize {
            prefix: Some("ID-".to_string()),
        },
        DetectedIdentifierKind::BirthDateOrDate => ColumnTransform::DateYearOnly,
        DetectedIdentifierKind::PostalCode => ColumnTransform::PostalPrefix { digits: 3 },
        DetectedIdentifierKind::Address => ColumnTransform::PrefectureOnly,
        DetectedIdentifierKind::Age => ColumnTransform::AgeBand { width: 10 },
        DetectedIdentifierKind::Gender
        | DetectedIdentifierKind::OccupationOrDepartment
        | DetectedIdentifierKind::IncomeOrAmount
        | DetectedIdentifierKind::DiagnosisOrMedical
        | DetectedIdentifierKind::None => match role {
            ColumnRole::DirectIdentifier => ColumnTransform::Drop,
            ColumnRole::QuasiIdentifier
            | ColumnRole::SensitiveAttribute
            | ColumnRole::NonSensitive => ColumnTransform::Keep,
        },
    }
}

fn analyze_column(index: usize, header: &str, rows: &[Vec<String>]) -> ColumnRisk {
    let mut non_empty = 0usize;
    let mut distinct: BTreeSet<&str> = BTreeSet::new();
    let mut dlp_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut postal_hits = 0usize;
    let mut address_hits = 0usize;
    let mut date_hits = 0usize;
    let mut critical_or_secret = false;

    for row in rows {
        let val = row.get(index).map(String::as_str).unwrap_or("").trim();
        if val.is_empty() {
            continue;
        }
        non_empty += 1;
        distinct.insert(val);

        let dlp = scan_content_dlp(val);
        if dlp.has_critical {
            critical_or_secret = true;
        }
        for (cat, cnt) in dlp.counts_by_category {
            *dlp_counts.entry(cat).or_insert(0) += cnt;
        }
        if non_empty <= 200 {
            if looks_like_postal_code(val) {
                postal_hits += 1;
            }
            if looks_like_detailed_address(val) {
                address_hits += 1;
            }
            if parse_flexible_date(val).is_some() {
                date_hits += 1;
            }
        }
    }

    let sample_denom = non_empty.min(200).max(1);
    let mut header_class = classify_column_header(header);

    // Elevate to DirectIdentifier if value scan detected explicit secrets or strong PII hits
    if critical_or_secret
        || dlp_counts.contains_key(ContentDlpCategory::MyNumber.as_str())
        || dlp_counts.contains_key(ContentDlpCategory::CreditCard.as_str())
        || dlp_counts.contains_key(ContentDlpCategory::JwtToken.as_str())
        || dlp_counts.contains_key(ContentDlpCategory::CredentialAssignment.as_str())
    {
        let kind = if dlp_counts.contains_key(ContentDlpCategory::MyNumber.as_str()) {
            DetectedIdentifierKind::MyNumber
        } else if dlp_counts.contains_key(ContentDlpCategory::CreditCard.as_str()) {
            DetectedIdentifierKind::CreditCard
        } else {
            DetectedIdentifierKind::CredentialOrSecret
        };
        header_class = Some((ColumnRole::DirectIdentifier, kind));
    } else if header_class.is_none() {
        if let Some((dominant_cat, cnt)) = dlp_counts.iter().max_by_key(|(_, c)| *c)
            && *cnt * 2 >= non_empty.max(1)
        {
            let kind = match dominant_cat.as_str() {
                "email_address" => DetectedIdentifierKind::Email,
                "japanese_phone" => DetectedIdentifierKind::Phone,
                "bank_account" => DetectedIdentifierKind::BankAccount,
                _ => DetectedIdentifierKind::CredentialOrSecret,
            };
            header_class = Some((ColumnRole::DirectIdentifier, kind));
        } else if non_empty > 0 && postal_hits * 2 >= sample_denom {
            header_class = Some((ColumnRole::QuasiIdentifier, DetectedIdentifierKind::PostalCode));
        } else if non_empty > 0 && address_hits * 2 >= sample_denom {
            header_class = Some((ColumnRole::QuasiIdentifier, DetectedIdentifierKind::Address));
        } else if non_empty > 0
            && date_hits * 2 >= sample_denom
            && (header.contains('日') || header.to_ascii_lowercase().contains("date"))
        {
            header_class = Some((
                ColumnRole::QuasiIdentifier,
                DetectedIdentifierKind::BirthDateOrDate,
            ));
        }
    }

    let (role, identifier_kind) =
        header_class.unwrap_or((ColumnRole::NonSensitive, DetectedIdentifierKind::None));
    let recommended_transform = default_transform_for(role, identifier_kind);
    let distinct_count = distinct.len();
    let uniqueness_ratio = if non_empty == 0 {
        0.0
    } else {
        distinct_count as f64 / non_empty as f64
    };

    ColumnRisk {
        index,
        header: header.to_string(),
        role,
        identifier_kind,
        non_empty_count: non_empty,
        distinct_count,
        uniqueness_ratio,
        detected_dlp_categories: dlp_counts,
        recommended_transform,
    }
}

fn resolve_column_indices(
    headers: &[String],
    columns: &[ColumnRisk],
    qi_override: Option<&[String]>,
    sensitive_override: Option<&[String]>,
) -> Result<(Vec<usize>, Vec<usize>), String> {
    let qi_cols = if let Some(names) = qi_override {
        let mut out = Vec::with_capacity(names.len());
        for n in names {
            let idx = headers
                .iter()
                .position(|h| h == n)
                .ok_or_else(|| format!("unknown quasi-identifier column: '{n}'"))?;
            if !out.contains(&idx) {
                out.push(idx);
            }
        }
        out
    } else {
        columns
            .iter()
            .filter(|c| c.role == ColumnRole::QuasiIdentifier)
            .map(|c| c.index)
            .collect()
    };

    let sensitive_cols = if let Some(names) = sensitive_override {
        let mut out = Vec::with_capacity(names.len());
        for n in names {
            let idx = headers
                .iter()
                .position(|h| h == n)
                .ok_or_else(|| format!("unknown sensitive column: '{n}'"))?;
            if !out.contains(&idx) {
                out.push(idx);
            }
        }
        out
    } else {
        columns
            .iter()
            .filter(|c| c.role == ColumnRole::SensitiveAttribute)
            .map(|c| c.index)
            .collect()
    };

    Ok((qi_cols, sensitive_cols))
}

pub fn assess_privacy_metrics(
    headers: &[String],
    rows: &[Vec<String>],
    quasi_identifier_cols: &[usize],
    sensitive_cols: &[usize],
    target_k: usize,
    target_l: usize,
) -> PrivacyMetrics {
    let target_k = target_k.max(1);
    let target_l = target_l.max(1);
    let total_rows = rows.len();
    let qi_names: Vec<String> = quasi_identifier_cols
        .iter()
        .filter_map(|&idx| headers.get(idx).cloned())
        .collect();
    let sens_names: Vec<String> = sensitive_cols
        .iter()
        .filter_map(|&idx| headers.get(idx).cloned())
        .collect();

    if total_rows == 0 {
        return PrivacyMetrics {
            total_rows: 0,
            quasi_identifier_columns: qi_names,
            sensitive_columns: sens_names,
            equivalence_class_count: 0,
            min_k: 0,
            target_k,
            satisfies_k_anonymity: true,
            rows_below_k: 0,
            classes_below_k: 0,
            reidentification_risk_max: 0.0,
            min_l_by_sensitive_col: BTreeMap::new(),
            min_l: None,
            target_l,
            satisfies_l_diversity: true,
        };
    }

    let mut groups: BTreeMap<Vec<String>, Vec<usize>> = BTreeMap::new();
    for (row_idx, row) in rows.iter().enumerate() {
        let key: Vec<String> = quasi_identifier_cols
            .iter()
            .map(|&col_idx| {
                row.get(col_idx)
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default()
            })
            .collect();
        groups.entry(key).or_default().push(row_idx);
    }

    let equivalence_class_count = groups.len();
    let min_k = if quasi_identifier_cols.is_empty() {
        total_rows
    } else {
        groups.values().map(|g| g.len()).min().unwrap_or(0)
    };
    let rows_below_k: usize = if quasi_identifier_cols.is_empty() {
        0
    } else {
        groups
            .values()
            .filter(|g| g.len() < target_k)
            .map(|g| g.len())
            .sum()
    };
    let classes_below_k = if quasi_identifier_cols.is_empty() {
        0
    } else {
        groups.values().filter(|g| g.len() < target_k).count()
    };
    let satisfies_k_anonymity = quasi_identifier_cols.is_empty() || min_k >= target_k;
    let reidentification_risk_max = if min_k > 0 { 1.0 / (min_k as f64) } else { 0.0 };

    let mut min_l_by_sensitive_col = BTreeMap::new();
    for &sens_idx in sensitive_cols {
        let Some(col_name) = headers.get(sens_idx) else {
            continue;
        };
        let mut worst_l: Option<usize> = None;
        for row_indices in groups.values() {
            let mut distinct_vals: BTreeSet<&str> = BTreeSet::new();
            for &r in row_indices {
                let v = rows[r].get(sens_idx).map(String::as_str).unwrap_or("").trim();
                if !v.is_empty() {
                    distinct_vals.insert(v);
                }
            }
            let l_val = distinct_vals.len();
            worst_l = Some(worst_l.map_or(l_val, |prev| prev.min(l_val)));
        }
        if let Some(l_val) = worst_l {
            min_l_by_sensitive_col.insert(col_name.clone(), l_val);
        }
    }
    let min_l = min_l_by_sensitive_col.values().copied().min();
    let satisfies_l_diversity = match min_l {
        Some(l) => l >= target_l,
        None => true,
    };

    PrivacyMetrics {
        total_rows,
        quasi_identifier_columns: qi_names,
        sensitive_columns: sens_names,
        equivalence_class_count,
        min_k,
        target_k,
        satisfies_k_anonymity,
        rows_below_k,
        classes_below_k,
        reidentification_risk_max,
        min_l_by_sensitive_col,
        min_l,
        target_l,
        satisfies_l_diversity,
    }
}

pub fn assess_table_risks(
    dataset: &TabularDataset,
    target_k: usize,
    target_l: usize,
    quasi_identifier_columns: Option<&[String]>,
    sensitive_columns: Option<&[String]>,
) -> Result<TabularRiskReport, String> {
    let columns: Vec<ColumnRisk> = dataset
        .headers
        .iter()
        .enumerate()
        .map(|(i, h)| analyze_column(i, h, &dataset.rows))
        .collect();
    let (qi_cols, sens_cols) = resolve_column_indices(
        &dataset.headers,
        &columns,
        quasi_identifier_columns,
        sensitive_columns,
    )?;
    let privacy_metrics = assess_privacy_metrics(
        &dataset.headers,
        &dataset.rows,
        &qi_cols,
        &sens_cols,
        target_k,
        target_l,
    );
    Ok(TabularRiskReport {
        sheet_name: dataset.sheet_name.clone(),
        row_count: dataset.rows.len(),
        column_count: dataset.headers.len(),
        columns,
        privacy_metrics,
    })
}

fn sha256_hex_bytes(parts: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for p in parts {
        hasher.update(p);
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn resolve_salt(explicit_salt: Option<&str>) -> Result<(String, &'static str, String), String> {
    let (salt_str, mode) = match explicit_salt.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => (s.to_string(), "caller_provided"),
        None => {
            let mut buf = [0u8; 32];
            getrandom::fill(&mut buf)
                .map_err(|e| format!("failed to generate CSPRNG salt: {e}"))?;
            let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
            (hex, "ephemeral_csprng")
        }
    };
    let fp = sha256_hex_bytes(&[b"sorane-salt-fp\0", salt_str.as_bytes()]);
    Ok((salt_str, mode, fp[..16].to_string()))
}

pub fn apply_cell_transform(
    raw: &str,
    col_header: &str,
    transform: &ColumnTransform,
    salt: &str,
) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    match transform {
        ColumnTransform::Keep => raw.to_string(),
        ColumnTransform::Drop => String::new(),
        ColumnTransform::Redact { replacement } => {
            replacement.as_deref().unwrap_or("[REDACTED]").to_string()
        }
        ColumnTransform::Mask {
            keep_prefix,
            keep_suffix,
            mask_char,
        } => {
            let ch = mask_char.unwrap_or('*');
            let chars: Vec<char> = trimmed.chars().collect();
            let len = chars.len();
            if len <= *keep_prefix + *keep_suffix || len <= 2 {
                return std::iter::repeat_n(ch, len.max(3)).collect();
            }
            let hidden = len.saturating_sub(*keep_prefix + *keep_suffix).max(3);
            let mut out = String::with_capacity(len);
            for &c in &chars[..*keep_prefix] {
                out.push(c);
            }
            for _ in 0..hidden {
                out.push(ch);
            }
            for &c in &chars[len - *keep_suffix..] {
                out.push(c);
            }
            out
        }
        ColumnTransform::Pseudonymize { prefix } => {
            let digest = sha256_hex_bytes(&[
                b"sorane-tabular-pseudo-v1\0",
                salt.as_bytes(),
                b"\0",
                col_header.as_bytes(),
                b"\0",
                trimmed.as_bytes(),
            ]);
            let pfx = prefix.as_deref().unwrap_or("PSEUDO-");
            format!("{pfx}{}", &digest[..16])
        }
        ColumnTransform::AgeBand { width } => {
            let Some(age) = parse_age(trimmed) else {
                return "[UNKNOWN_AGE]".to_string();
            };
            let w = (*width).max(1);
            let low = (age / w) * w;
            if low >= 90 {
                return "90+".to_string();
            }
            format!("{low}-{}", low + w - 1)
        }
        ColumnTransform::DateYearOnly => match parse_flexible_date(trimmed) {
            Some((year, _)) => format!("{year:04}"),
            None => "[REDACTED_DATE]".to_string(),
        },
        ColumnTransform::DateYearMonth => match parse_flexible_date(trimmed) {
            Some((year, Some(month))) => format!("{year:04}-{month:02}"),
            Some((year, None)) => format!("{year:04}"),
            None => "[REDACTED_DATE]".to_string(),
        },
        ColumnTransform::PostalPrefix { digits } => {
            let norm = normalize_digits_and_space(trimmed);
            let ascii_digits: String = norm
                .trim_start_matches('〒')
                .chars()
                .filter(|c| c.is_ascii_digit())
                .collect();
            if *digits == 0 {
                return "XXX-XXXX".to_string();
            }
            if ascii_digits.len() < *digits {
                return "[REDACTED_POSTAL]".to_string();
            }
            format!("{}-XXXX", &ascii_digits[..*digits])
        }
        ColumnTransform::PrefectureOnly => extract_prefecture(trimmed)
            .unwrap_or("[OTHER_REGION]")
            .to_string(),
        ColumnTransform::NumericBucket { step } => {
            let norm = normalize_digits_and_space(trimmed);
            let cleaned: String = norm
                .chars()
                .filter(|&c| !matches!(c, ',' | '_' | '¥' | '￥' | '円' | '$' | ' '))
                .collect();
            let Ok(val) = cleaned.parse::<f64>() else {
                return "[REDACTED_NUM]".to_string();
            };
            if !val.is_finite() {
                return "[REDACTED_NUM]".to_string();
            }
            let s = if step.is_finite() && *step > 0.0 {
                *step
            } else {
                10.0
            };
            let low = (val / s).floor() * s;
            let high = low + s;
            format!("[{}, {})", format_bucket_number(low), format_bucket_number(high))
        }
    }
}

pub fn anonymize_table(
    dataset: &TabularDataset,
    options: &AnonymizeOptions,
) -> Result<AnonymizeResult, String> {
    let target_k = options.target_k.max(1);
    let target_l = options.target_l.max(1);
    for col_name in options.column_rules.keys() {
        if !dataset.headers.iter().any(|h| h == col_name) {
            return Err(format!("column_rules references unknown column: '{col_name}'"));
        }
    }

    let col_risks: Vec<ColumnRisk> = dataset
        .headers
        .iter()
        .enumerate()
        .map(|(i, h)| analyze_column(i, h, &dataset.rows))
        .collect();
    let (qi_orig_cols, sens_orig_cols) = resolve_column_indices(
        &dataset.headers,
        &col_risks,
        options.quasi_identifier_columns.as_deref(),
        options.sensitive_columns.as_deref(),
    )?;

    let metrics_before = assess_privacy_metrics(
        &dataset.headers,
        &dataset.rows,
        &qi_orig_cols,
        &sens_orig_cols,
        target_k,
        target_l,
    );

    let (effective_salt, salt_mode, salt_fp) = resolve_salt(options.salt.as_deref())?;

    let mut column_plan = Vec::with_capacity(col_risks.len());
    let mut surviving_indices = Vec::new();
    let mut out_headers = Vec::new();
    let mut transforms = Vec::with_capacity(col_risks.len());

    for risk in &col_risks {
        let applied = options
            .column_rules
            .get(&risk.header)
            .cloned()
            .unwrap_or_else(|| risk.recommended_transform.clone());
        column_plan.push(AppliedColumnRule {
            header: risk.header.clone(),
            detected_role: risk.role,
            identifier_kind: risk.identifier_kind,
            applied_transform: applied.clone(),
        });
        if !matches!(applied, ColumnTransform::Drop) {
            surviving_indices.push(risk.index);
            out_headers.push(risk.header.clone());
        }
        transforms.push(applied);
    }

    // Remap QI and sensitive column indices into the surviving output table.
    let qi_out_cols: Vec<usize> = qi_orig_cols
        .iter()
        .filter_map(|orig_idx| surviving_indices.iter().position(|idx| idx == orig_idx))
        .collect();
    let sens_out_cols: Vec<usize> = sens_orig_cols
        .iter()
        .filter_map(|orig_idx| surviving_indices.iter().position(|idx| idx == orig_idx))
        .collect();

    let mut transformed_rows = Vec::with_capacity(dataset.rows.len());
    for row in &dataset.rows {
        let mut out_row = Vec::with_capacity(surviving_indices.len());
        for &src_idx in &surviving_indices {
            let val = row.get(src_idx).map(String::as_str).unwrap_or("");
            let header = &dataset.headers[src_idx];
            out_row.push(apply_cell_transform(val, header, &transforms[src_idx], &effective_salt));
        }
        transformed_rows.push(out_row);
    }

    let mut suppressed_rows = 0usize;
    let final_rows = if options.suppress_below_k && target_k >= 2 && !qi_out_cols.is_empty() {
        let mut counts: BTreeMap<Vec<String>, usize> = BTreeMap::new();
        for row in &transformed_rows {
            let key: Vec<String> = qi_out_cols
                .iter()
                .map(|&idx| row.get(idx).map(|s| s.trim().to_string()).unwrap_or_default())
                .collect();
            *counts.entry(key).or_insert(0) += 1;
        }
        let mut kept = Vec::with_capacity(transformed_rows.len());
        for row in transformed_rows {
            let key: Vec<String> = qi_out_cols
                .iter()
                .map(|&idx| row.get(idx).map(|s| s.trim().to_string()).unwrap_or_default())
                .collect();
            if counts.get(&key).copied().unwrap_or(0) >= target_k {
                kept.push(row);
            } else {
                suppressed_rows += 1;
            }
        }
        kept
    } else {
        transformed_rows
    };

    let metrics_after = assess_privacy_metrics(
        &out_headers,
        &final_rows,
        &qi_out_cols,
        &sens_out_cols,
        target_k,
        target_l,
    );

    let mut residual_dlp_counts: BTreeMap<String, usize> = BTreeMap::new();
    for row in &final_rows {
        for cell in row {
            if cell.trim().is_empty() {
                continue;
            }
            let report = scan_content_dlp(cell);
            for (cat, cnt) in report.counts_by_category {
                *residual_dlp_counts.entry(cat).or_insert(0) += cnt;
            }
        }
    }

    let passed_post_check = residual_dlp_counts.is_empty()
        && (!options.suppress_below_k || metrics_after.satisfies_k_anonymity);

    let audit = TabularAnonymizationAudit {
        schema: "sorane.docs.tabular_anonymization_audit.v1".to_string(),
        source_sha256: None,
        output_sha256: None,
        sheet_name: dataset.sheet_name.clone(),
        rows_in: dataset.rows.len(),
        rows_out: final_rows.len(),
        suppressed_rows,
        columns_in: dataset.headers.len(),
        columns_out: out_headers.len(),
        column_plan,
        salt_mode: salt_mode.to_string(),
        salt_fingerprint_sha256_prefix: salt_fp,
        metrics_before,
        metrics_after,
        residual_dlp_counts,
        passed_post_check,
    };

    Ok(AnonymizeResult {
        headers: out_headers,
        rows: final_rows,
        audit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_dataset() -> TabularDataset {
        TabularDataset {
            sheet_name: "住民名簿".to_string(),
            headers: vec![
                "職員ID".into(),
                "氏名".into(),
                "生年月日".into(),
                "郵便番号".into(),
                "住所".into(),
                "年齢".into(),
                "部署".into(),
                "傷病名".into(),
                "メールアドレス".into(),
            ],
            rows: vec![
                vec![
                    "E001".into(),
                    "山田太郎".into(),
                    "昭和60年12月31日".into(),
                    "〒100-0001".into(),
                    "東京都千代田区霞が関1-1-1".into(),
                    "39歳".into(),
                    "総務課".into(),
                    "高血圧".into(),
                    "yamada@example.go.jp".into(),
                ],
                vec![
                    "E002".into(),
                    "佐藤花子".into(),
                    "1985-04-12".into(),
                    "100-0014".into(),
                    "東京都港区芝公園1-2-3".into(),
                    "38".into(),
                    "総務課".into(),
                    "糖尿病".into(),
                    "sato@example.go.jp".into(),
                ],
                vec![
                    "E003".into(),
                    "鈴木一郎".into(),
                    "平成元年1月8日".into(),
                    "530-0001".into(),
                    "大阪府大阪市北区梅田1-1".into(),
                    "35歳".into(),
                    "福祉課".into(),
                    "花粉症".into(),
                    "suzuki@example.go.jp".into(),
                ],
            ],
        }
    }

    #[test]
    fn japanese_eras_prefectures_postal_age_and_buckets_transform_accurately() {
        assert_eq!(
            apply_cell_transform("令和5年4月1日", "生年月日", &ColumnTransform::DateYearOnly, ""),
            "2023"
        );
        assert_eq!(
            apply_cell_transform("令和元年５月１日", "生年月日", &ColumnTransform::DateYearMonth, ""),
            "2019-05"
        );
        assert_eq!(
            apply_cell_transform("昭和60年12月31日", "生年月日", &ColumnTransform::DateYearOnly, ""),
            "1985"
        );
        assert_eq!(
            apply_cell_transform("平成元年1月8日", "生年月日", &ColumnTransform::DateYearOnly, ""),
            "1989"
        );
        assert_eq!(
            apply_cell_transform("R5.4.1", "生年月日", &ColumnTransform::DateYearMonth, ""),
            "2023-04"
        );

        assert_eq!(
            apply_cell_transform("〒１００－０００１", "郵便番号", &ColumnTransform::PostalPrefix { digits: 3 }, ""),
            "100-XXXX"
        );
        assert_eq!(
            apply_cell_transform("東京都千代田区霞が関1-1-1", "住所", &ColumnTransform::PrefectureOnly, ""),
            "東京都"
        );
        assert_eq!(
            apply_cell_transform("京都府京都市中京区...", "住所", &ColumnTransform::PrefectureOnly, ""),
            "京都府"
        );
        assert_eq!(
            apply_cell_transform("北海道札幌市中央区北1条", "住所", &ColumnTransform::PrefectureOnly, ""),
            "北海道"
        );
        assert_eq!(
            apply_cell_transform("34歳", "年齢", &ColumnTransform::AgeBand { width: 10 }, ""),
            "30-39"
        );
        assert_eq!(
            apply_cell_transform("¥4,850,000", "年収", &ColumnTransform::NumericBucket { step: 1_000_000.0 }, ""),
            "[4000000, 5000000)"
        );
        assert_eq!(
            apply_cell_transform("AB", "Code", &ColumnTransform::Mask { keep_prefix: 1, keep_suffix: 1, mask_char: None }, ""),
            "***"
        );
    }

    #[test]
    fn pseudonymization_is_deterministic_per_salt_and_column() {
        let tf = ColumnTransform::Pseudonymize {
            prefix: Some("ID-".into()),
        };
        let a1 = apply_cell_transform("E001", "職員ID", &tf, "salt-one");
        let a2 = apply_cell_transform("E001", "職員ID", &tf, "salt-one");
        let b = apply_cell_transform("E001", "職員ID", &tf, "salt-two");
        let other_col = apply_cell_transform("E001", "顧客ID", &tf, "salt-one");

        assert_eq!(a1, a2);
        assert_ne!(a1, b);
        assert_ne!(a1, other_col);
        assert!(a1.starts_with("ID-"));
        assert!(!a1.contains("E001"));
    }

    #[test]
    fn k_anonymity_suppression_raises_min_k_and_audit_omits_raw_pii_and_salt() {
        let mut ds = sample_dataset();
        // Add a second Osaka/Fukushi record with identical generalized QIs so target_k = 2 splits nicely:
        // E001 & E002 share (1985, 100-XXXX, 東京都, 30-39, 総務課) -> class size 2 (>= 2)
        // E003 has (1989, 530-XXXX, 大阪府, 30-39, 福祉課) -> class size 1 (< 2) => suppressed!
        let mut opts = AnonymizeOptions::safe_default();
        opts.target_k = 2;
        opts.target_l = 2;
        opts.suppress_below_k = true;
        opts.salt = Some("top-secret-salt-value-999".to_string());

        let result = anonymize_table(&ds, &opts).unwrap();
        assert_eq!(result.audit.metrics_before.min_k, 1);
        assert!(!result.audit.metrics_before.satisfies_k_anonymity);
        assert_eq!(result.audit.suppressed_rows, 1);
        assert_eq!(result.rows.len(), 2);
        assert_eq!(result.audit.metrics_after.min_k, 2);
        assert!(result.audit.metrics_after.satisfies_k_anonymity);
        assert_eq!(result.audit.metrics_after.min_l, Some(2));
        assert!(result.audit.metrics_after.satisfies_l_diversity);
        assert!(result.audit.residual_dlp_counts.is_empty());
        assert!(result.audit.passed_post_check);

        // Name & Email were dropped cleanly.
        assert!(!result.headers.contains(&"氏名".to_string()));
        assert!(!result.headers.contains(&"メールアドレス".to_string()));

        // Salt & raw PII must never appear in serialized audit JSON or anonymized table cells.
        let audit_json = serde_json::to_string(&result.audit).unwrap();
        for forbidden in [
            "top-secret-salt-value-999",
            "山田太郎",
            "佐藤花子",
            "鈴木一郎",
            "yamada@example.go.jp",
            "sato@example.go.jp",
            "E001",
            "霞が関",
        ] {
            assert!(!audit_json.contains(forbidden), "audit leaked: {forbidden}");
        }

        // Ephemeral CSPRNG salt works identically when salt is None
        opts.salt = None;
        ds.rows.pop();
        let ephemeral = anonymize_table(&ds, &opts).unwrap();
        assert_eq!(ephemeral.audit.salt_mode, "ephemeral_csprng");
        assert_eq!(ephemeral.audit.salt_fingerprint_sha256_prefix.len(), 16);
    }

    #[test]
    fn csv_and_xlsx_round_trip_prevents_formula_injection() {
        let headers = vec!["職員ID".into(), "コメント".into()];
        let rows = vec![vec!["E001".into(), "=CMD|' /C calc'!A0".into()]];

        let xlsx_bytes = write_table_bytes(&headers, &rows, TabularFormat::Xlsx, "Anonymized").unwrap();
        let pres = crate::read_xlsx(&xlsx_bytes).unwrap();
        let (_, sheet) = find_sheet_in_xlsx(&pres, None).unwrap();
        let formula_cell = sheet.cell(1, 1).unwrap();
        assert!(formula_cell.formula.is_none(), "cell must stay literal string, never an Excel formula");
        assert_eq!(formula_cell.value, CellValue::Text("=CMD|' /C calc'!A0".into()));

        let back = read_table_bytes(&xlsx_bytes, TabularFormat::Xlsx, None, 1).unwrap();
        assert_eq!(back.headers, headers);
        assert_eq!(back.rows, rows);

        let csv_bytes = write_table_bytes(&headers, &rows, TabularFormat::Csv, "Sheet1").unwrap();
        let back_csv = read_table_bytes(&csv_bytes, TabularFormat::Csv, None, 1).unwrap();
        assert_eq!(back_csv.headers, headers);
        assert_eq!(back_csv.rows, rows);
    }

    #[test]
    fn presentation_sheet_listing_and_dataset_extraction_work() {
        let b1 = write_table_bytes(
            &["氏名".into(), "年齢".into()],
            &[vec!["山田太郎".into(), "34".into()]],
            TabularFormat::Xlsx,
            "社員名簿",
        )
        .unwrap();
        let b2 = write_table_bytes(
            &["部署".into(), "年収".into()],
            &[vec!["総務課".into(), "5000000".into()]],
            TabularFormat::Xlsx,
            "給与一覧",
        )
        .unwrap();
        let mut pres = crate::read_xlsx(&b1).unwrap();
        let pres2 = crate::read_xlsx(&b2).unwrap();
        pres.slides.push(pres2.slides[0].clone());

        let sheets = list_presentation_sheet_names(&pres);
        assert_eq!(sheets, vec!["社員名簿", "給与一覧"]);

        let ds_first = dataset_from_presentation(&pres, None, 1).unwrap();
        assert_eq!(ds_first.sheet_name, "社員名簿");
        assert_eq!(ds_first.headers, vec!["氏名", "年齢"]);
        assert_eq!(ds_first.rows, vec![vec!["山田太郎", "34"]]);

        let ds_second = dataset_from_presentation(&pres, Some("給与一覧"), 1).unwrap();
        assert_eq!(ds_second.sheet_name, "給与一覧");
        assert_eq!(ds_second.headers, vec!["部署", "年収"]);
        assert_eq!(ds_second.rows, vec![vec!["総務課", "5000000"]]);

        assert!(dataset_from_presentation(&pres, Some("存在しないシート"), 1).is_err());
    }
}
