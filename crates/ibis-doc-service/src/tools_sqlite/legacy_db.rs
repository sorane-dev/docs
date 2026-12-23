// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

pub(super) fn inspect_jet_schema(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "password"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, JET_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an Access database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Access database exceeds the file size limit",
        ));
    }
    let password = args.opt_str("password")?;
    let schema = jet_inspect_schema_with_password(&path, password.as_deref()).map_err(sqlite_error)?;
    if schema.to_string().len() > service.limits.page_bytes {
        return Err(ToolError::new(
            "result_too_large",
            "Access schema exceeds the response size limit",
        ));
    }
    Ok(schema)
}

pub(super) fn export_jet_sqlite(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "output", "tables", "overwrite", "password", "report_output"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, JET_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an Access database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Access database exceeds the file size limit",
        ));
    }
    let output = paths::resolve(&service.allow_dirs, args.str_arg("output")?, EXTENSIONS, false)?;
    let tables = match args.get("tables") {
        None => None,
        Some(value) => Some(
            dataset_names(value, 256)
                .ok_or_else(|| ToolError::invalid("tables must contain 1 to 256 non-empty table names"))?,
        ),
    };
    let overwrite = args.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
    let password = args.opt_str("password")?;
    let report = args.opt_str("report_output")?
        .map(|name| paths::resolve(&service.allow_dirs, name, &["json"], false))
        .transpose()?;
    let staged_report = report.as_ref().map(|destination| {
        match std::fs::symlink_metadata(destination) {
            Ok(_) => return Err(ToolError::invalid("report_output already exists")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(sqlite_error(error)),
        }
        tempfile::NamedTempFile::new_in(destination.parent().ok_or_else(|| ToolError::invalid("Invalid report path"))?)
            .map_err(sqlite_error)
    }).transpose()?;
    let mut extraction = jet_export_sqlite_with_password(&path, &output, tables.as_deref(), overwrite, password.as_deref())
        .map_err(sqlite_error)?;
    if let (Some(destination), Some(mut staged)) = (report, staged_report) {
        let verification = match jet_verify_sqlite_with_password(&path, &output, tables.as_deref(), password.as_deref()) {
            Ok(verification) if verification["source_sha256"] == extraction["source_sha256"] => verification,
            Ok(_) => json!({ "value_status": "unverified", "reason": "Source changed after extraction" }),
            Err(error) => json!({ "value_status": "unverified", "reason": error }),
        };
        let report = json!({ "version": 1, "extraction": &extraction, "verification": verification });
        let result = serde_json::to_writer_pretty(staged.as_file_mut(), &report)
            .map_err(|error| error.to_string())
            .and_then(|_| staged.persist_noclobber(&destination).map(|_| ()).map_err(|error| error.to_string()));
        match result {
            Ok(()) => extraction["report_output"] = json!(destination),
            Err(error) => extraction["report_error"] = json!(error),
        }
        extraction["value_status"] = report["verification"]["value_status"].clone();
    }
    Ok(extraction)
}

pub(super) fn inspect_ese_schema(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, ESE_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an ESE database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "ESE database exceeds the file size limit",
        ));
    }
    let schema = ese_inspect_schema(&path).map_err(sqlite_error)?;
    if schema.to_string().len() > service.limits.page_bytes {
        return Err(ToolError::new(
            "result_too_large",
            "ESE schema exceeds the response size limit",
        ));
    }
    Ok(schema)
}

pub(super) fn list_pst_folders(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, PST_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an Outlook .ost or .pst file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Outlook store exceeds the file size limit",
        ));
    }
    let folders = pst_list_folders(&path).map_err(sqlite_error)?;
    if folders.to_string().len() > service.limits.page_bytes {
        return Err(ToolError::new(
            "result_too_large",
            "Outlook folder list exceeds the response size limit",
        ));
    }
    Ok(folders)
}

pub(super) fn migration_markdown_jet(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, JET_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an Access database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Access database exceeds the file size limit",
        ));
    }
    let markdown = jet_migration_markdown(&path).map_err(sqlite_error)?;
    if markdown.len() > service.limits.page_bytes {
        return Err(ToolError::new(
            "result_too_large",
            "Migration specification exceeds the response size limit",
        ));
    }
    Ok(json!({ "markdown": markdown }))
}

pub(super) fn inspect_jet_vba(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "module"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, JET_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an Access database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Access database exceeds the file size limit",
        ));
    }
    let module = args.opt_str("module")?;
    let result = jet_inspect_vba(&path, module).map_err(sqlite_error)?;
    if result.to_string().len() > service.limits.page_bytes {
        return Err(ToolError::new(
            "result_too_large",
            "VBA module source exceeds the response size limit; pass a specific module name",
        ));
    }
    Ok(result)
}

pub(super) fn inspect_jet_form(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "form"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, JET_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an Access database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Access database exceeds the file size limit",
        ));
    }
    let form = args.str_arg("form")?;
    let result = jet_inspect_form(&path, form).map_err(sqlite_error)?;
    if result.to_string().len() > service.limits.page_bytes {
        return Err(ToolError::new(
            "result_too_large",
            "Form properties exceed the response size limit",
        ));
    }
    Ok(result)
}

pub(super) fn export_jet_bundle(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    const ALLOWED_SECTIONS: &[&str] = &[
        "database_properties",
        "tables",
        "linked_tables",
        "relationships",
        "queries",
        "forms",
        "macros",
        "vba_modules",
        "cross_references",
        "table_data",
    ];
    crate::edit::only_known(args, &[PATH, "mode", "max_rows_per_table", "sections", "password"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, JET_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an Access database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Access database exceeds the file size limit",
        ));
    }
    let mode = match args.opt_str("mode")? {
        Some(raw) => JetBundleMode::parse(&raw).map_err(ToolError::invalid)?,
        None => JetBundleMode::Code,
    };
    let sections: Option<Vec<String>> = match args.get("sections") {
        None => None,
        Some(Value::Array(items)) => {
            if items.is_empty() {
                return Err(ToolError::invalid("sections must not be empty"));
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let s = item
                    .as_str()
                    .ok_or_else(|| ToolError::invalid("sections entries must be strings"))?;
                if !ALLOWED_SECTIONS.contains(&s) {
                    return Err(ToolError::invalid(format!(
                        "Unknown bundle section '{s}'; expected one of: {}",
                        ALLOWED_SECTIONS.join(", ")
                    )));
                }
                if !out.iter().any(|x| x == s) {
                    out.push(s.to_owned());
                }
            }
            Some(out)
        }
        Some(_) => return Err(ToolError::invalid("sections must be an array of section names")),
    };
    let max_rows_per_table = args
        .get("max_rows_per_table")
        .and_then(Value::as_u64)
        .map(|v| (v as usize).clamp(1, 1_000))
        .unwrap_or(100);
    let password = args.opt_str("password")?;
    let mut result = jet_export_bundle_with_password(&path, mode, max_rows_per_table, password.as_deref()).map_err(sqlite_error)?;
    if let (Some(want), Some(obj)) = (sections.as_deref(), result.as_object_mut()) {
        obj.retain(|k, _| matches!(k.as_str(), "format" | "mode" | "summary") || want.iter().any(|w| w == k));
    }
    if result.to_string().len() > service.limits.page_bytes {
        return Err(ToolError::new(
            "result_too_large",
            "Access bundle exceeds the response size limit; try mode='metadata', pass 'sections', or lower max_rows_per_table",
        ));
    }
    Ok(result)
}

pub(super) fn verify_jet_sqlite(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "sqlite_path", "password"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, JET_EXTENSIONS, true)?;
    let sqlite_path = paths::resolve(&service.allow_dirs, args.str_arg("sqlite_path")?, EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an Access database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Access database exceeds the file size limit",
        ));
    }
    let sqlite_meta = std::fs::metadata(&sqlite_path).map_err(sqlite_error)?;
    if !sqlite_meta.is_file() {
        return Err(ToolError::invalid("select an exported SQLite database file"));
    }
    if sqlite_meta.len() > service.limits.max_file_size {
        return Err(ToolError::new("file_too_large", "SQLite database exceeds the file size limit"));
    }
    let password = args.opt_str("password")?;
    jet_verify_sqlite_with_password(&path, &sqlite_path, None, password.as_deref()).map_err(sqlite_error)
}

pub(super) fn export_jet_attachments(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "output_dir", "tables", "overwrite"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, JET_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an Access database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Access database exceeds the file size limit",
        ));
    }
    let output_dir = paths::resolve_output_dir(&service.allow_dirs, args.str_arg("output_dir")?)?;
    let tables = match args.get("tables") {
        None => None,
        Some(Value::Array(items)) => {
            if items.is_empty() || items.len() > 256 {
                return Err(ToolError::invalid("tables must have 1 to 256 entries"));
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(
                    item.as_str()
                        .ok_or_else(|| ToolError::invalid("tables entries must be strings"))?
                        .to_owned(),
                );
            }
            Some(out)
        }
        Some(_) => return Err(ToolError::invalid("tables must be an array of table names")),
    };
    let overwrite = args.opt_bool("overwrite")?.unwrap_or(false);
    jet_export_attachments(&path, &output_dir, tables.as_deref(), overwrite).map_err(sqlite_error)
}

pub(super) fn export_jet_html(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "output", "max_rows_per_table", "overwrite", "password"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, JET_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an Access database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Access database exceeds the file size limit",
        ));
    }
    let output = paths::resolve(&service.allow_dirs, args.str_arg("output")?, HTML_EXTENSIONS, false)?;
    let max_rows_per_table = args
        .get("max_rows_per_table")
        .and_then(Value::as_u64)
        .map(|v| (v as usize).clamp(1, 1_000))
        .unwrap_or(200);
    let overwrite = args.opt_bool("overwrite")?.unwrap_or(false);
    let password = args.opt_str("password")?;
    jet_export_html_with_password(&path, &output, max_rows_per_table, overwrite, password.as_deref()).map_err(sqlite_error)
}

pub(super) fn export_db_xlsx(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "output", "max_rows_per_table", "overwrite", "password"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, DB_WORKBOOK_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Database file exceeds the file size limit",
        ));
    }
    let output = paths::resolve(&service.allow_dirs, args.str_arg("output")?, XLSX_EXTENSIONS, false)?;
    let overwrite = args.opt_bool("overwrite")?.unwrap_or(false);
    if output.exists() && !overwrite {
        return Err(ToolError::invalid(format!(
            "Output file already exists: {} (pass overwrite=true to replace)",
            output.display()
        )));
    }
    let max_rows_per_table = args
        .get("max_rows_per_table")
        .and_then(Value::as_u64)
        .map(|v| (v as usize).clamp(1, 50_000))
        .unwrap_or(5_000);
    let password = args.opt_str("password")?;

    let is_mdbx = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(ibis_formats::mdbx::is_mdbx_extension);
    let (presentation, binding) = if is_mdbx {
        ibis_formats::mdbx::mdbx_to_workbook_from_path(&path, max_rows_per_table).map_err(sqlite_error)?
    } else {
        db_to_workbook_with_password(&path, max_rows_per_table, password.as_deref()).map_err(sqlite_error)?
    };
    let blank = ibis_formats::blank_file(ibis_formats::Kind::Workbook)
        .map_err(|e| ToolError::new("internal", e.to_string()))?;
    let opened = ibis_formats::open(blank)
        .map_err(|e| ToolError::new("internal", e.to_string()))?;
    let bytes = opened
        .source
        .save(&presentation, ibis_formats::SaveOptions::default())
        .map_err(|e| ToolError::new("internal", e.to_string()))?;
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(sqlite_error)?;
    }
    std::fs::write(&output, &bytes).map_err(sqlite_error)?;

    let sheets: Vec<Value> = binding
        .tables
        .iter()
        .map(|t| {
            json!({
                "sheet": t.sheet_name,
                "table": t.table_name,
                "columns": t.columns,
                "primary_keys": t.primary_keys,
                "uses_rowid": t.uses_rowid,
                "rows": t.row_count,
            })
        })
        .collect();
    Ok(json!({
        "output": output.display().to_string(),
        "backend": binding.backend.as_str(),
        "sheet_count": sheets.len() + 1,
        "sheets": sheets,
    }))
}

pub(super) fn sync_sqlite_from_xlsx(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "xlsx_path", "table", "delete_missing"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, EXTENSIONS, true)?;
    let xlsx_path = paths::resolve(&service.allow_dirs, args.str_arg("xlsx_path")?, XLSX_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&xlsx_path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an .xlsx workbook file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Workbook file exceeds the file size limit",
        ));
    }
    let bytes = std::fs::read(&xlsx_path).map_err(sqlite_error)?;
    let opened = ibis_formats::open(bytes).map_err(|e| ToolError::invalid(e.to_string()))?;
    let table = args.opt_str("table")?;
    let delete_missing = args.opt_bool("delete_missing")?.unwrap_or(false);
    sync_workbook_to_sqlite_with_deletions(&path, &opened.presentation, table.as_deref(), delete_missing)
        .map_err(sqlite_error)
}

pub(super) fn export_db_web_app(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "output", "max_rows_per_table", "overwrite", "password"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, DB_WORKBOOK_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Database file exceeds the file size limit",
        ));
    }
    let output = paths::resolve(&service.allow_dirs, args.str_arg("output")?, HTML_EXTENSIONS, false)?;
    let max_rows_per_table = args
        .get("max_rows_per_table")
        .and_then(Value::as_u64)
        .map(|v| (v as usize).clamp(1, 5_000))
        .unwrap_or(1_000);
    let overwrite = args.opt_bool("overwrite")?.unwrap_or(false);
    let password = args.opt_str("password")?;
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(ibis_formats::mdbx::is_mdbx_extension)
    {
        return ibis_formats::mdbx::export_mdbx_to_web_app(&path, &output, max_rows_per_table, overwrite)
            .map_err(sqlite_error);
    }
    db_export_web_app_with_password(&path, &output, max_rows_per_table, overwrite, password.as_deref()).map_err(sqlite_error)
}

pub(super) fn export_db_mdbx(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "output", "overwrite", "password"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, DB_WORKBOOK_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Database file exceeds the file size limit",
        ));
    }
    let output = paths::resolve(&service.allow_dirs, args.str_arg("output")?, MDBX_EXTENSIONS, false)?;
    let overwrite = args.opt_bool("overwrite")?.unwrap_or(false);
    let password = args.opt_str("password")?;
    ibis_formats::mdbx::export_to_mdbx(&path, &output, overwrite, password.as_deref())
        .map_err(sqlite_error)
}

pub(super) fn export_jet_reports_html(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "output", "report", "max_rows", "overwrite", "password"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, JET_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an Access database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Access database exceeds the file size limit",
        ));
    }
    let output = paths::resolve(&service.allow_dirs, args.str_arg("output")?, HTML_EXTENSIONS, false)?;
    let report = args.opt_str("report")?;
    let max_rows = args
        .get("max_rows")
        .and_then(Value::as_u64)
        .map(|v| (v as usize).clamp(1, 1_000))
        .unwrap_or(200);
    let overwrite = args.opt_bool("overwrite")?.unwrap_or(false);
    let password = args.opt_str("password")?;
    jet_export_reports_html(
        &path,
        &output,
        report.as_deref(),
        max_rows,
        overwrite,
        password.as_deref(),
    )
    .map_err(sqlite_error)
}

pub(super) fn transpile_jet_vba(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "module", "password"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, JET_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an Access database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Access database exceeds the file size limit",
        ));
    }
    let module = args.opt_str("module")?;
    let password = args.opt_str("password")?;
    jet_transpile_vba(&path, module.as_deref(), password.as_deref()).map_err(sqlite_error)
}

pub(super) fn inspect_dbf_schema(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, DBF_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a dBase (.dbf) file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "dBase file exceeds the file size limit",
        ));
    }
    dbf_inspect_schema(&path).map_err(sqlite_error)
}

pub(super) fn export_dbf_sqlite(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "output", "table", "overwrite"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, DBF_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a dBase (.dbf) file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "dBase file exceeds the file size limit",
        ));
    }
    let output = paths::resolve(&service.allow_dirs, args.str_arg("output")?, EXTENSIONS, false)?;
    let table = args.opt_str("table")?;
    let overwrite = args.opt_bool("overwrite")?.unwrap_or(false);
    dbf_export_sqlite(&path, &output, table.as_deref(), overwrite).map_err(sqlite_error)
}

pub(super) fn inspect_legacy_xml(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, LEGACY_XML_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a Lotus Notes DXL or FileMaker XML file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "XML export exceeds the file size limit",
        ));
    }
    let bytes = std::fs::read(&path).map_err(sqlite_error)?;
    let result = ibis_formats::legacy_db_xml::inspect_legacy_db_xml(&bytes)
        .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
    if result.to_string().len() > service.limits.page_bytes {
        return Err(ToolError::new(
            "result_too_large",
            "Legacy XML inspection result exceeds the response size limit",
        ));
    }
    Ok(result)
}

pub(super) fn parse_fixed_width_fields(args: &Value) -> Result<Vec<FixedWidthField>, ToolError> {
    let raw_fields = args
        .get("fields")
        .and_then(Value::as_array)
        .ok_or_else(|| ToolError::invalid("fields must be a non-empty array"))?;
    let mut fields = Vec::with_capacity(raw_fields.len());
    for item in raw_fields {
        crate::edit::only_known(item, &["name", "width", "type"])?;
        let name = item.str_arg("name")?.to_owned();
        let width = item
            .get("width")
            .and_then(Value::as_u64)
            .ok_or_else(|| ToolError::invalid("each field requires an integer width > 0"))?
            as usize;
        let ty = FixedWidthField::parse_type(item.opt_str("type")?)
            .map_err(ToolError::invalid)?;
        fields.push(FixedWidthField { name, width, ty });
    }
    Ok(fields)
}

pub(super) fn preview_fixed_width(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "fields", "encoding", "skip_header_lines", "limit"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, FIXED_WIDTH_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a fixed-width text/data file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Fixed-width file exceeds the file size limit",
        ));
    }
    let fields = parse_fixed_width_fields(args)?;
    let encoding = args.opt_str("encoding")?;
    let skip_header_lines = args
        .get("skip_header_lines")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(50);
    fixed_width_preview(&path, &fields, encoding.as_deref(), skip_header_lines, limit)
        .map_err(sqlite_error)
}

pub(super) fn export_fixed_width_sqlite(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(
        args,
        &[PATH, "output", "fields", "table", "encoding", "skip_header_lines", "overwrite"],
    )?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, FIXED_WIDTH_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a fixed-width text/data file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Fixed-width file exceeds the file size limit",
        ));
    }
    let output = paths::resolve(&service.allow_dirs, args.str_arg("output")?, EXTENSIONS, false)?;
    let fields = parse_fixed_width_fields(args)?;
    let table = args.opt_str("table")?;
    let encoding = args.opt_str("encoding")?;
    let skip_header_lines = args
        .get("skip_header_lines")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let overwrite = args.opt_bool("overwrite")?.unwrap_or(false);
    fixed_width_export_sqlite(
        &path,
        &output,
        table.as_deref(),
        &fields,
        encoding.as_deref(),
        skip_header_lines,
        overwrite,
    )
    .map_err(sqlite_error)
}

pub(super) fn execute_sqlite(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "sql", "params", "statements", "foreign_keys"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an existing SQLite database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "SQLite database exceeds the file size limit",
        ));
    }
    let foreign_keys = args.opt_bool("foreign_keys")?.unwrap_or(true);
    let mut owned_stmts: Vec<(String, Vec<Option<SqliteScalar<'_>>>)> = Vec::new();
    match (args.opt_str("sql")?, args.get("statements")) {
        (Some(sql), None) => {
            let params = sql_params(args)?;
            owned_stmts.push((sql.to_owned(), params));
        }
        (None, Some(Value::Array(items))) => {
            if args.get("params").is_some() {
                return Err(ToolError::invalid("pass params inside each statements entry"));
            }
            for item in items {
                crate::edit::only_known(item, &["sql", "params"])?;
                let sql = item.str_arg("sql")?.to_owned();
                let params = sql_params(item)?;
                owned_stmts.push((sql, params));
            }
        }
        (Some(_), Some(_)) => {
            return Err(ToolError::invalid("pass either sql or statements, not both"));
        }
        (None, _) => {
            return Err(ToolError::invalid("pass sql or a statements array"));
        }
    }
    let borrowed: Vec<(&str, &[Option<SqliteScalar<'_>>])> = owned_stmts
        .iter()
        .map(|(sql, params)| (sql.as_str(), params.as_slice()))
        .collect();
    sqlite_execute(&path, &borrowed, foreign_keys).map_err(sqlite_error)
}

pub(super) fn inspect_bson_schema(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, BSON_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a MongoDB BSON (.bson) file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "BSON file exceeds the file size limit",
        ));
    }
    bson_inspect_schema(&path).map_err(sqlite_error)
}

pub(super) fn export_bson_sqlite(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "output", "table", "overwrite"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, BSON_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a MongoDB BSON (.bson) file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "BSON file exceeds the file size limit",
        ));
    }
    let output = paths::resolve(&service.allow_dirs, args.str_arg("output")?, EXTENSIONS, false)?;
    let table = args.opt_str("table")?;
    let overwrite = args.opt_bool("overwrite")?.unwrap_or(false);
    bson_export_sqlite(&path, &output, table.as_deref(), overwrite).map_err(sqlite_error)
}

pub(super) fn inspect_tensor(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, TENSOR_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a .npy, .npz, or .safetensors file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Tensor file exceeds the file size limit",
        ));
    }
    let bytes = std::fs::read(&path).map_err(sqlite_error)?;
    let ext = path.extension().and_then(|e| e.to_str());
    let result = ibis_formats::tensor_inspect::inspect_tensor_file(ext, &bytes)
        .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
    if result.to_string().len() > service.limits.page_bytes {
        return Err(ToolError::new(
            "result_too_large",
            "Tensor metadata exceeds the response size limit",
        ));
    }
    Ok(result)
}

pub(super) fn export_ese_sqlite(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "output", "tables", "overwrite"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, ESE_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an ESE database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "ESE database exceeds the file size limit",
        ));
    }
    let output = paths::resolve(&service.allow_dirs, args.str_arg("output")?, EXTENSIONS, false)?;
    let tables = match args.get("tables") {
        None => None,
        Some(value) => Some(
            dataset_names(value, 256)
                .ok_or_else(|| ToolError::invalid("tables must contain 1 to 256 non-empty table names"))?,
        ),
    };
    let overwrite = args.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
    ese_export_sqlite(&path, &output, tables.as_deref(), overwrite).map_err(sqlite_error)
}

pub(super) fn export_pst_sqlite(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[PATH, "output", "tables", "overwrite"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, PST_EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select an Outlook .ost or .pst file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Outlook store exceeds the file size limit",
        ));
    }
    let output = paths::resolve(&service.allow_dirs, args.str_arg("output")?, EXTENSIONS, false)?;
    let tables = match args.get("tables") {
        None => None,
        Some(value) => Some(
            dataset_names(value, 2)
                .ok_or_else(|| ToolError::invalid("tables must contain 1 to 2 non-empty table names"))?,
        ),
    };
    let overwrite = args.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
    pst_export_sqlite(&path, &output, tables.as_deref(), overwrite).map_err(sqlite_error)
}

