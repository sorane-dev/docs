// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! 破損ファイル修復パネルの共通破損記録・状態・入力解決・バナー・UI 骨格（#607）。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ibis_formats::document_types::{self, PickerSubset};
use ibis_formats::repair::{RepairLogLevel, RepairMode, RepairReport};

use crate::chrome::{
    ActionButtonKind, ActionDefinition, PathMode, SidebarPanel, action_bar, action_button,
    dialog_cancel_definition, radio_button, radio_group_row, text_field, text_field_row,
};
use crate::editor::BaseEditor;
use crate::icons::Material;
use crate::open_filters::subset_filters;
use crate::palette::rgb;

/// 破損ファイル記録の形式区分。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DamagedFileSlot {
    Document,
    Workbook,
}

impl DamagedFileSlot {
    fn matches_path(self, path: &Path) -> bool {
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            return false;
        };
        match self {
            Self::Document => document_types::is_ooxml_document(ext),
            Self::Workbook => document_types::is_staged_workbook(ext),
        }
    }
}

#[derive(Default)]
struct DamagedFileRegistry {
    document: Option<PathBuf>,
    workbook: Option<PathBuf>,
}

impl DamagedFileRegistry {
    fn slot_mut(&mut self, slot: DamagedFileSlot) -> &mut Option<PathBuf> {
        match slot {
            DamagedFileSlot::Document => &mut self.document,
            DamagedFileSlot::Workbook => &mut self.workbook,
        }
    }

    fn slot(&self, slot: DamagedFileSlot) -> Option<&PathBuf> {
        match slot {
            DamagedFileSlot::Document => self.document.as_ref(),
            DamagedFileSlot::Workbook => self.workbook.as_ref(),
        }
    }
}

/// 最後に開けなかった破損ファイルの共通記録。
static DAMAGED_FILES: Mutex<DamagedFileRegistry> = Mutex::new(DamagedFileRegistry {
    document: None,
    workbook: None,
});

/// `path` の読み込み失敗を記録する（対象拡張子に一致する場合のみ）。
pub fn note_open_failed(slot: DamagedFileSlot, path: &Path) {
    if !slot.matches_path(path) {
        return;
    }
    if let Ok(mut reg) = DAMAGED_FILES.lock() {
        *reg.slot_mut(slot) = Some(path.to_path_buf());
    }
}

/// `path` が正常に開けた場合、同一パスの破損記録を解除する。
pub fn note_opened(slot: DamagedFileSlot, path: &Path) {
    if let Ok(mut reg) = DAMAGED_FILES.lock() {
        let entry = reg.slot_mut(slot);
        if entry.as_deref() == Some(path) {
            *entry = None;
        }
    }
}

/// 修復対象として記憶されている破損ファイルパスを返す。
pub fn damaged_file(slot: DamagedFileSlot) -> Option<PathBuf> {
    DAMAGED_FILES
        .lock()
        .ok()
        .and_then(|reg| reg.slot(slot).cloned())
}

/// 修復対象の解決済み入力。
pub struct ResolvedRepairInput {
    pub display_name: String,
    pub data: Vec<u8>,
    pub real_path: Option<PathBuf>,
}

/// 破損ファイル修復パネルの共通状態。
pub struct RepairPanelState {
    pub file_path: Option<PathBuf>,
    pub file_bytes: Option<(String, Vec<u8>)>,
    pub file_path_input: Entity<InputState>,
    pub mode: RepairMode,
    pub status_message: Option<String>,
    pub error_message: Option<String>,
    pub report: Option<RepairReport>,
}

impl RepairPanelState {
    pub fn new(window: &mut Window, cx: &mut Context<BaseEditor>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(""));
        Self {
            file_path: None,
            file_bytes: None,
            file_path_input: input,
            mode: RepairMode::Repair,
            status_message: None,
            error_message: None,
            report: None,
        }
    }

    pub fn with_path(path: PathBuf, window: &mut Window, cx: &mut Context<BaseEditor>) -> Self {
        let text_val = path.to_string_lossy().to_string();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(text_val));
        Self {
            file_path: Some(path),
            file_bytes: None,
            file_path_input: input,
            mode: RepairMode::Repair,
            status_message: None,
            error_message: None,
            report: None,
        }
    }

    /// 修復成功後の再表示用パネル状態を構築する。
    pub fn after_success(
        real_path: Option<PathBuf>,
        display_name: String,
        data: Vec<u8>,
        mode: RepairMode,
        report: RepairReport,
        status_message: String,
        window: &mut Window,
        cx: &mut Context<BaseEditor>,
    ) -> Self {
        let mut panel = Self::new(window, cx);
        let path_disp = real_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| display_name.clone());
        panel
            .file_path_input
            .update(cx, |input, cx| input.set_value(path_disp, window, cx));
        panel.file_path = real_path.clone();
        if real_path.is_none() {
            panel.file_bytes = Some((display_name, data));
        }
        panel.mode = mode;
        panel.report = Some(report);
        panel.status_message = Some(status_message);
        panel
    }

    /// ローカルパス選択結果を反映する。
    pub fn set_picked_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<BaseEditor>) {
        let s = path.to_string_lossy().to_string();
        self.file_path_input
            .update(cx, |input, cx| input.set_value(s, window, cx));
        self.file_path = Some(path);
        self.file_bytes = None;
    }

    /// Web バイト選択結果を反映する。
    pub fn set_picked_bytes(
        &mut self,
        name: String,
        bytes: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<BaseEditor>,
    ) {
        self.file_path_input
            .update(cx, |input, cx| input.set_value(name.clone(), window, cx));
        self.file_path = None;
        self.file_bytes = Some((name, bytes));
    }

    /// パネル状態から修復対象のファイル名・バイト列・実パスを解決する。
    pub fn resolve_input(
        &self,
        default_name: &str,
        error_no_file: &str,
        error_not_found: &str,
        error_read: &str,
        cx: &Context<BaseEditor>,
    ) -> Result<ResolvedRepairInput, String> {
        let path = self.file_path.clone().or_else(|| {
            let val = self.file_path_input.read(cx).value();
            let s = val.trim();
            (!s.is_empty()).then(|| PathBuf::from(s))
        });

        if let Some((picked_name, bytes)) = self.file_bytes.clone() {
            let name = if picked_name.trim().is_empty() {
                default_name.to_string()
            } else {
                picked_name
            };
            return Ok(ResolvedRepairInput {
                display_name: name,
                data: bytes,
                real_path: None,
            });
        }

        let Some(path) = path else {
            return Err(error_no_file.to_string());
        };
        if !path.exists() {
            return Err(error_not_found.to_string());
        }
        let data = std::fs::read(&path).map_err(|e| format!("{error_read}: {e}"))?;
        let display_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| default_name.to_string());
        Ok(ResolvedRepairInput {
            display_name,
            data,
            real_path: Some(path),
        })
    }
}

/// 修復完了バナーの描画設定。
pub struct RepairBannerConfig {
    pub banner_id: &'static str,
    pub details_btn_id: &'static str,
    pub close_btn_id: &'static str,
    pub default_text: SharedString,
    pub tag_text: SharedString,
    pub advice_text: SharedString,
    pub show_report_label: SharedString,
    pub close_label: SharedString,
    pub on_show_report: fn(&mut BaseEditor, &mut Window, &mut Context<BaseEditor>),
    pub on_dismiss: fn(&mut BaseEditor, &mut Context<BaseEditor>),
}

/// 修復完了バナー（共通 UI 骨格）を描画する。
pub fn render_repair_banner(
    summary: Option<&str>,
    config: RepairBannerConfig,
    cx: &mut Context<BaseEditor>,
) -> impl IntoElement + use<> {
    let bg_color = rgb(0xe8f5e9);
    let border_color = rgb(0xa5d6a7);
    let text_color = rgb(0x1b5e20);

    let summary = summary.unwrap_or("");
    let banner_text = if summary.is_empty() {
        config.default_text.to_string()
    } else {
        format!("［{}］ {} {}", config.tag_text, summary, config.advice_text) // i18n-ok（区切りの括弧）
    };

    let on_show_report = config.on_show_report;
    let on_dismiss = config.on_dismiss;

    h_flex()
        .id(config.banner_id)
        .w_full()
        .py_1()
        .px_3()
        .bg(bg_color)
        .border_b_1()
        .border_color(border_color)
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            h_flex()
                .items_center()
                .gap_2()
                .child(Icon::new(Material("cleaning_services")).size(px(16.)).text_color(text_color))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(text_color)
                        .child(banner_text),
                ),
        )
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(
                    action_button(config.details_btn_id)
                        .small()
                        .ghost()
                        .label(config.show_report_label)
                        .on_click(cx.listener(move |this, _, window, cx| on_show_report(this, window, cx))),
                )
                .child(
                    action_button(config.close_btn_id)
                        .small()
                        .label(config.close_label)
                        .on_click(cx.listener(move |this, _, _, cx| on_dismiss(this, cx))),
                ),
        )
}

/// 修復モードラジオ選択肢の定義。
pub struct RepairModeOption {
    pub id: &'static str,
    pub mode: RepairMode,
    pub label: SharedString,
    pub description: SharedString,
}

/// 修復サイドバーパネルの描画設定。
pub struct RepairPanelConfig {
    pub title: SharedString,
    pub description: SharedString,
    pub file_label: SharedString,
    pub browse_btn_id: &'static str,
    pub filter_key: &'static str,
    pub picker_subset: PickerSubset,
    pub mode_label: SharedString,
    pub modes: Vec<RepairModeOption>,
    pub logs_list_id: &'static str,
    pub execute_btn_id: &'static str,
    pub execute_label: SharedString,
    pub on_pick_path: fn(&mut BaseEditor, PathBuf, &mut Window, &mut Context<BaseEditor>),
    pub on_pick_bytes: fn(&mut BaseEditor, String, Vec<u8>, &mut Window, &mut Context<BaseEditor>),
    pub on_select_mode: fn(&mut BaseEditor, RepairMode, &mut Context<BaseEditor>),
    pub on_execute: fn(&mut BaseEditor, &mut Window, &mut Context<BaseEditor>),
}

/// 破損ファイル修復サイドバーパネル（共通 UI 骨格）を描画する。
pub fn render_repair_panel(
    panel: &RepairPanelState,
    config: RepairPanelConfig,
    cx: &mut Context<BaseEditor>,
) -> SidebarPanel {
    let theme = cx.theme();

    let report_elem = if let Some(rep) = &panel.report {
        let mut logs_col = v_flex().gap_1().w_full();
        for log in &rep.logs {
            let (badge_bg, badge_fg) = match log.level {
                RepairLogLevel::Info => (rgb(0xe1f5fe), rgb(0x0277bd)),
                RepairLogLevel::Warning => (rgb(0xfff8e1), rgb(0xf57f17)),
                RepairLogLevel::Repaired => (rgb(0xe8f5e9), rgb(0x2e7d32)),
                RepairLogLevel::Removed => (rgb(0xfbe9e7), rgb(0xd84315)),
            };
            logs_col = logs_col.child(
                h_flex()
                    .gap_1()
                    .items_start()
                    .child(
                        div()
                            .px_1()
                            .rounded_xs()
                            .bg(badge_bg)
                            .text_color(badge_fg)
                            .text_sm()
                            .child(log.level.as_str()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.foreground)
                            .child(log.message.clone()),
                    ),
            );
        }

        v_flex()
            .gap_2()
            .p_2()
            .rounded_sm()
            .bg(rgb(0xf9f9f9))
            .border_1()
            .border_color(rgb(0xeeeeee))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_sm()
                    .text_color(rgb(0x2e7d32))
                    .child(rep.summary_text()),
            )
            .child(
                div()
                    .id(config.logs_list_id)
                    .max_h(px(160.0))
                    .overflow_y_scroll()
                    .child(logs_col),
            )
    } else {
        v_flex()
    };

    let file_input = panel.file_path_input.clone();
    let on_pick_path = config.on_pick_path;
    let on_pick_bytes = config.on_pick_bytes;
    let on_select_mode = config.on_select_mode;
    let on_execute = config.on_execute;

    let mut mode_col = v_flex()
        .gap_2()
        .child(div().font_weight(FontWeight::SEMIBOLD).text_sm().child(config.mode_label));
    for opt in config.modes {
        let mode = opt.mode;
        let selected = panel.mode == mode;
        mode_col = mode_col
            .child(radio_group_row(
                "",
                vec![
                    radio_button(
                        opt.id,
                        selected,
                        false,
                        opt.label,
                        cx.listener(move |this, _, _, cx| on_select_mode(this, mode, cx)),
                    )
                    .into_any_element(),
                ],
            ))
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(opt.description),
            );
    }

    let body = v_flex()
        .gap_3()
        .p_3()
        .w_full()
        .child(
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(config.description),
        )
        .child(text_field_row(
            config.file_label,
            text_field(&file_input)
                .full_width()
                .path_picker(
                    config.browse_btn_id,
                    PathMode::File,
                    subset_filters(config.filter_key, config.picker_subset),
                    cx,
                    move |this, path, window, cx| on_pick_path(this, path, window, cx),
                )
                .web_bytes_picker(move |this, name, bytes, window, cx| {
                    on_pick_bytes(this, name, bytes, window, cx)
                }),
        ))
        .child(mode_col)
        .when_some(panel.status_message.as_ref(), |this, msg| {
            this.child(
                div()
                    .p_2()
                    .rounded_xs()
                    .bg(rgb(0xe8f5e9))
                    .text_color(rgb(0x2e7d32))
                    .text_sm()
                    .child(msg.clone()),
            )
        })
        .when_some(panel.error_message.as_ref(), |this, err| {
            this.child(
                div()
                    .p_2()
                    .rounded_xs()
                    .bg(rgb(0xffebee))
                    .text_color(rgb(0xc62828))
                    .text_sm()
                    .child(err.clone()),
            )
        })
        .child(report_elem)
        .into_any_element();

    let panel_terminal_actions = action_bar()
        .action(
            ActionDefinition::new(config.execute_btn_id, config.execute_label, ActionButtonKind::Primary)
                .on_click(cx.listener(move |this, _, window, cx| on_execute(this, window, cx))),
        )
        .action(dialog_cancel_definition(cx));

    SidebarPanel::with_footer(config.title, body, panel_terminal_actions)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{DamagedFileSlot, damaged_file, note_open_failed, note_opened};

    #[test]
    fn damaged_file_registry_isolates_document_and_workbook_slots() {
        let doc = Path::new("/tmp/broken_607.docx");
        let wb = Path::new("/tmp/broken_607.xlsx");
        let other = Path::new("/tmp/broken_607.txt");

        // Wrong extension is ignored for each slot.
        note_open_failed(DamagedFileSlot::Document, wb);
        note_open_failed(DamagedFileSlot::Document, other);
        note_open_failed(DamagedFileSlot::Workbook, doc);
        note_open_failed(DamagedFileSlot::Workbook, other);

        note_open_failed(DamagedFileSlot::Document, doc);
        assert_eq!(damaged_file(DamagedFileSlot::Document).as_deref(), Some(doc));
        note_open_failed(DamagedFileSlot::Workbook, wb);
        assert_eq!(damaged_file(DamagedFileSlot::Workbook).as_deref(), Some(wb));

        // Opening a different path does not clear the recorded damaged path.
        note_opened(DamagedFileSlot::Document, Path::new("/tmp/other.docx"));
        assert_eq!(damaged_file(DamagedFileSlot::Document).as_deref(), Some(doc));

        // Opening the same path clears only its slot.
        note_opened(DamagedFileSlot::Document, doc);
        assert_eq!(damaged_file(DamagedFileSlot::Document), None);
        assert_eq!(damaged_file(DamagedFileSlot::Workbook).as_deref(), Some(wb));

        note_opened(DamagedFileSlot::Workbook, wb);
        assert_eq!(damaged_file(DamagedFileSlot::Workbook), None);
    }
}
