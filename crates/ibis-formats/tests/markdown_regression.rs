// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Always-on regression tests for Markdown roundtrips across DOCX, PPTX, XLSX,
//! soraneDocs extensions (Obsidian, MyST), normalization, and adversarial/property inputs.

fn round_trip_docx(markdown: &str) -> String {
    let docx = ibis_formats::markdown::import_markdown_to_docx_bytes(markdown.as_bytes())
        .expect("import_markdown_to_docx_bytes");
    let opened = ibis_formats::open(docx).expect("open docx");
    ibis_formats::markdown::export_presentation_to_markdown(&opened.presentation)
        .expect("export_presentation_to_markdown")
}

fn round_trip_pptx(markdown: &str) -> String {
    let pptx = ibis_formats::markdown::import_markdown_to_pptx_bytes(markdown.as_bytes())
        .expect("import_markdown_to_pptx_bytes");
    let opened = ibis_formats::open(pptx).expect("open pptx");
    ibis_formats::markdown::export_presentation_markdown(&opened.presentation)
}

fn round_trip_xlsx(markdown: &str) -> String {
    let xlsx = ibis_formats::markdown::import_markdown_to_xlsx_bytes(markdown.as_bytes())
        .expect("import_markdown_to_xlsx_bytes");
    let opened = ibis_formats::open(xlsx).expect("open xlsx");
    ibis_formats::markdown::export_workbook_markdown(&opened.presentation)
        .expect("export_workbook_markdown")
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

// ============================================================================
// Phase 1: soraneDocs extensions (Obsidian, MyST, YAML frontmatter)
// ============================================================================

#[test]
fn obsidian_wikilinks_alerts_and_frontmatter_roundtrip_idempotently() {
    let source = concat!(
        "---\n",
        "title: Obsidian Regression\n",
        "tags: [spec, markdown]\n",
        "---\n\n",
        "# Overview\n\n",
        "See [[Architecture Note|Arch]] and [[Roadmap#Q4]].\n\n",
        "> [!NOTE]\n",
        "> Callout body with **emphasis**.\n\n",
        "> [!WARNING]\n",
        "> Keep link [[Target]] intact.\n",
    );

    let pass1 = round_trip_docx(source);
    let pass2 = round_trip_docx(&pass1);

    assert_eq!(pass1, pass2, "Obsidian + frontmatter roundtrip must be idempotent");
    assert!(pass1.contains("[[Architecture Note|Arch]]"), "{pass1}");
    assert!(pass1.contains("[[Roadmap#Q4]]"), "{pass1}");
    assert!(pass1.contains("> [!NOTE]"), "{pass1}");
    assert!(pass1.contains("> [!WARNING]"), "{pass1}");
    assert!(pass1.contains("title: Obsidian Regression"), "{pass1}");
}

#[test]
fn myst_targets_and_display_math_roundtrip_through_docx() {
    let source = concat!(
        "(sec-overview)=\n",
        "# System Overview\n\n",
        "Inline math $E = mc^2$ and reference [section](#sec-overview).\n\n",
        "$$\n",
        "a^2 + b^2 = c^2\n",
        "$$\n",
    );

    let pass1 = round_trip_docx(source);
    let pass2 = round_trip_docx(&pass1);

    assert_eq!(pass1, pass2, "MyST target + math roundtrip must be idempotent");
    assert!(pass1.contains("# System Overview"), "{pass1}");
    assert!(pass1.contains("$E=mc^{2}$"), "{pass1}");
    assert!(pass1.contains("$$"), "{pass1}");
}

// ============================================================================
// Phase 2: PPTX (Marp) & XLSX (Workbook) Markdown roundtrips
// ============================================================================

#[test]
fn marp_presentation_slides_tables_and_notes_roundtrip_through_pptx() {
    let source = concat!(
        "---\n",
        "marp: true\n",
        "paginate: true\n",
        "---\n\n",
        "# Slide One\n\n",
        "- First point\n",
        "- Second point\n\n",
        "<!-- Speaker note for slide 1 -->\n\n",
        "---\n\n",
        "# Slide Two\n\n",
        "| Metric | Value |\n",
        "| :--- | ---: |\n",
        "| Latency | 12ms |\n",
    );

    let pass1 = round_trip_pptx(source);
    let pass2 = round_trip_pptx(&pass1);

    assert_eq!(pass1, pass2, "PPTX Marp roundtrip must be idempotent:\npass1:\n{pass1}\npass2:\n{pass2}");
    assert!(pass1.contains("marp: true"), "{pass1}");
    assert!(pass1.contains("# Slide One"), "{pass1}");
    assert!(pass1.contains("# Slide Two"), "{pass1}");
    assert!(pass1.contains("Latency"), "{pass1}");
    assert!(pass1.contains("Speaker note for slide 1"), "{pass1}");
}

#[test]
fn workbook_markdown_multi_sheet_tables_roundtrip_through_xlsx() {
    let source = concat!(
        "<!-- xlsx-sheet \"Summary\" -->\n\n",
        "| Item | Count | Code |\n",
        "| :--- | ---: | :--- |\n",
        "| Alpha | 42 | A\\|B |\n\n",
        "<!-- xlsx-sheet \"Details\" -->\n\n",
        "| Key | Flag |\n",
        "| --- | --- |\n",
        "| k1 | TRUE |\n",
    );

    let pass1 = round_trip_xlsx(source);
    let pass2 = round_trip_xlsx(&pass1);

    assert_eq!(pass1, pass2, "XLSX workbook Markdown roundtrip must be idempotent:\npass1:\n{pass1}\npass2:\n{pass2}");
    assert!(pass1.contains("Summary"), "{pass1}");
    assert!(pass1.contains("Details"), "{pass1}");
    assert!(pass1.contains("Alpha"), "{pass1}");
    assert!(pass1.contains("42"), "{pass1}");
    assert!(pass1.contains("A\\|B"), "{pass1}");
}

// ============================================================================
// Phase 3: Normalization, hostile/deeply-nested inputs, and property tests
// ============================================================================

#[test]
fn crlf_and_bom_and_missing_trailing_newline_normalize_to_lf_equivalent() {
    let lf = "# Title\n\n- [x] Task\n  - [ ] Sub\n\n| A | B |\n| --- | --- |\n| 1 | 2 |\n";
    let crlf_bom = format!("\u{FEFF}{}", lf.replace('\n', "\r\n").trim_end_matches("\r\n"));

    let out_lf = round_trip_docx(lf);
    let out_crlf = round_trip_docx(&crlf_bom);

    assert_eq!(
        ibis_formats::markdown::normalised_gfm_html(&out_lf),
        ibis_formats::markdown::normalised_gfm_html(&out_crlf),
    );
    assert_eq!(out_lf, out_crlf);
}

#[test]
fn hostile_and_deeply_nested_markdown_never_panics() {
    let deep_quotes = "> ".repeat(40) + "deep quote\n";
    let deep_lists = (0..16)
        .map(|d| format!("{}- level {d}\n", "  ".repeat(d)))
        .collect::<String>();
    let long_line = "word ".repeat(2000) + "\n";

    let valid_hostile = [
        "",
        "   \n\t\n",
        "```rust\nunclosed fence\n",
        "[unclosed link(http://example.com\n",
        "[^unclosed-footnote\n",
        "| a | b |\n| ---\nunfinished table\n",
        &deep_quotes,
        &deep_lists,
        &long_line,
    ];

    for case in valid_hostile {
        let out = round_trip_docx(case);
        let _ = round_trip_docx(&out);
    }

    // NUL / control characters must never panic (may return clean Err on XML validation).
    let nul_case = "\u{0000}\u{0007}\u{FFFD} control chars\n";
    if let Ok(docx) = ibis_formats::markdown::import_markdown_to_docx_bytes(nul_case.as_bytes()) {
        if let Ok(opened) = ibis_formats::open(docx) {
            let _ = ibis_formats::markdown::export_presentation_to_markdown(&opened.presentation);
        }
    }
}

struct XorShift64(u64);

impl XorShift64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn pick<'a>(&mut self, items: &'a [&'a str]) -> &'a str {
        items[(self.next() as usize) % items.len()]
    }
}

#[test]
fn property_generated_gfm_documents_are_idempotent_and_preserve_html() {
    let mut rng = XorShift64(0x5EED_CAFE_BABE_1234);
    let inline_atoms = [
        "plain",
        "*em*",
        "**strong**",
        "~~del~~",
        "`code`",
        "[link](https://example.com)",
    ];

    for case_idx in 0..40 {
        let mut md = String::new();
        md.push_str(&format!("# Doc {case_idx}\n\n"));

        // Paragraph with random inline atoms + footnote ref
        let atom_count = 2 + (rng.next() % 4) as usize;
        for j in 0..atom_count {
            if j > 0 {
                md.push(' ');
            }
            md.push_str(rng.pick(&inline_atoms));
        }
        md.push_str("[^fn-a].\n\n");

        // Random task list (1-2 levels)
        let tasks = 1 + (rng.next() % 4) as usize;
        for t in 0..tasks {
            let indent = if t > 0 && rng.next() % 2 == 0 { "  " } else { "" };
            let mark = if rng.next() % 2 == 0 { "[x]" } else { "[ ]" };
            md.push_str(&format!("{indent}- {mark} Task {t} {}\n", rng.pick(&inline_atoms)));
        }
        md.push('\n');

        // Random GFM table (with or without outer pipes)
        let outer_pipes = rng.next() % 2 == 0;
        let row = |c1: &str, c2: &str| {
            if outer_pipes {
                format!("| {c1} | {c2} |\n")
            } else {
                format!("{c1} | {c2}\n")
            }
        };
        md.push_str(&row("Col1", "Col2"));
        md.push_str(&row(":---", "---:"));
        let rows = 1 + (rng.next() % 3) as usize;
        for r in 0..rows {
            md.push_str(&row(&format!("r{r}"), rng.pick(&inline_atoms)));
        }
        md.push('\n');

        md.push_str(&format!("[^fn-a]: Note body with {}.\n", rng.pick(&inline_atoms)));

        let pass1 = round_trip_docx(&md);
        let pass2 = round_trip_docx(&pass1);
        assert_eq!(pass1, pass2, "case {case_idx} not idempotent:\ninput:\n{md}\npass1:\n{pass1}\npass2:\n{pass2}");
        assert_eq!(
            ibis_formats::markdown::normalised_gfm_html(&pass1),
            ibis_formats::markdown::normalised_gfm_html(&md),
            "case {case_idx} HTML mismatch:\ninput:\n{md}\npass1:\n{pass1}",
        );
    }
}
