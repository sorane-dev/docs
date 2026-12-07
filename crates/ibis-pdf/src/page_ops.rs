// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! PDF page manipulation (merge, split, extract, reorder, rotate, delete)
//! and true content-stream redaction (removing underlying text/annotations
//! rather than merely drawing opaque boxes over them).

use std::collections::{BTreeMap, HashMap};

use crate::container::PdfContainer;
use crate::cos::{CosDict, CosObj, CosString, Lexer, ObjectId, StreamData, Token, write_cos};
use crate::scene::{PageInfo, PdfRect, collect_pages};
use crate::xref::decode_stream_bytes;
use crate::{Error, Result};

/// Specification for keeping/reordering/rotating a single page (1-based index).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageTransformSpec {
    pub page_1based: usize,
    /// Rotation delta in degrees (must be a multiple of 90; e.g. 0, 90, 180, 270, -90).
    pub rotate_delta_deg: i32,
}

/// Rectangular redaction target on a 1-based page in PDF user-space points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RedactionBox {
    pub page_1based: usize,
    pub rect: PdfRect,
}

/// Options controlling PDF redaction and metadata sanitization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RedactionOptions {
    /// Remove `/Info` trailer dictionary and `/Metadata` / `/PieceInfo` from `/Root`.
    pub strip_metadata: bool,
    /// Paint solid black rectangles over the redacted areas.
    pub draw_black_box: bool,
}

impl Default for RedactionOptions {
    fn default() -> Self {
        Self {
            strip_metadata: true,
            draw_black_box: true,
        }
    }
}

/// Summary of redactions applied to a PDF.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RedactionReport {
    pub redacted_pages: usize,
    pub removed_text_ops: usize,
    pub removed_annots: usize,
    pub boxes_applied: usize,
}

/// Options controlling dynamic diagonal forensic watermarking of a PDF.
#[derive(Clone, Debug, PartialEq)]
pub struct WatermarkOptions {
    /// Primary watermark text (e.g. `"CONFIDENTIAL - Acme Corp"`).
    pub text: String,
    /// Optional second line (e.g. timestamp and distribution ID).
    pub subtitle: Option<String>,
    /// Fill opacity in `0.05..=0.8` (default `0.18`).
    pub opacity: f32,
    /// Counter-clockwise rotation angle in degrees (default `45.0`).
    pub angle_deg: f32,
    /// Primary font size in PDF points (default `28.0`).
    pub font_size_pt: f32,
    /// Optional forensic distribution ID recorded in `/Info` and stream header.
    pub forensic_id: Option<String>,
    /// Optional recipient label recorded in `/Info` (UTF-16BE when non-ASCII).
    pub recipient_label: Option<String>,
    /// Strip pre-existing `/Info` metadata before writing forensic fields (default `false`).
    pub strip_existing_metadata: bool,
}

impl Default for WatermarkOptions {
    fn default() -> Self {
        Self {
            text: "CONFIDENTIAL".to_string(),
            subtitle: None,
            opacity: 0.18,
            angle_deg: 45.0,
            font_size_pt: 28.0,
            forensic_id: None,
            recipient_label: None,
            strip_existing_metadata: false,
        }
    }
}

/// Summary returned by [`apply_watermark`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WatermarkReport {
    pub stamped_pages: usize,
    pub rendered_text: String,
    pub forensic_id: Option<String>,
}

/// Simple clean PDF builder that only emits reachable objects, guaranteeing
/// deleted pages and unreferenced streams are completely purged.
struct PdfBuilder {
    objects: BTreeMap<ObjectId, CosObj>,
    next_num: u32,
}

impl PdfBuilder {
    fn new() -> Self {
        Self {
            objects: BTreeMap::new(),
            next_num: 1,
        }
    }

    fn alloc(&mut self, obj: CosObj) -> ObjectId {
        let id = ObjectId::new(self.next_num, 0);
        self.next_num += 1;
        self.objects.insert(id, obj);
        id
    }

    fn set(&mut self, id: ObjectId, obj: CosObj) {
        self.objects.insert(id, obj);
    }

    fn clone_object(
        &mut self,
        src: &mut PdfContainer,
        src_id: ObjectId,
        id_map: &mut HashMap<ObjectId, ObjectId>,
        skip_parent: bool,
    ) -> Result<ObjectId> {
        if let Some(&mapped) = id_map.get(&src_id) {
            return Ok(mapped);
        }
        let new_id = ObjectId::new(self.next_num, 0);
        self.next_num += 1;
        id_map.insert(src_id, new_id);

        let obj = src.resolve(src_id)?;
        let cloned = self.clone_value(src, obj, id_map, skip_parent)?;
        self.objects.insert(new_id, cloned);
        Ok(new_id)
    }

    fn clone_value(
        &mut self,
        src: &mut PdfContainer,
        obj: CosObj,
        id_map: &mut HashMap<ObjectId, ObjectId>,
        skip_parent: bool,
    ) -> Result<CosObj> {
        match obj {
            CosObj::Null | CosObj::Bool(_) | CosObj::Int(_) | CosObj::Real(_) | CosObj::Name(_) | CosObj::Str(_) => {
                Ok(obj)
            }
            CosObj::Ref(id) => {
                let mapped = self.clone_object(src, id, id_map, false)?;
                Ok(CosObj::Ref(mapped))
            }
            CosObj::Array(arr) => {
                let mut out = Vec::with_capacity(arr.len());
                for item in arr {
                    out.push(self.clone_value(src, item, id_map, false)?);
                }
                Ok(CosObj::Array(out))
            }
            CosObj::Dict(dict) => {
                let mut out = CosDict::new();
                for (k, v) in dict.entries() {
                    if skip_parent && k.as_slice() == b"Parent" {
                        continue;
                    }
                    let cloned_v = self.clone_value(src, v.clone(), id_map, false)?;
                    out.set(k.clone(), cloned_v);
                }
                Ok(CosObj::Dict(out))
            }
            CosObj::Stream { dict, data } => {
                let mut out_dict = CosDict::new();
                for (k, v) in dict.entries() {
                    let cloned_v = self.clone_value(src, v.clone(), id_map, false)?;
                    out_dict.set(k.clone(), cloned_v);
                }
                let owned_data = match data {
                    StreamData::RawSlice { range, encoded } => StreamData::Owned {
                        bytes: src.raw_bytes().get(range).unwrap_or_default().to_vec(),
                        encoded,
                    },
                    StreamData::Owned { bytes, encoded } => StreamData::Owned { bytes, encoded },
                };
                Ok(CosObj::Stream {
                    dict: out_dict,
                    data: owned_data,
                })
            }
        }
    }

    fn finish(&self, root_id: ObjectId, info_id: Option<ObjectId>) -> Vec<u8> {
        use std::io::Write as _;
        let mut out = Vec::with_capacity(4096);
        out.extend_from_slice(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n");

        let mut offsets: BTreeMap<u32, usize> = BTreeMap::new();
        for (&id, obj) in &self.objects {
            let offset = out.len();
            let _ = writeln!(out, "{} {} obj", id.num, id.generation);
            write_cos(obj, &[], &mut out);
            out.extend_from_slice(b"\nendobj\n");
            offsets.insert(id.num, offset);
        }

        let max_num = offsets.keys().next_back().copied().unwrap_or(0) + 1;
        let xref_offset = out.len();
        let _ = writeln!(out, "xref\n0 {max_num}");
        out.extend_from_slice(b"0000000000 65535 f \n");
        for num in 1..max_num {
            if let Some(&offset) = offsets.get(&num) {
                let _ = writeln!(out, "{offset:010} 00000 n ");
            } else {
                out.extend_from_slice(b"0000000000 00000 f \n");
            }
        }

        let mut trailer = CosDict::new();
        trailer.set(b"Size".to_vec(), CosObj::Int(max_num as i64));
        trailer.set(b"Root".to_vec(), CosObj::Ref(root_id));
        if let Some(info) = info_id {
            trailer.set(b"Info".to_vec(), CosObj::Ref(info));
        }
        out.extend_from_slice(b"trailer\n");
        write_cos(&CosObj::Dict(trailer), &[], &mut out);
        let _ = write!(out, "\nstartxref\n{xref_offset}\n%%EOF\n");
        out
    }
}

/// Resolve inherited `/Resources` (if missing directly on the page dict) by walking `/Parent`.
fn resolve_inherited_resources(src: &mut PdfContainer, page_id: ObjectId) -> Result<Option<CosObj>> {
    let mut current = Some(page_id);
    let mut depth = 0;
    while let Some(id) = current {
        depth += 1;
        if depth > 64 {
            break;
        }
        let obj = src.resolve(id)?;
        let Some(dict) = obj.as_dict() else {
            break;
        };
        if let Some(res) = dict.get(b"Resources") {
            return Ok(Some(res.clone()));
        }
        current = dict.get_ref(b"Parent");
    }
    Ok(None)
}

fn rect_to_cos_array(r: PdfRect) -> CosObj {
    CosObj::Array(vec![
        CosObj::Real(r.x0 as f64),
        CosObj::Real(r.y0 as f64),
        CosObj::Real(r.x1 as f64),
        CosObj::Real(r.y1 as f64),
    ])
}

fn copy_page_into_builder(
    builder: &mut PdfBuilder,
    src: &mut PdfContainer,
    page_info: &PageInfo,
    pages_root_id: ObjectId,
    rotate_delta_deg: i32,
    id_map: &mut HashMap<ObjectId, ObjectId>,
) -> Result<ObjectId> {
    let new_page_id = builder.clone_object(src, page_info.object_id, id_map, true)?;
    let inherited_res = resolve_inherited_resources(src, page_info.object_id)?;

    let mut page_dict = builder
        .objects
        .get(&new_page_id)
        .and_then(|o| o.as_dict())
        .cloned()
        .ok_or_else(|| Error::new("cloned page is not a dictionary"))?;

    page_dict.set(b"Type".to_vec(), CosObj::Name(b"Page".to_vec()));
    page_dict.set(b"Parent".to_vec(), CosObj::Ref(pages_root_id));

    if page_dict.get(b"MediaBox").is_none() {
        page_dict.set(b"MediaBox".to_vec(), rect_to_cos_array(page_info.media_box));
    }
    if page_dict.get(b"Resources").is_none()
        && let Some(res) = inherited_res
    {
        let cloned_res = builder.clone_value(src, res, id_map, false)?;
        page_dict.set(b"Resources".to_vec(), cloned_res);
    }

    let new_rot = (page_info.rotate as i32 + rotate_delta_deg).rem_euclid(360);
    if new_rot != 0 {
        page_dict.set(b"Rotate".to_vec(), CosObj::Int(new_rot as i64));
    } else {
        page_dict.remove(b"Rotate");
    }

    builder.set(new_page_id, CosObj::Dict(page_dict));
    Ok(new_page_id)
}

/// Merge multiple PDF byte slices in order into a single PDF document.
pub fn merge_pdfs(inputs: &[&[u8]]) -> Result<Vec<u8>> {
    if inputs.is_empty() {
        return Err(Error::new("merge_pdfs requires at least one input PDF"));
    }
    let mut builder = PdfBuilder::new();
    let pages_root_id = builder.alloc(CosObj::Null);
    let mut kids: Vec<CosObj> = Vec::new();

    for (idx, bytes) in inputs.iter().enumerate() {
        let mut src = PdfContainer::from_bytes(bytes.to_vec())
            .map_err(|e| Error::new(format!("input PDF #{}: {e}", idx + 1)))?;
        let pages = collect_pages(&mut src)?;
        let mut id_map = HashMap::new();
        for page_info in &pages {
            let pid = copy_page_into_builder(&mut builder, &mut src, page_info, pages_root_id, 0, &mut id_map)?;
            kids.push(CosObj::Ref(pid));
        }
    }

    let mut pages_dict = CosDict::new();
    pages_dict.set(b"Type".to_vec(), CosObj::Name(b"Pages".to_vec()));
    pages_dict.set(b"Count".to_vec(), CosObj::Int(kids.len() as i64));
    pages_dict.set(b"Kids".to_vec(), CosObj::Array(kids));
    builder.set(pages_root_id, CosObj::Dict(pages_dict));

    let mut catalog = CosDict::new();
    catalog.set(b"Type".to_vec(), CosObj::Name(b"Catalog".to_vec()));
    catalog.set(b"Pages".to_vec(), CosObj::Ref(pages_root_id));
    let root_id = builder.alloc(CosObj::Dict(catalog));

    Ok(builder.finish(root_id, None))
}

/// Extract, reorder, delete, or rotate pages of a PDF.
/// Only pages listed in `specs` are included in the output, and unreferenced
/// objects from omitted pages are completely purged.
pub fn transform_pages(
    bytes: &[u8],
    specs: &[PageTransformSpec],
    strip_metadata: bool,
) -> Result<Vec<u8>> {
    if specs.is_empty() {
        return Err(Error::new("transform_pages requires at least one page spec"));
    }
    let mut src = PdfContainer::from_bytes(bytes.to_vec())?;
    let pages = collect_pages(&mut src)?;
    let page_count = pages.len();

    for spec in specs {
        if spec.page_1based == 0 || spec.page_1based > page_count {
            return Err(Error::new(format!(
                "page {} out of range (document has {page_count} pages)",
                spec.page_1based
            )));
        }
        if spec.rotate_delta_deg % 90 != 0 {
            return Err(Error::new(format!(
                "rotation {} must be a multiple of 90 degrees",
                spec.rotate_delta_deg
            )));
        }
    }

    let mut builder = PdfBuilder::new();
    let pages_root_id = builder.alloc(CosObj::Null);
    let mut id_map = HashMap::new();
    let mut kids = Vec::with_capacity(specs.len());

    for spec in specs {
        let page_info = &pages[spec.page_1based - 1];
        let pid = copy_page_into_builder(
            &mut builder,
            &mut src,
            page_info,
            pages_root_id,
            spec.rotate_delta_deg,
            &mut id_map,
        )?;
        kids.push(CosObj::Ref(pid));
    }

    let mut pages_dict = CosDict::new();
    pages_dict.set(b"Type".to_vec(), CosObj::Name(b"Pages".to_vec()));
    pages_dict.set(b"Count".to_vec(), CosObj::Int(kids.len() as i64));
    pages_dict.set(b"Kids".to_vec(), CosObj::Array(kids));
    builder.set(pages_root_id, CosObj::Dict(pages_dict));

    let mut catalog = CosDict::new();
    catalog.set(b"Type".to_vec(), CosObj::Name(b"Catalog".to_vec()));
    catalog.set(b"Pages".to_vec(), CosObj::Ref(pages_root_id));
    let root_id = builder.alloc(CosObj::Dict(catalog));

    let info_id = if strip_metadata {
        None
    } else {
        let latest = &src.revisions()[src.latest_revision_index()];
        if let Some(info_ref) = latest.trailer.get_ref(b"Info") {
            Some(builder.clone_object(&mut src, info_ref, &mut id_map, false)?)
        } else {
            None
        }
    };

    Ok(builder.finish(root_id, info_id))
}

/// Split a PDF into multiple PDFs, one per list of 1-based page numbers.
pub fn split_pdf(
    bytes: &[u8],
    page_groups: &[Vec<usize>],
    strip_metadata: bool,
) -> Result<Vec<Vec<u8>>> {
    if page_groups.is_empty() {
        return Err(Error::new("split_pdf requires at least one page group"));
    }
    let mut outputs = Vec::with_capacity(page_groups.len());
    for group in page_groups {
        let specs: Vec<PageTransformSpec> = group
            .iter()
            .map(|&p| PageTransformSpec {
                page_1based: p,
                rotate_delta_deg: 0,
            })
            .collect();
        outputs.push(transform_pages(bytes, &specs, strip_metadata)?);
    }
    Ok(outputs)
}

/// Redact rectangular regions on specified 1-based pages, removing underlying
/// text operators and annotations that intersect the regions, painting black
/// boxes, and performing a full rewrite to purge prior revisions.
pub fn redact_boxes(
    bytes: &[u8],
    boxes: &[RedactionBox],
    opts: RedactionOptions,
) -> Result<(Vec<u8>, RedactionReport)> {
    let mut container = PdfContainer::from_bytes(bytes.to_vec())?;
    let pages = collect_pages(&mut container)?;
    let page_count = pages.len();

    let mut by_page: BTreeMap<usize, Vec<PdfRect>> = BTreeMap::new();
    for b in boxes {
        if b.page_1based == 0 || b.page_1based > page_count {
            return Err(Error::new(format!(
                "redaction page {} out of range (document has {page_count} pages)",
                b.page_1based
            )));
        }
        let norm = PdfRect {
            x0: b.rect.x0.min(b.rect.x1),
            y0: b.rect.y0.min(b.rect.y1),
            x1: b.rect.x0.max(b.rect.x1),
            y1: b.rect.y0.max(b.rect.y1),
        };
        by_page.entry(b.page_1based - 1).or_default().push(norm);
    }

    let mut report = RedactionReport::default();

    for (&page_idx, rects) in &by_page {
        let page_id = pages[page_idx].object_id;
        let page_obj = container.resolve(page_id)?;
        let mut page_dict = page_obj
            .as_dict()
            .cloned()
            .ok_or_else(|| Error::new("page is not a dictionary"))?;

        // 1. Decode and redact /Contents
        let raw_content = read_page_contents(&mut container, &page_dict)?;
        let xobjects = page_xobject_areas(&mut container, page_id)?;
        let (redacted_stream, removed_ops, unremovable) =
            redact_content_stream(&raw_content, rects, opts.draw_black_box, &xobjects);
        // Images and form XObjects are drawn as a whole, and their content is not rewritten here: a black box over them would leave the
        // pixels or the text in the file. Refuse rather than return a PDF that only looks redacted.
        if let Some(what) = unremovable.first() {
            return Err(Error::new(format!(
                "redaction on page {} overlaps {what}, whose content cannot be removed; the PDF was not redacted",
                page_idx + 1
            )));
        }
        report.removed_text_ops += removed_ops;

        let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&redacted_stream, 6);
        let mut stream_dict = CosDict::new();
        stream_dict.set(b"Length".to_vec(), CosObj::Int(compressed.len() as i64));
        stream_dict.set(b"Filter".to_vec(), CosObj::Name(b"FlateDecode".to_vec()));
        let new_stream_id = container.alloc_object(CosObj::Stream {
            dict: stream_dict,
            data: StreamData::Owned {
                bytes: compressed,
                encoded: true,
            },
        });
        page_dict.set(b"Contents".to_vec(), CosObj::Ref(new_stream_id));

        // 2. Remove intersecting /Annots
        if let Some(annots_obj) = page_dict.get(b"Annots").cloned() {
            let resolved_annots = container.deref(&annots_obj)?;
            if let CosObj::Array(arr) = resolved_annots {
                let mut kept = Vec::with_capacity(arr.len());
                for item in arr {
                    let annot_obj = container.deref(&item)?;
                    let intersects = annot_obj
                        .as_dict()
                        .and_then(|d| d.get_array(b"Rect"))
                        .and_then(parse_pdf_rect)
                        .is_some_and(|r| rects.iter().any(|rb| rects_intersect(r, *rb)));
                    if intersects {
                        report.removed_annots += 1;
                    } else {
                        kept.push(item);
                    }
                }
                if kept.is_empty() {
                    page_dict.remove(b"Annots");
                } else {
                    page_dict.set(b"Annots".to_vec(), CosObj::Array(kept));
                }
            }
        }

        container.set_object(page_id, CosObj::Dict(page_dict));
        report.redacted_pages += 1;
        report.boxes_applied += rects.len();
    }

    // Full rewrite via transform_pages to purge old content streams and optionally metadata.
    let specs: Vec<PageTransformSpec> = (1..=page_count)
        .map(|p| PageTransformSpec {
            page_1based: p,
            rotate_delta_deg: 0,
        })
        .collect();
    let intermediate = container.save(crate::container::SaveMode::FullRewrite)?;
    let out = transform_pages(&intermediate, &specs, opts.strip_metadata)?;
    Ok((out, report))
}

/// Find occurrences of `queries` in the PDF text (using `interpret_page_scene`)
/// and redact their bounding boxes from the PDF content streams.
#[cfg(feature = "interpret")]
pub fn redact_text_queries(
    bytes: &[u8],
    pages_filter: Option<&[usize]>,
    queries: &[&str],
    opts: RedactionOptions,
) -> Result<(Vec<u8>, RedactionReport)> {
    use crate::interpret::interpret_page_scene;

    let mut container = PdfContainer::from_bytes(bytes.to_vec())?;
    let pages = collect_pages(&mut container)?;
    let mut boxes = Vec::new();

    for page_info in &pages {
        let page_1 = page_info.index + 1;
        if let Some(filter) = pages_filter
            && !filter.contains(&page_1)
        {
            continue;
        }
        let scene = interpret_page_scene(&mut container, page_info.index)?;
        let page_text: String = scene.text_index.chars.iter().map(|c| c.ch).collect();
        let char_offsets = char_byte_offsets(&page_text);
        for &query in queries {
            if query.is_empty() {
                continue;
            }
            let mut search_from = 0;
            while let Some(rel) = page_text[search_from..].find(query) {
                let start_byte = search_from + rel;
                let end_byte = start_byte + query.len();
                let start_char = char_offsets.partition_point(|&b| b < start_byte);
                let end_char = char_offsets.partition_point(|&b| b < end_byte);

                let mut union: Option<PdfRect> = None;
                for c in scene.text_index.chars.get(start_char..end_char).unwrap_or_default() {
                    if c.rect_pt.width() <= 0.0 && c.rect_pt.height() <= 0.0 {
                        continue;
                    }
                    union = Some(match union {
                        None => c.rect_pt,
                        Some(u) => PdfRect {
                            x0: u.x0.min(c.rect_pt.x0),
                            y0: u.y0.min(c.rect_pt.y0),
                            x1: u.x1.max(c.rect_pt.x1),
                            y1: u.y1.max(c.rect_pt.y1),
                        },
                    });
                }
                if let Some(r) = union {
                    // Convert from top-down PageScene coords (if y0 < y1, PageScene uses PDF or top-down?)
                    // Note: scene.chars rect_pt is in PDF user-space or top-down depending on interpreter;
                    // let's check both or convert via page_info.crop_box!
                    let pdf_rect = scene_rect_to_pdf_rect(r, page_info);
                    boxes.push(RedactionBox {
                        page_1based: page_1,
                        rect: PdfRect {
                            x0: pdf_rect.x0 - 1.0,
                            y0: pdf_rect.y0 - 1.0,
                            x1: pdf_rect.x1 + 1.0,
                            y1: pdf_rect.y1 + 1.0,
                        },
                    });
                }
                search_from = end_byte;
            }
        }
    }

    redact_boxes(bytes, &boxes, opts)
}

#[cfg(feature = "interpret")]
fn char_byte_offsets(s: &str) -> Vec<usize> {
    s.char_indices().map(|(i, _)| i).collect()
}

#[cfg(feature = "interpret")]
fn scene_rect_to_pdf_rect(r: PdfRect, page_info: &PageInfo) -> PdfRect {
    // PageScene uses top-left origin relative to crop_box (y increases downward):
    // pdf_y = crop_box.y1 - scene_y, pdf_x = crop_box.x0 + scene_x.
    let cb = page_info.crop_box;
    PdfRect {
        x0: cb.x0 + r.x0,
        y0: cb.y1 - r.y1,
        x1: cb.x0 + r.x1,
        y1: cb.y1 - r.y0,
    }
}

fn read_page_contents(container: &mut PdfContainer, page_dict: &CosDict) -> Result<Vec<u8>> {
    let Some(contents_obj) = page_dict.get(b"Contents").cloned() else {
        return Ok(Vec::new());
    };
    let resolved = container.deref(&contents_obj)?;
    match resolved {
        CosObj::Stream { dict, data } => decode_stream_bytes(&dict, &data, container.raw_bytes()),
        CosObj::Array(arr) => {
            let mut combined = Vec::new();
            for item in arr {
                let item_obj = container.deref(&item)?;
                if let CosObj::Stream { dict, data } = item_obj {
                    let part = decode_stream_bytes(&dict, &data, container.raw_bytes())?;
                    if !combined.is_empty() && !combined.ends_with(b"\n") {
                        combined.push(b'\n');
                    }
                    combined.extend_from_slice(&part);
                }
            }
            Ok(combined)
        }
        _ => Ok(Vec::new()),
    }
}

fn parse_pdf_rect(arr: &[CosObj]) -> Option<PdfRect> {
    if arr.len() < 4 {
        return None;
    }
    let x0 = arr[0].as_f64()? as f32;
    let y0 = arr[1].as_f64()? as f32;
    let x1 = arr[2].as_f64()? as f32;
    let y1 = arr[3].as_f64()? as f32;
    Some(PdfRect {
        x0: x0.min(x1),
        y0: y0.min(y1),
        x1: x0.max(x1),
        y1: y0.max(y1),
    })
}

fn rects_intersect(a: PdfRect, b: PdfRect) -> bool {
    a.x0 <= b.x1 && a.x1 >= b.x0 && a.y0 <= b.y1 && a.y1 >= b.y0
}

#[derive(Clone, Copy, Debug)]
struct Matrix([f32; 6]);

impl Matrix {
    fn identity() -> Self {
        Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0])
    }

    fn mul(self, rhs: Self) -> Self {
        let [a1, b1, c1, d1, e1, f1] = self.0;
        let [a2, b2, c2, d2, e2, f2] = rhs.0;
        Self([
            a1 * a2 + b1 * c2,
            a1 * b2 + b1 * d2,
            c1 * a2 + d1 * c2,
            c1 * b2 + d1 * d2,
            e1 * a2 + f1 * c2 + e2,
            e1 * b2 + f1 * d2 + f2,
        ])
    }

    fn transform_point(self, x: f32, y: f32) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }
}

#[derive(Clone, Copy, Debug)]
struct GState {
    ctm: Matrix,
    font_size: f32,
    leading: f32,
    h_scale: f32,
}

impl Default for GState {
    fn default() -> Self {
        Self {
            ctm: Matrix::identity(),
            font_size: 12.0,
            leading: 0.0,
            h_scale: 100.0,
        }
    }
}

struct ContentOp {
    operands: Vec<CosObj>,
    op: Vec<u8>,
}

fn parse_content_ops(stream: &[u8]) -> Vec<ContentOp> {
    let mut ops = Vec::new();
    let mut operands = Vec::new();
    let mut lexer = Lexer::new(stream, 0);

    loop {
        match lexer.next_token() {
            Ok(Token::End) | Err(_) => break,
            Ok(Token::Obj(obj)) => operands.push(obj),
            Ok(Token::Keyword(kw)) => {
                if kw == b"BI" {
                    // Skip inline image until EI
                    let mut pos = lexer.pos;
                    while pos + 2 <= stream.len() {
                        if stream[pos..].starts_with(b"EI")
                            && (pos == 0 || stream[pos - 1].is_ascii_whitespace())
                            && (pos + 2 == stream.len() || stream[pos + 2].is_ascii_whitespace())
                        {
                            pos += 2;
                            break;
                        }
                        pos += 1;
                    }
                    let raw_inline = stream[lexer.pos..pos].to_vec();
                    operands.clear();
                    ops.push(ContentOp {
                        operands: vec![CosObj::Str(CosString::Literal(raw_inline))],
                        op: b"BI_RAW".to_vec(),
                    });
                    lexer = Lexer::new(stream, pos);
                } else {
                    ops.push(ContentOp {
                        operands: std::mem::take(&mut operands),
                        op: kw,
                    });
                }
            }
        }
    }
    ops
}

fn estimate_str_advance(s: &CosString, font_size: f32, h_scale: f32) -> f32 {
    let bytes = s.as_bytes();
    // Conservative glyph count: UTF-16BE / CID 2-byte vs 1-byte
    let glyph_count = if bytes.len() >= 2 && bytes.iter().filter(|&&b| b == 0).count() > bytes.len() / 4 {
        (bytes.len() / 2).max(1)
    } else {
        bytes.len().max(1)
    };
    glyph_count as f32 * font_size * 0.65 * (h_scale / 100.0)
}

fn text_bbox(ctm: Matrix, tm: Matrix, font_size: f32, width: f32) -> PdfRect {
    let m = tm.mul(ctm);
    let corners = [
        m.transform_point(0.0, -0.3 * font_size),
        m.transform_point(width.max(font_size * 0.5), -0.3 * font_size),
        m.transform_point(0.0, 1.0 * font_size),
        m.transform_point(width.max(font_size * 0.5), 1.0 * font_size),
    ];
    let mut x0 = f32::INFINITY;
    let mut y0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    let mut y1 = f32::NEG_INFINITY;
    for (x, y) in corners {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    PdfRect { x0, y0, x1, y1 }
}

/// Where a named XObject of a page is drawn, in its own space (before the CTM of its `Do`).
#[derive(Clone, Copy, Debug)]
enum XObjectArea {
    /// An image fills the unit square.
    Image,
    /// A form is clipped to its `/BBox`, mapped by its `/Matrix`.
    Form { bbox: PdfRect, matrix: Matrix },
}

/// The image and form XObjects in the (inherited) `/Resources` of a page, by name.
fn page_xobject_areas(container: &mut PdfContainer, page_id: ObjectId) -> Result<HashMap<Vec<u8>, XObjectArea>> {
    let mut areas = HashMap::new();
    let Some(resources) = resolve_inherited_resources(container, page_id)? else {
        return Ok(areas);
    };
    let resources = container.deref(&resources)?;
    let Some(xobject) = resources.as_dict().and_then(|d| d.get(b"XObject")).cloned() else {
        return Ok(areas);
    };
    let xobject = container.deref(&xobject)?;
    let Some(entries) = xobject.as_dict() else {
        return Ok(areas);
    };
    for (name, value) in entries.entries() {
        let dict = match container.deref(value)? {
            CosObj::Stream { dict, .. } => dict,
            CosObj::Dict(dict) => dict,
            _ => continue,
        };
        let area = match dict.get_name(b"Subtype") {
            Some(b"Image") => XObjectArea::Image,
            Some(b"Form") => {
                let bbox = dict.get_array(b"BBox").and_then(parse_pdf_rect).unwrap_or(PdfRect {
                    x0: f32::NEG_INFINITY,
                    y0: f32::NEG_INFINITY,
                    x1: f32::INFINITY,
                    y1: f32::INFINITY,
                });
                let matrix = dict
                    .get_array(b"Matrix")
                    .filter(|m| m.len() >= 6)
                    .and_then(|m| {
                        let v: Option<Vec<f32>> = m[..6].iter().map(|o| o.as_f64().map(|f| f as f32)).collect();
                        v.map(|v| Matrix([v[0], v[1], v[2], v[3], v[4], v[5]]))
                    })
                    .unwrap_or_else(Matrix::identity);
                XObjectArea::Form { bbox, matrix }
            }
            _ => continue,
        };
        areas.insert(name.clone(), area);
    }
    Ok(areas)
}

/// The bounding box, in user space, of `rect` mapped by `m`.
fn transformed_bbox(m: Matrix, rect: PdfRect) -> PdfRect {
    if !rect.x0.is_finite() || !rect.y0.is_finite() || !rect.x1.is_finite() || !rect.y1.is_finite() {
        return rect;
    }
    let corners = [
        m.transform_point(rect.x0, rect.y0),
        m.transform_point(rect.x1, rect.y0),
        m.transform_point(rect.x0, rect.y1),
        m.transform_point(rect.x1, rect.y1),
    ];
    let mut out = PdfRect { x0: f32::INFINITY, y0: f32::INFINITY, x1: f32::NEG_INFINITY, y1: f32::NEG_INFINITY };
    for (x, y) in corners {
        out.x0 = out.x0.min(x);
        out.y0 = out.y0.min(y);
        out.x1 = out.x1.max(x);
        out.y1 = out.y1.max(y);
    }
    out
}

const UNIT_SQUARE: PdfRect = PdfRect { x0: 0.0, y0: 0.0, x1: 1.0, y1: 1.0 };

/// The content stream with the text that intersects `rects` taken out, the number of text operators removed, and what intersects `rects` but
/// cannot be taken out (images and form XObjects, inline images).
fn redact_content_stream(
    stream: &[u8],
    rects: &[PdfRect],
    draw_black_box: bool,
    xobjects: &HashMap<Vec<u8>, XObjectArea>,
) -> (Vec<u8>, usize, Vec<String>) {
    let ops = parse_content_ops(stream);
    let mut unremovable = Vec::new();
    let mut out = Vec::with_capacity(stream.len() + rects.len() * 64);
    let mut stack: Vec<GState> = Vec::new();
    let mut gs = GState::default();
    let mut tm = Matrix::identity();
    let mut tlm = Matrix::identity();
    let mut removed_ops = 0usize;

    for item in ops {
        let op = item.op.as_slice();
        if op == b"BI_RAW" {
            if rects.iter().any(|r| rects_intersect(transformed_bbox(gs.ctm, UNIT_SQUARE), *r)) {
                unremovable.push("an inline image".to_string());
            }
            out.extend_from_slice(b"BI");
            if let Some(CosObj::Str(CosString::Literal(raw))) = item.operands.first() {
                out.extend_from_slice(raw);
            }
            out.push(b'\n');
            continue;
        }

        match op {
            b"q" => stack.push(gs),
            b"Q" => {
                if let Some(prev) = stack.pop() {
                    gs = prev;
                }
            }
            b"cm" if item.operands.len() >= 6 => {
                if let (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)) = (
                    item.operands[0].as_f64(),
                    item.operands[1].as_f64(),
                    item.operands[2].as_f64(),
                    item.operands[3].as_f64(),
                    item.operands[4].as_f64(),
                    item.operands[5].as_f64(),
                ) {
                    let m = Matrix([a as f32, b as f32, c as f32, d as f32, e as f32, f as f32]);
                    gs.ctm = m.mul(gs.ctm);
                }
            }
            b"BT" => {
                tm = Matrix::identity();
                tlm = Matrix::identity();
            }
            b"Tm" if item.operands.len() >= 6 => {
                if let (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)) = (
                    item.operands[0].as_f64(),
                    item.operands[1].as_f64(),
                    item.operands[2].as_f64(),
                    item.operands[3].as_f64(),
                    item.operands[4].as_f64(),
                    item.operands[5].as_f64(),
                ) {
                    tm = Matrix([a as f32, b as f32, c as f32, d as f32, e as f32, f as f32]);
                    tlm = tm;
                }
            }
            b"Td" if item.operands.len() >= 2 => {
                if let (Some(tx), Some(ty)) = (item.operands[0].as_f64(), item.operands[1].as_f64()) {
                    let m = Matrix([1.0, 0.0, 0.0, 1.0, tx as f32, ty as f32]);
                    tlm = m.mul(tlm);
                    tm = tlm;
                }
            }
            b"TD" if item.operands.len() >= 2 => {
                if let (Some(tx), Some(ty)) = (item.operands[0].as_f64(), item.operands[1].as_f64()) {
                    gs.leading = -(ty as f32);
                    let m = Matrix([1.0, 0.0, 0.0, 1.0, tx as f32, ty as f32]);
                    tlm = m.mul(tlm);
                    tm = tlm;
                }
            }
            b"T*" => {
                let m = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, -gs.leading]);
                tlm = m.mul(tlm);
                tm = tlm;
            }
            b"Tf" if item.operands.len() >= 2 => {
                if let Some(sz) = item.operands[1].as_f64() {
                    gs.font_size = (sz as f32).abs().max(1.0);
                }
            }
            b"TL" if !item.operands.is_empty() => {
                if let Some(l) = item.operands[0].as_f64() {
                    gs.leading = l as f32;
                }
            }
            b"Tz" if !item.operands.is_empty() => {
                if let Some(z) = item.operands[0].as_f64() {
                    gs.h_scale = z as f32;
                }
            }
            b"Tj" | b"'" | b"\"" => {
                if op == b"'" || op == b"\"" {
                    let m = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, -gs.leading]);
                    tlm = m.mul(tlm);
                    tm = tlm;
                }
                let str_op = item.operands.last().and_then(|o| match o {
                    CosObj::Str(s) => Some(s),
                    _ => None,
                });
                let width = str_op.map_or(gs.font_size, |s| {
                    estimate_str_advance(s, gs.font_size, gs.h_scale)
                });
                let bbox = text_bbox(gs.ctm, tm, gs.font_size, width);
                let hit = rects.iter().any(|r| rects_intersect(bbox, *r));
                // Advance tm
                tm = Matrix([1.0, 0.0, 0.0, 1.0, width, 0.0]).mul(tm);
                if hit {
                    removed_ops += 1;
                    // If `'` or `"`, preserve the line advance via T*
                    if op == b"'" || op == b"\"" {
                        out.extend_from_slice(b"T*\n");
                    }
                    continue;
                }
            }
            b"TJ" => {
                if let Some(CosObj::Array(arr)) = item.operands.first() {
                    let mut kept_arr = Vec::with_capacity(arr.len());
                    let mut local_tm = tm;
                    let mut removed_any = false;
                    for elem in arr {
                        match elem {
                            CosObj::Str(s) => {
                                let w = estimate_str_advance(s, gs.font_size, gs.h_scale);
                                let bbox = text_bbox(gs.ctm, local_tm, gs.font_size, w);
                                local_tm = Matrix([1.0, 0.0, 0.0, 1.0, w, 0.0]).mul(local_tm);
                                if rects.iter().any(|r| rects_intersect(bbox, *r)) {
                                    removed_any = true;
                                    // Replace with equivalent kerning space so following glyphs stay aligned
                                    let kern = -(w / gs.font_size * 1000.0) as i64;
                                    kept_arr.push(CosObj::Int(kern));
                                } else {
                                    kept_arr.push(elem.clone());
                                }
                            }
                            other => {
                                if let Some(n) = other.as_f64() {
                                    let dx = -(n as f32 / 1000.0) * gs.font_size * (gs.h_scale / 100.0);
                                    local_tm = Matrix([1.0, 0.0, 0.0, 1.0, dx, 0.0]).mul(local_tm);
                                }
                                kept_arr.push(other.clone());
                            }
                        }
                    }
                    tm = local_tm;
                    if removed_any {
                        removed_ops += 1;
                        let has_str = kept_arr.iter().any(|o| matches!(o, CosObj::Str(_)));
                        if has_str {
                            write_cos(&CosObj::Array(kept_arr), &[], &mut out);
                            out.extend_from_slice(b" TJ\n");
                        }
                        continue;
                    }
                }
            }
            b"Do" => {
                let name = item.operands.last().and_then(|o| match o {
                    CosObj::Name(n) => Some(n.as_slice()),
                    _ => None,
                });
                if let Some(name) = name
                    && let Some(area) = xobjects.get(name)
                {
                    let (bbox, kind) = match *area {
                        XObjectArea::Image => (transformed_bbox(gs.ctm, UNIT_SQUARE), "image"),
                        XObjectArea::Form { bbox, matrix } => (transformed_bbox(matrix.mul(gs.ctm), bbox), "form XObject"),
                    };
                    if rects.iter().any(|r| rects_intersect(bbox, *r)) {
                        unremovable.push(format!("the {kind} /{}", String::from_utf8_lossy(name)));
                    }
                }
            }
            _ => {}
        }

        for operand in &item.operands {
            write_cos(operand, &[], &mut out);
            out.push(b' ');
        }
        out.extend_from_slice(&item.op);
        out.push(b'\n');
    }

    if draw_black_box {
        use std::io::Write as _;
        for r in rects {
            let w = (r.x1 - r.x0).max(0.5);
            let h = (r.y1 - r.y0).max(0.5);
            let _ = writeln!(out, "q 0 0 0 rg {:.3} {:.3} {:.3} {:.3} re f Q", r.x0, r.y0, w, h);
        }
    }

    (out, removed_ops, unremovable)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_pdf(page_texts: &[&str]) -> Vec<u8> {
        let mut builder = PdfBuilder::new();
        let pages_id = builder.alloc(CosObj::Null);

        let mut font_dict = CosDict::new();
        font_dict.set(b"Type".to_vec(), CosObj::Name(b"Font".to_vec()));
        font_dict.set(b"Subtype".to_vec(), CosObj::Name(b"Type1".to_vec()));
        font_dict.set(b"BaseFont".to_vec(), CosObj::Name(b"Helvetica".to_vec()));
        let font_id = builder.alloc(CosObj::Dict(font_dict));

        let mut f1 = CosDict::new();
        f1.set(b"F1".to_vec(), CosObj::Ref(font_id));
        let mut res = CosDict::new();
        res.set(b"Font".to_vec(), CosObj::Dict(f1));
        let res_id = builder.alloc(CosObj::Dict(res));

        let mut kids = Vec::new();
        for text in page_texts {
            let stream_bytes = format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET\n").into_bytes();
            let mut sdict = CosDict::new();
            sdict.set(b"Length".to_vec(), CosObj::Int(stream_bytes.len() as i64));
            let content_id = builder.alloc(CosObj::Stream {
                dict: sdict,
                data: StreamData::Owned {
                    bytes: stream_bytes,
                    encoded: false,
                },
            });

            let mut pdict = CosDict::new();
            pdict.set(b"Type".to_vec(), CosObj::Name(b"Page".to_vec()));
            pdict.set(b"Parent".to_vec(), CosObj::Ref(pages_id));
            pdict.set(
                b"MediaBox".to_vec(),
                rect_to_cos_array(PdfRect {
                    x0: 0.0,
                    y0: 0.0,
                    x1: 595.0,
                    y1: 842.0,
                }),
            );
            pdict.set(b"Resources".to_vec(), CosObj::Ref(res_id));
            pdict.set(b"Contents".to_vec(), CosObj::Ref(content_id));
            let pid = builder.alloc(CosObj::Dict(pdict));
            kids.push(CosObj::Ref(pid));
        }

        let mut pages_dict = CosDict::new();
        pages_dict.set(b"Type".to_vec(), CosObj::Name(b"Pages".to_vec()));
        pages_dict.set(b"Count".to_vec(), CosObj::Int(kids.len() as i64));
        pages_dict.set(b"Kids".to_vec(), CosObj::Array(kids));
        builder.set(pages_id, CosObj::Dict(pages_dict));

        let mut catalog = CosDict::new();
        catalog.set(b"Type".to_vec(), CosObj::Name(b"Catalog".to_vec()));
        catalog.set(b"Pages".to_vec(), CosObj::Ref(pages_id));
        let root_id = builder.alloc(CosObj::Dict(catalog));

        let mut info = CosDict::new();
        info.set(
            b"Author".to_vec(),
            CosObj::Str(CosString::Literal(b"MunicipalClerk".to_vec())),
        );
        let info_id = builder.alloc(CosObj::Dict(info));

        builder.finish(root_id, Some(info_id))
    }

    #[test]
    fn merge_split_reorder_rotate_and_purge_deleted_pages() {
        let pdf_a = make_test_pdf(&["PageA1", "SECRET_A2"]);
        let pdf_b = make_test_pdf(&["PageB1"]);

        let merged = merge_pdfs(&[&pdf_a, &pdf_b]).unwrap();
        let mut c = PdfContainer::from_bytes(merged.clone()).unwrap();
        let pages = collect_pages(&mut c).unwrap();
        assert_eq!(pages.len(), 3);

        // Keep page 3 rotated 90 deg and page 1, dropping page 2 (SECRET_A2)
        let transformed = transform_pages(
            &merged,
            &[
                PageTransformSpec {
                    page_1based: 3,
                    rotate_delta_deg: 90,
                },
                PageTransformSpec {
                    page_1based: 1,
                    rotate_delta_deg: 0,
                },
            ],
            true,
        )
        .unwrap();

        let mut c2 = PdfContainer::from_bytes(transformed.clone()).unwrap();
        let pages2 = collect_pages(&mut c2).unwrap();
        assert_eq!(pages2.len(), 2);
        assert_eq!(pages2[0].rotate, 90);
        assert_eq!(pages2[1].rotate, 0);
        // Deleted page's text must not exist anywhere in the output bytes
        assert!(!transformed.windows(b"SECRET_A2".len()).any(|w| w == b"SECRET_A2"));

        let splits = split_pdf(&merged, &[vec![1], vec![2, 3]], true).unwrap();
        assert_eq!(splits.len(), 2);
        assert_eq!(collect_pages(&mut PdfContainer::from_bytes(splits[0].clone()).unwrap()).unwrap().len(), 1);
        assert_eq!(collect_pages(&mut PdfContainer::from_bytes(splits[1].clone()).unwrap()).unwrap().len(), 2);
    }

    #[test]
    fn redact_boxes_removes_text_and_metadata() {
        let pdf = make_test_pdf(&["MyNumber: 1234-5678-9012"]);
        let (redacted, report) = redact_boxes(
            &pdf,
            &[RedactionBox {
                page_1based: 1,
                rect: PdfRect {
                    x0: 70.0,
                    y0: 715.0,
                    x1: 250.0,
                    y1: 735.0,
                },
            }],
            RedactionOptions::default(),
        )
        .unwrap();

        assert_eq!(report.redacted_pages, 1);
        assert_eq!(report.removed_text_ops, 1);

        let mut c = PdfContainer::from_bytes(redacted).unwrap();
        let pages = collect_pages(&mut c).unwrap();
        assert_eq!(pages.len(), 1);
        let pdict = c.resolve(pages[0].object_id).unwrap();
        let content = read_page_contents(&mut c, pdict.as_dict().unwrap()).unwrap();
        let text = String::from_utf8_lossy(&content);
        assert!(!text.contains("1234-5678-9012"), "redacted text leaked: {text}");
        assert!(text.contains("0 0 0 rg"), "missing black redaction box");
        // /Info stripped
        assert!(c.revisions()[c.latest_revision_index()].trailer.get(b"Info").is_none());
    }

    /// A one-page PDF whose text is in a form XObject (/Fm1 at 72,700, 300x40) and that draws an image (/Im1 at 300,100, 100x50).
    fn make_xobject_pdf() -> Vec<u8> {
        let mut builder = PdfBuilder::new();
        let pages_id = builder.alloc(CosObj::Null);

        let mut font_dict = CosDict::new();
        font_dict.set(b"Type".to_vec(), CosObj::Name(b"Font".to_vec()));
        font_dict.set(b"Subtype".to_vec(), CosObj::Name(b"Type1".to_vec()));
        font_dict.set(b"BaseFont".to_vec(), CosObj::Name(b"Helvetica".to_vec()));
        let font_id = builder.alloc(CosObj::Dict(font_dict));
        let mut fonts = CosDict::new();
        fonts.set(b"F1".to_vec(), CosObj::Ref(font_id));
        let mut form_res = CosDict::new();
        form_res.set(b"Font".to_vec(), CosObj::Dict(fonts));

        let form_bytes = b"BT /F1 12 Tf 0 20 Td (SECRET-IN-FORM) Tj ET\n".to_vec();
        let mut form = CosDict::new();
        form.set(b"Type".to_vec(), CosObj::Name(b"XObject".to_vec()));
        form.set(b"Subtype".to_vec(), CosObj::Name(b"Form".to_vec()));
        form.set(b"BBox".to_vec(), rect_to_cos_array(PdfRect { x0: 0.0, y0: 0.0, x1: 300.0, y1: 40.0 }));
        form.set(b"Resources".to_vec(), CosObj::Dict(form_res));
        form.set(b"Length".to_vec(), CosObj::Int(form_bytes.len() as i64));
        let form_id = builder.alloc(CosObj::Stream { dict: form, data: StreamData::Owned { bytes: form_bytes, encoded: false } });

        let mut image = CosDict::new();
        image.set(b"Type".to_vec(), CosObj::Name(b"XObject".to_vec()));
        image.set(b"Subtype".to_vec(), CosObj::Name(b"Image".to_vec()));
        image.set(b"Width".to_vec(), CosObj::Int(1));
        image.set(b"Height".to_vec(), CosObj::Int(1));
        image.set(b"ColorSpace".to_vec(), CosObj::Name(b"DeviceGray".to_vec()));
        image.set(b"BitsPerComponent".to_vec(), CosObj::Int(8));
        image.set(b"Length".to_vec(), CosObj::Int(1));
        let image_id = builder.alloc(CosObj::Stream { dict: image, data: StreamData::Owned { bytes: vec![0x80], encoded: false } });

        let mut xobjects = CosDict::new();
        xobjects.set(b"Fm1".to_vec(), CosObj::Ref(form_id));
        xobjects.set(b"Im1".to_vec(), CosObj::Ref(image_id));
        let mut res = CosDict::new();
        res.set(b"XObject".to_vec(), CosObj::Dict(xobjects));

        let content = b"q 1 0 0 1 72 700 cm /Fm1 Do Q\nq 100 0 0 50 300 100 cm /Im1 Do Q\n".to_vec();
        let mut sdict = CosDict::new();
        sdict.set(b"Length".to_vec(), CosObj::Int(content.len() as i64));
        let content_id = builder.alloc(CosObj::Stream { dict: sdict, data: StreamData::Owned { bytes: content, encoded: false } });

        let mut pdict = CosDict::new();
        pdict.set(b"Type".to_vec(), CosObj::Name(b"Page".to_vec()));
        pdict.set(b"Parent".to_vec(), CosObj::Ref(pages_id));
        pdict.set(b"MediaBox".to_vec(), rect_to_cos_array(PdfRect { x0: 0.0, y0: 0.0, x1: 595.0, y1: 842.0 }));
        pdict.set(b"Resources".to_vec(), CosObj::Dict(res));
        pdict.set(b"Contents".to_vec(), CosObj::Ref(content_id));
        let pid = builder.alloc(CosObj::Dict(pdict));

        let mut pages_dict = CosDict::new();
        pages_dict.set(b"Type".to_vec(), CosObj::Name(b"Pages".to_vec()));
        pages_dict.set(b"Count".to_vec(), CosObj::Int(1));
        pages_dict.set(b"Kids".to_vec(), CosObj::Array(vec![CosObj::Ref(pid)]));
        builder.set(pages_id, CosObj::Dict(pages_dict));

        let mut catalog = CosDict::new();
        catalog.set(b"Type".to_vec(), CosObj::Name(b"Catalog".to_vec()));
        catalog.set(b"Pages".to_vec(), CosObj::Ref(pages_id));
        let root_id = builder.alloc(CosObj::Dict(catalog));
        builder.finish(root_id, None)
    }

    fn redact_one(pdf: &[u8], rect: PdfRect) -> Result<(Vec<u8>, RedactionReport)> {
        redact_boxes(pdf, &[RedactionBox { page_1based: 1, rect }], RedactionOptions::default())
    }

    #[test]
    fn redact_boxes_refuses_to_cover_form_xobject_text_or_images() {
        let pdf = make_xobject_pdf();

        // Over the text drawn by the form XObject: the text would stay in the form's stream under the black box.
        let err = redact_one(&pdf, PdfRect { x0: 70.0, y0: 715.0, x1: 250.0, y1: 735.0 }).unwrap_err();
        assert!(err.to_string().contains("form XObject /Fm1"), "{err}");

        // Over the image: its pixels would stay in the file under the black box.
        let err = redact_one(&pdf, PdfRect { x0: 320.0, y0: 110.0, x1: 340.0, y1: 120.0 }).unwrap_err();
        assert!(err.to_string().contains("image /Im1"), "{err}");

        // Elsewhere on the page the redaction still goes through.
        let (_, report) = redact_one(&pdf, PdfRect { x0: 70.0, y0: 400.0, x1: 250.0, y1: 420.0 }).unwrap();
        assert_eq!(report.redacted_pages, 1);
    }

    #[test]
    fn redact_boxes_refuses_to_cover_inline_images() {
        let mut builder_pdf = make_test_pdf(&["x"]);
        // Swap the page content for an inline image drawn at 100,100 (50x50).
        let mut c = PdfContainer::from_bytes(builder_pdf.clone()).unwrap();
        let pages = collect_pages(&mut c).unwrap();
        let mut pdict = c.resolve(pages[0].object_id).unwrap().as_dict().cloned().unwrap();
        let content = b"q 50 0 0 50 100 100 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \x80 EI Q\n".to_vec();
        let mut sdict = CosDict::new();
        sdict.set(b"Length".to_vec(), CosObj::Int(content.len() as i64));
        let id = c.alloc_object(CosObj::Stream { dict: sdict, data: StreamData::Owned { bytes: content, encoded: false } });
        pdict.set(b"Contents".to_vec(), CosObj::Ref(id));
        c.set_object(pages[0].object_id, CosObj::Dict(pdict));
        builder_pdf = c.save(crate::container::SaveMode::FullRewrite).unwrap();

        let err = redact_one(&builder_pdf, PdfRect { x0: 110.0, y0: 110.0, x1: 120.0, y1: 120.0 }).unwrap_err();
        assert!(err.to_string().contains("inline image"), "{err}");
        assert!(redact_one(&builder_pdf, PdfRect { x0: 300.0, y0: 300.0, x1: 320.0, y1: 320.0 }).is_ok());
    }

    #[cfg(feature = "interpret")]
    #[test]
    fn redact_text_queries_removes_matched_text_via_scene() {
        let pdf = make_test_pdf(&["PublicHeader", "SecretToken123"]);
        let (redacted, report) = redact_text_queries(
            &pdf,
            Some(&[2]),
            &["SecretToken123"],
            RedactionOptions::default(),
        )
        .unwrap();
        assert_eq!(report.redacted_pages, 1);
        assert_eq!(report.removed_text_ops, 1);
        assert!(!redacted.windows(b"SecretToken123".len()).any(|w| w == b"SecretToken123"));
        assert!(redacted.windows(b"PublicHeader".len()).any(|w| w == b"PublicHeader"));
    }

    #[test]
    fn apply_watermark_stamps_all_pages_and_roundtrips_with_aes256_encryption() {
        let pdf = make_test_pdf(&["PageOneBody", "PageTwoBody"]);
        let (stamped, report) = apply_watermark(
            &pdf,
            &WatermarkOptions {
                text: "CONFIDENTIAL - Acme Corp".to_string(),
                subtitle: Some("2026-12-06 | DIST-1A2B3C4D5E6F".to_string()),
                forensic_id: Some("DIST-1A2B3C4D5E6F".to_string()),
                recipient_label: Some("株式会社アクメ".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(report.stamped_pages, 2);
        assert_eq!(report.forensic_id.as_deref(), Some("DIST-1A2B3C4D5E6F"));
        assert!(stamped.windows(b"/GS_SoraneWM".len()).any(|w| w == b"/GS_SoraneWM"));
        assert!(stamped.windows(b"/F_SoraneWM".len()).any(|w| w == b"/F_SoraneWM"));
        assert!(stamped.windows(b"/SoraneDistributionID".len()).any(|w| w == b"/SoraneDistributionID"));

        // Verify pages and original text survive intact and encrypt cleanly with AES-256 R=6.
        let mut c = PdfContainer::from_bytes(stamped.clone()).unwrap();
        let pages = collect_pages(&mut c).unwrap();
        assert_eq!(pages.len(), 2);

        let mut seed = 0x1122_3344_5566_7788u64;
        let encrypted = PdfContainer::encrypt_bytes_aes256(
            stamped,
            "K7mP-9xRq-4vTn-2wZb-8cYf-6hJd",
            None,
            crate::Permissions::RESTRICTED,
            true,
            &mut |buf| {
                for b in buf.iter_mut() {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    *b = (seed >> 56) as u8;
                }
            },
        )
        .unwrap();
        let mut reopened =
            PdfContainer::from_bytes_with_password(encrypted, "K7mP-9xRq-4vTn-2wZb-8cYf-6hJd")
                .unwrap();
        assert_eq!(collect_pages(&mut reopened).unwrap().len(), 2);
    }
}

/// Stamp a semi-transparent diagonal forensic watermark onto every page of a PDF.
///
/// Existing page content streams are preserved losslessly; the watermark is appended
/// inside an isolated `q ... Q` graphics-state block using a dedicated `/F_SoraneWM`
/// Type1 Helvetica font and `/GS_SoraneWM` ExtGState opacity dictionary.
pub fn apply_watermark(bytes: &[u8], opts: &WatermarkOptions) -> Result<(Vec<u8>, WatermarkReport)> {
    let mut container = PdfContainer::from_bytes(bytes.to_vec())?;
    let pages = collect_pages(&mut container)?;
    if pages.is_empty() {
        return Err(Error::new("PDF contains no pages"));
    }

    let opacity = opts.opacity.clamp(0.05, 0.85);
    let font_size = opts.font_size_pt.clamp(8.0, 96.0);
    let sub_font_size = (font_size * 0.55).clamp(7.0, 48.0);
    let angle_rad = opts.angle_deg.to_radians();
    let cos_a = angle_rad.cos();
    let sin_a = angle_rad.sin();

    // Standard PDF Type1 Helvetica supports ASCII printable bytes reliably across all viewers.
    // Preserve full UTF-8 in `/Info` metadata while keeping visual stream clean ASCII.
    let primary_visual = sanitize_pdf_ascii(&opts.text, opts.forensic_id.as_deref());
    let subtitle_visual = opts
        .subtitle
        .as_deref()
        .map(|s| sanitize_pdf_ascii(s, None))
        .filter(|s| !s.is_empty());

    // Allocate shared watermark font and ExtGState objects once.
    let mut font_dict = CosDict::new();
    font_dict.set(b"Type".to_vec(), CosObj::Name(b"Font".to_vec()));
    font_dict.set(b"Subtype".to_vec(), CosObj::Name(b"Type1".to_vec()));
    font_dict.set(b"BaseFont".to_vec(), CosObj::Name(b"Helvetica-Bold".to_vec()));
    let font_id = container.alloc_object(CosObj::Dict(font_dict));

    let mut gs_dict = CosDict::new();
    gs_dict.set(b"Type".to_vec(), CosObj::Name(b"ExtGState".to_vec()));
    gs_dict.set(b"ca".to_vec(), CosObj::Real(f64::from(opacity)));
    gs_dict.set(b"CA".to_vec(), CosObj::Real(f64::from(opacity)));
    let gs_id = container.alloc_object(CosObj::Dict(gs_dict));

    for page_info in &pages {
        let page_id = page_info.object_id;
        let page_obj = container.resolve(page_id)?;
        let mut page_dict = page_obj
            .as_dict()
            .cloned()
            .ok_or_else(|| Error::new("page is not a dictionary"))?;

        // Resolve existing /Resources into a fresh owned dict so shared parent resources are untouched.
        let mut res_dict = match page_dict.get(b"Resources").cloned() {
            Some(obj) => container
                .deref(&obj)
                .ok()
                .and_then(|o| o.as_dict().cloned())
                .unwrap_or_default(),
            None => CosDict::new(),
        };

        let mut fonts = match res_dict.get(b"Font").cloned() {
            Some(obj) => container
                .deref(&obj)
                .ok()
                .and_then(|o| o.as_dict().cloned())
                .unwrap_or_default(),
            None => CosDict::new(),
        };
        fonts.set(b"F_SoraneWM".to_vec(), CosObj::Ref(font_id));
        res_dict.set(b"Font".to_vec(), CosObj::Dict(fonts));

        let mut ext_gstates = match res_dict.get(b"ExtGState").cloned() {
            Some(obj) => container
                .deref(&obj)
                .ok()
                .and_then(|o| o.as_dict().cloned())
                .unwrap_or_default(),
            None => CosDict::new(),
        };
        ext_gstates.set(b"GS_SoraneWM".to_vec(), CosObj::Ref(gs_id));
        res_dict.set(b"ExtGState".to_vec(), CosObj::Dict(ext_gstates));
        page_dict.set(b"Resources".to_vec(), CosObj::Dict(res_dict));

        // Build centered diagonal watermark stream for this page's crop box.
        let cb = page_info.crop_box;
        let cx = (cb.x0 + cb.x1) * 0.5;
        let cy = (cb.y0 + cb.y1) * 0.5;
        let est_primary_w = (primary_visual.len() as f32) * font_size * 0.52;
        let dx1 = -est_primary_w * 0.5;

        let mut wm_ops = String::new();
        if let Some(ref fid) = opts.forensic_id {
            let safe_fid = sanitize_pdf_ascii(fid, None);
            wm_ops.push_str(&format!("% sorane-forensic-id:{safe_fid}\n"));
        }
        wm_ops.push_str("q\n");
        wm_ops.push_str("/GS_SoraneWM gs\n");
        wm_ops.push_str("0.45 0.45 0.45 rg\n");
        wm_ops.push_str(&format!(
            "{cos_a:.4} {sin_a:.4} {:.4} {cos_a:.4} {cx:.2} {cy:.2} cm\n",
            -sin_a
        ));
        wm_ops.push_str(&format!(
            "BT /F_SoraneWM {font_size:.1} Tf {dx1:.2} 0 Td ({}) Tj ET\n",
            escape_pdf_literal(&primary_visual)
        ));
        if let Some(ref sub) = subtitle_visual {
            let est_sub_w = (sub.len() as f32) * sub_font_size * 0.52;
            let dx2 = -est_sub_w * 0.5;
            let dy2 = -(font_size * 1.25);
            wm_ops.push_str(&format!(
                "BT /F_SoraneWM {sub_font_size:.1} Tf {dx2:.2} {dy2:.2} Td ({}) Tj ET\n",
                escape_pdf_literal(sub)
            ));
        }
        wm_ops.push_str("Q\n");

        let compressed = miniz_oxide::deflate::compress_to_vec_zlib(wm_ops.as_bytes(), 6);
        let mut sdict = CosDict::new();
        sdict.set(b"Length".to_vec(), CosObj::Int(compressed.len() as i64));
        sdict.set(b"Filter".to_vec(), CosObj::Name(b"FlateDecode".to_vec()));
        let wm_stream_id = container.alloc_object(CosObj::Stream {
            dict: sdict,
            data: StreamData::Owned {
                bytes: compressed,
                encoded: true,
            },
        });

        // Wrap existing /Contents with an isolating `q` before and `Q` after so any
        // unclosed graphics state in the source page cannot skew the watermark.
        let mut prefix_dict = CosDict::new();
        prefix_dict.set(b"Length".to_vec(), CosObj::Int(2));
        let prefix_id = container.alloc_object(CosObj::Stream {
            dict: prefix_dict,
            data: StreamData::Owned {
                bytes: b"q\n".to_vec(),
                encoded: false,
            },
        });
        let mut suffix_dict = CosDict::new();
        suffix_dict.set(b"Length".to_vec(), CosObj::Int(2));
        let suffix_id = container.alloc_object(CosObj::Stream {
            dict: suffix_dict,
            data: StreamData::Owned {
                bytes: b"\nQ".to_vec(),
                encoded: false,
            },
        });

        let mut content_refs = vec![CosObj::Ref(prefix_id)];
        if let Some(existing) = page_dict.get(b"Contents").cloned() {
            match existing {
                CosObj::Ref(r) => {
                    let resolved = container.resolve(r)?;
                    if let CosObj::Array(arr) = resolved {
                        content_refs.extend(arr);
                    } else {
                        content_refs.push(CosObj::Ref(r));
                    }
                }
                CosObj::Array(arr) => content_refs.extend(arr),
                _ => {}
            }
        }
        content_refs.push(CosObj::Ref(suffix_id));
        content_refs.push(CosObj::Ref(wm_stream_id));
        page_dict.set(b"Contents".to_vec(), CosObj::Array(content_refs));

        container.set_object(page_id, CosObj::Dict(page_dict));
    }

    // Record forensic ID / recipient label in `/Info` if provided.
    let stamped_bytes = container.save(crate::container::SaveMode::FullRewrite)?;
    let final_bytes = if opts.strip_existing_metadata
        || opts.forensic_id.is_some()
        || opts.recipient_label.is_some()
    {
        attach_forensic_info(&stamped_bytes, opts)?
    } else {
        stamped_bytes
    };

    Ok((
        final_bytes,
        WatermarkReport {
            stamped_pages: pages.len(),
            rendered_text: primary_visual,
            forensic_id: opts.forensic_id.clone(),
        },
    ))
}

fn attach_forensic_info(bytes: &[u8], opts: &WatermarkOptions) -> Result<Vec<u8>> {
    let mut container = PdfContainer::from_bytes(bytes.to_vec())?;
    let latest_trailer = container.revisions()[container.latest_revision_index()]
        .trailer
        .clone();

    let mut info_dict = if opts.strip_existing_metadata {
        CosDict::new()
    } else {
        match latest_trailer.get(b"Info").cloned() {
            Some(obj) => container
                .deref(&obj)
                .ok()
                .and_then(|o| o.as_dict().cloned())
                .unwrap_or_default(),
            None => CosDict::new(),
        }
    };

    if let Some(ref fid) = opts.forensic_id {
        info_dict.set(
            b"SoraneDistributionID".to_vec(),
            CosObj::Str(encode_pdf_text_string(fid)),
        );
    }
    if let Some(ref recip) = opts.recipient_label {
        info_dict.set(
            b"SoraneRecipient".to_vec(),
            CosObj::Str(encode_pdf_text_string(recip)),
        );
    }

    // Use PdfBuilder-style clean rewrite via transform_pages when stripping, then attach /Info.
    let page_count = collect_pages(&mut container)?.len();
    let specs: Vec<PageTransformSpec> = (1..=page_count)
        .map(|p| PageTransformSpec {
            page_1based: p,
            rotate_delta_deg: 0,
        })
        .collect();
    let base = if opts.strip_existing_metadata {
        transform_pages(bytes, &specs, true)?
    } else {
        bytes.to_vec()
    };

    if info_dict.entries().is_empty() {
        return Ok(base);
    }

    let mut c2 = PdfContainer::from_bytes(base)?;
    let pages2 = collect_pages(&mut c2)?;
    let mut builder = PdfBuilder::new();
    let mut id_map = HashMap::new();
    let pages_id = builder.alloc(CosObj::Null);
    let mut new_kids = Vec::with_capacity(pages2.len());
    for page in &pages2 {
        let new_pid = builder.clone_object(&mut c2, page.object_id, &mut id_map, true)?;
        if let Some(CosObj::Dict(d)) = builder.objects.get_mut(&new_pid) {
            d.set(b"Parent".to_vec(), CosObj::Ref(pages_id));
        }
        new_kids.push(CosObj::Ref(new_pid));
    }
    let mut pages_dict = CosDict::new();
    pages_dict.set(b"Type".to_vec(), CosObj::Name(b"Pages".to_vec()));
    pages_dict.set(b"Count".to_vec(), CosObj::Int(new_kids.len() as i64));
    pages_dict.set(b"Kids".to_vec(), CosObj::Array(new_kids));
    builder.set(pages_id, CosObj::Dict(pages_dict));

    let mut catalog = CosDict::new();
    catalog.set(b"Type".to_vec(), CosObj::Name(b"Catalog".to_vec()));
    catalog.set(b"Pages".to_vec(), CosObj::Ref(pages_id));
    let root_id = builder.alloc(CosObj::Dict(catalog));
    let info_id = builder.alloc(CosObj::Dict(info_dict));
    Ok(builder.finish(root_id, Some(info_id)))
}

fn encode_pdf_text_string(s: &str) -> CosString {
    if s.is_ascii() {
        CosString::Literal(s.as_bytes().to_vec())
    } else {
        let mut bytes = vec![0xFE, 0xFF];
        for unit in s.encode_utf16() {
            bytes.extend_from_slice(&unit.to_be_bytes());
        }
        CosString::Hex(bytes)
    }
}

fn sanitize_pdf_ascii(input: &str, fallback_id: Option<&str>) -> String {
    let cleaned: String = input
        .chars()
        .map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if !cleaned.is_empty() {
        cleaned
    } else if let Some(fid) = fallback_id {
        let fid_clean: String = fid.chars().filter(|c| c.is_ascii_graphic()).collect();
        format!("CONFIDENTIAL {fid_clean}")
    } else {
        "CONFIDENTIAL".to_string()
    }
}

fn escape_pdf_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            _ => out.push(c),
        }
    }
    out
}

const CLASSIFICATION_STREAM_MARKER: &[u8] = b"% sorane-classification-label";

/// Options for idempotently writing classification `/Info` metadata and optional
/// top/bottom visual classification banners onto every page of a PDF.
#[derive(Clone, Debug)]
pub struct ClassificationBannerOptions {
    /// Optional top banner text (ASCII-sanitized for PDF Type1 Helvetica-Bold).
    pub header_text: Option<String>,
    /// Optional bottom banner text (ASCII-sanitized for PDF Type1 Helvetica-Bold).
    pub footer_text: Option<String>,
    /// RGB color in `[0.0, 1.0]` used for the badge/banner bar and text.
    pub rgb: [f32; 3],
    /// Banner font size in PDF points (default `8.5`).
    pub font_size_pt: f32,
    /// Full Unicode `/Info` metadata entries (encoded as UTF-16BE when non-ASCII).
    pub info_entries: Vec<(String, String)>,
    /// `/Info` keys to remove before writing `info_entries` (used when clearing stale fields).
    pub remove_info_keys: Vec<String>,
}

impl Default for ClassificationBannerOptions {
    fn default() -> Self {
        Self {
            header_text: None,
            footer_text: None,
            rgb: [0.76, 0.25, 0.05],
            font_size_pt: 8.5,
            info_entries: Vec::new(),
            remove_info_keys: Vec::new(),
        }
    }
}

/// Summary returned by [`apply_classification_banner`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassificationBannerReport {
    pub stamped_pages: usize,
    pub replaced_existing: bool,
    pub header_rendered: Option<String>,
    pub footer_rendered: Option<String>,
}

fn is_classification_banner_stream(container: &mut PdfContainer, obj: &CosObj) -> bool {
    let CosObj::Ref(id) = obj else {
        return false;
    };
    let Ok(CosObj::Stream { dict, data }) = container.resolve(*id) else {
        return false;
    };
    let Ok(decoded) = container.decode_stream(&dict, &data) else {
        return false;
    };
    decoded.starts_with(CLASSIFICATION_STREAM_MARKER)
}

/// Idempotently write classification `/Info` metadata and optional top/bottom visual
/// banners on every page of a PDF. Re-applying replaces any previous
/// `% sorane-classification-label` stream instead of stacking duplicate banners.
pub fn apply_classification_banner(
    bytes: &[u8],
    opts: &ClassificationBannerOptions,
) -> Result<(Vec<u8>, ClassificationBannerReport)> {
    let mut container = PdfContainer::from_bytes(bytes.to_vec())?;
    let pages = collect_pages(&mut container)?;
    if pages.is_empty() {
        return Err(Error::new("PDF contains no pages"));
    }

    let font_size = opts.font_size_pt.clamp(6.0, 20.0);
    let r = opts.rgb[0].clamp(0.0, 1.0);
    let g = opts.rgb[1].clamp(0.0, 1.0);
    let b = opts.rgb[2].clamp(0.0, 1.0);

    let header_visual = opts
        .header_text
        .as_deref()
        .map(|s| sanitize_pdf_ascii_opt(s))
        .filter(|s| !s.is_empty());
    let footer_visual = opts
        .footer_text
        .as_deref()
        .map(|s| sanitize_pdf_ascii_opt(s))
        .filter(|s| !s.is_empty());

    let needs_visual = header_visual.is_some() || footer_visual.is_some();
    let font_id = if needs_visual {
        let mut font_dict = CosDict::new();
        font_dict.set(b"Type".to_vec(), CosObj::Name(b"Font".to_vec()));
        font_dict.set(b"Subtype".to_vec(), CosObj::Name(b"Type1".to_vec()));
        font_dict.set(b"BaseFont".to_vec(), CosObj::Name(b"Helvetica-Bold".to_vec()));
        Some(container.alloc_object(CosObj::Dict(font_dict)))
    } else {
        None
    };

    let mut replaced_existing = false;
    let mut stamped_pages = 0usize;

    for page_info in &pages {
        let page_id = page_info.object_id;
        let page_obj = container.resolve(page_id)?;
        let mut page_dict = page_obj
            .as_dict()
            .cloned()
            .ok_or_else(|| Error::new("page is not a dictionary"))?;

        let mut existing_refs = Vec::new();
        if let Some(existing) = page_dict.get(b"Contents").cloned() {
            match existing {
                CosObj::Ref(ref_id) => {
                    let resolved = container.resolve(ref_id)?;
                    if let CosObj::Array(arr) = resolved {
                        existing_refs.extend(arr);
                    } else {
                        existing_refs.push(CosObj::Ref(ref_id));
                    }
                }
                CosObj::Array(arr) => existing_refs.extend(arr),
                _ => {}
            }
        }

        let mut kept_refs = Vec::with_capacity(existing_refs.len());
        for item in existing_refs {
            if is_classification_banner_stream(&mut container, &item) {
                replaced_existing = true;
            } else {
                kept_refs.push(item);
            }
        }

        if let Some(fid) = font_id {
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
            let mut fonts = match res_dict.get(b"Font").cloned() {
                Some(obj) => container
                    .deref(&obj)
                    .ok()
                    .and_then(|o| o.as_dict().cloned())
                    .unwrap_or_default(),
                None => CosDict::new(),
            };
            fonts.set(b"F_SoraneCL".to_vec(), CosObj::Ref(fid));
            res_dict.set(b"Font".to_vec(), CosObj::Dict(fonts));
            // Drop any previous Form XObject overlay resource when switching to Type1 banner.
            if let Some(xobj) = res_dict.get(b"XObject").cloned()
                && let Some(mut xobjs) = container
                    .deref(&xobj)
                    .ok()
                    .and_then(|o| o.as_dict().cloned())
                && xobjs.remove(b"XO_SoraneCL").is_some()
            {
                if xobjs.entries().is_empty() {
                    res_dict.remove(b"XObject");
                } else {
                    res_dict.set(b"XObject".to_vec(), CosObj::Dict(xobjs));
                }
            }
            page_dict.set(b"Resources".to_vec(), CosObj::Dict(res_dict));

            let cb = page_info.crop_box;
            let page_w = (cb.x1 - cb.x0).max(100.0);
            let mut ops = String::from("% sorane-classification-label\nq\n");

            if let Some(ref hdr) = header_visual {
                let est_w = ((hdr.len() as f32) * font_size * 0.56).min(page_w - 36.0);
                let pill_w = (est_w + 16.0).min(page_w - 24.0);
                let pill_h = font_size + 7.0;
                let pill_x = cb.x1 - pill_w - 14.0;
                let pill_y = cb.y1 - pill_h - 8.0;
                ops.push_str(&format!(
                    "{r:.3} {g:.3} {b:.3} rg {pill_x:.2} {pill_y:.2} {pill_w:.2} {pill_h:.2} re f\n"
                ));
                let tx = pill_x + 8.0;
                let ty = pill_y + 4.0;
                ops.push_str(&format!(
                    "1 1 1 rg BT /F_SoraneCL {font_size:.1} Tf {tx:.2} {ty:.2} Td ({}) Tj ET\n",
                    escape_pdf_literal(hdr)
                ));
            }
            if let Some(ref ftr) = footer_visual {
                let est_w = ((ftr.len() as f32) * font_size * 0.54).min(page_w - 28.0);
                let tx = (cb.x0 + (page_w - est_w) * 0.5).max(cb.x0 + 14.0);
                let ty = cb.y0 + 10.0;
                ops.push_str(&format!(
                    "{r:.3} {g:.3} {b:.3} rg BT /F_SoraneCL {font_size:.1} Tf {tx:.2} {ty:.2} Td ({}) Tj ET\n",
                    escape_pdf_literal(ftr)
                ));
            }
            ops.push_str("Q\n");

            let compressed = miniz_oxide::deflate::compress_to_vec_zlib(ops.as_bytes(), 6);
            let mut sdict = CosDict::new();
            sdict.set(b"Length".to_vec(), CosObj::Int(compressed.len() as i64));
            sdict.set(b"Filter".to_vec(), CosObj::Name(b"FlateDecode".to_vec()));
            let banner_stream_id = container.alloc_object(CosObj::Stream {
                dict: sdict,
                data: StreamData::Owned {
                    bytes: compressed,
                    encoded: true,
                },
            });

            if !kept_refs.is_empty() {
                let mut prefix_dict = CosDict::new();
                prefix_dict.set(b"Length".to_vec(), CosObj::Int(2));
                let prefix_id = container.alloc_object(CosObj::Stream {
                    dict: prefix_dict,
                    data: StreamData::Owned {
                        bytes: b"q\n".to_vec(),
                        encoded: false,
                    },
                });
                let mut suffix_dict = CosDict::new();
                suffix_dict.set(b"Length".to_vec(), CosObj::Int(2));
                let suffix_id = container.alloc_object(CosObj::Stream {
                    dict: suffix_dict,
                    data: StreamData::Owned {
                        bytes: b"\nQ".to_vec(),
                        encoded: false,
                    },
                });
                let mut wrapped = Vec::with_capacity(kept_refs.len() + 3);
                wrapped.push(CosObj::Ref(prefix_id));
                wrapped.extend(kept_refs);
                wrapped.push(CosObj::Ref(suffix_id));
                wrapped.push(CosObj::Ref(banner_stream_id));
                page_dict.set(b"Contents".to_vec(), CosObj::Array(wrapped));
            } else {
                page_dict.set(b"Contents".to_vec(), CosObj::Array(vec![CosObj::Ref(banner_stream_id)]));
            }
            stamped_pages += 1;
            container.set_object(page_id, CosObj::Dict(page_dict));
        } else if replaced_existing {
            // Strip stale Sorane banner font/XObject resources so unreferenced embedded fonts
            // are garbage-collected when rebuilding the PDF.
            if let Some(res_obj) = page_dict.get(b"Resources").cloned()
                && let Some(mut res_dict) = container
                    .deref(&res_obj)
                    .ok()
                    .and_then(|o| o.as_dict().cloned())
            {
                if let Some(font_obj) = res_dict.get(b"Font").cloned()
                    && let Some(mut fonts) = container
                        .deref(&font_obj)
                        .ok()
                        .and_then(|o| o.as_dict().cloned())
                    && fonts.remove(b"F_SoraneCL").is_some()
                {
                    if fonts.entries().is_empty() {
                        res_dict.remove(b"Font");
                    } else {
                        res_dict.set(b"Font".to_vec(), CosObj::Dict(fonts));
                    }
                }
                if let Some(xobj) = res_dict.get(b"XObject").cloned()
                    && let Some(mut xobjs) = container
                        .deref(&xobj)
                        .ok()
                        .and_then(|o| o.as_dict().cloned())
                    && xobjs.remove(b"XO_SoraneCL").is_some()
                {
                    if xobjs.entries().is_empty() {
                        res_dict.remove(b"XObject");
                    } else {
                        res_dict.set(b"XObject".to_vec(), CosObj::Dict(xobjs));
                    }
                }
                page_dict.set(b"Resources".to_vec(), CosObj::Dict(res_dict));
            }
            page_dict.set(b"Contents".to_vec(), CosObj::Array(kept_refs));
            container.set_object(page_id, CosObj::Dict(page_dict));
        }
    }

    let stamped_bytes = container.save(crate::container::SaveMode::FullRewrite)?;
    let final_bytes = if !opts.info_entries.is_empty() || !opts.remove_info_keys.is_empty() || replaced_existing {
        update_pdf_info_entries(&stamped_bytes, &opts.info_entries, &opts.remove_info_keys)?
    } else {
        stamped_bytes
    };

    Ok((
        final_bytes,
        ClassificationBannerReport {
            stamped_pages,
            replaced_existing,
            header_rendered: header_visual,
            footer_rendered: footer_visual,
        },
    ))
}

fn import_cos_object(
    source: &mut PdfContainer,
    target: &mut PdfContainer,
    imported: &mut HashMap<ObjectId, ObjectId>,
    obj: CosObj,
) -> Result<CosObj> {
    match obj {
        CosObj::Ref(id) => {
            if let Some(&new_id) = imported.get(&id) {
                return Ok(CosObj::Ref(new_id));
            }
            let new_id = target.alloc_object(CosObj::Null);
            imported.insert(id, new_id);
            let resolved = source.resolve(id)?;
            let cloned = import_cos_object(source, target, imported, resolved)?;
            target.set_object(new_id, cloned);
            Ok(CosObj::Ref(new_id))
        }
        CosObj::Dict(dict) => {
            let mut out = CosDict::new();
            for (k, v) in dict.entries() {
                out.set(k.clone(), import_cos_object(source, target, imported, v.clone())?);
            }
            Ok(CosObj::Dict(out))
        }
        CosObj::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(import_cos_object(source, target, imported, item)?);
            }
            Ok(CosObj::Array(out))
        }
        CosObj::Stream { mut dict, data } => {
            dict.remove(b"Length");
            let mut out_dict = CosDict::new();
            for (k, v) in dict.entries() {
                out_dict.set(k.clone(), import_cos_object(source, target, imported, v.clone())?);
            }
            let owned = match data {
                StreamData::RawSlice { range, encoded } => StreamData::Owned {
                    bytes: source.raw_bytes().get(range).unwrap_or_default().to_vec(),
                    encoded,
                },
                StreamData::Owned { bytes, encoded } => StreamData::Owned { bytes, encoded },
            };
            Ok(CosObj::Stream {
                dict: out_dict,
                data: owned,
            })
        }
        other => Ok(other),
    }
}

/// Idempotently stamp a Form XObject overlay PDF (e.g. rendered with embedded subset
/// Unicode/CJK fonts) onto every page of `bytes`, replacing any previous
/// `% sorane-classification-label` stream and updating `/Info`.
///
/// `page_overlay_indices` maps each target page (0-based) to a 0-based page index in
/// `overlay_pdf_bytes`, allowing identical page sizes to share a single Form XObject
/// and embedded subset font across all pages.
pub fn apply_classification_overlay_pdf(
    bytes: &[u8],
    overlay_pdf_bytes: &[u8],
    page_overlay_indices: &[usize],
    info_entries: &[(String, String)],
    remove_info_keys: &[String],
    header_rendered: Option<String>,
    footer_rendered: Option<String>,
) -> Result<(Vec<u8>, ClassificationBannerReport)> {
    let mut container = PdfContainer::from_bytes(bytes.to_vec())?;
    let pages = collect_pages(&mut container)?;
    if pages.is_empty() {
        return Err(Error::new("PDF contains no pages"));
    }
    if page_overlay_indices.len() != pages.len() {
        return Err(Error::new(
            "page_overlay_indices length must match target PDF page count",
        ));
    }

    let mut overlay = PdfContainer::from_bytes(overlay_pdf_bytes.to_vec())?;
    let overlay_pages = collect_pages(&mut overlay)?;
    if overlay_pages.is_empty() {
        return Err(Error::new("overlay PDF contains no pages"));
    }

    // Import each overlay page once as a Form XObject, preserving shared font subsets.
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
            import_cos_object(&mut overlay, &mut container, &mut imported_ids, resources)?,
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

    let mut replaced_existing = false;
    let mut stamped_pages = 0usize;

    for (page_idx, page_info) in pages.iter().enumerate() {
        let overlay_idx = page_overlay_indices[page_idx];
        let xobj_id = *xobj_ids
            .get(overlay_idx)
            .ok_or_else(|| Error::new("overlay index out of bounds"))?;

        let page_id = page_info.object_id;
        let page_obj = container.resolve(page_id)?;
        let mut page_dict = page_obj
            .as_dict()
            .cloned()
            .ok_or_else(|| Error::new("page is not a dictionary"))?;

        let mut existing_refs = Vec::new();
        if let Some(existing) = page_dict.get(b"Contents").cloned() {
            match existing {
                CosObj::Ref(ref_id) => {
                    let resolved = container.resolve(ref_id)?;
                    if let CosObj::Array(arr) = resolved {
                        existing_refs.extend(arr);
                    } else {
                        existing_refs.push(CosObj::Ref(ref_id));
                    }
                }
                CosObj::Array(arr) => existing_refs.extend(arr),
                _ => {}
            }
        }

        let mut kept_refs = Vec::with_capacity(existing_refs.len());
        for item in existing_refs {
            if is_classification_banner_stream(&mut container, &item) {
                replaced_existing = true;
            } else {
                kept_refs.push(item);
            }
        }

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
        xobjs.set(b"XO_SoraneCL".to_vec(), CosObj::Ref(xobj_id));
        res_dict.set(b"XObject".to_vec(), CosObj::Dict(xobjs));
        // Remove stale ASCII fallback font resource if present.
        if let Some(font_obj) = res_dict.get(b"Font").cloned()
            && let Some(mut fonts) = container
                .deref(&font_obj)
                .ok()
                .and_then(|o| o.as_dict().cloned())
            && fonts.remove(b"F_SoraneCL").is_some()
        {
            if fonts.entries().is_empty() {
                res_dict.remove(b"Font");
            } else {
                res_dict.set(b"Font".to_vec(), CosObj::Dict(fonts));
            }
        }
        page_dict.set(b"Resources".to_vec(), CosObj::Dict(res_dict));

        let cb = page_info.crop_box;
        let cm = match page_info.rotate % 360 {
            90 => format!("0 -1 1 0 {:.2} {:.2} cm", cb.x0, cb.y1),
            180 => format!("-1 0 0 -1 {:.2} {:.2} cm", cb.x1, cb.y1),
            270 => format!("0 1 -1 0 {:.2} {:.2} cm", cb.x1, cb.y0),
            _ => format!("1 0 0 1 {:.2} {:.2} cm", cb.x0, cb.y0),
        };
        let ops = format!("% sorane-classification-label\nq\n{cm}\n/XO_SoraneCL Do\nQ\n");

        let compressed = miniz_oxide::deflate::compress_to_vec_zlib(ops.as_bytes(), 6);
        let mut sdict = CosDict::new();
        sdict.set(b"Length".to_vec(), CosObj::Int(compressed.len() as i64));
        sdict.set(b"Filter".to_vec(), CosObj::Name(b"FlateDecode".to_vec()));
        let banner_stream_id = container.alloc_object(CosObj::Stream {
            dict: sdict,
            data: StreamData::Owned {
                bytes: compressed,
                encoded: true,
            },
        });

        if !kept_refs.is_empty() {
            let mut prefix_dict = CosDict::new();
            prefix_dict.set(b"Length".to_vec(), CosObj::Int(2));
            let prefix_id = container.alloc_object(CosObj::Stream {
                dict: prefix_dict,
                data: StreamData::Owned {
                    bytes: b"q\n".to_vec(),
                    encoded: false,
                },
            });
            let mut suffix_dict = CosDict::new();
            suffix_dict.set(b"Length".to_vec(), CosObj::Int(2));
            let suffix_id = container.alloc_object(CosObj::Stream {
                dict: suffix_dict,
                data: StreamData::Owned {
                    bytes: b"\nQ".to_vec(),
                    encoded: false,
                },
            });
            let mut wrapped = Vec::with_capacity(kept_refs.len() + 3);
            wrapped.push(CosObj::Ref(prefix_id));
            wrapped.extend(kept_refs);
            wrapped.push(CosObj::Ref(suffix_id));
            wrapped.push(CosObj::Ref(banner_stream_id));
            page_dict.set(b"Contents".to_vec(), CosObj::Array(wrapped));
        } else {
            page_dict.set(b"Contents".to_vec(), CosObj::Array(vec![CosObj::Ref(banner_stream_id)]));
        }
        stamped_pages += 1;
        container.set_object(page_id, CosObj::Dict(page_dict));
    }

    let stamped_bytes = container.save(crate::container::SaveMode::FullRewrite)?;
    let final_bytes = if !info_entries.is_empty() || !remove_info_keys.is_empty() || replaced_existing {
        update_pdf_info_entries(&stamped_bytes, info_entries, remove_info_keys)?
    } else {
        stamped_bytes
    };

    Ok((
        final_bytes,
        ClassificationBannerReport {
            stamped_pages,
            replaced_existing,
            header_rendered,
            footer_rendered,
        },
    ))
}

fn sanitize_pdf_ascii_opt(input: &str) -> String {
    input
        .chars()
        .map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn update_pdf_info_entries(
    bytes: &[u8],
    entries: &[(String, String)],
    remove_keys: &[String],
) -> Result<Vec<u8>> {
    let mut container = PdfContainer::from_bytes(bytes.to_vec())?;
    let latest_trailer = container.revisions()[container.latest_revision_index()]
        .trailer
        .clone();

    let mut info_dict = match latest_trailer.get(b"Info").cloned() {
        Some(obj) => container
            .deref(&obj)
            .ok()
            .and_then(|o| o.as_dict().cloned())
            .unwrap_or_default(),
        None => CosDict::new(),
    };

    for key in remove_keys {
        info_dict.remove(key.as_bytes());
    }
    for (k, v) in entries {
        if !k.is_empty() && !v.is_empty() {
            info_dict.set(k.as_bytes().to_vec(), CosObj::Str(encode_pdf_text_string(v)));
        }
    }

    let pages = collect_pages(&mut container)?;
    let mut builder = PdfBuilder::new();
    let mut id_map = HashMap::new();
    let pages_id = builder.alloc(CosObj::Null);
    let mut new_kids = Vec::with_capacity(pages.len());
    for page in &pages {
        let new_pid = builder.clone_object(&mut container, page.object_id, &mut id_map, true)?;
        if let Some(CosObj::Dict(d)) = builder.objects.get_mut(&new_pid) {
            d.set(b"Parent".to_vec(), CosObj::Ref(pages_id));
        }
        new_kids.push(CosObj::Ref(new_pid));
    }
    let mut pages_dict = CosDict::new();
    pages_dict.set(b"Type".to_vec(), CosObj::Name(b"Pages".to_vec()));
    pages_dict.set(b"Count".to_vec(), CosObj::Int(new_kids.len() as i64));
    pages_dict.set(b"Kids".to_vec(), CosObj::Array(new_kids));
    builder.set(pages_id, CosObj::Dict(pages_dict));

    let mut catalog = CosDict::new();
    catalog.set(b"Type".to_vec(), CosObj::Name(b"Catalog".to_vec()));
    catalog.set(b"Pages".to_vec(), CosObj::Ref(pages_id));
    let root_id = builder.alloc(CosObj::Dict(catalog));
    let info_id = if info_dict.entries().is_empty() {
        None
    } else {
        Some(builder.alloc(CosObj::Dict(info_dict)))
    };
    Ok(builder.finish(root_id, info_id))
}

#[cfg(test)]
mod classification_banner_tests {
    use super::*;

    #[test]
    fn classification_banner_stamps_info_and_replaces_idempotently() {
        let mut builder = PdfBuilder::new();
        let pages_id = builder.alloc(CosObj::Null);
        let mut pdict = CosDict::new();
        pdict.set(b"Type".to_vec(), CosObj::Name(b"Page".to_vec()));
        pdict.set(b"Parent".to_vec(), CosObj::Ref(pages_id));
        pdict.set(
            b"MediaBox".to_vec(),
            rect_to_cos_array(PdfRect {
                x0: 0.0,
                y0: 0.0,
                x1: 595.0,
                y1: 842.0,
            }),
        );
        let pid = builder.alloc(CosObj::Dict(pdict));
        let mut pages_dict = CosDict::new();
        pages_dict.set(b"Type".to_vec(), CosObj::Name(b"Pages".to_vec()));
        pages_dict.set(b"Count".to_vec(), CosObj::Int(1));
        pages_dict.set(b"Kids".to_vec(), CosObj::Array(vec![CosObj::Ref(pid)]));
        builder.set(pages_id, CosObj::Dict(pages_dict));
        let mut catalog = CosDict::new();
        catalog.set(b"Type".to_vec(), CosObj::Name(b"Catalog".to_vec()));
        catalog.set(b"Pages".to_vec(), CosObj::Ref(pages_id));
        let root_id = builder.alloc(CosObj::Dict(catalog));
        let base_pdf = builder.finish(root_id, None);

        let (v1, rep1) = apply_classification_banner(
            &base_pdf,
            &ClassificationBannerOptions {
                header_text: Some("[INTERNAL]".to_string()),
                footer_text: Some("Scope: Engineering".to_string()),
                info_entries: vec![
                    ("Sensitivity".to_string(), "社内限り".to_string()),
                    ("Sorane_DistributionScope".to_string(), "開発部限り".to_string()),
                ],
                ..ClassificationBannerOptions::default()
            },
        )
        .unwrap();
        assert_eq!(rep1.stamped_pages, 1);
        assert!(!rep1.replaced_existing);

        let (v2, rep2) = apply_classification_banner(
            &v1,
            &ClassificationBannerOptions {
                header_text: Some("[CONFIDENTIAL]".to_string()),
                footer_text: Some("Scope: Board | Purpose: Budget".to_string()),
                info_entries: vec![
                    ("Sensitivity".to_string(), "社外秘".to_string()),
                    ("Sorane_DistributionScope".to_string(), "経営会議メンバー限定".to_string()),
                    ("Sorane_DistributionPurpose".to_string(), "予算審議用".to_string()),
                ],
                ..ClassificationBannerOptions::default()
            },
        )
        .unwrap();
        assert_eq!(rep2.stamped_pages, 1);
        assert!(rep2.replaced_existing);

        // Verify only a single classification banner stream remains on page 1.
        let mut c = PdfContainer::from_bytes(v2).unwrap();
        let pages = collect_pages(&mut c).unwrap();
        let page_obj = c.resolve(pages[0].object_id).unwrap();
        let contents = page_obj.as_dict().unwrap().get(b"Contents").unwrap().clone();
        let arr = match contents {
            CosObj::Array(a) => a,
            other => vec![other],
        };
        let marker_count = arr
            .iter()
            .filter(|o| is_classification_banner_stream(&mut c, o))
            .count();
        assert_eq!(marker_count, 1);
    }

    #[test]
    fn classification_overlay_pdf_stamps_replaces_and_strips_cleanly() {
        let make_single_page_pdf = |ops: &[u8]| -> Vec<u8> {
            let mut builder = PdfBuilder::new();
            let pages_id = builder.alloc(CosObj::Null);
            let mut sdict = CosDict::new();
            sdict.set(b"Length".to_vec(), CosObj::Int(ops.len() as i64));
            let content_id = builder.alloc(CosObj::Stream {
                dict: sdict,
                data: StreamData::Owned {
                    bytes: ops.to_vec(),
                    encoded: false,
                },
            });
            let mut pdict = CosDict::new();
            pdict.set(b"Type".to_vec(), CosObj::Name(b"Page".to_vec()));
            pdict.set(b"Parent".to_vec(), CosObj::Ref(pages_id));
            pdict.set(
                b"MediaBox".to_vec(),
                CosObj::Array(vec![
                    CosObj::Int(0),
                    CosObj::Int(0),
                    CosObj::Int(612),
                    CosObj::Int(792),
                ]),
            );
            pdict.set(b"Contents".to_vec(), CosObj::Ref(content_id));
            let pid = builder.alloc(CosObj::Dict(pdict));
            let mut pages_dict = CosDict::new();
            pages_dict.set(b"Type".to_vec(), CosObj::Name(b"Pages".to_vec()));
            pages_dict.set(b"Count".to_vec(), CosObj::Int(1));
            pages_dict.set(b"Kids".to_vec(), CosObj::Array(vec![CosObj::Ref(pid)]));
            builder.set(pages_id, CosObj::Dict(pages_dict));
            let mut cat = CosDict::new();
            cat.set(b"Type".to_vec(), CosObj::Name(b"Catalog".to_vec()));
            cat.set(b"Pages".to_vec(), CosObj::Ref(pages_id));
            let root = builder.alloc(CosObj::Dict(cat));
            builder.finish(root, None)
        };

        let base_pdf = make_single_page_pdf(b"0 0 0 rg 10 10 20 20 re f");
        let overlay1 = make_single_page_pdf(b"0.6 0.1 0.1 rg 400 760 190 20 re f");
        let overlay2 = make_single_page_pdf(b"0.1 0.4 0.3 rg 400 760 190 20 re f");

        let (v1, rep1) = apply_classification_overlay_pdf(
            &base_pdf,
            &overlay1,
            &[0],
            &[("Sensitivity".to_string(), "機密性2".to_string())],
            &[],
            Some("[機密性2]".to_string()),
            Some("情報システム課限り".to_string()),
        )
        .unwrap();
        assert_eq!(rep1.stamped_pages, 1);
        assert!(!rep1.replaced_existing);
        assert_eq!(rep1.header_rendered.as_deref(), Some("[機密性2]"));

        // Verify /XO_SoraneCL is attached to page 1 Resources/XObject.
        {
            let mut c = PdfContainer::from_bytes(v1.clone()).unwrap();
            let pages = collect_pages(&mut c).unwrap();
            let page_obj = c.resolve(pages[0].object_id).unwrap();
            let res = c
                .deref(page_obj.as_dict().unwrap().get(b"Resources").unwrap())
                .unwrap();
            let xobjs = c
                .deref(res.as_dict().unwrap().get(b"XObject").unwrap())
                .unwrap();
            assert!(xobjs.as_dict().unwrap().get(b"XO_SoraneCL").is_some());
        }

        // Re-applying with overlay2 replaces idempotently.
        let (v2, rep2) = apply_classification_overlay_pdf(
            &v1,
            &overlay2,
            &[0],
            &[("Sensitivity".to_string(), "機密性1".to_string())],
            &[],
            Some("[機密性1]".to_string()),
            None,
        )
        .unwrap();
        assert!(rep2.replaced_existing);

        // Stripping via apply_classification_banner(None, None) removes both stream and /XO_SoraneCL.
        let (stripped, rep_strip) = apply_classification_banner(
            &v2,
            &ClassificationBannerOptions {
                header_text: None,
                footer_text: None,
                remove_info_keys: vec!["Sensitivity".to_string()],
                ..ClassificationBannerOptions::default()
            },
        )
        .unwrap();
        assert!(rep_strip.replaced_existing);
        assert_eq!(rep_strip.stamped_pages, 0);

        let mut c = PdfContainer::from_bytes(stripped).unwrap();
        let pages = collect_pages(&mut c).unwrap();
        let page_obj = c.resolve(pages[0].object_id).unwrap();
        if let Some(res_obj) = page_obj.as_dict().unwrap().get(b"Resources") {
            let res = c.deref(res_obj).unwrap();
            if let Some(xobj) = res.as_dict().unwrap().get(b"XObject") {
                let xobjs = c.deref(xobj).unwrap();
                assert!(
                    xobjs.as_dict().unwrap().get(b"XO_SoraneCL").is_none(),
                    "XO_SoraneCL should be removed when banner is stripped"
                );
            }
        }
    }
}

