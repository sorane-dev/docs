// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

use crate::ext::*;
use crate::shell::{
    editor::SlideEditor,
    variant_input::{VariantInputActions, is_one_character},
};
use gpui_kit::*;

fn selected_character(
    edit: &super::cell_edit::CellEdit,
) -> Option<(std::ops::Range<usize>, String)> {
    let range = edit.selection()?;
    if edit.marked.is_some()
        || range.len() > 4
        || super::cell_edit::snap_to_clusters(&edit.text, range.clone()) != range
    {
        return None;
    }
    let utf16: Vec<u16> = edit
        .text
        .encode_utf16()
        .skip(range.start)
        .take(range.len())
        .collect();
    let value = String::from_utf16(&utf16).ok()?;
    is_one_character(&value).then_some((range, value))
}

#[ibis_office_macros::editor_ext(VariantInput)]
impl SlideEditor {
    pub fn open_variant_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let word = if let Some(edit) = self.cell_edit() {
            selected_character(edit).map(|(_, value)| value)
        } else {
            self.current_cell().and_then(|(col, row)| {
                let (_, sheet) = self.current_sheet()?;
                let cell = sheet.cell(row, col)?;
                if let ibis_doc_model::CellValue::Text(value) = &cell.value {
                    return is_one_character(value).then(|| value.clone());
                }
                None
            })
        }
        .unwrap_or_default();
        self.wb_mut().close_settings();
        self.show_variant_input(
            word,
            VariantInputActions {
                selected: |editor, _, _| {
                    editor
                        .cell_edit()
                        .and_then(selected_character)
                        .map(|(_, word)| word)
                },
                insert: |editor, text, replace, window, cx| {
                    editor.insert_variant_input(text, replace, window, cx)
                },
            },
            window,
            cx,
        );
    }

    pub fn insert_variant_input(
        &mut self,
        sequence: &str,
        replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only() {
            return;
        }
        if replace && self.cell_edit().and_then(selected_character).is_none() {
            return;
        }
        if self.cell_edit().is_none() {
            self.begin_cell_edit(crate::shell::edit_mode::EditMode::Edit, true, cx);
        }
        if let Some(edit) = self.cell_edit() {
            if edit.marked.is_some() {
                return;
            }
            let range = if replace {
                self.cell_edit()
                    .and_then(selected_character)
                    .map(|(range, _)| range)
            } else {
                Some(edit.caret..edit.caret)
            };
            self.cell_replace(range, sequence, None, cx);
            self.focus_handle.focus(window, cx);
        }
    }
}

#[cfg(all(
    feature = "scenarios",
    any(target_os = "macos", target_os = "linux", windows)
))]
pub(crate) fn insert_and_reopen_scenario() {
    use crate::scenarios::SheetSteps;
    use crate::shell::scenario::{Scenario, button_probe};
    use ibis_doc_model::{CellValue, sheet_calc::sheet_of_slide};

    let fixture = tempfile::tempdir().unwrap();
    let workbook = fixture.path().join("blank-target.xlsx");
    std::fs::write(
        &workbook,
        ibis_formats::csv::workbook_from("中\n", "Sheet1").unwrap(),
    )
    .unwrap();
    let mut scenario = Scenario::open(workbook.to_str().unwrap());
    scenario.size(1200., 720.);
    scenario.click_cell("A1");
    let probe = button_probe::Probe::new();
    let open = scenario.with(|editor, _| {
        editor
            .menu_bar_menus()
            .find_mut("sidebar.variant-input")
            .and_then(|item| item.handler.clone())
            .expect("Variant input is in the Window menu")
    });
    scenario.update(|editor, window, cx| open(editor, window, cx));
    let review = std::env::var_os("IBIS_GJS_MAPPING_REVIEW")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            let path = fixture.path().join("review.json");
            std::fs::write(
                &path,
                serde_json::json!({
                    "version": 1,
                    "rows": [{
                        "id": "GJ000008", "source": 0x100007, "after": "u4e2d-ue0102",
                        "codepoints": [0x4e2d, 0xe0102],
                    }],
                })
                .to_string(),
            )
            .unwrap();
            path
        });
    button_probe::click(&mut scenario, "variant-input-open");
    scenario.answer_path_prompt(|_| Some(vec![review.clone()]));
    scenario.settle();
    scenario.with(|editor, _| {
        assert!(
            editor
                .variant_input
                .as_ref()
                .unwrap()
                .file_name
                .is_some()
        )
    });
    scenario.click_cell("B1");
    scenario.screenshot("variant-input");
    button_probe::click(&mut scenario, "variant-input-0");
    scenario.key("enter");
    let value = CellValue::Text("中\u{e0102}".into());
    assert_eq!(scenario.value("B1"), value);
    scenario.menu("edit.undo");
    assert_ne!(scenario.value("B1"), value);
    scenario.menu("edit.redo");
    assert_eq!(scenario.value("B1"), value);
    scenario.click_cell("A1");
    scenario.key("f2");
    scenario.key("shift-left");
    scenario.update(|editor, window, cx| open(editor, window, cx));
    button_probe::click(&mut scenario, "variant-input-open");
    scenario.answer_path_prompt(|_| Some(vec![review]));
    button_probe::click(&mut scenario, "variant-input-selection");
    button_probe::click(&mut scenario, "variant-replace-0");
    scenario.key("enter");
    assert_eq!(scenario.value("A1"), value);
    scenario.save_as("variant-input.xlsx");
    let saved = scenario.reopen();
    let sheet = saved.slides.iter().find_map(sheet_of_slide).unwrap();
    assert_eq!(sheet.cell(0, 1).unwrap().value, value);
    assert_eq!(sheet.cell(0, 0).unwrap().value, value);
    drop(probe);
}
