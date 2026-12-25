// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Phase 1 Form Assist core: OKF `type: profile` & `type: form-mapping` parsers,
//! Vault credential claim indexing, Japanese Era / split-cell / checkbox-mark transforms,
//! heuristic draft mapping inference from unlabeled worksheets, and 1-Undo `SetCells` command building.

mod date;
mod flow_eval;
mod mapping;
mod pdf_eval;
mod profile;
mod receipt;
mod sheet_eval;

pub use date::*;
pub use flow_eval::*;
pub use mapping::*;
pub use pdf_eval::*;
pub use profile::*;
pub use receipt::*;
pub use sheet_eval::*;

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use super::*;
    use ibis_doc_model::sheet::{
        CellKind, CellRange, CellValue, Sheet, SheetCell, SheetState, WorkbookSheet,
    };
    use ibis_doc_model::sheet_calc::sheet_of_slide;
    use ibis_doc_model::{
        Document, EmuRect, Presentation, Shape, ShapeId, ShapeKind, Slide, SlideId, Workbook,
    };
    use serde_json::Value;

    fn make_cell(row: u32, col: u32, text: &str) -> SheetCell {
        SheetCell {
            row,
            column: col,
            value: CellValue::Text(text.to_string()),
            text: text.to_string(),
            kind: CellKind::Text,
            formula: None,
            style: 0,
            phonetic: None,
            runs: None,
        }
    }

    fn sample_invoice_presentation() -> (Presentation, SlideId) {
        let slide_id = SlideId(1);
        let mut sheet = Sheet::default();
        // Labels
        sheet.cells.push(make_cell(0, 0, "請求書"));
        sheet.cells.push(make_cell(2, 0, "会社名"));
        sheet.cells.push(make_cell(3, 0, "適格請求書登録番号"));
        sheet.cells.push(make_cell(4, 0, "郵便番号"));
        sheet.cells.push(make_cell(5, 0, "請求日"));
        sheet.cells.push(make_cell(6, 0, "課税区分"));
        // Merged input cell for company name: B3:D3 (0-based row 2, col 1..=3)
        sheet.merges.push(CellRange {
            first_row: 2,
            first_column: 1,
            last_row: 2,
            last_column: 3,
        });

        let mut slide = Slide::new(slide_id);
        slide.name = Some("請求書".into());
        slide.shapes.push(Shape::new(
            ShapeId(1),
            EmuRect::default(),
            ShapeKind::Sheet(Arc::new(sheet)),
        ));
        let workbook = Workbook {
            sheets: vec![WorkbookSheet {
                name: "請求書".into(),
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

    #[test]
    fn parses_profile_markdown_and_resolves_aliases_and_composites() {
        let (path, md) = starter_profile_markdown("organization");
        let prof = parse_profile_markdown(path, md).expect("organization profile parses");
        assert_eq!(prof.scope, "organization");
        assert_eq!(
            prof.resolve_value("company_name").unwrap().1,
            Value::String("株式会社サンプル".into())
        );
        assert_eq!(
            prof.resolve_value("address.full").unwrap().1,
            Value::String("東京都千代田区千代田1-1-1".into())
        );

        let (me_path, me_md) = starter_profile_markdown("person");
        let me = parse_profile_markdown(me_path, me_md).expect("person profile parses");
        assert_eq!(
            me.resolve_value("birthdate").unwrap().1,
            Value::String("1990-05-15".into())
        );
    }

    #[test]
    fn japanese_era_and_iso_date_roundtrip() {
        let d = parse_date_ymd("2026-11-25").unwrap();
        assert_eq!(format_date_ja(d), "令和8年11月25日");
        assert_eq!(parse_date_ymd("令和8年11月25日"), Some(d));
        assert_eq!(parse_date_ymd("R8.11.25"), Some(d));
        let d1 = parse_date_ymd("2019-05-01").unwrap();
        assert_eq!(format_date_ja(d1), "令和元年5月1日");
        assert_eq!(parse_date_ymd("令和元年5月1日"), Some(d1));
    }

    #[test]
    fn form_mapping_evaluates_merged_split_date_radio_and_vc_priority() {
        let (pres, slide_id) = sample_invoice_presentation();
        let (_, prof_md) = starter_profile_markdown("organization");
        let profile = parse_profile_markdown("profiles/company.md", prof_md).unwrap();

        let mapping_md = r#"---
type: form-mapping
title: テスト請求書マッピング
x-sorane-form-mapping:
  version: 1
  form_id: test-invoice
  format: xlsx
  match:
    sheet: 請求書
    anchors:
      - cell: A1
        contains: 請求書
  fields:
    - id: company
      label: 会社名
      target: { cell: B3 }
      sources:
        - any: organization.name
      required: true
    - id: invoice_no
      label: 登録番号
      target: { cell: B4 }
      sources:
        - any: organization.invoice_number
    - id: postal
      label: 郵便番号
      target:
        split_digits: { cells: [B5, D5], lengths: [3, 4] }
      sources:
        - profile: address.postal_code
    - id: issue_date
      label: 請求日
      target:
        split_date_era: { era: B6, year: C6, month: D6, day: E6 }
      value_type: date
      default: today
    - id: tax_type
      label: 課税区分
      target:
        radio_mark:
          checked: "☑"
          unchecked: "□"
          options:
            taxable: B7
            exempt: D7
      value_type: enum
      default: taxable
---
"#;
        let mapping = parse_form_mapping_markdown("forms/test-invoice.form-map.md", mapping_md)
            .expect("form mapping parses");
        assert!(score_form_mapping_match(&mapping, &pres, slide_id, None).is_some());

        // Add a VC credential overriding organization.name to test VC priority & badge!
        let mut vc_claims = BTreeMap::new();
        vc_claims.insert(
            "organization.name".to_string(),
            Value::String("株式会社VC検証済み".into()),
        );
        let cred = VaultCredentialSummary {
            path: "credentials/org.sd-jwt".into(),
            format: "sd-jwt".into(),
            vct_or_doctype: "https://example.org/org".into(),
            issuer: Some("https://gov.example.jp".into()),
            digests_verified: 1,
            digests_total: 1,
            sig_status: "valid".into(),
            claims: vc_claims,
        };

        let eval = evaluate_form_mapping(
            &pres,
            slide_id,
            &mapping,
            &[&profile],
            &[&cred],
            Some("2026-11-25"),
        );
        assert_eq!(eval.ready_count, 5);
        assert_eq!(eval.vc_backed_count, 1);
        assert!(matches!(
            eval.fields[0].provenance,
            Some(FieldProvenance::Credential { .. })
        ));
        assert_eq!(
            eval.fields[0].proposed_display.as_deref(),
            Some("株式会社VC検証済み")
        );

        let (cmd, count) =
            build_form_apply_command(&pres, slide_id, &mapping, &eval, None, false).unwrap();
        assert_eq!(count, 5);

        let mut doc = Document::new(pres);
        doc.execute(vec![cmd]).expect("1-undo apply succeeds");
        let sheet = sheet_of_slide(&doc.presentation().slides[0]).unwrap();
        // Merged anchor B3
        assert_eq!(
            sheet.cell(2, 1).unwrap().value,
            CellValue::Text("株式会社VC検証済み".into())
        );
        // Leading-zero split postal code B5="100", D5="0001"
        assert_eq!(sheet.cell(4, 1).unwrap().value, CellValue::Text("100".into()));
        assert_eq!(sheet.cell(4, 3).unwrap().value, CellValue::Text("0001".into()));
        // Split Japanese era date B6="令和", C6=8, D6=11, E6=25
        assert_eq!(sheet.cell(5, 1).unwrap().value, CellValue::Text("令和".into()));
        assert_eq!(sheet.cell(5, 2).unwrap().value, CellValue::Number(8.0));
        assert_eq!(sheet.cell(5, 3).unwrap().value, CellValue::Number(11.0));
        assert_eq!(sheet.cell(5, 4).unwrap().value, CellValue::Number(25.0));
        // Radio mark B7="☑", D7="□"
        assert_eq!(sheet.cell(6, 1).unwrap().value, CellValue::Text("☑".into()));
        assert_eq!(sheet.cell(6, 3).unwrap().value, CellValue::Text("□".into()));
    }

    #[test]
    fn heuristic_inference_generates_parseable_okf_form_mapping() {
        let (pres, slide_id) = sample_invoice_presentation();
        let (draft, md) = infer_draft_form_mapping_from_sheet(&pres, slide_id)
            .expect("draft mapping inferred from unlabeled sheet");
        assert!(draft.fields.iter().any(|f| f.id == "organization.name"));
        assert!(draft.fields.iter().any(|f| f.id == "organization.invoice_number"));
        let reparsed =
            parse_form_mapping_markdown(&draft.path, &md).expect("rendered OKF markdown reparses");
        assert_eq!(reparsed.fields.len(), draft.fields.len());
    }

    #[test]
    fn presentation_request_and_submission_receipt_roundtrip() {
        let (path, md) = starter_presentation_request_markdown();
        let req_note = parse_presentation_request_markdown(path, md)
            .expect("starter presentation-request parses");
        assert_eq!(req_note.request_id, "sample-verifier");
        assert_eq!(req_note.client_id, "https://verifier.example.org");
        assert_eq!(
            req_note.response_uri.as_deref(),
            Some("https://verifier.example.org/oid4vp/direct_post")
        );
        assert_eq!(req_note.dcql_credential_id.as_deref(), Some("credential_1"));
        assert_eq!(
            req_note.requested_claims,
            vec!["given_name", "family_name", "address.region"]
        );

        let oid = req_note.to_oid4vp_request("nonce-fresh-123");
        assert_eq!(oid.nonce, "nonce-fresh-123");
        assert_eq!(oid.dcql_credential_id.as_deref(), Some("credential_1"));

        let receipt = SubmissionReceipt {
            submitted_at: "2026-11-26T01:23:45Z".into(),
            recipient: req_note.client_id.clone(),
            response_uri: req_note.response_uri.clone(),
            mode: "oid4vp_direct_post".into(),
            http_status: Some(200),
            form_id: Some("sample-verifier".into()),
            form_mapping_path: Some("forms/invoice.form-map.md".into()),
            request_path: Some(req_note.path.clone()),
            source_paths: vec![
                "profiles/me.md".into(),
                "credentials/pid.sd-jwt".into(),
            ],
            artifact_path: None,
            disclosed_fields: vec!["given_name".into(), "address.region".into()],
            payload_sha256: sha256_hex(b"vp_token=demo"),
            key_storage: "local_app_data".into(),
            holder_key_thumbprint: Some("abc123def456".into()),
            notes: Some("ローカル検証完了".into()),
        };
        let rel = submission_receipt_relative_path("2026-11-26", "Sample Verifier!");
        assert_eq!(rel, "submissions/2026-11-26-sample-verifier.md");
        let rendered = render_submission_receipt_markdown(&receipt);
        let fm = crate::okf::frontmatter_map(&rendered).unwrap().unwrap();
        assert_eq!(fm["type"], Value::String("submission-receipt".into()));
        assert_eq!(fm["mode"], Value::String("oid4vp_direct_post".into()));
        assert!(rendered.contains("[[profiles/me]]"));
        assert!(rendered.contains("[[credentials/pid.sd-jwt]]"));
        assert!(rendered.contains("[[forms/invoice.form-map]]"));
        assert!(rendered.contains("[[requests/sample-verifier.req]]"));
    }

    #[test]
    fn flow_document_docx_and_markdown_form_assist_roundtrip() {
        use ibis_doc_model::flow::{
            Block, ControlInfo, FlowDocument, FlowParagraph, FlowRun, FlowRunKind, FlowRunStyle,
            FormFieldData, FormFieldKind,
        };

        let (_, org_md) = starter_profile_markdown("organization");
        let profile = parse_profile_markdown("profiles/company.md", org_md).unwrap();

        // 1. Markdown `{{form:...}}` imported via `markdown::read_markdown`
        let md_src = "# 申請書\n\n会社名: {{form:organization.name}}\n\n登録番号: {{form:organization.invoice_number}}\n";
        let md_pres = crate::markdown::read_markdown(md_src.as_bytes()).expect("read markdown");
        let md_flow = md_pres.flow.as_ref().expect("markdown has FlowDocument");
        let (md_targets, md_eval) =
            evaluate_flow_form(md_flow, &[&profile], &[], Some("2026-11-26"));
        assert_eq!(md_targets.len(), 2);
        assert_eq!(md_eval.ready_count, 2);
        let (md_cmds, md_count) =
            build_flow_form_apply_commands(md_flow, &md_targets, &md_eval, false, true).unwrap();
        assert_eq!(md_count, 2);
        let mut md_doc = Document::new(md_pres);
        md_doc.execute(md_cmds).expect("apply markdown form");
        let exported_md =
            crate::markdown::export_markdown(md_doc.presentation().flow.as_ref().unwrap(), &[]);
        assert!(exported_md.contains("株式会社サンプル"));
        assert!(exported_md.contains("T1234567890123"));
        assert!(!exported_md.contains("{{form:"));

        // 2. DOCX content controls (PlainText + DatePicker + Legacy FORMTEXT) with 1-Undo apply
        let mut p1 = FlowParagraph {
            id: 1,
            ..Default::default()
        };
        let mut r_company = FlowRun::new(
            FlowRunKind::PlainText {
                text: "クリックして入力".into(),
                placeholder: true,
            },
            FlowRunStyle::default(),
        );
        r_company.control = Some(Box::new(ControlInfo {
            title: "会社名".into(),
            tag: "ibis.form.organization.name".into(),
            ..Default::default()
        }));
        p1.runs.push(r_company);

        let mut r_date = FlowRun::new(
            FlowRunKind::DatePicker {
                full_date: String::new(),
                date_format: "ggge年M月d日".into(),
                text: String::new(),
            },
            FlowRunStyle::default(),
        );
        r_date.control = Some(Box::new(ControlInfo {
            title: "作成日".into(),
            tag: "document.date".into(),
            ..Default::default()
        }));
        p1.runs.push(r_date);

        let r_legacy = FlowRun::new(
            FlowRunKind::FormField(FormFieldData {
                name: "postal_code".into(),
                enabled: true,
                calc_on_exit: false,
                kind: FormFieldKind::TextInput {
                    value: String::new(),
                    default: String::new(),
                    max_length: 10,
                    empty_result: false,
                },
            }),
            FlowRunStyle::default(),
        );
        p1.runs.push(r_legacy);

        let mut flow = FlowDocument::default();
        flow.body.push(Block::Paragraph(p1));
        let mut docx_pres = Presentation::default();
        docx_pres.flow = Some(Arc::new(flow));

        let docx_flow = docx_pres.flow.as_ref().unwrap();
        let (targets, eval) =
            evaluate_flow_form(docx_flow, &[&profile], &[], Some("2026-11-26"));
        assert_eq!(targets.len(), 3);
        assert_eq!(eval.ready_count, 3);
        let (cmds, applied) =
            build_flow_form_apply_commands(docx_flow, &targets, &eval, false, false).unwrap();
        assert_eq!(applied, 3);

        let mut docx_doc = Document::new(docx_pres);
        docx_doc.execute(cmds).expect("apply docx controls");
        let after = docx_doc.presentation().flow.as_ref().unwrap();
        let Block::Paragraph(para) = &after.body[0] else {
            panic!("expected paragraph");
        };
        assert!(matches!(
            &para.runs[0].kind,
            FlowRunKind::PlainText { text, placeholder: false } if text == "株式会社サンプル"
        ));
        assert!(matches!(
            &para.runs[1].kind,
            FlowRunKind::DatePicker { text, .. } if text == "令和8年11月26日"
        ));
        assert!(matches!(
            &para.runs[2].kind,
            FlowRunKind::FormField(FormFieldData {
                kind: FormFieldKind::TextInput { value, .. },
                ..
            }) if value == "100-0001"
        ));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn pdf_acroform_form_assist_roundtrip() {
        fn build_minimal_acroform_pdf() -> Vec<u8> {
            let objects: Vec<&[u8]> = vec![
                b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R 5 0 R] >> >>\nendobj\n",
                b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
                b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Annots [4 0 R 5 0 R] >>\nendobj\n",
                b"4 0 obj\n<< /Type /Annot /Subtype /Widget /FT /Tx /T (company_name) /Rect [50 700 300 720] /P 3 0 R /MaxLen 40 >>\nendobj\n",
                b"5 0 obj\n<< /Type /Annot /Subtype /Widget /FT /Tx /T (postal_code) /Rect [50 660 200 680] /P 3 0 R /MaxLen 10 >>\nendobj\n",
            ];
            let mut out = Vec::from(&b"%PDF-1.7\n"[..]);
            let mut offsets = Vec::new();
            for obj in &objects {
                offsets.push(out.len());
                out.extend_from_slice(obj);
            }
            let xref_pos = out.len();
            out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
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

        let pdf_bytes = build_minimal_acroform_pdf();
        let (_, org_md) = starter_profile_markdown("organization");
        let profile = parse_profile_markdown("profiles/company.md", org_md).unwrap();

        let (is_pdfa2b, targets) = inspect_pdf_form_fields(pdf_bytes.clone()).expect("inspect pdf");
        assert!(!is_pdfa2b);
        assert_eq!(targets.len(), 2);

        let eval = evaluate_pdf_form(&targets, &[&profile], &[], Some("2026-11-26"));
        assert_eq!(eval.ready_count, 2);

        let mut fill_map = BTreeMap::new();
        for field in &eval.fields {
            if let Some(val) = &field.proposed_display {
                fill_map.insert(field.id.clone(), val.clone());
            }
        }
        let (filled_bytes, applied) = fill_pdf_form_values(pdf_bytes, &fill_map).expect("fill pdf");
        assert_eq!(applied, 2);

        // Re-inspect filled PDF and confirm both UTF-16BE Japanese & ASCII values persisted!
        let (_, after_targets) = inspect_pdf_form_fields(filled_bytes).expect("re-inspect pdf");
        let after_map: BTreeMap<String, String> = after_targets
            .into_iter()
            .map(|t| (t.name, t.current_value))
            .collect();
        assert_eq!(
            after_map.get("company_name").map(String::as_str),
            Some("株式会社サンプル")
        );
        assert_eq!(
            after_map.get("postal_code").map(String::as_str),
            Some("100-0001")
        );
    }
}


