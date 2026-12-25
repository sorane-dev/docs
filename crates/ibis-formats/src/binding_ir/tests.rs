// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::BTreeMap;
use std::sync::Arc;

use ibis_doc_model::sheet::{
    CellKind, CellRange, CellValue, Sheet, SheetCell, SheetState, Workbook, WorkbookSheet,
};
use ibis_doc_model::sheet_calc::sheet_of_slide;
use ibis_doc_model::{Document, EmuRect, Presentation, Shape, ShapeId, ShapeKind, Slide, SlideId};
use serde_json::{Value, json};

use crate::form_assist::{parse_a1_cell, parse_form_mapping_markdown};

use super::*;

const EMPLOYMENT_MAPPING_JSON: &[u8] =
    include_bytes!("../../../../scripts/employment-schema/mapping.json");
const ETAX_LIFE_XML: &[u8] =
    include_bytes!("../../../../test/fixtures/structured-preview/etax/life-insurance.xml");
const ETAX_LIFE_VIEW_JSON: &[u8] =
    include_bytes!("../../../../test/fixtures/structured-preview/etax/life-insurance.view.json");
const ETAX_QUAKE_VIEW_JSON: &[u8] = include_bytes!(
    "../../../../test/fixtures/structured-preview/etax/earthquake-insurance.view.json"
);
const TRAINING_FORM_YAML: &str =
    include_str!("../../../../test/fixtures/docx-form/training-completion/form.yaml");

fn make_text_cell(a1: &str, text: &str) -> SheetCell {
    let (row, column) = parse_a1_cell(a1).expect("valid A1");
    SheetCell {
        row,
        column,
        value: CellValue::Text(text.to_string()),
        text: text.to_string(),
        kind: CellKind::Text,
        formula: None,
        style: 0,
        phonetic: None,
        runs: None,
    }
}

fn make_sheet_presentation(name: &str, sheet: Sheet) -> (Presentation, SlideId) {
    let slide_id = SlideId(1);
    let mut slide = Slide::new(slide_id);
    slide.name = Some(name.into());
    slide.shapes.push(Shape::new(
        ShapeId(1),
        EmuRect::default(),
        ShapeKind::Sheet(Arc::new(sheet)),
    ));
    let workbook = Workbook {
        sheets: vec![WorkbookSheet {
            name: name.into(),
            state: SheetState::Visible,
            slide: Some(slide_id),
            hidden: None,
            hidden_shapes: Vec::new(),
            other: false,
        }],
        ..Workbook::default()
    };
    let mut pres = Presentation::default();
    pres.slides = vec![slide];
    pres.workbook = Some(Arc::new(workbook));
    (pres, slide_id)
}

fn blank_employment_presentation() -> (Presentation, SlideId) {
    let mut sheet = Sheet::default();
    // Simulate merged employer name cell Z4:AG4 (row 3, col 25..=32)
    let (z4_r, z4_c) = parse_a1_cell("Z4").unwrap();
    sheet.merges.push(CellRange {
        first_row: z4_r,
        first_column: z4_c,
        last_row: z4_r,
        last_column: z4_c + 7,
    });
    // Pre-fill unchecked marks like the official CFA template.
    for addr in ["I23", "L23", "Q23", "M31", "P31", "M32", "P32"] {
        sheet.cells.push(make_text_cell(addr, "□"));
    }
    // Pre-fill No.19 Parent Section (inside excluded B51:AK56) to prove boundary isolation.
    sheet.cells.push(make_text_cell("B51", "架空 児童太郎"));
    make_sheet_presentation("標準的な様式", sheet)
}

#[test]
fn binding_xlsx_does_not_resolve_a_sheet_qualified_cell_on_the_active_sheet() {
    let mut sheet = Sheet::default();
    sheet.cells.push(make_text_cell("Z4", "表面の入力値"));
    let (presentation, slide) = make_sheet_presentation("標準的な様式", sheet);
    let mut spec = from_employment_mapping_json(EMPLOYMENT_MAPPING_JSON).unwrap();
    spec.nodes.retain(
        |node| matches!(node, BindingNode::Field(field) if field.path == "employer_name"),
    );
    let BindingNode::Field(field) = &mut spec.nodes[0] else {
        unreachable!();
    };
    field.anchors = vec![Anchor::XlsxCell("'Another sheet'!Z4".into())];
    let payload = DocumentPayload {
        spec_id: spec.id.clone(),
        data: json!({ "employer_name": "架空事業所" }),
        provenance: BTreeMap::new(),
        diagnostics: vec![],
    };

    let plan = plan_apply_sheet(&presentation, slide, &spec, &payload);
    assert!(plan.has_blocking_diagnostics());
    assert_eq!(plan.fields[0].status, FieldPlanStatus::InvalidValue);
    assert!(
        extract_sheet(&presentation, slide, "fixture", "", &spec).data["employer_name"].is_null()
    );
}

// ---------------------------------------------------------------------------
// Benchmark A (Case 2): Employment Certificate XLSX Bidirectional Roundtrip
// ---------------------------------------------------------------------------

#[test]
fn benchmark_a_employment_certificate_schema_and_bidirectional_roundtrip() {
    let spec = from_employment_mapping_json(EMPLOYMENT_MAPPING_JSON)
        .expect("compiles scripts/employment-schema/mapping.json");
    assert_eq!(spec.format, DocumentFormat::Xlsx);
    assert_eq!(spec.capability, Capability::ReadWrite);
    assert_eq!(spec.boundaries.excluded.len(), 1);

    // 1. Verify Draft 2020-12 JSON Schema generation from the same BindingSpec.
    let schema = to_json_schema(&spec);
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    let variants = schema["oneOf"].as_array().expect("oneOf variants");
    assert_eq!(variants.len(), 2);
    let fixed_variant = variants
        .iter()
        .find(|v| v["properties"]["work_schedule"]["properties"]["kind"]["const"] == "fixed")
        .expect("fixed schedule variant");
    assert_eq!(
        fixed_variant["properties"]["certification_date"]["format"],
        "date"
    );
    assert_eq!(
        fixed_variant["properties"]["work_schedule"]["properties"]["total"]["properties"]["minutes"]["maximum"],
        59
    );
    assert_eq!(
        fixed_variant["properties"]["work_schedule"]["properties"]["days_per_week"]["maximum"],
        7
    );

    // 2. Fixed-schedule Write -> Apply (1-Undo) -> Read roundtrip.
    let fixed_input = json!({
        "employer_name": "架空製作所株式会社",
        "employee_name": "架空 花子",
        "certification_date": "2026-09-10",
        "employment_type": "employee",
        "work_schedule": {
            "kind": "fixed",
            "total": {
                "unit": "month",
                "hours": 180,
                "minutes": 0,
                "break_minutes": 1200
            },
            "days_per_month": 20,
            "days_per_week": 5
        }
    });
    let fixed_payload = DocumentPayload {
        spec_id: spec.id.clone(),
        data: fixed_input.clone(),
        provenance: BTreeMap::new(),
        diagnostics: Vec::new(),
    };

    let (pres, slide_id) = blank_employment_presentation();
    let plan = plan_apply_sheet(&pres, slide_id, &spec, &fixed_payload);
    assert!(
        !plan.has_blocking_diagnostics(),
        "unexpected diagnostics: {:?}",
        plan.diagnostics
    );
    assert!(!plan.preview_id.is_empty());

    let (cmd, applied) =
        build_sheet_apply_command(&pres, slide_id, &spec, &plan, None, false).unwrap();
    assert!(applied >= 9);

    let mut doc = Document::new(pres);
    doc.execute(vec![cmd]).expect("1-Undo apply succeeds");

    // Re-extract using the EXACT SAME BindingSpec.
    let extracted = extract_sheet(
        doc.presentation(),
        slide_id,
        "employment-fixed.xlsx",
        "sha256-fixed",
        &spec,
    );
    assert!(
        extracted.is_valid(),
        "extract diagnostics: {:?}",
        extracted.diagnostics
    );
    assert_eq!(extracted.data, fixed_input);
    assert_eq!(
        extracted.provenance["certification_date"].anchor,
        "AA3/AF3/AI3"
    );
    assert_eq!(extracted.provenance["employer_name"].anchor, "Z4");
    // Excluded B51 parent section must not leak into extracted JSON.
    assert!(!extracted.data.to_string().contains("架空 児童太郎"));

    // 3. Variable-schedule Write -> Read roundtrip.
    let variable_input = json!({
        "employer_name": "架空カフェ合同会社",
        "employee_name": "架空 次郎",
        "certification_date": "2026-09-15",
        "employment_type": "part_time",
        "work_schedule": {
            "kind": "variable",
            "total": {
                "unit": "month",
                "hours": 96,
                "minutes": 30,
                "break_minutes": 480
            },
            "days": {
                "unit": "week",
                "count": 4
            }
        }
    });
    let variable_payload = DocumentPayload {
        spec_id: spec.id.clone(),
        data: variable_input.clone(),
        provenance: BTreeMap::new(),
        diagnostics: Vec::new(),
    };
    let (pres_v, slide_v) = blank_employment_presentation();
    let plan_v = plan_apply_sheet(&pres_v, slide_v, &spec, &variable_payload);
    assert!(
        !plan_v.has_blocking_diagnostics(),
        "variable diagnostics: {:?}",
        plan_v.diagnostics
    );
    let (cmd_v, _) =
        build_sheet_apply_command(&pres_v, slide_v, &spec, &plan_v, None, false).unwrap();
    let mut doc_v = Document::new(pres_v);
    doc_v.execute(vec![cmd_v]).unwrap();

    let extracted_v = extract_sheet(
        doc_v.presentation(),
        slide_v,
        "employment-variable.xlsx",
        "sha256-var",
        &spec,
    );
    assert!(
        extracted_v.is_valid(),
        "variable extract diagnostics: {:?}",
        extracted_v.diagnostics
    );
    assert_eq!(extracted_v.data, variable_input);
}

#[test]
fn benchmark_a_flags_unsupported_option_ambiguous_schedule_and_stale_preview() {
    let spec = from_employment_mapping_json(EMPLOYMENT_MAPPING_JSON).unwrap();

    // Unsupported option (Q23 = "☑") must produce UnsupportedOption instead of silently passing.
    let (mut pres, slide_id) = blank_employment_presentation();
    {
        let mut sheet: Sheet = (**sheet_of_slide(&pres.slides[0]).unwrap()).clone();
        sheet.cells.push(make_text_cell("Z4", "架空社"));
        sheet.cells.push(make_text_cell("I19", "架空 太郎"));
        sheet.cells.push(make_text_cell("AA3", "2026"));
        sheet.cells.push(make_text_cell("AF3", "9"));
        sheet.cells.push(make_text_cell("AI3", "1"));
        sheet.cells.retain(|c| parse_a1_cell("Q23") != Some((c.row, c.column)));
        sheet.cells.push(make_text_cell("Q23", "☑"));
        // Also fill BOTH fixed (W25) and variable (S31) to trigger AmbiguousBranch.
        sheet.cells.push(make_text_cell("W25", "160"));
        sheet.cells.push(make_text_cell("S31", "80"));
        pres.slides[0].shapes[0].kind = ShapeKind::Sheet(Arc::new(sheet));
    }
    let extracted = extract_sheet(&pres, slide_id, "ambiguous.xlsx", "sha-amb", &spec);
    assert!(
        extracted
            .diagnostics
            .iter()
            .any(|d| d.kind == DiagnosticKind::UnsupportedOption),
        "expected UnsupportedOption, got {:?}",
        extracted.diagnostics
    );
    assert!(
        extracted.diagnostics.iter().any(|d| matches!(
            &d.kind,
            DiagnosticKind::AmbiguousBranch { filled } if filled.len() == 2
        )),
        "expected AmbiguousBranch with 2 branches, got {:?}",
        extracted.diagnostics
    );

    // Stale preview_id check: mutating sheet after planning must reject apply.
    let (mut pres2, slide2) = blank_employment_presentation();
    let payload = DocumentPayload {
        spec_id: spec.id.clone(),
        data: json!({
            "employer_name": "架空社",
            "employee_name": "架空 太郎",
            "certification_date": "2026-09-01",
            "employment_type": "employee",
            "work_schedule": {
                "kind": "fixed",
                "total": { "unit": "month", "hours": 160, "minutes": 0, "break_minutes": 1000 },
                "days_per_month": 20,
                "days_per_week": 5
            }
        }),
        provenance: BTreeMap::new(),
        diagnostics: Vec::new(),
    };
    let plan = plan_apply_sheet(&pres2, slide2, &spec, &payload);
    {
        let mut sheet: Sheet = (**sheet_of_slide(&pres2.slides[0]).unwrap()).clone();
        sheet.cells.push(make_text_cell("A1", "tampered after preview"));
        pres2.slides[0].shapes[0].kind = ShapeKind::Sheet(Arc::new(sheet));
    }
    let err = build_sheet_apply_command(&pres2, slide2, &spec, &plan, None, false)
        .expect_err("stale preview_id must be rejected");
    assert!(err.contains("Worksheet changed since preview"));
}

// ---------------------------------------------------------------------------
// Benchmark B (Case 1): e-Tax XML (TEG800 + TEG810) -> NTA Deduction Form XLSX
// ---------------------------------------------------------------------------

fn life_insurance_tax_spec() -> BindingSpec {
    let mut namespaces = BTreeMap::new();
    namespaces.insert(
        "g".into(),
        "http://xml.e-tax.nta.go.jp/XSD/general".into(),
    );
    let mut attributes = BTreeMap::new();
    attributes.insert("VR".into(), "1.1".into());
    let mut category_map = BTreeMap::new();
    category_map.insert("1".into(), "general_life".into());
    category_map.insert("2".into(), "care_medical".into());
    category_map.insert("3".into(), "annuity".into());

    BindingSpec {
        id: "etax-teg800-life".into(),
        version: "1.1".into(),
        title: "生命保険料控除証明書 (TEG800)".into(),
        format: DocumentFormat::Xml,
        capability: Capability::ReadOnly,
        matcher: DocumentMatcher {
            xml_root: Some(XmlRootMatcher {
                namespace: "http://xml.e-tax.nta.go.jp/XSD/kyotsu".into(),
                name: "TEG800".into(),
                attributes,
                elements: Vec::new(),
            }),
            xml_namespaces: namespaces,
            ..DocumentMatcher::default()
        },
        boundaries: BoundaryRules::default(),
        nodes: vec![
            BindingNode::Field(FieldBinding {
                path: "policyholder_name".into(),
                label: "契約者名".into(),
                anchors: vec![Anchor::XmlPath(vec!["WCD00000".into()])],
                codec: Codec::Text {
                    preserve_leading_zeros: false,
                },
                owner: Some("insurer".into()),
                constraints: Constraints {
                    required: true,
                    ..Constraints::default()
                },
                unsupported_anchors: Vec::new(),
            }),
            BindingNode::Group(GroupBinding {
                path: "contracts".into(),
                label: "生命保険控除明細".into(),
                container: Anchor::XmlPath(vec!["WCE00000".into()]),
                children: vec![
                    BindingNode::Field(FieldBinding {
                        path: "category".into(),
                        label: "保険区分".into(),
                        anchors: vec![Anchor::XmlPath(vec![
                            "WCE00030".into(),
                            "kubun_CD".into(),
                        ])],
                        codec: Codec::CodeMap {
                            map: category_map,
                            fallback_raw: false,
                        },
                        owner: Some("insurer".into()),
                        constraints: Constraints {
                            required: true,
                            ..Constraints::default()
                        },
                        unsupported_anchors: Vec::new(),
                    }),
                    BindingNode::Field(FieldBinding {
                        path: "policy_number".into(),
                        label: "証券番号".into(),
                        anchors: vec![Anchor::XmlPath(vec!["WCE00040".into()])],
                        codec: Codec::Text {
                            preserve_leading_zeros: true,
                        },
                        owner: Some("insurer".into()),
                        constraints: Constraints {
                            required: true,
                            ..Constraints::default()
                        },
                        unsupported_anchors: Vec::new(),
                    }),
                    BindingNode::Field(FieldBinding {
                        path: "product_name".into(),
                        label: "保険等の種類".into(),
                        anchors: vec![Anchor::XmlPath(vec!["WCE00050".into()])],
                        codec: Codec::Text {
                            preserve_leading_zeros: false,
                        },
                        owner: Some("insurer".into()),
                        constraints: Constraints {
                            required: true,
                            ..Constraints::default()
                        },
                        unsupported_anchors: Vec::new(),
                    }),
                    BindingNode::Field(FieldBinding {
                        path: "deductible_amount".into(),
                        label: "控除対象保険料".into(),
                        anchors: vec![Anchor::XmlPath(vec![
                            "WCE00190".into(),
                            "WCE00310".into(),
                            "WCE00320".into(),
                            "WCE00350".into(),
                        ])],
                        codec: Codec::Integer,
                        owner: Some("insurer".into()),
                        constraints: Constraints {
                            required: true,
                            min_int: Some(0),
                            ..Constraints::default()
                        },
                        unsupported_anchors: Vec::new(),
                    }),
                ],
            }),
        ],
    }
}

fn earthquake_insurance_tax_spec() -> BindingSpec {
    let mut namespaces = BTreeMap::new();
    namespaces.insert(
        "g".into(),
        "http://xml.e-tax.nta.go.jp/XSD/general".into(),
    );
    let mut attributes = BTreeMap::new();
    attributes.insert("VR".into(), "1.1".into());

    BindingSpec {
        id: "etax-teg810-quake".into(),
        version: "1.1".into(),
        title: "地震保険料控除証明書 (TEG810)".into(),
        format: DocumentFormat::Xml,
        capability: Capability::ReadOnly,
        matcher: DocumentMatcher {
            xml_root: Some(XmlRootMatcher {
                namespace: "http://xml.e-tax.nta.go.jp/XSD/kyotsu".into(),
                name: "TEG810".into(),
                attributes,
                elements: Vec::new(),
            }),
            xml_namespaces: namespaces,
            ..DocumentMatcher::default()
        },
        boundaries: BoundaryRules::default(),
        nodes: vec![
            BindingNode::Field(FieldBinding {
                path: "policyholder_name".into(),
                label: "契約者名".into(),
                anchors: vec![Anchor::XmlPath(vec!["WDD00000".into()])],
                codec: Codec::Text {
                    preserve_leading_zeros: false,
                },
                owner: Some("insurer".into()),
                constraints: Constraints::default(),
                unsupported_anchors: Vec::new(),
            }),
            BindingNode::Group(GroupBinding {
                path: "contracts".into(),
                label: "地震保険控除明細".into(),
                container: Anchor::XmlPath(vec!["WDE00000".into()]),
                children: vec![
                    BindingNode::Field(FieldBinding {
                        path: "category".into(),
                        label: "保険区分".into(),
                        anchors: Vec::new(),
                        codec: Codec::Constant {
                            value: "earthquake".into(),
                        },
                        owner: Some("insurer".into()),
                        constraints: Constraints::default(),
                        unsupported_anchors: Vec::new(),
                    }),
                    BindingNode::Field(FieldBinding {
                        path: "policy_number".into(),
                        label: "証券番号".into(),
                        anchors: vec![Anchor::XmlPath(vec![
                            "WDE00030".into(),
                            "WDE00040".into(),
                        ])],
                        codec: Codec::Text {
                            preserve_leading_zeros: true,
                        },
                        owner: Some("insurer".into()),
                        constraints: Constraints::default(),
                        unsupported_anchors: Vec::new(),
                    }),
                    BindingNode::Field(FieldBinding {
                        path: "product_name".into(),
                        label: "保険等の対象".into(),
                        anchors: vec![Anchor::XmlPath(vec![
                            "WDE00070".into(),
                            "kubun_NM".into(),
                        ])],
                        codec: Codec::Text {
                            preserve_leading_zeros: false,
                        },
                        owner: Some("insurer".into()),
                        constraints: Constraints::default(),
                        unsupported_anchors: Vec::new(),
                    }),
                    BindingNode::Field(FieldBinding {
                        path: "deductible_amount".into(),
                        label: "控除対象保険料".into(),
                        anchors: vec![Anchor::XmlPath(vec![
                            "WDE00160".into(),
                            "WDE00180".into(),
                        ])],
                        codec: Codec::Integer,
                        owner: Some("insurer".into()),
                        constraints: Constraints {
                            required: true,
                            min_int: Some(0),
                            ..Constraints::default()
                        },
                        unsupported_anchors: Vec::new(),
                    }),
                ],
            }),
        ],
    }
}

fn nta_insurance_deduction_form_spec() -> BindingSpec {
    let make_slot = |row_num: u32| SlotRow {
        fields: vec![
            FieldBinding {
                path: "policy_number".into(),
                label: format!("証券番号(行{row_num})"),
                anchors: vec![Anchor::XlsxCell(format!("B{row_num}"))],
                codec: Codec::Text {
                    preserve_leading_zeros: true,
                },
                owner: None,
                constraints: Constraints::default(),
                unsupported_anchors: Vec::new(),
            },
            FieldBinding {
                path: "product_name".into(),
                label: format!("保険の種類(行{row_num})"),
                anchors: vec![Anchor::XlsxCell(format!("C{row_num}"))],
                codec: Codec::Text {
                    preserve_leading_zeros: false,
                },
                owner: None,
                constraints: Constraints::default(),
                unsupported_anchors: Vec::new(),
            },
            FieldBinding {
                path: "deductible_amount".into(),
                label: format!("控除対象保険料(行{row_num})"),
                anchors: vec![Anchor::XlsxCell(format!("D{row_num}"))],
                codec: Codec::Integer,
                owner: None,
                constraints: Constraints {
                    min_int: Some(0),
                    ..Constraints::default()
                },
                unsupported_anchors: Vec::new(),
            },
        ],
    };

    BindingSpec {
        id: "nta-insurance-deduction-r8".into(),
        version: "1".into(),
        title: "給与所得者の保険料控除申告書".into(),
        format: DocumentFormat::Xlsx,
        capability: Capability::ReadWrite,
        matcher: DocumentMatcher {
            sheet: Some("保険料控除申告書".into()),
            ..DocumentMatcher::default()
        },
        boundaries: BoundaryRules::default(),
        nodes: vec![
            BindingNode::Field(FieldBinding {
                path: "policyholder_name".into(),
                label: "氏名".into(),
                anchors: vec![Anchor::XlsxCell("B2".into())],
                codec: Codec::Text {
                    preserve_leading_zeros: false,
                },
                owner: None,
                constraints: Constraints {
                    required: true,
                    ..Constraints::default()
                },
                unsupported_anchors: Vec::new(),
            }),
            // General life insurance: bounded 4 slots (rows 5..=8)
            BindingNode::SlotTable(SlotTableBinding {
                path: "contracts".into(),
                label: "一般の生命保険料".into(),
                filter_equals: Some(("category".into(), "general_life".into())),
                slots: vec![make_slot(5), make_slot(6), make_slot(7), make_slot(8)],
            }),
            // Earthquake insurance: bounded 2 slots (rows 12..=13)
            BindingNode::SlotTable(SlotTableBinding {
                path: "contracts".into(),
                label: "地震保険料".into(),
                filter_equals: Some(("category".into(), "earthquake".into())),
                slots: vec![make_slot(12), make_slot(13)],
            }),
        ],
    }
}

#[test]
fn benchmark_b_etax_xml_aggregate_to_nta_deduction_form_and_overflow_guard() {
    // 0. Existing *.view.json files compile cleanly via adapter and extract real fixture.
    let life_view_spec = from_xml_view_json(ETAX_LIFE_VIEW_JSON).expect("life *.view.json parses");
    let _quake_view_spec =
        from_xml_view_json(ETAX_QUAKE_VIEW_JSON).expect("quake *.view.json parses");
    let view_payload = extract_xml(ETAX_LIFE_XML, "life-insurance.xml", &life_view_spec)
        .expect("extracts life-insurance.xml via *.view.json adapter");
    assert_eq!(view_payload.data["契約者"], "架空 花子");
    assert_eq!(view_payload.data["明細"].as_array().unwrap().len(), 2);
    assert_eq!(
        view_payload.provenance["契約者"].trust,
        TrustLevel::DocSignedUnchecked
    );

    // 1. Extract from real TEG800 fixture + synthetic TEG810 XML.
    let quake_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<TEG810 xmlns="http://xml.e-tax.nta.go.jp/XSD/kyotsu"
        xmlns:g="http://xml.e-tax.nta.go.jp/XSD/general" VR="1.1">
  <WDA00000>架空損保株式会社</WDA00000>
  <WDD00000>架空 花子</WDD00000>
  <WDE00000>
    <WDE00010><g:yyyy>2026</g:yyyy></WDE00010>
    <WDE00030><WDE00040>EQ-00099</WDE00040></WDE00030>
    <WDE00070><kubun_NM>居住用家屋</kubun_NM></WDE00070>
    <WDE00160><WDE00170>24000</WDE00170><WDE00180>24000</WDE00180></WDE00160>
  </WDE00000>
</TEG810>"#
        .as_bytes();

    let life_payload = extract_xml(ETAX_LIFE_XML, "life-2026.xml", &life_insurance_tax_spec())
        .expect("TEG800 extracts");
    let quake_payload = extract_xml(quake_xml, "quake-2026.xml", &earthquake_insurance_tax_spec())
        .expect("TEG810 extracts");

    assert!(life_payload.is_valid());
    assert!(quake_payload.is_valid());
    assert_eq!(
        life_payload.provenance["contracts.0.deductible_amount"].trust,
        TrustLevel::DocSignedUnchecked
    );
    assert_eq!(
        quake_payload.provenance["contracts.0.deductible_amount"].trust,
        TrustLevel::Extracted
    );

    // 2. Aggregate multiple XML certificates into one combined declaration payload.
    let combined = aggregate_payloads("nta-combined", &[&life_payload, &quake_payload]);
    assert_eq!(combined.data["contracts"].as_array().unwrap().len(), 3);
    assert_eq!(
        combined.provenance["contracts.0.policy_number"].source_id,
        "life-2026.xml"
    );
    assert_eq!(
        combined.provenance["contracts.2.policy_number"].source_id,
        "quake-2026.xml"
    );

    // 3. Plan & apply into NTA Insurance Deduction Form XLSX (routed to fixed slots).
    let form_spec = nta_insurance_deduction_form_spec();
    let (pres, slide_id) = make_sheet_presentation("保険料控除申告書", Sheet::default());
    let plan = plan_apply_sheet(&pres, slide_id, &form_spec, &combined);
    assert!(
        !plan.has_blocking_diagnostics(),
        "unexpected plan diagnostics: {:?}",
        plan.diagnostics
    );
    // 1 name + 2*3 life slots + 1*3 earthquake slot = 10 fields
    assert_eq!(plan.ready_count, 10);
    // Provenance flows all the way from XML into the planned XLSX cell!
    let life_amount_plan = plan
        .fields
        .iter()
        .find(|f| f.anchor_summary == "D6")
        .expect("row 6 amount planned");
    assert_eq!(life_amount_plan.proposed_display.as_deref(), Some("124500"));
    assert_eq!(
        life_amount_plan.provenance.as_ref().unwrap().source_id,
        "life-2026.xml"
    );
    let quake_policy_plan = plan
        .fields
        .iter()
        .find(|f| f.anchor_summary == "B12")
        .expect("row 12 earthquake policy planned");
    assert_eq!(
        quake_policy_plan.proposed_display.as_deref(),
        Some("EQ-00099")
    );
    assert_eq!(
        quake_policy_plan.provenance.as_ref().unwrap().source_id,
        "quake-2026.xml"
    );

    let (cmd, count) =
        build_sheet_apply_command(&pres, slide_id, &form_spec, &plan, None, false).unwrap();
    assert_eq!(count, 10);
    let mut doc = Document::new(pres);
    doc.execute(vec![cmd]).unwrap();

    let filled_sheet = sheet_of_slide(&doc.presentation().slides[0]).unwrap();
    let (d5_r, d5_c) = parse_a1_cell("D5").unwrap();
    let (d6_r, d6_c) = parse_a1_cell("D6").unwrap();
    let (d12_r, d12_c) = parse_a1_cell("D12").unwrap();
    assert_eq!(filled_sheet.cell(d5_r, d5_c).unwrap().value, CellValue::Number(48000.0));
    assert_eq!(filled_sheet.cell(d6_r, d6_c).unwrap().value, CellValue::Number(124500.0));
    assert_eq!(filled_sheet.cell(d12_r, d12_c).unwrap().value, CellValue::Number(24000.0));

    // 4. Overflow guard: 5 general_life contracts into 4 fixed slots must emit SlotOverflow and block apply.
    let overflow_payload = DocumentPayload {
        spec_id: "overflow-test".into(),
        data: json!({
            "policyholder_name": "架空 花子",
            "contracts": [
                {"category": "general_life", "policy_number": "P-1", "product_name": "保険1", "deductible_amount": 10000},
                {"category": "general_life", "policy_number": "P-2", "product_name": "保険2", "deductible_amount": 20000},
                {"category": "general_life", "policy_number": "P-3", "product_name": "保険3", "deductible_amount": 30000},
                {"category": "general_life", "policy_number": "P-4", "product_name": "保険4", "deductible_amount": 40000},
                {"category": "general_life", "policy_number": "P-5", "product_name": "保険5", "deductible_amount": 50000}
            ]
        }),
        provenance: BTreeMap::new(),
        diagnostics: Vec::new(),
    };
    let (pres_ov, slide_ov) = make_sheet_presentation("保険料控除申告書", Sheet::default());
    let overflow_plan = plan_apply_sheet(&pres_ov, slide_ov, &form_spec, &overflow_payload);
    assert!(overflow_plan.has_blocking_diagnostics());
    assert_eq!(overflow_plan.overflow_count, 1);
    assert!(overflow_plan.diagnostics.iter().any(|d| {
        d.kind
            == DiagnosticKind::SlotOverflow {
                capacity: 4,
                actual: 5,
            }
    }));
    assert!(
        build_sheet_apply_command(&pres_ov, slide_ov, &form_spec, &overflow_plan, None, false)
            .is_err()
    );
}

// ---------------------------------------------------------------------------
// Benchmark C: Adapters for OKF FormMapping & `docx_form`
// ---------------------------------------------------------------------------

#[test]
fn benchmark_c_okf_form_mapping_and_docx_form_adapters() {
    let mapping_md = r#"---
type: form-mapping
title: テスト請求書マッピング
x-sorane-form-mapping:
  version: 1
  form_id: test-invoice
  format: xlsx
  match:
    sheet: 請求書
  fields:
    - id: postal_code
      label: 郵便番号
      target:
        split_digits: { cells: [B5, D5], lengths: [3, 4] }
    - id: issue_date
      label: 請求日
      target:
        split_date_era: { era: B6, year: C6, month: D6, day: E6 }
      value_type: date
---
"#;
    let fm = parse_form_mapping_markdown("forms/invoice.form-map.md", mapping_md).unwrap();
    let spec = from_form_mapping(&fm);
    let (pres, slide_id) = make_sheet_presentation("請求書", Sheet::default());

    let input = json!({
        "postal_code": "100-0001",
        "issue_date": "2026-11-25"
    });
    let payload = DocumentPayload {
        spec_id: spec.id.clone(),
        data: input,
        provenance: BTreeMap::new(),
        diagnostics: Vec::new(),
    };
    let plan = plan_apply_sheet(&pres, slide_id, &spec, &payload);
    assert!(!plan.has_blocking_diagnostics());
    let (cmd, count) =
        build_sheet_apply_command(&pres, slide_id, &spec, &plan, None, false).unwrap();
    assert_eq!(count, 2);

    let mut doc = Document::new(pres);
    doc.execute(vec![cmd]).unwrap();

    // Reverse extraction restores leading zeros ("1000001") and ISO date from SplitDateEra!
    let extracted = extract_sheet(doc.presentation(), slide_id, "invoice.xlsx", "sha-inv", &spec);
    assert!(extracted.is_valid(), "{:?}", extracted.diagnostics);
    assert_eq!(extracted.data["postal_code"], "1000001");
    assert_eq!(extracted.data["issue_date"], "2026-11-25");

    // `docx_form` adapter on real training-completion/form.yaml + claims.yaml fixtures.
    let def_val: Value = serde_saphyr::from_str(TRAINING_FORM_YAML).unwrap();
    let training_spec =
        from_form_template_def(&def_val, DocumentFormat::Html).expect("docx_form compiles");
    assert_eq!(training_spec.id, "training-completion");
    let schema = to_json_schema(&training_spec);
    assert_eq!(schema["properties"]["completed"]["format"], "date");

    let claims_yaml = include_str!("../../../../test/fixtures/docx-form/training-completion/claims.yaml");
    let claims_val: Value = serde_saphyr::from_str(claims_yaml).unwrap();
    let crosswalk = from_claims_def(&claims_val).expect("claims.yaml compiles to Crosswalk");
    let mut prov = BTreeMap::new();
    prov.insert(
        "serial".into(),
        Provenance {
            source_id: "record.yaml".into(),
            source_sha256: "sha-rec".into(),
            anchor: "serial".into(),
            trust: TrustLevel::Extracted,
        },
    );
    let record_payload = DocumentPayload {
        spec_id: training_spec.id.clone(),
        data: json!({
            "course": { "title": "安全研修（サンプル）" },
            "completed": "2026-04-01",
            "serial": "00123"
        }),
        provenance: prov,
        diagnostics: Vec::new(),
    };
    let projected = apply_crosswalk(&record_payload, &crosswalk);
    assert!(projected.is_valid(), "{:?}", projected.diagnostics);
    assert_eq!(projected.data["training"], "安全研修（サンプル）");
    assert_eq!(projected.data["completion_date"], "2026-04-01");
    assert_eq!(projected.data["number"], "00123");
    assert_eq!(projected.provenance["number"].source_id, "record.yaml");
}

// ---------------------------------------------------------------------------
// Benchmark D (Case 1 PDF): e-Tax XML -> NTA Insurance Deduction AcroForm PDF
// ---------------------------------------------------------------------------

fn build_synthetic_acroform_pdf(fields: &[(&str, usize)]) -> Vec<u8> {
    let mut objects: Vec<Vec<u8>> = Vec::new();
    let first_field_obj = 4usize;
    let field_refs: String = (0..fields.len())
        .map(|i| format!("{} 0 R", first_field_obj + i))
        .collect::<Vec<_>>()
        .join(" ");

    objects.push(
        format!(
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [{field_refs}] >> >>\nendobj\n"
        )
        .into_bytes(),
    );
    objects.push(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec());
    objects.push(
        format!(
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Annots [{field_refs}] >>\nendobj\n"
        )
        .into_bytes(),
    );
    for (idx, (name, max_len)) in fields.iter().enumerate() {
        let obj_num = first_field_obj + idx;
        let y = 740usize.saturating_sub(idx * 24);
        objects.push(
            format!(
                "{obj_num} 0 obj\n<< /Type /Annot /Subtype /Widget /FT /Tx /T ({name}) /Rect [50 {y} 300 {}] /P 3 0 R /MaxLen {max_len} >>\nendobj\n",
                y + 18
            )
            .into_bytes(),
        );
    }

    let mut out = Vec::from(&b"%PDF-1.7\n"[..]);
    let mut offsets = Vec::new();
    for obj in &objects {
        offsets.push(out.len());
        out.extend_from_slice(obj);
    }
    let xref_pos = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn nta_insurance_deduction_pdf_spec() -> BindingSpec {
    let make_slot = |prefix: &str, idx: usize| SlotRow {
        fields: vec![
            FieldBinding {
                path: "policy_number".into(),
                label: format!("証券番号({prefix}_{idx})"),
                anchors: vec![Anchor::PdfAcroField(format!("{prefix}_{idx}_policy"))],
                codec: Codec::Text {
                    preserve_leading_zeros: true,
                },
                owner: None,
                constraints: Constraints::default(),
                unsupported_anchors: Vec::new(),
            },
            FieldBinding {
                path: "product_name".into(),
                label: format!("保険の種類({prefix}_{idx})"),
                anchors: vec![Anchor::PdfAcroField(format!("{prefix}_{idx}_product"))],
                codec: Codec::Text {
                    preserve_leading_zeros: false,
                },
                owner: None,
                constraints: Constraints::default(),
                unsupported_anchors: Vec::new(),
            },
            FieldBinding {
                path: "deductible_amount".into(),
                label: format!("控除対象保険料({prefix}_{idx})"),
                anchors: vec![Anchor::PdfAcroField(format!("{prefix}_{idx}_amount"))],
                codec: Codec::Integer,
                owner: None,
                constraints: Constraints {
                    min_int: Some(0),
                    ..Constraints::default()
                },
                unsupported_anchors: Vec::new(),
            },
        ],
    };

    BindingSpec {
        id: "nta-insurance-deduction-pdf-r8".into(),
        version: "1".into(),
        title: "給与所得者の保険料控除申告書 (PDF AcroForm)".into(),
        format: DocumentFormat::Pdf,
        capability: Capability::ReadWrite,
        matcher: DocumentMatcher::default(),
        boundaries: BoundaryRules::default(),
        nodes: vec![
            BindingNode::Field(FieldBinding {
                path: "policyholder_name".into(),
                label: "氏名".into(),
                anchors: vec![Anchor::PdfAcroField("employee_name".into())],
                codec: Codec::Text {
                    preserve_leading_zeros: false,
                },
                owner: None,
                constraints: Constraints {
                    required: true,
                    ..Constraints::default()
                },
                unsupported_anchors: Vec::new(),
            }),
            BindingNode::SlotTable(SlotTableBinding {
                path: "contracts".into(),
                label: "一般の生命保険料".into(),
                filter_equals: Some(("category".into(), "general_life".into())),
                slots: vec![
                    make_slot("life", 1),
                    make_slot("life", 2),
                    make_slot("life", 3),
                    make_slot("life", 4),
                ],
            }),
            BindingNode::SlotTable(SlotTableBinding {
                path: "contracts".into(),
                label: "地震保険料".into(),
                filter_equals: Some(("category".into(), "earthquake".into())),
                slots: vec![make_slot("quake", 1), make_slot("quake", 2)],
            }),
        ],
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn benchmark_d_etax_xml_to_nta_acroform_pdf_roundtrip_and_guards() {
    let pdf_fields: Vec<(&str, usize)> = vec![
        ("employee_name", 20),
        ("life_1_policy", 20),
        ("life_1_product", 24),
        ("life_1_amount", 12),
        ("life_2_policy", 20),
        ("life_2_product", 24),
        ("life_2_amount", 12),
        ("life_3_policy", 20),
        ("life_3_product", 24),
        ("life_3_amount", 12),
        ("life_4_policy", 20),
        ("life_4_product", 24),
        ("life_4_amount", 12),
        ("quake_1_policy", 20),
        ("quake_1_product", 24),
        ("quake_1_amount", 12),
        ("quake_2_policy", 20),
        ("quake_2_product", 24),
        ("quake_2_amount", 12),
    ];
    let blank_pdf = build_synthetic_acroform_pdf(&pdf_fields);

    let quake_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<TEG810 xmlns="http://xml.e-tax.nta.go.jp/XSD/kyotsu"
        xmlns:g="http://xml.e-tax.nta.go.jp/XSD/general" VR="1.1">
  <WDA00000>架空損保株式会社</WDA00000>
  <WDD00000>架空 花子</WDD00000>
  <WDE00000>
    <WDE00010><g:yyyy>2026</g:yyyy></WDE00010>
    <WDE00030><WDE00040>EQ-00099</WDE00040></WDE00030>
    <WDE00070><kubun_NM>居住用家屋</kubun_NM></WDE00070>
    <WDE00160><WDE00170>24000</WDE00170><WDE00180>24000</WDE00180></WDE00160>
  </WDE00000>
</TEG810>"#
        .as_bytes();

    let life_payload =
        extract_xml(ETAX_LIFE_XML, "life-2026.xml", &life_insurance_tax_spec()).unwrap();
    let quake_payload =
        extract_xml(quake_xml, "quake-2026.xml", &earthquake_insurance_tax_spec()).unwrap();
    let combined = aggregate_payloads("nta-pdf-combined", &[&life_payload, &quake_payload]);

    let pdf_spec = nta_insurance_deduction_pdf_spec();
    let plan = plan_apply_pdf(&blank_pdf, &pdf_spec, &combined).expect("plan PDF");
    assert!(
        !plan.has_blocking_diagnostics(),
        "unexpected PDF diagnostics: {:?}",
        plan.diagnostics
    );
    assert_eq!(plan.ready_count, 10);

    let (filled_pdf, applied) =
        apply_pdf_plan(blank_pdf.clone(), &pdf_spec, &plan, None, false).expect("fill PDF");
    assert_eq!(applied, 10);

    // Re-extract from the incrementally saved PDF using the SAME BindingSpec!
    let extracted = extract_pdf(&filled_pdf, "filled-nta.pdf", &pdf_spec).expect("extract PDF");
    assert!(extracted.is_valid(), "{:?}", extracted.diagnostics);
    assert_eq!(extracted.data["policyholder_name"], "架空 花子");
    let contracts = extracted.data["contracts"].as_array().expect("contracts array");
    assert_eq!(contracts.len(), 3);
    assert_eq!(contracts[0]["category"], "general_life");
    assert_eq!(contracts[0]["policy_number"], "TEST-0001");
    assert_eq!(contracts[0]["product_name"], "架空定期保険");
    assert_eq!(contracts[0]["deductible_amount"], 48000);
    assert_eq!(contracts[1]["category"], "general_life");
    assert_eq!(contracts[1]["policy_number"], "TEST-0002");
    assert_eq!(contracts[1]["deductible_amount"], 124500);
    assert_eq!(contracts[2]["category"], "earthquake");
    assert_eq!(contracts[2]["policy_number"], "EQ-00099");
    assert_eq!(contracts[2]["product_name"], "居住用家屋");
    assert_eq!(contracts[2]["deductible_amount"], 24000);

    // Guard 1: Native PDF MaxLen overflow (employee_name MaxLen = 20)
    let long_name_payload = DocumentPayload {
        spec_id: "max-len-test".into(),
        data: json!({
            "policyholder_name": "あいうえおかきくけこさしすせそたちつてとなにぬねの",
            "contracts": []
        }),
        provenance: BTreeMap::new(),
        diagnostics: Vec::new(),
    };
    let long_plan = plan_apply_pdf(&blank_pdf, &pdf_spec, &long_name_payload).unwrap();
    assert!(long_plan.has_blocking_diagnostics());
    assert!(long_plan.diagnostics.iter().any(|d| matches!(
        d.kind,
        DiagnosticKind::TooLong { max: 20, .. }
    )));

    // Guard 2: SlotOverflow (5 contracts into 4 PDF slots)
    let overflow_payload = DocumentPayload {
        spec_id: "pdf-slot-overflow".into(),
        data: json!({
            "policyholder_name": "架空 花子",
            "contracts": [
                {"category": "general_life", "policy_number": "P-1", "product_name": "保険1", "deductible_amount": 10000},
                {"category": "general_life", "policy_number": "P-2", "product_name": "保険2", "deductible_amount": 20000},
                {"category": "general_life", "policy_number": "P-3", "product_name": "保険3", "deductible_amount": 30000},
                {"category": "general_life", "policy_number": "P-4", "product_name": "保険4", "deductible_amount": 40000},
                {"category": "general_life", "policy_number": "P-5", "product_name": "保険5", "deductible_amount": 50000}
            ]
        }),
        provenance: BTreeMap::new(),
        diagnostics: Vec::new(),
    };
    let ov_plan = plan_apply_pdf(&blank_pdf, &pdf_spec, &overflow_payload).unwrap();
    assert!(ov_plan.has_blocking_diagnostics());
    assert!(ov_plan.diagnostics.iter().any(|d| {
        d.kind
            == DiagnosticKind::SlotOverflow {
                capacity: 4,
                actual: 5,
            }
    }));
    assert!(apply_pdf_plan(blank_pdf, &pdf_spec, &ov_plan, None, false).is_err());
}

// ---------------------------------------------------------------------------
// Benchmark E (Case 4 DOCX): Multi-Anchor Projection + DateJa + maxChars
// ---------------------------------------------------------------------------

#[test]
fn benchmark_e_docx_multi_anchor_projection_and_roundtrip() {
    use ibis_doc_model::{
        Block, ControlInfo, FlowDocument, FlowParagraph, FlowRun, FlowRunKind, FlowRunStyle,
    };

    let make_sdt_run = |tag: &str, title: &str| {
        let mut r = FlowRun::new(
            FlowRunKind::PlainText {
                text: "入力".into(),
                placeholder: true,
            },
            FlowRunStyle::default(),
        );
        r.control = Some(Box::new(ControlInfo {
            title: title.into(),
            tag: tag.into(),
            ..Default::default()
        }));
        r
    };

    let mut p1 = FlowParagraph {
        id: 1,
        ..Default::default()
    };
    p1.runs.push(make_sdt_run("ibis.form.pupil.name", "児童氏名（様式1）"));
    p1.runs.push(make_sdt_run("ibis.form.completed", "修了日"));

    let mut p2 = FlowParagraph {
        id: 2,
        ..Default::default()
    };
    // Second occurrence of the SAME field tag (multi-anchor projection!)
    p2.runs.push(make_sdt_run("ibis.form.pupil.name", "児童氏名（様式2）"));

    let mut flow = FlowDocument::default();
    flow.body.push(Block::Paragraph(p1));
    flow.body.push(Block::Paragraph(p2));

    let spec = BindingSpec {
        id: "school-record-sample".into(),
        version: "1".into(),
        title: "指導要録サンプル".into(),
        format: DocumentFormat::Docx,
        capability: Capability::ReadWrite,
        matcher: DocumentMatcher::default(),
        boundaries: BoundaryRules::default(),
        nodes: vec![
            BindingNode::Field(FieldBinding {
                path: "pupil.name".into(),
                label: "児童氏名".into(),
                anchors: vec![Anchor::DocxSdt("ibis.form.pupil.name".into())],
                codec: Codec::Text {
                    preserve_leading_zeros: false,
                },
                owner: None,
                constraints: Constraints {
                    required: true,
                    max_chars: Some(12),
                    ..Constraints::default()
                },
                unsupported_anchors: Vec::new(),
            }),
            BindingNode::Field(FieldBinding {
                path: "completed".into(),
                label: "修了日".into(),
                anchors: vec![Anchor::DocxSdt("ibis.form.completed".into())],
                codec: Codec::DateJa,
                owner: None,
                constraints: Constraints {
                    required: true,
                    ..Constraints::default()
                },
                unsupported_anchors: Vec::new(),
            }),
        ],
    };

    let payload = DocumentPayload {
        spec_id: spec.id.clone(),
        data: json!({
            "pupil": { "name": "架空 みずき" },
            "completed": "2026-04-01"
        }),
        provenance: BTreeMap::new(),
        diagnostics: Vec::new(),
    };

    let plan = plan_apply_flow(&flow, &spec, &payload);
    assert!(!plan.has_blocking_diagnostics(), "{:?}", plan.diagnostics);
    assert_eq!(plan.ready_count, 2);
    assert!(plan.fields[0].anchor_summary.contains("×2"));

    let (cmds, applied) =
        build_flow_apply_commands(&flow, &spec, &plan, None, false).expect("build flow cmds");
    assert_eq!(applied, 2);
    assert_eq!(cmds.len(), 3); // 2 occurrences of pupil.name + 1 occurrence of completed

    let mut pres = Presentation::default();
    pres.flow = Some(Arc::new(flow));
    let mut doc = Document::new(pres);
    doc.execute(cmds).expect("apply flow commands");

    let after_flow = doc.presentation().flow.as_ref().unwrap();
    // Both occurrences of pupil.name were updated, and completed became Japanese Era!
    let Block::Paragraph(para1) = &after_flow.body[0] else {
        panic!("p1");
    };
    let Block::Paragraph(para2) = &after_flow.body[1] else {
        panic!("p2");
    };
    assert!(matches!(
        &para1.runs[0].kind,
        FlowRunKind::PlainText { text, placeholder: false } if text == "架空 みずき"
    ));
    assert!(matches!(
        &para1.runs[1].kind,
        FlowRunKind::PlainText { text, placeholder: false } if text == "令和8年4月1日"
    ));
    assert!(matches!(
        &para2.runs[0].kind,
        FlowRunKind::PlainText { text, placeholder: false } if text == "架空 みずき"
    ));

    // Re-extract via extract_flow: Japanese era date normalizes back to ISO "2026-04-01"!
    let extracted = extract_flow(after_flow, "record.docx", "sha-docx", &spec);
    assert!(extracted.is_valid(), "{:?}", extracted.diagnostics);
    assert_eq!(extracted.data["pupil"]["name"], "架空 みずき");
    assert_eq!(extracted.data["completed"], "2026-04-01");

    // maxChars overflow guard (13 graphemes > max 12)
    let overlong = DocumentPayload {
        spec_id: spec.id.clone(),
        data: json!({
            "pupil": { "name": "あいうえおかきくけこさしす" },
            "completed": "2026-04-01"
        }),
        provenance: BTreeMap::new(),
        diagnostics: Vec::new(),
    };
    let bad_plan = plan_apply_flow(after_flow, &spec, &overlong);
    assert!(bad_plan.has_blocking_diagnostics());
    assert!(bad_plan.diagnostics.iter().any(|d| matches!(
        d.kind,
        DiagnosticKind::TooLong { chars: 13, max: 12 }
    )));
}

// ---------------------------------------------------------------------------
// Benchmark F (Phase 3 Vault): Vault Extracted Sources -> Form Assist Prefill
// ---------------------------------------------------------------------------

#[test]
fn benchmark_f_vault_extracted_sources_feed_form_assist_with_provenance_priority() {
    use crate::form_assist::{
        FieldProvenance, evaluate_form_mapping_with_sources, parse_profile_markdown,
        starter_profile_markdown,
    };

    // 1. Load a Vault binding spec (`*.view.json` adapter) & extract from real e-Tax XML fixture.
    assert!(is_vault_binding_spec_path("certificates/life-insurance.view.json"));
    assert!(is_vault_binding_spec_path("forms/nta.binding.json"));
    assert!(is_vault_binding_spec_path("forms/mapping.json"));
    let view_spec = load_vault_binding_spec(
        "certificates/life-insurance.view.json",
        ETAX_LIFE_VIEW_JSON,
    )
    .expect("loads *.view.json");
    let specs = vec![("certificates/life-insurance.view.json".to_string(), view_spec)];
    let extracted_src = extract_vault_source_bytes(
        "certificates/life-insurance.xml",
        "xml",
        ETAX_LIFE_XML,
        &specs,
    )
    .expect("extracts e-Tax XML into VaultExtractedSource");
    assert_eq!(extracted_src.trust, TrustLevel::DocSignedUnchecked);
    assert_eq!(
        extracted_src.flat_fields.get("契約者").and_then(Value::as_str),
        Some("架空 花子")
    );
    assert_eq!(
        extracted_src
            .flat_fields
            .get("明細.0.証券番号")
            .and_then(Value::as_str),
        Some("TEST-0001")
    );

    // 2. Feed Vault Profile + Extracted XML Source into Form Assist (`evaluate_form_mapping_with_sources`).
    let (_, me_md) = starter_profile_markdown("person");
    let profile = parse_profile_markdown("profiles/me.md", me_md).unwrap();

    let form_md = r#"---
type: form-mapping
title: 控除申請テスト様式
x-sorane-form-mapping:
  version: 1
  form_id: deduction-relay
  format: xlsx
  match:
    sheet: 申請書
  fields:
    - id: contractor
      label: 契約者
      target: { cell: B2 }
      sources:
        - any: 契約者
    - id: policy_no
      label: 証券番号1
      target: { cell: B3 }
      sources:
        - any: 明細.0.証券番号
    - id: phone
      label: 電話番号
      target: { cell: B4 }
      sources:
        - any: contact.phone
---
"#;
    let mapping = parse_form_mapping_markdown("forms/deduction.form-map.md", form_md).unwrap();
    let (pres, slide_id) = make_sheet_presentation("申請書", Sheet::default());

    let eval = evaluate_form_mapping_with_sources(
        &pres,
        slide_id,
        &mapping,
        &[&profile],
        &[],
        &[&extracted_src],
        Some("2026-11-30"),
    );
    assert_eq!(eval.ready_count, 3);
    assert_eq!(eval.extracted_backed_count, 2);
    assert_eq!(eval.fields[0].proposed_display.as_deref(), Some("架空 花子"));
    assert!(matches!(
        &eval.fields[0].provenance,
        Some(FieldProvenance::ExtractedDocument {
            format,
            trust: TrustLevel::DocSignedUnchecked,
            ..
        }) if format == "XML"
    ));
    assert_eq!(eval.fields[1].proposed_display.as_deref(), Some("TEST-0001"));
    assert_eq!(
        eval.fields[2].proposed_display.as_deref(),
        Some("090-1234-5678")
    );
    assert!(matches!(
        &eval.fields[2].provenance,
        Some(FieldProvenance::Profile { .. })
    ));
}


