// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Unified Bidirectional Binding IR tools for MCP and the Assistant (`ibis-doc-service`).
//!
//! Exposes one deterministic read/plan/apply/export pipeline across XLSX, DOCX, XML, and PDF:
//! - `app_get_binding_schema`
//! - `app_get_binding_extract`
//! - `app_get_binding_plan`
//! - `app_apply_binding_plan`
//! - `app_export_binding_pdf`

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use ibis_formats::binding_ir::{
    BindingSpec, Crosswalk, DocumentFormat, DocumentPayload, aggregate_payloads, apply_crosswalk,
    apply_pdf_plan, build_flow_apply_commands, build_sheet_apply_command, extract_flow,
    extract_pdf, extract_sheet, extract_xml, from_claims_def, from_employment_mapping_json,
    from_form_template_def, from_xml_view_json, plan_apply_flow, plan_apply_pdf, plan_apply_sheet,
    to_json_schema,
};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, boolean, document_id, object, string};
use crate::edit::{edited, execute};
use crate::error::ToolError;
use crate::paths;
use crate::service::{Args, Service, hex};
use crate::tools_xlsx::{find_sheet, sheets_of};

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "app_get_procedure_template_draft",
            description: "Create a soraneSend .procedure.md draft with a new procedure ID from the worksheet's named cells or detected form labels. Returns field definitions and Markdown for review. Edit the existing Markdown when revising an existing procedure.",
            access: Access::Read,
            returns_content: true,
            schema: &schema_procedure_draft,
            run: get_procedure_draft,
        },
        Tool {
            name: "app_get_binding_schema",
            description: "Compile a BindingSpec (or legacy mapping.json / *.view.json / form_template adapter) into a Draft 2020-12 JSON Schema and normalized BindingSpec.",
            access: Access::Read,
            returns_content: false,
            schema: &schema_get_schema,
            run: get_schema,
        },
        Tool {
            name: "app_get_binding_extract",
            description: "Deterministically extract typed JSON, field-level provenance, and boundary diagnostics from an open XLSX/DOCX document or an XML/PDF file under allowed folders.",
            access: Access::Read,
            returns_content: true,
            schema: &schema_extract,
            run: get_extract,
        },
        Tool {
            name: "app_get_binding_plan",
            description: "Preview applying one or multiple aggregated DocumentPayloads onto an open XLSX/DOCX or PDF AcroForm without mutating it. Returns DiffPlan with preview_id, guardrails, and SlotOverflow/TooLong checks.",
            access: Access::Read,
            returns_content: true,
            schema: &schema_plan,
            run: get_plan,
        },
        Tool {
            name: "app_apply_binding_plan",
            description: "Apply approved fields from an unchanged binding preview_id onto an open XLSX or DOCX document as a single undoable step. Refuses if blocking diagnostics or drift are detected.",
            access: Access::Edit,
            returns_content: false,
            schema: &schema_apply,
            run: apply_plan,
        },
        Tool {
            name: "app_export_binding_pdf",
            description: "Apply approved fields from an unchanged binding preview_id onto a PDF AcroForm template and write a new incrementally-saved PDF file under allowed folders.",
            access: Access::File,
            returns_content: false,
            schema: &schema_export_pdf,
            run: export_pdf,
        },
    ]
}

// ---------------------------------------------------------------------------
// JSON Schemas
// ---------------------------------------------------------------------------

fn spec_props() -> Vec<(&'static str, Value)> {
    vec![
        (
            "spec",
            json!({
                "description": "Inline BindingSpec JSON object (or legacy mapping object matching `adapter`)."
            }),
        ),
        (
            "spec_path",
            string("Path to a BindingSpec / mapping JSON file under allowed folders."),
        ),
        (
            "adapter",
            json!({
                "type": "string",
                "enum": ["binding_spec", "employment_mapping", "xml_view", "form_template"],
                "description": "Format of `spec` / `spec_path`. Defaults to `binding_spec`."
            }),
        ),
        (
            "format",
            json!({
                "type": "string",
                "enum": ["xlsx", "docx", "pdf", "html", "markdown", "xml"],
                "description": "Target format when `adapter` is `form_template`."
            }),
        ),
    ]
}

fn schema_get_schema() -> Value {
    let props = spec_props();
    object(&props, &[])
}

fn schema_procedure_draft() -> Value {
    object(&[
        document_id(),
        ("sheet", string("Worksheet name. Defaults to the active sheet or the first worksheet.")),
        ("title", string("Optional procedure title. Defaults to the worksheet name.")),
    ], &["document_id"])
}

fn get_procedure_draft(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let active_sheet = service.workbook_tool_context().active_sheet;
    let open = service.tool_document(args.str_arg("document_id")?)?;
    let presentation = open.document.presentation();
    let sheets = sheets_of(open)?;
    let index = if let Some(name) = args.opt_str("sheet")? {
        find_sheet(&sheets, name)?.0
    } else {
        sheets.iter()
            .find(|(index, _, _)| Some(presentation.slides[*index].id) == active_sheet)
            .or_else(|| sheets.first())
            .ok_or_else(|| ToolError::new("no_such_sheet", "workbook has no worksheet"))?.0
    };
    let draft = ibis_formats::procedure_template::draft_from_sheet(
        presentation, presentation.slides[index].id, None, args.opt_str("title")?,
    ).map_err(|error| ToolError::new("procedure_draft_failed", error))?;
    Ok(json!({ "id": draft.id, "filename": draft.filename, "markdown": draft.markdown, "field_count": draft.field_count }))
}

fn schema_extract() -> Value {
    let mut props = spec_props();
    props.extend([
        document_id(),
        ("sheet", string("Sheet name when extracting from an open XLSX workbook.")),
        ("path", string("Path to an XML or PDF file under allowed folders.")),
        ("xml_source", string("Inline UTF-8 XML text to extract from.")),
        ("source_id", string("Optional human-readable source identifier for provenance.")),
        (
            "crosswalk",
            json!({
                "type": "object",
                "description": "Optional Crosswalk (`{id, mappings}` or `claims.yaml`-style `{claims}`) applied after extraction."
            }),
        ),
    ]);
    object(&props, &[])
}

fn schema_plan() -> Value {
    let mut props = spec_props();
    props.extend([
        document_id(),
        ("sheet", string("Destination sheet name when targeting an open XLSX workbook.")),
        ("pdf_path", string("Destination PDF AcroForm file path under allowed folders.")),
        (
            "payload",
            json!({
                "type": "object",
                "description": "Single DocumentPayload (`{spec_id, data, provenance, diagnostics}`) or raw data object."
            }),
        ),
        (
            "payloads",
            json!({
                "type": "array",
                "items": { "type": "object" },
                "description": "Multiple DocumentPayloads aggregated in order with provenance preserved."
            }),
        ),
        (
            "crosswalk",
            json!({
                "type": "object",
                "description": "Optional Crosswalk applied to the aggregated payload before planning."
            }),
        ),
    ]);
    object(&props, &[])
}

fn schema_apply() -> Value {
    let mut props = spec_props();
    props.extend([
        document_id(),
        ("sheet", string("Destination sheet name when targeting an open XLSX workbook.")),
        (
            "payload",
            json!({
                "type": "object",
                "description": "Single DocumentPayload or raw data object (must match the previewed input)."
            }),
        ),
        (
            "payloads",
            json!({
                "type": "array",
                "items": { "type": "object" },
                "description": "Multiple DocumentPayloads aggregated in order (must match the previewed input)."
            }),
        ),
        (
            "crosswalk",
            json!({
                "type": "object",
                "description": "Optional Crosswalk (must match the previewed input)."
            }),
        ),
        ("preview_id", string("The preview_id returned by app_get_binding_plan.")),
        (
            "selected_paths",
            json!({
                "type": "array",
                "items": { "type": "string" },
                "description": "Optional subset of field paths to apply; defaults to all ready fields."
            }),
        ),
        (
            "allow_overwrite",
            boolean("If true, also apply fields whose status is `occupied`. Defaults to false."),
        ),
    ]);
    object(&props, &["document_id", "preview_id"])
}

fn schema_export_pdf() -> Value {
    let mut props = spec_props();
    props.extend([
        ("pdf_path", string("Source PDF AcroForm template under allowed folders.")),
        ("output_path", string("New destination PDF path under allowed folders (must not exist).")),
        (
            "payload",
            json!({ "type": "object", "description": "Single DocumentPayload or raw data object." }),
        ),
        (
            "payloads",
            json!({
                "type": "array",
                "items": { "type": "object" },
                "description": "Multiple DocumentPayloads aggregated in order."
            }),
        ),
        ("crosswalk", json!({ "type": "object", "description": "Optional Crosswalk." })),
        ("preview_id", string("The preview_id returned by app_get_binding_plan.")),
        (
            "selected_paths",
            json!({
                "type": "array",
                "items": { "type": "string" },
                "description": "Optional subset of field paths to apply."
            }),
        ),
        (
            "allow_overwrite",
            boolean("If true, also apply fields whose status is `occupied`. Defaults to false."),
        ),
    ]);
    object(&props, &["pdf_path", "output_path", "preview_id"])
}

// ---------------------------------------------------------------------------
// Argument Parsing Helpers
// ---------------------------------------------------------------------------

fn parse_doc_format(raw: Option<&str>) -> DocumentFormat {
    match raw.unwrap_or("docx").to_ascii_lowercase().as_str() {
        "xlsx" => DocumentFormat::Xlsx,
        "pdf" => DocumentFormat::Pdf,
        "html" => DocumentFormat::Html,
        "markdown" | "md" => DocumentFormat::Markdown,
        "xml" => DocumentFormat::Xml,
        _ => DocumentFormat::Docx,
    }
}

fn load_spec(service: &Service, args: &Value) -> Result<BindingSpec, ToolError> {
    let adapter = args
        .opt_str("adapter")?
        .unwrap_or("binding_spec")
        .to_ascii_lowercase();

    let raw_bytes: Vec<u8> = if let Some(spec_val) = args.get("spec").filter(|v| !v.is_null()) {
        if let Some(s) = spec_val.as_str() {
            s.as_bytes().to_vec()
        } else {
            serde_json::to_vec(spec_val)
                .map_err(|e| ToolError::invalid(format!("invalid spec JSON: {e}")))?
        }
    } else if let Some(path_str) = args.opt_str("spec_path")? {
        let resolved = paths::resolve(&service.allow_dirs, path_str, &["json"], true)?;
        std::fs::read(&resolved)
            .map_err(|e| ToolError::new("io_error", format!("failed to read spec: {e}")))?
    } else {
        return Err(ToolError::invalid("supply either `spec` or `spec_path`"));
    };

    match adapter.as_str() {
        "binding_spec" => serde_json::from_slice::<BindingSpec>(&raw_bytes)
            .map_err(|e| ToolError::invalid(format!("invalid BindingSpec: {e}"))),
        "employment_mapping" => {
            from_employment_mapping_json(&raw_bytes).map_err(ToolError::invalid)
        }
        "xml_view" => from_xml_view_json(&raw_bytes).map_err(ToolError::invalid),
        "form_template" => {
            let val: Value = serde_json::from_slice(&raw_bytes)
                .map_err(|e| ToolError::invalid(format!("invalid form_template JSON: {e}")))?;
            let fmt = parse_doc_format(args.opt_str("format")?);
            from_form_template_def(&val, fmt).map_err(ToolError::invalid)
        }
        other => Err(ToolError::invalid(format!("unsupported adapter '{other}'"))),
    }
}

fn parse_crosswalk(args: &Value) -> Result<Option<Crosswalk>, ToolError> {
    let Some(cw_val) = args.get("crosswalk").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    if cw_val.get("claims").is_some() {
        return from_claims_def(cw_val).map(Some).map_err(ToolError::invalid);
    }
    serde_json::from_value::<Crosswalk>(cw_val.clone())
        .map(Some)
        .map_err(|e| ToolError::invalid(format!("invalid crosswalk: {e}")))
}

fn parse_single_payload(spec_id: &str, val: &Value) -> Result<DocumentPayload, ToolError> {
    if val.get("data").is_some() && val.get("spec_id").is_some() {
        serde_json::from_value::<DocumentPayload>(val.clone())
            .map_err(|e| ToolError::invalid(format!("invalid DocumentPayload: {e}")))
    } else if val.is_object() {
        Ok(DocumentPayload {
            spec_id: spec_id.to_string(),
            data: val.clone(),
            provenance: BTreeMap::new(),
            diagnostics: Vec::new(),
        })
    } else {
        Err(ToolError::invalid("payload must be a JSON object"))
    }
}

fn load_payload(spec_id: &str, args: &Value) -> Result<DocumentPayload, ToolError> {
    let base = if let Some(arr) = args.get("payloads").and_then(Value::as_array) {
        if arr.is_empty() {
            return Err(ToolError::invalid("payloads must not be empty"));
        }
        let parsed: Vec<DocumentPayload> = arr
            .iter()
            .map(|v| parse_single_payload(spec_id, v))
            .collect::<Result<_, _>>()?;
        let refs: Vec<&DocumentPayload> = parsed.iter().collect();
        aggregate_payloads(spec_id, &refs)
    } else if let Some(val) = args.get("payload").filter(|v| !v.is_null()) {
        parse_single_payload(spec_id, val)?
    } else {
        return Err(ToolError::invalid("supply either `payload` or `payloads`"));
    };

    if let Some(cw) = parse_crosswalk(args)? {
        Ok(apply_crosswalk(&base, &cw))
    } else {
        Ok(base)
    }
}

fn parse_selected_paths(args: &Value) -> Result<Option<BTreeSet<String>>, ToolError> {
    let Some(arr) = args.get("selected_paths").and_then(Value::as_array) else {
        return Ok(None);
    };
    let mut set = BTreeSet::new();
    for item in arr {
        let s = item
            .as_str()
            .ok_or_else(|| ToolError::invalid("selected_paths entries must be strings"))?;
        set.insert(s.to_string());
    }
    Ok(Some(set))
}

// ---------------------------------------------------------------------------
// Tool Implementations
// ---------------------------------------------------------------------------

fn get_schema(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let spec = load_spec(service, args)?;
    let schema = to_json_schema(&spec);
    Ok(json!({
        "spec": spec,
        "schema": schema,
    }))
}

fn get_extract(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let spec = load_spec(service, args)?;

    let mut payload = if let Some(doc_id) = args.opt_str("document_id")? {
        let open = service.open_document(doc_id)?;
        let source_id = args
            .opt_str("source_id")?
            .map(str::to_string)
            .unwrap_or_else(|| {
                open.path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(doc_id)
                    .to_string()
            });
        let source_sha = hex(&open.fingerprint.sha256);
        let pres = open.model.document.presentation();

        if let Some(sheet_name) = args.opt_str("sheet")? {
            let sheets = sheets_of(&open.model)?;
            let (idx, _, _) = find_sheet(&sheets, sheet_name)?;
            let slide = pres.slides[*idx].id;
            extract_sheet(pres, slide, &source_id, &source_sha, &spec)
        } else if let Some(flow) = pres.flow.as_deref() {
            extract_flow(flow, &source_id, &source_sha, &spec)
        } else {
            let sheets = sheets_of(&open.model)?;
            let target_sheet = spec
                .matcher
                .sheet
                .as_deref()
                .or_else(|| sheets.first().map(|(_, name, _)| name.as_str()))
                .ok_or_else(|| ToolError::invalid("workbook has no sheets"))?;
            let (idx, _, _) = find_sheet(&sheets, target_sheet)?;
            let slide = pres.slides[*idx].id;
            extract_sheet(pres, slide, &source_id, &source_sha, &spec)
        }
    } else if let Some(xml_text) = args.opt_str("xml_source")? {
        let source_id = args.opt_str("source_id")?.unwrap_or("inline.xml");
        extract_xml(xml_text.as_bytes(), source_id, &spec).map_err(ToolError::invalid)?
    } else if let Some(path_str) = args.opt_str("path")? {
        let resolved = paths::resolve(&service.allow_dirs, path_str, &["xml", "pdf"], true)?;
        let bytes = std::fs::read(&resolved)
            .map_err(|e| ToolError::new("io_error", format!("failed to read {path_str}: {e}")))?;
        let source_id = args
            .opt_str("source_id")?
            .map(str::to_string)
            .unwrap_or_else(|| {
                resolved
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(path_str)
                    .to_string()
            });
        let ext = resolved
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "pdf" {
            extract_pdf(&bytes, &source_id, &spec).map_err(ToolError::invalid)?
        } else {
            extract_xml(&bytes, &source_id, &spec).map_err(ToolError::invalid)?
        }
    } else {
        return Err(ToolError::invalid(
            "supply `document_id`, `path` (.xml/.pdf), or `xml_source`",
        ));
    };

    if let Some(cw) = parse_crosswalk(args)? {
        payload = apply_crosswalk(&payload, &cw);
    }

    let valid = payload.is_valid();
    Ok(json!({
        "payload": payload,
        "valid": valid,
    }))
}

fn get_plan(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let spec = load_spec(service, args)?;
    let payload = load_payload(&spec.id, args)?;

    let plan = if let Some(doc_id) = args.opt_str("document_id")? {
        let open = service.open_document(doc_id)?;
        let pres = open.model.document.presentation();
        if let Some(sheet_name) = args.opt_str("sheet")? {
            let sheets = sheets_of(&open.model)?;
            let (idx, _, _) = find_sheet(&sheets, sheet_name)?;
            let slide = pres.slides[*idx].id;
            plan_apply_sheet(pres, slide, &spec, &payload)
        } else if let Some(flow) = pres.flow.as_deref() {
            plan_apply_flow(flow, &spec, &payload)
        } else {
            let sheets = sheets_of(&open.model)?;
            let target_sheet = spec
                .matcher
                .sheet
                .as_deref()
                .or_else(|| sheets.first().map(|(_, name, _)| name.as_str()))
                .ok_or_else(|| ToolError::invalid("workbook has no sheets"))?;
            let (idx, _, _) = find_sheet(&sheets, target_sheet)?;
            let slide = pres.slides[*idx].id;
            plan_apply_sheet(pres, slide, &spec, &payload)
        }
    } else if let Some(pdf_path) = args.opt_str("pdf_path")? {
        let resolved = paths::resolve(&service.allow_dirs, pdf_path, &["pdf"], true)?;
        let bytes = std::fs::read(&resolved)
            .map_err(|e| ToolError::new("io_error", format!("failed to read {pdf_path}: {e}")))?;
        plan_apply_pdf(&bytes, &spec, &payload).map_err(ToolError::invalid)?
    } else {
        return Err(ToolError::invalid("supply either `document_id` or `pdf_path`"));
    };

    let blocking = plan.has_blocking_diagnostics();
    Ok(json!({
        "plan": plan,
        "has_blocking_diagnostics": blocking,
    }))
}

fn apply_plan(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let doc_id = args.str_arg("document_id")?;
    let expected_preview = args.str_arg("preview_id")?;
    let spec = load_spec(service, args)?;
    let payload = load_payload(&spec.id, args)?;
    let selected_paths = parse_selected_paths(args)?;
    let allow_overwrite = args
        .get("allow_overwrite")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let (commands, applied_fields) = {
        let open = service.open_document(doc_id)?;
        if open.signed {
            return Err(ToolError::new(
                "signed_document",
                "signed documents cannot be modified by binding apply",
            ));
        }
        let pres = open.model.document.presentation();

        if let Some(sheet_name) = args.opt_str("sheet")? {
            let sheets = sheets_of(&open.model)?;
            let (idx, _, _) = find_sheet(&sheets, sheet_name)?;
            let slide = pres.slides[*idx].id;
            let plan = plan_apply_sheet(pres, slide, &spec, &payload);
            if plan.preview_id != expected_preview {
                return Err(ToolError::new(
                    "revision_mismatch",
                    "preview_id does not match current sheet state; run app_get_binding_plan again",
                ));
            }
            let (cmd, count) = build_sheet_apply_command(
                pres,
                slide,
                &spec,
                &plan,
                selected_paths.as_ref(),
                allow_overwrite,
            )
            .map_err(ToolError::invalid)?;
            (vec![cmd], count)
        } else if let Some(flow) = pres.flow.as_deref() {
            let plan = plan_apply_flow(flow, &spec, &payload);
            if plan.preview_id != expected_preview {
                return Err(ToolError::new(
                    "revision_mismatch",
                    "preview_id does not match current document state; run app_get_binding_plan again",
                ));
            }
            build_flow_apply_commands(
                flow,
                &spec,
                &plan,
                selected_paths.as_ref(),
                allow_overwrite,
            )
            .map_err(ToolError::invalid)?
        } else {
            let sheets = sheets_of(&open.model)?;
            let target_sheet = spec
                .matcher
                .sheet
                .as_deref()
                .or_else(|| sheets.first().map(|(_, name, _)| name.as_str()))
                .ok_or_else(|| ToolError::invalid("workbook has no sheets"))?;
            let (idx, _, _) = find_sheet(&sheets, target_sheet)?;
            let slide = pres.slides[*idx].id;
            let plan = plan_apply_sheet(pres, slide, &spec, &payload);
            if plan.preview_id != expected_preview {
                return Err(ToolError::new(
                    "revision_mismatch",
                    "preview_id does not match current sheet state; run app_get_binding_plan again",
                ));
            }
            let (cmd, count) = build_sheet_apply_command(
                pres,
                slide,
                &spec,
                &plan,
                selected_paths.as_ref(),
                allow_overwrite,
            )
            .map_err(ToolError::invalid)?;
            (vec![cmd], count)
        }
    };

    let open = service.open_document(doc_id)?;
    execute(&mut open.model, commands)?;
    Ok(edited(
        doc_id,
        &open.model,
        json!({ "applied_fields": applied_fields, "spec_id": spec.id }),
        Vec::new(),
    ))
}

fn export_pdf(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let pdf_path = args.str_arg("pdf_path")?;
    let output_path = args.str_arg("output_path")?;
    let expected_preview = args.str_arg("preview_id")?;
    let spec = load_spec(service, args)?;
    let payload = load_payload(&spec.id, args)?;
    let selected_paths = parse_selected_paths(args)?;
    let allow_overwrite = args
        .get("allow_overwrite")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let in_resolved = paths::resolve(&service.allow_dirs, pdf_path, &["pdf"], true)?;
    let out_resolved = paths::resolve(&service.allow_dirs, output_path, &["pdf"], false)?;
    if out_resolved.exists() {
        return Err(ToolError::new(
            "file_exists",
            format!("output_path already exists: {output_path}"),
        ));
    }

    let in_bytes = std::fs::read(&in_resolved)
        .map_err(|e| ToolError::new("io_error", format!("failed to read {pdf_path}: {e}")))?;
    let plan = plan_apply_pdf(&in_bytes, &spec, &payload).map_err(ToolError::invalid)?;
    if plan.preview_id != expected_preview {
        return Err(ToolError::new(
            "revision_mismatch",
            "preview_id does not match current PDF state; run app_get_binding_plan again",
        ));
    }

    let (out_bytes, applied_fields) = apply_pdf_plan(
        in_bytes,
        &spec,
        &plan,
        selected_paths.as_ref(),
        allow_overwrite,
    )
    .map_err(ToolError::invalid)?;

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&out_resolved)
        .map_err(|e| ToolError::new("io_error", format!("failed to create {output_path}: {e}")))?;
    file.write_all(&out_bytes)
        .map_err(|e| ToolError::new("io_error", format!("failed to write {output_path}: {e}")))?;

    let output_sha256 = ibis_formats::form_assist::sha256_hex(&out_bytes);
    Ok(json!({
        "output_path": out_resolved.to_string_lossy(),
        "applied_fields": applied_fields,
        "output_sha256": output_sha256,
        "spec_id": spec.id,
    }))
}
