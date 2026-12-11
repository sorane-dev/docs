// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Conformance and no-panic regression test against `yaml/yaml-test-suite`.
//! Run `scripts/test-data/fetch-yaml-test-suite.sh` first, then run with `--ignored`.

fn collect_case_dirs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut subdirs = Vec::new();
    let mut has_yaml = false;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.starts_with('.') {
                subdirs.push(path);
            }
        } else if path.file_name().and_then(|n| n.to_str()) == Some("in.yaml") {
            has_yaml = true;
        }
    }
    if has_yaml {
        out.push(dir.to_path_buf());
    } else {
        subdirs.sort();
        for sub in subdirs {
            collect_case_dirs(&sub, out);
        }
    }
}

#[test]
#[ignore = "needs target/yaml-test-suite/: run scripts/test-data/fetch-yaml-test-suite.sh"]
fn yaml_test_suite_structured_preview_baseline() {
    let root = std::env::var_os("IBIS_YAML_TEST_SUITE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/yaml-test-suite")
        });
    assert!(
        root.is_dir(),
        "{} missing (run scripts/test-data/fetch-yaml-test-suite.sh)",
        root.display()
    );

    let mut cases = Vec::new();
    collect_case_dirs(&root, &mut cases);
    assert!(!cases.is_empty(), "no yaml-test-suite cases found");

    let mut panics = Vec::new();
    let mut valid_total = 0usize;
    let mut valid_passed = 0usize;
    let mut invalid_total = 0usize;
    let mut invalid_rejected = 0usize;
    let mut valid_failures = Vec::new();

    for case_dir in &cases {
        let rel = case_dir
            .strip_prefix(&root)
            .unwrap_or(case_dir)
            .display()
            .to_string();
        let bytes = std::fs::read(case_dir.join("in.yaml"))
            .unwrap_or_else(|e| panic!("{rel}/in.yaml: {e}"));
        let is_error = case_dir.join("error").exists();

        let res = std::panic::catch_unwind(|| {
            let preview = ibis_formats::structured_preview::read("yaml", &bytes)?;
            let _wb = ibis_formats::structured_preview::open_as_workbook("yaml", &bytes)
                .map_err(|e| e.to_string())?;
            Ok::<_, String>(preview)
        });

        match res {
            Err(_) => panics.push(rel),
            Ok(Ok(_)) => {
                if is_error {
                    invalid_total += 1;
                } else {
                    valid_total += 1;
                    valid_passed += 1;
                }
            }
            Ok(Err(err)) => {
                if is_error {
                    invalid_total += 1;
                    invalid_rejected += 1;
                } else {
                    valid_total += 1;
                    valid_failures.push(format!("{rel}\t{err}"));
                }
            }
        }
    }

    std::fs::write(root.join("valid_failures.tsv"), valid_failures.join("\n")).unwrap();
    eprintln!(
        "yaml-test-suite: valid {valid_passed}/{valid_total}, invalid rejected {invalid_rejected}/{invalid_total}, panics {}",
        panics.len()
    );

    assert!(panics.is_empty(), "yaml-test-suite panics: {panics:?}");
    assert!(
        valid_passed >= 1272,
        "yaml-test-suite valid regression: {valid_passed}/{valid_total}"
    );
    assert!(
        invalid_rejected >= 425,
        "yaml-test-suite invalid rejection regression: {invalid_rejected}/{invalid_total}"
    );
}
