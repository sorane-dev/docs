// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Structured binary & container inspection view model for SoraneWorkspace Right Dock.

use std::path::{Path, PathBuf};

use ibis_formats::binary_inspect::{
    BinaryDiffResult, BinaryStats, ContainerSummary, EvaluatedSchemaField, ExtractedString,
    HexLineDetailed, MinimapBucket, RescueActionKind, RescueSuggestion, ScalarValues, SearchHit,
    SniffResult, StructuredRecord, TextEncodingView, builtin_schema_for_format,
    compute_binary_stats, compute_minimap, decode_structured_records, diff_binary,
    evaluate_schema_overlay, execute_rescue, extract_container_entry, extract_strings,
    format_hexdump_cells, inspect_container, inspect_scalars, search_binary, sniff_format,
    suggest_rescue_actions,
};

const MAX_INSPECT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct BinaryInspectView {
    pub file_name: String,
    pub entry_path: Option<String>,
    pub total_bytes: usize,
    pub offset: usize,
    pub sniff: SniffResult,
    pub stats: BinaryStats,
    pub minimap: Vec<MinimapBucket>,
    pub container: Option<ContainerSummary>,
    pub records: Vec<StructuredRecord>,
    pub overlay: Vec<EvaluatedSchemaField>,
    pub hex_lines: Vec<HexLineDetailed>,
    pub scalars: ScalarValues,
    pub strings: Vec<ExtractedString>,
    pub search_hits: Vec<SearchHit>,
    pub rescue_actions: Vec<RescueSuggestion>,
}

/// Inspect `path` (or an inner `entry_path` inside a CFB/ZIP container) from `offset`
/// using `encoding` for the hexdump text column and optional `search_query`.
pub fn inspect_file_for_panel(
    path: &Path,
    entry_path: Option<&str>,
    offset: usize,
    encoding: TextEncodingView,
    search_query: Option<&str>,
) -> Result<BinaryInspectView, String> {
    let raw = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let bounded_outer = &raw[..raw.len().min(MAX_INSPECT_BYTES)];

    let inner_owned = match entry_path {
        Some(ep) => Some(extract_container_entry(bounded_outer, ep, MAX_INSPECT_BYTES)?),
        None => None,
    };
    let bounded: &[u8] = inner_owned.as_deref().unwrap_or(bounded_outer);
    let total_bytes = bounded.len();

    let outer_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown");
    let file_name = entry_path
        .and_then(|ep| ep.rsplit('/').next())
        .unwrap_or(outer_name)
        .to_string();
    let safe_offset = offset.min(bounded.len());
    let line_start = safe_offset & !0xF;
    let sniff = sniff_format(bounded, Some(&file_name));
    let container = inspect_container(bounded);
    let stats = compute_binary_stats(bounded, &sniff, container.as_ref());
    let minimap = compute_minimap(bounded, 40);
    let records = decode_structured_records(bounded, sniff.format);
    let schema_specs = builtin_schema_for_format(sniff.format, bounded);
    let overlay = evaluate_schema_overlay(bounded, &schema_specs);
    let hex_lines = format_hexdump_cells(bounded, line_start, 256, encoding);
    let scalars = inspect_scalars(&bounded[safe_offset..]);
    let strings = extract_strings(bounded, 4, 40);
    let search_hits = match search_query.map(str::trim).filter(|q| !q.is_empty()) {
        Some(q) => search_binary(bounded, q, 0, 24).unwrap_or_default(),
        None => Vec::new(),
    };
    let rescue_actions = if entry_path.is_none() {
        suggest_rescue_actions(bounded, &sniff, Some(&file_name))
    } else {
        Vec::new()
    };

    Ok(BinaryInspectView {
        file_name,
        entry_path: entry_path.map(str::to_string),
        total_bytes,
        offset: safe_offset,
        sniff,
        stats,
        minimap,
        container,
        records,
        overlay,
        hex_lines,
        scalars,
        strings,
        search_hits,
        rescue_actions,
    })
}

/// Compare two files on disk byte-by-byte for the Right Dock binary diff view.
pub fn diff_files_for_panel(path_a: &Path, path_b: &Path) -> Result<BinaryDiffResult, String> {
    let raw_a = std::fs::read(path_a).map_err(|e| format!("{}: {e}", path_a.display()))?;
    let raw_b = std::fs::read(path_b).map_err(|e| format!("{}: {e}", path_b.display()))?;
    let slice_a = &raw_a[..raw_a.len().min(MAX_INSPECT_BYTES)];
    let slice_b = &raw_b[..raw_b.len().min(MAX_INSPECT_BYTES)];
    Ok(diff_binary(slice_a, slice_b, 30))
}

/// Execute a rescue action on `path` and write the output alongside it.
pub fn execute_rescue_for_panel(path: &Path, kind: RescueActionKind) -> Result<PathBuf, String> {
    let raw = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let bounded = &raw[..raw.len().min(MAX_INSPECT_BYTES)];
    let orig_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("rescued");
    let sniff = sniff_format(bounded, Some(orig_name));
    let artifact = execute_rescue(bounded, &sniff, kind, orig_name)?;
    let out_path = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(&artifact.suggested_filename);
    std::fs::write(&out_path, &artifact.bytes)
        .map_err(|e| format!("{}: {e}", out_path.display()))?;
    Ok(out_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_formats::binary_inspect::DetectedFormat;

    #[test]
    fn inspects_temp_file_with_extension_mismatch() {
        let dir = std::env::temp_dir().join("sorane_ws_binary_panel_test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("sample.xls");
        std::fs::write(&path, b"<html><body><table><tr><td>hello</td></tr></table></body></html>")
            .unwrap();

        let view =
            inspect_file_for_panel(&path, None, 0, TextEncodingView::Utf8, Some("hello")).unwrap();
        assert_eq!(view.sniff.format, DetectedFormat::Html);
        assert!(view.sniff.extension_mismatch);
        assert!(view.stats.entropy > 0.0);
        assert!(!view.minimap.is_empty());
        assert!(!view.hex_lines.is_empty());
        assert!(!view.search_hits.is_empty());
        assert!(view.strings.iter().any(|s| s.value.contains("hello")));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn inspects_container_entry_drilldown() {
        let dir = std::env::temp_dir().join("sorane_ws_binary_panel_zip_test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("sample.docx");
        let docx = ibis_formats::blank_file(ibis_formats::Kind::Document).unwrap();
        std::fs::write(&path, docx).unwrap();

        let outer =
            inspect_file_for_panel(&path, None, 0, TextEncodingView::Ascii, None).unwrap();
        assert_eq!(outer.sniff.format, DetectedFormat::Docx);
        assert!(outer.container.is_some());
        assert!(!outer.overlay.is_empty());

        let inner = inspect_file_for_panel(
            &path,
            Some("word/document.xml"),
            0,
            TextEncodingView::Utf8,
            None,
        )
        .unwrap();
        assert_eq!(inner.entry_path.as_deref(), Some("word/document.xml"));
        assert_eq!(inner.sniff.format, DetectedFormat::Xml);
        let _ = std::fs::remove_file(&path);
    }
}
