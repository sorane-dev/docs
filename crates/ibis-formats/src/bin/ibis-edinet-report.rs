// SPDX-License-Identifier: AGPL-3.0-only
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use ibis_formats::xbrl::edinet::{self, MarkdownReport};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [flag, input, taxonomy, role, concept, output] if flag == "--markdown" => {
            let report = edinet::statement_markdown(
                &fs::read(input)?,
                &fs::read(taxonomy)?,
                role.to_str().ok_or("The role must be UTF-8")?,
                concept.to_str().ok_or("The concept must be UTF-8")?,
            )?;
            return write_markdown(Path::new(output), report);
        }
        [flag, input, output] if flag == "--render-markdown" => {
            let input = Path::new(input);
            let report = edinet::render_statement_markdown(
                &fs::read_to_string(input)?,
                &fs::read(input.with_file_name("facts.json"))?,
            )?;
            return write_markdown(Path::new(output), report);
        }
        _ => {}
    }
    let (input, output, taxonomy, statement) = match args.as_slice() {
        [input, output] => (input, output, None, None),
        [input, output, taxonomy] => (input, output, Some(fs::read(taxonomy)?), None),
        [input, output, taxonomy, flag, role] if flag == "--statement" => {
            let role = role.to_str().ok_or("The presentation role must be UTF-8")?;
            (input, output, None, Some((fs::read(taxonomy)?, role)))
        }
        _ => {
            return Err(
                "usage: ibis-edinet-report DISCLOSURE.zip OUTPUT.xlsx [TAXONOMY.zip [--statement ROLE_URI]]\n       ibis-edinet-report --markdown DISCLOSURE.zip TAXONOMY.zip ROLE_URI CONCEPT OUTPUT_DIR\n       ibis-edinet-report --render-markdown SOURCE.md OUTPUT_DIR".into(),
            );
        }
    };
    let bytes = fs::read(input)?;
    let workbook = if let Some((taxonomy, role)) = statement {
        ibis_formats::xbrl::edinet::open_statement_workbook(&bytes, &taxonomy, role)?
    } else {
        ibis_formats::xbrl::edinet::open_workbook_with_taxonomy(&bytes, taxonomy.as_deref())?
            .ok_or("The ZIP does not contain an EDINET PublicDoc manifest")?
    };
    let bytes = workbook
        .source
        .save(&workbook.presentation, Default::default())?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)?
        .write_all(&bytes)?;
    Ok(())
}

fn write_markdown(path: &Path, report: MarkdownReport) -> Result<(), Box<dyn std::error::Error>> {
    fs::create_dir(path)?;
    for (name, contents) in [
        ("source.md", report.source_markdown),
        ("facts.json", report.facts_json),
        ("report.md", report.report_markdown),
        ("report.html", report.report_html),
        ("slides.md", report.slides_markdown),
    ] {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path.join(name))?
            .write_all(contents.as_bytes())?;
    }
    Ok(())
}
