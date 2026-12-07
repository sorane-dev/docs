// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Multi-format Live Base View and lightweight dynamic-ontology primitives.
//!
//! Pure Rust and WASM-compatible: parses OKF `type: base-view` (`*.base.md`),
//! Obsidian Bases (`.base` YAML subset), non-destructive sidecar metadata notes
//! (`*.meta.md` / `type: file-meta`), and dynamic property crosswalks
//! (`type: ontology-crosswalk`). Also provides lightweight metadata extractors
//! for PDF / OOXML / CSV, an in-memory filter/sort/summary evaluator, and an
//! Excel/Google-Sheets-compatible `.xlsx` exporter.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ibis_doc_model::CellValue;
use ibis_pdf::{CosObj, PdfContainer};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Error, SaveOptions, okf, workbook_assembly};

/// Logical file kind for a Vault object shown in a Base View.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BaseObjectKind {
    Markdown,
    Pdf,
    Xlsx,
    Docx,
    Pptx,
    Csv,
    Xml,
    Credential,
    Other,
}

impl BaseObjectKind {
    pub fn from_extension(ext: &str) -> Self {
        match ext.to_ascii_lowercase().as_str() {
            "md" | "markdown" => Self::Markdown,
            "pdf" => Self::Pdf,
            "xlsx" | "xlsm" | "xls" | "ods" => Self::Xlsx,
            "docx" | "doc" | "odt" | "jtd" => Self::Docx,
            "pptx" | "ppt" | "odp" => Self::Pptx,
            "csv" | "tsv" => Self::Csv,
            "xml" | "etax" | "xtx" => Self::Xml,
            "sd-jwt" | "mdoc" => Self::Credential,
            _ => Self::Other,
        }
    }

    pub fn from_path(path: &str) -> Self {
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".sd-jwt") {
            return Self::Credential;
        }
        let ext = path
            .rsplit('/')
            .next()
            .and_then(|name| name.rsplit_once('.').map(|(_, ext)| ext))
            .unwrap_or("");
        Self::from_extension(ext)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Pdf => "pdf",
            Self::Xlsx => "xlsx",
            Self::Docx => "docx",
            Self::Pptx => "pptx",
            Self::Csv => "csv",
            Self::Xml => "xml",
            Self::Credential => "credential",
            Self::Other => "other",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Markdown => "MD",
            Self::Pdf => "PDF",
            Self::Xlsx => "XLSX",
            Self::Docx => "DOCX",
            Self::Pptx => "PPTX",
            Self::Csv => "CSV",
            Self::Xml => "XML",
            Self::Credential => "VC",
            Self::Other => "FILE",
        }
    }

    pub fn parse_str(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "md" | "markdown" => Some(Self::Markdown),
            "pdf" => Some(Self::Pdf),
            "xlsx" | "excel" | "sheet" | "spreadsheet" => Some(Self::Xlsx),
            "docx" | "word" | "doc" => Some(Self::Docx),
            "pptx" | "ppt" | "slides" => Some(Self::Pptx),
            "csv" | "tsv" => Some(Self::Csv),
            "xml" => Some(Self::Xml),
            "vc" | "credential" | "sd-jwt" | "mdoc" => Some(Self::Credential),
            "other" | "file" => Some(Self::Other),
            _ => None,
        }
    }
}

/// Source layer priority for merged object properties (lower discriminant = higher precedence).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PropertySourceLayer {
    Sidecar = 0,
    Credential = 1,
    BindingExtract = 2,
    Frontmatter = 3,
    DocumentMeta = 4,
    FileMeta = 5,
}

/// Typed property value carried by a [`VaultObjectRecord`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum PropertyValue {
    Text(String),
    Number(f64),
    Bool(bool),
    List(Vec<String>),
}

impl PropertyValue {
    pub fn from_json(value: &Value) -> Option<Self> {
        match value {
            Value::Null => None,
            Value::Bool(b) => Some(Self::Bool(*b)),
            Value::Number(n) => n.as_f64().map(Self::Number),
            Value::String(s) => {
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(Self::Text(trimmed.to_owned()))
                }
            }
            Value::Array(items) => {
                let list: Vec<String> = items
                    .iter()
                    .filter_map(|item| match item {
                        Value::String(s) => {
                            let t = s.trim();
                            (!t.is_empty()).then(|| t.to_owned())
                        }
                        Value::Number(n) => Some(n.to_string()),
                        Value::Bool(b) => Some(b.to_string()),
                        _ => None,
                    })
                    .collect();
                if list.is_empty() {
                    None
                } else {
                    Some(Self::List(list))
                }
            }
            Value::Object(_) => Some(Self::Text(value.to_string())),
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            Self::Text(s) => Value::String(s.clone()),
            Self::Number(n) => serde_json::Number::from_f64(*n)
                .map(Value::Number)
                .unwrap_or_else(|| Value::String(n.to_string())),
            Self::Bool(b) => Value::Bool(*b),
            Self::List(items) => Value::Array(items.iter().cloned().map(Value::String).collect()),
        }
    }

    pub fn display_text(&self) -> String {
        match self {
            Self::Text(s) => s.clone(),
            Self::Number(n) => {
                if n.fract().abs() < 1e-9 && n.abs() < 1e15 {
                    format!("{}", *n as i64)
                } else {
                    format!("{n:.2}")
                }
            }
            Self::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
            Self::List(items) => items.join(", "),
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(n) if n.is_finite() => Some(*n),
            Self::Text(s) => s.trim().replace(',', "").parse::<f64>().ok().filter(|n| n.is_finite()),
            _ => None,
        }
    }

    pub fn to_cell_value(&self) -> CellValue {
        match self {
            Self::Number(n) if n.is_finite() => CellValue::Number(*n),
            Self::Bool(b) => CellValue::Bool(*b),
            Self::Text(s) => CellValue::Text(s.clone()),
            Self::List(items) => CellValue::Text(items.join(", ")),
            Self::Number(n) => CellValue::Text(n.to_string()),
        }
    }

    pub fn cmp_natural(&self, other: &Self) -> Ordering {
        if let (Some(a), Some(b)) = (self.as_number(), other.as_number()) {
            return a.partial_cmp(&b).unwrap_or(Ordering::Equal);
        }
        self.display_text()
            .to_lowercase()
            .cmp(&other.display_text().to_lowercase())
    }
}

/// Property entry retaining provenance layer and original source key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ObjectProperty {
    pub value: PropertyValue,
    pub source: PropertySourceLayer,
    pub raw_key: String,
}

/// Unified Vault object record (a Markdown note, PDF, XLSX, DOCX, CSV, XML, or VC)
/// with sidecar metadata already merged when available.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VaultObjectRecord {
    pub path: String,
    pub title: String,
    pub kind: BaseObjectKind,
    pub doc_type: Option<String>,
    pub sidecar_path: Option<String>,
    pub size_bytes: u64,
    pub modified_epoch: u64,
    pub tags: Vec<String>,
    pub properties: BTreeMap<String, ObjectProperty>,
}

impl VaultObjectRecord {
    pub fn insert_property(
        &mut self,
        key: impl Into<String>,
        value: PropertyValue,
        source: PropertySourceLayer,
    ) {
        let key = key.into();
        let canonical = normalize_key(&key);
        if canonical.is_empty() {
            return;
        }
        let replace = match self.properties.get(&canonical) {
            None => true,
            Some(existing) => source <= existing.source,
        };
        if replace {
            self.properties.insert(
                canonical,
                ObjectProperty {
                    value,
                    source,
                    raw_key: key,
                },
            );
        }
    }

    /// Resolve a built-in or dynamic property key (optionally via a [`PropertyCrosswalk`]).
    pub fn resolve_value(
        &self,
        key: &str,
        crosswalk: Option<&PropertyCrosswalk>,
    ) -> Option<PropertyValue> {
        let norm = normalize_key(key);
        match norm.as_str() {
            "path" => return Some(PropertyValue::Text(self.path.clone())),
            "name" | "file" => {
                let name = self.path.rsplit('/').next().unwrap_or(&self.path);
                return Some(PropertyValue::Text(name.to_owned()));
            }
            "folder" => {
                let folder = self
                    .path
                    .rsplit_once('/')
                    .map(|(dir, _)| dir.to_owned())
                    .unwrap_or_default();
                return Some(PropertyValue::Text(folder));
            }
            "title" => return Some(PropertyValue::Text(self.title.clone())),
            "kind" | "format" => return Some(PropertyValue::Text(self.kind.badge().to_owned())),
            "type" | "doc_type" => {
                return self.doc_type.as_ref().map(|t| PropertyValue::Text(t.clone()));
            }
            "tags" => {
                return (!self.tags.is_empty()).then(|| PropertyValue::List(self.tags.clone()));
            }
            "size" | "size_bytes" => return Some(PropertyValue::Number(self.size_bytes as f64)),
            "updated_at" | "modified" | "mtime" => {
                return Some(PropertyValue::Text(format_epoch_utc(self.modified_epoch)));
            }
            "sidecar" | "has_sidecar" => {
                return Some(PropertyValue::Bool(self.sidecar_path.is_some()));
            }
            "pages_or_rows" | "scale" => {
                if let Some(p) = self.properties.get("page_count") {
                    return Some(PropertyValue::Text(format!("{} p", p.value.display_text())));
                }
                if let Some(r) = self.properties.get("row_count_est") {
                    return Some(PropertyValue::Text(format!("{} rows", r.value.display_text())));
                }
                if let Some(s) = self.properties.get("sheet_count") {
                    return Some(PropertyValue::Text(format!("{} sheets", s.value.display_text())));
                }
                return None;
            }
            _ => {}
        }

        if let Some(prop) = self.properties.get(&norm) {
            return Some(prop.value.clone());
        }

        if let Some(cw) = crosswalk {
            let candidates = cw.candidate_keys_for(&norm);
            let mut best: Option<&ObjectProperty> = None;
            for cand in candidates {
                if let Some(prop) = self.properties.get(&cand) {
                    if best.is_none_or(|b| prop.source < b.source) {
                        best = Some(prop);
                    }
                }
            }
            if let Some(prop) = best {
                return Some(prop.value.clone());
            }
        }
        None
    }
}

/// Filter operator for [`BaseFilter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BaseFilterOp {
    Eq,
    Neq,
    Contains,
    NotContains,
    Gt,
    Lt,
    Exists,
    Empty,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseFilter {
    pub key: String,
    pub op: BaseFilterOp,
    #[serde(default)]
    pub value: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseColumnSpec {
    pub key: String,
    #[serde(default)]
    pub label: Option<String>,
}

impl BaseColumnSpec {
    pub fn display_label(&self) -> String {
        if let Some(label) = &self.label {
            if !label.trim().is_empty() {
                return label.clone();
            }
        }
        default_column_label(&self.key).to_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Asc,
    Desc,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseSortSpec {
    pub key: String,
    #[serde(default = "default_sort_dir")]
    pub dir: SortDirection,
}

fn default_sort_dir() -> SortDirection {
    SortDirection::Asc
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseSourceSpec {
    #[serde(default)]
    pub folders: Vec<String>,
    #[serde(default)]
    pub kinds: Vec<BaseObjectKind>,
    #[serde(default)]
    pub doc_types: Vec<String>,
    #[serde(default)]
    pub include_sidecars: bool,
}

/// Visual layout mode for rendering a Live Base View.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BaseViewLayout {
    #[default]
    Table,
    Cards,
    Board,
}

impl BaseViewLayout {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::Cards => "cards",
            Self::Board => "board",
        }
    }

    pub fn parse_str(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "table" | "grid" | "list" => Some(Self::Table),
            "cards" | "card" | "gallery" => Some(Self::Cards),
            "board" | "kanban" => Some(Self::Board),
            _ => None,
        }
    }
}

/// Declarative specification for a Live Base View (`*.base.md` or `.base`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseViewSpec {
    pub path: String,
    pub title: String,
    #[serde(default)]
    pub layout: BaseViewLayout,
    #[serde(default)]
    pub group_by: Option<String>,
    #[serde(default)]
    pub source: BaseSourceSpec,
    #[serde(default)]
    pub columns: Vec<BaseColumnSpec>,
    #[serde(default)]
    pub filters: Vec<BaseFilter>,
    #[serde(default)]
    pub sort: Vec<BaseSortSpec>,
}

impl BaseViewSpec {
    /// Default all-files research-friendly view when no `*.base.md` is selected.
    pub fn default_all() -> Self {
        Self {
            path: String::new(),
            title: "Vault Base".to_owned(),
            layout: BaseViewLayout::Table,
            group_by: None,
            source: BaseSourceSpec::default(),
            columns: vec![
                BaseColumnSpec { key: "title".into(), label: Some("タイトル".into()) },
                BaseColumnSpec { key: "kind".into(), label: Some("種別".into()) },
                BaseColumnSpec { key: "status".into(), label: Some("ステータス".into()) },
                BaseColumnSpec { key: "topic".into(), label: Some("トピック".into()) },
                BaseColumnSpec { key: "pages_or_rows".into(), label: Some("規模".into()) },
                BaseColumnSpec { key: "tags".into(), label: Some("タグ".into()) },
                BaseColumnSpec { key: "updated_at".into(), label: Some("更新日時".into()) },
            ],
            filters: Vec::new(),
            sort: vec![BaseSortSpec {
                key: "updated_at".into(),
                dir: SortDirection::Desc,
            }],
        }
    }
}

/// Non-destructive sidecar metadata note (`*.meta.md`, `type: file-meta`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileMetaSidecar {
    pub sidecar_path: String,
    pub target_path: String,
    pub target_sha256: Option<String>,
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub properties: BTreeMap<String, PropertyValue>,
}

/// Dynamic property crosswalk definition (`type: ontology-crosswalk`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropertyCrosswalk {
    pub path: String,
    pub title: String,
    pub properties: BTreeMap<String, CrosswalkPropertyDef>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrosswalkPropertyDef {
    pub label: Option<String>,
    pub value_type: Option<String>,
    pub aliases: Vec<String>,
    pub options: Vec<String>,
}

impl PropertyCrosswalk {
    pub fn merge(&mut self, other: &Self) {
        for (key, def) in &other.properties {
            let norm = normalize_key(key);
            let entry = self.properties.entry(norm).or_default();
            if entry.label.is_none() {
                entry.label = def.label.clone();
            }
            if entry.value_type.is_none() {
                entry.value_type = def.value_type.clone();
            }
            for alias in &def.aliases {
                let a = normalize_key(alias);
                if !a.is_empty() && !entry.aliases.contains(&a) {
                    entry.aliases.push(a);
                }
            }
            for opt in &def.options {
                if !entry.options.contains(opt) {
                    entry.options.push(opt.clone());
                }
            }
        }
    }

    pub fn canonical_key_for(&self, key: &str) -> String {
        let norm = normalize_key(key);
        if self.properties.contains_key(&norm) {
            return norm;
        }
        for (canonical, def) in &self.properties {
            if def.aliases.iter().any(|a| normalize_key(a) == norm) {
                return canonical.clone();
            }
        }
        norm
    }

    pub fn candidate_keys_for(&self, canonical_or_alias: &str) -> Vec<String> {
        let canonical = self.canonical_key_for(canonical_or_alias);
        let mut keys = vec![canonical.clone()];
        if let Some(def) = self.properties.get(&canonical) {
            for alias in &def.aliases {
                let a = normalize_key(alias);
                if !a.is_empty() && !keys.contains(&a) {
                    keys.push(a);
                }
            }
        }
        keys
    }
}

/// Column-level summary stats for an evaluated Base View.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnSummary {
    pub key: String,
    pub non_empty_count: usize,
    pub numeric_count: usize,
    pub sum: Option<f64>,
    pub avg: Option<f64>,
}

/// One row of an evaluated Base View.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BaseViewRow {
    pub path: String,
    pub title: String,
    pub kind: BaseObjectKind,
    pub doc_type: Option<String>,
    pub sidecar_path: Option<String>,
    pub cells: Vec<Option<PropertyValue>>,
}

/// Evaluated Base View result ready for UI rendering or `.xlsx` export.
#[derive(Clone, Debug, PartialEq)]
pub struct BaseViewResult {
    pub title: String,
    pub columns: Vec<BaseColumnSpec>,
    pub rows: Vec<BaseViewRow>,
    pub summaries: Vec<ColumnSummary>,
    pub total_objects: usize,
}

pub fn normalize_key(key: &str) -> String {
    key.trim().to_ascii_lowercase().replace(' ', "_")
}

pub fn default_column_label(key: &str) -> &str {
    match key {
        "title" => "タイトル",
        "kind" | "format" => "種別",
        "status" => "ステータス",
        "topic" => "トピック",
        "tags" => "タグ",
        "author" => "作成者",
        "pages_or_rows" | "scale" => "規模",
        "page_count" => "ページ数",
        "row_count_est" => "行数",
        "sheet_count" => "シート数",
        "updated_at" => "更新日時",
        "folder" => "フォルダ",
        "path" => "パス",
        "doc_type" | "type" => "型",
        "rating" => "評価",
        _ => key,
    }
}

/// Default sidecar path for a non-Markdown file (e.g. `refs/paper.pdf` -> `refs/paper.pdf.meta.md`).
pub fn default_sidecar_path(target_relative: &str) -> String {
    format!("{target_relative}.meta.md")
}

pub fn is_sidecar_meta_path(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".meta.md")
}

pub fn is_base_view_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".base.md") || lower.ends_with(".base")
}

/// Format a UNIX epoch timestamp (seconds) as `YYYY-MM-DD HH:MM` UTC.
pub fn format_epoch_utc(epoch_secs: u64) -> String {
    if epoch_secs == 0 {
        return String::new();
    }
    chrono::DateTime::from_timestamp(epoch_secs as i64, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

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

// ---------------------------------------------------------------------------
// Evaluator & XLSX Exporter
// ---------------------------------------------------------------------------

/// Evaluate a [`BaseViewSpec`] against a list of [`VaultObjectRecord`]s.
pub fn evaluate_base_view(
    objects: &[VaultObjectRecord],
    spec: &BaseViewSpec,
    crosswalk: Option<&PropertyCrosswalk>,
    search_text: &str,
) -> BaseViewResult {
    let needle = search_text.trim().to_lowercase();
    let mut matched: Vec<&VaultObjectRecord> = objects
        .iter()
        .filter(|obj| {
            if !spec.source.include_sidecars && is_sidecar_meta_path(&obj.path) {
                return false;
            }
            if !spec.source.folders.is_empty()
                && !spec.source.folders.iter().any(|folder| {
                    let f = folder.trim_matches('/');
                    f.is_empty() || obj.path == f || obj.path.starts_with(&format!("{f}/"))
                })
            {
                return false;
            }
            if !spec.source.kinds.is_empty() && !spec.source.kinds.contains(&obj.kind) {
                return false;
            }
            if !spec.source.doc_types.is_empty()
                && !obj.doc_type.as_deref().is_some_and(|dt| {
                    spec.source
                        .doc_types
                        .iter()
                        .any(|want| want.eq_ignore_ascii_case(dt))
                })
            {
                return false;
            }
            for filter in &spec.filters {
                let actual = obj.resolve_value(&filter.key, crosswalk);
                if !matches_filter(actual.as_ref(), filter) {
                    return false;
                }
            }
            if !needle.is_empty() && !matches_search(obj, &needle) {
                return false;
            }
            true
        })
        .collect();

    // Sort
    if !spec.sort.is_empty() {
        matched.sort_by(|a, b| {
            for s in &spec.sort {
                let va = a.resolve_value(&s.key, crosswalk);
                let vb = b.resolve_value(&s.key, crosswalk);
                let ord = match (va, vb) {
                    (Some(x), Some(y)) => x.cmp_natural(&y),
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    (None, None) => Ordering::Equal,
                };
                if ord != Ordering::Equal {
                    return match s.dir {
                        SortDirection::Asc => ord,
                        SortDirection::Desc => ord.reverse(),
                    };
                }
            }
            a.path.cmp(&b.path)
        });
    } else {
        matched.sort_by(|a, b| {
            b.modified_epoch
                .cmp(&a.modified_epoch)
                .then_with(|| a.path.cmp(&b.path))
        });
    }

    // Dynamic column inference when spec.columns is empty
    let columns = if !spec.columns.is_empty() {
        spec.columns.clone()
    } else {
        infer_dynamic_columns(&matched, crosswalk)
    };

    let mut summaries: Vec<ColumnSummary> = columns
        .iter()
        .map(|col| ColumnSummary {
            key: col.key.clone(),
            non_empty_count: 0,
            numeric_count: 0,
            sum: None,
            avg: None,
        })
        .collect();

    let rows: Vec<BaseViewRow> = matched
        .iter()
        .map(|obj| {
            let cells: Vec<Option<PropertyValue>> = columns
                .iter()
                .enumerate()
                .map(|(idx, col)| {
                    let val = obj.resolve_value(&col.key, crosswalk);
                    if let Some(v) = &val {
                        summaries[idx].non_empty_count += 1;
                        if let Some(n) = v.as_number() {
                            summaries[idx].numeric_count += 1;
                            *summaries[idx].sum.get_or_insert(0.0) += n;
                        }
                    }
                    val
                })
                .collect();
            BaseViewRow {
                path: obj.path.clone(),
                title: obj.title.clone(),
                kind: obj.kind,
                doc_type: obj.doc_type.clone(),
                sidecar_path: obj.sidecar_path.clone(),
                cells,
            }
        })
        .collect();

    for summary in &mut summaries {
        if summary.numeric_count > 0 {
            if let Some(sum) = summary.sum {
                summary.avg = Some(sum / summary.numeric_count as f64);
            }
        }
    }

    BaseViewResult {
        title: spec.title.clone(),
        columns,
        rows,
        summaries,
        total_objects: objects.len(),
    }
}

/// Export an evaluated [`BaseViewResult`] to an Excel / Google-Sheets-compatible `.xlsx` byte vector.
pub fn export_base_view_xlsx(result: &BaseViewResult, sheet_title: &str) -> Result<Vec<u8>, Error> {
    let tab_name = sanitize_sheet_name(if sheet_title.trim().is_empty() {
        &result.title
    } else {
        sheet_title
    });

    let mut header = vec![CellValue::Text("パス".into())];
    for col in &result.columns {
        header.push(CellValue::Text(col.display_label()));
    }

    let data_rows = result.rows.iter().map(|row| {
        let mut cells = Vec::with_capacity(row.cells.len() + 1);
        cells.push(CellValue::Text(row.path.clone()));
        for cell in &row.cells {
            cells.push(
                cell.as_ref()
                    .map_or_else(|| CellValue::Text(String::new()), PropertyValue::to_cell_value),
            );
        }
        cells
    });

    let book = workbook_assembly::assemble(|template| {
        Ok(vec![(
            tab_name.clone(),
            workbook_assembly::table_sheet(template, std::iter::once(header).chain(data_rows))?,
        )])
    })?;
    book.source.save(&book.presentation, SaveOptions::default())
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn infer_dynamic_columns(
    objects: &[&VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
) -> Vec<BaseColumnSpec> {
    let mut cols = vec![
        BaseColumnSpec { key: "title".into(), label: Some("タイトル".into()) },
        BaseColumnSpec { key: "kind".into(), label: Some("種別".into()) },
    ];
    let mut freq: BTreeMap<String, usize> = BTreeMap::new();
    let skip: BTreeSet<&str> = [
        "title",
        "kind",
        "path",
        "updated_at",
        "tags",
        "page_count",
        "row_count_est",
        "sheet_count",
        "column_count",
        "columns",
        "sheets",
    ]
    .into_iter()
    .collect();

    for obj in objects {
        let mut seen = BTreeSet::new();
        for key in obj.properties.keys() {
            let canonical = crosswalk
                .map(|cw| cw.canonical_key_for(key))
                .unwrap_or_else(|| key.clone());
            if !skip.contains(canonical.as_str()) && seen.insert(canonical.clone()) {
                *freq.entry(canonical).or_default() += 1;
            }
        }
    }

    let mut ranked: Vec<(String, usize)> = freq.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (key, _) in ranked.into_iter().take(4) {
        let label = crosswalk
            .and_then(|cw| cw.properties.get(&key))
            .and_then(|d| d.label.clone());
        cols.push(BaseColumnSpec { key, label });
    }
    cols.push(BaseColumnSpec {
        key: "pages_or_rows".into(),
        label: Some("規模".into()),
    });
    cols.push(BaseColumnSpec {
        key: "tags".into(),
        label: Some("タグ".into()),
    });
    cols.push(BaseColumnSpec {
        key: "updated_at".into(),
        label: Some("更新日時".into()),
    });
    cols
}

fn matches_filter(actual: Option<&PropertyValue>, filter: &BaseFilter) -> bool {
    let target = filter.value.as_deref().unwrap_or("").trim();
    match filter.op {
        BaseFilterOp::Exists => actual.is_some(),
        BaseFilterOp::Empty => actual.is_none(),
        BaseFilterOp::Eq => actual.is_some_and(|v| v.display_text().eq_ignore_ascii_case(target)),
        BaseFilterOp::Neq => actual.is_none_or(|v| !v.display_text().eq_ignore_ascii_case(target)),
        BaseFilterOp::Contains => actual.is_some_and(|v| {
            v.display_text()
                .to_lowercase()
                .contains(&target.to_lowercase())
        }),
        BaseFilterOp::NotContains => actual.is_none_or(|v| {
            !v.display_text()
                .to_lowercase()
                .contains(&target.to_lowercase())
        }),
        BaseFilterOp::Gt => actual
            .and_then(PropertyValue::as_number)
            .zip(target.parse::<f64>().ok())
            .is_some_and(|(a, b)| a > b),
        BaseFilterOp::Lt => actual
            .and_then(PropertyValue::as_number)
            .zip(target.parse::<f64>().ok())
            .is_some_and(|(a, b)| a < b),
    }
}

fn matches_search(obj: &VaultObjectRecord, needle: &str) -> bool {
    if obj.path.to_lowercase().contains(needle)
        || obj.title.to_lowercase().contains(needle)
        || obj.kind.as_str().contains(needle)
    {
        return true;
    }
    if obj
        .doc_type
        .as_deref()
        .is_some_and(|t| t.to_lowercase().contains(needle))
    {
        return true;
    }
    if obj.tags.iter().any(|t| t.to_lowercase().contains(needle)) {
        return true;
    }
    obj.properties
        .values()
        .any(|p| p.value.display_text().to_lowercase().contains(needle))
}

fn parse_filter_op(s: &str) -> Option<BaseFilterOp> {
    match s.trim().to_ascii_lowercase().as_str() {
        "eq" | "==" | "=" => Some(BaseFilterOp::Eq),
        "neq" | "!=" => Some(BaseFilterOp::Neq),
        "contains" | "like" => Some(BaseFilterOp::Contains),
        "not_contains" => Some(BaseFilterOp::NotContains),
        "gt" | ">" => Some(BaseFilterOp::Gt),
        "lt" | "<" => Some(BaseFilterOp::Lt),
        "exists" => Some(BaseFilterOp::Exists),
        "empty" => Some(BaseFilterOp::Empty),
        _ => None,
    }
}

fn normalize_obsidian_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("note.") {
        return normalize_key(rest);
    }
    match trimmed {
        "file.name" => "title".to_owned(),
        "file.path" => "path".to_owned(),
        "file.folder" => "folder".to_owned(),
        "file.ext" => "kind".to_owned(),
        "file.mtime" => "updated_at".to_owned(),
        "file.size" => "size_bytes".to_owned(),
        "file.tags" => "tags".to_owned(),
        other => normalize_key(other),
    }
}

fn extract_obsidian_folder_hints(val: &Value, folders: &mut Vec<String>) {
    match val {
        Value::String(expr) => {
            if let Some(idx) = expr.find("inFolder(") {
                let rest = &expr[idx + "inFolder(".len()..];
                if let Some(end) = rest.find(')') {
                    let arg = rest[..end].trim().trim_matches(['"', '\'']);
                    if !arg.is_empty() && !folders.iter().any(|f| f == arg) {
                        folders.push(arg.to_owned());
                    }
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                extract_obsidian_folder_hints(item, folders);
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                extract_obsidian_folder_hints(v, folders);
            }
        }
        _ => {}
    }
}

fn string_list(val: Option<&Value>) -> Vec<String> {
    match val {
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() { Vec::new() } else { vec![t.to_owned()] }
        }
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

fn json_scalar_to_string(val: &Value) -> Option<String> {
    match val {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn file_stem_title(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".base.md")
        .or_else(|| name.strip_suffix(".base"))
        .or_else(|| name.strip_suffix(".meta.md"))
        .or_else(|| name.rsplit_once('.').map(|(stem, _)| stem))
        .unwrap_or(name)
        .to_owned()
}

fn relative_target_ref(sidecar_path: &str, target_path: &str) -> String {
    let sidecar_dir = sidecar_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let target_dir = target_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let target_file = target_path.rsplit('/').next().unwrap_or(target_path);
    if sidecar_dir == target_dir {
        format!("./{target_file}")
    } else {
        format!("/{target_path}")
    }
}

fn yaml_quote(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn sanitize_sheet_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '\\' | '/' | '?' | '*' | '[' | ']' | ':' => '_',
            _ => c,
        })
        .take(31)
        .collect();
    if cleaned.trim().is_empty() {
        "Base".to_owned()
    } else {
        cleaned
    }
}

// ---------------------------------------------------------------------------
// Phase 1B: Dynamic Crosswalk serialization, merge suggestions, surgical MD edit
// ---------------------------------------------------------------------------

/// Render a [`PropertyCrosswalk`] as an OKF v0.3 `type: ontology-crosswalk` Markdown note.
pub fn render_property_crosswalk(cw: &PropertyCrosswalk) -> String {
    let mut out = String::from("---\ntype: ontology-crosswalk\n");
    let title = if cw.title.trim().is_empty() {
        "Vault 共通語彙 (Crosswalk)"
    } else {
        cw.title.trim()
    };
    out.push_str(&format!("title: {}\n", yaml_quote(title)));
    out.push_str("properties:\n");
    for (key, def) in &cw.properties {
        out.push_str(&format!("  {key}:\n"));
        if let Some(label) = &def.label {
            if !label.trim().is_empty() {
                out.push_str(&format!("    label: {}\n", yaml_quote(label)));
            }
        }
        if let Some(vt) = &def.value_type {
            if !vt.trim().is_empty() {
                out.push_str(&format!("    value_type: {}\n", yaml_quote(vt)));
            }
        }
        if !def.aliases.is_empty() {
            let list = def
                .aliases
                .iter()
                .map(|a| yaml_quote(a))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!("    aliases: [{list}]\n"));
        }
        if !def.options.is_empty() {
            let list = def
                .options
                .iter()
                .map(|o| yaml_quote(o))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!("    options: [{list}]\n"));
        }
    }
    out.push_str("---\n\nこのノートは Live Base View の動的語彙マッピング（Crosswalk）定義です。\n");
    out
}

/// Suggested merge from an observed alias key into a canonical property key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyMergeCandidate {
    pub alias_key: String,
    pub canonical_key: String,
    pub reason: String,
    pub affected_count: usize,
}

/// Collect non-builtin property keys observed across Vault objects, sorted by frequency.
pub fn collect_observed_property_keys(
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let skip: BTreeSet<&str> = [
        "title",
        "path",
        "kind",
        "updated_at",
        "tags",
        "page_count",
        "row_count_est",
        "sheet_count",
        "column_count",
        "columns",
        "sheets",
    ]
    .into_iter()
    .collect();
    for obj in objects {
        if is_sidecar_meta_path(&obj.path) {
            continue;
        }
        let mut seen = BTreeSet::new();
        for key in obj.properties.keys() {
            let canonical = crosswalk
                .map(|cw| cw.canonical_key_for(key))
                .unwrap_or_else(|| key.clone());
            if !skip.contains(canonical.as_str()) && seen.insert(canonical.clone()) {
                *counts.entry(canonical).or_default() += 1;
            }
        }
    }
    let mut list: Vec<(String, usize)> = counts.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list
}

/// Suggest unmerged property alias candidates based on common Japanese/English synonym clusters.
pub fn suggest_property_merges(
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
) -> Vec<PropertyMergeCandidate> {
    const SYNONYM_GROUPS: &[(&str, &[&str], &str)] = &[
        (
            "topic",
            &["category", "subject", "theme", "テーマ", "分類", "分野", "トピック"],
            "トピック/分類系の同義プロパティ",
        ),
        (
            "status",
            &["state", "stage", "progress", "進捗", "状態", "ステータス"],
            "ステータス/進捗系の同義プロパティ",
        ),
        (
            "author",
            &["creator", "owner", "assignee", "作成者", "著者", "担当者"],
            "作成者/担当者系の同義プロパティ",
        ),
        (
            "organization",
            &["company", "client", "vendor", "org", "会社名", "法人名", "取引先", "顧客名"],
            "法人/取引先系の同義プロパティ",
        ),
        (
            "date",
            &["created", "published", "issued_at", "日付", "作成日", "発行日"],
            "日付系の同義プロパティ",
        ),
    ];

    let mut raw_counts: BTreeMap<String, usize> = BTreeMap::new();
    for obj in objects {
        if is_sidecar_meta_path(&obj.path) {
            continue;
        }
        for key in obj.properties.keys() {
            *raw_counts.entry(key.clone()).or_default() += 1;
        }
    }

    let mut suggestions = Vec::new();
    for (canonical, aliases, reason) in SYNONYM_GROUPS {
        for &alias in *aliases {
            let norm_alias = normalize_key(alias);
            let Some(&count) = raw_counts.get(&norm_alias) else {
                continue;
            };
            if crosswalk.is_some_and(|cw| cw.canonical_key_for(&norm_alias) == *canonical) {
                continue;
            }
            suggestions.push(PropertyMergeCandidate {
                alias_key: norm_alias,
                canonical_key: (*canonical).to_owned(),
                reason: (*reason).to_owned(),
                affected_count: count,
            });
        }
    }
    suggestions.sort_by(|a, b| {
        b.affected_count
            .cmp(&a.affected_count)
            .then_with(|| a.alias_key.cmp(&b.alias_key))
    });
    suggestions
}

/// Surgically update YAML frontmatter properties in a Markdown note while preserving the body verbatim.
pub fn update_markdown_frontmatter_props(
    markdown: &str,
    updates: &BTreeMap<String, Option<PropertyValue>>,
    tags: Option<&[String]>,
) -> String {
    let (mut existing_fm, body) = split_frontmatter_and_body(markdown);
    for (key, maybe_val) in updates {
        let norm = normalize_key(key);
        if norm.is_empty() {
            continue;
        }
        match maybe_val {
            Some(val) => {
                existing_fm.insert(norm, val.to_json());
            }
            None => {
                existing_fm.remove(&norm);
            }
        }
    }
    if let Some(tag_list) = tags {
        let cleaned: Vec<Value> = tag_list
            .iter()
            .map(|t| t.trim().trim_start_matches('#'))
            .filter(|t| !t.is_empty())
            .map(|t| Value::String(t.to_owned()))
            .collect();
        if cleaned.is_empty() {
            existing_fm.remove("tags");
        } else {
            existing_fm.insert("tags".to_owned(), Value::Array(cleaned));
        }
    }

    let mut out = String::from("---\n");
    for (k, v) in &existing_fm {
        write_yaml_kv(&mut out, k, v);
    }
    out.push_str("---\n");
    out.push_str(body);
    out
}

fn split_frontmatter_and_body(markdown: &str) -> (Map<String, Value>, &str) {
    let Some(after) = markdown
        .strip_prefix("---\n")
        .or_else(|| markdown.strip_prefix("---\r\n"))
    else {
        return (Map::new(), markdown);
    };
    let mut offset = 0usize;
    for line in after.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            let yaml_slice = &after[..offset];
            let body = &after[offset + line.len()..];
            let map = serde_saphyr::from_str::<Map<String, Value>>(yaml_slice).unwrap_or_default();
            return (map, body);
        }
        offset += line.len();
    }
    (Map::new(), markdown)
}

fn write_yaml_kv(out: &mut String, key: &str, value: &Value) {
    match value {
        Value::Null => {}
        Value::Bool(b) => out.push_str(&format!("{key}: {b}\n")),
        Value::Number(n) => out.push_str(&format!("{key}: {n}\n")),
        Value::String(s) => out.push_str(&format!("{key}: {}\n", yaml_quote(s))),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str(&format!("{key}: []\n"));
            } else {
                out.push_str(&format!("{key}:\n"));
                for item in items {
                    match item {
                        Value::String(s) => out.push_str(&format!("  - {}\n", yaml_quote(s))),
                        Value::Number(n) => out.push_str(&format!("  - {n}\n")),
                        Value::Bool(b) => out.push_str(&format!("  - {b}\n")),
                        other => out.push_str(&format!("  - {}\n", yaml_quote(&other.to_string()))),
                    }
                }
            }
        }
        Value::Object(_) => {
            if let Ok(rendered) = serde_json::to_string(value) {
                out.push_str(&format!("{key}: {rendered}\n"));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Phase 1C: Related context links across multi-format Vault objects
// ---------------------------------------------------------------------------

/// A contextually related Vault file surfaced in the Right Dock for any document kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedObjectHit {
    pub path: String,
    pub title: String,
    pub kind: BaseObjectKind,
    pub score: u32,
    pub reasons: Vec<String>,
}

/// Find Vault objects related to `target` via shared topic (crosswalk-aware), shared tags,
/// shared organization/author, same folder, or normalized title/keyword overlap.
pub fn find_related_objects(
    target: &VaultObjectRecord,
    all: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    limit: usize,
) -> Vec<RelatedObjectHit> {
    if limit == 0 {
        return Vec::new();
    }
    let target_topic = target
        .resolve_value("topic", crosswalk)
        .map(|v| normalize_token(&v.display_text()));
    let target_org = target
        .resolve_value("organization", crosswalk)
        .map(|v| normalize_token(&v.display_text()));
    let target_tags: BTreeSet<String> = target
        .tags
        .iter()
        .map(|t| normalize_token(t))
        .filter(|t| !t.is_empty())
        .collect();
    let target_folder = target.path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let target_tokens = extract_significant_tokens(&target.title);

    let mut hits = Vec::new();
    for cand in all {
        if cand.path == target.path || is_sidecar_meta_path(&cand.path) {
            continue;
        }
        let mut score = 0u32;
        let mut reasons = Vec::new();

        if let (Some(tt), Some(ct_val)) = (
            target_topic.as_deref(),
            cand.resolve_value("topic", crosswalk),
        ) {
            let ct = normalize_token(&ct_val.display_text());
            if !tt.is_empty() && tt == ct {
                score += 40;
                reasons.push(format!("トピック一致: {}", ct_val.display_text()));
            }
        }

        if let (Some(to), Some(co_val)) = (
            target_org.as_deref(),
            cand.resolve_value("organization", crosswalk),
        ) {
            let co = normalize_token(&co_val.display_text());
            if !to.is_empty() && to == co {
                score += 45;
                reasons.push(format!("組織一致: {}", co_val.display_text()));
            }
        }

        let shared_tags: Vec<&String> = cand
            .tags
            .iter()
            .filter(|t| target_tags.contains(&normalize_token(t)))
            .collect();
        if !shared_tags.is_empty() {
            score += (shared_tags.len().min(3) as u32) * 20;
            let preview = shared_tags
                .iter()
                .take(2)
                .map(|t| format!("#{t}"))
                .collect::<Vec<_>>()
                .join(" ");
            reasons.push(format!("共通タグ: {preview}"));
        }

        let cand_tokens = extract_significant_tokens(&cand.title);
        let shared_words: Vec<&String> = target_tokens
            .iter()
            .filter(|w| cand_tokens.contains(*w))
            .collect();
        if !shared_words.is_empty() {
            score += (shared_words.len().min(3) as u32) * 15;
            reasons.push(format!("関連語: {}", shared_words[0]));
        }

        let cand_folder = cand.path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        if !target_folder.is_empty() && target_folder == cand_folder && score > 0 {
            score += 5;
        } else if !target_folder.is_empty() && target_folder == cand_folder {
            score += 8;
            reasons.push(format!("同フォルダ: {target_folder}"));
        }

        if score > 0 {
            hits.push(RelatedObjectHit {
                path: cand.path.clone(),
                title: cand.title.clone(),
                kind: cand.kind,
                score,
                reasons,
            });
        }
    }

    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
    hits.truncate(limit);
    hits
}

fn normalize_token(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let mapped = match ch {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            '\u{3000}' => ' ',
            other => other,
        };
        for lower in mapped.to_lowercase() {
            if !lower.is_whitespace() && !matches!(lower, '-' | '_' | '・' | '/' | '\\') {
                out.push(lower);
            }
        }
    }
    out.replace("株式会社", "")
        .replace("(株)", "")
        .replace("㈱", "")
}

fn extract_significant_tokens(title: &str) -> BTreeSet<String> {
    title
        .split(|c: char| !c.is_alphanumeric())
        .map(normalize_token)
        .filter(|w| w.chars().count() >= 3)
        .collect()
}

// ---------------------------------------------------------------------------
// Phase 2: Cross-Vault Entity Resolution, Golden Record & Data Health Audit
// ---------------------------------------------------------------------------

/// One occurrence of an entity value inside a Vault object.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityMention {
    pub path: String,
    pub title: String,
    pub kind: BaseObjectKind,
    pub property_key: String,
    pub raw_value: String,
    pub source: PropertySourceLayer,
}

/// Resolved entity cluster grouping equivalent surface forms (e.g., `株式会社ソラネ` / `㈱ソラネ`)
/// across multiple files and formats in a Vault.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityCluster {
    pub canonical_id: String,
    pub property_key: String,
    pub canonical_label: String,
    pub variants: Vec<String>,
    pub has_variants: bool,
    pub mentions: Vec<EntityMention>,
}

/// Default property keys inspected by cross-Vault Entity Resolution.
pub const DEFAULT_ENTITY_KEYS: &[&str] = &["organization", "author", "topic"];

/// Cluster entities across `objects` by normalized surface form (full/half-width,
/// whitespace, punctuation, and Japanese corporate designators such as `株式会社` / `㈱` / `(株)`).
pub fn resolve_vault_entities(
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    property_keys: &[&str],
) -> Vec<EntityCluster> {
    let keys: &[&str] = if property_keys.is_empty() {
        DEFAULT_ENTITY_KEYS
    } else {
        property_keys
    };

    // Map: (canonical_prop_key, normalized_entity_token) -> mentions
    let mut grouped: BTreeMap<(String, String), Vec<EntityMention>> = BTreeMap::new();
    for obj in objects {
        if is_sidecar_meta_path(&obj.path) {
            continue;
        }
        for &raw_prop in keys {
            let prop_key = crosswalk
                .map(|cw| cw.canonical_key_for(raw_prop))
                .unwrap_or_else(|| normalize_key(raw_prop));
            let Some(val) = obj.resolve_value(&prop_key, crosswalk) else {
                continue;
            };
            let source_layer = obj
                .properties
                .get(&prop_key)
                .map(|p| p.source)
                .unwrap_or(PropertySourceLayer::FileMeta);
            let raw_items: Vec<String> = match val {
                PropertyValue::List(items) => items,
                other => vec![other.display_text()],
            };
            for item in raw_items {
                let trimmed = item.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let norm = normalize_token(trimmed);
                if norm.is_empty() {
                    continue;
                }
                grouped
                    .entry((prop_key.clone(), norm))
                    .or_default()
                    .push(EntityMention {
                        path: obj.path.clone(),
                        title: obj.title.clone(),
                        kind: obj.kind,
                        property_key: prop_key.clone(),
                        raw_value: trimmed.to_owned(),
                        source: source_layer,
                    });
            }
        }
    }

    let mut clusters = Vec::new();
    for ((prop_key, norm), mentions) in grouped {
        let mut variant_counts: BTreeMap<String, (usize, PropertySourceLayer)> = BTreeMap::new();
        for m in &mentions {
            let entry = variant_counts
                .entry(m.raw_value.clone())
                .or_insert((0, m.source));
            entry.0 += 1;
            if m.source < entry.1 {
                entry.1 = m.source;
            }
        }
        let variants: Vec<String> = variant_counts.keys().cloned().collect();
        let has_variants = variants.len() > 1;
        // Pick canonical label by highest trust layer, then highest frequency, then longest surface form.
        let canonical_label = variant_counts
            .into_iter()
            .min_by(|(la, (ca, sa)), (lb, (cb, sb))| {
                sa.cmp(sb)
                    .then_with(|| cb.cmp(ca))
                    .then_with(|| lb.chars().count().cmp(&la.chars().count()))
                    .then_with(|| la.cmp(lb))
            })
            .map(|(label, _)| label)
            .unwrap_or_else(|| norm.clone());

        clusters.push(EntityCluster {
            canonical_id: format!("{prop_key}:{norm}"),
            property_key: prop_key,
            canonical_label,
            variants,
            has_variants,
            mentions,
        });
    }

    clusters.sort_by(|a, b| {
        b.has_variants
            .cmp(&a.has_variants)
            .then_with(|| b.mentions.len().cmp(&a.mentions.len()))
            .then_with(|| a.canonical_id.cmp(&b.canonical_id))
    });
    clusters
}

/// Winning attribute value for a synthesized Golden Entity Record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoldenEntityProperty {
    pub key: String,
    pub value: String,
    pub source_path: String,
    pub source_layer: PropertySourceLayer,
}

/// Disagreement between two files claiming different values for the same entity attribute.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityPropertyConflict {
    pub key: String,
    pub values: Vec<(String, String, PropertySourceLayer)>,
}

/// Synthesized Golden Record for a resolved [`EntityCluster`], combining properties across
/// all mentioning files with trust-layer precedence and surfacing conflicts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoldenEntityRecord {
    pub canonical_id: String,
    pub canonical_label: String,
    pub property_key: String,
    pub mention_count: usize,
    pub variants: Vec<String>,
    pub attributes: Vec<GoldenEntityProperty>,
    pub conflicts: Vec<EntityPropertyConflict>,
}

/// Synthesize a [`GoldenEntityRecord`] from an [`EntityCluster`] and the full Vault object list.
pub fn synthesize_entity_record(
    cluster: &EntityCluster,
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
) -> GoldenEntityRecord {
    let mention_paths: BTreeSet<&str> = cluster.mentions.iter().map(|m| m.path.as_str()).collect();
    let mut candidates: BTreeMap<String, Vec<(String, String, PropertySourceLayer, u64)>> =
        BTreeMap::new();

    let skip: BTreeSet<&str> = [
        "title",
        "path",
        "page_count",
        "row_count_est",
        "sheet_count",
        "column_count",
        "columns",
        "sheets",
    ]
    .into_iter()
    .collect();

    for obj in objects {
        if !mention_paths.contains(obj.path.as_str()) {
            continue;
        }
        for (raw_key, prop) in &obj.properties {
            let key = crosswalk
                .map(|cw| cw.canonical_key_for(raw_key))
                .unwrap_or_else(|| raw_key.clone());
            if skip.contains(key.as_str()) || key == cluster.property_key {
                continue;
            }
            let display = prop.value.display_text();
            if display.trim().is_empty() {
                continue;
            }
            candidates.entry(key).or_default().push((
                display,
                obj.path.clone(),
                prop.source,
                obj.modified_epoch,
            ));
        }
    }

    let mut attributes = Vec::new();
    let mut conflicts = Vec::new();
    for (key, mut entries) in candidates {
        // Order by trust layer (lower = higher trust), then newest modified_epoch, then path.
        entries.sort_by(|a, b| {
            a.2.cmp(&b.2)
                .then_with(|| b.3.cmp(&a.3))
                .then_with(|| a.1.cmp(&b.1))
        });
        if let Some(winner) = entries.first() {
            attributes.push(GoldenEntityProperty {
                key: key.clone(),
                value: winner.0.clone(),
                source_path: winner.1.clone(),
                source_layer: winner.2,
            });
        }
        let unique_norm: BTreeSet<String> =
            entries.iter().map(|e| normalize_token(&e.0)).collect();
        if unique_norm.len() > 1 {
            conflicts.push(EntityPropertyConflict {
                key,
                values: entries
                    .into_iter()
                    .map(|(v, p, s, _)| (v, p, s))
                    .collect(),
            });
        }
    }

    GoldenEntityRecord {
        canonical_id: cluster.canonical_id.clone(),
        canonical_label: cluster.canonical_label.clone(),
        property_key: cluster.property_key.clone(),
        mention_count: cluster.mentions.len(),
        variants: cluster.variants.clone(),
        attributes,
        conflicts,
    }
}

/// Severity of a Vault Data Health finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataHealthSeverity {
    Warning,
    Info,
}

/// Category of a Vault Data Health finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataHealthIssueKind {
    SchemaDrift,
    EntityVariant,
    StaleDocument,
    OrphanSidecar,
}

/// One actionable finding from [`audit_vault_data_health`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataHealthIssue {
    pub kind: DataHealthIssueKind,
    pub severity: DataHealthSeverity,
    pub path: Option<String>,
    pub summary: String,
    pub suggestion: String,
    #[serde(default)]
    pub alias_key: Option<String>,
    #[serde(default)]
    pub canonical_key: Option<String>,
    #[serde(default)]
    pub entity_canonical_id: Option<String>,
    #[serde(default)]
    pub entity_canonical_label: Option<String>,
}

/// Aggregated Data Health & Schema Drift audit report for a Vault.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataHealthReport {
    pub total_objects: usize,
    pub issue_count: usize,
    pub drift_count: usize,
    pub variant_count: usize,
    pub stale_count: usize,
    pub orphan_sidecar_count: usize,
    pub issues: Vec<DataHealthIssue>,
}

/// Audit a Vault's objects for schema drift, entity surface-form variants, stale active
/// documents, and orphan sidecar notes.
pub fn audit_vault_data_health(
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    now_epoch: u64,
    stale_days: u64,
) -> DataHealthReport {
    let mut issues = Vec::new();
    let mut drift_count = 0usize;
    let mut variant_count = 0usize;
    let mut stale_count = 0usize;
    let mut orphan_sidecar_count = 0usize;

    // 1. Schema drift: unmerged synonym keys
    for cand in suggest_property_merges(objects, crosswalk) {
        drift_count += 1;
        issues.push(DataHealthIssue {
            kind: DataHealthIssueKind::SchemaDrift,
            severity: DataHealthSeverity::Warning,
            path: None,
            summary: format!(
                "未統合プロパティ `{}`（{} 件）— `{}` と同義の可能性があります",
                cand.alias_key, cand.affected_count, cand.canonical_key
            ),
            suggestion: format!("Crosswalk で `{}` → `{}` へ統合", cand.alias_key, cand.canonical_key),
            alias_key: Some(cand.alias_key),
            canonical_key: Some(cand.canonical_key),
            entity_canonical_id: None,
            entity_canonical_label: None,
        });
    }

    // 2. Entity surface-form variants
    for cluster in resolve_vault_entities(objects, crosswalk, DEFAULT_ENTITY_KEYS) {
        if cluster.has_variants {
            variant_count += 1;
            let sample_path = cluster.mentions.first().map(|m| m.path.clone());
            issues.push(DataHealthIssue {
                kind: DataHealthIssueKind::EntityVariant,
                severity: DataHealthSeverity::Warning,
                path: sample_path,
                summary: format!(
                    "表記ゆれ（{}）: {} → 推奨「{}」（{} 件）",
                    cluster.property_key,
                    cluster.variants.join(" / "),
                    cluster.canonical_label,
                    cluster.mentions.len()
                ),
                suggestion: format!("表記を「{}」へ統一", cluster.canonical_label),
                alias_key: None,
                canonical_key: Some(cluster.property_key.clone()),
                entity_canonical_id: Some(cluster.canonical_id),
                entity_canonical_label: Some(cluster.canonical_label),
            });
        }
    }

    // 3. Stale active documents (in-progress status untouched for >= stale_days)
    let stale_secs = stale_days.saturating_mul(86_400);
    let non_sidecar_paths: BTreeSet<&str> = objects
        .iter()
        .filter(|o| !is_sidecar_meta_path(&o.path))
        .map(|o| o.path.as_str())
        .collect();

    for obj in objects {
        if is_sidecar_meta_path(&obj.path) {
            if let Some(target) = obj.path.strip_suffix(".meta.md") {
                if !non_sidecar_paths.contains(target) {
                    orphan_sidecar_count += 1;
                    issues.push(DataHealthIssue {
                        kind: DataHealthIssueKind::OrphanSidecar,
                        severity: DataHealthSeverity::Info,
                        path: Some(obj.path.clone()),
                        summary: format!("孤立サイドカー: {}（対象 {} が見つかりません）", obj.path, target),
                        suggestion: "対象ファイルの移動先に追従するか、不要なら削除してください".to_owned(),
                        alias_key: None,
                        canonical_key: None,
                        entity_canonical_id: None,
                        entity_canonical_label: None,
                    });
                }
            }
            continue;
        }

        if now_epoch > 0 && stale_secs > 0 && obj.modified_epoch > 0 {
            let age = now_epoch.saturating_sub(obj.modified_epoch);
            let is_wip = obj
                .resolve_value("status", crosswalk)
                .map(|v| v.display_text().to_lowercase())
                .is_some_and(|s| {
                    matches!(
                        s.as_str(),
                        "未読" | "精読中" | "対応中" | "確認中" | "draft" | "wip" | "in_progress" | "todo"
                    )
                });
            if is_wip && age >= stale_secs {
                let days = age / 86_400;
                stale_count += 1;
                issues.push(DataHealthIssue {
                    kind: DataHealthIssueKind::StaleDocument,
                    severity: DataHealthSeverity::Info,
                    path: Some(obj.path.clone()),
                    summary: format!("鮮度低下: {}（{} 日間未更新）", obj.title, days),
                    suggestion: "ステータスを見直すか、最新情報を追記してください".to_owned(),
                    alias_key: None,
                    canonical_key: None,
                    entity_canonical_id: None,
                    entity_canonical_label: None,
                });
            }
        }
    }

    issues.sort_by(|a, b| a.severity.cmp(&b.severity).then_with(|| a.summary.cmp(&b.summary)));
    DataHealthReport {
        total_objects: non_sidecar_paths.len(),
        issue_count: issues.len(),
        drift_count,
        variant_count,
        stale_count,
        orphan_sidecar_count,
        issues,
    }
}

// ---------------------------------------------------------------------------
// Phase 2B: Actionable Entity Unification, Data Lineage & Binding IR Bridge
// ---------------------------------------------------------------------------

/// One deterministic file change planned by [`plan_entity_unification`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityUnifyChange {
    pub path: String,
    pub target_write_path: String,
    pub is_sidecar: bool,
    pub property_key: String,
    pub old_value: String,
    pub new_value: String,
}

/// Previewable plan for unifying entity surface-form variants across a Vault.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityUnifyPlan {
    pub canonical_id: String,
    pub property_key: String,
    pub canonical_label: String,
    pub changes: Vec<EntityUnifyChange>,
    pub unchanged_count: usize,
}

/// Build a deterministic unification plan for `cluster` -> `canonical_label`.
/// Markdown notes are targeted for surgical Frontmatter updates; non-Markdown files
/// are targeted via non-destructive `.meta.md` sidecars so binaries remain untouched.
pub fn plan_entity_unification(
    cluster: &EntityCluster,
    canonical_label: &str,
    objects: &[VaultObjectRecord],
) -> EntityUnifyPlan {
    let target_label = canonical_label.trim();
    let mut changes = Vec::new();
    let mut unchanged_count = 0usize;
    let mut seen_paths = BTreeSet::new();

    for mention in &cluster.mentions {
        if !seen_paths.insert(mention.path.clone()) {
            continue;
        }
        if mention.raw_value == target_label {
            unchanged_count += 1;
            continue;
        }
        let obj = objects.iter().find(|o| o.path == mention.path);
        let is_md = mention.kind == BaseObjectKind::Markdown && !is_sidecar_meta_path(&mention.path);
        let (target_write_path, is_sidecar) = if is_md {
            (mention.path.clone(), false)
        } else {
            let sc = obj
                .and_then(|o| o.sidecar_path.clone())
                .unwrap_or_else(|| default_sidecar_path(&mention.path));
            (sc, true)
        };
        // Preserve the original raw key on Markdown when possible, otherwise canonical key.
        let write_key = obj
            .and_then(|o| o.properties.get(&cluster.property_key))
            .map(|p| p.raw_key.clone())
            .unwrap_or_else(|| cluster.property_key.clone());

        changes.push(EntityUnifyChange {
            path: mention.path.clone(),
            target_write_path,
            is_sidecar,
            property_key: write_key,
            old_value: mention.raw_value.clone(),
            new_value: target_label.to_owned(),
        });
    }

    EntityUnifyPlan {
        canonical_id: cluster.canonical_id.clone(),
        property_key: cluster.property_key.clone(),
        canonical_label: target_label.to_owned(),
        changes,
        unchanged_count,
    }
}

/// Typed edge kind in a Vault Data Lineage graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineageEdgeKind {
    SidecarOf,
    MappedByCrosswalk,
    SubmittedReceiptFor,
    SharesEntity,
}

impl LineageEdgeKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::SidecarOf => "sidecar_of",
            Self::MappedByCrosswalk => "mapped_by",
            Self::SubmittedReceiptFor => "receipt_for",
            Self::SharesEntity => "shares_entity",
        }
    }
}

/// Directed edge representing provenance, sidecar attachment, crosswalk mapping, or entity sharing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineageEdge {
    pub from_path: String,
    pub to_path: String,
    pub kind: LineageEdgeKind,
    pub detail: String,
}

/// Vault-wide typed Data Lineage graph.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineageGraph {
    pub node_count: usize,
    pub edges: Vec<LineageEdge>,
}

/// Build a typed Data Lineage graph across all Vault objects, sidecars, Crosswalks, and entities.
pub fn build_vault_lineage(
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
) -> LineageGraph {
    let mut nodes: BTreeSet<String> = BTreeSet::new();
    let mut edges: Vec<LineageEdge> = Vec::new();

    for obj in objects {
        nodes.insert(obj.path.clone());
        if let Some(sc) = &obj.sidecar_path {
            nodes.insert(sc.clone());
            edges.push(LineageEdge {
                from_path: sc.clone(),
                to_path: obj.path.clone(),
                kind: LineageEdgeKind::SidecarOf,
                detail: "非破壊メタデータ".to_owned(),
            });
        }
        if obj
            .doc_type
            .as_deref()
            .is_some_and(|t| t.eq_ignore_ascii_case("submission-receipt"))
        {
            if let Some(target) = obj
                .properties
                .get("source_document")
                .or_else(|| obj.properties.get("form_path"))
                .map(|p| p.value.display_text())
            {
                nodes.insert(target.clone());
                edges.push(LineageEdge {
                    from_path: obj.path.clone(),
                    to_path: target,
                    kind: LineageEdgeKind::SubmittedReceiptFor,
                    detail: "提出レシート".to_owned(),
                });
            }
        }
        if let Some(cw) = crosswalk {
            if !cw.path.is_empty() && obj.path != cw.path && !is_sidecar_meta_path(&obj.path) {
                for raw_key in obj.properties.keys() {
                    let canonical = cw.canonical_key_for(raw_key);
                    if canonical != *raw_key {
                        nodes.insert(cw.path.clone());
                        edges.push(LineageEdge {
                            from_path: cw.path.clone(),
                            to_path: obj.path.clone(),
                            kind: LineageEdgeKind::MappedByCrosswalk,
                            detail: format!("{raw_key} -> {canonical}"),
                        });
                    }
                }
            }
        }
    }

    // Link files that share the same resolved entity (bounded per cluster to avoid dense cliques).
    let clusters = resolve_vault_entities(objects, crosswalk, DEFAULT_ENTITY_KEYS);
    for cluster in clusters {
        if cluster.mentions.len() < 2 {
            continue;
        }
        let hub = &cluster.mentions[0].path;
        for other in cluster.mentions.iter().skip(1).take(12) {
            if other.path != *hub {
                edges.push(LineageEdge {
                    from_path: hub.clone(),
                    to_path: other.path.clone(),
                    kind: LineageEdgeKind::SharesEntity,
                    detail: format!("{}: {}", cluster.property_key, cluster.canonical_label),
                });
            }
        }
    }

    LineageGraph {
        node_count: nodes.len(),
        edges,
    }
}

/// Return all Lineage edges touching `target_path` (upstream & downstream impact analysis).
pub fn impact_analysis_for(target_path: &str, graph: &LineageGraph) -> Vec<LineageEdge> {
    graph
        .edges
        .iter()
        .filter(|e| e.from_path == target_path || e.to_path == target_path)
        .cloned()
        .collect()
}

/// Render a [`LineageGraph`] (or filtered edge list) as a Mermaid `flowchart LR` diagram.
pub fn render_lineage_mermaid(edges: &[LineageEdge], max_edges: usize) -> String {
    let mut out = String::from("flowchart LR\n");
    let mut id_map: BTreeMap<String, String> = BTreeMap::new();
    let mut next_id = 1usize;

    let mut get_id = |path: &str, buf: &mut String| -> String {
        if let Some(id) = id_map.get(path) {
            return id.clone();
        }
        let id = format!("N{next_id}");
        next_id += 1;
        let safe_label = path.replace('"', "'");
        buf.push_str(&format!("    {id}[\"{safe_label}\"]\n"));
        id_map.insert(path.to_owned(), id.clone());
        id
    };

    for edge in edges.iter().take(max_edges) {
        let from_id = get_id(&edge.from_path, &mut out);
        let to_id = get_id(&edge.to_path, &mut out);
        let label = format!("{}: {}", edge.kind.label(), edge.detail).replace('"', "'");
        out.push_str(&format!("    {from_id} -->|\"{label}\"| {to_id}\n"));
    }
    out
}

/// Convert a synthesized [`GoldenEntityRecord`] into a structured JSON payload compatible
/// with Binding IR (`app_get_binding_plan`) and Form Assist prefill workflows.
pub fn golden_record_to_prefill_payload(record: &GoldenEntityRecord) -> Value {
    let mut data = Map::new();
    data.insert(
        record.property_key.clone(),
        Value::String(record.canonical_label.clone()),
    );
    let mut provenance = Map::new();
    for attr in &record.attributes {
        data.insert(attr.key.clone(), Value::String(attr.value.clone()));
        provenance.insert(
            attr.key.clone(),
            serde_json::json!({
                "source_path": attr.source_path,
                "source_layer": attr.source_layer,
            }),
        );
    }
    serde_json::json!({
        "canonical_id": record.canonical_id,
        "canonical_label": record.canonical_label,
        "data": Value::Object(data),
        "provenance": Value::Object(provenance),
        "has_conflicts": !record.conflicts.is_empty(),
        "conflicts": record.conflicts,
    })
}

// ---------------------------------------------------------------------------
// Phase 3: Declarative Ontology Actions (OKF) & JSON-LD Interoperability
// ---------------------------------------------------------------------------

/// Kind of deterministic action attached to an ontology entity or document type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OntologyActionKind {
    BindingPrefill,
    ExportBaseXlsx,
    UnifyVariants,
    SidecarTag,
    GenerateMarkdownReport,
    GenerateMarpDeck,
}

impl OntologyActionKind {
    pub fn parse_str(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "binding_prefill" | "prefill" | "form_fill" => Some(Self::BindingPrefill),
            "export_base_xlsx" | "export_xlsx" | "xlsx" => Some(Self::ExportBaseXlsx),
            "unify_variants" | "reconcile" | "unify" => Some(Self::UnifyVariants),
            "sidecar_tag" | "tag" | "annotate" => Some(Self::SidecarTag),
            "generate_markdown_report" | "markdown_report" | "report" => {
                Some(Self::GenerateMarkdownReport)
            }
            "generate_marp_deck" | "marp_deck" | "slides" | "deck" => Some(Self::GenerateMarpDeck),
            _ => None,
        }
    }
}

/// Declarative OKF `type: ontology-action` definition binding an entity/document type to
/// a deterministic soraneDocs action (Binding IR prefill, Base XLSX export, variant unify, etc.).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OntologyActionSpec {
    pub path: String,
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub action_kind: OntologyActionKind,
    #[serde(default)]
    pub target_entity_keys: Vec<String>,
    #[serde(default)]
    pub target_doc_types: Vec<String>,
    #[serde(default)]
    pub binding_spec_path: Option<String>,
    #[serde(default)]
    pub template_path: Option<String>,
}

/// Parse an OKF `type: ontology-action` Markdown note.
pub fn parse_ontology_action_markdown(
    path: &str,
    text: &str,
) -> Result<Option<OntologyActionSpec>, Error> {
    let Some(fm) = okf::frontmatter_map(text)? else {
        return Ok(None);
    };
    let is_action = fm
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.eq_ignore_ascii_case("ontology-action"));
    if !is_action {
        return Ok(None);
    }

    let action_kind = fm
        .get("action_kind")
        .or_else(|| fm.get("action"))
        .and_then(Value::as_str)
        .and_then(OntologyActionKind::parse_str)
        .unwrap_or(OntologyActionKind::BindingPrefill);
    let id = fm
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| normalize_key(&file_stem_title(path)));
    let title = fm
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| file_stem_title(path));
    let description = fm
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_owned();
    let target_entity_keys = string_list(fm.get("target_entity_keys"))
        .into_iter()
        .map(|k| normalize_key(&k))
        .filter(|k| !k.is_empty())
        .collect();
    let target_doc_types = string_list(fm.get("target_doc_types"));
    let binding_spec_path = fm
        .get("binding_spec_path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let template_path = fm
        .get("template_path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    Ok(Some(OntologyActionSpec {
        path: path.to_owned(),
        id,
        title,
        description,
        action_kind,
        target_entity_keys,
        target_doc_types,
        binding_spec_path,
        template_path,
    }))
}

/// Filter [`OntologyActionSpec`]s applicable to a resolved [`GoldenEntityRecord`].
pub fn match_actions_for_entity(
    record: &GoldenEntityRecord,
    actions: &[OntologyActionSpec],
) -> Vec<OntologyActionSpec> {
    let norm_key = normalize_key(&record.property_key);
    actions
        .iter()
        .filter(|a| {
            a.target_entity_keys.is_empty()
                || a.target_entity_keys
                    .iter()
                    .any(|k| normalize_key(k) == norm_key)
        })
        .cloned()
        .collect()
}

/// Export the Vault's dynamic ontology (Crosswalk vocabulary, multi-format objects, and
/// resolved entity clusters) as standard JSON-LD (`@context` + `@graph`) aligned with
/// Schema.org and Dublin Core.
pub fn export_ontology_jsonld(
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    clusters: &[EntityCluster],
) -> Value {
    let mut context = Map::new();
    context.insert("schema".into(), Value::String("https://schema.org/".into()));
    context.insert("dcterms".into(), Value::String("http://purl.org/dc/terms/".into()));
    context.insert("sorane".into(), Value::String("https://sorane.dev/ontology#".into()));
    context.insert("title".into(), Value::String("dcterms:title".into()));
    context.insert("author".into(), Value::String("dcterms:creator".into()));
    context.insert("topic".into(), Value::String("dcterms:subject".into()));
    context.insert("organization".into(), Value::String("schema:Organization".into()));
    context.insert("status".into(), Value::String("sorane:status".into()));
    context.insert("tags".into(), Value::String("schema:keywords".into()));
    context.insert("format".into(), Value::String("dcterms:format".into()));
    context.insert("sidecar".into(), Value::String("sorane:sidecar".into()));
    context.insert("aliases".into(), Value::String("schema:alternateName".into()));
    if let Some(cw) = crosswalk {
        for key in cw.properties.keys() {
            if !context.contains_key(key) {
                context.insert(key.clone(), Value::String(format!("sorane:{key}")));
            }
        }
    }

    let mut graph: Vec<Value> = Vec::new();
    for obj in objects {
        if is_sidecar_meta_path(&obj.path) {
            continue;
        }
        let mut node = Map::new();
        node.insert("@id".into(), Value::String(format!("vault:{}", obj.path)));
        let schema_type = match obj.kind {
            BaseObjectKind::Pdf | BaseObjectKind::Docx | BaseObjectKind::Markdown => {
                "schema:DigitalDocument"
            }
            BaseObjectKind::Xlsx | BaseObjectKind::Csv => "schema:Dataset",
            _ => "schema:CreativeWork",
        };
        node.insert("@type".into(), Value::String(schema_type.into()));
        node.insert("title".into(), Value::String(obj.title.clone()));
        node.insert("format".into(), Value::String(obj.kind.as_str().into()));
        if let Some(dt) = &obj.doc_type {
            node.insert("sorane:docType".into(), Value::String(dt.clone()));
        }
        if let Some(sc) = &obj.sidecar_path {
            node.insert("sidecar".into(), Value::String(format!("vault:{sc}")));
        }
        if !obj.tags.is_empty() {
            node.insert(
                "tags".into(),
                Value::Array(obj.tags.iter().cloned().map(Value::String).collect()),
            );
        }
        for (raw_key, prop) in &obj.properties {
            let canonical = crosswalk
                .map(|cw| cw.canonical_key_for(raw_key))
                .unwrap_or_else(|| raw_key.clone());
            if !node.contains_key(&canonical) {
                node.insert(canonical, prop.value.to_json());
            }
        }
        graph.push(Value::Object(node));
    }

    for cluster in clusters {
        let mut entity = Map::new();
        entity.insert(
            "@id".into(),
            Value::String(format!("sorane:entity/{}", cluster.canonical_id)),
        );
        let etype = match cluster.property_key.as_str() {
            "organization" => "schema:Organization",
            "author" => "schema:Person",
            "topic" => "schema:DefinedTerm",
            _ => "schema:Thing",
        };
        entity.insert("@type".into(), Value::String(etype.into()));
        entity.insert("title".into(), Value::String(cluster.canonical_label.clone()));
        if cluster.variants.len() > 1 {
            entity.insert(
                "aliases".into(),
                Value::Array(cluster.variants.iter().cloned().map(Value::String).collect()),
            );
        }
        entity.insert(
            "sorane:mentions".into(),
            Value::Array(
                cluster
                    .mentions
                    .iter()
                    .map(|m| Value::String(format!("vault:{}", m.path)))
                    .collect(),
            ),
        );
        graph.push(Value::Object(entity));
    }

    serde_json::json!({
        "@context": Value::Object(context),
        "@graph": Value::Array(graph),
    })
}

/// Synthesize a Zero-Config Instant [`BaseViewSpec`] directly from the scanned
/// [`VaultObjectRecord`]s so opening any heterogeneous folder immediately reveals
/// its most relevant dynamic columns without writing a `*.base.md` file first.
pub fn synthesize_instant_base(
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
) -> BaseViewSpec {
    const NOISE_KEYS: &[&str] = &[
        "title",
        "kind",
        "format",
        "path",
        "name",
        "file",
        "folder",
        "type",
        "doc_type",
        "tags",
        "size",
        "size_bytes",
        "updated_at",
        "modified",
        "mtime",
        "sidecar",
        "has_sidecar",
        "pages_or_rows",
        "scale",
        "page_count",
        "row_count_est",
        "sheet_count",
        "slide_count",
        "paragraph_count",
        "char_count",
        "word_count",
        "target",
        "target_sha256",
        "id",
    ];
    const PREFERRED_ORDER: &[&str] = &[
        "status",
        "topic",
        "category",
        "project",
        "organization",
        "vendor",
        "client",
        "amount",
        "due_date",
        "date",
        "priority",
        "owner",
        "author",
    ];

    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for obj in objects {
        let mut seen_in_obj: BTreeSet<String> = BTreeSet::new();
        for (raw_key, prop) in &obj.properties {
            let canonical = crosswalk
                .map(|cw| cw.canonical_key_for(raw_key))
                .unwrap_or_else(|| normalize_key(raw_key));
            if canonical.is_empty() || NOISE_KEYS.contains(&canonical.as_str()) {
                continue;
            }
            if !prop.value.display_text().trim().is_empty() && seen_in_obj.insert(canonical.clone()) {
                *counts.entry(canonical).or_insert(0) += 1;
            }
        }
    }

    let mut ranked: Vec<(String, usize)> = counts.into_iter().collect();
    ranked.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| {
                let pa = PREFERRED_ORDER
                    .iter()
                    .position(|k| *k == a.0)
                    .unwrap_or(usize::MAX);
                let pb = PREFERRED_ORDER
                    .iter()
                    .position(|k| *k == b.0)
                    .unwrap_or(usize::MAX);
                pa.cmp(&pb)
            })
            .then_with(|| a.0.cmp(&b.0))
    });

    let mut columns = vec![
        BaseColumnSpec {
            key: "title".into(),
            label: Some("タイトル".into()),
        },
        BaseColumnSpec {
            key: "kind".into(),
            label: Some("種別".into()),
        },
    ];

    if ranked.is_empty() {
        columns.push(BaseColumnSpec {
            key: "status".into(),
            label: Some("ステータス".into()),
        });
        columns.push(BaseColumnSpec {
            key: "topic".into(),
            label: Some("トピック".into()),
        });
    } else {
        for (key, _) in ranked.iter().take(4) {
            let label = crosswalk
                .and_then(|cw| cw.properties.get(key))
                .and_then(|def| def.label.clone())
                .unwrap_or_else(|| default_column_label(key).to_owned());
            columns.push(BaseColumnSpec {
                key: key.clone(),
                label: Some(label),
            });
        }
    }

    columns.push(BaseColumnSpec {
        key: "pages_or_rows".into(),
        label: Some("規模".into()),
    });
    columns.push(BaseColumnSpec {
        key: "tags".into(),
        label: Some("タグ".into()),
    });
    columns.push(BaseColumnSpec {
        key: "updated_at".into(),
        label: Some("更新日時".into()),
    });

    BaseViewSpec {
        path: String::new(),
        title: "Instant Base".to_owned(),
        layout: BaseViewLayout::Table,
        group_by: None,
        source: BaseSourceSpec::default(),
        columns,
        filters: Vec::new(),
        sort: vec![BaseSortSpec {
            key: "updated_at".into(),
            dir: SortDirection::Desc,
        }],
    }
}

/// Suggest a default `group_by` key for Board / Grouped mode based on actual Vault data.
pub fn suggest_board_group_key(
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
) -> String {
    for cand in ["status", "category", "topic", "project", "priority"] {
        if objects
            .iter()
            .any(|o| o.resolve_value(cand, crosswalk).is_some())
        {
            return cand.to_owned();
        }
    }
    "kind".to_owned()
}

/// A single grouped bucket of [`BaseViewRow`]s with count and numeric column subtotals.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BaseGroupBucket {
    pub key: String,
    pub label: String,
    pub rows: Vec<BaseViewRow>,
    pub numeric_sums: BTreeMap<String, f64>,
}

/// Group evaluated [`BaseViewResult`] rows by `group_by` (resolving against `objects` and `crosswalk`),
/// computing per-group counts and numeric subtotals for any numeric columns.
pub fn group_base_rows(
    result: &BaseViewResult,
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    group_by: &str,
) -> Vec<BaseGroupBucket> {
    let norm_group = normalize_key(group_by);
    if norm_group.is_empty() {
        return Vec::new();
    }
    let obj_by_path: BTreeMap<&str, &VaultObjectRecord> =
        objects.iter().map(|o| (o.path.as_str(), o)).collect();
    let col_idx_opt = result
        .columns
        .iter()
        .position(|c| normalize_key(&c.key) == norm_group);

    let mut buckets: BTreeMap<String, Vec<BaseViewRow>> = BTreeMap::new();
    for row in &result.rows {
        let val_opt = col_idx_opt
            .and_then(|idx| row.cells.get(idx).and_then(|c| c.as_ref()).cloned())
            .or_else(|| {
                obj_by_path
                    .get(row.path.as_str())
                    .and_then(|o| o.resolve_value(&norm_group, crosswalk))
            });
        let raw_label = val_opt
            .map(|v| v.display_text())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "(未設定)".to_owned());
        buckets.entry(raw_label).or_default().push(row.clone());
    }

    let mut out: Vec<BaseGroupBucket> = buckets
        .into_iter()
        .map(|(label, rows)| {
            let mut numeric_sums: BTreeMap<String, f64> = BTreeMap::new();
            for (cidx, col) in result.columns.iter().enumerate() {
                let ck = normalize_key(&col.key);
                if matches!(ck.as_str(), "size" | "size_bytes" | "updated_at" | "modified" | "mtime")
                {
                    continue;
                }
                let mut sum = 0.0_f64;
                let mut count = 0usize;
                for r in &rows {
                    if let Some(Some(val)) = r.cells.get(cidx) {
                        if let Some(n) = val.as_number() {
                            sum += n;
                            count += 1;
                        }
                    }
                }
                if count > 0 {
                    numeric_sums.insert(col.key.clone(), sum);
                }
            }
            BaseGroupBucket {
                key: norm_group.clone(),
                label,
                rows,
                numeric_sums,
            }
        })
        .collect();

    // Put "(未設定)" last so active statuses/categories appear first.
    out.sort_by(|a, b| {
        let a_unset = a.label == "(未設定)";
        let b_unset = b.label == "(未設定)";
        a_unset.cmp(&b_unset).then_with(|| a.label.cmp(&b.label))
    });
    out
}

/// Parse an inline user-entered string into a typed [`PropertyValue`] (or `None` to clear).
pub fn parse_inline_property_value(key: &str, raw: &str) -> Option<PropertyValue> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let norm_key = normalize_key(key);
    if norm_key == "tags" {
        let list: Vec<String> = trimmed
            .split([',', '、'])
            .map(|s| s.trim().trim_start_matches('#').to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        return (!list.is_empty()).then_some(PropertyValue::List(list));
    }
    if trimmed.eq_ignore_ascii_case("true") {
        return Some(PropertyValue::Bool(true));
    }
    if trimmed.eq_ignore_ascii_case("false") {
        return Some(PropertyValue::Bool(false));
    }
    // Avoid turning dates (2026-12-06) or leading-zero codes (00123) into numbers.
    let stripped = trimmed.replace(',', "");
    let has_leading_zero_code = stripped.len() > 1
        && stripped.starts_with('0')
        && !stripped.starts_with("0.");
    if !has_leading_zero_code {
        if let Ok(n) = stripped.parse::<f64>() {
            if n.is_finite() {
                return Some(PropertyValue::Number(n));
            }
        }
    }
    Some(PropertyValue::Text(trimmed.to_owned()))
}

// ---------------------------------------------------------------------------
// AI-Assisted Sidecar Extraction & Diff-Review Approval (Step 2)
// ---------------------------------------------------------------------------

/// One target property field requested for AI-assisted structured extraction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractionFieldSpec {
    pub key: String,
    pub label: String,
    pub value_type: String,
    #[serde(default)]
    pub options: Vec<String>,
}

/// Candidate Vault document that is missing one or more schema fields.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtractionCandidateDoc {
    pub path: String,
    pub title: String,
    pub kind: BaseObjectKind,
    pub has_sidecar: bool,
    pub missing_fields: Vec<String>,
    pub existing_properties: BTreeMap<String, Value>,
}

/// Complete schema + candidate bundle for an LLM / Assistant / Coding Agent to
/// extract structured metadata into non-destructive `*.meta.md` sidecars or frontmatter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtractionSchemaBundle {
    pub fields: Vec<ExtractionFieldSpec>,
    pub candidates: Vec<ExtractionCandidateDoc>,
    pub prompt_template: String,
    pub json_schema: Value,
}

/// Build an [`ExtractionSchemaBundle`] from a [`BaseViewSpec`] (or explicit field overrides)
/// and optional [`PropertyCrosswalk`], selecting documents missing target properties.
pub fn build_extraction_schema_bundle(
    objects: &[VaultObjectRecord],
    view_spec: &BaseViewSpec,
    crosswalk: Option<&PropertyCrosswalk>,
    explicit_fields: Option<&[String]>,
    max_candidates: usize,
) -> ExtractionSchemaBundle {
    const READONLY_BUILTIN: &[&str] = &[
        "title",
        "kind",
        "format",
        "path",
        "name",
        "file",
        "folder",
        "type",
        "doc_type",
        "tags",
        "size",
        "size_bytes",
        "updated_at",
        "modified",
        "mtime",
        "sidecar",
        "has_sidecar",
        "pages_or_rows",
        "scale",
    ];

    let mut field_keys: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    if let Some(overrides) = explicit_fields {
        for raw in overrides {
            let k = crosswalk
                .map(|cw| cw.canonical_key_for(raw))
                .unwrap_or_else(|| normalize_key(raw));
            if !k.is_empty() && !READONLY_BUILTIN.contains(&k.as_str()) && seen.insert(k.clone()) {
                field_keys.push(k);
            }
        }
    } else {
        for col in &view_spec.columns {
            let k = crosswalk
                .map(|cw| cw.canonical_key_for(&col.key))
                .unwrap_or_else(|| normalize_key(&col.key));
            if !k.is_empty() && !READONLY_BUILTIN.contains(&k.as_str()) && seen.insert(k.clone()) {
                field_keys.push(k);
            }
        }
        if field_keys.is_empty() {
            for fallback in ["status", "topic", "organization", "amount", "date"] {
                field_keys.push(fallback.to_owned());
            }
        }
    }

    let fields: Vec<ExtractionFieldSpec> = field_keys
        .iter()
        .map(|k| {
            let cw_def = crosswalk.and_then(|cw| cw.properties.get(k));
            let label = cw_def
                .and_then(|d| d.label.clone())
                .unwrap_or_else(|| default_column_label(k).to_owned());
            let value_type = cw_def
                .and_then(|d| d.value_type.clone())
                .unwrap_or_else(|| infer_field_value_type(k).to_owned());
            let options = cw_def.map(|d| d.options.clone()).unwrap_or_default();
            ExtractionFieldSpec {
                key: k.clone(),
                label,
                value_type,
                options,
            }
        })
        .collect();

    let mut candidates: Vec<ExtractionCandidateDoc> = Vec::new();
    for obj in objects {
        if matches!(
            obj.doc_type.as_deref(),
            Some("base-view" | "ontology-crosswalk" | "ontology-action" | "file-meta")
        ) {
            continue;
        }
        let mut missing = Vec::new();
        let mut existing = BTreeMap::new();
        for f in &fields {
            match obj.resolve_value(&f.key, crosswalk) {
                Some(v) if !v.display_text().trim().is_empty() => {
                    existing.insert(f.key.clone(), v.to_json());
                }
                _ => missing.push(f.key.clone()),
            }
        }
        if !missing.is_empty() {
            candidates.push(ExtractionCandidateDoc {
                path: obj.path.clone(),
                title: obj.title.clone(),
                kind: obj.kind,
                has_sidecar: obj.sidecar_path.is_some(),
                missing_fields: missing,
                existing_properties: existing,
            });
        }
    }

    // Prioritize non-Markdown files without sidecars, then docs with more missing fields.
    candidates.sort_by(|a, b| {
        let a_prio = (a.kind != BaseObjectKind::Markdown && !a.has_sidecar) as u8;
        let b_prio = (b.kind != BaseObjectKind::Markdown && !b.has_sidecar) as u8;
        b_prio
            .cmp(&a_prio)
            .then_with(|| b.missing_fields.len().cmp(&a.missing_fields.len()))
            .then_with(|| a.path.cmp(&b.path))
    });
    candidates.truncate(max_candidates.max(1));

    let mut prop_schema = Map::new();
    for f in &fields {
        let json_type = match f.value_type.as_str() {
            "number" => "number",
            "boolean" | "bool" => "boolean",
            "list" | "array" => "array",
            _ => "string",
        };
        let mut entry = Map::new();
        entry.insert("type".into(), Value::String(json_type.into()));
        entry.insert("description".into(), Value::String(f.label.clone()));
        if !f.options.is_empty() {
            entry.insert(
                "enum".into(),
                Value::Array(f.options.iter().cloned().map(Value::String).collect()),
            );
        }
        prop_schema.insert(f.key.clone(), Value::Object(entry));
    }

    let json_schema = serde_json::json!({
        "type": "array",
        "items": {
            "type": "object",
            "required": ["path", "properties"],
            "properties": {
                "path": { "type": "string" },
                "properties": {
                    "type": "object",
                    "properties": Value::Object(prop_schema)
                },
                "tags": {
                    "type": "array",
                    "items": { "type": "string" }
                },
                "confidence": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                "rationale": { "type": "string" }
            }
        }
    });

    let field_bullets = fields
        .iter()
        .map(|f| {
            if f.options.is_empty() {
                format!("- `{}` ({}, type: {})", f.key, f.label, f.value_type)
            } else {
                format!(
                    "- `{}` ({}, type: {}, options: [{}])",
                    f.key,
                    f.label,
                    f.value_type,
                    f.options.join(", ")
                )
            }
        })
        .collect::<Vec<_>>()
        .join("\n");

    let prompt_template = format!(
        "次のドキュメント群から、以下のスキーマ項目を抽出し JSON 配列のみで返してください。\n\
         推測できない項目は省略し、金額は数値・日付は YYYY-MM-DD 形式にしてください。\n\n\
         ## 対象スキーマ\n{field_bullets}\n\n\
         ## 出力形式\n\
         ```json\n\
         [{{\"path\": \"...\", \"properties\": {{\"status\": \"...\"}}, \"tags\": [\"...\"], \"confidence\": 0.9, \"rationale\": \"根拠\"}}]\n\
         ```"
    );

    ExtractionSchemaBundle {
        fields,
        candidates,
        prompt_template,
        json_schema,
    }
}

fn infer_field_value_type(key: &str) -> &'static str {
    match key {
        "amount" | "budget" | "price" | "total" | "total_amount" | "cost" | "score" => "number",
        "verified" | "approved" | "archived" => "boolean",
        "tags" => "list",
        _ => "string",
    }
}

/// One proposed metadata extraction for a single Vault document (from AI / Assistant / script).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtractionProposal {
    pub path: String,
    pub properties: BTreeMap<String, PropertyValue>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default)]
    pub rationale: Option<String>,
}

/// Parse LLM/Assistant output (raw JSON array, `{"proposals": [...]}` object, or fenced ```json``` block)
/// into validated [`ExtractionProposal`] entries.
pub fn parse_extraction_proposals(raw: &str) -> Result<Vec<ExtractionProposal>, Error> {
    let trimmed = raw.trim();
    let json_text = strip_markdown_json_fence(trimmed);
    let parsed: Value = serde_json::from_str(json_text)
        .map_err(|err| Error::new(format!("抽出提案 JSON の解析に失敗: {err}")))?;
    let items = match parsed {
        Value::Array(arr) => arr,
        Value::Object(mut map) => match map.remove("proposals").or_else(|| map.remove("items")) {
            Some(Value::Array(arr)) => arr,
            _ => {
                return Err(Error::new(
                    "抽出提案 JSON は配列、または `proposals` 配列を含むオブジェクトにしてください",
                ));
            }
        },
        _ => {
            return Err(Error::new(
                "抽出提案 JSON は配列形式で指定してください",
            ));
        }
    };

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(path) = obj
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let mut properties = BTreeMap::new();
        if let Some(prop_map) = obj.get("properties").and_then(Value::as_object) {
            for (raw_k, raw_v) in prop_map {
                let k = normalize_key(raw_k);
                if k.is_empty() {
                    continue;
                }
                if let Some(pv) = PropertyValue::from_json(raw_v) {
                    properties.insert(k, pv);
                }
            }
        }
        let tags = obj.get("tags").and_then(Value::as_array).map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().trim_start_matches('#').to_owned())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        });
        let confidence = obj
            .get("confidence")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite());
        let rationale = obj
            .get("rationale")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if !properties.is_empty() || tags.as_ref().is_some_and(|t| !t.is_empty()) {
            out.push(ExtractionProposal {
                path: path.to_owned(),
                properties,
                tags,
                confidence,
                rationale,
            });
        }
    }
    Ok(out)
}

fn strip_markdown_json_fence(input: &str) -> &str {
    if let Some(rest) = input.strip_prefix("```") {
        let after_lang = rest
            .split_once('\n')
            .map(|(_, tail)| tail)
            .unwrap_or(rest);
        if let Some(body) = after_lang.rsplit_once("```").map(|(head, _)| head) {
            return body.trim();
        }
    }
    input
}

/// One field-level change in an [`ExtractionDocDiff`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtractionFieldDiff {
    pub key: String,
    pub before: Option<PropertyValue>,
    pub after: PropertyValue,
    pub will_overwrite: bool,
}

/// Reviewable per-document write plan produced by [`plan_extraction_diffs`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtractionDocDiff {
    pub path: String,
    pub target_write_path: String,
    pub is_sidecar: bool,
    pub diffs: Vec<ExtractionFieldDiff>,
    #[serde(default)]
    pub tags_after: Option<Vec<String>>,
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default)]
    pub rationale: Option<String>,
}

/// Full diff-review plan before writing AI-extracted properties into frontmatter / `*.meta.md`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtractionDiffPlan {
    pub total_proposals: usize,
    pub actionable_docs: usize,
    pub total_field_changes: usize,
    pub overwrite_count: usize,
    pub docs: Vec<ExtractionDocDiff>,
}

/// Compute a reviewable field-level diff plan from AI [`ExtractionProposal`]s against the current
/// [`VaultObjectRecord`]s. Existing non-empty properties are preserved unless `overwrite_existing` is true.
pub fn plan_extraction_diffs(
    objects: &[VaultObjectRecord],
    proposals: &[ExtractionProposal],
    crosswalk: Option<&PropertyCrosswalk>,
    overwrite_existing: bool,
) -> ExtractionDiffPlan {
    let by_path: BTreeMap<&str, &VaultObjectRecord> =
        objects.iter().map(|o| (o.path.as_str(), o)).collect();

    let mut docs = Vec::new();
    let mut total_field_changes = 0usize;
    let mut overwrite_count = 0usize;

    for prop in proposals {
        let Some(obj) = by_path.get(prop.path.as_str()) else {
            continue;
        };
        let mut diffs = Vec::new();
        for (raw_k, after_val) in &prop.properties {
            let key = crosswalk
                .map(|cw| cw.canonical_key_for(raw_k))
                .unwrap_or_else(|| normalize_key(raw_k));
            if key.is_empty() {
                continue;
            }
            let before = obj.resolve_value(&key, crosswalk);
            if before.as_ref() == Some(after_val) {
                continue;
            }
            let will_overwrite = before.is_some();
            if will_overwrite && !overwrite_existing {
                continue;
            }
            if will_overwrite {
                overwrite_count += 1;
            }
            diffs.push(ExtractionFieldDiff {
                key,
                before,
                after: after_val.clone(),
                will_overwrite,
            });
        }

        let tags_after = prop.tags.as_ref().and_then(|proposed| {
            if proposed.is_empty() {
                return None;
            }
            let mut merged: BTreeSet<String> = obj.tags.iter().cloned().collect();
            let before_len = merged.len();
            for t in proposed {
                merged.insert(t.clone());
            }
            (merged.len() > before_len).then(|| merged.into_iter().collect::<Vec<_>>())
        });

        if diffs.is_empty() && tags_after.is_none() {
            continue;
        }
        total_field_changes += diffs.len();
        let is_md = obj.kind == BaseObjectKind::Markdown && !is_sidecar_meta_path(&obj.path);
        let target_write_path = if is_md {
            obj.path.clone()
        } else {
            obj.sidecar_path
                .clone()
                .unwrap_or_else(|| default_sidecar_path(&obj.path))
        };
        docs.push(ExtractionDocDiff {
            path: obj.path.clone(),
            target_write_path,
            is_sidecar: !is_md,
            diffs,
            tags_after,
            confidence: prop.confidence,
            rationale: prop.rationale.clone(),
        });
    }

    ExtractionDiffPlan {
        total_proposals: proposals.len(),
        actionable_docs: docs.len(),
        total_field_changes,
        overwrite_count,
        docs,
    }
}

// ---------------------------------------------------------------------------
// Action Execution Deliverables: Markdown Report & Marp Slide Deck (Step 3)
// ---------------------------------------------------------------------------

fn md_escape_cell(raw: &str) -> String {
    raw.replace('|', "\\|").replace(['\r', '\n'], " ")
}

/// Generate a portable Markdown summary & comparison report from an evaluated [`BaseViewResult`],
/// optionally scoped to a [`GoldenEntityRecord`] and grouped by `group_by`.
pub fn render_base_markdown_report(
    result: &BaseViewResult,
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    golden: Option<&GoldenEntityRecord>,
    group_by: Option<&str>,
) -> String {
    let report_title = if let Some(g) = golden {
        format!("{} — {} レポート", result.title, g.canonical_label)
    } else {
        format!("{} レポート", result.title)
    };
    let mut out = String::new();
    out.push_str("---\ntype: generated-report\n");
    out.push_str(&format!("title: {}\n", yaml_quote(&report_title)));
    if let Some(g) = golden {
        out.push_str(&format!("entity: {}\n", yaml_quote(&g.canonical_label)));
    }
    out.push_str("---\n\n");
    out.push_str(&format!("# {report_title}\n\n"));
    out.push_str(&format!(
        "- 対象件数: **{} 件**（Vault 全体 {} 件）\n",
        result.rows.len(),
        result.total_objects
    ));
    for (col, summary) in result.columns.iter().zip(&result.summaries) {
        if let Some(sum) = summary.sum {
            let label = col.display_label();
            if sum.fract().abs() < 1e-6 {
                out.push_str(&format!("- {label} 合計: **{}**\n", sum as i64));
            } else {
                out.push_str(&format!("- {label} 合計: **{sum:.2}**\n"));
            }
        }
    }
    out.push('\n');

    if let Some(g) = golden {
        out.push_str(&format!("## Golden Entity Record: {}\n\n", g.canonical_label));
        out.push_str("| 属性 | 統合値 | 出典 |\n| --- | --- | --- |\n");
        for attr in &g.attributes {
            out.push_str(&format!(
                "| {} | {} | `[[{}]]` |\n",
                md_escape_cell(default_column_label(&attr.key)),
                md_escape_cell(&attr.value),
                md_escape_cell(&attr.source_path)
            ));
        }
        out.push('\n');
        if !g.conflicts.is_empty() {
            out.push_str("### 要確認（値・表記の衝突）\n\n");
            for c in &g.conflicts {
                let vals: Vec<String> = c
                    .values
                    .iter()
                    .map(|(val, src, _)| format!("{val} (`{src}`)"))
                    .collect();
                out.push_str(&format!(
                    "- **{}**: {}\n",
                    default_column_label(&c.key),
                    vals.join(" / ")
                ));
            }
            out.push('\n');
        }
    }

    if let Some(gb) = group_by.map(str::trim).filter(|s| !s.is_empty()) {
        let buckets = group_base_rows(result, objects, crosswalk, gb);
        if !buckets.is_empty() {
            out.push_str(&format!(
                "## グループ別サマリ（{}）\n\n",
                default_column_label(gb)
            ));
            out.push_str("| グループ | 件数 | 数値小計 |\n| --- | ---: | --- |\n");
            for b in &buckets {
                let sub = b
                    .numeric_sums
                    .iter()
                    .map(|(k, v)| {
                        if v.fract().abs() < 1e-6 {
                            format!("{}: {}", default_column_label(k), *v as i64)
                        } else {
                            format!("{}: {v:.2}", default_column_label(k))
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" / ");
                out.push_str(&format!(
                    "| {} | {} | {} |\n",
                    md_escape_cell(&b.label),
                    b.rows.len(),
                    md_escape_cell(&sub)
                ));
            }
            out.push('\n');
        }
    }

    out.push_str("## 一覧テーブル\n\n");
    if result.columns.is_empty() || result.rows.is_empty() {
        out.push_str("_一致するレコードがありません。_\n");
        return out;
    }
    let headers: Vec<String> = result
        .columns
        .iter()
        .map(|c| md_escape_cell(&c.display_label()))
        .collect();
    out.push_str(&format!("| {} |\n", headers.join(" | ")));
    out.push_str(&format!(
        "| {} |\n",
        vec!["---"; headers.len()].join(" | ")
    ));
    for row in &result.rows {
        let cells: Vec<String> = result
            .columns
            .iter()
            .enumerate()
            .map(|(i, col)| {
                let txt = row
                    .cells
                    .get(i)
                    .and_then(|o| o.as_ref())
                    .map(|v| v.display_text())
                    .unwrap_or_default();
                if col.key == "title" {
                    format!("[[{}|{}]]", md_escape_cell(&row.path), md_escape_cell(&txt))
                } else {
                    md_escape_cell(&txt)
                }
            })
            .collect();
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
    }
    out
}

/// Generate a ready-to-present Marp Markdown slide deck (`marp: true`) from an evaluated
/// [`BaseViewResult`], chunking comparison tables cleanly so slides never overflow.
pub fn render_base_marp_deck(
    result: &BaseViewResult,
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    golden: Option<&GoldenEntityRecord>,
    group_by: Option<&str>,
) -> String {
    let deck_title = if let Some(g) = golden {
        format!("{} — {}", result.title, g.canonical_label)
    } else {
        result.title.clone()
    };
    let mut out = String::new();
    out.push_str("---\nmarp: true\npaginate: true\n");
    out.push_str(&format!("title: {}\n", yaml_quote(&deck_title)));
    out.push_str("---\n\n");

    // Slide 1: Cover
    out.push_str(&format!("# {deck_title}\n\n"));
    out.push_str(&format!(
        "対象ドキュメント **{} 件**（Vault 全体 {} 件）の自動集計ブリーフィング\n\n",
        result.rows.len(),
        result.total_objects
    ));

    // Slide 2: KPI & Grouped Summary
    out.push_str("---\n\n## サマリ KPI\n\n");
    out.push_str(&format!("- 対象件数: **{} 件**\n", result.rows.len()));
    for (col, summary) in result.columns.iter().zip(&result.summaries) {
        if let Some(sum) = summary.sum {
            let label = col.display_label();
            if sum.fract().abs() < 1e-6 {
                out.push_str(&format!("- {label} 合計: **{}**\n", sum as i64));
            } else {
                out.push_str(&format!("- {label} 合計: **{sum:.2}**\n"));
            }
        }
    }
    if let Some(gb) = group_by.map(str::trim).filter(|s| !s.is_empty()) {
        let buckets = group_base_rows(result, objects, crosswalk, gb);
        if !buckets.is_empty() {
            out.push_str(&format!("\n### {} 別内訳\n\n", default_column_label(gb)));
            out.push_str("| グループ | 件数 |\n| --- | ---: |\n");
            for b in buckets.iter().take(8) {
                out.push_str(&format!("| {} | {} |\n", md_escape_cell(&b.label), b.rows.len()));
            }
        }
    }
    out.push('\n');

    // Optional Slide 3: Golden Entity Record
    if let Some(g) = golden {
        out.push_str(&format!(
            "---\n\n## エンティティ統合ビュー: {}\n\n",
            g.canonical_label
        ));
        out.push_str("| 属性 | 統合値 | 出典 |\n| --- | --- | --- |\n");
        for attr in g.attributes.iter().take(8) {
            out.push_str(&format!(
                "| {} | {} | `{}` |\n",
                md_escape_cell(default_column_label(&attr.key)),
                md_escape_cell(&attr.value),
                md_escape_cell(&attr.source_path)
            ));
        }
        if !g.conflicts.is_empty() {
            out.push_str(&format!(
                "\n> 要確認: {} 件の属性に複数候補・表記ゆれがあります。\n",
                g.conflicts.len()
            ));
        }
        out.push('\n');
    }

    // Comparison table slides (max 6 columns x 8 rows per slide)
    let visible_cols: Vec<(usize, &BaseColumnSpec)> =
        result.columns.iter().enumerate().take(6).collect();
    if !visible_cols.is_empty() && !result.rows.is_empty() {
        let headers: Vec<String> = visible_cols
            .iter()
            .map(|(_, c)| md_escape_cell(&c.display_label()))
            .collect();
        let total_pages = result.rows.len().div_ceil(8);
        for (page_idx, chunk) in result.rows.chunks(8).enumerate() {
            out.push_str(&format!(
                "---\n\n## 比較一覧 ({}/{})\n\n",
                page_idx + 1,
                total_pages
            ));
            out.push_str(&format!("| {} |\n", headers.join(" | ")));
            out.push_str(&format!(
                "| {} |\n",
                vec!["---"; headers.len()].join(" | ")
            ));
            for row in chunk {
                let cells: Vec<String> = visible_cols
                    .iter()
                    .map(|(i, _)| {
                        let txt = row
                            .cells
                            .get(*i)
                            .and_then(|o| o.as_ref())
                            .map(|v| v.display_text())
                            .unwrap_or_default();
                        md_escape_cell(&txt)
                    })
                    .collect();
                out.push_str(&format!("| {} |\n", cells.join(" | ")));
            }
            out.push('\n');
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Vault Ontology x SQL / BI Integration (Step 4)
// ---------------------------------------------------------------------------

/// Materialize the Vault's dynamic ontology into 3 normalized [`ibis_doc_model::query::QTable`]s
/// ready for in-memory Turso/SQLite `SELECT` / `JOIN` queries alongside CSV / Parquet / SQLite datasets:
/// - `vault_objects`: `(path, title, kind, doc_type, has_sidecar, size_bytes, updated_at, tags)`
/// - `vault_props`: `(path, key, value_text, value_num, source_layer)`
/// - `vault_entities`: `(canonical_id, canonical_label, property_key, path, surface_form, has_variants, mention_count)`
pub fn vault_ontology_to_qtables(
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    clusters: &[EntityCluster],
) -> Vec<(String, ibis_doc_model::query::QTable)> {
    use ibis_doc_model::query::QTable;

    let mut obj_rows = Vec::with_capacity(objects.len());
    let mut prop_rows = Vec::new();

    for obj in objects {
        obj_rows.push(vec![
            CellValue::Text(obj.path.clone()),
            CellValue::Text(obj.title.clone()),
            CellValue::Text(obj.kind.as_str().to_owned()),
            obj.doc_type
                .as_ref()
                .map(|t| CellValue::Text(t.clone()))
                .unwrap_or(CellValue::Empty),
            CellValue::Bool(obj.sidecar_path.is_some()),
            CellValue::Number(obj.size_bytes as f64),
            CellValue::Text(format_epoch_utc(obj.modified_epoch)),
            if obj.tags.is_empty() {
                CellValue::Empty
            } else {
                CellValue::Text(obj.tags.join(", "))
            },
        ]);

        let mut seen_keys: BTreeSet<String> = BTreeSet::new();
        for (raw_k, prop) in &obj.properties {
            let canonical = crosswalk
                .map(|cw| cw.canonical_key_for(raw_k))
                .unwrap_or_else(|| normalize_key(raw_k));
            if canonical.is_empty() || !seen_keys.insert(canonical.clone()) {
                continue;
            }
            let resolved = obj
                .resolve_value(&canonical, crosswalk)
                .unwrap_or_else(|| prop.value.clone());
            let num_cell = resolved
                .as_number()
                .map(CellValue::Number)
                .unwrap_or(CellValue::Empty);
            prop_rows.push(vec![
                CellValue::Text(obj.path.clone()),
                CellValue::Text(canonical),
                CellValue::Text(resolved.display_text()),
                num_cell,
                CellValue::Text(format!("{:?}", prop.source).to_lowercase()),
            ]);
        }
    }

    let mut entity_rows = Vec::new();
    for cluster in clusters {
        for mention in &cluster.mentions {
            entity_rows.push(vec![
                CellValue::Text(cluster.canonical_id.clone()),
                CellValue::Text(cluster.canonical_label.clone()),
                CellValue::Text(cluster.property_key.clone()),
                CellValue::Text(mention.path.clone()),
                CellValue::Text(mention.raw_value.clone()),
                CellValue::Bool(cluster.has_variants),
                CellValue::Number(cluster.mentions.len() as f64),
            ]);
        }
    }

    let objects_table = QTable::from_rows(
        vec![
            "path".into(),
            "title".into(),
            "kind".into(),
            "doc_type".into(),
            "has_sidecar".into(),
            "size_bytes".into(),
            "updated_at".into(),
            "tags".into(),
        ],
        obj_rows,
    );
    let props_table = QTable::from_rows(
        vec![
            "path".into(),
            "key".into(),
            "value_text".into(),
            "value_num".into(),
            "source_layer".into(),
        ],
        prop_rows,
    );
    let entities_table = QTable::from_rows(
        vec![
            "canonical_id".into(),
            "canonical_label".into(),
            "property_key".into(),
            "path".into(),
            "surface_form".into(),
            "has_variants".into(),
            "mention_count".into(),
        ],
        entity_rows,
    );

    vec![
        ("vault_objects".into(), objects_table),
        ("vault_props".into(), props_table),
        ("vault_entities".into(), entities_table),
    ]
}

/// Parse bounded UTF-8 CSV text into a [`ibis_doc_model::query::QTable`] for SQL JOINs
/// alongside Vault ontology tables (auto-typing clean numeric cells while preserving leading-zero codes).
pub fn csv_text_to_qtable(
    csv_text: &str,
    max_rows: usize,
) -> Result<ibis_doc_model::query::QTable, Error> {
    use ibis_doc_model::query::QTable;

    let parsed_rows = parse_rfc4180_csv(csv_text, max_rows.saturating_add(1));
    let Some(header_row) = parsed_rows.first() else {
        return Err(Error::new("CSV にヘッダー列がありません"));
    };
    let headers: Vec<String> = header_row
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let trimmed = h.trim().trim_start_matches('\u{feff}');
            if trimmed.is_empty() {
                format!("col_{}", i + 1)
            } else {
                trimmed.to_owned()
            }
        })
        .collect();
    if headers.is_empty() {
        return Err(Error::new("CSV にヘッダー列がありません"));
    }

    let mut rows = Vec::new();
    for rec in parsed_rows.iter().skip(1).take(max_rows.max(1)) {
        if rec.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        let mut row = Vec::with_capacity(headers.len());
        for i in 0..headers.len() {
            let raw = rec.get(i).map(String::as_str).unwrap_or("").trim();
            if raw.is_empty() {
                row.push(CellValue::Empty);
            } else if let Some(pv) = parse_inline_property_value(&headers[i], raw) {
                row.push(pv.to_cell_value());
            } else {
                row.push(CellValue::Empty);
            }
        }
        rows.push(row);
    }

    Ok(QTable::from_rows(headers, rows))
}

fn parse_rfc4180_csv(input: &str, max_records: usize) -> Vec<Vec<String>> {
    let mut records = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' if field.is_empty() => in_quotes = true,
                ',' => {
                    row.push(std::mem::take(&mut field));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    records.push(std::mem::take(&mut row));
                    if records.len() >= max_records {
                        return records;
                    }
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    records.push(std::mem::take(&mut row));
                    if records.len() >= max_records {
                        return records;
                    }
                }
                _ => field.push(ch),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        records.push(row);
    }
    records
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_research_objects() -> Vec<VaultObjectRecord> {
        let mut pdf = VaultObjectRecord {
            path: "refs/ontology_2026.pdf".into(),
            title: "Dynamic Ontology Survey".into(),
            kind: BaseObjectKind::Pdf,
            doc_type: None,
            sidecar_path: Some("refs/ontology_2026.pdf.meta.md".into()),
            size_bytes: 240_000,
            modified_epoch: 1_765_000_000,
            tags: vec!["research".into(), "ontology".into()],
            properties: BTreeMap::new(),
        };
        pdf.insert_property("page_count", PropertyValue::Number(24.0), PropertySourceLayer::DocumentMeta);
        pdf.insert_property("status", PropertyValue::Text("精読中".into()), PropertySourceLayer::Sidecar);
        pdf.insert_property("category", PropertyValue::Text("Knowledge Graph".into()), PropertySourceLayer::Sidecar);

        let mut note = VaultObjectRecord {
            path: "notes/comparison.md".into(),
            title: "ツール比較メモ".into(),
            kind: BaseObjectKind::Markdown,
            doc_type: Some("research-note".into()),
            sidecar_path: None,
            size_bytes: 4_200,
            modified_epoch: 1_765_100_000,
            tags: vec!["research".into()],
            properties: BTreeMap::new(),
        };
        note.insert_property("status", PropertyValue::Text("引用済".into()), PropertySourceLayer::Frontmatter);
        note.insert_property("topic", PropertyValue::Text("Dynamic Ontology".into()), PropertySourceLayer::Frontmatter);

        let mut csv = VaultObjectRecord {
            path: "data/benchmark.csv".into(),
            title: "benchmark.csv".into(),
            kind: BaseObjectKind::Csv,
            doc_type: None,
            sidecar_path: None,
            size_bytes: 12_800,
            modified_epoch: 1_765_050_000,
            tags: Vec::new(),
            properties: BTreeMap::new(),
        };
        csv.insert_property("row_count_est", PropertyValue::Number(120.0), PropertySourceLayer::DocumentMeta);
        csv.insert_property("column_count", PropertyValue::Number(6.0), PropertySourceLayer::DocumentMeta);

        vec![pdf, note, csv]
    }

    #[test]
    fn parses_okf_base_view_and_obsidian_base_yaml() {
        let md = "---\ntype: base-view\ntitle: 調査資料\nsource:\n  folders: [refs, notes]\n  kinds: [pdf, markdown]\ncolumns:\n  - key: title\n    label: タイトル\n  - key: topic\nsort:\n  - key: updated_at\n    dir: desc\n---\n";
        let spec = parse_base_view_markdown("research.base.md", md)
            .unwrap()
            .expect("should parse OKF base-view");
        assert_eq!(spec.title, "調査資料");
        assert_eq!(spec.source.folders, vec!["refs", "notes"]);
        assert_eq!(spec.source.kinds, vec![BaseObjectKind::Pdf, BaseObjectKind::Markdown]);
        assert_eq!(spec.columns.len(), 2);

        let ob = "filters:\n  and:\n    - file.inFolder(\"refs\")\nviews:\n  - type: table\n    name: Papers\n    order:\n      - file.name\n      - note.status\n";
        let ob_spec = parse_obsidian_base_yaml("papers.base", ob).unwrap();
        assert_eq!(ob_spec.title, "Papers");
        assert_eq!(ob_spec.source.folders, vec!["refs"]);
        assert_eq!(ob_spec.columns[0].key, "title");
        assert_eq!(ob_spec.columns[1].key, "status");
    }

    #[test]
    fn roundtrips_sidecar_note_and_preserves_markdown_body() {
        let existing = "---\ntype: file-meta\ntarget: ./paper.pdf\nstatus: 未読\n---\n\n## メモ\n重要な図が p.12 にある。\n";
        let mut parsed = parse_file_meta_sidecar("refs/paper.pdf.meta.md", existing)
            .unwrap()
            .expect("sidecar should parse");
        assert_eq!(parsed.target_path, "refs/paper.pdf");
        parsed.properties.insert("status".into(), PropertyValue::Text("精読中".into()));
        parsed.tags.push("important".into());

        let rendered = render_file_meta_sidecar(&parsed, Some(existing));
        assert!(rendered.contains("status: \"精読中\""));
        assert!(rendered.contains("重要な図が p.12 にある。"));

        let reparsed = parse_file_meta_sidecar("refs/paper.pdf.meta.md", &rendered)
            .unwrap()
            .expect("reparsed sidecar");
        assert_eq!(
            reparsed.properties.get("status"),
            Some(&PropertyValue::Text("精読中".into()))
        );
        assert_eq!(reparsed.tags, vec!["important"]);
    }

    #[test]
    fn evaluates_crosswalk_and_exports_xlsx() {
        let cw_md = "---\ntype: ontology-crosswalk\ntitle: Research Vocab\nproperties:\n  topic:\n    label: トピック\n    aliases: [category, subject]\n---\n";
        let cw = parse_property_crosswalk("vocab.md", cw_md)
            .unwrap()
            .expect("crosswalk should parse");

        let objects = sample_research_objects();
        let spec = BaseViewSpec::default_all();
        let result = evaluate_base_view(&objects, &spec, Some(&cw), "");
        assert_eq!(result.rows.len(), 3);
        // PDF had `category: Knowledge Graph`, resolved through crosswalk into `topic`
        let pdf_row = result
            .rows
            .iter()
            .find(|r| r.path == "refs/ontology_2026.pdf")
            .expect("pdf row");
        let topic_idx = result
            .columns
            .iter()
            .position(|c| c.key == "topic")
            .expect("topic col");
        assert_eq!(
            pdf_row.cells[topic_idx],
            Some(PropertyValue::Text("Knowledge Graph".into()))
        );

        let xlsx_bytes = export_base_view_xlsx(&result, "ResearchBase").unwrap();
        let opened = crate::read_xlsx(&xlsx_bytes).unwrap();
        assert_eq!(opened.slides.len(), 1);
    }

    #[test]
    fn extracts_csv_lightweight_meta() {
        let csv = "id,title,score\n1,Alpha,95\n2,Beta,88\n";
        let meta = extract_csv_lightweight_meta(csv.as_bytes());
        assert_eq!(meta.get("column_count"), Some(&PropertyValue::Number(3.0)));
        assert_eq!(meta.get("row_count_est"), Some(&PropertyValue::Number(2.0)));
    }

    #[test]
    fn suggests_property_merges_and_roundtrips_crosswalk() {
        let objects = sample_research_objects();
        let suggestions = suggest_property_merges(&objects, None);
        assert!(
            suggestions
                .iter()
                .any(|s| s.alias_key == "category" && s.canonical_key == "topic")
        );

        let mut cw = PropertyCrosswalk {
            path: "ontology-crosswalk.md".into(),
            title: "研究語彙".into(),
            properties: BTreeMap::new(),
        };
        cw.properties.insert(
            "topic".into(),
            CrosswalkPropertyDef {
                label: Some("トピック".into()),
                value_type: Some("text".into()),
                aliases: vec!["category".into()],
                options: Vec::new(),
            },
        );
        let rendered = render_property_crosswalk(&cw);
        let reparsed = parse_property_crosswalk("ontology-crosswalk.md", &rendered)
            .unwrap()
            .expect("reparsed crosswalk");
        assert_eq!(reparsed.canonical_key_for("category"), "topic");
        // Once merged, category is no longer suggested.
        let after = suggest_property_merges(&objects, Some(&reparsed));
        assert!(!after.iter().any(|s| s.alias_key == "category"));
    }

    #[test]
    fn surgically_updates_markdown_frontmatter_without_touching_body() {
        let src = "---\ntype: research-note\ntitle: 比較メモ\nstatus: 未読\n---\n\n# 本文\nここは変更しない。\n";
        let mut updates = BTreeMap::new();
        updates.insert("status".into(), Some(PropertyValue::Text("引用済".into())));
        updates.insert("topic".into(), Some(PropertyValue::Text("Ontology".into())));
        let updated = update_markdown_frontmatter_props(src, &updates, Some(&["research".into()]));
        assert!(updated.contains("status: \"引用済\""));
        assert!(updated.contains("topic: \"Ontology\""));
        assert!(updated.contains("# 本文\nここは変更しない。\n"));
        assert!(updated.contains("type: \"research-note\""));
    }

    #[test]
    fn finds_related_objects_across_pdf_and_markdown_via_crosswalk_and_tags() {
        let objects = sample_research_objects();
        let pdf = &objects[0];
        let hits = find_related_objects(pdf, &objects, None, 5);
        assert!(!hits.is_empty());
        assert_eq!(hits[0].path, "notes/comparison.md");
        assert!(hits[0].reasons.iter().any(|r| r.contains("#research")));
    }

    #[test]
    fn resolves_japanese_entity_variants_and_synthesizes_golden_record() {
        let mut a = VaultObjectRecord {
            path: "certs/employment.xlsx".into(),
            title: "就労証明書".into(),
            kind: BaseObjectKind::Xlsx,
            doc_type: None,
            sidecar_path: None,
            size_bytes: 10_000,
            modified_epoch: 1_765_000_000,
            tags: Vec::new(),
            properties: BTreeMap::new(),
        };
        a.insert_property(
            "organization",
            PropertyValue::Text("株式会社ソラネ".into()),
            PropertySourceLayer::Credential,
        );
        a.insert_property(
            "status",
            PropertyValue::Text("提出済".into()),
            PropertySourceLayer::Credential,
        );

        let mut b = VaultObjectRecord {
            path: "notes/vendor_memo.md".into(),
            title: "取引先メモ".into(),
            kind: BaseObjectKind::Markdown,
            doc_type: Some("note".into()),
            sidecar_path: None,
            size_bytes: 2_000,
            modified_epoch: 1_764_000_000,
            tags: Vec::new(),
            properties: BTreeMap::new(),
        };
        b.insert_property(
            "organization",
            PropertyValue::Text("㈱ソラネ".into()),
            PropertySourceLayer::Frontmatter,
        );
        b.insert_property(
            "status",
            PropertyValue::Text("確認中".into()),
            PropertySourceLayer::Frontmatter,
        );

        let objects = vec![a, b];
        let clusters = resolve_vault_entities(&objects, None, &["organization"]);
        assert_eq!(clusters.len(), 1);
        assert!(clusters[0].has_variants);
        assert_eq!(clusters[0].canonical_label, "株式会社ソラネ");
        assert_eq!(clusters[0].mentions.len(), 2);

        let golden = synthesize_entity_record(&clusters[0], &objects, None);
        assert_eq!(golden.canonical_label, "株式会社ソラネ");
        assert_eq!(golden.conflicts.len(), 1);
        assert_eq!(golden.conflicts[0].key, "status");
        assert_eq!(
            golden
                .attributes
                .iter()
                .find(|p| p.key == "status")
                .map(|p| p.value.as_str()),
            Some("提出済")
        );
    }

    #[test]
    fn audits_vault_data_health_for_drift_variants_staleness_and_orphans() {
        let mut objects = sample_research_objects();
        // Add an orphan sidecar whose target no longer exists
        objects.push(VaultObjectRecord {
            path: "refs/deleted.pdf.meta.md".into(),
            title: "deleted.pdf.meta.md".into(),
            kind: BaseObjectKind::Markdown,
            doc_type: Some("file-meta".into()),
            sidecar_path: None,
            size_bytes: 120,
            modified_epoch: 1_765_000_000,
            tags: Vec::new(),
            properties: BTreeMap::new(),
        });
        // Add a variant organization across two files
        objects[0].insert_property(
            "organization",
            PropertyValue::Text("株式会社ソラネ".into()),
            PropertySourceLayer::Sidecar,
        );
        objects[1].insert_property(
            "organization",
            PropertyValue::Text("㈱ソラネ".into()),
            PropertySourceLayer::Frontmatter,
        );

        // Simulate 120 days after the PDF's modified_epoch
        let now = 1_765_000_000 + 120 * 86_400;
        let report = audit_vault_data_health(&objects, None, now, 90);
        assert!(report.drift_count >= 1, "should detect unmerged `category`");
        assert_eq!(report.variant_count, 1, "should detect org variant");
        assert!(report.stale_count >= 1, "should detect stale 精読中 PDF");
        assert_eq!(report.orphan_sidecar_count, 1, "should detect orphan sidecar");
    }

    #[test]
    fn plans_entity_unification_builds_lineage_mermaid_and_prefill_payload() {
        let mut objects = sample_research_objects();
        objects[0].insert_property(
            "organization",
            PropertyValue::Text("株式会社ソラネ".into()),
            PropertySourceLayer::Sidecar,
        );
        objects[1].insert_property(
            "organization",
            PropertyValue::Text("㈱ソラネ".into()),
            PropertySourceLayer::Frontmatter,
        );

        let clusters = resolve_vault_entities(&objects, None, &["organization"]);
        assert_eq!(clusters.len(), 1);
        let plan = plan_entity_unification(&clusters[0], "株式会社ソラネ", &objects);
        assert_eq!(plan.unchanged_count, 1);
        assert_eq!(plan.changes.len(), 1);
        assert_eq!(plan.changes[0].path, "notes/comparison.md");
        assert!(!plan.changes[0].is_sidecar);
        assert_eq!(plan.changes[0].new_value, "株式会社ソラネ");

        let lineage = build_vault_lineage(&objects, None);
        assert!(
            lineage
                .edges
                .iter()
                .any(|e| e.kind == LineageEdgeKind::SidecarOf)
        );
        assert!(
            lineage
                .edges
                .iter()
                .any(|e| e.kind == LineageEdgeKind::SharesEntity)
        );
        let impact = impact_analysis_for("refs/ontology_2026.pdf", &lineage);
        assert!(!impact.is_empty());
        let mermaid = render_lineage_mermaid(&impact, 20);
        assert!(mermaid.starts_with("flowchart LR"));
        assert!(mermaid.contains("sidecar_of"));

        let golden = synthesize_entity_record(&clusters[0], &objects, None);
        let payload = golden_record_to_prefill_payload(&golden);
        assert_eq!(payload["data"]["organization"], "株式会社ソラネ");
        assert_eq!(payload["has_conflicts"], true);
    }

    #[test]
    fn parses_ontology_action_and_exports_jsonld_graph() {
        let action_md = "---\ntype: ontology-action\nid: fill-employment-cert\ntitle: 就労証明書を作成\naction_kind: binding_prefill\ntarget_entity_keys: [organization]\nbinding_spec_path: forms/employment.binding.json\ntemplate_path: forms/employment.xlsx\n---\n";
        let action = parse_ontology_action_markdown("actions/employment.md", action_md)
            .unwrap()
            .expect("action should parse");
        assert_eq!(action.id, "fill-employment-cert");
        assert_eq!(action.action_kind, OntologyActionKind::BindingPrefill);

        let mut objects = sample_research_objects();
        objects[0].insert_property(
            "organization",
            PropertyValue::Text("株式会社ソラネ".into()),
            PropertySourceLayer::Sidecar,
        );
        let clusters = resolve_vault_entities(&objects, None, &["organization"]);
        let golden = synthesize_entity_record(&clusters[0], &objects, None);
        let matched = match_actions_for_entity(&golden, &[action]);
        assert_eq!(matched.len(), 1);

        let jsonld = export_ontology_jsonld(&objects, None, &clusters);
        assert_eq!(jsonld["@context"]["schema"], "https://schema.org/");
        let graph = jsonld["@graph"].as_array().unwrap();
        assert!(graph.iter().any(|n| n["@id"] == "vault:refs/ontology_2026.pdf"));
        assert!(graph.iter().any(|n| n["@type"] == "schema:Organization"));
    }

    #[test]
    fn synthesizes_instant_base_groups_rows_and_roundtrips_layout() {
        let mut objects = sample_research_objects();
        objects[0].insert_property(
            "amount",
            PropertyValue::Number(120_000.0),
            PropertySourceLayer::Sidecar,
        );
        objects[0].insert_property(
            "vendor",
            PropertyValue::Text("株式会社ソラネ".into()),
            PropertySourceLayer::Sidecar,
        );
        objects[1].insert_property(
            "amount",
            PropertyValue::Number(80_000.0),
            PropertySourceLayer::Frontmatter,
        );
        objects[1].insert_property(
            "vendor",
            PropertyValue::Text("株式会社ソラネ".into()),
            PropertySourceLayer::Frontmatter,
        );

        let mut spec = synthesize_instant_base(&objects, None);
        assert_eq!(spec.title, "Instant Base");
        assert!(spec.columns.iter().any(|c| c.key == "amount"));
        assert!(spec.columns.iter().any(|c| c.key == "vendor"));
        assert_eq!(suggest_board_group_key(&objects, None), "status");

        spec.layout = BaseViewLayout::Board;
        spec.group_by = Some("status".into());
        let rendered = render_base_view_markdown(&spec);
        let reparsed = parse_base_view_markdown("instant.base.md", &rendered)
            .unwrap()
            .expect("should reparse");
        assert_eq!(reparsed.layout, BaseViewLayout::Board);
        assert_eq!(reparsed.group_by.as_deref(), Some("status"));

        let eval = evaluate_base_view(&objects, &reparsed, None, "");
        let buckets = group_base_rows(&eval, &objects, None, "status");
        assert!(buckets.len() >= 2);
        let total_amount: f64 = buckets
            .iter()
            .filter_map(|b| b.numeric_sums.get("amount"))
            .sum();
        assert!((total_amount - 200_000.0).abs() < 1e-6);

        assert_eq!(
            parse_inline_property_value("amount", "12,500"),
            Some(PropertyValue::Number(12_500.0))
        );
        assert_eq!(
            parse_inline_property_value("code", "00123"),
            Some(PropertyValue::Text("00123".into()))
        );
        assert_eq!(
            parse_inline_property_value("verified", "true"),
            Some(PropertyValue::Bool(true))
        );
        assert_eq!(parse_inline_property_value("status", "   "), None);
    }

    #[test]
    fn builds_extraction_schema_parses_fenced_proposals_and_plans_diffs() {
        let mut objects = sample_research_objects();
        let spec = BaseViewSpec::default_all();
        let bundle = build_extraction_schema_bundle(
            &objects,
            &spec,
            None,
            Some(&["organization".into(), "amount".into(), "status".into()]),
            10,
        );
        assert_eq!(bundle.fields.len(), 3);
        assert_eq!(bundle.fields[1].value_type, "number");
        assert!(!bundle.candidates.is_empty());
        assert!(bundle.prompt_template.contains("organization"));

        let llm_output = r#"```json
[
  {
    "path": "refs/ontology_2026.pdf",
    "properties": { "organization": "株式会社ソラネ", "amount": 150000, "status": "完了" },
    "tags": ["verified"],
    "confidence": 0.92,
    "rationale": "表紙と見積表から抽出"
  }
]
```"#;
        let proposals = parse_extraction_proposals(llm_output).unwrap();
        assert_eq!(proposals.len(), 1);

        // Preserve existing `status` when overwrite_existing = false
        let plan_safe = plan_extraction_diffs(&objects, &proposals, None, false);
        assert_eq!(plan_safe.actionable_docs, 1);
        assert_eq!(plan_safe.overwrite_count, 0);
        assert!(plan_safe.docs[0].is_sidecar);
        assert!(
            plan_safe.docs[0]
                .diffs
                .iter()
                .all(|d| d.key != "status")
        );

        // Allow overwriting existing `status` when overwrite_existing = true
        let plan_overwrite = plan_extraction_diffs(&objects, &proposals, None, true);
        assert_eq!(plan_overwrite.overwrite_count, 1);
        assert!(
            plan_overwrite.docs[0]
                .diffs
                .iter()
                .any(|d| d.key == "status" && d.will_overwrite)
        );
        // Ensure sample_research_objects remains usable
        objects.clear();
        assert!(objects.is_empty());
    }

    #[test]
    fn renders_markdown_report_and_marp_deck_from_base_and_golden_record() {
        let mut objects = sample_research_objects();
        objects[0].insert_property(
            "organization",
            PropertyValue::Text("株式会社ソラネ".into()),
            PropertySourceLayer::Sidecar,
        );
        objects[0].insert_property(
            "amount",
            PropertyValue::Number(120_000.0),
            PropertySourceLayer::Sidecar,
        );
        let spec = synthesize_instant_base(&objects, None);
        let eval = evaluate_base_view(&objects, &spec, None, "");
        let clusters = resolve_vault_entities(&objects, None, &["organization"]);
        let golden = synthesize_entity_record(&clusters[0], &objects, None);

        let report = render_base_markdown_report(&eval, &objects, None, Some(&golden), Some("status"));
        assert!(report.contains("type: generated-report"));
        assert!(report.contains("Golden Entity Record: 株式会社ソラネ"));
        assert!(report.contains("グループ別サマリ"));
        assert!(report.contains("[[refs/ontology_2026.pdf|Dynamic Ontology Survey]]"));

        let deck = render_base_marp_deck(&eval, &objects, None, Some(&golden), Some("status"));
        assert!(deck.contains("marp: true"));
        assert!(deck.contains("## サマリ KPI"));
        assert!(deck.contains("## エンティティ統合ビュー: 株式会社ソラネ"));
        assert!(deck.contains("## 比較一覧 (1/1)"));
    }

    #[test]
    fn queries_vault_ontology_tables_joined_with_external_csv_via_turso_sql() {
        let mut objects = sample_research_objects();
        objects[0].insert_property(
            "organization",
            PropertyValue::Text("株式会社ソラネ".into()),
            PropertySourceLayer::Sidecar,
        );
        objects[0].insert_property(
            "amount",
            PropertyValue::Number(120_000.0),
            PropertySourceLayer::Sidecar,
        );
        objects[1].insert_property(
            "organization",
            PropertyValue::Text("㈱ソラネ".into()),
            PropertySourceLayer::Frontmatter,
        );
        objects[1].insert_property(
            "amount",
            PropertyValue::Number(80_000.0),
            PropertySourceLayer::Frontmatter,
        );
        let clusters = resolve_vault_entities(&objects, None, &["organization"]);
        let mut tables = vault_ontology_to_qtables(&objects, None, &clusters);
        let csv_table = csv_text_to_qtable(
            "organization,actual_spend\n株式会社ソラネ,195000\n",
            100,
        )
        .unwrap();
        tables.push(("actuals".into(), csv_table));

        let sql = "SELECT e.canonical_label, SUM(p.value_num) AS planned, MAX(a.actual_spend) AS actual \
                   FROM vault_entities e \
                   JOIN vault_props p ON p.path = e.path AND p.key = 'amount' \
                   JOIN actuals a ON a.organization = e.canonical_label \
                   GROUP BY e.canonical_label";
        let res = ibis_doc_model::query::sqlite_query_datasets(&tables, sql, &[], 50, 256 * 1024)
            .unwrap();
        assert_eq!(res.rows.len(), 1);
        assert_eq!(res.rows[0][0], serde_json::json!("株式会社ソラネ"));
        assert_eq!(res.rows[0][1].as_f64().unwrap(), 200_000.0);
        assert_eq!(res.rows[0][2].as_f64().unwrap(), 195_000.0);
    }
}

