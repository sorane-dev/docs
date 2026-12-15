// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl BaseEditor {
    pub(super) fn show_start_chat_documents(&mut self, samples: bool, cx: &mut Context<Self>) {
        use crate::assistant_document_links::markdown_link;

        let documents = self.launcher_document_list();
        let key = if samples { "samples" } else { "vault_files" };
        let mut links = documents[key].as_array().into_iter().flatten().filter_map(|entry| {
            let href = entry["link"].as_str()?;
            let name = entry["name"].as_str()?;
            let label = if samples {
                entry["title"].as_str().unwrap_or(name)
            } else if href.starts_with("/api/github/") {
                entry["subtitle"].as_str().filter(|path| !path.is_empty()).unwrap_or(name)
            } else {
                name
            };
            Some(format!("- {}", markdown_link(label, href)))
        }).peekable();
        let message = if links.peek().is_some() {
            let heading = crate::i18n::text(if samples { "start.chat-samples" } else { "start.chat-vault" });
            format!("**{heading}**\n\n{}", links.collect::<Vec<_>>().join("\n"))
        } else {
            crate::i18n::text("start.chat-vault-empty").to_string()
        };
        if let Some(panel) = self.ai_assistant.as_mut() {
            panel.messages.push(UiMessage::new(UiMessageKind::Assistant, message));
            // The hero is child zero. Bring the first links into view for long lists.
            panel.scroll_handle.scroll_to_item(panel.messages.len());
            cx.notify();
        }
    }

    pub(super) fn open_start_chat_document(&mut self, href: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_document {
            return;
        }
        self.open_chat_document(href, window, cx);
    }

    pub(super) fn open_chat_document(&mut self, href: &str, window: &mut Window, cx: &mut Context<Self>) {
        use crate::assistant_document_links::DocumentLink;

        match DocumentLink::parse(href) {
            Some(DocumentLink::Help(path)) => return self.open_builtin_help(&path, window, cx),
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            Some(DocumentLink::Folder(path)) if self.folder_pane.is_some() => {
                return self.open_folder_file(&path, window, cx);
            }
            #[cfg(target_family = "wasm")]
            Some(DocumentLink::WebSample(path)) => {
                let target = DocumentLink::WebSample(path);
                if let Some(sample) = Self::assistant_gallery_samples().into_iter().find(|sample| {
                    DocumentLink::parse(&sample.location).as_ref() == Some(&target)
                }) {
                    return self.open_web_url(sample.location, sample.name, window, cx);
                }
            }
            #[cfg(target_family = "wasm")]
            Some(DocumentLink::CloudVault(path)) => {
                let target = DocumentLink::CloudVault(path);
                if let Some(item) = crate::start_view::start_view_config().into_iter().flat_map(|config| config.items).find(|item| {
                    DocumentLink::parse(&item.url).as_ref() == Some(&target)
                }) {
                    return self.open_web_url(item.url, item.name, window, cx);
                }
            }
            _ => {}
        }
        self.set_status(crate::i18n::text("start.chat-link-unavailable").to_string(), cx);
    }

    pub(crate) fn render_start_chat_card(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        use gpui_kit::component::Disableable as _;
        let Some(panel) = self.ai_assistant.as_ref() else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let editor = cx.weak_entity();
        let open_document: crate::markdown_view::DocumentLinkHandler = std::rc::Rc::new(move |href, window, cx| {
            let _ = editor.update(cx, |editor, cx| editor.open_start_chat_document(href, window, cx));
        });
        let streaming = panel.streaming;
        #[cfg(not(target_os = "android"))]
        let show_settings = panel.show_settings;
        let has_messages = !panel.messages.is_empty() || streaming;
        let has_attachments = !panel.pending_attachments.is_empty();
        let can_send = !streaming && (!panel.prompt_input.read(cx).value().trim().is_empty() || has_attachments);

        #[cfg(target_os = "android")]
        let can_send = can_send && panel.check_prompt_available().is_ok();
        #[cfg(target_os = "android")]
        let on_device = panel.connection_choice == ConnectionChoice::OnDevice;

        let quick_chips = [
            ("start-chat-note", "メモを新しく書く", "新しいメモ（作業メモ）を Vault に作成して開いてください"),
            ("start-chat-filing", "電子申請をはじめる", "電子申請・文書提出の画面を開いてください"),
        ];

        let mut chips_row = h_flex().flex_wrap().justify_center().gap_1p5();
        #[cfg(target_family = "wasm")]
        if !crate::host::is_connected() && !crate::embed::is_view_only() {
            chips_row = chips_row.child(
                Button::new("start-open-device-file")
                    .primary()
                    .xsmall()
                    .disabled(streaming)
                    .label(crate::i18n::text("file.open-device"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_file(&crate::actions::Open, window, cx);
                    })),
            );
        }
        for (id, label, samples) in [
            ("start-chat-sample", "start.samples-open", true),
            ("start-chat-vault", "start.chat-vault", false),
        ] {
            chips_row = chips_row.child(
                Button::new(id).outline().xsmall().label(crate::i18n::text(label))
                    .on_click(cx.listener(move |this, _, _, cx| this.show_start_chat_documents(samples, cx))),
            );
        }
        #[cfg(target_os = "android")]
        let show_prompt_chips = !on_device;
        #[cfg(not(target_os = "android"))]
        let show_prompt_chips = true;
        for (id, label, prompt_text) in quick_chips.into_iter().filter(|_| show_prompt_chips) {
            let prompt_owned = prompt_text.to_string();
            chips_row = chips_row.child(
                Button::new(id)
                    .outline()
                    .xsmall()
                    .disabled(panel.check_prompt_available().is_err())
                    .label(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.submit_ai_assistant_text(prompt_owned.clone(), window, cx);
                    })),
            );
        }

        let top_bar = h_flex()
            .w_full()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap_2()
            .pb_2()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .child("AI チャット"),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .when(has_messages && !streaming, |row| {
                        row.child(
                            Button::new("start-chat-clear")
                                .ghost()
                                .xsmall()
                                .label("新しいチャット")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_ai_assistant_history(cx);
                                })),
                        )
                    })
                    .when(!cfg!(target_os = "android"), |row| row.child(
                        Button::new("start-chat-settings")
                            .ghost()
                            .xsmall()
                            .label(if panel.show_settings { "設定を閉じる" } else { "AI 設定" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(p) = this.ai_assistant.as_mut() {
                                    p.show_settings = !p.show_settings;
                                    cx.notify();
                                }
                            })),
                    )),
            );

        let mut card = v_flex()
            .id("start-chat-card")
            .w_full()
            .max_w(px(760.))
            .mx_auto()
            .flex_1()
            .min_h_0()
            .px(px(if compact { 12. } else { 24. }))
            .pt(px(if compact { 10. } else { 16. }))
            .pb(px(if compact { 12. } else { 20. }))
            .gap_2()
            .child(top_bar);

        #[cfg(target_family = "wasm")]
        if show_settings {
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
            let mut settings_col = v_flex()
                .flex_shrink_0()
                .gap_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .child(
                    crate::chrome::Dropdown::new(
                        "start-chat-provider",
                        provider.label(),
                        options,
                        &cx.weak_entity(),
                    )
                    .searchable(false)
                    .fill_width(),
                );
            if provider == BrowserProvider::GoogleGeminiOAuth {
                settings_col = settings_col.child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("start-chat-google-login")
                                .primary()
                                .small()
                                .label("Google でログイン（Gemini 連携）")
                                .on_click(cx.listener(|_, _, _, _| {
                                    crate::web::trigger_start_action("google-login-gemini");
                                })),
                        )
                        .child(
                            Button::new("start-chat-google-refresh")
                                .outline()
                                .small()
                                .label("モデル再取得")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.load_ai_browser_catalog(cx);
                                })),
                        ),
                );
            } else if !panel.browser_status.is_empty() {
                settings_col = settings_col.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(panel.browser_status.clone()),
                );
            }
            card = card.child(settings_col);
        }

        #[cfg(not(any(target_family = "wasm", target_os = "android")))]
        if show_settings {
            card = card.child(self.render_mobile_google_settings(
                "start-mobile-google-login", "start-mobile-google-logout", cx,
            ));
            if let Some(error) = &panel.connection_error {
                card = card.child(div().text_xs().text_color(gpui::rgb(0xb91c1c)).child(error.clone()));
            }
        }

        #[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
        if show_settings {
            let summary = if panel.connection_choice == ConnectionChoice::GitHubCopilot {
                Some(("GitHub Copilot".to_string(), "選択中".to_string(), None))
            } else if panel.connection_choice == ConnectionChoice::GoogleOAuth {
                Some(("Google Gemini（Google ログイン）".to_string(), "選択中".to_string(), None))
            } else if !crate::ai_client::has_explicit_provider_env_vars() {
                crate::ai::connection::selected()
                    .as_ref()
                    .map(crate::ai_client::preview_connection_summary)
            } else {
                None
            };
            card = card.child(
                v_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(match summary {
                                Some((name, model, None)) => {
                                    format!("現在の接続先: {name} · {model}")
                                }
                                Some((name, model, Some(warn))) => {
                                    format!("現在の接続先: {name} · {model}（{warn}）")
                                }
                                None => {
                                    "環境変数または設定 > AI の接続設定を使用して応答します。".into()
                                }
                            }),
                    )
                    .child(
                        Button::new("start-chat-open-ai-settings")
                            .outline()
                            .small()
                            .label("設定 > AI を開く")
                            .on_click(cx.listener(|_, _, _, cx| {
                                crate::settings_dialog::open_at(
                                    crate::settings_dialog::CATEGORY_AI,
                                    cx,
                                );
                            })),
                    ),
            );
        }

        let logo_height = if compact { 56.0 } else { 84.0 };
        let hero = v_flex()
            .w_full()
            .items_center()
            .pt(px(if compact { 12. } else { 28. }))
            .pb(px(if compact { 12. } else { 20. }))
            .gap_3()
            .child(crate::chrome::brand_logo("start-app-logo", logo_height, false));

        #[cfg(not(target_os = "android"))]
        let hero = hero
            .child(
                div()
                    .text_xs()
                    .text_center()
                    .whitespace_normal()
                    .text_color(theme.muted_foreground)
                .child("サンプルや Vault の文書を開き、文書の分析や電子申請についてチャットで相談できます。"),
            )
            .child(chips_row);

        #[cfg(target_os = "android")]
        let hero = hero.child(
            Button::new("start-open-local-document").outline().small().label("文書を開く")
                .on_click(cx.listener(|this, _, window, cx| this.open_file(&crate::actions::Open, window, cx))),
        ).child(chips_row);
        #[cfg(target_os = "android")]
        {
            card = card.child(self.android_chat_model_picker("android-start-chat-model", cx))
                .children(self.android_chat_status(cx));
        }

        let mut msg_list = v_flex()
            .id("start-chat-messages")
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&panel.scroll_handle)
            .gap_2()
            .py_2()
            .child(hero);

        let border = cx.theme().border;
        for (idx, msg) in panel.messages.iter().enumerate() {
            let (is_user, bg, fg) = match msg.kind {
                UiMessageKind::User => (true, cx.theme().primary.opacity(0.10), cx.theme().foreground),
                UiMessageKind::Assistant => (false, cx.theme().secondary.opacity(0.45), cx.theme().foreground),
                UiMessageKind::Tool => (false, cx.theme().secondary.opacity(0.22), cx.theme().muted_foreground),
                UiMessageKind::Error => (false, cx.theme().danger.opacity(0.14), cx.theme().danger),
            };
            let attachment_links = msg.attachments.iter().enumerate().map(|(att_idx, att)| {
                let att = att.clone();
                Button::new(("start-chat-att-link", (idx * 16 + att_idx) as u64))
                    .ghost()
                    .xsmall()
                    .label(format!("📎 {}", att.name))
                    .on_click(cx.listener(move |editor, _, _, cx| {
                        editor.open_chat_attachment_in_new_tab(&att, cx);
                    }))
            });
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            let folder_links = msg.folder_references.iter().enumerate().map(|(ref_idx, reference)| {
                let reference = reference.clone();
                Button::new(("start-chat-folder-ref", (idx * 16 + ref_idx) as u64))
                    .ghost()
                    .xsmall()
                    .label(reference.label())
                    .on_click(cx.listener(move |editor, _, window, cx| {
                        editor.open_folder_reference(&reference, window, cx);
                    }))
            });
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
            let folder_links = std::iter::empty::<AnyElement>();
            let card_elements: Vec<AnyElement> = msg
                .cards
                .iter()
                .enumerate()
                .map(|(card_idx, card)| {
                    crate::ai_chat_cards::render_chat_card(
                        card,
                        &format!("start-chat-card-{idx}-{card_idx}"),
                        streaming,
                        cx,
                    )
                })
                .collect();

            let bubble = v_flex()
                .when(!is_user, |col| col.w_full())
                .max_w(px(620.))
                .min_w_0()
                .px_3()
                .py_2()
                .gap_1()
                .rounded(px(10.))
                .bg(bg)
                .child(crate::ai_chat_cards::render_chat_message_body(
                    &msg.kind,
                    &msg.text,
                    &format!("start-chat-msg-{idx}"),
                    14.,
                    fg,
                    border,
                    Some(&open_document),
                ))
                .children(card_elements)
                .when(!msg.attachments.is_empty(), |col| {
                    col.child(h_flex().flex_wrap().gap_1().children(attachment_links))
                })
                .children(folder_links)
                .children(Self::ai_message_copy_button(msg, idx, cx)
                    .map(|button| h_flex().justify_end().child(button)));

            msg_list = msg_list.child(
                h_flex()
                    .w_full()
                    .when(is_user, |row| row.justify_end())
                    .when(!is_user, |row| row.justify_start())
                    .child(bubble),
            );
        }

        if streaming {
            let streaming_bubble = if panel.streaming_text.is_empty() {
                h_flex()
                    .items_center()
                    .gap_2()
                    .max_w(px(620.))
                    .px_3()
                    .py_2()
                    .rounded(px(10.))
                    .bg(cx.theme().secondary.opacity(0.45))
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(crate::busy_mark::busy_mark(14., cx.theme().primary))
                    .child("考え中…")
                    .into_any_element()
            } else {
                v_flex()
                    .w_full()
                    .max_w(px(620.))
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .rounded(px(10.))
                    .bg(cx.theme().secondary.opacity(0.45))
                    .child(crate::ai_chat_cards::render_chat_message_body(
                        &UiMessageKind::Assistant,
                        &panel.streaming_text,
                        "start-chat-streaming",
                        14.,
                        cx.theme().foreground,
                        border,
                        Some(&open_document),
                    ))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(crate::busy_mark::busy_mark(12., cx.theme().primary)),
                    )
                    .into_any_element()
            };
            msg_list = msg_list.child(
                h_flex().w_full().justify_start().child(streaming_bubble),
            );
        }

        card = card.child(msg_list);

        let mut composer = v_flex()
            .w_full()
            .flex_shrink_0()
            .gap_1p5()
            .pt_2()
            .border_t_1()
            .border_color(theme.border);

        if has_attachments {
            let mut att_row = h_flex().w_full().flex_wrap().gap_1p5().items_center();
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
                                .id(("start-chat-pending-att", att_idx as u64))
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
                                .id(("start-chat-pending-att-rm", att_idx as u64))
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
            composer = composer.child(att_row);
        }

        let composer_control_size = px(ibis_office_base::touch_mode::control_size(32.));
        let attach_btn = Button::new("start-chat-attach")
            .outline()
            .small()
            .h(composer_control_size)
            .min_h(composer_control_size)
            .min_w(composer_control_size)
            .disabled(streaming)
            .accessibility_label("ファイルを添付")
            .icon(gpui_kit::component::Icon::new(crate::icons::Material("attachment")).size(px(16.)))
            .on_click(cx.listener(|this, _, window, cx| {
                this.pick_chat_attachments(window, cx);
            }));

        let action_btn = if streaming {
            Button::new("start-chat-stop")
                .outline()
                .small()
                .h(composer_control_size)
                .min_h(composer_control_size)
                .min_w(composer_control_size)
                .label("停止")
                .on_click(cx.listener(|this, _, _, cx| this.stop_ai_assistant(cx)))
        } else {
            Button::new("start-chat-send")
                .primary()
                .small()
                .h(composer_control_size)
                .min_h(composer_control_size)
                .min_w(composer_control_size)
                .disabled(!can_send)
                .label("送信")
                .on_click(cx.listener(|this, _, window, cx| this.send_ai_assistant_prompt(window, cx)))
        };

        #[cfg(target_family = "wasm")]
        let voice_btn = Some(
            Button::new("start-chat-voice")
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
        );
        #[cfg(target_os = "android")]
        let voice_btn = (panel.connection_choice == ConnectionChoice::GoogleOAuth).then(|| {
            let live_active = panel.android_live_voice.active;
            let voice_label = if live_active { "音声入力を停止" } else { "音声入力" };
            Button::new("start-chat-voice")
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
                }))
        });
        #[cfg(not(any(target_family = "wasm", target_os = "android")))]
        let voice_btn: Option<Button> = None;

        #[cfg(target_os = "android")]
        if panel.android_live_voice.active {
            let live_muted = panel.android_live_voice.muted;
            composer = composer.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.accent)
                            .child(format!("🎙 {}", panel.android_live_voice.status)),
                    )
                    .child(
                        Button::new("start-chat-voice-mute")
                            .outline()
                            .xsmall()
                            .h(composer_control_size)
                            .min_h(composer_control_size)
                            .min_w(composer_control_size)
                            .label(if live_muted { "ミュート解除" } else { "ミュート" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_android_live_mute(cx);
                            })),
                    ),
            );
        }

        #[cfg(target_os = "android")]
        let attach_btn = (!on_device).then_some(attach_btn);
        #[cfg(not(target_os = "android"))]
        let attach_btn = Some(attach_btn);
        let start_prompt_input = panel.prompt_input.clone();
        composer = composer.child(
            h_flex()
                .w_full()
                .items_end()
                .gap_2()
                .px_1()
                .pb_1()
                .children(attach_btn)
                .children(voice_btn)
                .child(div().flex_1().min_w_0().child(self.wrap_assistant_prompt_actions(
                    "start-chat-input",
                    &start_prompt_input,
                    Textarea::new(&start_prompt_input).small(),
                    cx,
                )))
                .child(action_btn),
        );

        card = card.child(composer);
        card.into_any_element()
    }
}
