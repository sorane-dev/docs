// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Phase 0 Gate 1 empirical PoC: PDF static 16-bit subset synthesis for ISO/IEC 14496-22:2026.
//!
//! Compares two synthesis strategies converting 24-bit GIDs + OFF 2026 outlines
//! (`MAXP`/`GLYF` cubics/`VARC`/`avar2`/`FeatureVariations` 1.1/`DMAP`) flattened via
//! `skrifa 0.50` into compact 16-bit PDF-embeddable fonts accepted by `krilla 0.8.2`:
//! - **Method A**: Static CFF1 (`CFF ` OTF, lossless cubics + exact quadratic degree elevation)
//! - **Method B**: Static TrueType (`glyf`/`loca` TTF, adaptive cubic-to-quadratic approximation)
//!
//! Round-trip verifies BOTH methods via `krilla 0.8.2` (default, PDF/A-2b, PDF/X-4) and
//! `ibis-pdf` (`interpret_page_scene` for `/ToUnicode` text extraction & vector outline geometry,
//! plus `inspect_pdf_x`).

#![cfg(feature = "form-pdf")]

use std::collections::HashMap;
use std::sync::Arc;

use ibis_pdf::scene::PathCmd;
use ibis_pdf::{DisplayCmd, PdfContainer, PdfXStandard, inspect_pdf_x};
use krilla::configure::{Archival, ConfigurationBuilder};
use krilla::geom::Point as KrillaPoint;
use krilla::text::{Font as KrillaFont, GlyphId as KrillaGlyphId, KrillaGlyph};
use krilla::{Document, SerializeSettings};
use krilla::page::PageSettings;
use skrifa::raw::tables::glyf::CurvePoint;
use skrifa::{DrawMemory, Font, GlyphId, PathSink, ScalerFont};
use write_fonts::tables::avar::{Avar, AxisValueMap, SegmentMaps};
use write_fonts::tables::cmap::{
    Cmap, CmapSubtable, EncodingRecord, NonDefaultUvs24, PlatformId, SequentialMapGroup,
    UvsMapping24, VariationSelector15,
};
use write_fonts::tables::fvar::{AxisInstanceArrays, Fvar, VariationAxisRecord};
use write_fonts::tables::glyf::{Bbox, Contour, GlyfLocaBuilder, Glyph, SimpleGlyph};
use write_fonts::tables::gsub::{
    Gsub, SingleSubst, SingleSubstFormat3, SingleSubstFormat4,
    SubstitutionLookup, SubstitutionLookupList,
};
use write_fonts::tables::gvar::{GlyphDelta, GlyphDeltas, GlyphVariations, Gvar, Tent};
use write_fonts::tables::head::{Flags as HeadFlags, Head, MacStyle};
use write_fonts::tables::hhea::{Hhea, HheaExtended};
use write_fonts::tables::hmtx::{Hmtx, HmtxExtended};
use write_fonts::tables::layout::{
    Condition, ConditionFormat1, CoverageFormat1, CoverageFormat3, CoverageTable, Feature,
    FeatureList, FeatureRecord, LangSys, LookupFlag, Script, ScriptList, ScriptRecord,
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
use write_fonts::types::{F2Dot14, FWord, Fixed, GlyphId16, GlyphId24, Int24, LongDateTime, NameId, Tag, UfWord, Uint24};
use write_fonts::{FontBuilder, dump_table};

// ---------------------------------------------------------------------------
// Synthetic OFF 2026 font builders (pure Rust, zero external fixtures)
// ---------------------------------------------------------------------------

fn rect_glyph(x0: i16, y0: i16, x1: i16, y1: i16) -> SimpleGlyph {
    SimpleGlyph {
        bbox: Bbox { x_min: x0, y_min: y0, x_max: x1, y_max: y1 },
        contours: vec![Contour::from(vec![
            CurvePoint::on_curve(x0, y0),
            CurvePoint::on_curve(x0, y1),
            CurvePoint::on_curve(x1, y1),
            CurvePoint::on_curve(x1, y0),
        ])],
        instructions: Vec::new(),
        overlaps: false,
    }
}

fn cubic_arch_glyph() -> SimpleGlyph {
    // Non-trivial S-shaped / arch cubic contour in GLYF to stress cubic preservation vs quad approx.
    SimpleGlyph {
        bbox: Bbox { x_min: 100, y_min: 0, x_max: 700, y_max: 650 },
        contours: vec![Contour::from(vec![
            CurvePoint::on_curve(100, 0),
            CurvePoint::off_curve_cubic(80, 650),
            CurvePoint::off_curve_cubic(720, 650),
            CurvePoint::on_curve(700, 0),
            CurvePoint::off_curve_cubic(520, 220),
            CurvePoint::off_curve_cubic(280, 220),
        ])],
        instructions: Vec::new(),
        overlaps: false,
    }
}

fn make_head(is_long_loca: bool, upem: u16, bbox: [i16; 4]) -> Head {
    Head {
        font_revision: Fixed::from_f64(1.0),
        checksum_adjustment: 0,
        magic_number: 0x5F0F3CF5,
        flags: HeadFlags::BASELINE_AT_Y_0 | HeadFlags::LSB_AT_X_0,
        units_per_em: upem,
        created: LongDateTime::new(0),
        modified: LongDateTime::new(0),
        x_min: bbox[0],
        y_min: bbox[1],
        x_max: bbox[2],
        y_max: bbox[3],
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

fn make_os2(ascender: i16, descender: i16) -> Os2 {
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
        s_typo_ascender: ascender,
        s_typo_descender: descender,
        s_typo_line_gap: 0,
        us_win_ascent: ascender.max(0) as u16,
        us_win_descent: (-descender).max(0) as u16,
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

fn build_combined_off2026_beyond64k_font() -> Vec<u8> {
    // Combines Beyond 64K (66,000 glyphs), GLYF cubic curve at GID 65_602,
    // cmap 15 IVS at GID 65_700, GSUB 1.2 SingleSubstFormat3/4 at 65_800 / 65_900.
    const NUM_GLYPHS: u32 = 66_000;
    const GID_A: u32 = 65_600;
    const GID_B: u32 = 65_601;
    const GID_CUBIC: u32 = 65_602;
    const GID_IVS: u32 = 65_700;
    const GID_VERT: u32 = 65_800;

    let mut glyf_bytes = Vec::new();
    let mut loca_offsets: Vec<u32> = Vec::with_capacity(NUM_GLYPHS as usize + 1);
    let g_notdef = dump_table(&rect_glyph(50, 0, 450, 700)).unwrap();
    let g_a = dump_table(&rect_glyph(50, 0, 550, 700)).unwrap();
    let g_b = dump_table(&rect_glyph(50, 0, 620, 720)).unwrap();
    let g_cubic = dump_table(&cubic_arch_glyph()).unwrap();
    let g_ivs = dump_table(&rect_glyph(100, 0, 850, 750)).unwrap();
    let g_vert = dump_table(&rect_glyph(150, -100, 450, 850)).unwrap();

    for gid in 0..NUM_GLYPHS {
        loca_offsets.push(glyf_bytes.len() as u32);
        let blob: Option<&[u8]> = match gid {
            0 => Some(&g_notdef),
            GID_A => Some(&g_a),
            GID_B => Some(&g_b),
            GID_CUBIC => Some(&g_cubic),
            GID_IVS => Some(&g_ivs),
            GID_VERT => Some(&g_vert),
            _ => None,
        };
        if let Some(b) = blob {
            glyf_bytes.extend_from_slice(b);
            while glyf_bytes.len() % 4 != 0 {
                glyf_bytes.push(0);
            }
        }
    }
    loca_offsets.push(glyf_bytes.len() as u32);
    let mut loca_bytes = Vec::with_capacity(loca_offsets.len() * 4);
    for off in loca_offsets {
        loca_bytes.extend_from_slice(&off.to_be_bytes());
    }

    let maxp_ext = MaxpExtended {
        num_glyphs: Uint24::new(NUM_GLYPHS),
        max_points: Some(16),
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
    h_metrics[GID_A as usize] = LongMetric::new(650, 50);
    h_metrics[GID_B as usize] = LongMetric::new(720, 50);
    h_metrics[GID_CUBIC as usize] = LongMetric::new(800, 100);
    h_metrics[GID_IVS as usize] = LongMetric::new(950, 100);
    h_metrics[GID_VERT as usize] = LongMetric::new(620, 150);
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
                    Uint24::new(GID_IVS),
                )])),
            )]),
        ),
        EncodingRecord::new(
            PlatformId::Windows,
            10,
            CmapSubtable::format_12(
                0,
                vec![
                    SequentialMapGroup::new(0x0041, 0x0043, GID_A), // 'A'=65600, 'B'=65601, 'C'=65602(cubic)
                    SequentialMapGroup::new(0x845B, 0x845B, GID_A),
                ],
            ),
        ),
    ]);

    let lookup_vert = SubstitutionLookup::Single(write_fonts::tables::layout::Lookup::new(
        LookupFlag::empty(),
        vec![SingleSubst::Format3(SingleSubstFormat3::new(
            CoverageTable::Format3(CoverageFormat3::new(vec![GlyphId24::new(GID_A)])),
            Int24::new(200),
        ))],
    ));
    let lookup_salt = SubstitutionLookup::Single(write_fonts::tables::layout::Lookup::new(
        LookupFlag::empty(),
        vec![SingleSubst::Format4(SingleSubstFormat4::new(
            CoverageTable::Format3(CoverageFormat3::new(vec![GlyphId24::new(GID_B)])),
            vec![GlyphId24::new(GID_CUBIC)],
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
    builder.add_table(&make_head(true, 1000, [0, -200, 1000, 850])).unwrap();
    builder.add_table(&maxp_ext).unwrap();
    builder.add_table(&hhea_ext).unwrap();
    builder.add_table(&hmtx_ext).unwrap();
    builder.add_raw(Tag::new(b"GLYF"), glyf_bytes);
    builder.add_raw(Tag::new(b"LOCA"), loca_bytes);
    builder.add_table(&cmap).unwrap();
    builder.add_table(&gsub).unwrap();
    builder.add_table(&make_os2(800, -200)).unwrap();
    builder.add_table(&Post::new(Fixed::ZERO, FWord::new(-100), FWord::new(50), 0, 0, 0, 0, 0)).unwrap();
    builder.add_table(&make_name("OFF2026 Combined", "OFF2026-Combined")).unwrap();
    builder.build()
}

fn build_varc_and_avar2_font() -> Vec<u8> {
    let mut glyf_builder = GlyfLocaBuilder::new();
    glyf_builder.add_glyph(&rect_glyph(0, 0, 200, 500)).unwrap(); // GID 0
    glyf_builder.add_glyph(&rect_glyph(0, 0, 150, 600)).unwrap(); // GID 1 component (also varied by gvar)
    glyf_builder.add_glyph(&Glyph::Empty).unwrap(); // GID 2 VARC composite ('V')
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

    let mut mivs = MultiItemVariationStoreBuilder::new();
    let region_bold = SparseRegion::new(vec![(
        0,
        F2Dot14::from_f32(0.0),
        F2Dot14::from_f32(1.0),
        F2Dot14::from_f32(1.0),
    )]);
    let tx_var = mivs.add_deltas(vec![(region_bold, vec![250])]).unwrap();
    let varc = Varc::new_from_composite_glyphs(
        CoverageTable::Format1(CoverageFormat1::new(vec![GlyphId16::new(2)])),
        mivs,
        vec![Condition::Format1AxisRange(ConditionFormat1::new(
            0,
            F2Dot14::from_f32(0.4),
            F2Dot14::from_f32(1.0),
        ))],
        vec![VarCompositeGlyph(vec![
            VarComponent {
                reset_unspecified_axes: false,
                gid: GlyphId::new(1),
                condition_index: None,
                axis_values: None,
                axis_values_var_index: None,
                transform: DecomposedTransform { translate_x: Some(50.0), ..Default::default() },
                transform_var_index: Some(VarcVariationIndex::PendingVariationIndex(tx_var)),
            },
            VarComponent {
                reset_unspecified_axes: false,
                gid: GlyphId::new(1),
                condition_index: Some(VarcVariationIndex::VariationIndex(0)),
                axis_values: None,
                axis_values_var_index: None,
                transform: DecomposedTransform { translate_x: Some(550.0), ..Default::default() },
                transform_var_index: None,
            },
        ])],
    );

    // avar2: wdth=200 (1.0) adds +0.5 to wght
    let identity_seg = SegmentMaps::new(vec![
        AxisValueMap::new(F2Dot14::from_f32(-1.0), F2Dot14::from_f32(-1.0)),
        AxisValueMap::new(F2Dot14::from_f32(0.0), F2Dot14::from_f32(0.0)),
        AxisValueMap::new(F2Dot14::from_f32(1.0), F2Dot14::from_f32(1.0)),
    ]);
    let region_wdth = VariationRegion::new(vec![
        RegionAxisCoordinates::new(F2Dot14::from_f32(-1.0), F2Dot14::from_f32(0.0), F2Dot14::from_f32(1.0)),
        RegionAxisCoordinates::new(F2Dot14::from_f32(0.0), F2Dot14::from_f32(1.0), F2Dot14::from_f32(1.0)),
    ]);
    let ivd = ItemVariationData::new(2, 1, vec![0], vec![8192i16.to_be_bytes()[0], 8192i16.to_be_bytes()[1], 0, 0]);
    let avar = Avar {
        axis_segment_maps: vec![identity_seg.clone(), identity_seg],
        axis_index_map: Default::default(),
        var_store: Some(ItemVariationStore::new(VariationRegionList::new(2, vec![region_wdth]), vec![Some(ivd)])).into(),
    };

    // gvar: widen GID 1 at wght=1.0 by +100
    let deltas = vec![
        GlyphDelta::required(0, 0),
        GlyphDelta::required(0, 0),
        GlyphDelta::required(100, 0),
        GlyphDelta::required(100, 0),
        GlyphDelta::required(0, 0),
        GlyphDelta::required(100, 0),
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
            GlyphVariations::new(GlyphId::new(2), Vec::new()),
        ],
        2,
    )
    .unwrap();

    let cmap = Cmap::new(vec![EncodingRecord::new(
        PlatformId::Windows,
        10,
        CmapSubtable::format_12(0, vec![SequentialMapGroup::new(0x56, 0x56, 2)]),
    )]);

    let hhea = Hhea {
        ascender: FWord::new(800),
        descender: FWord::new(-200),
        line_gap: FWord::new(0),
        advance_width_max: UfWord::new(900),
        min_left_side_bearing: FWord::new(0),
        min_right_side_bearing: FWord::new(0),
        x_max_extent: FWord::new(900),
        caret_slope_rise: 1,
        caret_slope_run: 0,
        caret_offset: 0,
        number_of_h_metrics: 3,
    };
    let hmtx = Hmtx { h_metrics: vec![LongMetric::new(800, 0); 3], left_side_bearings: Vec::new() };
    let maxp = Maxp {
        num_glyphs: 3,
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

    let mut builder = FontBuilder::new();
    builder.add_table(&make_head(is_long, 1000, [0, -200, 900, 800])).unwrap();
    builder.add_table(&hhea).unwrap();
    builder.add_table(&hmtx).unwrap();
    builder.add_table(&maxp).unwrap();
    builder.add_table(&glyf).unwrap();
    builder.add_table(&loca).unwrap();
    builder.add_table(&fvar).unwrap();
    builder.add_table(&avar).unwrap();
    builder.add_table(&gvar).unwrap();
    builder.add_table(&varc).unwrap();
    builder.add_table(&cmap).unwrap();
    builder.add_table(&make_os2(800, -200)).unwrap();
    builder.add_table(&Post::new(Fixed::ZERO, FWord::new(-100), FWord::new(50), 0, 0, 0, 0, 0)).unwrap();
    builder.add_table(&make_name("OFF2026 VarcAvar2", "OFF2026-VarcAvar2")).unwrap();
    builder.build()
}

// ---------------------------------------------------------------------------
// Shared outline capture from skrifa 0.50 (unscaled font units)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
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

impl PathSink for OpRecorder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.ops.push(PathOp::Move(x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.ops.push(PathOp::Line(x, y));
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.ops.push(PathOp::Quad(cx0, cy0, x, y));
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.ops.push(PathOp::Cubic(cx0, cy0, cx1, cy1, x, y));
    }
    fn close(&mut self) {
        self.ops.push(PathOp::Close);
    }
}

struct FlattenedGlyph {
    ops: Vec<PathOp>,
    advance: u16,
    lsb: i16,
    bbox: [i16; 4],
}

fn flatten_glyph(font: &Font, scaler: &ScalerFont, gid: GlyphId) -> FlattenedGlyph {
    let mut rec = OpRecorder::default();
    if let Some(outline) = scaler.outline(gid) {
        let _ = outline.draw(DrawMemory::Scratch, &mut rec);
    }
    let advance = font.glyph_metrics().h_advance(gid).round().clamp(0.0, u16::MAX as f32) as u16;
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut push = |x: f32, y: f32| {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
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
    let bbox = if min_x.is_finite() {
        [min_x.floor() as i16, min_y.floor() as i16, max_x.ceil() as i16, max_y.ceil() as i16]
    } else {
        [0, 0, 0, 0]
    };
    FlattenedGlyph { ops: rec.ops, advance, lsb: bbox[0], bbox }
}

// ---------------------------------------------------------------------------
// Method A: Static CFF1 (`CFF ` OTF) subset synthesizer (lossless cubics!)
// ---------------------------------------------------------------------------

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
    // 5-byte fixed-size int encoding (byte 29 + i32 BE) keeps Top DICT size constant.
    out.push(29);
    out.extend_from_slice(&v.to_be_bytes());
}

fn t2_num(out: &mut Vec<u8>, v: f32) {
    let r = v.round();
    if (v - r).abs() < 1e-3 && r >= i16::MIN as f32 && r <= i16::MAX as f32 {
        let iv = r as i32;
        if (-107..=107).contains(&iv) {
            out.push((iv + 139) as u8);
        } else {
            out.push(28);
            out.extend_from_slice(&(iv as i16).to_be_bytes());
        }
    } else {
        // 16.16 fixed point for sub-unit fractional precision (e.g. exact quadratic -> cubic 2/3)
        let fixed = (v * 65536.0).round() as i32;
        out.push(255);
        out.extend_from_slice(&fixed.to_be_bytes());
    }
}

fn encode_type2_charstring(g: &FlattenedGlyph) -> Vec<u8> {
    let mut cs = Vec::new();
    // Emit width relative to nominalWidthX (0) before first stack-clearing operator.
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
    let custom_strings: Vec<Vec<u8>> = (1..glyphs.len()).map(|i| format!("g{i}").into_bytes()).collect();
    let mut charset = Vec::new();
    if glyphs.len() <= 1 {
        charset.push(0u8);
    } else {
        // Format 2: single range starting at SID 391, nLeft = glyphs.len() - 2
        charset.push(2u8);
        charset.extend_from_slice(&391u16.to_be_bytes());
        charset.extend_from_slice(&((glyphs.len() - 2) as u16).to_be_bytes());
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

    let assemble = |charset_off: i32, cs_off: i32, priv_off: i32| -> (Vec<u8>, i32, i32, i32) {
        let mut cff = vec![1u8, 0, 4, 1]; // CFF header
        write_cff_index(&mut cff, &[ps_name.as_bytes().to_vec()]); // Name INDEX
        write_cff_index(&mut cff, &[encode_top_dict(charset_off, cs_off, priv_off)]); // Top DICT INDEX
        write_cff_index(&mut cff, &custom_strings); // String INDEX
        write_cff_index(&mut cff, &[]); // Global Subr INDEX
        let actual_charset = cff.len() as i32;
        cff.extend_from_slice(&charset);
        let actual_cs = cff.len() as i32;
        write_cff_index(&mut cff, &charstrings);
        let actual_priv = cff.len() as i32;
        cff.extend_from_slice(&private_dict);
        (cff, actual_charset, actual_cs, actual_priv)
    };

    let (_, c_off, cs_off, p_off) = assemble(0, 0, 0);
    let (final_cff, c2, cs2, p2) = assemble(c_off, cs_off, p_off);
    assert_eq!((c_off, cs_off, p_off), (c2, cs2, p2), "CFF1 Top DICT offsets stable");
    final_cff
}

/// Method A: Synthesize a static 16-bit CFF1 OpenType (`OTTO`) font from flattened OFF 2026 glyphs.
fn synthesize_method_a_cff1(
    src: &Font,
    used_gids: &[u32],
    ps_name: &str,
) -> (Vec<u8>, HashMap<u32, u16>) {
    let scaler = ScalerFont::unhinted(src.clone(), None);
    let mut gid_map: HashMap<u32, u16> = HashMap::new();
    let mut flattened = Vec::with_capacity(used_gids.len() + 1);
    flattened.push(flatten_glyph(src, &scaler, GlyphId::NOTDEF));
    gid_map.insert(0, 0);
    for &old_gid in used_gids {
        if old_gid == 0 || gid_map.contains_key(&old_gid) {
            continue;
        }
        let new_gid = flattened.len() as u16;
        gid_map.insert(old_gid, new_gid);
        flattened.push(flatten_glyph(src, &scaler, GlyphId::new(old_gid)));
    }

    let font_bbox = flattened.iter().fold([0i16, 0, 0, 0], |acc, g| {
        [acc[0].min(g.bbox[0]), acc[1].min(g.bbox[1]), acc[2].max(g.bbox[2]), acc[3].max(g.bbox[3])]
    });
    let num_glyphs = flattened.len() as u16;
    let m = src.metrics();
    let hhea_line = m.hhea_line.unwrap_or_default();
    let asc = hhea_line.ascender.to_f32().round() as i16;
    let desc = hhea_line.descender.to_f32().round() as i16;
    let max_adv = flattened.iter().map(|g| g.advance).max().unwrap_or(600);

    let cff_bytes = build_cff1_table(ps_name, font_bbox, &flattened);
    let hhea = Hhea {
        ascender: FWord::new(asc),
        descender: FWord::new(desc),
        line_gap: FWord::new(0),
        advance_width_max: UfWord::new(max_adv),
        min_left_side_bearing: FWord::new(font_bbox[0]),
        min_right_side_bearing: FWord::new(0),
        x_max_extent: FWord::new(font_bbox[2]),
        caret_slope_rise: 1,
        caret_slope_run: 0,
        caret_offset: 0,
        number_of_h_metrics: num_glyphs,
    };
    let hmtx = Hmtx {
        h_metrics: flattened.iter().map(|g| LongMetric::new(g.advance, g.lsb)).collect(),
        left_side_bearings: Vec::new(),
    };
    let maxp = Maxp { num_glyphs, ..Default::default() }; // v0.5 for CFF1
    // Minimal BMP PUA cmap mapping so krilla/subsetter sees valid SFNT tables
    let groups: Vec<SequentialMapGroup> = (1..num_glyphs)
        .map(|g| SequentialMapGroup::new(0xE000 + u32::from(g), 0xE000 + u32::from(g), u32::from(g)))
        .collect();
    let cmap = Cmap::new(vec![EncodingRecord::new(
        PlatformId::Windows,
        10,
        CmapSubtable::format_12(0, groups),
    )]);

    let mut builder = FontBuilder::new();
    builder.add_table(&make_head(true, src.units_per_em(), font_bbox)).unwrap();
    builder.add_table(&hhea).unwrap();
    builder.add_table(&hmtx).unwrap();
    builder.add_table(&maxp).unwrap();
    builder.add_table(&cmap).unwrap();
    builder.add_table(&make_os2(asc, desc)).unwrap();
    builder.add_table(&Post::new(Fixed::ZERO, FWord::new(-100), FWord::new(50), 0, 0, 0, 0, 0)).unwrap();
    builder.add_table(&make_name(ps_name, ps_name)).unwrap();
    builder.add_raw(Tag::new(b"CFF "), cff_bytes);
    (builder.build(), gid_map)
}

// ---------------------------------------------------------------------------
// Method B: Static TrueType (`glyf`/`loca` TTF) subset synthesizer (cubic->quad approx)
// ---------------------------------------------------------------------------

fn cubic_to_quads(
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
    tol: f32,
    depth: u8,
    out: &mut Vec<((f32, f32), (f32, f32))>,
) {
    // Error bound between cubic (p0,p1,p2,p3) and midpoint quadratic approximation:
    // d = |(p3 - 3*p2 + 3*p1 - p0)| / (18 * sqrt(3)) ~ 0.032075 * |v|
    let vx = p3.0 - 3.0 * p2.0 + 3.0 * p1.0 - p0.0;
    let vy = p3.1 - 3.0 * p2.1 + 3.0 * p1.1 - p0.1;
    let err = (vx * vx + vy * vy).sqrt() / 31.176914;
    if err <= tol || depth >= 6 {
        let qx = 0.75 * (p1.0 + p2.0) - 0.25 * (p0.0 + p3.0);
        let qy = 0.75 * (p1.1 + p2.1) - 0.25 * (p0.1 + p3.1);
        out.push(((qx, qy), p3));
        return;
    }
    let mid = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
    let p01 = mid(p0, p1);
    let p12 = mid(p1, p2);
    let p23 = mid(p2, p3);
    let p012 = mid(p01, p12);
    let p123 = mid(p12, p23);
    let p0123 = mid(p012, p123);
    cubic_to_quads(p0, p01, p012, p0123, tol, depth + 1, out);
    cubic_to_quads(p0123, p123, p23, p3, tol, depth + 1, out);
}

fn ops_to_ttf_glyph(g: &FlattenedGlyph) -> Glyph {
    let mut contours: Vec<Contour> = Vec::new();
    let mut cur: Vec<CurvePoint> = Vec::new();
    let mut pos = (0.0f32, 0.0f32);
    let flush = |cur: &mut Vec<CurvePoint>, contours: &mut Vec<Contour>| {
        if cur.len() >= 2 {
            // Avoid duplicate end point matching start point in glyf contours
            if cur.len() >= 3 && cur.first() == cur.last() {
                cur.pop();
            }
            contours.push(Contour::from(std::mem::take(cur)));
        } else {
            cur.clear();
        }
    };
    for op in &g.ops {
        match *op {
            PathOp::Move(x, y) => {
                flush(&mut cur, &mut contours);
                cur.push(CurvePoint::on_curve(x.round() as i16, y.round() as i16));
                pos = (x, y);
            }
            PathOp::Line(x, y) => {
                cur.push(CurvePoint::on_curve(x.round() as i16, y.round() as i16));
                pos = (x, y);
            }
            PathOp::Quad(cx, cy, x, y) => {
                cur.push(CurvePoint::off_curve(cx.round() as i16, cy.round() as i16));
                cur.push(CurvePoint::on_curve(x.round() as i16, y.round() as i16));
                pos = (x, y);
            }
            PathOp::Cubic(c1x, c1y, c2x, c2y, x, y) => {
                let mut quads = Vec::new();
                cubic_to_quads(pos, (c1x, c1y), (c2x, c2y), (x, y), 0.5, 0, &mut quads);
                for (q, end) in quads {
                    cur.push(CurvePoint::off_curve(q.0.round() as i16, q.1.round() as i16));
                    cur.push(CurvePoint::on_curve(end.0.round() as i16, end.1.round() as i16));
                }
                pos = (x, y);
            }
            PathOp::Close => flush(&mut cur, &mut contours),
        }
    }
    flush(&mut cur, &mut contours);
    if contours.is_empty() {
        return Glyph::Empty;
    }
    let bbox = Bbox { x_min: g.bbox[0], y_min: g.bbox[1], x_max: g.bbox[2], y_max: g.bbox[3] };
    Glyph::Simple(SimpleGlyph { bbox, contours, instructions: Vec::new(), overlaps: false })
}

/// Method B: Synthesize a static 16-bit TrueType (`glyf`/`loca`) font from flattened OFF 2026 glyphs.
fn synthesize_method_b_ttf(
    src: &Font,
    used_gids: &[u32],
    ps_name: &str,
) -> (Vec<u8>, HashMap<u32, u16>) {
    let scaler = ScalerFont::unhinted(src.clone(), None);
    let mut gid_map: HashMap<u32, u16> = HashMap::new();
    let mut flattened = Vec::with_capacity(used_gids.len() + 1);
    flattened.push(flatten_glyph(src, &scaler, GlyphId::NOTDEF));
    gid_map.insert(0, 0);
    for &old_gid in used_gids {
        if old_gid == 0 || gid_map.contains_key(&old_gid) {
            continue;
        }
        let new_gid = flattened.len() as u16;
        gid_map.insert(old_gid, new_gid);
        flattened.push(flatten_glyph(src, &scaler, GlyphId::new(old_gid)));
    }

    let mut glyf_builder = GlyfLocaBuilder::new();
    let mut max_pts = 0u16;
    let mut max_contours = 0u16;
    for g in &flattened {
        let ttf_g = ops_to_ttf_glyph(g);
        if let Glyph::Simple(ref s) = ttf_g {
            let pts: usize = s.contours.iter().map(|c| c.iter().count()).sum();
            max_pts = max_pts.max(pts as u16);
            max_contours = max_contours.max(s.contours.len() as u16);
        }
        glyf_builder.add_glyph(&ttf_g).unwrap();
    }
    let (glyf, loca, loca_fmt) = glyf_builder.build();
    let is_long = matches!(loca_fmt, write_fonts::tables::loca::LocaFormat::Long);

    let font_bbox = flattened.iter().fold([0i16, 0, 0, 0], |acc, g| {
        [acc[0].min(g.bbox[0]), acc[1].min(g.bbox[1]), acc[2].max(g.bbox[2]), acc[3].max(g.bbox[3])]
    });
    let num_glyphs = flattened.len() as u16;
    let m = src.metrics();
    let hhea_line = m.hhea_line.unwrap_or_default();
    let asc = hhea_line.ascender.to_f32().round() as i16;
    let desc = hhea_line.descender.to_f32().round() as i16;
    let max_adv = flattened.iter().map(|g| g.advance).max().unwrap_or(600);

    let hhea = Hhea {
        ascender: FWord::new(asc),
        descender: FWord::new(desc),
        line_gap: FWord::new(0),
        advance_width_max: UfWord::new(max_adv),
        min_left_side_bearing: FWord::new(font_bbox[0]),
        min_right_side_bearing: FWord::new(0),
        x_max_extent: FWord::new(font_bbox[2]),
        caret_slope_rise: 1,
        caret_slope_run: 0,
        caret_offset: 0,
        number_of_h_metrics: num_glyphs,
    };
    let hmtx = Hmtx {
        h_metrics: flattened.iter().map(|g| LongMetric::new(g.advance, g.lsb)).collect(),
        left_side_bearings: Vec::new(),
    };
    let maxp = Maxp {
        num_glyphs,
        max_points: Some(max_pts.max(4)),
        max_contours: Some(max_contours.max(1)),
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
    let groups: Vec<SequentialMapGroup> = (1..num_glyphs)
        .map(|g| SequentialMapGroup::new(0xE000 + u32::from(g), 0xE000 + u32::from(g), u32::from(g)))
        .collect();
    let cmap = Cmap::new(vec![EncodingRecord::new(
        PlatformId::Windows,
        10,
        CmapSubtable::format_12(0, groups),
    )]);

    let mut builder = FontBuilder::new();
    builder.add_table(&make_head(is_long, src.units_per_em(), font_bbox)).unwrap();
    builder.add_table(&hhea).unwrap();
    builder.add_table(&hmtx).unwrap();
    builder.add_table(&maxp).unwrap();
    builder.add_table(&glyf).unwrap();
    builder.add_table(&loca).unwrap();
    builder.add_table(&cmap).unwrap();
    builder.add_table(&make_os2(asc, desc)).unwrap();
    builder.add_table(&Post::new(Fixed::ZERO, FWord::new(-100), FWord::new(50), 0, 0, 0, 0, 0)).unwrap();
    builder.add_table(&make_name(ps_name, ps_name)).unwrap();
    (builder.build(), gid_map)
}

// ---------------------------------------------------------------------------
// Krilla PDF emission + ibis-pdf round-trip verification
// ---------------------------------------------------------------------------

struct PdfEmitReport {
    font_bytes: usize,
    pdf_bytes: usize,
    pdfa2b_ok: bool,
    pdfx4_errors: Vec<String>,
    extracted_text: String,
    outline_bboxes: Vec<(f32, f32, f32, f32)>,
}

fn emit_and_verify_pdf(
    synth_font_bytes: Vec<u8>,
    entries: &[(u16, f32, &str)], // (new_gid, advance_em, unicode_text)
    font_size: f32,
) -> PdfEmitReport {
    let font_len = synth_font_bytes.len();
    let arc_font = Arc::new(synth_font_bytes);
    let kfont = KrillaFont::new(arc_font.clone().into(), 0).expect("krilla loads synthesized font");

    let build_doc = |pdfa: bool| -> Result<Vec<u8>, String> {
        let settings = if pdfa {
            let configuration = ConfigurationBuilder::new()
                .with_archival_validator(Archival::A2_B)
                .finish()
                .map_err(|e| format!("{e:?}"))?;
            SerializeSettings { configuration, ..Default::default() }
        } else {
            SerializeSettings::default()
        };
        let mut doc = Document::new_with(settings);
        let mut page = doc.start_page_with(PageSettings::from_wh(400.0, 200.0).unwrap());
        let mut surface = page.surface();
        let mut x = 20.0f32;
        for &(gid, adv_em, text) in entries {
            let kg = KrillaGlyph::new(
                KrillaGlyphId::new(u32::from(gid)),
                adv_em,
                0.0,
                0.0,
                0.0,
                0..text.len(),
                None,
            );
            surface.draw_glyphs(KrillaPoint::from_xy(x, 120.0), &[kg], kfont.clone(), text, font_size, false);
            x += adv_em * font_size + 4.0;
        }
        surface.finish();
        page.finish();
        doc.finish().map_err(|e| format!("{e:?}"))
    };

    let pdf_default = build_doc(false).expect("krilla default PDF export");
    let pdfa_res = build_doc(true);
    let pdfa2b_ok = pdfa_res.is_ok();
    if let Err(e) = &pdfa_res {
        eprintln!("  [PDF/A-2b note] {e}");
    }

    let pdfx_report = inspect_pdf_x(&pdf_default, Some(PdfXStandard::X4));
    let pdfx4_errors: Vec<String> = match pdfx_report {
        Ok(r) => r
            .checks
            .into_iter()
            .filter(|i| !i.passed && i.id.contains("font"))
            .map(|i| format!("{}: {}", i.id, i.detail))
            .collect(),
        Err(e) => vec![format!("inspect_pdf_x err: {e}")],
    };

    let mut container = PdfContainer::from_bytes(pdf_default.clone()).expect("parse emitted PDF");
    let scene = ibis_pdf::interpret::interpret_page_scene(&mut container, 0).expect("interpret page 0");
    let extracted_text: String = scene.text_index.chars.iter().map(|c| c.ch).collect();
    let mut outline_bboxes = Vec::new();
    for cmd in &scene.display_list {
        if let DisplayCmd::DrawPath { commands, .. } = cmd {
            let (mut x0, mut y0, mut x1, mut y1) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
            let mut add = |x: f32, y: f32| {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            };
            let (mut px, mut py) = (0.0f32, 0.0f32);
            for pcmd in commands {
                match *pcmd {
                    PathCmd::MoveTo(x, y) | PathCmd::LineTo(x, y) => {
                        add(x, y);
                        px = x;
                        py = y;
                    }
                    PathCmd::QuadTo(cx, cy, x, y) => {
                        for k in 1..=16 {
                            let t = k as f32 / 16.0;
                            let u = 1.0 - t;
                            let qx = u * u * px + 2.0 * u * t * cx + t * t * x;
                            let qy = u * u * py + 2.0 * u * t * cy + t * t * y;
                            add(qx, qy);
                        }
                        px = x;
                        py = y;
                    }
                    PathCmd::CubicTo(c0x, c0y, c1x, c1y, x, y) => {
                        for k in 1..=16 {
                            let t = k as f32 / 16.0;
                            let u = 1.0 - t;
                            let bx = u * u * u * px
                                + 3.0 * u * u * t * c0x
                                + 3.0 * u * t * t * c1x
                                + t * t * t * x;
                            let by = u * u * u * py
                                + 3.0 * u * u * t * c0y
                                + 3.0 * u * t * t * c1y
                                + t * t * t * y;
                            add(bx, by);
                        }
                        px = x;
                        py = y;
                    }
                    PathCmd::Close => {}
                }
            }
            if x0.is_finite() {
                outline_bboxes.push((x1 - x0, y1 - y0, x0, y0));
            }
        }
    }

    PdfEmitReport {
        font_bytes: font_len,
        pdf_bytes: pdf_default.len(),
        pdfa2b_ok,
        pdfx4_errors,
        extracted_text,
        outline_bboxes,
    }
}

#[test]
fn gate1_pdf_static_16bit_subset_synthesis_method_a_vs_method_b() {
    // 1. Beyond 64K + GLYF cubic + cmap 15 IVS + GSUB 1.2 vert
    let b64_bytes = build_combined_off2026_beyond64k_font();
    let b64_font = Font::new(b64_bytes, 0).expect("parse combined OFF 2026 font");
    let used_b64 = [65_600u32, 65_602, 65_700, 65_800]; // 'A', 'C'(cubic), '葛\u{E0100}'(IVS), 'A'(vert)
    let labels = ["A", "C", "\u{845B}\u{E0100}", "A"];

    let (cff_bytes, cff_map) = synthesize_method_a_cff1(&b64_font, &used_b64, "OFF2026-MethodA");
    let (ttf_bytes, ttf_map) = synthesize_method_b_ttf(&b64_font, &used_b64, "OFF2026-MethodB");

    let build_entries = |map: &HashMap<u32, u16>| -> Vec<(u16, f32, &str)> {
        used_b64
            .iter()
            .zip(labels.iter())
            .map(|(&gid, &text)| {
                let adv = b64_font.glyph_metrics().h_advance(GlyphId::new(gid)) / f32::from(b64_font.units_per_em());
                (map[&gid], adv, text)
            })
            .collect()
    };

    let rep_a = emit_and_verify_pdf(cff_bytes, &build_entries(&cff_map), 24.0);
    let rep_b = emit_and_verify_pdf(ttf_bytes, &build_entries(&ttf_map), 24.0);

    eprintln!(
        "[Gate 1 PDF Beyond64K+Cubic+IVS]\n  Method A (CFF1): font={}B, pdf={}B, PDF/A-2b={}, font_pdfx4_errs={:?}, outlines={}, text={:?}\n  Method B (TTF):  font={}B, pdf={}B, PDF/A-2b={}, font_pdfx4_errs={:?}, outlines={}, text={:?}",
        rep_a.font_bytes, rep_a.pdf_bytes, rep_a.pdfa2b_ok, rep_a.pdfx4_errors, rep_a.outline_bboxes.len(), rep_a.extracted_text,
        rep_b.font_bytes, rep_b.pdf_bytes, rep_b.pdfa2b_ok, rep_b.pdfx4_errors, rep_b.outline_bboxes.len(), rep_b.extracted_text,
    );

    // Verify /ToUnicode round-trip for BOTH methods (including GID > 65,535 and IVS!)
    for (name, rep) in [("Method A (CFF1)", &rep_a), ("Method B (TTF)", &rep_b)] {
        assert!(rep.extracted_text.contains('A'), "{name}: missing 'A' in {:?}", rep.extracted_text);
        assert!(rep.extracted_text.contains('C'), "{name}: missing 'C' (cubic GLYF) in {:?}", rep.extracted_text);
        assert!(
            rep.extracted_text.contains("\u{845B}\u{E0100}"),
            "{name}: missing cmap 15 IVS U+845B+U+E0100 in {:?}",
            rep.extracted_text
        );
        assert_eq!(rep.outline_bboxes.len(), 4, "{name}: all 4 glyphs rendered as vector outlines");
        assert!(rep.pdfa2b_ok, "{name}: must pass krilla PDF/A-2b validation");
        assert!(rep.pdfx4_errors.is_empty(), "{name}: PDF/X-4 font checks failed: {:?}", rep.pdfx4_errors);
    }

    // Compare rendered glyph widths/heights between Method A and Method B (should agree within <0.25pt at 24pt)
    for (i, (a, b)) in rep_a.outline_bboxes.iter().zip(rep_b.outline_bboxes.iter()).enumerate() {
        let dw = (a.0 - b.0).abs();
        let dh = (a.1 - b.1).abs();
        eprintln!("  glyph[{i}] bbox_wh A=({:.2},{:.2}) vs B=({:.2},{:.2}) delta=({dw:.3},{dh:.3})", a.0, a.1, b.0, b.1);
        assert!(dw < 0.5 && dh < 0.5, "glyph[{i}] geometry mismatch between A and B: {a:?} vs {b:?}");
    }

    // 2. VARC + avar2 flattened at non-default location (`wdth=200` drives `wght` +0.5 -> activates conditional 2nd VARC component!)
    let varc_bytes = build_varc_and_avar2_font();
    let varc_base = Font::new(varc_bytes, 0).expect("parse VARC+avar2 font");
    let varc_wide = varc_base.instance_builder().variations([("wdth", 200.0)]).build();

    let (va_cff, va_cff_map) = synthesize_method_a_cff1(&varc_wide, &[2], "OFF2026-VarcA");
    let (va_ttf, va_ttf_map) = synthesize_method_b_ttf(&varc_wide, &[2], "OFF2026-VarcB");

    let rep_va = emit_and_verify_pdf(va_cff, &[(va_cff_map[&2], 0.8, "V")], 24.0);
    let rep_vb = emit_and_verify_pdf(va_ttf, &[(va_ttf_map[&2], 0.8, "V")], 24.0);
    eprintln!(
        "[Gate 1 PDF VARC+avar2@wdth=200]\n  Method A (CFF1): font={}B, pdf={}B, PDF/A-2b={}, bbox={:?}, text={:?}\n  Method B (TTF):  font={}B, pdf={}B, PDF/A-2b={}, bbox={:?}, text={:?}",
        rep_va.font_bytes, rep_va.pdf_bytes, rep_va.pdfa2b_ok, rep_va.outline_bboxes, rep_va.extracted_text,
        rep_vb.font_bytes, rep_vb.pdf_bytes, rep_vb.pdfa2b_ok, rep_vb.outline_bboxes, rep_vb.extracted_text,
    );
    for (name, rep) in [("VARC Method A", &rep_va), ("VARC Method B", &rep_vb)] {
        assert!(rep.extracted_text.contains('V'), "{name}: missing 'V' in {:?}", rep.extracted_text);
        assert!(rep.pdfa2b_ok, "{name}: PDF/A-2b failed");
        assert_eq!(rep.outline_bboxes.len(), 1);
        // At wdth=200 -> avar2 wght=0.5 -> comp1 at x=50+125=175..375, comp2 (cond >= 0.4) at x=550..750 -> total width 575 units = 13.8pt at 24pt!
        assert!(
            rep.outline_bboxes[0].0 > 12.0,
            "{name}: flattened VARC+avar2 width should reflect both components (>12pt), got {:?}",
            rep.outline_bboxes[0]
        );
    }
}

/// Phase 3 / Gate 4 verification: exercises the production `ibis_formats::pdf_font_synth`
/// module (zero external font-writer dependencies) across Beyond 64K + GLYF cubic + cmap 15 IVS
/// and VARC + avar2 (non-default variation coordinates), verifying krilla 0.8.2 PDF/A-2b,
/// PDF/X-4, `/ToUnicode` extraction, and outline geometry round-trip via `ibis-pdf`.
#[test]
fn phase3_production_pdf_font_synth_gate4() {
    use ibis_formats::pdf_font_synth::{
        requires_static_cff1_synthesis, synthesize_krilla_cff1_subsets,
        synthesize_static_cff1_subsets,
    };

    // 1. Beyond 64K + GLYF cubic + cmap 15 IVS + GSUB 1.2
    let b64_bytes = build_combined_off2026_beyond64k_font();
    let used_b64 = [65_600u32, 65_602, 65_700, 65_800];
    let labels = ["A", "C", "\u{845B}\u{E0100}", "A"];

    assert!(
        requires_static_cff1_synthesis(&b64_bytes, 0, &used_b64),
        "Beyond 64K / MAXP / GLYF font must trigger static CFF1 synthesis"
    );

    let synth = synthesize_static_cff1_subsets(&b64_bytes, 0, &[], &used_b64)
        .expect("production synthesize_static_cff1_subsets succeeds on Beyond 64K");
    assert_eq!(synth.chunks.len(), 1);
    assert!(
        !requires_static_cff1_synthesis(&synth.chunks[0], 0, &[1, 2, 3, 4]),
        "synthesized 16-bit CFF1 OTF chunk must itself NOT require re-synthesis"
    );

    // Verify krilla wrapper also builds ready-to-embed Font objects.
    let (krilla_fonts, krilla_remap) =
        synthesize_krilla_cff1_subsets(&b64_bytes, 0, &[], &used_b64)
            .expect("production synthesize_krilla_cff1_subsets succeeds");
    assert_eq!(krilla_fonts.len(), 1);
    assert_eq!(krilla_remap, synth.remap);

    let b64_font = Font::new(b64_bytes, 0).expect("parse Beyond 64K font");
    let entries: Vec<(u16, f32, &str)> = used_b64
        .iter()
        .zip(labels.iter())
        .map(|(&gid, &text)| {
            let (chunk_idx, new_gid) = synth.remap[&gid];
            assert_eq!(chunk_idx, 0);
            let adv = b64_font.glyph_metrics().h_advance(GlyphId::new(gid))
                / f32::from(b64_font.units_per_em());
            (new_gid, adv, text)
        })
        .collect();

    let rep = emit_and_verify_pdf(synth.chunks[0].clone(), &entries, 24.0);
    eprintln!(
        "[Gate 4 Production pdf_font_synth Beyond64K+Cubic+IVS] font={}B, pdf={}B, PDF/A-2b={}, pdfx4_errs={:?}, outlines={}, text={:?}",
        rep.font_bytes, rep.pdf_bytes, rep.pdfa2b_ok, rep.pdfx4_errors, rep.outline_bboxes.len(), rep.extracted_text
    );
    assert!(rep.extracted_text.contains('A'), "missing 'A' in {:?}", rep.extracted_text);
    assert!(rep.extracted_text.contains('C'), "missing cubic 'C' in {:?}", rep.extracted_text);
    assert!(
        rep.extracted_text.contains("\u{845B}\u{E0100}"),
        "missing cmap 15 IVS U+845B+U+E0100 in {:?}",
        rep.extracted_text
    );
    assert_eq!(rep.outline_bboxes.len(), 4);
    assert!(rep.pdfa2b_ok, "production CFF1 subset must pass krilla PDF/A-2b");
    assert!(rep.pdfx4_errors.is_empty(), "production CFF1 subset PDF/X-4 errors: {:?}", rep.pdfx4_errors);

    // 2. VARC + avar2 evaluated at non-default variation (`wdth=200` -> `wght` +0.5 -> 2nd conditional component)
    let varc_bytes = build_varc_and_avar2_font();
    assert!(
        requires_static_cff1_synthesis(&varc_bytes, 0, &[2]),
        "VARC + avar2 font must trigger static CFF1 synthesis"
    );

    let varc_def = synthesize_static_cff1_subsets(&varc_bytes, 0, &[], &[2])
        .expect("production synth VARC default");
    let varc_wide = synthesize_static_cff1_subsets(&varc_bytes, 0, &[(*b"wdth", 200.0)], &[2])
        .expect("production synth VARC+avar2 at wdth=200");

    let rep_def = emit_and_verify_pdf(varc_def.chunks[0].clone(), &[(varc_def.remap[&2].1, 0.8, "V")], 24.0);
    let rep_wide = emit_and_verify_pdf(varc_wide.chunks[0].clone(), &[(varc_wide.remap[&2].1, 0.8, "V")], 24.0);
    eprintln!(
        "[Gate 4 Production pdf_font_synth VARC+avar2] default_w={:.2}pt, wdth200_w={:.2}pt, PDF/A-2b={}, pdfx4_errs={:?}",
        rep_def.outline_bboxes[0].0, rep_wide.outline_bboxes[0].0, rep_wide.pdfa2b_ok, rep_wide.pdfx4_errors
    );
    assert!(rep_def.pdfa2b_ok && rep_wide.pdfa2b_ok);
    assert!(rep_def.pdfx4_errors.is_empty() && rep_wide.pdfx4_errors.is_empty());
    assert!(rep_wide.extracted_text.contains('V'));
    assert!(
        rep_def.outline_bboxes[0].0 < 6.0 && rep_wide.outline_bboxes[0].0 > 12.0,
        "VARC+avar2 wdth=200 must activate 2nd component (>12pt vs <6pt default): def={:?} wide={:?}",
        rep_def.outline_bboxes[0],
        rep_wide.outline_bboxes[0]
    );

    // 3. Also verify a standard 16-bit TrueType font does NOT trigger static CFF1 synthesis
    let plex_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../ibis-office-app/fonts/IBMPlexSans-Regular.ttf");
    if let Ok(plex_bytes) = std::fs::read(plex_path) {
        assert!(
            !requires_static_cff1_synthesis(&plex_bytes, 0, &[1, 2, 3]),
            "Standard 16-bit TTF (IBMPlexSans-Regular.ttf) should stay on fast native krilla path"
        );
    }
}
