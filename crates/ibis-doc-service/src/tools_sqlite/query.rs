// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

pub(super) fn list_tables(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let tables = sqlite_tables(&database(service, args)?).map_err(sqlite_error)?;
    Ok(json!({"tables": tables}))
}

pub(super) fn describe_table(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let table = args.str_arg("table")?;
    let columns = sqlite_columns(&database(service, args)?, table).map_err(sqlite_error)?;
    Ok(json!({"table": table, "columns": columns}))
}

pub(super) fn parse_scalar(value: &Value) -> Result<SqliteScalar<'_>, ToolError> {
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

pub(super) fn count_filter(filter: &Value) -> Result<(&str, SqlitePredicate<'_>), ToolError> {
    use SqlitePredicate::*;

    crate::edit::only_known(filter, &["column", "operator", "value"])?;
    let column = filter.str_arg("column")?;
    let operator = filter.str_arg("operator")?;
    let value = filter.get("value");
    let predicate = match operator {
        "is_null" | "is_not_null" if value.is_some() => {
            return Err(ToolError::invalid("omit value for is_null and is_not_null"));
        }
        "is_null" => IsNull,
        "is_not_null" => IsNotNull,
        _ => {
            let value = parse_scalar(
                value.ok_or_else(|| ToolError::invalid("comparison filters require a value"))?,
            )?;
            match operator {
                "eq" => Equal(value),
                "ne" => NotEqual(value),
                "lt" => LessThan(value),
                "le" => AtMost(value),
                "gt" => GreaterThan(value),
                "ge" => AtLeast(value),
                _ => return Err(ToolError::invalid("unknown SQLite filter operator")),
            }
        }
    };
    Ok((column, predicate))
}

pub(super) fn count_rows(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let table = args.str_arg("table")?;
    let group_by = args.opt_str("group_by")?;
    let limit = args.opt_usize("limit")?.unwrap_or(25).clamp(1, 100);
    let filters: &[Value] = match args.get("filters") {
        None => &[],
        Some(Value::Array(filters)) if filters.len() <= MAX_FILTERS => filters,
        _ => {
            return Err(ToolError::invalid(format!(
                "filters must be an array with at most {MAX_FILTERS} conditions"
            )));
        }
    };
    let predicates = filters
        .iter()
        .map(count_filter)
        .collect::<Result<Vec<_>, _>>()?;
    let mut result = sqlite_count(
        &database(service, args)?,
        table,
        group_by,
        &predicates,
        limit,
    )
    .map_err(sqlite_error)?;
    if !filters.is_empty() {
        result["filters"] = json!(filters);
    }
    result["table"] = json!(table);
    if let Some(group_by) = group_by {
        result["group_by"] = json!(group_by);
    }
    Ok(result)
}

pub(super) fn query_properties() -> Vec<(&'static str, Value)> {
    vec![
        source_path(),
        (
            "sql",
            string("One SQLite SELECT or WITH query. Use positional ? parameters."),
        ),
        datasets_property(),
        (
            "params",
            json!({"type":"array","maxItems":100,"items":{"type":["string","number","null"]}}),
        ),
    ]
}

pub(super) fn datasets_property() -> (&'static str, Value) {
    (
        "datasets",
        json!({
            "type":"array","minItems":1,"maxItems":8,
            "description":"Register CSV, Parquet, Arrow IPC, JSON Lines, Avro, SQLite and UTF-8 log files. Logs expose line_number and message.",
            "items":object(&[
                ("source", string("Path to a supported dataset file in an allowed folder.")),
                ("alias", string("SQL table name to register for this dataset.")),
                ("table", string("Source table name, required for SQLite files.")),
                ("recover", json!({"type":"boolean","description":"JSON Lines only: retain invalid records with _jsonl_line and _jsonl_error. Defaults to false."})),
                ("sample_lines", json!({"type":"integer","minimum":1,"maximum":200,
                    "description":"JSON Lines only: sample the first physical lines with recovery and infer columns from this sample. Cannot be combined with paths."})),
                ("paths", json!({
                    "type":"array","minItems":1,"maxItems":254,"uniqueItems":true,
                    "items":{"type":"string","minLength":1},
                    "description":"JSON Lines only: select nested fields by JSON Pointer, in order. Includes recovery diagnostics. Mutually exclusive with columns."
                })),
                ("where", json!({
                    "type":"object","minProperties":1,"maxProperties":MAX_FILTERS,
                    "additionalProperties":{"anyOf":[
                        {"type":["string","number","boolean","null"]},
                        {"type":"object","minProperties":1,"additionalProperties":false,"properties":{
                            "lt":{"type":["string","number"]},"lte":{"type":["string","number"]},
                            "gt":{"type":["string","number"]},"gte":{"type":["string","number"]}
                        }}
                    ]},
                    "description":"Parquet only: equality or range conditions, combined with AND. Scalar null matches missing values."
                })),
                ("columns", json!({
                    "type":"array","minItems":1,"maxItems":256,"uniqueItems":true,
                    "items":{"type":"string","minLength":1},
                    "description":"Parquet, Arrow IPC, JSON Lines and Avro: exact column names to load, in order. Omit to load all columns."
                })),
            ], &["source","alias"]),
        }),
    )
}

pub(super) fn sql_params(args: &Value) -> Result<Vec<Option<SqliteScalar<'_>>>, ToolError> {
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

pub(super) fn query_session(service: &Service, args: &Value) -> Result<SqliteQuerySession, ToolError> {
    if args.get("datasets").is_some() && args.opt_str(PATH)?.is_some() {
        return Err(ToolError::invalid("use path for a SQLite database or datasets for registered tables"));
    }
    batch_session(service, args, false)
}

pub(super) fn memory_query_session(service: &Service, args: &Value) -> Result<SqliteQuerySession, ToolError> {
    if let Some(specs) = args.get("datasets") {
        if args.opt_str(PATH)?.is_some() {
            return Err(ToolError::invalid(
                "use path for a SQLite database or datasets for registered tables",
            ));
        }
        SqliteQuerySession::from_datasets(&load_datasets(service, specs)?).map_err(sqlite_error)
    } else {
        SqliteQuerySession::from_file(&database(service, args)?).map_err(sqlite_error)
    }
}

pub(super) fn run_session_query(
    session: &SqliteQuerySession,
    args: &Value,
    max_rows: usize,
    max_bytes: usize,
) -> Result<SqliteRows, ToolError> {
    #[cfg(feature = "report-profiling")]
    let _timer = ibis_doc_model::query::report_profile::Timer::start(
        ibis_doc_model::query::report_profile::Phase::Sql,
    );
    session
        .query(
            args.str_arg("sql")?,
            &sql_params(args)?,
            max_rows,
            max_bytes,
        )
        .map_err(sqlite_error)
}

pub(super) fn run_query(
    service: &Service,
    args: &Value,
    max_rows: usize,
    max_bytes: usize,
) -> Result<SqliteRows, ToolError> {
    run_session_query(&report_session(service, args, true)?, args, max_rows, max_bytes)
}

pub(super) fn query(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let limit = args.opt_usize("limit")?.unwrap_or(50).clamp(1, 1000);
    let result = run_query(service, args, limit, service.limits.page_bytes)?;
    Ok(json!({
        "sql": args["sql"], "params": args.get("params").cloned().unwrap_or_else(|| json!([])),
        "columns": result.columns, "rows": result.rows, "truncated": result.truncated,
    }))
}

pub(super) fn check_dataset_join(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &["datasets", "left", "right"])?;
    let datasets = args["datasets"]
        .as_array()
        .filter(|data| data.len() == 2)
        .ok_or_else(|| ToolError::invalid("provide exactly two datasets"))?;
    let quote = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let keys = |side: &Value| {
        crate::edit::only_known(side, &["alias", "keys"])?;
        let names = side["keys"]
            .as_array()
            .filter(|names| (1..=8).contains(&names.len()))
            .ok_or_else(|| ToolError::invalid("provide one to eight key columns"))?;
        names
            .iter()
            .map(|name| {
                name.as_str()
                    .filter(|name| !name.is_empty() && name.len() <= 1024 && !name.contains('\0'))
                    .map(str::to_owned)
                    .ok_or_else(|| ToolError::invalid("invalid key column name"))
            })
            .collect::<Result<Vec<_>, _>>()
    };
    let left = args["left"].str_arg("alias")?;
    let right = args["right"].str_arg("alias")?;
    if left.eq_ignore_ascii_case(right)
        || ![left, right].iter().all(|alias| {
            datasets
                .iter()
                .any(|data| data["alias"].as_str() == Some(alias))
        })
    {
        return Err(ToolError::invalid(
            "choose the two distinct registered aliases",
        ));
    }
    let left_keys = keys(&args["left"])?;
    let right_keys = keys(&args["right"])?;
    if left_keys.len() != right_keys.len() {
        return Err(ToolError::invalid(
            "the two keys must have the same number of columns",
        ));
    }
    if [&left_keys, &right_keys].into_iter().any(|names| {
        names
            .iter()
            .map(|name| name.to_ascii_lowercase())
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != names.len()
    }) {
        return Err(ToolError::invalid("each key column must be distinct"));
    }
    // Group one combined key stream so each group has both counts without
    // materializing the joined input or repeatedly scanning a lookup table.
    let projected_keys = |alias: &str, names: &[String], side: u32| {
        let columns = names
            .iter()
            .map(|name| format!("d.{}", quote(name)))
            .collect::<Vec<_>>();
        let projected = columns
            .iter()
            .enumerate()
            .map(|(index, column)| {
                // Remove affinity so identifiers like "001" stay distinct from 1.
                format!("+{column} COLLATE BINARY AS k{index}")
            })
            .collect::<Vec<_>>()
            .join(", ");
        let missing = columns
            .iter()
            .map(|column| format!("{column} IS NULL"))
            .collect::<Vec<_>>()
            .join(" OR ");
        format!(
            "SELECT {projected}, ({missing}) AS missing, {side} AS side FROM {} d",
            quote(alias)
        )
    };
    let group = (0..left_keys.len())
        .map(|i| format!("k{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let stem = (0..=2)
        .map(|i| format!("_ibis_join_{i}_"))
        .find(|stem| {
            ["rows", "counts"].iter().all(|suffix| {
                let candidate = format!("{stem}{suffix}");
                !left.eq_ignore_ascii_case(&candidate) && !right.eq_ignore_ascii_case(&candidate)
            })
        })
        .expect("at most two source aliases can shadow a CTE stem");
    let rows = format!("{stem}rows");
    let counts = format!("{stem}counts");
    let sql = format!(
        "WITH {rows} AS ({} UNION ALL {}),
         {counts} AS (
             SELECT missing, SUM(side = 1) AS l, SUM(side = 2) AS r
             FROM {rows} GROUP BY {group}, missing
         )
         SELECT COALESCE(SUM(l), 0) AS left_rows,
                COALESCE(SUM(r), 0) AS right_rows,
                COALESCE(SUM(CASE WHEN missing THEN l ELSE 0 END), 0) AS left_null_key_rows,
                COALESCE(SUM(CASE WHEN missing THEN r ELSE 0 END), 0) AS right_null_key_rows,
                COALESCE(SUM(NOT missing AND l > 1), 0) AS left_duplicate_keys,
                COALESCE(SUM(NOT missing AND r > 1), 0) AS right_duplicate_keys,
                COALESCE(SUM(CASE WHEN NOT missing AND r = 0 THEN l ELSE 0 END), 0) AS left_unmatched_rows,
                COALESCE(SUM(CASE WHEN NOT missing AND l = 0 THEN r ELSE 0 END), 0) AS right_unmatched_rows,
                COALESCE(SUM(CASE WHEN NOT missing AND r > 1 THEN l ELSE 0 END), 0) AS left_rows_repeated,
                COALESCE(SUM(CASE WHEN NOT missing AND l > 1 THEN r ELSE 0 END), 0) AS right_rows_repeated,
                COALESCE(SUM(CASE WHEN NOT missing THEN l * r ELSE 0 END), 0) AS inner_join_rows
         FROM {counts}",
        projected_keys(left, &left_keys, 1), projected_keys(right, &right_keys, 2),
    );
    let request = json!({"datasets":datasets,"sql":sql});
    let result = run_query(service, &request, 1, service.limits.page_bytes)?;
    let row = result
        .rows
        .first()
        .filter(|_| !result.truncated)
        .ok_or_else(|| ToolError::invalid("join diagnostics did not fit the result limit"))?;
    let counts = result
        .columns
        .into_iter()
        .zip(row.iter().cloned())
        .collect::<serde_json::Map<_, _>>();
    Ok(json!({"left":args["left"],"right":args["right"],"counts":counts}))
}

/// The saved query used by the desktop JSON Lines range picker.
pub const JSON_LINES_RANGE_SQL: &str = "SELECT * FROM input WHERE _jsonl_line >= ?1 AND (?2 IS NULL OR _jsonl_line <= ?2) AND (?3 = 0 OR _jsonl_error IS NOT NULL) ORDER BY _jsonl_line LIMIT ?4";

pub(super) fn json_lines_range(query: &Value) -> Option<(&Value, ibis_doc_model::query::JsonLinesRange)> {
    use ibis_doc_model::query::JsonLinesRange;
    if query["sql"] != JSON_LINES_RANGE_SQL || !query[PATH].is_null() {
        return None;
    }
    let [source] = query["datasets"].as_array()?.as_slice() else { return None };
    if source["alias"] != "input" || !source["table"].is_null()
        || !source.as_object()?.keys().all(|key| matches!(key.as_str(), "source" | "alias" | "table" | "paths"))
        || !source["paths"].is_array()
        || source_kind(Path::new(source["source"].as_str()?)) != "json_lines"
    {
        return None;
    }
    let [first, last, errors_only, limit] = query["params"].as_array()?.as_slice() else { return None };
    let positive = |value: &Value| usize::try_from(value.as_u64()?).ok().filter(|&n| n > 0);
    let first = positive(first)?;
    let last = if last.is_null() { None } else { Some(positive(last)?) };
    let errors_only = match errors_only.as_u64()? {
        0 => false,
        1 => true,
        _ => return None,
    };
    let limit = positive(limit)?;
    if last.is_some_and(|last| last < first) || limit > 1_000 {
        return None;
    }
    Some((source, JsonLinesRange { first, last, errors_only, limit }))
}

pub(super) fn report_session(
    service: &Service,
    query: &Value,
    allow_range: bool,
) -> Result<SqliteQuerySession, ToolError> {
    if allow_range && let Some((source, range)) = json_lines_range(query) {
        let path = paths::resolve(
            &service.allow_dirs, source.str_arg("source")?, DATASET_EXTENSIONS, true,
        )?;
        if source_kind(&path) == "json_lines" {
            let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
            if !metadata.is_file() || metadata.len() > dataset_file_limit(&service.limits, "json_lines") {
                return Err(ToolError::invalid("Dataset exceeds the file size limit"));
            }
            let fields = dataset_names(&source["paths"], 254)
                .ok_or_else(|| ToolError::invalid("paths must contain 1 to 254 non-empty JSON Pointers"))?;
            match DiskDataset::collect_json_lines_range(&path, &fields, range) {
                Ok(table) => return SqliteQuerySession::from_datasets(&[("input".into(), table)]).map_err(sqlite_error),
                Err(error) if error == DATASET_MEMORY_LIMIT => {}
                Err(error) => return Err(sqlite_error(error)),
            }
        }
    }
    query_session(service, query)
}

pub(super) fn prepare_export(service: &Service, args: &Value) -> Result<(SqliteRows, Value), ToolError> {
    let session = report_session(service, args, true)?;
    prepare_session_export(&session, args)
}

pub(super) fn prepare_session_export(session: &SqliteQuerySession, args: &Value) -> Result<(SqliteRows, Value), ToolError> {
    let rows = require_complete(run_session_query(session, args, 10_000, 4 * 1024 * 1024)?)?;
    let mut definition = saved_definition(args)?;
    if let Some(schema) = report_input_schema(session)? {
        set_input_schema(&mut definition, &schema);
    }
    Ok((rows, definition))
}

pub(super) fn require_complete(rows: SqliteRows) -> Result<SqliteRows, ToolError> {
    if rows.truncated {
        return Err(ToolError::new(
            "result_too_large",
            "The complete result exceeds the table export limit. Narrow the query.",
        ));
    }
    Ok(rows)
}

pub(super) fn query_to_table(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let (rows, definition) = prepare_export(service, args)?;
    crate::tools_pivot::write_table(service, args, rows, definition)
}

/// The complete database result stays in-process between the worker and the draft.
pub struct SqliteTableExport {
    pub(super) arguments: Value,
    pub(super) rows: SqliteRows,
    pub(super) definition: Value,
    pub(super) refresh: Option<RefreshReview>,
}

impl SqliteTableExport {
    pub fn stage(
        self,
        document: &mut ibis_doc_model::Document,
        context: crate::DraftToolContext,
    ) -> Result<(Value, Vec<ibis_doc_model::Command>), ToolError> {
        crate::service::run_draft_operation(
            ibis_formats::Kind::Workbook,
            document,
            context,
            self.arguments,
            |service, args| {
                if let Some(review) = self.refresh {
                    apply_single_refresh(service, args, self.rows, &self.definition, &review)
                } else {
                    crate::tools_pivot::write_table(service, args, self.rows, self.definition)
                }
            },
        )
    }
}

pub fn prepare_selected_sqlite_export(
    path: &Path,
    args: Value,
) -> Result<SqliteTableExport, ToolError> {
    prepare_selected_datasets_export(std::slice::from_ref(&path.to_path_buf()), args)
}

pub fn prepare_selected_datasets_export(
    paths: &[PathBuf],
    mut args: Value,
) -> Result<SqliteTableExport, ToolError> {
    let service = selected_sources(paths, &mut args)?;
    let (rows, definition) = prepare_export(&service, &args)?;
    Ok(SqliteTableExport {
        arguments: args,
        rows,
        definition,
        refresh: None,
    })
}

/// Open a bounded JSON Lines preview and return its logical position in the file.
pub fn prepare_selected_json_lines_preview(
    path: PathBuf,
    destination_sheet: String,
) -> Result<(SqliteTableExport, ibis_doc_model::query::JsonLinesPreviewCursor), ToolError> {
    const PREVIEW_LINES: usize = 200;
    let mut args = json!({
        "destination_sheet": destination_sheet,
        "anchor": "A1",
        "sql": "SELECT * FROM input ORDER BY _jsonl_line",
        "datasets": [{"source":"1","alias":"input","sample_lines":PREVIEW_LINES}],
    });
    let service = selected_sources(std::slice::from_ref(&path), &mut args)?;
    let spec = &args["datasets"][0];
    let path = paths::resolve(&service.allow_dirs, spec.str_arg("source")?, DATASET_EXTENSIONS, true)?;
    if source_kind(&path) != "json_lines" {
        return Err(ToolError::invalid("Select a JSON Lines file"));
    }
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() || metadata.len() > dataset_file_limit(&service.limits, "json_lines") {
        return Err(ToolError::invalid("Dataset exceeds the file size limit"));
    }
    let (table, cursor) =
        DiskDataset::collect_json_lines_sample(&path, PREVIEW_LINES)
            .map_err(sqlite_error)?;
    let session = SqliteQuerySession::from_datasets(&[("input".into(), table)]).map_err(sqlite_error)?;
    let (rows, definition) = prepare_session_export(&session, &args)?;
    Ok((SqliteTableExport { arguments: args, rows, definition, refresh: None }, cursor))
}

pub(super) fn parquet_filter_value(value: &Value) -> Result<ibis_doc_model::CellValue, ToolError> {
    use ibis_doc_model::CellValue;
    match value {
        Value::String(value) => Ok(CellValue::Text(value.clone())),
        Value::Bool(value) => Ok(CellValue::Bool(*value)),
        Value::Null => Ok(CellValue::Empty),
        Value::Number(value) => value
            .as_f64()
            .filter(|n| n.is_finite() && (value.is_f64() || n.abs() < (1_u64 << 53) as f64))
            .map(CellValue::Number)
            .ok_or_else(|| ToolError::invalid("Parquet filter number exceeds exact numeric range")),
        _ => Err(ToolError::invalid(
            "Parquet filter values must be scalar or null",
        )),
    }
}

pub(super) fn parquet_predicate(value: &Value) -> Result<ParquetPredicate, ToolError> {
    let Some(bounds) = value.as_object() else {
        return parquet_filter_value(value).map(ParquetPredicate::Equal);
    };
    if bounds.is_empty() {
        return Err(ToolError::invalid(
            "A Parquet range must specify at least one bound",
        ));
    }
    bounds
        .iter()
        .map(|(key, value)| {
            let bound = match key.as_str() {
                "lt" => ParquetBound::Lt,
                "lte" => ParquetBound::Le,
                "gt" => ParquetBound::Gt,
                "gte" => ParquetBound::Ge,
                _ => {
                    return Err(ToolError::invalid(
                        "Parquet range operators are lt, lte, gt and gte",
                    ));
                }
            };
            if !(value.is_string() || value.is_number()) {
                return Err(ToolError::invalid(
                    "Parquet range bounds must be strings or numbers",
                ));
            }
            Ok((bound, parquet_filter_value(value)?))
        })
        .collect::<Result<Vec<_>, ToolError>>()
        .map(ParquetPredicate::Range)
}

pub(super) fn dataset_alias<'a>(
    spec: &'a Value,
    aliases: &mut std::collections::HashSet<String>,
) -> Result<&'a str, ToolError> {
    let alias = spec.str_arg("alias")?;
    if alias.is_empty()
        || alias.len() > 128
        || !alias.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || alias.as_bytes()[0].is_ascii_digit()
        || !aliases.insert(alias.to_ascii_lowercase())
    {
        return Err(ToolError::invalid(
            "dataset aliases must be distinct SQL identifiers using letters, digits or underscores",
        ));
    }
    Ok(alias)
}

pub(super) fn parquet_filters<'a>(spec: &'a Value, kind: &str) -> Result<Vec<(&'a str, ParquetPredicate)>, ToolError> {
    let Some(filters) = spec.get("where") else { return Ok(Vec::new()) };
    if kind != "parquet" {
        return Err(ToolError::invalid("where is only used for Parquet datasets"));
    }
    filters.as_object()
        .filter(|items| (1..=MAX_FILTERS).contains(&items.len()))
        .ok_or_else(|| ToolError::invalid(format!("where must have 1 to {MAX_FILTERS} conditions")))?
        .iter()
        .map(|(name, value)| Ok((name.as_str(), parquet_predicate(value)?)))
        .collect()
}

pub(super) fn json_lines_dataset(
    spec: &Value,
    path: PathBuf,
    columns: Vec<String>,
) -> Result<DiskDataset, ToolError> {
    if let Some(sample) = spec.get("sample_lines") {
        if spec.get("paths").is_some() {
            return Err(ToolError::invalid("sample_lines cannot be combined with paths"));
        }
        let lines = sample.as_u64().filter(|lines| (1..=200).contains(lines))
            .ok_or_else(|| ToolError::invalid("sample_lines must be an integer between 1 and 200"))?;
        return Ok(DiskDataset::JsonLinesSample(path, columns, lines as usize));
    }
    if let Some(paths) = spec.get("paths") {
        if spec.get("columns").is_some() {
            return Err(ToolError::invalid("Use either paths or columns for JSON Lines"));
        }
        let paths = dataset_names(paths, 254)
            .ok_or_else(|| ToolError::invalid("paths must contain 1 to 254 non-empty JSON Pointers"))?;
        return Ok(DiskDataset::JsonLinesPaths(path, paths));
    }
    if spec.opt_bool("recover")?.unwrap_or(false) {
        return Ok(DiskDataset::RecoverableJsonLines(path, columns));
    }
    Ok(DiskDataset::JsonLines(path, columns))
}

pub(super) fn dataset_names(value: &Value, limit: usize) -> Option<Vec<String>> {
    value.as_array()
        .filter(|items| (1..=limit).contains(&items.len()))?
        .iter()
        .map(|item| item.as_str().filter(|name| !name.is_empty()).map(str::to_owned))
        .collect()
}

pub(super) fn dataset_columns(spec: &Value, kind: &str) -> Result<Vec<String>, ToolError> {
    match spec.get("columns") {
        None => Ok(Vec::new()),
        Some(_) if !matches!(kind, "parquet" | "arrow_ipc" | "json_lines" | "avro" | "jet" | "ese" | "pst") => Err(ToolError::invalid(
            "columns is only used for Parquet, Arrow IPC, JSON Lines, Avro, Access, ESE and Outlook datasets",
        )),
        Some(value) => dataset_names(value, 256)
            .ok_or_else(|| ToolError::invalid("columns must contain 1 to 256 non-empty column names")),
    }
}

pub(super) fn describe_datasets(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &["datasets"])?;
    let mut result = Vec::new();
    let envelope_bytes = r#"{"datasets":[]}"#.len();
    let mut remaining = service.limits.page_bytes.saturating_sub(envelope_bytes);
    visit_datasets(service, &args["datasets"], true, |alias, kind, source_table, table| {
        let columns: Vec<_> = table.columns.into_iter().map(|column| {
            json!({"name": column.name, "sql_type": dataset_sql_type(column.ty)})
        }).collect();
        let mut entry = json!({"alias": alias, "format": kind, "columns": columns});
        if let Some(name) = source_table {
            entry["table"] = json!(name);
        }
        let bytes = entry.to_string().len() + usize::from(!result.is_empty());
        remaining = remaining.checked_sub(bytes)
            .ok_or_else(|| ToolError::new("result_too_large", "Dataset schema exceeds the response limit"))?;
        result.push(entry);
        Ok(())
    })?;
    Ok(json!({"datasets": result}))
}

pub(super) fn load_datasets(service: &Service, specs: &Value) -> Result<Vec<(String, QTable)>, ToolError> {
    let mut datasets = Vec::new();
    visit_datasets(service, specs, false, |alias, _, _, table| {
        datasets.push((alias.to_owned(), table));
        Ok(())
    })?;
    Ok(datasets)
}

pub(super) fn visit_datasets(
    service: &Service,
    specs: &Value,
    schema_only: bool,
    mut visit: impl FnMut(&str, &str, Option<&str>, QTable) -> Result<(), ToolError>,
) -> Result<(), ToolError> {
    use ibis_doc_model::CellValue;
    let specs = specs
        .as_array()
        .filter(|items| (1..=8).contains(&items.len()))
        .ok_or_else(|| ToolError::invalid("datasets must have 1 to 8 entries"))?;
    let mut aliases = std::collections::HashSet::new();
    let mut cells = 100_000usize;
    let mut text = 8 * 1024 * 1024usize;
    for spec in specs {
        crate::edit::only_known(spec, &["source", "alias", "table", "columns", "where", "recover", "paths", "sample_lines"])?;
        let alias = dataset_alias(spec, &mut aliases)?;
        let path = paths::resolve(&service.allow_dirs, spec.str_arg("source")?, DATASET_EXTENSIONS, true)?;
        let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
        let kind = source_kind(&path);
        let limit = dataset_file_limit(&service.limits, kind);
        let full_schema_scan = kind != "json_lines"
            || spec["recover"] == true
            || spec.get("paths").is_some()
            || service.limits.max_text_dataset_file_size.is_some();
        let limit = if spec.get("sample_lines").is_none() && (!schema_only || !full_schema_scan) {
            limit.min(32 * 1024 * 1024)
        } else {
            limit
        };
        if !metadata.is_file() || metadata.len() > limit {
            return Err(ToolError::invalid("dataset must be a regular file within the input size limit"));
        }
        let table_name = spec.opt_str("table")?;
        if kind != "json_lines" && ["recover", "paths", "sample_lines"].iter().any(|key| spec.get(key).is_some()) {
            return Err(ToolError::invalid("recover, paths, and sample_lines are only used for JSON Lines datasets"));
        }
        let columns = dataset_columns(spec, kind)?;
        let filters = parquet_filters(spec, kind)?;
        if !matches!(kind, "sqlite" | "jet" | "ese" | "pst") && table_name.is_some() {
            return Err(ToolError::invalid("table is only used for SQLite, Access, ESE and Outlook datasets"));
        }
        let schema = |columns| QTable { columns, rows: Vec::new() };
        let table = if kind == "csv" {
            match read_csv_dataset(&path, cells, text, schema_only) {
                Err(error) if schema_only && csv_size_limit(&error.message) => {
                    QTable { columns: DiskDataset::Csv(path).columns().map_err(sqlite_error)?, rows: Vec::new() }
                }
                result => result?,
            }
        } else {
            match (kind, schema_only) {
                ("sqlite", _) => {
                    let name = table_name.ok_or_else(|| ToolError::invalid("SQLite datasets require a source table"))?;
                    if schema_only {
                        sqlite_dataset_columns(&path, name).map(schema)
                    } else {
                        read_sqlite_table_bounded(&path, name, cells, text)
                    }
                }
                ("jet", _) => {
                    let name = table_name.ok_or_else(|| ToolError::invalid("Access datasets require a source table"))?;
                    if schema_only {
                        jet_dataset_columns(&path, name, &columns).map(schema)
                    } else {
                        read_jet_table_bounded(&path, name, &columns, cells, text)
                    }
                }
                ("ese", _) => {
                    let name = table_name.ok_or_else(|| ToolError::invalid("ESE datasets require a source table"))?;
                    if schema_only {
                        ese_dataset_columns(&path, name, &columns).map(schema)
                    } else {
                        read_ese_table_bounded(&path, name, &columns, cells, text)
                    }
                }
                ("pst", _) => {
                    let name = table_name.unwrap_or("messages");
                    if schema_only {
                        pst_dataset_columns(&path, name, &columns).map(schema)
                    } else {
                        read_pst_table_bounded(&path, name, &columns, cells, text)
                    }
                }
                ("parquet", true) => parquet_dataset_columns(&path, &columns, &filters).map(schema),
                ("parquet", false) => read_parquet_filtered(&path, &columns, &filters, cells, text),
                ("arrow_ipc", true) => DiskDataset::ArrowIpc(path, columns).columns().map(schema),
                ("arrow_ipc", false) => read_arrow_ipc_dataset(&path, &columns, cells, text),
                ("log", _) => {
                    let source = DiskDataset::Log(path);
                    if schema_only { source.columns().map(schema) } else { source.collect_bounded(cells, text) }
                }
                ("json_lines" | "avro", _) => {
                    let source = if kind == "json_lines" {
                        json_lines_dataset(spec, path, columns)?
                    } else {
                        DiskDataset::Avro(path, columns)
                    };
                    if schema_only {
                        source.columns().map(schema)
                    } else {
                        source.collect_bounded(cells, text)
                    }
                }
                _ => return Err(ToolError::invalid("unsupported dataset format")),
            }.map_err(sqlite_error)?
        };
        if table.columns.is_empty() || table.columns.len() > 256 {
            return Err(ToolError::invalid("datasets require 1 to 256 columns"));
        }
        cells = cells.checked_sub(table.rows.len() * table.columns.len())
            .ok_or_else(|| ToolError::invalid("datasets exceed 100000 cells"))?;
        for value in table.rows.iter().flatten() {
            if let CellValue::Text(value) = value {
                text = text.checked_sub(value.len()).ok_or_else(|| ToolError::invalid("datasets exceed the text size limit"))?;
            }
        }
        visit(alias, kind, table_name, table)?;
    }
    Ok(())
}

pub(super) fn csv_size_limit(message: &str) -> bool {
    matches!(message, "CSV exceeds the import size limit" | "CSV exceeds the decoded size limit")
}

pub(super) fn read_csv_dataset(path: &Path, max_cells: usize, max_text: usize, schema_only: bool) -> Result<QTable, ToolError> {
    use ibis_doc_model::CellValue;
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(max_text as u64 + 1).read_to_end(&mut bytes))
        .map_err(sqlite_error)?;
    if bytes.len() > max_text {
        return Err(ToolError::invalid("CSV exceeds the import size limit"));
    }
    let decoded = ibis_formats::csv::decode(&bytes).map_err(sqlite_error)?;
    if decoded.len() > max_text {
        return Err(ToolError::invalid("CSV exceeds the decoded size limit"));
    }
    let mut records = ibis_formats::csv::CsvRecordIter::new(&decoded, ',');
    let headers = records
        .next()
        .ok_or_else(|| ToolError::invalid("CSV must have headers"))?;
    if headers.len() > 256 || headers.iter().any(|header| header.trim().is_empty()) {
        return Err(ToolError::invalid("CSV needs 1 to 256 nonblank headers"));
    }
    let columns: Vec<_> = headers
        .into_iter()
        .map(|name| QColumn {
            name,
            ty: QType::Text,
        })
        .collect();
    let mut rows = Vec::new();
    if !schema_only {
        let width = columns.len();
        for record in records {
            if record.len() != width {
                return Err(ToolError::invalid("CSV rows must match their header width"));
            }
            if (rows.len() + 1) * width > max_cells {
                return Err(ToolError::invalid(DATASET_MEMORY_LIMIT));
            }
            rows.push(record.into_iter().map(CellValue::Text).collect());
        }
    }
    Ok(QTable { columns, rows })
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

