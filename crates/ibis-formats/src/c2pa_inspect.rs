// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Offline C2PA Content Credentials inspection for standalone images and embedded
//! media inside OOXML (`.docx`, `.xlsx`, `.pptx`) and PDF documents, plus lossless
//! JPEG/PNG provenance-segment stripping for controlled pre-distribution sanitization.

use std::collections::HashSet;

use ibis_ooxml::package::Package;
use ibis_pdf::{CosObj, ObjectId, PdfContainer};
use serde::{Deserialize, Serialize};

#[cfg(all(not(target_family = "wasm"), feature = "c2pa-provenance"))]
const MAX_ITEMS: usize = 8;
const MAX_DOCUMENT_IMAGES: usize = 128;
const MAX_SINGLE_IMAGE_BYTES: usize = 32 * 1024 * 1024;

#[cfg(all(not(target_family = "wasm"), feature = "c2pa-provenance"))]
const MANIFEST_TRUST: &str = include_str!("../../ibis-office-shell/data/c2pa/C2PA-TRUST-LIST.pem");
#[cfg(all(not(target_family = "wasm"), feature = "c2pa-provenance"))]
const TSA_TRUST: &str = include_str!("../../ibis-office-shell/data/c2pa/C2PA-TSA-TRUST-LIST.pem");

/// Offline C2PA validation status for an inspected asset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmbeddedC2paStatus {
    Trusted,
    ValidUntrusted,
    HashMismatch,
    Invalid,
    RemoteOnly,
    Malformed,
    Absent,
    Unsupported,
}

impl EmbeddedC2paStatus {
    pub fn has_manifest(self) -> bool {
        !matches!(self, Self::Absent | Self::Unsupported)
    }
}

/// C2PA provenance summary for one standalone or embedded image/asset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddedImageProvenance {
    pub location: String,
    pub mime_type: String,
    pub bytes: usize,
    pub status: EmbeddedC2paStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ingredients: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub digital_source_types: Vec<String>,
    pub ai_generated_hint: bool,
}

/// Aggregate C2PA provenance inspection report for a document or standalone image.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentProvenanceReport {
    pub format: String,
    pub total_images: usize,
    pub c2pa_images: usize,
    pub trusted_count: usize,
    pub untrusted_count: usize,
    pub invalid_count: usize,
    pub ai_generated_count: usize,
    pub offline_only: bool,
    pub items: Vec<EmbeddedImageProvenance>,
}

#[cfg(all(not(target_family = "wasm"), feature = "c2pa-provenance"))]
fn clean_caption(value: &str) -> String {
    let mut chars = value.chars().filter(|ch| {
        !ch.is_control() && !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    });
    let mut out: String = chars.by_ref().take(64).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

#[cfg(all(not(target_family = "wasm"), feature = "c2pa-provenance"))]
fn is_ai_digital_source_type(uri: &str) -> bool {
    let lower = uri.to_ascii_lowercase().replace('_', "");
    lower.contains("algorithmicmedia")
        || lower.contains("trainedalgorithmicmedia")
        || lower.contains("compositesynthetic")
        || lower.contains("algorithmicenhanced")
}

/// Guess an image MIME type from magic bytes first, falling back to extension.
pub fn detect_image_mime(bytes: &[u8], name_hint: Option<&str>) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return Some("image/tiff");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"%PDF-") {
        return Some("application/pdf");
    }
    let ext = name_hint
        .and_then(|n| n.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()))?;
    match ext.as_str() {
        "jpg" | "jpeg" => Some("image/jpeg"),
        "png" => Some("image/png"),
        "tif" | "tiff" => Some("image/tiff"),
        "webp" => Some("image/webp"),
        "pdf" => Some("application/pdf"),
        _ => None,
    }
}

#[cfg(all(not(target_family = "wasm"), feature = "c2pa-provenance"))]
fn offline_settings(custom_trust_anchors_pem: Option<&str>) -> c2pa::Settings {
    use c2pa::settings::{TrustAnchor, TrustListKind};

    let mut settings = c2pa::Settings::new();
    settings.verify.verify_after_reading = true;
    settings.verify.ocsp_fetch = false;
    settings.verify.remote_manifest_fetch = false;
    settings.core.allowed_network_hosts = Some(Vec::new());
    settings.trust.anchors = Some(if let Some(pem) = custom_trust_anchors_pem {
        vec![TrustAnchor {
            trust_anchors: pem.into(),
            trust_uri: Some("urn:sorane-docs:custom-trust-anchor".into()),
            ..TrustAnchor::default()
        }]
    } else {
        vec![
            TrustAnchor {
                trust_anchors: MANIFEST_TRUST.into(),
                trust_uri: Some("https://c2pa.org/trustlist".into()),
                ..TrustAnchor::default()
            },
            TrustAnchor {
                trust_anchors: TSA_TRUST.into(),
                trust_uri: Some(
                    "https://github.com/c2pa-org/conformance-public/blob/92de7d8c2510160fa816d2ae90957e52a9ea62d4/trust-list/C2PA-TSA-TRUST-LIST.pem"
                        .into(),
                ),
                trust_kind: TrustListKind::TSA,
                ..TrustAnchor::default()
            },
        ]
    });
    settings
}

#[cfg(all(not(target_family = "wasm"), feature = "c2pa-provenance"))]
fn inspect_asset_with_settings(
    location: &str,
    mime_type: &str,
    bytes: &[u8],
    settings: c2pa::Settings,
) -> EmbeddedImageProvenance {
    use c2pa::{Context as C2paContext, Error, Reader, ValidationState};
    use std::io::Cursor;

    let base = |status: EmbeddedC2paStatus| EmbeddedImageProvenance {
        location: location.to_string(),
        mime_type: mime_type.to_string(),
        bytes: bytes.len(),
        status,
        signer: None,
        issuer: None,
        actions: Vec::new(),
        ingredients: Vec::new(),
        digital_source_types: Vec::new(),
        ai_generated_hint: false,
    };

    if bytes.is_empty() || bytes.len() > MAX_SINGLE_IMAGE_BYTES {
        return base(EmbeddedC2paStatus::Unsupported);
    }

    let reader = match C2paContext::new()
        .with_settings(settings)
        .and_then(|ctx| Reader::from_context(ctx).with_stream(mime_type, Cursor::new(bytes)))
    {
        Ok(r) => r,
        Err(Error::JumbfNotFound) => return base(EmbeddedC2paStatus::Absent),
        Err(Error::RemoteManifestUrl(_) | Error::RemoteManifestFetch(_)) => {
            return base(EmbeddedC2paStatus::RemoteOnly);
        }
        Err(Error::UnsupportedType) => return base(EmbeddedC2paStatus::Unsupported),
        Err(_) => return base(EmbeddedC2paStatus::Malformed),
    };

    let status = match reader.validation_state() {
        ValidationState::Trusted => EmbeddedC2paStatus::Trusted,
        ValidationState::Valid => EmbeddedC2paStatus::ValidUntrusted,
        ValidationState::Invalid => {
            let hash_mismatch = reader
                .validation_results()
                .and_then(|results| results.active_manifest())
                .is_some_and(|active| {
                    active.failure().iter().any(|s| {
                        matches!(
                            s.code(),
                            "assertion.dataHash.mismatch" | "assertion.boxesHash.mismatch"
                        )
                    })
                });
            return base(if hash_mismatch {
                EmbeddedC2paStatus::HashMismatch
            } else {
                EmbeddedC2paStatus::Invalid
            });
        }
    };

    let Some(manifest) = reader.active_manifest() else {
        return base(EmbeddedC2paStatus::Malformed);
    };
    let signature = manifest.signature_info();
    let mut actions = Vec::new();
    let mut digital_source_types = Vec::new();
    let mut ai_generated_hint = false;
    for assertion in manifest
        .assertions()
        .iter()
        .filter(|item| matches!(item.label(), "c2pa.actions" | "c2pa.actions.v2"))
    {
        if let Ok(record) = assertion.to_assertion::<c2pa::assertions::Actions>() {
            for action in record.actions() {
                if actions.len() < MAX_ITEMS {
                    actions.push(clean_caption(action.action()));
                }
                if let Some(dst) = action.source_type() {
                    let dst_str = serde_json::to_value(dst)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_string))
                        .unwrap_or_else(|| format!("{dst:?}"));
                    if is_ai_digital_source_type(&dst_str) {
                        ai_generated_hint = true;
                    }
                    if digital_source_types.len() < MAX_ITEMS {
                        let cleaned: String = dst_str
                            .chars()
                            .filter(|ch| {
                                !ch.is_control()
                                    && !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                            })
                            .take(128)
                            .collect();
                        if !digital_source_types.contains(&cleaned) {
                            digital_source_types.push(cleaned);
                        }
                    }
                }
            }
        }
    }

    let ingredients = manifest
        .ingredients()
        .iter()
        .take(MAX_ITEMS)
        .map(|ing| {
            ing.title()
                .map(clean_caption)
                .unwrap_or_else(|| "untitled".to_string())
        })
        .collect();

    EmbeddedImageProvenance {
        location: location.to_string(),
        mime_type: mime_type.to_string(),
        bytes: bytes.len(),
        status,
        signer: signature
            .and_then(|info| info.common_name.as_deref())
            .map(clean_caption),
        issuer: signature
            .and_then(|info| info.issuer.as_deref())
            .map(clean_caption),
        actions,
        ingredients,
        digital_source_types,
        ai_generated_hint,
    }
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn scan_jpeg_c2pa_marker(bytes: &[u8]) -> Option<EmbeddedC2paStatus> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut pos = 2usize;
    let mut has_jumbf = false;
    let mut has_remote_xmp = false;

    while pos < bytes.len() {
        if bytes[pos] != 0xFF {
            return None;
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let marker = bytes[pos];
        pos += 1;
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        if matches!(marker, 0x01 | 0xD0..=0xD7) {
            continue;
        }
        if pos + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return None;
        }
        let payload = &bytes[pos + 2..pos + seg_len];
        if marker == 0xEB
            && (payload.starts_with(b"JP")
                || contains_subslice(payload, b"jumb")
                || contains_subslice(payload, b"c2pa"))
        {
            has_jumbf = true;
        } else if marker == 0xE1
            && (payload.starts_with(b"http://ns.adobe.com/xap/1.0/\0")
                || payload.starts_with(b"http://ns.adobe.com/xmp/extension/\0"))
            && contains_subslice(payload, b"dcterms:provenance")
        {
            has_remote_xmp = true;
        }
        pos += seg_len;
    }

    Some(if has_jumbf {
        EmbeddedC2paStatus::ValidUntrusted
    } else if has_remote_xmp {
        EmbeddedC2paStatus::RemoteOnly
    } else {
        EmbeddedC2paStatus::Absent
    })
}

fn scan_png_c2pa_marker(bytes: &[u8]) -> Option<EmbeddedC2paStatus> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 8 || &bytes[0..8] != PNG_SIG {
        return None;
    }
    let mut pos = 8usize;
    let mut has_jumbf = false;
    let mut has_remote_xmp = false;

    while pos + 12 <= bytes.len() {
        let len =
            u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
                as usize;
        let chunk_type = &bytes[pos + 4..pos + 8];
        let total = 12usize.checked_add(len)?;
        if pos + total > bytes.len() {
            return None;
        }
        let data = &bytes[pos + 8..pos + 8 + len];
        if chunk_type == b"caBX" {
            has_jumbf = true;
        } else if matches!(chunk_type, b"iTXt" | b"tEXt")
            && contains_subslice(data, b"dcterms:provenance")
        {
            has_remote_xmp = true;
        }
        pos += total;
        if chunk_type == b"IEND" {
            break;
        }
    }

    Some(if has_jumbf {
        EmbeddedC2paStatus::ValidUntrusted
    } else if has_remote_xmp {
        EmbeddedC2paStatus::RemoteOnly
    } else {
        EmbeddedC2paStatus::Absent
    })
}

fn scan_webp_c2pa_marker(bytes: &[u8]) -> Option<EmbeddedC2paStatus> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    let mut pos = 12usize;
    let mut has_jumbf = false;
    let mut has_remote_xmp = false;

    while pos + 8 <= bytes.len() {
        let fourcc = &bytes[pos..pos + 4];
        let len = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let data_end = pos.checked_add(8)?.checked_add(len)?;
        if data_end > bytes.len() {
            return None;
        }
        let data = &bytes[pos + 8..data_end];
        if matches!(fourcc, b"C2PA" | b"JUMB" | b"jumb") {
            has_jumbf = true;
        } else if fourcc == b"XMP " && contains_subslice(data, b"dcterms:provenance") {
            has_remote_xmp = true;
        }
        let padded = len.checked_add(len & 1)?;
        pos = pos.checked_add(8)?.checked_add(padded)?;
    }

    Some(if has_jumbf {
        EmbeddedC2paStatus::ValidUntrusted
    } else if has_remote_xmp {
        EmbeddedC2paStatus::RemoteOnly
    } else {
        EmbeddedC2paStatus::Absent
    })
}

/// Fast zero-dependency container scan for embedded C2PA JUMBF boxes or remote XMP
/// `dcterms:provenance` pointers in JPEG, PNG, and WebP assets.
///
/// Returns:
/// - `Some(EmbeddedC2paStatus::ValidUntrusted)` when an embedded JUMBF/C2PA box is present
///   (caller should invoke cryptographic verification for full trust/signature status),
/// - `Some(EmbeddedC2paStatus::RemoteOnly)` when only an XMP remote provenance URL is present,
/// - `Some(EmbeddedC2paStatus::Absent)` when a well-formed JPEG/PNG/WebP container carries no C2PA,
/// - `None` for formats whose container layout is not scanned inline (such as TIFF or PDF) or
///   malformed streams that must be delegated to the full C2PA SDK.
pub fn has_c2pa_container_marker(
    mime_type: &str,
    bytes: &[u8],
) -> Option<EmbeddedC2paStatus> {
    if bytes.is_empty() || bytes.len() > MAX_SINGLE_IMAGE_BYTES {
        return None;
    }
    match mime_type {
        "image/jpeg" => scan_jpeg_c2pa_marker(bytes),
        "image/png" => scan_png_c2pa_marker(bytes),
        "image/webp" => scan_webp_c2pa_marker(bytes),
        _ => None,
    }
}

#[cfg(any(target_family = "wasm", not(feature = "c2pa-provenance")))]
fn inspect_asset_wasm(
    location: &str,
    mime_type: &str,
    bytes: &[u8],
) -> EmbeddedImageProvenance {
    let status =
        has_c2pa_container_marker(mime_type, bytes).unwrap_or(EmbeddedC2paStatus::Unsupported);
    EmbeddedImageProvenance {
        location: location.to_string(),
        mime_type: mime_type.to_string(),
        bytes: bytes.len(),
        status,
        signer: None,
        issuer: None,
        actions: Vec::new(),
        ingredients: Vec::new(),
        digital_source_types: Vec::new(),
        ai_generated_hint: false,
    }
}

/// Inspect a single image or PDF asset using production offline C2PA trust anchors.
pub fn inspect_image_bytes(
    location: &str,
    mime_type: &str,
    bytes: &[u8],
) -> EmbeddedImageProvenance {
    #[cfg(all(not(target_family = "wasm"), feature = "c2pa-provenance"))]
    {
        inspect_asset_with_settings(location, mime_type, bytes, offline_settings(None))
    }
    #[cfg(any(target_family = "wasm", not(feature = "c2pa-provenance")))]
    {
        inspect_asset_wasm(location, mime_type, bytes)
    }
}

fn summarize(format: &str, items: Vec<EmbeddedImageProvenance>) -> DocumentProvenanceReport {
    let total_images = items.len();
    let mut c2pa_images = 0usize;
    let mut trusted_count = 0usize;
    let mut untrusted_count = 0usize;
    let mut invalid_count = 0usize;
    let mut ai_generated_count = 0usize;
    for item in &items {
        if item.status.has_manifest() {
            c2pa_images += 1;
        }
        match item.status {
            EmbeddedC2paStatus::Trusted => trusted_count += 1,
            EmbeddedC2paStatus::ValidUntrusted => untrusted_count += 1,
            EmbeddedC2paStatus::HashMismatch
            | EmbeddedC2paStatus::Invalid
            | EmbeddedC2paStatus::Malformed => invalid_count += 1,
            _ => {}
        }
        if item.ai_generated_hint {
            ai_generated_count += 1;
        }
    }
    DocumentProvenanceReport {
        format: format.to_string(),
        total_images,
        c2pa_images,
        trusted_count,
        untrusted_count,
        invalid_count,
        ai_generated_count,
        offline_only: true,
        items,
    }
}

fn inspect_ooxml_internal(
    bytes: &[u8],
    custom_trust_anchors_pem: Option<&str>,
) -> Result<DocumentProvenanceReport, String> {
    let pkg = Package::open(bytes.to_vec()).map_err(|e| e.to_string())?;
    let format = if pkg.contains("word/document.xml") {
        "docx"
    } else if pkg.contains("ppt/presentation.xml") {
        "pptx"
    } else if pkg.contains("xl/workbook.xml") {
        "xlsx"
    } else {
        "ooxml"
    };

    let mut media_parts: Vec<String> = pkg
        .names()
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            lower.starts_with("word/media/")
                || lower.starts_with("ppt/media/")
                || lower.starts_with("xl/media/")
        })
        .map(str::to_string)
        .collect();
    media_parts.sort();

    let mut items = Vec::new();
    for part in media_parts.into_iter().take(MAX_DOCUMENT_IMAGES) {
        let Ok(raw) = pkg.read(&part) else {
            continue;
        };
        let Some(mime) = detect_image_mime(&raw, Some(&part)) else {
            continue;
        };
        if mime == "application/pdf" {
            continue;
        }
        #[cfg(all(not(target_family = "wasm"), feature = "c2pa-provenance"))]
        let item = inspect_asset_with_settings(
            &part,
            mime,
            &raw,
            offline_settings(custom_trust_anchors_pem),
        );
        #[cfg(any(target_family = "wasm", not(feature = "c2pa-provenance")))]
        let item = {
            let _ = custom_trust_anchors_pem;
            inspect_asset_wasm(&part, mime, &raw)
        };
        items.push(item);
    }
    Ok(summarize(format, items))
}

/// Inspect all embedded media images in an OOXML package (`.docx`, `.pptx`, `.xlsx`)
/// for C2PA Content Credentials offline.
pub fn inspect_ooxml_embedded_c2pa(bytes: &[u8]) -> Result<DocumentProvenanceReport, String> {
    inspect_ooxml_internal(bytes, None)
}

fn collect_pdf_image_streams(
    pdf: &mut PdfContainer,
    pdf_bytes: &[u8],
    obj: CosObj,
    visited: &mut HashSet<ObjectId>,
    depth: usize,
    out: &mut Vec<(String, &'static str, Vec<u8>)>,
) {
    if depth > 48 || out.len() >= MAX_DOCUMENT_IMAGES {
        return;
    }
    match obj {
        CosObj::Ref(id) => {
            if !visited.insert(id) {
                return;
            }
            if let Ok(resolved) = pdf.resolve(id) {
                if let CosObj::Stream { ref dict, ref data } = resolved
                    && dict.get_name(b"Subtype") == Some(b"Image")
                {
                    let raw_slice: Option<&[u8]> = match data {
                        ibis_pdf::StreamData::RawSlice { range, .. } => pdf_bytes.get(range.clone()),
                        ibis_pdf::StreamData::Owned { bytes, .. } => Some(bytes.as_slice()),
                    };
                    if let Some(raw) = raw_slice {
                        let is_jpeg = dict.get_name(b"Filter") == Some(b"DCTDecode")
                            || matches!(
                                dict.get(b"Filter"),
                                Some(CosObj::Array(arr))
                                    if matches!(arr.last(), Some(CosObj::Name(n)) if n.as_slice() == b"DCTDecode")
                            )
                            || raw.starts_with(&[0xFF, 0xD8, 0xFF]);
                        if is_jpeg && raw.len() <= MAX_SINGLE_IMAGE_BYTES {
                            out.push((
                                format!("pdf:obj:{}/{}", id.num, id.generation),
                                "image/jpeg",
                                raw.to_vec(),
                            ));
                        }
                    }
                    return;
                }
                collect_pdf_image_streams(pdf, pdf_bytes, resolved, visited, depth + 1, out);
            }
        }
        CosObj::Dict(dict) => {
            for (_, v) in dict.entries() {
                collect_pdf_image_streams(pdf, pdf_bytes, v.clone(), visited, depth + 1, out);
            }
        }
        CosObj::Array(items) => {
            for item in items {
                collect_pdf_image_streams(pdf, pdf_bytes, item, visited, depth + 1, out);
            }
        }
        _ => {}
    }
}

fn inspect_pdf_internal(
    bytes: &[u8],
    custom_trust_anchors_pem: Option<&str>,
) -> Result<DocumentProvenanceReport, String> {
    let mut pdf = PdfContainer::from_bytes(bytes.to_vec()).map_err(|e| e.to_string())?;
    if pdf.is_encrypted() {
        return Err("PDF is encrypted; decrypt before inspecting embedded C2PA provenance".to_string());
    }
    let (root_id, catalog) = pdf.catalog().map_err(|e| e.to_string())?;
    let mut visited = HashSet::from([root_id]);
    let mut extracted = Vec::new();
    collect_pdf_image_streams(
        &mut pdf,
        bytes,
        CosObj::Dict(catalog),
        &mut visited,
        0,
        &mut extracted,
    );

    let mut items = Vec::new();
    for (loc, mime, raw) in extracted {
        #[cfg(all(not(target_family = "wasm"), feature = "c2pa-provenance"))]
        let item = inspect_asset_with_settings(
            &loc,
            mime,
            &raw,
            offline_settings(custom_trust_anchors_pem),
        );
        #[cfg(any(target_family = "wasm", not(feature = "c2pa-provenance")))]
        let item = {
            let _ = custom_trust_anchors_pem;
            inspect_asset_wasm(&loc, mime, &raw)
        };
        items.push(item);
    }
    Ok(summarize("pdf", items))
}

/// Inspect embedded JPEG image XObjects inside a PDF for C2PA Content Credentials offline.
pub fn inspect_pdf_embedded_c2pa(bytes: &[u8]) -> Result<DocumentProvenanceReport, String> {
    inspect_pdf_internal(bytes, None)
}

/// Inspect a standalone image (JPEG/PNG/TIFF/WebP), OOXML package (`.docx`/`.xlsx`/`.pptx`),
/// or `.pdf` for C2PA Content Credentials offline.
pub fn inspect_document_c2pa(
    bytes: &[u8],
    filename: Option<&str>,
) -> Result<DocumentProvenanceReport, String> {
    if bytes.starts_with(b"%PDF-") {
        return inspect_pdf_embedded_c2pa(bytes);
    }
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        return inspect_ooxml_embedded_c2pa(bytes);
    }
    if let Some(mime) = detect_image_mime(bytes, filename)
        && mime != "application/pdf"
    {
        let loc = filename.unwrap_or("image");
        let item = inspect_image_bytes(loc, mime, bytes);
        let fmt = mime.strip_prefix("image/").unwrap_or(mime);
        return Ok(summarize(fmt, vec![item]));
    }
    Err("unsupported format for C2PA provenance inspection; expected docx, xlsx, pptx, pdf, jpg, png, tiff, or webp".to_string())
}

/// Losslessly strip APP1 (EXIF/XMP), APP11 (JUMBF / C2PA), and COM segments from a JPEG
/// without re-encoding image pixels. Returns `Some(stripped)` only if at least one segment
/// was removed.
pub fn strip_jpeg_provenance_segments(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&[0xFF, 0xD8]);
    let mut pos = 2usize;
    let mut removed_any = false;

    while pos < bytes.len() {
        if bytes[pos] != 0xFF {
            // Unexpected trailing bytes; abort lossless strip safely.
            return None;
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let marker = bytes[pos];
        pos += 1;

        // Start of Scan (0xDA) or End of Image (0xD9): copy remainder verbatim.
        if marker == 0xDA || marker == 0xD9 {
            out.push(0xFF);
            out.push(marker);
            out.extend_from_slice(&bytes[pos..]);
            break;
        }
        // Standalone restart / TEM markers have no length field.
        if matches!(marker, 0x01 | 0xD0..=0xD7) {
            out.push(0xFF);
            out.push(marker);
            continue;
        }
        if pos + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return None;
        }
        // Strip APP1 (EXIF/XMP), APP11 (JUMBF/C2PA), and COM (comments).
        let should_strip = matches!(marker, 0xE1 | 0xEB | 0xFE);
        if should_strip {
            removed_any = true;
        } else {
            out.push(0xFF);
            out.push(marker);
            out.extend_from_slice(&bytes[pos..pos + seg_len]);
        }
        pos += seg_len;
    }

    if removed_any { Some(out) } else { None }
}

/// Losslessly strip C2PA (`caBX`), EXIF (`eXIf`), and XMP/C2PA text chunks from a PNG
/// without re-encoding image pixels. Returns `Some(stripped)` only if at least one chunk
/// was removed.
pub fn strip_png_provenance_chunks(bytes: &[u8]) -> Option<Vec<u8>> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 8 || &bytes[0..8] != PNG_SIG {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(PNG_SIG);
    let mut pos = 8usize;
    let mut removed_any = false;

    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let chunk_type = &bytes[pos + 4..pos + 8];
        let total = 12usize.checked_add(len)?;
        if pos + total > bytes.len() {
            return None;
        }
        let data = &bytes[pos + 8..pos + 8 + len];
        let is_xmp_text = matches!(chunk_type, b"iTXt" | b"tEXt" | b"zTXt")
            && (data.starts_with(b"XML:com.adobe.xmp\0")
                || data.starts_with(b"Raw profile type exif\0")
                || data.starts_with(b"Raw profile type xmp\0"));
        let should_strip = matches!(chunk_type, b"caBX" | b"eXIf") || is_xmp_text;
        if should_strip {
            removed_any = true;
        } else {
            out.extend_from_slice(&bytes[pos..pos + total]);
        }
        pos += total;
        if chunk_type == b"IEND" {
            break;
        }
    }

    if removed_any { Some(out) } else { None }
}

/// Losslessly strip C2PA/EXIF/XMP provenance metadata from supported JPEG or PNG bytes.
pub fn strip_image_provenance(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        strip_jpeg_provenance_segments(bytes)
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        strip_png_provenance_chunks(bytes)
    } else {
        None
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use c2pa::{Builder, Context as C2paContext, SigningAlg};
    use image::{DynamicImage, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};
    use std::io::Cursor;

    const TEST_ROOT: &str = include_str!("../../ibis-office-shell/tests/fixtures/c2pa/root.pem");
    const TEST_SIGNER: &[u8] =
        include_bytes!("../../ibis-office-shell/tests/fixtures/c2pa/signer.pem");
    const TEST_KEY: &[u8] =
        include_bytes!("../../ibis-office-shell/tests/fixtures/c2pa/signer-key.pem");

    fn synthetic_image(format: ImageFormat) -> Vec<u8> {
        let img = if format == ImageFormat::Jpeg {
            DynamicImage::ImageRgb8(RgbImage::from_fn(16, 16, |x, y| {
                Rgb([(x * 16) as u8, (y * 16) as u8, 96])
            }))
        } else {
            DynamicImage::ImageRgba8(RgbaImage::from_fn(16, 16, |x, y| {
                Rgba([(x * 16) as u8, (y * 16) as u8, 96, 255])
            }))
        };
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, format).unwrap();
        buf.into_inner()
    }

    fn sign_synthetic(original: &[u8], mime: &str) -> Vec<u8> {
        let signer =
            c2pa::create_signer::from_keys(TEST_SIGNER, TEST_KEY, SigningAlg::Es256, None).unwrap();
        let ctx = C2paContext::new()
            .with_settings(offline_settings(Some(TEST_ROOT)))
            .unwrap();
        let mut builder = Builder::from_context(ctx)
            .with_definition(serde_json::json!({"title": "Synthetic chart", "claim_version": 2}))
            .unwrap();
        builder
            .add_action(serde_json::json!({
                "action": "c2pa.created",
                "digitalSourceType": "http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia"
            }))
            .unwrap();
        let mut dest = Cursor::new(Vec::new());
        builder
            .sign(signer.as_ref(), mime, &mut Cursor::new(original), &mut dest)
            .unwrap();
        dest.into_inner()
    }

    #[test]
    fn inspects_embedded_c2pa_in_ooxml_and_strips_losslessly() {
        let raw_jpg = synthetic_image(ImageFormat::Jpeg);
        let raw_png = synthetic_image(ImageFormat::Png);
        let signed_jpg = sign_synthetic(&raw_jpg, "image/jpeg");
        let signed_png = sign_synthetic(&raw_png, "image/png");

        // Embed signed JPEG, signed PNG, and unsigned JPEG into a DOCX package.
        let blank_docx = crate::blank_file(crate::Kind::Document).unwrap();
        let mut pkg = Package::open(blank_docx).unwrap();
        pkg.set_bytes("word/media/image1.jpg", signed_jpg.clone());
        pkg.set_bytes("word/media/image2.png", signed_png.clone());
        pkg.set_bytes("word/media/image3.jpg", raw_jpg.clone());
        let docx_bytes = pkg.save(ibis_ooxml::package::SaveOptions::default()).unwrap();

        // With custom test root anchor -> both signed images verify as Trusted + AI-generated hint.
        let trusted = inspect_ooxml_internal(&docx_bytes, Some(TEST_ROOT)).unwrap();
        assert_eq!(trusted.format, "docx");
        assert_eq!(trusted.total_images, 3);
        assert_eq!(trusted.c2pa_images, 2);
        assert_eq!(trusted.trusted_count, 2);
        assert_eq!(trusted.ai_generated_count, 2);
        assert!(trusted.items.iter().any(|i| {
            i.location == "word/media/image1.jpg"
                && i.status == EmbeddedC2paStatus::Trusted
                && i.ai_generated_hint
        }));
        assert!(trusted.items.iter().any(|i| {
            i.location == "word/media/image3.jpg" && i.status == EmbeddedC2paStatus::Absent
        }));

        // With production trust anchors -> valid signature but untrusted signer.
        let prod = inspect_ooxml_embedded_c2pa(&docx_bytes).unwrap();
        assert_eq!(prod.c2pa_images, 2);
        assert_eq!(prod.untrusted_count, 2);
        assert_eq!(prod.trusted_count, 0);

        // Lossless stripping removes C2PA from both JPEG and PNG while keeping identical pixels.
        for (signed, orig, fmt, mime) in [
            (&signed_jpg, &raw_jpg, ImageFormat::Jpeg, "image/jpeg"),
            (&signed_png, &raw_png, ImageFormat::Png, "image/png"),
        ] {
            let stripped = strip_image_provenance(signed).expect("expected provenance stripped");
            let after = inspect_image_bytes("stripped", mime, &stripped);
            assert_eq!(after.status, EmbeddedC2paStatus::Absent);
            assert_eq!(
                image::load_from_memory_with_format(&stripped, fmt)
                    .unwrap()
                    .into_rgba8(),
                image::load_from_memory_with_format(orig, fmt)
                    .unwrap()
                    .into_rgba8()
            );
        }

        // Risk inspection detects embedded C2PA; default sanitize preserves it; opt-in strips it.
        let risk = crate::sanitize::inspect_ooxml_risks(&docx_bytes).unwrap();
        assert_eq!(risk.c2pa_images_count, 2);

        let (kept_bytes, kept_res) =
            crate::sanitize::sanitize_ooxml(&docx_bytes, crate::sanitize::SanitizeOptions::default())
                .unwrap();
        assert_eq!(kept_res.stripped_image_provenance_count, 0);
        assert_eq!(
            crate::sanitize::inspect_ooxml_risks(&kept_bytes)
                .unwrap()
                .c2pa_images_count,
            2
        );

        let mut strip_opts = crate::sanitize::SanitizeOptions::default();
        strip_opts.strip_image_provenance = true;
        let (stripped_docx, strip_res) =
            crate::sanitize::sanitize_ooxml(&docx_bytes, strip_opts).unwrap();
        assert_eq!(strip_res.stripped_image_provenance_count, 2);
        assert_eq!(
            crate::sanitize::inspect_ooxml_risks(&stripped_docx)
                .unwrap()
                .c2pa_images_count,
            0
        );
    }

    #[test]
    fn inspects_embedded_jpeg_c2pa_inside_pdf_xobject() {
        let raw_jpg = synthetic_image(ImageFormat::Jpeg);
        let signed_jpg = sign_synthetic(&raw_jpg, "image/jpeg");

        // Build minimal PDF containing the signed JPEG as an Image XObject (/DCTDecode).
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.7\n");
        let mut offsets = Vec::new();
        let mut img_obj = format!(
            "<< /Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
            signed_jpg.len()
        )
        .into_bytes();
        img_obj.extend_from_slice(&signed_jpg);
        img_obj.extend_from_slice(b"\nendstream");

        let objs: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im1 4 0 R >> >> >>".to_vec(),
            img_obj,
        ];
        for (idx, body) in objs.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", idx + 1).as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes(),
        );
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objs.len() + 1
            )
            .as_bytes(),
        );

        let report = inspect_pdf_internal(&pdf, Some(TEST_ROOT)).unwrap();
        assert_eq!(report.format, "pdf");
        assert_eq!(report.total_images, 1);
        assert_eq!(report.c2pa_images, 1);
        assert_eq!(report.trusted_count, 1);
        assert_eq!(report.ai_generated_count, 1);
    }

    #[test]
    fn container_marker_scanner_detects_embedded_remote_and_stripped_c2pa() {
        let raw_jpg = synthetic_image(ImageFormat::Jpeg);
        let raw_png = synthetic_image(ImageFormat::Png);
        assert_eq!(
            has_c2pa_container_marker("image/jpeg", &raw_jpg),
            Some(EmbeddedC2paStatus::Absent)
        );
        assert_eq!(
            has_c2pa_container_marker("image/png", &raw_png),
            Some(EmbeddedC2paStatus::Absent)
        );
        assert_eq!(has_c2pa_container_marker("image/tiff", b"II*\0"), None);

        let signed_jpg = sign_synthetic(&raw_jpg, "image/jpeg");
        let signed_png = sign_synthetic(&raw_png, "image/png");
        assert_eq!(
            has_c2pa_container_marker("image/jpeg", &signed_jpg),
            Some(EmbeddedC2paStatus::ValidUntrusted)
        );
        assert_eq!(
            has_c2pa_container_marker("image/png", &signed_png),
            Some(EmbeddedC2paStatus::ValidUntrusted)
        );

        let stripped_jpg = strip_image_provenance(&signed_jpg).unwrap();
        let stripped_png = strip_image_provenance(&signed_png).unwrap();
        assert_eq!(
            has_c2pa_container_marker("image/jpeg", &stripped_jpg),
            Some(EmbeddedC2paStatus::Absent)
        );
        assert_eq!(
            has_c2pa_container_marker("image/png", &stripped_png),
            Some(EmbeddedC2paStatus::Absent)
        );

        let signer =
            c2pa::create_signer::from_keys(TEST_SIGNER, TEST_KEY, SigningAlg::Es256, None).unwrap();
        let ctx = C2paContext::new()
            .with_settings(offline_settings(Some(TEST_ROOT)))
            .unwrap();
        let mut remote_builder = Builder::from_context(ctx)
            .with_definition(serde_json::json!({"title": "Remote", "claim_version": 1}))
            .unwrap();
        remote_builder.set_remote_url("https://127.0.0.1:9/remote.c2pa");
        remote_builder.set_no_embed(true);
        let mut remote_jpg = Cursor::new(Vec::new());
        remote_builder
            .sign(
                signer.as_ref(),
                "image/jpeg",
                &mut Cursor::new(&raw_jpg),
                &mut remote_jpg,
            )
            .unwrap();
        assert_eq!(
            has_c2pa_container_marker("image/jpeg", remote_jpg.get_ref()),
            Some(EmbeddedC2paStatus::RemoteOnly)
        );
    }
}
