// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for batch-consolidating multiple collected `.xlsx`
//! or `.csv` files into one unified `.xlsx` or `.csv` workbook.

use std::fs;

use ibis_formats::consolidate::{
    ConsolidateInput, consolidate_form_cells, consolidate_tables, table_to_csv_bytes,
    table_to_xlsx_bytes,
};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, boolean, integer, object, string};
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

fn load_inputs(service: &Service, raw_paths: &[Value]) -> Result<Vec<ConsolidateInput>, ToolError> {
    let mut inputs = Vec::with_capacity(raw_paths.len());
    for v in raw_paths {
        let raw = v
            .as_str()
            .ok_or_else(|| ToolError::invalid("each input_path must be a string"))?;
        let p = paths::resolve(&service.allow_dirs, raw, &["xlsx", "csv"], true)?;
        let bytes =
            fs::read(&p).map_err(|e| ToolError::invalid(format!("{}: {e}", p.display())))?;
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        inputs.push(ConsolidateInput { name, bytes });
    }
    Ok(inputs)
}

fn write_table_output(
    service: &Service,
    out_raw: &str,
    table: &[Vec<String>],
    sheet_name: &str,
) -> Result<(String, usize), ToolError> {
    let out_path = paths::resolve(&service.allow_dirs, out_raw, &["xlsx", "csv"], false)?;
    let lower = out_path.to_string_lossy().to_ascii_lowercase();
    let bytes = if lower.ends_with(".csv") {
        table_to_csv_bytes(table)
    } else {
        table_to_xlsx_bytes(table, sheet_name).map_err(ToolError::invalid)?
    };
    fs::write(&out_path, &bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_path.display())))?;
    Ok((out_path.display().to_string(), bytes.len()))
}

fn consolidate_tables_tool(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let paths_arr = args
        .get("input_paths")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ToolError::invalid("input_paths array is required"))?;
    let inputs = load_inputs(service, paths_arr)?;
    let sheet = args.opt_str("sheet")?;
    let header_row = args
        .get("header_row")
        .and_then(|v| v.as_u64())
        .unwrap_or(1)
        .max(1) as u32;
    let include_source = args
        .get("include_source_column")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let (table, report) = consolidate_tables(&inputs, sheet, header_row, include_source)
        .map_err(ToolError::invalid)?;
    let (written, bytes) = write_table_output(
        service,
        args.str_arg("output_path")?,
        &table,
        args.opt_str("output_sheet")?.unwrap_or("集計"),
    )?;

    Ok(json!({
        "written": written,
        "bytes": bytes,
        "report": report,
    }))
}

fn consolidate_forms_tool(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let paths_arr = args
        .get("input_paths")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ToolError::invalid("input_paths array is required"))?;
    let inputs = load_inputs(service, paths_arr)?;
    let sheet = args.opt_str("sheet")?;
    let include_source = args
        .get("include_source_column")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let mappings_arr = args
        .get("cell_mappings")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ToolError::invalid("cell_mappings array is required"))?;
    let mut mappings = Vec::with_capacity(mappings_arr.len());
    for m in mappings_arr {
        let label = m
            .get("label")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::invalid("each cell_mapping requires 'label'"))?
            .to_string();
        let cell = m
            .get("cell")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::invalid("each cell_mapping requires 'cell' (e.g. 'C4')"))?
            .to_string();
        mappings.push((label, cell));
    }

    let (table, report) =
        consolidate_form_cells(&inputs, sheet, &mappings, include_source).map_err(ToolError::invalid)?;
    let (written, bytes) = write_table_output(
        service,
        args.str_arg("output_path")?,
        &table,
        args.opt_str("output_sheet")?.unwrap_or("集計"),
    )?;

    Ok(json!({
        "written": written,
        "bytes": bytes,
        "report": report,
    }))
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "xlsx_consolidate_tables",
            description: "Consolidate matching table rows across multiple collected .xlsx or .csv files into one .xlsx or .csv summary file with a _source_file provenance column.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("input_paths", json!({"type": "array", "minItems": 1, "items": {"type": "string"}})),
                        ("output_path", string("Destination .xlsx or .csv file path.")),
                        ("sheet", string("Optional source worksheet name (default first sheet).")),
                        ("header_row", integer("1-based header row index (default 1).")),
                        ("include_source_column", boolean("Prepend _source_file column (default true).")),
                        ("output_sheet", string("Worksheet name when writing .xlsx (default 集計).")),
                    ],
                    &["input_paths", "output_path"],
                )
            },
            run: consolidate_tables_tool,
        },
        Tool {
            name: "xlsx_consolidate_forms",
            description: "Extract specified A1 cell coordinates (e.g. C4, E10) from multiple collected fixed-form .xlsx files into one summary .xlsx or .csv table.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("input_paths", json!({"type": "array", "minItems": 1, "items": {"type": "string"}})),
                        ("output_path", string("Destination .xlsx or .csv file path.")),
                        (
                            "cell_mappings",
                            json!({
                                "type": "array",
                                "minItems": 1,
                                "items": {
                                    "type": "object",
                                    "additionalProperties": false,
                                    "required": ["label", "cell"],
                                    "properties": {
                                        "label": {"type": "string"},
                                        "cell": {"type": "string"}
                                    }
                                }
                            }),
                        ),
                        ("sheet", string("Optional source worksheet name (default first sheet).")),
                        ("include_source_column", boolean("Prepend _source_file column (default true).")),
                        ("output_sheet", string("Worksheet name when writing .xlsx (default 集計).")),
                    ],
                    &["input_paths", "output_path", "cell_mappings"],
                )
            },
            run: consolidate_forms_tool,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;

    #[test]
    fn tools_consolidate_tables_and_forms() {
        let dir = tempfile::tempdir().unwrap();
        let f1 = dir.path().join("dept1.csv");
        let f2 = dir.path().join("dept2.csv");
        let out = dir.path().join("summary.xlsx");

        fs::write(&f1, "項目,件数\n相談,10\n").unwrap();
        fs::write(&f2, "項目,件数\n相談,25\n").unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let res = consolidate_tables_tool(
            &mut svc,
            &json!({
                "input_paths": [f1.to_str().unwrap(), f2.to_str().unwrap()],
                "output_path": out.to_str().unwrap(),
            }),
        )
        .unwrap();
        assert_eq!(res["report"]["files_processed"], 2);
        assert_eq!(res["report"]["total_rows"], 2);
        assert!(out.exists());
    }
}
