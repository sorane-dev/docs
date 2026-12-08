// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for PDF page operations (inspect, merge, split,
//! reorder/rotate/delete) and true content-stream redaction.

use std::fs;

use ibis_pdf::PdfContainer;
use ibis_pdf::page_ops::{
    PageTransformSpec, RedactionBox, RedactionOptions, merge_pdfs, transform_pages,
};
use ibis_pdf::redaction::{
    PiiPreset, redact_boxes_with_decoder, scan_redaction_candidates, verify_redaction,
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

fn list_pdf_redaction_candidates(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, &["pdf"], true)?;
    let bytes = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;

    let pages_filter: Option<Vec<usize>> = args
        .get("pages")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_u64().map(|n| n as usize)).collect());
    let queries: Vec<&str> = args
        .get("queries")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    let preset_names: Vec<&str> = args
        .get("presets")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_else(|| {
            if queries.is_empty() {
                vec!["all_pii"]
            } else {
                Vec::new()
            }
        });
    let presets = PiiPreset::parse_list(&preset_names);

    let candidates = scan_redaction_candidates(&bytes, pages_filter.as_deref(), &queries, &presets)
        .map_err(|e| ToolError::invalid(e.to_string()))?;

    let mut counts_by_category: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut items = Vec::with_capacity(candidates.len());
    for c in &candidates {
        *counts_by_category.entry(c.category.clone()).or_insert(0) += 1;
        items.push(json!({
            "page": c.page_1based,
            "rect": {
                "x0": (c.rect.x0 * 100.0).round() / 100.0,
                "y0": (c.rect.y0 * 100.0).round() / 100.0,
                "x1": (c.rect.x1 * 100.0).round() / 100.0,
                "y1": (c.rect.y1 * 100.0).round() / 100.0,
            },
            "matched_text": c.matched_text,
            "category": c.category,
            "suggested_reason": c.suggested_reason,
            "context": c.context,
        }));
    }

    Ok(json!({
        "path": path.display().to_string(),
        "total_candidates": candidates.len(),
        "counts_by_category": counts_by_category,
        "presets_applied": presets.iter().map(|p| p.id()).collect::<Vec<_>>(),
        "candidates": items,
    }))
}

fn redact(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, &["pdf"], true)?;
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("output_path")?, &["pdf"], false)?;
    let audit_out_path = match args.get("audit_output_path").and_then(|v| v.as_str()) {
        Some(raw) if !raw.trim().is_empty() => {
            Some(paths::resolve(&service.allow_dirs, raw, &["json"], false)?)
        }
        _ => None,
    };

    let strip_metadata = args
        .get("strip_metadata")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let draw_black_box = args
        .get("draw_black_box")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let redact_form_xobjects = args
        .get("redact_form_xobjects")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let redact_images = args
        .get("redact_images")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let strip_classification_label = args
        .get("strip_classification_label")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let verify = args.get("verify").and_then(|v| v.as_bool()).unwrap_or(true);
    let strict_verify = args
        .get("strict_verify")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let use_suggested_reasons = args
        .get("use_suggested_reasons")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let default_reason_label = args
        .get("reason_label")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let opts = RedactionOptions {
        strip_metadata,
        draw_black_box,
        redact_form_xobjects,
        redact_images,
        ..RedactionOptions::foi_default()
    };

    let original_bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let source_sha256 = crate::tools_security::sha256_hex(&original_bytes);
    let mut current_bytes = original_bytes;

    let mut classification_stripped = false;
    if strip_classification_label {
        let mut strip_opts = ibis_formats::sensitivity::RemoveLabelOptions::default();
        strip_opts.allow_confidential = true;
        strip_opts.sanitize = false;
        let fname = path.file_name().and_then(|n| n.to_str());
        let (cleaned, rep) =
            ibis_formats::sensitivity::remove_classification_label(&current_bytes, fname, &strip_opts)
                .map_err(ToolError::invalid)?;
        current_bytes = cleaned;
        classification_stripped = rep.classification_removed;
    }

    let pages_filter: Option<Vec<usize>> = args
        .get("pages")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_u64().map(|n| n as usize)).collect());
    let queries: Vec<&str> = args
        .get("queries")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    let preset_names: Vec<&str> = args
        .get("presets")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    let presets = PiiPreset::parse_list(&preset_names);

    let mut all_boxes: Vec<RedactionBox> = Vec::new();
    let mut labeled_boxes: Vec<(RedactionBox, String)> = Vec::new();
    let mut audit_entries: Vec<Value> = Vec::new();
    let mut forbidden_queries: Vec<String> = queries
        .iter()
        .filter(|q| !q.is_empty())
        .map(|q| (*q).to_string())
        .collect();

    if !queries.is_empty() || !presets.is_empty() {
        let candidates = scan_redaction_candidates(
            &current_bytes,
            pages_filter.as_deref(),
            &queries,
            &presets,
        )
        .map_err(|e| ToolError::invalid(e.to_string()))?;
        for c in candidates {
            let rbox = RedactionBox {
                page_1based: c.page_1based,
                rect: c.rect,
            };
            if !forbidden_queries.iter().any(|q| q == &c.matched_text) {
                forbidden_queries.push(c.matched_text);
            }
            let reason = default_reason_label
                .clone()
                .or_else(|| use_suggested_reasons.then(|| c.suggested_reason.clone()));
            if let Some(ref lbl) = reason {
                labeled_boxes.push((rbox, lbl.clone()));
            }
            audit_entries.push(json!({
                "page": rbox.page_1based,
                "rect": {
                    "x0": (rbox.rect.x0 * 100.0).round() / 100.0,
                    "y0": (rbox.rect.y0 * 100.0).round() / 100.0,
                    "x1": (rbox.rect.x1 * 100.0).round() / 100.0,
                    "y1": (rbox.rect.y1 * 100.0).round() / 100.0,
                },
                "category": c.category,
                "reason": reason,
            }));
            all_boxes.push(rbox);
        }
    }

    if let Some(boxes_val) = args.get("boxes").and_then(|v| v.as_array()) {
        for b in boxes_val {
            let page_1based = b
                .get("page")
                .and_then(|v| v.as_u64())
                .ok_or_else(|| ToolError::invalid("each box requires integer 'page'"))?
                as usize;
            let x0 = b
                .get("x0")
                .and_then(|v| v.as_f64())
                .ok_or_else(|| ToolError::invalid("box missing x0"))? as f32;
            let y0 = b
                .get("y0")
                .and_then(|v| v.as_f64())
                .ok_or_else(|| ToolError::invalid("box missing y0"))? as f32;
            let x1 = b
                .get("x1")
                .and_then(|v| v.as_f64())
                .ok_or_else(|| ToolError::invalid("box missing x1"))? as f32;
            let y1 = b
                .get("y1")
                .and_then(|v| v.as_f64())
                .ok_or_else(|| ToolError::invalid("box missing y1"))? as f32;
            let rbox = RedactionBox {
                page_1based,
                rect: PdfRect { x0, y0, x1, y1 },
            };
            let box_reason = b
                .get("reason")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| default_reason_label.clone());
            if let Some(ref lbl) = box_reason {
                labeled_boxes.push((rbox, lbl.clone()));
            }
            audit_entries.push(json!({
                "page": rbox.page_1based,
                "rect": {
                    "x0": (rbox.rect.x0 * 100.0).round() / 100.0,
                    "y0": (rbox.rect.y0 * 100.0).round() / 100.0,
                    "x1": (rbox.rect.x1 * 100.0).round() / 100.0,
                    "y1": (rbox.rect.y1 * 100.0).round() / 100.0,
                },
                "category": "box",
                "reason": box_reason,
            }));
            all_boxes.push(rbox);
        }
    }

    let report = if !all_boxes.is_empty() {
        let (next_bytes, rep) = redact_boxes_with_decoder(
            &current_bytes,
            &all_boxes,
            opts,
            Some(&ibis_formats::pdf_redaction::decode_pdf_image_for_redaction),
        )
        .map_err(|e| ToolError::invalid(e.to_string()))?;
        current_bytes = next_bytes;
        rep
    } else {
        if strip_metadata {
            let mut c = PdfContainer::from_bytes(current_bytes.clone())
                .map_err(|e| ToolError::invalid(e.to_string()))?;
            let count = collect_pages(&mut c)
                .map_err(|e| ToolError::invalid(e.to_string()))?
                .len();
            let specs: Vec<PageTransformSpec> = (1..=count)
                .map(|p| PageTransformSpec {
                    page_1based: p,
                    rotate_delta_deg: 0,
                })
                .collect();
            current_bytes = transform_pages(&current_bytes, &specs, true)
                .map_err(|e| ToolError::invalid(e.to_string()))?;
        }
        ibis_pdf::page_ops::RedactionReport::default()
    };

    // Run post-redaction leak verification BEFORE stamping reason-code overlays
    // so that zero original characters inside redacted boxes can hide behind labels.
    let verification_json = if verify {
        let query_refs: Vec<&str> = forbidden_queries.iter().map(String::as_str).collect();
        let v = verify_redaction(&current_bytes, &all_boxes, &query_refs)
            .map_err(|e| ToolError::invalid(e.to_string()))?;
        if strict_verify && !v.verified_zero_leak {
            return Err(ToolError::invalid(format!(
                "post-redaction leak verification failed: remaining_query_hits={:?}, remaining_box_text={:?}; output file was not written",
                v.remaining_query_hits, v.remaining_box_text
            )));
        }
        Some(json!({
            "verified_zero_leak": v.verified_zero_leak,
            "remaining_query_hits": v.remaining_query_hits,
            "remaining_box_text": v.remaining_box_text
                .iter()
                .map(|(p, txt)| json!({ "page": p, "chars": txt.chars().count() }))
                .collect::<Vec<_>>(),
            "metadata_stripped": v.metadata_stripped,
            "pages_verified": v.pages_verified,
        }))
    } else {
        None
    };

    let reason_labels_applied = if draw_black_box && !labeled_boxes.is_empty() {
        current_bytes =
            ibis_formats::pdf_redaction::stamp_redaction_reason_labels(&current_bytes, &labeled_boxes)
                .map_err(ToolError::invalid)?;
        labeled_boxes.len()
    } else {
        0
    };

    fs::write(&out_path, &current_bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_path.display())))?;
    let output_sha256 = crate::tools_security::sha256_hex(&current_bytes);

    let audit_written = if let Some(ref audit_path) = audit_out_path {
        let cert = json!({
            "schema": "sorane.docs.pdf_redaction_audit.v1",
            "created_unix": crate::clock::unix_seconds(),
            "source_filename": path.file_name().and_then(|n| n.to_str()).unwrap_or(""),
            "source_sha256": source_sha256,
            "output_filename": out_path.file_name().and_then(|n| n.to_str()).unwrap_or(""),
            "output_sha256": output_sha256,
            "redacted_pages": report.redacted_pages,
            "removed_text_ops": report.removed_text_ops,
            "removed_glyphs": report.removed_glyphs,
            "removed_annots": report.removed_annots,
            "redacted_form_xobjects": report.redacted_form_xobjects,
            "redacted_images": report.redacted_images,
            "boxes_applied": report.boxes_applied,
            "reason_labels_applied": reason_labels_applied,
            "strip_metadata": strip_metadata,
            "classification_stripped": classification_stripped,
            "verification": verification_json,
            "entries": audit_entries,
        });
        let cert_bytes = serde_json::to_vec_pretty(&cert)
            .map_err(|e| ToolError::new("internal", e.to_string()))?;
        fs::write(audit_path, &cert_bytes)
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", audit_path.display())))?;
        Some(audit_path.display().to_string())
    } else {
        None
    };

    Ok(json!({
        "written": out_path.display().to_string(),
        "bytes": current_bytes.len(),
        "source_sha256": source_sha256,
        "output_sha256": output_sha256,
        "redacted_pages": report.redacted_pages,
        "removed_text_ops": report.removed_text_ops,
        "removed_glyphs": report.removed_glyphs,
        "removed_annots": report.removed_annots,
        "redacted_form_xobjects": report.redacted_form_xobjects,
        "redacted_images": report.redacted_images,
        "boxes_applied": report.boxes_applied,
        "reason_labels_applied": reason_labels_applied,
        "strip_metadata": strip_metadata,
        "classification_stripped": classification_stripped,
        "verification": verification_json,
        "audit_written": audit_written,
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
            name: "app_list_pdf_redaction_candidates",
            description: "Scan a PDF for Freedom of Information (情報公開) redaction candidates using built-in Japanese/ASCII PII presets (my_number, phone, email, postal_code, bank_account, corporate_number, jp_name_field, jp_address_field, all_pii) and/or literal text queries without modifying the PDF. Returns page numbers, exact PDF bounding boxes, matched text, categories, suggested FOI reason codes (e.g. 5条1号), and surrounding context.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable PDF file path.")),
                        (
                            "presets",
                            json!({
                                "type": "array",
                                "description": "PII preset IDs: all_pii, my_number, phone, email, postal_code, bank_account, corporate_number, jp_name_field, jp_address_field. Defaults to ['all_pii'] when queries is omitted.",
                                "items": {"type": "string"}
                            }),
                        ),
                        (
                            "queries",
                            json!({"type": "array", "items": {"type": "string"}, "description": "Optional literal strings to locate on pages."}),
                        ),
                        (
                            "pages",
                            json!({"type": "array", "items": {"type": "integer", "minimum": 1}, "description": "Optional 1-based page filter."}),
                        ),
                    ],
                    &["path"],
                )
            },
            run: list_pdf_redaction_candidates,
        },
        Tool {
            name: "pdf_redact",
            description: "True FOI PDF redaction: surgically removes underlying glyphs (supporting Type0 CID/Japanese fonts), recursively rewrites Form XObjects, destructively blacks out intersecting Image XObject pixels, removes intersecting annotations, runs post-redaction zero-leak verification, optionally stamps white FOI non-disclosure reason labels (e.g. 5条1号), strips metadata/prior revisions, and optionally writes a privacy-safe audit certificate JSON.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source PDF file path.")),
                        ("output_path", string("Destination redacted PDF file path.")),
                        (
                            "presets",
                            json!({
                                "type": "array",
                                "description": "Optional built-in FOI PII presets to auto-detect and redact (all_pii, my_number, phone, email, postal_code, bank_account, corporate_number, jp_name_field, jp_address_field).",
                                "items": {"type": "string"}
                            }),
                        ),
                        (
                            "queries",
                            json!({"type": "array", "items": {"type": "string"}}),
                        ),
                        (
                            "pages",
                            json!({"type": "array", "items": {"type": "integer", "minimum": 1}}),
                        ),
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
                                        "reason": {"type": "string", "description": "Optional FOI non-disclosure reason label painted in white inside this black box (e.g. '5条1号')."}
                                    }
                                }
                            }),
                        ),
                        ("strip_metadata", boolean("Strip /Info metadata and prior revisions (default true).")),
                        ("draw_black_box", boolean("Draw solid black boxes over redacted areas (default true).")),
                        ("redact_form_xobjects", boolean("Recursively redact text/images inside intersecting Form XObjects instead of refusing (default true).")),
                        ("redact_images", boolean("Destructively black out intersecting pixels of Image XObjects (JPEG/PNG/Flate/Raw) instead of refusing (default true).")),
                        ("reason_label", string("Optional default FOI non-disclosure reason text stamped in white inside every black box (e.g. '5条1号', '非開示').")),
                        ("use_suggested_reasons", boolean("When reason_label is omitted, stamp each preset's default FOI reason code (e.g. '5条1号' / '5条2号イ') inside its black box (default false).")),
                        ("strip_classification_label", boolean("Remove any Sorane-managed classification banner/metadata before redaction (default false).")),
                        ("verify", boolean("Run post-redaction leak verification re-scanning every page before stamping reason labels (default true).")),
                        ("strict_verify", boolean("Refuse to write output_path if post-redaction verification detects any remaining text inside redacted boxes or forbidden queries (default true).")),
                        ("audit_output_path", string("Optional .json path to write a privacy-safe FOI redaction audit certificate (sorane.docs.pdf_redaction_audit.v1, omitting raw redacted PII).")),
                    ],
                    &["path", "output_path"],
                )
            },
            run: redact,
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

        let red = redact(
            &mut svc,
            &json!({
                "path": merged.to_str().unwrap(),
                "output_path": redacted.to_str().unwrap(),
                "boxes": [{"page": 2, "x0": 70.0, "y0": 715.0, "x1": 250.0, "y1": 735.0}],
                "strip_metadata": true,
            }),
        )
        .unwrap();
        assert_eq!(red["redacted_pages"], 1);
        assert_eq!(red["removed_text_ops"], 1);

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
        assert_eq!(scan["total_candidates"], 2);
        assert_eq!(scan["counts_by_category"]["phone"], 1);
        assert_eq!(scan["counts_by_category"]["email"], 1);

        // 2. Redact with all_pii + suggested FOI reason codes + leak verification + audit certificate.
        let res = svc
            .call(
                "pdf_redact",
                &json!({
                    "path": src.to_str().unwrap(),
                    "output_path": redacted.to_str().unwrap(),
                    "presets": ["all_pii"],
                    "use_suggested_reasons": true,
                    "verify": true,
                    "strict_verify": true,
                    "audit_output_path": audit_path.to_str().unwrap(),
                }),
            )
            .unwrap();
        assert_eq!(res["redacted_pages"], 1);
        assert_eq!(res["boxes_applied"], 2);
        assert_eq!(res["reason_labels_applied"], 2);
        assert_eq!(res["verification"]["verified_zero_leak"], true);
        assert_eq!(res["verification"]["metadata_stripped"], true);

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
        assert_eq!(audit_json["schema"], "sorane.docs.pdf_redaction_audit.v1");
        assert_eq!(audit_json["verification"]["verified_zero_leak"], true);
        assert_eq!(audit_json["entries"].as_array().unwrap().len(), 2);
        assert_eq!(audit_json["entries"][0]["reason"], "5条1号");
    }
}

