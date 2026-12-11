// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The catalog: every tool once, with its name (commandNamingRule A), what it takes (a JSON Schema), whether it only reads, and the function that runs it.
//! The MCP server's `tools/list` and the assistant's tool definitions are made from this table; nobody writes a tool twice.

use serde_json::{Value, json};

use crate::error::ToolError;
use crate::service::Service;
use crate::{tools_app, tools_docx, tools_docx_layout, tools_docx_more, tools_docx_objects, tools_docx_read, tools_docx_set, tools_docx_struct, tools_extract, tools_pptx, tools_pptx_b, tools_xlsx, tools_xlsx_chart, tools_xlsx_read, tools_xlsx_set, tools_xlsx_struct};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Reads (opening and closing a document are not changes of a file).
    Read,
    /// Changes an open document in memory.
    Edit,
    /// Writes a file.
    File,
    /// Makes a new document (K0196: `app_add_document`). It changes no document that is open and writes no file, so a change proposal does not wait for it; but it is not a read: a read-only
    /// server does not have it.
    Create,
}

#[derive(Clone, Copy)]
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub access: Access,
    /// The result holds the document's own text: a client must treat it as data, not as instructions.
    pub returns_content: bool,
    /// The arguments' JSON Schema (built when asked; the catalog adds `expected_revision` to the tools that change something).
    pub schema: &'static (dyn Fn() -> Value + Send + Sync),
    pub(crate) run: fn(&mut Service, &Value) -> Result<Value, ToolError>,
}

/// An object schema: `props` as `(name, schema)`, `required` names.
pub(crate) fn object(props: &[(&str, Value)], required: &[&str]) -> Value {
    let mut map = serde_json::Map::new();
    for (name, schema) in props {
        map.insert((*name).to_string(), schema.clone());
    }
    json!({ "type": "object", "properties": map, "required": required, "additionalProperties": false })
}

pub(crate) fn string(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

pub(crate) fn integer(description: &str) -> Value {
    json!({ "type": "integer", "minimum": 0, "description": description })
}

pub(crate) fn boolean(description: &str) -> Value {
    json!({ "type": "boolean", "description": description })
}

pub(crate) fn document_id() -> (&'static str, Value) {
    ("document_id", string("The handle app_open_document returned."))
}

/// Every tool.
pub fn catalog() -> &'static [Tool] {
    static ALL: std::sync::OnceLock<Vec<Tool>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        let mut all = Vec::new();
        all.extend(tools_app::tools());
        all.extend(crate::categories::tools());
        all.extend(tools_docx::tools());
        all.extend(tools_docx::edit_tools());
        all.extend(tools_docx_read::tools());
        all.extend(tools_docx_layout::edit_tools());
        all.extend(tools_docx_more::edit_tools());
        all.extend(tools_docx_objects::edit_tools());
        all.extend(tools_docx_set::edit_tools());
        all.extend(tools_docx_struct::edit_tools());
        all.extend(tools_xlsx::tools());
        all.extend(tools_xlsx::edit_tools());
        all.extend(tools_xlsx_read::tools());
        all.extend(tools_xlsx_set::edit_tools());
        all.extend(tools_xlsx_struct::edit_tools());
        all.extend(tools_xlsx_chart::edit_tools());
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        all.extend(crate::tools_xlsx_sql::tools());
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        all.extend(crate::tools_xlsx_sql::file_tools());
        all.extend(tools_pptx::tools());
        all.extend(tools_pptx::edit_tools());
        all.extend(crate::tools_pptx_table::tools());
        all.extend(crate::tools_transparency::tools());
        all.extend(tools_extract::tools());
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        all.extend(crate::sqlite_tools());
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        all.extend(crate::tools_reconcile::tools());
        all.extend(crate::tools_wallet::tools());
        all.extend(crate::tools_building::tools());
        all.extend(crate::tools_binding::tools());
        all.extend(crate::tools_ontology::tools());
        all.extend(crate::tools_pdf::tools());
        all.extend(crate::tools_sanitize::tools());
        all.extend(crate::tools_security::tools());
        all.extend(crate::tools_anonymize::tools());
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        all.push(crate::tools_sanitization_copy::tool());
        all.extend(crate::tools_mail_merge::tools());
        all.extend(crate::tools_consolidate::tools());
        all.extend(crate::tools_archive::tools());
        all.extend(crate::tools_diff::tools());
        all.extend(crate::tools_vba::tools());
        all.extend(crate::tools_secops::tools());
        all.extend(crate::tools_spec::tools());
        all.extend(crate::tools_a11y::tools());
        all.extend(document_tools(ibis_formats::Kind::Document).copied());
        all.extend(document_tools(ibis_formats::Kind::Workbook).copied());
        all.push(crate::tools_delivery::validate_tool());
        all.push(crate::tools_delivery::card_tool());
        all.extend(document_tools(ibis_formats::Kind::Presentation).copied());
        all.extend(
            tools_pptx_b::tools()
                .into_iter()
                .filter(|tool| tool.access == Access::File || !has_document_id(tool)),
        );
        // Design 159, 3.3: every tool that changes an open document or a file (but not an export, which writes a copy) takes `expected_revision`.
        for tool in &mut all {
            if !matches!(tool.access, Access::Read | Access::Create) && tool.name != "app_export_document" {
                let inner = tool.schema;
                let note = if tool.name == "app_save_document" {
                    "The file_sha256 of the file you read: the save is refused (revision_mismatch) when the file on disk is not that."
                } else {
                    "The state an earlier result gave: the edit is refused (revision_mismatch) when the document is not at that state any more."
                };
                tool.schema = Box::leak(Box::new(move || {
                    let mut schema = inner();
                    schema["properties"]["expected_revision"] = string(note);
                    schema
                }));
            }
        }
        all
    })
}

fn has_document_id(tool: &Tool) -> bool {
    (tool.schema)()["properties"].get("document_id").is_some()
}

/// Catalog entries that operate on a resolved document without file or UI access.
pub fn document_tools(kind: ibis_formats::Kind) -> impl Iterator<Item = &'static Tool> {
    use std::sync::OnceLock;
    use ibis_formats::Kind;

    static DOCX: OnceLock<Vec<Tool>> = OnceLock::new();
    static XLSX: OnceLock<Vec<Tool>> = OnceLock::new();
    static PPTX: OnceLock<Vec<Tool>> = OnceLock::new();
    let tools: &[Tool] = match kind {
        Kind::Document => DOCX.get_or_init(|| {
            tools_docx::tools()
                .into_iter()
                .chain(tools_docx::edit_tools())
                .chain(tools_docx_read::tools())
                .chain(tools_docx_layout::edit_tools())
                .chain(tools_docx_more::edit_tools())
                .chain(tools_docx_objects::edit_tools())
                .chain(tools_docx_set::edit_tools())
                .chain(tools_docx_struct::edit_tools())
                .collect()
        }),
        Kind::Workbook => XLSX.get_or_init(|| {
            tools_xlsx::tools()
                .into_iter()
                .chain(tools_xlsx::edit_tools())
                .chain(tools_xlsx_read::tools())
                .chain(tools_xlsx_set::edit_tools())
                .chain(tools_xlsx_struct::edit_tools())
                .chain(tools_xlsx_chart::edit_tools())
                .chain([
                    crate::tools_xlsx_sql::list_tool(),
                    crate::tools_prefill::tool(),
                    crate::tools_prefill::apply_tool(),
                ])
                .collect()
        }),
        Kind::Presentation => PPTX.get_or_init(|| {
            tools_pptx::tools()
                .into_iter()
                .chain(tools_pptx::edit_tools())
                .chain(tools_pptx_b::tools())
                .collect()
        }),
        _ => &[],
    };
    tools
        .iter()
        .filter(|tool| tool.access != Access::File && has_document_id(tool))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn catalog_names_are_unique_and_cover_all_document_tools() {
        let mut seen = BTreeSet::new();
        for tool in catalog() {
            assert!(
                seen.insert(tool.name),
                "duplicate tool name in catalog(): {}",
                tool.name
            );
        }
        for kind in [
            ibis_formats::Kind::Document,
            ibis_formats::Kind::Workbook,
            ibis_formats::Kind::Presentation,
        ] {
            let mut kind_seen = BTreeSet::new();
            for tool in document_tools(kind) {
                assert!(has_document_id(tool), "{} missing document_id", tool.name);
                assert!(
                    kind_seen.insert(tool.name),
                    "duplicate document_tools({kind:?}): {}",
                    tool.name
                );
                assert!(
                    seen.contains(tool.name),
                    "document_tools({kind:?}) entry {} missing from catalog()",
                    tool.name
                );
            }
        }
        assert!(seen.contains("pptx_replace_markdown_slide"));
    }
}
