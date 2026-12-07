// SPDX-License-Identifier: AGPL-3.0-only

use ibis_formats::markdown::{
    export_presentation_to_markdown, open_markdown, open_markdown_presentation,
    open_markdown_with_base_dir,
};
use ibis_formats::{SaveOptions, open};

const API: &str = r#"openapi: 3.1.0
info: { title: 申請受付 API, version: '1' }
security:
  - staffToken: []
paths:
  /applications:
    parameters:
      - { in: query, name: locale, schema: { type: string } }
    post:
      operationId: submitApplication
      summary: 申請を提出する
      parameters:
        - { in: query, name: locale, required: true, schema: { type: string } }
      requestBody:
        required: true
        content:
          application/json:
            schema: { $ref: '#/components/schemas/Request' }
            example: { applicationId: A-001 }
      responses:
        '201': { description: 受理 }
        '409': { description: 重複 }
components:
  schemas:
    Request:
      type: object
      required: [applicationId]
      properties:
        applicationId: { type: string }
"#;

#[test]
fn openapi_operation_and_schema_round_trip_in_docs_and_slides() {
    let source = format!("```openapi operation=submitApplication\n{API}```");
    let schema = "```json-schema\n# Source comment\ntitle: 申請\ntype: object\nrequired: [status]\nproperties:\n  status: { type: string, enum: [accepted, returned] }\n```";
    for reader in [open_markdown, open_markdown_presentation] {
        let opened = reader(format!("# 設計\n\n{source}\n\n{schema}\n").into_bytes()).unwrap();
        assert_eq!(opened.presentation.media.len(), 2);
        let svg = std::str::from_utf8(&opened.presentation.media[0].data).unwrap();
        for text in [
            "POST /applications",
            "staffToken",
            "locale",
            "applicationId: string (required)",
            "Example",
            "A-001",
            "201",
            "重複",
        ] {
            assert!(svg.contains(text), "{text} missing in {svg}");
        }
        assert_eq!(svg.matches("locale").count(), 1);
        let svg = std::str::from_utf8(&opened.presentation.media[1].data).unwrap();
        assert!(svg.contains("status"));
        let bytes = opened
            .source
            .save(&opened.presentation, SaveOptions::default())
            .unwrap();
        let reopened = open(bytes).unwrap();
        let exported = export_presentation_to_markdown(&reopened.presentation).unwrap();
        assert!(exported.contains(&source), "{exported}");
        assert!(exported.contains(schema), "{exported}");
    }
}

#[test]
fn openapi_file_references_are_confined_and_bad_references_remain_editable() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("example");
    std::fs::create_dir(&base).unwrap();
    let api = API.replace("#/components/schemas/Request", "request.yaml#/entry");
    std::fs::write(base.join("api.yaml"), &api).unwrap();
    std::fs::write(
        base.join("request.yaml"),
        "entry: { type: object, properties: { card: { type: string } } }",
    )
    .unwrap();
    std::fs::write(
        temp.path().join("outside.yaml"),
        "entry: { type: object, properties: { forbidden: { type: string } } }",
    )
    .unwrap();
    let source = "```openapi src=api.yaml operation=submitApplication\n```";
    let check = || {
        let opened = open_markdown_with_base_dir(source.as_bytes().to_vec(), Some(&base)).unwrap();
        let svg = std::str::from_utf8(&opened.presentation.media[0].data)
            .unwrap()
            .to_owned();
        let exported = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert!(exported.contains(source), "{exported}");
        svg
    };
    assert!(check().contains("card: string"));
    for path in [
        "../outside.yaml#/entry",
        "https://example.test/schema.json#/entry",
    ] {
        std::fs::write(
            base.join("api.yaml"),
            api.replace("request.yaml#/entry", path),
        )
        .unwrap();
        let svg = check();
        assert!(svg.contains("Specification preview unavailable"));
        assert!(!svg.contains("forbidden"));
    }
}
