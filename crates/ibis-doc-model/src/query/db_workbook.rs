// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ibis_calc::CellValue;
use serde_json::json;

use crate::drawing::Rgb;
use crate::geometry::{Emu, EmuRect, EmuSize};
use crate::model::{Presentation, Shape, ShapeKind, Slide};
use crate::query::dbf_source::{dbf_inspect_schema, is_dbf_extension, visit_dbf};
use crate::query::jet_source::{JetBundleMode, is_jet_extension, jet_export_bundle_with_password, jet_inspect_schema_with_password, jet_inspect_vba_with_password, jet_tables_with_password, read_jet_table_capped_with_password};
use crate::query::sqlite_source::{SqliteScalar, sqlite_columns, sqlite_execute_iter, sqlite_query, sqlite_tables};
use crate::sheet::{
    CellAlign, CellKind, CellStyle, Cells, Sheet, SheetCell, SheetState, Workbook, WorkbookSheet,
};
use crate::EMU_PER_POINT;

const DEFAULT_MAX_ROWS_PER_TABLE: usize = 5_000;
const HARD_MAX_ROWS_PER_TABLE: usize = 50_000;
const SYNC_MAX_ROWS: usize = 100_000;
const SYNC_MAX_BYTES: usize = 64 * 1024 * 1024;
const MIN_GRID_COLUMNS: usize = 26;
const MIN_GRID_ROWS: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbBackend {
    Sqlite,
    Jet,
    Dbf,
}

impl DbBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Jet => "jet",
            Self::Dbf => "dbf",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DbTableBinding {
    pub sheet_name: String,
    pub table_name: String,
    pub columns: Vec<String>,
    pub primary_keys: Vec<String>,
    pub uses_rowid: bool,
    pub row_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DbWorkbookBinding {
    pub backend: DbBackend,
    pub path: PathBuf,
    pub tables: Vec<DbTableBinding>,
}

pub fn is_sqlite_extension(ext: &str) -> bool {
    matches!(ext.to_ascii_lowercase().as_str(), "sqlite" | "sqlite3" | "db")
}

pub fn is_db_workbook_extension(ext: &str) -> bool {
    is_sqlite_extension(ext)
        || matches!(
            ext.to_ascii_lowercase().as_str(),
            "mdb" | "accdb" | "mde" | "accde" | "dbf"
        )
}

fn quote_sqlite_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn json_to_cell_value(val: &serde_json::Value) -> CellValue {
    match val {
        serde_json::Value::Null => CellValue::Empty,
        serde_json::Value::Bool(b) => CellValue::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                CellValue::Number(i as f64)
            } else if let Some(f) = n.as_f64() {
                CellValue::Number(f)
            } else {
                CellValue::Text(n.to_string())
            }
        }
        serde_json::Value::String(s) => CellValue::Text(s.clone()),
        other => CellValue::Text(other.to_string()),
    }
}

/// Sanitize a table name into a valid, unique Excel worksheet name (max 31 chars).
fn unique_sheet_name(raw: &str, used: &mut HashSet<String>) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            ':' | '\\' | '/' | '?' | '*' | '[' | ']' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect::<String>()
        .trim()
        .trim_matches('\'')
        .to_string();
    let base = if cleaned.is_empty() {
        "Table".to_string()
    } else if cleaned.eq_ignore_ascii_case("_Schema") {
        "_Schema_Table".to_string()
    } else {
        cleaned
    };

    let mut candidate: String = base.chars().take(31).collect();
    if used.insert(candidate.to_ascii_lowercase()) {
        return candidate;
    }

    for idx in 2..1000 {
        let suffix = format!("_{idx}");
        let max_base_chars = 31usize.saturating_sub(suffix.chars().count());
        let prefix: String = base.chars().take(max_base_chars).collect();
        candidate = format!("{prefix}{suffix}");
        if used.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    candidate
}

fn format_cell_value(val: &CellValue) -> String {
    match val {
        CellValue::Empty => String::new(),
        CellValue::Number(n) => {
            if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
                format!("{}", *n as i64)
            } else {
                format!("{n}")
            }
        }
        CellValue::Text(s) => s.clone(),
        CellValue::Bool(b) => if *b { "TRUE".into() } else { "FALSE".into() },
        CellValue::Error(e) => format!("{e:?}"),
    }
}

fn default_grid_styles() -> Vec<CellStyle> {
    let base = CellStyle::default();
    let mut header = CellStyle::default();
    header.bold = true;
    header.align = CellAlign::Left;
    header.fill = Some(Rgb(0xE8EEF5));
    vec![base, header]
}

fn build_sheet_from_grid(headers: &[String], rows: &[Vec<CellValue>]) -> Sheet {
    let col_count = headers.len().max(MIN_GRID_COLUMNS);
    let row_count = (rows.len() + 1).max(MIN_GRID_ROWS);

    let default_w: Emu = 96 * EMU_PER_POINT;
    let default_h: Emu = 18 * EMU_PER_POINT;

    let mut columns = vec![default_w; col_count];
    for (c, header) in headers.iter().enumerate() {
        let mut max_chars = header.chars().count().max(8);
        for row in rows.iter().take(50) {
            if let Some(val) = row.get(c) {
                let len = format_cell_value(val).chars().count();
                if len > max_chars {
                    max_chars = len;
                }
            }
        }
        let width_pt = (max_chars.min(42) as i64 * 7 + 16).max(64);
        columns[c] = width_pt * EMU_PER_POINT;
    }

    let mut cells = Vec::with_capacity(headers.len() + rows.len() * headers.len().max(1));
    for (c, h) in headers.iter().enumerate() {
        cells.push(SheetCell {
            row: 0,
            column: c as u32,
            value: CellValue::Text(h.clone()),
            text: h.clone(),
            kind: CellKind::Text,
            formula: None,
            style: 1,
            phonetic: None,
            runs: None,
        });
    }

    for (r_idx, row) in rows.iter().enumerate() {
        let row_num = (r_idx + 1) as u32;
        for (c_idx, val) in row.iter().enumerate() {
            if matches!(val, CellValue::Empty) {
                continue;
            }
            cells.push(SheetCell {
                row: row_num,
                column: c_idx as u32,
                value: val.clone(),
                text: format_cell_value(val),
                kind: CellKind::of(val),
                formula: None,
                style: 0,
                phonetic: None,
                runs: None,
            });
        }
    }

    Sheet {
        columns,
        rows: vec![default_h; row_count],
        cells: Cells::from(cells),
        styles: default_grid_styles(),
        grid_lines: true,
        headings: true,
        show_ruler: true,
        frozen: Some((0, 1)),
        default_row: default_h,
        default_column: default_w,
        ..Sheet::default()
    }
}

fn add_sheet_to_presentation(
    presentation: &mut Presentation,
    workbook_sheets: &mut Vec<WorkbookSheet>,
    name: String,
    sheet: Sheet,
) {
    let total_w: i64 = sheet.columns.iter().copied().sum();
    let total_h: i64 = sheet.rows.iter().copied().sum();
    let mut slide = Slide::new(presentation.new_slide_id());
    slide.name = Some(name.clone());
    slide.size = Some(EmuSize::new(1, 1));
    let frame = EmuRect::new(0, 0, total_w.max(1), total_h.max(1));
    let shape = Shape::new(
        presentation.new_shape_id(),
        frame,
        ShapeKind::Sheet(Arc::new(sheet)),
    );
    let slide_id = slide.id;
    slide.shapes.push(shape);
    presentation.slides.push(slide);
    workbook_sheets.push(WorkbookSheet {
        name,
        state: SheetState::Visible,
        slide: Some(slide_id),
        hidden: None,
        hidden_shapes: Vec::new(),
        other: false,
    });
}

/// Append `_Queries`, `_Forms`, `_VBA`, and `_LinkedTables` metadata sheets from a
/// reverse-engineered Access bundle (`access/design.json`) if not already present.
pub fn append_access_design_sheets(presentation: &mut Presentation, design: &serde_json::Value) {
    let Some(wb_arc) = presentation.workbook.take() else {
        return;
    };
    let mut wb = (*wb_arc).clone();
    let mut used_names: HashSet<String> = wb
        .sheets
        .iter()
        .map(|s| s.name.to_ascii_lowercase())
        .collect();

    if !used_names.contains("_queries")
        && let Some(queries) = design.get("queries").and_then(|v| v.as_array())
        && !queries.is_empty()
    {
        let headers = vec!["Name".to_string(), "Kind".to_string(), "SQL".to_string()];
        let rows: Vec<Vec<CellValue>> = queries
            .iter()
            .map(|q| {
                let name = q.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let kind = q
                    .get("query_type")
                    .or_else(|| q.get("kind"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let sql = q.get("sql").and_then(|v| v.as_str()).unwrap_or("").to_string();
                vec![
                    CellValue::Text(name),
                    CellValue::Text(kind),
                    CellValue::Text(sql),
                ]
            })
            .collect();
        let name = unique_sheet_name("_Queries", &mut used_names);
        add_sheet_to_presentation(presentation, &mut wb.sheets, name, build_sheet_from_grid(&headers, &rows));
    }

    if !used_names.contains("_forms")
        && let Some(forms) = design.get("forms").and_then(|v| v.as_array())
        && !forms.is_empty()
    {
        let headers = vec!["Name".to_string(), "Type".to_string()];
        let rows: Vec<Vec<CellValue>> = forms
            .iter()
            .map(|f| {
                if let Some(s) = f.as_str() {
                    vec![CellValue::Text(s.to_string()), CellValue::Text("Form/Report".to_string())]
                } else {
                    let name = f.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let ty = f
                        .get("object_type")
                        .or_else(|| f.get("type"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("Form/Report")
                        .to_string();
                    vec![CellValue::Text(name), CellValue::Text(ty)]
                }
            })
            .collect();
        let name = unique_sheet_name("_Forms", &mut used_names);
        add_sheet_to_presentation(presentation, &mut wb.sheets, name, build_sheet_from_grid(&headers, &rows));
    }

    if !used_names.contains("_vba")
        && let Some(modules) = design.get("vba_modules").and_then(|v| v.as_array())
        && !modules.is_empty()
    {
        let headers = vec!["Module".to_string(), "Kind".to_string(), "Lines".to_string(), "Source".to_string()];
        let rows: Vec<Vec<CellValue>> = modules
            .iter()
            .map(|m| {
                let name = m.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let kind = m
                    .get("module_type")
                    .or_else(|| m.get("kind"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let code = m
                    .get("source")
                    .or_else(|| m.get("code"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let lines = code.lines().count() as f64;
                let truncated: String = code.chars().take(4_000).collect();
                vec![
                    CellValue::Text(name),
                    CellValue::Text(kind),
                    CellValue::Number(lines),
                    CellValue::Text(truncated),
                ]
            })
            .collect();
        let name = unique_sheet_name("_VBA", &mut used_names);
        add_sheet_to_presentation(presentation, &mut wb.sheets, name, build_sheet_from_grid(&headers, &rows));
    }

    if !used_names.contains("_linkedtables")
        && let Some(linked) = design.get("linked_tables").and_then(|v| v.as_array())
        && !linked.is_empty()
    {
        let headers = vec![
            "Name".to_string(),
            "Kind".to_string(),
            "Database".to_string(),
            "Connect".to_string(),
            "ForeignName".to_string(),
        ];
        let rows: Vec<Vec<CellValue>> = linked
            .iter()
            .map(|l| {
                let s = |k: &str| l.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
                vec![
                    CellValue::Text(s("name")),
                    CellValue::Text(s("kind")),
                    CellValue::Text(s("database")),
                    CellValue::Text(s("connect")),
                    CellValue::Text(s("foreign_name")),
                ]
            })
            .collect();
        let name = unique_sheet_name("_LinkedTables", &mut used_names);
        add_sheet_to_presentation(presentation, &mut wb.sheets, name, build_sheet_from_grid(&headers, &rows));
    }

    presentation.workbook = Some(Arc::new(wb));
}

#[derive(Clone, Debug)]
struct SqliteTableInfo {
    columns: Vec<(String, String)>,
    primary_keys: Vec<String>,
    not_null_cols: HashSet<String>,
}

fn inspect_sqlite_table_info(path: &Path, table: &str) -> Result<SqliteTableInfo, String> {
    let cols = sqlite_columns(path, table)?;
    let mut columns = Vec::new();
    let mut pk_cols: Vec<(i64, String)> = Vec::new();
    let mut not_null_cols = HashSet::new();
    for col in &cols {
        let Some(name) = col.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let col_type = col
            .get("declared_type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let pk_order = col
            .get("primary_key_position")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let not_null = col.get("not_null").and_then(|v| v.as_bool()).unwrap_or(false);
        if pk_order > 0 {
            pk_cols.push((pk_order, name.to_string()));
        }
        if not_null {
            not_null_cols.insert(name.to_string());
        }
        columns.push((name.to_string(), col_type));
    }
    pk_cols.sort_by_key(|(ord, _)| *ord);
    let primary_keys = pk_cols.into_iter().map(|(_, n)| n).collect();
    Ok(SqliteTableInfo { columns, primary_keys, not_null_cols })
}

fn sqlite_table_has_rowid(path: &Path, table: &str) -> bool {
    let sql = format!("SELECT rowid FROM {} LIMIT 0", quote_sqlite_ident(table));
    sqlite_query(path, &sql, &[], 1, 64 * 1024).is_ok()
}

/// Phase A: Open a local `.sqlite`/`.sqlite3`/`.db`, `.mdb`/`.accdb`, or `.dbf` database
/// as a multi-sheet `Presentation` (`Kind::Workbook`) with a `_Schema` summary sheet
/// and one worksheet per table.
pub fn db_to_workbook(
    path: &Path,
    max_rows_per_table: usize,
) -> Result<(Presentation, DbWorkbookBinding), String> {
    db_to_workbook_with_password(path, max_rows_per_table, None)
}

/// Password-aware variant of [`db_to_workbook`] for encrypted Access databases.
pub fn db_to_workbook_with_password(
    path: &Path,
    max_rows_per_table: usize,
    password: Option<&str>,
) -> Result<(Presentation, DbWorkbookBinding), String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .ok_or_else(|| "Database file must have an extension".to_string())?;
    let max_rows = if max_rows_per_table == 0 {
        DEFAULT_MAX_ROWS_PER_TABLE
    } else {
        max_rows_per_table.min(HARD_MAX_ROWS_PER_TABLE)
    };

    let mut presentation = Presentation::empty(EmuSize::new(1, 1));
    let mut workbook_sheets = Vec::new();
    let mut used_names = HashSet::new();
    used_names.insert("_schema".to_string());

    let mut schema_rows: Vec<Vec<CellValue>> = Vec::new();
    let mut table_sheets: Vec<(String, Sheet)> = Vec::new();
    let mut bindings: Vec<DbTableBinding> = Vec::new();
    let backend: DbBackend;

    if is_sqlite_extension(ext) {
        backend = DbBackend::Sqlite;
        let tables = sqlite_tables(path)?;
        for table in tables {
            let info = inspect_sqlite_table_info(path, &table)?;
            let uses_rowid = info.primary_keys.is_empty() && sqlite_table_has_rowid(path, &table);
            let select_sql = if uses_rowid {
                format!(
                    "SELECT rowid AS \"_rowid_\", * FROM {} LIMIT {}",
                    quote_sqlite_ident(&table),
                    max_rows
                )
            } else {
                format!("SELECT * FROM {} LIMIT {}", quote_sqlite_ident(&table), max_rows)
            };
            let queried = sqlite_query(path, &select_sql, &[], max_rows, SYNC_MAX_BYTES)?;
            let cell_rows: Vec<Vec<CellValue>> = queried
                .rows
                .iter()
                .map(|r| r.iter().map(json_to_cell_value).collect())
                .collect();
            let sheet_name = unique_sheet_name(&table, &mut used_names);
            let sheet = build_sheet_from_grid(&queried.columns, &cell_rows);

            let pk_label = if !info.primary_keys.is_empty() {
                info.primary_keys.join(", ")
            } else if uses_rowid {
                "_rowid_".to_string()
            } else {
                "(none)".to_string()
            };
            let col_detail = info
                .columns
                .iter()
                .map(|(n, t)| if t.is_empty() { n.clone() } else { format!("{n}: {t}") })
                .collect::<Vec<_>>()
                .join(", ");

            schema_rows.push(vec![
                CellValue::Text(table.clone()),
                CellValue::Text(sheet_name.clone()),
                CellValue::Number(info.columns.len() as f64),
                CellValue::Number(cell_rows.len() as f64),
                CellValue::Text(pk_label),
                CellValue::Text(col_detail),
            ]);

            bindings.push(DbTableBinding {
                sheet_name: sheet_name.clone(),
                table_name: table,
                columns: queried.columns,
                primary_keys: info.primary_keys,
                uses_rowid,
                row_count: cell_rows.len(),
            });
            table_sheets.push((sheet_name, sheet));
        }

        // Also expose SQLite VIEWs (e.g. migrated Access SELECT queries) as read-only worksheets
        if let Ok(views_res) = sqlite_query(
            path,
            "SELECT name, sql FROM main.sqlite_schema WHERE type = 'view' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            &[],
            500,
            2 * 1024 * 1024,
        ) && !views_res.rows.is_empty()
        {
            let mut query_rows: Vec<Vec<CellValue>> = Vec::new();
            for vrow in &views_res.rows {
                let Some(vname) = vrow.first().and_then(|v| v.as_str()) else {
                    continue;
                };
                let vsql = vrow.get(1).and_then(|v| v.as_str()).unwrap_or("").to_string();
                query_rows.push(vec![
                    CellValue::Text(vname.to_string()),
                    CellValue::Text("view".to_string()),
                    CellValue::Text(vsql),
                ]);

                let select_sql = format!("SELECT * FROM {} LIMIT {}", quote_sqlite_ident(vname), max_rows);
                if let Ok(queried) = sqlite_query(path, &select_sql, &[], max_rows, SYNC_MAX_BYTES) {
                    let cell_rows: Vec<Vec<CellValue>> = queried
                        .rows
                        .iter()
                        .map(|r| r.iter().map(json_to_cell_value).collect())
                        .collect();
                    let sheet_name = unique_sheet_name(vname, &mut used_names);
                    let sheet = build_sheet_from_grid(&queried.columns, &cell_rows);
                    schema_rows.push(vec![
                        CellValue::Text(vname.to_string()),
                        CellValue::Text(sheet_name.clone()),
                        CellValue::Number(queried.columns.len() as f64),
                        CellValue::Number(cell_rows.len() as f64),
                        CellValue::Text("(view)".to_string()),
                        CellValue::Text(queried.columns.join(", ")),
                    ]);
                    table_sheets.push((sheet_name, sheet));
                }
            }
            if !query_rows.is_empty() {
                let q_headers = vec!["Name".to_string(), "Kind".to_string(), "SQL".to_string()];
                let q_sheet_name = unique_sheet_name("_Queries", &mut used_names);
                table_sheets.push((q_sheet_name, build_sheet_from_grid(&q_headers, &query_rows)));
            }
        }
    } else if is_jet_extension(path) {
        backend = DbBackend::Jet;
        let schema_json = jet_inspect_schema_with_password(path, password).ok();
        let tables = jet_tables_with_password(path, password)?;
        for table in tables {
            let max_cells = max_rows.saturating_mul(256).max(50_000);
            let qtable = read_jet_table_capped_with_password(
                path,
                &table,
                &[],
                max_rows,
                max_cells,
                16 * 1024 * 1024,
                password,
            )?;
            let headers: Vec<String> = qtable.columns.iter().map(|c| c.name.clone()).collect();
            let rows: Vec<Vec<CellValue>> = qtable.rows;
            let sheet_name = unique_sheet_name(&table, &mut used_names);
            let sheet = build_sheet_from_grid(&headers, &rows);

            let table_schema = schema_json
                .as_ref()
                .and_then(|s| s.get("tables"))
                .and_then(|t| t.as_array())
                .and_then(|arr| {
                    arr.iter()
                        .find(|entry| entry.get("name").and_then(|v| v.as_str()) == Some(&table))
                });
            let mut primary_keys: Vec<String> = table_schema
                .and_then(|entry| entry.get("indexes"))
                .and_then(|idxs| idxs.as_array())
                .and_then(|idxs| {
                    idxs.iter()
                        .find(|i| i.get("primary_key").and_then(|v| v.as_bool()) == Some(true))
                })
                .and_then(|pk| pk.get("columns"))
                .and_then(|cols| cols.as_array())
                .map(|cols| {
                    cols.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if primary_keys.is_empty()
                && let Some(auto_col) = table_schema
                    .and_then(|entry| entry.get("columns"))
                    .and_then(|cols| cols.as_array())
                    .and_then(|cols| {
                        cols.iter()
                            .find(|c| c.get("auto_number").and_then(|v| v.as_bool()) == Some(true))
                    })
                    .and_then(|c| c.get("name").and_then(|v| v.as_str()))
            {
                primary_keys.push(auto_col.to_string());
            }
            let pk_label = if primary_keys.is_empty() {
                "(none)".to_string()
            } else {
                primary_keys.join(", ")
            };

            let col_detail = qtable
                .columns
                .iter()
                .map(|c| format!("{}: {:?}", c.name, c.ty))
                .collect::<Vec<_>>()
                .join(", ");

            schema_rows.push(vec![
                CellValue::Text(table.clone()),
                CellValue::Text(sheet_name.clone()),
                CellValue::Number(headers.len() as f64),
                CellValue::Number(rows.len() as f64),
                CellValue::Text(pk_label),
                CellValue::Text(col_detail),
            ]);

            bindings.push(DbTableBinding {
                sheet_name: sheet_name.clone(),
                table_name: table,
                columns: headers,
                primary_keys,
                uses_rowid: false,
                row_count: rows.len(),
            });
            table_sheets.push((sheet_name, sheet));
        }

        // Linked tables are metadata only. The containing file cannot authorize
        // access to another local file; open the backend explicitly instead.
        if let Some(ref schema) = schema_json {
            if let Some(queries) = schema.get("queries").and_then(|v| v.as_array())
                && !queries.is_empty()
            {
                let q_headers = vec!["Name".to_string(), "Kind".to_string(), "SQL".to_string()];
                let q_rows: Vec<Vec<CellValue>> = queries
                    .iter()
                    .map(|q| {
                        let name = q.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let kind = q
                            .get("query_type")
                            .or_else(|| q.get("kind"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let sql = q.get("sql").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        vec![
                            CellValue::Text(name),
                            CellValue::Text(kind),
                            CellValue::Text(sql),
                        ]
                    })
                    .collect();
                let q_sheet_name = unique_sheet_name("_Queries", &mut used_names);
                table_sheets.push((q_sheet_name, build_sheet_from_grid(&q_headers, &q_rows)));
            }

            if let Some(forms) = schema.get("forms").and_then(|v| v.as_array())
                && !forms.is_empty()
            {
                let f_headers = vec!["Name".to_string(), "Type".to_string()];
                let f_rows: Vec<Vec<CellValue>> = forms
                    .iter()
                    .map(|f| {
                        if let Some(s) = f.as_str() {
                            vec![CellValue::Text(s.to_string()), CellValue::Text("Form/Report".to_string())]
                        } else {
                            let name = f.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                            let ty = f
                                .get("object_type")
                                .or_else(|| f.get("type"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("Form/Report")
                                .to_string();
                            vec![CellValue::Text(name), CellValue::Text(ty)]
                        }
                    })
                    .collect();
                let f_sheet_name = unique_sheet_name("_Forms", &mut used_names);
                table_sheets.push((f_sheet_name, build_sheet_from_grid(&f_headers, &f_rows)));
            }

            if let Ok(vba) = jet_inspect_vba_with_password(path, None, password)
                && let Some(modules) = vba.get("modules").and_then(|v| v.as_array())
                && !modules.is_empty()
            {
                let v_headers = vec!["Module".to_string(), "Kind".to_string(), "Lines".to_string(), "Source".to_string()];
                let v_rows: Vec<Vec<CellValue>> = modules
                    .iter()
                    .map(|m| {
                        let name = m.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let kind = m
                            .get("module_type")
                            .or_else(|| m.get("kind"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let code = m
                            .get("source")
                            .or_else(|| m.get("code"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let lines = code.lines().count() as f64;
                        let truncated: String = code.chars().take(4_000).collect();
                        vec![
                            CellValue::Text(name),
                            CellValue::Text(kind),
                            CellValue::Number(lines),
                            CellValue::Text(truncated),
                        ]
                    })
                    .collect();
                let v_sheet_name = unique_sheet_name("_VBA", &mut used_names);
                table_sheets.push((v_sheet_name, build_sheet_from_grid(&v_headers, &v_rows)));
            }

            if let Some(linked) = schema.get("linked_tables").and_then(|v| v.as_array())
                && !linked.is_empty()
            {
                let l_headers = vec![
                    "Name".to_string(),
                    "Kind".to_string(),
                    "Database".to_string(),
                    "Connect".to_string(),
                    "ForeignName".to_string(),
                ];
                let l_rows: Vec<Vec<CellValue>> = linked
                    .iter()
                    .map(|l| {
                        let s = |k: &str| l.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
                        vec![
                            CellValue::Text(s("name")),
                            CellValue::Text(s("kind")),
                            CellValue::Text(s("database")),
                            CellValue::Text(s("connect")),
                            CellValue::Text(s("foreign_name")),
                        ]
                    })
                    .collect();
                let l_sheet_name = unique_sheet_name("_LinkedTables", &mut used_names);
                table_sheets.push((l_sheet_name, build_sheet_from_grid(&l_headers, &l_rows)));
            }
        }
    } else if is_dbf_extension(path) {
        backend = DbBackend::Dbf;
        let schema = dbf_inspect_schema(path)?;
        let table_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("dbf_table")
            .to_string();
        let mut headers: Vec<String> = Vec::new();
        let mut rows: Vec<Vec<CellValue>> = Vec::new();
        visit_dbf(path, &[], false, |cols, row_opt| {
            if headers.is_empty() {
                headers = cols.iter().map(|c| c.name.clone()).collect();
            }
            if let Some(row) = row_opt {
                if rows.len() < max_rows {
                    rows.push(row);
                }
            }
            Ok(())
        })?;
        let sheet_name = unique_sheet_name(&table_name, &mut used_names);
        let sheet = build_sheet_from_grid(&headers, &rows);
        let col_detail = schema
            .get("fields")
            .and_then(|f| f.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|f| {
                        let name = f.get("name").and_then(|v| v.as_str())?;
                        let ty = f.get("field_type").and_then(|v| v.as_str()).unwrap_or("");
                        Some(if ty.is_empty() { name.to_string() } else { format!("{name}: {ty}") })
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_else(|| headers.join(", "));

        schema_rows.push(vec![
            CellValue::Text(table_name.clone()),
            CellValue::Text(sheet_name.clone()),
            CellValue::Number(headers.len() as f64),
            CellValue::Number(rows.len() as f64),
            CellValue::Text("(none)".to_string()),
            CellValue::Text(col_detail),
        ]);

        bindings.push(DbTableBinding {
            sheet_name: sheet_name.clone(),
            table_name,
            columns: headers,
            primary_keys: Vec::new(),
            uses_rowid: false,
            row_count: rows.len(),
        });
        table_sheets.push((sheet_name, sheet));
    } else {
        return Err(format!("Unsupported database extension '.{ext}'"));
    }

    let schema_headers = vec![
        "Table".to_string(),
        "Sheet".to_string(),
        "Columns".to_string(),
        "Rows".to_string(),
        "PrimaryKey".to_string(),
        "ColumnDetail".to_string(),
    ];
    let schema_sheet = build_sheet_from_grid(&schema_headers, &schema_rows);
    add_sheet_to_presentation(
        &mut presentation,
        &mut workbook_sheets,
        "_Schema".to_string(),
        schema_sheet,
    );
    for (name, sheet) in table_sheets {
        add_sheet_to_presentation(&mut presentation, &mut workbook_sheets, name, sheet);
    }

    let workbook = Workbook {
        sheets: workbook_sheets,
        ..Default::default()
    };
    presentation.workbook = Some(Arc::new(workbook));

    let binding = DbWorkbookBinding {
        backend,
        path: path.to_path_buf(),
        tables: bindings,
    };
    Ok((presentation, binding))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum KeyAtom {
    Null,
    Int(i64),
    FloatBits(u64),
    Text(String),
    Bool(bool),
}

#[derive(Clone, Debug)]
enum OwnedScalar {
    Null,
    Int(i64),
    Float(f64),
    Text(String),
    Bool(bool),
}

impl OwnedScalar {
    fn from_cell(val: &CellValue) -> Self {
        match val {
            CellValue::Empty => Self::Null,
            CellValue::Number(n) => {
                if n.fract() == 0.0 && *n >= i64::MIN as f64 && *n <= i64::MAX as f64 {
                    Self::Int(*n as i64)
                } else {
                    Self::Float(*n)
                }
            }
            CellValue::Text(s) => Self::Text(s.clone()),
            CellValue::Bool(b) => Self::Bool(*b),
            CellValue::Error(e) => Self::Text(format!("{e:?}")),
        }
    }

    fn from_json(val: serde_json::Value) -> Self {
        match val {
            serde_json::Value::Null => Self::Null,
            serde_json::Value::Bool(b) => Self::Bool(b),
            serde_json::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Self::Int(i)
                } else if let Some(f) = n.as_f64() {
                    Self::Float(f)
                } else {
                    Self::Text(n.to_string())
                }
            }
            serde_json::Value::String(s) => Self::Text(s),
            other => Self::Text(other.to_string()),
        }
    }

    fn to_key_atom(&self) -> KeyAtom {
        match self {
            Self::Null => KeyAtom::Null,
            Self::Int(i) => KeyAtom::Int(*i),
            Self::Float(f) => {
                if f.fract() == 0.0 && *f >= i64::MIN as f64 && *f <= i64::MAX as f64 {
                    KeyAtom::Int(*f as i64)
                } else {
                    KeyAtom::FloatBits(f.to_bits())
                }
            }
            Self::Text(s) => KeyAtom::Text(s.clone()),
            Self::Bool(b) => KeyAtom::Bool(*b),
        }
    }

    fn as_sqlite_scalar(&self) -> Option<SqliteScalar<'_>> {
        match self {
            Self::Null => None,
            Self::Int(i) => Some(SqliteScalar::Integer(*i)),
            Self::Float(f) => Some(SqliteScalar::Real(*f)),
            Self::Text(s) => Some(SqliteScalar::Text(s.as_str())),
            Self::Bool(b) => Some(SqliteScalar::Integer(if *b { 1 } else { 0 })),
        }
    }

    fn same_value(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::Float(a), Self::Float(b)) => (a - b).abs() < 1e-12,
            (Self::Int(a), Self::Float(b)) | (Self::Float(b), Self::Int(a)) => ((*a as f64) - b).abs() < 1e-12,
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Bool(a), Self::Int(b)) | (Self::Int(b), Self::Bool(a)) => (*a as i64) == *b,
            _ => false,
        }
    }
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

fn excel_serial_to_iso(serial: f64) -> Option<String> {
    if !serial.is_finite() || !(1.0..=2_958_465.0).contains(&serial) {
        return None;
    }
    let whole_days = serial.floor() as i64;
    // Excel 1900 date system: serial 1 = 1900-01-01, with 1900 leap-year bug (serial 60 = 1900-02-29)
    // Days since Unix epoch (1970-01-01 = serial 25569):
    let unix_days = whole_days - 25_569;
    let (year, month, day) = civil_from_days(unix_days);
    let frac = serial - (whole_days as f64);
    if frac.abs() < 1e-9 {
        Some(format!("{year:04}-{month:02}-{day:02}"))
    } else {
        let total_secs = (frac * 86_400.0).round() as u32;
        let hh = (total_secs / 3600) % 24;
        let mm = (total_secs / 60) % 60;
        let ss = total_secs % 60;
        Some(format!("{year:04}-{month:02}-{day:02} {hh:02}:{mm:02}:{ss:02}"))
    }
}

fn is_date_like_sql_type(declared_type: &str) -> bool {
    let upper = declared_type.to_ascii_uppercase();
    upper.contains("DATE") || upper.contains("TIME")
}

impl OwnedScalar {
    fn from_cell_for_type(val: &CellValue, declared_type: &str) -> Self {
        if is_date_like_sql_type(declared_type)
            && let CellValue::Number(serial) = val
            && let Some(iso) = excel_serial_to_iso(*serial)
        {
            return Self::Text(iso);
        }
        Self::from_cell(val)
    }
}

fn sheet_grid_rows(sheet: &Sheet) -> (Vec<String>, Vec<(u32, Vec<CellValue>)>) {
    let mut row_map: BTreeMap<u32, BTreeMap<u32, CellValue>> = BTreeMap::new();
    let mut max_col = 0u32;
    for cell in sheet.cells.iter() {
        if matches!(cell.value, CellValue::Empty) {
            continue;
        }
        if cell.column > max_col {
            max_col = cell.column;
        }
        row_map.entry(cell.row).or_default().insert(cell.column, cell.value.clone());
    }

    let Some(header_map) = row_map.get(&0) else {
        return (Vec::new(), Vec::new());
    };
    let mut headers = Vec::new();
    let header_max_col = header_map.keys().copied().max().unwrap_or(0);
    let width = (header_max_col as usize + 1).max(max_col as usize + 1);
    for c in 0..=header_max_col {
        let name = header_map.get(&c).map(format_cell_value).unwrap_or_default();
        headers.push(name);
    }
    while headers.last().is_some_and(|h| h.is_empty()) {
        headers.pop();
    }
    let col_count = headers.len().min(width);
    let mut data_rows = Vec::new();
    for (&r, cols) in row_map.iter() {
        if r == 0 {
            continue;
        }
        let mut row = Vec::with_capacity(col_count);
        let mut any_non_empty = false;
        for c in 0..col_count {
            let v = cols.get(&(c as u32)).cloned().unwrap_or(CellValue::Empty);
            if !matches!(v, CellValue::Empty) {
                any_non_empty = true;
            }
            row.push(v);
        }
        if any_non_empty {
            data_rows.push((r + 1, row));
        }
    }
    (headers, data_rows)
}

fn find_sheet_by_name<'a>(presentation: &'a Presentation, target: &str) -> Option<(String, &'a Sheet)> {
    let wb = presentation.workbook.as_ref()?;
    for ws in &wb.sheets {
        if ws.name.eq_ignore_ascii_case(target) {
            if let Some(slide_id) = ws.slide {
                if let Some(slide) = presentation.slides.iter().find(|s| s.id == slide_id) {
                    for shape in &slide.shapes {
                        if let ShapeKind::Sheet(sheet) = &shape.kind {
                            return Some((ws.name.clone(), sheet.as_ref()));
                        }
                    }
                }
            }
        }
    }
    None
}

/// Phase B: Diff edited worksheet(s) in `presentation` against tables in `sqlite_path`
/// and apply updates and inserts atomically, preserving rows absent from the snapshot.
pub fn sync_workbook_to_sqlite(
    sqlite_path: &Path,
    presentation: &Presentation,
    table_filter: Option<&str>,
) -> Result<serde_json::Value, String> {
    sync_workbook_to_sqlite_with_deletions(sqlite_path, presentation, table_filter, false)
}

/// Only callers with complete, authoritative worksheets should enable deletion.
pub fn sync_workbook_to_sqlite_with_deletions(
    sqlite_path: &Path,
    presentation: &Presentation,
    table_filter: Option<&str>,
    delete_missing: bool,
) -> Result<serde_json::Value, String> {
    let db_tables = sqlite_tables(sqlite_path)?;
    let wb = presentation
        .workbook
        .as_ref()
        .ok_or_else(|| "Presentation is not a workbook".to_string())?;

    let mut targets: Vec<(String, String, &Sheet)> = Vec::new();
    if let Some(filter) = table_filter {
        let db_table = db_tables
            .iter()
            .find(|t| t.eq_ignore_ascii_case(filter))
            .cloned()
            .ok_or_else(|| format!("Table '{filter}' does not exist in SQLite database"))?;
        let (sheet_name, sheet) = find_sheet_by_name(presentation, &db_table)
            .or_else(|| find_sheet_by_name(presentation, filter))
            .ok_or_else(|| format!("Worksheet for table '{filter}' not found in workbook"))?;
        targets.push((sheet_name, db_table, sheet));
    } else {
        for ws in &wb.sheets {
            if ws.name.eq_ignore_ascii_case("_Schema") || ws.other {
                continue;
            }
            let Some(db_table) = db_tables.iter().find(|t| t.eq_ignore_ascii_case(&ws.name)).cloned() else {
                continue;
            };
            if let Some(slide_id) = ws.slide {
                if let Some(slide) = presentation.slides.iter().find(|s| s.id == slide_id) {
                    if let Some(sheet) = slide.shapes.iter().find_map(|s| match &s.kind {
                        ShapeKind::Sheet(sh) => Some(sh.as_ref()),
                        _ => None,
                    }) {
                        targets.push((ws.name.clone(), db_table, sheet));
                    }
                }
            }
        }
    }

    if targets.is_empty() {
        return Err("No matching database table worksheets found in workbook".to_string());
    }

    let mut total_inserted = 0usize;
    let mut total_updated = 0usize;
    let mut total_deleted = 0usize;
    let mut table_reports = Vec::new();

    // Collect all SQL statements + owned parameters across all target tables so the entire sync is atomic.
    let mut all_stmts: Vec<(String, Vec<OwnedScalar>)> = Vec::new();

    for (sheet_name, db_table, sheet) in targets {
        let info = inspect_sqlite_table_info(sqlite_path, &db_table)?;
        let (headers, sheet_rows) = sheet_grid_rows(sheet);
        if headers.is_empty() {
            return Err(format!("Worksheet '{sheet_name}' has no header row"));
        }

        let has_rowid_col = headers.iter().any(|h| h == "_rowid_");
        let db_col_set: HashSet<&str> = info.columns.iter().map(|(n, _)| n.as_str()).collect();

        let key_cols: Vec<String> = if !info.primary_keys.is_empty()
            && info.primary_keys.iter().all(|pk| headers.iter().any(|h| h == pk))
        {
            info.primary_keys.clone()
        } else if has_rowid_col && sqlite_table_has_rowid(sqlite_path, &db_table) {
            vec!["_rowid_".to_string()]
        } else {
            return Err(format!(
                "Table '{db_table}' has no matching primary key or '_rowid_' column in worksheet '{sheet_name}'"
            ));
        };

        let key_indices: Vec<usize> = key_cols
            .iter()
            .map(|k| headers.iter().position(|h| h == k).unwrap())
            .collect();

        let data_cols: Vec<(usize, String)> = headers
            .iter()
            .enumerate()
            .filter(|(_, h)| *h != "_rowid_" && db_col_set.contains(h.as_str()))
            .map(|(i, h)| (i, h.clone()))
            .collect();

        if data_cols.is_empty() {
            return Err(format!("Worksheet '{sheet_name}' has no columns matching table '{db_table}'"));
        }

        let select_cols_sql: Vec<String> = headers
            .iter()
            .filter(|h| *h == "_rowid_" || db_col_set.contains(h.as_str()))
            .map(|h| {
                if h == "_rowid_" {
                    "rowid AS \"_rowid_\"".to_string()
                } else {
                    quote_sqlite_ident(h)
                }
            })
            .collect();
        let active_headers: Vec<String> = headers
            .iter()
            .filter(|h| *h == "_rowid_" || db_col_set.contains(h.as_str()))
            .cloned()
            .collect();
        let active_indices: Vec<usize> = active_headers
            .iter()
            .map(|ah| headers.iter().position(|h| h == ah).unwrap())
            .collect();

        let select_sql = format!(
            "SELECT {} FROM {}",
            select_cols_sql.join(", "),
            quote_sqlite_ident(&db_table)
        );
        let existing = sqlite_query(sqlite_path, &select_sql, &[], SYNC_MAX_ROWS, SYNC_MAX_BYTES)?;
        if existing.truncated {
            return Err(format!("Table '{db_table}' exceeds the SQLite sync limits"));
        }

        let active_key_indices: Vec<usize> = key_cols
            .iter()
            .map(|k| active_headers.iter().position(|h| h == k).unwrap())
            .collect();

        let mut existing_by_key: HashMap<Vec<KeyAtom>, Vec<OwnedScalar>> = HashMap::new();
        for row in existing.rows {
            let scalars: Vec<OwnedScalar> = row.into_iter().map(OwnedScalar::from_json).collect();
            let key: Vec<KeyAtom> = active_key_indices
                .iter()
                .map(|&idx| scalars[idx].to_key_atom())
                .collect();
            existing_by_key.insert(key, scalars);
        }

        let mut seen_keys: HashSet<Vec<KeyAtom>> = HashSet::new();
        let mut inserted = 0usize;
        let mut updated = 0usize;
        let mut deleted = 0usize;
        let mut unchanged = 0usize;

        let where_clause = key_cols
            .iter()
            .map(|k| {
                if k == "_rowid_" {
                    "rowid = ?".to_string()
                } else {
                    format!("{} = ?", quote_sqlite_ident(k))
                }
            })
            .collect::<Vec<_>>()
            .join(" AND ");

        let col_type_map: HashMap<&str, &str> = info
            .columns
            .iter()
            .map(|(n, t)| (n.as_str(), t.as_str()))
            .collect();

        for (row_num, row) in &sheet_rows {
            let sheet_scalars: Vec<OwnedScalar> = active_indices
                .iter()
                .zip(active_headers.iter())
                .map(|(&idx, col_name)| {
                    let declared = col_type_map.get(col_name.as_str()).copied().unwrap_or("");
                    row.get(idx)
                        .map(|v| OwnedScalar::from_cell_for_type(v, declared))
                        .unwrap_or(OwnedScalar::Null)
                })
                .collect();

            for (pos, col_name) in active_headers.iter().enumerate() {
                if col_name != "_rowid_"
                    && info.not_null_cols.contains(col_name)
                    && matches!(sheet_scalars[pos], OwnedScalar::Null)
                {
                    let is_auto_pk = info.primary_keys.len() == 1
                        && info.primary_keys[0] == *col_name
                        && col_type_map
                            .get(col_name.as_str())
                            .is_some_and(|t| t.eq_ignore_ascii_case("INTEGER"));
                    if !is_auto_pk {
                        return Err(format!(
                            "Sheet '{sheet_name}' row {row_num}, column '{col_name}': NOT NULL constraint failed"
                        ));
                    }
                }
            }

            let key_scalars: Vec<OwnedScalar> = key_indices
                .iter()
                .map(|&idx| row.get(idx).map(OwnedScalar::from_cell).unwrap_or(OwnedScalar::Null))
                .collect();
            let key_atoms: Vec<KeyAtom> = key_scalars.iter().map(OwnedScalar::to_key_atom).collect();
            let all_null_key = key_atoms.iter().all(|k| matches!(k, KeyAtom::Null));

            if !all_null_key && let Some(existing_row) = existing_by_key.get(&key_atoms) {
                seen_keys.insert(key_atoms);
                let mut set_clauses = Vec::new();
                let mut params = Vec::new();
                for (pos, col_name) in active_headers.iter().enumerate() {
                    if col_name == "_rowid_" || key_cols.iter().any(|k| k == col_name) {
                        continue;
                    }
                    if !sheet_scalars[pos].same_value(&existing_row[pos]) {
                        set_clauses.push(format!("{} = ?", quote_sqlite_ident(col_name)));
                        params.push(sheet_scalars[pos].clone());
                    }
                }
                if set_clauses.is_empty() {
                    unchanged += 1;
                } else {
                    for ks in key_scalars {
                        params.push(ks);
                    }
                    let sql = format!(
                        "UPDATE {} SET {} WHERE {}",
                        quote_sqlite_ident(&db_table),
                        set_clauses.join(", "),
                        where_clause
                    );
                    all_stmts.push((sql, params));
                    updated += 1;
                }
            } else {
                let mut insert_cols = Vec::new();
                let mut placeholders = Vec::new();
                let mut params = Vec::new();
                for (pos, col_name) in active_headers.iter().enumerate() {
                    let is_auto_pk = info.primary_keys.len() == 1
                        && info.primary_keys[0] == *col_name
                        && col_type_map
                            .get(col_name.as_str())
                            .is_some_and(|t| t.eq_ignore_ascii_case("INTEGER"));
                    if (col_name == "_rowid_" || is_auto_pk)
                        && matches!(sheet_scalars[pos], OwnedScalar::Null)
                    {
                        continue;
                    }
                    if col_name == "_rowid_" {
                        insert_cols.push("rowid".to_string());
                    } else {
                        insert_cols.push(quote_sqlite_ident(col_name));
                    }
                    placeholders.push("?".to_string());
                    params.push(sheet_scalars[pos].clone());
                }
                let sql = format!(
                    "INSERT INTO {} ({}) VALUES ({})",
                    quote_sqlite_ident(&db_table),
                    insert_cols.join(", "),
                    placeholders.join(", ")
                );
                all_stmts.push((sql, params));
                inserted += 1;
            }
        }

        for (key_atoms, existing_row) in &existing_by_key {
            if delete_missing && !seen_keys.contains(key_atoms) {
                let mut params = Vec::new();
                for &idx in &active_key_indices {
                    params.push(existing_row[idx].clone());
                }
                let sql = format!(
                    "DELETE FROM {} WHERE {}",
                    quote_sqlite_ident(&db_table),
                    where_clause
                );
                all_stmts.push((sql, params));
                deleted += 1;
            }
        }

        total_inserted += inserted;
        total_updated += updated;
        total_deleted += deleted;
        table_reports.push(json!({
            "table": db_table,
            "sheet": sheet_name,
            "inserted": inserted,
            "updated": updated,
            "deleted": deleted,
            "unchanged": unchanged,
        }));
    }

    execute_workbook_statements(sqlite_path, &all_stmts)?;

    Ok(json!({
        "sqlite_path": sqlite_path.display().to_string(),
        "tables": table_reports,
        "total_inserted": total_inserted,
        "total_updated": total_updated,
        "total_deleted": total_deleted,
    }))
}

fn execute_workbook_statements(
    sqlite_path: &Path,
    statements: &[(String, Vec<OwnedScalar>)],
) -> Result<(), String> {
    if !statements.is_empty() {
        let bound = statements.iter().map(|(sql, params)| {
            let params = params.iter().map(OwnedScalar::as_sqlite_scalar).collect::<Vec<_>>();
            (sql.as_str(), params)
        });
        sqlite_execute_iter(sqlite_path, bound, true)?;
    }
    Ok(())
}

/// Convert an Access workbook into a new SQLite file, publishing only after
/// the visible edits have been applied successfully.
pub fn save_access_workbook_as_sqlite(
    source: &Path,
    destination: &Path,
    presentation: &Presentation,
) -> Result<(), String> {
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if std::fs::symlink_metadata(destination).is_ok() {
        return Err(format!("SQLite output already exists: {}", destination.display()));
    }
    let staging = tempfile::tempdir_in(parent).map_err(|error| error.to_string())?;
    let database = staging.path().join("workbook.sqlite");
    super::jet_source::jet_export_sqlite(source, &database, None, false)?;
    sync_workbook_to_sqlite(&database, presentation, None)?;
    tempfile::TempPath::try_from_path(database)
        .and_then(|path| path.persist_noclobber(destination).map_err(|error| error.error))
        .map_err(|error| error.to_string())
}

/// Export all non-metadata worksheets of a `Presentation` (`Kind::Workbook`) into a new SQLite file.
/// Used by `Save As .sqlite` in soraneDocs when saving a general workbook or edited Access workbook.
pub fn workbook_to_sqlite_file(
    sqlite_path: &Path,
    presentation: &Presentation,
) -> Result<serde_json::Value, String> {
    let wb = presentation
        .workbook
        .as_ref()
        .ok_or_else(|| "Presentation is not a workbook".to_string())?;
    if sqlite_path.exists() {
        std::fs::remove_file(sqlite_path).map_err(|e| format!("Failed to replace SQLite file: {e}"))?;
    }
    if let Some(parent) = sqlite_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Failed to create parent directory: {e}"))?;
    }

    let mut stmts: Vec<(String, Vec<OwnedScalar>)> = Vec::new();
    let mut exported_tables = Vec::new();

    for ws in &wb.sheets {
        if ws.other || ws.name.eq_ignore_ascii_case("_Schema") {
            continue;
        }
        let Some(slide_id) = ws.slide else {
            continue;
        };
        let Some(slide) = presentation.slides.iter().find(|s| s.id == slide_id) else {
            continue;
        };
        let Some(sheet) = slide.shapes.iter().find_map(|s| match &s.kind {
            ShapeKind::Sheet(sh) => Some(sh.as_ref()),
            _ => None,
        }) else {
            continue;
        };
        let (headers, rows) = sheet_grid_rows(sheet);
        if headers.is_empty() {
            continue;
        }

        let clean_headers: Vec<(usize, String)> = headers
            .iter()
            .enumerate()
            .filter(|(_, h)| !h.is_empty() && *h != "_rowid_")
            .map(|(i, h)| (i, h.clone()))
            .collect();
        if clean_headers.is_empty() {
            continue;
        }

        let col_defs: Vec<String> = clean_headers
            .iter()
            .map(|(_, h)| format!("{} TEXT", quote_sqlite_ident(h)))
            .collect();
        let create_sql = format!(
            "CREATE TABLE {} ({})",
            quote_sqlite_ident(&ws.name),
            col_defs.join(", ")
        );
        stmts.push((create_sql, Vec::new()));

        let insert_cols: Vec<String> = clean_headers
            .iter()
            .map(|(_, h)| quote_sqlite_ident(h))
            .collect();
        let placeholders = vec!["?"; clean_headers.len()].join(", ");
        let insert_sql = format!(
            "INSERT INTO {} ({}) VALUES ({})",
            quote_sqlite_ident(&ws.name),
            insert_cols.join(", "),
            placeholders
        );
        for (_, row) in &rows {
            let params: Vec<OwnedScalar> = clean_headers
                .iter()
                .map(|(idx, _)| row.get(*idx).map(OwnedScalar::from_cell).unwrap_or(OwnedScalar::Null))
                .collect();
            stmts.push((insert_sql.clone(), params));
        }

        exported_tables.push(json!({
            "table": ws.name,
            "columns": clean_headers.len(),
            "rows": rows.len(),
        }));
    }

    execute_workbook_statements(sqlite_path, &stmts)?;

    Ok(json!({
        "sqlite_path": sqlite_path.display().to_string(),
        "tables": exported_tables,
    }))
}

pub(super) fn escape_html_script_json(raw: &str) -> String {
    raw.replace('<', "\\u003c")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// Phase 4: Generate a self-contained interactive Web CRUD prototype (HTML + CSS + JS)
/// from a SQLite, Access, or dBase database. Supports Datasheet View, Access-style Form View
/// (single-record navigation), FK lookup dropdowns, `localStorage` persistence, and SQL patch export.
pub fn db_export_web_app(
    path: &Path,
    output: &Path,
    max_rows_per_table: usize,
    overwrite: bool,
) -> Result<serde_json::Value, String> {
    db_export_web_app_with_password(path, output, max_rows_per_table, overwrite, None)
}

/// Password-aware variant of [`db_export_web_app`] for encrypted Access databases.
pub fn db_export_web_app_with_password(
    path: &Path,
    output: &Path,
    max_rows_per_table: usize,
    overwrite: bool,
    password: Option<&str>,
) -> Result<serde_json::Value, String> {
    if output.exists() && !overwrite {
        return Err(format!(
            "Output file already exists: {} (pass overwrite=true to replace)",
            output.display()
        ));
    }
    let (presentation, binding) = db_to_workbook_with_password(path, max_rows_per_table, password)?;
    let mut table_payloads = Vec::new();
    let wb = presentation
        .workbook
        .as_ref()
        .ok_or_else(|| "Internal error: missing workbook".to_string())?;

    // Collect foreign key mappings: table -> { col -> { refTable, refCol } }
    let mut fk_by_table: HashMap<String, serde_json::Map<String, serde_json::Value>> = HashMap::new();
    match binding.backend {
        DbBackend::Sqlite => {
            for tbl in &binding.tables {
                let fk_sql = format!(
                    "SELECT \"from\", \"table\", \"to\" FROM pragma_foreign_key_list('{}')",
                    tbl.table_name.replace('\'', "''")
                );
                if let Ok(fk_res) = sqlite_query(path, &fk_sql, &[], 500, 1024 * 1024) {
                    let mut map = serde_json::Map::new();
                    for row in &fk_res.rows {
                        if let (Some(from_col), Some(ref_tbl), Some(ref_col)) = (
                            row.first().and_then(|v| v.as_str()),
                            row.get(1).and_then(|v| v.as_str()),
                            row.get(2).and_then(|v| v.as_str()),
                        ) {
                            map.insert(
                                from_col.to_string(),
                                json!({ "refTable": ref_tbl, "refCol": ref_col }),
                            );
                        }
                    }
                    if !map.is_empty() {
                        fk_by_table.insert(tbl.table_name.clone(), map);
                    }
                }
            }
        }
        DbBackend::Jet => {
            if let Ok(schema) = jet_inspect_schema_with_password(path, password)
                && let Some(rels) = schema.get("relationships").and_then(|v| v.as_array())
            {
                for rel in rels {
                    let Some(from_tbl) = rel.get("from_table").and_then(|v| v.as_str()) else { continue };
                    let Some(to_tbl) = rel.get("to_table").and_then(|v| v.as_str()) else { continue };
                    if let Some(cols) = rel.get("columns").and_then(|v| v.as_array()) {
                        for pair in cols {
                            if let (Some(fc_s), Some(tc_s)) = (
                                pair.get("from").and_then(|v| v.as_str()),
                                pair.get("to").and_then(|v| v.as_str()),
                            ) {
                                fk_by_table
                                    .entry(from_tbl.to_string())
                                    .or_default()
                                    .insert(fc_s.to_string(), json!({ "refTable": to_tbl, "refCol": tc_s }));
                            }
                        }
                    } else if let (Some(from_cols), Some(to_cols)) = (
                        rel.get("from_columns").and_then(|v| v.as_array()),
                        rel.get("to_columns").and_then(|v| v.as_array()),
                    ) {
                        for (fc, tc) in from_cols.iter().zip(to_cols.iter()) {
                            if let (Some(fc_s), Some(tc_s)) = (fc.as_str(), tc.as_str()) {
                                fk_by_table
                                    .entry(from_tbl.to_string())
                                    .or_default()
                                    .insert(fc_s.to_string(), json!({ "refTable": to_tbl, "refCol": tc_s }));
                            }
                        }
                    }
                }
            }
        }
        DbBackend::Dbf => {}
    }

    let mut form_layouts_by_table: HashMap<String, serde_json::Value> = HashMap::new();
    if binding.backend == DbBackend::Jet
        && let Ok(bundle) = jet_export_bundle_with_password(path, JetBundleMode::Metadata, 0, password)
        && let Some(forms) = bundle.get("forms").and_then(|v| v.as_array())
    {
        for form in forms {
            let Some(rec_src) = form
                .get("named_properties")
                .and_then(|np| np.get("RecordSource"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if let Some(controls) = form.get("controls").and_then(|v| v.as_array()) {
                let mut fields: Vec<serde_json::Value> = Vec::new();
                for ctrl in controls {
                    let layout = ctrl.get("layout");
                    let src = layout
                        .and_then(|l| l.get("control_source"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && !s.starts_with('='));
                    let Some(col_name) = src else { continue };
                    let caption = layout
                        .and_then(|l| l.get("caption"))
                        .and_then(|v| v.as_str())
                        .or_else(|| ctrl.get("name").and_then(|v| v.as_str()))
                        .unwrap_or(col_name);
                    fields.push(json!({
                        "column": col_name,
                        "label": caption,
                        "top": layout.and_then(|l| l.get("top_px")).and_then(|v| v.as_f64()).unwrap_or(0.0),
                        "left": layout.and_then(|l| l.get("left_px")).and_then(|v| v.as_f64()).unwrap_or(0.0),
                    }));
                }
                if !fields.is_empty() {
                    form_layouts_by_table.entry(rec_src.to_ascii_lowercase()).or_insert_with(|| {
                        json!({
                            "formName": form.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                            "fields": fields,
                        })
                    });
                }
            }
        }
    }

    let mut views_payload: Vec<serde_json::Value> = Vec::new();
    if binding.backend == DbBackend::Sqlite
        && let Ok(views_res) = sqlite_query(
            path,
            "SELECT name, sql FROM main.sqlite_schema WHERE type = 'view' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            &[],
            200,
            2 * 1024 * 1024,
        )
    {
        for vrow in &views_res.rows {
            let Some(vname) = vrow.first().and_then(|v| v.as_str()) else { continue };
            let vsql = vrow.get(1).and_then(|v| v.as_str()).unwrap_or("");
            let sql_exec = format!("SELECT * FROM {} LIMIT {}", quote_sqlite_ident(vname), max_rows_per_table.max(1).min(5_000));
            if let Ok(q) = sqlite_query(path, &sql_exec, &[], max_rows_per_table.max(1).min(5_000), SYNC_MAX_BYTES) {
                views_payload.push(json!({
                    "name": vname,
                    "sql": vsql,
                    "columns": q.columns,
                    "rows": q.rows,
                }));
            }
        }
    }

    for tbl in &binding.tables {
        let Some(ws) = wb.sheets.iter().find(|s| s.name == tbl.sheet_name) else {
            continue;
        };
        let Some(slide_id) = ws.slide else {
            continue;
        };
        let Some(slide) = presentation.slides.iter().find(|s| s.id == slide_id) else {
            continue;
        };
        let Some(sheet) = slide.shapes.iter().find_map(|s| match &s.kind {
            ShapeKind::Sheet(sh) => Some(sh.as_ref()),
            _ => None,
        }) else {
            continue;
        };
        let (headers, rows) = sheet_grid_rows(sheet);
        let json_rows: Vec<Vec<serde_json::Value>> = rows
            .into_iter()
            .map(|(_, row)| {
                row.into_iter()
                    .map(|v| match v {
                        CellValue::Empty => serde_json::Value::Null,
                        CellValue::Number(n) => {
                            if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
                                json!(n as i64)
                            } else {
                                json!(n)
                            }
                        }
                        CellValue::Text(s) => json!(s),
                        CellValue::Bool(b) => json!(b),
                        CellValue::Error(e) => json!(format!("{e:?}")),
                    })
                    .collect()
            })
            .collect();
        let fks = fk_by_table.get(&tbl.table_name).cloned().unwrap_or_default();
        let form_layout = form_layouts_by_table
            .get(&tbl.table_name.to_ascii_lowercase())
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        table_payloads.push(json!({
            "name": tbl.table_name,
            "columns": headers,
            "primaryKeys": tbl.primary_keys,
            "usesRowid": tbl.uses_rowid,
            "foreignKeys": fks,
            "formLayout": form_layout,
            "rows": json_rows,
        }));
    }

    let db_title = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Database");
    let data_json = escape_html_script_json(
        &serde_json::to_string(&json!({
            "title": db_title,
            "backend": binding.backend.as_str(),
            "tables": table_payloads,
            "views": views_payload,
        }))
        .map_err(|e| e.to_string())?,
    );

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="ja">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{db_title} - Web CRUD Prototype</title>
<style>
  :root {{ --bg:#f5f7fb; --card:#fff; --border:#dce3ee; --accent:#2563eb; --text:#1e293b; --muted:#64748b; --danger:#dc2626; }}
  * {{ box-sizing:border-box; }}
  body {{ margin:0; font-family:system-ui,-apple-system,sans-serif; background:var(--bg); color:var(--text); display:flex; height:100vh; }}
  aside {{ width:240px; background:#0f172a; color:#e2e8f0; padding:16px; overflow-y:auto; flex-shrink:0; }}
  aside h1 {{ font-size:15px; margin:0 0 4px; color:#fff; word-break:break-all; }}
  aside .sub {{ font-size:12px; color:#94a3b8; margin-bottom:16px; }}
  .nav-btn {{ display:flex; justify-content:space-between; width:100%; padding:8px 10px; margin-bottom:4px; border:none; border-radius:6px; background:transparent; color:#cbd5e1; cursor:pointer; text-align:left; font-size:13px; }}
  .nav-btn:hover {{ background:#1e293b; }}
  .nav-btn.active {{ background:var(--accent); color:#fff; font-weight:600; }}
  main {{ flex:1; display:flex; flex-direction:column; min-width:0; }}
  header {{ background:var(--card); border-bottom:1px solid var(--border); padding:12px 20px; display:flex; gap:10px; align-items:center; flex-wrap:wrap; }}
  header input {{ padding:7px 10px; border:1px solid var(--border); border-radius:6px; min-width:200px; }}
  button.btn {{ padding:7px 12px; border:1px solid var(--border); border-radius:6px; background:#fff; cursor:pointer; font-size:13px; }}
  button.btn.primary {{ background:var(--accent); color:#fff; border-color:var(--accent); }}
  button.btn.active {{ background:#dbeafe; border-color:var(--accent); color:var(--accent); font-weight:600; }}
  button.btn.danger {{ color:var(--danger); border-color:#fecaca; }}
  .table-wrap {{ flex:1; overflow:auto; padding:16px 20px; }}
  table {{ width:100%; border-collapse:collapse; background:var(--card); border:1px solid var(--border); font-size:13px; }}
  th, td {{ border:1px solid var(--border); padding:6px 10px; text-align:left; max-width:280px; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }}
  th {{ background:#f1f5f9; position:sticky; top:0; font-weight:600; }}
  td input, td select {{ width:100%; border:1px solid transparent; background:transparent; font:inherit; padding:2px 4px; }}
  td input:focus, td select:focus {{ border-color:var(--accent); background:#eff6ff; outline:none; }}
  .form-card {{ max-width:680px; background:var(--card); border:1px solid var(--border); border-radius:10px; padding:20px; }}
  .form-nav {{ display:flex; gap:8px; align-items:center; margin-bottom:16px; padding-bottom:12px; border-bottom:1px solid var(--border); }}
  .form-field {{ display:grid; grid-template-columns:180px 1fr; gap:12px; align-items:center; margin-bottom:10px; }}
  .form-field label {{ font-size:13px; font-weight:600; color:var(--muted); text-align:right; }}
  .form-field input, .form-field select {{ padding:7px 10px; border:1px solid var(--border); border-radius:6px; font:inherit; width:100%; }}
  dialog {{ border:1px solid var(--border); border-radius:10px; padding:20px; max-width:560px; width:90%; }}
  pre {{ background:#0f172a; color:#e2e8f0; padding:12px; border-radius:6px; overflow:auto; max-height:320px; font-size:12px; }}
</style>
</head>
<body>
<aside>
  <h1 id="db-title"></h1>
  <div class="sub" id="db-sub"></div>
  <div id="nav"></div>
</aside>
<main>
  <header>
    <strong id="table-title"></strong>
    <button class="btn active" id="mode-grid">データシート</button>
    <button class="btn" id="mode-form">フォームビュー</button>
    <input id="search" type="search" placeholder="検索...">
    <button class="btn primary" id="add-row">+ 行を追加</button>
    <button class="btn" id="export-sql">SQL パッチ出力</button>
    <button class="btn" id="reset-local">初期データに戻す</button>
  </header>
  <div class="table-wrap" id="view-root"></div>
</main>
<dialog id="sql-dialog">
  <h3 style="margin-top:0">SQLite 変更パッチ</h3>
  <pre id="sql-out"></pre>
  <div style="text-align:right;margin-top:12px"><button class="btn" onclick="document.getElementById('sql-dialog').close()">閉じる</button></div>
</dialog>
<script>
const INITIAL = {data_json};
const STORE_KEY = "sorane_crud_v2_" + INITIAL.title;
const baseline = JSON.stringify(INITIAL);
const initialState = () => INITIAL.tables.map(t => ({{
  rows: t.rows.map((values, originalIndex) => ({{ values: [...values], originalIndex }})),
}}));
let state = initialState();
try {{
  const saved = JSON.parse(localStorage.getItem(STORE_KEY) || "null");
  if (saved?.baseline === baseline && Array.isArray(saved.state)) state = saved.state;
}} catch {{ /* The editor still works without local storage. */ }}
let activeIdx = 0;
let viewMode = "grid";
let formRowIdx = 0;

function save() {{
  try {{ localStorage.setItem(STORE_KEY, JSON.stringify({{ baseline, state }})); }}
  catch {{ /* Keep edits in memory when storage is unavailable or full. */ }}
}}
function sqlIdentifier(name) {{ return '"' + name.replace(/"/g, '""') + '"'; }}
function sqlValue(value) {{
  if (value === null) return "NULL";
  if (typeof value === "number" && Number.isFinite(value)) return String(value);
  if (typeof value === "boolean") return value ? "1" : "0";
  if (typeof value === "string" && !value.includes("\0")) return "'" + value.replace(/'/g, "''") + "'";
  throw new Error("SQLに出力できない値が含まれています。");
}}
function keyIndices(table) {{
  const keys = table.usesRowid ? ["_rowid_"] : table.primaryKeys;
  return keys.map(name => {{
    const index = table.columns.findIndex(column => column.toLowerCase() === name.toLowerCase());
    return index === table.columns.findLastIndex(column => column.toLowerCase() === name.toLowerCase()) ? index : -1;
  }});
}}
function rowPredicate(table, values) {{
  const indices = keyIndices(table);
  if ((table.usesRowid && table.columns.some(c => c.toLowerCase() === "rowid")) ||
    indices.length === 0 || indices.some(i => i < 0 || values[i] == null ||
    (typeof values[i] === "number" && Number.isInteger(values[i]) && !Number.isSafeInteger(values[i])))) {{
    throw new Error("元の行を一意に指定できないため、変更をSQLに出力できません。");
  }}
  const key = indices.map(i => {{
    const name = table.usesRowid ? "rowid" : table.columns[i];
    return `${{sqlIdentifier(name)}} IS ${{sqlValue(values[i])}}`;
  }}).join(" AND ");
  const name = sqlIdentifier(table.name);
  return `${{key}} AND (SELECT count(*) FROM ${{name}} WHERE ${{key}}) = 1`;
}}
function fkOptions(colName, fkMap) {{
  const fk = fkMap && fkMap[colName];
  if (!fk) return null;
  const refIdx = INITIAL.tables.findIndex(t => t.name.toLowerCase() === fk.refTable.toLowerCase());
  if (refIdx < 0) return null;
  const refMeta = INITIAL.tables[refIdx];
  const refRows = state[refIdx] ? state[refIdx].rows : [];
  const colIdx = refMeta.columns.findIndex(c => c.toLowerCase() === fk.refCol.toLowerCase());
  if (colIdx < 0) return null;
  const labelIdx = refMeta.columns.findIndex((c, i) => i !== colIdx && c !== "_rowid_");
  return refRows.map(r => ({{
    value: r.values[colIdx] ?? "",
    label: labelIdx >= 0 && r.values[labelIdx] != null ? `${{r.values[colIdx]}} (${{r.values[labelIdx]}})` : String(r.values[colIdx] ?? "")
  }}));
}}
function makeCellEditor(row, cIdx, colName, fkMap, disabled) {{
  const opts = fkOptions(colName, fkMap);
  if (opts && opts.length > 0 && !disabled) {{
    const sel = document.createElement("select");
    const emptyOpt = document.createElement("option");
    emptyOpt.value = ""; emptyOpt.textContent = "(選択...)";
    sel.appendChild(emptyOpt);
    const cur = String(row[cIdx] ?? "");
    let matched = cur === "";
    opts.forEach(o => {{
      const opt = document.createElement("option");
      opt.value = String(o.value); opt.textContent = o.label;
      if (String(o.value) === cur) {{ opt.selected = true; matched = true; }}
      sel.appendChild(opt);
    }});
    if (!matched) {{
      const extra = document.createElement("option");
      extra.value = cur; extra.textContent = cur; extra.selected = true;
      sel.appendChild(extra);
    }}
    sel.onchange = () => {{ row[cIdx] = sel.value; save(); }};
    return sel;
  }}
  const inp = document.createElement("input");
  inp.value = row[cIdx] ?? "";
  inp.disabled = !!disabled;
  inp.onchange = () => {{ row[cIdx] = inp.value; save(); }};
  return inp;
}}
let activeKind = "table";
let activeViewIdx = 0;

function renderNav() {{
  document.getElementById("db-title").textContent = INITIAL.title;
  document.getElementById("db-sub").textContent = "Backend: " + INITIAL.backend + " (Access Compat CRUD)";
  const nav = document.getElementById("nav");
  nav.innerHTML = "";
  INITIAL.tables.forEach((t, i) => {{
    const b = document.createElement("button");
    b.className = "nav-btn" + (activeKind === "table" && i === activeIdx ? " active" : "");
    const label = document.createElement("span");
    label.textContent = t.name;
    const count = document.createElement("span");
    count.textContent = String(state[i].rows.length);
    b.append(label, count);
    b.onclick = () => {{ activeKind = "table"; activeIdx = i; formRowIdx = 0; renderNav(); renderView(); }};
    nav.appendChild(b);
  }});
  if (Array.isArray(INITIAL.views) && INITIAL.views.length > 0) {{
    const sep = document.createElement("div");
    sep.style.cssText = "font-size:11px;color:#94a3b8;margin:14px 4px 6px;text-transform:uppercase;letter-spacing:0.05em;";
    sep.textContent = "クエリ / ビュー (閲覧専用)";
    nav.appendChild(sep);
    INITIAL.views.forEach((v, i) => {{
      const b = document.createElement("button");
      b.className = "nav-btn" + (activeKind === "view" && i === activeViewIdx ? " active" : "");
      const label = document.createElement("span");
      label.textContent = v.name;
      const count = document.createElement("span");
      count.textContent = String(v.rows.length);
      b.append(label, count);
      b.onclick = () => {{ activeKind = "view"; activeViewIdx = i; renderNav(); renderView(); }};
      nav.appendChild(b);
    }});
  }}
}}
function renderView() {{
  const isView = activeKind === "view";
  document.getElementById("mode-grid").style.display = isView ? "none" : "";
  document.getElementById("mode-form").style.display = isView ? "none" : "";
  document.getElementById("add-row").style.display = isView ? "none" : "";
  if (isView) {{ renderQueryView(); return; }}
  document.getElementById("mode-grid").className = "btn" + (viewMode === "grid" ? " active" : "");
  document.getElementById("mode-form").className = "btn" + (viewMode === "form" ? " active" : "");
  if (viewMode === "form") renderForm(); else renderGrid();
}}
function renderQueryView() {{
  const v = INITIAL.views && INITIAL.views[activeViewIdx];
  if (!v) return;
  document.getElementById("table-title").textContent = v.name + " (ビュー・閲覧専用)";
  const q = document.getElementById("search").value.trim().toLowerCase();
  const root = document.getElementById("view-root");
  root.innerHTML = "";
  if (v.sql) {{
    const sqlBox = document.createElement("pre");
    sqlBox.style.marginTop = "0";
    sqlBox.textContent = v.sql;
    root.appendChild(sqlBox);
  }}
  const grid = document.createElement("table");
  const thead = document.createElement("thead");
  const hr = document.createElement("tr");
  v.columns.forEach(c => {{ const th = document.createElement("th"); th.textContent = c; hr.appendChild(th); }});
  thead.appendChild(hr); grid.appendChild(thead);
  const tbody = document.createElement("tbody");
  v.rows.forEach(row => {{
    if (q && !row.some(val => String(val ?? "").toLowerCase().includes(q))) return;
    const tr = document.createElement("tr");
    row.forEach(val => {{ const td = document.createElement("td"); td.textContent = val == null ? "" : String(val); tr.appendChild(td); }});
    tbody.appendChild(tr);
  }});
  grid.appendChild(tbody);
  root.appendChild(grid);
}}
function renderGrid() {{
  const t = INITIAL.tables[activeIdx];
  if (!t) return;
  const rows = state[activeIdx].rows;
  const keys = keyIndices(t);
  document.getElementById("table-title").textContent = t.name;
  const q = document.getElementById("search").value.trim().toLowerCase();
  const root = document.getElementById("view-root");
  root.innerHTML = "";
  const grid = document.createElement("table");
  const thead = document.createElement("thead");
  const hr = document.createElement("tr");
  t.columns.forEach(c => {{ const th = document.createElement("th"); th.textContent = c; hr.appendChild(th); }});
  const thOp = document.createElement("th"); thOp.textContent = "操作"; hr.appendChild(thOp);
  thead.appendChild(hr); grid.appendChild(thead);
  const tbody = document.createElement("tbody");
  rows.forEach(({{ values: row, originalIndex }}, rIdx) => {{
    if (q && !row.some(v => String(v ?? "").toLowerCase().includes(q))) return;
    const tr = document.createElement("tr");
    t.columns.forEach((colName, cIdx) => {{
      const td = document.createElement("td");
      const disabled = (t.usesRowid && cIdx === keys[0]) || (originalIndex !== null && keys.includes(cIdx));
      td.appendChild(makeCellEditor(row, cIdx, colName, t.foreignKeys, disabled));
      tr.appendChild(td);
    }});
    const tdOp = document.createElement("td");
    const openF = document.createElement("button");
    openF.className = "btn"; openF.textContent = "フォーム"; openF.style.marginRight = "4px";
    openF.onclick = () => {{ formRowIdx = rIdx; viewMode = "form"; renderView(); }};
    const del = document.createElement("button");
    del.className = "btn danger"; del.textContent = "削除";
    del.onclick = () => {{ rows.splice(rIdx, 1); save(); renderNav(); renderView(); }};
    tdOp.appendChild(openF); tdOp.appendChild(del); tr.appendChild(tdOp);
    tbody.appendChild(tr);
  }});
  grid.appendChild(tbody);
  root.appendChild(grid);
}}
function renderForm() {{
  const t = INITIAL.tables[activeIdx];
  if (!t) return;
  const rows = state[activeIdx].rows;
  const keys = keyIndices(t);
  const formTitle = t.formLayout && t.formLayout.formName ? `${{t.name}} — ${{t.formLayout.formName}}` : `${{t.name}} (フォームビュー)`;
  document.getElementById("table-title").textContent = formTitle;
  const root = document.getElementById("view-root");
  root.innerHTML = "";
  const card = document.createElement("div");
  card.className = "form-card";
  if (rows.length === 0) {{
    card.innerHTML = "<p>レコードがありません。「+ 行を追加」で作成してください。</p>";
    root.appendChild(card); return;
  }}
  if (formRowIdx >= rows.length) formRowIdx = rows.length - 1;
  if (formRowIdx < 0) formRowIdx = 0;
  const nav = document.createElement("div");
  nav.className = "form-nav";
  const prev = document.createElement("button"); prev.className = "btn"; prev.textContent = "◀ 前へ";
  prev.disabled = formRowIdx === 0;
  prev.onclick = () => {{ formRowIdx--; renderForm(); }};
  const info = document.createElement("span"); info.textContent = `レコード ${{formRowIdx + 1}} / ${{rows.length}}`;
  const next = document.createElement("button"); next.className = "btn"; next.textContent = "次へ ▶";
  next.disabled = formRowIdx >= rows.length - 1;
  next.onclick = () => {{ formRowIdx++; renderForm(); }};
  const del = document.createElement("button"); del.className = "btn danger"; del.textContent = "この行を削除"; del.style.marginLeft = "auto";
  del.onclick = () => {{ rows.splice(formRowIdx, 1); save(); renderNav(); renderForm(); }};
  nav.append(prev, info, next, del);
  card.appendChild(nav);
  const {{ values: row, originalIndex }} = rows[formRowIdx];
  const orderedFields = [];
  const usedCols = new Set();
  if (t.formLayout && Array.isArray(t.formLayout.fields)) {{
    t.formLayout.fields.forEach(f => {{
      const cIdx = t.columns.findIndex(c => c.toLowerCase() === String(f.column || "").toLowerCase());
      if (cIdx >= 0 && !usedCols.has(cIdx)) {{
        usedCols.add(cIdx);
        orderedFields.push({{ cIdx, colName: t.columns[cIdx], label: f.label || t.columns[cIdx] }});
      }}
    }});
  }}
  t.columns.forEach((colName, cIdx) => {{
    if (!usedCols.has(cIdx)) orderedFields.push({{ cIdx, colName, label: colName }});
  }});
  orderedFields.forEach(({{ cIdx, colName, label }}) => {{
    const field = document.createElement("div"); field.className = "form-field";
    const lbl = document.createElement("label"); lbl.textContent = label;
    const disabled = (t.usesRowid && cIdx === keys[0]) || (originalIndex !== null && keys.includes(cIdx));
    field.appendChild(lbl);
    field.appendChild(makeCellEditor(row, cIdx, colName, t.foreignKeys, disabled));
    card.appendChild(field);
  }});
  root.appendChild(card);
}}
document.getElementById("mode-grid").onclick = () => {{ viewMode = "grid"; renderView(); }};
document.getElementById("mode-form").onclick = () => {{ viewMode = "form"; renderView(); }};
document.getElementById("search").oninput = () => {{ if (viewMode === "grid") renderGrid(); }};
document.getElementById("add-row").onclick = () => {{
  const t = INITIAL.tables[activeIdx];
  if (!t) return;
  state[activeIdx].rows.push({{ values: t.columns.map(() => null), originalIndex: null }});
  formRowIdx = state[activeIdx].rows.length - 1;
  save(); renderNav(); renderView();
}};
document.getElementById("reset-local").onclick = () => {{
  state = initialState();
  formRowIdx = 0;
  save();
  renderNav(); renderView();
}};
document.getElementById("export-sql").onclick = () => {{
  const output = document.getElementById("sql-out");
  try {{
    const lines = ["BEGIN TRANSACTION;"];
    INITIAL.tables.forEach((table, i) => {{
      const name = sqlIdentifier(table.name);
      const columns = table.columns.map((column, i) => ({{ column, i }}))
        .filter(({{ column }}) => !table.usesRowid || column !== "_rowid_");
      const retained = new Set();
      const inserts = [];
      for (const {{ values, originalIndex }} of state[i].rows) {{
        if (originalIndex === null) {{
          const provided = columns.filter(({{ i }}) => values[i] !== null);
          if (provided.length === 0) inserts.push(`INSERT INTO ${{name}} DEFAULT VALUES;`);
          else inserts.push(`INSERT INTO ${{name}} (${{provided.map(c => sqlIdentifier(c.column)).join(", ")}}) VALUES (${{provided.map(c => sqlValue(values[c.i])).join(", ")}});`);
          continue;
        }}
        retained.add(originalIndex);
        const original = table.rows[originalIndex];
        const changes = columns.filter(({{ i }}) => values[i] !== original[i]);
        if (changes.length > 0) {{
          const assignments = changes.map(c => `${{sqlIdentifier(c.column)}} = ${{sqlValue(values[c.i])}}`);
          lines.push(`UPDATE ${{name}} SET ${{assignments.join(", ")}} WHERE ${{rowPredicate(table, original)}};`);
        }}
      }}
      table.rows.forEach((original, index) => {{
        if (!retained.has(index)) lines.push(`DELETE FROM ${{name}} WHERE ${{rowPredicate(table, original)}};`);
      }});
      lines.push(...inserts);
    }});
    lines.push("COMMIT;");
    output.textContent = lines.join("\n");
  }} catch (error) {{
    output.textContent = error.message;
  }}
  document.getElementById("sql-dialog").showModal();
}};
renderNav(); renderView();
</script>
</body>
</html>
"#
    );

    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Failed to create parent directory: {e}"))?;
    }
    std::fs::write(output, html.as_bytes()).map_err(|e| format!("Failed to write Web app HTML: {e}"))?;

    Ok(json!({
        "output": output.display().to_string(),
        "backend": binding.backend.as_str(),
        "table_count": binding.tables.len(),
        "bytes": html.len(),
    }))
}

/// Export Access forms/reports with bound record data as a printable `@media print` HTML report template.
pub fn jet_export_reports_html(
    path: &Path,
    output: &Path,
    report_name: Option<&str>,
    max_rows: usize,
    overwrite: bool,
    password: Option<&str>,
) -> Result<serde_json::Value, String> {
    if output.exists() && !overwrite {
        return Err(format!(
            "Output file already exists: {} (pass overwrite=true to replace)",
            output.display()
        ));
    }
    let rows_limit = max_rows.clamp(1, 1_000);
    let bundle = jet_export_bundle_with_password(path, JetBundleMode::Full, rows_limit, password)?;
    let forms = bundle
        .get("forms")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let tables = bundle
        .get("tables")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let table_data = bundle
        .get("table_data")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let selected_forms: Vec<serde_json::Value> = if let Some(target) = report_name {
        let matched: Vec<_> = forms
            .into_iter()
            .filter(|f| {
                f.get("name")
                    .and_then(|v| v.as_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(target))
            })
            .collect();
        if matched.is_empty() {
            return Err(format!("Report/Form '{target}' not found in Access database"));
        }
        matched
    } else {
        forms
    };

    let payload = escape_html_script_json(
        &serde_json::to_string(&json!({
            "title": path.file_name().and_then(|s| s.to_str()).unwrap_or("Access Reports"),
            "forms": selected_forms,
            "tables": tables,
            "table_data": table_data,
        }))
        .map_err(|e| e.to_string())?,
    );

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="ja">
<head>
<meta charset="utf-8">
<title>Access Report Print View</title>
<style>
  * {{ box-sizing:border-box; }}
  body {{ margin:0; font-family:system-ui,-apple-system,sans-serif; background:#e2e8f0; color:#0f172a; }}
  .toolbar {{ position:sticky; top:0; z-index:10; background:#0f172a; color:#fff; padding:10px 20px; display:flex; gap:12px; align-items:center; }}
  .toolbar select, .toolbar button {{ padding:6px 12px; border-radius:6px; border:1px solid #475569; font:inherit; }}
  .toolbar button {{ background:#2563eb; color:#fff; border-color:#2563eb; cursor:pointer; }}
  .pages {{ padding:24px; display:flex; flex-direction:column; align-items:center; gap:20px; }}
  .page {{ position:relative; width:794px; min-height:420px; background:#fff; box-shadow:0 4px 16px rgba(0,0,0,0.12); padding:24px; overflow:hidden; }}
  .page-header {{ font-size:12px; color:#64748b; border-bottom:1px solid #e2e8f0; padding-bottom:6px; margin-bottom:12px; display:flex; justify-content:space-between; }}
  .canvas {{ position:relative; width:100%; min-height:360px; }}
  .ctrl {{ position:absolute; font-size:13px; overflow:hidden; white-space:nowrap; text-overflow:ellipsis; }}
  .ctrl.bound {{ border:1px solid #cbd5e1; padding:3px 6px; border-radius:4px; background:#f8fafc; }}
  .ctrl.label {{ font-weight:600; color:#334155; padding:3px 2px; }}
  @media print {{
    body {{ background:#fff; }}
    .toolbar {{ display:none; }}
    .pages {{ padding:0; gap:0; }}
    .page {{ box-shadow:none; page-break-after:always; margin:0; width:100%; }}
  }}
</style>
</head>
<body>
<div class="toolbar">
  <strong id="rep-title">帳票プレビュー</strong>
  <select id="rep-select"></select>
  <button onclick="window.print()">印刷 / PDF 保存</button>
</div>
<div class="pages" id="pages"></div>
<script>
const BUNDLE = {payload};
const sel = document.getElementById("rep-select");
function findTableRows(recSrc) {{
  if (!recSrc) return [{{}}];
  const target = String(recSrc).toLowerCase();
  if (BUNDLE.table_data && typeof BUNDLE.table_data === "object") {{
    const key = Object.keys(BUNDLE.table_data).find(k => k.toLowerCase() === target);
    const entry = key ? BUNDLE.table_data[key] : null;
    if (entry && Array.isArray(entry.rows) && entry.rows.length > 0) {{
      const cols = Array.isArray(entry.columns) ? entry.columns : [];
      return entry.rows.map(r => {{
        if (!Array.isArray(r)) return r || {{}};
        const obj = {{}};
        cols.forEach((c, i) => {{ obj[c] = r[i]; }});
        return obj;
      }});
    }}
  }}
  const tbl = (BUNDLE.tables || []).find(t => t.name && t.name.toLowerCase() === target);
  if (!tbl || !Array.isArray(tbl.rows) || tbl.rows.length === 0) return [{{}}];
  return tbl.rows;
}}
function renderReport(idx) {{
  const form = BUNDLE.forms[idx];
  const pages = document.getElementById("pages");
  pages.innerHTML = "";
  if (!form) {{ pages.innerHTML = "<p>フォーム/レポート定義が見つかりません。</p>"; return; }}
  const recSrc = form.named_properties && form.named_properties.RecordSource;
  const rows = findTableRows(recSrc);
  const ctrls = Array.isArray(form.controls) ? form.controls : [];
  rows.forEach((row, rIdx) => {{
    const page = document.createElement("div");
    page.className = "page";
    const hdr = document.createElement("div");
    hdr.className = "page-header";
    const reportName = document.createElement("span");
    reportName.textContent = `${{form.name || "Report"}} (${{recSrc || "Unbound"}})`;
    const pageNumber = document.createElement("span");
    pageNumber.textContent = `Page ${{rIdx + 1}} / ${{rows.length}}`;
    hdr.append(reportName, pageNumber);
    page.appendChild(hdr);
    const canvas = document.createElement("div");
    canvas.className = "canvas";
    let maxBottom = 200;
    ctrls.forEach((c, ci) => {{
      const l = c.layout || {{}};
      if (l.visible === false) return;
      const div = document.createElement("div");
      const left = typeof l.left_px === "number" ? l.left_px : 16;
      const top = typeof l.top_px === "number" ? l.top_px : (ci * 32);
      const width = typeof l.width_px === "number" ? Math.max(l.width_px, 40) : 220;
      const height = typeof l.height_px === "number" ? Math.max(l.height_px, 24) : 26;
      maxBottom = Math.max(maxBottom, top + height + 24);
      div.style.cssText = `left:${{left}}px;top:${{top}}px;width:${{width}}px;height:${{height}}px;`;
      const src = l.control_source;
      if (src && !src.startsWith("=")) {{
        div.className = "ctrl bound";
        const key = Object.keys(row).find(k => k.toLowerCase() === src.toLowerCase());
        div.textContent = key != null && row[key] != null ? String(row[key]) : "";
      }} else {{
        div.className = "ctrl label";
        div.textContent = l.caption != null ? String(l.caption) : (c.name || "");
      }}
      canvas.appendChild(div);
    }});
    canvas.style.height = maxBottom + "px";
    page.appendChild(canvas);
    pages.appendChild(page);
  }});
}}
BUNDLE.forms.forEach((f, i) => {{
  const opt = document.createElement("option");
  opt.value = String(i);
  opt.textContent = f.name || `Form ${{i + 1}}`;
  sel.appendChild(opt);
}});
sel.onchange = () => renderReport(Number(sel.value));
if (BUNDLE.forms.length > 0) renderReport(0); else renderReport(-1);
</script>
</body>
</html>
"#
    );

    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("Failed to create parent directory: {e}"))?;
    }
    std::fs::write(output, html.as_bytes()).map_err(|e| format!("Failed to write report HTML: {e}"))?;

    Ok(json!({
        "output": output.display().to_string(),
        "report_count": selected_forms.len(),
        "bytes": html.len(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::sqlite_source::sqlite_execute;

    #[test]
    fn embedded_json_cannot_close_a_script_element() {
        let value = json!({"text": "</ScRiPt><script>alert(1)</script>\u{2028}\u{2029}"});
        let escaped = escape_html_script_json(&serde_json::to_string(&value).unwrap());
        assert!(!escaped.contains('<'));
        assert!(!escaped.contains('\u{2028}'));
        assert!(!escaped.contains('\u{2029}'));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&escaped).unwrap(), value);
    }

    fn temp_path(stem: &str, ext: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("ibis_db_wb_{stem}_{nanos}.{ext}"))
    }

    fn set_sheet_cell(sheet: &mut Sheet, row: u32, col: u32, val: CellValue) {
        if let Some(cell) = sheet.cells.iter_mut().find(|c| c.row == row && c.column == col) {
            cell.value = val.clone();
            cell.text = format_cell_value(&val);
            cell.kind = CellKind::of(&val);
        } else {
            sheet.cells.push(SheetCell {
                row,
                column: col,
                text: format_cell_value(&val),
                kind: CellKind::of(&val),
                value: val,
                formula: None,
                style: 0,
                phonetic: None,
                runs: None,
            });
        }
    }

    #[test]
    fn db_to_workbook_sqlite_and_sync_roundtrip() {
        let db_path = temp_path("roundtrip", "sqlite");
        let _ = std::fs::remove_file(&db_path);

        sqlite_execute(
            &db_path,
            &[
                ("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, score REAL)", &[]),
                ("INSERT INTO users (id, name, score) VALUES (1, 'Alice', 9.5)", &[]),
                ("INSERT INTO users (id, name, score) VALUES (2, 'Bob', 7.0)", &[]),
                ("INSERT INTO users (id, name, score) VALUES (3, 'Charlie', 8.25)", &[]),
            ],
            true,
        )
        .unwrap();

        let (mut pres, binding) = db_to_workbook(&db_path, 2).unwrap();
        assert_eq!(binding.backend, DbBackend::Sqlite);
        assert_eq!(binding.tables.len(), 1);
        assert_eq!(binding.tables[0].table_name, "users");
        assert_eq!(binding.tables[0].row_count, 2);
        assert_eq!(binding.tables[0].primary_keys, vec!["id".to_string()]);
        assert_eq!(pres.slides.len(), 2); // _Schema + users

        // Charlie is outside the import limit. Update Bob and add Dave.
        let users_slide = pres.slides[1].clone();
        let users_sheet_arc = users_slide
            .shapes
            .iter()
            .find_map(|s| match &s.kind {
                ShapeKind::Sheet(sh) => Some(sh.clone()),
                _ => None,
            })
            .unwrap();
        let mut sheet = (*users_sheet_arc).clone();

        // Update Bob (row 2, col 2 -> 9.75)
        set_sheet_cell(&mut sheet, 2, 2, CellValue::Number(9.75));
        // Insert Dave (row 4)
        set_sheet_cell(&mut sheet, 4, 0, CellValue::Number(4.0));
        set_sheet_cell(&mut sheet, 4, 1, CellValue::Text("Dave".to_string()));
        set_sheet_cell(&mut sheet, 4, 2, CellValue::Number(10.0));

        // Put modified sheet back into presentation
        for shape in &mut pres.slides[1].shapes {
            if let ShapeKind::Sheet(sh) = &mut shape.kind {
                *sh = Arc::new(sheet.clone());
            }
        }

        let summary = sync_workbook_to_sqlite(&db_path, &pres, Some("users")).unwrap();
        assert_eq!(summary["total_inserted"], 1);
        assert_eq!(summary["total_updated"], 1);
        assert_eq!(summary["total_deleted"], 0);

        let rows = sqlite_query(&db_path, "SELECT id, name, score FROM users ORDER BY id", &[], 100, 1024 * 1024).unwrap();
        assert_eq!(rows.rows.len(), 4);
        assert_eq!(rows.rows[0][1], json!("Alice"));
        assert_eq!(rows.rows[1][1], json!("Bob"));
        assert_eq!(rows.rows[1][2], json!(9.75));
        assert_eq!(rows.rows[2][1], json!("Charlie"));
        assert_eq!(rows.rows[3][1], json!("Dave"));

        let summary = sync_workbook_to_sqlite_with_deletions(&db_path, &pres, Some("users"), true).unwrap();
        assert_eq!(summary["total_deleted"], 1);

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn db_to_workbook_keyless_sqlite_rowid_roundtrip() {
        let db_path = temp_path("keyless", "sqlite");
        let _ = std::fs::remove_file(&db_path);

        sqlite_execute(
            &db_path,
            &[
                ("CREATE TABLE notes (title TEXT, body TEXT)", &[]),
                ("INSERT INTO notes (title, body) VALUES ('First', 'hello')", &[]),
            ],
            true,
        )
        .unwrap();

        let (mut pres, binding) = db_to_workbook(&db_path, 100).unwrap();
        assert!(binding.tables[0].uses_rowid);
        assert_eq!(binding.tables[0].columns[0], "_rowid_");

        let mut sheet = (*pres.slides[1]
            .shapes
            .iter()
            .find_map(|s| match &s.kind {
                ShapeKind::Sheet(sh) => Some(sh.clone()),
                _ => None,
            })
            .unwrap())
        .clone();

        // Update body of row 1 (col 2)
        set_sheet_cell(&mut sheet, 1, 2, CellValue::Text("updated".to_string()));
        for shape in &mut pres.slides[1].shapes {
            if let ShapeKind::Sheet(sh) = &mut shape.kind {
                *sh = Arc::new(sheet.clone());
            }
        }

        let summary = sync_workbook_to_sqlite(&db_path, &pres, None).unwrap();
        assert_eq!(summary["total_updated"], 1);

        let rows = sqlite_query(&db_path, "SELECT title, body FROM notes", &[], 100, 1024 * 1024).unwrap();
        assert_eq!(rows.rows[0][1], json!("updated"));

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn db_to_workbook_dbf_opens_schema_and_data() {
        let dbf_path = temp_path("sample", "dbf");
        let _ = std::fs::remove_file(&dbf_path);

        // Minimal valid dBase III file: 1 field ("NAME", C, 10), 1 record ("Alice     ")
        let mut dbf = vec![0u8; 32 + 32 + 1 + 11 + 1];
        dbf[0] = 0x03; // dBase III
        dbf[1] = 26;
        dbf[2] = 11;
        dbf[3] = 28;
        dbf[4..8].copy_from_slice(&1u32.to_le_bytes()); // 1 record
        dbf[8..10].copy_from_slice(&65u16.to_le_bytes()); // header length = 32 + 32 + 1 = 65
        dbf[10..12].copy_from_slice(&11u16.to_le_bytes()); // record length = 1 + 10 = 11
        // Field descriptor at offset 32
        dbf[32..36].copy_from_slice(b"NAME");
        dbf[32 + 11] = b'C';
        dbf[32 + 16] = 10;
        dbf[64] = 0x0D; // header terminator
        // Record 0 at offset 65
        dbf[65] = b' '; // active record
        dbf[66..76].copy_from_slice(b"Alice     ");
        dbf[76] = 0x1A; // EOF
        std::fs::write(&dbf_path, &dbf).unwrap();

        let (pres, binding) = db_to_workbook(&dbf_path, 100).unwrap();
        assert_eq!(binding.backend, DbBackend::Dbf);
        assert_eq!(binding.tables.len(), 1);
        assert_eq!(binding.tables[0].row_count, 1);
        assert_eq!(pres.slides.len(), 2);

        let _ = std::fs::remove_file(&dbf_path);
    }

    #[test]
    fn sync_workbook_to_sqlite_iso_date_and_not_null_error() {
        let db_path = temp_path("dates", "sqlite");
        let _ = std::fs::remove_file(&db_path);

        sqlite_execute(
            &db_path,
            &[
                ("CREATE TABLE events (id INTEGER PRIMARY KEY, title TEXT NOT NULL, event_date DATE)", &[]),
                ("INSERT INTO events (id, title, event_date) VALUES (1, 'Launch', '2024-01-01')", &[]),
            ],
            true,
        )
        .unwrap();

        let (mut pres, _) = db_to_workbook(&db_path, 100).unwrap();
        let mut sheet = (*pres.slides[1]
            .shapes
            .iter()
            .find_map(|s| match &s.kind {
                ShapeKind::Sheet(sh) => Some(sh.clone()),
                _ => None,
            })
            .unwrap())
        .clone();

        // Add row 2 with Excel serial 45292 (2024-01-01) and NULL title -> expect pinpoint NOT NULL error
        set_sheet_cell(&mut sheet, 2, 0, CellValue::Number(2.0));
        set_sheet_cell(&mut sheet, 2, 2, CellValue::Number(45292.0));
        for shape in &mut pres.slides[1].shapes {
            if let ShapeKind::Sheet(sh) = &mut shape.kind {
                *sh = Arc::new(sheet.clone());
            }
        }
        let err = sync_workbook_to_sqlite(&db_path, &pres, None).unwrap_err();
        assert!(err.contains("row 3"), "unexpected err: {err}");
        assert!(err.contains("column 'title'"), "unexpected err: {err}");

        // Fill title and verify Excel serial 45292 converts to 2024-01-01
        set_sheet_cell(&mut sheet, 2, 1, CellValue::Text("NewYear".to_string()));
        for shape in &mut pres.slides[1].shapes {
            if let ShapeKind::Sheet(sh) = &mut shape.kind {
                *sh = Arc::new(sheet.clone());
            }
        }
        let summary = sync_workbook_to_sqlite(&db_path, &pres, None).unwrap();
        assert_eq!(summary["total_inserted"], 1);
        let rows = sqlite_query(&db_path, "SELECT event_date FROM events WHERE id = 2", &[], 10, 65536).unwrap();
        assert_eq!(rows.rows[0][0], json!("2024-01-01"));

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn workbook_to_sqlite_file_and_web_app_roundtrip() {
        let src_db = temp_path("websrc", "sqlite");
        let out_db = temp_path("webout", "sqlite");
        let out_html = temp_path("crud", "html");
        let _ = std::fs::remove_file(&src_db);
        let _ = std::fs::remove_file(&out_db);
        let _ = std::fs::remove_file(&out_html);

        sqlite_execute(
            &src_db,
            &[
                ("CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT)", &[]),
                ("INSERT INTO items (id, label) VALUES (1, 'Pen')", &[]),
            ],
            true,
        )
        .unwrap();

        let (pres, _) = db_to_workbook(&src_db, 100).unwrap();
        let exported = workbook_to_sqlite_file(&out_db, &pres).unwrap();
        assert_eq!(exported["tables"].as_array().unwrap().len(), 1);
        let rows = sqlite_query(&out_db, "SELECT label FROM items", &[], 10, 65536).unwrap();
        assert_eq!(rows.rows[0][0], json!("Pen"));

        let web = db_export_web_app(&src_db, &out_html, 100, true).unwrap();
        assert_eq!(web["table_count"], 1);
        let html = std::fs::read_to_string(&out_html).unwrap();
        assert!(html.contains("Web CRUD Prototype"));
        assert!(html.contains("Pen"));

        let _ = std::fs::remove_file(&src_db);
        let _ = std::fs::remove_file(&out_db);
        let _ = std::fs::remove_file(&out_html);
    }

    #[test]
    fn sqlite_views_and_fk_form_web_app() {
        let db_path = temp_path("views_fk", "sqlite");
        let out_html = temp_path("views_fk", "html");
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(&out_html);

        sqlite_execute(
            &db_path,
            &[
                ("CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL)", &[]),
                ("CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER REFERENCES customers(id), total REAL)", &[]),
                ("INSERT INTO customers (id, name) VALUES (1, 'Acme')", &[]),
                ("INSERT INTO orders (id, customer_id, total) VALUES (10, 1, 500.0)", &[]),
                ("CREATE VIEW order_summary AS SELECT o.id, c.name, o.total FROM orders o JOIN customers c ON o.customer_id = c.id", &[]),
            ],
            true,
        )
        .unwrap();

        let (pres, binding) = db_to_workbook(&db_path, 100).unwrap();
        assert_eq!(binding.tables.len(), 2); // customers, orders
        let sheet_names: Vec<&str> = pres
            .workbook
            .as_ref()
            .unwrap()
            .sheets
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert!(sheet_names.contains(&"order_summary"), "sheets: {sheet_names:?}");
        assert!(sheet_names.contains(&"_Queries"), "sheets: {sheet_names:?}");

        let web = db_export_web_app(&db_path, &out_html, 100, true).unwrap();
        assert_eq!(web["table_count"], 2);
        let html = std::fs::read_to_string(&out_html).unwrap();
        assert!(html.contains("フォームビュー"));
        assert!(html.contains("customers"));

        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(&out_html);
    }

    #[test]
    fn append_access_design_sheets_accepts_canonical_and_legacy_keys() {
        let mut pres = Presentation::new();
        let wb = Workbook::default();
        pres.workbook = Some(Arc::new(wb));

        let design = json!({
            "queries": [
                {"name": "qCanon", "query_type": "Select", "sql": "SELECT 1"},
                {"name": "qLegacy", "kind": "Append", "sql": "INSERT INTO t VALUES (1)"},
            ],
            "forms": [
                {"name": "fCanon", "object_type": "Report"},
                {"name": "fLegacy", "type": "Form"},
            ],
            "vba_modules": [
                {"name": "modCanon", "module_type": "Standard", "source": "Sub A()\n  x = 1\nEnd Sub"},
                {"name": "modLegacy", "kind": "Class", "code": "Sub B()\nEnd Sub"},
            ],
        });
        append_access_design_sheets(&mut pres, &design);

        let wb = pres.workbook.as_ref().unwrap();
        let find_sheet_cells = |name: &str| -> Vec<(u32, u32, String)> {
            let slide_id = wb.sheets.iter().find(|s| s.name == name).unwrap().slide.unwrap();
            let slide = pres.slides.iter().find(|s| s.id == slide_id).unwrap();
            let sh = slide
                .shapes
                .iter()
                .find_map(|sp| match &sp.kind {
                    ShapeKind::Sheet(sh) => Some(sh.clone()),
                    _ => None,
                })
                .unwrap();
            sh.cells.iter().map(|c| (c.row, c.column, c.text.clone())).collect()
        };

        let cell_at = |cells: &[(u32, u32, String)], r: u32, c: u32| -> String {
            cells
                .iter()
                .find(|(rr, cc, _)| *rr == r && *cc == c)
                .map(|(_, _, t)| t.clone())
                .unwrap_or_default()
        };

        let q = find_sheet_cells("_Queries");
        assert_eq!(cell_at(&q, 1, 1), "Select");
        assert_eq!(cell_at(&q, 2, 1), "Append");

        let f = find_sheet_cells("_Forms");
        assert_eq!(cell_at(&f, 1, 1), "Report");
        assert_eq!(cell_at(&f, 2, 1), "Form");

        let v = find_sheet_cells("_VBA");
        assert_eq!(cell_at(&v, 1, 1), "Standard");
        assert_eq!(cell_at(&v, 1, 2), "3");
        assert_eq!(cell_at(&v, 1, 3), "Sub A()\n  x = 1\nEnd Sub");
        assert_eq!(cell_at(&v, 2, 1), "Class");
        assert_eq!(cell_at(&v, 2, 2), "2");
        assert_eq!(cell_at(&v, 2, 3), "Sub B()\nEnd Sub");
    }
}
