// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! OSS documentation dialect compatibility (Docusaurus / MkDocs / VitePress / Zenn),
//! Keep a Changelog (`CHANGELOG.md`) release-note export, `<kbd>` keycap normalization,
//! and single-source training manual profiles (`instructor` vs `student`).

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct DialectNormalizeResult {
    pub markdown: String,
    pub containers_converted: usize,
    pub keycaps_converted: usize,
    pub training_blocks_processed: usize,
    pub profile: String,
}

fn convert_kbd_tags(line: &str) -> (String, usize) {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    let mut count = 0usize;
    while let Some(open) = rest.find("<kbd>") {
        out.push_str(&rest[..open]);
        let after = &rest[open + 5..];
        if let Some(close) = after.find("</kbd>") {
            let key = after[..close].trim();
            out.push_str(&format!("`[{key}]`"));
            count += 1;
            rest = &after[close + 6..];
        } else {
            out.push_str("<kbd>");
            rest = after;
        }
    }
    out.push_str(rest);
    (out, count)
}

/// Normalize Docusaurus/MkDocs/VitePress (`:::info`, `:::tip`, `:::warning`, `:::danger`, `:::caution`, `:::note`)
/// and Zenn (`:::message`, `:::message alert`) containers into GitHub Alerts, normalize `<kbd>` keycaps,
/// and apply training-manual profile filtering (`instructor` keeps `:::answer` / `:::instructor-only`,
/// while `student` masks `:::answer` as `[ 解答欄 ]` and strips `:::instructor-only`).
pub fn normalize_markdown_dialects(
    markdown: &str,
    profile: Option<&str>,
) -> DialectNormalizeResult {
    let prof = profile.unwrap_or("instructor").to_ascii_lowercase();
    let is_student = prof == "student" || prof == "learner";

    let mut out: Vec<String> = Vec::new();
    let mut containers_converted = 0usize;
    let mut keycaps_converted = 0usize;
    let mut training_blocks_processed = 0usize;

    let lines: Vec<&str> = markdown.lines().collect();
    let mut i = 0;
    let mut in_code_fence = false;

    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.starts_with("```") {
            in_code_fence = !in_code_fence;
            out.push(lines[i].to_owned());
            i += 1;
            continue;
        }
        if in_code_fence {
            out.push(lines[i].to_owned());
            i += 1;
            continue;
        }

        if let Some(after_colons) = trimmed.strip_prefix(":::") {
            let directive = after_colons.trim();
            let mut parts = directive.splitn(2, char::is_whitespace);
            let kw = parts.next().unwrap_or("").to_ascii_lowercase();
            let rest_title = parts.next().map(str::trim).filter(|s| !s.is_empty());

            // Training manual blocks: :::instructor-only, :::answer (exact token match)
            if kw == "instructor-only" || kw == "answer" {
                let is_answer = kw == "answer";
                let mut body = Vec::new();
                i += 1;
                while i < lines.len() && lines[i].trim() != ":::" {
                    body.push(lines[i]);
                    i += 1;
                }
                if i < lines.len() {
                    i += 1; // skip closing :::
                }
                training_blocks_processed += 1;
                if is_student {
                    if is_answer {
                        out.push("> [!NOTE]".to_owned());
                        out.push("> **[ 解答欄 ]**".to_owned());
                        out.push(String::new());
                    }
                    // instructor-only is omitted for students
                } else {
                    out.push(if is_answer {
                        "> [!TIP]".to_owned()
                    } else {
                        "> [!IMPORTANT]".to_owned()
                    });
                    let header = rest_title.unwrap_or(if is_answer { "解答" } else { "講師メモ" });
                    out.push(format!("> **{header}**"));
                    for bl in body {
                        let (converted, k) = convert_kbd_tags(bl);
                        keycaps_converted += k;
                        out.push(format!("> {converted}"));
                    }
                    out.push(String::new());
                }
                continue;
            }

            // Docusaurus / VitePress / Zenn alert containers (never match `:::notes` or MyST `:::{...}`)
            let (alert_tag, title) = if kw == "message"
                && rest_title.is_some_and(|t| t.eq_ignore_ascii_case("alert"))
            {
                (Some("CAUTION"), None)
            } else if kw == "danger" {
                (Some("CAUTION"), rest_title)
            } else if kw == "warning" || kw == "caution" {
                (Some("WARNING"), rest_title)
            } else if kw == "tip" {
                (Some("TIP"), rest_title)
            } else if kw == "info" || kw == "note" || kw == "message" {
                (Some("NOTE"), rest_title)
            } else {
                (None, None)
            };

            if let Some(tag) = alert_tag {
                let mut body = Vec::new();
                i += 1;
                while i < lines.len() && lines[i].trim() != ":::" {
                    body.push(lines[i]);
                    i += 1;
                }
                if i < lines.len() {
                    i += 1;
                }
                containers_converted += 1;
                out.push(format!("> [!{tag}]"));
                if let Some(ti) = title {
                    out.push(format!("> **{ti}**"));
                }
                for bl in body {
                    let (converted, k) = convert_kbd_tags(bl);
                    keycaps_converted += k;
                    out.push(format!("> {converted}"));
                }
                out.push(String::new());
                continue;
            }
        }

        let (converted, k) = convert_kbd_tags(lines[i]);
        keycaps_converted += k;
        out.push(converted);
        i += 1;
    }

    let rendered = if containers_converted == 0 && keycaps_converted == 0 && training_blocks_processed == 0 {
        markdown.to_owned()
    } else if markdown.ends_with('\n') {
        out.join("\n") + "\n"
    } else {
        out.join("\n")
    };

    DialectNormalizeResult {
        markdown: rendered,
        containers_converted,
        keycaps_converted,
        training_blocks_processed,
        profile: if is_student {
            "student".to_owned()
        } else {
            "instructor".to_owned()
        },
    }
}

// ---------------------------------------------------------------------------
// Keep a Changelog (CHANGELOG.md) -> Customer Release Notes DOCX + XLSX
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct ChangelogEntry {
    pub version: String,
    pub date: String,
    pub category: String,
    pub item: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChangelogSummary {
    pub versions: usize,
    pub entries: Vec<ChangelogEntry>,
    pub release_notes_markdown: String,
}

/// Parse a Keep a Changelog (`CHANGELOG.md`) document into structured entries.
pub fn parse_keep_a_changelog(markdown: &str) -> ChangelogSummary {
    let mut entries = Vec::new();
    let mut versions_seen = std::collections::BTreeSet::new();
    let mut cur_version = String::new();
    let mut cur_date = String::new();
    let mut cur_category = String::from("Changed");

    for line in markdown.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("## ") {
            let clean = rest.trim();
            let (ver, dt) = if let Some((v, d)) = clean.split_once(" - ") {
                (v.trim().trim_matches(['[', ']']), d.trim())
            } else {
                (clean.trim_matches(['[', ']']), "")
            };
            cur_version = ver.to_owned();
            cur_date = dt.to_owned();
            if !cur_version.is_empty() {
                versions_seen.insert(cur_version.clone());
            }
            cur_category = "Changed".to_owned();
        } else if let Some(rest) = t.strip_prefix("### ") {
            cur_category = rest.trim().to_owned();
        } else if (t.starts_with("- ") || t.starts_with("* ")) && !cur_version.is_empty() {
            let item = t[2..].trim().to_owned();
            if !item.is_empty() {
                entries.push(ChangelogEntry {
                    version: cur_version.clone(),
                    date: cur_date.clone(),
                    category: cur_category.clone(),
                    item,
                });
            }
        }
    }

    let mut md = String::from("# Release Notes\n\n| Version | Date | Category | Change |\n| --- | --- | --- | --- |\n");
    for e in &entries {
        md.push_str(&format!(
            "| `{}` | {} | **{}** | {} |\n",
            e.version,
            if e.date.is_empty() { "—" } else { &e.date },
            e.category,
            e.item.replace('|', "\\|")
        ));
    }

    ChangelogSummary {
        versions: versions_seen.len(),
        entries,
        release_notes_markdown: md,
    }
}

/// Export a Keep a Changelog (`CHANGELOG.md`) as a customer-ready release-notes DOCX.
pub fn export_changelog_docx(
    markdown: &str,
    title: &str,
) -> Result<(Vec<u8>, ChangelogSummary), crate::Error> {
    let mut summary = parse_keep_a_changelog(markdown);
    summary.release_notes_markdown = summary
        .release_notes_markdown
        .replacen("# Release Notes", &format!("# {title}"), 1);
    let opened = super::open_markdown(summary.release_notes_markdown.as_bytes().to_vec())?;
    let docx = opened
        .source
        .save(&opened.presentation, crate::SaveOptions::default())?;
    Ok((docx, summary))
}
