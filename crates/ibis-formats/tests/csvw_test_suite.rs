// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Conformance and no-panic regression test against `w3c/csvw` test CSV files.
//! Run `scripts/test-data/fetch-csvw-tests.sh` first, then run with `--ignored`.

fn collect_csv_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_csv_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("csv") {
            out.push(path);
        }
    }
}

#[test]
#[ignore = "needs target/csvw-tests/tests: run scripts/test-data/fetch-csvw-tests.sh"]
fn csvw_test_suite_open_and_no_panic() {
    let root = std::env::var_os("IBIS_CSVW_TESTS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/csvw-tests")
        });
    let dir = root.join("tests");
    assert!(
        dir.is_dir(),
        "{} missing (run scripts/test-data/fetch-csvw-tests.sh)",
        dir.display()
    );

    let mut files = Vec::new();
    collect_csv_files(&dir, &mut files);
    assert!(!files.is_empty(), "no CSV files found in {}", dir.display());

    let mut panics = Vec::new();
    let mut opened_ok = 0usize;
    let mut failures = Vec::new();
    for path in &files {
        let rel = path.strip_prefix(&root).unwrap_or(path).display().to_string();
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let res = std::panic::catch_unwind(|| {
            ibis_formats::csv::import(&bytes, &ibis_formats::csv::ImportOptions::default())
                .map_err(|e| e.to_string())
        });
        match res {
            Err(_) => panics.push(rel),
            Ok(Ok(_)) => opened_ok += 1,
            Ok(Err(err)) => failures.push(format!("{rel}\t{err}")),
        }
    }

    std::fs::write(root.join("failures.tsv"), failures.join("\n")).unwrap();
    eprintln!(
        "w3c/csvw CSVs: opened {opened_ok}/{}, panics {}",
        files.len(),
        panics.len()
    );

    assert!(panics.is_empty(), "csvw panics: {panics:?}");
    assert!(
        opened_ok >= 202,
        "w3c/csvw CSVs regression: opened {opened_ok}/{}",
        files.len()
    );
}
