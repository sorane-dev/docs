// SPDX-License-Identifier: AGPL-3.0-only
use super::{QColumn, QTable, QType};
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use super::{db_workbook, sqlite_source};
use crate::CellValue;
use jetdb::{
    BlobValue, ColumnType, ComplexColumn, ComplexValues, MacroDef, MacroStatement, PageReader,
    PropertyMap, TableRows, Value, calculated_column_types_in, column_flags, control_type_name,
    find_table, list_forms, list_macros, query_to_sql, read_catalog, read_complex_column,
    read_embedded_macros_of_type, read_form_properties, read_form_properties_of_type, read_macro,
    read_object_properties, read_queries, read_relationships, read_table_def, read_vba_project,
    table_names,
};
use serde_json::json;
use std::io::Cursor;
use std::path::Path;

const MAX_TABLES: usize = 1_024;
const MAX_COLUMNS: usize = 256;
const MAX_ROWS: usize = 1_048_575;
const MAX_CELLS: usize = 5_000_000;
const MAX_TEXT_BYTES: usize = 128 * 1024 * 1024;

fn dataset_sql_type(ty: QType) -> &'static str {
    match ty {
        QType::Any => "DYNAMIC",
        QType::Text => "TEXT",
        QType::Whole | QType::Int32 | QType::Logical => "INTEGER",
        _ => "REAL",
    }
}

fn charge_dataset_text(row: &[CellValue], budget: &mut usize) -> Result<(), String> {
    for value in row {
        if let CellValue::Text(text) = value {
            *budget = budget
                .checked_sub(text.len())
                .ok_or("Access table exceeds the in-memory text limit")?;
        }
    }
    Ok(())
}

pub fn is_jet_extension(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["mdb", "accdb", "mde", "accde"]
            .iter()
            .any(|name| ext.eq_ignore_ascii_case(name))
    })
}

fn map_jet_open_error(error: jetdb::FileError) -> String {
    match error {
        jetdb::FileError::PasswordRequired => {
            "Access database is password-protected (password_required)".into()
        }
        jetdb::FileError::InvalidPassword => {
            "Access database password is invalid (invalid_password)".into()
        }
        jetdb::FileError::UnsupportedEncryption { reason } => {
            format!("Access database uses unsupported encryption: {reason}")
        }
        other => format!("Failed to open Access database: {other}"),
    }
}

fn open_jet(path: &Path) -> Result<PageReader, String> {
    open_jet_with_password(path, None)
}

fn open_jet_with_password(path: &Path, password: Option<&str>) -> Result<PageReader, String> {
    if !path.is_file() {
        return Err("Select a local Microsoft Access (.mdb/.accdb) database file".into());
    }
    PageReader::open_with_password(path, password).map_err(map_jet_open_error)
}

fn open_jet_bytes_with_password(
    bytes: Vec<u8>,
    password: Option<&str>,
) -> Result<PageReader, String> {
    PageReader::open_reader_with_password(Cursor::new(bytes), password).map_err(map_jet_open_error)
}

pub(crate) fn jet_type_to_qtype(col_type: ColumnType) -> QType {
    match col_type {
        ColumnType::Boolean => QType::Logical,
        ColumnType::Byte | ColumnType::Int => QType::Int32,
        ColumnType::Long | ColumnType::BigInt => QType::Whole,
        ColumnType::Float | ColumnType::Double => QType::Decimal,
        ColumnType::Timestamp => QType::DateTime,
        ColumnType::Money
        | ColumnType::Numeric
        | ColumnType::Text
        | ColumnType::Memo
        | ColumnType::Guid
        | ColumnType::DateTimeExtended
        | ColumnType::Binary
        | ColumnType::Ole
        | ColumnType::ComplexType
        | ColumnType::Unknown(_) => QType::Text,
        _ => QType::Text,
    }
}

pub(crate) fn jet_value_to_cell(value: Value) -> CellValue {
    match value {
        Value::Null => CellValue::Empty,
        Value::Bool(b) => CellValue::Bool(b),
        Value::Byte(b) => CellValue::Number(f64::from(b)),
        Value::Int(i) => CellValue::Number(f64::from(i)),
        Value::Long(l) => CellValue::Number(f64::from(l)),
        Value::BigInt(n) => {
            if n.unsigned_abs() < (1u64 << 53) {
                CellValue::Number(n as f64)
            } else {
                CellValue::Text(n.to_string())
            }
        }
        Value::Float(f) => {
            let v = f64::from(f);
            if v.is_finite() {
                CellValue::Number(v)
            } else {
                CellValue::Empty
            }
        }
        Value::Double(d) | Value::Timestamp(d) => {
            if d.is_finite() {
                CellValue::Number(d)
            } else {
                CellValue::Empty
            }
        }
        Value::Text(s)
        | Value::Money(s)
        | Value::Numeric(s)
        | Value::Guid(s)
        | Value::DateTimeExtended(s) => CellValue::Text(s),
        Value::Binary(bytes) => CellValue::Text(format!("[{} bytes]", bytes.len())),
        _ => CellValue::Empty,
    }
}

fn resolve_projection(
    table_def: &jetdb::TableDef,
    selected: &[String],
) -> Result<(Vec<QColumn>, Vec<usize>), String> {
    if table_def.columns.is_empty() {
        return Err(format!("Access table has no columns: {}", table_def.name));
    }
    if selected.is_empty() {
        if table_def.columns.len() > MAX_COLUMNS {
            return Err(format!(
                "Access table {} has more than {MAX_COLUMNS} columns",
                table_def.name
            ));
        }
        let columns = table_def
            .columns
            .iter()
            .map(|col| QColumn {
                name: col.name.clone(),
                ty: jet_type_to_qtype(col.col_type),
            })
            .collect();
        let indices = (0..table_def.columns.len()).collect();
        return Ok((columns, indices));
    }
    if selected.len() > MAX_COLUMNS {
        return Err(format!("Too many selected columns (maximum {MAX_COLUMNS})"));
    }
    let mut columns = Vec::with_capacity(selected.len());
    let mut indices = Vec::with_capacity(selected.len());
    for name in selected {
        let Some((idx, col)) = table_def
            .columns
            .iter()
            .enumerate()
            .find(|(_, col)| col.name == *name)
        else {
            return Err(format!(
                "Column '{name}' does not exist in Access table '{}'",
                table_def.name
            ));
        };
        columns.push(QColumn {
            name: col.name.clone(),
            ty: jet_type_to_qtype(col.col_type),
        });
        indices.push(idx);
    }
    Ok((columns, indices))
}

/// List user table names in a Microsoft Access (.mdb / .accdb) database.
pub fn jet_tables(path: &Path) -> Result<Vec<String>, String> {
    jet_tables_with_password(path, None)
}

/// List user table names in a password-protected Access (.mdb / .accdb) database.
pub fn jet_tables_with_password(path: &Path, password: Option<&str>) -> Result<Vec<String>, String> {
    let mut reader = open_jet_with_password(path, password)?;
    jet_tables_from_reader(&mut reader)
}

/// List user table names in an in-memory Microsoft Access (.mdb / .accdb) database.
pub fn jet_tables_from_bytes(bytes: Vec<u8>) -> Result<Vec<String>, String> {
    jet_tables_from_bytes_with_password(bytes, None)
}

/// List user table names in an in-memory password-protected Access (.mdb / .accdb) database.
pub fn jet_tables_from_bytes_with_password(
    bytes: Vec<u8>,
    password: Option<&str>,
) -> Result<Vec<String>, String> {
    let mut reader = open_jet_bytes_with_password(bytes, password)?;
    jet_tables_from_reader(&mut reader)
}

fn jet_tables_from_reader(reader: &mut PageReader) -> Result<Vec<String>, String> {
    let mut names = table_names(reader).map_err(|error| error.to_string())?;
    if names.len() > MAX_TABLES {
        return Err("Access database has too many tables to list".into());
    }
    names.sort();
    Ok(names)
}

/// Return SQL-visible column definitions for one Access table without reading rows.
pub fn jet_dataset_columns(
    path: &Path,
    table: &str,
    selected: &[String],
) -> Result<Vec<QColumn>, String> {
    let mut reader = open_jet(path)?;
    let catalog = read_catalog(&mut reader).map_err(|error| error.to_string())?;
    let entry = find_table(&catalog, table).map_err(|error| error.to_string())?;
    let table_def =
        read_table_def(&mut reader, &entry.name, entry.table_page).map_err(|error| error.to_string())?;
    let (columns, _) = resolve_projection(&table_def, selected)?;
    Ok(columns)
}

/// Stream one Access table's schema and rows into a visitor.
pub(super) fn visit_jet_table(
    path: &Path,
    table: &str,
    selected: &[String],
    schema_only: bool,
    visit: impl FnMut(&[QColumn], Option<Vec<CellValue>>) -> Result<(), String>,
) -> Result<(), String> {
    visit_jet_table_with_password(path, table, selected, schema_only, None, visit)
}

pub(super) fn visit_jet_table_with_password(
    path: &Path,
    table: &str,
    selected: &[String],
    schema_only: bool,
    password: Option<&str>,
    visit: impl FnMut(&[QColumn], Option<Vec<CellValue>>) -> Result<(), String>,
) -> Result<(), String> {
    scan_jet_table(path, table, selected, schema_only, password, visit).map(|_| ())
}

fn scan_jet_table(
    path: &Path,
    table: &str,
    selected: &[String],
    schema_only: bool,
    password: Option<&str>,
    visit: impl FnMut(&[QColumn], Option<Vec<CellValue>>) -> Result<(), String>,
) -> Result<usize, String> {
    let mut reader = open_jet_with_password(path, password)?;
    scan_jet_table_from_reader(&mut reader, table, selected, schema_only, visit)
}

fn scan_jet_table_from_reader(
    reader: &mut PageReader,
    table: &str,
    selected: &[String],
    schema_only: bool,
    visit: impl FnMut(&[QColumn], Option<Vec<CellValue>>) -> Result<(), String>,
) -> Result<usize, String> {
    scan_jet_table_from_reader_capped(reader, table, selected, schema_only, None, visit)
}

fn scan_jet_table_from_reader_capped(
    reader: &mut PageReader,
    table: &str,
    selected: &[String],
    schema_only: bool,
    max_rows: Option<usize>,
    mut visit: impl FnMut(&[QColumn], Option<Vec<CellValue>>) -> Result<(), String>,
) -> Result<usize, String> {
    let catalog = read_catalog(reader).map_err(|error| error.to_string())?;
    let entry = find_table(&catalog, table).map_err(|error| error.to_string())?;
    let table_def =
        read_table_def(reader, &entry.name, entry.table_page).map_err(|error| error.to_string())?;
    let (columns, indices) = resolve_projection(&table_def, selected)?;
    visit(&columns, None)?;
    if schema_only || max_rows == Some(0) {
        return Ok(0);
    }
    let complex_cols: Vec<Option<ComplexColumn>> = if schema_only {
        Vec::new()
    } else {
        let mut resolved = Vec::with_capacity(indices.len());
        for &idx in &indices {
            let col = &table_def.columns[idx];
            if col.col_type == ColumnType::ComplexType {
                resolved.push(
                    read_complex_column(reader, &catalog, &table_def, col)
                        .ok()
                        .flatten(),
                );
            } else {
                resolved.push(None);
            }
        }
        resolved
    };

    let calculated = calculated_column_types_in(&catalog, &table_def);
    let mut rows = if selected.is_empty() {
        TableRows::new(&table_def, &calculated)
    } else {
        TableRows::new(&table_def, &calculated).with_columns(&indices)
    };
    let mut count = 0usize;
    while let Some(row) = rows.next_row(reader).map_err(|error| error.to_string())? {
        count += 1;
        if count > MAX_ROWS || columns.len().saturating_mul(count) > MAX_CELLS {
            return Err("Access table exceeds the query editor's row or cell limit".into());
        }
        let mut values = Vec::with_capacity(row.values.len());
        for (pos, val) in row.values.into_iter().enumerate() {
            if let (Some(Some(cc)), Value::Long(complex_id)) = (complex_cols.get(pos), &val) {
                if let Ok(cv) = cc.values(reader, *complex_id) {
                    values.push(complex_values_to_cell(cv));
                    continue;
                }
            }
            values.push(jet_value_to_cell(val));
        }
        visit(&columns, Some(values))?;
        if let Some(limit) = max_rows
            && count >= limit
        {
            break;
        }
    }
    rows.warn_skipped(&table_def.name);
    Ok(rows.skipped_rows())
}

fn jet_value_to_json(value: Value) -> serde_json::Value {
    match value {
        Value::Null => serde_json::Value::Null,
        Value::Bool(b) => json!(b),
        Value::Byte(b) => json!(b),
        Value::Int(i) => json!(i),
        Value::Long(l) => json!(l),
        Value::BigInt(n) => json!(n),
        Value::Float(f) => json!(f),
        Value::Double(d) | Value::Timestamp(d) => json!(d),
        Value::Text(s)
        | Value::Money(s)
        | Value::Numeric(s)
        | Value::Guid(s)
        | Value::DateTimeExtended(s) => json!(s),
        Value::Binary(bytes) => json!(format!("[{} bytes]", bytes.len())),
        _ => serde_json::Value::Null,
    }
}

fn complex_values_to_cell(cv: ComplexValues) -> CellValue {
    let arr: Vec<serde_json::Value> = match cv {
        ComplexValues::MultiValue(vals) => vals.into_iter().map(jet_value_to_json).collect(),
        ComplexValues::Attachment(atts) => atts
            .into_iter()
            .map(|a| {
                let size = match &a.data {
                    Value::Binary(b) => Some(b.len()),
                    _ => None,
                };
                json!({
                    "name": jet_value_to_json(a.name),
                    "file_type": jet_value_to_json(a.file_type),
                    "size": size,
                })
            })
            .collect(),
        ComplexValues::VersionHistory(vers) => vers
            .into_iter()
            .map(|v| {
                json!({
                    "value": jet_value_to_json(v.value),
                    "modified": jet_value_to_json(v.modified),
                })
            })
            .collect(),
        _ => Vec::new(),
    };
    CellValue::Text(serde_json::Value::Array(arr).to_string())
}

/// Read one Access table into memory within explicit cell and text budgets.
pub fn read_jet_table_bounded(
    path: &Path,
    table: &str,
    selected: &[String],
    max_cells: usize,
    max_text: usize,
) -> Result<QTable, String> {
    read_jet_table_bounded_with_password(path, table, selected, max_cells, max_text, None)
}

/// Read one password-protected Access table into memory within explicit cell and text budgets.
pub fn read_jet_table_bounded_with_password(
    path: &Path,
    table: &str,
    selected: &[String],
    max_cells: usize,
    max_text: usize,
    password: Option<&str>,
) -> Result<QTable, String> {
    let mut reader = open_jet_with_password(path, password)?;
    read_jet_table_bounded_from_reader(&mut reader, table, selected, max_cells, max_text)
}

/// Read one in-memory password-protected Access table within explicit cell and text budgets.
pub fn read_jet_table_bounded_from_bytes_with_password(
    bytes: Vec<u8>,
    table: &str,
    selected: &[String],
    max_cells: usize,
    max_text: usize,
    password: Option<&str>,
) -> Result<QTable, String> {
    let mut reader = open_jet_bytes_with_password(bytes, password)?;
    read_jet_table_bounded_from_reader(&mut reader, table, selected, max_cells, max_text)
}

/// Single-pass snapshot of an Access database for workbook assembly (avoids re-parsing or re-deriving encryption keys per table).
#[derive(Debug, Clone)]
pub struct JetWorkbookSnapshot {
    pub schema: serde_json::Value,
    pub vba_modules: Vec<serde_json::Value>,
    pub tables: Vec<(String, QTable)>,
}

/// Read one password-protected Access table into memory, stopping cleanly when reaching row, cell, or text budgets.
pub fn read_jet_table_capped_with_password(
    path: &Path,
    table: &str,
    selected: &[String],
    max_rows: usize,
    max_cells: usize,
    max_text: usize,
    password: Option<&str>,
) -> Result<QTable, String> {
    let mut reader = open_jet_with_password(path, password)?;
    read_jet_table_capped_from_reader(&mut reader, table, selected, max_rows, max_cells, max_text)
}

/// Read schema, VBA modules, and bounded table rows from an in-memory Access database using a single `PageReader`.
pub fn jet_read_workbook_snapshot_from_bytes_with_password(
    bytes: Vec<u8>,
    max_tables: usize,
    max_cells_per_table: usize,
    max_text_per_table: usize,
    password: Option<&str>,
) -> Result<JetWorkbookSnapshot, String> {
    let mut reader = open_jet_bytes_with_password(bytes, password)?;
    let schema = jet_inspect_schema_from_reader(&mut reader)?;
    let vba_modules = jet_inspect_vba_from_reader(&mut reader, None)
        .ok()
        .and_then(|v| v.get("modules").and_then(|m| m.as_array()).cloned())
        .unwrap_or_default();
    let table_names = jet_tables_from_reader(&mut reader)?;
    let mut tables = Vec::new();
    for tname in table_names.into_iter().take(max_tables) {
        if let Ok(qtable) = read_jet_table_capped_from_reader(
            &mut reader,
            &tname,
            &[],
            1_000,
            max_cells_per_table,
            max_text_per_table,
        ) {
            tables.push((tname, qtable));
        }
    }
    Ok(JetWorkbookSnapshot {
        schema,
        vba_modules,
        tables,
    })
}

fn read_jet_table_capped_from_reader(
    reader: &mut PageReader,
    table: &str,
    selected: &[String],
    max_rows: usize,
    max_cells: usize,
    max_text: usize,
) -> Result<QTable, String> {
    let mut table_out = QTable::default();
    let mut text_budget = max_text.min(MAX_TEXT_BYTES);
    let mut cell_budget = max_cells.min(MAX_CELLS);
    let mut stopped = false;
    let catalog = read_catalog(reader).map_err(|error| error.to_string())?;
    let entry = find_table(&catalog, table).map_err(|error| error.to_string())?;
    let table_def =
        read_table_def(reader, &entry.name, entry.table_page).map_err(|error| error.to_string())?;
    let (columns, indices) = resolve_projection(&table_def, selected)?;
    table_out.columns = columns.clone();
    if max_rows == 0 || columns.is_empty() {
        return Ok(table_out);
    }
    let mut complex_cols = Vec::with_capacity(indices.len());
    for &idx in &indices {
        let col = &table_def.columns[idx];
        if col.col_type == ColumnType::ComplexType {
            complex_cols.push(
                read_complex_column(reader, &catalog, &table_def, col)
                    .ok()
                    .flatten(),
            );
        } else {
            complex_cols.push(None);
        }
    }
    let calculated = calculated_column_types_in(&catalog, &table_def);
    let mut rows = if selected.is_empty() {
        TableRows::new(&table_def, &calculated)
    } else {
        TableRows::new(&table_def, &calculated).with_columns(&indices)
    };
    while let Some(row) = rows.next_row(reader).map_err(|error| error.to_string())? {
        if table_out.rows.len() >= max_rows || cell_budget < columns.len() {
            stopped = true;
            break;
        }
        let mut values = Vec::with_capacity(row.values.len());
        for (pos, val) in row.values.into_iter().enumerate() {
            if let (Some(Some(cc)), Value::Long(complex_id)) = (complex_cols.get(pos), &val) {
                if let Ok(cv) = cc.values(reader, *complex_id) {
                    values.push(complex_values_to_cell(cv));
                    continue;
                }
            }
            values.push(jet_value_to_cell(val));
        }
        if charge_dataset_text(&values, &mut text_budget).is_err() {
            stopped = true;
            break;
        }
        cell_budget -= columns.len();
        table_out.rows.push(values);
    }
    if !stopped {
        rows.warn_skipped(&table_def.name);
    }
    Ok(table_out)
}

fn read_jet_table_bounded_from_reader(
    reader: &mut PageReader,
    table: &str,
    selected: &[String],
    max_cells: usize,
    max_text: usize,
) -> Result<QTable, String> {
    let mut table_out = QTable::default();
    let mut text_budget = max_text.min(MAX_TEXT_BYTES);
    let mut cell_budget = max_cells.min(MAX_CELLS);
    scan_jet_table_from_reader(reader, table, selected, false, |columns, row| {
        if let Some(row) = row {
            cell_budget = cell_budget
                .checked_sub(columns.len())
                .ok_or("Access table exceeds the in-memory cell limit")?;
            charge_dataset_text(&row, &mut text_budget)?;
            table_out.rows.push(row);
        } else {
            table_out.columns = columns.to_vec();
        }
        Ok(())
    })?;
    Ok(table_out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct JetQueryParam {
    name: String,
    jet_type: String,
}

fn parse_jet_parameters(sql: &str) -> (Vec<JetQueryParam>, &str) {
    let trimmed = sql.trim_start();
    if trimmed.len() < 11
        || !trimmed
            .get(..10)
            .is_some_and(|p| p.eq_ignore_ascii_case("PARAMETERS"))
    {
        return (Vec::new(), sql);
    }
    if !trimmed[10..].chars().next().is_some_and(char::is_whitespace) {
        return (Vec::new(), sql);
    }
    let Some(semi) = trimmed.find(';') else {
        return (Vec::new(), sql);
    };
    let decl = trimmed[10..semi].trim();
    let body = trimmed[semi + 1..].trim_start();
    let mut params = Vec::new();
    for part in split_top_level_args(decl) {
        let item = part.trim();
        if item.is_empty() {
            continue;
        }
        let (name, jet_type) = if let Some(rest) = item.strip_prefix('[') {
            if let Some(end) = rest.find(']') {
                (rest[..end].trim().to_owned(), rest[end + 1..].trim().to_owned())
            } else {
                continue;
            }
        } else {
            let mut ws = item.splitn(2, char::is_whitespace);
            let n = ws.next().unwrap_or("").trim().to_owned();
            let t = ws.next().unwrap_or("").trim().to_owned();
            (n, t)
        };
        if !name.is_empty() {
            params.push(JetQueryParam { name, jet_type });
        }
    }
    (params, body)
}

fn extract_form_control_params(sql: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let chars: Vec<(usize, char)> = sql.char_indices().collect();
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_bracket = false;

    while i < chars.len() {
        let (byte_pos, ch) = chars[i];
        if in_single {
            if ch == '\'' {
                if i + 1 < chars.len() && chars[i + 1].1 == '\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '"' {
                if i + 1 < chars.len() && chars[i + 1].1 == '"' {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_bracket {
            if ch == ']' {
                in_bracket = false;
            }
            i += 1;
            continue;
        }
        if ch == '\'' {
            in_single = true;
            i += 1;
            continue;
        }
        if ch == '"' {
            in_double = true;
            i += 1;
            continue;
        }
        let prev_is_ident = byte_pos > 0
            && sql[..byte_pos]
                .chars()
                .next_back()
                .is_some_and(is_ident_char);
        if !prev_is_ident {
            let rest = &sql[byte_pos..];
            let form_prefix_len = if rest.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("[forms]!")) {
                Some(8)
            } else if rest.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("forms!")) {
                Some(6)
            } else {
                None
            };
            if let Some(plen) = form_prefix_len
                && let Some((name, _consumed)) = parse_form_ref_tail(&rest[plen..])
            {
                if !out.iter().any(|existing| existing.eq_ignore_ascii_case(&name)) {
                    out.push(name);
                }
                let target_end = byte_pos + plen + _consumed;
                while i < chars.len() && chars[i].0 < target_end {
                    i += 1;
                }
                continue;
            }
        }
        if ch == '[' {
            in_bracket = true;
        }
        i += 1;
    }
    out
}

/// Parses `<FormName>!<ControlName>` after `Forms!` / `[Forms]!`, returning `(normalized_name, byte_len)`.
fn parse_form_ref_tail(tail: &str) -> Option<(String, usize)> {
    let parse_segment = |s: &str| -> Option<(String, usize)> {
        if let Some(rest) = s.strip_prefix('[') {
            let end = rest.find(']')?;
            let inner = rest[..end].trim();
            if inner.is_empty() {
                return None;
            }
            Some((inner.to_owned(), end + 2))
        } else if let Some(rest) = s.strip_prefix('"') {
            let mut end = 0usize;
            let mut name = String::new();
            let mut chars = rest.char_indices().peekable();
            while let Some((idx, ch)) = chars.next() {
                if ch == '"' {
                    if let Some(&(_, '"')) = chars.peek() {
                        name.push('"');
                        chars.next();
                        continue;
                    }
                    end = idx + 1;
                    break;
                }
                name.push(ch);
            }
            if end == 0 || name.is_empty() {
                return None;
            }
            Some((name, end + 1))
        } else {
            let len = s
                .char_indices()
                .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
                .map(|(i, c)| i + c.len_utf8())
                .last()?;
            let name = s[..len].trim();
            if name.is_empty() {
                return None;
            }
            Some((name.to_owned(), len))
        }
    };

    let (form_name, len1) = parse_segment(tail)?;
    let after1 = tail.get(len1..)?;
    let after_bang = after1.strip_prefix('!')?;
    let (ctrl_name, len2) = parse_segment(after_bang)?;
    let total = len1 + 1 + len2;
    Some((format!("Forms!{form_name}!{ctrl_name}"), total))
}

fn replace_param_placeholders(sqlite_sql: &str, params: &[JetQueryParam]) -> (String, Vec<String>) {
    let mut out = String::with_capacity(sqlite_sql.len());
    let mut positional = Vec::new();
    let mut i = 0usize;

    while i < sqlite_sql.len() {
        let rest = &sqlite_sql[i..];
        let ch = rest.chars().next().unwrap();
        if ch == '\'' {
            out.push('\'');
            i += 1;
            while i < sqlite_sql.len() {
                let c = sqlite_sql[i..].chars().next().unwrap();
                out.push(c);
                i += c.len_utf8();
                if c == '\'' {
                    if sqlite_sql[i..].starts_with('\'') {
                        out.push('\'');
                        i += 1;
                        continue;
                    }
                    break;
                }
            }
            continue;
        }
        let prev_is_ident = i > 0
            && sqlite_sql[..i]
                .chars()
                .next_back()
                .is_some_and(is_ident_char);
        if !prev_is_ident {
            let form_prefix_len = if rest.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("\"forms\"!")) {
                Some(8)
            } else if rest.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("forms!")) {
                Some(6)
            } else {
                None
            };
            if let Some(plen) = form_prefix_len
                && let Some((name, consumed)) = parse_form_ref_tail(&rest[plen..])
            {
                out.push('?');
                positional.push(name);
                i += plen + consumed;
                continue;
            }
        }
        if !params.is_empty() && ch == '"' {
            let mut end = i + 1;
            let mut ident = String::new();
            while end < sqlite_sql.len() {
                let c = sqlite_sql[end..].chars().next().unwrap();
                if c == '"' {
                    if sqlite_sql[end + 1..].starts_with('"') {
                        ident.push('"');
                        end += 2;
                        continue;
                    }
                    break;
                }
                ident.push(c);
                end += c.len_utf8();
            }
            if end < sqlite_sql.len()
                && sqlite_sql.as_bytes()[end] == b'"'
                && let Some(matched) = params.iter().find(|p| p.name.eq_ignore_ascii_case(&ident))
            {
                out.push('?');
                positional.push(matched.name.clone());
                i = end + 1;
                continue;
            }
        }
        out.push(ch);
        i += ch.len_utf8();
    }

    (out, positional)
}

fn query_def_to_json(qdef: &jetdb::QueryDef) -> serde_json::Value {
    let sql = query_to_sql(qdef);
    let (mut params, body) = parse_jet_parameters(&sql);
    for form_param in extract_form_control_params(body) {
        if !params.iter().any(|p| p.name.eq_ignore_ascii_case(&form_param)) {
            params.push(JetQueryParam {
                name: form_param,
                jet_type: "FormControl".to_owned(),
            });
        }
    }
    let sqlite_sql = jet_sql_to_sqlite(body);
    let (sqlite_parameterized_sql, positional_params) =
        replace_param_placeholders(&sqlite_sql, &params);
    let params_json: Vec<_> = params
        .iter()
        .map(|p| {
            json!({
                "name": p.name,
                "jet_type": p.jet_type,
            })
        })
        .collect();
    json!({
        "name": qdef.name,
        "query_type": format!("{:?}", qdef.query_type),
        "is_action_query": !matches!(qdef.query_type, jetdb::QueryType::Select),
        "sql": sql,
        "sqlite_sql": jet_sql_to_sqlite(&sql),
        "parameters": params_json,
        "sqlite_parameterized_sql": sqlite_parameterized_sql,
        "positional_params": positional_params,
    })
}

/// Inspect schema, relationships, saved queries, forms/reports, and VBA modules in an Access database.
pub fn jet_inspect_schema(path: &Path) -> Result<serde_json::Value, String> {
    jet_inspect_schema_with_password(path, None)
}

/// Inspect schema, relationships, saved queries, forms/reports, and VBA modules in a password-protected Access database.
pub fn jet_inspect_schema_with_password(
    path: &Path,
    password: Option<&str>,
) -> Result<serde_json::Value, String> {
    let mut reader = open_jet_with_password(path, password)?;
    jet_inspect_schema_from_reader(&mut reader)
}

/// Inspect schema, relationships, saved queries, forms/reports, and VBA modules in an in-memory Access database.
pub fn jet_inspect_schema_from_bytes(bytes: Vec<u8>) -> Result<serde_json::Value, String> {
    jet_inspect_schema_from_bytes_with_password(bytes, None)
}

/// Inspect schema, relationships, saved queries, forms/reports, and VBA modules in an in-memory password-protected Access database.
pub fn jet_inspect_schema_from_bytes_with_password(
    bytes: Vec<u8>,
    password: Option<&str>,
) -> Result<serde_json::Value, String> {
    let mut reader = open_jet_bytes_with_password(bytes, password)?;
    jet_inspect_schema_from_reader(&mut reader)
}

fn jet_inspect_schema_from_reader(reader: &mut PageReader) -> Result<serde_json::Value, String> {
    let version = format!("{:?}", reader.header().version);
    let catalog = read_catalog(reader).map_err(|error| error.to_string())?;
    let mut names = table_names(reader).map_err(|error| error.to_string())?;
    if names.len() > MAX_TABLES {
        return Err("Access database has too many tables to inspect".into());
    }
    names.sort();

    let mut tables = Vec::with_capacity(names.len());
    for name in &names {
        let entry = find_table(&catalog, name).map_err(|error| error.to_string())?;
        let def = read_table_def(reader, &entry.name, entry.table_page)
            .map_err(|error| error.to_string())?;
        let columns: Vec<_> = def
            .columns
            .iter()
            .map(|col| {
                let qtype = jet_type_to_qtype(col.col_type);
                json!({
                    "name": col.name,
                    "jet_type": format!("{:?}", col.col_type),
                    "sql_type": dataset_sql_type(qtype),
                    "size": col.col_size,
                    "auto_number": (col.flags & column_flags::AUTO_LONG) != 0,
                })
            })
            .collect();
        let indexes: Vec<_> = def
            .indexes
            .iter()
            .map(|idx| {
                let cols: Vec<_> = idx
                    .columns
                    .iter()
                    .filter_map(|c| {
                        def.columns
                            .iter()
                            .find(|col| col.col_num == c.col_num)
                            .map(|col| col.name.as_str())
                    })
                    .collect();
                json!({
                    "name": idx.name,
                    "columns": cols,
                    "primary_key": idx.index_type == 0x01,
                    "unique": (idx.flags & 0x01) != 0,
                    "index_type": idx.index_type,
                })
            })
            .collect();
        tables.push(json!({
            "name": def.name,
            "row_count": def.num_rows,
            "columns": columns,
            "indexes": indexes,
        }));
    }

    let relationships = read_relationships(reader)
        .unwrap_or_default()
        .into_iter()
        .map(|rel| {
            json!({
                "name": rel.name,
                "from_table": rel.from_table,
                "to_table": rel.to_table,
                "columns": rel.columns.iter().map(|c| json!({
                    "from": c.from_column,
                    "to": c.to_column,
                })).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();

    let queries = read_queries(reader)
        .unwrap_or_default()
        .into_iter()
        .map(|qdef| query_def_to_json(&qdef))
        .collect::<Vec<_>>();

    let forms = list_forms(reader)
        .unwrap_or_default()
        .into_iter()
        .map(|form| {
            json!({
                "name": form.name,
                "object_type": format!("{:?}", form.object_type),
            })
        })
        .collect::<Vec<_>>();

    let vba_modules = read_vba_project(reader)
        .ok()
        .map(|proj| {
            proj.modules
                .into_iter()
                .map(|m| {
                    json!({
                        "name": m.name,
                        "module_type": format!("{:?}", m.module_type),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let macros: Vec<_> = list_macros(reader)
        .unwrap_or_default()
        .into_iter()
        .map(|m| m.name)
        .collect();

    let linked_tables = read_linked_tables(reader, &catalog);
    let database_properties = read_database_properties(reader);

    Ok(json!({
        "format": version,
        "database_properties": database_properties,
        "tables": tables,
        "linked_tables": linked_tables,
        "relationships": relationships,
        "queries": queries,
        "forms": forms,
        "macros": macros,
        "vba_modules": vba_modules,
    }))
}

fn find_prop_in_maps(maps: &[PropertyMap], target: &str) -> Option<serde_json::Value> {
    for map in maps {
        for prop in &map.properties {
            if prop.name.eq_ignore_ascii_case(target) {
                return Some(jet_value_to_json(prop.value.clone()));
            }
        }
    }
    None
}

fn read_database_properties(reader: &mut PageReader) -> serde_json::Value {
    let mut out = serde_json::Map::new();
    if let Ok(msys) = read_object_properties(reader, "MSysDb") {
        for (src, dst) in [
            ("StartUpForm", "startup_form"),
            ("AppTitle", "app_title"),
            ("AccessVersion", "access_version"),
            ("Build", "build"),
        ] {
            if let Some(v) = find_prop_in_maps(&msys.maps, src)
                && !v.is_null()
            {
                out.insert(dst.to_owned(), v);
            }
        }
    }
    if let Ok(summary) = read_object_properties(reader, "SummaryInfo") {
        for (src, dst) in [
            ("Title", "title"),
            ("Author", "author"),
            ("Company", "company"),
            ("Subject", "subject"),
        ] {
            if let Some(v) = find_prop_in_maps(&summary.maps, src)
                && !v.is_null()
            {
                out.insert(dst.to_owned(), v);
            }
        }
    }
    serde_json::Value::Object(out)
}

fn read_linked_tables(reader: &mut PageReader, catalog: &[jetdb::CatalogEntry]) -> Vec<serde_json::Value> {
    let Ok(entry) = find_table(catalog, "MSysObjects") else {
        return Vec::new();
    };
    let Ok(def) = read_table_def(reader, &entry.name, entry.table_page) else {
        return Vec::new();
    };
    let col_idx = |target: &str| def.columns.iter().position(|c| c.name.eq_ignore_ascii_case(target));
    let (Some(type_idx), Some(name_idx)) = (col_idx("Type"), col_idx("Name")) else {
        return Vec::new();
    };
    let db_idx = col_idx("Database");
    let connect_idx = col_idx("Connect");
    let foreign_idx = col_idx("ForeignName");

    let empty_calc = std::collections::HashMap::new();
    let mut rows = TableRows::new(&def, &empty_calc);
    let mut out = Vec::new();
    while let Ok(Some(row)) = rows.next_row(reader) {
        let obj_type = match row.values.get(type_idx) {
            Some(Value::Int(i)) => *i as i64,
            Some(Value::Long(l)) => *l as i64,
            _ => continue,
        };
        // Access MSysObjects: Type 4 = ODBC linked table, Type 6 = Jet/Access/ISAM linked table
        if obj_type != 4 && obj_type != 6 {
            continue;
        }
        let name = match row.values.get(name_idx) {
            Some(Value::Text(s)) => s.clone(),
            _ => continue,
        };
        let kind = if obj_type == 4 { "odbc" } else { "jet_or_isam" };
        let database = db_idx
            .and_then(|i| row.values.get(i))
            .and_then(|v| match v {
                Value::Text(s) if !s.is_empty() => Some(s.clone()),
                _ => None,
            });
        let connect = connect_idx
            .and_then(|i| row.values.get(i))
            .and_then(|v| match v {
                Value::Text(s) if !s.is_empty() => Some(s.clone()),
                _ => None,
            });
        let foreign_name = foreign_idx
            .and_then(|i| row.values.get(i))
            .and_then(|v| match v {
                Value::Text(s) if !s.is_empty() => Some(s.clone()),
                _ => None,
            });
        out.push(json!({
            "name": name,
            "kind": kind,
            "database": database,
            "connect": connect,
            "foreign_name": foreign_name,
        }));
    }
    out
}

fn mermaid_ident(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "Table".to_owned()
    } else {
        out
    }
}

/// Generate a Markdown migration specification with a Mermaid `erDiagram` for an Access database.
pub fn jet_migration_markdown(path: &Path) -> Result<String, String> {
    jet_migration_markdown_with_password(path, None)
}

/// Generate a Markdown migration specification with a Mermaid `erDiagram` for a password-protected Access database.
pub fn jet_migration_markdown_with_password(
    path: &Path,
    password: Option<&str>,
) -> Result<String, String> {
    let schema = jet_inspect_schema_with_password(path, password)?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("database.mdb");
    jet_migration_markdown_from_schema(&schema, file_name)
}

/// Generate a Markdown migration specification with a Mermaid `erDiagram` for an in-memory Access database.
pub fn jet_migration_markdown_from_bytes(
    bytes: Vec<u8>,
    file_name: Option<&str>,
) -> Result<String, String> {
    jet_migration_markdown_from_bytes_with_password(bytes, file_name, None)
}

/// Generate a Markdown migration specification with a Mermaid `erDiagram` for an in-memory password-protected Access database.
pub fn jet_migration_markdown_from_bytes_with_password(
    bytes: Vec<u8>,
    file_name: Option<&str>,
    password: Option<&str>,
) -> Result<String, String> {
    let schema = jet_inspect_schema_from_bytes_with_password(bytes, password)?;
    jet_migration_markdown_from_schema(&schema, file_name.unwrap_or("database.mdb"))
}

fn jet_migration_markdown_from_schema(
    schema: &serde_json::Value,
    file_name: &str,
) -> Result<String, String> {
    use std::fmt::Write as _;

    let format = schema["format"].as_str().unwrap_or("Jet");

    let mut md = String::new();
    let _ = writeln!(md, "# Access Migration Specification: `{file_name}`\n");
    let _ = writeln!(md, "- Engine Format: `{format}`");
    if let Some(props) = schema.get("database_properties").and_then(serde_json::Value::as_object) {
        if let Some(app_title) = props.get("app_title").and_then(serde_json::Value::as_str)
            && !app_title.is_empty()
        {
            let _ = writeln!(md, "- App Title: `{app_title}`");
        }
        if let Some(startup) = props.get("startup_form").and_then(serde_json::Value::as_str)
            && !startup.is_empty()
        {
            let _ = writeln!(md, "- Startup Form: `{startup}`");
        }
    }

    let tables = schema["tables"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let rels = schema["relationships"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let queries = schema["queries"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let forms = schema["forms"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let vba = schema["vba_modules"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let _ = writeln!(
        md,
        "- Inventory: {} tables, {} relationships, {} saved queries, {} forms/reports, {} VBA modules\n",
        tables.len(),
        rels.len(),
        queries.len(),
        forms.len(),
        vba.len()
    );

    if !tables.is_empty() {
        let _ = writeln!(md, "## Entity Relationship Diagram\n");
        let _ = writeln!(md, "```mermaid");
        let _ = writeln!(md, "erDiagram");
        for table in tables {
            let tname = table["name"].as_str().unwrap_or("Table");
            let ident = mermaid_ident(tname);
            let _ = writeln!(md, "    {ident} {{");
            if let Some(cols) = table["columns"].as_array() {
                for col in cols {
                    let cname = mermaid_ident(col["name"].as_str().unwrap_or("col"));
                    let sql_type = col["sql_type"].as_str().unwrap_or("TEXT");
                    let pk = if col["auto_number"].as_bool() == Some(true) {
                        " PK"
                    } else {
                        ""
                    };
                    let _ = writeln!(md, "        {sql_type} {cname}{pk}");
                }
            }
            let _ = writeln!(md, "    }}");
        }
        for rel in rels {
            let from_t = mermaid_ident(rel["from_table"].as_str().unwrap_or("From"));
            let to_t = mermaid_ident(rel["to_table"].as_str().unwrap_or("To"));
            let label = rel["name"].as_str().unwrap_or("rel").replace('"', "'");
            let _ = writeln!(md, "    {from_t} }}o--|| {to_t} : \"{label}\"");
        }
        let _ = writeln!(md, "```\n");
    }

    if !queries.is_empty() {
        let _ = writeln!(md, "## Saved Queries\n");
        for q in queries {
            let name = q["name"].as_str().unwrap_or("Query");
            let qtype = q["query_type"].as_str().unwrap_or("Select");
            let sql = q["sql"].as_str().unwrap_or("");
            let sqlite_sql = q["sqlite_sql"].as_str().unwrap_or("");
            let _ = writeln!(md, "### `{name}` ({qtype})\n");
            let _ = writeln!(md, "```sql\n{sql}\n```\n");
            if !sqlite_sql.is_empty() && sqlite_sql != sql {
                let _ = writeln!(md, "Turso / SQLite equivalent:\n\n```sql\n{sqlite_sql}\n```\n");
            }
        }
    }

    if !forms.is_empty() || !vba.is_empty() {
        let _ = writeln!(md, "## Forms, Reports & VBA Modules\n");
        for f in forms {
            let name = f["name"].as_str().unwrap_or("");
            let kind = f["object_type"].as_str().unwrap_or("Form");
            let _ = writeln!(md, "- [{kind}] `{name}`");
        }
        for m in vba {
            let name = m["name"].as_str().unwrap_or("");
            let kind = m["module_type"].as_str().unwrap_or("Module");
            let _ = writeln!(md, "- [VBA {kind}] `{name}`");
        }
        let _ = writeln!(md);
    }

    let _ = writeln!(md, "## Google Workspace Migration Notes\n");
    let _ = writeln!(md, "| Access / JET Type | Turso / SQLite | Google Sheets / AppSheet | BigQuery |");
    let _ = writeln!(md, "| --- | --- | --- | --- |");
    let _ = writeln!(md, "| Text / Memo / GUID | `TEXT` | Text | `STRING` |");
    let _ = writeln!(md, "| Byte / Integer / Long / AutoNumber | `INTEGER` | Number | `INT64` |");
    let _ = writeln!(md, "| Single / Double | `REAL` | Number | `FLOAT64` |");
    let _ = writeln!(md, "| Currency / Numeric | `TEXT` (exact) | Currency / Number | `NUMERIC` |");
    let _ = writeln!(md, "| Date/Time | `REAL` (OLE serial) | Date / DateTime | `DATETIME` |");
    let _ = writeln!(md, "| Yes/No | `INTEGER` (0/1) | Checkbox (Boolean) | `BOOL` |");
    let _ = writeln!(md, "| MultiValue / Attachment | `TEXT` (JSON array) | Text / Drive link | `ARRAY<STRING>` |\n");
    let _ = writeln!(md, "- Export tables & views to SQLite: `app_export_jet_sqlite`");
    let _ = writeln!(md, "- Export query results to `.xlsx` (Google Sheets): `xlsx_insert_sqlite_query_table`");
    let _ = writeln!(md, "- Extract VBA for Apps Script translation: `app_get_jet_vba`");

    Ok(md)
}

fn blob_value_to_json(val: &BlobValue) -> serde_json::Value {
    match val {
        BlobValue::Bool(b) => json!(b),
        BlobValue::NotDefault => json!("not_default"),
        BlobValue::Short(s) => json!(s),
        BlobValue::Long(l) => json!(l),
        BlobValue::Double(d) => json!(d),
        BlobValue::Guid(s) | BlobValue::Text(s) => json!(s),
        BlobValue::Binary(bytes) => json!(format!("[{} bytes]", bytes.len())),
        _ => serde_json::Value::Null,
    }
}

/// Extract VBA module source code from an Access database.
pub fn jet_inspect_vba(path: &Path, module: Option<&str>) -> Result<serde_json::Value, String> {
    jet_inspect_vba_with_password(path, module, None)
}

/// Extract VBA module source code from a password-protected Access database.
pub fn jet_inspect_vba_with_password(
    path: &Path,
    module: Option<&str>,
    password: Option<&str>,
) -> Result<serde_json::Value, String> {
    let mut reader = open_jet_with_password(path, password)?;
    jet_inspect_vba_from_reader(&mut reader, module)
}

/// Extract VBA module source code from an in-memory password-protected Access database.
pub fn jet_inspect_vba_from_bytes_with_password(
    bytes: Vec<u8>,
    module: Option<&str>,
    password: Option<&str>,
) -> Result<serde_json::Value, String> {
    let mut reader = open_jet_bytes_with_password(bytes, password)?;
    jet_inspect_vba_from_reader(&mut reader, module)
}

fn jet_inspect_vba_from_reader(
    reader: &mut PageReader,
    module: Option<&str>,
) -> Result<serde_json::Value, String> {
    let project = match read_vba_project(reader) {
        Ok(proj) => proj,
        Err(jetdb::FileError::ModuleNotFound { .. }) => {
            return Ok(json!({ "modules": [] }));
        }
        Err(error) => return Err(format!("Failed to read VBA project: {error}")),
    };
    let mut modules = Vec::new();
    for m in project.modules {
        if let Some(target) = module
            && m.name != target
        {
            continue;
        }
        modules.push(json!({
            "name": m.name,
            "module_type": format!("{:?}", m.module_type),
            "source": m.source,
        }));
    }
    if let Some(target) = module
        && modules.is_empty()
    {
        return Err(format!("VBA module not found: {target}"));
    }
    Ok(json!({ "modules": modules }))
}

fn split_vba_args(args: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_str = false;
    let mut depth = 0usize;
    let chars: Vec<char> = args.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            in_str = !in_str;
            cur.push(c);
        } else if !in_str {
            if c == '(' {
                depth += 1;
                cur.push(c);
            } else if c == ')' {
                depth = depth.saturating_sub(1);
                cur.push(c);
            } else if c == ',' && depth == 0 {
                out.push(cur.trim().to_string());
                cur.clear();
                i += 1;
                continue;
            } else {
                cur.push(c);
            }
        } else {
            cur.push(c);
        }
        i += 1;
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

fn strip_vba_quotes(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn rewrite_forms_refs(input: &str) -> String {
    let mut out = input.to_string();
    for prefix in ["[Forms]![", "Forms!["] {
        while let Some(pos) = out.find(prefix) {
            let after_form = &out[pos + prefix.len()..];
            let Some(form_end) = after_form.find(']') else {
                break;
            };
            let form_name = &after_form[..form_end];
            let rest = &after_form[form_end + 1..];
            if let Some(ctrl_rest) = rest.strip_prefix("![")
                && let Some(ctrl_end) = ctrl_rest.find(']')
            {
                let ctrl_name = &ctrl_rest[..ctrl_end];
                let replacement = format!(
                    "forms[{:?}][{:?}]",
                    form_name, ctrl_name
                );
                let tail = &ctrl_rest[ctrl_end + 1..];
                out = format!("{}{replacement}{tail}", &out[..pos]);
                continue;
            }
            break;
        }
    }
    out
}

fn rewrite_me_bang_refs(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut in_str = false;
    while i < input.len() {
        let rest = &input[i..];
        let ch = rest.chars().next().unwrap();
        if ch == '"' {
            in_str = !in_str;
            out.push(ch);
            i += 1;
            continue;
        }
        if !in_str {
            let prev_is_ident = i > 0
                && input[..i]
                    .chars()
                    .next_back()
                    .is_some_and(is_ident_char);
            if !prev_is_ident && let Some(after) = rest.strip_prefix("Me![" ) {
                if let Some(end) = after.find(']') {
                    let ctrl = &after[..end];
                    out.push_str(&format!("formState[{ctrl:?}]"));
                    i += 4 + end + 1;
                    continue;
                }
            }
            if !prev_is_ident && let Some(after) = rest.strip_prefix("Me!") {
                let len = after
                    .char_indices()
                    .take_while(|(_, c)| is_ident_char(*c))
                    .last()
                    .map(|(idx, c)| idx + c.len_utf8())
                    .unwrap_or(0);
                if len > 0 {
                    let ctrl = &after[..len];
                    out.push_str(&format!("formState[{ctrl:?}]"));
                    i += 3 + len;
                    continue;
                }
            }
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn rewrite_vba_expr(expr: &str, sql_queries: &mut Vec<String>) -> String {
    let mut out = rewrite_forms_refs(expr);
    out = rewrite_me_bang_refs(&out);
    out = out.replace("Me.", "formState.");
    out = out.replace("Nz(", "nz(");
    // Replace string concatenation ` & ` with ` + `
    out = out.replace(" & ", " + ");

    for (func, sql_agg) in [
        ("DLookup(", None),
        ("DCount(", Some("COUNT")),
        ("DSum(", Some("SUM")),
    ] {
        while let Some(start) = out.find(func) {
            let after = &out[start + func.len()..];
            let mut depth = 1usize;
            let mut in_str = false;
            let mut end_rel = None;
            for (idx, ch) in after.char_indices() {
                if ch == '"' {
                    in_str = !in_str;
                } else if !in_str {
                    if ch == '(' {
                        depth += 1;
                    } else if ch == ')' {
                        depth -= 1;
                        if depth == 0 {
                            end_rel = Some(idx);
                            break;
                        }
                    }
                }
            }
            let Some(end_idx) = end_rel else {
                break;
            };
            let inner = &after[..end_idx];
            let args = split_vba_args(inner);
            let field = args.first().map(|s| strip_vba_quotes(s)).unwrap_or_else(|| "*".to_string());
            let domain = args.get(1).map(|s| strip_vba_quotes(s)).unwrap_or_default();
            let criteria = args.get(2).map(|s| strip_vba_quotes(s)).unwrap_or_default();
            if !domain.is_empty() {
                let select_part = match sql_agg {
                    Some(agg) => format!("{agg}({field})"),
                    None => field.clone(),
                };
                let where_part = if criteria.is_empty() {
                    String::new()
                } else {
                    format!(" WHERE {criteria}")
                };
                let limit_part = if sql_agg.is_none() { " LIMIT 1" } else { "" };
                sql_queries.push(format!("SELECT {select_part} FROM \"{domain}\"{where_part}{limit_part}"));
            }
            let js_method = match sql_agg {
                Some("COUNT") => "dcount",
                Some("SUM") => "dsum",
                _ => "dlookup",
            };
            let replacement = format!("await db.{js_method}({inner})");
            out = format!("{}{}{}", &out[..start], replacement, &after[end_idx + 1..]);
        }
    }
    out
}

fn rewrite_vba_condition(cond: &str, sql_queries: &mut Vec<String>) -> String {
    let rewritten = rewrite_vba_expr(cond, sql_queries);
    rewritten
        .replace(" <> ", " !== ")
        .replace(" = ", " === ")
        .replace(" And ", " && ")
        .replace(" Or ", " || ")
        .replace("Not ", "!")
}

fn clean_vba_params(params: &str) -> String {
    if params.trim().is_empty() {
        return String::new();
    }
    split_vba_args(params)
        .into_iter()
        .map(|p| {
            let p = p
                .trim()
                .strip_prefix("ByVal ")
                .or_else(|| p.trim().strip_prefix("ByRef "))
                .unwrap_or(p.trim());
            p.split(" As ").next().unwrap_or(p).trim().to_string()
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn join_vba_line_continuations(source: &str) -> Vec<String> {
    let mut joined = Vec::new();
    let mut current = String::new();
    for raw in source.lines() {
        let trimmed_end = raw.trim_end();
        if let Some(prefix) = trimmed_end.strip_suffix(" _") {
            if current.is_empty() {
                current.push_str(prefix);
            } else {
                current.push(' ');
                current.push_str(prefix.trim_start());
            }
        } else if !current.is_empty() {
            current.push(' ');
            current.push_str(raw.trim_start());
            joined.push(std::mem::take(&mut current));
        } else {
            joined.push(raw.to_string());
        }
    }
    if !current.is_empty() {
        joined.push(current);
    }
    joined
}

/// Transpile a VBA module source string into an annotated JavaScript / SQLite prototype.
pub fn transpile_vba_source_to_js(source: &str) -> serde_json::Value {
    let mut js_lines: Vec<String> = Vec::new();
    let mut sql_queries: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut indent: usize = 0;
    let mut select_depth: usize = 0;
    let mut in_case_arm: Vec<bool> = Vec::new();

    for raw in join_vba_line_continuations(source) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            js_lines.push(String::new());
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let pad = "  ".repeat(indent);

        if let Some(comment) = trimmed.strip_prefix('\'') {
            js_lines.push(format!("{pad}//{}", comment));
            continue;
        }
        if lower.starts_with("rem ") {
            js_lines.push(format!("{pad}// {}", &trimmed[4..]));
            continue;
        }
        if lower.starts_with("option ") || lower.starts_with("attribute vb_") {
            js_lines.push(format!("{pad}// {trimmed}"));
            continue;
        }
        if lower == "end sub" || lower == "end function" || lower == "end if" {
            indent = indent.saturating_sub(1);
            let pad = "  ".repeat(indent);
            js_lines.push(format!("{pad}}}"));
            continue;
        }
        if lower == "end select" {
            if let Some(true) = in_case_arm.pop() {
                let arm_pad = "  ".repeat(indent);
                js_lines.push(format!("{arm_pad}break;"));
                indent = indent.saturating_sub(1);
            }
            select_depth = select_depth.saturating_sub(1);
            indent = indent.saturating_sub(1);
            let pad = "  ".repeat(indent);
            js_lines.push(format!("{pad}}}"));
            continue;
        }
        if lower.starts_with("select case ") {
            let expr = rewrite_vba_expr(trimmed[12..].trim(), &mut sql_queries);
            js_lines.push(format!("{pad}switch ({expr}) {{"));
            indent += 1;
            select_depth += 1;
            in_case_arm.push(false);
            continue;
        }
        if select_depth > 0 && lower == "case else" {
            if let Some(flag) = in_case_arm.last_mut()
                && *flag
            {
                js_lines.push(format!("{pad}break;"));
                indent = indent.saturating_sub(1);
            } else if let Some(flag) = in_case_arm.last_mut() {
                *flag = true;
            }
            let case_pad = "  ".repeat(indent);
            js_lines.push(format!("{case_pad}default:"));
            indent += 1;
            continue;
        }
        if select_depth > 0 && lower.starts_with("case ") {
            if let Some(flag) = in_case_arm.last_mut() {
                if *flag {
                    js_lines.push(format!("{pad}break;"));
                    indent = indent.saturating_sub(1);
                } else {
                    *flag = true;
                }
            }
            let case_pad = "  ".repeat(indent);
            let val = rewrite_vba_expr(trimmed[5..].trim(), &mut sql_queries);
            js_lines.push(format!("{case_pad}case {val}:"));
            indent += 1;
            continue;
        }
        if lower == "else" {
            let pad = "  ".repeat(indent.saturating_sub(1));
            js_lines.push(format!("{pad}}} else {{"));
            continue;
        }
        if lower.starts_with("elseif ") && lower.ends_with(" then") {
            let cond = &trimmed[7..trimmed.len() - 5];
            let pad = "  ".repeat(indent.saturating_sub(1));
            let js_cond = rewrite_vba_condition(cond.trim(), &mut sql_queries);
            js_lines.push(format!("{pad}}} else if ({js_cond}) {{"));
            continue;
        }
        if lower.starts_with("if ") && lower.ends_with(" then") {
            let cond = &trimmed[3..trimmed.len() - 5];
            let js_cond = rewrite_vba_condition(cond.trim(), &mut sql_queries);
            js_lines.push(format!("{pad}if ({js_cond}) {{"));
            indent += 1;
            continue;
        }
        if lower.starts_with("do until ") {
            let cond = rewrite_vba_condition(trimmed[9..].trim(), &mut sql_queries);
            js_lines.push(format!("{pad}while (!({cond})) {{"));
            indent += 1;
            continue;
        }
        if lower.starts_with("do while ") {
            let cond = rewrite_vba_condition(trimmed[9..].trim(), &mut sql_queries);
            js_lines.push(format!("{pad}while ({cond}) {{"));
            indent += 1;
            continue;
        }
        if lower == "loop" {
            indent = indent.saturating_sub(1);
            let pad = "  ".repeat(indent);
            js_lines.push(format!("{pad}}}"));
            continue;
        }
        if lower == "exit sub" || lower == "exit function" {
            js_lines.push(format!("{pad}return;"));
            continue;
        }
        if lower == "exit do" || lower == "exit for" {
            js_lines.push(format!("{pad}break;"));
            continue;
        }
        if lower.starts_with("for ") && lower.contains(" to ") {
            if let Some(eq_pos) = trimmed.find('=')
                && let Some(to_pos) = lower.find(" to ")
            {
                let var = trimmed[4..eq_pos].trim();
                let start_expr = trimmed[eq_pos + 1..to_pos].trim();
                let end_expr = trimmed[to_pos + 4..].trim();
                js_lines.push(format!(
                    "{pad}for (let {var} = {start_expr}; {var} <= {end_expr}; {var}++) {{"
                ));
                indent += 1;
                continue;
            }
        }
        if lower == "next" || lower.starts_with("next ") {
            indent = indent.saturating_sub(1);
            let pad = "  ".repeat(indent);
            js_lines.push(format!("{pad}}}"));
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("Private Sub ")
            .or_else(|| trimmed.strip_prefix("Public Sub "))
            .or_else(|| trimmed.strip_prefix("Sub "))
            .or_else(|| trimmed.strip_prefix("Private Function "))
            .or_else(|| trimmed.strip_prefix("Public Function "))
            .or_else(|| trimmed.strip_prefix("Function "))
        {
            if let Some(open) = rest.find('(')
                && let Some(close) = rest.rfind(')')
            {
                let name = rest[..open].trim();
                let params = clean_vba_params(&rest[open + 1..close]);
                js_lines.push(format!("{pad}async function {name}({params}) {{"));
                indent += 1;
                continue;
            }
        }
        if let Some(rest) = trimmed.strip_prefix("Dim ") {
            let var = rest.split(" As ").next().unwrap_or(rest).trim();
            js_lines.push(format!("{pad}let {var};"));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("DoCmd.RunSQL ") {
            let arg = rewrite_vba_expr(rest.trim(), &mut sql_queries);
            let stripped = strip_vba_quotes(rest.trim());
            if rest.trim().starts_with('"') {
                sql_queries.push(stripped);
            }
            js_lines.push(format!("{pad}await db.runSql({arg});"));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("DoCmd.RunMacro ") {
            let arg = rewrite_vba_expr(rest.trim(), &mut sql_queries);
            js_lines.push(format!("{pad}await runMacro({arg});"));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("DoCmd.OpenForm ") {
            let arg = rewrite_vba_expr(rest.trim(), &mut sql_queries);
            js_lines.push(format!("{pad}openForm({arg});"));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("DoCmd.OpenReport ") {
            let arg = rewrite_vba_expr(rest.trim(), &mut sql_queries);
            js_lines.push(format!("{pad}openReport({arg});"));
            continue;
        }
        if lower == "docmd.close" || lower.starts_with("docmd.close ") {
            let arg = trimmed.strip_prefix("DoCmd.Close").unwrap_or("").trim();
            let rewritten = rewrite_vba_expr(arg, &mut sql_queries);
            js_lines.push(format!("{pad}closeForm({rewritten});"));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("DoCmd.RunCommand ") {
            let arg = rewrite_vba_expr(rest.trim(), &mut sql_queries);
            js_lines.push(format!("{pad}runCommand({arg});"));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("MsgBox ") {
            let arg = rewrite_vba_expr(rest.trim(), &mut sql_queries);
            js_lines.push(format!("{pad}alert({arg});"));
            continue;
        }
        if lower.ends_with(".movenext") {
            let obj = &trimmed[..trimmed.len() - 9];
            js_lines.push(format!("{pad}{obj}.moveNext();"));
            continue;
        }
        if lower.contains(".open ") {
            let expr = rewrite_vba_expr(trimmed, &mut sql_queries);
            js_lines.push(format!("{pad}await db.openRecordset({expr});"));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("Set ") {
            let expr = rest
                .trim()
                .replace("CurrentProject.Connection", "db.connection")
                .replace("New ADODB.Recordset", "db.createRecordset()")
                .replace("New ADODB.Command", "db.createCommand()");
            let expr = rewrite_vba_expr(&expr, &mut sql_queries);
            js_lines.push(format!("{pad}const {expr};"));
            continue;
        }
        if trimmed.contains('=') {
            let expr = rewrite_vba_expr(trimmed, &mut sql_queries);
            js_lines.push(format!("{pad}{expr};"));
            continue;
        }
        notes.push(format!("Unconverted VBA statement preserved as comment: {trimmed}"));
        js_lines.push(format!("{pad}// TODO(VBA): {trimmed}"));
    }

    json!({
        "js_code": js_lines.join("\n"),
        "sql_queries": sql_queries,
        "notes": notes,
    })
}

/// Extract VBA modules from an Access database and transpile them into JS + SQLite SQL hints.
pub fn jet_transpile_vba(
    path: &Path,
    module: Option<&str>,
    password: Option<&str>,
) -> Result<serde_json::Value, String> {
    let mut reader = open_jet_with_password(path, password)?;
    let project = match read_vba_project(&mut reader) {
        Ok(proj) => proj,
        Err(jetdb::FileError::ModuleNotFound { .. }) => {
            return Ok(json!({ "modules": [], "module_count": 0 }));
        }
        Err(error) => return Err(format!("Failed to read VBA project: {error}")),
    };
    let mut modules = Vec::new();
    for m in project.modules {
        if let Some(target) = module
            && m.name != target
        {
            continue;
        }
        let transpiled = transpile_vba_source_to_js(&m.source);
        modules.push(json!({
            "name": m.name,
            "module_type": format!("{:?}", m.module_type),
            "source": m.source,
            "js_code": transpiled["js_code"],
            "sql_queries": transpiled["sql_queries"],
            "notes": transpiled["notes"],
        }));
    }
    if let Some(target) = module
        && modules.is_empty()
    {
        return Err(format!("VBA module not found: {target}"));
    }
    Ok(json!({
        "module_count": modules.len(),
        "modules": modules,
    }))
}

fn encode_blob_properties(
    props: &[jetdb::BlobProperty],
) -> (Vec<serde_json::Value>, serde_json::Map<String, serde_json::Value>) {
    let mut list = Vec::with_capacity(props.len());
    let mut named = serde_json::Map::new();
    for p in props {
        let val = blob_value_to_json(&p.value);
        if let Some(name) = p.name() {
            named.insert(name.to_owned(), val.clone());
        }
        list.push(json!({
            "prop_id": format!("0x{:04x}", p.prop_id),
            "name": p.display_name(),
            "value": val,
        }));
    }
    (list, named)
}

fn twips_to_px(twips: f64) -> f64 {
    (twips / 15.0 * 10.0).round() / 10.0
}

fn json_as_f64(val: Option<&serde_json::Value>) -> Option<f64> {
    val.and_then(|v| v.as_f64().or_else(|| v.as_i64().map(|i| i as f64)))
}

fn bool_default_true(val: Option<&serde_json::Value>) -> serde_json::Value {
    match val {
        Some(serde_json::Value::Bool(b)) => json!(*b),
        Some(serde_json::Value::String(s)) if s == "not_default" => json!(false),
        _ => serde_json::Value::Null,
    }
}

fn extract_events_map(named: &serde_json::Map<String, serde_json::Value>) -> serde_json::Map<String, serde_json::Value> {
    let mut events = serde_json::Map::new();
    for (k, v) in named {
        if (k.starts_with("On") || k.ends_with("Update"))
            && let Some(s) = v.as_str()
            && !s.is_empty()
        {
            events.insert(k.clone(), v.clone());
        }
    }
    events
}

fn extract_control_layout(named: &serde_json::Map<String, serde_json::Value>) -> serde_json::Value {
    let left_twips = json_as_f64(named.get("Left"));
    let top_twips = json_as_f64(named.get("Top"));
    let width_twips = json_as_f64(named.get("Width"));
    let height_twips = json_as_f64(named.get("Height"));
    let control_source = named.get("ControlSource").and_then(|v| v.as_str());
    let expression = control_source.filter(|s| s.trim_start().starts_with('='));

    let mut out = serde_json::Map::new();
    out.insert("left_px".into(), json!(left_twips.map(twips_to_px)));
    out.insert("top_px".into(), json!(top_twips.map(twips_to_px)));
    out.insert("width_px".into(), json!(width_twips.map(twips_to_px)));
    out.insert("height_px".into(), json!(height_twips.map(twips_to_px)));
    out.insert(
        "tab_index".into(),
        named.get("TabIndex").cloned().unwrap_or(serde_json::Value::Null),
    );
    out.insert("tab_stop".into(), bool_default_true(named.get("TabStop")));
    out.insert("visible".into(), bool_default_true(named.get("Visible")));
    out.insert(
        "caption".into(),
        named.get("Caption").cloned().unwrap_or(serde_json::Value::Null),
    );
    out.insert("control_source".into(), json!(control_source));
    out.insert("expression".into(), json!(expression));
    for (src, dst) in [
        ("FontName", "font_name"),
        ("FontSize", "font_size"),
        ("BackColor", "back_color"),
        ("ForeColor", "fore_color"),
        ("RowSource", "row_source"),
        ("RowSourceType", "row_source_type"),
        ("SourceObject", "source_object"),
        ("LinkChildFields", "link_child_fields"),
        ("LinkMasterFields", "link_master_fields"),
        ("DefaultValue", "default_value"),
        ("Locked", "locked"),
        ("TextAlign", "text_align"),
    ] {
        if let Some(v) = named.get(src)
            && !v.is_null()
        {
            out.insert(dst.into(), v.clone());
        }
    }
    let enabled = bool_default_true(named.get("Enabled"));
    if !enabled.is_null() {
        out.insert("enabled".into(), enabled);
    }
    if named.get("FontBold").and_then(|v| v.as_bool()).unwrap_or(false)
        || json_as_f64(named.get("FontWeight")).is_some_and(|w| w >= 600.0)
    {
        out.insert("font_bold".into(), json!(true));
    }
    let events = extract_events_map(named);
    if !events.is_empty() {
        out.insert("events".into(), serde_json::Value::Object(events));
    }
    serde_json::Value::Object(out)
}

fn form_properties_to_json(fp: &jetdb::FormProperties) -> serde_json::Value {
    form_properties_to_json_with_raw(fp, true)
}

fn form_properties_to_json_with_raw(
    fp: &jetdb::FormProperties,
    include_raw_properties: bool,
) -> serde_json::Value {
    let (properties, named_properties) = encode_blob_properties(&fp.properties);
    let mut tab_entries: Vec<(i64, f64, f64, String)> = Vec::new();
    let controls: Vec<_> = fp
        .controls
        .iter()
        .map(|c| {
            let (props, named_props) = encode_blob_properties(&c.properties);
            let layout = extract_control_layout(&named_props);
            let tab_idx = named_props
                .get("TabIndex")
                .and_then(|v| v.as_i64())
                .unwrap_or(i64::MAX);
            let top = json_as_f64(named_props.get("Top")).unwrap_or(f64::MAX);
            let left = json_as_f64(named_props.get("Left")).unwrap_or(f64::MAX);
            tab_entries.push((tab_idx, top, left, c.name.clone()));
            let mut ctrl = json!({
                "name": c.name,
                "type": control_type_name(c.type_code),
                "type_code": c.type_code,
                "layout": layout,
                "named_properties": named_props,
            });
            if include_raw_properties {
                ctrl["properties"] = serde_json::Value::Array(props);
            }
            ctrl
        })
        .collect();
    tab_entries.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.total_cmp(&b.1))
            .then_with(|| a.2.total_cmp(&b.2))
    });
    let tab_order: Vec<String> = tab_entries.into_iter().map(|e| e.3).collect();
    let form_events = extract_events_map(&named_properties);
    let form_layout = json!({
        "width_px": json_as_f64(named_properties.get("Width")).map(twips_to_px),
        "caption": named_properties.get("Caption").cloned().unwrap_or(serde_json::Value::Null),
        "record_source": named_properties.get("RecordSource").cloned().unwrap_or(serde_json::Value::Null),
        "default_view": named_properties.get("DefaultView").cloned().unwrap_or(serde_json::Value::Null),
        "tab_order": tab_order,
        "events": form_events,
    });
    let mut form_json = json!({
        "name": fp.form_name,
        "object_type": format!("{:?}", fp.object_type),
        "layout": form_layout,
        "named_properties": named_properties,
        "controls": controls,
    });
    if include_raw_properties {
        form_json["properties"] = serde_json::Value::Array(properties);
    }
    form_json
}

/// Extract form or report properties and bound controls from an Access database.
pub fn jet_inspect_form(path: &Path, form_name: &str) -> Result<serde_json::Value, String> {
    let mut reader = open_jet(path)?;
    let fp = read_form_properties(&mut reader, form_name)
        .map_err(|error| format!("Failed to read form/report '{form_name}': {error}"))?;
    Ok(form_properties_to_json(&fp))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JetBundleMode {
    Metadata,
    Code,
    Full,
}

impl JetBundleMode {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "metadata" => Ok(Self::Metadata),
            "code" => Ok(Self::Code),
            "full" | "all" | "data" => Ok(Self::Full),
            other => Err(format!(
                "Invalid bundle mode '{other}': expected 'metadata', 'code', or 'full'"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Metadata => "metadata",
            Self::Code => "code",
            Self::Full => "full",
        }
    }
}

fn cell_to_json(cell: &CellValue) -> serde_json::Value {
    match cell {
        CellValue::Empty => serde_json::Value::Null,
        CellValue::Bool(b) => json!(b),
        CellValue::Number(n) => {
            if n.is_finite() && n.fract() == 0.0 && n.abs() < (1i64 << 53) as f64 {
                json!(*n as i64)
            } else {
                json!(n)
            }
        }
        CellValue::Text(s) => json!(s),
        other => json!(format!("{other:?}")),
    }
}

fn text_mentions_ident(haystack_lower: &str, needle: &str) -> bool {
    let needle_lower = needle.to_ascii_lowercase();
    if needle_lower.is_empty() {
        return false;
    }
    let mut start = 0usize;
    while let Some(pos) = haystack_lower[start..].find(&needle_lower) {
        let abs = start + pos;
        let before_ok = abs == 0
            || !haystack_lower[..abs]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_');
        let after = abs + needle_lower.len();
        let after_ok = after >= haystack_lower.len()
            || !haystack_lower[after..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '_');
        if before_ok && after_ok {
            return true;
        }
        start = abs + needle_lower.len();
    }
    false
}

fn collect_macro_targets(stmts: &[serde_json::Value], out: &mut std::collections::BTreeMap<&'static str, Vec<String>>) {
    for stmt in stmts {
        match stmt.get("type").and_then(serde_json::Value::as_str) {
            Some("action") => {
                let action = stmt.get("name").and_then(serde_json::Value::as_str).unwrap_or("");
                let args = stmt.get("arguments").and_then(serde_json::Value::as_object);
                let push_arg = |key: &'static str, arg_name: &str, map: &mut std::collections::BTreeMap<&'static str, Vec<String>>| {
                    if let Some(val) = args.and_then(|a| a.get(arg_name)).and_then(serde_json::Value::as_str)
                        && !val.is_empty()
                    {
                        let list = map.entry(key).or_default();
                        if !list.iter().any(|x| x == val) {
                            list.push(val.to_owned());
                        }
                    }
                };
                match action.to_ascii_lowercase().as_str() {
                    "openform" => push_arg("opens_forms", "FormName", out),
                    "openreport" => push_arg("opens_reports", "ReportName", out),
                    "openquery" => push_arg("opens_queries", "QueryName", out),
                    "opentable" => push_arg("opens_tables", "TableName", out),
                    "runmacro" => push_arg("runs_macros", "MacroName", out),
                    "runcode" => push_arg("runs_vba", "FunctionName", out),
                    _ => {}
                }
            }
            Some("conditional") => {
                if let Some(branches) = stmt.get("branches").and_then(serde_json::Value::as_array) {
                    for b in branches {
                        if let Some(sub) = b.get("statements").and_then(serde_json::Value::as_array) {
                            collect_macro_targets(sub, out);
                        }
                    }
                }
            }
            Some("group" | "sub_macro" | "data_block") => {
                if let Some(sub) = stmt.get("statements").and_then(serde_json::Value::as_array) {
                    collect_macro_targets(sub, out);
                }
            }
            _ => {}
        }
    }
}

fn decode_utf16le_as_cp932_tokens(s: &str) -> Vec<String> {
    let mut raw = Vec::with_capacity(s.len() * 2);
    for unit in s.encode_utf16() {
        raw.extend_from_slice(&unit.to_le_bytes());
    }
    let (decoded, _, _) = encoding_rs::SHIFT_JIS.decode(&raw);
    decoded
        .split('\0')
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// Repairs Access 97 macro arguments that jetdb decoded as UTF-16LE instead of
/// NUL-delimited CP932 (e.g., `"뾊骎龌\u{f58d}\u{3000}ⴀ10"` → `"漢字検索"`).
fn repair_cp932_mojibake_macro_statements(
    stmts: &mut [serde_json::Value],
    known_forms: &[String],
) {
    for stmt in stmts.iter_mut() {
        let Some(obj) = stmt.as_object_mut() else {
            continue;
        };
        let stmt_type = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match stmt_type {
            "action" => {
                let action_name = obj.get("name").and_then(|v| v.as_str()).unwrap_or("").to_owned();
                let target_key = match action_name.as_str() {
                    "OpenForm" => Some("FormName"),
                    "OpenReport" => Some("ReportName"),
                    "CloseWindow" => Some("ObjectName"),
                    _ => None,
                };
                if let Some(key) = target_key
                    && let Some(args) = obj.get_mut("arguments").and_then(|v| v.as_object_mut())
                    && let Some(raw_val) = args.get(key).and_then(|v| v.as_str()).map(str::to_owned)
                    && !known_forms.iter().any(|f| f.eq_ignore_ascii_case(&raw_val))
                {
                    let tokens = decode_utf16le_as_cp932_tokens(&raw_val);
                    if let Some(first) = tokens.first()
                        && let Some(matched) =
                            known_forms.iter().find(|f| f.eq_ignore_ascii_case(first))
                    {
                        args.insert(key.into(), json!(matched));
                        if action_name == "OpenForm" {
                            if let Some(view) = args.get("View").and_then(|v| v.as_str())
                                && !view.is_ascii()
                            {
                                let view_val = match tokens.get(1).map(String::as_str) {
                                    Some("0") => "Form",
                                    Some("1") => "Design",
                                    Some("2") => "Preview",
                                    Some("3") => "Datasheet",
                                    _ => "Form",
                                };
                                args.insert("View".into(), json!(view_val));
                            }
                            if let Some(dm) = args.get("DataMode").and_then(|v| v.as_str())
                                && !dm.is_ascii()
                            {
                                let dm_val = match tokens.get(2).map(String::as_str) {
                                    Some("0") => "Add",
                                    Some("1") => "Edit",
                                    Some("2") => "Read Only",
                                    Some("-1") => "-1",
                                    _ => "-1",
                                };
                                args.insert("DataMode".into(), json!(dm_val));
                            }
                        }
                    }
                }
            }
            "conditional" => {
                if let Some(branches) = obj.get_mut("branches").and_then(|v| v.as_array_mut()) {
                    for branch in branches {
                        if let Some(inner) =
                            branch.get_mut("statements").and_then(|v| v.as_array_mut())
                        {
                            repair_cp932_mojibake_macro_statements(inner, known_forms);
                        }
                    }
                }
            }
            "group" | "sub_macro" | "data_block" => {
                if let Some(inner) = obj.get_mut("statements").and_then(|v| v.as_array_mut()) {
                    repair_cp932_mojibake_macro_statements(inner, known_forms);
                }
            }
            _ => {}
        }
    }
}

fn build_jet_cross_references(
    tables: &[serde_json::Value],
    queries: &[serde_json::Value],
    forms: &[serde_json::Value],
    macros: &[serde_json::Value],
    vba_modules: &[serde_json::Value],
) -> serde_json::Value {
    let table_names: Vec<String> = tables
        .iter()
        .filter_map(|t| t.get("name").and_then(serde_json::Value::as_str).map(str::to_owned))
        .collect();
    let query_names: Vec<String> = queries
        .iter()
        .filter_map(|q| q.get("name").and_then(serde_json::Value::as_str).map(str::to_owned))
        .collect();
    let form_names: Vec<String> = forms
        .iter()
        .filter_map(|f| f.get("name").and_then(serde_json::Value::as_str).map(str::to_owned))
        .collect();

    let query_refs: Vec<serde_json::Value> = queries
        .iter()
        .filter_map(|q| {
            let name = q.get("name").and_then(serde_json::Value::as_str)?;
            let sql_lower = q
                .get("sql")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let tables_used: Vec<String> = table_names
                .iter()
                .filter(|t| text_mentions_ident(&sql_lower, t))
                .cloned()
                .collect();
            let queries_used: Vec<String> = query_names
                .iter()
                .filter(|qn| qn.as_str() != name && text_mentions_ident(&sql_lower, qn))
                .cloned()
                .collect();
            Some(json!({
                "name": name,
                "tables": tables_used,
                "queries": queries_used,
            }))
        })
        .collect();

    let form_refs: Vec<serde_json::Value> = forms
        .iter()
        .filter_map(|f| {
            let name = f.get("name").and_then(serde_json::Value::as_str)?;
            let record_source = f
                .get("named_properties")
                .and_then(|np| np.get("RecordSource"))
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            let mut events = serde_json::Map::new();
            if let Some(np) = f.get("named_properties").and_then(serde_json::Value::as_object) {
                for (k, v) in np {
                    if k.starts_with("On") || k.ends_with("Update") {
                        events.insert(format!("Form.{k}"), v.clone());
                    }
                }
            }
            let mut bound_controls = Vec::new();
            if let Some(ctrls) = f.get("controls").and_then(serde_json::Value::as_array) {
                for c in ctrls {
                    let cname = c.get("name").and_then(serde_json::Value::as_str).unwrap_or("");
                    if let Some(np) = c.get("named_properties").and_then(serde_json::Value::as_object) {
                        let cs = np.get("ControlSource").cloned();
                        let rs = np.get("RowSource").cloned();
                        if cs.is_some() || rs.is_some() {
                            bound_controls.push(json!({
                                "control": cname,
                                "control_source": cs,
                                "row_source": rs,
                            }));
                        }
                        for (k, v) in np {
                            if k.starts_with("On") || k.ends_with("Update") {
                                events.insert(format!("{cname}.{k}"), v.clone());
                            }
                        }
                    }
                }
            }
            let mut macro_targets = std::collections::BTreeMap::new();
            if let Some(ems) = f.get("embedded_macros").and_then(serde_json::Value::as_array) {
                for em in ems {
                    if let Some(stmts) = em.get("statements").and_then(serde_json::Value::as_array) {
                        collect_macro_targets(stmts, &mut macro_targets);
                    }
                }
            }
            Some(json!({
                "name": name,
                "record_source": record_source,
                "bound_controls": bound_controls,
                "events": events,
                "embedded_macro_targets": macro_targets,
            }))
        })
        .collect();

    let macro_refs: Vec<serde_json::Value> = macros
        .iter()
        .filter_map(|m| {
            let name = m.get("name").and_then(serde_json::Value::as_str)?;
            let mut targets = std::collections::BTreeMap::new();
            if let Some(stmts) = m.get("statements").and_then(serde_json::Value::as_array) {
                collect_macro_targets(stmts, &mut targets);
            }
            Some(json!({
                "name": name,
                "targets": targets,
            }))
        })
        .collect();

    let vba_refs: Vec<serde_json::Value> = vba_modules
        .iter()
        .filter_map(|m| {
            let name = m.get("name").and_then(serde_json::Value::as_str)?;
            let src_lower = m
                .get("source")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let tables_used: Vec<String> = table_names
                .iter()
                .filter(|t| text_mentions_ident(&src_lower, t))
                .cloned()
                .collect();
            let queries_used: Vec<String> = query_names
                .iter()
                .filter(|q| text_mentions_ident(&src_lower, q))
                .cloned()
                .collect();
            let forms_used: Vec<String> = form_names
                .iter()
                .filter(|f| text_mentions_ident(&src_lower, f))
                .cloned()
                .collect();
            Some(json!({
                "name": name,
                "tables": tables_used,
                "queries": queries_used,
                "forms": forms_used,
            }))
        })
        .collect();

    let mut dangling_references: Vec<serde_json::Value> = Vec::new();
    for f in forms {
        let Some(fname) = f.get("name").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Some(rs) = f
            .get("named_properties")
            .and_then(|np| np.get("RecordSource"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let rs_upper = rs.to_ascii_uppercase();
        if rs_upper.starts_with("SELECT ") || rs_upper.starts_with("PARAMETERS ") {
            continue;
        }
        let rs_unbracketed = rs.trim_start_matches('[').trim_end_matches(']');
        let matches_table = table_names
            .iter()
            .any(|t| t.eq_ignore_ascii_case(rs) || t.eq_ignore_ascii_case(rs_unbracketed));
        let matches_query = query_names
            .iter()
            .any(|q| q.eq_ignore_ascii_case(rs) || q.eq_ignore_ascii_case(rs_unbracketed));
        if !matches_table && !matches_query {
            dangling_references.push(json!({
                "object": fname,
                "object_type": f.get("object_type").cloned().unwrap_or(json!("Form")),
                "kind": "record_source",
                "target": rs,
            }));
        }
    }

    json!({
        "forms": form_refs,
        "queries": query_refs,
        "macros": macro_refs,
        "vba_modules": vba_refs,
        "dangling_references": dangling_references,
    })
}

/// Export a machine-readable reverse-engineering bundle from an Access database.
pub fn jet_export_bundle(
    path: &Path,
    mode: JetBundleMode,
    max_rows_per_table: usize,
) -> Result<serde_json::Value, String> {
    jet_export_bundle_with_password(path, mode, max_rows_per_table, None)
}

/// Export a machine-readable reverse-engineering bundle from a password-protected Access database.
pub fn jet_export_bundle_with_password(
    path: &Path,
    mode: JetBundleMode,
    max_rows_per_table: usize,
    password: Option<&str>,
) -> Result<serde_json::Value, String> {
    let mut reader = open_jet_with_password(path, password)?;
    let version = format!("{:?}", reader.header().version);
    let catalog = read_catalog(&mut reader).map_err(|error| error.to_string())?;
    let mut names = table_names(&mut reader).map_err(|error| error.to_string())?;
    if names.len() > MAX_TABLES {
        return Err("Access database has too many tables to inspect".into());
    }
    names.sort();

    let mut tables = Vec::with_capacity(names.len());
    for name in &names {
        let entry = find_table(&catalog, name).map_err(|error| error.to_string())?;
        let def = read_table_def(&mut reader, &entry.name, entry.table_page)
            .map_err(|error| error.to_string())?;
        let columns: Vec<_> = def
            .columns
            .iter()
            .map(|col| {
                let qtype = jet_type_to_qtype(col.col_type);
                json!({
                    "name": col.name,
                    "jet_type": format!("{:?}", col.col_type),
                    "sql_type": dataset_sql_type(qtype),
                    "size": col.col_size,
                    "auto_number": (col.flags & column_flags::AUTO_LONG) != 0,
                })
            })
            .collect();
        let indexes: Vec<_> = def
            .indexes
            .iter()
            .map(|idx| {
                let cols: Vec<_> = idx
                    .columns
                    .iter()
                    .filter_map(|c| {
                        def.columns
                            .iter()
                            .find(|col| col.col_num == c.col_num)
                            .map(|col| col.name.as_str())
                    })
                    .collect();
                json!({
                    "name": idx.name,
                    "columns": cols,
                    "primary_key": idx.index_type == 0x01,
                    "unique": (idx.flags & 0x01) != 0,
                    "index_type": idx.index_type,
                })
            })
            .collect();
        tables.push(json!({
            "name": def.name,
            "row_count": def.num_rows,
            "columns": columns,
            "indexes": indexes,
        }));
    }

    let relationships = read_relationships(&mut reader)
        .unwrap_or_default()
        .into_iter()
        .map(|rel| {
            json!({
                "name": rel.name,
                "from_table": rel.from_table,
                "to_table": rel.to_table,
                "columns": rel.columns.iter().map(|c| json!({
                    "from": c.from_column,
                    "to": c.to_column,
                })).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();

    let queries = read_queries(&mut reader)
        .unwrap_or_default()
        .into_iter()
        .map(|qdef| query_def_to_json(&qdef))
        .collect::<Vec<_>>();

    fn macro_statements_to_json(stmts: &[MacroStatement]) -> Vec<serde_json::Value> {
        stmts
            .iter()
            .map(|stmt| match stmt {
                MacroStatement::Action { name, arguments } => {
                    let args: serde_json::Map<String, serde_json::Value> = arguments
                        .iter()
                        .map(|a| (a.name.clone(), json!(a.value)))
                        .collect();
                    json!({
                        "type": "action",
                        "name": name,
                        "arguments": args,
                    })
                }
                MacroStatement::Comment(text) => json!({
                    "type": "comment",
                    "text": text,
                }),
                MacroStatement::Conditional { branches } => json!({
                    "type": "conditional",
                    "branches": branches.iter().map(|b| json!({
                        "condition": b.condition,
                        "statements": macro_statements_to_json(&b.statements),
                    })).collect::<Vec<_>>(),
                }),
                MacroStatement::Group { description, statements } => json!({
                    "type": "group",
                    "description": description,
                    "statements": macro_statements_to_json(statements),
                }),
                MacroStatement::SubMacro { name, statements } => json!({
                    "type": "sub_macro",
                    "name": name,
                    "statements": macro_statements_to_json(statements),
                }),
                MacroStatement::DataBlock { kind, data, statements } => {
                    let data_map: serde_json::Map<String, serde_json::Value> = data
                        .iter()
                        .map(|(k, v)| (k.clone(), json!(v)))
                        .collect();
                    json!({
                        "type": "data_block",
                        "kind": kind,
                        "data": data_map,
                        "statements": macro_statements_to_json(statements),
                    })
                }
                MacroStatement::Unknown(elem) => json!({
                    "type": "unknown",
                    "tag": elem.name,
                }),
                _ => json!({ "type": "unknown" }),
            })
            .collect()
    }

    fn macro_def_to_json(name: &str, def: &MacroDef) -> serde_json::Value {
        json!({
            "name": name,
            "statements": macro_statements_to_json(&def.statements),
        })
    }

    let form_entries = list_forms(&mut reader).unwrap_or_default();
    let known_forms: Vec<String> = form_entries.iter().map(|e| e.name.clone()).collect();
    let mut forms = Vec::with_capacity(form_entries.len());
    for entry in &form_entries {
        match read_form_properties_of_type(&mut reader, &entry.name, entry.object_type) {
            Ok(fp) => {
                let mut form_json = form_properties_to_json_with_raw(&fp, false);
                if mode != JetBundleMode::Metadata
                    && let Ok(embedded) =
                        read_embedded_macros_of_type(&mut reader, &entry.name, entry.object_type)
                    && !embedded.is_empty()
                {
                    let em_json: Vec<_> = embedded
                        .iter()
                        .map(|def| {
                            let label = match &def.source {
                                jetdb::MacroSource::Embedded { control, event, .. } => {
                                    match control.as_deref() {
                                        Some(ctrl) if !ctrl.is_empty() => {
                                            format!("{ctrl}.{event}")
                                        }
                                        _ => event.clone(),
                                    }
                                }
                                _ => "embedded".to_owned(),
                            };
                            let mut m = macro_def_to_json(&label, def);
                            if let Some(stmts) = m.get_mut("statements").and_then(|v| v.as_array_mut()) {
                                repair_cp932_mojibake_macro_statements(stmts, &known_forms);
                            }
                            m
                        })
                        .collect();
                    form_json["embedded_macros"] = serde_json::Value::Array(em_json);
                }
                forms.push(form_json);
            }
            Err(error) => forms.push(json!({
                "name": entry.name,
                "object_type": format!("{:?}", entry.object_type),
                "error": error.to_string(),
            })),
        }
    }

    let macro_entries = list_macros(&mut reader).unwrap_or_default();
    let mut macros = Vec::with_capacity(macro_entries.len());
    for entry in macro_entries {
        if mode == JetBundleMode::Metadata {
            macros.push(json!({ "name": entry.name }));
        } else {
            match read_macro(&mut reader, &entry.name) {
                Ok(def) => {
                    let mut m = macro_def_to_json(&entry.name, &def);
                    if let Some(stmts) = m.get_mut("statements").and_then(|v| v.as_array_mut()) {
                        repair_cp932_mojibake_macro_statements(stmts, &known_forms);
                    }
                    macros.push(m);
                }
                Err(error) => macros.push(json!({
                    "name": entry.name,
                    "error": error.to_string(),
                })),
            }
        }
    }

    let vba_modules = read_vba_project(&mut reader)
        .ok()
        .map(|proj| {
            proj.modules
                .into_iter()
                .map(|m| {
                    if mode == JetBundleMode::Metadata {
                        json!({
                            "name": m.name,
                            "module_type": format!("{:?}", m.module_type),
                        })
                    } else {
                        json!({
                            "name": m.name,
                            "module_type": format!("{:?}", m.module_type),
                            "source": m.source,
                        })
                    }
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let linked_tables = read_linked_tables(&mut reader, &catalog);
    let database_properties = read_database_properties(&mut reader);
    let cross_references = build_jet_cross_references(&tables, &queries, &forms, &macros, &vba_modules);

    let mut bundle = json!({
        "format": version,
        "mode": mode.as_str(),
        "database_properties": database_properties,
        "summary": {
            "tables": tables.len(),
            "linked_tables": linked_tables.len(),
            "relationships": relationships.len(),
            "queries": queries.len(),
            "forms": forms.len(),
            "macros": macros.len(),
            "vba_modules": vba_modules.len(),
        },
        "tables": tables,
        "linked_tables": linked_tables,
        "relationships": relationships,
        "queries": queries,
        "forms": forms,
        "macros": macros,
        "vba_modules": vba_modules,
        "cross_references": cross_references,
    });

    if mode == JetBundleMode::Full {
        let mut table_data = serde_json::Map::new();
        let row_limit = max_rows_per_table.clamp(1, 1_000);
        let mut remaining_cells = 100_000usize;
        let mut remaining_text = 8 * 1024 * 1024usize;
        for name in &names {
            let mut col_names = Vec::new();
            let mut rows_out = Vec::new();
            let mut total_rows = 0usize;
            let mut truncated = false;
            let visit_res = scan_jet_table_from_reader(&mut reader, name, &[], false, |columns, row| {
                if col_names.is_empty() {
                    col_names = columns.iter().map(|c| c.name.clone()).collect();
                }
                if let Some(row) = row {
                    total_rows += 1;
                    if rows_out.len() >= row_limit
                        || remaining_cells < row.len()
                    {
                        truncated = true;
                        return Ok(());
                    }
                    if charge_dataset_text(&row, &mut remaining_text).is_err()
                    {
                        truncated = true;
                        return Ok(());
                    }
                    remaining_cells -= row.len();
                    rows_out.push(serde_json::Value::Array(
                        row.iter().map(cell_to_json).collect(),
                    ));
                }
                Ok(())
            });
            match visit_res {
                Ok(_) => {
                    table_data.insert(
                        name.clone(),
                        json!({
                            "columns": col_names,
                            "rows": rows_out,
                            "total_rows": total_rows,
                            "truncated": truncated,
                        }),
                    );
                }
                Err(error) => {
                    table_data.insert(
                        name.clone(),
                        json!({
                            "error": error,
                        }),
                    );
                }
            }
        }
        bundle["table_data"] = serde_json::Value::Object(table_data);
    }

    Ok(bundle)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod desktop_exports {
    use super::*;

/// Materialize user tables from an Access (.mdb / .accdb) database into a standalone SQLite file via Turso.
pub fn jet_export_sqlite(
    input_path: &Path,
    output_path: &Path,
    tables_filter: Option<&[String]>,
    overwrite: bool,
) -> Result<serde_json::Value, String> {
    jet_export_sqlite_with_password(input_path, output_path, tables_filter, overwrite, None)
}

fn jet_source_hash(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut input = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut hash = Sha256::new();
    std::io::copy(&mut input, &mut hash).map_err(|error| error.to_string())?;
    Ok(format!("{:x}", hash.finalize()))
}

/// Materialize user tables from a password-protected Access (.mdb / .accdb) database into SQLite.
pub fn jet_export_sqlite_with_password(
    input_path: &Path,
    output_path: &Path,
    tables_filter: Option<&[String]>,
    overwrite: bool,
    password: Option<&str>,
) -> Result<serde_json::Value, String> {
    use std::num::NonZeroUsize;
    use std::sync::Arc;
    use turso_core::{Database, PlatformIO, SqliteDialect};

    if std::fs::canonicalize(output_path).ok().is_some_and(|output|
        std::fs::canonicalize(input_path).is_ok_and(|input| input == output)
    ) {
        return Err("SQLite destination must differ from the Access source".into());
    }
    if output_path.exists() && !overwrite {
        return Err(format!(
            "Output SQLite file already exists: {}",
            output_path.display()
        ));
    }
    let source_sha256 = jet_source_hash(input_path)?;
    let mut reader = open_jet_with_password(input_path, password)?;
    let available = jet_tables_from_reader(&mut reader)?;
    let target_tables: Vec<String> = match tables_filter {
        Some(filter) => {
            if filter.is_empty() {
                return Err("tables filter must not be empty".into());
            }
            for name in filter {
                if !available.iter().any(|t| t == name) {
                    return Err(format!("Access table does not exist: {name}"));
                }
            }
            filter.to_vec()
        }
        None => available.clone(),
    };

    let parent = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or("Invalid output SQLite path")?;
    let temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    let temp_str = temp
        .path()
        .to_str()
        .ok_or("Temporary SQLite path is not valid UTF-8")?
        .to_owned();

    let io = Arc::new(PlatformIO::new().map_err(|e| e.to_string())?);
    let database =
        Database::open_file(io, &temp_str, Arc::new(SqliteDialect)).map_err(|e| e.to_string())?;
    let connection = database.connect().map_err(|e| e.to_string())?;
    let execute = |sql: &str| {
        connection
            .prepare(sql)
            .and_then(|mut stmt| stmt.run_ignore_rows())
            .map_err(|e| e.to_string())
    };

    let catalog_opt = read_catalog(&mut reader).ok();
    let relationships = read_relationships(&mut reader).unwrap_or_default();
    let unresolved_links = catalog_opt.as_ref().map(|catalog| {
        read_linked_tables(&mut reader, catalog).into_iter().map(|link| {
            json!({ "name": link["name"], "kind": link["kind"], "foreign_name": link["foreign_name"] })
        }).collect::<Vec<_>>()
    });

    let mut exported = Vec::with_capacity(target_tables.len());
    let mut total_rows = 0usize;
    let mut total_skipped_rows = 0usize;
    let mut indexes_created = Vec::new();
    let mut skipped_indexes = Vec::new();

    for table_name in &target_tables {
        let identifier = super::sqlite_source::sql_identifier(table_name);
        let table_def_opt = catalog_opt.as_ref().and_then(|catalog| {
            let entry = find_table(catalog, table_name).ok()?;
            read_table_def(&mut reader, &entry.name, entry.table_page).ok()
        });

        let mut stmt_insert: Option<turso_core::Statement> = None;
        let mut row_count = 0usize;
        let mut batch_count = 0usize;

        execute("BEGIN")?;
        let res = scan_jet_table_from_reader(&mut reader, table_name, &[], false, |columns, row| {
            if let Some(row) = row {
                let stmt = stmt_insert
                    .as_mut()
                    .ok_or("Missing Access table schema")?;
                for (index, value) in row.into_iter().enumerate() {
                    let sql_val = super::sqlite_source::dataset_value(value, columns[index].ty)?;
                    stmt.bind_at(NonZeroUsize::new(index + 1).unwrap(), sql_val)
                        .map_err(|e| e.to_string())?;
                }
                stmt.run_ignore_rows()
                    .and_then(|_| stmt.reset())
                    .map_err(|e| e.to_string())?;
                row_count += 1;
                batch_count += 1;
                if batch_count >= 4096 {
                    execute("COMMIT")?;
                    execute("BEGIN")?;
                    batch_count = 0;
                }
            } else {
                let pk_cols: Vec<String> = table_def_opt
                    .as_ref()
                    .and_then(|def| def.indexes.iter().find(|idx| idx.index_type == 0x01))
                    .map(|idx| {
                        idx.columns
                            .iter()
                            .filter_map(|c| {
                                table_def_opt.as_ref().and_then(|def| {
                                    def.columns
                                        .iter()
                                        .find(|col| col.col_num == c.col_num)
                                        .map(|col| col.name.clone())
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();

                let auto_col_name: Option<String> = table_def_opt.as_ref().and_then(|def| {
                    if pk_cols.len() == 1 {
                        let pk_name = &pk_cols[0];
                        def.columns
                            .iter()
                            .find(|c| {
                                &c.name == pk_name && (c.flags & column_flags::AUTO_LONG) != 0
                            })
                            .map(|c| c.name.clone())
                    } else if pk_cols.is_empty() {
                        def.columns
                            .iter()
                            .find(|c| (c.flags & column_flags::AUTO_LONG) != 0)
                            .map(|c| c.name.clone())
                    } else {
                        None
                    }
                });

                let mut col_defs: Vec<String> = columns
                    .iter()
                    .map(|col| {
                        let col_ident = super::sqlite_source::sql_identifier(&col.name);
                        if auto_col_name.as_deref() == Some(col.name.as_str()) {
                            format!("{col_ident} INTEGER PRIMARY KEY")
                        } else {
                            format!("{col_ident} {}", dataset_sql_type(col.ty))
                        }
                    })
                    .collect();

                if auto_col_name.is_none() && !pk_cols.is_empty() {
                    let pk_list: Vec<String> = pk_cols
                        .iter()
                        .map(|c| super::sqlite_source::sql_identifier(c))
                        .collect();
                    col_defs.push(format!("PRIMARY KEY ({})", pk_list.join(", ")));
                }

                for rel in &relationships {
                    if &rel.from_table == table_name
                        && target_tables.iter().any(|t| t == &rel.to_table)
                        && !rel.columns.is_empty()
                    {
                        let from_cols: Vec<String> = rel
                            .columns
                            .iter()
                            .map(|c| super::sqlite_source::sql_identifier(&c.from_column))
                            .collect();
                        let to_cols: Vec<String> = rel
                            .columns
                            .iter()
                            .map(|c| super::sqlite_source::sql_identifier(&c.to_column))
                            .collect();
                        let to_ident = super::sqlite_source::sql_identifier(&rel.to_table);
                        col_defs.push(format!(
                            "FOREIGN KEY ({}) REFERENCES {to_ident} ({})",
                            from_cols.join(", "),
                            to_cols.join(", ")
                        ));
                    }
                }

                execute(&format!("CREATE TABLE {identifier} ({})", col_defs.join(", ")))?;
                let placeholders = vec!["?"; columns.len()].join(", ");
                let stmt = connection
                    .prepare(format!("INSERT INTO {identifier} VALUES ({placeholders})"))
                    .map_err(|e| e.to_string())?;
                stmt_insert = Some(stmt);
            }
            Ok(())
        });
        let skipped_rows = match res {
            Ok(skipped) => skipped,
            Err(error) => {
                let _ = execute("ROLLBACK");
                return Err(error);
            }
        };
        execute("COMMIT")?;
        total_skipped_rows += skipped_rows;

        if let Some(def) = &table_def_opt {
            for idx in &def.indexes {
                if idx.index_type != 0x00 || idx.columns.is_empty() {
                    continue;
                }
                let cols: Vec<String> = idx
                    .columns
                    .iter()
                    .filter_map(|c| {
                        def.columns
                            .iter()
                            .find(|col| col.col_num == c.col_num)
                            .map(|col| {
                                let col_ident = super::sqlite_source::sql_identifier(&col.name);
                                match c.order {
                                    jetdb::IndexColumnOrder::Descending => {
                                        format!("{col_ident} DESC")
                                    }
                                    jetdb::IndexColumnOrder::Ascending => col_ident,
                                }
                            })
                    })
                    .collect();
                if cols.is_empty() {
                    continue;
                }
                let unique = if (idx.flags & 0x01) != 0 {
                    "UNIQUE "
                } else {
                    ""
                };
                let idx_name = format!("{}_{}", table_name, idx.name);
                let idx_ident = super::sqlite_source::sql_identifier(&idx_name);
                let create_idx = format!(
                    "CREATE {unique}INDEX IF NOT EXISTS {idx_ident} ON {identifier} ({})",
                    cols.join(", ")
                );
                match execute(&create_idx) {
                    Ok(()) => indexes_created.push(idx_name),
                    Err(error) => skipped_indexes.push(json!({
                        "table": table_name,
                        "name": idx.name,
                        "error": error,
                    })),
                }
            }
        }

        total_rows += row_count;
        exported.push(json!({
            "name": table_name,
            "rows": row_count,
            "skipped_rows": skipped_rows,
            "catalog_rows": table_def_opt.as_ref().map(|def| def.num_rows),
            "attachment_columns": table_def_opt.as_ref().map(|def| def.columns.iter()
                .filter(|column| matches!(column.col_type, ColumnType::Binary | ColumnType::Ole | ColumnType::ComplexType))
                .map(|column| &column.name).collect::<Vec<_>>()),
        }));
    }

    let mut views = Vec::new();
    let mut skipped_views = Vec::new();
    if let Ok(queries) = read_queries(&mut reader) {
        let mut pending: Vec<(String, String)> = Vec::new();
        for qdef in queries {
            if !matches!(qdef.query_type, jetdb::QueryType::Select) {
                continue;
            }
            let raw_sql = query_to_sql(&qdef);
            let (params, body) = parse_jet_parameters(&raw_sql);
            let form_params = extract_form_control_params(body);
            if !params.is_empty() || !form_params.is_empty() {
                skipped_views.push(json!({
                    "name": qdef.name,
                    "error": "Parameterized query cannot be materialized as a SQLite VIEW; use sqlite_parameterized_sql from app_get_jet_schema / app_export_jet_bundle",
                }));
                continue;
            }
            let sqlite_sql = jet_sql_to_sqlite(&raw_sql);
            let trimmed = sqlite_sql.trim().trim_end_matches(';').trim();
            if trimmed.is_empty() {
                continue;
            }
            let view_ident = super::sqlite_source::sql_identifier(&qdef.name);
            let create_sql = format!("CREATE VIEW IF NOT EXISTS {view_ident} AS {trimmed}");
            pending.push((qdef.name, create_sql));
        }

        while !pending.is_empty() {
            let mut next_pending = Vec::new();
            let mut last_errors = Vec::new();
            let prev_len = pending.len();
            for (name, create_sql) in pending {
                match execute(&create_sql) {
                    Ok(()) => views.push(name),
                    Err(error) => {
                        next_pending.push((name.clone(), create_sql));
                        last_errors.push((name, error));
                    }
                }
            }
            if next_pending.len() == prev_len {
                for (name, error) in last_errors {
                    skipped_views.push(json!({
                        "name": name,
                        "error": error,
                    }));
                }
                break;
            }
            pending = next_pending;
        }
    }

    execute("PRAGMA wal_checkpoint(TRUNCATE)")?;
    drop(connection);
    drop(database);

    let wal_sidecar = format!("{temp_str}-wal");
    let _ = std::fs::remove_file(&wal_sidecar);
    if jet_source_hash(input_path)? != source_sha256 {
        return Err("Access source changed during extraction".into());
    }
    if overwrite {
        temp.persist(output_path).map_err(|error| error.error.to_string())?;
    } else {
        temp.persist_noclobber(output_path).map_err(|error| error.error.to_string())?;
    }

    Ok(json!({
        "output": output_path.display().to_string(),
        "tables": exported,
        "indexes": indexes_created,
        "skipped_indexes": skipped_indexes,
        "views": views,
        "skipped_views": skipped_views,
        "total_rows": total_rows,
        "source_sha256": source_sha256,
        "total_skipped_rows": total_skipped_rows,
        "row_scan_status": if total_skipped_rows == 0 { "no_reported_skips" } else { "partial" },
        "unselected_tables": available.iter().filter(|name| !target_tables.contains(name)).collect::<Vec<_>>(),
        "unresolved_links": unresolved_links,
    }))
}

// Compare typed source values before the workbook projection can round or replace them.
fn audit_jet_value(value: Value) -> Option<serde_json::Value> {
    match value {
        Value::Binary(_) => None, // Verified separately when attachments are extracted.
        Value::Bool(value) => Some(json!(i64::from(value))),
        Value::Float(value) if !value.is_finite() => None,
        Value::Double(value) | Value::Timestamp(value) if !value.is_finite() => None,
        value => Some(jet_value_to_json(value)),
    }
}

fn audit_values_equal(source: &serde_json::Value, output: &serde_json::Value) -> bool {
    if source == output {
        return true;
    }
    // SQLite may store an integral REAL as INTEGER. Do not round a large
    // source integer or coerce text into a number to produce a match.
    let integer_matches = |integer: &serde_json::Value, real: &serde_json::Value| {
        integer.as_i64().zip(real.as_f64()).is_some_and(|(i, f)| {
            real.is_f64() && f.fract() == 0.0 && f >= i64::MIN as f64
                && f < -(i64::MIN as f64) && f as i64 == i
        })
    };
    integer_matches(source, output) || integer_matches(output, source)
}

fn audit_jet_table_values(
    reader: &mut PageReader,
    catalog: &[jetdb::CatalogEntry],
    def: &jetdb::TableDef,
    sqlite_path: &Path,
    sqlite_table: &str,
) -> Result<serde_json::Value, String> {
    use super::sqlite_source::{sql_identifier, sqlite_columns, sqlite_query};
    use std::collections::HashMap;

    let output_columns = sqlite_columns(sqlite_path, sqlite_table)?;
    let columns: Vec<_> = def.columns.iter().map(|column| {
        output_columns.iter().filter_map(|output| output["name"].as_str())
            .find(|name| name.eq_ignore_ascii_case(&column.name))
            .map(sql_identifier)
            .ok_or_else(|| format!("SQLite column missing: {}", column.name))
    }).collect::<Result<_, _>>()?;
    let (keys, key_source) = if let Some(primary) = def.indexes.iter().find(|idx| idx.index_type == 0x01) {
        let keys = primary.columns.iter().map(|key| {
            def.columns.iter().position(|column| column.col_num == key.col_num)
        }).collect::<Option<Vec<_>>>().filter(|keys| !keys.is_empty()).ok_or("Invalid Access primary key")?;
        (keys, "primary_key")
    } else if let Some(index) = def.columns.iter().position(|column| {
        (column.flags & column_flags::AUTO_LONG) != 0 && output_columns.iter().any(|output| {
            output["name"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(&column.name))
                && output["primary_key_position"] == 1
        }) && output_columns.iter().filter(|output| !output["primary_key_position"].is_null()).count() == 1
    }) {
        // The exporter promotes an Access AutoNumber to SQLite's primary key.
        (vec![index], "autonumber")
    } else {
        return Ok(json!({ "status": "unverified", "reason": "no_source_primary_key" }));
    };
    let output = sqlite_query(sqlite_path, &format!("SELECT {} FROM {}", columns.join(", "), sql_identifier(sqlite_table)),
        &[], 100_000, 16 * 1024 * 1024)?;
    if output.truncated {
        return Ok(json!({ "status": "unverified", "reason": "comparison_limit" }));
    }
    let row_key = |values: Vec<&serde_json::Value>| -> Result<String, String> {
        if values.iter().any(|value| value.is_null()) {
            return Err("Primary key contains NULL".into());
        }
        let values: Vec<_> = values.into_iter().map(|value| {
            match value.as_f64().filter(|value| value.fract() == 0.0
                && *value >= i64::MIN as f64 && *value < -(i64::MIN as f64)) {
                Some(real) if value.is_f64() => json!(real as i64),
                _ => value.clone(),
            }
        }).collect();
        serde_json::to_string(&values).map_err(|error| error.to_string())
    };
    let mut remaining = HashMap::with_capacity(output.rows.len());
    for row in output.rows {
        if remaining.insert(row_key(keys.iter().map(|&index| &row[index]).collect())?, row).is_some() {
            return Err("Duplicate SQLite primary key".into());
        }
    }

    let calculated = calculated_column_types_in(catalog, def);
    let mut rows = TableRows::new(def, &calculated);
    let mut compared_rows = 0usize;
    let mut missing_rows = 0usize;
    let mut different_rows = 0usize;
    let mut unverified_cells = 0usize;
    let mut scanned_rows = 0usize;
    let mut differences = Vec::new();
    while let Some(row) = rows.next_row(reader).map_err(|error| error.to_string())? {
        scanned_rows += 1;
        if scanned_rows.saturating_mul(def.columns.len()) > 100_000 {
            return Ok(json!({ "status": "unverified", "reason": "comparison_limit" }));
        }
        if row.values.len() != def.columns.len() {
            return Err("Access row differs from the declared column count".into());
        }
        let values: Vec<_> = row.values.into_iter().zip(&def.columns).map(|(value, column)| {
            if matches!(column.col_type, ColumnType::ComplexType | ColumnType::Unknown(_)) {
                None
            } else {
                audit_jet_value(value)
            }
        }).collect();
        let key_values = keys.iter().map(|&index| values[index].as_ref()).collect::<Option<Vec<_>>>();
        let Some(key_values) = key_values else {
            return Ok(json!({ "status": "unverified", "reason": "unsupported_primary_key" }));
        };
        let key_row = row_key(key_values)?;
        let Some(sqlite_row) = remaining.remove(&key_row) else {
            missing_rows += 1;
            continue;
        };
        compared_rows += 1;
        let mut changed = false;
        for (index, (source, output)) in values.iter().zip(&sqlite_row).enumerate() {
            if let Some(source) = source {
                if !audit_values_equal(source, output) {
                    changed = true;
                    if differences.len() < 20 {
                        differences.push(json!({ "source_row": scanned_rows, "column": def.columns[index].name }));
                    }
                }
            } else {
                unverified_cells += 1;
            }
        }
        different_rows += usize::from(changed);
    }
    let skipped = rows.skipped_rows();
    let status = if missing_rows > 0 || different_rows > 0 || !remaining.is_empty() {
        "different"
    } else if skipped > 0 || unverified_cells > 0 {
        "unverified"
    } else {
        "matched"
    };
    Ok(json!({
        "status": status, "key_source": key_source, "compared_rows": compared_rows, "missing_rows": missing_rows,
        "extra_rows": remaining.len(), "different_rows": different_rows, "skipped_rows": skipped,
        "unverified_cells": unverified_cells, "difference_examples": differences,
    }))
}

/// Verify an exported SQLite database against its source Access (`.mdb`/`.accdb`) database:
/// checks table presence, exact row counts, primary-key uniqueness, foreign-key integrity, and view execution.
pub fn jet_verify_sqlite(
    jet_path: &Path,
    sqlite_path: &Path,
) -> Result<serde_json::Value, String> {
    jet_verify_sqlite_with_password(jet_path, sqlite_path, None, None)
}

pub fn jet_verify_sqlite_with_password(
    jet_path: &Path,
    sqlite_path: &Path,
    tables_filter: Option<&[String]>,
    password: Option<&str>,
) -> Result<serde_json::Value, String> {
    let source_sha256 = jet_source_hash(jet_path)?;
    let mut jet_table_list = jet_tables_with_password(jet_path, password)?;
    if let Some(filter) = tables_filter {
        if filter.iter().any(|name| !jet_table_list.contains(name)) {
            return Err("A selected Access table no longer exists".into());
        }
        jet_table_list.retain(|name| filter.contains(name));
    }
    let sqlite_table_list = super::sqlite_source::sqlite_tables(sqlite_path)?;

    let mut missing_tables = Vec::new();
    let mut table_checks = Vec::with_capacity(jet_table_list.len());
    let mut pk_violations = Vec::new();
    let mut all_rows_match = true;
    let mut value_checks = Vec::new();

    let mut jet_reader = open_jet_with_password(jet_path, password)?;
    let catalog = read_catalog(&mut jet_reader).ok();

    for table_name in &jet_table_list {
        let mut jet_rows = 0usize;
        let skipped_rows = scan_jet_table(jet_path, table_name, &[], false, password, |_, row| {
            if row.is_some() {
                jet_rows += 1;
            }
            Ok(())
        })?;

        let Some(sqlite_table_name) = sqlite_table_list
            .iter()
            .find(|t| t.eq_ignore_ascii_case(table_name))
        else {
            all_rows_match = false;
            missing_tables.push(table_name.clone());
            table_checks.push(json!({
                "table": table_name,
                "jet_rows": jet_rows,
                "skipped_rows": skipped_rows,
                "sqlite_rows": serde_json::Value::Null,
                "match": false,
            }));
            continue;
        };

        let ident = super::sqlite_source::sql_identifier(sqlite_table_name);
        let count_res = super::sqlite_source::sqlite_query(
            sqlite_path,
            &format!("SELECT COUNT(*) FROM {ident}"),
            &[],
            1,
            4096,
        )?;
        let sqlite_rows = count_res
            .rows
            .first()
            .and_then(|r| r.first())
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;

        let matched = jet_rows == sqlite_rows && skipped_rows == 0;
        let value_check = (|| {
            let catalog = catalog.as_ref().ok_or("Cannot read Access catalog")?;
            let entry = find_table(catalog, table_name).map_err(|error| error.to_string())?;
            let def = read_table_def(&mut jet_reader, &entry.name, entry.table_page).map_err(|error| error.to_string())?;
            audit_jet_table_values(&mut jet_reader, catalog, &def, sqlite_path, sqlite_table_name)
        })().unwrap_or_else(|error| json!({ "status": "unverified", "reason": error }));
        value_checks.push(json!({ "table": table_name, "values": value_check }));
        if !matched {
            all_rows_match = false;
        }
        table_checks.push(json!({
            "table": table_name,
            "jet_rows": jet_rows,
            "sqlite_rows": sqlite_rows,
            "skipped_rows": skipped_rows,
            "match": matched,
        }));

        if let Some(cat) = &catalog
            && let Ok(entry) = find_table(cat, table_name)
            && let Ok(def) = read_table_def(&mut jet_reader, &entry.name, entry.table_page)
            && let Some(pk_idx) = def.indexes.iter().find(|idx| idx.index_type == 0x01)
        {
            let pk_cols: Vec<String> = pk_idx
                .columns
                .iter()
                .filter_map(|c| {
                    def.columns
                        .iter()
                        .find(|col| col.col_num == c.col_num)
                        .map(|col| super::sqlite_source::sql_identifier(&col.name))
                })
                .collect();
            if !pk_cols.is_empty() {
                let group_list = pk_cols.join(", ");
                let dup_sql = format!(
                    "SELECT COUNT(*) FROM (SELECT 1 FROM {ident} GROUP BY {group_list} HAVING COUNT(*) > 1)"
                );
                if let Ok(dup_res) =
                    super::sqlite_source::sqlite_query(sqlite_path, &dup_sql, &[], 1, 4096)
                {
                    let dup_count = dup_res
                        .rows
                        .first()
                        .and_then(|r| r.first())
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    if dup_count > 0 {
                        pk_violations.push(json!({
                            "table": table_name,
                            "duplicate_keys": dup_count,
                        }));
                    }
                }
            }
        }
    }

    let fk_res = super::sqlite_source::sqlite_query(
        sqlite_path,
        "PRAGMA foreign_key_check",
        &[],
        100,
        64 * 1024,
    );
    let fk_checked = fk_res.as_ref().is_ok_and(|result| !result.truncated);
    let fk_violations: Vec<serde_json::Value> = match fk_res {
        Ok(res) => res
            .rows
            .into_iter()
            .map(|r| {
                json!({
                    "table": r.first().cloned().unwrap_or(serde_json::Value::Null),
                    "rowid": r.get(1).cloned().unwrap_or(serde_json::Value::Null),
                    "parent": r.get(2).cloned().unwrap_or(serde_json::Value::Null),
                    "fkid": r.get(3).cloned().unwrap_or(serde_json::Value::Null),
                })
            })
            .collect(),
        Err(_) => Vec::new(),
    };

    let mut view_checks = Vec::new();
    let mut views_ok = true;
    let mut views_checked = false;
    if let Ok(views_res) = super::sqlite_source::sqlite_query(
        sqlite_path,
        "SELECT name FROM sqlite_master WHERE type = 'view' ORDER BY name",
        &[],
        256,
        64 * 1024,
    ) {
        views_checked = !views_res.truncated;
        for row in views_res.rows {
            if let Some(name) = row.first().and_then(|v| v.as_str()) {
                let v_ident = super::sqlite_source::sql_identifier(name);
                match super::sqlite_source::sqlite_query(
                    sqlite_path,
                    &format!("SELECT * FROM {v_ident} LIMIT 1"),
                    &[],
                    1,
                    16 * 1024,
                ) {
                    Ok(_) => view_checks.push(json!({ "name": name, "ok": true })),
                    Err(err) => {
                        views_ok = false;
                        view_checks.push(json!({ "name": name, "ok": false, "error": err }));
                    }
                }
            }
        }
    }

    let ok = all_rows_match
        && missing_tables.is_empty()
        && pk_violations.is_empty()
        && fk_violations.is_empty()
        && views_ok
        && value_checks.iter().all(|check| check["values"]["status"] != "different");
    if jet_source_hash(jet_path)? != source_sha256 {
        return Err("Access source changed during verification".into());
    }
    let value_status = if !ok {
        "different"
    } else if value_checks.iter().any(|check| check["values"]["status"] != "matched") {
        "unverified"
    } else {
        "matched"
    };

    Ok(json!({
        "ok": ok,
        "source_sha256": source_sha256,
        "value_status": value_status,
        "value_checks": value_checks,
        "tables": table_checks,
        "missing_tables": missing_tables,
        "pk_violations": pk_violations,
        "fk_violations": fk_violations,
        "foreign_keys_checked": fk_checked,
        "views_checked": views_checked,
        "views": view_checks,
    }))
}

fn sanitize_fs_component(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
            out.push(ch);
        } else if !ch.is_control() && !matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches(|c| c == '.' || c == ' ');
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn sniff_binary_ext(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"%PDF-") {
        "pdf"
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        "jpg"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "gif"
    } else if bytes.starts_with(b"BM") {
        "bmp"
    } else if bytes.starts_with(b"PK\x03\x04") {
        "zip"
    } else {
        "bin"
    }
}

/// Unwrap common image/PDF payloads inside an Access OLE 1.0 wrapper (`0x15 0x1C`).
pub(super) fn unwrap_ole_payload(bytes: &[u8]) -> Option<(&'static str, &[u8])> {
    if bytes.len() <= 20 || bytes[0] != 0x15 || bytes[1] != 0x1C {
        return None;
    }
    let search_end = bytes.len().min(512);
    let prefix = &bytes[..search_end];
    if let Some(pos) = prefix.windows(2).position(|w| w == b"BM")
        && pos >= 20
        && bytes.len() - pos >= 54
    {
        let bf_size = u32::from_le_bytes([
            bytes[pos + 2],
            bytes[pos + 3],
            bytes[pos + 4],
            bytes[pos + 5],
        ]) as usize;
        if bf_size >= 54 && bf_size <= bytes.len() - pos {
            return Some(("bmp", &bytes[pos..pos + bf_size]));
        }
    }
    for (magic, ext) in [
        (&b"\x89PNG\r\n\x1a\n"[..], "png"),
        (&b"\xff\xd8\xff"[..], "jpg"),
        (&b"GIF87a"[..], "gif"),
        (&b"GIF89a"[..], "gif"),
        (&b"%PDF-"[..], "pdf"),
    ] {
        if let Some(pos) = prefix.windows(magic.len()).position(|w| w == magic)
            && pos >= 20
        {
            return Some((ext, &bytes[pos..]));
        }
    }
    None
}

/// Export Access Attachment (`ComplexType`) and `Binary`/`Ole` column payloads to `output_dir`
/// along with a `manifest.json` mapping table/row/column to exported file paths.
pub fn jet_export_attachments(
    jet_path: &Path,
    output_dir: &Path,
    tables_filter: Option<&[String]>,
    overwrite: bool,
) -> Result<serde_json::Value, String> {
    let available = jet_tables(jet_path)?;
    let target_tables: Vec<String> = match tables_filter {
        Some(filter) => {
            if filter.is_empty() {
                return Err("tables filter must not be empty".into());
            }
            for name in filter {
                if !available.iter().any(|t| t == name) {
                    return Err(format!("Access table does not exist: {name}"));
                }
            }
            filter.to_vec()
        }
        None => available,
    };

    std::fs::create_dir_all(output_dir).map_err(|e| e.to_string())?;
    let mut reader = open_jet(jet_path)?;
    let catalog = read_catalog(&mut reader).map_err(|e| e.to_string())?;

    let mut exported_files = Vec::new();
    let mut total_bytes = 0usize;

    for table_name in &target_tables {
        let entry = find_table(&catalog, table_name).map_err(|e| e.to_string())?;
        let table_def =
            read_table_def(&mut reader, &entry.name, entry.table_page).map_err(|e| e.to_string())?;

        let blob_indices: Vec<usize> = table_def
            .columns
            .iter()
            .enumerate()
            .filter_map(|(idx, col)| {
                matches!(
                    col.col_type,
                    ColumnType::ComplexType | ColumnType::Binary | ColumnType::Ole
                )
                .then_some(idx)
            })
            .collect();
        if blob_indices.is_empty() {
            continue;
        }

        let complex_cols: Vec<(usize, Option<ComplexColumn>)> = blob_indices
            .iter()
            .map(|&idx| {
                let col = &table_def.columns[idx];
                let cc = if col.col_type == ColumnType::ComplexType {
                    read_complex_column(&mut reader, &catalog, &table_def, col)
                        .ok()
                        .flatten()
                } else {
                    None
                };
                (idx, cc)
            })
            .collect();

        let table_dir_name = sanitize_fs_component(table_name, "table");
        let table_dir = output_dir.join(&table_dir_name);
        let calculated = calculated_column_types_in(&catalog, &table_def);
        let mut rows = TableRows::new(&table_def, &calculated);
        let mut row_num = 0usize;

        while let Some(row) = rows.next_row(&mut reader).map_err(|e| e.to_string())? {
            row_num += 1;
            if row_num > MAX_ROWS {
                break;
            }
            for (col_idx, cc_opt) in &complex_cols {
                let col = &table_def.columns[*col_idx];
                let col_part = sanitize_fs_component(&col.name, "col");
                let Some(val) = row.values.get(*col_idx) else {
                    continue;
                };
                if let (Some(cc), Value::Long(complex_id)) = (cc_opt, val) {
                    if let Ok(ComplexValues::Attachment(atts)) = cc.values(&mut reader, *complex_id) {
                        for (att_idx, att) in atts.into_iter().enumerate() {
                            let Value::Binary(bytes) = att.data else {
                                continue;
                            };
                            let raw_name = match att.name {
                                Value::Text(s) => s,
                                _ => format!("attachment_{}", att_idx + 1),
                            };
                            let safe_name = sanitize_fs_component(&raw_name, "attachment.bin");
                            let file_name = format!("row{row_num}_{col_part}_{safe_name}");
                            std::fs::create_dir_all(&table_dir).map_err(|e| e.to_string())?;
                            let dest = table_dir.join(&file_name);
                            if dest.exists() && !overwrite {
                                return Err(format!(
                                    "Attachment output file already exists: {}",
                                    dest.display()
                                ));
                            }
                            std::fs::write(&dest, &bytes).map_err(|e| e.to_string())?;
                            total_bytes = total_bytes.saturating_add(bytes.len());
                            exported_files.push(json!({
                                "table": table_name,
                                "row": row_num,
                                "column": col.name,
                                "kind": "attachment",
                                "filename": raw_name,
                                "bytes": bytes.len(),
                                "relative_path": format!("{table_dir_name}/{file_name}"),
                            }));
                        }
                    }
                } else if let Value::Binary(bytes) = val
                    && !bytes.is_empty()
                {
                    let unwrapped = unwrap_ole_payload(bytes);
                    let (ext, payload, kind) = match unwrapped {
                        Some((ext, inner)) => (ext, inner, "ole_unwrapped"),
                        None => (sniff_binary_ext(bytes), bytes.as_slice(), "binary"),
                    };
                    let file_name = format!("row{row_num}_{col_part}.{ext}");
                    std::fs::create_dir_all(&table_dir).map_err(|e| e.to_string())?;
                    let dest = table_dir.join(&file_name);
                    if dest.exists() && !overwrite {
                        return Err(format!(
                            "Binary output file already exists: {}",
                            dest.display()
                        ));
                    }
                    std::fs::write(&dest, payload).map_err(|e| e.to_string())?;
                    total_bytes = total_bytes.saturating_add(payload.len());
                    let mut entry = json!({
                        "table": table_name,
                        "row": row_num,
                        "column": col.name,
                        "kind": kind,
                        "bytes": payload.len(),
                        "relative_path": format!("{table_dir_name}/{file_name}"),
                    });
                    if unwrapped.is_some() {
                        entry["container_bytes"] = json!(bytes.len());
                    }
                    exported_files.push(entry);
                }
            }
        }
    }

    let manifest = json!({
        "output_dir": output_dir.display().to_string(),
        "exported_count": exported_files.len(),
        "total_bytes": total_bytes,
        "files": exported_files,
    });
    let manifest_path = output_dir.join("manifest.json");
    if manifest_path.exists() && !overwrite {
        return Err(format!(
            "Manifest already exists: {}",
            manifest_path.display()
        ));
    }
    std::fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;

    Ok(manifest)
}

/// Export a self-contained interactive HTML reverse-engineering viewer (ER/schema, data browser,
/// form layout wireframes, queries, macros, and VBA) for an Access database.
pub fn jet_export_html(
    jet_path: &Path,
    output_path: &Path,
    max_rows_per_table: usize,
    overwrite: bool,
) -> Result<serde_json::Value, String> {
    jet_export_html_with_password(jet_path, output_path, max_rows_per_table, overwrite, None)
}

/// Export a self-contained interactive HTML reverse-engineering viewer for a password-protected Access database.
pub fn jet_export_html_with_password(
    jet_path: &Path,
    output_path: &Path,
    max_rows_per_table: usize,
    overwrite: bool,
    password: Option<&str>,
) -> Result<serde_json::Value, String> {
    if output_path.exists() && !overwrite {
        return Err(format!(
            "Output HTML file already exists: {}",
            output_path.display()
        ));
    }
    let bundle = jet_export_bundle_with_password(jet_path, JetBundleMode::Full, max_rows_per_table, password)?;
    let bundle_json = super::db_workbook::escape_html_script_json(
        &serde_json::to_string(&bundle).map_err(|e| e.to_string())?,
    );
    let html = include_str!("jet_html_template.html").replace("__JET_BUNDLE_JSON__", &bundle_json);
    if let Some(parent) = output_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(output_path, html.as_bytes()).map_err(|e| e.to_string())?;
    Ok(json!({
        "output": output_path.display().to_string(),
        "bytes": html.len(),
        "summary": bundle["summary"].clone(),
    }))
}
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub use desktop_exports::*;

#[cfg(all(test, any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    fn maps_jet_column_types_and_values() {
        assert_eq!(jet_type_to_qtype(ColumnType::Boolean), QType::Logical);
        assert_eq!(jet_type_to_qtype(ColumnType::Int), QType::Int32);
        assert_eq!(jet_type_to_qtype(ColumnType::Long), QType::Whole);
        assert_eq!(jet_type_to_qtype(ColumnType::Double), QType::Decimal);
        assert_eq!(jet_type_to_qtype(ColumnType::Timestamp), QType::DateTime);
        assert_eq!(jet_type_to_qtype(ColumnType::Money), QType::Text);
        assert_eq!(jet_type_to_qtype(ColumnType::Text), QType::Text);

        assert_eq!(jet_value_to_cell(Value::Null), CellValue::Empty);
        assert_eq!(jet_value_to_cell(Value::Bool(true)), CellValue::Bool(true));
        assert_eq!(jet_value_to_cell(Value::Long(42)), CellValue::Number(42.0));
        assert_eq!(
            jet_value_to_cell(Value::BigInt(i64::MAX)),
            CellValue::Text(i64::MAX.to_string())
        );
        assert_eq!(
            jet_value_to_cell(Value::Money("1234.5600".into())),
            CellValue::Text("1234.5600".into())
        );
        assert_eq!(
            jet_value_to_cell(Value::Binary(vec![1, 2, 3])),
            CellValue::Text("[3 bytes]".into())
        );
    }

    #[test]
    fn rejects_missing_or_invalid_access_file() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.accdb");
        assert!(jet_tables(&missing).is_err());

        let invalid = dir.path().join("not_access.mdb");
        std::fs::write(&invalid, b"not a jet database").unwrap();
        assert!(jet_tables(&invalid).is_err());
        assert!(jet_inspect_schema(&invalid).is_err());
    }

    #[test]
    fn synthetic_jet4_mdb_end_to_end_with_turso_and_export() {
        use super::super::sqlite_source::{DiskDataset, SqliteQuerySession, sqlite_query, sqlite_tables};
        use datacraft_jet::jet::{
            create::create_jet4_file,
            tdef::{JetColumn, JetType, flags as tdef_flags},
            writer::Jet4Writer,
        };
        use datacraft_jet::StorageValue;

        let dir = tempfile::tempdir().unwrap();
        let mdb_path = dir.path().join("orders.mdb");
        create_jet4_file(&mdb_path, 0.0).unwrap();

        {
            let bytes = std::fs::read(&mdb_path).unwrap();
            let mut writer = Jet4Writer::new(bytes).unwrap();
            let cols = vec![
                JetColumn {
                    name: "id".into(),
                    data_type: JetType::LongInt,
                    flags: tdef_flags::FIXED | tdef_flags::AUTONUMBER,
                    column_id: 0,
                    var_index: None,
                    fixed_offset: 0,
                    len: 4,
                    compressed_text: false,
                    indexed: Default::default(),
                    misc: 0,
                },
                JetColumn {
                    name: "code".into(),
                    data_type: JetType::Text,
                    flags: 0,
                    column_id: 1,
                    var_index: Some(0),
                    fixed_offset: 0,
                    len: 100,
                    compressed_text: false,
                    indexed: Default::default(),
                    misc: 0,
                },
                JetColumn {
                    name: "amount".into(),
                    data_type: JetType::LongInt,
                    flags: tdef_flags::FIXED,
                    column_id: 2,
                    var_index: None,
                    fixed_offset: 4,
                    len: 4,
                    compressed_text: false,
                    indexed: Default::default(),
                    misc: 0,
                },
                JetColumn {
                    name: "paid".into(),
                    data_type: JetType::Bool,
                    flags: tdef_flags::FIXED,
                    column_id: 3,
                    var_index: None,
                    fixed_offset: 8,
                    len: 0,
                    compressed_text: false,
                    indexed: Default::default(),
                    misc: 0,
                },
            ];
            let tdef_page = writer.create_table("Orders", &cols).unwrap();
            writer
                .insert_row(
                    tdef_page,
                    &[
                        StorageValue::Null,
                        StorageValue::Text("A01".into()),
                        StorageValue::Int(1500),
                        StorageValue::Bit(true),
                    ],
                )
                .unwrap();
            writer
                .insert_row(
                    tdef_page,
                    &[
                        StorageValue::Null,
                        StorageValue::Text("B02".into()),
                        StorageValue::Int(2500),
                        StorageValue::Bit(false),
                    ],
                )
                .unwrap();
            std::fs::write(&mdb_path, writer.into_file()).unwrap();
        }

        // 1. Catalog & schema inspection
        assert_eq!(jet_tables(&mdb_path).unwrap(), vec!["Orders"]);
        let schema = jet_inspect_schema(&mdb_path).unwrap();
        assert_eq!(schema["tables"][0]["name"], "Orders");
        assert_eq!(schema["tables"][0]["columns"].as_array().unwrap().len(), 4);

        // 2. Turso cross-format JOIN (Access table + CSV QTable)
        let labels = QTable {
            columns: vec![
                QColumn { name: "code".into(), ty: QType::Text },
                QColumn { name: "label".into(), ty: QType::Text },
            ],
            rows: vec![
                vec![CellValue::Text("A01".into()), CellValue::Text("東京".into())],
                vec![CellValue::Text("B02".into()), CellValue::Text("大阪".into())],
            ],
        };
        let session = SqliteQuerySession::from_disk_datasets(&[
            ("orders".into(), DiskDataset::Jet(mdb_path.clone(), "Orders".into(), vec![])),
            ("labels".into(), DiskDataset::Table(labels)),
        ])
        .unwrap();
        let res = session
            .query(
                "SELECT o.id, l.label, o.amount, o.paid FROM orders o JOIN labels l USING (code) ORDER BY o.id",
                &[],
                50,
                64 * 1024,
            )
            .unwrap();
        assert_eq!(
            res.rows,
            vec![
                vec![json!(1), json!("東京"), json!(1500), json!(1)],
                vec![json!(2), json!("大阪"), json!(2500), json!(0)],
            ]
        );

        // 3. Materialize to standalone .sqlite via jet_export_sqlite and query it
        let sqlite_out = dir.path().join("migrated.sqlite");
        let export_res = jet_export_sqlite(&mdb_path, &sqlite_out, None, false).unwrap();
        assert_eq!(export_res["total_rows"], 2);
        assert_eq!(sqlite_tables(&sqlite_out).unwrap(), vec!["orders"]);
        let q = sqlite_query(
            &sqlite_out,
            "SELECT code, amount FROM \"orders\" WHERE paid = 1",
            &[],
            50,
            64 * 1024,
        )
        .unwrap();
        assert_eq!(q.rows, vec![vec![json!("A01"), json!(1500)]]);

        let (mut workbook, _) = crate::query::db_to_workbook(&mdb_path, 1).unwrap();
        let saved = dir.path().join("workbook.sqlite");
        crate::query::save_access_workbook_as_sqlite(&mdb_path, &saved, &workbook).unwrap();
        let rows = sqlite_query(&saved, "SELECT id FROM orders ORDER BY id", &[], 10, 65536).unwrap();
        assert_eq!(rows.rows, vec![vec![json!(1)], vec![json!(2)]]);

        workbook.workbook = None;
        let failed = dir.path().join("failed.sqlite");
        assert!(crate::query::save_access_workbook_as_sqlite(&mdb_path, &failed, &workbook).is_err());
        assert!(!failed.exists());
        assert!(crate::query::save_access_workbook_as_sqlite(&mdb_path, &saved, &workbook).is_err());
        assert_eq!(sqlite_query(&saved, "SELECT id FROM orders ORDER BY id", &[], 10, 65536).unwrap().rows, rows.rows);

        let verified = jet_verify_sqlite(&mdb_path, &sqlite_out).unwrap();
        assert_eq!(verified["ok"], true, "verified={verified:#}");
        assert_eq!(verified["tables"][0]["match"], true);
        assert_eq!(verified["missing_tables"], json!([]));
        assert_eq!(verified["pk_violations"], json!([]));
        assert_eq!(verified["fk_violations"], json!([]));
        assert_eq!(verified["value_status"], "matched", "{verified:#}");
        assert_eq!(verified["source_sha256"], export_res["source_sha256"]);
        assert_eq!(export_res["total_skipped_rows"], 0);
        assert_eq!(export_res["source_sha256"].as_str().unwrap().len(), 64);
        crate::query::sqlite_execute(
            &sqlite_out, &[("UPDATE orders SET amount = 1600 WHERE id = 1", &[])], true
        ).unwrap();
        let altered = jet_verify_sqlite(&mdb_path, &sqlite_out).unwrap();
        assert_eq!(altered["tables"][0]["match"], true);
        assert_eq!(altered["value_status"], "different", "{altered:#}");
        assert_eq!(altered["value_checks"][0]["values"]["different_rows"], 1);
        assert_eq!(altered["value_checks"][0]["values"]["difference_examples"][0]["column"], "amount");

        let att_dir = dir.path().join("attachments");
        let att_res = jet_export_attachments(&mdb_path, &att_dir, None, false).unwrap();
        assert_eq!(att_res["exported_count"], 0);
        assert!(att_dir.join("manifest.json").is_file());

        let html_out = dir.path().join("explorer.html");
        let html_res = jet_export_html(&mdb_path, &html_out, 50, false).unwrap();
        assert_eq!(html_res["summary"]["tables"], 1);
        let html_body = std::fs::read_to_string(&html_out).unwrap();
        assert!(html_body.contains("Access Reverse-Engineering Explorer"));
        assert!(html_body.contains("\"Orders\""));

        let report_out = dir.path().join("reports.html");
        crate::query::jet_export_reports_html(&mdb_path, &report_out, None, 50, false, None).unwrap();
        let report_body = std::fs::read_to_string(&report_out).unwrap();
        assert!(report_body.contains("reportName.textContent"));
        assert!(!report_body.contains("hdr.innerHTML"));

        // 4. Generate Markdown + Mermaid ER migration spec
        let md = jet_migration_markdown(&mdb_path).unwrap();
        assert!(md.contains("```mermaid\nerDiagram"));
        assert!(md.contains("INTEGER id PK"));
        assert!(md.contains("TEXT code"));
    }

    #[test]
    fn synthetic_jet4_japanese_identifiers() {
        use super::super::sqlite_source::{DiskDataset, SqliteQuerySession};
        use datacraft_jet::jet::{
            create::create_jet4_file,
            tdef::{JetColumn, JetType, flags as tdef_flags},
            writer::Jet4Writer,
        };
        use datacraft_jet::StorageValue;

        let dir = tempfile::tempdir().unwrap();
        let mdb_path = dir.path().join("legacy_ja.mdb");
        create_jet4_file(&mdb_path, 0.0).unwrap();

        let table_name = "Orders 2026 (JA)";
        {
            let bytes = std::fs::read(&mdb_path).unwrap();
            let mut writer = Jet4Writer::new(bytes).unwrap();
            let cols = vec![
                JetColumn {
                    name: "顧客名".into(),
                    data_type: JetType::Text,
                    flags: 0,
                    column_id: 0,
                    var_index: Some(0),
                    fixed_offset: 0,
                    len: 100,
                    compressed_text: false,
                    indexed: Default::default(),
                    misc: 0,
                },
                JetColumn {
                    name: "金額（税込）".into(),
                    data_type: JetType::LongInt,
                    flags: tdef_flags::FIXED,
                    column_id: 1,
                    var_index: None,
                    fixed_offset: 0,
                    len: 4,
                    compressed_text: false,
                    indexed: Default::default(),
                    misc: 0,
                },
            ];
            let tdef_page = writer.create_table(table_name, &cols).unwrap();
            writer
                .insert_row(
                    tdef_page,
                    &[
                        StorageValue::Text("株式会社テスト".into()),
                        StorageValue::Int(11000),
                    ],
                )
                .unwrap();
            std::fs::write(&mdb_path, writer.into_file()).unwrap();
        }

        assert_eq!(jet_tables(&mdb_path).unwrap(), vec![table_name]);
        let session = SqliteQuerySession::from_disk_datasets(&[(
            "ja_orders".into(),
            DiskDataset::Jet(mdb_path.clone(), table_name.into(), vec![]),
        )])
        .unwrap();
        let res = session
            .query(
                "SELECT \"顧客名\", \"金額（税込）\" FROM ja_orders",
                &[],
                50,
                64 * 1024,
            )
            .unwrap();
        assert_eq!(res.rows, vec![vec![json!("株式会社テスト"), json!(11000)]]);

        let md = jet_migration_markdown(&mdb_path).unwrap();
        assert!(md.contains("```mermaid\nerDiagram"));
        // Non-ASCII characters are sanitized to '_' for Mermaid identifier safety
        assert!(md.contains("TEXT ___"));

        // VBA/Form inspection on a database without VBA/forms returns empty/FormNotFound cleanly
        let vba = jet_inspect_vba(&mdb_path, None).unwrap();
        assert_eq!(vba["modules"], json!([]));
        assert!(jet_inspect_form(&mdb_path, "MissingForm").is_err());

        // Machine-readable bundle export in metadata / code / full modes
        let meta_bundle = jet_export_bundle(&mdb_path, JetBundleMode::Metadata, 100).unwrap();
        assert_eq!(meta_bundle["mode"], "metadata");
        assert_eq!(meta_bundle["summary"]["tables"], 1);
        assert!(meta_bundle.get("table_data").is_none());

        let code_bundle = jet_export_bundle(&mdb_path, JetBundleMode::Code, 100).unwrap();
        assert_eq!(code_bundle["mode"], "code");
        assert!(code_bundle.get("table_data").is_none());

        let full_bundle = jet_export_bundle(&mdb_path, JetBundleMode::Full, 10).unwrap();
        assert_eq!(full_bundle["mode"], "full");
        assert_eq!(
            full_bundle["table_data"][table_name]["rows"],
            json!([["株式会社テスト", 11000]])
        );
        assert_eq!(full_bundle["table_data"][table_name]["truncated"], false);

        assert_eq!(JetBundleMode::parse("metadata").unwrap(), JetBundleMode::Metadata);
        assert_eq!(JetBundleMode::parse("code").unwrap(), JetBundleMode::Code);
        assert_eq!(JetBundleMode::parse("all").unwrap(), JetBundleMode::Full);
        assert!(JetBundleMode::parse("unknown").is_err());
    }

    #[test]
    fn transpiles_jet_sql_idioms_to_sqlite() {
        assert_eq!(
            jet_sql_to_sqlite("SELECT [Orders].[Order ID], Nz([Amount], 0) FROM [Orders] WHERE [OrderDate] >= #2026/01/15#"),
            "SELECT \"Orders\".\"Order ID\", COALESCE(\"Amount\", 0) FROM \"Orders\" WHERE \"OrderDate\" >= '2026-01-15'"
        );
        assert_eq!(
            jet_sql_to_sqlite("SELECT IIf([Paid] = True, 'Yes', IIf(IsNull([Note]), 'Pending', [Note])) FROM [Orders]"),
            "SELECT CASE WHEN \"Paid\" = True THEN 'Yes' ELSE CASE WHEN (\"Note\" IS NULL) THEN 'Pending' ELSE \"Note\" END END FROM \"Orders\""
        );
        assert_eq!(
            jet_sql_to_sqlite("SELECT UCase(Trim([Name])), Len([Name]), Left([Code], 3), Mid([Code], 2, 4), Year([OrderDate]) FROM [Orders]"),
            "SELECT UPPER(TRIM(\"Name\")), LENGTH(\"Name\"), SUBSTR(\"Code\", 1, 3), SUBSTR(\"Code\", 2, 4), CAST(strftime('%Y', \"OrderDate\") AS INTEGER) FROM \"Orders\""
        );

        let raw_param = "PARAMETERS [StartDate] DateTime, [MinAmt] Currency; SELECT * FROM [Orders] WHERE [OrderDate] >= [StartDate] AND [Amount] >= [MinAmt]";
        let (params, body) = parse_jet_parameters(raw_param);
        assert_eq!(params.len(), 2);
        let sqlite_body = jet_sql_to_sqlite(body);
        let (param_sql, pos) = replace_param_placeholders(&sqlite_body, &params);
        assert_eq!(
            param_sql,
            "SELECT * FROM \"Orders\" WHERE \"OrderDate\" >= ? AND \"Amount\" >= ?"
        );
        assert_eq!(pos, vec!["StartDate", "MinAmt"]);

        let raw_del = "PARAMETERS [TargetID] Long; DELETE * FROM [Orders] WHERE [ID] = [TargetID]";
        let (dparams, dbody) = parse_jet_parameters(raw_del);
        let (dsql, dpos) = replace_param_placeholders(&jet_sql_to_sqlite(dbody), &dparams);
        assert_eq!(dsql, "DELETE FROM \"Orders\" WHERE \"ID\" = ?");
        assert_eq!(dpos, vec!["TargetID"]);
    }

    #[test]
    fn builds_cross_references_from_forms_queries_macros_and_vba() {
        let tables = vec![json!({"name": "Orders"}), json!({"name": "Customers"})];
        let queries = vec![json!({"name": "qOpenOrders", "sql": "SELECT * FROM Orders JOIN Customers ON Orders.CID = Customers.ID"})];
        let forms = vec![json!({
            "name": "frmOrders",
            "named_properties": {"RecordSource": "qOpenOrders", "OnOpen": "[Event Procedure]"},
            "controls": [{"name": "btnSave", "named_properties": {"ControlSource": "Amount", "OnClick": "mcrSave"}}],
            "embedded_macros": [{"name": "btnPrint.OnClick", "statements": [{"type": "action", "name": "OpenReport", "arguments": {"ReportName": "rptInvoice"}}]}],
        })];
        let macros = vec![json!({
            "name": "mcrSave",
            "statements": [{"type": "action", "name": "OpenForm", "arguments": {"FormName": "frmOrders"}}]
        })];
        let vba = vec![json!({
            "name": "Form_frmOrders",
            "source": "Private Sub Form_Open()\nDoCmd.OpenQuery \"qOpenOrders\"\nEnd Sub"
        })];

        let xref = build_jet_cross_references(&tables, &queries, &forms, &macros, &vba);
        assert_eq!(xref["queries"][0]["tables"], json!(["Orders", "Customers"]));
        assert_eq!(xref["forms"][0]["record_source"], json!("qOpenOrders"));
        assert_eq!(xref["forms"][0]["events"]["btnSave.OnClick"], json!("mcrSave"));
        assert_eq!(
            xref["forms"][0]["embedded_macro_targets"]["opens_reports"],
            json!(["rptInvoice"])
        );
        assert_eq!(xref["macros"][0]["targets"]["opens_forms"], json!(["frmOrders"]));
        assert_eq!(xref["vba_modules"][0]["queries"], json!(["qOpenOrders"]));
    }

    #[test]
    fn normalizes_form_control_layout_and_expressions() {
        let mut named = serde_json::Map::new();
        named.insert("Left".into(), json!(1500));
        named.insert("Top".into(), json!(300));
        named.insert("Width".into(), json!(2250));
        named.insert("Height".into(), json!(360));
        named.insert("TabIndex".into(), json!(2));
        named.insert("ControlSource".into(), json!("=Sum([Amount])"));
        let layout = extract_control_layout(&named);
        assert_eq!(layout["left_px"], json!(100.0));
        assert_eq!(layout["top_px"], json!(20.0));
        assert_eq!(layout["width_px"], json!(150.0));
        assert_eq!(layout["height_px"], json!(24.0));
        assert_eq!(layout["tab_index"], json!(2));
        assert_eq!(layout["expression"], json!("=Sum([Amount])"));
    }

    #[test]
    fn transpiles_vba_to_js_and_sqlite_hints() {
        let vba = r#"
' Sample Access handler
Private Sub btnCalc_Click(ByVal orderId As Long)
    Dim total As Double
    total = DSum("Amount", "OrderLines", "OrderId = 1")
    If total > 0 Then
        DoCmd.RunSQL "UPDATE Orders SET Status = 'OK' WHERE Id = 1"
        MsgBox "Total: " & total
    Else
        DoCmd.OpenForm "EmptyOrderForm"
    End If
End Sub
"#;
        let out = transpile_vba_source_to_js(vba);
        let js = out["js_code"].as_str().unwrap();
        assert!(js.contains("async function btnCalc_Click(orderId) {"));
        assert!(js.contains("let total;"));
        assert!(js.contains("await db.dsum(\"Amount\", \"OrderLines\", \"OrderId = 1\")"));
        assert!(js.contains("await db.runSql(\"UPDATE Orders SET Status = 'OK' WHERE Id = 1\");"));
        assert!(js.contains("alert(\"Total: \" + total);"));
        assert!(js.contains("openForm(\"EmptyOrderForm\");"));
        let sqls = out["sql_queries"].as_array().unwrap();
        assert_eq!(sqls.len(), 2);
        assert!(sqls[0].as_str().unwrap().contains("SELECT SUM(Amount) FROM \"OrderLines\""));
    }
}

/// Best-effort translation of Access JET SQL idioms into Turso / SQLite-compatible SQL.
pub fn jet_sql_to_sqlite(sql: &str) -> String {
    let mut pass1 = String::with_capacity(sql.len());
    let chars: Vec<char> = sql.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\'' {
            pass1.push('\'');
            i += 1;
            while i < chars.len() {
                pass1.push(chars[i]);
                if chars[i] == '\'' {
                    if i + 1 < chars.len() && chars[i + 1] == '\'' {
                        pass1.push('\'');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        // In Access SQL, double quotes denote string literals; convert them to SQLite single quotes.
        if ch == '"' {
            pass1.push('\'');
            i += 1;
            while i < chars.len() {
                if chars[i] == '"' {
                    if i + 1 < chars.len() && chars[i + 1] == '"' {
                        pass1.push('"');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                if chars[i] == '\'' {
                    pass1.push('\'');
                }
                pass1.push(chars[i]);
                i += 1;
            }
            pass1.push('\'');
            continue;
        }
        if ch == '[' {
            i += 1;
            pass1.push('"');
            while i < chars.len() && chars[i] != ']' {
                if chars[i] == '"' {
                    pass1.push('"');
                }
                pass1.push(chars[i]);
                i += 1;
            }
            pass1.push('"');
            if i < chars.len() && chars[i] == ']' {
                i += 1;
            }
            continue;
        }
        if ch == '#' {
            let start = i + 1;
            let mut end = start;
            while end < chars.len() && chars[end] != '#' && !chars[end].is_whitespace() {
                end += 1;
            }
            if end < chars.len() && chars[end] == '#' && end > start {
                let inner: String = chars[start..end].iter().collect();
                let normalized = inner.replace('/', "-");
                pass1.push('\'');
                pass1.push_str(&normalized);
                pass1.push('\'');
                i = end + 1;
                continue;
            }
        }
        pass1.push(ch);
        i += 1;
    }

    let pass2 = rewrite_jet_functions(&pass1);
    let rewritten = rewrite_jet_operators_and_like(&pass2);
    normalize_jet_delete(&rewritten)
}

fn normalize_jet_delete(sql: &str) -> String {
    let trimmed = sql.trim_start();
    if !trimmed
        .get(..6)
        .is_some_and(|p| p.eq_ignore_ascii_case("DELETE"))
        || !trimmed[6..].chars().next().is_some_and(char::is_whitespace)
    {
        return sql.to_owned();
    }
    let after_del = trimmed[6..].trim_start();
    if let Some(after_star) = after_del.strip_prefix('*') {
        let after_ws = after_star.trim_start();
        if after_ws
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("FROM"))
            && after_ws[4..].chars().next().is_some_and(char::is_whitespace)
        {
            return format!("DELETE {after_ws}");
        }
    }
    // Single-table Access syntax: `DELETE tbl.col FROM tbl ...` -> `DELETE FROM tbl ...`
    let skip_ident = |s: &str| -> Option<usize> {
        if s.starts_with('"') {
            let mut pos = 1usize;
            while pos < s.len() {
                let c = s[pos..].chars().next()?;
                if c == '"' {
                    if s[pos + 1..].starts_with('"') {
                        pos += 2;
                        continue;
                    }
                    return Some(pos + 1);
                }
                pos += c.len_utf8();
            }
            None
        } else {
            let end = s
                .char_indices()
                .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
                .map(|(i, c)| i + c.len_utf8())
                .last()?;
            Some(end)
        }
    };
    if let Some(t_end) = skip_ident(after_del)
        && let Some(after_dot) = after_del[t_end..].strip_prefix('.')
        && let Some(c_end) = skip_ident(after_dot)
    {
        let after_target = after_dot[c_end..].trim_start();
        if after_target
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("FROM"))
            && after_target[4..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace)
        {
            return format!("DELETE {after_target}");
        }
    }
    sql.to_owned()
}

fn rewrite_jet_operators_and_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut convert_next_like_literal = false;

    while i < input.len() {
        let ch = input[i..].chars().next().unwrap();
        if ch == '\'' {
            out.push('\'');
            i += 1;
            let convert_wildcards = convert_next_like_literal;
            convert_next_like_literal = false;
            while i < input.len() {
                let c = input[i..].chars().next().unwrap();
                i += c.len_utf8();
                if c == '\'' {
                    out.push('\'');
                    if input[i..].starts_with('\'') {
                        out.push('\'');
                        i += 1;
                        continue;
                    }
                    break;
                }
                if convert_wildcards {
                    match c {
                        '*' => out.push('%'),
                        '?' => out.push('_'),
                        other => out.push(other),
                    }
                } else {
                    out.push(c);
                }
            }
            continue;
        }
        if ch == '"' {
            convert_next_like_literal = false;
            out.push('"');
            i += 1;
            while i < input.len() {
                let c = input[i..].chars().next().unwrap();
                out.push(c);
                i += c.len_utf8();
                if c == '"' {
                    if input[i..].starts_with('"') {
                        out.push('"');
                        i += 1;
                        continue;
                    }
                    break;
                }
            }
            continue;
        }
        if ch == '&' {
            convert_next_like_literal = false;
            let is_hex = input[i + 1..].starts_with(['H', 'h']);
            if is_hex {
                out.push('&');
            } else {
                out.push_str("||");
            }
            i += 1;
            continue;
        }
        if !ch.is_whitespace() {
            let prev_is_ident = i > 0
                && input[..i]
                    .chars()
                    .next_back()
                    .is_some_and(is_ident_char);
            let rest = &input[i..];
            if !prev_is_ident
                && rest.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("LIKE"))
                && rest[4..].chars().next().is_some_and(char::is_whitespace)
            {
                out.push_str(&rest[..4]);
                i += 4;
                convert_next_like_literal = true;
                continue;
            }
            convert_next_like_literal = false;
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn split_top_level_args(inner: &str) -> Vec<&str> {
    let mut args = Vec::new();
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut start = 0usize;
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else if in_double {
            if b == b'"' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
        } else {
            match b {
                b'\'' => in_single = true,
                b'"' => in_double = true,
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                b',' if depth == 0 => {
                    args.push(inner[start..i].trim());
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    args.push(inner[start..].trim());
    args
}

fn find_matching_paren(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = open_idx;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else if in_double {
            if b == b'"' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
        } else {
            match b {
                b'\'' => in_single = true,
                b'"' => in_double = true,
                b'(' => depth += 1,
                b')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn rewrite_jet_functions(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;

    while i < input.len() {
        let ch = input[i..].chars().next().unwrap();
        if in_single {
            out.push(ch);
            i += ch.len_utf8();
            if ch == '\'' {
                if input[i..].starts_with('\'') {
                    out.push('\'');
                    i += 1;
                    continue;
                }
                in_single = false;
            }
            continue;
        }
        if in_double {
            out.push(ch);
            i += ch.len_utf8();
            if ch == '"' {
                if input[i..].starts_with('"') {
                    out.push('"');
                    i += 1;
                    continue;
                }
                in_double = false;
            }
            continue;
        }
        if ch == '\'' {
            in_single = true;
            out.push('\'');
            i += 1;
            continue;
        }
        if ch == '"' {
            in_double = true;
            out.push('"');
            i += 1;
            continue;
        }

        let prev_is_ident = i > 0
            && input[..i]
                .chars()
                .next_back()
                .is_some_and(is_ident_char);
        if !prev_is_ident {
            let rest = &input[i..];
            if rest.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("nz(")) {
                if let Some(close) = find_matching_paren(input, i + 2) {
                    let raw_inner = &input[i + 3..close];
                    let args = split_top_level_args(raw_inner);
                    if args.len() == 1 {
                        let first = rewrite_jet_functions(args[0]);
                        out.push_str("COALESCE(");
                        out.push_str(&first);
                        out.push_str(", '')");
                    } else {
                        let inner = rewrite_jet_functions(raw_inner);
                        out.push_str("COALESCE(");
                        out.push_str(&inner);
                        out.push(')');
                    }
                    i = close + 1;
                    continue;
                }
            } else if rest.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("iif(")) {
                if let Some(close) = find_matching_paren(input, i + 3) {
                    let inner = &input[i + 4..close];
                    let args = split_top_level_args(inner);
                    if args.len() == 3 {
                        let cond = rewrite_jet_functions(args[0]);
                        let then_v = rewrite_jet_functions(args[1]);
                        let else_v = rewrite_jet_functions(args[2]);
                        out.push_str("CASE WHEN ");
                        out.push_str(&cond);
                        out.push_str(" THEN ");
                        out.push_str(&then_v);
                        out.push_str(" ELSE ");
                        out.push_str(&else_v);
                        out.push_str(" END");
                        i = close + 1;
                        continue;
                    } else if args.len() == 2 {
                        let cond = rewrite_jet_functions(args[0]);
                        let then_v = rewrite_jet_functions(args[1]);
                        out.push_str("CASE WHEN ");
                        out.push_str(&cond);
                        out.push_str(" THEN ");
                        out.push_str(&then_v);
                        out.push_str(" ELSE NULL END");
                        i = close + 1;
                        continue;
                    }
                }
            } else if rest.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("isnull(")) {
                if let Some(close) = find_matching_paren(input, i + 6) {
                    let inner = rewrite_jet_functions(input[i + 7..close].trim());
                    out.push('(');
                    out.push_str(&inner);
                    out.push_str(" IS NULL)");
                    i = close + 1;
                    continue;
                }
            } else if rest.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("weekday(")) {
                if let Some(close) = find_matching_paren(input, i + 7) {
                    let inner = rewrite_jet_functions(input[i + 8..close].trim());
                    out.push_str("(CAST(strftime('%w', ");
                    out.push_str(&inner);
                    out.push_str(") AS INTEGER) + 1)");
                    i = close + 1;
                    continue;
                }
            } else if rest.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("left(")) {
                if let Some(close) = find_matching_paren(input, i + 4) {
                    let args = split_top_level_args(&input[i + 5..close]);
                    if args.len() == 2 {
                        let s = rewrite_jet_functions(args[0]);
                        let n = rewrite_jet_functions(args[1]);
                        out.push_str("SUBSTR(");
                        out.push_str(&s);
                        out.push_str(", 1, ");
                        out.push_str(&n);
                        out.push(')');
                        i = close + 1;
                        continue;
                    }
                }
            } else if let Some((prefix_len, sql_fn)) = [
                ("len(", "LENGTH("),
                ("ucase(", "UPPER("),
                ("lcase(", "LOWER("),
                ("trim(", "TRIM("),
                ("ltrim(", "LTRIM("),
                ("rtrim(", "RTRIM("),
                ("mid(", "SUBSTR("),
            ]
            .into_iter()
            .find(|(p, _)| rest.get(..p.len()).is_some_and(|s| s.eq_ignore_ascii_case(p)))
            {
                if let Some(close) = find_matching_paren(input, i + prefix_len.len() - 1) {
                    let inner = rewrite_jet_functions(&input[i + prefix_len.len()..close]);
                    out.push_str(sql_fn);
                    out.push_str(&inner);
                    out.push(')');
                    i = close + 1;
                    continue;
                }
            } else if let Some((prefix_len, fmt)) = [
                ("year(", "%Y"),
                ("month(", "%m"),
                ("day(", "%d"),
            ]
            .into_iter()
            .find(|(p, _)| rest.get(..p.len()).is_some_and(|s| s.eq_ignore_ascii_case(p)))
            {
                if let Some(close) = find_matching_paren(input, i + prefix_len.len() - 1) {
                    let inner = rewrite_jet_functions(input[i + prefix_len.len()..close].trim());
                    out.push_str("CAST(strftime('");
                    out.push_str(fmt);
                    out.push_str("', ");
                    out.push_str(&inner);
                    out.push_str(") AS INTEGER)");
                    i = close + 1;
                    continue;
                }
            } else if rest.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("now()")) {
                out.push_str("CURRENT_TIMESTAMP");
                i += 5;
                continue;
            } else if rest.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("date()")) {
                out.push_str("CURRENT_DATE");
                i += 6;
                continue;
            }
        }

        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod access_improvement_tests {
    use super::*;

    #[test]
    fn blob_value_and_control_layout_decode_short_and_not_default() {
        assert_eq!(blob_value_to_json(&BlobValue::Short(1440)), json!(1440));
        assert_eq!(blob_value_to_json(&BlobValue::NotDefault), json!("not_default"));

        let mut named = serde_json::Map::new();
        named.insert("Left".into(), blob_value_to_json(&BlobValue::Short(300)));
        named.insert("Top".into(), blob_value_to_json(&BlobValue::Short(150)));
        named.insert("Width".into(), blob_value_to_json(&BlobValue::Short(1500)));
        named.insert("Height".into(), blob_value_to_json(&BlobValue::Short(450)));
        named.insert("Visible".into(), blob_value_to_json(&BlobValue::NotDefault));
        named.insert("TabStop".into(), blob_value_to_json(&BlobValue::Bool(false)));
        named.insert("FontName".into(), json!("MS P明朝"));
        named.insert("FontSize".into(), json!(11));
        named.insert("BackColor".into(), json!(16777215));
        named.insert("ForeColor".into(), json!(0));
        named.insert("RowSource".into(), json!("SELECT id, name FROM tbl"));
        named.insert("RowSourceType".into(), json!("Table/Query"));
        named.insert("SourceObject".into(), json!("subForm"));
        named.insert("LinkChildFields".into(), json!("pid"));
        named.insert("LinkMasterFields".into(), json!("id"));

        let layout = extract_control_layout(&named);
        assert_eq!(layout["left_px"], json!(20.0));
        assert_eq!(layout["top_px"], json!(10.0));
        assert_eq!(layout["width_px"], json!(100.0));
        assert_eq!(layout["height_px"], json!(30.0));
        assert_eq!(layout["visible"], json!(false));
        assert_eq!(layout["tab_stop"], json!(false));
        assert_eq!(layout["font_name"], json!("MS P明朝"));
        assert_eq!(layout["font_size"], json!(11));
        assert_eq!(layout["row_source"], json!("SELECT id, name FROM tbl"));
        assert_eq!(layout["source_object"], json!("subForm"));
        assert_eq!(layout["link_child_fields"], json!("pid"));
        assert_eq!(layout["link_master_fields"], json!("id"));
    }

    #[test]
    fn jet_sql_to_sqlite_handles_japanese_literals_operators_and_functions() {
        let converted = jet_sql_to_sqlite(
            r#"SELECT "●" AS 印, Nz([漢字]) AS 字, IIf([フラグ]=1, "有") AS 有無, Weekday(Date()) AS 曜 FROM [辞書] WHERE [コード] Like "MK*" AND [ID] = "GJ00" & [Forms]![メイン]![入力]"#,
        );
        assert!(converted.contains("'●' AS 印"), "got: {converted}");
        assert!(converted.contains(r#"COALESCE("漢字", '')"#), "got: {converted}");
        assert!(converted.contains(r#"CASE WHEN "フラグ"=1 THEN '有' ELSE NULL END"#), "got: {converted}");
        assert!(converted.contains("(CAST(strftime('%w', CURRENT_DATE) AS INTEGER) + 1)"), "got: {converted}");
        assert!(converted.contains("Like 'MK%'") || converted.contains("LIKE 'MK%'"), "got: {converted}");
        assert!(converted.contains(r#"'GJ00' || "Forms"!"メイン"!"入力""#), "got: {converted}");

        let hex_sql = jet_sql_to_sqlite("SELECT &HFF AS 値 FROM [T]");
        assert!(hex_sql.contains("&HFF"), "hex literal must be preserved: {hex_sql}");

        let del = jet_sql_to_sqlite("DELETE T.Col FROM [T] WHERE [ID] = 1");
        assert!(del.starts_with(r#"DELETE FROM "T""#), "got: {del}");
        let del_star = jet_sql_to_sqlite("DELETE * FROM [T] WHERE [ID] = 1");
        assert!(del_star.starts_with(r#"DELETE FROM "T""#), "got: {del_star}");

        // Ensure multi-byte UTF-8 and escaped double quotes convert cleanly
        let escaped = jet_sql_to_sqlite(r#"SELECT "あ""い'う" AS 文字 FROM [表]"#);
        assert!(escaped.contains(r#"'あ"い''う'"#), "got: {escaped}");
    }

    #[test]
    fn form_control_params_and_placeholders_are_utf8_safe() {
        let sql = r#"SELECT [漢字] FROM [辞書] WHERE [接頭] = "GJ00" & [Forms]![メインメニュー]![検索] AND [区分] = Forms!Sub![区分] AND [備考] <> '[Forms]![ignored]![x]'"#;
        let params = extract_form_control_params(sql);
        assert_eq!(params, vec!["Forms!メインメニュー!検索", "Forms!Sub!区分"]);

        let qparams: Vec<JetQueryParam> = params
            .into_iter()
            .map(|name| JetQueryParam {
                name,
                jet_type: "FormControl".into(),
            })
            .collect();
        let converted = jet_sql_to_sqlite(sql);
        let (replaced, positional) = replace_param_placeholders(&converted, &qparams);
        assert_eq!(positional, vec!["Forms!メインメニュー!検索", "Forms!Sub!区分"]);
        assert!(replaced.contains("'GJ00' || ?"), "got: {replaced}");
        assert!(replaced.contains(r#""区分" = ?"#), "got: {replaced}");
        assert!(replaced.contains("'[Forms]![ignored]![x]'"), "got: {replaced}");

        // Byte 10 falls inside 'ユ' (bytes 8..11) — must not panic.
        let jp_sql = "SELECT [ユニコード] FROM [表]";
        let (parsed_params, parsed_body) = parse_jet_parameters(jp_sql);
        assert!(parsed_params.is_empty());
        assert_eq!(parsed_body, jp_sql);
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    fn unwrap_ole_payload_extracts_valid_bmp() {
        // Synthetic Access OLE 1.0 wrapper (0x15 0x1C header) containing a 58-byte BMP at offset 40
        let bmp_len: usize = 58;
        let mut ole = vec![0u8; 40 + bmp_len + 8];
        ole[0] = 0x15;
        ole[1] = 0x1C;
        let bmp = &mut ole[40..40 + bmp_len];
        bmp[0] = b'B';
        bmp[1] = b'M';
        bmp[2..6].copy_from_slice(&(bmp_len as u32).to_le_bytes());

        let (ext, payload) = desktop_exports::unwrap_ole_payload(&ole).expect("should unwrap BMP");
        assert_eq!(ext, "bmp");
        assert_eq!(payload.len(), bmp_len);
        assert_eq!(&payload[..2], b"BM");

        // Non-OLE raw BMP should return None
        assert!(desktop_exports::unwrap_ole_payload(&ole[40..40 + bmp_len]).is_none());
    }

    #[test]
    fn cross_references_report_only_dangling_record_sources() {
        let tables = vec![json!({"name": "tblA"})];
        let queries = vec![json!({"name": "qryB", "sql": "SELECT * FROM tblA"})];
        let forms = vec![
            json!({"name": "fOkTable", "object_type": "Form", "named_properties": {"RecordSource": "tblA"}}),
            json!({"name": "fOkQuery", "object_type": "Form", "named_properties": {"RecordSource": "qryB"}}),
            json!({"name": "fSql", "object_type": "Form", "named_properties": {"RecordSource": "SELECT * FROM tblA"}}),
            json!({"name": "fEmpty", "object_type": "Form", "named_properties": {"RecordSource": ""}}),
            json!({"name": "rMissing", "object_type": "Report", "named_properties": {"RecordSource": "no_such_src"}}),
        ];

        let xref = build_jet_cross_references(&tables, &queries, &forms, &[], &[]);
        let dangling = xref["dangling_references"].as_array().expect("dangling_references array");
        assert_eq!(dangling.len(), 1, "got: {dangling:?}");
        assert_eq!(dangling[0]["object"], json!("rMissing"));
        assert_eq!(dangling[0]["object_type"], json!("Report"));
        assert_eq!(dangling[0]["kind"], json!("record_source"));
        assert_eq!(dangling[0]["target"], json!("no_such_src"));
    }

    #[test]
    fn repairs_access97_cp932_mojibake_macro_openform() {
        let mut stmts = vec![json!({
            "type": "action",
            "name": "OpenForm",
            "arguments": {
                "FormName": "뾊骎龌\u{f58d}\u{3000}ⴀ10",
                "View": "0ㄭ\u{3000}",
                "DataMode": "ㄭ\u{3000}",
                "WindowMode": "Normal",
            }
        })];
        let known = vec!["漢字検索".to_string(), "メインメニュー".to_string()];
        repair_cp932_mojibake_macro_statements(&mut stmts, &known);
        assert_eq!(stmts[0]["arguments"]["FormName"], json!("漢字検索"));
        assert_eq!(stmts[0]["arguments"]["View"], json!("Form"));
        assert_eq!(stmts[0]["arguments"]["DataMode"], json!("-1"));
    }

    #[test]
    fn control_layout_extracts_events_default_value_and_styling() {
        let mut named = serde_json::Map::new();
        named.insert("DefaultValue".into(), json!("\"0\""));
        named.insert("Enabled".into(), json!(false));
        named.insert("Locked".into(), json!(true));
        named.insert("TextAlign".into(), json!(2));
        named.insert("FontWeight".into(), json!(700));
        named.insert("OnClick".into(), json!("検索実行"));
        named.insert("AfterUpdate".into(), json!("[Event Procedure]"));
        let layout = extract_control_layout(&named);
        assert_eq!(layout["default_value"], json!("\"0\""));
        assert_eq!(layout["enabled"], json!(false));
        assert_eq!(layout["locked"], json!(true));
        assert_eq!(layout["text_align"], json!(2));
        assert_eq!(layout["font_bold"], json!(true));
        assert_eq!(layout["events"]["OnClick"], json!("検索実行"));
        assert_eq!(layout["events"]["AfterUpdate"], json!("[Event Procedure]"));
    }

    #[test]
    fn vba_transpiler_handles_continuations_select_do_until_and_access_refs() {
        let src = r#"Attribute VB_Name = "TestMod"
Function Sample()
  Dim sql As String
  sql = "SELECT * FROM T " & _
        "WHERE x = '" & Forms![F1]![C1] & "'"
  Set rs = New ADODB.Recordset
  rs.Open sql
  Do Until rs.EOF
    Select Case Me!Mode
      Case 1
        Me!Out = Nz(DLookup("Name", "T", "ID=1"))
      Case Else
        DoCmd.RunMacro "Macro1"
    End Select
    rs.MoveNext
  Loop
End Function"#;
        let out = transpile_vba_source_to_js(src);
        let js = out["js_code"].as_str().unwrap();
        assert!(js.contains("// Attribute VB_Name"), "got:\n{js}");
        assert!(js.contains(r#"forms["F1"]["C1"]"#), "got:\n{js}");
        assert!(js.contains("db.createRecordset()"), "got:\n{js}");
        assert!(js.contains("while (!(rs.EOF))"), "got:\n{js}");
        assert!(js.contains(r#"switch (formState["Mode"])"#), "got:\n{js}");
        assert!(js.contains("await db.dlookup("), "got:\n{js}");
        assert!(js.contains("await runMacro(\"Macro1\")"), "got:\n{js}");
        assert!(js.contains("rs.moveNext();"), "got:\n{js}");
    }
}
