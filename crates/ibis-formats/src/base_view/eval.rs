// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use ibis_doc_model::CellValue;
use serde_json::{Map, Value};
use crate::{Error, SaveOptions, workbook_assembly};
use super::*;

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
    evaluate_base_view_with_taxonomy(objects, spec, crosswalk, search_text, None)
}

/// Evaluate a [`BaseViewSpec`] against a list of [`VaultObjectRecord`]s using an optional
/// workspace [`crate::classification_taxonomy::ClassificationTaxonomy`].
pub fn evaluate_base_view_with_taxonomy(
    objects: &[VaultObjectRecord],
    spec: &BaseViewSpec,
    crosswalk: Option<&PropertyCrosswalk>,
    search_text: &str,
    taxonomy: Option<&crate::classification_taxonomy::ClassificationTaxonomy>,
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
                let actual = obj.resolve_value_with_taxonomy(&filter.key, crosswalk, taxonomy);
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
                let va = a.resolve_value_with_taxonomy(&s.key, crosswalk, taxonomy);
                let vb = b.resolve_value_with_taxonomy(&s.key, crosswalk, taxonomy);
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
                    let val = obj.resolve_value_with_taxonomy(&col.key, crosswalk, taxonomy);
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

pub(super) fn parse_filter_op(s: &str) -> Option<BaseFilterOp> {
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

pub(super) fn normalize_obsidian_key(raw: &str) -> String {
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

pub(super) fn extract_obsidian_folder_hints(val: &Value, folders: &mut Vec<String>) {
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

pub(super) fn string_list(val: Option<&Value>) -> Vec<String> {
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

pub(super) fn json_scalar_to_string(val: &Value) -> Option<String> {
    match val {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

pub(super) fn file_stem_title(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".base.md")
        .or_else(|| name.strip_suffix(".base"))
        .or_else(|| name.strip_suffix(".meta.md"))
        .or_else(|| name.rsplit_once('.').map(|(stem, _)| stem))
        .unwrap_or(name)
        .to_owned()
}

pub(super) fn relative_target_ref(sidecar_path: &str, target_path: &str) -> String {
    let sidecar_dir = sidecar_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let target_dir = target_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let target_file = target_path.rsplit('/').next().unwrap_or(target_path);
    if sidecar_dir == target_dir {
        format!("./{target_file}")
    } else {
        format!("/{target_path}")
    }
}

pub(super) fn yaml_quote(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

pub(super) fn sanitize_sheet_name(name: &str) -> String {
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

pub(super) fn split_frontmatter_and_body(markdown: &str) -> (Map<String, Value>, &str) {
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

pub(super) fn write_yaml_kv(out: &mut String, key: &str, value: &Value) {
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

