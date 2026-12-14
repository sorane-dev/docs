// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Office-origin reverse roundtrip regression tests:
//!   Office (.docx / .xlsx / .pptx) -> Markdown -> Office -> Markdown
//! Verifies that real benchmark Office documents and rich Office-only constructs
//! (tracked changes, comments, merged cells, ruby, footnotes) survive Markdown export
//! and re-import without panics or structural drift.

use std::path::Path;

fn repo_path(rel: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)
}

#[test]
fn benchmark_docx_files_roundtrip_through_markdown_idempotently() {
    for rel in [
        "test/benchmark/securities-registration-statement.docx",
        "test/corpus-report/docx/list-justify-cell-synthetic.docx",
    ] {
        let bytes = std::fs::read(repo_path(rel)).expect(rel);
        let opened0 = ibis_formats::open(bytes).expect("open source docx");
        let md1 = ibis_formats::markdown::export_presentation_to_markdown(&opened0.presentation)
            .expect("export md1");
        assert!(!md1.trim().is_empty(), "{rel}: exported Markdown was empty");

        let docx1 = ibis_formats::markdown::import_markdown_to_docx_bytes(md1.as_bytes())
            .expect("re-import md1 to docx");
        let opened1 = ibis_formats::open(docx1).expect("open re-imported docx");
        let md2 = ibis_formats::markdown::export_presentation_to_markdown(&opened1.presentation)
            .expect("export md2");

        let docx2 = ibis_formats::markdown::import_markdown_to_docx_bytes(md2.as_bytes())
            .expect("re-import md2 to docx");
        let opened2 = ibis_formats::open(docx2).expect("open pass-2 docx");
        let md3 = ibis_formats::markdown::export_presentation_to_markdown(&opened2.presentation)
            .expect("export md3");

        assert_eq!(
            ibis_formats::markdown::normalised_gfm_html(&md2),
            ibis_formats::markdown::normalised_gfm_html(&md3),
            "{rel}: DOCX -> MD -> DOCX -> MD drifted on second pass"
        );
    }
}

#[test]
fn rich_xlsx_and_benchmark_size_guard_roundtrip_through_workbook_markdown() {
    let source_md = concat!(
        "<!-- xlsx-sheet \"Revenue\" -->\n\n",
        "| Region | Units | Price | Total |\n",
        "| :--- | ---: | ---: | ---: |\n",
        "| East | 10 | 25 | =B2*C2 |\n",
        "| West\\|North | 5 | 40 | =B3*C3 |\n\n",
        "<!-- xlsx-sheet \"Notes\" -->\n\n",
        "| Key | Value |\n",
        "| :--- | :--- |\n",
        "| Status | Approved |\n",
    );
    let xlsx0 = ibis_formats::markdown::import_markdown_to_xlsx_bytes(source_md.as_bytes())
        .expect("build initial xlsx");
    let opened0 = ibis_formats::open(xlsx0).expect("open xlsx0");
    let md1 = ibis_formats::markdown::export_workbook_markdown(&opened0.presentation)
        .expect("export workbook md1");
    let xlsx1 = ibis_formats::markdown::import_markdown_to_xlsx_bytes(md1.as_bytes())
        .expect("re-import md1 to xlsx");
    let opened1 = ibis_formats::open(xlsx1).expect("open re-imported xlsx");
    let md2 = ibis_formats::markdown::export_workbook_markdown(&opened1.presentation)
        .expect("export workbook md2");

    assert_eq!(md1, md2, "XLSX -> MD -> XLSX -> MD drifted on second pass");
    assert!(md1.contains("Revenue"), "{md1}");
    assert!(md1.contains("Notes"), "{md1}");
    assert!(md1.contains("West\\|North"), "{md1}");

    // Oversized benchmark workbook must fail cleanly with size-limit error, never panic.
    let bytes = std::fs::read(repo_path("test/benchmark/coffee-chain-sales-report.xlsx"))
        .expect("read coffee-chain-sales-report.xlsx");
    let big = ibis_formats::open(bytes).expect("open coffee-chain-sales-report.xlsx");
    assert!(
        ibis_formats::markdown::export_workbook_markdown(&big.presentation).is_err(),
        "expected size-limit error on oversized benchmark workbook"
    );
}

#[test]
fn benchmark_pptx_exports_and_reimports_cleanly_through_markdown() {
    let rel = "test/benchmark/earnings-presentation.pptx";
    let bytes = std::fs::read(repo_path(rel)).expect(rel);
    let opened0 = ibis_formats::open(bytes).expect("open source pptx");
    let md1 = ibis_formats::markdown::export_presentation_markdown(&opened0.presentation);
    assert!(!md1.trim().is_empty(), "{rel}: exported presentation Markdown was empty");

    let pptx1 = ibis_formats::markdown::import_markdown_to_pptx_bytes(md1.as_bytes())
        .expect("re-import md1 to pptx");
    let opened1 = ibis_formats::open(pptx1).expect("open re-imported pptx");
    let md2 = ibis_formats::markdown::export_presentation_markdown(&opened1.presentation);
    assert!(!md2.trim().is_empty(), "{rel}: pass-2 presentation Markdown was empty");
    assert_eq!(
        opened1.presentation.slides.len(),
        opened0.presentation.slides.len(),
        "{rel}: slide count changed across Markdown roundtrip"
    );
}

#[test]
fn rich_pptx_slides_tables_and_notes_roundtrip_through_markdown() {
    let source_md = concat!(
        "---\n",
        "marp: true\n",
        "paginate: true\n",
        "---\n\n",
        "# Title Slide\n\n",
        "Subtitle line\n\n",
        "<!-- Presenter note A -->\n\n",
        "---\n\n",
        "# Metrics\n\n",
        "| Metric | Target |\n",
        "| :--- | ---: |\n",
        "| Uptime | 99.9% |\n",
    );
    let pptx0 = ibis_formats::markdown::import_markdown_to_pptx_bytes(source_md.as_bytes())
        .expect("build initial pptx");
    let opened0 = ibis_formats::open(pptx0).expect("open pptx0");
    let md1 = ibis_formats::markdown::export_presentation_markdown(&opened0.presentation);
    let pptx1 = ibis_formats::markdown::import_markdown_to_pptx_bytes(md1.as_bytes())
        .expect("re-import md1 to pptx");
    let opened1 = ibis_formats::open(pptx1).expect("open pptx1");
    let md2 = ibis_formats::markdown::export_presentation_markdown(&opened1.presentation);

    assert_eq!(md1, md2, "rich PPTX -> MD -> PPTX -> MD drifted on second pass");
    assert!(md1.contains("Title Slide"), "{md1}");
    assert!(md1.contains("Presenter note A"), "{md1}");
    assert!(md1.contains("99.9%"), "{md1}");
}

#[test]
fn rich_docx_revisions_comments_ruby_and_footnotes_roundtrip_through_markdown() {
    // Construct a DOCX containing CriticMarkup revisions, comments, ruby, merged cells, and footnotes.
    let source_md = concat!(
        "# Review Document\n\n",
        "Text with {++inserted++}, {--deleted--}, and {>>review note<<} plus {漢字|かんじ}.\n\n",
        "| ColA | ColB |\n",
        "| :--- | ---: |\n",
        "| merged | <!-- colspan:2 --> |\n",
        "| row1 | val1 |\n\n",
        "Footnote ref[^rev-1].\n\n",
        "[^rev-1]: Footnote with **bold**.\n",
    );
    let docx0 = ibis_formats::markdown::import_markdown_to_docx_bytes(source_md.as_bytes())
        .expect("build initial docx");
    let opened0 = ibis_formats::open(docx0).expect("open docx0");
    let md1 = ibis_formats::markdown::export_presentation_to_markdown(&opened0.presentation)
        .expect("export md1");
    let docx1 = ibis_formats::markdown::import_markdown_to_docx_bytes(md1.as_bytes())
        .expect("re-import md1");
    let opened1 = ibis_formats::open(docx1).expect("open docx1");
    let md2 = ibis_formats::markdown::export_presentation_to_markdown(&opened1.presentation)
        .expect("export md2");

    assert_eq!(md1, md2, "rich Office features must stabilize after export");
    assert!(md1.contains("{++inserted++}"), "{md1}");
    assert!(md1.contains("{--deleted--}"), "{md1}");
    assert!(md1.contains("{>>review note<<}"), "{md1}");
    assert!(md1.contains("{漢字|かんじ}"), "{md1}");
    assert!(md1.contains("[^rev-1]"), "{md1}");
}
