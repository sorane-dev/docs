use std::collections::{BTreeMap, HashMap};

use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};

use crate::error::FilingError;
use crate::skeleton_form::{
    DynamicFormSchema, FieldConstraints, FieldMetadataOverride, FieldOption, FieldType,
};

const XS_NS: &str = "http://www.w3.org/2001/XMLSchema";

/// A single field-level validation issue against [`DynamicFormSchema`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationIssue {
    pub xpath: String,
    pub label: String,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
struct SimpleTypeSpec {
    field_type: Option<FieldType>,
    options: Vec<FieldOption>,
    max_length: Option<usize>,
    pattern: Option<String>,
}

fn is_xs(node: Node<'_, '_>, local: &str) -> bool {
    node.is_element()
        && node.tag_name().name() == local
        && node.tag_name().namespace().is_none_or(|ns| ns == XS_NS)
}

/// Extract [`FieldMetadataOverride`] entries from a W3C XML Schema (`.xsd`) document.
pub fn extract_xsd_overrides(
    xsd_bytes: &[u8],
) -> Result<BTreeMap<String, FieldMetadataOverride>, FilingError> {
    let xsd_str = std::str::from_utf8(xsd_bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(xsd_bytes))
        .map_err(|e| FilingError::Xml(format!("XSD is not valid UTF-8: {e}")))?;
    let doc = Document::parse(xsd_str)
        .map_err(|e| FilingError::Xml(format!("failed to parse XSD: {e}")))?;
    let root = doc.root_element();

    let mut named_simple_types: HashMap<String, SimpleTypeSpec> = HashMap::new();
    let mut named_complex_types: HashMap<String, Node<'_, '_>> = HashMap::new();

    for child in root.children().filter(|c| c.is_element()) {
        if is_xs(child, "simpleType")
            && let Some(name) = child.attribute("name")
        {
            named_simple_types.insert(name.to_string(), parse_simple_type(child));
        } else if is_xs(child, "complexType")
            && let Some(name) = child.attribute("name")
        {
            named_complex_types.insert(name.to_string(), child);
        }
    }

    let mut overrides = BTreeMap::new();
    for child in root.children().filter(|c| c.is_element()) {
        if is_xs(child, "element")
            && let Some(name) = child.attribute("name")
        {
            let xpath = format!("/{name}");
            collect_element_overrides(
                child,
                &xpath,
                &named_simple_types,
                &named_complex_types,
                &mut overrides,
            );
        }
    }
    Ok(overrides)
}

fn collect_element_overrides(
    elem: Node<'_, '_>,
    xpath: &str,
    simple_types: &HashMap<String, SimpleTypeSpec>,
    complex_types: &HashMap<String, Node<'_, '_>>,
    out: &mut BTreeMap<String, FieldMetadataOverride>,
) {
    let required = elem.attribute("minOccurs").is_some_and(|v| v == "1");

    let mut spec = SimpleTypeSpec::default();
    if let Some(type_attr) = elem.attribute("type") {
        let local_type = type_attr.split(':').next_back().unwrap_or(type_attr);
        if let Some(ct) = complex_types.get(local_type) {
            walk_complex_type(*ct, xpath, simple_types, complex_types, out);
            return;
        }
        if let Some(st) = simple_types.get(local_type) {
            spec = st.clone();
        } else {
            spec.field_type = map_xsd_builtin_type(local_type);
        }
    }

    if let Some(inline_ct) = elem.children().find(|c| is_xs(*c, "complexType")) {
        walk_complex_type(inline_ct, xpath, simple_types, complex_types, out);
        return;
    }

    if let Some(inline_st) = elem.children().find(|c| is_xs(*c, "simpleType")) {
        spec = parse_simple_type(inline_st);
    }

    let has_constraints = spec.max_length.is_some() || spec.pattern.is_some();
    if required || spec.field_type.is_some() || !spec.options.is_empty() || has_constraints {
        out.insert(
            xpath.to_string(),
            FieldMetadataOverride {
                label: None,
                required: if required { Some(true) } else { None },
                field_type: spec.field_type,
                vc_claim: None,
                options: spec.options,
                constraints: if has_constraints {
                    Some(FieldConstraints {
                        max_length: spec.max_length,
                        pattern: spec.pattern,
                        char_width: None,
                    })
                } else {
                    None
                },
            },
        );
    }
}

fn walk_complex_type(
    ct: Node<'_, '_>,
    parent_xpath: &str,
    simple_types: &HashMap<String, SimpleTypeSpec>,
    complex_types: &HashMap<String, Node<'_, '_>>,
    out: &mut BTreeMap<String, FieldMetadataOverride>,
) {
    for child in ct.descendants().filter(|n| is_xs(*n, "element")) {
        // Only process direct element children under sequence/all/choice inside this complexType
        let is_nested_in_inner_ct = child
            .ancestors()
            .skip(1)
            .take_while(|a| *a != ct)
            .any(|a| is_xs(a, "complexType"));
        if is_nested_in_inner_ct {
            continue;
        }
        if let Some(name) = child.attribute("name") {
            let child_xpath = format!("{parent_xpath}/{name}");
            collect_element_overrides(child, &child_xpath, simple_types, complex_types, out);
        }
    }
}

fn parse_simple_type(st: Node<'_, '_>) -> SimpleTypeSpec {
    let mut spec = SimpleTypeSpec::default();
    let Some(restriction) = st.children().find(|c| is_xs(*c, "restriction")) else {
        return spec;
    };
    if let Some(base) = restriction.attribute("base") {
        let local_base = base.split(':').next_back().unwrap_or(base);
        spec.field_type = map_xsd_builtin_type(local_base);
    }
    for facet in restriction.children().filter(|c| c.is_element()) {
        if is_xs(facet, "enumeration")
            && let Some(val) = facet.attribute("value")
        {
            let label = facet
                .descendants()
                .find(|n| is_xs(*n, "documentation"))
                .and_then(|d| d.text())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(val)
                .to_string();
            spec.options.push(FieldOption {
                value: val.to_string(),
                label,
            });
            spec.field_type = Some(FieldType::Code);
        } else if is_xs(facet, "maxLength")
            && let Some(v) = facet.attribute("value")
            && let Ok(n) = v.parse::<usize>()
        {
            spec.max_length = Some(n);
        } else if is_xs(facet, "pattern")
            && let Some(v) = facet.attribute("value")
        {
            spec.pattern = Some(v.to_string());
        }
    }
    spec
}

fn map_xsd_builtin_type(local_name: &str) -> Option<FieldType> {
    match local_name {
        "integer" | "int" | "long" | "decimal" | "nonNegativeInteger" | "positiveInteger" => {
            Some(FieldType::Number)
        }
        "date" | "dateTime" => Some(FieldType::Date),
        "boolean" => Some(FieldType::Boolean),
        _ => None,
    }
}

impl DynamicFormSchema {
    /// Parse W3C XML Schema (`.xsd`) constraints and enumerations and overlay them onto this schema.
    pub fn apply_xsd_bytes(&mut self, xsd_bytes: &[u8]) -> Result<(), FilingError> {
        let overrides = extract_xsd_overrides(xsd_bytes)?;
        self.apply_metadata_overrides(&overrides);
        Ok(())
    }

    /// Validate XPath-keyed form values against `required`, `options`, `max_length`, and `char_width`.
    pub fn validate_values(&self, values: &BTreeMap<String, String>) -> Vec<ValidationIssue> {
        let mut issues = Vec::new();
        for field in &self.fields {
            let val = values
                .get(&field.xpath)
                .map(String::as_str)
                .unwrap_or(field.current_value.as_str())
                .trim();

            if field.required && val.is_empty() {
                issues.push(ValidationIssue {
                    xpath: field.xpath.clone(),
                    label: field.label.clone(),
                    message: "必須項目が未入力です".into(),
                });
                continue;
            }
            if val.is_empty() {
                continue;
            }
            if !field.options.is_empty() && !field.options.iter().any(|o| o.value == val) {
                issues.push(ValidationIssue {
                    xpath: field.xpath.clone(),
                    label: field.label.clone(),
                    message: format!("選択肢にないコード値です: {val}"),
                });
            }
            if let Some(c) = &field.constraints {
                if let Some(max_len) = c.max_length
                    && val.chars().count() > max_len
                {
                    issues.push(ValidationIssue {
                        xpath: field.xpath.clone(),
                        label: field.label.clone(),
                        message: format!("最大文字数（{max_len}文字）を超えています"),
                    });
                }
                if let Some(width) = c.char_width {
                    match width {
                        crate::skeleton_form::CharWidth::DigitsOnly
                            if !val.chars().all(|ch| ch.is_ascii_digit()) =>
                        {
                            issues.push(ValidationIssue {
                                xpath: field.xpath.clone(),
                                label: field.label.clone(),
                                message: "半角数字のみ入力可能です".into(),
                            });
                        }
                        crate::skeleton_form::CharWidth::FullWidth
                            if val.chars().any(|ch| ch.is_ascii()) =>
                        {
                            issues.push(ValidationIssue {
                                xpath: field.xpath.clone(),
                                label: field.label.clone(),
                                message: "全角文字で入力してください".into(),
                            });
                        }
                        crate::skeleton_form::CharWidth::HalfWidth if !val.is_ascii() => {
                            issues.push(ValidationIssue {
                                xpath: field.xpath.clone(),
                                label: field.label.clone(),
                                message: "半角文字で入力してください".into(),
                            });
                        }
                        _ => {}
                    }
                }
            }
        }
        issues
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_xsd_enumerations_max_length_and_validates_values() {
        let skeleton = r#"<雇用保険資格取得届>
  <被保険者氏名/>
  <個人番号/>
  <取得区分/>
</雇用保険資格取得届>"#
            .as_bytes();

        let xsd = r#"<?xml version="1.0" encoding="UTF-8"?>
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="MyNumberType">
    <xs:restriction base="xs:string">
      <xs:maxLength value="12"/>
      <xs:pattern value="^\d{12}$"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:element name="雇用保険資格取得届">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="被保険者氏名" type="xs:string" minOccurs="1"/>
        <xs:element name="個人番号" type="MyNumberType" minOccurs="1"/>
        <xs:element name="取得区分" minOccurs="1">
          <xs:simpleType>
            <xs:restriction base="xs:string">
              <xs:enumeration value="1">
                <xs:annotation><xs:documentation>新規</xs:documentation></xs:annotation>
              </xs:enumeration>
              <xs:enumeration value="2">
                <xs:annotation><xs:documentation>再取得</xs:documentation></xs:annotation>
              </xs:enumeration>
            </xs:restriction>
          </xs:simpleType>
        </xs:element>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
</xs:schema>"#
            .as_bytes();

        let mut schema = DynamicFormSchema::from_skeleton_xml(skeleton).unwrap();
        schema.apply_xsd_bytes(xsd).unwrap();

        assert!(schema.fields[0].required);
        assert_eq!(
            schema.fields[1].constraints.as_ref().and_then(|c| c.max_length),
            Some(12)
        );
        assert_eq!(schema.fields[2].options.len(), 2);
        assert_eq!(schema.fields[2].options[0].label, "新規");

        // Missing required + invalid code + exceeding max_length
        let mut bad = BTreeMap::new();
        bad.insert("/雇用保険資格取得届/個人番号".into(), "1234567890123".into());
        bad.insert("/雇用保険資格取得届/取得区分".into(), "9".into());
        let issues = schema.validate_values(&bad);
        assert_eq!(issues.len(), 3);

        // Valid values pass with 0 issues
        let mut good = BTreeMap::new();
        good.insert("/雇用保険資格取得届/被保険者氏名".into(), "空音 太郎".into());
        good.insert("/雇用保険資格取得届/個人番号".into(), "123456789012".into());
        good.insert("/雇用保険資格取得届/取得区分".into(), "1".into());
        assert!(schema.validate_values(&good).is_empty());
    }
}
