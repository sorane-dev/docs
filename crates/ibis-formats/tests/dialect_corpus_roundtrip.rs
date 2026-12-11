// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Real-world dialect corpus roundtrip test (Obsidian Help, Marpit, MyST-Parser).
//! Run `scripts/test-data/fetch-dialect-corpus.sh` first, then run with `--ignored`.

fn round_trip_with_base(markdown: &str, base_dir: &std::path::Path) -> Result<String, String> {
    let opened = ibis_formats::markdown::open_markdown_with_base_dir(
        markdown.as_bytes().to_vec(),
        Some(base_dir),
    )
    .map_err(|e| format!("open_md: {e}"))?;
    let docx = opened
        .source
        .save(&opened.presentation, ibis_formats::SaveOptions::default())
        .map_err(|e| format!("save_docx: {e}"))?;
    let reopened = ibis_formats::open(docx).map_err(|e| format!("open_docx: {e}"))?;
    ibis_formats::markdown::export_presentation_to_markdown(&reopened.presentation)
        .map_err(|e| format!("export_md: {e}"))
}

#[test]
#[ignore = "needs target/dialect-corpus/: run scripts/test-data/fetch-dialect-corpus.sh"]
fn external_dialect_corpus_survives_docx_roundtrip_idempotently() {
    let dir = std::env::var_os("IBIS_DIALECT_CORPUS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/dialect-corpus")
        });

    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| {
            panic!(
                "{}: {e} (run scripts/test-data/fetch-dialect-corpus.sh)",
                dir.display()
            )
        })
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("md"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no .md files found in {}", dir.display());

    let mut failures = Vec::new();
    for path in &files {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let raw = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let res = std::panic::catch_unwind(|| {
            let md1 = round_trip_with_base(&raw, &dir)?;
            let md2 = round_trip_with_base(&md1, &dir)?;
            Ok::<_, String>((md1, md2))
        });
        match res {
            Ok(Ok((md1, md2))) => {
                let h1 = ibis_formats::markdown::normalised_gfm_html(&md1);
                let h2 = ibis_formats::markdown::normalised_gfm_html(&md2);
                if h1 != h2 {
                    failures.push(format!("{name}: HTML drifted between pass 1 and pass 2"));
                } else {
                    eprintln!("  OK  {name} (exact_eq={})", md1 == md2);
                }
            }
            Ok(Err(e)) => failures.push(format!("{name}: {e}")),
            Err(_) => failures.push(format!("{name}: panic")),
        }
    }

    assert!(
        failures.is_empty(),
        "external dialect corpus failures:\n{}",
        failures.join("\n")
    );
}
