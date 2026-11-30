// SPDX-License-Identifier: AGPL-3.0-only
//! Minimal PoC for school-record delivery validation and bidirectional thread cards.
//!
//! Implements the pre-send and post-receive validation gates and structured
//! message payloads described in `docs/school-record-delivery-protocol.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Error;
use crate::form_template::{FieldSpec, Violation};

pub const DELIVERY_PAYLOAD_SCHEMA: &str = "sorane.delivery.payload.v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SenderProvenance {
    pub school_code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_code: Option<String>,
    pub alias_did: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attestation_ref: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipientTarget {
    pub school_code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormRef {
    pub id: String,
    pub version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standard_profile: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryPayload {
    pub schema: String,
    pub thread_id: String,
    pub procedure: String,
    pub sender: SenderProvenance,
    pub recipient: RecipientTarget,
    pub form: FormRef,
    pub record: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValidationStatus {
    Passed,
    NeedsReview,
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldIssue {
    pub field_id: String,
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationReport {
    pub thread_id: String,
    pub status: ValidationStatus,
    pub issues: Vec<FieldIssue>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClarificationRequest {
    pub thread_id: String,
    pub field_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_value: Option<String>,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_rule: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ThreadMessage {
    Submission {
        payload: DeliveryPayload,
    },
    ValidationReport(ValidationReport),
    ClarificationRequest(ClarificationRequest),
    Handoff {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "targetRole")]
        target_role: String,
        reason: String,
        #[serde(rename = "pinnedFields", default)]
        pinned_fields: Vec<String>,
    },
    Acceptance {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "acceptedBySchoolCode")]
        accepted_by_school_code: String,
        #[serde(rename = "acceptedAt")]
        accepted_at: String,
    },
}

/// Validate a school-record payload before sending from the origin school.
pub fn validate_pre_send(
    payload: &DeliveryPayload,
    definition: &Value,
) -> Result<ValidationReport, Error> {
    let mut issues = Vec::new();
    let mut hard_reject = false;

    if payload.schema != DELIVERY_PAYLOAD_SCHEMA {
        hard_reject = true;
        issues.push(FieldIssue {
            field_id: "schema".into(),
            code: "invalid_schema".into(),
            message: format!("Expected schema `{DELIVERY_PAYLOAD_SCHEMA}`"),
        });
    }
    if payload.sender.school_code.trim().is_empty() {
        hard_reject = true;
        issues.push(FieldIssue {
            field_id: "sender.schoolCode".into(),
            code: "missing_sender_school_code".into(),
            message: "Sender school code is required".into(),
        });
    }
    if payload.recipient.school_code.trim().is_empty() {
        hard_reject = true;
        issues.push(FieldIssue {
            field_id: "recipient.schoolCode".into(),
            code: "missing_recipient_school_code".into(),
            message: "Recipient school code is required".into(),
        });
    }

    check_definition_and_record(payload, definition, &mut issues, &mut hard_reject)?;

    let values = collect_record_map(&payload.record);
    if let Some(next_code) = values.get("nextSchool.code").map(|s| s.trim()).filter(|s| !s.is_empty())
        && !payload.recipient.school_code.trim().is_empty()
        && next_code != payload.recipient.school_code.trim()
    {
        hard_reject = true;
        issues.push(FieldIssue {
            field_id: "nextSchool.code".into(),
            code: "recipient_mismatch".into(),
            message: format!(
                "Record nextSchool.code (`{next_code}`) does not match recipient.schoolCode (`{}`)",
                payload.recipient.school_code
            ),
        });
    }

    let status = if hard_reject {
        ValidationStatus::Rejected
    } else if issues.is_empty() {
        ValidationStatus::Passed
    } else {
        ValidationStatus::NeedsReview
    };

    Ok(ValidationReport {
        thread_id: payload.thread_id.clone(),
        status,
        issues,
    })
}

/// Validate a received payload at the destination school, including provenance and roster matching.
pub fn validate_post_receive(
    payload: &DeliveryPayload,
    definition: &Value,
    expected_recipient_school_code: &str,
    roster_names: &[&str],
) -> Result<ValidationReport, Error> {
    let mut report = validate_pre_send(payload, definition)?;
    let mut hard_reject = report.status == ValidationStatus::Rejected;

    if payload.sender.alias_did.trim().is_empty() {
        hard_reject = true;
        report.issues.push(FieldIssue {
            field_id: "sender.aliasDid".into(),
            code: "missing_sender_did".into(),
            message: "Sender DID provenance is required".into(),
        });
    }
    if payload.recipient.school_code.trim() != expected_recipient_school_code.trim() {
        hard_reject = true;
        report.issues.push(FieldIssue {
            field_id: "recipient.schoolCode".into(),
            code: "wrong_recipient_school".into(),
            message: format!(
                "Payload is addressed to `{}` instead of `{expected_recipient_school_code}`",
                payload.recipient.school_code
            ),
        });
    }

    let values = collect_record_map(&payload.record);
    if !roster_names.is_empty() {
        let pupil_name = values
            .get("pupil.name")
            .map(|s| compact_name(s))
            .unwrap_or_default();
        let matched = !pupil_name.is_empty()
            && roster_names
                .iter()
                .any(|candidate| compact_name(candidate) == pupil_name);
        if !matched {
            report.issues.push(FieldIssue {
                field_id: "pupil.name".into(),
                code: "roster_unmatched".into(),
                message: "Pupil name was not found in the destination school's enrollment roster"
                    .into(),
            });
        }
    }

    report.status = if hard_reject {
        ValidationStatus::Rejected
    } else if report.issues.is_empty() {
        ValidationStatus::Passed
    } else {
        ValidationStatus::NeedsReview
    };

    Ok(report)
}

/// Build pinpointed clarification request cards for each issue in a validation report.
pub fn build_clarification_requests(
    report: &ValidationReport,
    record: &Value,
) -> Vec<ClarificationRequest> {
    let values = collect_record_map(record);
    report
        .issues
        .iter()
        .map(|issue| ClarificationRequest {
            thread_id: report.thread_id.clone(),
            field_id: issue.field_id.clone(),
            current_value: values.get(&issue.field_id).cloned(),
            prompt: format!("{} ({})", issue.message, issue.field_id),
            suggested_rule: Some(issue.code.clone()),
        })
        .collect()
}

fn check_definition_and_record(
    payload: &DeliveryPayload,
    definition: &Value,
    issues: &mut Vec<FieldIssue>,
    hard_reject: &mut bool,
) -> Result<(), Error> {
    let def_id = definition
        .get("form")
        .and_then(|f| f.get("id"))
        .and_then(Value::as_str);
    let def_version = definition
        .get("form")
        .and_then(|f| f.get("version"))
        .and_then(Value::as_u64);

    if def_id != Some(payload.form.id.as_str()) || def_version != Some(payload.form.version) {
        *hard_reject = true;
        issues.push(FieldIssue {
            field_id: "form".into(),
            code: "form_version_mismatch".into(),
            message: "Form ID or version does not match the definition".into(),
        });
        return Ok(());
    }

    if let (Some(expected_sha), Some(actual_sha)) = (
        definition.get("templateSha256").and_then(Value::as_str),
        payload.form.template_sha256.as_deref(),
    ) && expected_sha != actual_sha
    {
        *hard_reject = true;
        issues.push(FieldIssue {
            field_id: "form.templateSha256".into(),
            code: "template_sha256_mismatch".into(),
            message: "Template SHA-256 does not match the definition".into(),
        });
    }

    let fields_obj = definition
        .get("fields")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::new("Missing field definitions"))?;
    let values = collect_record_map(&payload.record);

    for (field_id, field_def) in fields_obj {
        let Some(raw) = values.get(field_id) else {
            continue;
        };
        if raw.is_empty() {
            continue;
        }
        let kind = field_def.get("type").and_then(Value::as_str);
        if kind == Some("nonnegative-integer") {
            let max_chars = field_def
                .get("maxChars")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok());
            let valid_int = !raw.trim().is_empty() && raw.trim().bytes().all(|b| b.is_ascii_digit());
            if !valid_int {
                issues.push(FieldIssue {
                    field_id: field_id.clone(),
                    code: "invalid_field_type".to_string(),
                    message: "Value must be a nonnegative integer".to_string(),
                });
                continue;
            }
            if let Some(max) = max_chars {
                let chars = raw.trim().chars().count();
                if chars > max {
                    issues.push(FieldIssue {
                        field_id: field_id.clone(),
                        code: "max_chars_exceeded".to_string(),
                        message: format!("Value is {chars} characters, exceeding the limit of {max}"),
                    });
                }
            }
            continue;
        }

        let spec = FieldSpec::from_json(field_def)
            .map_err(|e| Error::new(format!("{field_id}: {e}")))?;
        if let Err(violation) = spec.show(raw) {
            let (code, message) = match violation {
                Violation::TooLong { chars, max } => (
                    "max_chars_exceeded".to_string(),
                    format!("Value is {chars} characters, exceeding the limit of {max}"),
                ),
                Violation::Invalid => (
                    "invalid_field_type".to_string(),
                    "Value does not match expected field type".to_string(),
                ),
            };
            issues.push(FieldIssue {
                field_id: field_id.clone(),
                code,
                message,
            });
        }
    }
    Ok(())
}

fn collect_record_map(record: &Value) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let root = record.get("data").unwrap_or(record);
    flatten_record_value("", root, &mut out);
    out
}

fn flatten_record_value(prefix: &str, value: &Value, out: &mut BTreeMap<String, String>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let next = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten_record_value(&next, v, out);
            }
        }
        Value::Null => {}
        Value::String(s) => {
            if !prefix.is_empty() {
                out.insert(prefix.to_string(), s.clone());
            }
        }
        other => {
            if !prefix.is_empty() {
                out.insert(prefix.to_string(), other.to_string());
            }
        }
    }
}

fn compact_name(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_whitespace()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::form_data::parse_structured;

    fn fixture_definition_and_record() -> (Value, Value) {
        let def_yaml = include_str!("../../../test/fixtures/docx-form/full-school-record/form.yaml");
        let rec_yaml =
            include_str!("../../../test/fixtures/docx-form/full-school-record/record-b.yaml");
        (
            parse_structured(def_yaml).expect("valid form.yaml"),
            parse_structured(rec_yaml).expect("valid record-b.yaml"),
        )
    }

    fn sample_payload(record: Value) -> DeliveryPayload {
        DeliveryPayload {
            schema: DELIVERY_PAYLOAD_SCHEMA.into(),
            thread_id: "thr_01JTEST0001".into(),
            procedure: "school-record-transfer".into(),
            sender: SenderProvenance {
                school_code: "C101100000001".into(),
                board_code: Some("011002".into()),
                alias_did: "did:jwk:test-sender".into(),
                attestation_ref: Some("sha256:abc".into()),
            },
            recipient: RecipientTarget {
                school_code: "D101100000042".into(),
                bucket: Some("bucket-042".into()),
            },
            form: FormRef {
                id: "elementary-school-record-full".into(),
                version: 1,
                template_sha256: Some(
                    "81e7e6416dc47c0d39ddda0d3abc635d2e19d12fd8aff7dd2099137f423376e1".into(),
                ),
                standard_profile: Some("mext-edu-data-standard-5.1".into()),
            },
            record,
        }
    }

    #[test]
    fn valid_school_record_passes_pre_send_and_post_receive() {
        let (definition, record) = fixture_definition_and_record();
        let values = collect_record_map(&record);
        let pupil_name = values.get("pupil.name").cloned().unwrap_or_default();
        assert!(!pupil_name.is_empty());

        let payload = sample_payload(record);
        let pre = validate_pre_send(&payload, &definition).expect("pre-send validation");
        assert_eq!(pre.status, ValidationStatus::Passed, "issues: {:?}", pre.issues);

        let post = validate_post_receive(
            &payload,
            &definition,
            "D101100000042",
            &[pupil_name.as_str()],
        )
        .expect("post-receive validation");
        assert_eq!(post.status, ValidationStatus::Passed, "issues: {:?}", post.issues);
    }

    #[test]
    fn overlong_field_and_roster_mismatch_produce_clarification_cards() {
        let (definition, mut record) = fixture_definition_and_record();
        if let Some(data) = record.get_mut("data").and_then(Value::as_object_mut)
            && let Some(pupil) = data.get_mut("pupil").and_then(Value::as_object_mut)
        {
            // Exceeds maxChars: 24 for pupil.kana
            pupil.insert(
                "kana".into(),
                Value::String("あいうえおかきくけこさしすせそたちつてとなにぬねの".into()),
            );
        }

        let payload = sample_payload(record.clone());
        let pre = validate_pre_send(&payload, &definition).expect("pre-send validation");
        assert_eq!(pre.status, ValidationStatus::NeedsReview);
        assert!(pre.issues.iter().any(|i| i.field_id == "pupil.kana" && i.code == "max_chars_exceeded"));

        let post = validate_post_receive(
            &payload,
            &definition,
            "D101100000042",
            &["別の生徒"],
        )
        .expect("post-receive validation");
        assert_eq!(post.status, ValidationStatus::NeedsReview);
        assert!(post.issues.iter().any(|i| i.field_id == "pupil.name" && i.code == "roster_unmatched"));

        let cards = build_clarification_requests(&post, &record);
        assert_eq!(cards.len(), post.issues.len());

        let msg = ThreadMessage::ClarificationRequest(cards[0].clone());
        let json = serde_json::to_string(&msg).expect("serialize thread message");
        let parsed: ThreadMessage = serde_json::from_str(&json).expect("deserialize thread message");
        assert_eq!(parsed, msg);
    }

    #[test]
    fn recipient_mismatch_is_rejected_before_send() {
        let (definition, mut record) = fixture_definition_and_record();
        if let Some(data) = record.get_mut("data").and_then(Value::as_object_mut) {
            data.insert(
                "nextSchool".into(),
                serde_json::json!({ "code": "D999999999999" }),
            );
        }
        let payload = sample_payload(record);
        let pre = validate_pre_send(&payload, &definition).expect("pre-send validation");
        assert_eq!(pre.status, ValidationStatus::Rejected);
        assert!(pre.issues.iter().any(|i| i.code == "recipient_mismatch"));
    }
}
