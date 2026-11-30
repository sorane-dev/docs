// SPDX-License-Identifier: AGPL-3.0-only
//! MCP / AI-assistant tools for school-record delivery validation and bidirectional thread cards.

use ibis_formats::form_data::parse_structured;
use ibis_formats::school_record_delivery::{
    DeliveryPayload, ThreadMessage, build_clarification_requests, validate_post_receive,
    validate_pre_send,
};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, object, string};
use crate::service::Args;
use crate::{Service, ToolError};

pub(crate) fn validate_tool() -> Tool {
    Tool {
        name: "delivery_validate_school_record",
        description: "Validate a school-record delivery payload before sending or after receiving, returning a validation report and clarification cards.",
        access: Access::Read,
        returns_content: true,
        schema: &validate_schema,
        run: run_validate,
    }
}

pub(crate) fn card_tool() -> Tool {
    Tool {
        name: "delivery_build_thread_card",
        description: "Build a typed bidirectional thread message card (handoff or acceptance) for delivery workflows.",
        access: Access::Read,
        returns_content: true,
        schema: &card_schema,
        run: run_build_card,
    }
}

fn validate_schema() -> Value {
    object(
        &[
            ("payload", string("JSON string of DeliveryPayload.")),
            ("definition", string("YAML or JSON string of the form definition.")),
            (
                "expected_recipient_school_code",
                string("Optional destination school code; when given, runs post-receive validation."),
            ),
            (
                "roster_names",
                json!({"type": "array", "items": {"type": "string"}, "description": "Optional destination enrollment roster names for matching."}),
            ),
        ],
        &["payload", "definition"],
    )
}

fn card_schema() -> Value {
    object(
        &[
            ("kind", json!({"enum": ["handoff", "acceptance"]})),
            ("thread_id", string("Thread identifier.")),
            ("target_role", string("Target role for handoff (e.g. support-center, board-admin).")),
            ("reason", string("Reason for human handoff.")),
            (
                "pinned_fields",
                json!({"type": "array", "items": {"type": "string"}}),
            ),
            (
                "accepted_by_school_code",
                string("School code accepting the submission."),
            ),
            ("accepted_at", string("ISO-8601 timestamp of acceptance.")),
        ],
        &["kind", "thread_id"],
    )
}

fn run_validate(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let payload_raw = args.str_arg("payload")?;
    let payload: DeliveryPayload =
        serde_json::from_str(payload_raw).map_err(|e| ToolError::invalid(format!("Invalid payload: {e}")))?;

    let definition_raw = args.str_arg("definition")?;
    let definition =
        parse_structured(definition_raw).map_err(|e| ToolError::invalid(e.to_string()))?;

    let report = if let Some(expected_code) = args
        .get("expected_recipient_school_code")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        let roster_owned: Vec<String> = args
            .get("roster_names")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let roster_refs: Vec<&str> = roster_owned.iter().map(String::as_str).collect();
        validate_post_receive(&payload, &definition, expected_code, &roster_refs)
            .map_err(|e| ToolError::invalid(e.to_string()))?
    } else {
        validate_pre_send(&payload, &definition).map_err(|e| ToolError::invalid(e.to_string()))?
    };

    let clarifications = build_clarification_requests(&report, &payload.record);
    let mut thread_messages: Vec<ThreadMessage> =
        vec![ThreadMessage::ValidationReport(report.clone())];
    for card in &clarifications {
        thread_messages.push(ThreadMessage::ClarificationRequest(card.clone()));
    }

    Ok(json!({
        "report": report,
        "clarification_requests": clarifications,
        "thread_messages": thread_messages,
    }))
}

fn run_build_card(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let kind = args.str_arg("kind")?;
    let thread_id = args.str_arg("thread_id")?.to_string();
    let msg = match kind {
        "handoff" => {
            let target_role = args.str_arg("target_role")?.to_string();
            let reason = args.str_arg("reason")?.to_string();
            let pinned_fields = args
                .get("pinned_fields")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            ThreadMessage::Handoff {
                thread_id,
                target_role,
                reason,
                pinned_fields,
            }
        }
        "acceptance" => {
            let accepted_by_school_code = args.str_arg("accepted_by_school_code")?.to_string();
            let accepted_at = args.str_arg("accepted_at")?.to_string();
            ThreadMessage::Acceptance {
                thread_id,
                accepted_by_school_code,
                accepted_at,
            }
        }
        other => return Err(ToolError::invalid(format!("Unsupported card kind: {other}"))),
    };
    serde_json::to_value(msg).map_err(|e| ToolError::invalid(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_formats::school_record_delivery::{
        DELIVERY_PAYLOAD_SCHEMA, FormRef, RecipientTarget, SenderProvenance,
    };

    #[test]
    fn delivery_tools_validate_and_build_cards() {
        let def_yaml = include_str!("../../../test/fixtures/docx-form/full-school-record/form.yaml");
        let rec_yaml =
            include_str!("../../../test/fixtures/docx-form/full-school-record/record-b.yaml");
        let record = parse_structured(rec_yaml).unwrap();
        let payload = DeliveryPayload {
            schema: DELIVERY_PAYLOAD_SCHEMA.into(),
            thread_id: "thr_01".into(),
            procedure: "school-record-transfer".into(),
            sender: SenderProvenance {
                school_code: "C101100000001".into(),
                board_code: None,
                alias_did: "did:jwk:sender".into(),
                attestation_ref: None,
            },
            recipient: RecipientTarget {
                school_code: "D101100000042".into(),
                bucket: None,
            },
            form: FormRef {
                id: "elementary-school-record-full".into(),
                version: 1,
                template_sha256: Some(
                    "81e7e6416dc47c0d39ddda0d3abc635d2e19d12fd8aff7dd2099137f423376e1".into(),
                ),
                standard_profile: None,
            },
            record,
        };

        let mut svc = Service::new(&[], false, crate::Limits::default());
        let res = run_validate(
            &mut svc,
            &json!({
                "payload": serde_json::to_string(&payload).unwrap(),
                "definition": def_yaml,
                "expected_recipient_school_code": "D101100000042",
                "roster_names": ["存在しない生徒"],
            }),
        )
        .expect("validate tool succeeds");
        assert_eq!(res["report"]["status"], "needs_review");
        assert_eq!(res["clarification_requests"].as_array().unwrap().len(), 1);

        let card = run_build_card(
            &mut svc,
            &json!({
                "kind": "handoff",
                "thread_id": "thr_01",
                "target_role": "board-admin",
                "reason": "名簿不一致のため確認",
                "pinned_fields": ["pupil.name"],
            }),
        )
        .expect("build card succeeds");
        assert_eq!(card["kind"], "handoff");
        assert_eq!(card["targetRole"], "board-admin");
    }
}
