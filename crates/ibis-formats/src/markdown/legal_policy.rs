// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Legal, corporate policy, and terms-of-service Markdown workflows:
//! - Two-column side-by-side "現行｜改定案" (Shinkyu Taishouhyou) DOCX export
//! - Clause numbering & cross-reference linter (`第N条` / `Article N`)
//! - Unresolved template placeholder (`{{var}}`) detection.

use std::collections::BTreeSet;

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct PolicyLintIssue {
    pub severity: &'static str,
    pub kind: &'static str,
    pub line: usize,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PolicyLintReport {
    pub clauses_defined: Vec<usize>,
    pub unresolved_clause_refs: Vec<usize>,
    pub unresolved_placeholders: Vec<String>,
    pub issues: Vec<PolicyLintIssue>,
}

fn extract_japanese_clause_number(s: &str) -> Option<usize> {
    let rest = s.strip_prefix('第')?;
    let digits: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || ('０'..='９').contains(c))
        .map(|c| {
            if ('０'..='９').contains(&c) {
                char::from_u32((c as u32) - ('０' as u32) + ('0' as u32)).unwrap_or(c)
            } else {
                c
            }
        })
        .collect();
    if digits.is_empty() {
        return None;
    }
    let after = &rest[rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || ('０'..='９').contains(c))
        .map(char::len_utf8)
        .sum::<usize>()..];
    if after.starts_with('条') {
        digits.parse::<usize>().ok()
    } else {
        None
    }
}

fn extract_english_article_number(s: &str) -> Option<usize> {
    let rest = s
        .strip_prefix("Article ")
        .or_else(|| s.strip_prefix("ARTICLE "))?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<usize>().ok()
    }
}

/// Lint a policy/contract Markdown document for:
/// - Clause numbering gaps and duplicates (`第N条` / `Article N`)
/// - Dangling clause cross-references in body text
/// - Unresolved `{{placeholder}}` template variables.
pub fn lint_policy_clauses(markdown: &str) -> PolicyLintReport {
    let mut defined_order: Vec<(usize, usize)> = Vec::new(); // (clause_no, line)
    let mut defined_set: BTreeSet<usize> = BTreeSet::new();
    let mut referenced: Vec<(usize, usize)> = Vec::new(); // (clause_no, line)
    let mut placeholders: BTreeSet<String> = BTreeSet::new();
    let mut issues: Vec<PolicyLintIssue> = Vec::new();

    let mut in_fence = false;
    for (idx, line) in markdown.lines().enumerate() {
        let line_no = idx + 1;
        let t = line.trim();
        if t.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }

        // Detect {{placeholder}}
        let mut p_rest = t;
        while let Some(open) = p_rest.find("{{") {
            let after = &p_rest[open + 2..];
            if let Some(close) = after.find("}}") {
                let var = after[..close].trim();
                if !var.is_empty() {
                    placeholders.insert(var.to_owned());
                }
                p_rest = &after[close + 2..];
            } else {
                break;
            }
        }

        // Heading definition: "## 第1条（目的）" or "## Article 1: Purpose"
        let heading_body = t.trim_start_matches('#').trim();
        if t.starts_with('#') {
            if let Some(n) = extract_japanese_clause_number(heading_body)
                .or_else(|| extract_english_article_number(heading_body))
            {
                if !defined_set.insert(n) {
                    issues.push(PolicyLintIssue {
                        severity: "error",
                        kind: "duplicate_clause",
                        line: line_no,
                        message: format!("Clause/Article {n} is defined more than once."),
                    });
                }
                defined_order.push((n, line_no));
                continue;
            }
        }

        // Body references to 第N条 or Article N
        for (byte_idx, _) in t.match_indices('第') {
            if let Some(n) = extract_japanese_clause_number(&t[byte_idx..]) {
                referenced.push((n, line_no));
            }
        }
        for (byte_idx, _) in t.match_indices("Article ") {
            if let Some(n) = extract_english_article_number(&t[byte_idx..]) {
                referenced.push((n, line_no));
            }
        }
    }

    // Check sequential numbering gaps (1, 2, 3, ...)
    for win in defined_order.windows(2) {
        let (prev, _) = win[0];
        let (curr, line_no) = win[1];
        if curr != prev + 1 && curr > prev {
            issues.push(PolicyLintIssue {
                severity: "warning",
                kind: "clause_numbering_gap",
                line: line_no,
                message: format!(
                    "Clause numbering jumped from {prev} to {curr} (expected {}).",
                    prev + 1
                ),
            });
        }
    }

    let mut unresolved_refs_set = BTreeSet::new();
    for (n, line_no) in referenced {
        if !defined_set.contains(&n) {
            unresolved_refs_set.insert(n);
            issues.push(PolicyLintIssue {
                severity: "error",
                kind: "unresolved_clause_ref",
                line: line_no,
                message: format!("Referenced Clause/Article {n} is not defined in this document."),
            });
        }
    }

    for var in &placeholders {
        issues.push(PolicyLintIssue {
            severity: "warning",
            kind: "unresolved_placeholder",
            line: 1,
            message: format!("Unresolved template placeholder `{{{{{var}}}}}` remains."),
        });
    }

    PolicyLintReport {
        clauses_defined: defined_order.into_iter().map(|(n, _)| n).collect(),
        unresolved_clause_refs: unresolved_refs_set.into_iter().collect(),
        unresolved_placeholders: placeholders.into_iter().collect(),
        issues,
    }
}

#[derive(Debug, Clone)]
struct ClauseSection {
    heading: String,
    body: String,
}

fn split_policy_sections(markdown: &str) -> Vec<ClauseSection> {
    let mut sections = Vec::new();
    let mut cur_heading = String::new();
    let mut cur_body = Vec::new();

    for line in markdown.lines() {
        let t = line.trim();
        if t.starts_with("## ") || t.starts_with("### ") || t.starts_with("# ") {
            if !cur_heading.is_empty() || !cur_body.is_empty() {
                sections.push(ClauseSection {
                    heading: cur_heading.clone(),
                    body: cur_body.join("\n").trim().to_owned(),
                });
                cur_body.clear();
            }
            cur_heading = t.trim_start_matches('#').trim().to_owned();
        } else if !t.is_empty() || !cur_body.is_empty() {
            cur_body.push(line.to_owned());
        }
    }
    if !cur_heading.is_empty() || !cur_body.is_empty() {
        sections.push(ClauseSection {
            heading: cur_heading,
            body: cur_body.join("\n").trim().to_owned(),
        });
    }
    sections
}

fn highlight_inline_diff(before: &str, after: &str) -> (String, String) {
    if before == after {
        return (before.to_owned(), after.to_owned());
    }
    if before.is_empty() {
        return ("（新設）".to_owned(), format!("**{}**", after.replace('\n', " ")));
    }
    if after.is_empty() {
        return (format!("~~{}~~", before.replace('\n', " ")), "（削る）".to_owned());
    }
    // Simple word/token-aware prefix/suffix diff for crisp Japanese/English visual emphasis
    let b_chars: Vec<char> = before.chars().collect();
    let a_chars: Vec<char> = after.chars().collect();
    let mut prefix = 0;
    while prefix < b_chars.len() && prefix < a_chars.len() && b_chars[prefix] == a_chars[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix + prefix < b_chars.len()
        && suffix + prefix < a_chars.len()
        && b_chars[b_chars.len() - 1 - suffix] == a_chars[a_chars.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let b_pre: String = b_chars[..prefix].iter().collect();
    let b_mid: String = b_chars[prefix..b_chars.len() - suffix].iter().collect();
    let b_suf: String = b_chars[b_chars.len() - suffix..].iter().collect();

    let a_pre: String = a_chars[..prefix].iter().collect();
    let a_mid: String = a_chars[prefix..a_chars.len() - suffix].iter().collect();
    let a_suf: String = a_chars[a_chars.len() - suffix..].iter().collect();

    let left = if b_mid.is_empty() {
        format!("{b_pre}{b_suf}")
    } else {
        format!("{b_pre}~~{b_mid}~~{b_suf}")
    };
    let right = if a_mid.is_empty() {
        format!("{a_pre}{a_suf}")
    } else {
        format!("{a_pre}**++{a_mid}++**{a_suf}")
    };
    (left.replace('\n', " "), right.replace('\n', " "))
}

#[derive(Debug, Clone, Serialize)]
pub struct ShinkyuExportSummary {
    pub changed_sections: usize,
    pub unchanged_sections: usize,
    pub shinkyu_markdown: String,
}

/// Generate a Japanese two-column "新旧対照表" (現行｜改定案) Markdown & native DOCX
/// comparing two revisions of a policy, contract, or regulation Markdown document.
pub fn export_markdown_shinkyu_docx(
    before_md: &str,
    after_md: &str,
    title: &str,
) -> Result<(Vec<u8>, ShinkyuExportSummary), crate::Error> {
    let before_secs = split_policy_sections(before_md);
    let after_secs = split_policy_sections(after_md);

    let mut md = format!("# {title}\n\n（下線・太字は改定箇所、取消線は削除箇所を示す）\n\n");
    md.push_str("| 現行 | 改定案 |\n| --- | --- |\n");

    let mut changed = 0usize;
    let mut unchanged = 0usize;
    let max_len = before_secs.len().max(after_secs.len());

    for idx in 0..max_len {
        let b = before_secs.get(idx);
        let a = after_secs.get(idx);
        let b_full = b
            .map(|s| {
                if s.heading.is_empty() {
                    s.body.clone()
                } else {
                    format!("**{}** {}", s.heading, s.body)
                }
            })
            .unwrap_or_default();
        let a_full = a
            .map(|s| {
                if s.heading.is_empty() {
                    s.body.clone()
                } else {
                    format!("**{}** {}", s.heading, s.body)
                }
            })
            .unwrap_or_default();

        if b_full == a_full {
            unchanged += 1;
            continue;
        }
        changed += 1;
        let (left, right) = highlight_inline_diff(&b_full, &a_full);
        md.push_str(&format!(
            "| {} | {} |\n",
            left.replace('|', "\\|"),
            right.replace('|', "\\|")
        ));
    }

    if changed == 0 {
        md.push_str("| （変更なし） | （変更なし） |\n");
    }

    let opened = super::open_markdown(md.as_bytes().to_vec())?;
    let docx_bytes = opened
        .source
        .save(&opened.presentation, crate::SaveOptions::default())?;

    Ok((
        docx_bytes,
        ShinkyuExportSummary {
            changed_sections: changed,
            unchanged_sections: unchanged,
            shinkyu_markdown: md,
        },
    ))
}
