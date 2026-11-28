// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Pure-Rust, Wasm-compatible data cleansing and variant clustering engine (Phase 1).

use std::collections::{BTreeMap, HashMap};
use unicode_normalization::UnicodeNormalization;

use crate::variant_clusters;

pub const MAX_CELLS: usize = 100_000;
pub const MAX_TOTAL_CHARS: usize = 1_000_000;
pub const MAX_CELL_CHARS: usize = 4_096;
pub const MAX_GROUPS: usize = 200;
pub const MAX_VARIANTS_PER_GROUP: usize = 20;
pub const MAX_LOCATIONS_PER_VARIANT: usize = 10;

/// Severity of a data quality / cleansing finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanseSeverity {
    Info,
    Warning,
    Error,
}

/// Proposed replacement patch for one or more cells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleansePatch {
    pub original: String,
    pub replacement: String,
    pub affected_cells: usize,
}

/// Common finding model shared across Phase 1 cleansing and future Phase 2/3 checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanseFinding {
    pub rule_id: &'static str,
    pub severity: CleanseSeverity,
    pub locations: Vec<(u32, u32)>,
    pub summary: String,
    pub patch: Option<CleansePatch>,
}

/// Width conversion mode for ASCII letters, digits, and symbols.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WidthMode {
    #[default]
    Keep,
    ToHalfWidth,
    ToFullWidth,
}

/// Rule toggles for deterministic text hygiene.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HygieneOptions {
    pub strip_invisible: bool,
    pub trim_whitespace: bool,
    pub collapse_spaces: bool,
    pub normalize_nfc: bool,
    pub ascii_width: WidthMode,
    pub katakana_to_fullwidth: bool,
    pub normalize_numeric_hyphens: bool,
}

impl Default for HygieneOptions {
    fn default() -> Self {
        Self {
            strip_invisible: true,
            trim_whitespace: true,
            collapse_spaces: false,
            normalize_nfc: true,
            ascii_width: WidthMode::Keep,
            katakana_to_fullwidth: false,
            normalize_numeric_hyphens: false,
        }
    }
}

/// Per-cell change produced by [`scan_hygiene`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HygieneCellChange {
    pub col: u32,
    pub row: u32,
    pub original: String,
    pub cleaned: String,
    pub rules: Vec<&'static str>,
}

/// Summary report returned by [`scan_hygiene`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HygieneReport {
    pub changes: Vec<HygieneCellChange>,
    pub findings: Vec<CleanseFinding>,
    pub scanned_cells: usize,
    pub skipped_too_long: usize,
    pub truncated: bool,
}

/// Options for variant clustering in [`cluster_variants`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClusterOptions {
    pub use_variant_clusters: bool,
    pub expand_corporate_symbols: bool,
    pub ignore_case: bool,
    pub ignore_spaces: bool,
    pub ignore_hyphens: bool,
}

impl Default for ClusterOptions {
    fn default() -> Self {
        Self {
            use_variant_clusters: false,
            expand_corporate_symbols: true,
            ignore_case: true,
            ignore_spaces: true,
            ignore_hyphens: true,
        }
    }
}

/// One distinct surface form inside a [`VariantGroup`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantItem {
    pub value: String,
    pub count: usize,
    pub sample_locations: Vec<(u32, u32)>,
}

/// A cluster of two or more surface forms sharing the same normalization key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantGroup {
    pub key: String,
    pub total_count: usize,
    pub suggested_representative: String,
    pub variants: Vec<VariantItem>,
    pub truncated_variants: usize,
}

/// Summary report returned by [`cluster_variants`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClusterReport {
    pub groups: Vec<VariantGroup>,
    pub scanned_cells: usize,
    pub skipped_too_long: usize,
    pub truncated: bool,
    pub truncated_groups: usize,
}

fn is_invisible_or_bad_control(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}' // soft hyphen
            | '\u{200B}' // zero-width space
            | '\u{200C}' // zero-width non-joiner
            | '\u{200D}' // zero-width joiner
            | '\u{2060}' // word joiner
            | '\u{FEFF}' // BOM / ZWNBSP
    ) || (c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

fn strip_invisible_chars(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '\u{00A0}' {
            out.push(' ');
        } else if !is_invisible_or_bad_control(c) {
            out.push(c);
        }
    }
    out
}

fn trim_spaces(s: &str) -> &str {
    s.trim_matches(|c: char| c == ' ' || c == '\u{3000}' || c == '\t')
}

fn collapse_consecutive_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for c in s.chars() {
        if c == ' ' || c == '\u{3000}' {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            prev_space = false;
            out.push(c);
        }
    }
    out
}

fn to_halfwidth_ascii(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32((c as u32) - 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .collect()
}

fn to_fullwidth_ascii(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            ' ' => '\u{3000}',
            '\u{0021}'..='\u{007E}' => char::from_u32((c as u32) + 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .collect()
}

fn halfwidth_katakana_base(c: char) -> Option<char> {
    let idx = match c {
        '｡' => return Some('。'),
        '｢' => return Some('「'),
        '｣' => return Some('」'),
        '､' => return Some('、'),
        '･' => return Some('・'),
        'ｰ' => return Some('ー'),
        'ﾞ' => return Some('゛'),
        'ﾟ' => return Some('゜'),
        '\u{FF66}'..='\u{FF9D}' => (c as u32) - 0xFF66,
        _ => return None,
    };
    const TABLE: [char; 56] = [
        'ヲ', 'ァ', 'ィ', 'ゥ', 'ェ', 'ォ', 'ャ', 'ュ', 'ョ', 'ッ', 'ー', 'ア', 'イ', 'ウ',
        'エ', 'オ', 'カ', 'キ', 'ク', 'ケ', 'コ', 'サ', 'シ', 'ス', 'セ', 'ソ', 'タ', 'チ',
        'ツ', 'テ', 'ト', 'ナ', 'ニ', 'ヌ', 'ネ', 'ノ', 'ハ', 'ヒ', 'フ', 'ヘ', 'ホ', 'マ',
        'ミ', 'ム', 'メ', 'モ', 'ヤ', 'ユ', 'ヨ', 'ラ', 'リ', 'ル', 'レ', 'ロ', 'ワ', 'ン',
    ];
    TABLE.get(idx as usize).copied()
}

fn combine_dakuten(base: char) -> Option<char> {
    match base {
        'ウ' => Some('ヴ'),
        'カ' => Some('ガ'),
        'キ' => Some('ギ'),
        'ク' => Some('グ'),
        'ケ' => Some('ゲ'),
        'コ' => Some('ゴ'),
        'サ' => Some('ザ'),
        'シ' => Some('ジ'),
        'ス' => Some('ズ'),
        'セ' => Some('ゼ'),
        'ソ' => Some('ゾ'),
        'タ' => Some('ダ'),
        'チ' => Some('ヂ'),
        'ツ' => Some('ヅ'),
        'テ' => Some('デ'),
        'ト' => Some('ド'),
        'ハ' => Some('バ'),
        'ヒ' => Some('ビ'),
        'フ' => Some('ブ'),
        'ヘ' => Some('ベ'),
        'ホ' => Some('ボ'),
        'ワ' => Some('ヷ'),
        'ヲ' => Some('ヺ'),
        _ => None,
    }
}

fn combine_handakuten(base: char) -> Option<char> {
    match base {
        'ハ' => Some('パ'),
        'ヒ' => Some('ピ'),
        'フ' => Some('プ'),
        'ヘ' => Some('ペ'),
        'ホ' => Some('ポ'),
        _ => None,
    }
}

fn halfwidth_katakana_to_fullwidth(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(full) = halfwidth_katakana_base(c) {
            if let Some(&next) = chars.peek() {
                if next == 'ﾞ' {
                    if let Some(voiced) = combine_dakuten(full) {
                        out.push(voiced);
                        chars.next();
                        continue;
                    }
                } else if next == 'ﾟ' {
                    if let Some(semi) = combine_handakuten(full) {
                        out.push(semi);
                        chars.next();
                        continue;
                    }
                }
            }
            out.push(full);
        } else {
            out.push(c);
        }
    }
    out
}

fn is_hyphen_or_dash(c: char) -> bool {
    matches!(
        c,
        '-' | '\u{2010}' // hyphen
            | '\u{2011}' // non-breaking hyphen
            | '\u{2012}' // figure dash
            | '\u{2013}' // en dash
            | '\u{2014}' // em dash
            | '\u{2015}' // horizontal bar
            | '\u{2212}' // minus sign
            | '\u{30FC}' // katakana prolonged sound mark
            | '\u{FF0D}' // fullwidth hyphen-minus
            | '\u{FF70}' // halfwidth katakana prolonged sound mark
    )
}

fn is_ascii_or_fullwidth_digit(c: char) -> bool {
    c.is_ascii_digit() || ('\u{FF10}'..='\u{FF19}').contains(&c)
}

fn normalize_hyphens_between_digits(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for (i, &c) in chars.iter().enumerate() {
        if is_hyphen_or_dash(c) {
            let prev_digit = i > 0 && is_ascii_or_fullwidth_digit(chars[i - 1]);
            let next_digit = i + 1 < chars.len() && is_ascii_or_fullwidth_digit(chars[i + 1]);
            if prev_digit && next_digit {
                out.push('-');
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// Apply enabled hygiene transformations to `input` and return the cleaned string.
pub fn cleanse_text(input: &str, opts: &HygieneOptions) -> String {
    let (cleaned, _) = cleanse_text_with_rules(input, opts);
    cleaned
}

fn cleanse_text_with_rules(input: &str, opts: &HygieneOptions) -> (String, Vec<&'static str>) {
    let mut current = input.to_string();
    let mut rules = Vec::new();

    if opts.strip_invisible {
        let next = strip_invisible_chars(&current);
        if next != current {
            rules.push("cleanse.invisible_chars");
            current = next;
        }
    }

    if opts.normalize_nfc {
        let next: String = current.nfc().collect();
        if next != current {
            rules.push("cleanse.unicode_nfc");
            current = next;
        }
    }

    if opts.katakana_to_fullwidth {
        let next = halfwidth_katakana_to_fullwidth(&current);
        if next != current {
            rules.push("cleanse.katakana_fullwidth");
            current = next;
        }
    }

    match opts.ascii_width {
        WidthMode::Keep => {}
        WidthMode::ToHalfWidth => {
            let next = to_halfwidth_ascii(&current);
            if next != current {
                rules.push("cleanse.width_half");
                current = next;
            }
        }
        WidthMode::ToFullWidth => {
            let next = to_fullwidth_ascii(&current);
            if next != current {
                rules.push("cleanse.width_full");
                current = next;
            }
        }
    }

    if opts.normalize_numeric_hyphens {
        let next = normalize_hyphens_between_digits(&current);
        if next != current {
            rules.push("cleanse.numeric_hyphen");
            current = next;
        }
    }

    if opts.trim_whitespace {
        let trimmed = trim_spaces(&current);
        if trimmed.len() != current.len() {
            rules.push("cleanse.trim_whitespace");
            current = trimmed.to_string();
        }
    }

    if opts.collapse_spaces {
        let next = collapse_consecutive_spaces(&current);
        if next != current {
            rules.push("cleanse.collapse_spaces");
            current = next;
        }
    }

    (current, rules)
}

/// Scan cells for deterministic text hygiene improvements.
pub fn scan_hygiene<'a, I>(cells: I, opts: &HygieneOptions) -> HygieneReport
where
    I: IntoIterator<Item = (u32, u32, &'a str)>,
{
    let mut report = HygieneReport::default();
    let mut total_chars = 0usize;
    let mut rule_locations: BTreeMap<&'static str, Vec<(u32, u32)>> = BTreeMap::new();

    for (col, row, text) in cells {
        if report.scanned_cells >= MAX_CELLS || total_chars >= MAX_TOTAL_CHARS {
            report.truncated = true;
            break;
        }
        let char_count = text.chars().count();
        if char_count > MAX_CELL_CHARS {
            report.skipped_too_long += 1;
            continue;
        }
        report.scanned_cells += 1;
        total_chars += char_count;

        let (cleaned, rules) = cleanse_text_with_rules(text, opts);
        if !rules.is_empty() && cleaned != text {
            for &r in &rules {
                rule_locations.entry(r).or_default().push((col, row));
            }
            report.changes.push(HygieneCellChange {
                col,
                row,
                original: text.to_string(),
                cleaned,
                rules,
            });
        }
    }

    for (rule_id, locations) in rule_locations {
        let count = locations.len();
        report.findings.push(CleanseFinding {
            rule_id,
            severity: CleanseSeverity::Warning,
            locations,
            summary: format!("{rule_id}: {count} セルに整形対象があります"),
            patch: None,
        });
    }

    report
}

fn expand_corporate_abbr(s: &str) -> String {
    s.replace('㈱', "株式会社")
        .replace('㈲', "有限会社")
        .replace('㈳', "社団法人")
        .replace('㈶', "財団法人")
        .replace('㈹', "代表")
        .replace("(株)", "株式会社")
        .replace("（株）", "株式会社")
        .replace("(有)", "有限会社")
        .replace("（有）", "有限会社")
}

/// Build a canonical comparison key for variant clustering without mutating source text.
pub fn normalization_key(input: &str, opts: &ClusterOptions) -> String {
    let mut s = strip_invisible_chars(input);
    s = s.nfc().collect();
    s = halfwidth_katakana_to_fullwidth(&s);
    s = to_halfwidth_ascii(&s);

    if opts.expand_corporate_symbols {
        s = expand_corporate_abbr(&s);
    }

    let variants_dict = if opts.use_variant_clusters {
        variant_clusters::embedded()
    } else {
        None
    };

    let mut out = String::with_capacity(s.len());
    for mut c in s.chars() {
        if opts.ignore_spaces && (c == ' ' || c == '\u{3000}' || c == '\t') {
            continue;
        }
        if opts.ignore_hyphens && is_hyphen_or_dash(c) {
            continue;
        }
        if opts.ignore_case && c.is_ascii_alphabetic() {
            c = c.to_ascii_lowercase();
        }
        if let Some(dict) = variants_dict {
            c = dict.cluster(c).map(|cl| cl.representative).unwrap_or(c);
        }
        out.push(c);
    }
    out
}

/// Group cells by [`normalization_key`] and return clusters with 2 or more distinct surface forms.
pub fn cluster_variants<'a, I>(cells: I, opts: &ClusterOptions) -> ClusterReport
where
    I: IntoIterator<Item = (u32, u32, &'a str)>,
{
    let mut report = ClusterReport::default();
    let mut total_chars = 0usize;
    let mut buckets: HashMap<String, HashMap<String, (usize, Vec<(u32, u32)>)>> = HashMap::new();

    for (col, row, text) in cells {
        if report.scanned_cells >= MAX_CELLS || total_chars >= MAX_TOTAL_CHARS {
            report.truncated = true;
            break;
        }
        let trimmed = trim_spaces(text);
        if trimmed.is_empty() {
            continue;
        }
        let char_count = text.chars().count();
        if char_count > MAX_CELL_CHARS {
            report.skipped_too_long += 1;
            continue;
        }
        report.scanned_cells += 1;
        total_chars += char_count;

        let key = normalization_key(text, opts);
        if key.is_empty() {
            continue;
        }
        let entry = buckets.entry(key).or_default();
        let item = entry
            .entry(text.to_string())
            .or_insert_with(|| (0, Vec::new()));
        item.0 += 1;
        if item.1.len() < MAX_LOCATIONS_PER_VARIANT {
            item.1.push((col, row));
        }
    }

    let mut groups: Vec<VariantGroup> = buckets
        .into_iter()
        .filter_map(|(key, surface_map)| {
            if surface_map.len() < 2 {
                return None;
            }
            let total_count: usize = surface_map.values().map(|(c, _)| *c).sum();
            let mut items: Vec<VariantItem> = surface_map
                .into_iter()
                .map(|(value, (count, sample_locations))| VariantItem {
                    value,
                    count,
                    sample_locations,
                })
                .collect();
            items.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
            let truncated_variants = items.len().saturating_sub(MAX_VARIANTS_PER_GROUP);
            items.truncate(MAX_VARIANTS_PER_GROUP);
            let suggested_representative = items
                .first()
                .map(|v| v.value.clone())
                .unwrap_or_default();
            Some(VariantGroup {
                key,
                total_count,
                suggested_representative,
                variants: items,
                truncated_variants,
            })
        })
        .collect();

    groups.sort_by(|a, b| {
        b.total_count
            .cmp(&a.total_count)
            .then_with(|| a.key.cmp(&b.key))
    });
    report.truncated_groups = groups.len().saturating_sub(MAX_GROUPS);
    groups.truncate(MAX_GROUPS);
    report.groups = groups;
    report
}

/// Target data format for [`scan_format`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FormatKind {
    #[default]
    PostalCode,
    Phone,
    Email,
    CorporateNumber,
}

/// One format validation issue or normalization candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatIssue {
    pub col: u32,
    pub row: u32,
    pub value: String,
    pub suggested: Option<String>,
    pub is_invalid: bool,
}

/// Summary report returned by [`scan_format`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FormatReport {
    pub kind: FormatKind,
    pub issues: Vec<FormatIssue>,
    pub scanned_cells: usize,
    pub skipped_too_long: usize,
    pub truncated: bool,
}

/// Validate cells against [`FormatKind`] using shared `ibis_calc` validators.
pub fn scan_format<'a, I>(cells: I, kind: FormatKind) -> FormatReport
where
    I: IntoIterator<Item = (u32, u32, &'a str)>,
{
    let mut report = FormatReport {
        kind,
        ..Default::default()
    };
    let mut total_chars = 0usize;

    for (col, row, text) in cells {
        if report.scanned_cells >= MAX_CELLS || total_chars >= MAX_TOTAL_CHARS {
            report.truncated = true;
            break;
        }
        let trimmed = trim_spaces(text);
        if trimmed.is_empty() {
            continue;
        }
        let char_count = text.chars().count();
        if char_count > MAX_CELL_CHARS {
            report.skipped_too_long += 1;
            continue;
        }
        report.scanned_cells += 1;
        total_chars += char_count;

        match kind {
            FormatKind::PostalCode => match ibis_calc::functions::normalize_postal_text(text) {
                None => report.issues.push(FormatIssue {
                    col,
                    row,
                    value: text.to_string(),
                    suggested: None,
                    is_invalid: true,
                }),
                Some(norm) if norm != text => report.issues.push(FormatIssue {
                    col,
                    row,
                    value: text.to_string(),
                    suggested: Some(norm),
                    is_invalid: false,
                }),
                Some(_) => {}
            },
            FormatKind::Phone => {
                if !ibis_calc::functions::is_valid_phone_text(text) {
                    report.issues.push(FormatIssue {
                        col,
                        row,
                        value: text.to_string(),
                        suggested: None,
                        is_invalid: true,
                    });
                }
            }
            FormatKind::Email => {
                if !ibis_calc::functions::is_valid_email_text(text) {
                    report.issues.push(FormatIssue {
                        col,
                        row,
                        value: text.to_string(),
                        suggested: None,
                        is_invalid: true,
                    });
                }
            }
            FormatKind::CorporateNumber => {
                match ibis_calc::functions::normalize_corporate_number_text(text) {
                    None => report.issues.push(FormatIssue {
                        col,
                        row,
                        value: text.to_string(),
                        suggested: None,
                        is_invalid: true,
                    }),
                    Some(norm) if norm != text => report.issues.push(FormatIssue {
                        col,
                        row,
                        value: text.to_string(),
                        suggested: Some(norm),
                        is_invalid: false,
                    }),
                    Some(_) => {}
                }
            }
        }
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanses_invisible_nbsp_nfc_and_whitespace() {
        let opts = HygieneOptions::default();
        // NFD 'か' + U+3099 + ZWSP + NBSP + trailing fullwidth space
        let input = "　か\u{3099}\u{200B}行\u{00A0}テスト　";
        assert_eq!(cleanse_text(input, &opts), "が行 テスト");
    }

    #[test]
    fn converts_width_katakana_and_numeric_hyphens() {
        let opts = HygieneOptions {
            ascii_width: WidthMode::ToHalfWidth,
            katakana_to_fullwidth: true,
            normalize_numeric_hyphens: true,
            collapse_spaces: true,
            ..Default::default()
        };
        let input = "０３ー１２３４−５６７８　ｶﾞｷﾞｸﾞｹﾞｺﾞ　ﾊﾟﾋﾟﾌﾟﾍﾟﾎﾟ";
        assert_eq!(cleanse_text(input, &opts), "03-1234-5678 ガギグゲゴ パピプペポ");
    }

    #[test]
    fn scan_hygiene_reports_findings_and_skips_long_cells() {
        let opts = HygieneOptions::default();
        let long_text = "a".repeat(MAX_CELL_CHARS + 1);
        let cells = vec![
            (0, 0, "正常"),
            (0, 1, " 前後空白 "),
            (0, 2, "ゼロ幅\u{200B}あり"),
            (0, 3, long_text.as_str()),
        ];
        let report = scan_hygiene(cells, &opts);
        assert_eq!(report.scanned_cells, 3);
        assert_eq!(report.skipped_too_long, 1);
        assert_eq!(report.changes.len(), 2);
        assert_eq!(report.changes[0].cleaned, "前後空白");
        assert_eq!(report.changes[1].cleaned, "ゼロ幅あり");
        assert!(!report.findings.is_empty());
    }

    #[test]
    fn clusters_corporate_and_width_variants() {
        let opts = ClusterOptions::default();
        let cells = vec![
            (0, 0, "株式会社ソラネ"),
            (0, 1, "㈱ソラネ"),
            (0, 2, "（株）ソラネ"),
            (0, 3, "株式会社ソラネ"),
            (0, 4, "ＴＯＫＹＯ"),
            (0, 5, "tokyo"),
            (0, 6, "大阪"), // single variant -> not included
        ];
        let report = cluster_variants(cells, &opts);
        assert_eq!(report.groups.len(), 2);
        assert_eq!(report.groups[0].suggested_representative, "株式会社ソラネ");
        assert_eq!(report.groups[0].total_count, 4);
        assert_eq!(report.groups[0].variants.len(), 3);
        assert_eq!(report.groups[1].variants.len(), 2);
    }

    #[test]
    fn validates_formats_and_suggests_normalization() {
        let postal = scan_format(
            vec![(0, 0, "100-0001"), (0, 1, "〒１０００００１"), (0, 2, "123")],
            FormatKind::PostalCode,
        );
        assert_eq!(postal.issues.len(), 2);
        assert!(!postal.issues[0].is_invalid);
        assert_eq!(postal.issues[0].suggested.as_deref(), Some("100-0001"));
        assert!(postal.issues[1].is_invalid);

        let phone = scan_format(
            vec![(0, 0, "03-1234-5678"), (0, 1, "abc")],
            FormatKind::Phone,
        );
        assert_eq!(phone.issues.len(), 1);
        assert!(phone.issues[0].is_invalid);

        let email = scan_format(
            vec![(0, 0, "user@example.com"), (0, 1, "invalid@")],
            FormatKind::Email,
        );
        assert_eq!(email.issues.len(), 1);
        assert!(email.issues[0].is_invalid);

        let corp = scan_format(
            vec![(0, 0, "3000012010001"), (0, 1, "３－００００－１２０１－０００１"), (0, 2, "1000012010001")],
            FormatKind::CorporateNumber,
        );
        assert_eq!(corp.issues.len(), 2);
        assert!(!corp.issues[0].is_invalid);
        assert_eq!(corp.issues[0].suggested.as_deref(), Some("3000012010001"));
        assert!(corp.issues[1].is_invalid);
    }
}
