// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::BTreeMap;

use super::flow_eval::{normalize_form_field_key, resolve_multi_format_value};
use super::profile::{VaultCredentialSummary, VaultProfile};
use super::sheet_eval::{
    FieldProvenance, FieldStatus, FormEvaluation, FormFieldPlan, value_as_display_string,
};

// ---------------------------------------------------------------------------
// 9. Unified PDF AcroForm Form Assist (Phase 3, native)
// ---------------------------------------------------------------------------

/// Editable text field discovered in a PDF AcroForm.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdfFormFieldTarget {
    pub name: String,
    pub current_value: String,
    pub max_len: Option<usize>,
    pub multiline: bool,
    pub widget_count: usize,
}

/// Inspects editable AcroForm text fields in any PDF file (including PDF/A-2b and standard forms).
pub fn inspect_pdf_form_fields(bytes: Vec<u8>) -> Result<(bool, Vec<PdfFormFieldTarget>), String> {
    let mut pdf =
        ibis_pdf::PdfContainer::from_bytes(bytes).map_err(|e| format!("PDF 読込エラー: {e}"))?;
    let is_pdfa2b = ibis_pdf::pdfa::inspect(&mut pdf)
        .ok()
        .and_then(|info| info.declared_profile().map(|p| p == "PDF/A-2b"))
        .unwrap_or(false);
    let fields =
        ibis_pdf::acroform::text_fields_any(&mut pdf).map_err(|e| format!("AcroForm 解析エラー: {e}"))?;
    let targets = fields
        .into_iter()
        .map(|(name, field)| PdfFormFieldTarget {
            name,
            current_value: field.current_value(),
            max_len: field.max_len,
            multiline: field.multiline,
            widget_count: field.widget_count(),
        })
        .collect();
    Ok((is_pdfa2b, targets))
}

/// Evaluates discovered PDF AcroForm fields against Vault profiles and VCs using the unified IR.
pub fn evaluate_pdf_form(
    targets: &[PdfFormFieldTarget],
    profiles: &[&VaultProfile],
    credentials: &[&VaultCredentialSummary],
    today_ymd: Option<&str>,
) -> FormEvaluation {
    evaluate_pdf_form_with_sources(targets, profiles, credentials, &[], today_ymd)
}

/// Evaluates discovered PDF AcroForm fields against Vault profiles, VCs, and Binding IR extracted documents.
pub fn evaluate_pdf_form_with_sources(
    targets: &[PdfFormFieldTarget],
    profiles: &[&VaultProfile],
    credentials: &[&VaultCredentialSummary],
    extracted_sources: &[&crate::binding_ir::VaultExtractedSource],
    today_ymd: Option<&str>,
) -> FormEvaluation {
    let mut plans = Vec::with_capacity(targets.len());
    let mut ready_count = 0usize;
    let mut occupied_count = 0usize;
    let mut vc_backed_count = 0usize;
    let mut extracted_backed_count = 0usize;
    let mut overflow_count = 0usize;

    for target in targets {
        let norm_id = normalize_form_field_key(&target.name);
        let source_hit = resolve_multi_format_value(
            &norm_id,
            &target.name,
            profiles,
            credentials,
            extracted_sources,
            today_ymd,
        );
        let (proposed_raw, provenance) = match source_hit {
            Some((v, prov)) => (Some(v), Some(prov)),
            None => (None, None),
        };
        let proposed_display = proposed_raw.as_ref().and_then(value_as_display_string);
        let is_empty = target.current_value.trim().is_empty();
        let status = match &proposed_display {
            Some(_) if is_empty => FieldStatus::Ready,
            Some(_) => FieldStatus::Occupied,
            None => FieldStatus::MissingSource,
        };
        let effective = proposed_display
            .as_deref()
            .filter(|_| matches!(status, FieldStatus::Ready | FieldStatus::Occupied))
            .unwrap_or(&target.current_value);
        let char_count = effective.chars().count();
        let exceeds_max_chars = target.max_len.is_some_and(|limit| char_count > limit);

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
            id: target.name.clone(),
            label: norm_id,
            target_summary: format!("PDF:{}", target.name),
            current_display: target.current_value.clone(),
            proposed_display,
            proposed_raw,
            provenance,
            status,
            required: false,
            max_chars: target.max_len,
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
        missing_required_count: 0,
        overflow_count,
    }
}

/// Fills matching PDF AcroForm text fields and returns an incrementally saved PDF copy.
pub fn fill_pdf_form_values(
    bytes: Vec<u8>,
    values: &BTreeMap<String, String>,
) -> Result<(Vec<u8>, usize), String> {
    let mut pdf =
        ibis_pdf::PdfContainer::from_bytes(bytes).map_err(|e| format!("PDF 読込エラー: {e}"))?;
    let fields =
        ibis_pdf::acroform::text_fields_any(&mut pdf).map_err(|e| format!("AcroForm 解析エラー: {e}"))?;
    let mut applied = 0usize;
    for (name, field) in fields {
        if let Some(val) = values.get(&name) {
            if let Some(limit) = field.max_len
                && val.encode_utf16().count() > limit
            {
                return Err(format!("PDF 欄 `{name}` の文字数上限 ({limit}) を超過しています。"));
            }
            let sanitized = if field.multiline {
                val.replace('\t', " ")
            } else {
                val.replace(['\r', '\n', '\t'], " ")
            };
            field
                .set_text_value(&mut pdf, &sanitized)
                .map_err(|e| format!("PDF 欄 `{name}` の書き込みに失敗しました: {e}"))?;
            applied += 1;
        }
    }
    if applied == 0 {
        return Err("PDF に書き込む入力候補がありません。".to_string());
    }
    ibis_pdf::acroform::set_need_appearances(&mut pdf)
        .map_err(|e| format!("NeedAppearances 設定に失敗しました: {e}"))?;
    let out = pdf
        .save(ibis_pdf::SaveMode::Incremental)
        .map_err(|e| format!("PDF 保存に失敗しました: {e}"))?;
    Ok((out, applied))
}
