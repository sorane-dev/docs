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
use std::collections::BTreeMap;

use ibis_doc_model::CellValue;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Error;

mod entity;
mod eval;
mod ontology;
mod parse;
mod report;

pub use entity::*;
pub use eval::*;
pub use ontology::*;
pub use parse::*;
pub use report::*;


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
        self.resolve_value_with_taxonomy(key, crosswalk, None)
    }

    /// Resolve a built-in or dynamic property key using an optional workspace
    /// [`crate::classification_taxonomy::ClassificationTaxonomy`].
    pub fn resolve_value_with_taxonomy(
        &self,
        key: &str,
        crosswalk: Option<&PropertyCrosswalk>,
        taxonomy: Option<&crate::classification_taxonomy::ClassificationTaxonomy>,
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
            "classification" | "sensitivity" => {
                let policy = match taxonomy {
                    Some(tax) => self.effective_classification_with_taxonomy(tax),
                    None => self.effective_classification(),
                };
                return policy.primary_badge_label.map(PropertyValue::Text);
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

    fn collect_classification_tokens(&self) -> Vec<String> {
        let mut raw_tags = self.tags.clone();
        for key in ["classification", "sensitivity", "tlp"] {
            if let Some(prop) = self.properties.get(key) {
                let txt = prop.value.display_text();
                for part in txt.split([',', '、']) {
                    let t = part.trim();
                    if !t.is_empty() {
                        raw_tags.push(t.to_owned());
                    }
                }
            }
        }
        raw_tags
    }

    /// Resolve this object's effective tag-driven classification policy (merging `tags` and any
    /// explicit `classification`/`sensitivity` property) against the built-in classification taxonomy.
    pub fn effective_classification(&self) -> crate::classification_taxonomy::EffectivePolicySummary {
        let taxonomy = crate::classification_taxonomy::ClassificationTaxonomy::builtin_default();
        self.effective_classification_with_taxonomy(&taxonomy)
    }

    /// Resolve this object's effective tag-driven classification policy against a specific
    /// workspace [`crate::classification_taxonomy::ClassificationTaxonomy`].
    pub fn effective_classification_with_taxonomy(
        &self,
        taxonomy: &crate::classification_taxonomy::ClassificationTaxonomy,
    ) -> crate::classification_taxonomy::EffectivePolicySummary {
        let raw_tags = self.collect_classification_tokens();
        taxonomy.resolve_tags(&raw_tags)
    }
}

/// Compute the high-water-mark classification policy across a slice of Vault objects
/// (so reports, Marp decks, and bundles inherit the strictest sensitivity level & safeguards).
pub fn aggregate_vault_classification(
    objects: &[&VaultObjectRecord],
) -> crate::classification_taxonomy::EffectivePolicySummary {
    let taxonomy = crate::classification_taxonomy::ClassificationTaxonomy::builtin_default();
    aggregate_vault_classification_with_taxonomy(objects, &taxonomy)
}

/// Compute the high-water-mark classification policy across a slice of Vault objects
/// using a specific workspace [`crate::classification_taxonomy::ClassificationTaxonomy`].
pub fn aggregate_vault_classification_with_taxonomy(
    objects: &[&VaultObjectRecord],
    taxonomy: &crate::classification_taxonomy::ClassificationTaxonomy,
) -> crate::classification_taxonomy::EffectivePolicySummary {
    let mut combined_tags: Vec<String> = Vec::new();
    for obj in objects {
        combined_tags.extend(obj.collect_classification_tokens());
    }
    taxonomy.resolve_tags(&combined_tags)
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

    #[test]
    fn applies_golden_record_directly_to_xlsx_binding_ir_template() {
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
        let clusters = resolve_vault_entities(&objects, None, &["organization"]);
        let golden = synthesize_entity_record(&clusters[0], &objects, None);

        let book = crate::workbook_assembly::assemble(|template| {
            Ok(vec![(
                "申請書".to_owned(),
                crate::workbook_assembly::table_sheet(
                    template,
                    vec![
                        vec![CellValue::Text("会社名".into()), CellValue::Empty],
                        vec![CellValue::Text("金額".into()), CellValue::Empty],
                    ],
                )?,
            )])
        })
        .unwrap();
        let tpl_bytes = book
            .source
            .save(&book.presentation, crate::SaveOptions::default())
            .unwrap();

        let spec = crate::binding_ir::BindingSpec {
            id: "demo-application-xlsx".into(),
            version: "1.0".into(),
            title: "デモ申請書".into(),
            format: crate::binding_ir::DocumentFormat::Xlsx,
            capability: crate::binding_ir::Capability::ReadWrite,
            matcher: crate::binding_ir::DocumentMatcher {
                sheet: Some("申請書".into()),
                ..Default::default()
            },
            boundaries: Default::default(),
            nodes: vec![
                crate::binding_ir::BindingNode::Field(crate::binding_ir::FieldBinding {
                    path: "organization".into(),
                    label: "会社名".into(),
                    anchors: vec![crate::binding_ir::Anchor::XlsxCell("B1".into())],
                    codec: crate::binding_ir::Codec::Text {
                        preserve_leading_zeros: false,
                    },
                    owner: None,
                    constraints: Default::default(),
                    unsupported_anchors: Vec::new(),
                }),
                crate::binding_ir::BindingNode::Field(crate::binding_ir::FieldBinding {
                    path: "amount".into(),
                    label: "金額".into(),
                    anchors: vec![crate::binding_ir::Anchor::XlsxCell("B2".into())],
                    codec: crate::binding_ir::Codec::Integer,
                    owner: None,
                    constraints: Default::default(),
                    unsupported_anchors: Vec::new(),
                }),
            ],
        };

        let filled =
            apply_golden_record_to_template_bytes("forms/app.xlsx", &tpl_bytes, &spec, &golden, true)
                .unwrap();
        assert_eq!(filled.format, "xlsx");
        assert_eq!(filled.applied_fields, 2);

        let reopened = crate::read_xlsx(&filled.output_bytes).unwrap();
        let extracted = crate::binding_ir::xlsx::extract_sheet(
            &reopened,
            reopened.slides[0].id,
            "filled.xlsx",
            "",
            &spec,
        );
        assert_eq!(extracted.data["organization"], "株式会社ソラネ");
        assert_eq!(extracted.data["amount"], 120_000);
    }

    #[test]
    fn enforces_classification_governance_across_health_ai_extraction_and_deliverables() {
        let mut objects = sample_research_objects();
        // Object 0: sensitive amount WITHOUT classification tag -> flagged by Data Health
        objects[0].insert_property(
            "amount",
            PropertyValue::Number(500_000.0),
            PropertySourceLayer::Sidecar,
        );
        // Object 1: classified as 機密性3 (block_external_ai = true)
        objects[1].tags.push("機密性3".into());

        // Built-in classification column resolves badge label
        let badge = objects[1]
            .resolve_value("classification", None)
            .expect("classification badge should resolve");
        assert!(badge.display_text().contains("機密性3"));

        // Data Health flags Object 0 as UnclassifiedSensitive
        let health = audit_vault_data_health(&objects, None, 1_765_000_000, 90);
        assert_eq!(health.unclassified_sensitive_count, 1);
        assert!(
            health
                .issues
                .iter()
                .any(|i| i.kind == DataHealthIssueKind::UnclassifiedSensitive
                    && i.path.as_deref() == Some("refs/ontology_2026.pdf"))
        );

        // AI extraction automatically excludes block_external_ai documents (Object 1)
        let spec = BaseViewSpec::default_all();
        let bundle = build_extraction_schema_bundle(
            &objects,
            &spec,
            None,
            Some(&["organization".into()]),
            10,
        );
        assert_eq!(bundle.skipped_external_ai_blocked, 1);
        assert!(bundle.candidates.iter().all(|c| c.path != objects[1].path));

        // High-water-mark classification propagates into Markdown reports & Marp decks
        let eval = evaluate_base_view(&objects, &spec, None, "");
        let report = render_base_markdown_report(&eval, &objects, None, None, None);
        assert!(report.contains("classification:"));
        assert!(report.contains("機密区分自動伝播"));
        assert!(report.contains("外部 AI 送信禁止"));

        let deck = render_base_marp_deck(&eval, &objects, None, None, None);
        assert!(deck.contains("header:"));
        assert!(deck.contains("機密区分自動伝播"));
    }

    #[test]
    fn indexes_bundled_research_sample_vault_in_memory_for_web_demo() {
        let sample_files = bundled_research_sample_vault_files();
        let byte_pairs: Vec<(&str, &[u8])> = sample_files
            .iter()
            .map(|(p, s)| (*p, s.as_bytes()))
            .collect();
        let indexed = index_in_memory_vault_files(&byte_pairs);
        assert_eq!(indexed.views.len(), 1);
        assert_eq!(indexed.views[0].path, "research.base.md");
        assert!(indexed.crosswalk.is_some());
        assert_eq!(indexed.actions.len(), 1);
        assert!(indexed.objects.iter().any(|o| o.path == "benchmarks.csv" && o.sidecar_path.is_some()));

        let clusters = resolve_vault_entities(
            &indexed.objects,
            indexed.crosswalk.as_ref(),
            DEFAULT_ENTITY_KEYS,
        );
        assert!(
            clusters
                .iter()
                .any(|c| c.canonical_label == "株式会社ソラネ" && c.has_variants)
        );
    }

    #[test]
    fn applies_custom_workspace_classification_taxonomy_across_ontology_pipeline() {
        let custom_yaml = r##"
schema: sorane.classification.taxonomy.v1
profile: sorane-project
extends:
  - corporate
tags:
  - id: project.secret
    label: プロジェクト秘
    aliases: ["proj-secret"]
    category: confidentiality
    sensitivity_level: restricted
    policy:
      block_external_ai: true
      require_encryption: true
"##;
        let files = vec![(".sorane/classification-tags.yaml", custom_yaml.as_bytes())];
        let taxonomy =
            crate::classification_taxonomy::ClassificationTaxonomy::resolve_from_in_memory_files(
                &files,
            );

        let mut classified = VaultObjectRecord {
            path: "deals/secret-proposal.md".to_owned(),
            title: "次世代案件提案書".to_owned(),
            kind: BaseObjectKind::Markdown,
            doc_type: Some("proposal".to_owned()),
            sidecar_path: None,
            size_bytes: 1200,
            modified_epoch: 1_700_000_000,
            tags: vec!["proj-secret".to_owned()],
            properties: BTreeMap::new(),
        };
        classified.insert_property(
            "amount".to_owned(),
            PropertyValue::Number(500_000.0),
            PropertySourceLayer::Frontmatter,
        );

        let public_doc = VaultObjectRecord {
            path: "deals/public-memo.md".to_owned(),
            title: "公開メモ".to_owned(),
            kind: BaseObjectKind::Markdown,
            doc_type: None,
            sidecar_path: None,
            size_bytes: 300,
            modified_epoch: 1_700_000_000,
            tags: Vec::new(),
            properties: BTreeMap::new(),
        };

        let objects = vec![classified, public_doc];
        let mut spec = synthesize_instant_base(&objects, None);
        spec.columns.push(BaseColumnSpec {
            key: "classification".to_owned(),
            label: Some("機密区分".to_owned()),
        });

        // 1. Live Base view resolves custom alias to canonical label
        let eval = evaluate_base_view_with_taxonomy(&objects, &spec, None, "", Some(&taxonomy));
        let cls_idx = eval
            .columns
            .iter()
            .position(|c| c.key == "classification")
            .unwrap();
        let secret_row = eval
            .rows
            .iter()
            .find(|r| r.path == "deals/secret-proposal.md")
            .unwrap();
        assert_eq!(
            secret_row.cells[cls_idx].as_ref().map(|v| v.display_text()),
            Some("プロジェクト秘".to_owned())
        );

        // 2. Data Health recognizes custom classification so it is NOT flagged as unclassified
        let health = audit_vault_data_health_with_taxonomy(&objects, None, 0, 90, Some(&taxonomy));
        assert_eq!(health.unclassified_sensitive_count, 0);

        // 3. AI extraction bundle blocks custom `block_external_ai: true` documents
        let bundle = build_extraction_schema_bundle_with_taxonomy(
            &objects,
            &spec,
            None,
            Some(&["topic".to_owned()]),
            10,
            Some(&taxonomy),
        );
        assert_eq!(bundle.skipped_external_ai_blocked, 1);
        assert!(
            bundle
                .candidates
                .iter()
                .all(|c| c.path != "deals/secret-proposal.md")
        );

        // 4. Reports & Marp decks propagate custom high-water-mark label
        let report =
            render_base_markdown_report_with_taxonomy(&eval, &objects, None, None, None, Some(&taxonomy));
        assert!(report.contains("プロジェクト秘"));
        assert!(report.contains("外部 AI 送信禁止"));

        let deck =
            render_base_marp_deck_with_taxonomy(&eval, &objects, None, None, None, Some(&taxonomy));
        assert!(deck.contains("プロジェクト秘"));

        // 5. SQL vault_objects materializes custom classification and block_external_ai
        let tables = vault_ontology_to_qtables_with_taxonomy(&objects, None, &[], Some(&taxonomy));
        let (_, obj_table) = tables.iter().find(|(n, _)| n == "vault_objects").unwrap();
        let cls_col = obj_table
            .columns
            .iter()
            .position(|h| h.name == "classification")
            .unwrap();
        let ai_col = obj_table
            .columns
            .iter()
            .position(|h| h.name == "block_external_ai")
            .unwrap();
        let secret_sql_row = obj_table
            .rows
            .iter()
            .find(|r| r[0] == ibis_doc_model::CellValue::Text("deals/secret-proposal.md".to_owned()))
            .unwrap();
        assert_eq!(
            secret_sql_row[cls_col],
            ibis_doc_model::CellValue::Text("プロジェクト秘".to_owned())
        );
        assert_eq!(secret_sql_row[ai_col], ibis_doc_model::CellValue::Bool(true));
    }
}

