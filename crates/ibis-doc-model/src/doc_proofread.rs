// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Pure-Rust, Wasm-compatible Japanese rule-based proofreading and consistency checker (Phase 2).

use std::collections::HashMap;

use crate::data_cleanse::{CleanseSeverity, HygieneOptions, cleanse_text};

pub const MAX_BLOCKS: usize = 50_000;
pub const MAX_TOTAL_CHARS: usize = 2_000_000;

/// Toggleable rule categories for [`proofread_blocks`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProofreadOptions {
    pub check_hygiene: bool,
    pub check_punctuation_mix: bool,
    pub check_style_mix: bool,
    pub check_brackets: bool,
    pub check_variants: bool,
    pub check_redundant: bool,
    pub check_ranuki: bool,
}

impl Default for ProofreadOptions {
    fn default() -> Self {
        Self {
            check_hygiene: true,
            check_punctuation_mix: true,
            check_style_mix: true,
            check_brackets: true,
            check_variants: true,
            check_redundant: true,
            check_ranuki: true,
        }
    }
}

/// One diagnostic finding inside a document block (paragraph, slide shape, or markdown block).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProofreadFinding {
    pub rule_id: &'static str,
    pub severity: CleanseSeverity,
    pub block_index: usize,
    pub start: usize,
    pub end: usize,
    pub matched: String,
    pub suggestion: Option<String>,
    pub message: String,
}

/// Summary report returned by [`proofread_blocks`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProofreadReport {
    pub findings: Vec<ProofreadFinding>,
    pub scanned_blocks: usize,
    pub truncated: bool,
}

fn byte_to_char_offset(s: &str, byte_idx: usize) -> usize {
    s[..byte_idx].chars().count()
}

fn find_all_occurrences<'a>(haystack: &'a str, needle: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if needle.is_empty() {
        return out;
    }
    let mut offset = 0;
    while let Some(pos) = haystack[offset..].find(needle) {
        let abs = offset + pos;
        let char_start = byte_to_char_offset(haystack, abs);
        let char_len = needle.chars().count();
        out.push((char_start, char_start + char_len));
        offset = abs + needle.len();
    }
    out
}

fn check_block_hygiene(block_index: usize, text: &str, findings: &mut Vec<ProofreadFinding>) {
    let opts = HygieneOptions {
        strip_invisible: true,
        trim_whitespace: false,
        collapse_spaces: false,
        normalize_nfc: true,
        ..Default::default()
    };
    let cleaned = cleanse_text(text, &opts);
    if cleaned != text {
        let len = text.chars().count();
        findings.push(ProofreadFinding {
            rule_id: "proofread.hygiene",
            severity: CleanseSeverity::Warning,
            block_index,
            start: 0,
            end: len,
            matched: text.to_string(),
            suggestion: Some(cleaned),
            message: "不可視文字・制御文字または NFD 結合文字が含まれています".to_string(),
        });
    }
}

fn check_block_brackets(block_index: usize, text: &str, findings: &mut Vec<ProofreadFinding>) {
    const PAIRS: [(char, char); 5] = [
        ('「', '」'),
        ('『', '』'),
        ('（', '）'),
        ('(', ')'),
        ('【', '】'),
    ];
    let mut stack: Vec<(char, usize)> = Vec::new();
    for (char_idx, c) in text.chars().enumerate() {
        if PAIRS.iter().any(|&(open, _)| open == c) {
            stack.push((c, char_idx));
        } else if let Some(&(expected_open, _)) = PAIRS.iter().find(|&&(_, close)| close == c) {
            match stack.pop() {
                Some((open, _)) if open == expected_open => {}
                Some((open, open_idx)) => {
                    findings.push(ProofreadFinding {
                        rule_id: "proofread.bracket_mismatch",
                        severity: CleanseSeverity::Warning,
                        block_index,
                        start: open_idx,
                        end: char_idx + 1,
                        matched: format!("{open}…{c}"),
                        suggestion: None,
                        message: format!("括弧の対応が一致しません（'{open}' に対して '{c}'）"),
                    });
                }
                None => {
                    findings.push(ProofreadFinding {
                        rule_id: "proofread.bracket_mismatch",
                        severity: CleanseSeverity::Warning,
                        block_index,
                        start: char_idx,
                        end: char_idx + 1,
                        matched: c.to_string(),
                        suggestion: None,
                        message: format!("対応する開き括弧がありません（'{c}'）"),
                    });
                }
            }
        }
    }
    for (open, open_idx) in stack {
        findings.push(ProofreadFinding {
            rule_id: "proofread.bracket_mismatch",
            severity: CleanseSeverity::Warning,
            block_index,
            start: open_idx,
            end: open_idx + 1,
            matched: open.to_string(),
            suggestion: None,
            message: format!("閉じ括弧がありません（'{open}'）"),
        });
    }
}

fn check_punctuation_consistency(blocks: &[&str], findings: &mut Vec<ProofreadFinding>) {
    let mut jp_count = 0usize; // 、。
    let mut full_latin_count = 0usize; // ，．
    for &b in blocks {
        for c in b.chars() {
            match c {
                '、' | '。' => jp_count += 1,
                '，' | '．' => full_latin_count += 1,
                _ => {}
            }
        }
    }
    if jp_count == 0 || full_latin_count == 0 {
        return;
    }
    let prefer_jp = jp_count >= full_latin_count;
    let targets: [(char, char); 2] = if prefer_jp {
        [('，', '、'), ('．', '。')]
    } else {
        [('、', '，'), ('。', '．')]
    };
    for (block_index, &text) in blocks.iter().enumerate() {
        for (char_idx, c) in text.chars().enumerate() {
            if let Some(&(_, replacement)) = targets.iter().find(|&&(from, _)| from == c) {
                findings.push(ProofreadFinding {
                    rule_id: "proofread.punctuation_mix",
                    severity: CleanseSeverity::Warning,
                    block_index,
                    start: char_idx,
                    end: char_idx + 1,
                    matched: c.to_string(),
                    suggestion: Some(replacement.to_string()),
                    message: format!("句読点が混在しています（'{c}' → '{replacement}' へ統一候補）"),
                });
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SentenceStyle {
    Keitai, // です・ます
    Joutai, // だ・である
}

fn detect_block_style(text: &str) -> Option<SentenceStyle> {
    let trimmed = text.trim_end_matches(|c: char| {
        c.is_whitespace() || matches!(c, '。' | '．' | '.' | '！' | '!' | '？' | '?')
    });
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.ends_with("です")
        || trimmed.ends_with("ます")
        || trimmed.ends_with("でした")
        || trimmed.ends_with("ました")
        || trimmed.ends_with("ません")
        || trimmed.ends_with("ましょう")
        || trimmed.ends_with("ございます")
    {
        Some(SentenceStyle::Keitai)
    } else if trimmed.ends_with("である")
        || trimmed.ends_with("であった")
        || trimmed.ends_with("ではない")
        || trimmed.ends_with("だった")
        || (trimmed.ends_with('だ') && !trimmed.ends_with("んだ"))
    {
        Some(SentenceStyle::Joutai)
    } else {
        None
    }
}

fn check_style_consistency(blocks: &[&str], findings: &mut Vec<ProofreadFinding>) {
    let mut keitai = Vec::new();
    let mut joutai = Vec::new();
    for (idx, &b) in blocks.iter().enumerate() {
        match detect_block_style(b) {
            Some(SentenceStyle::Keitai) => keitai.push(idx),
            Some(SentenceStyle::Joutai) => joutai.push(idx),
            None => {}
        }
    }
    if keitai.is_empty() || joutai.is_empty() {
        return;
    }
    let (minority, msg) = if keitai.len() >= joutai.len() {
        (joutai, "文体が混在しています（敬体「です・ます」中心の文書内の常体）")
    } else {
        (keitai, "文体が混在しています（常体「だ・である」中心の文書内の敬体）")
    };
    for block_index in minority {
        let text = blocks[block_index];
        let len = text.chars().count();
        findings.push(ProofreadFinding {
            rule_id: "proofread.style_mix",
            severity: CleanseSeverity::Info,
            block_index,
            start: 0,
            end: len,
            matched: text.to_string(),
            suggestion: None,
            message: msg.to_string(),
        });
    }
}

const VARIANT_GROUPS: &[&[&str]] = &[
    &["サーバー", "サーバ"],
    &["ユーザー", "ユーザ"],
    &["コンピューター", "コンピュータ"],
    &["ブラウザー", "ブラウザ"],
    &["フォルダー", "フォルダ"],
    &["プリンター", "プリンタ"],
    &["行う", "行なう"],
    &["行い", "行ない"],
    &["ください", "下さい"],
    &["できる", "出来る"],
    &["わかります", "分かります"],
    &["わかる", "分かる"],
    &["すべて", "全て"],
    &["さらに", "更に"],
    &["すでに", "既に"],
    &["および", "及び"],
    &["または", "又は"],
];

fn check_variant_consistency(blocks: &[&str], findings: &mut Vec<ProofreadFinding>) {
    for &group in VARIANT_GROUPS {
        let mut sorted_terms: Vec<&str> = group.to_vec();
        sorted_terms.sort_by_key(|t| std::cmp::Reverse(t.chars().count()));

        let mut counts: HashMap<&str, usize> = HashMap::new();
        let mut hits: Vec<(usize, usize, usize, &str)> = Vec::new();

        for (block_index, &text) in blocks.iter().enumerate() {
            let mut occupied: Vec<(usize, usize)> = Vec::new();
            for &term in &sorted_terms {
                for (start, end) in find_all_occurrences(text, term) {
                    if occupied.iter().any(|&(os, oe)| start < oe && end > os) {
                        continue;
                    }
                    occupied.push((start, end));
                    *counts.entry(term).or_insert(0) += 1;
                    hits.push((block_index, start, end, term));
                }
            }
        }
        if counts.len() < 2 {
            continue;
        }
        let Some((&preferred, _)) = counts
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
        else {
            continue;
        };
        for (block_index, start, end, term) in hits {
            if term != preferred {
                findings.push(ProofreadFinding {
                    rule_id: "proofread.variant_consistency",
                    severity: CleanseSeverity::Warning,
                    block_index,
                    start,
                    end,
                    matched: term.to_string(),
                    suggestion: Some(preferred.to_string()),
                    message: format!("表記ゆれがあります（「{term}」→「{preferred}」）"),
                });
            }
        }
    }
}

const REDUNDANT_RULES: &[(&str, &str, &str)] = &[
    ("まず最初に", "最初に", "重複表現（まず＋最初）の可能性があります"),
    ("一番最初", "最初", "重複表現（一番＋最初）の可能性があります"),
    ("一番最後", "最後", "重複表現（一番＋最後）の可能性があります"),
    ("後で後悔", "後悔", "重複表現（後＋後悔）の可能性があります"),
    ("頭痛が痛い", "頭が痛い", "重複表現（頭痛＋痛い）の可能性があります"),
    ("犯罪を犯す", "罪を犯す", "重複表現（犯罪＋犯す）の可能性があります"),
    ("過半数を超える", "過半数を占める", "重複表現（過半数＋超える）の可能性があります"),
    ("あらかじめ予約", "予約", "重複表現（あらかじめ＋予約）の可能性があります"),
    ("違和感を感じる", "違和感を覚える", "重複表現（違和感＋感じる）の可能性があります"),
];

fn check_redundant_expressions(block_index: usize, text: &str, findings: &mut Vec<ProofreadFinding>) {
    for &(pattern, suggestion, msg) in REDUNDANT_RULES {
        for (start, end) in find_all_occurrences(text, pattern) {
            findings.push(ProofreadFinding {
                rule_id: "proofread.redundant",
                severity: CleanseSeverity::Info,
                block_index,
                start,
                end,
                matched: pattern.to_string(),
                suggestion: Some(suggestion.to_string()),
                message: msg.to_string(),
            });
        }
    }
}

const RANUKI_RULES: &[(&str, &str)] = &[
    ("食べれる", "食べられる"),
    ("見れる", "見られる"),
    ("来れる", "来られる"),
    ("出れる", "出られる"),
    ("寝れる", "寝られる"),
    ("起きれる", "起きられる"),
    ("着れる", "着られる"),
    ("考えれる", "考えられる"),
    ("調べれる", "調べられる"),
    ("覚えれる", "覚えられる"),
    ("信じれる", "信じられる"),
];

fn check_ranuki_words(block_index: usize, text: &str, findings: &mut Vec<ProofreadFinding>) {
    for &(pattern, suggestion) in RANUKI_RULES {
        for (start, end) in find_all_occurrences(text, pattern) {
            findings.push(ProofreadFinding {
                rule_id: "proofread.ranuki",
                severity: CleanseSeverity::Warning,
                block_index,
                start,
                end,
                matched: pattern.to_string(),
                suggestion: Some(suggestion.to_string()),
                message: format!("ら抜き言葉の可能性があります（「{pattern}」→「{suggestion}」）"),
            });
        }
    }
}

/// Run offline rule-based proofreading across document blocks.
pub fn proofread_blocks(blocks: &[&str], opts: &ProofreadOptions) -> ProofreadReport {
    let mut report = ProofreadReport::default();
    let mut limited_blocks = Vec::new();
    let mut total_chars = 0usize;

    for &b in blocks {
        if limited_blocks.len() >= MAX_BLOCKS || total_chars >= MAX_TOTAL_CHARS {
            report.truncated = true;
            break;
        }
        total_chars += b.chars().count();
        limited_blocks.push(b);
    }
    report.scanned_blocks = limited_blocks.len();

    for (idx, &text) in limited_blocks.iter().enumerate() {
        if opts.check_hygiene {
            check_block_hygiene(idx, text, &mut report.findings);
        }
        if opts.check_brackets {
            check_block_brackets(idx, text, &mut report.findings);
        }
        if opts.check_redundant {
            check_redundant_expressions(idx, text, &mut report.findings);
        }
        if opts.check_ranuki {
            check_ranuki_words(idx, text, &mut report.findings);
        }
    }

    if opts.check_punctuation_mix {
        check_punctuation_consistency(&limited_blocks, &mut report.findings);
    }
    if opts.check_style_mix {
        check_style_consistency(&limited_blocks, &mut report.findings);
    }
    if opts.check_variants {
        check_variant_consistency(&limited_blocks, &mut report.findings);
    }

    report.findings.sort_by(|a, b| {
        a.block_index
            .cmp(&b.block_index)
            .then_with(|| a.start.cmp(&b.start))
            .then_with(|| a.rule_id.cmp(b.rule_id))
    });
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_punctuation_and_style_mixing() {
        let blocks = vec![
            "これはテストです。",
            "次の段落も敬体です。",
            "しかし，ここは混在している。",
            "最後の段落は常体である。",
        ];
        let report = proofread_blocks(&blocks, &ProofreadOptions::default());
        assert!(report.findings.iter().any(|f| f.rule_id == "proofread.punctuation_mix" && f.matched == "，"));
        assert!(report.findings.iter().any(|f| f.rule_id == "proofread.style_mix" && f.block_index == 3));
    }

    #[test]
    fn detects_variants_brackets_redundant_and_ranuki() {
        let blocks = vec![
            "サーバーを起動します。サーバの設定も確認します。サーバーは2台です。",
            "「括弧が閉じていません。",
            "まず最初に資料を見れるか確認してください。",
        ];
        let report = proofread_blocks(&blocks, &ProofreadOptions::default());
        assert!(report.findings.iter().any(|f| {
            f.rule_id == "proofread.variant_consistency"
                && f.matched == "サーバ"
                && f.suggestion.as_deref() == Some("サーバー")
        }));
        assert!(report.findings.iter().any(|f| f.rule_id == "proofread.bracket_mismatch"));
        assert!(report.findings.iter().any(|f| f.rule_id == "proofread.redundant" && f.matched == "まず最初に"));
        assert!(report.findings.iter().any(|f| f.rule_id == "proofread.ranuki" && f.matched == "見れる"));
    }

    #[test]
    fn does_not_flag_godan_potential_verbs_as_ranuki() {
        let blocks = vec!["この資料は誰でも書けるし読める。"];
        let report = proofread_blocks(&blocks, &ProofreadOptions::default());
        assert!(!report.findings.iter().any(|f| f.rule_id == "proofread.ranuki"));
    }
}
