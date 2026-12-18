// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Shared XML parsing and element and attribute lookup.
//!
//! OOXML element names are unique enough per context that the namespace
//! prefix never needs checking, and matching by local name keeps the reader
//! independent of the prefixes a producer chose. For schemas that reuse local
//! names, the expanded-name helpers match both the namespace and local name.

use roxmltree::{Document, ExpandedName, Node, ParsingOptions};

use crate::Error;

pub(crate) fn elements<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(Node::is_element)
}

pub(crate) fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    elements(node).find(|n| n.tag_name().name() == name)
}

pub(crate) fn children<'a, 'i>(node: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    elements(node).filter(move |n| n.tag_name().name() == name)
}

/// Follow a path of child element names.
pub(crate) fn path<'a, 'i>(node: Node<'a, 'i>, names: &[&str]) -> Option<Node<'a, 'i>> {
    names.iter().try_fold(node, |n, name| child(n, name))
}

/// An attribute by local name, whatever its namespace (`r:embed` is "embed").
pub(crate) fn attr<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes().find(|a| a.name() == name).map(|a| a.value())
}

pub(crate) fn attr_i64(node: Node, name: &str) -> Option<i64> {
    attr(node, name)?.trim().parse().ok()
}

/// A number of DrawingML as the Transitional form writes it: a percentage (`ST_Percentage`, `ST_PositiveFixedPercentage` ...) is in thousandths of a percent there
/// (`90000`) and has a sign in the Strict form (`90%`, `-12.5%`; ISO/IEC 29500-1 22.9.2.9), which is 90000 here too. Not for a chart's own percentages (`c:gapWidth`),
/// whose Transitional form is in whole percents.
pub(crate) fn drawing_number(value: &str) -> Option<f64> {
    let value = value.trim();
    match value.strip_suffix('%') {
        Some(percent) => percent.trim().parse::<f64>().ok().map(|p| p * 1000.0),
        None => value.parse().ok(),
    }
    .filter(|n: &f64| n.is_finite())
}

/// `drawing_number` of a whole number.
pub(crate) fn drawing_whole(value: &str) -> Option<i64> {
    match value.trim().parse() {
        Ok(n) => Some(n),
        Err(_) if value.contains('%') => drawing_number(value).map(|n| n.round() as i64),
        Err(_) => None,
    }
}

/// `attr_i64` of a DrawingML attribute (`drawing_whole`).
pub(crate) fn drawing_i64(node: Node, name: &str) -> Option<i64> {
    drawing_whole(attr(node, name)?)
}

pub(crate) fn attr_bool(node: Node, name: &str) -> Option<bool> {
    match attr(node, name)? {
        "1" | "true" | "on" => Some(true),
        "0" | "false" | "off" => Some(false),
        _ => None,
    }
}

/// The position of `node` from the root element: its index among its
/// parent's element children, at each level. `ibis_ooxml`'s tree finds the
/// same element by it (`XmlDocument::by_path`), which is how the writer
/// finds what a reader read.
pub(crate) fn element_path(node: Node) -> Vec<u32> {
    let mut path = Vec::new();
    let mut at = node;
    while let Some(parent) = at.parent() {
        if !parent.is_element() {
            break;
        }
        path.push(elements(parent).position(|c| c == at).unwrap_or(0) as u32);
        at = parent;
    }
    path.reverse();
    path
}

pub(crate) enum ParseError {
    Encoding,
    Xml(roxmltree::Error),
}

/// Parse an XML document from UTF-8 bytes, with the caller's node budget.
pub(crate) fn parse(bytes: &[u8], nodes_limit: u32) -> Result<Document<'_>, ParseError> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| ParseError::Encoding)?;
    Document::parse_with_options(
        text,
        ParsingOptions {
            nodes_limit,
            ..Default::default()
        },
    )
    .map_err(ParseError::Xml)
}

pub(crate) fn parse_format<'a>(
    bytes: &'a [u8],
    invalid_encoding: &str,
    invalid_xml: impl FnOnce(roxmltree::Error) -> Error,
) -> Result<Document<'a>, Error> {
    parse(bytes, u32::MAX).map_err(|error| match error {
        ParseError::Encoding => Error::new(invalid_encoding),
        ParseError::Xml(error) => invalid_xml(error),
    })
}

pub(crate) fn name<'a, 'b>(namespace: Option<&'a str>, local: &'b str) -> ExpandedName<'a, 'b> {
    match namespace.filter(|uri| !uri.is_empty()) {
        Some(uri) => (uri, local).into(),
        None => local.into(),
    }
}

/// Compare the expanded name exactly, including an absent namespace.
pub(crate) fn has_element_name(node: Node<'_, '_>, name: ExpandedName<'_, '_>) -> bool {
    node.is_element() && node.tag_name() == name
}

pub(crate) fn attr_exact<'a>(
    node: Node<'a, '_>,
    name: ExpandedName<'_, '_>,
) -> Option<&'a str> {
    // roxmltree's attribute lookup treats an absent namespace as a wildcard.
    node.attributes()
        .find(|attr| attr.name() == name.name() && attr.namespace() == name.namespace())
        .map(|attr| attr.value())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_parsing_handles_bom_and_enforces_the_callers_policy() {
        let bytes = b"\xef\xbb\xbf<root><child/></root>";
        assert_eq!(parse(bytes, 10).ok().unwrap().root_element().tag_name().name(), "root");
        assert!(matches!(parse(bytes, 1), Err(ParseError::Xml(roxmltree::Error::NodesLimitReached))));
        assert!(matches!(parse(b"<root>\xff</root>", 10), Err(ParseError::Encoding)));
        let dtd = br#"<!DOCTYPE root [<!ENTITY value "text">]><root>&value;</root>"#;
        assert!(matches!(parse(dtd, 10), Err(ParseError::Xml(roxmltree::Error::DtdDetected))));
    }
}
