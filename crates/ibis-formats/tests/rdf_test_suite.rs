// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Conformance and no-panic regression test against `w3c/rdf-tests` (RDF 1.1:
//! Turtle, N-Triples, N-Quads, TriG, RDF/XML).
//! Run `scripts/test-data/fetch-rdf-tests.sh` first, then run with `--ignored`.

struct RdfCase {
    suite: String,
    ext: String,
    name: String,
    file: std::path::PathBuf,
    is_negative: bool,
}

fn parse_manifest(suite: &str, ext: &str, dir: &std::path::Path) -> Vec<RdfCase> {
    let manifest = std::fs::read_to_string(dir.join("manifest.ttl"))
        .unwrap_or_else(|e| panic!("{}/manifest.ttl: {e}", dir.display()));
    let mut cases = Vec::new();
    let mut cur_name: Option<String> = None;
    let mut is_negative = false;
    let mut is_test = false;
    let mut action_file: Option<String> = None;

    let flush = |cases: &mut Vec<RdfCase>,
                 cur_name: &mut Option<String>,
                 is_negative: &mut bool,
                 is_test: &mut bool,
                 action_file: &mut Option<String>| {
        if *is_test
            && let (Some(name), Some(file)) = (cur_name.take(), action_file.take())
        {
            let path = dir.join(&file);
            if path.is_file() {
                cases.push(RdfCase {
                    suite: suite.to_owned(),
                    ext: ext.to_owned(),
                    name,
                    file: path,
                    is_negative: *is_negative,
                });
            }
        }
        *cur_name = None;
        *is_negative = false;
        *is_test = false;
        *action_file = None;
    };

    for raw in manifest.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with("<#") && line.contains("rdf:type") {
            flush(
                &mut cases,
                &mut cur_name,
                &mut is_negative,
                &mut is_test,
                &mut action_file,
            );
            let id = line
                .strip_prefix("<#")
                .and_then(|s| s.split('>').next())
                .unwrap_or("")
                .to_owned();
            cur_name = Some(id);
            is_negative = line.contains("Negative");
            is_test = line.contains("rdft:Test");
        } else if line.starts_with("mf:action") {
            if let Some(start) = line.find('<')
                && let Some(end) = line[start + 1..].find('>')
            {
                action_file = Some(line[start + 1..start + 1 + end].to_owned());
            }
        } else if line == "." {
            flush(
                &mut cases,
                &mut cur_name,
                &mut is_negative,
                &mut is_test,
                &mut action_file,
            );
        }
    }
    flush(
        &mut cases,
        &mut cur_name,
        &mut is_negative,
        &mut is_test,
        &mut action_file,
    );
    cases
}

#[test]
#[ignore = "needs target/rdf-tests/: run scripts/test-data/fetch-rdf-tests.sh"]
fn w3c_rdf11_tests_structured_preview_baseline() {
    let root = std::env::var_os("IBIS_RDF_TESTS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rdf-tests")
        });
    let base = root.join("rdf/rdf11");
    assert!(
        base.is_dir(),
        "{} missing (run scripts/test-data/fetch-rdf-tests.sh)",
        base.display()
    );

    let suites = [
        ("rdf-turtle", "ttl"),
        ("rdf-n-triples", "nt"),
        ("rdf-n-quads", "nq"),
        ("rdf-trig", "trig"),
        ("rdf-xml", "rdf"),
    ];
    let mut cases = Vec::new();
    for (dir_name, ext) in suites {
        cases.extend(parse_manifest(dir_name, ext, &base.join(dir_name)));
    }
    assert!(!cases.is_empty(), "no W3C RDF 1.1 test cases parsed");

    let mut panics = Vec::new();
    let mut pos_total = 0usize;
    let mut pos_passed = 0usize;
    let mut neg_total = 0usize;
    let mut neg_rejected = 0usize;
    let mut pos_failures = Vec::new();
    let mut neg_accepted = Vec::new();
    let mut by_suite: std::collections::BTreeMap<String, (usize, usize, usize, usize)> =
        Default::default();

    for c in &cases {
        let Ok(bytes) = std::fs::read(&c.file) else {
            continue;
        };
        let res = std::panic::catch_unwind(|| ibis_formats::structured_preview::read(&c.ext, &bytes));
        let entry = by_suite.entry(c.suite.clone()).or_default();
        if c.is_negative {
            neg_total += 1;
            entry.2 += 1;
            match res {
                Err(_) => panics.push(format!("{}/{}", c.suite, c.name)),
                Ok(Err(_)) => {
                    neg_rejected += 1;
                    entry.3 += 1;
                }
                Ok(Ok(_)) => neg_accepted.push(format!("{}\t{}", c.suite, c.name)),
            }
        } else {
            pos_total += 1;
            entry.0 += 1;
            match res {
                Err(_) => panics.push(format!("{}/{}", c.suite, c.name)),
                Ok(Ok(_)) => {
                    pos_passed += 1;
                    entry.1 += 1;
                }
                Ok(Err(err)) => pos_failures.push(format!("{}\t{}\t{err}", c.suite, c.name)),
            }
        }
    }

    std::fs::write(root.join("pos_failures.tsv"), pos_failures.join("\n")).unwrap();
    std::fs::write(root.join("neg_accepted.tsv"), neg_accepted.join("\n")).unwrap();
    for (suite, (pt, pp, nt, np)) in &by_suite {
        eprintln!("  {suite:<15} pos {pp:>3}/{pt:<3}  neg rejected {np:>3}/{nt:<3}");
    }
    eprintln!(
        "w3c/rdf-tests: pos {pos_passed}/{pos_total}, neg rejected {neg_rejected}/{neg_total}, panics {}",
        panics.len()
    );

    assert!(panics.is_empty(), "w3c/rdf-tests panics: {panics:?}");
    assert!(
        pos_passed >= 485,
        "w3c/rdf-tests positive regression: {pos_passed}/{pos_total}"
    );
}
