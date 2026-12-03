// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

use super::{
    REL_NS, REL_STRICT_NS,
    editable::{checked_xml, content_types, relationships_for, write_copy},
    inspect,
};
use ibis_ooxml::{
    package::Package,
    xml::{Document, NodeId},
};

const XL: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const STRICT_XL: &str = "http://purl.oclc.org/ooxml/spreadsheetml/main";
const MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.";
const MAIN: &str = "xl/workbook.xml";
const CHAIN: &str = "xl/calcChain.xml";

#[derive(Debug, Default, serde::Serialize)]
pub struct ValuesChanges {
    pub frozen_cells: usize,
    pub removed_calculation_chain: bool,
}

/// Freeze supported XLSX cells directly from the saved package, without recalculation.
pub fn workbook_values_copy(data: &[u8]) -> Result<(Vec<u8>, ValuesChanges), String> {
    if !inspect(data)?.is_empty() {
        return Err("The workbook contains a flagged object".into());
    }
    let mut package = Package::open(data).map_err(|error| error.to_string())?;
    let changes = check_workbook(&mut package, true)?;
    let output = write_copy(&package)?;
    if !inspect(&output)?.is_empty() {
        return Err("The workbook copy still contains a flagged object".into());
    }
    check_workbook(
        &mut Package::open(output.as_slice()).map_err(|error| error.to_string())?,
        false,
    )?;
    Ok((output, changes))
}

fn check_workbook(package: &mut Package, rewrite: bool) -> Result<ValuesChanges, String> {
    let content = content_types(package)?;
    let names: Vec<_> = package.names().map(str::to_owned).collect();
    if !package.contains(MAIN)
        || content.get(MAIN).and_then(|mime| mime.strip_prefix(MIME)) != Some("sheet.main+xml")
    {
        return Err("The values profile requires a standard macro-free XLSX workbook".into());
    }
    let mut changes = ValuesChanges::default();
    let mut office_documents = 0;
    for name in &names {
        if name.contains([':', '\\', '%', '#', '?'])
            || name.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err("Unsupported package part name".into());
        }
        if name == "[Content_Types].xml" {
            continue;
        }
        let mime = content.get(name).ok_or("Part has no content type")?;
        if name.ends_with(".rels") {
            if mime != "application/vnd.openxmlformats-package.relationships+xml" {
                return Err("Unexpected relationship part content type".into());
            }
            office_documents += check_relationships(package, name, rewrite)?;
            continue;
        }
        let mut doc = checked_xml(package, name)?;
        let root = doc.root_element().ok_or("Missing workbook part root")?;
        let root_kind =
            part_root(name, mime).ok_or_else(|| format!("Unsupported workbook part {name}"))?;
        if root_kind != doc.local_name(root)
            || matches!(
                root_kind,
                "workbook" | "worksheet" | "styleSheet" | "sst" | "calcChain"
            ) && !sheet_namespace(&doc, root)
        {
            return Err(format!("Unexpected workbook part root in {name}"));
        }

        let mut frozen = 0;
        for node in doc.descendants(root) {
            let local = doc.local_name(node);
            if matches!(
                local,
                "AlternateContent"
                    | "extLst"
                    | "definedNames"
                    | "externalReferences"
                    | "conditionalFormatting"
                    | "dataValidations"
                    | "hyperlinks"
                    | "oleObjects"
                    | "controls"
                    | "drawing"
                    | "legacyDrawing"
                    | "legacyDrawingHF"
                    | "picture"
                    | "tableParts"
                    | "pivotTableParts"
                    | "webPublishItems"
            ) || doc.attributes(node).iter().any(|attr| {
                matches!(
                    attr.name.rsplit(':').next(),
                    Some("href" | "src" | "schemaLocation" | "noNamespaceSchemaLocation" | "base")
                )
            }) {
                return Err(format!("Unsupported dynamic feature in {name}: {local}"));
            }
            if matches!(local, "formula" | "formula1" | "formula2") {
                return Err(format!("Unsupported formula outside a cell in {name}"));
            }
            if local == "f" {
                if !rewrite || root_kind != "worksheet" {
                    return Err(format!("Unexpected formula in {name}"));
                }
                let cell = doc.parent(node).ok_or("A cell formula has no parent")?;
                freeze_cell(&mut doc, cell, node).map_err(|error| {
                    format!(
                        "{name} cell {}: {error}",
                        doc.attr(cell, "r").unwrap_or("?")
                    )
                })?;
                frozen += 1;
            }
        }
        if frozen != 0 {
            package.set_xml(name, doc);
            changes.frozen_cells += frozen;
        }
    }
    if office_documents != 1 {
        return Err("A unique relationship to the workbook part is required".into());
    }
    if package.contains(CHAIN) {
        if !rewrite {
            return Err("A calculation chain remains in the workbook copy".into());
        }
        package.remove(CHAIN);
        package
            .remove_override(CHAIN)
            .map_err(|error| error.to_string())?;
        changes.removed_calculation_chain = true;
    }
    Ok(changes)
}

fn sheet_namespace(doc: &Document, node: NodeId) -> bool {
    matches!(doc.namespace(node), Some(XL | STRICT_XL))
}

fn part_root<'a>(name: &str, mime: &'a str) -> Option<&'a str> {
    match (name, mime, mime.strip_prefix(MIME)) {
        (MAIN, _, Some("sheet.main+xml")) => Some("workbook"),
        ("xl/styles.xml", _, Some("styles+xml")) => Some("styleSheet"),
        ("xl/sharedStrings.xml", _, Some("sharedStrings+xml")) => Some("sst"),
        (CHAIN, _, Some("calcChain+xml")) => Some("calcChain"),
        ("docProps/core.xml", "application/vnd.openxmlformats-package.core-properties+xml", _) => {
            Some("coreProperties")
        }
        (
            "docProps/app.xml",
            "application/vnd.openxmlformats-officedocument.extended-properties+xml",
            _,
        ) => Some("Properties"),
        (
            "docProps/custom.xml",
            "application/vnd.openxmlformats-officedocument.custom-properties+xml",
            _,
        ) => Some("Properties"),
        (_, _, Some("worksheet+xml")) if a_part_in(name, "xl/worksheets/") => Some("worksheet"),
        (_, "application/vnd.openxmlformats-officedocument.theme+xml", _)
            if a_part_in(name, "xl/theme/") =>
        {
            Some("theme")
        }
        _ => None,
    }
}

fn a_part_in(name: &str, dir: &str) -> bool {
    name.strip_prefix(dir)
        .is_some_and(|file| file.ends_with(".xml") && !file.contains('/'))
}

fn check_relationships(package: &mut Package, name: &str, rewrite: bool) -> Result<usize, String> {
    let (owner, relationships) = relationships_for(package, name)?;
    let mut office_documents = 0;
    for rel in relationships {
        if rel.external || rel.target.is_empty() || rel.target.contains([':', '\\', '%', '#', '?'])
        {
            return Err(format!(
                "Unsupported external or ambiguous relationship in {name}"
            ));
        }
        let target = rel
            .target_part(&owner)
            .ok_or("Missing relationship target")?;
        let kind = rel
            .kind
            .strip_prefix(REL_NS)
            .or_else(|| rel.kind.strip_prefix(REL_STRICT_NS))
            .and_then(|kind| kind.strip_prefix('/'));
        let permitted = match (owner.as_str(), kind, target.as_str()) {
            ("", Some("officeDocument"), MAIN) => {
                office_documents += 1;
                true
            }
            ("", Some("extended-properties"), "docProps/app.xml")
            | ("", Some("custom-properties"), "docProps/custom.xml") => true,
            ("", None, "docProps/core.xml") => {
                rel.kind
                    == "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties"
            }
            (MAIN, Some("styles"), "xl/styles.xml")
            | (MAIN, Some("sharedStrings"), "xl/sharedStrings.xml") => true,
            (MAIN, Some("worksheet"), target) => a_part_in(target, "xl/worksheets/"),
            (MAIN, Some("theme"), target) => a_part_in(target, "xl/theme/"),
            (MAIN, Some("calcChain"), CHAIN) if rewrite => {
                package
                    .remove_relationship(&owner, &rel.id)
                    .map_err(|error| error.to_string())?;
                true
            }
            _ => false,
        };
        if !permitted || !package.contains(&target) {
            return Err(format!("Unsupported internal relationship in {name}"));
        }
    }
    Ok(office_documents)
}

fn freeze_cell(doc: &mut Document, cell: NodeId, formula: NodeId) -> Result<(), &'static str> {
    if doc.local_name(cell) != "c"
        || !sheet_namespace(doc, cell)
        || !sheet_namespace(doc, formula)
        || !doc
            .parent(cell)
            .is_some_and(|row| doc.local_name(row) == "row" && sheet_namespace(doc, row))
        || doc
            .attributes(cell)
            .iter()
            .any(|attr| !matches!(attr.name.as_str(), "r" | "s" | "t" | "ph"))
        || !matches!(doc.attr(formula, "t"), None | Some("normal" | "shared"))
        || doc
            .attributes(formula)
            .iter()
            .any(|attr| !matches!(attr.name.as_str(), "t" | "si" | "ref"))
    {
        return Err("Unsupported cell formula or metadata");
    }
    let value = doc.child(cell, "v").ok_or("Formula has no saved value")?;
    if doc.children_named(cell, "v").count() != 1
        || !sheet_namespace(doc, value)
        || doc.children_named(cell, "f").count() != 1
        || doc
            .children(cell)
            .iter()
            .any(|&node| !doc.name(node).is_empty() && node != value && node != formula)
        || doc
            .children(value)
            .iter()
            .any(|&node| !doc.name(node).is_empty())
        || doc
            .children(formula)
            .iter()
            .any(|&node| !doc.name(node).is_empty())
    {
        return Err("Ambiguous formula or saved value");
    }
    let cached = doc.text(value);
    match doc.attr(cell, "t").unwrap_or("n") {
        "n" if cached.parse::<f64>().is_ok_and(f64::is_finite) => {}
        "b" if matches!(cached.as_str(), "0" | "1") => {}
        "e" | "d" if !cached.is_empty() => {}
        "str" => {
            let prefix = doc
                .prefix(cell)
                .map_or(String::new(), |prefix| format!("{prefix}:"));
            doc.detach(value);
            doc.set_attr(cell, "t", "inlineStr");
            let inline = doc.append_element(cell, &format!("{prefix}is"));
            let text = doc.append_element(inline, &format!("{prefix}t"));
            doc.set_attr(text, "xml:space", "preserve");
            doc.append_text(text, &cached);
        }
        _ => return Err("Unsupported or missing saved value"),
    }
    doc.detach(formula);
    Ok(())
}
