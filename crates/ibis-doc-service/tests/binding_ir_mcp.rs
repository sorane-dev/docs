// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! End-to-end MCP service tests for unified Binding IR tools:
//! - Case 1: e-Tax TEG800 + TEG810 XML -> `app_get_binding_extract` -> `app_get_binding_plan` (aggregated)
//!           -> `app_export_binding_pdf` -> `app_get_binding_extract` on exported PDF + SlotOverflow guard
//! - Case 2: Employment Certificate XLSX via `app_get_binding_schema` (`employment_mapping`)
//!           -> `app_get_binding_plan` -> `app_apply_binding_plan` (1-Undo) -> `app_get_binding_extract` -> `app_undo_document`
//! - Case 4: DOCX multi-anchor form via `app_open_document` -> `app_get_binding_plan` -> `app_apply_binding_plan` -> `app_get_binding_extract`

use std::path::Path;

use ibis_doc_service::{Limits, Service};
use serde_json::{Value, json};
use tempfile::TempDir;

const EMPLOYMENT_MAPPING_JSON: &str =
    include_str!("../../../scripts/employment-schema/mapping.json");
const ETAX_LIFE_XML: &str =
    include_str!("../../../test/fixtures/structured-preview/etax/life-insurance.xml");
const SCHOOL_TEMPLATE_DOCX: &[u8] =
    include_bytes!("../../../test/fixtures/docx-form/full-school-record/template.docx");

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

fn save_blank_employment_xlsx(path: &Path) {
    let bytes = ibis_formats::blank_file(ibis_formats::Kind::Workbook).expect("blank xlsx");
    std::fs::write(path, bytes).expect("write xlsx");
}

#[test]
fn worksheet_to_procedure_draft_uses_labels_and_keeps_answers_in_workbook() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let path = dir.join("site-entry.xlsx");
    std::fs::write(&path, include_bytes!("../../../test/fixtures/structured-preview/site-entry-form.xlsx")).unwrap();
    let mut service = Service::new(&[dir], false, Limits::default());
    let open = service.call("app_open_document", &json!({ "path": path })).unwrap();
    let document_id = &open["document_id"];
    service.call("xlsx_set_cells", &json!({
        "document_id": document_id, "sheet": "入構申請", "range": "B4", "values": "架空花子",
    })).unwrap();
    let draft = service.call("app_get_procedure_template_draft", &json!({
        "document_id": document_id, "sheet": "入構申請", "title": "入構申請: \"研修\"",
    })).unwrap();
    assert!(draft["filename"].as_str().unwrap().ends_with(".procedure.md"));
    assert_eq!(draft["field_count"], 4);
    let markdown = draft["markdown"].as_str().unwrap();
    assert!(markdown.contains("schema: sorane.procedure.template.v1"));
    assert!(markdown.contains(r#"title: "入構申請: \"研修\"""#));
    assert!(markdown.contains("id: applicant_name"));
    assert!(markdown.contains("# 原本 \"applicant_name\""));
    assert!(markdown.contains("type: date"));
    assert!(!markdown.contains("架空花子"));
    let cells = service.call("xlsx_get_cells", &json!({
        "document_id": document_id, "sheet": "入構申請", "range": "B4",
    })).unwrap();
    assert_eq!(cells["rows"][0][0], "架空花子");
}

#[test]
fn independent_procedure_drafts_from_identically_named_worksheets_get_distinct_ids() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let mut service = Service::new(std::slice::from_ref(&dir), false, Limits::default());
    let mut ids = Vec::new();
    for name in ["first.xlsx", "second.xlsx"] {
        let path = dir.join(name);
        std::fs::write(&path, include_bytes!("../../../test/fixtures/structured-preview/site-entry-form.xlsx")).unwrap();
        let open = service.call("app_open_document", &json!({ "path": path })).unwrap();
        let draft = service.call("app_get_procedure_template_draft", &json!({
            "document_id": &open["document_id"], "sheet": "入構申請",
        })).unwrap();
        let id = draft["id"].as_str().unwrap();
        assert!(id.starts_with("procedure-"));
        assert_eq!(draft["filename"], format!("{id}.procedure.md"));
        let markdown = draft["markdown"].as_str().unwrap();
        assert!(markdown.contains("title: \"入構申請\""));
        assert!(markdown.contains(&format!("\nid: {id}\n")));
        ids.push(id.to_owned());
    }
    assert_ne!(ids[0], ids[1]);
}

#[test]
fn mcp_case1_etax_xml_to_nta_acroform_pdf_end_to_end() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().canonicalize().unwrap();

    let life_xml_path = dir.join("life-2026.xml");
    let quake_xml_path = dir.join("quake-2026.xml");
    let blank_pdf_path = dir.join("nta-deduction-blank.pdf");
    let out_pdf_path = dir.join("nta-deduction-filled.pdf");

    std::fs::write(&life_xml_path, ETAX_LIFE_XML).unwrap();
    std::fs::write(
        &quake_xml_path,
        r#"<?xml version="1.0" encoding="UTF-8"?>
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
</TEG810>"#,
    )
    .unwrap();

    let pdf_fields: Vec<(&str, usize)> = vec![
        ("employee_name", 20),
        ("life_1_policy", 20),
        ("life_1_product", 24),
        ("life_1_amount", 12),
        ("life_2_policy", 20),
        ("life_2_product", 24),
        ("life_2_amount", 12),
        ("quake_1_policy", 20),
        ("quake_1_product", 24),
        ("quake_1_amount", 12),
    ];
    std::fs::write(&blank_pdf_path, build_synthetic_acroform_pdf(&pdf_fields)).unwrap();

    let life_spec = json!({
        "id": "etax-teg800",
        "version": "1.1",
        "title": "生命保険料控除証明書",
        "format": "xml",
        "capability": "read_only",
        "matcher": {
            "xml_root": {
                "namespace": "http://xml.e-tax.nta.go.jp/XSD/kyotsu",
                "name": "TEG800",
                "attributes": { "VR": "1.1" }
            },
            "xml_namespaces": { "g": "http://xml.e-tax.nta.go.jp/XSD/general" }
        },
        "nodes": [
            {
                "kind": "field",
                "path": "policyholder_name",
                "label": "契約者名",
                "anchors": [{ "type": "xml_path", "value": ["WCD00000"] }],
                "codec": { "kind": "text" }
            },
            {
                "kind": "group",
                "path": "contracts",
                "label": "生命保険明細",
                "container": { "type": "xml_path", "value": ["WCE00000"] },
                "children": [
                    {
                        "kind": "field",
                        "path": "category",
                        "label": "区分",
                        "anchors": [{ "type": "xml_path", "value": ["WCE00030", "kubun_CD"] }],
                        "codec": { "kind": "code_map", "map": { "1": "general_life", "2": "care_medical", "3": "annuity" } }
                    },
                    {
                        "kind": "field",
                        "path": "policy_number",
                        "label": "証券番号",
                        "anchors": [{ "type": "xml_path", "value": ["WCE00040"] }],
                        "codec": { "kind": "text", "preserve_leading_zeros": true }
                    },
                    {
                        "kind": "field",
                        "path": "product_name",
                        "label": "種類",
                        "anchors": [{ "type": "xml_path", "value": ["WCE00050"] }],
                        "codec": { "kind": "text" }
                    },
                    {
                        "kind": "field",
                        "path": "deductible_amount",
                        "label": "控除額",
                        "anchors": [{ "type": "xml_path", "value": ["WCE00190", "WCE00310", "WCE00320", "WCE00350"] }],
                        "codec": { "kind": "integer" }
                    }
                ]
            }
        ]
    });

    let quake_spec = json!({
        "id": "etax-teg810",
        "version": "1.1",
        "title": "地震保険料控除証明書",
        "format": "xml",
        "capability": "read_only",
        "matcher": {
            "xml_root": {
                "namespace": "http://xml.e-tax.nta.go.jp/XSD/kyotsu",
                "name": "TEG810",
                "attributes": { "VR": "1.1" }
            },
            "xml_namespaces": { "g": "http://xml.e-tax.nta.go.jp/XSD/general" }
        },
        "nodes": [
            {
                "kind": "field",
                "path": "policyholder_name",
                "label": "契約者名",
                "anchors": [{ "type": "xml_path", "value": ["WDD00000"] }],
                "codec": { "kind": "text" }
            },
            {
                "kind": "group",
                "path": "contracts",
                "label": "地震保険明細",
                "container": { "type": "xml_path", "value": ["WDE00000"] },
                "children": [
                    {
                        "kind": "field",
                        "path": "category",
                        "label": "区分",
                        "codec": { "kind": "constant", "value": "earthquake" }
                    },
                    {
                        "kind": "field",
                        "path": "policy_number",
                        "label": "証券番号",
                        "anchors": [{ "type": "xml_path", "value": ["WDE00030", "WDE00040"] }],
                        "codec": { "kind": "text", "preserve_leading_zeros": true }
                    },
                    {
                        "kind": "field",
                        "path": "product_name",
                        "label": "対象",
                        "anchors": [{ "type": "xml_path", "value": ["WDE00070", "kubun_NM"] }],
                        "codec": { "kind": "text" }
                    },
                    {
                        "kind": "field",
                        "path": "deductible_amount",
                        "label": "控除額",
                        "anchors": [{ "type": "xml_path", "value": ["WDE00160", "WDE00180"] }],
                        "codec": { "kind": "integer" }
                    }
                ]
            }
        ]
    });

    let pdf_spec = json!({
        "id": "nta-pdf-r8",
        "version": "1",
        "title": "給与所得者の保険料控除申告書 PDF",
        "format": "pdf",
        "capability": "read_write",
        "nodes": [
            {
                "kind": "field",
                "path": "policyholder_name",
                "label": "氏名",
                "anchors": [{ "type": "pdf_acro_field", "value": "employee_name" }],
                "codec": { "kind": "text" }
            },
            {
                "kind": "slot_table",
                "path": "contracts",
                "label": "一般生命保険",
                "filter_equals": ["category", "general_life"],
                "slots": [
                    {
                        "fields": [
                            { "path": "policy_number", "label": "証券1", "anchors": [{ "type": "pdf_acro_field", "value": "life_1_policy" }], "codec": { "kind": "text" } },
                            { "path": "product_name", "label": "種類1", "anchors": [{ "type": "pdf_acro_field", "value": "life_1_product" }], "codec": { "kind": "text" } },
                            { "path": "deductible_amount", "label": "控除1", "anchors": [{ "type": "pdf_acro_field", "value": "life_1_amount" }], "codec": { "kind": "integer" } }
                        ]
                    },
                    {
                        "fields": [
                            { "path": "policy_number", "label": "証券2", "anchors": [{ "type": "pdf_acro_field", "value": "life_2_policy" }], "codec": { "kind": "text" } },
                            { "path": "product_name", "label": "種類2", "anchors": [{ "type": "pdf_acro_field", "value": "life_2_product" }], "codec": { "kind": "text" } },
                            { "path": "deductible_amount", "label": "控除2", "anchors": [{ "type": "pdf_acro_field", "value": "life_2_amount" }], "codec": { "kind": "integer" } }
                        ]
                    }
                ]
            },
            {
                "kind": "slot_table",
                "path": "contracts",
                "label": "地震保険",
                "filter_equals": ["category", "earthquake"],
                "slots": [
                    {
                        "fields": [
                            { "path": "policy_number", "label": "地震証券1", "anchors": [{ "type": "pdf_acro_field", "value": "quake_1_policy" }], "codec": { "kind": "text" } },
                            { "path": "product_name", "label": "地震対象1", "anchors": [{ "type": "pdf_acro_field", "value": "quake_1_product" }], "codec": { "kind": "text" } },
                            { "path": "deductible_amount", "label": "地震控除1", "anchors": [{ "type": "pdf_acro_field", "value": "quake_1_amount" }], "codec": { "kind": "integer" } }
                        ]
                    }
                ]
            }
        ]
    });

    let mut svc = Service::new(&[dir.clone()], false, Limits::default());

    // 1. Extract both XML certificates via MCP.
    let life_res = svc
        .call(
            "app_get_binding_extract",
            &json!({ "path": life_xml_path.to_string_lossy(), "spec": life_spec }),
        )
        .expect("extract life xml");
    assert_eq!(life_res["valid"], true);
    let quake_res = svc
        .call(
            "app_get_binding_extract",
            &json!({ "path": quake_xml_path.to_string_lossy(), "spec": quake_spec }),
        )
        .expect("extract quake xml");
    assert_eq!(quake_res["valid"], true);

    // 2. Plan aggregated payloads onto NTA AcroForm PDF via MCP.
    let plan_res = svc
        .call(
            "app_get_binding_plan",
            &json!({
                "pdf_path": blank_pdf_path.to_string_lossy(),
                "spec": pdf_spec,
                "payloads": [life_res["payload"], quake_res["payload"]]
            }),
        )
        .expect("plan pdf");
    assert_eq!(plan_res["has_blocking_diagnostics"], false);
    assert_eq!(plan_res["plan"]["ready_count"], 10);
    let preview_id = plan_res["plan"]["preview_id"].as_str().unwrap().to_string();

    // 3. Export filled PDF via MCP (verifies preview_id & refuses overwrite).
    let export_res = svc
        .call(
            "app_export_binding_pdf",
            &json!({
                "pdf_path": blank_pdf_path.to_string_lossy(),
                "output_path": out_pdf_path.to_string_lossy(),
                "spec": pdf_spec,
                "payloads": [life_res["payload"], quake_res["payload"]],
                "preview_id": preview_id
            }),
        )
        .expect("export pdf");
    assert_eq!(export_res["applied_fields"], 10);

    // 4. Re-extract from the exported PDF via MCP and verify full 3-contract roundtrip!
    let roundtrip = svc
        .call(
            "app_get_binding_extract",
            &json!({ "path": out_pdf_path.to_string_lossy(), "spec": pdf_spec }),
        )
        .expect("extract filled pdf");
    assert_eq!(roundtrip["valid"], true);
    assert_eq!(roundtrip["payload"]["data"]["policyholder_name"], "架空 花子");
    let contracts = roundtrip["payload"]["data"]["contracts"].as_array().unwrap();
    assert_eq!(contracts.len(), 3);
    assert_eq!(contracts[0]["policy_number"], "TEST-0001");
    assert_eq!(contracts[1]["deductible_amount"], 124500);
    assert_eq!(contracts[2]["category"], "earthquake");
    assert_eq!(contracts[2]["deductible_amount"], 24000);
}

#[test]
fn mcp_case2_employment_xlsx_and_case4_docx_end_to_end() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().canonicalize().unwrap();

    let xlsx_path = dir.join("employment.xlsx");
    let mapping_path = dir.join("mapping.json");
    let docx_path = dir.join("school-record.docx");
    save_blank_employment_xlsx(&xlsx_path);
    std::fs::write(&mapping_path, EMPLOYMENT_MAPPING_JSON).unwrap();
    std::fs::write(&docx_path, SCHOOL_TEMPLATE_DOCX).unwrap();

    let mut svc = Service::new(&[dir.clone()], false, Limits::default());

    // 1. Compile employment mapping.json to Draft 2020-12 JSON Schema via MCP.
    let schema_res = svc
        .call(
            "app_get_binding_schema",
            &json!({
                "spec_path": mapping_path.to_string_lossy(),
                "adapter": "employment_mapping"
            }),
        )
        .expect("get schema");
    assert_eq!(
        schema_res["schema"]["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );

    // 2. Open employment XLSX -> Plan -> Apply (1-Undo) -> Extract roundtrip -> Undo!
    let open = svc
        .call("app_open_document", &json!({ "path": xlsx_path.to_string_lossy() }))
        .expect("open xlsx");
    let doc_id = open["document_id"].as_str().unwrap().to_string();
    let sheet_name = svc
        .call("xlsx_list_sheets", &json!({ "document_id": doc_id }))
        .unwrap()["sheets"][0]["name"]
        .as_str()
        .unwrap()
        .to_string();

    let emp_data = json!({
        "employer_name": "架空製作所株式会社",
        "employee_name": "架空 花子",
        "certification_date": "2026-09-10",
        "employment_type": "employee",
        "work_schedule": {
            "kind": "fixed",
            "total": { "unit": "month", "hours": 180, "minutes": 0, "break_minutes": 1200 },
            "days_per_month": 20,
            "days_per_week": 5
        }
    });

    let plan = svc
        .call(
            "app_get_binding_plan",
            &json!({
                "document_id": doc_id,
                "sheet": sheet_name,
                "spec_path": mapping_path.to_string_lossy(),
                "adapter": "employment_mapping",
                "payload": emp_data
            }),
        )
        .expect("plan xlsx");
    assert_eq!(plan["has_blocking_diagnostics"], false);
    let preview_id = plan["plan"]["preview_id"].as_str().unwrap().to_string();

    let apply = svc
        .call(
            "app_apply_binding_plan",
            &json!({
                "document_id": doc_id,
                "sheet": sheet_name,
                "spec_path": mapping_path.to_string_lossy(),
                "adapter": "employment_mapping",
                "payload": emp_data,
                "preview_id": preview_id
            }),
        )
        .expect("apply xlsx");
    assert_eq!(apply["dirty"], true);
    assert_eq!(apply["can_undo"], true);

    let extracted = svc
        .call(
            "app_get_binding_extract",
            &json!({
                "document_id": doc_id,
                "sheet": sheet_name,
                "spec_path": mapping_path.to_string_lossy(),
                "adapter": "employment_mapping"
            }),
        )
        .expect("extract xlsx");
    assert_eq!(extracted["valid"], true);
    assert_eq!(extracted["payload"]["data"], emp_data);

    // Single Undo step restores the worksheet cleanly!
    svc.call("app_undo_document", &json!({ "document_id": doc_id }))
        .expect("undo xlsx");
    let after_undo = svc
        .call(
            "app_get_binding_extract",
            &json!({
                "document_id": doc_id,
                "sheet": sheet_name,
                "spec_path": mapping_path.to_string_lossy(),
                "adapter": "employment_mapping"
            }),
        )
        .expect("extract after undo");
    assert_eq!(after_undo["valid"], false);

    // 3. Case 4: Open real school-record template.docx -> Plan -> Apply -> Extract!
    let open_docx = svc
        .call("app_open_document", &json!({ "path": docx_path.to_string_lossy() }))
        .expect("open docx");
    let docx_id = open_docx["document_id"].as_str().unwrap().to_string();

    let school_form_json: Value = serde_json::from_str(include_str!(
        "../../../test/fixtures/docx-form/full-school-record/form.json"
    ))
    .unwrap();
    let school_record_json: Value = serde_json::from_str(include_str!(
        "../../../test/fixtures/docx-form/full-school-record/record-a.json"
    ))
    .unwrap();

    let docx_plan = svc
        .call(
            "app_get_binding_plan",
            &json!({
                "document_id": docx_id,
                "spec": school_form_json,
                "adapter": "form_template",
                "format": "docx",
                "payload": school_record_json["data"]
            }),
        )
        .expect("plan docx");
    assert_eq!(
        docx_plan["has_blocking_diagnostics"], false,
        "docx diagnostics: {:?}",
        docx_plan["plan"]["diagnostics"]
    );
    let docx_preview = docx_plan["plan"]["preview_id"].as_str().unwrap().to_string();

    let docx_apply = svc
        .call(
            "app_apply_binding_plan",
            &json!({
                "document_id": docx_id,
                "spec": school_form_json,
                "adapter": "form_template",
                "format": "docx",
                "payload": school_record_json["data"],
                "preview_id": docx_preview
            }),
        )
        .expect("apply docx");
    assert_eq!(docx_apply["dirty"], true);

    let docx_extracted = svc
        .call(
            "app_get_binding_extract",
            &json!({
                "document_id": docx_id,
                "spec": school_form_json,
                "adapter": "form_template",
                "format": "docx"
            }),
        )
        .expect("extract docx");
    assert_eq!(docx_extracted["valid"], true);
    assert_eq!(
        docx_extracted["payload"]["data"]["pupil"]["name"],
        school_record_json["data"]["pupil"]["name"]
    );
}
