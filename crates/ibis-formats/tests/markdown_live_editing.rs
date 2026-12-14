// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Regression tests for incremental Markdown live editing (`reparse_markdown_document_with_source_map`)
//! and AI surgical edits (`locate_ai_paragraph`, `preview_ai_edit`, `apply_ai_edit`).

#[test]
fn incremental_typing_reparse_maintains_valid_source_map_and_final_equivalence() {
    let full = concat!(
        "# Live Document\n\n",
        "Intro paragraph with **bold** and [link](https://example.com)[^n1].\n\n",
        "- [x] First task\n",
        "  - [ ] Nested task\n\n",
        "| Col1 | Col2 |\n",
        "| :--- | ---: |\n",
        "| a | 10 |\n\n",
        "```rust\n",
        "fn main() {}\n",
        "```\n\n",
        "[^n1]: Live note.\n",
    );

    let mut opened = ibis_formats::markdown::open_markdown(b"".to_vec()).expect("open empty");
    let mut doc = (**opened.presentation.flow.as_ref().unwrap()).clone();
    let mut media = std::mem::take(&mut opened.presentation.media);

    // Simulate incremental typing in small UTF-8-safe steps (every 4 chars + final full text).
    let char_indices: Vec<usize> = full.char_indices().map(|(i, _)| i).collect();
    let mut step_offsets: Vec<usize> = char_indices.iter().copied().step_by(4).collect();
    if step_offsets.last().copied() != Some(full.len()) {
        step_offsets.push(full.len());
    }

    for end in step_offsets {
        let prefix = &full[..end];
        let (reparsed, source_map) = ibis_formats::markdown::reparse_markdown_document_with_source_map(
            prefix,
            &doc,
            &mut media,
            Some(&opened.source),
            Some(&opened.presentation),
            None,
        )
        .expect("reparse prefix");

        if !prefix.trim().is_empty() {
            assert_eq!(
                source_map.blocks.len(),
                reparsed.body.len(),
                "source_map blocks length mismatch at offset {end}"
            );
        }
        let mut prev_start = 0usize;
        for block_span in &source_map.blocks {
            let span = &block_span.byte_range;
            assert!(span.start <= span.end && span.end <= prefix.len(), "invalid span {span:?} for len {}", prefix.len());
            assert!(span.start >= prev_start, "non-monotonic span {span:?} after {prev_start}");
            prev_start = span.start;
        }
        doc = reparsed;
    }

    let fresh = ibis_formats::markdown::open_markdown(full.as_bytes().to_vec()).expect("open full");
    let live_md = ibis_formats::markdown::export_markdown(&doc, &media);
    let fresh_md = ibis_formats::markdown::export_presentation_to_markdown(&fresh.presentation)
        .expect("export fresh");
    assert_eq!(live_md, fresh_md, "incremental reparse diverged from fresh open");
}

#[test]
fn ai_edit_on_markdown_paragraph_and_table_cell_roundtrips_cleanly() {
    let source = concat!(
        "# AI Edit Spec\n\n",
        "The latency target is 50ms for local operations.\n\n",
        "| Metric | Value |\n",
        "| :--- | ---: |\n",
        "| Throughput | 1000 rps |\n\n",
        "Ref[^ai-1].\n\n",
        "[^ai-1]: Baseline measurement.\n",
    );

    let docx = ibis_formats::markdown::import_markdown_to_docx_bytes(source.as_bytes())
        .expect("import docx");
    let ai_export = ibis_formats::markdown::export_ai_source(&docx).expect("export_ai_source");
    let sha = ai_export["sourceSha256"].as_str().unwrap();
    let exported_md = ai_export["markdown"].as_str().unwrap();
    let start = exported_md.find("50ms").expect("find 50ms in ai markdown");
    let end = start + "50ms".len();

    let query = serde_json::json!({
        "version": 1,
        "sourceSha256": sha,
        "markdownBytes": [start, end],
        "quote": "50ms",
    });
    let para_id = ibis_formats::markdown::locate_ai_paragraph(&docx, &query)
        .expect("locate_ai_paragraph");
    assert!(para_id > 0);

    let before_line = "The latency target is 50ms for local operations.";
    let preview = ibis_formats::markdown::preview_ai_edit(
        &docx,
        &serde_json::json!({
            "version": 1,
            "sourceSha256": sha,
            "markdownBytes": [start, end],
            "quote": "50ms",
            "before": before_line,
            "replacement": "25ms",
        }),
    )
    .expect("preview_ai_edit");
    let preview_sha = preview["previewSha256"].as_str().unwrap();
    assert!(preview["after"].as_str().unwrap().contains("25ms"), "{preview}");

    let edited_docx = ibis_formats::markdown::apply_ai_edit(
        &docx,
        &serde_json::json!({
            "version": 1,
            "sourceSha256": sha,
            "previewSha256": preview_sha,
            "markdownBytes": [start, end],
            "quote": "50ms",
            "before": before_line,
            "replacement": "25ms",
        }),
    )
    .expect("apply_ai_edit");
    let reopened = ibis_formats::open(edited_docx).expect("open edited docx");
    let exported = ibis_formats::markdown::export_presentation_to_markdown(&reopened.presentation)
        .expect("export");
    assert!(exported.contains("25ms"), "{exported}");
    assert!(exported.contains("[^ai-1]: Baseline measurement."), "{exported}");
}
