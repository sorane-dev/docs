// SPDX-License-Identifier: AGPL-3.0-only
//! Structured previews for Cloud IaC & Security Artifacts:
//! - SARIF 2.1.0 (`.sarif`, `.sarif.json`, or SARIF `.json`)
//! - Terraform / OpenTofu Plan JSON (`tfplan.json` / `format_version` + `resource_changes`)
//! - Terraform / OpenTofu HCL (`.tf`, `.tfvars`)

use std::collections::BTreeMap;

use serde_json::Value;

use super::visual::{
    CalloutTone, PreviewBlock, PreviewSummary, TableCellValue, ValueKind, summarize_blocks,
};
use super::{Field, json_fields, push};

fn cell(text: impl Into<String>, kind: ValueKind) -> TableCellValue {
    TableCellValue {
        text: text.into(),
        kind,
    }
}

// ============================================================================
// 1. SARIF 2.1.0 (`.sarif` / `.json`)
// ============================================================================

pub(super) fn read_sarif(
    bytes: &[u8],
    byte_size: usize,
) -> Result<(Vec<Field>, PreviewSummary, Vec<PreviewBlock>), String> {
    let data: Value = serde_json::from_slice(bytes).map_err(|_| "Invalid SARIF JSON")?;
    let mut fields = Vec::new();
    json_fields(&data, "", "/", 0, &mut fields)?;
    let (summary, blocks) = try_build_sarif_blocks(&data, byte_size, &fields)
        .ok_or_else(|| "Not a valid SARIF 2.x document (missing `runs` array)".to_string())?;
    Ok((fields, summary, blocks))
}

pub(super) fn try_build_sarif_blocks(
    data: &Value,
    byte_size: usize,
    fields: &[Field],
) -> Option<(PreviewSummary, Vec<PreviewBlock>)> {
    let runs = data.get("runs").and_then(Value::as_array)?;
    let is_sarif_schema = data
        .get("$schema")
        .and_then(Value::as_str)
        .is_some_and(|s| s.to_ascii_lowercase().contains("sarif"));
    let version = data.get("version").and_then(Value::as_str).unwrap_or("");
    if !is_sarif_schema && !version.starts_with("2.") {
        return None;
    }

    let mut blocks = Vec::new();
    let mut warnings = Vec::new();
    let mut error_count = 0usize;
    let mut warning_count = 0usize;
    let mut note_count = 0usize;
    let mut finding_rows: Vec<Vec<TableCellValue>> = Vec::new();
    let mut run_rows: Vec<Vec<TableCellValue>> = Vec::new();

    for (idx, run) in runs.iter().enumerate() {
        let tool_name = run
            .pointer("/tool/driver/name")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let tool_ver = run
            .pointer("/tool/driver/version")
            .or_else(|| run.pointer("/tool/driver/semanticVersion"))
            .and_then(Value::as_str)
            .unwrap_or("—");
        let results = run
            .get("results")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        run_rows.push(vec![
            cell(format!("#{}", idx + 1), ValueKind::Number),
            cell(tool_name, ValueKind::String),
            cell(tool_ver, ValueKind::String),
            cell(results.len().to_string(), ValueKind::Number),
        ]);

        for res in results {
            let level = res
                .get("level")
                .and_then(Value::as_str)
                .unwrap_or("warning");
            match level {
                "error" => error_count += 1,
                "warning" => warning_count += 1,
                _ => note_count += 1,
            }
            let rule_id = res.get("ruleId").and_then(Value::as_str).unwrap_or("—");
            let msg = res
                .pointer("/message/text")
                .and_then(Value::as_str)
                .unwrap_or("—");
            let loc = res
                .pointer("/locations/0/physicalLocation")
                .map(|pl| {
                    let uri = pl
                        .pointer("/artifactLocation/uri")
                        .and_then(Value::as_str)
                        .unwrap_or("?");
                    let line = pl
                        .pointer("/region/startLine")
                        .and_then(Value::as_u64)
                        .map(|n| format!(":{n}"))
                        .unwrap_or_default();
                    format!("{uri}{line}")
                })
                .unwrap_or_else(|| "—".to_owned());

            if finding_rows.len() < 500 {
                finding_rows.push(vec![
                    cell(tool_name, ValueKind::String),
                    cell(level, ValueKind::String),
                    cell(rule_id, ValueKind::String),
                    cell(loc, ValueKind::String),
                    cell(msg, ValueKind::String),
                ]);
            }
        }
    }

    if error_count > 0 {
        let msg = format!("{error_count} error(s) and {warning_count} warning(s) reported.");
        warnings.push(msg.clone());
        blocks.push(PreviewBlock::Callout {
            tone: CalloutTone::Danger,
            title: "SARIF Security / Static Analysis Errors".into(),
            body: msg,
        });
    } else if warning_count > 0 {
        let msg = format!("{warning_count} warning(s) and {note_count} note(s) reported.");
        warnings.push(msg.clone());
        blocks.push(PreviewBlock::Callout {
            tone: CalloutTone::Warning,
            title: "SARIF Warnings Detected".into(),
            body: msg,
        });
    } else {
        blocks.push(PreviewBlock::Callout {
            tone: CalloutTone::Success,
            title: "SARIF Clean".into(),
            body: format!("0 errors/warnings across {} run(s).", runs.len()),
        });
    }

    blocks.push(PreviewBlock::Table {
        title: Some("SARIF Runs".into()),
        depth: 0,
        headers: vec![
            "Run".into(),
            "Tool".into(),
            "Version".into(),
            "Findings".into(),
        ],
        rows: run_rows,
    });

    if !finding_rows.is_empty() {
        blocks.push(PreviewBlock::Table {
            title: Some("SARIF Findings".into()),
            depth: 0,
            headers: vec![
                "Tool".into(),
                "Level".into(),
                "Rule ID".into(),
                "Location".into(),
                "Message".into(),
            ],
            rows: finding_rows,
        });
    }

    let summary = summarize_blocks(
        byte_size,
        fields.len(),
        &blocks,
        Some(format!("SARIF {version}")),
        warnings,
    );
    Some((summary, blocks))
}

// ============================================================================
// 2. Terraform / OpenTofu Plan JSON (`tfplan.json`)
// ============================================================================

pub(super) fn try_build_tfplan_blocks(
    data: &Value,
    byte_size: usize,
    fields: &[Field],
) -> Option<(PreviewSummary, Vec<PreviewBlock>)> {
    let format_ver = data.get("format_version").and_then(Value::as_str)?;
    let changes = data.get("resource_changes").and_then(Value::as_array)?;

    let tf_ver = data
        .get("terraform_version")
        .and_then(Value::as_str)
        .unwrap_or("unknown");

    let mut create_cnt = 0usize;
    let mut update_cnt = 0usize;
    let mut delete_cnt = 0usize;
    let mut replace_cnt = 0usize;
    let mut noop_cnt = 0usize;

    let mut change_rows: Vec<Vec<TableCellValue>> = Vec::new();
    for rc in changes {
        let addr = rc.get("address").and_then(Value::as_str).unwrap_or("—");
        let rtype = rc.get("type").and_then(Value::as_str).unwrap_or("—");
        let prov = rc
            .get("provider_name")
            .and_then(Value::as_str)
            .unwrap_or("—");
        let actions: Vec<&str> = rc
            .pointer("/change/actions")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();

        let action_label = if actions == ["create", "delete"] || actions == ["delete", "create"] {
            replace_cnt += 1;
            "replace"
        } else if actions == ["create"] {
            create_cnt += 1;
            "create"
        } else if actions == ["update"] {
            update_cnt += 1;
            "update"
        } else if actions == ["delete"] {
            delete_cnt += 1;
            "delete"
        } else {
            noop_cnt += 1;
            "no-op"
        };

        if action_label == "no-op" {
            continue;
        }

        let reason = rc
            .get("action_reason")
            .and_then(Value::as_str)
            .unwrap_or("—");

        if change_rows.len() < 500 {
            change_rows.push(vec![
                cell(addr, ValueKind::String),
                cell(rtype, ValueKind::String),
                cell(prov, ValueKind::String),
                cell(action_label, ValueKind::String),
                cell(reason, ValueKind::String),
            ]);
        }
    }

    let mut blocks = Vec::new();
    let mut warnings = Vec::new();

    if delete_cnt > 0 || replace_cnt > 0 {
        let msg = format!(
            "Destructive changes planned: {delete_cnt} delete(s), {replace_cnt} replace(s), {create_cnt} create(s), {update_cnt} update(s)."
        );
        warnings.push(msg.clone());
        blocks.push(PreviewBlock::Callout {
            tone: CalloutTone::Warning,
            title: "Destructive Infrastructure Changes".into(),
            body: msg,
        });
    } else {
        blocks.push(PreviewBlock::Callout {
            tone: CalloutTone::Info,
            title: "Terraform Plan Summary".into(),
            body: format!(
                "{create_cnt} create(s), {update_cnt} update(s), {noop_cnt} no-op (Terraform {tf_ver})."
            ),
        });
    }

    blocks.push(PreviewBlock::Table {
        title: Some("Plan Summary".into()),
        depth: 0,
        headers: vec!["Metric".into(), "Value".into()],
        rows: vec![
            vec![cell("Format Version", ValueKind::String), cell(format_ver, ValueKind::String)],
            vec![cell("Terraform Version", ValueKind::String), cell(tf_ver, ValueKind::String)],
            vec![cell("Create", ValueKind::String), cell(create_cnt.to_string(), ValueKind::Number)],
            vec![cell("Update", ValueKind::String), cell(update_cnt.to_string(), ValueKind::Number)],
            vec![cell("Replace", ValueKind::String), cell(replace_cnt.to_string(), ValueKind::Number)],
            vec![cell("Delete", ValueKind::String), cell(delete_cnt.to_string(), ValueKind::Number)],
            vec![cell("No-op", ValueKind::String), cell(noop_cnt.to_string(), ValueKind::Number)],
        ],
    });

    if !change_rows.is_empty() {
        blocks.push(PreviewBlock::Table {
            title: Some("Resource Changes".into()),
            depth: 0,
            headers: vec![
                "Address".into(),
                "Resource Type".into(),
                "Provider".into(),
                "Action".into(),
                "Reason".into(),
            ],
            rows: change_rows,
        });
    }

    let summary = summarize_blocks(
        byte_size,
        fields.len(),
        &blocks,
        Some(format!("Terraform Plan ({format_ver})")),
        warnings,
    );
    Some((summary, blocks))
}

// ============================================================================
// 3. Terraform / OpenTofu HCL (`.tf`, `.tfvars`)
// ============================================================================

#[derive(Debug)]
struct HclBlock {
    kind: String,
    labels: Vec<String>,
    attrs: BTreeMap<String, String>,
}

fn strip_hcl_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            out.push(b as char);
            if b == b'\\' && i + 1 < bytes.len() {
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
            continue;
        }
        if b == b'#' || (b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        out.push(b as char);
        i += 1;
    }
    out
}

fn parse_hcl_top_level(src: &str) -> (Vec<HclBlock>, BTreeMap<String, String>) {
    let cleaned = strip_hcl_comments(src);
    let mut blocks = Vec::new();
    let mut top_attrs = BTreeMap::new();
    let lines: Vec<&str> = cleaned.lines().collect();
    let mut idx = 0;

    while idx < lines.len() {
        let line = lines[idx].trim();
        idx += 1;
        if line.is_empty() {
            continue;
        }
        if line.ends_with('{') {
            let header = line.trim_end_matches('{').trim();
            let mut parts = Vec::new();
            let mut cur = String::new();
            let mut in_q = false;
            for ch in header.chars() {
                match ch {
                    '"' => {
                        in_q = !in_q;
                        if !in_q && !cur.is_empty() {
                            parts.push(std::mem::take(&mut cur));
                        }
                    }
                    c if c.is_whitespace() && !in_q => {
                        if !cur.is_empty() {
                            parts.push(std::mem::take(&mut cur));
                        }
                    }
                    c => cur.push(c),
                }
            }
            if !cur.is_empty() {
                parts.push(cur);
            }
            let kind = parts.first().cloned().unwrap_or_default();
            let labels = parts.into_iter().skip(1).collect();

            let mut depth = 1i32;
            let mut attrs = BTreeMap::new();
            while idx < lines.len() && depth > 0 {
                let inner = lines[idx].trim();
                idx += 1;
                let open_braces = inner.chars().filter(|&c| c == '{').count() as i32;
                let close_braces = inner.chars().filter(|&c| c == '}').count() as i32;
                if depth == 1 && !inner.is_empty() && !inner.starts_with('}') {
                    if let Some((k, v)) = inner.split_once('=') {
                        let key = k.trim();
                        if !key.is_empty() && !key.contains('{') && !key.contains('}') {
                            let val = v.trim().trim_matches('"').to_owned();
                            attrs.insert(key.to_owned(), val);
                        }
                    }
                }
                depth += open_braces - close_braces;
            }
            if !kind.is_empty() {
                blocks.push(HclBlock {
                    kind,
                    labels,
                    attrs,
                });
            }
        } else if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            if !key.is_empty() {
                let val = v.trim().trim_matches('"').to_owned();
                top_attrs.insert(key.to_owned(), val);
            }
        }
    }

    (blocks, top_attrs)
}

pub(super) fn read_hcl(
    src: &str,
    byte_size: usize,
    is_tfvars: bool,
) -> Result<(Vec<Field>, PreviewSummary, Vec<PreviewBlock>), String> {
    let (hcl_blocks, top_attrs) = parse_hcl_top_level(src);
    let mut fields = Vec::new();
    let mut blocks = Vec::new();
    let mut warnings = Vec::new();

    if src.contains("0.0.0.0/0") {
        let msg = "Wildcard CIDR `0.0.0.0/0` found in HCL configuration.".to_string();
        warnings.push(msg.clone());
        blocks.push(PreviewBlock::Callout {
            tone: CalloutTone::Warning,
            title: "Open Network Exposure Check".into(),
            body: msg,
        });
    }

    let mut resource_rows = Vec::new();
    let mut var_out_rows = Vec::new();
    let mut provider_rows = Vec::new();

    for (b_idx, blk) in hcl_blocks.iter().enumerate() {
        let label_str = blk.labels.join(".");
        let path_prefix = format!("/{}/{}", blk.kind, if label_str.is_empty() { b_idx.to_string() } else { label_str.clone() });
        for (k, v) in &blk.attrs {
            if fields.len() < 900 {
                let _ = push(&mut fields, &format!("{path_prefix}/{k}"), k, v.clone());
            }
        }

        match blk.kind.as_str() {
            "resource" | "data" => {
                let rtype = blk.labels.first().map(String::as_str).unwrap_or("—");
                let rname = blk.labels.get(1).map(String::as_str).unwrap_or("—");
                let summary_attr = ["region", "cidr_block", "name", "location", "zone", "instance_type"]
                    .iter()
                    .filter_map(|k| blk.attrs.get(*k).map(|v| format!("{k}={v}")))
                    .collect::<Vec<_>>()
                    .join(", ");
                resource_rows.push(vec![
                    cell(blk.kind.as_str(), ValueKind::String),
                    cell(rtype, ValueKind::String),
                    cell(rname, ValueKind::String),
                    cell(
                        if summary_attr.is_empty() { "—" } else { summary_attr.as_str() },
                        ValueKind::String,
                    ),
                ]);
            }
            "module" => {
                let mname = blk.labels.first().map(String::as_str).unwrap_or("—");
                let source = blk.attrs.get("source").map(String::as_str).unwrap_or("—");
                let ver = blk.attrs.get("version").map(String::as_str).unwrap_or("—");
                resource_rows.push(vec![
                    cell("module", ValueKind::String),
                    cell(source, ValueKind::String),
                    cell(mname, ValueKind::String),
                    cell(format!("version={ver}"), ValueKind::String),
                ]);
            }
            "provider" | "terraform" => {
                let pname = blk.labels.first().map(String::as_str).unwrap_or(blk.kind.as_str());
                let details = blk
                    .attrs
                    .iter()
                    .take(4)
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                provider_rows.push(vec![
                    cell(blk.kind.as_str(), ValueKind::String),
                    cell(pname, ValueKind::String),
                    cell(if details.is_empty() { "—" } else { details.as_str() }, ValueKind::String),
                ]);
            }
            "variable" | "output" => {
                let name = blk.labels.first().map(String::as_str).unwrap_or("—");
                let typ = blk.attrs.get("type").map(String::as_str).unwrap_or("—");
                let def_or_val = blk
                    .attrs
                    .get("default")
                    .or_else(|| blk.attrs.get("value"))
                    .map(String::as_str)
                    .unwrap_or("—");
                let desc = blk.attrs.get("description").map(String::as_str).unwrap_or("—");
                var_out_rows.push(vec![
                    cell(blk.kind.as_str(), ValueKind::String),
                    cell(name, ValueKind::String),
                    cell(typ, ValueKind::String),
                    cell(def_or_val, ValueKind::String),
                    cell(desc, ValueKind::String),
                ]);
            }
            _ => {}
        }
    }

    for (k, v) in &top_attrs {
        if fields.len() < 950 {
            let _ = push(&mut fields, &format!("/{k}"), k, v.clone());
        }
        var_out_rows.push(vec![
            cell("tfvar", ValueKind::String),
            cell(k, ValueKind::String),
            cell("—", ValueKind::String),
            cell(v, ValueKind::String),
            cell("—", ValueKind::String),
        ]);
    }

    if !provider_rows.is_empty() {
        blocks.push(PreviewBlock::Table {
            title: Some("Providers & Terraform Settings".into()),
            depth: 0,
            headers: vec!["Block".into(), "Name".into(), "Attributes".into()],
            rows: provider_rows,
        });
    }
    if !resource_rows.is_empty() {
        blocks.push(PreviewBlock::Table {
            title: Some("Resources / Data / Modules".into()),
            depth: 0,
            headers: vec!["Kind".into(), "Type / Source".into(), "Name".into(), "Key Attributes".into()],
            rows: resource_rows,
        });
    }
    if !var_out_rows.is_empty() {
        blocks.push(PreviewBlock::Table {
            title: Some(if is_tfvars { "Terraform Variables (.tfvars)" } else { "Variables & Outputs" }.into()),
            depth: 0,
            headers: vec!["Kind".into(), "Name".into(), "Type".into(), "Default / Value".into(), "Description".into()],
            rows: var_out_rows,
        });
    }

    let summary = summarize_blocks(
        byte_size,
        fields.len(),
        &blocks,
        Some(if is_tfvars { "Terraform Vars (HCL)" } else { "Terraform HCL" }.into()),
        warnings,
    );
    Ok((fields, summary, blocks))
}
