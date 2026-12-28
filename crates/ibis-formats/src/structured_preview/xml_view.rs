// SPDX-License-Identifier: AGPL-3.0-only

//! Local display definitions for namespace-aware XML previews.

use std::collections::BTreeMap;

use roxmltree::{ExpandedName, Node};
use sorane_xml::{ValueFormat, ViewEntry, XmlViewDefinition};

use crate::xml;

use super::{Field, MAX_BYTES, Preview, SIZE_LIMIT_ERROR, check_depth, push, xml_name};

pub const MAX_DEFINITION_BYTES: usize = MAX_BYTES;

pub fn read(bytes: &[u8], definition: &[u8]) -> Result<Preview, String> {
    if bytes.len() > MAX_BYTES {
        return Err(SIZE_LIMIT_ERROR.into());
    }
    let definition = parse_definition(definition)?;
    let doc = super::parse_xml(bytes)?;
    let root = doc.root_element();
    let stylesheet_href = stylesheet_href_if_needed(&definition, bytes);
    if !matches(&definition, root, stylesheet_href.as_deref())? {
        return Err("XML does not match the selectors in the view definition".into());
    }
    build_preview(&definition, root)
}

/// Infer a starter v2 [`XmlViewDefinition`] JSON string from sample XML bytes.
pub fn infer_view_definition(
    xml_bytes: &[u8],
    id: &str,
    title: Option<&str>,
) -> Result<String, String> {
    if xml_bytes.len() > MAX_BYTES {
        return Err(SIZE_LIMIT_ERROR.into());
    }
    let def = sorane_xml::infer_xml_view(xml_bytes, id, title).map_err(|e| e.to_string())?;
    serde_json::to_string_pretty(&def).map_err(|e| e.to_string())
}

#[derive(Debug)]
pub enum SharedError {
    Invalid(String),
    Conflict(Vec<String>),
}

/// Select a unique shared definition for the document. Invalid definitions
/// and definitions without an attribute or element selector are skipped.
pub fn select_shared(
    bytes: &[u8],
    definitions: impl IntoIterator<Item = (String, Vec<u8>)>,
) -> Result<Option<Preview>, SharedError> {
    let mut definitions = definitions.into_iter().peekable();
    if definitions.peek().is_none() {
        return Ok(None);
    }
    if bytes.len() > MAX_BYTES {
        return Ok(None);
    }
    // A generic definition cannot interpret this input. The file opener can
    // still hand a known format to its own parser (for example CALS/EC).
    let Ok(doc) = super::parse_xml(bytes) else {
        return Ok(None);
    };
    let root = doc.root_element();
    let mut cached_stylesheet: Option<Option<String>> = None;
    let mut matches_iter = definitions.filter_map(|(name, def_bytes)| {
        let definition = parse_definition(&def_bytes).ok()?;
        if !has_shared_selector(&definition) {
            return None;
        }
        let stylesheet_href = if definition.version == 2
            && definition
                .root
                .stylesheet_contains
                .as_deref()
                .is_some_and(|s| !s.is_empty())
        {
            cached_stylesheet
                .get_or_insert_with(|| {
                    std::str::from_utf8(bytes)
                        .ok()
                        .and_then(sorane_xml::xml_util::extract_stylesheet_href)
                })
                .as_deref()
        } else {
            None
        };
        matches(&definition, root, stylesheet_href)
            .ok()?
            .then_some((name, definition))
    });
    let Some((name, definition)) = matches_iter.next() else {
        return Ok(None);
    };
    let mut names = vec![name];
    names.extend(matches_iter.map(|(name, _)| name));
    if names.len() > 1 {
        names.sort_unstable();
        return Err(SharedError::Conflict(names));
    }
    build_preview(&definition, root)
        .map(Some)
        .map_err(SharedError::Invalid)
}

fn parse_definition(bytes: &[u8]) -> Result<XmlViewDefinition, String> {
    if bytes.len() > MAX_DEFINITION_BYTES {
        return Err(SIZE_LIMIT_ERROR.into());
    }
    let definition: XmlViewDefinition = serde_json::from_slice(bytes)
        .map_err(|error| format!("Invalid XML view definition: {error}"))?;
    definition
        .validate()
        .map_err(|error| format!("Unsupported XML view definition: {error}"))?;
    Ok(definition)
}

fn stylesheet_href_if_needed(def: &XmlViewDefinition, bytes: &[u8]) -> Option<String> {
    if def.version != 2
        || !def
            .root
            .stylesheet_contains
            .as_deref()
            .is_some_and(|s| !s.is_empty())
    {
        return None;
    }
    std::str::from_utf8(bytes)
        .ok()
        .and_then(sorane_xml::xml_util::extract_stylesheet_href)
}

fn has_shared_selector(def: &XmlViewDefinition) -> bool {
    if !def.root.attributes.is_empty() || !def.root.elements.is_empty() {
        return true;
    }
    if def.version == 2 {
        return def
            .root
            .stylesheet_contains
            .as_deref()
            .is_some_and(|s| !s.is_empty())
            || !def.root.any_elements.is_empty();
    }
    false
}

fn matches(
    def: &XmlViewDefinition,
    root: Node<'_, '_>,
    stylesheet_href: Option<&str>,
) -> Result<bool, String> {
    if def.version == 1 {
        if !xml::has_element_name(root, xml::name(Some(&def.root.namespace), &def.root.name)) {
            return Ok(false);
        }
    } else {
        if !def.root.namespace.is_empty()
            && root.tag_name().namespace() != Some(def.root.namespace.as_str())
        {
            return Ok(false);
        }
        if let Some(prefix) = def
            .root
            .namespace_prefix
            .as_deref()
            .filter(|p| !p.is_empty())
        {
            let ns = root
                .tag_name()
                .namespace()
                .or_else(|| root.default_namespace());
            if !ns.is_some_and(|uri| uri.starts_with(prefix)) {
                return Ok(false);
            }
        }
        if !def.root.name.is_empty() && root.tag_name().name() != def.root.name {
            return Ok(false);
        }
        if !def.root.names.is_empty() && !def.root.names.iter().any(|n| n == root.tag_name().name())
        {
            return Ok(false);
        }
        if let Some(needle) = def
            .root
            .stylesheet_contains
            .as_deref()
            .filter(|s| !s.is_empty())
            && !stylesheet_href.is_some_and(|href| href.contains(needle))
        {
            return Ok(false);
        }
        if !def.root.any_elements.is_empty()
            && !root.descendants().any(|n| {
                n.is_element()
                    && def
                        .root
                        .any_elements
                        .iter()
                        .any(|el| el == n.tag_name().name())
            })
        {
            return Ok(false);
        }
    }
    for (key, value) in &def.root.attributes {
        let name = selector_name(def, key, None)?;
        if xml::attr_exact(root, name) != Some(value.as_str()) {
            return Ok(false);
        }
    }
    for selector in &def.root.elements {
        let nodes = select(def, root, &selector.path)?;
        let [node] = nodes.as_slice() else {
            return Ok(false);
        };
        if leaf_text(*node).is_none_or(|value| value.trim() != selector.value) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn build_preview(def: &XmlViewDefinition, root: Node<'_, '_>) -> Result<Preview, String> {
    let title = def
        .title_path
        .as_deref()
        .and_then(|p| select(def, root, p).ok())
        .and_then(|nodes| nodes.into_iter().next())
        .and_then(leaf_text)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| def.title.clone());
    let mut fields = Vec::new();
    push(&mut fields, "", &title, String::new())?;
    render(def, root, &def.entries, 0, &mut fields)?;
    let blocks = super::visual::blocks_from_fields(&fields);
    let summary =
        super::visual::summarize_blocks(0, fields.len(), &blocks, Some(title), Vec::new());
    Ok(Preview {
        format: "XML",
        fields,
        credential: None,
        summary,
        blocks,
    })
}

fn select<'a, 'input>(
    def: &XmlViewDefinition,
    root: Node<'a, 'input>,
    path: &[String],
) -> Result<Vec<Node<'a, 'input>>, String> {
    if path.is_empty() || path.len() > super::MAX_DEPTH {
        return Err("Invalid XML view path length".into());
    }
    let default_namespace = if def.version == 1 {
        Some(def.root.namespace.as_str())
    } else if !def.root.namespace.is_empty() {
        Some(def.root.namespace.as_str())
    } else {
        root.tag_name()
            .namespace()
            .or_else(|| root.default_namespace())
    };
    let mut matched = vec![root];
    for segment in path {
        let name = selector_name(def, segment, default_namespace)?;
        let match_any_ns =
            def.version == 2 && !segment.contains(':') && def.root.namespace.is_empty();
        matched = matched
            .into_iter()
            .flat_map(|node| node.children())
            .filter(|child| {
                xml::has_element_name(*child, name)
                    || (match_any_ns && child.is_element() && child.tag_name().name() == segment)
            })
            .collect();
    }
    Ok(matched)
}

fn selector_name<'a>(
    def: &'a XmlViewDefinition,
    selector: &'a str,
    default_namespace: Option<&'a str>,
) -> Result<ExpandedName<'a, 'a>, String> {
    let (namespace, local) = match selector.split_once(':') {
        Some((prefix, local)) => (
            Some(
                def.namespaces
                    .get(prefix)
                    .ok_or("Unknown XML view namespace prefix")?
                    .as_str(),
            ),
            local,
        ),
        None => (default_namespace, selector),
    };
    if local.is_empty() || local.contains([':', '/', '*', '[', ']']) {
        return Err("Invalid XML view name".into());
    }
    Ok(xml::name(namespace, local))
}

fn format_node_value(
    node: Node<'_, '_>,
    unit: &str,
    group_digits: bool,
    format: Option<ValueFormat>,
    code_map: &BTreeMap<String, String>,
) -> Result<String, String> {
    if format == Some(ValueFormat::JpEraDate)
        && let Some(date) = sorane_xml::xml_util::format_jp_date_node(node)
    {
        return Ok(append_unit(date, unit));
    }
    let raw = leaf_text(node).ok_or("An XML view field must refer to a leaf element")?;
    let mapped = if !code_map.is_empty() {
        let trimmed = raw.trim();
        code_map
            .get(trimmed)
            .cloned()
            .unwrap_or_else(|| trimmed.to_owned())
    } else if format.is_some() {
        raw.trim().to_owned()
    } else {
        raw
    };
    let formatted = match format {
        Some(ValueFormat::JpEraDate) => mapped,
        Some(ValueFormat::CompactDate) => {
            sorane_xml::xml_util::format_compact_date(&mapped).unwrap_or(mapped)
        }
        Some(ValueFormat::Jpy) => sorane_xml::xml_util::format_yen_if_integer(&mapped),
        Some(ValueFormat::CommaInt) => sorane_xml::xml_util::group_integer_digits(&mapped),
        None if group_digits => sorane_xml::xml_util::group_integer_digits(&mapped),
        _ => mapped,
    };
    Ok(append_unit(formatted, unit))
}

fn append_unit(mut value: String, unit: &str) -> String {
    if !unit.is_empty() && !value.is_empty() {
        value.push(' ');
        value.push_str(unit);
    }
    value
}

fn render(
    def: &XmlViewDefinition,
    root: Node<'_, '_>,
    entries: &[ViewEntry],
    depth: usize,
    fields: &mut Vec<Field>,
) -> Result<(), String> {
    check_depth(depth)?;
    for entry in entries {
        match entry {
            ViewEntry::Field {
                path,
                label,
                unit,
                group_digits,
                format,
                code_map,
                ..
            } => {
                for node in select(def, root, path)? {
                    let value = format_node_value(node, unit, *group_digits, *format, code_map)?;
                    push(fields, &source_path(node, def)?, label, value)?;
                }
            }
            ViewEntry::Group {
                path,
                label,
                entries,
            } => {
                for (index, node) in select(def, root, path)?.into_iter().enumerate() {
                    let heading = format!("{label} {}", index + 1);
                    push(fields, &source_path(node, def)?, &heading, String::new())?;
                    render(def, node, entries, depth + 1, fields)?;
                }
            }
            ViewEntry::Table {
                path,
                title,
                columns,
            } => {
                if columns.is_empty() {
                    continue;
                }
                for (index, row_node) in select(def, root, path)?.into_iter().enumerate() {
                    let heading = format!("{title} {}", index + 1);
                    push(
                        fields,
                        &source_path(row_node, def)?,
                        &heading,
                        String::new(),
                    )?;
                    for col in columns {
                        if let Some(cell_node) = select(def, row_node, &col.path)?.into_iter().next()
                        {
                            let value = format_node_value(
                                cell_node,
                                &col.unit,
                                col.group_digits,
                                col.format,
                                &col.code_map,
                            )?;
                            push(fields, &source_path(cell_node, def)?, &col.label, value)?;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn leaf_text(node: Node<'_, '_>) -> Option<String> {
    if node.children().any(|child| child.is_element()) {
        return None;
    }
    Some(
        node.children()
            .filter(|child| child.is_text())
            .filter_map(|child| child.text())
            .collect(),
    )
}

fn source_path(node: Node<'_, '_>, definition: &XmlViewDefinition) -> Result<String, String> {
    let mut segments = Vec::new();
    for node in node.ancestors().filter(Node::is_element) {
        check_depth(segments.len())?;
        let tag = node.tag_name();
        let namespace = tag.namespace().unwrap_or_default();
        let name = if namespace == definition.root.namespace {
            tag.name().to_owned()
        } else if let Some((prefix, _)) = definition
            .namespaces
            .iter()
            .find(|(_, uri)| uri.as_str() == namespace)
        {
            format!("{prefix}:{}", tag.name())
        } else {
            xml_name(tag.namespace(), tag.name())
        };
        if node.parent_element().is_some() {
            let index = node
                .prev_siblings()
                .filter(|sibling| sibling.is_element() && sibling.tag_name() == node.tag_name())
                .count();
            segments.push(format!("{name}[{index}]"));
        } else {
            segments.push(name);
        }
    }
    segments.reverse();
    Ok(format!("/{}", segments.join("/")))
}

#[cfg(test)]
mod tests {
    use super::read;
    const XML: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test/fixtures/structured-preview/etax/life-insurance.xml"
    ));
    const DEFINITION: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test/fixtures/structured-preview/etax/life-insurance.view.json"
    ));

    #[test]
    fn shared_jma_definitions_match_the_unique_values_of_both_header_fields() {
        const PHENOLOGY: &[u8] = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../test/fixtures/structured-preview/jma/phenology.view.json"
        ));
        const WEATHER: &[u8] = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../test/fixtures/structured-preview/jma/special-weather.view.json"
        ));
        let select = |header: &str| {
            let xml = format!(
                r#"<Report xmlns="http://xml.kishou.go.jp/jmaxml1/" xmlns:i="http://xml.kishou.go.jp/jmaxml1/informationBasis1/"><i:Head>{header}</i:Head></Report>"#
            );
            super::select_shared(
                xml.as_bytes(),
                [
                    ("weather".into(), WEATHER.to_vec()),
                    ("phenology".into(), PHENOLOGY.to_vec()),
                ],
            )
            .unwrap()
        };
        for (kind, title) in [
            ("生物季節観測報告気象報", "生物季節観測の項目"),
            ("特殊気象報", "特殊気象報の項目"),
        ] {
            let header = format!(
                "<i:InfoKind> {kind} </i:InfoKind><i:InfoKindVersion>1.0_0</i:InfoKindVersion>"
            );
            assert_eq!(select(&header).unwrap().fields[0].name, title);
            assert!(select(&header.replace("1.0_0", "2.0_0")).is_none());
            assert!(select(&header.replace("i:InfoKindVersion", "InfoKindVersion")).is_none());
            assert!(select(&(header + "<i:InfoKindVersion>1.0_0</i:InfoKindVersion>")).is_none());
        }
    }

    #[test]
    fn shared_element_and_attribute_selectors_are_combined() {
        let select =
            |profile: Vec<u8>| super::select_shared(XML, [("life".into(), profile)]).unwrap();
        assert!(select(DEFINITION.to_vec()).is_some());

        let mut profile: serde_json::Value = serde_json::from_slice(DEFINITION).unwrap();
        profile["root"]["elements"] = serde_json::json!([
            {"path": ["WCA00000"], "value": "架空保険株式会社"}
        ]);
        assert!(select(serde_json::to_vec(&profile).unwrap()).is_some());
        profile["root"]["attributes"]["VR"] = serde_json::json!("2.0");
        assert!(select(serde_json::to_vec(&profile).unwrap()).is_none());

        profile["root"]["attributes"]["VR"] = serde_json::json!("1.1");
        profile["root"]["elements"][0]["value"] = serde_json::json!("別の会社");
        assert!(select(serde_json::to_vec(&profile).unwrap()).is_none());
    }

    #[test]
    fn official_schema_fixture_uses_local_order_and_keeps_repeated_details() {
        let preview = read(XML, DEFINITION).unwrap();
        assert_eq!(preview.fields[1].name, "保険会社名");
        assert_eq!(preview.fields[1].value, "架空保険株式会社");
        assert_eq!(preview.fields[2].name, "契約者");
        for (record, amount) in [(1, "48,000 円"), (2, "126,000 円")] {
            assert!(
                preview
                    .fields
                    .iter()
                    .any(|field| field.name == format!("明細 {record}"))
            );
            assert!(preview.fields.iter().any(|field| {
                field.name == "保険料"
                    && field.value == amount
                    && field.path.contains(&format!("/WCE00000[{record}]/"))
            }));
        }
        assert!(preview.fields.iter().any(|field| field.name == "証明年"
            && field.value == "2026"
            && field.path.ends_with("/g:yyyy[1]")));
        let mut definition: serde_json::Value = serde_json::from_slice(DEFINITION).unwrap();
        definition["entries"].as_array_mut().unwrap().swap(0, 1);
        definition["entries"][2]["entries"]
            .as_array_mut()
            .unwrap()
            .swap(0, 3);
        let reordered = read(XML, &serde_json::to_vec(&definition).unwrap()).unwrap();
        assert_eq!(reordered.fields[1].name, "契約者");
        assert_eq!(reordered.fields[4].name, "保険料");
        assert_eq!(reordered.fields[4].value, "48,000 円");
        assert_eq!(reordered.fields.len(), preview.fields.len());
    }

    #[test]
    fn selectors_distinguish_unqualified_attributes_and_prefixed_elements() {
        let source = br#"<data xmlns="urn:data" xmlns:m="urn:meta" xmlns:other="urn:other"
            other:version="9" m:version="2" version="1">
              <value>plain</value><other:value>ignored</other:value><m:value>named</m:value>
            </data>"#;
        let definition = br#"{
            "version": 1, "title": "Namespaced selectors",
            "root": {"name": "data", "namespace": "urn:data",
                     "attributes": {"version": "1", "meta:version": "2"}},
            "namespaces": {"meta": "urn:meta"},
            "entries": [
                {"kind": "field", "label": "Plain", "path": ["value"]},
                {"kind": "field", "label": "Namespaced", "path": ["meta:value"]}
            ]
        }"#;
        let preview = read(source, definition).unwrap();
        assert_eq!(preview.fields[1].value, "plain");
        assert_eq!(preview.fields[2].value, "named");
        let only_namespaced = std::str::from_utf8(source).unwrap().replace(" version=\"1\"", "");
        assert!(read(only_namespaced.as_bytes(), definition).is_err());
    }

    #[test]
    fn xml_view_uses_namespace_uris_and_checks_the_advertised_version() {
        let xml = std::str::from_utf8(XML)
            .unwrap()
            .replace("xmlns:g=", "xmlns:general=")
            .replace("<g:", "<general:")
            .replace("</g:", "</general:");
        assert!(read(xml.as_bytes(), DEFINITION).is_ok());
        assert!(
            read(
                xml.replace("VR=\"1.1\"", "VR=\"2.0\"").as_bytes(),
                DEFINITION
            )
            .is_err()
        );
        let xml = br#"<!DOCTYPE TEG800 [<!ENTITY text "forbidden">]><TEG800>&text;</TEG800>"#;
        assert!(read(xml, DEFINITION).is_err());
    }

    #[test]
    fn v2_view_supports_jpy_code_map_and_table_entries() {
        let xml = br#"<Notice xmlns="urn:example:notice">
            <Status>1</Status>
            <Total>125000</Total>
            <Item><Name>A</Name><Price>50000</Price></Item>
            <Item><Name>B</Name><Price>75000</Price></Item>
        </Notice>"#;
        let def = r#"{
            "version": 2,
            "id": "demo-v2",
            "title": "Demo Notice",
            "root": { "name": "Notice" },
            "entries": [
                {
                    "kind": "field",
                    "path": ["Status"],
                    "label": "状態",
                    "code_map": { "1": "承認済" }
                },
                {
                    "kind": "field",
                    "path": ["Total"],
                    "label": "合計",
                    "format": "jpy"
                },
                {
                    "kind": "table",
                    "path": ["Item"],
                    "title": "明細行",
                    "columns": [
                        { "path": ["Name"], "label": "品目" },
                        { "path": ["Price"], "label": "金額", "format": "jpy" }
                    ]
                }
            ]
        }"#
        .as_bytes();
        let preview = read(xml, def).unwrap();
        assert!(preview.fields.iter().any(|f| f.name == "状態" && f.value == "承認済"));
        assert!(preview.fields.iter().any(|f| f.name == "合計" && f.value == "125,000円"));
        assert!(preview.fields.iter().any(|f| f.name == "明細行 1"));
        assert!(preview.fields.iter().any(|f| f.name == "金額" && f.value == "50,000円"));
        assert!(preview.fields.iter().any(|f| f.name == "明細行 2"));
        assert!(preview.fields.iter().any(|f| f.name == "金額" && f.value == "75,000円"));
    }

    #[test]
    fn infer_view_definition_round_trips_through_read() {
        let inferred = super::infer_view_definition(XML, "life-inferred", Some("生命保険控除")).unwrap();
        let preview = read(XML, inferred.as_bytes()).unwrap();
        assert_eq!(preview.fields[0].name, "生命保険控除");
        assert!(preview.fields.len() > 1);
    }
}
