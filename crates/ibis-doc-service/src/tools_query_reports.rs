// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Pure in-memory workbook query report metadata, parameter controls, and validation tools
//! (`xlsx_list_query_reports`, `xlsx_set_query_report_checks`, `xlsx_set_query_report_comparison`),
//! available on both desktop and WASM targets.

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use ibis_doc_model::query::{SqliteScalar, validate_sqlite_select};
use ibis_doc_model::{Command, SheetCommand};
use serde_json::{Value, json};

use crate::ToolError;
use crate::catalog::{Access, Tool, document_id, integer, object, string};
use crate::service::{Args, Service};

pub(crate) const REPORT_DEFINITION_BYTES: usize = 32 * 1024;
pub(crate) const MAX_REPORTS_PER_BATCH: usize = 12;

fn validate_report_select(sql: &str) -> Result<(), String> {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        validate_sqlite_select(sql)
    }
    #[cfg(target_family = "wasm")]
    {
        ibis_doc_model::query::validate_select(sql)
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux",
        target_family = "wasm"
    )))]
    {
        let trimmed = sql.trim().trim_end_matches(';').trim();
        let lower = trimmed.to_ascii_lowercase();
        if (lower.starts_with("select ") || lower.starts_with("with ")) && !trimmed.contains(';') {
            Ok(())
        } else {
            Err("expected a single read-only SELECT statement".into())
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub(crate) fn parse_scalar(value: &Value) -> Result<SqliteScalar<'_>, ToolError> {
    match value {
        Value::String(value) => Ok(SqliteScalar::Text(value)),
        Value::Number(value) if value.is_i64() => {
            Ok(SqliteScalar::Integer(value.as_i64().unwrap()))
        }
        Value::Number(value) if value.is_f64() => Ok(SqliteScalar::Real(value.as_f64().unwrap())),
        Value::Number(_) => Err(ToolError::invalid(
            "integer is outside SQLite's signed 64-bit range",
        )),
        _ => Err(ToolError::invalid("expected a string or number")),
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub(crate) fn sql_params(args: &Value) -> Result<Vec<Option<SqliteScalar<'_>>>, ToolError> {
    match args.get("params") {
        None => Ok(Vec::new()),
        Some(Value::Array(values)) if values.len() <= 100 => values
            .iter()
            .map(|value| {
                if value.is_null() {
                    Ok(None)
                } else {
                    parse_scalar(value).map(Some)
                }
            })
            .collect::<Result<Vec<_>, _>>(),
        _ => Err(ToolError::invalid(
            "params must be an array of at most 100 values",
        )),
    }
}

fn validate_sql_params_json(args: &Value) -> Result<(), ToolError> {
    let Some(raw) = args.get("params") else {
        return Ok(());
    };
    let Some(values) = raw.as_array().filter(|v| v.len() <= 100) else {
        return Err(ToolError::invalid(
            "params must be an array of at most 100 values",
        ));
    };
    for value in values {
        match value {
            Value::Null | Value::String(_) => {}
            Value::Number(n) if n.is_i64() || n.is_f64() => {}
            Value::Number(_) => {
                return Err(ToolError::invalid(
                    "integer is outside SQLite's signed 64-bit range",
                ));
            }
            _ => return Err(ToolError::invalid("expected a string or number")),
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportParameterKind {
    Text,
    Integer,
    Number,
}

impl ReportParameterKind {
    pub fn accepts(self, value: &Value) -> bool {
        match self {
            Self::Text => value.as_str().is_some_and(|text| text.len() <= 1024),
            Self::Integer => value.as_i64().is_some(),
            Self::Number => {
                value.as_i64().is_some()
                    || (value.is_f64() && value.as_f64().is_some_and(f64::is_finite))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportParameterControl {
    pub name: String,
    pub label: String,
    pub slot: usize,
    pub kind: ReportParameterKind,
    pub sheet: String,
    pub range: String,
}

pub fn report_parameter_controls(definition: &Value) -> Result<Vec<ReportParameterControl>, ToolError> {
    let Some(raw) = definition.get("parameter_controls") else {
        return Ok(Vec::new());
    };
    let controls: Vec<ReportParameterControl> = serde_json::from_value(raw.clone())
        .map_err(|_| ToolError::invalid("Invalid report parameter controls"))?;
    let mut names = std::collections::BTreeSet::new();
    let mut slots = std::collections::BTreeSet::new();
    if controls.len() > 12 {
        return Err(ToolError::invalid("Too many report parameter controls"));
    }
    for control in &controls {
        let range = ibis_doc_model::ai_sheet::parse_cell_range(&control.range);
        if control.name.is_empty()
            || control.name.len() > 64
            || !control
                .name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || control.label.trim().is_empty()
            || control.label.len() > 256
            || control.sheet.trim().is_empty()
            || !names.insert(&control.name)
            || !slots.insert(control.slot)
            || !(1..=100).contains(&control.slot)
            || !control
                .kind
                .accepts(&definition["params"][control.slot.saturating_sub(1)])
            || !range.is_some_and(|r| {
                r.last_column - r.first_column == 1 && r.last_row - r.first_row < 10_000
            })
        {
            return Err(ToolError::invalid(format!(
                "Invalid report parameter control: {}",
                control.name
            )));
        }
    }
    Ok(controls)
}

pub fn query_report_definition(
    workbook: &ibis_doc_model::Presentation,
    args: &Value,
) -> Result<Value, ToolError> {
    let table = args.str_arg("table")?;
    workbook
        .workbook
        .as_ref()
        .and_then(|book| {
            book.query_reports
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(table))
                .map(|(_, definition)| definition.clone())
        })
        .ok_or_else(|| {
            ToolError::new(
                "no_such_query_report",
                format!("No query report named {table}"),
            )
        })
}

/// Snapshot the report definitions before dispatching refresh I/O.
pub fn batch_query_report_definitions(
    workbook: &ibis_doc_model::Presentation,
    args: &Value,
) -> Result<Vec<(String, Value)>, ToolError> {
    let book = workbook
        .workbook
        .as_ref()
        .ok_or_else(|| ToolError::invalid("Workbook is missing"))?;
    let sheets = crate::tools_xlsx::workbook_sheets(workbook);
    let available = |name: &str| {
        sheets.iter().any(|(_, _, sheet)| {
            sheet
                .tables
                .iter()
                .any(|table| table.name.eq_ignore_ascii_case(name))
        })
    };
    let mut reports = Vec::new();
    if let Some(tables) = args.get("tables") {
        let tables = tables
            .as_array()
            .filter(|names| (1..=MAX_REPORTS_PER_BATCH).contains(&names.len()))
            .ok_or_else(|| ToolError::invalid("Specify 1 to 12 query tables"))?;
        let mut seen = std::collections::HashSet::new();
        for table in tables {
            let name = table
                .as_str()
                .filter(|name| seen.insert(name.to_ascii_lowercase()))
                .ok_or_else(|| ToolError::invalid("Query table names must be distinct strings"))?;
            if !available(name) {
                return Err(ToolError::new(
                    "no_such_query_report",
                    format!("No query table named {name}"),
                ));
            }
            reports.push((
                name.to_owned(),
                query_report_definition(workbook, &json!({"table":name}))?,
            ));
        }
    } else {
        for (name, definition) in &book.query_reports {
            if available(name) {
                if reports.len() == MAX_REPORTS_PER_BATCH {
                    return Err(ToolError::invalid(
                        "Choose up to 12 query tables for this batch",
                    ));
                }
                reports.push((name.clone(), definition.clone()));
            }
        }
    }
    if reports.is_empty() {
        return Err(ToolError::new(
            "no_such_query_report",
            "Workbook has no saved query reports",
        ));
    }
    Ok(reports)
}

pub(crate) fn list_query_reports(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let offset = args.opt_usize("offset")?.unwrap_or(0);
    let limit = args.opt_usize("limit")?.unwrap_or(20).clamp(1, 25);
    let open = crate::tools_xlsx::workbook_document(service, args.str_arg("document_id")?)?;
    let workbook = open.document.presentation();
    if args.opt_str("table")?.is_some() {
        let definition = query_report_definition(workbook, args)?;
        return Ok(json!({"table":args["table"],"definition":definition}));
    }
    let book = workbook
        .workbook
        .as_ref()
        .ok_or_else(|| ToolError::invalid("Workbook is missing"))?;
    let mut reports = crate::tools_xlsx::workbook_sheets(workbook)
        .into_iter()
        .flat_map(|(_, sheet, model)| {
            model.tables.iter().filter_map(move |table| {
                let definition = book.query_reports.get(&table.name)?;
                Some(json!({"table":table.name,"sheet":sheet,"sources":definition["sources"]}))
            })
        })
        .skip(offset);
    let results: Vec<_> = reports.by_ref().take(limit).collect();
    let mut result = json!({"reports":results});
    if reports.next().is_some() {
        result["next_offset"] = json!(offset + results.len());
    }
    Ok(result)
}

pub(crate) const LIST_QUERY_REPORTS: Tool = Tool {
    name: "xlsx_list_query_reports",
    description: "List saved query tables and the source slots needed to refresh them.",
    access: Access::Read,
    returns_content: true,
    schema: &|| {
        object(
            &[
                document_id(),
                (
                    "table",
                    string(
                        "Optional table name to inspect its saved SQL, parameters and source slots.",
                    ),
                ),
                ("offset", integer("First report to return (0-based).")),
                (
                    "limit",
                    integer("Maximum reports to return (default 20, maximum 25)."),
                ),
            ],
            &["document_id"],
        )
    },
    run: list_query_reports,
};

pub(crate) fn validate_report_checks(value: &Value) -> Result<&[Value], ToolError> {
    let checks = value
        .as_array()
        .filter(|checks| checks.len() <= 4)
        .ok_or_else(|| ToolError::invalid("checks must be an array of up to four count queries"))?;
    let mut names = std::collections::HashSet::new();
    for check in checks {
        crate::edit::only_known(check, &["name", "sql", "params", "max", "diagnostic"])?;
        let name = check.str_arg("name")?;
        if name.trim().is_empty() || name.chars().count() > 80 || !names.insert(name) {
            return Err(ToolError::invalid(
                "Check names must be distinct, nonblank and at most 80 characters",
            ));
        }
        validate_report_select(check.str_arg("sql")?)
            .map_err(|error| ToolError::invalid(format!("{name}: {error}")))?;
        validate_sql_params_json(check)?;
        if let Some(diagnostic) = check.get("diagnostic") {
            crate::edit::only_known(diagnostic, &["sql", "params"])?;
            validate_report_select(diagnostic.str_arg("sql")?)
                .map_err(|error| ToolError::invalid(format!("{name} diagnostic: {error}")))?;
            validate_sql_params_json(diagnostic)?;
        }
        if let Some(max) = check.get("max")
            && !max.as_i64().is_some_and(|max| max >= 0)
        {
            return Err(ToolError::invalid(
                "max must be a nonnegative signed 64-bit integer",
            ));
        }
    }
    Ok(checks)
}

pub(crate) fn check_report_budget(
    workbook: &ibis_doc_model::Presentation,
    replacing: Option<&str>,
    definition: &Value,
) -> Result<(), ToolError> {
    if workbook.workbook.as_ref().is_some_and(|book| {
        book.query_reports
            .iter()
            .filter(|(name, _)| Some(name.as_str()) != replacing)
            .map(|(_, definition)| definition.to_string().len())
            .sum::<usize>()
            .saturating_add(definition.to_string().len())
            > 512 * 1024
    }) {
        return Err(ToolError::invalid(
            "The workbook's saved query definitions exceed 512 KiB.",
        ));
    }
    Ok(())
}

pub(crate) const SET_QUERY_REPORT_CHECKS: Tool = Tool {
    name: "xlsx_set_query_report_checks",
    description: "Save read-only count checks on a query report. Checks run with its source bindings on every refresh. Optional diagnostics return example rows in previews. An empty list removes its checks.",
    access: Access::Edit,
    returns_content: false,
    schema: &|| {
        object(
            &[
                document_id(),
                ("table", string("Name of an existing query report.")),
                (
                    "checks",
                    json!({
                        "type":"array","maxItems":4,
                        "items":object(&[
                            ("name", string("Name to identify the check in preview results.")),
                            ("sql", string("One SELECT using the report's bound tables, returning one nonnegative integer.")),
                            ("params", json!({"type":"array","maxItems":100,"items":{"type":["string","number","null"]}})),
                            ("max", integer("Optional highest accepted count. Omit for an informational check.")),
                            ("diagnostic", object(&[
                                ("sql", string("Optional read-only SELECT for examples when the check finds issues during preview.")),
                                ("params", json!({"type":"array","maxItems":100,"items":{"type":["string","number","null"]}})),
                            ], &["sql"])),
                        ], &["name","sql"]),
                    }),
                ),
            ],
            &["document_id", "table", "checks"],
        )
    },
    run: set_query_report_checks,
};

pub(crate) fn set_query_report_checks(
    service: &mut Service,
    args: &Value,
) -> Result<Value, ToolError> {
    let checks = validate_report_checks(&args["checks"])?;
    let id = args.str_arg("document_id")?;
    let open = crate::tools_xlsx::workbook_document(service, id)?;
    let workbook = open.document.presentation();
    let name = args.str_arg("table")?;
    let mut definition = query_report_definition(workbook, args)?;
    let table = crate::tools_xlsx::workbook_sheets(workbook)
        .iter()
        .flat_map(|(_, _, sheet)| &sheet.tables)
        .find(|table| table.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| ToolError::invalid("The report table is missing."))?
        .name
        .clone();
    definition
        .as_object_mut()
        .ok_or_else(|| ToolError::invalid("Invalid report definition"))?
        .remove("checks");
    if !checks.is_empty() {
        definition["checks"] = json!(checks);
    }
    if definition.to_string().len() > REPORT_DEFINITION_BYTES {
        return Err(ToolError::invalid(
            "The saved report definition exceeds 32 KiB",
        ));
    }
    check_report_budget(workbook, Some(&table), &definition)?;
    let summary = json!({"table":table,"checks":checks.len()});
    crate::edit::execute(
        open,
        vec![Command::Sheet(SheetCommand::SetQueryReport {
            table,
            definition,
        })],
    )?;
    Ok(crate::edit::edited(id, open, summary, Vec::new()))
}

pub(crate) const SET_QUERY_REPORT_COMPARISON: Tool = Tool {
    name: "xlsx_set_query_report_comparison",
    description: "Save or remove comparison metadata on a saved report. Configure an additive metric and unit, a named rate with numerator and denominator columns, or an average with sum and count columns. Keys must be unique text.",
    access: Access::Edit,
    returns_content: false,
    schema: &|| {
        object(
            &[
                document_id(),
                ("table", string("Name of an existing query report.")),
                (
                    "comparison",
                    json!({"oneOf":[{"type":"null"},object(&[
                        ("key_column", string("Column containing unique string keys.")),
                        ("metric_column", string("Column containing an additive numeric metric.")),
                        ("unit", string("Unit of the metric, such as USD or items.")),
                    ], &["key_column","metric_column","unit"]),object(&[
                        ("kind", json!({"const":"rate"})),
                        ("key_column", string("Column containing unique string keys.")),
                        ("metric", string("Name used to query the rate.")),
                        ("numerator_column", string("Additive numerator column.")),
                        ("denominator_column", string("Additive denominator column.")),
                    ], &["kind","key_column","metric","numerator_column","denominator_column"]),object(&[
                        ("kind", json!({"const":"average"})),
                        ("key_column", string("Column containing unique string keys.")),
                        ("metric", string("Name used to query the average.")),
                        ("sum_column", string("Column containing group sums.")),
                        ("count_column", string("Column containing group counts.")),
                        ("unit", string("Optional unit of the resulting average.")),
                    ], &["kind","key_column","metric","sum_column","count_column"])]}),
                ),
            ],
            &["document_id", "table", "comparison"],
        )
    },
    run: set_query_report_comparison,
};

pub(crate) fn set_query_report_comparison(
    service: &mut Service,
    args: &Value,
) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &["document_id", "table", "comparison"])?;
    let comparison = args
        .get("comparison")
        .ok_or_else(|| ToolError::invalid("Supply comparison or null."))?;
    let id = args.str_arg("document_id")?;
    let open = crate::tools_xlsx::workbook_document(service, id)?;
    let workbook = open.document.presentation();
    let name = args.str_arg("table")?;
    let mut definition = query_report_definition(workbook, args)?;
    let table = crate::tools_xlsx::workbook_sheets(workbook)
        .iter()
        .flat_map(|(_, _, sheet)| &sheet.tables)
        .find(|table| table.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| ToolError::invalid("The report table is missing."))?;
    let properties = definition
        .as_object_mut()
        .ok_or_else(|| ToolError::invalid("Invalid report definition"))?;
    if comparison.is_null() {
        properties.remove("comparison");
    } else {
        let key = comparison.str_arg("key_column")?;
        let valid_columns = |columns: &[&str]| {
            columns.iter().enumerate().all(|(index, column)| {
                !column.trim().is_empty()
                    && !columns[..index].contains(column)
                    && table
                        .columns
                        .iter()
                        .filter(|name| name.as_str() == *column)
                        .count()
                        == 1
            })
        };
        let aggregate_columns = match comparison["kind"].as_str() {
            Some("rate") => Some(("numerator_column", "denominator_column")),
            Some("average") => Some(("sum_column", "count_column")),
            _ => None,
        };
        if let Some((left, right)) = aggregate_columns {
            let mut known = vec!["kind", "key_column", "metric", left, right];
            if comparison["kind"] == "average" {
                known.push("unit");
                if comparison.get("unit").is_some() {
                    let unit = comparison.str_arg("unit")?;
                    if unit.trim().is_empty() || unit.len() > 128 {
                        return Err(ToolError::invalid(
                            "Supply a nonempty unit of at most 128 bytes.",
                        ));
                    }
                }
            }
            crate::edit::only_known(comparison, &known)?;
            let metric = comparison.str_arg("metric")?;
            if metric.trim().is_empty()
                || metric.len() > 128
                || !valid_columns(&[key, comparison.str_arg(left)?, comparison.str_arg(right)?])
            {
                return Err(ToolError::invalid(
                    "Supply three distinct, uniquely named report columns and a nonempty metric name of at most 128 bytes.",
                ));
            }
        } else {
            crate::edit::only_known(comparison, &["key_column", "metric_column", "unit"])?;
            let metric = comparison.str_arg("metric_column")?;
            let unit = comparison.str_arg("unit")?;
            if !valid_columns(&[key, metric]) || unit.trim().is_empty() || unit.len() > 128 {
                return Err(ToolError::invalid(
                    "Supply two distinct, uniquely named report columns and a nonempty unit of at most 128 bytes.",
                ));
            }
        }
        properties.insert("comparison".into(), comparison.clone());
    }
    if definition.to_string().len() > REPORT_DEFINITION_BYTES {
        return Err(ToolError::invalid(
            "The saved report definition exceeds 32 KiB",
        ));
    }
    check_report_budget(workbook, Some(&table.name), &definition)?;
    let table = table.name.clone();
    let summary = json!({"table":table,"comparison":comparison});
    crate::edit::execute(
        open,
        vec![Command::Sheet(SheetCommand::SetQueryReport {
            table,
            definition,
        })],
    )?;
    Ok(crate::edit::edited(id, open, summary, Vec::new()))
}
