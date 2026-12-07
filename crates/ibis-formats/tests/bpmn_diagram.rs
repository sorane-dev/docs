// SPDX-License-Identifier: AGPL-3.0-only

use ibis_formats::markdown::{
    export_presentation_to_markdown, open_markdown, open_markdown_presentation,
};
use ibis_formats::{SaveOptions, bpmn, extract, open};

const XML: &str = include_str!("bpmn/workflow.bpmn");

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
