// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Native `turso_core` adapter for Microsoft Access VBA execution (`OP_RUN_ACCESS_MACRO`).
//!
//! All portable Access object model, SQL normalization, and macro runner logic lives in
//! `ibis-vba-access` so native (`ibis-vba-runtime`) and WebAssembly (`ibis-vba-web`) share
//! a single implementation.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use ibis_vba::Value;
use ibis_vba_access::{
    AccessDbBackend, AccessFormState, AccessQueryResult, AccessRunError, AccessScalarJson,
    CompiledAccessModule, NoDbBackend, RunAccessMacroOptions, RunAccessMacroResult,
    is_read_only_sql, is_safe_writable_sql, run_access_macro_with_backend,
};
use serde::Deserialize;
use turso_core::{
    Connection as TursoConn, Database as TursoDatabase, MemoryIO, Numeric, OpenFlags, OpenOptions,
    PlatformIO, SqliteDialect, Value as TursoValue,
};

use crate::ovba_project::ParsedProjectModule;
use crate::protocol::SandboxConfig;
use crate::sandbox::resolve_sandbox_file;

const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";
const MAX_RECORDSET_ROWS: usize = 100_000;
const MAX_RECORDSET_COLS: usize = 256;

/// Native `turso_core` SQLite backend (file-backed or in-memory).
pub(crate) struct TursoDbBackend {
    _db: Arc<TursoDatabase>,
    conn: Arc<TursoConn>,
    db_name: String,
    read_only: bool,
}

impl TursoDbBackend {
    pub(crate) fn open_file(path: &Path, read_only: bool) -> Result<Self, String> {
        let mut magic = [0u8; 16];
        File::open(path)
            .and_then(|mut f| f.read_exact(&mut magic))
            .map_err(|e| format!("failed to open SQLite file: {e}"))?;
        if &magic != SQLITE_MAGIC {
            return Err("file is not a SQLite 3 database".to_owned());
        }
        let path_str = normalize_turso_path(path)?;
        let io = Arc::new(PlatformIO::new().map_err(|e| format!("turso IO error: {e}"))?);
        let flags = if read_only {
            OpenFlags::ReadOnly
        } else {
            OpenFlags::default()
        };
        let options = OpenOptions::new(Arc::new(SqliteDialect)).flags(flags);
        let db = TursoDatabase::open(io, &path_str, options)
            .map_err(|e| format!("SQLite open failed: {e}"))?;
        let conn = db
            .connect()
            .map_err(|e| format!("SQLite connect failed: {e}"))?;
        if read_only {
            conn.set_query_only(true);
        }
        let db_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or(path_str);
        Ok(Self {
            _db: db,
            conn,
            db_name,
            read_only,
        })
    }

    pub(crate) fn in_memory(seed_sql: &[String], read_only: bool) -> Result<Self, String> {
        let io = Arc::new(MemoryIO::new());
        let db = TursoDatabase::open_file(io, ":memory:", Arc::new(SqliteDialect))
            .map_err(|e| format!("in-memory SQLite open failed: {e}"))?;
        let conn = db
            .connect()
            .map_err(|e| format!("in-memory SQLite connect failed: {e}"))?;
        for stmt_sql in seed_sql {
            let trimmed = stmt_sql.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut stmt = conn
                .prepare(trimmed)
                .map_err(|e| format!("seed SQL prepare failed ({trimmed}): {e}"))?;
            stmt.run_ignore_rows()
                .map_err(|e| format!("seed SQL execute failed ({trimmed}): {e}"))?;
        }
        if read_only {
            conn.set_query_only(true);
        }
        Ok(Self {
            _db: db,
            conn,
            db_name: ":memory:".to_owned(),
            read_only,
        })
    }
}

impl AccessDbBackend for TursoDbBackend {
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
        let mut stmt = self
            .conn
            .prepare(sql)
            .map_err(|e| format!("SQL prepare failed: {e}"))?;
        let width = stmt.num_columns().min(MAX_RECORDSET_COLS);
        let columns: Vec<String> = (0..width)
            .map(|i| stmt.get_column_name(i).into_owned())
            .collect();
        let raw_rows = stmt
            .run_collect_rows()
            .map_err(|e| format!("SQL execution failed: {e}"))?;
        let mut rows = Vec::with_capacity(raw_rows.len().min(MAX_RECORDSET_ROWS));
        for row in raw_rows.into_iter().take(MAX_RECORDSET_ROWS) {
            let values = row
                .into_iter()
                .take(width)
                .map(turso_value_to_vba)
                .collect();
            rows.push(values);
        }
        Ok(AccessQueryResult { columns, rows })
    }

    fn execute(&mut self, sql: &str) -> Result<usize, String> {
        if self.read_only {
            return Err("Permission denied: Access database is opened read-only".to_owned());
        }
        if !is_safe_writable_sql(sql) {
            return Err("SQL statement is not permitted by Access sandbox policy".to_owned());
        }
        let mut stmt = self
            .conn
            .prepare(sql)
            .map_err(|e| format!("SQL prepare failed: {e}"))?;
        stmt.run_ignore_rows()
            .map_err(|e| format!("SQL execute failed: {e}"))?;
        Ok(usize::try_from(self.conn.changes().max(0)).unwrap_or(0))
    }
}

fn turso_value_to_vba(val: TursoValue) -> Value {
    match val {
        TursoValue::Null => Value::Null,
        TursoValue::Numeric(Numeric::Integer(n)) => {
            if let Ok(narrow) = i32::try_from(n) {
                Value::Long(narrow)
            } else {
                Value::LongLong(n)
            }
        }
        TursoValue::Numeric(Numeric::Float(f)) => Value::Double(f64::from(f)),
        TursoValue::Text(t) => Value::Text(t.as_str().to_owned()),
        TursoValue::Blob(b) => {
            let mut hex = String::with_capacity(b.len().min(1024) * 2);
            for byte in b.iter().take(1024) {
                use std::fmt::Write as _;
                let _ = write!(&mut hex, "{byte:02x}");
            }
            Value::Text(hex)
        }
    }
}

fn normalize_turso_path(path: &Path) -> Result<String, String> {
    let raw = path
        .to_str()
        .ok_or_else(|| "SQLite path is not valid UTF-8".to_owned())?;
    #[cfg(windows)]
    {
        if let Some(stripped) = raw.strip_prefix(r"\\?\") {
            return Ok(stripped.to_owned());
        }
    }
    Ok(raw.to_owned())
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Deserialize)]
pub(crate) struct RunAccessMacroRequest {
    pub(crate) proc_name: String,
    #[serde(default)]
    pub(crate) args: Vec<AccessScalarJson>,
    #[serde(default)]
    pub(crate) sqlite_path: Option<String>,
    #[serde(default)]
    pub(crate) seed_sql: Vec<String>,
    #[serde(default = "default_true")]
    pub(crate) read_only: bool,
    #[serde(default)]
    pub(crate) forms: Vec<AccessFormState>,
    #[serde(default)]
    pub(crate) active_form: Option<String>,
    #[serde(default)]
    pub(crate) active_control: Option<String>,
    #[serde(default)]
    pub(crate) previous_control: Option<String>,
    #[serde(default)]
    pub(crate) access_version: Option<String>,
    #[serde(default)]
    pub(crate) sandbox: Option<SandboxConfig>,
}

/// Execute an Access VBA procedure against loaded project modules and a SQLite/Turso database.
pub(crate) fn run_access_macro(
    project_modules: &[ParsedProjectModule],
    default_sandbox: &SandboxConfig,
    req: &RunAccessMacroRequest,
) -> Result<RunAccessMacroResult, (i32, Vec<u8>)> {
    let sandbox_cfg = req.sandbox.as_ref().unwrap_or(default_sandbox);
    let backend: Box<dyn AccessDbBackend> = if let Some(ref db_path) = req.sqlite_path {
        let resolved = if sandbox_cfg.workbook_path.is_some() {
            resolve_sandbox_file(sandbox_cfg, db_path, !req.read_only).map_err(|e| {
                (
                    ibis_vba_abi::IBIS_VBA_ERR_RUNTIME,
                    ibis_vba_abi::encode_fields(&[&e.number.to_string(), &e.message]),
                )
            })?
        } else {
            Path::new(db_path).to_path_buf()
        };
        let turso = TursoDbBackend::open_file(&resolved, req.read_only)
            .map_err(|e| (ibis_vba_abi::IBIS_VBA_ERR_HOST, e.into_bytes()))?;
        Box::new(turso)
    } else if !req.seed_sql.is_empty() {
        let turso = TursoDbBackend::in_memory(&req.seed_sql, req.read_only)
            .map_err(|e| (ibis_vba_abi::IBIS_VBA_ERR_HOST, e.into_bytes()))?;
        Box::new(turso)
    } else {
        Box::new(NoDbBackend)
    };

    let compiled_modules: Vec<CompiledAccessModule> = project_modules
        .iter()
        .map(|m| CompiledAccessModule {
            name: m.name.clone(),
            kind: m.kind.clone(),
            source: m.source.clone(),
            compiled: m.compiled.clone(),
        })
        .collect();

    let opts = RunAccessMacroOptions {
        proc_name: req.proc_name.clone(),
        args: req.args.clone(),
        read_only: req.read_only,
        forms: req.forms.clone(),
        active_form: req.active_form.clone(),
        active_control: req.active_control.clone(),
        previous_control: req.previous_control.clone(),
        access_version: req.access_version.clone(),
    };

    run_access_macro_with_backend(&compiled_modules, &opts, backend).map_err(|err| match err {
        AccessRunError::InvalidArg(msg) => (ibis_vba_abi::IBIS_VBA_ERR_INVALID_ARG, msg.into_bytes()),
        AccessRunError::NotFound(msg) => (ibis_vba_abi::IBIS_VBA_ERR_SESSION, msg.into_bytes()),
        AccessRunError::Runtime { number, message } => (
            ibis_vba_abi::IBIS_VBA_ERR_RUNTIME,
            ibis_vba_abi::encode_fields(&[&number.to_string(), &message]),
        ),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ibis_vba_access::{AccessControlState, AccessDoCmdAction};

    use super::*;
    use crate::ovba_project::compile_modules;
    use crate::protocol::ModuleSpec;

    fn make_form(name: &str, entries: &[(&str, AccessScalarJson)]) -> AccessFormState {
        let mut controls = BTreeMap::new();
        for (k, v) in entries {
            controls.insert(
                (*k).to_owned(),
                AccessControlState {
                    name: (*k).to_owned(),
                    value: v.clone(),
                    visible: true,
                    enabled: true,
                    ..Default::default()
                },
            );
        }
        AccessFormState {
            name: name.to_owned(),
            visible: true,
            controls,
            ..Default::default()
        }
    }

    #[test]
    fn adodb_search_dlookup_font_switch_and_forms_binding_end_to_end() {
        let specs = vec![ModuleSpec {
            name: "文字検索テスト".to_owned(),
            kind: "standard".to_owned(),
            source: r#"
Attribute VB_Name = "文字検索テスト"
Option Compare Database

Function SearchGlyphs()
    Dim CN As ADODB.Connection
    Dim CMD As ADODB.Command
    Dim rs As ADODB.Recordset
    Dim fontName As String
    Dim idx As Long

    Set CN = CurrentProject.Connection
    Set CMD = New ADODB.Command
    Set rs = New ADODB.Recordset

    fontName = Nz(DLookup("フォント１", "使用フォント"))
    Forms![読み検索]![件数] = DCount("*", "ユニコード", "領域 = '0'")

    Set CMD.ActiveConnection = CN
    CMD.CommandText = "select 漢字, MJ文字図形名 from ユニコード where 音読み like '%" & Forms![読み検索]![音読み] & "%' and 領域 = '0' order by MJ文字図形名"
    rs.Open CMD, , adOpenStatic, adLockOptimistic

    idx = 0
    Do Until rs.EOF
        idx = idx + 1
        If idx = 1 Then
            Forms![読み検索]![moji1] = rs![漢字].Value
            Forms![読み検索]![code1] = rs![MJ文字図形名].Value
            Forms![読み検索]![moji1].FontName = fontName
        ElseIf idx = 2 Then
            Forms![読み検索]![moji2] = rs![漢字].Value
            Forms![読み検索]![code2] = rs![MJ文字図形名].Value
        End If
        rs.MoveNext
    Loop
    rs.Close
    SearchGlyphs = idx
End Function
"#
            .to_owned(),
        }];
        let (parsed, _) = compile_modules(&specs).expect("compile Access module");
        let req = RunAccessMacroRequest {
            proc_name: "SearchGlyphs".to_owned(),
            seed_sql: vec![
                "CREATE TABLE \"使用フォント\" (\"フォント１\" TEXT)".to_owned(),
                "INSERT INTO \"使用フォント\" VALUES ('DWPIMincho')".to_owned(),
                "CREATE TABLE \"ユニコード\" (\"漢字\" TEXT, \"MJ文字図形名\" TEXT, \"音読み\" TEXT, \"領域\" TEXT)".to_owned(),
                "INSERT INTO \"ユニコード\" VALUES ('漢', 'MJ018888', 'カン', '0')".to_owned(),
                "INSERT INTO \"ユニコード\" VALUES ('館', 'MJ055555', 'カン', '0')".to_owned(),
                "INSERT INTO \"ユニコード\" VALUES ('外', 'MJ099999', 'ガイ', '1')".to_owned(),
            ],
            read_only: true,
            forms: vec![make_form(
                "読み検索",
                &[
                    ("音読み", AccessScalarJson::Text("カン".to_owned())),
                    ("画数", AccessScalarJson::Null),
                ],
            )],
            active_form: Some("読み検索".to_owned()),
            ..Default::default()
        };

        let res = run_access_macro(&parsed, &SandboxConfig::default(), &req)
            .expect("SearchGlyphs should succeed");
        assert_eq!(res.value, AccessScalarJson::Int(2));
        let form = res.forms.iter().find(|f| f.name == "読み検索").unwrap();
        assert_eq!(form.controls["件数"].value, AccessScalarJson::Int(2));
        assert_eq!(form.controls["moji1"].value, AccessScalarJson::Text("漢".to_owned()));
        assert_eq!(form.controls["code1"].value, AccessScalarJson::Text("MJ018888".to_owned()));
        assert_eq!(form.controls["moji1"].font_name.as_deref(), Some("DWPIMincho"));
        assert_eq!(form.controls["moji2"].value, AccessScalarJson::Text("館".to_owned()));
        assert_eq!(form.controls["code2"].value, AccessScalarJson::Text("MJ055555".to_owned()));
    }

    #[test]
    fn form_event_handler_me_bang_docmd_and_clipboard_copy() {
        let specs = vec![ModuleSpec {
            name: "Form_unicode読み検索".to_owned(),
            kind: "form".to_owned(),
            source: r#"
Attribute VB_Name = "Form_unicode読み検索"
Attribute VB_PredeclaredId = True
Option Compare Database

Private Sub img1_Click()
    If Me!tkbn1 = 1 Then
        Me!code = Me!code1
        DoCmd.RunMacro "異字体選択1"
    End If
End Sub

Private Sub コマンド_コピー_Click()
    Screen.PreviousControl.SetFocus
    DoCmd.DoMenuItem acFormBar, acEditMenu, 10, , acMenuVer70
    MsgBox "コピー完了 " & SysCmd(acSysCmdAccessVer)
End Sub
"#
            .to_owned(),
        }];
        let (parsed, _) = compile_modules(&specs).expect("compile Form module");

        let click_req = RunAccessMacroRequest {
            proc_name: "Form_unicode読み検索.img1_Click".to_owned(),
            forms: vec![make_form(
                "unicode読み検索",
                &[
                    ("tkbn1", AccessScalarJson::Int(1)),
                    ("code1", AccessScalarJson::Text("MJ018888".to_owned())),
                ],
            )],
            ..Default::default()
        };
        let click_res = run_access_macro(&parsed, &SandboxConfig::default(), &click_req)
            .expect("img1_Click should succeed");
        let f = click_res.forms.iter().find(|f| f.name == "unicode読み検索").unwrap();
        assert_eq!(f.controls["code"].value, AccessScalarJson::Text("MJ018888".to_owned()));
        assert_eq!(
            click_res.actions,
            vec![AccessDoCmdAction {
                action: "RunMacro".to_owned(),
                args: vec!["異字体選択1".to_owned()],
            }]
        );

        let copy_req = RunAccessMacroRequest {
            proc_name: "Form_unicode読み検索.コマンド_コピー_Click".to_owned(),
            forms: vec![make_form(
                "unicode読み検索",
                &[("moji1", AccessScalarJson::Text("𠮷".to_owned()))],
            )],
            active_form: Some("unicode読み検索".to_owned()),
            previous_control: Some("moji1".to_owned()),
            access_version: Some("11.0".to_owned()),
            ..Default::default()
        };
        let copy_res = run_access_macro(&parsed, &SandboxConfig::default(), &copy_req)
            .expect("copy click should succeed");
        assert_eq!(copy_res.clipboard_text.as_deref(), Some("𠮷"));
        assert_eq!(copy_res.messages, vec!["コピー完了 11.0".to_owned()]);
    }

    #[test]
    fn dao_currentdb_domain_aggregates_and_read_only_sandbox() {
        let specs = vec![ModuleSpec {
            name: "DaoProbe".to_owned(),
            kind: "standard".to_owned(),
            source: r#"
Option Compare Database

Function Summarize()
    Dim db As DAO.Database
    Dim rs As DAO.Recordset
    Dim total As Long
    Set db = CurrentDb
    Set rs = db.OpenRecordset("SELECT amount FROM orders ORDER BY id")
    Do Until rs.EOF
        total = total + rs!amount
        rs.MoveNext
    Loop
    rs.Close
    Summarize = total & "|" & DSum("amount", "orders") & "|" & DMin("amount", "orders") & "|" & DMax("amount", "orders")
End Function

Sub TryDelete()
    CurrentDb.Execute "DELETE FROM orders"
End Sub
"#
            .to_owned(),
        }];
        let (parsed, _) = compile_modules(&specs).expect("compile DAO module");
        let seed = vec![
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, amount INTEGER)".to_owned(),
            "INSERT INTO orders VALUES (1, 10), (2, 25), (3, 15)".to_owned(),
        ];

        let req = RunAccessMacroRequest {
            proc_name: "Summarize".to_owned(),
            seed_sql: seed.clone(),
            read_only: true,
            ..Default::default()
        };
        let res = run_access_macro(&parsed, &SandboxConfig::default(), &req).unwrap();
        assert_eq!(res.value_text, "50|50|10|25");

        let del_req = RunAccessMacroRequest {
            proc_name: "TryDelete".to_owned(),
            seed_sql: seed,
            read_only: true,
            ..Default::default()
        };
        let err = run_access_macro(&parsed, &SandboxConfig::default(), &del_req).unwrap_err();
        assert_eq!(err.0, ibis_vba_abi::IBIS_VBA_ERR_RUNTIME);
    }
}
