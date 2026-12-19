// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Sorane FOI (情報公開) workflow helpers built on top of the unified [`crate::redaction`] engine.
//!
//! Provides pre-disclosure readiness checklists, translucent vector review-preview overlays, and
//! Form XObject reason-label overlays without duplicating the core redaction/PII/verification engine.

use std::collections::{BTreeMap, HashMap};

use crate::container::{PdfContainer, SaveMode};
use crate::cos::{CosDict, CosObj, ObjectId, StreamData};
use crate::page_ops::RedactionBox;
use crate::redaction::pii::{
    CandidateSearchOptions, PiiPreset, RedactionCandidate, find_pdf_redaction_candidates,
};
use crate::scene::{PdfRect, collect_pages};
use crate::{Error, Result};

/// One pass/fail item in an FOI pre-disclosure double-check report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoiReadinessCheck {
    pub id: String,
    pub passed: bool,
    pub detail: String,
}

/// Complete third-party pre-disclosure inspection checklist for a PDF prior to
/// public or Freedom-of-Information release.
#[derive(Clone, Debug)]
pub struct FoiReadinessReport {
    pub ready: bool,
    pub page_count: usize,
    pub revision_count: usize,
    pub is_encrypted: bool,
    pub has_info_dict: bool,
    pub has_xmp_metadata: bool,
    pub has_embedded_files: bool,
    pub has_acroform: bool,
    pub has_outlines: bool,
    pub has_struct_tree: bool,
    pub pages_with_thumbnails: Vec<usize>,
    pub pages_with_page_metadata: Vec<usize>,
    pub pages_with_piece_info: Vec<usize>,
    pub remaining_annotations: usize,
    pub actual_text_entries: usize,
    pub residual_pii_candidates: Vec<RedactionCandidate>,
    pub checks: Vec<FoiReadinessCheck>,
}

fn resolve_inherited_resources(
    container: &mut PdfContainer,
    page_id: ObjectId,
) -> Result<Option<CosObj>> {
    let mut cur = page_id;
    for _ in 0..32 {
        let obj = container.resolve(cur)?;
        let Some(dict) = obj.as_dict() else {
            break;
        };
        if let Some(res) = dict.get(b"Resources") {
            return Ok(Some(res.clone()));
        }
        let Some(parent_id) = dict.get_ref(b"Parent") else {
            break;
        };
        cur = parent_id;
    }
    Ok(None)
}

fn read_page_contents(container: &mut PdfContainer, page_dict: &CosDict) -> Result<Vec<u8>> {
    let Some(contents) = page_dict.get(b"Contents").cloned() else {
        return Ok(Vec::new());
    };
    match container.deref(&contents)? {
        CosObj::Stream { dict, data } => container.decode_stream(&dict, &data),
        CosObj::Array(arr) => {
            let mut combined = Vec::new();
            for item in arr {
                if let CosObj::Stream { dict, data } = container.deref(&item)? {
                    if !combined.is_empty() {
                        combined.push(b'\n');
                    }
                    combined.extend_from_slice(&container.decode_stream(&dict, &data)?);
                }
            }
            Ok(combined)
        }
        _ => Ok(Vec::new()),
    }
}

fn count_actual_text_entries(stream: &[u8]) -> usize {
    let mut count = 0usize;
    let mut i = 0;
    while i + 4 <= stream.len() {
        if stream[i] == b'/' {
            if stream[i..].starts_with(b"/ActualText") {
                count += 1;
                i += b"/ActualText".len();
                continue;
            }
            if stream[i..].starts_with(b"/Alt") {
                let next = stream.get(i + 4).copied();
                if matches!(next, None | Some(b' ' | b'\t' | b'\r' | b'\n' | b'(' | b'<')) {
                    count += 1;
                    i += 4;
                    continue;
                }
            }
        }
        i += 1;
    }
    count
}

/// Run a comprehensive pre-disclosure forensic double-check on a PDF: verifies
/// single-revision clean rewrite, unencrypted status, absence of `/Info`, XMP
/// `/Metadata`, `/Thumb`, `/PieceInfo`, `/EmbeddedFiles`, `/AcroForm`, `/Outlines`,
/// `/StructTreeRoot`, `/Annots`, Marked Content `/ActualText`/`/Alt`, and zero
/// residual PII / forbidden query hits.
#[cfg(feature = "interpret")]
pub fn inspect_foi_readiness(
    bytes: &[u8],
    presets: &[PiiPreset],
    queries: &[&str],
) -> Result<FoiReadinessReport> {
    let mut container = PdfContainer::from_bytes(bytes.to_vec())?;
    let revision_count = container.revisions().len();
    let is_encrypted = container.is_encrypted();
    let latest_trailer = &container.revisions()[container.latest_revision_index()].trailer;
    let has_info_dict = latest_trailer.get(b"Info").is_some();

    let root_dict = latest_trailer
        .get_ref(b"Root")
        .and_then(|id| container.resolve(id).ok())
        .and_then(|o| o.as_dict().cloned());
    let has_xmp_metadata = root_dict.as_ref().is_some_and(|d| d.get(b"Metadata").is_some());
    let has_acroform = root_dict.as_ref().is_some_and(|d| d.get(b"AcroForm").is_some());
    let has_outlines = root_dict.as_ref().is_some_and(|d| d.get(b"Outlines").is_some());
    let has_struct_tree = root_dict
        .as_ref()
        .is_some_and(|d| d.get(b"StructTreeRoot").is_some());
    let has_embedded_files = root_dict
        .as_ref()
        .and_then(|d| d.get(b"Names"))
        .and_then(|n| container.deref(n).ok())
        .and_then(|o| o.as_dict().cloned())
        .is_some_and(|names| names.get(b"EmbeddedFiles").is_some());

    let pages = collect_pages(&mut container)?;
    let page_count = pages.len();
    let mut pages_with_thumbnails = Vec::new();
    let mut pages_with_page_metadata = Vec::new();
    let mut pages_with_piece_info = Vec::new();
    let mut remaining_annotations = 0usize;
    let mut actual_text_entries = 0usize;

    for page_info in &pages {
        let p1 = page_info.index + 1;
        if let Ok(pobj) = container.resolve(page_info.object_id)
            && let Some(pdict) = pobj.as_dict()
        {
            if pdict.get(b"Thumb").is_some() {
                pages_with_thumbnails.push(p1);
            }
            if pdict.get(b"Metadata").is_some() {
                pages_with_page_metadata.push(p1);
            }
            if pdict.get(b"PieceInfo").is_some() {
                pages_with_piece_info.push(p1);
            }
            if let Some(annots_obj) = pdict.get(b"Annots").cloned()
                && let Ok(CosObj::Array(arr)) = container.deref(&annots_obj)
            {
                remaining_annotations += arr.len();
            }
            if let Ok(raw_stream) = read_page_contents(&mut container, pdict) {
                actual_text_entries += count_actual_text_entries(&raw_stream);
            }
        }
    }

    let residual_pii_candidates = if presets.is_empty() && queries.is_empty() {
        Vec::new()
    } else {
        let opts = CandidateSearchOptions {
            presets: presets.to_vec(),
            custom_phrases: queries.iter().map(|s| (*s).to_string()).collect(),
            password: None,
            locale: "ja".to_string(),
        };
        find_pdf_redaction_candidates(bytes, &opts)?
    };

    let checks = vec![
        FoiReadinessCheck {
            id: "single_revision".to_string(),
            passed: revision_count == 1,
            detail: format!("revisions: {revision_count}"),
        },
        FoiReadinessCheck {
            id: "unencrypted".to_string(),
            passed: !is_encrypted,
            detail: if is_encrypted { "encrypted".to_string() } else { "unencrypted".to_string() },
        },
        FoiReadinessCheck {
            id: "no_info_or_xmp".to_string(),
            passed: !has_info_dict && !has_xmp_metadata && pages_with_page_metadata.is_empty(),
            detail: format!(
                "info={has_info_dict}, xmp={has_xmp_metadata}, page_meta={}",
                pages_with_page_metadata.len()
            ),
        },
        FoiReadinessCheck {
            id: "no_thumbnails_or_piece_info".to_string(),
            passed: pages_with_thumbnails.is_empty() && pages_with_piece_info.is_empty(),
            detail: format!(
                "thumbs={}, piece_info={}",
                pages_with_thumbnails.len(),
                pages_with_piece_info.len()
            ),
        },
        FoiReadinessCheck {
            id: "no_embedded_files_or_forms".to_string(),
            passed: !has_embedded_files && !has_acroform && !has_outlines && !has_struct_tree,
            detail: format!(
                "embedded={has_embedded_files}, acroform={has_acroform}, outlines={has_outlines}, struct={has_struct_tree}"
            ),
        },
        FoiReadinessCheck {
            id: "no_annotations".to_string(),
            passed: remaining_annotations == 0,
            detail: format!("annotations={remaining_annotations}"),
        },
        FoiReadinessCheck {
            id: "no_actual_text".to_string(),
            passed: actual_text_entries == 0,
            detail: format!("actual_text_entries={actual_text_entries}"),
        },
        FoiReadinessCheck {
            id: "zero_residual_pii".to_string(),
            passed: residual_pii_candidates.is_empty(),
            detail: format!("residual_candidates={}", residual_pii_candidates.len()),
        },
    ];
    let ready = checks.iter().all(|c| c.passed);

    Ok(FoiReadinessReport {
        ready,
        page_count,
        revision_count,
        is_encrypted,
        has_info_dict,
        has_xmp_metadata,
        has_embedded_files,
        has_acroform,
        has_outlines,
        has_struct_tree,
        pages_with_thumbnails,
        pages_with_page_metadata,
        pages_with_piece_info,
        remaining_annotations,
        actual_text_entries,
        residual_pii_candidates,
        checks,
    })
}

/// Generate a lightweight, pure-`ibis-pdf` non-destructive approval review preview PDF by
/// overlaying translucent crimson rectangles (`/ExtGState /ca 0.24 /CA 0.92`) with solid red
/// outlines and a top review stripe onto the unmodified original PDF.
pub fn generate_foi_review_vector_overlay_pdf(
    bytes: &[u8],
    boxes: &[RedactionBox],
) -> Result<Vec<u8>> {
    let mut container = PdfContainer::from_bytes(bytes.to_vec())?;
    let pages = collect_pages(&mut container)?;
    if pages.is_empty() {
        return Ok(bytes.to_vec());
    }

    let mut by_page: BTreeMap<usize, Vec<PdfRect>> = BTreeMap::new();
    for b in boxes {
        by_page
            .entry(b.page_1based)
            .or_default()
            .push(PdfRect {
                x0: b.rect.x0.min(b.rect.x1),
                y0: b.rect.y0.min(b.rect.y1),
                x1: b.rect.x0.max(b.rect.x1),
                y1: b.rect.y0.max(b.rect.y1),
            });
    }

    let mut gs_dict = CosDict::new();
    gs_dict.set(b"Type".to_vec(), CosObj::Name(b"ExtGState".to_vec()));
    gs_dict.set(b"ca".to_vec(), CosObj::Real(0.24));
    gs_dict.set(b"CA".to_vec(), CosObj::Real(0.92));
    let gs_id = container.alloc_object(CosObj::Dict(gs_dict));

    for (idx, page_info) in pages.iter().enumerate() {
        let page_1based = idx + 1;
        let page_id = page_info.object_id;
        let page_obj = container.resolve(page_id)?;
        let mut page_dict = page_obj
            .as_dict()
            .cloned()
            .ok_or_else(|| Error::new("page is not a dictionary"))?;

        let mut res_dict = match page_dict
            .get(b"Resources")
            .cloned()
            .or_else(|| resolve_inherited_resources(&mut container, page_id).ok().flatten())
        {
            Some(obj) => container
                .deref(&obj)
                .ok()
                .and_then(|o| o.as_dict().cloned())
                .unwrap_or_default(),
            None => CosDict::new(),
        };
        let mut ext_gs = match res_dict.get(b"ExtGState").cloned() {
            Some(obj) => container
                .deref(&obj)
                .ok()
                .and_then(|o| o.as_dict().cloned())
                .unwrap_or_default(),
            None => CosDict::new(),
        };
        ext_gs.set(b"GS_SoraneRev".to_vec(), CosObj::Ref(gs_id));
        res_dict.set(b"ExtGState".to_vec(), CosObj::Dict(ext_gs));
        page_dict.set(b"Resources".to_vec(), CosObj::Dict(res_dict));

        let cb = page_info.crop_box;
        let mut ops = String::new();
        ops.push_str("q\n/GS_SoraneRev gs\n");
        let stripe_h = 8.0_f32;
        ops.push_str(&format!(
            "0.72 0.11 0.11 rg {:.2} {:.2} {:.2} {:.2} re f\n",
            cb.x0,
            (cb.y1 - stripe_h).max(cb.y0),
            (cb.x1 - cb.x0).max(1.0),
            stripe_h,
        ));
        if let Some(rects) = by_page.get(&page_1based) {
            ops.push_str("0.86 0.15 0.15 rg 0.72 0.11 0.11 RG 1.2 w\n");
            for r in rects {
                let w = (r.x1 - r.x0).max(1.0);
                let h = (r.y1 - r.y0).max(1.0);
                ops.push_str(&format!("{:.2} {:.2} {:.2} {:.2} re B\n", r.x0, r.y0, w, h));
            }
        }
        ops.push_str("Q\n");

        let compressed = miniz_oxide::deflate::compress_to_vec_zlib(ops.as_bytes(), 6);
        let mut sdict = CosDict::new();
        sdict.set(b"Length".to_vec(), CosObj::Int(compressed.len() as i64));
        sdict.set(b"Filter".to_vec(), CosObj::Name(b"FlateDecode".to_vec()));
        let overlay_stream_id = container.alloc_object(CosObj::Stream {
            dict: sdict,
            data: StreamData::Owned {
                bytes: compressed,
                encoded: true,
            },
        });

        let mut existing = Vec::new();
        if let Some(cobj) = page_dict.get(b"Contents").cloned() {
            match cobj {
                CosObj::Ref(rid) => {
                    if let Ok(CosObj::Array(arr)) = container.resolve(rid) {
                        existing.extend(arr);
                    } else {
                        existing.push(CosObj::Ref(rid));
                    }
                }
                CosObj::Array(arr) => existing.extend(arr),
                _ => {}
            }
        }
        existing.push(CosObj::Ref(overlay_stream_id));
        page_dict.set(b"Contents".to_vec(), CosObj::Array(existing));
        container.set_object(page_id, CosObj::Dict(page_dict));
    }

    container.save(SaveMode::FullRewrite)
}

/// Permanently composite a Form XObject overlay PDF onto target pages without altering existing
/// `/Info` or stripping rules.
pub fn stamp_redaction_labels_overlay_pdf(
    bytes: &[u8],
    overlay_pdf_bytes: &[u8],
    page_overlay_map: &BTreeMap<usize, usize>,
) -> Result<Vec<u8>> {
    if page_overlay_map.is_empty() {
        return Ok(bytes.to_vec());
    }
    let mut container = PdfContainer::from_bytes(bytes.to_vec())?;
    let pages = collect_pages(&mut container)?;
    if pages.is_empty() {
        return Err(Error::new("PDF contains no pages"));
    }

    let mut overlay = PdfContainer::from_bytes(overlay_pdf_bytes.to_vec())?;
    let overlay_pages = collect_pages(&mut overlay)?;
    if overlay_pages.is_empty() {
        return Err(Error::new("redaction label overlay PDF contains no pages"));
    }

    let mut imported_ids: HashMap<ObjectId, ObjectId> = HashMap::new();
    let mut xobj_ids: Vec<ObjectId> = Vec::with_capacity(overlay_pages.len());

    for opage in &overlay_pages {
        let opage_obj = overlay.resolve(opage.object_id)?;
        let opage_dict = opage_obj
            .as_dict()
            .ok_or_else(|| Error::new("overlay page is not a dictionary"))?;
        let resources = opage_dict
            .get(b"Resources")
            .cloned()
            .unwrap_or_else(|| CosObj::Dict(CosDict::new()));
        let contents = opage_dict
            .get(b"Contents")
            .ok_or_else(|| Error::new("overlay page has no Contents"))?
            .clone();
        let content_bytes: Vec<u8> = match overlay.deref(&contents)? {
            CosObj::Stream { dict, data } => overlay.decode_stream(&dict, &data)?,
            CosObj::Array(arr) => {
                let mut combined = Vec::new();
                for item in arr {
                    if let CosObj::Stream { dict, data } = overlay.deref(&item)? {
                        if !combined.is_empty() {
                            combined.push(b'\n');
                        }
                        combined.extend_from_slice(&overlay.decode_stream(&dict, &data)?);
                    }
                }
                combined
            }
            _ => return Err(Error::new("overlay page Contents is not a stream")),
        };
        let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&content_bytes, 6);
        let ow = (opage.crop_box.x1 - opage.crop_box.x0).max(1.0);
        let oh = (opage.crop_box.y1 - opage.crop_box.y0).max(1.0);
        let mut xdict = CosDict::new();
        xdict.set(b"Type".to_vec(), CosObj::Name(b"XObject".to_vec()));
        xdict.set(b"Subtype".to_vec(), CosObj::Name(b"Form".to_vec()));
        xdict.set(b"FormType".to_vec(), CosObj::Int(1));
        xdict.set(
            b"BBox".to_vec(),
            CosObj::Array(vec![
                CosObj::Real(0.0),
                CosObj::Real(0.0),
                CosObj::Real(ow as f64),
                CosObj::Real(oh as f64),
            ]),
        );
        xdict.set(
            b"Resources".to_vec(),
            crate::page_ops::import_cos_object(&mut overlay, &mut container, &mut imported_ids, resources)?,
        );
        xdict.set(b"Filter".to_vec(), CosObj::Name(b"FlateDecode".to_vec()));
        xdict.set(b"Length".to_vec(), CosObj::Int(compressed.len() as i64));
        let xid = container.alloc_object(CosObj::Stream {
            dict: xdict,
            data: StreamData::Owned {
                bytes: compressed,
                encoded: true,
            },
        });
        xobj_ids.push(xid);
    }

    for (&page_1based, &overlay_idx) in page_overlay_map {
        if page_1based == 0 || page_1based > pages.len() {
            continue;
        }
        let Some(&xobj_id) = xobj_ids.get(overlay_idx) else {
            continue;
        };
        let page_info = &pages[page_1based - 1];
        let page_id = page_info.object_id;
        let page_obj = container.resolve(page_id)?;
        let mut page_dict = page_obj
            .as_dict()
            .cloned()
            .ok_or_else(|| Error::new("page is not a dictionary"))?;

        let mut res_dict = match page_dict
            .get(b"Resources")
            .cloned()
            .or_else(|| resolve_inherited_resources(&mut container, page_id).ok().flatten())
        {
            Some(obj) => container
                .deref(&obj)
                .ok()
                .and_then(|o| o.as_dict().cloned())
                .unwrap_or_default(),
            None => CosDict::new(),
        };
        let mut xobjs = match res_dict.get(b"XObject").cloned() {
            Some(obj) => container
                .deref(&obj)
                .ok()
                .and_then(|o| o.as_dict().cloned())
                .unwrap_or_default(),
            None => CosDict::new(),
        };
        xobjs.set(b"XO_SoraneRedLbl".to_vec(), CosObj::Ref(xobj_id));
        res_dict.set(b"XObject".to_vec(), CosObj::Dict(xobjs));
        page_dict.set(b"Resources".to_vec(), CosObj::Dict(res_dict));

        let cb = page_info.crop_box;
        let cm = match page_info.rotate % 360 {
            90 => format!("0 -1 1 0 {:.2} {:.2} cm", cb.x0, cb.y1),
            180 => format!("-1 0 0 -1 {:.2} {:.2} cm", cb.x1, cb.y1),
            270 => format!("0 1 -1 0 {:.2} {:.2} cm", cb.x1, cb.y0),
            _ => format!("1 0 0 1 {:.2} {:.2} cm", cb.x0, cb.y0),
        };
        let ops = format!("q\n{cm}\n/XO_SoraneRedLbl Do\nQ\n");
        let compressed = miniz_oxide::deflate::compress_to_vec_zlib(ops.as_bytes(), 6);
        let mut sdict = CosDict::new();
        sdict.set(b"Length".to_vec(), CosObj::Int(compressed.len() as i64));
        sdict.set(b"Filter".to_vec(), CosObj::Name(b"FlateDecode".to_vec()));
        let overlay_stream_id = container.alloc_object(CosObj::Stream {
            dict: sdict,
            data: StreamData::Owned {
                bytes: compressed,
                encoded: true,
            },
        });

        let mut existing = Vec::new();
        if let Some(cobj) = page_dict.get(b"Contents").cloned() {
            match cobj {
                CosObj::Ref(rid) => {
                    if let Ok(CosObj::Array(arr)) = container.resolve(rid) {
                        existing.extend(arr);
                    } else {
                        existing.push(CosObj::Ref(rid));
                    }
                }
                CosObj::Array(arr) => existing.extend(arr),
                _ => {}
            }
        }
        existing.push(CosObj::Ref(overlay_stream_id));
        page_dict.set(b"Contents".to_vec(), CosObj::Array(existing));
        container.set_object(page_id, CosObj::Dict(page_dict));
    }

    container.save(SaveMode::FullRewrite)
}
