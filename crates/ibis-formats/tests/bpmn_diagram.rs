// SPDX-License-Identifier: AGPL-3.0-only

use ibis_formats::markdown::{
    export_presentation_to_markdown, open_markdown, open_markdown_presentation,
};
use ibis_formats::{SaveOptions, bpmn, extract, open};

const XML: &str = include_str!("bpmn/workflow.bpmn");
const YAML_MARKDOWN: &str = include_str!("bpmn/approval.md");

#[test]
fn opens_and_exports_bpmn_di() {
    let bytes = XML.as_bytes();
    assert!(bpmn::is_bpmn(bytes));
    assert!(!bpmn::is_bpmn(
        b"<other xmlns:m='http://www.omg.org/spec/BPMN/20100524/MODEL'/>"
    ));
    let display = extract::export_svg(Some("bpmn"), bytes).unwrap().unwrap();
    assert!(display.contains("申請の確認 &amp; 登録"));
    assert!(display.contains("申請データ"));
    assert!(display.contains("stroke-dasharray=\"7 4\""));
    assert!(display.contains("117.00,149.00 175.00,149.00"));
    let opened = open(bytes.to_vec()).unwrap();
    assert_eq!(opened.presentation.media.len(), 1);
    let md = export_presentation_to_markdown(&opened.presentation).unwrap();
    assert!(md.contains(XML.trim_end()));
}

#[test]
fn bpmn_fence_round_trips_in_docx_and_pptx() {
    let markdown = bpmn::to_markdown(XML.as_bytes()).unwrap();
    for reader in [open_markdown, open_markdown_presentation] {
        let opened = reader(markdown.clone().into_bytes()).unwrap();
        assert_eq!(opened.presentation.media.len(), 1);
        let saved = opened
            .source
            .save(&opened.presentation, SaveOptions::default())
            .unwrap();
        let reopened = open(saved).unwrap();
        let exported = export_presentation_to_markdown(&reopened.presentation).unwrap();
        assert!(exported.contains("```bpmn\n"));
        assert!(exported.contains(XML.trim_end()));
    }
}

#[test]
fn bpmn_without_layout_keeps_its_source() {
    let xml = r#"<definitions xmlns="http://www.omg.org/spec/BPMN/20100524/MODEL" targetNamespace="urn:example"/>"#;
    assert!(bpmn::to_svg(xml.as_bytes()).is_err());
    let markdown = bpmn::to_markdown(xml.as_bytes()).unwrap();
    let opened = open_markdown(markdown.into_bytes()).unwrap();
    assert!(opened.presentation.media.is_empty());
    let exported = export_presentation_to_markdown(&opened.presentation).unwrap();
    assert!(exported.contains("```bpmn\n"));
    assert!(exported.contains(xml));
}

#[test]
fn bpmn_yaml_exports_model_and_complete_di() {
    let xml = bpmn::yaml_markdown_to_xml(YAML_MARKDOWN).unwrap();
    let model = roxmltree::Document::parse(&xml).unwrap();
    let with_id = |id| {
        model
            .descendants()
            .find(|node| node.attribute("id") == Some(id))
            .unwrap()
    };
    assert_eq!(
        with_id("application").attribute("isExecutable"),
        Some("false")
    );
    assert_eq!(with_id("check").tag_name().name(), "userTask");
    assert_eq!(
        with_id("check").attribute("name"),
        Some("書類の確認 & 登録")
    );
    assert_eq!(with_id("complete").attribute("default"), Some("return"));
    assert_eq!(with_id("Flow_1").attribute("sourceRef"), Some("received"));
    assert!(
        with_id("review")
            .children()
            .any(|node| { node.has_tag_name("flowNodeRef") && node.text() == Some("check") })
    );
    assert!(model.descendants().any(|node| {
        node.has_tag_name("conditionExpression") && node.text() == Some("missing < 1")
    }));
    for (tag, count) in [("BPMNShape", 7), ("BPMNEdge", 4)] {
        assert_eq!(
            model
                .descendants()
                .filter(|node| node.has_tag_name(tag))
                .count(),
            count
        );
    }
    let svg = bpmn::to_svg(xml.as_bytes()).unwrap();
    assert!(svg.contains("書類の確認") && svg.contains("登録"));
    assert!(svg.contains("いいえ"));
}

#[test]
fn bpmn_yaml_fence_round_trips_in_docx_and_pptx() {
    let original_fence = YAML_MARKDOWN.split_once("\n\n").unwrap().1.trim_end();
    for reader in [open_markdown, open_markdown_presentation] {
        let opened = reader(YAML_MARKDOWN.as_bytes().to_vec()).unwrap();
        assert_eq!(opened.presentation.media.len(), 1);
        let saved = opened
            .source
            .save(&opened.presentation, SaveOptions::default())
            .unwrap();
        let reopened = open(saved).unwrap();
        let exported = export_presentation_to_markdown(&reopened.presentation).unwrap();
        assert!(exported.contains(original_fence), "{exported}");
    }
}

#[test]
fn bpmn_yaml_parallel_flows_and_generated_ids_are_preserved() {
    let source = r#"
process: { id: BPMNDiagram_1 }
nodes:
  - { id: begin, type: startEvent }
  - { id: split, type: parallelGateway }
  - { id: verify, type: manualTask }
  - { id: verify_di, type: serviceTask }
  - { id: join, type: parallelGateway }
  - { id: finish, type: endEvent }
flows:
  - { from: begin, to: split }
  - { id: Flow_1, from: split, to: verify }
  - { from: split, to: verify_di }
  - { from: verify, to: join }
  - { from: verify_di, to: join }
  - { from: join, to: finish }
"#;
    let xml = bpmn::yaml_to_xml(source).unwrap();
    assert_eq!(xml, bpmn::yaml_to_xml(source).unwrap());
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let mut ids = std::collections::HashSet::new();
    for id in doc.descendants().filter_map(|node| node.attribute("id")) {
        assert!(ids.insert(id), "duplicate XML id {id}");
    }
    assert_eq!(
        doc.descendants()
            .filter(|node| node.has_tag_name("parallelGateway"))
            .count(),
        2
    );
    assert_eq!(
        doc.descendants()
            .filter(|node| node.has_tag_name("BPMNEdge"))
            .count(),
        6
    );
    assert!(bpmn::to_svg(xml.as_bytes()).unwrap().contains(">+</text>"));
}

#[test]
fn invalid_bpmn_yaml_stays_editable_and_reports_export_error() {
    let missing_endpoint = YAML_MARKDOWN.replace("to: returned", "to: unknown");
    let error = bpmn::yaml_markdown_to_xml(&missing_endpoint).unwrap_err();
    assert!(error.to_string().contains("Unknown BPMN flow endpoint"));
    for reader in [open_markdown, open_markdown_presentation] {
        let opened = reader(missing_endpoint.as_bytes().to_vec()).unwrap();
        assert!(opened.presentation.media.is_empty());
        let saved = opened
            .source
            .save(&opened.presentation, SaveOptions::default())
            .unwrap();
        let reopened = open(saved).unwrap();
        let exported = export_presentation_to_markdown(&reopened.presentation).unwrap();
        assert!(exported.contains("from: complete, to: unknown"));
        assert!(exported.contains("```bpmn-yaml"), "{exported}");
    }

    for invalid in [
        YAML_MARKDOWN.replace("lane: intake", "lane: unknown"),
        YAML_MARKDOWN.replace("default: return", "default: check"),
        YAML_MARKDOWN.replace("id: check,", "id: received,"),
        YAML_MARKDOWN.replace("name: 申請受付", "name: 申請受付, name: 審査"),
        YAML_MARKDOWN.replace("type: userTask", "type: userTask, angle: 45"),
        format!("{YAML_MARKDOWN}\n{YAML_MARKDOWN}"),
    ] {
        assert!(bpmn::yaml_markdown_to_xml(&invalid).is_err(), "{invalid}");
    }
}
