// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Conformance and no-panic regression test against `nst/JSONTestSuite`.
//! Run `scripts/test-data/fetch-json-test-suite.sh` first, then run with `--ignored`.

#[test]
#[ignore = "needs target/json-test-suite/: run scripts/test-data/fetch-json-test-suite.sh"]
fn json_test_suite_structured_preview_baseline() {
    let root = std::env::var_os("IBIS_JSON_TEST_SUITE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/json-test-suite")
        });
    let dir = root.join("test_parsing");
    assert!(
        dir.is_dir(),
        "{} missing (run scripts/test-data/fetch-json-test-suite.sh)",
        dir.display()
    );

    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no JSONTestSuite files found");

    let mut panics = Vec::new();
    let mut y_total = 0usize;
    let mut y_passed = 0usize;
    let mut n_total = 0usize;
    let mut n_rejected = 0usize;
    let mut i_total = 0usize;
    let mut i_passed = 0usize;
    let mut y_failures = Vec::new();
    let mut n_accepted = Vec::new();

    for path in &files {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{name}: {e}"));
        let res = std::panic::catch_unwind(|| {
            let preview = ibis_formats::structured_preview::read("json", &bytes)?;
            let _wb = ibis_formats::structured_preview::open_as_workbook("json", &bytes)
                .map_err(|e| e.to_string())?;
            Ok::<_, String>(preview)
        });

        if name.starts_with("y_") {
            y_total += 1;
            match res {
                Err(_) => panics.push(name),
                Ok(Ok(_)) => y_passed += 1,
                Ok(Err(err)) => y_failures.push(format!("{name}\t{err}")),
            }
        } else if name.starts_with("n_") {
            n_total += 1;
            match res {
                Err(_) => panics.push(name),
                Ok(Err(_)) => n_rejected += 1,
                Ok(Ok(_)) => n_accepted.push(name),
            }
        } else {
            i_total += 1;
            match res {
                Err(_) => panics.push(name),
                Ok(Ok(_)) => i_passed += 1,
                Ok(Err(_)) => {}
            }
        }
    }

    std::fs::write(root.join("y_failures.tsv"), y_failures.join("\n")).unwrap();
    std::fs::write(root.join("n_accepted.tsv"), n_accepted.join("\n")).unwrap();
    eprintln!(
        "JSONTestSuite: y {y_passed}/{y_total}, n rejected {n_rejected}/{n_total}, i accepted {i_passed}/{i_total}, panics {}",
        panics.len()
    );

    assert!(panics.is_empty(), "JSONTestSuite panics: {panics:?}");
    assert!(
        y_passed >= 95,
        "JSONTestSuite y_* regression: {y_passed}/{y_total}"
    );
    assert!(
        n_rejected >= 188,
        "JSONTestSuite n_* regression: {n_rejected}/{n_total}"
    );
}
