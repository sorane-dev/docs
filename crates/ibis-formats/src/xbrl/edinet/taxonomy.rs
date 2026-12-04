// SPDX-License-Identifier: AGPL-3.0-only
//! Standard Japanese labels from an original EDINET taxonomy distribution.

use std::collections::BTreeMap;
use std::sync::Arc;

use ibis_ooxml::zip::{Archive, Entry};

use super::{LINK_NS, XLINK_NS, attr, parse, read_entry};
use crate::Error;

const SCHEMA_NS: &str = "http://www.w3.org/2001/XMLSchema";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const STANDARD_LABEL: &str = "http://www.xbrl.org/2003/role/label";
const CONCEPT_LABEL: &str = "http://www.xbrl.org/2003/arcrole/concept-label";
const MAX_MEMBER_SIZE: usize = 12 * 1024 * 1024;
const MAX_EXPANDED_BYTES: usize = 64 * 1024 * 1024;
const MAX_PACKAGE_SIZE: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct NamespaceLabels {
    names: BTreeMap<String, String>,
}

pub(super) struct Labels {
    archive: Archive,
    expanded: usize,
    loaded: BTreeMap<String, NamespaceLabels>,
}

impl Labels {
    pub(super) fn new(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_PACKAGE_SIZE {
            return Err(Error::new(
                "EDINET taxonomy ZIP exceeds the import size limit",
            ));
        }
        let archive = Archive::new(Arc::from(bytes))?;
        if !archive
            .entries()
            .iter()
            .any(|entry| taxonomy_path(entry).is_some())
        {
            return Err(Error::new(
                "No taxonomy directory in the EDINET taxonomy ZIP",
            ));
        }
        Ok(Self {
            archive,
            expanded: 0,
            loaded: BTreeMap::new(),
        })
    }

    pub(super) fn label(&mut self, namespace: &str, name: &str) -> Result<&str, Error> {
        if !self.loaded.contains_key(namespace) {
            let labels = self.read_namespace(namespace)?;
            self.loaded.insert(namespace.to_owned(), labels);
        }
        Ok(self.loaded[namespace]
            .names
            .get(name)
            .map(String::as_str)
            .unwrap_or_default())
    }

    fn read_namespace(&mut self, namespace: &str) -> Result<NamespaceLabels, Error> {
        let Some((family, version)) = name_parts(namespace) else {
            return Ok(NamespaceLabels::default());
        };
        let schema_file = format!("{family}_cor_{version}.xsd");
        let schema_path = format!("{family}/{version}/{schema_file}");
        let label_path = format!("{family}/{version}/label/{family}_{version}_lab.xml");
        let (Some(schema), Some(labels)) = (self.entry(&schema_path)?, self.entry(&label_path)?)
        else {
            return Ok(NamespaceLabels::default());
        };
        self.expanded = self
            .expanded
            .saturating_add(schema.size)
            .saturating_add(labels.size);
        if self.expanded > MAX_EXPANDED_BYTES {
            return Err(Error::new("EDINET taxonomy exceeds the import size limit"));
        }
        let schema_data = read_entry(&self.archive, &schema, MAX_MEMBER_SIZE)?;
        let labels_data = read_entry(&self.archive, &labels, MAX_MEMBER_SIZE)?;
        let schema = parse(&schema_data)?;
        let root = schema.root_element();
        if !root.has_tag_name((SCHEMA_NS, "schema"))
            || root.attribute("targetNamespace") != Some(namespace)
        {
            return Err(Error::new(format!(
                "EDINET taxonomy namespace mismatch in {schema_path}"
            )));
        }
        let concept_ids: BTreeMap<_, _> = root
            .children()
            .filter(|node| node.has_tag_name((SCHEMA_NS, "element")))
            .filter_map(|node| Some((node.attribute("id")?, node.attribute("name")?)))
            .collect();
        let labels = parse(&labels_data)?;
        let mut names = BTreeMap::new();
        for link in labels
            .root_element()
            .children()
            .filter(|node| node.has_tag_name((LINK_NS, "labelLink")))
        {
            let mut locators = BTreeMap::new();
            let mut resources = BTreeMap::new();
            for node in link.children().filter(roxmltree::Node::is_element) {
                if node.has_tag_name((LINK_NS, "loc"))
                    && let Some((uri, id)) = node
                        .attribute((XLINK_NS, "href"))
                        .and_then(|href| href.split_once('#'))
                    && uri.strip_prefix("../") == Some(schema_file.as_str())
                    && let Some(name) = concept_ids.get(id)
                    && let Some(locator) = node.attribute((XLINK_NS, "label"))
                {
                    locators.insert(locator, *name);
                }
                if node.has_tag_name((LINK_NS, "label"))
                    && node.attribute((XML_NS, "lang")) == Some("ja")
                    && node.attribute((XLINK_NS, "role")) == Some(STANDARD_LABEL)
                    && let Some(id) = node.attribute((XLINK_NS, "label"))
                    && let Some(text) = node.text().map(str::trim).filter(|text| !text.is_empty())
                {
                    resources.insert(id, text);
                }
            }
            for arc in link
                .children()
                .filter(|node| node.has_tag_name((LINK_NS, "labelArc")))
            {
                if arc.attribute((XLINK_NS, "arcrole")) == Some(CONCEPT_LABEL)
                    && attr(arc, "use") != "prohibited"
                    && let Some(name) = arc
                        .attribute((XLINK_NS, "from"))
                        .and_then(|id| locators.get(id))
                    && let Some(label) = arc
                        .attribute((XLINK_NS, "to"))
                        .and_then(|id| resources.get(id))
                {
                    names
                        .entry((*name).to_owned())
                        .or_insert_with(|| (*label).to_owned());
                }
            }
        }
        Ok(NamespaceLabels { names })
    }

    fn entry(&self, path: &str) -> Result<Option<Entry>, Error> {
        let mut entries = self
            .archive
            .entries()
            .iter()
            .filter(|entry| taxonomy_path(entry) == Some(path));
        let selected = entries.next().cloned();
        if entries.next().is_some() {
            return Err(Error::new(format!(
                "Duplicate EDINET taxonomy member: {path}"
            )));
        }
        Ok(selected)
    }
}

fn taxonomy_path(entry: &Entry) -> Option<&str> {
    entry.name.strip_prefix("taxonomy/").or_else(|| {
        let (_, path) = entry.name.split_once('/')?;
        path.strip_prefix("taxonomy/")
    })
}

fn name_parts(namespace: &str) -> Option<(&str, &str)> {
    let mut parts = namespace
        .strip_prefix("http://disclosure.edinet-fsa.go.jp/taxonomy/")
        .or_else(|| namespace.strip_prefix("https://disclosure.edinet-fsa.go.jp/taxonomy/"))?
        .split('/');
    let family = parts.next()?;
    let version = parts.next()?;
    let name = parts.next()?;
    if parts.next().is_some()
        || name.strip_suffix("_cor") != Some(family)
        || family.is_empty()
        || !family.bytes().all(|byte| byte.is_ascii_alphanumeric())
        || chrono::NaiveDate::parse_from_str(version, "%Y-%m-%d").is_err()
    {
        return None;
    }
    Some((family, version))
}
