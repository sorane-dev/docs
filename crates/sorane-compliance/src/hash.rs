// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Deterministic SHA-256 hashing and canonical JSON serialization helpers.

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

/// Compute lowercase hex SHA-256 of raw bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push(hex_nibble(byte >> 4));
        out.push(hex_nibble(byte & 0x0f));
    }
    out
}

fn hex_nibble(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'a' + (n - 10)) as char,
        _ => unreachable!(),
    }
}

/// Compare two hex-encoded SHA-256 strings case-insensitively.
pub fn sha256_eq(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// Recursively sort all JSON object keys so serialization is deterministic
/// independent of insertion order.
fn sort_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<&String, Value> =
                map.iter().map(|(k, v)| (k, sort_value(v))).collect();
            let mut out = Map::with_capacity(sorted.len());
            for (k, v) in sorted {
                out.insert(k.clone(), v);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(sort_value).collect()),
        other => other.clone(),
    }
}

/// Serialize a JSON value canonically with sorted object keys and compact spacing.
pub fn canonical_json_bytes(value: &Value) -> Vec<u8> {
    let sorted = sort_value(value);
    serde_json::to_vec(&sorted).expect("canonical JSON value serialization cannot fail")
}

/// Compute lowercase hex SHA-256 over the canonical sorted-key JSON encoding.
pub fn canonical_json_sha256(value: &Value) -> String {
    sha256_hex(&canonical_json_bytes(value))
}

/// Compute raw-byte SHA-256 and fail closed with [`crate::error::ComplianceError::ChecksumMismatch`]
/// if it does not match `expected` (case-insensitively).
pub(crate) fn verify_sha256_or_err(
    bytes: &[u8],
    expected: &str,
    target: impl Into<String>,
    url: &str,
) -> Result<String, crate::error::ComplianceError> {
    let actual = sha256_hex(bytes);
    if !sha256_eq(&actual, expected) {
        return Err(crate::error::ComplianceError::ChecksumMismatch {
            target: target.into(),
            url: url.to_string(),
            expected_sha256: expected.to_ascii_lowercase(),
            actual_sha256: actual,
        });
    }
    Ok(actual)
}
