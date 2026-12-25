// SPDX-License-Identifier: AGPL-3.0-only
//! In-process LSP provider backed by `sorane-mark` 0.14.0 (`analyze` + `lint` + `fence_capabilities` + `fence_specs`)
//! plus host extension fence specs (`sorane-gov-xml` 0.12.0).
//!
//! Works identically on native desktop and WASM without spawning an external
//! `sorane-lsp` process:
//! - [`SoraneMarkSemanticTokensProvider`] maps `sorane_mark::analyze` structural
//!   spans (headings, visual/code fences, links, images, labels, footnotes, table
//!   headers) into LSP `SemanticTokens` resolved by `gpui-base`'s `HighlightTheme`.
//! - [`SoraneMarkHoverProvider`] surfaces fence/link/entity-ref/heading/label metadata on hover.
//! - [`sync_sorane_mark_diagnostics`] pushes `sorane_mark::lint` issues into
//!   `EditorState::diagnostics_mut()`.

use std::ops::Range;
use std::rc::Rc;

use anyhow::Result;
use gpui_kit::component::input::{
    DocumentRangeSemanticTokensProvider, EditorState, HoverProvider, Rope,
};
use gpui_kit::{App, Task, Window};
use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionTextEdit, Diagnostic as LspDiagnostic,
    DiagnosticSeverity as LspDiagnosticSeverity, Documentation, Hover, HoverContents,
    MarkupContent, MarkupKind, NumberOrString, Position, Range as LspRange, SemanticToken,
    SemanticTokenType, SemanticTokens, SemanticTokensLegend, TextEdit,
};
use sorane_mark::{LintSeverity, RenderOptions, TextSpan};

const TOKEN_TITLE: u32 = 0;
const TOKEN_KEYWORD: u32 = 1;
const TOKEN_PROPERTY: u32 = 2;
const TOKEN_LINK_TEXT: u32 = 3;
const TOKEN_LINK_URI: u32 = 4;
const TOKEN_FUNCTION: u32 = 5;
const TOKEN_STRING: u32 = 6;

pub fn semantic_tokens_legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: vec![
            SemanticTokenType::new("title"),
            SemanticTokenType::new("keyword"),
            SemanticTokenType::new("property"),
            SemanticTokenType::new("link_text"),
            SemanticTokenType::new("link_uri"),
            SemanticTokenType::new("function"),
            SemanticTokenType::new("string"),
        ],
        token_modifiers: Vec::new(),
    }
}

struct LineMap {
    starts: Vec<usize>,
}

impl LineMap {
    fn new(text: &str) -> Self {
        let mut starts = vec![0];
        for (idx, b) in text.bytes().enumerate() {
            if b == b'\n' {
                starts.push(idx + 1);
            }
        }
        Self { starts }
    }

    fn position_at(&self, text: &str, byte_offset: usize) -> Position {
        let clamped = clamp_char_boundary(text, byte_offset.min(text.len()));
        let line_idx = self
            .starts
            .partition_point(|&start| start <= clamped)
            .saturating_sub(1);
        let line_start = self.starts[line_idx];
        let utf16_col: u32 = text[line_start..clamped]
            .chars()
            .map(|c| c.len_utf16() as u32)
            .sum();
        Position::new(line_idx as u32, utf16_col)
    }

    fn first_line_end(&self, text: &str, line_idx: usize) -> usize {
        let next_start = self
            .starts
            .get(line_idx + 1)
            .copied()
            .unwrap_or(text.len());
        let mut end = next_start;
        if end > 0 && text.as_bytes().get(end - 1) == Some(&b'\n') {
            end -= 1;
        }
        if end > 0 && text.as_bytes().get(end - 1) == Some(&b'\r') {
            end -= 1;
        }
        end
    }
}

fn clamp_char_boundary(text: &str, mut offset: usize) -> usize {
    offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RawToken {
    line: u32,
    start_char: u32,
    length: u32,
    token_type: u32,
}

fn push_span_first_line(
    out: &mut Vec<RawToken>,
    text: &str,
    map: &LineMap,
    span: &TextSpan,
    token_type: u32,
) {
    if span.start >= span.end || span.start >= text.len() {
        return;
    }
    let start_pos = map.position_at(text, span.start);
    let line_end_byte = map.first_line_end(text, start_pos.line as usize);
    let end_byte = span.end.min(line_end_byte);
    if end_byte <= span.start {
        return;
    }
    let end_pos = map.position_at(text, end_byte);
    if end_pos.line == start_pos.line && end_pos.character > start_pos.character {
        out.push(RawToken {
            line: start_pos.line,
            start_char: start_pos.character,
            length: end_pos.character - start_pos.character,
            token_type,
        });
    }
}

pub fn build_semantic_tokens(source: &str) -> SemanticTokens {
    let Ok(analysis) = sorane_mark::analyze(source, &RenderOptions::default()) else {
        return SemanticTokens {
            result_id: None,
            data: Vec::new(),
        };
    };
    let map = LineMap::new(source);
    let mut raw = Vec::new();

    for heading in &analysis.headings {
        push_span_first_line(&mut raw, source, &map, &heading.span, TOKEN_TITLE);
    }
    for label in &analysis.labels {
        push_span_first_line(&mut raw, source, &map, &label.span, TOKEN_PROPERTY);
    }
    for link in &analysis.links {
        push_span_first_line(&mut raw, source, &map, &link.span, TOKEN_LINK_TEXT);
    }
    for image in &analysis.images {
        push_span_first_line(&mut raw, source, &map, &image.span, TOKEN_LINK_URI);
    }
    for fence in &analysis.fences {
        let tok = if fence.is_visual {
            TOKEN_KEYWORD
        } else {
            TOKEN_FUNCTION
        };
        push_span_first_line(&mut raw, source, &map, &fence.span, tok);
    }
    for footnote in &analysis.footnotes {
        for span in footnote.defined.iter().chain(footnote.references.iter()) {
            push_span_first_line(&mut raw, source, &map, span, TOKEN_LINK_URI);
        }
    }
    for table in &analysis.tables {
        for cell in &table.header_cells {
            if !cell.covered_by_span {
                push_span_first_line(&mut raw, source, &map, &cell.span, TOKEN_STRING);
            }
        }
    }

    raw.sort_by_key(|t| (t.line, t.start_char, t.token_type));

    let mut data = Vec::with_capacity(raw.len());
    let mut prev_line = 0u32;
    let mut prev_start = 0u32;
    for tok in raw {
        let delta_line = tok.line - prev_line;
        let delta_start = if delta_line == 0 {
            tok.start_char.saturating_sub(prev_start)
        } else {
            tok.start_char
        };
        data.push(SemanticToken {
            delta_line,
            delta_start,
            length: tok.length,
            token_type: tok.token_type,
            token_modifiers_bitset: 0,
        });
        prev_line = tok.line;
        prev_start = tok.start_char;
    }

    SemanticTokens {
        result_id: None,
        data,
    }
}

pub fn build_hover_markdown(source: &str, offset: usize) -> Option<(Range<usize>, String)> {
    let analysis = sorane_mark::analyze(source, &RenderOptions::default()).ok()?;
    for link in &analysis.links {
        if (link.span.start..link.span.end).contains(&offset) {
            let label = match link.kind {
                sorane_mark::LinkKind::EntityRef => {
                    format!("**Entity Reference** (`@{}`)", link.target)
                }
                sorane_mark::LinkKind::Citation => {
                    format!("**Citation** (`{}`)", link.target)
                }
                _ => format!("**{:?}** -> `{}`", link.kind, link.target),
            };
            return Some((link.span.start..link.span.end, label));
        }
    }
    for label in &analysis.labels {
        if (label.span.start..label.span.end).contains(&offset) {
            return Some((
                label.span.start..label.span.end,
                format!("**Label ({:?})** `#{}`", label.kind, label.id),
            ));
        }
    }
    for fence in &analysis.fences {
        if (fence.span.start..fence.span.end).contains(&offset) {
            let caps =
                ibis_formats::markdown::sorane_mark_bridge::unified_fence_capabilities(&fence.info);
            let ext_spec = ibis_formats::markdown::sorane_mark_bridge::lookup_extension_fence_spec(
                &fence.language,
            );
            let kind = if fence.is_visual {
                "Sorane Visual / Diagram Fence"
            } else if sorane_mark::lookup_fence_spec(&fence.language).is_some()
                || ext_spec.is_some()
            {
                "Sorane Visual / Specification Fence"
            } else {
                "Code Fence"
            };
            let lines = fence.source.lines().count();
            let mut md = format!("**{kind}** (`{}`) — {lines} lines", fence.language);
            if let Some(c) = caps {
                md.push_str(&format!(
                    "\n\nOutput: `{:?}` (mode: `{:?}`)",
                    c.output_kind, c.preferred_document_mode
                ));
                if c.produces_svg {
                    md.push_str(" (SVG)");
                }
                if c.is_extension
                    && let Some(ext) = ext_spec
                {
                    md.push_str(&format!("\n\nExtension provider: `{}`", ext.provider));
                }
            } else if let Some(ext) = ext_spec {
                md.push_str(&format!("\n\nExtension provider: `{}`", ext.provider));
            }
            if let Some(spec) = sorane_mark::lookup_fence_spec(&fence.language) {
                md.push_str("\n\n");
                md.push_str(&spec.summary);
                if !spec.language.eq_ignore_ascii_case(spec.canonical) {
                    md.push_str(&format!("\n\nCanonical fence: `{}`", spec.canonical));
                }
                if spec.requires_preview {
                    md.push_str("\n\n*Requires `preview` keyword after the language identifier.*");
                }
                if !spec.attributes.is_empty() {
                    md.push_str("\n\n**Attributes:**\n");
                    for &(attr, desc) in spec.attributes.iter().take(6) {
                        md.push_str(&format!("- `{attr}` — {desc}\n"));
                    }
                }
            } else if let Some(ext) = ext_spec {
                md.push_str("\n\n");
                md.push_str(ext.summary);
                if !ext.attributes.is_empty() {
                    md.push_str("\n\n**Attributes:**\n");
                    for &(attr, desc) in ext.attributes.iter().take(6) {
                        md.push_str(&format!("- `{attr}` — {desc}\n"));
                    }
                }
            }
            return Some((fence.span.start..fence.span.end, md));
        }
    }
    for heading in &analysis.headings {
        if (heading.span.start..heading.span.end).contains(&offset) {
            return Some((
                heading.span.start..heading.span.end,
                format!("**H{}** `{}` (`#{}`)", heading.level, heading.text, heading.id),
            ));
        }
    }
    None
}

pub fn is_fence_completion_trigger(new_text: &str) -> bool {
    !new_text.is_empty()
        && (new_text.contains('`')
            || new_text.contains('~')
            || new_text.contains(' ')
            || new_text.contains('=')
            || new_text.contains('-')
            || new_text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

fn is_inside_open_fence_before(before_line: &str) -> bool {
    let mut open: Option<(char, usize)> = None;
    for raw in before_line.lines() {
        let trimmed = raw.trim_start_matches(' ');
        let leading = raw.len() - trimmed.len();
        if leading > 3 {
            continue;
        }
        let Some(first) = trimmed.chars().next() else {
            continue;
        };
        if first != '`' && first != '~' {
            continue;
        }
        let run = trimmed.chars().take_while(|&c| c == first).count();
        if run < 3 {
            continue;
        }
        let after = trimmed[run..].trim();
        match open {
            None => {
                if first == '`' && after.contains('`') {
                    continue;
                }
                open = Some((first, run));
            }
            Some((open_ch, open_len)) => {
                if first == open_ch && run >= open_len && after.is_empty() {
                    open = None;
                }
            }
        }
    }
    open.is_some()
}

fn format_fence_spec_docs(spec: &sorane_mark::FenceSpec) -> Option<Documentation> {
    if spec.attributes.is_empty() && spec.language == spec.canonical && !spec.requires_preview {
        return None;
    }
    let mut md = spec.summary.to_string();
    if spec.language != spec.canonical {
        md.push_str(&format!("\n\nAlias for `{}`", spec.canonical));
    }
    if spec.requires_preview {
        md.push_str("\n\nUsage: ```` ```");
        md.push_str(spec.language);
        md.push_str(" preview ````");
    }
    if !spec.attributes.is_empty() {
        md.push_str("\n\n**Supported attributes:**\n");
        for &(attr, desc) in spec.attributes.iter().take(8) {
            md.push_str(&format!("- `{attr}` — {desc}\n"));
        }
    }
    Some(Documentation::MarkupContent(MarkupContent {
        kind: MarkupKind::Markdown,
        value: md,
    }))
}

fn format_extension_fence_docs(
    spec: &ibis_formats::markdown::sorane_mark_bridge::ExtensionFenceSpec,
) -> Option<Documentation> {
    let mut md = format!("{}\n\nExtension provider: `{}`", spec.summary, spec.provider);
    if !spec.attributes.is_empty() {
        md.push_str("\n\n**Supported attributes:**\n");
        for &(attr, desc) in spec.attributes.iter().take(8) {
            md.push_str(&format!("- `{attr}` — {desc}\n"));
        }
    }
    Some(Documentation::MarkupContent(MarkupContent {
        kind: MarkupKind::Markdown,
        value: md,
    }))
}

/// Complete built-in `sorane-mark` fence languages, host extension fences (`sorane-gov-xml`),
/// and per-fence attributes.
/// Always populates `CompletionTextEdit::Edit` so `gpui-kit` replaces the typed prefix cleanly.
pub fn build_fence_completions(source: &str, offset: usize) -> Vec<CompletionItem> {
    let offset = clamp_char_boundary(source, offset);
    let line_start = source[..offset].rfind('\n').map_or(0, |i| i + 1);
    if is_inside_open_fence_before(&source[..line_start]) {
        return Vec::new();
    }
    let line_prefix = &source[line_start..offset];
    let indent = line_prefix.bytes().take_while(|&b| b == b' ').count();
    if indent > 3 {
        return Vec::new();
    }
    let after_indent = &line_prefix[indent..];
    let Some(fence_ch) = after_indent.chars().next().filter(|&c| c == '`' || c == '~') else {
        return Vec::new();
    };
    let fence_len = after_indent.chars().take_while(|&c| c == fence_ch).count();
    if fence_len < 3 {
        return Vec::new();
    }
    let after_marker = &after_indent[fence_len..];
    if fence_ch == '`' && after_marker.contains('`') {
        return Vec::new();
    }

    let leading_ws = after_marker
        .char_indices()
        .find(|(_, c)| !c.is_whitespace())
        .map_or(after_marker.len(), |(idx, _)| idx);
    let lang_start = offset - after_marker.len() + leading_ws;
    let typed_info = &after_marker[leading_ws..];
    let map = LineMap::new(source);

    if !typed_info.chars().any(char::is_whitespace) {
        let prefix_lower = typed_info.to_ascii_lowercase();
        let replace_range = LspRange::new(
            map.position_at(source, lang_start),
            map.position_at(source, offset),
        );
        let specs = sorane_mark::fence_specs();
        let ext_specs = ibis_formats::markdown::sorane_mark_bridge::extension_fence_specs();
        let mut items: Vec<CompletionItem> = specs
            .iter()
            .filter(|s| prefix_lower.is_empty() || s.language.starts_with(&prefix_lower))
            .map(|spec| {
                let new_text = if spec.requires_preview {
                    format!("{} preview", spec.language)
                } else {
                    spec.language.to_string()
                };
                let filter_text = new_text
                    .to_ascii_lowercase()
                    .starts_with(&prefix_lower)
                    .then(|| typed_info.to_owned());
                CompletionItem {
                    label: new_text.clone(),
                    kind: Some(CompletionItemKind::KEYWORD),
                    detail: Some(spec.summary.to_string()),
                    documentation: format_fence_spec_docs(spec),
                    filter_text,
                    text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                        range: replace_range,
                        new_text,
                    })),
                    ..Default::default()
                }
            })
            .collect();
        for ext in ext_specs
            .iter()
            .filter(|s| prefix_lower.is_empty() || s.language.starts_with(&prefix_lower))
        {
            let new_text = ext.language.to_string();
            let filter_text = new_text
                .to_ascii_lowercase()
                .starts_with(&prefix_lower)
                .then(|| typed_info.to_owned());
            items.push(CompletionItem {
                label: new_text.clone(),
                kind: Some(CompletionItemKind::KEYWORD),
                detail: Some(ext.summary.to_string()),
                documentation: format_extension_fence_docs(ext),
                filter_text,
                text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                    range: replace_range,
                    new_text,
                })),
                ..Default::default()
            });
        }
        if items.is_empty() && !prefix_lower.is_empty() {
            for spec in specs.iter().filter(|s| s.language.contains(&prefix_lower)) {
                let new_text = if spec.requires_preview {
                    format!("{} preview", spec.language)
                } else {
                    spec.language.to_string()
                };
                items.push(CompletionItem {
                    label: new_text.clone(),
                    kind: Some(CompletionItemKind::KEYWORD),
                    detail: Some(spec.summary.to_string()),
                    documentation: format_fence_spec_docs(spec),
                    filter_text: None,
                    text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                        range: replace_range,
                        new_text,
                    })),
                    ..Default::default()
                });
            }
            for ext in ext_specs
                .iter()
                .filter(|s| s.language.contains(&prefix_lower))
            {
                let new_text = ext.language.to_string();
                items.push(CompletionItem {
                    label: new_text.clone(),
                    kind: Some(CompletionItemKind::KEYWORD),
                    detail: Some(ext.summary.to_string()),
                    documentation: format_extension_fence_docs(ext),
                    filter_text: None,
                    text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                        range: replace_range,
                        new_text,
                    })),
                    ..Default::default()
                });
            }
        }
        items.truncate(50);
        return items;
    }

    let Some(lang) = typed_info.split_whitespace().next() else {
        return Vec::new();
    };
    let (requires_preview, attributes): (bool, &[(&str, &str)]) =
        if let Some(spec) = sorane_mark::lookup_fence_spec(lang) {
            (spec.requires_preview, spec.attributes)
        } else if let Some(ext) =
            ibis_formats::markdown::sorane_mark_bridge::lookup_extension_fence_spec(lang)
        {
            (false, ext.attributes)
        } else {
            return Vec::new();
        };
    let ends_with_ws = typed_info.chars().last().is_some_and(char::is_whitespace);
    let (tok_start, tok_prefix) = if ends_with_ws {
        (offset, "")
    } else if let Some((last_ws_idx, ch)) = typed_info.char_indices().rfind(|(_, c)| c.is_whitespace())
    {
        let start_in_typed = last_ws_idx + ch.len_utf8();
        (lang_start + start_in_typed, &typed_info[start_in_typed..])
    } else {
        return Vec::new();
    };

    let replace_range = LspRange::new(
        map.position_at(source, tok_start),
        map.position_at(source, offset),
    );
    let tok_prefix_lower = tok_prefix.to_ascii_lowercase();
    let existing_before = &typed_info[lang.len()..(tok_start - lang_start)];
    let has_preview = existing_before.split_whitespace().any(|t| t == "preview");

    let mut items = Vec::new();
    if requires_preview
        && !has_preview
        && (tok_prefix_lower.is_empty() || "preview".starts_with(&tok_prefix_lower))
    {
        items.push(CompletionItem {
            label: "preview".to_string(),
            kind: Some(CompletionItemKind::KEYWORD),
            detail: Some("Enable structured preview rendering for this fence".to_string()),
            filter_text: "preview"
                .starts_with(&tok_prefix_lower)
                .then(|| tok_prefix.to_owned()),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range: replace_range,
                new_text: "preview".to_string(),
            })),
            ..Default::default()
        });
    }
    for &(attr, desc) in attributes {
        let attr_lower = attr.to_ascii_lowercase();
        if !tok_prefix_lower.is_empty()
            && !attr_lower.starts_with(&tok_prefix_lower)
            && !attr_lower.contains(&tok_prefix_lower)
        {
            continue;
        }
        items.push(CompletionItem {
            label: attr.to_string(),
            kind: Some(CompletionItemKind::PROPERTY),
            detail: Some(desc.to_string()),
            filter_text: attr_lower
                .starts_with(&tok_prefix_lower)
                .then(|| tok_prefix.to_owned()),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range: replace_range,
                new_text: attr.to_string(),
            })),
            ..Default::default()
        });
    }
    items
}

pub struct SoraneMarkSemanticTokensProvider;

impl DocumentRangeSemanticTokensProvider for SoraneMarkSemanticTokensProvider {
    fn legend(&self) -> SemanticTokensLegend {
        semantic_tokens_legend()
    }

    fn semantic_tokens(
        &self,
        text: &Rope,
        _range: Range<usize>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<SemanticTokens>> {
        let source = text.to_string();
        Task::ready(Ok(build_semantic_tokens(&source)))
    }
}

pub struct SoraneMarkHoverProvider;

impl HoverProvider for SoraneMarkHoverProvider {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<Option<Hover>>> {
        let source = text.to_string();
        let Some((span, md)) = build_hover_markdown(&source, offset) else {
            return Task::ready(Ok(None));
        };
        let map = LineMap::new(&source);
        let range = LspRange::new(
            map.position_at(&source, span.start),
            map.position_at(&source, span.end),
        );
        Task::ready(Ok(Some(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: md,
            }),
            range: Some(range),
        })))
    }
}

fn base_dir_for_path(file_path: Option<&str>) -> Option<&std::path::Path> {
    #[cfg(not(target_family = "wasm"))]
    {
        let raw = file_path?;
        let p = std::path::Path::new(raw);
        p.parent().filter(|parent| !parent.as_os_str().is_empty() && parent.exists())
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = file_path;
        None
    }
}

pub fn collect_lint_diagnostics_with_profile(
    source: &str,
    file_name: Option<&str>,
) -> Vec<LspDiagnostic> {
    let base_dir = base_dir_for_path(file_name);
    let (render_opts, lint_opts) = ibis_formats::markdown::sorane_mark_bridge::discover_lint_options(
        source,
        base_dir,
        file_name,
        None,
        false,
    );
    let Ok(report) = sorane_mark::lint(source, &render_opts, &lint_opts) else {
        return Vec::new();
    };
    let map = LineMap::new(source);
    report
        .issues
        .into_iter()
        .map(|issue| {
            let start = map.position_at(source, issue.start);
            let mut end = map.position_at(source, issue.end);
            if end <= start {
                end = Position::new(start.line, start.character + 1);
            }
            let severity = match issue.severity {
                LintSeverity::Error => LspDiagnosticSeverity::ERROR,
                LintSeverity::Warning => LspDiagnosticSeverity::WARNING,
                LintSeverity::Info => LspDiagnosticSeverity::INFORMATION,
            };
            LspDiagnostic {
                range: LspRange::new(start, end),
                severity: Some(severity),
                code: Some(NumberOrString::String(issue.rule)),
                source: Some("sorane-mark".to_string()),
                message: issue.message,
                ..Default::default()
            }
        })
        .collect()
}

/// Apply safe, non-destructive `sorane-mark` lint auto-fixes (Quick Fix) to `source`.
pub fn apply_lint_quick_fixes(
    source: &str,
    file_path: Option<&str>,
) -> Option<sorane_mark::FixReport> {
    let base_dir = base_dir_for_path(file_path);
    let profile = ibis_formats::markdown::detect_lint_profile(source, file_path);
    ibis_formats::markdown::fix_markdown_lint(source, base_dir, profile).ok()
}

/// Build block-level `sorane-mark` source map spans for editor navigation & preview sync.
pub fn build_sorane_source_map(source: &str) -> Option<sorane_mark::DocumentSourceMap> {
    sorane_mark::source_map(source, &RenderOptions::default()).ok()
}

pub fn collect_lint_diagnostics(source: &str) -> Vec<LspDiagnostic> {
    collect_lint_diagnostics_with_profile(source, None)
}

pub fn sync_sorane_mark_diagnostics_with_path(
    state: &mut EditorState,
    text: &str,
    file_name: Option<&str>,
) {
    let diagnostics = collect_lint_diagnostics_with_profile(text, file_name);
    if let Some(set) = state.diagnostics_mut() {
        set.clear();
        for diag in diagnostics {
            set.push(diag);
        }
    }
}

pub fn sync_sorane_mark_diagnostics(state: &mut EditorState, text: &str) {
    sync_sorane_mark_diagnostics_with_path(state, text, None);
}

pub fn attach_sorane_mark_lsp_with_path(
    state: &mut EditorState,
    initial_text: &str,
    file_name: Option<&str>,
) {
    let lsp = state.lsp_mut();
    lsp.semantic_tokens_provider = Some(Rc::new(SoraneMarkSemanticTokensProvider));
    lsp.hover_provider = Some(Rc::new(SoraneMarkHoverProvider));
    sync_sorane_mark_diagnostics_with_path(state, initial_text, file_name);
}

pub fn attach_sorane_mark_lsp(state: &mut EditorState, initial_text: &str) {
    attach_sorane_mark_lsp_with_path(state, initial_text, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_tokens_cover_headings_fences_links_and_tables() {
        let md = "\
# Overview {#overview}

See [Guide](#overview) and ![Diagram](arch.png).

```mermaid
graph LR
  A --> B
```

| ColA | ColB |
| --- | --- |
| 1 | 2 |
";
        let tokens = build_semantic_tokens(md);
        assert!(!tokens.data.is_empty());
        // Heading at line 0
        assert_eq!(tokens.data[0].delta_line, 0);
        assert_eq!(tokens.data[0].token_type, TOKEN_TITLE);
    }

    #[test]
    fn hover_identifies_visual_and_v05_spec_fences() {
        let md = concat!(
            "# Intro\n\n",
            "```mermaid\ngraph TD\n  A-->B\n```\n\n",
            "```oscal preview\n{\"catalog\":{\"uuid\":\"1\",\"metadata\":{\"title\":\"Sec\"}}}\n```\n\n",
            "```arazzo preview layout=diagram\narazzo: 1.0.1\ninfo: { title: Flow, version: 1.0.0 }\nworkflows:\n  - workflowId: w\n    steps:\n      - stepId: s\n        operationId: op\n```\n\n",
            "```regex preview\n^[a-z]+$\n```\n",
        );
        let heading_hover = build_hover_markdown(md, 2).expect("heading hover");
        assert!(heading_hover.1.contains("H1"));
        let mermaid_pos = md.find("mermaid").unwrap();
        let mermaid_hover = build_hover_markdown(md, mermaid_pos).expect("mermaid hover");
        assert!(mermaid_hover.1.contains("Sorane Visual"));

        let oscal_pos = md.find("oscal").unwrap();
        let oscal_hover = build_hover_markdown(md, oscal_pos).expect("oscal hover");
        assert!(oscal_hover.1.contains("OSCAL"), "{}", oscal_hover.1);
        assert!(oscal_hover.1.contains("preview"), "{}", oscal_hover.1);

        let arazzo_pos = md.find("arazzo").unwrap();
        let arazzo_hover = build_hover_markdown(md, arazzo_pos).expect("arazzo hover");
        assert!(arazzo_hover.1.contains("layout=diagram"), "{}", arazzo_hover.1);

        let regex_pos = md.find("regex").unwrap();
        let regex_hover = build_hover_markdown(md, regex_pos).expect("regex hover");
        assert!(
            regex_hover.1.to_ascii_lowercase().contains("regular expression")
                && regex_hover.1.contains("railroad"),
            "{}",
            regex_hover.1
        );
    }

    #[test]
    fn fence_completions_replace_prefix_for_all_v05_specs_and_attributes() {
        let src1 = "# Doc\n\n```osc";
        let items1 = build_fence_completions(src1, src1.len());
        let oscal = items1
            .iter()
            .find(|i| i.label == "oscal preview")
            .expect("expected oscal preview completion");
        match oscal.text_edit.as_ref().expect("expected text_edit") {
            CompletionTextEdit::Edit(edit) => {
                assert_eq!(edit.new_text, "oscal preview");
                assert_eq!(edit.range.start, Position::new(2, 3));
                assert_eq!(edit.range.end, Position::new(2, 6));
            }
            other => panic!("unexpected text_edit: {other:?}"),
        }

        let src2 = "```arazzo preview lay";
        let items2 = build_fence_completions(src2, src2.len());
        let layout_diag = items2
            .iter()
            .find(|i| i.label == "layout=diagram")
            .expect("expected layout=diagram attribute completion");
        match layout_diag.text_edit.as_ref().expect("expected text_edit") {
            CompletionTextEdit::Edit(edit) => {
                assert_eq!(edit.range.start, Position::new(0, 18));
                assert_eq!(edit.range.end, Position::new(0, 21));
            }
            other => panic!("unexpected text_edit: {other:?}"),
        }

        let inside_closed = "```rust\nlet x = 1;\n```\n";
        assert!(build_fence_completions(inside_closed, inside_closed.len()).is_empty());

        let inside_open = "```rust\n```";
        assert!(build_fence_completions(inside_open, inside_open.len()).is_empty());
    }

    #[test]
    fn lint_diagnostics_flag_broken_anchor_and_domain_profiles() {
        let md = "# Title\n\nSee [Missing](#does-not-exist).\n";
        let diags = collect_lint_diagnostics(md);
        assert!(
            !diags.is_empty(),
            "expected sorane-mark lint diagnostic for broken anchor"
        );

        let gov_md = "---\nlint_profile: gov-accessible\n---\n\nVisit https://example.gov/bare\n";
        let gov_diags = collect_lint_diagnostics_with_profile(gov_md, Some("policy.md"));
        assert!(
            gov_diags
                .iter()
                .any(|d| matches!(&d.code, Some(NumberOrString::String(c)) if c == "missing-document-lang" || c == "bare-url-link")),
            "expected gov-accessible profile diagnostics, got {gov_diags:#?}"
        );

        let skill_md = "# My Skill\n\nNo frontmatter or metadata.\n";
        let skill_diags = collect_lint_diagnostics_with_profile(skill_md, Some("/tmp/SKILL.md"));
        assert!(
            skill_diags
                .iter()
                .any(|d| matches!(&d.code, Some(NumberOrString::String(c)) if c == "skill-missing-front-matter")),
            "expected agent-skill diagnostics for SKILL.md, got {skill_diags:#?}"
        );

        let madr_md = "---\nlint_profile: madr\n---\n\n# Decision\n\n## Details\n";
        let madr_diags = collect_lint_diagnostics_with_profile(madr_md, Some("0001-adr.md"));
        assert!(
            madr_diags
                .iter()
                .any(|d| matches!(&d.code, Some(NumberOrString::String(c)) if c == "madr-missing-status")),
            "expected madr diagnostics, got {madr_diags:#?}"
        );
    }

    #[test]
    fn v0_7_hover_quick_fix_and_source_map() {
        let md = "# Title\n\n### Skipped\n\n![](pic.png)\n\n:::pagebreak\n";
        let fixed = apply_lint_quick_fixes(md, None).expect("quick fix report");
        assert!(!fixed.applied.is_empty(), "{fixed:?}");
        assert!(fixed.source.contains("## Skipped"), "{}", fixed.source);

        let sm = build_sorane_source_map(md).expect("source map");
        assert!(
            sm.blocks
                .iter()
                .any(|b| b.kind == sorane_mark::SourceBlockKind::PageBreak),
            "{:?}",
            sm.blocks
        );

        let oscal_md = "```oscal preview\n{\"catalog\":{\"uuid\":\"1\"}}\n```\n";
        let pos = oscal_md.find("oscal").unwrap();
        let (_, hover) = build_hover_markdown(oscal_md, pos).expect("oscal hover");
        assert!(hover.contains("Output:"), "{hover}");
    }

    #[test]
    fn v0_10_1_stix_incident_and_gov_xml_extension_lsp_support() {
        // 1. Built-in STIX 2.1 completion
        let stix_src = "```sti";
        let stix_items = build_fence_completions(stix_src, stix_src.len());
        assert!(
            stix_items.iter().any(|i| i.label == "stix preview"),
            "expected stix preview completion, got {stix_items:#?}"
        );

        // 2. Incident event attributes completion
        let inc_src = "```incident ";
        let inc_items = build_fence_completions(inc_src, inc_src.len());
        assert!(
            inc_items.iter().any(|i| i.label == "format=events"),
            "expected format=events attribute completion, got {inc_items:#?}"
        );

        // 3. Extension fence (sorane-gov-xml) language + attribute completion and hover
        let gov_src = "```et";
        let gov_items = build_fence_completions(gov_src, gov_src.len());
        assert!(
            gov_items.iter().any(|i| i.label == "etax"),
            "expected etax extension completion, got {gov_items:#?}"
        );

        let gov_attr_src = "```gov-xml lay";
        let gov_attr_items = build_fence_completions(gov_attr_src, gov_attr_src.len());
        assert!(
            gov_attr_items.iter().any(|i| i.label == "layout=svg"),
            "expected layout=svg attribute completion for gov-xml, got {gov_attr_items:#?}"
        );

        let gov_md = "```etax\n<DATA/>\n```\n";
        let pos = gov_md.find("etax").unwrap();
        let (_, hover) = build_hover_markdown(gov_md, pos).expect("etax hover");
        assert!(hover.contains("sorane-gov-xml"), "{hover}");
        assert!(hover.contains("layout=table"), "{hover}");

        // 4. sorane-gov-xml 0.4.0 newly added fences auto-discovered via extension_fence_specs()
        let map_src = "```moj-m";
        let map_items = build_fence_completions(map_src, map_src.len());
        assert!(
            map_items.iter().any(|i| i.label == "moj-map"),
            "expected moj-map completion, got {map_items:#?}"
        );
        let xbrl_md = "```edinet-xbrl\n<xbrli:xbrl/>\n```\n";
        let xbrl_pos = xbrl_md.find("edinet-xbrl").unwrap();
        let (_, xbrl_hover) = build_hover_markdown(xbrl_md, xbrl_pos).expect("edinet-xbrl hover");
        assert!(xbrl_hover.contains("EDINET"), "{xbrl_hover}");
        assert!(xbrl_hover.contains("mode:"), "{xbrl_hover}");

        // 5. sorane-gov-xml 0.6.0-0.8.0 fences auto-discovered via extension_fence_specs()
        for (prefix, expected) in [
            ("```pmda-", "pmda-xml"),
            ("```landx", "landxml"),
            ("```cityg", "citygml"),
            ("```cyclonedx-", "cyclonedx-xml"),
            ("```jats-", "jats-xml"),
            ("```ifc-", "ifc-xml"),
        ] {
            let items = build_fence_completions(prefix, prefix.len());
            assert!(
                items.iter().any(|i| i.label == expected),
                "expected {expected} completion for {prefix}, got {items:#?}"
            );
        }

        // 6. sorane-mark 0.14.0 LintProfile::Standards diagnostics integration
        let sdo_md = "---\nlint_profile: standards\n---\n\n# Draft Spec\n\n## 1. Requirements\n\nThe client SHALL verify signatures.\n";
        assert_eq!(
            sorane_mark::LintProfile::detect(sdo_md, None),
            Some(sorane_mark::LintProfile::Standards)
        );
        let diags = collect_lint_diagnostics_with_profile(sdo_md, None);
        // Should execute cleanly without panicking; standards profile accepts RFC 2119 SHALL.
        let _ = diags;
    }
}
