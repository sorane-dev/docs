// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Precision PDF redaction engine for Freedom of Information (FOI / 情報公開)
//! workflows:
//! - Glyph-level surgical text removal using parsed PDF font widths
//!   (Type0 2-byte CIDFont `/W` + `/DW` and 1-byte `/Widths`), preserving
//!   unredacted prefix/suffix text in the same `Tj`/`TJ` operator.
//! - Recursive Form XObject content-stream redaction (cloning shared XObjects
//!   so unredacted pages remain untouched).
//! - Destructive pixel-level Image XObject redaction (native Raw/Flate + PNG
//!   predictor decoding, plus a caller-supplied decoder hook for JPEG/JP2).
//! - Post-redaction leak verification (`verify_redaction`) when `interpret` is enabled.

use std::collections::{BTreeMap, HashMap};

use crate::container::PdfContainer;
use crate::cos::{CosDict, CosObj, CosString, Lexer, ObjectId, StreamData, Token, write_cos};
use crate::page_ops::{
    ContentOp, Matrix, PageTransformSpec, RedactionBox, RedactionOptions, RedactionReport,
    parse_content_ops, parse_pdf_rect, read_page_contents, rects_intersect,
    resolve_inherited_resources, transform_pages, transformed_bbox,
};
use crate::scene::{PageInfo, PageTextIndex, PdfRect, collect_pages};
use crate::xref::decode_stream_bytes;
use crate::{Error, Result};

const UNIT_SQUARE: PdfRect = PdfRect {
    x0: 0.0,
    y0: 0.0,
    x1: 1.0,
    y1: 1.0,
};

const MAX_FORM_RECURSION_DEPTH: usize = 8;

/// Top-down 8-bit RGB raster returned by an external [`ImageDecoder`] callback
/// (for filters like `/DCTDecode` or `/JPXDecode`).
#[derive(Clone, Debug)]
pub struct DecodedRgbImage {
    pub width: u32,
    pub height: u32,
    /// `width * height * 3` RGB bytes in top-to-bottom row-major order.
    pub rgb: Vec<u8>,
}

/// Optional callback allowing higher crates (e.g. `ibis-formats` with `image`)
/// to decode compressed PDF image streams (`/DCTDecode`, `/JPXDecode`, etc.)
/// into RGB pixels for destructive pixel redaction.
pub type ImageDecoder<'a> = &'a dyn Fn(&[u8]) -> Option<DecodedRgbImage>;

/// Verification result returned by [`verify_redaction`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RedactionVerification {
    /// `true` iff zero forbidden queries and zero characters inside redacted boxes remain.
    pub verified_zero_leak: bool,
    /// Forbidden query strings that were still found in the redacted PDF text or annotations.
    pub remaining_query_hits: Vec<String>,
    /// Remaining text fragments intersecting redacted boxes: `(page_1based, snippet)`.
    pub remaining_box_text: Vec<(usize, String)>,
    /// `true` if the output PDF has no `/Info` trailer dictionary.
    pub metadata_stripped: bool,
    /// Number of pages scanned during verification.
    pub pages_verified: usize,
}

#[derive(Clone, Debug)]
struct FontMetrics {
    is_two_byte: bool,
    is_vertical: bool,
    default_width: f32,
    widths: HashMap<u16, f32>,
    /// Default vertical displacement `w1y` in 1/1000 em units (from `/DW2 [vy w1y]`, default -1000).
    default_v_advance: f32,
    /// Per-CID vertical displacements `w1y` (from `/W2`).
    v_advances: HashMap<u16, f32>,
    /// Scale factor from glyph-space width units to 1/1000 text-space units
    /// (1.0 for standard fonts; `FontMatrix[0] * 1000.0` for Type3).
    width_scale: f32,
}

impl Default for FontMetrics {
    fn default() -> Self {
        Self {
            is_two_byte: false,
            is_vertical: false,
            default_width: 556.0,
            widths: HashMap::new(),
            default_v_advance: -1000.0,
            v_advances: HashMap::new(),
            width_scale: 1.0,
        }
    }
}

impl FontMetrics {
    fn width_for_code(&self, code: u16) -> f32 {
        self.widths
            .get(&code)
            .copied()
            .unwrap_or(self.default_width)
            * self.width_scale
    }

    fn v_advance_for_code(&self, code: u16) -> f32 {
        self.v_advances
            .get(&code)
            .copied()
            .unwrap_or(self.default_v_advance)
    }
}

fn cos_i64(obj: &CosObj) -> Option<i64> {
    match obj {
        CosObj::Int(n) => Some(*n),
        CosObj::Real(r) => Some(r.round() as i64),
        _ => None,
    }
}

fn parse_cid_w_array(arr: &[CosObj], widths: &mut HashMap<u16, f32>) {
    let mut i = 0usize;
    while i + 1 < arr.len() {
        let Some(first) = cos_i64(&arr[i]) else {
            i += 1;
            continue;
        };
        match &arr[i + 1] {
            CosObj::Array(ws) => {
                for (offset, w_obj) in ws.iter().enumerate() {
                    if let Some(w) = w_obj.as_f64()
                        && let Ok(code) = u16::try_from(first + offset as i64)
                    {
                        widths.insert(code, w as f32);
                    }
                }
                i += 2;
            }
            other => {
                if i + 2 < arr.len()
                    && let (Some(last), Some(w)) = (cos_i64(other), arr[i + 2].as_f64())
                {
                    let start = first.clamp(0, u16::MAX as i64) as u16;
                    let end = last.clamp(0, u16::MAX as i64) as u16;
                    if start <= end && (end - start) <= 8192 {
                        for code in start..=end {
                            widths.insert(code, w as f32);
                        }
                    }
                    i += 3;
                } else {
                    i += 1;
                }
            }
        }
    }
}

/// Parse CIDFont `/W2` vertical metrics array:
/// - `c [w1y vx vy w1y vx vy ...]`
/// - `c_first c_last w1y vx vy`
fn parse_cid_w2_array(arr: &[CosObj], v_advances: &mut HashMap<u16, f32>) {
    let mut i = 0usize;
    while i + 1 < arr.len() {
        let Some(first) = cos_i64(&arr[i]) else {
            i += 1;
            continue;
        };
        match &arr[i + 1] {
            CosObj::Array(triples) => {
                for (offset, chunk) in triples.chunks(3).enumerate() {
                    if let Some(w1y) = chunk.first().and_then(|o| o.as_f64())
                        && let Ok(code) = u16::try_from(first + offset as i64)
                    {
                        v_advances.insert(code, w1y as f32);
                    }
                }
                i += 2;
            }
            other => {
                if i + 4 < arr.len()
                    && let (Some(last), Some(w1y)) = (cos_i64(other), arr[i + 2].as_f64())
                {
                    let start = first.clamp(0, u16::MAX as i64) as u16;
                    let end = last.clamp(0, u16::MAX as i64) as u16;
                    if start <= end && (end - start) <= 8192 {
                        for code in start..=end {
                            v_advances.insert(code, w1y as f32);
                        }
                    }
                    i += 5;
                } else {
                    i += 1;
                }
            }
        }
    }
}

fn is_vertical_type0_encoding(container: &mut PdfContainer, fdict: &CosDict) -> bool {
    let Some(enc_obj) = fdict.get(b"Encoding").cloned() else {
        return false;
    };
    let Ok(resolved) = container.deref(&enc_obj) else {
        return false;
    };
    match resolved {
        CosObj::Name(name) => name.ends_with(b"-V") || name == b"Identity-V",
        CosObj::Stream { dict, .. } => dict.get(b"WMode").and_then(cos_i64) == Some(1),
        CosObj::Dict(dict) => dict.get(b"WMode").and_then(cos_i64) == Some(1),
        _ => false,
    }
}

fn parse_resource_fonts(
    container: &mut PdfContainer,
    resources_obj: Option<&CosObj>,
) -> HashMap<Vec<u8>, FontMetrics> {
    let mut out = HashMap::new();
    let Some(res_obj) = resources_obj else {
        return out;
    };
    let Ok(res) = container.deref(res_obj) else {
        return out;
    };
    let Some(font_obj) = res.as_dict().and_then(|d| d.get(b"Font")).cloned() else {
        return out;
    };
    let Ok(fonts) = container.deref(&font_obj) else {
        return out;
    };
    let Some(font_dict) = fonts.as_dict() else {
        return out;
    };

    for (name, val) in font_dict.entries() {
        let Ok(fobj) = container.deref(val) else {
            continue;
        };
        let Some(fdict) = fobj.as_dict() else {
            continue;
        };
        let subtype = fdict.get_name(b"Subtype").unwrap_or_default();
        if subtype == b"Type0" {
            let is_vertical = is_vertical_type0_encoding(container, fdict);
            let mut metrics = FontMetrics {
                is_two_byte: true,
                is_vertical,
                default_width: 1000.0,
                widths: HashMap::new(),
                default_v_advance: -1000.0,
                v_advances: HashMap::new(),
                width_scale: 1.0,
            };
            if let Some(desc_obj) = fdict.get(b"DescendantFonts").cloned()
                && let Ok(CosObj::Array(desc_arr)) = container.deref(&desc_obj)
                && let Some(first_desc) = desc_arr.first()
                && let Ok(desc_resolved) = container.deref(first_desc)
                && let Some(cid_dict) = desc_resolved.as_dict()
            {
                if let Some(dw) = cid_dict.get(b"DW").and_then(|o| o.as_f64()) {
                    metrics.default_width = dw as f32;
                }
                if let Some(w_obj) = cid_dict.get(b"W").cloned()
                    && let Ok(CosObj::Array(w_arr)) = container.deref(&w_obj)
                {
                    parse_cid_w_array(&w_arr, &mut metrics.widths);
                }
                if let Some(dw2_obj) = cid_dict.get(b"DW2").cloned()
                    && let Ok(CosObj::Array(dw2_arr)) = container.deref(&dw2_obj)
                    && let Some(w1y) = dw2_arr.get(1).and_then(|o| o.as_f64())
                {
                    metrics.default_v_advance = w1y as f32;
                }
                if let Some(w2_obj) = cid_dict.get(b"W2").cloned()
                    && let Ok(CosObj::Array(w2_arr)) = container.deref(&w2_obj)
                {
                    parse_cid_w2_array(&w2_arr, &mut metrics.v_advances);
                }
            }
            out.insert(name.clone(), metrics);
        } else {
            let base_font = fdict
                .get_name(b"BaseFont")
                .map(|b| String::from_utf8_lossy(b).to_ascii_lowercase())
                .unwrap_or_default();
            let default_width = if base_font.contains("courier") || base_font.contains("mono") {
                600.0
            } else {
                556.0
            };
            let width_scale = if subtype == b"Type3" {
                fdict
                    .get_array(b"FontMatrix")
                    .and_then(|a| a.first())
                    .and_then(|o| o.as_f64())
                    .map(|s| (s as f32).abs() * 1000.0)
                    .filter(|&s| s > 0.0)
                    .unwrap_or(1.0)
            } else {
                1.0
            };
            let first_char = fdict
                .get(b"FirstChar")
                .and_then(cos_i64)
                .unwrap_or(0)
                .clamp(0, 255) as u16;
            let mut widths = HashMap::new();
            if let Some(w_obj) = fdict.get(b"Widths").cloned()
                && let Ok(CosObj::Array(w_arr)) = container.deref(&w_obj)
            {
                for (idx, item) in w_arr.iter().enumerate() {
                    if let Some(w) = item.as_f64()
                        && let Ok(code) = u16::try_from(first_char as usize + idx)
                    {
                        widths.insert(code, w as f32);
                    }
                }
            }
            if widths.is_empty() {
                // Standard 14 PDF Type1 AFM widths for ASCII 0x20..=0x7E when /Widths is omitted.
                const HELVETICA_ASCII: [u16; 95] = [
                    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278,
                    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556,
                    1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722,
                    778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469,
                    556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556,
                    556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
                ];
                const TIMES_ASCII: [u16; 95] = [
                    250, 333, 408, 500, 500, 833, 778, 333, 333, 333, 500, 564, 250, 333, 250, 278,
                    500, 500, 500, 500, 500, 500, 500, 500, 500, 500, 278, 278, 564, 564, 564, 444,
                    921, 722, 667, 667, 722, 611, 556, 722, 722, 333, 389, 722, 611, 889, 722, 722,
                    556, 722, 667, 556, 611, 722, 722, 944, 722, 722, 611, 333, 278, 333, 469, 500,
                    333, 444, 500, 444, 500, 444, 333, 500, 500, 278, 278, 500, 278, 778, 500, 500,
                    500, 500, 333, 389, 278, 500, 500, 722, 500, 500, 444, 480, 200, 480, 541,
                ];
                let table = if base_font.contains("helvetica") || base_font.contains("arial") {
                    Some(&HELVETICA_ASCII)
                } else if base_font.contains("times") {
                    Some(&TIMES_ASCII)
                } else {
                    None
                };
                if let Some(tbl) = table {
                    for (offset, &w) in tbl.iter().enumerate() {
                        widths.insert(32 + offset as u16, w as f32);
                    }
                }
            }
            out.insert(
                name.clone(),
                FontMetrics {
                    is_two_byte: false,
                    is_vertical: false,
                    default_width,
                    widths,
                    default_v_advance: -1000.0,
                    v_advances: HashMap::new(),
                    width_scale,
                },
            );
        }
    }

    out
}

#[derive(Clone, Debug)]
struct TextGState {
    ctm: Matrix,
    font_name: Option<Vec<u8>>,
    font_size: f32,
    leading: f32,
    h_scale: f32,
    char_space: f32,
    word_space: f32,
    rise: f32,
}

impl Default for TextGState {
    fn default() -> Self {
        Self {
            ctm: Matrix::identity(),
            font_name: None,
            font_size: 12.0,
            leading: 0.0,
            h_scale: 100.0,
            char_space: 0.0,
            word_space: 0.0,
            rise: 0.0,
        }
    }
}

fn decode_glyph_codes(bytes: &[u8], is_two_byte: bool) -> Vec<(u16, Vec<u8>)> {
    if is_two_byte && bytes.len() >= 2 && bytes.len() % 2 == 0 {
        bytes
            .chunks_exact(2)
            .map(|c| (u16::from_be_bytes([c[0], c[1]]), c.to_vec()))
            .collect()
    } else {
        bytes.iter().map(|&b| (b as u16, vec![b])).collect()
    }
}

fn glyph_advance_vec(code: u16, metrics: &FontMetrics, gs: &TextGState) -> (f32, f32) {
    if metrics.is_vertical {
        let w1y = metrics.v_advance_for_code(code);
        let dy = (w1y / 1000.0) * gs.font_size + gs.char_space;
        (0.0, dy)
    } else {
        let w_units = metrics.width_for_code(code);
        let word_sp = if !metrics.is_two_byte && code == 0x20 {
            gs.word_space
        } else {
            0.0
        };
        let dx =
            ((w_units / 1000.0) * gs.font_size + gs.char_space + word_sp) * (gs.h_scale / 100.0);
        (dx, 0.0)
    }
}

fn glyph_bbox(
    ctm: Matrix,
    tm: Matrix,
    font_size: f32,
    rise: f32,
    dx: f32,
    dy: f32,
    is_vertical: bool,
) -> PdfRect {
    let m = tm.mul(ctm);
    let corners = if is_vertical {
        let half_w = 0.5 * font_size;
        let (y_lo, y_hi) = if dy.abs() < font_size * 0.1 {
            (-font_size, 0.0)
        } else if dy < 0.0 {
            (dy, 0.0)
        } else {
            (0.0, dy)
        };
        [
            m.transform_point(-half_w, y_lo),
            m.transform_point(half_w, y_lo),
            m.transform_point(-half_w, y_hi),
            m.transform_point(half_w, y_hi),
        ]
    } else {
        let w = dx.max(font_size * 0.25);
        let y_bot = rise - 0.22 * font_size;
        let y_top = rise + 0.90 * font_size;
        [
            m.transform_point(0.0, y_bot),
            m.transform_point(w, y_bot),
            m.transform_point(0.0, y_top),
            m.transform_point(w, y_top),
        ]
    };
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

/// Test whether a glyph bbox meaningfully overlaps a redaction rectangle.
/// Avoids eating an adjacent unredacted glyph that merely grazes the rect edge by <0.25pt.
fn glyph_hits_rect(gbox: PdfRect, rect: PdfRect) -> bool {
    let ox = (gbox.x1.min(rect.x1) - gbox.x0.max(rect.x0)).max(0.0);
    let oy = (gbox.y1.min(rect.y1) - gbox.y0.max(rect.y0)).max(0.0);
    if ox <= 0.0 || oy <= 0.0 {
        return false;
    }
    let gw = (gbox.x1 - gbox.x0).max(0.1);
    let gh = (gbox.y1 - gbox.y0).max(0.1);
    let cx = (gbox.x0 + gbox.x1) * 0.5;
    let cy = (gbox.y0 + gbox.y1) * 0.5;
    let center_inside = cx >= rect.x0 && cx <= rect.x1 && cy >= rect.y0 && cy <= rect.y1;
    center_inside || (ox >= (gw * 0.25).min(1.0) && oy >= (gh * 0.20).min(1.0))
}

fn make_cos_string(bytes: Vec<u8>, is_hex: bool) -> CosObj {
    if is_hex {
        CosObj::Str(CosString::Hex(bytes))
    } else {
        CosObj::Str(CosString::Literal(bytes))
    }
}

/// Split a single `CosString` into kept fragments + TJ kerning adjustments for any
/// removed glyphs (supports both horizontal and vertical `/Identity-V` CID fonts).
/// Returns `(tj_elements, removed_glyph_count, (total_dx, total_dy))`.
fn redact_cos_string_glyphs(
    s: &CosString,
    metrics: &FontMetrics,
    gs: &TextGState,
    start_tm: Matrix,
    rects: &[PdfRect],
) -> (Vec<CosObj>, usize, (f32, f32)) {
    let is_hex = matches!(s, CosString::Hex(_)) || metrics.is_two_byte;
    let glyphs = decode_glyph_codes(s.as_bytes(), metrics.is_two_byte);
    let mut elements: Vec<CosObj> = Vec::new();
    let mut current_bytes: Vec<u8> = Vec::new();
    let mut pending_removed_pt = 0.0_f32;
    let mut removed_glyphs = 0usize;
    let mut local_tm = start_tm;
    let mut total_dx = 0.0_f32;
    let mut total_dy = 0.0_f32;

    let scale_factor = if metrics.is_vertical {
        gs.font_size.max(0.01)
    } else {
        (gs.font_size * (gs.h_scale / 100.0)).max(0.01)
    };

    for (code, raw) in glyphs {
        let (dx, dy) = glyph_advance_vec(code, metrics, gs);
        let gbox = glyph_bbox(
            gs.ctm,
            local_tm,
            gs.font_size,
            gs.rise,
            dx,
            dy,
            metrics.is_vertical,
        );
        local_tm = Matrix([1.0, 0.0, 0.0, 1.0, dx, dy]).mul(local_tm);
        total_dx += dx;
        total_dy += dy;
        let axis_adv = if metrics.is_vertical { dy } else { dx };

        if rects.iter().any(|r| glyph_hits_rect(gbox, *r)) {
            removed_glyphs += 1;
            if !current_bytes.is_empty() {
                elements.push(make_cos_string(std::mem::take(&mut current_bytes), is_hex));
            }
            pending_removed_pt += axis_adv;
        } else {
            if pending_removed_pt.abs() > 1e-4 {
                // PDF ISO 32000-1 §9.4.3: TJ subtracts `num/1000 * Tfs` from tx (horizontal)
                // or ty (vertical), so `num = -(pending / scale_factor) * 1000` works for both.
                let kern = -((pending_removed_pt / scale_factor) * 1000.0).round() as i64;
                if kern != 0 {
                    elements.push(CosObj::Int(kern));
                }
                pending_removed_pt = 0.0;
            }
            current_bytes.extend_from_slice(&raw);
        }
    }

    if !current_bytes.is_empty() {
        elements.push(make_cos_string(current_bytes, is_hex));
    }
    if pending_removed_pt.abs() > 1e-4 && !elements.is_empty() {
        let kern = -((pending_removed_pt / scale_factor) * 1000.0).round() as i64;
        if kern != 0 {
            elements.push(CosObj::Int(kern));
        }
    }

    (elements, removed_glyphs, (total_dx, total_dy))
}

#[derive(Clone, Debug)]
enum XObjectInfo {
    Image {
        obj_id: Option<ObjectId>,
    },
    Form {
        obj_id: Option<ObjectId>,
        bbox: PdfRect,
        matrix: Matrix,
    },
}

fn collect_xobject_infos(
    container: &mut PdfContainer,
    resources_obj: Option<&CosObj>,
) -> HashMap<Vec<u8>, XObjectInfo> {
    let mut out = HashMap::new();
    let Some(res_obj) = resources_obj else {
        return out;
    };
    let Ok(res) = container.deref(res_obj) else {
        return out;
    };
    let Some(xobj_entry) = res.as_dict().and_then(|d| d.get(b"XObject")).cloned() else {
        return out;
    };
    let Ok(xobjs) = container.deref(&xobj_entry) else {
        return out;
    };
    let Some(xdict) = xobjs.as_dict() else {
        return out;
    };

    for (name, val) in xdict.entries() {
        let obj_id = match val {
            CosObj::Ref(id) => Some(*id),
            _ => None,
        };
        let Ok(resolved) = container.deref(val) else {
            continue;
        };
        let dict = match resolved {
            CosObj::Stream { dict, .. } => dict,
            CosObj::Dict(dict) => dict,
            _ => continue,
        };
        let info = match dict.get_name(b"Subtype") {
            Some(b"Image") => XObjectInfo::Image { obj_id },
            Some(b"Form") => {
                let bbox = dict
                    .get_array(b"BBox")
                    .and_then(parse_pdf_rect)
                    .unwrap_or(PdfRect {
                        x0: f32::NEG_INFINITY,
                        y0: f32::NEG_INFINITY,
                        x1: f32::INFINITY,
                        y1: f32::INFINITY,
                    });
                let matrix = dict
                    .get_array(b"Matrix")
                    .filter(|m| m.len() >= 6)
                    .and_then(|m| {
                        let v: Option<Vec<f32>> =
                            m[..6].iter().map(|o| o.as_f64().map(|f| f as f32)).collect();
                        v.map(|v| Matrix([v[0], v[1], v[2], v[3], v[4], v[5]]))
                    })
                    .unwrap_or_else(Matrix::identity);
                XObjectInfo::Form {
                    obj_id,
                    bbox,
                    matrix,
                }
            }
            _ => continue,
        };
        out.insert(name.clone(), info);
    }
    out
}

fn unfilter_png_predictor(raw: &[u8], width: usize, height: usize, bpp: usize) -> Option<Vec<u8>> {
    let row_bytes = width.checked_mul(bpp)?;
    let stride = row_bytes + 1;
    if raw.len() < stride.checked_mul(height)? {
        return None;
    }
    let mut out = vec![0u8; row_bytes * height];
    for y in 0..height {
        let filter = raw[y * stride];
        let src = &raw[y * stride + 1..y * stride + stride];
        let dst_start = y * row_bytes;
        for x in 0..row_bytes {
            let left = if x >= bpp { out[dst_start + x - bpp] } else { 0 };
            let up = if y > 0 { out[(y - 1) * row_bytes + x] } else { 0 };
            let up_left = if y > 0 && x >= bpp {
                out[(y - 1) * row_bytes + x - bpp]
            } else {
                0
            };
            let val = match filter {
                0 => src[x],
                1 => src[x].wrapping_add(left),
                2 => src[x].wrapping_add(up),
                3 => src[x].wrapping_add(((left as u16 + up as u16) / 2) as u8),
                4 => {
                    let p = left as i32 + up as i32 - up_left as i32;
                    let pa = (p - left as i32).abs();
                    let pb = (p - up as i32).abs();
                    let pc = (p - up_left as i32).abs();
                    let pr = if pa <= pb && pa <= pc {
                        left
                    } else if pb <= pc {
                        up
                    } else {
                        up_left
                    };
                    src[x].wrapping_add(pr)
                }
                _ => return None,
            };
            out[dst_start + x] = val;
        }
    }
    Some(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImageColorMode {
    Gray,
    Rgb,
    Cmyk,
}

impl ImageColorMode {
    fn components(self) -> usize {
        match self {
            Self::Gray => 1,
            Self::Rgb => 3,
            Self::Cmyk => 4,
        }
    }

    fn pdf_name(self) -> &'static [u8] {
        match self {
            Self::Gray => b"DeviceGray",
            Self::Rgb => b"DeviceRGB",
            Self::Cmyk => b"DeviceCMYK",
        }
    }
}

fn detect_color_mode(container: &mut PdfContainer, dict: &CosDict) -> Option<ImageColorMode> {
    let cs = dict.get(b"ColorSpace")?.clone();
    let resolved = container.deref(&cs).ok()?;
    match resolved {
        CosObj::Name(n) => match n.as_slice() {
            b"DeviceGray" | b"G" => Some(ImageColorMode::Gray),
            b"DeviceRGB" | b"RGB" => Some(ImageColorMode::Rgb),
            b"DeviceCMYK" | b"CMYK" => Some(ImageColorMode::Cmyk),
            _ => None,
        },
        CosObj::Array(arr) => match arr.first() {
            Some(CosObj::Name(n)) if n == b"CalGray" => Some(ImageColorMode::Gray),
            Some(CosObj::Name(n)) if n == b"CalRGB" => Some(ImageColorMode::Rgb),
            Some(CosObj::Name(n)) if n == b"ICCBased" => {
                let profile = arr.get(1).and_then(|o| container.deref(o).ok());
                let n_comp = match profile {
                    Some(CosObj::Stream { dict: pdict, .. }) => pdict.get(b"N").and_then(cos_i64),
                    _ => None,
                };
                match n_comp {
                    Some(1) => Some(ImageColorMode::Gray),
                    Some(3) => Some(ImageColorMode::Rgb),
                    Some(4) => Some(ImageColorMode::Cmyk),
                    _ => None,
                }
            }
            _ => None,
        },
        _ => None,
    }
}

fn stream_filter_names(container: &mut PdfContainer, dict: &CosDict) -> Vec<Vec<u8>> {
    let Some(f) = dict.get(b"Filter").cloned() else {
        return Vec::new();
    };
    let Ok(resolved) = container.deref(&f) else {
        return Vec::new();
    };
    match resolved {
        CosObj::Name(n) => vec![n],
        CosObj::Array(arr) => arr
            .into_iter()
            .filter_map(|item| match container.deref(&item).ok()? {
                CosObj::Name(n) => Some(n),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Decode an Image XObject (including `/CCITTFaxDecode`, `/JBIG2Decode`,
/// `/JPXDecode`, `/LZWDecode`, 1/2/4-bit, `/Indexed`, and `/SMask`/`/Mask`)
/// by importing it into a minimal single-page PDF and running `hayro-interpret`.
/// Returns `(width, height, rgb, optional_alpha)` where `optional_alpha` is `Some`
/// if any pixel is semi-transparent or the image carried `/SMask` / `/Mask`.
#[cfg(feature = "interpret")]
fn decode_image_xobject_via_hayro(
    container: &mut PdfContainer,
    img_id: ObjectId,
) -> Option<(usize, usize, Vec<u8>, Option<Vec<u8>>)> {
    let orig_obj = container.resolve(img_id).ok()?;
    let (w, h, is_image_mask, has_mask) = match &orig_obj {
        CosObj::Stream { dict, .. } => {
            let w = dict.get(b"Width").and_then(cos_i64).unwrap_or(0) as usize;
            let h = dict.get(b"Height").and_then(cos_i64).unwrap_or(0) as usize;
            let is_mask = matches!(dict.get(b"ImageMask"), Some(CosObj::Bool(true)));
            let has_m = dict.get(b"SMask").is_some()
                || dict.get(b"Mask").is_some()
                || dict.get(b"SMaskInData").and_then(cos_i64).unwrap_or(0) != 0;
            (w, h, is_mask, has_m)
        }
        _ => return None,
    };
    if w == 0 || h == 0 || w.saturating_mul(h) > 64_000_000 {
        return None;
    }

    // Build a clean 1-page blank container and import the target image + all its
    // indirect dependencies (/ColorSpace, /DecodeParms, /JBIG2Globals, /SMask, /Mask).
    let base_pdf = {
        let mut p = Vec::new();
        p.extend_from_slice(b"%PDF-1.7\n");
        let stream = format!("q {w} 0 0 {h} 0 0 cm /Im0 Do Q\n");
        let objs: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Resources << /XObject << >> >> /Contents 4 0 R >>"
            )
            .into_bytes(),
            format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len()).into_bytes(),
        ];
        let mut offs = Vec::new();
        for (i, b) in objs.iter().enumerate() {
            offs.push(p.len());
            p.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            p.extend_from_slice(b);
            p.extend_from_slice(b"\nendobj\n");
        }
        let xref = p.len();
        p.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes(),
        );
        for off in offs {
            p.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        p.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objs.len() + 1
            )
            .as_bytes(),
        );
        p
    };

    let mut mini = PdfContainer::from_bytes(base_pdf).ok()?;
    let mut id_map = HashMap::new();
    let imported =
        crate::page_ops::import_cos_object(container, &mut mini, &mut id_map, CosObj::Ref(img_id))
            .ok()?;
    let CosObj::Ref(imported_id) = imported else {
        return None;
    };
    if let Ok(CosObj::Stream { mut dict, data }) = mini.resolve(imported_id) {
        // Force /Interpolate true in the temporary decode container so interpret.rs
        // skips nearest-neighbor upscaling and returns exact native pixel dimensions.
        dict.set(b"Interpolate".to_vec(), CosObj::Bool(true));
        if is_image_mask {
            // Convert 1-bit stencil /ImageMask into a 1-bit DeviceGray raster so hayro
            // produces concrete RGBA pixels instead of an empty stencil marker.
            dict.remove(b"ImageMask");
            dict.set(b"ColorSpace".to_vec(), CosObj::Name(b"DeviceGray".to_vec()));
            dict.set(b"BitsPerComponent".to_vec(), CosObj::Int(1));
        }
        mini.set_object(imported_id, CosObj::Stream { dict, data });
    }

    let page_id = ObjectId::new(3, 0);
    let mut page_dict = mini.resolve(page_id).ok()?.as_dict()?.clone();
    let mut xobj_dict = CosDict::new();
    xobj_dict.set(b"Im0".to_vec(), CosObj::Ref(imported_id));
    let mut res_dict = CosDict::new();
    res_dict.set(b"XObject".to_vec(), CosObj::Dict(xobj_dict));
    page_dict.set(b"Resources".to_vec(), CosObj::Dict(res_dict));
    mini.set_object(page_id, CosObj::Dict(page_dict));

    let mini_bytes = mini.save(crate::container::SaveMode::FullRewrite).ok()?;
    let mut mini_loaded = PdfContainer::from_bytes(mini_bytes).ok()?;
    let scene = crate::interpret::interpret_page_scene(&mut mini_loaded, 0).ok()?;

    for cmd in scene.display_list {
        if let crate::scene::DisplayCmd::DrawImage {
            width,
            height,
            rgba,
            ..
        } = cmd
        {
            let dw = width as usize;
            let dh = height as usize;
            let expected = dw.checked_mul(dh)?.checked_mul(4)?;
            if dw > 0 && dh > 0 && rgba.len() == expected {
                let px_count = dw * dh;
                let mut rgb = Vec::with_capacity(px_count * 3);
                let mut alpha = Vec::with_capacity(px_count);
                let mut any_transparent = false;
                for chunk in rgba.chunks_exact(4) {
                    rgb.extend_from_slice(&chunk[..3]);
                    alpha.push(chunk[3]);
                    if chunk[3] < 255 {
                        any_transparent = true;
                    }
                }
                let opt_alpha = (has_mask || any_transparent).then_some(alpha);
                return Some((dw, dh, rgb, opt_alpha));
            }
        }
    }
    None
}

/// Try decoding an 8-bit grayscale `/SMask` stream natively (Raw or FlateDecode).
fn decode_native_smask_gray(
    container: &mut PdfContainer,
    smask_obj: &CosObj,
) -> Option<(usize, usize, Vec<u8>)> {
    let resolved = container.deref(smask_obj).ok()?;
    let CosObj::Stream { dict, data } = resolved else {
        return None;
    };
    let w = dict.get(b"Width").and_then(cos_i64).unwrap_or(0) as usize;
    let h = dict.get(b"Height").and_then(cos_i64).unwrap_or(0) as usize;
    let bpc = dict.get(b"BitsPerComponent").and_then(cos_i64).unwrap_or(8);
    if w == 0 || h == 0 || bpc != 8 || w.saturating_mul(h) > 64_000_000 {
        return None;
    }
    let filters = stream_filter_names(container, &dict);
    if !(filters.is_empty()
        || (filters.len() == 1 && (filters[0] == b"FlateDecode" || filters[0] == b"Fl")))
    {
        return None;
    }
    let raw = decode_stream_bytes(&dict, &data, container.raw_bytes()).ok()?;
    let predictor = dict
        .get(b"DecodeParms")
        .and_then(|o| container.deref(o).ok())
        .and_then(|o| o.as_dict().cloned())
        .and_then(|dp| dp.get(b"Predictor").and_then(cos_i64))
        .unwrap_or(1);
    let expected = w.checked_mul(h)?;
    let pixels = if predictor >= 10 {
        unfilter_png_predictor(&raw, w, h, 1)?
    } else if raw.len() >= expected {
        raw[..expected].to_vec()
    } else {
        return None;
    };
    Some((w, h, pixels))
}

/// Destructively paint black pixels directly into an Image XObject's underlying
/// pixel buffer (and any accompanying `/SMask` / `/Mask` alpha channel, painting
/// redacted mask regions solid opaque `0xFF` so zero residual alpha silhouette
/// survives) for all rectangles `unit_rects` (expressed in image unit-square `[0..1, 0..1]`).
/// Supports Raw, FlateDecode (+PNG predictors), JPEG/PNG/TIFF/JP2 via `image_decoder`,
/// and `/CCITTFaxDecode` (G3/G4), `/JBIG2Decode`, `/JPXDecode`, `/LZWDecode`,
/// 1/2/4-bit, and `/Indexed` images via `hayro-interpret`.
fn redact_image_xobject_pixels(
    container: &mut PdfContainer,
    img_id: ObjectId,
    unit_rects: &[PdfRect],
    image_decoder: Option<ImageDecoder<'_>>,
) -> Result<Option<ObjectId>> {
    let resolved = container.resolve(img_id)?;
    let CosObj::Stream { dict, data } = resolved else {
        return Ok(None);
    };
    let width = dict.get(b"Width").and_then(cos_i64).unwrap_or(0) as usize;
    let height = dict.get(b"Height").and_then(cos_i64).unwrap_or(0) as usize;
    if width == 0 || height == 0 || width.saturating_mul(height) > 64_000_000 {
        return Ok(None);
    }

    let filters = stream_filter_names(container, &dict);
    let bpc = dict
        .get(b"BitsPerComponent")
        .and_then(cos_i64)
        .unwrap_or(8);
    let smask_obj = dict.get(b"SMask").cloned();
    let has_any_mask = smask_obj.is_some()
        || dict.get(b"Mask").is_some()
        || dict.get(b"SMaskInData").and_then(cos_i64).unwrap_or(0) != 0;

    // 1. Try native Raw / FlateDecode when BitsPerComponent == 8 and DeviceGray/RGB/CMYK.
    let mut decoded_alpha: Option<(usize, usize, Vec<u8>)> = None;
    let decoded: Option<(usize, usize, ImageColorMode, Vec<u8>)> = if bpc == 8
        && (filters.is_empty()
            || (filters.len() == 1 && (filters[0] == b"FlateDecode" || filters[0] == b"Fl")))
    {
        if let Some(mode) = detect_color_mode(container, &dict) {
            let raw = decode_stream_bytes(&dict, &data, container.raw_bytes()).ok();
            raw.and_then(|bytes| {
                let predictor = dict
                    .get(b"DecodeParms")
                    .and_then(|o| container.deref(o).ok())
                    .and_then(|o| o.as_dict().cloned())
                    .and_then(|dp| dp.get(b"Predictor").and_then(cos_i64))
                    .unwrap_or(1);
                let expected = width.checked_mul(height)?.checked_mul(mode.components())?;
                let pixels = if predictor >= 10 {
                    unfilter_png_predictor(&bytes, width, height, mode.components())?
                } else if bytes.len() >= expected {
                    bytes[..expected].to_vec()
                } else {
                    return None;
                };
                Some((width, height, mode, pixels))
            })
        } else {
            None
        }
    } else {
        None
    };

    // If native decode succeeded and there is an /SMask, decode the /SMask too so we can
    // destructively paint redacted alpha pixels solid opaque (0xFF) instead of leaving
    // a readable silhouette or dropping transparency on unredacted parts.
    if decoded.is_some()
        && let Some(ref sm) = smask_obj
    {
        decoded_alpha = decode_native_smask_gray(container, sm);
    }

    // 2. Fallback to caller-supplied decoder (e.g. `image::load_from_memory` / `j2k-rs` for JPEG / JP2).
    let decoded = match decoded {
        Some(d) => Some(d),
        None => {
            if let Some(decoder) = image_decoder {
                let raw_bytes: Vec<u8> = match &data {
                    StreamData::RawSlice { range, .. } => {
                        container.raw_bytes().get(range.clone()).unwrap_or_default().to_vec()
                    }
                    StreamData::Owned { bytes, .. } => bytes.clone(),
                };
                let res = decoder(&raw_bytes).and_then(|img| {
                    let w = img.width as usize;
                    let h = img.height as usize;
                    if w > 0 && h > 0 && img.rgb.len() == w.checked_mul(h)?.checked_mul(3)? {
                        Some((w, h, ImageColorMode::Rgb, img.rgb))
                    } else {
                        None
                    }
                });
                if res.is_some()
                    && let Some(ref sm) = smask_obj
                {
                    decoded_alpha = decode_native_smask_gray(container, sm);
                }
                res
            } else {
                None
            }
        }
    };

    // 3. Universal PDF filter fallback via `hayro-interpret` (handles /CCITTFaxDecode G3/G4,
    //    /JBIG2Decode + /JBIG2Globals, /JPXDecode, /LZWDecode, 1/2/4-bit, /Indexed, AND
    //    arbitrary /SMask or /Mask alpha channels).
    #[cfg(feature = "interpret")]
    let (decoded, decoded_alpha) = if decoded.is_none() || (has_any_mask && decoded_alpha.is_none()) {
        if let Some((hw, hh, hrgb, halpha)) = decode_image_xobject_via_hayro(container, img_id) {
            let alpha_tuple = halpha.map(|a| (hw, hh, a));
            (Some((hw, hh, ImageColorMode::Rgb, hrgb)), alpha_tuple)
        } else {
            (decoded, decoded_alpha)
        }
    } else {
        (decoded, decoded_alpha)
    };
    #[cfg(not(feature = "interpret"))]
    let _ = has_any_mask;

    let Some((w, h, mode, pixels)) = decoded else {
        return Ok(None);
    };
    let new_id = black_out_pixels_to_image_xobject_with_alpha(
        container,
        w,
        h,
        mode,
        pixels,
        decoded_alpha,
        unit_rects,
    );
    Ok(Some(new_id))
}

fn black_out_pixels_to_image_xobject(
    container: &mut PdfContainer,
    w: usize,
    h: usize,
    mode: ImageColorMode,
    pixels: Vec<u8>,
    unit_rects: &[PdfRect],
) -> ObjectId {
    black_out_pixels_to_image_xobject_with_alpha(container, w, h, mode, pixels, None, unit_rects)
}

fn black_out_pixels_to_image_xobject_with_alpha(
    container: &mut PdfContainer,
    w: usize,
    h: usize,
    mode: ImageColorMode,
    mut pixels: Vec<u8>,
    alpha: Option<(usize, usize, Vec<u8>)>,
    unit_rects: &[PdfRect],
) -> ObjectId {
    let comps = mode.components();

    // Paint intersecting regions destructively to solid black.
    for r in unit_rects {
        let u0 = r.x0.clamp(0.0, 1.0);
        let u1 = r.x1.clamp(0.0, 1.0);
        let v0 = r.y0.clamp(0.0, 1.0);
        let v1 = r.y1.clamp(0.0, 1.0);
        if u1 <= u0 || v1 <= v0 {
            continue;
        }
        let px0 = (u0 * w as f32).floor().max(0.0) as usize;
        let px1 = (u1 * w as f32).ceil().min(w as f32) as usize;
        // PDF image Y=0 is bottom, raster row 0 is top.
        let py0 = ((1.0 - v1) * h as f32).floor().max(0.0) as usize;
        let py1 = ((1.0 - v0) * h as f32).ceil().min(h as f32) as usize;

        for py in py0..py1 {
            let row_off = py * w * comps;
            for px in px0..px1 {
                let off = row_off + px * comps;
                match mode {
                    ImageColorMode::Gray => pixels[off] = 0,
                    ImageColorMode::Rgb => {
                        pixels[off] = 0;
                        pixels[off + 1] = 0;
                        pixels[off + 2] = 0;
                    }
                    ImageColorMode::Cmyk => {
                        pixels[off] = 0;
                        pixels[off + 1] = 0;
                        pixels[off + 2] = 0;
                        pixels[off + 3] = 255;
                    }
                }
            }
        }
    }

    // If an alpha/soft-mask channel was present, destructively paint every redacted region
    // to 0xFF (100% opaque) so zero silhouette of redacted text/stamps/signatures remains
    // in the /SMask stream while keeping unredacted transparency intact.
    let redacted_smask_id = alpha.map(|(aw, ah, mut abuf)| {
        for r in unit_rects {
            let u0 = r.x0.clamp(0.0, 1.0);
            let u1 = r.x1.clamp(0.0, 1.0);
            let v0 = r.y0.clamp(0.0, 1.0);
            let v1 = r.y1.clamp(0.0, 1.0);
            if u1 <= u0 || v1 <= v0 {
                continue;
            }
            let px0 = (u0 * aw as f32).floor().max(0.0) as usize;
            let px1 = (u1 * aw as f32).ceil().min(aw as f32) as usize;
            let py0 = ((1.0 - v1) * ah as f32).floor().max(0.0) as usize;
            let py1 = ((1.0 - v0) * ah as f32).ceil().min(ah as f32) as usize;
            for py in py0..py1 {
                let row_off = py * aw;
                for px in px0..px1 {
                    if let Some(slot) = abuf.get_mut(row_off + px) {
                        *slot = 255;
                    }
                }
            }
        }
        let sm_comp = miniz_oxide::deflate::compress_to_vec_zlib(&abuf, 6);
        let mut sm_dict = CosDict::new();
        sm_dict.set(b"Type".to_vec(), CosObj::Name(b"XObject".to_vec()));
        sm_dict.set(b"Subtype".to_vec(), CosObj::Name(b"Image".to_vec()));
        sm_dict.set(b"Width".to_vec(), CosObj::Int(aw as i64));
        sm_dict.set(b"Height".to_vec(), CosObj::Int(ah as i64));
        sm_dict.set(b"BitsPerComponent".to_vec(), CosObj::Int(8));
        sm_dict.set(b"ColorSpace".to_vec(), CosObj::Name(b"DeviceGray".to_vec()));
        sm_dict.set(b"Filter".to_vec(), CosObj::Name(b"FlateDecode".to_vec()));
        sm_dict.set(b"Length".to_vec(), CosObj::Int(sm_comp.len() as i64));
        container.alloc_object(CosObj::Stream {
            dict: sm_dict,
            data: StreamData::Owned {
                bytes: sm_comp,
                encoded: true,
            },
        })
    });

    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&pixels, 6);
    let mut new_dict = CosDict::new();
    new_dict.set(b"Type".to_vec(), CosObj::Name(b"XObject".to_vec()));
    new_dict.set(b"Subtype".to_vec(), CosObj::Name(b"Image".to_vec()));
    new_dict.set(b"Width".to_vec(), CosObj::Int(w as i64));
    new_dict.set(b"Height".to_vec(), CosObj::Int(h as i64));
    new_dict.set(b"BitsPerComponent".to_vec(), CosObj::Int(8));
    new_dict.set(b"ColorSpace".to_vec(), CosObj::Name(mode.pdf_name().to_vec()));
    new_dict.set(b"Filter".to_vec(), CosObj::Name(b"FlateDecode".to_vec()));
    new_dict.set(b"Length".to_vec(), CosObj::Int(compressed.len() as i64));
    if let Some(sm_id) = redacted_smask_id {
        new_dict.set(b"SMask".to_vec(), CosObj::Ref(sm_id));
    }

    container.alloc_object(CosObj::Stream {
        dict: new_dict,
        data: StreamData::Owned {
            bytes: compressed,
            encoded: true,
        },
    })
}

/// Destructively redact a PDF inline image (`BI ... ID <bytes> EI`) by decoding its
/// pixels, blacking out all intersecting `unit_rects`, and promoting the redacted
/// result to a regular `FlateDecode` Image XObject (avoiding any `EI` delimiter hazard).
fn redact_inline_image_pixels(
    container: &mut PdfContainer,
    raw_after_bi: &[u8],
    unit_rects: &[PdfRect],
    image_decoder: Option<ImageDecoder<'_>>,
) -> Option<ObjectId> {
    let mut lexer = Lexer::new(raw_after_bi, 0);
    let mut dict = CosDict::new();

    let mut data_start = loop {
        match lexer.next_token() {
            Ok(Token::Keyword(kw)) if kw == b"ID" => break lexer.pos,
            Ok(Token::Obj(CosObj::Name(key))) => {
                let Ok(Token::Obj(val)) = lexer.next_token() else {
                    return None;
                };
                dict.set(key, val);
            }
            _ => return None,
        }
    };
    // PDF ISO 32000-1 §8.9.7: single whitespace character follows `ID` (`\r\n` counts as one).
    if raw_after_bi.get(data_start) == Some(&b'\r')
        && raw_after_bi.get(data_start + 1) == Some(&b'\n')
    {
        data_start += 2;
    } else if raw_after_bi
        .get(data_start)
        .is_some_and(|b| b.is_ascii_whitespace())
    {
        data_start += 1;
    }

    // Strip trailing `EI` and its preceding whitespace separator.
    let mut data_end = raw_after_bi.len();
    while data_end > data_start && raw_after_bi[data_end - 1].is_ascii_whitespace() {
        data_end -= 1;
    }
    if data_end >= data_start + 2 && &raw_after_bi[data_end - 2..data_end] == b"EI" {
        data_end -= 2;
        if data_end > data_start && raw_after_bi[data_end - 1].is_ascii_whitespace() {
            data_end -= 1;
            if data_end > data_start
                && raw_after_bi[data_end] == b'\n'
                && raw_after_bi[data_end - 1] == b'\r'
            {
                data_end -= 1;
            }
        }
    }
    let raw_data = raw_after_bi.get(data_start..data_end)?;

    let width = dict
        .get(b"W")
        .or_else(|| dict.get(b"Width"))
        .and_then(cos_i64)
        .unwrap_or(0) as usize;
    let height = dict
        .get(b"H")
        .or_else(|| dict.get(b"Height"))
        .and_then(cos_i64)
        .unwrap_or(0) as usize;
    if width == 0 || height == 0 || width.saturating_mul(height) > 64_000_000 {
        return None;
    }
    let bpc = dict
        .get(b"BPC")
        .or_else(|| dict.get(b"BitsPerComponent"))
        .and_then(cos_i64)
        .unwrap_or(8);

    let cs_name = dict
        .get(b"CS")
        .or_else(|| dict.get(b"ColorSpace"))
        .and_then(|o| match o {
            CosObj::Name(n) => Some(n.as_slice()),
            CosObj::Array(a) => a.first().and_then(|x| match x {
                CosObj::Name(n) => Some(n.as_slice()),
                _ => None,
            }),
            _ => None,
        });
    let color_mode = match cs_name {
        Some(b"G") | Some(b"DeviceGray") => Some(ImageColorMode::Gray),
        Some(b"RGB") | Some(b"DeviceRGB") => Some(ImageColorMode::Rgb),
        Some(b"CMYK") | Some(b"DeviceCMYK") => Some(ImageColorMode::Cmyk),
        _ => None,
    };

    let filter_names: Vec<Vec<u8>> = match dict.get(b"F").or_else(|| dict.get(b"Filter")) {
        Some(CosObj::Name(n)) => vec![n.clone()],
        Some(CosObj::Array(arr)) => arr
            .iter()
            .filter_map(|o| match o {
                CosObj::Name(n) => Some(n.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };

    let decoded: Option<(usize, usize, ImageColorMode, Vec<u8>)> = if bpc == 8
        && (filter_names.is_empty()
            || (filter_names.len() == 1
                && (filter_names[0] == b"Fl" || filter_names[0] == b"FlateDecode")))
    {
        if let Some(mode) = color_mode {
            let inflated = if filter_names.is_empty() {
                Some(raw_data.to_vec())
            } else {
                miniz_oxide::inflate::decompress_to_vec_zlib(raw_data).ok()
            };
            inflated.and_then(|bytes| {
                let predictor = dict
                    .get(b"DP")
                    .or_else(|| dict.get(b"DecodeParms"))
                    .and_then(|o| o.as_dict())
                    .and_then(|dp| dp.get(b"Predictor").and_then(cos_i64))
                    .unwrap_or(1);
                let expected = width.checked_mul(height)?.checked_mul(mode.components())?;
                let pixels = if predictor >= 10 {
                    unfilter_png_predictor(&bytes, width, height, mode.components())?
                } else if bytes.len() >= expected {
                    bytes[..expected].to_vec()
                } else {
                    return None;
                };
                Some((width, height, mode, pixels))
            })
        } else {
            None
        }
    } else {
        None
    };

    let decoded = match decoded {
        Some(d) => Some(d),
        None => image_decoder.and_then(|decoder| {
            decoder(raw_data).and_then(|img| {
                let w = img.width as usize;
                let h = img.height as usize;
                if w > 0 && h > 0 && img.rgb.len() == w.checked_mul(h)?.checked_mul(3)? {
                    Some((w, h, ImageColorMode::Rgb, img.rgb))
                } else {
                    None
                }
            })
        }),
    };

    let (w, h, mode, pixels) = decoded?;
    Some(black_out_pixels_to_image_xobject(
        container, w, h, mode, pixels, unit_rects,
    ))
}

struct StreamRedactionOutcome {
    bytes: Vec<u8>,
    removed_text_ops: usize,
    removed_glyphs: usize,
    redacted_form_xobjects: usize,
    redacted_images: usize,
    removed_vector_paths: usize,
    stripped_hidden_entries: usize,
    unremovable: Vec<String>,
    replaced_xobjects: HashMap<Vec<u8>, ObjectId>,
}

struct PendingSubpath {
    ops: Vec<ContentOp>,
    bbox: Option<PdfRect>,
}

impl PendingSubpath {
    fn new() -> Self {
        Self {
            ops: Vec::new(),
            bbox: None,
        }
    }

    fn expand_point(&mut self, x: f32, y: f32) {
        self.bbox = Some(match self.bbox {
            None => PdfRect {
                x0: x,
                y0: y,
                x1: x,
                y1: y,
            },
            Some(b) => PdfRect {
                x0: b.x0.min(x),
                y0: b.y0.min(y),
                x1: b.x1.max(x),
                y1: b.y1.max(y),
            },
        });
    }

    fn expand_rect(&mut self, r: PdfRect) {
        self.expand_point(r.x0, r.y0);
        self.expand_point(r.x1, r.y1);
    }
}

fn write_content_op(item: &ContentOp, out: &mut Vec<u8>) {
    for operand in &item.operands {
        write_cos(operand, &[], out);
        out.push(b' ');
    }
    out.extend_from_slice(&item.op);
    out.push(b'\n');
}

fn flush_subpaths(pending: &mut Vec<PendingSubpath>, out: &mut Vec<u8>) {
    for sp in pending.drain(..) {
        for op in &sp.ops {
            write_content_op(op, out);
        }
    }
}

fn strip_actual_text_from_dict(dict: &mut CosDict) -> usize {
    let mut removed = 0usize;
    for key in [b"ActualText".as_slice(), b"Alt", b"E"] {
        if dict.remove(key).is_some() {
            removed += 1;
        }
    }
    removed
}

fn strip_properties_actual_text(
    container: &mut PdfContainer,
    resources_obj: Option<&CosObj>,
) -> Option<(CosDict, usize)> {
    let res_obj = resources_obj?;
    let mut res_dict = container.deref(res_obj).ok()?.as_dict()?.clone();
    let props_entry = res_dict.get(b"Properties")?.clone();
    let mut props_dict = container.deref(&props_entry).ok()?.as_dict()?.clone();
    let mut removed = 0usize;
    let keys: Vec<Vec<u8>> = props_dict.entries().iter().map(|(k, _)| k.clone()).collect();
    for key in keys {
        let Some(val) = props_dict.get(&key).cloned() else {
            continue;
        };
        if let Ok(resolved) = container.deref(&val)
            && let Some(mut pdict) = resolved.as_dict().cloned()
        {
            let r = strip_actual_text_from_dict(&mut pdict);
            if r > 0 {
                removed += r;
                props_dict.set(key, CosObj::Dict(pdict));
            }
        }
    }
    if removed > 0 {
        res_dict.set(b"Properties".to_vec(), CosObj::Dict(props_dict));
        Some((res_dict, removed))
    } else {
        None
    }
}

fn redact_stream_surgical(
    container: &mut PdfContainer,
    stream: &[u8],
    resources_obj: Option<&CosObj>,
    visible_rects: &[PdfRect],
    silent_rects: &[PdfRect],
    page_area: f32,
    opts: RedactionOptions,
    image_decoder: Option<ImageDecoder<'_>>,
    depth: usize,
) -> Result<StreamRedactionOutcome> {
    let fonts = parse_resource_fonts(container, resources_obj);
    let xobjects = collect_xobject_infos(container, resources_obj);
    let ops: Vec<ContentOp> = parse_content_ops(stream);

    let mut all_rects: Vec<PdfRect> = Vec::with_capacity(visible_rects.len() + silent_rects.len());
    all_rects.extend_from_slice(visible_rects);
    all_rects.extend_from_slice(silent_rects);
    let rects = all_rects.as_slice();

    let mut out = Vec::with_capacity(stream.len() + visible_rects.len() * 64);
    let mut stack: Vec<TextGState> = Vec::new();
    let mut gs = TextGState::default();
    let mut tm = Matrix::identity();
    let mut tlm = Matrix::identity();
    let mut removed_text_ops = 0usize;
    let mut removed_glyphs = 0usize;
    let mut redacted_form_xobjects = 0usize;
    let mut redacted_images = 0usize;
    let mut removed_vector_paths = 0usize;
    let mut stripped_hidden_entries = 0usize;
    let mut unremovable = Vec::new();
    let mut replaced_xobjects: HashMap<Vec<u8>, ObjectId> = HashMap::new();
    let mut inline_img_counter = 0usize;
    let default_font = FontMetrics::default();

    // Subpath accumulator for vector redaction (stamps, handwritten signatures, outlined glyphs).
    let mut pending_subpaths: Vec<PendingSubpath> = Vec::new();
    let mut in_clip_path = false;

    // Collect per-XObject hits in local space so an XObject drawn once or multiple times
    // has all intersecting regions redacted together.
    let mut form_local_rects: HashMap<Vec<u8>, (ObjectId, Vec<PdfRect>)> = HashMap::new();
    let mut image_unit_rects: HashMap<Vec<u8>, (ObjectId, Vec<PdfRect>)> = HashMap::new();

    for mut item in ops {
        let op = item.op.as_slice();

        // Path construction operators: buffer subpaths when vector path redaction is enabled.
        if opts.redact_vector_paths && !rects.is_empty() {
            match op {
                b"m" if item.operands.len() >= 2 => {
                    let mut sp = PendingSubpath::new();
                    if let (Some(x), Some(y)) =
                        (item.operands[0].as_f64(), item.operands[1].as_f64())
                    {
                        let (tx, ty) = gs.ctm.transform_point(x as f32, y as f32);
                        sp.expand_point(tx, ty);
                    }
                    sp.ops.push(item);
                    pending_subpaths.push(sp);
                    continue;
                }
                b"re" if item.operands.len() >= 4 => {
                    let mut sp = PendingSubpath::new();
                    if let (Some(x), Some(y), Some(w), Some(h)) = (
                        item.operands[0].as_f64(),
                        item.operands[1].as_f64(),
                        item.operands[2].as_f64(),
                        item.operands[3].as_f64(),
                    ) {
                        let r = PdfRect {
                            x0: (x as f32).min((x + w) as f32),
                            y0: (y as f32).min((y + h) as f32),
                            x1: (x as f32).max((x + w) as f32),
                            y1: (y as f32).max((y + h) as f32),
                        };
                        sp.expand_rect(transformed_bbox(gs.ctm, r));
                    }
                    sp.ops.push(item);
                    pending_subpaths.push(sp);
                    continue;
                }
                b"l" if item.operands.len() >= 2 => {
                    if pending_subpaths.is_empty() {
                        pending_subpaths.push(PendingSubpath::new());
                    }
                    let sp = pending_subpaths.last_mut().unwrap();
                    if let (Some(x), Some(y)) =
                        (item.operands[0].as_f64(), item.operands[1].as_f64())
                    {
                        let (tx, ty) = gs.ctm.transform_point(x as f32, y as f32);
                        sp.expand_point(tx, ty);
                    }
                    sp.ops.push(item);
                    continue;
                }
                b"c" if item.operands.len() >= 6 => {
                    if pending_subpaths.is_empty() {
                        pending_subpaths.push(PendingSubpath::new());
                    }
                    let sp = pending_subpaths.last_mut().unwrap();
                    for pair in [(0, 1), (2, 3), (4, 5)] {
                        if let (Some(x), Some(y)) =
                            (item.operands[pair.0].as_f64(), item.operands[pair.1].as_f64())
                        {
                            let (tx, ty) = gs.ctm.transform_point(x as f32, y as f32);
                            sp.expand_point(tx, ty);
                        }
                    }
                    sp.ops.push(item);
                    continue;
                }
                b"v" | b"y" if item.operands.len() >= 4 => {
                    if pending_subpaths.is_empty() {
                        pending_subpaths.push(PendingSubpath::new());
                    }
                    let sp = pending_subpaths.last_mut().unwrap();
                    for pair in [(0, 1), (2, 3)] {
                        if let (Some(x), Some(y)) =
                            (item.operands[pair.0].as_f64(), item.operands[pair.1].as_f64())
                        {
                            let (tx, ty) = gs.ctm.transform_point(x as f32, y as f32);
                            sp.expand_point(tx, ty);
                        }
                    }
                    sp.ops.push(item);
                    continue;
                }
                b"h" => {
                    if !pending_subpaths.is_empty() {
                        pending_subpaths.last_mut().unwrap().ops.push(item);
                        continue;
                    }
                }
                b"W" | b"W*" => {
                    // Never drop clipping paths!
                    flush_subpaths(&mut pending_subpaths, &mut out);
                    in_clip_path = true;
                    write_content_op(&item, &mut out);
                    continue;
                }
                b"n" => {
                    flush_subpaths(&mut pending_subpaths, &mut out);
                    in_clip_path = false;
                    write_content_op(&item, &mut out);
                    continue;
                }
                b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => {
                    if !in_clip_path && !pending_subpaths.is_empty() {
                        let mut kept: Vec<PendingSubpath> = Vec::new();
                        let mut dropped = 0usize;
                        for sp in pending_subpaths.drain(..) {
                            let is_hit = sp.bbox.is_some_and(|b| {
                                let area = b.width() * b.height();
                                // Keep full-page background fills (>75% of page area) intact.
                                let is_page_bg = page_area > 1.0 && area > page_area * 0.75;
                                !is_page_bg && rects.iter().any(|r| rects_intersect(b, *r))
                            });
                            if is_hit {
                                dropped += 1;
                            } else {
                                kept.push(sp);
                            }
                        }
                        if dropped > 0 {
                            removed_vector_paths += dropped;
                            if !kept.is_empty() {
                                flush_subpaths(&mut kept, &mut out);
                                write_content_op(&item, &mut out);
                            }
                            continue;
                        }
                        flush_subpaths(&mut kept, &mut out);
                    } else {
                        flush_subpaths(&mut pending_subpaths, &mut out);
                        in_clip_path = false;
                    }
                    write_content_op(&item, &mut out);
                    continue;
                }
                _ => {
                    if !pending_subpaths.is_empty() {
                        flush_subpaths(&mut pending_subpaths, &mut out);
                    }
                }
            }
        }

        if op == b"BI_RAW" {
            let bbox = transformed_bbox(gs.ctm, UNIT_SQUARE);
            let hitting: Vec<PdfRect> = rects
                .iter()
                .copied()
                .filter(|r| rects_intersect(bbox, *r))
                .collect();
            if !hitting.is_empty() {
                if opts.redact_images
                    && let Some(CosObj::Str(CosString::Literal(raw))) = item.operands.first()
                    && let Some(inv) = gs.ctm.inverse()
                {
                    let unit_rects: Vec<PdfRect> =
                        hitting.iter().map(|hr| transformed_bbox(inv, *hr)).collect();
                    if let Some(new_img_id) =
                        redact_inline_image_pixels(container, raw, &unit_rects, image_decoder)
                    {
                        let xobj_name =
                            format!("XO_SoraneRI_{depth}_{inline_img_counter}").into_bytes();
                        inline_img_counter += 1;
                        redacted_images += 1;
                        replaced_xobjects.insert(xobj_name.clone(), new_img_id);
                        out.push(b'/');
                        out.extend_from_slice(&xobj_name);
                        out.extend_from_slice(b" Do\n");
                        continue;
                    }
                }
                unremovable.push("an inline image".to_string());
            }
            out.extend_from_slice(b"BI");
            if let Some(CosObj::Str(CosString::Literal(raw))) = item.operands.first() {
                out.extend_from_slice(raw);
            }
            out.push(b'\n');
            continue;
        }

        // Strip /ActualText, /Alt, /E from Marked Content BDC inline dictionaries so
        // accessibility / tag metadata cannot leak redacted text.
        if op == b"BDC"
            && opts.strip_metadata
            && let Some(CosObj::Dict(dict)) = item.operands.get_mut(1)
        {
            stripped_hidden_entries += strip_actual_text_from_dict(dict);
        }

        match op {
            b"q" => stack.push(gs.clone()),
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
                if let CosObj::Name(fname) = &item.operands[0] {
                    gs.font_name = Some(fname.clone());
                }
                if let Some(sz) = item.operands[1].as_f64() {
                    gs.font_size = (sz as f32).abs().max(0.1);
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
            b"Tc" if !item.operands.is_empty() => {
                if let Some(c) = item.operands[0].as_f64() {
                    gs.char_space = c as f32;
                }
            }
            b"Tw" if !item.operands.is_empty() => {
                if let Some(w) = item.operands[0].as_f64() {
                    gs.word_space = w as f32;
                }
            }
            b"Ts" if !item.operands.is_empty() => {
                if let Some(r) = item.operands[0].as_f64() {
                    gs.rise = r as f32;
                }
            }
            b"Tj" | b"'" | b"\"" => {
                if op == b"\"" && item.operands.len() >= 3 {
                    if let Some(aw) = item.operands[0].as_f64() {
                        gs.word_space = aw as f32;
                    }
                    if let Some(ac) = item.operands[1].as_f64() {
                        gs.char_space = ac as f32;
                    }
                }
                if op == b"'" || op == b"\"" {
                    let m = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, -gs.leading]);
                    tlm = m.mul(tlm);
                    tm = tlm;
                }
                let metrics = gs
                    .font_name
                    .as_ref()
                    .and_then(|n| fonts.get(n))
                    .unwrap_or(&default_font);
                if let Some(CosObj::Str(s)) = item.operands.last() {
                    let (kept_elems, removed_cnt, (total_dx, total_dy)) =
                        redact_cos_string_glyphs(s, metrics, &gs, tm, rects);
                    tm = Matrix([1.0, 0.0, 0.0, 1.0, total_dx, total_dy]).mul(tm);
                    if removed_cnt > 0 {
                        removed_text_ops += 1;
                        removed_glyphs += removed_cnt;
                        if op == b"\"" && item.operands.len() >= 3 {
                            write_cos(&item.operands[0], &[], &mut out);
                            out.extend_from_slice(b" Tw ");
                            write_cos(&item.operands[1], &[], &mut out);
                            out.extend_from_slice(b" Tc\n");
                        }
                        if op == b"'" || op == b"\"" {
                            out.extend_from_slice(b"T*\n");
                        }
                        if kept_elems.iter().any(|o| matches!(o, CosObj::Str(_))) {
                            write_cos(&CosObj::Array(kept_elems), &[], &mut out);
                            out.extend_from_slice(b" TJ\n");
                        }
                        continue;
                    }
                }
            }
            b"TJ" => {
                if let Some(CosObj::Array(arr)) = item.operands.first() {
                    let metrics = gs
                        .font_name
                        .as_ref()
                        .and_then(|n| fonts.get(n))
                        .unwrap_or(&default_font);
                    let mut kept_arr: Vec<CosObj> = Vec::with_capacity(arr.len());
                    let mut local_tm = tm;
                    let mut removed_in_op = 0usize;
                    for elem in arr {
                        match elem {
                            CosObj::Str(s) => {
                                let (sub_elems, rem, (dx, dy)) =
                                    redact_cos_string_glyphs(s, metrics, &gs, local_tm, rects);
                                local_tm = Matrix([1.0, 0.0, 0.0, 1.0, dx, dy]).mul(local_tm);
                                if rem > 0 {
                                    removed_in_op += rem;
                                    kept_arr.extend(sub_elems);
                                } else {
                                    kept_arr.push(elem.clone());
                                }
                            }
                            other => {
                                if let Some(n) = other.as_f64() {
                                    if metrics.is_vertical {
                                        let dy = -(n as f32 / 1000.0) * gs.font_size;
                                        local_tm =
                                            Matrix([1.0, 0.0, 0.0, 1.0, 0.0, dy]).mul(local_tm);
                                    } else {
                                        let dx = -(n as f32 / 1000.0)
                                            * gs.font_size
                                            * (gs.h_scale / 100.0);
                                        local_tm =
                                            Matrix([1.0, 0.0, 0.0, 1.0, dx, 0.0]).mul(local_tm);
                                    }
                                }
                                kept_arr.push(other.clone());
                            }
                        }
                    }
                    tm = local_tm;
                    if removed_in_op > 0 {
                        removed_text_ops += 1;
                        removed_glyphs += removed_in_op;
                        if kept_arr.iter().any(|o| matches!(o, CosObj::Str(_))) {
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
                    && let Some(info) = xobjects.get(name)
                {
                    match info {
                        XObjectInfo::Image { obj_id } => {
                            let bbox = transformed_bbox(gs.ctm, UNIT_SQUARE);
                            let hitting: Vec<PdfRect> = rects
                                .iter()
                                .copied()
                                .filter(|r| rects_intersect(bbox, *r))
                                .collect();
                            if !hitting.is_empty() {
                                if opts.redact_images
                                    && let (Some(id), Some(inv)) = (*obj_id, gs.ctm.inverse())
                                {
                                    let entry = image_unit_rects
                                        .entry(name.to_vec())
                                        .or_insert_with(|| (id, Vec::new()));
                                    for hr in hitting {
                                        entry.1.push(transformed_bbox(inv, hr));
                                    }
                                } else {
                                    unremovable.push(format!(
                                        "the image /{}",
                                        String::from_utf8_lossy(name)
                                    ));
                                }
                            }
                        }
                        XObjectInfo::Form {
                            obj_id,
                            bbox,
                            matrix,
                        } => {
                            let combined = matrix.mul(gs.ctm);
                            let world_bbox = transformed_bbox(combined, *bbox);
                            let hitting: Vec<PdfRect> = rects
                                .iter()
                                .copied()
                                .filter(|r| rects_intersect(world_bbox, *r))
                                .collect();
                            if !hitting.is_empty() {
                                if opts.redact_form_xobjects
                                    && depth < MAX_FORM_RECURSION_DEPTH
                                    && let (Some(id), Some(inv)) = (*obj_id, combined.inverse())
                                {
                                    let entry = form_local_rects
                                        .entry(name.to_vec())
                                        .or_insert_with(|| (id, Vec::new()));
                                    for hr in hitting {
                                        entry.1.push(transformed_bbox(inv, hr));
                                    }
                                } else {
                                    unremovable.push(format!(
                                        "the form XObject /{}",
                                        String::from_utf8_lossy(name)
                                    ));
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }

        write_content_op(&item, &mut out);
    }

    // Flush any dangling path construction ops at EOF.
    flush_subpaths(&mut pending_subpaths, &mut out);

    // Recursively redact intersecting Form XObjects (cloning to new object IDs).
    for (name, (orig_id, local_rects)) in form_local_rects {
        let resolved = container.resolve(orig_id)?;
        let CosObj::Stream { mut dict, data } = resolved else {
            unremovable.push(format!(
                "the form XObject /{}",
                String::from_utf8_lossy(&name)
            ));
            continue;
        };
        let raw_form = decode_stream_bytes(&dict, &data, container.raw_bytes())?;
        let form_res = dict.get(b"Resources").cloned().or_else(|| resources_obj.cloned());
        let form_area = dict
            .get_array(b"BBox")
            .and_then(parse_pdf_rect)
            .map(|r| r.width() * r.height())
            .unwrap_or(page_area);
        let mut inner_opts = opts;
        // Black boxes are drawn on the outer page (so form clipping/transforms don't distort them).
        inner_opts.draw_black_box = false;
        let sub = redact_stream_surgical(
            container,
            &raw_form,
            form_res.as_ref(),
            &local_rects,
            &[],
            form_area,
            inner_opts,
            image_decoder,
            depth + 1,
        )?;
        if !sub.unremovable.is_empty() {
            unremovable.extend(sub.unremovable);
            continue;
        }
        removed_text_ops += sub.removed_text_ops;
        removed_glyphs += sub.removed_glyphs;
        redacted_form_xobjects += 1 + sub.redacted_form_xobjects;
        redacted_images += sub.redacted_images;
        removed_vector_paths += sub.removed_vector_paths;
        stripped_hidden_entries += sub.stripped_hidden_entries;

        if !sub.replaced_xobjects.is_empty() {
            let updated_res = apply_xobject_replacements(
                container,
                form_res.as_ref(),
                &sub.replaced_xobjects,
            );
            dict.set(b"Resources".to_vec(), CosObj::Dict(updated_res));
        }
        if opts.strip_metadata
            && let Some((cleaned_res, removed_props)) =
                strip_properties_actual_text(container, dict.get(b"Resources").cloned().as_ref())
        {
            dict.set(b"Resources".to_vec(), CosObj::Dict(cleaned_res));
            stripped_hidden_entries += removed_props;
        }
        let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&sub.bytes, 6);
        dict.set(b"Filter".to_vec(), CosObj::Name(b"FlateDecode".to_vec()));
        dict.remove(b"DecodeParms");
        dict.set(b"Length".to_vec(), CosObj::Int(compressed.len() as i64));
        let new_form_id = container.alloc_object(CosObj::Stream {
            dict,
            data: StreamData::Owned {
                bytes: compressed,
                encoded: true,
            },
        });
        replaced_xobjects.insert(name, new_form_id);
    }

    // Destructively redact intersecting Image XObjects.
    for (name, (orig_id, unit_rects)) in image_unit_rects {
        match redact_image_xobject_pixels(container, orig_id, &unit_rects, image_decoder)? {
            Some(new_img_id) => {
                redacted_images += 1;
                replaced_xobjects.insert(name, new_img_id);
            }
            None => {
                unremovable.push(format!(
                    "the image /{} (unsupported pixel encoding)",
                    String::from_utf8_lossy(&name)
                ));
            }
        }
    }

    if opts.draw_black_box {
        use std::io::Write as _;
        for r in visible_rects {
            let w = (r.x1 - r.x0).max(0.5);
            let h = (r.y1 - r.y0).max(0.5);
            let _ = writeln!(
                out,
                "q 0 0 0 rg {:.3} {:.3} {:.3} {:.3} re f Q",
                r.x0, r.y0, w, h
            );
        }
    }

    Ok(StreamRedactionOutcome {
        bytes: out,
        removed_text_ops,
        removed_glyphs,
        redacted_form_xobjects,
        redacted_images,
        removed_vector_paths,
        stripped_hidden_entries,
        unremovable,
        replaced_xobjects,
    })
}

fn apply_xobject_replacements(
    container: &mut PdfContainer,
    resources_obj: Option<&CosObj>,
    replacements: &HashMap<Vec<u8>, ObjectId>,
) -> CosDict {
    let mut res_dict = resources_obj
        .and_then(|o| container.deref(o).ok())
        .and_then(|o| o.as_dict().cloned())
        .unwrap_or_default();
    let mut xobjs = res_dict
        .get(b"XObject")
        .cloned()
        .and_then(|o| container.deref(&o).ok())
        .and_then(|o| o.as_dict().cloned())
        .unwrap_or_default();
    for (name, new_id) in replacements {
        xobjs.set(name.clone(), CosObj::Ref(*new_id));
    }
    res_dict.set(b"XObject".to_vec(), CosObj::Dict(xobjs));
    res_dict
}

/// Compute up to 4 outer-margin strip rectangles covering `MediaBox \ CropBox`
/// so hidden off-page content lurking outside `/CropBox` can be silently purged.
fn outside_cropbox_rects(page_info: &PageInfo) -> Vec<PdfRect> {
    let mb = page_info.media_box;
    let cb = page_info.crop_box;
    let mut strips = Vec::new();
    const EPS: f32 = 0.5;
    if cb.x0 - mb.x0 > EPS {
        strips.push(PdfRect {
            x0: mb.x0,
            y0: mb.y0,
            x1: cb.x0,
            y1: mb.y1,
        });
    }
    if mb.x1 - cb.x1 > EPS {
        strips.push(PdfRect {
            x0: cb.x1,
            y0: mb.y0,
            x1: mb.x1,
            y1: mb.y1,
        });
    }
    if cb.y0 - mb.y0 > EPS {
        strips.push(PdfRect {
            x0: cb.x0,
            y0: mb.y0,
            x1: cb.x1,
            y1: cb.y0,
        });
    }
    if mb.y1 - cb.y1 > EPS {
        strips.push(PdfRect {
            x0: cb.x0,
            y0: cb.y1,
            x1: cb.x1,
            y1: mb.y1,
        });
    }
    strips
}

/// Redact rectangular regions on specified 1-based pages using glyph-level
/// surgical removal, optional recursive Form XObject rewriting, destructive
/// Image XObject / inline image pixel blacking, vector subpath removal,
/// `/CropBox` outside-area cleanup, and complete hidden metadata purging.
///
/// If the source PDF is encrypted with an empty user password (e.g. owner-only
/// permission lock), it is automatically decrypted to a clean unencrypted output.
/// For user-password-protected PDFs, use [`redact_boxes_with_password_and_decoder`].
pub fn redact_boxes_with_decoder(
    bytes: &[u8],
    boxes: &[RedactionBox],
    opts: RedactionOptions,
    image_decoder: Option<ImageDecoder<'_>>,
) -> Result<(Vec<u8>, RedactionReport)> {
    redact_boxes_with_password_and_decoder(bytes, None, boxes, opts, image_decoder)
}

/// As [`redact_boxes_with_decoder`], first unlocking an encrypted source PDF with
/// `password` (or empty password if `None`) and emitting an unencrypted single-revision
/// PDF ready for Freedom of Information public disclosure.
pub fn redact_boxes_with_password_and_decoder(
    bytes: &[u8],
    password: Option<&str>,
    boxes: &[RedactionBox],
    opts: RedactionOptions,
    image_decoder: Option<ImageDecoder<'_>>,
) -> Result<(Vec<u8>, RedactionReport)> {
    let mut container = PdfContainer::from_bytes_with_password(
        bytes.to_vec(),
        password.unwrap_or(""),
    )?;
    if container.is_encrypted() {
        container.clear_output_encryption();
        let decrypted = container.save(crate::container::SaveMode::FullRewrite)?;
        container = PdfContainer::from_bytes(decrypted)?;
    }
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

    for page_idx in 0..page_count {
        let visible_rects = by_page.get(&page_idx).map(Vec::as_slice).unwrap_or(&[]);
        let silent_rects = if opts.redact_outside_cropbox {
            outside_cropbox_rects(&pages[page_idx])
        } else {
            Vec::new()
        };
        let needs_page_pass = !visible_rects.is_empty()
            || !silent_rects.is_empty()
            || opts.strip_all_annotations
            || opts.strip_metadata;
        if !needs_page_pass {
            continue;
        }

        let page_id = pages[page_idx].object_id;
        let page_obj = container.resolve(page_id)?;
        let mut page_dict = page_obj
            .as_dict()
            .cloned()
            .ok_or_else(|| Error::new("page is not a dictionary"))?;
        let mut page_modified = false;

        // Count & remove page-level hidden entries when strip_metadata is active.
        if opts.strip_metadata {
            for key in [
                b"Thumb".as_slice(),
                b"Metadata",
                b"PieceInfo",
                b"B",
                b"AA",
                b"StructParents",
            ] {
                if page_dict.remove(key).is_some() {
                    report.stripped_hidden_entries += 1;
                    page_modified = true;
                }
            }
        }

        // 1. Decode and surgically redact /Contents (and optionally Form/Image XObjects,
        //    vector paths, BDC ActualText/Alt, and off-CropBox margins).
        let raw_content = read_page_contents(&mut container, &page_dict)?;
        let res_obj = resolve_inherited_resources(&mut container, page_id)?;
        let page_area = pages[page_idx].media_box.width() * pages[page_idx].media_box.height();
        let outcome = redact_stream_surgical(
            &mut container,
            &raw_content,
            res_obj.as_ref(),
            visible_rects,
            &silent_rects,
            page_area,
            opts,
            image_decoder,
            0,
        )?;
        if let Some(what) = outcome.unremovable.first() {
            return Err(Error::new(format!(
                "redaction on page {} overlaps {what}, whose content cannot be removed; the PDF was not redacted",
                page_idx + 1
            )));
        }

        let stream_changed = !visible_rects.is_empty()
            || outcome.removed_text_ops > 0
            || outcome.removed_glyphs > 0
            || outcome.redacted_form_xobjects > 0
            || outcome.redacted_images > 0
            || outcome.removed_vector_paths > 0
            || outcome.stripped_hidden_entries > 0;

        report.removed_text_ops += outcome.removed_text_ops;
        report.removed_glyphs += outcome.removed_glyphs;
        report.redacted_form_xobjects += outcome.redacted_form_xobjects;
        report.redacted_images += outcome.redacted_images;
        report.removed_vector_paths += outcome.removed_vector_paths;
        report.stripped_hidden_entries += outcome.stripped_hidden_entries;

        if !outcome.replaced_xobjects.is_empty() {
            let updated_res = apply_xobject_replacements(
                &mut container,
                res_obj.as_ref(),
                &outcome.replaced_xobjects,
            );
            page_dict.set(b"Resources".to_vec(), CosObj::Dict(updated_res));
            page_modified = true;
        }
        if opts.strip_metadata {
            let cur_res = page_dict
                .get(b"Resources")
                .cloned()
                .or_else(|| res_obj.clone());
            if let Some((cleaned_res, removed_props)) =
                strip_properties_actual_text(&mut container, cur_res.as_ref())
            {
                page_dict.set(b"Resources".to_vec(), CosObj::Dict(cleaned_res));
                report.stripped_hidden_entries += removed_props;
                page_modified = true;
            }
        }

        if stream_changed {
            let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&outcome.bytes, 6);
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
            page_modified = true;
        }

        // 2. Remove /Annots (all annotations in FOI mode, or only intersecting ones otherwise).
        if let Some(annots_obj) = page_dict.get(b"Annots").cloned() {
            let resolved_annots = container.deref(&annots_obj)?;
            if let CosObj::Array(arr) = resolved_annots {
                if opts.strip_all_annotations {
                    if !arr.is_empty() {
                        report.removed_annots += arr.len();
                    }
                    page_dict.remove(b"Annots");
                    page_modified = true;
                } else if !visible_rects.is_empty() || !silent_rects.is_empty() {
                    let mut kept = Vec::with_capacity(arr.len());
                    for item in arr {
                        let annot_obj = container.deref(&item)?;
                        let intersects = annot_obj
                            .as_dict()
                            .and_then(|d| d.get_array(b"Rect"))
                            .and_then(parse_pdf_rect)
                            .is_some_and(|r| {
                                visible_rects.iter().any(|rb| rects_intersect(r, *rb))
                                    || silent_rects.iter().any(|rb| rects_intersect(r, *rb))
                            });
                        if intersects {
                            report.removed_annots += 1;
                            page_modified = true;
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
        }

        if page_modified {
            container.set_object(page_id, CosObj::Dict(page_dict));
        }
        if !visible_rects.is_empty() {
            report.redacted_pages += 1;
            report.boxes_applied += visible_rects.len();
        }
    }

    // Full rewrite via transform_pages to purge old streams/XObjects and optionally metadata.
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

/// Convert a top-down scene rectangle (viewer / `PageTextIndex` coordinates) to
/// PDF user-space coordinates (bottom-up, accounting for `/CropBox` and `/Rotate`).
pub fn scene_rect_to_pdf_rect(r: PdfRect, page_info: &PageInfo) -> PdfRect {
    let cb = page_info.crop_box;
    match page_info.rotate % 360 {
        90 => PdfRect {
            x0: cb.x0 + r.y0,
            y0: cb.y1 - r.x1,
            x1: cb.x0 + r.y1,
            y1: cb.y1 - r.x0,
        },
        180 => PdfRect {
            x0: cb.x1 - r.x1,
            y0: cb.y0 + r.y0,
            x1: cb.x1 - r.x0,
            y1: cb.y0 + r.y1,
        },
        270 => PdfRect {
            x0: cb.x1 - r.y1,
            y0: cb.y0 + r.x0,
            x1: cb.x1 - r.y0,
            y1: cb.y0 + r.x1,
        },
        _ => PdfRect {
            x0: cb.x0 + r.x0,
            y0: cb.y1 - r.y1,
            x1: cb.x0 + r.x1,
            y1: cb.y1 - r.y0,
        },
    }
}

/// Convert a PDF user-space rectangle back to top-down scene coordinates
/// (inverse of [`scene_rect_to_pdf_rect`], used for canvas overlay previews).
pub fn pdf_rect_to_scene_rect(r: PdfRect, page_info: &PageInfo) -> PdfRect {
    let cb = page_info.crop_box;
    match page_info.rotate % 360 {
        90 => PdfRect {
            x0: cb.y1 - r.y1,
            y0: r.x0 - cb.x0,
            x1: cb.y1 - r.y0,
            y1: r.x1 - cb.x0,
        },
        180 => PdfRect {
            x0: cb.x1 - r.x1,
            y0: r.y0 - cb.y0,
            x1: cb.x1 - r.x0,
            y1: r.y1 - cb.y0,
        },
        270 => PdfRect {
            x0: r.y0 - cb.y0,
            y0: cb.x1 - r.x1,
            x1: r.y1 - cb.y0,
            y1: cb.x1 - r.x0,
        },
        _ => PdfRect {
            x0: r.x0 - cb.x0,
            y0: cb.y1 - r.y1,
            x1: r.x1 - cb.x0,
            y1: cb.y1 - r.y0,
        },
    }
}

/// Find all bounding boxes matching `queries` across the PDF (or `pages_filter`)
/// without modifying the PDF.
#[cfg(feature = "interpret")]
pub fn find_text_query_boxes(
    bytes: &[u8],
    pages_filter: Option<&[usize]>,
    queries: &[&str],
) -> Result<Vec<(String, RedactionBox)>> {
    use crate::interpret::interpret_page_scene;

    let mut container = PdfContainer::from_bytes(bytes.to_vec())?;
    let pages = collect_pages(&mut container)?;
    let mut matches = Vec::new();

    for page_info in &pages {
        let page_1 = page_info.index + 1;
        if let Some(filter) = pages_filter
            && !filter.contains(&page_1)
        {
            continue;
        }
        let scene = interpret_page_scene(&mut container, page_info.index)?;
        let page_text: String = scene.text_index.chars.iter().map(|c| c.ch).collect();
        let char_offsets: Vec<usize> = page_text.char_indices().map(|(i, _)| i).collect();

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
                for c in scene
                    .text_index
                    .chars
                    .get(start_char..end_char)
                    .unwrap_or_default()
                {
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
                    let pdf_rect = scene_rect_to_pdf_rect(r, page_info);
                    // Tight horizontal padding (0.2pt) preserves tight adjacent CJK glyphs
                    // while still fully covering all matched glyphs.
                    matches.push((
                        query.to_string(),
                        RedactionBox {
                            page_1based: page_1,
                            rect: PdfRect {
                                x0: pdf_rect.x0 - 0.2,
                                y0: pdf_rect.y0 - 0.5,
                                x1: pdf_rect.x1 + 0.2,
                                y1: pdf_rect.y1 + 0.5,
                            },
                        },
                    ));
                }
                search_from = end_byte;
            }
        }
    }

    Ok(matches)
}

/// Find occurrences of `queries` and redact them with optional external image decoding.
/// Returns `(redacted_pdf, report, applied_boxes)`.
#[cfg(feature = "interpret")]
pub fn redact_text_queries_with_decoder(
    bytes: &[u8],
    pages_filter: Option<&[usize]>,
    queries: &[&str],
    opts: RedactionOptions,
    image_decoder: Option<ImageDecoder<'_>>,
) -> Result<(Vec<u8>, RedactionReport, Vec<RedactionBox>)> {
    let found = find_text_query_boxes(bytes, pages_filter, queries)?;
    let boxes: Vec<RedactionBox> = found.into_iter().map(|(_, b)| b).collect();
    let (out, report) = redact_boxes_with_decoder(bytes, &boxes, opts, image_decoder)?;
    Ok((out, report, boxes))
}

fn collect_actual_text_strings(stream_bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for item in parse_content_ops(stream_bytes) {
        if item.op == b"BDC"
            && let Some(CosObj::Dict(dict)) = item.operands.get(1)
        {
            for key in [b"ActualText".as_slice(), b"Alt", b"E"] {
                if let Some(CosObj::Str(cs)) = dict.get(key) {
                    let t = cs.to_text_lossy();
                    if !t.is_empty() {
                        out.push(t);
                    }
                }
            }
        }
    }
    out
}

/// Post-redaction leak verification: re-interprets every page of `pdf_bytes` and verifies
/// that zero `forbidden_queries` remain in extracted text, annotations, or Marked Content
/// `/ActualText`/`/Alt` properties, and zero characters remain inside any of the redacted `boxes`.
#[cfg(feature = "interpret")]
pub fn verify_redaction(
    pdf_bytes: &[u8],
    boxes: &[RedactionBox],
    forbidden_queries: &[&str],
) -> Result<RedactionVerification> {
    use crate::interpret::interpret_page_scene;

    let mut container = PdfContainer::from_bytes(pdf_bytes.to_vec())?;
    let latest_trailer = &container.revisions()[container.latest_revision_index()].trailer;
    let has_info = latest_trailer.get(b"Info").is_some();
    let root_dict = latest_trailer
        .get_ref(b"Root")
        .and_then(|id| container.resolve(id).ok())
        .and_then(|o| o.as_dict().cloned());
    let has_catalog_meta = root_dict
        .as_ref()
        .is_some_and(|d| d.get(b"Metadata").is_some() || d.get(b"PieceInfo").is_some());
    let mut metadata_stripped = !has_info && !has_catalog_meta;

    let pages = collect_pages(&mut container)?;
    let mut by_page: BTreeMap<usize, Vec<PdfRect>> = BTreeMap::new();
    for b in boxes {
        if b.page_1based >= 1 && b.page_1based <= pages.len() {
            by_page.entry(b.page_1based - 1).or_default().push(PdfRect {
                x0: b.rect.x0.min(b.rect.x1),
                y0: b.rect.y0.min(b.rect.y1),
                x1: b.rect.x0.max(b.rect.x1),
                y1: b.rect.y0.max(b.rect.y1),
            });
        }
    }

    let mut remaining_query_hits: Vec<String> = Vec::new();
    let mut remaining_box_text: Vec<(usize, String)> = Vec::new();

    for page_info in &pages {
        let scene = interpret_page_scene(&mut container, page_info.index)?;
        let page_text: String = scene.text_index.chars.iter().map(|c| c.ch).collect();

        for &q in forbidden_queries {
            if !q.is_empty()
                && page_text.contains(q)
                && !remaining_query_hits.iter().any(|h| h == q)
            {
                remaining_query_hits.push(q.to_string());
            }
        }

        if let Some(rects) = by_page.get(&page_info.index) {
            let mut leaked = String::new();
            for ch in &scene.text_index.chars {
                if ch.ch.is_whitespace() {
                    continue;
                }
                let pdf_r = scene_rect_to_pdf_rect(ch.rect_pt, page_info);
                if rects.iter().any(|rb| glyph_hits_rect(pdf_r, *rb)) {
                    leaked.push(ch.ch);
                }
            }
            if !leaked.is_empty() {
                remaining_box_text.push((page_info.index + 1, leaked));
            }
        }

        if let Ok(pobj) = container.resolve(page_info.object_id)
            && let Some(pdict) = pobj.as_dict()
        {
            if pdict.get(b"Thumb").is_some()
                || pdict.get(b"Metadata").is_some()
                || pdict.get(b"PieceInfo").is_some()
            {
                metadata_stripped = false;
            }

            // Check Marked Content /ActualText, /Alt, /E strings in decoded content stream.
            if !forbidden_queries.is_empty()
                && let Ok(raw_stream) = read_page_contents(&mut container, pdict)
            {
                for hidden in collect_actual_text_strings(&raw_stream) {
                    for &q in forbidden_queries {
                        if !q.is_empty()
                            && hidden.contains(q)
                            && !remaining_query_hits.iter().any(|h| h == q)
                        {
                            remaining_query_hits.push(q.to_string());
                        }
                    }
                }
            }

            // Also check surviving annotation /Contents & /URI strings for forbidden queries.
            if !forbidden_queries.is_empty()
                && let Some(annots_obj) = pdict.get(b"Annots").cloned()
                && let Ok(CosObj::Array(arr)) = container.deref(&annots_obj)
            {
                for item in arr {
                    if let Ok(aobj) = container.deref(&item)
                        && let Some(adict) = aobj.as_dict()
                    {
                        for key in [b"Contents".as_slice(), b"T", b"V"] {
                            if let Some(CosObj::Str(cs)) = adict.get(key) {
                                let text = cs.to_text_lossy();
                                for &q in forbidden_queries {
                                    if !q.is_empty()
                                        && text.contains(q)
                                        && !remaining_query_hits.iter().any(|h| h == q)
                                    {
                                        remaining_query_hits.push(q.to_string());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let verified_zero_leak = remaining_query_hits.is_empty() && remaining_box_text.is_empty();
    Ok(RedactionVerification {
        verified_zero_leak,
        remaining_query_hits,
        remaining_box_text,
        metadata_stripped,
        pages_verified: pages.len(),
    })
}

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
                actual_text_entries += collect_actual_text_strings(&raw_stream).len();
            }
        }
    }

    let residual_pii_candidates = if presets.is_empty() && queries.is_empty() {
        Vec::new()
    } else {
        scan_redaction_candidates(bytes, None, queries, presets)?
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

/// Generate a lightweight, 100% pure-`ibis-pdf` (zero external font / WASM-safe)
/// non-destructive approval review preview PDF by overlaying translucent crimson
/// rectangles (`/ExtGState /ca 0.24 /CA 0.92`) with solid red outlines and a top
/// red review stripe onto the unmodified original PDF so approvers can read all
/// underlying text before permanent black-out.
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

    // Shared ExtGState for translucent fill (0.24) + crisp border (0.92).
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
        // Subtle top crimson stripe indicating non-final review preview.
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

    container.save(crate::container::SaveMode::FullRewrite)
}

/// Permanently composite a Form XObject overlay PDF (e.g. white Japanese FOI
/// non-disclosure reason labels such as `"5条1号"` rendered inside redacted black
/// boxes) onto target pages without altering existing `/Info` or stripping rules.
///
/// `page_overlay_map` maps each 1-based page number to a 0-based page index inside
/// `overlay_pdf_bytes`.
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

    container.save(crate::container::SaveMode::FullRewrite)
}

/// Built-in Freedom of Information (情報公開) PII / sensitive-pattern presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PiiPreset {
    /// Japanese 12-digit Individual Number (マイナンバー) with check-digit verification.
    MyNumber,
    /// Japanese landline / mobile / IP phone number (half- or full-width digits).
    Phone,
    /// Email address (`local@domain.tld`).
    Email,
    /// Japanese 7-digit postal code (`〒123-4567` or `123-4567`).
    PostalCode,
    /// Japanese bank account number (`普通 1234567`, `口座番号: ...`).
    BankAccount,
    /// Japanese 13-digit Corporate Number (法人番号) with check-digit verification.
    CorporateNumber,
    /// Labeled Japanese personal name values (e.g. `氏名：山田太郎`).
    JpNameField,
    /// Labeled Japanese address values (e.g. `住所：東京都千代田区…`).
    JpAddressField,
}

impl PiiPreset {
    /// All standard personal-information presets (`all_pii`).
    pub const ALL_PII: &'static [Self] = &[
        Self::MyNumber,
        Self::Phone,
        Self::Email,
        Self::PostalCode,
        Self::BankAccount,
        Self::JpNameField,
        Self::JpAddressField,
    ];

    /// Parse a preset name (case-insensitive). `"all_pii"` / `"all"` expands to [`Self::ALL_PII`].
    pub fn parse_list(names: &[&str]) -> Vec<Self> {
        let mut out = Vec::new();
        let mut push_unique = |p: Self| {
            if !out.contains(&p) {
                out.push(p);
            }
        };
        for raw in names {
            match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
                "all" | "all_pii" | "pii" => {
                    for &p in Self::ALL_PII {
                        push_unique(p);
                    }
                }
                "my_number" | "mynumber" | "individual_number" | "マイナンバー" | "個人番号" => {
                    push_unique(Self::MyNumber);
                }
                "phone" | "tel" | "telephone" | "電話番号" => {
                    push_unique(Self::Phone);
                }
                "email" | "mail" | "メールアドレス" => {
                    push_unique(Self::Email);
                }
                "postal_code" | "postal" | "zip" | "郵便番号" => {
                    push_unique(Self::PostalCode);
                }
                "bank_account" | "bank" | "account" | "口座番号" => {
                    push_unique(Self::BankAccount);
                }
                "corporate_number" | "corp_number" | "法人番号" => {
                    push_unique(Self::CorporateNumber);
                }
                "jp_name_field" | "name_field" | "氏名" => {
                    push_unique(Self::JpNameField);
                }
                "jp_address_field" | "address_field" | "住所" => {
                    push_unique(Self::JpAddressField);
                }
                _ => {}
            }
        }
        out
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::MyNumber => "my_number",
            Self::Phone => "phone",
            Self::Email => "email",
            Self::PostalCode => "postal_code",
            Self::BankAccount => "bank_account",
            Self::CorporateNumber => "corporate_number",
            Self::JpNameField => "jp_name_field",
            Self::JpAddressField => "jp_address_field",
        }
    }

    /// Default short FOI non-disclosure reason code (行政機関情報公開法 第5条).
    pub fn default_reason_code(self) -> &'static str {
        match self {
            Self::MyNumber
            | Self::Phone
            | Self::Email
            | Self::PostalCode
            | Self::BankAccount
            | Self::JpNameField
            | Self::JpAddressField => "5条1号",
            Self::CorporateNumber => "5条2号イ",
        }
    }
}

/// One detected redaction candidate returned by [`scan_redaction_candidates`].
#[derive(Clone, Debug, PartialEq)]
pub struct RedactionCandidate {
    pub page_1based: usize,
    pub rect: PdfRect,
    pub matched_text: String,
    pub category: String,
    pub suggested_reason: String,
    pub context: String,
}

fn to_ascii_digit(ch: char) -> Option<u8> {
    if ch.is_ascii_digit() {
        Some((ch as u8) - b'0')
    } else if ('０'..='９').contains(&ch) {
        Some((ch as u32 - '０' as u32) as u8)
    } else {
        None
    }
}

fn is_dash_like(ch: char) -> bool {
    matches!(ch, '-' | '‐' | '‑' | '‒' | '–' | '—' | '―' | '−' | '－' | 'ー')
}

fn is_my_number_check_digit_valid(digits: &[u8; 12]) -> bool {
    // Official Japanese Individual Number check digit (総務省令第85号第5条).
    let mut sum: u32 = 0;
    for n in 1..=11usize {
        let p_n = digits[11 - n] as u32;
        let q_n = if n <= 6 { (n + 1) as u32 } else { (n - 5) as u32 };
        sum += p_n * q_n;
    }
    let rem = sum % 11;
    let expected = if rem <= 1 { 0 } else { (11 - rem) as u8 };
    digits[11] == expected
}

fn is_corporate_number_check_digit_valid(digits: &[u8; 13]) -> bool {
    // Official Japanese Corporate Number check digit (国税庁).
    if digits[0] == 0 {
        return false;
    }
    let mut sum: u32 = 0;
    for i in 1..=12usize {
        let p = digits[13 - i] as u32;
        let q = if i % 2 == 1 { 1 } else { 2 };
        sum += p * q;
    }
    let expected = (9 - (sum % 9)) as u8;
    digits[0] == expected
}

fn find_pii_spans_in_text(text: &str, preset: PiiPreset) -> Vec<(usize, usize)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let n = chars.len();
    let end_byte_of = |idx: usize| -> usize {
        if idx < n {
            chars[idx].0 + chars[idx].1.len_utf8()
        } else {
            text.len()
        }
    };
    let mut spans = Vec::new();

    match preset {
        PiiPreset::MyNumber => {
            let mut i = 0;
            while i < n {
                if to_ascii_digit(chars[i].1).is_none()
                    || (i > 0 && to_ascii_digit(chars[i - 1].1).is_some())
                {
                    i += 1;
                    continue;
                }
                let mut digits = [0u8; 12];
                let mut count = 0usize;
                let mut j = i;
                let mut last_digit_idx = i;
                while j < n && count < 12 {
                    if let Some(d) = to_ascii_digit(chars[j].1) {
                        digits[count] = d;
                        count += 1;
                        last_digit_idx = j;
                        j += 1;
                    } else if count > 0
                        && (count == 4 || count == 8)
                        && (is_dash_like(chars[j].1) || chars[j].1 == ' ' || chars[j].1 == '\u{3000}')
                    {
                        j += 1;
                    } else {
                        break;
                    }
                }
                let next_is_digit = j < n && to_ascii_digit(chars[j].1).is_some();
                if count == 12 && !next_is_digit && is_my_number_check_digit_valid(&digits) {
                    spans.push((chars[i].0, end_byte_of(last_digit_idx)));
                    i = last_digit_idx + 1;
                } else {
                    i += 1;
                }
            }
        }
        PiiPreset::CorporateNumber => {
            let mut i = 0;
            while i < n {
                if to_ascii_digit(chars[i].1).is_none()
                    || (i > 0 && to_ascii_digit(chars[i - 1].1).is_some())
                {
                    i += 1;
                    continue;
                }
                let mut digits = [0u8; 13];
                let mut count = 0usize;
                let mut j = i;
                let mut last_digit_idx = i;
                while j < n && count < 13 {
                    if let Some(d) = to_ascii_digit(chars[j].1) {
                        digits[count] = d;
                        count += 1;
                        last_digit_idx = j;
                        j += 1;
                    } else if count > 0
                        && (count == 1 || count == 5 || count == 9)
                        && (is_dash_like(chars[j].1) || chars[j].1 == ' ')
                    {
                        j += 1;
                    } else {
                        break;
                    }
                }
                let next_is_digit = j < n && to_ascii_digit(chars[j].1).is_some();
                if count == 13 && !next_is_digit && is_corporate_number_check_digit_valid(&digits) {
                    spans.push((chars[i].0, end_byte_of(last_digit_idx)));
                    i = last_digit_idx + 1;
                } else {
                    i += 1;
                }
            }
        }
        PiiPreset::Phone => {
            let mut i = 0;
            while i < n {
                let starts_zero = to_ascii_digit(chars[i].1) == Some(0)
                    && (i == 0 || to_ascii_digit(chars[i - 1].1).is_none());
                let starts_paren_zero = (chars[i].1 == '(' || chars[i].1 == '（')
                    && i + 1 < n
                    && to_ascii_digit(chars[i + 1].1) == Some(0);
                if !starts_zero && !starts_paren_zero {
                    i += 1;
                    continue;
                }
                let mut groups: Vec<usize> = Vec::new();
                let mut cur_len = 0usize;
                let mut j = if starts_paren_zero { i + 1 } else { i };
                let mut last_digit_idx = j;
                let mut has_sep = starts_paren_zero;
                while j < n && groups.len() < 4 {
                    if to_ascii_digit(chars[j].1).is_some() {
                        cur_len += 1;
                        last_digit_idx = j;
                        j += 1;
                    } else if cur_len > 0
                        && (is_dash_like(chars[j].1)
                            || chars[j].1 == ')'
                            || chars[j].1 == '）'
                            || chars[j].1 == ' ')
                    {
                        groups.push(cur_len);
                        cur_len = 0;
                        has_sep = true;
                        j += 1;
                        // Skip optional space right after ')'
                        if j < n && chars[j].1 == ' ' {
                            j += 1;
                        }
                    } else {
                        break;
                    }
                }
                if cur_len > 0 {
                    groups.push(cur_len);
                }
                let total_digits: usize = groups.iter().sum();
                let next_is_digit = j < n && to_ascii_digit(chars[j].1).is_some();
                let valid = !next_is_digit
                    && has_sep
                    && groups.len() == 3
                    && (total_digits == 10 || total_digits == 11)
                    && (2..=5).contains(&groups[0])
                    && (1..=4).contains(&groups[1])
                    && (3..=4).contains(&groups[2]);
                if valid {
                    spans.push((chars[i].0, end_byte_of(last_digit_idx)));
                    i = last_digit_idx + 1;
                } else {
                    i += 1;
                }
            }
        }
        PiiPreset::Email => {
            let is_local = |c: char| {
                c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-')
            };
            let is_domain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
            let mut i = 0;
            while i < n {
                if chars[i].1 == '@' {
                    let mut start = i;
                    while start > 0 && is_local(chars[start - 1].1) {
                        start -= 1;
                    }
                    let mut end = i + 1;
                    while end < n && is_domain(chars[end].1) {
                        end += 1;
                    }
                    while end > i + 1 && chars[end - 1].1 == '.' {
                        end -= 1;
                    }
                    let local_len = i - start;
                    let domain_slice = if end > i + 1 {
                        &text[chars[i + 1].0..end_byte_of(end - 1)]
                    } else {
                        ""
                    };
                    if local_len >= 1
                        && domain_slice.contains('.')
                        && domain_slice
                            .rsplit_once('.')
                            .is_some_and(|(h, tld)| !h.is_empty() && tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()))
                    {
                        spans.push((chars[start].0, end_byte_of(end - 1)));
                        i = end;
                        continue;
                    }
                }
                i += 1;
            }
        }
        PiiPreset::PostalCode => {
            let mut i = 0;
            while i < n {
                let has_mark = chars[i].1 == '〒';
                let d_start = if has_mark {
                    let mut k = i + 1;
                    while k < n && (chars[k].1 == ' ' || chars[k].1 == '\u{3000}') {
                        k += 1;
                    }
                    k
                } else {
                    if i > 0
                        && (to_ascii_digit(chars[i - 1].1).is_some()
                            || is_dash_like(chars[i - 1].1))
                    {
                        i += 1;
                        continue;
                    }
                    i
                };
                if d_start + 7 < n
                    && to_ascii_digit(chars[d_start].1).is_some()
                    && to_ascii_digit(chars[d_start + 1].1).is_some()
                    && to_ascii_digit(chars[d_start + 2].1).is_some()
                    && is_dash_like(chars[d_start + 3].1)
                    && to_ascii_digit(chars[d_start + 4].1).is_some()
                    && to_ascii_digit(chars[d_start + 5].1).is_some()
                    && to_ascii_digit(chars[d_start + 6].1).is_some()
                    && to_ascii_digit(chars[d_start + 7].1).is_some()
                    && (d_start + 8 >= n
                        || (to_ascii_digit(chars[d_start + 8].1).is_none()
                            && !is_dash_like(chars[d_start + 8].1)))
                {
                    spans.push((chars[i].0, end_byte_of(d_start + 7)));
                    i = d_start + 8;
                    continue;
                }
                i += 1;
            }
        }
        PiiPreset::BankAccount => {
            for kw in ["口座番号", "普通", "当座", "貯蓄"] {
                let mut search_from = 0;
                while let Some(rel) = text[search_from..].find(kw) {
                    let after_kw = search_from + rel + kw.len();
                    let rest = &text[after_kw..];
                    let mut digits_start = None;
                    let mut digits_end = None;
                    let mut digit_count = 0usize;
                    for (off, ch) in rest.char_indices() {
                        if digits_start.is_none() {
                            if ch.is_whitespace() || matches!(ch, ':' | '：' | '\u{3000}' | '.' | '・' | '番' | '号' | 'N' | 'o') {
                                continue;
                            }
                            if to_ascii_digit(ch).is_some() {
                                digits_start = Some(after_kw + off);
                                digits_end = Some(after_kw + off + ch.len_utf8());
                                digit_count = 1;
                            } else {
                                break;
                            }
                        } else if to_ascii_digit(ch).is_some() {
                            digits_end = Some(after_kw + off + ch.len_utf8());
                            digit_count += 1;
                        } else {
                            break;
                        }
                    }
                    if let (Some(s), Some(e)) = (digits_start, digits_end)
                        && (6..=8).contains(&digit_count)
                    {
                        spans.push((s, e));
                    }
                    search_from = after_kw;
                }
            }
        }
        PiiPreset::JpNameField => {
            for kw in ["氏名", "申請者", "代表者", "担当者", "請求者"] {
                collect_labeled_field_spans(text, kw, 2, 24, &mut spans);
            }
        }
        PiiPreset::JpAddressField => {
            for kw in ["住所", "所在地", "居所"] {
                collect_labeled_field_spans(text, kw, 4, 60, &mut spans);
            }
        }
    }

    spans
}

fn collect_labeled_field_spans(
    text: &str,
    label_kw: &str,
    min_chars: usize,
    max_chars: usize,
    out: &mut Vec<(usize, usize)>,
) {
    let mut search_from = 0;
    while let Some(rel) = text[search_from..].find(label_kw) {
        let after_kw = search_from + rel + label_kw.len();
        let rest = &text[after_kw..];
        let mut iter = rest.char_indices().peekable();
        // Require a colon separator (`:` or `：`) immediately (or after a single space)
        let mut saw_colon = false;
        while let Some(&(_, ch)) = iter.peek() {
            if ch == ' ' || ch == '\u{3000}' {
                iter.next();
            } else if ch == ':' || ch == '：' {
                saw_colon = true;
                iter.next();
                break;
            } else {
                break;
            }
        }
        if !saw_colon {
            search_from = after_kw;
            continue;
        }
        // Skip leading spaces after colon
        while let Some(&(_, ch)) = iter.peek() {
            if ch == ' ' || ch == '\u{3000}' {
                iter.next();
            } else {
                break;
            }
        }
        let Some(&(start_off, _)) = iter.peek() else {
            search_from = after_kw;
            continue;
        };
        let mut end_off = start_off;
        let mut char_count = 0usize;
        for (off, ch) in iter {
            if matches!(ch, '\n' | '\r' | '、' | '。' | ',' | ';' | '；' | '(' | '（' | '[' | '【' | '|') {
                break;
            }
            end_off = off + ch.len_utf8();
            char_count += 1;
            if char_count >= max_chars {
                break;
            }
        }
        let raw_val = &rest[start_off..end_off];
        let trimmed = raw_val.trim_end();
        let trimmed_chars = trimmed.chars().count();
        if trimmed_chars >= min_chars {
            out.push((after_kw + start_off, after_kw + start_off + trimmed.len()));
        }
        search_from = after_kw;
    }
}

/// Scan a single page's [`PageTextIndex`] (either native PDF text extraction or OCR output)
/// for literal `queries` and/or PII `presets`, returning PDF-space [`RedactionCandidate`]s.
pub fn scan_page_text_index_candidates(
    page_info: &PageInfo,
    text_index: &PageTextIndex,
    queries: &[&str],
    presets: &[PiiPreset],
) -> Vec<RedactionCandidate> {
    let page_1 = page_info.index + 1;
    let mut candidates: Vec<RedactionCandidate> = Vec::new();
    let page_text: String = text_index.chars.iter().map(|c| c.ch).collect();
    if page_text.is_empty() {
        return candidates;
    }
    let char_offsets: Vec<usize> = page_text.char_indices().map(|(i, _)| i).collect();

    let mut push_span = |start_byte: usize, end_byte: usize, category: &str, reason: &str| {
        let start_char = char_offsets.partition_point(|&b| b < start_byte);
        let end_char = char_offsets.partition_point(|&b| b < end_byte);
        let mut union: Option<PdfRect> = None;
        for c in text_index
            .chars
            .get(start_char..end_char)
            .unwrap_or_default()
        {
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
            let pdf_rect = scene_rect_to_pdf_rect(r, page_info);
            let rect = PdfRect {
                x0: pdf_rect.x0 - 0.2,
                y0: pdf_rect.y0 - 0.5,
                x1: pdf_rect.x1 + 0.2,
                y1: pdf_rect.y1 + 0.5,
            };
            let dup = candidates.iter().any(|existing| {
                existing.page_1based == page_1
                    && (existing.rect.x0 - rect.x0).abs() < 1.0
                    && (existing.rect.y0 - rect.y0).abs() < 1.0
                    && (existing.rect.x1 - rect.x1).abs() < 1.0
                    && (existing.rect.y1 - rect.y1).abs() < 1.0
            });
            if dup {
                return;
            }
            let ctx_start_char = start_char.saturating_sub(12);
            let ctx_end_char = (end_char + 12).min(char_offsets.len());
            let ctx_start_byte = char_offsets.get(ctx_start_char).copied().unwrap_or(0);
            let ctx_end_byte = char_offsets
                .get(ctx_end_char)
                .copied()
                .unwrap_or(page_text.len());
            let context = page_text[ctx_start_byte..ctx_end_byte].replace(['\r', '\n'], " ");
            candidates.push(RedactionCandidate {
                page_1based: page_1,
                rect,
                matched_text: page_text[start_byte..end_byte].to_string(),
                category: category.to_string(),
                suggested_reason: reason.to_string(),
                context,
            });
        }
    };

    for &query in queries {
        if query.is_empty() {
            continue;
        }
        let mut search_from = 0;
        while let Some(rel) = page_text[search_from..].find(query) {
            let s = search_from + rel;
            let e = s + query.len();
            push_span(s, e, "query", "非開示");
            search_from = e;
        }
    }

    for &preset in presets {
        for (s, e) in find_pii_spans_in_text(&page_text, preset) {
            push_span(s, e, preset.id(), preset.default_reason_code());
        }
    }

    candidates
}

/// Scan a PDF for redaction candidates matching literal `queries` and/or `presets`
/// (PII / FOI patterns) without modifying the file.
#[cfg(feature = "interpret")]
pub fn scan_redaction_candidates(
    bytes: &[u8],
    pages_filter: Option<&[usize]>,
    queries: &[&str],
    presets: &[PiiPreset],
) -> Result<Vec<RedactionCandidate>> {
    use crate::interpret::interpret_page_scene;

    let mut container = PdfContainer::from_bytes(bytes.to_vec())?;
    let pages = collect_pages(&mut container)?;
    let mut candidates: Vec<RedactionCandidate> = Vec::new();

    for page_info in &pages {
        let page_1 = page_info.index + 1;
        if let Some(filter) = pages_filter
            && !filter.contains(&page_1)
        {
            continue;
        }
        let scene = interpret_page_scene(&mut container, page_info.index)?;
        candidates.extend(scan_page_text_index_candidates(
            page_info,
            &scene.text_index,
            queries,
            presets,
        ));
    }

    candidates.sort_by(|a, b| {
        a.page_1based
            .cmp(&b.page_1based)
            .then_with(|| {
                b.rect
                    .y1
                    .partial_cmp(&a.rect.y1)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| {
                a.rect
                    .x0
                    .partial_cmp(&b.rect.x0)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    Ok(candidates)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page_ops::PdfBuilder;

    fn build_pdf_with_page_streams(
        pages_spec: Vec<(Vec<u8>, CosDict)>,
    ) -> Vec<u8> {
        let mut builder = PdfBuilder::new();
        let pages_id = builder.alloc(CosObj::Null);
        let mut kids = Vec::new();
        for (stream_bytes, res_dict) in pages_spec {
            let mut sdict = CosDict::new();
            sdict.set(b"Length".to_vec(), CosObj::Int(stream_bytes.len() as i64));
            let content_id = builder.alloc(CosObj::Stream {
                dict: sdict,
                data: StreamData::Owned {
                    bytes: stream_bytes,
                    encoded: false,
                },
            });
            let res_id = builder.alloc(CosObj::Dict(res_dict));
            let mut pdict = CosDict::new();
            pdict.set(b"Type".to_vec(), CosObj::Name(b"Page".to_vec()));
            pdict.set(b"Parent".to_vec(), CosObj::Ref(pages_id));
            pdict.set(
                b"MediaBox".to_vec(),
                CosObj::Array(vec![
                    CosObj::Int(0),
                    CosObj::Int(0),
                    CosObj::Int(595),
                    CosObj::Int(842),
                ]),
            );
            pdict.set(b"Resources".to_vec(), CosObj::Ref(res_id));
            pdict.set(b"Contents".to_vec(), CosObj::Ref(content_id));
            kids.push(CosObj::Ref(builder.alloc(CosObj::Dict(pdict))));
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
        builder.finish(root_id, None)
    }

    #[test]
    fn surgical_glyph_redaction_preserves_surrounding_text_in_same_tj_and_cid_type0() {
        // 1. 1-byte monospace font (600 units = 7.2pt at 12pt) with single Tj:
        // "NAME:ALICE(JP)" -> redact ONLY "ALICE" (chars 5..10 -> x = 72 + 5*7.2 = 108..144).
        let mut courier = CosDict::new();
        courier.set(b"Type".to_vec(), CosObj::Name(b"Font".to_vec()));
        courier.set(b"Subtype".to_vec(), CosObj::Name(b"Type1".to_vec()));
        courier.set(b"BaseFont".to_vec(), CosObj::Name(b"Courier".to_vec()));

        // 2. 2-byte Type0 CIDFont (DW=1000 -> 12pt per glyph) with 6 glyphs <0001..0006>:
        // redact ONLY glyphs 3 & 4 (<0003><0004> -> x = 72 + 24 = 96..120).
        let mut cid_desc = CosDict::new();
        cid_desc.set(b"Type".to_vec(), CosObj::Name(b"Font".to_vec()));
        cid_desc.set(b"Subtype".to_vec(), CosObj::Name(b"CIDFontType2".to_vec()));
        cid_desc.set(b"DW".to_vec(), CosObj::Int(1000));
        let mut type0 = CosDict::new();
        type0.set(b"Type".to_vec(), CosObj::Name(b"Font".to_vec()));
        type0.set(b"Subtype".to_vec(), CosObj::Name(b"Type0".to_vec()));
        type0.set(
            b"DescendantFonts".to_vec(),
            CosObj::Array(vec![CosObj::Dict(cid_desc)]),
        );

        let mut fonts = CosDict::new();
        fonts.set(b"F1".to_vec(), CosObj::Dict(courier));
        fonts.set(b"F2".to_vec(), CosObj::Dict(type0));
        let mut res = CosDict::new();
        res.set(b"Font".to_vec(), CosObj::Dict(fonts));

        let stream = b"BT /F1 12 Tf 72 720 Td (NAME:ALICE(JP)) Tj ET\n\
                       BT /F2 12 Tf 72 680 Td <000100020003000400050006> Tj ET\n"
            .to_vec();
        let pdf = build_pdf_with_page_streams(vec![(stream, res)]);

        let (redacted, report) = redact_boxes_with_decoder(
            &pdf,
            &[
                RedactionBox {
                    page_1based: 1,
                    rect: PdfRect {
                        x0: 108.0,
                        y0: 716.0,
                        x1: 144.0,
                        y1: 734.0,
                    },
                },
                RedactionBox {
                    page_1based: 1,
                    rect: PdfRect {
                        x0: 96.0,
                        y0: 676.0,
                        x1: 120.0,
                        y1: 694.0,
                    },
                },
            ],
            RedactionOptions::default(),
            None,
        )
        .unwrap();

        assert_eq!(report.removed_text_ops, 2);
        assert_eq!(report.removed_glyphs, 5 + 2);

        let mut c = PdfContainer::from_bytes(redacted).unwrap();
        let pages = collect_pages(&mut c).unwrap();
        let pobj = c.resolve(pages[0].object_id).unwrap();
        let decoded = read_page_contents(&mut c, pobj.as_dict().unwrap()).unwrap();
        let text = String::from_utf8_lossy(&decoded);

        assert!(!text.contains("ALICE"), "ALICE must be removed: {text}");
        assert!(text.contains("(NAME:)"), "prefix NAME: must remain: {text}");
        assert!(text.contains("((JP))") || text.contains("(\\(JP\\))"), "suffix (JP) must remain: {text}");

        assert!(!text.contains("0003"), "CID 0003 must be removed: {text}");
        assert!(!text.contains("0004"), "CID 0004 must be removed: {text}");
        assert!(text.contains("<00010002>"), "CID prefix 00010002 must remain: {text}");
        assert!(text.contains("<00050006>"), "CID suffix 00050006 must remain: {text}");
        assert!(text.contains("-2000"), "kerning gap for 2 removed CID glyphs must remain: {text}");
    }

    #[test]
    fn recursive_form_xobject_redaction_clones_shared_form_without_affecting_other_pages() {
        let mut builder = PdfBuilder::new();
        let pages_id = builder.alloc(CosObj::Null);

        let mut font = CosDict::new();
        font.set(b"Type".to_vec(), CosObj::Name(b"Font".to_vec()));
        font.set(b"Subtype".to_vec(), CosObj::Name(b"Type1".to_vec()));
        font.set(b"BaseFont".to_vec(), CosObj::Name(b"Courier".to_vec()));
        let font_id = builder.alloc(CosObj::Dict(font));

        let mut form_fonts = CosDict::new();
        form_fonts.set(b"F1".to_vec(), CosObj::Ref(font_id));
        let mut form_res = CosDict::new();
        form_res.set(b"Font".to_vec(), CosObj::Dict(form_fonts));

        let form_bytes = b"BT /F1 12 Tf 10 20 Td (KEEP_SECRET_TAIL) Tj ET\n".to_vec();
        let mut form_dict = CosDict::new();
        form_dict.set(b"Type".to_vec(), CosObj::Name(b"XObject".to_vec()));
        form_dict.set(b"Subtype".to_vec(), CosObj::Name(b"Form".to_vec()));
        form_dict.set(
            b"BBox".to_vec(),
            CosObj::Array(vec![
                CosObj::Int(0),
                CosObj::Int(0),
                CosObj::Int(200),
                CosObj::Int(50),
            ]),
        );
        form_dict.set(b"Resources".to_vec(), CosObj::Dict(form_res));
        let form_id = builder.alloc(CosObj::Stream {
            dict: form_dict,
            data: StreamData::Owned {
                bytes: form_bytes,
                encoded: false,
            },
        });

        let mut kids = Vec::new();
        for _ in 0..2 {
            let mut xobjs = CosDict::new();
            xobjs.set(b"Fm1".to_vec(), CosObj::Ref(form_id));
            let mut pres = CosDict::new();
            pres.set(b"XObject".to_vec(), CosObj::Dict(xobjs));
            let pcontent = b"q 1 0 0 1 50 700 cm /Fm1 Do Q\n".to_vec();
            let cid = builder.alloc(CosObj::Stream {
                dict: CosDict::new(),
                data: StreamData::Owned {
                    bytes: pcontent,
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
                    CosObj::Int(595),
                    CosObj::Int(842),
                ]),
            );
            pdict.set(b"Resources".to_vec(), CosObj::Dict(pres));
            pdict.set(b"Contents".to_vec(), CosObj::Ref(cid));
            kids.push(CosObj::Ref(builder.alloc(CosObj::Dict(pdict))));
        }
        let mut pages_dict = CosDict::new();
        pages_dict.set(b"Type".to_vec(), CosObj::Name(b"Pages".to_vec()));
        pages_dict.set(b"Count".to_vec(), CosObj::Int(2));
        pages_dict.set(b"Kids".to_vec(), CosObj::Array(kids));
        builder.set(pages_id, CosObj::Dict(pages_dict));
        let mut cat = CosDict::new();
        cat.set(b"Type".to_vec(), CosObj::Name(b"Catalog".to_vec()));
        cat.set(b"Pages".to_vec(), CosObj::Ref(pages_id));
        let root = builder.alloc(CosObj::Dict(cat));
        let pdf = builder.finish(root, None);

        // Redact only "SECRET" on page 1 (form origin (50,700) + text (10,20) + 5*7.2 = x 96..139.2).
        let (redacted, report) = redact_boxes_with_decoder(
            &pdf,
            &[RedactionBox {
                page_1based: 1,
                rect: PdfRect {
                    x0: 96.0,
                    y0: 716.0,
                    x1: 139.0,
                    y1: 734.0,
                },
            }],
            RedactionOptions::foi_default(),
            None,
        )
        .unwrap();

        assert_eq!(report.redacted_form_xobjects, 1);
        assert_eq!(report.removed_glyphs, 6);

        let mut c = PdfContainer::from_bytes(redacted).unwrap();
        let pages = collect_pages(&mut c).unwrap();
        let read_form_text = |c: &mut PdfContainer, page_idx: usize| -> String {
            let pobj = c.resolve(pages[page_idx].object_id).unwrap();
            let res = c.deref(pobj.as_dict().unwrap().get(b"Resources").unwrap()).unwrap();
            let xobjs = c.deref(res.as_dict().unwrap().get(b"XObject").unwrap()).unwrap();
            let fm = c.deref(xobjs.as_dict().unwrap().get(b"Fm1").unwrap()).unwrap();
            let CosObj::Stream { dict, data } = fm else { panic!("expected form stream") };
            let raw = decode_stream_bytes(&dict, &data, c.raw_bytes()).unwrap();
            String::from_utf8_lossy(&raw).into_owned()
        };

        let p1_form = read_form_text(&mut c, 0);
        let p2_form = read_form_text(&mut c, 1);
        assert!(!p1_form.contains("SECRET"), "page 1 form must redact SECRET: {p1_form}");
        assert!(p1_form.contains("KEEP_"), "page 1 form must keep KEEP_: {p1_form}");
        assert!(p1_form.contains("_TAIL"), "page 1 form must keep _TAIL: {p1_form}");
        assert!(p2_form.contains("KEEP_SECRET_TAIL"), "page 2 shared form must remain untouched: {p2_form}");
    }

    #[test]
    fn destructive_image_xobject_redaction_blacks_out_underlying_pixels() {
        let mut builder = PdfBuilder::new();
        let pages_id = builder.alloc(CosObj::Null);

        // 8x8 solid white RGB image (FlateDecode) drawn at (100, 200) size 80x80.
        let white_pixels = vec![255u8; 8 * 8 * 3];
        let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&white_pixels, 6);
        let mut img_dict = CosDict::new();
        img_dict.set(b"Type".to_vec(), CosObj::Name(b"XObject".to_vec()));
        img_dict.set(b"Subtype".to_vec(), CosObj::Name(b"Image".to_vec()));
        img_dict.set(b"Width".to_vec(), CosObj::Int(8));
        img_dict.set(b"Height".to_vec(), CosObj::Int(8));
        img_dict.set(b"BitsPerComponent".to_vec(), CosObj::Int(8));
        img_dict.set(b"ColorSpace".to_vec(), CosObj::Name(b"DeviceRGB".to_vec()));
        img_dict.set(b"Filter".to_vec(), CosObj::Name(b"FlateDecode".to_vec()));
        let img_id = builder.alloc(CosObj::Stream {
            dict: img_dict,
            data: StreamData::Owned {
                bytes: compressed,
                encoded: true,
            },
        });

        let mut xobjs = CosDict::new();
        xobjs.set(b"Im0".to_vec(), CosObj::Ref(img_id));
        let mut res = CosDict::new();
        res.set(b"XObject".to_vec(), CosObj::Dict(xobjs));
        let content = b"q 80 0 0 80 100 200 cm /Im0 Do Q\n".to_vec();
        let cid = builder.alloc(CosObj::Stream {
            dict: CosDict::new(),
            data: StreamData::Owned {
                bytes: content,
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
                CosObj::Int(595),
                CosObj::Int(842),
            ]),
        );
        pdict.set(b"Resources".to_vec(), CosObj::Dict(res));
        pdict.set(b"Contents".to_vec(), CosObj::Ref(cid));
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
        let pdf = builder.finish(root, None);

        // Redact the center 40x40 area of the 80x80 image -> center 4x4 pixels (rows 2..6, cols 2..6).
        let (redacted, report) = redact_boxes_with_decoder(
            &pdf,
            &[RedactionBox {
                page_1based: 1,
                rect: PdfRect {
                    x0: 120.0,
                    y0: 220.0,
                    x1: 160.0,
                    y1: 260.0,
                },
            }],
            RedactionOptions::foi_default(),
            None,
        )
        .unwrap();

        assert_eq!(report.redacted_images, 1);

        let mut c = PdfContainer::from_bytes(redacted).unwrap();
        let pages = collect_pages(&mut c).unwrap();
        let pobj = c.resolve(pages[0].object_id).unwrap();
        let res = c.deref(pobj.as_dict().unwrap().get(b"Resources").unwrap()).unwrap();
        let xobjs = c.deref(res.as_dict().unwrap().get(b"XObject").unwrap()).unwrap();
        let im = c.deref(xobjs.as_dict().unwrap().get(b"Im0").unwrap()).unwrap();
        let CosObj::Stream { dict, data } = im else { panic!("expected image stream") };
        let px = decode_stream_bytes(&dict, &data, c.raw_bytes()).unwrap();
        assert_eq!(px.len(), 8 * 8 * 3);
        // Corner pixel (0, 0) stays white.
        assert_eq!(&px[0..3], &[255, 255, 255]);
        // Center pixel (4, 4) was destructively zeroed to black.
        let center_off = (4 * 8 + 4) * 3;
        assert_eq!(&px[center_off..center_off + 3], &[0, 0, 0]);
    }

    #[cfg(feature = "interpret")]
    #[test]
    fn verify_redaction_detects_clean_and_leaked_pdfs() {
        let mut font = CosDict::new();
        font.set(b"Type".to_vec(), CosObj::Name(b"Font".to_vec()));
        font.set(b"Subtype".to_vec(), CosObj::Name(b"Type1".to_vec()));
        font.set(b"BaseFont".to_vec(), CosObj::Name(b"Courier".to_vec()));
        let mut fonts = CosDict::new();
        fonts.set(b"F1".to_vec(), CosObj::Dict(font));
        let mut res = CosDict::new();
        res.set(b"Font".to_vec(), CosObj::Dict(fonts));

        let stream = b"BT /F1 12 Tf 72 720 Td (Public: MyNumber 1234-5678-9012 end) Tj ET\n".to_vec();
        let pdf = build_pdf_with_page_streams(vec![(stream, res)]);

        // Unredacted PDF fails verification.
        let unredacted_check = verify_redaction(&pdf, &[], &["1234-5678-9012"]).unwrap();
        assert!(!unredacted_check.verified_zero_leak);
        assert_eq!(unredacted_check.remaining_query_hits, vec!["1234-5678-9012"]);

        // Redact ONLY "1234-5678-9012", keeping "Public:" and "end" intact!
        let (redacted, report, applied_boxes) = redact_text_queries_with_decoder(
            &pdf,
            None,
            &["1234-5678-9012"],
            RedactionOptions::foi_default(),
            None,
        )
        .unwrap();
        assert_eq!(report.redacted_pages, 1);
        assert_eq!(applied_boxes.len(), 1);

        let check = verify_redaction(&redacted, &applied_boxes, &["1234-5678-9012"]).unwrap();
        assert!(check.verified_zero_leak, "expected zero leak, got {check:?}");
        assert!(check.metadata_stripped);
        assert_eq!(check.pages_verified, 1);

        // Verify surrounding text ("Public:" and "end") survived intact!
        let mut c = PdfContainer::from_bytes(redacted).unwrap();
        let scene = crate::interpret::interpret_page_scene(&mut c, 0).unwrap();
        let text: String = scene.text_index.chars.iter().map(|ch| ch.ch).collect();
        assert!(text.contains("Public:"), "prefix lost: {text}");
        assert!(text.contains("end"), "suffix lost: {text}");
        assert!(!text.contains("1234"), "secret leaked: {text}");
    }

    #[test]
    fn pii_presets_detect_japanese_and_ascii_patterns_with_check_digits() {
        // Compute a valid 12-digit MyNumber for test (first 11 digits: 12345678901).
        let mut mynum = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 0, 1, 0];
        let mut sum = 0u32;
        for n in 1..=11usize {
            let p_n = mynum[11 - n] as u32;
            let q_n = if n <= 6 { (n + 1) as u32 } else { (n - 5) as u32 };
            sum += p_n * q_n;
        }
        let rem = sum % 11;
        mynum[11] = if rem <= 1 { 0 } else { (11 - rem) as u8 };
        let mynum_str = format!(
            "{}{}{}{}-{}{}{}{}-{}{}{}{}",
            mynum[0], mynum[1], mynum[2], mynum[3],
            mynum[4], mynum[5], mynum[6], mynum[7],
            mynum[8], mynum[9], mynum[10], mynum[11]
        );
        // Invalid check digit should be rejected.
        let bad_mynum = format!(
            "{}{}{}{}-{}{}{}{}-{}{}{}{}",
            mynum[0], mynum[1], mynum[2], mynum[3],
            mynum[4], mynum[5], mynum[6], mynum[7],
            mynum[8], mynum[9], mynum[10], (mynum[11] + 1) % 10
        );

        let sample = format!(
            "氏名：山田太郎\n住所：東京都千代田区霞が関1-2-3\n〒100-0013\nTEL: 03-1234-5678 / 090-9876-5432\nMail: taro.yamada@example.go.jp\n個人番号: {mynum_str} (誤: {bad_mynum})\n口座: 普通 1234567\n"
        );

        let extract = |preset: PiiPreset| -> Vec<String> {
            find_pii_spans_in_text(&sample, preset)
                .into_iter()
                .map(|(s, e)| sample[s..e].to_string())
                .collect()
        };

        assert_eq!(extract(PiiPreset::MyNumber), vec![mynum_str]);
        assert_eq!(
            extract(PiiPreset::Phone),
            vec!["03-1234-5678".to_string(), "090-9876-5432".to_string()]
        );
        assert_eq!(extract(PiiPreset::Email), vec!["taro.yamada@example.go.jp"]);
        assert_eq!(extract(PiiPreset::PostalCode), vec!["〒100-0013"]);
        assert_eq!(extract(PiiPreset::BankAccount), vec!["1234567"]);
        assert_eq!(extract(PiiPreset::JpNameField), vec!["山田太郎"]);
        assert_eq!(extract(PiiPreset::JpAddressField), vec!["東京都千代田区霞が関1-2-3"]);
    }

    #[test]
    fn destructive_inline_image_redaction_blacks_out_pixels_and_promotes_to_xobject() {
        // 4x2 RGB inline image placed at [100..200, 300..400], filled with bright green (0, 200, 0).
        let mut raw_pixels = Vec::new();
        for _ in 0..(4 * 2) {
            raw_pixels.extend_from_slice(&[0u8, 200, 0]);
        }
        let mut content = Vec::new();
        content.extend_from_slice(b"q 100 0 0 100 100 300 cm\nBI /W 4 /H 2 /CS /RGB /BPC 8 ID ");
        content.extend_from_slice(&raw_pixels);
        content.extend_from_slice(b" EI\nQ\n");

        let pdf = build_pdf_with_page_streams(vec![(content, CosDict::new())]);
        // Redact only the left half [100..150, 300..400].
        let rbox = RedactionBox {
            page_1based: 1,
            rect: PdfRect {
                x0: 100.0,
                y0: 300.0,
                x1: 150.0,
                y1: 400.0,
            },
        };
        let (redacted, report) = redact_boxes_with_decoder(
            &pdf,
            &[rbox],
            RedactionOptions::foi_default(),
            None,
        )
        .unwrap();
        assert_eq!(report.redacted_images, 1);

        // Verify inline image was promoted to an Image XObject with left half blacked out
        // and right half preserved (0, 200, 0), and no raw BI inline bytes remain.
        let mut container = PdfContainer::from_bytes(redacted).unwrap();
        let pages = collect_pages(&mut container).unwrap();
        let page_dict = container.resolve(pages[0].object_id).unwrap();
        let res = resolve_inherited_resources(&mut container, pages[0].object_id).unwrap();
        let stream = read_page_contents(&mut container, page_dict.as_dict().unwrap()).unwrap();
        assert!(!stream.windows(2).any(|w| w == b"BI"));
        assert!(stream.windows(12).any(|w| w == b"XO_SoraneRI_"));

        let xobjs = container
            .deref(res.unwrap().as_dict().unwrap().get(b"XObject").unwrap())
            .unwrap();
        let xobj_ref = xobjs
            .as_dict()
            .unwrap()
            .entries()
            .iter()
            .find(|(k, _)| k.starts_with(b"XO_SoraneRI_"))
            .map(|(_, v)| v.clone())
            .expect("promoted XObject");
        let CosObj::Stream { dict, data } = container.deref(&xobj_ref).unwrap() else {
            panic!("expected Image XObject stream");
        };
        let pixels = decode_stream_bytes(&dict, &data, container.raw_bytes()).unwrap();
        assert_eq!(pixels.len(), 4 * 2 * 3);
        // Left columns (px 0, 1) must be solid black; right columns (px 2, 3) still green.
        for row in 0..2 {
            for col in 0..2 {
                let off = (row * 4 + col) * 3;
                assert_eq!(&pixels[off..off + 3], &[0, 0, 0]);
            }
            for col in 2..4 {
                let off = (row * 4 + col) * 3;
                assert_eq!(&pixels[off..off + 3], &[0, 200, 0]);
            }
        }
    }

    #[test]
    fn vertical_cid_identity_v_redaction_preserves_surrounding_vertical_glyphs() {
        // Vertical Type0 font (/Identity-V) with /DW2 [880 -1000]:
        // 3 vertical glyphs at x=200, starting y=700, font size 20pt:
        //   glyph 0 (0x0001): y in [680..700]
        //   glyph 1 (0x0002): y in [660..680]  <-- redact this middle glyph
        //   glyph 2 (0x0003): y in [640..660]
        let mut cid_dict = CosDict::new();
        cid_dict.set(b"Type".to_vec(), CosObj::Name(b"Font".to_vec()));
        cid_dict.set(b"Subtype".to_vec(), CosObj::Name(b"CIDFontType2".to_vec()));
        cid_dict.set(b"BaseFont".to_vec(), CosObj::Name(b"MockVert".to_vec()));
        cid_dict.set(
            b"DW2".to_vec(),
            CosObj::Array(vec![CosObj::Int(880), CosObj::Int(-1000)]),
        );
        let mut type0 = CosDict::new();
        type0.set(b"Type".to_vec(), CosObj::Name(b"Font".to_vec()));
        type0.set(b"Subtype".to_vec(), CosObj::Name(b"Type0".to_vec()));
        type0.set(b"BaseFont".to_vec(), CosObj::Name(b"MockVert-V".to_vec()));
        type0.set(b"Encoding".to_vec(), CosObj::Name(b"Identity-V".to_vec()));
        type0.set(
            b"DescendantFonts".to_vec(),
            CosObj::Array(vec![CosObj::Dict(cid_dict)]),
        );

        let mut fonts_dict = CosDict::new();
        fonts_dict.set(b"FV".to_vec(), CosObj::Dict(type0));
        let mut res = CosDict::new();
        res.set(b"Font".to_vec(), CosObj::Dict(fonts_dict));

        let stream = b"BT /FV 20 Tf 200 700 Td <000100020003> Tj ET\n".to_vec();
        let pdf = build_pdf_with_page_streams(vec![(stream, res)]);

        let rbox = RedactionBox {
            page_1based: 1,
            rect: PdfRect {
                x0: 185.0,
                y0: 662.0,
                x1: 215.0,
                y1: 678.0,
            },
        };
        let (redacted, report) =
            redact_boxes_with_decoder(&pdf, &[rbox], RedactionOptions::foi_default(), None)
                .unwrap();
        assert_eq!(report.removed_glyphs, 1);

        let mut container = PdfContainer::from_bytes(redacted).unwrap();
        let pages = collect_pages(&mut container).unwrap();
        let pdict = container.resolve(pages[0].object_id).unwrap();
        let new_stream = read_page_contents(&mut container, pdict.as_dict().unwrap()).unwrap();
        let ops = parse_content_ops(&new_stream);
        let tj = ops
            .iter()
            .find(|o| o.op == b"TJ")
            .expect("rewritten vertical TJ operator");
        let CosObj::Array(elems) = &tj.operands[0] else {
            panic!("expected TJ array");
        };
        // Expect: [<0001> 1000 <0003>] — glyph 0x0002 removed, vertical advance +1000 preserved!
        assert_eq!(elems.len(), 3);
        assert_eq!(elems[0], CosObj::Str(CosString::Hex(vec![0x00, 0x01])));
        assert_eq!(elems[1], CosObj::Int(1000));
        assert_eq!(elems[2], CosObj::Str(CosString::Hex(vec![0x00, 0x03])));
    }

    #[test]
    fn ocr_text_index_candidate_scan_and_scene_pdf_rect_roundtrip() {
        use crate::scene::CharBox;

        // Roundtrip scene <-> pdf rect across all 4 rotations.
        let sample_scene = PdfRect {
            x0: 40.0,
            y0: 120.0,
            x1: 210.0,
            y1: 145.0,
        };
        for rot in [0u16, 90, 180, 270] {
            let info = PageInfo {
                index: 0,
                object_id: ObjectId::new(1, 0),
                media_box: PdfRect { x0: 0.0, y0: 0.0, x1: 595.0, y1: 842.0 },
                crop_box: PdfRect { x0: 0.0, y0: 0.0, x1: 595.0, y1: 842.0 },
                rotate: rot,
            };
            let pdf_r = scene_rect_to_pdf_rect(sample_scene, &info);
            let back = pdf_rect_to_scene_rect(pdf_r, &info);
            assert!((back.x0 - sample_scene.x0).abs() < 1e-3, "rot {rot}");
            assert!((back.y0 - sample_scene.y0).abs() < 1e-3, "rot {rot}");
            assert!((back.x1 - sample_scene.x1).abs() < 1e-3, "rot {rot}");
            assert!((back.y1 - sample_scene.y1).abs() < 1e-3, "rot {rot}");
        }

        // Synthetic OCR PageTextIndex (as produced by ibis-office-pdf::ocr) on a scanned page.
        let info = PageInfo {
            index: 0,
            object_id: ObjectId::new(1, 0),
            media_box: PdfRect { x0: 0.0, y0: 0.0, x1: 595.0, y1: 842.0 },
            crop_box: PdfRect { x0: 0.0, y0: 0.0, x1: 595.0, y1: 842.0 },
            rotate: 0,
        };
        let text = "連絡先 03-9999-8888 氏名：鈴木花子";
        let mut idx = PageTextIndex::default();
        for (i, ch) in text.chars().enumerate() {
            let x0 = 50.0 + i as f32 * 10.0;
            idx.chars.push(CharBox {
                ch,
                rect_pt: PdfRect {
                    x0,
                    y0: 100.0,
                    x1: x0 + 9.0,
                    y1: 114.0,
                },
                vertical: false,
                stream_op_index: 0,
            });
        }
        let cands = scan_page_text_index_candidates(
            &info,
            &idx,
            &[],
            &[PiiPreset::Phone, PiiPreset::JpNameField],
        );
        assert_eq!(cands.len(), 2);
        assert!(cands.iter().any(|c| c.matched_text == "03-9999-8888" && c.category == "phone"));
        assert!(cands.iter().any(|c| c.matched_text == "鈴木花子" && c.category == "jp_name_field"));
    }

    #[test]
    fn foi_redaction_strips_thumbs_piece_info_actual_text_and_all_annotations() {
        let mut builder = PdfBuilder::new();
        let pages_id = builder.alloc(CosObj::Null);
        let font_dict = {
            let mut d = CosDict::new();
            d.set(b"Type".to_vec(), CosObj::Name(b"Font".to_vec()));
            d.set(b"Subtype".to_vec(), CosObj::Name(b"Type1".to_vec()));
            d.set(b"BaseFont".to_vec(), CosObj::Name(b"Courier".to_vec()));
            d
        };
        let mut fonts = CosDict::new();
        fonts.set(b"F1".to_vec(), CosObj::Dict(font_dict));
        let mut res = CosDict::new();
        res.set(b"Font".to_vec(), CosObj::Dict(fonts));
        let res_id = builder.alloc(CosObj::Dict(res));

        // Stream has Marked Content /ActualText hiding "SECRET" around visible text.
        let stream = b"/Span <</ActualText (SECRET) /Alt (HIDDEN)>> BDC BT /F1 12 Tf 72 700 Td (Public SECRET) Tj ET EMC\n".to_vec();
        let mut sdict = CosDict::new();
        sdict.set(b"Length".to_vec(), CosObj::Int(stream.len() as i64));
        let content_id = builder.alloc(CosObj::Stream {
            dict: sdict,
            data: StreamData::Owned { bytes: stream, encoded: false },
        });

        // Page has a /Thumb image, /PieceInfo, and a non-intersecting /FileAttachment annotation.
        let mut thumb_dict = CosDict::new();
        thumb_dict.set(b"Width".to_vec(), CosObj::Int(1));
        thumb_dict.set(b"Height".to_vec(), CosObj::Int(1));
        thumb_dict.set(b"BitsPerComponent".to_vec(), CosObj::Int(8));
        thumb_dict.set(b"ColorSpace".to_vec(), CosObj::Name(b"DeviceGray".to_vec()));
        thumb_dict.set(b"Length".to_vec(), CosObj::Int(1));
        let thumb_id = builder.alloc(CosObj::Stream {
            dict: thumb_dict,
            data: StreamData::Owned { bytes: vec![128], encoded: false },
        });

        let mut annot = CosDict::new();
        annot.set(b"Type".to_vec(), CosObj::Name(b"Annot".to_vec()));
        annot.set(b"Subtype".to_vec(), CosObj::Name(b"FileAttachment".to_vec()));
        annot.set(b"Contents".to_vec(), CosObj::Str(CosString::Literal(b"SECRET attachment".to_vec())));
        annot.set(
            b"Rect".to_vec(),
            CosObj::Array(vec![CosObj::Int(10), CosObj::Int(10), CosObj::Int(30), CosObj::Int(30)]),
        );
        let annot_id = builder.alloc(CosObj::Dict(annot));

        let mut pdict = CosDict::new();
        pdict.set(b"Type".to_vec(), CosObj::Name(b"Page".to_vec()));
        pdict.set(b"Parent".to_vec(), CosObj::Ref(pages_id));
        pdict.set(
            b"MediaBox".to_vec(),
            CosObj::Array(vec![CosObj::Int(0), CosObj::Int(0), CosObj::Int(595), CosObj::Int(842)]),
        );
        pdict.set(b"Resources".to_vec(), CosObj::Ref(res_id));
        pdict.set(b"Contents".to_vec(), CosObj::Ref(content_id));
        pdict.set(b"Thumb".to_vec(), CosObj::Ref(thumb_id));
        pdict.set(b"PieceInfo".to_vec(), CosObj::Dict(CosDict::new()));
        pdict.set(b"Annots".to_vec(), CosObj::Array(vec![CosObj::Ref(annot_id)]));
        let page_id = builder.alloc(CosObj::Dict(pdict));

        let mut pages = CosDict::new();
        pages.set(b"Type".to_vec(), CosObj::Name(b"Pages".to_vec()));
        pages.set(b"Count".to_vec(), CosObj::Int(1));
        pages.set(b"Kids".to_vec(), CosObj::Array(vec![CosObj::Ref(page_id)]));
        builder.set(pages_id, CosObj::Dict(pages));

        let mut catalog = CosDict::new();
        catalog.set(b"Type".to_vec(), CosObj::Name(b"Catalog".to_vec()));
        catalog.set(b"Pages".to_vec(), CosObj::Ref(pages_id));
        let root_id = builder.alloc(CosObj::Dict(catalog));
        let pdf = builder.finish(root_id, None);

        // Redact only the "SECRET" word (approx x = 72 + 7*7.2 = 122.4 .. 170), NOT the corner annot!
        let rbox = RedactionBox {
            page_1based: 1,
            rect: PdfRect { x0: 120.0, y0: 695.0, x1: 175.0, y1: 715.0 },
        };
        let (redacted, report) =
            redact_boxes_with_decoder(&pdf, &[rbox], RedactionOptions::foi_default(), None)
                .unwrap();
        assert_eq!(report.removed_annots, 1);
        assert!(report.stripped_hidden_entries >= 4); // Thumb + PieceInfo + ActualText + Alt

        let mut c = PdfContainer::from_bytes(redacted.clone()).unwrap();
        let ps = collect_pages(&mut c).unwrap();
        let pd = c.resolve(ps[0].object_id).unwrap();
        let pdict_out = pd.as_dict().unwrap();
        assert!(pdict_out.get(b"Thumb").is_none());
        assert!(pdict_out.get(b"PieceInfo").is_none());
        assert!(pdict_out.get(b"Annots").is_none());
        let raw_out = read_page_contents(&mut c, pdict_out).unwrap();
        assert!(collect_actual_text_strings(&raw_out).is_empty());

        #[cfg(feature = "interpret")]
        {
            let before = inspect_foi_readiness(&pdf, &[], &["SECRET"]).unwrap();
            assert!(!before.ready);
            assert_eq!(before.pages_with_thumbnails, vec![1]);
            assert_eq!(before.remaining_annotations, 1);
            assert_eq!(before.actual_text_entries, 2);

            let ver = verify_redaction(&redacted, &[rbox], &["SECRET"]).unwrap();
            assert!(ver.verified_zero_leak);
            assert!(ver.metadata_stripped);

            let after = inspect_foi_readiness(&redacted, &[], &["SECRET"]).unwrap();
            assert!(after.ready, "checks: {:?}", after.checks);
        }
    }

    #[test]
    fn foi_redaction_removes_intersecting_vector_stamp_while_preserving_background_and_outside_lines() {
        // Page has:
        // 1. Full-page white background rect (0 0 595 842 re f) -> must be preserved
        // 2. Outside border line (50 200 m 500 200 l S) -> must be preserved
        // 3. Vector hanko/stamp path inside [300..340, 400..440] -> must be removed!
        let stream = b"1 1 1 rg 0 0 595 842 re f\n0 0 0 RG 50 200 m 500 200 l S\n1 0 0 RG 305 405 m 335 405 l 335 435 l 305 435 l h S\n".to_vec();
        let pdf = build_pdf_with_page_streams(vec![(stream, CosDict::new())]);

        let rbox = RedactionBox {
            page_1based: 1,
            rect: PdfRect { x0: 300.0, y0: 400.0, x1: 340.0, y1: 440.0 },
        };
        let (redacted, report) =
            redact_boxes_with_decoder(&pdf, &[rbox], RedactionOptions::foi_default(), None)
                .unwrap();
        assert_eq!(report.removed_vector_paths, 1);

        let mut c = PdfContainer::from_bytes(redacted).unwrap();
        let ps = collect_pages(&mut c).unwrap();
        let pd = c.resolve(ps[0].object_id).unwrap();
        let raw_out = String::from_utf8_lossy(&read_page_contents(&mut c, pd.as_dict().unwrap()).unwrap()).into_owned();
        // Full-page background and outside line survive; stamp coords (305 / 335) are gone.
        assert!(raw_out.contains("595 842 re"));
        assert!(raw_out.contains("50 200 m"));
        assert!(!raw_out.contains("305 405 m"));
    }

    #[test]
    fn foi_redaction_purges_hidden_text_outside_cropbox() {
        let mut builder = PdfBuilder::new();
        let pages_id = builder.alloc(CosObj::Null);
        let mut font_dict = CosDict::new();
        font_dict.set(b"Type".to_vec(), CosObj::Name(b"Font".to_vec()));
        font_dict.set(b"Subtype".to_vec(), CosObj::Name(b"Type1".to_vec()));
        font_dict.set(b"BaseFont".to_vec(), CosObj::Name(b"Courier".to_vec()));
        let mut fonts = CosDict::new();
        fonts.set(b"F1".to_vec(), CosObj::Dict(font_dict));
        let mut res = CosDict::new();
        res.set(b"Font".to_vec(), CosObj::Dict(fonts));
        let res_id = builder.alloc(CosObj::Dict(res));

        // MediaBox [0 0 595 842], CropBox [0 100 595 842].
        // Text at y=30 is hidden below CropBox; text at y=500 is visible!
        let stream = b"BT /F1 12 Tf 72 30 Td (OFFPAGE_SECRET) Tj ET\nBT /F1 12 Tf 72 500 Td (VISIBLE_OK) Tj ET\n".to_vec();
        let mut sdict = CosDict::new();
        sdict.set(b"Length".to_vec(), CosObj::Int(stream.len() as i64));
        let content_id = builder.alloc(CosObj::Stream {
            dict: sdict,
            data: StreamData::Owned { bytes: stream, encoded: false },
        });

        let mut pdict = CosDict::new();
        pdict.set(b"Type".to_vec(), CosObj::Name(b"Page".to_vec()));
        pdict.set(b"Parent".to_vec(), CosObj::Ref(pages_id));
        pdict.set(
            b"MediaBox".to_vec(),
            CosObj::Array(vec![CosObj::Int(0), CosObj::Int(0), CosObj::Int(595), CosObj::Int(842)]),
        );
        pdict.set(
            b"CropBox".to_vec(),
            CosObj::Array(vec![CosObj::Int(0), CosObj::Int(100), CosObj::Int(595), CosObj::Int(842)]),
        );
        pdict.set(b"Resources".to_vec(), CosObj::Ref(res_id));
        pdict.set(b"Contents".to_vec(), CosObj::Ref(content_id));
        let page_id = builder.alloc(CosObj::Dict(pdict));

        let mut pages = CosDict::new();
        pages.set(b"Type".to_vec(), CosObj::Name(b"Pages".to_vec()));
        pages.set(b"Count".to_vec(), CosObj::Int(1));
        pages.set(b"Kids".to_vec(), CosObj::Array(vec![CosObj::Ref(page_id)]));
        builder.set(pages_id, CosObj::Dict(pages));

        let mut catalog = CosDict::new();
        catalog.set(b"Type".to_vec(), CosObj::Name(b"Catalog".to_vec()));
        catalog.set(b"Pages".to_vec(), CosObj::Ref(pages_id));
        let root_id = builder.alloc(CosObj::Dict(catalog));
        let pdf = builder.finish(root_id, None);

        // Even with zero explicit redaction boxes, FOI mode silently purges off-CropBox hidden text!
        let (redacted, report) =
            redact_boxes_with_decoder(&pdf, &[], RedactionOptions::foi_default(), None).unwrap();
        assert!(report.removed_glyphs > 0);
        let mut c = PdfContainer::from_bytes(redacted).unwrap();
        let ps = collect_pages(&mut c).unwrap();
        let pd = c.resolve(ps[0].object_id).unwrap();
        let raw_out = String::from_utf8_lossy(&read_page_contents(&mut c, pd.as_dict().unwrap()).unwrap()).into_owned();
        assert!(!raw_out.contains("OFFPAGE_SECRET"));
        assert!(raw_out.contains("VISIBLE_OK"));
        // Outer margin should NOT have a black box drawn on it.
        assert!(!raw_out.contains("0 0 0 rg"));
    }

    #[test]
    fn foi_redaction_destroys_smask_alpha_silhouette_while_preserving_unredacted_transparency() {
        // 4x4 white RGB image with a /SMask where top half has a stamp silhouette (alpha=200)
        // and bottom half is semi-transparent background (alpha=40).
        let mut builder = crate::page_ops::PdfBuilder::new();
        let pages_id = builder.alloc(CosObj::Null);

        let smask_pixels: Vec<u8> = vec![
            200, 200, 200, 200, // top row (v in 0.75..1.0) -> redacted!
            200, 200, 200, 200, // row 1   (v in 0.50..0.75) -> redacted!
            40, 40, 40, 40,     // row 2   (v in 0.25..0.50) -> unredacted!
            40, 40, 40, 40,     // bottom  (v in 0.00..0.25) -> unredacted!
        ];
        let mut sm_dict = CosDict::new();
        sm_dict.set(b"Type".to_vec(), CosObj::Name(b"XObject".to_vec()));
        sm_dict.set(b"Subtype".to_vec(), CosObj::Name(b"Image".to_vec()));
        sm_dict.set(b"Width".to_vec(), CosObj::Int(4));
        sm_dict.set(b"Height".to_vec(), CosObj::Int(4));
        sm_dict.set(b"BitsPerComponent".to_vec(), CosObj::Int(8));
        sm_dict.set(b"ColorSpace".to_vec(), CosObj::Name(b"DeviceGray".to_vec()));
        sm_dict.set(b"Length".to_vec(), CosObj::Int(smask_pixels.len() as i64));
        let smask_id = builder.alloc(CosObj::Stream {
            dict: sm_dict,
            data: StreamData::Owned {
                bytes: smask_pixels,
                encoded: false,
            },
        });

        let rgb_pixels = vec![255u8; 4 * 4 * 3];
        let mut img_dict = CosDict::new();
        img_dict.set(b"Type".to_vec(), CosObj::Name(b"XObject".to_vec()));
        img_dict.set(b"Subtype".to_vec(), CosObj::Name(b"Image".to_vec()));
        img_dict.set(b"Width".to_vec(), CosObj::Int(4));
        img_dict.set(b"Height".to_vec(), CosObj::Int(4));
        img_dict.set(b"BitsPerComponent".to_vec(), CosObj::Int(8));
        img_dict.set(b"ColorSpace".to_vec(), CosObj::Name(b"DeviceRGB".to_vec()));
        img_dict.set(b"SMask".to_vec(), CosObj::Ref(smask_id));
        img_dict.set(b"Length".to_vec(), CosObj::Int(rgb_pixels.len() as i64));
        let img_id = builder.alloc(CosObj::Stream {
            dict: img_dict,
            data: StreamData::Owned {
                bytes: rgb_pixels,
                encoded: false,
            },
        });

        let stream = b"q 100 0 0 100 50 50 cm /Im0 Do Q\n".to_vec();
        let mut cdict = CosDict::new();
        cdict.set(b"Length".to_vec(), CosObj::Int(stream.len() as i64));
        let cid = builder.alloc(CosObj::Stream {
            dict: cdict,
            data: StreamData::Owned {
                bytes: stream,
                encoded: false,
            },
        });

        let mut xobjs = CosDict::new();
        xobjs.set(b"Im0".to_vec(), CosObj::Ref(img_id));
        let mut res = CosDict::new();
        res.set(b"XObject".to_vec(), CosObj::Dict(xobjs));
        let mut pdict = CosDict::new();
        pdict.set(b"Type".to_vec(), CosObj::Name(b"Page".to_vec()));
        pdict.set(b"Parent".to_vec(), CosObj::Ref(pages_id));
        pdict.set(
            b"MediaBox".to_vec(),
            CosObj::Array(vec![
                CosObj::Int(0),
                CosObj::Int(0),
                CosObj::Int(200),
                CosObj::Int(200),
            ]),
        );
        pdict.set(b"Resources".to_vec(), CosObj::Dict(res));
        pdict.set(b"Contents".to_vec(), CosObj::Ref(cid));
        let page_id = builder.alloc(CosObj::Dict(pdict));

        let mut pages = CosDict::new();
        pages.set(b"Type".to_vec(), CosObj::Name(b"Pages".to_vec()));
        pages.set(b"Count".to_vec(), CosObj::Int(1));
        pages.set(b"Kids".to_vec(), CosObj::Array(vec![CosObj::Ref(page_id)]));
        builder.set(pages_id, CosObj::Dict(pages));

        let mut catalog = CosDict::new();
        catalog.set(b"Type".to_vec(), CosObj::Name(b"Catalog".to_vec()));
        catalog.set(b"Pages".to_vec(), CosObj::Ref(pages_id));
        let root_id = builder.alloc(CosObj::Dict(catalog));
        let pdf = builder.finish(root_id, None);

        // Redact top half of the image (y in 100..150 -> v in 0.5..1.0).
        let rbox = RedactionBox {
            page_1based: 1,
            rect: PdfRect {
                x0: 50.0,
                y0: 100.0,
                x1: 150.0,
                y1: 150.0,
            },
        };
        let (out, rep) =
            redact_boxes_with_decoder(&pdf, &[rbox], RedactionOptions::foi_default(), None)
                .unwrap();
        assert_eq!(rep.redacted_images, 1);

        let mut c = PdfContainer::from_bytes(out).unwrap();
        let ps = collect_pages(&mut c).unwrap();
        let pd = c.resolve(ps[0].object_id).unwrap();
        let res_d = c.deref(pd.as_dict().unwrap().get(b"Resources").unwrap()).unwrap();
        let xobj_d = c.deref(res_d.as_dict().unwrap().get(b"XObject").unwrap()).unwrap();
        let im_obj = c.deref(xobj_d.as_dict().unwrap().get(b"Im0").unwrap()).unwrap();
        let CosObj::Stream { dict: im_dict, data: im_data } = im_obj else {
            panic!("expected image stream");
        };
        let rgb = decode_stream_bytes(&im_dict, &im_data, c.raw_bytes()).unwrap();
        // Top-left pixel (row 0) must be black; bottom-left pixel (row 3) must remain white.
        assert_eq!(&rgb[0..3], &[0, 0, 0]);
        assert_eq!(&rgb[12 * 3..12 * 3 + 3], &[255, 255, 255]);

        // Verify /SMask had its redacted top half overwritten to solid opaque 255 (destroying 200 silhouette)
        // while preserving bottom half transparency (40)!
        let sm_obj = c.deref(im_dict.get(b"SMask").expect("SMask preserved")).unwrap();
        let CosObj::Stream { dict: sm_d, data: sm_data } = sm_obj else {
            panic!("expected SMask stream");
        };
        let alpha = decode_stream_bytes(&sm_d, &sm_data, c.raw_bytes()).unwrap();
        assert_eq!(alpha[0], 255, "redacted SMask pixel must be solid opaque 255");
        assert_eq!(alpha[12], 40, "unredacted SMask pixel must retain original alpha");
    }

    #[cfg(feature = "interpret")]
    #[test]
    fn foi_redaction_decodes_ccittfax_bilevel_scanned_image_via_hayro() {
        let mut builder = crate::page_ops::PdfBuilder::new();
        let pages_id = builder.alloc(CosObj::Null);

        // Valid CCITT Group 4 (K=-1) 2-row all-white 8x2 bitstream:
        // Row 0: V(0) = `1`, Row 1: V(0) = `1`, EOFB = `000000000001 000000000001`.
        let fax_data = vec![0xC0u8, 0x04, 0x00, 0x40];
        let mut dp = CosDict::new();
        dp.set(b"K".to_vec(), CosObj::Int(-1));
        dp.set(b"Columns".to_vec(), CosObj::Int(8));
        dp.set(b"Rows".to_vec(), CosObj::Int(2));
        let mut img_dict = CosDict::new();
        img_dict.set(b"Type".to_vec(), CosObj::Name(b"XObject".to_vec()));
        img_dict.set(b"Subtype".to_vec(), CosObj::Name(b"Image".to_vec()));
        img_dict.set(b"Width".to_vec(), CosObj::Int(8));
        img_dict.set(b"Height".to_vec(), CosObj::Int(2));
        img_dict.set(b"BitsPerComponent".to_vec(), CosObj::Int(1));
        img_dict.set(b"ColorSpace".to_vec(), CosObj::Name(b"DeviceGray".to_vec()));
        img_dict.set(b"Filter".to_vec(), CosObj::Name(b"CCITTFaxDecode".to_vec()));
        img_dict.set(b"DecodeParms".to_vec(), CosObj::Dict(dp));
        img_dict.set(b"Length".to_vec(), CosObj::Int(fax_data.len() as i64));
        let img_id = builder.alloc(CosObj::Stream {
            dict: img_dict,
            data: StreamData::Owned {
                bytes: fax_data,
                encoded: true,
            },
        });

        let stream = b"q 100 0 0 100 50 50 cm /Im0 Do Q\n".to_vec();
        let mut cdict = CosDict::new();
        cdict.set(b"Length".to_vec(), CosObj::Int(stream.len() as i64));
        let cid = builder.alloc(CosObj::Stream {
            dict: cdict,
            data: StreamData::Owned {
                bytes: stream,
                encoded: false,
            },
        });

        let mut xobjs = CosDict::new();
        xobjs.set(b"Im0".to_vec(), CosObj::Ref(img_id));
        let mut res = CosDict::new();
        res.set(b"XObject".to_vec(), CosObj::Dict(xobjs));
        let mut pdict = CosDict::new();
        pdict.set(b"Type".to_vec(), CosObj::Name(b"Page".to_vec()));
        pdict.set(b"Parent".to_vec(), CosObj::Ref(pages_id));
        pdict.set(
            b"MediaBox".to_vec(),
            CosObj::Array(vec![
                CosObj::Int(0),
                CosObj::Int(0),
                CosObj::Int(200),
                CosObj::Int(200),
            ]),
        );
        pdict.set(b"Resources".to_vec(), CosObj::Dict(res));
        pdict.set(b"Contents".to_vec(), CosObj::Ref(cid));
        let page_id = builder.alloc(CosObj::Dict(pdict));

        let mut pages = CosDict::new();
        pages.set(b"Type".to_vec(), CosObj::Name(b"Pages".to_vec()));
        pages.set(b"Count".to_vec(), CosObj::Int(1));
        pages.set(b"Kids".to_vec(), CosObj::Array(vec![CosObj::Ref(page_id)]));
        builder.set(pages_id, CosObj::Dict(pages));

        let mut catalog = CosDict::new();
        catalog.set(b"Type".to_vec(), CosObj::Name(b"Catalog".to_vec()));
        catalog.set(b"Pages".to_vec(), CosObj::Ref(pages_id));
        let root_id = builder.alloc(CosObj::Dict(catalog));
        let pdf = builder.finish(root_id, None);

        // Redact left half of the CCITTFax G4 scanned image (without any external image_decoder!).
        let rbox = RedactionBox {
            page_1based: 1,
            rect: PdfRect {
                x0: 50.0,
                y0: 50.0,
                x1: 100.0,
                y1: 150.0,
            },
        };
        let (out, rep) =
            redact_boxes_with_decoder(&pdf, &[rbox], RedactionOptions::foi_default(), None)
                .unwrap();
        assert_eq!(rep.redacted_images, 1);

        let mut c = PdfContainer::from_bytes(out).unwrap();
        let ps = collect_pages(&mut c).unwrap();
        let pd = c.resolve(ps[0].object_id).unwrap();
        let res_d = c.deref(pd.as_dict().unwrap().get(b"Resources").unwrap()).unwrap();
        let xobj_d = c.deref(res_d.as_dict().unwrap().get(b"XObject").unwrap()).unwrap();
        let im_obj = c.deref(xobj_d.as_dict().unwrap().get(b"Im0").unwrap()).unwrap();
        let CosObj::Stream { dict: im_dict, data: im_data } = im_obj else {
            panic!("expected image stream");
        };
        assert_eq!(im_dict.get_name(b"Filter"), Some(b"FlateDecode".as_slice()));
        let rgb = decode_stream_bytes(&im_dict, &im_data, c.raw_bytes()).unwrap();
        // Left pixel (x=0) must be black (0,0,0); right pixel (x=7) must remain white (255,255,255).
        assert_eq!(&rgb[0..3], &[0, 0, 0]);
        assert_eq!(&rgb[7 * 3..7 * 3 + 3], &[255, 255, 255]);
    }

    #[cfg(feature = "interpret")]
    fn build_simple_courier_pdf(stream: &[u8]) -> Vec<u8> {
        let mut f1 = CosDict::new();
        f1.set(b"Type".to_vec(), CosObj::Name(b"Font".to_vec()));
        f1.set(b"Subtype".to_vec(), CosObj::Name(b"Type1".to_vec()));
        f1.set(b"BaseFont".to_vec(), CosObj::Name(b"Courier".to_vec()));
        let mut fonts = CosDict::new();
        fonts.set(b"F1".to_vec(), CosObj::Dict(f1));
        let mut res = CosDict::new();
        res.set(b"Font".to_vec(), CosObj::Dict(fonts));
        build_pdf_with_page_streams(vec![(stream.to_vec(), res)])
    }

    #[cfg(feature = "interpret")]
    #[test]
    fn foi_redaction_unlocks_password_encrypted_pdf_into_unencrypted_disclosed_copy() {
        let plain =
            build_simple_courier_pdf(b"BT /F1 12 Tf 72 720 Td (Public TEL 090-1234-5678) Tj ET\n");
        let mut seed = 0x5Au8;
        let mut rng = |buf: &mut [u8]| {
            for b in buf.iter_mut() {
                seed = seed.wrapping_mul(31).wrapping_add(7);
                *b = seed;
            }
        };
        let encrypted = PdfContainer::encrypt_bytes_aes256(
            plain,
            "user-secret",
            Some("owner-secret"),
            crate::Permissions::ALL,
            true,
            &mut rng,
        )
        .unwrap();
        assert!(PdfContainer::from_bytes(encrypted.clone()).is_err());

        let unlocked = PdfContainer::decrypt_to_unencrypted(&encrypted, "user-secret").unwrap();
        let cands = scan_redaction_candidates(&unlocked, None, &[], &[PiiPreset::Phone]).unwrap();
        assert_eq!(cands.len(), 1);
        let rbox = RedactionBox {
            page_1based: cands[0].page_1based,
            rect: cands[0].rect,
        };

        let (redacted, rep) = redact_boxes_with_password_and_decoder(
            &encrypted,
            Some("user-secret"),
            &[rbox],
            RedactionOptions::foi_default(),
            None,
        )
        .unwrap();
        assert_eq!(rep.boxes_applied, 1);

        let readiness = inspect_foi_readiness(&redacted, &[PiiPreset::Phone], &["090-1234-5678"]).unwrap();
        assert!(readiness.ready, "unlocked redacted PDF must be unencrypted and FOI-ready: {:?}", readiness.checks);
        assert!(!readiness.is_encrypted);
    }

    #[cfg(feature = "interpret")]
    #[test]
    fn generate_foi_review_vector_overlay_pdf_preserves_text_with_translucent_crimson_boxes() {
        let plain =
            build_simple_courier_pdf(b"BT /F1 12 Tf 72 720 Td (Secret 090-1234-5678) Tj ET\n");
        let rbox = RedactionBox {
            page_1based: 1,
            rect: PdfRect {
                x0: 110.0,
                y0: 714.0,
                x1: 240.0,
                y1: 734.0,
            },
        };
        let preview = generate_foi_review_vector_overlay_pdf(&plain, &[rbox]).unwrap();
        let hits = scan_redaction_candidates(&preview, None, &["090-1234-5678"], &[]).unwrap();
        assert!(!hits.is_empty(), "vector review preview must keep original text readable");
        let mut c = PdfContainer::from_bytes(preview).unwrap();
        let ps = collect_pages(&mut c).unwrap();
        let pd = c.resolve(ps[0].object_id).unwrap();
        let res = c.deref(pd.as_dict().unwrap().get(b"Resources").unwrap()).unwrap();
        let gs = c.deref(res.as_dict().unwrap().get(b"ExtGState").unwrap()).unwrap();
        assert!(gs.as_dict().unwrap().get(b"GS_SoraneRev").is_some());
    }
}

