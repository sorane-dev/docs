// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! MCP / service tools for registering, unregistering, and inspecting external
//! reconciliation datasets (Digital Agency ABR `town` and Japan Post `utf_ken_all`).

use ibis_doc_model::external_reconcile::{
    ExternalDatasetFormat, ExternalDatasetKind, ExternalDatasetStatus, ExternalReconcileRegistry,
    ProvenanceOverrides,
};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, object, string};
use crate::error::ToolError;
use crate::paths;
use crate::service::Service;

const RECONCILE_DATASET_EXTENSIONS: &[&str] = &["csv", "parquet", "sqlite", "sqlite3", "db"];

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "app_register_reconcile_dataset",
            description: "Register an external ABR town or Japan Post utf_ken_all dataset (CSV, Parquet, or SQLite) for lazy loading by SORANE.FIELDMATCH / SORANE.RECORDMATCH. Zero I/O at registration; loaded on first lookup.",
            access: Access::Edit,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        (
                            "dataset",
                            json!({
                                "type": "string",
                                "enum": [
                                    "abr_town",
                                    "japan_post_utf_ken_all",
                                    "corporate_number",
                                    "name_dictionary",
                                    "variant_cluster",
                                    "phone_municipality"
                                ],
                                "description": "Dataset slot to register: abr_town, japan_post_utf_ken_all, corporate_number, name_dictionary, variant_cluster, or phone_municipality."
                            }),
                        ),
                        ("path", string("The dataset file's path: absolute, or from `folder`.")),
                        ("folder", string("An allowed folder the path is from.")),
                        (
                            "format",
                            json!({
                                "type": "string",
                                "enum": ["csv", "parquet", "sqlite"],
                                "description": "Optional format override (inferred from extension if omitted)."
                            }),
                        ),
                        ("table", string("Optional SQLite table name (auto-detected if omitted).")),
                        ("version", string("Optional dataset version or edition label for provenance.")),
                        ("source_name", string("Optional display name for provenance.")),
                        ("source_url", string("Optional source URL for provenance.")),
                        ("license", string("Optional license notice for provenance.")),
                    ],
                    &["dataset", "path"],
                )
            },
            run: register_dataset,
        },
        Tool {
            name: "app_unregister_reconcile_dataset",
            description: "Unregister an external reconciliation dataset (or 'all').",
            access: Access::Edit,
            returns_content: false,
            schema: &|| {
                object(
                    &[(
                        "dataset",
                        json!({
                            "type": "string",
                            "enum": [
                                "abr_town",
                                "japan_post_utf_ken_all",
                                "corporate_number",
                                "name_dictionary",
                                "variant_cluster",
                                "phone_municipality",
                                "all"
                            ],
                            "description": "Dataset slot to unregister, or 'all'."
                        }),
                    )],
                    &["dataset"],
                )
            },
            run: unregister_dataset,
        },
        Tool {
            name: "app_reconcile_status",
            description: "Report registration, lazy-load state, lookup mode, memory/timing stats, and provenance (source, version, license, SHA-256) for external reconciliation datasets.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[(
                        "dataset",
                        json!({
                            "type": "string",
                            "enum": [
                                "abr_town",
                                "japan_post_utf_ken_all",
                                "corporate_number",
                                "name_dictionary",
                                "variant_cluster",
                                "phone_municipality"
                            ],
                            "description": "Optional dataset slot to filter."
                        }),
                    )],
                    &[],
                )
            },
            run: reconcile_status,
        },
    ]
}

fn register_dataset(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let dataset_str = args["dataset"]
        .as_str()
        .ok_or_else(|| ToolError::invalid("dataset is required"))?;
    let kind = ExternalDatasetKind::parse(dataset_str)
        .ok_or_else(|| ToolError::invalid(format!("unknown dataset: {dataset_str}")))?;
    let path_str = args["path"]
        .as_str()
        .ok_or_else(|| ToolError::invalid("path is required"))?;
    let folder = args["folder"].as_str();
    let located = paths::locate(&service.allow_dirs, folder, path_str, RECONCILE_DATASET_EXTENSIONS, true)?;

    let format = match args["format"].as_str() {
        Some(f) => Some(
            ExternalDatasetFormat::parse(f)
                .ok_or_else(|| ToolError::invalid(format!("unsupported format: {f}")))?,
        ),
        None => None,
    };
    let table_name = args["table"].as_str().map(str::to_owned);
    let overrides = ProvenanceOverrides {
        source_name: args["source_name"].as_str().map(str::to_owned),
        source_url: args["source_url"].as_str().map(str::to_owned),
        version: args["version"].as_str().map(str::to_owned),
        license: args["license"].as_str().map(str::to_owned),
    };

    let status = ExternalReconcileRegistry::global()
        .register_path(kind, format, located.real, table_name, overrides)
        .map_err(ToolError::invalid)?;
    Ok(json!({
        "registered": true,
        "status": status_to_json(&status),
    }))
}

fn unregister_dataset(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let dataset_str = args["dataset"]
        .as_str()
        .ok_or_else(|| ToolError::invalid("dataset is required"))?;
    let reg = ExternalReconcileRegistry::global();
    if dataset_str.eq_ignore_ascii_case("all") {
        reg.unregister_all();
        return Ok(json!({ "unregistered": true, "dataset": "all" }));
    }
    let kind = ExternalDatasetKind::parse(dataset_str)
        .ok_or_else(|| ToolError::invalid(format!("unknown dataset: {dataset_str}")))?;
    let removed = reg.unregister(kind);
    Ok(json!({
        "unregistered": removed,
        "dataset": kind.as_str(),
    }))
}

fn reconcile_status(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let reg = ExternalReconcileRegistry::global();
    let statuses = if let Some(dataset_str) = args["dataset"].as_str() {
        let kind = ExternalDatasetKind::parse(dataset_str)
            .ok_or_else(|| ToolError::invalid(format!("unknown dataset: {dataset_str}")))?;
        vec![reg.status(kind)]
    } else {
        reg.all_statuses()
    };
    Ok(json!({
        "datasets": statuses.iter().map(status_to_json).collect::<Vec<_>>(),
    }))
}

fn status_to_json(status: &ExternalDatasetStatus) -> Value {
    json!({
        "dataset": status.kind.as_str(),
        "registered": status.registered,
        "format": status.format.map(|f| f.as_str()),
        "loaded": status.loaded,
        "lookup_mode": status.lookup_mode,
        "record_count": status.record_count,
        "load_duration_ms": status.load_duration_ms,
        "estimated_memory_bytes": status.estimated_memory_bytes,
        "error": status.error,
        "provenance": status.provenance.as_ref().map(|p| json!({
            "source_name": p.source_name,
            "path": p.path,
            "table_name": p.table_name,
            "source_url": p.source_url,
            "version": p.version,
            "license": p.license,
            "sha256": p.sha256,
        })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;
    use tempfile::TempDir;

    #[test]
    fn register_status_and_unregister_via_service() {
        let dir = TempDir::new().unwrap();
        let csv_path = dir.path().join("town.csv");
        std::fs::write(
            &csv_path,
            "lg_code,machiaza_id,pref,county,city,ward,oaza_cho,chome,koaza\n131016,0001002,東京都,,千代田区,,霞が関,二丁目,\n",
        )
        .unwrap();

        let mut service = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        ExternalReconcileRegistry::global().unregister_all();

        let reg_res = register_dataset(
            &mut service,
            &json!({
                "dataset": "abr_town",
                "path": csv_path.to_str().unwrap(),
                "version": "2026-11",
            }),
        )
        .unwrap();
        assert_eq!(reg_res["registered"], true);
        assert_eq!(reg_res["status"]["loaded"], false);
        assert_eq!(reg_res["status"]["provenance"]["version"], "2026-11");

        let status_res = reconcile_status(&mut service, &json!({ "dataset": "abr_town" })).unwrap();
        assert_eq!(status_res["datasets"][0]["registered"], true);
        assert_eq!(status_res["datasets"][0]["loaded"], false);

        // Trigger lazy load via registry lookup.
        let lu = ExternalReconcileRegistry::global()
            .address_lookup("千代田区霞が関2-1-2")
            .unwrap();
        assert_eq!(lu.machiaza_id, "0001002");

        let status_after = reconcile_status(&mut service, &json!({ "dataset": "abr_town" })).unwrap();
        assert_eq!(status_after["datasets"][0]["loaded"], true);
        assert!(status_after["datasets"][0]["provenance"]["sha256"].is_string());

        let unreg = unregister_dataset(&mut service, &json!({ "dataset": "abr_town" })).unwrap();
        assert_eq!(unreg["unregistered"], true);
    }
}
