// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::BTreeMap;
use std::sync::Arc;
use ibis_pdf::{CosObj, PdfContainer};
use serde_json::{Map, Value};
use crate::{Error, okf};
use super::*;
use super::eval::{
    extract_obsidian_folder_hints, file_stem_title, json_scalar_to_string,
    normalize_obsidian_key, parse_filter_op, relative_target_ref, string_list, yaml_quote,
};

// ---------------------------------------------------------------------------
// Parsers & serializers (OKF *.base.md, Obsidian .base, *.meta.md, crosswalk)
// ---------------------------------------------------------------------------

/// Parse an OKF `type: base-view` Markdown file (`*.base.md`).
pub fn parse_base_view_markdown(path: &str, text: &str) -> Result<Option<BaseViewSpec>, Error> {
    let Some(fm) = okf::frontmatter_map(text)? else {
        return Ok(None);
    };
    let is_base = fm
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.eq_ignore_ascii_case("base-view"));
    if !is_base {
        return Ok(None);
    }

    let title = fm
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| file_stem_title(path));

    let mut source = BaseSourceSpec::default();
    if let Some(src) = fm.get("source").and_then(Value::as_object) {
        source.folders = string_list(src.get("folders"));
        source.kinds = string_list(src.get("kinds"))
            .iter()
            .filter_map(|k| BaseObjectKind::parse_str(k))
            .collect();
        source.doc_types = string_list(src.get("doc_types"));
        source.include_sidecars = src
            .get("include_sidecars")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    }

    let mut columns = Vec::new();
    if let Some(cols) = fm.get("columns").and_then(Value::as_array) {
        for item in cols {
            match item {
                Value::String(k) if !k.trim().is_empty() => columns.push(BaseColumnSpec {
                    key: normalize_key(k),
                    label: None,
                }),
                Value::Object(obj) => {
                    if let Some(k) = obj.get("key").and_then(Value::as_str) {
                        if !k.trim().is_empty() {
                            columns.push(BaseColumnSpec {
                                key: normalize_key(k),
                                label: obj
                                    .get("label")
                                    .and_then(Value::as_str)
                                    .map(|s| s.trim().to_owned()),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let mut filters = Vec::new();
    if let Some(items) = fm.get("filters").and_then(Value::as_array) {
        for item in items {
            if let Some(obj) = item.as_object() {
                let Some(key) = obj.get("key").and_then(Value::as_str) else {
                    continue;
                };
                let op = obj
                    .get("op")
                    .and_then(Value::as_str)
                    .and_then(parse_filter_op)
                    .unwrap_or(BaseFilterOp::Eq);
                let value = obj.get("value").and_then(json_scalar_to_string);
                filters.push(BaseFilter {
                    key: normalize_key(key),
                    op,
                    value,
                });
            }
        }
    }

    let mut sort = Vec::new();
    if let Some(items) = fm.get("sort").and_then(Value::as_array) {
        for item in items {
            if let Some(obj) = item.as_object() {
                let Some(key) = obj.get("key").and_then(Value::as_str) else {
                    continue;
                };
                let dir = match obj
                    .get("dir")
                    .and_then(Value::as_str)
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    Some("desc" | "descending") => SortDirection::Desc,
                    _ => SortDirection::Asc,
                };
                sort.push(BaseSortSpec {
                    key: normalize_key(key),
                    dir,
                });
            }
        }
    }

    let layout = fm
        .get("layout")
        .or_else(|| fm.get("view"))
        .and_then(Value::as_str)
        .and_then(BaseViewLayout::parse_str)
        .unwrap_or_default();
    let group_by = fm
        .get("group_by")
        .and_then(Value::as_str)
        .map(normalize_key)
        .filter(|s| !s.is_empty());

    Ok(Some(BaseViewSpec {
        path: path.to_owned(),
        title,
        layout,
        group_by,
        source,
        columns,
        filters,
        sort,
    }))
}

/// Parse an Obsidian Bases `.base` YAML file (common subset: `views[].order`, `properties`, `filters`).
pub fn parse_obsidian_base_yaml(path: &str, text: &str) -> Result<BaseViewSpec, Error> {
    let root: Map<String, Value> =
        serde_saphyr::from_str(text).map_err(|err| Error::new(err.to_string()))?;

    let mut title = file_stem_title(path);
    let mut layout = BaseViewLayout::Table;
    let mut group_by = None;
    let mut columns = Vec::new();
    let mut sort = Vec::new();
    let mut labels: BTreeMap<String, String> = BTreeMap::new();

    if let Some(props) = root.get("properties").and_then(Value::as_object) {
        for (raw_key, val) in props {
            if let Some(display) = val
                .as_object()
                .and_then(|o| o.get("displayName"))
                .and_then(Value::as_str)
            {
                labels.insert(normalize_obsidian_key(raw_key), display.trim().to_owned());
            }
        }
    }

    if let Some(first_view) = root
        .get("views")
        .and_then(Value::as_array)
        .and_then(|v| v.first())
        .and_then(Value::as_object)
    {
        if let Some(name) = first_view.get("name").and_then(Value::as_str) {
            if !name.trim().is_empty() {
                title = name.trim().to_owned();
            }
        }
        if let Some(view_type) = first_view.get("type").and_then(Value::as_str) {
            if let Some(parsed) = BaseViewLayout::parse_str(view_type) {
                layout = parsed;
            }
        }
        if let Some(gb) = first_view
            .get("groupBy")
            .or_else(|| first_view.get("group_by"))
            .and_then(|v| {
                v.as_str()
                    .or_else(|| v.as_object().and_then(|o| o.get("property")).and_then(Value::as_str))
            })
        {
            let norm = normalize_obsidian_key(gb);
            if !norm.is_empty() {
                group_by = Some(norm);
            }
        }
        if let Some(order) = first_view.get("order").and_then(Value::as_array) {
            for item in order {
                if let Some(raw_key) = item.as_str() {
                    let key = normalize_obsidian_key(raw_key);
                    if !key.is_empty() {
                        columns.push(BaseColumnSpec {
                            label: labels.get(&key).cloned(),
                            key,
                        });
                    }
                }
            }
        }
        if let Some(sorts) = first_view.get("sort").and_then(Value::as_array) {
            for item in sorts {
                if let Some(obj) = item.as_object() {
                    if let Some(prop) = obj
                        .get("property")
                        .or_else(|| obj.get("column"))
                        .and_then(Value::as_str)
                    {
                        let dir = match obj
                            .get("direction")
                            .and_then(Value::as_str)
                            .map(str::to_ascii_lowercase)
                            .as_deref()
                        {
                            Some("desc") => SortDirection::Desc,
                            _ => SortDirection::Asc,
                        };
                        sort.push(BaseSortSpec {
                            key: normalize_obsidian_key(prop),
                            dir,
                        });
                    }
                }
            }
        }
    }

    let mut source = BaseSourceSpec::default();
    if let Some(filters_val) = root.get("filters") {
        extract_obsidian_folder_hints(filters_val, &mut source.folders);
    }

    Ok(BaseViewSpec {
        path: path.to_owned(),
        title,
        layout,
        group_by,
        source,
        columns,
        filters: Vec::new(),
        sort,
    })
}

/// Render a [`BaseViewSpec`] as OKF v0.3 `*.base.md`.
pub fn render_base_view_markdown(spec: &BaseViewSpec) -> String {
    let mut out = String::from("---\ntype: base-view\n");
    out.push_str(&format!("title: {}\n", yaml_quote(&spec.title)));
    if spec.layout != BaseViewLayout::Table {
        out.push_str(&format!("layout: {}\n", yaml_quote(spec.layout.as_str())));
    }
    if let Some(gb) = spec.group_by.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(&format!("group_by: {}\n", yaml_quote(gb)));
    }
    if !spec.source.folders.is_empty()
        || !spec.source.kinds.is_empty()
        || !spec.source.doc_types.is_empty()
    {
        out.push_str("source:\n");
        if !spec.source.folders.is_empty() {
            out.push_str(&format!(
                "  folders: [{}]\n",
                spec.source
                    .folders
                    .iter()
                    .map(|f| yaml_quote(f))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !spec.source.kinds.is_empty() {
            out.push_str(&format!(
                "  kinds: [{}]\n",
                spec.source
                    .kinds
                    .iter()
                    .map(|k| yaml_quote(k.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !spec.source.doc_types.is_empty() {
            out.push_str(&format!(
                "  doc_types: [{}]\n",
                spec.source
                    .doc_types
                    .iter()
                    .map(|d| yaml_quote(d))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    if !spec.columns.is_empty() {
        out.push_str("columns:\n");
        for col in &spec.columns {
            out.push_str(&format!("  - key: {}\n", yaml_quote(&col.key)));
            if let Some(label) = &col.label {
                out.push_str(&format!("    label: {}\n", yaml_quote(label)));
            }
        }
    }
    if !spec.sort.is_empty() {
        out.push_str("sort:\n");
        for s in &spec.sort {
            let dir = match s.dir {
                SortDirection::Asc => "asc",
                SortDirection::Desc => "desc",
            };
            out.push_str(&format!("  - key: {}\n    dir: {dir}\n", yaml_quote(&s.key)));
        }
    }
    out.push_str("---\n");
    out
}

/// Parse a sidecar metadata note (`type: file-meta` or `*.meta.md`).
pub fn parse_file_meta_sidecar(
    sidecar_path: &str,
    text: &str,
) -> Result<Option<FileMetaSidecar>, Error> {
    let Some(fm) = okf::frontmatter_map(text)? else {
        return Ok(None);
    };
    let is_meta_type = fm
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.eq_ignore_ascii_case("file-meta"));
    if !is_meta_type && !is_sidecar_meta_path(sidecar_path) {
        return Ok(None);
    }

    let target_path = if let Some(raw_target) = fm.get("target").and_then(Value::as_str) {
        okf::resolve(sidecar_path, raw_target)
            .map(|(resolved, _)| resolved)
            .unwrap_or_else(|| raw_target.trim_start_matches("./").to_owned())
    } else if let Some(stripped) = sidecar_path.strip_suffix(".meta.md") {
        stripped.to_owned()
    } else {
        return Ok(None);
    };

    let target_sha256 = fm
        .get("target_sha256")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let title = fm
        .get("title")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let tags = okf::tags(fm.get("tags"))
        .unwrap_or_default()
        .into_iter()
        .map(|t| t.trim_start_matches('#').trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect();

    let mut properties = BTreeMap::new();
    for (k, v) in &fm {
        let norm = normalize_key(k);
        if matches!(norm.as_str(), "type" | "target" | "target_sha256" | "tags") {
            continue;
        }
        if let Some(prop_val) = PropertyValue::from_json(v) {
            properties.insert(norm, prop_val);
        }
    }

    Ok(Some(FileMetaSidecar {
        sidecar_path: sidecar_path.to_owned(),
        target_path,
        target_sha256,
        title,
        tags,
        properties,
    }))
}

/// Serialize a [`FileMetaSidecar`] into an OKF Markdown note, preserving any existing Markdown body.
pub fn render_file_meta_sidecar(sidecar: &FileMetaSidecar, existing_markdown: Option<&str>) -> String {
    let body = existing_markdown
        .and_then(|src| {
            let after = src.strip_prefix("---\n").or_else(|| src.strip_prefix("---\r\n"))?;
            let mut offset = 0usize;
            for line in after.split_inclusive('\n') {
                if line.trim_end_matches(['\r', '\n']) == "---" {
                    return Some(&after[offset + line.len()..]);
                }
                offset += line.len();
            }
            None
        })
        .unwrap_or("\n");

    let target_ref = relative_target_ref(&sidecar.sidecar_path, &sidecar.target_path);
    let mut out = String::from("---\ntype: file-meta\n");
    out.push_str(&format!("target: {}\n", yaml_quote(&target_ref)));
    if let Some(sha) = &sidecar.target_sha256 {
        out.push_str(&format!("target_sha256: {}\n", yaml_quote(sha)));
    }
    if let Some(title) = &sidecar.title {
        out.push_str(&format!("title: {}\n", yaml_quote(title)));
    }
    for (key, val) in &sidecar.properties {
        if key == "title" {
            continue;
        }
        match val {
            PropertyValue::Text(s) => out.push_str(&format!("{key}: {}\n", yaml_quote(s))),
            PropertyValue::Number(n) => {
                if n.fract().abs() < 1e-9 {
                    out.push_str(&format!("{key}: {}\n", *n as i64));
                } else {
                    out.push_str(&format!("{key}: {n}\n"));
                }
            }
            PropertyValue::Bool(b) => out.push_str(&format!("{key}: {b}\n")),
            PropertyValue::List(items) => {
                out.push_str(&format!("{key}:\n"));
                for item in items {
                    out.push_str(&format!("  - {}\n", yaml_quote(item)));
                }
            }
        }
    }
    if !sidecar.tags.is_empty() {
        out.push_str("tags:\n");
        for tag in &sidecar.tags {
            out.push_str(&format!("  - {}\n", yaml_quote(tag)));
        }
    }
    out.push_str("---\n");
    out.push_str(body.trim_start_matches('\n'));
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Parse an OKF `type: ontology-crosswalk` note.
pub fn parse_property_crosswalk(
    path: &str,
    text: &str,
) -> Result<Option<PropertyCrosswalk>, Error> {
    let Some(fm) = okf::frontmatter_map(text)? else {
        return Ok(None);
    };
    let is_cw = fm
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.eq_ignore_ascii_case("ontology-crosswalk"));
    if !is_cw {
        return Ok(None);
    }

    let title = fm
        .get("title")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| file_stem_title(path));

    let mut properties = BTreeMap::new();
    if let Some(props) = fm.get("properties").and_then(Value::as_object) {
        for (raw_key, val) in props {
            let norm = normalize_key(raw_key);
            if norm.is_empty() {
                continue;
            }
            let mut def = CrosswalkPropertyDef::default();
            if let Some(obj) = val.as_object() {
                def.label = obj
                    .get("label")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_owned());
                def.value_type = obj
                    .get("value_type")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_owned());
                def.aliases = string_list(obj.get("aliases"))
                    .into_iter()
                    .map(|a| normalize_key(&a))
                    .filter(|a| !a.is_empty())
                    .collect();
                def.options = string_list(obj.get("options"));
            }
            properties.insert(norm, def);
        }
    }

    Ok(Some(PropertyCrosswalk {
        path: path.to_owned(),
        title,
        properties,
    }))
}

// ---------------------------------------------------------------------------
// Lightweight multi-format metadata extractors (Stage 1, WASM-safe)
// ---------------------------------------------------------------------------

/// Extract Frontmatter `type`, `title`, `tags`, and arbitrary scalar/list properties from Markdown.
pub fn extract_markdown_frontmatter_props(
    text: &str,
) -> (
    Option<String>,
    Option<String>,
    Vec<String>,
    BTreeMap<String, PropertyValue>,
) {
    let Ok(Some(fm)) = okf::frontmatter_map(text) else {
        return (None, None, Vec::new(), BTreeMap::new());
    };
    let doc_type = fm
        .get("type")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let title = fm
        .get("title")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let tags = okf::tags(fm.get("tags"))
        .unwrap_or_default()
        .into_iter()
        .map(|t| t.trim_start_matches('#').trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect();

    let mut props = BTreeMap::new();
    for (k, v) in &fm {
        let norm = normalize_key(k);
        if matches!(norm.as_str(), "type" | "tags") {
            continue;
        }
        if let Some(pv) = PropertyValue::from_json(v) {
            props.insert(norm, pv);
        }
    }
    (doc_type, title, tags, props)
}

/// Extract lightweight metadata from a PDF byte slice (`page_count`, `title`, `author`, `subject`).
pub fn extract_pdf_lightweight_meta(bytes: &[u8]) -> BTreeMap<String, PropertyValue> {
    let mut out = BTreeMap::new();
    let Ok(mut container) = PdfContainer::from_bytes(Arc::<[u8]>::from(bytes)) else {
        return out;
    };
    if let Ok((_, catalog)) = container.catalog() {
        if let Some(pages_obj) = catalog.get(b"Pages").cloned() {
            if let Ok(CosObj::Dict(pages_dict)) = container.deref(&pages_obj) {
                if let Some(CosObj::Int(count)) = pages_dict.get(b"Count") {
                    if *count >= 0 {
                        out.insert("page_count".into(), PropertyValue::Number(*count as f64));
                    }
                }
            }
        }
    }

    let info_obj = container
        .revisions()
        .last()
        .and_then(|rev| rev.trailer.get(b"Info").cloned());
    if let Some(info_ref) = info_obj {
        if let Ok(CosObj::Dict(info)) = container.deref(&info_ref) {
            for (pdf_key, prop_key) in [
                (&b"Title"[..], "title"),
                (&b"Author"[..], "author"),
                (&b"Subject"[..], "subject"),
            ] {
                if let Some(CosObj::Str(s)) = info.get(pdf_key) {
                    let decoded = s.to_text_lossy();
                    let trimmed = decoded.trim();
                    if !trimmed.is_empty() {
                        out.insert(prop_key.into(), PropertyValue::Text(trimmed.to_owned()));
                    }
                }
            }
        }
    }
    out
}

/// Extract lightweight metadata from an OOXML container (`.xlsx` / `.docx` / `.pptx`).
pub fn extract_ooxml_lightweight_meta(
    bytes: &[u8],
    kind: BaseObjectKind,
) -> BTreeMap<String, PropertyValue> {
    let mut out = BTreeMap::new();
    let Ok(archive) = ibis_ooxml::zip::Archive::new(Arc::<[u8]>::from(bytes)) else {
        return out;
    };

    if let Some(entry) = archive
        .entries()
        .iter()
        .find(|e| e.name.eq_ignore_ascii_case("docProps/core.xml"))
    {
        if let Ok(xml_bytes) = archive.read(entry) {
            if let Ok(xml_str) = std::str::from_utf8(&xml_bytes) {
                if let Ok(doc) = roxmltree::Document::parse(xml_str) {
                    for node in doc.descendants().filter(|n| n.is_element()) {
                        let Some(text) = node.text().map(str::trim).filter(|s| !s.is_empty()) else {
                            continue;
                        };
                        match node.tag_name().name() {
                            "title" => {
                                out.insert("title".into(), PropertyValue::Text(text.to_owned()));
                            }
                            "creator" => {
                                out.insert("author".into(), PropertyValue::Text(text.to_owned()));
                            }
                            "subject" => {
                                out.insert("subject".into(), PropertyValue::Text(text.to_owned()));
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    if kind == BaseObjectKind::Xlsx {
        if let Some(entry) = archive
            .entries()
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case("xl/workbook.xml"))
        {
            if let Ok(xml_bytes) = archive.read(entry) {
                if let Ok(xml_str) = std::str::from_utf8(&xml_bytes) {
                    if let Ok(doc) = roxmltree::Document::parse(xml_str) {
                        let sheets: Vec<String> = doc
                            .descendants()
                            .filter(|n| n.is_element() && n.tag_name().name() == "sheet")
                            .filter_map(|n| n.attribute("name").map(str::to_owned))
                            .collect();
                        if !sheets.is_empty() {
                            out.insert(
                                "sheet_count".into(),
                                PropertyValue::Number(sheets.len() as f64),
                            );
                            out.insert("sheets".into(), PropertyValue::List(sheets));
                        }
                    }
                }
            }
        }
    }
    out
}

/// Extract lightweight header and row-count metadata from a CSV/TSV byte slice.
pub fn extract_csv_lightweight_meta(bytes: &[u8]) -> BTreeMap<String, PropertyValue> {
    let mut out = BTreeMap::new();
    if bytes.is_empty() {
        return out;
    }
    let decoded = match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => encoding_rs::SHIFT_JIS.decode(bytes).0.into_owned(),
    };
    let mut lines = decoded
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let Some(header_line) = lines.next() else {
        return out;
    };
    let header_line = header_line.trim_start_matches('\u{feff}');
    let delimiter = if header_line.contains('\t') && !header_line.contains(',') {
        '\t'
    } else {
        ','
    };
    let cols: Vec<String> = header_line
        .split(delimiter)
        .map(|s| s.trim().trim_matches('"').to_owned())
        .filter(|s| !s.is_empty())
        .take(32)
        .collect();
    if !cols.is_empty() {
        out.insert("column_count".into(), PropertyValue::Number(cols.len() as f64));
        out.insert("columns".into(), PropertyValue::List(cols));
    }
    let data_rows = lines.count();
    out.insert("row_count_est".into(), PropertyValue::Number(data_rows as f64));
    out
}

/// In-memory indexed Vault ontology produced by [`index_in_memory_vault_files`]
/// (100% pure Rust / WASM-compatible for browser & zero-install sample Vaults).
#[derive(Clone, Debug, Default)]
pub struct InMemoryVaultOntology {
    pub objects: Vec<VaultObjectRecord>,
    pub views: Vec<BaseViewSpec>,
    pub crosswalk: Option<PropertyCrosswalk>,
    pub actions: Vec<OntologyActionSpec>,
}

/// Index a collection of `(relative_path, bytes)` files purely in memory into
/// [`VaultObjectRecord`]s, [`BaseViewSpec`]s, merged [`PropertyCrosswalk`], and
/// [`OntologyActionSpec`]s.
pub fn index_in_memory_vault_files(files: &[(&str, &[u8])]) -> InMemoryVaultOntology {
    struct RawEntry {
        relative: String,
        kind: BaseObjectKind,
        doc_type: Option<String>,
        title: Option<String>,
        tags: Vec<String>,
        props: BTreeMap<String, PropertyValue>,
        size_bytes: u64,
    }

    let mut raw_items = Vec::new();
    let mut sidecars: BTreeMap<String, FileMetaSidecar> = BTreeMap::new();
    let mut views: Vec<BaseViewSpec> = Vec::new();
    let mut merged_cw: Option<PropertyCrosswalk> = None;
    let mut actions: Vec<OntologyActionSpec> = Vec::new();

    for &(raw_rel, bytes) in files {
        let relative = raw_rel.replace('\\', "/").trim_start_matches('/').to_owned();
        if relative.is_empty() {
            continue;
        }
        let kind = BaseObjectKind::from_path(&relative);
        let ext = relative
            .rsplit('/')
            .next()
            .and_then(|n| n.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()))
            .unwrap_or_default();
        let size_bytes = bytes.len() as u64;
        let mut doc_type = None;
        let mut title = None;
        let mut tags = Vec::new();
        let mut props = BTreeMap::new();

        if matches!(ext.as_str(), "md" | "markdown") {
            if let Ok(content) = std::str::from_utf8(bytes) {
                let (dt, t, tg, pm) = extract_markdown_frontmatter_props(content);
                doc_type = dt;
                title = t;
                tags = tg;
                props = pm;

                if let Ok(Some(sc)) = parse_file_meta_sidecar(&relative, content) {
                    sidecars.insert(sc.target_path.clone(), sc);
                }
                if let Ok(Some(bv)) = parse_base_view_markdown(&relative, content) {
                    views.push(bv);
                }
                if let Ok(Some(cw)) = parse_property_crosswalk(&relative, content) {
                    match &mut merged_cw {
                        Some(existing) => existing.merge(&cw),
                        None => merged_cw = Some(cw),
                    }
                }
                if let Ok(Some(act)) = parse_ontology_action_markdown(&relative, content) {
                    actions.push(act);
                }
            }
        } else if ext == "base" {
            if let Ok(content) = std::str::from_utf8(bytes) {
                if let Ok(bv) = parse_obsidian_base_yaml(&relative, content) {
                    title = Some(bv.title.clone());
                    doc_type = Some("base-view".to_owned());
                    views.push(bv);
                }
            }
        } else {
            match kind {
                BaseObjectKind::Pdf => {
                    props = extract_pdf_lightweight_meta(bytes);
                    if let Some(PropertyValue::Text(t)) = props.get("title") {
                        title = Some(t.clone());
                    }
                }
                BaseObjectKind::Xlsx | BaseObjectKind::Docx | BaseObjectKind::Pptx
                    if matches!(ext.as_str(), "xlsx" | "xlsm" | "docx" | "pptx") =>
                {
                    props = extract_ooxml_lightweight_meta(bytes, kind);
                    if let Some(PropertyValue::Text(t)) = props.get("title") {
                        title = Some(t.clone());
                    }
                }
                BaseObjectKind::Csv => {
                    props = extract_csv_lightweight_meta(bytes);
                }
                _ => {}
            }
        }

        raw_items.push(RawEntry {
            relative,
            kind,
            doc_type,
            title,
            tags,
            props,
            size_bytes,
        });
    }

    views.sort_by(|a, b| a.title.cmp(&b.title).then_with(|| a.path.cmp(&b.path)));
    actions.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.path.cmp(&b.path)));

    let mut objects = Vec::with_capacity(raw_items.len());
    for item in raw_items {
        let fallback_title = item
            .relative
            .rsplit('/')
            .next()
            .unwrap_or(&item.relative)
            .to_owned();
        let mut tags_set: std::collections::BTreeSet<String> = item.tags.into_iter().collect();
        let mut rec = VaultObjectRecord {
            path: item.relative.clone(),
            title: item.title.unwrap_or(fallback_title),
            kind: item.kind,
            doc_type: item.doc_type,
            sidecar_path: None,
            size_bytes: item.size_bytes,
            modified_epoch: 0,
            tags: Vec::new(),
            properties: BTreeMap::new(),
        };
        let layer = if item.kind == BaseObjectKind::Markdown {
            PropertySourceLayer::Frontmatter
        } else {
            PropertySourceLayer::DocumentMeta
        };
        for (k, v) in item.props {
            rec.insert_property(k, v, layer);
        }
        if let Some(sc) = sidecars.get(&item.relative) {
            rec.sidecar_path = Some(sc.sidecar_path.clone());
            if let Some(t) = &sc.title {
                rec.title = t.clone();
            }
            for t in &sc.tags {
                tags_set.insert(t.clone());
            }
            for (k, v) in &sc.properties {
                rec.insert_property(k.clone(), v.clone(), PropertySourceLayer::Sidecar);
            }
        }
        rec.tags = tags_set.into_iter().collect();
        objects.push(rec);
    }

    InMemoryVaultOntology {
        objects,
        views,
        crosswalk: merged_cw,
        actions,
    }
}

/// Bundled synthetic Research Vault files (`docs/samples/research-vault/`) for zero-install
/// Web / Desktop try-it-now Live Base View demos.
pub fn bundled_research_sample_vault_files() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "research.base.md",
            include_str!("../../../../docs/samples/research-vault/research.base.md"),
        ),
        (
            "ontology-crosswalk.md",
            include_str!("../../../../docs/samples/research-vault/ontology-crosswalk.md"),
        ),
        (
            "notes/ontology-survey.md",
            include_str!("../../../../docs/samples/research-vault/notes/ontology-survey.md"),
        ),
        (
            "notes/enterprise-adoption.md",
            include_str!("../../../../docs/samples/research-vault/notes/enterprise-adoption.md"),
        ),
        (
            "benchmarks.csv",
            include_str!("../../../../docs/samples/research-vault/benchmarks.csv"),
        ),
        (
            "benchmarks.csv.meta.md",
            include_str!("../../../../docs/samples/research-vault/benchmarks.csv.meta.md"),
        ),
        (
            "actions/generate-briefing-deck.md",
            include_str!(
                "../../../../docs/samples/research-vault/actions/generate-briefing-deck.md"
            ),
        ),
    ]
}

