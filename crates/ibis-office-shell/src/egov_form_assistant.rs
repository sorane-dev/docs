// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Thin AI-assistant adapter over [`sorane_egov_filing`] for inspecting and filling
//! e-Gov skeleton XML forms on both desktop and WASM.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use sorane_egov_filing::{DynamicFormSchema, fill_skeleton_xml};

pub(crate) fn inspect_egov_form(
    xml: &str,
    xsd: Option<&str>,
    proc_id: Option<&str>,
) -> Result<Value, String> {
    let mut schema =
        DynamicFormSchema::from_skeleton_xml(xml.as_bytes()).map_err(|e| e.to_string())?;
    if let Some(pid) = proc_id
        && !pid.trim().is_empty()
    {
        schema.apply_procedure_profile(pid);
    }
    if let Some(xsd_str) = xsd
        && !xsd_str.trim().is_empty()
    {
        schema
            .apply_xsd_bytes(xsd_str.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let markdown_summary = schema.to_markdown_summary(&BTreeMap::new());
    Ok(json!({
        "root_name": schema.root_name,
        "field_count": schema.fields.len(),
        "repeatable_groups": schema.repeatable_groups,
        "fields": schema.fields,
        "markdown_summary": markdown_summary,
    }))
}

pub(crate) fn fill_egov_form(
    xml: &str,
    xsd: Option<&str>,
    proc_id: Option<&str>,
    vc_claims: Option<&BTreeMap<String, String>>,
    values: Option<&BTreeMap<String, String>>,
) -> Result<Value, String> {
    let mut schema =
        DynamicFormSchema::from_skeleton_xml(xml.as_bytes()).map_err(|e| e.to_string())?;
    if let Some(pid) = proc_id
        && !pid.trim().is_empty()
    {
        schema.apply_procedure_profile(pid);
    }
    if let Some(xsd_str) = xsd
        && !xsd_str.trim().is_empty()
    {
        schema
            .apply_xsd_bytes(xsd_str.as_bytes())
            .map_err(|e| e.to_string())?;
    }

    let mut merged = BTreeMap::new();
    if let Some(claims) = vc_claims {
        merged.extend(schema.bind_vc_claims(claims));
    }
    if let Some(explicit) = values {
        for (k, v) in explicit {
            merged.insert(k.clone(), v.clone());
        }
    }

    let validation_issues = schema.validate_values(&merged);
    let markdown_summary = schema.to_markdown_summary(&merged);
    let filled_bytes = fill_skeleton_xml(xml.as_bytes(), &merged).map_err(|e| e.to_string())?;
    let filled_xml = String::from_utf8(filled_bytes).map_err(|e| e.to_string())?;

    Ok(json!({
        "filled_xml": filled_xml,
        "validation_issues": validation_issues,
        "markdown_summary": markdown_summary,
    }))
}
