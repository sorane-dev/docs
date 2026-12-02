// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Identify selected executable and active-content formats inside OOXML packages.

use ibis_ooxml::{
    cfb,
    package::{Package, SaveOptions, relationships_part},
    xml::{Document, NodeId},
    zip::Archive,
};
use serde::Serialize;
use std::{collections::BTreeSet, sync::Arc};

mod editable;
mod values;
pub use editable::editable_word_copy;
pub use values::workbook_values_copy;

pub const MAX_DOCUMENT_BYTES: usize = 25 * 1024 * 1024;
const MAX_DECODED_BYTES: usize = 128 * 1024 * 1024;
const MAX_PART_BYTES: usize = 16 * 1024 * 1024;
const WORD_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const WORD_STRICT_NS: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL_STRICT_NS: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fingerprint {
    PortableExecutable,
    Elf,
    MachO,
    WebAssembly,
    InterpreterScript,
    VbaProject,
    OleNativePackage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub part: String,
    pub fingerprint: Fingerprint,
}

fn executable(data: &[u8]) -> Option<Fingerprint> {
    if data.starts_with(b"MZ")
        && let Some(offset) = data
            .get(60..64)
            .and_then(|raw| raw.try_into().ok())
            .map(u32::from_le_bytes)
        && let Ok(offset) = usize::try_from(offset)
        && offset >= 64
        && data
            .get(offset..)
            .is_some_and(|rest| rest.len() >= 24 && rest.starts_with(b"PE\0\0"))
    {
        return Some(Fingerprint::PortableExecutable);
    }
    match data {
        [0x7f, b'E', b'L', b'F', 1, 1 | 2, 1, ..] if data.len() >= 52 => Some(Fingerprint::Elf),
        [0x7f, b'E', b'L', b'F', 2, 1 | 2, 1, ..] if data.len() >= 64 => Some(Fingerprint::Elf),
        [0xfe, 0xed, 0xfa, 0xce, ..] | [0xce, 0xfa, 0xed, 0xfe, ..] if data.len() >= 28 => {
            Some(Fingerprint::MachO)
        }
        [0xfe, 0xed, 0xfa, 0xcf, ..] | [0xcf, 0xfa, 0xed, 0xfe, ..] if data.len() >= 32 => {
            Some(Fingerprint::MachO)
        }
        [0, b'a', b's', b'm', 1, 0, 0, 0, ..] => Some(Fingerprint::WebAssembly),
        [b'#', b'!', ..]
            if data[2..]
                .iter()
                .copied()
                .take_while(|&byte| byte != b'\n')
                .take(256)
                .find(|byte| !byte.is_ascii_whitespace())
                == Some(b'/') =>
        {
            Some(Fingerprint::InterpreterScript)
        }
        _ => None,
    }
}

fn compound_fingerprint(bytes: &[u8]) -> Result<Option<Fingerprint>, String> {
    if !cfb::is_cfb(bytes) {
        return Ok(None);
    }
    let directory = cfb::directory(bytes).map_err(|e| e.to_string())?;
    for entry in directory.iter().filter(|entry| !entry.is_storage) {
        let name = entry.path.rsplit('/').next().unwrap_or(&entry.path);
        if name.eq_ignore_ascii_case("_VBA_PROJECT") {
            return Ok(Some(Fingerprint::VbaProject));
        }
        if name.eq_ignore_ascii_case("\u{1}Ole10Native") {
            let stream = cfb::stream_path(bytes, &entry.path).map_err(|error| error.to_string())?;
            // OLENativeStream describes the byte count of a native payload.
            let native = stream
                .get(..4)
                .and_then(|raw| raw.try_into().ok())
                .map(u32::from_le_bytes)
                .and_then(|size| usize::try_from(size).ok())
                .and_then(|size| stream.get(4..)?.get(..size));
            return Ok(Some(
                native
                    .and_then(executable)
                    .unwrap_or(Fingerprint::OleNativePackage),
            ));
        }
    }
    Ok(None)
}

/// Inspect decompressed parts by bytes, including OLE native-package and VBA stream markers.
pub fn inspect(data: &[u8]) -> Result<Vec<Finding>, String> {
    if data.len() > MAX_DOCUMENT_BYTES {
        return Err("Document size exceeds the embedded-object inspection limit".into());
    }
    if ibis_ooxml::encryption::is_encrypted(data) {
        return Err("Unlock the Office document locally before inspecting embedded objects".into());
    }
    let archive = Archive::new(Arc::from(data)).map_err(|e| e.to_string())?;
    if !archive
        .entries()
        .iter()
        .any(|entry| entry.name == "[Content_Types].xml")
    {
        return Err("The file is missing the OOXML content-types manifest".into());
    }
    let mut names = BTreeSet::new();
    let mut total = 0usize;
    let mut findings = Vec::new();
    for part in archive.entries() {
        if !names.insert(part.name.to_ascii_lowercase()) {
            return Err("The package contains ambiguous duplicate part names".into());
        }
        total = total
            .checked_add(part.size)
            .ok_or("Package expansion limit exceeded")?;
        if total > MAX_DECODED_BYTES
            || part.size > MAX_PART_BYTES
            || part.meta.flags & 1 != 0
            || part.method == 0 && part.compressed_size != part.size
        {
            return Err("A package part exceeds the inspection policy or cannot be decoded".into());
        }
        let bytes = archive.read(part).map_err(|e| e.to_string())?;
        let fingerprint = match executable(&bytes) {
            Some(kind) => Some(kind),
            None => compound_fingerprint(&bytes)?,
        };
        if let Some(fingerprint) = fingerprint {
            findings.push(Finding {
                part: part.name.clone(),
                fingerprint,
            });
        }
    }
    Ok(findings)
}

fn rels_owner(path: &str) -> Option<String> {
    let source = path.strip_suffix(".rels")?;
    if source == "_rels/" {
        return Some(String::new());
    }
    if let Some(name) = source.strip_prefix("_rels/") {
        return (!name.is_empty() && !name.contains('/')).then(|| name.to_owned());
    }
    let (dir, name) = source.rsplit_once("/_rels/")?;
    (!name.is_empty() && !name.contains('/')).then(|| format!("{dir}/{name}"))
}

fn object_wrapper(doc: &Document, reference: NodeId) -> Option<NodeId> {
    let mut node = Some(reference);
    while let Some(id) = node {
        if doc.local_name(id) == "object"
            && matches!(doc.namespace(id), Some(WORD_NS | WORD_STRICT_NS))
        {
            return Some(id);
        }
        node = doc.parent(id);
    }
    None
}

fn remove_word_references(doc: &mut Document, id: &str) -> Result<(), String> {
    let mut remove = BTreeSet::new();
    for node in doc.descendants(Document::ROOT) {
        for attr in doc.attributes(node) {
            if attr.value == id
                && let Some((prefix, _)) = attr.name.split_once(':')
                && matches!(
                    doc.resolve_prefix(node, Some(prefix)),
                    Some(REL_NS | REL_STRICT_NS)
                )
            {
                remove.insert(
                    object_wrapper(doc, node)
                        .ok_or("A flagged part is used outside a supported Word object wrapper")?,
                );
            }
        }
    }
    for wrapper in remove {
        doc.detach(wrapper);
    }
    Ok(())
}

/// Produce a separate Word copy, removing only flagged embedding parts and
/// their known object wrappers. Refuse ambiguous or unsupported rewrites.
pub fn strip_word(data: &[u8]) -> Result<(Vec<u8>, Vec<Finding>), String> {
    let findings = inspect(data)?;
    let mut package = Package::open(data).map_err(|e| e.to_string())?;
    if !package.contains("word/document.xml") {
        return Err("A Word OOXML document is required".into());
    }
    if findings.is_empty() {
        return Ok((data.to_vec(), findings));
    }
    let names: Vec<_> = package.names().map(str::to_owned).collect();
    if names
        .iter()
        .any(|name| name.to_ascii_lowercase().starts_with("_xmlsignatures/"))
    {
        return Err("The signed package requires an explicit disposition before rewriting".into());
    }
    let targets: BTreeSet<_> = findings
        .iter()
        .map(|finding| finding.part.as_str())
        .collect();
    for target in &targets {
        if !target.starts_with("word/embeddings/") || package.contains(&relationships_part(target))
        {
            return Err(format!("No supported removal rule for {target}"));
        }
    }
    for name in names.iter().filter(|name| name.ends_with(".rels")) {
        let owner = rels_owner(name).ok_or("Could not identify a package relationship owner")?;
        let relationships = package.relationships(&owner).map_err(|e| e.to_string())?;
        let relations_xml = package.xml(name).map_err(|e| e.to_string())?;
        let root = relations_xml
            .root_element()
            .ok_or("Invalid relationship part")?;
        let unique_ids: BTreeSet<_> = relationships.iter().map(|rel| &rel.id).collect();
        if relations_xml.children_named(root, "Relationship").count() != relationships.len()
            || unique_ids.len() != relationships.len()
        {
            return Err("Malformed or ambiguous relationship records".into());
        }
        for relationship in relationships {
            if relationship.kind.contains("/digital-signature/") {
                return Err(
                    "The signed package requires an explicit disposition before rewriting".into(),
                );
            }
            let raw_target = match relationship.target_part(&owner) {
                Some(target) => target,
                None => continue,
            };
            let decoded = percent_encoding::percent_decode_str(&raw_target)
                .decode_utf8()
                .map_err(|_| "Invalid part URI")?;
            if !targets.iter().any(|target| {
                target.eq_ignore_ascii_case(&raw_target) || target.eq_ignore_ascii_case(&decoded)
            }) {
                continue;
            }
            let kind = relationship.kind.rsplit('/').next().unwrap_or("");
            if !matches!(kind, "oleObject" | "package")
                || !owner.starts_with("word/")
                || !owner.ends_with(".xml")
            {
                return Err(format!("Unsupported relationship to {raw_target}"));
            }
            let doc = package.xml_mut(&owner).map_err(|e| e.to_string())?;
            remove_word_references(doc, &relationship.id)?;
            package
                .remove_relationship(&owner, &relationship.id)
                .map_err(|e| e.to_string())?;
        }
    }
    for target in targets {
        package.remove(target);
        package.remove_override(target).map_err(|e| e.to_string())?;
    }
    let output = package
        .save(SaveOptions::default())
        .map_err(|e| e.to_string())?;
    if !inspect(&output)?.is_empty() {
        return Err("The output still contains a flagged object".into());
    }
    Ok((output, findings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    // An inert header fixture with no sections and no executable code.
    fn pe_header() -> Vec<u8> {
        let mut bytes = vec![0; 88];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
        bytes[64..68].copy_from_slice(b"PE\0\0");
        bytes
    }

    fn word_fixture(owner: &[u8]) -> Vec<u8> {
        let mut zip = Writer::new();
        zip.set_comment(b"fixture archive comment");
        for (name, content) in [
            ("[Content_Types].xml", br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/word/embeddings/item.bin" ContentType="application/octet-stream"/></Types>"#.as_slice()),
            ("word/document.xml", owner),
            ("word/_rels/document.xml.rels", br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject" Target="embeddings/item.bin"/></Relationships>"#.as_slice()),
            ("word/embeddings/item.bin", pe_header().as_slice()),
            ("docProps/core.xml", b"<untouched a='original'/>".as_slice()),
        ] {
            zip.add(name, EntryMeta::new(), content).unwrap();
        }
        zip.finish().unwrap()
    }

    #[test]
    fn fingerprints_distinguish_pe_from_the_dos_marker_and_recognize_ole() {
        assert_eq!(executable(b"MZ some text"), None);
        assert_eq!(
            executable(&pe_header()),
            Some(Fingerprint::PortableExecutable)
        );
        assert_eq!(
            executable(b"\0asm\x01\0\0\0"),
            Some(Fingerprint::WebAssembly)
        );
        let compound = cfb::write(&[cfb::Item::stream("\u{1}Ole10Native", vec![0; 12])]);
        assert_eq!(
            compound_fingerprint(&compound).unwrap(),
            Some(Fingerprint::OleNativePackage)
        );
        let pe = pe_header();
        let mut native = (pe.len() as u32).to_le_bytes().to_vec();
        native.extend(pe);
        let nested = cfb::write(&[cfb::Item::stream("\u{1}Ole10Native", native)]);
        assert_eq!(
            compound_fingerprint(&nested).unwrap(),
            Some(Fingerprint::PortableExecutable)
        );
    }

    #[test]
    fn word_copy_removes_the_flagged_object_and_preserves_other_xml_bytes() {
        let body = br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:rr="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body><w:p><w:r><w:t>Keep this</w:t><w:object><payload rr:id="rId1"/></w:object></w:r></w:p></w:body></w:document>"#;
        let original = word_fixture(body);
        let (output, removed) = strip_word(&original).unwrap();
        assert_eq!(removed[0].fingerprint, Fingerprint::PortableExecutable);
        assert!(inspect(&output).unwrap().is_empty());
        assert_eq!(inspect(&original).unwrap(), removed);
        let output = Package::open(output).unwrap();
        assert_eq!(
            output.read("docProps/core.xml").unwrap(),
            b"<untouched a='original'/>"
        );
        assert!(
            output
                .relationships("word/document.xml")
                .unwrap()
                .is_empty()
        );
        assert!(!output.contains("word/embeddings/item.bin"));
        let before = std::str::from_utf8(body).unwrap();
        let expected = before.replace(r#"<w:object><payload rr:id="rId1"/></w:object>"#, "");
        assert_eq!(
            output.read("word/document.xml").unwrap(),
            expected.as_bytes()
        );
    }

    #[test]
    fn editable_copy_removes_a_detected_embedding_before_validating_remaining_parts() {
        let body = br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body><w:p><w:r><w:t>Keep this</w:t><w:object r:id="rId1"/></w:r></w:p></w:body></w:document>"#;
        let mut package = Package::open(word_fixture(body)).unwrap();
        package
            .set_override(
                "word/document.xml",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
            )
            .unwrap();
        package
            .set_override(
                "docProps/core.xml",
                "application/vnd.openxmlformats-package.core-properties+xml",
            )
            .unwrap();
        package
            .set_override(
                "word/_rels/document.xml.rels",
                "application/vnd.openxmlformats-package.relationships+xml",
            )
            .unwrap();
        package.add_relationship("", "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument",
            "word/document.xml", false).unwrap();
        let input = package.save(SaveOptions::default()).unwrap();
        let (copy, changes) = editable_word_copy(&input).unwrap();
        assert_eq!(
            changes.removed_embeddings[0].fingerprint,
            Fingerprint::PortableExecutable
        );
        assert_eq!(changes.disabled_external_links, 0);
        assert!(inspect(&copy).unwrap().is_empty());
        assert!(
            Archive::new(Arc::from(copy.as_slice()))
                .unwrap()
                .comment()
                .is_empty()
        );
        let (repeated, empty_changes) = editable_word_copy(&copy).unwrap();
        assert_eq!(copy, repeated);
        assert!(empty_changes.removed_embeddings.is_empty());
        let package = Package::open(copy).unwrap();
        let main = String::from_utf8(package.read("word/document.xml").unwrap()).unwrap();
        assert!(main.contains("Keep this"));
        assert!(!main.contains("w:object"));
    }

    #[test]
    fn rejects_rewriting_a_flagged_part_referenced_outside_a_word_object() {
        let body = br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body><w:p r:id="rId1"/></w:body></w:document>"#;
        assert!(strip_word(&word_fixture(body)).is_err());
    }

    #[test]
    fn processes_password_protected_ooxml_after_the_existing_local_unlock() {
        let body = br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:object r:id="rId1"/></w:document>"#;
        let package = word_fixture(body);
        let encrypted =
            ibis_ooxml::encryption::encrypt(&package, "fixture", &mut |bytes| bytes.fill(53));
        assert!(inspect(&encrypted).unwrap_err().contains("Unlock"));
        let unlocked = ibis_ooxml::encryption::decrypt(&encrypted, "fixture").unwrap();
        let (copy, removed) = strip_word(&unlocked).unwrap();
        assert_eq!(removed.len(), 1);
        assert!(inspect(&copy).unwrap().is_empty());
    }
}
