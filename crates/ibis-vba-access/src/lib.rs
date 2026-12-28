// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Portable Microsoft Access VBA object model (`AccessHost`), Access SQL -> SQLite normalizer,
//! and pluggable database backend (`AccessDbBackend`) built on top of `ibis-vba`.
//!
//! This crate has zero native OS, filesystem, or database-driver dependencies so it compiles
//! identically for both native (`ibis-vba-runtime` + `turso_core`) and WebAssembly
//! (`ibis-vba-web` + browser SQLite-WASM).

pub mod access_host;
pub mod access_sql;

pub use access_host::{
    AccessControlState, AccessDbBackend, AccessDoCmdAction, AccessFormState, AccessHost,
    AccessModuleSpec, AccessQueryResult, AccessRunError, AccessScalarJson, AccessUdfInfo,
    AccessVbaProject, CompiledAccessModule, NoDbBackend, RunAccessMacroOptions,
    RunAccessMacroResult, access_automation_bindings, compile_access_modules, list_callable_udfs,
    run_access_macro_with_backend, strip_vba_attributes,
};
pub use access_sql::{
    is_read_only_sql, is_safe_writable_sql, normalize_access_sql, quote_sqlite_ident,
};
