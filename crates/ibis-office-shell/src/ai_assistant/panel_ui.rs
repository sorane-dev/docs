// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl BaseEditor {
    /// Render the Assistant right sidebar panel.
    pub fn sorane_assistant_panel(&mut self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        // The selected variant pane uses the right sidebar while the Assistant session stays active.
        if self.variant_input.is_some() || self.assistant_sidebar_suspended {
            return None;
        }
        let kind = self.ai_doc_kind();
        #[cfg(not(any(target_family = "wasm", target_os = "android")))]
        let (upstream_list, upstream_selected) = (
            crate::ai::connection::list(),
            crate::ai::connection::selected(),
        );
        #[cfg(not(any(target_family = "wasm", target_os = "android")))]
        if self.ai_assistant.as_ref().is_some_and(|panel| {
            panel.connection.is_none()
                && panel.connection_choice == ConnectionChoice::Auto
                && !crate::ai_client::has_explicit_provider_env_vars()
        }) && let Some(selected) = upstream_selected.as_ref()
        {
            self.ai_models_ensure(selected, cx);
        }
        let panel = self.ai_assistant.as_ref()?;
        #[cfg(target_family = "wasm")]
        let cfg = AiConfig::load();
        #[cfg(not(target_os = "android"))]
        let show_settings = panel.show_settings;
        let show_tool_logs = panel.show_tool_logs;
        let streaming = panel.streaming;
        let streaming_text = panel.streaming_text.clone();
        let messages = panel.messages.clone();
        let tool_log_count = messages
            .iter()
            .filter(|m| m.kind == UiMessageKind::Tool)
            .count();
        let scroll_handle = panel.scroll_handle.clone();
        let prompt_input = panel.prompt_input.clone();
        #[cfg(target_family = "wasm")]
        let base_url_input = panel.base_url_input.clone();
        #[cfg(target_family = "wasm")]
        let model_input = panel.model_input.clone();
        #[cfg(target_family = "wasm")]
        let api_key_input = panel.api_key_input.clone();
        #[cfg(not(target_os = "android"))]
        let copilot_token_input = panel.copilot_token_input.clone();
        #[cfg(not(any(target_family = "wasm", target_os = "android")))]
        let upstream_model_input = panel.upstream_model_input.clone();
        #[cfg(not(any(target_family = "wasm", target_os = "android")))]
        let upstream_custom_model = panel.upstream_custom_model;
        #[cfg(target_family = "wasm")]
        let browser_models = panel.browser_models.clone();
        #[cfg(target_family = "wasm")]
        let browser_status = panel.browser_status.clone();
        #[cfg(target_family = "wasm")]
        let browser_pending = panel.browser_pending.clone();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let active_external_agent = panel
            .selected_agent
            .as_deref()
            .and_then(|id| crate::ai_assistant_acp::find_external_agent(Some(id)));
        #[cfg(not(any(target_family = "wasm", target_os = "android")))]
        let (panel_header, model_section): (Option<AnyElement>, Option<AnyElement>) = {
            let disabled = streaming || panel.connecting || panel.assistant_review.is_some();
            let active_special = match panel.connection_choice {
                ConnectionChoice::GitHubCopilot => Some(ConnectionChoice::GitHubCopilot),
                ConnectionChoice::GoogleOAuth => Some(ConnectionChoice::GoogleOAuth),
                _ => None,
            };
            let env_override =
                active_special.is_none() && crate::ai_client::has_explicit_provider_env_vars();
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let has_external = active_external_agent.is_some();
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let has_external = false;
            let has_review = panel.assistant_review.is_some();
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            let has_report_refresh = panel.report_refresh_handoff.as_ref().is_some_and(|handoff| {
                !streaming && !has_review && handoff.file_id == self.file_id
                    && self.presentation().workbook.as_ref()
                        .and_then(|book| book.query_reports.get(&handoff.table)) == Some(&handoff.definition)
            });
            #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
            let has_report_refresh = false;
            let has_configured_connection = has_external
                || active_special.is_some()
                || env_override
                || upstream_selected.is_some()
                || panel.connection.is_some()
                || panel.connection_choice.load().is_ok();
            if !has_configured_connection
                && messages.is_empty()
                && streaming_text.is_empty()
                && !streaming
                && !show_settings
                && !has_review
                && !has_report_refresh
            {
                let empty_body = v_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .text_center()
                    .p_3()
                    .pt_6()
                    .child(crate::chrome::icon(
                        "auto_awesome",
                        32.,
                        crate::palette::rgb(crate::ai::panel::AI_COLOR).into(),
                    ))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(crate::i18n::text("shell.ai.panel.empty-title")),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(crate::palette::rgb(crate::chrome::TEXT_SECONDARY))
                            .child(crate::i18n::text("shell.ai.panel.empty-note")),
                    )
                    .child(
                        crate::chrome::primary_button("sorane-ai-connect")
                            .label(crate::i18n::text("shell.ai.panel.connect"))
                            .on_click(|_, _, cx| {
                                crate::settings_dialog::open_at(
                                    crate::settings_dialog::CATEGORY_AI,
                                    cx,
                                );
                            }),
                    )
                    .child(
                        crate::chrome::action_button("sorane-ai-more-auth")
                            .label("Copilot / Google / 外部エージェント…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_ai_assistant_settings(cx);
                            })),
                    )
                    .into_any_element();
                return Some(
                    SidebarPanel {
                        title: crate::i18n::text("sidebar.ai-assistant"),
                        body: empty_body,
                    }
                    .fill(),
                );
            }

            let mut conn_items: Vec<crate::chrome::DropdownItem> = upstream_list
                .iter()
                .map(|c| {
                    let id = c.id.clone();
                    let label = if upstream_list.iter().filter(|other| other.name == c.name).count() > 1 {
                        format!("{}  {}", c.name, c.host())
                    } else {
                        c.name.clone()
                    };
                    let label = if c.env.is_some_and(|var| !crate::ai::connection::env_is_set(var)) {
                        crate::i18n::format("shell.ai.panel.no-variable", &[("label", &label)])
                    } else {
                        label
                    };
                    let is_checked = !has_external
                        && active_special.is_none()
                        && upstream_selected.as_ref().is_some_and(|sel| sel.id == c.id);
                    crate::chrome::DropdownItem::new(label)
                        .checked(is_checked)
                        .on_select(std::rc::Rc::new(move |editor, _, cx| {
                            editor.select_upstream_ai_connection(id.clone(), cx);
                        }))
                })
                .collect();
            let google_account = crate::mobile_google::account();
            if google_account.is_some() || active_special == Some(ConnectionChoice::GoogleOAuth) {
                let label = if let Some((ref email, _)) = google_account {
                    format!("Google Gemini ({email})")
                } else {
                    "Google Gemini（Google ログイン）".to_string()
                };
                conn_items.push(
                    crate::chrome::DropdownItem::new(label)
                        .checked(!has_external && active_special == Some(ConnectionChoice::GoogleOAuth))
                        .on_select(std::rc::Rc::new(|editor, _, cx| {
                            editor.select_special_ai_connection(ConnectionChoice::GoogleOAuth, cx);
                        })),
                );
            }
            let copilot_label = if let Some(src) = crate::ai_client::copilot_token_source_label() {
                format!("GitHub Copilot ({src})")
            } else {
                "GitHub Copilot".to_string()
            };
            conn_items.push(
                crate::chrome::DropdownItem::new(copilot_label)
                    .checked(!has_external && active_special == Some(ConnectionChoice::GitHubCopilot))
                    .on_select(std::rc::Rc::new(|editor, _, cx| {
                        editor.select_special_ai_connection(ConnectionChoice::GitHubCopilot, cx);
                    })),
            );
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                let supports_external = self.presentation().workbook.is_some()
                    || self.presentation().flow.is_some()
                    || !self.presentation().slides.is_empty();
                if supports_external {
                    let external_agents = crate::ai_assistant_acp::available_external_agents();
                    for agent in external_agents {
                        let id = agent.id.clone();
                        let checked = active_external_agent
                            .as_ref()
                            .is_some_and(|active| active.id == id);
                        conn_items.push(
                            crate::chrome::DropdownItem::new(format!("{}（外部エージェント）", agent.name))
                                .checked(checked)
                                .on_select(std::rc::Rc::new(move |editor, _, cx| {
                                    editor.select_assistant_agent(Some(id.clone()), cx);
                                })),
                        );
                    }
                    conn_items.push(
                        crate::chrome::DropdownItem::new("外部エージェントを管理…")
                            .on_select(std::rc::Rc::new(|editor, _, cx| {
                                editor.open_external_agent_settings(cx);
                            })),
                    );
                }
            }
            conn_items.push(
                crate::chrome::DropdownItem::new(crate::i18n::text("shell.ai.panel.connection-settings"))
                    .icon("settings")
                    .on_select(std::rc::Rc::new(|_, _, cx| {
                        crate::settings_dialog::open_at(crate::settings_dialog::CATEGORY_AI, cx);
                    })),
            );

            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let external_label = active_external_agent
                .as_ref()
                .map(|agent| format!("{}（外部エージェント）", agent.name));
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let external_label: Option<String> = None;
            let current_conn_label = if let Some(label) = external_label {
                label
            } else if let Some(special) = active_special {
                panel
                    .connection
                    .as_ref()
                    .map(|c| c.caption().0)
                    .unwrap_or_else(|| special.label().to_string())
            } else if env_override {
                ConnectionChoice::Auto
                    .load()
                    .map(|c| c.caption().0)
                    .unwrap_or_else(|_| "環境変数設定".to_string())
            } else if let Some(sel) = &upstream_selected {
                if sel.name.trim().is_empty() {
                    sel.service.default_name().to_string()
                } else {
                    sel.name.clone()
                }
            } else if let Ok(fallback) = ConnectionChoice::Auto.load() {
                fallback.caption().0
            } else {
                "接続を選択…".to_string()
            };

            let editor = cx.weak_entity();
            let picker = crate::chrome::control_action_row(
                "",
                crate::chrome::Dropdown::new(
                    "sorane-ai-connection",
                    current_conn_label,
                    conn_items,
                    &editor,
                )
                .searchable(false)
                .fill_width()
                .disabled(disabled),
                [crate::chrome::action_button("sorane-ai-gear")
                    .icon(crate::icons::Material("settings"))
                    .tooltip(crate::i18n::text("shell.ai.panel.connection-settings"))
                    .on_click(|_, _, cx| {
                        crate::settings_dialog::open_at(crate::settings_dialog::CATEGORY_AI, cx);
                    })],
            );

            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let external_model_info = active_external_agent.as_ref().map(|agent| {
                v_flex()
                    .w_full()
                    .gap_1()
                    .text_xs()
                    .whitespace_normal()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("コマンド：{}", agent.command_line_display())),
                    )
                    .into_any_element()
            });
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let external_model_info: Option<AnyElement> = None;

            let model_section = if external_model_info.is_some() {
                external_model_info
            } else if active_special.is_some() || env_override || upstream_selected.is_none() {
                let mut col = v_flex().w_full().gap_1().text_xs().whitespace_normal();
                let resolved = if let Some(conn) = panel.connection.clone() {
                    Ok(conn)
                } else {
                    panel.connection_choice.load()
                };
                match resolved {
                    Ok(active) => {
                        let (_provider, model) = active.caption();
                        col = col
                            .children(active.endpoint().map(|endpoint| {
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(endpoint.to_string())
                            }))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("モデル：{model}")),
                            );
                        Some(col.into_any_element())
                    }
                    Err(error) => {
                        if upstream_selected.is_none()
                            && active_special.is_none()
                            && !env_override
                        {
                            None
                        } else {
                            Some(col.child(format!("接続設定：{error}")).into_any_element())
                        }
                    }
                }
            } else if let Some(sel) = &upstream_selected {
                let mut col = v_flex().w_full().gap_1();
                let (_label, preview_model, warning) =
                    crate::ai_client::preview_connection_summary(sel);
                let known = crate::ai::models::known(&sel.id);
                if upstream_custom_model {
                    col = col.child(
                        crate::chrome::transient_text_field(&upstream_model_input).full_width(),
                    );
                } else {
                    let sel_id = sel.id.clone();
                    let default_model = crate::ai::connection::default_model_of(sel);
                    let in_use = crate::ai::models::model_in_use(sel, &default_model);
                    let mut model_items: Vec<crate::chrome::DropdownItem> =
                        crate::ai::models::choices(sel)
                            .into_iter()
                            .map(|name| {
                                let (id, value) = (sel_id.clone(), name.clone());
                                crate::chrome::DropdownItem::new(name.clone())
                                    .checked(name == in_use)
                                    .on_select(std::rc::Rc::new(move |editor, _, cx| {
                                        crate::ai::connection::set_last_model(&id, &value);
                                        if let Some(panel) = editor.ai_assistant.as_mut() {
                                            panel.upstream_custom_model = false;
                                            if panel
                                                .connection
                                                .as_ref()
                                                .is_some_and(|c| c.is_upstream())
                                            {
                                                panel.connection = None;
                                            }
                                        }
                                        cx.notify();
                                    }))
                            })
                            .collect();
                    let prefill_model = in_use.clone();
                    model_items.push(
                        crate::chrome::DropdownItem::new(crate::i18n::text(
                            "shell.ai.panel.model-other",
                        ))
                        .icon("edit")
                        .on_select(std::rc::Rc::new(
                            move |editor, window, cx| {
                                if let Some(panel) = editor.ai_assistant.as_mut() {
                                    panel.upstream_custom_model = true;
                                    let field = panel.upstream_model_input.clone();
                                    let fill = prefill_model.clone();
                                    field.update(cx, |state, cx| {
                                        if !fill.is_empty() && state.value().trim().is_empty() {
                                            state.set_value(fill, window, cx);
                                        }
                                        state.focus(window, cx);
                                    });
                                }
                                cx.notify();
                            },
                        )),
                    );
                    let model_label = if known == Some(crate::ai::models::Models::Loading) {
                        crate::i18n::text("shell.ai.panel.model-loading")
                    } else if !in_use.is_empty() {
                        in_use.into()
                    } else {
                        preview_model.into()
                    };
                    col = col.child(crate::chrome::dropdown_row(
                        "",
                        crate::chrome::Dropdown::new(
                            "sorane-ai-model",
                            model_label,
                            model_items,
                            &editor,
                        )
                        .searchable(false)
                        .fill_width()
                        .disabled(disabled),
                    ));
                }
                if let Some(warn) = warning {
                    col = col.child(div().text_xs().text_color(cx.theme().danger).child(warn));
                } else if matches!(known, Some(crate::ai::models::Models::Failed(_))) {
                    col = col.child(
                        div()
                            .text_xs()
                            .text_color(crate::palette::rgb(crate::chrome::TEXT_SECONDARY))
                            .child(crate::i18n::text("shell.ai.panel.model-list-failed")),
                    );
                }
                Some(col.into_any_element())
            } else {
                None
            };

            (Some(picker.into_any_element()), model_section)
        };
        #[cfg(any(target_family = "wasm", target_os = "android"))]
        let panel_header: Option<AnyElement> = None;
        #[cfg(target_family = "wasm")]
        let model_caption = {
            let label = browser_models
                .iter()
                .find(|model| model.key == cfg.model)
                .map(|model| model.label.clone())
                .unwrap_or_else(|| cfg.model.clone());
            format!("モデル: {label}")
        };

        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        let sqlite_controls = (kind == AiDocKind::Xlsx).then(|| {
            use gpui_kit::component::Disableable as _;
            let selected = panel.analysis_sources.as_ref()
                .filter(|(file_id, _)| *file_id == self.file_id)
                .map(|(_, files)| files.iter().filter_map(|path| path.file_name())
                    .map(|name| name.to_string_lossy()).collect::<Vec<_>>().join("、"));
            let select = Button::new("ai-sqlite-select").outline().xsmall()
                .label("分析ファイルを選択")
                .disabled(streaming)
                .on_click(cx.listener(|this, _, window, cx| this.pick_analysis_sources(window, cx)));
            #[cfg(all(feature = "scenarios", any(target_os = "macos", target_os = "linux")))]
            let select = crate::scenario::button_probe::observe(select, "ai-sqlite-select".into());
            h_flex().gap_2().items_center().child(select)
                .when_some(selected, |row, name| row
                    .child(div().text_xs().truncate().child(name))
                    .child(Button::new("ai-sqlite-clear").ghost().xsmall().label("解除")
                        .disabled(streaming)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(panel) = this.ai_assistant.as_mut() {
                                panel.analysis_sources = None;
                                panel.json_lines_fields = None;
                                panel.json_lines_preview = None;
                                if let Some(review) = panel.assistant_review.as_mut() {
                                    review.check_trial = None;
                                }
                            }
                            cx.notify();
                        }))))
                .into_any_element()
        });
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        let sqlite_controls: Option<AnyElement> = None;

        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        let json_lines_controls = self.json_lines_field_controls(cx);
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        let json_lines_preview_controls = self.json_lines_preview_controls(cx);
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        let json_lines_preview_controls: Option<AnyElement> = None;
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        let json_lines_controls: Option<AnyElement> = None;

        let header = h_flex().w_full().items_center();
        #[cfg(not(any(target_family = "wasm", target_os = "android")))]
        let header = header.justify_end();
        #[cfg(target_os = "android")]
        let header = header.justify_between().child(self.android_chat_model_picker("android-sidebar-model", cx));
        #[cfg(target_family = "wasm")]
        let header = header.justify_between().child(if browser_models.is_empty() {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(model_caption)
                .into_any_element()
        } else {
            let selected = browser_models.iter().find(|model| model.key == cfg.model);
            let editor = cx.weak_entity();
            let items = browser_models
                .iter()
                .map(|model| {
                    let key = model.key.clone();
                    crate::chrome::DropdownItem::new(model.label.clone())
                        .checked(model.key == cfg.model)
                        .on_select(std::rc::Rc::new(move |editor, window, cx| {
                            editor.select_browser_model(key.clone(), window, cx);
                        }))
                })
                .collect();
            let label = selected
                .map(|model| model.label.clone())
                .unwrap_or_else(|| cfg.model.clone());
            crate::chrome::Dropdown::new("ai-header-model", label, items, &editor)
                .searchable(false)
                .into_any_element()
        });
        let header = header
            .child(
                h_flex()
                    .gap_1()
                    .when(tool_log_count > 0, |row| {
                        row.child(
                            Button::new("ai-assistant-logs")
                                .ghost()
                                .xsmall()
                                .label(if show_tool_logs {
                                    format!("ログ非表示 ({tool_log_count})")
                                } else {
                                    format!("ログ ({tool_log_count})")
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_ai_tool_logs(cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("ai-assistant-clear")
                            .ghost()
                            .xsmall()
                            .label("クリア")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_ai_assistant_history(cx);
                            })),
                    )
                    .when(!cfg!(target_os = "android"), |row| row.child(
                        Button::new("ai-assistant-settings")
                            .ghost()
                            .xsmall()
                            .label(if panel.show_settings { "閉じる" } else { "設定" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_ai_assistant_settings(cx);
                            })),
                    )),
            );

        #[cfg(target_os = "android")]
        let settings_box = self.android_chat_status(cx);
        #[cfg(not(any(target_family = "wasm", target_os = "android")))]
        let settings_box = show_settings.then(|| {
            use gpui_kit::component::Disableable as _;
            let disabled = streaming || panel.connecting || panel.assistant_review.is_some();
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let settings_tab = panel.settings_tab;
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let settings_tab = ();
            let box_ui = v_flex()
                .gap_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary.opacity(0.4));
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let box_ui = box_ui.child(
                h_flex()
                    .gap_1()
                    .child(
                        if settings_tab == AssistantSettingsTab::Builtin {
                            Button::new("ai-settings-tab-builtin").outline().xsmall()
                        } else {
                            Button::new("ai-settings-tab-builtin").ghost().xsmall()
                        }
                        .label("内蔵モデル")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(panel) = this.ai_assistant.as_mut() {
                                panel.settings_tab = AssistantSettingsTab::Builtin;
                                cx.notify();
                            }
                        })),
                    )
                    .child(
                        if settings_tab == AssistantSettingsTab::ExternalAgents {
                            Button::new("ai-settings-tab-external").outline().xsmall()
                        } else {
                            Button::new("ai-settings-tab-external").ghost().xsmall()
                        }
                        .label("外部エージェント")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(panel) = this.ai_assistant.as_mut() {
                                panel.settings_tab = AssistantSettingsTab::ExternalAgents;
                                cx.notify();
                            }
                        })),
                    )
                    .child(
                        if settings_tab == AssistantSettingsTab::ExternalMcp {
                            Button::new("ai-settings-tab-mcp").outline().xsmall()
                        } else {
                            Button::new("ai-settings-tab-mcp").ghost().xsmall()
                        }
                        .label("外部MCP")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(panel) = this.ai_assistant.as_mut() {
                                panel.settings_tab = AssistantSettingsTab::ExternalMcp;
                                panel.mcp_form_error = None;
                                cx.notify();
                            }
                        })),
                    ),
            );
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if settings_tab == AssistantSettingsTab::ExternalMcp {
                let active = crate::ai_assistant_mcp::load_config();
                let mcp_name_input = panel.mcp_name_input.clone();
                let mcp_command_input = panel.mcp_command_input.clone();
                let mcp_args_input = panel.mcp_args_input.clone();
                let mcp_form_error = panel.mcp_form_error.clone();
                return box_ui
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("内蔵Assistantにローカルstdio MCPを1台追加します。readOnlyHint=true のツールだけを公開し、返却内容は非信頼データとして扱います。秘密情報は引数へ保存しないでください。"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .child(active.as_ref().map_or_else(
                                || "現在は無効です。".to_string(),
                                |config| format!("有効: {} — {}", config.name, config.command_line_display()),
                            )),
                    )
                    .child(Input::new(&mcp_name_input).small())
                    .child(Input::new(&mcp_command_input).small())
                    .child(Input::new(&mcp_args_input).small())
                    .children(mcp_form_error.map(|err| {
                        div().text_xs().text_color(cx.theme().danger).child(err)
                    }))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                Button::new("ai-mcp-save")
                                    .outline()
                                    .small()
                                    .disabled(disabled)
                                    .label("保存して有効化")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.save_external_mcp_from_form(cx);
                                    })),
                            )
                            .child(
                                Button::new("ai-mcp-disable")
                                    .ghost()
                                    .small()
                                    .disabled(disabled || active.is_none())
                                    .label("無効化")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.disable_external_mcp(cx);
                                    })),
                            ),
                    );
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if settings_tab == AssistantSettingsTab::ExternalAgents {
                let registered = crate::ai_assistant_acp::available_external_agents();
                let selected_id = panel.selected_agent.clone();
                let presets: Vec<_> = crate::ai_assistant_acp::external_agent_presets()
                    .into_iter()
                    .filter(|preset| !registered.iter().any(|r| r.id == preset.id))
                    .collect();
                let agent_name_input = panel.agent_name_input.clone();
                let agent_command_input = panel.agent_command_input.clone();
                let agent_args_input = panel.agent_args_input.clone();
                let agent_form_error = panel.agent_form_error.clone();
                return box_ui
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("外部の AI エージェント CLI（ACP 対応）を登録すると、送信先のピッカーから切り替えて利用できます。"),
                    )
                    .when(!registered.is_empty(), |col| {
                        let list = registered.into_iter().fold(v_flex().gap_1(), |list, agent| {
                            let is_selected = selected_id.as_deref() == Some(agent.id.as_str());
                            let is_env = agent.id == "env-acp";
                            let select_id = agent.id.clone();
                            let remove_id = agent.id.clone();
                            list.child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .p_1()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .truncate()
                                                    .child(agent.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .truncate()
                                                    .child(agent.command_line_display()),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_1()
                                            .child(
                                                if is_selected {
                                                    Button::new(SharedString::from(format!("ai-ext-use-{}", agent.id)))
                                                        .primary()
                                                        .xsmall()
                                                        .label("選択中")
                                                } else {
                                                    Button::new(SharedString::from(format!("ai-ext-use-{}", agent.id)))
                                                        .outline()
                                                        .xsmall()
                                                        .label("使う")
                                                }
                                                .disabled(disabled)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.select_assistant_agent(Some(select_id.clone()), cx);
                                                })),
                                            )
                                            .when(!is_env, |row| {
                                                row.child(
                                                    Button::new(SharedString::from(format!("ai-ext-del-{}", agent.id)))
                                                        .ghost()
                                                        .xsmall()
                                                        .label("削除")
                                                        .disabled(disabled)
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.remove_external_agent(&remove_id, cx);
                                                        })),
                                                )
                                            }),
                                    ),
                            )
                        });
                        col.child(list)
                    })
                    .when(!presets.is_empty(), |col| {
                        let preset_row = presets.into_iter().fold(
                            h_flex().flex_wrap().gap_1(),
                            |row, preset| {
                                let detected = crate::ai_assistant_acp::command_exists(&preset.command);
                                let label = if detected {
                                    format!("+ {} (検出)", preset.name)
                                } else {
                                    format!("+ {}", preset.name)
                                };
                                let preset_id = preset.id.clone();
                                row.child(
                                    Button::new(SharedString::from(format!("ai-ext-preset-{preset_id}")))
                                        .outline()
                                        .xsmall()
                                        .label(label)
                                        .disabled(disabled)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.add_external_agent_preset(preset.clone(), cx);
                                        })),
                                )
                            },
                        );
                        col.child(
                            v_flex()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("プリセットから追加"),
                                )
                                .child(preset_row),
                        )
                    })
                    .child(
                        v_flex()
                            .gap_1()
                            .pt_1()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("カスタムエージェントを追加"),
                            )
                            .child(Input::new(&agent_name_input).small())
                            .child(Input::new(&agent_command_input).small())
                            .child(Input::new(&agent_args_input).small())
                            .children(agent_form_error.map(|err| {
                                div().text_xs().text_color(cx.theme().danger).child(err)
                            }))
                            .child(
                                Button::new("ai-ext-add")
                                    .outline()
                                    .small()
                                    .disabled(disabled)
                                    .label("追加して使う")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_external_agent_from_form(window, cx);
                                    })),
                            ),
                    );
            }
            let _ = settings_tab;
            let device_flow = panel.copilot_device_flow.clone();
            let device_polling = panel.copilot_device_polling;
            let source_label = crate::ai_client::copilot_token_source_label();
            let mut copilot_sec = v_flex()
                .gap_2()
                .pt_1()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("GitHub Copilot 認証"),
                )
                .children(source_label.map(|label| {
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("現在の認証: {label}"))
                }));
            if let Some(flow) = device_flow {
                let verify_url = flow.verification_uri.clone();
                copilot_sec = copilot_sec
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("認証コード（コピー済み）: {}", flow.user_code)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("ブラウザで GitHub にコードを入力して承認すると自動で接続します。"),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("ai-copilot-open-device-url")
                                    .primary()
                                    .xsmall()
                                    .label("認証ページを開く")
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.open_url(&verify_url);
                                    })),
                            )
                            .child(
                                Button::new("ai-copilot-cancel-device")
                                    .ghost()
                                    .xsmall()
                                    .label("キャンセル")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_copilot_device_sign_in(cx);
                                    })),
                            ),
                    );
            } else {
                copilot_sec = copilot_sec.child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("ai-copilot-device-signin")
                                .primary()
                                .small()
                                .disabled(disabled || device_polling)
                                .label(if device_polling {
                                    "コード取得中…"
                                } else {
                                    "GitHub Copilot にサインイン"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.start_copilot_device_sign_in(cx);
                                })),
                        )
                        .child(
                            Button::new("ai-copilot-signout")
                                .ghost()
                                .small()
                                .disabled(disabled)
                                .label("サインアウト")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sign_out_copilot_session(cx);
                                })),
                        ),
                );
            }
            copilot_sec = copilot_sec
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("または、Account permissions で Copilot Requests (Read-only) を付与した Fine-grained PAT (github_pat_...) を入力:"),
                )
                .child(Input::new(&copilot_token_input).small())
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("ai-assistant-save-copilot-token")
                                .outline()
                                .small()
                                .disabled(disabled)
                                .label("PAT を保存して接続")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.save_copilot_pat_and_connect(cx);
                                })),
                        )
                        .child(
                            Button::new("ai-assistant-create-pat")
                                .ghost()
                                .small()
                                .label("GitHub で PAT を作成")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.open_url(sorane_github::GITHUB_FINE_GRAINED_PAT_NEW_URL);
                                })),
                        ),
                );

            box_ui
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("接続設定（OpenAI / Claude / Gemini / ローカル LLM / Bedrock）"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("API キー・エンドポイント・AWS プロファイル / SSO は「設定 > AI」で管理しています。"),
                        )
                        .child(
                            Button::new("ai-assistant-open-ai-settings")
                                .outline()
                                .small()
                                .disabled(disabled)
                                .label("設定 > AI を開く")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    crate::settings_dialog::open_at(
                                        crate::settings_dialog::CATEGORY_AI,
                                        cx,
                                    );
                                })),
                        ),
                )
                .child(self.render_mobile_google_settings(
                    "assistant-mobile-google-login",
                    "assistant-mobile-google-logout",
                    cx,
                ))
                .child(copilot_sec)
                .children(
                    panel
                        .connection_error
                        .as_ref()
                        .map(|error| div().text_xs().text_color(cx.theme().danger).child(error.clone())),
                )
        });
        #[cfg(target_family = "wasm")]
        let settings_box = show_settings.then(|| {
            use gpui_kit::component::Disableable as _;
            let provider = BrowserProvider::load();
            let options: Vec<_> = BrowserProvider::ALL
                .into_iter()
                .map(|option| {
                    crate::chrome::DropdownItem::new(option.label())
                        .checked(provider == option)
                        .on_select(std::rc::Rc::new(move |editor, window, cx| {
                            editor.select_browser_provider(option, window, cx);
                        }))
                })
                .collect();
            let mut box_ui = v_flex()
                .gap_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary.opacity(0.4))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("接続先 API"),
                )
                .child(
                    crate::chrome::Dropdown::new(
                        "ai-browser-provider",
                        provider.label(),
                        options,
                        &cx.weak_entity(),
                    )
                    .searchable(false)
                    .fill_width()
                    .disabled(streaming),
                );
            if provider == BrowserProvider::GitHubCopilot {
                box_ui = box_ui
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("GitHub App ログインで拒否される場合は、Account permissions で Copilot Requests (Read-only) を付与した Fine-grained PAT (github_pat_...) を入力してください。"),
                    )
                    .child(Input::new(&copilot_token_input).small())
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("ai-browser-save-copilot")
                                    .primary()
                                    .small()
                                    .disabled(streaming)
                                    .label("保存してモデル一覧を取得")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.save_browser_ai_settings(cx);
                                    })),
                            )
                            .child(
                                Button::new("ai-browser-create-pat")
                                    .outline()
                                    .small()
                                    .label("GitHub で PAT を作成")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.open_url(sorane_github::GITHUB_FINE_GRAINED_PAT_NEW_URL);
                                    })),
                            ),
                    );
            } else if provider == BrowserProvider::GoogleGeminiOAuth {
                box_ui = box_ui
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Google アカウントでログインすると、API キーなしで Gemini を利用できます（未ログインまたは権限不足の場合は下から認証してください）。"),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("ai-browser-google-login")
                                    .primary()
                                    .small()
                                    .disabled(streaming)
                                    .label("Google でログイン（Gemini 連携）")
                                    .on_click(cx.listener(|_, _, _, _| {
                                        crate::web::trigger_start_action("google-login-gemini");
                                    })),
                            )
                            .child(
                                Button::new("ai-browser-google-refresh")
                                    .outline()
                                    .small()
                                    .disabled(streaming)
                                    .label("モデル一覧を再取得")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.load_ai_browser_catalog(cx);
                                    })),
                            ),
                    );
            } else {
                box_ui = box_ui
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("エンドポイント URL と API キーを設定してモデル一覧を取得できます（ブラウザから直接接続します）。"),
                    )
                    .child(Input::new(&base_url_input).small())
                    .child(Input::new(&model_input).small())
                    .child(Input::new(&api_key_input).small())
                    .child(
                        Button::new("ai-browser-save-settings")
                            .primary()
                            .small()
                            .disabled(streaming)
                            .label("保存してモデル一覧を取得")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_browser_ai_settings(cx);
                            })),
                    );
            }
            box_ui
        });
        #[cfg(target_family = "wasm")]
        let browser_box = {
            let selected = browser_models.iter().find(|model| model.key == cfg.model);
            let editor = cx.weak_entity();
            let items = browser_models
                .iter()
                .map(|model| {
                    let key = model.key.clone();
                    crate::chrome::DropdownItem::new(model.label.clone())
                        .checked(model.key == cfg.model)
                        .on_select(std::rc::Rc::new(move |editor, window, cx| {
                            editor.select_browser_model(key.clone(), window, cx);
                        }))
                })
                .collect();
            let label = selected.map(|model| model.label.clone()).unwrap_or_else(|| "モデル".to_string());
            let mut column = v_flex().gap_1().child(
                crate::chrome::Dropdown::new("ai-browser-model", label, items, &editor)
                    .searchable(false)
                    .fill_width(),
            );
            if let Some(model) = selected {
                if let (Some(input), Some(output)) = (&model.input_price, &model.output_price) {
                    column = column.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("100万トークンあたり入力 {input}、出力 {output}")),
                    );
                }
                if let Some(note) = &model.note {
                    column = column.child(div().text_xs().child(note.clone()));
                }
            }
            if !browser_status.is_empty() {
                column = column.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(browser_status.clone()),
                );
            }
            if browser_status.contains("ログイン") {
                column = column.child(
                    Button::new("ai-browser-login")
                        .outline()
                        .xsmall()
                        .label("ログイン画面へ")
                        .on_click(cx.listener(|_, _, _, _| open_browser_login())),
                );
            }
            Some(column.into_any_element())
        };
        #[cfg(not(target_family = "wasm"))]
        let browser_box: Option<gpui::AnyElement> = None;
        #[cfg(target_family = "wasm")]
        let browser_pending_box = browser_pending.as_ref().map(|pending| {
            v_flex()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .child(div().text_xs().child(if !pending.prefix_ok && !pending.selection_fits {
                    if pending.selection_over {
                        "選択範囲も、開いている文書も、このモデルの上限を超えています。範囲を狭めるか、指示を短くしてから、入力に戻してください。"
                    } else {
                        "指示が長いため、文書を添えられません。指示を短くしてから、もう一度送ってください。"
                    }
                } else {
                    "開いている文書は、このモデルに一度に送れる文字数を超えています。送る範囲を選んでください。"
                }))
                .when(pending.selection_over && pending.prefix_ok, |column| {
                    column.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("選択範囲も上限を超えています。"),
                    )
                })
                .when(pending.prefix_ok, |column| {
                    column.child(
                        Button::new("ai-browser-prefix")
                            .outline()
                            .xsmall()
                            .label("収まる先頭から送る")
                            .on_click(cx.listener(|this, _, window, cx| this.confirm_browser_prefix(window, cx))),
                    )
                })
                .when(pending.selection_fits, |column| {
                    column.child(
                        Button::new("ai-browser-selection")
                            .outline()
                            .xsmall()
                            .label("選択範囲だけ送る")
                            .on_click(cx.listener(|this, _, window, cx| this.confirm_browser_selection(window, cx))),
                    )
                })
                .child(
                    Button::new("ai-browser-restore")
                        .ghost()
                        .xsmall()
                        .label("やめて入力に戻す")
                        .on_click(cx.listener(|this, _, window, cx| this.restore_browser_prompt(window, cx))),
                )
                .into_any_element()
        });
        #[cfg(not(target_family = "wasm"))]
        let browser_pending_box: Option<gpui::AnyElement> = None;
        let review_box = panel.assistant_review.as_ref().map(|review| {
            let is_credential = review.credential.is_some();
            let apply = Button::new("ai-workbook-apply").primary().small()
                .label(if is_credential { "署名して作成" } else { "適用" })
                .on_click(cx.listener(|this, _, _, cx| {
                    let _ = this.finish_assistant_review(true, cx);
                }));
            #[cfg(all(feature = "scenarios", any(target_os = "macos", target_os = "linux")))]
            let apply = crate::scenario::button_probe::observe(apply, "ai-workbook-apply".into());
            let discard = Button::new("ai-workbook-discard").ghost().small().label("破棄")
                .on_click(cx.listener(|this, _, _, cx| {
                    let _ = this.finish_assistant_review(false, cx);
                }));
            #[cfg(all(feature = "scenarios", any(target_os = "macos", target_os = "linux")))]
            let discard = crate::scenario::button_probe::observe(discard, "ai-workbook-discard".into());
            let changes = report_check_changes(&review.turn);
            let check_review = (!changes.is_empty()).then(|| {
                let toggle = Button::new("assistant-report-check-sql").small()
                    .label(if review.check_sql_open { "チェックのSQLを閉じる" } else { "チェックのSQLを比較" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(review) = this.ai_assistant.as_mut().and_then(|panel| panel.assistant_review.as_mut()) {
                            review.check_sql_open = !review.check_sql_open;
                            cx.notify();
                        }
                    }));
                #[cfg(all(feature = "scenarios", any(target_os = "macos", target_os = "linux")))]
                let toggle = crate::scenario::button_probe::observe(toggle, "assistant-report-check-sql".into());

                v_flex().gap_1()
                    .child(div().text_sm().child("帳票チェック"))
                    .child(toggle)
                    .child(div().id("assistant-report-check-changes").max_h(px(200.0)).overflow_y_scroll()
                        .child(v_flex().gap_2().children(changes.iter().map(|change| {
                            v_flex().gap_1().child(report_check_review_text(change.summary()))
                                .when(review.check_sql_open, |row| row.child(report_check_review_text(change.sql_details())))
                        }))))
            });
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            let check_trial = (!changes.is_empty()).then(|| {
                use gpui_kit::component::Disableable as _;
                let selected = panel.analysis_sources.as_ref().filter(|(id, _)| *id == self.file_id)
                    .map_or(&[][..], |(_, paths)| paths.as_slice());
                let busy = review.check_trial.as_ref().is_some_and(|trial| trial.outcome.is_none());
                let tables: std::collections::BTreeSet<_> = changes.iter().map(|change| change.table)
                    .filter(|table| review.turn.draft.presentation().workbook.as_ref()
                        .is_some_and(|book| book.query_reports.contains_key(*table)))
                    .collect();
                let buttons = tables.into_iter().enumerate().map(|(index, table)| {
                    let table = table.to_owned();
                    let definition = &review.turn.draft.presentation().workbook.as_ref().unwrap().query_reports[&table];
                    let explicit = review.check_bindings.get(&table);
                    let ready = report_trial_paths(definition, selected, explicit).is_ok();
                    let bindings = definition["sources"].as_array().into_iter().flatten().enumerate().map(|(slot, source)| {
                        let table = table.clone();
                        let name = source["file"].as_str().unwrap_or_default();
                        let label = explicit.and_then(|files| files.get(&slot))
                            .and_then(|path| path.file_name())
                            .map_or_else(|| format!("{name} に割り当て"), |file| format!("{name} → {}", file.to_string_lossy()));
                        let id = SharedString::from(format!("assistant-check-binding-{index}-{slot}"));
                        let button = Button::new(id.clone()).small().label(label).disabled(busy)
                            .on_click(cx.listener(move |this, _, window, cx| this.pick_trial_binding(table.clone(), slot, window, cx)));
                        #[cfg(all(feature = "scenarios", any(target_os = "macos", target_os = "linux")))]
                        let button = crate::scenario::button_probe::observe(button, id.into());
                        button
                    }).collect::<Vec<_>>();
                    let id = SharedString::from(format!("assistant-check-trial-{index}"));
                    let button = Button::new(id.clone()).small().label(format!("{table} のチェックを試す"))
                        .disabled(!ready || busy)
                        .on_click(cx.listener(move |this, _, _, cx| this.trial_report_checks(table.clone(), cx)));
                    #[cfg(all(feature = "scenarios", any(target_os = "macos", target_os = "linux")))]
                    let button = crate::scenario::button_probe::observe(button, id.into());
                    v_flex().gap_1().children(bindings).child(button)
                });
                v_flex().gap_1().children(buttons)
                    .children(review.check_trial.as_ref().map(|trial| {
                        div().id("assistant-check-trial-result").max_h(px(140.0)).overflow_y_scroll()
                            .child(report_check_review_text(trial.text()))
                    }))
                    .into_any_element()
            });
            #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
            let check_trial: Option<AnyElement> = None;
            v_flex()
                .gap_2()
                .p_2()
                .rounded_md()
                .bg(cx.theme().secondary.opacity(0.5))
                .child(div().text_sm().child(if is_credential { "資格情報の確認" } else { "変更案" }))
                .when(kind == AiDocKind::Xlsx && !is_credential, |card| card.child(div().text_xs().child("数式の表示値は、適用時の再計算で変わる場合があります。")))
                .child(div().id("ai-workbook-preview").max_h(px(180.0)).overflow_y_scroll()
                    .text_xs().child(review.preview.clone()))
                .children(check_review)
                .when(review.turn.source_edit.as_ref().is_some_and(|source| source.preview.is_some()), |card| {
                    card.child(Button::new("ai-source-slide-preview").small().label("スライドをプレビュー")
                        .on_click(cx.listener(|this, _, _, cx| this.open_source_slide_preview(cx))))
                })
                .child(h_flex().gap_2().child(apply).child(discard))
                .children(check_trial)
                .into_any_element()
        });
        let awaiting_review = review_box.is_some();

        let (intro, quick_actions): (&str, Vec<(&'static str, &'static str, &'static str)>) =
            match kind {
                AiDocKind::Xlsx => (
                    "セル範囲の集計、数式の作成、書式設定などを指示できます。",
                    vec![
                        (
                            "ai-quick-1",
                            "選択範囲を要約",
                            "現在の選択範囲（なければ使用範囲）を読み取って内容を要約してください。",
                        ),
                        (
                            "ai-quick-2",
                            "表を見やすく整形",
                            "アクティブシートの表を確認し、見出しを太字・背景色付きにし、罫線と数値書式を整えてください。",
                        ),
                        (
                            "ai-quick-3",
                            "機械可読性チェック",
                            "このブックの機械可読性をチェックし、改善点があれば報告してください。",
                        ),
                    ],
                ),
                AiDocKind::Pptx => (
                    "スライドの要約、テキスト編集、ノート作成、新規スライド追加などを指示できます。",
                    vec![
                        (
                            "ai-quick-1",
                            "プレゼン全体を要約",
                            "プレゼンテーション全体の構成と要点を要約してください。",
                        ),
                        (
                            "ai-quick-2",
                            "現在のスライドを整理",
                            "現在のスライドの内容を読み取り、より簡潔で分かりやすい表現に整えてください。",
                        ),
                        (
                            "ai-quick-3",
                            "スピーカーノートを作成",
                            "現在のスライドの内容に基づいて発表用のスピーカーノートを作成し、設定してください。",
                        ),
                    ],
                ),
                AiDocKind::Docx => (
                    "文書の要約、文章の校正・書き換え、段落の整形などを指示できます。",
                    vec![
                        (
                            "ai-quick-1",
                            "文書全体を要約",
                            "文書全体の段落を読み取って要点を要約してください。",
                        ),
                        (
                            "ai-quick-2",
                            "文章を校正・推敲",
                            "先頭の段落を読み取り、誤字脱字や読みやすさの改善案を提案してください。",
                        ),
                        (
                            "ai-quick-3",
                            "見出し・構成を提案",
                            "文書の内容に基づいて見出しや章立ての改善案を提案してください。",
                        ),
                    ],
                ),
            };

        #[cfg(target_os = "android")]
        let (intro, quick_actions) = if panel.connection_choice == ConnectionChoice::OnDevice {
            ("入力したテキストを端末内で処理します。文書の操作は接続済みの外部モデルで使えます。", Vec::new())
        } else {
            (intro, quick_actions)
        };
        let mut msg_list = v_flex().gap_2();
        if messages.is_empty() && streaming_text.is_empty() {
            let mut quick_col = v_flex().gap_1();
            for (id, label, prompt_text) in quick_actions {
                let prompt_owned = prompt_text.to_string();
                quick_col = quick_col.child(
                    Button::new(id)
                        .outline()
                        .xsmall()
                        .label(label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.submit_ai_assistant_text(prompt_owned.clone(), window, cx);
                        })),
                );
            }
            msg_list = msg_list
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(intro),
                )
                .child(quick_col);
        }
        let border = cx.theme().border;
        let editor = cx.weak_entity();
        let open_document: crate::markdown_view::DocumentLinkHandler = std::rc::Rc::new(move |href, window, cx| {
            let _ = editor.update(cx, |editor, cx| editor.open_chat_document(href, window, cx));
        });
        for (idx, msg) in messages.iter().enumerate() {
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            let has_references = !msg.folder_references.is_empty();
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
            let has_references = false;
            let has_cards = !msg.cards.is_empty();
            if msg.kind == UiMessageKind::Tool && !show_tool_logs && !has_references && !has_cards {
                continue;
            }
            let (bg, fg) = match msg.kind {
                UiMessageKind::User => (cx.theme().primary.opacity(0.12), cx.theme().foreground),
                UiMessageKind::Assistant => {
                    (cx.theme().secondary.opacity(0.5), cx.theme().foreground)
                }
                UiMessageKind::Tool => (
                    cx.theme().secondary.opacity(0.25),
                    cx.theme().muted_foreground,
                ),
                UiMessageKind::Error => (cx.theme().danger.opacity(0.15), cx.theme().danger),
            };
            #[cfg(target_family = "wasm")]
            let replacement_ui = msg.replacement.as_ref().map(|target| {
                if msg.preview_replacement {
                    v_flex()
                        .gap_1()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .pt_1()
                        .child(div().text_xs().child("置換前"))
                        .child(div().text_xs().child(target.before.clone()))
                        .child(div().text_xs().child("置換後"))
                        .child(div().text_xs().child(msg.text.clone()))
                        .child(h_flex().gap_1().justify_end()
                            .child(Button::new(("ai-replacement-cancel", idx)).ghost().xsmall().label("キャンセル")
                                .on_click(cx.listener(move |this, _, _, cx| this.set_ai_replacement_preview(idx, false, cx))))
                            .child(Button::new(("ai-replacement-apply", idx)).primary().xsmall().label("選択範囲を置換")
                                .on_click(cx.listener(move |this, _, window, cx| this.apply_browser_replacement(idx, window, cx)))))
                        .into_any_element()
                } else {
                    Button::new(("ai-replacement-preview", idx)).outline().xsmall().label("置換をプレビュー")
                        .on_click(cx.listener(move |this, _, _, cx| this.set_ai_replacement_preview(idx, true, cx)))
                        .into_any_element()
                }
            });
            #[cfg(not(target_family = "wasm"))]
            let replacement_ui: Option<AnyElement> = None;
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            let folder_links = msg.folder_references.iter().enumerate().map(|(reference_index, reference)| {
                let reference = reference.clone();
                Button::new(("ai-folder-reference", (idx * 8 + reference_index) as u64))
                    .ghost().xsmall().label(reference.label())
                    .on_click(cx.listener(move |editor, _, window, cx| editor.open_folder_reference(&reference, window, cx)))
            });
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
            let folder_links = std::iter::empty::<AnyElement>();
            let attachment_links = msg.attachments.iter().enumerate().map(|(att_idx, att)| {
                let att = att.clone();
                Button::new(("ai-attachment-link", (idx * 16 + att_idx) as u64))
                    .ghost()
                    .xsmall()
                    .label(format!("📎 {}", att.name))
                    .on_click(cx.listener(move |editor, _, _, cx| {
                        editor.open_chat_attachment_in_new_tab(&att, cx);
                    }))
            });
            let card_elements: Vec<AnyElement> = msg
                .cards
                .iter()
                .enumerate()
                .map(|(card_idx, card)| {
                    crate::ai_chat_cards::render_chat_card(
                        card,
                        &format!("ai-sidebar-card-{idx}-{card_idx}"),
                        streaming,
                        cx,
                    )
                })
                .collect();
            msg_list = msg_list.child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .p_2()
                    .gap_1()
                    .rounded_md()
                    .bg(bg)
                    .child(crate::ai_chat_cards::render_chat_message_body(
                        &msg.kind,
                        &msg.text,
                        &format!("ai-sidebar-msg-{idx}"),
                        12.,
                        fg,
                        border,
                        Some(&open_document),
                    ))
                    .children(card_elements)
                    .children(replacement_ui)
                    .children(attachment_links)
                    .children(folder_links)
                    .children(Self::ai_message_copy_button(msg, idx, cx)
                        .map(|button| h_flex().justify_end().child(button))),
            );
        }
        if !streaming_text.is_empty() {
            msg_list = msg_list.child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .p_2()
                    .gap_1()
                    .rounded_md()
                    .bg(cx.theme().secondary.opacity(0.5))
                    .child(crate::ai_chat_cards::render_chat_message_body(
                        &UiMessageKind::Assistant,
                        &streaming_text,
                        "ai-sidebar-streaming",
                        12.,
                        cx.theme().foreground,
                        border,
                        Some(&open_document),
                    ))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(crate::busy_mark::busy_mark(12., cx.theme().primary)),
                    ),
            );
        }

        let theme = cx.theme().clone();
        let can_scroll_down = self.sorane_ai_can_scroll_down();
        let to_bottom = div()
            .id("ai-assistant-to-bottom")
            .absolute()
            .bottom_2()
            .right_3()
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(theme.background)
            .border_1()
            .border_color(theme.border)
            .shadow_md()
            .cursor_pointer()
            .hover(|d| d.bg(theme.secondary))
            .active(|d| d.bg(theme.secondary_active))
            .tooltip(|window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(crate::i18n::text(
                    "shell.ai.panel.to-bottom",
                ))
                .build(window, cx)
            })
            .child(crate::chrome::icon("arrow_downward", 20., theme.foreground))
            .on_click(cx.listener(|this, _, window, cx| this.sorane_ai_scroll_to_bottom(window, cx)));
        let scrollable_msgs = div()
            .id("ai-assistant-msg-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll_handle)
            .child(msg_list);
        let conversation = div()
            .id("ai-assistant-conversation")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
            .child(scrollable_msgs)
            .when(can_scroll_down, |d| d.child(to_bottom));

        let top_controls = v_flex().w_full().flex_none().gap_2();
        #[cfg(not(any(target_family = "wasm", target_os = "android")))]
        let top_controls = top_controls.children(model_section);
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        let top_controls = top_controls
            .when(self.folder_pane.is_none(), |col| {
                col.child(
                    Button::new("ai-open-folder")
                        .outline()
                        .xsmall()
                        .label(crate::i18n::text("file.open-folder"))
                        .on_click(cx.listener(|editor, _, window, cx| editor.pick_folder(window, cx))),
                )
            })
            .when_some(self.folder_pane.as_ref(), |col, pane| {
                col.child(
                    v_flex()
                        .gap_1()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!(
                            "{} · {}",
                            crate::i18n::text("folder.reference"),
                            pane.folder.name()
                        ))
                        .child(crate::i18n::text("folder.model-disclosure"))
                        .child(
                            crate::chrome::Checkbox::new("ai-workspace-instructions")
                                .label(crate::i18n::text("ai.workspace-instructions"))
                                .checked(pane.use_agent_instructions)
                                .disabled(streaming)
                                .on_click(cx.listener(|editor, checked: &bool, _, cx| {
                                    if let Some(pane) = editor.folder_pane.as_mut() {
                                        pane.use_agent_instructions = *checked;
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            crate::chrome::Checkbox::new("ai-workspace-memory")
                                .label(crate::i18n::text("ai.workspace-memory"))
                                .checked(pane.use_agent_memory)
                                .disabled(streaming)
                                .on_click(cx.listener(|editor, checked: &bool, _, cx| {
                                    if let Some(pane) = editor.folder_pane.as_mut() {
                                        pane.use_agent_memory = *checked;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
            });
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        let report_refresh = panel
            .report_refresh_handoff
            .as_ref()
            .filter(|handoff| {
                !streaming
                    && !awaiting_review
                    && handoff.file_id == self.file_id
                    && self
                        .presentation()
                        .workbook
                        .as_ref()
                        .and_then(|book| book.query_reports.get(&handoff.table))
                        == Some(&handoff.definition)
            })
            .map(|handoff| {
                let button = Button::new("assistant-report-refresh-handoff")
                    .small()
                    .label(format!("このファイルで {} の更新プレビューへ", handoff.table))
                    .on_click(cx.listener(|this, _, _, cx| this.open_reviewed_report_refresh(cx)));
                #[cfg(all(feature = "scenarios", any(target_os = "macos", target_os = "linux")))]
                let button = crate::scenario::button_probe::observe(
                    button,
                    "assistant-report-refresh-handoff".into(),
                );
                button.into_any_element()
            });
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        let report_refresh: Option<AnyElement> = None;
        let top_controls = top_controls
            .child(header)
            .children(sqlite_controls)
            .children(json_lines_preview_controls)
            .children(json_lines_controls)
            .children(browser_box)
            .children(settings_box.map(|el| {
                div()
                    .id("ai-assistant-settings-scroll")
                    .w_full()
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .flex_none()
                    .child(el)
            }))
            .children(browser_pending_box)
            .children(review_box.map(|el| {
                div()
                    .id("ai-assistant-review-scroll")
                    .w_full()
                    .max_h(px(280.))
                    .overflow_y_scroll()
                    .flex_none()
                    .child(el)
            }))
            .children(report_refresh);

        #[cfg(target_family = "wasm")]
        let rewrite_button = (kind == AiDocKind::Docx && !streaming && !awaiting_review).then(|| {
            Button::new("ai-rewrite-selection")
                .outline()
                .xsmall()
                .label("選択範囲の書き換え案")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.submit_browser_assistant(
                        "選択した文章を、意味を変えずに読みやすく書き換えてください。書き換えた本文だけを、見出し・説明・Markdownの装飾を付けずに返してください。".into(),
                        true,
                        window,
                        cx,
                    );
                }))
        });
        #[cfg(not(target_family = "wasm"))]
        let rewrite_button: Option<Button> = None;
        let skill_picker = {
            let skills = self.available_assistant_skills();
            (!skills.is_empty()).then(|| {
                let selected = panel.selected_skill.as_ref();
                let mut options = vec![crate::chrome::DropdownItem::new(crate::i18n::text(
                    "ai.skill-none",
                ))
                .checked(selected.is_none())
                .on_select(std::rc::Rc::new(|editor, _, cx| {
                    editor.select_assistant_skill(None, cx)
                }))];
                options.extend(skills.into_iter().map(|skill| {
                    let name = skill.name.clone();
                    let prefix = if skill.builtin { "[内蔵] " } else { "" };
                    crate::chrome::DropdownItem::new(format!(
                        "{prefix}{name} — {}",
                        skill.description
                    ))
                    .checked(selected.is_some_and(|s| s.metadata.name == name))
                    .on_select(std::rc::Rc::new(move |editor, _, cx| {
                        editor.select_assistant_skill(Some(&name), cx)
                    }))
                }));
                let label = selected
                    .map(|skill| skill.metadata.name.clone().into())
                    .unwrap_or_else(|| crate::i18n::text("ai.skills"));
                v_flex()
                    .gap_1()
                    .child(
                        crate::chrome::Dropdown::new(
                            "ai-skill-picker",
                            label,
                            options,
                            &cx.weak_entity(),
                        )
                        .fill_width()
                        .disabled(streaming || awaiting_review),
                    )
                    .children(selected.map(|skill| {
                        div()
                            .id("ai-skill-preview")
                            .max_h(px(110.0))
                            .overflow_y_scroll()
                            .text_xs()
                            .whitespace_normal()
                            .child(skill.instructions.clone())
                    }))
            })
        };
        let attachment_chips = (!panel.pending_attachments.is_empty()).then(|| {
            let theme = cx.theme();
            let mut att_row = h_flex().w_full().flex_wrap().gap_1().items_center();
            for (att_idx, att) in panel.pending_attachments.iter().enumerate() {
                let att_open = att.clone();
                att_row = att_row.child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .py(px(2.))
                        .rounded(px(999.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.secondary.opacity(0.35))
                        .child(
                            div()
                                .id(("ai-sidebar-pending-att", att_idx as u64))
                                .text_xs()
                                .text_color(theme.foreground)
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .child(format!("📎 {}", att.name))
                                .on_click(cx.listener(move |editor, _, _, cx| {
                                    editor.open_chat_attachment_in_new_tab(&att_open, cx);
                                })),
                        )
                        .child(
                            div()
                                .id(("ai-sidebar-pending-att-rm", att_idx as u64))
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .cursor_pointer()
                                .hover(|s| s.text_color(theme.foreground))
                                .child("×")
                                .on_click(cx.listener(move |editor, _, _, cx| {
                                    if let Some(p) = editor.ai_assistant.as_mut()
                                        && att_idx < p.pending_attachments.len()
                                    {
                                        p.pending_attachments.remove(att_idx);
                                        cx.notify();
                                    }
                                })),
                        ),
                );
            }
            att_row
        });
        let composer_control_size = px(ibis_office_base::touch_mode::control_size(32.));
        let action_btn = {
            use gpui_kit::component::Disableable as _;
            if streaming {
                crate::chrome::action_button("ai-assistant-stop")
                    .label(crate::i18n::text("shell.ai.panel.stop"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stop_ai_assistant(cx);
                    }))
                    .into_any_element()
            } else {
                crate::chrome::primary_button("ai-assistant-send")
                    .label(crate::i18n::text("shell.ai.panel.send"))
                    .disabled(awaiting_review)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.send_ai_assistant_prompt(window, cx);
                    }))
                    .into_any_element()
            }
        };
        let voice_controls = h_flex().gap_2().items_center();
        #[cfg(target_family = "wasm")]
        let voice_controls = voice_controls.when(!streaming && !awaiting_review, |row| {
            row.child(
                Button::new("ai-assistant-voice")
                    .outline()
                    .small()
                    .h(composer_control_size)
                    .min_h(composer_control_size)
                    .min_w(composer_control_size)
                    .accessibility_label("音声入力")
                    .tooltip("音声入力")
                    .icon(gpui_kit::component::Icon::new(crate::icons::Material("mic")).size(px(16.)))
                    .on_click(cx.listener(|_, _, _, _| {
                        crate::web::trigger_start_action("open-gemini-live");
                    })),
            )
        });
        #[cfg(target_os = "android")]
        let voice_controls = voice_controls.when(
            !streaming && !awaiting_review && panel.connection_choice == ConnectionChoice::GoogleOAuth,
            |row| {
                let live_active = panel.android_live_voice.active;
                let live_muted = panel.android_live_voice.muted;
                let row = if live_active {
                    row.child(
                        Button::new("ai-assistant-voice-mute")
                            .outline()
                            .small()
                            .h(composer_control_size)
                            .min_h(composer_control_size)
                            .min_w(composer_control_size)
                            .label(if live_muted { "解除" } else { "ミュート" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_android_live_mute(cx);
                            })),
                    )
                } else {
                    row
                };
                let voice_label = if live_active {
                    "音声入力を停止"
                } else {
                    "音声入力"
                };
                row.child(
                    Button::new("ai-assistant-voice")
                        .when(live_active, |b| b.danger())
                        .when(!live_active, |b| b.outline())
                        .small()
                        .h(composer_control_size)
                        .min_h(composer_control_size)
                        .min_w(composer_control_size)
                        .accessibility_label(voice_label)
                        .tooltip(voice_label)
                        .icon(gpui_kit::component::Icon::new(crate::icons::Material("mic")).size(px(16.)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_android_live_voice(cx);
                        })),
                )
            },
        );
        let footer = v_flex()
            .flex_none()
            .w_full()
            .gap_2()
            .children(rewrite_button)
            .children(attachment_chips)
            .children(skill_picker)
            .child(self.wrap_assistant_prompt_actions(
                "ai-assistant-input",
                &prompt_input,
                crate::chrome::text_area_field(&prompt_input),
                cx,
            ))
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .text_color(crate::palette::rgb(crate::chrome::TEXT_SECONDARY))
                            .child(crate::ai::panel::send_key_guide()),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .when(!streaming && !awaiting_review, |row| {
                                row.child(
                                    crate::chrome::action_button("ai-assistant-attach")
                                        .outline()
                                        .small()
                                        .h(composer_control_size)
                                        .min_h(composer_control_size)
                                        .min_w(composer_control_size)
                                        .accessibility_label("ファイルを添付")
                                        .tooltip("ファイルを添付")
                                        .icon(
                                            gpui_kit::component::Icon::new(crate::icons::Material(
                                                "attachment",
                                            ))
                                            .size(px(16.)),
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.pick_chat_attachments(window, cx);
                                        })),
                                )
                            })
                            .child(voice_controls)
                            .child(action_btn),
                    ),
            );

        #[cfg(target_os = "android")]
        let footer = if panel.android_live_voice.active && !panel.android_live_voice.status.is_empty() {
            v_flex()
                .flex_none()
                .w_full()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().accent)
                        .child(format!("🎙 {}", panel.android_live_voice.status)),
                )
                .child(footer)
        } else {
            footer
        };

        let body = v_flex()
            .size_full()
            .gap_2()
            .child(top_controls)
            .child(conversation)
            .child(footer);

        let panel = SidebarPanel {
            title: crate::i18n::text("sidebar.ai-assistant"),
            body: body.into_any_element(),
        }
        .fill();
        Some(match panel_header {
            Some(h) => panel.header(h),
            None => panel,
        })
    }
}
