// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Integration bridge between `soraneDocs` and crates.io `sorane-mark`.
//!
//! Keeps OOXML roundtrip paths isolated while sharing:
//! 1. Direct Markdown -> HTML / Sites-compatible standalone rendering (`render_markdown_to_html`).
//! 2. Unified publication edition selection (`select_publication_markdown` & `preprocess_publication_edition`).
//! 3. SVG-only fence delegation (`render_svg_fence`) with lossless `__sorane_mark__` roundtrip.

use std::fmt::Write as _;
use std::path::Path;

#[cfg(not(target_family = "wasm"))]
use sorane_mark::ThemeTokenSource;
use sorane_mark::{
    Audience, CriticMarkup, Diagnostic, Heading, HeadingIds, ManualProfile, Metadata, RenderOptions,
    Theme, render, render_fence_svg, render_fence_svg_with_theme, render_with_theme, select_body,
};

pub(super) const MARKER: &str = "__sorane_mark__";

/// Options for rendering a Markdown manuscript directly to standalone HTML via `sorane-mark`.
#[derive(Clone, Debug)]
pub struct MarkdownHtmlOptions<'a> {
    pub title: Option<&'a str>,
    pub base_dir: Option<&'a Path>,
    pub system_design_systems_dir: Option<&'a Path>,
    pub audience: Option<Audience>,
    pub manual_profile: Option<ManualProfile>,
    pub critic_markup: CriticMarkup,
}

impl Default for MarkdownHtmlOptions<'_> {
    fn default() -> Self {
        Self {
            title: None,
            base_dir: None,
            system_design_systems_dir: None,
            audience: None,
            manual_profile: None,
            critic_markup: CriticMarkup::Accept,
        }
    }
}

/// Output of direct Markdown -> HTML rendering via `sorane-mark`.
#[derive(Clone, Debug)]
pub struct MarkdownHtmlOutput {
    pub html: String,
    pub fragment: String,
    pub headings: Vec<Heading>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Render Markdown directly to a standalone HTML5 page using `sorane-mark` (`HeadingIds::Docs`).
///
/// Resolves `design_system` front matter (`tokens.yaml`) when present and embeds
/// `sorane_mark::BASE_CSS` plus the optional scoped theme stylesheet.
pub fn render_markdown_to_html(
    source: &str,
    opts: &MarkdownHtmlOptions<'_>,
) -> Result<MarkdownHtmlOutput, crate::Error> {
    let render_opts = RenderOptions {
        heading_ids: HeadingIds::Docs,
        audience: opts.audience,
        manual_profile: opts.manual_profile,
        critic_markup: opts.critic_markup,
        ..RenderOptions::default()
    };

    let theme = load_theme_for_source(source, opts.base_dir, opts.system_design_systems_dir);
    let (doc, theme_css) = match theme.as_ref() {
        Some(t) => {
            let themed = render_with_theme(source, &render_opts, t)
                .map_err(|e| crate::Error::new(e.to_string()))?;
            (themed.document, Some(themed.stylesheet.css))
        }
        None => {
            let doc =
                render(source, &render_opts).map_err(|e| crate::Error::new(e.to_string()))?;
            (doc, None)
        }
    };

    let lang = infer_html_lang(source, doc.metadata.as_ref());
    let title = doc
        .metadata
        .as_ref()
        .and_then(|m| m.values.get("title"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| doc.headings.first().map(|h| h.text.clone()))
        .or_else(|| opts.title.map(str::to_owned))
        .unwrap_or_else(|| "Document".to_owned());

    let mut page = String::with_capacity(doc.html.len() + sorane_mark::BASE_CSS.len() + 512);
    let _ = write!(
        page,
        "<!DOCTYPE html>\n<html lang=\"{}\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{}</title>\n<style>\n{}\n</style>\n",
        escape_html(&lang),
        escape_html(&title),
        sorane_mark::BASE_CSS,
    );
    if let Some(css) = theme_css.as_deref()
        && !css.trim().is_empty()
    {
        let _ = write!(page, "<style>\n{css}\n</style>\n");
    }
    let _ = write!(
        page,
        "</head>\n<body>\n<main class=\"sorane-mark\">\n{}\n</main>\n</body>\n</html>\n",
        doc.html
    );

    Ok(MarkdownHtmlOutput {
        html: page,
        fragment: doc.html,
        headings: doc.headings,
        diagnostics: doc.diagnostics,
    })
}

/// Convenience helper for CLI / file HTML export of plain Markdown manuscripts.
pub fn export_markdown_to_html(
    source: &str,
    base_dir: Option<&Path>,
    fallback_title: Option<&str>,
) -> Result<String, crate::Error> {
    let out = render_markdown_to_html(
        source,
        &MarkdownHtmlOptions {
            title: fallback_title,
            base_dir,
            ..MarkdownHtmlOptions::default()
        },
    )?;
    Ok(out.html)
}

#[cfg(not(target_family = "wasm"))]
fn read_bounded_token_file(path: &Path) -> Option<String> {
    const MAX_TOKEN_FILE_BYTES: u64 = 2 * 1024 * 1024;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_TOKEN_FILE_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

#[cfg(not(target_family = "wasm"))]
fn parse_theme_in_dir(raw: &str, dir: Option<&Path>) -> Option<Theme> {
    if let Ok(theme) = Theme::from_yaml(raw) {
        return Some(theme);
    }
    let folder = dir?;
    let css_path = folder.join("tokens.css");
    if let Some(css) = read_bounded_token_file(&css_path)
        && let Ok(theme) = Theme::from_yaml_with_tokens(raw, Some(ThemeTokenSource::Css(&css)))
    {
        return Some(theme);
    }
    let dtcg_path = folder.join("tokens.json");
    if let Some(json) = read_bounded_token_file(&dtcg_path)
        && let Ok(theme) = Theme::from_yaml_with_tokens(raw, Some(ThemeTokenSource::Dtcg(&json)))
    {
        return Some(theme);
    }
    None
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn load_theme_for_source(
    source: &str,
    base_dir: Option<&Path>,
    system_design_systems_dir: Option<&Path>,
) -> Option<Theme> {
    let trimmed = source.strip_prefix('\u{feff}').unwrap_or(source);
    let trimmed = trimmed.trim_start_matches(['\n', '\r']);
    let fm = super::roundtrip::document_frontmatter(trimmed)
        .filter(|frame| !frame.damaged)
        .map(|frame| frame.metadata)?;
    let ds_name = super::extract_design_system_name(fm)?;
    let trimmed_name = ds_name.trim();
    if trimmed_name.ends_with(".yaml") || trimmed_name.ends_with(".yml") {
        let rel = trimmed_name.trim_start_matches("./");
        let rel_path = Path::new(rel);
        if !rel_path.is_absolute()
            && !rel_path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            && let Some(base) = base_dir
        {
            let full = base.join(rel_path);
            if let Ok(raw) = std::fs::read_to_string(&full)
                && let Some(theme) = parse_theme_in_dir(&raw, full.parent())
            {
                return Some(theme);
            }
        }
    }
    let (dir, _) =
        crate::design_system::resolve_dir(trimmed_name, base_dir, system_design_systems_dir)
            .ok()?;
    let tokens_path = dir.join(crate::design_system::TOKENS_FILE_NAME);
    let raw = std::fs::read_to_string(&tokens_path).ok()?;
    parse_theme_in_dir(&raw, Some(dir.as_path()))
}

#[cfg(target_family = "wasm")]
pub(super) fn load_theme_for_source(
    _source: &str,
    _base_dir: Option<&Path>,
    _system_design_systems_dir: Option<&Path>,
) -> Option<Theme> {
    None
}

fn infer_html_lang(source: &str, metadata: Option<&Metadata>) -> String {
    if let Some(lang) = metadata
        .and_then(|m| m.values.get("lang"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return lang.to_owned();
    }
    if source.chars().any(is_japanese_char) {
        "ja".to_owned()
    } else {
        "en".to_owned()
    }
}

fn is_japanese_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{3040}'..='\u{309F}'
            | '\u{30A0}'..='\u{30FF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{3400}'..='\u{4DBF}'
    )
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

// ============================================================================
// Step 2: Publication edition preprocessing (`select_body`)
// ============================================================================

/// Select a publication edition (`audience`, `manual_profile`, `critic_markup`, `vars:` expansion)
/// via `sorane_mark::select_body` while preserving the original front matter block verbatim.
pub fn select_publication_markdown(
    source: &str,
    audience: Option<Audience>,
    manual_profile: Option<ManualProfile>,
    critic_markup: CriticMarkup,
) -> Result<String, crate::Error> {
    let opts = RenderOptions {
        heading_ids: HeadingIds::Docs,
        audience,
        manual_profile,
        critic_markup,
        ..RenderOptions::default()
    };
    let selected = select_body(source, &opts).map_err(|e| crate::Error::new(e.to_string()))?;
    let prefix = frontmatter_prefix(source);
    if prefix.is_empty() {
        Ok(selected.text.into_owned())
    } else {
        let mut out = String::with_capacity(prefix.len() + selected.text.len() + 1);
        out.push_str(prefix);
        if !prefix.ends_with('\n') && !selected.text.starts_with('\n') {
            out.push('\n');
        }
        out.push_str(&selected.text);
        Ok(out)
    }
}

fn frontmatter_prefix(source: &str) -> &str {
    let after_bom = source.strip_prefix('\u{feff}').unwrap_or(source);
    let (delim, rest) = if let Some(r) = after_bom.strip_prefix("---\n") {
        ("---", r)
    } else if let Some(r) = after_bom.strip_prefix("---\r\n") {
        ("---", r)
    } else if let Some(r) = after_bom.strip_prefix("+++\n") {
        ("+++", r)
    } else if let Some(r) = after_bom.strip_prefix("+++\r\n") {
        ("+++", r)
    } else {
        return "";
    };

    let mut offset = 0usize;
    for line in rest.split_inclusive('\n') {
        offset += line.len();
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == delim || (delim == "---" && trimmed == "...") {
            let prefix_len = source.len() - rest.len() + offset;
            return &source[..prefix_len];
        }
    }
    ""
}

fn docs_edition_from_frontmatter(raw_text: &str) -> (Audience, ManualProfile) {
    let audience = match super::extract_simple_frontmatter_str(raw_text, "audience")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("external" | "public" | "client" | "customer" | "社外" | "公開") => Audience::External,
        _ => Audience::Internal,
    };
    let manual_profile = match super::extract_simple_frontmatter_str(raw_text, "manual_profile")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("student" | "learner") => ManualProfile::Student,
        _ => ManualProfile::Instructor,
    };
    (audience, manual_profile)
}

/// Preprocess publication controls (`:::handout`, `:::doc-only`, `:::notes`, `:::speaker-notes`,
/// `:::internal-only`, `:::redacted`, `[redacted: ...]`, `:::instructor-only`, `:::answer`, and
/// `vars:` substitution) for DOCX / PPTX ingestion via `sorane_mark::select_body` with
/// `CriticMarkup::Preserve`.
///
/// Preserves authoring-mode callouts (`:::internal-only` under `Internal`, `:::answer` /
/// `:::instructor-only` under `Instructor`) for `security_blocks.rs` and `oss_manual.rs`
/// unless external/student redaction is active. Falls back to `None` when strict YAML parsing
/// fails so legacy inputs retain their fallback path.
pub(super) fn preprocess_publication_edition(raw_text: &str) -> Option<String> {
    let has_publication = raw_text.contains(":::handout")
        || raw_text.contains("::: handout")
        || raw_text.contains(":::doc-only")
        || raw_text.contains(":::notes")
        || raw_text.contains("::: notes")
        || raw_text.contains(":::speaker-notes")
        || raw_text.contains(":::internal-only")
        || raw_text.contains(":::redacted")
        || raw_text.contains("[redacted:")
        || raw_text.contains(":::instructor-only")
        || raw_text.contains(":::answer")
        || raw_text.contains("vars:");
    if !has_publication {
        return None;
    }

    let (audience, manual_profile) = docs_edition_from_frontmatter(raw_text);
    // Authoring mode expects `security_blocks.rs` / `oss_manual.rs` to turn `:::internal-only`,
    // `:::answer`, and `:::instructor-only` into styled callouts rather than plain unwrapped prose.
    let needs_authoring_internal =
        audience == Audience::Internal && raw_text.contains(":::internal-only");
    let needs_authoring_training = manual_profile == ManualProfile::Instructor
        && (raw_text.contains(":::answer") || raw_text.contains(":::instructor-only"));
    if needs_authoring_internal || needs_authoring_training {
        return None;
    }

    let selected = select_publication_markdown(
        raw_text,
        Some(audience),
        Some(manual_profile),
        CriticMarkup::Preserve,
    )
    .ok()?;
    (selected != raw_text).then_some(selected)
}

// ============================================================================
// Step 3: SVG-only fence delegation (`render_fence_svg`)
// ============================================================================

pub(super) fn source_parts(alt: &ibis_doc_model::AltText) -> Option<(&str, &str)> {
    let (info, source) = alt.description.split_once('\n')?;
    (alt.title == MARKER && !info.trim().is_empty()).then_some((info, source))
}

/// Fences newly handled (or delegated in `diagram` mode) via `sorane_mark::render_fence_svg`.
/// Never intercepts OOXML-native fences (`math`, `chart`, `mermaid`, `plantuml`, `bpmn`,
/// `browser`, `spec_blocks`, `standards`, or plain `design_spec`).
/// `packet` and `bitfield` are delegated only on `Document` (on `Presentation`, `slide_layout.rs`
/// renders them as native editable PPTX AutoShapes).
pub(super) fn is_delegated_svg_fence(info: &str, is_document: bool) -> bool {
    let mut words = info.split_whitespace();
    let Some(lang) = words.next() else {
        return false;
    };
    let second = words.next();
    let preview = second == Some("preview");
    let diagram = second == Some("diagram");
    match lang {
        "packet" | "bitfield" => is_document,
        "geojson" | "topojson" | "jsoncanvas" | "trace-waterfall" | "svgbob"
        | "cargo-metadata" | "go-mod-graph" | "package-lock" | "markdown-outline"
        | "json-mindmap" => true,
        "gpx" | "otel-trace" | "abnf" if preview => true,
        "sql-ddl" | "openapi" | "json-schema" | "json" | "markdown" | "md" if diagram => true,
        _ => false,
    }
}

/// All fences recognized by `sorane-mark` SVG delegation (used by the CommonMark guard).
#[allow(dead_code)]
pub(super) fn is_dialect_fence(info: &str) -> bool {
    if is_delegated_svg_fence(info, true) {
        return true;
    }
    matches!(
        info.split_whitespace().next(),
        Some("dot" | "graphviz" | "d2" | "ascii-art" | "aasvg" | "ditaa" | "rfc-diagram" | "qr" | "qrcode")
    )
}

pub(super) fn render_svg_fence(
    info: &str,
    content: &str,
    theme: Option<&Theme>,
) -> Option<(Vec<u8>, u32, u32)> {
    let result = match theme {
        Some(t) => render_fence_svg_with_theme(content, info, t),
        None => render_fence_svg(content, info),
    }?;
    let fence_svg = result.ok()?;
    let svg_tag = fence_svg
        .svg
        .find("<svg")
        .map_or(fence_svg.svg.as_str(), |idx| &fence_svg.svg[idx..]);
    let (w, h) = super::parse_svg_dimensions(svg_tag);
    Some((fence_svg.svg.into_bytes(), w, h))
}

pub(super) fn should_delegate_qr(info: &str) -> bool {
    info.split_whitespace().skip(1).any(|tok| {
        tok.starts_with("size=")
            || tok.starts_with("ec=")
            || tok.starts_with("caption=")
            || tok.starts_with("alt=")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_export_supports_docs_heading_ids_mathml_ruby_tables_and_theme() {
        let dir = tempfile::tempdir().unwrap();
        let theme_dir = dir.path().join("DesignSystems").join("guide");
        std::fs::create_dir_all(&theme_dir).unwrap();
        std::fs::write(
            theme_dir.join("tokens.yaml"),
            "colors:\n  primary: '#0017C1'\n  link: '#0052CC'\n  chart: ['#0017C1', '#059669']\n",
        )
        .unwrap();

        let md = "\
---
title: 案内マニュアル
lang: ja
design_system: guide
---

# 手続

## 手続

{申請|しんせい}と [25]{.tcy} と 《《傍点》》。

式 $E = mc^2$。

| 項目 | 値 |
| --- | --- |
| A <!-- colspan:2 --> | |

```json preview
{\"ok\": true}
```
";
        let out = render_markdown_to_html(
            md,
            &MarkdownHtmlOptions {
                base_dir: Some(dir.path()),
                ..MarkdownHtmlOptions::default()
            },
        )
        .unwrap();
        assert!(out.html.contains("<!DOCTYPE html>"));
        assert!(out.html.contains("<html lang=\"ja\">"));
        assert!(out.html.contains("<title>案内マニュアル</title>"));
        assert!(out.html.contains("<ruby>申請<rt>しんせい</rt></ruby>"));
        assert!(out.html.contains("sorane-tcy"));
        assert!(out.html.contains("sorane-emphasis"));
        assert!(out.html.contains("<math"));
        assert!(out.html.contains("colspan=\"2\""));
        assert!(out.html.contains("#0017c1"));
        assert_eq!(out.headings[0].id, "手続");
        assert_eq!(out.headings[1].id, "手続-1");
    }

    #[test]
    fn html_export_supports_legacy_word_bibliography() {
        let md = "\
```word-bibliography
<b:Sources xmlns:b=\"http://schemas.openxmlformats.org/officeDocument/2006/bibliography\">
  <b:Source>
    <b:Tag>Tanaka_2025</b:Tag>
    <b:SourceType>Book</b:SourceType>
    <b:Author><b:Author><b:NameList><b:Person><b:Last>田中</b:Last></b:Person></b:NameList></b:Author></b:Author>
    <b:Title>研究の方法</b:Title>
    <b:Year>2025</b:Year>
  </b:Source>
</b:Sources>
```

本文 {{cite:Tanaka_2025:1041#12–15}}。

::: bibliography 1041
";
        let html = export_markdown_to_html(md, None, Some("Bib")).unwrap();
        assert!(html.contains("田中"));
        assert!(html.contains("研究の方法"));
    }

    #[test]
    fn select_publication_markdown_redacts_expands_vars_and_preserves_critic_and_frontmatter() {
        let md = "\
---
title: 配布資料
paper: A4
audience: external
manual_profile: student
vars:
  version: \"2.4\"
  secret: INTERNAL_CODE
---

版数: {{vars.version}}

```md
[redacted: literal inside code fence]
```

Host: [redacted: 10.20.30.40]

{++追記++} {--旧文--} {>>著者: メモ<<}

:::internal-only
秘密 {{vars.secret}}
:::

:::answer
模範解答
:::

:::instructor-only
講師限定
:::
";
        let selected = select_publication_markdown(
            md,
            Some(Audience::External),
            Some(ManualProfile::Student),
            CriticMarkup::Preserve,
        )
        .unwrap();
        let body_after_fm = selected.split_once("\n---\n").map_or(selected.as_str(), |(_, b)| b);
        assert!(selected.contains("paper: A4"));
        assert!(body_after_fm.contains("版数: 2.4"));
        assert!(body_after_fm.contains("[redacted: literal inside code fence]"));
        assert!(!body_after_fm.contains("10.20.30.40"));
        assert!(!body_after_fm.contains("INTERNAL_CODE"));
        assert!(!body_after_fm.contains("模範解答"));
        assert!(!body_after_fm.contains("講師限定"));
        assert!(body_after_fm.contains(r"\[REDACTED\]"));
        assert!(body_after_fm.contains(r"\[ 解答欄 \]"));
        assert!(body_after_fm.contains("{++追記++}"));
        assert!(body_after_fm.contains("{--旧文--}"));
        assert!(body_after_fm.contains("{>>著者: メモ<<}"));

        // Open as DOCX and verify CriticMarkup becomes native OOXML tracked changes/comments while
        // `[REDACTED]` and `[ 解答欄 ]` unescape cleanly.
        let opened = super::super::open_markdown(md.as_bytes().to_vec()).unwrap();
        let flow = opened.presentation.flow.as_deref().unwrap();
        assert!(!flow.comments.is_empty(), "expected Word comment preserved");
        let text: String = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .map(|p| p.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("版数: 2.4"), "{text}");
        assert!(text.contains("[REDACTED]"), "{text}");
        assert!(text.contains("[ 解答欄 ]"), "{text}");
        assert!(!text.contains("10.20.30.40"), "{text}");
        assert!(!text.contains("INTERNAL_CODE"), "{text}");
        assert!(!text.contains("模範解答"), "{text}");
        assert!(!text.contains("講師限定"), "{text}");
    }

    #[test]
    fn delegated_svg_fences_and_upgraded_renderers_roundtrip_losslessly_through_docx() {
        let large_qr = "https://docs.sorane.dev/".to_owned() + &"a".repeat(320);
        let md = format!(
            "\
# Diagrams

```packet
bits: 16
fields:
  - {{ name: Type, bits: 4 }}
  - {{ name: Len, bits: 12 }}
```

```bitfield bits=8
0-3: EN
4-7: MODE
```

```geojson
{{\"type\":\"Feature\",\"geometry\":{{\"type\":\"Point\",\"coordinates\":[139.7,35.6]}},\"properties\":{{\"name\":\"Tokyo\"}}}}
```

```jsoncanvas
{{\"nodes\":[{{\"id\":\"n1\",\"type\":\"text\",\"text\":\"Canvas Node\",\"x\":0,\"y\":0,\"width\":120,\"height\":60}}],\"edges\":[]}}
```

```otel-trace preview
spans:
  - {{ id: s1, service: edge, name: handle, start_ms: 0, duration_ms: 15, status: ok }}
```

```abnf preview
rule = \"ok\" / \"err\"
```

```svgbob
+---+   +---+
| A |-->| B |
+---+   +---+
```

```dot
digraph G {{ A -> B; }}
```

```d2
x -> y: link
```

```qr ec=H size=220
https://docs.sorane.dev
```

```qr
{large_qr}
```
"
        );
        let opened = super::super::open_markdown(md.as_bytes().to_vec()).unwrap();
        let svg_count = opened
            .presentation
            .media
            .iter()
            .filter(|m| matches!(m.format, ibis_doc_model::MediaFormat::Svg))
            .count();
        assert_eq!(svg_count, 11, "expected 11 SVG diagrams embedded");

        let docx = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        let exported = super::super::export_docx_to_markdown(&docx).unwrap();
        for expected in [
            "```packet",
            "```bitfield bits=8",
            "```geojson",
            "```jsoncanvas",
            "```otel-trace preview",
            "```abnf preview",
            "```svgbob",
            "```dot",
            "```d2",
            "```qr ec=H size=220",
            &large_qr,
        ] {
            assert!(
                exported.contains(expected),
                "missing `{expected}` in exported markdown:\n{exported}"
            );
        }
    }

    #[test]
    fn ooxml_native_extensions_remain_intact_alongside_sorane_mark() {
        let md = "\
---
title: OOXML 拡張回帰テスト
---

# 見出し {#sec_main}

インライン数式 $ \\alpha + \\beta $ と {++追記++}。

{{seq:equation}} {#eq_one}

参照 ({{ref:eq_one}}) と引用 {{cite:Tanaka_2025:1041}}。

```word-bibliography
<b:Sources xmlns:b=\"http://schemas.openxmlformats.org/officeDocument/2006/bibliography\">
  <b:Source>
    <b:Tag>Tanaka_2025</b:Tag>
    <b:SourceType>Book</b:SourceType>
    <b:Author><b:Author><b:NameList><b:Person><b:Last>田中</b:Last></b:Person></b:NameList></b:Author></b:Author>
    <b:Title>回帰検証</b:Title>
    <b:Year>2025</b:Year>
  </b:Source>
</b:Sources>
```

::: bibliography 1041

| A <!-- colspan:2 --> | |
| --- | --- |
| L | R |

```chart
type: bar
categories: [Q1, Q2]
series:
  - Sales: [10, 20]
```

```raci
roles: [Dev, Lead]
tasks:
  - name: Review
    assignments: { Dev: R, Lead: A }
```

```browser html annotate=true
<button data-spec-id=\"btn-submit\">Submit</button>
```
";
        let opened = super::super::open_markdown(md.as_bytes().to_vec()).unwrap();
        let flow = opened.presentation.flow.as_deref().unwrap();
        let has_math = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .flat_map(|p| &p.runs)
            .any(|r| matches!(r.kind, ibis_doc_model::FlowRunKind::Math { .. }));
        assert!(has_math, "expected native OMML math run");
        let has_chart = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .flat_map(|p| &p.runs)
            .any(|r| {
                matches!(
                    &r.kind,
                    ibis_doc_model::FlowRunKind::Shape(shape)
                        if matches!(shape.kind, ibis_doc_model::ShapeKind::Chart(_))
                )
            });
        assert!(has_chart, "expected native OOXML chart run");
        assert!(
            flow.body
                .iter()
                .filter(|b| matches!(b, ibis_doc_model::Block::Table(_)))
                .count()
                >= 2,
            "expected merged table and native raci table"
        );
        let docx = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        let exported = super::super::export_docx_to_markdown(&docx).unwrap();
        assert!(exported.contains("{{seq:equation}}"), "{exported}");
        assert!(exported.contains("{{ref:eq_one}}"), "{exported}");
        assert!(exported.contains("{{cite:Tanaka_2025:1041}}"), "{exported}");
        assert!(exported.contains("::: bibliography"), "{exported}");
        assert!(exported.contains("colspan:2"), "{exported}");
        assert!(exported.contains("```chart"), "{exported}");
        assert!(exported.contains("```browser html annotate=true"), "{exported}");
    }

    #[test]
    fn html_export_resolves_companion_css_and_dtcg_theme_tokens() {
        let dir = tempfile::tempdir().unwrap();

        let css_dir = dir.path().join("DesignSystems").join("cssbrand");
        std::fs::create_dir_all(&css_dir).unwrap();
        std::fs::write(
            css_dir.join("tokens.yaml"),
            "colors:\n  primary: 'var(--brand-primary)'\n",
        )
        .unwrap();
        std::fs::write(
            css_dir.join("tokens.css"),
            ":root { --brand-primary: #123456; }\n",
        )
        .unwrap();

        let css_md = "---\ntitle: CSS Theme\ndesign_system: cssbrand\n---\n\n# Heading\n";
        let css_out = render_markdown_to_html(
            css_md,
            &MarkdownHtmlOptions {
                base_dir: Some(dir.path()),
                ..MarkdownHtmlOptions::default()
            },
        )
        .unwrap();
        assert!(
            css_out.html.to_ascii_lowercase().contains("#123456"),
            "expected resolved CSS token in HTML:\n{}",
            css_out.html
        );

        let dtcg_dir = dir.path().join("DesignSystems").join("dtcgbrand");
        std::fs::create_dir_all(&dtcg_dir).unwrap();
        std::fs::write(
            dtcg_dir.join("tokens.yaml"),
            "colors:\n  primary: '{color.primary}'\n",
        )
        .unwrap();
        std::fs::write(
            dtcg_dir.join("tokens.json"),
            r##"{"color":{"primary":{"$type":"color","$value":"#654321"}}}"##,
        )
        .unwrap();

        let dtcg_md = "---\ntitle: DTCG Theme\ndesign_system: dtcgbrand\n---\n\n# Heading\n";
        let dtcg_out = render_markdown_to_html(
            dtcg_md,
            &MarkdownHtmlOptions {
                base_dir: Some(dir.path()),
                ..MarkdownHtmlOptions::default()
            },
        )
        .unwrap();
        assert!(
            dtcg_out.html.to_ascii_lowercase().contains("#654321"),
            "expected resolved DTCG token in HTML:\n{}",
            dtcg_out.html
        );
    }

    #[test]
    fn gpx_preview_svg_fence_roundtrips_through_docx() {
        let gpx = r#"<gpx version="1.1"><trk><name>Route</name><trkseg><trkpt lat="35.6" lon="139.7"><ele>40</ele></trkpt><trkpt lat="35.7" lon="139.8"><ele>60</ele></trkpt></trkseg></trk></gpx>"#;
        let md = format!("# GPX\n\n```gpx preview\n{gpx}\n```\n\n```gpx preview view=profile\n{gpx}\n```\n");
        let opened = super::super::open_markdown(md.as_bytes().to_vec()).unwrap();
        let svg_count = opened
            .presentation
            .media
            .iter()
            .filter(|m| matches!(m.format, ibis_doc_model::MediaFormat::Svg))
            .count();
        assert_eq!(svg_count, 2, "expected 2 GPX SVG previews embedded");

        let docx = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        let exported = super::super::export_docx_to_markdown(&docx).unwrap();
        assert!(exported.contains("```gpx preview\n"), "{exported}");
        assert!(exported.contains("```gpx preview view=profile\n"), "{exported}");
    }

    #[test]
    fn themed_svg_fence_uses_design_system_theme_in_docx() {
        let dir = tempfile::tempdir().unwrap();
        let theme_dir = dir.path().join("DesignSystems").join("brand");
        std::fs::create_dir_all(&theme_dir).unwrap();
        std::fs::write(
            theme_dir.join("tokens.yaml"),
            "colors:\n  primary: '#123456'\n",
        )
        .unwrap();

        let md = "\
---
title: Themed Diagram
design_system: brand
---

# Packet

```packet
bits: 16
fields:
  - { name: Type, bits: 4 }
  - { name: Len, bits: 12 }
```
";
        let opened = super::super::open_markdown_with_design_system_dirs(
            md.as_bytes().to_vec(),
            Some(dir.path()),
            None,
        )
        .unwrap();
        let svg = opened
            .presentation
            .media
            .iter()
            .find(|m| matches!(m.format, ibis_doc_model::MediaFormat::Svg))
            .and_then(|m| std::str::from_utf8(&m.data).ok())
            .expect("expected SVG packet diagram");
        assert!(
            svg.to_ascii_lowercase().contains("#123456"),
            "expected design system primary color `#123456` in packet SVG:\n{svg}"
        );
    }

    #[test]
    fn html_export_supports_ansi_terminal_preview() {
        let md = "```ansi preview\n\x1b[32mOK\x1b[0m build passed\n```\n";
        let out = render_markdown_to_html(md, &MarkdownHtmlOptions::default()).unwrap();
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
        assert!(out.html.contains("OK"), "{}", out.html);
        assert!(out.html.contains("build passed"), "{}", out.html);
    }
}
