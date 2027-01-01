// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Phase 0 empirical PoC for ISO/IEC 14496-22:2026 (Open Font Format 5th ed.).
//!
//! Generates 6 pure-Rust synthetic in-memory OFF 2026 fonts (no binary fixtures
//! committed) covering:
//! 1. Beyond 64K (`MAXP` 66,000 glyphs, `GLYF`/`LOCA`, `HHEA`/`HMTX`, `cmap` 12 + `cmap` 15 24-bit UVS, `GSUB` 1.2 24-bit `SingleSubstFormat3/4`)
//! 2. `VARC` (Variable Composite with `MultiItemVariationStore` + `ConditionList` + per-component transform)
//! 3. `GLYF` mixed cubic Bézier outlines (`CurvePoint::off_curve_cubic`)
//! 4. `avar` v2 (many-to-many axis remapping via `ItemVariationStore` including non-zero default mapping)
//! 5. `FeatureVariations` 1.1 (`ConditionFormat3` AND / `ConditionFormat5` NEGATE + default-location match)
//! 6. `TTC 2.1` + `DMAP` (2-face collection sharing base `cmap` with Face 1 `DMAP` override + GID-0 fallback + UVS)
//!
//! Verifies every feature through `read-fonts 0.47`, `skrifa 0.50`, `harfrust 0.16.2`,
//! and measures exact `skera 0.10.0` subsetting behavior (Gate 1).

use std::collections::BTreeSet;

use skrifa::raw::TableProvider as _;
use skrifa::raw::collections::IntSet;
use skrifa::raw::tables::glyf::CurvePoint;
use skrifa::raw::types::Tag;
use skrifa::{DrawMemory, Font, GlyphId, PathSink, ScalerFont};
use write_fonts::tables::avar::{Avar, AxisValueMap, SegmentMaps};
use write_fonts::tables::cmap::{
    Cmap, CmapSubtable, Dmap, EncodingRecord, NonDefaultUvs24, PlatformId, SequentialMapGroup,
    UvsMapping24, VariationSelector15,
};
use write_fonts::tables::fvar::{AxisInstanceArrays, Fvar, VariationAxisRecord};
use write_fonts::tables::glyf::{Bbox, Contour, GlyfLocaBuilder, SimpleGlyph};
use write_fonts::tables::gsub::{
    Gsub, SingleSubst, SingleSubstFormat1, SingleSubstFormat3, SingleSubstFormat4,
    SubstitutionLookup, SubstitutionLookupList,
};
use write_fonts::tables::gvar::{GlyphDelta, GlyphDeltas, GlyphVariations, Gvar, Tent};
use write_fonts::tables::head::{Flags as HeadFlags, Head, MacStyle};
use write_fonts::tables::hhea::{Hhea, HheaExtended};
use write_fonts::tables::hmtx::{Hmtx, HmtxExtended};
use write_fonts::tables::layout::{
    Condition, ConditionFormat1, ConditionFormat3, ConditionFormat5, ConditionSet,
    CoverageFormat1, CoverageFormat3, CoverageTable, Feature, FeatureList, FeatureRecord,
    FeatureTableSubstitution, FeatureTableSubstitutionRecord, FeatureVariationRecord,
    FeatureVariations, LangSys, LookupFlag, Script, ScriptList, ScriptRecord,
};
use write_fonts::tables::maxp::{Maxp, MaxpExtended};
use write_fonts::tables::name::{Name, NameRecord};
use write_fonts::tables::os2::{Os2, SelectionFlags};
use write_fonts::tables::post::Post;
use write_fonts::tables::varc::{DecomposedTransform, VarComponent, VarCompositeGlyph, Varc, VarcVariationIndex};
use write_fonts::tables::variations::mivs_builder::{MultiItemVariationStoreBuilder, SparseRegion};
use write_fonts::tables::variations::{
    ItemVariationData, ItemVariationStore, RegionAxisCoordinates, VariationRegion,
    VariationRegionList,
};
use write_fonts::tables::vmtx::LongMetric;
use write_fonts::types::{F2Dot14, FWord, Fixed, GlyphId16, GlyphId24, Int24, LongDateTime, NameId, UfWord, Uint24};
use write_fonts::{FontBuilder, dump_table};

#[derive(Default, Debug, Clone)]
struct RecordedPath {
    moves: usize,
    lines: usize,
    quads: usize,
    cubics: usize,
    closes: usize,
    min_x: f32,
    max_x: f32,
    min_y: f32,
    max_y: f32,
    any_pt: bool,
}

impl RecordedPath {
    fn push(&mut self, x: f32, y: f32) {
        if !self.any_pt {
            self.min_x = x;
            self.max_x = x;
            self.min_y = y;
            self.max_y = y;
            self.any_pt = true;
        } else {
            self.min_x = self.min_x.min(x);
            self.max_x = self.max_x.max(x);
            self.min_y = self.min_y.min(y);
            self.max_y = self.max_y.max(y);
        }
    }
}

impl PathSink for RecordedPath {
    fn move_to(&mut self, x: f32, y: f32) {
        self.moves += 1;
        self.push(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.lines += 1;
        self.push(x, y);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.quads += 1;
        self.push(cx0, cy0);
        self.push(x, y);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.cubics += 1;
        self.push(cx0, cy0);
        self.push(cx1, cy1);
        self.push(x, y);
    }
    fn close(&mut self) {
        self.closes += 1;
    }
}

fn draw_outline(font: &Font, gid: GlyphId) -> RecordedPath {
    let scaler = ScalerFont::unhinted(font.clone(), None);
    let mut rec = RecordedPath::default();
    if let Some(outline) = scaler.outline(gid) {
        outline.draw(DrawMemory::Scratch, &mut rec).expect("draw outline");
    }
    rec
}

fn rect_glyph(x0: i16, y0: i16, x1: i16, y1: i16) -> SimpleGlyph {
    let contour = Contour::from(vec![
        CurvePoint::on_curve(x0, y0),
        CurvePoint::on_curve(x0, y1),
        CurvePoint::on_curve(x1, y1),
        CurvePoint::on_curve(x1, y0),
    ]);
    SimpleGlyph {
        bbox: Bbox { x_min: x0, y_min: y0, x_max: x1, y_max: y1 },
        contours: vec![contour],
        instructions: Vec::new(),
        overlaps: false,
    }
}

fn cubic_curve_glyph() -> SimpleGlyph {
    // TrueType cubic curve contour (ISO/IEC 14496-22:2026 GLYF mixed conic/cubic):
    // on-curve -> two off-curve cubic control points -> on-curve, closed back to start.
    let contour = Contour::from(vec![
        CurvePoint::on_curve(100, 0),
        CurvePoint::off_curve_cubic(100, 600),
        CurvePoint::off_curve_cubic(700, 600),
        CurvePoint::on_curve(700, 0),
    ]);
    SimpleGlyph {
        bbox: Bbox { x_min: 100, y_min: 0, x_max: 700, y_max: 600 },
        contours: vec![contour],
        instructions: Vec::new(),
        overlaps: false,
    }
}

fn make_head(is_long_loca: bool) -> Head {
    Head {
        font_revision: Fixed::from_f64(1.0),
        checksum_adjustment: 0,
        magic_number: 0x5F0F3CF5,
        flags: HeadFlags::BASELINE_AT_Y_0 | HeadFlags::LSB_AT_X_0,
        units_per_em: 1000,
        created: LongDateTime::new(0),
        modified: LongDateTime::new(0),
        x_min: 0,
        y_min: -200,
        x_max: 1000,
        y_max: 800,
        mac_style: MacStyle::empty(),
        lowest_rec_ppem: 8,
        font_direction_hint: 2,
        index_to_loc_format: if is_long_loca { 1 } else { 0 },
    }
}

fn make_name(family: &str, ps_name: &str) -> Name {
    let mut records = Vec::new();
    for (id, val) in [
        (NameId::FAMILY_NAME, family),
        (NameId::SUBFAMILY_NAME, "Regular"),
        (NameId::FULL_NAME, family),
        (NameId::POSTSCRIPT_NAME, ps_name),
    ] {
        records.push(NameRecord::new(3, 1, 0x0409, id, val.to_string().into()));
    }
    Name::new(records)
}

fn make_os2() -> Os2 {
    Os2 {
        x_avg_char_width: 600,
        us_weight_class: 400,
        us_width_class: 5,
        fs_type: 0,
        y_subscript_x_size: 650,
        y_subscript_y_size: 600,
        y_subscript_x_offset: 0,
        y_subscript_y_offset: 75,
        y_superscript_x_size: 650,
        y_superscript_y_size: 600,
        y_superscript_x_offset: 0,
        y_superscript_y_offset: 350,
        y_strikeout_size: 50,
        y_strikeout_position: 300,
        s_family_class: 0,
        panose_10: [0; 10],
        ul_unicode_range_1: 1,
        ul_unicode_range_2: 0,
        ul_unicode_range_3: 0,
        ul_unicode_range_4: 0,
        ach_vend_id: Tag::new(b"SRNE"),
        fs_selection: SelectionFlags::REGULAR | SelectionFlags::USE_TYPO_METRICS,
        us_first_char_index: 0x0020,
        us_last_char_index: 0xFFFF,
        s_typo_ascender: 800,
        s_typo_descender: -200,
        s_typo_line_gap: 0,
        us_win_ascent: 800,
        us_win_descent: 200,
        ul_code_page_range_1: Some(1),
        ul_code_page_range_2: Some(0),
        sx_height: Some(500),
        s_cap_height: Some(700),
        us_default_char: Some(0),
        us_break_char: Some(0x20),
        us_max_context: Some(2),
        us_lower_optical_point_size: None,
        us_upper_optical_point_size: None,
    }
}

fn make_standard_base_tables(builder: &mut FontBuilder, num_glyphs: u16, is_long_loca: bool, lsb: i16, family: &str, ps_name: &str) {
    let hhea = Hhea {
        ascender: FWord::new(800),
        descender: FWord::new(-200),
        line_gap: FWord::new(0),
        advance_width_max: UfWord::new(1000),
        min_left_side_bearing: FWord::new(0),
        min_right_side_bearing: FWord::new(0),
        x_max_extent: FWord::new(900),
        caret_slope_rise: 1,
        caret_slope_run: 0,
        caret_offset: 0,
        number_of_h_metrics: num_glyphs,
    };
    let hmtx = Hmtx {
        h_metrics: vec![LongMetric::new(600, lsb); usize::from(num_glyphs)],
        left_side_bearings: Vec::new(),
    };
    let maxp = Maxp {
        num_glyphs,
        max_points: Some(16),
        max_contours: Some(4),
        max_composite_points: Some(16),
        max_composite_contours: Some(4),
        max_zones: Some(1),
        max_twilight_points: Some(0),
        max_storage: Some(0),
        max_function_defs: Some(0),
        max_instruction_defs: Some(0),
        max_stack_elements: Some(0),
        max_size_of_instructions: Some(0),
        max_component_elements: Some(4),
        max_component_depth: Some(2),
    };
    builder.add_table(&make_head(is_long_loca)).unwrap();
    builder.add_table(&hhea).unwrap();
    builder.add_table(&hmtx).unwrap();
    builder.add_table(&maxp).unwrap();
    builder.add_table(&make_os2()).unwrap();
    builder.add_table(&Post::new(Fixed::ZERO, FWord::new(-100), FWord::new(50), 0, 0, 0, 0, 0)).unwrap();
    builder.add_table(&make_name(family, ps_name)).unwrap();
}

/// 1. Beyond 64K font: `MAXP` (66,000 glyphs), `GLYF`/`LOCA`, `HHEA`/`HMTX`,
/// `cmap` format 12 + format 15 (24-bit UVS), `GSUB` 1.2 (`SingleSubstFormat3` + `SingleSubstFormat4`).
fn build_beyond_64k_font() -> Vec<u8> {
    const NUM_GLYPHS: u32 = 66_000;
    const GID_HIGH_A: u32 = 65_600; // 'A' (U+0041)
    const GID_HIGH_B: u32 = 65_601; // 'B' (U+0042)
    const GID_HIGH_IVS: u32 = 65_700; // U+845B + U+E0100 (葛 + VS17)
    const GID_HIGH_VERT: u32 = 65_800; // vert substitute of GID_HIGH_A (via SingleSubstFormat3 delta=+200)
    const GID_HIGH_SALT: u32 = 65_900; // salt substitute of GID_HIGH_B (via SingleSubstFormat4 explicit 24-bit GID)

    // Build GLYF + LOCA (long format: 4-byte offsets for 66,000 + 1 entries).
    let mut glyf_bytes = Vec::new();
    let mut loca_offsets: Vec<u32> = Vec::with_capacity(NUM_GLYPHS as usize + 1);
    let g_notdef = dump_table(&rect_glyph(50, 0, 450, 700)).unwrap();
    let g_a = dump_table(&rect_glyph(50, 0, 550, 700)).unwrap();
    let g_b = dump_table(&rect_glyph(50, 0, 600, 720)).unwrap();
    let g_ivs = dump_table(&rect_glyph(100, 0, 850, 750)).unwrap();
    let g_vert = dump_table(&rect_glyph(150, -100, 450, 850)).unwrap();
    let g_salt = dump_table(&rect_glyph(80, 0, 780, 680)).unwrap();
    let pad4 = |buf: &mut Vec<u8>| {
        while buf.len() % 4 != 0 {
            buf.push(0);
        }
    };
    for gid in 0..NUM_GLYPHS {
        loca_offsets.push(glyf_bytes.len() as u32);
        let blob: Option<&[u8]> = match gid {
            0 => Some(&g_notdef),
            GID_HIGH_A => Some(&g_a),
            GID_HIGH_B => Some(&g_b),
            GID_HIGH_IVS => Some(&g_ivs),
            GID_HIGH_VERT => Some(&g_vert),
            GID_HIGH_SALT => Some(&g_salt),
            _ => None, // empty glyph -> zero-length entry in LOCA
        };
        if let Some(b) = blob {
            glyf_bytes.extend_from_slice(b);
            pad4(&mut glyf_bytes);
        }
    }
    loca_offsets.push(glyf_bytes.len() as u32);
    let mut loca_bytes = Vec::with_capacity(loca_offsets.len() * 4);
    for off in loca_offsets {
        loca_bytes.extend_from_slice(&off.to_be_bytes());
    }

    let maxp_ext = MaxpExtended {
        num_glyphs: Uint24::new(NUM_GLYPHS),
        max_points: Some(8),
        max_contours: Some(2),
        max_composite_points: Some(0),
        max_composite_contours: Some(0),
        max_zones: Some(1),
        max_twilight_points: Some(0),
        max_storage: Some(0),
        max_function_defs: Some(0),
        max_instruction_defs: Some(0),
        max_stack_elements: Some(0),
        max_size_of_instructions: Some(0),
        max_component_elements: Some(0),
        max_component_depth: Some(0),
    };
    let hhea_ext = HheaExtended {
        ascender: FWord::new(800),
        descender: FWord::new(-200),
        line_gap: FWord::new(0),
        advance_width_max: UfWord::new(1000),
        min_left_side_bearing: FWord::new(0),
        min_right_side_bearing: FWord::new(0),
        x_max_extent: FWord::new(900),
        caret_slope_rise: 1,
        caret_slope_run: 0,
        caret_offset: 0,
        number_of_h_metrics: NUM_GLYPHS,
    };
    let mut h_metrics = vec![LongMetric::new(600, 50); NUM_GLYPHS as usize];
    h_metrics[GID_HIGH_A as usize] = LongMetric::new(650, 50);
    h_metrics[GID_HIGH_B as usize] = LongMetric::new(700, 50);
    h_metrics[GID_HIGH_IVS as usize] = LongMetric::new(950, 100);
    h_metrics[GID_HIGH_VERT as usize] = LongMetric::new(620, 150);
    h_metrics[GID_HIGH_SALT as usize] = LongMetric::new(860, 80);
    let hmtx_ext = HmtxExtended { h_metrics, left_side_bearings: Vec::new() };

    let cmap = Cmap::new(vec![
        EncodingRecord::new(
            PlatformId::Unicode,
            5,
            CmapSubtable::format_15(vec![VariationSelector15::new(
                Uint24::new(0xE0100),
                None,
                Some(NonDefaultUvs24::new(vec![UvsMapping24::new(
                    Uint24::new(0x845B),
                    Uint24::new(GID_HIGH_IVS),
                )])),
            )]),
        ),
        EncodingRecord::new(
            PlatformId::Windows,
            10,
            CmapSubtable::format_12(
                0,
                vec![
                    SequentialMapGroup::new(0x0041, 0x0042, GID_HIGH_A),
                    SequentialMapGroup::new(0x845B, 0x845B, GID_HIGH_A),
                ],
            ),
        ),
    ]);

    // GSUB 1.2:
    // Lookup 0 (`vert`): SingleSubstFormat3 (24-bit CoverageFormat3, delta +200 -> 65_600 -> 65_800)
    // Lookup 1 (`salt`): SingleSubstFormat4 (24-bit CoverageFormat3, explicit 65_601 -> 65_900)
    let lookup_vert = SubstitutionLookup::Single(write_fonts::tables::layout::Lookup::new(
        LookupFlag::empty(),
        vec![SingleSubst::Format3(SingleSubstFormat3::new(
            CoverageTable::Format3(CoverageFormat3::new(vec![GlyphId24::new(GID_HIGH_A)])),
            Int24::new(200),
        ))],
    ));
    let lookup_salt = SubstitutionLookup::Single(write_fonts::tables::layout::Lookup::new(
        LookupFlag::empty(),
        vec![SingleSubst::Format4(SingleSubstFormat4::new(
            CoverageTable::Format3(CoverageFormat3::new(vec![GlyphId24::new(GID_HIGH_B)])),
            vec![GlyphId24::new(GID_HIGH_SALT)],
        ))],
    ));
    let gsub = Gsub::new(
        ScriptList::new(vec![ScriptRecord::new(
            Tag::new(b"DFLT"),
            Script::new(Some(LangSys::new(vec![0, 1])), Vec::new()),
        )]),
        FeatureList::new(vec![
            FeatureRecord::new(Tag::new(b"salt"), Feature::new(None, vec![1])),
            FeatureRecord::new(Tag::new(b"vert"), Feature::new(None, vec![0])),
        ]),
        SubstitutionLookupList::new(vec![lookup_vert, lookup_salt]),
    );

    let mut builder = FontBuilder::new();
    builder.add_table(&make_head(true)).unwrap();
    builder.add_table(&maxp_ext).unwrap();
    builder.add_table(&hhea_ext).unwrap();
    builder.add_table(&hmtx_ext).unwrap();
    builder.add_raw(Tag::new(b"GLYF"), glyf_bytes);
    builder.add_raw(Tag::new(b"LOCA"), loca_bytes);
    builder.add_table(&cmap).unwrap();
    builder.add_table(&gsub).unwrap();
    builder.add_table(&make_os2()).unwrap();
    builder.add_table(&Post::new(Fixed::ZERO, FWord::new(-100), FWord::new(50), 0, 0, 0, 0, 0)).unwrap();
    builder.add_table(&make_name("OFF2026 Beyond64K", "OFF2026-Beyond64K")).unwrap();
    builder.build()
}

/// 2. `VARC` font: base glyph 1 (rectangle) composed into glyph 2 via `VARC` with
///    a varying `translate_x` (+300 at `wght=700`) and a conditional second component (only at `wght >= 550`).
fn build_varc_font() -> Vec<u8> {
    let mut glyf_builder = GlyfLocaBuilder::new();
    glyf_builder.add_glyph(&rect_glyph(0, 0, 200, 500)).unwrap(); // GID 0 .notdef
    glyf_builder.add_glyph(&rect_glyph(0, 0, 150, 600)).unwrap(); // GID 1 base component
    glyf_builder.add_glyph(&write_fonts::tables::glyf::Glyph::Empty).unwrap(); // GID 2 VARC composite ('A')
    let (glyf, loca, loca_fmt) = glyf_builder.build();
    let is_long = matches!(loca_fmt, write_fonts::tables::loca::LocaFormat::Long);

    let mut fvar = Fvar::default();
    *fvar.axis_instance_arrays = AxisInstanceArrays::new(
        vec![VariationAxisRecord {
            axis_tag: Tag::new(b"wght"),
            min_value: Fixed::from_i32(400),
            default_value: Fixed::from_i32(400),
            max_value: Fixed::from_i32(700),
            axis_name_id: NameId::new(256),
            ..Default::default()
        }],
        Vec::new(),
    );

    let mut mivs = MultiItemVariationStoreBuilder::new();
    let region_bold = SparseRegion::new(vec![(
        0,
        F2Dot14::from_f32(0.0),
        F2Dot14::from_f32(1.0),
        F2Dot14::from_f32(1.0),
    )]);
    // Delta for translate_x (+300 units at wght=700)
    let tx_var_idx = mivs.add_deltas(vec![(region_bold, vec![300])]).unwrap();

    let comp_primary = VarComponent {
        reset_unspecified_axes: false,
        gid: GlyphId::new(1),
        condition_index: None,
        axis_values: None,
        axis_values_var_index: None,
        transform: DecomposedTransform {
            translate_x: Some(100.0),
            ..Default::default()
        },
        transform_var_index: Some(VarcVariationIndex::PendingVariationIndex(tx_var_idx)),
    };
    let comp_conditional = VarComponent {
        reset_unspecified_axes: false,
        gid: GlyphId::new(1),
        condition_index: Some(VarcVariationIndex::VariationIndex(0)),
        axis_values: None,
        axis_values_var_index: None,
        transform: DecomposedTransform {
            translate_x: Some(600.0),
            ..Default::default()
        },
        transform_var_index: None,
    };
    let conditions = vec![Condition::Format1AxisRange(ConditionFormat1::new(
        0,
        F2Dot14::from_f32(0.5),
        F2Dot14::from_f32(1.0),
    ))];
    let varc = Varc::new_from_composite_glyphs(
        CoverageTable::Format1(CoverageFormat1::new(vec![GlyphId16::new(2)])),
        mivs,
        conditions,
        vec![VarCompositeGlyph(vec![comp_primary, comp_conditional])],
    );

    let cmap = Cmap::new(vec![EncodingRecord::new(
        PlatformId::Windows,
        10,
        CmapSubtable::format_12(0, vec![SequentialMapGroup::new(0x41, 0x41, 2)]),
    )]);

    let mut builder = FontBuilder::new();
    make_standard_base_tables(&mut builder, 3, is_long, 0, "OFF2026 VARC", "OFF2026-VARC");
    builder.add_table(&glyf).unwrap();
    builder.add_table(&loca).unwrap();
    builder.add_table(&fvar).unwrap();
    builder.add_table(&varc).unwrap();
    builder.add_table(&cmap).unwrap();
    builder.build()
}

/// 3. `GLYF` cubic Bézier outlines font (cubic off-curve points in `glyf`/`GLYF`).
fn build_cubic_glyf_font() -> Vec<u8> {
    let mut glyf_builder = GlyfLocaBuilder::new();
    glyf_builder.add_glyph(&rect_glyph(50, 0, 450, 700)).unwrap(); // GID 0
    glyf_builder.add_glyph(&cubic_curve_glyph()).unwrap(); // GID 1 ('A')
    let (glyf, loca, loca_fmt) = glyf_builder.build();
    let is_long = matches!(loca_fmt, write_fonts::tables::loca::LocaFormat::Long);

    let cmap = Cmap::new(vec![EncodingRecord::new(
        PlatformId::Windows,
        10,
        CmapSubtable::format_12(0, vec![SequentialMapGroup::new(0x41, 0x41, 1)]),
    )]);

    let mut builder = FontBuilder::new();
    make_standard_base_tables(&mut builder, 2, is_long, 100, "OFF2026 CubicGLYF", "OFF2026-CubicGLYF");
    builder.add_table(&glyf).unwrap();
    builder.add_table(&loca).unwrap();
    builder.add_table(&cmap).unwrap();
    builder.build()
}

/// 4. `avar` v2 font: two axes (`wght`, `wdth`) with `avar` v2 `ItemVariationStore`
///    remapping `wght` when `wdth` changes (many-to-many) + `gvar` moving glyph 1 along `wght`.
fn build_avar2_font() -> Vec<u8> {
    let base_glyph = rect_glyph(0, 0, 400, 700);
    let mut glyf_builder = GlyfLocaBuilder::new();
    glyf_builder.add_glyph(&rect_glyph(0, 0, 400, 700)).unwrap(); // GID 0
    glyf_builder.add_glyph(&base_glyph).unwrap(); // GID 1 ('A')
    let (glyf, loca, loca_fmt) = glyf_builder.build();
    let is_long = matches!(loca_fmt, write_fonts::tables::loca::LocaFormat::Long);

    let mut fvar = Fvar::default();
    *fvar.axis_instance_arrays = AxisInstanceArrays::new(
        vec![
            VariationAxisRecord {
                axis_tag: Tag::new(b"wght"),
                min_value: Fixed::from_i32(400),
                default_value: Fixed::from_i32(400),
                max_value: Fixed::from_i32(700),
                axis_name_id: NameId::new(256),
                ..Default::default()
            },
            VariationAxisRecord {
                axis_tag: Tag::new(b"wdth"),
                min_value: Fixed::from_i32(100),
                default_value: Fixed::from_i32(100),
                max_value: Fixed::from_i32(200),
                axis_name_id: NameId::new(257),
                ..Default::default()
            },
        ],
        Vec::new(),
    );

    // gvar: at normalized wght=1.0, expand x_max of glyph 1 by +200 units (points 2 and 3).
    // 4 contour points + 4 phantom points = 8 points.
    let deltas = vec![
        GlyphDelta::required(0, 0),
        GlyphDelta::required(0, 0),
        GlyphDelta::required(200, 0),
        GlyphDelta::required(200, 0),
        GlyphDelta::required(0, 0),
        GlyphDelta::required(200, 0),
        GlyphDelta::required(0, 0),
        GlyphDelta::required(0, 0),
    ];
    let gvar = Gvar::new(
        vec![
            GlyphVariations::new(GlyphId::new(0), Vec::new()),
            GlyphVariations::new(
                GlyphId::new(1),
                vec![GlyphDeltas::new(
                    vec![Tent::new(F2Dot14::from_f32(1.0), None), Tent::new(F2Dot14::from_f32(0.0), None)],
                    deltas,
                )],
            ),
        ],
        2,
    )
    .unwrap();

    // avar v2: when wdth=1.0 (user 200), add +0.5 (8192 in F2Dot14 raw bits) to axis 0 (`wght`)!
    // Identity segment maps for both axes + ItemVariationStore with 1 region (wdth=1.0).
    let identity_seg = SegmentMaps::new(vec![
        AxisValueMap::new(F2Dot14::from_f32(-1.0), F2Dot14::from_f32(-1.0)),
        AxisValueMap::new(F2Dot14::from_f32(0.0), F2Dot14::from_f32(0.0)),
        AxisValueMap::new(F2Dot14::from_f32(1.0), F2Dot14::from_f32(1.0)),
    ]);
    let region_wdth = VariationRegion::new(vec![
        RegionAxisCoordinates::new(F2Dot14::from_f32(-1.0), F2Dot14::from_f32(0.0), F2Dot14::from_f32(1.0)),
        RegionAxisCoordinates::new(F2Dot14::from_f32(0.0), F2Dot14::from_f32(1.0), F2Dot14::from_f32(1.0)),
    ]);
    // Item 0 (axis 0 = wght): +8192 (+0.5 in F2Dot14) when wdth=1.0; Item 1 (axis 1 = wdth): 0
    let ivd = ItemVariationData::new(2, 1, vec![0], vec![8192i16.to_be_bytes()[0], 8192i16.to_be_bytes()[1], 0, 0]);
    let var_store = ItemVariationStore::new(VariationRegionList::new(2, vec![region_wdth]), vec![Some(ivd)]);
    let avar = Avar {
        axis_segment_maps: vec![identity_seg.clone(), identity_seg],
        axis_index_map: Default::default(),
        var_store: Some(var_store).into(),
    };

    let cmap = Cmap::new(vec![EncodingRecord::new(
        PlatformId::Windows,
        10,
        CmapSubtable::format_12(0, vec![SequentialMapGroup::new(0x41, 0x41, 1)]),
    )]);

    let mut builder = FontBuilder::new();
    make_standard_base_tables(&mut builder, 2, is_long, 0, "OFF2026 Avar2", "OFF2026-Avar2");
    builder.add_table(&glyf).unwrap();
    builder.add_table(&loca).unwrap();
    builder.add_table(&fvar).unwrap();
    builder.add_table(&avar).unwrap();
    builder.add_table(&gvar).unwrap();
    builder.add_table(&cmap).unwrap();
    builder.build()
}

/// 5. `FeatureVariations` 1.1 font: `ConditionFormat3` (AND) + `ConditionFormat5` (NEGATE)
///    evaluating at default location (`wght=400`, normalized 0.0 -> NOT [0.5..=1.0] is TRUE!)
///    substituting glyph 1 -> glyph 2 via `rvrn`.
fn build_feature_variations_11_font() -> Vec<u8> {
    let mut glyf_builder = GlyfLocaBuilder::new();
    glyf_builder.add_glyph(&rect_glyph(50, 0, 450, 700)).unwrap(); // GID 0
    glyf_builder.add_glyph(&rect_glyph(50, 0, 450, 700)).unwrap(); // GID 1 ('A' default)
    glyf_builder.add_glyph(&rect_glyph(50, 0, 850, 700)).unwrap(); // GID 2 ('A' substituted)
    let (glyf, loca, loca_fmt) = glyf_builder.build();
    let is_long = matches!(loca_fmt, write_fonts::tables::loca::LocaFormat::Long);

    let mut fvar = Fvar::default();
    *fvar.axis_instance_arrays = AxisInstanceArrays::new(
        vec![VariationAxisRecord {
            axis_tag: Tag::new(b"wght"),
            min_value: Fixed::from_i32(400),
            default_value: Fixed::from_i32(400),
            max_value: Fixed::from_i32(700),
            axis_name_id: NameId::new(256),
            ..Default::default()
        }],
        Vec::new(),
    );

    // Lookup 0: SingleSubstFormat1 GID 1 -> GID 2
    let lookup0 = SubstitutionLookup::Single(write_fonts::tables::layout::Lookup::new(
        LookupFlag::empty(),
        vec![SingleSubst::Format1(SingleSubstFormat1::new(
            CoverageTable::Format1(CoverageFormat1::new(vec![GlyphId16::new(1)])),
            1,
        ))],
    ));

    // ConditionTree: AND( NOT(wght in [0.5..=1.0]) ) -> TRUE at default wght=400 (0.0), FALSE at wght=700 (1.0)!
    let cond_neg = Condition::Format5Negate(ConditionFormat5::new(Condition::Format1AxisRange(
        ConditionFormat1::new(0, F2Dot14::from_f32(0.5), F2Dot14::from_f32(1.0)),
    )));
    let cond_and = Condition::Format3And(ConditionFormat3::new(1, vec![cond_neg]));
    let fv_record = FeatureVariationRecord::new(
        Some(ConditionSet::new(vec![cond_and])),
        Some(FeatureTableSubstitution::new(vec![
            FeatureTableSubstitutionRecord::new(0, Feature::new(None, vec![0])),
        ])),
    );
    let mut gsub = Gsub::new(
        ScriptList::new(vec![ScriptRecord::new(
            Tag::new(b"DFLT"),
            Script::new(Some(LangSys::new(vec![0])), Vec::new()),
        )]),
        FeatureList::new(vec![FeatureRecord::new(
            Tag::new(b"rvrn"),
            Feature::new(None, Vec::new()),
        )]),
        SubstitutionLookupList::new(vec![lookup0]),
    );
    gsub.feature_variations = Some(FeatureVariations::new(vec![fv_record])).into();

    let cmap = Cmap::new(vec![EncodingRecord::new(
        PlatformId::Windows,
        10,
        CmapSubtable::format_12(0, vec![SequentialMapGroup::new(0x41, 0x41, 1)]),
    )]);

    let mut builder = FontBuilder::new();
    make_standard_base_tables(&mut builder, 3, is_long, 50, "OFF2026 FV11", "OFF2026-FV11");
    builder.add_table(&glyf).unwrap();
    builder.add_table(&loca).unwrap();
    builder.add_table(&fvar).unwrap();
    builder.add_table(&gsub).unwrap();
    builder.add_table(&cmap).unwrap();
    builder.build()
}

/// 6. `TTC 2.1` + `DMAP`: 2-face OpenType Collection where Face 0 has base `cmap`
///    ('A'->1, 'B'->2) and Face 1 shares the same `cmap` plus a `DMAP` table overriding
///    'A'->3 and mapping 'B'->0 (which per OFF 2026 falls back to `cmap`'s GID 2!).
fn build_ttc21_dmap_collection() -> Vec<u8> {
    let mut glyf_builder = GlyfLocaBuilder::new();
    glyf_builder.add_glyph(&rect_glyph(50, 0, 450, 700)).unwrap(); // GID 0
    glyf_builder.add_glyph(&rect_glyph(50, 0, 400, 700)).unwrap(); // GID 1 ('A' face 0)
    glyf_builder.add_glyph(&rect_glyph(50, 0, 500, 700)).unwrap(); // GID 2 ('B' shared)
    glyf_builder.add_glyph(&rect_glyph(50, 0, 900, 700)).unwrap(); // GID 3 ('A' face 1 via DMAP)
    let (glyf, loca, loca_fmt) = glyf_builder.build();
    let is_long = matches!(loca_fmt, write_fonts::tables::loca::LocaFormat::Long);

    let cmap = Cmap::new(vec![EncodingRecord::new(
        PlatformId::Windows,
        10,
        CmapSubtable::format_12(0, vec![SequentialMapGroup::new(0x41, 0x42, 1)]),
    )]);

    let mut b0 = FontBuilder::new();
    make_standard_base_tables(&mut b0, 4, is_long, 50, "OFF2026 TTC Face0", "OFF2026-TTC-Face0");
    b0.add_table(&glyf).unwrap();
    b0.add_table(&loca).unwrap();
    b0.add_table(&cmap).unwrap();
    let face0 = b0.build();

    let dmap = Dmap::new(vec![EncodingRecord::new(
        PlatformId::Windows,
        10,
        CmapSubtable::format_12(
            0,
            vec![
                SequentialMapGroup::new(0x41, 0x41, 3), // override 'A' -> GID 3
                SequentialMapGroup::new(0x42, 0x42, 0), // GID 0 -> fallback to cmap ('B' -> GID 2)
            ],
        ),
    )]);
    let mut b1 = FontBuilder::new();
    make_standard_base_tables(&mut b1, 4, is_long, 50, "OFF2026 TTC Face1", "OFF2026-TTC-Face1");
    b1.add_table(&glyf).unwrap();
    b1.add_table(&loca).unwrap();
    b1.add_table(&cmap).unwrap();
    b1.add_table(&dmap).unwrap();
    let face1 = b1.build();

    // Pack as an ISO/IEC 14496-22:2026 TTC v2.1 collection header (major=2, minor=1):
    // legacy list (1 face) + 3 DSIG u32 fields + extended list (2 faces: Face 0 + Face 1 with DMAP).
    let faces: [&[u8]; 2] = [&face0, &face1];
    let legacy_count = 1u32;
    let ext_count = faces.len() as u32;
    let header_len = 12 + 4 * legacy_count as usize + 12 + 4 + 4 * ext_count as usize;
    let mut out = Vec::new();
    out.extend_from_slice(b"ttcf");
    out.extend_from_slice(&2u16.to_be_bytes()); // major = 2
    out.extend_from_slice(&1u16.to_be_bytes()); // minor = 1 (TTC 2.1)
    out.extend_from_slice(&legacy_count.to_be_bytes());
    let mut cursor = header_len;
    let mut offsets = Vec::new();
    for f in &faces {
        offsets.push(cursor as u32);
        cursor += (f.len() + 3) & !3;
    }
    // Legacy directory list (only Face 0 visible to pre-2026 parsers)
    out.extend_from_slice(&offsets[0].to_be_bytes());
    // DSIG fields (v2.x)
    out.extend_from_slice(&[0u8; 12]); // dsigTag=0, dsigLength=0, dsigOffset=0
    // Extended directory list (TTC 2.1: Face 0 + Face 1 with DMAP)
    out.extend_from_slice(&ext_count.to_be_bytes());
    for off in &offsets {
        out.extend_from_slice(&off.to_be_bytes());
    }
    for (face, &base_off) in faces.iter().zip(&offsets) {
        let mut patched = face.to_vec();
        let num_tables = u16::from_be_bytes([patched[4], patched[5]]) as usize;
        for i in 0..num_tables {
            let rec_off = 12 + i * 16 + 8;
            let rel = u32::from_be_bytes(patched[rec_off..rec_off + 4].try_into().unwrap());
            patched[rec_off..rec_off + 4].copy_from_slice(&(rel + base_off).to_be_bytes());
        }
        out.extend_from_slice(&patched);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    out
}

fn shape_with_harfrust(font: &harfrust::Font, text: &str, features: &[(&[u8; 4], u32)]) -> Vec<u32> {
    let shaper = harfrust::ShaperFont::new(font);
    let mut buf = harfrust::Buffer::new();
    buf.push_str(text);
    buf.set_direction(harfrust::Direction::LeftToRight);
    buf.guess_segment_properties();
    let feats: Vec<harfrust::Feature> = features
        .iter()
        .map(|(tag, val)| harfrust::Feature::new(harfrust::Tag::new(tag), *val, ..))
        .collect();
    harfrust::shape(&shaper, &mut buf, harfrust::ShapeOptions::new().features(&feats)).expect("shape");
    buf.glyph_infos().iter().map(|g| g.glyph_id).collect()
}

#[test]
fn off2026_all_6_features_verified_through_skrifa_and_harfrust() {
    // 1. Beyond 64K + cmap 15 + GSUB 1.2
    let b64 = build_beyond_64k_font();
    let font_b64 = Font::new(b64.clone(), 0).expect("parse Beyond 64K font");
    assert_eq!(font_b64.num_glyphs(), 66_000, "MAXP 24-bit glyph count");
    assert_eq!(font_b64.charmap().map_unicode('A'), Some(GlyphId::new(65_600)));
    assert_eq!(font_b64.charmap().map_unicode('B'), Some(GlyphId::new(65_601)));
    assert_eq!(
        font_b64.charmap().map_unicode_variant('\u{845B}', '\u{E0100}'),
        Some(GlyphId::new(65_700)),
        "cmap format 15 24-bit UVS"
    );
    assert_eq!(font_b64.glyph_metrics().h_advance(GlyphId::new(65_600)), 650.0);
    assert_eq!(font_b64.glyph_metrics().h_advance(GlyphId::new(65_700)), 950.0);
    let p_a = draw_outline(&font_b64, GlyphId::new(65_600));
    assert!(p_a.any_pt && (p_a.max_x - 550.0).abs() < 1.0, "GLYF outline for GID 65600: {p_a:?}");
    let hr_b64 = harfrust::Font::new(b64, 0).unwrap();
    assert_eq!(shape_with_harfrust(&hr_b64, "A", &[(b"vert", 1)]), vec![65_800], "GSUB 1.2 SingleSubstFormat3");
    assert_eq!(shape_with_harfrust(&hr_b64, "B", &[(b"salt", 1)]), vec![65_900], "GSUB 1.2 SingleSubstFormat4");
    assert_eq!(shape_with_harfrust(&hr_b64, "\u{845B}\u{E0100}", &[]), vec![65_700], "harfrust cmap 15 IVS");

    // 2. VARC (variable composite + MIVS + ConditionList)
    let varc_bytes = build_varc_font();
    let varc_def = Font::new(varc_bytes.clone(), 0).expect("parse VARC font");
    let varc_bold = varc_def.instance_builder().variations([("wght", 700.0)]).build();
    let p_def = draw_outline(&varc_def, GlyphId::new(2));
    let p_bold = draw_outline(&varc_bold, GlyphId::new(2));
    assert_eq!(p_def.moves, 1, "VARC default has 1 component (condition false): {p_def:?}");
    assert!((p_def.min_x - 100.0).abs() < 1.0 && (p_def.max_x - 250.0).abs() < 1.0);
    assert_eq!(p_bold.moves, 2, "VARC wght=700 activates conditional 2nd component: {p_bold:?}");
    assert!((p_bold.min_x - 400.0).abs() < 1.0 && (p_bold.max_x - 750.0).abs() < 1.0, "VARC MIVS tx delta +300 & 2nd comp at 600: {p_bold:?}");

    // 3. GLYF cubic Bézier outlines
    let cubic_bytes = build_cubic_glyf_font();
    let font_cubic = Font::new(cubic_bytes, 0).expect("parse cubic GLYF font");
    let p_cubic = draw_outline(&font_cubic, GlyphId::new(1));
    assert_eq!(p_cubic.cubics, 1, "GLYF cubic off-curve points emit curve_to: {p_cubic:?}");
    assert_eq!(p_cubic.quads, 0);

    // 4. avar v2 many-to-many axis remapping
    let avar2_bytes = build_avar2_font();
    let font_avar2 = Font::new(avar2_bytes, 0).expect("parse avar2 font");
    let at_def = draw_outline(&font_avar2, GlyphId::new(1));
    let at_wide = draw_outline(
        &font_avar2.instance_builder().variations([("wdth", 200.0)]).build(),
        GlyphId::new(1),
    );
    assert!((at_def.max_x - 400.0).abs() < 1.0, "avar2 default max_x=400: {at_def:?}");
    // wdth=200 maps wght via avar2 +0.5 -> gvar +200*0.5 = +100 -> max_x = 500!
    assert!(
        (at_wide.max_x - 500.0).abs() < 2.0,
        "avar2 many-to-many wdth=200 must drive wght gvar delta (+100 -> 500): {at_wide:?}"
    );

    // 5. FeatureVariations 1.1 (ConditionFormat3 AND + ConditionFormat5 NEGATE + default-location match)
    let fv11_bytes = build_feature_variations_11_font();
    let hr_fv_def = harfrust::Font::new(fv11_bytes, 0).expect("parse FV 1.1 font");
    let hr_fv_bold = hr_fv_def.instance_builder().variations([("wght", 700.0)]).build();
    assert_eq!(
        shape_with_harfrust(&hr_fv_def, "A", &[]),
        vec![2],
        "FV 1.1 default location (wght=400) satisfies NOT([0.5..1.0]) -> GID 2"
    );
    assert_eq!(
        shape_with_harfrust(&hr_fv_bold, "A", &[]),
        vec![1],
        "FV 1.1 wght=700 fails NOT([0.5..1.0]) -> GID 1"
    );

    // 6. TTC 2.1 + DMAP (override + GID-0 fallback)
    let ttc_bytes = build_ttc21_dmap_collection();
    let face0 = Font::new(ttc_bytes.clone(), 0).expect("parse TTC 2.1 face 0");
    let face1 = Font::new(ttc_bytes, 1).expect("parse TTC 2.1 face 1");
    assert_eq!(face0.charmap().map_unicode('A'), Some(GlyphId::new(1)));
    assert_eq!(face0.charmap().map_unicode('B'), Some(GlyphId::new(2)));
    assert_eq!(face1.charmap().map_unicode('A'), Some(GlyphId::new(3)), "DMAP overrides 'A' -> GID 3");
    assert_eq!(face1.charmap().map_unicode('B'), Some(GlyphId::new(2)), "DMAP GID 0 falls back to cmap 'B' -> GID 2");
}

/// Gate 1 empirical probe of `skera 0.10.0` across all 6 synthetic OFF 2026 feature families.
#[test]
fn gate1_skera_0_10_empirical_coverage_probe() {
    let run_skera = |bytes: &[u8], face_idx: u32, cps: &[u32]| -> Result<Vec<u8>, String> {
        let font = skrifa::raw::FontRef::from_index(bytes, face_idx).map_err(|e| format!("FontRef: {e}"))?;
        let mut unicodes = IntSet::empty();
        for &cp in cps {
            unicodes.insert(cp);
        }
        let mut layout_features = IntSet::empty();
        for &tag in skera::DEFAULT_LAYOUT_FEATURES {
            layout_features.insert(tag);
        }
        layout_features.insert(Tag::new(b"salt"));
        let mut gids = IntSet::empty();
        gids.insert(GlyphId::NOTDEF);
        let plan = skera::Plan::new(
            &gids,
            &unicodes,
            &font,
            skera::SubsetFlags::default(),
            &IntSet::empty(),
            &IntSet::all(),
            &layout_features,
            &IntSet::all(),
            &IntSet::all(),
        );
        skera::subset_font(&font, &plan).map_err(|e| format!("skera: {e:?}"))
    };

    // 1. Beyond 64K
    let b64 = build_beyond_64k_font();
    let res_b64 = run_skera(&b64, 0, &['A' as u32, 'B' as u32, 0x845B, 0xE0100]);
    eprintln!("[Gate 1 skera 0.10] 1. Beyond 64K: {:?}", res_b64.as_ref().map(|b| b.len()));
    if let Ok(sub) = &res_b64 {
        let sf = Font::new(sub.clone(), 0).expect("subsetted b64 parses");
        let gid_a = sf.charmap().map_unicode('A');
        let gid_ivs = sf.charmap().map_unicode_variant('\u{845B}', '\u{E0100}');
        let out_a = gid_a.map(|g| draw_outline(&sf, g));
        eprintln!("  -> num_glyphs={}, A={gid_a:?}, IVS={gid_ivs:?}, A_outline={out_a:?}", sf.num_glyphs());
    }

    // 2. VARC
    let varc = build_varc_font();
    let res_varc = run_skera(&varc, 0, &['A' as u32]);
    eprintln!("[Gate 1 skera 0.10] 2. VARC: {:?}", res_varc.as_ref().map(|b| b.len()));
    if let Ok(sub) = &res_varc {
        let has_varc = skrifa::raw::FontRef::new(sub).unwrap().varc().is_ok();
        let sf = Font::new(sub.clone(), 0).expect("subsetted varc parses");
        let gid_a = sf.charmap().map_unicode('A');
        let out_a = gid_a.map(|g| draw_outline(&sf, g));
        eprintln!("  -> has_VARC={has_varc}, num_glyphs={}, A={gid_a:?}, A_outline={out_a:?}", sf.num_glyphs());
    }

    // 3. GLYF cubic
    let cubic = build_cubic_glyf_font();
    let res_cubic = run_skera(&cubic, 0, &['A' as u32]);
    eprintln!("[Gate 1 skera 0.10] 3. GLYF cubic: {:?}", res_cubic.as_ref().map(|b| b.len()));
    if let Ok(sub) = &res_cubic {
        let sf = Font::new(sub.clone(), 0).expect("subsetted cubic parses");
        let gid_a = sf.charmap().map_unicode('A').unwrap();
        let out_a = draw_outline(&sf, gid_a);
        eprintln!("  -> cubics={}, quads={}, lines={}", out_a.cubics, out_a.quads, out_a.lines);
    }

    // 4. avar v2
    let avar2 = build_avar2_font();
    let res_avar2 = run_skera(&avar2, 0, &['A' as u32]);
    eprintln!("[Gate 1 skera 0.10] 4. avar v2: {:?}", res_avar2.as_ref().map(|b| b.len()));
    if let Ok(sub) = &res_avar2 {
        let sf = Font::new(sub.clone(), 0).expect("subsetted avar2 parses");
        let gid_a = sf.charmap().map_unicode('A').unwrap();
        let wide = draw_outline(&sf.instance_builder().variations([("wdth", 200.0)]).build(), gid_a);
        let avar_ver = skrifa::raw::FontRef::new(sub).unwrap().avar().ok().map(|a| a.version());
        eprintln!("  -> avar_ver={avar_ver:?}, wide_max_x={}", wide.max_x);
    }

    // 5. FeatureVariations 1.1
    let fv11 = build_feature_variations_11_font();
    let res_fv11 = run_skera(&fv11, 0, &['A' as u32]);
    eprintln!("[Gate 1 skera 0.10] 5. FeatureVariations 1.1: {:?}", res_fv11.as_ref().map(|b| b.len()));
    if let Ok(sub) = &res_fv11 {
        let hr = harfrust::Font::new(sub.clone(), 0).unwrap();
        let g_def = shape_with_harfrust(&hr, "A", &[]);
        let g_bold = shape_with_harfrust(&hr.instance_builder().variations([("wght", 700.0)]).build(), "A", &[]);
        eprintln!("  -> default_gid={g_def:?}, bold_gid={g_bold:?}, distinct={}", g_def != g_bold);
    }

    // 6. TTC 2.1 + DMAP (face 1)
    let ttc = build_ttc21_dmap_collection();
    let res_dmap = run_skera(&ttc, 1, &['A' as u32, 'B' as u32]);
    eprintln!("[Gate 1 skera 0.10] 6. TTC 2.1 + DMAP (face 1): {:?}", res_dmap.as_ref().map(|b| b.len()));
    if let Ok(sub) = &res_dmap {
        let sf = Font::new(sub.clone(), 0).expect("subsetted dmap parses");
        let has_dmap = skrifa::raw::FontRef::new(sub).unwrap().dmap().is_ok();
        let ga = sf.charmap().map_unicode('A').unwrap();
        let gb = sf.charmap().map_unicode('B').unwrap();
        let oa = draw_outline(&sf, ga);
        let ob = draw_outline(&sf, gb);
        eprintln!("  -> has_DMAP={has_dmap}, A_max_x={} (expect 900), B_max_x={} (expect 500)", oa.max_x, ob.max_x);
    }

    // Also test ibis_font_subsetter::subset wrapper on Beyond 64K & cubic GLYF.
    let set_a: BTreeSet<u32> = ['A' as u32, 'B' as u32].into();
    let wrapper_b64 = ibis_font_subsetter::subset(&b64, &set_a, "Sub B64", "Sub-B64", "Sub-B64-0", ibis_font_subsetter::Hinting::Keep);
    eprintln!("[Gate 1 ibis_font_subsetter::subset] Beyond 64K: {:?}", wrapper_b64.as_ref().map(|b| b.len()));
}

/// Phase 3 regression: verify `ibis_font_subsetter::{subset, subset_face, font_code_points}`
/// supports OFF 2026 tables (`MAXP`/`HHEA`/`HMTX`/`GLYF` cubics/`cmap 15`/`avar2`/`FV 1.1`/`TTC 2.1 + DMAP`)
/// and explicitly rejects `VARC` instead of silently dropping outlines.
#[test]
fn phase3_ibis_font_subsetter_off2026_wrapper() {
    let cps_ab: BTreeSet<u32> = ['A' as u32, 'B' as u32].into();
    let cps_a: BTreeSet<u32> = ['A' as u32].into();

    // 1. Beyond 64K (`MAXP`/`HHEA`/`HMTX`/`GLYF`/`cmap 15`)
    let b64 = build_beyond_64k_font();
    let b64_cps = ibis_font_subsetter::font_code_points(&skrifa::raw::FontRef::new(&b64).unwrap());
    assert!(b64_cps.contains(&('A' as u32)) && b64_cps.contains(&('B' as u32)) && b64_cps.contains(&0x845B));
    let sub_b64_cps: BTreeSet<u32> = ['A' as u32, 'B' as u32, 0x845B].into();
    let sub_b64 = ibis_font_subsetter::subset(
        &b64,
        &sub_b64_cps,
        "ibis B64 base",
        "ibis-B64-base",
        "ibis-B64-base-0",
        ibis_font_subsetter::Hinting::Keep,
    )
    .expect("Beyond 64K font subsets via ibis_font_subsetter::subset");
    let sf_b64 = Font::new(sub_b64, 0).expect("parse subsetted Beyond 64K");
    let gid_a = sf_b64.charmap().map_unicode('A').expect("subsetted 'A'");
    let gid_ivs = sf_b64.charmap().map_unicode_variant('\u{845B}', '\u{E0100}').expect("subsetted cmap 15 IVS");
    assert!(draw_outline(&sf_b64, gid_a).any_pt, "subsetted Beyond 64K 'A' must keep outline");
    assert!(draw_outline(&sf_b64, gid_ivs).any_pt, "subsetted cmap 15 IVS glyph must keep outline");

    // 2. VARC must be rejected explicitly (never silently dropped)
    let varc = build_varc_font();
    let varc_err = ibis_font_subsetter::subset(
        &varc,
        &cps_a,
        "ibis VARC base",
        "ibis-VARC-base",
        "ibis-VARC-base-0",
        ibis_font_subsetter::Hinting::Keep,
    )
    .expect_err("VARC font must fail loudly in ibis_font_subsetter::subset");
    assert!(
        varc_err.to_string().contains("VARC"),
        "VARC error message should mention VARC: {varc_err}"
    );

    // 3. GLYF cubic Bézier outlines preserved
    let cubic = build_cubic_glyf_font();
    let sub_cubic = ibis_font_subsetter::subset(
        &cubic,
        &cps_a,
        "ibis Cubic base",
        "ibis-Cubic-base",
        "ibis-Cubic-base-0",
        ibis_font_subsetter::Hinting::Keep,
    )
    .expect("GLYF cubic subsets cleanly");
    let sf_cubic = Font::new(sub_cubic, 0).expect("parse subsetted cubic");
    let out_cubic = draw_outline(&sf_cubic, sf_cubic.charmap().map_unicode('A').unwrap());
    assert_eq!(out_cubic.cubics, 1, "GLYF cubic curves preserved after subsetting");
    assert_eq!(out_cubic.quads, 0);

    // 4. avar v2 preserved
    let avar2 = build_avar2_font();
    let sub_avar2 = ibis_font_subsetter::subset(
        &avar2,
        &cps_a,
        "ibis Avar2 base",
        "ibis-Avar2-base",
        "ibis-Avar2-base-0",
        ibis_font_subsetter::Hinting::Keep,
    )
    .expect("avar2 subsets cleanly");
    let sf_avar2 = Font::new(sub_avar2, 0).expect("parse subsetted avar2");
    let wide = draw_outline(
        &sf_avar2.instance_builder().variations([("wdth", 200.0)]).build(),
        sf_avar2.charmap().map_unicode('A').unwrap(),
    );
    assert!((wide.max_x - 500.0).abs() < 2.0, "avar2 remapping preserved: {wide:?}");

    // 5. FeatureVariations 1.1 preserved
    let fv11 = build_feature_variations_11_font();
    let sub_fv11 = ibis_font_subsetter::subset(
        &fv11,
        &cps_a,
        "ibis FV11 base",
        "ibis-FV11-base",
        "ibis-FV11-base-0",
        ibis_font_subsetter::Hinting::Keep,
    )
    .expect("FeatureVariations 1.1 subsets cleanly");
    let hr_fv = harfrust::Font::new(sub_fv11, 0).unwrap();
    let g_def = shape_with_harfrust(&hr_fv, "A", &[]);
    let g_bold = shape_with_harfrust(&hr_fv.instance_builder().variations([("wght", 700.0)]).build(), "A", &[]);
    assert_ne!(g_def, g_bold, "FeatureVariations 1.1 substitution difference preserved");

    // 6. TTC 2.1 + DMAP (Face 1 via subset_face + font_code_points)
    let ttc = build_ttc21_dmap_collection();
    let face1_cps = ibis_font_subsetter::font_code_points(&skrifa::raw::FontRef::from_index(&ttc, 1).unwrap());
    assert!(face1_cps.contains(&('A' as u32)) && face1_cps.contains(&('B' as u32)));
    let sub_dmap = ibis_font_subsetter::subset_face(
        &ttc,
        1,
        &cps_ab,
        "ibis DMAP base",
        "ibis-DMAP-base",
        "ibis-DMAP-base-0",
        ibis_font_subsetter::Hinting::Keep,
    )
    .expect("TTC 2.1 + DMAP face 1 subsets via subset_face");
    let sf_dmap = Font::new(sub_dmap, 0).expect("parse subsetted DMAP face");
    let oa = draw_outline(&sf_dmap, sf_dmap.charmap().map_unicode('A').unwrap());
    let ob = draw_outline(&sf_dmap, sf_dmap.charmap().map_unicode('B').unwrap());
    assert!((oa.max_x - 900.0).abs() < 1.0, "DMAP override 'A' preserved (max_x=900): {oa:?}");
    assert!((ob.max_x - 500.0).abs() < 1.0, "DMAP GID-0 fallback 'B' preserved (max_x=500): {ob:?}");
}
