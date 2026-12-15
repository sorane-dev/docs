// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl BaseEditor {
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn connect_ai_assistant_to(&mut self, choice: ConnectionChoice, cx: &mut Context<Self>) {
        let Some(panel) = self.ai_assistant.as_mut() else {
            return;
        };
        if panel.connecting || panel.check_prompt_available().is_err() {
            return;
        }
        let panel_id = panel.prompt_input.entity_id();
        panel.connecting = true;
        panel.connection_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut connection = choice.load()?;
                    connection.check_connection()?;
                    Ok::<_, String>(connection)
                })
                .await;
            let _ = this.update(cx, |editor, cx| {
                let Some(panel) = editor.ai_assistant.as_mut() else {
                    return;
                };
                if panel.prompt_input.entity_id() != panel_id {
                    return;
                }
                panel.connecting = false;
                match result {
                    Ok(connection) => {
                        if connection.is_upstream() {
                            panel.connection = None;
                            panel.connection_choice = ConnectionChoice::Auto;
                        } else {
                            if panel.connection.as_ref() != Some(&connection) {
                                panel.history.clear();
                                panel.history_checkpoint = None;
                                panel.pending_old_lawtext = None;
                            }
                            panel.connection = Some(connection);
                            panel.connection_choice = choice;
                        }
                        panel.show_settings = false;
                    }
                    Err(error) => panel.connection_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(not(any(target_family = "wasm", target_os = "android")))]
    pub(super) fn save_copilot_pat_and_connect(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.ai_assistant.as_mut() else {
            return;
        };
        let token = panel.copilot_token_input.read(cx).value().clone();
        crate::ai_client::save_copilot_token(&token);
        panel.connection_choice = ConnectionChoice::GitHubCopilot;
        panel.connection = None;
        self.connect_ai_assistant_to(ConnectionChoice::GitHubCopilot, cx);
    }

    #[cfg(not(any(target_family = "wasm", target_os = "android")))]
    pub(super) fn select_upstream_ai_connection(&mut self, id: String, cx: &mut Context<Self>) {
        crate::ai::connection::select(&id);
        if let Some(panel) = self.ai_assistant.as_mut() {
            if panel.connecting {
                return;
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if panel.selected_agent.is_some() {
                panel.acp_session = None;
                panel.selected_agent = None;
                crate::ai_assistant_acp::save_selected_agent(None);
            }
            panel.connection_choice = ConnectionChoice::Auto;
            panel.connection = None;
            panel.connection_error = None;
            panel.upstream_custom_model = false;
            panel.pending_old_lawtext = None;
        }
        if let Some(selected) = crate::ai::connection::selected() {
            self.ai_models_ensure(&selected, cx);
        }
        cx.notify();
    }

    #[cfg(not(any(target_family = "wasm", target_os = "android")))]
    pub(super) fn select_special_ai_connection(&mut self, choice: ConnectionChoice, cx: &mut Context<Self>) {
        let Some(panel) = self.ai_assistant.as_mut() else {
            return;
        };
        if panel.connecting {
            return;
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if panel.selected_agent.is_some() {
            panel.acp_session = None;
            panel.selected_agent = None;
            crate::ai_assistant_acp::save_selected_agent(None);
        }
        panel.connection_choice = choice;
        panel.connection = None;
        panel.connection_error = None;
        panel.upstream_custom_model = false;
        panel.pending_old_lawtext = None;
        match choice {
            ConnectionChoice::GoogleOAuth => {
                if crate::mobile_google::account().is_some() {
                    panel.connection = ConnectionChoice::GoogleOAuth.load().ok();
                } else {
                    panel.show_settings = true;
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    {
                        panel.settings_tab = AssistantSettingsTab::Builtin;
                    }
                }
            }
            ConnectionChoice::GitHubCopilot => {
                if crate::ai_client::copilot_token_source_label().is_some() {
                    self.connect_ai_assistant_to(ConnectionChoice::GitHubCopilot, cx);
                    return;
                }
                panel.show_settings = true;
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                {
                    panel.settings_tab = AssistantSettingsTab::Builtin;
                }
            }
            _ => {}
        }
        cx.notify();
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn start_copilot_device_sign_in(&mut self, cx: &mut Context<Self>) {
        use sorane_github::DeviceTokenPoll;
        use std::time::{Duration, Instant};

        let Some(panel) = self.ai_assistant.as_mut() else { return };
        if panel.connecting || panel.copilot_device_polling || panel.check_prompt_available().is_err() {
            return;
        }
        panel.copilot_device_generation = panel.copilot_device_generation.wrapping_add(1);
        let panel_id = panel.prompt_input.entity_id();
        let generation = panel.copilot_device_generation;
        let is_current = move |panel: &AiAssistantState| {
            panel.copilot_device_polling
                && panel.prompt_input.entity_id() == panel_id
                && panel.copilot_device_generation == generation
        };
        panel.copilot_device_polling = true;
        panel.copilot_device_flow = None;
        panel.connection_error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = async {
                let code = cx.background_executor()
                    .spawn(async { crate::ai_client::start_copilot_device_flow() })
                    .await?;
                let shown = this.update(cx, |editor, cx| {
                    let Some(panel) = editor.ai_assistant.as_mut().filter(|panel| is_current(panel)) else {
                        return false;
                    };
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(code.user_code.clone()));
                    cx.open_url(&code.verification_uri);
                    panel.copilot_device_flow = Some(code.clone());
                    cx.notify();
                    true
                }).unwrap_or(false);
                if !shown {
                    return Ok(None);
                }

                let expired = "認証コードの有効期限が切れました。もう一度お試しください。";
                let mut interval = Duration::from_secs(code.interval.max(5));
                let deadline = Instant::now() + Duration::from_secs(code.expires_in.min(900));
                loop {
                    cx.background_executor().timer(interval.min(deadline.saturating_duration_since(Instant::now()))).await;
                    let active = this.read_with(cx, |editor, _| {
                        editor.ai_assistant.as_ref().is_some_and(&is_current)
                    }).unwrap_or(false);
                    if !active {
                        return Ok(None);
                    }
                    if Instant::now() >= deadline {
                        return Err(expired.to_string());
                    }
                    let device_code = code.device_code.clone();
                    let poll = cx.background_executor()
                        .spawn(async move { crate::ai_client::poll_copilot_device_token(&device_code) })
                        .await?;
                    match poll {
                        DeviceTokenPoll::Pending => {}
                        DeviceTokenPoll::SlowDown => interval += Duration::from_secs(5),
                        DeviceTokenPoll::Authorized { access_token } => return Ok(Some(access_token)),
                        DeviceTokenPoll::Expired => return Err(expired.to_string()),
                        DeviceTokenPoll::AccessDenied => return Err("認証がキャンセルされました。".into()),
                        DeviceTokenPoll::Error(error) => return Err(error),
                    }
                }
            }.await;

            let _ = this.update(cx, |editor, cx| {
                let Some(panel) = editor.ai_assistant.as_mut().filter(|panel| is_current(panel)) else { return };
                panel.copilot_device_polling = false;
                panel.copilot_device_flow = None;
                match result.and_then(|token| token.as_deref().map(crate::ai_client::save_sorane_copilot_session_token).transpose()) {
                    Ok(Some(())) => {
                        #[cfg(not(target_os = "android"))]
                        { panel.connection_choice = ConnectionChoice::GitHubCopilot; }
                        editor.connect_ai_assistant_to(ConnectionChoice::GitHubCopilot, cx);
                    }
                    Ok(None) => {}
                    Err(error) => panel.connection_error = Some(error),
                }
                cx.notify();
            });
        }).detach();
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn cancel_copilot_device_sign_in(&mut self, cx: &mut Context<Self>) {
        if let Some(panel) = self.ai_assistant.as_mut() {
            panel.copilot_device_generation = panel.copilot_device_generation.wrapping_add(1);
            panel.copilot_device_polling = false;
            panel.copilot_device_flow = None;
        }
        cx.notify();
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn sign_out_copilot_session(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = crate::ai_client::clear_sorane_copilot_session_token() {
            if let Some(panel) = self.ai_assistant.as_mut() {
                panel.connection_error = Some(error);
                cx.notify();
            }
            return;
        }
        #[cfg(target_os = "android")]
        self.disconnect_android_chat_model(ConnectionChoice::GitHubCopilot, cx);
        #[cfg(not(target_os = "android"))]
        if let Some(panel) = self.ai_assistant.as_mut() {
            panel.connection = None;
            if panel.connection_choice == ConnectionChoice::GitHubCopilot {
                panel.connection_choice = ConnectionChoice::Auto;
            }
            panel.connection_error = None;
        }
        cx.notify();
    }

    pub(super) fn stop_ai_assistant(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_family = "wasm")]
        abort_browser_stream();
        #[cfg(not(target_family = "wasm"))]
        if let Some(p) = &self.ai_assistant
            && p.streaming && self.assistant_output.is_some()
        {
            self.emit_assistant_event(json!({"event":"stopped","run_id":p.run_id}));
        }
        if let Some(p) = self.ai_assistant.as_mut() {
            #[cfg(target_os = "android")]
            { p.android_local_task = None; }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if p.acp_cancel.take().is_some() {
                if let Some((_, conversation)) = p.acp_session.take() {
                    conversation.clear_resume();
                }
                p.messages.push(UiMessage::new(UiMessageKind::Assistant, crate::i18n::text("ai.acp-cancelled").to_string()));
            }
            p.streaming = false;
            p.run_id = p.run_id.wrapping_add(1);
            if let Some(start) = p.assistant_history_start.take() {
                p.history.truncate(start);
            }
            if !p.streaming_text.is_empty() {
                let text = std::mem::take(&mut p.streaming_text);
                p.messages.push(UiMessage::new(UiMessageKind::Assistant, text));
            }
        }
        cx.notify();
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    pub(crate) fn reset_ai_folder_context(&mut self, cx: &mut Context<Self>) {
        self.clear_assistant_skill();
        self.clear_ai_assistant_history(cx);
    }

    pub(super) fn clear_ai_assistant_history(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(record) = self.file_path().as_deref()
            .and_then(|path| crate::ai_assistant_acp::ResumeRecord::for_document(path, self.is_read_only()))
        {
            record.clear();
        }
        #[cfg(target_family = "wasm")]
        abort_browser_stream();
        #[cfg(not(target_family = "wasm"))]
        if self.ai_assistant.is_some() && self.assistant_output.is_some() {
            self.emit_assistant_event(json!({"event":"reset"}));
        }
        if let Some(p) = self.ai_assistant.as_mut() {
            #[cfg(target_os = "android")]
            { p.android_local_task = None; }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                p.acp_cancel = None;
                if let Some((_, conversation)) = p.acp_session.take() {
                    conversation.clear_resume();
                }
            }
            p.streaming = false;
            p.run_id = p.run_id.wrapping_add(1);
            p.streaming_text.clear();
            p.messages.clear();
            p.history.clear();
            p.pending_attachments.clear();
            p.browser_pending = None;
            p.assistant_review = None;
            p.assistant_history_start = None;
            p.history_checkpoint = None;
        }
        cx.notify();
    }

    pub(super) fn load_assistant_skill(&self, name: &str) -> Result<ibis_formats::agent_skill::Skill, String> {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        if let Some(pane) = self.folder_pane.as_ref()
            && pane.folder.skills.iter().any(|skill| skill.name == name)
        {
            return pane.folder.load_skill(name);
        }
        if let Some(builtin) = sorane_github::assistant_harness::builtin_skill(name) {
            return ibis_formats::agent_skill::parse(builtin.name, builtin.raw_markdown)
                .map_err(|error| error.to_string());
        }
        Err(format!("Skill not found: {name}"))
    }

    pub(crate) fn clear_assistant_skill(&mut self) {
        if let Some(panel) = self.ai_assistant.as_mut() {
            panel.selected_skill = None;
        }
    }

    pub(super) fn select_assistant_skill(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
        if self.ai_assistant.as_ref().is_none_or(|panel| panel.check_prompt_available().is_err()) {
            return;
        }
        match name.map(|name| self.load_assistant_skill(name)).transpose() {
            Ok(skill) => {
                if let Some(panel) = self.ai_assistant.as_mut() {
                    panel.selected_skill = skill;
                    cx.notify();
                }
            }
            Err(error) => self.show_alert(crate::i18n::text("ai.skills"), error.into(), cx),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn select_assistant_agent(&mut self, agent_id: Option<String>, cx: &mut Context<Self>) {
        if let Some(panel) = self.ai_assistant.as_mut() {
            if panel.streaming {
                return;
            }
            if panel.selected_agent != agent_id {
                panel.acp_session = None;
                panel.selected_agent = agent_id.clone();
                crate::ai_assistant_acp::save_selected_agent(agent_id.as_deref());
                cx.notify();
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn open_external_agent_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(panel) = self.ai_assistant.as_mut() {
            panel.show_settings = true;
            panel.settings_tab = AssistantSettingsTab::ExternalAgents;
            panel.agent_form_error = None;
            cx.notify();
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn add_external_agent_preset(
        &mut self,
        preset: crate::ai_assistant_acp::ExternalAgentConfig,
        cx: &mut Context<Self>,
    ) {
        let mut agents = crate::ai_assistant_acp::load_external_agents();
        if !agents.iter().any(|existing| existing.id == preset.id) {
            agents.push(preset.clone());
            crate::ai_assistant_acp::save_external_agents(&agents);
        }
        if let Some(panel) = self.ai_assistant.as_mut() {
            panel.agent_form_error = None;
            panel.acp_session = None;
            panel.selected_agent = Some(preset.id.clone());
            crate::ai_assistant_acp::save_selected_agent(Some(&preset.id));
        }
        cx.notify();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn add_external_agent_from_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.ai_assistant.as_ref() else { return };
        let name = panel.agent_name_input.read(cx).value().trim().to_string();
        let command = panel.agent_command_input.read(cx).value().trim().to_string();
        let args_raw = panel.agent_args_input.read(cx).value().trim().to_string();
        if command.is_empty() {
            if let Some(panel) = self.ai_assistant.as_mut() {
                panel.agent_form_error = Some("コマンドを入力してください。".into());
                cx.notify();
            }
            return;
        }
        let display_name = if name.is_empty() { command.clone() } else { name };
        let args = crate::ai_assistant_acp::parse_args_line(&args_raw);
        let mut agents = crate::ai_assistant_acp::load_external_agents();
        let base_id: String = display_name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .to_string();
        let base_id = if base_id.is_empty() { "custom-agent".to_string() } else { base_id };
        let mut id = base_id.clone();
        let mut suffix = 2usize;
        while agents.iter().any(|a| a.id == id) || id == "builtin" || id == "env-acp" {
            id = format!("{base_id}-{suffix}");
            suffix += 1;
        }
        let agent = crate::ai_assistant_acp::ExternalAgentConfig {
            id: id.clone(),
            name: display_name,
            command,
            args,
            env: Default::default(),
        };
        agents.push(agent);
        crate::ai_assistant_acp::save_external_agents(&agents);
        if let Some(panel) = self.ai_assistant.as_mut() {
            panel.agent_form_error = None;
            panel.agent_name_input.update(cx, |input, cx| input.set_value("", window, cx));
            panel.agent_command_input.update(cx, |input, cx| input.set_value("", window, cx));
            panel.agent_args_input.update(cx, |input, cx| input.set_value("", window, cx));
            panel.acp_session = None;
            panel.selected_agent = Some(id.clone());
            crate::ai_assistant_acp::save_selected_agent(Some(&id));
        }
        cx.notify();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn remove_external_agent(&mut self, agent_id: &str, cx: &mut Context<Self>) {
        let mut agents = crate::ai_assistant_acp::load_external_agents();
        agents.retain(|agent| agent.id != agent_id);
        crate::ai_assistant_acp::save_external_agents(&agents);
        if let Some(panel) = self.ai_assistant.as_mut() {
            if panel.selected_agent.as_deref() == Some(agent_id) {
                panel.selected_agent = None;
                panel.acp_session = None;
                crate::ai_assistant_acp::save_selected_agent(None);
            }
            cx.notify();
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn save_external_mcp_from_form(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.ai_assistant.as_ref() else { return };
        let name = panel.mcp_name_input.read(cx).value().trim().to_string();
        let command = panel.mcp_command_input.read(cx).value().trim().to_string();
        let args_raw = panel.mcp_args_input.read(cx).value().trim().to_string();
        if name.is_empty() || command.is_empty() {
            if let Some(panel) = self.ai_assistant.as_mut() {
                panel.mcp_form_error = Some("表示名とコマンドを入力してください。".into());
                cx.notify();
            }
            return;
        }
        let config = crate::ai_assistant_mcp::ExternalMcpConfig {
            enabled: true,
            name,
            command,
            args: crate::ai_assistant_acp::parse_args_line(&args_raw),
        };
        if !config.valid() {
            if let Some(panel) = self.ai_assistant.as_mut() {
                panel.mcp_form_error = Some("設定が長すぎるか、利用できない文字を含んでいます。".into());
                cx.notify();
            }
            return;
        }
        crate::ai_assistant_mcp::save_config(Some(&config));
        if let Some(panel) = self.ai_assistant.as_mut() {
            panel.mcp_form_error = None;
        }
        cx.notify();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn disable_external_mcp(&mut self, cx: &mut Context<Self>) {
        crate::ai_assistant_mcp::save_config(None);
        if let Some(panel) = self.ai_assistant.as_mut() {
            panel.mcp_form_error = None;
        }
        cx.notify();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn acp_resume_record(
        &self,
        agent: Option<&crate::ai_assistant_acp::ExternalAgentConfig>,
    ) -> Option<crate::ai_assistant_acp::ResumeRecord> {
        if self.is_dirty() {
            return None;
        }
        let path = self.file_path()?;
        let stamp = crate::file_watch::DiskStamp::stat(&path)?;
        if !self.watch.known.as_ref().is_some_and(|known| known.same_stat(&stamp)) {
            return None;
        }
        crate::ai_assistant_acp::ResumeRecord::for_document_with_agent(
            &path,
            self.is_read_only(),
            agent,
        )
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn submit_acp_prompt(
        &mut self, user: String, run_id: u64, skill: Option<ibis_formats::agent_skill::Skill>,
        formula_messages: Option<Vec<ChatMessage>>, cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.check_assistant_connection_document()?;
        let formula_only = formula_messages.is_some();
        if user.is_empty() || (!formula_only && user.len() > 8192) {
            return Err("ACP requires a prompt of 1 to 8192 bytes.".into());
        }
        let mut turn = self.assistant_turn();
        let kind = ibis_formats::Kind::of(&turn.base);
        let read_only = self.is_read_only();
        let mut tools = crate::ai_assistant_acp::document_schema(kind, read_only);
        if tools.is_empty() {
            return Err("ACP supports DOCX, XLSX and PPTX document drafts.".into());
        }
        let editor_kind = self.ai_doc_kind();
        let mut editor_tools = std::collections::BTreeMap::new();
        for definition in document_tool_definitions(editor_kind) {
            let function = definition.function;
            let Some(access) = acp_editor_tool_access(&function.name) else { continue };
            let readable = access == ibis_doc_service::Access::Read;
            editor_tools.insert(function.name.clone(), access);
            if !read_only || readable {
                tools.push(json!({"name":function.name,"description":function.description,
                    "inputSchema":function.parameters,"annotations":{"readOnlyHint":readable}}));
            }
        }
        tools.push(json!({"name":"document_context","description":"Read the active document type, visible sheet or slide, and the selected A1 range if present.","inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true}}));
        let editable_sources: Vec<_> = [EditableSourceKind::Markdown, EditableSourceKind::Mermaid].into_iter()
            .filter_map(|kind| with_format!(self, ai_editable_source(self, kind)).ok().map(|source| (kind, source)))
            .collect();
        if !editable_sources.is_empty() {
            let markdown = editable_sources.iter().any(|(kind, _)| *kind == EditableSourceKind::Markdown);
            tools.extend(crate::ai_tools::source_tool_definitions(markdown).into_iter().filter_map(|tool| {
                let function = tool.function;
                let readable = function.name == "read_editable_source";
                (!read_only || readable).then(|| json!({"name":function.name,"description":function.description,
                    "inputSchema":function.parameters,"annotations":{"readOnlyHint":readable}}))
            }));
        }
        let acp_mode = match editor_kind {
            AiDocKind::Xlsx => sorane_github::assistant_harness::DocumentMode::Spreadsheet,
            AiDocKind::Pptx => sorane_github::assistant_harness::DocumentMode::Presentation,
            AiDocKind::Docx => sorane_github::assistant_harness::DocumentMode::Document,
        };
        let acp_ctx = self.build_assistant_harness_context(
            sorane_github::assistant_harness::SurfaceKind::Acp,
            acp_mode,
            true,
            vec!["acp_document_mcp".into()],
        );
        let acp_prefix = sorane_github::assistant_harness::build_acp_prompt_prefix(&acp_ctx);
        let mut prompt = format!("{acp_prefix}\n\nUser request: {user}");
        let folder = self.folder_pane.as_ref().map(|pane| {
            Self::append_assistant_folder_context(pane, turn.path.as_deref(), &mut prompt);
            tools.extend(crate::folder_context::tools().into_iter().map(|tool| {
                let function = tool.function;
                json!({"name":function.name,"description":function.description,
                    "inputSchema":function.parameters,"annotations":{"readOnlyHint":true}})
            }));
            pane.folder.clone()
        });
        let skill_name = skill.map(|skill| {
            append_assistant_skill_context(&skill, &mut prompt);
            skill.metadata.name
        });
        let selected_agent_id = self.ai_assistant.as_ref().and_then(|panel| panel.selected_agent.clone());
        let agent_config = crate::ai_assistant_acp::find_external_agent(selected_agent_id.as_deref());
        let resume = (!formula_only)
            .then(|| self.acp_resume_record(agent_config.as_ref()))
            .flatten();
        let panel = self.ai_assistant.as_mut().ok_or("Assistant panel is closed")?;
        panel.check_prompt_available()?;
        let analysis_sources = panel.analysis_sources.as_ref()
            .filter(|(file_id, _)| kind == ibis_formats::Kind::Workbook && *file_id == turn.file_id)
            .map(|(_, paths)| paths.clone());
        let has_sqlite = analysis_sources.as_ref().is_some_and(|paths| paths.iter().any(|path| ibis_doc_service::is_sqlite(path)));
        if let Some(paths) = &analysis_sources {
            append_assistant_analysis_context(paths, &mut prompt);
            tools.extend(crate::ai_tools::sqlite_tool_definitions().filter_map(|tool| {
                let function = tool.function;
                let descriptor = ibis_doc_service::sqlite_tools().iter().find(|entry| entry.name == function.name)?;
                let readable = descriptor.access == ibis_doc_service::Access::Read;
                (assistant_sqlite_available(&function.name, has_sqlite) && (!read_only || readable)).then(|| json!({
                    "name":function.name,"description":function.description,
                    "inputSchema":function.parameters,"annotations":{"readOnlyHint":readable}
                }))
            }));
        }
        let workspace_context = self.folder_pane.as_ref().map(|pane| (pane.use_agent_instructions, pane.use_agent_memory));
        let resume = resume.filter(|_| workspace_context.is_none() && analysis_sources.is_none());
        let scope = AcpScope {
            file_id: turn.file_id, path: turn.path.clone(), kind, read_only,
            workspace_context, analysis_sources: analysis_sources.clone(),
            agent_id: selected_agent_id,
        };
        let isolated_conversation = if let Some(messages) = formula_messages {
            // The dedicated command sees only the selected formula, even after
            // a conversation that had full document access.
            prompt = messages.into_iter().filter_map(|message| message.content).collect::<Vec<_>>().join("\n\n");
            tools.clear();
            Some(crate::ai_assistant_acp::Conversation::start(None, agent_config.clone())?)
        } else {
            None
        };
        if !formula_only && panel.acp_session.as_ref().is_none_or(|(previous, _)| *previous != scope) {
            panel.acp_session = None;
            panel.acp_session = Some((
                scope.clone(),
                crate::ai_assistant_acp::Conversation::start(resume.clone(), agent_config)?,
            ));
        }
        if !formula_only
            && let Some((_, conversation)) = panel.acp_session.as_mut()
        {
            conversation.restrict_resume(resume.as_ref());
        }
        let cancel = crate::ai_assistant_acp::Cancellation::default();
        let flag = cancel.flag();
        let display_prompt = user.clone();
        let mut law_baseline = (editor_kind == AiDocKind::Docx).then(|| panel.pending_old_lawtext.clone()).flatten();
        let conversation = isolated_conversation.as_ref()
            .or_else(|| panel.acp_session.as_ref().map(|(_, conversation)| conversation))
            .expect("ACP conversation exists");
        let (deltas, mut updates) = futures::channel::mpsc::unbounded();
        let outcome = conversation.submit(json!(tools), move |session| {
            let mut commands = Vec::new();
            let mut labels = Vec::new();
            let mut edits = 0;
            let mut evidence = std::collections::BTreeSet::new();
            let mut new_documents = Vec::new();
            let mut credential = None;
            let mut tool_calls = 0;
            let result = session.prompt(&prompt, flag, |chunk| {
                if !chunk.is_empty() { let _ = deltas.unbounded_send(chunk.to_owned()); }
            }, |name, args| {
                if formula_only {
                    return Err("Document tools are unavailable for dedicated formula explanations.".into());
                }
                tool_calls += 1;
                if tool_calls > 64 {
                    return Err("The ACP turn has reached its 64-tool limit.".into());
                }
                if name == "document_context" {
                    if !args.as_object().is_some_and(|args| args.is_empty()) {
                        return Err("document_context accepts no arguments".into());
                    }
                    return Ok(Self::assistant_document_context(&turn));
                }
                let call = ToolCall {
                    id: name.into(), kind: "function".into(),
                    function: crate::ai_client::ToolCallFunction { name: name.into(), arguments: args.to_string() },
                };
                if crate::folder_context::recognizes(name) {
                    let folder = folder.as_ref().ok_or("No reference folder is open")?;
                    let result = crate::folder_context::run(folder, &call, skill_name.as_deref())?;
                    for reference in &result.references {
                        if evidence.len() == 8 { break; }
                        evidence.insert(format!("Evidence: {}", reference.label()));
                    }
                    return Ok(result.value);
                }
                if credential.is_some() {
                    return Err("Resolve the pending credential request before requesting more document operations.".into());
                }
                if matches!(name, "read_editable_source" | "replace_source_text") {
                    if !commands.is_empty() {
                        return Err("Review the proposed document edits before using editable source.".into());
                    }
                    let editing = name == "replace_source_text";
                    if editing && (read_only || edits >= 16) {
                        return Err("The document is read-only or the ACP draft has reached its 16-edit limit.".into());
                    }
                    let value = Self::stage_source_tool(name, &call.function.arguments, &mut turn, |kind| {
                        editable_sources.iter().find(|(candidate, _)| *candidate == kind)
                            .map(|(_, source)| source.clone()).ok_or_else(|| "No editable source for this target".into())
                    })?;
                    if editing {
                        edits += 1;
                    }
                    return Ok(value);
                }
                if turn.source_edit.is_some() {
                    return Err("Review the proposed source edit before using other document tools.".into());
                }
                if let Some(tool) = ibis_doc_service::sqlite_tools().iter().find(|tool| tool.name == name) {
                    let paths = analysis_sources.as_ref().ok_or("No analysis files selected")?;
                    if !assistant_sqlite_available(name, has_sqlite) {
                        return Err("This tool requires a selected SQLite file.".into());
                    }
                    if tool.access == ibis_doc_service::Access::Edit && (read_only || edits >= 16) {
                        return Err("The document is read-only or the ACP draft has reached its 16-edit limit.".into());
                    }
                    let prepare = prepare_assistant_sqlite(paths.clone(), tool.name, tool.access,
                        &call.function.arguments, turn.draft.presentation());
                    let (value, staged) = prepare().and_then(|result| stage_assistant_sqlite(result, &mut turn))
                        .map_err(|error| error.message)?;
                    if !staged.is_empty() {
                        edits += 1;
                        labels.push(name.to_owned());
                        commands.extend(staged);
                    }
                    return Ok(value);
                }
                let catalog_tool = ibis_doc_service::document_tools(kind).find(|tool| tool.name == name);
                let access = catalog_tool.map(|tool| tool.access).or_else(|| editor_tools.get(name).copied())
                    .ok_or("Unsupported document tool")?;
                if access == ibis_doc_service::Access::Edit && (read_only || edits >= 16) {
                    return Err("The document is read-only or the ACP draft has reached its 16-edit limit.".into());
                }
                if name == "parse_vc_token" && read_only && args["import_to_sheet"] == true {
                    return Err("Cannot import a credential into a read-only workbook.".into());
                }
                if matches!(name, "issue_vc_preview" | "prepare_oid4vp_presentation") {
                    if !commands.is_empty() {
                        return Err("Apply or discard the document edits before preparing a credential.".into());
                    }
                    let preview = Self::credential_approval_preview(&turn, &call)?;
                    credential = Some((call, preview));
                    return Ok(json!({"state":"awaiting_gui_confirmation"}));
                }
                if name == "open_markdown_document" {
                    if new_documents.len() >= 4 {
                        return Err("The ACP turn has reached its four-document limit.".into());
                    }
                    let (title, opened, target) = Self::prepare_assistant_markdown(&call.function.arguments)?;
                    let result = json!({"prepared":true,"title":title,"target":target});
                    new_documents.push((title, opened, target));
                    edits += 1;
                    return Ok(result);
                }
                if name == "search_egov_law" {
                    let arguments = serde_json::from_value(args).map_err(|error| error.to_string())?;
                    let value = crate::egov_law_client::search_egov_law(arguments)?;
                    if evidence.len() < 8 { evidence.insert("Evidence: search_egov_law".into()); }
                    return Ok(value);
                }
                let (value, staged, label) = Self::stage_document_tool(editor_kind, kind, &call, &mut turn, &mut law_baseline);
                let value: serde_json::Value = serde_json::from_str(&value).map_err(|error| error.to_string())?;
                if let Some(error) = value["error"].as_str() { return Err(error.to_owned()); }
                if !staged.is_empty() {
                    edits += 1;
                    labels.push(label);
                } else if catalog_tool.is_some_and(|tool| tool.returns_content) && evidence.len() < 8 {
                    evidence.insert(format!("Evidence: {label}"));
                }
                commands.extend(staged);
                Ok(value)
            });
            labels.extend(evidence);
            if tool_calls > 64 {
                return Err(crate::i18n::text("ai.tool-round-limit").to_string());
            }
            let result = result.and_then(|text| {
                if formula_only && text.trim().is_empty() {
                    return Err(crate::i18n::text("xlsx.ai-explain-formula-incomplete").to_string());
                }
                Ok(text)
            });
            result.map(|text| (text, turn, commands, labels, law_baseline, new_documents, credential, session.checkpoint()))
        });
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => { panel.acp_session = None; return Err(error); }
        };
        panel.run_id = run_id;
        panel.streaming = true;
        panel.streaming_text.clear();
        panel.messages.push(UiMessage::new(UiMessageKind::User, display_prompt));
        panel.acp_cancel = Some(cancel);
        self.emit_assistant_event(json!({"event":"started","run_id":run_id,"harness":"acp"}));
        cx.spawn(async move |editor, cx| {
            use futures::StreamExt;
            while let Some(delta) = updates.next().await {
                let _ = editor.update(cx, |editor, cx| {
                    let Some(panel) = editor.ai_assistant.as_mut()
                        .filter(|panel| panel.run_id == run_id && panel.streaming) else { return };
                    panel.streaming_text.push_str(&delta);
                    panel.scroll_handle.scroll_to_bottom();
                    editor.emit_assistant_event(json!({"event":"delta","run_id":run_id,"text":delta}));
                    cx.notify();
                });
            }
            let result = outcome.await.unwrap_or_else(|_| Err("The ACP worker stopped unexpectedly.".into()));
            let _ = editor.update(cx, |editor, cx| {
                let current_resume = (!formula_only)
                    .then(|| {
                        let agent = crate::ai_assistant_acp::find_external_agent(
                            scope.agent_id.as_deref(),
                        );
                        editor.acp_resume_record(agent.as_ref())
                    })
                    .flatten();
                let analysis_sources = editor.ai_assistant.as_ref().and_then(|panel| panel.analysis_sources.as_ref())
                    .filter(|(file_id, _)| scope.kind == ibis_formats::Kind::Workbook && *file_id == editor.file_id)
                    .map(|(_, paths)| paths);
                let valid_scope = scope.analysis_sources.as_ref() == analysis_sources
                    && scope.file_id == editor.file_id && scope.path == editor.file_path()
                    && scope.kind == ibis_formats::Kind::of(editor.presentation()) && scope.read_only == editor.is_read_only()
                    && scope.workspace_context == editor.folder_pane.as_ref().map(|pane| (pane.use_agent_instructions, pane.use_agent_memory));
                let result = result.and_then(|(text, turn, commands, labels, law_baseline, new_documents, credential, checkpoint)| {
                    if valid_scope && turn.matches_target(editor.file_id, editor.file_path().as_deref(), editor.presentation()) {
                        Ok((text, turn, commands, labels, law_baseline, new_documents, credential, checkpoint))
                    } else {
                        Err("The document changed during the ACP turn.".into())
                    }
                });
                let Some(panel) = editor.ai_assistant.as_mut().filter(|panel| panel.run_id == run_id && panel.streaming) else { return };
                panel.acp_cancel = None;
                panel.streaming = false;
                panel.streaming_text.clear();
                let mut navigation = None;
                let mut prepared_documents = Vec::new();
                let event = match result {
                    Ok((text, turn, commands, labels, law_baseline, new_documents, credential, checkpoint)) => {
                        prepared_documents = new_documents;
                        if let Some((record, id)) = checkpoint
                            && current_resume.as_ref() == Some(&record)
                            && panel.acp_session.as_ref().is_some_and(|(_, conversation)| conversation.can_save(&record))
                            && let Err(error) = record.save(&id)
                        {
                            log::warn!("Could not save the ACP session: {error}");
                        }
                        if !formula_only && editor_kind == AiDocKind::Docx {
                            panel.pending_old_lawtext = law_baseline;
                        }
                        if credential.is_none() && !AssistantReview::has_changes(&turn, &commands) && turn.navigate {
                            navigation = Some((turn.active, turn.selection));
                        }
                        if !text.trim().is_empty() {
                            panel.messages.push(UiMessage::new(UiMessageKind::Assistant, text.clone()));
                        }
                        panel.assistant_review = AssistantReview::build_with_credential(
                            turn, commands, &labels, panel.history.len(), true, credential,
                        );
                        match &panel.assistant_review {
                            Some(review) if review.credential.is_some() => json!({"event":"review","run_id":run_id,"preview":"Credential confirmation required in the GUI","text":text}),
                            Some(review) => json!({"event":"review","run_id":run_id,"preview":review.preview,"text":text}),
                            None => json!({"event":"completed","run_id":run_id,"review":false,"text":text}),
                        }
                    }
                    Err(error) => {
                        if !formula_only { panel.acp_session = None; }
                        panel.messages.push(UiMessage::new(UiMessageKind::Error, error.clone()));
                        json!({"event":"error","run_id":run_id,"message":error})
                    }
                };
                panel.scroll_handle.scroll_to_bottom();
                if let Some((active, selection)) = navigation {
                    editor.apply_assistant_navigation(active, selection, cx);
                }
                for (title, opened, target) in prepared_documents {
                    Self::open_prepared_assistant_markdown(title, opened, target, cx);
                }
                editor.emit_assistant_event(event);
                cx.notify();
            });
        }).detach();
        cx.notify();
        Ok(())
    }
}
