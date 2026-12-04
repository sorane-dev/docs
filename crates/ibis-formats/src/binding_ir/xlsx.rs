// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Bidirectional XLSX engine for [`BindingSpec`]:
//! - `extract_sheet`: worksheet -> [`DocumentPayload`] with provenance & diagnostics
//! - `plan_apply_sheet`: [`DocumentPayload`] -> [`DiffPlan`] with guardrails, `SlotOverflow`, and `preview_id`
//! - `build_sheet_apply_command`: [`DiffPlan`] -> single 1-Undo `Command::Sheet(SheetCommand::SetCells)`

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;
use ibis_doc_model::sheet::{CellValue, Sheet, cell_name};
use ibis_doc_model::sheet_calc::sheet_of_slide;
use ibis_doc_model::sheet_command::{CellEdit, CellInput, SheetCommand};
use ibis_doc_model::{Command, Presentation, SlideId};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::form_assist::{
    SimpleDate, format_date_ja, parse_a1_cell, parse_date_ymd, to_japanese_era,
    value_as_display_string,
};

use super::{
    Anchor, BindingNode, BindingSpec, Codec, Diagnostic, DiagnosticKind, DiffPlan,
    DocumentPayload, ExcludedRegion, FieldBinding, FieldPlanStatus, OneOfBinding, PlannedField,
    Provenance, SlotTableBinding, TrustLevel, count_display_graphemes, json_get_path,
    json_set_path,
};

// ---------------------------------------------------------------------------
// Helpers: Cell & Range Resolution
// ---------------------------------------------------------------------------

fn parse_a1_range(raw: &str) -> Option<((u32, u32), (u32, u32))> {
    let trimmed = raw.trim();
    if let Some((start, end)) = trimmed.split_once(':') {
        let (r1, c1) = parse_a1_cell(start)?;
        let (r2, c2) = parse_a1_cell(end)?;
        Some(((r1.min(r2), c1.min(c2)), (r1.max(r2), c1.max(c2))))
    } else {
        let (r, c) = parse_a1_cell(trimmed)?;
        Some(((r, c), (r, c)))
    }
}

fn is_in_excluded(excluded: &[ExcludedRegion], row: u32, col: u32) -> bool {
    excluded.iter().any(|region| match &region.anchor {
        Anchor::XlsxCell(addr) => parse_a1_cell(addr) == Some((row, col)),
        Anchor::XlsxRange(range) => parse_a1_range(range)
            .is_some_and(|((r1, c1), (r2, c2))| (r1..=r2).contains(&row) && (c1..=c2).contains(&col)),
        _ => false,
    })
}

fn resolve_defined_name(presentation: &Presentation, slide: SlideId, name: &str) -> Option<(u32, u32)> {
    let wb = presentation.workbook.as_deref()?;
    let local_idx = wb.sheets.iter().position(|s| s.slide == Some(slide));
    let active_sheet_name = local_idx
        .and_then(|idx| wb.sheets.get(idx))
        .map(|s| s.name.as_str());
    let mut matching = wb
        .names
        .iter()
        .filter(|d| !d.hidden && d.name.eq_ignore_ascii_case(name));
    let dn = matching
        .clone()
        .find(|d| d.sheet.is_some() && d.sheet == local_idx)
        .or_else(|| matching.find(|d| d.sheet.is_none()))?;
    let formula = dn.formula.trim().trim_start_matches('=');
    let cell_part = if let Some((sheet_part, rest)) = formula.rsplit_once('!') {
        let clean_sheet = sheet_part.trim().trim_matches('\'');
        if let Some(active) = active_sheet_name
            && !clean_sheet.is_empty()
            && clean_sheet != active
        {
            return None;
        }
        rest
    } else {
        formula
    };
    let single = cell_part.split(':').next()?.replace('$', "");
    parse_a1_cell(&single)
}

fn resolve_anchor_cell(
    presentation: &Presentation,
    slide: SlideId,
    anchor: &Anchor,
) -> Option<(u32, u32)> {
    match anchor {
        // The worksheet is selected by the caller. Never discard a sheet qualifier
        // and accidentally use the same coordinates on that worksheet.
        Anchor::XlsxCell(addr) if !addr.contains('!') => parse_a1_cell(addr),
        Anchor::XlsxDefinedName(name) => resolve_defined_name(presentation, slide, name),
        _ => None,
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
    sheet.cell(row, col).is_some_and(|c| match &c.value {
        CellValue::Empty => !c.text.trim().is_empty(),
        CellValue::Text(s) => !s.trim().is_empty(),
        _ => true,
    })
}

fn read_cell_text(sheet: &Sheet, row: u32, col: u32) -> Option<String> {
    let cell = sheet.cell(row, col)?;
    match &cell.value {
        CellValue::Empty => {
            let t = cell.text.trim();
            if t.is_empty() { None } else { Some(t.to_string()) }
        }
        CellValue::Text(s) => {
            if s.trim().is_empty() {
                None
            } else {
                Some(s.clone())
            }
        }
        CellValue::Number(n) => {
            if !cell.text.trim().is_empty() {
                Some(cell.text.trim().to_string())
            } else if n.fract() == 0.0 {
                Some(format!("{}", *n as i64))
            } else {
                Some(n.to_string())
            }
        }
        CellValue::Bool(b) => Some(if *b { "true" } else { "false" }.to_string()),
        CellValue::Error(e) => Some(e.to_string()),
    }
}

fn read_cell_int(sheet: &Sheet, row: u32, col: u32) -> Result<Option<i64>, String> {
    let Some(cell) = sheet.cell(row, col) else {
        return Ok(None);
    };
    match &cell.value {
        CellValue::Empty => {
            let t = cell.text.trim();
            if t.is_empty() {
                Ok(None)
            } else {
                t.parse::<i64>()
                    .map(Some)
                    .map_err(|_| format!("invalid integer '{t}'"))
            }
        }
        CellValue::Number(n) => {
            if n.is_finite() && n.fract() == 0.0 && *n >= i64::MIN as f64 && *n <= i64::MAX as f64
            {
                Ok(Some(*n as i64))
            } else {
                Err(format!("non-integer number {n}"))
            }
        }
        CellValue::Text(s) => {
            let t = s.trim();
            if t.is_empty() {
                Ok(None)
            } else {
                t.parse::<i64>()
                    .map(Some)
                    .map_err(|_| format!("invalid integer '{t}'"))
            }
        }
        other => Err(format!("unexpected cell value {other:?}")),
    }
}

// ---------------------------------------------------------------------------
// 1. Extract (XLSX Sheet -> DocumentPayload)
// ---------------------------------------------------------------------------

struct ExtractCtx<'a> {
    presentation: &'a Presentation,
    slide: SlideId,
    sheet: &'a Sheet,
    source_id: &'a str,
    source_sha256: &'a str,
    spec: &'a BindingSpec,
    data: Value,
    provenance: BTreeMap<String, Provenance>,
    diagnostics: Vec<Diagnostic>,
}

/// Deterministically extracts structured JSON + provenance + diagnostics from a worksheet.
pub fn extract_sheet(
    presentation: &Presentation,
    slide: SlideId,
    source_id: &str,
    source_sha256: &str,
    spec: &BindingSpec,
) -> DocumentPayload {
    let Some(selected) = presentation.slide(slide) else {
        return DocumentPayload {
            spec_id: spec.id.clone(),
            data: Value::Object(Map::new()),
            provenance: BTreeMap::new(),
            diagnostics: vec![Diagnostic {
                path: String::new(),
                label: spec.title.clone(),
                kind: DiagnosticKind::BlockedTarget,
                message: "Slide not found".into(),
            }],
        };
    };
    let Some(sheet) = sheet_of_slide(selected) else {
        return DocumentPayload {
            spec_id: spec.id.clone(),
            data: Value::Object(Map::new()),
            provenance: BTreeMap::new(),
            diagnostics: vec![Diagnostic {
                path: String::new(),
                label: spec.title.clone(),
                kind: DiagnosticKind::BlockedTarget,
                message: "Selected slide is not a worksheet".into(),
            }],
        };
    };

    let mut ctx = ExtractCtx {
        presentation,
        slide,
        sheet,
        source_id,
        source_sha256,
        spec,
        data: Value::Object(Map::new()),
        provenance: BTreeMap::new(),
        diagnostics: Vec::new(),
    };

    for node in &spec.nodes {
        extract_node(&mut ctx, "", node);
    }

    DocumentPayload {
        spec_id: spec.id.clone(),
        data: ctx.data,
        provenance: ctx.provenance,
        diagnostics: ctx.diagnostics,
    }
}

fn join_path(prefix: &str, path: &str) -> String {
    if prefix.is_empty() {
        path.to_string()
    } else if path.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}.{path}")
    }
}

fn extract_node(ctx: &mut ExtractCtx<'_>, prefix: &str, node: &BindingNode) {
    match node {
        BindingNode::Field(f) => extract_field(ctx, prefix, f),
        BindingNode::OneOf(oo) => extract_one_of(ctx, prefix, oo),
        BindingNode::SlotTable(st) => extract_slot_table(ctx, prefix, st),
        BindingNode::Group(_) => {}
    }
}

fn branch_has_activity(ctx: &ExtractCtx<'_>, nodes: &[BindingNode]) -> bool {
    nodes.iter().any(|n| match n {
        BindingNode::Field(f) => match &f.codec {
            Codec::Constant { .. } => false,
            Codec::RadioMark {
                unchecked, options, ..
            } => options.values().any(|a| {
                resolve_anchor_cell(ctx.presentation, ctx.slide, a).is_some_and(|(r, c)| {
                    read_cell_text(ctx.sheet, r, c)
                        .is_some_and(|t| t.trim() != unchecked && !t.trim().is_empty())
                })
            }),
            _ => f.anchors.iter().any(|a| {
                resolve_anchor_cell(ctx.presentation, ctx.slide, a)
                    .is_some_and(|(r, c)| cell_is_nonempty(ctx.sheet, r, c))
            }),
        },
        BindingNode::OneOf(oo) => oo.branches.iter().any(|b| branch_has_activity(ctx, &b.nodes)),
        BindingNode::SlotTable(st) => st.slots.iter().any(|slot| {
            slot.fields.iter().any(|f| {
                f.anchors.iter().any(|a| {
                    resolve_anchor_cell(ctx.presentation, ctx.slide, a)
                        .is_some_and(|(r, c)| cell_is_nonempty(ctx.sheet, r, c))
                })
            })
        }),
        BindingNode::Group(_) => false,
    })
}

fn extract_one_of(ctx: &mut ExtractCtx<'_>, prefix: &str, oo: &OneOfBinding) {
    let base = join_path(prefix, &oo.path);
    let filled: Vec<&super::OneOfBranch> = oo
        .branches
        .iter()
        .filter(|b| branch_has_activity(ctx, &b.nodes))
        .collect();

    if filled.len() != 1 {
        let names: Vec<String> = filled.iter().map(|b| b.name.clone()).collect();
        ctx.diagnostics.push(Diagnostic {
            path: base,
            label: oo.label.clone(),
            kind: DiagnosticKind::AmbiguousBranch {
                filled: names.clone(),
            },
            message: if names.is_empty() {
                format!("「{}」のいずれの区分も入力されていません", oo.label)
            } else {
                format!(
                    "「{}」で複数の区分（{}）が同時に入力されています",
                    oo.label,
                    names.join(", ")
                )
            },
        });
        return;
    }

    let chosen = filled[0];
    let disc_path = join_path(&base, &oo.discriminator);
    json_set_path(&mut ctx.data, &disc_path, Value::String(chosen.name.clone()));
    for child in &chosen.nodes {
        extract_node(ctx, &base, child);
    }
}

fn extract_slot_table(ctx: &mut ExtractCtx<'_>, prefix: &str, st: &SlotTableBinding) {
    let table_path = join_path(prefix, &st.path);
    let mut rows = match json_get_path(&ctx.data, &table_path) {
        Some(Value::Array(existing)) => existing.clone(),
        _ => Vec::new(),
    };
    for slot in &st.slots {
        let any_filled = slot.fields.iter().any(|f| {
            !matches!(f.codec, Codec::Constant { .. })
                && f.anchors.iter().any(|a| {
                    resolve_anchor_cell(ctx.presentation, ctx.slide, a)
                        .is_some_and(|(r, c)| cell_is_nonempty(ctx.sheet, r, c))
                })
        });
        if !any_filled {
            continue;
        }
        let idx = rows.len();
        let mut row_val = Value::Object(Map::new());
        if let Some((filter_key, filter_val)) = &st.filter_equals {
            json_set_path(&mut row_val, filter_key, Value::String(filter_val.clone()));
        }
        let item_prefix = format!("{table_path}.{idx}");
        for f in &slot.fields {
            if let Some((v, anchor_summary)) = extract_field_value(ctx, &item_prefix, f) {
                json_set_path(&mut row_val, &f.path, v);
                ctx.provenance.insert(
                    join_path(&item_prefix, &f.path),
                    Provenance {
                        source_id: ctx.source_id.to_string(),
                        source_sha256: ctx.source_sha256.to_string(),
                        anchor: anchor_summary,
                        trust: TrustLevel::Extracted,
                    },
                );
            }
        }
        rows.push(row_val);
    }
    json_set_path(&mut ctx.data, &table_path, Value::Array(rows));
}

fn extract_field(ctx: &mut ExtractCtx<'_>, prefix: &str, f: &FieldBinding) {
    let full_path = join_path(prefix, &f.path);
    if let Some((val, anchor_summary)) = extract_field_value(ctx, prefix, f) {
        json_set_path(&mut ctx.data, &full_path, val);
        ctx.provenance.insert(
            full_path,
            Provenance {
                source_id: ctx.source_id.to_string(),
                source_sha256: ctx.source_sha256.to_string(),
                anchor: anchor_summary,
                trust: TrustLevel::Extracted,
            },
        );
    }
}

fn extract_field_value(
    ctx: &mut ExtractCtx<'_>,
    prefix: &str,
    f: &FieldBinding,
) -> Option<(Value, String)> {
    let full_path = join_path(prefix, &f.path);

    // Check explicit unsupported anchors first.
    for ua in &f.unsupported_anchors {
        if let Some((r, c)) = resolve_anchor_cell(ctx.presentation, ctx.slide, ua)
            && let Some(text) = read_cell_text(ctx.sheet, r, c)
            && !matches!(text.trim(), "" | "□")
        {
            ctx.diagnostics.push(Diagnostic {
                path: full_path,
                label: f.label.clone(),
                kind: DiagnosticKind::UnsupportedOption,
                message: format!(
                    "「{}」に未対応の選択肢（{} = '{}'）が入力されています",
                    f.label,
                    ua.summary(),
                    text.trim()
                ),
            });
            return None;
        }
    }

    match &f.codec {
        Codec::Constant { value } => Some((Value::String(value.clone()), "constant".to_string())),
        Codec::Text { .. } => {
            let anchor = f.anchors.first()?;
            let (r, c) = resolve_anchor_cell(ctx.presentation, ctx.slide, anchor)?;
            if is_in_excluded(&ctx.spec.boundaries.excluded, r, c) {
                ctx.diagnostics.push(Diagnostic {
                    path: full_path,
                    label: f.label.clone(),
                    kind: DiagnosticKind::ExcludedRegion,
                    message: format!("除外領域 {} を参照しています", anchor.summary()),
                });
                return None;
            }
            let Some(text) = read_cell_text(ctx.sheet, r, c) else {
                if f.constraints.required {
                    ctx.diagnostics.push(Diagnostic {
                        path: full_path,
                        label: f.label.clone(),
                        kind: DiagnosticKind::MissingRequired,
                        message: format!("必須項目「{}」({})が空欄です", f.label, anchor.summary()),
                    });
                }
                return None;
            };
            if let Some(max) = f.constraints.max_chars {
                let chars = count_display_graphemes(&text);
                if chars > max {
                    ctx.diagnostics.push(Diagnostic {
                        path: full_path,
                        label: f.label.clone(),
                        kind: DiagnosticKind::TooLong { chars, max },
                        message: format!("「{}」の文字数が上限({max})を超えています({chars}文字)", f.label),
                    });
                    return None;
                }
            }
            Some((Value::String(text), anchor.summary()))
        }
        Codec::Integer => {
            let anchor = f.anchors.first()?;
            let (r, c) = resolve_anchor_cell(ctx.presentation, ctx.slide, anchor)?;
            match read_cell_int(ctx.sheet, r, c) {
                Ok(Some(n)) => {
                    if f.constraints.min_int.is_some_and(|min| n < min)
                        || f.constraints.max_int.is_some_and(|max| n > max)
                    {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::InvalidValue,
                            message: format!("「{}」の値 {n} が許容範囲外です", f.label),
                        });
                        return None;
                    }
                    Some((json!(n), anchor.summary()))
                }
                Ok(None) => {
                    if f.constraints.required {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::MissingRequired,
                            message: format!("必須整数項目「{}」({})が空欄です", f.label, anchor.summary()),
                        });
                    }
                    None
                }
                Err(e) => {
                    ctx.diagnostics.push(Diagnostic {
                        path: full_path,
                        label: f.label.clone(),
                        kind: DiagnosticKind::InvalidValue,
                        message: format!("「{}」({}): {e}", f.label, anchor.summary()),
                    });
                    None
                }
            }
        }
        Codec::Bool => {
            let anchor = f.anchors.first()?;
            let (r, c) = resolve_anchor_cell(ctx.presentation, ctx.slide, anchor)?;
            let Some(cell) = ctx.sheet.cell(r, c) else {
                return None;
            };
            let b = match &cell.value {
                CellValue::Bool(v) => *v,
                CellValue::Text(s) => matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "☑" | "yes"),
                CellValue::Number(n) => *n != 0.0,
                _ => return None,
            };
            Some((Value::Bool(b), anchor.summary()))
        }
        Codec::DateIso | Codec::DateJa => {
            let anchor = f.anchors.first()?;
            let (r, c) = resolve_anchor_cell(ctx.presentation, ctx.slide, anchor)?;
            let Some(text) = read_cell_text(ctx.sheet, r, c) else {
                if f.constraints.required {
                    ctx.diagnostics.push(Diagnostic {
                        path: full_path,
                        label: f.label.clone(),
                        kind: DiagnosticKind::MissingRequired,
                        message: format!("必須日付項目「{}」が空欄です", f.label),
                    });
                }
                return None;
            };
            let Some(d) = parse_date_ymd(&text) else {
                ctx.diagnostics.push(Diagnostic {
                    path: full_path,
                    label: f.label.clone(),
                    kind: DiagnosticKind::InvalidValue,
                    message: format!("「{}」の日付を解釈できません: {text}", f.label),
                });
                return None;
            };
            Some((
                Value::String(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)),
                anchor.summary(),
            ))
        }
        Codec::SplitDateYmd => {
            if f.anchors.len() != 3 {
                return None;
            }
            let (yr, yc) = resolve_anchor_cell(ctx.presentation, ctx.slide, &f.anchors[0])?;
            let (mr, mc) = resolve_anchor_cell(ctx.presentation, ctx.slide, &f.anchors[1])?;
            let (dr, dc) = resolve_anchor_cell(ctx.presentation, ctx.slide, &f.anchors[2])?;
            let y = read_cell_int(ctx.sheet, yr, yc);
            let m = read_cell_int(ctx.sheet, mr, mc);
            let d = read_cell_int(ctx.sheet, dr, dc);
            let summary = format!(
                "{}/{}/{}",
                f.anchors[0].summary(),
                f.anchors[1].summary(),
                f.anchors[2].summary()
            );
            match (y, m, d) {
                (Ok(None), Ok(None), Ok(None)) => {
                    if f.constraints.required {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::MissingRequired,
                            message: format!("必須日付項目「{}」({summary})が空欄です", f.label),
                        });
                    }
                    None
                }
                (Ok(Some(yv)), Ok(Some(mv)), Ok(Some(dv))) => {
                    if let (Ok(yi), Ok(mu), Ok(du)) = (i32::try_from(yv), u32::try_from(mv), u32::try_from(dv))
                        && let Some(date) = NaiveDate::from_ymd_opt(yi, mu, du)
                    {
                        Some((Value::String(date.format("%Y-%m-%d").to_string()), summary))
                    } else {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::InvalidValue,
                            message: format!("「{}」({summary})が実在する日付ではありません", f.label),
                        });
                        None
                    }
                }
                _ => {
                    ctx.diagnostics.push(Diagnostic {
                        path: full_path,
                        label: f.label.clone(),
                        kind: DiagnosticKind::InvalidValue,
                        message: format!("「{}」({summary})の年月日が不完全または数値ではありません", f.label),
                    });
                    None
                }
            }
        }
        Codec::SplitDateEra { has_era_anchor } => {
            let expected = if *has_era_anchor { 4 } else { 3 };
            if f.anchors.len() != expected {
                return None;
            }
            let (era_str, offset) = if *has_era_anchor {
                let (er, ec) = resolve_anchor_cell(ctx.presentation, ctx.slide, &f.anchors[0])?;
                (read_cell_text(ctx.sheet, er, ec).unwrap_or_default(), 1)
            } else {
                ("令和".to_string(), 0)
            };
            let (yr, yc) = resolve_anchor_cell(ctx.presentation, ctx.slide, &f.anchors[offset])?;
            let (mr, mc) = resolve_anchor_cell(ctx.presentation, ctx.slide, &f.anchors[offset + 1])?;
            let (dr, dc) = resolve_anchor_cell(ctx.presentation, ctx.slide, &f.anchors[offset + 2])?;
            let (Ok(Some(ey)), Ok(Some(mv)), Ok(Some(dv))) = (
                read_cell_int(ctx.sheet, yr, yc),
                read_cell_int(ctx.sheet, mr, mc),
                read_cell_int(ctx.sheet, dr, dc),
            ) else {
                if f.constraints.required {
                    ctx.diagnostics.push(Diagnostic {
                        path: full_path,
                        label: f.label.clone(),
                        kind: DiagnosticKind::MissingRequired,
                        message: format!("和暦日付「{}」が不完全です", f.label),
                    });
                }
                return None;
            };
            let assembled = format!("{era_str}{ey}年{mv}月{dv}日");
            let Some(date) = parse_date_ymd(&assembled) else {
                ctx.diagnostics.push(Diagnostic {
                    path: full_path,
                    label: f.label.clone(),
                    kind: DiagnosticKind::InvalidValue,
                    message: format!("和暦日付「{}」を解釈できません: {assembled}", f.label),
                });
                return None;
            };
            let summary = f
                .anchors
                .iter()
                .map(Anchor::summary)
                .collect::<Vec<_>>()
                .join("/");
            Some((
                Value::String(format!("{:04}-{:02}-{:02}", date.year, date.month, date.day)),
                summary,
            ))
        }
        Codec::RadioMark {
            checked,
            unchecked,
            options,
        } => {
            let mut selected: Vec<(&String, String)> = Vec::new();
            let mut invalid_found = false;
            for (opt_name, anchor) in options {
                let Some((r, c)) = resolve_anchor_cell(ctx.presentation, ctx.slide, anchor) else {
                    continue;
                };
                if let Some(raw) = read_cell_text(ctx.sheet, r, c) {
                    let t = raw.trim();
                    if t == checked {
                        selected.push((opt_name, anchor.summary()));
                    } else if t != unchecked && !t.is_empty() {
                        invalid_found = true;
                    }
                }
            }
            if invalid_found || selected.len() > 1 {
                ctx.diagnostics.push(Diagnostic {
                    path: full_path,
                    label: f.label.clone(),
                    kind: DiagnosticKind::InvalidValue,
                    message: format!("「{}」の選択状態が曖昧または不正です", f.label),
                });
                return None;
            }
            if let Some((opt, addr)) = selected.first() {
                Some((Value::String((*opt).clone()), addr.clone()))
            } else {
                if f.constraints.required {
                    ctx.diagnostics.push(Diagnostic {
                        path: full_path,
                        label: f.label.clone(),
                        kind: DiagnosticKind::MissingRequired,
                        message: format!("「{}」が未選択です", f.label),
                    });
                }
                None
            }
        }
        Codec::SplitDigits { .. } => {
            let mut joined = String::new();
            let mut parts_summary = Vec::new();
            for anchor in &f.anchors {
                let (r, c) = resolve_anchor_cell(ctx.presentation, ctx.slide, anchor)?;
                if let Some(t) = read_cell_text(ctx.sheet, r, c) {
                    joined.push_str(t.trim());
                }
                parts_summary.push(anchor.summary());
            }
            if joined.is_empty() {
                if f.constraints.required {
                    ctx.diagnostics.push(Diagnostic {
                        path: full_path,
                        label: f.label.clone(),
                        kind: DiagnosticKind::MissingRequired,
                        message: format!("「{}」が空欄です", f.label),
                    });
                }
                None
            } else {
                Some((Value::String(joined), parts_summary.join("-")))
            }
        }
        Codec::CodeMap { map, fallback_raw } => {
            let anchor = f.anchors.first()?;
            let (r, c) = resolve_anchor_cell(ctx.presentation, ctx.slide, anchor)?;
            let raw = read_cell_text(ctx.sheet, r, c)?;
            let key = raw.trim();
            if let Some(mapped) = map.get(key) {
                Some((Value::String(mapped.clone()), anchor.summary()))
            } else if *fallback_raw {
                Some((Value::String(key.to_string()), anchor.summary()))
            } else {
                ctx.diagnostics.push(Diagnostic {
                    path: full_path,
                    label: f.label.clone(),
                    kind: DiagnosticKind::UnsupportedOption,
                    message: format!("「{}」のコード '{key}' は未定義です", f.label),
                });
                None
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 2. Plan & Apply (DocumentPayload -> DiffPlan -> 1-Undo Command)
// ---------------------------------------------------------------------------

struct PlanCtx<'a> {
    presentation: &'a Presentation,
    slide: SlideId,
    sheet: &'a Sheet,
    spec: &'a BindingSpec,
    payload: &'a DocumentPayload,
    fields: Vec<PlannedField>,
    diagnostics: Vec<Diagnostic>,
}

/// Evaluates how `payload` would be written into `sheet` under `spec`, without mutating the sheet.
pub fn plan_apply_sheet(
    presentation: &Presentation,
    slide: SlideId,
    spec: &BindingSpec,
    payload: &DocumentPayload,
) -> DiffPlan {
    let Some(selected) = presentation.slide(slide) else {
        return empty_blocked_plan(spec, "Slide not found");
    };
    let Some(sheet) = sheet_of_slide(selected) else {
        return empty_blocked_plan(spec, "Selected slide is not a worksheet");
    };

    let mut ctx = PlanCtx {
        presentation,
        slide,
        sheet,
        spec,
        payload,
        fields: Vec::new(),
        diagnostics: Vec::new(),
    };

    for node in &spec.nodes {
        plan_node(&mut ctx, "", &payload.data, node);
    }

    let ready_count = ctx
        .fields
        .iter()
        .filter(|f| f.status == FieldPlanStatus::Ready)
        .count();
    let occupied_count = ctx
        .fields
        .iter()
        .filter(|f| f.status == FieldPlanStatus::Occupied)
        .count();
    let blocked_count = ctx
        .fields
        .iter()
        .filter(|f| f.status == FieldPlanStatus::BlockedTarget)
        .count();
    let overflow_count = ctx
        .diagnostics
        .iter()
        .filter(|d| matches!(d.kind, DiagnosticKind::SlotOverflow { .. } | DiagnosticKind::TooLong { .. }))
        .count();

    let preview_id = compute_preview_id(sheet, spec, &ctx.fields, &ctx.diagnostics);

    DiffPlan {
        spec_id: spec.id.clone(),
        preview_id,
        fields: ctx.fields,
        diagnostics: ctx.diagnostics,
        ready_count,
        occupied_count,
        blocked_count,
        overflow_count,
    }
}

fn empty_blocked_plan(spec: &BindingSpec, reason: &str) -> DiffPlan {
    DiffPlan {
        spec_id: spec.id.clone(),
        preview_id: String::new(),
        fields: Vec::new(),
        diagnostics: vec![Diagnostic {
            path: String::new(),
            label: spec.title.clone(),
            kind: DiagnosticKind::BlockedTarget,
            message: reason.to_string(),
        }],
        ready_count: 0,
        occupied_count: 0,
        blocked_count: 1,
        overflow_count: 0,
    }
}

fn compute_preview_id(
    sheet: &Sheet,
    spec: &BindingSpec,
    fields: &[PlannedField],
    diagnostics: &[Diagnostic],
) -> String {
    let mut h = Sha256::new();
    h.update(b"sorane-binding-ir-plan-v1");
    h.update(spec.id.as_bytes());
    h.update(spec.version.as_bytes());
    for cell in &sheet.cells {
        h.update(cell.row.to_le_bytes());
        h.update(cell.column.to_le_bytes());
        h.update(cell.text.as_bytes());
    }
    if let Ok(json_fields) = serde_json::to_vec(fields) {
        h.update(&json_fields);
    }
    if let Ok(json_diags) = serde_json::to_vec(diagnostics) {
        h.update(&json_diags);
    }
    format!("{:x}", h.finalize())
}

fn plan_node(ctx: &mut PlanCtx<'_>, prefix: &str, scope_data: &Value, node: &BindingNode) {
    match node {
        BindingNode::Field(f) => plan_field(ctx, prefix, scope_data, f),
        BindingNode::OneOf(oo) => plan_one_of(ctx, prefix, scope_data, oo),
        BindingNode::SlotTable(st) => plan_slot_table(ctx, prefix, scope_data, st),
        BindingNode::Group(_) => {}
    }
}

fn plan_one_of(ctx: &mut PlanCtx<'_>, prefix: &str, scope_data: &Value, oo: &OneOfBinding) {
    let base = join_path(prefix, &oo.path);
    let Some(branch_obj) = json_get_path(scope_data, &oo.path) else {
        ctx.diagnostics.push(Diagnostic {
            path: base,
            label: oo.label.clone(),
            kind: DiagnosticKind::MissingRequired,
            message: format!("「{}」のデータが未指定です", oo.label),
        });
        return;
    };
    let Some(disc) = branch_obj.get(&oo.discriminator).and_then(Value::as_str) else {
        ctx.diagnostics.push(Diagnostic {
            path: join_path(&base, &oo.discriminator),
            label: oo.label.clone(),
            kind: DiagnosticKind::InvalidValue,
            message: format!("「{}」の識別子 '{}' が見つかりません", oo.label, oo.discriminator),
        });
        return;
    };
    let Some(branch) = oo.branches.iter().find(|b| b.name == disc) else {
        ctx.diagnostics.push(Diagnostic {
            path: join_path(&base, &oo.discriminator),
            label: oo.label.clone(),
            kind: DiagnosticKind::UnsupportedOption,
            message: format!("「{}」の区分 '{disc}' は未対応です", oo.label),
        });
        return;
    };
    for child in &branch.nodes {
        plan_node(ctx, &base, branch_obj, child);
    }
}

fn plan_slot_table(ctx: &mut PlanCtx<'_>, prefix: &str, scope_data: &Value, st: &SlotTableBinding) {
    let table_path = join_path(prefix, &st.path);
    let items: Vec<(usize, &Value)> = match json_get_path(scope_data, &st.path) {
        Some(Value::Array(arr)) => arr
            .iter()
            .enumerate()
            .filter(|(_, item)| match &st.filter_equals {
                None => true,
                Some((key, expected)) => json_get_path(item, key)
                    .and_then(Value::as_str)
                    .is_some_and(|actual| actual == expected),
            })
            .collect(),
        _ => Vec::new(),
    };

    if items.len() > st.slots.len() {
        ctx.diagnostics.push(Diagnostic {
            path: table_path.clone(),
            label: st.label.clone(),
            kind: DiagnosticKind::SlotOverflow {
                capacity: st.slots.len(),
                actual: items.len(),
            },
            message: format!(
                "「{}」の固定枠({}件)に対して{}件の明細があります。切り捨てず別紙・合算の確認が必要です",
                st.label,
                st.slots.len(),
                items.len()
            ),
        });
        return;
    }

    for (slot_idx, (src_idx, item_val)) in items.into_iter().enumerate() {
        let slot = &st.slots[slot_idx];
        let prov_prefix = format!("{table_path}.{src_idx}");
        for f in &slot.fields {
            plan_field_with_prov_prefix(ctx, &prov_prefix, item_val, f);
        }
    }
}

fn plan_field(ctx: &mut PlanCtx<'_>, prefix: &str, scope_data: &Value, f: &FieldBinding) {
    plan_field_with_prov_prefix(ctx, prefix, scope_data, f);
}

fn plan_field_with_prov_prefix(
    ctx: &mut PlanCtx<'_>,
    prov_prefix: &str,
    scope_data: &Value,
    f: &FieldBinding,
) {
    if matches!(f.codec, Codec::Constant { .. }) {
        return;
    }
    let full_path = join_path(prov_prefix, &f.path);
    let provenance = ctx.payload.provenance.get(&full_path).cloned();

    let Some(raw_val) = json_get_path(scope_data, &f.path) else {
        let summary = field_anchor_summary(f);
        if f.constraints.required {
            ctx.diagnostics.push(Diagnostic {
                path: full_path.clone(),
                label: f.label.clone(),
                kind: DiagnosticKind::MissingRequired,
                message: format!("必須項目「{}」の入力値がありません", f.label),
            });
        }
        ctx.fields.push(PlannedField {
            path: full_path,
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
        return;
    };

    let built = build_field_cell_edits(ctx.presentation, ctx.slide, f, raw_val);
    let summary = field_anchor_summary(f);
    let (edits, proposed_display) = match built {
        Ok(pair) => pair,
        Err(msg) => {
            ctx.diagnostics.push(Diagnostic {
                path: full_path.clone(),
                label: f.label.clone(),
                kind: DiagnosticKind::InvalidValue,
                message: format!("「{}」: {msg}", f.label),
            });
            ctx.fields.push(PlannedField {
                path: full_path,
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
            return;
        }
    };

    let char_count = count_display_graphemes(&proposed_display);
    if let Some(max) = f.constraints.max_chars
        && char_count > max
    {
        ctx.diagnostics.push(Diagnostic {
            path: full_path.clone(),
            label: f.label.clone(),
            kind: DiagnosticKind::TooLong {
                chars: char_count,
                max,
            },
            message: format!("「{}」が字数上限({max})を超過しています({char_count}文字)", f.label),
        });
        ctx.fields.push(PlannedField {
            path: full_path,
            label: f.label.clone(),
            anchor_summary: summary,
            current_display: String::new(),
            proposed_display: Some(proposed_display),
            proposed_value: Some(raw_val.clone()),
            provenance,
            status: FieldPlanStatus::Overflow,
            char_count,
            max_chars: f.constraints.max_chars,
            cell_edits: Vec::new(),
            text_edits: Vec::new(),
        });
        return;
    }

    // Check guardrails on every target cell.
    let mut blocked = false;
    let mut occupied = false;
    let mut current_parts = Vec::new();
    for &(r, c, _) in &edits {
        if is_in_excluded(&ctx.spec.boundaries.excluded, r, c) || is_cell_blocked(ctx.sheet, r, c) {
            blocked = true;
        }
        if let Some(cur) = read_cell_text(ctx.sheet, r, c) {
            // For RadioMark, default unchecked mark `□` is treated as blank/ready.
            let is_unchecked_mark = matches!(&f.codec, Codec::RadioMark { unchecked, .. } if cur.trim() == unchecked);
            if !is_unchecked_mark {
                occupied = true;
                current_parts.push(cur);
            }
        }
    }

    let status = if blocked {
        ctx.diagnostics.push(Diagnostic {
            path: full_path.clone(),
            label: f.label.clone(),
            kind: DiagnosticKind::BlockedTarget,
            message: format!("「{}」({})は保護・数式・除外領域・非左上結合セルのため書き込めません", f.label, summary),
        });
        FieldPlanStatus::BlockedTarget
    } else if occupied {
        FieldPlanStatus::Occupied
    } else {
        FieldPlanStatus::Ready
    };

    ctx.fields.push(PlannedField {
        path: full_path,
        label: f.label.clone(),
        anchor_summary: summary,
        current_display: current_parts.join(" / "),
        proposed_display: Some(proposed_display),
        proposed_value: Some(raw_val.clone()),
        provenance,
        status,
        char_count,
        max_chars: f.constraints.max_chars,
        cell_edits: if blocked { Vec::new() } else { edits },
        text_edits: Vec::new(),
    });
}

fn field_anchor_summary(f: &FieldBinding) -> String {
    match &f.codec {
        Codec::RadioMark { options, .. } => options
            .values()
            .map(Anchor::summary)
            .collect::<Vec<_>>()
            .join(", "),
        _ => f
            .anchors
            .iter()
            .map(Anchor::summary)
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn build_field_cell_edits(
    presentation: &Presentation,
    slide: SlideId,
    f: &FieldBinding,
    val: &Value,
) -> Result<(Vec<(u32, u32, CellValue)>, String), String> {
    match &f.codec {
        Codec::Text { .. } => {
            let s = value_as_display_string(val).ok_or("expected text scalar")?;
            let mut edits = Vec::new();
            for anchor in &f.anchors {
                let (r, c) = resolve_anchor_cell(presentation, slide, anchor)
                    .ok_or_else(|| format!("unresolved anchor {}", anchor.summary()))?;
                edits.push((r, c, CellValue::Text(s.clone())));
            }
            if edits.is_empty() {
                return Err("no anchors configured".into());
            }
            Ok((edits, s))
        }
        Codec::Integer => {
            let n = match val {
                Value::Number(num) => num
                    .as_i64()
                    .ok_or_else(|| format!("expected integer, got {num}"))?,
                Value::String(s) => s
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| format!("invalid integer '{s}'"))?,
                _ => return Err("expected integer".into()),
            };
            if f.constraints.min_int.is_some_and(|min| n < min)
                || f.constraints.max_int.is_some_and(|max| n > max)
            {
                return Err(format!("integer {n} out of allowed bounds"));
            }
            let mut edits = Vec::new();
            for anchor in &f.anchors {
                let (r, c) = resolve_anchor_cell(presentation, slide, anchor)
                    .ok_or_else(|| format!("unresolved anchor {}", anchor.summary()))?;
                edits.push((r, c, CellValue::Number(n as f64)));
            }
            Ok((edits, n.to_string()))
        }
        Codec::Bool => {
            let b = val.as_bool().ok_or("expected boolean")?;
            let mut edits = Vec::new();
            for anchor in &f.anchors {
                let (r, c) = resolve_anchor_cell(presentation, slide, anchor)
                    .ok_or_else(|| format!("unresolved anchor {}", anchor.summary()))?;
                edits.push((r, c, CellValue::Bool(b)));
            }
            Ok((edits, if b { "true" } else { "false" }.to_string()))
        }
        Codec::Constant { value } => Ok((Vec::new(), value.clone())),
        Codec::DateIso => {
            let s = value_as_display_string(val).ok_or("expected date string")?;
            let d = parse_date_ymd(&s).ok_or_else(|| format!("invalid date '{s}'"))?;
            let formatted = format!("{:04}-{:02}-{:02}", d.year, d.month, d.day);
            let mut edits = Vec::new();
            for anchor in &f.anchors {
                let (r, c) = resolve_anchor_cell(presentation, slide, anchor)
                    .ok_or_else(|| format!("unresolved anchor {}", anchor.summary()))?;
                edits.push((r, c, CellValue::Text(formatted.clone())));
            }
            Ok((edits, formatted))
        }
        Codec::DateJa => {
            let s = value_as_display_string(val).ok_or("expected date string")?;
            let d = parse_date_ymd(&s).ok_or_else(|| format!("invalid date '{s}'"))?;
            let formatted = format_date_ja(d);
            let mut edits = Vec::new();
            for anchor in &f.anchors {
                let (r, c) = resolve_anchor_cell(presentation, slide, anchor)
                    .ok_or_else(|| format!("unresolved anchor {}", anchor.summary()))?;
                edits.push((r, c, CellValue::Text(formatted.clone())));
            }
            Ok((edits, formatted))
        }
        Codec::SplitDateYmd => {
            if f.anchors.len() != 3 {
                return Err("SplitDateYmd requires 3 anchors (Y, M, D)".into());
            }
            let s = value_as_display_string(val).ok_or("expected date string")?;
            let d = parse_date_ymd(&s).ok_or_else(|| format!("invalid date '{s}'"))?;
            let (yr, yc) = resolve_anchor_cell(presentation, slide, &f.anchors[0])
                .ok_or("unresolved year anchor")?;
            let (mr, mc) = resolve_anchor_cell(presentation, slide, &f.anchors[1])
                .ok_or("unresolved month anchor")?;
            let (dr, dc) = resolve_anchor_cell(presentation, slide, &f.anchors[2])
                .ok_or("unresolved day anchor")?;
            Ok((
                vec![
                    (yr, yc, CellValue::Number(d.year as f64)),
                    (mr, mc, CellValue::Number(d.month as f64)),
                    (dr, dc, CellValue::Number(d.day as f64)),
                ],
                format!("{:04}-{:02}-{:02}", d.year, d.month, d.day),
            ))
        }
        Codec::SplitDateEra { has_era_anchor } => {
            let expected = if *has_era_anchor { 4 } else { 3 };
            if f.anchors.len() != expected {
                return Err("SplitDateEra anchor count mismatch".into());
            }
            let s = value_as_display_string(val).ok_or("expected date string")?;
            let d: SimpleDate = parse_date_ymd(&s).ok_or_else(|| format!("invalid date '{s}'"))?;
            let (era_name, era_year, m, day_num) =
                to_japanese_era(d).ok_or("date out of Japanese era range")?;
            let mut edits = Vec::new();
            let offset = if *has_era_anchor {
                let (er, ec) = resolve_anchor_cell(presentation, slide, &f.anchors[0])
                    .ok_or("unresolved era anchor")?;
                edits.push((er, ec, CellValue::Text(era_name.to_string())));
                1
            } else {
                0
            };
            let (yr, yc) = resolve_anchor_cell(presentation, slide, &f.anchors[offset])
                .ok_or("unresolved era year anchor")?;
            let (mr, mc) = resolve_anchor_cell(presentation, slide, &f.anchors[offset + 1])
                .ok_or("unresolved month anchor")?;
            let (dr, dc) = resolve_anchor_cell(presentation, slide, &f.anchors[offset + 2])
                .ok_or("unresolved day anchor")?;
            edits.push((yr, yc, CellValue::Number(era_year as f64)));
            edits.push((mr, mc, CellValue::Number(m as f64)));
            edits.push((dr, dc, CellValue::Number(day_num as f64)));
            Ok((edits, format_date_ja(d)))
        }
        Codec::RadioMark {
            checked,
            unchecked,
            options,
        } => {
            let chosen = value_as_display_string(val).ok_or("expected option string")?;
            if !options.contains_key(&chosen) {
                return Err(format!("unknown radio option '{chosen}'"));
            }
            let mut edits = Vec::new();
            for (opt_key, anchor) in options {
                let (r, c) = resolve_anchor_cell(presentation, slide, anchor)
                    .ok_or_else(|| format!("unresolved radio anchor {}", anchor.summary()))?;
                let mark = if opt_key == &chosen {
                    checked.clone()
                } else {
                    unchecked.clone()
                };
                edits.push((r, c, CellValue::Text(mark)));
            }
            Ok((edits, chosen))
        }
        Codec::SplitDigits { lengths } => {
            if f.anchors.len() != lengths.len() {
                return Err("SplitDigits anchor/length mismatch".into());
            }
            let raw = value_as_display_string(val).ok_or("expected string")?;
            let digits: Vec<char> = raw.chars().filter(|c| c.is_ascii_digit()).collect();
            let total: usize = lengths.iter().sum();
            if digits.len() != total {
                return Err(format!("expected {total} digits, got {}", digits.len()));
            }
            let mut edits = Vec::new();
            let mut offset = 0;
            for (anchor, &len) in f.anchors.iter().zip(lengths.iter()) {
                let (r, c) = resolve_anchor_cell(presentation, slide, anchor)
                    .ok_or_else(|| format!("unresolved digit anchor {}", anchor.summary()))?;
                let part: String = digits[offset..offset + len].iter().collect();
                offset += len;
                edits.push((r, c, CellValue::Text(part)));
            }
            let disp: String = digits.into_iter().collect();
            Ok((edits, disp))
        }
        Codec::CodeMap { map, fallback_raw } => {
            let s = value_as_display_string(val).ok_or("expected string")?;
            // Reverse lookup canonical -> document code when writing.
            let encoded = map
                .iter()
                .find_map(|(code, canonical)| (canonical == &s).then(|| code.clone()))
                .or_else(|| fallback_raw.then_some(s.clone()))
                .ok_or_else(|| format!("unmapped canonical value '{s}'"))?;
            let mut edits = Vec::new();
            for anchor in &f.anchors {
                let (r, c) = resolve_anchor_cell(presentation, slide, anchor)
                    .ok_or_else(|| format!("unresolved anchor {}", anchor.summary()))?;
                edits.push((r, c, CellValue::Text(encoded.clone())));
            }
            Ok((edits, encoded))
        }
    }
}

/// Converts approved fields in a [`DiffPlan`] into a single 1-Undo `Command::Sheet(SheetCommand::SetCells)`.
///
/// Refuses to emit a command if `plan.has_blocking_diagnostics()` is true or if the
/// worksheet snapshot has drifted since `plan` was generated.
pub fn build_sheet_apply_command(
    presentation: &Presentation,
    slide: SlideId,
    spec: &BindingSpec,
    plan: &DiffPlan,
    selected_paths: Option<&BTreeSet<String>>,
    allow_overwrite: bool,
) -> Result<(Command, usize), String> {
    if plan.has_blocking_diagnostics() {
        let first = &plan.diagnostics[0];
        return Err(format!("Plan has blocking diagnostic ({}): {}", first.path, first.message));
    }
    let selected = presentation
        .slide(slide)
        .ok_or_else(|| "Slide not found".to_string())?;
    let sheet = sheet_of_slide(selected).ok_or_else(|| "Not a worksheet".to_string())?;
    let current_preview = compute_preview_id(sheet, spec, &plan.fields, &plan.diagnostics);
    if current_preview != plan.preview_id {
        return Err("Worksheet changed since preview; regenerate DiffPlan before applying".into());
    }

    let mut edits = Vec::new();
    let mut applied_fields = 0usize;
    for field in &plan.fields {
        if let Some(sel) = selected_paths
            && !sel.contains(&field.path)
        {
            continue;
        }
        let allowed = field.status == FieldPlanStatus::Ready
            || (allow_overwrite && field.status == FieldPlanStatus::Occupied);
        if !allowed || field.cell_edits.is_empty() {
            continue;
        }
        for (r, c, cv) in &field.cell_edits {
            edits.push(CellEdit {
                row: *r,
                column: *c,
                input: CellInput::Value(cv.clone()),
            });
        }
        applied_fields += 1;
    }

    if edits.is_empty() {
        return Err(format!(
            "No applicable cells selected (sheet has {} ready fields)",
            plan.ready_count
        ));
    }
    let _ = cell_name; // keep import clean if needed later
    Ok((
        Command::Sheet(SheetCommand::SetCells {
            sheet: slide,
            edits,
        }),
        applied_fields,
    ))
}
