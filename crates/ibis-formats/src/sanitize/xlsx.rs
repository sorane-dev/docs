// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

use ibis_ooxml::{
    package::{Package, Relationship, relationships_part},
    xml::{Document, NodeId},
};

use super::{SanitizeOptions, SanitizeResult};

const WORKBOOK: &str = "xl/workbook.xml";
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const STRICT_REL_NS: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";

pub(super) fn remove_hidden_data(
    package: &mut Package,
    options: &SanitizeOptions,
    result: &mut SanitizeResult,
) -> Result<(), String> {
    let relationships = package
        .relationships(WORKBOOK)
        .map_err(|error| error.to_string())?;
    let mut worksheets = Vec::new();
    let mut removed = Vec::new();
    let workbook = package
        .xml_mut(WORKBOOK)
        .map_err(|error| error.to_string())?;
    if let Some(sheets) = workbook
        .root_element()
        .and_then(|root| workbook.child(root, "sheets"))
    {
        let entries: Vec<_> = workbook.children_named(sheets, "sheet").collect();
        for sheet in entries {
            let remove = options.remove_hidden_sheets
                && matches!(workbook.attr(sheet, "state"), Some("hidden" | "veryHidden"));
            let relation = workbook.attributes(sheet).iter().find_map(|attribute| {
                let (prefix, name) = attribute.name.split_once(':')?;
                (name == "id"
                    && matches!(
                        workbook.resolve_prefix(sheet, Some(prefix)),
                        Some(REL_NS | STRICT_REL_NS)
                    ))
                .then_some(attribute.value.as_str())
            });
            let relation = relation.and_then(|id| relationships.iter().find(|rel| rel.id == id));
            if let Some(rel) = relation.filter(|rel| has_kind(rel, "worksheet")) {
                let target = rel
                    .target_part(WORKBOOK)
                    .ok_or("External worksheet target")?;
                if remove {
                    removed.push((rel.id.clone(), target));
                    workbook.detach(sheet);
                } else {
                    worksheets.push(target);
                }
            } else if remove || (options.remove_hidden_rows_cols && relation.is_none()) {
                return Err("A sheet has no supported worksheet relationship".into());
            }
        }
    }

    for (id, target) in removed {
        if worksheets.contains(&target) || !package.contains(&target) {
            return Err("A hidden worksheet has a missing or shared target".into());
        }
        reject_sheet_dependencies(package, &target)?;
        let rels = relationships_part(&target);
        if package.contains(&rels) {
            package.remove(&rels);
            package
                .remove_override(&rels)
                .map_err(|error| error.to_string())?;
        }
        package.remove(&target);
        package
            .remove_override(&target)
            .map_err(|error| error.to_string())?;
        package
            .remove_relationship(WORKBOOK, &id)
            .map_err(|error| error.to_string())?;
        result.removed_hidden_sheets += 1;
    }

    if options.remove_hidden_rows_cols {
        for target in &worksheets {
            let sheet = package.xml_mut(target).map_err(|error| error.to_string())?;
            let (rows, columns) = remove_hidden_cells(sheet)?;
            if rows != 0 || columns != 0 {
                reject_sheet_dependencies(package, target)?;
            }
            result.removed_hidden_rows += rows;
            result.removed_hidden_cols += columns;
        }
    }
    if result.removed_hidden_sheets + result.removed_hidden_rows + result.removed_hidden_cols != 0 {
        let mut tables = relationships
            .iter()
            .filter(|rel| has_kind(rel, "sharedStrings"));
        let table = match tables.next() {
            Some(rel) => Some(
                rel.target_part(WORKBOOK)
                    .ok_or("Invalid shared strings target")?,
            ),
            None => package
                .contains("xl/sharedStrings.xml")
                .then(|| "xl/sharedStrings.xml".to_string()),
        };
        if tables.next().is_some() {
            return Err("Multiple shared strings tables are unsupported".into());
        }
        if let Some(table) = table {
            prune_shared_strings(package, &worksheets, &table)?;
        }
    }
    Ok(())
}

fn has_kind(relationship: &Relationship, kind: &str) -> bool {
    relationship
        .kind
        .rsplit_once('/')
        .is_some_and(|(namespace, name)| {
            matches!(namespace, REL_NS | STRICT_REL_NS) && name == kind
        })
}

fn reject_sheet_dependencies(package: &Package, name: &str) -> Result<(), String> {
    if !package
        .relationships(name)
        .map_err(|error| error.to_string())?
        .is_empty()
    {
        return Err(format!(
            "Cannot safely remove hidden data from {name} with linked parts"
        ));
    }
    Ok(())
}

fn hidden(sheet: &Document, node: NodeId) -> bool {
    matches!(sheet.attr(node, "hidden"), Some("1" | "true"))
}

fn remove_hidden_cells(sheet: &mut Document) -> Result<(usize, usize), String> {
    let root = sheet.root_element().ok_or("Missing worksheet root")?;
    let columns: Vec<_> = sheet
        .children_named(root, "cols")
        .flat_map(|cols| sheet.children_named(cols, "col"))
        .filter(|&col| hidden(sheet, col))
        .collect();
    let mut hidden_columns = vec![false; crate::xlsx::MAX_COLUMNS as usize];
    for &col in &columns {
        let bounds = |name| {
            sheet
                .attr(col, name)
                .and_then(|value| value.parse::<usize>().ok())
        };
        let start = bounds("min").ok_or("Missing start of hidden columns")?;
        let end = bounds("max").ok_or("Missing end of hidden columns")?;
        if start == 0 || start > end || end > hidden_columns.len() {
            return Err("Invalid hidden column range".into());
        }
        hidden_columns[start - 1..end].fill(true);
        sheet.detach(col);
    }
    let Some(data) = sheet.child(root, "sheetData") else {
        return Ok((0, columns.len()));
    };
    let rows: Vec<_> = sheet.children_named(data, "row").collect();
    let mut removed_rows = 0;
    for row in rows {
        if hidden(sheet, row) {
            sheet.detach(row);
            removed_rows += 1;
        } else if !columns.is_empty() {
            let cells: Vec<_> = sheet.children_named(row, "c").collect();
            for cell in cells {
                let (column, _) = sheet
                    .attr(cell, "r")
                    .and_then(crate::xlsx::cell_ref)
                    .ok_or("Could not locate a cell while removing hidden columns")?;
                if hidden_columns[column as usize] {
                    sheet.detach(cell);
                }
            }
        }
    }
    // A cols element requires at least one column definition.
    let empty_columns: Vec<_> = sheet
        .children_named(root, "cols")
        .filter(|&cols| sheet.child(cols, "col").is_none())
        .collect();
    for cols in empty_columns {
        sheet.detach(cols);
    }
    Ok((removed_rows, columns.len()))
}

fn shared_string_values(sheet: &Document) -> Result<Vec<(NodeId, usize)>, String> {
    let root = sheet.root_element().ok_or("Missing worksheet root")?;
    let Some(data) = sheet.child(root, "sheetData") else {
        return Ok(Vec::new());
    };
    sheet
        .children_named(data, "row")
        .flat_map(|row| sheet.children_named(row, "c"))
        .filter(|&cell| sheet.attr(cell, "t") == Some("s"))
        .map(|cell| {
            let value = sheet
                .child(cell, "v")
                .ok_or("Missing shared string index")?;
            let index = sheet
                .text(value)
                .trim()
                .parse()
                .map_err(|_| "Invalid shared string index")?;
            Ok((value, index))
        })
        .collect()
}

fn prune_shared_strings(
    package: &mut Package,
    worksheets: &[String],
    table: &str,
) -> Result<(), String> {
    let strings = package.xml(table).map_err(|error| error.to_string())?;
    let root = strings
        .root_element()
        .ok_or("Missing shared strings root")?;
    let entries: Vec<_> = strings.children_named(root, "si").collect();
    let mut used = vec![false; entries.len()];
    for name in worksheets {
        let sheet = package.xml(name).map_err(|error| error.to_string())?;
        for (_, index) in shared_string_values(&sheet)? {
            *used
                .get_mut(index)
                .ok_or("Shared string index is outside the table")? = true;
        }
    }
    let strings = package.xml_mut(table).map_err(|error| error.to_string())?;
    let mut retained = 0;
    let mut new_indices = vec![0; entries.len()];
    for (index, entry) in entries.into_iter().enumerate() {
        if used[index] {
            new_indices[index] = retained;
            retained += 1;
        } else {
            strings.detach(entry);
        }
    }
    strings.remove_attr(root, "count");
    strings.remove_attr(root, "uniqueCount");

    for name in worksheets {
        let sheet = package.xml_mut(name).map_err(|error| error.to_string())?;
        for (value, index) in shared_string_values(sheet)? {
            if new_indices[index] != index {
                sheet.set_text(value, &new_indices[index].to_string());
            }
        }
    }
    Ok(())
}
