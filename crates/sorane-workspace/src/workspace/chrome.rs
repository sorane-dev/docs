// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
use super::*;

impl SoraneWorkspace {
    pub(super) fn render_activity_ribbon(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let top_pad = if cfg!(target_os = "macos") { px(32.) } else { px(8.) };
        let ai_active = self.active_editor(cx).is_some_and(|e| {
            let ed = e.read(cx);
            (ed.ai_panel_is_open() && ed.sidebar_open) || ed.is_ai_assistant_open()
        });

        let ribbon_btn_inner = |id: &'static str,
                                label: &'static str,
                                tip: &'static str,
                                pressed: Option<bool>| {
            let active = pressed.unwrap_or(false);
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
                .role(Role::Button)
                .aria_label(tip)
                .when_some(pressed, |d, state| {
                    d.aria_toggled(if state { Toggled::True } else { Toggled::False })
                })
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
        let ribbon_toggle_btn = |id: &'static str, label: &'static str, tip: &'static str, active: bool| {
            ribbon_btn_inner(id, label, tip, Some(active))
        };
        let ribbon_btn = |id: &'static str, label: &'static str, tip: &'static str| {
            ribbon_btn_inner(id, label, tip, None)
        };

        v_flex()
            .id("sorane-activity-ribbon")
            .role(Role::Toolbar)
            .aria_label("アクティビティリボン")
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
                        ribbon_toggle_btn(
                            "ribbon-vault",
                            "📁",
                            "Vault ファイルツリー (⌘B)",
                            self.left_sidebar_open && self.left_panel == LeftPanelKind::Vault,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.left_sidebar_open && this.left_panel == LeftPanelKind::Vault {
                                this.left_sidebar_open = false;
                                cx.notify();
                            } else {
                                this.set_left_panel(LeftPanelKind::Vault, window, cx);
                            }
                        })),
                    )
                    .child(
                        ribbon_toggle_btn(
                            "ribbon-search",
                            "🔍",
                            "Vault 全文検索",
                            self.left_sidebar_open && self.left_panel == LeftPanelKind::Search,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.left_sidebar_open && this.left_panel == LeftPanelKind::Search {
                                this.left_sidebar_open = false;
                                cx.notify();
                            } else {
                                this.set_left_panel(LeftPanelKind::Search, window, cx);
                                this.vault_filter.update(cx, |s, cx| s.focus(window, cx));
                            }
                        })),
                    )
                    .child(
                        ribbon_toggle_btn(
                            "ribbon-tags",
                            "#",
                            "タグブラウザ",
                            self.left_sidebar_open && self.left_panel == LeftPanelKind::Tags,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.left_sidebar_open && this.left_panel == LeftPanelKind::Tags {
                                this.left_sidebar_open = false;
                                cx.notify();
                            } else {
                                this.set_left_panel(LeftPanelKind::Tags, window, cx);
                            }
                        })),
                    )
                    .child(
                        ribbon_toggle_btn(
                            "ribbon-git",
                            "🌿",
                            "Git 変更・履歴",
                            self.left_sidebar_open && self.left_panel == LeftPanelKind::Git,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.left_sidebar_open && this.left_panel == LeftPanelKind::Git {
                                this.left_sidebar_open = false;
                                cx.notify();
                            } else {
                                this.set_left_panel(LeftPanelKind::Git, window, cx);
                                this.refresh_git_snapshot(window, cx);
                            }
                        })),
                    )
                    .child(
                        ribbon_toggle_btn(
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
                        ribbon_toggle_btn(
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
                        ribbon_toggle_btn(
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
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.new_markdown_note(window, cx);
                        })),
                    )
                    .child(
                        ribbon_btn(
                            "ribbon-daily-note",
                            "📅",
                            "デイリーノートを開く (⌥⌘D)",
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
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.pick_vault_folder(window, cx);
                        })),
                    )
                    .child(
                        ribbon_toggle_btn(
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
                        ribbon_toggle_btn(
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
                        ribbon_toggle_btn(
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
                        ribbon_toggle_btn(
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
                        ribbon_toggle_btn(
                            "ribbon-ai",
                            "✨",
                            "AIアシスタント (⇧⌘L)",
                            ai_active,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_ai_assistant_for_active_pane(window, cx);
                        })),
                    ),
            )
    }

    pub(super) fn render_pane(&self, pane_id: PaneId, cx: &mut Context<Self>) -> AnyElement {
        let Some(pane) = self.pane(pane_id) else {
            return div().into_any_element();
        };
        let theme = cx.theme().clone();
        let is_active_pane = self.active_pane == pane_id;

        let can_back = pane.can_go_back();
        let can_forward = pane.can_go_forward();

        let mut tab_strip = h_flex()
            .id(SharedString::from(format!("pane-tabs-{}", pane_id.0)))
            .role(Role::TabList)
            .aria_label("ドキュメントタブ")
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
                    .role(Role::Button)
                    .aria_label("戻る")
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
                    .role(Role::Button)
                    .aria_label("進む")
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
            let tab_a11y_label = match (dirty, is_pinned) {
                (true, true) => format!("{badge} {}（未保存・固定）", tab.title),
                (true, false) => format!("{badge} {}（未保存）", tab.title),
                (false, true) => format!("{badge} {}（固定）", tab.title),
                (false, false) => format!("{badge} {}", tab.title),
            };
            tab_strip = tab_strip.child(
                h_flex()
                    .id(SharedString::from(format!("tab-{}-{}", pane_id.0, tab.id.0)))
                    .role(Role::Tab)
                    .aria_selected(is_active_tab)
                    .aria_label(tab_a11y_label)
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
                            .role(Role::Button)
                            .aria_label("タブの固定を解除")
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
                            .role(Role::Button)
                            .aria_label("タブを閉じる")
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
                    .accessibility_label(if active_toolbar_shown {
                        "ツールバーを隠す"
                    } else {
                        "ツールバーを表示"
                    })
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
                    .accessibility_label("新しいタブ")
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
            .when(!hide_tabs && pane_id == self.active_pane, |pane_el| {
                pane_el.children(self.render_inline_properties_bar(cx))
            })
            .child(div().flex_1().min_w_0().min_h_0().w_full().child(editor_view))
            .into_any_element()
    }

    pub(crate) fn toggle_bookmark(&mut self, rel: &str, cx: &mut Context<Self>) {
        if let Some(pos) = self.bookmarks.iter().position(|b| b == rel) {
            self.bookmarks.remove(pos);
            self.vault_notice = Some(format!("ブックマーク解除: {rel}").into());
        } else {
            self.bookmarks.push(rel.to_owned());
            self.vault_notice = Some(format!("ブックマーク追加: {rel}").into());
        }
        let _ = self.save_workspace_session(cx);
        cx.notify();
    }

    fn save_active_inline_property(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rel) = self.active_vault_relative(cx) else {
            return;
        };
        #[allow(unused_mut)]
        let mut vault = match self.vault.clone() {
            Some(v) => v,
            None => return,
        };
        let raw_key = self.properties_key_input.read(cx).value().trim().to_owned();
        let raw_val = self.properties_val_input.read(cx).value().trim().to_owned();
        if raw_key.is_empty() || raw_val.is_empty() {
            return;
        }
        let key_lower = raw_key.to_ascii_lowercase();
        let mut updates = std::collections::BTreeMap::new();
        let mut tags_update: Option<Vec<String>> = None;
        if key_lower == "tags" || key_lower == "tag" || raw_key == "#" || raw_key == "タグ" {
            let mut merged: Vec<String> = vault
                .base_objects()
                .iter()
                .find(|o| o.path == rel)
                .map(|o| o.tags.clone())
                .unwrap_or_default();
            for part in raw_val.split(|c: char| c == ',' || c.is_whitespace()) {
                let t = part.trim().trim_start_matches('#');
                if !t.is_empty() && !merged.iter().any(|x| x == t) {
                    merged.push(t.to_owned());
                }
            }
            tags_update = Some(merged);
        } else {
            updates.insert(
                raw_key,
                Some(ibis_formats::base_view::PropertyValue::Text(raw_val)),
            );
        }

        #[cfg(not(target_family = "wasm"))]
        let res = vault
            .set_object_properties(&rel, &updates, tags_update.as_deref())
            .map(|_| ());
        #[cfg(target_family = "wasm")]
        let res = {
            let is_connected = vault.is_connected_web_vault();
            vault
                .with_updated_object_properties_persisted(&rel, &updates, tags_update.as_deref())
                .map(|(updated, written_rel, written_text)| {
                    vault = Arc::new(updated);
                    if is_connected {
                        ibis_office_shell::web::persist_web_vault_file(
                            &written_rel,
                            written_text.as_bytes(),
                        );
                    }
                })
        };
        match res {
            Ok(()) => {
                #[cfg(not(target_family = "wasm"))]
                self.refresh_vault_folder(window, cx);
                #[cfg(target_family = "wasm")]
                {
                    let _ = window;
                    self.vault = Some(vault);
                }
                self.properties_key_input.update(cx, |s, cx| s.set_value("", window, cx));
                self.properties_val_input.update(cx, |s, cx| s.set_value("", window, cx));
                self.properties_adding = false;
                self.vault_notice = Some("プロパティを保存しました".into());
            }
            Err(err) => {
                self.vault_notice = Some(format!("プロパティ保存に失敗: {err}").into());
            }
        }
        cx.notify();
    }

    fn render_inline_properties_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rel = self.active_vault_relative(cx)?;
        let vault = self.vault.as_ref()?;
        let theme = cx.theme().clone();
        let is_bookmarked = self.bookmarks.iter().any(|b| b == &rel);
        let obj = vault.base_objects().into_iter().find(|o| o.path == rel);

        let mut row = h_flex()
            .id("inline-properties-bar")
            .w_full()
            .flex_wrap()
            .items_center()
            .gap_1()
            .px_2()
            .py(px(3.))
            .bg(theme.tab_bar)
            .border_b_1()
            .border_color(theme.border)
            .child(
                Button::new("props-toggle-btn")
                    .ghost()
                    .xsmall()
                    .label(if self.properties_bar_expanded {
                        "▾ プロパティ"
                    } else {
                        "▸ プロパティ"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.properties_bar_expanded = !this.properties_bar_expanded;
                        cx.notify();
                    })),
            );

        let bookmark_rel = rel.clone();
        row = row.child(
            Button::new("props-bookmark-btn")
                .ghost()
                .xsmall()
                .label(if is_bookmarked { "★" } else { "☆" })
                .tooltip(if is_bookmarked {
                    "ブックマークを解除"
                } else {
                    "このファイルをブックマーク"
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_bookmark(&bookmark_rel, cx);
                })),
        );

        if self.properties_bar_expanded {
            if let Some(ref obj) = obj {
                let mut shown = 0usize;
                for (k, prop) in &obj.properties {
                    if matches!(
                        k.as_str(),
                        "title" | "kind" | "modified" | "size_bytes" | "row_count_est" | "column_count"
                    ) {
                        continue;
                    }
                    let val = prop.value.display_text();
                    if val.trim().is_empty() {
                        continue;
                    }
                    shown += 1;
                    if shown > 6 {
                        break;
                    }
                    row = row.child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(theme.secondary)
                            .border_1()
                            .border_color(theme.border)
                            .text_xs()
                            .text_color(theme.foreground)
                            .child(format!("{k}: {val}")),
                    );
                }
                for tag in obj.tags.iter().take(6) {
                    row = row.child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(999.))
                            .bg(theme.accent)
                            .text_xs()
                            .text_color(theme.accent_foreground)
                            .child(format!("#{tag}")),
                    );
                }
            }
            row = row.child(
                Button::new("props-add-btn")
                    .ghost()
                    .xsmall()
                    .label(if self.properties_adding { "×" } else { "+ プロパティ" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.properties_adding = !this.properties_adding;
                        cx.notify();
                    })),
            );
        }

        if self.properties_bar_expanded && self.properties_adding {
            let editor_row = h_flex()
                .w_full()
                .items_center()
                .gap_1()
                .pt(px(2.))
                .child(div().w(px(150.)).child(Input::new(&self.properties_key_input).xsmall()))
                .child(div().w(px(180.)).child(Input::new(&self.properties_val_input).xsmall()))
                .child(
                    Button::new("props-save-btn")
                        .primary()
                        .xsmall()
                        .label("保存")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.save_active_inline_property(window, cx);
                        })),
                );
            return Some(
                v_flex()
                    .w_full()
                    .child(row)
                    .child(div().px_2().pb_1().bg(theme.tab_bar).border_b_1().border_color(theme.border).child(editor_row))
                    .into_any_element(),
            );
        }

        Some(row.into_any_element())
    }

    pub(super) fn render_panes_area(&self, cx: &mut Context<Self>) -> AnyElement {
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

    pub(super) fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
            .role(Role::Status)
            .aria_label("ステータスバー")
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
                    .when_some(vault_label, |row, label| {
                        let vault_aria = format!("Vault: {label}");
                        row.child(
                            div()
                                .id("ws-status-vault")
                                .role(Role::Button)
                                .aria_label(vault_aria)
                                .cursor_pointer()
                                .px_1()
                                .rounded(px(3.))
                                .hover(|h| h.bg(theme.secondary).text_color(theme.foreground))
                                .tooltip(|window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(
                                        "Vault ツリーを開く / 切り替え",
                                    )
                                    .build(window, cx)
                                })
                                .child(label)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if this.left_sidebar_open && this.left_panel == LeftPanelKind::Vault {
                                        this.vault_switcher_open = !this.vault_switcher_open;
                                        if this.vault_switcher_open {
                                            this.recent_vaults = crate::session::recent_vault_roots();
                                        }
                                        cx.notify();
                                    } else {
                                        this.set_left_panel(LeftPanelKind::Vault, window, cx);
                                    }
                                })),
                        )
                    })
                    .when_some(git_label, |row, label| {
                        let git_aria = format!("Git: {label}");
                        row.child(
                            div()
                                .id("ws-status-git")
                                .role(Role::Button)
                                .aria_label(git_aria)
                                .cursor_pointer()
                                .px_1()
                                .rounded(px(3.))
                                .hover(|h| h.bg(theme.secondary).text_color(theme.foreground))
                                .child(label)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.set_left_panel(LeftPanelKind::Git, window, cx);
                                    this.refresh_git_snapshot(window, cx);
                                })),
                        )
                    })
                    .child(if self.layout.is_split() {
                        format!("2 ペイン · {total_tabs} タブ")
                    } else {
                        format!("{total_tabs} タブ")
                    })
                    .when_some(self.vault_notice.clone(), |row, notice| {
                        let notice_aria = format!("通知: {notice}");
                        row.child(
                            div()
                                .id("ws-status-notice")
                                .role(Role::Button)
                                .aria_label(notice_aria)
                                .cursor_pointer()
                                .px_1()
                                .rounded(px(3.))
                                .bg(theme.secondary)
                                .text_color(theme.foreground)
                                .tooltip(|window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new("クリックで閉じる")
                                        .build(window, cx)
                                })
                                .child(notice)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.vault_notice = None;
                                    cx.notify();
                                })),
                        )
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
