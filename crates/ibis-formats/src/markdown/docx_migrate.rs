// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Reverse migration from existing Word (`.docx`) documents into structured
//! soraneDocs Markdown (`rev-history`, `raci`, `slo`, `terms`, CriticMarkup,
//! promoted numbered/clause headings, and externalized image assets).

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackChangesMode {
    CriticMarkup,
    Accept,
    Reject,
}

impl TrackChangesMode {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "accept" => Self::Accept,
            "reject" => Self::Reject,
            _ => Self::CriticMarkup,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DocxMigrationOptions {
    pub track_changes: TrackChangesMode,
    pub promote_numbered_headings: bool,
    pub upgrade_structured_tables: bool,
    pub merge_critic_substitutions: bool,
    pub extract_images_subdir: Option<String>,
}

impl Default for DocxMigrationOptions {
    fn default() -> Self {
        Self {
            track_changes: TrackChangesMode::CriticMarkup,
            promote_numbered_headings: true,
            upgrade_structured_tables: true,
            merge_critic_substitutions: true,
            extract_images_subdir: Some("assets".to_owned()),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ExtractedAsset {
    pub filename: String,
    pub relative_path: String,
    pub mime: String,
    pub byte_len: usize,
    #[serde(skip_serializing)]
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocxMigrationResult {
    pub markdown: String,
    pub assets: Vec<ExtractedAsset>,
    pub headings_promoted: usize,
    pub tables_upgraded: Vec<String>,
    pub critic_substitutions_merged: usize,
    pub tracked_changes_found: usize,
    pub comments_found: usize,
    pub math_expressions_found: usize,
    pub images_extracted: usize,
    pub spec_diagnostics_count: usize,
    pub policy_issues_count: usize,
}

fn count_math_expressions(markdown: &str) -> usize {
    let mut count = 0usize;
    let mut in_fence = false;
    for line in markdown.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        // Display math `$$...$$` or inline `$...$`
        let mut s = t;
        while let Some(pos) = s.find("$$") {
            let after = &s[pos + 2..];
            if let Some(end) = after.find("$$") {
                count += 1;
                s = &after[end + 2..];
            } else {
                count += 1;
                break;
            }
        }
        let no_disp = t.replace("$$", "");
        let dollar_count = no_disp.bytes().filter(|&b| b == b'$').count();
        count += dollar_count / 2;
    }
    count
}

fn process_track_changes(
    text: &str,
    mode: TrackChangesMode,
    merge_subst: bool,
) -> (String, usize) {
    let mut s = text.to_owned();
    let mut merged = 0usize;

    if mode == TrackChangesMode::CriticMarkup && merge_subst {
        // Merge adjacent `{--old--}{++new++}` into `{~~old~>new~~}`
        let mut out = String::with_capacity(s.len());
        let mut rest = s.as_str();
        while let Some(del_start) = rest.find("{--") {
            out.push_str(&rest[..del_start]);
            let after_del_open = &rest[del_start + 3..];
            if let Some(del_end) = after_del_open.find("--}") {
                let old_txt = &after_del_open[..del_end];
                let after_del = &after_del_open[del_end + 3..];
                if let Some(after_ins_open) = after_del.strip_prefix("{++") {
                    if let Some(ins_end) = after_ins_open.find("++}") {
                        let new_txt = &after_ins_open[..ins_end];
                        out.push_str(&format!("{{~~{old_txt}~>{new_txt}~~}}"));
                        merged += 1;
                        rest = &after_ins_open[ins_end + 3..];
                        continue;
                    }
                }
                out.push_str("{--");
                out.push_str(old_txt);
                out.push_str("--}");
                rest = after_del;
            } else {
                out.push_str("{--");
                rest = after_del_open;
            }
        }
        out.push_str(rest);
        return (out, merged);
    }

    if mode == TrackChangesMode::CriticMarkup {
        return (s, 0);
    }

    // First handle `{~~old~>new~~}`
    let mut buf = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(pos) = rest.find("{~~") {
        buf.push_str(&rest[..pos]);
        let after = &rest[pos + 3..];
        if let Some(end) = after.find("~~}") {
            let inner = &after[..end];
            if let Some((old_t, new_t)) = inner.split_once("~>") {
                buf.push_str(if mode == TrackChangesMode::Accept { new_t } else { old_t });
            } else {
                buf.push_str(inner);
            }
            rest = &after[end + 3..];
        } else {
            buf.push_str("{~~");
            rest = after;
        }
    }
    buf.push_str(rest);
    s = buf;

    // Handle `{++text++}`
    let mut buf2 = String::with_capacity(s.len());
    let mut rest2 = s.as_str();
    while let Some(pos) = rest2.find("{++") {
        buf2.push_str(&rest2[..pos]);
        let after = &rest2[pos + 3..];
        if let Some(end) = after.find("++}") {
            if mode == TrackChangesMode::Accept {
                buf2.push_str(&after[..end]);
            }
            rest2 = &after[end + 3..];
        } else {
            buf2.push_str("{++");
            rest2 = after;
        }
    }
    buf2.push_str(rest2);
    s = buf2;

    // Handle `{--text--}`
    let mut buf3 = String::with_capacity(s.len());
    let mut rest3 = s.as_str();
    while let Some(pos) = rest3.find("{--") {
        buf3.push_str(&rest3[..pos]);
        let after = &rest3[pos + 3..];
        if let Some(end) = after.find("--}") {
            if mode == TrackChangesMode::Reject {
                buf3.push_str(&after[..end]);
            }
            rest3 = &after[end + 3..];
        } else {
            buf3.push_str("{--");
            rest3 = after;
        }
    }
    buf3.push_str(rest3);
    (buf3, 0)
}

fn try_promote_bold_heading(line: &str) -> Option<String> {
    let t = line.trim();
    if t.starts_with('#') || !t.starts_with("**") || !t.ends_with("**") || t.len() <= 4 {
        return None;
    }
    let inner = t[2..t.len() - 2].trim();
    if inner.contains("**") || inner.is_empty() || inner.chars().count() > 80 {
        return None;
    }
    if inner.ends_with('。') || inner.ends_with("...") {
        return None;
    }

    // Japanese clause heading: 第N条...
    if let Some(rest) = inner.strip_prefix('第') {
        let digits: String = rest
            .chars()
            .take_while(|c| c.is_ascii_digit() || ('０'..='９').contains(c))
            .collect();
        if !digits.is_empty() {
            let after = &rest[digits.bytes().len()..];
            if after.starts_with('条') {
                return Some(format!("## {inner}"));
            }
        }
    }
    // English Article N...
    if let Some(rest) = inner.strip_prefix("Article ").or_else(|| inner.strip_prefix("ARTICLE ")) {
        if rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return Some(format!("## {inner}"));
        }
    }
    // Numeric section heading: `1. Title`, `1.2 Title`, `1.2.3. Title`
    let mut parts = inner.splitn(2, char::is_whitespace);
    let num = parts.next()?.trim();
    let title = parts.next()?.trim();
    if title.is_empty() {
        return None;
    }
    let clean_num = num.trim_end_matches('.');
    if clean_num.is_empty() {
        return None;
    }
    let segs: Vec<&str> = clean_num.split('.').collect();
    if segs.iter().all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())) {
        let level = (segs.len() + 1).clamp(2, 4);
        let hashes = "#".repeat(level);
        return Some(format!("{hashes} {inner}"));
    }
    None
}

fn split_gfm_row(line: &str) -> Vec<String> {
    let trimmed = line.trim().trim_start_matches('|').trim_end_matches('|');
    trimmed
        .split('|')
        .map(|c| c.trim().replace("\\|", "|"))
        .collect()
}

fn is_gfm_separator_row(line: &str) -> bool {
    let cells = split_gfm_row(line);
    !cells.is_empty()
        && cells.iter().all(|c| {
            let ct = c.trim();
            ct.len() >= 3
                && ct.chars().all(|ch| ch == '-' || ch == ':' || ch == ' ')
                && ct.contains('-')
        })
}

fn yaml_escape(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn try_upgrade_gfm_table(
    headers: &[String],
    rows: &[Vec<String>],
) -> Option<(&'static str, String)> {
    if headers.len() < 2 || rows.is_empty() {
        return None;
    }
    let lower_hdrs: Vec<String> = headers.iter().map(|h| h.trim().to_ascii_lowercase()).collect();

    // 1. Revision History (`rev-history`)
    let col_ver = lower_hdrs.iter().position(|h| {
        h.contains("版数") || h == "版" || h.contains("バージョン") || h == "version" || h == "rev"
    });
    let col_date = lower_hdrs.iter().position(|h| {
        h.contains("日付") || h.contains("改定日") || h.contains("更新日") || h == "date"
    });
    let col_summary = lower_hdrs.iter().position(|h| {
        h.contains("変更内容")
            || h == "内容"
            || h.contains("改訂内容")
            || h.contains("概要")
            || h == "summary"
            || h == "description"
            || h == "changes"
    });
    if let (Some(vi), Some(di), Some(si)) = (col_ver, col_date, col_summary) {
        let col_author = lower_hdrs
            .iter()
            .position(|h| h.contains("作成") || h.contains("担当") || h == "author");
        let col_approver = lower_hdrs
            .iter()
            .position(|h| h.contains("承認") || h == "approver");
        let mut out = String::from("```rev-history\nrevisions:\n");
        for r in rows {
            let ver = r.get(vi).map(String::as_str).unwrap_or("");
            let date = r.get(di).map(String::as_str).unwrap_or("");
            let summary = r.get(si).map(String::as_str).unwrap_or("");
            let author = col_author
                .and_then(|ai| r.get(ai))
                .map(String::as_str)
                .unwrap_or("—");
            if let Some(app_i) = col_approver {
                let approver = r.get(app_i).map(String::as_str).unwrap_or("—");
                out.push_str(&format!(
                    "  - {{ version: {}, date: {}, author: {}, summary: {}, approver: {} }}\n",
                    yaml_escape(ver),
                    yaml_escape(date),
                    yaml_escape(author),
                    yaml_escape(summary),
                    yaml_escape(approver)
                ));
            } else {
                out.push_str(&format!(
                    "  - {{ version: {}, date: {}, author: {}, summary: {} }}\n",
                    yaml_escape(ver),
                    yaml_escape(date),
                    yaml_escape(author),
                    yaml_escape(summary)
                ));
            }
        }
        out.push_str("```");
        return Some(("rev-history", out));
    }

    // 2. RACI (`raci`)
    if headers.len() >= 3
        && (lower_hdrs[0].contains("タスク")
            || lower_hdrs[0].contains("業務")
            || lower_hdrs[0].contains("作業")
            || lower_hdrs[0].contains("項目")
            || lower_hdrs[0] == "task"
            || lower_hdrs[0] == "activity")
    {
        let valid_raci = rows.iter().all(|r| {
            (1..headers.len()).all(|ci| {
                let val = r.get(ci).map(|s| s.trim()).unwrap_or("");
                val.is_empty()
                    || matches!(
                        val.to_ascii_uppercase().as_str(),
                        "R" | "A" | "C" | "I" | "R/A" | "A/R" | "-" | "—" | "―"
                    )
            })
        });
        if valid_raci {
            let roles: Vec<String> = headers[1..].iter().map(|h| yaml_escape(h.trim())).collect();
            let mut out = format!("```raci\nroles: [{}]\ntasks:\n", roles.join(", "));
            for r in rows {
                let task_name = r.first().map(String::as_str).unwrap_or("");
                let mut pairs = Vec::new();
                for (ci, role_hdr) in headers[1..].iter().enumerate() {
                    let val = r.get(ci + 1).map(|s| s.trim()).unwrap_or("—");
                    if !val.is_empty() && !matches!(val, "-" | "—" | "―") {
                        pairs.push(format!("{}: {}", yaml_escape(role_hdr.trim()), yaml_escape(val)));
                    }
                }
                out.push_str(&format!(
                    "  - name: {}\n    assignments: {{ {} }}\n",
                    yaml_escape(task_name),
                    pairs.join(", ")
                ));
            }
            out.push_str("```");
            return Some(("raci", out));
        }
    }

    // 3. SLO (`slo`)
    let col_ind = lower_hdrs.iter().position(|h| {
        h.contains("指標") || h == "sli" || h == "indicator" || h == "metric"
    });
    let col_tgt = lower_hdrs
        .iter()
        .position(|h| h.contains("目標") || h == "target" || h == "slo");
    let col_bgt = lower_hdrs
        .iter()
        .position(|h| h.contains("バジェット") || h.contains("budget"));
    let col_alt = lower_hdrs
        .iter()
        .position(|h| h.contains("アラート") || h.contains("alert"));
    if let (Some(ii), Some(ti)) = (col_ind, col_tgt) {
        if col_bgt.is_some() || col_alt.is_some() {
            let col_name = lower_hdrs
                .iter()
                .position(|h| h.contains("項目") || h == "name" || h.contains("対象"))
                .unwrap_or(0);
            let mut out = String::from("```slo\nservice: \"Migrated Service\"\nwindow: \"30d\"\nobjectives:\n");
            for r in rows {
                let name = r.get(col_name).map(String::as_str).unwrap_or("SLO");
                let ind = r.get(ii).map(String::as_str).unwrap_or("");
                let tgt = r.get(ti).map(String::as_str).unwrap_or("");
                let bgt = col_bgt.and_then(|bi| r.get(bi)).map(String::as_str).unwrap_or("—");
                let alt = col_alt.and_then(|ai| r.get(ai)).map(String::as_str).unwrap_or("—");
                out.push_str(&format!(
                    "  - {{ name: {}, indicator: {}, target: {}, budget: {}, alert: {} }}\n",
                    yaml_escape(name),
                    yaml_escape(ind),
                    yaml_escape(tgt),
                    yaml_escape(bgt),
                    yaml_escape(alt)
                ));
            }
            out.push_str("```");
            return Some(("slo", out));
        }
    }

    // 4. Terminology (`terms`)
    if (headers.len() == 2 || headers.len() == 3)
        && (lower_hdrs[0].contains("用語") || lower_hdrs[0] == "term")
        && (lower_hdrs[1].contains("定義") || lower_hdrs[1].contains("説明") || lower_hdrs[1] == "definition")
    {
        let mut out = String::from("```terms\n");
        for (idx, r) in rows.iter().enumerate() {
            let term = r.first().map(String::as_str).unwrap_or("");
            let def = r.get(1).map(String::as_str).unwrap_or("");
            out.push_str(&format!(
                "- id: TERM-{:02}\n  term: {}\n  definition: {}\n",
                idx + 1,
                yaml_escape(term),
                yaml_escape(def)
            ));
            if let Some(note) = r.get(2).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                out.push_str(&format!("  note: {}\n", yaml_escape(note)));
            }
        }
        out.push_str("```");
        return Some(("terms", out));
    }

    None
}

fn mime_to_ext(mime: &str) -> &'static str {
    match mime.trim().to_ascii_lowercase().as_str() {
        "png" => "png",
        "jpeg" | "jpg" => "jpg",
        "svg+xml" | "svg" => "svg",
        "gif" => "gif",
        "webp" => "webp",
        "x-emf" | "emf" => "emf",
        "x-wmf" | "wmf" => "wmf",
        _ => "bin",
    }
}

fn extract_data_uri_images(
    markdown: &str,
    subdir: &str,
) -> (String, Vec<ExtractedAsset>) {
    use base64::Engine as _;

    let mut assets: Vec<ExtractedAsset> = Vec::new();
    let mut out = String::with_capacity(markdown.len());
    let mut rest = markdown;
    let mut seq = 1usize;

    while let Some(img_start) = rest.find("![") {
        out.push_str(&rest[..img_start]);
        let after_bang = &rest[img_start + 2..];
        let Some(bracket_close) = after_bang.find("](data:image/") else {
            out.push_str("![");
            rest = after_bang;
            continue;
        };
        let alt = &after_bang[..bracket_close];
        let after_scheme = &after_bang[bracket_close + 2 + "data:image/".len()..];
        let Some(semi_b64) = after_scheme.find(";base64,") else {
            out.push_str("![");
            rest = after_bang;
            continue;
        };
        let mime = &after_scheme[..semi_b64];
        let after_b64_prefix = &after_scheme[semi_b64 + ";base64,".len()..];
        let Some(paren_close) = after_b64_prefix.find(')') else {
            out.push_str("![");
            rest = after_bang;
            continue;
        };
        let b64_raw = after_b64_prefix[..paren_close]
            .split_whitespace()
            .next()
            .unwrap_or("");
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64_raw) {
            let ext = mime_to_ext(mime);
            let filename = format!("img-{seq:03}.{ext}");
            seq += 1;
            let clean_subdir = subdir.trim_end_matches('/');
            let relative_path = if clean_subdir.is_empty() {
                filename.clone()
            } else {
                format!("{clean_subdir}/{filename}")
            };
            let byte_len = bytes.len();
            assets.push(ExtractedAsset {
                filename,
                relative_path: relative_path.clone(),
                mime: format!("image/{mime}"),
                byte_len,
                bytes,
            });
            out.push_str(&format!("![{alt}]({relative_path})"));
            rest = &after_b64_prefix[paren_close + 1..];
        } else {
            out.push_str("![");
            rest = after_bang;
        }
    }
    out.push_str(rest);
    (out, assets)
}

/// Convert an existing Word (`.docx`) document into structured soraneDocs Markdown
/// suitable for Git-based engineering/policy workflows.
pub fn migrate_docx_to_structured_markdown(
    docx_bytes: &[u8],
    options: &DocxMigrationOptions,
) -> Result<DocxMigrationResult, crate::Error> {
    let raw_md = super::export_docx_to_markdown(docx_bytes)?;

    let tracked_changes_found = raw_md.matches("{++").count() + raw_md.matches("{--").count();
    let comments_found = raw_md.matches("{>>").count();
    let math_expressions_found = count_math_expressions(&raw_md);

    let (after_tc, critic_substitutions_merged) =
        process_track_changes(&raw_md, options.track_changes, options.merge_critic_substitutions);

    let mut headings_promoted = 0usize;
    let mut tables_upgraded: Vec<String> = Vec::new();

    let lines: Vec<&str> = after_tc.lines().collect();
    let mut processed_lines: Vec<String> = Vec::with_capacity(lines.len());
    let mut i = 0;
    let mut in_fence = false;

    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        if t.starts_with("```") {
            in_fence = !in_fence;
            processed_lines.push(line.to_owned());
            i += 1;
            continue;
        }
        if in_fence {
            processed_lines.push(line.to_owned());
            i += 1;
            continue;
        }

        // Structured table upgrade
        if options.upgrade_structured_tables
            && t.starts_with('|')
            && i + 2 < lines.len()
            && is_gfm_separator_row(lines[i + 1])
        {
            let headers = split_gfm_row(line);
            let mut rows = Vec::new();
            let mut j = i + 2;
            while j < lines.len() && lines[j].trim().starts_with('|') {
                rows.push(split_gfm_row(lines[j]));
                j += 1;
            }
            if let Some((kind, yaml_block)) = try_upgrade_gfm_table(&headers, &rows) {
                tables_upgraded.push(kind.to_owned());
                processed_lines.push(yaml_block);
                i = j;
                continue;
            }
        }

        // Bold numbered / clause heading promotion
        if options.promote_numbered_headings {
            if let Some(promoted) = try_promote_bold_heading(line) {
                headings_promoted += 1;
                processed_lines.push(promoted);
                i += 1;
                continue;
            }
        }

        processed_lines.push(line.to_owned());
        i += 1;
    }

    let assembled = if processed_lines.is_empty() {
        String::new()
    } else {
        processed_lines.join("\n") + "\n"
    };

    let (final_md, assets) = if let Some(ref subdir) = options.extract_images_subdir {
        extract_data_uri_images(&assembled, subdir)
    } else {
        (assembled, Vec::new())
    };

    let images_extracted = assets.len();
    let spec_diagnostics_count =
        super::diagnose_markdown_specification(&final_md, None, None)
            .diagnostics
            .len();
    let policy_issues_count = super::legal_policy::lint_policy_clauses(&final_md)
        .issues
        .len();

    Ok(DocxMigrationResult {
        markdown: final_md,
        assets,
        headings_promoted,
        tables_upgraded,
        critic_substitutions_merged,
        tracked_changes_found,
        comments_found,
        math_expressions_found,
        images_extracted,
        spec_diagnostics_count,
        policy_issues_count,
    })
}
