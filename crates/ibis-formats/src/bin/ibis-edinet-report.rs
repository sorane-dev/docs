// SPDX-License-Identifier: AGPL-3.0-only
use std::fs::{self, OpenOptions};
use std::io::Write;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (input, output, taxonomy) = match args.as_slice() {
        [input, output] => (input, output, None),
        [input, output, taxonomy] => (input, output, Some(fs::read(taxonomy)?)),
        _ => {
            return Err(
                "usage: ibis-edinet-report DISCLOSURE.zip OUTPUT.xlsx [TAXONOMY.zip]".into(),
            );
        }
    };
    let bytes = fs::read(input)?;
    let workbook =
        ibis_formats::xbrl::edinet::open_workbook_with_taxonomy(&bytes, taxonomy.as_deref())?
            .ok_or("The ZIP does not contain an EDINET PublicDoc manifest")?;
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
