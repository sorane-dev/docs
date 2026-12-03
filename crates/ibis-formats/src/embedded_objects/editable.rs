// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

use super::{
    Finding, REL_NS, REL_STRICT_NS, WORD_NS, WORD_STRICT_NS, inspect, rels_owner, strip_word,
};
use ibis_ooxml::{
    package::{Package, Relationship},
    xml::{Document, NodeId},
    zip::{EntryMeta, Writer},
};
use std::collections::{BTreeMap, BTreeSet};

const MAIN: &str = "word/document.xml";
const DOCX: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
const TYPES_NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const PACKAGE_REL_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

#[derive(Debug, serde::Serialize)]
pub struct EditableChanges {
    pub removed_embeddings: Vec<Finding>,
    pub disabled_external_links: usize,
}

/// Produce an editable copy for the supported subset of DOCX packages.
pub fn editable_word_copy(data: &[u8]) -> Result<(Vec<u8>, EditableChanges), String> {
    let (stripped, removed_embeddings) = strip_word(data)?;
    let mut package = Package::open(stripped).map_err(error)?;
    let disabled_external_links = validate(&mut package, true)?;
    let output = write_copy(&package)?;
    if !inspect(&output)?.is_empty() {
        return Err("The editable copy still contains a flagged object".into());
    }
    validate(&mut Package::open(output.as_slice()).map_err(error)?, false)?;
    Ok((
        output,
        EditableChanges {
            removed_embeddings,
            disabled_external_links,
        },
    ))
}

pub(super) fn write_copy(package: &Package) -> Result<Vec<u8>, String> {
    // Recreate all ZIP records, while keeping the bytes of untouched parts.
    let mut zip = Writer::new();
    for name in package.names() {
        zip.add(name, EntryMeta::new(), &package.read(name).map_err(error)?)
            .map_err(error)?;
    }
    zip.finish().map_err(error)
}

fn error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn validate(package: &mut Package, rewrite: bool) -> Result<usize, String> {
    let names: Vec<_> = package.names().map(str::to_owned).collect();
    let content_type = content_types(package)?;
    if content_type.get(MAIN) != Some(DOCX) {
        return Err("The editable profile requires a standard macro-free DOCX main part".into());
    }

    for name in &names {
        if name.contains([':', '\\', '%', '#', '?'])
            || name.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err("Unsupported package part name".into());
        }
        if name == "[Content_Types].xml" {
            continue;
        }
        let mime = content_type.get(name).ok_or("Part has no content type")?;
        if name.ends_with(".rels") {
            if mime != "application/vnd.openxmlformats-package.relationships+xml" {
                return Err("Unexpected relationship part content type".into());
            }
        } else {
            validate_part(package, name, mime)?;
        }
    }
    let mut links = 0;
    let mut main_relationships = 0;
    for name in names.iter().filter(|name| name.ends_with(".rels")) {
        let (owner, relationships) = relationships_for(package, name)?;
        let mut external_links = BTreeSet::new();
        for rel in relationships {
            let kind = rel
                .kind
                .strip_prefix(REL_NS)
                .or_else(|| rel.kind.strip_prefix(REL_STRICT_NS))
                .and_then(|kind| kind.strip_prefix('/'));
            if rel.external {
                if !rewrite
                    || kind != Some("hyperlink")
                    || !owner.starts_with("word/")
                    || !owner.ends_with(".xml")
                {
                    return Err(format!("Unsupported external relationship in {name}"));
                }
                external_links.insert(rel.id);
                continue;
            }
            if rel.target.is_empty() || rel.target.contains([':', '\\', '%', '#', '?']) {
                return Err("Unsupported internal relationship URI".into());
            }
            let target = rel
                .target_part(&owner)
                .ok_or("Missing internal relationship target")?;
            if !package.contains(&target) || !allowed_relationship(&owner, kind, &rel.kind, &target)
            {
                return Err(format!("Unsupported internal relationship in {name}"));
            }
            if owner.is_empty() && target == MAIN {
                main_relationships += 1;
            }
        }
        if !external_links.is_empty() {
            let xml = package.xml_mut(&owner).map_err(error)?;
            disable_hyperlinks(xml, &external_links)?;
            let xml = package.xml_mut(name).map_err(error)?;
            let root = xml.root_element().ok_or("Missing XML root element")?;
            for node in xml.descendants(root) {
                if xml
                    .attr(node, "Id")
                    .is_some_and(|id| external_links.contains(id))
                {
                    xml.detach(node);
                }
            }
            links += external_links.len();
        }
    }
    if main_relationships != 1 {
        return Err("A unique relationship to the DOCX main part is required".into());
    }
    Ok(links)
}

pub(super) struct ContentTypes {
    overrides: BTreeMap<String, String>,
    defaults: BTreeMap<String, String>,
}
impl ContentTypes {
    pub(super) fn get(&self, name: &str) -> Option<&str> {
        self.overrides
            .get(&format!("/{}", name.to_ascii_lowercase()))
            .or_else(|| {
                let (_, extension) = name.rsplit_once('.')?;
                self.defaults.get(&extension.to_ascii_lowercase())
            })
            .map(String::as_str)
    }
}
pub(super) fn content_types(package: &Package) -> Result<ContentTypes, String> {
    if package.names().count() > 1024 {
        return Err("The package has too many parts for the document copy policy".into());
    }
    let manifest = checked_xml(package, "[Content_Types].xml")?;
    let root = root(&manifest, TYPES_NS, "Types")?;
    let mut overrides = BTreeMap::new();
    let mut defaults = BTreeMap::new();
    for node in manifest
        .descendants(root)
        .into_iter()
        .skip(1)
        .filter(|node| !manifest.name(*node).is_empty())
    {
        let (key, seen) = match manifest.local_name(node) {
            "Override" => ("PartName", &mut overrides),
            "Default" => ("Extension", &mut defaults),
            _ => return Err("Unsupported content type record".into()),
        };
        let value = manifest.attr(node, key).ok_or("Missing content type key")?;
        let mime = manifest
            .attr(node, "ContentType")
            .ok_or("Missing content type")?;
        if manifest.parent(node) != Some(root)
            || manifest.namespace(node) != Some(TYPES_NS)
            || seen
                .insert(value.to_ascii_lowercase(), mime.to_owned())
                .is_some()
        {
            return Err("Malformed or ambiguous content type record".into());
        }
    }
    Ok(ContentTypes {
        overrides,
        defaults,
    })
}

pub(super) fn relationships_for(
    package: &Package,
    name: &str,
) -> Result<(String, Vec<Relationship>), String> {
    let owner = rels_owner(name).ok_or("Invalid relationship part path")?;
    if !owner.is_empty() && !package.contains(&owner) {
        return Err("Package has a relationship part without an owner".into());
    }
    let doc = checked_xml(package, name)?;
    let root = root(&doc, PACKAGE_REL_NS, "Relationships")?;
    let relationships = package.relationships(&owner).map_err(error)?;
    let children: Vec<_> = doc
        .descendants(root)
        .into_iter()
        .skip(1)
        .filter(|node| !doc.name(*node).is_empty())
        .collect();
    if children.len() != relationships.len()
        || children.iter().any(|&node| {
            doc.parent(node) != Some(root)
                || doc.namespace(node) != Some(PACKAGE_REL_NS)
                || doc.local_name(node) != "Relationship"
                || !matches!(
                    doc.attr(node, "TargetMode"),
                    None | Some("Internal" | "External")
                )
        })
    {
        return Err("Malformed relationship records".into());
    }
    let mut ids = BTreeSet::new();
    if relationships
        .iter()
        .any(|rel| rel.id.is_empty() || !ids.insert(&rel.id))
    {
        return Err("Ambiguous relationship identifier".into());
    }
    Ok((owner, relationships))
}

fn allowed_relationship(owner: &str, kind: Option<&str>, uri: &str, target: &str) -> bool {
    if owner.is_empty() {
        return matches!(
            (kind, target),
            (Some("officeDocument"), MAIN)
                | (Some("extended-properties"), "docProps/app.xml")
                | (Some("custom-properties"), "docProps/custom.xml")
        ) || (target == "docProps/core.xml"
            && uri
                == "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties");
    }
    owner.starts_with("word/")
        && match kind {
            Some("image") => target.starts_with("word/media/"),
            Some("theme") => target.starts_with("word/theme/"),
            Some(
                "styles" | "stylesWithEffects" | "numbering" | "settings" | "webSettings"
                | "fontTable" | "header" | "footer" | "footnotes" | "endnotes" | "comments",
            ) => {
                target.starts_with("word/")
                    && !target.starts_with("word/media/")
                    && target.ends_with(".xml")
            }
            _ => false,
        }
}

fn validate_part(package: &Package, name: &str, content_type: &str) -> Result<(), String> {
    if name.starts_with("word/media/") {
        let bytes = package.read(name).map_err(error)?;
        if match content_type {
            "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "image/jpeg" => bytes.starts_with(b"\xff\xd8\xff"),
            "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
            _ => false,
        } {
            return Ok(());
        }
        return Err(format!("Unsupported image part {name}"));
    }
    let allowed_xml = match name {
        "[Content_Types].xml" => false,
        "docProps/core.xml" => {
            content_type == "application/vnd.openxmlformats-package.core-properties+xml"
        }
        "docProps/app.xml" => {
            content_type == "application/vnd.openxmlformats-officedocument.extended-properties+xml"
        }
        "docProps/custom.xml" => {
            content_type == "application/vnd.openxmlformats-officedocument.custom-properties+xml"
        }
        _ => {
            name.starts_with("word/")
                && name.ends_with(".xml")
                && (matches!(
                    content_type,
                    DOCX | "application/vnd.openxmlformats-officedocument.theme+xml"
                ) || content_type
                    .strip_prefix("application/vnd.openxmlformats-officedocument.wordprocessingml.")
                    .and_then(|suffix| suffix.strip_suffix("+xml"))
                    .is_some_and(|kind| {
                        matches!(
                            kind,
                            "styles"
                                | "numbering"
                                | "settings"
                                | "webSettings"
                                | "fontTable"
                                | "header"
                                | "footer"
                                | "footnotes"
                                | "endnotes"
                                | "comments"
                        )
                    }))
        }
    };
    if !allowed_xml {
        return Err(format!("Unsupported part {name} in the editable profile"));
    }
    let doc = checked_xml(package, name)?;
    if name == MAIN {
        let element = doc.root_element().ok_or("Missing main document element")?;
        if !matches!(doc.namespace(element), Some(WORD_NS | WORD_STRICT_NS))
            || doc.local_name(element) != "document"
        {
            return Err("Invalid Word main document element".into());
        }
    }
    for node in doc.descendants(Document::ROOT) {
        let namespace = doc.namespace(node);
        let local = doc.local_name(node);
        if namespace == Some("urn:schemas-microsoft-com:vml")
            || matches!(
                local.to_ascii_lowercase().as_str(),
                "oleobject" | "activex" | "hlinkclick" | "hlinkhover"
            )
            || matches!(namespace, Some(WORD_NS | WORD_STRICT_NS))
                && matches!(
                    local,
                    "object"
                        | "control"
                        | "altChunk"
                        | "subDoc"
                        | "dataBinding"
                        | "mailMerge"
                        | "instrText"
                        | "delInstrText"
                        | "fldChar"
                        | "attachedTemplate"
                        | "ffData"
                        | "entryMacro"
                        | "exitMacro"
                )
            || doc.attributes(node).iter().any(|attr| {
                matches!(
                    attr.name.rsplit(':').next(),
                    Some("href" | "src" | "schemaLocation" | "noNamespaceSchemaLocation" | "base")
                )
            })
        {
            return Err(format!(
                "Unsupported active or externally bound feature in {name}"
            ));
        }
        if matches!(namespace, Some(WORD_NS | WORD_STRICT_NS)) && local == "fldSimple" {
            let mut instructions = doc.attributes(node).iter().filter_map(|attr| {
                let (prefix, local) = attr.name.split_once(':')?;
                (local == "instr" && doc.resolve_prefix(node, Some(prefix)) == namespace)
                    .then_some(attr.value.trim())
            });
            let instruction = instructions.next().unwrap_or("");
            if instructions.next().is_some()
                || !["PAGE", "NUMPAGES", "SECTION", "SECTIONPAGES"]
                    .iter()
                    .any(|allowed| instruction.eq_ignore_ascii_case(allowed))
            {
                return Err(format!("Unsupported Word field in {name}"));
            }
        }
    }
    Ok(())
}

pub(super) fn checked_xml(package: &Package, name: &str) -> Result<Document, String> {
    let bytes = package.read(name).map_err(error)?;
    let xml = std::str::from_utf8(&bytes).map_err(error)?;
    let body = xml.trim_start_matches('\u{feff}').trim_start();
    let body = if body.starts_with("<?xml ") {
        body.split_once("?>").ok_or("Malformed XML declaration")?.1
    } else {
        body
    };
    if body.contains("<?") || body.contains("<!DOCTYPE") || body.contains("<!ENTITY") {
        return Err(
            "XML processing instructions and document type declarations are unsupported".into(),
        );
    }
    let doc = Document::parse(&bytes).map_err(error)?;
    if doc
        .children(Document::ROOT)
        .iter()
        .filter(|&&node| !doc.name(node).is_empty())
        .count()
        != 1
    {
        return Err("A single XML root element is required".into());
    }
    Ok(doc)
}

fn root(doc: &Document, namespace: &str, local: &str) -> Result<NodeId, String> {
    let root = doc.root_element().ok_or("Missing XML root element")?;
    if doc.namespace(root) != Some(namespace) || doc.local_name(root) != local {
        return Err("Unexpected XML root element".into());
    }
    Ok(root)
}

fn disable_hyperlinks(doc: &mut Document, ids: &BTreeSet<String>) -> Result<(), String> {
    let mut removals = Vec::new();
    for node in doc.descendants(Document::ROOT) {
        for attr in doc.attributes(node) {
            if !ids.contains(attr.value.as_str())
                || !attr.name.split_once(':').is_some_and(|(prefix, _)| {
                    matches!(
                        doc.resolve_prefix(node, Some(prefix)),
                        Some(REL_NS | REL_STRICT_NS)
                    )
                })
            {
                continue;
            }
            if matches!(doc.namespace(node), Some(WORD_NS | WORD_STRICT_NS))
                && doc.local_name(node) == "hyperlink"
                && attr.name.ends_with(":id")
            {
                removals.push((node, attr.name.clone()));
            } else {
                return Err("External hyperlink has an unsupported reference".into());
            }
        }
    }
    for (node, attr) in removals {
        let mut attributes = vec![attr];
        attributes.extend(doc.attributes(node).iter().filter_map(|attribute| {
            let (prefix, name) = attribute.name.split_once(':')?;
            (matches!(name, "anchor" | "docLocation" | "tgtFrame")
                && matches!(
                    doc.resolve_prefix(node, Some(prefix)),
                    Some(WORD_NS | WORD_STRICT_NS)
                ))
            .then(|| attribute.name.clone())
        }));
        for attr in attributes {
            doc.remove_attr(node, &attr);
        }
    }
    Ok(())
}
