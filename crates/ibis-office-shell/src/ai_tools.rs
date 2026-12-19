// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! OpenAI Tool definitions and JSON argument parsers for spreadsheet operations.

use ibis_doc_model::ai_sheet::{
    build_delete_axis_command, build_insert_axis_command, build_merge_command,
    build_set_axis_size_command, build_set_comment_command,
    parse_cell_range,
};
use ibis_doc_model::command::Command;
use ibis_doc_model::model::SlideId;
use sorane_vc::sd_jwt::Es256KeyPair;
use sorane_vc::sd_jwt_binding::{ClaimValue, SdJwtTemplateKind};
use ibis_doc_model::sheet::CellRange;
use ibis_doc_model::sheet_command::Axis;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::ai_client::{ToolDefinition, ToolFunctionDef};

pub const MAX_READ_CELLS: usize = 200;

/// Tool definitions exposed to the OpenAI-compatible API for spreadsheets.
pub fn spreadsheet_tool_definitions() -> Vec<ToolDefinition> {
    let mut tools = vec![
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "get_workbook_context".into(),
                description: "Get the worksheet, selection, and pinned table comparison as captured when the prompt was sent. Use xlsx_list_sheets for workbook contents.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "xlsx_preview_table_comparison".into(),
                description: ibis_doc_model::comparison_view::PREVIEW_DESCRIPTION.into(),
                parameters: json!({"type":"object","properties":ibis_doc_model::comparison_view::preview_properties(),
                    "required":["context_id"],"additionalProperties":false}),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "select_range".into(),
                description: "Move the active selection in the spreadsheet UI to an A1 range (and optionally switch sheet).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "sheet": { "type": "string", "description": "Optional sheet name (defaults to the active sheet)." },
                        "range": { "type": "string", "description": "A1-style cell or range, e.g. 'A1:C5'." }
                    },
                    "required": ["range"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "switch_sheet".into(),
                description: "Switch the active sheet in the workbook UI to the specified sheet name.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "sheet": { "type": "string", "description": "Exact name of the sheet to activate." }
                    },
                    "required": ["sheet"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "insert_rows_or_cols".into(),
                description: "Insert rows or columns at a 1-based row number or column letter (e.g. row '3' or column 'B').".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "sheet": { "type": "string", "description": "Optional sheet name (defaults to the active sheet)." },
                        "axis": { "type": "string", "enum": ["row", "col"] },
                        "at": { "type": "integer", "minimum": 1, "description": "1-based row or column index where insertion begins." },
                        "count": { "type": "integer", "minimum": 1, "maximum": 1000, "default": 1 }
                    },
                    "required": ["axis", "at"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "delete_rows_or_cols".into(),
                description: "Delete rows or columns starting at a 1-based row or column index.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "sheet": { "type": "string", "description": "Optional sheet name (defaults to the active sheet)." },
                        "axis": { "type": "string", "enum": ["row", "col"] },
                        "at": { "type": "integer", "minimum": 1, "description": "1-based row or column index where deletion begins." },
                        "count": { "type": "integer", "minimum": 1, "maximum": 1000, "default": 1 }
                    },
                    "required": ["axis", "at"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "merge_cells".into(),
                description: "Merge or unmerge a rectangular cell range.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "sheet": { "type": "string", "description": "Optional sheet name (defaults to the active sheet)." },
                        "range": { "type": "string", "description": "A1-style range, e.g. 'A1:D1'." },
                        "merge": { "type": "boolean", "default": true, "description": "true to merge, false to unmerge." },
                        "center": { "type": "boolean", "default": false, "description": "When merging, also center-align horizontally." }
                    },
                    "required": ["range"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "audit_formulas".into(),
                description: "Scan all sheets (or a specific sheet) for formula or value errors (#REF!, #DIV/0!, #VALUE!, #NAME?, #N/A, etc.).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "sheet": { "type": "string", "description": "Optional sheet name (omit to scan all sheets)." }
                    },
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "set_axis_size".into(),
                description: "Set row height or column width in points for a 1-based range of rows or columns.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "sheet": { "type": "string" },
                        "axis": { "type": "string", "enum": ["row", "col"] },
                        "from": { "type": "integer", "minimum": 1, "description": "1-based start row or column index." },
                        "to": { "type": "integer", "minimum": 1, "description": "1-based end row or column index (defaults to 'from')." },
                        "size_pt": { "type": "number", "minimum": 4, "maximum": 1000, "description": "Size in points (e.g. 24 for row height, 90 for column width)." }
                    },
                    "required": ["axis", "from", "size_pt"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "set_cell_comment".into(),
                description: "Add, update, or clear a note/comment on a cell.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "sheet": { "type": "string" },
                        "cell": { "type": "string", "description": "A1 cell reference, e.g. 'B2'." },
                        "text": { "type": ["string", "null"], "description": "Comment text, or null/empty to remove." }
                    },
                    "required": ["cell", "text"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "inspect_vc_bindings".into(),
                description: "Inspect SD-JWT Verifiable Credential bindings (claim.*, sd.*, disclose.*) on a worksheet.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "sheet": { "type": "string" }
                    },
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "apply_vc_template".into(),
                description: "Populate a worksheet with a built-in SD-JWT VC template ('pid' for EUDI PID / JPKI, 'mdl' for ISO 18013-5 mDL, 'employee' for 社員証, 'enrollment' for 在学証明書, or 'completion' for 修了証明書).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "sheet": { "type": "string" },
                        "template": { "type": "string", "enum": ["pid", "mdl", "employee", "enrollment", "completion"] }
                    },
                    "required": ["template"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "infer_vc_schema".into(),
                description: "Infer a portable SD-JWT VC schema JSON from the current worksheet layout, optionally applying bindings to the sheet.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "sheet": { "type": "string" },
                        "vct": { "type": "string", "description": "Optional Verifiable Credential Type URI." },
                        "apply": { "type": "boolean", "description": "If true, scaffold/apply the inferred bindings to the sheet." }
                    },
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "bind_vc_claim".into(),
                description: "Bind a cell or range on a worksheet as an SD-JWT VC claim (selective sd.<path> with disclose checkbox, or mandatory claim.<path>).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "sheet": { "type": "string" },
                        "range": { "type": "string", "description": "A1 cell or range, e.g. 'B2' or 'B10:C12'." },
                        "claim_path": { "type": "string", "description": "Claim path, e.g. 'family_name', 'address.locality', or 'vct'." },
                        "selective": { "type": "boolean", "description": "Default true (sd.<path> with disclose toggle); false for always-disclosed claim.<path>." }
                    },
                    "required": ["range", "claim_path"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "issue_vc_preview".into(),
                description: "Issue an SD-JWT or ISO/IEC 18013-5 mDOC Verifiable Credential preview from the worksheet bindings using the configured issuer key. Optionally override which selective claims are disclosed.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "sheet": { "type": "string" },
                        "format": { "type": "string", "enum": ["sd-jwt", "mdoc"], "description": "Output credential format (default 'sd-jwt')." },
                        "disclose_paths": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional list of selective claim paths (e.g. ['family_name', 'birthdate']) to disclose in the presentation; omit to use the sheet's disclose.* toggles."
                        },
                        "vct": { "type": "string", "description": "Optional fallback Verifiable Credential Type URI (or docType for mDOC)." },
                        "iss": { "type": "string", "description": "Optional fallback issuer URI (SD-JWT)." },
                        "name_space": { "type": "string", "description": "Optional mDOC namespace (default 'org.iso.18013.5.1')." }
                    },
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "parse_vc_token".into(),
                description: "Parse and inspect an SD-JWT or ISO 18013-5 mdoc token string, optionally importing its claims onto the current worksheet.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "sheet": { "type": "string" },
                        "token": { "type": "string", "description": "Compact SD-JWT (~ separated) or hex/base64url mdoc string." },
                        "issuer_jwk_json": { "type": "string", "description": "Optional issuer public JWK JSON for ES256 signature verification." },
                        "import_to_sheet": { "type": "boolean", "description": "If true, populate the target worksheet with the parsed claims and bindings." }
                    },
                    "required": ["token"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "prepare_oid4vp_presentation".into(),
                description: "Parse an OID4VP Authorization Request (openid4vp:// URL or JSON with dcql_query / presentation_definition), match requested claims against the worksheet, and generate a Key Binding JWT vp_token (sd-jwt) or ISO 18013-5 DeviceResponse (mdoc) preview.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "sheet": { "type": "string" },
                        "request": { "type": "string", "description": "OID4VP URL (openid4vp://?...) or Authorization Request JSON." },
                        "format": { "type": "string", "enum": ["sd-jwt", "mdoc"], "description": "Optional presentation format override. Auto-detects 'mso_mdoc' from request if omitted." },
                        "name_space": { "type": "string", "description": "Optional ISO 18013-5 namespace when format is 'mdoc'." },
                        "apply_to_sheet": { "type": "boolean", "description": "If true, update the worksheet's disclose.* checkboxes to match the requested claims." }
                    },
                    "required": ["request"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "get_vc_public_keys".into(),
                description: "Inspect the active VC issuer and holder ES256 public JWKs (never exposes private key material) so Verifiers can verify issued SD-JWTs, mDOCs, or KB-JWTs.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "which": { "type": "string", "enum": ["all", "issuer", "holder"], "description": "Which public key(s) to return (default 'all')." }
                    },
                    "additionalProperties": false
                }),
            },
        },
    ];
    tools.extend(ibis_doc_service::document_tools(ibis_formats::Kind::Workbook)
        .map(|tool| editor_tool_definition(tool, true)));
    tools.push(a11y_lint_tool_definition());
    tools.extend(delivery_tool_definitions());
    tools
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub(crate) fn sqlite_tool_definitions() -> impl Iterator<Item = ToolDefinition> {
    ibis_doc_service::sqlite_tools().iter().map(|descriptor| {
        let mut definition = editor_tool_definition(descriptor, false);
        let parameters = &mut definition.function.parameters;
        parameters["properties"].as_object_mut().unwrap().remove("path");
        parameters["required"].as_array_mut().unwrap().retain(|name| name != "path");
        if let Some(bindings) = parameters.pointer_mut("/properties/bindings") {
            bindings["description"] = json!("Map saved source file names to selected file numbers as strings.");
        }
        if parameters["properties"].as_object_mut().unwrap().remove("snapshot_id").is_some() {
            parameters["required"].as_array_mut().unwrap().push(json!("bindings"));
        }
        if let Some(source) = parameters.pointer_mut("/properties/sources/items") {
            source["description"] = json!("Selected file number as a string, in saved source order.");
        }
        if let Some(source) = parameters.pointer_mut("/properties/datasets/items/properties/source") {
            source["description"] = json!("Selected file number as a string, for example \"1\".");
        }
        definition
    })
}

fn editor_tool_definition(descriptor: &ibis_doc_service::Tool, active_sheet: bool) -> ToolDefinition {
    let mut parameters = (descriptor.schema)();
    let was_required = |params: &Value, key: &str| {
        params["required"]
            .as_array()
            .is_some_and(|req| req.iter().any(|item| item.as_str() == Some(key)))
    };
    let req_sheet = was_required(&parameters, "sheet");
    let req_dest = was_required(&parameters, "destination_sheet");
    if let Some(properties) = parameters["properties"].as_object_mut() {
        properties.remove("document_id");
        if active_sheet {
            for (key, is_req) in [("sheet", req_sheet), ("destination_sheet", req_dest)] {
                if is_req
                    && let Some(sheet) = properties.get_mut(key)
                {
                    let description = sheet["description"].as_str().unwrap_or("Worksheet name.");
                    sheet["description"] = json!(format!("{description} Omit to use the active sheet."));
                }
            }
        }
    }
    if let Some(required) = parameters["required"].as_array_mut() {
        required.retain(|name| {
            name != "document_id"
                && (!active_sheet || !matches!(name.as_str(), Some("sheet" | "destination_sheet")))
        });
    }
    ToolDefinition {
        kind: "function",
        function: ToolFunctionDef {
            name: descriptor.name.into(),
            description: descriptor.description.into(),
            parameters,
        },
    }
}

#[derive(Deserialize)]
struct OptionalSheetArg {
    sheet: Option<String>,
}

#[derive(Deserialize)]
struct SwitchSheetArg {
    sheet: String,
}

#[derive(Deserialize)]
struct AxisOpArgs {
    axis: String,
    at: u32,
    #[serde(default = "default_one")]
    count: u32,
}

fn default_one() -> u32 {
    1
}

#[derive(Deserialize)]
struct MergeCellsArgs {
    range: String,
    #[serde(default = "default_true")]
    merge: bool,
    #[serde(default)]
    center: bool,
}

#[derive(Deserialize)]
pub struct RangeArg {
    pub range: String,
}

fn default_true() -> bool {
    true
}

pub fn parse_range_arg(arguments_json: &str) -> Result<CellRange, String> {
    let arg: RangeArg =
        serde_json::from_str(arguments_json).map_err(|e| format!("invalid arguments: {e}"))?;
    parse_cell_range(&arg.range).ok_or_else(|| format!("invalid range '{}'", arg.range))
}

pub fn parse_sheet_arg(arguments_json: &str) -> Result<Option<String>, String> {
    if arguments_json.trim().is_empty() {
        return Ok(None);
    }
    let arg: OptionalSheetArg =
        serde_json::from_str(arguments_json).map_err(|e| format!("invalid arguments: {e}"))?;
    Ok(arg.sheet.and_then(|s| {
        let t = s.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        }
    }))
}

pub fn parse_switch_sheet_arg(arguments_json: &str) -> Result<String, String> {
    let arg: SwitchSheetArg =
        serde_json::from_str(arguments_json).map_err(|e| format!("invalid arguments: {e}"))?;
    let name = arg.sheet.trim().to_string();
    if name.is_empty() {
        return Err("sheet name must not be empty".to_string());
    }
    Ok(name)
}

fn parse_axis_args(arguments_json: &str) -> Result<(Axis, u32, u32), String> {
    let args: AxisOpArgs =
        serde_json::from_str(arguments_json).map_err(|e| format!("invalid arguments: {e}"))?;
    let axis = match args.axis.trim().to_ascii_lowercase().as_str() {
        "row" | "rows" => Axis::Rows,
        "col" | "cols" | "column" | "columns" => Axis::Columns,
        other => return Err(format!("invalid axis '{other}' (expected 'row' or 'col')")),
    };
    if args.at == 0 {
        return Err("at must be >= 1 (1-based index)".to_string());
    }
    Ok((axis, args.at - 1, args.count))
}

pub fn parse_insert_axis_command(slide: SlideId, arguments_json: &str) -> Result<Command, String> {
    let (axis, at, count) = parse_axis_args(arguments_json)?;
    build_insert_axis_command(slide, axis, at, count)
}

pub fn parse_delete_axis_command(slide: SlideId, arguments_json: &str) -> Result<Command, String> {
    let (axis, at, count) = parse_axis_args(arguments_json)?;
    build_delete_axis_command(slide, axis, at, count)
}

pub fn parse_merge_cells_command(slide: SlideId, arguments_json: &str) -> Result<Command, String> {
    let args: MergeCellsArgs =
        serde_json::from_str(arguments_json).map_err(|e| format!("invalid arguments: {e}"))?;
    let range =
        parse_cell_range(&args.range).ok_or_else(|| format!("invalid range '{}'", args.range))?;
    Ok(build_merge_command(slide, range, args.merge, args.center))
}

/// Tool definitions exposed to the OpenAI-compatible API for presentations (PPTX).
/// Source representations the document or presentation editor can edit.
#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EditableSourceKind {
    Markdown,
    Mermaid,
}

#[derive(Clone)]
pub struct EditableSource {
    pub target: String,
    pub text: String,
    pub edinet_facts: Result<Option<std::sync::Arc<[u8]>>, String>,
}

#[cfg(not(target_family = "wasm"))]
pub fn editable_edinet_facts(
    path: Option<&std::path::Path>,
    markdown: &str,
) -> Result<Option<std::sync::Arc<[u8]>>, String> {
    use std::io::Read as _;

    let explicitly_marked = ibis_formats::xbrl::edinet::is_statement_markdown(markdown, false);
    let allow_legacy = path.and_then(std::path::Path::file_name).is_some_and(|name| name == "source.md");
    if !explicitly_marked && !ibis_formats::xbrl::edinet::is_statement_markdown(markdown, allow_legacy) {
        return Ok(None);
    }
    let path = path.ok_or("save the EDINET Markdown source alongside its facts.json first")?;

    const LIMIT: u64 = 16 * 1024 * 1024;
    let path = path.with_file_name("facts.json");
    let metadata = match path.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error) if !explicitly_marked && error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("EDINET facts.json: {error}")),
    };
    if !metadata.is_file() || metadata.len() > LIMIT {
        return Err("EDINET facts.json must be a regular file of at most 16 MiB".into());
    }
    let mut facts = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut facts))
        .map_err(|error| format!("EDINET facts.json: {error}"))?;
    if facts.len() as u64 > LIMIT {
        return Err("EDINET facts.json exceeds 16 MiB".into());
    }
    Ok(Some(facts.into()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadEditableSource {
    pub kind: EditableSourceKind,
    pub start_line: Option<usize>,
    pub line_count: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReplaceSourceText {
    pub kind: EditableSourceKind,
    pub target: String,
    pub expected: String,
    pub replacement: String,
}

pub(crate) fn source_tool_definitions(markdown: bool) -> Vec<ToolDefinition> {
    let kinds = if markdown { vec!["markdown", "mermaid"] } else { vec!["mermaid"] };
    vec![
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "read_editable_source".into(),
                description: "Read an active Markdown document or the source of the selected Mermaid image. Returns a target token for a subsequent edit and chart concept choices for EDINET report sources.".into(),
                parameters: json!({
                    "type": "object", "required": ["kind"], "additionalProperties": false,
                    "properties": {
                        "kind": { "type": "string", "enum": kinds },
                        "start_line": { "type": "integer", "minimum": 1, "description": "First line, defaults to 1." },
                        "line_count": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Maximum lines, defaults to 100." }
                    }
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "replace_source_text".into(),
                description: "Replace one unique, exact fragment of editable source. First read it with read_editable_source and pass its target token. This stages an edit for review.".into(),
                parameters: json!({
                    "type": "object", "required": ["kind", "target", "expected", "replacement"], "additionalProperties": false,
                    "properties": {
                        "kind": { "type": "string", "enum": kinds },
                        "target": { "type": "string", "description": "Target token from read_editable_source." },
                        "expected": { "type": "string", "description": "Nonempty literal source fragment to replace, including original whitespace." },
                        "replacement": { "type": "string", "description": "Replacement source text. Empty removes the fragment." }
                    }
                }),
            },
        },
    ]
}

pub(crate) fn replace_unique_source(text: &str, expected: &str, replacement: &str) -> Result<String, &'static str> {
    if expected.is_empty() || expected.len() > 32_768 || replacement.len() > 65_536 {
        return Err("expected must be nonempty; the source fragment or replacement exceeds its size limit");
    }
    let start = text.find(expected).ok_or("expected source was not found; read the current source again")?;
    let next = start + expected.chars().next().unwrap().len_utf8();
    if text[next..].contains(expected) {
        return Err("expected source occurs more than once; include more surrounding text");
    }
    let mut result = text.to_owned();
    result.replace_range(start..start + expected.len(), replacement);
    Ok(result)
}

pub fn pptx_tool_definitions() -> Vec<ToolDefinition> {
    let mut tools = vec![
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "select_slide".into(),
                description: "Switch the active slide in the presentation UI.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "slide_index": { "type": "integer", "minimum": 1, "description": "1-based slide number." }
                    },
                    "required": ["slide_index"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "duplicate_slide".into(),
                description: "Duplicate a slide and insert the copy right after it.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "slide_index": { "type": "integer", "minimum": 1, "description": "1-based slide number (defaults to active slide)." }
                    },
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "insert_text_box".into(),
                description: "Insert a new text box shape on a slide using percentage coordinates (0-100).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "slide_index": { "type": "integer", "minimum": 1, "description": "1-based slide number (defaults to active slide)." },
                        "text": { "type": "string", "description": "Text content for the box." },
                        "x_pct": { "type": "number", "default": 10.0 },
                        "y_pct": { "type": "number", "default": 20.0 },
                        "w_pct": { "type": "number", "default": 80.0 },
                        "h_pct": { "type": "number", "default": 20.0 },
                        "font_size": { "type": "number", "description": "Optional font size in points (e.g. 20)." },
                        "bold": { "type": "boolean" }
                    },
                    "required": ["text"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "set_shape_fill".into(),
                description: "Set the fill color of a shape, or clear the fill with null.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "slide_index": { "type": "integer", "minimum": 1 },
                        "shape_id": { "type": "integer" },
                        "fill_color": { "type": ["string", "null"] }
                    },
                    "required": ["shape_id", "fill_color"],
                    "additionalProperties": false
                }),
            },
        },
    ];
    tools.extend(ibis_doc_service::document_tools(ibis_formats::Kind::Presentation)
        .map(|tool| editor_tool_definition(tool, false)));
    tools.extend(source_tool_definitions(false));
    tools.push(a11y_lint_tool_definition());
    tools
}

pub(crate) fn spec_diagnose_tool_definition() -> ToolDefinition {
    ToolDefinition {
        kind: "function",
        function: ToolFunctionDef {
            name: "spec_diagnose".into(),
            description: "Run Markdown software specification and international standards (RFC 2119 / ISO / IETF / ITU-T) diagnostics on the active document or provided Markdown text.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "markdown": { "type": "string", "description": "Optional Markdown text to diagnose. Omit to diagnose the active document." },
                    "mode": { "type": "string", "enum": ["all", "spec", "standards"], "description": "Diagnostic suite to run (default 'all')." }
                },
                "additionalProperties": false
            }),
        },
    }
}

pub(crate) fn a11y_lint_tool_definition() -> ToolDefinition {
    ToolDefinition {
        kind: "function",
        function: ToolFunctionDef {
            name: "a11y_lint_document".into(),
            description: "Run WCAG 2.1 AA / DS-671-2 accessibility and design-system lint checks (contrast, heading hierarchy, alt text, CUD chart palette) on the active document, workbook, presentation, or provided Markdown text.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "markdown": { "type": "string", "description": "Optional Markdown text to lint. Omit to lint the active document." },
                    "design_system": { "type": "string", "description": "Design system profile name (default 'dads')." }
                },
                "additionalProperties": false
            }),
        },
    }
}

pub(crate) fn delivery_tool_definitions() -> Vec<ToolDefinition> {
    ibis_doc_service::catalog()
        .iter()
        .filter(|tool| matches!(tool.name, "delivery_validate_school_record" | "delivery_build_thread_card"))
        .map(|tool| editor_tool_definition(tool, false))
        .collect()
}

/// Tool definitions exposed to the OpenAI-compatible API for word-processing documents (DOCX).
pub fn docx_tool_definitions() -> Vec<ToolDefinition> {
    let mut tools = vec![
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "export_active_lawtext".into(),
                description: "Export the currently open document as Lawtext plain text and return its law title, law number, and article count.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "generate_lawtext_5set".into(),
                description: "Generate five Japanese legislative Markdown drafts (要綱, 法律案, 理由, 新旧対照表, 参照条文) with AmendmentIr, reverse-application verification, lint findings, and optional AI drafting prompts from old and new Lawtext or e-Gov XML. If new_lawtext is omitted, the active document is used as the new version.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "old_lawtext": { "type": "string", "description": "Current (現行) statute in Lawtext or e-Gov XML format. Optional if already loaded as the baseline by fetch_egov_law." },
                        "new_lawtext": { "type": "string", "description": "Optional amended (改正後) statute in Lawtext or e-Gov XML. Defaults to the active document." },
                        "policy_memo": { "type": "string", "description": "Optional policy background memo for drafting 要綱 and 理由." },
                        "reference_laws": { "type": "array", "items": { "type": "string" }, "description": "Optional external law snapshots in Lawtext or e-Gov XML for 参照条文." },
                        "old_on_left": { "type": "boolean", "description": "Put 現行 on the left column of 新旧対照表 (default false: 改正後 | 現行)." }
                    },
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "verify_lawtext_aratame".into(),
                description: "Verify a 改め文 (amendment text) by applying it to old_lawtext (or the loaded baseline) and comparing the simulated result against expected_new_lawtext (defaults to the active document).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "old_lawtext": { "type": "string", "description": "Current (現行) statute in Lawtext or e-Gov XML. Optional if already loaded as the baseline by fetch_egov_law." },
                        "aratame_text": { "type": "string", "description": "Amendment text (改め文) to verify." },
                        "expected_new_lawtext": { "type": "string", "description": "Optional expected amended statute in Lawtext or e-Gov XML. Defaults to the active document." }
                    },
                    "required": ["aratame_text"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "lint_lawtext".into(),
                description: "Run static legislative drafting lint checks (dangling internal references, renumbered/deleted ripple references, conjunction hierarchy 及び/並びに・又は/若しくは, duplicate abbreviations, and article numbering) on the active document or provided Lawtext/XML.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "new_lawtext": { "type": "string", "description": "Optional Lawtext or e-Gov XML to lint. Defaults to the active document." },
                        "old_lawtext": { "type": "string", "description": "Optional baseline (現行) Lawtext or e-Gov XML to enable ripple-effect checks across deleted/renumbered articles." }
                    },
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "search_egov_law".into(),
                description: "Search public Japanese statutes by keyword at an explicit reference date. Read-only. Returns a page of match excerpts, source URLs, and revision IDs. Search hits are candidates, not an exhaustive list of affected provisions.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "keyword": { "type": "string", "description": "Public legal terms or an e-Gov keyword expression. Do not include private draft text." },
                        "as_of": { "type": "string", "description": "Reference date (YYYY-MM-DD)." },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 20 },
                        "offset": { "type": "integer", "minimum": 0, "maximum": 2147483647, "description": "Use the next_offset from the preceding page." }
                    },
                    "required": ["keyword", "as_of"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "fetch_egov_law".into(),
                description: "Fetch an official Japanese statute XML from e-Gov 法令 API v2 by title, law number, law ID, or exact revision ID, convert it to Lawtext, and optionally set it as the baseline (現行法令) for 5-set generation.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "law_title": { "type": "string", "description": "Statute title (e.g. '行政手続法')." },
                        "law_num": { "type": "string", "description": "Optional statute number (e.g. '平成五年法律第八十八号')." },
                        "law_id": { "type": "string", "description": "Optional e-Gov law_id." },
                        "law_revision_id": { "type": "string", "description": "Exact e-Gov revision ID, for example from search_egov_law. Takes precedence over other selectors." },
                        "set_as_baseline": { "type": "boolean", "description": "Store as the baseline (現行法令) for subsequent generate_lawtext_5set / lint_lawtext calls (default true)." }
                    },
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "egov_inspect_form".into(),
                description: "Extract a dynamic form schema (editable XPaths, inferred field types, VC claim bindings, repeatable groups, and optional XSD/procedure profile constraints) and Markdown summary from an e-Gov skeleton XML.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "xml": { "type": "string", "description": "UTF-8 e-Gov skeleton XML content." },
                        "xsd": { "type": "string", "description": "Optional W3C XML Schema (.xsd) content to overlay enumerations and constraints." },
                        "proc_id": { "type": "string", "description": "Optional e-Gov procedure ID (手続ID) to apply built-in procedure profile constraints." }
                    },
                    "required": ["xml"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "egov_fill_form".into(),
                description: "Fill an e-Gov skeleton XML using canonical VC/prefill claims and/or XPath-keyed values, expanding repeatable rows, validating against optional XSD/procedure profile constraints, and returning filled XML + Markdown summary.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "xml": { "type": "string", "description": "UTF-8 e-Gov skeleton XML content." },
                        "xsd": { "type": "string", "description": "Optional W3C XML Schema (.xsd) content for validation." },
                        "proc_id": { "type": "string", "description": "Optional e-Gov procedure ID (手続ID) to apply built-in procedure profile constraints." },
                        "vc_claims": {
                            "type": "object",
                            "description": "Optional canonical VC/prefill claims (e.g. family_name, given_name, birth_date, my_number).",
                            "additionalProperties": { "type": "string" }
                        },
                        "values": {
                            "type": "object",
                            "description": "Optional XPath -> value map (overrides vc_claims).",
                            "additionalProperties": { "type": "string" }
                        }
                    },
                    "required": ["xml"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "etax_inspect_deduction".into(),
                description: "Parse NTA e-Tax certificates (TEG800 life insurance, TEG810 earthquake insurance, TEG700 donation, withholding slip GENSEN, medical notice IRYO) and return aggregated totals including medical deduction threshold.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "xml_docs": {
                            "type": "array",
                            "description": "List of UTF-8 deduction, withholding slip, or medical notice XML strings.",
                            "items": { "type": "string" }
                        }
                    },
                    "required": ["xml_docs"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "etax_build_xtx".into(),
                description: "Assemble and validate an NTA e-Tax .xtx or eLTAX XML <DATA> envelope from domain, VC claims or header, typed form drafts (KOA110/KOA210/KOA220/SHZ010/HOZ600/R0100/C2000), auto-aggregated certificates, or raw form XML fragments.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "domain": { "type": "string", "description": "'shotoku' (default), 'hojin', 'shohi', 'shinsei', 'kyotsu', or 'eltax'." },
                        "vc_claims": {
                            "type": "object",
                            "description": "Optional canonical VC claims to populate <IT> taxpayer header.",
                            "additionalProperties": { "type": "string" }
                        },
                        "header": { "type": "object", "description": "Optional EtaxHeader JSON (overrides vc_claims)." },
                        "auto_koa110_year": { "type": "integer", "description": "Optional tax year to auto-build KOA110 from certificate_xmls." },
                        "certificate_xmls": {
                            "type": "array",
                            "description": "Optional withholding/deduction/medical XML strings for auto_koa110_year.",
                            "items": { "type": "string" }
                        },
                        "drafts": {
                            "type": "array",
                            "description": "Optional typed form drafts (EtaxFormDraft JSON objects).",
                            "items": { "type": "object" }
                        },
                        "forms": {
                            "type": "array",
                            "description": "Optional raw form XML fragments to embed in <CONTENTS>.",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "form_id": { "type": "string" },
                                    "xml": { "type": "string" }
                                },
                                "required": ["form_id", "xml"],
                                "additionalProperties": false
                            }
                        }
                    },
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "jpo_build_patent".into(),
                description: "Convert a Markdown patent specification into JPO ST.96 XML and Internet Shutsugan HTML with filing validation.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "description": "Invention title (発明の名称)." },
                        "applicant_name": { "type": "string", "description": "Applicant name (出願人氏名/名称)." },
                        "markdown": { "type": "string", "description": "Markdown specification with headings (# 技術分野, # 実施形態, # 特許請求の範囲, # 要約)." }
                    },
                    "required": ["title", "applicant_name", "markdown"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "cals_build_delivery".into(),
                description: "Generate MLIT/municipal CALS/EC electronic delivery XMLs (INDEX_C.XML, DRAWING.XML, PHOTO.XML) and run filename/format preflight.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "meta": { "type": "object", "description": "CalsProjectMeta JSON." },
                        "drawings": { "type": "array", "items": { "type": "object" } },
                        "photos": { "type": "array", "items": { "type": "object" } },
                        "reports": { "type": "array", "items": { "type": "object" } }
                    },
                    "required": ["meta"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "pmda_build_filing".into(),
                description: "Generate MHLW FD Application XML and/or PMDA eCTD index.xml + jp-regional.xml with PDF preflight validation.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "fd": { "type": "object", "description": "Optional FdApplicationDraft JSON." },
                        "ectd": { "type": "object", "description": "Optional EctdSequencePackage JSON." }
                    },
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "moj_build_registration".into(),
                description: "Generate MOJ online registration XML (commercial or real estate) and preflight attachment PDFs.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "draft": { "type": "object", "description": "MojRegistrationDraft JSON." }
                    },
                    "required": ["draft"],
                    "additionalProperties": false
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "open_markdown_document".into(),
                description: "Open a generated Markdown document (such as 新旧対照表, 改め文, 参照条文, 法律案要綱, or 理由) in ibisOffice as a DOCX document. Opens in a new tab by default; only use target='window' when the user explicitly requests a new window.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "description": "Document tab/window file title (e.g. '新旧対照表.md')." },
                        "markdown": { "type": "string", "description": "Full Markdown content to open as a DOCX document." },
                        "target": {
                            "type": "string",
                            "enum": ["tab", "window"],
                            "default": "tab",
                            "description": "Where to open the document: 'tab' (default, opens a new tab in the current workspace window) or 'window' (opens a new window only when explicitly requested by the user)."
                        }
                    },
                    "required": ["title", "markdown"],
                    "additionalProperties": false
                }),
            },
        },
    ];
    tools.extend(ibis_doc_service::document_tools(ibis_formats::Kind::Document)
        .map(|tool| editor_tool_definition(tool, false)));
    tools.extend(source_tool_definitions(true));
    tools.push(spec_diagnose_tool_definition());
    tools.push(a11y_lint_tool_definition());
    tools.extend(delivery_tool_definitions());
    tools
}

#[derive(Deserialize)]
pub struct LintLawtextArgs {
    pub new_lawtext: Option<String>,
    pub old_lawtext: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchEgovLawArgs {
    pub keyword: String,
    pub as_of: String,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

#[derive(Deserialize)]
pub struct FetchEgovLawArgs {
    pub law_title: Option<String>,
    pub law_num: Option<String>,
    pub law_id: Option<String>,
    pub law_revision_id: Option<String>,
    pub set_as_baseline: Option<bool>,
}

#[derive(Deserialize)]
pub struct EgovInspectFormArgs {
    pub xml: String,
    pub xsd: Option<String>,
    pub proc_id: Option<String>,
}

#[derive(Deserialize)]
pub struct EgovFillFormArgs {
    pub xml: String,
    pub xsd: Option<String>,
    pub proc_id: Option<String>,
    pub vc_claims: Option<std::collections::BTreeMap<String, String>>,
    pub values: Option<std::collections::BTreeMap<String, String>>,
}

#[derive(Deserialize)]
pub struct EtaxInspectDeductionArgs {
    pub xml_docs: Vec<String>,
}

#[derive(Deserialize)]
pub struct EtaxBuildFormEntry {
    pub form_id: String,
    pub xml: String,
}

#[derive(Deserialize)]
pub struct EtaxBuildXtxArgs {
    pub domain: Option<String>,
    pub vc_claims: Option<std::collections::BTreeMap<String, String>>,
    pub header: Option<sorane_etax::EtaxHeader>,
    #[serde(default)]
    pub forms: Vec<EtaxBuildFormEntry>,
    pub drafts: Option<Vec<sorane_etax::EtaxFormDraft>>,
    pub auto_koa110_year: Option<u16>,
    pub certificate_xmls: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub struct JpoBuildPatentArgs {
    pub title: String,
    pub applicant_name: String,
    pub markdown: String,
}

#[derive(Deserialize)]
pub struct CalsBuildDeliveryArgs {
    pub meta: sorane_egov_filing::CalsProjectMeta,
    #[serde(default)]
    pub drawings: Vec<sorane_egov_filing::CalsDrawingEntry>,
    #[serde(default)]
    pub photos: Vec<sorane_egov_filing::CalsPhotoEntry>,
    #[serde(default)]
    pub reports: Vec<sorane_egov_filing::CalsReportEntry>,
}

#[derive(Deserialize)]
pub struct PmdaBuildFilingArgs {
    pub fd: Option<sorane_egov_filing::FdApplicationDraft>,
    pub ectd: Option<sorane_egov_filing::EctdSequencePackage>,
}

#[derive(Deserialize)]
pub struct MojBuildRegistrationArgs {
    pub draft: sorane_egov_filing::MojRegistrationDraft,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OpenDocumentTarget {
    #[default]
    Tab,
    Window,
}

#[derive(Deserialize)]
pub struct OpenMarkdownDocumentArgs {
    pub title: String,
    pub markdown: String,
    #[serde(default)]
    pub target: OpenDocumentTarget,
}

#[derive(Deserialize)]
pub struct GenerateLawtext5SetArgs {
    pub old_lawtext: Option<String>,
    pub new_lawtext: Option<String>,
    pub policy_memo: Option<String>,
    pub old_on_left: Option<bool>,
    pub reference_laws: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub struct VerifyLawtextAratameArgs {
    pub old_lawtext: Option<String>,
    pub aratame_text: String,
    pub expected_new_lawtext: Option<String>,
}

#[derive(Deserialize)]
pub struct SlideIndexOptionalArg {
    pub slide_index: Option<usize>,
}

#[derive(Deserialize)]
pub struct SlideIndexRequiredArg {
    pub slide_index: usize,
}


#[derive(Deserialize)]
pub struct InsertTextBoxArgs {
    pub slide_index: Option<usize>,
    pub text: String,
    #[serde(default = "default_ten")]
    pub x_pct: f32,
    #[serde(default = "default_twenty_f32")]
    pub y_pct: f32,
    #[serde(default = "default_eighty")]
    pub w_pct: f32,
    #[serde(default = "default_twenty_f32")]
    pub h_pct: f32,
    pub font_size: Option<f32>,
    pub bold: Option<bool>,
}

fn default_ten() -> f32 {
    10.0
}
fn default_twenty_f32() -> f32 {
    20.0
}
fn default_eighty() -> f32 {
    80.0
}

#[derive(Deserialize)]
pub struct SetShapeFillArgs {
    pub slide_index: Option<usize>,
    pub shape_id: u64,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub fill_color: Option<String>,
}

#[derive(Deserialize)]
struct SetAxisSizeArgs {
    axis: String,
    from: u32,
    to: Option<u32>,
    size_pt: f32,
}

#[derive(Deserialize)]
struct SetCellCommentArgs {
    cell: String,
    text: Option<String>,
}

pub fn parse_set_axis_size_command(slide: SlideId, arguments_json: &str) -> Result<Command, String> {
    let args: SetAxisSizeArgs =
        serde_json::from_str(arguments_json).map_err(|e| format!("invalid arguments: {e}"))?;
    let axis = match args.axis.trim().to_ascii_lowercase().as_str() {
        "row" | "rows" => Axis::Rows,
        "col" | "cols" | "column" | "columns" => Axis::Columns,
        other => return Err(format!("invalid axis '{other}'")),
    };
    if args.from == 0 {
        return Err("from must be >= 1".to_string());
    }
    let to = args.to.unwrap_or(args.from);
    if to == 0 {
        return Err("to must be >= 1".to_string());
    }
    build_set_axis_size_command(slide, axis, args.from - 1, to - 1, args.size_pt)
}

pub fn parse_set_cell_comment_command(
    slide: SlideId,
    arguments_json: &str,
) -> Result<Command, String> {
    let args: SetCellCommentArgs =
        serde_json::from_str(arguments_json).map_err(|e| format!("invalid arguments: {e}"))?;
    build_set_comment_command(slide, &args.cell, args.text)
}

#[derive(Deserialize)]
pub struct ApplyVcTemplateArgs {
    pub template: String,
}

pub fn parse_vc_template_kind(raw: &str) -> Result<SdJwtTemplateKind, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "pid" => Ok(SdJwtTemplateKind::Pid),
        "mdl" | "iso18013" | "iso18013_mdl" => Ok(SdJwtTemplateKind::Iso18013Mdl),
        "employee" | "employee_id" => Ok(SdJwtTemplateKind::EmployeeId),
        "enrollment" | "enrollment_cert" => Ok(SdJwtTemplateKind::EnrollmentCert),
        "completion" | "completion_cert" => Ok(SdJwtTemplateKind::CompletionCert),
        other => Err(format!(
            "unknown VC template '{other}' (expected 'pid', 'mdl', 'employee', 'enrollment', or 'completion')"
        )),
    }
}

#[derive(Deserialize)]
pub struct InferVcSchemaArgs {
    pub vct: Option<String>,
    #[serde(default)]
    pub apply: bool,
}

#[derive(Deserialize)]
pub struct BindVcClaimArgs {
    pub range: String,
    pub claim_path: String,
    #[serde(default = "default_true")]
    pub selective: bool,
}

#[derive(Deserialize)]
pub struct IssueVcPreviewArgs {
    pub format: Option<String>,
    pub disclose_paths: Option<Vec<String>>,
    pub vct: Option<String>,
    pub iss: Option<String>,
    pub name_space: Option<String>,
}

#[derive(Deserialize)]
pub struct ParseVcTokenArgs {
    pub token: String,
    pub issuer_jwk_json: Option<String>,
    #[serde(default)]
    pub import_to_sheet: bool,
}

#[derive(Deserialize)]
pub struct PrepareOid4vpArgs {
    pub request: String,
    pub format: Option<String>,
    pub name_space: Option<String>,
    #[serde(default)]
    pub apply_to_sheet: bool,
}

#[derive(Deserialize)]
pub struct GetVcPublicKeysArgs {
    pub which: Option<String>,
}

fn resolve_vc_key(setting_key: &str) -> Result<(Es256KeyPair, &'static str), String> {
    if let Some(raw) = crate::settings::get(setting_key) {
        let trimmed = raw.trim();
        if !trimmed.is_empty()
            && let Some(kp) = Es256KeyPair::from_jwk_json(trimmed)
        {
            return Ok((kp, "settings"));
        }
    }
    Err(format!(
        "VC signing key '{setting_key}' is not configured. Configure a P-256 JWK in settings before issuing or presenting credentials."
    ))
}

pub fn resolve_vc_issuer_key() -> Result<(Es256KeyPair, &'static str), String> {
    resolve_vc_key("vc.issuer_jwk")
}

pub fn resolve_vc_holder_key() -> Result<(Es256KeyPair, &'static str), String> {
    resolve_vc_key("vc.holder_jwk")
}

pub(crate) fn claim_value_to_json(val: &ClaimValue) -> Value {
    match val {
        ClaimValue::Null => Value::Null,
        ClaimValue::Bool(b) => Value::Bool(*b),
        ClaimValue::Int(i) => json!(*i),
        ClaimValue::Float(f) => json!(*f),
        ClaimValue::String(s) => Value::String(s.clone()),
        ClaimValue::Array(items) => Value::Array(items.iter().map(claim_value_to_json).collect()),
        ClaimValue::Object(map) => {
            let mut obj = serde_json::Map::new();
            for (k, v) in map {
                obj.insert(k.clone(), claim_value_to_json(v));
            }
            Value::Object(obj)
        }
    }
}

pub fn vc_public_keys_json(which: &str) -> Result<Value, String> {
    let mode = which.trim().to_ascii_lowercase();
    let include_issuer = matches!(mode.as_str(), "" | "all" | "issuer");
    let include_holder = matches!(mode.as_str(), "" | "all" | "holder");
    if !include_issuer && !include_holder {
        return Err(format!(
            "unknown key selector '{which}' (expected 'all', 'issuer', or 'holder')"
        ));
    }

    let mut out = serde_json::Map::new();
    out.insert("ok".to_string(), json!(true));
    if include_issuer {
        let (kp, src) = resolve_vc_issuer_key()?;
        out.insert("issuer_source".to_string(), json!(src));
        out.insert("issuer_public_jwk".to_string(), claim_value_to_json(&kp.to_public_jwk()));
    }
    if include_holder {
        let (kp, src) = resolve_vc_holder_key()?;
        out.insert("holder_source".to_string(), json!(src));
        out.insert("holder_public_jwk".to_string(), claim_value_to_json(&kp.to_public_jwk()));
    }
    Ok(Value::Object(out))
}

#[derive(Debug, Deserialize)]
pub struct SearchVaultArgs {
    pub query: String,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct OpenDocumentArgs {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateNoteArgs {
    pub title: String,
    #[serde(default)]
    pub content: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct StartElectronicFilingArgs {
    #[serde(default)]
    pub query: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SearchSoraneHelpArgs {
    pub query: String,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct ReadSoraneHelpArgs {
    pub path: String,
}

pub fn is_launcher_tool(name: &str) -> bool {
    matches!(
        name,
        "list_vault_and_samples"
            | "search_vault"
            | "open_document"
            | "create_note"
            | "start_electronic_filing"
            | "search_sorane_help"
            | "read_sorane_help"
            | "list_sorane_skills"
    )
}

pub fn launcher_tool_definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "list_vault_and_samples".into(),
                description: "List available documents in the user's connected Vault (Google Drive / GitHub / local folder) and built-in soraneDocs sample documents (including Ichitaro .jtd on Web and built-in help/samples/*). In launcher replies, use a result's link field verbatim as a Markdown link destination.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {}
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "search_vault".into(),
                description: "Search the user's Vault filenames and hydrated text content for a keyword. In launcher replies, use a result's link field verbatim as a Markdown link destination.".into(),
                parameters: json!({
                    "type": "object",
                    "required": ["query"],
                    "properties": {
                        "query": { "type": "string", "description": "Keyword or phrase to search for." },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Maximum number of hits to return." }
                    }
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "open_document".into(),
                description: "Open a document listed in the sample catalog or Vault. Use url for a Web sample and path for built-in samples, help guides, or local files.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Relative path or filename in the Vault, or a built-in help/sample path like 'help/samples/mynumber-act-ch1.lawtext' or 'help/electronic-filing.md'." },
                        "url": { "type": "string", "description": "Same-origin URL from list_vault_and_samples (e.g. /samples/... or /api/google/drive/file?...)." },
                        "name": { "type": "string", "description": "Display filename when opening by URL or matching a sample by name." }
                    }
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "create_note".into(),
                description: "Create a new Markdown note in the Vault with an auto-generated filename and open it in the editor without prompting the user for a path.".into(),
                parameters: json!({
                    "type": "object",
                    "required": ["title"],
                    "properties": {
                        "title": { "type": "string", "description": "Document title (used to generate the filename and heading)." },
                        "content": { "type": "string", "description": "Optional Markdown body content." }
                    }
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "start_electronic_filing".into(),
                description: "Explain how to prepare and check a filing document in soraneDocs.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Optional procedure, form, or recipient description." }
                    }
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "search_sorane_help".into(),
                description: "Search built-in soraneDocs help guides, supported formats (including Ichitaro .jtd, Lawtext, electronic filing, MCP/ACP), samples, and built-in skills by keyword.".into(),
                parameters: json!({
                    "type": "object",
                    "required": ["query"],
                    "properties": {
                        "query": { "type": "string", "description": "Keyword(s) such as '一太郎', '電子申請', 'Marp', 'Lawtext', 'MCP', or 'VC'." },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 20, "description": "Maximum number of hits to return (default 8)." }
                    }
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "read_sorane_help".into(),
                description: "Read a built-in soraneDocs help guide (e.g. 'help/electronic-filing.md', 'help/office-and-lawtext.md', 'help/ai-assistant-and-mcp.md') or built-in Agent Skill (e.g. 'skill:japanese-documents', 'skill:electronic-filing').".into(),
                parameters: json!({
                    "type": "object",
                    "required": ["path"],
                    "properties": {
                        "path": { "type": "string", "description": "Guide path ('help/...') or built-in skill selector ('skill:<name>')." }
                    }
                }),
            },
        },
        ToolDefinition {
            kind: "function",
            function: ToolFunctionDef {
                name: "list_sorane_skills".into(),
                description: "List available built-in and workspace Agent Skills in soraneDocs with their descriptions.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {}
                }),
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_doc_model::sheet_command::SheetCommand;

    #[test]
    fn source_patch_is_literal_and_requires_a_unique_match() {
        assert_eq!(replace_unique_source("前置き
A --> B
", "A --> B", "A --> C").unwrap(), "前置き
A --> C
");
        assert!(replace_unique_source("aaaa", "aaa", "x").is_err());
        assert!(replace_unique_source("本文", "", "x").is_err());
        assert!(replace_unique_source("本文", "なし", "x").is_err());
    }

    #[test]
    fn launcher_tools_cover_vault_open_create_and_filing() {
        let defs = launcher_tool_definitions();
        assert_eq!(defs.len(), 8);
        for def in &defs {
            assert!(is_launcher_tool(&def.function.name));
        }
        assert!(!is_launcher_tool("unknown_tool"));
    }

    #[test]
    fn assistant_document_tool_schemas_come_from_the_shared_catalog() {
        use ibis_formats::Kind;
        for (kind, tools) in [
            (Kind::Workbook, spreadsheet_tool_definitions()),
            (Kind::Document, docx_tool_definitions()),
            (Kind::Presentation, pptx_tool_definitions()),
        ] {
            for shared in ibis_doc_service::document_tools(kind) {
                let entries: Vec<_> = tools.iter().filter(|tool| tool.function.name == shared.name).collect();
                assert_eq!(entries.len(), 1, "{}", shared.name);
                let mut canonical = (shared.schema)();
                let schema = &entries[0].function.parameters;
                assert!(schema["properties"].get("document_id").is_none());
                canonical["properties"].as_object_mut().unwrap().remove("document_id");
                let canonical_req = canonical["required"].as_array().cloned().unwrap_or_default();
                if kind == Kind::Workbook {
                    for key in ["sheet", "destination_sheet"] {
                        if canonical_req.contains(&json!(key))
                            && let Some(sheet) = canonical["properties"].as_object_mut().unwrap().get_mut(key)
                        {
                            *sheet = schema["properties"][key].clone();
                            assert!(!schema["required"].as_array().unwrap().contains(&json!(key)));
                        }
                    }
                }
                assert_eq!(schema["properties"], canonical["properties"], "{}", shared.name);
            }
            assert!(tools.iter().all(|tool| !tool.function.name.starts_with("app_")));
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    #[test]
    fn assistant_sqlite_schemas_use_the_user_selected_file() {
        let definitions: Vec<_> = sqlite_tool_definitions().collect();
        assert_eq!(definitions.len(), ibis_doc_service::sqlite_tools().len());
        for (definition, shared) in definitions.iter().zip(ibis_doc_service::sqlite_tools()) {
            assert_eq!(definition.function.name, shared.name);
            let mut expected = (shared.schema)();
            expected["properties"].as_object_mut().unwrap().remove("path");
            expected["properties"].as_object_mut().unwrap().remove("document_id");
            expected["required"].as_array_mut().unwrap().retain(|name| name != "path" && name != "document_id");
            if let Some(bindings) = expected.pointer_mut("/properties/bindings") {
                bindings["description"] = json!("Map saved source file names to selected file numbers as strings.");
            }
            if expected["properties"].as_object_mut().unwrap().remove("snapshot_id").is_some() {
                expected["required"].as_array_mut().unwrap().push(json!("bindings"));
            }
            if let Some(source) = expected.pointer_mut("/properties/sources/items") {
                source["description"] = json!("Selected file number as a string, in saved source order.");
            }
            if let Some(source) = expected.pointer_mut("/properties/datasets/items/properties/source") {
                source["description"] = json!("Selected file number as a string, for example \"1\".");
            }
            assert_eq!(definition.function.parameters, expected);
        }
    }

    #[test]
    fn parses_set_axis_size_json() {
        let cmd = parse_set_axis_size_command(
            SlideId(1),
            r#"{"axis":"column","from":1,"to":3,"size_pt":120.0}"#,
        )
        .unwrap();
        assert!(matches!(cmd, Command::Sheet(SheetCommand::SetSize { .. })));
        assert!(parse_set_axis_size_command(
            SlideId(1),
            r#"{"axis":"row","from":0,"to":1,"size_pt":24.0}"#
        )
        .is_err());
    }

    #[test]
    fn parses_set_cell_comment_json() {
        let set_cmd = parse_set_cell_comment_command(
            SlideId(1),
            r#"{"cell":"B2","text":"Check formula"}"#,
        )
        .unwrap();
        assert!(matches!(
            set_cmd,
            Command::Sheet(SheetCommand::SetComment { .. })
        ));

        let clear_cmd = parse_set_cell_comment_command(SlideId(1), r#"{"cell":"B2"}"#).unwrap();
        assert!(matches!(
            clear_cmd,
            Command::Sheet(SheetCommand::SetComment { comment: None, .. })
        ));
    }

    #[test]
    fn parses_pptx_and_xlsx_tool_arg_structs() {
        let box_args: InsertTextBoxArgs = serde_json::from_str(
            r#"{"text":"Hello","x_pct":10.0,"y_pct":20.0,"w_pct":80.0,"h_pct":15.0,"font_size":20.0,"bold":true}"#,
        )
        .unwrap();
        assert_eq!(box_args.text, "Hello");
        assert_eq!(box_args.bold, Some(true));

        let fill: SetShapeFillArgs = serde_json::from_str(r##"{"shape_id":42,"fill_color":"#FFFFFF"}"##).unwrap();
        assert_eq!(fill.shape_id, 42);
        assert_eq!(fill.fill_color.as_deref(), Some("#FFFFFF"));
    }

    #[test]
    fn parses_vc_tool_args_and_templates() {
        assert_eq!(parse_vc_template_kind("pid").unwrap(), SdJwtTemplateKind::Pid);
        assert_eq!(
            parse_vc_template_kind("mdl").unwrap(),
            SdJwtTemplateKind::Iso18013Mdl
        );
        assert_eq!(
            parse_vc_template_kind("employee").unwrap(),
            SdJwtTemplateKind::EmployeeId
        );
        assert_eq!(
            parse_vc_template_kind("enrollment_cert").unwrap(),
            SdJwtTemplateKind::EnrollmentCert
        );
        assert_eq!(
            parse_vc_template_kind("completion").unwrap(),
            SdJwtTemplateKind::CompletionCert
        );
        assert!(parse_vc_template_kind("unknown").is_err());

        let bind_default: BindVcClaimArgs =
            serde_json::from_str(r#"{"range":"B2","claim_path":"family_name"}"#).unwrap();
        assert!(bind_default.selective);
        assert_eq!(bind_default.claim_path, "family_name");

        let bind_mandatory: BindVcClaimArgs = serde_json::from_str(
            r#"{"range":"B1","claim_path":"vct","selective":false}"#,
        )
        .unwrap();
        assert!(!bind_mandatory.selective);

        let infer_args: InferVcSchemaArgs =
            serde_json::from_str(r#"{"vct":"https://example.com/cred"}"#).unwrap();
        assert!(!infer_args.apply);
        assert_eq!(infer_args.vct.as_deref(), Some("https://example.com/cred"));

        let issue_args: IssueVcPreviewArgs = serde_json::from_str(
            r#"{"format":"mdoc","disclose_paths":["family_name","birthdate"],"iss":"https://issuer.example","name_space":"org.iso.18013.5.1"}"#,
        )
        .unwrap();
        assert_eq!(issue_args.format.as_deref(), Some("mdoc"));
        assert_eq!(
            issue_args.disclose_paths.as_deref(),
            Some(&["family_name".to_string(), "birthdate".to_string()][..])
        );

        let parse_args: ParseVcTokenArgs =
            serde_json::from_str(r#"{"token":"eyJ...~disc~","import_to_sheet":true}"#).unwrap();
        assert!(parse_args.import_to_sheet);

        let vp_args: PrepareOid4vpArgs = serde_json::from_str(
            r#"{"request":"openid4vp://?client_id=https://verifier.example&nonce=abc","format":"mdoc","name_space":"org.iso.18013.5.1","apply_to_sheet":true}"#,
        )
        .unwrap();
        assert!(vp_args.apply_to_sheet);
        assert_eq!(vp_args.format.as_deref(), Some("mdoc"));
        assert_eq!(vp_args.name_space.as_deref(), Some("org.iso.18013.5.1"));
        assert!(vp_args.request.starts_with("openid4vp://"));

        let keys_args: GetVcPublicKeysArgs = serde_json::from_str(r#"{"which":"issuer"}"#).unwrap();
        assert_eq!(keys_args.which.as_deref(), Some("issuer"));

        assert!(vc_public_keys_json("invalid").is_err());
        let prev_issuer = crate::settings::get("vc.issuer_jwk");
        let prev_holder = crate::settings::get("vc.holder_jwk");
        if prev_issuer.is_none() || prev_holder.is_none() {
            assert!(vc_public_keys_json("all").is_err(), "unconfigured VC keys must fail instead of falling back to demo keys");
        }
        crate::settings::set("vc.issuer_jwk", &sorane_vc::demo_issuer_key().to_private_jwk_json());
        crate::settings::set("vc.holder_jwk", &sorane_vc::demo_holder_key().to_private_jwk_json());
        let val = vc_public_keys_json("all").unwrap();
        assert_eq!(val["ok"], true);
        let issuer = val["issuer_public_jwk"].as_object().unwrap();
        let holder = val["holder_public_jwk"].as_object().unwrap();
        assert!(issuer.get("d").is_none(), "issuer public JWK must not contain private 'd'");
        assert!(holder.get("d").is_none(), "holder public JWK must not contain private 'd'");
        assert_eq!(issuer.get("kty").and_then(|v| v.as_str()), Some("EC"));
        assert_eq!(holder.get("crv").and_then(|v| v.as_str()), Some("P-256"));
        if let Some(v) = prev_issuer {
            crate::settings::set("vc.issuer_jwk", &v);
        } else {
            crate::settings::remove("vc.issuer_jwk");
        }
        if let Some(v) = prev_holder {
            crate::settings::set("vc.holder_jwk", &v);
        } else {
            crate::settings::remove("vc.holder_jwk");
        }
    }

    #[test]
    fn exposes_and_parses_lawtext_docx_tools() {
        let defs = docx_tool_definitions();
        for name in [
            "export_active_lawtext",
            "generate_lawtext_5set",
            "verify_lawtext_aratame",
            "lint_lawtext",
            "search_egov_law",
            "fetch_egov_law",
            "egov_inspect_form",
            "egov_fill_form",
            "etax_inspect_deduction",
            "etax_build_xtx",
            "jpo_build_patent",
            "cals_build_delivery",
            "pmda_build_filing",
            "moj_build_registration",
            "open_markdown_document",
        ] {
            assert!(
                defs.iter().any(|d| d.function.name == name),
                "missing docx tool definition: {name}"
            );
        }

        let gen_args: GenerateLawtext5SetArgs = serde_json::from_str(
            r#"{"old_lawtext":"テスト法（令和七年法律第一号）\n第一条 旧。","policy_memo":"改正背景","old_on_left":true}"#,
        )
        .unwrap();
        assert_eq!(gen_args.old_on_left, Some(true));
        assert_eq!(gen_args.policy_memo.as_deref(), Some("改正背景"));

        let verify_args: VerifyLawtextAratameArgs = serde_json::from_str(
            r#"{"old_lawtext":"old","aratame_text":"第一条中「旧」を「新」に改める。"}"#,
        )
        .unwrap();
        assert!(verify_args.expected_new_lawtext.is_none());

        let lint_args: LintLawtextArgs =
            serde_json::from_str(r#"{"old_lawtext":"old","new_lawtext":"new"}"#).unwrap();
        assert_eq!(lint_args.old_lawtext.as_deref(), Some("old"));

        let open_args: OpenMarkdownDocumentArgs =
            serde_json::from_str(r#"{"title":"新旧対照表.md","markdown":"| 改正後 | 現行 |"}"#)
                .unwrap();
        assert_eq!(open_args.title, "新旧対照表.md");
        assert_eq!(open_args.target, OpenDocumentTarget::Tab);

        let open_window_args: OpenMarkdownDocumentArgs = serde_json::from_str(
            r#"{"title":"新旧対照表.md","markdown":"| 改正後 | 現行 |","target":"window"}"#,
        )
        .unwrap();
        assert_eq!(open_window_args.target, OpenDocumentTarget::Window);

        let old_lt = "テスト法（令和七年法律第一号）\n第一条 この法律は、処分に関する手続を定める。";
        let new_lt = "テスト法（令和七年法律第一号）\n第一条 この法律は、処分及び行政指導に関する手続を定める。";
        let old_doc = crate::ai_assistant::parse_law_input_str(old_lt).unwrap();
        let new_doc = crate::ai_assistant::parse_law_input_str(new_lt).unwrap();
        let pkg = ibis_lawtext::build_5set_package(
            &old_doc,
            &new_doc,
            "行政指導を追加",
            &ibis_lawtext::ShinkyuOptions::default(),
        );
        assert!(pkg.aratame_verification.is_exact_match);
        let md = ibis_lawtext::to_markdown(&new_doc);
        assert_eq!(crate::ai_assistant::parse_law_input_str(&md).unwrap().law_title, "テスト法");
        let xml = ibis_lawtext::to_law_xml(&new_doc);
        assert_eq!(crate::ai_assistant::parse_law_input_str(&xml).unwrap().law_num, "令和七年法律第一号");
    }
}
