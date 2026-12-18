// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Integration bridge between `soraneDocs` and crates.io `sorane-mark`.
//!
//! Keeps OOXML roundtrip paths isolated while sharing:
//! 1. Direct Markdown -> HTML / Sites-compatible standalone rendering (`render_markdown_to_html`).
//! 2. Unified publication edition selection (`select_publication_markdown` & `preprocess_publication_edition`).
//! 3. SVG-only fence delegation (`render_svg_fence`) with lossless `__sorane_mark__` roundtrip.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;

#[cfg(not(target_family = "wasm"))]
use sorane_mark::ThemeTokenSource;
use sorane_mark::{
    ChunkOptions, CriticMarkup, Diagnostic, Heading, HeadingIds, LintOptions, Metadata,
    MetadataFormat, RenderOptions, Theme, chunk, export_ai_markdown, fix_lint,
    generate_llms_full_txt_from_exported, generate_llms_txt, lint, llms_entry_from_source,
    parse_metadata, render, render_fence, render_fence_svg, render_fence_svg_with_theme,
    render_with_theme, render_with_theme_pair, sarif_log, select_body,
};
pub use sorane_mark::{
    AiMarkdownDocument, AiMarkdownOptions, AppliedFix, Audience, FixReport, LintIssue,
    LintProfile, LintReport, LintSeverity, LintSummary, LlmsEntry, LlmsOptions, ManualProfile,
    RuleLevel, estimate_tokens,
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
    pub highlight_code: bool,
    pub targets: &'a [&'a str],
    pub preserve_speaker_notes: bool,
    pub dual_theme: bool,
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
            highlight_code: false,
            targets: &[],
            preserve_speaker_notes: false,
            dual_theme: false,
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
/// Resolves `design_system` front matter (`tokens.yaml`) and local `vars_file` / `::: include`
/// assets when present, embeds `sorane_mark::BASE_CSS` plus the optional scoped theme
/// stylesheet, and supports automatic dual light/dark `<picture>` switching via `dual_theme`.
pub fn render_markdown_to_html(
    source: &str,
    opts: &MarkdownHtmlOptions<'_>,
) -> Result<MarkdownHtmlOutput, crate::Error> {
    let (vars, includes) = load_local_assets(source, opts.base_dir);
    let render_opts = RenderOptions {
        heading_ids: HeadingIds::Docs,
        audience: opts.audience,
        manual_profile: opts.manual_profile,
        critic_markup: opts.critic_markup,
        highlight_code: opts.highlight_code,
        targets: opts.targets.iter().map(|s| (*s).to_owned()).collect(),
        preserve_speaker_notes: opts.preserve_speaker_notes,
        vars,
        includes,
        ..RenderOptions::default()
    };

    let theme = load_theme_for_source(source, opts.base_dir, opts.system_design_systems_dir);
    let (doc, theme_css) = match theme.as_ref() {
        Some(t) => {
            let themed = render_with_theme(source, &render_opts, t)
                .map_err(|e| crate::Error::new(e.to_string()))?;
            (themed.document, Some(themed.stylesheet.css))
        }
        None if opts.dual_theme => {
            let light = Theme::light();
            let dark = Theme::dark();
            let themed = render_with_theme_pair(source, &render_opts, &light, &dark)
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

/// Options for selecting a single-source Markdown edition via `sorane-mark`.
#[derive(Clone, Debug, Default)]
pub struct PublicationSelectionOptions<'a> {
    pub targets: &'a [&'a str],
    pub audience: Option<Audience>,
    pub manual_profile: Option<ManualProfile>,
    pub critic_markup: CriticMarkup,
    pub preserve_speaker_notes: bool,
    pub base_dir: Option<&'a Path>,
}

fn merge_json_objects(
    target: &mut serde_json::Map<String, serde_json::Value>,
    overrides: &serde_json::Map<String, serde_json::Value>,
) {
    for (key, value) in overrides {
        match (target.get_mut(key), value) {
            (Some(serde_json::Value::Object(existing)), serde_json::Value::Object(incoming)) => {
                merge_json_objects(existing, incoming);
            }
            _ => {
                target.insert(key.clone(), value.clone());
            }
        }
    }
}

fn merge_frontmatter_vars(
    source: &str,
    host_vars: &BTreeMap<String, serde_json::Value>,
) -> BTreeMap<String, serde_json::Value> {
    let mut merged = host_vars.clone();
    let trimmed = source.strip_prefix('\u{feff}').unwrap_or(source);
    let trimmed = trimmed.trim_start_matches(['\n', '\r']);
    let Some(frame) = super::roundtrip::document_frontmatter(trimmed).filter(|f| !f.damaged)
    else {
        return merged;
    };
    let format = if trimmed.starts_with("+++") {
        MetadataFormat::Toml
    } else {
        MetadataFormat::Yaml
    };
    let Ok(meta) = parse_metadata(frame.metadata, format) else {
        return merged;
    };
    let Some(serde_json::Value::Object(fm_vars)) = meta.values.get("vars") else {
        return merged;
    };
    for (key, value) in fm_vars {
        match (merged.get_mut(key), value) {
            (Some(serde_json::Value::Object(existing)), serde_json::Value::Object(incoming)) => {
                merge_json_objects(existing, incoming);
            }
            _ => {
                merged.insert(key.clone(), value.clone());
            }
        }
    }
    merged
}

fn expand_frontmatter_vars(
    prefix: &str,
    vars: &BTreeMap<String, serde_json::Value>,
) -> String {
    fn collect_scalars<'a, I>(
        prefix_key: &str,
        entries: I,
        out: &mut Vec<(String, String)>,
    ) where
        I: Iterator<Item = (&'a String, &'a serde_json::Value)>,
    {
        for (k, v) in entries {
            let full = if prefix_key.is_empty() {
                k.clone()
            } else {
                format!("{prefix_key}.{k}")
            };
            match v {
                serde_json::Value::String(s) if !s.contains(['\r', '\n']) => {
                    out.push((full, s.clone()));
                }
                serde_json::Value::Number(n) => out.push((full, n.to_string())),
                serde_json::Value::Bool(b) => out.push((full, b.to_string())),
                serde_json::Value::Object(nested) => {
                    collect_scalars(&full, nested.iter(), out);
                }
                _ => {}
            }
        }
    }

    if vars.is_empty() || !prefix.contains("{{") {
        return prefix.to_owned();
    }
    let mut pairs = Vec::new();
    collect_scalars("", vars.iter(), &mut pairs);
    pairs.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    let mut out = prefix.to_owned();
    for (key, val) in pairs {
        for needle in [
            format!("{{{{vars.{key}}}}}"),
            format!("{{{{ vars.{key} }}}}"),
            format!("{{{{{key}}}}}"),
            format!("{{{{ {key} }}}}"),
        ] {
            if out.contains(&needle) {
                out = out.replace(&needle, &val);
            }
        }
    }
    out
}

/// Select a publication edition (`targets`, `audience`, `manual_profile`, `critic_markup`,
/// `vars_file:` + `vars:` expansion, and `::: include` resolution) while preserving the
/// original front matter block verbatim (expanding any `{{vars.*}}` references inside frontmatter).
pub fn select_publication_markdown_with_options(
    source: &str,
    opts: &PublicationSelectionOptions<'_>,
) -> Result<String, crate::Error> {
    let render_opts = build_render_options(source, opts);
    let selected =
        select_body(source, &render_opts).map_err(|e| crate::Error::new(e.to_string()))?;
    let raw_prefix = frontmatter_prefix(source);
    if raw_prefix.is_empty() {
        Ok(selected.text.into_owned())
    } else {
        let prefix = if raw_prefix.contains("{{") {
            let merged_vars = merge_frontmatter_vars(source, &render_opts.vars);
            expand_frontmatter_vars(raw_prefix, &merged_vars)
        } else {
            raw_prefix.to_owned()
        };
        let mut out = String::with_capacity(prefix.len() + selected.text.len() + 1);
        out.push_str(&prefix);
        if !prefix.ends_with('\n') && !selected.text.starts_with('\n') {
            out.push('\n');
        }
        out.push_str(&selected.text);
        Ok(out)
    }
}

/// Select a publication edition (`audience`, `manual_profile`, `critic_markup`, `vars:` expansion)
/// via `sorane_mark::select_body` while preserving the original front matter block verbatim.
pub fn select_publication_markdown(
    source: &str,
    audience: Option<Audience>,
    manual_profile: Option<ManualProfile>,
    critic_markup: CriticMarkup,
) -> Result<String, crate::Error> {
    select_publication_markdown_with_options(
        source,
        &PublicationSelectionOptions {
            audience,
            manual_profile,
            critic_markup,
            ..PublicationSelectionOptions::default()
        },
    )
}

fn build_render_options(source: &str, opts: &PublicationSelectionOptions<'_>) -> RenderOptions {
    let (vars, includes) = load_local_assets(source, opts.base_dir);
    RenderOptions {
        heading_ids: HeadingIds::Docs,
        audience: opts.audience,
        manual_profile: opts.manual_profile,
        critic_markup: opts.critic_markup,
        targets: opts.targets.iter().map(|s| (*s).to_owned()).collect(),
        preserve_speaker_notes: opts.preserve_speaker_notes,
        vars,
        includes,
        ..RenderOptions::default()
    }
}

#[cfg(not(target_family = "wasm"))]
fn is_safe_relative_path(raw: &str) -> Option<&Path> {
    let trimmed = raw.trim().trim_start_matches("./");
    if trimmed.is_empty() {
        return None;
    }
    let path = Path::new(trimmed);
    if path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::RootDir | std::path::Component::Prefix(_)))
    {
        return None;
    }
    Some(path)
}

#[cfg(not(target_family = "wasm"))]
fn load_local_assets(
    source: &str,
    base_dir: Option<&Path>,
) -> (
    BTreeMap<String, serde_json::Value>,
    BTreeMap<String, String>,
) {
    let Some(base_dir) = base_dir else {
        return (BTreeMap::new(), BTreeMap::new());
    };
    let vars = load_vars_files(source, base_dir);
    let includes = load_local_includes(source, base_dir);
    (vars, includes)
}

#[cfg(target_family = "wasm")]
fn load_local_assets(
    _source: &str,
    _base_dir: Option<&Path>,
) -> (
    BTreeMap<String, serde_json::Value>,
    BTreeMap<String, String>,
) {
    (BTreeMap::new(), BTreeMap::new())
}

#[cfg(not(target_family = "wasm"))]
fn load_vars_files(source: &str, base_dir: &Path) -> BTreeMap<String, serde_json::Value> {
    let mut vars = BTreeMap::new();
    let trimmed = source.strip_prefix('\u{feff}').unwrap_or(source);
    let trimmed = trimmed.trim_start_matches(['\n', '\r']);
    let Some(frame) = super::roundtrip::document_frontmatter(trimmed).filter(|f| !f.damaged)
    else {
        return vars;
    };
    let format = if trimmed.starts_with("+++") {
        MetadataFormat::Toml
    } else {
        MetadataFormat::Yaml
    };
    let Ok(meta) = parse_metadata(frame.metadata, format) else {
        return vars;
    };
    let mut paths = Vec::new();
    for key in ["vars_file", "vars_files"] {
        if let Some(val) = meta.values.get(key) {
            match val {
                serde_json::Value::String(s) => paths.push(s.as_str()),
                serde_json::Value::Array(arr) => {
                    for item in arr {
                        if let Some(s) = item.as_str() {
                            paths.push(s);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    for raw_path in paths {
        let Some(rel) = is_safe_relative_path(raw_path) else {
            continue;
        };
        let full = base_dir.join(rel);
        let Ok(raw) = std::fs::read_to_string(&full) else {
            continue;
        };
        let is_json = full
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("json"));
        let parsed: Option<BTreeMap<String, serde_json::Value>> = if is_json {
            serde_json::from_str(&raw).ok()
        } else {
            parse_metadata(&raw, MetadataFormat::Yaml)
                .ok()
                .map(|m| m.values)
        };
        if let Some(map) = parsed {
            for (k, v) in map {
                vars.insert(k, v);
            }
        }
    }
    vars
}

#[cfg(not(target_family = "wasm"))]
fn load_local_includes(source: &str, base_dir: &Path) -> BTreeMap<String, String> {
    let mut includes = BTreeMap::new();
    let mut visited = HashSet::new();
    collect_includes_recursive(source, base_dir, 0, &mut visited, &mut includes);
    includes
}

#[cfg(not(target_family = "wasm"))]
fn collect_includes_recursive(
    source: &str,
    base_dir: &Path,
    depth: usize,
    visited: &mut HashSet<String>,
    includes: &mut BTreeMap<String, String>,
) {
    if depth >= 8
        || (!source.contains(":::")
            && !source.contains("{{include:")
            && !source.contains("{{ include:"))
    {
        return;
    }
    let mut in_fence = false;
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(path) = extract_include_path_from_line(trimmed) {
            load_single_include(path, base_dir, depth, visited, includes);
        }
        let mut rest = trimmed;
        while let Some(pos) = rest.find("{{") {
            let after = &rest[pos + 2..];
            if let Some(end) = after.find("}}") {
                let inner = after[..end].trim();
                if let Some(path) = inner.strip_prefix("include:") {
                    load_single_include(path.trim(), base_dir, depth, visited, includes);
                }
                rest = &after[end + 2..];
            } else {
                break;
            }
        }
    }
}

#[cfg(not(target_family = "wasm"))]
fn extract_include_path_from_line(trimmed: &str) -> Option<&str> {
    let after_colons = trimmed.strip_prefix(":::")?.trim_start();
    let head = after_colons.get(.."include".len())?;
    if !head.eq_ignore_ascii_case("include") {
        return None;
    }
    let rest = &after_colons["include".len()..];
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let path = rest.trim().trim_matches(['"', '\'']).trim();
    (!path.is_empty()).then_some(path)
}

#[cfg(not(target_family = "wasm"))]
fn load_single_include(
    raw_path: &str,
    base_dir: &Path,
    depth: usize,
    visited: &mut HashSet<String>,
    includes: &mut BTreeMap<String, String>,
) {
    let key = raw_path.trim().to_owned();
    if !visited.insert(key.clone()) {
        return;
    }
    let Some(rel) = is_safe_relative_path(raw_path) else {
        return;
    };
    let full = base_dir.join(rel);
    if !full.is_file() {
        return;
    }
    let Ok(content) = std::fs::read_to_string(&full) else {
        return;
    };
    includes.insert(key, content.clone());
    collect_includes_recursive(&content, base_dir, depth + 1, visited, includes);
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

fn explicit_audience_from_frontmatter(raw_text: &str) -> Option<Audience> {
    match super::extract_simple_frontmatter_str(raw_text, "audience")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("external" | "public" | "client" | "customer" | "社外" | "公開") => {
            Some(Audience::External)
        }
        Some("internal" | "private" | "社内") => Some(Audience::Internal),
        _ => None,
    }
}

fn explicit_manual_profile_from_frontmatter(raw_text: &str) -> Option<ManualProfile> {
    match super::extract_simple_frontmatter_str(raw_text, "manual_profile")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("student" | "learner") => Some(ManualProfile::Student),
        Some("instructor" | "teacher") => Some(ManualProfile::Instructor),
        _ => None,
    }
}

fn has_target_or_include_markers(raw_text: &str) -> bool {
    raw_text.contains(":::only")
        || raw_text.contains("::: only")
        || raw_text.contains(":::exclude")
        || raw_text.contains("::: exclude")
        || raw_text.contains(":::target")
        || raw_text.contains("::: target")
        || raw_text.contains(":::slide-only")
        || raw_text.contains(":::slides-only")
        || raw_text.contains(":::summary-only")
        || raw_text.contains(":::rag-only")
        || raw_text.contains("::: include")
        || raw_text.contains(":::include")
        || raw_text.contains("{{include:")
        || raw_text.contains("{{ include:")
        || raw_text.contains("vars_file:")
        || raw_text.contains("vars_files:")
}

/// Preprocess publication controls (`:::handout`, `:::doc-only`, `:::only[...]`, `:::exclude[...]`,
/// `:::notes`, `:::speaker-notes`, `:::internal-only`, `:::redacted`, `[redacted: ...]`,
/// `:::instructor-only`, `:::answer`, `::: include`, and `vars_file:` / `vars:` substitution) for
/// DOCX ingestion via `sorane_mark::select_body` with `CriticMarkup::Preserve`.
///
/// Preserves authoring-mode callouts (`:::internal-only` under `Internal`, `:::answer` /
/// `:::instructor-only` under `Instructor`) for `security_blocks.rs` and `oss_manual.rs`
/// unless external/student redaction is active. Falls back to `None` when strict YAML parsing
/// fails so legacy inputs retain their fallback path.
pub(super) fn preprocess_publication_edition(
    raw_text: &str,
    base_dir: Option<&Path>,
) -> Option<String> {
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
        || raw_text.contains("vars:")
        || has_target_or_include_markers(raw_text);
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

    let selected = select_publication_markdown_with_options(
        raw_text,
        &PublicationSelectionOptions {
            targets: &["doc", "full"],
            audience: Some(audience),
            manual_profile: Some(manual_profile),
            critic_markup: CriticMarkup::Preserve,
            preserve_speaker_notes: false,
            base_dir,
        },
    )
    .ok()?;
    (selected != raw_text).then_some(selected)
}

/// Preprocess single-source presentation decks (`:::only[...]`, `:::exclude[...]`, `:::slide-only`,
/// `:::handout`, `::: include`, `vars_file:` / `vars:`) for PPTX ingestion while preserving
/// `:::notes` / `:::speaker-notes` for `Slide.notes`.
/// Falls back to `None` when no target/publication markers are present or strict YAML parsing fails.
pub(super) fn preprocess_presentation_edition(
    raw_text: &str,
    base_dir: Option<&Path>,
) -> Option<String> {
    let has_markers = has_target_or_include_markers(raw_text)
        || raw_text.contains(":::handout")
        || raw_text.contains("::: handout")
        || raw_text.contains(":::doc-only")
        || raw_text.contains(":::internal-only")
        || raw_text.contains(":::redacted")
        || raw_text.contains("[redacted:")
        || raw_text.contains(":::instructor-only")
        || raw_text.contains(":::answer");
    if !has_markers {
        return None;
    }
    let (audience, manual_profile) = docs_edition_from_frontmatter(raw_text);
    let selected = select_publication_markdown_with_options(
        raw_text,
        &PublicationSelectionOptions {
            targets: &["slides", "summary"],
            audience: Some(audience),
            manual_profile: Some(manual_profile),
            critic_markup: CriticMarkup::Accept,
            preserve_speaker_notes: true,
            base_dir,
        },
    )
    .ok()?;
    (selected != raw_text).then_some(selected)
}

/// Export edition-filtered, footnote-attached, fence-expanded RAG chunks as JSON.
pub fn export_markdown_chunks_json(
    source: &str,
    base_dir: Option<&Path>,
    targets: &[String],
    max_chars: Option<usize>,
) -> Result<String, crate::Error> {
    let chunks = build_markdown_chunks(source, base_dir, targets, max_chars, None)?;
    serde_json::to_string(&chunks).map_err(|e| crate::Error::new(e.to_string()))
}

/// Export edition-filtered, footnote-attached, fence-expanded RAG chunks as JSONL (one chunk per line).
pub fn export_markdown_chunks_jsonl(
    source: &str,
    base_dir: Option<&Path>,
    targets: &[String],
    max_chars: Option<usize>,
    doc_id: Option<&str>,
) -> Result<String, crate::Error> {
    let chunks = build_markdown_chunks(source, base_dir, targets, max_chars, doc_id)?;
    let mut out = String::new();
    for ch in &chunks.chunks {
        let line = serde_json::to_string(ch).map_err(|e| crate::Error::new(e.to_string()))?;
        out.push_str(&line);
        out.push('\n');
    }
    Ok(out)
}

fn build_markdown_chunks(
    source: &str,
    base_dir: Option<&Path>,
    targets: &[String],
    max_chars: Option<usize>,
    doc_id: Option<&str>,
) -> Result<sorane_mark::DocumentChunks, crate::Error> {
    let default_targets = ["rag", "doc", "list", "summary"];
    let target_refs: Vec<&str> = if targets.is_empty() {
        default_targets.to_vec()
    } else {
        targets.iter().map(String::as_str).collect()
    };
    let (audience, manual_profile) = docs_edition_from_frontmatter(source);
    let render_opts = build_render_options(
        source,
        &PublicationSelectionOptions {
            targets: &target_refs,
            audience: Some(audience),
            manual_profile: Some(manual_profile),
            critic_markup: CriticMarkup::Accept,
            preserve_speaker_notes: false,
            base_dir,
        },
    );
    let chunk_opts = ChunkOptions {
        max_chars,
        max_heading_level: 6,
        include_code_in_text: true,
        overlap_chars: 120,
        attach_referenced_footnotes: true,
        repeat_table_headers: true,
        expand_structured_fences: true,
        doc_id: doc_id.map(str::to_owned),
    };
    chunk(source, &render_opts, &chunk_opts).map_err(|e| crate::Error::new(e.to_string()))
}

// ============================================================================
// Step 2b: AI-Ready Markdown, `llms.txt` / `llms-full.txt`, Lint Profiles & Fix
// ============================================================================

/// Options for exporting an AI-Ready Markdown document via `sorane-mark` 0.5.
#[derive(Clone, Debug)]
pub struct AiMarkdownExportOptions<'a> {
    pub base_dir: Option<&'a Path>,
    pub targets: &'a [&'a str],
    pub audience: Option<Audience>,
    pub manual_profile: Option<ManualProfile>,
    pub critic_markup: CriticMarkup,
    pub preserve_speaker_notes: bool,
    pub ai: AiMarkdownOptions,
}

impl Default for AiMarkdownExportOptions<'_> {
    fn default() -> Self {
        Self {
            base_dir: None,
            targets: &[],
            audience: None,
            manual_profile: None,
            critic_markup: CriticMarkup::Accept,
            preserve_speaker_notes: false,
            ai: AiMarkdownOptions::default(),
        }
    }
}

/// Estimate LLM token count for UTF-8 text using `sorane-mark` 0.5's CJK-aware heuristic.
pub fn estimate_markdown_tokens(text: &str) -> usize {
    sorane_mark::estimate_tokens(text)
}

/// Export edition-selected, fence-expanded, layout-normalized AI-Ready Markdown.
pub fn export_ai_markdown_document(
    source: &str,
    opts: &AiMarkdownExportOptions<'_>,
) -> Result<AiMarkdownDocument, crate::Error> {
    let default_targets = ["rag", "doc", "list", "summary"];
    let targets = if opts.targets.is_empty() {
        &default_targets[..]
    } else {
        opts.targets
    };
    let audience = opts
        .audience
        .or_else(|| explicit_audience_from_frontmatter(source));
    let manual_profile = opts
        .manual_profile
        .or_else(|| explicit_manual_profile_from_frontmatter(source));
    let render_opts = build_render_options(
        source,
        &PublicationSelectionOptions {
            targets,
            audience,
            manual_profile,
            critic_markup: opts.critic_markup,
            preserve_speaker_notes: opts.preserve_speaker_notes,
            base_dir: opts.base_dir,
        },
    );
    export_ai_markdown(source, &render_opts, &opts.ai)
        .map_err(|e| crate::Error::new(e.to_string()))
}

/// Result of generating `llms.txt` and `llms-full.txt` across one or more Markdown documents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LlmsExportOutput {
    pub llms_txt: String,
    pub llms_full_txt: String,
    pub entries: Vec<LlmsEntry>,
    pub total_estimated_tokens: usize,
}

/// Generate `llms.txt` and `llms-full.txt` from in-memory `(rel_path, source)` pairs (WASM-safe).
pub fn export_entries_llms_txt(
    docs: &[(&str, &str)],
    llms_options: &LlmsOptions,
    targets: &[&str],
    audience: Option<Audience>,
) -> Result<LlmsExportOutput, crate::Error> {
    let default_targets = ["rag", "doc", "list", "summary"];
    let target_refs = if targets.is_empty() {
        &default_targets[..]
    } else {
        targets
    };
    let mut items = Vec::with_capacity(docs.len());
    let mut entries = Vec::with_capacity(docs.len());
    let mut total_estimated_tokens = 0usize;
    for &(rel_path, source) in docs {
        let render_opts = RenderOptions {
            heading_ids: HeadingIds::Docs,
            audience: audience.or_else(|| explicit_audience_from_frontmatter(source)),
            manual_profile: explicit_manual_profile_from_frontmatter(source),
            critic_markup: CriticMarkup::Accept,
            targets: target_refs.iter().map(|s| (*s).to_owned()).collect(),
            ..RenderOptions::default()
        };
        let (entry, exported) = llms_entry_from_source(rel_path, source, &render_opts, llms_options)
            .map_err(|e| crate::Error::new(e.to_string()))?;
        total_estimated_tokens += exported.estimated_tokens;
        entries.push(entry.clone());
        items.push((entry, exported.markdown));
    }
    let llms_txt = generate_llms_txt(&entries, llms_options);
    let llms_full_txt = generate_llms_full_txt_from_exported(&items, llms_options);
    Ok(LlmsExportOutput {
        llms_txt,
        llms_full_txt,
        entries,
        total_estimated_tokens,
    })
}

#[cfg(not(target_family = "wasm"))]
fn collect_markdown_files_for_llms(
    root: &Path,
    cur: &Path,
    out: &mut Vec<(String, std::path::PathBuf)>,
) -> Result<(), crate::Error> {
    let rd = std::fs::read_dir(cur)
        .map_err(|e| crate::Error::new(format!("{}: {e}", cur.display())))?;
    for entry in rd {
        let entry = entry.map_err(|e| crate::Error::new(e.to_string()))?;
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if path.is_dir() {
            if name_str.starts_with('.') || matches!(name_str.as_ref(), "target" | "node_modules") {
                continue;
            }
            collect_markdown_files_for_llms(root, &path, out)?;
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
        {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let rel_norm = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            out.push((rel_norm, path));
        }
    }
    Ok(())
}

/// Recursively scan `root` for `.md` / `.markdown` files and build `llms.txt` + `llms-full.txt`.
#[cfg(not(target_family = "wasm"))]
pub fn export_directory_llms_txt(
    root: &Path,
    llms_options: &LlmsOptions,
    targets: &[&str],
    audience: Option<Audience>,
) -> Result<LlmsExportOutput, crate::Error> {
    let default_targets = ["rag", "doc", "list", "summary"];
    let target_refs = if targets.is_empty() {
        &default_targets[..]
    } else {
        targets
    };
    let mut files = Vec::new();
    collect_markdown_files_for_llms(root, root, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut items = Vec::with_capacity(files.len());
    let mut entries = Vec::with_capacity(files.len());
    let mut total_estimated_tokens = 0usize;
    for (rel_path, full_path) in files {
        let source = std::fs::read_to_string(&full_path)
            .map_err(|e| crate::Error::new(format!("{}: {e}", full_path.display())))?;
        let render_opts = build_render_options(
            &source,
            &PublicationSelectionOptions {
                targets: target_refs,
                audience: audience.or_else(|| explicit_audience_from_frontmatter(&source)),
                manual_profile: explicit_manual_profile_from_frontmatter(&source),
                critic_markup: CriticMarkup::Accept,
                preserve_speaker_notes: false,
                base_dir: full_path.parent(),
            },
        );
        let (entry, exported) =
            llms_entry_from_source(&rel_path, &source, &render_opts, llms_options)
                .map_err(|e| crate::Error::new(e.to_string()))?;
        total_estimated_tokens += exported.estimated_tokens;
        entries.push(entry.clone());
        items.push((entry, exported.markdown));
    }
    let llms_txt = generate_llms_txt(&entries, llms_options);
    let llms_full_txt = generate_llms_full_txt_from_exported(&items, llms_options);
    Ok(LlmsExportOutput {
        llms_txt,
        llms_full_txt,
        entries,
        total_estimated_tokens,
    })
}

/// Detect domain lint profile from YAML/TOML frontmatter (`lint_profile`), `SKILL.md` filename, or `adr/*.md` path conventions.
pub fn detect_lint_profile(source: &str, file_name: Option<&str>) -> Option<LintProfile> {
    let trimmed = source.strip_prefix('\u{feff}').unwrap_or(source);
    let trimmed = trimmed.trim_start_matches(['\n', '\r']);
    if let Some(frame) = super::roundtrip::document_frontmatter(trimmed).filter(|f| !f.damaged) {
        let format = if trimmed.starts_with("+++") {
            MetadataFormat::Toml
        } else {
            MetadataFormat::Yaml
        };
        if let Ok(meta) = parse_metadata(frame.metadata, format) {
            for key in ["lint_profile", "lint-profile"] {
                if let Some(profile) = meta
                    .values
                    .get(key)
                    .and_then(|v| v.as_str())
                    .and_then(LintProfile::from_name)
                {
                    return Some(profile);
                }
            }
        }
    }
    if let Some(profile) = super::extract_simple_frontmatter_str(source, "lint_profile")
        .as_deref()
        .and_then(LintProfile::from_name)
    {
        return Some(profile);
    }
    if let Some(name) = file_name {
        let path = Path::new(name);
        let base = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if base.eq_ignore_ascii_case("SKILL.md") {
            return Some(LintProfile::AgentSkill);
        }
        let is_md = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("md"));
        if is_md {
            let in_adr_dir = path.components().any(|c| match c {
                std::path::Component::Normal(os) => os
                    .to_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("adr") || s.eq_ignore_ascii_case("adrs")),
                _ => false,
            });
            let lower_base = base.to_ascii_lowercase();
            if in_adr_dir || lower_base.starts_with("adr-") || lower_base.starts_with("adr_") {
                return Some(LintProfile::Madr);
            }
        }
    }
    None
}

/// Run `sorane-mark` 0.5 linting with an optional preset domain profile (`gov-accessible`, `agent-skill`, `madr`).
pub fn lint_markdown_with_profile(
    source: &str,
    base_dir: Option<&Path>,
    profile: Option<LintProfile>,
    check_fences: bool,
) -> Result<LintReport, crate::Error> {
    let (vars, includes) = load_local_assets(source, base_dir);
    let render_opts = RenderOptions {
        heading_ids: HeadingIds::Docs,
        vars,
        includes,
        ..RenderOptions::default()
    };
    let lint_opts = LintOptions {
        profile,
        check_fences,
        ..LintOptions::default()
    };
    lint(source, &render_opts, &lint_opts).map_err(|e| crate::Error::new(e.to_string()))
}

/// Convert a [`LintReport`] to a SARIF 2.1.0 JSON object.
pub fn lint_markdown_sarif(uri: &str, report: &LintReport) -> serde_json::Value {
    sarif_log(&[(uri, report)])
}

/// Apply safe, non-destructive `sorane-mark` 0.5 lint auto-fixes.
pub fn fix_markdown_lint(
    source: &str,
    base_dir: Option<&Path>,
    profile: Option<LintProfile>,
) -> Result<FixReport, crate::Error> {
    let (vars, includes) = load_local_assets(source, base_dir);
    let render_opts = RenderOptions {
        heading_ids: HeadingIds::Docs,
        vars,
        includes,
        ..RenderOptions::default()
    };
    let lint_opts = LintOptions {
        profile,
        ..LintOptions::default()
    };
    fix_lint(source, &render_opts, &lint_opts).map_err(|e| crate::Error::new(e.to_string()))
}

// ============================================================================
// Step 3: SVG-only & DOCX spec fence delegation (`render_fence_svg` / `render_fence`)
// ============================================================================

pub(super) fn source_parts(alt: &ibis_doc_model::AltText) -> Option<(&str, &str)> {
    let (info, source) = alt.description.split_once('\n')?;
    (alt.title == MARKER && !info.trim().is_empty()).then_some((info, source))
}

fn fence_attr_value<'a>(info: &'a str, key: &str) -> Option<&'a str> {
    let rest = info.trim_start();
    let first_ws = rest.find(char::is_whitespace)?;
    let mut s = rest[first_ws..].trim_start();
    while !s.is_empty() {
        let eq_or_ws = s.find(|c: char| c.is_whitespace() || c == '=');
        let tok_end = match eq_or_ws {
            Some(pos) if s.as_bytes()[pos] == b'=' => {
                let after_eq = &s[pos + 1..];
                if let Some(q) = after_eq.as_bytes().first().filter(|&&b| b == b'"' || b == b'\'') {
                    let quote = *q as char;
                    match after_eq[1..].find(quote) {
                        Some(end_q) => pos + 1 + 1 + end_q + 1,
                        None => s.len(),
                    }
                } else {
                    match after_eq.find(char::is_whitespace) {
                        Some(ws) => pos + 1 + ws,
                        None => s.len(),
                    }
                }
            }
            Some(ws) => ws,
            None => s.len(),
        };
        let token = &s[..tok_end];
        if let Some(val) = token.strip_prefix(key).and_then(|tail| tail.strip_prefix('=')) {
            return Some(val.trim_matches(['"', '\'']));
        }
        s = s[tok_end..].trim_start();
    }
    None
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
    let layout = fence_attr_value(info, "layout");
    match lang {
        "packet" | "bitfield" => is_document,
        "geojson" | "topojson" | "svgbob" | "cargo-metadata" | "go-mod-graph"
        | "package-lock" | "markdown-outline" | "json-mindmap" => true,
        "jsoncanvas" => !matches!(layout, Some("tree" | "table" | "list")),
        "trace-waterfall" => !matches!(layout, Some("table" | "list")),
        "gpx" if preview => true,
        "otel-trace" if preview => !matches!(layout, Some("table" | "list")),
        "abnf" if preview => layout != Some("source"),
        "regex" | "regexp" if preview => layout != Some("source"),
        "arazzo" if preview => matches!(layout, Some("diagram" | "svg")),
        "sql-ddl" | "openapi" | "json-schema" | "json" | "markdown" | "md" if diagram => true,
        _ => false,
    }
}

/// Fences rendered via `sorane_mark::render_fence` into native DOCX tables/blocks when targeting
/// Word documents (e.g. `amendment`, `oscal preview`, `csaf preview`, `slsa preview`, `akoma-ntoso preview`,
/// `csvw preview`, `json-ld preview`, `arazzo preview`, `openslo preview`, `cloudevents preview`,
/// `a2a-card preview`, `mcp-tools preview`, `aibom preview`, `k8s preview`, `ansi preview`).
/// Never intercepts plain code fences without `preview`, SVG-delegated fences, or OOXML-native blocks.
pub(super) fn is_delegated_docx_spec_fence(info: &str) -> bool {
    if is_delegated_svg_fence(info, true) {
        return false;
    }
    let mut words = info.split_whitespace();
    let Some(lang) = words.next() else {
        return false;
    };
    let second = words.next();
    let preview = second == Some("preview");
    let layout = fence_attr_value(info, "layout");
    if matches!(layout, Some("source" | "json")) {
        return false;
    }
    if matches!(lang, "amendment" | "law-diff") {
        return true;
    }
    if !preview {
        return false;
    }
    matches!(
        lang,
        "oscal"
            | "csaf"
            | "csaf-vex"
            | "slsa"
            | "in-toto"
            | "intoto"
            | "akoma-ntoso"
            | "akn"
            | "csvw"
            | "json-ld"
            | "jsonld"
            | "arazzo"
            | "openslo"
            | "cloudevents"
            | "cloudevent"
            | "a2a-card"
            | "agent-card"
            | "mcp-tools"
            | "mcp"
            | "aibom"
            | "ml-bom"
            | "cyclonedx"
            | "sbom"
            | "spdx"
            | "sarif"
            | "openvex"
            | "vex"
            | "k8s"
            | "kubernetes"
            | "k8s-manifest"
            | "terraform"
            | "tf"
            | "hcl"
            | "tfplan"
            | "terraform-plan"
            | "github-actions"
            | "docker-compose"
            | "compose"
            | "dockerfile"
            | "egov-law"
            | "law-provision"
            | "diff"
            | "patch"
            | "ansi"
            | "asciicast"
            | "har"
            | "jwt"
            | "jwks"
            | "cron"
            | "crontab"
            | "json"
            | "jsonl"
            | "ndjson"
            | "yaml"
            | "yml"
            | "toml"
            | "xml"
            | "graphql"
            | "jsoncanvas"
            | "trace-waterfall"
            | "otel-trace"
    )
}

/// All fences recognized by `sorane-mark` delegation (used by the CommonMark guard).
#[allow(dead_code)]
pub(super) fn is_dialect_fence(info: &str) -> bool {
    if is_delegated_svg_fence(info, true) || is_delegated_docx_spec_fence(info) {
        return true;
    }
    matches!(
        info.split_whitespace().next(),
        Some(
            "dot"
                | "graphviz"
                | "d2"
                | "ascii-art"
                | "aasvg"
                | "ditaa"
                | "rfc-diagram"
                | "qr"
                | "qrcode"
                | "policy"
                | "policy-list"
                | "policy-refs"
                | "sheet"
                | "overview-sheet"
                | "policy-sheet"
                | "era-timeline"
                | "policy-timeline"
                | "annotated-image"
                | "callout-image"
        )
    )
}

/// Native DOCX block representations extracted from `sorane_mark::render_fence` HTML output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RenderedSpecBlock {
    Heading(String),
    Table {
        caption: Option<String>,
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Paragraph(String),
    Code(String),
}

fn normalize_html_fragment_for_xml(html: &str) -> String {
    let normalized = html
        .replace("<br>", "<br/>")
        .replace("<br >", "<br/>")
        .replace("<hr>", "<hr/>")
        .replace("<hr >", "<hr/>");
    format!("<root>{normalized}</root>")
}

fn format_inline_segment(segment: &str, marker: &str) -> String {
    let trimmed = segment.trim();
    if trimmed.is_empty() {
        segment.to_owned()
    } else {
        let lead_len = segment.len() - segment.trim_start().len();
        let trail_len = segment.len() - segment.trim_end().len();
        let lead = &segment[..lead_len];
        let trail = &segment[segment.len() - trail_len..];
        format!("{lead}{marker}{trimmed}{marker}{trail}")
    }
}

fn wrap_multiline_inline_marker(inner: &str, marker: &str) -> String {
    if !inner.contains("<br>") {
        return format_inline_segment(inner, marker);
    }
    inner
        .split("<br>")
        .map(|part| format_inline_segment(part, marker))
        .collect::<Vec<_>>()
        .join("<br>")
}

fn extract_cell_markdown(node: roxmltree::Node<'_, '_>, out: &mut String) {
    if node.is_text() {
        if let Some(t) = node.text() {
            let mut prev_space = out.ends_with(' ') || out.ends_with('\t');
            for ch in t.chars() {
                if ch == '\n' || ch == '\r' || ch == '\t' || ch == ' ' {
                    if !prev_space && !out.is_empty() && !out.ends_with("<br>") {
                        out.push(' ');
                        prev_space = true;
                    }
                } else {
                    out.push(ch);
                    prev_space = false;
                }
            }
        }
        return;
    }
    if !node.is_element() {
        for child in node.children() {
            extract_cell_markdown(child, out);
        }
        return;
    }
    match node.tag_name().name() {
        "br" => {
            while out.ends_with(' ') {
                out.pop();
            }
            out.push_str("<br>");
        }
        "ins" => {
            let mut inner = String::new();
            for child in node.children() {
                extract_cell_markdown(child, &mut inner);
            }
            out.push_str(&wrap_multiline_inline_marker(&inner, "**"));
        }
        "del" => {
            let mut inner = String::new();
            for child in node.children() {
                extract_cell_markdown(child, &mut inner);
            }
            out.push_str(&wrap_multiline_inline_marker(&inner, "~~"));
        }
        "li" => {
            if !out.is_empty() && !out.ends_with("<br>") {
                out.push_str("<br>");
            }
            out.push_str("• ");
            for child in node.children() {
                extract_cell_markdown(child, out);
            }
        }
        "p" | "div" => {
            if !out.is_empty() && !out.ends_with("<br>") {
                out.push_str("<br>");
            }
            for child in node.children() {
                extract_cell_markdown(child, out);
            }
        }
        _ => {
            for child in node.children() {
                extract_cell_markdown(child, out);
            }
        }
    }
}

fn collect_plain_text(node: roxmltree::Node<'_, '_>, out: &mut String) {
    if let Some(t) = node.text() {
        out.push_str(t);
    }
    if node.is_element() && node.tag_name().name() == "br" {
        out.push('\n');
        return;
    }
    for child in node.children() {
        collect_plain_text(child, out);
    }
}

fn extract_table_block(table: roxmltree::Node<'_, '_>) -> Option<RenderedSpecBlock> {
    let caption = table
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "caption")
        .map(|cap| {
            let mut text = String::new();
            collect_plain_text(cap, &mut text);
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .filter(|s| !s.is_empty());

    let extract_tr = |tr: roxmltree::Node<'_, '_>| -> Vec<String> {
        tr.children()
            .filter(|c| c.is_element() && matches!(c.tag_name().name(), "th" | "td"))
            .map(|cell| {
                let mut text = String::new();
                extract_cell_markdown(cell, &mut text);
                text.trim().to_owned()
            })
            .collect()
    };

    let mut headers: Vec<String> = Vec::new();
    let mut rows: Vec<Vec<String>> = Vec::new();
    for section in table.children().filter(|c| c.is_element()) {
        match section.tag_name().name() {
            "thead" => {
                if let Some(tr) = section
                    .children()
                    .find(|c| c.is_element() && c.tag_name().name() == "tr")
                {
                    headers = extract_tr(tr);
                }
            }
            "tbody" | "tfoot" => {
                for tr in section
                    .children()
                    .filter(|c| c.is_element() && c.tag_name().name() == "tr")
                {
                    let cells = extract_tr(tr);
                    if !cells.is_empty() {
                        rows.push(cells);
                    }
                }
            }
            "tr" => {
                let cells = extract_tr(section);
                if !cells.is_empty() {
                    if headers.is_empty()
                        && section
                            .children()
                            .filter(|c| c.is_element() && matches!(c.tag_name().name(), "th" | "td"))
                            .all(|c| c.tag_name().name() == "th")
                    {
                        headers = cells;
                    } else {
                        rows.push(cells);
                    }
                }
            }
            _ => {}
        }
    }

    if headers.is_empty() && rows.is_empty() {
        return None;
    }
    if headers.is_empty() {
        headers = rows.remove(0);
    }
    let col_count = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0))
        .max(1);
    if headers.len() < col_count {
        headers.resize(col_count, String::new());
    }
    for row in &mut rows {
        if row.len() < col_count {
            row.resize(col_count, String::new());
        }
    }
    Some(RenderedSpecBlock::Table {
        caption,
        headers,
        rows,
    })
}

fn collect_rendered_spec_blocks(node: roxmltree::Node<'_, '_>, out: &mut Vec<RenderedSpecBlock>) {
    for child in node.children().filter(|c| c.is_element()) {
        match child.tag_name().name() {
            "table" => {
                if let Some(mut tbl) = extract_table_block(child) {
                    if let RenderedSpecBlock::Table { caption, .. } = &mut tbl
                        && let (Some(RenderedSpecBlock::Heading(prev)), Some(cap)) =
                            (out.last(), caption.as_deref())
                        && prev == cap
                    {
                        *caption = None;
                    }
                    out.push(tbl);
                }
            }
            "figcaption" | "h2" | "h3" | "h4" => {
                let mut text = String::new();
                collect_plain_text(child, &mut text);
                let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
                if !normalized.is_empty() {
                    out.push(RenderedSpecBlock::Heading(normalized));
                }
            }
            "pre" => {
                let mut text = String::new();
                collect_plain_text(child, &mut text);
                let trimmed = text.trim_end_matches(['\r', '\n']);
                if !trimmed.is_empty() {
                    out.push(RenderedSpecBlock::Code(trimmed.to_owned()));
                }
            }
            "p" => {
                let mut text = String::new();
                collect_plain_text(child, &mut text);
                let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
                if !normalized.is_empty() {
                    out.push(RenderedSpecBlock::Paragraph(normalized));
                }
            }
            "details" if child.attribute("class").is_some_and(|c| c.contains("source")) => {
                // Skip disclosure source wrapper if any; DOCX already renders structured tables.
            }
            _ => collect_rendered_spec_blocks(child, out),
        }
    }
}

/// Render a recognized specification/compliance/legal/diff/terminal fence via `sorane_mark::render_fence`
/// and convert its semantic HTML into native DOCX blocks (`RenderedSpecBlock`).
pub(super) fn render_spec_fence_blocks(info: &str, content: &str) -> Option<Vec<RenderedSpecBlock>> {
    let lang = info.split_whitespace().next()?;
    let force_table = matches!(
        lang,
        "akoma-ntoso"
            | "akn"
            | "egov-law"
            | "law-provision"
            | "github-actions"
            | "docker-compose"
            | "compose"
            | "cyclonedx"
            | "sbom"
            | "spdx"
            | "sarif"
            | "openvex"
            | "vex"
            | "har"
            | "jwt"
            | "jwks"
            | "cron"
            | "crontab"
    ) && fence_attr_value(info, "layout").is_none();

    let effective_info: std::borrow::Cow<'_, str> = if force_table {
        std::borrow::Cow::Owned(format!("{} layout=table", info.trim()))
    } else {
        std::borrow::Cow::Borrowed(info)
    };

    let html = render_fence(content, &effective_info)?.ok()?;
    let wrapped = normalize_html_fragment_for_xml(&html);
    let doc = roxmltree::Document::parse(&wrapped).ok()?;
    let mut blocks = Vec::new();
    collect_rendered_spec_blocks(doc.root_element(), &mut blocks);
    (!blocks.is_empty()).then_some(blocks)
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
            || tok.starts_with("transparent=")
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

    #[test]
    fn single_source_policy_renders_docx_pptx_and_rag_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let chapters = dir.path().join("chapters");
        std::fs::create_dir_all(&chapters).unwrap();
        std::fs::write(
            dir.path().join("facts.yaml"),
            "portal_users: \"8,500万人\"\n",
        )
        .unwrap();
        std::fs::write(
            chapters.join("intro.md"),
            concat!(
                "---\n",
                "title: 共通章\n",
                "---\n\n",
                "# 第1 重点施策\n\n",
                "マイナポータル利用登録数は{{vars.portal_users}}であり、強靭なAX[^ax]を進める。\n\n",
                ":::only[doc]\n",
                "本編専用の詳細記述。\n\n",
                "```policy-refs\n",
                "- 1-27\n",
                "```\n",
                ":::\n\n",
                ":::only[slides]\n",
                "- 概要紙用の要約ポイント（{{vars.portal_users}}）\n",
                ":::\n\n",
                ":::notes\n",
                "発表者メモ: 最新の登録数を口頭補足。\n",
                ":::\n",
            ),
        )
        .unwrap();

        let main_md = concat!(
            "---\n",
            "marp: true\n",
            "title: 令和8年重点計画PoC\n",
            "vars_file: ./facts.yaml\n",
            "---\n\n",
            "::: include chapters/intro.md\n\n",
            ":::only[doc]\n",
            "```policy-list\n",
            "- id: 1-27\n",
            "  title: マイナンバーカードと在留カードとの一体化\n",
            "  overview:\n",
            "    - \"{強靭|きょうじん}な本人確認基盤を整備する。\"\n",
            "  goals:\n",
            "    - 令和8年度中に運用を開始する。\n",
            "  lead_ministry: デジタル庁\n",
            "  related_ministries: [法務省, 出入国在留管理庁]\n",
            "- id: 1-31\n",
            "  title: Visit Japan Web の安定運用\n",
            "  overview: 入国手続のオンライン化を維持する。\n",
            "  lead_ministry: デジタル庁\n",
            "  related_ministries: —\n",
            "```\n",
            ":::\n\n",
            "[^ax]: AIを前提として業務を見直すこと。\n",
        );

        // 1. DOCX path: includes doc, excludes slides/notes, renders 2-col bordered FlowTable + policy-refs
        let opened_docx =
            super::super::open_markdown_with_base_dir(main_md.as_bytes().to_vec(), Some(dir.path()))
                .unwrap();
        let flow = opened_docx.presentation.flow.as_deref().unwrap();
        assert!(!flow.footnotes.is_empty(), "expected native DOCX footnote");
        let policy_tables: Vec<_> = flow
            .body
            .iter()
            .filter_map(|b| match b {
                ibis_doc_model::Block::Table(t) => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(policy_tables.len(), 1, "expected policy-list table");
        assert_eq!(policy_tables[0].columns.len(), 2);
        assert!(policy_tables[0].rows[0].cant_split);

        let all_text: String = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .map(|p| p.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(all_text.contains("8,500万人"), "{all_text}");
        assert!(all_text.contains("本編専用の詳細記述"), "{all_text}");
        assert!(all_text.contains("【施策例】"), "{all_text}");
        assert!(
            all_text.contains("1-27\u{3000}マイナンバーカードと在留カードとの一体化"),
            "{all_text}"
        );
        assert!(all_text.contains("【取組概要】"), "{all_text}");
        assert!(all_text.contains("【主担当府省庁】"), "{all_text}");
        assert!(!all_text.contains("概要紙用の要約ポイント"), "{all_text}");
        assert!(!all_text.contains("発表者メモ"), "{all_text}");

        let has_ruby = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .flat_map(|p| &p.runs)
            .any(|r| matches!(r.kind, ibis_doc_model::FlowRunKind::Ruby { .. }));
        assert!(has_ruby, "expected native ruby inside policy card");

        let docx_bytes = opened_docx
            .source
            .save(&opened_docx.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(docx_bytes.starts_with(b"PK"));

        // 2. PPTX path: includes slides, excludes doc, keeps :::notes in Slide.notes
        let opened_pptx = super::super::open_markdown_presentation_with_base_dir(
            main_md.as_bytes().to_vec(),
            Some(dir.path()),
        )
        .unwrap();
        assert!(!opened_pptx.presentation.slides.is_empty());
        let slide0 = &opened_pptx.presentation.slides[0];
        assert!(slide0.notes.contains("発表者メモ"), "notes={:?}", slide0.notes);
        let slide_text: String = slide0
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(slide_text.contains("概要紙用の要約ポイント（8,500万人）"), "{slide_text}");
        assert!(!slide_text.contains("本編専用の詳細記述"), "{slide_text}");
        let pptx_bytes = opened_pptx
            .source
            .save(&opened_pptx.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(pptx_bytes.starts_with(b"PK"));

        // 3. RAG chunks JSON & JSONL path: footnote attached + policy expanded + metadata populated
        let chunks_json =
            export_markdown_chunks_json(main_md, Some(dir.path()), &[], Some(400)).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&chunks_json).unwrap();
        let chunks = parsed["chunks"].as_array().unwrap();
        assert!(!chunks.is_empty());
        let combined_text: String = chunks
            .iter()
            .filter_map(|c| c["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n---\n");
        assert!(combined_text.contains("AIを前提として業務を見直すこと"), "{combined_text}");
        assert!(combined_text.contains("施策 1-27: マイナンバーカードと在留カードとの一体化"), "{combined_text}");
        assert!(
            chunks
                .iter()
                .any(|c| c["metadata"]["lead_ministries"] == serde_json::json!(["デジタル庁"])),
            "{chunks:#?}"
        );

        let jsonl = export_markdown_chunks_jsonl(
            main_md,
            Some(dir.path()),
            &[],
            Some(400),
            Some("poc.md"),
        )
        .unwrap();
        let first_line: serde_json::Value =
            serde_json::from_str(jsonl.lines().next().unwrap()).unwrap();
        assert_eq!(first_line["doc_id"], "poc.md");
    }

    #[test]
    fn phase2_gov_cabinet_sections_toc_columns_and_table_directives_work() {
        let md = r#"---
title: デジタル社会の実現に向けた重点計画
subtitle: 令和8年7月
date: 令和8年7月21日 閣議決定
author: デジタル庁
style_set: gov-cabinet
cover: true
---

::: toc depth=4

# 第１ 重点計画の位置づけ

本文段落の１字下げを確認する。既に全角空白から始まる段落ではないため字下げされる。

○ ぶら下げインデント対象の丸印項目。複数行に折り返された際も２行目以降が１字分下がって整列することを確認する。

① 丸数字の項目が適切にぶら下げインデントされる。

（１） 括弧数字の項目が適切にぶら下げインデントされる。

ア カタカナ項目が適切にぶら下げインデントされる。

## １．重点戦略の概要

### （１）行政分野の取組

#### ① マイナンバーカード利活用[^fn1]

::: columns 2 widths=40,60
**左原則**: 利用者中心のサービス設計

- 原則１
|||
**右詳細**: 官民連携で推進する。

1. 具体的取組A
:::

<!-- table: cant-split borderless widths=30,70 -->
| 原則 | 内容 |
|---|---|
| 原則１ | 国民本位のデジタル改革 |

::: section break=next-page orientation=portrait columns=1 page_number=1

# 第２ 重点政策一覧

2段組セクションでもTOCやレイアウトが破綻しない[^fn2]。

::: section break=end orientation=landscape columns=2 column_gap=8mm footer="{page}"

[^fn1]: 脚注テキストも小フォント明朝・ぶら下げインデントで組版される。
[^fn2]: 2つ目の脚注テキスト。
"#;

        let opened = super::super::open_markdown(md.as_bytes().to_vec()).unwrap();
        let flow = opened.presentation.flow.as_deref().expect("expected FlowDocument");

        // 1. cover & footer & gov-cabinet profile
        assert!(flow.title_page, "expected title_page=true when cover=true");
        assert!(!flow.footer.is_empty(), "expected default centered footer");
        assert_eq!(flow.styles.defaults_run.east_asian_font.as_deref(), Some("BIZ UDMincho"));
        assert_eq!(flow.styles.defaults_run.size, Some(1050));
        let h1_id = flow.styles.paragraph_style_named("heading 1").unwrap();
        let h1_style = &flow.styles.styles[h1_id];
        assert_eq!(h1_style.run.east_asian_font.as_deref(), Some("BIZ UDGothic"));
        assert_eq!(h1_style.run.bold, Some(true));
        let fn_id = flow.styles.paragraph_style_named("footnote text").unwrap();
        assert_eq!(flow.styles.styles[fn_id].run.size, Some(850));
        assert!(flow.styles.styles[fn_id].para.first_line.unwrap_or(0) < 0);

        // Cover page + page break + TOC + body
        let body_texts: Vec<String> = flow
            .body
            .iter()
            .filter_map(|b| match b {
                ibis_doc_model::Block::Paragraph(p) => Some(p.text()),
                _ => None,
            })
            .collect();
        assert!(
            body_texts.iter().any(|t| t == "デジタル社会の実現に向けた重点計画"),
            "{body_texts:?}"
        );
        assert!(body_texts.iter().any(|t| t == "令和8年7月21日 閣議決定"), "{body_texts:?}");

        // 2. TOC depth=4 includes H1..H4 entries with Tab + PageRef
        let toc_paras: Vec<&ibis_doc_model::FlowParagraph> = flow
            .body
            .iter()
            .filter_map(|b| match b {
                ibis_doc_model::Block::Paragraph(p) => Some(p),
                _ => None,
            })
            .skip_while(|p| !p.field_start.as_deref().is_some_and(|s| s.starts_with("TOC")))
            .take_while(|p| !p.field_end || p.field_start.as_deref().is_some_and(|s| s.starts_with("TOC")))
            .collect();
        assert!(
            toc_paras.len() >= 4,
            "expected H1..H4 in TOC (got {} entries)",
            toc_paras.len()
        );
        let toc_joined: String = toc_paras.iter().map(|p| p.text()).collect::<Vec<_>>().join("\n");
        assert!(toc_joined.contains("マイナンバーカード利活用"), "{toc_joined}");
        assert!(
            toc_paras[0]
                .runs
                .iter()
                .any(|r| matches!(r.kind, ibis_doc_model::FlowRunKind::PageRef { .. })),
            "expected PageRef in TOC entry"
        );
        assert!(
            toc_paras[0]
                .direct
                .tabs
                .iter()
                .any(|t| t.stop.as_ref().is_some_and(|s| s.align == ibis_doc_model::TabAlign::Right)),
            "expected right-aligned tab stop on TOC entry"
        );

        // 3. Japanese 1字下げ & ぶら下げインデント
        let mut checked_body_indent = false;
        let mut checked_circle = false;
        let mut checked_circled_num = false;
        let mut checked_paren_num = false;
        let mut checked_katakana = false;
        for b in &flow.body {
            if let ibis_doc_model::Block::Paragraph(p) = b {
                let t = p.text();
                if t.starts_with("本文段落の１字下げ") {
                    assert!(p.direct.first_line.unwrap_or(0) > 0, "expected 1-em indent: {:?}", p.direct);
                    checked_body_indent = true;
                } else if t.starts_with('○') {
                    assert!(p.direct.left.unwrap_or(0) > 0 && p.direct.first_line.unwrap_or(0) < 0);
                    checked_circle = true;
                } else if t.starts_with("① 丸数字") {
                    assert!(p.direct.left.unwrap_or(0) > 0 && p.direct.first_line.unwrap_or(0) < 0);
                    checked_circled_num = true;
                } else if t.starts_with("（１） 括弧数字") {
                    assert!(p.direct.left.unwrap_or(0) > 0 && p.direct.first_line.unwrap_or(0) < 0);
                    checked_paren_num = true;
                } else if t.starts_with("ア ") {
                    assert!(p.direct.left.unwrap_or(0) > 0 && p.direct.first_line.unwrap_or(0) < 0);
                    checked_katakana = true;
                }
            }
        }
        assert!(
            checked_body_indent && checked_circle && checked_circled_num && checked_paren_num && checked_katakana,
            "missing indent checks: body={checked_body_indent}, circle={checked_circle}, circled={checked_circled_num}, paren={checked_paren_num}, kana={checked_katakana}"
        );

        // 4. ::: columns 2 + <!-- table: cant-split borderless widths=30,70 -->
        let tables: Vec<&ibis_doc_model::FlowTable> = flow
            .body
            .iter()
            .filter_map(|b| match b {
                ibis_doc_model::Block::Table(t) => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(tables.len(), 2, "expected columns table + directive pipe table");
        for tbl in &tables {
            assert_eq!(tbl.columns.len(), 2);
            assert!(tbl.columns[1] > tbl.columns[0], "expected ~40/60 or 30/70 column split: {:?}", tbl.columns);
            assert!(tbl.rows.iter().all(|r| r.cant_split));
            assert!(tbl.borders.iter().all(|b| matches!(b, Some(None))));
        }

        // 5. Final section (break=end orientation=landscape columns=2)
        assert!(flow.page.size.width > flow.page.size.height, "expected landscape page");
        assert_eq!(flow.page.columns.count, 2);

        // 6. Save & reopen .docx roundtrip
        let docx_bytes = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(docx_bytes.starts_with(b"PK"));
        let reopened = crate::read(&docx_bytes).unwrap();
        assert!(reopened.flow.is_some());
    }

    #[test]
    fn phase2_two_column_toc_computes_single_column_tab_width() {
        let md = r#"---
size: a4
orientation: landscape
columns: 2
margins: 20mm
---

::: toc depth=2

# 第一章

## 第一節

::: section break=end orientation=landscape columns=2 column_gap=10mm
"#;
        let opened = super::super::open_markdown(md.as_bytes().to_vec()).unwrap();
        let flow = opened.presentation.flow.as_deref().expect("expected FlowDocument");
        let toc_entry = flow
            .body
            .iter()
            .filter_map(|b| match b {
                ibis_doc_model::Block::Paragraph(p) => Some(p),
                _ => None,
            })
            .find(|p| p.field_start.as_deref().is_some_and(|s| s.starts_with("TOC")))
            .expect("expected TOC entry");
        let tab_pos = toc_entry
            .direct
            .tabs
            .iter()
            .find_map(|t| t.stop.as_ref().map(|s| s.position))
            .expect("expected right tab stop");
        let full_usable = flow.page.size.width - flow.page.left - flow.page.right;
        assert!(
            tab_pos < full_usable / 2,
            "expected 2-column TOC tab width ({tab_pos}) < half usable width ({full_usable})"
        );
    }

    #[test]
    fn phase3_a4_landscape_sheet_roadmap_arch_and_ruby_pptx() {
        let md = r#"---
marp: true
size: A4-landscape
density: sheet
paginate: true
---

# 重点計画の概要（全体像）

{強靭|きょうじん}なデジタル基盤と{利便|りべん}性の向上。

```sheet
legend_frame: 令和8年 重点計画 全体像
banner:
  text: 国民本位のデジタル社会の実現
  sub: AIを前提とした業務改革（AI-Ready）
  color: navy
sidebar:
  title: 共通基盤
  badge: 基盤
  color: teal
  items:
    - ガバメントクラウド
    - ベース・レジストリ
rows:
  - height_ratio: 1.0
    arrow_between: true
    cols:
      - title: 国民向けサービス
        badge: Pillar 1
        color: blue
        items:
          - マイナンバーカード搭載
      - title: 重点分野マトリクス
        kind: matrix
        color: green
        panels:
          - title: 医療
            items:
              - 電子カルテ共有
          - title: 防災
            items:
              - 避難行動支援
          - title: 交通
            items:
              - 自動運転移動サービス
          - title: 教育
            items:
              - 校務DX推進
      - kind: callout-cloud
        title: 目指す姿
        color: purple
        items:
          - 誰一人取り残されない
notes:
  - "※ 令和8年度末を目標に各府省庁が順次展開。"
```

---

# 重点政策の工程表

```roadmap
title: 地方システム標準化・マイナ移行スケジュール
periods: [2025, 2026, 2027, 2028]
releases:
  - period: 2
    label: R8閣議決定
    color: red
dependencies:
  - from_lane: 1
    from_period: 2
    to_lane: 2
    to_period: 3
lanes:
  - label: 自治体標準化
    color: blue
    items:
      - label: 基準適合移行
        start: 1
        span: 2
        row: 1
        style: chevron
      - label: 特定移行フォロー
        start: 3
        span: 2
        row: 2
        style: chevron
  - label: マイナンバー利活用
    color: teal
    items:
      - label: 在留カード一体化
        start: 2
        span: 2
        milestone: true
        style: chevron
```

---

# 官民連携データ連携アーキテクチャ

```arch
title: 行政・民間データ連携基盤
direction: LR
zones:
  - label: 国民・民間
    nodes:
      - id: user
        label: 国民・利用者
        icon: gov:citizen
      - id: cloud_note
        label: 申請手続ゼロ
        shape: cloud
        icon: gov:mynumber
  - label: 政府共通基盤
    nodes:
      - id: da
        label: デジタル庁連携基盤
        icon: gov:agency
edges:
  - from: user
    to: da
    label: TLS 1.3
    style: dashed
    color: red
notes:
  - "※ ガバメントクラウド上の共通API経由で連携。"
```
"#;
        let opened = super::super::open_markdown_presentation(md.as_bytes().to_vec()).unwrap();
        assert_eq!(opened.presentation.slide_size.width, 10_692_000);
        assert_eq!(opened.presentation.slide_size.height, 7_560_000);
        assert_eq!(opened.presentation.slides.len(), 3);

        // Slide 1: ruby superscript annotation + nested overview sheet shapes + legend frame + note
        let slide0_text: String = opened.presentation.slides[0]
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(slide0_text.contains("令和8年 重点計画 全体像"), "{slide0_text}");
        assert!(slide0_text.contains("国民本位のデジタル社会の実現"), "{slide0_text}");
        assert!(slide0_text.contains("ガバメントクラウド"), "{slide0_text}");
        assert!(slide0_text.contains("電子カルテ共有"), "{slide0_text}");
        assert!(slide0_text.contains("令和8年度末を目標"), "{slide0_text}");
        let has_raised_ruby = opened.presentation.slides[0]
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .flat_map(|b| &b.paragraphs)
            .flat_map(|p| &p.runs)
            .any(|r| r.text == "(きょうじん)" && r.style.baseline > 0);
        assert!(has_raised_ruby, "expected superscript ruby annotation in PPTX");

        // Slide 2 & 3: enhanced roadmap + arch
        let slide1_text: String = opened.presentation.slides[1]
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(slide1_text.contains("★ R8閣議決定"), "{slide1_text}");
        assert!(slide1_text.contains("特定移行フォロー"), "{slide1_text}");

        let slide2_text: String = opened.presentation.slides[2]
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join("\n");
        let has_gov_agency_icon = slide2_text.contains("[庁]")
            || opened.presentation.slides[2].shapes.iter().any(|sh| {
                matches!(
                    &sh.kind,
                    ibis_doc_model::ShapeKind::Picture(p) if p.alt_text.title == "gov:agency"
                )
            });
        assert!(has_gov_agency_icon, "expected gov:agency SVG icon or [庁] badge: {slide2_text}");
        assert!(slide2_text.contains("ガバメントクラウド上の共通API経由"), "{slide2_text}");

        // Custom arbitrary WxH preset (`960pt x 680.4pt`)
        let custom_md = "---\nsize: 960pt x 680.4pt\n---\n\n# カスタムA4横\n";
        let custom_pres = super::super::open_markdown_presentation(custom_md.as_bytes().to_vec()).unwrap();
        assert_eq!(custom_pres.presentation.slide_size.width, 12_192_000);
        assert_eq!(custom_pres.presentation.slide_size.height, 8_641_080);

        let pptx_bytes = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(pptx_bytes.starts_with(b"PK"));
        let reopened = crate::read(&pptx_bytes).unwrap();
        assert_eq!(reopened.slides.len(), 3);
    }

    #[test]
    fn phase3_priority_policy_program_four_deliverables_e2e() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("chapters")).unwrap();

        std::fs::write(
            dir.path().join("facts.yaml"),
            concat!(
                "cabinet_date: \"令和8年7月21日 閣議決定\"\n",
                "myportal_users: \"8,500万人\"\n",
                "cloud_deadline: \"令和8年度末\"\n",
            ),
        )
        .unwrap();

        std::fs::write(
            dir.path().join("chapters/ch01.md"),
            concat!(
                ":::only[doc,full,rag]\n",
                "# 第１ デジタル社会の実現に向けた基本的な考え方\n\n",
                "国民本位のAIを前提とした業務改革[^ai]を推進し、マイナポータル利用登録者{{vars.myportal_users}}の基盤を活かす。\n\n",
                "○ 行政手続のオンライン完結を原則とする。\n\n",
                "```policy-refs\n",
                "- id: \"1-27\"\n",
                "- id: \"2-1\"\n",
                "```\n",
                ":::\n\n",
                ":::only[slides,summary]\n",
                "# 令和8年 重点計画の全体像（{{vars.cabinet_date}}）\n\n",
                "```sheet\n",
                "legend_frame: 第１章 全体戦略\n",
                "banner:\n",
                "  text: AI-Readyな行政基盤と{{vars.myportal_users}}規模の国民接点\n",
                "  color: navy\n",
                "cols:\n",
                "  - title: マイナ・在留カード一体化\n",
                "    badge: \"1-27\"\n",
                "    items:\n",
                "      - オンライン完結手続の維持\n",
                "  - title: 自治体システム標準化\n",
                "    badge: \"2-1\"\n",
                "    items:\n",
                "      - \"目標: {{vars.cloud_deadline}}\"\n",
                "```\n",
                ":::\n\n",
                ":::notes\n",
                "閣議決定日 {{vars.cabinet_date}} に基づく概要説明用スクリプト。\n",
                ":::\n",
            ),
        )
        .unwrap();

        std::fs::write(
            dir.path().join("chapters/policies.md"),
            concat!(
                ":::only[doc,full,rag]\n",
                "::: section break=next-page orientation=landscape columns=1 page_number=1\n\n",
                "# 第２ 重点政策一覧\n\n",
                "```policy-list\n",
                "- id: \"1-27\"\n",
                "  title: \"マイナンバーカードと在留カードとの一体化\"\n",
                "  pillar: 行政DX\n",
                "  overview:\n",
                "    - \"{強靭|きょうじん}な在留管理基盤とオンライン手続を実現（{{vars.myportal_users}}基盤連携）。\"\n",
                "  goals:\n",
                "    - \"{{vars.cloud_deadline}}までに機能提供。\"\n",
                "  lead_ministry: デジタル庁\n",
                "  related_ministries: [法務省]\n",
                "  deadline: \"{{vars.cloud_deadline}}\"\n",
                "- id: \"2-1\"\n",
                "  title: \"地方公共団体情報システムの統一・標準化\"\n",
                "  pillar: 自治体DX\n",
                "  overview:\n",
                "    - \"ガバメントクラウド移行と特定移行フォローを実施。\"\n",
                "  goals:\n",
                "    - \"{{vars.cloud_deadline}}目標の達成。\"\n",
                "  lead_ministry: デジタル庁\n",
                "  related_ministries: [総務省]\n",
                "  deadline: \"{{vars.cloud_deadline}}\"\n",
                "```\n",
                ":::\n",
            ),
        )
        .unwrap();

        let main_md = concat!(
            "---\n",
            "title: デジタル社会の実現に向けた重点計画\n",
            "date: \"{{vars.cabinet_date}}\"\n",
            "author: デジタル庁\n",
            "style_set: gov-cabinet\n",
            "cover: true\n",
            "marp: true\n",
            "size: A4-landscape\n",
            "density: sheet\n",
            "vars_file: facts.yaml\n",
            "---\n\n",
            "::: toc depth=2\n\n",
            "::: include chapters/ch01.md\n\n",
            "::: include chapters/policies.md\n\n",
            "::: section break=end orientation=landscape\n\n",
            "[^ai]: 業務プロセスそのものをAI活用前提で見直す考え方（AI-Ready）。\n",
        );

        // Deliverable 1 & 2: 本編 + 重点政策一覧 DOCX (contains both portrait body & landscape policy-list section)
        let opened_docx = super::super::open_markdown_with_base_dir(
            main_md.as_bytes().to_vec(),
            Some(dir.path()),
        )
        .unwrap();
        let flow = opened_docx.presentation.flow.as_deref().unwrap();
        assert!(flow.title_page, "expected cover page");
        assert!(!flow.footnotes.is_empty(), "expected footnote");
        assert!(flow.page.size.width > flow.page.size.height, "expected landscape ending section");
        let policy_tables: Vec<_> = flow
            .body
            .iter()
            .filter_map(|b| match b {
                ibis_doc_model::Block::Table(t) => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(policy_tables.len(), 1, "expected policy-list table");
        assert_eq!(policy_tables[0].columns.len(), 2);
        assert_eq!(policy_tables[0].rows.len(), 1, "expected 1 side-by-side row of 2 policy cards");
        assert_eq!(policy_tables[0].rows[0].cells.len(), 2);
        assert!(policy_tables[0].rows.iter().all(|r| r.cant_split));
        let docx_text: String = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .map(|p| p.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(docx_text.contains("8,500万人"), "{docx_text}");
        assert!(docx_text.contains("1-27\u{3000}マイナンバーカードと在留カードとの一体化"), "{docx_text}");
        assert!(!docx_text.contains("概要説明用スクリプト"), "{docx_text}");
        let docx_bytes = opened_docx
            .source
            .save(&opened_docx.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(docx_bytes.starts_with(b"PK"));

        // Deliverable 3: 概要紙 A4-landscape PPTX
        let opened_pptx = super::super::open_markdown_presentation_with_base_dir(
            main_md.as_bytes().to_vec(),
            Some(dir.path()),
        )
        .unwrap();
        assert_eq!(opened_pptx.presentation.slide_size.width, 10_692_000);
        assert_eq!(opened_pptx.presentation.slide_size.height, 7_560_000);
        assert_eq!(opened_pptx.presentation.slides.len(), 1);
        let slide0 = &opened_pptx.presentation.slides[0];
        assert!(slide0.notes.contains("令和8年7月21日 閣議決定"), "notes={:?}", slide0.notes);
        let slide0_text: String = slide0
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(slide0_text.contains("8,500万人規模の国民接点"), "{slide0_text}");
        assert!(slide0_text.contains("令和8年度末"), "{slide0_text}");
        let pptx_bytes = opened_pptx
            .source
            .save(&opened_pptx.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(pptx_bytes.starts_with(b"PK"));

        // Deliverable 4: RAG JSONL Corpus + simulated retrieval query (policy 1-27 + footnote + shared facts)
        let jsonl = export_markdown_chunks_jsonl(
            main_md,
            Some(dir.path()),
            &[],
            Some(500),
            Some("priority-policy-r8.md"),
        )
        .unwrap();
        let records: Vec<serde_json::Value> = jsonl
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert!(!records.is_empty());

        let policy_hits: Vec<&serde_json::Value> = records
            .iter()
            .filter(|rec| {
                rec["metadata"]["policy_ids"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|v| v == "1-27"))
                    && rec["text"]
                        .as_str()
                        .is_some_and(|t| t.contains("在留カード") && t.contains("8,500万人"))
            })
            .collect();
        assert_eq!(policy_hits.len(), 1, "expected unique hybrid RAG hit for 1-27: {records:#?}");
        assert_eq!(policy_hits[0]["metadata"]["lead_ministries"], serde_json::json!(["デジタル庁"]));
        assert_eq!(policy_hits[0]["metadata"]["deadlines"], serde_json::json!(["令和8年度末"]));

        assert!(
            records.iter().any(|rec| rec["text"].as_str().is_some_and(|t| t.contains("[概要シート]"))),
            "expected expanded overview sheet chunk in RAG JSONL: {records:#?}"
        );

        let fn_hit = records
            .iter()
            .find(|rec| {
                rec["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("8,500万人") && t.contains("AI-Ready"))
            })
            .expect("expected body chunk with attached AI-Ready footnote");
        assert_eq!(fn_hit["doc_id"], "priority-policy-r8.md");
    }

    #[test]
    fn inline_frontmatter_vars_expand_in_frontmatter_and_roundtrip_idempotently() {
        let md = concat!(
            "---\n",
            "marp: true\n",
            "title: Showcase\n",
            "vars:\n",
            "  quarter: \"FY2026 Q2\"\n",
            "  portal: \"https://docs.sorane.dev\"\n",
            "footer: \"{{vars.quarter}} Engineering Vault — {{vars.portal}}\"\n",
            "---\n\n",
            "# {{vars.quarter}} Heading\n\n",
            ":::notes\n",
            "Speaker note only.\n",
            ":::\n\n",
            ":::handout\n",
            "Handout for {{vars.quarter}}.\n",
            ":::\n",
        );

        let selected = select_publication_markdown(
            md,
            Some(Audience::Internal),
            Some(ManualProfile::Instructor),
            CriticMarkup::Preserve,
        )
        .unwrap();
        assert!(
            selected.contains("footer: \"FY2026 Q2 Engineering Vault — https://docs.sorane.dev\""),
            "expected inline vars to expand inside frontmatter: {selected}"
        );

        // Pass 1: MD -> DOCX -> MD
        let opened0 = super::super::open_markdown_with_base_dir(md.as_bytes().to_vec(), None).unwrap();
        let docx1 = opened0
            .source
            .save(&opened0.presentation, crate::SaveOptions::default())
            .unwrap();
        let open1 = crate::open(docx1).unwrap();
        let md1 = super::super::export_presentation_to_markdown(&open1.presentation).unwrap();

        // Pass 2: MD1 -> DOCX -> MD2
        let opened1 = super::super::open_markdown_with_base_dir(md1.as_bytes().to_vec(), None).unwrap();
        let docx2 = opened1
            .source
            .save(&opened1.presentation, crate::SaveOptions::default())
            .unwrap();
        let open2 = crate::open(docx2).unwrap();
        let md2 = super::super::export_presentation_to_markdown(&open2.presentation).unwrap();

        assert_eq!(
            super::super::normalised_gfm_html(&md1),
            super::super::normalised_gfm_html(&md2),
            "DOCX round-trip must be idempotent when frontmatter references inline vars\nmd1:\n{md1}\nmd2:\n{md2}"
        );
    }

    #[test]
    fn v05_showcase_sample_renders_docx_html_ai_markdown_chunks_and_passes_gov_lint() {
        let sample_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../www/samples/soranemark-v05-showcase.md");
        let md = std::fs::read_to_string(&sample_path).unwrap();

        assert_eq!(
            super::detect_lint_profile(&md, Some("soranemark-v05-showcase.md")),
            Some(sorane_mark::LintProfile::GovAccessible)
        );
        let lint_report = super::lint_markdown_with_profile(
            &md,
            sample_path.parent(),
            Some(sorane_mark::LintProfile::GovAccessible),
            true,
        )
        .unwrap();
        assert_eq!(
            lint_report.summary.errors, 0,
            "unexpected gov-accessible errors: {:#?}",
            lint_report.issues
        );
        assert_eq!(
            lint_report.summary.warnings, 0,
            "unexpected gov-accessible warnings: {:#?}",
            lint_report.issues
        );

        let opened = super::super::open_markdown_with_base_dir(
            md.as_bytes().to_vec(),
            sample_path.parent(),
        )
        .unwrap();
        let flow = opened.presentation.flow.as_deref().unwrap();
        let table_count = flow
            .body
            .iter()
            .filter(|b| matches!(b, ibis_doc_model::Block::Table(_)))
            .count();
        assert!(
            table_count >= 12,
            "expected >= 12 native DOCX tables from 0.5.0 showcase specs, got {table_count}"
        );
        let pic_count = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .flat_map(|p| &p.runs)
            .filter(|r| matches!(r.kind, ibis_doc_model::FlowRunKind::Picture { .. }))
            .count();
        assert!(
            pic_count >= 2,
            "expected >= 2 embedded diagram images (arazzo + regex), got {pic_count}"
        );
        let docx_bytes = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(docx_bytes.starts_with(b"PK"));

        let html_out = super::render_markdown_to_html(
            &md,
            &super::MarkdownHtmlOptions {
                base_dir: sample_path.parent(),
                highlight_code: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(html_out.html.contains("<table"));
        assert!(
            html_out.html.contains("<svg") || html_out.html.contains("data:image/svg+xml"),
            "expected SVG diagrams in HTML export"
        );

        let ai_doc = super::export_ai_markdown_document(
            &md,
            &super::AiMarkdownExportOptions {
                base_dir: sample_path.parent(),
                audience: Some(sorane_mark::Audience::External),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            !ai_doc.markdown.contains("内部運用メモ"),
            ":::internal-only must be stripped in External AI markdown: {}",
            ai_doc.markdown
        );
        assert!(
            !ai_doc.markdown.contains("承認担当者名"),
            "[redacted: ...] content must be masked: {}",
            ai_doc.markdown
        );
        assert!(
            ai_doc.markdown.contains("[REDACTED]"),
            "expected [REDACTED] placeholder in External AI markdown"
        );
        assert!(ai_doc.estimated_tokens > 0);

        let chunks_jsonl = super::export_markdown_chunks_jsonl(
            &md,
            sample_path.parent(),
            &[],
            Some(800),
            Some("soranemark-v05-showcase.md"),
        )
        .unwrap();
        assert!(!chunks_jsonl.trim().is_empty());
        for line in chunks_jsonl.lines() {
            let parsed: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(parsed["doc_id"], "soranemark-v05-showcase.md");
        }
    }

    #[test]
    fn llms_txt_and_llms_full_txt_directory_export_works() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("overview.md"),
            "---\ntitle: Overview Guide\nllms_summary: Primary onboarding guide\n---\n\n# Overview Guide\n\nCore platform architecture details.\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("appendix.md"),
            "---\ntitle: Appendix\nllms_summary: Supplemental notes\nllms_optional: true\n---\n\n# Appendix\n\nExtended reference tables.\n",
        )
        .unwrap();

        let out = super::export_directory_llms_txt(
            dir.path(),
            &sorane_mark::LlmsOptions::default(),
            &[],
            None,
        )
        .unwrap();
        assert!(out.llms_txt.contains("overview.md"), "{}", out.llms_txt);
        assert!(out.llms_txt.contains("appendix.md"), "{}", out.llms_txt);
        assert!(out.llms_txt.contains("## Optional"), "{}", out.llms_txt);
        assert!(
            out.llms_full_txt.contains("Core platform architecture details."),
            "{}",
            out.llms_full_txt
        );
        assert!(
            out.llms_full_txt.contains("Extended reference tables."),
            "{}",
            out.llms_full_txt
        );
    }

    #[test]
    fn lint_profiles_sarif_and_auto_fix_work() {
        let gov_bad = "---\nlang: en\n---\n\n# Title\n\n### Skipped\n\n![](pic.png)\n";
        let gov_report = super::lint_markdown_with_profile(
            gov_bad,
            None,
            Some(sorane_mark::LintProfile::GovAccessible),
            false,
        )
        .unwrap();
        assert!(
            gov_report.issues.iter().any(|i| i.rule == "missing-image-alt"),
            "{:?}",
            gov_report.issues
        );
        assert!(
            gov_report.issues.iter().any(|i| i.rule == "heading-level-skip"),
            "{:?}",
            gov_report.issues
        );

        let sarif = super::lint_markdown_sarif("spec.md", &gov_report);
        assert_eq!(sarif["version"], "2.1.0");
        assert!(
            !sarif["runs"][0]["results"].as_array().unwrap().is_empty(),
            "{sarif:#?}"
        );

        assert_eq!(
            super::detect_lint_profile("Body only", Some("SKILL.md")),
            Some(sorane_mark::LintProfile::AgentSkill)
        );
        let skill_report = super::lint_markdown_with_profile(
            "Body only",
            None,
            Some(sorane_mark::LintProfile::AgentSkill),
            false,
        )
        .unwrap();
        assert!(
            skill_report
                .issues
                .iter()
                .any(|i| i.rule == "skill-missing-front-matter"),
            "{:?}",
            skill_report.issues
        );

        assert_eq!(
            super::detect_lint_profile("Body only", Some("adr/0001-choice.md")),
            Some(sorane_mark::LintProfile::Madr)
        );
        let madr_report = super::lint_markdown_with_profile(
            "Body only",
            None,
            Some(sorane_mark::LintProfile::Madr),
            false,
        )
        .unwrap();
        assert!(
            madr_report
                .issues
                .iter()
                .any(|i| i.rule == "madr-missing-h1"),
            "{:?}",
            madr_report.issues
        );

        let fixed = super::fix_markdown_lint(
            gov_bad,
            None,
            Some(sorane_mark::LintProfile::GovAccessible),
        )
        .unwrap();
        assert!(!fixed.applied.is_empty(), "{fixed:?}");
        assert!(fixed.source.contains("## Skipped"), "{}", fixed.source);
        assert!(fixed.source.contains("![Image](pic.png)"), "{}", fixed.source);
    }

    #[test]
    fn arazzo_diagram_and_regex_preview_roundtrip_losslessly_through_docx() {
        let md = concat!(
            "# Diagram Roundtrip\n\n",
            "```arazzo preview layout=diagram alt=\"Order flow diagram\"\n",
            "arazzo: \"1.0.1\"\n",
            "info:\n",
            "  title: Order Flow\n",
            "  version: \"1.0.0\"\n",
            "sourceDescriptions:\n",
            "  - name: api\n",
            "    type: openapi\n",
            "    url: https://api.example.org/openapi.yaml\n",
            "workflows:\n",
            "  - workflowId: submitOrder\n",
            "    steps:\n",
            "      - stepId: postOrder\n",
            "        operationId: $sourceDescriptions.api.createOrder\n",
            "        successCriteria:\n",
            "          - condition: $statusCode == 201\n",
            "```\n\n",
            "```regex preview alt=\"Year-month regex\"\n",
            "/^(?P<year>\\d{4})-(?P<month>0[1-9]|1[0-2])$/\n",
            "```\n",
        );

        let opened = super::super::open_markdown_with_base_dir(md.as_bytes().to_vec(), None).unwrap();
        let flow = opened.presentation.flow.as_deref().unwrap();
        let pics = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .flat_map(|p| &p.runs)
            .filter(|r| matches!(r.kind, ibis_doc_model::FlowRunKind::Picture { .. }))
            .count();
        assert_eq!(pics, 2, "expected 2 SVG diagrams embedded in DOCX");

        let docx_bytes = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        let reopened = crate::open(docx_bytes).unwrap();
        let roundtripped =
            super::super::export_presentation_to_markdown(&reopened.presentation).unwrap();
        assert!(
            roundtripped.contains("```arazzo preview"),
            "missing arazzo fence on roundtrip:\n{roundtripped}"
        );
        assert!(
            roundtripped.contains("submitOrder"),
            "missing arazzo body on roundtrip:\n{roundtripped}"
        );
        assert!(
            roundtripped.contains("```regex preview"),
            "missing regex fence on roundtrip:\n{roundtripped}"
        );
        assert!(
            roundtripped.contains("(?P<year>"),
            "missing regex body on roundtrip:\n{roundtripped}"
        );
    }

    #[test]
    fn qr_transparent_attribute_delegates_to_sorane_mark() {
        assert!(super::should_delegate_qr("qr transparent=light"));
        assert!(!super::should_delegate_qr("qr"));

        let md = "# QR Sample\n\n```qr transparent=light\nhttps://docs.sorane.dev\n```\n";
        let opened = super::super::open_markdown_with_base_dir(md.as_bytes().to_vec(), None).unwrap();
        let flow = opened.presentation.flow.as_deref().unwrap();
        let has_picture = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .flat_map(|p| &p.runs)
            .any(|r| matches!(r.kind, ibis_doc_model::FlowRunKind::Picture { .. }));
        assert!(has_picture, "expected delegated transparent QR image in DOCX");
        let docx_bytes = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(docx_bytes.starts_with(b"PK"));
    }
}
