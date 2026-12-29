// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! `.mdbx` — an OPC (Open Packaging Conventions) database container format
//! combining a standard SQLite database (`db/database.sqlite`) with package
//! metadata (`db/manifest.json`) and optional Access reverse-engineered
//! design assets (`access/design.json`).

use std::sync::Arc;

use ibis_ooxml::zip::{Archive as ZipArchive, EntryMeta, Writer as ZipWriter};
use serde_json::{Value, json};

const PART_CONTENT_TYPES: &str = "[Content_Types].xml";
const PART_RELS: &str = "_rels/.rels";
const PART_SQLITE: &str = "db/database.sqlite";
const PART_MANIFEST: &str = "db/manifest.json";
const PART_ACCESS_DESIGN: &str = "access/design.json";
const MAX_ENTRY_BYTES: usize = 256 * 1024 * 1024;

pub fn is_mdbx_extension(ext: &str) -> bool {
    ext.eq_ignore_ascii_case("mdbx")
}

fn content_types_xml() -> &'static [u8] {
    br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="sqlite" ContentType="application/vnd.sqlite3"/>
  <Default Extension="json" ContentType="application/json"/>
</Types>
"#
}

fn root_rels_xml(has_access_design: bool) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.sorane.dev/office/2026/relationships/database" Target="db/database.sqlite"/>
  <Relationship Id="rId2" Type="http://schemas.sorane.dev/office/2026/relationships/manifest" Target="db/manifest.json"/>
"#,
    );
    if has_access_design {
        xml.push_str(
            r#"  <Relationship Id="rId3" Type="http://schemas.sorane.dev/office/2026/relationships/accessDesign" Target="access/design.json"/>
"#,
        );
    }
    xml.push_str("</Relationships>\n");
    xml
}

pub fn build_mdbx_bytes(
    sqlite_bytes: &[u8],
    design_json: Option<&Value>,
    source_backend: &str,
    tables: &[String],
) -> Result<Vec<u8>, String> {
    build_mdbx_bytes_with_media(sqlite_bytes, design_json, source_backend, tables, &[])
}

pub fn build_mdbx_bytes_with_media(
    sqlite_bytes: &[u8],
    design_json: Option<&Value>,
    source_backend: &str,
    tables: &[String],
    media_entries: &[(String, Vec<u8>)],
) -> Result<Vec<u8>, String> {
    let meta = EntryMeta::new();
    let mut writer = ZipWriter::new();

    writer
        .add(PART_CONTENT_TYPES, meta, content_types_xml())
        .map_err(|e| e.to_string())?;

    let rels = root_rels_xml(design_json.is_some());
    writer
        .add(PART_RELS, meta, rels.as_bytes())
        .map_err(|e| e.to_string())?;

    let mut manifest = json!({
        "format": "mdbx",
        "version": 1,
        "source_backend": source_backend,
        "tables": tables,
        "has_access_design": design_json.is_some(),
        "media_count": media_entries.len(),
        "created_by": "soraneDocs",
    });
    if let Some(props) = design_json
        .and_then(|d| d.get("database_properties"))
        .and_then(Value::as_object)
    {
        if let Some(title) = props
            .get("app_title")
            .or_else(|| props.get("title"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            manifest["title"] = json!(title);
        }
        if let Some(startup) = props
            .get("startup_form")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            manifest["startup_form"] = json!(startup);
        }
    }
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    writer
        .add(PART_MANIFEST, meta, &manifest_bytes)
        .map_err(|e| e.to_string())?;

    writer
        .add(PART_SQLITE, meta, sqlite_bytes)
        .map_err(|e| e.to_string())?;

    if let Some(design) = design_json {
        let design_bytes = serde_json::to_vec(design).map_err(|e| e.to_string())?;
        writer
            .add(PART_ACCESS_DESIGN, meta, &design_bytes)
            .map_err(|e| e.to_string())?;
    }

    for (name, bytes) in media_entries {
        let normalized = name.trim_start_matches('/');
        let entry_name = if normalized.starts_with("media/") {
            normalized.to_string()
        } else {
            format!("media/{normalized}")
        };
        writer
            .add(&entry_name, meta, bytes)
            .map_err(|e| e.to_string())?;
    }

    writer.finish().map_err(|e| e.to_string())
}

fn read_entry(archive: &ZipArchive, name: &str) -> Result<Option<Vec<u8>>, String> {
    let Some(entry) = archive.entries().iter().find(|e| e.name == name) else {
        return Ok(None);
    };
    if entry.size as usize > MAX_ENTRY_BYTES {
        return Err(format!("Entry '{name}' in .mdbx exceeds size limit"));
    }
    let bytes = archive.read(entry).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_ENTRY_BYTES {
        return Err(format!("Entry '{name}' in .mdbx exceeds size limit"));
    }
    Ok(Some(bytes))
}

/// Read the embedded `db/database.sqlite` bytes and optional `access/design.json` from an `.mdbx` package.
pub fn read_mdbx_parts(mdbx_bytes: &[u8]) -> Result<(Vec<u8>, Option<Value>), String> {
    let archive = ZipArchive::new(Arc::from(mdbx_bytes)).map_err(|e| e.to_string())?;
    let sqlite_bytes = read_entry(&archive, PART_SQLITE)?
        .ok_or_else(|| "Invalid .mdbx package: missing db/database.sqlite".to_string())?;
    let design_json: Option<Value> = read_entry(&archive, PART_ACCESS_DESIGN)?
        .and_then(|b| serde_json::from_slice(&b).ok());
    Ok((sqlite_bytes, design_json))
}

/// Read only `access/design.json` from an `.mdbx` package without extracting the SQLite payload.
pub fn read_mdbx_design_json(mdbx_bytes: &[u8]) -> Result<Option<Value>, String> {
    let archive = ZipArchive::new(Arc::from(mdbx_bytes)).map_err(|e| e.to_string())?;
    Ok(read_entry(&archive, PART_ACCESS_DESIGN)?.and_then(|b| serde_json::from_slice(&b).ok()))
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod desktop {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use ibis_doc_model::query::{
        DbWorkbookBinding, JetBundleMode, append_access_design_sheets, db_export_web_app,
        db_to_workbook, is_jet_extension, is_sqlite_extension, jet_export_attachments,
        jet_export_bundle_with_password, jet_export_sqlite_with_password, sqlite_tables,
        sync_workbook_to_sqlite, workbook_to_sqlite_file,
    };
    use ibis_doc_model::{CellValue, Presentation, ShapeKind, Sheet};
    use ibis_ooxml::zip::Archive as ZipArchive;
    use serde_json::{Value, json};

    use super::{
        MAX_ENTRY_BYTES, PART_ACCESS_DESIGN, PART_MANIFEST, PART_SQLITE,
        build_mdbx_bytes_with_media, read_entry,
    };

    fn temp_sqlite_path(stem: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("sorane_mdbx_{stem}_{nanos}.sqlite"))
    }

    pub fn write_mdbx_from_sqlite(
    sqlite_path: &Path,
    mdbx_path: &Path,
    design_json: Option<&Value>,
    source_backend: &str,
) -> Result<Value, String> {
    write_mdbx_from_sqlite_with_media(sqlite_path, mdbx_path, design_json, source_backend, &[])
}

pub fn write_mdbx_from_sqlite_with_media(
    sqlite_path: &Path,
    mdbx_path: &Path,
    design_json: Option<&Value>,
    source_backend: &str,
    media_entries: &[(String, Vec<u8>)],
) -> Result<Value, String> {
    let tables = sqlite_tables(sqlite_path)?;
    let sqlite_bytes = std::fs::read(sqlite_path)
        .map_err(|e| format!("Failed to read SQLite database: {e}"))?;
    let mdbx_bytes =
        build_mdbx_bytes_with_media(&sqlite_bytes, design_json, source_backend, &tables, media_entries)?;
    if let Some(parent) = mdbx_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create parent directory: {e}"))?;
    }
    std::fs::write(mdbx_path, &mdbx_bytes)
        .map_err(|e| format!("Failed to write .mdbx package: {e}"))?;
    Ok(json!({
        "output": mdbx_path.display().to_string(),
        "format": "mdbx",
        "source_backend": source_backend,
        "table_count": tables.len(),
        "tables": tables,
        "has_access_design": design_json.is_some(),
        "media_count": media_entries.len(),
        "bytes": mdbx_bytes.len(),
    }))
}

fn collect_media_dir_entries(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_media_dir_entries(root, &path, out)?;
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(root)
            && let Ok(bytes) = std::fs::read(&path)
        {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            out.push((format!("media/{rel_str}"), bytes));
        }
    }
    Ok(())
}

/// Export a `.sqlite`/`.sqlite3`/`.db` or Access `.mdb`/`.accdb` database into an OPC `.mdbx` package.
pub fn export_to_mdbx(
    source_path: &Path,
    mdbx_path: &Path,
    overwrite: bool,
    password: Option<&str>,
) -> Result<Value, String> {
    if mdbx_path.exists() && !overwrite {
        return Err(format!(
            "Output .mdbx file already exists: {} (pass overwrite=true to replace)",
            mdbx_path.display()
        ));
    }
    let ext = source_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");

    if is_sqlite_extension(ext) {
        return write_mdbx_from_sqlite(source_path, mdbx_path, None, "sqlite");
    }

    if is_jet_extension(source_path) {
        let tmp_sqlite = temp_sqlite_path("jet_export");
        let export_res = jet_export_sqlite_with_password(
            source_path,
            &tmp_sqlite,
            None,
            true,
            password,
        );
        if let Err(err) = export_res {
            let _ = std::fs::remove_file(&tmp_sqlite);
            return Err(err);
        }
        let design = jet_export_bundle_with_password(
            source_path,
            JetBundleMode::Code,
            0,
            password,
        )
        .ok();
        let att_dir = temp_sqlite_path("jet_att");
        let mut media_entries = Vec::new();
        if jet_export_attachments(source_path, &att_dir, None, true).is_ok() {
            let _ = collect_media_dir_entries(&att_dir, &att_dir, &mut media_entries);
        }
        let _ = std::fs::remove_dir_all(&att_dir);
        let res = write_mdbx_from_sqlite_with_media(
            &tmp_sqlite,
            mdbx_path,
            design.as_ref(),
            "jet",
            &media_entries,
        );
        let _ = std::fs::remove_file(&tmp_sqlite);
        return res;
    }

    Err(format!(
        "Unsupported source format '.{ext}' for .mdbx export (expected .sqlite/.sqlite3/.db or .mdb/.accdb)"
    ))
}

/// Open `.mdbx` OPC bytes into a multi-sheet `Presentation` (`Kind::Workbook`).
pub fn open_mdbx_to_workbook(
    mdbx_bytes: &[u8],
    max_rows_per_table: usize,
) -> Result<(Presentation, Value), String> {
    let (presentation, _binding, manifest) =
        open_mdbx_to_workbook_with_binding(mdbx_bytes, max_rows_per_table)?;
    Ok((presentation, manifest))
}

/// Open `.mdbx` OPC bytes into a `Presentation`, also returning its [`DbWorkbookBinding`] and manifest.
pub fn open_mdbx_to_workbook_with_binding(
    mdbx_bytes: &[u8],
    max_rows_per_table: usize,
) -> Result<(Presentation, DbWorkbookBinding, Value), String> {
    let archive = ZipArchive::new(Arc::from(mdbx_bytes)).map_err(|e| e.to_string())?;
    let sqlite_bytes = read_entry(&archive, PART_SQLITE)?
        .ok_or_else(|| "Invalid .mdbx package: missing db/database.sqlite".to_string())?;
    let manifest: Value = read_entry(&archive, PART_MANIFEST)?
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| json!({ "format": "mdbx", "version": 1 }));
    let design_json: Option<Value> = read_entry(&archive, PART_ACCESS_DESIGN)?
        .and_then(|b| serde_json::from_slice(&b).ok());

    let tmp_sqlite = temp_sqlite_path("open");
    std::fs::write(&tmp_sqlite, &sqlite_bytes)
        .map_err(|e| format!("Failed to stage SQLite from .mdbx: {e}"))?;
    let opened = db_to_workbook(&tmp_sqlite, max_rows_per_table);
    let _ = std::fs::remove_file(&tmp_sqlite);
    let (mut presentation, binding) = opened?;
    if let Some(ref design) = design_json {
        append_access_design_sheets(&mut presentation, design);
    }
    Ok((presentation, binding, manifest))
}

/// Open an `.mdbx` file from disk into a `Presentation` and [`DbWorkbookBinding`].
pub fn mdbx_to_workbook_from_path(
    mdbx_path: &Path,
    max_rows_per_table: usize,
) -> Result<(Presentation, DbWorkbookBinding), String> {
    let bytes = std::fs::read(mdbx_path)
        .map_err(|e| format!("Failed to read .mdbx file: {e}"))?;
    let (pres, binding, _) = open_mdbx_to_workbook_with_binding(&bytes, max_rows_per_table)?;
    Ok((pres, binding))
}

/// Extract the embedded SQLite database from `mdbx_path` to `sqlite_path` (preserving PK/FK/VIEWs)
/// and sync any workbook edits onto it.
pub fn save_mdbx_as_sqlite(
    mdbx_path: &Path,
    sqlite_path: &Path,
    presentation: &Presentation,
) -> Result<Value, String> {
    let mdbx_bytes = std::fs::read(mdbx_path)
        .map_err(|e| format!("Failed to read .mdbx package: {e}"))?;
    let archive = ZipArchive::new(Arc::from(mdbx_bytes)).map_err(|e| e.to_string())?;
    let sqlite_bytes = read_entry(&archive, PART_SQLITE)?
        .ok_or_else(|| "Invalid .mdbx package: missing db/database.sqlite".to_string())?;
    let parent = sqlite_path.parent().filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let staging = tempfile::tempdir_in(parent).map_err(|e| e.to_string())?;
    let staged_db = staging.path().join("workbook.sqlite");
    std::fs::write(&staged_db, &sqlite_bytes)
        .map_err(|e| format!("Failed to stage SQLite file: {e}"))?;
    let sync = sync_workbook_to_sqlite(&staged_db, presentation, None)?;
    tempfile::TempPath::try_from_path(staged_db)
        .and_then(|path| path.persist_noclobber(sqlite_path).map_err(|e| e.error))
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "sqlite_path": sqlite_path.display().to_string(),
        "sync": sync,
    }))
}

/// Generate a Web CRUD prototype HTML from an `.mdbx` package.
pub fn export_mdbx_to_web_app(
    mdbx_path: &Path,
    output: &Path,
    max_rows_per_table: usize,
    overwrite: bool,
) -> Result<Value, String> {
    let mdbx_bytes = std::fs::read(mdbx_path)
        .map_err(|e| format!("Failed to read .mdbx package: {e}"))?;
    let archive = ZipArchive::new(Arc::from(mdbx_bytes)).map_err(|e| e.to_string())?;
    let sqlite_bytes = read_entry(&archive, PART_SQLITE)?
        .ok_or_else(|| "Invalid .mdbx package: missing db/database.sqlite".to_string())?;
    let tmp_sqlite = temp_sqlite_path("webapp");
    std::fs::write(&tmp_sqlite, &sqlite_bytes)
        .map_err(|e| format!("Failed to stage SQLite from .mdbx: {e}"))?;
    let res = db_export_web_app(&tmp_sqlite, output, max_rows_per_table, overwrite);
    let _ = std::fs::remove_file(&tmp_sqlite);
    res
}

fn cell_display_string(cell: &ibis_doc_model::SheetCell) -> String {
    match &cell.value {
        CellValue::Text(s) => s.clone(),
        CellValue::Number(n) => {
            if !cell.text.is_empty() {
                cell.text.clone()
            } else if n.fract() == 0.0 {
                format!("{}", *n as i64)
            } else {
                n.to_string()
            }
        }
        CellValue::Bool(b) => b.to_string(),
        CellValue::Empty => String::new(),
        CellValue::Error(e) => e.to_string(),
    }
}

fn find_sheet_by_name<'a>(presentation: &'a Presentation, target: &str) -> Option<&'a Sheet> {
    let wb = presentation.workbook.as_ref()?;
    let ws = wb
        .sheets
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(target))?;
    if let Some(slide_id) = ws.slide {
        if let Some(slide) = presentation.slides.iter().find(|s| s.id == slide_id) {
            for shape in &slide.shapes {
                if let ShapeKind::Sheet(sheet) = &shape.kind {
                    return Some(sheet.as_ref());
                }
            }
        }
    }
    ws.hidden.as_deref()
}

fn extract_sheet_table(sheet: &Sheet) -> (Vec<String>, Vec<Vec<String>>) {
    let mut grid: BTreeMap<u32, BTreeMap<u32, String>> = BTreeMap::new();
    for cell in &sheet.cells {
        grid.entry(cell.row)
            .or_default()
            .insert(cell.column, cell_display_string(cell));
    }
    let Some(header_row) = grid.get(&0) else {
        return (Vec::new(), Vec::new());
    };
    let max_col = header_row.keys().copied().max().unwrap_or(0) as usize + 1;
    let mut headers = vec![String::new(); max_col];
    for (&col, val) in header_row {
        headers[col as usize] = val.trim().to_string();
    }
    let mut rows = Vec::new();
    for (&row_idx, cols) in &grid {
        if row_idx == 0 {
            continue;
        }
        let mut row = vec![String::new(); max_col];
        for (&col, val) in cols {
            if (col as usize) < max_col {
                row[col as usize] = val.clone();
            }
        }
        if row.iter().any(|c| !c.trim().is_empty()) {
            rows.push(row);
        }
    }
    (headers, rows)
}

fn col_index(headers: &[String], candidates: &[&str], fallback: usize) -> usize {
    for cand in candidates {
        if let Some(pos) = headers.iter().position(|h| h.eq_ignore_ascii_case(cand)) {
            return pos;
        }
    }
    fallback
}

fn merge_design_sheets_into_json(design_json: &mut Option<Value>, presentation: &Presentation) {
    let mut ensure_obj = |updater: &mut dyn FnMut(&mut serde_json::Map<String, Value>)| {
        let root = design_json.get_or_insert_with(|| json!({}));
        if let Some(obj) = root.as_object_mut() {
            updater(obj);
        }
    };

    if let Some(sheet) = find_sheet_by_name(presentation, "_Queries") {
        let (headers, rows) = extract_sheet_table(sheet);
        if !headers.is_empty() {
            let i_name = col_index(&headers, &["name"], 0);
            let i_kind = col_index(&headers, &["kind", "type"], 1);
            let i_sql = col_index(&headers, &["sql"], 2);
            let queries: Vec<Value> = rows
                .into_iter()
                .filter_map(|r| {
                    let name = r.get(i_name).map(|s| s.trim()).unwrap_or("");
                    if name.is_empty() {
                        return None;
                    }
                    let kind = r.get(i_kind).map(|s| s.trim()).unwrap_or("select");
                    let sql = r.get(i_sql).map(|s| s.as_str()).unwrap_or("");
                    Some(json!({ "name": name, "query_type": kind, "kind": kind, "sql": sql }))
                })
                .collect();
            ensure_obj(&mut |obj| {
                obj.insert("queries".to_string(), Value::Array(queries.clone()));
            });
        }
    }

    if let Some(sheet) = find_sheet_by_name(presentation, "_Forms") {
        let (headers, rows) = extract_sheet_table(sheet);
        if !headers.is_empty() {
            let i_name = col_index(&headers, &["name"], 0);
            let i_type = col_index(&headers, &["type", "kind"], 1);
            let forms: Vec<Value> = rows
                .into_iter()
                .filter_map(|r| {
                    let name = r.get(i_name).map(|s| s.trim()).unwrap_or("");
                    if name.is_empty() {
                        return None;
                    }
                    let ty = r.get(i_type).map(|s| s.trim()).unwrap_or("Form/Report");
                    Some(json!({ "name": name, "object_type": ty, "type": ty }))
                })
                .collect();
            ensure_obj(&mut |obj| {
                obj.insert("forms".to_string(), Value::Array(forms.clone()));
            });
        }
    }

    if let Some(sheet) = find_sheet_by_name(presentation, "_VBA") {
        let (headers, rows) = extract_sheet_table(sheet);
        if !headers.is_empty() {
            let i_name = col_index(&headers, &["module", "name"], 0);
            let i_kind = col_index(&headers, &["kind", "module_type", "type"], 1);
            let i_code = col_index(&headers, &["source", "code"], 3);
            ensure_obj(&mut |obj| {
                let existing_modules = obj
                    .get("vba_modules")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let modules: Vec<Value> = rows
                    .iter()
                    .filter_map(|r| {
                        let name = r.get(i_name).map(|s| s.trim()).unwrap_or("");
                        if name.is_empty() {
                            return None;
                        }
                        let kind = r.get(i_kind).map(|s| s.trim()).unwrap_or("Standard");
                        let sheet_code = r.get(i_code).map(|s| s.as_str()).unwrap_or("");
                        let prev_code = existing_modules
                            .iter()
                            .find(|m| m.get("name").and_then(|v| v.as_str()) == Some(name))
                            .and_then(|m| {
                                m.get("source")
                                    .or_else(|| m.get("code"))
                                    .and_then(|v| v.as_str())
                            });
                        let final_code = if let Some(prev) = prev_code
                            && prev.chars().take(4_000).collect::<String>() == sheet_code
                        {
                            prev.to_string()
                        } else {
                            sheet_code.to_string()
                        };
                        Some(json!({
                            "name": name,
                            "module_type": kind,
                            "source": final_code,
                            "code": final_code,
                        }))
                    })
                    .collect();
                obj.insert("vba_modules".to_string(), Value::Array(modules));
            });
        }
    }
}

/// Save an edited `Presentation` (`Kind::Workbook`) to an `.mdbx` OPC file.
/// - If `mdbx_path` already exists, diffs edits against its embedded SQLite database via `sync_workbook_to_sqlite`,
///   preserves `media/*` entries, and writes back edits to `_Queries`/`_Forms`/`_VBA` sheets into `access/design.json`.
/// - Else if `access_source_path` is an Access database, converts it to SQLite + design JSON + attachments and applies edits.
/// - Otherwise exports the workbook sheets into a fresh SQLite database and packages it as `.mdbx`.
pub fn save_workbook_to_mdbx(
    mdbx_path: &Path,
    presentation: &Presentation,
    access_source_path: Option<&Path>,
) -> Result<Value, String> {
    let tmp_sqlite = temp_sqlite_path("save");
    let mut design_json: Option<Value> = None;
    let source_backend: String;
    let mut sync_summary: Option<Value> = None;
    let mut media_entries: Vec<(String, Vec<u8>)> = Vec::new();

    if mdbx_path.is_file() {
        let existing_bytes = std::fs::read(mdbx_path)
            .map_err(|e| format!("Failed to read existing .mdbx: {e}"))?;
        let archive = ZipArchive::new(Arc::from(existing_bytes)).map_err(|e| e.to_string())?;
        let sqlite_bytes = read_entry(&archive, PART_SQLITE)?
            .ok_or_else(|| "Existing .mdbx package is missing db/database.sqlite".to_string())?;
        design_json = read_entry(&archive, PART_ACCESS_DESIGN)?
            .and_then(|b| serde_json::from_slice(&b).ok());
        source_backend = read_entry(&archive, PART_MANIFEST)?
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|m| m.get("source_backend").and_then(|v| v.as_str()).map(str::to_string))
            .unwrap_or_else(|| "sqlite".to_string());
        for entry in archive.entries() {
            if entry.name.starts_with("media/")
                && entry.size as usize <= MAX_ENTRY_BYTES
                && let Ok(bytes) = archive.read(entry)
            {
                media_entries.push((entry.name.clone(), bytes));
            }
        }

        std::fs::write(&tmp_sqlite, &sqlite_bytes)
            .map_err(|e| format!("Failed to stage SQLite from .mdbx: {e}"))?;
        let res = sync_workbook_to_sqlite(&tmp_sqlite, presentation, None);
        if let Err(err) = res {
            let _ = std::fs::remove_file(&tmp_sqlite);
            return Err(err);
        }
        sync_summary = res.ok();
    } else if let Some(src_path) = access_source_path.filter(|p| is_jet_extension(p)) {
        source_backend = "jet".to_string();
        if let Err(err) = jet_export_sqlite_with_password(src_path, &tmp_sqlite, None, true, None) {
            let _ = std::fs::remove_file(&tmp_sqlite);
            return Err(err);
        }
        design_json = jet_export_bundle_with_password(src_path, JetBundleMode::Code, 0, None).ok();
        let att_dir = temp_sqlite_path("save_att");
        if jet_export_attachments(src_path, &att_dir, None, true).is_ok() {
            let _ = collect_media_dir_entries(&att_dir, &att_dir, &mut media_entries);
        }
        let _ = std::fs::remove_dir_all(&att_dir);
        sync_summary = sync_workbook_to_sqlite(&tmp_sqlite, presentation, None).ok();
    } else {
        source_backend = "workbook".to_string();
        if let Err(err) = workbook_to_sqlite_file(&tmp_sqlite, presentation) {
            let _ = std::fs::remove_file(&tmp_sqlite);
            return Err(err);
        }
    }

    merge_design_sheets_into_json(&mut design_json, presentation);

    let mut report = write_mdbx_from_sqlite_with_media(
        &tmp_sqlite,
        mdbx_path,
        design_json.as_ref(),
        &source_backend,
        &media_entries,
    );
    let _ = std::fs::remove_file(&tmp_sqlite);
    if let (Ok(obj), Some(sync)) = (&mut report, sync_summary) {
        obj["sync"] = sync;
    }
    report
}
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub use desktop::*;

#[cfg(test)]
mod opc_tests {
    use super::*;

    #[test]
    fn mdbx_propagates_database_properties_to_manifest() {
        let design = json!({
            "database_properties": {
                "app_title": "Sample App",
                "title": "Fallback Title",
                "startup_form": "メインメニュー",
            },
            "queries": [],
        });
        let bytes = build_mdbx_bytes_with_media(b"SQLite format 3\0", Some(&design), "jet", &[], &[]).unwrap();
        let archive = ZipArchive::new(Arc::from(bytes)).unwrap();
        let manifest_bytes = read_entry(&archive, PART_MANIFEST).unwrap().unwrap();
        let manifest: Value = serde_json::from_slice(&manifest_bytes).unwrap();
        assert_eq!(manifest["title"], json!("Sample App"));
        assert_eq!(manifest["startup_form"], json!("メインメニュー"));
    }

    #[test]
    fn mdbx_opc_read_parts_and_design_json() {
        let sqlite_payload = b"SQLite format 3\0synthetic";
        let design = json!({
            "vba_modules": [{
                "name": "ModTest",
                "module_type": "Standard",
                "source": "Sub Ping()\nEnd Sub\n",
            }]
        });
        let bytes = build_mdbx_bytes(
            sqlite_payload,
            Some(&design),
            "access",
            &["items".to_string()],
        )
        .unwrap();
        let (read_sqlite, read_design) = read_mdbx_parts(&bytes).unwrap();
        assert_eq!(read_sqlite, sqlite_payload);
        assert_eq!(read_design.as_ref(), Some(&design));
        assert_eq!(read_mdbx_design_json(&bytes).unwrap().as_ref(), Some(&design));
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use ibis_doc_model::ShapeKind;
    use ibis_doc_model::query::{sqlite_execute, sqlite_tables};
    use ibis_doc_model::sheet::{CellKind, CellValue, SheetCell};

    fn temp_file(stem: &str, ext: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("ibis_mdbx_test_{stem}_{nanos}.{ext}"))
    }

    #[test]
    fn mdbx_opc_roundtrip_and_edit_sync() {
        let src_sqlite = temp_file("src", "sqlite");
        let mdbx_path = temp_file("pkg", "mdbx");
        let _ = std::fs::remove_file(&src_sqlite);
        let _ = std::fs::remove_file(&mdbx_path);

        sqlite_execute(
            &src_sqlite,
            &[
                ("CREATE TABLE products (id INTEGER PRIMARY KEY, name TEXT NOT NULL, price REAL)", &[]),
                ("INSERT INTO products (id, name, price) VALUES (1, 'Notebook', 1200.0)", &[]),
                ("INSERT INTO products (id, name, price) VALUES (2, 'Pen', 150.0)", &[]),
            ],
            true,
        )
        .unwrap();

        let export_info = export_to_mdbx(&src_sqlite, &mdbx_path, true, None).unwrap();
        assert_eq!(export_info["format"], "mdbx");
        assert_eq!(export_info["table_count"], 1);

        // Verify OPC ZIP structure
        let mdbx_bytes = std::fs::read(&mdbx_path).unwrap();
        let archive = ZipArchive::new(Arc::from(mdbx_bytes.clone())).unwrap();
        assert!(archive.entries().iter().any(|e| e.name == PART_CONTENT_TYPES));
        assert!(archive.entries().iter().any(|e| e.name == PART_RELS));
        assert!(archive.entries().iter().any(|e| e.name == PART_MANIFEST));
        assert!(archive.entries().iter().any(|e| e.name == PART_SQLITE));

        // Open .mdbx into Workbook, edit a cell, save back to .mdbx
        let (mut pres, manifest) = open_mdbx_to_workbook(&mdbx_bytes, 100).unwrap();
        assert_eq!(manifest["format"], "mdbx");

        let mut sheet = (*pres.slides[1]
            .shapes
            .iter()
            .find_map(|s| match &s.kind {
                ShapeKind::Sheet(sh) => Some(sh.clone()),
                _ => None,
            })
            .unwrap())
        .clone();

        // Update Pen's price (row 2, col 2) from 150 to 180
        if let Some(cell) = sheet.cells.iter_mut().find(|c| c.row == 2 && c.column == 2) {
            cell.value = CellValue::Number(180.0);
            cell.text = "180".to_string();
            cell.kind = CellKind::Number;
        }
        // Add row 3: Eraser
        sheet.cells.push(SheetCell {
            row: 3,
            column: 0,
            value: CellValue::Number(3.0),
            text: "3".to_string(),
            kind: CellKind::Number,
            formula: None,
            style: 0,
            phonetic: None,
            runs: None,
        });
        sheet.cells.push(SheetCell {
            row: 3,
            column: 1,
            value: CellValue::Text("Eraser".to_string()),
            text: "Eraser".to_string(),
            kind: CellKind::Text,
            formula: None,
            style: 0,
            phonetic: None,
            runs: None,
        });
        sheet.cells.push(SheetCell {
            row: 3,
            column: 2,
            value: CellValue::Number(90.0),
            text: "90".to_string(),
            kind: CellKind::Number,
            formula: None,
            style: 0,
            phonetic: None,
            runs: None,
        });

        for shape in &mut pres.slides[1].shapes {
            if let ShapeKind::Sheet(sh) = &mut shape.kind {
                *sh = Arc::new(sheet.clone());
            }
        }

        let save_report = save_workbook_to_mdbx(&mdbx_path, &pres, None).unwrap();
        assert_eq!(save_report["sync"]["total_updated"], 1);
        assert_eq!(save_report["sync"]["total_inserted"], 1);

        // Re-open .mdbx and verify updated + inserted rows persisted
        let updated_bytes = std::fs::read(&mdbx_path).unwrap();
        let (reopened, _) = open_mdbx_to_workbook(&updated_bytes, 100).unwrap();
        let reopened_sheet = reopened.slides[1]
            .shapes
            .iter()
            .find_map(|s| match &s.kind {
                ShapeKind::Sheet(sh) => Some(sh.clone()),
                _ => None,
            })
            .unwrap();
        let price_pen = reopened_sheet.cells.iter().find(|c| c.row == 2 && c.column == 2).unwrap();
        assert_eq!(price_pen.value, CellValue::Number(180.0));
        let name_eraser = reopened_sheet.cells.iter().find(|c| c.row == 3 && c.column == 1).unwrap();
        assert_eq!(name_eraser.value, CellValue::Text("Eraser".to_string()));

        let _ = std::fs::remove_file(&src_sqlite);
        let _ = std::fs::remove_file(&mdbx_path);
    }

    #[test]
    fn mdbx_design_json_restores_sheets_and_save_as_sqlite() {
        let src_sqlite = temp_file("design_src", "sqlite");
        let mdbx_path = temp_file("design_pkg", "mdbx");
        let out_sqlite = temp_file("design_out", "sqlite");
        let _ = std::fs::remove_file(&src_sqlite);
        let _ = std::fs::remove_file(&mdbx_path);
        let _ = std::fs::remove_file(&out_sqlite);

        sqlite_execute(
            &src_sqlite,
            &[
                ("CREATE TABLE orders (id INTEGER PRIMARY KEY, item TEXT NOT NULL)", &[]),
                ("INSERT INTO orders (id, item) VALUES (1, 'Desk')", &[]),
            ],
            true,
        )
        .unwrap();

        let design = json!({
            "forms": [{"name": "OrderForm", "type": "Form"}],
            "vba_modules": [{"name": "modMain", "module_type": "Standard", "code": "Sub Hello()\nEnd Sub"}],
            "linked_tables": [{"name": "RemoteUsers", "kind": "jet_or_isam", "database": "backend.accdb", "connect": "", "foreign_name": "Users"}],
            "queries": [{"name": "qOrders", "kind": "select", "sql": "SELECT * FROM orders"}],
        });
        write_mdbx_from_sqlite(&src_sqlite, &mdbx_path, Some(&design), "jet").unwrap();

        let bytes = std::fs::read(&mdbx_path).unwrap();
        let (pres, manifest) = open_mdbx_to_workbook(&bytes, 100).unwrap();
        assert_eq!(manifest["has_access_design"], true);
        let sheet_names: Vec<&str> = pres
            .workbook
            .as_ref()
            .unwrap()
            .sheets
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert!(sheet_names.contains(&"_Queries"), "sheets: {sheet_names:?}");
        assert!(sheet_names.contains(&"_Forms"), "sheets: {sheet_names:?}");
        assert!(sheet_names.contains(&"_VBA"), "sheets: {sheet_names:?}");
        assert!(sheet_names.contains(&"_LinkedTables"), "sheets: {sheet_names:?}");

        save_mdbx_as_sqlite(&mdbx_path, &out_sqlite, &pres).unwrap();
        let published = std::fs::read(&out_sqlite).unwrap();
        assert!(save_mdbx_as_sqlite(&mdbx_path, &out_sqlite, &pres).is_err());
        assert_eq!(std::fs::read(&out_sqlite).unwrap(), published);
        let tables = sqlite_tables(&out_sqlite).unwrap();
        assert_eq!(tables, vec!["orders".to_string()]);

        let _ = std::fs::remove_file(&src_sqlite);
        let _ = std::fs::remove_file(&mdbx_path);
        let _ = std::fs::remove_file(&out_sqlite);
    }

    #[test]
    fn mdbx_preserves_media_and_writes_back_design_sheets() {
        let src_sqlite = temp_file("media_src", "sqlite");
        let mdbx_path = temp_file("media_pkg", "mdbx");
        let _ = std::fs::remove_file(&src_sqlite);
        let _ = std::fs::remove_file(&mdbx_path);

        sqlite_execute(
            &src_sqlite,
            &[
                ("CREATE TABLE docs (id INTEGER PRIMARY KEY, title TEXT)", &[]),
                ("INSERT INTO docs (id, title) VALUES (1, 'Spec')", &[]),
            ],
            true,
        )
        .unwrap();

        let design = json!({
            "forms": [{"name": "DocForm", "type": "Form"}],
            "vba_modules": [{"name": "modDocs", "module_type": "Standard", "code": "Sub Init()\nEnd Sub"}],
            "queries": [{"name": "qDocs", "kind": "select", "sql": "SELECT * FROM docs"}],
        });
        let media = vec![("media/docs/1_spec.txt".to_string(), b"hello attachment".to_vec())];
        let write_info = write_mdbx_from_sqlite_with_media(
            &src_sqlite,
            &mdbx_path,
            Some(&design),
            "jet",
            &media,
        )
        .unwrap();
        assert_eq!(write_info["media_count"], 1);

        let bytes = std::fs::read(&mdbx_path).unwrap();
        let (mut pres, manifest) = open_mdbx_to_workbook(&bytes, 100).unwrap();
        assert_eq!(manifest["media_count"], 1);

        // Edit _Queries SQL and _VBA code in presentation.slides
        let queries_slide = pres
            .workbook
            .as_ref()
            .unwrap()
            .sheets
            .iter()
            .find(|s| s.name == "_Queries")
            .and_then(|s| s.slide);
        let vba_slide = pres
            .workbook
            .as_ref()
            .unwrap()
            .sheets
            .iter()
            .find(|s| s.name == "_VBA")
            .and_then(|s| s.slide);
        for slide in &mut pres.slides {
            for shape in &mut slide.shapes {
                if let ShapeKind::Sheet(sh_arc) = &mut shape.kind {
                    if Some(slide.id) == queries_slide {
                        let mut sh = (**sh_arc).clone();
                        if let Some(cell) = sh.cells.iter_mut().find(|c| c.row == 1 && c.column == 2) {
                            cell.value = CellValue::Text("SELECT id, title FROM docs ORDER BY id".to_string());
                            cell.text = "SELECT id, title FROM docs ORDER BY id".to_string();
                        }
                        *sh_arc = Arc::new(sh);
                    } else if Some(slide.id) == vba_slide {
                        let mut sh = (**sh_arc).clone();
                        if let Some(cell) = sh.cells.iter_mut().find(|c| c.row == 1 && c.column == 3) {
                            cell.value = CellValue::Text("Sub Init()\n  MsgBox \"Updated\"\nEnd Sub".to_string());
                            cell.text = "Sub Init()\n  MsgBox \"Updated\"\nEnd Sub".to_string();
                        }
                        *sh_arc = Arc::new(sh);
                    }
                }
            }
        }

        let save_report = save_workbook_to_mdbx(&mdbx_path, &pres, None).unwrap();
        assert_eq!(save_report["media_count"], 1);

        let updated_bytes = std::fs::read(&mdbx_path).unwrap();
        let archive = ZipArchive::new(Arc::from(updated_bytes)).unwrap();
        let media_bytes = read_entry(&archive, "media/docs/1_spec.txt").unwrap().unwrap();
        assert_eq!(media_bytes, b"hello attachment");

        let design_bytes = read_entry(&archive, PART_ACCESS_DESIGN).unwrap().unwrap();
        let updated_design: Value = serde_json::from_slice(&design_bytes).unwrap();
        assert_eq!(
            updated_design["queries"][0]["sql"],
            "SELECT id, title FROM docs ORDER BY id"
        );
        assert_eq!(
            updated_design["vba_modules"][0]["code"],
            "Sub Init()\n  MsgBox \"Updated\"\nEnd Sub"
        );

        let _ = std::fs::remove_file(&src_sqlite);
        let _ = std::fs::remove_file(&mdbx_path);
    }
}
