use std::collections::{BTreeMap, HashMap};

use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};

use crate::error::FilingError;
use crate::mapping::infer_vc_claim;

/// Inferred input type for a skeleton XML form field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FieldType {
    Text,
    Number,
    Date,
    Code,
    Boolean,
}

/// Character-width / format constraint derived from XSD or procedure metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CharWidth {
    Any,
    FullWidth,
    HalfWidth,
    HalfWidthKana,
    DigitsOnly,
}

/// Allowed code-list option for a `Code` field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldOption {
    pub value: String,
    pub label: String,
}

/// Validation constraints for a form field.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldConstraints {
    #[serde(default)]
    pub max_length: Option<usize>,
    #[serde(default)]
    pub pattern: Option<String>,
    #[serde(default)]
    pub char_width: Option<CharWidth>,
}

/// Optional XSD / procedure metadata overlay for a specific XPath.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldMetadataOverride {
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub required: Option<bool>,
    #[serde(default)]
    pub field_type: Option<FieldType>,
    #[serde(default)]
    pub vc_claim: Option<String>,
    #[serde(default)]
    pub options: Vec<FieldOption>,
    #[serde(default)]
    pub constraints: Option<FieldConstraints>,
}

/// A single editable leaf field extracted from a skeleton XML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormField {
    pub xpath: String,
    pub label: String,
    pub field_type: FieldType,
    pub required: bool,
    pub current_value: String,
    /// Inferred or overridden canonical VC/Prefill claim key (e.g. `"my_number"`, `"full_name"`).
    #[serde(default)]
    pub vc_claim: Option<String>,
    /// Parent repeatable container XPath if this field belongs to a multi-row group (e.g. `/届書/明細`).
    #[serde(default)]
    pub repeatable_group: Option<String>,
    /// Code-list choices when known.
    #[serde(default)]
    pub options: Vec<FieldOption>,
    /// Input constraints (max length, regex pattern, character width).
    #[serde(default)]
    pub constraints: Option<FieldConstraints>,
}

/// Dynamic form intermediate representation derived from an e-Gov skeleton XML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DynamicFormSchema {
    pub root_name: String,
    pub fields: Vec<FormField>,
    /// Container XPaths that represent repeatable row/detail blocks.
    #[serde(default)]
    pub repeatable_groups: Vec<String>,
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
        let mut repeatable_groups = Vec::new();
        collect_leaf_fields(
            root,
            &format!("/{}", root.tag_name().name()),
            None,
            &mut fields,
            &mut repeatable_groups,
        );

        Ok(Self {
            root_name: root.tag_name().name().to_string(),
            fields,
            repeatable_groups,
        })
    }

    /// Apply XSD / procedure-specific metadata overrides (options, constraints, VC claims)
    /// keyed by exact XPath or normalized XPath (without `[n]` indices).
    pub fn apply_metadata_overrides(&mut self, overrides: &BTreeMap<String, FieldMetadataOverride>) {
        for field in &mut self.fields {
            let normalized = strip_xpath_indices(&field.xpath);
            let Some(ov) = overrides.get(&field.xpath).or_else(|| overrides.get(&normalized)) else {
                continue;
            };
            if let Some(label) = &ov.label {
                field.label = label.clone();
            }
            if let Some(req) = ov.required {
                field.required = req;
            }
            if let Some(ft) = ov.field_type {
                field.field_type = ft;
            }
            if let Some(vc) = &ov.vc_claim {
                field.vc_claim = Some(vc.clone());
            }
            if !ov.options.is_empty() {
                field.options = ov.options.clone();
            }
            if let Some(c) = &ov.constraints {
                field.constraints = Some(c.clone());
            }
        }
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

fn collect_leaf_fields(
    node: Node<'_, '_>,
    current_xpath: &str,
    current_repeatable_group: Option<&str>,
    out: &mut Vec<FormField>,
    repeatable_groups: &mut Vec<String>,
) {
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
        let vc_claim = infer_vc_claim(name, current_xpath);
        let options = default_options_for_element(name);

        out.push(FormField {
            xpath: current_xpath.to_string(),
            label,
            field_type,
            required,
            current_value,
            vc_claim,
            repeatable_group: current_repeatable_group.map(str::to_string),
            options,
            constraints: None,
        });
        return;
    }

    let (child_paths, child_groups) = indexed_child_xpaths(&child_elements, current_xpath);
    for group in &child_groups {
        if let Some(g) = group
            && !repeatable_groups.contains(g)
        {
            repeatable_groups.push(g.clone());
        }
    }

    for ((child, child_xpath), child_group) in child_elements
        .into_iter()
        .zip(child_paths)
        .zip(child_groups)
    {
        let next_group = child_group.as_deref().or(current_repeatable_group);
        collect_leaf_fields(child, &child_xpath, next_group, out, repeatable_groups);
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

    let (child_paths, _) = indexed_child_xpaths(&child_elements, current_xpath);
    for (child, child_xpath) in child_elements.into_iter().zip(child_paths) {
        collect_fill_targets(child, &child_xpath, xml_str, values, targets)?;
    }
    Ok(())
}

fn indexed_child_xpaths(
    children: &[Node<'_, '_>],
    parent_xpath: &str,
) -> (Vec<String>, Vec<Option<String>>) {
    let mut totals: HashMap<&str, usize> = HashMap::new();
    for child in children {
        *totals.entry(child.tag_name().name()).or_insert(0) += 1;
    }
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let mut paths = Vec::with_capacity(children.len());
    let mut groups = Vec::with_capacity(children.len());

    for child in children {
        let name = child.tag_name().name();
        let idx = seen.entry(name).or_insert(0);
        *idx += 1;
        let is_repeated = totals.get(name).copied().unwrap_or(0) > 1
            || child.attribute("repeatable").is_some_and(|v| v == "true" || v == "1")
            || matches!(name, "明細" | "被保険者明細" | "扶養親族" | "被保険者");
        if totals.get(name).copied().unwrap_or(0) > 1 {
            paths.push(format!("{parent_xpath}/{name}[{}]", *idx));
        } else {
            paths.push(format!("{parent_xpath}/{name}"));
        }
        groups.push(if is_repeated {
            Some(format!("{parent_xpath}/{name}"))
        } else {
            None
        });
    }
    (paths, groups)
}

fn strip_xpath_indices(xpath: &str) -> String {
    let mut out = String::with_capacity(xpath.len());
    let mut skip = false;
    for ch in xpath.chars() {
        match ch {
            '[' => skip = true,
            ']' => skip = false,
            _ if !skip => out.push(ch),
            _ => {}
        }
    }
    out
}

fn default_options_for_element(name: &str) -> Vec<FieldOption> {
    match name {
        "性別" => vec![
            FieldOption {
                value: "1".into(),
                label: "男".into(),
            },
            FieldOption {
                value: "2".into(),
                label: "女".into(),
            },
        ],
        "元号" => vec![
            FieldOption {
                value: "5".into(),
                label: "令和".into(),
            },
            FieldOption {
                value: "4".into(),
                label: "平成".into(),
            },
            FieldOption {
                value: "3".into(),
                label: "昭和".into(),
            },
        ],
        _ => Vec::new(),
    }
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
    } else if name.contains("金額")
        || name.contains("月額")
        || name.contains("人数")
        || lower.contains("amount")
    {
        FieldType::Number
    } else if name.contains("フラグ") || name.contains("有無") || lower.starts_with("is_") {
        FieldType::Boolean
    } else if name.contains("コード")
        || name.contains("番号")
        || name.contains("区分")
        || name == "性別"
        || name == "元号"
        || lower.ends_with("id")
    {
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
        assert_eq!(schema.fields[0].vc_claim.as_deref(), Some("full_name"));
        assert_eq!(schema.fields[1].xpath, "/届書/申請者/個人番号");
        assert_eq!(schema.fields[1].field_type, FieldType::Code);
        assert_eq!(schema.fields[1].vc_claim.as_deref(), Some("my_number"));
        assert_eq!(schema.fields[2].field_type, FieldType::Date);
        assert_eq!(schema.fields[3].xpath, "/届書/明細[1]/金額");
        assert_eq!(schema.fields[3].repeatable_group.as_deref(), Some("/届書/明細"));
        assert_eq!(schema.fields[4].xpath, "/届書/明細[2]/金額");
        assert_eq!(schema.repeatable_groups, vec!["/届書/明細"]);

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
        assert!(filled_str.contains("<金額>0</金額>"));
        assert!(filled_str.contains("<金額>50000</金額>"));
    }

    #[test]
    fn binds_vc_claims_across_representative_procedures_and_extracts_back() {
        // 1. 雇用保険被保険者資格取得届
        let employment_xml = r#"<雇用保険資格取得届>
  <事業所番号/>
  <被保険者>
    <被保険者氏名/>
    <個人番号/>
    <生年月日/>
    <性別/>
    <取得区分/>
  </被保険者>
</雇用保険資格取得届>"#
            .as_bytes();

        let mut schema = DynamicFormSchema::from_skeleton_xml(employment_xml).unwrap();
        assert_eq!(schema.fields[4].options.len(), 2); // 性別: 男/女
        assert_eq!(schema.fields[5].field_type, FieldType::Code); // 取得区分

        let mut overrides = BTreeMap::new();
        overrides.insert(
            "/雇用保険資格取得届/被保険者/個人番号".into(),
            FieldMetadataOverride {
                constraints: Some(FieldConstraints {
                    max_length: Some(12),
                    pattern: Some(r"^\d{12}$".into()),
                    char_width: Some(CharWidth::DigitsOnly),
                }),
                ..Default::default()
            },
        );
        schema.apply_metadata_overrides(&overrides);
        assert_eq!(
            schema.fields[2]
                .constraints
                .as_ref()
                .and_then(|c| c.max_length),
            Some(12)
        );

        let mut vc = BTreeMap::new();
        vc.insert("family_name".into(), "空音".into());
        vc.insert("given_name".into(), "太郎".into());
        vc.insert("my_number".into(), "123456789012".into());
        vc.insert("birth_date".into(), "1990-05-01".into());
        vc.insert("establishment_number".into(), "1301-123456-7".into());

        let bound = schema.bind_vc_claims(&vc);
        assert_eq!(
            bound.get("/雇用保険資格取得届/被保険者/被保険者氏名").map(String::as_str),
            Some("空音 太郎")
        );
        assert_eq!(
            bound.get("/雇用保険資格取得届/被保険者/個人番号").map(String::as_str),
            Some("123456789012")
        );

        let filled = fill_skeleton_xml(employment_xml, &bound).unwrap();
        let filled_str = String::from_utf8(filled).unwrap();
        assert!(filled_str.contains("<被保険者氏名>空音 太郎</被保険者氏名>"));

        let roundtrip_vc = schema.extract_vc_claims(&bound);
        assert_eq!(roundtrip_vc.get("full_name").map(String::as_str), Some("空音 太郎"));
        assert_eq!(roundtrip_vc.get("my_number").map(String::as_str), Some("123456789012"));

        // 2. 36協定届 (split/combined address syntax gap)
        let labor_36_xml = r#"<協定届>
  <事業の名称/>
  <事業場所在地/>
  <使用者職氏名/>
</協定届>"#
            .as_bytes();
        let schema_36 = DynamicFormSchema::from_skeleton_xml(labor_36_xml).unwrap();
        let mut vc_org = vc.clone();
        vc_org.insert("organization_name".into(), "株式会社空音".into());
        vc_org.insert("address.region".into(), "東京都".into());
        vc_org.insert("address.locality".into(), "千代田区".into());
        vc_org.insert("address.street_address".into(), "1-1-1".into());

        let bound_36 = schema_36.bind_vc_claims(&vc_org);
        assert_eq!(
            bound_36.get("/協定届/事業場所在地").map(String::as_str),
            Some("東京都千代田区1-1-1")
        );
        assert_eq!(
            bound_36.get("/協定届/事業の名称").map(String::as_str),
            Some("株式会社空音")
        );
    }
}
