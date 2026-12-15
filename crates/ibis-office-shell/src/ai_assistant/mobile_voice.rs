// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl BaseEditor {
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn connect_mobile_google(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.ai_assistant.as_mut() else { return };
        if panel.connecting || panel.check_prompt_available().is_err() {
            return;
        }
        let login = match crate::mobile_google::begin_login() {
            Ok(login) => login,
            Err(error) => {
                panel.connection_error = Some(error);
                cx.notify();
                return;
            }
        };
        let panel_id = panel.prompt_input.entity_id();
        panel.connecting = true;
        panel.connection_error = None;
        cx.open_url(login.url.as_str());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = login.finish(cx).await;
            let _ = this.update(cx, |editor, cx| {
                let Some(panel) = editor.ai_assistant.as_mut() else { return };
                if panel.prompt_input.entity_id() != panel_id {
                    return;
                }
                panel.connecting = false;
                match result.and_then(crate::mobile_google::install_session) {
                    Ok(()) => {
                        panel.connection_choice = ConnectionChoice::GoogleOAuth;
                        panel.connection = ConnectionChoice::GoogleOAuth.load().ok();
                        panel.history.clear();
                        panel.history_checkpoint = None;
                        panel.pending_old_lawtext = None;
                    }
                    Err(error) => panel.connection_error = Some(error),
                }
                cx.notify();
            });
        }).detach();
    }

    #[cfg(not(any(target_family = "wasm", target_os = "android")))]
    pub(super) fn render_mobile_google_settings(
        &self,
        login_id: &'static str,
        logout_id: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        use gpui_kit::component::Disableable as _;
        let panel = self.ai_assistant.as_ref().expect("Assistant settings have a panel");
        let disabled = panel.streaming || panel.connecting || panel.assistant_review.is_some();
        let account = crate::mobile_google::account();
        let text = if panel.connecting {
            "ブラウザで Google にログインし、soraneDocs に戻ってください。".into()
        } else if let Some((email, model)) = &account {
            format!("Google: {email} · {model}")
        } else {
            "Google アカウントで Gemini に接続できます。".into()
        };
        v_flex()
            .gap_2()
            .child(div().text_xs().child(text))
            .child(
                Button::new(login_id)
                    .primary()
                    .small()
                    .disabled(disabled)
                    .label(if account.is_some() { "Google アカウントを切り替える" } else { "Google でログイン（Gemini 連携）" })
                    .on_click(cx.listener(|this, _, _, cx| this.connect_mobile_google(cx))),
            )
            .when(panel.connecting && crate::mobile_google::login_pending(), |view| view.child(
                Button::new(format!("{login_id}-cancel"))
                    .outline()
                    .small()
                    .label("ログインをキャンセル")
                    .on_click(cx.listener(|_, _, _, _| crate::mobile_google::cancel_login())),
            ))
            .when(account.is_some(), |view| view.child(
                Button::new(logout_id)
                    .outline()
                    .small()
                    .disabled(disabled)
                    .label("Gemini の接続を解除")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(panel) = this.ai_assistant.as_mut() {
                            match crate::mobile_google::sign_out() {
                                Ok(()) => {
                                    panel.connection = None;
                                    panel.connection_choice = ConnectionChoice::Auto;
                                    panel.connection_error = None;
                                    panel.history.clear();
                                    panel.history_checkpoint = None;
                                    panel.pending_old_lawtext = None;
                                }
                                Err(error) => panel.connection_error = Some(error),
                            }
                        }
                        cx.notify();
                    })),
            ))
    }

    #[cfg(target_os = "android")]
    pub(super) fn set_android_chat_status(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        if let Some(panel) = self.ai_assistant.as_mut() {
            panel.connection_error = Some(text.into());
            cx.notify();
        }
    }

    #[cfg(target_os = "android")]
    pub(super) fn disconnect_android_chat_model(&mut self, choice: ConnectionChoice, cx: &mut Context<Self>) {
        if let Some(panel) = self.ai_assistant.as_mut()
            && panel.connection_choice == choice
        {
            panel.connection_choice = ConnectionChoice::OnDevice;
            panel.connection = None;
            panel.connection_error = None;
            panel.history.clear();
            panel.history_checkpoint = None;
            panel.pending_old_lawtext = None;
            cx.notify();
        }
    }

    #[cfg(target_os = "android")]
    pub(super) fn select_android_chat_model(&mut self, choice: ConnectionChoice, cx: &mut Context<Self>) {
        let Some(panel) = self.ai_assistant.as_ref() else { return };
        if panel.check_prompt_available().is_err() {
            return;
        }
        match choice {
            ConnectionChoice::OnDevice if panel.connection_choice != choice => {
                self.disconnect_android_chat_model(panel.connection_choice, cx);
            }
            ConnectionChoice::OnDevice => {}
            ConnectionChoice::GoogleOAuth if crate::mobile_google::account().is_none() => self.connect_mobile_google(cx),
            ConnectionChoice::GitHubCopilot if !crate::ai_client::has_copilot_session() => self.start_copilot_device_sign_in(cx),
            _ => self.connect_ai_assistant_to(choice, cx),
        }
    }

    #[cfg(target_os = "android")]
    pub(super) fn run_android_local_chat(&mut self, prompt: Option<String>, cx: &mut Context<Self>) {
        let Some(panel) = self.ai_assistant.as_mut() else { return };
        if panel.connection_choice != ConnectionChoice::OnDevice || panel.check_prompt_available().is_err() {
            return;
        }
        let mut request = String::new();
        if let Some(prompt) = &prompt {
            if utf16_units(prompt) > ANDROID_LOCAL_CHAT_UNITS {
                self.set_android_chat_status("端末内モデルへの入力は 3,000 文字以内にしてください。", cx);
                return;
            }
            let mut remaining = ANDROID_LOCAL_CHAT_UNITS - utf16_units(prompt);
            let mut recent_turns = Vec::new();
            for turn in panel.history.rchunks_exact(2) {
                let user = turn[0].content.as_deref().unwrap_or_default();
                let assistant = turn[1].content.as_deref().unwrap_or_default();
                let text = format!("ユーザー: {user}\nアシスタント: {assistant}\n\n");
                let length = utf16_units(&text);
                if length > remaining {
                    break;
                }
                remaining -= length;
                recent_turns.push(text);
            }
            request.push_str("soraneDocs のアシスタントとして、最後のユーザーのメッセージに答えてください。入力欄のテキストについて回答できます。\n\n");
            for turn in recent_turns.into_iter().rev() {
                request.push_str(&turn);
            }
            request.push_str(&format!("ユーザー: {prompt}\nアシスタント:"));
            panel.messages.push(UiMessage::new(UiMessageKind::User, prompt.clone()));
            panel.scroll_handle.scroll_to_bottom();
        }
        panel.streaming = true;
        panel.connection_error = None;
        let run_id = panel.run_id.wrapping_add(1);
        panel.run_id = run_id;
        let panel_id = panel.prompt_input.entity_id();
        panel.android_local_task = Some(cx.spawn(async move |this, cx| {
            let result = gpui_android::run_local_assistant(&request).await;
            let _ = this.update(cx, |editor, cx| {
                let Some(panel) = editor.ai_assistant.as_mut() else { return };
                if panel.prompt_input.entity_id() != panel_id || panel.run_id != run_id {
                    return;
                }
                panel.streaming = false;
                match (prompt, result) {
                    (Some(prompt), Ok(answer)) => {
                        panel.history.push(ChatMessage::user(prompt));
                        panel.history.push(ChatMessage::assistant(Some(answer.clone()), Vec::new()));
                        panel.messages.push(UiMessage::new(UiMessageKind::Assistant, answer));
                        panel.scroll_handle.scroll_to_bottom();
                    }
                    (None, Ok(status)) | (_, Err(status)) => panel.connection_error = Some(status),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    #[cfg(target_os = "android")]
    pub(super) fn android_chat_model_picker(&self, id: &'static str, cx: &Context<Self>) -> crate::chrome::Dropdown {
        use crate::chrome::{Dropdown, DropdownItem};
        let panel = self.ai_assistant.as_ref().expect("model picker requires the Assistant panel");
        let google = crate::mobile_google::account().is_some();
        let github = crate::ai_client::has_copilot_session();
        let mut items = [
            (ConnectionChoice::OnDevice, "端末内モデル"),
            (ConnectionChoice::GoogleOAuth, if google { "Google Gemini" } else { "Google でログイン · Gemini" }),
            (ConnectionChoice::GitHubCopilot, if github { "GitHub Copilot" } else { "GitHub でログイン · Copilot" }),
        ].into_iter().map(|(choice, label)| {
            DropdownItem::new(label)
                .checked(panel.connection_choice == choice)
                .on_select(std::rc::Rc::new(move |editor, _, cx| editor.select_android_chat_model(choice, cx)))
        }).collect::<Vec<_>>();
        if panel.connection_choice == ConnectionChoice::OnDevice {
            items.push(DropdownItem::new("端末内モデルを準備").on_select(std::rc::Rc::new(|editor, _, cx| {
                editor.run_android_local_chat(None, cx);
            })));
        }
        if google {
            items.push(DropdownItem::new("Google アカウントを切り替える").on_select(std::rc::Rc::new(|editor, _, cx| {
                editor.connect_mobile_google(cx);
            })));
            items.push(DropdownItem::new("Gemini の接続を解除").on_select(std::rc::Rc::new(|editor, _, cx| {
                match crate::mobile_google::sign_out() {
                    Ok(()) => editor.disconnect_android_chat_model(ConnectionChoice::GoogleOAuth, cx),
                    Err(error) => editor.set_android_chat_status(error, cx),
                }
                cx.notify();
            })));
        }
        if github {
            items.push(DropdownItem::new("GitHub で再ログイン").on_select(std::rc::Rc::new(|editor, _, cx| {
                editor.start_copilot_device_sign_in(cx);
            })));
            items.push(DropdownItem::new("Copilot の接続を解除").on_select(std::rc::Rc::new(|editor, _, cx| {
                editor.sign_out_copilot_session(cx);
            })));
        }
        let label = match panel.connection_choice {
            ConnectionChoice::GitHubCopilot => "GitHub Copilot",
            choice => choice.label(),
        };
        Dropdown::new(id, label, items, &cx.weak_entity())
            .button_width(px(172.))
            .searchable(false)
            .disabled(panel.check_prompt_available().is_err())
    }

    #[cfg(target_os = "android")]
    pub(super) fn android_chat_status(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let panel = self.ai_assistant.as_ref()?;
        let text = if let Some(flow) = &panel.copilot_device_flow {
            format!("GitHub の認証コード（コピー済み） {} をブラウザで入力してください。", flow.user_code)
        } else if panel.copilot_device_polling {
            "GitHub の認証コードを取得しています…".into()
        } else if panel.connecting {
            if crate::mobile_google::login_pending() {
                "ブラウザで Google にログインし、soraneDocs に戻ってください。".into()
            } else {
                "モデルに接続しています…".into()
            }
        } else {
            panel.connection_error.clone()?
        };
        Some(v_flex().flex_shrink_0().gap_1().child(div().text_xs().whitespace_normal().child(text))
            .when_some(panel.copilot_device_flow.as_ref(), |column, flow| {
                let url = flow.verification_uri.clone();
                column.child(
                    Button::new("android-chat-open-github").outline().xsmall().label("GitHub の認証ページを開く")
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                )
            })
            .when(panel.copilot_device_polling, |column| column.child(
                Button::new("android-chat-cancel-github").outline().xsmall().label("キャンセル")
                    .on_click(cx.listener(|editor, _, _, cx| editor.cancel_copilot_device_sign_in(cx))),
            ))
            .when(panel.connecting && crate::mobile_google::login_pending(), |column| column.child(
                Button::new("android-chat-cancel-google").outline().xsmall().label("キャンセル")
                    .on_click(cx.listener(|_, _, _, _| crate::mobile_google::cancel_login())),
            ))
            .into_any_element())
    }

    #[cfg(target_os = "android")]
    pub(super) fn android_live_setup_json() -> String {
        serde_json::json!({
            "setup": {
                "model": "models/gemini-2.5-flash-native-audio-preview-12-2025",
                "generationConfig": {
                    "responseModalities": ["AUDIO"]
                },
                "inputAudioTranscription": {},
                "outputAudioTranscription": {},
                "systemInstruction": {
                    "parts": [{
                        "text": sorane_github::assistant_harness::voice_system_instruction(Self::current_help_locale())
                    }]
                },
                "tools": [{
                    "functionDeclarations": [
                        {
                            "name": "read_active_document",
                            "description": "Read the currently open soraneDocs Markdown document with line numbers and metadata.",
                            "behavior": "NON_BLOCKING",
                            "parameters": {
                                "type": "object",
                                "properties": {
                                    "start_line": { "type": "integer", "description": "Optional 1-based start line (defaults to 1)." },
                                    "line_count": { "type": "integer", "description": "Optional maximum number of lines to return (defaults to 200)." }
                                }
                            }
                        },
                        {
                            "name": "replace_document_text",
                            "description": "Replace a unique literal fragment in the active document and apply it immediately. If the document is empty, pass empty expected to set initial text.",
                            "behavior": "NON_BLOCKING",
                            "parameters": {
                                "type": "object",
                                "required": ["expected", "replacement"],
                                "properties": {
                                    "expected": { "type": "string", "description": "Exact existing text fragment to replace (empty string only when initializing an empty document)." },
                                    "replacement": { "type": "string", "description": "New text to insert in place of expected." }
                                }
                            }
                        },
                        {
                            "name": "append_document_text",
                            "description": "Append text (such as a new section, paragraph, or bullet list) to the end of the active document.",
                            "behavior": "NON_BLOCKING",
                            "parameters": {
                                "type": "object",
                                "required": ["text"],
                                "properties": {
                                    "text": { "type": "string", "description": "Markdown text to append at the end of the document." }
                                }
                            }
                        },
                        {
                            "name": "undo_last_document_edit",
                            "description": "Revert the most recent edit made during this voice session.",
                            "behavior": "NON_BLOCKING",
                            "parameters": { "type": "object", "properties": {} }
                        }
                    ]
                }]
            }
        }).to_string()
    }

    #[cfg(target_os = "android")]
    pub fn toggle_android_live_voice(&mut self, cx: &mut Context<Self>) {
        if self.ai_assistant.as_ref().is_some_and(|p| p.android_live_voice.active) {
            self.stop_android_live_voice(cx);
            return;
        }
        if self.ai_assistant.as_ref().is_none_or(|panel| {
            panel.connection_choice != ConnectionChoice::GoogleOAuth || panel.check_prompt_available().is_err()
        }) {
            return;
        }
        let token = self.ai_assistant.as_ref()
            .and_then(|panel| panel.connection.as_ref())
            .and_then(NativeConnection::google_token);
        let Some(token) = token else {
            self.connect_mobile_google(cx);
            return;
        };
        let setup_json = Self::android_live_setup_json();
        let started = gpui_android::start_gemini_live(
            "docs.sorane.dev",
            443,
            "/api/google/gemini/live",
            &token,
            &setup_json,
        );
        if let Some(panel) = self.ai_assistant.as_mut() {
            if started {
                panel.android_live_voice.active = true;
                panel.android_live_voice.connected = false;
                panel.android_live_voice.muted = false;
                panel.android_live_voice.status = "音声セッションに接続中…".into();
                panel.android_live_voice.undo_stack.clear();
            } else {
                panel.messages.push(UiMessage::new(UiMessageKind::Error, "音声セッションを開始できませんでした。"));
            }
        }
        cx.notify();
    }

    #[cfg(target_os = "android")]
    pub fn toggle_android_live_mute(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.ai_assistant.as_mut() else {
            return;
        };
        panel.android_live_voice.muted = !panel.android_live_voice.muted;
        gpui_android::set_gemini_live_muted(panel.android_live_voice.muted);
        cx.notify();
    }

    #[cfg(target_os = "android")]
    pub fn stop_android_live_voice(&mut self, cx: &mut Context<Self>) {
        gpui_android::stop_gemini_live();
        if let Some(panel) = self.ai_assistant.as_mut() {
            panel.android_live_voice.active = false;
            panel.android_live_voice.connected = false;
            panel.android_live_voice.muted = false;
            panel.android_live_voice.status = String::new();
        }
        cx.notify();
    }

    #[cfg(target_os = "android")]
    pub(super) fn execute_android_live_tool(&mut self, name: &str, args: &serde_json::Value, cx: &mut Context<Self>) -> serde_json::Value {
        match name {
            "read_active_document" => match self.live_read_markdown_source() {
                Ok((target, content)) => {
                    let lines: Vec<&str> = content.split('\n').collect();
                    let start_line = args.get("start_line").and_then(|v| v.as_u64()).unwrap_or(1).max(1) as usize;
                    let line_count = args.get("line_count").and_then(|v| v.as_u64()).unwrap_or(200).clamp(1, 500) as usize;
                    let start_idx = start_line.saturating_sub(1);
                    let end_idx = (start_idx + line_count).min(lines.len());
                    let slice = if start_idx < lines.len() {
                        lines[start_idx..end_idx]
                            .iter()
                            .enumerate()
                            .map(|(i, line)| format!("{}: {}", start_idx + i + 1, line))
                            .collect::<Vec<_>>()
                            .join("\n")
                    } else {
                        String::new()
                    };
                    serde_json::json!({
                        "ok": true,
                        "source": target,
                        "total_lines": lines.len(),
                        "start_line": start_line,
                        "returned_lines": end_idx.saturating_sub(start_idx),
                        "truncated": end_idx < lines.len(),
                        "content": slice,
                    })
                }
                Err(err) => serde_json::json!({ "error": err }),
            },
            "replace_document_text" => {
                let expected = args.get("expected").and_then(|v| v.as_str()).unwrap_or("");
                let replacement = args.get("replacement").and_then(|v| v.as_str()).unwrap_or("");
                let prev = self.live_read_markdown_source().ok().map(|(_, c)| c);
                match self.live_replace_markdown_source(expected, replacement, cx) {
                    Ok(updated) => {
                        if let (Some(prev), Some(panel)) = (prev, self.ai_assistant.as_mut()) {
                            panel.android_live_voice.undo_stack.push(prev);
                        }
                        serde_json::json!({ "ok": true, "length": updated.len() })
                    }
                    Err(err) => serde_json::json!({ "error": err }),
                }
            }
            "append_document_text" => {
                let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
                if text.trim().is_empty() {
                    return serde_json::json!({ "error": "text is required" });
                }
                let prev = self.live_read_markdown_source().ok().map(|(_, c)| c);
                let result = match prev.as_deref() {
                    Some(cur) if cur.trim().is_empty() => self.live_replace_markdown_source("", text, cx),
                    Some(cur) => {
                        let sep = if cur.ends_with('\n') { "\n" } else { "\n\n" };
                        let mut updated = String::with_capacity(cur.len() + sep.len() + text.len());
                        updated.push_str(cur);
                        updated.push_str(sep);
                        updated.push_str(text);
                        self.live_replace_markdown_source(cur, &updated, cx)
                    }
                    None => Err("編集可能な Markdown 文書が開かれていません。".into()),
                };
                match result {
                    Ok(updated) => {
                        if let (Some(prev), Some(panel)) = (prev, self.ai_assistant.as_mut()) {
                            panel.android_live_voice.undo_stack.push(prev);
                        }
                        serde_json::json!({ "ok": true, "length": updated.len() })
                    }
                    Err(err) => serde_json::json!({ "error": err }),
                }
            }
            "undo_last_document_edit" => {
                let prev = self.ai_assistant.as_mut().and_then(|p| p.android_live_voice.undo_stack.pop());
                let Some(prev) = prev else {
                    return serde_json::json!({ "error": "取り消せる編集履歴がありません。" });
                };
                let cur = self.live_read_markdown_source().ok().map(|(_, c)| c).unwrap_or_default();
                match self.live_replace_markdown_source(&cur, &prev, cx) {
                    Ok(updated) => serde_json::json!({ "ok": true, "length": updated.len() }),
                    Err(err) => serde_json::json!({ "error": err }),
                }
            }
            other => serde_json::json!({ "error": format!("unknown tool: {other}") }),
        }
    }

    #[cfg(target_os = "android")]
    pub(crate) fn poll_android_live_voice_events(&mut self, cx: &mut Context<Self>) {
        let events = gpui_android::drain_gemini_live_events();
        if events.is_empty() {
            return;
        }
        let mut changed = false;
        for raw in events {
            let Ok(msg) = serde_json::from_str::<serde_json::Value>(&raw) else {
                continue;
            };
            if let Some(kind) = msg.get("type").and_then(|v| v.as_str()) {
                match kind {
                    "error" => {
                        let err = msg.get("message").and_then(|v| v.as_str()).unwrap_or("音声エラー");
                        if let Some(panel) = self.ai_assistant.as_mut() {
                            panel.android_live_voice.active = false;
                            panel.android_live_voice.connected = false;
                            panel.android_live_voice.status = String::new();
                            panel.messages.push(UiMessage::new(UiMessageKind::Error, err.to_string()));
                            changed = true;
                        }
                    }
                    "closed" => {
                        if let Some(panel) = self.ai_assistant.as_mut() {
                            panel.android_live_voice.active = false;
                            panel.android_live_voice.connected = false;
                            panel.android_live_voice.status = String::new();
                            changed = true;
                        }
                    }
                    _ => {}
                }
                continue;
            }
            if msg.get("setupComplete").is_some() {
                if let Some(panel) = self.ai_assistant.as_mut() {
                    panel.android_live_voice.connected = true;
                    panel.android_live_voice.status = "接続中（話しかけてください）".into();
                    changed = true;
                }
                if let Ok((target, content)) = self.live_read_markdown_source() {
                    let preview: String = content.chars().take(4000).collect();
                    let summary = format!("現在開いている文書 ({target}, {}文字):\n```markdown\n{preview}\n```", content.chars().count());
                    let turn = serde_json::json!({
                        "clientContent": {
                            "turns": [{ "role": "user", "parts": [{ "text": summary }] }],
                            "turnComplete": false
                        }
                    });
                    gpui_android::send_gemini_live_json(&turn.to_string());
                }
                continue;
            }
            if let Some(sc) = msg.get("serverContent") {
                if let Some(text) = sc.pointer("/inputTranscription/text").and_then(|v| v.as_str())
                    && !text.trim().is_empty()
                    && let Some(panel) = self.ai_assistant.as_mut()
                {
                    panel.messages.push(UiMessage::new(UiMessageKind::User, format!("🎤 {text}")));
                    changed = true;
                }
                if let Some(text) = sc.pointer("/outputTranscription/text").and_then(|v| v.as_str())
                    && !text.trim().is_empty()
                    && let Some(panel) = self.ai_assistant.as_mut()
                {
                    panel.messages.push(UiMessage::new(UiMessageKind::Assistant, format!("🔊 {text}")));
                    changed = true;
                }
            }
            if let Some(calls) = msg.pointer("/toolCall/functionCalls").and_then(|v| v.as_array()) {
                let mut responses = Vec::with_capacity(calls.len());
                for call in calls {
                    let id = call.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    let name = call.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let args = call.get("args").cloned().unwrap_or_else(|| serde_json::json!({}));
                    if let Some(panel) = self.ai_assistant.as_mut() {
                        panel.messages.push(UiMessage::new(UiMessageKind::Tool, format!("🔧 {name}")));
                        changed = true;
                    }
                    let result = self.execute_android_live_tool(name, &args, cx);
                    responses.push(serde_json::json!({
                        "id": id,
                        "name": name,
                        "response": result,
                    }));
                }
                let reply = serde_json::json!({
                    "toolResponse": {
                        "functionResponses": responses
                    }
                });
                gpui_android::send_gemini_live_json(&reply.to_string());
            }
        }
        if changed {
            cx.notify();
        }
    }
}
