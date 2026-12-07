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
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ibis_formats::Kind;
use ibis_office_shell::editor::BaseEditor;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use ibis_office_shell::folder_context::{ContentSearchHit, Folder};
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use ibis_office_shell::git_workspace::{GitSnapshot, inspect_git_snapshot};
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use ibis_office_shell::open_guard::same_file as same_workspace_file;
use ibis_office_shell::window_editors::{WindowSetup, WorkspaceEditorHost};

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod web_platform;
mod compare_panel;
mod left_sidebar;
mod right_sidebar;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
use web_platform::{ContentSearchHit, Folder, GitSnapshot, SlideEditorWebExt as _, inspect_git_snapshot, same_workspace_file};

use sorane_github::{
    DeviceCodeResponse, DeviceTokenPoll, GITHUB_APP_INSTALL_URL, GitHubRepo, RepoCatalog,
};

use crate::actions::*;
use crate::github::{self, GitHubSession};
use crate::local_graph::{LinkDirection, compute_local_graph_layout};
use crate::model::*;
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
const RIBBON_WIDTH: f32 = 40.0;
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
    #[cfg(not(target_family = "wasm"))]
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
    pub(crate) git_snapshot: Option<GitSnapshot>,
    pub(crate) vault_filter: Entity<InputState>,
    _vault_filter_sub: Subscription,
    collapsed_dirs: BTreeSet<String>,
    selected_tag: Option<String>,
    cached_search_query: String,
    cached_search_hits: Vec<ContentSearchHit>,
    vault_status: Option<SharedString>,
    pub(crate) form_assist: crate::form_assist::FormAssistState,
    pub(crate) compare: crate::compare::CompareState,
    pub(crate) base_view: crate::base_view::BaseViewUiState,
    _base_search_sub: Subscription,

    // Quick Switcher / Command Palette overlay (`Cmd/Ctrl+O` / `Cmd/Ctrl+P`)
    pub(crate) quick_switcher: Option<QuickSwitcherState>,

    // GitHub App Vault integration (Device Flow + GIT_ASKPASS sync)
    github_session: Option<GitHubSession>,
    github_catalog: Option<RepoCatalog>,
    github_device_flow: Option<DeviceCodeResponse>,
    github_busy: bool,
    github_status: Option<(String, bool)>,
    github_auth_generation: u64,

    // Last OS window title applied
    last_window_title: String,
    last_active_document: Option<gpui_kit::EntityId>,
}

impl SoraneWorkspace {
    pub fn new(setup: WindowSetup, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial_editor = cx.new(|cx| {
            let mut editor = BaseEditor::new(ibis_doc_model::Presentation::new(), window, cx);
            setup(&mut editor, window, cx);
            let policy = Self::policy_for_editor(&editor, None, None);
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

        let vault_filter = cx.new(|cx| InputState::new(window, cx).placeholder("フィルタ / 検索…"));
        let vault_filter_sub = cx.subscribe(&vault_filter, |this, ed, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                if this.left_panel == LeftPanelKind::Search {
                    let query = ed.read(cx).value().trim().to_owned();
                    this.refresh_content_search(&query);
                }
                cx.notify();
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
            #[cfg(not(target_family = "wasm"))]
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
            git_snapshot: None,
            vault_filter,
            _vault_filter_sub: vault_filter_sub,
            collapsed_dirs: BTreeSet::new(),
            selected_tag: None,
            cached_search_query: String::new(),
            cached_search_hits: Vec::new(),
            vault_status: None,
            form_assist: crate::form_assist::FormAssistState::new(window, cx),
            compare: crate::compare::CompareState::default(),
            base_view,
            _base_search_sub: base_search_sub,
            quick_switcher: None,
            github_session: saved_github_session,
            github_catalog: None,
            github_device_flow: None,
            github_busy: false,
            github_status: None,
            github_auth_generation: 0,
            last_window_title: String::new(),
            last_active_document: None,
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

    fn policy_for_editor(
        editor: &BaseEditor,
        toolbar_override: Option<bool>,
        right_sidebar_override: Option<bool>,
    ) -> ibis_office_shell::window_editors::EmbeddedChromePolicy {
        let path = editor.file_path();
        let file_name = editor.file_name.as_deref();
        let kind = editor.format.kind();
        let read_only = editor.read_only || editor.is_read_only();
        let mut policy = chrome_policy_for(
            path.as_deref(),
            file_name,
            kind,
            read_only,
            toolbar_override,
            right_sidebar_override,
        );
        if !editor.has_document {
            policy.show_title_row = false;
            policy.show_menu_bar = false;
            policy.show_toolbar = false;
        }
        if editor.has_git_workspace() {
            policy.show_left_pane = true;
        }
        if editor.is_ai_assistant_open() {
            policy.show_right_sidebar = true;
        }
        policy
    }

    fn editor_metadata(editor: &Entity<BaseEditor>, cx: &App) -> (Option<PathBuf>, String, Kind, bool) {
        let e = editor.read(cx);
        let path = e.file_path();
        let kind = e.format.kind();
        let is_law = e.is_law_document();
        let title = if !e.has_document {
            if e.is_start_history_mode() {
                "履歴".to_owned()
            } else {
                "AI チャット".to_owned()
            }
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

    #[cfg(not(target_family = "wasm"))]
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
        if renamed_any {
            self.refresh_vault_folder(window, cx);
            self.save_workspace_session(cx);
        }
    }

    fn sync_tab_metadata_and_chrome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        self.maybe_auto_rename_pending_tabs(window, cx);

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

    pub(crate) fn open_ai_assistant_for_active_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.active_editor(cx) else {
            return;
        };
        let vault = self.vault.clone();
        let currently_open = editor.read(cx).is_ai_assistant_open();
        if currently_open {
            editor.update(cx, |e, cx| e.close_ai_assistant_panel(cx));
            if let Some(tab) = self.pane_mut(self.active_pane).and_then(|p| p.active_mut()) {
                tab.right_sidebar_override = None;
            }
        } else {
            if let Some(tab) = self.pane_mut(self.active_pane).and_then(|p| p.active_mut()) {
                tab.right_sidebar_override = Some(true);
            }
            editor.update(cx, |e, cx| {
                e.attach_vault_folder(vault, window, cx);
                e.open_ai_assistant_panel(window, cx);
            });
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
        let currently_shown = {
            let e = editor.read(cx);
            e.embedded_chrome.is_none_or(|p| p.show_right_sidebar) && e.sidebar_open
        };
        let next = !currently_shown;
        if let Some(tab) = self.pane_mut(self.active_pane).and_then(|p| p.active_mut()) {
            tab.right_sidebar_override = Some(next);
        }
        editor.update(cx, |e, cx| {
            e.sidebar_open = next;
            cx.notify();
        });
        cx.notify();
    }

    pub(crate) fn toggle_outline_panel(&mut self, cx: &mut Context<Self>) {
        if self.right_sidebar_open && self.right_panel == RightPanelKind::Outline {
            self.right_sidebar_open = false;
        } else {
            self.right_sidebar_open = true;
            self.right_panel = RightPanelKind::Outline;
        }
        cx.notify();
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
        let vault = self.vault.clone();
        let editor = cx.new(|cx| {
            let mut e = BaseEditor::new(ibis_doc_model::Presentation::new(), window, cx);
            if let Some(path) = path {
                #[cfg(not(target_family = "wasm"))]
                e.open_restored_path(path, None, window, cx);
                #[cfg(target_family = "wasm")]
                e.open_path(path, None, window, cx);
            }
            e.attach_vault_folder(vault, window, cx);
            e.embedded_chrome = Some(Self::policy_for_editor(
                &e,
                toolbar_override,
                right_sidebar_override,
            ));
            e
        });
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
        self.enforce_tab_budget(cx);
        self.focus_active_editor(window, cx);
        cx.notify();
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
                if let Some(content) = vault.content_for(&rel) {
                    let bytes = content.as_bytes().to_vec();
                    ibis_office_shell::web::notify_github_file_opened(&rel, &file_name);
                    self.open_web_bytes_tab_with_path(Some(path), file_name, bytes, window, cx);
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
                    if let Ok((_fetched_name, bytes)) = ibis_office_shell::web::fetch_url(&url).await {
                        if let Ok(text) = std::str::from_utf8(&bytes) {
                            let text_owned = text.to_string();
                            let _ = this.update_in(cx, |ws, _, cx| {
                                ws.hydrate_web_vault_file(rel_clone.clone(), text_owned, cx);
                            });
                        }
                        ibis_office_shell::web::notify_github_file_opened(&rel_clone, &file_name);
                        let _ = this.update_in(cx, |ws, window, cx| {
                            ws.open_web_bytes_tab_with_path(
                                Some(path_clone),
                                file_name,
                                bytes,
                                window,
                                cx,
                            );
                        });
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
            let vault = self.vault.clone();
            editor.update(cx, |e, cx| {
                open(e, path.clone(), window, cx);
                e.attach_vault_folder(vault, window, cx);
                e.embedded_chrome = Some(Self::policy_for_editor(e, None, None));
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
        let tab_id = self.alloc_tab_id();
        let seq = self.next_seq();
        let path_for_open = path.clone();
        let vault = self.vault.clone();
        let editor = cx.new(|cx| {
            let mut e = BaseEditor::new(ibis_doc_model::Presentation::new(), window, cx);
            open(&mut e, path_for_open, window, cx);
            e.attach_vault_folder(vault, window, cx);
            e.embedded_chrome = Some(Self::policy_for_editor(&e, None, None));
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
            if !record.path.is_file() {
                continue;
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
        if !full_path.exists() {
            if let Some(parent) = full_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let stem = full_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(rel_label);
            if let Err(err) = std::fs::write(&full_path, format!("# {stem}\n\n")) {
                self.vault_status = Some(format!("ノートを作成できません: {err}").into());
                cx.notify();
                return;
            }
            self.refresh_vault_folder(window, cx);
        }
        if open_in_split {
            self.open_path_in_split_pane(full_path, window, cx);
        } else {
            self.open_path_in_active_pane(full_path, window, cx);
        }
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
        }
    }

    pub(crate) fn save_workspace_session(&self, cx: &App) -> bool {
        let snap = self.snapshot_session(cx);
        if snap.vault_root.is_none() && snap.panes.is_empty() {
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

        if let Some(root) = session.vault_root {
            if let Ok(folder) = Folder::scan_dir(&root) {
                self.vault = Some(Arc::new(folder));
                self.sync_vault_to_all_editors(window, cx);
                self.refresh_git_snapshot(window, cx);
            }
        }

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
        let seq = self.next_seq();
        let vault = self.vault.clone();
        let editor = cx.new(|cx| {
            let mut e = BaseEditor::new(ibis_doc_model::Presentation::new(), window, cx);
            if let Some(k) = kind {
                e.new_file(k, window, cx);
            }
            e.attach_vault_folder(vault, window, cx);
            e.embedded_chrome = Some(Self::policy_for_editor(&e, None, None));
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
        let tab_id = self.alloc_tab_id();
        let seq = self.next_seq();
        let vault = self.vault.clone();
        let editor = cx.new(|cx| {
            let mut e = BaseEditor::new(ibis_doc_model::Presentation::new(), window, cx);
            setup(&mut e, window, cx);
            e.attach_vault_folder(vault, window, cx);
            e.embedded_chrome = Some(Self::policy_for_editor(&e, None, None));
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
    pub fn set_web_vault_tree(
        &mut self,
        label: String,
        files: Vec<String>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = PathBuf::from(format!("sorane-web://{label}"));
        let existing_contents = self
            .vault
            .as_ref()
            .map(|v| v.cached_contents().clone())
            .unwrap_or_default();
        self.vault = Some(Arc::new(Folder::from_web_files(
            root,
            label,
            files,
            existing_contents,
        )));
        self.collapsed_dirs.clear();
        self.selected_tag = None;
        self.cached_search_hits.clear();
        self.cached_search_query.clear();
        self.left_sidebar_open = true;
        self.left_panel = LeftPanelKind::Vault;
        self.save_workspace_session(cx);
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
    pub fn open_web_bytes_tab(
        &mut self,
        name: String,
        data: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let virtual_path = self.vault.as_ref().and_then(|v| {
            v.relative_path_for(Path::new(&name))
                .map(|rel| v.root().join(rel))
        });
        self.open_web_bytes_tab_with_path(virtual_path, name, data, window, cx);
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
        if let Some(ref vp) = virtual_path
            && self.activate_editor_by_path(vp, window, cx)
        {
            return;
        }
        let ifc = crate::web_ifc::IfcTab::for_file(&name, &data);
        let active_is_ifc = self
            .pane(self.active_pane)
            .and_then(|pane| pane.active())
            .is_some_and(|tab| self.ifc_tabs.contains_key(&tab.id));
        let reuse_active = !active_is_ifc
            && self
                .active_editor(cx)
                .is_some_and(|ed| !ed.read(cx).has_document);
        let editor = if reuse_active {
            let Some(ed) = self.active_editor(cx) else {
                return;
            };
            ed.update(cx, |e, cx| {
                e.open_web_bytes(name.clone(), data, false, window, cx);
                e.embedded_chrome = Some(Self::policy_for_editor(e, None, None));
            });
            ed
        } else {
            let tab_id = self.alloc_tab_id();
            let seq = self.next_seq();
            let editor = cx.new(|cx| {
                let mut e = BaseEditor::new(ibis_doc_model::Presentation::new(), window, cx);
                e.open_web_bytes(name.clone(), data, false, window, cx);
                e.embedded_chrome = Some(Self::policy_for_editor(&e, None, None));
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
            if let Some(pane) = self.pane_mut(self.active_pane) {
                pane.tabs.push(tab);
                pane.active_tab = pane.tabs.len() - 1;
            }
            editor
        };
        let (path, title, resolved_kind, is_law) = Self::editor_metadata(&editor, cx);
        if let Some(pane) = self.pane_mut(self.active_pane)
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
        self.enforce_tab_budget(cx);
        self.focus_active_editor(window, cx);
        self.save_workspace_session(cx);
        cx.notify();
    }

    pub(crate) fn new_markdown_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stem = crate::session::current_note_timestamp_stem();
        #[cfg(target_family = "wasm")]
        {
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
            let note_path = crate::session::next_numbered_markdown_path(vault.root(), &stem);
            if std::fs::write(&note_path, "# \n\n").is_ok() {
                self.refresh_vault_folder(window, cx);
                self.open_path_in_active_pane(note_path.clone(), window, cx);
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
            e.embedded_chrome = Some(Self::policy_for_editor(&e, None, None));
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
                    let index_path = new_root.join("index.md");
                    if index_path.is_file()
                        && ws
                            .active_editor(cx)
                            .is_some_and(|e| e.read(cx).replaceable_by_open())
                    {
                        ws.open_path_in_active_pane(index_path, window, cx);
                    }
                    ws.save_workspace_session(cx);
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
                if let Ok(Some((name, bytes))) = ibis_office_shell::web::pick_file().await {
                    let _ = this.update_in(cx, |ws, window, cx| {
                        ws.open_web_bytes_tab(name, bytes, window, cx);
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
                extensions: Vec::new(),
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

    pub(crate) fn start_github_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_family = "wasm")]
        {
            let _ = (window, cx);
            ibis_office_shell::web::trigger_start_action("github-vault");
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        {
        if self.github_busy {
            return;
        }
        self.github_auth_generation = self.github_auth_generation.wrapping_add(1);
        let auth_gen = self.github_auth_generation;
        self.github_busy = true;
        self.github_status = Some(("GitHub 認証コードを取得しています…".to_string(), false));
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let flow_res = cx
                .background_executor()
                .spawn(async move { github::start_device_flow() })
                .await;
            let flow = match flow_res {
                Ok(f) => f,
                Err(err) => {
                    let _ = this.update_in(cx, |ws, _, cx| {
                        ws.github_busy = false;
                        ws.github_status = Some((err, true));
                        cx.notify();
                    });
                    return;
                }
            };

            let verify_url = flow.verification_uri.clone();
            let device_code = flow.device_code.clone();
            let mut interval_secs = flow.interval.max(5);
            let deadline = std::time::Instant::now()
                + std::time::Duration::from_secs(flow.expires_in.min(900));

            let _ = this.update_in(cx, |ws, _, cx| {
                if ws.github_auth_generation != auth_gen {
                    return;
                }
                ws.github_device_flow = Some(flow);
                ws.github_busy = false;
                ws.github_status = Some((
                    "ブラウザでコードを入力して認証を完了してください。".to_string(),
                    false,
                ));
                ibis_office_shell::external::open_url(&verify_url, cx);
                cx.notify();
            });

            loop {
                if std::time::Instant::now() >= deadline {
                    let _ = this.update_in(cx, |ws, _, cx| {
                        if ws.github_auth_generation == auth_gen {
                            ws.github_device_flow = None;
                            ws.github_status = Some((
                                "認証コードの有効期限が切れました。もう一度お試しください。".to_string(),
                                true,
                            ));
                            cx.notify();
                        }
                    });
                    return;
                }

                let code_clone = device_code.clone();
                let wait = std::time::Duration::from_secs(interval_secs);
                let poll_res = cx
                    .background_executor()
                    .spawn(async move {
                        std::thread::sleep(wait);
                        github::poll_device_token(&code_clone)
                    })
                    .await;

                let still_active = this
                    .update_in(cx, |ws, _, _| ws.github_auth_generation == auth_gen)
                    .unwrap_or(false);
                if !still_active {
                    return;
                }

                match poll_res {
                    Ok(DeviceTokenPoll::Pending) => continue,
                    Ok(DeviceTokenPoll::SlowDown) => {
                        interval_secs = (interval_secs + 5).min(30);
                        continue;
                    }
                    Ok(DeviceTokenPoll::Authorized { access_token }) => {
                        let finish_res = cx
                            .background_executor()
                            .spawn(async move {
                                let user = github::fetch_user(&access_token)?;
                                let session = GitHubSession {
                                    access_token: access_token.clone(),
                                    login: user.login.clone(),
                                    name: user.name.clone(),
                                };
                                github::save_session(&session)?;
                                let catalog =
                                    github::fetch_repo_catalog(&access_token, &user.login)?;
                                Ok::<_, String>((session, catalog))
                            })
                            .await;

                        let _ = this.update_in(cx, |ws, _, cx| {
                            if ws.github_auth_generation != auth_gen {
                                return;
                            }
                            ws.github_device_flow = None;
                            match finish_res {
                                Ok((session, catalog)) => {
                                    ws.github_status = Some((
                                        format!("@{} でログインしました。", session.login),
                                        false,
                                    ));
                                    ws.github_session = Some(session);
                                    ws.github_catalog = Some(catalog);
                                }
                                Err(err) => {
                                    ws.github_status = Some((err, true));
                                }
                            }
                            cx.notify();
                        });
                        return;
                    }
                    Ok(DeviceTokenPoll::Expired) => {
                        let _ = this.update_in(cx, |ws, _, cx| {
                            ws.github_device_flow = None;
                            ws.github_status = Some((
                                "認証コードの有効期限が切れました。".to_string(),
                                true,
                            ));
                            cx.notify();
                        });
                        return;
                    }
                    Ok(DeviceTokenPoll::AccessDenied) => {
                        let _ = this.update_in(cx, |ws, _, cx| {
                            ws.github_device_flow = None;
                            ws.github_status = Some(("認証がキャンセルされました。".to_string(), true));
                            cx.notify();
                        });
                        return;
                    }
                    Ok(DeviceTokenPoll::Error(err)) | Err(err) => {
                        let _ = this.update_in(cx, |ws, _, cx| {
                            ws.github_device_flow = None;
                            ws.github_status = Some((err, true));
                            cx.notify();
                        });
                        return;
                    }
                }
            }
        })
        .detach();
        }
    }

    pub(crate) fn cancel_github_login(&mut self, cx: &mut Context<Self>) {
        self.github_auth_generation = self.github_auth_generation.wrapping_add(1);
        self.github_device_flow = None;
        self.github_busy = false;
        self.github_status = None;
        cx.notify();
    }

    pub(crate) fn logout_github(&mut self, cx: &mut Context<Self>) {
        self.github_auth_generation = self.github_auth_generation.wrapping_add(1);
        github::clear_session();
        self.github_session = None;
        self.github_catalog = None;
        self.github_device_flow = None;
        self.github_busy = false;
        self.github_status = None;
        cx.notify();
    }

    pub(crate) fn refresh_github_catalog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.github_session.clone() else {
            return;
        };
        self.github_busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    github::fetch_repo_catalog(&session.access_token, &session.login)
                })
                .await;
            let _ = this.update_in(cx, |ws, _, cx| {
                ws.github_busy = false;
                match res {
                    Ok(catalog) => {
                        ws.github_catalog = Some(catalog);
                    }
                    Err(err) => {
                        ws.github_status = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn create_github_soranedocs_repo(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.github_session.clone() else {
            return;
        };
        self.github_busy = true;
        self.github_status = Some((
            format!("Private リポジトリ {}/soraneDocs を作成しています…", session.login),
            false,
        ));
        cx.notify();

        let help_locale = current_help_locale();
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let repo = github::create_private_vault_repo_with_locale(
                        &session.access_token,
                        &session.login,
                        sorane_github::DEFAULT_VAULT_REPO_NAME,
                        help_locale,
                    )?;
                    let target = github::default_clone_target(&repo.repo);
                    let cloned =
                        github::clone_or_open_repo(&session.access_token, &repo, &target)?;
                    let catalog =
                        github::fetch_repo_catalog(&session.access_token, &session.login).ok();
                    Ok::<_, String>((cloned, catalog))
                })
                .await;

            let _ = this.update_in(cx, |ws, window, cx| {
                ws.github_busy = false;
                match res {
                    Ok((path, catalog)) => {
                        if let Some(c) = catalog {
                            ws.github_catalog = Some(c);
                        }
                        ws.github_status = Some((
                            format!("{} を開きました。", path.display()),
                            false,
                        ));
                        ws.open_vault_path(path, window, cx);
                    }
                    Err(err) => {
                        ws.github_status = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn connect_github_repo(
        &mut self,
        repo: GitHubRepo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.github_session.clone() else {
            return;
        };
        let target = github::default_clone_target(&repo.repo);
        self.github_busy = true;
        self.github_status = Some((
            format!("{} を {} へ同期しています…", repo.full_name, target.display()),
            false,
        ));
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    github::clone_or_open_repo(&session.access_token, &repo, &target)
                })
                .await;
            let _ = this.update_in(cx, |ws, window, cx| {
                ws.github_busy = false;
                match res {
                    Ok(path) => {
                        ws.github_status = Some((
                            format!("{} を開きました。", path.display()),
                            false,
                        ));
                        ws.open_vault_path(path, window, cx);
                    }
                    Err(err) => {
                        ws.github_status = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn github_pull_current_vault(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(session), Some(root)) = (
            self.github_session.clone(),
            self.vault.as_ref().map(|v| v.root().to_path_buf()),
        ) else {
            return;
        };
        self.github_busy = true;
        self.github_status = Some(("GitHub から Pull しています…".to_string(), false));
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { github::git_pull(&session.access_token, &root) })
                .await;
            let _ = this.update_in(cx, |ws, window, cx| {
                ws.github_busy = false;
                match res {
                    Ok(msg) => {
                        let summary = if msg.is_empty() {
                            "最新の状態です。".to_string()
                        } else {
                            msg
                        };
                        ws.github_status = Some((summary, false));
                        ws.refresh_vault_folder(window, cx);
                        ws.refresh_git_snapshot(window, cx);
                    }
                    Err(err) => {
                        ws.github_status = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn github_push_current_vault(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(session), Some(root)) = (
            self.github_session.clone(),
            self.vault.as_ref().map(|v| v.root().to_path_buf()),
        ) else {
            return;
        };
        self.github_busy = true;
        self.github_status = Some(("変更をコミットして GitHub へ Push しています…".to_string(), false));
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    github::git_commit_and_push(
                        &session.access_token,
                        &root,
                        &session.login,
                        "Update documents via soraneDocs Desktop",
                    )
                })
                .await;
            let _ = this.update_in(cx, |ws, window, cx| {
                ws.github_busy = false;
                match res {
                    Ok(msg) => {
                        ws.github_status = Some((msg, false));
                        ws.refresh_git_snapshot(window, cx);
                    }
                    Err(err) => {
                        ws.github_status = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn sync_help_to_active_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(root) = self.vault.as_ref().map(|v| v.root().to_path_buf()) else {
                self.vault_status = Some("Vault が開かれていません。".into());
                cx.notify();
                return;
            };
            let locale = current_help_locale();
            let files = sorane_github::help_files(locale);
            for help in &files {
                let target = root.join(help.path);
                if let Some(parent) = target.parent()
                    && let Err(err) = std::fs::create_dir_all(parent)
                {
                    self.vault_status = Some(format!("help フォルダを作成できませんでした: {err}").into());
                    cx.notify();
                    return;
                }
                if let Err(err) = std::fs::write(&target, help.content) {
                    self.vault_status = Some(format!("{} の書き込みに失敗しました: {err}", help.path).into());
                    cx.notify();
                    return;
                }
            }
            self.vault_status = Some(
                format!("最新ヘルプ（{} ファイル）を help/ に転記しました。", files.len()).into(),
            );
            self.refresh_vault_folder(window, cx);
            let help_index = root.join("help/index.md");
            if help_index.is_file() {
                self.open_path_in_active_pane(help_index, window, cx);
            }
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = window;
            self.vault_status = Some("Web 版は GitHub リポジトリ設定画面から「最新ヘルプを転記・更新」を実行してください。".into());
            cx.notify();
        }
    }

    pub(crate) fn refresh_vault_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.vault.as_ref().map(|v| v.root().to_path_buf()) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let scanned = cx
                .background_executor()
                .spawn(async move { Folder::scan_dir(&root) })
                .await;
            let _ = this.update_in(cx, |ws, window, cx| {
                if let Ok(folder) = scanned {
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
    pub fn window_should_close(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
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

    fn render_activity_ribbon(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let top_pad = if cfg!(target_os = "macos") { px(32.) } else { px(8.) };
        let ai_active = self
            .active_editor(cx)
            .is_some_and(|e| e.read(cx).is_ai_assistant_open());

        let ribbon_btn = |id: &'static str, label: &'static str, tip: &'static str, active: bool| {
            div()
                .id(id)
                .w(px(30.))
                .h(px(30.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(14.))
                .when(active, |d| {
                    d.bg(theme.accent)
                        .text_color(theme.accent_foreground)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!active, |d| {
                    d.text_color(theme.muted_foreground)
                        .hover(|h| h.bg(theme.secondary).text_color(theme.foreground))
                })
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx))
                .child(label)
        };

        v_flex()
            .id("sorane-activity-ribbon")
            .w(px(RIBBON_WIDTH))
            .flex_shrink_0()
            .h_full()
            .pt(top_pad)
            .pb_2()
            .items_center()
            .justify_between()
            .bg(theme.title_bar)
            .border_r_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .gap(px(6.))
                    .items_center()
                    .child(
                        ribbon_btn(
                            "ribbon-vault",
                            "📁",
                            "Vault ファイルツリー (⌘B)",
                            self.left_sidebar_open && self.left_panel == LeftPanelKind::Vault,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.vault.is_none() {
                                this.pick_vault_folder(window, cx);
                            } else if this.left_sidebar_open && this.left_panel == LeftPanelKind::Vault {
                                this.left_sidebar_open = false;
                            } else {
                                this.left_sidebar_open = true;
                                this.left_panel = LeftPanelKind::Vault;
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        ribbon_btn(
                            "ribbon-search",
                            "🔍",
                            "Vault 全文検索",
                            self.left_sidebar_open && self.left_panel == LeftPanelKind::Search,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.left_sidebar_open && this.left_panel == LeftPanelKind::Search {
                                this.left_sidebar_open = false;
                            } else {
                                this.left_sidebar_open = true;
                                this.left_panel = LeftPanelKind::Search;
                                this.vault_filter.update(cx, |s, cx| s.focus(window, cx));
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        ribbon_btn(
                            "ribbon-tags",
                            "#",
                            "タグブラウザ",
                            self.left_sidebar_open && self.left_panel == LeftPanelKind::Tags,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.left_sidebar_open && this.left_panel == LeftPanelKind::Tags {
                                this.left_sidebar_open = false;
                            } else {
                                this.left_sidebar_open = true;
                                this.left_panel = LeftPanelKind::Tags;
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        ribbon_btn(
                            "ribbon-git",
                            "🌿",
                            "Git 変更・履歴",
                            self.left_sidebar_open && self.left_panel == LeftPanelKind::Git,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.left_sidebar_open && this.left_panel == LeftPanelKind::Git {
                                this.left_sidebar_open = false;
                            } else {
                                this.left_sidebar_open = true;
                                this.left_panel = LeftPanelKind::Git;
                                this.refresh_git_snapshot(window, cx);
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        ribbon_btn(
                            "ribbon-base-view",
                            "📊",
                            "Live Base View (PDF / MD / XLSX / CSV 横断一覧)",
                            self.base_view.open,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.vault.is_none() {
                                this.pick_vault_folder(window, cx);
                            }
                            this.base_view.open = !this.base_view.open;
                            cx.notify();
                        })),
                    )
                    .child(
                        ribbon_btn(
                            "ribbon-quick-switcher",
                            "⌘",
                            "クイックスイッチャー (⌘O)",
                            self.quick_switcher.is_some(),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_quick_switcher(window, cx);
                        })),
                    )
                    .child(
                        ribbon_btn(
                            "ribbon-split",
                            "◫",
                            "左右ペイン分割 (⌘\\)",
                            self.layout.is_split(),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_split_pane(window, cx);
                        })),
                    )
                    .child(
                        ribbon_btn(
                            "ribbon-new-md",
                            "✎",
                            "新規 Markdown ノート (⌥⌘N)",
                            false,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.new_markdown_note(window, cx);
                        })),
                    )
                    .child(
                        ribbon_btn(
                            "ribbon-daily-note",
                            "📅",
                            "デイリーノートを開く",
                            false,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_daily_note(window, cx);
                        })),
                    )
                    .child(
                        ribbon_btn(
                            "ribbon-command-palette",
                            "⚡",
                            "コマンドパレット (⌘P)",
                            false,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_command_palette(window, cx);
                        })),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(6.))
                    .items_center()
                    .child(
                        ribbon_btn(
                            "ribbon-open-folder",
                            "📂",
                            "フォルダ（Vault）を開く (⇧⌘O)",
                            false,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.pick_vault_folder(window, cx);
                        })),
                    )
                    .child(
                        ribbon_btn(
                            "ribbon-outline",
                            "☰",
                            "アウトライン (⇧⌘U)",
                            self.right_sidebar_open && self.right_panel == RightPanelKind::Outline,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_outline_panel(cx);
                        })),
                    )
                    .child(
                        ribbon_btn(
                            "ribbon-backlinks",
                            "⇄",
                            "リンク: 被リンク・発リンク (⇧⌘B)",
                            self.right_sidebar_open && self.right_panel == RightPanelKind::Backlinks,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.right_sidebar_open && this.right_panel == RightPanelKind::Backlinks {
                                this.right_sidebar_open = false;
                            } else {
                                this.right_sidebar_open = true;
                                this.right_panel = RightPanelKind::Backlinks;
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        ribbon_btn(
                            "ribbon-graph",
                            "◎",
                            "ローカルリンクグラフ",
                            self.right_sidebar_open && self.right_panel == RightPanelKind::Graph,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.right_sidebar_open && this.right_panel == RightPanelKind::Graph {
                                this.right_sidebar_open = false;
                            } else {
                                this.right_sidebar_open = true;
                                this.right_panel = RightPanelKind::Graph;
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        ribbon_btn(
                            "ribbon-form-assist",
                            "📝",
                            "フォーム入力支援 (Form Assist)",
                            self.right_sidebar_open
                                && self.right_panel == RightPanelKind::FormAssist,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.right_sidebar_open
                                && this.right_panel == RightPanelKind::FormAssist
                            {
                                this.right_sidebar_open = false;
                            } else {
                                this.right_sidebar_open = true;
                                this.right_panel = RightPanelKind::FormAssist;
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        ribbon_btn(
                            "ribbon-ai",
                            "✨",
                            "AI アシスタント (⇧⌘L)",
                            ai_active,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_ai_assistant_for_active_pane(window, cx);
                        })),
                    ),
            )
    }

    fn render_pane(&self, pane_id: PaneId, cx: &mut Context<Self>) -> AnyElement {
        let Some(pane) = self.pane(pane_id) else {
            return div().into_any_element();
        };
        let theme = cx.theme().clone();
        let is_active_pane = self.active_pane == pane_id;

        let can_back = pane.can_go_back();
        let can_forward = pane.can_go_forward();

        let mut tab_strip = h_flex()
            .id(SharedString::from(format!("pane-tabs-{}", pane_id.0)))
            .h(px(34.))
            .flex_shrink_0()
            .px_2()
            .gap(px(3.))
            .items_center()
            .bg(theme.title_bar)
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .id(SharedString::from(format!("pane-back-{}", pane_id.0)))
                    .px(px(4.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .text_xs()
                    .when(can_back, |d| {
                        d.cursor_pointer()
                            .text_color(theme.foreground)
                            .hover(|h| h.bg(theme.secondary))
                    })
                    .when(!can_back, |d| d.text_color(theme.muted_foreground.opacity(0.4)))
                    .child("←")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.navigate_pane_back(pane_id, window, cx);
                    })),
            )
            .child(
                div()
                    .id(SharedString::from(format!("pane-fwd-{}", pane_id.0)))
                    .px(px(4.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .text_xs()
                    .when(can_forward, |d| {
                        d.cursor_pointer()
                            .text_color(theme.foreground)
                            .hover(|h| h.bg(theme.secondary))
                    })
                    .when(!can_forward, |d| d.text_color(theme.muted_foreground.opacity(0.4)))
                    .child("→")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.navigate_pane_forward(pane_id, window, cx);
                    })),
            );

        for (idx, tab) in pane.tabs.iter().enumerate() {
            let is_active_tab = idx == pane.active_tab;
            let is_pinned = tab.pinned;
            let dirty = tab
                .state
                .resident()
                .is_some_and(|e| e.read(cx).is_dirty());
            let badge = tab.display_badge();
            #[cfg(target_family = "wasm")]
            let badge = if self.ifc_tabs.contains_key(&tab.id) { "IFC" } else { badge };
            let title = if dirty {
                format!("{} ●", tab.title)
            } else {
                tab.title.clone()
            };
            tab_strip = tab_strip.child(
                h_flex()
                    .id(SharedString::from(format!("tab-{}-{}", pane_id.0, tab.id.0)))
                    .h(px(26.))
                    .max_w(px(210.))
                    .px_2()
                    .gap(px(6.))
                    .items_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(is_active_tab, |t| {
                        t.bg(theme.background)
                            .border_1()
                            .border_color(if is_active_pane { theme.accent } else { theme.border })
                            .text_color(theme.foreground)
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(!is_active_tab, |t| {
                        t.text_color(theme.muted_foreground)
                            .hover(|h| h.bg(theme.secondary).text_color(theme.foreground))
                    })
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.muted_foreground)
                            .child(badge),
                    )
                    .child(div().flex_1().min_w_0().text_xs().truncate().child(title))
                    .child(if is_pinned {
                        div()
                            .id(SharedString::from(format!("tab-unpin-{}-{}", pane_id.0, tab.id.0)))
                            .px(px(3.))
                            .rounded(px(3.))
                            .text_size(px(10.))
                            .text_color(theme.accent)
                            .hover(|h| h.bg(theme.muted))
                            .child("📌")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_pin_tab(pane_id, idx, cx);
                            }))
                    } else {
                        div()
                            .id(SharedString::from(format!("tab-close-{}-{}", pane_id.0, tab.id.0)))
                            .px(px(3.))
                            .rounded(px(3.))
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .hover(|h| h.bg(theme.muted).text_color(theme.foreground))
                            .child("×")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(pane_id, idx, window, cx);
                            }))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.activate_tab(pane_id, idx, window, cx);
                    })),
            );
        }

        // Toolbar toggle button (lets users summon/hide Office toolbar on any tab on demand)
        let active_toolbar_shown = pane
            .active()
            .and_then(|t| t.state.resident())
            .and_then(|e| e.read(cx).embedded_chrome)
            .is_some_and(|p| p.show_toolbar);

        tab_strip = tab_strip
            .child(div().flex_1())
            .child(
                Button::new(SharedString::from(format!("pane-toolbar-toggle-{}", pane_id.0)))
                    .ghost()
                    .xsmall()
                    .label(if active_toolbar_shown { "ツールバー隠す" } else { "ツールバー" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(tab) = this.pane_mut(pane_id).and_then(|p| p.active_mut()) {
                            tab.toolbar_override = Some(!active_toolbar_shown);
                        }
                        cx.notify();
                    })),
            )
            .child(
                Button::new(SharedString::from(format!("pane-add-tab-{}", pane_id.0)))
                    .ghost()
                    .xsmall()
                    .label("+")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.new_tab_in_pane(pane_id, None, window, cx);
                    })),
            );

        let editor_view: AnyElement = match pane.active().and_then(|t| t.state.resident()) {
            Some(editor) => editor.clone().into_any_element(),
            None => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("読み込み中…")
                .into_any_element(),
        };

        #[cfg(target_family = "wasm")]
        let editor_view = if self.quick_switcher.is_none()
            && let Some(ifc) = pane.active().and_then(|tab| self.ifc_tabs.get(&tab.id))
        {
            ifc.viewport()
        } else {
            editor_view
        };

        let hide_tabs = self.is_chat_launch_mode(cx);
        v_flex()
            .id(SharedString::from(format!("sorane-pane-{}", pane_id.0)))
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    if this.active_pane != pane_id {
                        this.active_pane = pane_id;
                        cx.notify();
                    }
                }),
            )
            .when(!hide_tabs, |pane_el| pane_el.child(tab_strip))
            .child(div().flex_1().min_w_0().min_h_0().w_full().child(editor_view))
            .into_any_element()
    }

    fn render_panes_area(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.layout {
            SplitLayout::Single(pane_id) => self.render_pane(pane_id, cx),
            SplitLayout::Split {
                ratio,
                first,
                second,
                ..
            } => {
                let theme = cx.theme().clone();
                let ratio = clamp_pane_ratio(ratio);
                let dragging = self.split_drag.is_some();
                let width_cell = self.split_container_width.clone();
                let measured = width_cell.get();

                let first_wrapper = if measured > 240.0 {
                    let first_px = ((measured - DIVIDER_WIDTH) * ratio).clamp(180.0, measured - 180.0);
                    div().w(px(first_px)).flex_none()
                } else {
                    div().flex_1()
                };

                let weak = cx.entity().downgrade();
                let divider = div()
                    .id("sorane-pane-split-divider")
                    .relative()
                    .flex_none()
                    .w(px(DIVIDER_WIDTH))
                    .h_full()
                    .bg(theme.border)
                    .hover(|h| h.bg(theme.accent))
                    .cursor_col_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if event.click_count == 2 {
                                this.layout.set_ratio(DEFAULT_PANE_SPLIT_RATIO);
                                this.split_drag = None;
                                cx.notify();
                            } else if let SplitLayout::Split { ratio, .. } = this.layout {
                                this.split_drag = Some((f32::from(event.position.x), ratio));
                                cx.notify();
                            }
                        }),
                    )
                    .when(dragging, |el| {
                        let tracker = weak.clone();
                        el.child(
                            canvas(
                                |_, _, _| (),
                                move |_, _, window, _| {
                                    let moving = tracker.clone();
                                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                                        if phase == DispatchPhase::Capture {
                                            let _ = moving.update(cx, |this, cx| {
                                                if let Some((x0, r0)) = this.split_drag {
                                                    let total = this.split_container_width.get().max(360.0);
                                                    let dx = f32::from(event.position.x) - x0;
                                                    this.layout.set_ratio(r0 + dx / total);
                                                    cx.notify();
                                                }
                                            });
                                        }
                                    });
                                    let released = tracker.clone();
                                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                        if phase == DispatchPhase::Capture {
                                            let _ = released.update(cx, |this, cx| {
                                                if this.split_drag.take().is_some() {
                                                    cx.notify();
                                                }
                                            });
                                        }
                                    });
                                },
                            )
                            .absolute()
                            .size_0(),
                        )
                    });

                div()
                    .id("sorane-split-panes")
                    .relative()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .child(ibis_office_shell::editor::bounds_observer(move |bounds, _, _| {
                        width_cell.set(f32::from(bounds.size.width));
                    }))
                    .child(
                        first_wrapper
                            .min_w_0()
                            .min_h_0()
                            .h_full()
                            .overflow_hidden()
                            .child(self.render_pane(first, cx)),
                    )
                    .child(divider)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .h_full()
                            .overflow_hidden()
                            .child(self.render_pane(second, cx)),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let vault_label = self.vault.as_ref().map(|v| format!("📁 {}", v.display_name()));
        let git_label = self.git_snapshot.as_ref().map(|snap| {
            if snap.changes.is_empty() {
                format!("🌿 {}", snap.branch)
            } else {
                format!("🌿 {} · {} changes", snap.branch, snap.changes.len())
            }
        });
        let active_info = self.pane(self.active_pane).and_then(|p| p.active()).map(|t| {
            let dirty = t.state.resident().is_some_and(|e| e.read(cx).is_dirty());
            if dirty {
                format!("{} · {} (未保存)", t.display_badge(), t.title)
            } else {
                format!("{} · {}", t.display_badge(), t.title)
            }
        });
        let total_tabs: usize = self.panes.iter().map(|p| p.tabs.len()).sum();

        h_flex()
            .id("sorane-status-bar")
            .h(px(24.))
            .flex_shrink_0()
            .px_3()
            .items_center()
            .justify_between()
            .bg(theme.title_bar)
            .border_t_1()
            .border_color(theme.border)
            .text_size(px(11.))
            .text_color(theme.muted_foreground)
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .when_some(vault_label, |row, label| row.child(label))
                    .when_some(git_label, |row, label| {
                        row.child(
                            div()
                                .id("ws-status-git")
                                .cursor_pointer()
                                .px_1()
                                .rounded(px(3.))
                                .hover(|h| h.bg(theme.secondary).text_color(theme.foreground))
                                .child(label)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.left_sidebar_open = true;
                                    this.left_panel = LeftPanelKind::Git;
                                    this.refresh_git_snapshot(window, cx);
                                    cx.notify();
                                })),
                        )
                    })
                    .child(if self.layout.is_split() {
                        format!("2 ペイン · {total_tabs} タブ")
                    } else {
                        format!("{total_tabs} タブ")
                    }),
            )
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .when_some(active_info, |row, info| row.child(info))
                    .child("⌘O 開く · ⌘P コマンド · ⌘\\ 分割"),
            )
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

        let chat_launch_mode = self.is_chat_launch_mode(cx);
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
                this.right_sidebar_open = !this.right_sidebar_open;
                cx.notify();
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
                    .when(!chat_launch_mode, |row| row.child(self.render_activity_ribbon(cx)))
                    .children(self.render_left_sidebar(cx))
                    .when(self.base_view.open, |row| {
                        row.child(crate::base_view::render_live_base_view(self, cx))
                    })
                    .when(!(self.base_view.open && self.base_view.full_width), |row| {
                        row.child(self.render_panes_area(cx))
                    })
                    .children(self.render_right_sidebar(cx)),
            )
            .when(!chat_launch_mode, |root| root.child(self.render_status_bar(cx)))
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

        match vault.save_object_meta(&target_rel, Some(&status), Some(&topic), &tags, None) {
            Ok(saved_path) => {
                let name = saved_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("metadata.md")
                    .to_owned();
                self.refresh_vault_folder(window, cx);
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
        match vault.set_object_properties(target_rel, &updates, None) {
            Ok(saved_path) => {
                let name = saved_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("metadata.md")
                    .to_owned();
                self.refresh_vault_folder(window, cx);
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
        match vault.save_crosswalk_alias(canonical_key, alias_key, label) {
            Ok(saved_path) => {
                let name = saved_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("ontology-crosswalk.md")
                    .to_owned();
                self.refresh_vault_folder(window, cx);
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
        match vault.unify_entity_variants(canonical_id, canonical_label) {
            Ok(count) => {
                self.refresh_vault_folder(window, cx);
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
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if spec.title == "Vault Base" || spec.title == "Instant Base" {
                spec.title = format!("カスタムビュー {ts}");
            }
            if vault.base_views().is_empty() {
                "index.base.md".to_owned()
            } else {
                format!("view-{ts}.base.md")
            }
        };
        match vault.save_base_view(&file_name, &spec) {
            Ok(saved_path) => {
                let rel = saved_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&file_name)
                    .to_owned();
                self.refresh_vault_folder(window, cx);
                self.base_view.selected_view_path = Some(rel.clone());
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
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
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
            let _ = (bytes, window);
            self.base_view.status_message =
                Some("WASM 環境でのローカル XLSX 書き出しは今後対応予定です".to_owned());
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
        let clusters = ibis_formats::base_view::resolve_vault_entities(
            vault.base_objects(),
            vault.merged_crosswalk(),
            ibis_formats::base_view::DEFAULT_ENTITY_KEYS,
        );
        let jsonld = ibis_formats::base_view::export_ontology_jsonld(
            vault.base_objects(),
            vault.merged_crosswalk(),
            &clusters,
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
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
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
            let _ = (rendered, window);
            self.base_view.status_message =
                Some("WASM 環境でのローカル JSON-LD 書き出しは今後対応予定です".to_owned());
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
        );
        let group_by = self.base_view.group_by.as_deref();
        let rendered = if as_marp_deck {
            ibis_formats::base_view::render_base_marp_deck(
                &result,
                objects,
                crosswalk,
                None,
                group_by,
            )
        } else {
            ibis_formats::base_view::render_base_markdown_report(
                &result,
                objects,
                crosswalk,
                None,
                group_by,
            )
        };
        #[cfg(not(target_family = "wasm"))]
        {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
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
            let _ = (rendered, window);
            self.base_view.status_message =
                Some("WASM 環境でのローカルファイル書き出しは今後対応予定です".to_owned());
        }
        cx.notify();
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    pub(crate) fn run_vault_sql_query(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let sql = self.base_view.sql_input.read(cx).value().to_string();
        if let Err(err) = ibis_doc_model::query::validate_sqlite_select(&sql) {
            self.base_view.sql_result = Some(crate::base_view::VaultSqlPreview {
                error: Some(err),
                ..Default::default()
            });
            cx.notify();
            return;
        }
        let objects = vault.base_objects();
        let crosswalk = vault.merged_crosswalk();
        let clusters = ibis_formats::base_view::resolve_vault_entities(
            objects,
            crosswalk,
            ibis_formats::base_view::DEFAULT_ENTITY_KEYS,
        );
        let tables =
            ibis_formats::base_view::vault_ontology_to_qtables(objects, crosswalk, &clusters);
        match ibis_doc_model::query::sqlite_query_datasets(&tables, &sql, &[], 100, 256 * 1024) {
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
        use ibis_formats::base_view::{
            DEFAULT_ENTITY_KEYS, OntologyActionKind, evaluate_base_view, export_base_view_xlsx,
            golden_record_to_prefill_payload, render_base_markdown_report, render_base_marp_deck,
            resolve_vault_entities, synthesize_entity_record, synthesize_instant_base,
        };
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let objects = vault.base_objects();
        let crosswalk = vault.merged_crosswalk();
        let clusters = resolve_vault_entities(objects, crosswalk, DEFAULT_ENTITY_KEYS);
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
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let res: Result<(String, Vec<u8>, &'static str), String> = match action_kind {
                OntologyActionKind::GenerateMarpDeck => {
                    let eval = evaluate_base_view(&scoped, &spec, crosswalk, "");
                    let md = render_base_marp_deck(
                        &eval,
                        &scoped,
                        crosswalk,
                        Some(&golden),
                        Some("status"),
                    );
                    Ok((format!("entity-deck-{ts}.md"), md.into_bytes(), "Marp スライド"))
                }
                OntologyActionKind::GenerateMarkdownReport => {
                    let eval = evaluate_base_view(&scoped, &spec, crosswalk, "");
                    let md = render_base_markdown_report(
                        &eval,
                        &scoped,
                        crosswalk,
                        Some(&golden),
                        Some("status"),
                    );
                    Ok((
                        format!("entity-report-{ts}.md"),
                        md.into_bytes(),
                        "Markdown レポート",
                    ))
                }
                OntologyActionKind::ExportBaseXlsx => {
                    let eval = evaluate_base_view(&scoped, &spec, crosswalk, "");
                    export_base_view_xlsx(&eval, &golden.canonical_label)
                        .map(|bytes| (format!("entity-table-{ts}.xlsx"), bytes, "比較表 XLSX"))
                        .map_err(|e| e.to_string())
                }
                OntologyActionKind::BindingPrefill => {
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
            let _ = (golden, spec, action_kind, window);
            self.base_view.status_message =
                Some("WASM 環境でのローカルファイル生成は今後対応予定です".to_owned());
        }
        cx.notify();
    }

    fn is_chat_launch_mode(&self, cx: &App) -> bool {
        self.panes.len() == 1
            && self.panes[0].tabs.len() == 1
            && !self.has_any_document(cx)
            && !self.left_sidebar_open
            && !self.right_sidebar_open
            && !self.base_view.open
            && self.vault.is_none()
            && !self.panes[0].tabs[0]
                .state
                .resident()
                .is_some_and(|e| e.read(cx).is_start_history_mode())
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
}
