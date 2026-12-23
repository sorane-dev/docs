// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Single-source Markdown fenced-block router for `soraneDocs`.
//!
//! Centralizes the boundary between:
//! 1. OOXML-native renderers owned by `soraneDocs` (OMML math, native charts, Mermaid,
//!    PlantUML, raw SVG, link cards, browser mockups, ASCII art, BPMN, policy/spec/standards
//!    tables, CSV/TSV, and editable PPTX visual AutoShapes).
//! 2. `sorane-mark` built-in fences discovered dynamically via `sorane_mark::fence_capabilities`.
//! 3. Extension `FenceRenderer` packs (such as `sorane-gov-xml`'s `FormatRegistry`).
//!
//! Adding a new built-in fence in `sorane-mark` or a new official XML format in
//! `sorane-gov-xml` requires no changes here: capability queries route it automatically across
//! DOCX import, PPTX slides, HTML export, and the CommonMark round-trip guard (`guard.rs`).

use sorane_mark::{FenceDocumentMode, FenceOutputKind};

use super::MarkdownTarget;

/// OOXML-native fenced-block handlers owned directly by `soraneDocs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NativeFenceKind {
    DisplayMath,
    Chart,
    Mermaid,
    PlantUml,
    RawSvg,
    LinkCard,
    Browser,
    AsciiArt,
    Bpmn,
    PolicyTable,
    PolicyRefs,
    DesignSpec,
    DocxSpecTable,
    StandardsTable,
    CsvTable,
    /// Fences preserved as styled code blocks in the intermediate flow document so
    /// downstream passes (PPTX slide AutoShapes, bibliography extraction, etc.) own them.
    PassthroughCode,
}

/// Resolved execution route for a fenced code block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FenceRoute {
    /// Handled by a `soraneDocs` native OOXML renderer.
    Native(NativeFenceKind),
    /// Delegated to `sorane-mark` (or extension) SVG rendering with lossless `__sorane_mark__` round-trip.
    SoraneMarkSvg {
        /// Whether failed renders fall back to a language-styled code block (`true`) or plain
        /// code block (`false`, preserving legacy `qr`/`dot`/`d2` fallback behavior).
        preserve_code_style: bool,
    },
    /// Delegated to `sorane-mark` (or extension) structured [`sorane_mark::FenceBlockDocument`] IR for DOCX.
    SoraneMarkBlocks,
    /// Delegated to `sorane-mark` (or extension) both for an SVG diagram and accompanying structured table
    /// (e.g. `incident format=events layout=diagram table=true` or `gov-xml layout=svg table=true`).
    SoraneMarkSvgAndBlocks,
    /// Unrecognized or explicitly `layout=source` / `layout=json` fence rendered as code.
    OrdinaryCode,
}

/// Return the leading language identifier of a fence info string (trimmed, original case).
pub(super) fn fence_language(info: &str) -> &str {
    info.split_whitespace().next().unwrap_or("")
}

/// Parse a `key=value` / `key="value"` / `key='value'` attribute after the fence language.
pub(super) fn fence_attr_value<'a>(info: &'a str, key: &str) -> Option<&'a str> {
    let rest = info.trim_start();
    let first_ws = rest.find(char::is_whitespace)?;
    let mut s = rest[first_ws..].trim_start();
    while !s.is_empty() {
        let eq_or_ws = s.find(|c: char| c.is_whitespace() || c == '=');
        let tok_end = match eq_or_ws {
            Some(pos) if s.as_bytes()[pos] == b'=' => {
                let after_eq = &s[pos + 1..];
                if let Some(q) = after_eq
                    .as_bytes()
                    .first()
                    .filter(|&&b| b == b'"' || b == b'\'')
                {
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
        if let Some((k, v)) = token.split_once('=')
            && k.eq_ignore_ascii_case(key)
        {
            return Some(v.trim_matches(['"', '\'']));
        }
        s = s[tok_end..].trim_start();
    }
    None
}

/// Returns `true` when an `incident` / `postmortem` fence uses `sorane-mark` 0.10+ event
/// timeline attributes (`format=events|csv|jsonl` or `layout=diagram|svg`) rather than the
/// legacy `soraneDocs` YAML postmortem card schema.
pub(super) fn is_incident_event_fence(info: &str) -> bool {
    let lang = fence_language(info);
    if !lang.eq_ignore_ascii_case("incident") && !lang.eq_ignore_ascii_case("postmortem") {
        return false;
    }
    fence_attr_value(info, "format").is_some()
        || matches!(
            fence_attr_value(info, "layout")
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("diagram" | "svg")
        )
}

fn is_truthy_attr(val: Option<&str>) -> bool {
    matches!(
        val.map(str::to_ascii_lowercase).as_deref(),
        Some("true" | "1" | "yes")
    )
}

/// Returns `true` for fences excluded from `sorane-mark` DOCX structured-block delegation
/// (kept as ordinary styled code blocks in Word).
fn is_excluded_docx_block_lang(lower: &str) -> bool {
    matches!(lower, "prompt" | "vtt" | "webvtt" | "srt" | "typst")
}

/// Classify OOXML-native fences owned by `soraneDocs`, taking full fence attributes and
/// target (`Document` vs `Presentation`) into account.
pub(super) fn classify_native_fence(info: &str, target: MarkdownTarget) -> Option<NativeFenceKind> {
    let lower = fence_language(info).to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    let is_document = target == MarkdownTarget::Document;

    match lower.as_str() {
        "math" | "latex" | "tex" => return Some(NativeFenceKind::DisplayMath),
        "chart" => return Some(NativeFenceKind::Chart),
        "mermaid" => return Some(NativeFenceKind::Mermaid),
        "plantuml" | "puml" => return Some(NativeFenceKind::PlantUml),
        "svg" => return Some(NativeFenceKind::RawSvg),
        "link" | "url" => return Some(NativeFenceKind::LinkCard),
        "browser" | "window" => return Some(NativeFenceKind::Browser),
        "ascii-art" | "aasvg" | "ditaa" | "rfc-diagram" => return Some(NativeFenceKind::AsciiArt),
        "bpmn" | "bpmn-yaml" => return Some(NativeFenceKind::Bpmn),
        "csv" | "tsv" => return Some(NativeFenceKind::CsvTable),
        "policy" | "policy-list" => {
            return Some(if is_document {
                NativeFenceKind::PolicyTable
            } else {
                NativeFenceKind::PassthroughCode
            });
        }
        "policy-refs" => {
            return Some(if is_document {
                NativeFenceKind::PolicyRefs
            } else {
                NativeFenceKind::PassthroughCode
            });
        }
        "word-bibliography"
        | "sheet"
        | "overview-sheet"
        | "policy-sheet"
        | "era-timeline"
        | "policy-timeline"
        | "annotated-image"
        | "callout-image" => return Some(NativeFenceKind::PassthroughCode),
        _ => {}
    }

    if !is_document && super::slide_layout::is_slide_native_code_lang(&lower) {
        if is_incident_event_fence(info) {
            return None;
        }
        return Some(NativeFenceKind::PassthroughCode);
    }

    if super::design_spec::is_spec(&lower) {
        return Some(NativeFenceKind::DesignSpec);
    }

    if is_document
        && super::spec_blocks::is_docx_spec_table_block(&lower)
        && !is_incident_event_fence(info)
    {
        return Some(NativeFenceKind::DocxSpecTable);
    }

    if super::standards::is_standards_table_block(&lower) {
        return Some(NativeFenceKind::StandardsTable);
    }

    None
}

/// Resolve the complete rendering route for a fenced code block.
pub(super) fn classify_fence(info: &str, target: MarkdownTarget) -> FenceRoute {
    let lower = fence_language(info).to_ascii_lowercase();
    if lower.is_empty() {
        return FenceRoute::OrdinaryCode;
    }

    if let Some(native) = classify_native_fence(info, target) {
        return FenceRoute::Native(native);
    }

    let layout = fence_attr_value(info, "layout").map(str::to_ascii_lowercase);

    if let Some(caps) = super::sorane_mark_bridge::unified_fence_capabilities(info)
        && caps.is_enabled
    {
        if caps.preferred_document_mode == FenceDocumentMode::SourceCode {
            return FenceRoute::OrdinaryCode;
        }
        if caps.produces_svg {
            if target == MarkdownTarget::Document
                && is_truthy_attr(fence_attr_value(info, "table"))
            {
                return FenceRoute::SoraneMarkSvgAndBlocks;
            }
            let preserve_code_style =
                !matches!(lower.as_str(), "qr" | "qrcode" | "dot" | "graphviz" | "d2");
            return FenceRoute::SoraneMarkSvg {
                preserve_code_style,
            };
        }

        if target == MarkdownTarget::Document
            && caps.output_kind == FenceOutputKind::StructuredBlocks
            && !matches!(layout.as_deref(), Some("source" | "json"))
            && !is_excluded_docx_block_lang(&lower)
        {
            return FenceRoute::SoraneMarkBlocks;
        }
    }

    FenceRoute::OrdinaryCode
}

/// Returns `true` when `info` names any `soraneDocs`-native, `sorane-mark`, or `sorane-gov-xml`
/// dialect fence (used by `guard.rs` so the CommonMark round-trip guard leaves dialect fences
/// to the reader).
///
/// Plain code fences such as ```` ```json ```` or ```` ```yaml ```` without `preview`/`diagram`
/// return `false`.
#[allow(dead_code)]
pub(super) fn is_dialect_fence(info: &str) -> bool {
    let lower = fence_language(info).to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if lower == "bibtex" {
        return true;
    }
    if classify_native_fence(info, MarkdownTarget::Document).is_some()
        || super::slide_layout::is_slide_native_code_lang(&lower)
    {
        return true;
    }
    super::sorane_mark_bridge::unified_fence_capabilities(info).is_some_and(|c| c.is_enabled)
}

/// Returns `true` when `info` delegates to `sorane-mark` SVG rendering.
#[cfg(test)]
pub(super) fn is_delegated_svg_fence(info: &str, is_document: bool) -> bool {
    let target = if is_document {
        MarkdownTarget::Document
    } else {
        MarkdownTarget::Presentation
    };
    matches!(
        classify_fence(info, target),
        FenceRoute::SoraneMarkSvg { .. } | FenceRoute::SoraneMarkSvgAndBlocks
    )
}

/// Returns `true` when `info` delegates to `sorane-mark` structured DOCX block rendering.
#[cfg(test)]
pub(super) fn is_delegated_docx_spec_fence(info: &str) -> bool {
    matches!(
        classify_fence(info, MarkdownTarget::Document),
        FenceRoute::SoraneMarkBlocks | FenceRoute::SoraneMarkSvgAndBlocks
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_incident_cards_natively_and_event_timelines_to_sorane_mark() {
        assert_eq!(
            classify_fence("incident", MarkdownTarget::Document),
            FenceRoute::Native(NativeFenceKind::DocxSpecTable)
        );
        assert_eq!(
            classify_fence("postmortem", MarkdownTarget::Document),
            FenceRoute::Native(NativeFenceKind::DocxSpecTable)
        );
        assert_eq!(
            classify_fence("incident format=events", MarkdownTarget::Document),
            FenceRoute::SoraneMarkBlocks
        );
        assert_eq!(
            classify_fence("incident format=csv", MarkdownTarget::Document),
            FenceRoute::SoraneMarkBlocks
        );
        assert_eq!(
            classify_fence("incident format=events layout=diagram", MarkdownTarget::Document),
            FenceRoute::SoraneMarkSvg {
                preserve_code_style: true,
            }
        );
        assert_eq!(
            classify_fence(
                "incident format=events layout=diagram table=true",
                MarkdownTarget::Document,
            ),
            FenceRoute::SoraneMarkSvgAndBlocks
        );
        // Presentation: bare incident stays native AutoShape, diagram delegates to SVG.
        assert_eq!(
            classify_fence("incident", MarkdownTarget::Presentation),
            FenceRoute::Native(NativeFenceKind::PassthroughCode)
        );
        assert_eq!(
            classify_fence("incident format=events layout=diagram", MarkdownTarget::Presentation),
            FenceRoute::SoraneMarkSvg {
                preserve_code_style: true,
            }
        );
    }

    #[test]
    fn routes_stix_and_gov_xml_fences_automatically() {
        assert_eq!(
            classify_fence("stix preview", MarkdownTarget::Document),
            FenceRoute::SoraneMarkBlocks
        );
        assert_eq!(
            classify_fence("stix preview layout=source", MarkdownTarget::Document),
            FenceRoute::OrdinaryCode
        );
        assert!(is_dialect_fence("stix preview"));
        assert!(!is_dialect_fence("stix"));

        assert_eq!(
            classify_fence("etax", MarkdownTarget::Document),
            FenceRoute::SoraneMarkBlocks
        );
        assert_eq!(
            classify_fence("gov-xml layout=svg", MarkdownTarget::Document),
            FenceRoute::SoraneMarkSvg {
                preserve_code_style: true,
            }
        );
        assert_eq!(
            classify_fence("gov-xml layout=svg table=true", MarkdownTarget::Document),
            FenceRoute::SoraneMarkSvgAndBlocks
        );
        assert_eq!(
            classify_fence("fhir-xml layout=source", MarkdownTarget::Document),
            FenceRoute::OrdinaryCode
        );
        assert_eq!(
            classify_fence("iso20022 layout=svg", MarkdownTarget::Presentation),
            FenceRoute::SoraneMarkSvg {
                preserve_code_style: true,
            }
        );
        assert_eq!(
            classify_fence("etax", MarkdownTarget::Presentation),
            FenceRoute::OrdinaryCode
        );
        assert!(is_dialect_fence("etax"));
        assert!(is_dialect_fence("gov-xml"));
        assert!(is_dialect_fence("fhir-xml"));
        assert!(is_dialect_fence("iso20022"));
        assert_eq!(
            classify_fence("moj-map", MarkdownTarget::Document),
            FenceRoute::SoraneMarkBlocks
        );
        assert_eq!(
            classify_fence("chizu-xml layout=svg", MarkdownTarget::Presentation),
            FenceRoute::SoraneMarkSvg {
                preserve_code_style: true,
            }
        );
        assert_eq!(
            classify_fence("edinet-xbrl", MarkdownTarget::Document),
            FenceRoute::SoraneMarkBlocks
        );
        for lang in [
            "moj-map",
            "chizu-xml",
            "edinet-xbrl",
            "xbrl-xml",
            "pmda-xml",
            "landxml",
            "citygml",
            "cyclonedx-xml",
            "jats-xml",
            "ifc-xml",
            "saml-xml",
            "rss-xml",
        ] {
            assert!(is_dialect_fence(lang), "expected dialect fence: {lang}");
            assert_eq!(
                classify_fence(lang, MarkdownTarget::Document),
                FenceRoute::SoraneMarkBlocks,
                "expected SoraneMarkBlocks route for {lang}"
            );
        }
    }

    #[test]
    fn preserves_plain_code_fences_and_pptx_native_overrides() {
        assert!(!is_dialect_fence("json"));
        assert!(!is_dialect_fence("yaml"));
        assert!(!is_dialect_fence("rust"));
        assert!(is_dialect_fence("json preview"));
        assert!(is_dialect_fence("bibtex"));
        assert!(is_delegated_svg_fence("packet", true));
        assert!(!is_delegated_svg_fence("packet", false));
        assert!(is_delegated_svg_fence("bitfield bits=8", true));
        assert!(!is_delegated_svg_fence("bitfield bits=8", false));
        assert!(is_delegated_svg_fence("qr", true));
        assert!(is_delegated_svg_fence("dot", true));
        assert!(is_delegated_svg_fence("d2", true));
    }
}
