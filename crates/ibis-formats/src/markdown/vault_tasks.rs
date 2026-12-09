// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Vault-wide meeting minutes & project task aggregation (Obsidian Tasks / Notion style).
//!
//! Scans Markdown files for task items (`- [ ] ...` / `- [x] ...`), parses assignees (`@name`),
//! due dates (`2026-12-20`, `📅 2026-12-20`, `due:2026-12-20`), priority/tags (`#high`, `#security`),
//! flags overdue items, and exports an Excel (`.xlsx`) action-item tracker.

use std::collections::BTreeMap;

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct VaultTaskItem {
    pub file: String,
    pub line: usize,
    pub completed: bool,
    pub text: String,
    pub assignee: Option<String>,
    pub due_date: Option<String>,
    pub tags: Vec<String>,
    pub overdue: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct VaultTasksReport {
    pub file_count: usize,
    pub total_tasks: usize,
    pub open_tasks: usize,
    pub completed_tasks: usize,
    pub overdue_tasks: usize,
    pub tasks_by_assignee: BTreeMap<String, usize>,
    pub tasks: Vec<VaultTaskItem>,
}

fn is_iso_date(tok: &str) -> bool {
    let b = tok.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

fn parse_task_line(
    file: &str,
    line_no: usize,
    line: &str,
    today_iso: &str,
) -> Option<VaultTaskItem> {
    let trimmed = line.trim_start();
    let (completed, rest) = if let Some(r) = trimmed
        .strip_prefix("- [ ] ")
        .or_else(|| trimmed.strip_prefix("* [ ] "))
    {
        (false, r)
    } else if let Some(r) = trimmed
        .strip_prefix("- [x] ")
        .or_else(|| trimmed.strip_prefix("- [X] "))
        .or_else(|| trimmed.strip_prefix("* [x] "))
        .or_else(|| trimmed.strip_prefix("* [X] "))
    {
        (true, r)
    } else {
        return None;
    };

    let mut assignee: Option<String> = None;
    let mut due_date: Option<String> = None;
    let mut tags: Vec<String> = Vec::new();
    let mut text_parts: Vec<&str> = Vec::new();

    for tok in rest.split_whitespace() {
        let clean = tok.trim_matches(|c: char| matches!(c, ',' | '.' | ';' | '(' | ')' | '（' | '）'));
        if let Some(name) = clean.strip_prefix('@') {
            if !name.is_empty() && assignee.is_none() {
                assignee = Some(name.to_owned());
                continue;
            }
        }
        if let Some(d) = clean.strip_prefix("due:") {
            if is_iso_date(d) {
                due_date = Some(d.to_owned());
                continue;
            }
        }
        if clean == "📅" {
            continue;
        }
        if is_iso_date(clean) && due_date.is_none() {
            due_date = Some(clean.to_owned());
            continue;
        }
        if let Some(tag) = clean.strip_prefix('#') {
            if !tag.is_empty() {
                tags.push(tag.to_owned());
                continue;
            }
        }
        text_parts.push(tok);
    }

    let overdue = !completed
        && due_date
            .as_deref()
            .is_some_and(|d| !today_iso.is_empty() && d < today_iso);

    Some(VaultTaskItem {
        file: file.to_owned(),
        line: line_no,
        completed,
        text: text_parts.join(" "),
        assignee,
        due_date,
        tags,
        overdue,
    })
}

/// Scan all Markdown files in a Vault and aggregate action items (`- [ ]` / `- [x]`).
pub fn collect_vault_tasks(
    files: &BTreeMap<String, String>,
    today_iso: &str,
) -> VaultTasksReport {
    let mut tasks = Vec::new();
    let mut tasks_by_assignee: BTreeMap<String, usize> = BTreeMap::new();
    let mut open_tasks = 0usize;
    let mut completed_tasks = 0usize;
    let mut overdue_tasks = 0usize;

    for (file, content) in files {
        let mut in_fence = false;
        for (idx, line) in content.lines().enumerate() {
            let t = line.trim();
            if t.starts_with("```") {
                in_fence = !in_fence;
                continue;
            }
            if in_fence {
                continue;
            }
            if let Some(item) = parse_task_line(file, idx + 1, line, today_iso) {
                if item.completed {
                    completed_tasks += 1;
                } else {
                    open_tasks += 1;
                }
                if item.overdue {
                    overdue_tasks += 1;
                }
                let who = item
                    .assignee
                    .clone()
                    .unwrap_or_else(|| "(unassigned)".to_owned());
                *tasks_by_assignee.entry(who).or_insert(0) += 1;
                tasks.push(item);
            }
        }
    }

    VaultTasksReport {
        file_count: files.len(),
        total_tasks: tasks.len(),
        open_tasks,
        completed_tasks,
        overdue_tasks,
        tasks_by_assignee,
        tasks,
    }
}

fn md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

/// Export aggregated Vault tasks into a structured Excel (`.xlsx`) action-item tracker.
pub fn export_vault_tasks_xlsx(report: &VaultTasksReport) -> Result<Vec<u8>, crate::Error> {
    let mut wb_md = String::from(
        "---\ntype: workbook\n---\n\n# アクションアイテム一覧\n\n\
         | 状態 | 期限超過 | 担当者 | 期日 | タスク内容 | タグ | 出典ファイル | 行 |\n\
         | --- | --- | --- | --- | --- | --- | --- | --- |\n",
    );
    for t in &report.tasks {
        let status = if t.completed { "完了" } else { "未完了" };
        let overdue = if t.overdue { "期限超過" } else { "" };
        let assignee = t.assignee.as_deref().unwrap_or("");
        let due = t.due_date.as_deref().unwrap_or("");
        let tags = t.tags.join(", ");
        wb_md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} |\n",
            status,
            overdue,
            md_cell(assignee),
            md_cell(due),
            md_cell(&t.text),
            md_cell(&tags),
            md_cell(&t.file),
            t.line
        ));
    }
    let opened = super::open_markdown_workbook(wb_md.into_bytes())?;
    opened
        .source
        .save(&opened.presentation, crate::SaveOptions::default())
}
