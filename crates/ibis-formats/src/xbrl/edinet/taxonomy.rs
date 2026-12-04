// SPDX-License-Identifier: AGPL-3.0-only
//! Standard Japanese labels from an original EDINET taxonomy distribution.

use std::collections::BTreeMap;
use std::sync::Arc;

use ibis_ooxml::zip::{Archive, Entry};
use roxmltree::Node;

use super::{LINK_NS, XLINK_NS, attr, parse, read_entry};
use crate::Error;

const SCHEMA_NS: &str = "http://www.w3.org/2001/XMLSchema";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
pub(super) const STANDARD_LABEL: &str = "http://www.xbrl.org/2003/role/label";
const CONCEPT_LABEL: &str = "http://www.xbrl.org/2003/arcrole/concept-label";
const MAX_MEMBER_SIZE: usize = 12 * 1024 * 1024;
const MAX_EXPANDED_BYTES: usize = 64 * 1024 * 1024;
const MAX_PACKAGE_SIZE: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Concept {
    pub namespace: String,
    pub name: String,
}

#[derive(Default)]
pub(super) struct Schema {
    pub namespace: String,
    pub ids: BTreeMap<String, String>,
}

impl Schema {
    pub(super) fn from_root(root: Node<'_, '_>) -> Result<Self, Error> {
        let namespace = root
            .attribute("targetNamespace")
            .filter(|ns| !ns.is_empty());
        let Some(namespace) = namespace.filter(|_| root.has_tag_name((SCHEMA_NS, "schema"))) else {
            return Err(Error::new("Invalid EDINET taxonomy schema"));
        };
        let mut ids = BTreeMap::new();
        for element in root
            .children()
            .filter(|n| n.has_tag_name((SCHEMA_NS, "element")))
        {
            if let (Some(id), Some(name)) = (element.attribute("id"), element.attribute("name")) {
                if ids.insert(id.to_owned(), name.to_owned()).is_some() {
                    return Err(Error::new("Duplicate concept ID in EDINET taxonomy schema"));
                }
            }
        }
        Ok(Self {
            namespace: namespace.to_owned(),
            ids,
        })
    }

    pub(super) fn concept(&self, id: &str) -> Option<Concept> {
        Some(Concept {
            namespace: self.namespace.clone(),
            name: self.ids.get(id)?.clone(),
        })
    }
}

pub(super) type RoleLabels = BTreeMap<Concept, BTreeMap<String, String>>;

#[derive(Default)]
struct NamespaceLabels {
    schema: Schema,
    names: RoleLabels,
}

pub(super) fn collect_labels(
    root: Node<'_, '_>,
    names: &mut RoleLabels,
    mut concept: impl FnMut(&str) -> Result<Option<Concept>, Error>,
) -> Result<(), Error> {
    for link in root
        .children()
        .filter(|node| node.has_tag_name((LINK_NS, "labelLink")))
    {
        let mut locators = BTreeMap::new();
        let mut resources = BTreeMap::new();
        for node in link.children().filter(Node::is_element) {
            let Some(key) = node.attribute((XLINK_NS, "label")) else {
                continue;
            };
            if node.has_tag_name((LINK_NS, "loc"))
                && let Some(href) = node.attribute((XLINK_NS, "href"))
                && let Some(concept) = concept(href)?
            {
                locators.insert(key, concept);
            }
            if node.has_tag_name((LINK_NS, "label"))
                && node.attribute((XML_NS, "lang")) == Some("ja")
                && let Some(role) = node.attribute((XLINK_NS, "role"))
                && let Some(text) = node.text().map(str::trim).filter(|text| !text.is_empty())
            {
                resources.insert(key, (role, text));
            }
        }
        for arc in link
            .children()
            .filter(|node| node.has_tag_name((LINK_NS, "labelArc")))
        {
            if arc.attribute((XLINK_NS, "arcrole")) == Some(CONCEPT_LABEL)
                && attr(arc, "use") != "prohibited"
                && let Some(concept) = arc
                    .attribute((XLINK_NS, "from"))
                    .and_then(|id| locators.get(id))
                && let Some(&(role, text)) = arc
                    .attribute((XLINK_NS, "to"))
                    .and_then(|id| resources.get(id))
            {
                names
                    .entry(concept.clone())
                    .or_default()
                    .entry(role.to_owned())
                    .or_insert_with(|| text.to_owned());
            }
        }
    }
    Ok(())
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
        let concept = Concept {
            namespace: namespace.to_owned(),
            name: name.to_owned(),
        };
        Ok(self
            .label_for_role(&concept, STANDARD_LABEL)?
            .unwrap_or_default())
    }

    pub(super) fn label_for_role(
        &mut self,
        concept: &Concept,
        role: &str,
    ) -> Result<Option<&str>, Error> {
        Ok(self
            .namespace(&concept.namespace)?
            .names
            .get(concept)
            .and_then(|roles| roles.get(role))
            .map(String::as_str))
    }

    pub(super) fn resolve(&mut self, href: &str) -> Result<Option<Concept>, Error> {
        let Some((uri, id)) = href.split_once('#') else {
            return Ok(None);
        };
        let Some((path, _)) = uri.rsplit_once('/') else {
            return Ok(None);
        };
        let Some((_, version)) = path.rsplit_once('/') else {
            return Ok(None);
        };
        let Some((_, family)) = path
            .rsplit_once('/')
            .and_then(|(parent, _)| parent.rsplit_once('/'))
        else {
            return Ok(None);
        };
        let namespace = format!("{path}/{family}_cor");
        if name_parts(&namespace).is_none() || uri != format!("{path}/{family}_cor_{version}.xsd") {
            return Ok(None);
        }
        Ok(self.namespace(&namespace)?.schema.concept(id))
    }

    fn namespace(&mut self, namespace: &str) -> Result<&NamespaceLabels, Error> {
        if !self.loaded.contains_key(namespace) {
            let labels = self.read_namespace(namespace)?;
            self.loaded.insert(namespace.to_owned(), labels);
        }
        Ok(&self.loaded[namespace])
    }

    fn read_namespace(&mut self, namespace: &str) -> Result<NamespaceLabels, Error> {
        let Some((family, version)) = name_parts(namespace) else {
            return Ok(NamespaceLabels::default());
        };
        let schema_file = format!("{family}_cor_{version}.xsd");
        let schema_path = format!("{family}/{version}/{schema_file}");
        let label_path = format!("{family}/{version}/label/{family}_{version}_lab.xml");
        let Some(schema) = self.entry(&schema_path)? else {
            return Ok(NamespaceLabels::default());
        };
        let labels = self.entry(&label_path)?;
        self.expanded = self
            .expanded
            .saturating_add(schema.size)
            .saturating_add(labels.as_ref().map_or(0, |entry| entry.size));
        if self.expanded > MAX_EXPANDED_BYTES {
            return Err(Error::new("EDINET taxonomy exceeds the import size limit"));
        }
        let schema_data = read_entry(&self.archive, &schema, MAX_MEMBER_SIZE)?;
        let schema = Schema::from_root(parse(&schema_data)?.root_element())?;
        if schema.namespace != namespace {
            return Err(Error::new(format!(
                "EDINET taxonomy namespace mismatch in {schema_path}"
            )));
        }
        let mut names = BTreeMap::new();
        if let Some(labels) = labels {
            let labels_data = read_entry(&self.archive, &labels, MAX_MEMBER_SIZE)?;
            collect_labels(parse(&labels_data)?.root_element(), &mut names, |href| {
                Ok(href
                    .strip_prefix("../")
                    .and_then(|href| href.split_once('#'))
                    .filter(|(file, _)| *file == schema_file)
                    .and_then(|(_, id)| schema.concept(id)))
            })?;
        }
        Ok(NamespaceLabels { schema, names })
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
