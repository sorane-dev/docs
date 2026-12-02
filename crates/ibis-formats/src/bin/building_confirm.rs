// SPDX-License-Identifier: AGPL-3.0-only
//! CLI for building confirmation (建築確認) validation, ICBA XML bridging,
//! DOCX/XLSX prefill, and IFC metadata extraction.

use std::{env, fs, path::PathBuf, process};

use ibis_formats::building_confirmation::{
    BuildingConfirmationData, IcbaXsdVersion, XlsxCellMapping, diff_buildings,
    extract_ifc_building_metadata, prefill_xlsx_bytes,
};

fn usage() -> ! {
    eprintln!(
        "Usage:
  building_confirm validate <building.json>
  building_confirm to-docx-record <building.json> <out-record.json>
  building_confirm from-xml <input.xml> <out-building.json> [--xsd-version <ver>]
  building_confirm to-xml <building.json> <out.xml> [--xsd-version <ver>]
  building_confirm diff-xml <before.xml> <after.xml> [--xsd-version <ver>]
  building_confirm prefill-xlsx <template.xlsx> <building.json> <mapping.json> <out.xlsx>
  building_confirm inspect-ifc <model.ifc>"
    );
    process::exit(2);
}

fn read_str(path: &PathBuf) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| {
        eprintln!("{}: {e}", path.display());
        process::exit(1);
    })
}

fn read_bytes(path: &PathBuf) -> Vec<u8> {
    fs::read(path).unwrap_or_else(|e| {
        eprintln!("{}: {e}", path.display());
        process::exit(1);
    })
}

fn parse_xsd_version_flag(tail: &[String]) -> Result<Option<IcbaXsdVersion>, String> {
    match tail {
        [] => Ok(None),
        [flag, ver] if flag == "--xsd-version" => {
            IcbaXsdVersion::parse(ver).map(Some).map_err(|e| e.to_string())
        }
        _ => Err("Invalid arguments; expected optional --xsd-version <ver>".to_owned()),
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        usage();
    };
    match cmd {
        "validate" if args.len() == 2 => {
            let data: BuildingConfirmationData =
                serde_json::from_str(&read_str(&PathBuf::from(&args[1])))
                    .map_err(|e| e.to_string())?;
            data.validate().map_err(|e| e.to_string())?;
            println!("OK");
        }
        "to-docx-record" if args.len() == 3 => {
            let data: BuildingConfirmationData =
                serde_json::from_str(&read_str(&PathBuf::from(&args[1])))
                    .map_err(|e| e.to_string())?;
            let rec = data
                .to_docx_form_record("building-confirmation-application", 1)
                .map_err(|e| e.to_string())?;
            let out = serde_json::to_string_pretty(&rec).map_err(|e| e.to_string())?;
            fs::write(&args[2], format!("{out}\n")).map_err(|e| e.to_string())?;
        }
        "from-xml" if args.len() == 3 || args.len() == 5 => {
            let version = parse_xsd_version_flag(&args[3..])?;
            let data = BuildingConfirmationData::from_icba_xml_with_version(
                &read_str(&PathBuf::from(&args[1])),
                version,
            )
            .map_err(|e| e.to_string())?;
            let out = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?;
            fs::write(&args[2], format!("{out}\n")).map_err(|e| e.to_string())?;
        }
        "to-xml" if args.len() == 3 || args.len() == 5 => {
            let version = parse_xsd_version_flag(&args[3..])?.unwrap_or(IcbaXsdVersion::SyntheticV1);
            let data: BuildingConfirmationData =
                serde_json::from_str(&read_str(&PathBuf::from(&args[1])))
                    .map_err(|e| e.to_string())?;
            let xml = data
                .to_icba_xml_with_version(version)
                .map_err(|e| e.to_string())?;
            fs::write(&args[2], xml).map_err(|e| e.to_string())?;
        }
        "diff-xml" if args.len() == 3 || args.len() == 5 => {
            let version = parse_xsd_version_flag(&args[3..])?;
            let before = BuildingConfirmationData::from_icba_xml_with_version(
                &read_str(&PathBuf::from(&args[1])),
                version,
            )
            .map_err(|e| e.to_string())?;
            let after = BuildingConfirmationData::from_icba_xml_with_version(
                &read_str(&PathBuf::from(&args[2])),
                version,
            )
            .map_err(|e| e.to_string())?;
            let diff = diff_buildings(&before, &after).map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&diff).map_err(|e| e.to_string())?
            );
        }
        "prefill-xlsx" if args.len() == 5 => {
            let template = read_bytes(&PathBuf::from(&args[1]));
            let data: BuildingConfirmationData =
                serde_json::from_str(&read_str(&PathBuf::from(&args[2])))
                    .map_err(|e| e.to_string())?;
            let mapping: XlsxCellMapping =
                serde_json::from_str(&read_str(&PathBuf::from(&args[3])))
                    .map_err(|e| e.to_string())?;
            let out = prefill_xlsx_bytes(&template, &data, &mapping).map_err(|e| e.to_string())?;
            fs::write(&args[4], out).map_err(|e| e.to_string())?;
        }
        "inspect-ifc" if args.len() == 2 => {
            let meta = extract_ifc_building_metadata(&read_bytes(&PathBuf::from(&args[1])))
                .map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())?
            );
        }
        _ => usage(),
    }
    Ok(())
}

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err}");
        process::exit(1);
    }
}
