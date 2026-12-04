// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for PDF page operations (inspect, merge, split,
//! reorder/rotate/delete) and true content-stream redaction.

use std::fs;

use ibis_pdf::PdfContainer;
use ibis_pdf::page_ops::{
    PageTransformSpec, RedactionBox, RedactionOptions, merge_pdfs, redact_boxes,
    redact_text_queries, transform_pages,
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

fn redact(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, &["pdf"], true)?;
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("output_path")?, &["pdf"], false)?;
    let strip_metadata = args
        .get("strip_metadata")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let draw_black_box = args
        .get("draw_black_box")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let opts = RedactionOptions {
        strip_metadata,
        draw_black_box,
    };

    let mut current_bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let mut total_removed_ops = 0usize;
    let mut total_removed_annots = 0usize;
    let mut total_boxes = 0usize;
    let mut max_redacted_pages = 0usize;

    if let Some(queries_val) = args.get("queries").and_then(|v| v.as_array()) {
        let queries: Vec<&str> = queries_val.iter().filter_map(|v| v.as_str()).collect();
        if !queries.is_empty() {
            let pages_filter: Option<Vec<usize>> = args
                .get("pages")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_u64().map(|n| n as usize)).collect());
            let (next_bytes, report) = redact_text_queries(
                &current_bytes,
                pages_filter.as_deref(),
                &queries,
                opts,
            )
            .map_err(|e| ToolError::invalid(e.to_string()))?;
            current_bytes = next_bytes;
            total_removed_ops += report.removed_text_ops;
            total_removed_annots += report.removed_annots;
            total_boxes += report.boxes_applied;
            max_redacted_pages = max_redacted_pages.max(report.redacted_pages);
        }
    }

    if let Some(boxes_val) = args.get("boxes").and_then(|v| v.as_array()) {
        let mut boxes = Vec::with_capacity(boxes_val.len());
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
            boxes.push(RedactionBox {
                page_1based,
                rect: PdfRect { x0, y0, x1, y1 },
            });
        }
        if !boxes.is_empty() {
            let (next_bytes, report) =
                redact_boxes(&current_bytes, &boxes, opts).map_err(|e| ToolError::invalid(e.to_string()))?;
            current_bytes = next_bytes;
            total_removed_ops += report.removed_text_ops;
            total_removed_annots += report.removed_annots;
            total_boxes += report.boxes_applied;
            max_redacted_pages = max_redacted_pages.max(report.redacted_pages);
        }
    }

    if total_boxes == 0 && strip_metadata {
        // Still perform metadata strip if requested
        let mut c = PdfContainer::from_bytes(current_bytes.clone())
            .map_err(|e| ToolError::invalid(e.to_string()))?;
        let count = collect_pages(&mut c).map_err(|e| ToolError::invalid(e.to_string()))?.len();
        let specs: Vec<PageTransformSpec> = (1..=count)
            .map(|p| PageTransformSpec {
                page_1based: p,
                rotate_delta_deg: 0,
            })
            .collect();
        current_bytes = transform_pages(&current_bytes, &specs, true)
            .map_err(|e| ToolError::invalid(e.to_string()))?;
    }

    fs::write(&out_path, &current_bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_path.display())))?;

    Ok(json!({
        "written": out_path.display().to_string(),
        "bytes": current_bytes.len(),
        "redacted_pages": max_redacted_pages,
        "removed_text_ops": total_removed_ops,
        "removed_annots": total_removed_annots,
        "boxes_applied": total_boxes,
        "strip_metadata": strip_metadata,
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
            name: "pdf_redact",
            description: "True PDF redaction: removes underlying text operators and intersecting annotations from PDF content streams, paints black boxes, and performs a full rewrite.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source PDF file path.")),
                        ("output_path", string("Destination redacted PDF file path.")),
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
                                        "y1": {"type": "number"}
                                    }
                                }
                            }),
                        ),
                        ("strip_metadata", boolean("Strip /Info metadata and prior revisions (default true).")),
                        ("draw_black_box", boolean("Draw solid black boxes over redacted areas (default true).")),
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
}

