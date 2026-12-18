// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Build all four single-source policy publication deliverables from one Markdown
//! entrypoint:
//! - `honbun.docx` (`doc` edition)
//! - `policy-list.docx` (`list` edition)
//! - `gaiyo.pptx` (`slides` / `summary` edition with speaker notes)
//! - `rag-chunks.jsonl` (chunked JSONL corpus with attached footnotes & fence expansion)
//! - `preview.html` (HTML preview of the `doc` edition)
//!
//! Usage:
//!   cargo run -p ibis-formats --example publish_single_source -- --input main.md --out-dir out

use std::path::PathBuf;

use ibis_formats::SaveOptions;
use ibis_formats::markdown::sorane_mark_bridge::{
    AiMarkdownExportOptions, PublicationSelectionOptions, export_ai_markdown_document,
    export_markdown_chunks_jsonl, export_markdown_to_html, select_publication_markdown_with_options,
};
use ibis_formats::markdown::{
    open_markdown_presentation_with_base_dir, open_markdown_with_base_dir,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut input: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--input" | "-i" => input = args.next().map(PathBuf::from),
            "--out-dir" | "-o" => out_dir = args.next().map(PathBuf::from),
            other => return Err(format!("unknown argument: {other}").into()),
        }
    }

    let input = input.ok_or("missing --input <main.md>")?;
    let out_dir = out_dir.ok_or("missing --out-dir <dir>")?;
    std::fs::create_dir_all(&out_dir)?;

    let raw = std::fs::read_to_string(&input)?;
    let base_dir = input.parent();

    // 1. Honbun DOCX (`doc` edition)
    let doc_md = select_publication_markdown_with_options(
        &raw,
        &PublicationSelectionOptions {
            targets: &["doc", "full"],
            preserve_speaker_notes: false,
            base_dir,
            ..PublicationSelectionOptions::default()
        },
    )?;
    let honbun_opened = open_markdown_with_base_dir(doc_md.as_bytes().to_vec(), base_dir)?;
    let honbun_bytes = honbun_opened
        .source
        .save(&honbun_opened.presentation, SaveOptions::default())?;
    let honbun_path = out_dir.join("honbun.docx");
    std::fs::write(&honbun_path, &honbun_bytes)?;
    println!(
        "Wrote {} ({} bytes)",
        honbun_path.display(),
        honbun_bytes.len()
    );

    // 2. Policy List DOCX (`list` edition)
    let list_md = select_publication_markdown_with_options(
        &raw,
        &PublicationSelectionOptions {
            targets: &["list"],
            preserve_speaker_notes: false,
            base_dir,
            ..PublicationSelectionOptions::default()
        },
    )?;
    let list_opened = open_markdown_with_base_dir(list_md.as_bytes().to_vec(), base_dir)?;
    let list_bytes = list_opened
        .source
        .save(&list_opened.presentation, SaveOptions::default())?;
    let list_path = out_dir.join("policy-list.docx");
    std::fs::write(&list_path, &list_bytes)?;
    println!("Wrote {} ({} bytes)", list_path.display(), list_bytes.len());

    // 3. Summary PPTX (`slides` / `summary` edition + speaker notes)
    let gaiyo_opened =
        open_markdown_presentation_with_base_dir(raw.as_bytes().to_vec(), base_dir)?;
    let slide_count = gaiyo_opened.presentation.slides.len();
    let gaiyo_bytes = gaiyo_opened
        .source
        .save(&gaiyo_opened.presentation, SaveOptions::default())?;
    let gaiyo_path = out_dir.join("gaiyo.pptx");
    std::fs::write(&gaiyo_path, &gaiyo_bytes)?;
    println!(
        "Wrote {} ({} bytes, {} slides)",
        gaiyo_path.display(),
        gaiyo_bytes.len(),
        slide_count
    );

    // 4. RAG JSONL corpus (with attached footnotes & structured fence expansion)
    let doc_id = input
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("document.md");
    let jsonl = export_markdown_chunks_jsonl(&raw, base_dir, &[], Some(600), Some(doc_id))?;
    let chunk_count = jsonl.lines().count();
    let rag_path = out_dir.join("rag-chunks.jsonl");
    std::fs::write(&rag_path, &jsonl)?;
    println!(
        "Wrote {} ({} bytes, {} chunks)",
        rag_path.display(),
        jsonl.len(),
        chunk_count
    );

    // 5. HTML preview of `doc` edition
    let html = export_markdown_to_html(&doc_md, base_dir, Some("Single-Source Preview"))?;
    let html_path = out_dir.join("preview.html");
    std::fs::write(&html_path, &html)?;
    println!("Wrote {} ({} bytes)", html_path.display(), html.len());

    // 6. AI-Ready Markdown (`ai-ready.md`)
    let ai_doc = export_ai_markdown_document(
        &raw,
        &AiMarkdownExportOptions {
            base_dir,
            ..AiMarkdownExportOptions::default()
        },
    )?;
    let ai_path = out_dir.join("ai-ready.md");
    std::fs::write(&ai_path, &ai_doc.markdown)?;
    println!(
        "Wrote {} ({} bytes, ~{} tokens)",
        ai_path.display(),
        ai_doc.markdown.len(),
        ai_doc.estimated_tokens
    );

    Ok(())
}
