// SPDX-License-Identifier: AGPL-3.0-only
//! XML Base and offline URI resolution for documents stored together in a ZIP.

use std::{collections::BTreeMap, fmt::Write};

use percent_encoding::percent_decode_str;
use roxmltree::{Document, Node};
use url::Url;

use crate::{Error, zip::Archive};

const CATALOG_NS: &str = "urn:oasis:names:tc:entity:xmlns:xml:catalog";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const PACKAGE_SCHEME: &str = "xml-package";

fn join(base: &Url, reference: &str) -> Result<Url, Error> {
    base.join(reference.trim())
        .map_err(|error| Error::new(format!("Invalid XML URI reference {reference:?}: {error}")))
}

/// Resolve a reference spelled in an element, applying inherited xml:base values.
pub fn resolve(reference: &str, context: Node<'_, '_>, document: &Url) -> Result<Url, Error> {
    let bases: Vec<_> = context
        .ancestors()
        .filter_map(|node| node.attribute((XML_NS, "base")))
        .collect();
    let mut base = document.clone();
    base.set_fragment(None);
    for value in bases.into_iter().rev() {
        base = join(&base, value)?;
    }
    join(&base, reference)
}

/// Find an ID in a parsed resource. Callers may specify a format-defined ID
/// attribute (such as unqualified `id` in XML Schema) in addition to xml:id.
pub fn target_by_id<'a, 'input>(
    document: &'a Document<'input>,
    reference: &Url,
    id_attribute: Option<(Option<&str>, &str)>,
) -> Result<Option<Node<'a, 'input>>, Error> {
    let Some(fragment) = reference.fragment().filter(|fragment| !fragment.is_empty()) else {
        return Ok(None);
    };
    let id = percent_decode_str(fragment)
        .decode_utf8()
        .map_err(|_| Error::new("XML fragment is not UTF-8"))?;
    let mut matches = document.descendants().filter(|node| {
        node.attribute((XML_NS, "id")) == Some(id.as_ref())
            || id_attribute.is_some_and(|(namespace, name)| {
                node.attributes().any(|attribute| {
                    attribute.namespace() == namespace
                        && attribute.name() == name
                        && attribute.value() == id
                })
            })
    });
    let target = matches.next();
    if matches.next().is_some() {
        return Err(Error::new(format!("Ambiguous XML ID {id:?}")));
    }
    Ok(target)
}

fn plain_segment(segment: &str) -> bool {
    !matches!(segment, "" | "." | "..")
        && !segment.contains(['/', '\\'])
        && !segment.chars().any(char::is_control)
}

/// Build the document URI for an archive member. Each ZIP path component is literal.
pub fn package_uri(member: &str) -> Result<Url, Error> {
    let segments = member.split('/');
    if !segments.clone().all(plain_segment) {
        return Err(Error::new(format!("Invalid XML package member {member:?}")));
    }
    let mut uri = Url::parse("xml-package:///").expect("valid XML package root URI");
    uri.path_segments_mut()
        .expect("hierarchical XML package URI")
        .clear()
        .extend(segments);
    Ok(uri)
}

pub fn package_path(uri: &Url) -> Result<String, Error> {
    if uri.scheme() != PACKAGE_SCHEME || uri.host().is_some() || uri.query().is_some() {
        return Err(Error::new(format!(
            "XML resource is outside the package: {uri}"
        )));
    }
    let parts = uri
        .path_segments()
        .ok_or_else(|| Error::new("XML package URI is not hierarchical"))?;
    let mut member = String::new();
    for part in parts {
        let name = percent_decode_str(part)
            .decode_utf8()
            .map_err(|_| Error::new("XML package path is not UTF-8"))?;
        if !plain_segment(&name) {
            return Err(Error::new(format!("Invalid XML package path: {uri}")));
        }
        if !member.is_empty() {
            member.push('/');
        }
        member.push_str(&name);
    }
    Ok(member)
}

/// Canonicalize percent escapes for catalog comparisons. Preserve escapes
/// for reserved characters so that encoded separators keep their identity.
fn catalog_key(uri: &Url) -> String {
    let mut normalized = String::with_capacity(uri.as_str().len());
    let mut rest = uri.as_str();
    while let Some((prefix, encoded)) = rest.split_once('%') {
        normalized.push_str(prefix);
        let Some(byte) = encoded
            .get(..2)
            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        else {
            normalized.push('%');
            rest = encoded;
            continue;
        };
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            normalized.push(char::from(byte));
        } else {
            write!(normalized, "%{byte:02X}").expect("writing to a String");
        }
        rest = &encoded[2..];
    }
    normalized.push_str(rest);
    normalized
}

#[derive(Default)]
struct Catalog {
    exact: BTreeMap<String, Url>,
    rewrites: BTreeMap<String, Url>,
}

impl Catalog {
    fn parse(bytes: &[u8], location: &Url) -> Result<Self, Error> {
        let document = super::parse_xml(bytes).map_err(Error::new)?;
        let root = document.root_element();
        if !root.has_tag_name((CATALOG_NS, "catalog")) {
            return Err(Error::new("Invalid XML catalog root"));
        }
        let mut catalog = Self::default();
        for entry in root.descendants().skip(1).filter(Node::is_element) {
            if entry.tag_name().namespace() != Some(CATALOG_NS)
                || !entry
                    .ancestors()
                    .skip(1)
                    .take_while(Node::is_element)
                    .all(|parent| parent == root || parent.has_tag_name((CATALOG_NS, "group")))
            {
                continue;
            }
            let (rules, source_attr, target_attr) = match entry.tag_name().name() {
                "group" => continue,
                "uri" => (&mut catalog.exact, "name", "uri"),
                "rewriteURI" => (&mut catalog.rewrites, "uriStartString", "rewritePrefix"),
                rule => {
                    return Err(Error::new(format!(
                        "Unsupported XML catalog entry {rule:?}"
                    )));
                }
            };
            if entry.children().any(|node| node.is_element()) {
                return Err(Error::new("XML catalog URI entries must be empty"));
            }
            let attribute = |name| {
                entry
                    .attributes()
                    .find(|attr| attr.namespace().is_none() && attr.name() == name)
                    .map(|attr| attr.value())
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| Error::new(format!("Invalid XML catalog attribute {name}")))
            };
            let source = Url::parse(attribute(source_attr)?.trim())
                .map_err(|error| Error::new(format!("Invalid XML catalog source URI: {error}")))?;
            if source.fragment().is_some()
                || (source_attr == "uriStartString" && source.query().is_some())
            {
                return Err(Error::new(
                    "Invalid XML catalog source URI with a query or fragment",
                ));
            }
            let target = resolve(attribute(target_attr)?, entry, location)?;
            if target.scheme() != PACKAGE_SCHEME
                || target.host().is_some()
                || target.query().is_some()
            {
                return Err(Error::new(format!(
                    "XML catalog target is outside the package: {target}"
                )));
            }
            if source_attr == "uriStartString" && target.fragment().is_some() {
                return Err(Error::new("XML catalog rewrite prefix contains a fragment"));
            }
            if rules.insert(catalog_key(&source), target).is_some() {
                return Err(Error::new("Duplicate XML catalog source URI"));
            }
        }
        Ok(catalog)
    }

    fn locate(&self, reference: &Url) -> Result<Url, Error> {
        let mut document = reference.clone();
        document.set_fragment(None);
        let key = catalog_key(&document);
        let mut target = if let Some(target) = self.exact.get(&key) {
            target.clone()
        } else if let Some((prefix, replacement)) = self
            .rewrites
            .iter()
            .filter(|(prefix, _)| key.starts_with(prefix.as_str()))
            .max_by_key(|(prefix, _)| prefix.len())
        {
            Url::parse(&format!("{replacement}{}", &key[prefix.len()..]))
                .map_err(|error| Error::new(format!("Invalid rewritten XML URI: {error}")))?
        } else {
            return Ok(reference.clone());
        };
        if let Some(fragment) = reference.fragment() {
            target.set_fragment(Some(fragment));
        }
        Ok(target)
    }
}

/// A ZIP-backed XML resource loader. Catalog URI mappings are applied once.
/// Resource lookup uses archive member names and does not access the network or filesystem.
pub struct XmlPackage<'a> {
    archive: Archive<'a>,
    catalog: Catalog,
}

impl<'a> XmlPackage<'a> {
    /// Open an archive with an optional caller-selected OASIS catalog member.
    /// Catalog support covers `uri`, `rewriteURI`, and `group`.
    pub fn new(bytes: &'a [u8], catalog_member: Option<&str>) -> Result<Self, Error> {
        Self::from_archive(Archive::new(bytes)?, catalog_member)
    }

    /// Discover the standard catalog at the archive root or in its top-level package directory.
    pub fn with_embedded_catalog(bytes: &'a [u8]) -> Result<Self, Error> {
        let archive = Archive::new(bytes)?;
        let members = archive.names();
        let mut catalogs = members.iter().filter(|name| {
            name.as_str() == "META-INF/catalog.xml"
                || name
                    .split_once('/')
                    .is_some_and(|(_, child)| child == "META-INF/catalog.xml")
        });
        let catalog = catalogs.next().map(String::as_str);
        if catalogs.next().is_some() {
            return Err(Error::new(
                "Multiple XML catalogs found. Select a catalog explicitly.",
            ));
        }
        Self::from_archive(archive, catalog)
    }

    fn from_archive(archive: Archive<'a>, catalog_member: Option<&str>) -> Result<Self, Error> {
        let catalog = match catalog_member {
            Some(member) => {
                let location = package_uri(member)?;
                let data = archive
                    .read_bounded(member, 1024 * 1024)?
                    .ok_or_else(|| Error::new(format!("XML catalog member not found: {member}")))?;
                Catalog::parse(&data, &location)?
            }
            None => Catalog::default(),
        };
        Ok(Self { archive, catalog })
    }

    /// Return a package location for a direct member or a catalog mapping.
    /// External URIs that have no local mapping remain available to other sources.
    pub fn locate(&self, reference: &Url) -> Result<Option<Url>, Error> {
        let location = self.catalog.locate(reference)?;
        Ok((location.scheme() == PACKAGE_SCHEME).then_some(location))
    }

    /// Read the resource and return its package URI, retaining any fragment.
    /// Continue resolving relative references from the original URI when
    /// reading a mirror of a published document.
    pub fn read(&self, reference: &Url, limit: usize) -> Result<Option<(Url, Vec<u8>)>, Error> {
        let location = self.catalog.locate(reference)?;
        let member = package_path(&location)?;
        Ok(self
            .archive
            .read_bounded(&member, limit)?
            .map(|data| (location, data)))
    }
}

pub mod discovery;
