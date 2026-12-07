// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::BTreeSet;
use ibis_doc_model::CellValue;
use serde_json::Map;
use crate::SaveOptions;
use super::*;

// ---------------------------------------------------------------------------
// Action Execution Deliverables: Markdown Report & Marp Slide Deck (Step 3)
// ---------------------------------------------------------------------------

fn md_escape_cell(raw: &str) -> String {
    raw.replace('|', "\\|").replace(['\r', '\n'], " ")
}

fn format_classification_banner(policy: &crate::classification_taxonomy::EffectivePolicySummary) -> Option<String> {
    let badge = policy.primary_badge_label.as_deref()?;
    let mut flags = Vec::new();
    if policy.block_external_ai {
        flags.push("外部 AI 送信禁止");
    }
    if policy.require_encryption {
        flags.push("配布時暗号化必須");
    }
    if policy.recommend_signature {
        flags.push("電子署名推奨");
    }
    if flags.is_empty() {
        Some(format!("> [!IMPORTANT]\n> 機密区分自動伝播: **{badge}**\n\n"))
    } else {
        Some(format!(
            "> [!CAUTION]\n> 機密区分自動伝播: **{badge}**（{}）\n\n",
            flags.join(" / ")
        ))
    }
}

/// Generate a portable Markdown summary & comparison report from an evaluated [`BaseViewResult`],
/// optionally scoped to a [`GoldenEntityRecord`] and grouped by `group_by`.
/// Automatically propagates the highest classification watermark from contributing source files.
pub fn render_base_markdown_report(
    result: &BaseViewResult,
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    golden: Option<&GoldenEntityRecord>,
    group_by: Option<&str>,
) -> String {
    render_base_markdown_report_with_taxonomy(result, objects, crosswalk, golden, group_by, None)
}

/// Generate a portable Markdown summary & comparison report using an optional workspace
/// [`crate::classification_taxonomy::ClassificationTaxonomy`].
pub fn render_base_markdown_report_with_taxonomy(
    result: &BaseViewResult,
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    golden: Option<&GoldenEntityRecord>,
    group_by: Option<&str>,
    taxonomy: Option<&crate::classification_taxonomy::ClassificationTaxonomy>,
) -> String {
    let included_paths: BTreeSet<&str> = result.rows.iter().map(|r| r.path.as_str()).collect();
    let included_objs: Vec<&VaultObjectRecord> = objects
        .iter()
        .filter(|o| included_paths.contains(o.path.as_str()))
        .collect();
    let policy = match taxonomy {
        Some(tax) => aggregate_vault_classification_with_taxonomy(&included_objs, tax),
        None => aggregate_vault_classification(&included_objs),
    };

    let report_title = if let Some(g) = golden {
        format!("{} — {} レポート", result.title, g.canonical_label)
    } else {
        format!("{} レポート", result.title)
    };
    let mut out = String::new();
    out.push_str("---\ntype: generated-report\n");
    out.push_str(&format!("title: {}\n", yaml_quote(&report_title)));
    if let Some(g) = golden {
        out.push_str(&format!("entity: {}\n", yaml_quote(&g.canonical_label)));
    }
    if let Some(badge) = &policy.primary_badge_label {
        out.push_str(&format!("classification: {}\n", yaml_quote(badge)));
        out.push_str(&format!("tags: [{}]\n", yaml_quote(badge)));
    }
    out.push_str("---\n\n");
    out.push_str(&format!("# {report_title}\n\n"));
    if let Some(banner) = format_classification_banner(&policy) {
        out.push_str(&banner);
    }
    out.push_str(&format!(
        "- 対象件数: **{} 件**（Vault 全体 {} 件）\n",
        result.rows.len(),
        result.total_objects
    ));
    for (col, summary) in result.columns.iter().zip(&result.summaries) {
        if let Some(sum) = summary.sum {
            let label = col.display_label();
            if sum.fract().abs() < 1e-6 {
                out.push_str(&format!("- {label} 合計: **{}**\n", sum as i64));
            } else {
                out.push_str(&format!("- {label} 合計: **{sum:.2}**\n"));
            }
        }
    }
    out.push('\n');

    if let Some(g) = golden {
        out.push_str(&format!("## Golden Entity Record: {}\n\n", g.canonical_label));
        out.push_str("| 属性 | 統合値 | 出典 |\n| --- | --- | --- |\n");
        for attr in &g.attributes {
            out.push_str(&format!(
                "| {} | {} | `[[{}]]` |\n",
                md_escape_cell(default_column_label(&attr.key)),
                md_escape_cell(&attr.value),
                md_escape_cell(&attr.source_path)
            ));
        }
        out.push('\n');
        if !g.conflicts.is_empty() {
            out.push_str("### 要確認（値・表記の衝突）\n\n");
            for c in &g.conflicts {
                let vals: Vec<String> = c
                    .values
                    .iter()
                    .map(|(val, src, _)| format!("{val} (`{src}`)"))
                    .collect();
                out.push_str(&format!(
                    "- **{}**: {}\n",
                    default_column_label(&c.key),
                    vals.join(" / ")
                ));
            }
            out.push('\n');
        }
    }

    if let Some(gb) = group_by.map(str::trim).filter(|s| !s.is_empty()) {
        let buckets = group_base_rows(result, objects, crosswalk, gb);
        if !buckets.is_empty() {
            out.push_str(&format!(
                "## グループ別サマリ（{}）\n\n",
                default_column_label(gb)
            ));
            out.push_str("| グループ | 件数 | 数値小計 |\n| --- | ---: | --- |\n");
            for b in &buckets {
                let sub = b
                    .numeric_sums
                    .iter()
                    .map(|(k, v)| {
                        if v.fract().abs() < 1e-6 {
                            format!("{}: {}", default_column_label(k), *v as i64)
                        } else {
                            format!("{}: {v:.2}", default_column_label(k))
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" / ");
                out.push_str(&format!(
                    "| {} | {} | {} |\n",
                    md_escape_cell(&b.label),
                    b.rows.len(),
                    md_escape_cell(&sub)
                ));
            }
            out.push('\n');
        }
    }

    out.push_str("## 一覧テーブル\n\n");
    if result.columns.is_empty() || result.rows.is_empty() {
        out.push_str("_一致するレコードがありません。_\n");
        return out;
    }
    let headers: Vec<String> = result
        .columns
        .iter()
        .map(|c| md_escape_cell(&c.display_label()))
        .collect();
    out.push_str(&format!("| {} |\n", headers.join(" | ")));
    out.push_str(&format!(
        "| {} |\n",
        vec!["---"; headers.len()].join(" | ")
    ));
    for row in &result.rows {
        let cells: Vec<String> = result
            .columns
            .iter()
            .enumerate()
            .map(|(i, col)| {
                let txt = row
                    .cells
                    .get(i)
                    .and_then(|o| o.as_ref())
                    .map(|v| v.display_text())
                    .unwrap_or_default();
                if col.key == "title" {
                    format!("[[{}|{}]]", md_escape_cell(&row.path), md_escape_cell(&txt))
                } else {
                    md_escape_cell(&txt)
                }
            })
            .collect();
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
    }
    out
}

/// Generate a ready-to-present Marp Markdown slide deck (`marp: true`) from an evaluated
/// [`BaseViewResult`], chunking comparison tables cleanly so slides never overflow.
/// Automatically propagates the highest classification watermark from contributing source files.
pub fn render_base_marp_deck(
    result: &BaseViewResult,
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    golden: Option<&GoldenEntityRecord>,
    group_by: Option<&str>,
) -> String {
    render_base_marp_deck_with_taxonomy(result, objects, crosswalk, golden, group_by, None)
}

/// Generate a ready-to-present Marp Markdown slide deck (`marp: true`) using an optional
/// workspace [`crate::classification_taxonomy::ClassificationTaxonomy`].
pub fn render_base_marp_deck_with_taxonomy(
    result: &BaseViewResult,
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    golden: Option<&GoldenEntityRecord>,
    group_by: Option<&str>,
    taxonomy: Option<&crate::classification_taxonomy::ClassificationTaxonomy>,
) -> String {
    let included_paths: BTreeSet<&str> = result.rows.iter().map(|r| r.path.as_str()).collect();
    let included_objs: Vec<&VaultObjectRecord> = objects
        .iter()
        .filter(|o| included_paths.contains(o.path.as_str()))
        .collect();
    let policy = match taxonomy {
        Some(tax) => aggregate_vault_classification_with_taxonomy(&included_objs, tax),
        None => aggregate_vault_classification(&included_objs),
    };

    let deck_title = if let Some(g) = golden {
        format!("{} — {}", result.title, g.canonical_label)
    } else {
        result.title.clone()
    };
    let mut out = String::new();
    out.push_str("---\nmarp: true\npaginate: true\n");
    out.push_str(&format!("title: {}\n", yaml_quote(&deck_title)));
    if let Some(badge) = &policy.primary_badge_label {
        out.push_str(&format!("classification: {}\n", yaml_quote(badge)));
        out.push_str(&format!("header: {}\n", yaml_quote(badge)));
    }
    out.push_str("---\n\n");

    // Slide 1: Cover
    out.push_str(&format!("# {deck_title}\n\n"));
    if let Some(banner) = format_classification_banner(&policy) {
        out.push_str(&banner);
    }
    out.push_str(&format!(
        "対象ドキュメント **{} 件**（Vault 全体 {} 件）の自動集計ブリーフィング\n\n",
        result.rows.len(),
        result.total_objects
    ));

    // Slide 2: KPI & Grouped Summary
    out.push_str("---\n\n## サマリ KPI\n\n");
    out.push_str(&format!("- 対象件数: **{} 件**\n", result.rows.len()));
    for (col, summary) in result.columns.iter().zip(&result.summaries) {
        if let Some(sum) = summary.sum {
            let label = col.display_label();
            if sum.fract().abs() < 1e-6 {
                out.push_str(&format!("- {label} 合計: **{}**\n", sum as i64));
            } else {
                out.push_str(&format!("- {label} 合計: **{sum:.2}**\n"));
            }
        }
    }
    if let Some(gb) = group_by.map(str::trim).filter(|s| !s.is_empty()) {
        let buckets = group_base_rows(result, objects, crosswalk, gb);
        if !buckets.is_empty() {
            out.push_str(&format!("\n### {} 別内訳\n\n", default_column_label(gb)));
            out.push_str("| グループ | 件数 |\n| --- | ---: |\n");
            for b in buckets.iter().take(8) {
                out.push_str(&format!("| {} | {} |\n", md_escape_cell(&b.label), b.rows.len()));
            }
        }
    }
    out.push('\n');

    // Optional Slide 3: Golden Entity Record
    if let Some(g) = golden {
        out.push_str(&format!(
            "---\n\n## エンティティ統合ビュー: {}\n\n",
            g.canonical_label
        ));
        out.push_str("| 属性 | 統合値 | 出典 |\n| --- | --- | --- |\n");
        for attr in g.attributes.iter().take(8) {
            out.push_str(&format!(
                "| {} | {} | `{}` |\n",
                md_escape_cell(default_column_label(&attr.key)),
                md_escape_cell(&attr.value),
                md_escape_cell(&attr.source_path)
            ));
        }
        if !g.conflicts.is_empty() {
            out.push_str(&format!(
                "\n> 要確認: {} 件の属性に複数候補・表記ゆれがあります。\n",
                g.conflicts.len()
            ));
        }
        out.push('\n');
    }

    // Comparison table slides (max 6 columns x 8 rows per slide)
    let visible_cols: Vec<(usize, &BaseColumnSpec)> =
        result.columns.iter().enumerate().take(6).collect();
    if !visible_cols.is_empty() && !result.rows.is_empty() {
        let headers: Vec<String> = visible_cols
            .iter()
            .map(|(_, c)| md_escape_cell(&c.display_label()))
            .collect();
        let total_pages = result.rows.len().div_ceil(8);
        for (page_idx, chunk) in result.rows.chunks(8).enumerate() {
            out.push_str(&format!(
                "---\n\n## 比較一覧 ({}/{})\n\n",
                page_idx + 1,
                total_pages
            ));
            out.push_str(&format!("| {} |\n", headers.join(" | ")));
            out.push_str(&format!(
                "| {} |\n",
                vec!["---"; headers.len()].join(" | ")
            ));
            for row in chunk {
                let cells: Vec<String> = visible_cols
                    .iter()
                    .map(|(i, _)| {
                        let txt = row
                            .cells
                            .get(*i)
                            .and_then(|o| o.as_ref())
                            .map(|v| v.display_text())
                            .unwrap_or_default();
                        md_escape_cell(&txt)
                    })
                    .collect();
                out.push_str(&format!("| {} |\n", cells.join(" | ")));
            }
            out.push('\n');
        }
    }
    out
}

/// Generate a rich technical design & architecture review Marp slide deck (`theme: carbon`)
/// from an evaluated [`BaseViewResult`] and its backing [`VaultObjectRecord`]s.
/// Automatically synthesizes:
/// - Frontmatter `vars:` & classification watermarks
/// - `<!-- _agenda -->` auto-generated numbered agenda
/// - ` ```tree ` repository/Vault artifact overview
/// - ` ```bench ` proportional benchmark comparison from numeric columns
/// - ` ```adr ` decision cards from ADR-tagged/typed Vault notes
/// - ` ```incident ` postmortem cards from incident-tagged/typed Vault notes
/// - `:::notes` provenance speaker notes
pub fn render_vault_tech_review_deck(
    result: &BaseViewResult,
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    golden: Option<&GoldenEntityRecord>,
    group_by: Option<&str>,
) -> String {
    let included_paths: BTreeSet<&str> = result.rows.iter().map(|r| r.path.as_str()).collect();
    let included_objs: Vec<&VaultObjectRecord> = objects
        .iter()
        .filter(|o| included_paths.contains(o.path.as_str()))
        .collect();
    let policy = aggregate_vault_classification(&included_objs);

    let deck_title = if let Some(g) = golden {
        format!("{} — {}", result.title, g.canonical_label)
    } else {
        result.title.clone()
    };

    let mut out = String::new();
    out.push_str("---\nmarp: true\ntheme: carbon\npaginate: true\n");
    out.push_str(&format!("title: {}\n", yaml_quote(&deck_title)));
    if let Some(badge) = &policy.primary_badge_label {
        out.push_str(&format!("classification: {}\n", yaml_quote(badge)));
        out.push_str(&format!("header: {}\n", yaml_quote(badge)));
    }
    out.push_str("footer: \"{{vars.deck_title}} — Vault Tech Review ({{vars.doc_count}} docs)\"\n");
    out.push_str("vars:\n");
    out.push_str(&format!("  deck_title: {}\n", yaml_quote(&deck_title)));
    out.push_str(&format!("  doc_count: \"{}\"\n", result.rows.len()));
    out.push_str(&format!("  vault_total: \"{}\"\n", result.total_objects));
    out.push_str("---\n\n");

    // Slide 1: Cover + provenance speaker notes
    out.push_str("# {{vars.deck_title}}\n\n");
    if let Some(banner) = format_classification_banner(&policy) {
        out.push_str(&banner);
    }
    out.push_str("Live Base / Vault オブジェクト **{{vars.doc_count}} 件**（全体 {{vars.vault_total}} 件）から自動生成した技術レビュー資料\n\n");
    if !included_objs.is_empty() {
        out.push_str(":::notes\nSource Vault files:\n");
        for obj in included_objs.iter().take(12) {
            out.push_str(&format!("- {}\n", obj.path));
        }
        out.push_str(":::\n\n");
    }

    // Slide 2: Auto-generated Agenda
    out.push_str("---\n\n# アジェンダ\n\n<!-- _agenda -->\n\n");

    // Slide 3: Vault Artifact Tree (```tree)
    if !included_objs.is_empty() {
        out.push_str("---\n\n# Vault 構成・対象アーティファクト\n\n");
        out.push_str("```tree title=\"Vault Artifacts\"\n");
        for obj in included_objs.iter().take(12) {
            let status = obj
                .resolve_value("status", crosswalk)
                .map(|v| v.display_text())
                .unwrap_or_default();
            let note = if !status.is_empty() {
                format!("{} [{}]", obj.title, status)
            } else {
                obj.title.clone()
            };
            out.push_str(&format!("{}  # {}\n", obj.path, note.replace('\n', " ")));
        }
        out.push_str("```\n\n");
    }

    // Slide 4: Auto-detected Benchmark Comparison (```bench) from first numeric column with >= 2 values
    for (col_idx, col) in result.columns.iter().enumerate() {
        let mut bench_items: Vec<(String, f64)> = Vec::new();
        for row in &result.rows {
            if let Some(Some(PropertyValue::Number(num))) = row.cells.get(col_idx) {
                let num = *num;
                let label = row
                    .cells
                    .first()
                    .and_then(|c| c.as_ref())
                    .map(|v| v.display_text())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| row.title.clone());
                bench_items.push((label, num));
            }
        }
        if bench_items.len() >= 2 {
            let col_label = col.display_label();
            let low_key = col.key.to_ascii_lowercase();
            let unit = if low_key.contains("ms") || low_key.contains("latency") {
                "ms"
            } else if low_key.contains("mb") || low_key.contains("mem") || low_key.contains("size") {
                "MB"
            } else if low_key.contains("pct") || low_key.contains("rate") {
                "%"
            } else {
                ""
            };
            let lower_is_better = low_key.contains("latency")
                || low_key.contains("ms")
                || low_key.contains("cost")
                || low_key.contains("size")
                || low_key.contains("error")
                || low_key.contains("mttr");

            out.push_str(&format!("---\n\n# ベンチマーク比較: {col_label}\n\n"));
            out.push_str("```bench\n");
            out.push_str(&format!("title: {}\n", yaml_quote(&col_label)));
            if !unit.is_empty() {
                out.push_str(&format!("unit: {unit}\n"));
            }
            out.push_str(&format!("lower_is_better: {lower_is_better}\n"));
            let shown = &bench_items[..bench_items.len().min(6)];
            let baseline_idx = shown
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| {
                    if lower_is_better {
                        a.1.total_cmp(&b.1)
                    } else {
                        b.1.total_cmp(&a.1)
                    }
                })
                .map(|(i, _)| i)
                .unwrap_or(0);
            let highlight_idx = shown
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| {
                    if lower_is_better {
                        a.1.total_cmp(&b.1)
                    } else {
                        b.1.total_cmp(&a.1)
                    }
                })
                .map(|(i, _)| i)
                .unwrap_or(0);
            out.push_str("items:\n");
            for (idx, (lbl, num)) in shown.iter().enumerate() {
                let mut flags = String::new();
                if idx == baseline_idx {
                    flags.push_str(", baseline: true");
                }
                if idx == highlight_idx && highlight_idx != baseline_idx {
                    flags.push_str(", highlight: true");
                }
                out.push_str(&format!(
                    "  - {{ label: {}, value: {num}{flags} }}\n",
                    yaml_quote(lbl)
                ));
            }
            out.push_str("```\n\n");
            break;
        }
    }

    // Slide 5+: Auto-detected ADR cards (```adr) from Vault notes
    for obj in included_objs.iter().filter(|o| {
        let p = o.path.to_ascii_lowercase();
        let dt = o
            .resolve_value("doc_type", crosswalk)
            .or_else(|| o.resolve_value("type", crosswalk))
            .map(|v| v.display_text().to_ascii_lowercase())
            .unwrap_or_default();
        dt == "adr"
            || p.contains("adr")
            || o.tags.iter().any(|t| t.eq_ignore_ascii_case("adr"))
    }).take(2) {
        let status = obj
            .resolve_value("status", crosswalk)
            .map(|v| v.display_text())
            .unwrap_or_else(|| "PROPOSED".to_string());
        let context = obj
            .resolve_value("context", crosswalk)
            .map(|v| v.display_text())
            .unwrap_or_else(|| format!("Source: {}", obj.path));
        let decision = obj
            .resolve_value("decision", crosswalk)
            .map(|v| v.display_text())
            .unwrap_or_else(|| obj.title.clone());
        let conseq = obj
            .resolve_value("consequences", crosswalk)
            .map(|v| v.display_text());
        let adr_id = obj
            .resolve_value("id", crosswalk)
            .map(|v| v.display_text());

        out.push_str(&format!("---\n\n# ADR: {}\n\n```adr\n", obj.title));
        if let Some(id) = adr_id {
            out.push_str(&format!("id: {}\n", yaml_quote(&id)));
        }
        out.push_str(&format!("title: {}\n", yaml_quote(&obj.title)));
        out.push_str(&format!("status: {}\n", yaml_quote(&status)));
        out.push_str(&format!("context: {}\n", yaml_quote(&context)));
        out.push_str(&format!("decision: {}\n", yaml_quote(&decision)));
        if let Some(c) = conseq {
            out.push_str(&format!("consequences: {}\n", yaml_quote(&c)));
        }
        out.push_str("```\n\n");
    }

    // Slide 6+: Auto-detected Incident Postmortem cards (```incident) from Vault notes
    for obj in included_objs.iter().filter(|o| {
        let p = o.path.to_ascii_lowercase();
        let dt = o
            .resolve_value("doc_type", crosswalk)
            .or_else(|| o.resolve_value("type", crosswalk))
            .map(|v| v.display_text().to_ascii_lowercase())
            .unwrap_or_default();
        dt == "incident"
            || dt == "postmortem"
            || p.contains("incident")
            || p.contains("postmortem")
            || o.tags
                .iter()
                .any(|t| t.eq_ignore_ascii_case("incident") || t.eq_ignore_ascii_case("postmortem"))
    }).take(2) {
        let sev = obj
            .resolve_value("severity", crosswalk)
            .map(|v| v.display_text())
            .unwrap_or_else(|| "SEV-2".to_string());
        let mttd = obj
            .resolve_value("mttd", crosswalk)
            .map(|v| v.display_text())
            .unwrap_or_else(|| "N/A".to_string());
        let mttr = obj
            .resolve_value("mttr", crosswalk)
            .map(|v| v.display_text())
            .unwrap_or_else(|| "N/A".to_string());
        let action = obj
            .resolve_value("action", crosswalk)
            .map(|v| v.display_text())
            .unwrap_or_else(|| format!("Follow-up tracked in {}", obj.path));
        let inc_id = obj
            .resolve_value("id", crosswalk)
            .map(|v| v.display_text());

        out.push_str(&format!("---\n\n# インシデント振り返り: {}\n\n```incident\n", obj.title));
        if let Some(id) = inc_id {
            out.push_str(&format!("id: {}\n", yaml_quote(&id)));
        }
        out.push_str(&format!("title: {}\n", yaml_quote(&obj.title)));
        out.push_str(&format!("severity: {}\n", yaml_quote(&sev)));
        out.push_str("metrics:\n");
        out.push_str(&format!("  - {{ label: MTTD, value: {} }}\n", yaml_quote(&mttd)));
        out.push_str(&format!("  - {{ label: MTTR, value: {} }}\n", yaml_quote(&mttr)));
        out.push_str("timeline:\n");
        out.push_str(&format!(
            "  - {{ time: \"T+0\", tag: DETECT, text: {} }}\n",
            yaml_quote(&obj.title)
        ));
        out.push_str(&format!("action: {}\n", yaml_quote(&action)));
        out.push_str("```\n\n");
    }

    // Grouped chart slide if group_by is provided
    if let Some(gb) = group_by.map(str::trim).filter(|s| !s.is_empty()) {
        let buckets = group_base_rows(result, objects, crosswalk, gb);
        if buckets.len() >= 2 {
            let label = default_column_label(gb);
            out.push_str(&format!(
                "---\n\n# {label} 別分布\n\n<!-- _chart: column \"{label} 別件数\" -->\n\n| {label} | 件数 |\n| --- | ---: |\n"
            ));
            for b in buckets.iter().take(8) {
                out.push_str(&format!("| {} | {} |\n", md_escape_cell(&b.label), b.rows.len()));
            }
            out.push('\n');
        }
    }

    out
}

// ---------------------------------------------------------------------------
// Vault Ontology x SQL / BI Integration (Step 4)
// ---------------------------------------------------------------------------

/// Materialize the Vault's dynamic ontology into 3 normalized [`ibis_doc_model::query::QTable`]s
/// ready for in-memory Turso/SQLite `SELECT` / `JOIN` queries alongside CSV / Parquet / SQLite datasets:
/// - `vault_objects`: `(path, title, kind, doc_type, has_sidecar, size_bytes, updated_at, tags)`
/// - `vault_props`: `(path, key, value_text, value_num, source_layer)`
/// - `vault_entities`: `(canonical_id, canonical_label, property_key, path, surface_form, has_variants, mention_count)`
pub fn vault_ontology_to_qtables(
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    clusters: &[EntityCluster],
) -> Vec<(String, ibis_doc_model::query::QTable)> {
    vault_ontology_to_qtables_with_taxonomy(objects, crosswalk, clusters, None)
}

/// Materialize the Vault's dynamic ontology into normalized [`ibis_doc_model::query::QTable`]s
/// using an optional workspace [`crate::classification_taxonomy::ClassificationTaxonomy`].
pub fn vault_ontology_to_qtables_with_taxonomy(
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    clusters: &[EntityCluster],
    taxonomy: Option<&crate::classification_taxonomy::ClassificationTaxonomy>,
) -> Vec<(String, ibis_doc_model::query::QTable)> {
    use ibis_doc_model::query::QTable;

    let mut obj_rows = Vec::with_capacity(objects.len());
    let mut prop_rows = Vec::new();

    for obj in objects {
        let policy = match taxonomy {
            Some(tax) => obj.effective_classification_with_taxonomy(tax),
            None => obj.effective_classification(),
        };
        obj_rows.push(vec![
            CellValue::Text(obj.path.clone()),
            CellValue::Text(obj.title.clone()),
            CellValue::Text(obj.kind.as_str().to_owned()),
            obj.doc_type
                .as_ref()
                .map(|t| CellValue::Text(t.clone()))
                .unwrap_or(CellValue::Empty),
            CellValue::Bool(obj.sidecar_path.is_some()),
            CellValue::Number(obj.size_bytes as f64),
            CellValue::Text(format_epoch_utc(obj.modified_epoch)),
            if obj.tags.is_empty() {
                CellValue::Empty
            } else {
                CellValue::Text(obj.tags.join(", "))
            },
            policy
                .primary_badge_label
                .map(CellValue::Text)
                .unwrap_or(CellValue::Empty),
            CellValue::Bool(policy.block_external_ai),
        ]);

        let mut seen_keys: BTreeSet<String> = BTreeSet::new();
        for (raw_k, prop) in &obj.properties {
            let canonical = crosswalk
                .map(|cw| cw.canonical_key_for(raw_k))
                .unwrap_or_else(|| normalize_key(raw_k));
            if canonical.is_empty() || !seen_keys.insert(canonical.clone()) {
                continue;
            }
            let resolved = obj
                .resolve_value(&canonical, crosswalk)
                .unwrap_or_else(|| prop.value.clone());
            let num_cell = resolved
                .as_number()
                .map(CellValue::Number)
                .unwrap_or(CellValue::Empty);
            prop_rows.push(vec![
                CellValue::Text(obj.path.clone()),
                CellValue::Text(canonical),
                CellValue::Text(resolved.display_text()),
                num_cell,
                CellValue::Text(format!("{:?}", prop.source).to_lowercase()),
            ]);
        }
    }

    let mut entity_rows = Vec::new();
    for cluster in clusters {
        for mention in &cluster.mentions {
            entity_rows.push(vec![
                CellValue::Text(cluster.canonical_id.clone()),
                CellValue::Text(cluster.canonical_label.clone()),
                CellValue::Text(cluster.property_key.clone()),
                CellValue::Text(mention.path.clone()),
                CellValue::Text(mention.raw_value.clone()),
                CellValue::Bool(cluster.has_variants),
                CellValue::Number(cluster.mentions.len() as f64),
            ]);
        }
    }

    let objects_table = QTable::from_rows(
        vec![
            "path".into(),
            "title".into(),
            "kind".into(),
            "doc_type".into(),
            "has_sidecar".into(),
            "size_bytes".into(),
            "updated_at".into(),
            "tags".into(),
            "classification".into(),
            "block_external_ai".into(),
        ],
        obj_rows,
    );
    let props_table = QTable::from_rows(
        vec![
            "path".into(),
            "key".into(),
            "value_text".into(),
            "value_num".into(),
            "source_layer".into(),
        ],
        prop_rows,
    );
    let entities_table = QTable::from_rows(
        vec![
            "canonical_id".into(),
            "canonical_label".into(),
            "property_key".into(),
            "path".into(),
            "surface_form".into(),
            "has_variants".into(),
            "mention_count".into(),
        ],
        entity_rows,
    );

    vec![
        ("vault_objects".into(), objects_table),
        ("vault_props".into(), props_table),
        ("vault_entities".into(), entities_table),
    ]
}

/// Parse bounded UTF-8 CSV text into a [`ibis_doc_model::query::QTable`] for SQL JOINs
/// alongside Vault ontology tables (auto-typing clean numeric cells while preserving leading-zero codes).
pub fn csv_text_to_qtable(
    csv_text: &str,
    max_rows: usize,
) -> Result<ibis_doc_model::query::QTable, Error> {
    use ibis_doc_model::query::QTable;

    let parsed_rows = parse_rfc4180_csv(csv_text, max_rows.saturating_add(1));
    let Some(header_row) = parsed_rows.first() else {
        return Err(Error::new("CSV にヘッダー列がありません"));
    };
    let headers: Vec<String> = header_row
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let trimmed = h.trim().trim_start_matches('\u{feff}');
            if trimmed.is_empty() {
                format!("col_{}", i + 1)
            } else {
                trimmed.to_owned()
            }
        })
        .collect();
    if headers.is_empty() {
        return Err(Error::new("CSV にヘッダー列がありません"));
    }

    let mut rows = Vec::new();
    for rec in parsed_rows.iter().skip(1).take(max_rows.max(1)) {
        if rec.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        let mut row = Vec::with_capacity(headers.len());
        for i in 0..headers.len() {
            let raw = rec.get(i).map(String::as_str).unwrap_or("").trim();
            if raw.is_empty() {
                row.push(CellValue::Empty);
            } else if let Some(pv) = parse_inline_property_value(&headers[i], raw) {
                row.push(pv.to_cell_value());
            } else {
                row.push(CellValue::Empty);
            }
        }
        rows.push(row);
    }

    Ok(QTable::from_rows(headers, rows))
}

fn parse_rfc4180_csv(input: &str, max_records: usize) -> Vec<Vec<String>> {
    let mut records = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' if field.is_empty() => in_quotes = true,
                ',' => {
                    row.push(std::mem::take(&mut field));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    records.push(std::mem::take(&mut row));
                    if records.len() >= max_records {
                        return records;
                    }
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    records.push(std::mem::take(&mut row));
                    if records.len() >= max_records {
                        return records;
                    }
                }
                _ => field.push(ch),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        records.push(row);
    }
    records
}

// ---------------------------------------------------------------------------
// Binding IR Real Template Rendering from Golden Entity Record (Phase 5B)
// ---------------------------------------------------------------------------

/// Convert a [`GoldenEntityRecord`] into a [`crate::binding_ir::DocumentPayload`] ready for
/// Binding IR planning and application against XLSX / DOCX / PDF AcroForm templates.
pub fn golden_record_to_document_payload(
    spec_id: &str,
    golden: &GoldenEntityRecord,
) -> crate::binding_ir::DocumentPayload {
    let mut data = Value::Object(Map::new());
    let mut provenance = BTreeMap::new();
    for attr in &golden.attributes {
        let val = match parse_inline_property_value(&attr.key, &attr.value) {
            Some(PropertyValue::Number(n)) if n.fract().abs() < 1e-9 && n.abs() < 1e15 => {
                Value::Number(serde_json::Number::from(n as i64))
            }
            Some(pv) => pv.to_json(),
            None => Value::String(attr.value.clone()),
        };
        crate::binding_ir::json_set_path(&mut data, &attr.key, val);
        provenance.insert(
            attr.key.clone(),
            crate::binding_ir::Provenance {
                source_id: format!("vault:{}", attr.source_path),
                source_sha256: String::new(),
                anchor: attr.key.clone(),
                trust: crate::binding_ir::TrustLevel::VaultProfile,
            },
        );
    }
    if crate::binding_ir::json_get_path(&data, &golden.property_key).is_none() {
        crate::binding_ir::json_set_path(
            &mut data,
            &golden.property_key,
            Value::String(golden.canonical_label.clone()),
        );
    }
    crate::binding_ir::DocumentPayload {
        spec_id: spec_id.to_owned(),
        data,
        provenance,
        diagnostics: Vec::new(),
    }
}

/// Output of applying a [`GoldenEntityRecord`] to an XLSX / DOCX / PDF Binding IR template.
#[derive(Clone, Debug)]
pub struct BindingTemplateFillResult {
    pub output_bytes: Vec<u8>,
    pub applied_fields: usize,
    pub planned_fields: usize,
    pub format: &'static str,
}

/// Apply a [`GoldenEntityRecord`] directly onto a real XLSX, DOCX, or PDF AcroForm template
/// using a [`crate::binding_ir::BindingSpec`], returning style-preserving output bytes.
pub fn apply_golden_record_to_template_bytes(
    template_path: &str,
    template_bytes: &[u8],
    spec: &crate::binding_ir::BindingSpec,
    golden: &GoldenEntityRecord,
    allow_overwrite: bool,
) -> Result<BindingTemplateFillResult, Error> {
    let payload = golden_record_to_document_payload(&spec.id, golden);
    let ext = template_path
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();

    match ext.as_str() {
        "pdf" => {
            let plan = crate::binding_ir::pdf::plan_apply_pdf(template_bytes, spec, &payload)
                .map_err(Error::new)?;
            let planned_fields = plan.fields.len();
            let (out_bytes, applied_fields) = crate::binding_ir::pdf::apply_pdf_plan(
                template_bytes.to_vec(),
                spec,
                &plan,
                None,
                allow_overwrite,
            )
            .map_err(Error::new)?;
            Ok(BindingTemplateFillResult {
                output_bytes: out_bytes,
                applied_fields,
                planned_fields,
                format: "pdf",
            })
        }
        "docx" => {
            let opened = crate::open(template_bytes.to_vec())?;
            let pres = &opened.presentation;
            let flow = pres
                .flow
                .as_deref()
                .ok_or_else(|| Error::new("DOCX テンプレートに本文フローがありません"))?;
            let plan = crate::binding_ir::docx::plan_apply_flow(flow, spec, &payload);
            let planned_fields = plan.fields.len();
            let (commands, applied_fields) = crate::binding_ir::docx::build_flow_apply_commands(
                flow,
                spec,
                &plan,
                None,
                allow_overwrite,
            )
            .map_err(Error::new)?;
            let mut doc = ibis_doc_model::Document::new(opened.presentation.clone());
            if !commands.is_empty() {
                doc.execute(commands)
                    .map_err(|e| Error::new(format!("DOCX 差し込み適用に失敗: {e:?}")))?;
            }
            let out_bytes = opened.source.save(doc.presentation(), SaveOptions::default())?;
            Ok(BindingTemplateFillResult {
                output_bytes: out_bytes,
                applied_fields,
                planned_fields,
                format: "docx",
            })
        }
        "xlsx" | "xlsm" => {
            let opened = crate::open(template_bytes.to_vec())?;
            let pres = &opened.presentation;
            let slide_id = spec
                .matcher
                .sheet
                .as_deref()
                .and_then(|name| {
                    pres.slides
                        .iter()
                        .find(|s| s.name.as_deref() == Some(name))
                        .map(|s| s.id)
                })
                .or_else(|| pres.slides.first().map(|s| s.id))
                .ok_or_else(|| Error::new("XLSX テンプレートにシートがありません"))?;
            let plan = crate::binding_ir::xlsx::plan_apply_sheet(pres, slide_id, spec, &payload);
            let planned_fields = plan.fields.len();
            let (cmd, applied_fields) = crate::binding_ir::xlsx::build_sheet_apply_command(
                pres,
                slide_id,
                spec,
                &plan,
                None,
                allow_overwrite,
            )
            .map_err(Error::new)?;
            let mut doc = ibis_doc_model::Document::new(opened.presentation.clone());
            doc.execute(vec![cmd])
                .map_err(|e| Error::new(format!("XLSX 差し込み適用に失敗: {e:?}")))?;
            let out_bytes = opened.source.save(doc.presentation(), SaveOptions::default())?;
            Ok(BindingTemplateFillResult {
                output_bytes: out_bytes,
                applied_fields,
                planned_fields,
                format: "xlsx",
            })
        }
        _ => Err(Error::new(format!(
            "未対応のテンプレート拡張子です（xlsx / docx / pdf を指定してください）: {template_path}"
        ))),
    }
}

