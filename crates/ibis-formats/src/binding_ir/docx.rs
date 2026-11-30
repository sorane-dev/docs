// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Bidirectional DOCX / Markdown (`FlowDocument`) engine for [`BindingSpec`]:
//! - `extract_flow`: `FlowDocument` -> [`DocumentPayload`] with provenance & diagnostics
//! - `plan_apply_flow`: [`DocumentPayload`] -> [`DiffPlan`] with multi-anchor projection, `maxChars`, and `preview_id`
//! - `build_flow_apply_commands`: [`DiffPlan`] -> reverse-ordered `Vec<Command>` (1-Undo safe)

use std::collections::{BTreeMap, BTreeSet};

use ibis_doc_model::flow_command::{FlowCommand, FlowPos, all_paragraphs};
use ibis_doc_model::{Command, FlowDocument, FlowRunKind, FormFieldKind};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::form_assist::{FlowFormFieldKind, FlowFormTarget, discover_flow_form_targets, parse_date_ymd};

use super::pdf::format_scalar_for_text;
use super::{
    Anchor, BindingNode, BindingSpec, Codec, Diagnostic, DiagnosticKind, DiffPlan,
    DocumentPayload, FieldBinding, FieldPlanStatus, PlannedField, Provenance, TrustLevel,
    count_display_graphemes, json_get_path, json_set_path,
};

fn normalize_sdt_tag(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed.strip_prefix("ibis.form.").unwrap_or(trimmed)
}

fn anchor_matches_target(anchor: &Anchor, target: &FlowFormTarget) -> bool {
    match anchor {
        Anchor::DocxSdt(tag) => {
            let norm = normalize_sdt_tag(tag);
            target.id.eq_ignore_ascii_case(norm) || target.label.eq_ignore_ascii_case(norm)
        }
        Anchor::TemplateMarker(id) => {
            let norm = normalize_sdt_tag(id);
            target.id.eq_ignore_ascii_case(norm)
        }
        _ => false,
    }
}

fn find_matching_targets<'a>(
    targets: &'a [FlowFormTarget],
    anchors: &[Anchor],
) -> Vec<&'a FlowFormTarget> {
    targets
        .iter()
        .filter(|t| anchors.iter().any(|a| anchor_matches_target(a, t)))
        .collect()
}

fn flow_snapshot_hash(doc: &FlowDocument) -> String {
    let mut h = Sha256::new();
    h.update(b"sorane-binding-ir-flow-v1");
    for para in all_paragraphs(doc) {
        h.update(para.id.to_le_bytes());
        for run in &para.runs {
            match &run.kind {
                FlowRunKind::Text(t) | FlowRunKind::PlainText { text: t, .. } => {
                    h.update(t.as_bytes());
                }
                FlowRunKind::DatePicker { text, .. } => h.update(text.as_bytes()),
                FlowRunKind::CheckBox { checked, .. } => h.update([u8::from(*checked)]),
                FlowRunKind::DropDownList { selected, .. } => {
                    h.update((*selected as u64).to_le_bytes());
                }
                FlowRunKind::FormField(ff) => {
                    if let FormFieldKind::TextInput { value, .. } = &ff.kind {
                        h.update(value.as_bytes());
                    }
                }
                _ => {}
            }
        }
    }
    format!("{:x}", h.finalize())
}

// ---------------------------------------------------------------------------
// 1. Extract (FlowDocument -> DocumentPayload)
// ---------------------------------------------------------------------------

/// Extracts structured JSON + provenance from tagged controls in a [`FlowDocument`].
pub fn extract_flow(
    doc: &FlowDocument,
    source_id: &str,
    source_sha256: &str,
    spec: &BindingSpec,
) -> DocumentPayload {
    let targets = discover_flow_form_targets(doc);
    let mut data = Value::Object(Map::new());
    let mut provenance = BTreeMap::new();
    let mut diagnostics = Vec::new();

    for node in &spec.nodes {
        if let BindingNode::Field(f) = node {
            extract_flow_field(
                &targets,
                source_id,
                source_sha256,
                f,
                &mut data,
                &mut provenance,
                &mut diagnostics,
            );
        }
    }

    DocumentPayload {
        spec_id: spec.id.clone(),
        data,
        provenance,
        diagnostics,
    }
}

fn extract_flow_field(
    targets: &[FlowFormTarget],
    source_id: &str,
    source_sha256: &str,
    f: &FieldBinding,
    data: &mut Value,
    provenance: &mut BTreeMap<String, Provenance>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if let Codec::Constant { value } = &f.codec {
        json_set_path(data, &f.path, Value::String(value.clone()));
        return;
    }

    let matched = find_matching_targets(targets, &f.anchors);
    let first_non_empty = matched
        .iter()
        .find(|t| !t.is_empty_or_placeholder && !t.current_display.trim().is_empty());

    let Some(target) = first_non_empty else {
        if f.constraints.required {
            diagnostics.push(Diagnostic {
                path: f.path.clone(),
                label: f.label.clone(),
                kind: DiagnosticKind::MissingRequired,
                message: format!("必須文書欄「{}」が未入力です", f.label),
            });
        }
        return;
    };

    let raw = target.current_display.trim();
    let parsed = match &f.codec {
        Codec::Text { .. } => Ok(Value::String(raw.to_string())),
        Codec::Integer => raw
            .replace(',', "")
            .parse::<i64>()
            .map(|n| json!(n))
            .map_err(|_| format!("整数として解釈できません: '{raw}'")),
        Codec::Bool => Ok(Value::Bool(matches!(raw, "☑" | "true" | "1"))),
        Codec::DateIso | Codec::DateJa => parse_date_ymd(raw)
            .map(|d| Value::String(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)))
            .ok_or_else(|| format!("日付を解釈できません: '{raw}'")),
        Codec::CodeMap { map, fallback_raw } => map
            .get(raw)
            .cloned()
            .or_else(|| fallback_raw.then(|| raw.to_string()))
            .map(Value::String)
            .ok_or_else(|| format!("未対応のコード: '{raw}'")),
        _ => Ok(Value::String(raw.to_string())),
    };

    match parsed {
        Ok(val) => {
            json_set_path(data, &f.path, val);
            provenance.insert(
                f.path.clone(),
                Provenance {
                    source_id: source_id.to_string(),
                    source_sha256: source_sha256.to_string(),
                    anchor: format!(
                        "docx:{} ({} occurrence(s))",
                        target.id,
                        matched.len()
                    ),
                    trust: TrustLevel::Extracted,
                },
            );
        }
        Err(msg) => {
            diagnostics.push(Diagnostic {
                path: f.path.clone(),
                label: f.label.clone(),
                kind: DiagnosticKind::InvalidValue,
                message: format!("「{}」: {msg}", f.label),
            });
        }
    }
}

// ---------------------------------------------------------------------------
// 2. Plan & Apply (DocumentPayload -> DiffPlan -> FlowCommands)
// ---------------------------------------------------------------------------

/// Evaluates how `payload` projects onto a [`FlowDocument`], including multi-occurrence anchors.
pub fn plan_apply_flow(
    doc: &FlowDocument,
    spec: &BindingSpec,
    payload: &DocumentPayload,
) -> DiffPlan {
    let targets = discover_flow_form_targets(doc);
    let mut fields = Vec::new();
    let mut diagnostics = Vec::new();

    for node in &spec.nodes {
        let BindingNode::Field(f) = node else {
            continue;
        };
        if matches!(f.codec, Codec::Constant { .. }) {
            continue;
        }

        let matched = find_matching_targets(&targets, &f.anchors);
        let summary = if matched.is_empty() {
            f.anchors
                .iter()
                .map(Anchor::summary)
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            format!("docx:{} ×{}", matched[0].id, matched.len())
        };
        let provenance = payload.provenance.get(&f.path).cloned();

        let Some(raw_val) = json_get_path(&payload.data, &f.path) else {
            if f.constraints.required {
                diagnostics.push(Diagnostic {
                    path: f.path.clone(),
                    label: f.label.clone(),
                    kind: DiagnosticKind::MissingRequired,
                    message: format!("必須項目「{}」の入力値がありません", f.label),
                });
            }
            fields.push(PlannedField {
                path: f.path.clone(),
                label: f.label.clone(),
                anchor_summary: summary,
                current_display: String::new(),
                proposed_display: None,
                proposed_value: None,
                provenance,
                status: FieldPlanStatus::MissingSource,
                char_count: 0,
                max_chars: f.constraints.max_chars,
                cell_edits: Vec::new(),
                text_edits: Vec::new(),
            });
            continue;
        };

        let formatted = match format_scalar_for_text(f, raw_val) {
            Ok(s) => s,
            Err(msg) => {
                diagnostics.push(Diagnostic {
                    path: f.path.clone(),
                    label: f.label.clone(),
                    kind: DiagnosticKind::InvalidValue,
                    message: format!("「{}」: {msg}", f.label),
                });
                fields.push(PlannedField {
                    path: f.path.clone(),
                    label: f.label.clone(),
                    anchor_summary: summary,
                    current_display: String::new(),
                    proposed_display: None,
                    proposed_value: Some(raw_val.clone()),
                    provenance,
                    status: FieldPlanStatus::InvalidValue,
                    char_count: 0,
                    max_chars: f.constraints.max_chars,
                    cell_edits: Vec::new(),
                    text_edits: Vec::new(),
                });
                continue;
            }
        };

        let char_count = count_display_graphemes(&formatted);
        let target_max = matched
            .iter()
            .filter_map(|t| t.max_chars)
            .min();
        let effective_max = match (f.constraints.max_chars, target_max) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if let Some(max) = effective_max
            && char_count > max
        {
            diagnostics.push(Diagnostic {
                path: f.path.clone(),
                label: f.label.clone(),
                kind: DiagnosticKind::TooLong {
                    chars: char_count,
                    max,
                },
                message: format!(
                    "文書欄「{}」が字数上限({max})を超過しています({char_count}文字)",
                    f.label
                ),
            });
            fields.push(PlannedField {
                path: f.path.clone(),
                label: f.label.clone(),
                anchor_summary: summary,
                current_display: String::new(),
                proposed_display: Some(formatted),
                proposed_value: Some(raw_val.clone()),
                provenance,
                status: FieldPlanStatus::Overflow,
                char_count,
                max_chars: effective_max,
                cell_edits: Vec::new(),
                text_edits: Vec::new(),
            });
            continue;
        }

        let blocked = matched.is_empty() || matched.iter().any(|t| t.locked);
        let occupied = matched
            .iter()
            .any(|t| !t.is_empty_or_placeholder && !t.current_display.trim().is_empty());
        let current_display = matched
            .iter()
            .find(|t| !t.is_empty_or_placeholder && !t.current_display.trim().is_empty())
            .map(|t| t.current_display.clone())
            .unwrap_or_default();

        let status = if blocked {
            diagnostics.push(Diagnostic {
                path: f.path.clone(),
                label: f.label.clone(),
                kind: DiagnosticKind::BlockedTarget,
                message: format!("文書欄「{}」({summary})が見つからないかロックされています", f.label),
            });
            FieldPlanStatus::BlockedTarget
        } else if occupied {
            FieldPlanStatus::Occupied
        } else {
            FieldPlanStatus::Ready
        };

        let text_edits = if blocked {
            Vec::new()
        } else {
            vec![(f.path.clone(), formatted.clone())]
        };

        fields.push(PlannedField {
            path: f.path.clone(),
            label: f.label.clone(),
            anchor_summary: summary,
            current_display,
            proposed_display: Some(formatted),
            proposed_value: Some(raw_val.clone()),
            provenance,
            status,
            char_count,
            max_chars: effective_max,
            cell_edits: Vec::new(),
            text_edits,
        });
    }

    let ready_count = fields
        .iter()
        .filter(|f| f.status == FieldPlanStatus::Ready)
        .count();
    let occupied_count = fields
        .iter()
        .filter(|f| f.status == FieldPlanStatus::Occupied)
        .count();
    let blocked_count = fields
        .iter()
        .filter(|f| f.status == FieldPlanStatus::BlockedTarget)
        .count();
    let overflow_count = diagnostics
        .iter()
        .filter(|d| matches!(d.kind, DiagnosticKind::TooLong { .. }))
        .count();

    let preview_id = compute_flow_preview_id(doc, spec, &fields, &diagnostics);

    DiffPlan {
        spec_id: spec.id.clone(),
        preview_id,
        fields,
        diagnostics,
        ready_count,
        occupied_count,
        blocked_count,
        overflow_count,
    }
}

fn compute_flow_preview_id(
    doc: &FlowDocument,
    spec: &BindingSpec,
    fields: &[PlannedField],
    diagnostics: &[Diagnostic],
) -> String {
    let mut h = Sha256::new();
    h.update(b"sorane-binding-ir-flow-plan-v1");
    h.update(flow_snapshot_hash(doc).as_bytes());
    h.update(spec.id.as_bytes());
    h.update(spec.version.as_bytes());
    if let Ok(jf) = serde_json::to_vec(fields) {
        h.update(&jf);
    }
    if let Ok(jd) = serde_json::to_vec(diagnostics) {
        h.update(&jd);
    }
    format!("{:x}", h.finalize())
}

/// Converts approved fields in a [`DiffPlan`] into reverse-ordered `FlowCommand`s so offsets remain stable.
pub fn build_flow_apply_commands(
    doc: &FlowDocument,
    spec: &BindingSpec,
    plan: &DiffPlan,
    selected_paths: Option<&BTreeSet<String>>,
    allow_overwrite: bool,
) -> Result<(Vec<Command>, usize), String> {
    if plan.has_blocking_diagnostics() {
        let first = &plan.diagnostics[0];
        return Err(format!(
            "Flow plan has blocking diagnostic ({}): {}",
            first.path, first.message
        ));
    }
    let current_preview = compute_flow_preview_id(doc, spec, &plan.fields, &plan.diagnostics);
    if current_preview != plan.preview_id {
        return Err("Document changed since preview; regenerate DiffPlan before applying".into());
    }

    let targets = discover_flow_form_targets(doc);
    let mut field_anchors: BTreeMap<&str, &[Anchor]> = BTreeMap::new();
    for node in &spec.nodes {
        if let BindingNode::Field(f) = node {
            field_anchors.insert(f.path.as_str(), f.anchors.as_slice());
        }
    }

    // Collect (discovery_idx, target, display_text, raw_iso_date_opt) for every matched occurrence.
    let mut pending: Vec<(usize, &FlowFormTarget, String, Option<String>)> = Vec::new();
    let mut applied_fields = 0usize;

    for pf in &plan.fields {
        if let Some(sel) = selected_paths
            && !sel.contains(&pf.path)
        {
            continue;
        }
        let allowed = pf.status == FieldPlanStatus::Ready
            || (allow_overwrite && pf.status == FieldPlanStatus::Occupied);
        if !allowed {
            continue;
        }
        let Some(display) = pf.proposed_display.as_ref() else {
            continue;
        };
        let Some(anchors) = field_anchors.get(pf.path.as_str()) else {
            continue;
        };
        let matched: Vec<(usize, &FlowFormTarget)> = targets
            .iter()
            .enumerate()
            .filter(|(_, t)| anchors.iter().any(|a| anchor_matches_target(a, t)))
            .collect();
        if matched.is_empty() {
            continue;
        }
        let raw_str = pf
            .proposed_value
            .as_ref()
            .and_then(|v| v.as_str().map(str::to_string));
        for (idx, target) in matched {
            pending.push((idx, target, display.clone(), raw_str.clone()));
        }
        applied_fields += 1;
    }

    // Apply in reverse paragraph/offset/discovery order so replacements never shift earlier positions.
    pending.sort_by(|a, b| {
        b.1.pos
            .para
            .cmp(&a.1.pos.para)
            .then_with(|| b.1.pos.offset.cmp(&a.1.pos.offset))
            .then_with(|| b.0.cmp(&a.0))
    });

    let mut cmds = Vec::new();
    for (_, target, display_text, raw_str) in pending {
        match &target.kind {
            FlowFormFieldKind::ContentControlText { .. } => {
                cmds.push(Command::Flow(FlowCommand::SetContentControlText {
                    at: target.pos,
                    text: display_text,
                    placeholder: false,
                }));
            }
            FlowFormFieldKind::DatePicker { .. } => {
                let raw = raw_str.as_deref().unwrap_or(&display_text);
                let full_date = parse_date_ymd(raw)
                    .map(|d| format!("{:04}-{:02}-{:02}T00:00:00Z", d.year, d.month, d.day))
                    .unwrap_or_else(|| display_text.clone());
                cmds.push(Command::Flow(FlowCommand::SetDatePickerDate {
                    at: target.pos,
                    full_date,
                    text: display_text,
                }));
            }
            FlowFormFieldKind::CheckBox { checked } => {
                let desired = display_text.starts_with('☑') || display_text.eq_ignore_ascii_case("true");
                if desired != *checked {
                    cmds.push(Command::Flow(FlowCommand::ToggleCheckBox {
                        at: target.pos,
                    }));
                }
            }
            FlowFormFieldKind::DropDownList { items, .. } => {
                let needle = display_text.trim().to_ascii_lowercase();
                if let Some(index) = items.iter().position(|(disp, val)| {
                    disp.trim().to_ascii_lowercase() == needle
                        || val.trim().to_ascii_lowercase() == needle
                }) {
                    cmds.push(Command::Flow(FlowCommand::SelectDropDownItem {
                        at: target.pos,
                        index,
                    }));
                }
            }
            FlowFormFieldKind::LegacyTextInput => {
                cmds.push(Command::Flow(FlowCommand::SetFormFieldText {
                    at: target.pos,
                    text: display_text,
                }));
            }
            FlowFormFieldKind::TextPlaceholder { end_offset } => {
                let to = FlowPos::new(target.pos.para, *end_offset);
                cmds.push(Command::Flow(FlowCommand::Delete {
                    from: target.pos,
                    to,
                }));
                cmds.push(Command::Flow(FlowCommand::InsertText {
                    at: target.pos,
                    text: display_text,
                    format: None,
                }));
            }
        }
    }

    if cmds.is_empty() {
        return Err("No applicable DOCX fields selected".into());
    }
    Ok((cmds, applied_fields))
}
