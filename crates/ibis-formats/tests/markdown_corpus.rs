// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Corpus smoke test over repository Markdown documentation (`docs/**/*.md`).
//! Run with `--ignored` (and `RUST_MIN_STACK=16777216`).

#[test]
#[ignore = "corpus smoke test over docs/**/*.md"]
fn docs_markdown_corpus_survives_docx_roundtrip_idempotently() {
    let docs_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    let mut files = Vec::new();
    fn collect_md(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_md(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("md") {
                out.push(path);
            }
        }
    }
    collect_md(&docs_dir, &mut files);
    files.sort();
    assert!(!files.is_empty(), "expected docs/**/*.md files");

    let mut failures = Vec::new();
    for path in &files {
        let raw = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let base_dir = path.parent();
        let res = std::panic::catch_unwind(|| {
            let opened0 = ibis_formats::markdown::open_markdown_with_base_dir(
                raw.as_bytes().to_vec(),
                base_dir,
            )
            .map_err(|e| format!("open0: {e}"))?;
            let docx1 = opened0
                .source
                .save(&opened0.presentation, ibis_formats::SaveOptions::default())
                .map_err(|e| format!("save1: {e}"))?;
            let open1 = ibis_formats::open(docx1).map_err(|e| format!("open1: {e}"))?;
            let md1 = ibis_formats::markdown::export_presentation_to_markdown(&open1.presentation)
                .map_err(|e| format!("export1: {e}"))?;

            let opened1 = ibis_formats::markdown::open_markdown_with_base_dir(
                md1.as_bytes().to_vec(),
                base_dir,
            )
            .map_err(|e| format!("open1_md: {e}"))?;
            let docx2 = opened1
                .source
                .save(&opened1.presentation, ibis_formats::SaveOptions::default())
                .map_err(|e| format!("save2: {e}"))?;
            let open2 = ibis_formats::open(docx2).map_err(|e| format!("open2: {e}"))?;
            let md2 = ibis_formats::markdown::export_presentation_to_markdown(&open2.presentation)
                .map_err(|e| format!("export2: {e}"))?;

            let h1 = ibis_formats::markdown::normalised_gfm_html(&md1);
            let h2 = ibis_formats::markdown::normalised_gfm_html(&md2);
            if h1 != h2 {
                return Err(format!("HTML changed on pass 2 (len {} vs {})", md1.len(), md2.len()));
            }
            Ok(())
        });
        match res {
            Ok(Ok(())) => {}
            Ok(Err(err)) => failures.push(format!("{}: {err}", path.display())),
            Err(_) => failures.push(format!("{}: panic", path.display())),
        }
    }

    eprintln!(
        "Docs Markdown corpus round trip: {} / {} files",
        files.len() - failures.len(),
        files.len()
    );
    assert!(
        failures.is_empty(),
        "Corpus failures ({}):\n{}",
        failures.len(),
        failures.join("\n")
    );
}
