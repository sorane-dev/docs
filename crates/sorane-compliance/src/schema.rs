// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Pure-Rust offline JSON Schema Draft 2020-12 validator covering the keyword
//! subset used by FedRAMP CR26 consolidated rules, SDR, CPO, and common schemas.

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, NaiveDate};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::error::ComplianceError;
use crate::hash::sha256_hex;

const MAX_RECURSION_DEPTH: usize = 64;

/// A single structured JSON Schema validation error.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaValidationError {
    pub instance_path: String,
    pub schema_path: String,
    pub keyword: String,
    pub message: String,
}

#[derive(Clone, Debug)]
struct StoredSchema {
    id: String,
    sha256: String,
    root: Value,
}

/// Offline registry of JSON Schema documents indexed by `$id`.
#[derive(Clone, Debug, Default)]
pub struct SchemaStore {
    schemas: BTreeMap<String, StoredSchema>,
}

impl SchemaStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a schema from raw bytes, indexing it by `$id` (or `fallback_id`
    /// if `$id` is absent) and recording its raw-byte SHA-256.
    pub fn register_bytes(
        &mut self,
        fallback_id: &str,
        bytes: &[u8],
    ) -> Result<(String, String), ComplianceError> {
        let root: Value = serde_json::from_slice(bytes)?;
        let id = root
            .get("$id")
            .and_then(Value::as_str)
            .unwrap_or(fallback_id)
            .to_string();
        let sha256 = sha256_hex(bytes);
        self.schemas.insert(
            id.clone(),
            StoredSchema {
                id: id.clone(),
                sha256: sha256.clone(),
                root,
            },
        );
        Ok((id, sha256))
    }

    /// Register an already-parsed schema value under its `$id` (or `fallback_id`).
    pub fn register_value(&mut self, fallback_id: &str, root: Value) -> (String, String) {
        let id = root
            .get("$id")
            .and_then(Value::as_str)
            .unwrap_or(fallback_id)
            .to_string();
        let sha256 = crate::hash::canonical_json_sha256(&root);
        self.schemas.insert(
            id.clone(),
            StoredSchema {
                id: id.clone(),
                sha256: sha256.clone(),
                root,
            },
        );
        (id, sha256)
    }

    /// Look up the recorded SHA-256 for a registered schema ID.
    pub fn schema_sha256(&self, id: &str) -> Option<&str> {
        self.schemas.get(id).map(|s| s.sha256.as_str())
    }

    /// Validate `instance` against the registered schema `schema_id`.
    pub fn validate(&self, schema_id: &str, instance: &Value) -> Vec<SchemaValidationError> {
        let Some(stored) = self.schemas.get(schema_id) else {
            return vec![SchemaValidationError {
                instance_path: String::new(),
                schema_path: "#".to_string(),
                keyword: "$id".to_string(),
                message: format!("schema '{schema_id}' is not registered in SchemaStore"),
            }];
        };
        let mut errors = Vec::new();
        self.validate_node(
            stored,
            &stored.root,
            instance,
            "",
            "#",
            0,
            &mut errors,
        );
        errors
    }

    fn resolve_ref<'a>(
        &'a self,
        current_doc: &'a StoredSchema,
        reference: &str,
    ) -> Option<(&'a StoredSchema, &'a Value, String)> {
        if let Some(pointer) = reference.strip_prefix('#') {
            let target = resolve_json_pointer(&current_doc.root, pointer)?;
            let sp = if pointer.is_empty() {
                "#".to_string()
            } else {
                format!("#{pointer}")
            };
            return Some((current_doc, target, sp));
        }

        let (doc_id, fragment) = match reference.split_once('#') {
            Some((base, frag)) => (base, frag),
            None => (reference, ""),
        };
        let target_doc = self.schemas.get(doc_id)?;
        let target = resolve_json_pointer(&target_doc.root, fragment)?;
        let sp = if fragment.is_empty() {
            format!("{doc_id}#")
        } else {
            format!("{doc_id}#{fragment}")
        };
        Some((target_doc, target, sp))
    }

    #[allow(clippy::too_many_arguments)]
    fn validate_node(
        &self,
        doc: &StoredSchema,
        schema: &Value,
        instance: &Value,
        instance_path: &str,
        schema_path: &str,
        depth: usize,
        errors: &mut Vec<SchemaValidationError>,
    ) {
        if depth > MAX_RECURSION_DEPTH {
            errors.push(SchemaValidationError {
                instance_path: instance_path.to_string(),
                schema_path: schema_path.to_string(),
                keyword: "$ref".to_string(),
                message: "maximum schema recursion depth exceeded".to_string(),
            });
            return;
        }

        match schema {
            Value::Bool(true) => return,
            Value::Bool(false) => {
                errors.push(SchemaValidationError {
                    instance_path: instance_path.to_string(),
                    schema_path: schema_path.to_string(),
                    keyword: "false".to_string(),
                    message: "schema unconditionally rejects this value".to_string(),
                });
                return;
            }
            Value::Object(_) => {}
            _ => return,
        }

        let obj = schema.as_object().expect("checked object");

        // $ref (Draft 2020-12 allows sibling keywords alongside $ref)
        if let Some(ref_str) = obj.get("$ref").and_then(Value::as_str) {
            match self.resolve_ref(doc, ref_str) {
                Some((target_doc, target_schema, target_sp)) => {
                    self.validate_node(
                        target_doc,
                        target_schema,
                        instance,
                        instance_path,
                        &target_sp,
                        depth + 1,
                        errors,
                    );
                }
                None => {
                    errors.push(SchemaValidationError {
                        instance_path: instance_path.to_string(),
                        schema_path: format!("{schema_path}/$ref"),
                        keyword: "$ref".to_string(),
                        message: format!(
                            "unable to resolve reference '{ref_str}' from schema '{}'",
                            doc.id
                        ),
                    });
                }
            }
        }

        // type
        if let Some(ty) = obj.get("type") {
            let ok = match ty {
                Value::String(s) => matches_type(instance, s),
                Value::Array(arr) => arr
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|s| matches_type(instance, s)),
                _ => true,
            };
            if !ok {
                errors.push(SchemaValidationError {
                    instance_path: instance_path.to_string(),
                    schema_path: format!("{schema_path}/type"),
                    keyword: "type".to_string(),
                    message: format!("expected type {ty}, got {}", value_type_name(instance)),
                });
            }
        }

        // const
        if let Some(expected) = obj.get("const")
            && !json_equal(instance, expected)
        {
            errors.push(SchemaValidationError {
                instance_path: instance_path.to_string(),
                schema_path: format!("{schema_path}/const"),
                keyword: "const".to_string(),
                message: format!("expected constant value {expected}, got {instance}"),
            });
        }

        // enum
        if let Some(allowed) = obj.get("enum").and_then(Value::as_array)
            && !allowed.iter().any(|item| json_equal(instance, item))
        {
            errors.push(SchemaValidationError {
                instance_path: instance_path.to_string(),
                schema_path: format!("{schema_path}/enum"),
                keyword: "enum".to_string(),
                message: format!("value {instance} is not one of the allowed enum values"),
            });
        }

        // String keywords
        if let Some(s) = instance.as_str() {
            let char_len = s.chars().count();
            if let Some(min_len) = obj.get("minLength").and_then(Value::as_u64)
                && (char_len as u64) < min_len
            {
                errors.push(SchemaValidationError {
                    instance_path: instance_path.to_string(),
                    schema_path: format!("{schema_path}/minLength"),
                    keyword: "minLength".to_string(),
                    message: format!("string length {char_len} is less than minLength {min_len}"),
                });
            }
            if let Some(max_len) = obj.get("maxLength").and_then(Value::as_u64)
                && (char_len as u64) > max_len
            {
                errors.push(SchemaValidationError {
                    instance_path: instance_path.to_string(),
                    schema_path: format!("{schema_path}/maxLength"),
                    keyword: "maxLength".to_string(),
                    message: format!("string length {char_len} exceeds maxLength {max_len}"),
                });
            }
            if let Some(pat) = obj.get("pattern").and_then(Value::as_str) {
                match matches_pattern(s, pat) {
                    Ok(true) => {}
                    Ok(false) => {
                        errors.push(SchemaValidationError {
                            instance_path: instance_path.to_string(),
                            schema_path: format!("{schema_path}/pattern"),
                            keyword: "pattern".to_string(),
                            message: format!("string '{s}' does not match pattern '{pat}'"),
                        });
                    }
                    Err(err) => {
                        errors.push(SchemaValidationError {
                            instance_path: instance_path.to_string(),
                            schema_path: format!("{schema_path}/pattern"),
                            keyword: "pattern".to_string(),
                            message: format!("invalid regex pattern '{pat}': {err}"),
                        });
                    }
                }
            }
            if let Some(fmt_name) = obj.get("format").and_then(Value::as_str)
                && !matches_format(s, fmt_name)
            {
                errors.push(SchemaValidationError {
                    instance_path: instance_path.to_string(),
                    schema_path: format!("{schema_path}/format"),
                    keyword: "format".to_string(),
                    message: format!("string '{s}' is not a valid '{fmt_name}'"),
                });
            }
        }

        // Numeric keywords
        if let Some(num) = instance.as_f64() {
            if let Some(min) = obj.get("minimum").and_then(Value::as_f64)
                && num < min
            {
                errors.push(SchemaValidationError {
                    instance_path: instance_path.to_string(),
                    schema_path: format!("{schema_path}/minimum"),
                    keyword: "minimum".to_string(),
                    message: format!("number {num} is less than minimum {min}"),
                });
            }
            if let Some(ex_min) = obj.get("exclusiveMinimum").and_then(Value::as_f64)
                && num <= ex_min
            {
                errors.push(SchemaValidationError {
                    instance_path: instance_path.to_string(),
                    schema_path: format!("{schema_path}/exclusiveMinimum"),
                    keyword: "exclusiveMinimum".to_string(),
                    message: format!("number {num} must be strictly greater than {ex_min}"),
                });
            }
            if let Some(max) = obj.get("maximum").and_then(Value::as_f64)
                && num > max
            {
                errors.push(SchemaValidationError {
                    instance_path: instance_path.to_string(),
                    schema_path: format!("{schema_path}/maximum"),
                    keyword: "maximum".to_string(),
                    message: format!("number {num} exceeds maximum {max}"),
                });
            }
            if let Some(ex_max) = obj.get("exclusiveMaximum").and_then(Value::as_f64)
                && num >= ex_max
            {
                errors.push(SchemaValidationError {
                    instance_path: instance_path.to_string(),
                    schema_path: format!("{schema_path}/exclusiveMaximum"),
                    keyword: "exclusiveMaximum".to_string(),
                    message: format!("number {num} must be strictly less than {ex_max}"),
                });
            }
        }

        // Array keywords
        if let Some(arr) = instance.as_array() {
            if let Some(min_items) = obj.get("minItems").and_then(Value::as_u64)
                && (arr.len() as u64) < min_items
            {
                errors.push(SchemaValidationError {
                    instance_path: instance_path.to_string(),
                    schema_path: format!("{schema_path}/minItems"),
                    keyword: "minItems".to_string(),
                    message: format!("array length {} is less than minItems {min_items}", arr.len()),
                });
            }
            if let Some(max_items) = obj.get("maxItems").and_then(Value::as_u64)
                && (arr.len() as u64) > max_items
            {
                errors.push(SchemaValidationError {
                    instance_path: instance_path.to_string(),
                    schema_path: format!("{schema_path}/maxItems"),
                    keyword: "maxItems".to_string(),
                    message: format!("array length {} exceeds maxItems {max_items}", arr.len()),
                });
            }
            if obj.get("uniqueItems").and_then(Value::as_bool) == Some(true) {
                for i in 0..arr.len() {
                    for j in (i + 1)..arr.len() {
                        if json_equal(&arr[i], &arr[j]) {
                            errors.push(SchemaValidationError {
                                instance_path: instance_path.to_string(),
                                schema_path: format!("{schema_path}/uniqueItems"),
                                keyword: "uniqueItems".to_string(),
                                message: format!("array items at indices {i} and {j} are duplicates"),
                            });
                            break;
                        }
                    }
                }
            }
            if let Some(items_schema) = obj.get("items") {
                for (i, item) in arr.iter().enumerate() {
                    let ip = format!("{instance_path}/{i}");
                    let sp = format!("{schema_path}/items");
                    self.validate_node(doc, items_schema, item, &ip, &sp, depth + 1, errors);
                }
            }
            if let Some(contains_schema) = obj.get("contains") {
                let any_match = arr.iter().any(|item| {
                    let mut tmp = Vec::new();
                    self.validate_node(
                        doc,
                        contains_schema,
                        item,
                        instance_path,
                        &format!("{schema_path}/contains"),
                        depth + 1,
                        &mut tmp,
                    );
                    tmp.is_empty()
                });
                if !any_match {
                    errors.push(SchemaValidationError {
                        instance_path: instance_path.to_string(),
                        schema_path: format!("{schema_path}/contains"),
                        keyword: "contains".to_string(),
                        message: "array does not contain any item matching 'contains' schema"
                            .to_string(),
                    });
                }
            }
        }

        // Object keywords
        if let Some(map) = instance.as_object() {
            if let Some(min_props) = obj.get("minProperties").and_then(Value::as_u64)
                && (map.len() as u64) < min_props
            {
                errors.push(SchemaValidationError {
                    instance_path: instance_path.to_string(),
                    schema_path: format!("{schema_path}/minProperties"),
                    keyword: "minProperties".to_string(),
                    message: format!(
                        "object has {} properties, fewer than minProperties {min_props}",
                        map.len()
                    ),
                });
            }
            if let Some(req) = obj.get("required").and_then(Value::as_array) {
                for key in req.iter().filter_map(Value::as_str) {
                    if !map.contains_key(key) {
                        errors.push(SchemaValidationError {
                            instance_path: instance_path.to_string(),
                            schema_path: format!("{schema_path}/required"),
                            keyword: "required".to_string(),
                            message: format!("missing required property '{key}'"),
                        });
                    }
                }
            }

            let props = obj.get("properties").and_then(Value::as_object);
            let pattern_props = obj.get("patternProperties").and_then(Value::as_object);
            let mut matched_keys: HashSet<&str> = HashSet::new();

            if let Some(props_map) = props {
                for (key, prop_schema) in props_map {
                    if let Some(val) = map.get(key) {
                        matched_keys.insert(key.as_str());
                        let ip = format!("{instance_path}/{}", escape_json_pointer(key));
                        let sp = format!("{schema_path}/properties/{}", escape_json_pointer(key));
                        self.validate_node(doc, prop_schema, val, &ip, &sp, depth + 1, errors);
                    }
                }
            }

            if let Some(pat_map) = pattern_props {
                for (pat, prop_schema) in pat_map {
                    if let Ok(re) = Regex::new(pat) {
                        for (key, val) in map {
                            if re.is_match(key) {
                                matched_keys.insert(key.as_str());
                                let ip = format!("{instance_path}/{}", escape_json_pointer(key));
                                let sp = format!(
                                    "{schema_path}/patternProperties/{}",
                                    escape_json_pointer(pat)
                                );
                                self.validate_node(
                                    doc,
                                    prop_schema,
                                    val,
                                    &ip,
                                    &sp,
                                    depth + 1,
                                    errors,
                                );
                            }
                        }
                    }
                }
            }

            if let Some(prop_names_schema) = obj.get("propertyNames") {
                for key in map.keys() {
                    let key_val = Value::String(key.clone());
                    let mut tmp = Vec::new();
                    self.validate_node(
                        doc,
                        prop_names_schema,
                        &key_val,
                        &format!("{instance_path}/{}", escape_json_pointer(key)),
                        &format!("{schema_path}/propertyNames"),
                        depth + 1,
                        &mut tmp,
                    );
                    if !tmp.is_empty() {
                        errors.push(SchemaValidationError {
                            instance_path: format!("{instance_path}/{}", escape_json_pointer(key)),
                            schema_path: format!("{schema_path}/propertyNames"),
                            keyword: "propertyNames".to_string(),
                            message: format!("property name '{key}' does not satisfy propertyNames"),
                        });
                    }
                }
            }

            if let Some(add_props) = obj.get("additionalProperties") {
                for (key, val) in map {
                    if matched_keys.contains(key.as_str()) {
                        continue;
                    }
                    let ip = format!("{instance_path}/{}", escape_json_pointer(key));
                    let sp = format!("{schema_path}/additionalProperties");
                    match add_props {
                        Value::Bool(false) => {
                            errors.push(SchemaValidationError {
                                instance_path: ip,
                                schema_path: sp,
                                keyword: "additionalProperties".to_string(),
                                message: format!("additional property '{key}' is not allowed"),
                            });
                        }
                        Value::Bool(true) => {}
                        sub_schema => {
                            self.validate_node(doc, sub_schema, val, &ip, &sp, depth + 1, errors);
                        }
                    }
                }
            }

            if let Some(dep_req) = obj.get("dependentRequired").and_then(Value::as_object) {
                for (trigger, reqs) in dep_req {
                    if map.contains_key(trigger)
                        && let Some(req_arr) = reqs.as_array()
                    {
                        for needed in req_arr.iter().filter_map(Value::as_str) {
                            if !map.contains_key(needed) {
                                errors.push(SchemaValidationError {
                                    instance_path: instance_path.to_string(),
                                    schema_path: format!(
                                        "{schema_path}/dependentRequired/{}",
                                        escape_json_pointer(trigger)
                                    ),
                                    keyword: "dependentRequired".to_string(),
                                    message: format!(
                                        "property '{trigger}' requires '{needed}' to be present"
                                    ),
                                });
                            }
                        }
                    }
                }
            }

            if let Some(dep_schemas) = obj.get("dependentSchemas").and_then(Value::as_object) {
                for (trigger, sub_schema) in dep_schemas {
                    if map.contains_key(trigger) {
                        self.validate_node(
                            doc,
                            sub_schema,
                            instance,
                            instance_path,
                            &format!(
                                "{schema_path}/dependentSchemas/{}",
                                escape_json_pointer(trigger)
                            ),
                            depth + 1,
                            errors,
                        );
                    }
                }
            }
        }

        // Composition keywords
        if let Some(all_of) = obj.get("allOf").and_then(Value::as_array) {
            for (i, sub) in all_of.iter().enumerate() {
                self.validate_node(
                    doc,
                    sub,
                    instance,
                    instance_path,
                    &format!("{schema_path}/allOf/{i}"),
                    depth + 1,
                    errors,
                );
            }
        }

        if let Some(any_of) = obj.get("anyOf").and_then(Value::as_array) {
            let matched = any_of.iter().enumerate().any(|(i, sub)| {
                let mut tmp = Vec::new();
                self.validate_node(
                    doc,
                    sub,
                    instance,
                    instance_path,
                    &format!("{schema_path}/anyOf/{i}"),
                    depth + 1,
                    &mut tmp,
                );
                tmp.is_empty()
            });
            if !matched {
                errors.push(SchemaValidationError {
                    instance_path: instance_path.to_string(),
                    schema_path: format!("{schema_path}/anyOf"),
                    keyword: "anyOf".to_string(),
                    message: "value did not match any schema in 'anyOf'".to_string(),
                });
            }
        }

        if let Some(one_of) = obj.get("oneOf").and_then(Value::as_array) {
            let count = one_of
                .iter()
                .enumerate()
                .filter(|(i, sub)| {
                    let mut tmp = Vec::new();
                    self.validate_node(
                        doc,
                        sub,
                        instance,
                        instance_path,
                        &format!("{schema_path}/oneOf/{i}"),
                        depth + 1,
                        &mut tmp,
                    );
                    tmp.is_empty()
                })
                .count();
            if count != 1 {
                errors.push(SchemaValidationError {
                    instance_path: instance_path.to_string(),
                    schema_path: format!("{schema_path}/oneOf"),
                    keyword: "oneOf".to_string(),
                    message: format!("value matched {count} schemas in 'oneOf' (expected exactly 1)"),
                });
            }
        }

        if let Some(not_schema) = obj.get("not") {
            let mut tmp = Vec::new();
            self.validate_node(
                doc,
                not_schema,
                instance,
                instance_path,
                &format!("{schema_path}/not"),
                depth + 1,
                &mut tmp,
            );
            if tmp.is_empty() {
                errors.push(SchemaValidationError {
                    instance_path: instance_path.to_string(),
                    schema_path: format!("{schema_path}/not"),
                    keyword: "not".to_string(),
                    message: "value must not match the schema in 'not'".to_string(),
                });
            }
        }

        if let Some(if_schema) = obj.get("if") {
            let mut cond_errors = Vec::new();
            self.validate_node(
                doc,
                if_schema,
                instance,
                instance_path,
                &format!("{schema_path}/if"),
                depth + 1,
                &mut cond_errors,
            );
            if cond_errors.is_empty() {
                if let Some(then_schema) = obj.get("then") {
                    self.validate_node(
                        doc,
                        then_schema,
                        instance,
                        instance_path,
                        &format!("{schema_path}/then"),
                        depth + 1,
                        errors,
                    );
                }
            } else if let Some(else_schema) = obj.get("else") {
                self.validate_node(
                    doc,
                    else_schema,
                    instance,
                    instance_path,
                    &format!("{schema_path}/else"),
                    depth + 1,
                    errors,
                );
            }
        }
    }
}

fn matches_pattern(s: &str, pat: &str) -> Result<bool, regex::Error> {
    // Support anchored leading negative lookahead `^(?!PREFIX)REST$` (used by
    // FedRAMP CR26 `frr_requirement_id`: `^(?!KSI-)[A-Z]{3}-[A-Z]{3}-[A-Z0-9]{3}$`)
    // without pulling in a backtracking regex engine.
    if let Some(after_start) = pat.strip_prefix("^(?!")
        && let Some((neg_prefix, rest)) = after_start.split_once(')')
    {
        let neg_re = Regex::new(&format!("^{neg_prefix}"))?;
        if neg_re.is_match(s) {
            return Ok(false);
        }
        let rest_re = Regex::new(&format!("^{rest}"))?;
        return Ok(rest_re.is_match(s));
    }
    let re = Regex::new(pat)?;
    Ok(re.is_match(s))
}

fn matches_type(value: &Value, ty: &str) -> bool {
    match ty {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => {
            if value.as_i64().is_some() || value.as_u64().is_some() {
                true
            } else {
                value
                    .as_f64()
                    .is_some_and(|n| n.is_finite() && n.fract() == 0.0)
            }
        }
        _ => true,
    }
}

fn value_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn matches_format(s: &str, fmt_name: &str) -> bool {
    match fmt_name {
        "date" => s.len() == 10 && NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok(),
        "date-time" => DateTime::parse_from_rfc3339(s).is_ok(),
        "uri" => Url::parse(s).is_ok_and(|u| !u.scheme().is_empty()),
        "email" => {
            let Some((local, domain)) = s.split_once('@') else {
                return false;
            };
            !local.is_empty()
                && !domain.is_empty()
                && !domain.contains('@')
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && !s.chars().any(char::is_whitespace)
        }
        _ => true,
    }
}

fn json_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(na), Value::Number(nb)) => {
            if let (Some(fa), Some(fb)) = (na.as_f64(), nb.as_f64()) {
                fa == fb
            } else {
                na == nb
            }
        }
        (Value::Array(aa), Value::Array(ab)) => {
            aa.len() == ab.len() && aa.iter().zip(ab.iter()).all(|(x, y)| json_equal(x, y))
        }
        (Value::Object(oa), Value::Object(ob)) => {
            oa.len() == ob.len()
                && oa
                    .iter()
                    .all(|(k, v)| ob.get(k).is_some_and(|bv| json_equal(v, bv)))
        }
        _ => a == b,
    }
}

fn escape_json_pointer(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

fn unescape_json_pointer(segment: &str) -> String {
    segment.replace("~1", "/").replace("~0", "~")
}

fn resolve_json_pointer<'a>(root: &'a Value, pointer: &str) -> Option<&'a Value> {
    if pointer.is_empty() {
        return Some(root);
    }
    let trimmed = pointer.strip_prefix('/')?;
    let mut current = root;
    for raw_seg in trimmed.split('/') {
        let seg = unescape_json_pointer(raw_seg);
        match current {
            Value::Object(map) => {
                current = map.get(&seg)?;
            }
            Value::Array(arr) => {
                let idx: usize = seg.parse().ok()?;
                current = arr.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(current)
}
