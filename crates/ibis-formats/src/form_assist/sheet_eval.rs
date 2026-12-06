// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::BTreeSet;

use ibis_doc_model::sheet::{CellValue, Sheet, cell_name};
use ibis_doc_model::sheet_calc::sheet_of_slide;
use ibis_doc_model::sheet_command::{CellEdit, CellInput, SheetCommand};
use ibis_doc_model::{Command, Presentation, SlideId};
use serde_json::Value;

use super::date::{format_date_ja, parse_date_ymd, to_japanese_era};
use super::mapping::{
    FormField, FormMapping, FormSourceRef, FormTarget, FormValueType, parse_a1_cell,
    resolve_defined_name_cell, sheet_name_for_slide,
};
use super::profile::{VaultCredentialSummary, VaultProfile};

// ---------------------------------------------------------------------------
// 7. Sheet Matching, Evaluation & 1-Undo Command Generation
// ---------------------------------------------------------------------------

/// Scores how well a [`FormMapping`] matches `(presentation, slide, file_sha256)`.
/// Returns `None` if it does not match.
pub fn score_form_mapping_match(
    mapping: &FormMapping,
    presentation: &Presentation,
    slide: SlideId,
    file_sha256: Option<&str>,
) -> Option<u32> {
    if mapping.target_format != "xlsx" {
        return None;
    }
    let selected = presentation.slide(slide)?;
    let sheet = sheet_of_slide(selected)?;
    let active_sheet_name = sheet_name_for_slide(presentation, slide);

    let mut score = 0u32;
    if let Some(expected_sha) = &mapping.matcher.template_sha256 {
        let actual = file_sha256?;
        if !actual.eq_ignore_ascii_case(expected_sha) {
            return None;
        }
        score += 100;
    }
    if let Some(expected_sheet) = &mapping.matcher.sheet {
        if expected_sheet != &active_sheet_name {
            return None;
        }
        score += 20;
    }
    if !mapping.matcher.anchors.is_empty() {
        for anchor in &mapping.matcher.anchors {
            let (r, c) = parse_a1_cell(&anchor.cell)?;
            let text = sheet.cell(r, c).map_or("", |cell| cell.text.as_str());
            if !text.contains(&anchor.contains) {
                return None;
            }
            score += 10;
        }
    }
    if score == 0 {
        return None;
    }
    Some(score)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldProvenance {
    Credential {
        path: String,
        format: String,
        issuer: Option<String>,
        claim_key: String,
        verified_digests: bool,
    },
    ExtractedDocument {
        path: String,
        format: String,
        spec_title: String,
        field_key: String,
        anchor: String,
        trust: crate::binding_ir::TrustLevel,
    },
    Profile {
        path: String,
        title: String,
        field_key: String,
    },
    DefaultValue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldStatus {
    Ready,
    Occupied,
    MissingSource,
    BlockedTarget,
    UnsupportedValue,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormFieldPlan {
    pub id: String,
    pub label: String,
    pub target_summary: String,
    pub current_display: String,
    pub proposed_display: Option<String>,
    pub proposed_raw: Option<Value>,
    pub provenance: Option<FieldProvenance>,
    pub status: FieldStatus,
    pub required: bool,
    pub max_chars: Option<usize>,
    pub char_count: usize,
    pub exceeds_max_chars: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormEvaluation {
    pub fields: Vec<FormFieldPlan>,
    pub ready_count: usize,
    pub occupied_count: usize,
    pub vc_backed_count: usize,
    pub extracted_backed_count: usize,
    pub missing_required_count: usize,
    pub overflow_count: usize,
}

pub fn value_as_display_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "true" } else { "false" }.to_string()),
        _ => None,
    }
}

fn target_cells_for_field(
    presentation: &Presentation,
    slide: SlideId,
    target: &FormTarget,
) -> Result<(Vec<(u32, u32)>, String), String> {
    match target {
        FormTarget::Cell(addr) => {
            let (r, c) = parse_a1_cell(addr).ok_or_else(|| format!("invalid cell {addr}"))?;
            Ok((vec![(r, c)], cell_name(c, r)))
        }
        FormTarget::DefinedName(name) => {
            let (r, c) = resolve_defined_name_cell(presentation, slide, name)
                .ok_or_else(|| format!("missing defined name {name}"))?;
            Ok((vec![(r, c)], format!("{} ({})", cell_name(c, r), name)))
        }
        FormTarget::SplitDateYmd { year, month, day } => {
            let y = parse_a1_cell(year).ok_or("invalid year cell")?;
            let m = parse_a1_cell(month).ok_or("invalid month cell")?;
            let d = parse_a1_cell(day).ok_or("invalid day cell")?;
            Ok((vec![y, m, d], format!("{year}/{month}/{day}")))
        }
        FormTarget::SplitDateEra {
            era,
            year,
            month,
            day,
        } => {
            let mut cells = Vec::new();
            let mut summary = Vec::new();
            if let Some(e) = era {
                cells.push(parse_a1_cell(e).ok_or("invalid era cell")?);
                summary.push(e.clone());
            }
            cells.push(parse_a1_cell(year).ok_or("invalid era year cell")?);
            cells.push(parse_a1_cell(month).ok_or("invalid month cell")?);
            cells.push(parse_a1_cell(day).ok_or("invalid day cell")?);
            summary.extend([year.clone(), month.clone(), day.clone()]);
            Ok((cells, summary.join("/")))
        }
        FormTarget::RadioMark { options, .. } => {
            let mut cells = Vec::new();
            let mut names = Vec::new();
            for addr in options.values() {
                cells.push(parse_a1_cell(addr).ok_or("invalid radio option cell")?);
                names.push(addr.clone());
            }
            Ok((cells, names.join(", ")))
        }
        FormTarget::SplitDigits { cells: addrs, .. } => {
            let mut cells = Vec::new();
            for addr in addrs {
                cells.push(parse_a1_cell(addr).ok_or("invalid split digit cell")?);
            }
            Ok((cells, addrs.join("-")))
        }
    }
}

fn is_cell_blocked(sheet: &Sheet, row: u32, col: u32) -> bool {
    sheet.protection.is_some()
        || sheet.spills.values().any(|range| {
            (range.first_row..=range.last_row).contains(&row)
                && (range.first_column..=range.last_column).contains(&col)
        })
        || sheet.hidden_rows.contains_key(&row)
        || sheet.hidden_columns.contains_key(&col)
        || sheet
            .merge_at(row, col)
            .is_some_and(|range| range.first_row != row || range.first_column != col)
        || sheet.cell(row, col).is_some_and(|cell| cell.formula.is_some())
}

fn cell_is_nonempty(sheet: &Sheet, row: u32, col: u32) -> bool {
    sheet
        .cell(row, col)
        .is_some_and(|c| !matches!(c.value, CellValue::Empty))
}

fn read_current_display(
    sheet: &Sheet,
    target: &FormTarget,
    coords: &[(u32, u32)],
) -> String {
    match target {
        FormTarget::RadioMark {
            checked, options, ..
        } => {
            for (opt_key, addr) in options {
                if let Some((r, c)) = parse_a1_cell(addr)
                    && sheet.cell(r, c).is_some_and(|cell| cell.text.trim() == checked)
                {
                    return opt_key.clone();
                }
            }
            String::new()
        }
        _ => {
            let parts: Vec<String> = coords
                .iter()
                .map(|&(r, c)| {
                    sheet
                        .cell(r, c)
                        .map(|cell| cell.text.trim().to_string())
                        .unwrap_or_default()
                })
                .filter(|s| !s.is_empty())
                .collect();
            parts.join(" / ")
        }
    }
}

pub(super) fn resolve_field_source(
    field: &FormField,
    profiles: &[&VaultProfile],
    credentials: &[&VaultCredentialSummary],
    extracted_sources: &[&crate::binding_ir::VaultExtractedSource],
    today_ymd: Option<&str>,
) -> Option<(Value, FieldProvenance)> {
    for src in &field.sources {
        match src {
            FormSourceRef::Credential(key) => {
                for cred in credentials {
                    if let Some((matched_key, val)) = cred.resolve_value(key) {
                        return Some((
                            val,
                            FieldProvenance::Credential {
                                path: cred.path.clone(),
                                format: cred.format.clone(),
                                issuer: cred.issuer.clone(),
                                claim_key: matched_key,
                                verified_digests: cred.digests_verified == cred.digests_total
                                    && cred.sig_status != "invalid",
                            },
                        ));
                    }
                }
            }
            FormSourceRef::Profile(key) => {
                for prof in profiles {
                    if let Some((matched_key, val)) = prof.resolve_value(key) {
                        return Some((
                            val,
                            FieldProvenance::Profile {
                                path: prof.path.clone(),
                                title: prof.title.clone(),
                                field_key: matched_key,
                            },
                        ));
                    }
                }
            }
            FormSourceRef::Any(key) => {
                // Priority: 1. Cryptographic VC -> 2. Extracted Vault Document (XML/XLSX/PDF) -> 3. Vault Profile
                for cred in credentials {
                    if let Some((matched_key, val)) = cred.resolve_value(key) {
                        return Some((
                            val,
                            FieldProvenance::Credential {
                                path: cred.path.clone(),
                                format: cred.format.clone(),
                                issuer: cred.issuer.clone(),
                                claim_key: matched_key,
                                verified_digests: cred.digests_verified == cred.digests_total
                                    && cred.sig_status != "invalid",
                            },
                        ));
                    }
                }
                for ext in extracted_sources {
                    if let Some((matched_key, val, prov)) = ext.resolve_value(key) {
                        return Some((
                            val,
                            FieldProvenance::ExtractedDocument {
                                path: ext.path.clone(),
                                format: ext.format_label().to_string(),
                                spec_title: ext.spec_title.clone(),
                                field_key: matched_key,
                                anchor: prov.as_ref().map(|p| p.anchor.clone()).unwrap_or_default(),
                                trust: prov.as_ref().map(|p| p.trust).unwrap_or(ext.trust),
                            },
                        ));
                    }
                }
                for prof in profiles {
                    if let Some((matched_key, val)) = prof.resolve_value(key) {
                        return Some((
                            val,
                            FieldProvenance::Profile {
                                path: prof.path.clone(),
                                title: prof.title.clone(),
                                field_key: matched_key,
                            },
                        ));
                    }
                }
            }
        }
    }

    if let Some(def) = &field.default {
        if def.eq_ignore_ascii_case("today") {
            if let Some(today) = today_ymd {
                return Some((Value::String(today.to_string()), FieldProvenance::DefaultValue));
            }
        } else {
            return Some((Value::String(def.clone()), FieldProvenance::DefaultValue));
        }
    }
    None
}

fn build_edits_for_field(
    presentation: &Presentation,
    slide: SlideId,
    field: &FormField,
    proposed: &Value,
) -> Result<(Vec<CellEdit>, String), String> {
    let raw_str = value_as_display_string(proposed).ok_or("unsupported value type")?;
    match &field.target {
        FormTarget::Cell(addr) => {
            let (r, c) = parse_a1_cell(addr).ok_or("invalid cell")?;
            let (cv, disp) = convert_scalar(field.value_type, proposed, &raw_str)?;
            Ok((
                vec![CellEdit {
                    row: r,
                    column: c,
                    input: CellInput::Value(cv),
                }],
                disp,
            ))
        }
        FormTarget::DefinedName(name) => {
            let (r, c) =
                resolve_defined_name_cell(presentation, slide, name).ok_or("missing name")?;
            let (cv, disp) = convert_scalar(field.value_type, proposed, &raw_str)?;
            Ok((
                vec![CellEdit {
                    row: r,
                    column: c,
                    input: CellInput::Value(cv),
                }],
                disp,
            ))
        }
        FormTarget::SplitDateYmd { year, month, day } => {
            let d = parse_date_ymd(&raw_str).ok_or("invalid date")?;
            let (yr, yc) = parse_a1_cell(year).ok_or("invalid year cell")?;
            let (mr, mc) = parse_a1_cell(month).ok_or("invalid month cell")?;
            let (dr, dc) = parse_a1_cell(day).ok_or("invalid day cell")?;
            Ok((
                vec![
                    CellEdit {
                        row: yr,
                        column: yc,
                        input: CellInput::Value(CellValue::Number(d.year as f64)),
                    },
                    CellEdit {
                        row: mr,
                        column: mc,
                        input: CellInput::Value(CellValue::Number(d.month as f64)),
                    },
                    CellEdit {
                        row: dr,
                        column: dc,
                        input: CellInput::Value(CellValue::Number(d.day as f64)),
                    },
                ],
                format!("{:04}-{:02}-{:02}", d.year, d.month, d.day),
            ))
        }
        FormTarget::SplitDateEra {
            era,
            year,
            month,
            day,
        } => {
            let d = parse_date_ymd(&raw_str).ok_or("invalid date")?;
            let (era_name, era_year, m, day_num) =
                to_japanese_era(d).ok_or("date out of Japanese era range")?;
            let mut edits = Vec::new();
            if let Some(era_addr) = era {
                let (er, ec) = parse_a1_cell(era_addr).ok_or("invalid era cell")?;
                edits.push(CellEdit {
                    row: er,
                    column: ec,
                    input: CellInput::Value(CellValue::Text(era_name.to_string())),
                });
            }
            let (yr, yc) = parse_a1_cell(year).ok_or("invalid era year cell")?;
            let (mr, mc) = parse_a1_cell(month).ok_or("invalid month cell")?;
            let (dr, dc) = parse_a1_cell(day).ok_or("invalid day cell")?;
            edits.push(CellEdit {
                row: yr,
                column: yc,
                input: CellInput::Value(CellValue::Number(era_year as f64)),
            });
            edits.push(CellEdit {
                row: mr,
                column: mc,
                input: CellInput::Value(CellValue::Number(m as f64)),
            });
            edits.push(CellEdit {
                row: dr,
                column: dc,
                input: CellInput::Value(CellValue::Number(day_num as f64)),
            });
            Ok((edits, format_date_ja(d)))
        }
        FormTarget::RadioMark {
            checked,
            unchecked,
            options,
        } => {
            let chosen = raw_str.trim();
            if !options.contains_key(chosen) {
                return Err(format!("unknown enum option {chosen}"));
            }
            let mut edits = Vec::with_capacity(options.len());
            for (opt_key, addr) in options {
                let (r, c) = parse_a1_cell(addr).ok_or("invalid radio option cell")?;
                let mark = if opt_key == chosen {
                    checked.clone()
                } else {
                    unchecked.clone()
                };
                edits.push(CellEdit {
                    row: r,
                    column: c,
                    input: CellInput::Value(CellValue::Text(mark)),
                });
            }
            Ok((edits, format!("{checked} {chosen}")))
        }
        FormTarget::SplitDigits { cells, lengths } => {
            let digits: String = raw_str.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
            let total_len: usize = lengths.iter().sum();
            if digits.len() < total_len {
                return Err("not enough characters for split_digits".into());
            }
            let mut edits = Vec::with_capacity(cells.len());
            let mut pos = 0usize;
            let mut parts = Vec::with_capacity(cells.len());
            for (addr, &len) in cells.iter().zip(lengths.iter()) {
                let (r, c) = parse_a1_cell(addr).ok_or("invalid split_digits cell")?;
                let seg = digits[pos..pos + len].to_string();
                pos += len;
                parts.push(seg.clone());
                edits.push(CellEdit {
                    row: r,
                    column: c,
                    input: CellInput::Value(CellValue::Text(seg)),
                });
            }
            Ok((edits, parts.join("-")))
        }
    }
}

fn convert_scalar(
    value_type: FormValueType,
    raw_val: &Value,
    raw_str: &str,
) -> Result<(CellValue, String), String> {
    match value_type {
        FormValueType::DateJa => {
            let d = parse_date_ymd(raw_str).ok_or("invalid date")?;
            let formatted = format_date_ja(d);
            Ok((CellValue::Text(formatted.clone()), formatted))
        }
        FormValueType::Date => {
            if let Some(d) = parse_date_ymd(raw_str) {
                let iso = format!("{:04}-{:02}-{:02}", d.year, d.month, d.day);
                Ok((CellValue::Text(iso.clone()), iso))
            } else {
                Err("invalid date".into())
            }
        }
        FormValueType::Integer => {
            let n = raw_val
                .as_i64()
                .or_else(|| raw_str.trim().parse::<i64>().ok())
                .ok_or("invalid integer")?;
            if n.unsigned_abs() > 999_999_999_999_999 {
                return Err("integer out of Excel precision range".into());
            }
            Ok((CellValue::Number(n as f64), n.to_string()))
        }
        FormValueType::Bool => {
            let b = raw_val
                .as_bool()
                .or_else(|| match raw_str.trim().to_ascii_lowercase().as_str() {
                    "true" | "1" | "yes" => Some(true),
                    "false" | "0" | "no" => Some(false),
                    _ => None,
                })
                .ok_or("invalid bool")?;
            Ok((CellValue::Bool(b), b.to_string()))
        }
        FormValueType::Text | FormValueType::Enum => {
            Ok((CellValue::Text(raw_str.to_string()), raw_str.to_string()))
        }
    }
}

/// Evaluates a [`FormMapping`] against the active worksheet and Vault profiles/credentials.
pub fn evaluate_form_mapping(
    presentation: &Presentation,
    slide: SlideId,
    mapping: &FormMapping,
    profiles: &[&VaultProfile],
    credentials: &[&VaultCredentialSummary],
    today_ymd: Option<&str>,
) -> FormEvaluation {
    evaluate_form_mapping_with_sources(presentation, slide, mapping, profiles, credentials, &[], today_ymd)
}

/// Evaluates a [`FormMapping`] against the active worksheet and Vault profiles, VCs, and
/// Binding IR extracted sources (`.xml` / `.xlsx` / `.pdf`).
pub fn evaluate_form_mapping_with_sources(
    presentation: &Presentation,
    slide: SlideId,
    mapping: &FormMapping,
    profiles: &[&VaultProfile],
    credentials: &[&VaultCredentialSummary],
    extracted_sources: &[&crate::binding_ir::VaultExtractedSource],
    today_ymd: Option<&str>,
) -> FormEvaluation {
    let sheet = presentation.slide(slide).and_then(sheet_of_slide);
    let mut plans = Vec::with_capacity(mapping.fields.len());
    let mut ready_count = 0usize;
    let mut occupied_count = 0usize;
    let mut vc_backed_count = 0usize;
    let mut extracted_backed_count = 0usize;
    let mut missing_required_count = 0usize;
    let mut overflow_count = 0usize;

    for field in &mapping.fields {
        let resolved_coords = target_cells_for_field(presentation, slide, &field.target);
        let (coords, target_summary) = match resolved_coords {
            Ok(pair) => pair,
            Err(err) => {
                plans.push(FormFieldPlan {
                    id: field.id.clone(),
                    label: field.label.clone(),
                    target_summary: err,
                    current_display: String::new(),
                    proposed_display: None,
                    proposed_raw: None,
                    provenance: None,
                    status: FieldStatus::BlockedTarget,
                    required: field.required,
                    max_chars: field.max_chars,
                    char_count: 0,
                    exceeds_max_chars: false,
                });
                continue;
            }
        };

        let current_display = sheet
            .map(|s| read_current_display(s, &field.target, &coords))
            .unwrap_or_default();
        let blocked = sheet.is_none_or(|s| coords.iter().any(|&(r, c)| is_cell_blocked(s, r, c)));
        let occupied = !blocked
            && sheet.is_some_and(|s| coords.iter().any(|&(r, c)| cell_is_nonempty(s, r, c)));

        let source_hit =
            resolve_field_source(field, profiles, credentials, extracted_sources, today_ymd);
        let (proposed_raw, provenance) = match source_hit {
            Some((v, prov)) => (Some(v), Some(prov)),
            None => (None, None),
        };

        let (status, proposed_display) = if blocked {
            (FieldStatus::BlockedTarget, None)
        } else if let Some(ref val) = proposed_raw {
            match build_edits_for_field(presentation, slide, field, val) {
                Ok((_, disp)) => {
                    if occupied {
                        (FieldStatus::Occupied, Some(disp))
                    } else {
                        (FieldStatus::Ready, Some(disp))
                    }
                }
                Err(_) => (FieldStatus::UnsupportedValue, value_as_display_string(val)),
            }
        } else {
            (FieldStatus::MissingSource, None)
        };

        let effective_text = proposed_display
            .as_deref()
            .filter(|_| matches!(status, FieldStatus::Ready | FieldStatus::Occupied))
            .unwrap_or(&current_display);
        let char_count = effective_text.chars().count();
        let exceeds_max_chars = field.max_chars.is_some_and(|limit| char_count > limit);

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
        if field.required && matches!(status, FieldStatus::MissingSource) && current_display.is_empty()
        {
            missing_required_count += 1;
        }
        if exceeds_max_chars {
            overflow_count += 1;
        }

        plans.push(FormFieldPlan {
            id: field.id.clone(),
            label: field.label.clone(),
            target_summary,
            current_display,
            proposed_display,
            proposed_raw,
            provenance,
            status,
            required: field.required,
            max_chars: field.max_chars,
            char_count,
            exceeds_max_chars,
        });
    }

    FormEvaluation {
        fields: plans,
        ready_count,
        occupied_count,
        vc_backed_count,
        extracted_backed_count,
        missing_required_count,
        overflow_count,
    }
}

/// Builds a single undoable `Command::Sheet(SheetCommand::SetCells { .. })` for all selected
/// (or all eligible when `selected_ids` is `None`) fields in `evaluation`.
pub fn build_form_apply_command(
    presentation: &Presentation,
    slide: SlideId,
    mapping: &FormMapping,
    evaluation: &FormEvaluation,
    selected_ids: Option<&BTreeSet<String>>,
    allow_overwrite: bool,
) -> Result<(Command, usize), String> {
    let mut edits = Vec::new();
    let mut applied_fields = 0usize;
    let mut seen_cells = BTreeSet::new();

    for (field, plan) in mapping.fields.iter().zip(evaluation.fields.iter()) {
        if let Some(sel) = selected_ids
            && !sel.contains(&field.id)
        {
            continue;
        }
        let allowed = plan.status == FieldStatus::Ready
            || (allow_overwrite && plan.status == FieldStatus::Occupied);
        if !allowed {
            continue;
        }
        let Some(ref raw) = plan.proposed_raw else {
            continue;
        };
        let (field_edits, _) = build_edits_for_field(presentation, slide, field, raw)?;
        for edit in field_edits {
            if !seen_cells.insert((edit.row, edit.column)) {
                return Err(format!(
                    "duplicate target cell {}",
                    cell_name(edit.column, edit.row)
                ));
            }
            edits.push(edit);
        }
        applied_fields += 1;
    }

    if edits.is_empty() {
        return Err("適用できる入力候補がありません".to_string());
    }

    Ok((
        Command::Sheet(SheetCommand::SetCells {
            sheet: slide,
            edits,
        }),
        applied_fields,
    ))
}
