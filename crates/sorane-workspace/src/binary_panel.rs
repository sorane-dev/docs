// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Structured binary & container inspection view model for SoraneWorkspace Right Dock.

use std::path::Path;

use ibis_formats::binary_inspect::{
    ContainerSummary, ExtractedString, HexLine, ScalarValues, SniffResult, TextEncodingView,
    extract_strings, format_hexdump, inspect_container, inspect_scalars, sniff_format,
};

const MAX_INSPECT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct BinaryInspectView {
    pub file_name: String,
    pub total_bytes: usize,
    pub offset: usize,
    pub sniff: SniffResult,
    pub container: Option<ContainerSummary>,
    pub hexdump: Vec<HexLine>,
    pub scalars: ScalarValues,
    pub strings: Vec<ExtractedString>,
}

/// Inspect `path` from `offset` using `encoding` for the hexdump text column.
pub fn inspect_file_for_panel(
    path: &Path,
    offset: usize,
    encoding: TextEncodingView,
) -> Result<BinaryInspectView, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let total_bytes = meta.len() as usize;
    let raw = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let bounded = &raw[..raw.len().min(MAX_INSPECT_BYTES)];

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_string();
    let safe_offset = offset.min(bounded.len());
    let sniff = sniff_format(bounded, Some(&file_name));
    let container = inspect_container(bounded);
    let hexdump = format_hexdump(bounded, safe_offset, 256, encoding);
    let scalars = inspect_scalars(&bounded[safe_offset..]);
    let strings = extract_strings(bounded, 4, 40);

    Ok(BinaryInspectView {
        file_name,
        total_bytes,
        offset: safe_offset,
        sniff,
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

        let view = inspect_file_for_panel(&path, 0, TextEncodingView::Utf8).unwrap();
        assert_eq!(view.sniff.format, DetectedFormat::Html);
        assert!(view.sniff.extension_mismatch);
        assert!(!view.hexdump.is_empty());
        assert!(view.strings.iter().any(|s| s.value.contains("hello")));
        let _ = std::fs::remove_file(&path);
    }
}
