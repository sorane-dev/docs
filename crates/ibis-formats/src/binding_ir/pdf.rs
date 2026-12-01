// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Bidirectional PDF AcroForm engine for [`BindingSpec`]:
//! - `extract_pdf`: AcroForm PDF bytes -> [`DocumentPayload`] with provenance & diagnostics
//! - `plan_apply_pdf`: [`DocumentPayload`] -> [`DiffPlan`] with `SlotOverflow`, `MaxLen`/`max_chars`, and `preview_id`
//! - `apply_pdf_plan`: [`DiffPlan`] -> incrementally saved PDF bytes (UTF-16BE Japanese & ASCII safe)

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::form_assist::{
    SimpleDate, format_date_ja, inspect_pdf_form_fields, parse_date_ymd, sha256_hex,
    to_japanese_era, value_as_display_string,
};

use super::{
    Anchor, BindingNode, BindingSpec, Codec, Diagnostic, DiagnosticKind, DiffPlan,
    DocumentPayload, FieldBinding, FieldPlanStatus, OneOfBinding, PlannedField, Provenance,
    SlotTableBinding, TrustLevel, count_display_graphemes, json_get_path, json_set_path,
};

struct PdfFieldMeta {
    current_value: String,
    max_len: Option<usize>,
}

fn load_pdf_field_map(bytes: Vec<u8>) -> Result<BTreeMap<String, PdfFieldMeta>, String> {
    let (_, targets) = inspect_pdf_form_fields(bytes)?;
    let mut map = BTreeMap::new();
    for t in targets {
        map.insert(
            t.name,
            PdfFieldMeta {
                current_value: t.current_value,
                max_len: t.max_len,
            },
        );
    }
    Ok(map)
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

fn pdf_anchor_name(anchor: &Anchor) -> Option<&str> {
    match anchor {
        Anchor::PdfAcroField(name) => Some(name.as_str()),
        _ => None,
    }
}

fn read_pdf_text<'a>(fields: &'a BTreeMap<String, PdfFieldMeta>, name: &str) -> Option<&'a str> {
    fields
        .get(name)
        .map(|m| m.current_value.trim())
        .filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------------------
// 1. Extract (PDF AcroForm -> DocumentPayload)
// ---------------------------------------------------------------------------

struct PdfExtractCtx<'a> {
    fields: &'a BTreeMap<String, PdfFieldMeta>,
    source_id: &'a str,
    source_sha256: String,
    data: Value,
    provenance: BTreeMap<String, Provenance>,
    diagnostics: Vec<Diagnostic>,
}

/// Deterministically extracts structured JSON + provenance from a PDF AcroForm document.
pub fn extract_pdf(
    bytes: &[u8],
    source_id: &str,
    spec: &BindingSpec,
) -> Result<DocumentPayload, String> {
    let source_sha256 = sha256_hex(bytes);
    let field_map = load_pdf_field_map(bytes.to_vec())?;
    let mut ctx = PdfExtractCtx {
        fields: &field_map,
        source_id,
        source_sha256,
        data: Value::Object(Map::new()),
        provenance: BTreeMap::new(),
        diagnostics: Vec::new(),
    };

    for node in &spec.nodes {
        extract_node(&mut ctx, "", node);
    }

    Ok(DocumentPayload {
        spec_id: spec.id.clone(),
        data: ctx.data,
        provenance: ctx.provenance,
        diagnostics: ctx.diagnostics,
    })
}

fn extract_node(ctx: &mut PdfExtractCtx<'_>, prefix: &str, node: &BindingNode) {
    match node {
        BindingNode::Field(f) => {
            if let Some((val, anchor_str)) = extract_field_value(ctx, prefix, f) {
                let full_path = join_path(prefix, &f.path);
                json_set_path(&mut ctx.data, &full_path, val);
                ctx.provenance.insert(
                    full_path,
                    Provenance {
                        source_id: ctx.source_id.to_string(),
                        source_sha256: ctx.source_sha256.clone(),
                        anchor: anchor_str,
                        trust: TrustLevel::Extracted,
                    },
                );
            }
        }
        BindingNode::SlotTable(st) => extract_slot_table(ctx, prefix, st),
        BindingNode::OneOf(oo) => extract_one_of(ctx, prefix, oo),
        BindingNode::Group(_) => {}
    }
}

fn branch_has_activity(ctx: &PdfExtractCtx<'_>, nodes: &[BindingNode]) -> bool {
    nodes.iter().any(|n| match n {
        BindingNode::Field(f) => {
            !matches!(f.codec, Codec::Constant { .. })
                && f.anchors
                    .iter()
                    .filter_map(pdf_anchor_name)
                    .any(|name| read_pdf_text(ctx.fields, name).is_some())
        }
        BindingNode::OneOf(oo) => oo.branches.iter().any(|b| branch_has_activity(ctx, &b.nodes)),
        BindingNode::SlotTable(st) => st.slots.iter().any(|slot| {
            slot.fields.iter().any(|f| {
                f.anchors
                    .iter()
                    .filter_map(pdf_anchor_name)
                    .any(|name| read_pdf_text(ctx.fields, name).is_some())
            })
        }),
        BindingNode::Group(_) => false,
    })
}

fn extract_one_of(ctx: &mut PdfExtractCtx<'_>, prefix: &str, oo: &OneOfBinding) {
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
            message: format!("「{}」の区分判定が曖昧です ({})", oo.label, names.join(", ")),
        });
        return;
    }
    let chosen = filled[0];
    json_set_path(
        &mut ctx.data,
        &join_path(&base, &oo.discriminator),
        Value::String(chosen.name.clone()),
    );
    for child in &chosen.nodes {
        extract_node(ctx, &base, child);
    }
}

fn extract_slot_table(ctx: &mut PdfExtractCtx<'_>, prefix: &str, st: &SlotTableBinding) {
    let table_path = join_path(prefix, &st.path);
    let mut rows = match json_get_path(&ctx.data, &table_path) {
        Some(Value::Array(existing)) => existing.clone(),
        _ => Vec::new(),
    };
    for slot in &st.slots {
        let any_filled = slot.fields.iter().any(|f| {
            !matches!(f.codec, Codec::Constant { .. })
                && f.anchors
                    .iter()
                    .filter_map(pdf_anchor_name)
                    .any(|name| read_pdf_text(ctx.fields, name).is_some())
        });
        if !any_filled {
            continue;
        }
        let idx = rows.len();
        let item_prefix = format!("{table_path}.{idx}");
        let mut row_val = Value::Object(Map::new());
        if let Some((filter_key, filter_val)) = &st.filter_equals {
            json_set_path(&mut row_val, filter_key, Value::String(filter_val.clone()));
        }
        for f in &slot.fields {
            if let Some((v, anchor_str)) = extract_field_value(ctx, &item_prefix, f) {
                json_set_path(&mut row_val, &f.path, v);
                ctx.provenance.insert(
                    join_path(&item_prefix, &f.path),
                    Provenance {
                        source_id: ctx.source_id.to_string(),
                        source_sha256: ctx.source_sha256.clone(),
                        anchor: anchor_str,
                        trust: TrustLevel::Extracted,
                    },
                );
            }
        }
        rows.push(row_val);
    }
    json_set_path(&mut ctx.data, &table_path, Value::Array(rows));
}

fn extract_field_value(
    ctx: &mut PdfExtractCtx<'_>,
    prefix: &str,
    f: &FieldBinding,
) -> Option<(Value, String)> {
    let full_path = join_path(prefix, &f.path);
    match &f.codec {
        Codec::Constant { value } => Some((Value::String(value.clone()), "constant".into())),
        Codec::SplitDateYmd => {
            if f.anchors.len() != 3 {
                return None;
            }
            let n0 = pdf_anchor_name(&f.anchors[0])?;
            let n1 = pdf_anchor_name(&f.anchors[1])?;
            let n2 = pdf_anchor_name(&f.anchors[2])?;
            let summary = format!("pdf:{n0}/{n1}/{n2}");
            match (
                read_pdf_text(ctx.fields, n0),
                read_pdf_text(ctx.fields, n1),
                read_pdf_text(ctx.fields, n2),
            ) {
                (None, None, None) => {
                    if f.constraints.required {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::MissingRequired,
                            message: format!("必須日付欄「{}」({summary})が空欄です", f.label),
                        });
                    }
                    None
                }
                (Some(ys), Some(ms), Some(ds)) => {
                    if let (Ok(y), Ok(m), Ok(d)) = (ys.parse::<i32>(), ms.parse::<u32>(), ds.parse::<u32>())
                        && let Some(date) = NaiveDate::from_ymd_opt(y, m, d)
                    {
                        Some((Value::String(date.format("%Y-%m-%d").to_string()), summary))
                    } else {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::InvalidValue,
                            message: format!("「{}」の日付が不正です: {ys}-{ms}-{ds}", f.label),
                        });
                        None
                    }
                }
                _ => {
                    ctx.diagnostics.push(Diagnostic {
                        path: full_path,
                        label: f.label.clone(),
                        kind: DiagnosticKind::InvalidValue,
                        message: format!("「{}」の年月日が不完全です", f.label),
                    });
                    None
                }
            }
        }
        Codec::SplitDigits { .. } => {
            let mut joined = String::new();
            let mut names = Vec::new();
            for a in &f.anchors {
                let name = pdf_anchor_name(a)?;
                if let Some(t) = read_pdf_text(ctx.fields, name) {
                    joined.push_str(t);
                }
                names.push(name);
            }
            if joined.is_empty() {
                if f.constraints.required {
                    ctx.diagnostics.push(Diagnostic {
                        path: full_path,
                        label: f.label.clone(),
                        kind: DiagnosticKind::MissingRequired,
                        message: format!("必須項目「{}」が空欄です", f.label),
                    });
                }
                None
            } else {
                Some((Value::String(joined), format!("pdf:{}", names.join("-"))))
            }
        }
        _ => {
            let anchor = f.anchors.first()?;
            let name = pdf_anchor_name(anchor)?;
            let summary = anchor.summary();
            let Some(raw) = read_pdf_text(ctx.fields, name) else {
                if f.constraints.required {
                    ctx.diagnostics.push(Diagnostic {
                        path: full_path,
                        label: f.label.clone(),
                        kind: DiagnosticKind::MissingRequired,
                        message: format!("必須欄「{}」({summary})が空欄です", f.label),
                    });
                }
                return None;
            };
            match &f.codec {
                Codec::Text { .. } => Some((Value::String(raw.to_string()), summary)),
                Codec::Integer => match raw.replace(',', "").parse::<i64>() {
                    Ok(n) => {
                        if f.constraints.min_int.is_some_and(|min| n < min)
                            || f.constraints.max_int.is_some_and(|max| n > max)
                        {
                            ctx.diagnostics.push(Diagnostic {
                                path: full_path,
                                label: f.label.clone(),
                                kind: DiagnosticKind::InvalidValue,
                                message: format!("「{}」の値 {n} が範囲外です", f.label),
                            });
                            return None;
                        }
                        Some((json!(n), summary))
                    }
                    Err(_) => {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::InvalidValue,
                            message: format!("「{}」を整数として解釈できません: '{raw}'", f.label),
                        });
                        None
                    }
                },
                Codec::Bool => Some((
                    Value::Bool(matches!(raw.to_ascii_lowercase().as_str(), "true" | "1" | "☑" | "yes")),
                    summary,
                )),
                Codec::DateIso | Codec::DateJa => {
                    if let Some(d) = parse_date_ymd(raw) {
                        Some((
                            Value::String(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)),
                            summary,
                        ))
                    } else {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::InvalidValue,
                            message: format!("「{}」の日付を解釈できません: '{raw}'", f.label),
                        });
                        None
                    }
                }
                Codec::CodeMap { map, fallback_raw } => {
                    if let Some(mapped) = map.get(raw) {
                        Some((Value::String(mapped.clone()), summary))
                    } else if *fallback_raw {
                        Some((Value::String(raw.to_string()), summary))
                    } else {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::UnsupportedOption,
                            message: format!("「{}」のコード '{raw}' は未対応です", f.label),
                        });
                        None
                    }
                }
                _ => None,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 2. Plan & Apply (DocumentPayload -> DiffPlan -> Incremental PDF bytes)
// ---------------------------------------------------------------------------

struct PdfPlanCtx<'a> {
    pdf_fields: &'a BTreeMap<String, PdfFieldMeta>,
    payload: &'a DocumentPayload,
    fields: Vec<PlannedField>,
    diagnostics: Vec<Diagnostic>,
}

/// Evaluates how `payload` maps onto PDF AcroForm fields without modifying the PDF.
pub fn plan_apply_pdf(
    bytes: &[u8],
    spec: &BindingSpec,
    payload: &DocumentPayload,
) -> Result<DiffPlan, String> {
    let pdf_sha256 = sha256_hex(bytes);
    let pdf_fields = load_pdf_field_map(bytes.to_vec())?;
    let mut ctx = PdfPlanCtx {
        pdf_fields: &pdf_fields,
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

    let preview_id = compute_pdf_preview_id(&pdf_sha256, spec, &ctx.fields, &ctx.diagnostics);
    Ok(DiffPlan {
        spec_id: spec.id.clone(),
        preview_id,
        fields: ctx.fields,
        diagnostics: ctx.diagnostics,
        ready_count,
        occupied_count,
        blocked_count,
        overflow_count,
    })
}

fn compute_pdf_preview_id(
    pdf_sha256: &str,
    spec: &BindingSpec,
    fields: &[PlannedField],
    diagnostics: &[Diagnostic],
) -> String {
    let mut h = Sha256::new();
    h.update(b"sorane-binding-ir-pdf-plan-v1");
    h.update(pdf_sha256.as_bytes());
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

fn plan_node(ctx: &mut PdfPlanCtx<'_>, prefix: &str, scope_data: &Value, node: &BindingNode) {
    match node {
        BindingNode::Field(f) => plan_field(ctx, prefix, scope_data, f),
        BindingNode::OneOf(oo) => {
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
        BindingNode::SlotTable(st) => {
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
                    path: table_path,
                    label: st.label.clone(),
                    kind: DiagnosticKind::SlotOverflow {
                        capacity: st.slots.len(),
                        actual: items.len(),
                    },
                    message: format!(
                        "PDF「{}」の固定枠({}件)に対して{}件の明細があります。切り捨てず別紙の確認が必要です",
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
                    plan_field(ctx, &prov_prefix, item_val, f);
                }
            }
        }
        BindingNode::Group(_) => {}
    }
}

fn plan_field(ctx: &mut PdfPlanCtx<'_>, prov_prefix: &str, scope_data: &Value, f: &FieldBinding) {
    if matches!(f.codec, Codec::Constant { .. }) {
        return;
    }
    let full_path = join_path(prov_prefix, &f.path);
    let provenance = ctx.payload.provenance.get(&full_path).cloned();
    let summary = f
        .anchors
        .iter()
        .map(Anchor::summary)
        .collect::<Vec<_>>()
        .join(", ");

    let Some(raw_val) = json_get_path(scope_data, &f.path) else {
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

    let (edits, proposed_display) = match build_pdf_text_edits(f, raw_val) {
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

    // Check grapheme limit from spec AND native PDF MaxLen (UTF-16 units) on every target field.
    let char_count = count_display_graphemes(&proposed_display);
    let mut effective_max = f.constraints.max_chars;
    let mut too_long: Option<(usize, usize)> = f
        .constraints
        .max_chars
        .and_then(|max| (char_count > max).then_some((char_count, max)));

    let mut blocked = false;
    let mut occupied = false;
    let mut current_parts = Vec::new();
    for (field_name, value_str) in &edits {
        let Some(meta) = ctx.pdf_fields.get(field_name) else {
            blocked = true;
            continue;
        };
        if let Some(pdf_max) = meta.max_len {
            effective_max = Some(effective_max.map_or(pdf_max, |m| m.min(pdf_max)));
            let utf16_len = value_str.encode_utf16().count();
            if utf16_len > pdf_max && too_long.is_none() {
                too_long = Some((utf16_len, pdf_max));
            }
        }
        if !meta.current_value.trim().is_empty() {
            occupied = true;
            current_parts.push(meta.current_value.trim().to_string());
        }
    }

    if let Some((chars, max)) = too_long {
        ctx.diagnostics.push(Diagnostic {
            path: full_path.clone(),
            label: f.label.clone(),
            kind: DiagnosticKind::TooLong { chars, max },
            message: format!("PDF 欄「{}」({summary})が文字数上限({max})を超過しています({chars})", f.label),
        });
        ctx.fields.push(PlannedField {
            path: full_path,
            label: f.label.clone(),
            anchor_summary: summary,
            current_display: current_parts.join(" / "),
            proposed_display: Some(proposed_display),
            proposed_value: Some(raw_val.clone()),
            provenance,
            status: FieldPlanStatus::Overflow,
            char_count,
            max_chars: effective_max,
            cell_edits: Vec::new(),
            text_edits: Vec::new(),
        });
        return;
    }

    let status = if blocked {
        ctx.diagnostics.push(Diagnostic {
            path: full_path.clone(),
            label: f.label.clone(),
            kind: DiagnosticKind::BlockedTarget,
            message: format!("PDF AcroForm 欄「{}」({summary})が見つかりません", f.label),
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
        max_chars: effective_max,
        cell_edits: Vec::new(),
        text_edits: if blocked { Vec::new() } else { edits },
    });
}

fn build_pdf_text_edits(f: &FieldBinding, val: &Value) -> Result<(Vec<(String, String)>, String), String> {
    match &f.codec {
        Codec::SplitDateYmd => {
            if f.anchors.len() != 3 {
                return Err("SplitDateYmd requires 3 PDF anchors".into());
            }
            let s = value_as_display_string(val).ok_or("expected date string")?;
            let d = parse_date_ymd(&s).ok_or_else(|| format!("invalid date '{s}'"))?;
            let n0 = pdf_anchor_name(&f.anchors[0]).ok_or("expected PdfAcroField")?.to_string();
            let n1 = pdf_anchor_name(&f.anchors[1]).ok_or("expected PdfAcroField")?.to_string();
            let n2 = pdf_anchor_name(&f.anchors[2]).ok_or("expected PdfAcroField")?.to_string();
            Ok((
                vec![
                    (n0, d.year.to_string()),
                    (n1, d.month.to_string()),
                    (n2, d.day.to_string()),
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
            let (era, ey, m, day) = to_japanese_era(d).ok_or("date out of Japanese era range")?;
            let mut edits = Vec::new();
            let offset = if *has_era_anchor {
                let n = pdf_anchor_name(&f.anchors[0]).ok_or("expected PdfAcroField")?;
                edits.push((n.to_string(), era.to_string()));
                1
            } else {
                0
            };
            edits.push((
                pdf_anchor_name(&f.anchors[offset]).ok_or("expected PdfAcroField")?.to_string(),
                ey.to_string(),
            ));
            edits.push((
                pdf_anchor_name(&f.anchors[offset + 1]).ok_or("expected PdfAcroField")?.to_string(),
                m.to_string(),
            ));
            edits.push((
                pdf_anchor_name(&f.anchors[offset + 2]).ok_or("expected PdfAcroField")?.to_string(),
                day.to_string(),
            ));
            Ok((edits, format_date_ja(d)))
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
                let name = pdf_anchor_name(anchor).ok_or("expected PdfAcroField")?;
                let part: String = digits[offset..offset + len].iter().collect();
                offset += len;
                edits.push((name.to_string(), part));
            }
            Ok((edits, digits.into_iter().collect()))
        }
        _ => {
            let formatted = format_scalar_for_text(f, val)?;
            let mut edits = Vec::new();
            for anchor in &f.anchors {
                let name = pdf_anchor_name(anchor)
                    .ok_or_else(|| format!("expected PdfAcroField, got {}", anchor.summary()))?;
                edits.push((name.to_string(), formatted.clone()));
            }
            if edits.is_empty() {
                return Err("no PDF anchors configured".into());
            }
            Ok((edits, formatted))
        }
    }
}

pub(crate) fn format_scalar_for_text(f: &FieldBinding, val: &Value) -> Result<String, String> {
    match &f.codec {
        Codec::Text { .. } => value_as_display_string(val).ok_or_else(|| "expected text".into()),
        Codec::Integer => {
            let n = match val {
                Value::Number(num) => num.as_i64().ok_or("expected integer")?,
                Value::String(s) => s.trim().parse::<i64>().map_err(|_| "invalid integer")?,
                _ => return Err("expected integer".into()),
            };
            if f.constraints.min_int.is_some_and(|min| n < min)
                || f.constraints.max_int.is_some_and(|max| n > max)
            {
                return Err(format!("integer {n} out of allowed bounds"));
            }
            Ok(n.to_string())
        }
        Codec::Bool => {
            let b = val.as_bool().ok_or("expected boolean")?;
            Ok(if b { "☑" } else { "□" }.to_string())
        }
        Codec::Constant { value } => Ok(value.clone()),
        Codec::DateIso => {
            let s = value_as_display_string(val).ok_or("expected date string")?;
            let d = parse_date_ymd(&s).ok_or_else(|| format!("invalid date '{s}'"))?;
            Ok(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day))
        }
        Codec::DateJa => {
            let s = value_as_display_string(val).ok_or("expected date string")?;
            let d = parse_date_ymd(&s).ok_or_else(|| format!("invalid date '{s}'"))?;
            Ok(format_date_ja(d))
        }
        Codec::CodeMap { map, fallback_raw } => {
            let s = value_as_display_string(val).ok_or("expected string")?;
            map.iter()
                .find_map(|(code, canonical)| (canonical == &s).then(|| code.clone()))
                .or_else(|| fallback_raw.then_some(s.clone()))
                .ok_or_else(|| format!("unmapped canonical value '{s}'"))
        }
        _ => Err("unsupported codec for single-anchor text".into()),
    }
}

/// Applies approved fields from a [`DiffPlan`] onto a PDF AcroForm copy (incrementally saved).
///
/// Refuses to write if `plan.has_blocking_diagnostics()` is true or if the PDF bytes
/// changed since `plan.preview_id` was generated.
pub fn apply_pdf_plan(
    bytes: Vec<u8>,
    spec: &BindingSpec,
    plan: &DiffPlan,
    selected_paths: Option<&BTreeSet<String>>,
    allow_overwrite: bool,
) -> Result<(Vec<u8>, usize), String> {
    if plan.has_blocking_diagnostics() {
        let first = &plan.diagnostics[0];
        return Err(format!(
            "PDF plan has blocking diagnostic ({}): {}",
            first.path, first.message
        ));
    }
    let pdf_sha256 = sha256_hex(&bytes);
    let current_preview = compute_pdf_preview_id(&pdf_sha256, spec, &plan.fields, &plan.diagnostics);
    if current_preview != plan.preview_id {
        return Err("PDF changed since preview; regenerate DiffPlan before applying".into());
    }

    let mut values = BTreeMap::new();
    for field in &plan.fields {
        if let Some(sel) = selected_paths
            && !sel.contains(&field.path)
        {
            continue;
        }
        let allowed = field.status == FieldPlanStatus::Ready
            || (allow_overwrite && field.status == FieldPlanStatus::Occupied);
        if !allowed {
            continue;
        }
        for (name, text) in &field.text_edits {
            values.insert(name.clone(), text.clone());
        }
    }

    if values.is_empty() {
        return Err("No applicable PDF fields selected".into());
    }

    crate::form_assist::fill_pdf_form_values(bytes, &values)
}
