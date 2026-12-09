// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Design-system conformance linting (WCAG 2.1 contrast, governance metadata,
//! heading hierarchy, alt text, font adherence) and non-destructive `.docx`
//! restyling / migration onto any built-in or custom design system.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use ibis_doc_model::{Block, FlowDocument, FlowRunKind, Rgb, VerticalMerge};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::design_system::DesignSystemTheme;

/// Severity level for design-system conformance diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LintSeverity {
    Error,
    Warning,
    Info,
}

/// Single diagnostic finding produced by design-system conformance linting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignSystemDiagnostic {
    pub code: String,
    pub severity: LintSeverity,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

/// Aggregated report returned by [`lint_flow_document`] and [`lint_markdown_document`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignSystemLintReport {
    pub design_system: String,
    pub diagnostics: Vec<DesignSystemDiagnostic>,
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
}

impl DesignSystemLintReport {
    pub fn from_diagnostics(
        design_system: impl Into<String>,
        diagnostics: Vec<DesignSystemDiagnostic>,
    ) -> Self {
        let mut errors = 0;
        let mut warnings = 0;
        let mut infos = 0;
        for d in &diagnostics {
            match d.severity {
                LintSeverity::Error => errors += 1,
                LintSeverity::Warning => warnings += 1,
                LintSeverity::Info => infos += 1,
            }
        }
        Self {
            design_system: design_system.into(),
            diagnostics,
            errors,
            warnings,
            infos,
        }
    }

    pub fn is_compliant(&self) -> bool {
        self.errors == 0
    }
}

/// Compute the W3C WCAG 2.1 / 2.2 contrast ratio between two sRGB colours (1.0 ..= 21.0).
pub fn wcag_contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn relative_luminance(c: Rgb) -> f64 {
    fn channel(v: u8) -> f64 {
        let s = f64::from(v) / 255.0;
        // WCAG 2.1 / 2.2 & IEC 61966-2-1 sRGB linearization threshold
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}

/// Check WCAG 2.1 AA contrast on a [`DesignSystemTheme`].
pub fn lint_theme_contrast(theme: &DesignSystemTheme) -> Vec<DesignSystemDiagnostic> {
    let mut out = Vec::new();
    let body_ratio = wcag_contrast_ratio(theme.text, theme.surface);
    if body_ratio < 4.5 {
        out.push(DesignSystemDiagnostic {
            code: "DS-WCAG-001".to_string(),
            severity: LintSeverity::Error,
            message: format!(
                "本文色 (#{:06X}) と背景色 (#{:06X}) のコントラスト比が {:.2}:1 で WCAG 2.1 AA 基準 (4.5:1) を下回っています。",
                theme.text.0, theme.surface.0, body_ratio
            ),
            suggestion: Some("本文色をより濃くするか、背景色を明るく調整してください。".to_string()),
        });
    }
    let primary_ratio = wcag_contrast_ratio(theme.primary, theme.surface);
    if primary_ratio < 3.0 {
        out.push(DesignSystemDiagnostic {
            code: "DS-WCAG-002".to_string(),
            severity: LintSeverity::Error,
            message: format!(
                "プライマリ見出し色 (#{:06X}) と背景色 (#{:06X}) のコントラスト比が {:.2}:1 で WCAG 2.1 AA 大文字基準 (3.0:1) を下回っています。",
                theme.primary.0, theme.surface.0, primary_ratio
            ),
            suggestion: Some("見出し色の明度を下げて 4.5:1 以上（最低 3.0:1）を確保してください。".to_string()),
        });
    } else if primary_ratio < 4.5 {
        out.push(DesignSystemDiagnostic {
            code: "DS-WCAG-002".to_string(),
            severity: LintSeverity::Warning,
            message: format!(
                "プライマリ色 (#{:06X}) と背景色 (#{:06X}) のコントラスト比が {:.2}:1 です。小見出し（H3〜H5）や通常サイズ文字では WCAG 2.1 AA (4.5:1) を満たしません。",
                theme.primary.0, theme.surface.0, primary_ratio
            ),
            suggestion: Some("小見出し・リンクにも使うプライマリ色は 4.5:1 以上を推奨します。".to_string()),
        });
    }

    for (label, color) in [
        ("info", theme.semantic.info),
        ("success", theme.semantic.success),
        ("warning", theme.semantic.warning),
        ("danger", theme.semantic.danger),
    ] {
        let ratio = wcag_contrast_ratio(color, theme.surface);
        if ratio < 4.5 {
            out.push(DesignSystemDiagnostic {
                code: "DS-WCAG-003".to_string(),
                severity: LintSeverity::Warning,
                message: format!(
                    "セマンティック色 `{label}` (#{:06X}) と背景色 (#{:06X}) のコントラスト比が {:.2}:1 で WCAG 2.1 AA (4.5:1) を下回っています。",
                    color.0, theme.surface.0, ratio
                ),
                suggestion: Some(format!("`colors.{label}` の明度を下げて 4.5:1 以上を確保してください。")),
            });
        }
    }
    out
}

fn is_placeholder_alt_text(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "image" | "img" | "photo" | "picture" | "figure" | "graphic" | "画像" | "写真" | "図" | "イラスト"
    ) {
        return true;
    }
    // Raw image filename used as alt text (e.g. `IMG_001.jpg`, `screenshot.png`)
    let has_img_ext = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".bmp"]
        .iter()
        .any(|ext| lower.ends_with(ext));
    if has_img_ext && !trimmed.contains(char::is_whitespace) {
        return true;
    }
    // Bare figure number like "図1" or "図 2"
    if let Some(rest) = trimmed.strip_prefix('図') {
        let r = rest.trim();
        if !r.is_empty() && r.chars().all(|c| c.is_ascii_digit() || ('０'..='９').contains(&c)) {
            return true;
        }
    }
    false
}

fn is_ambiguous_link_text(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return true;
    }
    matches!(
        lower.as_str(),
        "here"
            | "click here"
            | "link"
            | "more"
            | "read more"
            | "details"
            | "こちら"
            | "ここ"
            | "クリック"
            | "ここをクリック"
            | "詳細"
            | "詳細はこちら"
            | "リンク"
            | "もっと見る"
    )
}

/// Lint a [`FlowDocument`] against a [`DesignSystemTheme`] and WCAG 2.1 AA / DS-671-2 rules:
/// - WCAG 2.1 contrast (`DS-WCAG-001`..`DS-WCAG-003`)
/// - Heading hierarchy (`DS-STR-001`, `DS-STR-002`)
/// - Image alt text presence & quality (`DS-A11Y-001`, `DS-A11Y-002`)
/// - Link text clarity & non-color distinguishability (`DS-A11Y-003`, `DS-A11Y-004`)
/// - Table header row & merged-cell complexity (`DS-A11Y-005`)
/// - Consecutive empty spacer paragraphs (`DS-A11Y-006`)
/// - Explicit run font deviations (`DS-FONT-001`)
pub fn lint_flow_document(
    doc: &FlowDocument,
    theme: &DesignSystemTheme,
    design_system_name: &str,
) -> DesignSystemLintReport {
    let mut diags = lint_theme_contrast(theme);

    let mut allowed_fonts: BTreeSet<String> = BTreeSet::new();
    for f in [
        theme.body_font.as_deref(),
        theme.heading_font.as_deref(),
        theme.east_asian_font.as_deref(),
        Some("Consolas"),
        Some("Courier New"),
        Some("Noto Sans Mono"),
        Some("Menlo"),
    ]
    .into_iter()
    .flatten()
    {
        allowed_fonts.insert(f.to_ascii_lowercase());
    }

    let mut prev_heading_level: Option<u8> = None;
    let mut in_cover = false;
    let mut in_toc = false;
    let mut missing_alt_count = 0usize;
    let mut placeholder_alt_count = 0usize;
    let mut ambiguous_link_samples: Vec<String> = Vec::new();
    let mut non_underlined_link_count = 0usize;
    let mut table_missing_header_count = 0usize;
    let mut table_merged_cell_count = 0usize;
    let mut consecutive_empty_paras = 0usize;
    let mut empty_spacer_groups = 0usize;
    let mut foreign_fonts: BTreeSet<String> = BTreeSet::new();

    for block in &doc.body {
        match block {
            Block::Paragraph(p) => {
                if p.bookmarks.iter().any(|b| b == "_sorane_cover_start") {
                    in_cover = true;
                }
                if p.field_start
                    .as_deref()
                    .is_some_and(|f| f.trim_start().starts_with("TOC"))
                {
                    in_toc = true;
                }
                if !in_cover {
                    let is_toc_chrome = in_toc
                        || p.bookmarks
                            .iter()
                            .any(|b| b == "_sorane_toc_heading" || b == "_sorane_toc_break");
                    let has_non_text_visual = p.runs.iter().any(|r| {
                        matches!(
                            r.kind,
                            FlowRunKind::Picture { .. }
                                | FlowRunKind::Shape(_)
                                | FlowRunKind::PageBreak
                                | FlowRunKind::ColumnBreak
                        )
                    });
                    if !is_toc_chrome && !has_non_text_visual && p.text().trim().is_empty() {
                        consecutive_empty_paras += 1;
                        if consecutive_empty_paras == 2 {
                            empty_spacer_groups += 1;
                        }
                    } else {
                        consecutive_empty_paras = 0;
                    }

                    // Heading hierarchy checks (starting level + skips e.g. H1 -> H3)
                    if let Some(level) = p
                        .style
                        .as_deref()
                        .and_then(|s| s.strip_prefix("Heading").or_else(|| s.strip_prefix("heading ")))
                        .and_then(|n| n.trim().parse::<u8>().ok())
                        .filter(|&l| (1..=6).contains(&l))
                    {
                        if prev_heading_level.is_none() && level > 1 {
                            diags.push(DesignSystemDiagnostic {
                                code: "DS-STR-002".to_string(),
                                severity: LintSeverity::Warning,
                                message: format!(
                                    "本文の最初の見出しが H1 ではなく H{level}（「{}」）から始まっています。",
                                    p.text().trim()
                                ),
                                suggestion: Some("文書構造（WCAG 1.3.1）を明確にするため、本文の章見出しは H1 から開始してください。".to_string()),
                            });
                        } else if let Some(prev) = prev_heading_level
                            && level > prev + 1
                        {
                            diags.push(DesignSystemDiagnostic {
                                code: "DS-STR-001".to_string(),
                                severity: LintSeverity::Warning,
                                message: format!(
                                    "見出し階層が H{prev} から H{level} へ飛んでいます（「{}」）。",
                                    p.text().trim()
                                ),
                                suggestion: Some(format!("H{} を経由する見出し構造に整理してください。", prev + 1)),
                            });
                        }
                        prev_heading_level = Some(level);
                    }

                    // Image alt text, link accessibility, and explicit font deviation checks
                    for run in &p.runs {
                        if let FlowRunKind::Picture { look, .. } = &run.kind
                            && !look.decorative
                        {
                            let alt_desc = look.alt_text.description.trim();
                            let alt_title = look.alt_text.title.trim();
                            if alt_desc.is_empty() && alt_title.is_empty() {
                                missing_alt_count += 1;
                            } else {
                                let effective_alt = if !alt_desc.is_empty() { alt_desc } else { alt_title };
                                if is_placeholder_alt_text(effective_alt) {
                                    placeholder_alt_count += 1;
                                }
                            }
                        }
                        if run.link.is_some() && !in_toc {
                            if let FlowRunKind::Text(ref label) = run.kind {
                                if is_ambiguous_link_text(label) && ambiguous_link_samples.len() < 3 {
                                    ambiguous_link_samples.push(label.trim().to_string());
                                }
                            }
                            if !run.style.underline && run.format.underline != Some(true) {
                                non_underlined_link_count += 1;
                            }
                        }
                        if let Some(font) = run.format.font.as_deref()
                            && !allowed_fonts.is_empty()
                            && !allowed_fonts.contains(&font.to_ascii_lowercase())
                        {
                            foreign_fonts.insert(font.to_string());
                        }
                    }
                }
                if p.field_end {
                    in_toc = false;
                }
                if p.bookmarks.iter().any(|b| b == "_sorane_cover_end") {
                    in_cover = false;
                }
            }
            Block::Table(table) => {
                consecutive_empty_paras = 0;
                if !in_cover && table.rows.len() >= 2 {
                    if !table.rows[0].header {
                        table_missing_header_count += 1;
                    }
                    let has_merge = table.rows.iter().any(|row| {
                        row.cells
                            .iter()
                            .any(|cell| cell.span > 1 || cell.merge != VerticalMerge::None)
                    });
                    if has_merge {
                        table_merged_cell_count += 1;
                    }
                }
            }
        }
    }

    if missing_alt_count > 0 {
        diags.push(DesignSystemDiagnostic {
            code: "DS-A11Y-001".to_string(),
            severity: LintSeverity::Warning,
            message: format!(
                "本文中の画像 {missing_alt_count} 件に代替テキスト（Alt Text）が設定されていません。"
            ),
            suggestion: Some("アクセシビリティ確保（WCAG 1.1.1）のため `![説明文](image.png)` の形式で代替テキストを記述してください。".to_string()),
        });
    }

    if placeholder_alt_count > 0 {
        diags.push(DesignSystemDiagnostic {
            code: "DS-A11Y-002".to_string(),
            severity: LintSeverity::Warning,
            message: format!(
                "代替テキストがファイル名や番号のみ（例: `image.png`, `図1`）の画像が {placeholder_alt_count} 件あります。"
            ),
            suggestion: Some("画像が伝える意味や要点を具体的に説明する代替テキストへ書き換えてください（WCAG 1.1.1 / DS-671-2）。".to_string()),
        });
    }

    if !ambiguous_link_samples.is_empty() {
        diags.push(DesignSystemDiagnostic {
            code: "DS-A11Y-003".to_string(),
            severity: LintSeverity::Warning,
            message: format!(
                "リンク先の内容が分かりにくいリンク文言または生 URL が含まれています: {}",
                ambiguous_link_samples.join(", ")
            ),
            suggestion: Some("「こちら」「詳細」や生 URL ではなく、遷移先の内容が分かるリンク文言にしてください（WCAG 2.4.4 / DS-671-2）。".to_string()),
        });
    }

    if non_underlined_link_count > 0 {
        diags.push(DesignSystemDiagnostic {
            code: "DS-A11Y-004".to_string(),
            severity: LintSeverity::Warning,
            message: format!(
                "下線のないリンクが {non_underlined_link_count} 件あり、色のみでリンクを区別している可能性があります。"
            ),
            suggestion: Some("色覚特性に配慮し、リンクには下線などの視覚的手がかりを併用してください（WCAG 1.4.1）。".to_string()),
        });
    }

    if table_missing_header_count > 0 || table_merged_cell_count > 0 {
        let mut parts = Vec::new();
        if table_missing_header_count > 0 {
            parts.push(format!("見出し行（tblHeader）未設定 {table_missing_header_count} 件"));
        }
        if table_merged_cell_count > 0 {
            parts.push(format!("セル結合を含む複雑な表 {table_merged_cell_count} 件"));
        }
        diags.push(DesignSystemDiagnostic {
            code: "DS-A11Y-005".to_string(),
            severity: LintSeverity::Warning,
            message: format!("表のアクセシビリティ課題が検出されました（{}）。", parts.join("、")),
            suggestion: Some("データ表には先頭見出し行を設定し、読み上げ順序が破綻するセル結合は極力避けてください（WCAG 1.3.1 / DS-671-2）。".to_string()),
        });
    }

    if empty_spacer_groups > 0 {
        diags.push(DesignSystemDiagnostic {
            code: "DS-A11Y-006".to_string(),
            severity: LintSeverity::Info,
            message: format!(
                "余白調整目的とみられる連続した空段落が {empty_spacer_groups} 箇所あります。"
            ),
            suggestion: Some("スクリーンリーダーが「空白」と読み上げるのを防ぐため、空行ではなく段落前後余白でレイアウトしてください（DS-671-2）。".to_string()),
        });
    }

    if !foreign_fonts.is_empty() {
        let list: Vec<String> = foreign_fonts.into_iter().collect();
        diags.push(DesignSystemDiagnostic {
            code: "DS-FONT-001".to_string(),
            severity: LintSeverity::Info,
            message: format!(
                "デザインシステム規定外のフォントが直接指定されています: {}",
                list.join(", ")
            ),
            suggestion: Some("デザインシステムの既定フォントへ統一してください。".to_string()),
        });
    }

    DesignSystemLintReport::from_diagnostics(design_system_name, diags)
}

/// Lint a Markdown document (frontmatter governance & WCAG metadata + rendered FlowDocument checks).
pub fn lint_markdown_document(
    markdown: &str,
    base_dir: Option<&Path>,
    system_design_systems_dir: Option<&Path>,
) -> Result<DesignSystemLintReport, Error> {
    let trimmed = markdown.trim_start_matches('\u{feff}').trim_start_matches(['\n', '\r']);
    let fm = crate::markdown::roundtrip::document_frontmatter(trimmed).map(|f| f.metadata);

    let mut ds_name: Option<String> = None;
    let mut is_draft = false;
    let mut has_sensitivity = false;
    let mut has_normative = false;
    let mut has_doc_template_or_number = false;
    let mut has_date = false;
    let mut has_org = false;
    let mut has_title = false;
    let mut has_lang = false;

    if let Some(meta) = fm {
        for raw_line in meta.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || raw_line.starts_with(char::is_whitespace) {
                continue;
            }
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim().to_ascii_lowercase().replace('-', "_");
                let val = v.trim().trim_matches(['"', '\'']);
                if val.is_empty() {
                    continue;
                }
                match key.as_str() {
                    "design_system" => ds_name = Some(val.to_string()),
                    "title" => has_title = true,
                    "lang" | "language" | "言語" => has_lang = true,
                    "doc_template" | "document_template" | "template" | "ds_number" | "doc_number" | "document_id" | "文書番号" => {
                        has_doc_template_or_number = true;
                    }
                    "normative_status" | "conformance" | "document_status" | "normative" | "位置づけ" => {
                        has_normative = true;
                    }
                    "date" | "published_date" | "issue_date" | "発行日" => has_date = true,
                    "organization" | "publisher" | "author" | "creator" | "発行組織" => has_org = true,
                    "draft" => {
                        if matches!(val.to_ascii_lowercase().as_str(), "true" | "yes" | "1") {
                            is_draft = true;
                        }
                    }
                    "status" | "stage" | "ステータス" => {
                        let low = val.to_ascii_lowercase();
                        if low.contains("draft") || low.contains("ドラフト") || low.contains("素案") || low.contains("検討中") {
                            is_draft = true;
                        }
                    }
                    "sensitivity" | "confidentiality" | "classification" | "security_classification" | "機密区分" | "秘密度" => {
                        has_sensitivity = true;
                    }
                    _ => {}
                }
            }
        }
    }

    let resolved_name = ds_name.clone().unwrap_or_else(|| "dads".to_string());
    let theme = match crate::design_system::load(&resolved_name, base_dir, system_design_systems_dir) {
        Ok(ds) => ds.theme()?,
        Err(_) if crate::markdown::slide_layout::is_builtin_theme_name(&resolved_name) => {
            crate::markdown::slide_layout::builtin_design_system_theme(&resolved_name)
        }
        Err(err) => return Err(err),
    };

    let opened = crate::markdown::open_markdown_with_design_system_dirs(
        markdown.as_bytes().to_vec(),
        base_dir,
        system_design_systems_dir,
    )?;
    let flow = opened
        .presentation
        .flow
        .as_ref()
        .ok_or_else(|| Error::new("Markdown 文書の解析に失敗しました"))?;

    let mut report = lint_flow_document(flow, &theme, &resolved_name);

    // Governance & WCAG document metadata rules on frontmatter
    if has_doc_template_or_number && !has_title {
        report.diagnostics.push(DesignSystemDiagnostic {
            code: "DS-A11Y-007".to_string(),
            severity: LintSeverity::Warning,
            message: "文書タイトル（`title`）がフロントマターに未指定です。".to_string(),
            suggestion: Some("WCAG 2.4.2（ページタイトル）および PDF/UA 準拠のため `title` を明示してください。".to_string()),
        });
    }
    if has_doc_template_or_number && !has_lang {
        report.diagnostics.push(DesignSystemDiagnostic {
            code: "DS-A11Y-008".to_string(),
            severity: LintSeverity::Info,
            message: "文書言語（`lang`）がフロントマターに未指定です。".to_string(),
            suggestion: Some("WCAG 3.1.1（ページの言語）準拠のため `lang: ja-JP` 等を明示することを推奨します。".to_string()),
        });
    }
    if is_draft && !has_sensitivity {
        report.diagnostics.push(DesignSystemDiagnostic {
            code: "DS-GOV-001".to_string(),
            severity: LintSeverity::Warning,
            message: "ドラフト文書ですが `sensitivity`（機密区分）が指定されていません。".to_string(),
            suggestion: Some("外部流出防止のため `sensitivity: internal` または `confidential` を明示してください。".to_string()),
        });
    }
    if has_doc_template_or_number && !has_normative {
        report.diagnostics.push(DesignSystemDiagnostic {
            code: "DS-GOV-002".to_string(),
            severity: LintSeverity::Warning,
            message: "ガイドライン文書に `normative_status`（Normative / Informative）が未指定です。".to_string(),
            suggestion: Some("文書の規範性を明確にするため `normative_status: Informative` または `Normative` を追加してください。".to_string()),
        });
    }
    if has_doc_template_or_number && (!has_date || !has_org) {
        report.diagnostics.push(DesignSystemDiagnostic {
            code: "DS-GOV-003".to_string(),
            severity: LintSeverity::Info,
            message: "表紙メタデータの発行日（`date`）または発行組織（`organization`）が未指定です。".to_string(),
            suggestion: Some("公開版・配布版では `date` と `organization` の記載を推奨します。".to_string()),
        });
    }

    Ok(DesignSystemLintReport::from_diagnostics(
        resolved_name,
        report.diagnostics,
    ))
}

/// Options controlling [`restyle_docx_with_design_system`].
#[derive(Clone, Debug, Default)]
pub struct RestyleOptions {
    /// When `true`, clears direct run font/colour overrides on body paragraphs so the
    /// target design system's typography and palette apply uniformly.
    pub reset_direct_run_formatting: bool,
}

/// Summary returned by [`restyle_docx_with_design_system`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestyleReport {
    pub design_system: String,
    pub tables_restyled: usize,
    pub runs_reset: usize,
}

/// Non-destructively restyle an existing `.docx` package with a built-in or custom design system.
///
/// Updates OOXML theme colours & fonts, `Normal` / `Heading1`..`Heading6` styles (including
/// profile-driven heading rules & margins), and table visual styling while preserving body content.
pub fn restyle_docx_with_design_system(
    docx_bytes: &[u8],
    design_system_name: &str,
    base_dir: Option<&Path>,
    system_design_systems_dir: Option<&Path>,
    options: &RestyleOptions,
) -> Result<(Vec<u8>, RestyleReport), Error> {
    let theme = match crate::design_system::load(design_system_name, base_dir, system_design_systems_dir) {
        Ok(ds) => ds.theme()?,
        Err(_) if crate::markdown::slide_layout::is_builtin_theme_name(design_system_name) => {
            crate::markdown::slide_layout::builtin_design_system_theme(design_system_name)
        }
        Err(err) => return Err(err),
    };

    let mut opened = crate::save::open(docx_bytes.to_vec())?;
    opened.presentation.theme_colors = theme.theme_colors.clone();
    opened.presentation.theme_fonts = Some(theme.theme_fonts.clone());

    let flow_arc = opened
        .presentation
        .flow
        .as_mut()
        .ok_or_else(|| Error::new("入力ファイルは Word 文書 (.docx) ではありません"))?;
    let flow = Arc::make_mut(flow_arc);

    let (tables_restyled, runs_reset) = crate::markdown::restyle_flow_document_with_theme(
        flow,
        &theme,
        options.reset_direct_run_formatting,
    );

    let out_bytes = opened
        .source
        .save(&opened.presentation, Default::default())?;
    Ok((
        out_bytes,
        RestyleReport {
            design_system: design_system_name.to_string(),
            tables_restyled,
            runs_reset,
        },
    ))
}
