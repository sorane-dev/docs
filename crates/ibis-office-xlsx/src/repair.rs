// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Open and Repair UI and workflow for damaged Excel workbooks (XLSX-FILE-020).

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::*;
use ibis_formats::document_types::PickerSubset;
use ibis_formats::repair::{RepairMode, repair_workbook};

use crate::ext::*;
use crate::shell::chrome::SidebarPanel;
use crate::shell::editor::BaseEditor;
use crate::shell::i18n::text;
use crate::shell::repair_panel::{
    self, DamagedFileSlot, RepairBannerConfig, RepairModeOption, RepairPanelConfig,
    RepairPanelState,
};

/// Panel state for opening and repairing a damaged workbook.
pub(crate) type RepairWorkbookPanel = RepairPanelState;

/// `path` could not be parsed.
pub(crate) fn note_open_failed(path: &std::path::Path) {
    repair_panel::note_open_failed(DamagedFileSlot::Workbook, path);
}

/// `path` was opened.
pub(crate) fn note_opened(path: &std::path::Path) {
    repair_panel::note_opened(DamagedFileSlot::Workbook, path);
}

/// The damaged workbook the repair is offered for, if any.
pub(crate) fn damaged_workbook() -> Option<PathBuf> {
    repair_panel::damaged_file(DamagedFileSlot::Workbook)
}

#[ibis_office_macros::editor_ext(RepairExt)]
impl BaseEditor {
    fn open_xlsx_repair_with(&mut self, panel: RepairWorkbookPanel, cx: &mut Context<Self>) {
        self.wb_mut().close_settings();
        self.wb_mut().panels.repair = Some(panel);
        self.sidebar_open = true;
        cx.notify();
    }

    /// ファイル/ツール > 破損ブックの修復…: the panel for the workbook that could not be opened.
    pub(crate) fn open_xlsx_repair_damaged(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match damaged_workbook() {
            Some(path) => self.open_xlsx_repair_file(path, window, cx),
            None => self.open_xlsx_repair_panel(window, cx),
        }
    }

    pub fn open_xlsx_repair_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sheet_state().is_none() {
            return;
        }
        let panel = RepairWorkbookPanel::new(window, cx);
        self.open_xlsx_repair_with(panel, cx);
    }

    pub(crate) fn open_xlsx_repair_file(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sheet_state().is_none() {
            return;
        }
        let panel = RepairWorkbookPanel::with_path(path, window, cx);
        self.open_xlsx_repair_with(panel, cx);
    }

    pub(crate) fn close_xlsx_repair_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(wb) = self.sheet_state_mut() {
            wb.panels.repair = None;
        }
        self.close_dialog(window, cx);
    }

    pub(crate) fn set_xlsx_repair_mode(&mut self, mode: RepairMode, cx: &mut Context<Self>) {
        if let Some(panel) = self.wb_mut().panels.repair.as_mut() {
            panel.mode = mode;
        }
        cx.notify();
    }

    pub(crate) fn execute_xlsx_repair(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (input_res, mode) = {
            let Some(panel) = self.wb().panels.repair.as_ref() else {
                return;
            };
            let res = panel.resolve_input(
                "RepairedWorkbook.xlsx",
                text("xlsx.repair.error-no-file").as_ref(),
                text("xlsx.repair.error-not-found").as_ref(),
                text("xlsx.repair.error-read").as_ref(),
                cx,
            );
            (res, panel.mode)
        };

        let resolved = match input_res {
            Ok(r) => r,
            Err(err) => {
                if let Some(panel) = self.wb_mut().panels.repair.as_mut() {
                    panel.error_message = Some(err);
                }
                cx.notify();
                return;
            }
        };

        match repair_workbook(&resolved.data, mode) {
            Ok(repaired) => {
                let report = repaired.report.clone();
                let doc_name: SharedString = resolved.display_name.clone().into();
                let success_msg = text("xlsx.repair.success-msg").to_string();

                self.load(repaired.presentation, doc_name, window, cx);
                self.source = Some(Arc::new(repaired.source));
                self.set_file_path(resolved.real_path.clone());
                self.is_repaired = true;
                self.repair_summary = Some(report.summary_text());
                self.repair_report = Some(report.clone());

                let new_panel = RepairWorkbookPanel::after_success(
                    resolved.real_path,
                    resolved.display_name,
                    resolved.data,
                    mode,
                    report,
                    success_msg.clone(),
                    window,
                    cx,
                );
                self.wb_mut().panels.repair = Some(new_panel);
                self.sidebar_open = true;
                self.set_status(success_msg, cx);
            }
            Err(e) => {
                if let Some(panel) = self.wb_mut().panels.repair.as_mut() {
                    panel.error_message =
                        Some(format!("{}: {}", text("xlsx.repair.error-failed"), e));
                    panel.status_message = None;
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn dismiss_repair_banner(&mut self, cx: &mut Context<Self>) {
        self.is_repaired = false;
        cx.notify();
    }

    pub(crate) fn render_repair_banner(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let summary = self.repair_summary.clone();
        repair_panel::render_repair_banner(
            summary.as_deref(),
            RepairBannerConfig {
                banner_id: "repair-banner",
                details_btn_id: "repair-banner-details",
                close_btn_id: "repair-banner-close",
                default_text: text("xlsx.repair.banner-default"),
                tag_text: text("xlsx.repair.banner-tag"),
                advice_text: text("xlsx.repair.banner-advice"),
                show_report_label: text("xlsx.repair.show-report-btn"),
                close_label: text("xlsx.repair.banner-close"),
                on_show_report: |this, window, cx| this.open_xlsx_repair_panel(window, cx),
                on_dismiss: |this, cx| this.dismiss_repair_banner(cx),
            },
            cx,
        )
    }

    pub fn xlsx_repair_panel(&self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let panel = self.wb().panels.repair.as_ref()?;
        Some(repair_panel::render_repair_panel(
            panel,
            RepairPanelConfig {
                title: text("xlsx.repair.title"),
                description: text("xlsx.repair.desc"),
                file_label: text("xlsx.repair.file-label"),
                browse_btn_id: "repair-browse-btn",
                filter_key: "file.open-filter.subset.ooxml-workbooks",
                picker_subset: PickerSubset::OoxmlWorkbooks,
                mode_label: text("xlsx.repair.mode-label"),
                modes: vec![
                    RepairModeOption {
                        id: "repair-mode-repair",
                        mode: RepairMode::Repair,
                        label: text("xlsx.repair.mode-repair"),
                        description: text("xlsx.repair.mode-repair-desc"),
                    },
                    RepairModeOption {
                        id: "repair-mode-formulas",
                        mode: RepairMode::ExtractFormulas,
                        label: text("xlsx.repair.mode-formulas"),
                        description: text("xlsx.repair.mode-formulas-desc"),
                    },
                    RepairModeOption {
                        id: "repair-mode-values",
                        mode: RepairMode::ExtractValues,
                        label: text("xlsx.repair.mode-values"),
                        description: text("xlsx.repair.mode-values-desc"),
                    },
                ],
                logs_list_id: "repair-logs-list",
                execute_btn_id: "repair-execute-btn",
                execute_label: text("xlsx.repair.execute-btn"),
                on_pick_path: |this, path, window, cx| {
                    if let Some(p) = this.wb_mut().panels.repair.as_mut() {
                        p.set_picked_path(path, window, cx);
                    }
                    cx.notify();
                },
                on_pick_bytes: |this, name, bytes, window, cx| {
                    if let Some(p) = this.wb_mut().panels.repair.as_mut() {
                        p.set_picked_bytes(name, bytes, window, cx);
                    }
                },
                on_select_mode: |this, mode, cx| this.set_xlsx_repair_mode(mode, cx),
                on_execute: |this, window, cx| this.execute_xlsx_repair(window, cx),
            },
            cx,
        ))
    }
}
