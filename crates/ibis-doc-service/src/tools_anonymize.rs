// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for tabular PII risk assessment (`app_get_tabular_anonymization_risks`)
//! and privacy-preserving CSV/XLSX export (`app_export_anonymized_table`).

use std::collections::BTreeMap;
use std::fs;

use ibis_formats::tabular_anonymize::{
    AnonymizeOptions, ColumnTransform, TabularFormat, anonymize_table, assess_table_risks,
    read_table_bytes, write_table_bytes,
};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, boolean, integer, object, string};
use crate::paths;
use crate::service::Args;
use crate::tools_security::{sha256_hex, write_new_copy};
use crate::{Service, ToolError};

fn parse_string_list(args: &Value, key: &str) -> Result<Option<Vec<String>>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item
                    .as_str()
                    .ok_or_else(|| ToolError::invalid(format!("{key} items must be strings")))?;
                out.push(s.to_string());
            }
            Ok(Some(out))
        }
        Some(_) => Err(ToolError::invalid(format!("{key} must be an array of strings"))),
    }
}

fn parse_column_rules(args: &Value) -> Result<BTreeMap<String, ColumnTransform>, ToolError> {
    let mut rules = BTreeMap::new();
    let Some(raw) = args.get("column_rules") else {
        return Ok(rules);
    };
    if raw.is_null() {
        return Ok(rules);
    }
    let map = raw
        .as_object()
        .ok_or_else(|| ToolError::invalid("column_rules must be an object mapping column header to transform"))?;
    for (col, spec) in map {
        let tf: ColumnTransform = serde_json::from_value(spec.clone()).map_err(|e| {
            ToolError::invalid(format!("invalid column_rules['{col}'] transform: {e}"))
        })?;
        rules.insert(col.clone(), tf);
    }
    Ok(rules)
}

fn get_tabular_anonymization_risks(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["csv", "tsv", "xlsx"],
        true,
    )?;
    let fmt = TabularFormat::from_path(&path)
        .ok_or_else(|| ToolError::invalid("unsupported tabular file extension (expected .csv, .tsv, or .xlsx)"))?;
    let sheet_name = args.opt_str("sheet_name")?;
    let header_row = args.opt_usize("header_row")?.unwrap_or(1).max(1);
    let target_k = args.opt_usize("target_k")?.unwrap_or(5).max(1);
    let target_l = args.opt_usize("target_l")?.unwrap_or(2).max(1);
    let qi_cols = parse_string_list(args, "quasi_identifier_columns")?;
    let sensitive_cols = parse_string_list(args, "sensitive_columns")?;

    let bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let dataset = read_table_bytes(&bytes, fmt, sheet_name, header_row)
        .map_err(ToolError::invalid)?;
    let report = assess_table_risks(
        &dataset,
        target_k,
        target_l,
        qi_cols.as_deref(),
        sensitive_cols.as_deref(),
    )
    .map_err(ToolError::invalid)?;
    serde_json::to_value(report).map_err(|e| ToolError::new("internal", e.to_string()))
}

fn export_anonymized_table(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let src_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["csv", "tsv", "xlsx"],
        true,
    )?;
    let out_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        &["csv", "xlsx"],
        false,
    )?;
    if fs::symlink_metadata(&out_path).is_ok() {
        return Err(ToolError::invalid(format!(
            "destination already exists: {}",
            out_path.display()
        )));
    }
    let audit_path = match args.opt_str("audit_output_path")? {
        Some(raw) => {
            let p = paths::resolve(&service.allow_dirs, raw, &["json"], false)?;
            if p == out_path {
                return Err(ToolError::invalid(
                    "audit_output_path must differ from output_path",
                ));
            }
            if fs::symlink_metadata(&p).is_ok() {
                return Err(ToolError::invalid(format!(
                    "audit destination already exists: {}",
                    p.display()
                )));
            }
            Some(p)
        }
        None => None,
    };

    let src_fmt = TabularFormat::from_path(&src_path)
        .ok_or_else(|| ToolError::invalid("unsupported source tabular format"))?;
    let out_fmt = TabularFormat::from_path(&out_path)
        .ok_or_else(|| ToolError::invalid("unsupported output tabular format (use .csv or .xlsx)"))?;

    let sheet_name = args.opt_str("sheet_name")?;
    let header_row = args.opt_usize("header_row")?.unwrap_or(1).max(1);
    let target_k = args.opt_usize("target_k")?.unwrap_or(5).max(1);
    let target_l = args.opt_usize("target_l")?.unwrap_or(2).max(1);
    let suppress_below_k = args.opt_bool("suppress_below_k")?.unwrap_or(true);
    let salt = args.opt_str("salt")?.map(str::to_string);
    let qi_cols = parse_string_list(args, "quasi_identifier_columns")?;
    let sensitive_cols = parse_string_list(args, "sensitive_columns")?;
    let column_rules = parse_column_rules(args)?;

    let src_bytes =
        fs::read(&src_path).map_err(|e| ToolError::invalid(format!("{}: {e}", src_path.display())))?;
    let source_sha256 = sha256_hex(&src_bytes);
    let dataset = read_table_bytes(&src_bytes, src_fmt, sheet_name, header_row)
        .map_err(ToolError::invalid)?;

    let opts = AnonymizeOptions {
        target_k,
        target_l,
        suppress_below_k,
        salt,
        quasi_identifier_columns: qi_cols,
        sensitive_columns: sensitive_cols,
        column_rules,
    };
    let mut result = anonymize_table(&dataset, &opts).map_err(ToolError::invalid)?;
    let out_bytes = write_table_bytes(
        &result.headers,
        &result.rows,
        out_fmt,
        &result.audit.sheet_name,
    )
    .map_err(ToolError::invalid)?;
    let output_sha256 = sha256_hex(&out_bytes);
    result.audit.source_sha256 = Some(source_sha256);
    result.audit.output_sha256 = Some(output_sha256);

    write_new_copy(&out_path, &out_bytes)?;
    let audit_written = if let Some(ref ap) = audit_path {
        let json_bytes = serde_json::to_vec_pretty(&result.audit)
            .map_err(|e| ToolError::new("internal", e.to_string()))?;
        write_new_copy(ap, &json_bytes)?;
        Some(ap.display().to_string())
    } else {
        None
    };

    Ok(json!({
        "written": out_path.display().to_string(),
        "audit_written": audit_written,
        "format": out_fmt.extension(),
        "rows_in": result.audit.rows_in,
        "rows_out": result.audit.rows_out,
        "suppressed_rows": result.audit.suppressed_rows,
        "audit": result.audit,
    }))
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "app_get_tabular_anonymization_risks",
            description: "Analyze a CSV/TSV/XLSX table for direct identifiers, quasi-identifiers, DLP patterns, and k-anonymity / l-diversity re-identification risk without returning raw cell values.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable .csv, .tsv, or .xlsx path.")),
                        ("sheet_name", string("Optional worksheet name for .xlsx inputs (defaults to first worksheet).")),
                        ("header_row", integer("1-based header row number (default 1).")),
                        ("target_k", integer("Target k-anonymity threshold (default 5).")),
                        ("target_l", integer("Target l-diversity threshold (default 2).")),
                        (
                            "quasi_identifier_columns",
                            json!({
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "Optional explicit list of quasi-identifier column headers."
                            }),
                        ),
                        (
                            "sensitive_columns",
                            json!({
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "Optional explicit list of sensitive attribute column headers evaluated for l-diversity."
                            }),
                        ),
                    ],
                    &["path"],
                )
            },
            run: get_tabular_anonymization_risks,
        },
        Tool {
            name: "app_export_anonymized_table",
            description: "Export a new anonymized CSV or XLSX copy with auto/explicit direct-identifier removal or keyed SHA-256 pseudonymization, quasi-identifier generalization (Japanese era dates, 47 prefectures, postal prefixes, age bands, numeric buckets), k-anonymity row suppression, residual DLP verification, and a privacy-safe audit certificate JSON. Never overwrites existing files.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable source .csv, .tsv, or .xlsx file path.")),
                        ("output_path", string("New destination .csv or .xlsx file path. Must not already exist.")),
                        ("audit_output_path", string("Optional new destination .json file path for the privacy-safe audit certificate.")),
                        ("sheet_name", string("Optional worksheet name for .xlsx inputs.")),
                        ("header_row", integer("1-based header row number (default 1).")),
                        ("target_k", integer("Target k-anonymity threshold (default 5).")),
                        ("target_l", integer("Target l-diversity threshold (default 2).")),
                        ("suppress_below_k", boolean("Drop rows in equivalence classes smaller than target_k after generalization (default true).")),
                        ("salt", string("Optional salt for deterministic keyed SHA-256 pseudonymization (uses 32-byte CSPRNG salt when omitted; never written to audit JSON).")),
                        (
                            "quasi_identifier_columns",
                            json!({
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "Optional explicit list of quasi-identifier column headers."
                            }),
                        ),
                        (
                            "sensitive_columns",
                            json!({
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "Optional explicit list of sensitive attribute column headers evaluated for l-diversity."
                            }),
                        ),
                        (
                            "column_rules",
                            json!({
                                "type": "object",
                                "additionalProperties": { "type": "object" },
                                "description": "Optional per-column transform specs keyed by column header, e.g. {\"kind\":\"pseudonymize\",\"prefix\":\"ID-\"} or {\"kind\":\"date_year_month\"}."
                            }),
                        ),
                    ],
                    &["path", "output_path"],
                )
            },
            run: export_anonymized_table,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;

    #[test]
    fn mcp_tabular_anonymization_assesses_and_exports_csv_and_xlsx_without_leaks() {
        let dir = tempfile::tempdir().unwrap();
        let src_csv = dir.path().join("【機２】住民健康調査.csv");
        let out_csv = dir.path().join("住民健康調査_anonymized.csv");
        let audit_json = dir.path().join("住民健康調査_audit.json");
        let csv_body = "\u{feff}社員番号,氏名,生年月日,郵便番号,住所,年齢,部署,傷病名,メール\r\n\
            E001,山田太郎,1985-04-12,100-0001,東京都千代田区霞が関1-1-1,39歳,総務課,高血圧,yamada@example.go.jp\r\n\
            E002,佐藤花子,昭和60年12月31日,100-0014,東京都港区芝公園1-2-3,38歳,総務課,糖尿病,sato@example.go.jp\r\n\
            E003,鈴木一郎,平成元年1月8日,530-0001,大阪府大阪市北区梅田1-1,35歳,福祉課,花粉症,suzuki@example.go.jp\r\n";
        fs::write(&src_csv, csv_body).unwrap();

        // Works even under default BlockConfidential because neither tool emits raw content.
        let mut service = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        let risks = service
            .call(
                "app_get_tabular_anonymization_risks",
                &json!({
                    "path": src_csv,
                    "target_k": 2,
                    "target_l": 2,
                }),
            )
            .unwrap();
        assert_eq!(risks["row_count"], 3);
        assert_eq!(risks["privacy_metrics"]["min_k"], 1);
        assert_eq!(risks["privacy_metrics"]["satisfies_k_anonymity"], false);
        let risks_str = risks.to_string();
        assert!(!risks_str.contains("山田太郎"));
        assert!(!risks_str.contains("yamada@example.go.jp"));

        let res = service
            .call(
                "app_export_anonymized_table",
                &json!({
                    "path": src_csv,
                    "output_path": out_csv,
                    "audit_output_path": audit_json,
                    "target_k": 2,
                    "target_l": 2,
                    "suppress_below_k": true,
                    "salt": "secret-salt-mcp-001",
                }),
            )
            .unwrap();
        assert_eq!(res["rows_in"], 3);
        assert_eq!(res["rows_out"], 2);
        assert_eq!(res["suppressed_rows"], 1);
        assert_eq!(res["audit"]["metrics_after"]["min_k"], 2);
        assert_eq!(res["audit"]["metrics_after"]["satisfies_k_anonymity"], true);
        assert_eq!(res["audit"]["passed_post_check"], true);
        assert_eq!(res["audit"]["residual_dlp_counts"], json!({}));

        let audit_text = fs::read_to_string(&audit_json).unwrap();
        for secret in [
            "secret-salt-mcp-001",
            "山田太郎",
            "佐藤花子",
            "鈴木一郎",
            "yamada@example.go.jp",
            "sato@example.go.jp",
            "E001",
        ] {
            assert!(!audit_text.contains(secret), "audit leaked: {secret}");
        }

        // Must never overwrite existing output file.
        let overwrite_err = service
            .call(
                "app_export_anonymized_table",
                &json!({
                    "path": src_csv,
                    "output_path": out_csv,
                }),
            )
            .unwrap_err();
        assert!(overwrite_err.message.contains("already exists"));

        // Export to XLSX and verify round-trip + literal string formula injection safety.
        let out_xlsx = dir.path().join("住民健康調査_anonymized.xlsx");
        let formula_csv = dir.path().join("formula_input.csv");
        fs::write(&formula_csv, "社員番号,メモ\r\nE100,=SUM(1+1)\r\nE101,=SUM(1+1)\r\n").unwrap();
        let xlsx_res = service
            .call(
                "app_export_anonymized_table",
                &json!({
                    "path": formula_csv,
                    "output_path": out_xlsx,
                    "target_k": 2,
                    "suppress_below_k": false,
                }),
            )
            .unwrap();
        assert_eq!(xlsx_res["format"], "xlsx");
        assert!(out_xlsx.exists());
        let written_xlsx = fs::read(&out_xlsx).unwrap();
        let round = read_table_bytes(&written_xlsx, TabularFormat::Xlsx, None, 1).unwrap();
        assert_eq!(round.headers, vec!["社員番号", "メモ"]);
        assert_eq!(round.rows.len(), 2);
        assert!(round.rows[0][0].starts_with("ID-"));
        assert_eq!(round.rows[0][1], "=SUM(1+1)");
    }
}
