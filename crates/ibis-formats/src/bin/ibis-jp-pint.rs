// SPDX-License-Identifier: AGPL-3.0-only
use std::fs::{self, OpenOptions};
use std::io::Write;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [input, output] = args.as_slice() else {
        return Err("usage: ibis-jp-pint INPUT.xlsx OUTPUT.xml".into());
    };
    let xml = ibis_formats::jp_pint::invoice_from_xlsx(&fs::read(input)?)?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)?
        .write_all(xml.as_bytes())?;
    Ok(())
}
