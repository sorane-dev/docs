// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::Root;
use gpui_kit::*;
use ibis_doc_model::ai_sheet::{parse_cell_range, resolve_sheet_slide};

use super::{Folder, FolderReference, ReferencePosition, extension, read_text};
use crate::editor::BaseEditor;
use crate::file_actions::resolve_builtin_help_link;
use crate::i18n::text;
use crate::with_format;

const MAX_HISTORY: usize = 64;

pub(crate) struct FolderPane {
    pub(crate) folder: Arc<Folder>,
    pub(crate) use_agent_instructions: bool,
    pub(crate) use_agent_memory: bool,
    history: Vec<String>,
    history_index: Option<usize>,
}

impl FolderPane {
    fn record_visit(&mut self, current: Option<String>, target: &str) {
        if let Some(cur) = current
            && self.history.is_empty()
            && cur != target
        {
            self.history.push(cur);
            self.history_index = Some(0);
        }
        if let Some(idx) = self.history_index {
            if self.history.get(idx).map(String::as_str) == Some(target) {
                return;
            }
            self.history.truncate(idx + 1);
        }
        self.history.push(target.to_owned());
        if self.history.len() > MAX_HISTORY {
            let overflow = self.history.len() - MAX_HISTORY;
            self.history.drain(0..overflow);
        }
        self.history_index = Some(self.history.len() - 1);
    }

    #[allow(dead_code)]
    fn can_go_back(&self) -> bool {
        self.history_index.is_some_and(|idx| idx > 0)
    }

    #[allow(dead_code)]
    fn can_go_forward(&self) -> bool {
        self.history_index
            .is_some_and(|idx| idx + 1 < self.history.len())
    }
}

impl BaseEditor {
    fn set_folder_pane(
        &mut self,
        folder: Arc<Folder>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.folder_pane = Some(FolderPane {
            folder,
            use_agent_instructions: false,
            use_agent_memory: false,
            history: Vec::new(),
            history_index: None,
        });
        cx.notify();
    }

    pub(crate) fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::window_editors::try_pick_folder_via_factory(cx) {
            return;
        }
        let picked = ibis_office_base::scenario_prompt::prompt_for_paths(cx, PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            extensions: Vec::new(),
            prompt: Some(text("file.open-folder")),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move { Folder::scan(&path) })
                .await;
            let _ = this.update_in(cx, |editor, window, cx| match result {
                Ok(folder) => {
                    editor.reset_ai_folder_context(cx);
                    editor.set_folder_pane(Arc::new(folder), window, cx);
                }
                Err(error) => editor.show_alert(text("folder.error"), error.into(), cx),
            });
        })
        .detach();
    }

    #[allow(dead_code)]
    fn refresh_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = &self.folder_pane else {
            return;
        };
        let previous = pane.folder.clone();
        let root = previous.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { Folder::scan(&root) })
                .await;
            let _ = this.update(cx, |editor, cx| {
                let Some(pane) = editor
                    .folder_pane
                    .as_mut()
                    .filter(|pane| Arc::ptr_eq(&pane.folder, &previous))
                else {
                    return;
                };
                match result {
                    Ok(folder) if folder.root == previous.root => {
                        pane.folder = Arc::new(folder);
                        editor.clear_assistant_skill();
                    }
                    Ok(_) => editor.show_alert(text("folder.error"), text("folder.moved"), cx),
                    Err(error) => editor.show_alert(text("folder.error"), error.into(), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn current_folder_relative(&self) -> Option<String> {
        let pane = self.folder_pane.as_ref()?;
        let file = self.file_path()?;
        let rel = file.strip_prefix(&pane.folder.root).ok()?;
        let parts = rel
            .iter()
            .map(|part| part.to_str())
            .collect::<Option<Vec<_>>>()?;
        Some(parts.join("/"))
    }

    fn can_navigate_in_place(&self) -> bool {
        if self.replaceable_by_open() {
            return true;
        }
        !self.loading && !self.is_dirty() && self.current_folder_relative().is_some()
    }

    #[allow(dead_code)]
    fn navigate_folder_history(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = {
            let Some(pane) = self.folder_pane.as_mut() else {
                return;
            };
            let Some(current) = pane.history_index else {
                return;
            };
            let next = if delta < 0 {
                current.checked_sub(delta.unsigned_abs())
            } else {
                current.checked_add(delta as usize)
            };
            let Some(next) = next.filter(|&idx| idx < pane.history.len()) else {
                return;
            };
            pane.history_index = Some(next);
            pane.history[next].clone()
        };
        self.open_folder_reference_inner(
            &FolderReference {
                path: target,
                position: None,
            },
            false,
            window,
            cx,
        );
    }

    /// Follow a Markdown link against the folder that owns the open source file,
    /// or fall back to built-in help pages for `help/...` links.
    pub fn follow_folder_link(
        &mut self,
        url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let builtin_target = resolve_builtin_help_link(url);
        let Some(pane) = &self.folder_pane else {
            if let Some(target) = builtin_target {
                self.open_builtin_help(&target, window, cx);
                return true;
            }
            return false;
        };
        let Some(file) = self.file_path() else {
            if let Some(target) = builtin_target {
                self.open_builtin_help(&target, window, cx);
                return true;
            }
            return false;
        };
        let Some(target) = pane.folder.link_from_file(&file, url) else {
            if let Some(target) = builtin_target {
                self.open_builtin_help(&target, window, cx);
                return true;
            }
            return false;
        };
        match target {
            Ok(reference) => self.open_folder_reference(&reference, window, cx),
            Err(error) => {
                if pane.folder.is_obsidian_vault {
                    match pane.folder.create_wikilink_note(&file, url) {
                        Ok(Some(created_rel)) => {
                            let root = pane.folder.root.clone();
                            if let Ok(scanned) = Folder::scan(&root)
                                && let Some(pane) = self.folder_pane.as_mut()
                            {
                                pane.folder = Arc::new(scanned);
                            }
                            self.open_folder_file(&created_rel, window, cx);
                            return true;
                        }
                        Err(create_err) => {
                            self.show_alert(text("folder.error"), create_err.into(), cx);
                            return true;
                        }
                        Ok(None) => {}
                    }
                }
                self.show_alert(text("folder.error"), error.into(), cx);
            }
        }
        true
    }

    pub(crate) fn open_folder_file(
        &mut self,
        relative: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_folder_reference(
            &FolderReference {
                path: relative.to_owned(),
                position: None,
            },
            window,
            cx,
        );
    }

    pub(crate) fn open_folder_reference(
        &mut self,
        reference: &FolderReference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_folder_reference_inner(reference, true, window, cx);
    }

    fn open_folder_reference_inner(
        &mut self,
        reference: &FolderReference,
        record_history: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = &self.folder_pane else {
            return;
        };
        let folder = pane.folder.clone();
        let path = match folder.resolve(&reference.path) {
            Ok(path) => path,
            Err(error) => {
                self.show_alert(text("folder.error"), error.into(), cx);
                return;
            }
        };
        if self.shows_path(&path) {
            self.reveal_folder_position(reference.position.as_ref(), cx);
            return;
        }
        if let Some(handle) = crate::open_guard::find_open_window(&path, Some(cx.entity_id()), cx) {
            let _ = crate::window_editors::activate_path_in_window(handle, &path, cx);
            crate::open_guard::raise(handle, cx);
            if let Some(root) = handle.downcast::<Root>() {
                let _ = root.update(cx, |root, _, cx| {
                    for editor in crate::window_editors::all_in_root(root, cx) {
                        if editor.read(cx).shows_path(&path) {
                            editor.update(cx, |editor, cx| {
                                editor.reveal_folder_position(reference.position.as_ref(), cx)
                            });
                            break;
                        }
                    }
                });
            }
            return;
        }
        let position = reference.position.clone();
        let ext = extension(&path);
        if matches!(ext.as_str(), "jsonl" | "ndjson") {
            self.open_structured_data(path, None, window, cx);
            return;
        }
        if matches!(ext.as_str(), "txt" | "yaml" | "yml") {
            self.open_folder_text(path, window, cx);
            return;
        }
        // When embedded inside an outer workspace (e.g. SoraneWorkspace), delegate link
        // navigation to the workspace so it opens cleanly in a tab rather than overwriting
        // the current editor in place or spawning an extra OS window.
        if self.embedded_chrome.is_some() {
            let target_path = path.clone();
            let target_pos = position.clone();
            let open_in_new_tab = !self.has_document;
            cx.defer(move |cx| {
                let opened = if open_in_new_tab {
                    let path_for_tab = target_path.clone();
                    crate::app::open_tab_or_window_with(cx, move |editor, window, cx| {
                        editor.open_path(path_for_tab, None, window, cx);
                    });
                    true
                } else {
                    crate::window_editors::try_open_path_via_factory(&target_path, cx)
                };
                if opened
                    && let Some(pos) = target_pos
                    && let Some(handle) =
                        crate::open_guard::find_open_window(&target_path, None, cx)
                    && let Some(root) = handle.downcast::<Root>()
                {
                    let _ = root.update(cx, |root, _, cx| {
                        for editor in crate::window_editors::all_in_root(root, cx) {
                            if editor.read(cx).shows_path(&target_path) {
                                editor.update(cx, |ed, cx| {
                                    ed.reveal_folder_position(Some(&pos), cx)
                                });
                                break;
                            }
                        }
                    });
                }
            });
            return;
        }
        let in_place = self.can_navigate_in_place();
        if in_place && record_history {
            let current = self.current_folder_relative();
            if let Some(pane) = self.folder_pane.as_mut() {
                pane.record_visit(current, &reference.path);
            }
        }
        let open =
            move |editor: &mut BaseEditor, window: &mut Window, cx: &mut Context<BaseEditor>| {
                let read_path = path.clone();
                editor.open_read_then(
                    path,
                    move || crate::read_file::read_file(&read_path),
                    None,
                    window,
                    cx,
                    move |editor, cx| editor.reveal_folder_position(position.as_ref(), cx),
                );
            };
        if in_place {
            open(self, window, cx);
        } else {
            let target_rel = reference.path.clone();
            crate::app::open_tab_or_window_with(cx, move |editor, window, cx| {
                editor.set_folder_pane(folder, window, cx);
                if let Some(pane) = editor.folder_pane.as_mut() {
                    pane.record_visit(None, &target_rel);
                }
                open(editor, window, cx);
            });
        }
    }

    fn open_folder_text(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let (content, partial) = read_text(&path)?;
                    let mut markdown = String::new();
                    if partial {
                        markdown.push_str(&format!("{}\n\n", text("folder.preview-partial")));
                    }
                    for line in content.lines() {
                        markdown.push_str("    ");
                        markdown.push_str(line);
                        markdown.push('\n');
                    }
                    ibis_formats::markdown::open_markdown(markdown.into_bytes())
                        .map_err(|err| err.to_string())
                })
                .await;
            let _ = this.update(cx, |editor, cx| match result {
                Ok(opened) => crate::app::open_tab_or_window_with(cx, move |editor, window, cx| {
                    editor.load(opened.presentation, name.into(), window, cx);
                    editor.standard_read_only = true;
                    editor.document.set_read_only(true);
                    editor.set_loaded_source(Arc::new(opened.source));
                }),
                Err(error) => editor.show_alert(text("folder.error"), error.into(), cx),
            });
        })
        .detach();
    }

    fn reveal_folder_position(
        &mut self,
        position: Option<&ReferencePosition>,
        cx: &mut Context<Self>,
    ) {
        match position {
            Some(ReferencePosition::Cells { sheet, range }) => {
                if let Some(workbook) = self.presentation().workbook.as_ref()
                    && let Ok(slide) =
                        resolve_sheet_slide(workbook, Some(sheet), self.current_slide)
                    && let Some(range) = parse_cell_range(range)
                {
                    with_format!(self, set_ai_sheet_selection(self, slide, range));
                }
            }
            Some(ReferencePosition::Slide(number)) if self.pages_are_slides() => {
                if let Some(slide) = number
                    .checked_sub(1)
                    .and_then(|index| self.presentation().slides.get(index))
                {
                    self.set_current_slide(slide.id);
                }
            }
            Some(ReferencePosition::Heading(fragment)) => {
                if let Some(id) = self
                    .presentation()
                    .flow
                    .as_deref()
                    .and_then(|doc| ibis_formats::markdown::heading_fragment(doc, fragment))
                {
                    with_format!(self, reveal_ai_paragraph(self, id, cx));
                }
            }
            Some(ReferencePosition::Paragraph(id)) => {
                with_format!(self, reveal_ai_paragraph(self, *id, cx))
            }
            _ => {}
        }
        cx.notify();
    }

    /// Attach or detach a Vault `Folder` on this embedded editor so the AI Assistant
    /// receives Vault instructions, skills, and folder tools even when the editor's
    /// own left pane is hidden by `EmbeddedChromePolicy`.
    pub fn attach_vault_folder(
        &mut self,
        folder: Option<Arc<Folder>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match folder {
            Some(folder) => {
                let already_same = self
                    .folder_pane
                    .as_ref()
                    .is_some_and(|p| Arc::ptr_eq(&p.folder, &folder));
                if !already_same {
                    self.set_folder_pane(folder, window, cx);
                }
            }
            None => {
                if self.folder_pane.is_some() {
                    self.reset_ai_folder_context(cx);
                    self.folder_pane = None;
                    cx.notify();
                }
            }
        }
    }
}
