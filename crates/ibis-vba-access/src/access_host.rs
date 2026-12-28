// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Portable Microsoft Access VBA host (`AccessHost`) backed by a pluggable SQL engine
//! ([`AccessDbBackend`]).
//!
//! Supports:
//! - Access global objects: `Forms`, `Reports`, `Screen`, `DoCmd`, `CurrentProject`, `CurrentDb`,
//!   `Application`, and `Me` (active form instance when executing `Form_*` event handlers).
//! - Access domain & utility functions: `Nz`, `DLookup`, `DCount`, `DSum`, `DMin`, `DMax`, `DAvg`,
//!   `DFirst`, `DLast`, `SysCmd`, plus headless-safe `MsgBox` / `InputBox`.
//! - Data access objects: `ADODB.Connection`, `ADODB.Command`, `ADODB.Recordset`, `ADODB.Fields`,
//!   `ADODB.Field`, and `DAO.Database` / `DAO.Recordset` / `DAO.Fields` / `DAO.Field`.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use ibis_vba::{
    AutomationClass, Host, HostError, InputBoxRequest, MessageBoxRequest, MessageBoxResult,
    ObjectHandle, Value,
};
use serde::{Deserialize, Serialize};

use crate::access_sql::{is_read_only_sql, normalize_access_sql, quote_sqlite_ident};

const MAX_HANDLES: usize = 65_536;
const MAX_SQL_LOG: usize = 512;
const MAX_ACTIONS: usize = 1024;
const MAX_MODULES: usize = 256;
const MAX_SOURCE_BYTES: usize = 16 * 1024 * 1024;

// --- Pluggable SQL backend trait ---

#[derive(Clone, Debug, Default)]
pub struct AccessQueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

pub trait AccessDbBackend {
    fn name(&self) -> &str;
    fn query(&mut self, sql: &str) -> Result<AccessQueryResult, String>;
    fn execute(&mut self, sql: &str) -> Result<usize, String>;
}

/// No-op backend for Access VBA runs that do not attach a database.
pub struct NoDbBackend;

impl AccessDbBackend for NoDbBackend {
    fn name(&self) -> &str {
        ""
    }

    fn query(&mut self, _sql: &str) -> Result<AccessQueryResult, String> {
        Err("No SQLite database attached to AccessHost".to_owned())
    }

    fn execute(&mut self, _sql: &str) -> Result<usize, String> {
        Err("No SQLite database attached to AccessHost".to_owned())
    }
}

/// Module specification passed into [`compile_access_modules`] or [`AccessVbaProject`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AccessModuleSpec {
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default, alias = "code")]
    pub source: String,
}

/// Compiled Access VBA module ready for execution in `ibis-vba`.
#[derive(Clone, Debug)]
pub struct CompiledAccessModule {
    pub name: String,
    pub kind: String,
    pub source: String,
    pub compiled: ibis_vba::Module,
}

/// Public standard-module VBA `Function` eligible for dynamic SQLite UDF registration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessUdfInfo {
    pub name: String,
    pub module_name: String,
}

/// Structured error returned by [`run_access_macro_with_backend`] and [`AccessVbaProject`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccessRunError {
    InvalidArg(String),
    NotFound(String),
    Runtime { number: i32, message: String },
}

impl fmt::Display for AccessRunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArg(msg) | Self::NotFound(msg) => f.write_str(msg),
            Self::Runtime { number, message } => write!(f, "VBA error {number}: {message}"),
        }
    }
}

impl std::error::Error for AccessRunError {}

/// Portable invocation options for [`run_access_macro_with_backend`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RunAccessMacroOptions {
    /// Procedure name: `"Module.Proc"`, `"Form_Name.Control_Click"`, or `"Proc"`.
    pub proc_name: String,
    #[serde(default)]
    pub args: Vec<AccessScalarJson>,
    /// Enforce read-only database queries (defaults to `true`, fail-closed).
    #[serde(default = "default_true")]
    pub read_only: bool,
    /// Initial open forms and control states.
    #[serde(default)]
    pub forms: Vec<AccessFormState>,
    /// Active form name (bound to `Me` and `Screen.ActiveForm`).
    #[serde(default)]
    pub active_form: Option<String>,
    /// Active / previous control names for `Screen.ActiveControl` / `Screen.PreviousControl`.
    #[serde(default)]
    pub active_control: Option<String>,
    #[serde(default)]
    pub previous_control: Option<String>,
    /// Reported Access version returned by `SysCmd(acSysCmdAccessVer)` (defaults to `"11.0"`).
    #[serde(default)]
    pub access_version: Option<String>,
}

// --- JSON protocol types for AccessHost & OP_RUN_ACCESS_MACRO ---

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", content = "v")]
pub enum AccessScalarJson {
    #[default]
    Null,
    Empty,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

impl AccessScalarJson {
    pub fn to_vba(&self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Empty => Value::Empty,
            Self::Bool(b) => Value::Boolean(*b),
            Self::Int(n) => {
                if let Ok(narrow) = i32::try_from(*n) {
                    Value::Long(narrow)
                } else {
                    Value::LongLong(*n)
                }
            }
            Self::Float(f) => Value::Double(*f),
            Self::Text(s) => Value::Text(s.clone()),
        }
    }

    pub fn from_vba(val: &Value) -> Self {
        match val {
            Value::Null => Self::Null,
            Value::Empty | Value::Nothing | Value::Missing => Self::Empty,
            Value::Boolean(b) => Self::Bool(*b),
            Value::Byte(n) => Self::Int(i64::from(*n)),
            Value::Integer(n) => Self::Int(i64::from(*n)),
            Value::Long(n) => Self::Int(i64::from(*n)),
            Value::LongLong(n) => Self::Int(*n),
            Value::Single(f) => Self::Float(f64::from(*f)),
            Value::Double(f) | Value::Date(f) => Self::Float(*f),
            _ => Self::Text(val.text()),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AccessControlState {
    pub name: String,
    #[serde(default)]
    pub value: AccessScalarJson,
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub font_name: Option<String>,
    #[serde(default)]
    pub font_size: Option<f64>,
    #[serde(default)]
    pub picture: Option<String>,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub fore_color: Option<i64>,
    #[serde(default)]
    pub back_color: Option<i64>,
    #[serde(default)]
    pub tag: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AccessFormState {
    pub name: String,
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub record_source: String,
    #[serde(default)]
    pub filter: String,
    #[serde(default)]
    pub filter_on: bool,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub controls: BTreeMap<String, AccessControlState>,
}

impl AccessFormState {
    fn find_control_key(&self, name: &str) -> Option<String> {
        let target = strip_brackets(name);
        if self.controls.contains_key(target) {
            return Some(target.to_owned());
        }
        let target_low = target.to_lowercase();
        self.controls
            .keys()
            .find(|k| k.to_lowercase() == target_low)
            .cloned()
    }

    fn ensure_control_mut(&mut self, name: &str) -> &mut AccessControlState {
        let key = self
            .find_control_key(name)
            .unwrap_or_else(|| strip_brackets(name).to_owned());
        self.controls
            .entry(key.clone())
            .or_insert_with(|| AccessControlState {
                name: key,
                visible: true,
                enabled: true,
                ..Default::default()
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessDoCmdAction {
    pub action: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RunAccessMacroResult {
    pub value: AccessScalarJson,
    pub value_text: String,
    pub immediate_output: Vec<String>,
    pub forms: Vec<AccessFormState>,
    pub active_form: Option<String>,
    pub active_control: Option<String>,
    pub actions: Vec<AccessDoCmdAction>,
    pub messages: Vec<String>,
    pub clipboard_text: Option<String>,
    pub executed_sql: Vec<String>,
}

// --- Internal handle representation ---

#[derive(Clone, Debug)]
struct AdodbConnState {
    connection_string: String,
    state: i32,
}

#[derive(Clone, Debug)]
struct AdodbCommandState {
    active_connection: Option<ObjectHandle>,
    command_text: String,
    command_type: i32,
}

#[derive(Clone, Debug)]
struct RecordsetState {
    is_dao: bool,
    open: bool,
    columns: Vec<String>,
    rows: Vec<Vec<Value>>,
    cursor: isize, // -1 = BOF, rows.len() as isize = EOF
}

impl RecordsetState {
    fn new_closed(is_dao: bool) -> Self {
        Self {
            is_dao,
            open: false,
            columns: Vec::new(),
            rows: Vec::new(),
            cursor: 0,
        }
    }

    fn from_result(is_dao: bool, result: AccessQueryResult) -> Self {
        Self {
            is_dao,
            open: true,
            columns: result.columns,
            rows: result.rows,
            cursor: 0,
        }
    }

    fn is_bof(&self) -> bool {
        self.rows.is_empty() || self.cursor < 0
    }

    fn is_eof(&self) -> bool {
        self.rows.is_empty() || self.cursor >= self.rows.len() as isize
    }

    fn current_row(&self) -> Option<&[Value]> {
        if self.cursor < 0 {
            return None;
        }
        self.rows.get(self.cursor as usize).map(Vec::as_slice)
    }

    fn find_column_index(&self, key: &Value) -> Option<usize> {
        match key {
            Value::Byte(i) => usize::from(*i).lt(&self.columns.len()).then_some(usize::from(*i)),
            Value::Integer(i) => usize::try_from(*i).ok().filter(|&idx| idx < self.columns.len()),
            Value::Long(i) => usize::try_from(*i).ok().filter(|&idx| idx < self.columns.len()),
            _ => {
                let target = strip_brackets(&key.text()).to_lowercase();
                self.columns
                    .iter()
                    .position(|c| strip_brackets(c).to_lowercase() == target)
            }
        }
    }
}

#[derive(Clone, Debug)]
enum AccessObj {
    FormsCollection,
    ReportsCollection,
    Form { form_key: String },
    ControlsCollection { form_key: String },
    Control { form_key: String, ctrl_name: String },
    Screen,
    DoCmd,
    CurrentProject,
    CurrentDb,
    Application,
    AdodbConnection(usize),
    AdodbCommand(usize),
    Recordset(usize),
    FieldsCollection { rs_idx: usize },
    Field { rs_idx: usize, col_idx: usize },
}

/// Microsoft Access VBA host implementing [`ibis_vba::Host`].
pub struct AccessHost {
    db: Box<dyn AccessDbBackend>,
    forms: BTreeMap<String, AccessFormState>, // key = lowercase form name
    form_order: Vec<String>,                  // lowercase keys in open order
    active_form: Option<String>,              // lowercase key
    active_control: Option<(String, String)>, // (form_key, ctrl_name)
    previous_control: Option<(String, String)>,
    access_version: String,
    objects: Vec<AccessObj>,
    adodb_conns: Vec<AdodbConnState>,
    adodb_cmds: Vec<AdodbCommandState>,
    recordsets: Vec<RecordsetState>,
    default_conn_handle: ObjectHandle,
    records_affected: i32,
    pub actions: Vec<AccessDoCmdAction>,
    pub messages: Vec<String>,
    pub clipboard_text: Option<String>,
    pub executed_sql: Vec<String>,
}

impl AccessHost {
    pub fn new(db: Box<dyn AccessDbBackend>) -> Self {
        let mut host = Self {
            db,
            forms: BTreeMap::new(),
            form_order: Vec::new(),
            active_form: None,
            active_control: None,
            previous_control: None,
            access_version: "11.0".to_owned(),
            objects: Vec::new(),
            adodb_conns: vec![AdodbConnState {
                connection_string: "Provider=ibisOffice.AccessSQLite".to_owned(),
                state: 1,
            }],
            adodb_cmds: Vec::new(),
            recordsets: Vec::new(),
            default_conn_handle: ObjectHandle(1),
            records_affected: 0,
            actions: Vec::new(),
            messages: Vec::new(),
            clipboard_text: None,
            executed_sql: Vec::new(),
        };
        host.default_conn_handle = host
            .alloc(AccessObj::AdodbConnection(0))
            .expect("initial connection handle");
        host
    }

    pub fn set_access_version(&mut self, version: impl Into<String>) {
        self.access_version = version.into();
    }

    pub fn add_form(&mut self, form: AccessFormState) {
        let key = form.name.to_lowercase();
        if !self.form_order.contains(&key) {
            self.form_order.push(key.clone());
        }
        if self.active_form.is_none() {
            self.active_form = Some(key.clone());
        }
        self.forms.insert(key, form);
    }

    pub fn set_active_form(&mut self, name: &str) {
        let key = strip_brackets(name).to_lowercase();
        self.ensure_form_exists(name);
        self.active_form = Some(key);
    }

    pub fn set_active_control(&mut self, form_name: &str, ctrl_name: &str) {
        let key = strip_brackets(form_name).to_lowercase();
        self.ensure_form_exists(form_name);
        let ctrl = strip_brackets(ctrl_name).to_owned();
        if let Some(prev) = self.active_control.replace((key, ctrl)) {
            self.previous_control = Some(prev);
        }
    }

    pub fn set_previous_control(&mut self, form_name: &str, ctrl_name: &str) {
        let key = strip_brackets(form_name).to_lowercase();
        self.ensure_form_exists(form_name);
        self.previous_control = Some((key, strip_brackets(ctrl_name).to_owned()));
    }

    pub fn forms_snapshot(&self) -> Vec<AccessFormState> {
        self.form_order
            .iter()
            .filter_map(|k| self.forms.get(k).cloned())
            .collect()
    }

    pub fn active_form_name(&self) -> Option<String> {
        self.active_form
            .as_ref()
            .and_then(|k| self.forms.get(k))
            .map(|f| f.name.clone())
    }

    pub fn active_control_name(&self) -> Option<String> {
        self.active_control.as_ref().map(|(_, c)| c.clone())
    }

    fn alloc(&mut self, obj: AccessObj) -> Result<ObjectHandle, HostError> {
        if self.objects.len() >= MAX_HANDLES {
            return Err(HostError::new(28, "AccessHost object handle limit exceeded"));
        }
        let h = ObjectHandle(self.objects.len() as u64 + 1);
        self.objects.push(obj);
        Ok(h)
    }

    fn get_obj(&self, handle: ObjectHandle) -> Option<&AccessObj> {
        let idx = usize::try_from(handle.0.checked_sub(1)?).ok()?;
        self.objects.get(idx)
    }

    fn ensure_form_exists(&mut self, name: &str) -> String {
        let clean = strip_brackets(name);
        let key = clean.to_lowercase();
        if !self.forms.contains_key(&key) {
            self.form_order.push(key.clone());
            self.forms.insert(
                key.clone(),
                AccessFormState {
                    name: clean.to_owned(),
                    visible: true,
                    ..Default::default()
                },
            );
        }
        key
    }

    fn record_action(&mut self, action: &str, args: Vec<String>) {
        if self.actions.len() < MAX_ACTIONS {
            self.actions.push(AccessDoCmdAction {
                action: action.to_owned(),
                args,
            });
        }
    }

    fn record_sql(&mut self, sql: &str) {
        if self.executed_sql.len() < MAX_SQL_LOG {
            self.executed_sql.push(sql.to_owned());
        }
    }

    fn unwrap_scalar(&self, value: &Value) -> Value {
        let Value::Object(handle) = value else {
            return value.clone();
        };
        match self.get_obj(*handle) {
            Some(AccessObj::Control {
                form_key,
                ctrl_name,
            }) => self.read_control_value(form_key, ctrl_name),
            Some(AccessObj::Field { rs_idx, col_idx }) => self.read_field_value(*rs_idx, *col_idx),
            _ => value.clone(),
        }
    }

    fn read_control_value(&self, form_key: &str, ctrl_name: &str) -> Value {
        self.forms
            .get(form_key)
            .and_then(|f| {
                let k = f.find_control_key(ctrl_name)?;
                f.controls.get(&k).map(|c| c.value.to_vba())
            })
            .unwrap_or(Value::Null)
    }

    fn write_control_value(&mut self, form_key: &str, ctrl_name: &str, val: Value) {
        let scalar = self.unwrap_scalar(&val);
        if let Some(form) = self.forms.get_mut(form_key) {
            let ctrl = form.ensure_control_mut(ctrl_name);
            ctrl.value = AccessScalarJson::from_vba(&scalar);
        }
    }

    fn read_field_value(&self, rs_idx: usize, col_idx: usize) -> Value {
        self.recordsets
            .get(rs_idx)
            .and_then(RecordsetState::current_row)
            .and_then(|row| row.get(col_idx))
            .cloned()
            .unwrap_or(Value::Null)
    }

    fn run_select(&mut self, raw_sql: &str) -> Result<AccessQueryResult, HostError> {
        let normalized = normalize_access_sql(raw_sql);
        self.run_normalized_select(&normalized)
    }

    fn run_normalized_select(&mut self, sql: &str) -> Result<AccessQueryResult, HostError> {
        self.record_sql(sql);
        self.db
            .query(sql)
            .map_err(|e| HostError::new(-2147217900, e))
    }

    fn run_execute(&mut self, raw_sql: &str) -> Result<usize, HostError> {
        let normalized = normalize_access_sql(raw_sql);
        self.record_sql(&normalized);
        let changes = self
            .db
            .execute(&normalized)
            .map_err(|e| HostError::new(70, e))?;
        self.records_affected = i32::try_from(changes).unwrap_or(i32::MAX);
        Ok(changes)
    }

    fn eval_domain_aggregate(&mut self, agg: &str, args: &[Value]) -> Result<Value, HostError> {
        if args.len() < 2 {
            return Err(HostError::new(450, format!("{agg} requires expr and domain")));
        }
        let expr_raw = self.unwrap_scalar(&args[0]).text();
        let domain_raw = self.unwrap_scalar(&args[1]).text();
        let criteria_raw = args
            .get(2)
            .map(|v| self.unwrap_scalar(v))
            .filter(|v| !matches!(v, Value::Missing | Value::Null | Value::Empty))
            .map(|v| v.text())
            .unwrap_or_default();

        let expr_sql = if expr_raw.trim() == "*" {
            "*".to_owned()
        } else if is_simple_ident(&expr_raw) {
            quote_sqlite_ident(&expr_raw)
        } else {
            normalize_access_sql(&expr_raw)
        };
        let domain_sql = quote_sqlite_ident(&domain_raw);
        let where_clause = if criteria_raw.trim().is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", normalize_access_sql(&criteria_raw))
        };

        let sql = match agg {
            "dlookup" | "dfirst" => {
                format!("SELECT {expr_sql} FROM {domain_sql}{where_clause} LIMIT 1")
            }
            "dlast" => {
                format!("SELECT {expr_sql} FROM {domain_sql}{where_clause}")
            }
            "dcount" => {
                format!("SELECT COUNT({expr_sql}) FROM {domain_sql}{where_clause}")
            }
            "dsum" => {
                format!("SELECT SUM({expr_sql}) FROM {domain_sql}{where_clause}")
            }
            "dmin" => {
                format!("SELECT MIN({expr_sql}) FROM {domain_sql}{where_clause}")
            }
            "dmax" => {
                format!("SELECT MAX({expr_sql}) FROM {domain_sql}{where_clause}")
            }
            "davg" => {
                format!("SELECT AVG({expr_sql}) FROM {domain_sql}{where_clause}")
            }
            _ => return Err(HostError::new(438, format!("Unknown domain function {agg}"))),
        };

        let res = self.run_normalized_select(&sql)?;
        if agg == "dlast" {
            return Ok(res
                .rows
                .last()
                .and_then(|r| r.first())
                .cloned()
                .unwrap_or(Value::Null));
        }
        Ok(res
            .rows
            .first()
            .and_then(|r| r.first())
            .cloned()
            .unwrap_or(Value::Null))
    }

    fn resolve_recordset_sql(&self, source: &Value) -> Result<String, HostError> {
        if let Value::Object(handle) = source
            && let Some(AccessObj::AdodbCommand(cmd_idx)) = self.get_obj(*handle)
        {
            return Ok(normalize_access_sql(&self.adodb_cmds[*cmd_idx].command_text));
        }
        let raw = self.unwrap_scalar(source).text();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(HostError::new(3001, "Recordset source SQL is empty"));
        }
        // If `source` is a bare table/query name (no whitespace and does not start with SELECT/WITH),
        // translate it to `SELECT * FROM "<name>"`.
        let lower = trimmed.to_ascii_lowercase();
        if !lower.starts_with("select ")
            && !lower.starts_with("with ")
            && !lower.starts_with("values ")
            && !trimmed.contains(' ')
        {
            return Ok(format!("SELECT * FROM {}", quote_sqlite_ident(trimmed)));
        }
        Ok(normalize_access_sql(trimmed))
    }

    fn create_access_object(&mut self, args: &[Value]) -> Result<Value, HostError> {
        let Some(prog_val) = args.first() else {
            return Err(HostError::new(450, "CreateObject requires a ProgID"));
        };
        let prog_id = prog_val.text().trim().to_ascii_lowercase();
        match prog_id.as_str() {
            "adodb.connection" => {
                let idx = self.adodb_conns.len();
                self.adodb_conns.push(AdodbConnState {
                    connection_string: String::new(),
                    state: 0,
                });
                Ok(Value::Object(self.alloc(AccessObj::AdodbConnection(idx))?))
            }
            "adodb.command" => {
                let idx = self.adodb_cmds.len();
                self.adodb_cmds.push(AdodbCommandState {
                    active_connection: None,
                    command_text: String::new(),
                    command_type: 1,
                });
                Ok(Value::Object(self.alloc(AccessObj::AdodbCommand(idx))?))
            }
            "adodb.recordset" => {
                let idx = self.recordsets.len();
                self.recordsets.push(RecordsetState::new_closed(false));
                Ok(Value::Object(self.alloc(AccessObj::Recordset(idx))?))
            }
            "dao.recordset" => {
                let idx = self.recordsets.len();
                self.recordsets.push(RecordsetState::new_closed(true));
                Ok(Value::Object(self.alloc(AccessObj::Recordset(idx))?))
            }
            _ => Err(HostError::new(
                429,
                format!("ActiveX component can't create object '{prog_id}'"),
            )),
        }
    }

    fn copy_active_control_to_clipboard(&mut self) {
        if let Some((ref fkey, ref cname)) = self.active_control {
            let val = self.read_control_value(fkey, cname);
            if !matches!(val, Value::Null | Value::Empty) {
                self.clipboard_text = Some(val.text());
            }
        }
    }
}

impl Host for AccessHost {
    fn message_box(&mut self, request: MessageBoxRequest) -> Result<MessageBoxResult, HostError> {
        if self.messages.len() < MAX_ACTIONS {
            self.messages.push(request.prompt);
        }
        Ok(MessageBoxResult::Ok)
    }

    fn input_box(&mut self, request: InputBoxRequest) -> Result<Option<String>, HostError> {
        Ok(Some(request.default_text))
    }

    fn object_type(&self, handle: ObjectHandle) -> Option<&'static str> {
        match self.get_obj(handle)? {
            AccessObj::FormsCollection => Some("Forms"),
            AccessObj::ReportsCollection => Some("Reports"),
            AccessObj::Form { .. } => Some("Form"),
            AccessObj::ControlsCollection { .. } => Some("Controls"),
            AccessObj::Control { .. } => Some("Control"),
            AccessObj::Screen => Some("Screen"),
            AccessObj::DoCmd => Some("DoCmd"),
            AccessObj::CurrentProject => Some("CurrentProject"),
            AccessObj::CurrentDb => Some("DAO.Database"),
            AccessObj::Application => Some("Application"),
            AccessObj::AdodbConnection(_) => Some("ADODB.Connection"),
            AccessObj::AdodbCommand(_) => Some("ADODB.Command"),
            AccessObj::Recordset(idx) => {
                if self.recordsets.get(*idx).is_some_and(|r| r.is_dao) {
                    Some("DAO.Recordset")
                } else {
                    Some("ADODB.Recordset")
                }
            }
            AccessObj::FieldsCollection { rs_idx } => {
                if self.recordsets.get(*rs_idx).is_some_and(|r| r.is_dao) {
                    Some("DAO.Fields")
                } else {
                    Some("ADODB.Fields")
                }
            }
            AccessObj::Field { rs_idx, .. } => {
                if self.recordsets.get(*rs_idx).is_some_and(|r| r.is_dao) {
                    Some("DAO.Field")
                } else {
                    Some("ADODB.Field")
                }
            }
        }
    }

    fn object_supports_type(&self, handle: ObjectHandle, class: &str) -> bool {
        let Some(actual) = self.object_type(handle) else {
            return false;
        };
        if actual.eq_ignore_ascii_case(class) {
            return true;
        }
        // Allow unqualified `Database` / `Recordset` / `Field` / `Connection` / `Command`.
        actual
            .rsplit('.')
            .next()
            .is_some_and(|short| short.eq_ignore_ascii_case(class))
    }

    fn handles_reference_member_assignment(&self, handle: ObjectHandle, name: &str) -> bool {
        matches!(
            (self.get_obj(handle), name),
            (Some(AccessObj::AdodbCommand(_)), "activeconnection")
                | (Some(AccessObj::Recordset(_)), "activeconnection")
        )
    }

    fn global(&mut self, name: &str, args: &[Value]) -> Result<Option<Value>, HostError> {
        if let Some(constant) = access_constant(name) {
            return Ok(Some(Value::Long(constant)));
        }
        match name {
            "nz" => {
                let raw = args.first().map(|v| self.unwrap_scalar(v)).unwrap_or(Value::Null);
                let fallback = args
                    .get(1)
                    .filter(|v| !matches!(v, Value::Missing))
                    .map(|v| self.unwrap_scalar(v))
                    .unwrap_or_else(|| Value::Text(String::new()));
                Ok(Some(if matches!(raw, Value::Null | Value::Empty) {
                    fallback
                } else {
                    raw
                }))
            }
            "dlookup" | "dcount" | "dsum" | "dmin" | "dmax" | "davg" | "dfirst" | "dlast" => {
                Ok(Some(self.eval_domain_aggregate(name, args)?))
            }
            "syscmd" => {
                let action = args
                    .first()
                    .and_then(|v| self.unwrap_scalar(v).into_long().ok())
                    .unwrap_or(0);
                match action {
                    7 => Ok(Some(Value::Text(self.access_version.clone()))), // acSysCmdAccessVer
                    10 => {
                        // acSysCmdGetObjectState(10, objectType, objectName)
                        let obj_name = args
                            .get(2)
                            .map(|v| strip_brackets(&self.unwrap_scalar(v).text()).to_lowercase())
                            .unwrap_or_default();
                        let open = self.forms.contains_key(&obj_name);
                        Ok(Some(Value::Long(i32::from(open))))
                    }
                    _ => Ok(Some(Value::Empty)),
                }
            }
            "forms" => {
                let h = self.alloc(AccessObj::FormsCollection)?;
                if args.is_empty() {
                    Ok(Some(Value::Object(h)))
                } else {
                    self.default_member(h, args)
                }
            }
            "reports" => Ok(Some(Value::Object(self.alloc(AccessObj::ReportsCollection)?))),
            "screen" => Ok(Some(Value::Object(self.alloc(AccessObj::Screen)?))),
            "docmd" => Ok(Some(Value::Object(self.alloc(AccessObj::DoCmd)?))),
            "currentproject" => Ok(Some(Value::Object(self.alloc(AccessObj::CurrentProject)?))),
            "currentdb" => Ok(Some(Value::Object(self.alloc(AccessObj::CurrentDb)?))),
            "application" => Ok(Some(Value::Object(self.alloc(AccessObj::Application)?))),
            "me" => {
                let Some(ref active) = self.active_form else {
                    return Ok(None);
                };
                let h = self.alloc(AccessObj::Form {
                    form_key: active.clone(),
                })?;
                Ok(Some(Value::Object(h)))
            }
            "createobject" => Ok(Some(self.create_access_object(args)?)),
            _ => Ok(None),
        }
    }

    fn default_member(
        &mut self,
        handle: ObjectHandle,
        args: &[Value],
    ) -> Result<Option<Value>, HostError> {
        let Some(obj) = self.get_obj(handle).cloned() else {
            return Ok(None);
        };
        match obj {
            AccessObj::FormsCollection => {
                let Some(arg) = args.first() else {
                    return Ok(None);
                };
                let key = match self.unwrap_scalar(arg) {
                    Value::Byte(i) => self.form_order.get(usize::from(i)).cloned(),
                    Value::Integer(i) => usize::try_from(i)
                        .ok()
                        .and_then(|idx| self.form_order.get(idx).cloned()),
                    Value::Long(i) => usize::try_from(i)
                        .ok()
                        .and_then(|idx| self.form_order.get(idx).cloned()),
                    other => Some(self.ensure_form_exists(&other.text())),
                };
                let Some(form_key) = key else {
                    return Err(HostError::new(2450, "Form index out of range"));
                };
                Ok(Some(Value::Object(self.alloc(AccessObj::Form { form_key })?)))
            }
            AccessObj::Form { form_key } | AccessObj::ControlsCollection { form_key } => {
                let Some(arg) = args.first() else {
                    return Ok(None);
                };
                let ctrl_name = match self.unwrap_scalar(arg) {
                    Value::Byte(i) => self
                        .forms
                        .get(&form_key)
                        .and_then(|f| f.controls.keys().nth(usize::from(i)).cloned())
                        .ok_or_else(|| HostError::new(9, "Control index out of range"))?,
                    Value::Integer(i) => usize::try_from(i)
                        .ok()
                        .and_then(|idx| {
                            self.forms
                                .get(&form_key)
                                .and_then(|f| f.controls.keys().nth(idx).cloned())
                        })
                        .ok_or_else(|| HostError::new(9, "Control index out of range"))?,
                    Value::Long(i) => usize::try_from(i)
                        .ok()
                        .and_then(|idx| {
                            self.forms
                                .get(&form_key)
                                .and_then(|f| f.controls.keys().nth(idx).cloned())
                        })
                        .ok_or_else(|| HostError::new(9, "Control index out of range"))?,
                    other => strip_brackets(&other.text()).to_owned(),
                };
                let h = self.alloc(AccessObj::Control {
                    form_key,
                    ctrl_name,
                })?;
                Ok(Some(Value::Object(h)))
            }
            AccessObj::Control {
                form_key,
                ctrl_name,
            } => Ok(Some(self.read_control_value(&form_key, &ctrl_name))),
            AccessObj::Recordset(rs_idx) | AccessObj::FieldsCollection { rs_idx } => {
                let Some(arg) = args.first() else {
                    return Ok(None);
                };
                let key = self.unwrap_scalar(arg);
                let col_idx = self
                    .recordsets
                    .get(rs_idx)
                    .and_then(|rs| rs.find_column_index(&key))
                    .ok_or_else(|| {
                        HostError::new(
                            3265,
                            format!("Item cannot be found in Recordset collection: {}", key.text()),
                        )
                    })?;
                Ok(Some(Value::Object(
                    self.alloc(AccessObj::Field { rs_idx, col_idx })?,
                )))
            }
            AccessObj::Field { rs_idx, col_idx } => Ok(Some(self.read_field_value(rs_idx, col_idx))),
            _ => Ok(None),
        }
    }

    fn set_default_member(
        &mut self,
        handle: ObjectHandle,
        args: &[Value],
        value: Value,
    ) -> Result<(), HostError> {
        let Some(obj) = self.get_obj(handle).cloned() else {
            return Err(HostError::new(438, "Unknown Access host object"));
        };
        match obj {
            AccessObj::Form { form_key } | AccessObj::ControlsCollection { form_key } => {
                let Some(arg) = args.first() else {
                    return Err(HostError::new(450, "Missing control name"));
                };
                let ctrl_name = strip_brackets(&self.unwrap_scalar(arg).text()).to_owned();
                self.write_control_value(&form_key, &ctrl_name, value);
                Ok(())
            }
            AccessObj::Control {
                form_key,
                ctrl_name,
            } => {
                self.write_control_value(&form_key, &ctrl_name, value);
                Ok(())
            }
            _ => Err(HostError::new(
                438,
                "Object has no writable indexed default member",
            )),
        }
    }

    fn member(
        &mut self,
        handle: ObjectHandle,
        name: &str,
        args: &[Value],
    ) -> Result<Option<Value>, HostError> {
        let Some(obj) = self.get_obj(handle).cloned() else {
            return Ok(None);
        };
        match obj {
            AccessObj::CurrentProject => match name {
                "connection" => Ok(Some(Value::Object(self.default_conn_handle))),
                "name" => Ok(Some(Value::Text(self.db.name().to_owned()))),
                "path" => Ok(Some(Value::Text(String::new()))),
                "fullname" => Ok(Some(Value::Text(self.db.name().to_owned()))),
                _ => Ok(None),
            },
            AccessObj::CurrentDb => match name {
                "name" => Ok(Some(Value::Text(self.db.name().to_owned()))),
                "recordsaffected" => Ok(Some(Value::Long(self.records_affected))),
                "openrecordset" => {
                    let Some(src) = args.first() else {
                        return Err(HostError::new(450, "OpenRecordset requires a SQL or table name"));
                    };
                    let sql = self.resolve_recordset_sql(src)?;
                    let res = self.run_normalized_select(&sql)?;
                    let idx = self.recordsets.len();
                    self.recordsets.push(RecordsetState::from_result(true, res));
                    Ok(Some(Value::Object(self.alloc(AccessObj::Recordset(idx))?)))
                }
                "execute" => {
                    let Some(src) = args.first() else {
                        return Err(HostError::new(450, "Database.Execute requires SQL"));
                    };
                    let sql = self.unwrap_scalar(src).text();
                    self.run_execute(&sql)?;
                    Ok(Some(Value::Empty))
                }
                "close" => Ok(Some(Value::Empty)),
                _ => Ok(None),
            },
            AccessObj::Application => match name {
                "version" => Ok(Some(Value::Text(self.access_version.clone()))),
                "currentproject" => Ok(Some(Value::Object(self.alloc(AccessObj::CurrentProject)?))),
                "currentdb" => Ok(Some(Value::Object(self.alloc(AccessObj::CurrentDb)?))),
                "forms" => Ok(Some(Value::Object(self.alloc(AccessObj::FormsCollection)?))),
                "screen" => Ok(Some(Value::Object(self.alloc(AccessObj::Screen)?))),
                "docmd" => Ok(Some(Value::Object(self.alloc(AccessObj::DoCmd)?))),
                "syscmd" => self.global("syscmd", args),
                _ => Ok(None),
            },
            AccessObj::FormsCollection => match name {
                "count" => Ok(Some(Value::Long(self.form_order.len() as i32))),
                "item" => self.default_member(handle, args),
                _ => Ok(None),
            },
            AccessObj::Form { form_key } => match name {
                "name" => Ok(Some(Value::Text(
                    self.forms
                        .get(&form_key)
                        .map(|f| f.name.clone())
                        .unwrap_or(form_key),
                ))),
                "caption" => Ok(Some(Value::Text(
                    self.forms
                        .get(&form_key)
                        .map(|f| f.caption.clone())
                        .unwrap_or_default(),
                ))),
                "recordsource" => Ok(Some(Value::Text(
                    self.forms
                        .get(&form_key)
                        .map(|f| f.record_source.clone())
                        .unwrap_or_default(),
                ))),
                "filter" => Ok(Some(Value::Text(
                    self.forms
                        .get(&form_key)
                        .map(|f| f.filter.clone())
                        .unwrap_or_default(),
                ))),
                "filteron" => Ok(Some(Value::Boolean(
                    self.forms.get(&form_key).is_some_and(|f| f.filter_on),
                ))),
                "visible" => Ok(Some(Value::Boolean(
                    self.forms.get(&form_key).is_none_or(|f| f.visible),
                ))),
                "controls" => {
                    let h = self.alloc(AccessObj::ControlsCollection { form_key })?;
                    if args.is_empty() {
                        Ok(Some(Value::Object(h)))
                    } else {
                        self.default_member(h, args)
                    }
                }
                "requery" | "refresh" | "repaint" => {
                    self.record_action(name, vec![form_key]);
                    Ok(Some(Value::Empty))
                }
                "setfocus" => {
                    self.active_form = Some(form_key);
                    Ok(Some(Value::Empty))
                }
                _ => {
                    // Access forms expose controls as dot-accessible members (`Me.txtCode`).
                    let ctrl_name = self
                        .forms
                        .get(&form_key)
                        .and_then(|f| f.find_control_key(name))
                        .unwrap_or_else(|| name.to_owned());
                    let h = self.alloc(AccessObj::Control {
                        form_key,
                        ctrl_name,
                    })?;
                    Ok(Some(Value::Object(h)))
                }
            },
            AccessObj::ControlsCollection { form_key } => match name {
                "count" => Ok(Some(Value::Long(
                    self.forms
                        .get(&form_key)
                        .map_or(0, |f| f.controls.len() as i32),
                ))),
                "item" => self.default_member(handle, args),
                _ => Ok(None),
            },
            AccessObj::Control {
                form_key,
                ctrl_name,
            } => match name {
                "value" => Ok(Some(self.read_control_value(&form_key, &ctrl_name))),
                "text" => Ok(Some(Value::Text(
                    self.read_control_value(&form_key, &ctrl_name).text(),
                ))),
                "name" => Ok(Some(Value::Text(ctrl_name))),
                "caption" => Ok(Some(Value::Text(
                    self.forms
                        .get(&form_key)
                        .and_then(|f| {
                            let k = f.find_control_key(&ctrl_name)?;
                            f.controls.get(&k)?.caption.clone()
                        })
                        .unwrap_or_default(),
                ))),
                "fontname" => Ok(Some(Value::Text(
                    self.forms
                        .get(&form_key)
                        .and_then(|f| {
                            let k = f.find_control_key(&ctrl_name)?;
                            f.controls.get(&k)?.font_name.clone()
                        })
                        .unwrap_or_default(),
                ))),
                "fontsize" => Ok(Some(Value::Double(
                    self.forms
                        .get(&form_key)
                        .and_then(|f| {
                            let k = f.find_control_key(&ctrl_name)?;
                            f.controls.get(&k)?.font_size
                        })
                        .unwrap_or(10.0),
                ))),
                "picture" => Ok(Some(Value::Text(
                    self.forms
                        .get(&form_key)
                        .and_then(|f| {
                            let k = f.find_control_key(&ctrl_name)?;
                            f.controls.get(&k)?.picture.clone()
                        })
                        .unwrap_or_default(),
                ))),
                "visible" => Ok(Some(Value::Boolean(
                    self.forms
                        .get(&form_key)
                        .and_then(|f| {
                            let k = f.find_control_key(&ctrl_name)?;
                            Some(f.controls.get(&k)?.visible)
                        })
                        .unwrap_or(true),
                ))),
                "enabled" => Ok(Some(Value::Boolean(
                    self.forms
                        .get(&form_key)
                        .and_then(|f| {
                            let k = f.find_control_key(&ctrl_name)?;
                            Some(f.controls.get(&k)?.enabled)
                        })
                        .unwrap_or(true),
                ))),
                "locked" => Ok(Some(Value::Boolean(
                    self.forms
                        .get(&form_key)
                        .and_then(|f| {
                            let k = f.find_control_key(&ctrl_name)?;
                            Some(f.controls.get(&k)?.locked)
                        })
                        .unwrap_or(false),
                ))),
                "tag" => Ok(Some(Value::Text(
                    self.forms
                        .get(&form_key)
                        .and_then(|f| {
                            let k = f.find_control_key(&ctrl_name)?;
                            f.controls.get(&k)?.tag.clone()
                        })
                        .unwrap_or_default(),
                ))),
                "setfocus" => {
                    if let Some(prev) = self.active_control.replace((form_key.clone(), ctrl_name.clone())) {
                        self.previous_control = Some(prev);
                    }
                    self.active_form = Some(form_key);
                    Ok(Some(Value::Empty))
                }
                "requery" => {
                    self.record_action("Control.Requery", vec![form_key, ctrl_name]);
                    Ok(Some(Value::Empty))
                }
                _ => Ok(None),
            },
            AccessObj::Screen => match name {
                "activeform" => {
                    let Some(ref form_key) = self.active_form else {
                        return Err(HostError::new(2475, "No active form"));
                    };
                    Ok(Some(Value::Object(self.alloc(AccessObj::Form {
                        form_key: form_key.clone(),
                    })?)))
                }
                "activecontrol" => {
                    let Some((ref form_key, ref ctrl_name)) = self.active_control else {
                        return Err(HostError::new(2474, "No active control"));
                    };
                    Ok(Some(Value::Object(self.alloc(AccessObj::Control {
                        form_key: form_key.clone(),
                        ctrl_name: ctrl_name.clone(),
                    })?)))
                }
                "previouscontrol" => {
                    let target = self
                        .previous_control
                        .clone()
                        .or_else(|| self.active_control.clone())
                        .ok_or_else(|| HostError::new(2483, "No previous control"))?;
                    Ok(Some(Value::Object(self.alloc(AccessObj::Control {
                        form_key: target.0,
                        ctrl_name: target.1,
                    })?)))
                }
                _ => Ok(None),
            },
            AccessObj::DoCmd => self.docmd_member(name, args),
            AccessObj::AdodbConnection(idx) => match name {
                "connectionstring" => Ok(Some(Value::Text(
                    self.adodb_conns[idx].connection_string.clone(),
                ))),
                "state" => Ok(Some(Value::Long(self.adodb_conns[idx].state))),
                "open" => {
                    if let Some(cs) = args.first().filter(|v| !matches!(v, Value::Missing)) {
                        self.adodb_conns[idx].connection_string = self.unwrap_scalar(cs).text();
                    }
                    self.adodb_conns[idx].state = 1;
                    Ok(Some(Value::Empty))
                }
                "close" => {
                    self.adodb_conns[idx].state = 0;
                    Ok(Some(Value::Empty))
                }
                "execute" => {
                    let Some(src) = args.first() else {
                        return Err(HostError::new(450, "Connection.Execute requires SQL"));
                    };
                    let sql = self.unwrap_scalar(src).text();
                    if is_read_only_sql(&normalize_access_sql(&sql)) {
                        let res = self.run_select(&sql)?;
                        let rs_idx = self.recordsets.len();
                        self.recordsets.push(RecordsetState::from_result(false, res));
                        Ok(Some(Value::Object(self.alloc(AccessObj::Recordset(rs_idx))?)))
                    } else {
                        self.run_execute(&sql)?;
                        Ok(Some(Value::Empty))
                    }
                }
                _ => Ok(None),
            },
            AccessObj::AdodbCommand(idx) => match name {
                "activeconnection" => Ok(Some(
                    self.adodb_cmds[idx]
                        .active_connection
                        .map_or(Value::Nothing, Value::Object),
                )),
                "commandtext" => Ok(Some(Value::Text(self.adodb_cmds[idx].command_text.clone()))),
                "commandtype" => Ok(Some(Value::Long(self.adodb_cmds[idx].command_type))),
                "execute" => {
                    let sql = self.adodb_cmds[idx].command_text.clone();
                    if is_read_only_sql(&normalize_access_sql(&sql)) {
                        let res = self.run_select(&sql)?;
                        let rs_idx = self.recordsets.len();
                        self.recordsets.push(RecordsetState::from_result(false, res));
                        Ok(Some(Value::Object(self.alloc(AccessObj::Recordset(rs_idx))?)))
                    } else {
                        self.run_execute(&sql)?;
                        Ok(Some(Value::Empty))
                    }
                }
                _ => Ok(None),
            },
            AccessObj::Recordset(rs_idx) => self.recordset_member(rs_idx, name, args),
            AccessObj::FieldsCollection { rs_idx } => match name {
                "count" => Ok(Some(Value::Long(
                    self.recordsets
                        .get(rs_idx)
                        .map_or(0, |rs| rs.columns.len() as i32),
                ))),
                "item" => self.default_member(handle, args),
                _ => Ok(None),
            },
            AccessObj::Field { rs_idx, col_idx } => match name {
                "value" => Ok(Some(self.read_field_value(rs_idx, col_idx))),
                "name" => Ok(Some(Value::Text(
                    self.recordsets
                        .get(rs_idx)
                        .and_then(|rs| rs.columns.get(col_idx))
                        .cloned()
                        .unwrap_or_default(),
                ))),
                _ => Ok(None),
            },
            AccessObj::ReportsCollection => match name {
                "count" => Ok(Some(Value::Long(0))),
                _ => Ok(None),
            },
        }
    }

    fn set_member(
        &mut self,
        handle: ObjectHandle,
        name: &str,
        _args: &[Value],
        value: Value,
    ) -> Result<(), HostError> {
        let Some(obj) = self.get_obj(handle).cloned() else {
            return Err(HostError::new(438, "Unknown Access host object"));
        };
        match obj {
            AccessObj::AdodbConnection(idx) => match name {
                "connectionstring" => {
                    self.adodb_conns[idx].connection_string = self.unwrap_scalar(&value).text();
                    Ok(())
                }
                _ => Err(HostError::new(
                    438,
                    format!("ADODB.Connection does not support setting '{name}'"),
                )),
            },
            AccessObj::AdodbCommand(idx) => match name {
                "activeconnection" => {
                    self.adodb_cmds[idx].active_connection = match value {
                        Value::Object(h) => Some(h),
                        Value::Nothing => None,
                        _ => Some(self.default_conn_handle),
                    };
                    Ok(())
                }
                "commandtext" => {
                    self.adodb_cmds[idx].command_text = self.unwrap_scalar(&value).text();
                    Ok(())
                }
                "commandtype" => {
                    self.adodb_cmds[idx].command_type =
                        self.unwrap_scalar(&value).into_long().unwrap_or(1);
                    Ok(())
                }
                _ => Err(HostError::new(
                    438,
                    format!("ADODB.Command does not support setting '{name}'"),
                )),
            },
            AccessObj::Form { form_key } => {
                let scalar = self.unwrap_scalar(&value);
                if let Some(form) = self.forms.get_mut(&form_key) {
                    match name {
                        "caption" => form.caption = scalar.text(),
                        "recordsource" => form.record_source = scalar.text(),
                        "filter" => form.filter = scalar.text(),
                        "filteron" => {
                            form.filter_on = matches!(scalar, Value::Boolean(true))
                                || scalar.into_long().is_ok_and(|n| n != 0);
                        }
                        "visible" => {
                            form.visible = matches!(scalar, Value::Boolean(true))
                                || scalar.into_long().is_ok_and(|n| n != 0);
                        }
                        _ => {
                            let ctrl = form.ensure_control_mut(name);
                            ctrl.value = AccessScalarJson::from_vba(&scalar);
                        }
                    }
                }
                Ok(())
            }
            AccessObj::Control {
                form_key,
                ctrl_name,
            } => {
                let scalar = self.unwrap_scalar(&value);
                if let Some(form) = self.forms.get_mut(&form_key) {
                    let ctrl = form.ensure_control_mut(&ctrl_name);
                    match name {
                        "value" | "text" => ctrl.value = AccessScalarJson::from_vba(&scalar),
                        "caption" => ctrl.caption = Some(scalar.text()),
                        "fontname" => ctrl.font_name = Some(scalar.text()),
                        "fontsize" => {
                            if let Ok(n) = scalar.text().parse::<f64>() {
                                ctrl.font_size = Some(n);
                            }
                        }
                        "picture" => ctrl.picture = Some(scalar.text()),
                        "visible" => {
                            ctrl.visible = matches!(scalar, Value::Boolean(true))
                                || scalar.into_long().is_ok_and(|n| n != 0);
                        }
                        "enabled" => {
                            ctrl.enabled = matches!(scalar, Value::Boolean(true))
                                || scalar.into_long().is_ok_and(|n| n != 0);
                        }
                        "locked" => {
                            ctrl.locked = matches!(scalar, Value::Boolean(true))
                                || scalar.into_long().is_ok_and(|n| n != 0);
                        }
                        "forecolor" => {
                            ctrl.fore_color = scalar.into_long().ok().map(i64::from);
                        }
                        "backcolor" => {
                            ctrl.back_color = scalar.into_long().ok().map(i64::from);
                        }
                        "tag" => ctrl.tag = Some(scalar.text()),
                        _ => {
                            return Err(HostError::new(
                                438,
                                format!("Control does not support setting '{name}'"),
                            ));
                        }
                    }
                }
                Ok(())
            }
            _ => Err(HostError::new(
                438,
                format!("Access object does not support setting '{name}'"),
            )),
        }
    }

    fn collection_items(&mut self, handle: ObjectHandle) -> Result<Option<Vec<Value>>, HostError> {
        let Some(obj) = self.get_obj(handle).cloned() else {
            return Ok(None);
        };
        match obj {
            AccessObj::FormsCollection => {
                let keys = self.form_order.clone();
                let mut out = Vec::with_capacity(keys.len());
                for form_key in keys {
                    out.push(Value::Object(self.alloc(AccessObj::Form { form_key })?));
                }
                Ok(Some(out))
            }
            AccessObj::ControlsCollection { form_key } => {
                let names: Vec<String> = self
                    .forms
                    .get(&form_key)
                    .map(|f| f.controls.keys().cloned().collect())
                    .unwrap_or_default();
                let mut out = Vec::with_capacity(names.len());
                for ctrl_name in names {
                    out.push(Value::Object(self.alloc(AccessObj::Control {
                        form_key: form_key.clone(),
                        ctrl_name,
                    })?));
                }
                Ok(Some(out))
            }
            AccessObj::FieldsCollection { rs_idx } => {
                let count = self.recordsets.get(rs_idx).map_or(0, |r| r.columns.len());
                let mut out = Vec::with_capacity(count);
                for col_idx in 0..count {
                    out.push(Value::Object(
                        self.alloc(AccessObj::Field { rs_idx, col_idx })?,
                    ));
                }
                Ok(Some(out))
            }
            _ => Ok(None),
        }
    }
}

impl AccessHost {
    fn recordset_member(
        &mut self,
        rs_idx: usize,
        name: &str,
        args: &[Value],
    ) -> Result<Option<Value>, HostError> {
        match name {
            "open" => {
                let Some(source) = args.first() else {
                    return Err(HostError::new(450, "Recordset.Open requires a source"));
                };
                let sql = self.resolve_recordset_sql(source)?;
                let res = self.run_normalized_select(&sql)?;
                let is_dao = self.recordsets[rs_idx].is_dao;
                self.recordsets[rs_idx] = RecordsetState::from_result(is_dao, res);
                Ok(Some(Value::Empty))
            }
            "close" => {
                let is_dao = self.recordsets[rs_idx].is_dao;
                self.recordsets[rs_idx] = RecordsetState::new_closed(is_dao);
                Ok(Some(Value::Empty))
            }
            "state" => Ok(Some(Value::Long(i32::from(self.recordsets[rs_idx].open)))),
            "eof" => Ok(Some(Value::Boolean(self.recordsets[rs_idx].is_eof()))),
            "bof" => Ok(Some(Value::Boolean(self.recordsets[rs_idx].is_bof()))),
            "recordcount" => Ok(Some(Value::Long(self.recordsets[rs_idx].rows.len() as i32))),
            "absoluteposition" => {
                let rs = &self.recordsets[rs_idx];
                let pos = if rs.is_bof() {
                    -2
                } else if rs.is_eof() {
                    -3
                } else {
                    rs.cursor as i32 + 1
                };
                Ok(Some(Value::Long(pos)))
            }
            "movefirst" => {
                let rs = &mut self.recordsets[rs_idx];
                rs.cursor = 0;
                Ok(Some(Value::Empty))
            }
            "movelast" => {
                let rs = &mut self.recordsets[rs_idx];
                rs.cursor = if rs.rows.is_empty() {
                    0
                } else {
                    rs.rows.len() as isize - 1
                };
                Ok(Some(Value::Empty))
            }
            "movenext" => {
                let rs = &mut self.recordsets[rs_idx];
                if rs.cursor < rs.rows.len() as isize {
                    rs.cursor += 1;
                }
                Ok(Some(Value::Empty))
            }
            "moveprevious" => {
                let rs = &mut self.recordsets[rs_idx];
                if rs.cursor >= 0 {
                    rs.cursor -= 1;
                }
                Ok(Some(Value::Empty))
            }
            "move" => {
                let delta = args
                    .first()
                    .and_then(|v| self.unwrap_scalar(v).into_long().ok())
                    .unwrap_or(0) as isize;
                let rs = &mut self.recordsets[rs_idx];
                let max = rs.rows.len() as isize;
                rs.cursor = (rs.cursor + delta).clamp(-1, max);
                Ok(Some(Value::Empty))
            }
            "fields" => {
                let h = self.alloc(AccessObj::FieldsCollection { rs_idx })?;
                if args.is_empty() {
                    Ok(Some(Value::Object(h)))
                } else {
                    self.default_member(h, args)
                }
            }
            _ => Ok(None),
        }
    }

    fn docmd_member(&mut self, name: &str, args: &[Value]) -> Result<Option<Value>, HostError> {
        let arg_texts: Vec<String> = args
            .iter()
            .map(|v| {
                if matches!(v, Value::Missing) {
                    String::new()
                } else {
                    self.unwrap_scalar(v).text()
                }
            })
            .collect();
        match name {
            "runmacro" => {
                self.record_action("RunMacro", arg_texts);
                Ok(Some(Value::Empty))
            }
            "openform" => {
                if let Some(fname) = arg_texts.first().filter(|s| !s.is_empty()) {
                    let key = self.ensure_form_exists(fname);
                    self.active_form = Some(key);
                }
                self.record_action("OpenForm", arg_texts);
                Ok(Some(Value::Empty))
            }
            "close" => {
                let target_key = arg_texts
                    .get(1)
                    .filter(|s| !s.is_empty())
                    .map(|s| strip_brackets(s).to_lowercase())
                    .or_else(|| self.active_form.clone());
                if let Some(key) = target_key {
                    self.forms.remove(&key);
                    self.form_order.retain(|k| k != &key);
                    if self.active_form.as_deref() == Some(key.as_str()) {
                        self.active_form = self.form_order.last().cloned();
                    }
                }
                self.record_action("Close", arg_texts);
                Ok(Some(Value::Empty))
            }
            "openquery" => {
                self.record_action("OpenQuery", arg_texts);
                Ok(Some(Value::Empty))
            }
            "runsql" => {
                let Some(sql) = arg_texts.first().filter(|s| !s.is_empty()) else {
                    return Err(HostError::new(450, "DoCmd.RunSQL requires SQL"));
                };
                self.run_execute(sql)?;
                self.record_action("RunSQL", arg_texts);
                Ok(Some(Value::Empty))
            }
            "runcommand" => {
                let cmd = args
                    .first()
                    .and_then(|v| self.unwrap_scalar(v).into_long().ok())
                    .unwrap_or(0);
                if cmd == 190 {
                    // acCmdCopy
                    self.copy_active_control_to_clipboard();
                }
                self.record_action("RunCommand", arg_texts);
                Ok(Some(Value::Empty))
            }
            "domenuitem" => {
                // Legacy Access wizard Copy: `DoCmd.DoMenuItem acFormBar, acEditMenu, 10, , acMenuVer70`
                let menubar = args
                    .first()
                    .and_then(|v| self.unwrap_scalar(v).into_long().ok())
                    .unwrap_or(-1);
                let menu = args
                    .get(1)
                    .and_then(|v| self.unwrap_scalar(v).into_long().ok())
                    .unwrap_or(-1);
                let cmd = args
                    .get(2)
                    .and_then(|v| self.unwrap_scalar(v).into_long().ok())
                    .unwrap_or(-1);
                if menubar == 0 && menu == 1 && matches!(cmd, 2 | 10) {
                    self.copy_active_control_to_clipboard();
                }
                self.record_action("DoMenuItem", arg_texts);
                Ok(Some(Value::Empty))
            }
            "gotocontrol" => {
                if let (Some(fkey), Some(ctrl)) = (
                    self.active_form.clone(),
                    arg_texts.first().filter(|s| !s.is_empty()),
                ) {
                    let prev = self
                        .active_control
                        .replace((fkey, strip_brackets(ctrl).to_owned()));
                    if let Some(p) = prev {
                        self.previous_control = Some(p);
                    }
                }
                self.record_action("GoToControl", arg_texts);
                Ok(Some(Value::Empty))
            }
            "gotorecord" | "requery" | "setwarnings" | "echo" | "beep" | "quit" => {
                self.record_action(name, arg_texts);
                Ok(Some(Value::Empty))
            }
            _ => Ok(None),
        }
    }
}

/// Early-bound Automation class definitions for Microsoft Access VBA (`ADODB` and `DAO`).
pub fn access_automation_bindings() -> Vec<AutomationClass> {
    vec![
        AutomationClass {
            name: "ADODB.Connection".to_owned(),
            program_id: "ADODB.Connection".to_owned(),
            object_type: "ADODB.Connection".to_owned(),
        },
        AutomationClass {
            name: "ADODB.Command".to_owned(),
            program_id: "ADODB.Command".to_owned(),
            object_type: "ADODB.Command".to_owned(),
        },
        AutomationClass {
            name: "ADODB.Recordset".to_owned(),
            program_id: "ADODB.Recordset".to_owned(),
            object_type: "ADODB.Recordset".to_owned(),
        },
        AutomationClass {
            name: "ADODB.Field".to_owned(),
            program_id: String::new(),
            object_type: "ADODB.Field".to_owned(),
        },
        AutomationClass {
            name: "ADODB.Fields".to_owned(),
            program_id: String::new(),
            object_type: "ADODB.Fields".to_owned(),
        },
        AutomationClass {
            name: "DAO.Database".to_owned(),
            program_id: String::new(),
            object_type: "DAO.Database".to_owned(),
        },
        AutomationClass {
            name: "DAO.Recordset".to_owned(),
            program_id: "DAO.Recordset".to_owned(),
            object_type: "DAO.Recordset".to_owned(),
        },
        AutomationClass {
            name: "DAO.Field".to_owned(),
            program_id: String::new(),
            object_type: "DAO.Field".to_owned(),
        },
        AutomationClass {
            name: "Database".to_owned(),
            program_id: String::new(),
            object_type: "DAO.Database".to_owned(),
        },
        AutomationClass {
            name: "Recordset".to_owned(),
            program_id: "DAO.Recordset".to_owned(),
            object_type: "DAO.Recordset".to_owned(),
        },
        AutomationClass {
            name: "Field".to_owned(),
            program_id: String::new(),
            object_type: "DAO.Field".to_owned(),
        },
    ]
}

fn access_constant(name: &str) -> Option<i32> {
    Some(match name {
        // Access DoCmd / UI constants
        "acformbar" => 0,
        "aceditmenu" => 1,
        "acmenuver70" => 70,
        "acsyscmdaccessver" => 7,
        "acsyscmdgetobjectstate" => 10,
        "actable" => 0,
        "acquery" => 1,
        "acform" => 2,
        "acreport" => 3,
        "acmacro" => 4,
        "acmodule" => 5,
        "acsaveprompt" => 0,
        "acsaveyes" => 1,
        "acsaveno" => 2,
        "acnormal" | "acviewnormal" => 0,
        "acdesign" | "acviewdesign" => 1,
        "acpreview" | "acviewpreview" => 2,
        "acformadd" => 0,
        "acformedit" => 1,
        "acformreadonly" | "acreadonly" => 2,
        "acwindownormal" => 0,
        "acwindowhidden" => 1,
        "acdialog" => 3,
        "acprevious" => 0,
        "acnext" => 1,
        "acfirst" => 2,
        "aclast" => 3,
        "acgoto" => 4,
        "acnewrec" => 5,
        "accmdcopy" => 190,
        "accmdpaste" => 191,
        "accmdcut" => 210,
        // ADODB constants
        "adstateclosed" => 0,
        "adstateopen" => 1,
        "adopenforwardonly" => 0,
        "adopenkeyset" => 1,
        "adopendynamic" => 2,
        "adopenstatic" => 3,
        "adlockreadonly" => 1,
        "adlockpessimistic" => 2,
        "adlockoptimistic" => 3,
        "adlockbatchoptimistic" => 4,
        "adcmdtext" => 1,
        "adcmdtable" => 2,
        "adcmdstoredproc" => 4,
        // DAO constants
        "dbopentable" => 1,
        "dbopendynaset" => 2,
        "dbopensnapshot" => 4,
        "dbforwardonly" => 8,
        "dbreadonly" => 4,
        "dbfailonerror" => 128,
        _ => return None,
    })
}

fn strip_brackets(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed)
}

fn is_simple_ident(raw: &str) -> bool {
    let inner = strip_brackets(raw);
    !inner.is_empty()
        && !inner.contains(['(', ')', ',', ' ', '+', '-', '*', '/', '=', '\'', '"'])
}

fn module_defines_proc(source: &str, proc_name: &str) -> bool {
    let target = proc_name.to_lowercase();
    for raw_line in source.lines() {
        let mut line = raw_line.trim_start();
        for modifier in ["public ", "private ", "friend ", "static "] {
            if let Some(prefix) = line.as_bytes().get(..modifier.len())
                && prefix.eq_ignore_ascii_case(modifier.as_bytes())
            {
                line = line[modifier.len()..].trim_start();
            }
        }
        let rest = if let Some(prefix) = line.as_bytes().get(..4)
            && prefix.eq_ignore_ascii_case(b"sub ")
        {
            &line[4..]
        } else if let Some(prefix) = line.as_bytes().get(..9)
            && prefix.eq_ignore_ascii_case(b"function ")
        {
            &line[9..]
        } else {
            continue;
        };
        let name = rest
            .trim_start()
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .next()
            .unwrap_or("");
        if name.to_lowercase() == target {
            return true;
        }
    }
    false
}


/// Strip MS-OVBA file-header `Attribute VB_*` lines safely across multibyte UTF-8 boundaries.
pub fn strip_vba_attributes(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed
            .as_bytes()
            .get(..10)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"attribute "))
        {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn infer_module_kind(name: &str, kind: &str) -> String {
    let trimmed = kind.trim();
    if !trimmed.is_empty() {
        return trimmed.to_ascii_lowercase();
    }
    let low = name.to_ascii_lowercase();
    if low.starts_with("form_") {
        "form".to_owned()
    } else if low.starts_with("report_") {
        "report".to_owned()
    } else {
        "standard".to_owned()
    }
}

/// Compile a list of Access VBA module specs into [`CompiledAccessModule`]s.
pub fn compile_access_modules(
    specs: &[AccessModuleSpec],
) -> Result<Vec<CompiledAccessModule>, String> {
    if specs.len() > MAX_MODULES {
        return Err("VBA project exceeds module count limit".to_owned());
    }
    let mut total_bytes = 0usize;
    let mut out = Vec::with_capacity(specs.len());
    for spec in specs {
        let clean = strip_vba_attributes(&spec.source);
        total_bytes = total_bytes.saturating_add(clean.len());
        if total_bytes > MAX_SOURCE_BYTES {
            return Err("VBA project total source exceeds safety limit".to_owned());
        }
        let compiled = ibis_vba::parse_module(&clean)
            .map_err(|e| format!("failed to parse VBA module '{}': {e}", spec.name))?;
        let kind = infer_module_kind(&spec.name, &spec.kind);
        out.push(CompiledAccessModule {
            name: spec.name.clone(),
            kind,
            source: clean,
            compiled,
        });
    }
    Ok(out)
}

fn is_standard_module(m: &CompiledAccessModule) -> bool {
    !m.kind.eq_ignore_ascii_case("class")
        && !m.kind.eq_ignore_ascii_case("form")
        && !m.kind.eq_ignore_ascii_case("report")
        && !m.name.to_ascii_lowercase().starts_with("form_")
        && !m.name.to_ascii_lowercase().starts_with("report_")
}

/// List public/callable `Function` procedures defined in standard modules for SQLite UDF binding.
pub fn list_callable_udfs(modules: &[CompiledAccessModule]) -> Vec<AccessUdfInfo> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    // Prefer non-backup modules before `*_old` modules when function names collide.
    let mut ordered: Vec<&CompiledAccessModule> = modules.iter().filter(|m| is_standard_module(m)).collect();
    ordered.sort_by_key(|m| m.name.to_ascii_lowercase().ends_with("_old"));

    for module in ordered {
        for raw_line in module.source.lines() {
            let mut line = raw_line.trim_start();
            let mut is_private = false;
            loop {
                if let Some(prefix) = line.as_bytes().get(..7)
                    && prefix.eq_ignore_ascii_case(b"public ")
                {
                    line = line[7..].trim_start();
                } else if let Some(prefix) = line.as_bytes().get(..8)
                    && prefix.eq_ignore_ascii_case(b"private ")
                {
                    is_private = true;
                    line = line[8..].trim_start();
                } else if let Some(prefix) = line.as_bytes().get(..7)
                    && prefix.eq_ignore_ascii_case(b"friend ")
                {
                    is_private = true;
                    line = line[7..].trim_start();
                } else if let Some(prefix) = line.as_bytes().get(..7)
                    && prefix.eq_ignore_ascii_case(b"static ")
                {
                    line = line[7..].trim_start();
                } else {
                    break;
                }
            }
            if is_private {
                continue;
            }
            let Some(prefix) = line.as_bytes().get(..9) else {
                continue;
            };
            if !prefix.eq_ignore_ascii_case(b"function ") {
                continue;
            }
            let rest = line[9..].trim_start();
            let name = rest
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if name.is_empty() {
                continue;
            }
            let lower = name.to_lowercase();
            // Do not shadow built-in SQL / Access domain functions.
            if matches!(
                lower.as_str(),
                "nz" | "iif" | "dlookup" | "dcount" | "dsum" | "dmin" | "dmax" | "davg"
            ) {
                continue;
            }
            if seen.insert(lower) {
                out.push(AccessUdfInfo {
                    name: name.to_owned(),
                    module_name: module.name.clone(),
                });
            }
        }
    }
    out
}

/// Pre-compiled Access VBA project supporting repeated fast UDF calls and macro invocations.
#[derive(Clone, Debug, Default)]
pub struct AccessVbaProject {
    modules: Vec<CompiledAccessModule>,
    udfs: Vec<AccessUdfInfo>,
}

impl AccessVbaProject {
    /// Compile all modules, skipping any single unparseable module only if `best_effort` is true.
    pub fn from_specs(specs: &[AccessModuleSpec], best_effort: bool) -> Result<Self, String> {
        let modules = if best_effort {
            if specs.len() > MAX_MODULES {
                return Err("VBA project exceeds module count limit".to_owned());
            }
            let mut total_bytes = 0usize;
            let mut compiled_list = Vec::with_capacity(specs.len());
            for spec in specs {
                let clean = strip_vba_attributes(&spec.source);
                total_bytes = total_bytes.saturating_add(clean.len());
                if total_bytes > MAX_SOURCE_BYTES {
                    return Err("VBA project total source exceeds safety limit".to_owned());
                }
                if let Ok(compiled) = ibis_vba::parse_module(&clean) {
                    compiled_list.push(CompiledAccessModule {
                        name: spec.name.clone(),
                        kind: infer_module_kind(&spec.name, &spec.kind),
                        source: clean,
                        compiled,
                    });
                }
            }
            compiled_list
        } else {
            compile_access_modules(specs)?
        };
        let udfs = list_callable_udfs(&modules);
        Ok(Self { modules, udfs })
    }

    pub fn modules(&self) -> &[CompiledAccessModule] {
        &self.modules
    }

    pub fn udfs(&self) -> &[AccessUdfInfo] {
        &self.udfs
    }

    /// Invoke a standard-module VBA `Function` (such as `salogate`, `IVS`, `SUBHEX`, `JIS2JEF`)
    /// directly as a scalar SQLite UDF.
    pub fn call_udf(
        &self,
        fn_name: &str,
        args: &[AccessScalarJson],
        backend: Box<dyn AccessDbBackend>,
    ) -> Result<AccessScalarJson, AccessRunError> {
        let lower = fn_name.trim().to_lowercase();
        let target_proc = self
            .udfs
            .iter()
            .find(|u| u.name.to_lowercase() == lower)
            .map(|u| format!("{}.{}", u.module_name, u.name))
            .unwrap_or_else(|| fn_name.trim().to_owned());
        let opts = RunAccessMacroOptions {
            proc_name: target_proc,
            args: args.to_vec(),
            read_only: true,
            ..Default::default()
        };
        let res = run_access_macro_with_backend(&self.modules, &opts, backend)?;
        Ok(res.value)
    }

    /// Execute any Access VBA procedure (standard module or `Form_*` event handler).
    pub fn run_macro(
        &self,
        opts: &RunAccessMacroOptions,
        backend: Box<dyn AccessDbBackend>,
    ) -> Result<RunAccessMacroResult, AccessRunError> {
        run_access_macro_with_backend(&self.modules, opts, backend)
    }
}

/// Execute an Access VBA procedure against compiled modules and an arbitrary [`AccessDbBackend`].
pub fn run_access_macro_with_backend(
    project_modules: &[CompiledAccessModule],
    opts: &RunAccessMacroOptions,
    backend: Box<dyn AccessDbBackend>,
) -> Result<RunAccessMacroResult, AccessRunError> {
    let mut host = AccessHost::new(backend);
    if let Some(ref ver) = opts.access_version {
        host.set_access_version(ver.clone());
    }
    for form in &opts.forms {
        host.add_form(form.clone());
    }
    if let Some(ref active) = opts.active_form {
        host.set_active_form(active);
    }

    let (target_mod_name, proc_name) = match opts.proc_name.split_once('.') {
        Some((m, p)) => (Some(m.trim()), p.trim()),
        None => (None, opts.proc_name.trim()),
    };
    if proc_name.is_empty() {
        return Err(AccessRunError::InvalidArg(
            "missing Access procedure name".to_owned(),
        ));
    }

    let target_mod = if let Some(mname) = target_mod_name {
        project_modules
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(mname))
    } else {
        // Prefer non-backup standard modules when invoking an unqualified procedure name.
        project_modules
            .iter()
            .find(|m| {
                is_standard_module(m)
                    && !m.name.to_ascii_lowercase().ends_with("_old")
                    && module_defines_proc(&m.source, proc_name)
            })
            .or_else(|| {
                project_modules
                    .iter()
                    .find(|m| !m.kind.eq_ignore_ascii_case("class") && module_defines_proc(&m.source, proc_name))
            })
            .or_else(|| {
                project_modules
                    .iter()
                    .find(|m| module_defines_proc(&m.source, proc_name))
            })
    };

    let Some(target_mod) = target_mod else {
        return Err(AccessRunError::NotFound(format!(
            "VBA module/procedure '{}' not found in session",
            opts.proc_name
        )));
    };

    // If invoking a `Form_<name>` module and no explicit active_form was supplied, bind `Me` to `<name>`.
    if opts.active_form.is_none()
        && let Some(form_name) = target_mod.name.strip_prefix("Form_")
    {
        host.set_active_form(form_name);
    }
    let resolved_active_form = host.active_form_name();
    if let (Some(active), Some(ctrl)) = (
        resolved_active_form.as_deref(),
        opts.active_control.as_deref(),
    ) {
        host.set_active_control(active, ctrl);
    }
    if let (Some(active), Some(prev)) = (
        resolved_active_form.as_deref(),
        opts.previous_control.as_deref(),
    ) {
        host.set_previous_control(active, prev);
    }

    let bindings = access_automation_bindings();
    let classes: Vec<(&str, ibis_vba::Module)> = project_modules
        .iter()
        .filter(|m| m.kind.eq_ignore_ascii_case("class"))
        .map(|m| (m.name.as_str(), m.compiled.clone()))
        .collect();

    let mut main_session = target_mod
        .compiled
        .load_with_bindings(&classes, &bindings)
        .map_err(|err| AccessRunError::Runtime {
            number: err.number,
            message: err.message,
        })?;

    let mut peers: BTreeMap<String, ibis_vba::Session> = BTreeMap::new();
    for other in project_modules {
        if other.name.eq_ignore_ascii_case(&target_mod.name)
            || other.kind.eq_ignore_ascii_case("class")
            || other.kind.eq_ignore_ascii_case("form")
            || other.kind.eq_ignore_ascii_case("report")
        {
            continue;
        }
        if let Ok(s) = other.compiled.load_with_bindings(&classes, &bindings) {
            peers.insert(other.name.to_lowercase(), s);
        }
    }

    let call_args: Vec<Value> = opts.args.iter().map(AccessScalarJson::to_vba).collect();
    let eval = if peers.is_empty() {
        main_session.invoke_with_host(proc_name, &call_args, &mut host)
    } else {
        main_session.invoke_with_project(proc_name, &call_args, &mut peers, &mut host)
    }
    .map_err(|err| AccessRunError::Runtime {
        number: err.number,
        message: err.message,
    })?;

    Ok(RunAccessMacroResult {
        value: AccessScalarJson::from_vba(&eval.value),
        value_text: eval.value.text(),
        immediate_output: eval.immediate_output,
        forms: host.forms_snapshot(),
        active_form: host.active_form_name(),
        active_control: host.active_control_name(),
        actions: host.actions,
        messages: host.messages,
        clipboard_text: host.clipboard_text,
        executed_sql: host.executed_sql,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_invokes_synthetic_vba_udfs_including_hex_coercions() {
        let project = AccessVbaProject::from_specs(
            &[
                AccessModuleSpec {
                    name: "SurrogateMod".to_owned(),
                    kind: "standard".to_owned(),
                    source: r#"
Attribute VB_Name = "SurrogateMod"
Option Compare Database
Public Function salogate(cd As Variant) As String
    If IsNull(cd) Or cd = "" Then Exit Function
    Dim cp As Long, hi As Long, lo As Long
    cp = CLng("&H" & Trim(CStr(cd))) - &H10000
    hi = (cp \ 1024) + CLng("&HD800")
    lo = (cp Mod 1024) + CLng("&HDC00")
    salogate = Hex(hi) & Hex(lo)
End Function
Private Function HiddenHelper() As Long
    HiddenHelper = 42
End Function
"#
                    .to_owned(),
                },
                AccessModuleSpec {
                    name: "Form_Ignored".to_owned(),
                    kind: "form".to_owned(),
                    source: "Option Compare Database\nPublic Function FormHelper() As Long\nFormHelper = 1\nEnd Function\n".to_owned(),
                },
            ],
            false,
        )
        .expect("project compiles");

        let udf_names: Vec<&str> = project.udfs().iter().map(|u| u.name.as_str()).collect();
        assert_eq!(udf_names, vec!["salogate"]);

        let out = project
            .call_udf(
                "salogate",
                &[AccessScalarJson::Text("2000B".to_owned())],
                Box::new(NoDbBackend),
            )
            .expect("salogate UDF runs");
        assert_eq!(out, AccessScalarJson::Text("D840DC0B".to_owned()));
    }
}
