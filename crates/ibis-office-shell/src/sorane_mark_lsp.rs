// SPDX-License-Identifier: AGPL-3.0-only
//! In-process LSP provider backed by `sorane-mark` 0.4 (`analyze` + `lint`).
//!
//! Works identically on native desktop and WASM without spawning an external
//! `sorane-lsp` process:
//! - [`SoraneMarkSemanticTokensProvider`] maps `sorane_mark::analyze` structural
//!   spans (headings, visual/code fences, links, images, labels, footnotes, table
//!   headers) into LSP `SemanticTokens` resolved by `gpui-base`'s `HighlightTheme`.
//! - [`SoraneMarkHoverProvider`] surfaces fence/link/heading/label metadata on hover.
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
    Diagnostic as LspDiagnostic, DiagnosticSeverity as LspDiagnosticSeverity, Hover, HoverContents,
    MarkupContent, MarkupKind, NumberOrString, Position, Range as LspRange, SemanticToken,
    SemanticTokenType, SemanticTokens, SemanticTokensLegend,
};
use sorane_mark::{LintOptions, LintSeverity, RenderOptions, TextSpan};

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
            return Some((
                link.span.start..link.span.end,
                format!("**{:?}** -> `{}`", link.kind, link.target),
            ));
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
            let kind = if fence.is_visual {
                "Sorane Visual / Diagram Fence"
            } else {
                "Code Fence"
            };
            let lines = fence.source.lines().count();
            return Some((
                fence.span.start..fence.span.end,
                format!("**{kind}** (`{}`) — {lines} lines", fence.language),
            ));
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

pub fn collect_lint_diagnostics(source: &str) -> Vec<LspDiagnostic> {
    let Ok(report) = sorane_mark::lint(
        source,
        &RenderOptions::default(),
        &LintOptions::default(),
    ) else {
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

pub fn sync_sorane_mark_diagnostics(state: &mut EditorState, text: &str) {
    let diagnostics = collect_lint_diagnostics(text);
    if let Some(set) = state.diagnostics_mut() {
        set.clear();
        for diag in diagnostics {
            set.push(diag);
        }
    }
}

pub fn attach_sorane_mark_lsp(state: &mut EditorState, initial_text: &str) {
    let lsp = state.lsp_mut();
    lsp.semantic_tokens_provider = Some(Rc::new(SoraneMarkSemanticTokensProvider));
    lsp.hover_provider = Some(Rc::new(SoraneMarkHoverProvider));
    sync_sorane_mark_diagnostics(state, initial_text);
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
    fn hover_identifies_visual_fence_and_heading() {
        let md = "# Intro\n\n```mermaid\ngraph TD\n  A-->B\n```\n";
        let heading_hover = build_hover_markdown(md, 2).expect("heading hover");
        assert!(heading_hover.1.contains("H1"));
        let fence_pos = md.find("mermaid").unwrap();
        let fence_hover = build_hover_markdown(md, fence_pos).expect("fence hover");
        assert!(fence_hover.1.contains("Sorane Visual"));
    }

    #[test]
    fn lint_diagnostics_flag_broken_internal_anchor() {
        let md = "# Title\n\nSee [Missing](#does-not-exist).\n";
        let diags = collect_lint_diagnostics(md);
        assert!(
            !diags.is_empty(),
            "expected sorane-mark lint diagnostic for broken anchor"
        );
    }
}
