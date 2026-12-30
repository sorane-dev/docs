// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for pre-publication risk inspection and sanitization
//! of OOXML (`.docx`, `.xlsx`, `.pptx`) and PDF files.

use std::{fs, io::Write as _, path::Path};

use ibis_formats::embedded_objects;
use ibis_formats::sanitize::{SanitizeOptions, inspect_ooxml_risks, sanitize_ooxml};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, boolean, object, string};
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

fn inspect_risks(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["xlsx", "docx", "pptx"],
        true,
    )?;
    let bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let report = inspect_ooxml_risks(&bytes).map_err(ToolError::invalid)?;
    serde_json::to_value(report).map_err(|e| ToolError::new("internal", e.to_string()))
}

fn sanitize(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["xlsx", "docx", "pptx"],
        true,
    )?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("xlsx");
    let out_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        &[ext],
        false,
    )?;

    let defaults = SanitizeOptions::default();
    let opts = SanitizeOptions {
        strip_metadata: args
            .get("strip_metadata")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.strip_metadata),
        remove_comments: args
            .get("remove_comments")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.remove_comments),
        remove_hidden_sheets: args
            .get("remove_hidden_sheets")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.remove_hidden_sheets),
        remove_hidden_rows_cols: args
            .get("remove_hidden_rows_cols")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.remove_hidden_rows_cols),
        accept_tracked_changes: args
            .get("accept_tracked_changes")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.accept_tracked_changes),
        remove_speaker_notes: args
            .get("remove_speaker_notes")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.remove_speaker_notes),
        strip_image_provenance: args
            .get("strip_image_provenance")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.strip_image_provenance),
        preserve_sensitivity_metadata: args
            .get("preserve_sensitivity_metadata")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.preserve_sensitivity_metadata),
        crop_images_irreversibly: args
            .get("crop_images_irreversibly")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.crop_images_irreversibly),
        remove_pivot_caches: args
            .get("remove_pivot_caches")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.remove_pivot_caches),
        remove_embedded_objects: args
            .get("remove_embedded_objects")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.remove_embedded_objects),
        remove_hidden_slides: args
            .get("remove_hidden_slides")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.remove_hidden_slides),
        remove_off_slide_objects: args
            .get("remove_off_slide_objects")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.remove_off_slide_objects),
        remove_thumbnails_and_printer_settings: args
            .get("remove_thumbnails_and_printer_settings")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.remove_thumbnails_and_printer_settings),
        remove_external_links_and_connections: args
            .get("remove_external_links_and_connections")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.remove_external_links_and_connections),
    };

    let bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let (out_bytes, res) = sanitize_ooxml(&bytes, opts).map_err(ToolError::invalid)?;
    write_new_copy(&out_path, &out_bytes)?;

    Ok(json!({
        "written": out_path.display().to_string(),
        "bytes": out_bytes.len(),
        "result": res,
    }))
}

fn write_new_copy(output: &Path, bytes: &[u8]) -> Result<(), ToolError> {
    let io_error = |error| ToolError::new("internal", format!("{}: {error}", output.display()));
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        let parent = output.parent().ok_or_else(|| ToolError::invalid("Invalid output path"))?;
        let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(io_error)?;
        staged.write_all(bytes).map_err(io_error)?;
        staged.persist_noclobber(output)
            .map_err(|error| ToolError::invalid(format!("{}: {}", output.display(), error.error)))?;
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let mut file = fs::File::create_new(output).map_err(io_error)?;
        if let Err(error) = file.write_all(bytes) {
            drop(file);
            let _ = fs::remove_file(output);
            return Err(io_error(error));
        }
    }
    Ok(())
}

fn read_embedded_source(path: &std::path::Path) -> Result<Vec<u8>, ToolError> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(embedded_objects::MAX_DOCUMENT_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|error| ToolError::invalid(format!("{}: {error}", path.display())))?;
    Ok(bytes)
}

fn inspect_embedded_objects(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs, args.str_arg("path")?,
        &["docx", "xlsx", "pptx", "docm", "xlsm", "pptm"], true,
    )?;
    let bytes = read_embedded_source(&path)?;
    let findings = embedded_objects::inspect(&bytes).map_err(ToolError::invalid)?;
    Ok(json!({ "findings": findings }))
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn strip_embedded_objects(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let source = paths::resolve(&service.allow_dirs, args.str_arg("path")?, &["docx"], true)?;
    let output = paths::resolve(&service.allow_dirs, args.str_arg("output_path")?, &["docx"], false)?;
    let bytes = read_embedded_source(&source)?;
    let (copy, removed) = embedded_objects::strip_word(&bytes).map_err(ToolError::invalid)?;
    write_new_copy(&output, &copy)?;
    Ok(json!({ "written": output.display().to_string(), "bytes": copy.len(), "removed": removed }))
}

fn xml_security_audit(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["xml", "xtx", "svg", "zip", "asice", "asics"],
        true,
    )?;
    let bytes = read_embedded_source(&path)?;
    let is_zip = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        || bytes.starts_with(b"PK\x03\x04");
    let triage = if is_zip {
        ibis_formats::static_triage::triage_zip_bytes(&bytes)
    } else {
        ibis_formats::static_triage::triage_xml_bytes(&bytes)
    };
    let mut out = json!({
        "path": path.display().to_string(),
        "format": triage.format,
        "risk_level": triage.risk_level,
        "safe": triage.signals.is_empty(),
        "signals": triage.signals,
    });
    if args.get("include_ivs").and_then(Value::as_bool).unwrap_or(false) && !is_zip {
        let ivs = ibis_formats::xml_signature::analyze_official_xml_ivs(&bytes)
            .map_err(|e| ToolError::invalid(format!("IVS analysis failed: {e}")))?;
        out["ivs"] = serde_json::to_value(ivs)
            .map_err(|e| ToolError::new("internal", e.to_string()))?;
    }
    if args
        .get("include_ltv_request")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        let ltv = ibis_formats::xml_signature::build_official_ltv_upgrade_request(&bytes)
            .map_err(|e| ToolError::invalid(format!("LTV upgrade request failed: {e}")))?;
        out["ltv_request"] = serde_json::to_value(ltv)
            .map_err(|e| ToolError::new("internal", e.to_string()))?;
    }
    Ok(out)
}

fn export_disarmed_xml(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let source = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["xml", "xtx", "svg", "zip"],
        true,
    )?;
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .ok_or_else(|| ToolError::invalid("source file must have an extension"))?;
    let output = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        &[ext.as_str()],
        false,
    )?;
    let strict = match args.opt_str("profile")?.unwrap_or("gov-document") {
        "strict" => true,
        "gov-document" | "gov_document" | "standard" | "default" => false,
        other => {
            return Err(ToolError::invalid(format!(
                "unsupported profile '{other}' (expected gov-document or strict)"
            )));
        }
    };
    let include_sarif = args
        .get("include_sarif")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let bytes = read_embedded_source(&source)?;

    let (out_bytes, report) = if ext == "svg" {
        let disarmed =
            ibis_formats::sanitize::disarm_svg_bytes(&bytes, strict).map_err(ToolError::invalid)?;
        (disarmed.xml.into_bytes(), disarmed.report)
    } else if ext == "zip" || bytes.starts_with(b"PK\x03\x04") {
        let disarmed =
            ibis_formats::sanitize::disarm_zip_bytes(&bytes, strict).map_err(ToolError::invalid)?;
        (disarmed.bytes, disarmed.report)
    } else {
        let disarmed =
            ibis_formats::sanitize::disarm_xml_bytes(&bytes, strict).map_err(ToolError::invalid)?;
        (disarmed.xml.into_bytes(), disarmed.report)
    };
    write_new_copy(&output, &out_bytes)?;
    let mut res = json!({
        "written": output.display().to_string(),
        "bytes": out_bytes.len(),
        "report": report,
    });
    if include_sarif {
        let sarif_val: Value = serde_json::from_str(&report.to_sarif_json())
            .map_err(|e| ToolError::new("internal", e.to_string()))?;
        res["sarif"] = sarif_val;
    }
    Ok(res)
}

fn verify_official_signature_tool(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["xml", "xtx", "zip", "asice", "asics"],
        true,
    )?;
    let bytes = read_embedded_source(&path)?;
    let mut policy = ibis_formats::xml_signature::OfflineTrustPolicy::default();
    policy.use_jp_public_anchors = args
        .get("use_jp_public_anchors")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let now_secs = crate::clock::unix_seconds().max(1) as u64;

    if let Some(arr) = args.get("trust_anchor_paths").and_then(Value::as_array) {
        for item in arr {
            let p = item
                .as_str()
                .ok_or_else(|| ToolError::invalid("trust_anchor_paths entries must be strings"))?;
            let real = paths::resolve(
                &service.allow_dirs,
                p,
                &["cer", "crt", "der", "pem", "crl", "ocsp", "ors"],
                true,
            )?;
            let data = fs::read(&real)
                .map_err(|e| ToolError::invalid(format!("{}: {e}", real.display())))?;
            let name = real
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("trust.der");
            policy.add_file(name, &data).map_err(ToolError::invalid)?;
        }
    }

    let lotl_anchors = policy.effective_trust_anchors();
    if let Some(lotl_raw) = args.opt_str("lotl_path")? {
        let lotl_real = paths::resolve(&service.allow_dirs, lotl_raw, &["xml"], true)?;
        let lotl_bytes = fs::read(&lotl_real)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", lotl_real.display())))?;
        if let Some(tsl_arr) = args.get("tsl_paths").and_then(Value::as_array) {
            for item in tsl_arr {
                let p = item
                    .as_str()
                    .ok_or_else(|| ToolError::invalid("tsl_paths entries must be strings"))?;
                let tsl_real = paths::resolve(&service.allow_dirs, p, &["xml"], true)?;
                let tsl_bytes = fs::read(&tsl_real)
                    .map_err(|e| ToolError::invalid(format!("{}: {e}", tsl_real.display())))?;
                policy
                    .add_verified_lotl_and_tsl(&lotl_bytes, &tsl_bytes, &lotl_anchors, None, now_secs)
                    .map_err(ToolError::invalid)?;
            }
        } else {
            policy
                .add_verified_tsl_xml(&lotl_bytes, &lotl_anchors, now_secs)
                .map_err(ToolError::invalid)?;
        }
    } else if let Some(tsl_arr) = args.get("tsl_paths").and_then(Value::as_array) {
        for item in tsl_arr {
            let p = item
                .as_str()
                .ok_or_else(|| ToolError::invalid("tsl_paths entries must be strings"))?;
            let tsl_real = paths::resolve(&service.allow_dirs, p, &["xml"], true)?;
            let tsl_bytes = fs::read(&tsl_real)
                .map_err(|e| ToolError::invalid(format!("{}: {e}", tsl_real.display())))?;
            policy
                .add_verified_tsl_xml(&tsl_bytes, &lotl_anchors, now_secs)
                .map_err(ToolError::invalid)?;
        }
    }

    if let Some(lote_arr) = args.get("lote_paths").and_then(Value::as_array) {
        for item in lote_arr {
            let p = item
                .as_str()
                .ok_or_else(|| ToolError::invalid("lote_paths entries must be strings"))?;
            let lote_real = paths::resolve(&service.allow_dirs, p, &["json", "lote"], true)?;
            let lote_bytes = fs::read(&lote_real)
                .map_err(|e| ToolError::invalid(format!("{}: {e}", lote_real.display())))?;
            policy
                .add_lote_json(
                    &lote_bytes,
                    now_secs,
                    Some(lote_real.display().to_string()),
                )
                .map_err(ToolError::invalid)?;
        }
    }

    let report = ibis_formats::xml_signature::verify_official_document_signatures(
        &bytes, &policy, now_secs,
    )
    .map_err(ToolError::invalid)?;
    let kind = match &report {
        ibis_formats::xml_signature::OfficialSignatureReport::StandaloneXml { .. } => {
            "standalone_xml"
        }
        ibis_formats::xml_signature::OfficialSignatureReport::EgovZip(_) => "egov_zip",
        ibis_formats::xml_signature::OfficialSignatureReport::AsicZip(_) => "asic_zip",
    };
    let summary_text =
        ibis_formats::xml_signature::format_official_signature_report_text(&report, &policy);
    let mut out = json!({
        "path": path.display().to_string(),
        "kind": kind,
        "signature_count": report.signature_count(),
        "timestamp_count": report.timestamp_count(),
        "all_integrity_match": report.all_integrity_match(),
        "any_mismatch": report.any_mismatch(),
        "trust_policy": policy.describe_ja(),
        "summary": summary_text,
    });
    if args
        .get("include_etsi_report_xml")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        let doc_name = path.file_name().and_then(|n| n.to_str());
        let xml = ibis_formats::xml_signature::render_official_etsi_validation_report_xml(
            &bytes, &policy, now_secs, doc_name,
        )
        .map_err(ToolError::invalid)?;
        out["etsi_validation_report_xml"] = Value::String(xml);
    }
    Ok(out)
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "doc_inspect_embedded_objects",
            description: "Look for selected executable and OLE fingerprints in the expanded parts of an OOXML document.",
            access: Access::Read,
            returns_content: true,
            schema: &|| object(&[("path", string("Readable Office OOXML document path."))], &["path"]),
            run: inspect_embedded_objects,
        },
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        Tool {
            name: "doc_strip_embedded_objects",
            description: "Create a new DOCX copy omitting embedded objects matched by the fingerprint policy. The destination must not exist.",
            access: Access::File,
            returns_content: false,
            schema: &|| object(&[
                ("path", string("Source DOCX file.")),
                ("output_path", string("New DOCX destination.")),
            ], &["path", "output_path"]),
            run: strip_embedded_objects,
        },
        Tool {
            name: "doc_inspect_risks",
            description: "Inspect an OOXML file (.xlsx, .docx, .pptx) before external publication for author/company metadata, hidden sheets/rows/columns/slides, off-slide objects, cropped image outer pixels, pivot caches, embedded OLE parts, thumbnails, printer settings, external links/connections, comments, tracked changes, speaker notes, and masked PII candidates.",
            access: Access::Read,
            returns_content: true,
            schema: &|| object(&[("path", string("Readable .xlsx, .docx, or .pptx file path."))], &["path"]),
            run: inspect_risks,
        },
        Tool {
            name: "doc_sanitize",
            description: "Sanitize an OOXML file (.xlsx, .docx, .pptx) before external publication by stripping metadata, comments, hidden sheets/rows/columns/slides, off-slide shapes, cropped image outer pixels, pivot caches, embedded objects, thumbnails, printer settings, external links, tracked changes, and/or speaker notes.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source .xlsx, .docx, or .pptx file path.")),
                        ("output_path", string("New destination file path (same extension). The file must not exist.")),
                        ("strip_metadata", boolean("Clear creator, lastModifiedBy, company, manager, and custom props (default true).")),
                        ("remove_comments", boolean("Remove comments and threaded comments (default true).")),
                        ("remove_hidden_sheets", boolean("Remove hidden and veryHidden worksheets in XLSX (default true). Reject affected sheets that still contain linked parts.")),
                        ("remove_hidden_rows_cols", boolean("Remove hidden rows and columns in XLSX (default false). Reject affected sheets that still contain linked parts.")),
                        ("accept_tracked_changes", boolean("Accept insertions and remove deletions in DOCX (default true).")),
                        ("remove_speaker_notes", boolean("Remove speaker notes in PPTX (default false).")),
                        ("strip_image_provenance", boolean("Losslessly strip C2PA/EXIF/XMP provenance metadata from embedded JPEG/PNG images (default false, preserving Content Credentials).")),
                        ("preserve_sensitivity_metadata", boolean("Preserve sensitivity / distribution / handling custom properties (MSIP_Label_*, Sensitivity, Sorane_Distribution*, etc.) when strip_metadata is true (default true).")),
                        ("crop_images_irreversibly", boolean("Irreversibly re-crop images along <a:srcRect> boundaries so pixels outside visible crop bounds cannot be recovered (default false).")),
                        ("remove_pivot_caches", boolean("Remove Excel pivot caches and pivot tables (default false).")),
                        ("remove_embedded_objects", boolean("Remove embedded OLE/package objects (*/embeddings/*) (default false).")),
                        ("remove_hidden_slides", boolean("Remove hidden PowerPoint slides (show=\"0\") and their exclusive notes (default false).")),
                        ("remove_off_slide_objects", boolean("Remove shapes positioned completely outside the PowerPoint slide canvas (default false).")),
                        ("remove_thumbnails_and_printer_settings", boolean("Remove document thumbnails and printer settings parts (default true).")),
                        ("remove_external_links_and_connections", boolean("Remove Excel external workbook links, DB connections, query tables, hidden defined names, and Word attached templates (default false).")),
                    ],
                    &["path", "output_path"],
                )
            },
            run: sanitize,
        },
        Tool {
            name: "app_get_xml_security_audit",
            description: "Run static XXE, XInclude, XSLT, encoding, ZIP-bomb, and XSW security auditing on XML, XTX, SVG, or ZIP/ASiC files via sorane-xml 1.3, with optional IVS analysis and LTV upgrade request output.",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable .xml, .xtx, .svg, .zip, .asice, or .asics file path.")),
                        ("include_ivs", boolean("Include Ideographic Variation Sequence (IVS) analysis for XML/SVG inputs (default: false).")),
                        ("include_ltv_request", boolean("Include offline LTV upgrade request manifest for XML, ZIP/ASiC, or signed PDF inputs (default: false).")),
                    ],
                    &["path"],
                )
            },
            run: xml_security_audit,
        },
        Tool {
            name: "app_export_disarmed_xml",
            description: "Disarm and reconstruct untrusted XML, XTX, SVG, or ZIP files via sorane-xml 1.1 pure-Rust CDR, writing a new file with SHA-256 manifest and optional SARIF 2.1.0 report.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable source .xml, .xtx, .svg, or .zip file path.")),
                        ("output_path", string("New destination file path (matching extension). Must not exist.")),
                        ("profile", json!({"enum": ["gov-document", "strict"], "description": "CDR policy profile (default: gov-document)."})),
                        ("include_sarif", boolean("Include SARIF 2.1.0 audit output in response JSON (default: false).")),
                    ],
                    &["path", "output_path"],
                )
            },
            run: export_disarmed_xml,
        },
        Tool {
            name: "app_get_official_signature_verification",
            description: "Verify XMLDSig/XAdES, e-Gov ZIP, or ETSI ASiC-E/S (.asice/.asics) signatures offline via sorane-xml 1.3 and sorane-trust 0.2.1, supporting GPKI/LGPKI anchors, custom certs/CRL/OCSP, verified TSL/LOTL, JSON LoTE, and optional ETSI TS 119 102-2 <ValidationReport> XML output.",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable .xml, .xtx, .zip, .asice, or .asics file path.")),
                        ("use_jp_public_anchors", boolean("Include bundled Japanese public-document CA roots (GPKI/LGPKI, default: true).")),
                        ("trust_anchor_paths", json!({"type": "array", "items": {"type": "string"}, "description": "Optional local CA certificate, CRL, or OCSP response paths."})),
                        ("lotl_path", string("Optional ETSI LOTL XML path for 2-stage LOTL->TSL verification.")),
                        ("tsl_paths", json!({"type": "array", "items": {"type": "string"}, "description": "Optional ETSI Trusted List XML paths."})),
                        ("lote_paths", json!({"type": "array", "items": {"type": "string"}, "description": "Optional ETSI TS 119 602 JSON LoTE paths."})),
                        ("include_etsi_report_xml", boolean("Include normative ETSI TS 119 102-2 <ValidationReport> XML in output (default: false).")),
                    ],
                    &["path"],
                )
            },
            run: verify_official_signature_tool,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    fn workbook_with_hidden_data() -> Vec<u8> {
        let mut w = Writer::new();
        w.add("[Content_Types].xml", EntryMeta::new(), br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/worksheets/private.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#).unwrap();
        w.add("docProps/core.xml", EntryMeta::new(), br#"<?xml version="1.0"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>Clerk</dc:creator></cp:coreProperties>"#).unwrap();
        w.add("xl/workbook.xml", EntryMeta::new(), br#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:o="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="A" sheetId="1" o:id="rId1"/><sheet name="B" sheetId="2" state="hidden" o:id="rId2"/></sheets></workbook>"#).unwrap();
        w.add("xl/_rels/workbook.xml.rels", EntryMeta::new(), br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/public.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/private.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="strings.xml"/></Relationships>"#).unwrap();
        w.add("xl/worksheets/public.xml", EntryMeta::new(), br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cols><col min="2" max="3" hidden="true"/></cols><sheetData><row r="1"><c r="A1" t="s"><v>2</v></c><c r="B1" t="inlineStr"><is><t>private column</t></is></c><c r="C1" t="s"><v>1</v></c><c r="D1"><v>42</v></c></row><row r="2" hidden="1"><c r="A2" t="inlineStr"><is><t>private row</t></is></c></row></sheetData></worksheet>"#).unwrap();
        w.add("xl/worksheets/private.xml", EntryMeta::new(), br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c></row></sheetData></worksheet>"#).unwrap();
        w.add("xl/strings.xml", EntryMeta::new(), br#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="3" uniqueCount="3"><si><t>private sheet</t></si><si><t>private shared cell</t></si><si><r><t>public string</t></r></si></sst>"#).unwrap();
        w.finish().unwrap()
    }

    #[test]
    fn tools_sanitize_removes_hidden_payloads() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("in.xlsx");
        let dst = dir.path().join("out.xlsx");
        let original = workbook_with_hidden_data();
        fs::write(&src, &original).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let r1 = inspect_risks(&mut svc, &json!({"path": src.to_str().unwrap()})).unwrap();
        assert_eq!(r1["hidden_sheets"], json!(["B"]));
        assert_eq!(r1["metadata"]["creator"], "Clerk");

        let s1 = svc.call("doc_sanitize", &json!({
            "path": src, "output_path": dst, "remove_hidden_rows_cols": true
        })).unwrap();
        assert_eq!(s1["result"]["removed_hidden_sheets"], 1);
        assert_eq!(s1["result"]["removed_hidden_cols"], 1);
        assert_eq!(s1["result"]["removed_hidden_rows"], 1);

        let copy = fs::read(&dst).unwrap();
        let package = ibis_ooxml::package::Package::open(copy.as_slice()).unwrap();
        assert!(!package.contains("xl/worksheets/private.xml"));
        let content_types = String::from_utf8(package.read("[Content_Types].xml").unwrap()).unwrap();
        assert!(!content_types.contains("/xl/worksheets/private.xml"));
        let links = package.relationships("xl/workbook.xml").unwrap();
        assert!(!links.iter().any(|link| link.id == "rId2"));
        let sheet = package.xml("xl/worksheets/public.xml").unwrap();
        let worksheet = sheet.root_element().unwrap();
        assert!(sheet.child(worksheet, "cols").is_none());
        let data = sheet.child(worksheet, "sheetData").unwrap();
        let rows: Vec<_> = sheet.children_named(data, "row").collect();
        assert_eq!(rows.len(), 1);
        let cells: Vec<_> = sheet.children_named(rows[0], "c").map(|cell| {
            (sheet.attr(cell, "r").unwrap(), sheet.text(sheet.child(cell, "v").unwrap()))
        }).collect();
        assert_eq!(cells, [("A1", "0".into()), ("D1", "42".into())]);

        let strings = package.xml("xl/strings.xml").unwrap();
        let table = strings.root_element().unwrap();
        let entries: Vec<_> = strings.children_named(table, "si").collect();
        assert_eq!(entries.len(), 1);
        assert!(strings.child(entries[0], "r").is_some());
        assert_eq!(strings.text(entries[0]), "public string");
        for name in package.names() {
            let part = package.read(name).unwrap();
            assert!(!String::from_utf8_lossy(&part).contains("private "), "{name}");
        }

        let r2 = svc.call("doc_inspect_risks", &json!({"path": dst})).unwrap();
        assert_eq!(r2["hidden_sheets"], json!([]));
        assert!(r2["metadata"]["creator"].is_null());

        assert_eq!(fs::read(&src).unwrap(), original);
    }

    #[test]
    fn tools_sanitize_preserves_existing_files_and_rejects_linked_hidden_sheets() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source.xlsx");
        let existing = dir.path().join("existing.xlsx");
        let original = workbook_with_hidden_data();
        fs::write(&src, &original).unwrap();
        fs::write(&existing, b"existing content").unwrap();
        let mut service = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        for destination in [&src, &existing] {
            assert!(service.call("doc_sanitize", &json!({
                "path": src, "output_path": destination
            })).is_err());
        }
        assert_eq!(fs::read(&src).unwrap(), original);
        assert_eq!(fs::read(&existing).unwrap(), b"existing content");

        let mut package = ibis_ooxml::package::Package::open(original.as_slice()).unwrap();
        package.add_relationship(
            "xl/worksheets/private.xml",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing",
            "../drawings/drawing.xml",
            false,
        ).unwrap();
        fs::write(&src, package.save(Default::default()).unwrap()).unwrap();
        let rejected = dir.path().join("rejected.xlsx");
        let error = service.call("doc_sanitize", &json!({
            "path": src, "output_path": rejected
        })).unwrap_err();
        assert!(error.message.contains("with linked parts"));
        assert!(!rejected.exists());
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    #[test]
    fn embedded_object_copy_never_overwrites_existing_output() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.docx");
        let output = dir.path().join("output.docx");
        let mut zip = Writer::new();
        zip.add("[Content_Types].xml", EntryMeta::new(), b"<Types/>").unwrap();
        zip.add("word/document.xml", EntryMeta::new(), b"<document/>").unwrap();
        let original = zip.finish().unwrap();
        fs::write(&source, &original).unwrap();
        fs::write(&output, b"existing destination").unwrap();
        let mut service = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let args = json!({ "path": source, "output_path": output });
        assert!(strip_embedded_objects(&mut service, &args).is_err());
        assert_eq!(fs::read(&output).unwrap(), b"existing destination");
        assert_eq!(fs::read(&source).unwrap(), original);
    }

    #[test]
    fn tools_sanitize_handles_pptx_hardening_options() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("deck.pptx");
        let dst = dir.path().join("deck-sanitized.pptx");
        let mut w = Writer::new();
        w.add("[Content_Types].xml", EntryMeta::new(), br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="jpeg" ContentType="image/jpeg"/></Types>"#).unwrap();
        w.add("_rels/.rels", EntryMeta::new(), br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail" Target="docProps/thumbnail.jpeg"/></Relationships>"#).unwrap();
        w.add("docProps/thumbnail.jpeg", EntryMeta::new(), b"thumb").unwrap();
        w.add("ppt/presentation.xml", EntryMeta::new(), br#"<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/><p:sldId id="257" r:id="rId2"/></p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/></p:presentation>"#).unwrap();
        w.add("ppt/_rels/presentation.xml.rels", EntryMeta::new(), br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide2.xml"/></Relationships>"#).unwrap();
        w.add("ppt/slides/slide1.xml", EntryMeta::new(), br#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:spPr><a:xfrm><a:off x="-2000000" y="0"/><a:ext cx="500000" cy="500000"/></a:xfrm></p:spPr></p:sp></p:spTree></p:cSld></p:sld>"#).unwrap();
        w.add("ppt/slides/slide2.xml", EntryMeta::new(), br#"<p:sld show="0" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree/></p:cSld></p:sld>"#).unwrap();
        fs::write(&src, w.finish().unwrap()).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let r1 = svc.call("doc_inspect_risks", &json!({"path": src})).unwrap();
        assert_eq!(r1["hidden_slides"], json!([2]));
        assert_eq!(r1["off_slide_objects_count"], 1);
        assert_eq!(r1["has_thumbnail"], true);

        let s1 = svc.call("doc_sanitize", &json!({
            "path": src,
            "output_path": dst,
            "remove_hidden_slides": true,
            "remove_off_slide_objects": true,
            "remove_thumbnails_and_printer_settings": true,
        })).unwrap();
        assert_eq!(s1["result"]["removed_hidden_slides"], 1);
        assert_eq!(s1["result"]["removed_off_slide_objects"], 1);
        assert_eq!(s1["result"]["removed_thumbnails_and_printer_settings"], 1);

        let r2 = svc.call("doc_inspect_risks", &json!({"path": dst})).unwrap();
        assert!(r2.get("hidden_slides").is_none());
        assert_eq!(r2["off_slide_objects_count"], 0);
        assert_eq!(r2["has_thumbnail"], false);
    }

    #[test]
    fn xml_security_audit_and_cdr_disarm_mcp_tools_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let xxe_path = dir.path().join("xxe.xml");
        let ivs_path = dir.path().join("ivs.xml");
        let svg_src = dir.path().join("unsafe.svg");
        let svg_dst = dir.path().join("safe.svg");

        fs::write(
            &xxe_path,
            br#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE foo [ <!ENTITY xxe SYSTEM "file:///etc/passwd"> ]>
<Notice>&xxe;</Notice>"#,
        )
        .unwrap();
        fs::write(
            &ivs_path,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Notice><City>葛\u{E0100}飾区</City></Notice>"
                .as_bytes(),
        )
        .unwrap();
        fs::write(
            &svg_src,
            br#"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="80" height="80">
  <script>alert(1)</script>
  <rect x="0" y="0" width="40" height="40" onclick="evil()"/>
</svg>"#,
        )
        .unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        let xxe_res = svc
            .call("app_get_xml_security_audit", &json!({ "path": xxe_path }))
            .expect("audit xxe");
        assert_eq!(xxe_res["risk_level"], "High");
        assert_eq!(xxe_res["safe"], false);

        let ivs_res = svc
            .call(
                "app_get_xml_security_audit",
                &json!({
                    "path": ivs_path,
                    "include_ivs": true,
                    "include_ltv_request": true,
                }),
            )
            .expect("audit clean xml with ivs and ltv");
        assert_eq!(ivs_res["risk_level"], "Clean");
        assert_eq!(ivs_res["safe"], true);
        assert!(ivs_res["ivs"]["total_occurrences"].as_u64().unwrap() >= 1);
        assert_eq!(
            ivs_res["ltv_request"]["document_sha256"]
                .as_str()
                .unwrap()
                .len(),
            64
        );

        let cdr_res = svc
            .call(
                "app_export_disarmed_xml",
                &json!({
                    "path": svg_src,
                    "output_path": svg_dst,
                    "profile": "strict",
                    "include_sarif": true,
                }),
            )
            .expect("disarm svg");
        assert_eq!(cdr_res["report"]["output_safe"], true);
        assert_eq!(cdr_res["sarif"]["version"], "2.1.0");
        let disarmed_text = fs::read_to_string(&svg_dst).unwrap();
        assert!(!disarmed_text.contains("<script"));
        assert!(!disarmed_text.contains("onclick"));
        assert!(disarmed_text.contains("<rect"));

        // Verify app_get_official_signature_verification with ETSI TS 119 102-2 XML report
        let signed_path = dir.path().join("signed-stub.xml");
        fs::write(
            &signed_path,
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Root xmlns:ds="http://www.w3.org/2000/09/xmldsig#">
  <Body>hello</Body>
  <ds:Signature Id="SigMcp">
    <ds:SignedInfo>
      <ds:CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/>
      <ds:SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"/>
      <ds:Reference URI=""><ds:DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><ds:DigestValue>AAAA</ds:DigestValue></ds:Reference>
    </ds:SignedInfo>
    <ds:SignatureValue>BBBB</ds:SignatureValue>
  </ds:Signature>
</Root>"#,
        )
        .unwrap();
        let verify_res = svc
            .call(
                "app_get_official_signature_verification",
                &json!({
                    "path": signed_path,
                    "include_etsi_report_xml": true,
                }),
            )
            .expect("verify official signature");
        assert_eq!(verify_res["kind"], "standalone_xml");
        assert_eq!(verify_res["signature_count"], 1);
        assert!(
            verify_res["etsi_validation_report_xml"]
                .as_str()
                .unwrap()
                .contains("ValidationReport")
        );
    }
}

