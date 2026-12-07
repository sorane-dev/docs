// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::{BTreeMap, BTreeSet};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use crate::{Error, okf};
use super::*;
use super::eval::string_list;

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
    GenerateTechReviewDeck,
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
            "generate_tech_review_deck" | "tech_review_deck" | "tech_review" | "arch_deck" => {
                Some(Self::GenerateTechReviewDeck)
            }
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
    #[serde(default)]
    pub skipped_external_ai_blocked: usize,
    pub prompt_template: String,
    pub json_schema: Value,
}

/// Build an [`ExtractionSchemaBundle`] from a [`BaseViewSpec`] (or explicit field overrides)
/// and optional [`PropertyCrosswalk`], selecting documents missing target properties.
/// Documents tagged with `block_external_ai` classification policies are automatically excluded.
pub fn build_extraction_schema_bundle(
    objects: &[VaultObjectRecord],
    view_spec: &BaseViewSpec,
    crosswalk: Option<&PropertyCrosswalk>,
    explicit_fields: Option<&[String]>,
    max_candidates: usize,
) -> ExtractionSchemaBundle {
    build_extraction_schema_bundle_with_taxonomy(
        objects,
        view_spec,
        crosswalk,
        explicit_fields,
        max_candidates,
        None,
    )
}

/// Build an [`ExtractionSchemaBundle`] using an optional workspace
/// [`crate::classification_taxonomy::ClassificationTaxonomy`] for `block_external_ai` filtering.
pub fn build_extraction_schema_bundle_with_taxonomy(
    objects: &[VaultObjectRecord],
    view_spec: &BaseViewSpec,
    crosswalk: Option<&PropertyCrosswalk>,
    explicit_fields: Option<&[String]>,
    max_candidates: usize,
    taxonomy: Option<&crate::classification_taxonomy::ClassificationTaxonomy>,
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
        "classification",
        "sensitivity",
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
    let mut skipped_external_ai_blocked = 0usize;
    for obj in objects {
        if matches!(
            obj.doc_type.as_deref(),
            Some("base-view" | "ontology-crosswalk" | "ontology-action" | "file-meta")
        ) {
            continue;
        }
        let policy = match taxonomy {
            Some(tax) => obj.effective_classification_with_taxonomy(tax),
            None => obj.effective_classification(),
        };
        if policy.block_external_ai {
            skipped_external_ai_blocked += 1;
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
        skipped_external_ai_blocked,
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

