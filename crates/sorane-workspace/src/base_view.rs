// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Live Base View UI state and rendering for `SoraneWorkspace`.
//!
//! Displays Markdown notes, PDFs, Excel/Word/PowerPoint files, CSVs, XMLs, and VCs
//! in a single filterable, sortable table with sidecar metadata editing and one-click
//! `.xlsx` export.

use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, input::{Input, InputState}, v_flex};
use gpui_kit::*;
use ibis_formats::base_view::{
    BaseObjectKind, BaseSortSpec, BaseViewLayout, BaseViewResult, BaseViewSpec,
    DataHealthIssueKind, PropertyCrosswalk, SortDirection, VaultObjectRecord,
    default_column_label, evaluate_base_view_with_taxonomy, group_base_rows,
    suggest_board_group_key, suggest_property_merges, synthesize_instant_base,
};

use crate::workspace::SoraneWorkspace;

/// Evaluated SQL preview table rendered inside the Live Base SQL panel.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_family = "wasm"))]
#[derive(Clone, Debug, Default)]
pub struct VaultSqlPreview {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub truncated: bool,
    pub error: Option<String>,
}

/// Interactive state for the Live Base View panel inside [`SoraneWorkspace`].
pub struct BaseViewUiState {
    pub open: bool,
    pub full_width: bool,
    pub show_health_panel: bool,
    pub show_ai_extract_panel: bool,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_family = "wasm"))]
    pub show_sql_panel: bool,
    pub selected_view_path: Option<String>,
    pub layout: BaseViewLayout,
    pub group_by: Option<String>,
    pub kind_filter: Option<BaseObjectKind>,
    pub sort_key: String,
    pub sort_dir: SortDirection,
    pub search_input: Entity<InputState>,
    pub ai_extract_json_input: Entity<InputState>,
    pub ai_extract_plan: Option<ibis_formats::base_view::ExtractionDiffPlan>,
    pub ai_extract_error: Option<String>,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_family = "wasm"))]
    pub sql_input: Entity<InputState>,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_family = "wasm"))]
    pub sql_result: Option<VaultSqlPreview>,
    pub selected_row_path: Option<String>,
    pub bulk_selected_paths: std::collections::BTreeSet<String>,
    pub sidecar_status_input: Entity<InputState>,
    pub sidecar_topic_input: Entity<InputState>,
    pub sidecar_tags_input: Entity<InputState>,
    pub custom_prop_key_input: Entity<InputState>,
    pub custom_prop_val_input: Entity<InputState>,
    pub status_message: Option<String>,
}

impl BaseViewUiState {
    pub fn new(window: &mut Window, cx: &mut Context<SoraneWorkspace>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("タイトル・タグ・プロパティ・パスで絞込…")
        });
        let ai_extract_json_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("AI の抽出提案 JSON（```json ... ``` も可）を貼り付けてプレビュー…")
        });
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_family = "wasm"))]
        let sql_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder("SELECT * FROM vault_objects / vault_props / vault_entities …");
            st.set_value(
                "SELECT e.canonical_label, COUNT(DISTINCT e.path) AS docs, SUM(p.value_num) AS total_amount FROM vault_entities e LEFT JOIN vault_props p ON p.path = e.path AND p.key = 'amount' GROUP BY e.canonical_label ORDER BY docs DESC",
                window,
                cx,
            );
            st
        });
        let sidecar_status_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("例: 精読中 / 引用済 / 未読"));
        let sidecar_topic_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("例: Dynamic Ontology"));
        let sidecar_tags_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("例: research, reference"));
        let custom_prop_key_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("任意キー (例: vendor, amount)"));
        let custom_prop_val_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("値 (空欄で削除)"));
        Self {
            open: false,
            full_width: false,
            show_health_panel: false,
            show_ai_extract_panel: false,
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_family = "wasm"))]
            show_sql_panel: false,
            selected_view_path: None,
            layout: BaseViewLayout::Table,
            group_by: None,
            kind_filter: None,
            sort_key: "updated_at".to_owned(),
            sort_dir: SortDirection::Desc,
            search_input,
            ai_extract_json_input,
            ai_extract_plan: None,
            ai_extract_error: None,
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_family = "wasm"))]
            sql_input,
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_family = "wasm"))]
            sql_result: None,
            selected_row_path: None,
            bulk_selected_paths: std::collections::BTreeSet::new(),
            sidecar_status_input,
            sidecar_topic_input,
            sidecar_tags_input,
            custom_prop_key_input,
            custom_prop_val_input,
            status_message: None,
        }
    }

    pub fn toggle_sort(&mut self, key: &str) {
        if self.sort_key == key {
            self.sort_dir = match self.sort_dir {
                SortDirection::Asc => SortDirection::Desc,
                SortDirection::Desc => SortDirection::Asc,
            };
        } else {
            self.sort_key = key.to_owned();
            self.sort_dir = SortDirection::Asc;
        }
    }

    pub fn effective_spec(
        &self,
        views: &[BaseViewSpec],
        objects: &[VaultObjectRecord],
        crosswalk: Option<&PropertyCrosswalk>,
    ) -> BaseViewSpec {
        let mut spec = self
            .selected_view_path
            .as_deref()
            .and_then(|p| views.iter().find(|v| v.path == p))
            .cloned()
            .unwrap_or_else(|| synthesize_instant_base(objects, crosswalk));
        spec.layout = self.layout;
        if let Some(gb) = &self.group_by {
            spec.group_by = Some(gb.clone());
        }
        if let Some(kind) = self.kind_filter {
            spec.source.kinds = vec![kind];
        }
        spec.sort = vec![BaseSortSpec {
            key: self.sort_key.clone(),
            dir: self.sort_dir,
        }];
        spec
    }
}

/// Evaluate the current Base View against the loaded Vault objects.
pub fn evaluate_workspace_base(
    state: &BaseViewUiState,
    objects: &[VaultObjectRecord],
    views: &[BaseViewSpec],
    crosswalk: Option<&PropertyCrosswalk>,
    search_text: &str,
    taxonomy: Option<&ibis_formats::classification_taxonomy::ClassificationTaxonomy>,
) -> BaseViewResult {
    let spec = state.effective_spec(views, objects, crosswalk);
    evaluate_base_view_with_taxonomy(objects, &spec, crosswalk, search_text, taxonomy)
}

/// Render the Live Base View pane.
pub fn render_live_base_view(
    ws: &SoraneWorkspace,
    cx: &mut Context<SoraneWorkspace>,
) -> AnyElement {
    let theme = cx.theme().clone();
    let Some(vault) = ws.vault.as_ref() else {
        return v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p_6()
            .gap_3()
            .items_center()
            .justify_center()
            .bg(theme.background)
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .child("Live Base View"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Vault フォルダを開くと、PDF・Markdown・XLSX・CSV を 1 枚の表として横断管理できます。"),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .id("base-open-vault-btn")
                            .px_3()
                            .py_1()
                            .rounded(px(6.))
                            .bg(theme.accent)
                            .text_xs()
                            .text_color(theme.accent_foreground)
                            .cursor_pointer()
                            .child("フォルダを開く")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pick_vault_folder(window, cx);
                            })),
                    )
                    .child(
                        div()
                            .id("base-open-sample-vault-btn")
                            .px_3()
                            .py_1()
                            .rounded(px(6.))
                            .bg(theme.secondary)
                            .hover(|h| h.bg(theme.list_hover))
                            .text_xs()
                            .text_color(theme.foreground)
                            .cursor_pointer()
                            .child("サンプル Vault を試す")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_sample_vault_demo(window, cx);
                            })),
                    ),
            )
            .into_any_element();
    };

    let objects = vault.base_objects();
    let views = vault.base_views();
    let crosswalk = vault.merged_crosswalk();
    let search_text = ws.base_view.search_input.read(cx).value().to_string();
    let result = evaluate_workspace_base(
        &ws.base_view,
        objects,
        views,
        crosswalk,
        &search_text,
        Some(vault.classification_taxonomy()),
    );
    let health = vault.data_health();

    // Header toolbar: title, view selector, health badge, save view, width toggle, XLSX export, close
    let mut header = h_flex()
        .w_full()
        .px_3()
        .py_2()
        .gap_2()
        .items_center()
        .justify_between()
        .bg(theme.title_bar)
        .border_b_1()
        .border_color(theme.border);

    let mut title_group = h_flex().gap_2().items_center().min_w_0();
    title_group = title_group
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.foreground)
                .child(format!("📊 {}", result.title)),
        )
        .child(
            div()
                .px_1p5()
                .py(px(1.))
                .rounded(px(4.))
                .bg(theme.secondary)
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("{} / {} 件", result.rows.len(), result.total_objects)),
        )
        .child(
            h_flex()
                .gap(px(2.))
                .items_center()
                .child(
                    div()
                        .id("base-step-prev-btn")
                        .px_1p5()
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(theme.secondary)
                        .hover(|h| h.bg(theme.list_hover))
                        .cursor_pointer()
                        .text_xs()
                        .text_color(theme.foreground)
                        .child("↑")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.step_base_row_selection(-1, window, cx);
                        })),
                )
                .child(
                    div()
                        .id("base-step-next-btn")
                        .px_1p5()
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(theme.secondary)
                        .hover(|h| h.bg(theme.list_hover))
                        .cursor_pointer()
                        .text_xs()
                        .text_color(theme.foreground)
                        .child("↓")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.step_base_row_selection(1, window, cx);
                        })),
                ),
        );

    if !views.is_empty() {
        let all_active = ws.base_view.selected_view_path.is_none();
        title_group = title_group.child(
            div()
                .id("base-view-all-btn")
                .px_2()
                .py(px(2.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_xs()
                .bg(if all_active { theme.accent } else { theme.secondary })
                .text_color(if all_active {
                    theme.accent_foreground
                } else {
                    theme.foreground
                })
                .child("すべて")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.base_view.selected_view_path = None;
                    cx.notify();
                })),
        );
        for (idx, v) in views.iter().take(4).enumerate() {
            let active = ws.base_view.selected_view_path.as_deref() == Some(v.path.as_str());
            let vpath = v.path.clone();
            title_group = title_group.child(
                div()
                    .id(ElementId::Name(format!("base-view-tab-{idx}").into()))
                    .role(Role::Tab)
                    .aria_selected(active)
                    .aria_label(v.title.clone())
                    .px_2()
                    .py(px(2.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_xs()
                    .bg(if active { theme.accent } else { theme.secondary })
                    .text_color(if active {
                        theme.accent_foreground
                    } else {
                        theme.foreground
                    })
                    .child(v.title.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.base_view.selected_view_path = Some(vpath.clone());
                        cx.notify();
                    })),
            );
        }
    }

    let health_label = if health.issue_count == 0 {
        "✓ 健全".to_owned()
    } else {
        format!("⚠ 健全性 ({})", health.issue_count)
    };
    let action_group = h_flex()
        .gap_1p5()
        .items_center()
        .child(
            div()
                .id("base-health-toggle-btn")
                .px_2()
                .py(px(3.))
                .rounded(px(4.))
                .bg(if ws.base_view.show_health_panel {
                    theme.accent
                } else {
                    theme.secondary
                })
                .hover(|h| h.bg(theme.list_hover))
                .cursor_pointer()
                .text_xs()
                .text_color(if ws.base_view.show_health_panel {
                    theme.accent_foreground
                } else {
                    theme.foreground
                })
                .child(health_label)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.base_view.show_health_panel = !this.base_view.show_health_panel;
                    cx.notify();
                })),
        )
        .child(
            div()
                .id("base-ai-extract-toggle-btn")
                .px_2()
                .py(px(3.))
                .rounded(px(4.))
                .bg(if ws.base_view.show_ai_extract_panel {
                    theme.accent
                } else {
                    theme.secondary
                })
                .hover(|h| h.bg(theme.list_hover))
                .cursor_pointer()
                .text_xs()
                .text_color(if ws.base_view.show_ai_extract_panel {
                    theme.accent_foreground
                } else {
                    theme.foreground
                })
                .child("✨ AI整理")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.base_view.show_ai_extract_panel = !this.base_view.show_ai_extract_panel;
                    cx.notify();
                })),
        )
        .child(
            div()
                .id("base-save-view-btn")
                .px_2()
                .py(px(3.))
                .rounded(px(4.))
                .bg(theme.secondary)
                .hover(|h| h.bg(theme.list_hover))
                .cursor_pointer()
                .text_xs()
                .text_color(theme.foreground)
                .child("ビュー保存")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.save_current_base_view(window, cx);
                })),
        )
        .child(
            div()
                .id("base-export-report-btn")
                .px_2()
                .py(px(3.))
                .rounded(px(4.))
                .bg(theme.secondary)
                .hover(|h| h.bg(theme.list_hover))
                .cursor_pointer()
                .text_xs()
                .text_color(theme.foreground)
                .child("レポート")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.export_active_base_markdown_report(window, cx);
                })),
        )
        .child(
            div()
                .id("base-export-marp-btn")
                .px_2()
                .py(px(3.))
                .rounded(px(4.))
                .bg(theme.secondary)
                .hover(|h| h.bg(theme.list_hover))
                .cursor_pointer()
                .text_xs()
                .text_color(theme.foreground)
                .child("スライド")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.export_active_base_marp_deck(window, cx);
                })),
        )
        .child(
            div()
                .id("base-export-xlsx-btn")
                .px_2()
                .py(px(3.))
                .rounded(px(4.))
                .bg(theme.secondary)
                .hover(|h| h.bg(theme.list_hover))
                .cursor_pointer()
                .text_xs()
                .text_color(theme.foreground)
                .child("XLSX")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.export_active_base_to_xlsx(window, cx);
                })),
        )
        .child(
            div()
                .id("base-export-jsonld-btn")
                .px_2()
                .py(px(3.))
                .rounded(px(4.))
                .bg(theme.secondary)
                .hover(|h| h.bg(theme.list_hover))
                .cursor_pointer()
                .text_xs()
                .text_color(theme.foreground)
                .child("JSON-LD")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.export_active_ontology_jsonld(window, cx);
                })),
        );
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_family = "wasm"))]
    let action_group = action_group.child(
        div()
            .id("base-sql-toggle-btn")
            .px_2()
            .py(px(3.))
            .rounded(px(4.))
            .bg(if ws.base_view.show_sql_panel {
                theme.accent
            } else {
                theme.secondary
            })
            .hover(|h| h.bg(theme.list_hover))
            .cursor_pointer()
            .text_xs()
            .text_color(if ws.base_view.show_sql_panel {
                theme.accent_foreground
            } else {
                theme.foreground
            })
            .child("SQL")
            .on_click(cx.listener(|this, _, _, cx| {
                this.base_view.show_sql_panel = !this.base_view.show_sql_panel;
                cx.notify();
            })),
    );
    let action_group = action_group
        .child(
            div()
                .id("base-toggle-width-btn")
                .px_2()
                .py(px(3.))
                .rounded(px(4.))
                .bg(theme.secondary)
                .hover(|h| h.bg(theme.list_hover))
                .cursor_pointer()
                .text_xs()
                .text_color(theme.foreground)
                .child(if ws.base_view.full_width { "並置" } else { "全幅" })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.base_view.full_width = !this.base_view.full_width;
                    cx.notify();
                })),
        )
        .child(
            div()
                .id("base-close-btn")
                .px_1p5()
                .py(px(3.))
                .rounded(px(4.))
                .hover(|h| h.bg(theme.list_hover))
                .cursor_pointer()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("✕")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.base_view.open = false;
                    cx.notify();
                })),
        );

    header = header.child(title_group).child(action_group);

    // Filter bar: search input + kind chips
    let kind_chips: &[(Option<BaseObjectKind>, &str)] = &[
        (None, "すべて"),
        (Some(BaseObjectKind::Pdf), "PDF"),
        (Some(BaseObjectKind::Markdown), "MD"),
        (Some(BaseObjectKind::Xlsx), "XLSX"),
        (Some(BaseObjectKind::Csv), "CSV"),
        (Some(BaseObjectKind::Docx), "DOCX"),
        (Some(BaseObjectKind::Xml), "XML"),
        (Some(BaseObjectKind::Credential), "VC"),
    ];
    let mut chip_row = h_flex().gap_1().flex_wrap().items_center();
    for (idx, (kind_opt, label)) in kind_chips.iter().enumerate() {
        let active = ws.base_view.kind_filter == *kind_opt;
        let k = *kind_opt;
        chip_row = chip_row.child(
            div()
                .id(ElementId::Name(format!("base-kind-chip-{idx}").into()))
                .px_2()
                .py(px(2.))
                .rounded(px(10.))
                .cursor_pointer()
                .text_xs()
                .bg(if active { theme.accent } else { theme.secondary })
                .text_color(if active {
                    theme.accent_foreground
                } else {
                    theme.foreground
                })
                .child(*label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.base_view.kind_filter = k;
                    cx.notify();
                })),
        );
    }

    let default_board_group = suggest_board_group_key(objects, crosswalk);
    let layout_choices: &[(BaseViewLayout, &str)] = &[
        (BaseViewLayout::Table, "表"),
        (BaseViewLayout::Cards, "カード"),
        (BaseViewLayout::Board, "ボード"),
    ];
    let mut layout_row = h_flex().gap_1().items_center().flex_wrap().child(
        div()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child("表示:"),
    );
    for (idx, (lay, label)) in layout_choices.iter().enumerate() {
        let active = ws.base_view.layout == *lay;
        let target_layout = *lay;
        let fallback_group = default_board_group.clone();
        layout_row = layout_row.child(
            div()
                .id(ElementId::Name(format!("base-layout-btn-{idx}").into()))
                .px_2()
                .py(px(2.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_xs()
                .bg(if active { theme.accent } else { theme.secondary })
                .text_color(if active {
                    theme.accent_foreground
                } else {
                    theme.foreground
                })
                .child(*label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.base_view.layout = target_layout;
                    if target_layout == BaseViewLayout::Board && this.base_view.group_by.is_none()
                    {
                        this.base_view.group_by = Some(fallback_group.clone());
                    }
                    cx.notify();
                })),
        );
    }

    layout_row = layout_row.child(
        div()
            .pl_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child("グループ:"),
    );
    let group_choices: &[(Option<&str>, &str)] = &[
        (None, "なし"),
        (Some("status"), "ステータス"),
        (Some("topic"), "トピック"),
        (Some("kind"), "種別"),
    ];
    for (idx, (gb_opt, label)) in group_choices.iter().enumerate() {
        let active = ws.base_view.group_by.as_deref() == *gb_opt;
        let gb_owned = gb_opt.map(str::to_owned);
        layout_row = layout_row.child(
            div()
                .id(ElementId::Name(format!("base-group-chip-{idx}").into()))
                .px_1p5()
                .py(px(2.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_xs()
                .bg(if active { theme.accent } else { theme.secondary })
                .text_color(if active {
                    theme.accent_foreground
                } else {
                    theme.foreground
                })
                .child(*label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.base_view.group_by = gb_owned.clone();
                    cx.notify();
                })),
        );
    }

    let suggestions = suggest_property_merges(objects, crosswalk);
    let mut filter_bar = v_flex()
        .w_full()
        .px_3()
        .py_2()
        .gap_1p5()
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.background)
        .child(Input::new(&ws.base_view.search_input).small())
        .child(chip_row)
        .child(layout_row);

    if !suggestions.is_empty() {
        let mut cw_row = h_flex().gap_1().flex_wrap().items_center().child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("語彙統合提案:"),
        );
        for (idx, cand) in suggestions.iter().take(4).enumerate() {
            let alias = cand.alias_key.clone();
            let canonical = cand.canonical_key.clone();
            let label = default_column_label(&canonical).to_owned();
            cw_row = cw_row.child(
                div()
                    .id(ElementId::Name(format!("base-cw-suggest-{idx}").into()))
                    .px_2()
                    .py(px(2.))
                    .rounded(px(4.))
                    .bg(theme.secondary)
                    .hover(|h| h.bg(theme.accent).text_color(theme.accent_foreground))
                    .cursor_pointer()
                    .text_xs()
                    .text_color(theme.foreground)
                    .child(format!(
                        "{} → {} ({}件)",
                        cand.alias_key, cand.canonical_key, cand.affected_count
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.accept_crosswalk_suggestion(
                            &canonical,
                            &alias,
                            Some(&label),
                            window,
                            cx,
                        );
                    })),
            );
        }
        filter_bar = filter_bar.child(cw_row);
    }

    if ws.base_view.show_health_panel {
        let mut health_box = v_flex()
            .w_full()
            .p_2()
            .gap_1()
            .rounded(px(6.))
            .bg(theme.title_bar)
            .border_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .child(format!(
                                "データ健全性監査 — ドリフト:{} / 表記ゆれ:{} / 鮮度低下:{} / 孤立サイドカー:{} / 未分類機密:{}",
                                health.drift_count,
                                health.variant_count,
                                health.stale_count,
                                health.orphan_sidecar_count,
                                health.unclassified_sensitive_count
                            )),
                    ),
            );
        if health.issues.is_empty() {
            health_box = health_box.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("検出された問題はありません。スキーマ・表記・サイドカーともに健全です。"),
            );
        } else {
            for (idx, issue) in health.issues.iter().take(8).enumerate() {
                let mut row = h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .px_1p5()
                    .py_1()
                    .rounded(px(4.))
                    .bg(theme.background);
                let text_col = v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.foreground)
                            .truncate()
                            .child(issue.summary.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(issue.suggestion.clone()),
                    );
                row = row.child(text_col);

                if issue.kind == DataHealthIssueKind::SchemaDrift {
                    if let (Some(alias), Some(canonical)) =
                        (issue.alias_key.clone(), issue.canonical_key.clone())
                    {
                        let label = default_column_label(&canonical).to_owned();
                        row = row.child(
                            div()
                                .id(ElementId::Name(format!("base-health-merge-{idx}").into()))
                                .px_2()
                                .py(px(2.))
                                .rounded(px(4.))
                                .bg(theme.accent)
                                .text_xs()
                                .text_color(theme.accent_foreground)
                                .cursor_pointer()
                                .child("統合")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.accept_crosswalk_suggestion(
                                        &canonical,
                                        &alias,
                                        Some(&label),
                                        window,
                                        cx,
                                    );
                                })),
                        );
                    }
                } else if issue.kind == DataHealthIssueKind::EntityVariant {
                    if let (Some(cid), Some(label)) = (
                        issue.entity_canonical_id.clone(),
                        issue.entity_canonical_label.clone(),
                    ) {
                        row = row.child(
                            div()
                                .id(ElementId::Name(format!("base-health-unify-{idx}").into()))
                                .px_2()
                                .py(px(2.))
                                .rounded(px(4.))
                                .bg(theme.accent)
                                .text_xs()
                                .text_color(theme.accent_foreground)
                                .cursor_pointer()
                                .child("統一")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.unify_entity_variant_issue(&cid, &label, window, cx);
                                })),
                        );
                    }
                } else if issue.kind == DataHealthIssueKind::UnclassifiedSensitive {
                    if let Some(target_path) = issue.path.clone() {
                        row = row.child(
                            div()
                                .id(ElementId::Name(format!("base-health-classify-{idx}").into()))
                                .px_2()
                                .py(px(2.))
                                .rounded(px(4.))
                                .bg(theme.accent)
                                .text_xs()
                                .text_color(theme.accent_foreground)
                                .cursor_pointer()
                                .child("社外秘付与")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.apply_classification_tag_to_object(
                                        &target_path,
                                        "社外秘",
                                        window,
                                        cx,
                                    );
                                })),
                        );
                    }
                } else if let Some(target_path) = issue.path.clone() {
                    row = row.child(
                        div()
                            .id(ElementId::Name(format!("base-health-open-{idx}").into()))
                            .px_2()
                            .py(px(2.))
                            .rounded(px(4.))
                            .bg(theme.secondary)
                            .hover(|h| h.bg(theme.list_hover))
                            .text_xs()
                            .text_color(theme.foreground)
                            .cursor_pointer()
                            .child("開く")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_base_row_and_open(&target_path, window, cx);
                            })),
                    );
                }
                health_box = health_box.child(row);
            }
        }
        filter_bar = filter_bar.child(health_box);
    }

    if ws.base_view.show_ai_extract_panel {
        let effective_spec = ws.base_view.effective_spec(views, objects, crosswalk);
        let bundle = ibis_formats::base_view::build_extraction_schema_bundle_with_taxonomy(
            objects,
            &effective_spec,
            crosswalk,
            None,
            20,
            Some(vault.classification_taxonomy()),
        );
        let summary_text = if bundle.skipped_external_ai_blocked > 0 {
            format!(
                "✨ AI サイドカー整理 — 候補: {} 件 / 外部AI禁止で自動除外: {} 件 / 対象属性: {} 種",
                bundle.candidates.len(),
                bundle.skipped_external_ai_blocked,
                bundle.fields.len()
            )
        } else {
            format!(
                "✨ AI サイドカー整理 — 候補: {} 件 / 対象属性: {} 種",
                bundle.candidates.len(),
                bundle.fields.len()
            )
        };
        let mut ai_box = v_flex()
            .w_full()
            .p_2()
            .gap_1p5()
            .rounded(px(6.))
            .bg(theme.title_bar)
            .border_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .child(summary_text),
                    )
                    .child(
                        div()
                            .id("base-ai-copy-prompt-btn")
                            .px_2()
                            .py(px(2.))
                            .rounded(px(4.))
                            .bg(theme.secondary)
                            .hover(|h| h.bg(theme.list_hover))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(theme.foreground)
                            .child("抽出プロンプトをコピー")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.copy_vault_ai_extraction_prompt(cx);
                            })),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_1p5()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.))
                            .child(Input::new(&ws.base_view.ai_extract_json_input).small()),
                    )
                    .child(
                        div()
                            .id("base-ai-preview-btn")
                            .px_2p5()
                            .py_1()
                            .rounded(px(4.))
                            .bg(theme.accent)
                            .text_xs()
                            .text_color(theme.accent_foreground)
                            .cursor_pointer()
                            .child("差分プレビュー")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.preview_vault_ai_extraction(cx);
                            })),
                    ),
            );

        if let Some(err) = &ws.base_view.ai_extract_error {
            ai_box = ai_box.child(
                div()
                    .text_xs()
                    .text_color(theme.danger)
                    .child(format!("解析エラー: {err}")),
            );
        }

        if let Some(plan) = &ws.base_view.ai_extract_plan {
            let mut plan_hdr = h_flex()
                .w_full()
                .justify_between()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.foreground)
                        .child(format!(
                            "差分プレビュー: 対象 {} ファイル / 変更 {} 項目（上書き {} 件）",
                            plan.actionable_docs, plan.total_field_changes, plan.overwrite_count
                        )),
                );
            let mut btns = h_flex().gap_1().items_center();
            if plan.actionable_docs > 0 {
                btns = btns.child(
                    div()
                        .id("base-ai-apply-btn")
                        .px_2()
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(theme.accent)
                        .text_xs()
                        .text_color(theme.accent_foreground)
                        .cursor_pointer()
                        .child(format!("承認して一括適用 ({}件)", plan.actionable_docs))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.apply_vault_ai_extraction_plan(window, cx);
                        })),
                );
            }
            btns = btns.child(
                div()
                    .id("base-ai-discard-btn")
                    .px_2()
                    .py(px(2.))
                    .rounded(px(4.))
                    .bg(theme.secondary)
                    .hover(|h| h.bg(theme.list_hover))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .cursor_pointer()
                    .child("破棄")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.base_view.ai_extract_plan = None;
                        this.base_view.ai_extract_error = None;
                        cx.notify();
                    })),
            );
            plan_hdr = plan_hdr.child(btns);
            ai_box = ai_box.child(plan_hdr);

            let mut diff_list = v_flex()
                .id("base-ai-diff-scroll")
                .w_full()
                .max_h(px(150.))
                .overflow_y_scroll()
                .gap_1();
            for doc in plan.docs.iter().take(20) {
                let changes: String = doc
                    .diffs
                    .iter()
                    .map(|d| {
                        let before = d
                            .before
                            .as_ref()
                            .map(|v| v.display_text())
                            .unwrap_or_else(|| "(空)".to_owned());
                        format!("{}: {} → {}", d.key, before, d.after.display_text())
                    })
                    .collect::<Vec<_>>()
                    .join(" / ");
                let target_badge = if doc.is_sidecar { "sidecar" } else { "frontmatter" };
                diff_list = diff_list.child(
                    v_flex()
                        .w_full()
                        .px_1p5()
                        .py_1()
                        .rounded(px(4.))
                        .bg(theme.background)
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .truncate()
                                .child(format!("{} [{}]", doc.path, target_badge)),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(changes),
                        ),
                );
            }
            ai_box = ai_box.child(diff_list);
        }

        filter_bar = filter_bar.child(ai_box);
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_family = "wasm"))]
    if ws.base_view.show_sql_panel {
        let presets: &[(&str, &str)] = &[
            (
                "エンティティ集計",
                "SELECT e.canonical_label, COUNT(DISTINCT e.path) AS docs, SUM(p.value_num) AS total_amount FROM vault_entities e LEFT JOIN vault_props p ON p.path = e.path AND p.key = 'amount' GROUP BY e.canonical_label ORDER BY docs DESC",
            ),
            (
                "種別サマリ",
                "SELECT kind, COUNT(*) AS files, SUM(size_bytes) AS total_bytes FROM vault_objects GROUP BY kind ORDER BY files DESC",
            ),
            (
                "数値プロパティ上位",
                "SELECT o.title, p.key, p.value_num FROM vault_props p JOIN vault_objects o ON o.path = p.path WHERE p.value_num IS NOT NULL ORDER BY p.value_num DESC LIMIT 20",
            ),
            (
                "機密区分別",
                "SELECT COALESCE(classification, '(未分類)') AS level, COUNT(*) AS files, SUM(CASE WHEN block_external_ai THEN 1 ELSE 0 END) AS ai_blocked FROM vault_objects GROUP BY level ORDER BY files DESC",
            ),
            (
                "外部AI禁止一覧",
                "SELECT title, kind, classification, path FROM vault_objects WHERE block_external_ai = 1 ORDER BY updated_at DESC",
            ),
        ];
        let mut preset_row = h_flex().gap_1().flex_wrap().items_center().child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.foreground)
                .child("Vault SQL (vault_objects / vault_props / vault_entities):"),
        );
        for (p_idx, (label, sql_str)) in presets.iter().enumerate() {
            let query_text = (*sql_str).to_owned();
            preset_row = preset_row.child(
                div()
                    .id(ElementId::Name(format!("base-sql-preset-{p_idx}").into()))
                    .px_1p5()
                    .py(px(2.))
                    .rounded(px(4.))
                    .bg(theme.secondary)
                    .hover(|h| h.bg(theme.list_hover))
                    .cursor_pointer()
                    .text_size(px(10.5))
                    .text_color(theme.foreground)
                    .child(*label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let q = query_text.clone();
                        this.base_view.sql_input.update(cx, |st, cx| {
                            st.set_value(q, window, cx);
                        });
                        this.run_vault_sql_query(cx);
                    })),
            );
        }

        let mut sql_box = v_flex()
            .w_full()
            .p_2()
            .gap_1p5()
            .rounded(px(6.))
            .bg(theme.title_bar)
            .border_1()
            .border_color(theme.border)
            .child(preset_row)
            .child(
                h_flex()
                    .w_full()
                    .gap_1p5()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.))
                            .child(Input::new(&ws.base_view.sql_input).small()),
                    )
                    .child(
                        div()
                            .id("base-sql-run-btn")
                            .px_2p5()
                            .py_1()
                            .rounded(px(4.))
                            .bg(theme.accent)
                            .text_xs()
                            .text_color(theme.accent_foreground)
                            .cursor_pointer()
                            .child("実行")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.run_vault_sql_query(cx);
                            })),
                    ),
            );

        if let Some(res) = &ws.base_view.sql_result {
            if let Some(err) = &res.error {
                sql_box = sql_box.child(
                    div()
                        .text_xs()
                        .text_color(theme.danger)
                        .child(format!("SQL エラー: {err}")),
                );
            } else if res.rows.is_empty() {
                sql_box = sql_box.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("0 件（条件に一致する行がありません）"),
                );
            } else {
                let mut hdr = h_flex()
                    .w_full()
                    .gap_2()
                    .px_1p5()
                    .py_1()
                    .bg(theme.background)
                    .border_b_1()
                    .border_color(theme.border);
                for col in &res.columns {
                    hdr = hdr.child(
                        div()
                            .flex_1()
                            .min_w(px(64.))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(col.clone()),
                    );
                }
                let mut rows_box = v_flex()
                    .id("base-sql-rows-scroll")
                    .w_full()
                    .max_h(px(160.))
                    .overflow_y_scroll()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(hdr);
                for row in res.rows.iter().take(30) {
                    let mut tr = h_flex()
                        .w_full()
                        .gap_2()
                        .px_1p5()
                        .py(px(3.))
                        .border_b_1()
                        .border_color(theme.border);
                    for val in row {
                        tr = tr.child(
                            div()
                                .flex_1()
                                .min_w(px(64.))
                                .text_size(px(10.5))
                                .text_color(theme.foreground)
                                .truncate()
                                .child(val.clone()),
                        );
                    }
                    rows_box = rows_box.child(tr);
                }
                sql_box = sql_box.child(rows_box).child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme.muted_foreground)
                        .child(format!(
                            "{} 件表示{}",
                            res.rows.len(),
                            if res.truncated { "（上限到達）" } else { "" }
                        )),
                );
            }
        }
        filter_bar = filter_bar.child(sql_box);
    }

    let active_group_key = ws.base_view.group_by.clone().or_else(|| {
        (ws.base_view.layout == BaseViewLayout::Board).then_some(default_board_group.clone())
    });

    // Bulk Triage Action Bar (visible when 1+ rows are checked)
    if !ws.base_view.bulk_selected_paths.is_empty() {
        let count = ws.base_view.bulk_selected_paths.len();
        let mut bulk_bar = h_flex()
            .w_full()
            .px_3()
            .py_1p5()
            .gap_1p5()
            .flex_wrap()
            .items_center()
            .bg(theme.list_active)
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .child(format!("選択中 {count} 件:")),
            );
        for (idx, st) in ["進行中", "レビュー中", "完了"].iter().enumerate() {
            let status_val = (*st).to_owned();
            bulk_bar = bulk_bar.child(
                div()
                    .id(ElementId::Name(format!("base-bulk-status-{idx}").into()))
                    .px_2()
                    .py(px(2.))
                    .rounded(px(4.))
                    .bg(theme.secondary)
                    .hover(|h| h.bg(theme.accent).text_color(theme.accent_foreground))
                    .cursor_pointer()
                    .text_xs()
                    .text_color(theme.foreground)
                    .child(format!("ステータス→{st}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.apply_bulk_status_to_selected(&status_val, window, cx);
                    })),
            );
        }
        for (idx, tag) in ["社外秘", "極秘"].iter().enumerate() {
            let tag_val = (*tag).to_owned();
            bulk_bar = bulk_bar.child(
                div()
                    .id(ElementId::Name(format!("base-bulk-tag-{idx}").into()))
                    .px_2()
                    .py(px(2.))
                    .rounded(px(4.))
                    .bg(theme.secondary)
                    .hover(|h| h.bg(theme.accent).text_color(theme.accent_foreground))
                    .cursor_pointer()
                    .text_xs()
                    .text_color(theme.foreground)
                    .child(format!("#{tag} 付与"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.apply_bulk_tag_to_selected(&tag_val, window, cx);
                    })),
            );
        }
        bulk_bar = bulk_bar.child(
            div()
                .id("base-bulk-clear-btn")
                .px_2()
                .py(px(2.))
                .rounded(px(4.))
                .bg(theme.background)
                .hover(|h| h.bg(theme.list_hover))
                .cursor_pointer()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("選択解除")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.base_view.bulk_selected_paths.clear();
                    cx.notify();
                })),
        );
        filter_bar = filter_bar.child(bulk_bar);
    }

    // Main content area: Table (flat or grouped), Cards, or Board (Kanban)
    let mut main_content = v_flex().flex_1().min_h_0().w_full();

    if ws.base_view.layout == BaseViewLayout::Table {
        let visible_paths: Vec<String> = result
            .rows
            .iter()
            .take(400)
            .map(|r| r.path.clone())
            .collect();
        let all_visible_checked = !visible_paths.is_empty()
            && visible_paths
                .iter()
                .all(|p| ws.base_view.bulk_selected_paths.contains(p));
        // Table header row
        let mut col_header = h_flex()
            .w_full()
            .px_2()
            .py_1p5()
            .gap_2()
            .items_center()
            .bg(theme.title_bar)
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .id("base-col-select-all")
                    .w(px(20.))
                    .flex_none()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(if all_visible_checked {
                        theme.accent
                    } else {
                        theme.muted_foreground
                    })
                    .child(if all_visible_checked { "☑" } else { "☐" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if all_visible_checked {
                            for p in &visible_paths {
                                this.base_view.bulk_selected_paths.remove(p);
                            }
                        } else {
                            for p in &visible_paths {
                                this.base_view.bulk_selected_paths.insert(p.clone());
                            }
                        }
                        cx.notify();
                    })),
            );
        for (idx, col) in result.columns.iter().enumerate() {
            let key = col.key.clone();
            let arrow = if ws.base_view.sort_key == col.key {
                match ws.base_view.sort_dir {
                    SortDirection::Asc => " ▲",
                    SortDirection::Desc => " ▼",
                }
            } else {
                ""
            };
            let mut cell = div()
                .id(ElementId::Name(format!("base-col-hdr-{idx}").into()))
                .cursor_pointer()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .hover(|h| h.text_color(theme.foreground))
                .overflow_hidden()
                .whitespace_nowrap()
                .child(format!("{}{arrow}", col.display_label()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.base_view.toggle_sort(&key);
                    cx.notify();
                }));
            cell = apply_column_width(cell, &col.key);
            col_header = col_header.child(cell);
        }
        main_content = main_content.child(col_header);

        let mut body = v_flex()
            .id("base-view-table-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll();

        if result.rows.is_empty() {
            body = body.child(
                div()
                    .p_4()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("一致するファイルがありません。フィルタ条件を緩めてみてください。"),
            );
        } else if let Some(gb_key) = active_group_key.as_deref() {
            let buckets = group_base_rows(&result, objects, crosswalk, gb_key);
            let mut global_idx = 0usize;
            for bucket in &buckets {
                let subtotal_text = format_numeric_subtotals(&bucket.numeric_sums);
                body = body.child(
                    h_flex()
                        .w_full()
                        .px_2()
                        .py_1()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .bg(theme.title_bar)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.foreground)
                                .child(format!("{} ({}件)", bucket.label, bucket.rows.len())),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(subtotal_text),
                        ),
                );
                for row in bucket.rows.iter().take(200) {
                    body = body.child(render_table_row(
                        ws,
                        &theme,
                        &result.columns,
                        row,
                        global_idx,
                        cx,
                    ));
                    global_idx += 1;
                }
            }
        } else {
            for (row_idx, row) in result.rows.iter().take(400).enumerate() {
                body = body.child(render_table_row(
                    ws,
                    &theme,
                    &result.columns,
                    row,
                    row_idx,
                    cx,
                ));
            }
        }
        main_content = main_content.child(body);
    } else if ws.base_view.layout == BaseViewLayout::Cards {
        let mut cards_scroll = v_flex()
            .id("base-view-cards-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .p_3()
            .overflow_y_scroll();
        if result.rows.is_empty() {
            cards_scroll = cards_scroll.child(
                div()
                    .p_4()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("一致するファイルがありません。フィルタ条件を緩めてみてください。"),
            );
        } else {
            let mut grid = h_flex().w_full().gap_2().flex_wrap().items_start();
            for (row_idx, row) in result.rows.iter().take(200).enumerate() {
                let selected =
                    ws.base_view.selected_row_path.as_deref() == Some(row.path.as_str());
                let row_path = row.path.clone();
                let mut card = v_flex()
                    .id(ElementId::Name(format!("base-card-{row_idx}").into()))
                    .w(px(230.))
                    .p_2p5()
                    .gap_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if selected { theme.accent } else { theme.border })
                    .bg(if selected {
                        theme.list_active
                    } else {
                        theme.title_bar
                    })
                    .hover(|h| h.bg(theme.list_hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_base_row_and_open(&row_path, window, cx);
                    }));
                card = card.child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .px_1p5()
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(theme.secondary)
                                .text_size(px(10.))
                                .text_color(theme.foreground)
                                .child(row.kind.badge()),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(theme.muted_foreground)
                                .child(if row.sidecar_path.is_some() { "✦ sidecar" } else { "" }),
                        ),
                );
                card = card.child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(row.title.clone()),
                );
                for (cidx, col) in result.columns.iter().enumerate() {
                    if matches!(col.key.as_str(), "title" | "kind" | "format") {
                        continue;
                    }
                    let val = row
                        .cells
                        .get(cidx)
                        .and_then(|o| o.as_ref())
                        .map(|v| v.display_text())
                        .unwrap_or_default();
                    if val.is_empty() {
                        continue;
                    }
                    card = card.child(
                        h_flex()
                            .w_full()
                            .gap_1()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme.muted_foreground)
                                    .child(col.display_label()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme.foreground)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(val),
                            ),
                    );
                }
                grid = grid.child(card);
            }
            cards_scroll = cards_scroll.child(grid);
        }
        main_content = main_content.child(cards_scroll);
    } else {
        // Board (Kanban) view grouped by `active_group_key`
        let gb_key = active_group_key
            .as_deref()
            .unwrap_or(default_board_group.as_str())
            .to_owned();
        let buckets = group_base_rows(&result, objects, crosswalk, &gb_key);
        let writable_group = !matches!(gb_key.as_str(), "kind" | "format" | "folder" | "path");
        let sibling_labels: Vec<String> = buckets
            .iter()
            .map(|b| b.label.clone())
            .filter(|l| l != "(未設定)")
            .collect();

        let mut board_scroll = h_flex()
            .id("base-view-board-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .p_3()
            .gap_2p5()
            .items_start()
            .overflow_x_scroll()
            .overflow_y_scroll();

        if buckets.is_empty() {
            board_scroll = board_scroll.child(
                div()
                    .p_4()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("一致するファイルがありません。"),
            );
        } else {
            for (b_idx, bucket) in buckets.iter().enumerate() {
                let subtotal_text = format_numeric_subtotals(&bucket.numeric_sums);
                let mut col_box = v_flex()
                    .w(px(240.))
                    .flex_none()
                    .p_2()
                    .gap_1p5()
                    .rounded(px(6.))
                    .bg(theme.title_bar)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .pb_1()
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child(format!("{} ({})", bucket.label, bucket.rows.len())),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme.muted_foreground)
                                    .child(subtotal_text),
                            ),
                    );

                for (r_idx, row) in bucket.rows.iter().take(100).enumerate() {
                    let selected =
                        ws.base_view.selected_row_path.as_deref() == Some(row.path.as_str());
                    let row_path = row.path.clone();
                    let mut card = v_flex()
                        .id(ElementId::Name(
                            format!("base-board-card-{b_idx}-{r_idx}").into(),
                        ))
                        .w_full()
                        .p_2()
                        .gap_1()
                        .rounded(px(5.))
                        .border_1()
                        .border_color(if selected { theme.accent } else { theme.border })
                        .bg(if selected {
                            theme.list_active
                        } else {
                            theme.background
                        })
                        .hover(|h| h.bg(theme.list_hover))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_base_row_and_open(&row_path, window, cx);
                        }))
                        .child(
                            h_flex()
                                .w_full()
                                .justify_between()
                                .items_center()
                                .child(
                                    div()
                                        .px_1()
                                        .rounded(px(3.))
                                        .bg(theme.secondary)
                                        .text_size(px(10.))
                                        .text_color(theme.foreground)
                                        .child(row.kind.badge()),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme.muted_foreground)
                                        .child(if row.sidecar_path.is_some() { "✦" } else { "" }),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(row.title.clone()),
                        );

                    if writable_group && !sibling_labels.is_empty() {
                        let mut move_row = h_flex().gap_1().flex_wrap().pt_1();
                        for (m_idx, target_label) in sibling_labels
                            .iter()
                            .filter(|l| l.as_str() != bucket.label.as_str())
                            .take(3)
                            .enumerate()
                        {
                            let move_path = row.path.clone();
                            let move_key = gb_key.clone();
                            let move_val = target_label.clone();
                            move_row = move_row.child(
                                div()
                                    .id(ElementId::Name(
                                        format!("base-board-move-{b_idx}-{r_idx}-{m_idx}").into(),
                                    ))
                                    .px_1p5()
                                    .py(px(1.))
                                    .rounded(px(3.))
                                    .bg(theme.secondary)
                                    .hover(|h| {
                                        h.bg(theme.accent).text_color(theme.accent_foreground)
                                    })
                                    .text_size(px(10.))
                                    .text_color(theme.muted_foreground)
                                    .cursor_pointer()
                                    .child(format!("→ {target_label}"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.set_base_object_property(
                                            &move_path,
                                            &move_key,
                                            &move_val,
                                            window,
                                            cx,
                                        );
                                    })),
                            );
                        }
                        card = card.child(move_row);
                    }
                    col_box = col_box.child(card);
                }
                board_scroll = board_scroll.child(col_box);
            }
        }
        main_content = main_content.child(board_scroll);
    }

    // Sidecar metadata & arbitrary inline property editor bar for selected row
    let mut editor_bar = v_flex()
        .w_full()
        .px_3()
        .py_2()
        .gap_1p5()
        .bg(theme.title_bar)
        .border_t_1()
        .border_color(theme.border);

    if let Some(sel_path) = ws.base_view.selected_row_path.as_ref() {
        let sel_obj = objects.iter().find(|o| &o.path == sel_path);
        let is_md = sel_obj.is_some_and(|o| o.kind == BaseObjectKind::Markdown);
        let sidecar_badge = if is_md {
            "Markdown Frontmatter 直接更新（本文保持）"
        } else if sel_obj.and_then(|o| o.sidecar_path.as_ref()).is_some() {
            "サイドカー有 (.meta.md)"
        } else {
            "保存で .meta.md を自動作成（元ファイル無改変）"
        };
        editor_bar = editor_bar
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(format!("属性編集: {sel_path}")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(sidecar_badge),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_1p5()
                    .items_center()
                    .child(
                        div()
                            .w(px(120.))
                            .child(Input::new(&ws.base_view.sidecar_status_input).small()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(100.))
                            .child(Input::new(&ws.base_view.sidecar_topic_input).small()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(100.))
                            .child(Input::new(&ws.base_view.sidecar_tags_input).small()),
                    )
                    .child(
                        div()
                            .id("base-save-sidecar-btn")
                            .px_2p5()
                            .py_1()
                            .rounded(px(4.))
                            .bg(theme.accent)
                            .text_xs()
                            .text_color(theme.accent_foreground)
                            .cursor_pointer()
                            .child("保存")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_selected_base_sidecar(window, cx);
                            })),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_1p5()
                    .items_center()
                    .child(
                        div()
                            .w(px(160.))
                            .child(Input::new(&ws.base_view.custom_prop_key_input).small()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(120.))
                            .child(Input::new(&ws.base_view.custom_prop_val_input).small()),
                    )
                    .child(
                        div()
                            .id("base-apply-custom-prop-btn")
                            .px_2p5()
                            .py_1()
                            .rounded(px(4.))
                            .bg(theme.secondary)
                            .hover(|h| h.bg(theme.list_hover))
                            .text_xs()
                            .text_color(theme.foreground)
                            .cursor_pointer()
                            .child("属性反映")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.apply_selected_base_custom_property(window, cx);
                            })),
                    ),
            );
    } else {
        editor_bar = editor_bar.child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("行をクリックすると右ペインで開き、ここでステータス・トピック・タグや任意プロパティを非破壊で記録できます。"),
        );
    }

    if let Some(msg) = &ws.base_view.status_message {
        editor_bar = editor_bar.child(
            div()
                .text_xs()
                .text_color(theme.accent)
                .child(msg.clone()),
        );
    }

    v_flex()
        .flex_1()
        .min_w(px(360.))
        .min_h_0()
        .h_full()
        .bg(theme.background)
        .border_r_1()
        .border_color(theme.border)
        .child(header)
        .child(filter_bar)
        .child(main_content)
        .child(editor_bar)
        .into_any_element()
}

fn render_table_row(
    ws: &SoraneWorkspace,
    theme: &gpui_kit::component::Theme,
    columns: &[ibis_formats::base_view::BaseColumnSpec],
    row: &ibis_formats::base_view::BaseViewRow,
    row_idx: usize,
    cx: &mut Context<SoraneWorkspace>,
) -> AnyElement {
    let selected = ws.base_view.selected_row_path.as_deref() == Some(row.path.as_str());
    let checked = ws.base_view.bulk_selected_paths.contains(&row.path);
    let row_path = row.path.clone();
    let check_path = row.path.clone();
    let row_aria = row.title.clone();
    let mut tr = h_flex()
        .id(ElementId::Name(format!("base-row-{row_idx}").into()))
        .role(Role::Row)
        .aria_selected(selected)
        .aria_label(row_aria)
        .w_full()
        .px_2()
        .py_1p5()
        .gap_2()
        .items_center()
        .cursor_pointer()
        .border_b_1()
        .border_color(theme.border)
        .bg(if selected || checked {
            theme.list_active
        } else {
            theme.background
        })
        .hover(|h| h.bg(theme.list_hover))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.select_base_row_and_open(&row_path, window, cx);
        }))
        .child(
            div()
                .id(ElementId::Name(format!("base-row-chk-{row_idx}").into()))
                .role(Role::CheckBox)
                .aria_toggled(if checked { Toggled::True } else { Toggled::False })
                .aria_label("行を選択")
                .w(px(20.))
                .flex_none()
                .cursor_pointer()
                .text_xs()
                .text_color(if checked {
                    theme.accent
                } else {
                    theme.muted_foreground
                })
                .child(if checked { "☑" } else { "☐" })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if this.base_view.bulk_selected_paths.contains(&check_path) {
                        this.base_view.bulk_selected_paths.remove(&check_path);
                    } else {
                        this.base_view
                            .bulk_selected_paths
                            .insert(check_path.clone());
                    }
                    cx.notify();
                })),
        );

    for (col_idx, col) in columns.iter().enumerate() {
        let text = row
            .cells
            .get(col_idx)
            .and_then(|opt| opt.as_ref())
            .map(|v| v.display_text())
            .unwrap_or_default();
        let mut cell = div()
            .text_xs()
            .text_color(if col.key == "title" {
                theme.foreground
            } else {
                theme.muted_foreground
            })
            .overflow_hidden()
            .whitespace_nowrap();
        cell = apply_column_width(cell, &col.key);
        if col.key == "kind" {
            cell = cell.child(
                div()
                    .px_1p5()
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(theme.secondary)
                    .text_xs()
                    .text_color(theme.foreground)
                    .child(text),
            );
        } else if col.key == "title" && row.sidecar_path.is_some() {
            cell = cell.child(format!("{text} ✦"));
        } else {
            cell = cell.child(text);
        }
        tr = tr.child(cell);
    }
    tr.into_any_element()
}

fn format_numeric_subtotals(sums: &std::collections::BTreeMap<String, f64>) -> String {
    sums.iter()
        .take(2)
        .map(|(k, v)| {
            if v.fract().abs() < 1e-6 && v.abs() < 1e15 {
                format!("{}: {}", default_column_label(k), *v as i64)
            } else {
                format!("{}: {:.2}", default_column_label(k), v)
            }
        })
        .collect::<Vec<_>>()
        .join(" / ")
}

fn apply_column_width<E: Styled>(el: E, key: &str) -> E {
    match key {
        "title" => el.flex_1().min_w(px(140.)),
        "kind" | "format" => el.w(px(52.)).flex_none(),
        "status" => el.w(px(82.)).flex_none(),
        "topic" => el.w(px(110.)).flex_none(),
        "pages_or_rows" | "scale" => el.w(px(76.)).flex_none(),
        "tags" => el.w(px(110.)).flex_none(),
        "updated_at" => el.w(px(112.)).flex_none(),
        _ => el.w(px(96.)).flex_none(),
    }
}
