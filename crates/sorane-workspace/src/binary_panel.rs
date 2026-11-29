// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Structured binary & container inspection view model for SoraneWorkspace Right Dock.

use std::path::Path;

use ibis_formats::binary_inspect::{
    BinaryStats, ContainerSummary, ExtractedString, HexLine, ScalarValues, SniffResult,
    TextEncodingView, compute_binary_stats, extract_container_entry, extract_strings,
    format_hexdump, inspect_container, inspect_scalars, sniff_format,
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
    pub container: Option<ContainerSummary>,
    pub hexdump: Vec<HexLine>,
    pub scalars: ScalarValues,
    pub strings: Vec<ExtractedString>,
}

/// Inspect `path` (or an inner `entry_path` inside a CFB/ZIP container) from `offset`
/// using `encoding` for the hexdump text column.
pub fn inspect_file_for_panel(
    path: &Path,
    entry_path: Option<&str>,
    offset: usize,
    encoding: TextEncodingView,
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
    let sniff = sniff_format(bounded, Some(&file_name));
    let container = inspect_container(bounded);
    let stats = compute_binary_stats(bounded, &sniff, container.as_ref());
    let hexdump = format_hexdump(bounded, safe_offset, 256, encoding);
    let scalars = inspect_scalars(&bounded[safe_offset..]);
    let strings = extract_strings(bounded, 4, 40);

    Ok(BinaryInspectView {
        file_name,
        entry_path: entry_path.map(str::to_string),
        total_bytes,
        offset: safe_offset,
        sniff,
        stats,
        container,
        hexdump,
        scalars,
        strings,
    })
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

        let view = inspect_file_for_panel(&path, None, 0, TextEncodingView::Utf8).unwrap();
        assert_eq!(view.sniff.format, DetectedFormat::Html);
        assert!(view.sniff.extension_mismatch);
        assert!(view.stats.entropy > 0.0);
        assert!(!view.hexdump.is_empty());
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

        let outer = inspect_file_for_panel(&path, None, 0, TextEncodingView::Ascii).unwrap();
        assert_eq!(outer.sniff.format, DetectedFormat::Docx);
        assert!(outer.container.is_some());

        let inner =
            inspect_file_for_panel(&path, Some("word/document.xml"), 0, TextEncodingView::Utf8)
                .unwrap();
        assert_eq!(inner.entry_path.as_deref(), Some("word/document.xml"));
        assert_eq!(inner.sniff.format, DetectedFormat::Xml);
        let _ = std::fs::remove_file(&path);
    }
}
