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
    let disclosure_metadata = fm.or_else(|| {
        crate::markdown::roundtrip::frontmatter_frame(trimmed)
            .map(|(metadata, _)| metadata)
            .filter(|metadata| crate::ai_disclosure::has_disclosure_declaration(metadata))
    });
    if let Some(metadata) = disclosure_metadata
        && let Err(issue) = crate::ai_disclosure::parse_frontmatter(metadata)
    {
        report.diagnostics.push(DesignSystemDiagnostic {
            code: "DS-GOV-AI-DISCLOSURE".into(),
            severity: LintSeverity::Error,
            message: format!("{} {}", issue.field, issue.message),
            suggestion: None,
        });
    }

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

/// Resolve a built-in or custom design system theme by name.
pub fn resolve_design_system_theme(
    design_system_name: &str,
    base_dir: Option<&Path>,
    system_design_systems_dir: Option<&Path>,
) -> Result<DesignSystemTheme, Error> {
    match crate::design_system::load(design_system_name, base_dir, system_design_systems_dir) {
        Ok(ds) => ds.theme(),
        Err(_) if crate::markdown::slide_layout::is_builtin_theme_name(design_system_name) => {
            Ok(crate::markdown::slide_layout::builtin_design_system_theme(design_system_name))
        }
        Err(err) => Err(err),
    }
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
    let theme = resolve_design_system_theme(design_system_name, base_dir, system_design_systems_dir)?;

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

fn srgb_to_linear(v: u8) -> f64 {
    let s = f64::from(v) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f64) -> u8 {
    let clamped = v.clamp(0.0, 1.0);
    let s = if clamped <= 0.0031308 {
        12.92 * clamped
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Simulate Protanopia (P型色覚) in linear sRGB (Viénot, Brettel & Mollon 1999).
pub fn simulate_protanopia(c: Rgb) -> Rgb {
    let (r, g, b) = (srgb_to_linear(c.r()), srgb_to_linear(c.g()), srgb_to_linear(c.b()));
    let nr = 0.152286 * r + 1.052583 * g - 0.204868 * b;
    let ng = 0.114503 * r + 0.786281 * g + 0.099216 * b;
    let nb = -0.003882 * r - 0.048116 * g + 1.051998 * b;
    Rgb::from_rgb(linear_to_srgb(nr), linear_to_srgb(ng), linear_to_srgb(nb))
}

/// Simulate Deuteranopia (D型色覚) in linear sRGB (Viénot, Brettel & Mollon 1999).
pub fn simulate_deuteranopia(c: Rgb) -> Rgb {
    let (r, g, b) = (srgb_to_linear(c.r()), srgb_to_linear(c.g()), srgb_to_linear(c.b()));
    let nr = 0.367322 * r + 0.860646 * g - 0.227968 * b;
    let ng = 0.280085 * r + 0.672501 * g + 0.047413 * b;
    let nb = -0.011820 * r + 0.042940 * g + 0.968881 * b;
    Rgb::from_rgb(linear_to_srgb(nr), linear_to_srgb(ng), linear_to_srgb(nb))
}

fn rgb_distance(a: Rgb, b: Rgb) -> f64 {
    let dr = f64::from(a.r()) - f64::from(b.r());
    let dg = f64::from(a.g()) - f64::from(b.g());
    let db = f64::from(a.b()) - f64::from(b.b());
    (dr * dr + dg * dg + db * db).sqrt()
}

/// Check Color Universal Design (CUD / WCAG 1.4.1) distinguishability of a theme's chart palette
/// under Protanopia (P型) and Deuteranopia (D型) colour vision deficiency.
pub fn lint_chart_palette_cud(theme: &DesignSystemTheme) -> Vec<DesignSystemDiagnostic> {
    let colors: &[Rgb] = &theme.chart_colors[..theme.chart_colors.len().min(6)];
    let mut confusable_pairs = Vec::new();
    for i in 0..colors.len() {
        for j in (i + 1)..colors.len() {
            let p_dist = rgb_distance(simulate_protanopia(colors[i]), simulate_protanopia(colors[j]));
            let d_dist = rgb_distance(simulate_deuteranopia(colors[i]), simulate_deuteranopia(colors[j]));
            if p_dist < 42.0 || d_dist < 42.0 {
                confusable_pairs.push(format!(
                    "系列{} (#{:06X}) × 系列{} (#{:06X})",
                    i + 1,
                    colors[i].0,
                    j + 1,
                    colors[j].0
                ));
            }
        }
    }
    if confusable_pairs.is_empty() {
        return Vec::new();
    }
    vec![DesignSystemDiagnostic {
        code: "DS-CUD-001".to_string(),
        severity: LintSeverity::Warning,
        message: format!(
            "グラフ系列パレットに P型・D型色覚で識別しにくい色の組み合わせがあります: {}",
            confusable_pairs.join("、")
        ),
        suggestion: Some(
            "カラーユニバーサルデザイン（WCAG 1.4.1）に配慮し、明度差を広げるか、データラベル・線種・マーカー形状を併用してください。"
                .to_string(),
        ),
    }]
}

/// Lint a PowerPoint [`ibis_doc_model::Presentation`] for WCAG 2.1 AA / DS-671-2 accessibility:
/// - Missing slide title (`DS-PPTX-001`, WCAG 2.4.2)
/// - Missing or placeholder image Alt Text (`DS-PPTX-002`, WCAG 1.1.1)
/// - Small slide text < 14pt (`DS-PPTX-003`)
/// - Table missing header row option (`DS-PPTX-004`, WCAG 1.3.1)
/// - Theme contrast & chart CUD checks when `theme` is provided
pub fn lint_presentation(
    presentation: &ibis_doc_model::Presentation,
    theme: Option<&DesignSystemTheme>,
    design_system_name: &str,
) -> DesignSystemLintReport {
    let mut diags = Vec::new();
    if let Some(t) = theme {
        diags.extend(lint_theme_contrast(t));
        diags.extend(lint_chart_palette_cud(t));
    }

    let mut missing_title_slides = Vec::new();
    let mut missing_alt_count = 0usize;
    let mut placeholder_alt_count = 0usize;
    let mut small_text_slides = BTreeSet::new();
    let mut table_no_header_count = 0usize;

    let slide_h = presentation.slide_size.height.max(1);

    for (idx, slide) in presentation.slides.iter().enumerate() {
        if slide.hidden {
            continue;
        }
        let slide_no = idx + 1;
        let mut has_title = false;

        for shape in &slide.shapes {
            if slide.hidden_shapes.contains(&shape.id) {
                continue;
            }
            if let Some(ph) = slide.placeholders.get(&shape.id)
                && matches!(ph.placeholder.normalized(), "title" | "ctrTitle")
                && shape
                    .text_body()
                    .is_some_and(|tb| !tb.text().trim().is_empty())
            {
                has_title = true;
            }

            if let Some(tb) = shape.text_body() {
                let text = tb.text();
                if !text.trim().is_empty() {
                    let top_ratio = shape.frame.y as f64 / slide_h as f64;
                    let is_chrome = top_ratio < 0.08 || top_ratio > 0.88;
                    for p in &tb.paragraphs {
                        for run in &p.runs {
                            let sz = run.style.font_size.unwrap_or(0);
                            if sz >= 2000 && top_ratio < 0.55 {
                                has_title = true;
                            }
                            if !is_chrome && sz > 0 && sz < 1400 && !run.text.trim().is_empty() {
                                small_text_slides.insert(slide_no);
                            }
                        }
                    }
                }
            }

            match &shape.kind {
                ibis_doc_model::ShapeKind::Picture(pic) if !pic.decorative => {
                    let alt = slide
                        .shape_alt_texts
                        .get(&shape.id)
                        .unwrap_or(&pic.alt_text);
                    let desc = alt.description.trim();
                    let title = alt.title.trim();
                    if desc.is_empty() && title.is_empty() {
                        missing_alt_count += 1;
                    } else {
                        let effective = if !desc.is_empty() { desc } else { title };
                        if is_placeholder_alt_text(effective) {
                            placeholder_alt_count += 1;
                        }
                    }
                }
                ibis_doc_model::ShapeKind::Table(tbl) if tbl.rows.len() >= 2 => {
                    if !tbl.style_options.first_row {
                        table_no_header_count += 1;
                    }
                }
                _ => {}
            }
        }

        if !has_title {
            missing_title_slides.push(slide_no.to_string());
        }
    }

    if !missing_title_slides.is_empty() {
        diags.push(DesignSystemDiagnostic {
            code: "DS-PPTX-001".to_string(),
            severity: LintSeverity::Warning,
            message: format!(
                "スライドタイトルが検出できないスライドがあります（スライド {}）。",
                missing_title_slides.join(", ")
            ),
            suggestion: Some(
                "WCAG 2.4.2（ページタイトル）準拠のため、各スライドに固有のタイトルを設定してください。"
                    .to_string(),
            ),
        });
    }
    if missing_alt_count > 0 || placeholder_alt_count > 0 {
        diags.push(DesignSystemDiagnostic {
            code: "DS-PPTX-002".to_string(),
            severity: LintSeverity::Warning,
            message: format!(
                "スライド画像の代替テキスト課題（未設定 {missing_alt_count} 件、ファイル名/番号のみ {placeholder_alt_count} 件）。"
            ),
            suggestion: Some(
                "非装飾画像には内容を説明する Alt Text を設定し、背景等の装飾画像には装飾フラグを設定してください（WCAG 1.1.1）。"
                    .to_string(),
            ),
        });
    }
    if !small_text_slides.is_empty() {
        let list: Vec<String> = small_text_slides.into_iter().map(|n| n.to_string()).collect();
        diags.push(DesignSystemDiagnostic {
            code: "DS-PPTX-003".to_string(),
            severity: LintSeverity::Info,
            message: format!(
                "14pt 未満の小さい文字が本文領域で使用されています（スライド {}）。",
                list.join(", ")
            ),
            suggestion: Some(
                "投影・画面共有時の視認性確保のため、本文は 14pt 以上（推奨 16〜18pt）にしてください。"
                    .to_string(),
            ),
        });
    }
    if table_no_header_count > 0 {
        diags.push(DesignSystemDiagnostic {
            code: "DS-PPTX-004".to_string(),
            severity: LintSeverity::Warning,
            message: format!(
                "先頭行見出し（firstRow）が未設定のスライド表が {table_no_header_count} 件あります。"
            ),
            suggestion: Some("表の見出し行を有効にしてください（WCAG 1.3.1）。".to_string()),
        });
    }

    DesignSystemLintReport::from_diagnostics(design_system_name, diags)
}

fn is_default_sheet_name(name: &str) -> bool {
    let trimmed = name.trim();
    if let Some(rest) = trimmed
        .strip_prefix("Sheet")
        .or_else(|| trimmed.strip_prefix("sheet"))
        .or_else(|| trimmed.strip_prefix("シート"))
    {
        return !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit());
    }
    false
}

/// Lint an Excel workbook [`ibis_doc_model::Presentation`] for WCAG 2.1 AA / DS-671-2 accessibility:
/// - Default/non-descriptive sheet tab names (`DS-XLSX-001`, WCAG 2.4.2)
/// - Merged cells breaking screen-reader navigation (`DS-XLSX-002`, WCAG 1.3.1)
/// - Multi-row data sheets lacking frozen header panes (`DS-XLSX-003`)
pub fn lint_workbook(
    presentation: &ibis_doc_model::Presentation,
    theme: Option<&DesignSystemTheme>,
    design_system_name: &str,
) -> DesignSystemLintReport {
    let mut diags = Vec::new();
    if let Some(t) = theme {
        diags.extend(lint_theme_contrast(t));
        diags.extend(lint_chart_palette_cud(t));
    }

    let mut default_named_sheets = Vec::new();
    let mut merged_sheets = Vec::new();
    let mut unfrozen_large_sheets = Vec::new();

    let mut inspect_sheet = |sheet_name: &str, sheet: &ibis_doc_model::Sheet| {
        if !sheet.merges.is_empty() {
            merged_sheets.push(format!("{sheet_name} ({}箇所)", sheet.merges.len()));
        }
        let max_row = sheet.cells.iter().map(|c| c.row).max().unwrap_or(0);
        if max_row >= 5 && sheet.frozen.is_none() {
            unfrozen_large_sheets.push(sheet_name.to_string());
        }
    };

    if let Some(wb) = presentation.workbook.as_ref() {
        for ws in &wb.sheets {
            if is_default_sheet_name(&ws.name) {
                default_named_sheets.push(ws.name.clone());
            }
            if let Some(hidden) = ws.hidden.as_deref() {
                inspect_sheet(&ws.name, hidden);
            }
        }
    }

    for slide in &presentation.slides {
        let name = slide.name.as_deref().unwrap_or("Sheet");
        if presentation.workbook.is_none() && is_default_sheet_name(name) {
            default_named_sheets.push(name.to_string());
        }
        for shape in &slide.shapes {
            if let ibis_doc_model::ShapeKind::Sheet(sheet) = &shape.kind {
                inspect_sheet(name, sheet);
            }
        }
    }

    if !default_named_sheets.is_empty() {
        diags.push(DesignSystemDiagnostic {
            code: "DS-XLSX-001".to_string(),
            severity: LintSeverity::Warning,
            message: format!(
                "既定名のままのシートがあります: {}",
                default_named_sheets.join(", ")
            ),
            suggestion: Some(
                "WCAG 2.4.2 / DS-671-2 準拠のため、シート内容を表す具体的な名称に変更してください。"
                    .to_string(),
            ),
        });
    }
    if !merged_sheets.is_empty() {
        diags.push(DesignSystemDiagnostic {
            code: "DS-XLSX-002".to_string(),
            severity: LintSeverity::Warning,
            message: format!(
                "セル結合を含むシートがあります: {}",
                merged_sheets.join("、")
            ),
            suggestion: Some(
                "機械判読性・スクリーンリーダーの行列読み上げを保つため、セル結合を解除し1セル1データの正規化表にしてください（WCAG 1.3.1 / 統計表作成指針）。"
                    .to_string(),
            ),
        });
    }
    if !unfrozen_large_sheets.is_empty() {
        diags.push(DesignSystemDiagnostic {
            code: "DS-XLSX-003".to_string(),
            severity: LintSeverity::Info,
            message: format!(
                "複数行データを持つシートで見出し行固定（ウィンドウ枠の固定）が未設定です: {}",
                unfrozen_large_sheets.join(", ")
            ),
            suggestion: Some("先頭見出し行を固定すると閲覧・画面拡大時の文脈把握が向上します。".to_string()),
        });
    }

    DesignSystemLintReport::from_diagnostics(design_system_name, diags)
}

/// Inject WCAG 1.1.1 SVG accessibility attributes (`role="img"`, `<title>`, and optional `<desc>`)
/// into a rendered SVG document if not already present.
pub fn inject_svg_accessibility(svg: &str, title: &str, description: Option<&str>) -> String {
    let title_trimmed = title.trim();
    if title_trimmed.is_empty() {
        return svg.to_string();
    }
    let Some(svg_start) = svg.find("<svg") else {
        return svg.to_string();
    };
    let Some(rel_end) = svg[svg_start..].find('>') else {
        return svg.to_string();
    };
    let open_end = svg_start + rel_end;
    let open_tag = &svg[svg_start..open_end];

    let escape_xml = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };

    let mut out = String::with_capacity(svg.len() + title_trimmed.len() + 96);
    out.push_str(&svg[..open_end]);
    if !open_tag.contains("role=") {
        out.push_str(r#" role="img""#);
    }
    if !open_tag.contains("aria-label=") {
        out.push_str(&format!(r#" aria-label="{}""#, escape_xml(title_trimmed)));
    }
    out.push('>');

    let body = &svg[open_end + 1..];
    if !body.contains("<title") {
        out.push_str(&format!("<title>{}</title>", escape_xml(title_trimmed)));
    }
    if let Some(desc) = description.map(str::trim).filter(|s| !s.is_empty())
        && !body.contains("<desc")
    {
        out.push_str(&format!("<desc>{}</desc>", escape_xml(desc)));
    }
    out.push_str(body);
    out
}

