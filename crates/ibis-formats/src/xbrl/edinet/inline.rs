// SPDX-License-Identifier: AGPL-3.0-only
//! Inline facts spread across the pages named in the EDINET manifest.

use std::collections::{BTreeMap, BTreeSet};

use ibis_ooxml::zip::{Archive, Entry};
use roxmltree::Node;

use super::{
    INSTANCE_NS, LINK_NS, MANIFEST_NS, MAX_INSTANCE_BYTES, Rows, XLINK_NS, XSI_NS, attr, budget,
    check_rows, context_row, parse, read_entry, row, taxonomy, unit_row,
};
use crate::Error;

const XHTML: &str = "http://www.w3.org/1999/xhtml";
const IX_10: &str = "http://www.xbrl.org/2008/inlineXBRL";
const IX_11: &str = "http://www.xbrl.org/2013/inlineXBRL";
const MAX_CHAIN: usize = 128;
const MAX_FACT_BYTES: usize = 128 * 1024;

pub(super) struct InlineRows {
    pub(super) facts: Rows,
    pub(super) contexts: Rows,
    pub(super) units: Rows,
    pub(super) schema_refs: String,
}

pub(super) fn read(
    archive: &Archive,
    members: &BTreeMap<&str, &Entry>,
    listed: Node<'_, '_>,
    instance: &str,
    total: &mut usize,
    mut taxonomy: Option<&mut taxonomy::Labels>,
) -> Result<InlineRows, Error> {
    let pages = read_pages(archive, members, listed, total)?;
    if pages.is_empty() {
        return Err(Error::new(format!(
            "EDINET normalized instance is missing: {instance}"
        )));
    }
    let documents = pages
        .iter()
        .map(|(name, bytes)| parse(bytes).map(|document| (*name, document)))
        .collect::<Result<Vec<_>, _>>()?;
    let mut continuations = BTreeMap::new();
    for (_, doc) in &documents {
        if !doc.root_element().has_tag_name((XHTML, "html")) {
            return Err(Error::new("Invalid EDINET Inline XBRL document root"));
        }
        for node in doc
            .descendants()
            .filter(|node| is_ix(*node, "continuation"))
        {
            if let Some(id) = node.attribute("id")
                && continuations.insert(id, node).is_some()
            {
                return Err(Error::new("Duplicate Inline XBRL continuation ID"));
            }
        }
    }
    let mut result = InlineRows {
        facts: Vec::new(),
        contexts: Vec::new(),
        units: Vec::new(),
        schema_refs: String::new(),
    };
    let mut schema_refs = BTreeSet::new();
    let mut context_ids = BTreeSet::new();
    let mut unit_ids = BTreeSet::new();
    for (name, document) in &documents {
        for node in document.descendants().filter(Node::is_element) {
            if node.has_tag_name((LINK_NS, "schemaRef"))
                && node.ancestors().any(|node| is_ix(node, "references"))
                && let Some(href) = node.attribute((XLINK_NS, "href"))
            {
                schema_refs.insert(href);
            }
            if node.has_tag_name((INSTANCE_NS, "context"))
                && node.ancestors().any(|node| is_ix(node, "resources"))
                && context_ids.insert(attr(node, "id"))
            {
                result.contexts.push(context_row(instance, node));
            } else if node.has_tag_name((INSTANCE_NS, "unit"))
                && node.ancestors().any(|node| is_ix(node, "resources"))
                && unit_ids.insert(attr(node, "id"))
            {
                result.units.push(unit_row(instance, node));
            } else if is_ix(node, "nonFraction")
                || is_ix(node, "nonNumeric")
                || is_ix(node, "fraction")
            {
                let qname = attr(node, "name");
                let (namespace, concept) = qname_parts(node, qname)
                    .ok_or_else(|| Error::new(format!("Invalid Inline XBRL concept: {qname}")))?;
                let label = match taxonomy.as_deref_mut() {
                    Some(taxonomy) => taxonomy.label(namespace, concept)?,
                    None => "",
                };
                let content = fact_text(node, &continuations)?;
                let nil = node.attribute((XSI_NS, "nil")).unwrap_or_default();
                let (value, representation) = if matches!(nil, "true" | "1") {
                    (String::new(), "Inline XBRL nil")
                } else if is_ix(node, "nonFraction") {
                    normalize_numeric(node, &content)
                        .map(|numeric| (numeric, "Inline XBRL decimal"))
                        .unwrap_or((content, "Inline XBRL displayed value"))
                } else {
                    (content, "Inline XBRL displayed value")
                };
                result.facts.push(row([
                    instance,
                    namespace,
                    concept,
                    label,
                    attr(node, "contextRef"),
                    attr(node, "unitRef"),
                    attr(node, "decimals"),
                    attr(node, "precision"),
                    nil,
                    &value,
                    representation,
                    name,
                ]));
            }
            check_rows(&result.facts, &result.contexts, &result.units)?;
        }
    }
    result.schema_refs = schema_refs.into_iter().collect::<Vec<_>>().join("\n");
    Ok(result)
}

pub(super) fn read_pages<'a>(
    archive: &Archive,
    members: &BTreeMap<&str, &Entry>,
    listed: Node<'a, '_>,
    total: &mut usize,
) -> Result<Vec<(&'a str, Vec<u8>)>, Error> {
    let mut names = BTreeSet::new();
    let mut pages = Vec::new();
    for node in listed
        .children()
        .filter(|node| node.has_tag_name((MANIFEST_NS, "ixbrl")))
    {
        let name = node.text().unwrap_or_default().trim();
        if !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
            || !(name.ends_with(".htm") || name.ends_with(".html") || name.ends_with(".xhtml"))
            || !names.insert(name)
        {
            return Err(Error::new(
                "Invalid or duplicate EDINET Inline XBRL filename",
            ));
        }
        let path = format!("XBRL/PublicDoc/{name}");
        let entry = members
            .get(path.as_str())
            .ok_or_else(|| Error::new(format!("Missing EDINET Inline XBRL member: {name}")))?;
        budget(total, entry.size)?;
        pages.push((name, read_entry(archive, entry, MAX_INSTANCE_BYTES)?));
    }
    Ok(pages)
}

fn is_ix(node: Node<'_, '_>, name: &str) -> bool {
    node.has_tag_name((IX_10, name)) || node.has_tag_name((IX_11, name))
}

fn qname_parts<'a>(node: Node<'a, '_>, qname: &'a str) -> Option<(&'a str, &'a str)> {
    let (prefix, name) = qname
        .split_once(':')
        .map_or((None, qname), |(prefix, name)| (Some(prefix), name));
    let namespace = node.lookup_namespace_uri(prefix)?;
    (!name.is_empty()).then_some((namespace, name))
}

fn fact_text<'a, 'b>(
    start: Node<'a, 'b>,
    continuations: &BTreeMap<&str, Node<'a, 'b>>,
) -> Result<String, Error> {
    let mut text = String::new();
    let mut node = start;
    let mut visited = BTreeSet::new();
    loop {
        for part in node.descendants().filter(Node::is_text) {
            if !part
                .ancestors()
                .take_while(|&parent| parent != node)
                .any(|parent| is_ix(parent, "exclude"))
            {
                text.push_str(part.text().unwrap_or_default());
                if text.len() > MAX_FACT_BYTES {
                    return Ok(
                        "[Inline value exceeds the extraction limit; see the original]".to_owned(),
                    );
                }
            }
        }
        let Some(next) = node.attribute("continuedAt") else {
            break;
        };
        if visited.len() == MAX_CHAIN || !visited.insert(next) {
            return Err(Error::new(
                "Cyclic or excessive Inline XBRL continuation chain",
            ));
        }
        node = *continuations
            .get(next)
            .ok_or_else(|| Error::new(format!("Missing Inline XBRL continuation: {next}")))?;
    }
    Ok(text)
}

fn normalize_numeric(node: Node<'_, '_>, text: &str) -> Option<String> {
    let format = node.attribute("format");
    let (zero, grouped) = if let Some(value) = format {
        let (ns, name) = qname_parts(node, value)?;
        if !matches!(
            ns,
            "http://www.xbrl.org/inlineXBRL/transformation/2011-07-31"
                | "http://www.xbrl.org/inlineXBRL/transformation/2015-02-26"
                | "http://www.xbrl.org/inlineXBRL/transformation/2020-02-12"
                | "http://www.xbrl.org/inlineXBRL/transformation/2022-02-16"
        ) {
            return None;
        }
        match name {
            "numdotdecimal" | "num-dot-decimal" => (false, true),
            "zerodash" | "fixed-zero" => (true, false),
            _ => return None,
        }
    } else {
        (false, false)
    };
    let text = if zero { "0" } else { text.trim() };
    let scale = node.attribute("scale").unwrap_or("0").parse::<i32>().ok()?;
    if !(-128..=128).contains(&scale) || text.len() > 1024 {
        return None;
    }
    let mut digits = String::new();
    let mut dot = None;
    for ch in text.chars() {
        match ch {
            '0'..='9' => digits.push(ch),
            '.' if dot.is_none() => dot = Some(digits.len()),
            ',' | ' ' | '\u{a0}' if grouped && dot.is_none() => {}
            _ => return None,
        }
    }
    if digits.is_empty() {
        return None;
    }
    let integral = (dot.unwrap_or(digits.len()) as i32 + scale).max(0) as usize;
    let leading = (-(dot.unwrap_or(digits.len()) as i32 + scale)).max(0) as usize;
    let (whole, fraction) = if integral >= digits.len() {
        (
            format!("{digits}{}", "0".repeat(integral - digits.len())),
            String::new(),
        )
    } else {
        (
            digits[..integral].to_string(),
            format!("{}{}", "0".repeat(leading), &digits[integral..]),
        )
    };
    let whole = whole.trim_start_matches('0');
    let fraction = fraction.trim_end_matches('0');
    let mut result = String::new();
    if node.attribute("sign") == Some("-") && (!whole.is_empty() || !fraction.is_empty()) {
        result.push('-');
    }
    result.push_str(if whole.is_empty() { "0" } else { whole });
    if !fraction.is_empty() {
        result.push('.');
        result.push_str(fraction);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_decimals_and_continuations_are_preserved() {
        let first = parse(br#"<html xmlns="http://www.w3.org/1999/xhtml"
          xmlns:ix="http://www.xbrl.org/2013/inlineXBRL"
          xmlns:ixt="http://www.xbrl.org/inlineXBRL/transformation/2020-02-12">
          <ix:nonFraction format="ixt:num-dot-decimal" sign="-" scale="3">9,007,199,254,740.993</ix:nonFraction>
          <ix:nonNumeric continuedAt="second">First <ix:exclude>skip</ix:exclude></ix:nonNumeric>
        </html>"#).unwrap();
        let second = parse(br#"<html xmlns="http://www.w3.org/1999/xhtml"
          xmlns:ix="http://www.xbrl.org/2013/inlineXBRL"><ix:continuation id="second">second</ix:continuation></html>"#)
            .unwrap();
        let amount = first.root_element().first_element_child().unwrap();
        assert_eq!(
            normalize_numeric(amount, amount.text().unwrap()).as_deref(),
            Some("-9007199254740993")
        );
        let note = amount.next_sibling_element().unwrap();
        let continuations = BTreeMap::from([(
            "second",
            second.root_element().first_element_child().unwrap(),
        )]);
        assert_eq!(fact_text(note, &continuations).unwrap(), "First second");
        assert!(fact_text(note, &BTreeMap::new()).is_err());
    }
}
