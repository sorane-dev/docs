// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for PDF page operations (inspect, merge, split,
//! reorder/rotate/delete) and true content-stream redaction.

use std::fs;

use ibis_formats::foi_workflow::{
    BatchRedactionConfig, FoiLawProfile, FoiProjectEntry, FoiRedactionProject,
    build_foi_schedule_xlsx, build_schedule_rows, execute_batch_pdf_redaction,
    render_foi_schedule_csv, render_foi_schedule_markdown,
};
use ibis_formats::pdf_redaction::generate_foi_review_preview_pdf;
use ibis_pdf::PdfContainer;
use ibis_pdf::page_ops::{
    PageTransformSpec, RedactionBox, merge_pdfs, transform_pages,
};
use ibis_pdf::redaction::{
    CandidateSearchOptions, PiiPreset, find_pdf_redaction_candidates, inspect_foi_readiness,
};
use ibis_pdf::scene::{PdfRect, collect_pages};
use ibis_pdf::signature::{
    ByteRangeStatus, CmsInspection, CmsSignerStatus, TimestampEvidence, inspect_signature_evidence,
    trust_anchor_der,
};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, boolean, integer, object, string};
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

pub(crate) fn resolve_foi_profile(
    service: &Service,
    args: &Value,
    near_path: &std::path::Path,
) -> Result<FoiLawProfile, ToolError> {
    if let Some(yaml_raw) = args.get("law_profile_path").and_then(|v| v.as_str())
        && !yaml_raw.trim().is_empty()
    {
        let p = paths::resolve(&service.allow_dirs, yaml_raw, &["yaml", "yml"], true)?;
        let text = fs::read_to_string(&p)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", p.display())))?;
        return FoiLawProfile::from_yaml_str(&text).map_err(ToolError::invalid);
    }
    if let Some(id) = args.get("law_profile").and_then(|v| v.as_str()) {
        let trimmed = id.trim();
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("auto") {
            return FoiLawProfile::builtin(trimmed).ok_or_else(|| {
                ToolError::invalid(format!(
                    "unknown law_profile `{trimmed}` (expected jp-national-foi, jp-appi, tokyo-foi, generic, or auto)"
                ))
            });
        }
    }
    if let Some((_, custom)) = FoiLawProfile::discover_for_dir(near_path) {
        return Ok(custom);
    }
    Ok(FoiLawProfile::jp_national_foi())
}

fn pdf_trust_anchors(service: &Service, args: &Value) -> Result<Vec<Vec<u8>>, ToolError> {
    use std::io::Read;
    const MAX_CERTIFICATE_BYTES: usize = 128 * 1024;
    let Some(anchors) = args.get("trust_anchor_paths") else { return Ok(Vec::new()) };
    let paths = anchors.as_array().filter(|paths| paths.len() <= 32)
        .ok_or_else(|| ToolError::invalid("trust_anchor_paths must contain at most 32 certificate paths"))?;
    paths.iter().map(|anchor| {
        let name = anchor.as_str().ok_or_else(|| ToolError::invalid("expected a certificate path"))?;
        let path = paths::resolve(&service.allow_dirs, name, &["der", "cer", "crt", "pem"], true)?;
        let mut bytes = Vec::new();
        fs::File::open(&path)
            .and_then(|file| file.take((MAX_CERTIFICATE_BYTES + 1) as u64).read_to_end(&mut bytes))
            .map_err(|err| ToolError::invalid(format!("{}: {err}", path.display())))?;
        if bytes.len() > MAX_CERTIFICATE_BYTES {
            return Err(ToolError::invalid("trust anchor exceeds the certificate size limit"));
        }
        trust_anchor_der(&bytes).map_err(|err| ToolError::invalid(format!("{}: {err}", path.display())))
    }).collect()
}

fn timestamp_json(timestamp: &TimestampEvidence) -> Value {
    json!({
        "status": timestamp.status.as_str(),
        "generation_time": timestamp.generation_time,
        "certificate_trust": timestamp.certificate.trust.as_str(),
        "revocation": timestamp.certificate.revocation.as_str(),
        "trusted_reference_unix_seconds": timestamp.trusted_time(),
    })
}

fn get_info(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, &["pdf"], true)?;
    let bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let mut container =
        PdfContainer::from_bytes(bytes).map_err(|e| ToolError::invalid(e.to_string()))?;
    let pages = collect_pages(&mut container).map_err(|e| ToolError::invalid(e.to_string()))?;
    let roots = pdf_trust_anchors(service, args)?;
    let reference = match args.get("reference_unix_seconds") {
        Some(value) => value.as_u64().ok_or_else(|| ToolError::invalid("expected a nonnegative Unix time"))?,
        None => u64::try_from(crate::clock::unix_seconds()).unwrap_or_default(),
    };
    let inspection = inspect_signature_evidence(&mut container, &roots, Some(reference))
        .map_err(|err| ToolError::invalid(err.to_string()))?;
    let sigs = inspection.signatures;

    let page_list: Vec<Value> = pages
        .iter()
        .map(|p| {
            json!({
                "page": p.index + 1,
                "width_pt": p.crop_box.width(),
                "height_pt": p.crop_box.height(),
                "rotate": p.rotate,
            })
        })
        .collect();

    let signatures: Vec<Value> = sigs.iter().map(|record| {
        let coverage = match &record.status {
            ByteRangeStatus::CoversWholeFile => json!({"status": "whole_file"}),
            ByteRangeStatus::CoversRevisionWithSubsequentUpdates { revision, changed_objects } =>
                json!({"status": "earlier_revision", "revision": revision, "changed_objects": changed_objects}),
            ByteRangeStatus::InvalidOrUnaligned => json!({"status": "invalid_or_unaligned"}),
        };
        let cms = match &record.cms {
            CmsInspection::Unsupported => json!({"status": "unsupported"}),
            CmsInspection::InvalidByteRange => json!({"status": "invalid_byte_range"}),
            CmsInspection::Malformed => json!({"status": "malformed"}),
            CmsInspection::Signers(signers) => {
                let observations: Vec<Value> = signers.iter().map(|signer| {
                    let status = match signer.status {
                        CmsSignerStatus::MatchesEmbeddedKey => "matches_embedded_key",
                        CmsSignerStatus::ContentDigestMismatch => "content_digest_mismatch",
                        CmsSignerStatus::SignatureMismatch => "signature_mismatch",
                        CmsSignerStatus::MissingOrAmbiguousCertificate => "missing_or_ambiguous_certificate",
                        CmsSignerStatus::Unsupported => "unsupported",
                        CmsSignerStatus::Malformed => "malformed",
                    };
                    json!({
                        "status": status,
                        "signature_oid": signer.signature_oid, "signature_algorithm": signer.signature_name,
                        "digest_oid": signer.digest_oid, "digest_algorithm": signer.digest_name,
                        "certificate_trust": signer.evidence.trust.as_str(),
                        "revocation": signer.evidence.revocation.as_str(),
                        "validation_unix_seconds": signer.evidence.reference_unix_seconds,
                        "timestamp": signer.timestamp.as_ref().map(timestamp_json),
                    })
                }).collect();
                json!({"status": "signers_inspected", "signers": observations})
            }
        };
        let document_timestamp = record.document_timestamp.as_ref();
        let document_evidence = document_timestamp.map(|timestamp| timestamp.certificate);
        let (trust, revocation, timestamp) = match &record.cms {
            CmsInspection::Signers(signers) if signers.len() == 1 => {
                let signer = &signers[0];
                (signer.evidence.trust.as_str(), signer.evidence.revocation.as_str(), signer.timestamp.as_ref())
            }
            CmsInspection::Signers(_) => ("see_signers", "see_signers", None),
            _ => {
                let evidence = document_evidence.unwrap_or_default();
                (evidence.trust.as_str(), evidence.revocation.as_str(), document_timestamp)
            }
        };
        json!({
            "field": record.field_name, "coverage": coverage, "cms": cms,
            "certificate_trust": trust, "revocation": revocation,
            "timestamp": timestamp.map_or("not_checked", |timestamp| timestamp.status.as_str()),
            "document_timestamp": document_timestamp.map(timestamp_json),
        })
    }).collect();

    Ok(json!({
        "path": path.display().to_string(),
        "page_count": pages.len(),
        "encrypted": container.is_encrypted(),
        "revisions": container.revisions().len(),
        "signature_count": sigs.len(),
        "signatures": signatures,
        "dss": {
            "present": inspection.dss.present,
            "certificates": inspection.dss.certificates,
            "crls": inspection.dss.crls,
            "ocsp_responses": inspection.dss.ocsp_responses,
            "unreadable": inspection.dss.unreadable,
            "covering_trusted_timestamp_index": inspection.dss_timestamp,
        },
        "pages": page_list,
    }))
}

fn merge(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let inputs_val = args
        .get("input_paths")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ToolError::invalid("input_paths array is required"))?;
    if inputs_val.is_empty() {
        return Err(ToolError::invalid("input_paths must not be empty"));
    }

    let mut buffers = Vec::with_capacity(inputs_val.len());
    for item in inputs_val {
        let raw_path = item
            .as_str()
            .ok_or_else(|| ToolError::invalid("each input_path must be a string"))?;
        let p = paths::resolve(&service.allow_dirs, raw_path, &["pdf"], true)?;
        let bytes =
            fs::read(&p).map_err(|e| ToolError::invalid(format!("{}: {e}", p.display())))?;
        buffers.push(bytes);
    }

    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("output_path")?, &["pdf"], false)?;
    let slices: Vec<&[u8]> = buffers.iter().map(|b| b.as_slice()).collect();
    let merged = merge_pdfs(&slices).map_err(|e| ToolError::invalid(e.to_string()))?;

    let mut check = PdfContainer::from_bytes(merged.clone())
        .map_err(|e| ToolError::new("internal", e.to_string()))?;
    let page_count = collect_pages(&mut check).map(|p| p.len()).unwrap_or(0);

    fs::write(&out_path, &merged)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_path.display())))?;

    Ok(json!({
        "written": out_path.display().to_string(),
        "bytes": merged.len(),
        "page_count": page_count,
    }))
}

fn transform(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, &["pdf"], true)?;
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("output_path")?, &["pdf"], false)?;
    let strip_metadata = args
        .get("strip_metadata")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let pages_val = args
        .get("pages")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ToolError::invalid("pages array is required"))?;
    let mut specs = Vec::with_capacity(pages_val.len());
    for item in pages_val {
        let page_1based = item
            .get("page")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| ToolError::invalid("each page entry requires integer 'page'"))?
            as usize;
        let rotate_delta_deg = item
            .get("rotate_delta")
            .and_then(|v| v.as_i64())
            .unwrap_or(0) as i32;
        specs.push(PageTransformSpec {
            page_1based,
            rotate_delta_deg,
        });
    }

    let bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let out_bytes = transform_pages(&bytes, &specs, strip_metadata)
        .map_err(|e| ToolError::invalid(e.to_string()))?;

    fs::write(&out_path, &out_bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_path.display())))?;

    Ok(json!({
        "written": out_path.display().to_string(),
        "bytes": out_bytes.len(),
        "page_count": specs.len(),
        "strip_metadata": strip_metadata,
    }))
}

fn split(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, &["pdf"], true)?;
    let strip_metadata = args
        .get("strip_metadata")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let groups_val = args
        .get("groups")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ToolError::invalid("groups array is required"))?;
    if groups_val.is_empty() {
        return Err(ToolError::invalid("groups must not be empty"));
    }

    let bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;

    let mut results = Vec::with_capacity(groups_val.len());
    for group in groups_val {
        let out_raw = group
            .get("output_path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::invalid("each group requires 'output_path'"))?;
        let out_path = paths::resolve(&service.allow_dirs, out_raw, &["pdf"], false)?;
        let page_nums = group
            .get("pages")
            .and_then(|v| v.as_array())
            .ok_or_else(|| ToolError::invalid("each group requires 'pages' array"))?;
        let specs: Vec<PageTransformSpec> = page_nums
            .iter()
            .map(|p| {
                p.as_u64()
                    .map(|n| PageTransformSpec {
                        page_1based: n as usize,
                        rotate_delta_deg: 0,
                    })
                    .ok_or_else(|| ToolError::invalid("page numbers must be positive integers"))
            })
            .collect::<Result<Vec<_>, _>>()?;

        let out_bytes = transform_pages(&bytes, &specs, strip_metadata)
            .map_err(|e| ToolError::invalid(e.to_string()))?;
        fs::write(&out_path, &out_bytes)
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_path.display())))?;

        results.push(json!({
            "written": out_path.display().to_string(),
            "bytes": out_bytes.len(),
            "page_count": specs.len(),
        }));
    }

    Ok(json!({ "outputs": results }))
}

fn unlock_pdf_for_foi(bytes: Vec<u8>, args: &Value) -> Result<Vec<u8>, ToolError> {
    let pw = args.get("password").and_then(|v| v.as_str()).unwrap_or("");
    PdfContainer::decrypt_to_unencrypted(&bytes, pw).map_err(|e| ToolError::invalid(e.to_string()))
}

fn parse_foi_presets(names: &[&str]) -> Vec<PiiPreset> {
    let mut out = Vec::new();
    for raw in names {
        if raw.eq_ignore_ascii_case("all_pii") || raw.eq_ignore_ascii_case("all") {
            for &p in PiiPreset::ALL {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
            continue;
        }
        let mapped = match raw.to_ascii_lowercase().as_str() {
            "jp_name_field" | "jp_address_field" => "name_address_field",
            _ => *raw,
        };
        if let Some(p) = PiiPreset::from_str_name(mapped)
            && !out.contains(&p)
        {
            out.push(p);
        }
    }
    out
}

fn get_foi_readiness(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, &["pdf"], true)?;
    let bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let queries: Vec<&str> = args
        .get("queries")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    let preset_names: Vec<&str> = args
        .get("presets")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_else(|| vec!["all_pii"]);
    let presets = parse_foi_presets(&preset_names);

    let report = inspect_foi_readiness(&bytes, &presets, &queries)
        .map_err(|e| ToolError::invalid(e.to_string()))?;

    // Privacy-safe summary of residual PII candidates (page + category only, no raw PII text).
    let mut residual_by_cat: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut residual_locations = Vec::with_capacity(report.residual_pii_candidates.len());
    for c in &report.residual_pii_candidates {
        let category = c.kind.as_str().to_string();
        *residual_by_cat.entry(category.clone()).or_insert(0) += 1;
        residual_locations.push(json!({
            "page": c.page_index + 1,
            "category": category,
        }));
    }

    Ok(json!({
        "path": path.display().to_string(),
        "ready": report.ready,
        "page_count": report.page_count,
        "revision_count": report.revision_count,
        "is_encrypted": report.is_encrypted,
        "has_info_dict": report.has_info_dict,
        "has_xmp_metadata": report.has_xmp_metadata,
        "has_embedded_files": report.has_embedded_files,
        "has_acroform": report.has_acroform,
        "has_outlines": report.has_outlines,
        "has_struct_tree": report.has_struct_tree,
        "pages_with_thumbnails": report.pages_with_thumbnails,
        "pages_with_page_metadata": report.pages_with_page_metadata,
        "pages_with_piece_info": report.pages_with_piece_info,
        "remaining_annotations": report.remaining_annotations,
        "actual_text_entries": report.actual_text_entries,
        "residual_pii_count": report.residual_pii_candidates.len(),
        "residual_pii_by_category": residual_by_cat,
        "residual_pii_locations": residual_locations,
        "checks": report.checks.iter().map(|c| json!({
            "id": c.id,
            "passed": c.passed,
            "detail": c.detail,
        })).collect::<Vec<_>>(),
    }))
}

fn export_foi_review_pdf(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, &["pdf"], true)?;
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("output_path")?, &["pdf"], false)?;
    let profile = resolve_foi_profile(service, args, &path)?;
    let project_out_path = match args.get("project_output_path").and_then(|v| v.as_str()) {
        Some(raw) if !raw.trim().is_empty() => {
            Some(paths::resolve(&service.allow_dirs, raw, &["json"], false)?)
        }
        _ => None,
    };
    let schedule_csv_path = match args.get("schedule_csv_path").and_then(|v| v.as_str()) {
        Some(raw) if !raw.trim().is_empty() => {
            Some(paths::resolve(&service.allow_dirs, raw, &["csv"], false)?)
        }
        _ => None,
    };
    let schedule_md_path = match args.get("schedule_markdown_path").and_then(|v| v.as_str()) {
        Some(raw) if !raw.trim().is_empty() => {
            Some(paths::resolve(&service.allow_dirs, raw, &["md", "markdown"], false)?)
        }
        _ => None,
    };
    let schedule_xlsx_path = match args.get("schedule_xlsx_path").and_then(|v| v.as_str()) {
        Some(raw) if !raw.trim().is_empty() => {
            Some(paths::resolve(&service.allow_dirs, raw, &["xlsx"], false)?)
        }
        _ => None,
    };

    let original_bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let working_bytes = unlock_pdf_for_foi(original_bytes.clone(), args)?;
    let pages_filter: Option<Vec<usize>> = args
        .get("pages")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_u64().map(|n| n as usize)).collect());
    let queries: Vec<&str> = args
        .get("queries")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    let has_explicit_boxes = args
        .get("boxes")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty());
    let preset_names: Vec<&str> = args
        .get("presets")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_else(|| {
            if queries.is_empty() && !has_explicit_boxes {
                vec!["all_pii"]
            } else {
                Vec::new()
            }
        });
    let presets = parse_foi_presets(&preset_names);
    let header_banner = args
        .get("header_banner")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut labeled_boxes: Vec<(RedactionBox, String)> = Vec::new();
    let mut project_entries: Vec<FoiProjectEntry> = Vec::new();
    let mut schedule_items: Vec<(usize, String, String, String)> = Vec::new();

    if !queries.is_empty() || !presets.is_empty() {
        let search_opts = CandidateSearchOptions {
            presets,
            custom_phrases: queries.iter().map(|s| (*s).to_string()).collect(),
            password: None,
            locale: "ja".to_string(),
        };
        let candidates = find_pdf_redaction_candidates(&working_bytes, &search_opts)
            .map_err(|e| ToolError::invalid(e.to_string()))?;
        for c in candidates {
            let page_1based = c.page_index + 1;
            if let Some(ref pf) = pages_filter
                && !pf.contains(&page_1based)
            {
                continue;
            }
            let category = c.kind.as_str().to_string();
            let reason = profile.reason_for_category(&category).to_string();
            for rect in c.rects {
                let rbox = RedactionBox { page_1based, rect };
                labeled_boxes.push((rbox, reason.clone()));
                project_entries.push(FoiProjectEntry {
                    page_1based,
                    rect: [rect.x0, rect.y0, rect.x1, rect.y1],
                    category: category.clone(),
                    reason: reason.clone(),
                    note: String::new(),
                    selected: true,
                });
                schedule_items.push((page_1based, category.clone(), reason.clone(), String::new()));
            }
        }
    }

    if let Some(boxes_val) = args.get("boxes").and_then(|v| v.as_array()) {
        for b in boxes_val {
            let page_1based = b
                .get("page")
                .and_then(|v| v.as_u64())
                .ok_or_else(|| ToolError::invalid("each box requires integer 'page'"))?
                as usize;
            let x0 = b.get("x0").and_then(|v| v.as_f64()).ok_or_else(|| ToolError::invalid("box missing x0"))? as f32;
            let y0 = b.get("y0").and_then(|v| v.as_f64()).ok_or_else(|| ToolError::invalid("box missing y0"))? as f32;
            let x1 = b.get("x1").and_then(|v| v.as_f64()).ok_or_else(|| ToolError::invalid("box missing x1"))? as f32;
            let y1 = b.get("y1").and_then(|v| v.as_f64()).ok_or_else(|| ToolError::invalid("box missing y1"))? as f32;
            let reason = b
                .get("reason")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| profile.default_manual_reason.clone());
            let note = b
                .get("note")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let rbox = RedactionBox {
                page_1based,
                rect: PdfRect { x0, y0, x1, y1 },
            };
            labeled_boxes.push((rbox, reason.clone()));
            project_entries.push(FoiProjectEntry {
                page_1based,
                rect: [x0, y0, x1, y1],
                category: "manual".to_string(),
                reason: reason.clone(),
                note: note.clone(),
                selected: true,
            });
            schedule_items.push((page_1based, "manual".to_string(), reason, note));
        }
    }

    let preview_bytes =
        generate_foi_review_preview_pdf(&working_bytes, &labeled_boxes, header_banner)
            .map_err(ToolError::invalid)?;
    fs::write(&out_path, &preview_bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_path.display())))?;

    let source_filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let project_written = if let Some(ref proj_path) = project_out_path {
        let project = FoiRedactionProject::new(
            &profile.id,
            source_filename,
            &original_bytes,
            crate::clock::unix_seconds(),
            project_entries,
        );
        let json_str = project
            .to_json_pretty()
            .map_err(|e| ToolError::new("internal", e))?;
        fs::write(proj_path, json_str)
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", proj_path.display())))?;
        Some(proj_path.display().to_string())
    } else {
        None
    };

    let schedule_rows = build_schedule_rows(source_filename, &schedule_items, &profile);
    let mut schedule_written = serde_json::Map::new();
    if let Some(ref csv_path) = schedule_csv_path {
        fs::write(csv_path, render_foi_schedule_csv(&schedule_rows, &profile))
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", csv_path.display())))?;
        schedule_written.insert("csv".to_string(), json!(csv_path.display().to_string()));
    }
    if let Some(ref md_path) = schedule_md_path {
        fs::write(
            md_path,
            render_foi_schedule_markdown("不開示箇所一覧表（決裁確認案）", &schedule_rows, &profile),
        )
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", md_path.display())))?;
        schedule_written.insert("markdown".to_string(), json!(md_path.display().to_string()));
    }
    if let Some(ref xlsx_path) = schedule_xlsx_path {
        let xlsx = build_foi_schedule_xlsx(&schedule_rows, &profile)
            .map_err(|e| ToolError::new("internal", e))?;
        fs::write(xlsx_path, xlsx)
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", xlsx_path.display())))?;
        schedule_written.insert("xlsx".to_string(), json!(xlsx_path.display().to_string()));
    }

    Ok(json!({
        "written": out_path.display().to_string(),
        "bytes": preview_bytes.len(),
        "law_profile": profile.id,
        "boxes_marked": labeled_boxes.len(),
        "review_only_non_destructive": true,
        "project_written": project_written,
        "schedule_written": Value::Object(schedule_written),
    }))
}

fn export_foi_batch_redaction(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let out_dir = paths::resolve_output_dir(&service.allow_dirs, args.str_arg("output_dir")?)?;

    let mut pdf_paths: Vec<std::path::PathBuf> = Vec::new();
    if let Some(raw_dir) = args.get("input_dir").and_then(|v| v.as_str())
        && !raw_dir.trim().is_empty()
    {
        let in_dir = paths::resolve_output_dir(&service.allow_dirs, raw_dir)?;
        if !in_dir.is_dir() {
            return Err(ToolError::invalid(format!(
                "input_dir `{}` is not a directory",
                in_dir.display()
            )));
        }
        let entries = fs::read_dir(&in_dir)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", in_dir.display())))?;
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
            {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if !name.ends_with("-redacted.pdf") {
                    pdf_paths.push(p);
                }
            }
        }
        pdf_paths.sort();
    }
    if let Some(arr) = args.get("input_paths").and_then(|v| v.as_array()) {
        for item in arr {
            let raw = item
                .as_str()
                .ok_or_else(|| ToolError::invalid("each input_paths item must be a string"))?;
            let p = paths::resolve(&service.allow_dirs, raw, &["pdf"], true)?;
            if !pdf_paths.contains(&p) {
                pdf_paths.push(p);
            }
        }
    }
    if pdf_paths.is_empty() {
        return Err(ToolError::invalid(
            "no input PDF files found (provide input_dir or non-empty input_paths)",
        ));
    }

    let profile = resolve_foi_profile(service, args, &pdf_paths[0])?;
    let queries: Vec<String> = args
        .get("queries")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let preset_names: Vec<&str> = args
        .get("presets")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_else(|| vec!["all_pii"]);
    let presets = parse_foi_presets(&preset_names);
    let stamp_reason_labels = args
        .get("stamp_reason_labels")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let strip_classification_label = args
        .get("strip_classification_label")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let write_xlsx_schedule = args
        .get("write_xlsx_schedule")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let mut inputs = Vec::with_capacity(pdf_paths.len());
    for p in &pdf_paths {
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("document.pdf")
            .to_string();
        let bytes =
            fs::read(p).map_err(|e| ToolError::invalid(format!("{}: {e}", p.display())))?;
        inputs.push((name, bytes));
    }

    let config = BatchRedactionConfig {
        presets,
        queries,
        profile: profile.clone(),
        stamp_reason_labels,
        strip_classification_label,
        created_unix: crate::clock::unix_seconds(),
    };
    let batch = execute_batch_pdf_redaction(&inputs, &config);

    fs::create_dir_all(&out_dir)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_dir.display())))?;

    for file in &batch.files {
        if let Some(ref pdf_bytes) = file.redacted_pdf {
            let dest = out_dir.join(&file.summary.redacted_filename);
            fs::write(&dest, pdf_bytes)
                .map_err(|e| ToolError::new("internal", format!("{}: {e}", dest.display())))?;
        }
        if let Some(ref audit_json) = file.audit_json {
            let dest = out_dir.join(&file.summary.audit_filename);
            fs::write(&dest, audit_json)
                .map_err(|e| ToolError::new("internal", format!("{}: {e}", dest.display())))?;
        }
    }

    let summary_path = out_dir.join("batch-summary.json");
    let summary_bytes = serde_json::to_vec_pretty(&batch.summary)
        .map_err(|e| ToolError::new("internal", e.to_string()))?;
    fs::write(&summary_path, &summary_bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", summary_path.display())))?;

    let csv_path = out_dir.join("non-disclosure-schedule.csv");
    fs::write(&csv_path, render_foi_schedule_csv(&batch.schedule_rows, &profile))
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", csv_path.display())))?;

    let md_path = out_dir.join("non-disclosure-schedule.md");
    fs::write(
        &md_path,
        render_foi_schedule_markdown("一括不開示箇所一覧表", &batch.schedule_rows, &profile),
    )
    .map_err(|e| ToolError::new("internal", format!("{}: {e}", md_path.display())))?;

    let xlsx_written = if write_xlsx_schedule {
        let xlsx_path = out_dir.join("non-disclosure-schedule.xlsx");
        let xlsx_bytes = build_foi_schedule_xlsx(&batch.schedule_rows, &profile)
            .map_err(|e| ToolError::new("internal", e))?;
        fs::write(&xlsx_path, xlsx_bytes)
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", xlsx_path.display())))?;
        Some(xlsx_path.display().to_string())
    } else {
        None
    };

    Ok(json!({
        "output_dir": out_dir.display().to_string(),
        "batch_summary_written": summary_path.display().to_string(),
        "schedule_csv_written": csv_path.display().to_string(),
        "schedule_markdown_written": md_path.display().to_string(),
        "schedule_xlsx_written": xlsx_written,
        "summary": batch.summary,
    }))
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "pdf_get_info",
            description: "Inspect PDF pages, revisions, signatures, timestamps, and offline validation evidence. Supply explicit trust anchors to evaluate certificate chains and embedded revocation data.",
            access: Access::Read,
            returns_content: false,
            schema: &|| object(&[
                ("path", string("Path to a readable PDF file.")),
                ("trust_anchor_paths", json!({
                    "type": "array", "maxItems": 32,
                    "items": {"type": "string"},
                    "description": "Paths to explicitly trusted DER or PEM CA certificates (one certificate per file).",
                })),
                ("reference_unix_seconds", integer("Optional offline evaluation time in Unix seconds. Defaults to the current time.")),
            ], &["path"]),
            run: get_info,
        },
        Tool {
            name: "pdf_merge",
            description: "Merge multiple PDF files in order into a single PDF file.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        (
                            "input_paths",
                            json!({"type": "array", "items": {"type": "string"}, "minItems": 1}),
                        ),
                        ("output_path", string("Destination PDF file path.")),
                    ],
                    &["input_paths", "output_path"],
                )
            },
            run: merge,
        },
        Tool {
            name: "pdf_transform_pages",
            description: "Extract, reorder, delete omitted pages, and/or rotate pages of a PDF file. Purges unreferenced objects from omitted pages.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source PDF file path.")),
                        ("output_path", string("Destination PDF file path.")),
                        (
                            "pages",
                            json!({
                                "type": "array",
                                "minItems": 1,
                                "items": {
                                    "type": "object",
                                    "additionalProperties": false,
                                    "required": ["page"],
                                    "properties": {
                                        "page": {"type": "integer", "minimum": 1},
                                        "rotate_delta": {"type": "integer"}
                                    }
                                }
                            }),
                        ),
                        ("strip_metadata", boolean("Strip /Info metadata from output PDF (default false).")),
                    ],
                    &["path", "output_path", "pages"],
                )
            },
            run: transform,
        },
        Tool {
            name: "pdf_split",
            description: "Split a PDF file into multiple output PDF files by 1-based page number groups.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source PDF file path.")),
                        (
                            "groups",
                            json!({
                                "type": "array",
                                "minItems": 1,
                                "items": {
                                    "type": "object",
                                    "additionalProperties": false,
                                    "required": ["pages", "output_path"],
                                    "properties": {
                                        "pages": {"type": "array", "minItems": 1, "items": {"type": "integer", "minimum": 1}},
                                        "output_path": {"type": "string"}
                                    }
                                }
                            }),
                        ),
                        ("strip_metadata", boolean("Strip /Info metadata from output PDFs (default false).")),
                    ],
                    &["path", "groups"],
                )
            },
            run: split,
        },
        Tool {
            name: "app_get_foi_readiness",
            description: "Run an independent pre-disclosure forensic checklist on a PDF prior to Freedom of Information release: verifies single-revision clean rewrite, unencrypted status, absence of /Info, XMP /Metadata, /Thumb thumbnails, /PieceInfo, /EmbeddedFiles, /AcroForm, /Outlines, /StructTreeRoot, /Annots, Marked Content /ActualText, and zero residual PII or forbidden query hits.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable PDF file path to inspect before public disclosure.")),
                        (
                            "presets",
                            json!({
                                "type": "array",
                                "description": "PII presets to scan for residual leaks (default ['all_pii']).",
                                "items": {"type": "string"}
                            }),
                        ),
                        (
                            "queries",
                            json!({"type": "array", "items": {"type": "string"}, "description": "Optional forbidden literal strings that must not appear in the PDF."}),
                        ),
                    ],
                    &["path"],
                )
            },
            run: get_foi_readiness,
        },
        Tool {
            name: "app_export_foi_review_pdf",
            description: "Generate a non-destructive Freedom of Information approval review PDF (決裁確認用プレビュー) overlaying translucent crimson boxes, solid red borders, statutory reason pill tags, and a review-only warning banner while keeping original text fully readable underneath. Optionally writes an editable .sorane-redact.json project draft and official Non-Disclosure Schedule (.md/.csv/.xlsx).",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source PDF file path.")),
                        ("output_path", string("Destination approval review preview PDF file path.")),
                        ("password", string("Optional password to unlock an encrypted source PDF before scanning and generating the review preview.")),
                        (
                            "presets",
                            json!({
                                "type": "array",
                                "description": "PII presets to highlight (defaults to ['all_pii'] when queries and boxes are omitted).",
                                "items": {"type": "string"}
                            }),
                        ),
                        ("queries", json!({"type": "array", "items": {"type": "string"}})),
                        ("pages", json!({"type": "array", "items": {"type": "integer", "minimum": 1}})),
                        (
                            "boxes",
                            json!({
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "additionalProperties": false,
                                    "required": ["page", "x0", "y0", "x1", "y1"],
                                    "properties": {
                                        "page": {"type": "integer", "minimum": 1},
                                        "x0": {"type": "number"},
                                        "y0": {"type": "number"},
                                        "x1": {"type": "number"},
                                        "y1": {"type": "number"},
                                        "reason": {"type": "string"},
                                        "note": {"type": "string"}
                                    }
                                }
                            }),
                        ),
                        ("law_profile", string("Statutory reason profile: jp-national-foi, jp-appi, tokyo-foi, generic, or auto.")),
                        ("law_profile_path", string("Optional custom .yaml/.yml FOI reason profile path.")),
                        ("header_banner", string("Optional custom top review-only banner text.")),
                        ("project_output_path", string("Optional .json path to write a privacy-safe .sorane-redact.json draft project.")),
                        ("schedule_csv_path", string("Optional .csv path to write a UTF-8 BOM Non-Disclosure Schedule.")),
                        ("schedule_markdown_path", string("Optional .md path to write a Markdown Non-Disclosure Schedule.")),
                        ("schedule_xlsx_path", string("Optional .xlsx path to write an Excel Non-Disclosure Schedule.")),
                    ],
                    &["path", "output_path"],
                )
            },
            run: export_foi_review_pdf,
        },
        Tool {
            name: "app_export_foi_batch_redaction",
            description: "Batch-redact multiple PDFs in a folder or explicit file list using forensic FOI defaults, mandatory zero-leak verification, and pre-disclosure readiness checks. Writes redacted PDFs, per-file privacy-safe *.audit.json certificates, batch-summary.json, and combined non-disclosure-schedule.{csv,md,xlsx} into output_dir.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("input_dir", string("Optional source folder containing PDF files to batch-redact.")),
                        ("input_paths", json!({"type": "array", "items": {"type": "string"}, "description": "Optional explicit list of source PDF paths."})),
                        ("output_dir", string("Destination directory (created inside allowed folders) for redacted PDFs, audit JSONs, batch-summary.json, and combined schedules.")),
                        ("presets", json!({"type": "array", "items": {"type": "string"}, "description": "PII presets (default ['all_pii'])."})),
                        ("queries", json!({"type": "array", "items": {"type": "string"}})),
                        ("law_profile", string("Statutory reason profile: jp-national-foi, jp-appi, tokyo-foi, generic, or auto.")),
                        ("law_profile_path", string("Optional custom .yaml/.yml FOI reason profile path.")),
                        ("stamp_reason_labels", boolean("Stamp white statutory reason codes inside redacted black boxes (default true).")),
                        ("strip_classification_label", boolean("Strip Sorane-managed classification banners/metadata before redaction (default false).")),
                        ("write_xlsx_schedule", boolean("Also emit combined non-disclosure-schedule.xlsx alongside CSV and Markdown (default true).")),
                    ],
                    &["output_dir"],
                )
            },
            run: export_foi_batch_redaction,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;
    use ibis_pdf::page_ops::merge_pdfs;

    fn minimal_pdf(text: &str) -> Vec<u8> {
        use std::io::Write as _;
        let mut out = Vec::new();
        out.extend_from_slice(b"%PDF-1.4\n");
        let stream_bytes = format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET\n");
        let objs = [
            "1 0 obj\n<</Type /Catalog /Pages 2 0 R>>\nendobj\n".to_string(),
            "2 0 obj\n<</Type /Pages /Kids [3 0 R] /Count 1>>\nendobj\n".to_string(),
            "3 0 obj\n<</Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources <</Font <</F1 4 0 R>>>> /Contents 5 0 R>>\nendobj\n".to_string(),
            "4 0 obj\n<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>\nendobj\n".to_string(),
            format!("5 0 obj\n<</Length {}>>\nstream\n{stream_bytes}\nendstream\nendobj\n", stream_bytes.len()),
        ];
        let mut offsets = Vec::new();
        for o in &objs {
            offsets.push(out.len());
            out.extend_from_slice(o.as_bytes());
        }
        let xref_off = out.len();
        let _ = writeln!(out, "xref\n0 {}", objs.len() + 1);
        out.extend_from_slice(b"0000000000 65535 f \n");
        for off in offsets {
            let _ = writeln!(out, "{off:010} 00000 n ");
        }
        let _ = write!(out, "trailer\n<</Size {} /Root 1 0 R>>\nstartxref\n{xref_off}\n%%EOF\n", objs.len() + 1);
        out
    }

    #[test]
    fn pdf_get_info_reports_signature_match_without_claiming_trust() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("signed.pdf");
        fs::write(&path, include_bytes!("../../ibis-pdf/tests/fixtures/signatures/ml-dsa-87-sha512.pdf")).unwrap();
        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        let info = get_info(&mut svc, &json!({"path": path.to_str().unwrap()})).unwrap();
        assert_eq!(info["signature_count"], 1);
        let sig = &info["signatures"][0];
        assert_eq!(sig["coverage"]["status"], "whole_file");
        assert_eq!(sig["cms"]["signers"][0]["status"], "matches_embedded_key");
        assert_eq!(sig["cms"]["signers"][0]["signature_oid"], "2.16.840.1.101.3.4.3.19");
        assert_eq!(sig["certificate_trust"], "not_checked");
        assert_eq!(sig["timestamp"], "not_checked");
    }

    #[test]
    fn pdf_get_info_uses_caller_selected_trust_and_embedded_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("archive.pdf");
        let root = dir.path().join("fixture-root.pem");
        let pdf = include_bytes!("../../ibis-pdf/tests/fixtures/evidence/archive.pdf");
        fs::write(&path, pdf).unwrap();
        fs::write(&root, include_bytes!("../../ibis-pdf/tests/fixtures/evidence/root.pem")).unwrap();
        let mut container = PdfContainer::from_bytes(pdf.to_vec()).unwrap();
        let observed = inspect_signature_evidence(&mut container, &[], None).unwrap();
        let reference = observed.signatures[1].document_timestamp.as_ref().unwrap()
            .certificate.reference_unix_seconds.unwrap() + 30;
        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        let info = get_info(&mut svc, &json!({
            "path": path.to_str().unwrap(), "trust_anchor_paths": [root.to_str().unwrap()],
            "reference_unix_seconds": reference,
        })).unwrap();
        assert_eq!(info["dss"]["covering_trusted_timestamp_index"], 1);
        assert_eq!(info["signatures"][0]["certificate_trust"], "trusted");
        assert_eq!(info["signatures"][0]["revocation"], "good");
        assert_eq!(info["signatures"][1]["document_timestamp"]["status"], "matches");
    }

    #[test]
    fn tools_pdf_roundtrip_info_merge_split_redact() {
        let dir = tempfile::tempdir().unwrap();
        let p1 = dir.path().join("a.pdf");
        let p2 = dir.path().join("b.pdf");
        let merged = dir.path().join("merged.pdf");
        let redacted = dir.path().join("redacted.pdf");

        fs::write(&p1, minimal_pdf("PublicLine")).unwrap();
        fs::write(&p2, minimal_pdf("Confidential: 9999")).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        let m_res = merge(
            &mut svc,
            &json!({
                "input_paths": [p1.to_str().unwrap(), p2.to_str().unwrap()],
                "output_path": merged.to_str().unwrap(),
            }),
        )
        .unwrap();
        assert_eq!(m_res["page_count"], 2);

        let info = get_info(&mut svc, &json!({ "path": merged.to_str().unwrap() })).unwrap();
        assert_eq!(info["page_count"], 2);

        let red = svc
            .call(
                "app_export_redacted_pdf",
                &json!({
                    "path": merged.to_str().unwrap(),
                    "output_path": redacted.to_str().unwrap(),
                    "regions": [{"page": 2, "rect": [70.0, 715.0, 250.0, 735.0]}],
                }),
            )
            .unwrap();
        assert_eq!(red["pages_redacted"], 1);
        assert!(red["glyphs_removed"].as_u64().unwrap_or(0) >= 1);

        let out_bytes = fs::read(&redacted).unwrap();
        assert!(!out_bytes.windows(b"9999".len()).any(|w| w == b"9999"));
        // Verify merge_pdfs is still directly callable
        let _ = merge_pdfs(&[&fs::read(&p1).unwrap()]).unwrap();
    }

    #[test]
    fn foi_pdf_candidate_scan_redact_verify_and_audit_certificate_workflow() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("foi-source.pdf");
        let redacted = dir.path().join("foi-disclosed.pdf");
        let audit_path = dir.path().join("foi-audit.json");

        // Monospace Courier PDF containing public header + phone + email + postal code on same stream.
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let stream = "BT /F1 12 Tf 72 740 Td (PublicCase#42 TEL 03-1234-5678 Mail alice@example.go.jp) Tj ET\n";
        let objs = [
            "1 0 obj\n<</Type /Catalog /Pages 2 0 R>>\nendobj\n".to_string(),
            "2 0 obj\n<</Type /Pages /Kids [3 0 R] /Count 1>>\nendobj\n".to_string(),
            "3 0 obj\n<</Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources <</Font <</F1 4 0 R>>>> /Contents 5 0 R>>\nendobj\n".to_string(),
            "4 0 obj\n<</Type /Font /Subtype /Type1 /BaseFont /Courier>>\nendobj\n".to_string(),
            format!("5 0 obj\n<</Length {}>>\nstream\n{stream}endstream\nendobj\n", stream.len()),
        ];
        let mut offsets = Vec::new();
        for o in &objs {
            offsets.push(pdf.len());
            pdf.extend_from_slice(o.as_bytes());
        }
        let xref = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<</Size {} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1)
                .as_bytes(),
        );
        fs::write(&src, &pdf).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        // 1. Scan candidates using all_pii preset.
        let scan = svc
            .call(
                "app_list_pdf_redaction_candidates",
                &json!({
                    "path": src.to_str().unwrap(),
                    "presets": ["all_pii"],
                }),
            )
            .unwrap();
        assert_eq!(scan["count"], 2);

        // 2. Redact with all_pii + FOI law_profile + leak-0 verification + audit certificate.
        let res = svc
            .call(
                "app_export_redacted_pdf",
                &json!({
                    "path": src.to_str().unwrap(),
                    "output_path": redacted.to_str().unwrap(),
                    "presets": ["all_pii"],
                    "law_profile": "jp-national-foi",
                    "audit_path": audit_path.to_str().unwrap(),
                }),
            )
            .unwrap();
        assert_eq!(res["pages_redacted"], 1);
        assert_eq!(res["leak_check_passed"], true);

        // Verify surrounding public text survived intact while PII is completely gone!
        let out_bytes = fs::read(&redacted).unwrap();
        let mut c = PdfContainer::from_bytes(out_bytes).unwrap();
        let scene = ibis_pdf::interpret::interpret_page_scene(&mut c, 0).unwrap();
        let extracted: String = scene.text_index.chars.iter().map(|ch| ch.ch).collect();
        assert!(extracted.contains("PublicCase#42"), "public prefix lost: {extracted}");
        assert!(!extracted.contains("03-1234-5678"), "phone leaked: {extracted}");
        assert!(!extracted.contains("alice@example.go.jp"), "email leaked: {extracted}");

        // Audit JSON certificate must record verification & boxes WITHOUT leaking raw PII!
        let audit_raw = fs::read_to_string(&audit_path).unwrap();
        assert!(!audit_raw.contains("03-1234-5678"), "audit JSON must not leak raw phone");
        assert!(!audit_raw.contains("alice@example.go.jp"), "audit JSON must not leak raw email");
        let audit_json: Value = serde_json::from_str(&audit_raw).unwrap();
        assert_eq!(audit_json["leak_check_passed"], true);
        assert_eq!(audit_json["regions"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn foi_review_project_readiness_and_batch_mcp_tools_e2e() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("case-a.pdf");
        let src2 = dir.path().join("case-b.pdf");
        let review_pdf = dir.path().join("case-a-review.pdf");
        let project_json = dir.path().join("case-a.sorane-redact.json");
        let final_pdf = dir.path().join("case-a-disclosed.pdf");
        let sched_csv = dir.path().join("schedule.csv");
        let sched_xlsx = dir.path().join("schedule.xlsx");
        let batch_out = dir.path().join("batch-out");

        fs::write(&src, minimal_pdf("CaseA TEL 090-1111-2222 End")).unwrap();
        fs::write(&src2, minimal_pdf("CaseB Mail citizen@example.jp End")).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        // 1. Pre-redaction readiness check must fail (residual PII present).
        let before = svc
            .call("app_get_foi_readiness", &json!({ "path": src.to_str().unwrap() }))
            .unwrap();
        assert_eq!(before["ready"], false);
        assert_eq!(before["residual_pii_count"], 1);
        assert!(!before.to_string().contains("090-1111-2222"));

        // 2. Export translucent crimson review preview PDF + .sorane-redact.json draft + schedules under tokyo-foi.
        let rev = svc
            .call(
                "app_export_foi_review_pdf",
                &json!({
                    "path": src.to_str().unwrap(),
                    "output_path": review_pdf.to_str().unwrap(),
                    "law_profile": "tokyo-foi",
                    "project_output_path": project_json.to_str().unwrap(),
                    "schedule_csv_path": sched_csv.to_str().unwrap(),
                    "schedule_xlsx_path": sched_xlsx.to_str().unwrap(),
                }),
            )
            .unwrap();
        assert_eq!(rev["law_profile"], "tokyo-foi");
        assert_eq!(rev["boxes_marked"], 1);
        assert!(review_pdf.is_file());
        assert!(project_json.is_file());
        assert!(sched_csv.is_file());
        assert!(sched_xlsx.is_file());
        let proj_text = fs::read_to_string(&project_json).unwrap();
        assert!(proj_text.contains("7条2号"));
        assert!(!proj_text.contains("090-1111-2222"));

        // 3. Apply approved .sorane-redact.json draft in unified app_export_redacted_pdf and verify readiness == true!
        let applied = svc
            .call(
                "app_export_redacted_pdf",
                &json!({
                    "path": src.to_str().unwrap(),
                    "output_path": final_pdf.to_str().unwrap(),
                    "law_profile": "tokyo-foi",
                    "project_path": project_json.to_str().unwrap(),
                }),
            )
            .unwrap();
        assert_eq!(applied["pages_redacted"], 1);
        assert_eq!(applied["leak_check_passed"], true);

        let after = svc
            .call("app_get_foi_readiness", &json!({ "path": final_pdf.to_str().unwrap() }))
            .unwrap();
        assert_eq!(after["ready"], true, "readiness checks: {after}");
        assert_eq!(after["residual_pii_count"], 0);

        // 4. Batch-redact a dedicated folder containing both PDFs.
        let batch_in = dir.path().join("batch-in");
        fs::create_dir_all(&batch_in).unwrap();
        fs::copy(&src, batch_in.join("case-a.pdf")).unwrap();
        fs::copy(&src2, batch_in.join("case-b.pdf")).unwrap();

        let batch = svc
            .call(
                "app_export_foi_batch_redaction",
                &json!({
                    "input_dir": batch_in.to_str().unwrap(),
                    "output_dir": batch_out.to_str().unwrap(),
                    "law_profile": "jp-appi",
                }),
            )
            .unwrap();
        assert_eq!(batch["summary"]["total_files"], 2);
        assert_eq!(batch["summary"]["succeeded_files"], 2);
        assert_eq!(batch["summary"]["verified_zero_leak_files"], 2);
        assert_eq!(batch["summary"]["foi_ready_files"], 2);
        assert!(batch_out.join("batch-summary.json").is_file());
        assert!(batch_out.join("non-disclosure-schedule.csv").is_file());
        assert!(batch_out.join("non-disclosure-schedule.md").is_file());
        assert!(batch_out.join("non-disclosure-schedule.xlsx").is_file());
        assert!(batch_out.join("case-a-redacted.pdf").is_file());
        assert!(batch_out.join("case-b-redacted.pdf").is_file());
    }

    #[test]
    fn foi_mcp_unlocks_password_encrypted_pdf_into_clean_unencrypted_disclosed_copy() {
        let dir = tempfile::tempdir().unwrap();
        let enc_path = dir.path().join("locked.pdf");
        let review_pdf = dir.path().join("locked-review.pdf");
        let project_json = dir.path().join("locked.sorane-redact.json");
        let out_pdf = dir.path().join("locked-disclosed.pdf");

        let plain = minimal_pdf("CaseLocked TEL 090-8888-7777 End");
        let mut seed = 0x3Cu8;
        let mut rng = |buf: &mut [u8]| {
            for b in buf.iter_mut() {
                seed = seed.wrapping_mul(37).wrapping_add(11);
                *b = seed;
            }
        };
        let encrypted = PdfContainer::encrypt_bytes_aes256(
            plain,
            "open-pw",
            Some("owner-pw"),
            ibis_pdf::Permissions::ALL,
            true,
            &mut rng,
        )
        .unwrap();
        fs::write(&enc_path, &encrypted).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        // Without password, scanning must reject the encrypted PDF.
        assert!(
            svc.call(
                "app_list_pdf_redaction_candidates",
                &json!({ "path": enc_path.to_str().unwrap() }),
            )
            .is_err()
        );

        // With password, scanning finds the phone number.
        let scanned = svc
            .call(
                "app_list_pdf_redaction_candidates",
                &json!({
                    "path": enc_path.to_str().unwrap(),
                    "password": "open-pw",
                }),
            )
            .unwrap();
        assert_eq!(scanned["count"], 1);

        // Review preview + draft project hash matches the raw on-disk encrypted PDF.
        let rev = svc
            .call(
                "app_export_foi_review_pdf",
                &json!({
                    "path": enc_path.to_str().unwrap(),
                    "output_path": review_pdf.to_str().unwrap(),
                    "password": "open-pw",
                    "project_output_path": project_json.to_str().unwrap(),
                }),
            )
            .unwrap();
        assert_eq!(rev["boxes_marked"], 1);
        assert!(review_pdf.is_file());
        assert!(project_json.is_file());

        // Redact using the approved draft + password -> clean unencrypted public PDF.
        let redacted = svc
            .call(
                "app_export_redacted_pdf",
                &json!({
                    "path": enc_path.to_str().unwrap(),
                    "output_path": out_pdf.to_str().unwrap(),
                    "password": "open-pw",
                    "project_path": project_json.to_str().unwrap(),
                }),
            )
            .unwrap();
        assert_eq!(redacted["pages_redacted"], 1);
        assert_eq!(redacted["leak_check_passed"], true);

        let readiness = svc
            .call(
                "app_get_foi_readiness",
                &json!({ "path": out_pdf.to_str().unwrap() }),
            )
            .unwrap();
        assert_eq!(readiness["ready"], true, "readiness: {readiness}");
        assert_eq!(readiness["is_encrypted"], false);
        assert_eq!(readiness["residual_pii_count"], 0);
    }
}


