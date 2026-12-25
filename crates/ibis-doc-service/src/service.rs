// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The service: the open documents, the folders and limits it was given, and `call`.

use std::collections::BTreeMap;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::sync::Arc;

use ibis_doc_model::Document;
use ibis_formats::{Kind, Source};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::catalog::{self, Access};
use crate::error::ToolError;
use crate::paths;

/// What the server was started with (design 4.2, 4.3, 5).
#[derive(Clone, Debug)]
pub struct Limits {
    /// Documents open at once.
    pub max_documents: usize,
    /// The size of a file that is opened, in bytes (200 MB).
    pub max_file_size: u64,
    /// Optional input limit for CSV, JSON Lines and UTF-8 log SQL datasets.
    pub max_text_dataset_file_size: Option<u64>,
    /// The size a zip may expand to, as a multiple of the file's size (a zip bomb stops here).
    pub max_expansion: u64,
    /// The bytes of a tool's result before it is paged.
    pub page_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { max_documents: 8, max_file_size: 200 * 1024 * 1024, max_text_dataset_file_size: None, max_expansion: 20, page_bytes: 256 * 1024 }
    }
}

/// Content-access DLP enforcement policy for the headless MCP document service.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum McpDlpMode {
    /// Block reading or opening documents labeled Confidential/Restricted (default).
    #[default]
    BlockConfidential,
    /// Allow reading labeled confidential docs while masking detected PII/secrets on read outputs.
    MaskPiiOnRead,
    /// Explicitly bypass server-side MCP DLP restrictions (--allow-confidential-mcp).
    AllowAll,
}

impl McpDlpMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BlockConfidential => "block_confidential",
            Self::MaskPiiOnRead => "mask_pii_on_read",
            Self::AllowAll => "allow_all",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "block_confidential" | "block-confidential" | "block" => Some(Self::BlockConfidential),
            "mask_pii_on_read" | "mask-pii-on-read" | "mask" => Some(Self::MaskPiiOnRead),
            "allow_all" | "allow-all" | "allow" | "off" => Some(Self::AllowAll),
            _ => None,
        }
    }
}

/// What the file was when it was opened: a saving over it checks that it is still that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fingerprint {
    pub size: u64,
    pub modified: Option<std::time::SystemTime>,
    pub sha256: [u8; 32],
}

impl Fingerprint {
    pub fn of_file(path: &std::path::Path, data: &[u8]) -> Self {
        let metadata = std::fs::metadata(path).ok();
        Self { size: data.len() as u64, modified: metadata.and_then(|m| m.modified().ok()), sha256: Sha256::digest(data).into() }
    }

    /// Whether the file at `path` is what this was.
    pub fn still(&self, path: &std::path::Path) -> bool {
        match std::fs::read(path) {
            Ok(data) => data.len() as u64 == self.size && <[u8; 32]>::from(Sha256::digest(&data)) == self.sha256,
            Err(_) => false,
        }
    }
}

/// Which version of the file was read (design 159, 3.2).
#[derive(Clone, Debug)]
pub(crate) struct RevisionInfo {
    /// `working_tree`, `git` or `open_document`.
    pub kind: &'static str,
    /// The full SHA of the commit (`git`).
    pub commit: Option<String>,
    /// The path from the folder it was opened from, with `/`.
    pub path: Option<String>,
}

/// The document state used by tools that can also run against an editor draft.
pub(crate) struct ToolDocument {
    pub kind: Kind,
    pub document: Document,
    pub(crate) recorded_edits: Option<Vec<ibis_doc_model::Command>>,
}

/// A file that is open.
pub(crate) struct Open {
    pub model: ToolDocument,
    pub source: Arc<Source>,
    pub path: PathBuf,
    pub fingerprint: Fingerprint,
    pub signed: bool,
    pub has_macros: bool,
    pub revision: RevisionInfo,
    /// The states after the undo steps numbered `states_first`, `states_first + 1` … ([`Document::undo_len`]; the state before the first step kept and after each step kept: the
    /// steps the history's budget let go go from here too, #350); the last is the document's state now.
    pub states: Vec<String>,
    /// The step number of the first of `states`.
    pub states_first: usize,
    /// The states the undone steps led to (the last is the next one a redo gives).
    pub redo_states: Vec<String>,
    /// A version out of Git, or a file set to 「常に読み取り専用で開く」 opened without ignore_read_only_recommended (#460): it is not written over `path`.
    pub pinned: bool,
    /// A document of an ibisOffice window (`live.rs`): the window owns it; a save does not write over its file and does not make it clean.
    pub live: bool,
    /// The document's `change_serial` as of the end of the last call (a live document changed in its window since is told by it).
    pub seen_serial: u64,
    /// Whether this document carries a DLP-guarded Confidential/Restricted classification label.
    pub sensitivity_guarded: bool,
    /// Optional concise badge label of detected sensitivity classification.
    pub sensitivity_summary: Option<String>,
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Open {
    /// The first state of a file that was read: the start of its SHA-256.
    pub fn first_state(fingerprint: &Fingerprint) -> String {
        hex(&fingerprint.sha256)[..16].to_string()
    }

    /// The identifier of the document as it is now: it changes with every edit, goes back with an undo, and is the same for the same edits of the same file.
    pub fn state(&self) -> &str {
        self.states.last().map(String::as_str).unwrap_or("")
    }

    /// The `revision` of a result: which version was read and the document's state now.
    pub fn revision_json(&self) -> Value {
        let mut revision = serde_json::json!({ "kind": self.revision.kind, "file_sha256": hex(&self.fingerprint.sha256), "state": self.state(), "dirty": self.model.document.is_dirty() });
        if let Some(commit) = &self.revision.commit {
            revision["commit"] = serde_json::json!(commit);
        }
        if let Some(path) = &self.revision.path {
            revision["path"] = serde_json::json!(path);
        }
        revision
    }

    /// After a tool ran: bring `states` in line with the undo history (an edit adds a state made from the one before and what was asked; an undo and a redo move along).
    fn follow_history(&mut self, tool: &str, args: &Value) {
        let steps = self.model.document.undo_len() - self.states_first;
        while self.states.len() > steps + 1 {
            let state = self.states.pop().unwrap_or_default();
            if tool == "app_undo_document" {
                self.redo_states.push(state);
            }
        }
        while self.states.len() < steps + 1 {
            let redone = if tool == "app_redo_document" { self.redo_states.pop() } else { None };
            let next = if let Some(state) = redone {
                state
            } else {
                self.redo_states.clear();
                let mut asked = args.clone();
                if let Some(map) = asked.as_object_mut() {
                    map.remove("document_id");
                    map.remove("expected_revision");
                }
                let mut hash = Sha256::new();
                hash.update(self.state().as_bytes());
                hash.update([0]);
                hash.update(tool.as_bytes());
                hash.update([0]);
                hash.update(asked.to_string().as_bytes());
                hex(&hash.finalize())[..16].to_string()
            };
            self.states.push(next);
        }
        // The steps the budget of the history let go (#350): their states go, and a redo state past the redo list.
        let first = self.model.document.undo_len() - self.model.document.undo_steps();
        let gone = first.saturating_sub(self.states_first).min(self.states.len() - 1);
        self.states.drain(..gone);
        self.states_first += gone;
        let extra = self.redo_states.len().saturating_sub(self.model.document.redo_steps());
        self.redo_states.drain(..extra);
    }
}

#[derive(Default)]
pub struct DraftToolContext {
    pub source: Option<Arc<Source>>,
    pub workbook: crate::WorkbookToolContext,
}

struct Draft {
    model: ToolDocument,
    context: DraftToolContext,
}

pub struct Service {
    pub(crate) allow_dirs: Vec<PathBuf>,
    pub(crate) read_only: bool,
    /// K0194: `tools/list` shows only the two tools that find tools (the others are found in the categories and called by name).
    by_categories: bool,
    pub(crate) limits: Limits,
    pub(crate) documents: BTreeMap<String, Open>,
    /// The ibisOffice program whose `--export` writes PDF and PNG (it needs the window-less drawing, which the service does not have); none: no export.
    pub(crate) exporter: Option<PathBuf>,
    /// The version of the app, for `app_get_version`.
    pub(crate) version: String,
    counter: u64,
    draft: Option<Draft>,
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(crate) report_refresh: Option<crate::tools_sqlite::ReviewedReportRefresh>,
    /// The running ibisOffice (`--running-app`): a call on a document of its windows is made there.
    pub(crate) remote: Option<Box<dyn RemoteLink>>,
    pub(crate) openpgp_key_store: Option<PathBuf>,
    pub(crate) mcp_dlp_mode: McpDlpMode,
}

impl Service {
    /// A service that may touch the files under `allow_dirs` (none: no file at all).
    pub fn new(allow_dirs: &[PathBuf], read_only: bool, limits: Limits) -> Self {
        Self { allow_dirs: paths::canonical_dirs(allow_dirs), read_only, by_categories: false, limits, documents: BTreeMap::new(), exporter: None, version: env!("CARGO_PKG_VERSION").to_string(), counter: 0, draft: None,
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            report_refresh: None,
            remote: None,
            openpgp_key_store: None,
            mcp_dlp_mode: McpDlpMode::BlockConfidential,
        }
    }

    pub fn set_openpgp_key_store(&mut self, directory: PathBuf) {
        self.openpgp_key_store = Some(directory);
    }

    pub fn set_mcp_dlp_mode(&mut self, mode: McpDlpMode) {
        self.mcp_dlp_mode = mode;
    }

    pub fn mcp_dlp_mode(&self) -> McpDlpMode {
        self.mcp_dlp_mode
    }

    /// The version `app_get_version` tells (the app's; the crate's own version when not set).
    pub fn set_version(&mut self, version: &str) {
        self.version = version.to_string();
    }

    /// The `ibisOffice` program that `app_export_document` runs (`--export`).
    pub fn set_exporter(&mut self, program: Option<PathBuf>) {
        self.exporter = program;
    }

    /// The service's limits.
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// A handle nobody can guess (a random number from the process's hasher, and a counter that keeps two handles apart).
    pub(crate) fn new_document_id(&mut self) -> String {
        self.counter += 1;
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(self.counter);
        let random = hasher.finish();
        let more = std::collections::hash_map::RandomState::new().build_hasher().finish();
        format!("d{random:016x}{more:016x}")
    }

    pub(crate) fn open_document(&mut self, id: &str) -> Result<&mut Open, ToolError> {
        self.documents.get_mut(id).ok_or_else(|| ToolError::new("no_such_document", format!("no open document {id}")))
    }

    pub(crate) fn tool_document(&mut self, id: &str) -> Result<&mut ToolDocument, ToolError> {
        if let Some(draft) = &mut self.draft {
            return if id == DRAFT_ID { Ok(&mut draft.model) } else { Err(ToolError::invalid("invalid draft document handle")) };
        }
        self.documents.get_mut(id).map(|open| &mut open.model)
            .ok_or_else(|| ToolError::new("no_such_document", format!("no open document {id}")))
    }

    pub(crate) fn tool_source(&self, id: &str) -> Result<Arc<Source>, ToolError> {
        if let Some(draft) = &self.draft {
            if id != DRAFT_ID {
                return Err(ToolError::invalid("invalid draft document handle"));
            }
            if let Some(source) = &draft.context.source {
                return Ok(source.clone());
            }
            let bytes = ibis_formats::blank_file(draft.model.kind)
                .map_err(|error| ToolError::new("internal", error.to_string()))?;
            let opened = ibis_formats::open(bytes)
                .map_err(|error| ToolError::new("internal", error.to_string()))?;
            return Ok(Arc::new(opened.source));
        }
        self.documents.get(id).map(|open| open.source.clone())
            .ok_or_else(|| ToolError::new("no_such_document", format!("no open document {id}")))
    }

    pub(crate) fn workbook_tool_context(&self) -> crate::WorkbookToolContext {
        self.draft.as_ref().map_or_else(Default::default, |draft| draft.context.workbook)
    }

    /// The tools this service offers: the catalog without the ones that change anything when it is read-only.
    pub fn tools(&self) -> Vec<&'static catalog::Tool> {
        catalog::catalog().iter().filter(|t| !self.read_only || t.access == Access::Read).collect()
    }

    /// Ask for the tools to be listed by categories (the AI Assistant's way): `listed_tools` then has only the two tools that find tools.
    pub fn set_by_categories(&mut self, on: bool) {
        self.by_categories = on;
    }

    /// The tools a client is shown (`tools/list`): `tools()`, or with `set_by_categories` the two that find tools. Every tool of `tools()` can be called by its name either way.
    pub fn listed_tools(&self) -> Vec<&'static catalog::Tool> {
        self.tools().into_iter().filter(|t| !self.by_categories || crate::categories::FINDERS.contains(&t.name)).collect()
    }

    /// Run the tool `name` with `args` (a JSON object).
    pub fn call(&mut self, name: &str, args: &Value) -> Result<Value, ToolError> {
        let tool = catalog::catalog().iter().find(|t| t.name == name).ok_or_else(|| ToolError::new("unsupported_operation", format!("no tool {name}")))?;
        if self.read_only && tool.access != Access::Read {
            return Err(ToolError::new("read_only", format!("{name} changes something and the server is read-only")));
        }
        if !args.is_object() {
            return Err(ToolError::invalid("the arguments are not an object"));
        }
        let document_id = args.get("document_id").and_then(Value::as_str).map(str::to_string);
        // A document of a window is used in the program that has the window (#159).
        if let Some(remote) = self.remote.as_mut()
            && (name == "app_list_window_documents" || name.ends_with("_assistant_status") || name.ends_with("_assistant_prompt") || name.ends_with("_assistant_result") || document_id.as_deref().is_some_and(is_window_document_id))
        {
            return remote.call(name, args);
        }
        // Design 159, 3.3: `expected_revision` is checked once, before anything is changed (a save checks it against the file itself, in the tool).
        let mut stripped;
        let mut run_args = args;
        if tool.access != Access::Read && name != "app_save_document" && args.get("expected_revision").is_some() {
            let expected = match args.get("expected_revision") {
                Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.clone()),
                _ => return Err(ToolError::invalid("expected_revision is a string")),
            };
            if let (Some(expected), Some(id)) = (&expected, &document_id) {
                let open = self.open_document(id)?;
                if open.state() != expected {
                    return Err(ToolError::new("revision_mismatch", format!("the document is at state {} but expected_revision is {expected}: read it again and redo the change", open.state())));
                }
            }
            stripped = args.clone();
            if let Some(map) = stripped.as_object_mut() {
                map.remove("expected_revision");
            }
            run_args = &stripped;
        }
        if self.mcp_dlp_mode == McpDlpMode::BlockConfidential
            && tool.returns_content
            && name != "doc_inspect_risks"
            && name != "doc_inspect_embedded_objects"
        {
            let folder = args.get("folder").and_then(Value::as_str);
            for key in ["path", "path_a", "path_b"] {
                if let Some(raw_path) = args.get(key).and_then(Value::as_str)
                    && let Ok(located) = paths::locate(&self.allow_dirs, folder, raw_path, &[], true)
                    && let Ok(meta) = std::fs::metadata(&located.real)
                    && meta.is_file()
                    && meta.len() <= self.limits.max_file_size
                    && let Ok(bytes) = std::fs::read(&located.real)
                    && let Some(label) = ibis_formats::sensitivity::inspect_bytes_sensitivity(
                        &bytes,
                        located.real.file_name().and_then(|s| s.to_str()),
                    )
                    && label.requires_dlp_guard()
                {
                    return Err(ToolError::new(
                        "dlp_blocked",
                        format!(
                            "blocked reading confidential document '{}' ({}) under MCP DLP policy block_confidential; pass --mcp-dlp-mode mask_pii_on_read or --allow-confidential-mcp to allow",
                            paths::shown(&located.real),
                            label.format_badge_text(),
                        ),
                    ));
                }
            }
        }
        let dropped = document_id.as_ref().and_then(|id| self.documents.get(id)).map(|open| open.model.document.history_dropped());
        let mut result = (tool.run)(self, run_args)?;
        if self.mcp_dlp_mode == McpDlpMode::MaskPiiOnRead && tool.returns_content {
            let masked_count = ibis_formats::content_dlp::mask_json_strings_dlp(&mut result);
            if masked_count > 0
                && let Some(map) = result.as_object_mut()
            {
                map.insert("dlp_masked_count".to_string(), serde_json::json!(masked_count));
            }
        }
        // Every result of a call on a document says which state it is of (so a position it names belongs to a version).
        if let Some(open) = document_id.as_ref().and_then(|id| self.documents.get_mut(id)) {
            open.follow_history(name, run_args);
            if let (Some(map), Some(id)) = (result.as_object_mut(), &document_id) {
                map.entry("document_id").or_insert_with(|| Value::String(id.clone()));
                map.entry("state").or_insert_with(|| Value::String(open.state().to_string()));
                // The oldest undo steps went to keep the history within its size (#350): the AI is told that it can undo less far back.
                let gone = dropped.map(|before| open.model.document.history_dropped().saturating_sub(before)).unwrap_or(0);
                if gone > 0 {
                    map.insert("undo_steps_dropped".into(), Value::from(gone));
                }
            }
        }
        Ok(result)
    }
}

const DRAFT_ID: &str = "editor-draft";

/// Run a catalog tool against a private editing draft and collect its replayable commands.
pub fn run_draft_tool(
    kind: Kind,
    document: &mut Document,
    context: DraftToolContext,
    name: &str,
    mut arguments: Value,
) -> Result<(Value, Vec<ibis_doc_model::Command>), ToolError> {
    let tool = catalog::document_tools(kind).find(|tool| tool.name == name)
        .ok_or_else(|| ToolError::new("unsupported_operation", format!("no draft tool {name}")))?;
    if kind == Kind::Workbook
        && let Some(args) = arguments.as_object_mut()
    {
        let schema = (tool.schema)();
        if let Some(required) = schema["required"].as_array() {
            let active_name = || -> Option<String> {
                let sheets = crate::tools_xlsx::workbook_sheets(document.presentation());
                if let Some(active) = context.workbook.active_sheet
                    && let Some((index, name, _)) = sheets
                        .iter()
                        .find(|(idx, _, _)| document.presentation().slides.get(*idx).is_some_and(|s| s.id == active))
                {
                    let _ = index;
                    return Some(name.clone());
                }
                sheets.first().map(|(_, name, _)| name.clone())
            };
            for key in ["sheet", "destination_sheet"] {
                let was_required = required.iter().any(|item| item.as_str() == Some(key));
                let missing = matches!(args.get(key), None | Some(Value::Null));
                if was_required && missing
                    && let Some(sheet_name) = active_name()
                {
                    args.insert(key.into(), Value::String(sheet_name));
                }
            }
        }
    }
    run_draft_operation(kind, document, context, arguments, tool.run)
}

pub(crate) fn run_draft_operation(
    kind: Kind,
    document: &mut Document,
    context: DraftToolContext,
    mut arguments: Value,
    run: impl FnOnce(&mut Service, &Value) -> Result<Value, ToolError>,
) -> Result<(Value, Vec<ibis_doc_model::Command>), ToolError> {
    let args = arguments.as_object_mut().ok_or_else(|| ToolError::invalid("the arguments are not an object"))?;
    args.insert("document_id".into(), Value::String(DRAFT_ID.into()));

    let mut service = Service::new(&[], false, Limits::default());
    // An edit may execute several commands and allocate identifiers before
    // returning. Work on a copy so tool failure leaves the draft untouched.
    service.draft = Some(Draft {
        model: ToolDocument { kind, document: document.clone(), recorded_edits: Some(Vec::new()) },
        context,
    });
    let mut result = run(&mut service, &arguments)?;
    let draft = service.draft.take().expect("draft tools cannot close the draft").model;
    if let Some(object) = result.as_object_mut() {
        object.remove("document_id");
    }
    *document = draft.document;
    Ok((result, draft.recorded_edits.unwrap_or_default()))
}

/// Read an argument.
pub(crate) trait Args {
    fn str_arg(&self, name: &str) -> Result<&str, ToolError>;
    fn opt_str(&self, name: &str) -> Result<Option<&str>, ToolError>;
    fn usize_arg(&self, name: &str) -> Result<usize, ToolError>;
    fn opt_usize(&self, name: &str) -> Result<Option<usize>, ToolError>;
    fn opt_bool(&self, name: &str) -> Result<Option<bool>, ToolError>;
}

impl Args for Value {
    fn str_arg(&self, name: &str) -> Result<&str, ToolError> {
        self.opt_str(name)?.ok_or_else(|| ToolError::invalid(format!("{name} is required")))
    }

    fn opt_str(&self, name: &str) -> Result<Option<&str>, ToolError> {
        match self.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s)),
            Some(_) => Err(ToolError::invalid(format!("{name} is not a string"))),
        }
    }

    fn usize_arg(&self, name: &str) -> Result<usize, ToolError> {
        self.opt_usize(name)?.ok_or_else(|| ToolError::invalid(format!("{name} is required")))
    }

    fn opt_usize(&self, name: &str) -> Result<Option<usize>, ToolError> {
        match self.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => v.as_u64().map(|n| Some(n as usize)).ok_or_else(|| ToolError::invalid(format!("{name} is not a non-negative integer"))),
        }
    }

    fn opt_bool(&self, name: &str) -> Result<Option<bool>, ToolError> {
        match self.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(_) => Err(ToolError::invalid(format!("{name} is not true or false"))),
        }
    }
}

/// The page of `items` a call asks for (`offset`, `limit`): the items and the `next_offset` (absent at the end). Never cut silently (design 5).
pub(crate) fn page<T: Clone>(args: &Value, items: &[T], default_limit: usize) -> Result<(Vec<T>, Option<usize>), ToolError> {
    let offset = args.opt_usize("offset")?.unwrap_or(0);
    let limit = args.opt_usize("limit")?.unwrap_or(default_limit).max(1);
    if offset > items.len() {
        return Err(ToolError::new("out_of_range", format!("offset {offset} is past the {} items", items.len())));
    }
    let end = (offset + limit).min(items.len());
    Ok((items[offset..end].to_vec(), (end < items.len()).then_some(end)))
}

/// The way to the running ibisOffice (#159): the documents of its windows are used where they are, so a call on one is made by the program that has the window.
pub trait RemoteLink: Send {
    /// Make the call there and bring back its result.
    fn call(&mut self, name: &str, args: &Value) -> Result<Value, ToolError>;
}

/// The id of a document of a window (`w` and a number); the ids of the documents this service opened itself start with `d`.
pub fn is_window_document_id(id: &str) -> bool {
    id.strip_prefix('w').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

impl Service {
    /// Use the running ibisOffice for the documents of its windows.
    pub fn set_remote(&mut self, link: Option<Box<dyn RemoteLink>>) {
        self.remote = link;
    }

    /// Whether a running ibisOffice is connected.
    pub fn has_remote(&self) -> bool {
        self.remote.is_some()
    }

    /// What the link tells the program on the other end to keep to (the folders, read-only, the limits).
    pub fn policy(&self) -> (Vec<PathBuf>, bool, Limits) {
        (self.allow_dirs.clone(), self.read_only, self.limits.clone())
    }

    /// Keep to what a connected client asked (the program that has the windows serves clients with different folders).
    pub fn set_policy(&mut self, allow_dirs: Vec<PathBuf>, read_only: bool, limits: Limits) {
        self.allow_dirs = paths::canonical_dirs(&allow_dirs);
        self.read_only = read_only;
        self.limits = limits;
    }
}

impl Service {
    pub(crate) fn is_read_only(&self) -> bool {
        self.read_only
    }
}
