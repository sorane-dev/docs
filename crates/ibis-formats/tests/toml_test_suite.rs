// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Conformance and no-panic regression test against `toml-lang/toml-test`.
//! Run `scripts/test-data/fetch-toml-test-suite.sh` first, then run with `--ignored`.

fn collect_toml_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_toml_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("toml") {
            out.push(path);
        }
    }
}

#[test]
#[ignore = "needs target/toml-test/: run scripts/test-data/fetch-toml-test-suite.sh"]
fn toml_test_suite_structured_preview_baseline() {
    let root = std::env::var_os("IBIS_TOML_TEST")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/toml-test")
        });
    let valid_dir = root.join("tests/valid");
    let invalid_dir = root.join("tests/invalid");
    assert!(
        valid_dir.is_dir() && invalid_dir.is_dir(),
        "{} missing (run scripts/test-data/fetch-toml-test-suite.sh)",
        root.display()
    );

    let mut valid_files = Vec::new();
    let mut invalid_files = Vec::new();
    collect_toml_files(&valid_dir, &mut valid_files);
    collect_toml_files(&invalid_dir, &mut invalid_files);
    assert!(!valid_files.is_empty(), "no valid toml-test files found");
    assert!(!invalid_files.is_empty(), "no invalid toml-test files found");

    let mut panics = Vec::new();
    let mut valid_passed = 0usize;
    let mut valid_failures = Vec::new();
    for path in &valid_files {
        let rel = path.strip_prefix(&root).unwrap_or(path).display().to_string();
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let res = std::panic::catch_unwind(|| {
            let preview = ibis_formats::structured_preview::read("toml", &bytes)?;
            let _wb = ibis_formats::structured_preview::open_as_workbook("toml", &bytes)
                .map_err(|e| e.to_string())?;
            Ok::<_, String>(preview)
        });
        match res {
            Err(_) => panics.push(rel),
            Ok(Ok(_)) => valid_passed += 1,
            Ok(Err(err)) => valid_failures.push(format!("{rel}\t{err}")),
        }
    }

    let mut invalid_rejected = 0usize;
    let mut invalid_accepted = Vec::new();
    for path in &invalid_files {
        let rel = path.strip_prefix(&root).unwrap_or(path).display().to_string();
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let res = std::panic::catch_unwind(|| ibis_formats::structured_preview::read("toml", &bytes));
        match res {
            Err(_) => panics.push(rel),
            Ok(Err(_)) => invalid_rejected += 1,
            Ok(Ok(_)) => invalid_accepted.push(rel),
        }
    }

    std::fs::write(root.join("valid_failures.tsv"), valid_failures.join("\n")).unwrap();
    std::fs::write(root.join("invalid_accepted.tsv"), invalid_accepted.join("\n")).unwrap();
    eprintln!(
        "toml-test: valid {valid_passed}/{}, invalid rejected {invalid_rejected}/{}, panics {}",
        valid_files.len(),
        invalid_files.len(),
        panics.len()
    );

    assert!(panics.is_empty(), "toml-test panics: {panics:?}");
    assert!(
        valid_passed >= 264,
        "toml-test valid regression: {valid_passed}/{}",
        valid_files.len()
    );
    assert!(
        invalid_rejected >= 399,
        "toml-test invalid rejection regression: {invalid_rejected}/{}",
        invalid_files.len()
    );
}
