// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Open and Repair UI and workflow for damaged Word documents (DOCX-FILE-020).

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::*;
use ibis_formats::document_types::PickerSubset;
use ibis_formats::repair::{RepairMode, repair_document};

use crate::ext::*;
use crate::shell::chrome::SidebarPanel;
use crate::shell::editor::BaseEditor;
use crate::shell::i18n::text;
use crate::shell::repair_panel::{
    self, DamagedFileSlot, RepairBannerConfig, RepairModeOption, RepairPanelConfig,
    RepairPanelState,
};

/// Panel state for opening and repairing a damaged Word document.
pub(crate) type RepairDocumentPanel = RepairPanelState;

/// `path` could not be parsed.
pub(crate) fn note_open_failed(path: &std::path::Path) {
    repair_panel::note_open_failed(DamagedFileSlot::Document, path);
}

/// `path` was opened.
pub(crate) fn note_opened(path: &std::path::Path) {
    repair_panel::note_opened(DamagedFileSlot::Document, path);
}

/// The damaged document the repair is offered for, if any.
pub(crate) fn damaged_document() -> Option<PathBuf> {
    repair_panel::damaged_file(DamagedFileSlot::Document)
}

#[ibis_office_macros::editor_ext(RepairExt)]
impl BaseEditor {
    fn open_docx_repair_with(&mut self, panel: RepairDocumentPanel, cx: &mut Context<Self>) {
        if let Some(state) = self.doc_state_mut() {
            state.tab_edit = None;
            state.find = None;
            state.link = None;
            state.style_edit = None;
            state.font_edit = None;
            state.color_edit = None;
            state.paragraph_edit = None;
            state.picture_edit = None;
            state.table_size = None;
            state.table_formula = None;
            state.comments = None;
            state.ruby = None;
            state.text_box = None;
            state.merge = None;
            state.helper = super::help_panels::HelpPanels::default();
            state.docx_math = None;
            state.quick_parts = None;
            state.source_manager = None;
            state.thesaurus = None;
            state.print_panel = None;
            state.inspect_panel = None;
            state.compatibility_panel = None;
            state.repair = Some(panel);
        }
        self.sidebar_open = true;
        cx.notify();
    }

    /// ファイル/ツール > 破損文書の修復…: the panel for the document that could not be opened.
    pub(crate) fn open_docx_repair_damaged(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.doc_state_mut() {
            s.tab_edit = None;
        }
        match damaged_document() {
            Some(path) => self.open_docx_repair_file(path, window, cx),
            None => self.open_docx_repair_panel(window, cx),
        }
    }

    pub fn open_docx_repair_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.doc_state_mut() {
            s.tab_edit = None;
        }
        if self.doc_state().is_none() {
            return;
        }
        let panel = RepairDocumentPanel::new(window, cx);
        self.open_docx_repair_with(panel, cx);
    }

    pub(crate) fn open_docx_repair_file(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(s) = self.doc_state_mut() {
            s.tab_edit = None;
        }
        if self.doc_state().is_none() {
            return;
        }
        let panel = RepairDocumentPanel::with_path(path, window, cx);
        self.open_docx_repair_with(panel, cx);
    }

    pub(crate) fn close_docx_repair_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.doc_state_mut() {
            state.repair = None;
        }
        self.close_dialog(window, cx);
    }

    pub(crate) fn set_docx_repair_mode(&mut self, mode: RepairMode, cx: &mut Context<Self>) {
        if let Some(panel) = self.doc_state_mut().and_then(|s| s.repair.as_mut()) {
            panel.mode = mode;
        }
        cx.notify();
    }

    pub(crate) fn execute_docx_repair(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (input_res, mode) = {
            let Some(panel) = self.doc_state().and_then(|s| s.repair.as_ref()) else {
                return;
            };
            let res = panel.resolve_input(
                "RepairedDocument.docx",
                text("docx.repair.error-no-file").as_ref(),
                text("docx.repair.error-not-found").as_ref(),
                text("docx.repair.error-read").as_ref(),
                cx,
            );
            (res, panel.mode)
        };

        let resolved = match input_res {
            Ok(r) => r,
            Err(err) => {
                if let Some(panel) = self.doc_state_mut().and_then(|s| s.repair.as_mut()) {
                    panel.error_message = Some(err);
                }
                cx.notify();
                return;
            }
        };

        match repair_document(&resolved.data, mode) {
            Ok(repaired) => {
                let report = repaired.report.clone();
                let doc_name: SharedString = resolved.display_name.clone().into();
                let success_msg = text("docx.repair.success-msg").to_string();

                self.load(repaired.presentation, doc_name, window, cx);
                self.source = Some(Arc::new(repaired.source));
                self.set_file_path(resolved.real_path.clone());
                self.is_repaired = true;
                self.repair_summary = Some(report.summary_text());
                self.repair_report = Some(report.clone());

                let new_panel = RepairDocumentPanel::after_success(
                    resolved.real_path,
                    resolved.display_name,
                    resolved.data,
                    mode,
                    report,
                    success_msg.clone(),
                    window,
                    cx,
                );
                if let Some(state) = self.doc_state_mut() {
                    state.repair = Some(new_panel);
                }
                self.sidebar_open = true;
                self.set_status(success_msg, cx);
            }
            Err(e) => {
                if let Some(panel) = self.doc_state_mut().and_then(|s| s.repair.as_mut()) {
                    panel.error_message =
                        Some(format!("{}: {}", text("docx.repair.error-failed"), e));
                    panel.status_message = None;
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn dismiss_docx_repair_banner(&mut self, cx: &mut Context<Self>) {
        self.is_repaired = false;
        cx.notify();
    }

    pub(crate) fn render_docx_repair_banner(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = self.repair_summary.clone();
        repair_panel::render_repair_banner(
            summary.as_deref(),
            RepairBannerConfig {
                banner_id: "docx-repair-banner",
                details_btn_id: "docx-repair-banner-details",
                close_btn_id: "docx-repair-banner-close",
                default_text: text("docx.repair.banner-default"),
                tag_text: text("docx.repair.banner-tag"),
                advice_text: text("docx.repair.banner-advice"),
                show_report_label: text("docx.repair.show-report-btn"),
                close_label: text("docx.repair.banner-close"),
                on_show_report: |this, window, cx| this.open_docx_repair_panel(window, cx),
                on_dismiss: |this, cx| this.dismiss_docx_repair_banner(cx),
            },
            cx,
        )
    }

    pub fn doc_repair_panel(&self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let panel = self.doc_state()?.repair.as_ref()?;
        Some(repair_panel::render_repair_panel(
            panel,
            RepairPanelConfig {
                title: text("docx.repair.title"),
                description: text("docx.repair.desc"),
                file_label: text("docx.repair.file-label"),
                browse_btn_id: "docx-repair-browse-btn",
                filter_key: "file.open-filter.subset.ooxml-documents",
                picker_subset: PickerSubset::OoxmlDocuments,
                mode_label: text("docx.repair.mode-label"),
                modes: vec![
                    RepairModeOption {
                        id: "docx-repair-mode-repair",
                        mode: RepairMode::Repair,
                        label: text("docx.repair.mode-repair"),
                        description: text("docx.repair.mode-repair-desc"),
                    },
                    RepairModeOption {
                        id: "docx-repair-mode-recover-text",
                        mode: RepairMode::RecoverText,
                        label: text("docx.repair.mode-recover-text"),
                        description: text("docx.repair.mode-recover-text-desc"),
                    },
                ],
                logs_list_id: "docx-repair-logs-list",
                execute_btn_id: "docx-repair-execute-btn",
                execute_label: text("docx.repair.execute-btn"),
                on_pick_path: |this, path, window, cx| {
                    if let Some(p) = this.doc_state_mut().and_then(|s| s.repair.as_mut()) {
                        p.set_picked_path(path, window, cx);
                    }
                    cx.notify();
                },
                on_pick_bytes: |this, name, bytes, window, cx| {
                    if let Some(p) = this.doc_state_mut().and_then(|s| s.repair.as_mut()) {
                        p.set_picked_bytes(name, bytes, window, cx);
                    }
                },
                on_select_mode: |this, mode, cx| this.set_docx_repair_mode(mode, cx),
                on_execute: |this, window, cx| this.execute_docx_repair(window, cx),
            },
            cx,
        ))
    }
}
