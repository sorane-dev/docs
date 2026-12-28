// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Dedicated WebAssembly worker module hosting `ibis-vba` + `ibis-vba-access` for browser-based
//! Microsoft Access (`.mdbx`) execution (`www/access-app/db-worker.mjs`).
//!
//! Built separately from `ibis-office-app` into `www/pkg/vba/` so the VBA engine adds zero bytes
//! to the main editor bundle or initial PWA precache.

use ibis_vba_access::{
    AccessDbBackend, AccessModuleSpec, AccessQueryResult, AccessScalarJson, AccessUdfInfo,
    AccessVbaProject, RunAccessMacroOptions, is_read_only_sql, is_safe_writable_sql,
    normalize_access_sql,
};
#[cfg(any(target_family = "wasm", test))]
use ibis_vba_access::NoDbBackend;
use serde::{Deserialize, Serialize};

#[cfg(target_family = "wasm")]
use wasm_bindgen::prelude::*;

const MAX_RESULT_ROWS: usize = 100_000;
const MAX_RESULT_COLS: usize = 256;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LoadProjectSummaryJson {
    pub module_count: usize,
    pub skipped_modules: Vec<String>,
    pub udfs: Vec<AccessUdfInfo>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct JsQueryResponse {
    #[serde(default)]
    columns: Vec<String>,
    #[serde(default)]
    rows: Vec<Vec<AccessScalarJson>>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct JsExecResponse {
    #[serde(default)]
    changes: usize,
    #[serde(default)]
    error: Option<String>,
}

fn decode_query_response(raw_json: &str) -> Result<AccessQueryResult, String> {
    let parsed: JsQueryResponse =
        serde_json::from_str(raw_json).map_err(|e| format!("invalid SQL query bridge JSON: {e}"))?;
    if let Some(err) = parsed.error.filter(|s| !s.is_empty()) {
        return Err(err);
    }
    let width = parsed.columns.len().min(MAX_RESULT_COLS);
    let columns = parsed.columns.into_iter().take(width).collect();
    let rows = parsed
        .rows
        .into_iter()
        .take(MAX_RESULT_ROWS)
        .map(|row| {
            row.into_iter()
                .take(width)
                .map(|cell| cell.to_vba())
                .collect()
        })
        .collect();
    Ok(AccessQueryResult { columns, rows })
}

fn decode_exec_response(raw_json: &str) -> Result<usize, String> {
    let parsed: JsExecResponse =
        serde_json::from_str(raw_json).map_err(|e| format!("invalid SQL exec bridge JSON: {e}"))?;
    if let Some(err) = parsed.error.filter(|s| !s.is_empty()) {
        return Err(err);
    }
    Ok(parsed.changes)
}

/// Callback-backed SQL engine bridge (used by JS SQLite-WASM in `db-worker.mjs` and native tests).
pub struct CallbackDbBackend<Q, E> {
    db_name: String,
    read_only: bool,
    query_fn: Q,
    exec_fn: E,
}

impl<Q, E> CallbackDbBackend<Q, E>
where
    Q: FnMut(&str) -> Result<String, String>,
    E: FnMut(&str) -> Result<String, String>,
{
    pub fn new(db_name: impl Into<String>, read_only: bool, query_fn: Q, exec_fn: E) -> Self {
        Self {
            db_name: db_name.into(),
            read_only,
            query_fn,
            exec_fn,
        }
    }
}

impl<Q, E> AccessDbBackend for CallbackDbBackend<Q, E>
where
    Q: FnMut(&str) -> Result<String, String>,
    E: FnMut(&str) -> Result<String, String>,
{
    fn name(&self) -> &str {
        &self.db_name
    }

    fn query(&mut self, sql: &str) -> Result<AccessQueryResult, String> {
        if !is_read_only_sql(sql) {
            return Err(
                "Only read-only SELECT queries are permitted in Recordset/domain lookups"
                    .to_owned(),
            );
        }
        let raw = (self.query_fn)(sql)?;
        decode_query_response(&raw)
    }

    fn execute(&mut self, sql: &str) -> Result<usize, String> {
        if self.read_only {
            return Err("Permission denied: Access database is opened read-only".to_owned());
        }
        if !is_safe_writable_sql(sql) {
            return Err("SQL statement is not permitted by Access sandbox policy".to_owned());
        }
        let raw = (self.exec_fn)(sql)?;
        decode_exec_response(&raw)
    }
}

/// Normalize Microsoft Access SQL syntax into SQLite-compatible SQL.
#[cfg_attr(target_family = "wasm", wasm_bindgen)]
pub fn normalize_access_sql_wasm(sql: &str) -> String {
    normalize_access_sql(sql)
}

/// Stateful WebAssembly Access VBA session holding pre-compiled modules for fast repeated
/// SQLite UDF calls and form/macro executions.
#[cfg_attr(target_family = "wasm", wasm_bindgen)]
#[derive(Default)]
pub struct WasmAccessVbaSession {
    project: AccessVbaProject,
}

impl WasmAccessVbaSession {
    pub fn load_modules_inner(&mut self, modules_json: &str) -> Result<String, String> {
        let specs: Vec<AccessModuleSpec> = serde_json::from_str(modules_json)
            .map_err(|e| format!("invalid VBA modules JSON: {e}"))?;
        let project = AccessVbaProject::from_specs(&specs, true)?;
        let loaded_names: std::collections::HashSet<String> = project
            .modules()
            .iter()
            .map(|m| m.name.to_lowercase())
            .collect();
        let skipped_modules: Vec<String> = specs
            .iter()
            .filter(|s| !loaded_names.contains(&s.name.to_lowercase()))
            .map(|s| s.name.clone())
            .collect();
        let summary = LoadProjectSummaryJson {
            module_count: project.modules().len(),
            skipped_modules,
            udfs: project.udfs().to_vec(),
        };
        self.project = project;
        serde_json::to_string(&summary).map_err(|e| e.to_string())
    }

    pub fn call_udf_inner(
        &self,
        fn_name: &str,
        args_json: &str,
        backend: Box<dyn AccessDbBackend>,
    ) -> Result<String, String> {
        let args: Vec<AccessScalarJson> = if args_json.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(args_json).map_err(|e| format!("invalid UDF args JSON: {e}"))?
        };
        let result = self
            .project
            .call_udf(fn_name, &args, backend)
            .map_err(|e| e.to_string())?;
        serde_json::to_string(&result).map_err(|e| e.to_string())
    }

    pub fn run_macro_inner(
        &self,
        req_json: &str,
        backend: Box<dyn AccessDbBackend>,
    ) -> Result<String, String> {
        let opts: RunAccessMacroOptions = serde_json::from_str(req_json)
            .map_err(|e| format!("invalid RunAccessMacroOptions JSON: {e}"))?;
        let res = self
            .project
            .run_macro(&opts, backend)
            .map_err(|e| e.to_string())?;
        serde_json::to_string(&res).map_err(|e| e.to_string())
    }
}

#[cfg(target_family = "wasm")]
fn js_error_to_string(err: JsValue) -> String {
    if let Some(s) = err.as_string() {
        return s;
    }
    if let Ok(msg) = js_sys::Reflect::get(&err, &JsValue::from_str("message"))
        && let Some(s) = msg.as_string()
    {
        return s;
    }
    format!("{err:?}")
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen]
impl WasmAccessVbaSession {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Compile and cache Access VBA modules (`AccessModuleSpec[]` JSON), returning a JSON summary
    /// with discovered public standard-module UDFs eligible for dynamic SQLite registration.
    pub fn load_modules(&mut self, modules_json: &str) -> Result<String, String> {
        self.load_modules_inner(modules_json)
    }

    /// Invoke a loaded pure VBA `Function` without DB access (fast path for string/code UDFs).
    pub fn call_udf(&self, fn_name: &str, args_json: &str) -> Result<String, String> {
        self.call_udf_inner(fn_name, args_json, Box::new(NoDbBackend))
    }

    /// Invoke a loaded VBA `Function` with read-only SQLite access (for UDFs calling `DLookup` etc.).
    pub fn call_udf_with_db(
        &self,
        fn_name: &str,
        args_json: &str,
        query_cb: &js_sys::Function,
    ) -> Result<String, String> {
        let q_cb = query_cb.clone();
        let backend = CallbackDbBackend::new(
            "database.sqlite",
            true,
            move |sql: &str| {
                let ret = q_cb
                    .call1(&JsValue::NULL, &JsValue::from_str(sql))
                    .map_err(js_error_to_string)?;
                ret.as_string()
                    .ok_or_else(|| "SQLite query bridge must return JSON string".to_owned())
            },
            |_sql: &str| Err("UDF execution is read-only".to_owned()),
        );
        self.call_udf_inner(fn_name, args_json, Box::new(backend))
    }

    /// Execute any Access VBA procedure (`Module.Proc`, `Proc`, or `Form_*.Control_Event`)
    /// synchronously against the worker's SQLite-WASM database callbacks.
    pub fn run_macro(
        &self,
        req_json: &str,
        query_cb: &js_sys::Function,
        exec_cb: &js_sys::Function,
    ) -> Result<String, String> {
        let opts: RunAccessMacroOptions = serde_json::from_str(req_json)
            .map_err(|e| format!("invalid RunAccessMacroOptions JSON: {e}"))?;
        let read_only = opts.read_only;
        let q_cb = query_cb.clone();
        let e_cb = exec_cb.clone();
        let backend = CallbackDbBackend::new(
            "database.sqlite",
            read_only,
            move |sql: &str| {
                let ret = q_cb
                    .call1(&JsValue::NULL, &JsValue::from_str(sql))
                    .map_err(js_error_to_string)?;
                ret.as_string()
                    .ok_or_else(|| "SQLite query bridge must return JSON string".to_owned())
            },
            move |sql: &str| {
                let ret = e_cb
                    .call1(&JsValue::NULL, &JsValue::from_str(sql))
                    .map_err(js_error_to_string)?;
                ret.as_string()
                    .ok_or_else(|| "SQLite exec bridge must return JSON string".to_owned())
            },
        );
        let res = self
            .project
            .run_macro(&opts, Box::new(backend))
            .map_err(|e| e.to_string())?;
        serde_json::to_string(&res).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_vba_access::RunAccessMacroResult;

    #[test]
    fn wasm_session_loads_modules_runs_udf_and_executes_callback_backed_macro() {
        let mut session = WasmAccessVbaSession::default();
        let modules_json = serde_json::json!([
            {
                "name": "UdfMod",
                "source": concat!(
                    "Option Compare Database\n",
                    "Public Function salogate(cd)\n",
                    "    If Nz(cd) = \"\" Then Exit Function\n",
                    "    Dim cp As Long, hi As Long, lo As Long\n",
                    "    cp = CLng(\"&H\" & Trim(CStr(cd))) - &H10000\n",
                    "    hi = (cp \\ 1024) + CLng(\"&HD800\")\n",
                    "    lo = (cp Mod 1024) + CLng(\"&HDC00\")\n",
                    "    salogate = Hex(hi) & Hex(lo)\n",
                    "End Function\n",
                    "Public Function LookupTitle()\n",
                    "    LookupTitle = Nz(DLookup(\"title\", \"docs\", \"id = 1\"))\n",
                    "End Function\n",
                )
            }
        ])
        .to_string();

        let summary: LoadProjectSummaryJson =
            serde_json::from_str(&session.load_modules_inner(&modules_json).unwrap()).unwrap();
        assert_eq!(summary.module_count, 1);
        assert!(summary.skipped_modules.is_empty());
        assert_eq!(summary.udfs.len(), 2);

        let udf_out: AccessScalarJson = serde_json::from_str(
            &session
                .call_udf_inner("salogate", r#"[{"t":"Text","v":"2000B"}]"#, Box::new(NoDbBackend))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(udf_out, AccessScalarJson::Text("D840DC0B".to_owned()));

        let backend = CallbackDbBackend::new(
            "mem.sqlite",
            true,
            |sql| {
                assert!(sql.contains("SELECT \"title\" FROM \"docs\""));
                Ok(r#"{"columns":["title"],"rows":[[{"t":"Text","v":"KanjiSpec"}]]}"#.to_owned())
            },
            |_sql| Err("read-only".to_owned()),
        );
        let req = serde_json::json!({
            "proc_name": "UdfMod.LookupTitle",
            "read_only": true
        })
        .to_string();
        let res: RunAccessMacroResult = serde_json::from_str(
            &session.run_macro_inner(&req, Box::new(backend)).unwrap(),
        )
        .unwrap();
        assert_eq!(res.value, AccessScalarJson::Text("KanjiSpec".to_owned()));
    }
}
