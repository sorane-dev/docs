// SPDX-License-Identifier: AGPL-3.0-only
use std::fs::{self, OpenOptions};
use std::io::Write;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (input, output, taxonomy, statement) = match args.as_slice() {
        [input, output] => (input, output, None, None),
        [input, output, taxonomy] => (input, output, Some(fs::read(taxonomy)?), None),
        [input, output, taxonomy, flag, role] if flag == "--statement" => {
            let role = role.to_str().ok_or("The presentation role must be UTF-8")?;
            (input, output, None, Some((fs::read(taxonomy)?, role)))
        }
        _ => {
            return Err(
                "usage: ibis-edinet-report DISCLOSURE.zip OUTPUT.xlsx [TAXONOMY.zip [--statement ROLE_URI]]".into(),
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
