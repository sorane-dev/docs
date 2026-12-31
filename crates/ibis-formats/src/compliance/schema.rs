// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Bounded pure-Rust JSON Schema (Draft 2020-12 subset) validator for compliance
//! rulesets and Security Decision Records (SDRs).
//!
//! Covers `type`, `required`, `properties`, `additionalProperties`, `items`,
//! `minItems`, `minLength`, `maxLength`, `enum`, `const`, `format` (`uri`,
//! `date-time`, `sha256`), and local `$ref` into `$defs` with an explicit
//! recursion bound (`MAX_SCHEMA_DEPTH`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Explicit maximum recursion depth for schema and `$ref` traversal (`CODE-RUST-03`).
pub const MAX_SCHEMA_DEPTH: usize = 32;

/// A single JSON Schema validation failure.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaViolation {
    /// JSON Pointer path (e.g. `"/decisions/0/implementation_status"`).
    pub path: String,
    /// Associated rule ID when the violation occurs inside a rule entry.
    pub rule_id: Option<String>,
    /// JSON Schema keyword that failed (e.g. `"required"`, `"type"`, `"enum"`).
    pub keyword: String,
    /// Human-readable explanation.
    pub message: String,
}

/// Result of validating a JSON document against a JSON Schema.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaValidationReport {
    pub valid: bool,
    pub violations: Vec<SchemaViolation>,
}

/// Validate `instance` against `schema` using a deterministic Draft 2020-12 subset.
pub fn validate_json_schema(schema: &Value, instance: &Value) -> SchemaValidationReport {
    let mut violations = Vec::new();
    validate_node(schema, schema, instance, "", None, 0, &mut violations);
    SchemaValidationReport {
        valid: violations.is_empty(),
        violations,
    }
}

fn resolve_local_ref<'a>(root: &'a Value, ref_str: &str) -> Option<&'a Value> {
    let pointer = ref_str.strip_prefix('#')?;
    if pointer.is_empty() {
        return Some(root);
    }
    root.pointer(pointer)
}

fn extract_rule_id(instance: &Value, inherited: Option<&str>) -> Option<String> {
    instance
        .as_object()
        .and_then(|obj| {
            obj.get("rule_id")
                .or_else(|| obj.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .or_else(|| inherited.map(str::to_string))
}

fn validate_node(
    root: &Value,
    schema: &Value,
    instance: &Value,
    path: &str,
    rule_id: Option<&str>,
    depth: usize,
    out: &mut Vec<SchemaViolation>,
) {
    if depth > MAX_SCHEMA_DEPTH {
        out.push(SchemaViolation {
            path: display_path(path),
            rule_id: rule_id.map(str::to_string),
            keyword: "$ref".to_string(),
            message: format!("maximum schema depth ({MAX_SCHEMA_DEPTH}) exceeded"),
        });
        return;
    }

    let Some(schema_obj) = schema.as_object() else {
        return;
    };

    let active_rule_id = extract_rule_id(instance, rule_id);
    let active_rule_ref = active_rule_id.as_deref();

    if let Some(ref_str) = schema_obj.get("$ref").and_then(Value::as_str) {
        match resolve_local_ref(root, ref_str) {
            Some(target) => {
                validate_node(root, target, instance, path, active_rule_ref, depth + 1, out);
            }
            None => {
                out.push(SchemaViolation {
                    path: display_path(path),
                    rule_id: active_rule_id.clone(),
                    keyword: "$ref".to_string(),
                    message: format!("unresolved schema reference '{ref_str}'"),
                });
            }
        }
    }

    if let Some(expected_const) = schema_obj.get("const") {
        if instance != expected_const {
            out.push(SchemaViolation {
                path: display_path(path),
                rule_id: active_rule_id.clone(),
                keyword: "const".to_string(),
                message: format!("expected constant value {expected_const}, got {instance}"),
            });
        }
    }

    if let Some(allowed) = schema_obj.get("enum").and_then(Value::as_array) {
        if !allowed.iter().any(|v| v == instance) {
            out.push(SchemaViolation {
                path: display_path(path),
                rule_id: active_rule_id.clone(),
                keyword: "enum".to_string(),
                message: format!("value {instance} is not in allowed enum"),
            });
        }
    }

    if let Some(type_spec) = schema_obj.get("type") {
        if !matches_type(type_spec, instance) {
            out.push(SchemaViolation {
                path: display_path(path),
                rule_id: active_rule_id.clone(),
                keyword: "type".to_string(),
                message: format!("expected type {type_spec}, got {}", json_type_name(instance)),
            });
            return;
        }
    }

    if let Some(s) = instance.as_str() {
        let char_len = s.chars().count();
        if let Some(min_len) = schema_obj.get("minLength").and_then(Value::as_u64) {
            if (char_len as u64) < min_len {
                out.push(SchemaViolation {
                    path: display_path(path),
                    rule_id: active_rule_id.clone(),
                    keyword: "minLength".to_string(),
                    message: format!("string length {char_len} is shorter than minLength {min_len}"),
                });
            }
        }
        if let Some(max_len) = schema_obj.get("maxLength").and_then(Value::as_u64) {
            if (char_len as u64) > max_len {
                out.push(SchemaViolation {
                    path: display_path(path),
                    rule_id: active_rule_id.clone(),
                    keyword: "maxLength".to_string(),
                    message: format!("string length {char_len} exceeds maxLength {max_len}"),
                });
            }
        }
        if let Some(fmt) = schema_obj.get("format").and_then(Value::as_str) {
            if let Err(msg) = check_format(fmt, s) {
                out.push(SchemaViolation {
                    path: display_path(path),
                    rule_id: active_rule_id.clone(),
                    keyword: "format".to_string(),
                    message: msg,
                });
            }
        }
    }

    if let Some(arr) = instance.as_array() {
        if let Some(min_items) = schema_obj.get("minItems").and_then(Value::as_u64) {
            if (arr.len() as u64) < min_items {
                out.push(SchemaViolation {
                    path: display_path(path),
                    rule_id: active_rule_id.clone(),
                    keyword: "minItems".to_string(),
                    message: format!("array has {} items, fewer than minItems {min_items}", arr.len()),
                });
            }
        }
        if let Some(item_schema) = schema_obj.get("items") {
            for (idx, item) in arr.iter().enumerate() {
                let item_path = format!("{path}/{idx}");
                validate_node(root, item_schema, item, &item_path, active_rule_ref, depth + 1, out);
            }
        }
    }

    if let Some(obj) = instance.as_object() {
        if let Some(required) = schema_obj.get("required").and_then(Value::as_array) {
            for req in required.iter().filter_map(Value::as_str) {
                if !obj.contains_key(req) {
                    out.push(SchemaViolation {
                        path: format!("{path}/{req}"),
                        rule_id: active_rule_id.clone(),
                        keyword: "required".to_string(),
                        message: format!("missing required property '{req}'"),
                    });
                }
            }
        }

        let props = schema_obj.get("properties").and_then(Value::as_object);
        let allow_additional = schema_obj
            .get("additionalProperties")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        for (key, val) in obj {
            let child_path = format!("{path}/{key}");
            if let Some(prop_schema) = props.and_then(|p| p.get(key)) {
                validate_node(root, prop_schema, val, &child_path, active_rule_ref, depth + 1, out);
            } else if !allow_additional {
                out.push(SchemaViolation {
                    path: child_path,
                    rule_id: active_rule_id.clone(),
                    keyword: "additionalProperties".to_string(),
                    message: format!("unexpected property '{key}'"),
                });
            }
        }
    }
}

fn display_path(path: &str) -> String {
    if path.is_empty() {
        "/".to_string()
    } else {
        path.to_string()
    }
}

fn matches_type(type_spec: &Value, instance: &Value) -> bool {
    match type_spec {
        Value::String(t) => matches_single_type(t, instance),
        Value::Array(types) => types
            .iter()
            .filter_map(Value::as_str)
            .any(|t| matches_single_type(t, instance)),
        _ => true,
    }
}

fn matches_single_type(t: &str, instance: &Value) -> bool {
    match t {
        "object" => instance.is_object(),
        "array" => instance.is_array(),
        "string" => instance.is_string(),
        "boolean" => instance.is_boolean(),
        "null" => instance.is_null(),
        "integer" => instance.as_i64().is_some() || instance.as_u64().is_some(),
        "number" => instance.is_number(),
        _ => true,
    }
}

fn json_type_name(instance: &Value) -> &'static str {
    match instance {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn check_format(fmt: &str, s: &str) -> Result<(), String> {
    match fmt {
        "uri" => {
            if s.starts_with("https://") || s.starts_with("urn:") {
                url::Url::parse(s)
                    .map(|_| ())
                    .map_err(|e| format!("invalid URI '{s}': {e}"))
            } else {
                Err(format!("URI '{s}' must use https:// or urn: scheme"))
            }
        }
        "date-time" => chrono::DateTime::parse_from_rfc3339(s)
            .map(|_| ())
            .map_err(|e| format!("invalid RFC 3339 date-time '{s}': {e}")),
        "sha256" => {
            if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
                Ok(())
            } else {
                Err(format!("invalid SHA-256 hex digest '{s}' (expected 64 hex chars)"))
            }
        }
        _ => Ok(()),
    }
}
