// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! `SoraneWorkspace`: Obsidian-style desktop workspace shell hosting one or more
//! embedded [`BaseEditor`] engines across tabs and split panes.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ibis_formats::Kind;
use ibis_office_shell::editor::BaseEditor;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use ibis_office_shell::folder_context::{ContentSearchHit, Folder};
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use ibis_office_shell::git_workspace::{GitSnapshot, inspect_git_snapshot};
use ibis_office_shell::icons::Material;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use ibis_office_shell::open_guard::same_file as same_workspace_file;
use ibis_office_shell::window_editors::{WindowSetup, WorkspaceEditorHost};

#[cfg(any(test, not(any(target_os = "linux", target_os = "macos", target_os = "windows"))))]
mod web_platform;
mod compare_panel;
mod chrome;
mod github_sync;
mod left_sidebar;
mod right_sidebar;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
use web_platform::{ContentSearchHit, Folder, GitSnapshot, SlideEditorWebExt as _, inspect_git_snapshot, same_workspace_file};

use sorane_github::{
    DeviceCodeResponse, DeviceTokenPoll, GITHUB_APP_INSTALL_URL, GitHubRepo, RepoCatalog,
};

use crate::actions::*;
use crate::github::{self, GitHubSession};
use crate::local_graph::LinkDirection;
use crate::model::*;
#[cfg(not(target_family = "wasm"))]
use crate::binary_panel::{diff_files_for_panel, execute_rescue_for_panel, inspect_file_for_panel};
use crate::outline::{OutlineTarget, extract_outline};
use crate::proofread::{apply_proofread_suggestion, extract_proofread_items};
use ibis_formats::binary_inspect::{ByteKind, TextEncodingView};
use crate::quick_switcher::QuickSwitcherState;
use crate::session::{
    PersistedPane, PersistedTab, WorkspaceSession, load_last_session, load_vault_session,
    save_session, today_iso_date,
};

const WORKSPACE_CONTEXT: &str = "SoraneWorkspace";
const DIVIDER_WIDTH: f32 = 5.0;
const SEARCH_HIT_LIMIT: usize = 80;
const TREE_ROW_LIMIT: usize = 200;
const MAX_CLOSED_TABS: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PathOpenSource {
    User,
    History,
    Session,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InlineCreateKind {
    Note,
    Folder,
}

pub(crate) struct InlineVaultCreate {
    pub(crate) kind: InlineCreateKind,
    /// Target directory relative to Vault root (`""` for Vault root, `"notes/sub"` for subdirectory).
    pub(crate) parent_dir: String,
    pub(crate) input: Entity<InputState>,
    pub(crate) error: Option<SharedString>,
    pub(crate) _sub: Subscription,
}

pub(crate) struct InlineVaultRename {
    pub(crate) target_rel: String,
    pub(crate) is_dir: bool,
    pub(crate) input: Entity<InputState>,
    pub(crate) error: Option<SharedString>,
    pub(crate) _sub: Subscription,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PendingVaultDelete {
    pub(crate) target_rel: String,
    pub(crate) is_dir: bool,
}

pub struct SoraneWorkspace {
    #[cfg(target_os = "macos")]
    restored_file_access: Vec<crate::macos_bookmark::Access>,
    pub(crate) panes: Vec<PaneGroup<Entity<BaseEditor>>>,
    pub(crate) layout: SplitLayout,
    pub(crate) active_pane: PaneId,
    next_pane_id: usize,
    next_tab_id: usize,
    seq: u64,
    closed_tabs: Vec<ClosedTabRecord>,
    #[cfg(target_family = "wasm")]
    ifc_tabs: std::collections::HashMap<TabId, crate::web_ifc::IfcTab>,
    #[cfg(target_family = "wasm")]
    pending_web_vault_session: Option<WorkspaceSession>,
    pending_auto_name_tabs: std::collections::HashMap<TabId, (u64, bool)>,

    // Left dock (Activity Ribbon + collapsible/resizable Vault / Search / Tags / Git sidebar)
    pub(crate) left_sidebar_open: bool,
    pub(crate) left_panel: LeftPanelKind,
    pub(crate) left_sidebar_width: f32,
    left_sidebar_drag: Option<(f32, f32)>,

    // Right dock (collapsible/resizable Backlinks / Outline / Local Graph panel)
    pub(crate) right_sidebar_open: bool,
    pub(crate) right_panel: RightPanelKind,
    pub(crate) right_sidebar_width: f32,
    right_sidebar_drag: Option<(f32, f32)>,
    binary_offset: usize,
    binary_encoding: TextEncodingView,
    binary_entry_path: Option<String>,
    binary_compare_rel: Option<String>,
    binary_search_input: Entity<InputState>,
    _binary_search_sub: Subscription,

    // Split pane drag state
    split_drag: Option<(f32, f32)>,
    split_container_width: Rc<Cell<f32>>,

    // Vault state (reuses `ibis_office_shell::folder_context::Folder`)
    pub(crate) vault: Option<Arc<Folder>>,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    vault_watch_task: Option<Task<()>>,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    last_vault_fingerprint: Option<u64>,
    pub(crate) git_snapshot: Option<GitSnapshot>,
    pub(crate) vault_filter: Entity<InputState>,
    _vault_filter_sub: Subscription,
    collapsed_dirs: BTreeSet<String>,
    pub(crate) created_empty_dirs: BTreeSet<String>,
    pub(crate) inline_vault_create: Option<InlineVaultCreate>,
    pub(crate) inline_vault_rename: Option<InlineVaultRename>,
    pub(crate) pending_vault_delete: Option<PendingVaultDelete>,
    pub(crate) vault_tree_limit: usize,
    pub(crate) vault_switcher_open: bool,
    pub(crate) recent_vaults: Vec<PathBuf>,
    selected_tag: Option<String>,
    cached_search_query: String,
    cached_search_hits: Vec<ContentSearchHit>,
    vault_status: Option<SharedString>,
    pub(crate) vault_notice: Option<SharedString>,
    pub(crate) form_assist: crate::form_assist::FormAssistState,
    pub(crate) compare: crate::compare::CompareState,
    pub(crate) base_view: crate::base_view::BaseViewUiState,
    _base_search_sub: Subscription,

    // Quick Switcher / Command Palette overlay (`Cmd/Ctrl+O` / `Cmd/Ctrl+P`)
    pub(crate) quick_switcher: Option<QuickSwitcherState>,
    last_key_open_bracket: bool,

    // Inline Properties bar & Vault Bookmarks
    pub(crate) properties_bar_expanded: bool,
    pub(crate) properties_adding: bool,
    pub(crate) properties_key_input: Entity<InputState>,
    pub(crate) properties_val_input: Entity<InputState>,
    pub(crate) bookmarks: Vec<String>,

    // Extended Local Graph controls
    pub(crate) graph_hops: u8,
    pub(crate) graph_filter_markdown_only: bool,
    pub(crate) graph_expanded: bool,

    // GitHub App Vault integration (Device Flow + GIT_ASKPASS sync)
    github_session: Option<GitHubSession>,
    github_catalog: Option<RepoCatalog>,
    github_repo_filter: Entity<InputState>,
    _github_repo_filter_sub: Subscription,
    github_commit_message: Entity<InputState>,
    _github_commit_message_sub: Subscription,
    github_repo_picker_open: bool,
    github_device_flow: Option<DeviceCodeResponse>,
    github_busy: bool,
    github_status: Option<(String, bool)>,
    github_auth_generation: u64,

    // Last OS window title applied
    last_window_title: String,
    last_active_document: Option<gpui_kit::EntityId>,
    last_editor_right_open: bool,
}

impl SoraneWorkspace {
    pub fn new(setup: WindowSetup, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial_editor = cx.new(|cx| {
            let mut editor = BaseEditor::new(ibis_doc_model::Presentation::new(), window, cx);
            setup(&mut editor, window, cx);
            let policy = Self::policy_for_editor(&editor, None, None, false, false);
            editor.embedded_chrome = Some(policy);
            editor
        });

        let launched_empty = initial_editor.read(cx).replaceable_by_open();
        let (path, title, kind, is_law) = Self::editor_metadata(&initial_editor, cx);
        let initial_tab = TabEntry {
            id: TabId(0),
            path,
            title,
            kind,
            is_law,
            pinned: false,
            last_used_seq: 1,
            toolbar_override: None,
            right_sidebar_override: None,
            state: TabState::Resident(initial_editor.clone()),
        };

        let initial_pane = PaneGroup::new(PaneId(0), initial_tab);
        let focus = initial_editor.read(cx).focus_handle.clone();
        focus.focus(window, cx);

        let vault_filter = cx.new(|cx| InputState::new(window, cx).placeholder("フィルタ / 新規メモ名…"));
        let vault_filter_sub =
            cx.subscribe_in(&vault_filter, window, |this, ed, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::Change => {
                        this.vault_tree_limit = TREE_ROW_LIMIT;
                        if this.left_panel == LeftPanelKind::Search {
                            let query = ed.read(cx).value().trim().to_owned();
                            this.refresh_content_search(&query);
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { secondary, .. } => {
                        if this.left_panel != LeftPanelKind::Vault {
                            return;
                        }
                        let raw_query = ed.read(cx).value().trim().to_owned();
                        if raw_query.is_empty() {
                            return;
                        }
                        let lower = raw_query.to_lowercase();
                        let Some(vault) = this.vault.clone() else {
                            return;
                        };
                        if let Some(rel) = vault
                            .files()
                            .iter()
                            .find(|p| vault.matches_query(p, &lower))
                            .cloned()
                        {
                            let full_path = vault.root().join(&rel);
                            if *secondary {
                                this.open_path_in_split_pane(full_path, window, cx);
                            } else {
                                this.open_path_in_active_pane(full_path, window, cx);
                            }
                        } else if let Some((rel, full_path)) =
                            crate::session::resolve_new_markdown_note_in_dir(
                                vault.root(),
                                "",
                                &raw_query,
                            )
                        {
                            this.vault_filter.update(cx, |s, cx| s.set_value("", window, cx));
                            this.create_and_open_vault_note(full_path, &rel, *secondary, window, cx);
                        }
                    }
                    _ => {}
                }
            });

        let binary_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("検索 / hex:50 4B / 0x100")
        });
        let binary_search_sub = cx.subscribe(&binary_search_input, |this, ed, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let raw = ed.read(cx).value().trim().to_owned();
                if let Some(hex_off) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
                    if let Ok(off) = usize::from_str_radix(hex_off.trim(), 16) {
                        this.binary_offset = off;
                    }
                }
                cx.notify();
            }
        });

        let saved_github_session = github::load_session();
        let github_repo_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("リポジトリを検索 (owner/repo)…"));
        let github_repo_filter_sub =
            cx.subscribe_in(&github_repo_filter, window, |this, ed, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::Change => {
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => {
                        if this.github_busy {
                            return;
                        }
                        let query = ed.read(cx).value().trim().to_owned();
                        if let Some(repo) = this
                            .github_catalog
                            .as_ref()
                            .and_then(|cat| github::filter_repos(&cat.repos, &query).into_iter().next())
                            .cloned()
                        {
                            this.connect_github_repo(repo, window, cx);
                        }
                    }
                    _ => {}
                }
            });
        let github_commit_message =
            cx.new(|cx| InputState::new(window, cx).placeholder("コミットメッセージ（省略可）"));
        let github_commit_message_sub =
            cx.subscribe_in(&github_commit_message, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) && !this.github_busy {
                    this.github_push_current_vault(window, cx);
                }
            });
        let properties_key_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("項目名 (status / topic / tags)…"));
        let properties_val_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("値…"));
        let base_view = crate::base_view::BaseViewUiState::new(window, cx);
        let base_search_sub = cx.subscribe(&base_view.search_input, |_this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });

        let mut ws = Self {
            #[cfg(target_os = "macos")]
            restored_file_access: Vec::new(),
            panes: vec![initial_pane],
            layout: SplitLayout::Single(PaneId(0)),
            active_pane: PaneId(0),
            next_pane_id: 1,
            next_tab_id: 1,
            seq: 1,
            closed_tabs: Vec::new(),
            #[cfg(target_family = "wasm")]
            ifc_tabs: std::collections::HashMap::new(),
            #[cfg(target_family = "wasm")]
            pending_web_vault_session: None,
            pending_auto_name_tabs: std::collections::HashMap::new(),
            // Single-file startup keeps left sidebar collapsed (per approved design decision).
            left_sidebar_open: false,
            left_panel: LeftPanelKind::Vault,
            left_sidebar_width: DEFAULT_LEFT_SIDEBAR_WIDTH,
            left_sidebar_drag: None,
            right_sidebar_open: false,
            right_panel: RightPanelKind::Backlinks,
            right_sidebar_width: DEFAULT_RIGHT_SIDEBAR_WIDTH,
            right_sidebar_drag: None,
            binary_offset: 0,
            binary_encoding: TextEncodingView::Utf8,
            binary_entry_path: None,
            binary_compare_rel: None,
            binary_search_input,
            _binary_search_sub: binary_search_sub,
            split_drag: None,
            split_container_width: Rc::new(Cell::new(0.0)),
            vault: None,
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            vault_watch_task: None,
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            last_vault_fingerprint: None,
            git_snapshot: None,
            vault_filter,
            _vault_filter_sub: vault_filter_sub,
            collapsed_dirs: BTreeSet::new(),
            created_empty_dirs: BTreeSet::new(),
            inline_vault_create: None,
            inline_vault_rename: None,
            pending_vault_delete: None,
            vault_tree_limit: TREE_ROW_LIMIT,
            vault_switcher_open: false,
            recent_vaults: crate::session::recent_vault_roots(),
            selected_tag: None,
            cached_search_query: String::new(),
            cached_search_hits: Vec::new(),
            vault_status: None,
            vault_notice: None,
            form_assist: crate::form_assist::FormAssistState::new(window, cx),
            compare: crate::compare::CompareState::default(),
            base_view,
            _base_search_sub: base_search_sub,
            quick_switcher: None,
            last_key_open_bracket: false,
            properties_bar_expanded: false,
            properties_adding: false,
            properties_key_input,
            properties_val_input,
            bookmarks: Vec::new(),
            graph_hops: 1,
            graph_filter_markdown_only: false,
            graph_expanded: false,
            github_session: saved_github_session,
            github_catalog: None,
            github_repo_filter,
            _github_repo_filter_sub: github_repo_filter_sub,
            github_commit_message,
            _github_commit_message_sub: github_commit_message_sub,
            github_repo_picker_open: false,
            github_device_flow: None,
            github_busy: false,
            github_status: None,
            github_auth_generation: 0,
            last_window_title: String::new(),
            last_active_document: None,
            last_editor_right_open: false,
        };

        // Restore the last workspace session automatically only on the very first launch window
        // (and never when the user explicitly opens a new Start window while another window exists
        // or after initial launch has already completed).
        if should_restore_session_on_launch(
            launched_empty,
            cx.windows().len(),
            &INITIAL_SESSION_RESTORE_DONE,
        ) {
            if let Some(loaded) = load_last_session() {
                #[cfg(target_os = "macos")]
                {
                    ws.restored_file_access = loaded.access;
                }
                ws.restore_session(loaded.session, window, cx);
            } else {
                #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
                if let Ok(default_vault) = github::ensure_default_local_vault(current_help_locale())
                {
                    ws.open_vault_path(default_vault, window, cx);
                }
            }
        }

        if ws.github_session.is_some() {
            ws.refresh_github_catalog(window, cx);
        }

        ws
    }

    fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    fn alloc_tab_id(&mut self) -> TabId {
        let id = TabId(self.next_tab_id);
        self.next_tab_id += 1;
        id
    }

    fn alloc_pane_id(&mut self) -> PaneId {
        let id = PaneId(self.next_pane_id);
        self.next_pane_id += 1;
        id
    }

    pub(crate) fn total_tabs(&self) -> usize {
        self.panes.iter().map(|p| p.tabs.len()).sum()
    }

    pub(crate) fn show_tab_strip(&self) -> bool {
        should_show_tab_strip(self.layout.is_split(), self.total_tabs())
    }

    pub(crate) fn show_workspace_status_bar(&self) -> bool {
        should_show_workspace_status_bar(
            self.vault.is_some(),
            self.left_sidebar_open,
            self.right_sidebar_open,
            self.base_view.open,
            self.show_tab_strip(),
        )
    }

    fn policy_for_editor(
        editor: &BaseEditor,
        toolbar_override: Option<bool>,
        right_sidebar_override: Option<bool>,
        show_tab_strip: bool,
        show_workspace_status_bar: bool,
    ) -> ibis_office_shell::window_editors::EmbeddedChromePolicy {
        let path = editor.file_path();
        let file_name = editor.file_name.as_deref();
        let kind = editor.format.kind();
        let read_only = editor.read_only || editor.is_read_only();
        let ai_active =
            editor.is_ai_assistant_open() || (editor.ai_panel_is_open() && editor.sidebar_open);
        workspace_chrome_policy(
            path.as_deref(),
            file_name,
            kind,
            read_only,
            editor.has_document,
            ai_active,
            toolbar_override,
            right_sidebar_override,
            show_tab_strip,
            show_workspace_status_bar,
        )
    }

    fn editor_metadata(editor: &Entity<BaseEditor>, cx: &App) -> (Option<PathBuf>, String, Kind, bool) {
        let e = editor.read(cx);
        let path = e.file_path();
        let kind = e.format.kind();
        let is_law = e.is_law_document();
        let title = if !e.has_document {
            ibis_office_shell::i18n::text("file.start-window").to_string()
        } else {
            e.file_name
                .as_ref()
                .map(|s| s.to_string())
                .or_else(|| {
                    path.as_ref()
                        .and_then(|p| p.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| "無題".to_owned())
        };
        (path, title, kind, is_law)
    }

    fn pane_mut(&mut self, id: PaneId) -> Option<&mut PaneGroup<Entity<BaseEditor>>> {
        self.panes.iter_mut().find(|p| p.id == id)
    }

    fn pane(&self, id: PaneId) -> Option<&PaneGroup<Entity<BaseEditor>>> {
        self.panes.iter().find(|p| p.id == id)
    }

    pub(crate) fn focus_active_editor(&self, window: &mut Window, cx: &mut App) {
        if let Some(editor) = self.active_editor(cx) {
            let focus = editor.read(cx).focus_handle.clone();
            focus.focus(window, cx);
        }
    }

    fn maybe_auto_rename_pending_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_auto_name_tabs.is_empty() {
            return;
        }
        let mut live_ids = std::collections::HashSet::new();
        let mut candidates = Vec::new();
        for pane in &self.panes {
            for tab in &pane.tabs {
                live_ids.insert(tab.id);
                if let Some(&(last_rev, was_dirty)) = self.pending_auto_name_tabs.get(&tab.id)
                    && let TabState::Resident(editor) = &tab.state
                    && let Some(old_path) = tab.path.clone()
                {
                    let e = editor.read(cx);
                    let rev = e.document.revision();
                    let is_dirty = e.is_dirty();
                    let just_saved = was_dirty && !is_dirty;
                    if just_saved || rev != last_rev {
                        candidates.push((tab.id, editor.clone(), old_path, rev, is_dirty, just_saved));
                    }
                }
            }
        }
        self.pending_auto_name_tabs.retain(|id, _| live_ids.contains(id));

        #[cfg(not(target_family = "wasm"))]
        let mut renamed_any = false;
        for (tab_id, editor, old_path, rev, is_dirty, just_saved) in candidates {
            self.pending_auto_name_tabs.insert(tab_id, (rev, is_dirty));
            let Ok(bytes) = editor.update(cx, |e, cx| e.host_bytes(window, cx)) else {
                continue;
            };
            let Ok(md) = String::from_utf8(bytes) else {
                continue;
            };
            if !(just_saved || crate::session::is_h1_confirmed_in_markdown(&md)) {
                continue;
            }
            let Some(title) = crate::session::extract_first_h1_title(&md) else {
                continue;
            };
            let Some(stem) = crate::session::sanitize_note_filename_stem(&title, 80) else {
                continue;
            };
            #[cfg(not(target_family = "wasm"))]
            {
                let Some(parent) = old_path.parent() else {
                    continue;
                };
                if old_path.file_stem().and_then(|s| s.to_str()) == Some(stem.as_str()) {
                    self.pending_auto_name_tabs.remove(&tab_id);
                    continue;
                }
                let target_path = crate::session::next_numbered_markdown_path(parent, &stem);
                if target_path == old_path || std::fs::rename(&old_path, &target_path).is_err() {
                    continue;
                }
                editor.update(cx, |e, _| e.retarget_renamed_path(target_path.clone()));
                let new_title = target_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("{stem}.md"));
                for pane in &mut self.panes {
                    for tab in &mut pane.tabs {
                        if tab.id == tab_id {
                            tab.path = Some(target_path.clone());
                            tab.title = new_title.clone();
                        }
                    }
                }
                self.pending_auto_name_tabs.remove(&tab_id);
                renamed_any = true;
            }
            #[cfg(target_family = "wasm")]
            {
                let Some(vault) = self.vault.clone() else {
                    continue;
                };
                let Some(old_rel) = vault.relative_path_for(&old_path) else {
                    continue;
                };
                if Path::new(&old_rel).file_stem().and_then(|s| s.to_str()) == Some(stem.as_str()) {
                    self.pending_auto_name_tabs.remove(&tab_id);
                    continue;
                }
                let parent_dir = old_rel.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
                let new_rel = crate::session::next_numbered_markdown_relative(
                    vault.files(),
                    parent_dir,
                    &stem,
                );
                if new_rel == old_rel {
                    self.pending_auto_name_tabs.remove(&tab_id);
                    continue;
                }
                // Ensure the latest H1 markdown is hydrated before moving & persisting.
                self.hydrate_web_vault_file(old_rel.clone(), md, cx);
                if self
                    .move_vault_entry(&old_rel, &new_rel, false, "自動リネーム", window, cx)
                    .is_ok()
                {
                    self.pending_auto_name_tabs.remove(&tab_id);
                }
            }
        }
        #[cfg(not(target_family = "wasm"))]
        if renamed_any {
            self.refresh_vault_folder(window, cx);
            self.save_workspace_session(cx);
        }
    }

    fn sync_tab_metadata_and_chrome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.maybe_auto_rename_pending_tabs(window, cx);
        let show_tabs = self.show_tab_strip();
        let show_ws_bar = self.show_workspace_status_bar();

        for pane in &mut self.panes {
            for tab in &mut pane.tabs {
                if let TabState::Resident(editor) = &tab.state {
                    let (path, title, kind, is_law) = Self::editor_metadata(editor, cx);
                    if path.is_some() {
                        tab.path = path;
                    }
                    tab.title = title;
                    tab.kind = kind;
                    tab.is_law = is_law;
                    let desired = Self::policy_for_editor(
                        editor.read(cx),
                        tab.toolbar_override,
                        tab.right_sidebar_override,
                        show_tabs,
                        show_ws_bar,
                    );
                    if editor.read(cx).embedded_chrome != Some(desired) {
                        editor.update(cx, |e, cx| e.set_embedded_chrome(Some(desired), cx));
                    }
                }
            }
        }

        let active = self.active_editor(cx);
        let active_id = active.as_ref().filter(|editor| editor.read(cx).has_document).map(Entity::entity_id);
        #[cfg(not(target_family = "wasm"))]
        let focused_document = active_id.filter(|_| window.is_window_active());
        #[cfg(target_family = "wasm")]
        let focused_document = active_id;
        let activated = focused_document.is_some() && self.last_active_document != focused_document;
        self.last_active_document = focused_document;
        let handle = window.window_handle();
        use ibis_office_shell::open_documents::OpenDocuments;
        for editor in self.all_editors(cx) {
            if active.as_ref().map(Entity::entity_id) != Some(editor.entity_id()) {
                OpenDocuments::sync_workspace_editor(cx, handle, &editor, false);
            }
        }

        // Keep OS window title and macOS menu bar synced with the active pane's editor.
        if let Some(active) = active {
            OpenDocuments::sync_workspace_editor(cx, handle, &active, activated);
            let e = active.read(cx);
            let title = if e.has_document {
                let base = e.display_title_formatted();
                if e.is_dirty() {
                    format!("{base} ● — Docs")
                } else {
                    format!("{base} — Docs")
                }
            } else if let Some(vault) = &self.vault {
                format!("{} — Docs", vault.display_name())
            } else {
                "Docs".to_owned()
            };
            if title != self.last_window_title {
                self.last_window_title = title.clone();
                window.set_window_title(&title);
            }
            #[cfg(target_os = "macos")]
            {
                active.update(cx, |editor, cx| {
                    ibis_office_shell::macos_menu::sync(editor, window, cx);
                });
            }
        }
        let editor_right_open = self.active_editor_right_sidebar_open(cx);
        self.right_sidebar_open = resolve_workspace_right_sidebar_on_editor_change(
            editor_right_open,
            self.last_editor_right_open,
            self.right_sidebar_open,
        );
        self.last_editor_right_open = editor_right_open;
    }

    fn sync_vault_to_all_editors(&self, window: &mut Window, cx: &mut Context<Self>) {
        let vault = self.vault.clone();
        for editor in self.all_editors(cx) {
            let folder = vault.clone();
            editor.update(cx, |e, cx| e.attach_vault_folder(folder, window, cx));
        }
    }

    pub(crate) fn refresh_git_snapshot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self
            .vault
            .as_ref()
            .filter(|v| v.has_git())
            .map(|v| v.root().to_path_buf())
        else {
            self.git_snapshot = None;
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let snapshot = cx
                .background_executor()
                .spawn(async move { inspect_git_snapshot(&root, 15) })
                .await;
            let _ = this.update(cx, |ws, cx| {
                ws.git_snapshot = snapshot;
                cx.notify();
            });
        })
        .detach();
    }

    fn active_editor_right_sidebar_open(&self, cx: &App) -> bool {
        self.active_editor(cx).is_some_and(|editor| {
            let e = editor.read(cx);
            (e.embedded_chrome.is_none_or(|p| p.show_right_sidebar) && e.sidebar_open)
                || (e.ai_panel_is_open() && e.sidebar_open)
                || e.is_ai_assistant_open()
        })
    }

    fn close_active_editor_right_sidebar(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.pane_mut(self.active_pane).and_then(|p| p.active_mut())
            && tab.right_sidebar_override == Some(true)
        {
            tab.right_sidebar_override = None;
        }
        if let Some(editor) = self.active_editor(cx)
            && self.active_editor_right_sidebar_open(cx)
        {
            editor.update(cx, |e, cx| {
                if e.ai_panel_is_open() {
                    e.show_document_sidebar();
                }
                e.sidebar_open = false;
                if e.is_ai_assistant_open() {
                    e.hide_ai_assistant_panel(cx);
                }
                cx.notify();
            });
        }
        self.last_editor_right_open = false;
    }

    pub(crate) fn open_right_panel(
        &mut self,
        panel: RightPanelKind,
        cx: &mut Context<Self>,
    ) {
        self.close_active_editor_right_sidebar(cx);
        self.right_sidebar_open = true;
        self.right_panel = panel;
        cx.notify();
    }

    pub(crate) fn toggle_right_sidebar(&mut self, cx: &mut Context<Self>) {
        if self.right_sidebar_open {
            self.right_sidebar_open = false;
            cx.notify();
        } else {
            self.open_right_panel(self.right_panel, cx);
        }
    }

    pub(crate) fn open_ai_assistant_for_active_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.active_editor(cx) else {
            return;
        };
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            let currently_open = {
                let e = editor.read(cx);
                (e.ai_panel_is_open() && e.sidebar_open) || e.is_ai_assistant_open()
            };
            if currently_open {
                editor.update(cx, |e, cx| {
                    if e.ai_panel_is_open() && e.sidebar_open {
                        e.toggle_ai_panel(window, cx);
                    }
                    if e.is_ai_assistant_open() {
                        e.hide_ai_assistant_panel(cx);
                    }
                });
                if let Some(tab) = self.pane_mut(self.active_pane).and_then(|p| p.active_mut()) {
                    tab.right_sidebar_override = None;
                }
                self.last_editor_right_open = false;
            } else {
                if let Some(tab) = self.pane_mut(self.active_pane).and_then(|p| p.active_mut()) {
                    tab.right_sidebar_override = Some(true);
                }
                editor.update(cx, |e, cx| {
                    e.toggle_ai_panel(window, cx);
                });
                self.right_sidebar_open = false;
                self.last_editor_right_open = true;
            }
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let vault = self.vault.clone();
            let currently_open = editor.read(cx).is_ai_assistant_open();
            if currently_open {
                editor.update(cx, |e, cx| e.hide_ai_assistant_panel(cx));
                if let Some(tab) = self.pane_mut(self.active_pane).and_then(|p| p.active_mut()) {
                    tab.right_sidebar_override = None;
                }
                self.last_editor_right_open = false;
            } else {
                if let Some(tab) = self.pane_mut(self.active_pane).and_then(|p| p.active_mut()) {
                    tab.right_sidebar_override = Some(true);
                }
                editor.update(cx, |e, cx| {
                    e.attach_vault_folder(vault, window, cx);
                    e.open_ai_assistant_panel(window, cx);
                });
                self.right_sidebar_open = false;
                self.last_editor_right_open = true;
            }
        }
        cx.notify();
    }

    pub(crate) fn toggle_markdown_source_for_active_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.active_editor(cx) else {
            return;
        };
        let handle = editor.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        window.dispatch_action(
            Box::new(ibis_office_shell::actions::ToggleMarkdownSource),
            cx,
        );
        cx.notify();
    }

    pub(crate) fn toggle_inspector_for_active_pane(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor(cx) else {
            return;
        };
        let (ai_open, currently_shown) = {
            let e = editor.read(cx);
            (
                e.is_ai_assistant_open() || (e.ai_panel_is_open() && e.sidebar_open),
                e.embedded_chrome.is_none_or(|p| p.show_right_sidebar) && e.sidebar_open,
            )
        };
        if ai_open {
            if let Some(tab) = self.pane_mut(self.active_pane).and_then(|p| p.active_mut()) {
                tab.right_sidebar_override = Some(true);
            }
            editor.update(cx, |e, cx| {
                e.show_document_sidebar();
                cx.notify();
            });
            self.right_sidebar_open = false;
            self.last_editor_right_open = true;
            cx.notify();
            return;
        }
        let next = !currently_shown;
        if let Some(tab) = self.pane_mut(self.active_pane).and_then(|p| p.active_mut()) {
            tab.right_sidebar_override = Some(next);
        }
        editor.update(cx, |e, cx| {
            e.sidebar_open = next;
            cx.notify();
        });
        if next {
            self.right_sidebar_open = false;
        }
        self.last_editor_right_open = next;
        cx.notify();
    }

    pub(crate) fn toggle_outline_panel(&mut self, cx: &mut Context<Self>) {
        if self.right_sidebar_open && self.right_panel == RightPanelKind::Outline {
            self.right_sidebar_open = false;
            cx.notify();
        } else {
            self.open_right_panel(RightPanelKind::Outline, cx);
        }
    }

    pub(crate) fn jump_to_outline_target(
        &mut self,
        target: OutlineTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.active_editor(cx) else {
            return;
        };
        match target {
            OutlineTarget::Paragraph(id) => {
                editor.update(cx, |e, cx| e.reveal_body_paragraph(id, cx));
            }
            OutlineTarget::Slide(slide_id) => {
                editor.update(cx, |e, cx| {
                    e.set_current_slide(slide_id);
                    cx.notify();
                });
            }
        }
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    fn enforce_tab_budget(&mut self, cx: &App) {
        enforce_resident_tab_budget(&mut self.panes, MAX_CLEAN_RESIDENT_TABS, |editor| {
            editor.read(cx).is_dirty()
        });
    }

    fn ensure_tab_resident(
        &mut self,
        pane_id: PaneId,
        tab_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<BaseEditor>> {
        let (needs_spawn, path, toolbar_override, right_sidebar_override) = {
            let tab = self.pane(pane_id)?.tabs.get(tab_idx)?;
            if let TabState::Resident(ed) = &tab.state {
                return Some(ed.clone());
            }
            (true, tab.path.clone(), tab.toolbar_override, tab.right_sidebar_override)
        };
        if !needs_spawn {
            return None;
        }
        let show_tabs = self.show_tab_strip();
        let show_ws_bar = self.show_workspace_status_bar();
        let vault = self.vault.clone();
        #[cfg(target_family = "wasm")]
        let mut pending_fetch: Option<(String, String, String)> = None;
        let editor = cx.new(|cx| {
            let mut e = BaseEditor::new(ibis_doc_model::Presentation::new(), window, cx);
            if let Some(ref path) = path {
                #[cfg(not(target_family = "wasm"))]
                e.open_restored_path(path.clone(), None, window, cx);
                #[cfg(target_family = "wasm")]
                if let Some(ref v) = vault
                    && let Some(rel) = v.relative_path_for(path)
                {
                    let file_name = std::path::Path::new(&rel)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&rel)
                        .to_string();
                    if let Some(bytes) = v.bytes_for(&rel) {
                        ibis_office_shell::web::notify_github_file_opened(&rel, &file_name);
                        e.open_web_bytes(file_name, bytes, false, window, cx);
                    } else if v.is_connected_web_vault() {
                        let encoded: String = rel
                            .as_bytes()
                            .iter()
                            .flat_map(|&b| {
                                if b.is_ascii_alphanumeric()
                                    || matches!(b, b'-' | b'_' | b'.' | b'~')
                                {
                                    vec![b as char]
                                } else {
                                    format!("%{b:02X}").chars().collect()
                                }
                            })
                            .collect();
                        pending_fetch = Some((
                            rel,
                            file_name,
                            format!("/api/github/file?path={encoded}"),
                        ));
                    }
                }
            }
            e.attach_vault_folder(vault, window, cx);
            e.embedded_chrome = Some(Self::policy_for_editor(
                &e,
                toolbar_override,
                right_sidebar_override,
                show_tabs,
                show_ws_bar,
            ));
            e
        });
        #[cfg(target_family = "wasm")]
        if let Some((rel, file_name, url)) = pending_fetch {
            let editor_for_fetch = editor.clone();
            cx.spawn_in(window, async move |this, cx| {
                if let Ok((_fetched_name, bytes)) = ibis_office_shell::web::fetch_url(&url).await {
                    ibis_office_shell::web::notify_github_file_opened(&rel, &file_name);
                    let _ = this.update_in(cx, |ws, window, cx| {
                        let show_tabs = ws.show_tab_strip();
                        let show_ws_bar = ws.show_workspace_status_bar();
                        ws.hydrate_web_vault_bytes(rel, bytes.clone(), cx);
                        editor_for_fetch.update(cx, |e, cx| {
                            e.open_web_bytes(file_name, bytes, false, window, cx);
                            e.embedded_chrome = Some(Self::policy_for_editor(
                                e,
                                toolbar_override,
                                right_sidebar_override,
                                show_tabs,
                                show_ws_bar,
                            ));
                        });
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        if let Some(tab) = self.pane_mut(pane_id).and_then(|p| p.tabs.get_mut(tab_idx)) {
            tab.state = TabState::Resident(editor.clone());
        }
        self.enforce_tab_budget(cx);
        Some(editor)
    }

    pub(crate) fn activate_tab(
        &mut self,
        pane_id: PaneId,
        tab_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let seq = self.next_seq();
        self.active_pane = pane_id;
        if let Some(pane) = self.pane_mut(pane_id) {
            pane.activate_index(tab_idx, seq);
        }
        let _ = self.ensure_tab_resident(pane_id, tab_idx, window, cx);
        if let Some(path) = self
            .pane(pane_id)
            .and_then(|p| p.tabs.get(tab_idx))
            .and_then(|t| t.path.clone())
        {
            self.reveal_path_in_vault_tree(&path);
        }
        self.enforce_tab_budget(cx);
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    pub(crate) fn set_left_panel(
        &mut self,
        panel: LeftPanelKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.left_sidebar_open = true;
        self.left_panel = panel;
        self.vault_tree_limit = TREE_ROW_LIMIT;
        if panel != LeftPanelKind::Vault {
            self.inline_vault_create = None;
            self.inline_vault_rename = None;
            self.pending_vault_delete = None;
            self.vault_switcher_open = false;
        }
        let placeholder = match panel {
            LeftPanelKind::Vault => "フィルタ / 新規メモ名…",
            LeftPanelKind::Search => "Vault 内を全文検索…",
            LeftPanelKind::Tags => "タグを絞り込み…",
            LeftPanelKind::Git => "フィルタ / 新規メモ名…",
        };
        self.vault_filter.update(cx, |s, cx| {
            s.set_placeholder(placeholder, window, cx);
        });
        if panel == LeftPanelKind::Search {
            let q = self.vault_filter.read(cx).value().trim().to_owned();
            self.refresh_content_search(&q);
        }
        cx.notify();
    }

    pub(crate) fn reveal_path_in_vault_tree(&mut self, path: &Path) {
        if let Some(vault) = self.vault.as_ref()
            && let Some(rel) = vault.relative_path_for(path)
            && let Some((parent_rel, _)) = rel.rsplit_once('/')
        {
            crate::session::expand_ancestor_dirs(&mut self.collapsed_dirs, parent_rel);
        }
    }

    pub(crate) fn toggle_collapse_all_vault_dirs(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault.as_ref() else {
            return;
        };
        let mut all_dirs = BTreeSet::new();
        for rel in vault.files() {
            let mut acc = String::new();
            let parts: Vec<&str> = rel.split('/').collect();
            if parts.len() > 1 {
                for seg in &parts[..parts.len() - 1] {
                    if !acc.is_empty() {
                        acc.push('/');
                    }
                    acc.push_str(seg);
                    all_dirs.insert(acc.clone());
                }
            }
        }
        for dir in &self.created_empty_dirs {
            let mut acc = String::new();
            for seg in dir.split('/').filter(|s| !s.is_empty()) {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(seg);
                all_dirs.insert(acc.clone());
            }
        }
        if all_dirs.is_empty() {
            return;
        }
        if self.collapsed_dirs.len() >= all_dirs.len() {
            self.collapsed_dirs.clear();
        } else {
            self.collapsed_dirs = all_dirs;
        }
        cx.notify();
    }

    fn reveal_excerpt_in_active_editor(&mut self, excerpt: &str, line: usize, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor(cx) else {
            return;
        };
        let target_para = {
            let ed = editor.read(cx);
            crate::outline::find_paragraph_for_excerpt(ed.presentation(), excerpt, line)
        };
        if let Some(para_id) = target_para {
            editor.update(cx, |e, cx| e.reveal_body_paragraph(para_id, cx));
        }
    }

    pub fn open_path_at_excerpt_in_active_pane(
        &mut self,
        path: PathBuf,
        line: usize,
        excerpt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_path_in_active_pane(path, window, cx);
        self.reveal_excerpt_in_active_editor(&excerpt, line, cx);
    }

    pub fn open_path_at_excerpt_in_split_pane(
        &mut self,
        path: PathBuf,
        line: usize,
        excerpt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_path_in_split_pane(path, window, cx);
        self.reveal_excerpt_in_active_editor(&excerpt, line, cx);
    }

    pub fn open_path_in_active_pane(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane_id = self.active_pane;
        self.open_path_in_pane(pane_id, path, window, cx);
    }

    pub fn open_path_in_split_pane(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_pane = match self.layout.other_pane(self.active_pane) {
            Some(other) => other,
            None => self.split_pane(window, cx),
        };
        self.open_path_in_pane(target_pane, path, window, cx);
    }

    pub fn open_path_in_pane(
        &mut self,
        pane_id: PaneId,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_path_in_pane_inner(pane_id, path, PathOpenSource::User, window, cx);
    }

    fn open_path_in_pane_inner(
        &mut self,
        pane_id: PaneId,
        path: PathBuf,
        source: PathOpenSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let record_history = source != PathOpenSource::History;
        self.reveal_path_in_vault_tree(&path);
        // Deduplicate: if any tab in this workspace already shows `path`, activate it.
        if self.activate_editor_by_path(&path, window, cx) {
            if record_history && let Some(pane) = self.pane_mut(self.active_pane) {
                pane.record_history(path);
            }
            return;
        }

        #[cfg(target_family = "wasm")]
        {
            if let Some(vault) = self.vault.clone()
                && let Some(rel) = vault.relative_path_for(&path)
            {
                let file_name = std::path::Path::new(&rel)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&rel)
                    .to_string();
                if let Some(bytes) = vault.bytes_for(&rel) {
                    ibis_office_shell::web::notify_github_file_opened(&rel, &file_name);
                    self.open_web_bytes_tab_in_pane(
                        pane_id,
                        Some(path),
                        file_name,
                        bytes,
                        window,
                        cx,
                    );
                    return;
                }
                if !vault.is_connected_web_vault() {
                    self.vault_status =
                        Some(format!("ファイル内容を読み込めません: {rel}").into());
                    cx.notify();
                    return;
                }
                let encoded: String = rel
                    .as_bytes()
                    .iter()
                    .flat_map(|&b| {
                        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                            vec![b as char]
                        } else {
                            format!("%{b:02X}").chars().collect()
                        }
                    })
                    .collect();
                let url = format!("/api/github/file?path={encoded}");
                let rel_clone = rel.clone();
                let path_clone = path.clone();
                cx.spawn_in(window, async move |this, cx| {
                    match ibis_office_shell::web::fetch_url(&url).await {
                        Ok((_fetched_name, bytes)) => {
                            let _ = this.update_in(cx, |ws, _, cx| {
                                ws.hydrate_web_vault_bytes(rel_clone.clone(), bytes.clone(), cx);
                            });
                            ibis_office_shell::web::notify_github_file_opened(&rel_clone, &file_name);
                            let _ = this.update_in(cx, |ws, window, cx| {
                                ws.open_web_bytes_tab_in_pane(
                                    pane_id,
                                    Some(path_clone),
                                    file_name,
                                    bytes,
                                    window,
                                    cx,
                                );
                            });
                        }
                        Err(err) => {
                            let _ = this.update_in(cx, |ws, _, cx| {
                                ws.vault_status =
                                    Some(format!("ファイル取得に失敗しました: {err}").into());
                                cx.notify();
                            });
                        }
                    }
                })
                .detach();
                return;
            }
        }

        let open = |editor: &mut BaseEditor, path, window: &mut Window, cx: &mut Context<BaseEditor>| {
            #[cfg(not(target_family = "wasm"))]
            if source == PathOpenSource::Session {
                editor.open_restored_path(path, None, window, cx);
                return;
            }
            editor.open_path(path, None, window, cx);
        };

        // Reuse the active tab if it's an empty replaceable start screen.
        let reuse_active = self.pane(pane_id).and_then(|p| {
            let tab = p.active()?;
            let editor = tab.state.resident()?;
            editor.read(cx).replaceable_by_open().then_some((p.active_tab, editor.clone()))
        });
        if let Some((tab_idx, editor)) = reuse_active {
            let show_tabs = self.show_tab_strip();
            let show_ws_bar = self.show_workspace_status_bar();
            let vault = self.vault.clone();
            editor.update(cx, |e, cx| {
                open(e, path.clone(), window, cx);
                e.attach_vault_folder(vault, window, cx);
                e.embedded_chrome =
                    Some(Self::policy_for_editor(e, None, None, show_tabs, show_ws_bar));
            });
            let (p, title, kind, is_law) = Self::editor_metadata(&editor, cx);
            let resolved_path = p.unwrap_or(path);
            let seq = self.next_seq();
            if let Some(pane) = self.pane_mut(pane_id) {
                if let Some(tab) = pane.tabs.get_mut(tab_idx) {
                    tab.path = Some(resolved_path.clone());
                    tab.title = title;
                    tab.kind = kind;
                    tab.is_law = is_law;
                    tab.last_used_seq = seq;
                    tab.toolbar_override = None;
                    tab.right_sidebar_override = None;
                }
                if record_history {
                    pane.record_history(resolved_path);
                }
            }
            self.active_pane = pane_id;
            self.focus_active_editor(window, cx);
            cx.notify();
            return;
        }

        // Otherwise create a new tab in `pane_id`.
        let show_tabs = should_show_tab_strip(self.layout.is_split(), self.total_tabs() + 1);
        let show_ws_bar = should_show_workspace_status_bar(
            self.vault.is_some(),
            self.left_sidebar_open,
            self.right_sidebar_open,
            self.base_view.open,
            show_tabs,
        );
        let tab_id = self.alloc_tab_id();
        let seq = self.next_seq();
        let path_for_open = path.clone();
        let vault = self.vault.clone();
        let editor = cx.new(|cx| {
            let mut e = BaseEditor::new(ibis_doc_model::Presentation::new(), window, cx);
            open(&mut e, path_for_open, window, cx);
            e.attach_vault_folder(vault, window, cx);
            e.embedded_chrome = Some(Self::policy_for_editor(
                &e,
                None,
                None,
                show_tabs,
                show_ws_bar,
            ));
            e
        });
        let (p, title, kind, is_law) = Self::editor_metadata(&editor, cx);
        let resolved_path = p.unwrap_or(path);
        let tab = TabEntry {
            id: tab_id,
            path: Some(resolved_path.clone()),
            title,
            kind,
            is_law,
            pinned: false,
            last_used_seq: seq,
            toolbar_override: None,
            right_sidebar_override: None,
            state: TabState::Resident(editor),
        };
        if let Some(pane) = self.pane_mut(pane_id) {
            pane.tabs.push(tab);
            pane.active_tab = pane.tabs.len() - 1;
            if record_history {
                pane.record_history(resolved_path);
            }
        }
        self.active_pane = pane_id;
        self.enforce_tab_budget(cx);
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    pub(crate) fn navigate_pane_back(
        &mut self,
        pane_id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.pane_mut(pane_id).and_then(|p| p.go_back()) else {
            return;
        };
        self.open_path_in_pane_inner(pane_id, target, PathOpenSource::History, window, cx);
    }

    pub(crate) fn navigate_pane_forward(
        &mut self,
        pane_id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.pane_mut(pane_id).and_then(|p| p.go_forward()) else {
            return;
        };
        self.open_path_in_pane_inner(pane_id, target, PathOpenSource::History, window, cx);
    }

    pub(crate) fn toggle_pin_tab(
        &mut self,
        pane_id: PaneId,
        tab_idx: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(pane) = self.pane_mut(pane_id) {
            let _ = pane.toggle_pin(tab_idx);
            self.save_workspace_session(cx);
            cx.notify();
        }
    }

    pub(crate) fn toggle_pin_active_tab(&mut self, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        if let Some(idx) = self.pane(pane_id).map(|p| p.active_tab) {
            self.toggle_pin_tab(pane_id, idx, cx);
        }
    }

    pub(crate) fn move_active_tab_to_other_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let src_id = self.active_pane;
        let tab_count = self.pane(src_id).map_or(0, |p| p.tabs.len());
        if tab_count <= 1 && !self.layout.is_split() {
            return;
        }
        let dst_id = match self.layout.other_pane(src_id) {
            Some(other) => other,
            None => {
                // Split and then move the original tab into the new pane, dropping its empty placeholder.
                let new_pane = self.split_pane(window, cx);
                self.active_pane = src_id;
                new_pane
            }
        };
        let Some(src_idx) = self.pane(src_id).map(|p| p.active_tab) else {
            return;
        };
        let Some(tab) = self.pane_mut(src_id).and_then(|p| p.remove_tab(src_idx)) else {
            return;
        };
        let src_empty = self.pane(src_id).is_some_and(|p| p.tabs.is_empty());
        let seq = self.next_seq();
        if let Some(dst) = self.pane_mut(dst_id) {
            // Drop replaceable start placeholder in destination pane if it's the sole tab.
            if dst.tabs.len() == 1
                && dst.tabs[0].path.is_none()
                && dst.tabs[0]
                    .state
                    .resident()
                    .is_some_and(|e| e.read(cx).replaceable_by_open())
            {
                dst.tabs.clear();
            }
            let mut moved = tab;
            moved.last_used_seq = seq;
            dst.tabs.push(moved);
            dst.active_tab = dst.tabs.len() - 1;
            if let Some(path) = dst.active().and_then(|t| t.path.clone()) {
                dst.record_history(path);
            }
        }
        if src_empty {
            self.panes.retain(|p| p.id != src_id);
            self.layout = SplitLayout::Single(dst_id);
        }
        self.active_pane = dst_id;
        self.focus_active_editor(window, cx);
        self.save_workspace_session(cx);
        cx.notify();
    }

    pub(crate) fn reopen_last_closed_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(record) = self.closed_tabs.pop() {
            #[cfg(not(target_family = "wasm"))]
            if !record.path.is_file() {
                continue;
            }
            #[cfg(target_family = "wasm")]
            {
                let exists = self
                    .vault
                    .as_ref()
                    .and_then(|v| v.relative_path_for(&record.path))
                    .is_some();
                if !exists {
                    continue;
                }
            }
            let target_pane = if self.pane(record.pane_id).is_some() {
                record.pane_id
            } else {
                self.active_pane
            };
            self.open_path_in_pane(target_pane, record.path, window, cx);
            if record.pinned
                && let Some(idx) = self.pane(target_pane).map(|p| p.active_tab)
            {
                self.toggle_pin_tab(target_pane, idx, cx);
            }
            return;
        }
    }

    pub(crate) fn create_and_open_vault_note(
        &mut self,
        full_path: PathBuf,
        rel_label: &str,
        open_in_split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stem = full_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(rel_label);
        let initial_content = format!("# {stem}\n\n");

        #[cfg(target_family = "wasm")]
        {
            let rel_path = self
                .vault
                .as_ref()
                .and_then(|v| full_path.strip_prefix(v.root()).ok())
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|| rel_label.to_owned());
            if let Some((parent_rel, _)) = rel_path.rsplit_once('/') {
                crate::session::expand_ancestor_dirs(&mut self.collapsed_dirs, parent_rel);
            }
            let already_exists = self
                .vault
                .as_ref()
                .is_some_and(|v| v.files().iter().any(|f| f.eq_ignore_ascii_case(&rel_path)));
            if !already_exists {
                self.hydrate_web_vault_file(rel_path.clone(), initial_content.clone(), cx);
                ibis_office_shell::web::persist_web_vault_file(&rel_path, initial_content.as_bytes());
            }
            self.vault_status = None;
            let file_name = full_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&rel_path)
                .to_owned();
            if open_in_split {
                self.open_path_in_split_pane(full_path, window, cx);
            } else if already_exists {
                self.open_path_in_active_pane(full_path, window, cx);
            } else {
                self.open_web_bytes_tab_with_path(
                    Some(full_path),
                    file_name,
                    initial_content.into_bytes(),
                    window,
                    cx,
                );
            }
            return;
        }

        #[cfg(not(target_family = "wasm"))]
        {
            if let Some(vault) = self.vault.as_ref()
                && let Ok(rel) = full_path.strip_prefix(vault.root())
                && let Some(parent_rel) = rel.parent().and_then(|p| p.to_str())
            {
                let parent_slash = parent_rel.replace('\\', "/");
                crate::session::expand_ancestor_dirs(&mut self.collapsed_dirs, &parent_slash);
            }
            if !full_path.exists() {
                if let Some(parent) = full_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Err(err) = std::fs::write(&full_path, initial_content) {
                    self.vault_status = Some(format!("ノートを作成できません: {err}").into());
                    cx.notify();
                    return;
                }
                self.vault_status = None;
                self.refresh_vault_folder(window, cx);
            }
            if open_in_split {
                self.open_path_in_split_pane(full_path, window, cx);
            } else {
                self.open_path_in_active_pane(full_path, window, cx);
            }
        }
    }

    pub(crate) fn start_inline_vault_create(
        &mut self,
        kind: InlineCreateKind,
        parent_dir: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.vault.is_none() {
            self.pick_vault_folder(window, cx);
            return;
        }
        let parent_dir = parent_dir.into();
        self.left_sidebar_open = true;
        self.left_panel = LeftPanelKind::Vault;
        self.inline_vault_rename = None;
        self.pending_vault_delete = None;
        self.vault_status = None;
        if !self.vault_filter.read(cx).value().is_empty() {
            self.vault_filter.update(cx, |s, cx| s.set_value("", window, cx));
        }
        if !parent_dir.is_empty() {
            crate::session::expand_ancestor_dirs(&mut self.collapsed_dirs, &parent_dir);
        }
        let placeholder = match kind {
            InlineCreateKind::Note => "メモ名（空欄Enterで自動命名）",
            InlineCreateKind::Folder => "フォルダ名（Enter で作成）",
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => {
                    if let Some(create) = this.inline_vault_create.as_mut()
                        && create.error.is_some()
                    {
                        create.error = None;
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { secondary, .. } => {
                    this.commit_inline_vault_create(*secondary, window, cx);
                }
                _ => {}
            }
        });
        input.update(cx, |state, cx| state.focus(window, cx));
        self.inline_vault_create = Some(InlineVaultCreate {
            kind,
            parent_dir,
            input,
            error: None,
            _sub: sub,
        });
        cx.notify();
    }

    pub(crate) fn cancel_inline_vault_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inline_vault_create.take().is_some() {
            self.focus_active_editor(window, cx);
            cx.notify();
        }
    }

    pub(crate) fn commit_inline_vault_create(
        &mut self,
        open_in_split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((kind, parent_dir, raw_name)) = self.inline_vault_create.as_ref().map(|c| {
            (
                c.kind,
                c.parent_dir.clone(),
                c.input.read(cx).value().trim().to_owned(),
            )
        }) else {
            return;
        };
        let Some(vault) = self.vault.clone() else {
            self.inline_vault_create = None;
            cx.notify();
            return;
        };

        match kind {
            InlineCreateKind::Note => {
                if raw_name.is_empty() {
                    self.inline_vault_create = None;
                    self.new_markdown_note_in_dir(&parent_dir, open_in_split, window, cx);
                    return;
                }
                let Some((rel, full_path)) = crate::session::resolve_new_markdown_note_in_dir(
                    vault.root(),
                    &parent_dir,
                    &raw_name,
                ) else {
                    if let Some(create) = self.inline_vault_create.as_mut() {
                        create.error =
                            Some("ファイル名を確認してください（.. や .始まりは不可）".into());
                    }
                    cx.notify();
                    return;
                };
                #[cfg(target_family = "wasm")]
                let exists = vault
                    .files()
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(&rel));
                #[cfg(not(target_family = "wasm"))]
                let exists = full_path.exists();
                if exists {
                    if let Some(create) = self.inline_vault_create.as_mut() {
                        create.error = Some("同名のファイルが既に存在します".into());
                    }
                    cx.notify();
                    return;
                }
                self.inline_vault_create = None;
                self.create_and_open_vault_note(full_path, &rel, open_in_split, window, cx);
            }
            InlineCreateKind::Folder => {
                let Some((rel, full_path)) = crate::session::resolve_new_folder_in_dir(
                    vault.root(),
                    &parent_dir,
                    &raw_name,
                ) else {
                    if let Some(create) = self.inline_vault_create.as_mut() {
                        create.error =
                            Some("フォルダ名を入力してください（.. や .始まりは不可）".into());
                    }
                    cx.notify();
                    return;
                };
                #[cfg(not(target_family = "wasm"))]
                if let Err(err) = std::fs::create_dir_all(&full_path) {
                    if let Some(create) = self.inline_vault_create.as_mut() {
                        create.error = Some(format!("フォルダを作成できません: {err}").into());
                    }
                    cx.notify();
                    return;
                }
                #[cfg(target_family = "wasm")]
                let _ = full_path;
                self.created_empty_dirs.insert(rel.clone());
                crate::session::expand_ancestor_dirs(&mut self.collapsed_dirs, &rel);
                self.inline_vault_create = None;
                self.vault_status = None;
                cx.notify();
            }
        }
    }

    pub(crate) fn start_inline_vault_rename(
        &mut self,
        target_rel: impl Into<String>,
        is_dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.vault.is_none() {
            return;
        }
        let target_rel = target_rel.into();
        self.inline_vault_create = None;
        self.pending_vault_delete = None;
        self.vault_status = None;
        let initial_name = target_rel
            .rsplit_once('/')
            .map(|(_, name)| name)
            .unwrap_or(&target_rel)
            .to_owned();
        let placeholder = if is_dir {
            "新しいフォルダ名（Enter で変更）"
        } else {
            "新しい名前（パス指定で移動可 · Enter）"
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        input.update(cx, |state, cx| {
            state.set_value(initial_name, window, cx);
            state.focus(window, cx);
        });
        let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => {
                    if let Some(rename) = this.inline_vault_rename.as_mut()
                        && rename.error.is_some()
                    {
                        rename.error = None;
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    this.commit_inline_vault_rename(window, cx);
                }
                _ => {}
            }
        });
        self.inline_vault_rename = Some(InlineVaultRename {
            target_rel,
            is_dir,
            input,
            error: None,
            _sub: sub,
        });
        cx.notify();
    }

    pub(crate) fn cancel_inline_vault_rename(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.inline_vault_rename.take().is_some() {
            self.focus_active_editor(window, cx);
            cx.notify();
        }
    }

    pub(crate) fn commit_inline_vault_rename(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((old_rel, is_dir, raw_new)) = self.inline_vault_rename.as_ref().map(|r| {
            (
                r.target_rel.clone(),
                r.is_dir,
                r.input.read(cx).value().trim().to_owned(),
            )
        }) else {
            return;
        };
        let Some(vault) = self.vault.clone() else {
            self.inline_vault_rename = None;
            cx.notify();
            return;
        };
        let Some((new_rel, _)) = crate::session::resolve_rename_target_in_vault(
            vault.root(),
            &old_rel,
            &raw_new,
            is_dir,
        ) else {
            if let Some(rename) = self.inline_vault_rename.as_mut() {
                rename.error = Some("名前を確認してください（.. や .始まりは不可）".into());
            }
            cx.notify();
            return;
        };
        if new_rel == old_rel {
            self.inline_vault_rename = None;
            cx.notify();
            return;
        }
        match self.move_vault_entry(&old_rel, &new_rel, is_dir, "名前変更", window, cx) {
            Ok(_) => {
                self.inline_vault_rename = None;
                cx.notify();
            }
            Err(err) => {
                if let Some(rename) = self.inline_vault_rename.as_mut() {
                    rename.error = Some(err.into());
                }
                cx.notify();
            }
        }
    }

    pub(crate) fn move_vault_entry_to_dir(
        &mut self,
        old_rel: &str,
        dest_dir: &str,
        is_dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(new_rel) =
            crate::session::resolve_drop_target_in_vault(old_rel, dest_dir, is_dir)
        else {
            return;
        };
        self.inline_vault_create = None;
        self.inline_vault_rename = None;
        self.pending_vault_delete = None;
        if let Err(err) = self.move_vault_entry(old_rel, &new_rel, is_dir, "移動", window, cx) {
            self.vault_status = Some(err.into());
            cx.notify();
        }
    }

    fn move_vault_entry(
        &mut self,
        old_rel: &str,
        new_rel: &str,
        is_dir: bool,
        action_label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        let Some(vault) = self.vault.clone() else {
            return Err("Vault が開かれていません".to_owned());
        };
        if new_rel == old_rel {
            return Ok(0);
        }
        let old_full = vault.root().join(old_rel);
        let new_full = vault.root().join(new_rel);

        #[cfg(target_family = "wasm")]
        let target_exists = if is_dir {
            let prefix = format!("{new_rel}/");
            vault.files().iter().any(|f| f.starts_with(&prefix))
                || self.created_empty_dirs.contains(new_rel)
        } else {
            vault.files().iter().any(|f| f.eq_ignore_ascii_case(new_rel))
        };
        #[cfg(not(target_family = "wasm"))]
        let target_exists = new_full.exists();
        if target_exists {
            return Err("同名のファイルまたはフォルダが既に存在します".to_owned());
        }

        #[cfg(not(target_family = "wasm"))]
        let rewritten_links: usize = {
            if let Some(parent) = new_full.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(err) = std::fs::rename(&old_full, &new_full) {
                return Err(format!("{action_label}できません: {err}"));
            }
            let old_prefix = format!("{old_rel}/");
            let mut total_rewritten: usize = 0;
            for rel in vault.files() {
                let actual_rel = if is_dir {
                    if let Some(rest) = rel.strip_prefix(&old_prefix) {
                        format!("{new_rel}/{rest}")
                    } else {
                        rel.clone()
                    }
                } else if rel == old_rel {
                    new_rel.to_owned()
                } else {
                    rel.clone()
                };
                let lower = actual_rel.to_ascii_lowercase();
                if !(lower.ends_with(".md") || lower.ends_with(".markdown")) {
                    continue;
                }
                let path = vault.root().join(&actual_rel);
                if let Ok(content) = std::fs::read_to_string(&path) {
                    let (updated, count) = crate::session::rewrite_markdown_links_for_rename(
                        &content, old_rel, new_rel, is_dir,
                    );
                    if count > 0 && std::fs::write(&path, updated).is_ok() {
                        total_rewritten += count;
                    }
                }
            }
            total_rewritten
        };
        #[cfg(target_family = "wasm")]
        let rewritten_links: usize = {
            let (updated_vault, changed_files, deleted_old_paths, count) =
                vault.with_renamed_entry(old_rel, new_rel, is_dir);
            let is_connected = updated_vault.is_connected_web_vault();
            self.vault = Some(Arc::new(updated_vault));
            if is_connected {
                for (rel_path, bytes) in changed_files {
                    ibis_office_shell::web::persist_web_vault_file(&rel_path, &bytes);
                }
                for old_file_rel in deleted_old_paths {
                    ibis_office_shell::web::delete_web_vault_file(&old_file_rel);
                }
            }
            count
        };

        // Retarget any open tabs affected by the move/rename.
        let old_dir_prefix = format!("{old_rel}/");
        for pane in &mut self.panes {
            #[cfg(target_family = "wasm")]
            let is_active_pane = pane.id == self.active_pane;
            #[cfg(target_family = "wasm")]
            let active_tab_idx = pane.active_tab;
            #[allow(unused_variables)]
            for (tab_idx, tab) in pane.tabs.iter_mut().enumerate() {
                let Some(tab_path) = tab.path.clone() else {
                    continue;
                };
                let matched_new = if is_dir {
                    vault
                        .relative_path_for(&tab_path)
                        .and_then(|rel| {
                            rel.strip_prefix(&old_dir_prefix)
                                .map(|rest| format!("{new_rel}/{rest}"))
                        })
                        .map(|updated_rel| vault.root().join(updated_rel))
                } else if same_workspace_file(&tab_path, &old_full) {
                    Some(new_full.clone())
                } else {
                    None
                };
                if let Some(updated_path) = matched_new {
                    if let TabState::Resident(editor) = &tab.state {
                        editor.update(cx, |e, _| e.retarget_renamed_path(updated_path.clone()));
                    }
                    if let Some(name) = updated_path.file_name().and_then(|n| n.to_str()) {
                        tab.title = name.to_owned();
                        #[cfg(target_family = "wasm")]
                        if is_active_pane
                            && tab_idx == active_tab_idx
                            && let Some(ref v) = self.vault
                            && let Some(updated_rel) = v.relative_path_for(&updated_path)
                        {
                            ibis_office_shell::web::notify_github_file_opened(&updated_rel, name);
                        }
                    }
                    tab.path = Some(updated_path);
                }
            }
        }

        if is_dir {
            let old_prefix = format!("{old_rel}/");
            let updated_empty: BTreeSet<String> = self
                .created_empty_dirs
                .iter()
                .map(|d| {
                    if d == old_rel {
                        new_rel.to_owned()
                    } else if let Some(rest) = d.strip_prefix(&old_prefix) {
                        format!("{new_rel}/{rest}")
                    } else {
                        d.clone()
                    }
                })
                .collect();
            self.created_empty_dirs = updated_empty;
            let updated_collapsed: BTreeSet<String> = self
                .collapsed_dirs
                .iter()
                .map(|d| {
                    if d == old_rel {
                        new_rel.to_owned()
                    } else if let Some(rest) = d.strip_prefix(&old_prefix) {
                        format!("{new_rel}/{rest}")
                    } else {
                        d.clone()
                    }
                })
                .collect();
            self.collapsed_dirs = updated_collapsed;
        }
        if let Some((parent_rel, _)) = new_rel.rsplit_once('/') {
            crate::session::expand_ancestor_dirs(&mut self.collapsed_dirs, parent_rel);
        }
        self.vault_status = None;
        self.vault_notice = if rewritten_links > 0 {
            Some(
                format!("{action_label}完了: {new_rel}（リンク {rewritten_links} 件を自動更新）")
                    .into(),
            )
        } else if action_label == "移動" {
            Some(format!("移動しました: {new_rel}").into())
        } else {
            None
        };
        self.refresh_vault_folder(window, cx);
        self.save_workspace_session(cx);
        cx.notify();
        Ok(rewritten_links)
    }

    pub(crate) fn request_vault_delete(
        &mut self,
        target_rel: impl Into<String>,
        is_dir: bool,
        cx: &mut Context<Self>,
    ) {
        self.inline_vault_create = None;
        self.inline_vault_rename = None;
        self.pending_vault_delete = Some(PendingVaultDelete {
            target_rel: target_rel.into(),
            is_dir,
        });
        cx.notify();
    }

    pub(crate) fn cancel_vault_delete(&mut self, cx: &mut Context<Self>) {
        if self.pending_vault_delete.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn confirm_vault_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(PendingVaultDelete { target_rel, is_dir }) = self.pending_vault_delete.take()
        else {
            return;
        };
        let Some(vault) = self.vault.clone() else {
            cx.notify();
            return;
        };
        let full_path = vault.root().join(&target_rel);

        #[cfg(not(target_family = "wasm"))]
        {
            if let Err(err) = crate::session::move_to_vault_trash(vault.root(), &target_rel) {
                self.vault_status = Some(format!(".trash へ移動できませんでした: {err}").into());
                cx.notify();
                return;
            }
            self.vault_notice = Some(format!(".trash へ移動しました: {target_rel}").into());
        }
        #[cfg(target_family = "wasm")]
        {
            let removed = vault.removed_entries_for(&target_rel, is_dir);
            let ts = ibis_office_shell::clock::unix_millis() / 1000;
            let is_connected = vault.is_connected_web_vault();
            let mut updated_vault = vault.with_removed_entry(&target_rel, is_dir);
            for (old_rel, maybe_bytes) in removed {
                if let Some(bytes) = maybe_bytes {
                    let leaf = Path::new(&old_rel)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("deleted");
                    let trash_rel = format!(".trash/{ts}-{leaf}");
                    updated_vault =
                        updated_vault.with_hydrated_bytes(trash_rel.clone(), bytes.clone());
                    if is_connected {
                        ibis_office_shell::web::persist_web_vault_file(&trash_rel, &bytes);
                    }
                }
                if is_connected {
                    ibis_office_shell::web::delete_web_vault_file(&old_rel);
                }
            }
            self.vault = Some(Arc::new(updated_vault));
            self.vault_notice = Some(format!(".trash へ移動しました: {target_rel}").into());
        }

        // Close any open tabs pointing to the deleted file or directory.
        let dir_prefix = format!("{target_rel}/");
        let mut to_close: Vec<(PaneId, usize)> = Vec::new();
        for pane in &self.panes {
            for (idx, tab) in pane.tabs.iter().enumerate() {
                let Some(tab_path) = tab.path.as_ref() else {
                    continue;
                };
                let matches = if is_dir {
                    vault
                        .relative_path_for(tab_path)
                        .is_some_and(|rel| rel == target_rel || rel.starts_with(&dir_prefix))
                } else {
                    same_workspace_file(tab_path, &full_path)
                };
                if matches {
                    to_close.push((pane.id, idx));
                }
            }
        }
        let show_tabs = self.show_tab_strip();
        let show_ws_bar = self.show_workspace_status_bar();
        for (pane_id, idx) in to_close.into_iter().rev() {
            if let Some(pane) = self.pane_mut(pane_id) {
                pane.remove_tab(idx);
                if pane.tabs.is_empty() {
                    let tab_id = self.alloc_tab_id();
                    let seq = self.next_seq();
                    let editor = cx.new(|cx| {
                        let mut e =
                            BaseEditor::new(ibis_doc_model::Presentation::new(), window, cx);
                        e.embedded_chrome = Some(Self::policy_for_editor(
                            &e,
                            None,
                            None,
                            show_tabs,
                            show_ws_bar,
                        ));
                        e
                    });
                    let (p, title, kind, is_law) = Self::editor_metadata(&editor, cx);
                    if let Some(pane) = self.pane_mut(pane_id) {
                        pane.tabs.push(TabEntry {
                            id: tab_id,
                            path: p,
                            title,
                            kind,
                            is_law,
                            pinned: false,
                            last_used_seq: seq,
                            toolbar_override: None,
                            right_sidebar_override: None,
                            state: TabState::Resident(editor),
                        });
                        pane.active_tab = 0;
                    }
                }
            }
        }

        if is_dir {
            self.created_empty_dirs
                .retain(|d| d != &target_rel && !d.starts_with(&dir_prefix));
            self.collapsed_dirs
                .retain(|d| d != &target_rel && !d.starts_with(&dir_prefix));
        }
        self.vault_status = None;
        self.refresh_vault_folder(window, cx);
        self.save_workspace_session(cx);
        cx.notify();
    }

    pub(crate) fn open_daily_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(vault) = self.vault.clone() else {
            self.pick_vault_folder(window, cx);
            return;
        };
        let today = today_iso_date();
        let rel = format!("{today}.md");
        let full_path = vault.root().join(&rel);
        self.create_and_open_vault_note(full_path, &today, false, window, cx);
    }

    fn read_vault_template_text(&self, template_path: &Path) -> Option<String> {
        #[cfg(not(target_family = "wasm"))]
        {
            std::fs::read_to_string(template_path).ok()
        }
        #[cfg(target_family = "wasm")]
        {
            let vault = self.vault.as_ref()?;
            let rel = vault.relative_path_for(template_path)?;
            vault.cached_contents().get(&rel).cloned()
        }
    }

    fn expand_template_text(raw: &str, title: &str) -> String {
        let today = today_iso_date();
        let secs = ibis_office_shell::clock::unix_millis() / 1000;
        let hh = (secs / 3600) % 24;
        let mm = (secs / 60) % 60;
        let time_str = format!("{hh:02}:{mm:02}");
        raw.replace("{{date}}", &today)
            .replace("{{DATE}}", &today)
            .replace("{{time}}", &time_str)
            .replace("{{TIME}}", &time_str)
            .replace("{{title}}", title)
            .replace("{{TITLE}}", title)
    }

    pub(crate) fn create_note_from_template(
        &mut self,
        template_path: &Path,
        template_stem: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let Some(raw) = self.read_vault_template_text(template_path) else {
            self.vault_notice = Some("テンプレートを読み込めませんでした".into());
            cx.notify();
            return;
        };
        let today = today_iso_date();
        let mut idx = 1usize;
        let (rel, title) = loop {
            let candidate_title = if idx == 1 {
                format!("{today}-{template_stem}")
            } else {
                format!("{today}-{template_stem}-{idx}")
            };
            let candidate_rel = format!("{candidate_title}.md");
            if !vault.files().iter().any(|f| f == &candidate_rel)
                && !vault.root().join(&candidate_rel).exists()
            {
                break (candidate_rel, candidate_title);
            }
            idx += 1;
        };
        let content = Self::expand_template_text(&raw, &title);
        let full_path = vault.root().join(&rel);
        #[cfg(target_family = "wasm")]
        {
            self.hydrate_web_vault_file(rel.clone(), content.clone(), cx);
            ibis_office_shell::web::persist_web_vault_file(&rel, content.as_bytes());
            self.open_web_bytes_tab_with_path(
                Some(full_path),
                rel.clone(),
                content.into_bytes(),
                window,
                cx,
            );
        }
        #[cfg(not(target_family = "wasm"))]
        {
            if let Err(err) = std::fs::write(&full_path, content.as_bytes()) {
                self.vault_status = Some(format!("ノートを作成できませんでした: {err}").into());
                cx.notify();
                return;
            }
            self.refresh_vault_folder(window, cx);
            self.open_path_in_active_pane(full_path, window, cx);
        }
        self.vault_notice = Some(format!("テンプレートから作成しました: {rel}").into());
        cx.notify();
    }

    pub(crate) fn insert_template_into_editor(
        &mut self,
        template_path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(raw) = self.read_vault_template_text(template_path) else {
            self.vault_notice = Some("テンプレートを読み込めませんでした".into());
            cx.notify();
            return;
        };
        let title = self
            .active_vault_relative(cx)
            .and_then(|rel| {
                rel.rsplit('/')
                    .next()
                    .map(|n| n.strip_suffix(".md").unwrap_or(n).to_owned())
            })
            .unwrap_or_else(|| "Untitled".to_owned());
        let expanded = Self::expand_template_text(&raw, &title);
        let inserted = self.active_editor(cx).is_some_and(|ed| {
            ed.update(cx, |ed, cx| {
                ibis_office_shell::variant_input::insert_text_at_caret(ed, &expanded, 0, window, cx)
            })
        });
        if inserted {
            self.vault_notice = Some("テンプレートを挿入しました".into());
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(expanded));
            self.vault_notice =
                Some("テンプレートをコピーしました（⌘V / Ctrl+V で貼り付け）".into());
        }
        cx.notify();
    }

    fn snapshot_session(&self, cx: &App) -> WorkspaceSession {
        let split_ratio = match self.layout {
            SplitLayout::Single(_) => None,
            SplitLayout::Split { ratio, .. } => Some(ratio),
        };
        let mut panes = Vec::new();
        let mut active_pane_index = 0usize;
        for pane in &self.panes {
            let mut tabs = Vec::new();
            let mut mapped_active = 0usize;
            for (idx, tab) in pane.tabs.iter().enumerate() {
                let path = tab
                    .state
                    .resident()
                    .and_then(|editor| editor.read(cx).file_path())
                    .or_else(|| tab.path.clone());
                if let Some(path) = path {
                    if idx == pane.active_tab {
                        mapped_active = tabs.len();
                    }
                    tabs.push(PersistedTab {
                        #[cfg(target_os = "macos")]
                        bookmark: crate::macos_bookmark::create(&path, false),
                        path,
                        pinned: tab.pinned,
                    });
                }
            }
            if !tabs.is_empty() {
                if pane.id == self.active_pane {
                    active_pane_index = panes.len();
                }
                panes.push(PersistedPane {
                    tabs,
                    active_tab: mapped_active,
                });
            }
        }
        WorkspaceSession {
            vault_root: self.vault.as_ref().map(|v| v.root().to_path_buf()),
            #[cfg(target_os = "macos")]
            vault_bookmark: self
                .vault
                .as_ref()
                .and_then(|vault| crate::macos_bookmark::create(vault.root(), true)),
            left_sidebar_open: self.left_sidebar_open,
            left_panel: self.left_panel,
            left_sidebar_width: self.left_sidebar_width,
            right_sidebar_open: self.right_sidebar_open,
            right_panel: self.right_panel,
            right_sidebar_width: self.right_sidebar_width,
            split_ratio: (panes.len() >= 2).then_some(split_ratio).flatten(),
            active_pane_index,
            panes,
            selected_profile_path: self.form_assist.selected_profile_path.clone(),
            selected_base_view: self.base_view.selected_view_path.clone(),
            bookmarks: self.bookmarks.clone(),
        }
    }

    pub(crate) fn save_workspace_session(&self, cx: &App) -> bool {
        let snap = self.snapshot_session(cx);
        if snap.vault_root.is_none()
            && snap.panes.is_empty()
            && snap.selected_profile_path.is_none()
            && snap.selected_base_view.is_none()
            && snap.bookmarks.is_empty()
        {
            return false;
        }
        save_session(&snap);
        true
    }

    fn restore_session(
        &mut self,
        session: WorkspaceSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.left_sidebar_open = session.left_sidebar_open;
        self.left_panel = session.left_panel;
        self.left_sidebar_width = clamp_left_sidebar_width(session.left_sidebar_width);
        self.right_sidebar_open = session.right_sidebar_open;
        self.right_panel = session.right_panel;
        self.right_sidebar_width = clamp_right_sidebar_width(session.right_sidebar_width);
        self.bookmarks = session.bookmarks.clone();
        if let Some(ref prof) = session.selected_profile_path {
            self.form_assist.selected_profile_path = Some(prof.clone());
        }
        if let Some(ref view_path) = session.selected_base_view {
            self.base_view.selected_view_path = Some(view_path.clone());
        }

        #[cfg(target_family = "wasm")]
        if session
            .vault_root
            .as_ref()
            .is_some_and(|r| r.to_string_lossy().starts_with("sorane-web://"))
            && self
                .vault
                .as_ref()
                .is_none_or(|v| Some(v.root()) != session.vault_root.as_deref())
        {
            self.pending_web_vault_session = Some(session);
            return;
        }

        if let Some(ref root) = session.vault_root {
            if let Ok(folder) = Folder::scan_dir(root) {
                self.vault = Some(Arc::new(folder));
                self.sync_vault_to_all_editors(window, cx);
                self.refresh_git_snapshot(window, cx);
                #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
                self.start_vault_watcher(root.clone(), window, cx);
            }
        }

        self.restore_session_panes(&session, window, cx);
    }

    fn restore_session_panes(
        &mut self,
        session: &WorkspaceSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if session.panes.is_empty() {
            return;
        }

        // Populate pane 0 (and pane 1 if split was saved).
        let first_pane_id = self.active_pane;
        if let Some(p0) = session.panes.first() {
            for t in &p0.tabs {
                self.open_path_in_pane_inner(first_pane_id, t.path.clone(), PathOpenSource::Session, window, cx);
                if t.pinned
                    && let Some(idx) = self.pane(first_pane_id).map(|p| p.active_tab)
                {
                    if let Some(tab) = self
                        .pane_mut(first_pane_id)
                        .and_then(|p| p.tabs.get_mut(idx))
                    {
                        tab.pinned = true;
                    }
                }
            }
            let seq = self.next_seq();
            if let Some(pane) = self.pane_mut(first_pane_id) {
                let target = p0.active_tab.min(pane.tabs.len().saturating_sub(1));
                pane.activate_index(target, seq);
            }
        }

        if session.panes.len() >= 2
            && let Some(p1) = session.panes.get(1)
            && !p1.tabs.is_empty()
        {
            let second_pane_id = self.split_pane(window, cx);
            if let Some(ratio) = session.split_ratio {
                self.layout.set_ratio(ratio);
            }
            for t in &p1.tabs {
                self.open_path_in_pane_inner(second_pane_id, t.path.clone(), PathOpenSource::Session, window, cx);
                if t.pinned
                    && let Some(idx) = self.pane(second_pane_id).map(|p| p.active_tab)
                {
                    if let Some(tab) = self
                        .pane_mut(second_pane_id)
                        .and_then(|p| p.tabs.get_mut(idx))
                    {
                        tab.pinned = true;
                    }
                }
            }
            let seq = self.next_seq();
            if let Some(pane) = self.pane_mut(second_pane_id) {
                let target = p1.active_tab.min(pane.tabs.len().saturating_sub(1));
                pane.activate_index(target, seq);
            }
            self.active_pane = if session.active_pane_index == 1 {
                second_pane_id
            } else {
                first_pane_id
            };
        }

        if let Some(active_idx) = self.pane(self.active_pane).map(|p| p.active_tab) {
            let _ = self.ensure_tab_resident(self.active_pane, active_idx, window, cx);
        }
        self.focus_active_editor(window, cx);
    }

    pub(crate) fn new_tab_in_pane(
        &mut self,
        pane_id: PaneId,
        kind: Option<Kind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab_id = self.alloc_tab_id();
        let show_tabs = should_show_tab_strip(self.layout.is_split(), self.total_tabs() + 1);
        let show_ws_bar = should_show_workspace_status_bar(
            self.vault.is_some(),
            self.left_sidebar_open,
            self.right_sidebar_open,
            self.base_view.open,
            show_tabs,
        );
        let seq = self.next_seq();
        let vault = self.vault.clone();
        let editor = cx.new(|cx| {
            let mut e = BaseEditor::new(ibis_doc_model::Presentation::new(), window, cx);
            if let Some(k) = kind {
                e.new_file(k, window, cx);
            }
            e.attach_vault_folder(vault, window, cx);
            e.embedded_chrome =
                Some(Self::policy_for_editor(&e, None, None, show_tabs, show_ws_bar));
            e
        });
        let (path, title, resolved_kind, is_law) = Self::editor_metadata(&editor, cx);
        let tab = TabEntry {
            id: tab_id,
            path,
            title,
            kind: resolved_kind,
            is_law,
            pinned: false,
            last_used_seq: seq,
            toolbar_override: None,
            right_sidebar_override: None,
            state: TabState::Resident(editor),
        };
        if let Some(pane) = self.pane_mut(pane_id) {
            pane.tabs.push(tab);
            pane.active_tab = pane.tabs.len() - 1;
        }
        self.active_pane = pane_id;
        self.enforce_tab_budget(cx);
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    pub fn open_setup_in_active_pane(
        &mut self,
        setup: WindowSetup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane_id = self.active_pane;
        let show_tabs = should_show_tab_strip(self.layout.is_split(), self.total_tabs() + 1);
        let show_ws_bar = should_show_workspace_status_bar(
            self.vault.is_some(),
            self.left_sidebar_open,
            self.right_sidebar_open,
            self.base_view.open,
            show_tabs,
        );
        let tab_id = self.alloc_tab_id();
        let seq = self.next_seq();
        let vault = self.vault.clone();
        let editor = cx.new(|cx| {
            let mut e = BaseEditor::new(ibis_doc_model::Presentation::new(), window, cx);
            setup(&mut e, window, cx);
            e.attach_vault_folder(vault, window, cx);
            e.embedded_chrome =
                Some(Self::policy_for_editor(&e, None, None, show_tabs, show_ws_bar));
            e
        });
        let (path, title, resolved_kind, is_law) = Self::editor_metadata(&editor, cx);
        let tab = TabEntry {
            id: tab_id,
            path,
            title,
            kind: resolved_kind,
            is_law,
            pinned: false,
            last_used_seq: seq,
            toolbar_override: None,
            right_sidebar_override: None,
            state: TabState::Resident(editor),
        };
        if let Some(pane) = self.pane_mut(pane_id) {
            pane.tabs.push(tab);
            pane.active_tab = pane.tabs.len() - 1;
        }
        self.active_pane = pane_id;
        self.focus_active_editor(window, cx);

        // The caller can still be updating the editor that just became inactive.
        // Wait until GPUI has returned it to the app before checking whether it is dirty.
        let workspace = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.enforce_tab_budget(cx);
                cx.notify();
            });
        });
    }

    #[cfg(target_family = "wasm")]
    pub fn has_unsaved_documents(&self, cx: &App) -> bool {
        self.panes
            .iter()
            .flat_map(|pane| pane.tabs.iter())
            .filter_map(|tab| tab.state.resident())
            .any(|editor| editor.read(cx).is_dirty())
    }

    #[cfg(target_family = "wasm")]
    pub fn set_web_vault_tree(
        &mut self,
        label: String,
        files: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = PathBuf::from(format!("sorane-web://{label}"));
        let is_same_vault = self.vault.as_ref().is_some_and(|v| v.root() == root);
        let existing_contents = self
            .vault
            .as_ref()
            .filter(|v| v.root() == root)
            .map(|v| v.cached_contents().clone())
            .unwrap_or_default();
        let existing_binaries = self
            .vault
            .as_ref()
            .filter(|v| v.root() == root)
            .map(|v| v.cached_binaries().clone())
            .unwrap_or_default();
        self.vault = Some(Arc::new(Folder::from_web_files_with_binaries(
            root.clone(),
            label,
            files,
            existing_contents,
            existing_binaries,
        )));
        if !is_same_vault {
            self.collapsed_dirs.clear();
            self.created_empty_dirs.clear();
            self.inline_vault_create = None;
            self.inline_vault_rename = None;
            self.pending_vault_delete = None;
            self.vault_tree_limit = TREE_ROW_LIMIT;
            self.vault_switcher_open = false;
            self.selected_tag = None;
            self.cached_search_hits.clear();
            self.cached_search_query.clear();
            self.left_sidebar_open = true;
            self.left_panel = LeftPanelKind::Vault;

            let saved_for_vault = self
                .pending_web_vault_session
                .take()
                .filter(|s| s.vault_root.as_deref() == Some(root.as_path()))
                .or_else(|| crate::session::load_vault_session(&root));
            if let Some(mut saved) = saved_for_vault {
                if let Some(ref prof) = saved.selected_profile_path {
                    self.form_assist.selected_profile_path = Some(prof.clone());
                }
                if let Some(ref view_path) = saved.selected_base_view {
                    self.base_view.selected_view_path = Some(view_path.clone());
                }
                self.right_sidebar_open = saved.right_sidebar_open;
                self.right_panel = saved.right_panel;
                self.right_sidebar_width = clamp_right_sidebar_width(saved.right_sidebar_width);
                if let Some(ref vault) = self.vault {
                    for pane in &mut saved.panes {
                        pane.tabs
                            .retain(|t| vault.relative_path_for(&t.path).is_some());
                    }
                    saved.panes.retain(|p| !p.tabs.is_empty());
                }
                if !self.has_any_document(cx) && !saved.panes.is_empty() {
                    self.restore_session_panes(&saved, window, cx);
                }
            }
        }
        self.save_workspace_session(cx);
        self.recent_vaults = crate::session::recent_vault_roots();
        cx.notify();
    }

    #[cfg(target_family = "wasm")]
    pub fn hydrate_web_vault_file(
        &mut self,
        rel_path: String,
        content: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(vault) = self.vault.as_ref() {
            self.vault = Some(Arc::new(vault.with_hydrated_file(rel_path, content)));
            cx.notify();
        }
    }

    #[cfg(target_family = "wasm")]
    pub fn hydrate_web_vault_bytes(
        &mut self,
        rel_path: String,
        bytes: Vec<u8>,
        cx: &mut Context<Self>,
    ) {
        if let Some(vault) = self.vault.as_ref() {
            self.vault = Some(Arc::new(vault.with_hydrated_bytes(rel_path, bytes)));
            cx.notify();
        }
    }

    #[cfg(target_family = "wasm")]
    pub fn open_web_bytes_tab(
        &mut self,
        name: String,
        data: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_web_local_tab(name, data, wasm_bindgen::JsValue::UNDEFINED, window, cx);
    }

    #[cfg(target_family = "wasm")]
    pub fn open_web_local_tab(
        &mut self, name: String, data: Vec<u8>, handle: wasm_bindgen::JsValue,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let matched_rel = self
            .vault
            .as_ref()
            .and_then(|v| v.relative_path_for(Path::new(&name)));
        let virtual_path = if handle.is_undefined() || handle.is_null() {
            match (&self.vault, matched_rel) {
                (Some(v), Some(rel)) => {
                    let vp = v.root().join(&rel);
                    self.hydrate_web_vault_bytes(rel, data.clone(), cx);
                    Some(vp)
                }
                _ => None,
            }
        } else {
            None
        };
        self.open_web_tab(virtual_path, name, data, handle, window, cx);
    }

    #[cfg(target_family = "wasm")]
    pub fn open_web_bytes_tab_with_path(
        &mut self,
        virtual_path: Option<PathBuf>,
        name: String,
        data: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane_id = self.active_pane;
        self.open_web_bytes_tab_in_pane(pane_id, virtual_path, name, data, window, cx);
    }

    #[cfg(target_family = "wasm")]
    pub fn open_web_bytes_tab_in_pane(
        &mut self,
        pane_id: PaneId,
        virtual_path: Option<PathBuf>,
        name: String,
        data: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_web_tab_in_pane(
            pane_id,
            virtual_path,
            name,
            data,
            wasm_bindgen::JsValue::UNDEFINED,
            window,
            cx,
        );
    }

    #[cfg(target_family = "wasm")]
    fn open_web_tab(
        &mut self,
        virtual_path: Option<PathBuf>,
        name: String,
        data: Vec<u8>,
        handle: wasm_bindgen::JsValue,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane_id = self.active_pane;
        self.open_web_tab_in_pane(pane_id, virtual_path, name, data, handle, window, cx);
    }

    #[cfg(target_family = "wasm")]
    fn open_web_tab_in_pane(
        &mut self,
        pane_id: PaneId,
        virtual_path: Option<PathBuf>,
        name: String,
        data: Vec<u8>,
        handle: wasm_bindgen::JsValue,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ref vp) = virtual_path
            && self.activate_editor_by_path(vp, window, cx)
        {
            return;
        }
        let target_pane = if self.pane(pane_id).is_some() {
            pane_id
        } else {
            self.active_pane
        };
        let ifc = crate::web_ifc::IfcTab::for_file(&name, &data);
        let active_is_ifc = self
            .pane(target_pane)
            .and_then(|pane| pane.active())
            .is_some_and(|tab| self.ifc_tabs.contains_key(&tab.id));
        let pane_active_editor = self
            .pane(target_pane)
            .and_then(|pane| pane.active())
            .and_then(|tab| tab.state.resident())
            .cloned();
        let reuse_active = !active_is_ifc
            && pane_active_editor
                .as_ref()
                .is_some_and(|ed| !ed.read(cx).has_document);
        let editor = if reuse_active {
            let show_tabs = self.show_tab_strip();
            let show_ws_bar = self.show_workspace_status_bar();
            let Some(ed) = pane_active_editor else {
                return;
            };
            ed.update(cx, |e, cx| {
                e.open_web_local_bytes(name.clone(), data, false, handle, window, cx);
                e.embedded_chrome =
                    Some(Self::policy_for_editor(e, None, None, show_tabs, show_ws_bar));
            });
            ed
        } else {
            let show_tabs = should_show_tab_strip(self.layout.is_split(), self.total_tabs() + 1);
            let show_ws_bar = should_show_workspace_status_bar(
                self.vault.is_some(),
                self.left_sidebar_open,
                self.right_sidebar_open,
                self.base_view.open,
                show_tabs,
            );
            let tab_id = self.alloc_tab_id();
            let seq = self.next_seq();
            let editor = cx.new(|cx| {
                let mut e = BaseEditor::new(ibis_doc_model::Presentation::new(), window, cx);
                e.open_web_local_bytes(name.clone(), data, false, handle, window, cx);
                e.embedded_chrome =
                    Some(Self::policy_for_editor(&e, None, None, show_tabs, show_ws_bar));
                e
            });
            let (path, title, resolved_kind, is_law) = Self::editor_metadata(&editor, cx);
            let tab = TabEntry {
                id: tab_id,
                path: virtual_path.clone().or(path),
                title,
                kind: resolved_kind,
                is_law,
                pinned: false,
                last_used_seq: seq,
                toolbar_override: None,
                right_sidebar_override: None,
                state: TabState::Resident(editor.clone()),
            };
            if let Some(pane) = self.pane_mut(target_pane) {
                pane.tabs.push(tab);
                pane.active_tab = pane.tabs.len() - 1;
            }
            editor
        };
        let (path, title, resolved_kind, is_law) = Self::editor_metadata(&editor, cx);
        if let Some(pane) = self.pane_mut(target_pane)
            && let Some(tab) = pane.tabs.get_mut(pane.active_tab)
        {
            tab.path = virtual_path.or(path);
            tab.title = title;
            tab.kind = resolved_kind;
            tab.is_law = is_law;
            let id = tab.id;
            if let Some(ifc) = ifc {
                self.ifc_tabs.insert(id, ifc);
            } else {
                self.ifc_tabs.remove(&id);
            }
        }
        self.active_pane = target_pane;
        self.enforce_tab_budget(cx);
        self.focus_active_editor(window, cx);
        self.save_workspace_session(cx);
        cx.notify();
    }

    pub(crate) fn new_markdown_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_markdown_note_in_dir("", false, window, cx);
    }

    pub(crate) fn new_markdown_note_in_dir(
        &mut self,
        parent_dir: &str,
        open_in_split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stem = crate::session::current_note_timestamp_stem();
        #[cfg(target_family = "wasm")]
        {
            if let Some(vault) = self.vault.clone() {
                let rel_path = crate::session::next_numbered_markdown_relative(
                    vault.files(),
                    parent_dir,
                    &stem,
                );
                if let Some((dir_part, _)) = rel_path.rsplit_once('/') {
                    crate::session::expand_ancestor_dirs(&mut self.collapsed_dirs, dir_part);
                }
                let full_path = vault.root().join(&rel_path);
                let file_name = full_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&rel_path)
                    .to_owned();
                self.hydrate_web_vault_file(rel_path.clone(), "# \n\n".to_owned(), cx);
                if vault.is_connected_web_vault() {
                    ibis_office_shell::web::persist_web_vault_file(&rel_path, b"# \n\n");
                }
                self.vault_status = None;
                if open_in_split {
                    self.open_path_in_split_pane(full_path.clone(), window, cx);
                } else {
                    self.open_web_bytes_tab_with_path(
                        Some(full_path.clone()),
                        file_name,
                        b"# \n\n".to_vec(),
                        window,
                        cx,
                    );
                }
                if let Some(tab) = self
                    .pane(self.active_pane)
                    .and_then(|p| p.active())
                    .filter(|t| t.path.as_ref() == Some(&full_path))
                {
                    let rev = tab
                        .state
                        .resident()
                        .map(|ed| ed.read(cx).document.revision())
                        .unwrap_or(0);
                    self.pending_auto_name_tabs.insert(tab.id, (rev, false));
                }
                return;
            }
            self.open_web_bytes_tab(
                format!("{stem}.md"),
                b"# \n\n".to_vec(),
                window,
                cx,
            );
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        if let Some(vault) = self.vault.clone() {
            let trimmed_parent = parent_dir.trim().trim_matches('/');
            let target_dir = if trimmed_parent.is_empty() {
                vault.root().to_path_buf()
            } else {
                crate::session::expand_ancestor_dirs(&mut self.collapsed_dirs, trimmed_parent);
                let dir = vault.root().join(trimmed_parent);
                let _ = std::fs::create_dir_all(&dir);
                dir
            };
            let note_path = crate::session::next_numbered_markdown_path(&target_dir, &stem);
            if std::fs::write(&note_path, "# \n\n").is_ok() {
                self.vault_status = None;
                self.refresh_vault_folder(window, cx);
                if open_in_split {
                    self.open_path_in_split_pane(note_path.clone(), window, cx);
                } else {
                    self.open_path_in_active_pane(note_path.clone(), window, cx);
                }
                if let Some(tab) = self
                    .pane(self.active_pane)
                    .and_then(|p| p.active())
                    .filter(|t| t.path.as_ref() == Some(&note_path))
                {
                    let rev = tab
                        .state
                        .resident()
                        .map(|ed| ed.read(cx).document.revision())
                        .unwrap_or(0);
                    self.pending_auto_name_tabs.insert(tab.id, (rev, false));
                }
                return;
            }
        }
        #[cfg(not(target_family = "wasm"))]
        self.new_tab_in_pane(self.active_pane, Some(Kind::Document), window, cx);
    }

    pub(crate) fn close_tab(
        &mut self,
        pane_id: PaneId,
        tab_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Protect pinned tabs from accidental closure (Obsidian behavior: unpin first).
        if self
            .pane(pane_id)
            .and_then(|p| p.tabs.get(tab_idx))
            .is_some_and(|t| t.pinned)
        {
            return;
        }

        // Ask the editor before closing if it has unsaved edits.
        if let Some(editor) = self
            .pane(pane_id)
            .and_then(|p| p.tabs.get(tab_idx))
            .and_then(|t| t.state.resident())
            .cloned()
        {
            let may_close = editor.update(cx, |e, cx| e.window_should_close(window, cx));
            if !may_close {
                self.activate_tab(pane_id, tab_idx, window, cx);
                return;
            }
        }

        let removed = self
            .pane_mut(pane_id)
            .and_then(|pane| pane.remove_tab(tab_idx));
        if let Some(tab) = removed
            && let Some(path) = tab.path
        {
            self.closed_tabs.push(ClosedTabRecord {
                path,
                pane_id,
                pinned: tab.pinned,
            });
            if self.closed_tabs.len() > MAX_CLOSED_TABS {
                let excess = self.closed_tabs.len() - MAX_CLOSED_TABS;
                self.closed_tabs.drain(0..excess);
            }
        }

        let pane_became_empty = self
            .pane(pane_id)
            .is_some_and(|pane| pane.tabs.is_empty());

        if pane_became_empty {
            if let Some(other) = self.layout.other_pane(pane_id) {
                self.panes.retain(|p| p.id != pane_id);
                self.layout = SplitLayout::Single(other);
                self.active_pane = other;
            } else {
                // Closing the last tab in the sole pane closes the window cleanly.
                self.save_workspace_session(cx);
                window.remove_window();
                return;
            }
        }

        if let Some(active_idx) = self.pane(self.active_pane).map(|p| p.active_tab) {
            let _ = self.ensure_tab_resident(self.active_pane, active_idx, window, cx);
        }
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    pub(crate) fn split_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) -> PaneId {
        if let Some(other) = self.layout.other_pane(self.active_pane) {
            self.active_pane = other;
            self.focus_active_editor(window, cx);
            cx.notify();
            return other;
        }
        let new_pane_id = self.alloc_pane_id();
        let tab_id = self.alloc_tab_id();
        let seq = self.next_seq();
        let vault = self.vault.clone();
        let editor = cx.new(|cx| {
            let mut e = BaseEditor::new(ibis_doc_model::Presentation::new(), window, cx);
            e.attach_vault_folder(vault, window, cx);
            e.embedded_chrome = Some(Self::policy_for_editor(&e, None, None, true, true));
            e
        });
        let (path, title, kind, is_law) = Self::editor_metadata(&editor, cx);
        let tab = TabEntry {
            id: tab_id,
            path,
            title,
            kind,
            is_law,
            pinned: false,
            last_used_seq: seq,
            toolbar_override: None,
            right_sidebar_override: None,
            state: TabState::Resident(editor),
        };
        let first = self.active_pane;
        self.panes.push(PaneGroup::new(new_pane_id, tab));
        self.layout = SplitLayout::Split {
            axis: SplitAxis::Horizontal,
            ratio: DEFAULT_PANE_SPLIT_RATIO,
            first,
            second: new_pane_id,
        };
        self.active_pane = new_pane_id;
        self.focus_active_editor(window, cx);
        cx.notify();
        new_pane_id
    }

    pub(crate) fn toggle_split_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(other) = self.layout.other_pane(self.active_pane) {
            // Merge `other`'s tabs into `active_pane` and collapse to Single.
            if let Some(pos) = self.panes.iter().position(|p| p.id == other) {
                let removed = self.panes.remove(pos);
                let active_id = self.active_pane;
                if let Some(target) = self.pane_mut(active_id) {
                    for tab in removed.tabs {
                        let is_empty_start = tab.path.is_none()
                            && tab
                                .state
                                .resident()
                                .is_some_and(|e| e.read(cx).replaceable_by_open());
                        if !is_empty_start {
                            target.tabs.push(tab);
                        }
                    }
                }
            }
            self.layout = SplitLayout::Single(self.active_pane);
            self.enforce_tab_budget(cx);
            self.focus_active_editor(window, cx);
            cx.notify();
        } else {
            let _ = self.split_pane(window, cx);
        }
    }

    pub(crate) fn open_vault_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let scanned = cx
                .background_executor()
                .spawn(async move { Folder::scan_dir(&path) })
                .await;
            let _ = this.update_in(cx, |ws, window, cx| match scanned {
                Ok(folder) => {
                    ws.save_workspace_session(cx);
                    let new_root = folder.root().to_path_buf();
                    ws.vault = Some(Arc::new(folder));
                    ws.collapsed_dirs.clear();
                    ws.created_empty_dirs.clear();
                    ws.inline_vault_create = None;
                    ws.inline_vault_rename = None;
                    ws.pending_vault_delete = None;
                    ws.vault_tree_limit = TREE_ROW_LIMIT;
                    ws.vault_switcher_open = false;
                    ws.selected_tag = None;
                    ws.cached_search_hits.clear();
                    ws.cached_search_query.clear();
                    ws.left_sidebar_open = true;
                    ws.left_panel = LeftPanelKind::Vault;
                    ws.vault_status = None;
                    if let Some(prev) = load_vault_session(&new_root) {
                        ws.left_sidebar_width = clamp_left_sidebar_width(prev.left_sidebar_width);
                        ws.right_sidebar_width = clamp_right_sidebar_width(prev.right_sidebar_width);
                        ws.right_sidebar_open = prev.right_sidebar_open;
                        ws.right_panel = prev.right_panel;
                    }
                    ws.sync_vault_to_all_editors(window, cx);
                    ws.refresh_git_snapshot(window, cx);
                    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
                    ws.start_vault_watcher(new_root.clone(), window, cx);
                    let index_path = new_root.join("index.md");
                    if index_path.is_file()
                        && ws
                            .active_editor(cx)
                            .is_some_and(|e| e.read(cx).replaceable_by_open())
                    {
                        ws.open_path_in_active_pane(index_path, window, cx);
                    }
                    ws.save_workspace_session(cx);
                    ws.recent_vaults = crate::session::recent_vault_roots();
                    cx.notify();
                }
                Err(err) => {
                    ws.vault_status = Some(err.into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn pick_vault_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_family = "wasm")]
        {
            cx.spawn_in(window, async move |this, cx| {
                if let Ok(Some((name, bytes, handle))) = ibis_office_shell::web::pick_local_file().await {
                    let _ = this.update_in(cx, |ws, window, cx| {
                        ws.open_web_local_tab(name, bytes, handle, window, cx);
                    });
                }
            })
            .detach();
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let picked = cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                filters: Vec::new(),
                prompt: Some(ibis_office_shell::i18n::text("file.open-folder")),
            });
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(paths))) = picked.await else { return };
                let Some(path) = paths.into_iter().next() else { return };
                let _ = this.update_in(cx, |ws, window, cx| {
                    ws.open_vault_path(path, window, cx);
                });
            })
            .detach();
        }
    }

    /// Open the bundled synthetic Research Vault for immediate zero-config Live Base exploration.
    pub(crate) fn open_sample_vault_demo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_family = "wasm")]
        {
            let folder = Arc::new(Folder::open_bundled_sample_vault());
            self.vault = Some(folder);
            self.left_sidebar_open = true;
            self.left_panel = LeftPanelKind::Vault;
            self.base_view.open = true;
            self.base_view.selected_view_path = Some("research.base.md".to_owned());
            self.base_view.status_message =
                Some("サンプル Research Vault を読み込みました（Web メモリ実行）".to_owned());
            cx.notify();
            let _ = window;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let sample_dir = std::env::temp_dir().join("sorane-sample-research-vault");
            for (rel, text) in ibis_formats::base_view::bundled_research_sample_vault_files() {
                let target = sample_dir.join(rel);
                if let Some(parent) = target.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if !target.exists() {
                    let _ = std::fs::write(&target, text.as_bytes());
                }
            }
            self.base_view.open = true;
            self.base_view.selected_view_path = Some("research.base.md".to_owned());
            self.open_vault_path(sample_dir, window, cx);
        }
    }

    pub(crate) fn refresh_vault_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_family = "wasm")]
        {
            let _ = window;
            if self.left_panel == LeftPanelKind::Search {
                let q = self.cached_search_query.clone();
                self.refresh_content_search(&q);
            }
            cx.notify();
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(root) = self.vault.as_ref().map(|v| v.root().to_path_buf()) else {
                return;
            };
            cx.spawn_in(window, async move |this, cx| {
                let scanned = cx
                    .background_executor()
                    .spawn(async move {
                        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
                        let fp = compute_vault_fingerprint(&root);
                        let res = Folder::scan_dir(&root);
                        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
                        return (res, Some(fp));
                        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
                        (res, Option::<(usize, u64, u128)>::None)
                    })
                    .await;
                let _ = this.update_in(cx, |ws, window, cx| {
                    let (scanned, fp) = scanned;
                    if let Ok(folder) = scanned {
                        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
                        {
                            ws.last_vault_fingerprint = fp;
                        }
                        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
                        let _ = fp;
                        ws.vault = Some(Arc::new(folder));
                        if ws.left_panel == LeftPanelKind::Search {
                            let q = ws.cached_search_query.clone();
                            ws.refresh_content_search(&q);
                        }
                        ws.sync_vault_to_all_editors(window, cx);
                        ws.refresh_git_snapshot(window, cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Watch the active Vault root in the background (3-second metadata fingerprint poll) so
    /// external edits from MCP, Git, OneDrive/Google Drive, or other apps automatically update
    /// Live Base, Data Health, and Right Dock entity context without manual refresh.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn start_vault_watcher(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let initial_fp = compute_vault_fingerprint(&root);
        self.last_vault_fingerprint = Some(initial_fp);
        self.vault_watch_task = Some(cx.spawn_in(window, async move |this, cx| {
            let mut last_fp = initial_fp;
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(3))
                    .await;
                let probe_root = root.clone();
                let next_fp = cx
                    .background_executor()
                    .spawn(async move { compute_vault_fingerprint(&probe_root) })
                    .await;
                if next_fp == last_fp {
                    continue;
                }
                let scan_root = root.clone();
                let scanned = cx
                    .background_executor()
                    .spawn(async move { Folder::scan_dir(&scan_root) })
                    .await;
                let Ok(folder) = scanned else {
                    continue;
                };
                last_fp = next_fp;
                let keep_going = this.update_in(cx, |ws, window, cx| {
                    // Stop if the user switched to a different Vault in the meantime.
                    if ws.vault.as_ref().map(|v| v.root()) != Some(root.as_path()) {
                        return false;
                    }
                    ws.last_vault_fingerprint = Some(next_fp);
                    ws.vault = Some(Arc::new(folder));
                    if ws.left_panel == LeftPanelKind::Search {
                        let q = ws.cached_search_query.clone();
                        ws.refresh_content_search(&q);
                    }
                    ws.sync_vault_to_all_editors(window, cx);
                    ws.refresh_git_snapshot(window, cx);
                    cx.notify();
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn refresh_content_search(&mut self, query: &str) {
        self.cached_search_query = query.to_owned();
        if query.is_empty() {
            self.cached_search_hits.clear();
            return;
        }
        if let Some(vault) = self.vault.as_ref() {
            self.cached_search_hits = vault.search_content(query, SEARCH_HIT_LIMIT);
        } else {
            self.cached_search_hits.clear();
        }
    }

    /// Window close guard: verify every resident editor across all tabs/panes.
    pub fn window_should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // A save or discard confirmation can remove the window directly.
        self.save_workspace_session(cx);
        let mut to_check: Vec<(PaneId, usize, Entity<BaseEditor>)> = Vec::new();
        for pane in &self.panes {
            for (idx, tab) in pane.tabs.iter().enumerate() {
                if let TabState::Resident(ed) = &tab.state {
                    to_check.push((pane.id, idx, ed.clone()));
                }
            }
        }
        for (pane_id, tab_idx, editor) in to_check {
            let may_close = editor.update(cx, |e, cx| e.window_should_close(window, cx));
            if !may_close {
                let seq = self.next_seq();
                self.active_pane = pane_id;
                if let Some(pane) = self.pane_mut(pane_id) {
                    pane.activate_index(tab_idx, seq);
                }
                cx.notify();
                return false;
            }
        }
        true
    }

    pub fn has_any_document(&self, cx: &App) -> bool {
        self.all_editors(cx).iter().any(|e| e.read(cx).has_document)
    }

    fn active_vault_relative(&self, cx: &App) -> Option<String> {
        let vault = self.vault.as_ref()?;
        let active = self.active_editor(cx)?;
        let path = active
            .read(cx)
            .file_path()
            .or_else(|| self.pane(self.active_pane)?.active()?.path.clone())?;
        vault.relative_path_for(&path)
    }

    /// Insert a dropped picture into the active editable document/workbook/presentation tab, if one is focused.
    pub fn insert_dropped_picture(&mut self, name: &str, data: Vec<u8>, cx: &mut Context<Self>) -> bool {
        let Some(editor) = WorkspaceEditorHost::active_editor(self, cx) else {
            return false;
        };
        editor.update(cx, |e, cx| e.insert_dropped_picture(name, data, cx))
    }

}

impl WorkspaceEditorHost for SoraneWorkspace {
    fn save_session_before_quit(&self, cx: &App) -> bool {
        self.save_workspace_session(cx)
    }

    fn active_editor(&self, _cx: &App) -> Option<Entity<BaseEditor>> {
        self.pane(self.active_pane)
            .and_then(|p| p.active())
            .and_then(|t| t.state.resident())
            .cloned()
            .or_else(|| {
                self.panes
                    .iter()
                    .flat_map(|p| p.tabs.iter())
                    .find_map(|t| t.state.resident().cloned())
            })
    }

    fn all_editors(&self, _cx: &App) -> Vec<Entity<BaseEditor>> {
        self.panes
            .iter()
            .flat_map(|p| p.tabs.iter())
            .filter_map(|t| t.state.resident().cloned())
            .collect()
    }

    fn activate_editor_by_path(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut found = None;
        for pane in &self.panes {
            for (idx, tab) in pane.tabs.iter().enumerate() {
                let resident = tab.state.resident();
                let matches_resident = resident.is_some_and(|editor| editor.read(cx).shows_path(path));
                let matches_path = tab
                    .path
                    .as_deref()
                    .is_some_and(|p| same_workspace_file(p, path));
                if matches_resident || matches_path {
                    // An older session may have created a tab without being able to read its file.
                    // Opening the file again can supply a fresh macOS sandbox grant.
                    let retry = resident
                        .filter(|editor| {
                            cfg!(target_os = "macos")
                                && !matches_resident
                                && !editor.read(cx).has_document
                        })
                        .cloned();
                    found = Some((pane.id, idx, retry));
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
        if let Some((pane_id, tab_idx, retry)) = found {
            self.activate_tab(pane_id, tab_idx, window, cx);
            if let Some(editor) = retry {
                editor.update(cx, |editor, cx| {
                    editor.dismiss_alert(cx);
                    editor.open_path(path.to_path_buf(), None, window, cx);
                });
            }
            true
        } else {
            false
        }
    }
}


impl Render for SoraneWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_tab_metadata_and_chrome(window, cx);
        #[cfg(target_family = "wasm")]
        self.ifc_tabs.retain(|id, viewer| {
            for pane in &self.panes {
                if pane.tabs.iter().any(|tab| tab.id == *id) {
                    if self.quick_switcher.is_some() || pane.active().is_none_or(|tab| tab.id != *id) {
                        viewer.hide();
                    }
                    return true;
                }
            }
            false
        });
        let theme = cx.theme().clone();

        v_flex()
            .id("sorane-workspace-root")
            .key_context(WORKSPACE_CONTEXT)
            .relative()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.on_quick_switcher_key_down(event, window, cx) {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                let mods = event.keystroke.modifiers;
                let key = event.keystroke.key.as_str();
                if this.quick_switcher.is_none()
                    && this.vault.is_some()
                    && !mods.platform
                    && !mods.control
                    && !mods.alt
                    && this
                        .active_editor(cx)
                        .is_some_and(|ed| ed.read(cx).focus_handle.is_focused(window))
                {
                    let is_open_bracket = key == "["
                        || event.keystroke.key_char.as_deref() == Some("[");
                    if is_open_bracket {
                        if this.last_key_open_bracket {
                            this.last_key_open_bracket = false;
                            let weak = cx.entity().downgrade();
                            window.on_next_frame(move |window, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.open_link_inserter_replacing(2, window, cx);
                                });
                            });
                        } else {
                            this.last_key_open_bracket = true;
                        }
                    } else if key != "shift" {
                        this.last_key_open_bracket = false;
                    }
                } else if key != "shift" {
                    this.last_key_open_bracket = false;
                }
            }))
            .on_action(cx.listener(|this, _: &QuickSwitcher, window, cx| {
                this.open_quick_switcher(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CommandPalette, window, cx| {
                this.open_command_palette(window, cx);
            }))
            .on_action(cx.listener(|_, _: &NewWindow, _, cx| {
                ibis_office_shell::app::open_new_window(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSplitPane, window, cx| {
                this.toggle_split_pane(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleLeftSidebar, _, cx| {
                this.left_sidebar_open = !this.left_sidebar_open;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleRightSidebar, _, cx| {
                this.toggle_right_sidebar(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleOutline, _, cx| {
                this.toggle_outline_panel(cx);
            }))
            .on_action(cx.listener(|this, _: &OpenAiAssistant, window, cx| {
                this.open_ai_assistant_for_active_pane(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseActiveTab, window, cx| {
                let pane_id = this.active_pane;
                if let Some(tab_idx) = this.pane(pane_id).map(|p| p.active_tab) {
                    this.close_tab(pane_id, tab_idx, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ReopenClosedTab, window, cx| {
                this.reopen_last_closed_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavigateBack, window, cx| {
                let pane_id = this.active_pane;
                this.navigate_pane_back(pane_id, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavigateForward, window, cx| {
                let pane_id = this.active_pane;
                this.navigate_pane_forward(pane_id, window, cx);
            }))
            .on_action(cx.listener(|this, _: &TogglePinActiveTab, _, cx| {
                this.toggle_pin_active_tab(cx);
            }))
            .on_action(cx.listener(|this, _: &MoveTabToOtherPane, window, cx| {
                this.move_active_tab_to_other_pane(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ibis_office_shell::actions::CloseFile, window, cx| {
                let pane_id = this.active_pane;
                if let Some(tab_idx) = this.pane(pane_id).map(|p| p.active_tab) {
                    this.close_tab(pane_id, tab_idx, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ibis_office_shell::actions::OpenFolder, window, cx| {
                this.pick_vault_folder(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| {
                let seq = this.next_seq();
                let pane_id = this.active_pane;
                if let Some(pane) = this.pane_mut(pane_id) {
                    pane.next_tab(seq);
                    let idx = pane.active_tab;
                    let _ = this.ensure_tab_resident(pane_id, idx, window, cx);
                }
                this.focus_active_editor(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &PrevTab, window, cx| {
                let seq = this.next_seq();
                let pane_id = this.active_pane;
                if let Some(pane) = this.pane_mut(pane_id) {
                    pane.prev_tab(seq);
                    let idx = pane.active_tab;
                    let _ = this.ensure_tab_resident(pane_id, idx, window, cx);
                }
                this.focus_active_editor(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenVaultFolder, window, cx| {
                this.pick_vault_folder(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewMarkdownNote, window, cx| {
                this.new_markdown_note(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenDailyNote, window, cx| {
                this.open_daily_note(window, cx);
            }))
            .on_action(cx.listener(|this, _: &InsertWikiLink, window, cx| {
                this.open_link_inserter(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleBaseView, window, cx| {
                if this.vault.is_none() {
                    this.pick_vault_folder(window, cx);
                }
                this.base_view.open = !this.base_view.open;
                cx.notify();
            }))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .children(self.render_left_sidebar(cx))
                    .when(self.base_view.open, |row| {
                        row.child(crate::base_view::render_live_base_view(self, cx))
                    })
                    .when(!(self.base_view.open && self.base_view.full_width), |row| {
                        row.child(self.render_panes_area(cx))
                    })
                    .children(self.render_right_sidebar(cx)),
            )
            .when(self.show_workspace_status_bar(), |root| {
                root.child(self.render_status_bar(cx))
            })
            .children(self.render_quick_switcher(cx))
    }
}

impl SoraneWorkspace {
    pub(crate) fn select_base_row_and_open(
        &mut self,
        relative: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.base_view.selected_row_path = Some(relative.to_owned());
        self.base_view.status_message = None;
        if let Some(vault) = self.vault.clone() {
            let crosswalk = vault.merged_crosswalk();
            if let Some(obj) = vault.base_objects().iter().find(|o| o.path == relative) {
                let status_val = obj
                    .resolve_value("status", crosswalk)
                    .map(|v| v.display_text())
                    .unwrap_or_default();
                let topic_val = obj
                    .resolve_value("topic", crosswalk)
                    .map(|v| v.display_text())
                    .unwrap_or_default();
                let tags_val = obj.tags.join(", ");
                self.base_view
                    .sidecar_status_input
                    .update(cx, |s, cx| s.set_value(status_val, window, cx));
                self.base_view
                    .sidecar_topic_input
                    .update(cx, |s, cx| s.set_value(topic_val, window, cx));
                self.base_view
                    .sidecar_tags_input
                    .update(cx, |s, cx| s.set_value(tags_val, window, cx));
            }
            if self.base_view.full_width {
                self.base_view.full_width = false;
            }
            if let Ok(full_path) = vault.resolve_file_path(relative) {
                self.open_path_in_active_pane(full_path, window, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn save_selected_base_sidecar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_rel) = self.base_view.selected_row_path.clone() else {
            return;
        };
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let status = self.base_view.sidecar_status_input.read(cx).value().to_string();
        let topic = self.base_view.sidecar_topic_input.read(cx).value().to_string();
        let tags_raw = self.base_view.sidecar_tags_input.read(cx).value().to_string();
        let tags: Vec<String> = tags_raw
            .split([',', '、'])
            .map(|s| s.trim().trim_start_matches('#').to_owned())
            .filter(|s| !s.is_empty())
            .collect();

        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        let write_res = vault
            .save_object_meta(&target_rel, Some(&status), Some(&topic), &tags, None)
            .map(|saved_path| {
                let name = saved_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("metadata.md")
                    .to_owned();
                self.refresh_vault_folder(window, cx);
                name
            });
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let write_res = {
            let _ = window;
            let mut updates = std::collections::BTreeMap::new();
            let status_val = (!status.trim().is_empty())
                .then(|| ibis_formats::base_view::PropertyValue::Text(status.trim().to_owned()));
            let topic_val = (!topic.trim().is_empty())
                .then(|| ibis_formats::base_view::PropertyValue::Text(topic.trim().to_owned()));
            updates.insert("status".to_owned(), status_val);
            updates.insert("topic".to_owned(), topic_val);
            let is_connected = vault.is_connected_web_vault();
            vault
                .with_updated_object_properties_persisted(&target_rel, &updates, Some(&tags))
                .map(|(updated, written_rel, written_text)| {
                    self.vault = Some(std::sync::Arc::new(updated));
                    if is_connected {
                        #[cfg(target_family = "wasm")]
                        ibis_office_shell::web::persist_web_vault_file(
                            &written_rel,
                            written_text.as_bytes(),
                        );
                        #[cfg(not(target_family = "wasm"))]
                        let _ = &written_text;
                    }
                    written_rel
                        .rsplit('/')
                        .next()
                        .unwrap_or("metadata.md")
                        .to_owned()
                })
        };
        match write_res {
            Ok(name) => {
                self.base_view.status_message = Some(format!("属性を保存しました: {name}"));
            }
            Err(err) => {
                self.base_view.status_message = Some(format!("属性保存に失敗: {err}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn set_base_object_property(
        &mut self,
        target_rel: &str,
        key: &str,
        raw_value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let key_trimmed = key.trim();
        if key_trimmed.is_empty() {
            self.base_view.status_message = Some("属性キーを入力してください".to_owned());
            cx.notify();
            return;
        }
        let parsed = ibis_formats::base_view::parse_inline_property_value(key_trimmed, raw_value);
        let mut updates = std::collections::BTreeMap::new();
        updates.insert(key_trimmed.to_owned(), parsed);
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        let write_res = vault.set_object_properties(target_rel, &updates, None).map(|saved_path| {
            let name = saved_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("metadata.md")
                .to_owned();
            self.refresh_vault_folder(window, cx);
            name
        });
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let write_res = {
            let _ = window;
            let is_connected = vault.is_connected_web_vault();
            vault
                .with_updated_object_properties_persisted(target_rel, &updates, None)
                .map(|(updated, written_rel, written_text)| {
                    self.vault = Some(Arc::new(updated));
                    if is_connected {
                        #[cfg(target_family = "wasm")]
                        ibis_office_shell::web::persist_web_vault_file(
                            &written_rel,
                            written_text.as_bytes(),
                        );
                    }
                    written_rel
                })
        };
        match write_res {
            Ok(name) => {
                self.base_view.status_message = Some(format!(
                    "属性を更新しました: {key_trimmed} = {} ({name})",
                    if raw_value.trim().is_empty() {
                        "(削除)"
                    } else {
                        raw_value.trim()
                    }
                ));
            }
            Err(err) => {
                self.base_view.status_message = Some(format!("属性更新に失敗: {err}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn apply_selected_base_custom_property(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_rel) = self.base_view.selected_row_path.clone() else {
            return;
        };
        let key = self
            .base_view
            .custom_prop_key_input
            .read(cx)
            .value()
            .to_string();
        let val = self
            .base_view
            .custom_prop_val_input
            .read(cx)
            .value()
            .to_string();
        self.set_base_object_property(&target_rel, &key, &val, window, cx);
    }

    pub(crate) fn accept_crosswalk_suggestion(
        &mut self,
        canonical_key: &str,
        alias_key: &str,
        label: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        let res = vault
            .save_crosswalk_alias(canonical_key, alias_key, label)
            .map(|saved_path| {
                let name = saved_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("ontology-crosswalk.md")
                    .to_owned();
                self.refresh_vault_folder(window, cx);
                name
            });
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let res = {
            let _ = window;
            let is_connected = vault.is_connected_web_vault();
            vault
                .with_saved_crosswalk_alias(canonical_key, alias_key, label)
                .map(|(updated, target_rel, rendered)| {
                    self.vault = Some(Arc::new(updated));
                    if is_connected {
                        #[cfg(target_family = "wasm")]
                        ibis_office_shell::web::persist_web_vault_file(
                            &target_rel,
                            rendered.as_bytes(),
                        );
                    }
                    target_rel
                })
        };
        match res {
            Ok(name) => {
                self.base_view.status_message = Some(format!(
                    "語彙統合を保存しました: {alias_key} → {canonical_key} ({name})"
                ));
            }
            Err(err) => {
                self.base_view.status_message = Some(format!("語彙統合の保存に失敗: {err}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn unify_entity_variant_issue(
        &mut self,
        canonical_id: &str,
        canonical_label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        let res = vault
            .unify_entity_variants(canonical_id, canonical_label)
            .map(|count| {
                self.refresh_vault_folder(window, cx);
                count
            });
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let res = {
            let _ = window;
            let is_connected = vault.is_connected_web_vault();
            vault
                .with_unified_entity_variants(canonical_id, canonical_label)
                .map(|(updated, written, count)| {
                    self.vault = Some(Arc::new(updated));
                    if is_connected {
                        #[cfg(target_family = "wasm")]
                        for (rel_path, text) in written {
                            ibis_office_shell::web::persist_web_vault_file(
                                &rel_path,
                                text.as_bytes(),
                            );
                        }
                    }
                    count
                })
        };
        match res {
            Ok(count) => {
                self.base_view.status_message = Some(format!(
                    "表記ゆれを「{canonical_label}」へ統一しました（{count} 件更新）"
                ));
            }
            Err(err) => {
                self.base_view.status_message = Some(format!("表記ゆれ統一に失敗: {err}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn save_current_base_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let mut spec = self.base_view.effective_spec(
            vault.base_views(),
            vault.base_objects(),
            vault.merged_crosswalk(),
        );
        let file_name = if !spec.path.is_empty() && spec.path.ends_with(".base.md") {
            spec.path.clone()
        } else {
            let ts = ibis_office_shell::clock::unix_millis() / 1000;
            if spec.title == "Vault Base" || spec.title == "Instant Base" {
                spec.title = format!("カスタムビュー {ts}");
            }
            if vault.base_views().is_empty() {
                "index.base.md".to_owned()
            } else {
                format!("view-{ts}.base.md")
            }
        };
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        let res = vault.save_base_view(&file_name, &spec).map(|saved_path| {
            let rel = saved_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&file_name)
                .to_owned();
            self.refresh_vault_folder(window, cx);
            rel
        });
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let res = {
            let _ = window;
            let is_connected = vault.is_connected_web_vault();
            vault
                .with_saved_base_view(&file_name, &spec)
                .map(|(updated, rel, rendered)| {
                    self.vault = Some(Arc::new(updated));
                    if is_connected {
                        #[cfg(target_family = "wasm")]
                        ibis_office_shell::web::persist_web_vault_file(&rel, rendered.as_bytes());
                    }
                    rel
                })
        };
        match res {
            Ok(rel) => {
                self.base_view.selected_view_path = Some(rel.clone());
                self.save_workspace_session(cx);
                self.base_view.status_message = Some(format!("ビューを保存しました: {rel}"));
            }
            Err(err) => {
                self.base_view.status_message = Some(format!("ビュー保存に失敗: {err}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn export_active_base_to_xlsx(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let search_text = self.base_view.search_input.read(cx).value().to_string();
        let result = crate::base_view::evaluate_workspace_base(
            &self.base_view,
            vault.base_objects(),
            vault.base_views(),
            vault.merged_crosswalk(),
            &search_text,
            Some(vault.classification_taxonomy()),
        );
        let bytes = match ibis_formats::base_view::export_base_view_xlsx(&result, &result.title) {
            Ok(b) => b,
            Err(err) => {
                self.base_view.status_message = Some(format!("XLSX 出力に失敗: {err}"));
                cx.notify();
                return;
            }
        };

        #[cfg(not(target_family = "wasm"))]
        {
            let ts = ibis_office_shell::clock::unix_millis() / 1000;
            let file_name = format!("base-export-{ts}.xlsx");
            let out_path = vault.root().join(&file_name);
            match std::fs::write(&out_path, &bytes) {
                Ok(()) => {
                    self.refresh_vault_folder(window, cx);
                    self.base_view.full_width = false;
                    self.open_path_in_active_pane(out_path, window, cx);
                    self.base_view.status_message =
                        Some(format!("XLSX を書き出しました: {file_name} ({} 行)", result.rows.len()));
                }
                Err(err) => {
                    self.base_view.status_message = Some(format!("ファイル保存に失敗: {err}"));
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            let ts = ibis_office_shell::clock::unix_millis() / 1000;
            let file_name = format!("base-export-{ts}.xlsx");
            let out_path = vault.root().join(&file_name);
            self.hydrate_web_vault_bytes(file_name.clone(), bytes.clone(), cx);
            if vault.is_connected_web_vault() {
                ibis_office_shell::web::persist_web_vault_file(&file_name, &bytes);
            }
            self.base_view.full_width = false;
            self.open_web_bytes_tab_with_path(Some(out_path), file_name.clone(), bytes, window, cx);
            self.base_view.status_message = Some(format!(
                "XLSX を書き出して開きました: {file_name} ({} 行)",
                result.rows.len()
            ));
        }
        cx.notify();
    }

    pub(crate) fn export_active_ontology_jsonld(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let clusters = vault.entity_clusters();
        let jsonld = ibis_formats::base_view::export_ontology_jsonld(
            vault.base_objects(),
            vault.merged_crosswalk(),
            clusters,
        );
        let rendered = match serde_json::to_string_pretty(&jsonld) {
            Ok(s) => s,
            Err(err) => {
                self.base_view.status_message = Some(format!("JSON-LD 生成に失敗: {err}"));
                cx.notify();
                return;
            }
        };

        #[cfg(not(target_family = "wasm"))]
        {
            let ts = ibis_office_shell::clock::unix_millis() / 1000;
            let file_name = format!("ontology-export-{ts}.json");
            let out_path = vault.root().join(&file_name);
            match std::fs::write(&out_path, rendered.as_bytes()) {
                Ok(()) => {
                    self.refresh_vault_folder(window, cx);
                    self.base_view.full_width = false;
                    self.open_path_in_active_pane(out_path, window, cx);
                    self.base_view.status_message = Some(format!(
                        "JSON-LD を書き出しました: {file_name} (クラスタ {} 件)",
                        clusters.len()
                    ));
                }
                Err(err) => {
                    self.base_view.status_message = Some(format!("ファイル保存に失敗: {err}"));
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            let cluster_count = clusters.len();
            let ts = ibis_office_shell::clock::unix_millis() / 1000;
            let file_name = format!("ontology-export-{ts}.json");
            let out_path = vault.root().join(&file_name);
            self.hydrate_web_vault_file(file_name.clone(), rendered.clone(), cx);
            if vault.is_connected_web_vault() {
                ibis_office_shell::web::persist_web_vault_file(&file_name, rendered.as_bytes());
            }
            self.base_view.full_width = false;
            self.open_web_bytes_tab_with_path(
                Some(out_path),
                file_name.clone(),
                rendered.into_bytes(),
                window,
                cx,
            );
            self.base_view.status_message = Some(format!(
                "JSON-LD を書き出して開きました: {file_name} (クラスタ {cluster_count} 件)"
            ));
        }
        cx.notify();
    }

    pub(crate) fn export_active_base_markdown_report(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.export_active_base_deliverable(false, window, cx);
    }

    pub(crate) fn export_active_base_marp_deck(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.export_active_base_deliverable(true, window, cx);
    }

    fn export_active_base_deliverable(
        &mut self,
        as_marp_deck: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let search_text = self.base_view.search_input.read(cx).value().to_string();
        let objects = vault.base_objects();
        let views = vault.base_views();
        let crosswalk = vault.merged_crosswalk();
        let result = crate::base_view::evaluate_workspace_base(
            &self.base_view,
            objects,
            views,
            crosswalk,
            &search_text,
            Some(vault.classification_taxonomy()),
        );
        let group_by = self.base_view.group_by.as_deref();
        let taxonomy = Some(vault.classification_taxonomy());
        let rendered = if as_marp_deck {
            ibis_formats::base_view::render_base_marp_deck_with_taxonomy(
                &result,
                objects,
                crosswalk,
                None,
                group_by,
                taxonomy,
            )
        } else {
            ibis_formats::base_view::render_base_markdown_report_with_taxonomy(
                &result,
                objects,
                crosswalk,
                None,
                group_by,
                taxonomy,
            )
        };
        #[cfg(not(target_family = "wasm"))]
        {
            let ts = ibis_office_shell::clock::unix_millis() / 1000;
            let file_name = if as_marp_deck {
                format!("briefing-deck-{ts}.md")
            } else {
                format!("summary-report-{ts}.md")
            };
            let out_path = vault.root().join(&file_name);
            match std::fs::write(&out_path, rendered.as_bytes()) {
                Ok(()) => {
                    self.refresh_vault_folder(window, cx);
                    self.base_view.full_width = false;
                    self.open_path_in_active_pane(out_path, window, cx);
                    let label = if as_marp_deck { "Marp スライド" } else { "Markdown レポート" };
                    self.base_view.status_message = Some(format!(
                        "{label}を生成しました: {file_name} ({} 件)",
                        result.rows.len()
                    ));
                }
                Err(err) => {
                    self.base_view.status_message = Some(format!("ファイル保存に失敗: {err}"));
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            let ts = ibis_office_shell::clock::unix_millis() / 1000;
            let file_name = if as_marp_deck {
                format!("briefing-deck-{ts}.md")
            } else {
                format!("summary-report-{ts}.md")
            };
            let out_path = vault.root().join(&file_name);
            self.hydrate_web_vault_file(file_name.clone(), rendered.clone(), cx);
            if vault.is_connected_web_vault() {
                ibis_office_shell::web::persist_web_vault_file(&file_name, rendered.as_bytes());
            }
            self.base_view.full_width = false;
            self.open_web_bytes_tab_with_path(
                Some(out_path),
                file_name.clone(),
                rendered.into_bytes(),
                window,
                cx,
            );
            let label = if as_marp_deck { "Marp スライド" } else { "Markdown レポート" };
            self.base_view.status_message = Some(format!(
                "{label}を生成して開きました: {file_name} ({} 件)",
                result.rows.len()
            ));
        }
        cx.notify();
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_family = "wasm"))]
    pub(crate) fn run_vault_sql_query(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let sql = self.base_view.sql_input.read(cx).value().to_string();
        if let Err(err) = ibis_doc_model::query::validate_select(&sql) {
            self.base_view.sql_result = Some(crate::base_view::VaultSqlPreview {
                error: Some(err),
                ..Default::default()
            });
            cx.notify();
            return;
        }
        let objects = vault.base_objects();
        let crosswalk = vault.merged_crosswalk();
        let clusters = vault.entity_clusters();
        let tables = ibis_formats::base_view::vault_ontology_to_qtables_with_taxonomy(
            objects,
            crosswalk,
            clusters,
            Some(vault.classification_taxonomy()),
        );
        match ibis_doc_model::query::query_datasets_in_memory(&tables, &sql, 100, 256 * 1024) {
            Ok(res) => {
                let rows = res
                    .rows
                    .into_iter()
                    .map(|r| {
                        r.into_iter()
                            .map(|v| match v {
                                serde_json::Value::Null => String::new(),
                                serde_json::Value::String(s) => s,
                                other => other.to_string(),
                            })
                            .collect()
                    })
                    .collect();
                self.base_view.sql_result = Some(crate::base_view::VaultSqlPreview {
                    columns: res.columns,
                    rows,
                    truncated: res.truncated,
                    error: None,
                });
            }
            Err(err) => {
                self.base_view.sql_result = Some(crate::base_view::VaultSqlPreview {
                    error: Some(err),
                    ..Default::default()
                });
            }
        }
        cx.notify();
    }

    pub(crate) fn execute_entity_ontology_action(
        &mut self,
        canonical_id: &str,
        action_kind: ibis_formats::base_view::OntologyActionKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use ibis_formats::base_view::{synthesize_entity_record, synthesize_instant_base};
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let objects = vault.base_objects();
        let crosswalk = vault.merged_crosswalk();
        let clusters = vault.entity_clusters();
        let Some(cluster) = clusters.iter().find(|c| c.canonical_id == canonical_id) else {
            self.base_view.status_message = Some("対象エンティティが見つかりません".to_owned());
            cx.notify();
            return;
        };
        let golden = synthesize_entity_record(cluster, objects, crosswalk);
        let mentioned: std::collections::BTreeSet<&str> =
            cluster.mentions.iter().map(|m| m.path.as_str()).collect();
        let scoped: Vec<_> = objects
            .iter()
            .filter(|o| mentioned.contains(o.path.as_str()))
            .cloned()
            .collect();
        let spec = synthesize_instant_base(&scoped, crosswalk);

        #[cfg(not(target_family = "wasm"))]
        {
            use ibis_formats::base_view::{
                OntologyActionKind, apply_golden_record_to_template_bytes,
                evaluate_base_view_with_taxonomy, export_base_view_xlsx,
                golden_record_to_prefill_payload, match_actions_for_entity,
                render_base_markdown_report_with_taxonomy, render_base_marp_deck_with_taxonomy,
                render_vault_tech_review_deck,
            };
            let taxonomy = Some(vault.classification_taxonomy());
            let ts = ibis_office_shell::clock::unix_millis() / 1000;
            let res: Result<(String, Vec<u8>, &'static str), String> = match action_kind {
                OntologyActionKind::GenerateMarpDeck => {
                    let eval =
                        evaluate_base_view_with_taxonomy(&scoped, &spec, crosswalk, "", taxonomy);
                    let md = render_base_marp_deck_with_taxonomy(
                        &eval,
                        &scoped,
                        crosswalk,
                        Some(&golden),
                        Some("status"),
                        taxonomy,
                    );
                    Ok((format!("entity-deck-{ts}.md"), md.into_bytes(), "Marp スライド"))
                }
                OntologyActionKind::GenerateTechReviewDeck => {
                    let eval =
                        evaluate_base_view_with_taxonomy(&scoped, &spec, crosswalk, "", taxonomy);
                    let md = render_vault_tech_review_deck(
                        &eval,
                        &scoped,
                        crosswalk,
                        Some(&golden),
                        Some("status"),
                    );
                    Ok((
                        format!("tech-review-deck-{ts}.md"),
                        md.into_bytes(),
                        "技術レビュー スライド",
                    ))
                }
                OntologyActionKind::GenerateMarkdownReport => {
                    let eval =
                        evaluate_base_view_with_taxonomy(&scoped, &spec, crosswalk, "", taxonomy);
                    let md = render_base_markdown_report_with_taxonomy(
                        &eval,
                        &scoped,
                        crosswalk,
                        Some(&golden),
                        Some("status"),
                        taxonomy,
                    );
                    Ok((
                        format!("entity-report-{ts}.md"),
                        md.into_bytes(),
                        "Markdown レポート",
                    ))
                }
                OntologyActionKind::ExportBaseXlsx => {
                    let eval =
                        evaluate_base_view_with_taxonomy(&scoped, &spec, crosswalk, "", taxonomy);
                    export_base_view_xlsx(&eval, &golden.canonical_label)
                        .map(|bytes| (format!("entity-table-{ts}.xlsx"), bytes, "比較表 XLSX"))
                        .map_err(|e| e.to_string())
                }
                OntologyActionKind::BindingPrefill => {
                    let matched_template_action =
                        match_actions_for_entity(&golden, vault.ontology_actions())
                            .into_iter()
                            .find(|act| {
                                act.action_kind == OntologyActionKind::BindingPrefill
                                    && act
                                        .binding_spec_path
                                        .as_deref()
                                        .is_some_and(|p| vault.root().join(p).is_file())
                                    && act
                                        .template_path
                                        .as_deref()
                                        .is_some_and(|p| vault.root().join(p).is_file())
                            });

                    if let Some(act) = matched_template_action {
                        let spec_rel = act.binding_spec_path.as_deref().unwrap_or_default();
                        let tmpl_rel = act.template_path.as_deref().unwrap_or_default();
                        let spec_bytes = std::fs::read(vault.root().join(spec_rel))
                            .map_err(|e| format!("Binding 仕様の読込に失敗 ({spec_rel}): {e}"));
                        let tmpl_bytes = std::fs::read(vault.root().join(tmpl_rel))
                            .map_err(|e| format!("テンプレートの読込に失敗 ({tmpl_rel}): {e}"));
                        match (spec_bytes, tmpl_bytes) {
                            (Ok(sb), Ok(tb)) => {
                                if let Some(bspec) =
                                    ibis_formats::binding_ir::load_vault_binding_spec(spec_rel, &sb)
                                {
                                    apply_golden_record_to_template_bytes(
                                        tmpl_rel, &tb, &bspec, &golden, true,
                                    )
                                    .map(|filled| {
                                        let ext = filled.format;
                                        (
                                            format!("entity-filled-{ts}.{ext}"),
                                            filled.output_bytes,
                                            "Binding IR 記入済みテンプレート",
                                        )
                                    })
                                    .map_err(|e| e.to_string())
                                } else {
                                    Err(format!("Binding 仕様のパースに失敗: {spec_rel}"))
                                }
                            }
                            (Err(e), _) | (_, Err(e)) => Err(e),
                        }
                    } else {
                        let payload = golden_record_to_prefill_payload(&golden);
                        serde_json::to_string_pretty(&payload)
                            .map(|s| {
                                (
                                    format!("entity-prefill-{ts}.json"),
                                    s.into_bytes(),
                                    "Binding IR 申請 JSON",
                                )
                            })
                            .map_err(|e| e.to_string())
                    }
                }
                _ => Err("未対応のアクション種別です".to_owned()),
            };
            match res {
                Ok((file_name, bytes, kind_label)) => {
                    let out_path = vault.root().join(&file_name);
                    match std::fs::write(&out_path, &bytes) {
                        Ok(()) => {
                            self.refresh_vault_folder(window, cx);
                            self.open_path_in_active_pane(out_path, window, cx);
                            self.base_view.status_message = Some(format!(
                                "「{}」の{kind_label}を生成しました: {file_name}",
                                golden.canonical_label
                            ));
                        }
                        Err(err) => {
                            self.base_view.status_message =
                                Some(format!("ファイル保存に失敗: {err}"));
                        }
                    }
                }
                Err(err) => {
                    self.base_view.status_message = Some(format!("アクション実行に失敗: {err}"));
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            use ibis_formats::base_view::{
                OntologyActionKind, apply_golden_record_to_template_bytes,
                evaluate_base_view_with_taxonomy, export_base_view_xlsx,
                golden_record_to_prefill_payload, match_actions_for_entity,
                render_base_markdown_report_with_taxonomy, render_base_marp_deck_with_taxonomy,
                render_vault_tech_review_deck,
            };
            let taxonomy = Some(vault.classification_taxonomy());
            let ts = ibis_office_shell::clock::unix_millis() / 1000;
            let res: Result<(String, Vec<u8>, &'static str), String> = match action_kind {
                OntologyActionKind::GenerateMarpDeck => {
                    let eval =
                        evaluate_base_view_with_taxonomy(&scoped, &spec, crosswalk, "", taxonomy);
                    let md = render_base_marp_deck_with_taxonomy(
                        &eval,
                        &scoped,
                        crosswalk,
                        Some(&golden),
                        Some("status"),
                        taxonomy,
                    );
                    Ok((format!("entity-deck-{ts}.md"), md.into_bytes(), "Marp スライド"))
                }
                OntologyActionKind::GenerateTechReviewDeck => {
                    let eval =
                        evaluate_base_view_with_taxonomy(&scoped, &spec, crosswalk, "", taxonomy);
                    let md = render_vault_tech_review_deck(
                        &eval,
                        &scoped,
                        crosswalk,
                        Some(&golden),
                        Some("status"),
                    );
                    Ok((
                        format!("tech-review-deck-{ts}.md"),
                        md.into_bytes(),
                        "技術レビュースライド",
                    ))
                }
                OntologyActionKind::GenerateMarkdownReport => {
                    let eval =
                        evaluate_base_view_with_taxonomy(&scoped, &spec, crosswalk, "", taxonomy);
                    let md = render_base_markdown_report_with_taxonomy(
                        &eval,
                        &scoped,
                        crosswalk,
                        Some(&golden),
                        Some("status"),
                        taxonomy,
                    );
                    Ok((
                        format!("entity-report-{ts}.md"),
                        md.into_bytes(),
                        "Markdown レポート",
                    ))
                }
                OntologyActionKind::ExportBaseXlsx => {
                    let eval =
                        evaluate_base_view_with_taxonomy(&scoped, &spec, crosswalk, "", taxonomy);
                    export_base_view_xlsx(&eval, &golden.canonical_label)
                        .map(|bytes| (format!("entity-table-{ts}.xlsx"), bytes, "比較表 XLSX"))
                        .map_err(|e| e.to_string())
                }
                OntologyActionKind::BindingPrefill => {
                    let matched_template_action =
                        match_actions_for_entity(&golden, vault.ontology_actions())
                            .into_iter()
                            .find(|act| {
                                act.action_kind == OntologyActionKind::BindingPrefill
                                    && act
                                        .binding_spec_path
                                        .as_deref()
                                        .is_some_and(|p| vault.bytes_for(p).is_some())
                                    && act
                                        .template_path
                                        .as_deref()
                                        .is_some_and(|p| vault.bytes_for(p).is_some())
                            });

                    if let Some(act) = matched_template_action {
                        let spec_rel = act.binding_spec_path.as_deref().unwrap_or_default();
                        let tmpl_rel = act.template_path.as_deref().unwrap_or_default();
                        match (vault.bytes_for(spec_rel), vault.bytes_for(tmpl_rel)) {
                            (Some(sb), Some(tb)) => {
                                if let Some(bspec) =
                                    ibis_formats::binding_ir::load_vault_binding_spec(spec_rel, &sb)
                                {
                                    apply_golden_record_to_template_bytes(
                                        tmpl_rel, &tb, &bspec, &golden, true,
                                    )
                                    .map(|filled| {
                                        let ext = filled.format;
                                        (
                                            format!("entity-filled-{ts}.{ext}"),
                                            filled.output_bytes,
                                            "Binding IR 記入済みテンプレート",
                                        )
                                    })
                                    .map_err(|e| e.to_string())
                                } else {
                                    Err(format!("Binding 仕様のパースに失敗: {spec_rel}"))
                                }
                            }
                            _ => Err("テンプレートまたは仕様ファイルが未取得です".to_owned()),
                        }
                    } else {
                        let payload = golden_record_to_prefill_payload(&golden);
                        serde_json::to_string_pretty(&payload)
                            .map(|s| {
                                (
                                    format!("entity-prefill-{ts}.json"),
                                    s.into_bytes(),
                                    "Binding IR 申請 JSON",
                                )
                            })
                            .map_err(|e| e.to_string())
                    }
                }
                _ => Err("未対応のアクション種別です".to_owned()),
            };
            match res {
                Ok((file_name, bytes, kind_label)) => {
                    let out_path = vault.root().join(&file_name);
                    self.hydrate_web_vault_bytes(file_name.clone(), bytes.clone(), cx);
                    if vault.is_connected_web_vault() {
                        ibis_office_shell::web::persist_web_vault_file(&file_name, &bytes);
                    }
                    self.base_view.full_width = false;
                    self.open_web_bytes_tab_with_path(
                        Some(out_path),
                        file_name.clone(),
                        bytes,
                        window,
                        cx,
                    );
                    self.base_view.status_message = Some(format!(
                        "「{}」の{kind_label}を生成して開きました: {file_name}",
                        golden.canonical_label
                    ));
                }
                Err(err) => {
                    self.base_view.status_message = Some(format!("アクション実行に失敗: {err}"));
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn apply_classification_tag_to_object(
        &mut self,
        target_rel: &str,
        tag: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let mut tags = vault
            .base_objects()
            .iter()
            .find(|obj| obj.path == target_rel)
            .map(|obj| obj.tags.clone())
            .unwrap_or_default();
        if !tags.iter().any(|existing| existing == tag) {
            tags.push(tag.to_owned());
        }
        let updates = std::collections::BTreeMap::new();
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        let res = vault
            .set_object_properties(target_rel, &updates, Some(&tags))
            .map(|_| self.refresh_vault_folder(window, cx));
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let res = {
            let _ = window;
            let is_connected = vault.is_connected_web_vault();
            vault
                .with_updated_object_properties_persisted(target_rel, &updates, Some(&tags))
                .map(|(updated, written_rel, written_text)| {
                    self.vault = Some(Arc::new(updated));
                    if is_connected {
                        #[cfg(target_family = "wasm")]
                        ibis_office_shell::web::persist_web_vault_file(
                            &written_rel,
                            written_text.as_bytes(),
                        );
                    }
                })
        };
        match res {
            Ok(()) => {
                self.base_view.status_message = Some(format!(
                    "「{target_rel}」に機密タグ #{tag} を付与しました"
                ));
            }
            Err(err) => {
                self.base_view.status_message = Some(format!("機密タグの付与に失敗: {err}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn step_base_row_selection(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let search_text = self.base_view.search_input.read(cx).value().to_string();
        let result = crate::base_view::evaluate_workspace_base(
            &self.base_view,
            vault.base_objects(),
            vault.base_views(),
            vault.merged_crosswalk(),
            &search_text,
            Some(vault.classification_taxonomy()),
        );
        if result.rows.is_empty() {
            return;
        }
        let len = result.rows.len() as isize;
        let current_idx = self
            .base_view
            .selected_row_path
            .as_deref()
            .and_then(|sel| result.rows.iter().position(|r| r.path == sel))
            .map(|i| i as isize);
        let next_idx = match current_idx {
            Some(i) => (i + delta).rem_euclid(len) as usize,
            None => {
                if delta >= 0 {
                    0
                } else {
                    (len - 1) as usize
                }
            }
        };
        let next_path = result.rows[next_idx].path.clone();
        self.select_base_row_and_open(&next_path, window, cx);
    }

    pub(crate) fn apply_bulk_status_to_selected(
        &mut self,
        status: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[allow(unused_mut)]
        let Some(mut vault) = self.vault.clone() else {
            return;
        };
        let targets: Vec<String> = self.base_view.bulk_selected_paths.iter().cloned().collect();
        if targets.is_empty() {
            return;
        }
        let mut updates = std::collections::BTreeMap::new();
        updates.insert(
            "status".to_owned(),
            Some(ibis_formats::base_view::PropertyValue::Text(
                status.to_owned(),
            )),
        );
        let mut ok_count = 0usize;
        let mut first_err: Option<String> = None;
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let is_connected = vault.is_connected_web_vault();
        for rel in &targets {
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            let res = vault.set_object_properties(rel, &updates, None).map(|_| ());
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
            let res = vault
                .with_updated_object_properties_persisted(rel, &updates, None)
                .map(|(updated, written_rel, written_text)| {
                    vault = Arc::new(updated);
                    if is_connected {
                        #[cfg(target_family = "wasm")]
                        ibis_office_shell::web::persist_web_vault_file(
                            &written_rel,
                            written_text.as_bytes(),
                        );
                    }
                });
            match res {
                Ok(()) => ok_count += 1,
                Err(err) => {
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
        }
        if ok_count > 0 {
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            self.refresh_vault_folder(window, cx);
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
            {
                let _ = window;
                self.vault = Some(vault);
            }
            self.base_view.bulk_selected_paths.clear();
            self.base_view.status_message = Some(format!(
                "{ok_count} 件のステータスを「{status}」へ一括更新しました"
            ));
        } else if let Some(err) = first_err {
            self.base_view.status_message = Some(format!("一括更新に失敗: {err}"));
        }
        cx.notify();
    }

    pub(crate) fn apply_bulk_tag_to_selected(
        &mut self,
        tag: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[allow(unused_mut)]
        let Some(mut vault) = self.vault.clone() else {
            return;
        };
        let targets: Vec<String> = self.base_view.bulk_selected_paths.iter().cloned().collect();
        if targets.is_empty() {
            return;
        }
        let updates = std::collections::BTreeMap::new();
        let mut ok_count = 0usize;
        let mut first_err: Option<String> = None;
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let is_connected = vault.is_connected_web_vault();
        for rel in &targets {
            let mut tags = vault
                .base_objects()
                .iter()
                .find(|obj| obj.path == *rel)
                .map(|obj| obj.tags.clone())
                .unwrap_or_default();
            if !tags.iter().any(|existing| existing == tag) {
                tags.push(tag.to_owned());
            }
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            let res = vault
                .set_object_properties(rel, &updates, Some(&tags))
                .map(|_| ());
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
            let res = vault
                .with_updated_object_properties_persisted(rel, &updates, Some(&tags))
                .map(|(updated, written_rel, written_text)| {
                    vault = Arc::new(updated);
                    if is_connected {
                        #[cfg(target_family = "wasm")]
                        ibis_office_shell::web::persist_web_vault_file(
                            &written_rel,
                            written_text.as_bytes(),
                        );
                    }
                });
            match res {
                Ok(()) => ok_count += 1,
                Err(err) => {
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
        }
        if ok_count > 0 {
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            self.refresh_vault_folder(window, cx);
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
            {
                let _ = window;
                self.vault = Some(vault);
            }
            self.base_view.bulk_selected_paths.clear();
            self.base_view.status_message =
                Some(format!("{ok_count} 件に機密タグ #{tag} を一括付与しました"));
        } else if let Some(err) = first_err {
            self.base_view.status_message = Some(format!("一括タグ付与に失敗: {err}"));
        }
        cx.notify();
    }

    pub(crate) fn copy_vault_ai_extraction_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let objects = vault.base_objects();
        let views = vault.base_views();
        let crosswalk = vault.merged_crosswalk();
        let spec = self.base_view.effective_spec(views, objects, crosswalk);
        let bundle = ibis_formats::base_view::build_extraction_schema_bundle_with_taxonomy(
            objects,
            &spec,
            crosswalk,
            None,
            20,
            Some(vault.classification_taxonomy()),
        );
        cx.write_to_clipboard(ClipboardItem::new_string(bundle.prompt_template.clone()));
        self.base_view.status_message = Some(format!(
            "AI 抽出プロンプトをクリップボードにコピーしました（候補 {} 件 / 外部AI禁止除外 {} 件）",
            bundle.candidates.len(),
            bundle.skipped_external_ai_blocked
        ));
        cx.notify();
    }

    pub(crate) fn preview_vault_ai_extraction(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let raw = self.base_view.ai_extract_json_input.read(cx).value().to_string();
        if raw.trim().is_empty() {
            self.base_view.ai_extract_error =
                Some("AI からの抽出提案 JSON を貼り付けてください".to_owned());
            self.base_view.ai_extract_plan = None;
            cx.notify();
            return;
        }
        match ibis_formats::base_view::parse_extraction_proposals(&raw) {
            Ok(proposals) => {
                let plan = ibis_formats::base_view::plan_extraction_diffs(
                    vault.base_objects(),
                    &proposals,
                    vault.merged_crosswalk(),
                    false,
                );
                self.base_view.ai_extract_error = None;
                self.base_view.status_message = Some(format!(
                    "差分プレビュー生成完了: {} ファイル / {} 項目",
                    plan.actionable_docs, plan.total_field_changes
                ));
                self.base_view.ai_extract_plan = Some(plan);
            }
            Err(err) => {
                self.base_view.ai_extract_error = Some(err.to_string());
                self.base_view.ai_extract_plan = None;
            }
        }
        cx.notify();
    }

    pub(crate) fn apply_vault_ai_extraction_plan(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[allow(unused_mut)]
        let Some(mut vault) = self.vault.clone() else {
            return;
        };
        let Some(plan) = self.base_view.ai_extract_plan.clone() else {
            return;
        };
        if plan.docs.is_empty() {
            return;
        }
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        let res = vault
            .apply_extraction_diff_plan(&plan)
            .map(|written| {
                self.refresh_vault_folder(window, cx);
                written.len()
            });
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let res: Result<usize, String> = {
            let _ = window;
            let is_connected = vault.is_connected_web_vault();
            let mut count = 0usize;
            let mut err_out = None;
            let mut written_pairs: Vec<(String, String)> = Vec::new();
            for doc in &plan.docs {
                let mut updates = std::collections::BTreeMap::new();
                for diff in &doc.diffs {
                    updates.insert(diff.key.clone(), Some(diff.after.clone()));
                }
                match vault.with_updated_object_properties_persisted(
                    &doc.path,
                    &updates,
                    doc.tags_after.as_deref(),
                ) {
                    Ok((updated, written_rel, written_text)) => {
                        vault = Arc::new(updated);
                        written_pairs.push((written_rel, written_text));
                        count += 1;
                    }
                    Err(e) => {
                        err_out = Some(e);
                        break;
                    }
                }
            }
            if let Some(e) = err_out {
                Err(e)
            } else {
                self.vault = Some(vault);
                if is_connected {
                    #[cfg(target_family = "wasm")]
                    for (rel_path, text) in written_pairs {
                        ibis_office_shell::web::persist_web_vault_file(&rel_path, text.as_bytes());
                    }
                }
                Ok(count)
            }
        };
        match res {
            Ok(written_count) => {
                self.base_view.ai_extract_plan = None;
                self.base_view.ai_extract_error = None;
                self.base_view.status_message = Some(format!(
                    "AI 抽出提案を承認・適用しました（{written_count} ファイル更新）"
                ));
            }
            Err(err) => {
                self.base_view.ai_extract_error = Some(format!("適用に失敗: {err}"));
            }
        }
        cx.notify();
    }
    #[cfg(not(target_family = "wasm"))]
    fn save_active_file_to_google_drive(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.active_editor(cx).and_then(|ed| ed.read(cx).file_path()) else {
            self.form_assist.status_message = Some((
                "Google Drive に保存するファイルを開いてください。".into(),
                true,
            ));
            cx.notify();
            return;
        };
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("document")
            .to_string();
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                self.form_assist.status_message =
                    Some((format!("ファイルの読み込みに失敗しました: {e}"), true));
                cx.notify();
                return;
            }
        };
        self.form_assist.status_message =
            Some((format!("Google Drive に「{file_name}」を保存中…"), false));
        cx.notify();

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let res = (|| {
                let folder_id =
                    ibis_office_shell::mobile_google::drive_init_vault(None)?;
                ibis_office_shell::mobile_google::drive_save_file(
                    &file_name,
                    bytes,
                    None,
                    Some(&folder_id),
                )
            })();
            let _ = tx.send(res);
        });

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    rx.recv()
                        .unwrap_or_else(|e| Err(format!("Google Drive 保存が中断されました: {e}")))
                })
                .await;
            let _ = this.update_in(cx, |ws, _window, cx| {
                match res {
                    Ok(entry) => {
                        ws.form_assist.status_message = Some((
                            format!("Google Drive に保存しました: {} ({})", entry.name, entry.id),
                            false,
                        ));
                    }
                    Err(err) => {
                        ws.form_assist.status_message = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn current_help_locale() -> sorane_github::HelpLocale {
    match ibis_office_shell::i18n::language() {
        ibis_office_shell::i18n::Language::Japanese => sorane_github::HelpLocale::Ja,
        _ => sorane_github::HelpLocale::En,
    }
}

static INITIAL_SESSION_RESTORE_DONE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn should_restore_session_on_launch(
    launched_empty: bool,
    window_count: usize,
    flag: &std::sync::atomic::AtomicBool,
) -> bool {
    let already_done = flag.swap(true, std::sync::atomic::Ordering::AcqRel);
    !already_done && launched_empty && window_count <= 1
}

fn should_show_tab_strip(is_split: bool, total_tabs: usize) -> bool {
    is_split || total_tabs > 1
}

fn should_show_workspace_status_bar(
    has_vault: bool,
    left_sidebar_open: bool,
    right_sidebar_open: bool,
    base_view_open: bool,
    show_tab_strip: bool,
) -> bool {
    has_vault || left_sidebar_open || right_sidebar_open || base_view_open || show_tab_strip
}

#[allow(clippy::too_many_arguments)]
fn workspace_chrome_policy(
    path: Option<&Path>,
    file_name: Option<&str>,
    kind: Kind,
    read_only: bool,
    has_document: bool,
    ai_active: bool,
    toolbar_override: Option<bool>,
    right_sidebar_override: Option<bool>,
    show_tab_strip: bool,
    show_workspace_status_bar: bool,
) -> ibis_office_shell::window_editors::EmbeddedChromePolicy {
    let mut policy = chrome_policy_for(
        path,
        file_name,
        kind,
        read_only,
        toolbar_override,
        right_sidebar_override,
    );
    policy.show_title_row = !show_tab_strip;
    if !has_document {
        policy.show_menu_bar = !show_tab_strip;
        policy.show_toolbar = false;
    }
    policy.show_status_bar = has_document && !show_workspace_status_bar;
    if ai_active {
        policy.show_right_sidebar = true;
    }
    policy
}

fn resolve_workspace_right_sidebar_on_editor_change(
    editor_right_open: bool,
    last_editor_right_open: bool,
    workspace_right_open: bool,
) -> bool {
    if editor_right_open && !last_editor_right_open {
        false
    } else {
        workspace_right_open
    }
}

#[cfg(test)]
mod progressive_chrome_tests {
    use super::{
        resolve_workspace_right_sidebar_on_editor_change, should_show_tab_strip,
        should_show_workspace_status_bar, workspace_chrome_policy,
    };
    use ibis_formats::Kind;
    use std::path::Path;

    #[test]
    fn editor_right_sidebar_open_transition_closes_workspace_right_dock() {
        // Opening editor AI/inspector from closed closes Sorane right dock.
        assert!(!resolve_workspace_right_sidebar_on_editor_change(true, false, true));
        // Steady-state open editor sidebar keeps whatever workspace state is set explicitly.
        assert!(resolve_workspace_right_sidebar_on_editor_change(true, true, true));
        // Closing or keeping editor sidebar closed leaves workspace right dock unchanged.
        assert!(resolve_workspace_right_sidebar_on_editor_change(false, true, true));
        assert!(resolve_workspace_right_sidebar_on_editor_change(false, false, true));
        assert!(!resolve_workspace_right_sidebar_on_editor_change(true, false, false));
    }

    #[test]
    fn single_tab_unsplit_hides_tab_strip_and_workspace_status_bar() {
        let tabs = should_show_tab_strip(false, 1);
        assert!(!tabs);
        assert!(!should_show_workspace_status_bar(false, false, false, false, tabs));
        assert!(should_show_workspace_status_bar(true, false, false, false, tabs));
        assert!(should_show_workspace_status_bar(false, true, false, false, tabs));
        assert!(should_show_workspace_status_bar(false, false, true, false, tabs));
        assert!(should_show_workspace_status_bar(false, false, false, true, tabs));
    }

    #[test]
    fn multiple_tabs_or_split_enable_tab_strip_and_workspace_status_bar() {
        assert!(should_show_tab_strip(false, 2));
        assert!(should_show_tab_strip(true, 1));
        assert!(should_show_workspace_status_bar(false, false, false, false, true));
    }

    #[test]
    fn policy_switches_cleanly_between_single_file_and_workspace_chrome() {
        // Single start tab: native title row + menu bar, no toolbar or status bars.
        let start = workspace_chrome_policy(
            None,
            None,
            Kind::Document,
            false,
            false,
            false,
            None,
            None,
            false,
            false,
        );
        assert!(start.show_title_row);
        assert!(start.show_menu_bar);
        assert!(!start.show_toolbar);
        assert!(!start.show_status_bar);

        // Single open DOCX without vault/sidebars: native title row + menu + toolbar + native status bar.
        let single_doc = workspace_chrome_policy(
            Some(Path::new("/tmp/report.docx")),
            Some("report.docx"),
            Kind::Document,
            false,
            true,
            false,
            None,
            None,
            false,
            false,
        );
        assert!(single_doc.show_title_row);
        assert!(single_doc.show_menu_bar);
        assert!(single_doc.show_toolbar);
        assert!(single_doc.show_status_bar);

        // Multi-tab or vault mode: workspace owns tab strip & bottom status bar (no duplicate status bar).
        let multi = workspace_chrome_policy(
            Some(Path::new("/tmp/report.docx")),
            Some("report.docx"),
            Kind::Document,
            false,
            true,
            false,
            None,
            None,
            true,
            true,
        );
        assert!(!multi.show_title_row);
        assert!(multi.show_menu_bar);
        assert!(!multi.show_status_bar);

        // Vault single tab: keeps BaseEditor title row (for file actions), hands bottom status bar to workspace.
        let vault_single = workspace_chrome_policy(
            Some(Path::new("/tmp/note.md")),
            Some("note.md"),
            Kind::Document,
            false,
            true,
            false,
            None,
            None,
            false,
            true,
        );
        assert!(vault_single.show_title_row);
        assert!(!vault_single.show_status_bar);
    }
}

#[cfg(test)]
mod launch_restore_tests {
    use super::should_restore_session_on_launch;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn restores_only_on_first_empty_launch_window_not_on_subsequent_start_window() {
        let flag = AtomicBool::new(false);
        assert!(should_restore_session_on_launch(true, 1, &flag));
        // Second window (e.g. File -> Start Screen) must stay on Start Screen.
        assert!(!should_restore_session_on_launch(true, 2, &flag));
        // Even if the first window was closed and a new Start window is opened.
        assert!(!should_restore_session_on_launch(true, 1, &flag));
    }

    #[test]
    fn does_not_restore_later_when_first_window_opened_explicit_file() {
        let flag = AtomicBool::new(false);
        assert!(!should_restore_session_on_launch(false, 1, &flag));
        assert!(!should_restore_session_on_launch(true, 2, &flag));
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn vault_fingerprint_detects_edits_and_ignores_sqlite_cache() {
        let dir = std::env::temp_dir().join(format!(
            "sorane-vault-fp-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".sorane")).unwrap();
        std::fs::write(dir.join("note.md"), "# Hello\n").unwrap();

        let fp0 = super::compute_vault_fingerprint(&dir);
        assert_eq!(fp0, super::compute_vault_fingerprint(&dir));

        // Writing SQLite cache files under .sorane must NOT change the fingerprint.
        std::fs::write(dir.join(".sorane/vault.db"), b"sqlite-bytes").unwrap();
        std::fs::write(dir.join(".sorane/vault.db-wal"), b"wal-bytes").unwrap();
        assert_eq!(fp0, super::compute_vault_fingerprint(&dir));

        // Adding a custom taxonomy YAML or editing a Vault file MUST change the fingerprint.
        std::fs::write(
            dir.join(".sorane/classification-tags.yaml"),
            "schema: sorane.classification.taxonomy.v1\nprofile: test\ntags: []\n",
        )
        .unwrap();
        let fp1 = super::compute_vault_fingerprint(&dir);
        assert_ne!(fp0, fp1);

        std::fs::write(dir.join("note.md"), "# Hello Updated\nMore text\n").unwrap();
        let fp2 = super::compute_vault_fingerprint(&dir);
        assert_ne!(fp1, fp2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn compute_vault_fingerprint(root: &Path) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    const MAX_DEPTH: usize = 8;
    const MAX_ENTRIES: usize = 4096;

    fn walk(
        root: &Path,
        dir: &Path,
        depth: usize,
        out: &mut Vec<(String, u64, u128)>,
    ) {
        if depth > MAX_DEPTH || out.len() >= MAX_ENTRIES {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if out.len() >= MAX_ENTRIES {
                break;
            }
            let path = entry.path();
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if matches!(
                name_str.as_ref(),
                ".git" | "node_modules" | "target" | ".DS_Store" | "Thumbs.db"
            ) {
                continue;
            }
            // Ignore internal SQLite/Turso cache files so indexing never triggers a refresh loop.
            if name_str.ends_with(".db")
                || name_str.ends_with(".db-wal")
                || name_str.ends_with(".db-shm")
                || name_str.ends_with(".sqlite")
                || name_str.ends_with(".sqlite-wal")
                || name_str.ends_with(".sqlite-shm")
            {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                walk(root, &path, depth + 1, out);
            } else if ft.is_file() {
                if let Ok(meta) = entry.metadata() {
                    let rel = path
                        .strip_prefix(root)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    let mtime_nanos = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_nanos())
                        .unwrap_or(0);
                    out.push((rel, meta.len(), mtime_nanos));
                }
            }
        }
    }

    let mut items = Vec::new();
    walk(root, root, 0, &mut items);
    items.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = DefaultHasher::new();
    items.len().hash(&mut hasher);
    for (rel, len, mtime) in items {
        rel.hash(&mut hasher);
        len.hash(&mut hasher);
        mtime.hash(&mut hasher);
    }
    hasher.finish()
}

