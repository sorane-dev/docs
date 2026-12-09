// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;


pub(super) fn source_kind(path: &Path) -> &'static str {
    if is_sqlite(path) {
        "sqlite"
    } else if is_jet_extension(path) {
        "jet"
    } else if is_dbf_extension(path) {
        "dbf"
    } else if is_bson_extension(path) {
        "bson"
    } else if is_ese_extension(path) {
        "ese"
    } else if is_pst_extension(path) {
        "pst"
    } else if path.extension().is_some_and(|ext| {
        ["jsonl", "ndjson"].iter().any(|name| ext.eq_ignore_ascii_case(name))
    }) {
        "json_lines"
    } else if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("log") || ext.eq_ignore_ascii_case("syslog")) {
        "log"
    } else if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("avro")) {
        "avro"
    } else if path.extension().is_some_and(|ext| {
        ["arrow", "ipc", "feather"].iter().any(|name| ext.eq_ignore_ascii_case(name))
    }) {
        "arrow_ipc"
    } else if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("parquet"))
    {
        "parquet"
    } else if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
    {
        "csv"
    } else {
        ""
    }
}

pub(super) fn parameter_values_property() -> (&'static str, Value) {
    ("parameter_values", json!({"type":"object","maxProperties":12,
        "description":"Override typed control values by name for the selected reports.",
        "additionalProperties":{"type":["string","number"]}}))
}


pub(super) fn validate_parameter_values<'a>(
    args: &Value,
    definitions: impl IntoIterator<Item = &'a Value>,
) -> Result<(), ToolError> {
    let Some(values) = args.get("parameter_values") else { return Ok(()) };
    let values = values.as_object().filter(|v| v.len() <= 12)
        .ok_or_else(|| ToolError::invalid("Invalid report parameter values"))?;
    let mut known = std::collections::BTreeSet::new();
    for definition in definitions {
        for control in report_parameter_controls(definition)? {
            if let Some(value) = values.get(&control.name) {
                if !control.kind.accepts(value) {
                    return Err(ToolError::invalid(format!("Wrong type for report parameter {}", control.name)));
                }
                known.insert(control.name);
            }
        }
    }
    if let Some(name) = values.keys().find(|name| !known.contains(*name)) {
        return Err(ToolError::invalid(format!("Unknown report parameter {name}")));
    }
    Ok(())
}

pub(super) fn saved_definition(args: &Value) -> Result<Value, ToolError> {
    let source = |path: &str, spec: &Value| {
        let path = Path::new(path);
        let mut source = json!({
            "file": path.file_name().unwrap_or_default().to_string_lossy(),
            "kind": source_kind(path),
            "alias": spec["alias"], "table": spec["table"],
        });
        for key in ["columns", "where", "recover", "paths", "sample_lines"] {
            if let Some(value) = spec.get(key) {
                source[key] = value.clone();
            }
        }
        source
    };
    let sources = if let Some(specs) = args["datasets"].as_array() {
        specs
            .iter()
            .map(|spec| Ok(source(spec.str_arg("source")?, spec)))
            .collect::<Result<Vec<_>, ToolError>>()?
    } else {
        vec![source(args.str_arg(PATH)?, &Value::Null)]
    };
    let mut definition = json!({
        "sql":args["sql"], "params":args.get("params").cloned().unwrap_or_else(|| json!([])),
        "sources":sources,
    });
    if let Some(controls) = args.get("parameter_controls") {
        definition["parameter_controls"] = controls.clone();
        report_parameter_controls(&definition)?;
    }
    if definition.to_string().len() > REPORT_DEFINITION_BYTES {
        return Err(ToolError::invalid(
            "The saved report definition exceeds 32 KiB",
        ));
    }
    Ok(definition)
}


pub(super) fn bound_query(definition: &Value, args: &Value) -> Result<Value, ToolError> {
    let expected = definition["sources"]
        .as_array()
        .filter(|sources| (1..=8).contains(&sources.len()))
        .ok_or_else(|| ToolError::invalid("Invalid saved report sources"))?;
    let sources = args["sources"]
        .as_array()
        .filter(|sources| sources.len() == expected.len())
        .ok_or_else(|| {
            ToolError::invalid(format!(
                "Supply {} source files in saved order",
                expected.len()
            ))
        })?;
    let mut params = definition["params"].clone();
    for control in report_parameter_controls(definition)? {
        if let Some(value) = args["parameter_values"].get(&control.name) {
            params[control.slot - 1] = value.clone();
        }
    }
    let mut query = json!({"sql":definition["sql"],"params":params});
    let datasets = sources
        .iter()
        .zip(expected)
        .map(|(value, source)| {
            let path = value
                .as_str()
                .ok_or_else(|| ToolError::invalid("A source binding must be a file path"))?;
            if source_kind(Path::new(path)) != source.str_arg("kind")?
                || source_kind(Path::new(path)).is_empty()
            {
                return Err(ToolError::invalid("A source binding has the wrong format"));
            }
            let mut dataset =
                json!({"source":path,"alias":source["alias"],"table":source["table"]});
            for key in ["columns", "where", "recover", "paths", "sample_lines"] {
                if let Some(value) = source.get(key) {
                    dataset[key] = value.clone();
                }
            }
            Ok(dataset)
        })
        .collect::<Result<Vec<_>, ToolError>>()?;
    if expected.len() == 1 && expected[0]["alias"].is_null() && expected[0]["kind"] == "sqlite" {
        query[PATH] = sources[0].clone();
    } else {
        query["datasets"] = json!(datasets);
    }
    Ok(query)
}

pub(super) fn report_input_schema(session: &SqliteQuerySession) -> Result<Option<SqliteInputSchema>, ToolError> {
    session.input_schema(REPORT_DEFINITION_BYTES).map_err(sqlite_error)
}

pub(super) fn set_input_schema(definition: &mut Value, schema: &SqliteInputSchema) -> bool {
    let previous = definition["input_schema"].clone();
    definition["input_schema"] = json!(schema);
    if definition.to_string().len() <= REPORT_DEFINITION_BYTES {
        return true;
    }
    if previous.is_null() {
        definition.as_object_mut().unwrap().remove("input_schema");
    } else {
        definition["input_schema"] = previous;
    }
    false
}

pub(super) struct RefreshReview {
    checks: Vec<Value>,
    input_schema: Option<SqliteInputSchema>,
    changed_params: Option<Value>,
}

impl RefreshReview {
    fn summarize(
        &self,
        definition: &Value,
        summary: &mut Value,
        commands: &mut Vec<ibis_doc_model::Command>,
    ) {
        use ibis_doc_model::{Command, SheetCommand};

        if !self.checks.is_empty() {
            summary["checks"] = json!(self.checks);
        }
        let mut next = definition.clone();
        if let Some(params) = &self.changed_params {
            next["params"] = params.clone();
        }
        let previous = definition.get("input_schema")
            .and_then(|schema| serde_json::from_value::<SqliteInputSchema>(schema.clone()).ok());
        let current = self.input_schema.as_ref();
        let schema_changed = current.is_some() && previous.as_ref() != current;
        match current {
            Some(schema) if schema_changed => {
                if !set_input_schema(&mut next, schema) {
                    summary["input_schema_status"] = json!("unavailable");
                }
            }
            None => summary["input_schema_status"] = json!("unavailable"),
            _ => {}
        }
        if next != *definition {
            commands.push(Command::Sheet(SheetCommand::SetQueryReport {
                table: summary["table"].as_str().expect("refresh summary has a table name").to_owned(),
                definition: next,
            }));
        }
        let Some(current) = current.filter(|_| schema_changed) else { return };
        if let Some(previous) = previous {
            let mut changes = Vec::new();
            let mut count = 0;
            let mut record = |source: &str, column: &str, from: Option<&str>, to: Option<&str>| {
                count += 1;
                if changes.len() < 20 {
                    changes.push(json!({"source":source,"column":column,"previous":from,"current":to}));
                }
            };
            for (source, columns) in &previous {
                for (column, from) in columns {
                    let to = current.get(source).and_then(|columns| columns.get(column));
                    if to != Some(from) {
                        record(source, column, Some(from), to.map(String::as_str));
                    }
                }
            }
            for (source, columns) in current {
                for (column, to) in columns {
                    if !previous.get(source).is_some_and(|columns| columns.contains_key(column)) {
                        record(source, column, None, Some(to));
                    }
                }
            }
            if count != 0 {
                summary["schema_changes"] = json!(changes);
                summary["schema_change_count"] = json!(count);
            }
        }
    }
}

pub(super) fn refresh_query_table(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let open = crate::tools_xlsx::workbook_document(service, args.str_arg("document_id")?)?;
    let definition = query_report_definition(open.document.presentation(), args)?;
    validate_parameter_values(args, [&definition])?;
    let query = bound_query(&definition, args)?;
    let (rows, review) = refresh_query_result(service, &query, &definition)?;
    apply_single_refresh(service, args, rows, &definition, &review)
}

pub(super) fn apply_single_refresh(
    service: &mut Service,
    args: &Value,
    rows: SqliteRows,
    definition: &Value,
    review: &RefreshReview,
) -> Result<Value, ToolError> {
    enforce_checks(&review.checks)?;
    let id = args.str_arg("document_id")?;
    let open = crate::tools_xlsx::workbook_document(service, id)?;
    let (mut summary, mut commands) = crate::tools_pivot::plan_query_table_refresh(
        open.document.presentation(),
        args,
        rows,
        definition,
        &[],
    )?;
    review.summarize(definition, &mut summary, &mut commands);
    crate::edit::execute(open, commands)?;
    Ok(crate::edit::edited(id, open, summary, Vec::new()))
}

pub fn prepare_selected_query_refresh(
    paths: &[PathBuf],
    mut args: Value,
    definition: Value,
) -> Result<SqliteTableExport, ToolError> {
    let bindings = args["sources"]
        .as_array_mut()
        .ok_or_else(|| ToolError::invalid("sources must be a list of selected file numbers"))?;
    for entry in bindings {
        *entry = json!(selected_file(paths, entry)?);
    }
    let service = selected_file_service(paths);
    validate_parameter_values(&args, [&definition])?;
    let (rows, review) =
        refresh_query_result(&service, &bound_query(&definition, &args)?, &definition)?;
    Ok(SqliteTableExport {
        arguments: args,
        rows,
        definition,
        refresh: Some(review),
    })
}


pub(super) struct QueryReportResult {
    name: String,
    definition: Value,
    rows: SqliteRows,
    review: RefreshReview,
}

pub(super) fn batch_bindings(args: &Value) -> Result<&serde_json::Map<String, Value>, ToolError> {
    args["bindings"]
        .as_object()
        .filter(|values| (1..=96).contains(&values.len()))
        .ok_or_else(|| {
            ToolError::invalid("Provide 1 to 96 source bindings keyed by saved file name")
        })
}

pub(super) fn report_error(name: &str, error: ToolError) -> ToolError {
    ToolError::new(error.code, format!("{name}: {}", error.message))
}

pub(super) fn is_text_dataset(kind: &str) -> bool {
    matches!(kind, "csv" | "json_lines" | "log")
}

pub(super) fn dataset_file_limit(limits: &Limits, kind: &str) -> u64 {
    if is_text_dataset(kind) {
        limits.max_text_dataset_file_size.unwrap_or(limits.max_file_size)
    } else {
        limits.max_file_size
    }
}

pub(super) fn streamable_kind(kind: &str) -> bool {
    matches!(kind, "arrow_ipc" | "json_lines" | "avro" | "parquet" | "sqlite" | "jet" | "dbf" | "bson" | "ese" | "pst" | "csv" | "log")
}

pub(super) fn disk_dataset_session(service: &Service, specs: &[Value], arrow_only: bool) -> Result<SqliteQuerySession, ToolError> {
    if !(1..=8).contains(&specs.len()) {
        return Err(ToolError::invalid("datasets must have 1 to 8 entries"));
    }
    let mut aliases = std::collections::HashSet::new();
    let mut sources = Vec::new();
    let mut estimated_bytes = 0u64;
    let mut bounded = Vec::new();
    for spec in specs {
        crate::edit::only_known(spec, &["source", "alias", "table", "columns", "where", "recover", "paths", "sample_lines"])?;
        let alias = dataset_alias(spec, &mut aliases)?.to_owned();
        let path = paths::resolve(&service.allow_dirs, spec.str_arg("source")?, DATASET_EXTENSIONS, true)?;
        let kind = source_kind(&path);
        if arrow_only && kind != "arrow_ipc" {
            return Err(ToolError::invalid("Explicit Arrow disk staging requires Arrow IPC sources"));
        }
        if !streamable_kind(kind) {
            bounded.push(spec.clone());
            continue;
        }
        let filters = parquet_filters(spec, kind)?;
        if !matches!(kind, "sqlite" | "jet" | "ese" | "pst") && !spec["table"].is_null() {
            return Err(ToolError::invalid("table is only used for SQLite, Access, ESE and Outlook datasets"));
        }
        let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
        let limit = dataset_file_limit(&service.limits, kind);
        if !metadata.is_file() || metadata.len() > limit {
            return Err(ToolError::invalid(format!(
                "Dataset must be a regular file within the {} MiB input limit", limit / (1024 * 1024),
            )));
        }
        if kind != "json_lines" && ["recover", "paths", "sample_lines"].iter().any(|key| spec.get(key).is_some()) {
            return Err(ToolError::invalid("recover, paths, and sample_lines are only used for JSON Lines datasets"));
        }
        let estimated = metadata.len().saturating_mul(if is_text_dataset(kind) { 3 } else { 1 });
        estimated_bytes = estimated_bytes.saturating_add(estimated);
        let columns = dataset_columns(spec, kind)?;
        let source = match kind {
            "arrow_ipc" => DiskDataset::ArrowIpc(path, columns),
            "json_lines" => json_lines_dataset(spec, path, columns)?,
            "parquet" => DiskDataset::Parquet(path, columns, filters.into_iter().map(|(name, value)| (name.to_owned(), value)).collect()),
            "sqlite" => DiskDataset::Sqlite(path, spec.opt_str("table")?
                .ok_or_else(|| ToolError::invalid("SQLite datasets require a source table"))?.to_owned()),
            "jet" => DiskDataset::Jet(path, spec.opt_str("table")?
                .ok_or_else(|| ToolError::invalid("Access datasets require a source table"))?.to_owned(), columns),
            "dbf" => DiskDataset::Dbf(path, columns),
            "bson" => DiskDataset::Bson(path, columns),
            "ese" => DiskDataset::Ese(path, spec.opt_str("table")?
                .ok_or_else(|| ToolError::invalid("ESE datasets require a source table"))?.to_owned(), columns),
            "pst" => DiskDataset::Pst(path, spec.opt_str("table")?.unwrap_or("messages").to_owned(), columns),
            "csv" => DiskDataset::Csv(path),
            "log" => DiskDataset::Log(path),
            _ => DiskDataset::Avro(path, columns),
        };
        sources.push((alias, source));
    }
    if !bounded.is_empty() {
        sources.extend(load_datasets(service, &json!(bounded))?.into_iter().map(|(alias, table)| {
            (alias, DiskDataset::Table(table))
        }));
    }
    SqliteQuerySession::from_disk_datasets_with_disk_estimate(&sources, estimated_bytes).map_err(sqlite_error)
}

pub(super) fn batch_session(service: &Service, query: &Value, arrow_disk: bool) -> Result<SqliteQuerySession, ToolError> {
    #[cfg(test)]
    boundary_tests::SESSION_PREPARATIONS.with(|opens| opens.set(opens.get() + 1));
    const MEMORY_FILE_BYTES: u64 = 8 * 1024 * 1024;
    let Some(specs) = query["datasets"].as_array() else {
        if arrow_disk {
            return Err(ToolError::invalid("Explicit Arrow disk staging requires saved Arrow IPC datasets"));
        }
        return memory_query_session(service, query);
    };
    if !(1..=8).contains(&specs.len()) {
        return Err(ToolError::invalid("datasets must have 1 to 8 entries"));
    }
    if arrow_disk {
        return disk_dataset_session(service, specs, true);
    }
    let streaming = specs.iter().filter(|spec| spec["source"].as_str()
        .is_some_and(|path| streamable_kind(source_kind(Path::new(path)))));
    let mut bytes = 0u64;
    let mut has_streaming = false;
    for spec in streaming {
        has_streaming = true;
        let path = paths::resolve(&service.allow_dirs, spec.str_arg("source")?, DATASET_EXTENSIONS, true)?;
        if spec.get("sample_lines").is_none() {
            bytes = bytes.saturating_add(std::fs::metadata(path).map_err(sqlite_error)?.len());
        }
    }
    if bytes > MEMORY_FILE_BYTES || specs.iter().any(|spec| {
        (spec["recover"] == true && spec.get("sample_lines").is_none()) || spec.get("paths").is_some()
    }) {
        return disk_dataset_session(service, specs, false);
    }
    match memory_query_session(service, query) {
        Err(error) if has_streaming && (csv_size_limit(&error.message) || [
            DATASET_MEMORY_LIMIT,
            "SQLite table exceeds the query editor's table size limit",
            "SQLite text exceeds the import limit",
            "Parquet source exceeds the query editor's size limit",
            "Parquet text exceeds the import limit",
            "Arrow IPC source exceeds the query editor's table size limit",
            "Arrow IPC decoded buffers exceed the 128 MiB limit",
            "Arrow IPC text exceeds the 128 MiB limit",
            "Arrow IPC list exceeds the text budget",
        ].iter().any(|limit| error.message.ends_with(limit))) => disk_dataset_session(service, specs, false),
        result => result,
    }
}

pub(super) fn batch_query_results(
    service: &Service,
    args: &Value,
    reports: Vec<(String, Value)>,
) -> Result<Vec<QueryReportResult>, ToolError> {
    let bindings = batch_bindings(args)?;
    validate_parameter_values(args, reports.iter().map(|(_, definition)| definition))?;
    let preview = args.opt_bool("preview")?.unwrap_or(false);
    let arrow_disk = args.opt_bool("arrow_disk")?.unwrap_or(false);
    let mut groups: Vec<(Value, Vec<_>)> = Vec::new();
    for (index, (name, definition)) in reports.into_iter().enumerate() {
        let query = (|| {
            let sources = definition["sources"].as_array()
                .filter(|sources| (1..=8).contains(&sources.len()))
                .ok_or_else(|| ToolError::invalid("Invalid saved report sources"))?;
            let sources = sources.iter().map(|source| {
                let file = source.str_arg("file")?;
                bindings.get(file).filter(|path| path.is_string())
                    .ok_or_else(|| ToolError::invalid(format!("Missing file binding for {file}")))
            }).collect::<Result<Vec<_>, _>>()?;
            {
                let mut supplied = json!({"sources":sources});
                if let Some(values) = args.get("parameter_values") {
                    supplied["parameter_values"] = values.clone();
                }
                bound_query(&definition, &supplied)
            }
        })().map_err(|error| report_error(&name, error))?;
        let bounded = !arrow_disk && definition.get("checks").is_none() && json_lines_range(&query).is_some();
        let key = json!({"datasets":query["datasets"],"path":query["path"],
            "range_params": bounded.then(|| &query["params"]) });
        let entry = (index, name, definition, query);
        if let Some((_, reports)) = groups.iter_mut().find(|(existing, _)| *existing == key) {
            reports.push(entry);
        } else if arrow_disk && !groups.is_empty() {
            return Err(report_error(&entry.1, ToolError::invalid(
                "Explicit disk staging requires identical Arrow IPC dataset bindings for all reports",
            )));
        } else {
            groups.push((key, vec![entry]));
        }
    }
    let mut results = Vec::new();
    // Finish each source group and drop its session before loading the next.
    for (key, reports) in groups {
        let (_, name, _, query) = &reports[0];
        let session = {
            #[cfg(feature = "report-profiling")]
            let _timer = ibis_doc_model::query::report_profile::Timer::start(
                ibis_doc_model::query::report_profile::Phase::Stage,
            );
            if key["range_params"].is_null() {
                batch_session(service, query, arrow_disk)
            } else {
                report_session(service, query, true)
            }.map_err(|error| report_error(name, error))?
        };
        let input = report_input_schema(&session).map_err(|error| report_error(name, error))?;
        for (index, name, definition, query) in reports {
            let (rows, checks) = refresh_query_in_session(&session, &query, &definition, preview)
                .map_err(|error| report_error(&name, error))?;
            let changed_params = changed_report_params(&definition, &query)?;
            let review = RefreshReview { checks, input_schema: input.clone(), changed_params };
            results.push((index, QueryReportResult { name, definition, rows, review }));
        }
    }
    results.sort_unstable_by_key(|(index, _)| *index);
    Ok(results.into_iter().map(|(_, result)| result).collect())
}

pub(super) fn batch_metrics<'a>(
    args: &'a Value,
    results: &[QueryReportResult],
) -> Result<std::collections::HashMap<String, Vec<&'a str>>, ToolError> {
    let mut columns = std::collections::HashMap::<String, Vec<&str>>::new();
    let Some(metrics) = args.get("metrics") else {
        return Ok(columns);
    };
    let metrics = metrics
        .as_array()
        .filter(|metrics| metrics.len() <= 48)
        .ok_or_else(|| ToolError::invalid("metrics must be an array of up to 48 entries"))?;
    for metric in metrics {
        crate::edit::only_known(metric, &["table", "column"])?;
        let table = metric.str_arg("table")?;
        let column = metric.str_arg("column")?;
        let result = results
            .iter()
            .find(|report| report.name.eq_ignore_ascii_case(table))
            .ok_or_else(|| {
                ToolError::invalid(format!(
                    "Metric table {table} is outside this refresh batch"
                ))
            })?;
        let selected = columns.entry(result.name.clone()).or_default();
        if selected.contains(&column) {
            return Err(ToolError::invalid(format!(
                "Duplicate metric {table}.{column}"
            )));
        }
        selected.push(column);
    }
    Ok(columns)
}

pub(super) fn apply_batch_refresh(
    service: &mut Service,
    args: &Value,
    results: Vec<QueryReportResult>,
) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let preview = args.opt_bool("preview")?.unwrap_or(false);
    let open = crate::tools_xlsx::workbook_document(service, id)?;
    let (summary, commands, _) =
        plan_batch_refresh(open.document.presentation(), args, results, preview)?;
    if !preview {
        crate::edit::execute(open, commands)?;
    }
    Ok(crate::edit::edited(id, open, summary, Vec::new()))
}

pub(super) fn plan_batch_refresh(
    workbook: &ibis_doc_model::Presentation,
    args: &Value,
    results: Vec<QueryReportResult>,
    preview: bool,
) -> Result<(Value, Vec<ibis_doc_model::Command>, ibis_doc_model::Document), ToolError> {
    let metrics = batch_metrics(args, &results)?;
    let mut scratch = ibis_doc_model::Document::new(workbook.clone());
    let mut reports = Vec::with_capacity(results.len());
    let mut commands = Vec::new();
    let mut blocked = false;
    for result in results {
        let check_result = enforce_checks(&result.review.checks);
        blocked |= check_result.is_err();
        if !preview {
            check_result.map_err(|error| report_error(&result.name, error))?;
        }
        let (mut summary, mut update) = crate::tools_pivot::plan_query_table_refresh(
            scratch.presentation(),
            &json!({"table":result.name}),
            result.rows,
            &result.definition,
            metrics.get(&result.name).map_or(&[], Vec::as_slice),
        )
        .map_err(|error| report_error(&result.name, error))?;
        result.review.summarize(&result.definition, &mut summary, &mut update);
        scratch.execute(update.clone()).map_err(|error| {
            ToolError::new("edit_rejected", format!("{}: {error:?}", result.name))
        })?;
        reports.push(summary);
        commands.extend(update);
    }
    let charts: Vec<_> = if preview && !blocked {
        workbook.slides.iter().flat_map(|slide| {
            let updated = scratch.presentation().slide(slide.id);
            slide.shapes.iter().filter_map(move |shape| {
                let ibis_doc_model::ShapeKind::Chart(before) = &shape.kind else { return None };
                let ibis_doc_model::ShapeKind::Chart(after) = &updated?.shape(shape.id)?.kind else { return None };
                Some(json!({"sheet":slide.name,"shape_id":shape.id.0,
                    "title":before.title.as_ref().map(|title| &title.text),
                    "changed":before != after}))
            })
        }).collect()
    } else {
        Vec::new()
    };
    Ok((
        json!({"preview":preview,"blocked":blocked,"reports":reports,"charts":charts}),
        commands,
        scratch,
    ))
}

pub(crate) struct ReviewedReportRefresh {
    pub(crate) document_id: String,
    snapshot_id: String,
    base: ibis_doc_model::Presentation,
    summary: Value,
    commands: Vec<ibis_doc_model::Command>,
}

pub(super) fn refresh_query_reports(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    if let Some(snapshot_id) = args.opt_str("snapshot_id")? {
        crate::edit::only_known(args, &["document_id", "snapshot_id"])?;
        if !service.report_refresh.as_ref().is_some_and(|review| review.document_id == id && review.snapshot_id == snapshot_id) {
            return Err(ToolError::invalid("Unknown or expired report preview. Preview the refresh again."));
        }
        let review = service.report_refresh.take().unwrap();
        let open = crate::tools_xlsx::workbook_document(service, id)?;
        if open.document.presentation() != &review.base {
            return Err(ToolError::invalid("Workbook changed since preview. Preview the refresh again."));
        }
        crate::edit::execute(open, review.commands)?;
        let mut summary = review.summary;
        summary["preview"] = json!(false);
        return Ok(crate::edit::edited(id, open, summary, Vec::new()));
    }
    service.report_refresh = None;
    let open = crate::tools_xlsx::workbook_document(service, id)?;
    let reports = batch_query_report_definitions(open.document.presentation(), args)?;
    let results = batch_query_results(service, args, reports)?;
    if !args.opt_bool("preview")?.unwrap_or(false) {
        return apply_batch_refresh(service, args, results);
    }
    let snapshot_id = service.new_document_id();
    let open = crate::tools_xlsx::workbook_document(service, id)?;
    let base = open.document.presentation();
    let (mut summary, commands, _) = plan_batch_refresh(base, args, results, true)?;
    let reviewed = if summary["blocked"] != true {
        let reviewed = ReviewedReportRefresh {
            document_id: id.to_owned(), snapshot_id: snapshot_id.clone(),
            base: base.clone(), summary: summary.clone(), commands,
        };
        summary["snapshot_id"] = json!(snapshot_id);
        Some(reviewed)
    } else {
        None
    };
    let result = crate::edit::edited(id, open, summary, Vec::new());
    service.report_refresh = reviewed;
    Ok(result)
}

pub struct SqliteReportBatch {
    arguments: Value,
    results: Vec<QueryReportResult>,
}

impl SqliteReportBatch {
    /// Review the exact prepared changes. A blocked review never returns commands.
    pub fn review(
        self,
        workbook: &ibis_doc_model::Presentation,
    ) -> Result<(Value, Vec<ibis_doc_model::Command>), ToolError> {
        self.review_with_candidate(workbook).map(|(summary, commands, _)| (summary, commands))
    }

    /// Retain the workbook produced by the exact commands used for review.
    pub fn review_with_candidate(
        self,
        workbook: &ibis_doc_model::Presentation,
    ) -> Result<(Value, Vec<ibis_doc_model::Command>, Option<ibis_doc_model::Presentation>), ToolError> {
        let (summary, commands, candidate) =
            plan_batch_refresh(workbook, &self.arguments, self.results, true)?;
        if summary["blocked"] == true {
            return Ok((summary, Vec::new(), None));
        }
        Ok((summary, commands, Some(candidate.presentation().clone())))
    }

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
            |service, args| apply_batch_refresh(service, args, self.results),
        )
    }
}

pub(super) fn selected_file<'a>(paths: &'a [PathBuf], entry: &Value) -> Result<&'a str, ToolError> {
    entry
        .as_str()
        .and_then(|value| value.parse::<usize>().ok())
        .and_then(|number| number.checked_sub(1))
        .and_then(|index| paths.get(index))
        .and_then(|path| path.to_str())
        .ok_or_else(|| ToolError::invalid("Use only file numbers selected in the assistant panel"))
}

pub fn prepare_selected_report_batch(
    paths: &[PathBuf],
    mut args: Value,
    reports: Vec<(String, Value)>,
) -> Result<SqliteReportBatch, ToolError> {
    batch_bindings(&args)?;
    for binding in args["bindings"].as_object_mut().unwrap().values_mut() {
        *binding = json!(selected_file(paths, binding)?);
    }
    let service = selected_file_service(paths);
    let results = batch_query_results(&service, &args, reports)?;
    Ok(SqliteReportBatch {
        arguments: args,
        results,
    })
}


pub(super) fn changed_report_params(definition: &Value, query: &Value) -> Result<Option<Value>, ToolError> {
    if definition["params"] == query["params"] {
        return Ok(None);
    }
    let mut next = definition.clone();
    next["params"] = query["params"].clone();
    if next.to_string().len() > REPORT_DEFINITION_BYTES {
        return Err(ToolError::invalid("The updated report definition exceeds 32 KiB"));
    }
    Ok(Some(query["params"].clone()))
}

pub(super) fn refresh_query_result(
    service: &Service,
    args: &Value,
    definition: &Value,
) -> Result<(SqliteRows, RefreshReview), ToolError> {
    let session = report_session(service, args, definition.get("checks").is_none())?;
    let (rows, checks) = refresh_query_in_session(&session, args, definition, false)?;
    let input_schema = report_input_schema(&session)?;
    let changed_params = changed_report_params(definition, args)?;
    Ok((rows, RefreshReview { checks, input_schema, changed_params }))
}

pub(super) fn refresh_query_in_session(
    session: &SqliteQuerySession,
    args: &Value,
    definition: &Value,
    preview: bool,
) -> Result<(SqliteRows, Vec<Value>), ToolError> {
    let checks = evaluate_report_checks(session, definition, preview)?;
    let rows = require_complete(run_session_query(session, args, 10_000, 4 * 1024 * 1024)?)?;
    Ok((rows, checks))
}

/// Evaluate only the draft report's checks using the supplied files in saved source order.
pub fn trial_selected_report_checks(
    paths: &[PathBuf],
    definition: &Value,
) -> Result<Vec<Value>, ToolError> {
    let sources = paths.iter().map(|path| path.to_str()
        .ok_or_else(|| ToolError::invalid("path is not valid UTF-8")))
        .collect::<Result<Vec<_>, _>>()?;
    let query = bound_query(definition, &json!({"sources":sources}))?;
    let service = selected_file_service(paths);
    let session = query_session(&service, &query)?;
    evaluate_report_checks(&session, definition, true)
}

pub(super) fn evaluate_report_checks(
    session: &SqliteQuerySession,
    definition: &Value,
    preview: bool,
) -> Result<Vec<Value>, ToolError> {
    let checks = definition
        .get("checks")
        .map(validate_report_checks)
        .transpose()?
        .unwrap_or_default();
    checks
        .iter()
        .map(|check| {
            let name = check.str_arg("name")?;
            let result = run_session_query(session, check, 1, 1024)
                .map_err(|error| report_error(name, error))?;
            let count = match result.rows.as_slice() {
                [row] if !result.truncated && row.len() == 1 => {
                    row[0].as_i64().filter(|&count| count >= 0)
                }
                _ => None,
            }
            .ok_or_else(|| {
                ToolError::invalid(format!("{name}: check must return one nonnegative integer"))
            })?;
            let max = check["max"].as_i64();
            let passed = max.map(|max| count <= max);
            let mut summary = json!({"name":name,"count":count,"max":max,"passed":passed});
            if preview && count > 0 && passed != Some(true)
                && let Some(diagnostic) = check.get("diagnostic")
            {
                summary["diagnostic"] = match run_session_query(session, diagnostic, 20, 2 * 1024) {
                    Ok(result) => json!({
                        "columns":result.columns, "rows":result.rows, "truncated":result.truncated,
                    }),
                    Err(error) => {
                        let message: String = error.message.chars().take(256).collect();
                        json!({"error":{"code":error.code,"message":message}})
                    }
                };
            }
            Ok(summary)
        })
        .collect()
}

pub(super) fn enforce_checks(checks: &[Value]) -> Result<(), ToolError> {
    if let Some(check) = checks.iter().find(|check| check["passed"] == false) {
        return Err(ToolError::new(
            "query_check_failed",
            format!(
                "Check {} returned {}, exceeding its maximum {}",
                check["name"], check["count"], check["max"],
            ),
        ));
    }
    Ok(())
}

