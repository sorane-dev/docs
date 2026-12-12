// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Roundtrip test against `pulldown-cmark` extension specs (`table.txt`, `strikethrough.txt`,
//! `footnotes.txt`, `heading_attrs.txt`, `math.txt`).
//! Run `scripts/test-data/fetch-pulldown-specs.sh` first, then run with `--ignored`.

struct SpecExample {
    suite: String,
    number: usize,
    markdown: String,
}

fn parse_pulldown_spec(suite: &str, raw: &str) -> Vec<SpecExample> {
    let mut examples = Vec::new();
    let lines: Vec<&str> = raw.lines().collect();
    let mut i = 0;
    let mut number = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.starts_with("````````````````") && trimmed.ends_with("example") {
            let fence = trimmed.split_whitespace().next().unwrap();
            number += 1;
            i += 1;
            let mut md_lines = Vec::new();
            while i < lines.len() && lines[i] != "." {
                md_lines.push(lines[i]);
                i += 1;
            }
            if i < lines.len() && lines[i] == "." {
                i += 1;
            }
            while i < lines.len() && lines[i].trim() != fence {
                i += 1;
            }
            let mut markdown = md_lines.join("\n");
            if !markdown.is_empty() {
                markdown.push('\n');
            }
            examples.push(SpecExample {
                suite: suite.to_owned(),
                number,
                markdown,
            });
        }
        i += 1;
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
#[ignore = "needs target/pulldown-specs/: run scripts/test-data/fetch-pulldown-specs.sh"]
fn pulldown_cmark_extension_specs_baseline() {
    let dir = std::env::var_os("IBIS_PULLDOWN_SPECS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/pulldown-specs")
        });

    let suites = ["table", "strikethrough", "footnotes", "heading_attrs", "math"];
    let mut examples = Vec::new();
    for suite in suites {
        let path = dir.join(format!("{suite}.txt"));
        let raw = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{}: {e} (run scripts/test-data/fetch-pulldown-specs.sh)", path.display()));
        examples.extend(parse_pulldown_spec(suite, &raw));
    }
    assert!(!examples.is_empty(), "no pulldown-cmark spec examples parsed");

    let mut failures = Vec::new();
    let mut by_suite: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
    for ex in &examples {
        let result = std::panic::catch_unwind(|| round_trip(&ex.markdown));
        let ok = match &result {
            Ok(Ok(written)) => {
                let math = ex.suite == "math";
                let heading_attrs = ex.suite == "heading_attrs";
                ibis_formats::markdown::normalised_pulldown_html(written, math, heading_attrs)
                    == ibis_formats::markdown::normalised_pulldown_html(
                        &ex.markdown,
                        math,
                        heading_attrs,
                    )
            }
            _ => false,
        };
        let entry = by_suite.entry(ex.suite.clone()).or_default();
        entry.0 += 1;
        if ok {
            entry.1 += 1;
        } else {
            let detail = match result {
                Ok(Ok(written)) => format!("{written:?}"),
                Ok(Err(e)) => format!("error: {e}"),
                Err(_) => "panic".to_owned(),
            };
            failures.push(format!("{}\t{}\t{:?}\t{}", ex.suite, ex.number, ex.markdown, detail));
        }
    }

    std::fs::write(dir.join("failures.tsv"), failures.join("\n")).unwrap();
    for (suite, (total, passed)) in &by_suite {
        eprintln!("{passed:>3} / {total:>3}  {suite}");
    }
    let passed = examples.len() - failures.len();
    eprintln!("pulldown-cmark extension specs: {passed} / {} examples", examples.len());
    // Upstream #397 allows spaces just inside inline `$math$` (MathJax-style),
    // which intentionally differs from pulldown-cmark's pandoc-style math spec (120 -> 118).
    assert!(
        passed >= 118,
        "pulldown-cmark extension specs regressed below baseline 118/{} (got {passed}): see target/pulldown-specs/failures.tsv",
        examples.len()
    );
}
