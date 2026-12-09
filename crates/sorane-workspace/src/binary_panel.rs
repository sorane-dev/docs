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
    suggest_rescue_actions, sniff_format_with_pki,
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
    pub pki: Option<ibis_formats::pki::Inspection>,
    pub pki_search_error: Option<String>,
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
    use std::io::Read;
    let mut input_limit = if entry_path.is_none()
        && path.extension().and_then(|ext| ext.to_str()).is_some_and(ibis_formats::pki::recognizes_extension)
    {
        ibis_formats::pki::MAX_INPUT_BYTES
    } else {
        MAX_INSPECT_BYTES
    };
    let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut raw = Vec::new();
    file.by_ref().take(input_limit as u64 + 1).read_to_end(&mut raw).map_err(|e| format!("{}: {e}", path.display()))?;
    if entry_path.is_none()
        && input_limit < ibis_formats::pki::MAX_TRUST_LIST_BYTES
        && raw.len() > input_limit
        && ibis_formats::pki::looks_like_trust_list(&raw)
    {
        input_limit = ibis_formats::pki::MAX_TRUST_LIST_BYTES;
        file.take((input_limit + 1 - raw.len()) as u64)
            .read_to_end(&mut raw)
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let truncated = raw.len() > input_limit;
    let bounded_outer = &raw[..raw.len().min(input_limit)];
    let outer_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown");
    inspect_bytes_with_truncation(
        bounded_outer,
        outer_name,
        truncated,
        entry_path,
        offset,
        encoding,
        search_query,
    )
}

/// Inspect in-memory bytes (or an inner `entry_path` inside a CFB/ZIP container) for the Right Dock Binary panel.
pub fn inspect_bytes_for_panel(
    raw: &[u8],
    outer_name: &str,
    entry_path: Option<&str>,
    offset: usize,
    encoding: TextEncodingView,
    search_query: Option<&str>,
) -> Result<BinaryInspectView, String> {
    let mut input_limit = if entry_path.is_none()
        && Path::new(outer_name)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(ibis_formats::pki::recognizes_extension)
    {
        ibis_formats::pki::MAX_INPUT_BYTES
    } else {
        MAX_INSPECT_BYTES
    };
    if entry_path.is_none()
        && input_limit < ibis_formats::pki::MAX_TRUST_LIST_BYTES
        && raw.len() > input_limit
        && ibis_formats::pki::looks_like_trust_list(&raw[..input_limit])
    {
        input_limit = ibis_formats::pki::MAX_TRUST_LIST_BYTES;
    }
    let truncated = raw.len() > input_limit;
    let bounded_outer = &raw[..raw.len().min(input_limit)];
    inspect_bytes_with_truncation(
        bounded_outer,
        outer_name,
        truncated,
        entry_path,
        offset,
        encoding,
        search_query,
    )
}

fn inspect_bytes_with_truncation(
    bounded_outer: &[u8],
    outer_name: &str,
    truncated: bool,
    entry_path: Option<&str>,
    offset: usize,
    encoding: TextEncodingView,
    search_query: Option<&str>,
) -> Result<BinaryInspectView, String> {
    let inner_owned = match entry_path {
        Some(ep) => Some(extract_container_entry(bounded_outer, ep, MAX_INSPECT_BYTES)?),
        None => None,
    };
    let bounded: &[u8] = inner_owned.as_deref().unwrap_or(bounded_outer);
    let total_bytes = bounded.len();

    let file_name = entry_path
        .and_then(|ep| ep.rsplit('/').next())
        .unwrap_or(outer_name)
        .to_string();
    let safe_offset = offset.min(bounded.len());
    let line_start = safe_offset & !0xF;
    let serial = search_query.and_then(|query| query.strip_prefix("serial:"));
    let page = search_query.and_then(|query| query.strip_prefix("page:"));
    let trust = ibis_formats::pki::is_trust_list_file(bounded, Some(&file_name));
    let trust_query = search_query.and_then(|query| query.strip_prefix("trust:"));
    let (trust_page, trust_text) = trust_query.map(|query| {
        query.split_once(' ').map_or((None, query), |(head, tail)| {
            if head.bytes().all(|byte| byte.is_ascii_digit()) {
                (Some(head), tail)
            } else {
                (None, query)
            }
        })
    }).unwrap_or((None, ""));
    let pki_query = serial.is_some() || page.is_some() || (trust && trust_query.is_some());
    let mut pki_search_error = None;
    let pki = if truncated && entry_path.is_none() {
        None
    } else {
        let page = trust_page.or(page).map_or(Ok(1), |value| value.trim().parse::<usize>());
        let report = page.map_err(|_| "Enter a positive page number".to_string()).and_then(|page| {
            if trust {
                ibis_formats::pki::inspect_trust_list(bounded, Some(&file_name), trust_text, page)
            } else {
                ibis_formats::pki::inspect_page(bounded, Some(&file_name), serial, page)
            }
        });
        match report {
            Err(error) if pki_query => {
                pki_search_error = Some(error);
                ibis_formats::pki::inspect(bounded, Some(&file_name), None)?
            }
            result => result?,
        }
    };
    let sniff = sniff_format_with_pki(bounded, Some(&file_name), pki.as_ref());
    let container = inspect_container(bounded);
    let stats = compute_binary_stats(bounded, &sniff, container.as_ref());
    let minimap = compute_minimap(bounded, 40);
    let mut records = decode_structured_records(bounded, sniff.format);
    if let Some(report) = pki.as_ref().filter(|report| report.file_offsets)
        && let Some(tree) = report.objects.first().and_then(|object| object.asn1.as_ref())
    {
        records.extend(tree.nodes.iter().map(|node| StructuredRecord {
            offset: node.offset,
            len: node.end.saturating_sub(node.offset),
            kind: format!("{}{}", "· ".repeat(node.depth), node.name),
            detail: node.value.clone().unwrap_or_else(|| format!("{} bytes", node.value_length)),
        }));
    }
    let schema_specs = builtin_schema_for_format(sniff.format, bounded);
    let overlay = evaluate_schema_overlay(bounded, &schema_specs);
    let hex_lines = format_hexdump_cells(bounded, line_start, 256, encoding);
    let scalars = inspect_scalars(&bounded[safe_offset..]);
    let strings = extract_strings(bounded, 4, 40);
    let search_hits = match search_query.filter(|_| !pki_query).map(str::trim).filter(|q| !q.is_empty()) {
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
        pki,
        pki_search_error,
        overlay,
        hex_lines,
        scalars,
        strings,
        search_hits,
        rescue_actions,
    })
}

/// Compare two in-memory byte slices for the Right Dock binary diff view.
pub fn diff_bytes_for_panel(raw_a: &[u8], raw_b: &[u8]) -> BinaryDiffResult {
    let slice_a = &raw_a[..raw_a.len().min(MAX_INSPECT_BYTES)];
    let slice_b = &raw_b[..raw_b.len().min(MAX_INSPECT_BYTES)];
    diff_binary(slice_a, slice_b, 30)
}

/// Compare two files on disk byte-by-byte for the Right Dock binary diff view.
pub fn diff_files_for_panel(path_a: &Path, path_b: &Path) -> Result<BinaryDiffResult, String> {
    let raw_a = std::fs::read(path_a).map_err(|e| format!("{}: {e}", path_a.display()))?;
    let raw_b = std::fs::read(path_b).map_err(|e| format!("{}: {e}", path_b.display()))?;
    Ok(diff_bytes_for_panel(&raw_a, &raw_b))
}

/// Execute a rescue action on in-memory bytes and return the rescued artifact.
pub fn execute_rescue_bytes_for_panel(
    raw: &[u8],
    orig_name: &str,
    kind: RescueActionKind,
) -> Result<ibis_formats::binary_inspect::RescuedArtifact, String> {
    let bounded = &raw[..raw.len().min(MAX_INSPECT_BYTES)];
    let sniff = sniff_format(bounded, Some(orig_name));
    let rescue_input = match kind {
        RescueActionKind::FixExtension => raw,
        RescueActionKind::ConvertToUtf8
        | RescueActionKind::HtmlTableToCsv
        | RescueActionKind::ExtractContainerText => bounded,
    };
    execute_rescue(rescue_input, &sniff, kind, orig_name)
}

/// Execute a rescue action on `path` and write the output alongside it.
pub fn execute_rescue_for_panel(path: &Path, kind: RescueActionKind) -> Result<PathBuf, String> {
    use std::io::Write as _;

    let raw = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let orig_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("rescued");
    let artifact = execute_rescue_bytes_for_panel(&raw, orig_name, kind)?;
    let out_path = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(&artifact.suggested_filename);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&out_path)
        .map_err(|e| format!("{}: {e}", out_path.display()))?;
    file.write_all(&artifact.bytes)
        .map_err(|e| format!("{}: {e}", out_path.display()))?;
    Ok(out_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_formats::binary_inspect::DetectedFormat;

    fn sha256(data: &[u8]) -> [u8; 32] {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
            0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
            0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
            0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
            0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
            0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
            0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
            0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
            0xc67178f2,
        ];
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ];
        let bit_len = (data.len() as u64) * 8;
        let mut msg = data.to_vec();
        msg.push(0x80);
        while (msg.len() % 64) != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bit_len.to_be_bytes());

        for chunk in msg.chunks_exact(64) {
            let mut w = [0u32; 64];
            for i in 0..16 {
                w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
            for i in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ ((!e) & g);
                let temp1 = hh
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add(K[i])
                    .wrapping_add(w[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let temp2 = s0.wrapping_add(maj);

                hh = g;
                g = f;
                f = e;
                e = d.wrapping_add(temp1);
                d = c;
                c = b;
                b = a;
                a = temp1.wrapping_add(temp2);
            }
            for (slot, val) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
                *slot = slot.wrapping_add(val);
            }
        }
        let mut out = [0u8; 32];
        for (i, word) in h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn synthetic_mismatched_html(total_len: usize, tail_marker: &[u8]) -> Vec<u8> {
        let prefix = b"<html><body><table><tr><td>hello</td></tr></table></body></html>\n<!--";
        let suffix = b"-->";
        assert!(total_len >= prefix.len() + tail_marker.len() + suffix.len());
        let pad_len = total_len - prefix.len() - tail_marker.len() - suffix.len();
        let mut buf = Vec::with_capacity(total_len);
        buf.extend_from_slice(prefix);
        buf.resize(prefix.len() + pad_len, b'A');
        buf.extend_from_slice(tail_marker);
        buf.extend_from_slice(suffix);
        assert_eq!(buf.len(), total_len);
        buf
    }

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

    #[test]
    fn fix_extension_preserves_full_file_around_4mib_boundary() {
        let dir = std::env::temp_dir().join("sorane_ws_binary_panel_rescue_boundary_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let cases = [
            ("before_boundary", MAX_INSPECT_BYTES - 1),
            ("exact_boundary", MAX_INSPECT_BYTES),
            ("after_boundary", MAX_INSPECT_BYTES + 1),
            ("beyond_boundary", MAX_INSPECT_BYTES + 4096),
        ];

        for (label, size) in cases {
            let marker = format!("--TAIL-MARKER-{label}--");
            let payload = synthetic_mismatched_html(size, marker.as_bytes());
            let expected_hash = sha256(&payload);

            let src_path = dir.join(format!("{label}.xls"));
            std::fs::write(&src_path, &payload).unwrap();

            let out_path =
                execute_rescue_for_panel(&src_path, RescueActionKind::FixExtension).unwrap();
            assert_eq!(
                out_path.file_name().and_then(|n| n.to_str()),
                Some(format!("{label}.fixed.html").as_str())
            );

            let out_bytes = std::fs::read(&out_path).unwrap();
            assert_eq!(out_bytes.len(), payload.len(), "length mismatch for {label}");
            assert_eq!(sha256(&out_bytes), expected_hash, "hash mismatch for {label}");
            assert!(
                out_bytes.ends_with(format!("{marker}-->").as_bytes()),
                "tail marker lost for {label}"
            );

            let orig_bytes = std::fs::read(&src_path).unwrap();
            assert_eq!(sha256(&orig_bytes), expected_hash, "original modified for {label}");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fix_extension_preserves_existing_output_and_original_on_collision() {
        let dir = std::env::temp_dir().join("sorane_ws_binary_panel_rescue_collision_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let src_bytes = synthetic_mismatched_html(MAX_INSPECT_BYTES + 128, b"--ORIGINAL-TAIL--");
        let src_hash = sha256(&src_bytes);
        let src_path = dir.join("collision.xls");
        std::fs::write(&src_path, &src_bytes).unwrap();

        let existing_out_bytes = b"existing-rescued-output-must-be-preserved";
        let existing_out_hash = sha256(existing_out_bytes);
        let existing_out_path = dir.join("collision.fixed.html");
        std::fs::write(&existing_out_path, existing_out_bytes).unwrap();

        let err = execute_rescue_for_panel(&src_path, RescueActionKind::FixExtension)
            .expect_err("must not overwrite existing output file");
        assert!(
            err.contains("collision.fixed.html"),
            "unexpected error message: {err}"
        );

        let after_out = std::fs::read(&existing_out_path).unwrap();
        assert_eq!(sha256(&after_out), existing_out_hash);
        assert_eq!(after_out, existing_out_bytes);

        let after_src = std::fs::read(&src_path).unwrap();
        assert_eq!(sha256(&after_src), src_hash);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
