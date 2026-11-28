// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Spreadsheet data cleansing & variant consistency sidebar panel (Phase 1).

use crate::ext::*;
use crate::shell::{
    chrome::{ActionButtonKind, ActionDefinition, SidebarPanel, action_bar, action_button, checkbox_button},
    editor::SlideEditor,
    i18n::text,
};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use ibis_doc_model::data_cleanse::{
    ClusterOptions, ClusterReport, FormatKind, FormatReport, HygieneOptions, HygieneReport,
    WidthMode, cluster_variants, scan_format, scan_hygiene,
};
use ibis_doc_model::{
    CellEdit, CellInput, CellRange, CellValue, Command, Sheet, SheetCommand, SlideId, cell_name,
};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanseTab {
    Hygiene,
    Variants,
    Format,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HygieneToggle {
    StripInvisible,
    TrimWhitespace,
    CollapseSpaces,
    NormalizeNfc,
    HalfWidthAscii,
    KatakanaFullwidth,
    NumericHyphens,
}

pub(crate) struct DataCleansePanel {
    pub(crate) slide: SlideId,
    pub(crate) range: CellRange,
    pub(crate) tab: CleanseTab,
    pub(crate) hygiene_opts: HygieneOptions,
    pub(crate) hygiene_report: HygieneReport,
    pub(crate) cluster_opts: ClusterOptions,
    pub(crate) cluster_report: ClusterReport,
    pub(crate) selected_clusters: Vec<bool>,
    pub(crate) cluster_targets: Vec<String>,
    pub(crate) format_kind: FormatKind,
    pub(crate) format_report: FormatReport,
    pub(crate) skipped_protected: usize,
    pub(crate) write_to_adjacent_col: bool,
    pub(crate) message: Option<&'static str>,
}

fn collect_plain_text_cells(sheet: &Sheet, range: CellRange) -> (Vec<(u32, u32, String)>, usize) {
    let mut cells: Vec<_> = sheet
        .cells
        .iter()
        .filter(|c| {
            c.row >= range.first_row
                && c.row <= range.last_row
                && c.column >= range.first_column
                && c.column <= range.last_column
        })
        .collect();
    cells.sort_by_key(|c| (c.row, c.column));

    let mut plain = Vec::new();
    let mut skipped_protected = 0usize;
    for cell in cells {
        let CellValue::Text(value) = &cell.value else {
            continue;
        };
        if value.is_empty() {
            continue;
        }
        if cell.formula.is_some() || cell.runs.is_some() || cell.phonetic.is_some() {
            skipped_protected += 1;
            continue;
        }
        plain.push((cell.column, cell.row, value.clone()));
    }
    (plain, skipped_protected)
}

struct ScannedPanelState {
    hygiene_report: HygieneReport,
    cluster_report: ClusterReport,
    selected_clusters: Vec<bool>,
    cluster_targets: Vec<String>,
    format_report: FormatReport,
    skipped_protected: usize,
}

fn scan_panel_state(
    sheet: &Sheet,
    range: CellRange,
    hygiene_opts: &HygieneOptions,
    cluster_opts: &ClusterOptions,
    format_kind: FormatKind,
) -> ScannedPanelState {
    let (plain, skipped_protected) = collect_plain_text_cells(sheet, range);
    let hygiene_report = scan_hygiene(
        plain.iter().map(|(c, r, s)| (*c, *r, s.as_str())),
        hygiene_opts,
    );
    let cluster_report = cluster_variants(
        plain.iter().map(|(c, r, s)| (*c, *r, s.as_str())),
        cluster_opts,
    );
    let selected_clusters = vec![true; cluster_report.groups.len()];
    let cluster_targets = cluster_report
        .groups
        .iter()
        .map(|g| g.suggested_representative.clone())
        .collect();
    let format_report = scan_format(
        plain.iter().map(|(c, r, s)| (*c, *r, s.as_str())),
        format_kind,
    );
    ScannedPanelState {
        hygiene_report,
        cluster_report,
        selected_clusters,
        cluster_targets,
        format_report,
        skipped_protected,
    }
}

fn build_hygiene_edits(
    sheet: &Sheet,
    panel: &DataCleansePanel,
) -> Result<Vec<CellEdit>, &'static str> {
    let mut edits = Vec::new();
    let col_offset = if panel.write_to_adjacent_col {
        (panel.range.last_column - panel.range.first_column) + 1
    } else {
        0
    };
    for change in &panel.hygiene_report.changes {
        if change.cleaned == change.original {
            continue;
        }
        if !sheet.cell(change.row, change.col).is_some_and(|cell| {
            cell.formula.is_none()
                && cell.runs.is_none()
                && cell.phonetic.is_none()
                && matches!(&cell.value, CellValue::Text(v) if v == &change.original)
        }) {
            return Err("xlsx.data-cleanse.stale");
        }
        edits.push(CellEdit {
            row: change.row,
            column: change.col + col_offset,
            input: CellInput::Value(CellValue::Text(change.cleaned.clone())),
        });
    }
    Ok(edits)
}

fn build_variant_edits(
    sheet: &Sheet,
    panel: &DataCleansePanel,
) -> Result<Vec<CellEdit>, &'static str> {
    let mut replacement_map: HashMap<&str, &str> = HashMap::new();
    for (idx, group) in panel.cluster_report.groups.iter().enumerate() {
        if !panel.selected_clusters.get(idx).copied().unwrap_or(false) {
            continue;
        }
        let Some(target) = panel.cluster_targets.get(idx) else {
            continue;
        };
        for variant in &group.variants {
            if variant.value != *target {
                replacement_map.insert(variant.value.as_str(), target.as_str());
            }
        }
    }
    if replacement_map.is_empty() {
        return Ok(Vec::new());
    }
    let col_offset = if panel.write_to_adjacent_col {
        (panel.range.last_column - panel.range.first_column) + 1
    } else {
        0
    };
    let (plain, _) = collect_plain_text_cells(sheet, panel.range);
    let mut edits = Vec::new();
    for (col, row, value) in plain {
        if let Some(&target) = replacement_map.get(value.as_str()) {
            edits.push(CellEdit {
                row,
                column: col + col_offset,
                input: CellInput::Value(CellValue::Text(target.to_string())),
            });
        }
    }
    Ok(edits)
}

fn build_format_edits(
    sheet: &Sheet,
    panel: &DataCleansePanel,
) -> Result<Vec<CellEdit>, &'static str> {
    let col_offset = if panel.write_to_adjacent_col {
        (panel.range.last_column - panel.range.first_column) + 1
    } else {
        0
    };
    let mut edits = Vec::new();
    for issue in &panel.format_report.issues {
        let Some(suggested) = &issue.suggested else {
            continue;
        };
        if !sheet.cell(issue.row, issue.col).is_some_and(|cell| {
            cell.formula.is_none()
                && cell.runs.is_none()
                && cell.phonetic.is_none()
                && matches!(&cell.value, CellValue::Text(v) if v == &issue.value)
        }) {
            return Err("xlsx.data-cleanse.stale");
        }
        edits.push(CellEdit {
            row: issue.row,
            column: issue.col + col_offset,
            input: CellInput::Value(CellValue::Text(suggested.clone())),
        });
    }
    Ok(edits)
}

#[ibis_office_macros::editor_ext(DataCleanse)]
impl SlideEditor {
    pub fn open_sheet_data_cleanse(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.commit_cell_edit(cx);
        let Some(range) = self.selected_range() else {
            return;
        };
        let Some((_, sheet)) = self.current_sheet() else {
            return;
        };
        let hygiene_opts = HygieneOptions::default();
        let cluster_opts = ClusterOptions::default();
        let format_kind = FormatKind::default();
        let scanned = scan_panel_state(sheet, range, &hygiene_opts, &cluster_opts, format_kind);
        let panel = DataCleansePanel {
            slide: self.current_slide,
            range,
            tab: CleanseTab::Hygiene,
            hygiene_opts,
            hygiene_report: scanned.hygiene_report,
            cluster_opts,
            cluster_report: scanned.cluster_report,
            selected_clusters: scanned.selected_clusters,
            cluster_targets: scanned.cluster_targets,
            format_kind,
            format_report: scanned.format_report,
            skipped_protected: scanned.skipped_protected,
            write_to_adjacent_col: false,
            message: None,
        };
        let s = self.wb_mut();
        s.custom_format = None;
        s.page_setup = false;
        s.names = None;
        s.validation = None;
        s.find = None;
        s.link = None;
        s.conditional_edit = None;
        s.sort_edit = None;
        s.close_settings();
        s.panels.data_cleanse = Some(panel);
        self.sidebar_open = true;
        cx.notify();
    }

    pub fn rescan_data_cleanse(&mut self, cx: &mut Context<Self>) {
        let Some((_, sheet)) = self.current_sheet() else {
            return;
        };
        let Some(panel) = self.sheet_state().and_then(|s| s.panels.data_cleanse.as_ref()) else {
            return;
        };
        let range = panel.range;
        let hygiene_opts = panel.hygiene_opts.clone();
        let cluster_opts = panel.cluster_opts.clone();
        let format_kind = panel.format_kind;
        let scanned = scan_panel_state(sheet, range, &hygiene_opts, &cluster_opts, format_kind);
        let current_slide = self.current_slide;
        if let Some(p) = self.sheet_state_mut().and_then(|s| s.panels.data_cleanse.as_mut()) {
            p.slide = current_slide;
            p.hygiene_report = scanned.hygiene_report;
            p.cluster_report = scanned.cluster_report;
            p.selected_clusters = scanned.selected_clusters;
            p.cluster_targets = scanned.cluster_targets;
            p.format_report = scanned.format_report;
            p.skipped_protected = scanned.skipped_protected;
            p.message = None;
        }
        cx.notify();
    }

    pub fn set_data_cleanse_format_kind(&mut self, kind: FormatKind, cx: &mut Context<Self>) {
        if let Some(p) = self.sheet_state_mut().and_then(|s| s.panels.data_cleanse.as_mut()) {
            p.format_kind = kind;
        }
        self.rescan_data_cleanse(cx);
    }

    pub fn set_data_cleanse_tab(&mut self, tab: CleanseTab, cx: &mut Context<Self>) {
        if let Some(p) = self.sheet_state_mut().and_then(|s| s.panels.data_cleanse.as_mut()) {
            p.tab = tab;
            p.message = None;
        }
        cx.notify();
    }

    pub fn toggle_data_cleanse_hygiene(&mut self, toggle: HygieneToggle, cx: &mut Context<Self>) {
        if let Some(p) = self.sheet_state_mut().and_then(|s| s.panels.data_cleanse.as_mut()) {
            match toggle {
                HygieneToggle::StripInvisible => p.hygiene_opts.strip_invisible = !p.hygiene_opts.strip_invisible,
                HygieneToggle::TrimWhitespace => p.hygiene_opts.trim_whitespace = !p.hygiene_opts.trim_whitespace,
                HygieneToggle::CollapseSpaces => p.hygiene_opts.collapse_spaces = !p.hygiene_opts.collapse_spaces,
                HygieneToggle::NormalizeNfc => p.hygiene_opts.normalize_nfc = !p.hygiene_opts.normalize_nfc,
                HygieneToggle::HalfWidthAscii => {
                    p.hygiene_opts.ascii_width = match p.hygiene_opts.ascii_width {
                        WidthMode::ToHalfWidth => WidthMode::Keep,
                        _ => WidthMode::ToHalfWidth,
                    };
                }
                HygieneToggle::KatakanaFullwidth => {
                    p.hygiene_opts.katakana_to_fullwidth = !p.hygiene_opts.katakana_to_fullwidth;
                }
                HygieneToggle::NumericHyphens => {
                    p.hygiene_opts.normalize_numeric_hyphens = !p.hygiene_opts.normalize_numeric_hyphens;
                }
            }
        }
        self.rescan_data_cleanse(cx);
    }

    pub fn toggle_data_cleanse_variant_dict(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.sheet_state_mut().and_then(|s| s.panels.data_cleanse.as_mut()) {
            p.cluster_opts.use_variant_clusters = !p.cluster_opts.use_variant_clusters;
        }
        self.rescan_data_cleanse(cx);
    }

    pub fn toggle_data_cleanse_cluster_group(&mut self, idx: usize, cx: &mut Context<Self>) {
        if let Some(p) = self.sheet_state_mut().and_then(|s| s.panels.data_cleanse.as_mut()) {
            if let Some(selected) = p.selected_clusters.get_mut(idx) {
                *selected = !*selected;
            }
        }
        cx.notify();
    }

    pub fn select_data_cleanse_cluster_target(&mut self, group_idx: usize, value: String, cx: &mut Context<Self>) {
        if let Some(p) = self.sheet_state_mut().and_then(|s| s.panels.data_cleanse.as_mut()) {
            if let Some(target) = p.cluster_targets.get_mut(group_idx) {
                *target = value;
            }
        }
        cx.notify();
    }

    pub fn toggle_data_cleanse_adjacent_col(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.sheet_state_mut().and_then(|s| s.panels.data_cleanse.as_mut()) {
            p.write_to_adjacent_col = !p.write_to_adjacent_col;
        }
        cx.notify();
    }

    pub fn jump_to_data_cleanse_cell(&mut self, col: u32, row: u32, cx: &mut Context<Self>) {
        let Some(slide) = self.sheet_state().and_then(|s| s.panels.data_cleanse.as_ref()).map(|p| p.slide) else {
            return;
        };
        self.set_current_slide(slide);
        let wb = self.wb_mut();
        wb.cells.insert(slide, (col, row));
        wb.cell_ends.remove(&slide);
        self.scroll_cell_into_view();
        cx.notify();
    }

    pub fn apply_data_cleanse(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.sheet_state().and_then(|s| s.panels.data_cleanse.as_ref()) else {
            return;
        };
        let slide = panel.slide;
        if slide != self.current_slide {
            if let Some(p) = self.sheet_state_mut().and_then(|s| s.panels.data_cleanse.as_mut()) {
                p.message = Some("xlsx.data-cleanse.stale");
            }
            cx.notify();
            return;
        }
        let Some((_, sheet)) = self.current_sheet() else {
            return;
        };
        let edits_result = match panel.tab {
            CleanseTab::Hygiene => build_hygiene_edits(sheet, panel),
            CleanseTab::Variants => build_variant_edits(sheet, panel),
            CleanseTab::Format => build_format_edits(sheet, panel),
        };
        let message = if self.is_read_only() || self.sheet_protection().is_some() {
            "xlsx.data-cleanse.rejected"
        } else {
            match edits_result {
                Err(msg) => msg,
                Ok(edits) if edits.is_empty() => "xlsx.data-cleanse.no-changes",
                Ok(edits) => {
                    match self.document.execute(vec![Command::Sheet(SheetCommand::SetCells {
                        sheet: slide,
                        edits,
                    })]) {
                        Ok(_) => {
                            super::sheet_view::release_layouts();
                            self.sync_peers(cx);
                            self.rescan_data_cleanse(cx);
                            "xlsx.data-cleanse.applied"
                        }
                        Err(_) => "xlsx.data-cleanse.rejected",
                    }
                }
            }
        };
        if let Some(p) = self.sheet_state_mut().and_then(|s| s.panels.data_cleanse.as_mut()) {
            p.message = Some(message);
        }
        cx.notify();
    }

    pub fn sheet_data_cleanse_panel(&mut self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let p = self.sheet_state()?.panels.data_cleanse.as_ref()?;
        let tab = p.tab;
        let format_kind = p.format_kind;
        let opts = p.hygiene_opts.clone();
        let use_variant_dict = p.cluster_opts.use_variant_clusters;
        let adjacent = p.write_to_adjacent_col;
        let skipped_protected = p.skipped_protected;
        let msg = p.message;

        let tabs = h_flex()
            .gap_2()
            .child(
                action_button("cleanse-tab-hygiene")
                    .label(text("xlsx.data-cleanse.tab-hygiene"))
                    .small()
                    .selected(tab == CleanseTab::Hygiene)
                    .on_click(cx.listener(|e, _, _, cx| e.set_data_cleanse_tab(CleanseTab::Hygiene, cx))),
            )
            .child(
                action_button("cleanse-tab-variants")
                    .label(text("xlsx.data-cleanse.tab-variants"))
                    .small()
                    .selected(tab == CleanseTab::Variants)
                    .on_click(cx.listener(|e, _, _, cx| e.set_data_cleanse_tab(CleanseTab::Variants, cx))),
            )
            .child(
                action_button("cleanse-tab-format")
                    .label(text("xlsx.data-cleanse.tab-format"))
                    .small()
                    .selected(tab == CleanseTab::Format)
                    .on_click(cx.listener(|e, _, _, cx| e.set_data_cleanse_tab(CleanseTab::Format, cx))),
            );

        let mut body = v_flex()
            .gap_2()
            .p_0()
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(text("xlsx.data-cleanse.explanation")))
            .child(tabs)
            .child(checkbox_button(
                "cleanse-adjacent-col",
                text("xlsx.data-cleanse.adjacent-col"),
                adjacent,
                false,
                cx.listener(|e, _, _, cx| e.toggle_data_cleanse_adjacent_col(cx)),
            ));

        if skipped_protected > 0 {
            body = body.child(div().text_xs().text_color(cx.theme().muted_foreground).child(format!(
                "{}: {}",
                text("xlsx.data-cleanse.skipped-protected"),
                skipped_protected
            )));
        }

        if let Some(m) = msg {
            body = body.child(
                div()
                    .p_2()
                    .rounded_md()
                    .bg(cx.theme().primary.opacity(0.1))
                    .text_sm()
                    .text_color(cx.theme().primary)
                    .child(text(m)),
            );
        }

        match tab {
            CleanseTab::Hygiene => {
                let toggles = v_flex()
                    .gap_1()
                    .child(checkbox_button("hygiene-invisible", text("xlsx.data-cleanse.rule-invisible"), opts.strip_invisible, false, cx.listener(|e, _, _, cx| e.toggle_data_cleanse_hygiene(HygieneToggle::StripInvisible, cx))))
                    .child(checkbox_button("hygiene-trim", text("xlsx.data-cleanse.rule-trim"), opts.trim_whitespace, false, cx.listener(|e, _, _, cx| e.toggle_data_cleanse_hygiene(HygieneToggle::TrimWhitespace, cx))))
                    .child(checkbox_button("hygiene-collapse", text("xlsx.data-cleanse.rule-collapse"), opts.collapse_spaces, false, cx.listener(|e, _, _, cx| e.toggle_data_cleanse_hygiene(HygieneToggle::CollapseSpaces, cx))))
                    .child(checkbox_button("hygiene-nfc", text("xlsx.data-cleanse.rule-nfc"), opts.normalize_nfc, false, cx.listener(|e, _, _, cx| e.toggle_data_cleanse_hygiene(HygieneToggle::NormalizeNfc, cx))))
                    .child(checkbox_button("hygiene-half-ascii", text("xlsx.data-cleanse.rule-half-ascii"), opts.ascii_width == WidthMode::ToHalfWidth, false, cx.listener(|e, _, _, cx| e.toggle_data_cleanse_hygiene(HygieneToggle::HalfWidthAscii, cx))))
                    .child(checkbox_button("hygiene-katakana", text("xlsx.data-cleanse.rule-katakana"), opts.katakana_to_fullwidth, false, cx.listener(|e, _, _, cx| e.toggle_data_cleanse_hygiene(HygieneToggle::KatakanaFullwidth, cx))))
                    .child(checkbox_button("hygiene-hyphens", text("xlsx.data-cleanse.rule-numeric-hyphen"), opts.normalize_numeric_hyphens, false, cx.listener(|e, _, _, cx| e.toggle_data_cleanse_hygiene(HygieneToggle::NumericHyphens, cx))));
                body = body.child(toggles);

                if p.hygiene_report.changes.is_empty() {
                    body = body.child(div().text_sm().text_color(cx.theme().muted_foreground).child(text("xlsx.data-cleanse.empty")));
                } else {
                    body = body.child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(format!(
                        "{}: {}",
                        text("xlsx.data-cleanse.target-count"),
                        p.hygiene_report.changes.len()
                    )));
                    for (ix, change) in p.hygiene_report.changes.iter().take(50).enumerate() {
                        let col = change.col;
                        let row = change.row;
                        body = body.child(
                            v_flex()
                                .p_2()
                                .gap_1()
                                .rounded_md()
                                .border_1()
                                .border_color(cx.theme().border)
                                .child(
                                    h_flex()
                                        .justify_between()
                                        .items_center()
                                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(cell_name(col, row)))
                                        .child(
                                            action_button(("jump-cleanse-hygiene", ix))
                                                .label(text("_shell.view"))
                                                .small()
                                                .on_click(cx.listener(move |e, _, _, cx| e.jump_to_data_cleanse_cell(col, row, cx))),
                                        ),
                                )
                                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(format!("{} → {}", change.original, change.cleaned))),
                        );
                    }
                }
            }
            CleanseTab::Variants => {
                if ibis_doc_model::variant_clusters::is_embedded() {
                    body = body.child(checkbox_button(
                        "cleanse-variant-dict",
                        text("xlsx.data-cleanse.use-variant-dict"),
                        use_variant_dict,
                        false,
                        cx.listener(|e, _, _, cx| e.toggle_data_cleanse_variant_dict(cx)),
                    ));
                }
                if p.cluster_report.groups.is_empty() {
                    body = body.child(div().text_sm().text_color(cx.theme().muted_foreground).child(text("xlsx.data-cleanse.variants-empty")));
                } else {
                    for (g_ix, group) in p.cluster_report.groups.iter().enumerate() {
                        let checked = p.selected_clusters.get(g_ix).copied().unwrap_or(false);
                        let target = p.cluster_targets.get(g_ix).cloned().unwrap_or_default();
                        let mut card = v_flex()
                            .p_2()
                            .gap_1()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(checkbox_button(
                                ("cleanse-cluster-check", g_ix),
                                format!("{} ({})", target, group.total_count),
                                checked,
                                false,
                                cx.listener(move |e, _, _, cx| e.toggle_data_cleanse_cluster_group(g_ix, cx)),
                            ));
                        for (v_ix, item) in group.variants.iter().enumerate() {
                            let is_target = item.value == target;
                            let val_for_target = item.value.clone();
                            let first_loc = item.sample_locations.first().copied();
                            let mut row_el = h_flex()
                                .justify_between()
                                .items_center()
                                .gap_1()
                                .child(
                                    action_button(("select-cleanse-target", g_ix * 100 + v_ix))
                                        .label(format!("{} ({})", item.value, item.count))
                                        .small()
                                        .selected(is_target)
                                        .on_click(cx.listener(move |e, _, _, cx| {
                                            e.select_data_cleanse_cluster_target(g_ix, val_for_target.clone(), cx);
                                        })),
                                );
                            if let Some((col, row)) = first_loc {
                                row_el = row_el.child(
                                    action_button(("jump-cleanse-variant", g_ix * 100 + v_ix))
                                        .label(text("_shell.view"))
                                        .small()
                                        .on_click(cx.listener(move |e, _, _, cx| {
                                            e.jump_to_data_cleanse_cell(col, row, cx);
                                        })),
                                );
                            }
                            card = card.child(row_el);
                        }
                        body = body.child(card);
                    }
                }
            }
            CleanseTab::Format => {
                let kind_bar = h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(
                        action_button("format-kind-postal")
                            .label(text("xlsx.data-cleanse.format-postal"))
                            .small()
                            .selected(format_kind == FormatKind::PostalCode)
                            .on_click(cx.listener(|e, _, _, cx| e.set_data_cleanse_format_kind(FormatKind::PostalCode, cx))),
                    )
                    .child(
                        action_button("format-kind-phone")
                            .label(text("xlsx.data-cleanse.format-phone"))
                            .small()
                            .selected(format_kind == FormatKind::Phone)
                            .on_click(cx.listener(|e, _, _, cx| e.set_data_cleanse_format_kind(FormatKind::Phone, cx))),
                    )
                    .child(
                        action_button("format-kind-email")
                            .label(text("xlsx.data-cleanse.format-email"))
                            .small()
                            .selected(format_kind == FormatKind::Email)
                            .on_click(cx.listener(|e, _, _, cx| e.set_data_cleanse_format_kind(FormatKind::Email, cx))),
                    )
                    .child(
                        action_button("format-kind-corp")
                            .label(text("xlsx.data-cleanse.format-corp"))
                            .small()
                            .selected(format_kind == FormatKind::CorporateNumber)
                            .on_click(cx.listener(|e, _, _, cx| e.set_data_cleanse_format_kind(FormatKind::CorporateNumber, cx))),
                    );
                body = body.child(kind_bar);

                if p.format_report.issues.is_empty() {
                    body = body.child(div().text_sm().text_color(cx.theme().muted_foreground).child(text("xlsx.data-cleanse.format-empty")));
                } else {
                    for (ix, issue) in p.format_report.issues.iter().take(50).enumerate() {
                        let col = issue.col;
                        let row = issue.row;
                        let detail = match &issue.suggested {
                            Some(s) => format!("{} → {}", issue.value, s),
                            None => format!("{}: {}", text("xlsx.data-cleanse.format-invalid"), issue.value),
                        };
                        body = body.child(
                            v_flex()
                                .p_2()
                                .gap_1()
                                .rounded_md()
                                .border_1()
                                .border_color(cx.theme().border)
                                .child(
                                    h_flex()
                                        .justify_between()
                                        .items_center()
                                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(cell_name(col, row)))
                                        .child(
                                            action_button(("jump-cleanse-format", ix))
                                                .label(text("_shell.view"))
                                                .small()
                                                .on_click(cx.listener(move |e, _, _, cx| e.jump_to_data_cleanse_cell(col, row, cx))),
                                        ),
                                )
                                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(detail)),
                        );
                    }
                }
            }
        }

        let footer = action_bar()
            .action(
                ActionDefinition::new("data-cleanse-apply", "", ActionButtonKind::Primary)
                    .label(text("xlsx.data-cleanse.apply"))
                    .on_click(cx.listener(|e, _, w, cx| e.apply_data_cleanse(w, cx))),
            )
            .action(
                ActionDefinition::new("data-cleanse-rescan", "", ActionButtonKind::Normal)
                    .label(text("xlsx.machine.recheck"))
                    .on_click(cx.listener(|e, _, _, cx| e.rescan_data_cleanse(cx))),
            );

        Some(SidebarPanel::with_footer(
            text("xlsx.data-cleanse.title"),
            body.into_any_element(),
            footer,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CleanseTab, DataCleansePanel, build_format_edits, build_hygiene_edits, build_variant_edits,
        scan_panel_state,
    };
    use ibis_doc_model::data_cleanse::{ClusterOptions, FormatKind, HygieneOptions};
    use ibis_doc_model::{CellInput, CellKind, CellRange, CellValue, Sheet, SheetCell, SlideId};

    fn text_cell(col: u32, row: u32, value: &str) -> SheetCell {
        SheetCell {
            row,
            column: col,
            value: CellValue::Text(value.into()),
            text: value.into(),
            kind: CellKind::Text,
            formula: None,
            style: 0,
            phonetic: None,
            runs: None,
        }
    }

    fn make_panel(
        sheet: &Sheet,
        range: CellRange,
        tab: CleanseTab,
        format_kind: FormatKind,
    ) -> DataCleansePanel {
        let hygiene_opts = HygieneOptions::default();
        let cluster_opts = ClusterOptions::default();
        let scanned = scan_panel_state(sheet, range, &hygiene_opts, &cluster_opts, format_kind);
        DataCleansePanel {
            slide: SlideId(0),
            range,
            tab,
            hygiene_opts,
            hygiene_report: scanned.hygiene_report,
            cluster_opts,
            cluster_report: scanned.cluster_report,
            selected_clusters: scanned.selected_clusters,
            cluster_targets: scanned.cluster_targets,
            format_kind,
            format_report: scanned.format_report,
            skipped_protected: scanned.skipped_protected,
            write_to_adjacent_col: false,
            message: None,
        }
    }

    #[test]
    fn builds_hygiene_edits_and_adjacent_column_output() {
        let mut sheet = Sheet::default();
        sheet.cells = vec![text_cell(0, 0, "  テスト\u{200B} ")].into();
        let range = CellRange {
            first_row: 0,
            first_column: 0,
            last_row: 0,
            last_column: 0,
        };
        let mut panel = make_panel(&sheet, range, CleanseTab::Hygiene, FormatKind::PostalCode);

        let edits = build_hygiene_edits(&sheet, &panel).unwrap();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].column, 0);
        assert_eq!(edits[0].input, CellInput::Value(CellValue::Text("テスト".into())));

        panel.write_to_adjacent_col = true;
        let adj_edits = build_hygiene_edits(&sheet, &panel).unwrap();
        assert_eq!(adj_edits.len(), 1);
        assert_eq!(adj_edits[0].column, 1);
    }

    #[test]
    fn builds_variant_unification_edits() {
        let mut sheet = Sheet::default();
        sheet.cells = vec![
            text_cell(0, 0, "株式会社A"),
            text_cell(0, 1, "㈱A"),
            text_cell(0, 2, "株式会社A"),
        ]
        .into();
        let range = CellRange {
            first_row: 0,
            first_column: 0,
            last_row: 2,
            last_column: 0,
        };
        let panel = make_panel(&sheet, range, CleanseTab::Variants, FormatKind::PostalCode);
        let edits = build_variant_edits(&sheet, &panel).unwrap();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].row, 1);
        assert_eq!(edits[0].input, CellInput::Value(CellValue::Text("株式会社A".into())));
    }

    #[test]
    fn builds_format_normalization_edits() {
        let mut sheet = Sheet::default();
        sheet.cells = vec![
            text_cell(0, 0, "100-0001"),
            text_cell(0, 1, "〒１０００００１"),
            text_cell(0, 2, "invalid"),
        ]
        .into();
        let range = CellRange {
            first_row: 0,
            first_column: 0,
            last_row: 2,
            last_column: 0,
        };
        let panel = make_panel(&sheet, range, CleanseTab::Format, FormatKind::PostalCode);
        assert_eq!(panel.format_report.issues.len(), 2);
        let edits = build_format_edits(&sheet, &panel).unwrap();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].row, 1);
        assert_eq!(edits[0].input, CellInput::Value(CellValue::Text("100-0001".into())));
    }
}
