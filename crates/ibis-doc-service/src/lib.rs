// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The headless document service (GitHub issue #159, `tasks/doc/design/2026-11-17-159-mcp.md`): files are opened into [`Service`], read and
//! edited through tools by name (`docx_get_text`, `xlsx_set_cells`, ...), and saved. The tools are listed once, in [`catalog`]; the MCP server and
//! the assistant (#231) are thin doors over it. No window, no GPUI: the model (`ibis-doc-model`), the readers and writers (`ibis-formats`) and the
//! calculation (`ibis-calc`) only.

mod catalog;
mod clock;
mod a1;
mod edit;
mod error;
pub mod folder;
pub mod vault;
pub mod save_bytes;
mod git_read;
mod live;
mod paths;
mod picture_file;
mod service;
pub mod categories;
pub mod tools_app;
pub mod tools_accessibility;
mod tools_cbom;
mod tools_compliance;
mod tools_extract;
mod tools_pdf_redaction;
mod tools_docx;
mod tools_docx_layout;
mod tools_docx_more;
mod tools_docx_objects;
mod tools_docx_read;
mod tools_docx_set;
mod tools_docx_struct;
mod tools_pptx;
mod tools_pptx_b;
mod tools_pptx_layout;
mod tools_pptx_table;
mod table_args;
mod tools_transparency;
mod tools_xlsx;
mod tools_chart;
mod tools_pivot;
mod tools_wallet;
mod tools_building;
mod tools_binding;
mod tools_ontology;
mod tools_prefill;
mod tools_query_reports;
mod tools_pdf;
mod tools_sanitize;
mod tools_security;
mod tools_anonymize;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod tools_sanitization_copy;
#[cfg(target_os = "macos")]
mod tools_sanitization_view;
mod tools_mail_merge;
mod tools_consolidate;
mod tools_archive;
mod tools_diff;
mod tools_secops;
mod tools_vba;
mod tools_delivery;
mod tools_spec;
mod tools_a11y;
mod wallet_dcql;
mod wallet_direct_post;
pub use tools_prefill::{
    review_prefill, reviewed_prefill_command, reviewed_prefill_command_with_options,
};
pub use tools_query_reports::{
    ReportParameterControl, ReportParameterKind, batch_query_report_definitions,
    query_report_definition, report_parameter_controls,
};
pub use tools_wallet::run_cli as compare_presentation;
mod tools_xlsx_read;
mod tools_xlsx_set;
mod tools_xlsx_struct;
mod tools_xlsx_sql;
mod tools_xlsx_chart;

pub use catalog::{Access, Tool, catalog, document_tools};
pub use error::ToolError;
pub use live::{MAX_ASSISTANT_PROMPT, LiveDocument, LiveDocuments, LiveHost, LiveInfo, LivePolicy};
pub use service::{DraftToolContext, Limits, McpDlpMode, RemoteLink, Service, is_window_document_id, run_draft_tool};
pub use tools_pptx_layout::{SlideTextMeasurements, TextFitStatus};

pub use tools_xlsx::WorkbookToolContext;

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod tools_reconcile;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod tools_sqlite;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub use tools_sqlite::{DATASET_EXTENSIONS, DESKTOP_TEXT_DATASET_LIMIT, JSON_LINES_RANGE_SQL, SqliteReportBatch, SqliteTableExport, is_sqlite, prepare_selected_datasets_export, prepare_selected_json_lines_preview, prepare_selected_query_refresh, prepare_selected_report_batch, prepare_selected_sqlite_export, run_selected_datasets_tool, run_selected_sqlite_tool, sqlite_tools, trial_selected_report_checks};
pub use ibis_doc_model::comparison_view;
#[cfg(not(target_arch = "wasm32"))]
pub use tools_security::openpgp_keys;
