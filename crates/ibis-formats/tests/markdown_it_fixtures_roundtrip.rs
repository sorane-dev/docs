// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Roundtrip test against `markdown-it` fixture files (`tables.txt`, `strikethrough.txt`).
//! Run `scripts/test-data/fetch-markdown-it-fixtures.sh` first, then run with `--ignored`.

struct FixtureExample {
    suite: String,
    number: usize,
    title: String,
    markdown: String,
}

fn parse_markdown_it_fixtures(suite: &str, raw: &str) -> Vec<FixtureExample> {
    let mut examples = Vec::new();
    let lines: Vec<&str> = raw.lines().collect();
    let mut i = 0;
    let mut number = 0;
    let mut pending_title = String::new();
    while i < lines.len() {
        if lines[i] == "." {
            number += 1;
            let title = if pending_title.is_empty() {
                format!("#{number}")
            } else {
                std::mem::take(&mut pending_title)
            };
            i += 1;
            let mut md_lines = Vec::new();
            while i < lines.len() && lines[i] != "." {
                md_lines.push(lines[i]);
                i += 1;
            }
            if i < lines.len() && lines[i] == "." {
                i += 1;
            }
            while i < lines.len() && lines[i] != "." {
                i += 1;
            }
            let mut markdown = md_lines.join("\n");
            if !markdown.is_empty() {
                markdown.push('\n');
            }
            examples.push(FixtureExample {
                suite: suite.to_owned(),
                number,
                title,
                markdown,
            });
        } else if !lines[i].trim().is_empty() {
            pending_title = lines[i].trim().to_owned();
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
#[ignore = "needs target/markdown-it/: run scripts/test-data/fetch-markdown-it-fixtures.sh"]
fn markdown_it_fixtures_baseline() {
    let dir = std::env::var_os("IBIS_MARKDOWN_IT_FIXTURES")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/markdown-it")
        });

    let mut examples = Vec::new();
    for suite in ["tables", "strikethrough"] {
        let path = dir.join(format!("{suite}.txt"));
        let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!(
                "{}: {e} (run scripts/test-data/fetch-markdown-it-fixtures.sh)",
                path.display()
            )
        });
        examples.extend(parse_markdown_it_fixtures(suite, &raw));
    }
    assert!(!examples.is_empty(), "no markdown-it fixtures parsed");

    let mut failures = Vec::new();
    let mut by_suite: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
    for ex in &examples {
        let res = std::panic::catch_unwind(|| round_trip(&ex.markdown));
        let ok = match &res {
            Ok(Ok(written)) => {
                ibis_formats::markdown::normalised_gfm_html(written)
                    == ibis_formats::markdown::normalised_gfm_html(&ex.markdown)
            }
            _ => false,
        };
        let entry = by_suite.entry(ex.suite.clone()).or_default();
        entry.0 += 1;
        if ok {
            entry.1 += 1;
        } else {
            let detail = match res {
                Ok(Ok(written)) => format!("{written:?}"),
                Ok(Err(e)) => format!("error: {e}"),
                Err(_) => "panic".to_owned(),
            };
            failures.push(format!(
                "{}\t{}\t{}\t{:?}\t{}",
                ex.suite, ex.number, ex.title, ex.markdown, detail
            ));
        }
    }

    std::fs::write(dir.join("failures.tsv"), failures.join("\n")).unwrap();
    for (suite, (total, passed)) in &by_suite {
        eprintln!("{passed:>3} / {total:>3}  {suite}");
    }
    let passed = examples.len() - failures.len();
    eprintln!("markdown-it fixtures: {passed} / {} examples", examples.len());
    assert!(
        passed >= 46,
        "markdown-it fixtures regressed below baseline 46/{} (got {passed}): see target/markdown-it/failures.tsv",
        examples.len()
    );
}
