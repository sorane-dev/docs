// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! GitHub Flavored Markdown (GFM) extensions roundtrip suite (`cmark-gfm` `test/extensions.txt`),
//! opened as a document, saved to `.docx`, read again and written back to Markdown.
//!
//! `scripts/test-data/fetch-gfm-spec.sh` downloads `extensions.txt` to `target/gfm/`,
//! and this test (run with `--ignored`) parses its examples and writes any failures to
//! `target/gfm/failures.tsv`.

struct GfmExample {
    number: usize,
    section: String,
    markdown: String,
}

fn parse_cmark_gfm_examples(raw: &str) -> Vec<GfmExample> {
    let mut examples = Vec::new();
    let mut section = String::from("General");
    let mut lines = raw.lines().peekable();
    let mut number = 0usize;

    while let Some(line) = lines.next() {
        if let Some(heading) = line.strip_prefix("## ") {
            section = heading.trim().to_owned();
            continue;
        }
        if line == "```````````````````````````````` example" {
            number += 1;
            let mut md_lines = Vec::new();
            let mut in_md = true;
            for inner in lines.by_ref() {
                if inner == "````````````````````````````````" {
                    break;
                }
                if in_md && inner == "." {
                    in_md = false;
                    continue;
                }
                if in_md {
                    md_lines.push(inner.replace('→', "\t"));
                }
            }
            let mut markdown = md_lines.join("\n");
            if !markdown.is_empty() {
                markdown.push('\n');
            }
            examples.push(GfmExample {
                number,
                section: section.clone(),
                markdown,
            });
        }
    }
    examples
}

fn round_trip(markdown: &str) -> Result<String, String> {
    let docx = ibis_formats::markdown::import_markdown_to_docx_bytes(markdown.as_bytes())
        .map_err(|e| e.to_string())?;
    let opened = ibis_formats::open(docx).map_err(|e| e.to_string())?;
    ibis_formats::markdown::export_presentation_to_markdown(&opened.presentation)
        .map_err(|e| e.to_string())
}

#[test]
#[ignore = "needs target/gfm/extensions.txt: run scripts/test-data/fetch-gfm-spec.sh"]
fn gfm_extensions_survive_open_save_and_write_back() {
    let path = std::env::var_os("IBIS_GFM_EXTENSIONS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gfm/extensions.txt")
        });
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let examples = parse_cmark_gfm_examples(&raw);
    assert!(!examples.is_empty(), "no GFM examples parsed");

    let mut failures = Vec::new();
    let mut by_section: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
    for ex in &examples {
        let result = std::panic::catch_unwind(|| {
            let written1 = round_trip(&ex.markdown)?;
            let written2 = round_trip(&written1)?;
            Ok::<_, String>((written1, written2))
        });
        let ok = match &result {
            Ok(Ok((written1, written2))) => {
                let expected = ibis_formats::markdown::normalised_gfm_html(&ex.markdown);
                ibis_formats::markdown::normalised_gfm_html(written1) == expected
                    && ibis_formats::markdown::normalised_gfm_html(written2) == expected
                    && written1 == written2
            }
            _ => false,
        };
        let entry = by_section.entry(ex.section.clone()).or_default();
        entry.0 += 1;
        if ok {
            entry.1 += 1;
        } else {
            let detail = match result {
                Ok(Ok(written)) => format!("{written:?}"),
                Ok(Err(e)) => format!("error: {e}"),
                Err(_) => "panic".to_owned(),
            };
            failures.push(format!("{}\t{}\t{:?}\t{}", ex.number, ex.section, ex.markdown, detail));
        }
    }

    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gfm");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("failures.tsv"), failures.join("\n")).unwrap();
    for (section, (total, passed)) in &by_section {
        eprintln!("{passed:>3} / {total:>3}  {section}");
    }
    let passed = examples.len() - failures.len();
    eprintln!(
        "GFM extensions round trip: {} / {} examples",
        passed,
        examples.len()
    );
    assert_eq!(
        passed,
        examples.len(),
        "GFM roundtrip failed {} examples (got {}/{}): see target/gfm/failures.tsv",
        failures.len(),
        passed,
        examples.len()
    );
}

#[test]
#[ignore = "needs target/gfm/regression.txt: run scripts/test-data/fetch-gfm-spec.sh"]
fn gfm_regression_examples_survive_open_save_and_write_back() {
    let path = std::env::var_os("IBIS_GFM_REGRESSION")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gfm/regression.txt")
        });
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let examples = parse_cmark_gfm_examples(&raw);
    assert!(!examples.is_empty(), "no GFM regression examples parsed");

    let mut failures = Vec::new();
    for ex in &examples {
        let result = std::panic::catch_unwind(|| {
            let written1 = round_trip(&ex.markdown)?;
            let written2 = round_trip(&written1)?;
            Ok::<_, String>((written1, written2))
        });
        let ok = match &result {
            Ok(Ok((written1, written2))) => {
                let expected = ibis_formats::markdown::normalised_gfm_html(&ex.markdown);
                ibis_formats::markdown::normalised_gfm_html(written1) == expected
                    && ibis_formats::markdown::normalised_gfm_html(written2) == expected
                    && written1 == written2
            }
            _ => false,
        };
        if !ok {
            let detail = match result {
                Ok(Ok((written1, _))) => format!("{written1:?}"),
                Ok(Err(e)) => format!("error: {e}"),
                Err(_) => "panic".to_owned(),
            };
            failures.push(format!("{}\t{:?}\t{}", ex.number, ex.markdown, detail));
        }
    }

    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gfm");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("regression_failures.tsv"), failures.join("\n")).unwrap();
    let passed = examples.len() - failures.len();
    eprintln!(
        "GFM regression round trip: {} / {} examples",
        passed,
        examples.len()
    );
    assert_eq!(
        passed,
        examples.len(),
        "GFM regression failed {} examples (got {}/{}): see target/gfm/regression_failures.tsv",
        failures.len(),
        passed,
        examples.len()
    );
}
