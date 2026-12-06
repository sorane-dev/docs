// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::BTreeMap;

use ibis_doc_model::Command;
use serde_json::Value;

use super::date::{format_date_ja, parse_date_ymd};
use super::mapping::{
    FormField, FormSourceRef, FormTarget, FormValueType, HEURISTIC_LABEL_RULES,
};
use super::profile::{VaultCredentialSummary, VaultProfile};
use super::sheet_eval::{
    FieldProvenance, FieldStatus, FormEvaluation, FormFieldPlan, resolve_field_source,
    value_as_display_string,
};

// ---------------------------------------------------------------------------
// 8. Unified DOCX & Markdown (`FlowDocument`) Form Assist (Phase 3)
// ---------------------------------------------------------------------------

/// Kind of form target discovered inside an open DOCX or Markdown [`ibis_doc_model::FlowDocument`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlowFormFieldKind {
    /// Word `w:sdt` plain-text or rich-text content control (including Markdown `{{form:<id>}}`).
    ContentControlText {
        /// True when the control tag starts with `ibis.form.` (e.g. imported from Markdown `{{form:<id>}}`).
        is_ibis_form_tag: bool,
    },
    /// Word `w:sdt` date picker content control.
    DatePicker { date_format: String },
    /// Word `w:sdt` checkbox content control.
    CheckBox { checked: bool },
    /// Word `w:sdt` dropdown list / combo box content control (`(display, value)` items).
    DropDownList {
        items: Vec<(String, String)>,
        selected: usize,
    },
    /// Legacy Word `FORMTEXT` field (`w:ffData`).
    LegacyTextInput,
    /// Literal `{{form:<id>}}` placeholder inside a plain text run (if not yet converted to a control).
    TextPlaceholder {
        /// End character offset within the paragraph (exclusive).
        end_offset: usize,
    },
}

/// A single form field target discovered in a [`ibis_doc_model::FlowDocument`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowFormTarget {
    pub id: String,
    pub label: String,
    pub pos: ibis_doc_model::FlowPos,
    pub kind: FlowFormFieldKind,
    pub current_display: String,
    pub is_empty_or_placeholder: bool,
    pub locked: bool,
    pub max_chars: Option<usize>,
}

pub(super) fn normalize_form_field_key(raw: &str) -> String {
    let trimmed = raw.trim();
    for prefix in ["ibis.form.", "claim.", "sd.", "form."] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim().to_string();
        }
    }
    // Strip XFA / AcroForm hierarchical index wrappers like `form1[0].Page1[0].company_name[0]`
    if let Some(last) = trimmed.rsplit('.').next()
        && trimmed.contains('[')
    {
        let stripped = last.split('[').next().unwrap_or(last).trim();
        if !stripped.is_empty() {
            return stripped.to_string();
        }
    }
    trimmed.to_string()
}

pub(super) fn heuristic_key_for_label_or_id(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    HEURISTIC_LABEL_RULES
        .iter()
        .find(|(patterns, _, _, _)| {
            patterns
                .iter()
                .any(|pat| trimmed.contains(pat) || lower.contains(pat))
        })
        .map(|(_, field_id, _, _)| *field_id)
}

pub(super) fn resolve_multi_format_value(
    field_id: &str,
    label: &str,
    profiles: &[&VaultProfile],
    credentials: &[&VaultCredentialSummary],
    extracted_sources: &[&crate::binding_ir::VaultExtractedSource],
    today_ymd: Option<&str>,
) -> Option<(Value, FieldProvenance)> {
    let mut keys = Vec::new();
    let norm = normalize_form_field_key(field_id);
    if !norm.is_empty() {
        keys.push(norm.clone());
    }
    if let Some(h) = heuristic_key_for_label_or_id(&norm)
        && !keys.iter().any(|k| k == h)
    {
        keys.push(h.to_string());
    }
    if let Some(h) = heuristic_key_for_label_or_id(label)
        && !keys.iter().any(|k| k == h)
    {
        keys.push(h.to_string());
    }

    let sources: Vec<FormSourceRef> = keys.into_iter().map(FormSourceRef::Any).collect();
    let default = if sources.iter().any(|s| match s {
        FormSourceRef::Any(k) => k == "document.date" || k == "date" || k == "issue_date",
        _ => false,
    }) {
        Some("today".to_string())
    } else {
        None
    };

    let synthetic = FormField {
        id: field_id.to_string(),
        label: label.to_string(),
        target: FormTarget::Cell("A1".to_string()),
        sources,
        value_type: FormValueType::Text,
        required: false,
        max_chars: None,
        default,
    };
    resolve_field_source(&synthetic, profiles, credentials, extracted_sources, today_ymd)
}

pub(super) fn format_flow_value_for_target(target: &FlowFormTarget, raw: &Value) -> Result<String, String> {
    let s = value_as_display_string(raw).ok_or_else(|| "unsupported value".to_string())?;
    match &target.kind {
        FlowFormFieldKind::DatePicker { date_format } => {
            if let Some(d) = parse_date_ymd(&s) {
                let want_ja = date_format.contains('g')
                    || date_format.contains('e')
                    || date_format.contains('年')
                    || target.label.contains("和暦");
                if want_ja {
                    Ok(format_date_ja(d))
                } else {
                    Ok(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day))
                }
            } else {
                Ok(s)
            }
        }
        FlowFormFieldKind::CheckBox { .. } => {
            let b = raw
                .as_bool()
                .or_else(|| match s.trim().to_ascii_lowercase().as_str() {
                    "true" | "1" | "yes" | "on" | "はい" | "有" | "☑" => Some(true),
                    "false" | "0" | "no" | "off" | "いいえ" | "無" | "□" => Some(false),
                    _ => None,
                })
                .ok_or_else(|| "invalid boolean".to_string())?;
            Ok(if b { "☑ (true)" } else { "☐ (false)" }.to_string())
        }
        FlowFormFieldKind::DropDownList { items, .. } => {
            let needle = s.trim().to_ascii_lowercase();
            items
                .iter()
                .find(|(disp, val)| {
                    disp.trim().to_ascii_lowercase() == needle
                        || val.trim().to_ascii_lowercase() == needle
                })
                .map(|(disp, _)| disp.clone())
                .ok_or_else(|| format!("dropdown option not found: {s}"))
        }
        _ => Ok(s),
    }
}

/// Discovers all DOCX content controls, legacy Word form fields, and `{{form:<id>}}` placeholders
/// across body paragraphs and tables in a [`ibis_doc_model::FlowDocument`].
pub fn discover_flow_form_targets(doc: &ibis_doc_model::FlowDocument) -> Vec<FlowFormTarget> {
    use ibis_doc_model::flow::{FlowRunKind, FormFieldKind};
    use ibis_doc_model::flow_command::{FlowPos, all_paragraphs};

    let mut targets = Vec::new();
    for para in all_paragraphs(doc) {
        let mut offset = 0usize;
        for run in &para.runs {
            let pos = FlowPos::new(para.id, offset);
            let ctrl = run.control.as_deref();
            let locked = ctrl.is_some_and(|c| c.lock.keeps_content());
            let ctrl_tag = ctrl.map(|c| c.tag.trim()).unwrap_or("");
            let ctrl_title = ctrl.map(|c| c.title.trim()).unwrap_or("");

            match &run.kind {
                FlowRunKind::PlainText { text, placeholder }
                | FlowRunKind::RichText { text, placeholder } => {
                    let is_ibis_form_tag = ctrl_tag.starts_with(crate::form_template::PREFIX);
                    let raw_id = if !ctrl_tag.is_empty() {
                        ctrl_tag
                    } else if !ctrl_title.is_empty() {
                        ctrl_title
                    } else {
                        ""
                    };
                    if !raw_id.is_empty() {
                        let id = normalize_form_field_key(raw_id);
                        let label = if !ctrl_title.is_empty() {
                            ctrl_title.to_string()
                        } else {
                            id.clone()
                        };
                        let trimmed = text.trim();
                        let is_empty = *placeholder
                            || trimmed.is_empty()
                            || trimmed == "…"
                            || trimmed == "...";
                        targets.push(FlowFormTarget {
                            id,
                            label,
                            pos,
                            kind: FlowFormFieldKind::ContentControlText { is_ibis_form_tag },
                            current_display: if is_empty {
                                String::new()
                            } else {
                                text.clone()
                            },
                            is_empty_or_placeholder: is_empty,
                            locked,
                            max_chars: None,
                        });
                    }
                }
                FlowRunKind::DatePicker {
                    full_date,
                    date_format,
                    text,
                } => {
                    let raw_id = if !ctrl_tag.is_empty() {
                        ctrl_tag
                    } else if !ctrl_title.is_empty() {
                        ctrl_title
                    } else {
                        "document.date"
                    };
                    let id = normalize_form_field_key(raw_id);
                    let label = if !ctrl_title.is_empty() {
                        ctrl_title.to_string()
                    } else {
                        id.clone()
                    };
                    let is_empty = full_date.trim().is_empty() && text.trim().is_empty();
                    targets.push(FlowFormTarget {
                        id,
                        label,
                        pos,
                        kind: FlowFormFieldKind::DatePicker {
                            date_format: date_format.clone(),
                        },
                        current_display: if text.trim().is_empty() {
                            full_date.clone()
                        } else {
                            text.clone()
                        },
                        is_empty_or_placeholder: is_empty,
                        locked,
                        max_chars: None,
                    });
                }
                FlowRunKind::CheckBox { checked, .. } => {
                    let raw_id = if !ctrl_tag.is_empty() {
                        ctrl_tag
                    } else {
                        ctrl_title
                    };
                    if !raw_id.is_empty() {
                        let id = normalize_form_field_key(raw_id);
                        let label = if !ctrl_title.is_empty() {
                            ctrl_title.to_string()
                        } else {
                            id.clone()
                        };
                        targets.push(FlowFormTarget {
                            id,
                            label,
                            pos,
                            kind: FlowFormFieldKind::CheckBox { checked: *checked },
                            current_display: if *checked { "☑" } else { "☐" }.to_string(),
                            is_empty_or_placeholder: !*checked,
                            locked,
                            max_chars: None,
                        });
                    }
                }
                FlowRunKind::DropDownList {
                    items, selected, ..
                } => {
                    let raw_id = if !ctrl_tag.is_empty() {
                        ctrl_tag
                    } else {
                        ctrl_title
                    };
                    if !raw_id.is_empty() {
                        let id = normalize_form_field_key(raw_id);
                        let label = if !ctrl_title.is_empty() {
                            ctrl_title.to_string()
                        } else {
                            id.clone()
                        };
                        let current = items
                            .get(*selected)
                            .map(|(d, _)| d.clone())
                            .unwrap_or_default();
                        targets.push(FlowFormTarget {
                            id,
                            label,
                            pos,
                            kind: FlowFormFieldKind::DropDownList {
                                items: items.clone(),
                                selected: *selected,
                            },
                            current_display: current.clone(),
                            is_empty_or_placeholder: current.trim().is_empty() || *selected == 0,
                            locked,
                            max_chars: None,
                        });
                    }
                }
                FlowRunKind::FormField(ff) => {
                    if let FormFieldKind::TextInput {
                        value, max_length, ..
                    } = &ff.kind
                    {
                        let raw_id = ff.name.trim();
                        if !raw_id.is_empty() {
                            let id = normalize_form_field_key(raw_id);
                            let is_empty = value.trim().is_empty();
                            targets.push(FlowFormTarget {
                                id: id.clone(),
                                label: raw_id.to_string(),
                                pos,
                                kind: FlowFormFieldKind::LegacyTextInput,
                                current_display: value.clone(),
                                is_empty_or_placeholder: is_empty,
                                locked: !ff.enabled,
                                max_chars: (*max_length > 0).then_some(*max_length),
                            });
                        }
                    }
                }
                FlowRunKind::Text(text) if text.contains("{{form:") => {
                    let mut search_byte = 0usize;
                    while let Some(rel) = text[search_byte..].find("{{form:") {
                        let start_byte = search_byte + rel;
                        let after = &text[start_byte + "{{form:".len()..];
                        let Some(close_rel) = after.find("}}") else {
                            break;
                        };
                        let raw_id = after[..close_rel].trim();
                        let end_byte = start_byte + "{{form:".len() + close_rel + "}}".len();
                        if crate::form_template::valid_field_id(raw_id) {
                            let start_chars = text[..start_byte].chars().count();
                            let end_chars = text[..end_byte].chars().count();
                            let id = normalize_form_field_key(raw_id);
                            targets.push(FlowFormTarget {
                                id: id.clone(),
                                label: id,
                                pos: FlowPos::new(para.id, offset + start_chars),
                                kind: FlowFormFieldKind::TextPlaceholder {
                                    end_offset: offset + end_chars,
                                },
                                current_display: String::new(),
                                is_empty_or_placeholder: true,
                                locked: false,
                                max_chars: None,
                            });
                        }
                        search_byte = end_byte;
                    }
                }
                _ => {}
            }

            offset += run.len();
        }
    }
    targets
}

/// Evaluates all discovered DOCX / Markdown form targets against Vault profiles and VCs.
pub fn evaluate_flow_form(
    doc: &ibis_doc_model::FlowDocument,
    profiles: &[&VaultProfile],
    credentials: &[&VaultCredentialSummary],
    today_ymd: Option<&str>,
) -> (Vec<FlowFormTarget>, FormEvaluation) {
    evaluate_flow_form_with_sources(doc, profiles, credentials, &[], today_ymd)
}

/// Evaluates all discovered DOCX / Markdown form targets against Vault profiles, VCs, and
/// Binding IR extracted documents.
pub fn evaluate_flow_form_with_sources(
    doc: &ibis_doc_model::FlowDocument,
    profiles: &[&VaultProfile],
    credentials: &[&VaultCredentialSummary],
    extracted_sources: &[&crate::binding_ir::VaultExtractedSource],
    today_ymd: Option<&str>,
) -> (Vec<FlowFormTarget>, FormEvaluation) {
    let targets = discover_flow_form_targets(doc);
    let mut plans = Vec::with_capacity(targets.len());
    let mut ready_count = 0usize;
    let mut occupied_count = 0usize;
    let mut vc_backed_count = 0usize;
    let mut extracted_backed_count = 0usize;
    let mut overflow_count = 0usize;

    for target in &targets {
        let target_summary = match &target.kind {
            FlowFormFieldKind::ContentControlText {
                is_ibis_form_tag: true,
            } => format!("form:{}", target.id),
            FlowFormFieldKind::ContentControlText { .. } => "テキスト欄".to_string(),
            FlowFormFieldKind::DatePicker { .. } => "日付選択".to_string(),
            FlowFormFieldKind::CheckBox { .. } => "チェックボックス".to_string(),
            FlowFormFieldKind::DropDownList { .. } => "ドロップダウン".to_string(),
            FlowFormFieldKind::LegacyTextInput => "フォーム入力".to_string(),
            FlowFormFieldKind::TextPlaceholder { .. } => format!("{{{{form:{}}}}}", target.id),
        };

        let source_hit = resolve_multi_format_value(
            &target.id,
            &target.label,
            profiles,
            credentials,
            extracted_sources,
            today_ymd,
        );
        let (proposed_raw, provenance) = match source_hit {
            Some((v, prov)) => (Some(v), Some(prov)),
            None => (None, None),
        };

        let (status, proposed_display) = if target.locked {
            (FieldStatus::BlockedTarget, None)
        } else if let Some(ref raw) = proposed_raw {
            match format_flow_value_for_target(target, raw) {
                Ok(disp) => {
                    if target.is_empty_or_placeholder {
                        (FieldStatus::Ready, Some(disp))
                    } else {
                        (FieldStatus::Occupied, Some(disp))
                    }
                }
                Err(_) => (FieldStatus::UnsupportedValue, value_as_display_string(raw)),
            }
        } else {
            (FieldStatus::MissingSource, None)
        };

        let effective = proposed_display
            .as_deref()
            .filter(|_| matches!(status, FieldStatus::Ready | FieldStatus::Occupied))
            .unwrap_or(&target.current_display);
        let char_count = effective.chars().count();
        let exceeds_max_chars = target.max_chars.is_some_and(|limit| char_count > limit);

        if status == FieldStatus::Ready {
            ready_count += 1;
        }
        if status == FieldStatus::Occupied {
            occupied_count += 1;
        }
        if matches!(provenance, Some(FieldProvenance::Credential { .. }))
            && matches!(status, FieldStatus::Ready | FieldStatus::Occupied)
        {
            vc_backed_count += 1;
        }
        if matches!(provenance, Some(FieldProvenance::ExtractedDocument { .. }))
            && matches!(status, FieldStatus::Ready | FieldStatus::Occupied)
        {
            extracted_backed_count += 1;
        }
        if exceeds_max_chars {
            overflow_count += 1;
        }

        plans.push(FormFieldPlan {
            id: target.id.clone(),
            label: target.label.clone(),
            target_summary,
            current_display: target.current_display.clone(),
            proposed_display,
            proposed_raw,
            provenance,
            status,
            required: false,
            max_chars: target.max_chars,
            char_count,
            exceeds_max_chars,
        });
    }

    (
        targets,
        FormEvaluation {
            fields: plans,
            ready_count,
            occupied_count,
            vc_backed_count,
            extracted_backed_count,
            missing_required_count: 0,
            overflow_count,
        },
    )
}

fn flatten_block_form_controls(
    blocks: &mut [ibis_doc_model::flow::Block],
    replacements: &BTreeMap<(u32, usize), String>,
    placeholder_replacements: &BTreeMap<(u32, usize, usize), String>,
    applied: &mut usize,
) {
    use ibis_doc_model::flow::{Block, FlowRunKind};
    for block in blocks {
        match block {
            Block::Paragraph(para) => {
                let mut offset = 0usize;
                for run in &mut para.runs {
                    let run_len = run.len();
                    if let Some(new_text) = replacements.get(&(para.id, offset)) {
                        run.kind = FlowRunKind::Text(new_text.clone());
                        run.control = None;
                        *applied += 1;
                    } else if let FlowRunKind::Text(text) = &mut run.kind {
                        let matching: Vec<(usize, usize, String)> = placeholder_replacements
                            .iter()
                            .filter(|&(&(pid, start, end), _)| {
                                pid == para.id && start >= offset && end <= offset + run_len
                            })
                            .map(|(&(_, start, end), val)| (start - offset, end - offset, val.clone()))
                            .collect();
                        if !matching.is_empty() {
                            let mut chars: Vec<char> = text.chars().collect();
                            for (start_c, end_c, val) in matching.into_iter().rev() {
                                if end_c <= chars.len() && start_c <= end_c {
                                    chars.splice(start_c..end_c, val.chars());
                                    *applied += 1;
                                }
                            }
                            *text = chars.into_iter().collect();
                        }
                    }
                    offset += run_len;
                }
            }
            Block::Table(table) => {
                for row in &mut table.rows {
                    for cell in &mut row.cells {
                        flatten_block_form_controls(
                            &mut cell.blocks,
                            replacements,
                            placeholder_replacements,
                            applied,
                        );
                    }
                }
            }
        }
    }
}

/// Builds undoable `Command::Flow(...)` edits for all eligible fields in a DOCX or Markdown document.
///
/// When `flatten_markdown_controls` is `true` (e.g. an open `.md` file containing `{{form:<id>}}`
/// controls), replaces each `ibis.form.*` control run with a plain `FlowRunKind::Text` run via an
/// atomic `FlowCommand::ReplaceDocument` so saving the Markdown file persists the filled text.
pub fn build_flow_form_apply_commands(
    doc: &ibis_doc_model::FlowDocument,
    targets: &[FlowFormTarget],
    evaluation: &FormEvaluation,
    allow_overwrite: bool,
    flatten_markdown_controls: bool,
) -> Result<(Vec<Command>, usize), String> {
    use ibis_doc_model::flow_command::{FlowCommand, FlowPos};

    if flatten_markdown_controls {
        let mut control_replacements = BTreeMap::new();
        let mut placeholder_replacements = BTreeMap::new();
        for (target, plan) in targets.iter().zip(evaluation.fields.iter()) {
            let allowed = plan.status == FieldStatus::Ready
                || (allow_overwrite && plan.status == FieldStatus::Occupied);
            if !allowed {
                continue;
            }
            let Some(ref raw) = plan.proposed_raw else {
                continue;
            };
            let display_text = format_flow_value_for_target(target, raw)?;
            match &target.kind {
                FlowFormFieldKind::ContentControlText { .. } => {
                    control_replacements.insert((target.pos.para, target.pos.offset), display_text);
                }
                FlowFormFieldKind::TextPlaceholder { end_offset } => {
                    placeholder_replacements.insert(
                        (target.pos.para, target.pos.offset, *end_offset),
                        display_text,
                    );
                }
                _ => {}
            }
        }
        if !control_replacements.is_empty() || !placeholder_replacements.is_empty() {
            let mut updated = doc.clone();
            let mut applied = 0usize;
            flatten_block_form_controls(
                &mut updated.body,
                &control_replacements,
                &placeholder_replacements,
                &mut applied,
            );
            flatten_block_form_controls(
                &mut updated.header,
                &control_replacements,
                &placeholder_replacements,
                &mut applied,
            );
            flatten_block_form_controls(
                &mut updated.footer,
                &control_replacements,
                &placeholder_replacements,
                &mut applied,
            );
            if applied > 0 {
                return Ok((
                    vec![Command::Flow(FlowCommand::ReplaceDocument(Box::new(updated)))],
                    applied,
                ));
            }
        }
    }

    // Process targets in reverse paragraph/offset/run order so earlier edits (including expanding
    // a zero-length empty DatePicker or PlainText) never shift subsequent target offsets.
    let mut indices: Vec<usize> = (0..targets.len()).collect();
    indices.sort_by(|&a, &b| {
        targets[b]
            .pos
            .para
            .cmp(&targets[a].pos.para)
            .then_with(|| targets[b].pos.offset.cmp(&targets[a].pos.offset))
            .then_with(|| b.cmp(&a))
    });

    let mut cmds = Vec::new();
    let mut applied = 0usize;

    for idx in indices {
        let target = &targets[idx];
        let plan = &evaluation.fields[idx];
        let allowed = plan.status == FieldStatus::Ready
            || (allow_overwrite && plan.status == FieldStatus::Occupied);
        if !allowed {
            continue;
        }
        let Some(ref raw) = plan.proposed_raw else {
            continue;
        };
        let display_text = format_flow_value_for_target(target, raw)?;

        match &target.kind {
            FlowFormFieldKind::ContentControlText { .. } => {
                cmds.push(Command::Flow(FlowCommand::SetContentControlText {
                    at: target.pos,
                    text: display_text,
                    placeholder: false,
                }));
                applied += 1;
            }
            FlowFormFieldKind::DatePicker { .. } => {
                let s = value_as_display_string(raw).unwrap_or_else(|| display_text.clone());
                let full_date = parse_date_ymd(&s)
                    .map(|d| format!("{:04}-{:02}-{:02}T00:00:00Z", d.year, d.month, d.day))
                    .unwrap_or(s);
                cmds.push(Command::Flow(FlowCommand::SetDatePickerDate {
                    at: target.pos,
                    full_date,
                    text: display_text,
                }));
                applied += 1;
            }
            FlowFormFieldKind::CheckBox { checked } => {
                let desired = display_text.starts_with('☑');
                if desired != *checked {
                    cmds.push(Command::Flow(FlowCommand::ToggleCheckBox {
                        at: target.pos,
                    }));
                }
                applied += 1;
            }
            FlowFormFieldKind::DropDownList { items, .. } => {
                let needle = value_as_display_string(raw)
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase();
                if let Some(index) = items.iter().position(|(disp, val)| {
                    disp.trim().to_ascii_lowercase() == needle
                        || val.trim().to_ascii_lowercase() == needle
                }) {
                    cmds.push(Command::Flow(FlowCommand::SelectDropDownItem {
                        at: target.pos,
                        index,
                    }));
                    applied += 1;
                }
            }
            FlowFormFieldKind::LegacyTextInput => {
                cmds.push(Command::Flow(FlowCommand::SetFormFieldText {
                    at: target.pos,
                    text: display_text,
                }));
                applied += 1;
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
                applied += 1;
            }
        }
    }

    if cmds.is_empty() {
        return Err("適用できるフォーム入力候補がありません。".to_string());
    }
    Ok((cmds, applied))
}

