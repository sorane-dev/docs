// SPDX-License-Identifier: AGPL-3.0-only
use ibis_formats::{form_template, read_docx, student_record};
use serde_json::{Value, json};

const TEMPLATE: &[u8] =
    include_bytes!("../../../test/fixtures/docx-form/elementary-school-template.docx");

fn inputs() -> (Value, Value) {
    (
        serde_json::from_str(include_str!("../../../test/fixtures/docx-form/form.json")).unwrap(),
        serde_json::from_str(include_str!("../../../test/fixtures/docx-form/record.json")).unwrap(),
    )
}

#[test]
fn fills_repeated_names_and_preserves_multiline_value() {
    let counts = form_template::inspect(TEMPLATE).unwrap();
    assert_eq!(counts["pupil.name"], 4);
    let (definition, mut data) = inputs();
    data["data"]["pupil.name"] = json!("青葉 <遥> & 葵");
    let bytes = form_template::fill(TEMPLATE, &definition, &data).unwrap();
    let flow = read_docx(&bytes).unwrap().flow.unwrap();
    let extracted = student_record::extract(&flow).unwrap();
    assert_eq!(extracted.name.text, "青葉 <遥> & 葵");
    assert_eq!(extracted.birth_date.text, "平成31年4月2日");
    assert_eq!(
        extracted.next_school.text,
        "架空市立そよかぜ中学校\n架空市ひなた町１丁目"
    );
    let repetitions = flow.body.iter().filter(|block| {
        matches!(block, ibis_doc_model::Block::Paragraph(p)
            if p.runs.iter().any(|r| matches!(&r.kind, ibis_doc_model::FlowRunKind::Text(s) if s.contains("青葉 <遥> & 葵"))))
    }).count();
    assert_eq!(repetitions, 3);
}

#[test]
fn rejects_wrong_version_invalid_date_and_missing_field() {
    let (definition, mut data) = inputs();
    data["form"]["version"] = json!(2);
    assert!(form_template::fill(TEMPLATE, &definition, &data).is_err());
    data["form"]["version"] = json!(1);
    data["data"]["pupil.birthDate"] = json!("2019-02-29");
    assert!(form_template::fill(TEMPLATE, &definition, &data).is_err());
    data["data"]
        .as_object_mut()
        .unwrap()
        .remove("pupil.birthDate");
    assert!(form_template::fill(TEMPLATE, &definition, &data).is_err());
}

#[test]
fn generates_two_complete_school_records_with_the_same_form() {
    const TEMPLATE: &[u8] =
        include_bytes!("../../../test/fixtures/docx-form/full-school-record/template.docx");
    let definition: Value = serde_json::from_str(include_str!(
        "../../../test/fixtures/docx-form/full-school-record/form.json"
    ))
    .unwrap();
    let sources = [
        (
            include_str!("../../../test/fixtures/docx-form/full-school-record/record-a.json"),
            "紅葉 葵",
            "架空市立そよかぜ中学校",
            "班の意見を整理して",
        ),
        (
            include_str!("../../../test/fixtures/docx-form/full-school-record/record-b.json"),
            "青葉 凪",
            "架空市立みずき中学校",
            "図書委員会で貸出の分担を",
        ),
    ];
    assert_eq!(form_template::inspect(TEMPLATE).unwrap().len(), 372);
    for (source, name, school, remarks) in sources {
        let data = serde_json::from_str(source).unwrap();
        let generated = form_template::fill(TEMPLATE, &definition, &data).unwrap();
        let flow = read_docx(&generated).unwrap().flow.unwrap();
        let record = student_record::extract(&flow).unwrap();
        assert_eq!(record.name.text, name);
        assert!(record.next_school.text.starts_with(school));
        let all = ibis_doc_model::flow_command::all_paragraphs(&flow);
        assert!(all.iter().any(|p| {
            p.runs.iter().any(|r|
            matches!(&r.kind, ibis_doc_model::FlowRunKind::Text(value) if value.contains(remarks))
        )
        }));
    }
}

#[test]
fn rejects_a_flat_key_that_duplicates_a_nested_value() {
    let (definition, mut data) = inputs();
    data["data"]["pupil"] = json!({"name": "duplicate"});
    assert!(form_template::fill(TEMPLATE, &definition, &data).is_err());
}

#[test]
fn yaml_matches_json_and_refuses_over_the_visible_grapheme_limit_in_both_outputs() {
    let (mut definition, mut data) = inputs();
    definition["fields"]["pupil.name"] = json!({"type": "text", "maxChars": 2});
    data["data"]["pupil.name"] = json!("か\u{3099}嵜\u{e0100}余分");
    // Over the limit: both outputs refuse the record instead of cutting it.
    assert!(form_template::fill(TEMPLATE, &definition, &data).is_err());
    assert!(form_template::fill_html("<p>{{pupil.name}}</p>", &definition, &data).is_err());
    // Two visible characters (each with a combining mark or a variation selector) are within maxChars 2 and are written whole.
    data["data"]["pupil.name"] = json!("か\u{3099}嵜\u{e0100}");
    let result = form_template::fill(TEMPLATE, &definition, &data).unwrap();
    let flow = read_docx(&result).unwrap().flow.unwrap();
    assert_eq!(
        student_record::extract(&flow).unwrap().name.text,
        "か\u{3099}嵜\u{e0100}"
    );
    assert_eq!(
        form_template::fill_html("<p>{{pupil.name}}</p>", &definition, &data).unwrap(),
        "<p>か\u{3099}嵜\u{e0100}</p>"
    );

    let yaml = include_str!("../../../test/fixtures/docx-form/full-school-record/record-b.yaml");
    let json = include_str!("../../../test/fixtures/docx-form/full-school-record/record-b.json");
    assert_eq!(
        form_template::parse_input(yaml, true).unwrap(),
        form_template::parse_input(json, false).unwrap()
    );
    assert!(form_template::parse_input("name: one\nname: two", true).is_err());
}

#[test]
fn html_escapes_inserted_text_and_rejects_unknown_markers() {
    let (definition, mut data) = inputs();
    data["data"]["pupil.name"] = json!("海 <川> & 山");
    assert_eq!(
        form_template::fill_html("<p>{{pupil.name}}</p>", &definition, &data).unwrap(),
        "<p>海 &lt;川&gt; &amp; 山</p>"
    );
    assert!(form_template::fill_html("<p>{{unknown}}</p>", &definition, &data).is_err());
}

#[test]
fn preflight_reports_limits_for_used_fields_without_exposing_values() {
    let (mut definition, mut data) = inputs();
    definition["fields"]["pupil.name"] = json!({"type": "text", "maxChars": 2});
    definition["fields"]["nextSchool"] = json!({"type": "text", "maxChars": 2});
    data["data"]["pupil.name"] = json!("嵜\u{e0100}か\u{3099}余分");
    data["data"]["nextSchool"] = json!("山中学校");
    let layout = "<p>{{pupil.name}}</p><p>{{pupil.name}}</p>";
    // A variation selector and a combining mark belong to the character before them: the name is 4 characters, not 6.
    assert_eq!(
        form_template::html_too_long_fields(layout, &definition, &data).unwrap(),
        [form_template::TooLong {
            field_id: "pupil.name".into(),
            chars: 4,
            max_chars: 2,
        }]
    );
    let error = form_template::fill_html(layout, &definition, &data).unwrap_err().to_string();
    assert!(error.contains("pupil.name (4 characters, maxChars 2)"), "{error}");
    assert!(!error.contains("嵜"), "the error does not show the value: {error}");
    assert_eq!(form_template::too_long_fields(&definition, &data).unwrap().len(), 2);
    assert!(form_template::fill(TEMPLATE, &definition, &data).is_err());
    // At the limit is allowed, and line breaks are not counted.
    data["data"]["pupil.name"] = json!("嵜\u{e0100}\nか\u{3099}");
    data["data"]["nextSchool"] = json!("山中");
    assert!(form_template::too_long_fields(&definition, &data).unwrap().is_empty());
    assert_eq!(
        form_template::fill_html(layout, &definition, &data).unwrap(),
        "<p>嵜\u{e0100}\nか\u{3099}</p><p>嵜\u{e0100}\nか\u{3099}</p>"
    );
    assert!(form_template::fill(TEMPLATE, &definition, &data).is_ok());
}

#[test]
fn municipal_notice_fixture_refuses_only_the_overlong_note() {
    const LAYOUT: &str =
        include_str!("../../../test/fixtures/docx-form/enrollment-notice/layout.html");
    let definition = form_template::parse_input(
        include_str!("../../../test/fixtures/docx-form/enrollment-notice/form.yaml"),
        true,
    )
    .unwrap();
    let data = form_template::parse_input(
        include_str!("../../../test/fixtures/docx-form/enrollment-notice/record.yaml"),
        true,
    )
    .unwrap();
    let too_long = form_template::html_too_long_fields(LAYOUT, &definition, &data).unwrap();
    assert_eq!(too_long.len(), 1);
    assert_eq!(too_long[0].field_id, "notice.note");
    assert_eq!(too_long[0].max_chars, 40);
    assert!(form_template::fill_html(LAYOUT, &definition, &data).is_err());
    let mut data = data;
    data["data"]["notice"]["note"] = json!("入学説明会の日程は、後日学校からお知らせします。");
    let html = form_template::fill_html(LAYOUT, &definition, &data).unwrap();
    assert!(html.contains("架空市立みずき中学校"));
    assert!(html.contains("後日学校からお知らせします。"));
}

#[test]
fn tagged_fields_map_to_their_first_body_occurrence() {
    let flow = read_docx(TEMPLATE).unwrap().flow.unwrap();
    let positions = form_template::field_positions(&flow);
    let at = positions["pupil.name"];
    let paragraph = ibis_doc_model::flow_command::paragraph(&flow, at.para).unwrap();
    let mut offset = 0;
    let found = paragraph
        .runs
        .iter()
        .find(|run| {
            if run
                .control
                .as_ref()
                .is_some_and(|c| c.tag == "ibis.form.pupil.name")
            {
                return true;
            }
            offset += run.len();
            false
        })
        .unwrap();
    assert_eq!(at.offset, offset);
    assert!(found.control.is_some());
    assert_eq!(
        positions.len(),
        form_template::inspect(TEMPLATE).unwrap().len()
    );
}

#[test]
fn saved_template_snapshot_refuses_the_overlong_sixth_grade_remarks() {
    const DOCX: &[u8] =
        include_bytes!("../../../test/fixtures/docx-form/full-school-record/template.docx");
    let opened = ibis_formats::open(DOCX).unwrap();
    let template = opened
        .source
        .save(&opened.presentation, ibis_formats::SaveOptions::default())
        .unwrap();
    assert_eq!(template, DOCX);
    let definition = form_template::parse_input(
        include_str!("../../../test/fixtures/docx-form/full-school-record/form.yaml"),
        true,
    )
    .unwrap();
    let mut data = form_template::parse_input(
        include_str!("../../../test/fixtures/docx-form/full-school-record/record-b.yaml"),
        true,
    )
    .unwrap();
    data["data"]["grades"]["6"]["remarks"] = json!("図書委員会の活動を振り返った。".repeat(15));
    let warnings = form_template::too_long_fields(&definition, &data).unwrap();
    assert_eq!(
        warnings,
        [form_template::TooLong {
            field_id: "grades.6.remarks".into(),
            chars: 225,
            max_chars: 160,
        }]
    );
    let error = form_template::fill(&template, &definition, &data).unwrap_err().to_string();
    assert!(error.contains("grades.6.remarks (225 characters, maxChars 160)"), "{error}");
    let flow = opened.presentation.flow.unwrap();
    let target = form_template::field_positions(&flow)[&warnings[0].field_id];
    let paragraph = ibis_doc_model::flow_command::paragraph(&flow, target.para).unwrap();
    assert!(paragraph.runs.iter().any(|run| {
        run.control
            .as_ref()
            .is_some_and(|c| c.tag == "ibis.form.grades.6.remarks")
    }));
}

#[test]
fn detailed_school_record_round_trips_through_markdown() {
    use ibis_formats::markdown::{export_docx_to_markdown, import_markdown_to_docx_bytes};
    use sha2::{Digest, Sha256};

    let original = include_bytes!("../../../test/fixtures/docx-form/full-school-record/template.docx");
    let markdown = export_docx_to_markdown(original).unwrap();
    let rebuilt = import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap();
    let counts = form_template::inspect(original).unwrap();
    assert_eq!(form_template::inspect(&rebuilt).unwrap(), counts);
    assert_eq!(
        form_template::inspect_markdown(markdown.as_bytes()).unwrap(),
        counts
    );
    assert_eq!(counts.len(), 372);
    assert_eq!(counts.values().sum::<usize>(), 388);
    let source_flow = read_docx(original).unwrap().flow.unwrap();
    let rebuilt_flow = read_docx(&rebuilt).unwrap().flow.unwrap();
    let page_geometry = |page: &ibis_doc_model::PageSetup| {
        (page.size, page.top, page.right, page.bottom, page.left, page.doc_grid_type)
    };
    assert_eq!(page_geometry(&source_flow.page), page_geometry(&rebuilt_flow.page));
    let table_geometry = |flow: &ibis_doc_model::FlowDocument| {
        flow.body.iter().filter_map(|block| {
            let ibis_doc_model::Block::Table(table) = block else { return None };
            let rows = table.rows.iter().map(|row| {
                let cells = row.cells.iter().map(|cell| (cell.span, cell.merge, cell.anchor))
                    .collect::<Vec<_>>();
                (row.height, row.header, cells)
            }).collect::<Vec<_>>();
            Some((table.columns.clone(), table.align, rows))
        }).collect::<Vec<_>>()
    };
    let original_tables = table_geometry(&source_flow);
    assert_eq!(original_tables.len(), 12);
    assert_eq!(table_geometry(&rebuilt_flow), original_tables);

    let mut definition = form_template::parse_input(
        include_str!("../../../test/fixtures/docx-form/full-school-record/form.yaml"), true,
    ).unwrap();
    let record = form_template::parse_input(
        include_str!("../../../test/fixtures/docx-form/full-school-record/record-b.yaml"), true,
    ).unwrap();
    let expected = form_template::fill(original, &definition, &record).unwrap();
    let fill = |template: &str, definition: &Value| {
        form_template::fill_markdown(template.as_bytes(), definition, &record)
    };
    assert!(fill(&markdown, &definition).is_err());
    definition["markdownTemplateSha256"] =
        json!(format!("{:x}", Sha256::digest(markdown.as_bytes())));
    assert!(fill(&format!("{markdown}\n"), &definition).is_err());
    let actual = fill(&markdown, &definition).unwrap();
    let expected = read_docx(&expected).unwrap().flow.unwrap();
    let actual = read_docx(&actual).unwrap().flow.unwrap();
    let table_text = |flow: &ibis_doc_model::FlowDocument| {
        flow.body.iter().filter_map(|block| {
            let ibis_doc_model::Block::Table(table) = block else { return None };
            Some(table.rows.iter().flat_map(|row| &row.cells).map(|cell| {
                cell.blocks.iter().filter_map(|block| match block {
                    ibis_doc_model::Block::Paragraph(p) => Some(p.text()),
                    _ => None,
                }).collect::<Vec<_>>().join(" ").split_whitespace().collect::<Vec<_>>().join(" ")
            }).collect::<Vec<_>>())
        }).collect::<Vec<_>>()
    };
    assert_eq!(table_text(&actual), table_text(&expected));
    let expected = student_record::extract(&expected).unwrap();
    let actual = student_record::extract(&actual).unwrap();
    assert_eq!(actual.name.text, expected.name.text);
    assert_eq!(actual.next_school.text, expected.next_school.text);
}


#[test]
fn markdown_form_marker_preserves_repetitions_and_escaped_literals() {
    use ibis_formats::markdown::{export_docx_to_markdown, import_markdown_to_docx_bytes};

    let source = br"Name: **{{form:pupil.name}}** / {{form:pupil.name}} / \{{form:literal}} / `{{form:code}}`.";
    let docx = import_markdown_to_docx_bytes(source).unwrap();
    let counts = form_template::inspect(&docx).unwrap();
    assert_eq!(counts.len(), 1);
    assert_eq!(counts["pupil.name"], 2);
    let markdown = export_docx_to_markdown(&docx).unwrap();
    let rebuilt = import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap();
    assert_eq!(form_template::inspect(&rebuilt).unwrap(), counts);
}
