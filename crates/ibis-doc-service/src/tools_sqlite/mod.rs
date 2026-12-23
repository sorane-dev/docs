// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::path::{Path, PathBuf};

use ibis_doc_model::query::{
    DATASET_MEMORY_LIMIT, DiskDataset, ParquetBound, ParquetPredicate, QColumn, QTable, QType, SqliteInputSchema, SqlitePredicate, SqliteQuerySession,
    SqliteRows, SqliteScalar, FixedWidthField, JetBundleMode, bson_export_sqlite, bson_inspect_schema, dataset_sql_type, db_export_web_app_with_password, db_to_workbook_with_password, dbf_export_sqlite, dbf_inspect_schema, ese_dataset_columns, ese_export_sqlite, ese_inspect_schema, fixed_width_export_sqlite, fixed_width_preview, is_bson_extension, is_dbf_extension, is_ese_extension, is_jet_extension, is_pst_extension, jet_dataset_columns, jet_export_attachments, jet_export_bundle_with_password, jet_export_html_with_password, jet_export_reports_html, jet_export_sqlite_with_password, jet_inspect_form, jet_inspect_schema_with_password, jet_inspect_vba, jet_migration_markdown, jet_transpile_vba, jet_verify_sqlite_with_password, pst_dataset_columns, pst_export_sqlite, pst_list_folders, read_arrow_ipc_dataset, parquet_dataset_columns, read_ese_table_bounded, read_jet_table_bounded, read_parquet_filtered, read_pst_table_bounded, read_sqlite_table_bounded, sqlite_columns,
    sqlite_count, sqlite_dataset_columns, sqlite_execute, sqlite_tables, sync_workbook_to_sqlite_with_deletions, validate_sqlite_select,
};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, boolean, document_id, integer, object, string};
use crate::service::{Args, Limits, Service};
use crate::{ToolError, paths};

pub const DESKTOP_TEXT_DATASET_LIMIT: u64 = 512 * 1024 * 1024;

pub const DATASET_EXTENSIONS: &[&str] = &["csv", "parquet", "arrow", "ipc", "feather", "jsonl", "ndjson", "avro", "sqlite", "sqlite3", "db", "log", "syslog", "mdb", "accdb", "mde", "accde", "dbf", "bson", "edb", "sdb", "ost", "pst"];
const EXTENSIONS: &[&str] = &["sqlite", "sqlite3", "db"];
const JET_EXTENSIONS: &[&str] = &["mdb", "accdb", "mde", "accde"];
const DB_WORKBOOK_EXTENSIONS: &[&str] = &["sqlite", "sqlite3", "db", "mdb", "accdb", "mde", "accde", "dbf", "mdbx"];
const MDBX_EXTENSIONS: &[&str] = &["mdbx"];
const XLSX_EXTENSIONS: &[&str] = &["xlsx"];
const HTML_EXTENSIONS: &[&str] = &["html", "htm"];
const ESE_EXTENSIONS: &[&str] = &["edb", "sdb", "dat"];
const PST_EXTENSIONS: &[&str] = &["ost", "pst"];
const DBF_EXTENSIONS: &[&str] = &["dbf"];
const BSON_EXTENSIONS: &[&str] = &["bson"];
const TENSOR_EXTENSIONS: &[&str] = &["npy", "npz", "safetensors"];
const FIXED_WIDTH_EXTENSIONS: &[&str] = &["dat", "txt", "prn", "fwf", "zengin"];
const LEGACY_XML_EXTENSIONS: &[&str] = &["dxl", "xml"];
const PATH: &str = "path";
const MAX_FILTERS: usize = 16;
const REPORT_DEFINITION_BYTES: usize = 32 * 1024;

const TOOLS: &[Tool] = &[
    Tool {
        name: "app_list_sqlite_tables",
        description: "List ordinary tables in a standalone SQLite database.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[source_path()], &[PATH]),
        run: list_tables,
    },
    Tool {
        name: "app_get_sqlite_table_schema",
        description: "Inspect the column names, declared types, nullability flags and primary key of a SQLite table.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[source_path(), table_name()], &[PATH, "table"]),
        run: describe_table,
    },
    Tool {
        name: "app_get_jet_schema",
        description: "Inspect tables, columns, indexes, relationships, saved query SQL, forms, and VBA module names in a Microsoft Access (.mdb/.accdb) database.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .mdb or .accdb file under an allowed folder.")),
            ("password", string("Optional database password for encrypted .mdb/.accdb files.")),
        ], &[PATH]),
        run: inspect_jet_schema,
    },
    Tool {
        name: "app_get_jet_migration_markdown",
        description: "Generate a Markdown migration specification with a Mermaid erDiagram, saved query SQL, and form/VBA inventory for a Microsoft Access (.mdb/.accdb) database.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[("path", string("Path to a local .mdb or .accdb file under an allowed folder."))], &[PATH]),
        run: migration_markdown_jet,
    },
    Tool {
        name: "app_get_jet_vba",
        description: "Extract VBA module source code from a Microsoft Access (.mdb/.accdb) database for migration to Apps Script or modern workflows.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .mdb or .accdb file under an allowed folder.")),
            ("module", string("Optional VBA module name to extract (omit to return all modules).")),
        ], &[PATH]),
        run: inspect_jet_vba,
    },
    Tool {
        name: "app_get_jet_form",
        description: "Inspect form or report properties and bound controls in a Microsoft Access (.mdb/.accdb) database.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .mdb or .accdb file under an allowed folder.")),
            ("form", string("Exact form or report name from app_get_jet_schema.")),
        ], &[PATH, "form"]),
        run: inspect_jet_form,
    },
    Tool {
        name: "app_export_jet_bundle",
        description: "Dump a machine-readable reverse-engineering JSON bundle of a Microsoft Access (.mdb/.accdb) database in 'metadata', 'code', or 'full' mode.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .mdb or .accdb file under an allowed folder.")),
            ("mode", json!({"type": "string", "enum": ["metadata", "code", "full"], "description": "Bundle detail level: 'metadata' (schema, queries, decoded forms), 'code' (metadata + VBA source, default), or 'full' (code + bounded table rows)."})),
            ("max_rows_per_table", integer("Maximum rows per table in 'full' mode (default 100, maximum 1000).")),
            ("sections", json!({
                "type": "array",
                "minItems": 1,
                "items": {
                    "type": "string",
                    "enum": ["database_properties", "tables", "linked_tables", "relationships", "queries", "forms", "macros", "vba_modules", "cross_references", "table_data"]
                },
                "description": "Optional list of bundle sections to return (format, mode, and summary are always retained)."
            })),
            ("password", string("Optional database password for encrypted .mdb/.accdb files.")),
        ], &[PATH]),
        run: export_jet_bundle,
    },
    Tool {
        name: "app_get_jet_sqlite_verification",
        description: "Verify an exported SQLite database against its source Access (.mdb/.accdb) database (row counts, values by primary key, foreign keys, and view execution).",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to the source .mdb or .accdb file under an allowed folder.")),
            ("sqlite_path", string("Path to the exported .sqlite, .sqlite3, or .db file under an allowed folder.")),
            ("password", string("Optional source Access database password.")),
        ], &[PATH, "sqlite_path"]),
        run: verify_jet_sqlite,
    },
    Tool {
        name: "app_export_jet_sqlite",
        description: "Materialize user tables from a Microsoft Access (.mdb/.accdb) database into a standalone SQLite file via Turso for fast repeated querying.",
        access: Access::Edit,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .mdb or .accdb file under an allowed folder.")),
            ("output", string("Destination .sqlite, .sqlite3, or .db file path under an allowed folder.")),
            ("tables", json!({"type": "array", "minItems": 1, "maxItems": 256, "items": string("Exact table name from app_get_jet_schema.")})),
            ("report_output", string("Optional path to a new JSON extraction and verification report.")),
            ("overwrite", boolean("Overwrite an existing output file (default false).")),
            ("password", string("Optional database password for encrypted .mdb/.accdb files.")),
        ], &[PATH, "output"]),
        run: export_jet_sqlite,
    },
    Tool {
        name: "app_export_jet_attachments",
        description: "Export Access Attachment and Binary/OLE column payloads to an output directory along with manifest.json.",
        access: Access::Edit,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .mdb or .accdb file under an allowed folder.")),
            ("output_dir", string("Destination directory path under an allowed folder.")),
            ("tables", json!({"type": "array", "minItems": 1, "maxItems": 256, "items": string("Exact table name from app_get_jet_schema.")})),
            ("overwrite", boolean("Overwrite existing exported files (default false).")),
        ], &[PATH, "output_dir"]),
        run: export_jet_attachments,
    },
    Tool {
        name: "app_export_jet_html",
        description: "Generate a self-contained interactive HTML explorer (schema, relationships, data browser, form wireframes, queries, macros, VBA) for an Access database.",
        access: Access::Edit,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .mdb or .accdb file under an allowed folder.")),
            ("output", string("Destination .html or .htm file path under an allowed folder.")),
            ("max_rows_per_table", integer("Maximum sample rows per table embedded in the HTML viewer (default 200, maximum 1000).")),
            ("overwrite", boolean("Overwrite an existing HTML file (default false).")),
            ("password", string("Optional database password for encrypted .mdb/.accdb files.")),
        ], &[PATH, "output"]),
        run: export_jet_html,
    },
    Tool {
        name: "app_export_database_xlsx",
        description: "Export a SQLite (.sqlite/.sqlite3/.db), Access (.mdb/.accdb), or dBase (.dbf) database into a multi-sheet .xlsx workbook (_Schema + one sheet per table) for viewing and editing in soraneDocs.",
        access: Access::Edit,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .sqlite, .sqlite3, .db, .mdb, .accdb, or .dbf file under an allowed folder.")),
            ("output", string("Destination .xlsx file path under an allowed folder.")),
            ("max_rows_per_table", integer("Maximum rows per table exported into each worksheet (default 5000, maximum 50000).")),
            ("overwrite", boolean("Overwrite an existing .xlsx file (default false).")),
            ("password", string("Optional database password for encrypted .mdb/.accdb files.")),
        ], &[PATH, "output"]),
        run: export_db_xlsx,
    },
    Tool {
        name: "app_apply_xlsx_to_sqlite",
        description: "Diff edited worksheet(s) in an .xlsx workbook against a SQLite database (by primary key or _rowid_) and commit inserts and updates atomically. Rows missing from the workbook are preserved by default.",
        access: Access::Edit,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to the target local .sqlite, .sqlite3, or .db file under an allowed folder.")),
            ("xlsx_path", string("Path to the edited .xlsx workbook under an allowed folder.")),
            ("table", string("Optional exact table name to sync (omit to sync all matching table worksheets).")),
            ("delete_missing", boolean("Delete database rows absent from the worksheet. Enable only for a complete, authoritative workbook (default false).")),
        ], &[PATH, "xlsx_path"]),
        run: sync_sqlite_from_xlsx,
    },
    Tool {
        name: "app_export_database_web_app",
        description: "Generate a self-contained interactive Web CRUD prototype (HTML + CSS + JS with Datasheet/Form views, FK dropdowns, localStorage persistence, and SQLite patch SQL export) from a SQLite, Access, or dBase database.",
        access: Access::Edit,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .sqlite, .sqlite3, .db, .mdb, .accdb, or .dbf file under an allowed folder.")),
            ("output", string("Destination .html or .htm file path under an allowed folder.")),
            ("max_rows_per_table", integer("Maximum rows per table embedded in the CRUD prototype (default 1000, maximum 5000).")),
            ("overwrite", boolean("Overwrite an existing HTML file (default false).")),
            ("password", string("Optional database password for encrypted .mdb/.accdb files.")),
        ], &[PATH, "output"]),
        run: export_db_web_app,
    },
    Tool {
        name: "app_export_database_mdbx",
        description: "Package a SQLite (.sqlite/.sqlite3/.db) or Access (.mdb/.accdb) database into an OPC-compliant .mdbx container (ZIP with [Content_Types].xml, _rels/.rels, db/database.sqlite, db/manifest.json, and Access design assets).",
        access: Access::Edit,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .sqlite, .sqlite3, .db, .mdb, or .accdb file under an allowed folder.")),
            ("output", string("Destination .mdbx file path under an allowed folder.")),
            ("overwrite", boolean("Overwrite an existing .mdbx file (default false).")),
            ("password", string("Optional database password for encrypted .mdb/.accdb files.")),
        ], &[PATH, "output"]),
        run: export_db_mdbx,
    },
    Tool {
        name: "app_export_jet_reports_html",
        description: "Generate a printable @media print HTML report template from Access forms/reports with bound record data.",
        access: Access::Edit,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .mdb or .accdb file under an allowed folder.")),
            ("output", string("Destination .html or .htm file path under an allowed folder.")),
            ("report", string("Optional exact form or report name (omit to include all forms/reports).")),
            ("max_rows", integer("Maximum bound records per report (default 200, maximum 1000).")),
            ("overwrite", boolean("Overwrite an existing HTML file (default false).")),
            ("password", string("Optional database password for encrypted .mdb/.accdb files.")),
        ], &[PATH, "output"]),
        run: export_jet_reports_html,
    },
    Tool {
        name: "app_get_jet_vba_javascript",
        description: "Transpile Access VBA modules (.mdb/.accdb) into annotated JavaScript and SQLite SQL hints.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .mdb or .accdb file under an allowed folder.")),
            ("module", string("Optional specific VBA module name to transpile.")),
            ("password", string("Optional database password for encrypted .mdb/.accdb files.")),
        ], &[PATH]),
        run: transpile_jet_vba,
    },
    Tool {
        name: "app_get_ese_schema",
        description: "Inspect tables and column schemas in an ESE / JET Blue (.edb, .sdb, .dat) database.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[("path", string("Path to a local .edb, .sdb, or .dat file under an allowed folder."))], &[PATH]),
        run: inspect_ese_schema,
    },
    Tool {
        name: "app_export_ese_sqlite",
        description: "Materialize tables from an ESE / JET Blue (.edb, .sdb, .dat) database into a standalone SQLite file via Turso.",
        access: Access::Edit,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .edb, .sdb, or .dat file under an allowed folder.")),
            ("output", string("Destination .sqlite, .sqlite3, or .db file path under an allowed folder.")),
            ("tables", json!({"type": "array", "minItems": 1, "maxItems": 256, "items": string("Exact table name from app_get_ese_schema.")})),
            ("overwrite", boolean("Overwrite an existing output file (default false).")),
        ], &[PATH, "output"]),
        run: export_ese_sqlite,
    },
    Tool {
        name: "app_list_pst_folders",
        description: "List folder hierarchy and item counts in an Outlook (.ost/.pst) file. Use 'folders' or 'messages' as table in datasets.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[("path", string("Path to a local .ost or .pst file under an allowed folder."))], &[PATH]),
        run: list_pst_folders,
    },
    Tool {
        name: "app_export_pst_sqlite",
        description: "Materialize Outlook (.ost/.pst) 'folders' and 'messages' tables into a standalone SQLite file via Turso for fast repeated querying.",
        access: Access::Edit,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .ost or .pst file under an allowed folder.")),
            ("output", string("Destination .sqlite, .sqlite3, or .db file path under an allowed folder.")),
            ("tables", json!({"type": "array", "minItems": 1, "maxItems": 2, "items": json!({"type": "string", "enum": ["folders", "messages"]})})),
            ("overwrite", boolean("Overwrite an existing output file (default false).")),
        ], &[PATH, "output"]),
        run: export_pst_sqlite,
    },
    Tool {
        name: "app_get_dbf_schema",
        description: "Inspect field definitions, record count, and character encoding in a dBase / FoxPro (.dbf) file.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[("path", string("Path to a local .dbf file under an allowed folder."))], &[PATH]),
        run: inspect_dbf_schema,
    },
    Tool {
        name: "app_export_dbf_sqlite",
        description: "Materialize a dBase / FoxPro (.dbf) file into a standalone SQLite file via Turso for fast repeated querying.",
        access: Access::Edit,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .dbf file under an allowed folder.")),
            ("output", string("Destination .sqlite, .sqlite3, or .db file path under an allowed folder.")),
            ("table", string("Optional SQLite table name (default: input file stem).")),
            ("overwrite", boolean("Overwrite an existing output file (default false).")),
        ], &[PATH, "output"]),
        run: export_dbf_sqlite,
    },
    Tool {
        name: "app_get_legacy_xml_structure",
        description: "Inspect Lotus Notes DXL (.dxl) or FileMaker DDR / fmresultset (.xml) exports into structured JSON.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[("path", string("Path to a local .dxl or .xml file under an allowed folder."))], &[PATH]),
        run: inspect_legacy_xml,
    },
    Tool {
        name: "app_get_fixed_width_rows",
        description: "Preview rows from a fixed-width record file (.dat/.txt/.zengin) using byte-width field definitions and Shift-JIS or UTF-8 decoding.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local fixed-width .dat/.txt/.prn/.fwf/.zengin file under an allowed folder.")),
            ("fields", json!({"type": "array", "minItems": 1, "maxItems": 512, "items": object(&[
                ("name", string("Column name.")),
                ("width", integer("Field width in bytes.")),
                ("type", json!({"type": "string", "enum": ["text", "integer", "decimal", "boolean", "datetime"]})),
            ], &["name", "width"])})),
            ("encoding", string("Character encoding (default 'utf-8'; e.g. 'shift_jis', 'cp932', 'windows-1252').")),
            ("skip_header_lines", integer("Number of leading header lines to skip (default 0).")),
            ("limit", integer("Maximum preview rows to return (default 50, maximum 200).")),
        ], &[PATH, "fields"]),
        run: preview_fixed_width,
    },
    Tool {
        name: "app_export_fixed_width_sqlite",
        description: "Materialize a fixed-width record file (.dat/.txt/.zengin) into a standalone SQLite file via Turso using byte-width field definitions.",
        access: Access::Edit,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local fixed-width .dat/.txt/.prn/.fwf/.zengin file under an allowed folder.")),
            ("output", string("Destination .sqlite, .sqlite3, or .db file path under an allowed folder.")),
            ("fields", json!({"type": "array", "minItems": 1, "maxItems": 512, "items": object(&[
                ("name", string("Column name.")),
                ("width", integer("Field width in bytes.")),
                ("type", json!({"type": "string", "enum": ["text", "integer", "decimal", "boolean", "datetime"]})),
            ], &["name", "width"])})),
            ("table", string("Optional SQLite table name (default: input file stem).")),
            ("encoding", string("Character encoding (default 'utf-8'; e.g. 'shift_jis', 'cp932', 'windows-1252').")),
            ("skip_header_lines", integer("Number of leading header lines to skip (default 0).")),
            ("overwrite", boolean("Overwrite an existing output file (default false).")),
        ], &[PATH, "output", "fields"]),
        run: export_fixed_width_sqlite,
    },
    Tool {
        name: "app_apply_sqlite_statements",
        description: "Execute one or more SQLite INSERT, UPDATE, DELETE, or DDL statements in a transaction against a local SQLite file via Turso.",
        access: Access::Edit,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .sqlite, .sqlite3, or .db file under an allowed folder.")),
            ("sql", string("Single SQL statement to execute (use either sql or statements).")),
            ("params", json!({"type": "array", "maxItems": 100, "description": "Optional positional ? parameters for sql."})),
            ("statements", json!({"type": "array", "minItems": 1, "maxItems": 256, "items": object(&[
                ("sql", string("SQL statement.")),
                ("params", json!({"type": "array", "maxItems": 100})),
            ], &["sql"])})),
            ("foreign_keys", boolean("Enforce PRAGMA foreign_keys = ON (default true).")),
        ], &[PATH]),
        run: execute_sqlite,
    },
    Tool {
        name: "app_get_bson_schema",
        description: "Inspect inferred fields and document count in a MongoDB BSON (.bson) dump file.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[("path", string("Path to a local .bson file under an allowed folder."))], &[PATH]),
        run: inspect_bson_schema,
    },
    Tool {
        name: "app_export_bson_sqlite",
        description: "Materialize a MongoDB BSON (.bson) dump into a standalone SQLite file via Turso for fast repeated querying.",
        access: Access::Edit,
        returns_content: true,
        schema: &|| object(&[
            ("path", string("Path to a local .bson file under an allowed folder.")),
            ("output", string("Destination .sqlite, .sqlite3, or .db file path under an allowed folder.")),
            ("table", string("Optional SQLite table name (default: input file stem).")),
            ("overwrite", boolean("Overwrite an existing output file (default false).")),
        ], &[PATH, "output"]),
        run: export_bson_sqlite,
    },
    Tool {
        name: "app_get_tensor_info",
        description: "Inspect tensor shapes, dtypes, and metadata in NumPy (.npy/.npz) or SafeTensors (.safetensors) files.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[("path", string("Path to a local .npy, .npz, or .safetensors file under an allowed folder."))], &[PATH]),
        run: inspect_tensor,
    },
    Tool {
        name: "app_get_sqlite_dataset_schema",
        description: "Inspect SQL column names and storage types before writing a query. Use the same datasets array as app_get_sqlite_query_result. Returns schema without rows.",
        access: Access::Read,
        returns_content: true,
        schema: &|| object(&[datasets_property()], &["datasets"]),
        run: describe_datasets,
    },
    Tool {
        name: "app_get_dataset_join_check",
        description: "Check join multiplicity and missing keys for two selected SQL datasets. Reports counts only, including how many left rows an inner join would repeat. Use before summing values from the left table.",
        access: Access::Read,
        returns_content: true,
        schema: &|| {
            let endpoint = || object(&[
                ("alias", string("Dataset alias.")),
                ("keys", json!({"type":"array","minItems":1,"maxItems":8,"uniqueItems":true,
                    "items":{"type":"string","minLength":1},"description":"Key columns in matching order."})),
            ], &["alias","keys"]);
            object(&[datasets_property(), ("left", endpoint()), ("right", endpoint())],
                &["datasets","left","right"])
        },
        run: check_dataset_join,
    },
    Tool {
        name: "app_get_sqlite_query_result",
        description: "Run one read-only SQLite SELECT (including WITH) and preview its result. Increase limit for a larger preview.",
        access: Access::Read,
        returns_content: true,
        schema: &|| {
            let mut props = query_properties();
            props.push((
                "limit",
                integer("Maximum preview rows (default 50, maximum 1000)."),
            ));
            object(&props, &["sql"])
        },
        run: query,
    },
    Tool {
        name: "xlsx_insert_sqlite_query_table",
        description: "Run one read-only SQLite SELECT and write its complete result to a new Excel table at a blank destination. Refuses results above the export limit.",
        access: Access::Edit,
        returns_content: true,
        schema: &|| {
            let mut props = query_properties();
            props.extend([
                document_id(),
                ("destination_sheet", string("Worksheet for the new table.")),
                ("anchor", string("Top-left cell in A1 form.")),
                ("parameter_controls", json!({"type":"array","maxItems":12,"items":object(&[
                    ("name", string("Shared parameter name across reports.")),
                    ("label", string("Selector label.")),
                    ("slot", integer("One-based position in params.")),
                    ("kind", json!({"type":"string","enum":["text","integer","number"]})),
                    ("sheet", string("Worksheet containing choices.")),
                    ("range", string("Two columns, database value followed by display label. Exclude headers.")),
                ], &["name","label","slot","kind","sheet","range"])})),
            ]);
            object(
                &props,
                &["sql", "document_id", "destination_sheet", "anchor"],
            )
        },
        run: query_to_table,
    },
    Tool {
        name: "xlsx_refresh_query_table",
        description: "Re-run the saved query after binding its source files in order, replace the table, and refresh its linked pivots and charts in one edit. Returns input schema changes as warnings.",
        access: Access::Edit,
        returns_content: false,
        schema: &|| {
            object(
                &[
                    document_id(),
                    ("table", string("Table name from xlsx_list_query_reports.")),
                    parameter_values_property(),
                    (
                        "sources",
                        json!({"type":"array","minItems":1,"maxItems":8,"items":string("File path in an allowed folder. Use the order in the saved report.")}),
                    ),
                ],
                &["document_id", "table", "sources"],
            )
        },
        run: refresh_query_table,
    },
    Tool {
        name: "xlsx_refresh_query_reports",
        description: "Preview or atomically refresh workbook query reports from shared file bindings. Preview reports row counts and input schema changes and checks for overlap without editing.",
        access: Access::Edit,
        returns_content: true,
        schema: &|| {
            object(
                &[
                    document_id(),
                    parameter_values_property(),
                    ("snapshot_id", string("Apply the most recent successful preview without rereading its sources.")),
                    (
                        "bindings",
                        json!({
                            "type":"object", "minProperties":1, "maxProperties":96,
                            "description":"Map saved source file names to authorized file paths.",
                            "additionalProperties":{"type":"string"}
                        }),
                    ),
                    (
                        "tables",
                        json!({"type":"array","minItems":1,"maxItems":12,"uniqueItems":true,"items":{"type":"string"},
                "description":"Optional query table names. Omit to refresh all reports (up to 12 per call)."}),
                    ),
                    (
                        "metrics",
                        json!({"type":"array","maxItems":48,
                            "description":"Optional numeric columns to sum before and after refresh.",
                            "items": object(&[
                                ("table", string("Query report table to compare.")),
                                ("column", string("Exact numeric result column name.")),
                            ], &["table","column"]),
                        }),
                    ),
                    (
                        "arrow_disk",
                        boolean("Experimental: stage identical Arrow IPC dataset bindings once in a private temporary database for this batch."),
                    ),
                    (
                        "preview",
                        boolean("Validate without editing and report row changes (default false)."),
                    ),
                ],
                &["document_id"],
            )
        },
        run: refresh_query_reports,
    },
    Tool {
        name: "app_get_sqlite_row_counts",
        description: "Count SQLite table rows with optional filters and grouping by one column. NULL forms its own group. Grouped results are sorted by descending count.",
        access: Access::Read,
        returns_content: true,
        schema: &|| {
            object(
                &[
                    source_path(),
                    table_name(),
                    (
                        "group_by",
                        string("Optional exact column name to group by."),
                    ),
                    (
                        "filters",
                        json!({
                            "type": "array",
                            "description": "Include only rows that match all conditions.",
                            "maxItems": MAX_FILTERS,
                            "items": object(&[
                                ("column", string("Exact column name.")),
                                ("operator", json!({"enum": ["eq", "ne", "lt", "le", "gt", "ge", "is_null", "is_not_null"]})),
                                ("value", json!({"type": ["string", "number"], "description": "Required for comparisons. Omit for is_null and is_not_null."})),
                            ], &["column", "operator"]),
                        }),
                    ),
                    (
                        "limit",
                        integer(
                            "Maximum returned groups (default 25, maximum 100). Does not limit the rows counted.",
                        ),
                    ),
                ],
                &[PATH, "table"],
            )
        },
        run: count_rows,
    },
];

pub fn sqlite_tools() -> &'static [Tool] {
    TOOLS
}

/// Run against the file selected by the desktop user. A model-supplied path cannot select a source.
pub fn run_selected_sqlite_tool(path: &Path, name: &str, args: Value) -> Result<Value, ToolError> {
    run_selected_datasets_tool(std::slice::from_ref(&path.to_path_buf()), name, args)
}

pub fn run_selected_datasets_tool(
    paths: &[PathBuf],
    name: &str,
    mut args: Value,
) -> Result<Value, ToolError> {
    let mut service = selected_sources(paths, &mut args)?;
    let tool = TOOLS
        .iter()
        .find(|tool| tool.name == name && tool.access == Access::Read)
        .ok_or_else(|| {
            ToolError::new("unsupported_operation", "no SQLite read tool by that name")
        })?;
    (tool.run)(&mut service, &args)
}

fn selected_sources(paths: &[PathBuf], args: &mut Value) -> Result<Service, ToolError> {
    let object = args
        .as_object_mut()
        .ok_or_else(|| ToolError::invalid("the arguments are not an object"))?;
    if object.contains_key(PATH) {
        return Err(ToolError::invalid(
            "files are selected in the assistant panel",
        ));
    }
    if let Some(datasets) = object.get_mut("datasets") {
        let entries = datasets
            .as_array_mut()
            .ok_or_else(|| ToolError::invalid("datasets must be an array"))?;
        for entry in entries {
            let source = entry
                .str_arg("source")?
                .parse::<usize>()
                .ok()
                .and_then(|index| index.checked_sub(1))
                .and_then(|index| paths.get(index))
                .ok_or_else(|| ToolError::invalid("source must be a selected file number"))?;
            entry["source"] = json!(
                source
                    .to_str()
                    .ok_or_else(|| ToolError::invalid("path is not valid UTF-8"))?
            );
        }
    } else if let Some(path) = paths
        .iter()
        .find(|path| is_sqlite(path) || is_jet_extension(path) || is_ese_extension(path) || is_pst_extension(path))
    {
        object.insert(
            PATH.into(),
            json!(
                path.to_str()
                    .ok_or_else(|| ToolError::invalid("path is not valid UTF-8"))?
            ),
        );
    }
    Ok(selected_file_service(paths))
}

fn selected_file_service(paths: &[PathBuf]) -> Service {
    let folders = paths
        .iter()
        .filter_map(|path| path.parent().map(Path::to_path_buf))
        .collect::<Vec<_>>();
    Service::new(&folders, true, Limits {
        max_text_dataset_file_size: Some(DESKTOP_TEXT_DATASET_LIMIT),
        ..Limits::default()
    })
}

pub fn is_sqlite(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

fn source_path() -> (&'static str, Value) {
    (
        PATH,
        string("Path to a standalone .sqlite, .sqlite3 or .db file under an allowed folder."),
    )
}

fn table_name() -> (&'static str, Value) {
    ("table", string("Exact table name from app_list_sqlite_tables."))
}

fn database(service: &Service, args: &Value) -> Result<PathBuf, ToolError> {
    let path = paths::resolve(&service.allow_dirs, args.str_arg(PATH)?, EXTENSIONS, true)?;
    let metadata = std::fs::metadata(&path).map_err(sqlite_error)?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a SQLite database file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "SQLite database exceeds the file size limit",
        ));
    }
    Ok(path)
}

fn sqlite_error(error: impl ToString) -> ToolError {
    ToolError::new("sqlite_error", error.to_string())
}


mod legacy_db;
mod query;
mod reports;

use legacy_db::*;
pub use query::{
    JSON_LINES_RANGE_SQL, SqliteTableExport, prepare_selected_datasets_export,
    prepare_selected_json_lines_preview, prepare_selected_sqlite_export,
};
use query::*;
pub(crate) use crate::tools_query_reports::{
    batch_query_report_definitions, check_report_budget, parse_scalar, query_report_definition,
    report_parameter_controls, sql_params, validate_report_checks,
};
pub use reports::{
    SqliteReportBatch, prepare_selected_query_refresh, prepare_selected_report_batch,
    trial_selected_report_checks,
};
pub(crate) use reports::ReviewedReportRefresh;
use reports::*;

#[cfg(test)]
#[path = "../tools_sqlite_boundary_tests.rs"]
mod boundary_tests;
