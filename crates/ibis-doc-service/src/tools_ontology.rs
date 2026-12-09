// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Dynamic Ontology, Live Base Query, Entity Resolution, and Data Health MCP tools.
//!
//! Exposes 5 deterministic, `--allow-dir`-bounded tools for Coding Agents and Assistant:
//! - `app_get_vault_ontology_summary`
//! - `app_query_vault_base`
//! - `app_get_vault_entity_clusters`
//! - `app_get_vault_data_health`
//! - `app_apply_vault_crosswalk_alias`

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use ibis_formats::base_view::{
    BaseObjectKind, BaseSortSpec, BaseViewSpec, CrosswalkPropertyDef, DEFAULT_ENTITY_KEYS,
    FileMetaSidecar, OntologyActionKind, OntologyActionSpec, PropertyCrosswalk,
    PropertySourceLayer, PropertyValue, SortDirection, VaultObjectRecord,
    audit_vault_data_health_with_taxonomy, build_extraction_schema_bundle_with_taxonomy,
    build_vault_lineage, collect_observed_property_keys, default_sidecar_path,
    evaluate_base_view_with_taxonomy, export_base_view_xlsx, export_ontology_jsonld,
    extract_csv_lightweight_meta, extract_markdown_frontmatter_props,
    extract_ooxml_lightweight_meta, extract_pdf_lightweight_meta, golden_record_to_prefill_payload,
    impact_analysis_for, is_sidecar_meta_path, match_actions_for_entity, normalize_key,
    parse_base_view_markdown, parse_extraction_proposals, parse_file_meta_sidecar,
    parse_obsidian_base_yaml, parse_ontology_action_markdown, parse_property_crosswalk,
    plan_entity_unification, plan_extraction_diffs, render_base_markdown_report_with_taxonomy,
    render_base_marp_deck_with_taxonomy, render_file_meta_sidecar, render_lineage_mermaid,
    render_property_crosswalk, render_vault_tech_review_deck, resolve_vault_entities,
    suggest_property_merges,
    synthesize_entity_record, synthesize_instant_base, update_markdown_frontmatter_props,
};
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm"))]
use ibis_formats::base_view::{csv_text_to_qtable, vault_ontology_to_qtables_with_taxonomy};
use ibis_formats::classification_taxonomy::ClassificationTaxonomy;
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, integer, object, string};
use crate::error::ToolError;
use crate::paths;
use crate::service::{Args, Service};

const MAX_SCAN_FILES: usize = 2_000;
const MAX_SCAN_DEPTH: usize = 12;

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "app_get_vault_ontology_summary",
            description: "Inspect a Vault folder under allowed directories and return its multi-format object counts, observed properties, saved Base Views (*.base.md / .base), active PropertyCrosswalk, and dynamic merge suggestions.",
            access: Access::Read,
            returns_content: true,
            schema: &schema_vault_folder_only,
            run: get_ontology_summary,
        },
        Tool {
            name: "app_query_vault_base",
            description: "Query multi-format Vault objects (Markdown, PDF, XLSX, DOCX, CSV, XML, VC) using a named Base View or ad-hoc kind/folder/search/sort criteria with Crosswalk resolution and column summaries.",
            access: Access::Read,
            returns_content: true,
            schema: &schema_query_base,
            run: query_base,
        },
        Tool {
            name: "app_get_vault_entity_clusters",
            description: "Run cross-Vault Entity Resolution across Markdown, PDF, XLSX, and CSV files to cluster equivalent names/organizations/topics (including Japanese corporate variants), detect surface-form variants, and synthesize Golden Entity Records and Binding IR prefill payloads.",
            access: Access::Read,
            returns_content: true,
            schema: &schema_entity_clusters,
            run: get_entity_clusters,
        },
        Tool {
            name: "app_get_vault_data_health",
            description: "Audit a Vault folder for schema drift (unmerged synonym properties), entity surface-form variants, stale in-progress documents, and orphan sidecar metadata notes.",
            access: Access::Read,
            returns_content: true,
            schema: &schema_data_health,
            run: get_data_health,
        },
        Tool {
            name: "app_get_vault_lineage",
            description: "Build a typed Data Lineage graph across sidecars, Crosswalk mappings, submission receipts, and shared entities, with optional impact analysis for a specific target_path and Mermaid flowchart output.",
            access: Access::Read,
            returns_content: true,
            schema: &schema_lineage,
            run: get_lineage,
        },
        Tool {
            name: "app_list_vault_ontology_actions",
            description: "List declarative OKF `type: ontology-action` definitions in a Vault and optionally match applicable actions + prefill payload for a resolved entity canonical_id.",
            access: Access::Read,
            returns_content: true,
            schema: &schema_list_actions,
            run: list_ontology_actions,
        },
        Tool {
            name: "app_export_vault_ontology_jsonld",
            description: "Export the Vault's dynamic ontology (Crosswalk vocabulary, multi-format objects, and resolved entity clusters) as standard JSON-LD (@context + @graph) aligned with Schema.org and Dublin Core.",
            access: Access::Read,
            returns_content: true,
            schema: &schema_vault_folder_only,
            run: export_vault_jsonld,
        },
        Tool {
            name: "app_prepare_vault_extraction_schema",
            description: "Inspect a Vault folder and build a schema-driven AI extraction bundle (target fields, candidate files missing properties, JSON Schema, and prompt template) for non-destructive frontmatter / *.meta.md sidecar enrichment.",
            access: Access::Read,
            returns_content: true,
            schema: &schema_prepare_extraction,
            run: prepare_extraction_schema,
        },
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm"))]
        Tool {
            name: "app_query_vault_sql",
            description: "Run a read-only SQLite/Turso SELECT query across materialized Vault ontology tables (`vault_objects`, `vault_props`, `vault_entities`) and optional external CSV datasets under --allow-dir.",
            access: Access::Read,
            returns_content: true,
            schema: &schema_query_vault_sql,
            run: query_vault_sql,
        },
        Tool {
            name: "app_apply_vault_crosswalk_alias",
            description: "Persist an approved dynamic Crosswalk alias mapping (alias_key -> canonical_key) into the Vault's OKF `type: ontology-crosswalk` Markdown note under allowed directories.",
            access: Access::File,
            returns_content: false,
            schema: &schema_apply_crosswalk,
            run: apply_crosswalk_alias,
        },
        Tool {
            name: "app_unify_vault_entity_variants",
            description: "Preview (dry_run=true, default) or deterministically apply (dry_run=false) entity variant unification across Markdown frontmatter and non-destructive .meta.md sidecars.",
            access: Access::File,
            returns_content: true,
            schema: &schema_unify_variants,
            run: unify_entity_variants,
        },
        Tool {
            name: "app_apply_vault_sidecar_extraction",
            description: "Preview (dry_run=true, default) or apply (dry_run=false) AI-proposed structured metadata extractions to Markdown frontmatter and non-destructive *.meta.md sidecar notes with field-level diff review.",
            access: Access::File,
            returns_content: true,
            schema: &schema_apply_extraction,
            run: apply_sidecar_extraction,
        },
        Tool {
            name: "app_execute_vault_ontology_action",
            description: "Preview (dry_run=true, default) or execute (dry_run=false) a declarative OKF `type: ontology-action` (or built-in action kind: binding_prefill, export_base_xlsx, generate_markdown_report, generate_marp_deck) against a Vault and optional entity canonical_id, writing a new deliverable file without overwriting existing files.",
            access: Access::File,
            returns_content: true,
            schema: &schema_execute_action,
            run: execute_ontology_action,
        },
        Tool {
            name: "app_export_vault_base_xlsx",
            description: "Evaluate a Vault Base View query and export the resulting multi-format table to a new Excel/Google-Sheets-compatible .xlsx file under allowed directories (refuses to overwrite existing files).",
            access: Access::File,
            returns_content: false,
            schema: &schema_export_base_xlsx,
            run: export_vault_base_xlsx,
        },
    ]
}

// ---------------------------------------------------------------------------
// JSON Schemas
// ---------------------------------------------------------------------------

fn schema_vault_folder_only() -> Value {
    object(
        &[(
            "vault_dir",
            string("Absolute path to the Vault or working folder under --allow-dir."),
        )],
        &["vault_dir"],
    )
}

fn schema_query_base() -> Value {
    object(
        &[
            (
                "vault_dir",
                string("Absolute path to the Vault or working folder under --allow-dir."),
            ),
            (
                "view_path",
                string("Optional Vault-relative path to a *.base.md or .base view definition."),
            ),
            (
                "kind",
                string("Optional file kind filter: markdown, pdf, xlsx, docx, pptx, csv, xml, credential."),
            ),
            (
                "folder",
                string("Optional Vault-relative subfolder filter (e.g. 'refs')."),
            ),
            (
                "search",
                string("Optional free-text search across title, path, tags, and properties."),
            ),
            (
                "sort_key",
                string("Optional property key to sort by (default: updated_at)."),
            ),
            (
                "sort_dir",
                string("Optional sort direction: 'asc' or 'desc' (default: desc)."),
            ),
            (
                "limit",
                integer("Maximum rows to return (default: 100, max: 500)."),
            ),
        ],
        &["vault_dir"],
    )
}

fn schema_entity_clusters() -> Value {
    object(
        &[
            (
                "vault_dir",
                string("Absolute path to the Vault or working folder under --allow-dir."),
            ),
            (
                "property_keys",
                json!({
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Property keys to cluster (default: ['organization', 'author', 'topic'])."
                }),
            ),
            (
                "variants_only",
                json!({
                    "type": "boolean",
                    "description": "If true, return only clusters with 2+ distinct surface-form variants."
                }),
            ),
            (
                "include_golden_records",
                json!({
                    "type": "boolean",
                    "description": "If true (default), attach synthesized GoldenEntityRecord with attribute provenance and conflicts."
                }),
            ),
        ],
        &["vault_dir"],
    )
}

fn schema_data_health() -> Value {
    object(
        &[
            (
                "vault_dir",
                string("Absolute path to the Vault or working folder under --allow-dir."),
            ),
            (
                "stale_days",
                integer("Days without updates before an in-progress item is flagged stale (default: 90)."),
            ),
        ],
        &["vault_dir"],
    )
}

fn schema_apply_crosswalk() -> Value {
    object(
        &[
            (
                "vault_dir",
                string("Absolute path to the Vault or working folder under --allow-dir."),
            ),
            (
                "canonical_key",
                string("Canonical property key (e.g. 'topic', 'status', 'organization')."),
            ),
            (
                "alias_key",
                string("Observed alias key to merge into canonical_key (e.g. 'category', '分類')."),
            ),
            (
                "label",
                string("Optional human-readable display label for canonical_key."),
            ),
        ],
        &["vault_dir", "canonical_key", "alias_key"],
    )
}

fn schema_lineage() -> Value {
    object(
        &[
            (
                "vault_dir",
                string("Absolute path to the Vault or working folder under --allow-dir."),
            ),
            (
                "target_path",
                string("Optional Vault-relative file path to scope impact analysis."),
            ),
            (
                "include_mermaid",
                json!({
                    "type": "boolean",
                    "description": "If true (default), include a Mermaid flowchart LR diagram string."
                }),
            ),
        ],
        &["vault_dir"],
    )
}

fn schema_unify_variants() -> Value {
    object(
        &[
            (
                "vault_dir",
                string("Absolute path to the Vault or working folder under --allow-dir."),
            ),
            (
                "canonical_id",
                string("Cluster canonical_id returned by app_get_vault_entity_clusters or app_get_vault_data_health."),
            ),
            (
                "canonical_label",
                string("Optional target canonical label to unify into (defaults to cluster's recommended label)."),
            ),
            (
                "dry_run",
                json!({
                    "type": "boolean",
                    "description": "If true (default), only return the deterministic diff plan without writing files."
                }),
            ),
        ],
        &["vault_dir", "canonical_id"],
    )
}

fn schema_list_actions() -> Value {
    object(
        &[
            (
                "vault_dir",
                string("Absolute path to the Vault or working folder under --allow-dir."),
            ),
            (
                "canonical_id",
                string("Optional entity canonical_id to match applicable actions and return a prefill_payload."),
            ),
        ],
        &["vault_dir"],
    )
}

fn schema_export_base_xlsx() -> Value {
    object(
        &[
            (
                "vault_dir",
                string("Absolute path to the Vault or working folder under --allow-dir."),
            ),
            (
                "output_path",
                string("Destination .xlsx file path under --allow-dir (must not already exist)."),
            ),
            (
                "view_path",
                string("Optional Vault-relative path to a *.base.md or .base view definition."),
            ),
            (
                "kind",
                string("Optional file kind filter: markdown, pdf, xlsx, docx, pptx, csv, xml, credential."),
            ),
            (
                "folder",
                string("Optional Vault-relative subfolder filter."),
            ),
            (
                "search",
                string("Optional free-text search filter."),
            ),
        ],
        &["vault_dir", "output_path"],
    )
}

// ---------------------------------------------------------------------------
// Vault lightweight scanner (bounded, read-only, no external DB dependency)
// ---------------------------------------------------------------------------

struct ScannedVault {
    objects: Vec<VaultObjectRecord>,
    views: Vec<BaseViewSpec>,
    crosswalk: Option<PropertyCrosswalk>,
    actions: Vec<OntologyActionSpec>,
    taxonomy: ClassificationTaxonomy,
    truncated: bool,
}

fn resolve_vault_dir(service: &Service, args: &Value) -> Result<PathBuf, ToolError> {
    let raw = args.str_arg("vault_dir")?;
    let dir = paths::resolve_output_dir(&service.allow_dirs, raw)?;
    if !dir.is_dir() {
        return Err(ToolError::invalid(format!(
            "{} is not an existing directory",
            paths::shown(&dir)
        )));
    }
    Ok(dir)
}

fn scan_vault_folder(root: &Path) -> ScannedVault {
    let mut files = Vec::new();
    let mut truncated = false;
    collect_files_recursive(root, root, 0, &mut files, &mut truncated);
    files.sort();

    let mut views = Vec::new();
    let mut sidecars: BTreeMap<String, FileMetaSidecar> = BTreeMap::new();
    let mut merged_cw: Option<PropertyCrosswalk> = None;
    let mut actions = Vec::new();

    struct RawItem {
        relative: String,
        kind: BaseObjectKind,
        doc_type: Option<String>,
        title: Option<String>,
        tags: Vec<String>,
        props: BTreeMap<String, PropertyValue>,
        size_bytes: u64,
        modified_epoch: u64,
    }

    let mut raw_items = Vec::with_capacity(files.len());
    for (relative, full_path) in files {
        let Ok(md) = std::fs::metadata(&full_path) else {
            continue;
        };
        let size_bytes = md.len();
        let modified_epoch = md
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let ext = full_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let kind = BaseObjectKind::from_path(&relative);

        let mut doc_type = None;
        let mut title = None;
        let mut tags = Vec::new();
        let mut props = BTreeMap::new();

        if matches!(ext.as_str(), "md" | "markdown") && size_bytes <= 2 * 1024 * 1024 {
            if let Ok(content) = std::fs::read_to_string(&full_path) {
                let (dt, t, tg, fm_props) = extract_markdown_frontmatter_props(&content);
                doc_type = dt;
                title = t;
                tags = tg;
                props = fm_props;
                if let Ok(Some(bv)) = parse_base_view_markdown(&relative, &content) {
                    views.push(bv);
                }
                if let Ok(Some(sc)) = parse_file_meta_sidecar(&relative, &content) {
                    sidecars.insert(sc.target_path.clone(), sc);
                }
                if let Ok(Some(cw)) = parse_property_crosswalk(&relative, &content) {
                    match &mut merged_cw {
                        Some(existing) => existing.merge(&cw),
                        None => merged_cw = Some(cw),
                    }
                }
                if let Ok(Some(act)) = parse_ontology_action_markdown(&relative, &content) {
                    actions.push(act);
                }
            }
        } else if ext == "base" && size_bytes <= 512 * 1024 {
            if let Ok(content) = std::fs::read_to_string(&full_path) {
                if let Ok(bv) = parse_obsidian_base_yaml(&relative, &content) {
                    title = Some(bv.title.clone());
                    doc_type = Some("base-view".to_owned());
                    views.push(bv);
                }
            }
        } else {
            match kind {
                BaseObjectKind::Pdf if size_bytes > 0 && size_bytes <= 16 * 1024 * 1024 => {
                    if let Ok(bytes) = std::fs::read(&full_path) {
                        props = extract_pdf_lightweight_meta(&bytes);
                        if let Some(PropertyValue::Text(t)) = props.get("title") {
                            title = Some(t.clone());
                        }
                    }
                }
                BaseObjectKind::Xlsx | BaseObjectKind::Docx | BaseObjectKind::Pptx
                    if size_bytes > 0
                        && size_bytes <= 32 * 1024 * 1024
                        && matches!(ext.as_str(), "xlsx" | "xlsm" | "docx" | "pptx") =>
                {
                    if let Ok(bytes) = std::fs::read(&full_path) {
                        props = extract_ooxml_lightweight_meta(&bytes, kind);
                        if let Some(PropertyValue::Text(t)) = props.get("title") {
                            title = Some(t.clone());
                        }
                    }
                }
                BaseObjectKind::Csv if size_bytes > 0 => {
                    if let Some(prefix) = read_prefix(&full_path, 64 * 1024) {
                        props = extract_csv_lightweight_meta(&prefix);
                    }
                }
                _ => {}
            }
        }

        raw_items.push(RawItem {
            relative,
            kind,
            doc_type,
            title,
            tags,
            props,
            size_bytes,
            modified_epoch,
        });
    }

    views.sort_by(|a, b| a.title.cmp(&b.title).then_with(|| a.path.cmp(&b.path)));

    let mut objects = Vec::with_capacity(raw_items.len());
    for item in raw_items {
        let fallback_title = item
            .relative
            .rsplit('/')
            .next()
            .unwrap_or(&item.relative)
            .to_owned();
        let mut tags_set: BTreeSet<String> = item.tags.into_iter().collect();
        let mut rec = VaultObjectRecord {
            path: item.relative.clone(),
            title: item.title.unwrap_or(fallback_title),
            kind: item.kind,
            doc_type: item.doc_type,
            sidecar_path: None,
            size_bytes: item.size_bytes,
            modified_epoch: item.modified_epoch,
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

    actions.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.path.cmp(&b.path)));
    let taxonomy = ClassificationTaxonomy::resolve_for_dir(Some(root), None);
    ScannedVault {
        objects,
        views,
        crosswalk: merged_cw,
        actions,
        taxonomy,
        truncated,
    }
}

fn collect_files_recursive(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<(String, PathBuf)>,
    truncated: &mut bool,
) {
    if depth > MAX_SCAN_DEPTH || out.len() >= MAX_SCAN_FILES {
        *truncated = true;
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') || name_str == "node_modules" || name_str == "target" {
            continue;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            collect_files_recursive(root, &path, depth + 1, out, truncated);
        } else if ft.is_file() {
            if out.len() >= MAX_SCAN_FILES {
                *truncated = true;
                return;
            }
            if let Ok(rel) = path.strip_prefix(root) {
                let rel_str = rel
                    .components()
                    .filter_map(|c| c.as_os_str().to_str())
                    .collect::<Vec<_>>()
                    .join("/");
                if !rel_str.is_empty() {
                    out.push((rel_str, path));
                }
            }
        }
    }
}

fn read_prefix(path: &Path, limit: usize) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::with_capacity(limit.min(64 * 1024));
    file.take(limit as u64).read_to_end(&mut buf).ok()?;
    Some(buf)
}

// ---------------------------------------------------------------------------
// Tool Handlers
// ---------------------------------------------------------------------------

fn get_ontology_summary(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let root = resolve_vault_dir(service, args)?;
    let scanned = scan_vault_folder(&root);

    let mut kind_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    for obj in &scanned.objects {
        *kind_counts.entry(obj.kind.as_str()).or_default() += 1;
    }
    let observed = collect_observed_property_keys(&scanned.objects, scanned.crosswalk.as_ref());
    let suggestions = suggest_property_merges(&scanned.objects, scanned.crosswalk.as_ref());

    Ok(json!({
        "vault_dir": paths::shown(&root),
        "total_objects": scanned.objects.len(),
        "truncated": scanned.truncated,
        "kind_counts": kind_counts,
        "observed_properties": observed.into_iter().map(|(k, c)| json!({"key": k, "count": c})).collect::<Vec<_>>(),
        "base_views": scanned.views.iter().map(|v| json!({"path": v.path, "title": v.title})).collect::<Vec<_>>(),
        "crosswalk": scanned.crosswalk,
        "merge_suggestions": suggestions.into_iter().map(|s| json!({
            "alias_key": s.alias_key,
            "canonical_key": s.canonical_key,
            "reason": s.reason,
            "affected_count": s.affected_count,
        })).collect::<Vec<_>>(),
    }))
}

fn query_base(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let root = resolve_vault_dir(service, args)?;
    let scanned = scan_vault_folder(&root);

    let mut spec = args
        .opt_str("view_path")?
        .and_then(|vp| scanned.views.iter().find(|v| v.path == vp))
        .cloned()
        .unwrap_or_else(BaseViewSpec::default_all);

    if let Some(kind_str) = args.opt_str("kind")? {
        let kind = BaseObjectKind::parse_str(kind_str)
            .ok_or_else(|| ToolError::invalid(format!("unknown kind: {kind_str}")))?;
        spec.source.kinds = vec![kind];
    }
    if let Some(folder) = args.opt_str("folder")? {
        if !folder.trim().is_empty() {
            spec.source.folders = vec![folder.trim().to_owned()];
        }
    }
    if let Some(sort_key) = args.opt_str("sort_key")? {
        let dir = match args
            .opt_str("sort_dir")?
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("asc") => SortDirection::Asc,
            _ => SortDirection::Desc,
        };
        spec.sort = vec![BaseSortSpec {
            key: normalize_key(sort_key),
            dir,
        }];
    }

    let search = args.opt_str("search")?.unwrap_or("");
    let limit = args.opt_usize("limit")?.unwrap_or(100).clamp(1, 500);
    let result = evaluate_base_view_with_taxonomy(
        &scanned.objects,
        &spec,
        scanned.crosswalk.as_ref(),
        search,
        Some(&scanned.taxonomy),
    );

    let rows_json: Vec<Value> = result
        .rows
        .iter()
        .take(limit)
        .map(|row| {
            let mut cells = serde_json::Map::new();
            for (col, val) in result.columns.iter().zip(&row.cells) {
                if let Some(v) = val {
                    cells.insert(col.key.clone(), v.to_json());
                }
            }
            json!({
                "path": row.path,
                "title": row.title,
                "kind": row.kind.as_str(),
                "doc_type": row.doc_type,
                "sidecar_path": row.sidecar_path,
                "cells": cells,
            })
        })
        .collect();

    Ok(json!({
        "title": result.title,
        "total_objects": result.total_objects,
        "matched_count": result.rows.len(),
        "returned_count": rows_json.len(),
        "columns": result.columns,
        "summaries": result.summaries.iter().map(|s| json!({
            "key": s.key,
            "non_empty_count": s.non_empty_count,
            "numeric_count": s.numeric_count,
            "sum": s.sum,
            "avg": s.avg,
        })).collect::<Vec<_>>(),
        "rows": rows_json,
    }))
}

fn get_entity_clusters(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let root = resolve_vault_dir(service, args)?;
    let scanned = scan_vault_folder(&root);

    let custom_keys: Vec<String> = args
        .get("property_keys")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let key_refs: Vec<&str> = if custom_keys.is_empty() {
        DEFAULT_ENTITY_KEYS.to_vec()
    } else {
        custom_keys.iter().map(String::as_str).collect()
    };
    let variants_only = args.opt_bool("variants_only")?.unwrap_or(false);
    let include_golden = args.opt_bool("include_golden_records")?.unwrap_or(true);

    let mut clusters = resolve_vault_entities(&scanned.objects, scanned.crosswalk.as_ref(), &key_refs);
    if variants_only {
        clusters.retain(|c| c.has_variants);
    }

    let items: Vec<Value> = clusters
        .iter()
        .take(200)
        .map(|cluster| {
            let golden = include_golden.then(|| {
                synthesize_entity_record(cluster, &scanned.objects, scanned.crosswalk.as_ref())
            });
            let prefill_payload = golden.as_ref().map(golden_record_to_prefill_payload);
            json!({
                "cluster": cluster,
                "golden_record": golden,
                "prefill_payload": prefill_payload,
            })
        })
        .collect();

    Ok(json!({
        "vault_dir": paths::shown(&root),
        "cluster_count": clusters.len(),
        "variant_cluster_count": clusters.iter().filter(|c| c.has_variants).count(),
        "items": items,
    }))
}

fn get_data_health(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let root = resolve_vault_dir(service, args)?;
    let scanned = scan_vault_folder(&root);
    let stale_days = args.opt_usize("stale_days")?.unwrap_or(90) as u64;
    let now_epoch = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let report = audit_vault_data_health_with_taxonomy(
        &scanned.objects,
        scanned.crosswalk.as_ref(),
        now_epoch,
        stale_days,
        Some(&scanned.taxonomy),
    );
    Ok(json!({
        "vault_dir": paths::shown(&root),
        "stale_days": stale_days,
        "report": report,
    }))
}

fn get_lineage(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let root = resolve_vault_dir(service, args)?;
    let scanned = scan_vault_folder(&root);
    let graph = build_vault_lineage(&scanned.objects, scanned.crosswalk.as_ref());
    let target_path = args
        .opt_str("target_path")?
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let edges = match target_path {
        Some(target) => impact_analysis_for(target, &graph),
        None => graph.edges.clone(),
    };
    let include_mermaid = args.opt_bool("include_mermaid")?.unwrap_or(true);
    let mermaid = include_mermaid.then(|| render_lineage_mermaid(&edges, 64));
    Ok(json!({
        "vault_dir": paths::shown(&root),
        "target_path": target_path,
        "node_count": graph.node_count,
        "edge_count": edges.len(),
        "edges": edges,
        "mermaid": mermaid,
    }))
}

fn apply_crosswalk_alias(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let root = resolve_vault_dir(service, args)?;
    let canonical = normalize_key(args.str_arg("canonical_key")?);
    let alias = normalize_key(args.str_arg("alias_key")?);
    if canonical.is_empty() || alias.is_empty() || canonical == alias {
        return Err(ToolError::invalid(
            "canonical_key and alias_key must be non-empty and distinct",
        ));
    }
    let label = args
        .opt_str("label")?
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let scanned = scan_vault_folder(&root);
    let target_rel = scanned
        .crosswalk
        .as_ref()
        .map(|cw| cw.path.clone())
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "ontology-crosswalk.md".to_owned());
    let full_path = root.join(&target_rel);
    let mut cw = std::fs::read_to_string(&full_path)
        .ok()
        .and_then(|txt| parse_property_crosswalk(&target_rel, &txt).ok().flatten())
        .unwrap_or_else(|| PropertyCrosswalk {
            path: target_rel.clone(),
            title: "Vault 共通語彙 (Crosswalk)".to_owned(),
            properties: BTreeMap::new(),
        });

    let entry = cw
        .properties
        .entry(canonical.clone())
        .or_insert_with(|| CrosswalkPropertyDef {
            label: label.map(str::to_owned),
            value_type: None,
            aliases: Vec::new(),
            options: Vec::new(),
        });
    if entry.label.is_none() {
        entry.label = label.map(str::to_owned);
    }
    if !entry.aliases.contains(&alias) {
        entry.aliases.push(alias.clone());
    }
    let aliases = entry.aliases.clone();

    let rendered = render_property_crosswalk(&cw);
    std::fs::write(&full_path, rendered.as_bytes())
        .map_err(|err| ToolError::new("io_error", format!("failed to write crosswalk: {err}")))?;

    Ok(json!({
        "saved_path": target_rel,
        "canonical_key": canonical,
        "alias_key": alias,
        "aliases": aliases,
    }))
}

fn unify_entity_variants(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let root = resolve_vault_dir(service, args)?;
    let canonical_id = args.str_arg("canonical_id")?.trim();
    if canonical_id.is_empty() {
        return Err(ToolError::invalid("canonical_id must be non-empty"));
    }
    let dry_run = args.opt_bool("dry_run")?.unwrap_or(true);
    let scanned = scan_vault_folder(&root);
    let clusters =
        resolve_vault_entities(&scanned.objects, scanned.crosswalk.as_ref(), DEFAULT_ENTITY_KEYS);
    let Some(cluster) = clusters.iter().find(|c| c.canonical_id == canonical_id) else {
        return Err(ToolError::invalid(format!(
            "entity cluster not found: {canonical_id}"
        )));
    };
    let target_label = args
        .opt_str("canonical_label")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(cluster.canonical_label.as_str());
    let plan = plan_entity_unification(cluster, target_label, &scanned.objects);

    let mut applied_count = 0usize;
    if !dry_run {
        for change in &plan.changes {
            let full_path = root.join(&change.target_write_path);
            if !change.is_sidecar {
                let existing = std::fs::read_to_string(&full_path).map_err(|err| {
                    ToolError::new("io_error", format!("failed to read {}: {err}", change.path))
                })?;
                let mut updates = BTreeMap::new();
                updates.insert(
                    change.property_key.clone(),
                    Some(PropertyValue::Text(change.new_value.clone())),
                );
                let updated = update_markdown_frontmatter_props(&existing, &updates, None);
                std::fs::write(&full_path, updated.as_bytes()).map_err(|err| {
                    ToolError::new("io_error", format!("failed to write {}: {err}", change.path))
                })?;
                applied_count += 1;
            } else {
                let existing_text = std::fs::read_to_string(&full_path).ok();
                let mut sidecar = existing_text
                    .as_deref()
                    .and_then(|txt| {
                        parse_file_meta_sidecar(&change.target_write_path, txt)
                            .ok()
                            .flatten()
                    })
                    .unwrap_or_else(|| FileMetaSidecar {
                        sidecar_path: change.target_write_path.clone(),
                        target_path: change.path.clone(),
                        target_sha256: None,
                        title: None,
                        tags: Vec::new(),
                        properties: BTreeMap::new(),
                    });
                sidecar.properties.insert(
                    change.property_key.clone(),
                    PropertyValue::Text(change.new_value.clone()),
                );
                if let Some(parent) = full_path.parent() {
                    std::fs::create_dir_all(parent).map_err(|err| {
                        ToolError::new("io_error", format!("failed to create dir: {err}"))
                    })?;
                }
                let rendered = render_file_meta_sidecar(&sidecar, existing_text.as_deref());
                std::fs::write(&full_path, rendered.as_bytes()).map_err(|err| {
                    ToolError::new(
                        "io_error",
                        format!("failed to write {}: {err}", change.target_write_path),
                    )
                })?;
                applied_count += 1;
            }
        }
    }

    Ok(json!({
        "vault_dir": paths::shown(&root),
        "dry_run": dry_run,
        "applied_count": applied_count,
        "plan": plan,
    }))
}

fn list_ontology_actions(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let root = resolve_vault_dir(service, args)?;
    let scanned = scan_vault_folder(&root);
    let canonical_id = args
        .opt_str("canonical_id")?
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut matched_actions = scanned.actions.clone();
    let mut prefill_payload: Option<Value> = None;
    if let Some(cid) = canonical_id {
        let clusters = resolve_vault_entities(
            &scanned.objects,
            scanned.crosswalk.as_ref(),
            DEFAULT_ENTITY_KEYS,
        );
        let Some(cluster) = clusters.iter().find(|c| c.canonical_id == cid) else {
            return Err(ToolError::invalid(format!("entity cluster not found: {cid}")));
        };
        let golden = synthesize_entity_record(cluster, &scanned.objects, scanned.crosswalk.as_ref());
        matched_actions = match_actions_for_entity(&golden, &scanned.actions);
        prefill_payload = Some(golden_record_to_prefill_payload(&golden));
    }

    Ok(json!({
        "vault_dir": paths::shown(&root),
        "canonical_id": canonical_id,
        "action_count": matched_actions.len(),
        "actions": matched_actions,
        "builtin_actions": [
            {"id": "unify_variants", "tool": "app_unify_vault_entity_variants"},
            {"id": "export_base_xlsx", "tool": "app_export_vault_base_xlsx"},
            {"id": "export_jsonld", "tool": "app_export_vault_ontology_jsonld"}
        ],
        "prefill_payload": prefill_payload,
    }))
}

fn export_vault_jsonld(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let root = resolve_vault_dir(service, args)?;
    let scanned = scan_vault_folder(&root);
    let clusters = resolve_vault_entities(
        &scanned.objects,
        scanned.crosswalk.as_ref(),
        DEFAULT_ENTITY_KEYS,
    );
    let jsonld = export_ontology_jsonld(&scanned.objects, scanned.crosswalk.as_ref(), &clusters);
    Ok(json!({
        "vault_dir": paths::shown(&root),
        "object_count": scanned.objects.len(),
        "entity_cluster_count": clusters.len(),
        "jsonld": jsonld,
    }))
}

fn export_vault_base_xlsx(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let root = resolve_vault_dir(service, args)?;
    let out_raw = args.str_arg("output_path")?;
    let out_path = paths::resolve(&service.allow_dirs, out_raw, &["xlsx"], false)?;
    if out_path.exists() {
        return Err(ToolError::invalid(format!(
            "output file already exists (refusing to overwrite): {}",
            paths::shown(&out_path)
        )));
    }

    let scanned = scan_vault_folder(&root);
    let mut spec = args
        .opt_str("view_path")?
        .and_then(|vp| scanned.views.iter().find(|v| v.path == vp))
        .cloned()
        .unwrap_or_else(BaseViewSpec::default_all);
    if let Some(kind_str) = args.opt_str("kind")? {
        let kind = BaseObjectKind::parse_str(kind_str)
            .ok_or_else(|| ToolError::invalid(format!("unknown kind: {kind_str}")))?;
        spec.source.kinds = vec![kind];
    }
    if let Some(folder) = args.opt_str("folder")? {
        if !folder.trim().is_empty() {
            spec.source.folders = vec![folder.trim().to_owned()];
        }
    }
    let search = args.opt_str("search")?.unwrap_or("");
    let result = evaluate_base_view_with_taxonomy(
        &scanned.objects,
        &spec,
        scanned.crosswalk.as_ref(),
        search,
        Some(&scanned.taxonomy),
    );
    let bytes = export_base_view_xlsx(&result, &result.title)
        .map_err(|err| ToolError::new("export_error", err.to_string()))?;
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| ToolError::new("io_error", format!("failed to create dir: {err}")))?;
    }
    std::fs::write(&out_path, &bytes)
        .map_err(|err| ToolError::new("io_error", format!("failed to write xlsx: {err}")))?;

    Ok(json!({
        "output_path": paths::shown(&out_path),
        "title": result.title,
        "row_count": result.rows.len(),
        "bytes": bytes.len(),
    }))
}

fn schema_prepare_extraction() -> Value {
    object(
        &[
            (
                "vault_dir",
                string("Absolute path to the Vault or working folder under --allow-dir."),
            ),
            (
                "view_path",
                string("Optional Vault-relative path to a *.base.md or .base view to derive target schema fields from."),
            ),
            (
                "fields",
                json!({
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional explicit property keys to extract (overrides view columns)."
                }),
            ),
            (
                "limit",
                integer("Maximum candidate documents to return (default 20, max 100)."),
            ),
        ],
        &["vault_dir"],
    )
}

fn schema_apply_extraction() -> Value {
    object(
        &[
            (
                "vault_dir",
                string("Absolute path to the Vault or working folder under --allow-dir."),
            ),
            (
                "proposals_json",
                string("JSON array (or fenced ```json``` block / {\"proposals\": [...]}) of extracted metadata proposals."),
            ),
            (
                "overwrite_existing",
                json!({
                    "type": "boolean",
                    "description": "Whether to overwrite already populated properties (default false — only fills missing properties)."
                }),
            ),
            (
                "dry_run",
                json!({
                    "type": "boolean",
                    "description": "When true (default), only return the field-level diff review plan without writing any files."
                }),
            ),
        ],
        &["vault_dir", "proposals_json"],
    )
}

fn prepare_extraction_schema(svc: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let vault_root = resolve_vault_dir(svc, args)?;
    let scanned = scan_vault_folder(&vault_root);
    let view_spec = if let Some(vp) = args.opt_str("view_path")? {
        scanned
            .views
            .iter()
            .find(|v| v.path == vp)
            .cloned()
            .ok_or_else(|| ToolError::new("not_found", format!("Base view not found: {vp}")))?
    } else {
        synthesize_instant_base(&scanned.objects, scanned.crosswalk.as_ref())
    };
    let explicit_fields: Option<Vec<String>> = args
        .get("fields")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty());
    let limit = args.opt_usize("limit")?.unwrap_or(20).clamp(1, 100);
    let bundle = build_extraction_schema_bundle_with_taxonomy(
        &scanned.objects,
        &view_spec,
        scanned.crosswalk.as_ref(),
        explicit_fields.as_deref(),
        limit,
        Some(&scanned.taxonomy),
    );
    Ok(json!({
        "vault_dir": paths::shown(&vault_root),
        "view_title": view_spec.title,
        "field_count": bundle.fields.len(),
        "candidate_count": bundle.candidates.len(),
        "bundle": bundle,
    }))
}

fn apply_sidecar_extraction(svc: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let vault_root = resolve_vault_dir(svc, args)?;
    let proposals_raw = args.str_arg("proposals_json")?;
    let overwrite_existing = args.opt_bool("overwrite_existing")?.unwrap_or(false);
    let dry_run = args.opt_bool("dry_run")?.unwrap_or(true);

    let proposals = parse_extraction_proposals(proposals_raw)
        .map_err(|err| ToolError::new("invalid_argument", err.to_string()))?;
    let scanned = scan_vault_folder(&vault_root);
    let plan = plan_extraction_diffs(
        &scanned.objects,
        &proposals,
        scanned.crosswalk.as_ref(),
        overwrite_existing,
    );

    if dry_run {
        return Ok(json!({
            "vault_dir": paths::shown(&vault_root),
            "dry_run": true,
            "applied_count": 0,
            "plan": plan,
        }));
    }

    let mut written_paths = Vec::with_capacity(plan.docs.len());
    for doc in &plan.docs {
        let mut updates: BTreeMap<String, Option<PropertyValue>> = BTreeMap::new();
        for diff in &doc.diffs {
            updates.insert(diff.key.clone(), Some(diff.after.clone()));
        }
        let target_full = vault_root.join(&doc.target_write_path);
        if !doc.is_sidecar && !is_sidecar_meta_path(&doc.path) {
            let existing = std::fs::read_to_string(&target_full)
                .map_err(|err| ToolError::new("io_error", format!("failed to read note: {err}")))?;
            let updated = update_markdown_frontmatter_props(
                &existing,
                &updates,
                doc.tags_after.as_deref(),
            );
            std::fs::write(&target_full, updated.as_bytes()).map_err(|err| {
                ToolError::new("io_error", format!("failed to write note: {err}"))
            })?;
        } else {
            let sidecar_rel = if doc.target_write_path.is_empty() {
                default_sidecar_path(&doc.path)
            } else {
                doc.target_write_path.clone()
            };
            let sidecar_full = vault_root.join(&sidecar_rel);
            let existing_text = std::fs::read_to_string(&sidecar_full).ok();
            let mut sidecar = existing_text
                .as_deref()
                .and_then(|txt| parse_file_meta_sidecar(&sidecar_rel, txt).ok().flatten())
                .unwrap_or_else(|| FileMetaSidecar {
                    sidecar_path: sidecar_rel.clone(),
                    target_path: doc.path.clone(),
                    target_sha256: None,
                    title: None,
                    tags: Vec::new(),
                    properties: BTreeMap::new(),
                });
            for (k, val_opt) in &updates {
                if let Some(v) = val_opt {
                    sidecar.properties.insert(k.clone(), v.clone());
                }
            }
            if let Some(tags) = &doc.tags_after {
                sidecar.tags = tags.clone();
            }
            if let Some(parent) = sidecar_full.parent() {
                std::fs::create_dir_all(parent).map_err(|err| {
                    ToolError::new("io_error", format!("failed to create sidecar dir: {err}"))
                })?;
            }
            let rendered = render_file_meta_sidecar(&sidecar, existing_text.as_deref());
            std::fs::write(&sidecar_full, rendered.as_bytes()).map_err(|err| {
                ToolError::new("io_error", format!("failed to write sidecar: {err}"))
            })?;
        }
        written_paths.push(doc.target_write_path.clone());
    }

    Ok(json!({
        "vault_dir": paths::shown(&vault_root),
        "dry_run": false,
        "applied_count": written_paths.len(),
        "written_paths": written_paths,
        "plan": plan,
    }))
}

fn schema_execute_action() -> Value {
    object(
        &[
            (
                "vault_dir",
                string("Absolute path to the Vault or working folder under --allow-dir."),
            ),
            (
                "action_id",
                string("ID of a Vault `type: ontology-action` note, or built-in action kind: binding_prefill, export_base_xlsx, generate_markdown_report, generate_marp_deck."),
            ),
            (
                "canonical_id",
                string("Optional resolved entity canonical_id to scope the deliverable and attach Golden Entity Record data."),
            ),
            (
                "view_path",
                string("Optional Vault-relative *.base.md / .base path (defaults to synthesized Instant Base)."),
            ),
            (
                "group_by",
                string("Optional property key for grouped summaries in Markdown reports and Marp slide decks."),
            ),
            (
                "output_path",
                string("Absolute path for the generated deliverable file under --allow-dir (required when dry_run=false; refuses to overwrite existing files)."),
            ),
            (
                "dry_run",
                json!({
                    "type": "boolean",
                    "description": "When true (default), return a preview of the generated artifact without writing any file."
                }),
            ),
        ],
        &["vault_dir", "action_id"],
    )
}

fn execute_ontology_action(svc: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let vault_root = resolve_vault_dir(svc, args)?;
    let action_id = args.str_arg("action_id")?;
    let canonical_id_opt = args.opt_str("canonical_id")?;
    let view_path_opt = args.opt_str("view_path")?;
    let group_by_opt = args.opt_str("group_by")?;
    let output_path_opt = args.opt_str("output_path")?;
    let dry_run = args.opt_bool("dry_run")?.unwrap_or(true);

    let scanned = scan_vault_folder(&vault_root);
    let action_spec = scanned
        .actions
        .iter()
        .find(|a| a.id == action_id)
        .cloned();
    let (action_kind, action_title) = if let Some(ref spec) = action_spec {
        (spec.action_kind, spec.title.clone())
    } else if let Some(builtin) = OntologyActionKind::parse_str(action_id) {
        (builtin, format!("Built-in action: {action_id}"))
    } else {
        return Err(ToolError::new(
            "not_found",
            format!("Ontology action not found: {action_id}"),
        ));
    };

    // Resolve optional entity cluster & Golden Entity Record
    let mut golden_opt = None;
    let mut scoped_objects = scanned.objects.clone();
    if let Some(cid) = canonical_id_opt {
        let clusters = resolve_vault_entities(
            &scanned.objects,
            scanned.crosswalk.as_ref(),
            DEFAULT_ENTITY_KEYS,
        );
        let cluster = clusters
            .iter()
            .find(|c| c.canonical_id == cid)
            .ok_or_else(|| ToolError::new("not_found", format!("Entity cluster not found: {cid}")))?;
        let golden = synthesize_entity_record(cluster, &scanned.objects, scanned.crosswalk.as_ref());
        let mentioned: BTreeSet<&str> = cluster.mentions.iter().map(|m| m.path.as_str()).collect();
        scoped_objects = scanned
            .objects
            .iter()
            .filter(|o| mentioned.contains(o.path.as_str()))
            .cloned()
            .collect();
        golden_opt = Some(golden);
    }

    let view_spec = if let Some(vp) = view_path_opt {
        scanned
            .views
            .iter()
            .find(|v| v.path == vp)
            .cloned()
            .ok_or_else(|| ToolError::new("not_found", format!("Base view not found: {vp}")))?
    } else {
        synthesize_instant_base(&scoped_objects, scanned.crosswalk.as_ref())
    };
    let effective_group_by = group_by_opt
        .map(str::to_owned)
        .or_else(|| view_spec.group_by.clone());

    let resolve_new_output = |allowed_exts: &[&str]| -> Result<PathBuf, ToolError> {
        let raw = output_path_opt.ok_or_else(|| {
            ToolError::new("invalid_argument", "output_path is required when dry_run=false")
        })?;
        let resolved = paths::resolve(&svc.allow_dirs, raw, allowed_exts, false)?;
        if resolved.exists() {
            return Err(ToolError::new(
                "already_exists",
                format!("Refusing to overwrite existing file: {}", paths::shown(&resolved)),
            ));
        }
        Ok(resolved)
    };

    match action_kind {
        OntologyActionKind::BindingPrefill => {
            let golden = golden_opt.as_ref().ok_or_else(|| {
                ToolError::new(
                    "invalid_argument",
                    "canonical_id is required for binding_prefill action",
                )
            })?;
            let mut payload = golden_record_to_prefill_payload(golden);
            let spec_rel = action_spec
                .as_ref()
                .and_then(|s| s.binding_spec_path.clone());
            let tpl_rel = action_spec.as_ref().and_then(|s| s.template_path.clone());
            if let Some(spec) = &action_spec {
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert("action_id".into(), Value::String(spec.id.clone()));
                    if let Some(bs) = &spec.binding_spec_path {
                        obj.insert("binding_spec_path".into(), Value::String(bs.clone()));
                    }
                    if let Some(tp) = &spec.template_path {
                        obj.insert("template_path".into(), Value::String(tp.clone()));
                    }
                }
            }

            let wants_template_file = output_path_opt.is_some_and(|p| {
                let lower = p.to_ascii_lowercase();
                lower.ends_with(".xlsx")
                    || lower.ends_with(".xlsm")
                    || lower.ends_with(".docx")
                    || lower.ends_with(".pdf")
            });
            let template_ready = spec_rel.is_some() && tpl_rel.is_some();

            if template_ready && (wants_template_file || dry_run) {
                let bs_rel = spec_rel.as_deref().unwrap_or("");
                let tp_rel = tpl_rel.as_deref().unwrap_or("");
                let bs_full = vault_root.join(bs_rel);
                let tp_full = vault_root.join(tp_rel);
                if bs_full.is_file() && tp_full.is_file() {
                    let bs_bytes = std::fs::read(&bs_full).map_err(|err| {
                        ToolError::new("io_error", format!("failed to read binding spec: {err}"))
                    })?;
                    let spec = ibis_formats::binding_ir::vault::load_vault_binding_spec(
                        bs_rel, &bs_bytes,
                    )
                    .ok_or_else(|| {
                        ToolError::new("parse_error", format!("invalid binding spec: {bs_rel}"))
                    })?;
                    let tpl_bytes = std::fs::read(&tp_full).map_err(|err| {
                        ToolError::new("io_error", format!("failed to read template: {err}"))
                    })?;
                    let filled = ibis_formats::base_view::apply_golden_record_to_template_bytes(
                        tp_rel, &tpl_bytes, &spec, golden, true,
                    )
                    .map_err(|err| ToolError::new("binding_apply_error", err.to_string()))?;

                    if dry_run {
                        return Ok(json!({
                            "action_id": action_id,
                            "action_title": action_title,
                            "action_kind": "binding_prefill",
                            "dry_run": true,
                            "template_format": filled.format,
                            "applied_fields": filled.applied_fields,
                            "planned_fields": filled.planned_fields,
                            "prefill_payload": payload,
                        }));
                    }
                    let out_path = resolve_new_output(&["xlsx", "xlsm", "docx", "pdf"])?;
                    if let Some(parent) = out_path.parent() {
                        std::fs::create_dir_all(parent).map_err(|err| {
                            ToolError::new("io_error", format!("failed to create dir: {err}"))
                        })?;
                    }
                    std::fs::write(&out_path, &filled.output_bytes).map_err(|err| {
                        ToolError::new("io_error", format!("failed to write form file: {err}"))
                    })?;
                    return Ok(json!({
                        "action_id": action_id,
                        "action_title": action_title,
                        "action_kind": "binding_prefill",
                        "dry_run": false,
                        "template_format": filled.format,
                        "applied_fields": filled.applied_fields,
                        "planned_fields": filled.planned_fields,
                        "output_path": paths::shown(&out_path),
                        "bytes": filled.output_bytes.len(),
                        "prefill_payload": payload,
                    }));
                }
            }

            if dry_run {
                return Ok(json!({
                    "action_id": action_id,
                    "action_title": action_title,
                    "action_kind": "binding_prefill",
                    "dry_run": true,
                    "prefill_payload": payload,
                }));
            }
            let out_path = resolve_new_output(&["json"])?;
            let serialized = serde_json::to_string_pretty(&payload)
                .map_err(|err| ToolError::new("serialize_error", err.to_string()))?;
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent).map_err(|err| {
                    ToolError::new("io_error", format!("failed to create dir: {err}"))
                })?;
            }
            std::fs::write(&out_path, serialized.as_bytes()).map_err(|err| {
                ToolError::new("io_error", format!("failed to write prefill json: {err}"))
            })?;
            Ok(json!({
                "action_id": action_id,
                "action_title": action_title,
                "action_kind": "binding_prefill",
                "dry_run": false,
                "output_path": paths::shown(&out_path),
                "bytes": serialized.len(),
                "prefill_payload": payload,
            }))
        }
        OntologyActionKind::GenerateMarkdownReport
        | OntologyActionKind::GenerateMarpDeck
        | OntologyActionKind::GenerateTechReviewDeck => {
            let eval = evaluate_base_view_with_taxonomy(
                &scoped_objects,
                &view_spec,
                scanned.crosswalk.as_ref(),
                "",
                Some(&scanned.taxonomy),
            );
            let rendered = match action_kind {
                OntologyActionKind::GenerateTechReviewDeck => render_vault_tech_review_deck(
                    &eval,
                    &scoped_objects,
                    scanned.crosswalk.as_ref(),
                    golden_opt.as_ref(),
                    effective_group_by.as_deref(),
                ),
                OntologyActionKind::GenerateMarpDeck => render_base_marp_deck_with_taxonomy(
                    &eval,
                    &scoped_objects,
                    scanned.crosswalk.as_ref(),
                    golden_opt.as_ref(),
                    effective_group_by.as_deref(),
                    Some(&scanned.taxonomy),
                ),
                _ => render_base_markdown_report_with_taxonomy(
                    &eval,
                    &scoped_objects,
                    scanned.crosswalk.as_ref(),
                    golden_opt.as_ref(),
                    effective_group_by.as_deref(),
                    Some(&scanned.taxonomy),
                ),
            };
            let kind_str = match action_kind {
                OntologyActionKind::GenerateTechReviewDeck => "generate_tech_review_deck",
                OntologyActionKind::GenerateMarpDeck => "generate_marp_deck",
                _ => "generate_markdown_report",
            };
            let layout_report = if matches!(
                action_kind,
                OntologyActionKind::GenerateMarpDeck | OntologyActionKind::GenerateTechReviewDeck
            ) {
                ibis_formats::markdown::open_markdown_presentation_with_base_dir(
                    rendered.as_bytes().to_vec(),
                    Some(&vault_root),
                )
                .ok()
                .map(|o| ibis_formats::markdown::diagnose_presentation_layout(&o.presentation, None))
            } else {
                None
            };
            if dry_run {
                return Ok(json!({
                    "action_id": action_id,
                    "action_title": action_title,
                    "action_kind": kind_str,
                    "dry_run": true,
                    "row_count": eval.rows.len(),
                    "preview_markdown": rendered,
                    "layout_report": layout_report,
                }));
            }
            let out_path = resolve_new_output(&["md", "markdown"])?;
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent).map_err(|err| {
                    ToolError::new("io_error", format!("failed to create dir: {err}"))
                })?;
            }
            std::fs::write(&out_path, rendered.as_bytes()).map_err(|err| {
                ToolError::new("io_error", format!("failed to write markdown: {err}"))
            })?;
            Ok(json!({
                "action_id": action_id,
                "action_title": action_title,
                "action_kind": kind_str,
                "dry_run": false,
                "output_path": paths::shown(&out_path),
                "row_count": eval.rows.len(),
                "layout_report": layout_report,
                "bytes": rendered.len(),
            }))
        }
        OntologyActionKind::ExportBaseXlsx => {
            let eval = evaluate_base_view_with_taxonomy(
                &scoped_objects,
                &view_spec,
                scanned.crosswalk.as_ref(),
                "",
                Some(&scanned.taxonomy),
            );
            if dry_run {
                return Ok(json!({
                    "action_id": action_id,
                    "action_title": action_title,
                    "action_kind": "export_base_xlsx",
                    "dry_run": true,
                    "row_count": eval.rows.len(),
                    "column_count": eval.columns.len(),
                }));
            }
            let out_path = resolve_new_output(&["xlsx"])?;
            let bytes = export_base_view_xlsx(&eval, &eval.title)
                .map_err(|err| ToolError::new("export_error", err.to_string()))?;
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent).map_err(|err| {
                    ToolError::new("io_error", format!("failed to create dir: {err}"))
                })?;
            }
            std::fs::write(&out_path, &bytes).map_err(|err| {
                ToolError::new("io_error", format!("failed to write xlsx: {err}"))
            })?;
            Ok(json!({
                "action_id": action_id,
                "action_title": action_title,
                "action_kind": "export_base_xlsx",
                "dry_run": false,
                "output_path": paths::shown(&out_path),
                "row_count": eval.rows.len(),
                "bytes": bytes.len(),
            }))
        }
        OntologyActionKind::UnifyVariants | OntologyActionKind::SidecarTag => Err(ToolError::new(
            "unsupported_action",
            "Use app_unify_vault_entity_variants or app_apply_vault_sidecar_extraction for this action kind",
        )),
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm"))]
fn schema_query_vault_sql() -> Value {
    object(
        &[
            (
                "vault_dir",
                string("Absolute path to the Vault or working folder under --allow-dir."),
            ),
            (
                "sql",
                string("Single read-only SELECT or WITH ... SELECT query over `vault_objects`, `vault_props`, `vault_entities`, and any registered CSV `datasets`."),
            ),
            (
                "datasets",
                json!({
                    "type": "array",
                    "description": "Optional external CSV datasets under --allow-dir to JOIN with Vault ontology tables (max 6).",
                    "items": {
                        "type": "object",
                        "required": ["source", "alias"],
                        "properties": {
                            "source": { "type": "string", "description": "Absolute path to a .csv file under --allow-dir." },
                            "alias": { "type": "string", "description": "SQL table alias (ASCII letters/digits/underscores)." }
                        }
                    }
                }),
            ),
            (
                "limit",
                integer("Maximum rows to return (default 100, max 1000)."),
            ),
        ],
        &["vault_dir", "sql"],
    )
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm"))]
fn query_vault_sql(svc: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let vault_root = resolve_vault_dir(svc, args)?;
    let sql = args.str_arg("sql")?;
    ibis_doc_model::query::validate_select(sql)
        .map_err(|err| ToolError::new("invalid_sql", err))?;
    let max_rows = args.opt_usize("limit")?.unwrap_or(100).clamp(1, 1000);

    let scanned = scan_vault_folder(&vault_root);
    let clusters = resolve_vault_entities(
        &scanned.objects,
        scanned.crosswalk.as_ref(),
        DEFAULT_ENTITY_KEYS,
    );
    let mut tables =
        vault_ontology_to_qtables_with_taxonomy(
            &scanned.objects,
            scanned.crosswalk.as_ref(),
            &clusters,
            Some(&scanned.taxonomy),
        );

    let mut registered_tables = vec![
        "vault_objects".to_owned(),
        "vault_props".to_owned(),
        "vault_entities".to_owned(),
    ];

    if let Some(ds_arr) = args.get("datasets").and_then(Value::as_array) {
        if ds_arr.len() > 6 {
            return Err(ToolError::invalid("At most 6 external CSV datasets may be attached"));
        }
        for entry in ds_arr {
            let Some(obj) = entry.as_object() else {
                return Err(ToolError::invalid("Each dataset entry must be an object"));
            };
            let source_raw = obj
                .get("source")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError::invalid("dataset.source is required"))?;
            let alias = obj
                .get("alias")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| {
                    !s.is_empty()
                        && s.chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '_')
                        && !s.starts_with(|c: char| c.is_ascii_digit())
                })
                .ok_or_else(|| {
                    ToolError::invalid("dataset.alias must be a valid SQL identifier")
                })?;
            if registered_tables.iter().any(|t| t.eq_ignore_ascii_case(alias)) {
                return Err(ToolError::invalid(format!(
                    "Duplicate or reserved table alias: {alias}"
                )));
            }
            let csv_path = paths::resolve(&svc.allow_dirs, source_raw, &["csv"], true)?;
            let meta = std::fs::metadata(&csv_path)
                .map_err(|err| ToolError::new("io_error", format!("stat csv failed: {err}")))?;
            if meta.len() > 8 * 1024 * 1024 {
                return Err(ToolError::invalid("External CSV dataset exceeds 8 MiB limit"));
            }
            let csv_text = std::fs::read_to_string(&csv_path)
                .map_err(|err| ToolError::new("io_error", format!("read csv failed: {err}")))?;
            let qtable = csv_text_to_qtable(&csv_text, 20_000)
                .map_err(|err| ToolError::new("parse_error", err.to_string()))?;
            tables.push((alias.to_owned(), qtable));
            registered_tables.push(alias.to_owned());
        }
    }

    let result = ibis_doc_model::query::query_datasets_in_memory(
        &tables,
        sql,
        max_rows,
        512 * 1024,
    )
    .map_err(|err| ToolError::new("query_error", err))?;

    Ok(json!({
        "vault_dir": paths::shown(&vault_root),
        "tables": registered_tables,
        "columns": result.columns,
        "row_count": result.rows.len(),
        "truncated": result.truncated,
        "rows": result.rows,
    }))
}

#[cfg(all(test, any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod tests {
    use super::*;
    use crate::service::Limits;

    #[test]
    fn ontology_mcp_tools_query_cluster_audit_and_apply_crosswalk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("notes")).unwrap();
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::create_dir_all(root.join("actions")).unwrap();

        std::fs::write(
            root.join("notes/a.md"),
            "---\ntype: research-note\ntitle: Note A\ncategory: Knowledge Graph\norganization: 株式会社ソラネ\nstatus: 精読中\ntags: [research]\n---\nBody A\n",
        )
        .unwrap();
        std::fs::write(
            root.join("notes/b.md"),
            "---\ntype: research-note\ntitle: Note B\ntopic: Knowledge Graph\norganization: ㈱ソラネ\nstatus: 引用済\ntags: [research]\n---\nBody B\n",
        )
        .unwrap();
        std::fs::write(root.join("data/sample.csv"), "id,val\n1,10\n2,20\n").unwrap();
        std::fs::write(
            root.join("actions/fill-cert.md"),
            "---\ntype: ontology-action\nid: fill-employment-cert\ntitle: 就労証明書を作成\naction_kind: binding_prefill\ntarget_entity_keys: [organization]\nbinding_spec_path: forms/employment.binding.json\n---\n",
        )
        .unwrap();

        let mut svc = Service::new(&[root.to_path_buf()], false, Limits::default());
        let dir_str = root.to_str().unwrap();

        // 1. Summary detects unmerged `category` -> `topic`
        let summary = get_ontology_summary(&mut svc, &json!({"vault_dir": dir_str})).unwrap();
        assert_eq!(summary["total_objects"], 4);
        assert!(
            summary["merge_suggestions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["alias_key"] == "category" && s["canonical_key"] == "topic")
        );

        // 2. Apply Crosswalk alias via MCP tool
        let applied = apply_crosswalk_alias(
            &mut svc,
            &json!({
                "vault_dir": dir_str,
                "canonical_key": "topic",
                "alias_key": "category",
                "label": "トピック"
            }),
        )
        .unwrap();
        assert_eq!(applied["saved_path"], "ontology-crosswalk.md");

        // 3. Query Base now resolves both Note A and Note B under `topic`
        let queried = query_base(
            &mut svc,
            &json!({"vault_dir": dir_str, "kind": "markdown"}),
        )
        .unwrap();
        let note_a = queried["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["path"] == "notes/a.md")
            .unwrap();
        assert_eq!(note_a["cells"]["topic"], "Knowledge Graph");

        // 4. Entity Resolution clusters 株式会社ソラネ & ㈱ソラネ, surfaces conflict & prefill payload
        let clusters = get_entity_clusters(
            &mut svc,
            &json!({
                "vault_dir": dir_str,
                "property_keys": ["organization"],
                "variants_only": true
            }),
        )
        .unwrap();
        assert_eq!(clusters["variant_cluster_count"], 1);
        let cid = clusters["items"][0]["cluster"]["canonical_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let golden = &clusters["items"][0]["golden_record"];
        assert_eq!(golden["conflicts"].as_array().unwrap().len(), 1);
        assert_eq!(
            clusters["items"][0]["prefill_payload"]["data"]["organization"],
            "株式会社ソラネ"
        );

        // 5. Data Health reports the organization variant
        let health = get_data_health(&mut svc, &json!({"vault_dir": dir_str})).unwrap();
        assert_eq!(health["report"]["variant_count"], 1);

        // 6. Lineage & impact analysis returns typed edges and Mermaid diagram
        let lineage = get_lineage(
            &mut svc,
            &json!({"vault_dir": dir_str, "target_path": "notes/a.md"}),
        )
        .unwrap();
        assert!(lineage["edge_count"].as_u64().unwrap() >= 1);
        assert!(
            lineage["mermaid"]
                .as_str()
                .unwrap()
                .starts_with("flowchart LR")
        );

        // 7. Dry-run and apply entity variant unification -> 0 variants remaining
        let dry = unify_entity_variants(
            &mut svc,
            &json!({"vault_dir": dir_str, "canonical_id": cid, "dry_run": true}),
        )
        .unwrap();
        assert_eq!(dry["applied_count"], 0);
        assert_eq!(dry["plan"]["changes"].as_array().unwrap().len(), 1);

        let exec = unify_entity_variants(
            &mut svc,
            &json!({"vault_dir": dir_str, "canonical_id": cid, "dry_run": false}),
        )
        .unwrap();
        assert_eq!(exec["applied_count"], 1);

        let health_after = get_data_health(&mut svc, &json!({"vault_dir": dir_str})).unwrap();
        assert_eq!(health_after["report"]["variant_count"], 0);
        let note_b_after = std::fs::read_to_string(root.join("notes/b.md")).unwrap();
        assert!(note_b_after.contains("Body B"));
        assert!(note_b_after.contains("株式会社ソラネ"));

        // 8. List declarative ontology actions matched to the organization entity
        let actions = list_ontology_actions(
            &mut svc,
            &json!({"vault_dir": dir_str, "canonical_id": cid}),
        )
        .unwrap();
        assert_eq!(actions["action_count"], 1);
        assert_eq!(actions["actions"][0]["id"], "fill-employment-cert");
        assert_eq!(
            actions["prefill_payload"]["data"]["organization"],
            "株式会社ソラネ"
        );

        // 9. Export standard JSON-LD (@context + @graph)
        let jsonld = export_vault_jsonld(&mut svc, &json!({"vault_dir": dir_str})).unwrap();
        assert_eq!(jsonld["jsonld"]["@context"]["schema"], "https://schema.org/");
        assert!(
            jsonld["jsonld"]["@graph"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["@type"] == "schema:Organization")
        );

        // 10. Export Base View to a new .xlsx file (and refuse overwrite)
        let out_xlsx = root.join("exported-base.xlsx");
        let exported = export_vault_base_xlsx(
            &mut svc,
            &json!({
                "vault_dir": dir_str,
                "output_path": out_xlsx.to_str().unwrap(),
                "kind": "markdown"
            }),
        )
        .unwrap();
        assert!(out_xlsx.is_file());
        assert!(exported["row_count"].as_u64().unwrap() >= 2);
        assert!(
            export_vault_base_xlsx(
                &mut svc,
                &json!({
                    "vault_dir": dir_str,
                    "output_path": out_xlsx.to_str().unwrap()
                }),
            )
            .is_err()
        );

        // 11. Prepare AI extraction schema bundle -> prioritizes data/sample.csv (no sidecar yet)
        let prep = prepare_extraction_schema(
            &mut svc,
            &json!({
                "vault_dir": dir_str,
                "fields": ["organization", "amount", "status"]
            }),
        )
        .unwrap();
        assert_eq!(prep["field_count"], 3);
        assert!(prep["candidate_count"].as_u64().unwrap() >= 1);
        assert_eq!(
            prep["bundle"]["candidates"][0]["path"],
            "data/sample.csv"
        );

        // 12. Preview (dry_run=true) and apply (dry_run=false) AI-extracted sidecar metadata
        let proposals = r#"```json
[
  {
    "path": "data/sample.csv",
    "properties": { "organization": "株式会社ソラネ", "amount": 42000, "status": "確認済" },
    "tags": ["ai-extracted"],
    "confidence": 0.95
  }
]
```"#;
        let dry_ext = apply_sidecar_extraction(
            &mut svc,
            &json!({
                "vault_dir": dir_str,
                "proposals_json": proposals,
                "dry_run": true
            }),
        )
        .unwrap();
        assert_eq!(dry_ext["applied_count"], 0);
        assert_eq!(dry_ext["plan"]["actionable_docs"], 1);
        assert!(!root.join("data/sample.csv.meta.md").exists());

        let exec_ext = apply_sidecar_extraction(
            &mut svc,
            &json!({
                "vault_dir": dir_str,
                "proposals_json": proposals,
                "dry_run": false
            }),
        )
        .unwrap();
        assert_eq!(exec_ext["applied_count"], 1);
        assert!(root.join("data/sample.csv.meta.md").is_file());
        let sc_text = std::fs::read_to_string(root.join("data/sample.csv.meta.md")).unwrap();
        assert!(sc_text.contains("株式会社ソラネ"));
        assert!(sc_text.contains("42000"));
        assert!(sc_text.contains("ai-extracted"));

        // 13. Execute ontology actions: Marp deck, Markdown report, and BindingPrefill JSON
        let deck_preview = execute_ontology_action(
            &mut svc,
            &json!({
                "vault_dir": dir_str,
                "action_id": "generate_marp_deck",
                "canonical_id": cid,
                "group_by": "status",
                "dry_run": true
            }),
        )
        .unwrap();
        assert!(
            deck_preview["preview_markdown"]
                .as_str()
                .unwrap()
                .contains("marp: true")
        );

        let deck_out = root.join("briefing-deck.md");
        let deck_exec = execute_ontology_action(
            &mut svc,
            &json!({
                "vault_dir": dir_str,
                "action_id": "generate_marp_deck",
                "canonical_id": cid,
                "group_by": "status",
                "output_path": deck_out.to_str().unwrap(),
                "dry_run": false
            }),
        )
        .unwrap();
        assert_eq!(deck_exec["action_kind"], "generate_marp_deck");
        assert!(deck_out.is_file());
        // Refuses to overwrite existing file
        assert!(
            execute_ontology_action(
                &mut svc,
                &json!({
                    "vault_dir": dir_str,
                    "action_id": "generate_marp_deck",
                    "output_path": deck_out.to_str().unwrap(),
                    "dry_run": false
                }),
            )
            .is_err()
        );

        let report_out = root.join("summary-report.md");
        let report_exec = execute_ontology_action(
            &mut svc,
            &json!({
                "vault_dir": dir_str,
                "action_id": "generate_markdown_report",
                "canonical_id": cid,
                "output_path": report_out.to_str().unwrap(),
                "dry_run": false
            }),
        )
        .unwrap();
        assert_eq!(report_exec["action_kind"], "generate_markdown_report");
        assert!(std::fs::read_to_string(&report_out)
            .unwrap()
            .contains("Golden Entity Record: 株式会社ソラネ"));

        let prefill_out = root.join("employment-prefill.json");
        let prefill_exec = execute_ontology_action(
            &mut svc,
            &json!({
                "vault_dir": dir_str,
                "action_id": "fill-employment-cert",
                "canonical_id": cid,
                "output_path": prefill_out.to_str().unwrap(),
                "dry_run": false
            }),
        )
        .unwrap();
        assert_eq!(prefill_exec["action_kind"], "binding_prefill");
        assert_eq!(
            prefill_exec["prefill_payload"]["binding_spec_path"],
            "forms/employment.binding.json"
        );
        assert!(prefill_out.is_file());

        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", target_family = "wasm"))]
        {
            // 14. Query Vault ontology tables JOINed with an external CSV dataset via Turso SQL
            let sales_csv = root.join("data/sales.csv");
            std::fs::write(&sales_csv, "organization,revenue\n株式会社ソラネ,500000\n").unwrap();
            let sql_res = query_vault_sql(
                &mut svc,
                &json!({
                    "vault_dir": dir_str,
                    "sql": "SELECT e.canonical_label, SUM(p.value_num) AS sidecar_amount, MAX(s.revenue) AS revenue \
                            FROM vault_entities e \
                            JOIN vault_props p ON p.path = e.path AND p.key = 'amount' \
                            JOIN sales s ON s.organization = e.canonical_label \
                            GROUP BY e.canonical_label",
                    "datasets": [{
                        "source": sales_csv.to_str().unwrap(),
                        "alias": "sales"
                    }]
                }),
            )
            .unwrap();
            assert_eq!(sql_res["row_count"], 1);
            assert_eq!(sql_res["rows"][0][0], "株式会社ソラネ");
            assert_eq!(sql_res["rows"][0][1].as_f64().unwrap(), 42_000.0);
            assert_eq!(sql_res["rows"][0][2].as_f64().unwrap(), 500_000.0);
        }
    }
}
