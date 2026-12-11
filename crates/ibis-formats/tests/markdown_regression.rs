// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Always-on regression tests for Markdown -> DOCX -> Markdown roundtrips
//! covering GFM tables, nested task lists, footnotes, and mixed block constructs.

fn round_trip_docx(markdown: &str) -> String {
    let docx = ibis_formats::markdown::import_markdown_to_docx_bytes(markdown.as_bytes())
        .expect("import_markdown_to_docx_bytes");
    let opened = ibis_formats::open(docx).expect("open docx");
    ibis_formats::markdown::export_presentation_to_markdown(&opened.presentation)
        .expect("export_presentation_to_markdown")
}

#[test]
fn footnote_labels_transitive_refs_undefined_and_codeblocks_roundtrip_through_docx() {
    let source = concat!(
        "Alpha[^日本語-1] and Beta[^note_b] and literal[^undefined-ref].\n\n",
        "[^日本語-1]: First note referencing[^transitive-2].\n\n",
        "[^transitive-2]:\n",
        "        indented code inside footnote\n\n",
        "[^note_b]:\n",
        "    > Quoted line in footnote.\n\n",
        "[^unused-def]: Should not become a footnote.\n",
    );

    let pass1 = round_trip_docx(source);
    let pass2 = round_trip_docx(&pass1);

    assert_eq!(pass1, pass2, "footnote roundtrip should be idempotent");
    assert_eq!(
        ibis_formats::markdown::normalised_gfm_html(&pass1),
        ibis_formats::markdown::normalised_gfm_html(source),
    );
    assert!(pass1.contains("[^日本語-1]"), "expected non-ASCII label preserved:\n{pass1}");
    assert!(pass1.contains("[^transitive-2]"), "expected transitive footnote preserved:\n{pass1}");
    assert!(pass1.contains("[^note_b]"), "expected note_b label preserved:\n{pass1}");
    assert!(pass1.contains("literal[^undefined-ref]"), "undefined ref must stay plain text:\n{pass1}");
    assert!(!pass1.contains("Should not become a footnote"), "unused def must be omitted:\n{pass1}");
}

#[test]
fn nested_task_lists_and_mixed_lists_preserve_indentation_and_state() {
    let source = concat!(
        "- [x] Root done\n",
        "  - [ ] Child todo\n",
        "    - [x] Grandchild done\n",
        "  - [x] Child done\n",
        "- [ ] Root todo\n",
        "\n",
        "- Regular item\n",
        "  - Nested regular\n",
    );

    let pass1 = round_trip_docx(source);
    let pass2 = round_trip_docx(&pass1);

    assert_eq!(pass1, pass2, "nested task list roundtrip should be idempotent");
    assert_eq!(
        ibis_formats::markdown::normalised_gfm_html(&pass1),
        ibis_formats::markdown::normalised_gfm_html(source),
    );
    assert!(pass1.contains("- [x] Root done\n"), "{pass1}");
    assert!(pass1.contains("  - [ ] Child todo\n"), "{pass1}");
    assert!(pass1.contains("    - [x] Grandchild done\n"), "{pass1}");
    assert!(pass1.contains("  - [x] Child done\n"), "{pass1}");
    assert!(pass1.contains("- [ ] Root todo\n"), "{pass1}");
}

#[test]
fn gfm_tables_pipeless_minimal_separator_truncation_and_code_pipes_roundtrip() {
    let source = concat!(
        "ColA | ColB | ColC\n",
        ":--- | :---: | ---:\n",
        "a\\|b | `x|y` | 10\n",
        "short\n",
        "1 | 2 | 3 | 4 | 5\n",
        "\n",
        "| Single |\n",
        "|-|\n",
        "| ok |\n",
    );

    let pass1 = round_trip_docx(source);
    let pass2 = round_trip_docx(&pass1);

    assert_eq!(pass1, pass2, "GFM table roundtrip should be idempotent");
    assert_eq!(
        ibis_formats::markdown::normalised_gfm_html(&pass1),
        ibis_formats::markdown::normalised_gfm_html(source),
    );
    assert!(pass1.contains("| ColA | ColB | ColC |\n"), "{pass1}");
    assert!(pass1.contains("| :--- | :---: | ---: |\n"), "{pass1}");
    assert!(!pass1.contains("| 4 |"), "extra body columns must be truncated:\n{pass1}");
    assert!(pass1.contains("| Single |\n| --- |\n| ok |\n"), "{pass1}");
}

#[test]
fn gfm_table_stops_at_following_blockquote_without_blank_line() {
    let source = concat!(
        "Intro line\n\n",
        "H1 | H2\n",
        "--- | ---\n",
        "r1 | r2\n",
        "> Quote after table\n",
    );

    let pass1 = round_trip_docx(source);
    let pass2 = round_trip_docx(&pass1);

    assert_eq!(pass1, pass2, "table interruption roundtrip should be idempotent");
    assert_eq!(
        ibis_formats::markdown::normalised_gfm_html(&pass1),
        ibis_formats::markdown::normalised_gfm_html(source),
    );
    assert!(pass1.contains("Intro line\n\n| H1 | H2 |"), "{pass1}");
    assert!(pass1.contains("> Quote after table"), "{pass1}");
}
