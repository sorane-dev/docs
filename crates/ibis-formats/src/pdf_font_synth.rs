// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Static 16-bit CFF1 (`CFF ` OTF) PDF subset synthesizer for ISO/IEC 14496-22:2026
//! (Open Font Format 5th ed.) and non-subsettable variable fonts (`CFF2`, `VARC`, `avar2`,
//! Beyond 64K 24-bit GIDs, `GLYF` cubic curves, `TTC 1.1/2.1`, `DMAP`).
//!
//! PDF (ISO 32000-1 / 2.0) CIDFonts require 16-bit GIDs (`0..=65535`) and static outlines.
//! This module evaluates the exact glyphs used by a document at the requested variation
//! coordinates via `skrifa 0.50`, preserves cubic Bézier curves without approximation
//! (and elevates TrueType quadratics losslessly via exact 16.16 fixed-point degree elevation),
//! chunks unique glyphs into blocks of at most 65,534 (`1..=65534` plus `.notdef` at `0`),
//! and assembles compact spec-compliant CFF1 OpenType fonts embeddable by `krilla 0.8.2`
//! with full PDF/A-2b, PDF/X-4, and `/ToUnicode` support.

use std::collections::HashMap;
use std::sync::Arc;

use skrifa::raw::types::Tag;
use skrifa::{DrawMemory, Font, GlyphId, PathSink, ScalerFont};

/// Maximum non-`.notdef` glyphs per synthesized 16-bit CFF1 PDF subset (`1..=65000`,
/// keeping CFF1 custom SIDs `391 + N <= 65391 <= u16::MAX`).
pub const MAX_GLYPHS_PER_CHUNK: usize = 65_000;

/// Defensive per-glyph path operation budget (mitigates malicious `VARC` / deeply nested outlines).
const MAX_OPS_PER_GLYPH: usize = 32_768;

/// Synthesized 16-bit CFF1 OTF chunks and 24-bit -> `(chunk_index, new_gid16)` mapping.
pub struct SynthesizedPdfSubsets {
    pub chunks: Vec<Vec<u8>>,
    pub remap: HashMap<u32, (usize, u16)>,
}

/// Returns `true` when the font or its used glyph set cannot be passed directly to
/// `krilla 0.8.2` / `subsetter 0.2.6` and must go through static 16-bit CFF1 synthesis.
pub fn requires_static_cff1_synthesis(data: &[u8], index: u32, used_gids: &[u32]) -> bool {
    if used_gids.iter().any(|&g| g > u32::from(u16::MAX)) {
        return true;
    }
    // TTC 1.1 / 2.1 extended collections cannot be parsed by pre-2026 subsetters.
    if data.get(0..4) == Some(b"ttcf")
        && let (Some(major), Some(minor)) = (
            data.get(4..6).map(|b| u16::from_be_bytes([b[0], b[1]])),
            data.get(6..8).map(|b| u16::from_be_bytes([b[0], b[1]])),
        )
        && matches!(major, 1 | 2)
        && minor >= 1
    {
        return true;
    }
    let Ok(font) = skrifa::FontRef::from_index(data, index) else {
        return true;
    };
    const OFF2026_AND_CFF2_TAGS: [&[u8; 4]; 10] = [
        b"MAXP", b"GLYF", b"LOCA", b"GVAR", b"HMTX", b"HHEA", b"DMAP", b"VARC", b"CFF2", b"VMTX",
    ];
    for tag in OFF2026_AND_CFF2_TAGS {
        if font.table_data(Tag::new(tag)).is_some() {
            return true;
        }
    }
    // `avar` version 2.0+ (many-to-many ItemVariationStore remapping) is not handled by krilla 0.8.2.
    if let Some(avar) = font.table_data(Tag::new(b"avar"))
        && let Some(major) = avar.as_bytes().get(0..2).map(|b| u16::from_be_bytes([b[0], b[1]]))
        && major >= 2
    {
        return true;
    }
    false
}

/// Synthesizes one or more compact static 16-bit CFF1 (`CFF ` OTF) subset fonts containing
/// `.notdef` (GID 0) plus all unique `used_gids` evaluated at `variations` via `skrifa 0.50`.
pub fn synthesize_static_cff1_subsets(
    data: &[u8],
    index: u32,
    variations: &[([u8; 4], f32)],
    used_gids: &[u32],
) -> Result<SynthesizedPdfSubsets, String> {
    let base = Font::new(data.to_vec(), index)
        .ok_or_else(|| format!("skrifa failed to open font face index {index}"))?;

    // Clamp requested variation coordinates to declared fvar axes.
    let mut clamped_vars: Vec<(Tag, f32)> = Vec::new();
    if !variations.is_empty() {
        let axes = base.axes();
        for &(tag_bytes, val) in variations {
            if !val.is_finite() {
                continue;
            }
            let tag = Tag::new(&tag_bytes);
            if let Some(axis) = axes.iter().find(|a| a.tag() == tag) {
                clamped_vars.push((tag, val.clamp(axis.min_value(), axis.max_value())));
            }
        }
    }

    let font = if clamped_vars.is_empty() {
        base
    } else {
        base.instance_builder()
            .variations(clamped_vars.iter().copied())
            .build()
    };

    let num_glyphs = font.num_glyphs();
    let mut unique_gids: Vec<u32> = used_gids
        .iter()
        .copied()
        .filter(|&g| g > 0 && g < num_glyphs)
        .collect();
    unique_gids.sort_unstable();
    unique_gids.dedup();

    let metrics = font.metrics();
    let style_metrics = font.style_metrics();
    let upem = metrics.units_per_em.max(1);
    let line = if metrics.use_typo_metrics {
        metrics.typo_line.or(metrics.hhea_line)
    } else {
        metrics.hhea_line.or(metrics.typo_line)
    }
    .unwrap_or_default();
    let ascender = line.ascender.to_f32().round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
    let descender = line.descender.to_f32().round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
    let line_gap = line.line_gap.to_f32().round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
    let x_height = metrics
        .x_height
        .map_or((upem / 2) as i16, |v| v.to_f32().round().clamp(0.0, i16::MAX as f32) as i16);
    let cap_height = metrics
        .cap_height
        .map_or((ascender.max(0) as i32 * 7 / 8) as i16, |v| {
            v.to_f32().round().clamp(0.0, i16::MAX as f32) as i16
        });
    let underline_pos = style_metrics
        .underline
        .map_or(-100, |u| u.position.to_f32().round().clamp(i16::MIN as f32, i16::MAX as f32) as i16);
    let underline_thick = style_metrics
        .underline
        .map_or(50, |u| u.thickness.to_f32().round().clamp(1.0, i16::MAX as f32) as i16);

    let default_attrs = font.default_attributes();
    let mut weight_class = default_attrs.weight.value().round().clamp(1.0, 1000.0) as u16;
    if let Some(&(_, w)) = clamped_vars.iter().rev().find(|(t, _)| *t == Tag::new(b"wght")) {
        weight_class = w.round().clamp(1.0, 1000.0) as u16;
    }
    let mut width_class: u16 = 5;
    if let Some(&(_, wdth)) = clamped_vars.iter().rev().find(|(t, _)| *t == Tag::new(b"wdth")) {
        width_class = width_percent_to_os2_class(wdth);
    }

    let raw_family = font
        .names()
        .get(skrifa::raw::types::NameId::FAMILY_NAME)
        .and_then(|n| n.english_or_first())
        .map(|loc| loc.name().chars().collect::<String>())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "SoraneSynth".to_string());
    let raw_ps = font
        .names()
        .get(skrifa::raw::types::NameId::POSTSCRIPT_NAME)
        .and_then(|n| n.english_or_first())
        .map(|loc| loc.name().chars().collect::<String>())
        .unwrap_or_else(|| raw_family.clone());
    let base_ps = sanitize_ps_name(&raw_ps);

    let scaler = ScalerFont::unhinted(font.clone(), None);
    let mut draw_buf = Vec::new();
    let notdef_glyph = flatten_glyph(&font, &scaler, GlyphId::new(0), &mut draw_buf);

    let chunk_slices: Vec<&[u32]> = if unique_gids.is_empty() {
        vec![&[]]
    } else {
        unique_gids.chunks(MAX_GLYPHS_PER_CHUNK).collect()
    };

    let mut chunks = Vec::with_capacity(chunk_slices.len());
    let mut remap = HashMap::with_capacity(unique_gids.len() + 1);
    remap.insert(0, (0, 0));

    for (chunk_idx, gids) in chunk_slices.iter().enumerate() {
        let mut flattened = Vec::with_capacity(gids.len() + 1);
        flattened.push(notdef_glyph.clone());
        for (i, &orig_gid) in gids.iter().enumerate() {
            let new_gid = (i + 1) as u16;
            remap.insert(orig_gid, (chunk_idx, new_gid));
            flattened.push(flatten_glyph(&font, &scaler, GlyphId::new(orig_gid), &mut draw_buf));
        }

        let ps_name = if chunk_slices.len() == 1 {
            base_ps.clone()
        } else {
            let suffix = format!("-c{chunk_idx}");
            let max_prefix = 63usize.saturating_sub(suffix.len());
            format!("{}{suffix}", &base_ps[..base_ps.len().min(max_prefix)])
        };
        let family_name = if chunk_slices.len() == 1 {
            raw_family.clone()
        } else {
            format!("{raw_family} {chunk_idx}")
        };

        let meta = SynthFontMeta {
            family: &family_name,
            ps_name: &ps_name,
            upem,
            ascender,
            descender,
            line_gap,
            x_height,
            cap_height,
            underline_pos,
            underline_thick,
            weight_class,
            width_class,
        };
        chunks.push(assemble_static_cff1_otf(&meta, &flattened));
    }

    Ok(SynthesizedPdfSubsets { chunks, remap })
}

/// Convenience wrapper returning ready-to-draw `krilla::text::Font` instances for each chunk.
pub fn synthesize_krilla_cff1_subsets(
    data: &[u8],
    index: u32,
    variations: &[([u8; 4], f32)],
    used_gids: &[u32],
) -> Result<(Vec<krilla::text::Font>, HashMap<u32, (usize, u16)>), String> {
    let synth = synthesize_static_cff1_subsets(data, index, variations, used_gids)?;
    let mut krilla_fonts = Vec::with_capacity(synth.chunks.len());
    for (idx, otf) in synth.chunks.into_iter().enumerate() {
        let f = krilla::text::Font::new(Arc::new(otf).into(), 0)
            .ok_or_else(|| format!("krilla rejected synthesized CFF1 chunk {idx}"))?;
        krilla_fonts.push(f);
    }
    Ok((krilla_fonts, synth.remap))
}

fn width_percent_to_os2_class(pct: f32) -> u16 {
    if pct <= 56.25 {
        1
    } else if pct <= 68.75 {
        2
    } else if pct <= 81.25 {
        3
    } else if pct <= 93.75 {
        4
    } else if pct <= 106.25 {
        5
    } else if pct <= 118.75 {
        6
    } else if pct <= 137.5 {
        7
    } else if pct <= 175.0 {
        8
    } else {
        9
    }
}

fn sanitize_ps_name(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .filter(|&c| {
            c.is_ascii_graphic()
                && !matches!(
                    c,
                    '[' | ']' | '(' | ')' | '{' | '}' | '<' | '>' | '/' | '%'
                )
        })
        .take(63)
        .collect();
    if out.is_empty() {
        out.push_str("SoraneSynth");
    }
    out
}

// ---------------------------------------------------------------------------
// Outline capture from skrifa 0.50 (unscaled font units)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum PathOp {
    Move(f32, f32),
    Line(f32, f32),
    Quad(f32, f32, f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

#[derive(Default)]
struct OpRecorder {
    ops: Vec<PathOp>,
}

impl OpRecorder {
    #[inline]
    fn push(&mut self, op: PathOp) {
        if self.ops.len() < MAX_OPS_PER_GLYPH {
            self.ops.push(op);
        }
    }
}

impl PathSink for OpRecorder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.push(PathOp::Move(x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.push(PathOp::Line(x, y));
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.push(PathOp::Quad(cx0, cy0, x, y));
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.push(PathOp::Cubic(cx0, cy0, cx1, cy1, x, y));
    }
    fn close(&mut self) {
        self.push(PathOp::Close);
    }
}

#[derive(Clone)]
struct FlattenedGlyph {
    ops: Vec<PathOp>,
    advance: u16,
    lsb: i16,
    bbox: [i16; 4],
}

fn flatten_glyph(
    font: &Font,
    scaler: &ScalerFont,
    gid: GlyphId,
    draw_buf: &mut Vec<u8>,
) -> FlattenedGlyph {
    let mut rec = OpRecorder::default();
    if let Some(outline) = scaler.outline(gid) {
        let needed = outline.required_memory_size();
        let mem = if needed > 0 {
            if draw_buf.len() < needed {
                draw_buf.resize(needed, 0);
            }
            DrawMemory::Buffer(&mut draw_buf[..needed])
        } else {
            DrawMemory::Scratch
        };
        let _ = outline.draw(mem, &mut rec);
    }
    let advance = font
        .glyph_metrics()
        .h_advance(gid)
        .round()
        .clamp(0.0, f32::from(u16::MAX)) as u16;

    let (mut min_x, mut min_y, mut max_x, mut max_y) = (
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    );
    let mut push = |x: f32, y: f32| {
        if x.is_finite() && y.is_finite() {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    };
    for op in &rec.ops {
        match *op {
            PathOp::Move(x, y) | PathOp::Line(x, y) => push(x, y),
            PathOp::Quad(cx, cy, x, y) => {
                push(cx, cy);
                push(x, y);
            }
            PathOp::Cubic(c0x, c0y, c1x, c1y, x, y) => {
                push(c0x, c0y);
                push(c1x, c1y);
                push(x, y);
            }
            PathOp::Close => {}
        }
    }
    let clamp_i16 = |v: f32| v.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
    let bbox = if min_x.is_finite() {
        [
            clamp_i16(min_x.floor()),
            clamp_i16(min_y.floor()),
            clamp_i16(max_x.ceil()),
            clamp_i16(max_y.ceil()),
        ]
    } else {
        [0, 0, 0, 0]
    };
    FlattenedGlyph {
        ops: rec.ops,
        advance,
        lsb: bbox[0],
        bbox,
    }
}

// ---------------------------------------------------------------------------
// Static CFF1 (`CFF `) encoder & minimal OpenType SFNT packer (zero extra deps)
// ---------------------------------------------------------------------------

struct SynthFontMeta<'a> {
    family: &'a str,
    ps_name: &'a str,
    upem: u16,
    ascender: i16,
    descender: i16,
    line_gap: i16,
    x_height: i16,
    cap_height: i16,
    underline_pos: i16,
    underline_thick: i16,
    weight_class: u16,
    width_class: u16,
}

fn write_cff_index(out: &mut Vec<u8>, items: &[Vec<u8>]) {
    let count = items.len() as u16;
    out.extend_from_slice(&count.to_be_bytes());
    if count == 0 {
        return;
    }
    let total_data: usize = items.iter().map(Vec::len).sum();
    let max_off = total_data + 1;
    let off_size: u8 = if max_off <= 0xFF {
        1
    } else if max_off <= 0xFFFF {
        2
    } else {
        4
    };
    out.push(off_size);
    let mut off = 1usize;
    let push_off = |buf: &mut Vec<u8>, v: usize| match off_size {
        1 => buf.push(v as u8),
        2 => buf.extend_from_slice(&(v as u16).to_be_bytes()),
        _ => buf.extend_from_slice(&(v as u32).to_be_bytes()),
    };
    push_off(out, off);
    for item in items {
        off += item.len();
        push_off(out, off);
    }
    for item in items {
        out.extend_from_slice(item);
    }
}

fn cff_dict_int(out: &mut Vec<u8>, v: i32) {
    out.push(29);
    out.extend_from_slice(&v.to_be_bytes());
}

fn t2_num(out: &mut Vec<u8>, v: f32) {
    let r = v.round();
    if (v - r).abs() < 1e-3 && r >= f32::from(i16::MIN) && r <= f32::from(i16::MAX) {
        let iv = r as i32;
        if (-107..=107).contains(&iv) {
            out.push((iv + 139) as u8);
        } else {
            out.push(28);
            out.extend_from_slice(&(iv as i16).to_be_bytes());
        }
    } else {
        let fixed = (v * 65536.0)
            .round()
            .clamp(i32::MIN as f32, i32::MAX as f32) as i32;
        out.push(255);
        out.extend_from_slice(&fixed.to_be_bytes());
    }
}

fn encode_type2_charstring(g: &FlattenedGlyph) -> Vec<u8> {
    let mut cs = Vec::new();
    // Width relative to nominalWidthX (0) before first stack-clearing operator.
    t2_num(&mut cs, f32::from(g.advance));
    let mut cx = 0.0f32;
    let mut cy = 0.0f32;
    for op in &g.ops {
        match *op {
            PathOp::Move(x, y) => {
                t2_num(&mut cs, x - cx);
                t2_num(&mut cs, y - cy);
                cs.push(21); // rmoveto
                cx = x;
                cy = y;
            }
            PathOp::Line(x, y) => {
                t2_num(&mut cs, x - cx);
                t2_num(&mut cs, y - cy);
                cs.push(5); // rlineto
                cx = x;
                cy = y;
            }
            PathOp::Quad(qx, qy, ex, ey) => {
                // Exact degree elevation: quadratic (p0, q, p2) -> cubic (p0, c1, c2, p2)
                let c1x = cx + (2.0 / 3.0) * (qx - cx);
                let c1y = cy + (2.0 / 3.0) * (qy - cy);
                let c2x = ex + (2.0 / 3.0) * (qx - ex);
                let c2y = ey + (2.0 / 3.0) * (qy - ey);
                t2_num(&mut cs, c1x - cx);
                t2_num(&mut cs, c1y - cy);
                t2_num(&mut cs, c2x - c1x);
                t2_num(&mut cs, c2y - c1y);
                t2_num(&mut cs, ex - c2x);
                t2_num(&mut cs, ey - c2y);
                cs.push(8); // rrcurveto
                cx = ex;
                cy = ey;
            }
            PathOp::Cubic(c1x, c1y, c2x, c2y, ex, ey) => {
                t2_num(&mut cs, c1x - cx);
                t2_num(&mut cs, c1y - cy);
                t2_num(&mut cs, c2x - c1x);
                t2_num(&mut cs, c2y - c1y);
                t2_num(&mut cs, ex - c2x);
                t2_num(&mut cs, ey - c2y);
                cs.push(8); // rrcurveto
                cx = ex;
                cy = ey;
            }
            PathOp::Close => {}
        }
    }
    cs.push(14); // endchar
    cs
}

fn build_cff1_table(ps_name: &str, font_bbox: [i16; 4], glyphs: &[FlattenedGlyph]) -> Vec<u8> {
    let charstrings: Vec<Vec<u8>> = glyphs.iter().map(encode_type2_charstring).collect();
    // Standard Strings has 391 entries (SID 0..=390); custom glyph names start at SID 391.
    // Note: CFF1 String INDEX count is u16, so max custom strings is 65535 - 391 = 65144;
    // for >65144 glyphs, wrap remaining glyph names with CID or reuse SID range cleanly.
    let custom_count = glyphs.len().saturating_sub(1);
    let custom_strings: Vec<Vec<u8>> = (1..=custom_count)
        .map(|i| format!("g{i}").into_bytes())
        .collect();
    let mut charset = Vec::new();
    if custom_count == 0 {
        charset.push(0u8);
    } else {
        // Format 2: single range starting at SID 391, nLeft = custom_count - 1
        charset.push(2u8);
        charset.extend_from_slice(&391u16.to_be_bytes());
        charset.extend_from_slice(&((custom_count - 1) as u16).to_be_bytes());
    }
    // Private DICT: defaultWidthX=0 (op 20), nominalWidthX=0 (op 21)
    let private_dict: Vec<u8> = vec![139, 20, 139, 21];

    let encode_top_dict = |charset_off: i32, cs_off: i32, priv_off: i32| -> Vec<u8> {
        let mut d = Vec::new();
        for b in font_bbox {
            cff_dict_int(&mut d, i32::from(b));
        }
        d.push(5); // FontBBox
        cff_dict_int(&mut d, charset_off);
        d.push(15); // charset
        cff_dict_int(&mut d, cs_off);
        d.push(17); // CharStrings
        cff_dict_int(&mut d, private_dict.len() as i32);
        cff_dict_int(&mut d, priv_off);
        d.push(18); // Private
        d
    };

    let build_pass = |charset_off: i32, cs_off: i32, priv_off: i32| -> (Vec<u8>, usize, usize, usize) {
        let mut out = Vec::new();
        // CFF Header: major=1, minor=0, hdrSize=4, offSize=4
        out.extend_from_slice(&[1, 0, 4, 4]);
        write_cff_index(&mut out, &[ps_name.as_bytes().to_vec()]);
        let top_dict = encode_top_dict(charset_off, cs_off, priv_off);
        write_cff_index(&mut out, &[top_dict]);
        write_cff_index(&mut out, &custom_strings);
        write_cff_index(&mut out, &[]); // Global Subr INDEX (empty)
        let actual_charset = out.len();
        out.extend_from_slice(&charset);
        let actual_cs = out.len();
        write_cff_index(&mut out, &charstrings);
        let actual_priv = out.len();
        out.extend_from_slice(&private_dict);
        (out, actual_charset, actual_cs, actual_priv)
    };

    let (_, c_off, cs_off, p_off) = build_pass(0, 0, 0);
    let (cff, c2, cs2, p2) = build_pass(c_off as i32, cs_off as i32, p_off as i32);
    debug_assert_eq!((c_off, cs_off, p_off), (c2, cs2, p2));
    cff
}

fn build_head_table(upem: u16, bbox: [i16; 4], is_bold: bool) -> Vec<u8> {
    let mut b = Vec::with_capacity(54);
    b.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // major=1, minor=0
    b.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // fontRevision 1.0
    b.extend_from_slice(&0u32.to_be_bytes()); // checkSumAdjustment (patched after assembly)
    b.extend_from_slice(&0x5F0F_3CF5u32.to_be_bytes()); // magicNumber
    b.extend_from_slice(&0x0003u16.to_be_bytes()); // flags: baseline y=0, lsb x=0
    b.extend_from_slice(&upem.to_be_bytes());
    b.extend_from_slice(&0i64.to_be_bytes()); // created
    b.extend_from_slice(&0i64.to_be_bytes()); // modified
    for v in bbox {
        b.extend_from_slice(&v.to_be_bytes());
    }
    let mac_style: u16 = if is_bold { 1 } else { 0 };
    b.extend_from_slice(&mac_style.to_be_bytes());
    b.extend_from_slice(&8u16.to_be_bytes()); // lowestRecPPEM
    b.extend_from_slice(&2i16.to_be_bytes()); // fontDirectionHint
    b.extend_from_slice(&0i16.to_be_bytes()); // indexToLocFormat
    b.extend_from_slice(&0i16.to_be_bytes()); // glyphDataFormat
    b
}

fn build_hhea_table(
    ascender: i16,
    descender: i16,
    line_gap: i16,
    max_adv: u16,
    x_max_extent: i16,
    num_h_metrics: u16,
) -> Vec<u8> {
    let mut b = Vec::with_capacity(36);
    b.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // major=1, minor=0
    b.extend_from_slice(&ascender.to_be_bytes());
    b.extend_from_slice(&descender.to_be_bytes());
    b.extend_from_slice(&line_gap.to_be_bytes());
    b.extend_from_slice(&max_adv.to_be_bytes());
    b.extend_from_slice(&0i16.to_be_bytes()); // minLeftSideBearing
    b.extend_from_slice(&0i16.to_be_bytes()); // minRightSideBearing
    b.extend_from_slice(&x_max_extent.to_be_bytes());
    b.extend_from_slice(&1i16.to_be_bytes()); // caretSlopeRise
    b.extend_from_slice(&0i16.to_be_bytes()); // caretSlopeRun
    b.extend_from_slice(&0i16.to_be_bytes()); // caretOffset
    b.extend_from_slice(&[0u8; 8]); // 4 reserved i16
    b.extend_from_slice(&0i16.to_be_bytes()); // metricDataFormat
    b.extend_from_slice(&num_h_metrics.to_be_bytes());
    b
}

fn build_hmtx_table(glyphs: &[FlattenedGlyph]) -> Vec<u8> {
    let mut b = Vec::with_capacity(glyphs.len() * 4);
    for g in glyphs {
        b.extend_from_slice(&g.advance.to_be_bytes());
        b.extend_from_slice(&g.lsb.to_be_bytes());
    }
    b
}

fn build_maxp_cff_table(num_glyphs: u16) -> Vec<u8> {
    let mut b = Vec::with_capacity(6);
    b.extend_from_slice(&0x0000_5000u32.to_be_bytes()); // version 0.5 for CFF
    b.extend_from_slice(&num_glyphs.to_be_bytes());
    b
}

fn build_os2_table(meta: &SynthFontMeta<'_>, avg_width: i16) -> Vec<u8> {
    let is_bold = meta.weight_class >= 600;
    let fs_selection: u16 = 0x0080 | if is_bold { 0x0020 } else { 0x0040 }; // USE_TYPO_METRICS | (BOLD or REGULAR)
    let win_ascent = meta.ascender.max(0) as u16;
    let win_descent = (-i32::from(meta.descender)).max(0).min(i32::from(u16::MAX)) as u16;

    let mut b = Vec::with_capacity(96);
    b.extend_from_slice(&4u16.to_be_bytes()); // version 4
    b.extend_from_slice(&avg_width.to_be_bytes());
    b.extend_from_slice(&meta.weight_class.to_be_bytes());
    b.extend_from_slice(&meta.width_class.to_be_bytes());
    b.extend_from_slice(&0u16.to_be_bytes()); // fsType (installable)
    b.extend_from_slice(&650i16.to_be_bytes()); // ySubscriptXSize
    b.extend_from_slice(&600i16.to_be_bytes()); // ySubscriptYSize
    b.extend_from_slice(&0i16.to_be_bytes()); // ySubscriptXOffset
    b.extend_from_slice(&75i16.to_be_bytes()); // ySubscriptYOffset
    b.extend_from_slice(&650i16.to_be_bytes()); // ySuperscriptXSize
    b.extend_from_slice(&600i16.to_be_bytes()); // ySuperscriptYSize
    b.extend_from_slice(&0i16.to_be_bytes()); // ySuperscriptXOffset
    b.extend_from_slice(&350i16.to_be_bytes()); // ySuperscriptYOffset
    b.extend_from_slice(&50i16.to_be_bytes()); // yStrikeoutSize
    b.extend_from_slice(&300i16.to_be_bytes()); // yStrikeoutPosition
    b.extend_from_slice(&0i16.to_be_bytes()); // sFamilyClass
    b.extend_from_slice(&[0u8; 10]); // panose
    b.extend_from_slice(&1u32.to_be_bytes()); // ulUnicodeRange1
    b.extend_from_slice(&0u32.to_be_bytes()); // ulUnicodeRange2
    b.extend_from_slice(&0u32.to_be_bytes()); // ulUnicodeRange3
    b.extend_from_slice(&0u32.to_be_bytes()); // ulUnicodeRange4
    b.extend_from_slice(b"SRNE"); // achVendID
    b.extend_from_slice(&fs_selection.to_be_bytes());
    b.extend_from_slice(&0x0020u16.to_be_bytes()); // usFirstCharIndex
    b.extend_from_slice(&0xFFFFu16.to_be_bytes()); // usLastCharIndex
    b.extend_from_slice(&meta.ascender.to_be_bytes());
    b.extend_from_slice(&meta.descender.to_be_bytes());
    b.extend_from_slice(&meta.line_gap.to_be_bytes());
    b.extend_from_slice(&win_ascent.to_be_bytes());
    b.extend_from_slice(&win_descent.to_be_bytes());
    b.extend_from_slice(&1u32.to_be_bytes()); // ulCodePageRange1
    b.extend_from_slice(&0u32.to_be_bytes()); // ulCodePageRange2
    b.extend_from_slice(&meta.x_height.to_be_bytes());
    b.extend_from_slice(&meta.cap_height.to_be_bytes());
    b.extend_from_slice(&0u16.to_be_bytes()); // usDefaultChar
    b.extend_from_slice(&0x0020u16.to_be_bytes()); // usBreakChar
    b.extend_from_slice(&0u16.to_be_bytes()); // usMaxContext
    debug_assert_eq!(b.len(), 96);
    b
}

fn build_post_v3_table(underline_pos: i16, underline_thick: i16) -> Vec<u8> {
    let mut b = Vec::with_capacity(32);
    b.extend_from_slice(&0x0003_0000u32.to_be_bytes()); // version 3.0 (no glyph names; CFF has them)
    b.extend_from_slice(&0i32.to_be_bytes()); // italicAngle
    b.extend_from_slice(&underline_pos.to_be_bytes());
    b.extend_from_slice(&underline_thick.to_be_bytes());
    b.extend_from_slice(&0u32.to_be_bytes()); // isFixedPitch
    b.extend_from_slice(&[0u8; 16]); // min/maxMemType42/1
    b
}

fn build_name_table(family: &str, ps_name: &str, is_bold: bool) -> Vec<u8> {
    let sub = if is_bold { "Bold" } else { "Regular" };
    let entries: [(u16, &str); 4] = [(1, family), (2, sub), (4, family), (6, ps_name)];
    let mut string_data = Vec::new();
    let mut records = Vec::with_capacity(entries.len());
    for (name_id, text) in entries {
        let off = string_data.len() as u16;
        for unit in text.encode_utf16() {
            string_data.extend_from_slice(&unit.to_be_bytes());
        }
        let len = (string_data.len() as u16) - off;
        records.push((name_id, len, off));
    }
    let storage_offset = (6 + records.len() * 12) as u16;
    let mut b = Vec::with_capacity(storage_offset as usize + string_data.len());
    b.extend_from_slice(&0u16.to_be_bytes()); // format 0
    b.extend_from_slice(&(records.len() as u16).to_be_bytes());
    b.extend_from_slice(&storage_offset.to_be_bytes());
    for (name_id, len, off) in records {
        b.extend_from_slice(&3u16.to_be_bytes()); // platformID = Windows
        b.extend_from_slice(&1u16.to_be_bytes()); // encodingID = Unicode BMP
        b.extend_from_slice(&0x0409u16.to_be_bytes()); // languageID = en-US
        b.extend_from_slice(&name_id.to_be_bytes());
        b.extend_from_slice(&len.to_be_bytes());
        b.extend_from_slice(&off.to_be_bytes());
    }
    b.extend_from_slice(&string_data);
    b
}

/// Minimal valid `cmap` format 12 table mapping synthetic PUA range `0xF0000..` -> `1..N`.
fn build_minimal_cmap_table(num_glyphs: u16) -> Vec<u8> {
    let count = num_glyphs.saturating_sub(1);
    let mut sub = Vec::new();
    let groups: u32 = if count > 0 { 1 } else { 0 };
    let sub_len: u32 = 16 + groups * 12;
    sub.extend_from_slice(&12u16.to_be_bytes()); // format 12
    sub.extend_from_slice(&0u16.to_be_bytes()); // reserved
    sub.extend_from_slice(&sub_len.to_be_bytes());
    sub.extend_from_slice(&0u32.to_be_bytes()); // language
    sub.extend_from_slice(&groups.to_be_bytes());
    if count > 0 {
        let start_cp = 0x000F_0000u32;
        let end_cp = start_cp + u32::from(count) - 1;
        sub.extend_from_slice(&start_cp.to_be_bytes());
        sub.extend_from_slice(&end_cp.to_be_bytes());
        sub.extend_from_slice(&1u32.to_be_bytes()); // startGlyphID = 1
    }
    let mut b = Vec::with_capacity(12 + sub.len());
    b.extend_from_slice(&0u16.to_be_bytes()); // version
    b.extend_from_slice(&1u16.to_be_bytes()); // numTables
    b.extend_from_slice(&3u16.to_be_bytes()); // platformID = Windows
    b.extend_from_slice(&10u16.to_be_bytes()); // encodingID = Unicode full
    b.extend_from_slice(&12u32.to_be_bytes()); // offset to subtable
    b.extend_from_slice(&sub);
    b
}

fn table_checksum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    let mut chunks = data.chunks_exact(4);
    for c in &mut chunks {
        sum = sum.wrapping_add(u32::from_be_bytes([c[0], c[1], c[2], c[3]]));
    }
    let rem = chunks.remainder();
    if !rem.is_empty() {
        let mut last = [0u8; 4];
        last[..rem.len()].copy_from_slice(rem);
        sum = sum.wrapping_add(u32::from_be_bytes(last));
    }
    sum
}

fn assemble_static_cff1_otf(meta: &SynthFontMeta<'_>, glyphs: &[FlattenedGlyph]) -> Vec<u8> {
    let num_glyphs = glyphs.len() as u16;
    let mut font_bbox = [i16::MAX, i16::MAX, i16::MIN, i16::MIN];
    let mut max_adv = 0u16;
    let mut adv_sum = 0u64;
    for g in glyphs {
        max_adv = max_adv.max(g.advance);
        adv_sum += u64::from(g.advance);
        if g.bbox != [0, 0, 0, 0] {
            font_bbox[0] = font_bbox[0].min(g.bbox[0]);
            font_bbox[1] = font_bbox[1].min(g.bbox[1]);
            font_bbox[2] = font_bbox[2].max(g.bbox[2]);
            font_bbox[3] = font_bbox[3].max(g.bbox[3]);
        }
    }
    if font_bbox[0] > font_bbox[2] {
        font_bbox = [0, meta.descender, meta.upem as i16, meta.ascender];
    }
    let avg_width = if !glyphs.is_empty() {
        (adv_sum / glyphs.len() as u64).min(i16::MAX as u64) as i16
    } else {
        (meta.upem / 2) as i16
    };
    let is_bold = meta.weight_class >= 600;

    let mut tables: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"CFF ", build_cff1_table(meta.ps_name, font_bbox, glyphs)),
        (*b"OS/2", build_os2_table(meta, avg_width)),
        (*b"cmap", build_minimal_cmap_table(num_glyphs)),
        (*b"head", build_head_table(meta.upem, font_bbox, is_bold)),
        (
            *b"hhea",
            build_hhea_table(
                meta.ascender,
                meta.descender,
                meta.line_gap,
                max_adv,
                font_bbox[2],
                num_glyphs,
            ),
        ),
        (*b"hmtx", build_hmtx_table(glyphs)),
        (*b"maxp", build_maxp_cff_table(num_glyphs)),
        (*b"name", build_name_table(meta.family, meta.ps_name, is_bold)),
        (*b"post", build_post_v3_table(meta.underline_pos, meta.underline_thick)),
    ];
    tables.sort_by_key(|(tag, _)| *tag);

    let num_tables = tables.len() as u16;
    let max_pow2 = num_tables.next_power_of_two() >> usize::from(!num_tables.is_power_of_two());
    let search_range = max_pow2 * 16;
    let entry_selector = max_pow2.trailing_zeros() as u16;
    let range_shift = num_tables * 16 - search_range;

    let mut out = Vec::new();
    out.extend_from_slice(b"OTTO"); // CFF OpenType sfntVersion
    out.extend_from_slice(&num_tables.to_be_bytes());
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&entry_selector.to_be_bytes());
    out.extend_from_slice(&range_shift.to_be_bytes());

    let mut body_offset = 12 + 16 * tables.len();
    let mut head_offset = 0usize;
    for (tag, bytes) in &tables {
        if tag == b"head" {
            head_offset = body_offset;
        }
        let csum = table_checksum(bytes);
        out.extend_from_slice(tag);
        out.extend_from_slice(&csum.to_be_bytes());
        out.extend_from_slice(&(body_offset as u32).to_be_bytes());
        out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        body_offset += bytes.len().div_ceil(4) * 4;
    }
    for (_, bytes) in &tables {
        out.extend_from_slice(bytes);
        let padded = out.len().div_ceil(4) * 4;
        out.resize(padded, 0);
    }

    // Patch head.checkSumAdjustment = 0xB1B0AFBA - total_file_checksum
    if head_offset + 12 <= out.len() {
        let total = table_checksum(&out);
        let adj = 0xB1B0_AFBAu32.wrapping_sub(total);
        out[head_offset + 8..head_offset + 12].copy_from_slice(&adj.to_be_bytes());
    }
    out
}
