// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Error types for `sorane-compliance`.

use std::fmt;

use crate::schema::SchemaValidationError;

/// Errors produced when importing rulesets, updating decision records,
/// validating against JSON Schema, or verifying evidence bundles and receipts.
#[derive(Debug)]
pub enum ComplianceError {
    /// A downloaded or supplied asset digest did not match its manifest SHA-256.
    ChecksumMismatch {
        target: String,
        url: String,
        expected_sha256: String,
        actual_sha256: String,
    },
    /// JSON Schema validation failed with one or more structured errors.
    SchemaValidationFailed {
        schema_url: String,
        errors: Vec<SchemaValidationError>,
    },
    /// The requested profile key does not exist in the ruleset manifest.
    ProfileNotFound { profile: String },
    /// The requested rule ID does not exist in the decision record or ruleset.
    RuleNotFound { rule_id: String },
    /// Invalid input or configuration parameter.
    InvalidInput(String),
    /// Cryptographic signing, verification, or container error from `sorane-trust` / `sorane-xml`.
    Trust(String),
    /// Network or HTTP response error while fetching remote ruleset artifacts.
    Http(String),
    /// JSON serialization or deserialization failure.
    Json(serde_json::Error),
}

impl fmt::Display for ComplianceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ChecksumMismatch {
                target,
                url,
                expected_sha256,
                actual_sha256,
            } => write!(
                f,
                "SHA-256 mismatch for {target} ({url}): expected {expected_sha256}, actual {actual_sha256}"
            ),
            Self::SchemaValidationFailed { schema_url, errors } => {
                write!(
                    f,
                    "JSON Schema validation failed against {schema_url} ({} error(s))",
                    errors.len()
                )?;
                for err in errors.iter().take(5) {
                    write!(f, "; {} [{}]: {}", err.instance_path, err.keyword, err.message)?;
                }
                Ok(())
            }
            Self::ProfileNotFound { profile } => {
                write!(f, "profile '{profile}' not found in ruleset manifest")
            }
            Self::RuleNotFound { rule_id } => {
                write!(f, "rule '{rule_id}' not found")
            }
            Self::InvalidInput(msg) => write!(f, "invalid input: {msg}"),
            Self::Trust(msg) => write!(f, "trust/signature error: {msg}"),
            Self::Http(msg) => write!(f, "HTTP fetch error: {msg}"),
            Self::Json(err) => write!(f, "JSON error: {err}"),
        }
    }
}

impl std::error::Error for ComplianceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(err) => Some(err),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for ComplianceError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

impl From<sorane_trust::TrustError> for ComplianceError {
    fn from(value: sorane_trust::TrustError) -> Self {
        Self::Trust(value.to_string())
    }
}

impl From<sorane_xml::GovXmlError> for ComplianceError {
    fn from(value: sorane_xml::GovXmlError) -> Self {
        Self::Trust(value.to_string())
    }
}
