// SPDX-License-Identifier: AGPL-3.0-only
//! Discover explicit schema, ontology and context dependencies without fetching unrelated links.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use roxmltree::{Document, Node, ParsingOptions};
use serde::Serialize;
use serde_json::Value;
use url::Url;

use super::{XML_NS, resolve};
use crate::Error;

const XSD: &str = "http://www.w3.org/2001/XMLSchema";
const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
const LINK: &str = "http://www.xbrl.org/2003/linkbase";
const XLINK: &str = "http://www.w3.org/1999/xlink";
const OWL: &str = "http://www.w3.org/2002/07/owl#";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const SKOS: &str = "http://www.w3.org/2004/02/skos/core#";
const DCAT: &str = "http://www.w3.org/ns/dcat#";

const MAX_DOCUMENTS: usize = 128;
pub const MAX_DOCUMENT_BYTES: usize = 8 * 1024 * 1024;
const MAX_BYTES: usize = 48 * 1024 * 1024;
const MAX_LINKS: usize = 8_000;
const MAX_DEFINITIONS: usize = 20_000;
const MAX_LABEL_BYTES: usize = 512;

#[derive(Debug, Default, Serialize)]
pub struct Discovery {
    pub documents: BTreeMap<String, DefinitionDocument>,
    pub issues: BTreeMap<String, String>,
    pub limit_reached: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct DefinitionDocument {
    pub root: String,
    pub effective_base: Option<String>,
    pub target_namespace: Option<String>,
    pub definitions: Vec<Definition>,
    pub references: Vec<Reference>,
    pub warnings: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Serialize)]
pub struct Definition {
    pub name: String,
    pub kind: String,
    pub declared_type: Option<String>,
    pub labels: Vec<Label>,
}

#[derive(Debug, Serialize)]
pub struct Label {
    pub language: Option<String>,
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct Reference {
    pub uri: String,
    pub relation: String,
    pub dependency: bool,
}

/// A resource and an optional base supplied by the retrieval transport.
pub struct Resource {
    pub bytes: Vec<u8>,
    pub effective_base: Option<Url>,
}

impl From<Vec<u8>> for Resource {
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            effective_base: None,
        }
    }
}

fn resource_uri(mut uri: Url) -> Url {
    uri.set_fragment(None);
    uri
}

/// Walk dependencies breadth-first. The source gets fragment-free logical URIs
/// and the remaining byte budget. It may consult packages, caches or publishers.
pub fn discover(
    entry: Url,
    mut load: impl FnMut(&Url, usize) -> Result<Option<Vec<u8>>, Error>,
) -> Discovery {
    discover_with_sources(entry, |uri, limit| {
        load(uri, limit).map(|bytes| bytes.map(Resource::from))
    })
}

/// Like `discover`, with an optional effective retrieval URI for relative links.
pub fn discover_with_sources(
    entry: Url,
    mut load: impl FnMut(&Url, usize) -> Result<Option<Resource>, Error>,
) -> Discovery {
    let mut graph = Discovery::default();
    let entry = resource_uri(entry);
    let mut pending = VecDeque::from([entry.clone()]);
    let mut seen = BTreeSet::from([entry]);
    let mut remaining = MAX_BYTES;
    let mut remaining_links = MAX_LINKS;
    let mut remaining_definitions = MAX_DEFINITIONS;
    while let Some(uri) = pending.pop_front() {
        let limit = remaining.min(MAX_DOCUMENT_BYTES);
        if limit == 0 {
            graph.limit_reached = true;
            break;
        }
        let data = match load(&uri, limit) {
            Ok(Some(data)) if data.bytes.len() <= limit => data,
            Ok(Some(_)) => {
                graph
                    .issues
                    .insert(uri.into(), "Document exceeds byte limit".into());
                continue;
            }
            Ok(None) => {
                graph
                    .issues
                    .insert(uri.into(), "Document unavailable".into());
                continue;
            }
            Err(error) => {
                graph.issues.insert(uri.into(), error.to_string());
                continue;
            }
        };
        remaining -= data.bytes.len();
        let base = data.effective_base.as_ref().unwrap_or(&uri);
        match inspect(
            base,
            &data.bytes,
            &mut remaining_links,
            &mut remaining_definitions,
        ) {
            Ok(mut document) => {
                document.effective_base = data.effective_base.map(Into::into);
                graph.limit_reached |= document.truncated;
                for reference in document.references.iter().filter(|link| link.dependency) {
                    let target = resource_uri(Url::parse(&reference.uri).expect("resolved URI"));
                    if seen.contains(&target) {
                        continue;
                    }
                    if seen.len() >= MAX_DOCUMENTS {
                        graph.limit_reached = true;
                        continue;
                    }
                    seen.insert(target.clone());
                    pending.push_back(target);
                }
                graph.documents.insert(uri.into(), document);
            }
            Err(error) => {
                graph.issues.insert(uri.into(), error.to_string());
            }
        }
    }
    graph
}

fn inspect(
    uri: &Url,
    data: &[u8],
    remaining_links: &mut usize,
    remaining_definitions: &mut usize,
) -> Result<DefinitionDocument, Error> {
    let text =
        std::str::from_utf8(data).map_err(|_| Error::new("Definition document requires UTF-8"))?;
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if text.starts_with(['{', '[']) {
        return inspect_json(uri, text, remaining_links);
    }
    let doc = Document::parse_with_options(
        text,
        ParsingOptions {
            nodes_limit: 200_000,
            ..Default::default()
        },
    )
    .map_err(|error| Error::xml("XML definition", error))?;
    let root = doc.root_element();
    let mut summary = DefinitionDocument {
        root: format!("{:?}", root.tag_name()),
        target_namespace: unqualified(root, "targetNamespace")
            .map(str::to_owned)
            .filter(|_| root.has_tag_name((XSD, "schema"))),
        ..Default::default()
    };
    for node in root.descendants().filter(Node::is_element) {
        if let Some(locations) = node.attribute((XSI, "schemaLocation")) {
            let mut pairs = locations.split_whitespace();
            while pairs.next().is_some() {
                let Some(location) = pairs.next() else {
                    warn(
                        &mut summary,
                        "Odd number of xsi:schemaLocation tokens".into(),
                    );
                    break;
                };
                record(
                    &mut summary,
                    remaining_links,
                    resolve(location, node, uri),
                    "xsi:schemaLocation",
                    true,
                );
            }
        }
        if let Some(location) = node.attribute((XSI, "noNamespaceSchemaLocation")) {
            record(
                &mut summary,
                remaining_links,
                resolve(location, node, uri),
                "xsi:noNamespaceSchemaLocation",
                true,
            );
        }
        let name = node.tag_name();
        let relation = match (name.namespace(), name.name()) {
            (Some(XSD), "include" | "import" | "redefine" | "override")
                if node.parent_element() == Some(root) && root.has_tag_name((XSD, "schema")) =>
            {
                // Namespace-only imports can be mapped via the URI catalog.
                unqualified(node, "schemaLocation")
                    .or_else(|| {
                        (name.name() == "import")
                            .then(|| unqualified(node, "namespace"))
                            .flatten()
                    })
                    .map(|href| (href, "xs", true))
            }
            (Some(LINK), "schemaRef" | "linkbaseRef" | "roleRef" | "arcroleRef" | "loc") => node
                .attribute((XLINK, "href"))
                .map(|href| (href, "link", true)),
            (Some(OWL), "imports") => node
                .attribute((RDF, "resource"))
                .map(|href| (href, "owl", true)),
            (Some(SKOS), "exactMatch" | "closeMatch" | "broadMatch" | "narrowMatch") => node
                .attribute((RDF, "resource"))
                .map(|href| (href, "skos", false)),
            (Some(DCAT), "accessURL" | "downloadURL" | "endpointURL") => node
                .attribute((RDF, "resource"))
                .map(|href| (href, "dcat", false)),
            _ => None,
        };
        if let Some((href, prefix, dependency)) = relation {
            record(
                &mut summary,
                remaining_links,
                resolve(href, node, uri),
                &format!("{prefix}:{}", name.name()),
                dependency,
            );
        }
        if let Some(definition) = describe(node, root) {
            if *remaining_definitions == 0 {
                summary.truncated = true;
            } else {
                *remaining_definitions -= 1;
                summary.definitions.push(definition);
            }
        }
    }
    Ok(summary)
}

fn describe(node: Node<'_, '_>, root: Node<'_, '_>) -> Option<Definition> {
    let tag = node.tag_name();
    let (name, declared_type, labels) = match tag.namespace() {
        Some(XSD)
            if node.parent_element() == Some(root)
                && root.has_tag_name((XSD, "schema"))
                && matches!(
                    tag.name(),
                    "element" | "attribute" | "complexType" | "simpleType"
                ) =>
        {
            let name = unqualified(node, "name")?;
            let labels = node
                .children()
                .filter(|n| n.has_tag_name((XSD, "annotation")))
                .flat_map(|n| n.children())
                .filter(|n| n.has_tag_name((XSD, "documentation")))
                .filter_map(label)
                .take(16)
                .collect();
            (name, unqualified(node, "type").map(str::to_owned), labels)
        }
        Some(SKOS) if tag.name() == "Concept" => {
            let name = node.attribute((RDF, "about"))?;
            let labels = node
                .children()
                .filter(|n| n.has_tag_name((SKOS, "prefLabel")))
                .filter_map(label)
                .take(16)
                .collect();
            (name, None, labels)
        }
        _ => return None,
    };
    Some(Definition {
        name: name.into(),
        kind: tag.name().into(),
        declared_type,
        labels,
    })
}

fn label(node: Node<'_, '_>) -> Option<Label> {
    let text = node.text()?.trim();
    let mut end = text.len().min(MAX_LABEL_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Some(Label {
        language: node
            .ancestors()
            .find_map(|n| n.attribute((XML_NS, "lang")))
            .map(str::to_owned),
        text: text[..end].into(),
    })
}

fn inspect_json(
    uri: &Url,
    data: &str,
    remaining_links: &mut usize,
) -> Result<DefinitionDocument, Error> {
    let source: Value =
        serde_json::from_str(data).map_err(|error| Error::new(error.to_string()))?;
    let mut summary = DefinitionDocument {
        root: "JSON".into(),
        ..Default::default()
    };
    let mut pending = vec![(&source, false)];
    while let Some((value, context)) = pending.pop() {
        match value {
            Value::String(href) if context => {
                let target = super::join(uri, href);
                record(
                    &mut summary,
                    remaining_links,
                    target,
                    "JSON-LD context",
                    true,
                );
            }
            Value::Array(items) => pending.extend(items.iter().rev().map(|item| (item, context))),
            Value::Object(items) if !items.contains_key("@value") => {
                if let Some(href) = items
                    .get("@import")
                    .and_then(Value::as_str)
                    .filter(|_| context)
                {
                    record(
                        &mut summary,
                        remaining_links,
                        super::join(uri, href),
                        "JSON-LD @import",
                        true,
                    );
                }
                pending.extend(
                    items
                        .iter()
                        .rev()
                        .filter(|(key, value)| {
                            key.as_str() == "@context" || value.is_object() || value.is_array()
                        })
                        .map(|(key, value)| (value, key == "@context")),
                );
            }
            _ => {}
        }
    }
    Ok(summary)
}

fn record(
    summary: &mut DefinitionDocument,
    remaining: &mut usize,
    uri: Result<Url, Error>,
    relation: &str,
    dependency: bool,
) {
    if *remaining == 0 {
        summary.truncated = true;
        return;
    }
    *remaining -= 1;
    match uri {
        Ok(uri) => summary.references.push(Reference {
            uri: uri.into(),
            relation: relation.into(),
            dependency,
        }),
        Err(error) => warn(summary, format!("{relation}: {error}")),
    }
}

fn warn(summary: &mut DefinitionDocument, message: String) {
    if summary.warnings.len() < 32 {
        summary.warnings.push(message);
    } else {
        summary.truncated = true;
    }
}

fn unqualified<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|attribute| attribute.namespace().is_none() && attribute.name() == name)
        .map(|attribute| attribute.value())
}
