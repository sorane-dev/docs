// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Vault integration helpers for the unified Bidirectional Binding IR (Phase 3).
//!
//! Enables a Vault (Desktop `Folder` or Web WASM Vault) to index Binding Specs
//! (`*.binding.json`, `*.view.json`, `*mapping.json`) and automatically extract
//! structured [`VaultExtractedSource`] records from Vault `.xml`, `.xlsx`, and `.pdf`
//! documents so they serve as first-class prefill sources alongside Profiles and VCs.

use std::collections::BTreeMap;

use ibis_doc_model::sheet_calc::sheet_of_slide;
use ibis_doc_model::{Presentation, SlideId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::form_assist::{alias_candidates, parse_a1_cell, sha256_hex};

use super::{
    BindingSpec, DocumentFormat, DocumentPayload, Provenance, TrustLevel, aggregate_payloads,
    extract_pdf, extract_sheet, extract_xml, from_employment_mapping_json, from_xml_view_json,
};

/// A structured data source deterministically extracted from a Vault `.xml`, `.xlsx`, or `.pdf`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultExtractedSource {
    /// Vault-relative path (e.g. `"certificates/life-2026.xml"`).
    pub path: String,
    pub spec_id: String,
    pub spec_title: String,
    pub format: DocumentFormat,
    pub trust: TrustLevel,
    /// Full canonical JSON payload + per-field provenance + diagnostics (preserves arrays for `SlotTable`).
    pub payload: DocumentPayload,
    /// Flattened dot-path scalar view for scalar form lookup & alias resolution.
    pub flat_fields: BTreeMap<String, Value>,
}

fn flatten_json(prefix: &str, value: &Value, out: &mut BTreeMap<String, Value>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let next = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten_json(&next, v, out);
            }
        }
        Value::Array(arr) => {
            for (idx, item) in arr.iter().enumerate() {
                let next = if prefix.is_empty() {
                    idx.to_string()
                } else {
                    format!("{prefix}.{idx}")
                };
                flatten_json(&next, item, out);
            }
        }
        Value::Null => {}
        scalar => {
            if !prefix.is_empty() {
                out.insert(prefix.to_string(), scalar.clone());
            }
        }
    }
}

impl VaultExtractedSource {
    pub fn from_payload(
        path: impl Into<String>,
        spec: &BindingSpec,
        payload: DocumentPayload,
    ) -> Self {
        let mut flat_fields = BTreeMap::new();
        flatten_json("", &payload.data, &mut flat_fields);
        let trust = payload
            .provenance
            .values()
            .map(|p| p.trust)
            .max()
            .unwrap_or(TrustLevel::Extracted);
        Self {
            path: path.into(),
            spec_id: spec.id.clone(),
            spec_title: spec.title.clone(),
            format: spec.format,
            trust,
            payload,
            flat_fields,
        }
    }

    pub fn format_label(&self) -> &'static str {
        match self.format {
            DocumentFormat::Xml => "XML",
            DocumentFormat::Xlsx => "XLSX",
            DocumentFormat::Pdf => "PDF",
            DocumentFormat::Docx => "DOCX",
            DocumentFormat::Html => "HTML",
            DocumentFormat::Markdown => "MD",
            DocumentFormat::Json => "JSON",
            DocumentFormat::SdJwt => "SD-JWT",
            DocumentFormat::Mdoc => "mDOC",
        }
    }

    /// Resolves a field key by exact dot-path, canonical alias group, or case-insensitive fallback.
    pub fn resolve_value(&self, key: &str) -> Option<(String, Value, Option<Provenance>)> {
        let candidates = alias_candidates(key);
        for cand in &candidates {
            if let Some(val) = self.flat_fields.get(cand) {
                return Some((
                    cand.clone(),
                    val.clone(),
                    self.payload.provenance.get(cand).cloned(),
                ));
            }
        }
        for cand in &candidates {
            let lower = cand.to_ascii_lowercase();
            if let Some((k, val)) = self
                .flat_fields
                .iter()
                .find(|(k, _)| k.to_ascii_lowercase() == lower)
            {
                return Some((
                    k.clone(),
                    val.clone(),
                    self.payload.provenance.get(k).cloned(),
                ));
            }
        }
        None
    }
}

/// Returns true if a Vault-relative path names a Binding Spec or supported legacy mapping file.
pub fn is_vault_binding_spec_path(rel_path: &str) -> bool {
    let lower = rel_path.to_ascii_lowercase();
    let file_name = lower.rsplit('/').next().unwrap_or(&lower);
    file_name.ends_with(".binding.json")
        || file_name.ends_with(".view.json")
        || file_name.ends_with(".mapping.json")
        || file_name == "mapping.json"
}

/// Parses a Vault Binding Spec (native `*.binding.json`, `*.view.json`, or `*mapping.json`).
pub fn load_vault_binding_spec(rel_path: &str, bytes: &[u8]) -> Option<BindingSpec> {
    if bytes.len() > 1024 * 1024 {
        return None;
    }
    let lower = rel_path.to_ascii_lowercase();
    let file_name = lower.rsplit('/').next().unwrap_or(&lower);
    if file_name.ends_with(".binding.json") {
        serde_json::from_slice::<BindingSpec>(bytes).ok()
    } else if file_name.ends_with(".view.json") {
        from_xml_view_json(bytes).ok()
    } else if file_name.ends_with(".mapping.json") || file_name == "mapping.json" {
        from_employment_mapping_json(bytes).ok()
    } else {
        None
    }
}

fn dir_and_stem(rel_path: &str) -> (&str, &str) {
    let (dir, file) = match rel_path.rsplit_once('/') {
        Some((d, f)) => (d, f),
        None => ("", rel_path),
    };
    let stem = file
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(file);
    (dir, stem)
}

fn spec_is_sibling_for(spec_path: &str, doc_path: &str) -> bool {
    let (doc_dir, doc_stem) = dir_and_stem(doc_path);
    let (spec_dir, spec_file) = match spec_path.rsplit_once('/') {
        Some((d, f)) => (d, f),
        None => ("", spec_path),
    };
    if spec_dir != doc_dir {
        return false;
    }
    let lower = spec_file.to_ascii_lowercase();
    let doc_stem_lower = doc_stem.to_ascii_lowercase();
    lower == format!("{doc_stem_lower}.binding.json")
        || lower == format!("{doc_stem_lower}.view.json")
        || lower == format!("{doc_stem_lower}.mapping.json")
}

/// Attempts to extract a [`VaultExtractedSource`] from a Vault `.xml`, `.xlsx`, or `.pdf` file
/// using sibling specs first, then shared Vault specs.
pub fn extract_vault_source_bytes(
    rel_path: &str,
    ext: &str,
    bytes: &[u8],
    specs: &[(String, BindingSpec)],
) -> Option<VaultExtractedSource> {
    if bytes.is_empty() || bytes.len() > 2 * 1024 * 1024 || specs.is_empty() {
        return None;
    }
    let ext_lower = ext.to_ascii_lowercase();
    let target_format = match ext_lower.as_str() {
        "xml" => DocumentFormat::Xml,
        "xlsx" | "xlsm" => DocumentFormat::Xlsx,
        "pdf" => DocumentFormat::Pdf,
        _ => return None,
    };

    // Order candidate specs: sibling spec for this exact document first, then shared specs.
    let mut candidates: Vec<&BindingSpec> = specs
        .iter()
        .filter(|(p, s)| s.format == target_format && spec_is_sibling_for(p, rel_path))
        .map(|(_, s)| s)
        .collect();
    candidates.extend(
        specs
            .iter()
            .filter(|(p, s)| s.format == target_format && !spec_is_sibling_for(p, rel_path))
            .map(|(_, s)| s),
    );

    if candidates.is_empty() {
        return None;
    }

    match target_format {
        DocumentFormat::Xml => {
            for spec in candidates {
                if let Ok(payload) = extract_xml(bytes, rel_path, spec) {
                    let src = VaultExtractedSource::from_payload(rel_path, spec, payload);
                    if !src.flat_fields.is_empty() {
                        return Some(src);
                    }
                }
            }
            None
        }
        DocumentFormat::Xlsx => {
            let file_sha = sha256_hex(bytes);
            let pres = crate::read(bytes).ok()?;
            let wb = pres.workbook.as_deref()?;
            for spec in candidates {
                // Require explicit template_sha256 or matching sheet name so we don't blindly apply to unrelated sheets.
                if let Some(expected_sha) = &spec.matcher.template_sha256
                    && !expected_sha.eq_ignore_ascii_case(&file_sha)
                {
                    continue;
                }
                let slide = if let Some(expected_sheet) = &spec.matcher.sheet {
                    wb.sheets
                        .iter()
                        .find(|s| s.name == *expected_sheet)
                        .and_then(|s| s.slide)
                } else {
                    wb.sheets.first().and_then(|s| s.slide)
                };
                let Some(slide_id) = slide else {
                    continue;
                };
                if !spec.matcher.cell_anchors.is_empty()
                    && score_binding_spec_for_sheet(spec, &pres, slide_id, Some(&file_sha)).is_none()
                {
                    continue;
                }
                let payload = extract_sheet(&pres, slide_id, rel_path, &file_sha, spec);
                let src = VaultExtractedSource::from_payload(rel_path, spec, payload);
                // Only index worksheets that actually hold extracted values (skip blank templates).
                if !src.flat_fields.is_empty() && src.payload.is_valid() {
                    return Some(src);
                }
            }
            None
        }
        DocumentFormat::Pdf => {
            for spec in candidates {
                if let Ok(payload) = extract_pdf(bytes, rel_path, spec) {
                    let src = VaultExtractedSource::from_payload(rel_path, spec, payload);
                    if !src.flat_fields.is_empty() {
                        return Some(src);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

/// Scores how well a [`BindingSpec`] matches an open XLSX worksheet.
pub fn score_binding_spec_for_sheet(
    spec: &BindingSpec,
    presentation: &Presentation,
    slide: SlideId,
    file_sha256: Option<&str>,
) -> Option<u32> {
    if spec.format != DocumentFormat::Xlsx {
        return None;
    }
    let selected = presentation.slide(slide)?;
    let sheet = sheet_of_slide(selected)?;
    let active_sheet_name = presentation
        .workbook
        .as_deref()
        .and_then(|wb| wb.sheets.iter().find(|s| s.slide == Some(slide)))
        .map(|s| s.name.as_str())
        .or(selected.name.as_deref())
        .unwrap_or("");

    let mut score = 0u32;
    if let Some(expected_sha) = &spec.matcher.template_sha256 {
        let actual = file_sha256?;
        if !actual.eq_ignore_ascii_case(expected_sha) {
            return None;
        }
        score += 100;
    }
    if let Some(expected_sheet) = &spec.matcher.sheet {
        if expected_sheet != active_sheet_name {
            return None;
        }
        score += 20;
    }
    for anchor in &spec.matcher.cell_anchors {
        let (r, c) = parse_a1_cell(&anchor.cell)?;
        let text = sheet.cell(r, c).map_or("", |cell| cell.text.as_str());
        if !text.contains(&anchor.contains) {
            return None;
        }
        score += 10;
    }
    (score > 0).then_some(score)
}

/// Aggregates multiple [`VaultExtractedSource`] payloads into a single [`DocumentPayload`]
/// ready for `plan_apply_sheet` / `plan_apply_pdf` / `plan_apply_flow`.
pub fn aggregate_vault_sources(
    spec_id: impl Into<String>,
    sources: &[&VaultExtractedSource],
) -> DocumentPayload {
    let payloads: Vec<&DocumentPayload> = sources.iter().map(|s| &s.payload).collect();
    aggregate_payloads(spec_id, &payloads)
}
