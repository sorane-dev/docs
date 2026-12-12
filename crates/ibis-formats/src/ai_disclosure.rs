// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Document-level AI disclosure shared by Markdown import, OOXML and PDF export.

use ibis_doc_model::{CustomProperty, CustomPropertyValue, DocProperties};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

const IPTC: &str = "http://cv.iptc.org/newscodes/digitalsourcetype/";
const KEYS: [&str; 4] = [
    "digitalSourceType",
    "aiDisclosureNote",
    "aiSystems",
    "euAiLabel",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiSystem {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiDisclosure {
    pub code: &'static str,
    pub note: Option<String>,
    pub systems: Vec<AiSystem>,
    pub label: Option<String>,
}

impl AiDisclosure {
    pub fn uri(&self) -> String {
        format!("{IPTC}{}", self.code)
    }

    /// The Word property is a JSON array so versions and providers survive.
    pub fn properties(&self) -> Vec<(&'static str, String)> {
        let mut values = vec![(KEYS[0], self.uri())];
        if let Some(note) = &self.note {
            values.push((KEYS[1], note.clone()));
        }
        if !self.systems.is_empty() {
            values.push((
                KEYS[2],
                serde_json::to_string(&self.systems).expect("AI systems are strings"),
            ));
        }
        if let Some(label) = &self.label {
            values.push((KEYS[3], label.clone()));
        }
        values
    }
}

#[derive(Debug)]
pub struct DisclosureError {
    pub field: &'static str,
    pub message: &'static str,
}

pub(crate) fn parse_fields(
    fields: &Map<String, Value>,
) -> Result<Option<AiDisclosure>, DisclosureError> {
    let fail = |field, message| DisclosureError { field, message };
    let string = |field| -> Result<Option<&str>, DisclosureError> {
        match fields.get(field) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(value)) if valid_xml_text(value) => Ok(Some(value)),
            Some(Value::String(_)) => Err(fail(
                field,
                "contains characters incompatible with document metadata",
            )),
            _ => Err(fail(field, "must be a string")),
        }
    };

    let note = string(KEYS[1])?.map(str::trim).filter(|s| !s.is_empty());
    if note.is_some_and(|s| s.encode_utf16().count() > 500) {
        return Err(fail(KEYS[1], "must be at most 500 characters"));
    }
    let label = string(KEYS[3])?.filter(|s| !s.is_empty());
    if label.is_some_and(|s| !matches!(s, "basic" | "fully-generated" | "partially-modified")) {
        return Err(fail(
            KEYS[3],
            "must be basic, fully-generated, or partially-modified",
        ));
    }
    let systems = match fields.get(KEYS[2]) {
        None => Vec::new(),
        Some(value) => serde_json::from_value::<Vec<AiSystem>>(value.clone())
            .ok()
            .filter(|s| {
                !s.is_empty()
                    && s.iter().all(|v| {
                        !v.name.trim().is_empty()
                            && valid_xml_text(&v.name)
                            && v.version.as_deref().is_none_or(valid_xml_text)
                            && v.provider.as_deref().is_none_or(valid_xml_text)
                    })
            })
            .ok_or_else(|| {
                fail(
                    KEYS[2],
                    "must be a non-empty array of { name, version?, provider? }",
                )
            })?,
    };
    let Some(raw) = string(KEYS[0])?.map(str::trim).filter(|s| !s.is_empty()) else {
        return if note.is_some() || label.is_some() || !systems.is_empty() {
            Err(fail(
                KEYS[0],
                "is required when other AI disclosure fields are set",
            ))
        } else {
            Ok(None)
        };
    };
    let code = if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.split_once("://")
            .unwrap()
            .1
            .strip_prefix("cv.iptc.org/newscodes/digitalsourcetype/")
            .unwrap_or_default()
            .trim_end_matches('/')
    } else {
        raw
    };
    let code = match code {
        "trainedAlgorithmicMedia" => "trainedAlgorithmicMedia",
        "compositeWithTrainedAlgorithmicMedia" => "compositeWithTrainedAlgorithmicMedia",
        "compositeSynthetic" => "compositeSynthetic",
        "algorithmicMedia" => "algorithmicMedia",
        "humanEdits" => "humanEdits",
        "digitalCreation" | "digitalArt" => "digitalCreation",
        _ => return Err(fail(KEYS[0], "unknown IPTC Digital Source Type")),
    };
    Ok(Some(AiDisclosure {
        code,
        note: note.map(str::to_owned),
        systems,
        label: label.map(str::to_owned),
    }))
}

fn valid_xml_text(text: &str) -> bool {
    text.chars().all(|c| matches!(c, '\t' | '\r' | '\n' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}'))
}

pub(crate) fn has_disclosure_declaration(metadata: &str) -> bool {
    metadata.lines().any(|line| {
        !line.starts_with(char::is_whitespace)
            && line
                .split_once(':')
                .is_some_and(|(key, _)| KEYS.contains(&key.trim().trim_matches(['\'', '"'])))
    })
}

pub fn parse_frontmatter(frontmatter: &str) -> Result<Option<AiDisclosure>, DisclosureError> {
    let fields =
        serde_saphyr::from_str::<Map<String, Value>>(frontmatter).map_err(|_| DisclosureError {
            field: "frontmatter",
            message: "must be valid YAML",
        })?;
    parse_fields(&fields)
}

pub fn from_properties(properties: &DocProperties) -> Option<AiDisclosure> {
    let mut fields = Map::new();
    for property in &properties.custom {
        if !KEYS.contains(&property.name.as_str()) {
            continue;
        }
        let CustomPropertyValue::Text(text) = &property.value else {
            return None;
        };
        let value = if property.name == KEYS[2] {
            serde_json::from_str(text).ok()?
        } else {
            Value::String(text.clone())
        };
        fields.insert(property.name.clone(), value);
    }
    parse_fields(&fields).ok().flatten()
}

pub(crate) fn clear_properties(properties: &mut DocProperties) {
    properties
        .custom
        .retain(|p| !KEYS.contains(&p.name.as_str()));
}

pub(crate) fn apply_frontmatter(frontmatter: &str, properties: &mut DocProperties) {
    if let Ok(Some(disclosure)) = parse_frontmatter(frontmatter) {
        properties
            .custom
            .extend(
                disclosure
                    .properties()
                    .into_iter()
                    .map(|(name, value)| CustomProperty {
                        name: name.into(),
                        value: CustomPropertyValue::Text(value),
                    }),
            );
    }
}

/// A DOCX authored with custom properties may have no original Markdown keys to preserve.
pub(crate) fn missing_frontmatter(source: &str, props: &DocProperties) -> String {
    let fields: Map<String, Value> = serde_saphyr::from_str(source).unwrap_or_default();
    let Some(disclosure) = from_properties(props) else {
        return String::new();
    };
    if KEYS.iter().any(|key| fields.contains_key(*key)) {
        return String::new();
    }
    disclosure
        .properties()
        .into_iter()
        .map(|(key, value)| {
            if key == KEYS[2] {
                format!("{key}: {value}\n")
            } else {
                format!("{key}: {}\n", serde_json::Value::String(value))
            }
        })
        .collect()
}
