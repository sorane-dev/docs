// SPDX-License-Identifier: AGPL-3.0-only
//! MCP tools for MLIT building confirmation (国土交通省 建築確認) workflows.

use std::fs;

use ibis_formats::building_confirmation::{
    BuildingConfirmationData, IcbaXsdVersion, XlsxCellMapping, diff_buildings,
    extract_ifc_building_metadata, prefill_xlsx_bytes,
};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, object, string};
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

fn parse_building(val: &Value) -> Result<BuildingConfirmationData, ToolError> {
    let data: BuildingConfirmationData = serde_json::from_value(val.clone())
        .map_err(|e| ToolError::invalid(format!("invalid building data: {e}")))?;
    data.validate()
        .map_err(|e| ToolError::invalid(e.to_string()))?;
    Ok(data)
}

fn validate_building(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let data_val = args
        .get("building")
        .ok_or_else(|| ToolError::invalid("building is required"))?;
    let data = parse_building(data_val)?;
    let form_id = args.opt_str("docx_form_id")?;
    let mut out = json!({ "valid": true });
    if let Some(fid) = form_id {
        let record = data
            .to_docx_form_record(fid, 1)
            .map_err(|e| ToolError::invalid(e.to_string()))?;
        out["docx_form_record"] = record;
    }
    Ok(out)
}

fn convert_icba_xml(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let mode = args.str_arg("mode")?;
    let xsd_version = match args.opt_str("xsd_version")? {
        Some(raw) => Some(
            IcbaXsdVersion::parse(&raw)
                .map_err(|e| ToolError::invalid(e.to_string()))?,
        ),
        None => None,
    };
    match mode {
        "from_xml" => {
            let xml = args.str_arg("xml")?;
            let data = BuildingConfirmationData::from_icba_xml_with_version(xml, xsd_version)
                .map_err(|e| ToolError::invalid(e.to_string()))?;
            serde_json::to_value(data).map_err(|e| ToolError::new("internal", e.to_string()))
        }
        "to_xml" => {
            let data_val = args
                .get("building")
                .ok_or_else(|| ToolError::invalid("building is required"))?;
            let data = parse_building(data_val)?;
            let xml = data
                .to_icba_xml_with_version(xsd_version.unwrap_or(IcbaXsdVersion::SyntheticV1))
                .map_err(|e| ToolError::invalid(e.to_string()))?;
            Ok(json!({ "xml": xml }))
        }
        "diff_xml" => {
            let before_xml = args.str_arg("before_xml")?;
            let after_xml = args.str_arg("after_xml")?;
            let before =
                BuildingConfirmationData::from_icba_xml_with_version(before_xml, xsd_version)
                    .map_err(|e| ToolError::invalid(e.to_string()))?;
            let after =
                BuildingConfirmationData::from_icba_xml_with_version(after_xml, xsd_version)
                    .map_err(|e| ToolError::invalid(e.to_string()))?;
            let diff = diff_buildings(&before, &after)
                .map_err(|e| ToolError::invalid(e.to_string()))?;
            serde_json::to_value(diff).map_err(|e| ToolError::new("internal", e.to_string()))
        }
        other => Err(ToolError::invalid(format!("unsupported mode '{other}'"))),
    }
}

fn prefill_xlsx(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let template_path =
        paths::resolve(&service.allow_dirs, args.str_arg("template_path")?, &["xlsx"], true)?;
    let mapping_path =
        paths::resolve(&service.allow_dirs, args.str_arg("mapping_path")?, &["json"], true)?;
    let out_path =
        paths::resolve(&service.allow_dirs, args.str_arg("out_path")?, &["xlsx"], false)?;
    let data_val = args
        .get("building")
        .ok_or_else(|| ToolError::invalid("building is required"))?;
    let data = parse_building(data_val)?;

    let template_bytes = fs::read(&template_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", template_path.display())))?;
    let mapping_str = fs::read_to_string(&mapping_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", mapping_path.display())))?;
    let mapping: XlsxCellMapping = serde_json::from_str(&mapping_str)
        .map_err(|e| ToolError::invalid(format!("invalid mapping: {e}")))?;

    let out_bytes = prefill_xlsx_bytes(&template_bytes, &data, &mapping)
        .map_err(|e| ToolError::invalid(e.to_string()))?;
    fs::write(&out_path, &out_bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_path.display())))?;
    Ok(json!({
        "written": out_path.display().to_string(),
        "bytes": out_bytes.len(),
        "sheet": mapping.sheet,
        "field_count": mapping.fields.len(),
    }))
}

fn inspect_ifc(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let ifc_path = paths::resolve(&service.allow_dirs, args.str_arg("ifc_path")?, &["ifc"], true)?;
    let bytes = fs::read(&ifc_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", ifc_path.display())))?;
    let meta = extract_ifc_building_metadata(&bytes)
        .map_err(|e| ToolError::invalid(e.to_string()))?;
    serde_json::to_value(meta).map_err(|e| ToolError::new("internal", e.to_string()))
}

pub(crate) fn tools() -> [Tool; 4] {
    [
        Tool {
            name: "app_validate_building_confirmation",
            description: "Validate common MLIT building confirmation JSON data and optionally generate a docx_form record.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("building", json!({ "type": "object", "description": "Common building confirmation JSON object." })),
                        ("docx_form_id", string("Optional docx_form ID to emit a record.json payload.")),
                    ],
                    &["building"],
                )
            },
            run: validate_building,
        },
        Tool {
            name: "app_convert_icba_building_xml",
            description: "Convert between ICBA building confirmation XML and common building JSON, or diff two XML submissions.",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("mode", json!({ "enum": ["from_xml", "to_xml", "diff_xml"] })),
                        ("xml", string("ICBA XML string (for from_xml).")),
                        ("building", json!({ "type": "object", "description": "Common building JSON (for to_xml)." })),
                        ("before_xml", string("Previous ICBA XML string (for diff_xml).")),
                        ("after_xml", string("Updated ICBA XML string (for diff_xml).")),
                        ("xsd_version", string("Optional ICBA XSD version ('synthetic-v1' or 'icba-2025-v1').")),
                    ],
                    &["mode"],
                )
            },
            run: convert_icba_xml,
        },
        Tool {
            name: "app_prefill_building_xlsx",
            description: "Prefill a building confirmation XLSX form (e.g. 建築工事届 or 省エネ仕様表) from common building JSON.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("template_path", string("Path to the template .xlsx file.")),
                        ("mapping_path", string("Path to the cell mapping .json file.")),
                        ("out_path", string("Output .xlsx path.")),
                        ("building", json!({ "type": "object", "description": "Common building confirmation JSON object." })),
                    ],
                    &["template_path", "mapping_path", "out_path", "building"],
                )
            },
            run: prefill_xlsx,
        },
        Tool {
            name: "app_inspect_building_ifc",
            description: "Extract building confirmation metadata from an IFC STEP file, including storey floor areas in square metres and properties attached to the building and its storeys.",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[("ifc_path", string("Path to the .ifc STEP file."))],
                    &["ifc_path"],
                )
            },
            run: inspect_ifc,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;

    const SAMPLE_JSON: &str =
        include_str!("../../../test/fixtures/building-confirmation/sample-building.json");

    #[test]
    fn mcp_validate_and_icba_xml_roundtrip() {
        let mut service = Service::new(&[], false, Limits::default());
        let building: Value = serde_json::from_str(SAMPLE_JSON).unwrap();

        let res = validate_building(
            &mut service,
            &json!({ "building": building, "docx_form_id": "building-confirmation-application" }),
        )
        .unwrap();
        assert_eq!(res["valid"], true);
        assert_eq!(res["docx_form_record"]["form"]["id"], "building-confirmation-application");

        let xml_res = convert_icba_xml(
            &mut service,
            &json!({ "mode": "to_xml", "building": building }),
        )
        .unwrap();
        let xml_str = xml_res["xml"].as_str().unwrap();

        let parsed = convert_icba_xml(
            &mut service,
            &json!({ "mode": "from_xml", "xml": xml_str }),
        )
        .unwrap();
        assert_eq!(parsed["building"]["primaryUseCode"], "08010");
    }
}
