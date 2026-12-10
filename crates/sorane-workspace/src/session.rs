// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Workspace session persistence (Vault-keyed layout & tab restore),
//! daily note date formatting, and safe Vault-relative note path resolution.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::{
    DEFAULT_LEFT_SIDEBAR_WIDTH, DEFAULT_RIGHT_SIDEBAR_WIDTH, LeftPanelKind, RightPanelKind,
};

#[cfg(not(target_family = "wasm"))]
const SESSION_FILE_NAME: &str = "sorane-workspace-session.json";
const MAX_VAULT_SESSIONS: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedTab {
    pub path: PathBuf,
    #[cfg(target_os = "macos")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bookmark: Option<String>,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedPane {
    pub tabs: Vec<PersistedTab>,
    #[serde(default)]
    pub active_tab: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceSession {
    pub vault_root: Option<PathBuf>,
    #[cfg(target_os = "macos")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_bookmark: Option<String>,
    #[serde(default)]
    pub left_sidebar_open: bool,
    #[serde(default)]
    pub left_panel: LeftPanelKind,
    #[serde(default = "default_left_width")]
    pub left_sidebar_width: f32,
    #[serde(default)]
    pub right_sidebar_open: bool,
    #[serde(default)]
    pub right_panel: RightPanelKind,
    #[serde(default = "default_right_width")]
    pub right_sidebar_width: f32,
    #[serde(default)]
    pub split_ratio: Option<f32>,
    #[serde(default)]
    pub active_pane_index: usize,
    #[serde(default)]
    pub panes: Vec<PersistedPane>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_profile_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_base_view: Option<String>,
    #[serde(default)]
    pub bookmarks: Vec<String>,
}

fn default_left_width() -> f32 {
    DEFAULT_LEFT_SIDEBAR_WIDTH
}

fn default_right_width() -> f32 {
    DEFAULT_RIGHT_SIDEBAR_WIDTH
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct SessionStore {
    last_vault: Option<PathBuf>,
    last_session: Option<WorkspaceSession>,
    #[serde(default)]
    by_vault: BTreeMap<String, WorkspaceSession>,
}

#[cfg(not(target_family = "wasm"))]
fn store_path() -> Option<PathBuf> {
    let base = ibis_office_shell::app_data::base()?;
    Some(base.join("ibisOffice").join(SESSION_FILE_NAME))
}

fn vault_key(root: &Path) -> String {
    #[cfg(not(target_family = "wasm"))]
    {
        root.canonicalize()
            .unwrap_or_else(|_| root.to_path_buf())
            .to_string_lossy()
            .into_owned()
    }
    #[cfg(target_family = "wasm")]
    {
        root.to_string_lossy().into_owned()
    }
}

fn update_store_with_session(store: &mut SessionStore, session: &WorkspaceSession) {
    store.last_vault = session.vault_root.clone();
    store.last_session = Some(session.clone());
    if let Some(root) = session.vault_root.as_deref() {
        store.by_vault.insert(vault_key(root), session.clone());
        while store.by_vault.len() > MAX_VAULT_SESSIONS {
            let Some(oldest) = store.by_vault.keys().next().cloned() else {
                break;
            };
            store.by_vault.remove(&oldest);
        }
    }
}

#[cfg(not(target_family = "wasm"))]
fn load_store(path: &Path) -> SessionStore {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<SessionStore>(&raw).ok())
        .unwrap_or_default()
}

#[cfg(not(target_family = "wasm"))]
fn write_store(path: &Path, store: &SessionStore) {
    let Ok(json) = serde_json::to_string_pretty(store) else {
        return;
    };
    let result = match path.parent() {
        Some(dir) => std::fs::create_dir_all(dir).and_then(|()| std::fs::write(path, json)),
        None => std::fs::write(path, json),
    };
    if let Err(err) = result {
        log::warn!("failed to write workspace session {}: {err}", path.display());
    }
}

#[cfg(target_family = "wasm")]
const WEB_SESSION_STORAGE_KEY: &str = "sorane.workspace.session.v1";

#[cfg(target_family = "wasm")]
fn parse_web_store_json(raw: &str) -> SessionStore {
    if let Ok(store) = serde_json::from_str::<SessionStore>(raw)
        && (store.last_session.is_some()
            || store.last_vault.is_some()
            || !store.by_vault.is_empty())
    {
        return store;
    }
    if let Ok(legacy) = serde_json::from_str::<WorkspaceSession>(raw) {
        let mut store = SessionStore::default();
        update_store_with_session(&mut store, &legacy);
        return store;
    }
    SessionStore::default()
}

#[cfg(target_family = "wasm")]
fn load_web_store() -> SessionStore {
    ibis_office_shell::web::local_storage_get(WEB_SESSION_STORAGE_KEY)
        .map(|raw| parse_web_store_json(&raw))
        .unwrap_or_default()
}

/// Save the latest workspace session (both globally and keyed by `vault_root` when open).
pub fn save_session(session: &WorkspaceSession) {
    #[cfg(not(target_family = "wasm"))]
    if let Some(path) = store_path() {
        save_session_to(&path, session);
    }
    #[cfg(target_family = "wasm")]
    {
        let mut store = load_web_store();
        update_store_with_session(&mut store, session);
        if let Ok(json) = serde_json::to_string(&store) {
            ibis_office_shell::web::local_storage_set(WEB_SESSION_STORAGE_KEY, &json);
        }
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn save_session_to(store_file: &Path, session: &WorkspaceSession) {
    let mut store = load_store(store_file);
    update_store_with_session(&mut store, session);
    write_store(store_file, &store);
}

pub(crate) struct LoadedSession {
    pub session: WorkspaceSession,
    #[cfg(target_os = "macos")]
    pub access: Vec<crate::macos_bookmark::Access>,
}

/// Load the most recent session and activate access before checking saved paths.
pub(crate) fn load_last_session() -> Option<LoadedSession> {
    #[cfg(not(target_family = "wasm"))]
    {
        let path = store_path()?;
        load_last_session_from(&path)
    }
    #[cfg(target_family = "wasm")]
    {
        let store = load_web_store();
        let session = store.last_session?;
        if session.vault_root.is_none()
            && session.panes.iter().all(|p| p.tabs.is_empty())
            && session.selected_profile_path.is_none()
            && session.selected_base_view.is_none()
        {
            return None;
        }
        Some(LoadedSession { session })
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn load_last_session_from(store_file: &Path) -> Option<LoadedSession> {
    let store = load_store(store_file);
    let mut session = store.last_session?;
    #[cfg(target_os = "macos")]
    let access = restore_bookmarks(&mut session);
    prune_missing_paths(&mut session);
    if session.vault_root.is_none() && session.panes.iter().all(|p| p.tabs.is_empty()) {
        return None;
    }
    Some(LoadedSession {
        session,
        #[cfg(target_os = "macos")]
        access,
    })
}

#[cfg(target_os = "macos")]
fn restore_bookmarks(session: &mut WorkspaceSession) -> Vec<crate::macos_bookmark::Access> {
    use crate::macos_bookmark::Access;

    let mut access = Vec::new();
    let mut moved_vault = None;
    if let Some(root) = session.vault_root.as_mut()
        && let Some((path, scope)) = session.vault_bookmark.as_deref().and_then(Access::resolve)
        && path.is_dir()
    {
        if *root != path {
            moved_vault = Some((root.clone(), path.clone()));
            *root = path;
        }
        access.push(scope);
    }
    for tab in session.panes.iter_mut().flat_map(|pane| &mut pane.tabs) {
        if let Some((path, scope)) = tab.bookmark.as_deref().and_then(Access::resolve)
            && path.is_file()
        {
            tab.path = path;
            access.push(scope);
        } else if let Some((old_root, new_root)) = &moved_vault
            && let Ok(relative) = tab.path.strip_prefix(old_root)
        {
            tab.path = new_root.join(relative);
        }
    }
    access
}

/// Load a previously saved session for a specific Vault root (used when switching Vaults).
pub fn load_vault_session(root: &Path) -> Option<WorkspaceSession> {
    #[cfg(not(target_family = "wasm"))]
    {
        let path = store_path()?;
        load_vault_session_from(&path, root)
    }
    #[cfg(target_family = "wasm")]
    {
        let store = load_web_store();
        store.by_vault.get(&vault_key(root)).cloned()
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn load_vault_session_from(store_file: &Path, root: &Path) -> Option<WorkspaceSession> {
    let store = load_store(store_file);
    let mut session = store.by_vault.get(&vault_key(root)).cloned()?;
    prune_missing_paths(&mut session);
    Some(session)
}

/// Return existing recently opened Vault directories from the workspace session store.
pub fn recent_vault_roots() -> Vec<PathBuf> {
    #[cfg(not(target_family = "wasm"))]
    {
        let Some(path) = store_path() else {
            return Vec::new();
        };
        recent_vault_roots_from(&path)
    }
    #[cfg(target_family = "wasm")]
    {
        let store = load_web_store();
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        if let Some(last) = store.last_vault {
            let key = vault_key(&last);
            if seen.insert(key) {
                out.push(last);
            }
        }
        for session in store.by_vault.values() {
            if let Some(root) = session.vault_root.as_ref() {
                let key = vault_key(root);
                if seen.insert(key) {
                    out.push(root.clone());
                }
            }
        }
        out
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn recent_vault_roots_from(store_file: &Path) -> Vec<PathBuf> {
    let store = load_store(store_file);
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    if let Some(last) = store.last_vault
        && last.is_dir()
    {
        let key = vault_key(&last);
        if seen.insert(key) {
            out.push(last);
        }
    }
    for session in store.by_vault.values() {
        if let Some(root) = session.vault_root.as_ref()
            && root.is_dir()
        {
            let key = vault_key(root);
            if seen.insert(key) {
                out.push(root.clone());
            }
        }
    }
    out
}

#[cfg(not(target_family = "wasm"))]
fn prune_missing_paths(session: &mut WorkspaceSession) {
    if session
        .vault_root
        .as_deref()
        .is_some_and(|root| !root.is_dir())
    {
        session.vault_root = None;
    }
    for pane in &mut session.panes {
        pane.tabs.retain(|tab| match tab.path.metadata() {
            Ok(metadata) => metadata.is_file(),
            // Keep the tab so macOS can offer the file picker if access needs renewal.
            Err(error) => cfg!(target_os = "macos") && error.kind() == std::io::ErrorKind::PermissionDenied,
        });
        if pane.tabs.is_empty() {
            pane.active_tab = 0;
        } else if pane.active_tab >= pane.tabs.len() {
            pane.active_tab = pane.tabs.len() - 1;
        }
    }
    session.panes.retain(|p| !p.tabs.is_empty());
    if session.panes.len() < 2 {
        session.split_ratio = None;
    }
    if session.active_pane_index >= session.panes.len() {
        session.active_pane_index = 0;
    }
}

/// Resolve a user-typed note name (e.g. `"design/spec"` or `"Memo.md"`) safely inside `vault_root`.
/// Rejects absolute paths, parent traversal (`..`), empty names, and hidden dotfiles.
pub fn resolve_new_note_path(vault_root: &Path, raw_name: &str) -> Option<PathBuf> {
    let trimmed = raw_name.trim().trim_start_matches('/').trim_end_matches('/');
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let with_ext = if Path::new(trimmed).extension().is_some() {
        trimmed.to_owned()
    } else {
        format!("{trimmed}.md")
    };
    let rel = Path::new(&with_ext);
    let mut clean = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => {
                let s = part.to_str()?;
                if s.is_empty() || s.starts_with('.') {
                    return None;
                }
                clean.push(part);
            }
            _ => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        return None;
    }
    Some(vault_root.join(clean))
}

fn sanitize_vault_relative_segments(raw: &str) -> Option<Vec<String>> {
    let normalized = raw.replace('\\', "/");
    let trimmed = normalized.trim().trim_start_matches('/').trim_end_matches('/');
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let mut parts = Vec::new();
    for segment in trimmed.split('/') {
        let part = segment.trim();
        if part.is_empty() || part == "." || part == ".." || part.starts_with('.') {
            return None;
        }
        if part.contains(':') || part.contains('*') || part.contains('?') || part.contains('"')
            || part.contains('<') || part.contains('>') || part.contains('|')
        {
            return None;
        }
        parts.push(part.to_owned());
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts)
}

/// Resolve a user-typed Markdown note name inside `parent_dir` (relative to `vault_root`, or `""` for root).
/// Always appends `.md` unless the name already ends with `.md` or `.markdown` (case-insensitive),
/// so titles containing dots (e.g. `"v1.2 仕様"`) still become Markdown files.
/// Returns `(vault_relative_slash_path, full_path)`.
pub fn resolve_new_markdown_note_in_dir(
    vault_root: &Path,
    parent_dir: &str,
    raw_name: &str,
) -> Option<(String, PathBuf)> {
    let mut parts = Vec::new();
    let parent_trimmed = parent_dir.trim().trim_matches('/');
    if !parent_trimmed.is_empty() {
        parts.extend(sanitize_vault_relative_segments(parent_trimmed)?);
    }
    let mut note_parts = sanitize_vault_relative_segments(raw_name)?;
    if let Some(last) = note_parts.last_mut() {
        let lower = last.to_ascii_lowercase();
        if !lower.ends_with(".md") && !lower.ends_with(".markdown") {
            last.push_str(".md");
        }
    }
    parts.extend(note_parts);
    let rel = parts.join("/");
    let mut full = vault_root.to_path_buf();
    for part in &parts {
        full.push(part);
    }
    Some((rel, full))
}

/// Resolve a user-typed folder name inside `parent_dir` (relative to `vault_root`, or `""` for root).
/// Returns `(vault_relative_slash_path, full_path)`.
pub fn resolve_new_folder_in_dir(
    vault_root: &Path,
    parent_dir: &str,
    raw_name: &str,
) -> Option<(String, PathBuf)> {
    let mut parts = Vec::new();
    let parent_trimmed = parent_dir.trim().trim_matches('/');
    if !parent_trimmed.is_empty() {
        parts.extend(sanitize_vault_relative_segments(parent_trimmed)?);
    }
    parts.extend(sanitize_vault_relative_segments(raw_name)?);
    let rel = parts.join("/");
    let mut full = vault_root.to_path_buf();
    for part in &parts {
        full.push(part);
    }
    Some((rel, full))
}

/// Expand `rel_dir` and all of its ancestor directories in `collapsed`.
pub fn expand_ancestor_dirs(collapsed: &mut BTreeSet<String>, rel_dir: &str) {
    let trimmed = rel_dir.trim().trim_matches('/');
    if trimmed.is_empty() {
        return;
    }
    let mut acc = String::new();
    for segment in trimmed.split('/') {
        if segment.is_empty() {
            continue;
        }
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(segment);
        collapsed.remove(&acc);
    }
}

/// Pick the first non-existent `<parent>/<stem>.md`, `<parent>/<stem> 2.md`, ... relative path
/// against an in-memory file list (used for Web/WASM Vaults without `std::fs`).
pub fn next_numbered_markdown_relative(
    existing_files: &[String],
    parent_dir: &str,
    stem: &str,
) -> String {
    let prefix = parent_dir.trim().trim_matches('/');
    let mut index = 1usize;
    loop {
        let name = if index == 1 {
            format!("{stem}.md")
        } else {
            format!("{stem} {index}.md")
        };
        let candidate = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if !existing_files
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&candidate))
        {
            return candidate;
        }
        index += 1;
    }
}

/// Resolve a user-typed rename target for `old_rel` inside `vault_root`.
/// - If `raw_new` contains `/` or `\`, it is resolved relative to `vault_root` (allows moving across folders).
/// - Otherwise, it renames within the same parent folder as `old_rel`.
/// - For Markdown files (`!is_dir` and `old_rel` ends with `.md`/`.markdown`), `.md` is preserved
///   automatically if the user omits it.
pub fn resolve_rename_target_in_vault(
    vault_root: &Path,
    old_rel: &str,
    raw_new: &str,
    is_dir: bool,
) -> Option<(String, PathBuf)> {
    let normalized = raw_new.replace('\\', "/");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return None;
    }
    let has_slash = trimmed.contains('/');
    let parent_dir = if has_slash {
        ""
    } else {
        old_rel.rsplit_once('/').map(|(p, _)| p).unwrap_or("")
    };
    if is_dir {
        resolve_new_folder_in_dir(vault_root, parent_dir, trimmed)
    } else {
        let old_lower = old_rel.to_ascii_lowercase();
        let was_markdown = old_lower.ends_with(".md") || old_lower.ends_with(".markdown");
        if was_markdown {
            resolve_new_markdown_note_in_dir(vault_root, parent_dir, trimmed)
        } else {
            let mut parts = Vec::new();
            let parent_trimmed = parent_dir.trim().trim_matches('/');
            if !parent_trimmed.is_empty() {
                parts.extend(sanitize_vault_relative_segments(parent_trimmed)?);
            }
            parts.extend(sanitize_vault_relative_segments(trimmed)?);
            let rel = parts.join("/");
            let mut full = vault_root.to_path_buf();
            for part in &parts {
                full.push(part);
            }
            Some((rel, full))
        }
    }
}

/// Resolve the destination relative path when dragging `old_rel` (file or folder) onto
/// `dest_dir` (`""` for Vault root). Returns `None` if the move is a no-op, invalid, or
/// would move a folder into itself or one of its own descendants.
pub fn resolve_drop_target_in_vault(
    old_rel: &str,
    dest_dir: &str,
    is_dir: bool,
) -> Option<String> {
    let old_clean = old_rel.trim().trim_matches('/');
    if old_clean.is_empty() {
        return None;
    }
    let dest_clean = dest_dir.trim().trim_matches('/');
    if is_dir && (dest_clean == old_clean || dest_clean.starts_with(&format!("{old_clean}/"))) {
        return None;
    }
    let name = old_clean.rsplit('/').next()?;
    if name.is_empty() {
        return None;
    }
    let candidate = if dest_clean.is_empty() {
        name.to_owned()
    } else {
        format!("{dest_clean}/{name}")
    };
    if candidate == old_clean {
        return None;
    }
    let segments = sanitize_vault_relative_segments(&candidate)?;
    Some(segments.join("/"))
}

fn strip_md_extension(path: &str) -> &str {
    // Slice with `get` so names ending in multi-byte characters (e.g. "café", "メモ😀") never panic.
    let strip = |ext: &str| {
        let cut = path.len().checked_sub(ext.len()).filter(|&cut| cut > 0)?;
        path.get(cut..)
            .filter(|tail| tail.eq_ignore_ascii_case(ext))
            .map(|_| &path[..cut])
    };
    strip(".md").or_else(|| strip(".markdown")).unwrap_or(path)
}

fn rewrite_single_link_target(
    target: &str,
    old_rel: &str,
    new_rel: &str,
    is_dir: bool,
    is_wikilink: bool,
) -> Option<String> {
    let trimmed = target.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("mailto:")
        || trimmed.starts_with('#')
    {
        return None;
    }
    let (base_raw, fragment) = match trimmed.find('#') {
        Some(idx) => (&trimmed[..idx], &trimmed[idx..]),
        None => (trimmed, ""),
    };
    let had_dot_slash = base_raw.starts_with("./");
    let normalized = base_raw
        .trim_start_matches("./")
        .trim_start_matches('/')
        .replace('\\', "/");
    if normalized.is_empty() {
        return None;
    }

    let replaced_base = if is_dir {
        let old_prefix = format!("{}/", old_rel.trim_matches('/'));
        let new_prefix = format!("{}/", new_rel.trim_matches('/'));
        if normalized
            .get(..old_prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(&old_prefix))
        {
            Some(format!("{new_prefix}{}", &normalized[old_prefix.len()..]))
        } else {
            None
        }
    } else {
        let old_no_ext = strip_md_extension(old_rel);
        let new_no_ext = strip_md_extension(new_rel);
        let old_file_name = old_rel.rsplit('/').next().unwrap_or(old_rel);
        let old_stem = strip_md_extension(old_file_name);
        let new_file_name = new_rel.rsplit('/').next().unwrap_or(new_rel);
        let new_stem = strip_md_extension(new_file_name);

        let same_parent = old_rel.rsplit_once('/').map(|(p, _)| p)
            == new_rel.rsplit_once('/').map(|(p, _)| p);

        if normalized.eq_ignore_ascii_case(old_rel) {
            Some(new_rel.to_owned())
        } else if normalized.eq_ignore_ascii_case(old_no_ext) {
            Some(new_no_ext.to_owned())
        } else if is_wikilink && normalized.eq_ignore_ascii_case(old_stem) {
            if same_parent {
                Some(new_stem.to_owned())
            } else {
                Some(new_no_ext.to_owned())
            }
        } else if is_wikilink && normalized.eq_ignore_ascii_case(old_file_name) {
            if same_parent {
                Some(new_file_name.to_owned())
            } else {
                Some(new_rel.to_owned())
            }
        } else {
            None
        }
    }?;

    let prefix = if !is_wikilink && had_dot_slash { "./" } else { "" };
    Some(format!("{prefix}{replaced_base}{fragment}"))
}

/// Rewrite `[[Wiki links]]` and `[text](path)` Markdown links in `markdown` when
/// `old_rel` is renamed or moved to `new_rel`. Returns `(updated_markdown, rewrite_count)`.
pub fn rewrite_markdown_links_for_rename(
    markdown: &str,
    old_rel: &str,
    new_rel: &str,
    is_dir: bool,
) -> (String, usize) {
    let mut out = String::with_capacity(markdown.len());
    let mut count = 0usize;
    let mut rest = markdown;

    // Pass 1: rewrite `[[...]]` wiki links
    while let Some(start) = rest.find("[[") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];
        let Some(end) = after_open.find("]]") else {
            out.push_str("[[");
            rest = after_open;
            break;
        };
        let inner = &after_open[..end];
        if inner.contains('\n') {
            out.push_str("[[");
            rest = after_open;
            continue;
        }
        let (target_part, alias_part) = match inner.find('|') {
            Some(idx) => (&inner[..idx], Some(&inner[idx..])),
            None => (inner, None),
        };
        if let Some(updated_target) =
            rewrite_single_link_target(target_part, old_rel, new_rel, is_dir, true)
        {
            out.push_str("[[");
            out.push_str(&updated_target);
            if let Some(alias) = alias_part {
                out.push_str(alias);
            }
            out.push_str("]]");
            count += 1;
        } else {
            out.push_str("[[");
            out.push_str(inner);
            out.push_str("]]");
        }
        rest = &after_open[end + 2..];
    }
    out.push_str(rest);

    // Pass 2: rewrite `[label](target)` Markdown links
    let pass1 = out;
    let mut final_out = String::with_capacity(pass1.len());
    let mut mrest = pass1.as_str();
    while let Some(mid) = mrest.find("](") {
        final_out.push_str(&mrest[..mid + 2]);
        let after_open = &mrest[mid + 2..];
        let Some(end) = after_open.find(')') else {
            mrest = after_open;
            break;
        };
        let target = &after_open[..end];
        if target.contains('\n') {
            mrest = after_open;
            continue;
        }
        if let Some(updated_target) =
            rewrite_single_link_target(target, old_rel, new_rel, is_dir, false)
        {
            final_out.push_str(&updated_target);
            count += 1;
        } else {
            final_out.push_str(target);
        }
        final_out.push(')');
        mrest = &after_open[end + 1..];
    }
    final_out.push_str(mrest);

    (final_out, count)
}

/// Move a Vault file or directory safely into `<vault_root>/.trash/<timestamp>-<name>`
/// instead of permanently deleting it.
#[cfg(not(target_family = "wasm"))]
pub fn move_to_vault_trash(vault_root: &Path, target_rel: &str) -> Result<PathBuf, String> {
    let source = vault_root.join(target_rel);
    if !source.exists() {
        return Ok(source);
    }
    let trash_dir = vault_root.join(".trash");
    std::fs::create_dir_all(&trash_dir)
        .map_err(|err| format!(".trash フォルダを作成できませんでした: {err}"))?;
    let base_name = source
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("deleted");
    let stamp = current_note_timestamp_stem();
    let mut index = 1usize;
    let dest = loop {
        let candidate_name = if index == 1 {
            format!("{stamp}-{base_name}")
        } else {
            format!("{stamp}-{index}-{base_name}")
        };
        let candidate = trash_dir.join(candidate_name);
        if !candidate.exists() {
            break candidate;
        }
        index += 1;
    };
    std::fs::rename(&source, &dest)
        .map_err(|err| format!(".trash へ移動できませんでした: {err}"))?;
    Ok(dest)
}

/// Format today's UTC date as `YYYY-MM-DD` for Daily Notes (pure Rust, zero extra dependencies).
pub fn today_iso_date() -> String {
    let secs = ibis_office_shell::clock::unix_millis() / 1000;
    format_unix_days_iso((secs / 86_400) as i64)
}

/// Starter Marp presentation template (slides + Mermaid flowchart) for quick creation in Vaults.
#[cfg(test)]
pub const DEFAULT_MARP_TEMPLATE: &str = "\
---
marp: true
paginate: true
---

# タイトルスライド

サブタイトル・発表者名

---

## アジェンダ

- 背景と目的
- アーキテクチャ概要
- 次のステップ

---

## フロー図（Mermaid）

```mermaid
flowchart LR
  Markdown[Marp Markdown] --> Slides[ネイティブスライド]
  Slides --> Markdown
```
";

/// Starter multi-sheet Workbook Markdown template (GFM tables + cross-sheet formulas).
#[cfg(test)]
pub const DEFAULT_WORKBOOK_MARKDOWN_TEMPLATE: &str = r#"<!-- xlsx-sheet "売上" -->

## 売上

| 品目 | 単価 | 数量 | 小計 |
| :--- | ---: | ---: | ---: |
| 項目A | 1200 | 3 | 3600 <!-- xlsx-formula:"=B2*C2" --> |
| 項目B | 800 | 5 | 4000 <!-- xlsx-formula:"=B3*C3" --> |

<!-- xlsx-sheet "サマリー" -->

## サマリー

| 指標 | 値 |
| :--- | ---: |
| 合計金額 | 7600 <!-- xlsx-formula:"=SUM(売上!D2:D3)" --> |
"#;

/// Starter Lawtext statutory draft template for quick legislative drafting in Vaults.
#[cfg(test)]
pub const DEFAULT_LAWTEXT_TEMPLATE: &str = "\
デジタル手続モデル法（令和七年法律第一号）

第一章 総則

（目的）
第一条 この法律は、電子手続の標準化に関する基本事項を定めることを目的とする。

（定義）
第二条 この法律において「電子手続」とは、電子情報処理組織を使用して行う申請又は届出をいう。

附則
この法律は、公布の日から施行する。
";

/// Pick the first non-existent `<stem>.<ext>`, `<stem> 2.<ext>`, ... path in `vault_root`.
pub fn next_numbered_file_path(vault_root: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut index = 1usize;
    loop {
        let candidate = if index == 1 {
            vault_root.join(format!("{stem}.{ext}"))
        } else {
            vault_root.join(format!("{stem} {index}.{ext}"))
        };
        if !candidate.exists() {
            return candidate;
        }
        index += 1;
    }
}

/// Pick the first non-existent `<stem>.md`, `<stem> 2.md`, `<stem> 3.md`, ... path in `vault_root`.
pub fn next_numbered_markdown_path(vault_root: &Path, stem: &str) -> PathBuf {
    next_numbered_file_path(vault_root, stem, "md")
}

/// Howard Hinnant's civil-from-days conversion (`days_since_1970_01_01` -> `YYYY-MM-DD`).
pub(crate) fn format_unix_days_iso(days: i64) -> String {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; // [0, 399]
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}")
}

/// Format a Unix timestamp (`secs`) as `YYYY-MM-DD-HHmm` in UTC.
pub(crate) fn format_unix_timestamp_stem(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    format!("{}-{hour:02}{minute:02}", format_unix_days_iso(days))
}

/// Timestamp stem (`YYYY-MM-DD-HHmm`) for newly created draft notes.
pub fn current_note_timestamp_stem() -> String {
    #[cfg(target_family = "wasm")]
    {
        let (year, month, day, hour, minute) = ibis_office_shell::web::local_timestamp_ymd_hm();
        format!("{year:04}-{month:02}-{day:02}-{hour:02}{minute:02}")
    }
    #[cfg(not(target_family = "wasm"))]
    {
        let secs = ibis_office_shell::clock::unix_millis() / 1000;
        format_unix_timestamp_stem(secs)
    }
}

fn strip_frontmatter_and_bom(markdown: &str) -> &str {
    let s = markdown.strip_prefix('\u{feff}').unwrap_or(markdown);
    if !s.starts_with("---\n") && !s.starts_with("---\r\n") {
        return s;
    }
    let mut offset = if s.starts_with("---\r\n") { 5 } else { 4 };
    for line in s[offset..].split_inclusive('\n') {
        offset += line.len();
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            return &s[offset..];
        }
    }
    s
}

fn parse_atx_h1_line(line: &str) -> Option<&str> {
    let trimmed_end = line.trim_end_matches(&['\r', '\n'][..]);
    let rest = trimmed_end
        .strip_prefix("# ")
        .or_else(|| trimmed_end.strip_prefix("#\t"))?;
    let without_closing = rest.trim_end();
    let trimmed_hashes = without_closing.trim_end_matches('#');
    let without_hashes = if trimmed_hashes.len() < without_closing.len()
        && trimmed_hashes.ends_with([' ', '\t'])
    {
        trimmed_hashes.trim()
    } else {
        without_closing.trim()
    };
    if without_hashes.is_empty()
        || without_hashes == "Untitled"
        || without_hashes == "無題"
    {
        None
    } else {
        Some(without_hashes)
    }
}

/// Extract the first ATX H1 heading (`# Title`) from Markdown, skipping optional BOM & YAML frontmatter.
pub fn extract_first_h1_title(markdown: &str) -> Option<String> {
    let body = strip_frontmatter_and_bom(markdown);
    for line in body.lines() {
        if let Some(title) = parse_atx_h1_line(line) {
            return Some(title.to_owned());
        }
    }
    None
}

/// Return `true` when the document has a non-empty first H1 heading AND at least one non-empty line
/// after that H1 line (indicating the user has moved past the heading line).
pub fn is_h1_confirmed_in_markdown(markdown: &str) -> bool {
    let body = strip_frontmatter_and_bom(markdown);
    let mut found_h1 = false;
    for line in body.lines() {
        if !found_h1 {
            if parse_atx_h1_line(line).is_some() {
                found_h1 = true;
            }
        } else if !line.trim().is_empty() {
            return true;
        }
    }
    false
}

/// Sanitize a heading into a cross-platform safe filename stem.
pub fn sanitize_note_filename_stem(raw: &str, max_chars: usize) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        let mapped = if ch.is_control() {
            ' '
        } else if matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            '-'
        } else {
            ch
        };
        if mapped.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(mapped);
            prev_space = false;
        }
    }
    let trimmed = out.trim_matches(|c: char| c.is_whitespace() || c == '.');
    if trimmed.is_empty() {
        return None;
    }
    let mut truncated: String = trimmed.chars().take(max_chars).collect();
    truncated = truncated
        .trim_end_matches(|c: char| c.is_whitespace() || c == '.' || c == '-')
        .to_owned();
    if truncated.is_empty() {
        return None;
    }
    let lower = truncated.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    ) {
        truncated.push('_');
    }
    Some(truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_store_roundtrips_and_prunes_missing_files() {
        let dir = std::env::temp_dir().join(format!(
            "sorane-ws-session-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let vault = dir.join("vault");
        std::fs::create_dir_all(&vault).unwrap();
        let existing = vault.join("keep.md");
        std::fs::write(&existing, "# Keep\n").unwrap();
        let missing = vault.join("deleted.md");
        let store_file = dir.join("session.json");

        let session = WorkspaceSession {
            vault_root: Some(vault.clone()),
            #[cfg(target_os = "macos")]
            vault_bookmark: None,
            left_sidebar_open: true,
            left_panel: LeftPanelKind::Vault,
            left_sidebar_width: 280.0,
            right_sidebar_open: true,
            right_panel: RightPanelKind::Outline,
            right_sidebar_width: 300.0,
            split_ratio: Some(0.55),
            active_pane_index: 0,
            panes: vec![
                PersistedPane {
                    tabs: vec![
                        PersistedTab {
                            path: existing.clone(),
                            #[cfg(target_os = "macos")]
                            bookmark: Some("invalid bookmark".into()),
                            pinned: true,
                        },
                        PersistedTab {
                            path: missing,
                            #[cfg(target_os = "macos")]
                            bookmark: None,
                            pinned: false,
                        },
                    ],
                    active_tab: 1,
                },
            ],
            selected_profile_path: None,
            selected_base_view: None,
            bookmarks: Vec::new(),
        };

        save_session_to(&store_file, &session);
        let loaded = load_last_session_from(&store_file).expect("load session").session;
        assert_eq!(loaded.vault_root.as_deref(), Some(vault.as_path()));
        assert_eq!(loaded.panes.len(), 1);
        assert_eq!(loaded.panes[0].tabs.len(), 1);
        assert_eq!(loaded.panes[0].tabs[0].path, existing);
        assert!(loaded.panes[0].tabs[0].pinned);
        assert_eq!(loaded.panes[0].active_tab, 0);
        assert_eq!(loaded.split_ratio, None, "single pane clears split_ratio");

        let by_vault = load_vault_session_from(&store_file, &vault).expect("load by vault");
        assert_eq!(by_vault.left_sidebar_width, 280.0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_new_note_path_enforces_vault_boundary() {
        let root = Path::new("/tmp/vault");
        assert_eq!(
            resolve_new_note_path(root, "Architecture"),
            Some(PathBuf::from("/tmp/vault/Architecture.md"))
        );
        assert_eq!(
            resolve_new_note_path(root, "docs/spec.md"),
            Some(PathBuf::from("/tmp/vault/docs/spec.md"))
        );
        assert_eq!(resolve_new_note_path(root, "../escape"), None);
        assert_eq!(resolve_new_note_path(root, ".hidden"), None);
        assert_eq!(resolve_new_note_path(root, "   "), None);
    }

    #[test]
    fn unix_days_formats_known_iso_dates() {
        assert_eq!(format_unix_days_iso(0), "1970-01-01");
        assert_eq!(format_unix_days_iso(20_089), "2025-01-01");
        assert_eq!(format_unix_days_iso(19_782), "2024-02-29");
    }

    #[test]
    fn starter_templates_open_as_marp_presentation_and_workbook() {
        assert!(ibis_formats::markdown::is_presentation_markdown(
            DEFAULT_MARP_TEMPLATE.as_bytes()
        ));
        let marp = ibis_formats::markdown::open_markdown_presentation(
            DEFAULT_MARP_TEMPLATE.as_bytes().to_vec(),
        )
        .expect("open starter marp template");
        assert_eq!(marp.presentation.slides.len(), 3);

        assert!(ibis_formats::markdown::is_workbook_markdown(
            DEFAULT_WORKBOOK_MARKDOWN_TEMPLATE.as_bytes()
        ));
        let wb = ibis_formats::markdown::open_markdown_workbook(
            DEFAULT_WORKBOOK_MARKDOWN_TEMPLATE.as_bytes().to_vec(),
        )
        .expect("open starter workbook markdown template");
        assert_eq!(wb.presentation.slides.len(), 2);

        let law = ibis_lawtext::parse_lawtext(DEFAULT_LAWTEXT_TEMPLATE)
            .expect("parse starter lawtext template");
        let xml = ibis_lawtext::to_law_xml(&law);
        assert!(ibis_lawtext::is_law_xml(xml.as_bytes()));
        let report = ibis_lawtext::lint_law(&law);
        assert_eq!(report.error_count, 0, "starter lawtext should have 0 lint errors: {:?}", report.findings);
    }

    #[test]
    fn next_numbered_markdown_path_avoids_overwriting_existing_files() {
        let dir = std::env::temp_dir().join(format!(
            "sorane-ws-numbered-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = next_numbered_markdown_path(&dir, "Slides");
        assert_eq!(first, dir.join("Slides.md"));
        std::fs::write(&first, "# 1").unwrap();
        let second = next_numbered_markdown_path(&dir, "Slides");
        assert_eq!(second, dir.join("Slides 2.md"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_unix_timestamp_stem_formats_utc_minutes() {
        assert_eq!(format_unix_timestamp_stem(0), "1970-01-01-0000");
        // 2025-01-01 09:05:00 UTC -> days=20089, 9*3600 + 5*60 = 32700
        assert_eq!(
            format_unix_timestamp_stem(20_089 * 86_400 + 32_700),
            "2025-01-01-0905"
        );
    }

    #[test]
    fn extract_first_h1_title_and_confirmed_state() {
        assert_eq!(extract_first_h1_title("# \n\n"), None);
        assert_eq!(extract_first_h1_title("# Untitled\n\n"), None);
        assert_eq!(
            extract_first_h1_title("---\nmarp: true\n---\n\n# 設計メモ\n"),
            Some("設計メモ".to_string())
        );
        assert!(!is_h1_confirmed_in_markdown("# 設計メモ\n\n"));
        assert!(is_h1_confirmed_in_markdown("# 設計メモ\n\n本文開始"));
    }

    #[test]
    fn sanitize_note_filename_stem_strips_unsafe_chars() {
        assert_eq!(
            sanitize_note_filename_stem("API / v2: 設計? <draft>", 80),
            Some("API - v2- 設計- -draft".to_string())
        );
        assert_eq!(sanitize_note_filename_stem("...   ", 80), None);
        assert_eq!(sanitize_note_filename_stem("CON", 80), Some("CON_".to_string()));
        let long = "あ".repeat(100);
        assert_eq!(
            sanitize_note_filename_stem(&long, 80).unwrap().chars().count(),
            80
        );
    }

    #[test]
    fn resolve_new_markdown_note_in_dir_appends_md_and_guards_paths() {
        let root = Path::new("/vault");
        assert_eq!(
            resolve_new_markdown_note_in_dir(root, "", "会議メモ"),
            Some(("会議メモ.md".to_string(), root.join("会議メモ.md")))
        );
        assert_eq!(
            resolve_new_markdown_note_in_dir(root, "", "v1.2 設計"),
            Some(("v1.2 設計.md".to_string(), root.join("v1.2 設計.md")))
        );
        assert_eq!(
            resolve_new_markdown_note_in_dir(root, "", "readme.MD"),
            Some(("readme.MD".to_string(), root.join("readme.MD")))
        );
        assert_eq!(
            resolve_new_markdown_note_in_dir(root, "notes/2026", "sub\\議事録"),
            Some((
                "notes/2026/sub/議事録.md".to_string(),
                root.join("notes").join("2026").join("sub").join("議事録.md"),
            ))
        );
        assert_eq!(resolve_new_markdown_note_in_dir(root, "", "../escape"), None);
        assert_eq!(resolve_new_markdown_note_in_dir(root, "", ".hidden"), None);
        assert_eq!(resolve_new_markdown_note_in_dir(root, "", "   "), None);
        assert_eq!(resolve_new_markdown_note_in_dir(root, "..", "note"), None);
    }

    #[test]
    fn resolve_new_folder_and_expand_ancestors() {
        let root = Path::new("/vault");
        assert_eq!(
            resolve_new_folder_in_dir(root, "projects", "2026/q4"),
            Some((
                "projects/2026/q4".to_string(),
                root.join("projects").join("2026").join("q4"),
            ))
        );
        assert_eq!(resolve_new_folder_in_dir(root, "", ".git"), None);
        assert_eq!(resolve_new_folder_in_dir(root, "", "a/../b"), None);

        let mut collapsed: BTreeSet<String> = ["projects", "projects/2026", "other"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        expand_ancestor_dirs(&mut collapsed, "projects/2026/q4");
        assert!(!collapsed.contains("projects"));
        assert!(!collapsed.contains("projects/2026"));
        assert!(collapsed.contains("other"));
    }

    #[test]
    fn next_numbered_markdown_relative_avoids_collisions() {
        let existing = vec![
            "2026-12-08-0430.md".to_string(),
            "notes/2026-12-08-0430.md".to_string(),
            "notes/2026-12-08-0430 2.md".to_string(),
        ];
        assert_eq!(
            next_numbered_markdown_relative(&existing, "", "2026-12-08-0430"),
            "2026-12-08-0430 2.md"
        );
        assert_eq!(
            next_numbered_markdown_relative(&existing, "notes", "2026-12-08-0430"),
            "notes/2026-12-08-0430 3.md"
        );
        assert_eq!(
            next_numbered_markdown_relative(&existing, "fresh", "2026-12-08-0430"),
            "fresh/2026-12-08-0430.md"
        );
    }

    #[test]
    fn resolve_rename_target_in_vault_handles_rename_and_move() {
        let root = Path::new("/vault");
        assert_eq!(
            resolve_rename_target_in_vault(root, "notes/old.md", "new-title", false),
            Some(("notes/new-title.md".to_string(), root.join("notes").join("new-title.md")))
        );
        assert_eq!(
            resolve_rename_target_in_vault(root, "notes/old.md", "archive/moved", false),
            Some(("archive/moved.md".to_string(), root.join("archive").join("moved.md")))
        );
        assert_eq!(
            resolve_rename_target_in_vault(root, "assets/data.csv", "table.csv", false),
            Some(("assets/table.csv".to_string(), root.join("assets").join("table.csv")))
        );
        assert_eq!(
            resolve_rename_target_in_vault(root, "notes/sub", "renamed", true),
            Some(("notes/renamed".to_string(), root.join("notes").join("renamed")))
        );
        assert_eq!(
            resolve_rename_target_in_vault(root, "notes/old.md", "../outside.md", false),
            None
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn recent_vault_roots_from_lists_existing_dirs_deduped() {
        let base = std::env::temp_dir().join(format!("sorane-ws-recent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let v1 = base.join("vault-a");
        let v2 = base.join("vault-b");
        std::fs::create_dir_all(&v1).unwrap();
        std::fs::create_dir_all(&v2).unwrap();
        let store_file = base.join("session.json");
        save_session_to(
            &store_file,
            &WorkspaceSession {
                vault_root: Some(v1.clone()),
                #[cfg(target_os = "macos")]
                vault_bookmark: None,
                left_sidebar_open: true,
                left_panel: LeftPanelKind::Vault,
                left_sidebar_width: DEFAULT_LEFT_SIDEBAR_WIDTH,
                right_sidebar_open: false,
                right_panel: RightPanelKind::Backlinks,
                right_sidebar_width: DEFAULT_RIGHT_SIDEBAR_WIDTH,
                split_ratio: None,
                active_pane_index: 0,
                panes: Vec::new(),
                selected_profile_path: None,
                selected_base_view: None,
                bookmarks: Vec::new(),
            },
        );
        save_session_to(
            &store_file,
            &WorkspaceSession {
                vault_root: Some(v2.clone()),
                #[cfg(target_os = "macos")]
                vault_bookmark: None,
                left_sidebar_open: true,
                left_panel: LeftPanelKind::Vault,
                left_sidebar_width: DEFAULT_LEFT_SIDEBAR_WIDTH,
                right_sidebar_open: false,
                right_panel: RightPanelKind::Backlinks,
                right_sidebar_width: DEFAULT_RIGHT_SIDEBAR_WIDTH,
                split_ratio: None,
                active_pane_index: 0,
                panes: Vec::new(),
                selected_profile_path: None,
                selected_base_view: None,
                bookmarks: Vec::new(),
            },
        );
        let roots = recent_vault_roots_from(&store_file);
        assert_eq!(roots.len(), 2);
        assert_eq!(roots[0], v2);
        assert_eq!(roots[1], v1);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rewrite_markdown_links_tolerates_multibyte_targets_and_names() {
        // A folder rename must not panic when a link target has a multi-byte char at the prefix boundary.
        let md = "[メモ](メモ) [[設計メモ]] [d](docs/設計.md)";
        let (out, count) = rewrite_markdown_links_for_rename(md, "docs", "manual", true);
        assert_eq!(count, 1);
        assert_eq!(out, "[メモ](メモ) [[設計メモ]] [d](manual/設計.md)");

        // File names ending in 2- or 4-byte characters must not panic either.
        for name in ["café", "x😀", "aé", "notes/résumé.md"] {
            let _ = rewrite_markdown_links_for_rename("[a](café) [[x😀]]", name, "renamed", false);
        }
        assert_eq!(strip_md_extension("café"), "café");
        assert_eq!(strip_md_extension("メモ.MD"), "メモ");
        assert_eq!(strip_md_extension("ノート.markdown"), "ノート");
        assert_eq!(strip_md_extension(".md"), ".md");
    }

    #[test]
    fn rewrite_markdown_links_updates_wiki_and_md_links_on_rename() {
        let md = "\
See [[design#Arch|アーキテクチャ]] and [[notes/design]].
Also [spec](./notes/design.md#sec1) and [ext](https://example.com/notes/design.md).
";
        let (updated, count) =
            rewrite_markdown_links_for_rename(md, "notes/design.md", "notes/spec-v2.md", false);
        assert_eq!(count, 3);
        assert!(updated.contains("[[spec-v2#Arch|アーキテクチャ]]"));
        assert!(updated.contains("[[notes/spec-v2]]"));
        assert!(updated.contains("[spec](./notes/spec-v2.md#sec1)"));
        assert!(updated.contains("[ext](https://example.com/notes/design.md)"));

        let dir_md = "Link [[docs/guide|Guide]] and [doc](docs/guide.md).";
        let (dir_updated, dir_count) =
            rewrite_markdown_links_for_rename(dir_md, "docs", "manual", true);
        assert_eq!(dir_count, 2);
        assert_eq!(dir_updated, "Link [[manual/guide|Guide]] and [doc](manual/guide.md).");
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn move_to_vault_trash_preserves_deleted_file_inside_dot_trash() {
        let base = std::env::temp_dir().join(format!("sorane-ws-trash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("notes")).unwrap();
        let src = base.join("notes/memo.md");
        std::fs::write(&src, "# Recoverable\n").unwrap();

        let trashed = move_to_vault_trash(&base, "notes/memo.md").unwrap();
        assert!(!src.exists());
        assert!(trashed.starts_with(base.join(".trash")));
        assert_eq!(std::fs::read_to_string(&trashed).unwrap(), "# Recoverable\n");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn resolve_drop_target_in_vault_handles_moves_and_guards_cycles() {
        // Move file into folder and back to root
        assert_eq!(
            resolve_drop_target_in_vault("memo.md", "notes", false).as_deref(),
            Some("notes/memo.md")
        );
        assert_eq!(
            resolve_drop_target_in_vault("notes/memo.md", "", false).as_deref(),
            Some("memo.md")
        );
        // No-op drop into same parent
        assert_eq!(resolve_drop_target_in_vault("notes/memo.md", "notes", false), None);
        assert_eq!(resolve_drop_target_in_vault("memo.md", "", false), None);

        // Move folder into sibling folder or root
        assert_eq!(
            resolve_drop_target_in_vault("projects/alpha", "archive", true).as_deref(),
            Some("archive/alpha")
        );
        assert_eq!(
            resolve_drop_target_in_vault("projects/alpha", "", true).as_deref(),
            Some("alpha")
        );
        // Reject dropping folder into itself or its own descendant
        assert_eq!(resolve_drop_target_in_vault("projects", "projects", true), None);
        assert_eq!(
            resolve_drop_target_in_vault("projects", "projects/alpha/sub", true),
            None
        );
    }
}
