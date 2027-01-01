// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! What a formula's typesetting takes from the maths font: the constants of its OpenType MATH table (ECMA-376 leaves the
//! numbers to the font; the OpenType specification says what each one means), and the shapes of its glyphs (their ink,
//! their advance, the italic correction, the variants a sign grows through).
//!
//! The font is the one that draws the formula: Cambria Math when it is there (the test fonts of `IBIS_EXTRA_FONT_DIRS`, or
//! Windows), else STIX Two Math, which macOS has. Web registers its own STIX Two Math face on demand. Until a font can be
//! read, the default metrics below use STIX Two Math's constants.

use std::sync::{Mutex, OnceLock};

use skrifa::raw::TableProvider as _;
use skrifa::raw::tables::math::{GlyphPartRecord, PartFlags};
use skrifa::{Font, GlyphId};

/// The font's constants, in em (of its size), and the face they were read from.
pub(crate) struct MathMetrics {
    face: Option<Font>,
    pub script: f32,
    pub axis: f32,
    pub rule: f32,
    pub(crate) num_up: f32,
    pub(crate) den_down: f32,
    pub(crate) frac_gap: f32,
    pub(crate) sup_up: f32,
    pub(crate) sup_up_cramped: f32,
    pub(crate) sub_down: f32,
    pub(crate) sub_top_max: f32,
    pub(crate) sup_bottom_min: f32,
    pub(crate) sup_drop: f32,
    pub(crate) sub_drop: f32,
    pub(crate) sub_sup_gap: f32,
    pub(crate) script_space: f32,
    pub(crate) rad_gap: f32,
    pub(crate) rad_rule: f32,
    pub(crate) upper_rise: f32,
    pub(crate) lower_drop: f32,
    pub(crate) upper_gap: f32,
    pub(crate) lower_gap: f32,
    pub leading: f32,
    pub ascent: f32,
    pub descent: f32,
    pub(crate) display_operator_min: f32,
    pub(crate) accent_base_height: f32,
    pub(crate) delimited_min: f32,
    /// The gap from the ink top of the base to an overbar, the bar's thickness and the space above it (`OverbarVerticalGap`,
    /// `OverbarRuleThickness`, `OverbarExtraAscender`); the same under the base for an underbar (#398: Word's `m:bar`).
    pub(crate) overbar_gap: f32,
    pub(crate) overbar_rule: f32,
    pub(crate) overbar_extra: f32,
    pub(crate) underbar_gap: f32,
    pub(crate) underbar_rule: f32,
    pub(crate) underbar_extra: f32,
    /// The family name of the face the numbers are read from (`name` 1), which draws its glyphs by number (an accent's variants).
    family: Option<String>,
}

/// An accent grown to cover its base (#398): the glyphs of the font's horizontal variant, or of its assembly, with where each
/// one's origin is (em from the first one's), their ink and where the accent is attached (em, from the first glyph's origin).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AccentGlyphs {
    pub parts: Vec<(u16, f32)>,
    pub x0: f32,
    pub x1: f32,
    pub below: f32,
    pub above: f32,
    pub attach: f32,
}

/// The numbers of STIX Two Math (OFL-1.1, https://github.com/stipub/stixfonts): its OpenType MATH table, in em. For when no
/// maths font can be read.
const DEFAULT: MathMetrics = MathMetrics {
    face: None,
    script: 0.70,
    axis: 0.258,
    rule: 0.068,
    num_up: 0.64,
    den_down: 0.64,
    frac_gap: 0.15,
    sup_up: 0.36,
    sup_up_cramped: 0.252,
    sub_down: 0.21,
    sub_top_max: 0.368,
    sup_bottom_min: 0.12,
    sup_drop: 0.23,
    sub_drop: 0.16,
    sub_sup_gap: 0.15,
    script_space: 0.04,
    rad_gap: 0.085,
    rad_rule: 0.068,
    upper_rise: 0.30,
    lower_drop: 0.67,
    upper_gap: 0.135,
    lower_gap: 0.135,
    leading: 0.15,
    ascent: 0.762,
    descent: 0.238,
    display_operator_min: 1.8,
    accent_base_height: 0.48,
    delimited_min: 1.325,
    // What the OpenType specification suggests for these from the default rule thickness (3 of it for the gap, 1 for the
    // bar and the space beyond it).
    overbar_gap: 3.0 * 0.068,
    overbar_rule: 0.068,
    overbar_extra: 0.068,
    underbar_gap: 3.0 * 0.068,
    underbar_rule: 0.068,
    underbar_extra: 0.068,
    family: None,
};

/// How a large operator (∑, ∫, ∬, ∭, ∮, ∯, ⨁, ...) is drawn in display style from the font's OpenType MATH
/// `VertGlyphConstruction`: its display variant glyph id, advance width, italic correction, and ink extents above/below
/// the baseline (all in em of the formula's font size).
#[derive(Clone, Copy, Debug)]
pub(crate) struct BigOperator {
    pub variant_glyph: u16,
    pub variant_advance: f32,
    pub variant_italic_correction: f32,
    pub variant_below: f32,
    pub variant_above: f32,
}

/// Font files offered by the test fonts (`IBIS_EXTRA_FONT_DIRS`), before the metrics are first asked for.
static OFFERED: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());
static METRICS: OnceLock<MathMetrics> = OnceLock::new();

#[cfg(target_family = "wasm")]
pub(crate) const WEB_FAMILY: &str = "STIX Two Math";
#[cfg(target_family = "wasm")]
static WEB_METRICS: OnceLock<MathMetrics> = OnceLock::new();

#[cfg(target_family = "wasm")]
pub(crate) fn web_font_loaded() -> bool {
    WEB_METRICS.get().is_some()
}

/// Register the bundled face before selecting its metrics for Web layout.
#[cfg(target_family = "wasm")]
pub(crate) fn register_web_font(cx: &gpui_kit::App, bytes: Vec<u8>) -> bool {
    let has_math = skrifa::raw::FontRef::from_index(&bytes, 0)
        .ok()
        .and_then(|f| f.math().ok())
        .and_then(|m| m.math_constants().ok())
        .is_some();
    if web_font_loaded() || !has_math || !crate::shape_view::add_fonts_now(cx, vec![bytes.clone()]) {
        return false;
    }
    WEB_METRICS.get_or_init(|| {
        let font = Font::new(bytes, 0).expect("validated math face");
        MathMetrics::read(font).expect("validated MATH constants")
    });
    true
}

#[cfg(not(target_family = "wasm"))]
fn collection_len(data: &[u8]) -> u32 {
    match skrifa::raw::FileRef::new(data) {
        Ok(skrifa::raw::FileRef::Collection(col)) => col.len(),
        _ => 1,
    }
}

/// A font file given to the text system: kept when it is a maths font, to take the numbers from (ahead of the system's).
#[cfg(not(target_family = "wasm"))]
pub(crate) fn offer_font(data: &[u8]) {
    if METRICS.get().is_none() && has_math_table(data) {
        OFFERED.lock().unwrap_or_else(|e| e.into_inner()).push(data.to_vec());
    }
}

#[cfg(not(target_family = "wasm"))]
fn has_math_table(data: &[u8]) -> bool {
    (0..collection_len(data)).any(|i| skrifa::raw::FontRef::from_index(data, i).is_ok_and(|f| f.math().is_ok()))
}

/// The maths font's numbers (read once).
pub fn metrics() -> &'static MathMetrics {
    #[cfg(target_family = "wasm")]
    if let Some(metrics) = WEB_METRICS.get() {
        return metrics;
    }
    METRICS.get_or_init(|| {
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut candidates: Vec<Vec<u8>> = std::mem::take(&mut *OFFERED.lock().unwrap_or_else(|e| e.into_inner()));
        #[cfg(target_os = "macos")]
        candidates.extend(std::fs::read("/System/Library/Fonts/Supplemental/STIXTwoMath.otf").ok());
        #[cfg(windows)]
        candidates.extend(std::fs::read("C:\\Windows\\Fonts\\cambria.ttc").ok());
        // Linux: the maths fonts its distributions package (fonts-stix,
        // fonts-dejavu-extra, fonts-lmodern), where they put them.
        #[cfg(target_os = "linux")]
        for path in [
            "/usr/share/fonts/opentype/stix/STIXTwoMath-Regular.otf",
            "/usr/share/fonts/truetype/dejavu/DejaVuMathTeXGyre.ttf",
            "/usr/share/texmf/fonts/opentype/public/lm-math/latinmodern-math.otf",
        ] {
            candidates.extend(std::fs::read(path).ok());
        }
        for data in candidates {
            let count = {
                #[cfg(not(target_family = "wasm"))]
                {
                    collection_len(&data)
                }
                #[cfg(target_family = "wasm")]
                {
                    1u32
                }
            };
            let shared: std::sync::Arc<Vec<u8>> = std::sync::Arc::new(data);
            for index in 0..count {
                if let Some(font) = Font::new(skrifa::font::Blob::Shared(shared.clone()), index)
                    && let Some(read) = MathMetrics::read(font)
                {
                    return read;
                }
            }
        }
        DEFAULT
    })
}

fn glyph_bbox(face: &Font, g: GlyphId) -> Option<(f32, f32, f32, f32)> {
    let ext = face.glyph_metrics().extents(g)?;
    Some((ext.x_bearing, ext.x_bearing + ext.width, ext.y_bearing - ext.height, ext.y_bearing))
}

fn italics_correction_value(face: &Font, g: GlyphId) -> Option<i16> {
    let math = face.tables().math().ok()?;
    let info = math.math_glyph_info().ok()?;
    let ic = info.math_italics_correction_info()?.ok()?;
    let idx = ic.coverage().ok()?.get(g)?;
    ic.italics_correction().get(idx as usize).map(|r| r.value().to_i16())
}

fn top_accent_value(face: &Font, g: GlyphId) -> Option<i16> {
    let math = face.tables().math().ok()?;
    let info = math.math_glyph_info().ok()?;
    let ta = info.math_top_accent_attachment()?.ok()?;
    let idx = ta.top_accent_coverage().ok()?.get(g)?;
    ta.top_accent_attachment().get(idx as usize).map(|r| r.value().to_i16())
}

impl MathMetrics {
    fn read(face: Font) -> Option<Self> {
        let (
            script,
            axis,
            rule,
            num_up,
            den_down,
            frac_gap,
            sup_up,
            sup_up_cramped,
            sub_down,
            sub_top_max,
            sup_bottom_min,
            sup_drop,
            sub_drop,
            sub_sup_gap,
            script_space,
            rad_gap,
            rad_rule,
            upper_rise,
            lower_drop,
            upper_gap,
            lower_gap,
            leading,
            ascent,
            descent,
            display_operator_min,
            accent_base_height,
            delimited_min,
            overbar_gap,
            overbar_rule,
            overbar_extra,
            underbar_gap,
            underbar_rule,
            underbar_extra,
            family,
        ) = {
            let math = face.tables().math().ok()?;
            let c = math.math_constants().ok()?;
            let upem = f32::from(face.units_per_em());
            let em = |v: i16| f32::from(v) / upem;
            let hhea = face.metrics().hhea_line.unwrap_or_default();
            let family = face
                .names()
                .get(skrifa::raw::types::NameId::FAMILY_NAME)
                .and_then(|n| n.english_or_first())
                .map(|loc| loc.name().chars().collect::<String>());
            (
                f32::from(c.script_percent_scale_down()) / 100.0,
                em(c.axis_height().value().to_i16()),
                em(c.fraction_rule_thickness().value().to_i16()),
                em(c.fraction_numerator_display_style_shift_up().value().to_i16()),
                em(c.fraction_denominator_display_style_shift_down().value().to_i16()),
                em(c.fraction_num_display_style_gap_min().value().to_i16()),
                em(c.superscript_shift_up().value().to_i16()),
                em(c.superscript_shift_up_cramped().value().to_i16()),
                em(c.subscript_shift_down().value().to_i16()),
                em(c.subscript_top_max().value().to_i16()),
                em(c.superscript_bottom_min().value().to_i16()),
                em(c.superscript_baseline_drop_max().value().to_i16()),
                em(c.subscript_baseline_drop_min().value().to_i16()),
                em(c.sub_superscript_gap_min().value().to_i16()),
                em(c.space_after_script().value().to_i16()),
                em(c.radical_vertical_gap().value().to_i16()),
                em(c.radical_rule_thickness().value().to_i16()),
                em(c.upper_limit_baseline_rise_min().value().to_i16()),
                em(c.lower_limit_baseline_drop_min().value().to_i16()),
                em(c.upper_limit_gap_min().value().to_i16()),
                em(c.lower_limit_gap_min().value().to_i16()),
                em(c.math_leading().value().to_i16()),
                hhea.ascender.to_f32() / upem,
                -hhea.descender.to_f32() / upem,
                f32::from(c.display_operator_min_height().to_u16()) / upem,
                em(c.accent_base_height().value().to_i16()),
                f32::from(c.delimited_sub_formula_min_height().to_u16()) / upem,
                em(c.overbar_vertical_gap().value().to_i16()),
                em(c.overbar_rule_thickness().value().to_i16()),
                em(c.overbar_extra_ascender().value().to_i16()),
                em(c.underbar_vertical_gap().value().to_i16()),
                em(c.underbar_rule_thickness().value().to_i16()),
                em(c.underbar_extra_descender().value().to_i16()),
                family,
            )
        };
        Some(Self {
            script,
            axis,
            rule,
            num_up,
            den_down,
            frac_gap,
            sup_up,
            sup_up_cramped,
            sub_down,
            sub_top_max,
            sup_bottom_min,
            sup_drop,
            sub_drop,
            sub_sup_gap,
            script_space,
            rad_gap,
            rad_rule,
            upper_rise,
            lower_drop,
            upper_gap,
            lower_gap,
            leading,
            ascent,
            descent,
            display_operator_min,
            accent_base_height,
            delimited_min,
            overbar_gap,
            overbar_rule,
            overbar_extra,
            underbar_gap,
            underbar_rule,
            underbar_extra,
            family,
            face: Some(face),
        })
    }

    fn glyph(&self, c: char) -> Option<(&Font, GlyphId)> {
        let face = self.face.as_ref()?;
        Some((face, face.charmap().map_unicode(c)?))
    }

    /// How far the ink of `c` reaches below and above the baseline (em), when the font has the glyph.
    pub fn ink(&self, c: char) -> Option<(f32, f32)> {
        let (face, g) = self.glyph(c)?;
        let (_, _, y_min, y_max) = glyph_bbox(face, g)?;
        let upm = f32::from(face.units_per_em());
        Some((-y_min / upm, y_max / upm))
    }

    /// How far the ink of `c` reaches left and right of its origin (em), when the font has the glyph.
    pub(crate) fn ink_x(&self, c: char) -> Option<(f32, f32)> {
        let (face, g) = self.glyph(c)?;
        let (x_min, x_max, _, _) = glyph_bbox(face, g)?;
        let upm = f32::from(face.units_per_em());
        Some((x_min / upm, x_max / upm))
    }

    /// The advance of `c` (em), when the font has the glyph.
    pub fn advance(&self, c: char) -> Option<f32> {
        let (face, g) = self.glyph(c)?;
        Some(face.glyph_metrics().h_advance(g) / f32::from(face.units_per_em()))
    }

    /// How far the slant of `c` leans over what follows it (em; the MATH table's italic correction).
    pub(crate) fn italic_correction(&self, c: char) -> f32 {
        let Some((face, g)) = self.glyph(c) else { return 0.0 };
        let upm = f32::from(face.units_per_em());
        italics_correction_value(face, g).map_or(0.0, |v| f32::from(v) / upm)
    }

    /// Where an accent is attached over the glyph `c` (em from its origin): the MATH table's `TopAccentAttachment` of it, else the middle of its ink (#398: a slanted letter's accent
    /// stands over its top, to the right of the middle of its advance). `None`: the font has no such glyph.
    pub(crate) fn top_accent_x(&self, c: char) -> Option<f32> {
        let (face, g) = self.glyph(c)?;
        let upm = f32::from(face.units_per_em());
        let table = top_accent_value(face, g).map(|v| f32::from(v) / upm);
        table.or_else(|| {
            let (x_min, x_max, _, _) = glyph_bbox(face, g)?;
            Some((x_min + x_max) / 2.0 / upm)
        })
    }

    /// By how much the glyph of the bracket `c` is scaled to be the font's variant that is the first at least `height` (em of
    /// the size) high: the variant's ink height over the glyph's.
    pub(crate) fn delimiter_scale(&self, c: char, height: f32) -> Option<f32> {
        let (face, g) = self.glyph(c)?;
        let upm = f32::from(face.units_per_em());
        let (_, _, base_ymin, base_ymax) = glyph_bbox(face, g)?;
        let base_h = (base_ymax - base_ymin) / upm;
        let math = face.tables().math().ok()?;
        let variants = math.math_variants().ok()?;
        let idx = variants.vert_glyph_coverage()?.ok()?.get(g)?;
        let construction = variants.vert_glyph_constructions().get(idx as usize).ok()?;
        let records = construction.math_glyph_variant_records();
        let variant = records
            .iter()
            .find(|v| f32::from(v.advance_measurement().to_u16()) >= height * upm)
            .or_else(|| records.last())?;
        let (_, _, y_min, y_max) = glyph_bbox(face, GlyphId::from(variant.variant_glyph()))?;
        Some((y_max - y_min) / upm / base_h)
    }

    /// How the large operator `c` is drawn in display style from the font's OpenType MATH `VertGlyphConstruction`
    /// (the first variant at least 1.5 times `display_operator_min` high), with its advance, italic correction, and ink bounds.
    pub(crate) fn big_operator(&self, c: char) -> Option<BigOperator> {
        let (face, g) = self.glyph(c)?;
        let upm = f32::from(face.units_per_em());
        let math = face.tables().math().ok()?;
        let variants = math.math_variants().ok()?;
        let idx = variants.vert_glyph_coverage()?.ok()?.get(g)?;
        let construction = variants.vert_glyph_constructions().get(idx as usize).ok()?;
        // PowerPoint takes the variant at least 1.5 times the font's display-operator height (measured on its formulas).
        let min = self.display_operator_min * upm * 1.5;
        let records = construction.math_glyph_variant_records();
        let variant = records
            .iter()
            .find(|v| f32::from(v.advance_measurement().to_u16()) >= min)
            .or_else(|| records.last())?;
        let vg = GlyphId::from(variant.variant_glyph());
        let (_, x_max, y_min, y_max) = glyph_bbox(face, vg)?;
        let adv_units = face.glyph_metrics().h_advance(vg);
        let variant_advance = if adv_units > 0.0 { adv_units / upm } else { x_max / upm };
        let variant_italic_correction = italics_correction_value(face, vg).map_or(0.0, |v| f32::from(v) / upm);
        Some(BigOperator {
            variant_glyph: variant.variant_glyph().to_u16(),
            variant_advance,
            variant_italic_correction,
            variant_below: -y_min / upm,
            variant_above: y_max / upm,
        })
    }

    /// The ink of the glyph numbered `glyph` (em): left and right of its origin, below and above its baseline.
    #[cfg(test)]
    pub(crate) fn glyph_ink(&self, glyph: u16) -> Option<(f32, f32, f32, f32)> {
        let face = self.face.as_ref()?;
        let (x_min, x_max, y_min, y_max) = glyph_bbox(face, GlyphId::new(u32::from(glyph)))?;
        let upm = f32::from(face.units_per_em());
        Some((x_min / upm, x_max / upm, -y_min / upm, y_max / upm))
    }

    /// The family of the face, to draw its glyphs by number with; `None`: no face was read (the accents are drawn as characters).
    pub(crate) fn family(&self) -> Option<&str> {
        self.family.as_deref()
    }

    /// The number of glyphs of the face (a face drawn by another name is not this one when the numbers differ).
    pub(crate) fn glyph_count(&self) -> Option<u16> {
        self.face.as_ref().and_then(|f| u16::try_from(f.num_glyphs()).ok())
    }

    /// The accent `c` grown to cover `target` (em of the size; OpenType MATH, MathVariants and GlyphAssembly): the widest of the
    /// font's horizontal variants of `c` whose advance is not more than `target` (the glyph itself when none is); past the widest
    /// variant, the font's assembly made exactly `target` long (the extenders repeated the fewest times that reach it, the overlaps
    /// shared out evenly, none less than `MinConnectorOverlap`); an assembly that cannot be that short keeps the widest variant. `None`: the font has no glyph for `c`.
    pub(crate) fn horizontal_accent(&self, c: char, target: f32) -> Option<AccentGlyphs> {
        let (face, g) = self.glyph(c)?;
        let upm = f32::from(face.units_per_em());
        let target = target * upm;
        let math = face.tables().math().ok();
        let variants = math.as_ref().and_then(|m| m.math_variants().ok());
        let construction = variants.as_ref().and_then(|v| {
            let idx = v.horiz_glyph_coverage()?.ok()?.get(g)?;
            v.horiz_glyph_constructions().get(idx as usize).ok()
        });
        let mut chosen = g;
        let mut widest = 0.0f32;
        if let Some(construction) = &construction {
            for v in construction.math_glyph_variant_records() {
                let advance = f32::from(v.advance_measurement().to_u16());
                if advance <= target {
                    chosen = GlyphId::from(v.variant_glyph());
                }
                widest = widest.max(advance);
            }
        }
        let assembly = construction
            .as_ref()
            .and_then(|c| c.glyph_assembly()?.ok())
            .filter(|_| target > widest)
            .and_then(|a| {
                let min_overlap = f32::from(variants.as_ref()?.min_connector_overlap().to_u16());
                assemble(a.part_records(), min_overlap, target)
            });
        let parts: Vec<(GlyphId, f32)> = assembly.unwrap_or_else(|| vec![(chosen, 0.0)]);
        let (mut x0, mut x1, mut below, mut above) = (f32::MAX, f32::MIN, f32::MIN, f32::MIN);
        for (glyph, at) in &parts {
            if let Some((x_min, x_max, y_min, y_max)) = glyph_bbox(face, *glyph) {
                x0 = x0.min(at + x_min);
                x1 = x1.max(at + x_max);
                below = below.max(-y_min);
                above = above.max(y_max);
            }
        }
        if x0 > x1 {
            return None;
        }
        let attach = if parts.len() == 1 {
            top_accent_value(face, parts[0].0).map_or((x0 + x1) / 2.0, f32::from)
        } else {
            (x0 + x1) / 2.0
        };
        Some(AccentGlyphs {
            parts: parts.iter().map(|(g, at)| (g.to_u32() as u16, at / upm)).collect(),
            x0: x0 / upm,
            x1: x1 / upm,
            below: below / upm,
            above: above / upm,
            attach: attach / upm,
        })
    }
}

/// The glyphs of an assembly `parts` (font units) made `target` long, with where each one's origin is; `None` when even the
/// fewest repeats of its extenders, overlapped as much as they may be, make it longer than `target`, or when no number of them
/// reaches it.
fn assemble(parts: &[GlyphPartRecord], min_overlap: f32, target: f32) -> Option<Vec<(GlyphId, f32)>> {
    // A loop over the number of repeats (a font's assembly reaches any length in a few).
    for repeats in 0..64usize {
        // limit-ok: at most 64 repeats of the font's parts (the loop's bound)
        let row: Vec<&GlyphPartRecord> = parts
            .iter()
            .flat_map(|p| std::iter::repeat_n(p, if p.part_flags().contains(PartFlags::EXTENDER_FLAG) { repeats } else { 1 }))
            .collect();
        if row.is_empty() {
            continue;
        }
        let advance: f32 = row.iter().map(|p| f32::from(p.full_advance().to_u16())).sum();
        let joins: Vec<f32> = row
            .windows(2)
            .map(|w| f32::from(w[0].end_connector_length().to_u16().min(w[1].start_connector_length().to_u16())))
            .collect();
        let longest = advance - min_overlap * joins.len() as f32;
        if longest < target {
            continue;
        }
        let shortest = advance - joins.iter().map(|j| j.max(min_overlap)).sum::<f32>();
        if shortest > target {
            return None;
        }
        // The same overlap at every join, as far as each join allows it.
        let overlap = if joins.is_empty() { 0.0 } else { (advance - target) / joins.len() as f32 };
        let mut at = 0.0;
        let mut out = Vec::with_capacity(row.len());
        for (i, p) in row.iter().enumerate() {
            out.push((GlyphId::from(p.glyph_id()), at));
            at += f32::from(p.full_advance().to_u16()) - joins.get(i).map_or(0.0, |j| overlap.clamp(min_overlap, j.max(min_overlap)));
        }
        return Some(out);
    }
    None
}
