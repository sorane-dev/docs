// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! 自動回復 (DOCX-FILE-014/015, XLSX-FILE-014..016, PPTX-FILE-010/012), shared by the formats: the settings
//! (how often, where, whether the last version is kept), a snapshot of the open file written to the AutoRecover folder
//! every few minutes while it has unsaved edits, the panel that lists what is there to recover and opens it, and the
//! banner over a recovered file. The folder is `<data>/ibisOffice/AutoRecover` (not in the browser edition).

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::palette::rgb;

use crate::chrome::SidebarPanel;
use crate::editor::BaseEditor;
use crate::i18n::text;
use crate::icons::Material;

/// AutoRecover configuration stored persistently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoRecoverConfig {
    /// 次の間隔で自動回復用データを保存する (Save AutoRecover info every X minutes).
    pub enabled: bool,
    /// 保存間隔（分、1〜120分、デフォルト10分）.
    pub interval_minutes: u32,
    /// 保存しないで終了する場合、最後に自動回復されたバージョンを残す (Keep last unsaved version).
    pub keep_last_unsaved: bool,
    /// カスタム保存先ディレクトリ（Noneの場合はデフォルト）.
    pub custom_location: Option<PathBuf>,
}

impl Default for AutoRecoverConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_minutes: 10,
            keep_last_unsaved: true,
            custom_location: None,
        }
    }
}

/// Whether standalone browser AutoRecover is active (disabled when embedded in a host or view-only).
#[cfg(target_family = "wasm")]
fn wasm_autorecover_active() -> bool {
    !crate::host::is_connected() && !crate::embed::is_view_only()
}

/// The default directory for AutoRecover files.
pub(crate) fn default_autorecover_dir() -> PathBuf {
    #[cfg(not(target_family = "wasm"))]
    {
        // On this machine, not in the roaming profile (K0126): the unsaved work of a document is big and of this PC.
        let base = crate::app_data::local_base();
        let dir = base.unwrap_or_else(|| PathBuf::from(".")).join("ibisOffice").join("AutoRecover");
        let _ = std::fs::create_dir_all(&dir);
        dir
    }
    #[cfg(target_family = "wasm")]
    {
        PathBuf::from("IndexedDB (ibisoffice-autorecover)")
    }
}

/// Where the config file is stored.
#[cfg(not(target_family = "wasm"))]
fn config_store_path() -> Option<PathBuf> {
    let base = crate::app_data::base();
    Some(base?.join("ibisOffice").join("autorecover-config.tsv"))
}

/// Load configuration from disk (or browser settings on WASM), or return default.
pub fn load_autorecover_config() -> AutoRecoverConfig {
    #[cfg(not(target_family = "wasm"))]
    {
        let Some(path) = config_store_path() else { return AutoRecoverConfig::default() };
        let Ok(content) = std::fs::read_to_string(path) else { return AutoRecoverConfig::default() };
        let mut config = AutoRecoverConfig::default();
        for line in content.lines() {
            let parts: Vec<&str> = line.splitn(2, '\t').collect();
            if parts.len() == 2 {
                match parts[0] {
                    "enabled" => config.enabled = parts[1] == "1" || parts[1].eq_ignore_ascii_case("true"),
                    "interval_minutes" => {
                        if let Ok(val) = parts[1].parse::<u32>() {
                            config.interval_minutes = val.clamp(1, 120);
                        }
                    }
                    "keep_last_unsaved" => config.keep_last_unsaved = parts[1] == "1" || parts[1].eq_ignore_ascii_case("true"),
                    "custom_location" => {
                        config.custom_location = if parts[1].trim().is_empty() {
                            None
                        } else {
                            Some(PathBuf::from(parts[1].trim()))
                        };
                    }
                    _ => {}
                }
            }
        }
        config
    }
    #[cfg(target_family = "wasm")]
    {
        let mut config = AutoRecoverConfig::default();
        if let Some(val) = crate::settings::get("autorecover.enabled") {
            config.enabled = val == "1" || val.eq_ignore_ascii_case("true");
        }
        if let Some(val) = crate::settings::get("autorecover.interval-minutes")
            && let Ok(parsed) = u32::from_str_radix(val.trim(), 10)
        {
            config.interval_minutes = parsed.clamp(1, 120);
        }
        if let Some(val) = crate::settings::get("autorecover.keep-last-unsaved") {
            config.keep_last_unsaved = val == "1" || val.eq_ignore_ascii_case("true");
        }
        config
    }
}

/// Save configuration to disk (or browser settings on WASM).
pub fn save_autorecover_config(config: &AutoRecoverConfig) {
    #[cfg(not(target_family = "wasm"))]
    {
        let Some(path) = config_store_path() else { return };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let loc_str = config.custom_location.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let text = format!(
            "enabled\t{}\ninterval_minutes\t{}\nkeep_last_unsaved\t{}\ncustom_location\t{}\n",
            if config.enabled { "1" } else { "0" },
            config.interval_minutes,
            if config.keep_last_unsaved { "1" } else { "0" },
            loc_str
        );
        let _ = std::fs::write(path, text);
    }
    #[cfg(target_family = "wasm")]
    {
        crate::settings::set("autorecover.enabled", if config.enabled { "1" } else { "0" });
        crate::settings::set("autorecover.interval-minutes", &config.interval_minutes.clamp(1, 120).to_string());
        crate::settings::set("autorecover.keep-last-unsaved", if config.keep_last_unsaved { "1" } else { "0" });
    }
}

/// For the scenarios: the AutoRecover settings are the defaults (the file is taken away), so that what one scenario saved (a press of the save page's check box turned them off) is not the next one's start.
#[cfg(feature = "scenarios")]
pub fn reset_config_for_scenarios() {
    #[cfg(not(target_family = "wasm"))]
    if let Some(path) = config_store_path() {
        let _ = std::fs::remove_file(path);
    }
}

/// Get effective directory for AutoRecover files.
pub(crate) fn effective_autorecover_dir(config: &AutoRecoverConfig) -> PathBuf {
    #[cfg(not(target_family = "wasm"))]
    if let Some(custom) = &config.custom_location {
        if custom.is_dir() || std::fs::create_dir_all(custom).is_ok() {
            return custom.clone();
        }
    }
    #[cfg(target_family = "wasm")]
    let _ = config;
    default_autorecover_dir()
}

/// Format file size for human display.
pub(crate) fn format_file_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Format timestamp from seconds.
pub(crate) fn format_timestamp_secs(secs: u64) -> String {
    let lt = ibis_doc_model::date_field::LocalTime::from_seconds(secs as i64);
    format!("{:04}-{:02}-{:02} {:02}:{:02}", lt.year, lt.month, lt.day, lt.hour, lt.minute)
}

/// An entry found in the AutoRecover directory.
#[derive(Clone, Debug)]
pub struct RecoveredFileEntry {
    pub path: PathBuf,
    pub(crate) file_name: String,
    pub(crate) modified_str: String,
    #[allow(dead_code)]
    pub(crate) size_bytes: u64,
    pub(crate) size_str: String,
}

/// What the recovery files of this process were when they were last written (or opened), and the file (`file_id`) each is of. Other processes write in the same folder, and the names begin with the
/// document's name, which two documents may share: a file that is no longer as it is here is another process's by now, and is neither written over nor taken away.
#[cfg(not(target_family = "wasm"))]
static OURS: std::sync::Mutex<Vec<OurFile>> = std::sync::Mutex::new(Vec::new());

#[cfg(not(target_family = "wasm"))]
struct OurFile {
    path: PathBuf,
    file_id: u64,
    stamp: FileStamp,
}

/// The time a file was last written and its length.
#[cfg(not(target_family = "wasm"))]
type FileStamp = (std::time::SystemTime, u64);

#[cfg(not(target_family = "wasm"))]
fn file_stamp(path: &Path) -> Option<FileStamp> {
    let data = std::fs::metadata(path).ok()?;
    Some((data.modified().ok()?, data.len()))
}

/// Whether `path` is still as it was at `stamp`. A drive with FAT keeps the time in steps of 2 seconds (Microsoft's FAT32 File System Specification, DIR_WrtTime), so the time read back later may differ by
/// that much from the one read right after the writing.
#[cfg(not(target_family = "wasm"))]
fn as_it_was(path: &Path, stamp: FileStamp) -> bool {
    const FAT_STEP: std::time::Duration = std::time::Duration::from_secs(2);
    file_stamp(path).is_some_and(|(time, length)| length == stamp.1 && time.duration_since(stamp.0).unwrap_or_else(|earlier| earlier.duration()) <= FAT_STEP)
}

#[cfg(not(target_family = "wasm"))]
fn ours() -> std::sync::MutexGuard<'static, Vec<OurFile>> {
    OURS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Remember `path` as it is now as the recovery file of `file_id`.
#[cfg(not(target_family = "wasm"))]
fn remember(path: &Path, file_id: u64) {
    let mut ours = ours();
    ours.retain(|f| f.path != path);
    if let Some(stamp) = file_stamp(path) {
        ours.push(OurFile { path: path.to_path_buf(), file_id, stamp });
    }
}

/// Whether the recovery file `path` is there and no other process has written it since this one did. It is no longer remembered.
#[cfg(not(target_family = "wasm"))]
fn forget_ours(path: &Path) -> bool {
    let known = {
        let mut ours = ours();
        ours.iter().position(|f| f.path == path).map(|at| ours.swap_remove(at).stamp)
    };
    match known {
        Some(stamp) => as_it_was(path, stamp),
        None => path.exists(),
    }
}

/// Take the recovery file `path` away, if it is still this process's.
#[cfg(not(target_family = "wasm"))]
fn remove_ours(path: &Path) {
    if forget_ours(path) {
        let _ = std::fs::remove_file(path);
    }
}

/// A name `<before><number><after>` in `dir` that no file has, from `number` on, and the file made (empty) in the same step: two processes, or two windows, never get the same one.
#[cfg(not(target_family = "wasm"))]
fn claim_free_name(dir: &Path, before: &str, number: u64, after: &str) -> std::io::Result<PathBuf> {
    let mut number = number;
    loop {
        let path = dir.join(format!("{before}{number}{after}"));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            // (Windows says "access denied" for a folder of that name.)
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists || path.exists() => number += 1,
            Err(error) => return Err(error),
        }
    }
}

/// Whether the name of `path` is `<before><number><after>`.
#[cfg(not(target_family = "wasm"))]
fn numbered(path: &Path, before: &str, after: &str) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    name.strip_prefix(before).and_then(|rest| rest.strip_suffix(after)).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The recovery files (`.docx`, `.xlsx`, `.pptx`) in the AutoRecover folder `dir`, the newest name first. (An empty one is a name taken for a snapshot that is being written.)
#[cfg(not(target_family = "wasm"))]
pub fn scan_recovered_files(dir: &Path) -> Vec<RecoveredFileEntry> {
    let mut entries = Vec::new();
    let Ok(read_dir) = std::fs::read_dir(dir) else { return entries };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.is_file() && path.extension().and_then(|e| e.to_str()).is_some_and(ibis_formats::document_types::is_editable_core_extension) {
            let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let metadata = entry.metadata().ok();
            let size_bytes = metadata.as_ref().map(|m| m.len()).unwrap_or(0);
            if size_bytes == 0 {
                continue;
            }
            let modified_str = metadata
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| format_timestamp_secs(d.as_secs()))
                .unwrap_or_else(|| "-".to_string());
            entries.push(RecoveredFileEntry { path, file_name, modified_str, size_bytes, size_str: format_file_size(size_bytes) });
        }
    }
    entries.sort_by(|a, b| b.path.cmp(&a.path));
    entries
}

/// Convert browser IndexedDB snapshot metadata `(file_name, modified_ms, size_bytes)` into sidebar entries.
#[cfg(target_family = "wasm")]
fn wasm_recovered_entries(items: Vec<(String, u64, u64)>) -> Vec<RecoveredFileEntry> {
    items
        .into_iter()
        .filter(|(name, _, _)| {
            Path::new(name)
                .extension()
                .is_some_and(|ext| ["docx", "xlsx", "pptx"].iter().any(|e| ext.eq_ignore_ascii_case(e)))
        })
        .map(|(file_name, modified_ms, size_bytes)| {
            let modified_str = if modified_ms > 0 {
                format_timestamp_secs(modified_ms / 1000)
            } else {
                "-".to_string()
            };
            RecoveredFileEntry {
                path: PathBuf::from(&file_name),
                file_name,
                modified_str,
                size_bytes,
                size_str: format_file_size(size_bytes),
            }
        })
        .collect()
}

/// The settings panel's state.
pub struct AutoRecoverSettingsPanel {
    pub enabled: bool,
    pub interval_input: Entity<InputState>,
    pub keep_last_unsaved: bool,
    pub(crate) location_input: Entity<InputState>,
    pub disable_for_this_file: bool,
    pub message: String,
}

/// The recovery panel's state.
pub struct RecoverUnsavedPanel {
    pub entries: Vec<RecoveredFileEntry>,
    pub(crate) message: String,
}

/// How often (ms) the timer looks whether a snapshot is due.
const TICK_MS: u64 = 30_000;

impl BaseEditor {
    /// The extension of the snapshot of the open file.
    fn autorecover_extension(&self) -> &'static str {
        self.format_info().extension
    }

    /// Returns `true` when AutoRecover snapshots must not be persisted to disk
    /// (decrypted `.age`/OpenPGP envelopes or `Restricted` / `読後廃棄` / `持出禁止` / `機密性3` / `TLP:RED`).
    pub(crate) fn should_skip_autorecover_for_doc(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        let path = self.path.as_deref().or_else(|| self.file_name.as_deref().map(Path::new));
        #[cfg(target_family = "wasm")]
        let path = self.file_name.as_deref().map(Path::new);
        should_skip_autorecover(
            path,
            self.sensitivity_label.as_ref(),
            self.opened_from_encrypted_envelope,
        )
    }

    /// A snapshot of the open file in the AutoRecover folder (`<name>_autorecover_<number>.<ext>`, the same file each time). The number is the first free one: a file of that name may be what an
    /// earlier run left when it crashed, or another process's.
    #[cfg(not(target_family = "wasm"))]
    pub fn write_autorecover_snapshot(&mut self) -> Result<PathBuf, String> {
        if self.should_skip_autorecover_for_doc() {
            self.cleanup_active_autorecover_file();
            return Err("autorecover disabled for protected/restricted document".to_string());
        }
        let (stem, _) = self.name_parts();
        let config = load_autorecover_config();
        let dir = effective_autorecover_dir(&config);
        let _ = std::fs::create_dir_all(&dir);
        let (before, after) = (format!("{stem}_autorecover_"), format!(".{}", self.autorecover_extension()));
        // The file written last time (by another window of the same file too), if it is still as this process left it.
        let last = ours().iter().find(|f| f.file_id == self.file_id && f.path.parent() == Some(dir.as_path()) && numbered(&f.path, &before, &after) && as_it_was(&f.path, f.stamp)).map(|f| f.path.clone());
        let (target, claimed) = match last {
            Some(path) => (path, false),
            None => (claim_free_name(&dir, &before, self.file_id, &after).map_err(|e| crate::i18n::format("file.cannot-write", &[("path", &dir.display()), ("error", &e)]))?, true),
        };
        // save-entry-ok: the automatic recovery copy (no name the user chose, and it is not the file)
        if let Err(error) = self.copy_to(&target) {
            if claimed {
                let _ = std::fs::remove_file(&target);
            }
            return Err(error);
        }
        remember(&target, self.file_id);
        // The snapshot of this very file under another name (the folder or the document's name changed) is older than this one. That of a file the window showed before is left.
        if let Some(before) = self.active_autorecover_file.replace(target.clone()).filter(|before| *before != target)
            && ours().iter().any(|f| f.path == before && f.file_id == self.file_id)
        {
            remove_ours(&before);
        }
        self.last_autorecover_ms = crate::clock::unix_millis();
        Ok(target)
    }

    /// Write an AutoRecover snapshot to the standalone browser's IndexedDB (`ibisoffice-autorecover`).
    #[cfg(target_family = "wasm")]
    pub fn write_autorecover_snapshot_web(&mut self, cx: &mut Context<Self>) -> Result<String, String> {
        if !wasm_autorecover_active() {
            return Err(text("shell.autorecover.wasm").to_string());
        }
        if self.should_skip_autorecover_for_doc() {
            self.cleanup_active_autorecover_file();
            return Err("autorecover disabled for protected/restricted document".to_string());
        }
        if !self.has_document
            || !matches!(self.kind(), ibis_formats::Kind::Document | ibis_formats::Kind::Workbook | ibis_formats::Kind::Presentation)
        {
            return Err(text("_shell.this-file-cannot-be-saved-yet").to_string());
        }
        if self.is_csv_streaming {
            return Err(text("file.csv-loading-blocked").to_string());
        }
        if self.is_foreign_read_only() {
            return Err(self.foreign_read_only_message().to_string());
        }
        if let Some(why) = crate::format::with_format!(self, save_refused(self)) {
            return Err(why);
        }
        let (stem, _) = self.name_parts();
        let name = format!("{stem}_autorecover_{}.{}", self.file_id, self.autorecover_extension());
        let source = self.source.clone().ok_or_else(|| text("_shell.this-file-cannot-be-saved-yet").to_string())?;
        let bytes = source.save(&self.presentation_for_save(), ibis_formats::SaveOptions::default()).map_err(|e| e.to_string())?;
        let (bytes, _) = self.without_signatures(bytes, true);
        let bytes = match &self.protection_password {
            Some(password) => crate::save::protect(&bytes, password)?,
            None => bytes,
        };
        let now_ms = crate::clock::unix_millis();
        self.active_autorecover_file = Some(PathBuf::from(&name));
        self.last_autorecover_ms = now_ms;
        let name_for_put = name.clone();
        cx.spawn(async move |this, cx| {
            if let Err(err) = crate::web::autorecover_put(&name_for_put, &bytes, now_ms).await {
                let _ = this.update(cx, |editor, cx| editor.tell_save_failure(&err, cx));
            }
        })
        .detach();
        Ok(name)
    }

    /// The timer's look: a snapshot when it is on, this file has edits not saved and the interval has passed. Whether it
    /// wrote one.
    #[cfg(not(target_family = "wasm"))]
    pub fn autorecover_tick(&mut self, now_ms: u64) -> bool {
        self.autorecover_tick_result(now_ms).is_ok_and(|wrote| wrote)
    }

    /// `autorecover_tick`, with the reason when the snapshot could not be written. The next try is a whole interval later (the failure is not tried, and told, again at
    /// every look of the timer).
    #[cfg(not(target_family = "wasm"))]
    pub fn autorecover_tick_result(&mut self, now_ms: u64) -> Result<bool, String> {
        if self.should_skip_autorecover_for_doc() {
            self.cleanup_active_autorecover_file();
            return Ok(false);
        }
        let config = load_autorecover_config();
        let doc_freq = crate::format::with_format!(self, autorecover_minutes(self));
        if !config.enabled || self.autorecover_off || doc_freq == Some(0) || !self.has_document || self.is_recovered || !self.document.can_undo() {
            return Ok(false);
        }
        let interval_minutes = doc_freq.filter(|&f| f > 0).unwrap_or(config.interval_minutes);
        if now_ms.saturating_sub(self.last_autorecover_ms) < u64::from(interval_minutes) * 60_000 {
            return Ok(false);
        }
        match self.write_autorecover_snapshot() {
            Ok(_) => Ok(true),
            Err(error) => {
                self.last_autorecover_ms = now_ms;
                Err(error)
            }
        }
    }

    #[cfg(target_family = "wasm")]
    fn autorecover_tick_result_web(&mut self, now_ms: u64, cx: &mut Context<Self>) -> Result<bool, String> {
        if !wasm_autorecover_active() {
            return Ok(false);
        }
        if self.should_skip_autorecover_for_doc() {
            self.cleanup_active_autorecover_file();
            return Ok(false);
        }
        let config = load_autorecover_config();
        let doc_freq = crate::format::with_format!(self, autorecover_minutes(self));
        if !config.enabled
            || self.autorecover_off
            || doc_freq == Some(0)
            || !self.has_document
            || self.is_recovered
            || !self.document.can_undo()
            || !matches!(self.kind(), ibis_formats::Kind::Document | ibis_formats::Kind::Workbook | ibis_formats::Kind::Presentation)
        {
            return Ok(false);
        }
        let interval_minutes = doc_freq.filter(|&f| f > 0).unwrap_or(config.interval_minutes);
        if now_ms.saturating_sub(self.last_autorecover_ms) < u64::from(interval_minutes) * 60_000 {
            return Ok(false);
        }
        match self.write_autorecover_snapshot_web(cx) {
            Ok(_) => Ok(true),
            Err(error) => {
                self.last_autorecover_ms = now_ms;
                Err(error)
            }
        }
    }

    /// What the timer does at each look: check every tab in this window so moved/background tabs keep
    /// receiving a single snapshot per interval without duplicate timers (`K0214` Q42).
    pub fn autorecover_tick_told(&mut self, now_ms: u64, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            let doc_ids: Vec<u64> = self.tabs.iter().map(|t| t.document_id).collect();
            let mut first_err: Option<String> = None;
            for doc_id in doc_ids {
                if let Some(Err(error)) = self.with_tab_active(doc_id, |this| this.autorecover_tick_result(now_ms)) {
                    if first_err.is_none() {
                        first_err = Some(error);
                    }
                }
            }
            if let Some(error) = first_err {
                self.tell_save_failure(&error, cx);
            }
        }
        #[cfg(target_family = "wasm")]
        if let Err(error) = self.autorecover_tick_result_web(now_ms, cx) {
            self.tell_save_failure(&error, cx);
        }
    }

    /// Start the timer of this window (once per window, never duplicated across tabs or tab transfers; `K0214` Q42):
    /// every half minute it looks whether a snapshot is due.
    pub(crate) fn start_autorecover_timer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.window_autorecover_timer_started || cfg!(feature = "scenarios") {
            return;
        }
        #[cfg(target_family = "wasm")]
        if !wasm_autorecover_active() {
            return;
        }
        self.window_autorecover_timer_started = true;
        if self.last_autorecover_ms == 0 {
            self.last_autorecover_ms = crate::clock::unix_millis();
        }
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(TICK_MS)).await;
                // A snapshot that could not be written is told like any failed save (the file is not in the AutoRecover folder: a crash would lose the edits).
                if this.update(cx, |this, cx| this.autorecover_tick_told(crate::clock::unix_millis(), cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The snapshot goes when the file is saved (or its recovery is dismissed).
    pub fn cleanup_active_autorecover_file(&mut self) {
        #[cfg(not(target_family = "wasm"))]
        if let Some(path) = self.active_autorecover_file.take() {
            remove_ours(&path);
        }
        #[cfg(target_family = "wasm")]
        if let Some(path) = self.active_autorecover_file.take() {
            crate::web::autorecover_delete(&path.to_string_lossy());
        }
    }

    /// Closed without saving: the snapshot stays as `Unsaved_…` when that is asked for (and there are edits), else it goes.
    pub(crate) fn preserve_or_cleanup_autorecover_on_discard(&mut self) {
        if self.should_skip_autorecover_for_doc() {
            self.cleanup_active_autorecover_file();
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let config = load_autorecover_config();
            if let Some(path) = self.active_autorecover_file.take() {
                if !(config.keep_last_unsaved && self.document.can_undo()) {
                    remove_ours(&path);
                } else if forget_ours(&path) {
                    let dir = path.parent().unwrap_or(Path::new("."));
                    let (stem, _) = self.name_parts();
                    // (The snapshot stays where it is if it cannot be moved.)
                    if let Ok(unsaved) = claim_free_name(dir, &format!("Unsaved_{stem}_"), crate::clock::unix_millis(), &format!(".{}", self.autorecover_extension()))
                        && std::fs::rename(&path, &unsaved).is_err()
                    {
                        let _ = std::fs::remove_file(&unsaved);
                    }
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            let config = load_autorecover_config();
            if let Some(path) = self.active_autorecover_file.take() {
                let old_name = path.to_string_lossy().into_owned();
                if wasm_autorecover_active() && config.keep_last_unsaved && self.document.can_undo() {
                    let (stem, _) = self.name_parts();
                    let now_ms = crate::clock::unix_millis();
                    let unsaved = format!("Unsaved_{stem}_{now_ms}.{}", self.autorecover_extension());
                    crate::web::autorecover_rename(&old_name, &unsaved, now_ms);
                } else {
                    crate::web::autorecover_delete(&old_name);
                }
            }
        }
    }

    /// Dismiss the banner: the file is no longer a recovered one, its snapshot goes.
    pub(crate) fn dismiss_recovery_banner(&mut self, cx: &mut Context<Self>) {
        self.is_recovered = false;
        self.cleanup_active_autorecover_file();
        cx.notify();
    }

    /// The band over a recovered file: save it under a name, or let it go.
    pub fn render_recovery_banner(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.is_recovered {
            return None;
        }
        Some(
            h_flex()
                .id("autorecover-banner")
                .w_full()
                .py_1()
                .px_3()
                .bg(rgb(0xfff8e1))
                .border_b_1()
                .border_color(rgb(0xffd54f))
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(Icon::new(Material("history")).size(px(18.)).text_color(rgb(0xd97706)))
                        .child(div().text_xs().font_weight(FontWeight::MEDIUM).text_color(rgb(0x5d4037)).child(text("shell.autorecover.banner"))),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(crate::chrome::primary_button("autorecover-banner-save-as").xsmall().label(text("shell.autorecover.save-as")).on_click(cx.listener(|this, _, window, cx| this.save_as(&crate::actions::SaveAs, window, cx))))
                        .child(Button::new("autorecover-banner-dismiss").ghost().xsmall().label(text("shell.autorecover.discard")).on_click(cx.listener(|this, _, _, cx| this.dismiss_recovery_banner(cx)))),
                )
                .into_any_element(),
        )
    }

    // ---- 自動回復の設定 -------------------------------------------------------------------------------------

    /// ツール > 自動回復の設定…: the panel, with the settings now in force.
    pub fn open_autorecover_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let config = load_autorecover_config();
        let doc_freq = crate::format::with_format!(self, autorecover_minutes(self));
        let interval_val = doc_freq.filter(|&f| f > 0).unwrap_or(config.interval_minutes);
        let location = config.custom_location.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| default_autorecover_dir().to_string_lossy().into_owned());
        let interval_input = cx.new(|cx| InputState::new(window, cx).default_value(interval_val.to_string()));
        let location_input = cx.new(|cx| InputState::new(window, cx).default_value(location));
        let disable_for_this_file = self.autorecover_off || doc_freq == Some(0);
        self.autorecover_settings = Some(AutoRecoverSettingsPanel { enabled: config.enabled, interval_input, keep_last_unsaved: config.keep_last_unsaved, location_input, disable_for_this_file, message: String::new() });
        self.recover_unsaved = None;
        self.sidebar_open = true;
        cx.notify();
    }

    /// Keep the settings in the panel: the file, and this file's own switch.
    pub fn save_autorecover_settings(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.autorecover_settings.as_ref() else { return };
        let (interval, location) = (panel.interval_input.read(cx).value().trim().to_string(), panel.location_input.read(cx).value().trim().to_string());
        let (enabled, keep_last_unsaved, disable) = (panel.enabled, panel.keep_last_unsaved, panel.disable_for_this_file);
        let message = |this: &mut Self, m: String| {
            if let Some(p) = this.autorecover_settings.as_mut() {
                p.message = m;
            }
        };
        let interval_minutes = match interval.parse::<u32>() {
            Ok(v) if (1..=120).contains(&v) => v,
            _ => {
                message(self, text("shell.autorecover.error-interval").to_string());
                return cx.notify();
            }
        };
        #[cfg(not(target_family = "wasm"))]
        let custom_location = if location.is_empty() || location == default_autorecover_dir().to_string_lossy() {
            None
        } else {
            let path = PathBuf::from(&location);
            if let Err(e) = std::fs::create_dir_all(&path) {
                message(self, format!("{}: {e}", text("shell.autorecover.error-path")));
                return cx.notify();
            }
            Some(path)
        };
        #[cfg(target_family = "wasm")]
        let custom_location = {
            let _ = location;
            None
        };
        save_autorecover_config(&AutoRecoverConfig { enabled, interval_minutes, keep_last_unsaved, custom_location });
        self.autorecover_off = disable;
        // A file that keeps its own interval (a document's) takes it too: 0 turns the snapshots off for this file.
        crate::format::with_format!(self, set_autorecover_minutes(self, if disable { 0 } else { interval_minutes }, cx));
        message(self, text("shell.autorecover.saved").to_string());
        cx.notify();
    }

    pub fn autorecover_settings_panel(&mut self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let panel = self.autorecover_settings.as_ref()?;
        let (enabled, keep, disable, message) = (panel.enabled, panel.keep_last_unsaved, panel.disable_for_this_file, panel.message.clone());
        let (interval_input, location_input) = (panel.interval_input.clone(), panel.location_input.clone());
        let check = |id: &'static str, on: bool, label: &'static str, set: fn(&mut AutoRecoverSettingsPanel)| {
            crate::chrome::checkbox_row("", [crate::chrome::checkbox_button(id,text(label),on,false,cx.listener(move |this, _, _, cx| {
                if let Some(p) = this.autorecover_settings.as_mut() {
                    set(p);
                }
                cx.notify();
            }))])
        };
        let body = v_flex()
            .gap(px(10.))
            .p(px(12.))
            .p_0().child(check("autorecover-enabled", enabled, "shell.autorecover.enable", |p| p.enabled = !p.enabled))
            .child(crate::chrome::text_field_row(text("shell.autorecover.minutes"), crate::chrome::text_field(&interval_input).unit(text("field.minutes"),px(28.)).spinner("autorecover-interval", crate::chrome::SpinnerSpec::new(1.0, 3).range(1.0, 120.0).integer_only(), cx, |_, _, _, _| {})))
            .child(check("autorecover-keep", keep, "shell.autorecover.keep", |p| p.keep_last_unsaved = !p.keep_last_unsaved))
            .when(cfg!(not(target_family = "wasm")), |el| {
                el.child(
                    v_flex()
                        .gap(px(4.))
                        .child(crate::chrome::text_field_row(text("shell.autorecover.location"), crate::chrome::text_field(&location_input).full_width().path_picker("autorecover-browse",crate::chrome::PathMode::Folder,Vec::new(),cx,|_,_,_,_|{})))
                        .child(crate::chrome::action_button("autorecover-reset").small().w(px(160.)).self_start().label(text("shell.autorecover.reset-location")).on_click(cx.listener(|this, _, window, cx| {
                            let default = default_autorecover_dir().to_string_lossy().into_owned();
                            if let Some(p) = this.autorecover_settings.as_ref() {
                                p.location_input.update(cx, |input, cx| input.set_value(default, window, cx));
                            }
                            cx.notify();
                        }))),
                )
            })
            .child(check("autorecover-disable", disable, "shell.autorecover.disable-file", |p| p.disable_for_this_file = !p.disable_for_this_file))
            .child(crate::chrome::action_button("autorecover-now").w(px(160.)).self_start().label(text("shell.autorecover.save-now")).on_click(cx.listener(|this, _, _, cx| {
                #[cfg(not(target_family = "wasm"))]
                let m = match this.write_autorecover_snapshot() {
                    Ok(path) => format!("{} ({})", text("shell.autorecover.now-done"), path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                    Err(e) => format!("{}: {e}", text("shell.autorecover.now-failed")),
                };
                #[cfg(target_family = "wasm")]
                let m = match this.write_autorecover_snapshot_web(cx) {
                    Ok(name) => format!("{} ({name})", text("shell.autorecover.now-done")),
                    Err(e) => format!("{}: {e}", text("shell.autorecover.now-failed")),
                };
                if let Some(p) = this.autorecover_settings.as_mut() {
                    p.message = m;
                }
                cx.notify();
            })))
            .when(!message.is_empty(), |el| el.child(div().p(px(8.)).rounded_md().bg(cx.theme().accent.opacity(0.1)).text_sm().text_color(cx.theme().accent).child(message)))
            ;
        let panel_terminal_actions = crate::chrome::action_bar()
                    .action(crate::chrome::ActionDefinition::new("autorecover-save", text("shell.autorecover.save"), crate::chrome::ActionButtonKind::Primary).on_click(cx.listener(|this, _, _, cx| this.save_autorecover_settings(cx))))
                    .action(crate::chrome::ActionDefinition::new("autorecover-cancel", text("_shell.cancel"), crate::chrome::ActionButtonKind::Normal).on_click(cx.listener(|this, _, w, cx| {
                        this.autorecover_settings = None;
                        this.close_dialog(w, cx);
                    })));
        Some(SidebarPanel::with_footer(text("shell.autorecover.settings-title"), body.into_any_element(), panel_terminal_actions))
    }

    // ---- 未保存のファイルの回復 -----------------------------------------------------------------------------

    /// ファイル > 未保存のファイルの回復…: the panel, with what the AutoRecover folder holds.
    pub fn open_recover_unsaved(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            let entries = scan_recovered_files(&effective_autorecover_dir(&load_autorecover_config()));
            self.recover_unsaved = Some(RecoverUnsavedPanel { entries, message: String::new() });
            self.autorecover_settings = None;
            self.sidebar_open = true;
            cx.notify();
        }
        #[cfg(target_family = "wasm")]
        {
            if !wasm_autorecover_active() {
                self.recover_unsaved = Some(RecoverUnsavedPanel {
                    entries: Vec::new(),
                    message: text("shell.autorecover.wasm").to_string(),
                });
                self.autorecover_settings = None;
                self.sidebar_open = true;
                cx.notify();
                return;
            }
            self.recover_unsaved = Some(RecoverUnsavedPanel { entries: Vec::new(), message: String::new() });
            self.autorecover_settings = None;
            self.sidebar_open = true;
            cx.notify();
            cx.spawn(async move |this, cx| {
                let items = crate::web::autorecover_list().await;
                let entries = wasm_recovered_entries(items);
                let _ = this.update(cx, |editor, cx| {
                    if let Some(panel) = editor.recover_unsaved.as_mut() {
                        panel.entries = entries;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Open the recovery file `index` of the panel: untitled (saving asks for a name), with the banner.
    pub fn open_recovered_entry(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.recover_unsaved.as_ref().and_then(|p| p.entries.get(index)).cloned() else { return };
        #[cfg(not(target_family = "wasm"))]
        match crate::read_file::read_file(&entry.path) {
            Ok(loaded) => {
                if loaded.structured_preview {
                    if let Some(panel) = self.recover_unsaved.as_mut() {
                        panel.message = text("structured-preview.read-only").to_string();
                    }
                    cx.notify();
                    return;
                }
                if let Some((format, _)) = &loaded.foreign_original {
                    if let Some(panel) = self.recover_unsaved.as_mut() {
                        panel.message = format.read_only_message().to_string();
                    }
                    cx.notify();
                    return;
                }
                let name: SharedString = crate::i18n::format("shell.autorecover.recovered-name", &[("file_name", &entry.file_name)]).into();
                self.load(loaded.presentation, name, window, cx);
                self.set_loaded_source(loaded.source);
                self.path = None;
                self.is_recovered = true;
                remember(&entry.path, self.file_id);
                self.active_autorecover_file = Some(entry.path);
                self.recover_unsaved = None;
                self.set_status(text("shell.autorecover.opened").to_string(), cx);
            }
            Err(err) => {
                if let Some(p) = self.recover_unsaved.as_mut() {
                    p.message = format!("{}: {}", text("shell.autorecover.open-failed"), crate::read_file::readable(&err));
                }
                cx.notify();
            }
        }
        #[cfg(target_family = "wasm")]
        {
            if !wasm_autorecover_active() {
                if let Some(p) = self.recover_unsaved.as_mut() {
                    p.message = text("shell.autorecover.wasm").to_string();
                }
                cx.notify();
                return;
            }
            cx.spawn_in(window, async move |this, cx| {
                let fetched = crate::web::autorecover_get(&entry.file_name).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    let bytes = match fetched {
                        Ok(Some(bytes)) => bytes,
                        Ok(None) => {
                            if let Some(p) = this.recover_unsaved.as_mut() {
                                p.message = text("shell.autorecover.empty").to_string();
                            }
                            cx.notify();
                            return;
                        }
                        Err(err) => {
                            if let Some(p) = this.recover_unsaved.as_mut() {
                                p.message = format!("{}: {err}", text("shell.autorecover.open-failed"));
                            }
                            cx.notify();
                            return;
                        }
                    };
                    let recovered_name = crate::i18n::format("shell.autorecover.recovered-name", &[("file_name", &entry.file_name)]);
                    let mut plain = bytes;
                    let mut active_password = None;
                    if ibis_formats::is_encrypted(&plain) {
                        if let Some(pw) = this.protection_password.clone()
                            && let Ok(decrypted) = ibis_formats::decrypt(&plain, &pw)
                        {
                            plain = decrypted;
                            active_password = Some(pw);
                        } else {
                            this.web.local_file_handle = wasm_bindgen::JsValue::UNDEFINED;
                            this.is_recovered = true;
                            this.active_autorecover_file = Some(entry.path);
                            this.recover_unsaved = None;
                            this.open_web_document_with_password(
                                recovered_name,
                                plain,
                                crate::editor::WebDocumentOrigin::Other,
                                wasm_bindgen::JsValue::UNDEFINED,
                                None,
                                window,
                                cx,
                            )
                            .detach();
                            return;
                        }
                    }
                    match ibis_formats::open(plain) {
                        Ok(opened) => {
                            let name: SharedString = recovered_name.into();
                            this.load(opened.presentation, name, window, cx);
                            this.set_loaded_source(std::sync::Arc::new(opened.source));
                            this.protection_password = active_password;
                            this.web.local_file_handle = wasm_bindgen::JsValue::UNDEFINED;
                            this.is_recovered = true;
                            this.active_autorecover_file = Some(entry.path);
                            this.recover_unsaved = None;
                            this.set_status(text("shell.autorecover.opened").to_string(), cx);
                        }
                        Err(err) => {
                            if let Some(p) = this.recover_unsaved.as_mut() {
                                p.message = format!("{}: {}", text("shell.autorecover.open-failed"), crate::fixed_layout::readable(&err.to_string()));
                            }
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
        }
    }

    pub(crate) fn delete_recovered_entry(&mut self, index: usize, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            if let Some(path) = self.recover_unsaved.as_ref().and_then(|p| p.entries.get(index)).map(|e| e.path.clone()) {
                let _ = std::fs::remove_file(path);
            }
            let entries = scan_recovered_files(&effective_autorecover_dir(&load_autorecover_config()));
            if let Some(p) = self.recover_unsaved.as_mut() {
                p.entries = entries;
                p.message = text("shell.autorecover.deleted").to_string();
            }
            cx.notify();
        }
        #[cfg(target_family = "wasm")]
        {
            if let Some(p) = self.recover_unsaved.as_mut() {
                if index < p.entries.len() {
                    let removed = p.entries.remove(index);
                    crate::web::autorecover_delete(&removed.file_name);
                    p.message = text("shell.autorecover.deleted").to_string();
                }
            }
            cx.notify();
        }
    }

    pub fn recover_unsaved_panel(&mut self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let panel = self.recover_unsaved.as_ref()?;
        let (entries, message) = (panel.entries.clone(), panel.message.clone());
        let body = v_flex()
            .gap(px(12.))
            .p(px(12.))
            .p_0().child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_sm().font_weight(FontWeight::BOLD).child(format!("{} ({})", text("shell.autorecover.recover-title"), entries.len())))
,
            )
            .when(!message.is_empty(), |el| el.child(div().p(px(8.)).rounded_md().bg(cx.theme().accent.opacity(0.1)).text_sm().text_color(cx.theme().accent).child(message)))
            .when(entries.is_empty(), |el| el.child(div().p(px(16.)).text_sm().text_color(cx.theme().muted_foreground).child(text("shell.autorecover.empty"))))
            .children(entries.iter().enumerate().map(|(idx, entry)| {
                v_flex()
                    .id(("recovered-item", idx))
                    .p(px(8.))
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .gap(px(6.))
                    .child(div().text_sm().font_weight(FontWeight::BOLD).child(entry.file_name.clone()))
                    .child(h_flex().justify_between().text_sm().text_color(cx.theme().muted_foreground).child(entry.modified_str.clone()).child(entry.size_str.clone()))
                    .child(
                        h_flex()
                            .justify_end().w_full()
                            .gap(px(6.))
                            .child(crate::chrome::action_button(("recover-open", idx)).small().label(text("shell.autorecover.open")).on_click(cx.listener(move |this, _, window, cx| this.open_recovered_entry(idx, window, cx))))
                            .child(crate::chrome::destructive_button(("recover-delete", idx),cx).small().label(text("_shell.delete")).on_click(cx.listener(move |this, _, _, cx| this.delete_recovered_entry(idx, cx)))),
                    )
            }));
        let footer = crate::chrome::action_bar()
            .action(crate::chrome::ActionDefinition::new("recover-refresh", text("shell.autorecover.refresh"), crate::chrome::ActionButtonKind::Normal)
                .on_click(cx.listener(|this, _, _, cx| this.open_recover_unsaved(cx))))

            .action(crate::chrome::dialog_cancel_definition(cx));
        Some(SidebarPanel::with_footer(text("shell.autorecover.recover-title"), body.into_any_element(), footer))
    }
}

/// Returns `true` when AutoRecover snapshots and `Unsaved_*` retention must be skipped
/// for confidential/restricted documents or encrypted `.age`/OpenPGP envelopes.
pub(crate) fn should_skip_autorecover(
    path: Option<&Path>,
    label: Option<&ibis_formats::sensitivity::SensitivityLabel>,
    opened_from_encrypted_envelope: bool,
) -> bool {
    crate::recent_files::should_omit_from_recent(
        path.unwrap_or_else(|| Path::new("")),
        label,
        opened_from_encrypted_envelope,
    )
}

#[cfg(test)]
mod autorecover_dlp_tests {
    use super::should_skip_autorecover;
    use ibis_formats::sensitivity::SensitivityLabel;
    use std::path::Path;

    #[test]
    fn skips_autorecover_for_encrypted_envelopes_and_restricted_labels() {
        assert!(should_skip_autorecover(Some(Path::new("/tmp/plain.docx")), None, true));
        assert!(should_skip_autorecover(None, None, true));
        assert!(should_skip_autorecover(Some(Path::new("/tmp/secret.docx.age")), None, false));
        assert!(should_skip_autorecover(Some(Path::new("/tmp/secret.pdf.gpg")), None, false));
        assert!(should_skip_autorecover(Some(Path::new("/tmp/secret.xlsx.pgp")), None, false));

        assert!(should_skip_autorecover(Some(Path::new("/tmp/[TLP:RED]_brief.docx")), None, false));
        assert!(should_skip_autorecover(Some(Path::new("/tmp/[読後廃棄]_notes.docx")), None, false));
        assert!(should_skip_autorecover(Some(Path::new("/tmp/持出禁止_plan.xlsx")), None, false));
        assert!(should_skip_autorecover(Some(Path::new("/tmp/[機密性3]_memo.docx")), None, false));

        let restricted = SensitivityLabel::from_name("極秘");
        assert!(should_skip_autorecover(None, Some(&restricted), false));
        assert!(should_skip_autorecover(Some(Path::new("/tmp/report.docx")), Some(&restricted), false));

        let mut tagged = SensitivityLabel::from_name("社内限り");
        tagged.tags = vec!["読後廃棄".to_string()];
        assert!(should_skip_autorecover(Some(Path::new("/tmp/doc.docx")), Some(&tagged), false));
    }

    #[test]
    fn allows_autorecover_for_public_and_internal_documents() {
        assert!(!should_skip_autorecover(None, None, false));
        assert!(!should_skip_autorecover(Some(Path::new("/tmp/draft.docx")), None, false));

        let internal = SensitivityLabel::from_name("社内限り");
        assert!(!should_skip_autorecover(Some(Path::new("/tmp/notes.xlsx")), Some(&internal), false));
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    /// Many at once never get the same name, and a name that is there is passed over.
    #[test]
    fn a_name_is_given_once() {
        let dir = std::env::temp_dir().join(format!("ibis-autorecover-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("A_autorecover_3.docx"), b"left").unwrap();
        let got: Vec<std::path::PathBuf> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8).map(|_| scope.spawn(|| (0..25).map(|_| super::claim_free_name(&dir, "A_autorecover_", 1, ".docx").unwrap()).collect::<Vec<_>>())).collect();
            threads.into_iter().flat_map(|t| t.join().unwrap()).collect()
        });
        let different: std::collections::HashSet<_> = got.iter().collect();
        assert_eq!((got.len(), different.len()), (200, 200));
        assert_eq!(std::fs::read(dir.join("A_autorecover_3.docx")).unwrap(), b"left");
        assert!(dir.join("A_autorecover_201.docx").exists() && !dir.join("A_autorecover_202.docx").exists());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(super::claim_free_name(&dir, "A_", 1, ".docx").is_err(), "a folder that is not there is told, not waited for");
    }

    /// A time rounded as FAT does is still the same writing; another length or a later writing is not.
    #[test]
    fn a_file_of_ours_is_known_again() {
        let path = std::env::temp_dir().join(format!("ibis-autorecover-stamp-{}", std::process::id()));
        std::fs::write(&path, b"four").unwrap();
        let (time, length) = super::file_stamp(&path).unwrap();
        let moved = |by: u64| (time - std::time::Duration::from_secs(by), length);
        assert!(super::as_it_was(&path, (time, length)) && super::as_it_was(&path, moved(2)) && super::as_it_was(&path, (time + std::time::Duration::from_secs(2), length)));
        assert!(!super::as_it_was(&path, moved(3)) && !super::as_it_was(&path, (time, length + 1)));
        let _ = std::fs::remove_file(&path);
        assert!(!super::as_it_was(&path, (time, length)));
    }
}
