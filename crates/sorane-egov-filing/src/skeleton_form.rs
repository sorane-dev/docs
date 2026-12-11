use std::collections::{BTreeMap, HashMap};

use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};

use crate::error::FilingError;

/// Inferred input type for a skeleton XML form field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FieldType {
    Text,
    Number,
    Date,
    Code,
    Boolean,
}

/// A single editable leaf field extracted from a skeleton XML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormField {
    pub xpath: String,
    pub label: String,
    pub field_type: FieldType,
    pub required: bool,
    pub current_value: String,
}

/// Dynamic form intermediate representation derived from an e-Gov skeleton XML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DynamicFormSchema {
    pub root_name: String,
    pub fields: Vec<FormField>,
}

impl DynamicFormSchema {
    /// Parse a blank or partially-filled e-Gov skeleton XML and extract editable leaf fields.
    pub fn from_skeleton_xml(xml: &[u8]) -> Result<Self, FilingError> {
        let xml_str = std::str::from_utf8(xml.strip_prefix(b"\xef\xbb\xbf").unwrap_or(xml))
            .map_err(|e| FilingError::Xml(format!("skeleton XML is not valid UTF-8: {e}")))?;
        let doc = Document::parse(xml_str)
            .map_err(|e| FilingError::Xml(format!("failed to parse skeleton XML: {e}")))?;
        let root = doc.root_element();

        let mut fields = Vec::new();
        collect_leaf_fields(root, &format!("/{}", root.tag_name().name()), &mut fields);

        Ok(Self {
            root_name: root.tag_name().name().to_string(),
            fields,
        })
    }
}

/// Inject user/VC field values (keyed by XPath) into a skeleton XML while preserving
/// original declarations, namespaces, attributes, comments, and untouched elements.
pub fn fill_skeleton_xml(
    skeleton_xml: &[u8],
    values: &BTreeMap<String, String>,
) -> Result<Vec<u8>, FilingError> {
    let xml_str = std::str::from_utf8(
        skeleton_xml
            .strip_prefix(b"\xef\xbb\xbf")
            .unwrap_or(skeleton_xml),
    )
    .map_err(|e| FilingError::Xml(format!("skeleton XML is not valid UTF-8: {e}")))?;
    let doc = Document::parse(xml_str)
        .map_err(|e| FilingError::Xml(format!("failed to parse skeleton XML: {e}")))?;
    let root = doc.root_element();

    let mut targets: Vec<(usize, usize, String)> = Vec::new();
    collect_fill_targets(
        root,
        &format!("/{}", root.tag_name().name()),
        xml_str,
        values,
        &mut targets,
    )?;

    // Apply edits from back to front so earlier byte offsets remain valid.
    targets.sort_by(|a, b| b.0.cmp(&a.0));

    let mut out = xml_str.to_string();
    for (start, end, replacement) in targets {
        out.replace_range(start..end, &replacement);
    }
    Ok(out.into_bytes())
}

fn collect_leaf_fields(node: Node<'_, '_>, current_xpath: &str, out: &mut Vec<FormField>) {
    if node.tag_name().name() == "Signature" {
        return;
    }
    let child_elements: Vec<Node<'_, '_>> = node.children().filter(|c| c.is_element()).collect();
    if child_elements.is_empty() {
        let name = node.tag_name().name();
        let label = node
            .attribute("label")
            .or_else(|| node.attribute("name"))
            .unwrap_or(name)
            .to_string();
        let required = node
            .attribute("required")
            .or_else(|| node.attribute("必須"))
            .is_some_and(|v| v == "true" || v == "1");
        let field_type = infer_field_type(name, node.attribute("type"));
        let current_value = node.text().unwrap_or("").trim().to_string();

        out.push(FormField {
            xpath: current_xpath.to_string(),
            label,
            field_type,
            required,
            current_value,
        });
        return;
    }

    let child_paths = indexed_child_xpaths(&child_elements, current_xpath);
    for (child, child_xpath) in child_elements.into_iter().zip(child_paths) {
        collect_leaf_fields(child, &child_xpath, out);
    }
}

fn collect_fill_targets(
    node: Node<'_, '_>,
    current_xpath: &str,
    xml_str: &str,
    values: &BTreeMap<String, String>,
    targets: &mut Vec<(usize, usize, String)>,
) -> Result<(), FilingError> {
    if node.tag_name().name() == "Signature" {
        return Ok(());
    }
    let child_elements: Vec<Node<'_, '_>> = node.children().filter(|c| c.is_element()).collect();
    if child_elements.is_empty() {
        if let Some(new_val) = values.get(current_xpath) {
            let range = node.range();
            let raw = &xml_str[range.clone()];
            let escaped = escape_xml_text(new_val);
            if raw.ends_with("/>") {
                let tag_name = raw[1..raw.len() - 2]
                    .split(|c: char| c.is_whitespace())
                    .next()
                    .ok_or_else(|| FilingError::Xml("malformed self-closing tag".into()))?;
                let replacement = format!("{}>{escaped}</{tag_name}>", &raw[..raw.len() - 2]);
                targets.push((range.start, range.end, replacement));
            } else {
                let open_end = raw.find('>').ok_or_else(|| {
                    FilingError::Xml(format!("malformed start tag at {current_xpath}"))
                })?;
                let close_start = raw.rfind("</").ok_or_else(|| {
                    FilingError::Xml(format!("malformed end tag at {current_xpath}"))
                })?;
                if open_end + 1 <= close_start {
                    targets.push((
                        range.start + open_end + 1,
                        range.start + close_start,
                        escaped,
                    ));
                }
            }
        }
        return Ok(());
    }

    let child_paths = indexed_child_xpaths(&child_elements, current_xpath);
    for (child, child_xpath) in child_elements.into_iter().zip(child_paths) {
        collect_fill_targets(child, &child_xpath, xml_str, values, targets)?;
    }
    Ok(())
}

fn indexed_child_xpaths(children: &[Node<'_, '_>], parent_xpath: &str) -> Vec<String> {
    let mut totals: HashMap<&str, usize> = HashMap::new();
    for child in children {
        *totals.entry(child.tag_name().name()).or_insert(0) += 1;
    }
    let mut seen: HashMap<&str, usize> = HashMap::new();
    children
        .iter()
        .map(|child| {
            let name = child.tag_name().name();
            let idx = seen.entry(name).or_insert(0);
            *idx += 1;
            if totals.get(name).copied().unwrap_or(0) > 1 {
                format!("{parent_xpath}/{name}[{}]", *idx)
            } else {
                format!("{parent_xpath}/{name}")
            }
        })
        .collect()
}

fn infer_field_type(name: &str, explicit_type: Option<&str>) -> FieldType {
    if let Some(t) = explicit_type {
        match t.to_ascii_lowercase().as_str() {
            "number" | "integer" | "decimal" => return FieldType::Number,
            "date" => return FieldType::Date,
            "boolean" | "bool" => return FieldType::Boolean,
            "code" => return FieldType::Code,
            _ => {}
        }
    }
    let lower = name.to_ascii_lowercase();
    if name.contains("日付") || name.contains("年月日") || lower.contains("date") {
        FieldType::Date
    } else if name.contains("金額") || name.contains("人数") || lower.contains("amount") {
        FieldType::Number
    } else if name.contains("フラグ") || name.contains("有無") || lower.starts_with("is_") {
        FieldType::Boolean
    } else if name.contains("コード") || name.contains("番号") || lower.ends_with("id") {
        FieldType::Code
    } else {
        FieldType::Text
    }
}

fn escape_xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_schema_and_fills_skeleton_preserving_structure() {
        let skeleton = r#"<?xml version="1.0" encoding="UTF-8"?>
<届書 xmlns="urn:egov:test">
  <!-- 申請者情報 -->
  <申請者>
    <氏名 required="true"></氏名>
    <個人番号/>
    <届出年月日 type="date"/>
  </申請者>
  <明細>
    <金額>0</金額>
  </明細>
  <明細>
    <金額>0</金額>
  </明細>
</届書>"#
            .as_bytes();

        let schema = DynamicFormSchema::from_skeleton_xml(skeleton).expect("schema parse");
        assert_eq!(schema.root_name, "届書");
        assert_eq!(schema.fields.len(), 5);
        assert_eq!(schema.fields[0].xpath, "/届書/申請者/氏名");
        assert!(schema.fields[0].required);
        assert_eq!(schema.fields[1].xpath, "/届書/申請者/個人番号");
        assert_eq!(schema.fields[1].field_type, FieldType::Code);
        assert_eq!(schema.fields[2].field_type, FieldType::Date);
        assert_eq!(schema.fields[3].xpath, "/届書/明細[1]/金額");
        assert_eq!(schema.fields[4].xpath, "/届書/明細[2]/金額");

        let mut values = BTreeMap::new();
        values.insert("/届書/申請者/氏名".into(), "空音 & 太郎".into());
        values.insert("/届書/申請者/個人番号".into(), "123456789012".into());
        values.insert("/届書/申請者/届出年月日".into(), "2026-12-11".into());
        values.insert("/届書/明細[2]/金額".into(), "50000".into());

        let filled = fill_skeleton_xml(skeleton, &values).expect("fill skeleton");
        let filled_str = String::from_utf8(filled).unwrap();
        assert!(filled_str.contains("<氏名 required=\"true\">空音 &amp; 太郎</氏名>"));
        assert!(filled_str.contains("<個人番号>123456789012</個人番号>"));
        assert!(filled_str.contains("<届出年月日 type=\"date\">2026-12-11</届出年月日>"));
        assert!(filled_str.contains("<!-- 申請者情報 -->"));
        // First 明細 remains 0, second 明細 updated to 50000
        assert!(filled_str.contains("<金額>0</金額>"));
        assert!(filled_str.contains("<金額>50000</金額>"));
    }
}
