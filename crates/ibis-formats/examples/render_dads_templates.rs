// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Generate unpaginated DS-670.1-inspired DADS Word (`.docx`) templates from
//! their authoritative Markdown sources in `docs/templates/`. Use the app
//! command in the template README to populate the Word fields with page numbers.
//!
//! Usage:
//!   cargo run -p ibis-formats --example render_dads_templates

use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let templates_dir = manifest_dir.join("../../docs/templates");

    for stem in ["dads-ds-guideline", "dads-ds-guideline-draft"] {
        let md_path = templates_dir.join(format!("{stem}.md"));
        let docx_path = templates_dir.join(format!("{stem}.docx"));
        let md_bytes = std::fs::read(&md_path)?;
        let opened = ibis_formats::markdown::open_markdown(md_bytes)?;
        let docx_bytes = opened
            .source
            .save(&opened.presentation, Default::default())?;
        std::fs::write(&docx_path, &docx_bytes)?;
        println!(
            "Generated {} ({} bytes)",
            docx_path.display(),
            docx_bytes.len()
        );
    }
    Ok(())
}
