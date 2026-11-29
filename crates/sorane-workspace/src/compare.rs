// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Embedded comparison (新旧比較 / Shinkyu & Text Diff) model and helpers for `SoraneWorkspace`.

use std::path::{Path, PathBuf};

use ibis_lawtext::{
    AmendmentIr, DiffOp, LawDoc, ShinkyuOptions, diff_laws, generate_shinkyu_markdown_with_options,
    parse_law_input, to_lawtext,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompareBaseline {
    GitHead { repo_root: PathBuf, rel_path: String },
    VaultFile { path: PathBuf, rel_path: String },
    LocalFile { path: PathBuf },
    Memory { label: String, text: String },
}

impl CompareBaseline {
    pub fn display_label(&self) -> String {
        match self {
            Self::GitHead { rel_path, .. } => format!("HEAD:{rel_path}"),
            Self::VaultFile { rel_path, .. } => rel_path.clone(),
            Self::LocalFile { path } => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            Self::Memory { label, .. } => label.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CompareViewKind {
    #[default]
    Shinkyu,
    OldOnly,
    NewOnly,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextDiffLine {
    Context(String),
    Delete(String),
    Insert(String),
}

#[derive(Clone, Debug)]
pub enum CompareContent {
    Law {
        old_doc: LawDoc,
        new_doc: LawDoc,
        ir: AmendmentIr,
        shinkyu_markdown: String,
        old_lawtext: String,
        new_lawtext: String,
    },
    Text {
        added_lines: usize,
        deleted_lines: usize,
        lines: Vec<TextDiffLine>,
        unified_diff_markdown: String,
    },
}

#[derive(Clone, Debug)]
pub struct CompareResult {
    pub old_label: String,
    pub new_label: String,
    pub content: CompareContent,
}

#[derive(Clone, Debug)]
pub struct CompareState {
    pub baseline: Option<CompareBaseline>,
    pub swapped: bool,
    pub new_on_left: bool,
    pub omit_unchanged_items: bool,
    pub view_kind: CompareViewKind,
    pub result: Option<CompareResult>,
    pub error: Option<String>,
}

impl Default for CompareState {
    fn default() -> Self {
        Self {
            baseline: None,
            swapped: false,
            new_on_left: true,
            omit_unchanged_items: true,
            view_kind: CompareViewKind::Shinkyu,
            result: None,
            error: None,
        }
    }
}

impl CompareState {
    pub fn shinkyu_options(&self) -> ShinkyuOptions {
        ShinkyuOptions {
            new_on_left: self.new_on_left,
            include_suppl: true,
            omit_unchanged_items: self.omit_unchanged_items,
        }
    }
}

pub fn compute_comparison(
    old_label: &str,
    old_text: &str,
    new_label: &str,
    new_text: &str,
    opts: &ShinkyuOptions,
) -> Result<CompareResult, String> {
    if let (Ok(old_doc), Ok(new_doc)) = (parse_law_input(old_text), parse_law_input(new_text)) {
        if !old_doc.law_num.is_empty()
            && !new_doc.law_num.is_empty()
            && old_doc.law_num != new_doc.law_num
        {
            return Err(format!(
                "異なる法令番号は比較できません: {} / {}",
                old_doc.law_num, new_doc.law_num
            ));
        }
        let ir = diff_laws(&old_doc, &new_doc);
        let shinkyu_markdown = generate_shinkyu_markdown_with_options(&old_doc, &new_doc, opts);
        let old_lawtext = to_lawtext(&old_doc);
        let new_lawtext = to_lawtext(&new_doc);
        return Ok(CompareResult {
            old_label: old_label.to_string(),
            new_label: new_label.to_string(),
            content: CompareContent::Law {
                old_doc,
                new_doc,
                ir,
                shinkyu_markdown,
                old_lawtext,
                new_lawtext,
            },
        });
    }

    let lines = diff_text_lines(old_text, new_text);
    let added_lines = lines
        .iter()
        .filter(|l| matches!(l, TextDiffLine::Insert(_)))
        .count();
    let deleted_lines = lines
        .iter()
        .filter(|l| matches!(l, TextDiffLine::Delete(_)))
        .count();

    let mut diff_body = String::new();
    diff_body.push_str(&format!("--- {old_label}\n+++ {new_label}\n"));
    for line in &lines {
        match line {
            TextDiffLine::Context(s) => {
                diff_body.push(' ');
                diff_body.push_str(s);
                diff_body.push('\n');
            }
            TextDiffLine::Delete(s) => {
                diff_body.push('-');
                diff_body.push_str(s);
                diff_body.push('\n');
            }
            TextDiffLine::Insert(s) => {
                diff_body.push('+');
                diff_body.push_str(s);
                diff_body.push('\n');
            }
        }
    }
    let unified_diff_markdown = format!(
        "# 差分比較\n\n- 旧: `{old_label}`\n- 新: `{new_label}`\n- 追加: +{added_lines} 行 / 削除: -{deleted_lines} 行\n\n```diff\n{diff_body}```\n"
    );

    Ok(CompareResult {
        old_label: old_label.to_string(),
        new_label: new_label.to_string(),
        content: CompareContent::Text {
            added_lines,
            deleted_lines,
            lines,
            unified_diff_markdown,
        },
    })
}

/// Format a slice of `DiffOp` into readable plain text for a single side (`is_new = false` -> old, `true` -> new).
pub fn format_diff_ops_for_side(ops: &[DiffOp], is_new: bool) -> String {
    let mut out = String::new();
    for op in ops {
        match op {
            DiffOp::Equal(s) => out.push_str(s),
            DiffOp::Delete(s) if !is_new => {
                out.push_str("[-");
                out.push_str(s);
                out.push_str("-]");
            }
            DiffOp::Insert(s) if is_new => {
                out.push_str("[+");
                out.push_str(s);
                out.push_str("+]");
            }
            _ => {}
        }
    }
    out
}

/// Compute a simple line-level LCS diff bounded for UI responsiveness.
pub fn diff_text_lines(old_text: &str, new_text: &str) -> Vec<TextDiffLine> {
    const MAX_LINES: usize = 600;
    let old_lines: Vec<&str> = old_text.lines().take(MAX_LINES).collect();
    let new_lines: Vec<&str> = new_text.lines().take(MAX_LINES).collect();
    let m = old_lines.len();
    let n = new_lines.len();

    let mut dp = vec![vec![0usize; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i][j] = if old_lines[i] == new_lines[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }

    let mut result = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < m && j < n {
        if old_lines[i] == new_lines[j] {
            result.push(TextDiffLine::Context(old_lines[i].to_string()));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            result.push(TextDiffLine::Delete(old_lines[i].to_string()));
            i += 1;
        } else {
            result.push(TextDiffLine::Insert(new_lines[j].to_string()));
            j += 1;
        }
    }
    while i < m {
        result.push(TextDiffLine::Delete(old_lines[i].to_string()));
        i += 1;
    }
    while j < n {
        result.push(TextDiffLine::Insert(new_lines[j].to_string()));
        j += 1;
    }
    result
}

#[cfg(not(target_family = "wasm"))]
pub fn read_git_head_text(repo_root: &Path, rel_path: &str) -> Result<String, String> {
    let spec = format!("HEAD:{}", rel_path.replace('\\', "/"));
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .arg("show")
        .arg(&spec)
        .output()
        .map_err(|e| format!("git show の実行に失敗しました: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("HEAD に '{rel_path}' が見つかりません: {}", stderr.trim()));
    }
    String::from_utf8(output.stdout)
        .map_err(|_| format!("'{rel_path}' の HEAD 版は UTF-8 テキストではありません"))
}

#[cfg(target_family = "wasm")]
pub fn read_git_head_text(_repo_root: &Path, _rel_path: &str) -> Result<String, String> {
    Err("Web 版ではローカル Git HEAD の読み取りに対応していません".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_comparison_detects_lawtext_and_builds_shinkyu() {
        let old = "\
架空規則（令和六年規則第一号）

第一条 この規則は、旧規定を定める。
";
        let new = "\
架空規則（令和六年規則第一号）

第一条 この規則は、新規定を定める。
";
        let res = compute_comparison("old.lawtext", old, "new.lawtext", new, &ShinkyuOptions::default())
            .expect("law comparison should succeed");
        match res.content {
            CompareContent::Law { ir, shinkyu_markdown, .. } => {
                assert_eq!(ir.article_changes.len(), 1);
                assert!(shinkyu_markdown.contains("新規定"));
                assert!(shinkyu_markdown.contains("旧規定"));
            }
            CompareContent::Text { .. } => panic!("expected Law comparison"),
        }
    }

    #[test]
    fn compute_comparison_falls_back_to_text_diff_for_markdown() {
        let old = "# タイトル\n\n元の行\n共通行\n";
        let new = "# タイトル\n\n新しい行\n共通行\n追記行\n";
        let res = compute_comparison("a.md", old, "b.md", new, &ShinkyuOptions::default())
            .expect("text comparison should succeed");
        match res.content {
            CompareContent::Text {
                added_lines,
                deleted_lines,
                unified_diff_markdown,
                ..
            } => {
                assert_eq!(deleted_lines, 1);
                assert_eq!(added_lines, 2);
                assert!(unified_diff_markdown.contains("```diff"));
            }
            CompareContent::Law { .. } => panic!("expected Text comparison"),
        }
    }
}
