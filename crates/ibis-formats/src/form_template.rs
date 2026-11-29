// SPDX-License-Identifier: AGPL-3.0-only
//! Populate tagged plain-text fields in a DOCX form template.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use chrono::{Datelike, NaiveDate};
use ibis_ooxml::zip::{Archive, Writer};
use roxmltree::{Document, Node};
use serde_json::Value;
use sha2::{Digest, Sha256};
use unicode_segmentation::UnicodeSegmentation;

use crate::Error;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub(crate) const PREFIX: &str = "ibis.form.";

pub(crate) fn valid_field_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children().find(|n| n.has_tag_name((W, name)))
}

struct Field<'a, 'input> {
    id: &'a str,
    control: Node<'a, 'input>,
    run: Node<'a, 'input>,
    text: Node<'a, 'input>,
}

fn fields<'a, 'input>(xml: &'a Document<'input>) -> Result<Vec<Field<'a, 'input>>, Error> {
    let mut fields = Vec::new();
    for node in xml.descendants().filter(|n| n.has_tag_name((W, "sdt"))) {
        let Some(id) = child(node, "sdtPr")
            .and_then(|props| child(props, "tag"))
            .and_then(|tag| tag.attribute((W, "val")))
            .and_then(|tag| tag.strip_prefix(PREFIX))
        else {
            continue;
        };
        let unsupported = || Error::new(format!("Unsupported form field: {id}"));
        let content = child(node, "sdtContent").ok_or_else(unsupported)?;
        let run = child(content, "r").ok_or_else(unsupported)?;
        let text = child(run, "t").ok_or_else(unsupported)?;
        if !valid_field_id(id)
            || !node
                .parent()
                .is_some_and(|parent| parent.has_tag_name((W, "p")))
            || content.children().filter(Node::is_element).count() != 1
            || run
                .children()
                .filter(Node::is_element)
                .any(|n| n != text && !n.has_tag_name((W, "rPr")))
        {
            return Err(unsupported());
        }
        fields.push(Field {
            id,
            control: node,
            run,
            text,
        });
    }
    if fields.is_empty() {
        return Err(Error::new("No tagged DOCX form fields"));
    }
    Ok(fields)
}

fn package(bytes: &[u8]) -> Result<(Archive, String), Error> {
    let archive = Archive::new(Arc::from(bytes)).map_err(|e| Error::new(e.to_string()))?;
    let mut parts = archive
        .entries()
        .iter()
        .filter(|entry| entry.name == "word/document.xml");
    let document = parts
        .next()
        .ok_or_else(|| Error::new("Missing word/document.xml"))?;
    if parts.next().is_some() || document.size > 16 * 1024 * 1024 {
        return Err(Error::new("Unsupported DOCX main part"));
    }
    let xml = archive
        .read(document)
        .map_err(|e| Error::new(e.to_string()))?;
    let xml = String::from_utf8(xml).map_err(|e| Error::new(e.to_string()))?;
    Ok((archive, xml))
}

/// First body position of each tagged field in a loaded DOCX.
pub fn field_positions(
    document: &ibis_doc_model::FlowDocument,
) -> BTreeMap<String, ibis_doc_model::FlowPos> {
    let mut positions = BTreeMap::new();
    for paragraph in ibis_doc_model::flow_command::all_paragraphs(document) {
        let mut offset = 0;
        for run in &paragraph.runs {
            if let Some(id) = run
                .control
                .as_ref()
                .and_then(|control| control.tag.strip_prefix(PREFIX))
            {
                positions
                    .entry(id.to_owned())
                    .or_insert(ibis_doc_model::FlowPos::new(paragraph.id, offset));
            }
            offset += run.len();
        }
    }
    positions
}

/// List the field IDs in the main document, including occurrence counts.
pub fn inspect(bytes: &[u8]) -> Result<BTreeMap<String, usize>, Error> {
    let (_, xml) = package(bytes)?;
    let xml = Document::parse(&xml).map_err(|e| Error::new(e.to_string()))?;
    let mut counts = BTreeMap::new();
    for field in fields(&xml)? {
        *counts.entry(field.id.to_owned()).or_default() += 1;
    }
    Ok(counts)
}

/// How a value is checked and shown for one field of a form definition: its type (`text`, `date-ja`, `number`), how many characters it may
/// show for it (`maxChars`), and, for a number, the Excel number format code that makes the text of the document (`format`, as in a cell;
/// `General` when absent). In the definition a field is either the type alone as a string (`"text"`) or `{type, maxChars, format}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldSpec {
    pub kind: String,
    pub max_chars: Option<usize>,
    pub format: Option<String>,
}

/// Why a value cannot go in a field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Violation {
    /// The value does not fit the type (not a number, not a date).
    Invalid,
    /// The text of the document would have `chars` characters, more than `max`.
    TooLong { chars: usize, max: usize },
}

impl FieldSpec {
    /// The spec of one entry of `fields`: a type string, or an object with `type` and optionally `maxChars` and `format`.
    pub fn from_json(value: &Value) -> Result<Self, Error> {
        let bad = |what: &str| Error::new(format!("Invalid field definition: {what}"));
        let (kind, max_chars, format) = match value {
            Value::String(kind) => (kind.as_str(), None, None),
            Value::Object(map) => {
                if let Some(key) = map.keys().find(|k| !matches!(k.as_str(), "type" | "maxChars" | "format")) {
                    return Err(bad(key));
                }
                let kind = map.get("type").and_then(Value::as_str).ok_or_else(|| bad("type"))?;
                let max = match map.get("maxChars") {
                    None => None,
                    Some(v) => Some(v.as_u64().filter(|n| *n > 0).and_then(|n| usize::try_from(n).ok()).ok_or_else(|| bad("maxChars"))?),
                };
                let format = match map.get("format") {
                    None => None,
                    Some(v) => Some(v.as_str().ok_or_else(|| bad("format"))?),
                };
                (kind, max, format)
            }
            _ => return Err(bad("a field is a type or an object")),
        };
        if !matches!(kind, "text" | "date-ja" | "number") {
            return Err(bad(kind));
        }
        if format.is_some() && kind != "number" {
            return Err(bad("format is for the type number"));
        }
        Ok(Self { kind: kind.to_owned(), max_chars, format: format.map(str::to_owned) })
    }

    /// The text the document shows for `value` (a number is read as a plain decimal and shown with the format), or why the value is
    /// refused as the wrong type. The length is not looked at; see [`FieldSpec::show`].
    pub fn shown(&self, value: &str) -> Result<String, Violation> {
        Ok(match self.kind.as_str() {
            "text" => value.replace("\r\n", "\n").replace('\r', "\n"),
            "date-ja" => japanese_date(value).ok_or(Violation::Invalid)?,
            _ => {
                let n = parse_number(value).ok_or(Violation::Invalid)?;
                let code = self.format.as_deref().unwrap_or("General");
                ibis_calc::numfmt::format_text_only(&ibis_calc::value::CellValue::Number(n), code, false)
            }
        })
    }

    /// The text the document shows for `value`, or why the value is refused. `maxChars` counts the characters of the shown text, not the
    /// line breaks. A value is never cut short.
    pub fn show(&self, value: &str) -> Result<String, Violation> {
        let text = self.shown(value)?;
        self.check_length(&text)?;
        Ok(text)
    }

    /// Whether the text the document shows is within `maxChars` (line breaks are not counted).
    pub fn check_length(&self, shown: &str) -> Result<(), Violation> {
        match self.max_chars {
            Some(max) => {
                let chars = shown.chars().filter(|c| *c != '\n' && *c != '\r').count();
                if chars > max { Err(Violation::TooLong { chars, max }) } else { Ok(()) }
            }
            None => Ok(()),
        }
    }
}

/// A plain decimal number (`-1234.5`, `1e3`); surrounding blanks are ignored, anything else (a thousands comma, a unit) is not a number.
pub fn parse_number(value: &str) -> Option<f64> {
    let t = value.trim();
    (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E')))
        .then(|| t.parse::<f64>().ok())
        .flatten()
        .filter(|n| n.is_finite())
}

/// The specs of the `fields` of a form definition, by ID.
pub fn field_specs(definition: &Value) -> Result<BTreeMap<String, FieldSpec>, Error> {
    definition["fields"]
        .as_object()
        .ok_or_else(|| Error::new("Missing field definitions"))?
        .iter()
        .map(|(id, v)| Ok((id.clone(), FieldSpec::from_json(v).map_err(|e| Error::new(format!("{id}: {e}")))?)))
        .collect()
}

/// Reiwa and Heisei dates (2019-05-01 onward, 1989-01-08 to 2019-04-30) from a
/// strict `YYYY-MM-DD` value; anything else (including dates that do not exist) is refused.
fn japanese_date(value: &str) -> Option<String> {
    let b = value.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let s = value.get(r)?;
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())?
    };
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if day == 0 || day > days {
        return None;
    }
    let (era, base) = if (year, month, day) >= (2019, 5, 1) {
        ("令和", 2018)
    } else if (year, month, day) >= (1989, 1, 8) {
        ("平成", 1988)
    } else {
        return None;
    };
    let y = year - base;
    let y = if y == 1 {
        "元".to_owned()
    } else {
        y.to_string()
    };
    Some(format!("{era}{y}年{month}月{day}日"))
}

/// Fill one copy of `bytes` per row of `csv` (in order), under `definition` (JSON or YAML).
pub fn fill_csv(bytes: &[u8], definition: &str, csv: &str) -> Result<Vec<Vec<u8>>, Error> {
    let definition = crate::form_data::parse_structured(definition)?;
    crate::form_data::records_from_csv(csv.trim_start_matches('\u{feff}'))?
        .iter()
        .map(|record| fill(bytes, &definition, record))
        .collect()
}

fn display(kind: &str, value: &str) -> Option<String> {
    match kind {
        "text" => Some(value.replace("\r\n", "\n").replace('\r', "\n")),
        "date-ja" => {
            let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
            if date.format("%Y-%m-%d").to_string() != value {
                return None;
            }
            let (era, base) = if date >= NaiveDate::from_ymd_opt(2019, 5, 1)? {
                ("令和", 2018)
            } else if date >= NaiveDate::from_ymd_opt(1989, 1, 8)? {
                ("平成", 1988)
            } else {
                return None;
            };
            let year = date.year() - base;
            let year = if year == 1 {
                "元".into()
            } else {
                year.to_string()
            };
            Some(format!("{era}{year}年{}月{}日", date.month(), date.day()))
        }
        _ => None,
    }
}

fn escape_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn write_text(value: &str) -> String {
    value
        .split('\n')
        .map(|line| {
            let text = line
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            format!(r#"<w:t xmlns:w="{W}" xml:space="preserve">{text}</w:t>"#)
        })
        .collect::<Vec<_>>()
        .join(&format!(r#"<w:br xmlns:w="{W}"/>"#))
}

fn same_form(definition: &Value, data: &Value) -> bool {
    let form = &definition["form"];
    form["id"].as_str().is_some_and(|id| !id.is_empty())
        && form["version"].as_u64().is_some_and(|v| v > 0)
        && *form == data["form"]
}

fn collect_values<'a>(
    object: &'a serde_json::Map<String, Value>,
    prefix: &str,
    values: &mut BTreeMap<String, &'a Value>,
) -> Result<(), Error> {
    for (key, value) in object {
        let id = format!("{prefix}{key}");
        if let Some(children) = value.as_object() {
            if children.is_empty() {
                return Err(Error::new(format!("Empty field group: {id}")));
            }
            collect_values(children, &format!("{id}."), values)?;
        } else if values.insert(id.clone(), value).is_some() {
            return Err(Error::new(format!("Duplicate record field: {id}")));
        }
    }
    Ok(())
}

/// Read a JSON or YAML form definition or record.
pub fn parse_input(text: &str, yaml: bool) -> Result<Value, Error> {
    if yaml {
        serde_saphyr::from_str(text).map_err(|e| Error::new(e.to_string()))
    } else {
        serde_json::from_str(text).map_err(|e| Error::new(e.to_string()))
    }
}

/// A field whose shown text is longer than its `maxChars`. The record is refused: a value is never cut short.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TooLong {
    pub field_id: String,
    /// The characters of the shown text (grapheme clusters, line breaks not counted).
    pub chars: usize,
    pub max_chars: usize,
}

impl std::fmt::Display for TooLong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({} characters, maxChars {})", self.field_id, self.chars, self.max_chars)
    }
}

/// The error a fill gives when fields are longer than their `maxChars`.
fn too_long_error(fields: &[TooLong]) -> Error {
    let list: Vec<String> = fields.iter().map(ToString::to_string).collect();
    Error::new(format!("Fields longer than maxChars: {}", list.join(", ")))
}

#[cfg(not(target_family = "wasm"))]
pub mod pdf;

struct RenderedValue {
    text: String,
    /// `(chars, maxChars)` when the shown text is longer than the field allows.
    too_long: Option<(usize, usize)>,
}

impl RenderedValue {
    fn too_long(&self, field_id: &str) -> Option<TooLong> {
        let (chars, max_chars) = self.too_long?;
        Some(TooLong { field_id: field_id.to_owned(), chars, max_chars })
    }
}

/// The values of a record as the form shows them; refused when a field is longer than its `maxChars`.
fn rendered_values(definition: &Value, data: &Value) -> Result<BTreeMap<String, RenderedValue>, Error> {
    let values = checked_values(definition, data)?;
    let too_long: Vec<_> = values.iter().filter_map(|(id, value)| value.too_long(id)).collect();
    if too_long.is_empty() { Ok(values) } else { Err(too_long_error(&too_long)) }
}

/// The fields of a record whose shown text is longer than their `maxChars` (empty when the record can be written). The values are
/// checked as a fill checks them, so a value of the wrong type is an error here too.
pub fn too_long_fields(definition: &Value, data: &Value) -> Result<Vec<TooLong>, Error> {
    Ok(checked_values(definition, data)?.iter().filter_map(|(id, value)| value.too_long(id)).collect())
}

/// [`too_long_fields`] for the fields an HTML layout prints (a field the layout does not use is not looked at).
pub fn html_too_long_fields(layout: &str, definition: &Value, data: &Value) -> Result<Vec<TooLong>, Error> {
    let values = checked_values(definition, data)?;
    let used = html_fields(layout, &values)?;
    Ok(used.iter().filter_map(|id| values[*id].too_long(id)).collect())
}

fn checked_values(
    definition: &Value,
    data: &Value,
) -> Result<BTreeMap<String, RenderedValue>, Error> {
    if !same_form(definition, data) {
        return Err(Error::new(
            "Record references a different form ID or version",
        ));
    }
    let declared = definition["fields"]
        .as_object()
        .ok_or_else(|| Error::new("Missing field definitions"))?;
    let object = data["data"]
        .as_object()
        .ok_or_else(|| Error::new("Missing record data"))?;
    let mut values = BTreeMap::new();
    collect_values(object, "", &mut values)?;
    if declared.len() != values.len() || !declared.keys().all(|id| values.contains_key(id)) {
        return Err(Error::new(
            "Definition and record must have the same field IDs",
        ));
    }
    declared
        .iter()
        .map(|(id, field)| {
            let invalid = || Error::new(format!("Invalid value or field type: {id}"));
            let kind = field
                .as_str()
                .or_else(|| field["type"].as_str())
                .ok_or_else(invalid)?;
            let value = if kind == "nonnegative-integer" {
                values[id].as_u64().map(|value| value.to_string())
            } else if kind == "number" {
                // A number is shown with its Excel number format code (`format`, General when absent), as `FieldSpec` does.
                let spec = FieldSpec::from_json(field).map_err(|_| invalid())?;
                values[id].as_str().and_then(|value| spec.shown(value).ok())
            } else {
                values[id].as_str().and_then(|value| display(kind, value))
            }
            .filter(|s| {
                s.chars().all(|c| {
                    matches!(c, '\t' | '\n') || c >= ' ' && !matches!(c, '\u{fffe}' | '\u{ffff}')
                })
            })
            .ok_or_else(invalid)?;
            let mut rendered = RenderedValue {
                text: value,
                too_long: None,
            };
            if let Some(limit) = field.get("maxChars") {
                let limit = limit
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|n| *n > 0)
                    .ok_or_else(|| Error::new(format!("Invalid maxChars: {id}")))?;
                // What is counted is what a reader sees: a base character with its combining marks or variation selector is one; line
                // breaks are not counted.
                let chars = rendered.text.graphemes(true).filter(|g| !matches!(*g, "\n" | "\r" | "\r\n")).count();
                if chars > limit {
                    rendered.too_long = Some((chars, limit));
                }
            }
            Ok((id.clone(), rendered))
        })
        .collect()
}

/// Fill text placeholders in a trusted HTML print layout. Markers belong in text nodes. Refused when a field the layout prints is
/// longer than its `maxChars`.
pub fn fill_html(layout: &str, definition: &Value, data: &Value) -> Result<String, Error> {
    render_html(layout, definition, data).map(|(document, _)| document)
}

/// Preview an HTML print form together with unsigned, typed claim candidates.
pub fn preview_html_claims(
    layout: &str,
    definition: &Value,
    record: &Value,
    mapping: &Value,
) -> Result<Value, Error> {
    if !same_form(definition, mapping) {
        return Err(Error::new(
            "Claim mapping references a different form ID or version",
        ));
    }
    let bindings = mapping["claims"]
        .as_object()
        .filter(|claims| !claims.is_empty())
        .ok_or_else(|| Error::new("Missing claim mappings"))?;
    let shown = checked_values(definition, record)?;
    let printed = html_fields(layout, &shown)?;
    let mut values = BTreeMap::new();
    let data = record["data"]
        .as_object()
        .ok_or_else(|| Error::new("Missing record data"))?;
    collect_values(data, "", &mut values)?;
    let labels = mapping
        .get("fieldLabels")
        .map(|labels| {
            labels
                .as_object()
                .ok_or_else(|| Error::new("fieldLabels must map field IDs to labels"))
        })
        .transpose()?;
    if let Some(labels) = labels {
        for (field, label) in labels {
            if !values.contains_key(field)
                || !label.as_str().is_some_and(|text| {
                    !text.trim().is_empty() && !text.chars().any(char::is_control)
                })
            {
                return Err(Error::new(format!("Invalid field label: {field}")));
            }
        }
    }
    let mut claims = serde_json::Map::new();
    for (claim, field) in bindings {
        let field = field
            .as_str()
            .filter(|_| !claim.trim().is_empty())
            .ok_or_else(|| Error::new(format!("Invalid mapping for claim: {claim}")))?;
        let field_name = || {
            labels
                .and_then(|labels| labels.get(field))
                .and_then(Value::as_str)
                .map_or_else(|| field.to_owned(), |label| format!("{label} ({field})"))
        };
        if !printed.contains(field) {
            return Err(Error::new(format!(
                "Claim field is absent from the print layout: {}",
                field_name()
            )));
        }
        if let Some(item) = shown[field].too_long(field) {
            return Err(Error::new(format!(
                "Claim field is longer than maxChars: {} ({} characters, limit {})",
                field_name(),
                item.chars,
                item.max_chars
            )));
        }
        let value = values[field];
        if value.as_str().is_some_and(|text| text.trim().is_empty()) {
            return Err(Error::new(format!(
                "Required claim field is blank: {}",
                field_name()
            )));
        }
        claims.insert(claim.clone(), value.clone());
    }
    let (html, _) = render_html(layout, definition, record)?;
    Ok(serde_json::json!({ "html": html, "claims": claims }))
}

/// The field IDs an HTML layout prints; an unknown or unclosed marker is an error.
fn html_fields<'a>(layout: &'a str, values: &BTreeMap<String, RenderedValue>) -> Result<BTreeSet<&'a str>, Error> {
    let mut used = BTreeSet::new();
    let mut tail = layout;
    while let Some((_, field)) = tail.split_once("{{") {
        let (id, after) = field.split_once("}}").ok_or_else(|| Error::new("Unclosed HTML form field"))?;
        if !values.contains_key(id.trim()) {
            return Err(Error::new(format!("Unknown HTML form field: {id}")));
        }
        used.insert(id.trim());
        tail = after;
    }
    Ok(used)
}

fn render_html<'a>(layout: &'a str, definition: &Value, data: &Value) -> Result<(String, BTreeSet<&'a str>), Error> {
    let values = checked_values(definition, data)?;
    let used = html_fields(layout, &values)?;
    let too_long: Vec<_> = used.iter().filter_map(|id| values[*id].too_long(id)).collect();
    if !too_long.is_empty() {
        return Err(too_long_error(&too_long));
    }
    let mut result = String::with_capacity(layout.len());
    let mut tail = layout;
    while let Some((before, field)) = tail.split_once("{{") {
        let (id, after) = field.split_once("}}").ok_or_else(|| Error::new("Unclosed HTML form field"))?;
        result.push_str(before);
        result.push_str(&escape_text(&values[id.trim()].text));
        tail = after;
    }
    result.push_str(tail);
    Ok((result, used))
}

/// Merge a text form definition and versioned record into DOCX. Refused when a field is longer than its `maxChars`.
pub fn fill(bytes: &[u8], definition: &Value, data: &Value) -> Result<Vec<u8>, Error> {
    let values = rendered_values(definition, data)?;
    verify_template_hash(bytes, &definition["templateSha256"], "DOCX")?;
    fill_docx_values(bytes, values)
}

/// List the fields as they will appear in the compiled DOCX.
pub fn inspect_markdown(bytes: &[u8]) -> Result<BTreeMap<String, usize>, Error> {
    inspect(&crate::markdown::import_markdown_to_docx_bytes(bytes)?)
}

/// Fill a versioned Markdown template and return a DOCX. Refused when a field is longer than its `maxChars`.
pub fn fill_markdown(
    bytes: &[u8],
    definition: &Value,
    data: &Value,
) -> Result<Vec<u8>, Error> {
    let values = rendered_values(definition, data)?;
    verify_template_hash(bytes, &definition["markdownTemplateSha256"], "Markdown")?;
    let docx = crate::markdown::import_markdown_to_docx_bytes(bytes)?;
    fill_docx_values(&docx, values)
}

fn verify_template_hash(bytes: &[u8], expected: &Value, format: &str) -> Result<(), Error> {
    let digest = format!("{:x}", Sha256::digest(bytes));
    if expected.as_str() == Some(digest.as_str()) {
        Ok(())
    } else {
        Err(Error::new(format!("{format} template does not match the form definition")))
    }
}

fn fill_docx_values(
    bytes: &[u8],
    values: BTreeMap<String, RenderedValue>,
) -> Result<Vec<u8>, Error> {
    let (archive, mut xml) = package(bytes)?;
    let document = Document::parse(&xml).map_err(|e| Error::new(e.to_string()))?;
    let fields = fields(&document)?;
    let ids: BTreeSet<&str> = fields.iter().map(|field| field.id).collect();
    if !ids.into_iter().eq(values.keys().map(String::as_str)) {
        return Err(Error::new(
            "Template and definition must have the same field IDs",
        ));
    }
    let mut replacements = Vec::with_capacity(fields.len());
    for Field {
        id,
        control,
        run,
        text,
    } in fields
    {
        let run_range = run.range();
        let text_range = text.range();
        let mut result = xml[run_range.start..text_range.start].to_owned();
        result.push_str(&write_text(&values[id].text));
        result.push_str(&xml[text_range.end..run_range.end]);
        replacements.push((control.range(), result));
    }
    for (range, value) in replacements.into_iter().rev() {
        xml.replace_range(range, &value);
    }

    Document::parse(&xml).map_err(|e| Error::new(e.to_string()))?;
    let mut output = Writer::new();
    output.set_comment(archive.comment());
    for entry in archive.entries() {
        if entry.name.starts_with("_xmlsignatures/") {
            return Err(Error::new("Signed DOCX templates are unsupported"));
        }
        let result = if entry.name == "word/document.xml" {
            output.add(&entry.name, entry.meta, xml.as_bytes())
        } else {
            output.copy(&archive, entry)
        };
        result.map_err(|e| Error::new(e.to_string()))?;
    }
    output.finish().map_err(|e| Error::new(e.to_string()))
}
