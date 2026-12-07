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
fn acceptance_scenarios_and_decisions_keep_their_sources() {
    let gherkin = "```gherkin tag=REQ_014\n# language: ja\n機能: 申請の受付\n\n  @REQ_014\n  シナリオ: 最初の提出\n    前提 申請 ID が未登録\n    もし 申請を提出する\n    ならば 受付番号が付く\n\n  @REQ_015\n  シナリオ: 再提出の扱い\n    前提 申請 ID が登録済み\n    ならば 二重登録しない\n```";
    let decision = "```decision-table\ntitle: 書類の確認\nhit_policy: FIRST\ninputs: [本人確認, 添付]\noutputs: [判定]\nrules:\n  - when: [\"true\", \"true\"]\n    then: [受付]\n  - when: [\"-\", \"-\"]\n    then: [差し戻し]\n```";
    let dmn = r#"```dmn decision=receipt
<definitions xmlns="https://www.omg.org/spec/DMN/20191111/MODEL/" id="def" name="受付" namespace="urn:example">
  <decision id="receipt" name="受付可否">
    <decisionTable id="rules" hitPolicy="FIRST">
      <input id="i1" label="書類あり"><inputExpression id="e1"><text>complete</text></inputExpression></input>
      <output id="o1" name="decision"/>
      <rule id="r1"><inputEntry id="ie1"><text>true</text></inputEntry><outputEntry id="oe1"><text>"受付"</text></outputEntry></rule>
    </decisionTable>
  </decision>
</definitions>
```"#;
    let source = format!("# レビュー\n\n{gherkin}\n\n{decision}\n\n{dmn}\n");
    for reader in [open_markdown, open_markdown_presentation] {
        let opened = reader(source.as_bytes().to_vec()).unwrap();
        assert_eq!(opened.presentation.media.len(), 3);
        let svg =
            |index: usize| std::str::from_utf8(&opened.presentation.media[index].data).unwrap();
        assert!(svg(0).contains("最初の提出"), "{}", svg(0));
        assert!(svg(0).contains("@REQ_014"));
        assert!(!svg(0).contains("再提出の扱い"));
        assert!(svg(1).contains("Hit policy  FIRST") && svg(1).contains("差し戻し"));
        assert!(svg(2).contains("受付可否"), "{}", svg(2));
        assert!(svg(2).contains("書類あり"));
        let saved = opened
            .source
            .save(&opened.presentation, SaveOptions::default())
            .unwrap();
        let reopened = open(saved).unwrap();
        let exported = export_presentation_to_markdown(&reopened.presentation).unwrap();
        for fence in [gherkin, decision, dmn] {
            assert!(exported.contains(fence), "{exported}");
        }
    }
}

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
fn traceability_checks_adr_anchors_and_scenario_tags() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("adr.md"),
        "# 受付の重複を防ぐ {#ADR_014}\n\n```text\n# Example {#EXAMPLE}\n```\n",
    )
    .unwrap();
    std::fs::write(
        temp.path().join("acceptance.feature"),
        "Feature: Intake\n\n  @REQ_014\n  Scenario: Submit application\n    Then it has a receipt\n",
    ).unwrap();
    let source = r#"```traceability
title: 受付の追跡
requirements:
  - id: REQ_014
    title: 受付番号を付ける
    decisions: ["adr.md#ADR_014"]
    tests: ["acceptance.feature#REQ_014"]
  - id: REQ_015
    title: 差し戻す
    decisions: ["adr.md#EXAMPLE"]
```"#;
    let opened =
        open_markdown_with_base_dir(source.as_bytes().to_vec(), Some(temp.path())).unwrap();
    let svg = std::str::from_utf8(&opened.presentation.media[0].data).unwrap();
    assert!(svg.contains("1 without an acceptance test"));
    assert_eq!(svg.matches(">Found</text>").count(), 2, "{svg}");
    assert!(svg.contains("Fragment not found"));
    let exported = export_presentation_to_markdown(&opened.presentation).unwrap();
    assert!(exported.contains(source), "{exported}");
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

#[test]
fn database_and_architecture_fences_round_trip_with_their_views() {
    let dbml = r#"```dbml table=submissions
Table applicants {
  id bigint [pk]
}
Table submissions {
  id bigint [pk]
  applicant_id bigint [not null, ref: > applicants.id]
  indexes {
    (applicant_id, id) [unique]
  }
}
```"#;
    let sql = r#"```sql-ddl dialect=sqlite table=submissions
CREATE TABLE submissions (id INTEGER PRIMARY KEY, receipt TEXT NOT NULL UNIQUE);
CREATE INDEX submission_receipt ON submissions (receipt);
```"#;
    let architecture = r#"```structurizr view=IntakeContainers
{
  "model": {
    "people": [{"id": "1", "name": "申請者", "relationships": [
      {"id": "4", "sourceId": "1", "destinationId": "3", "description": "申請 | 確認"}
    ]}],
    "softwareSystems": [{"id": "2", "name": "受付システム", "containers": [
      {"id": "3", "name": "受付 API", "technology": "Rust"}
    ]}]
  },
  "views": {
    "systemContextViews": [{"key": "IntakeContext", "softwareSystemId": "2",
      "elements": [{"id": "1"}, {"id": "2"}]}],
    "containerViews": [{"key": "IntakeContainers", "softwareSystemId": "2",
      "elements": [{"id": "1"}, {"id": "3"}], "relationships": [{"id": "4"}]}]
  }
}
```"#;
    let wavedrom = r#"```wavedrom
{signal: [
  {name: 'clk', wave: 'p.....'},
  {name: 'req & ack', wave: '01..0.'}, // JSON5 comment
]}
```"#;
    let fences = [dbml, sql, architecture, wavedrom];
    let input = fences.join("\n\n");
    for reader in [open_markdown, open_markdown_presentation] {
        let opened = reader(input.as_bytes().to_vec()).unwrap();
        assert_eq!(opened.presentation.media.len(), fences.len());
        let svg =
            |index: usize| std::str::from_utf8(&opened.presentation.media[index].data).unwrap();
        for (index, labels) in [
            ["not null", "applicants.id", "[unique]"],
            ["PRIMARY KEY", "NOT NULL", "submission_receipt"],
            ["受付システム", "受付 API", "申請 | 確認"],
            ["<svg", "clk", "req &amp; ack"],
        ]
        .iter()
        .enumerate()
        {
            for label in labels {
                assert!(
                    svg(index).contains(label),
                    "Missing {label} in {}",
                    svg(index)
                );
            }
        }
        let saved = opened
            .source
            .save(&opened.presentation, SaveOptions::default())
            .unwrap();
        let reopened = open(saved).unwrap();
        let exported = export_presentation_to_markdown(&reopened.presentation).unwrap();
        for fence in fences {
            assert!(exported.contains(fence), "{exported}");
        }
    }
}

#[test]
fn invalid_waveform_and_sql_are_reported_inside_the_document() {
    let source = "```wavedrom\n{signal:[{name:'clk',wave:'p..'}],head:{tick:0,every:0}}\n```\n\n```sql-ddl\nDROP TABLE submissions;\n```";
    let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
    let svg = |index: usize| std::str::from_utf8(&opened.presentation.media[index].data).unwrap();
    assert!(svg(0).contains("tick markers"));
    assert!(svg(1).contains("Expected explicit CREATE TABLE"));
}

#[test]
fn json_schema_previews_local_references_and_boolean_schemas() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("rules.json"),
        r#"{"$defs":{"receipt":{"type":"string"}}}"#,
    )
    .unwrap();
    let source = "```json-schema\nproperties:\n  receipt: { $ref: 'rules.json#/$defs/receipt' }\n```\n\n```json-schema\nfalse\n```";
    let opened =
        open_markdown_with_base_dir(source.as_bytes().to_vec(), Some(temp.path())).unwrap();
    let svg = |index: usize| std::str::from_utf8(&opened.presentation.media[index].data).unwrap();
    assert!(
        svg(0).contains("Resolved references") && svg(0).contains("string"),
        "{}",
        svg(0)
    );
    assert!(svg(1).contains("Rejects every value"), "{}", svg(1));
}
