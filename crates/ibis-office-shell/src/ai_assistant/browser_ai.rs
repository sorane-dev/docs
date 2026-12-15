// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl BaseEditor {
    #[cfg(target_family = "wasm")]
    pub(super) fn load_ai_browser_catalog(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let catalog = load_browser_catalog().await;
            let _ = this.update(cx, |editor, cx| editor.apply_browser_catalog(catalog, cx));
        })
        .detach();
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn apply_browser_catalog(&mut self, catalog: Result<crate::ai_client::BrowserCatalog, String>, cx: &mut Context<Self>) {
        let Some(panel) = self.ai_assistant.as_mut() else { return };
        let provider = BrowserProvider::load();
        match catalog {
            Ok(catalog) => {
                if provider == BrowserProvider::GitHubCopilot {
                    set_browser_csrf(&catalog.csrf);
                }
                if let Some(err_code) = catalog.error.as_deref().filter(|s| !s.is_empty()) {
                    let combined = match catalog.detail.as_deref().filter(|d| !d.is_empty()) {
                        Some(d) => format!("{err_code}: {d}"),
                        None => err_code.to_string(),
                    };
                    let msg = explain_ai_error(&combined);
                    panel.browser_status = if msg.is_empty() { combined } else { msg };
                } else {
                    panel.browser_status.clear();
                }
                panel.browser_models = catalog.models;
                let current = AiConfig::load_saved().model;
                let known = !current.is_empty()
                    && panel.browser_models.iter().any(|model| model.key == current);
                if !known {
                    let fallback = catalog
                        .default_model
                        .as_deref()
                        .and_then(|id| panel.browser_models.iter().find(|model| model.key == id))
                        .or_else(|| panel.browser_models.first());
                    if let Some(model) = fallback {
                        crate::settings::set(crate::ai_client::SETTING_MODEL, &model.key);
                    }
                }
            }
            Err(err) => {
                if provider == BrowserProvider::GitHubCopilot {
                    set_browser_csrf("");
                }
                let message = explain_ai_error(&err);
                panel.browser_status = if message.is_empty() { err } else { message };
            }
        }
        cx.notify();
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn select_browser_provider(
        &mut self,
        provider: BrowserProvider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        provider.save();
        if let Some(panel) = self.ai_assistant.as_mut() {
            panel.browser_models.clear();
            panel.browser_status.clear();
            let default_base = provider.default_base_url().to_string();
            if !default_base.is_empty() {
                panel.base_url_input.update(cx, |input, cx| {
                    input.set_value(default_base.clone(), window, cx);
                });
                crate::settings::set(crate::ai_client::SETTING_BASE_URL, &default_base);
            }
        }
        self.load_ai_browser_catalog(cx);
        cx.notify();
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn save_browser_ai_settings(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.ai_assistant.as_ref() else {
            return;
        };
        let cfg = AiConfig {
            base_url: p.base_url_input.read(cx).value().trim().to_string(),
            model: p.model_input.read(cx).value().trim().to_string(),
            api_key: p.api_key_input.read(cx).value().trim().to_string(),
        };
        cfg.save();
        crate::ai_client::save_copilot_token(&p.copilot_token_input.read(cx).value());
        self.load_ai_browser_catalog(cx);
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn select_browser_model(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let allowed = self
            .ai_assistant
            .as_ref()
            .is_some_and(|panel| panel.browser_models.iter().any(|model| model.key == key));
        if !allowed {
            return;
        }
        crate::settings::set(crate::ai_client::SETTING_MODEL, &key);
        let prompt = self.ai_assistant.as_mut().and_then(|panel| panel.browser_pending.take()).map(|pending| pending.prompt);
        if let Some(panel) = self.ai_assistant.as_ref() {
            panel.model_input.update(cx, |input, cx| input.set_value(key, window, cx));
            if let Some(prompt) = prompt {
                panel.prompt_input.update(cx, |input, cx| input.set_value(prompt, window, cx));
            }
        }
        cx.notify();
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn browser_char_budget(&self) -> usize {
        let key = AiConfig::load().model;
        self.ai_assistant
            .as_ref()
            .and_then(|panel| panel.browser_models.iter().find(|model| model.key == key))
            .map(|model| model.max_input_chars)
            .unwrap_or(8_000)
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn push_ai_error(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(panel) = self.ai_assistant.as_mut() {
            panel.messages.push(UiMessage::new(UiMessageKind::Error, message));
            panel.scroll_handle.scroll_to_bottom();
        }
        cx.notify();
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn check_browser_provider_ready(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(panel) = self.ai_assistant.as_ref() else { return false };
        if panel.streaming || panel.assistant_review.is_some() {
            return false;
        }
        let provider = BrowserProvider::load();
        let has_copilot_pat = !crate::ai_client::load_saved_copilot_token().is_empty();
        if provider == BrowserProvider::GitHubCopilot && browser_csrf().is_empty() && !has_copilot_pat {
            let message = if panel.browser_status.is_empty() {
                "ログイン状態を確認しています。少し待ってからもう一度試してください。".to_string()
            } else {
                panel.browser_status.clone()
            };
            self.push_ai_error(message, cx);
            return false;
        }
        if provider == BrowserProvider::GoogleGeminiOAuth
            && panel.browser_models.is_empty()
            && !panel.browser_status.is_empty()
        {
            self.push_ai_error(panel.browser_status.clone(), cx);
            return false;
        }
        let active_model = AiConfig::load_saved().model;
        let model_known = if matches!(provider, BrowserProvider::GitHubCopilot | BrowserProvider::GoogleGeminiOAuth) {
            !active_model.is_empty()
                && panel.browser_models.iter().any(|model| model.key == active_model)
        } else {
            !active_model.is_empty()
        };
        if !model_known {
            self.push_ai_error(explain_ai_error("invalid_model"), cx);
            return false;
        }
        true
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn submit_browser_formula_explanation(
        &mut self,
        prompt: String,
        mut formula_messages: Vec<ChatMessage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.check_browser_provider_ready(cx) {
            return;
        }
        let is_local_llm = self.ai_assistant_is_local_llm();
        let dlp_mode = crate::ai_dlp::content_dlp_mode();
        if let Some(reason) = self.ai_dlp_block_message_for_local(is_local_llm) {
            self.push_ai_error(reason, cx);
            return;
        }
        let prompt = match crate::ai_dlp::apply_outbound_ai_content_dlp(&prompt, is_local_llm, dlp_mode) {
            crate::ai_dlp::OutboundDlpOutcome::Blocked { reason, .. } => {
                self.push_ai_error(reason, cx);
                return;
            }
            crate::ai_dlp::OutboundDlpOutcome::Allowed { text, .. } => text,
        };
        for msg in &mut formula_messages {
            if msg.role == "user"
                && let Some(content) = msg.content.as_deref()
            {
                match crate::ai_dlp::apply_outbound_ai_content_dlp(content, is_local_llm, dlp_mode) {
                    crate::ai_dlp::OutboundDlpOutcome::Blocked { reason, .. } => {
                        self.push_ai_error(reason, cx);
                        return;
                    }
                    crate::ai_dlp::OutboundDlpOutcome::Allowed { text, .. } => {
                        msg.content = Some(text);
                    }
                }
            }
        }
        let cfg = AiConfig::load();
        let run_id = {
            let Some(panel) = self.ai_assistant.as_mut() else { return };
            panel.browser_pending = None;
            panel.run_id = panel.run_id.wrapping_add(1);
            panel.streaming = true;
            panel.streaming_text.clear();
            panel.messages.push(UiMessage::new(UiMessageKind::User, prompt));
            panel.scroll_handle.scroll_to_bottom();
            panel.run_id
        };
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = stream_chat_completion(&cfg, &formula_messages, Vec::new(), |delta| {
                let delta_owned = delta.to_string();
                let _ = this.update(cx, |editor, cx| {
                    if let Some(panel) = editor.ai_assistant.as_mut()
                        && panel.streaming
                        && panel.run_id == run_id
                    {
                        panel.streaming_text.push_str(&delta_owned);
                        panel.scroll_handle.scroll_to_bottom();
                        cx.notify();
                    }
                });
            })
            .await;
            let outcome = outcome.and_then(|out| {
                if matches!(out.finish_reason.as_deref(), Some("length" | "content_filter"))
                    || (out.finish_reason.is_none() && !out.received_done)
                    || !out.tool_calls.is_empty()
                    || out.content.trim().is_empty()
                {
                    return Err(crate::i18n::text("xlsx.ai-explain-formula-incomplete").to_string());
                }
                Ok(out)
            });
            let _ = this.update(cx, |editor, cx| {
                let Some(panel) = editor.ai_assistant.as_mut() else { return };
                if !panel.streaming || panel.run_id != run_id {
                    return;
                }
                panel.streaming = false;
                panel.streaming_text.clear();
                match outcome {
                    Ok(out) => {
                        panel.messages.push(UiMessage::new(UiMessageKind::Assistant, out.content));
                    }
                    Err(err) => {
                        let message = explain_ai_error(&err);
                        let shown = if message.is_empty() { err } else { message };
                        panel.messages.push(UiMessage::new(UiMessageKind::Error, shown));
                    }
                }
                panel.scroll_handle.scroll_to_bottom();
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn submit_browser_assistant(
        &mut self,
        prompt: String,
        rewrite_selection: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.check_browser_provider_ready(cx) {
            return;
        }
        let budget = self.browser_char_budget();
        if utf16_units(&prompt) > budget {
            if let Some(panel) = self.ai_assistant.as_mut() {
                panel.browser_pending = Some(BrowserPendingSend {
                    prompt,
                    budget,
                    prefix_ok: false,
                    selection_fits: false,
                    selection_over: false,
                });
            }
            cx.notify();
            return;
        }
        let room = document_room(&prompt, budget);
        if rewrite_selection {
            let Some(target) = with_format!(self, ai_replacement_target(self)) else {
                self.push_ai_error("本文の1段落内で、置き換える文字を選択してください。".into(), cx);
                return;
            };
            if utf16_units(&target.before) > room {
                self.push_ai_error("選択範囲が長すぎます。範囲を狭めてください。".into(), cx);
                return;
            }
            self.begin_browser_turn(prompt, target.before.clone(), false, true, Some(target), None, budget, window, cx);
            return;
        }
        let use_doc_tools = self.has_document && self.kind() != ibis_formats::Kind::Pdf;
        if use_doc_tools {
            let draft = self.assistant_turn();
            self.begin_browser_turn(prompt, String::new(), false, false, None, Some(draft), budget, window, cx);
            return;
        }
        let document = self.browser_extract(BrowserScope::Document, room);
        if document.overflow {
            let selection = self.browser_extract(BrowserScope::Selection, room);
            let pending = BrowserPendingSend {
                prompt,
                budget,
                prefix_ok: room >= 32,
                selection_fits: !selection.overflow && !selection.text.is_empty(),
                selection_over: selection.overflow,
            };
            if let Some(panel) = self.ai_assistant.as_mut() {
                panel.browser_pending = Some(pending);
            }
            cx.notify();
            return;
        }
        self.begin_browser_turn(prompt, document.text, false, false, None, None, budget, window, cx);
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn confirm_browser_prefix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.ai_assistant.as_ref().and_then(|panel| panel.browser_pending.clone()) else { return };
        if !pending.prefix_ok {
            return;
        }
        let room = document_room(&pending.prompt, pending.budget);
        let document = self.browser_extract(BrowserScope::Document, room);
        self.begin_browser_turn(pending.prompt, document.text, document.overflow, false, None, None, pending.budget, window, cx);
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn confirm_browser_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.ai_assistant.as_ref().and_then(|panel| panel.browser_pending.clone()) else { return };
        let room = document_room(&pending.prompt, pending.budget);
        let selection = self.browser_extract(BrowserScope::Selection, room);
        if selection.overflow || selection.text.is_empty() {
            if let Some(panel) = self.ai_assistant.as_mut()
                && let Some(stored) = panel.browser_pending.as_mut()
            {
                stored.selection_fits = false;
                stored.selection_over = selection.overflow;
            }
            cx.notify();
            return;
        }
        self.begin_browser_turn(pending.prompt, selection.text, false, true, None, None, pending.budget, window, cx);
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn restore_browser_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.ai_assistant.as_mut().and_then(|panel| panel.browser_pending.take()).map(|pending| pending.prompt) else {
            return;
        };
        if let Some(panel) = self.ai_assistant.as_ref() {
            panel.prompt_input.update(cx, |input, cx| input.set_value(prompt, window, cx));
        }
        cx.notify();
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn begin_browser_turn(
        &mut self,
        prompt: String,
        document: String,
        truncated: bool,
        selection: bool,
        replacement: Option<AiReplacementTarget>,
        mut draft: Option<AssistantTurn>,
        budget: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_local_llm = self.ai_assistant_is_local_llm();
        let dlp_mode = crate::ai_dlp::content_dlp_mode();
        let doc_kind = self.ai_doc_kind();
        let attachments = self
            .ai_assistant
            .as_mut()
            .map(|panel| std::mem::take(&mut panel.pending_attachments))
            .unwrap_or_default();
        let attachment_ctx_raw = Self::format_attachments_prompt_context(&attachments);
        let (attachment_ctx, _) = crate::ai_dlp::mask_tool_result_for_ai(&attachment_ctx_raw, is_local_llm, dlp_mode);
        let prompt_with_attachments = format!("{prompt}{attachment_ctx}");
        let rewrite_selection = replacement.is_some();
        let use_doc_tools = draft.is_some();
        let tools = if rewrite_selection {
            Vec::new()
        } else if use_doc_tools {
            let mut doc_tools = document_tool_definitions(doc_kind);
            doc_tools.extend(crate::ai_tools::launcher_tool_definitions());
            doc_tools
        } else {
            crate::ai_tools::launcher_tool_definitions()
        };
        let web_mode = if rewrite_selection {
            sorane_github::assistant_harness::DocumentMode::RewriteSelection
        } else if !self.has_document {
            sorane_github::assistant_harness::DocumentMode::LauncherOnly
        } else {
            match doc_kind {
                AiDocKind::Xlsx => sorane_github::assistant_harness::DocumentMode::Spreadsheet,
                AiDocKind::Pptx => sorane_github::assistant_harness::DocumentMode::Presentation,
                AiDocKind::Docx => sorane_github::assistant_harness::DocumentMode::Document,
            }
        };
        let mut tool_groups = if tools.is_empty() {
            Vec::new()
        } else {
            vec![
                "vault_and_samples".to_string(),
                "help_guides".to_string(),
                "electronic_filing".to_string(),
            ]
        };
        if use_doc_tools {
            match doc_kind {
                AiDocKind::Xlsx => {
                    tool_groups.push("xlsx_edit".to_string());
                    tool_groups.push("vc_sd_jwt".to_string());
                }
                AiDocKind::Pptx => tool_groups.push("pptx_edit".to_string()),
                AiDocKind::Docx => {
                    tool_groups.push("docx_edit".to_string());
                    tool_groups.push("lawtext_and_egov".to_string());
                }
            }
        }
        let harness_ctx = self.build_assistant_harness_context(
            sorane_github::assistant_harness::SurfaceKind::Web,
            web_mode,
            !tools.is_empty(),
            tool_groups,
        );
        let mut web_system_prompt = sorane_github::assistant_harness::build_system_prompt(&harness_ctx);
        if !rewrite_selection
            && let Some(skill) = self.ai_assistant.as_mut().and_then(|panel| panel.selected_skill.take())
        {
            append_assistant_skill_context(&skill, &mut web_system_prompt);
        }
        let system_units = utf16_units(&web_system_prompt);
        let fit_budget = budget.saturating_sub(system_units);
        let overview_context = if use_doc_tools {
            let overview_raw = self.ai_overview_json(doc_kind);
            let (masked, _) = crate::ai_dlp::mask_tool_result_for_ai(&overview_raw, is_local_llm, dlp_mode);
            Some(masked)
        } else {
            None
        };

        let plain_outbound = if rewrite_selection || (!use_doc_tools && self.has_document) {
            let (doc_masked, _) = crate::ai_dlp::mask_tool_result_for_ai(&document, is_local_llm, dlp_mode);
            let latest = wrap_browser_user(&prompt_with_attachments, &doc_masked, truncated);
            let prior = if rewrite_selection {
                Vec::new()
            } else {
                self.ai_assistant.as_ref().map(|panel| panel.history.clone()).unwrap_or_default()
            };
            let Ok(mut msgs) = fit_browser_messages(&prior, latest, fit_budget.max(utf16_units(&prompt_with_attachments))) else {
                self.push_ai_error(explain_ai_error("too_long"), cx);
                return;
            };
            msgs.insert(0, ChatMessage::system(web_system_prompt.clone()));
            Some(msgs)
        } else {
            None
        };

        let note = if truncated {
            "\n\n（文書の先頭から、上限に収まる範囲を送りました）"
        } else if selection && !rewrite_selection {
            "\n\n（選択範囲を送りました）"
        } else {
            ""
        };
        let shown = format!("{prompt}{note}");
        let cfg = AiConfig::load();
        {
            let log_host = cfg
                .base_url
                .trim()
                .strip_prefix("https://")
                .or_else(|| cfg.base_url.trim().strip_prefix("http://"))
                .and_then(|rest| rest.split('/').next())
                .filter(|h| !h.is_empty())
                .unwrap_or("docs.sorane.dev")
                .to_string();
            let log_range = if rewrite_selection || selection {
                "selection"
            } else if self.has_document {
                "document"
            } else {
                "instruction"
            };
            crate::ai::send_log::record(&crate::ai::send_log::Entry {
                host: log_host,
                characters: prompt_with_attachments.chars().count() + document.chars().count(),
                range: log_range.to_string(),
            });
        }
        let (run_id, history_start, mut outbound, checkpoint) = {
            let Some(panel) = self.ai_assistant.as_mut() else { return };
            panel.browser_pending = None;
            panel.run_id = panel.run_id.wrapping_add(1);
            panel.streaming = true;
            panel.streaming_text.clear();
            let mut user_msg = UiMessage::new(UiMessageKind::User, shown);
            user_msg.attachments = attachments;
            panel.messages.push(user_msg);
            panel.scroll_handle.scroll_to_bottom();

            if let Some(outbound) = plain_outbound {
                let start = panel.history.len();
                if !rewrite_selection {
                    panel.history.push(ChatMessage::user(prompt_with_attachments));
                }
                (panel.run_id, start, outbound, None)
            } else {
                if panel.history.first().is_some_and(|m| m.role == "system") {
                    panel.history[0] = ChatMessage::system(web_system_prompt);
                } else {
                    panel.history.insert(0, ChatMessage::system(web_system_prompt));
                }
                let history_start = panel.history.len();
                panel.assistant_history_start = draft.as_ref().map(|_| history_start);
                panel.history.push(ChatMessage::user(prompt_with_attachments));
                let mut messages: Vec<ChatMessage> = if let Some(checkpoint) = &panel.history_checkpoint {
                    let start = checkpoint.end.min(panel.history.len()).max(1);
                    panel.history[..1].iter().chain(&panel.history[start..]).cloned().collect()
                } else {
                    panel.history.clone()
                };
                if let Some(overview) = overview_context
                    && let Some(last) = messages.last_mut()
                    && last.role == "user"
                    && let Some(content) = &last.content
                {
                    last.content = Some(format!("{content}\n\n[Document Context]\n{overview}"));
                }
                (panel.run_id, history_start, messages, panel.history_checkpoint.clone())
            }
        };
        if outbound.iter().last().and_then(|m| m.content.as_deref()).map_or(0, utf16_units) + system_units > budget {
            if let Some(panel) = self.ai_assistant.as_mut() {
                panel.streaming = false;
                if let Some(start) = panel.assistant_history_start.take() {
                    panel.history.truncate(start);
                }
            }
            self.push_ai_error(explain_ai_error("too_long"), cx);
            return;
        }
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            use crate::ai_history as history;
            let byte_budget = budget.saturating_mul(3).max(16_384);
            if !rewrite_selection && outbound.first().is_some_and(|m| m.role == "system") {
                let mut summary = checkpoint.as_ref().map(|cp| cp.summary.as_str());
                let available = byte_budget.saturating_sub(summary.map_or(0, str::len) + history::SUMMARY_OVERHEAD);
                let total_units = |msgs: &[ChatMessage]| -> usize {
                    msgs.iter().map(|m| utf16_units(m.content.as_deref().unwrap_or(""))).sum()
                };
                let mut new_summary = None;
                if history::bytes(&outbound) > available || total_units(&outbound) > budget || outbound.len() > 64 {
                    history::shrink_tool_outputs(&mut outbound, available);
                    if history::bytes(&outbound) > available || total_units(&outbound) > budget || outbound.len() > 64 {
                        let essential = outbound.first().map_or(0, ChatMessage::context_bytes)
                            + outbound.last().map_or(0, ChatMessage::context_bytes);
                        let reserved = essential + history::summary_budget(byte_budget) + history::SUMMARY_OVERHEAD;
                        let end = history::boundary(&outbound, byte_budget.saturating_sub(reserved));
                        if end > 1 && reserved <= byte_budget {
                            new_summary = history::summarize(
                                &cfg,
                                &outbound[1..end],
                                summary.unwrap_or_default().to_owned(),
                                byte_budget,
                                || this.read_with(cx, |editor, _| {
                                    editor.ai_assistant.as_ref().is_some_and(|p| p.streaming && p.run_id == run_id)
                                }).unwrap_or(false),
                            ).await;
                            if let Some(text) = &new_summary {
                                let absolute_end = checkpoint.as_ref().map_or(1, |item| item.end) + end - 1;
                                let _ = this.update(cx, |editor, cx| {
                                    if let Some(panel) = editor.ai_assistant.as_mut()
                                        && panel.streaming && panel.run_id == run_id
                                    {
                                        panel.history_checkpoint = Some(history::Checkpoint {
                                            end: absolute_end,
                                            summary: text.clone(),
                                        });
                                        panel.messages.push(UiMessage::new(UiMessageKind::Tool, crate::i18n::text("ai.history-compacted")));
                                        cx.notify();
                                    }
                                });
                                outbound.drain(1..end);
                            }
                        }
                    }
                }
                summary = new_summary.as_deref().or(summary);
                history::add_summary(&mut outbound, summary);
                // Hard guard: drop oldest prior whole turns if UTF-16 or message count still exceeds Worker caps.
                while outbound.len() > 2 && (total_units(&outbound) > budget || outbound.len() > 72) {
                    let next_user = outbound[2..outbound.len() - 1]
                        .iter()
                        .position(|m| m.role == "user")
                        .map(|idx| idx + 2)
                        .unwrap_or(outbound.len() - 1);
                    outbound.drain(1..next_user);
                }
            }

            let current_turn_idx = outbound.len().saturating_sub(1);
            let mut turn_commands: Vec<Command> = Vec::new();
            let mut edit_labels: Vec<String> = Vec::new();
            let mut tool_calls = 0usize;
            const MAX_TOOL_ROUNDS: usize = 16;
            for round in 0..=MAX_TOOL_ROUNDS {
                if round > 0 && !rewrite_selection {
                    history::shrink_tool_outputs(&mut outbound, byte_budget);
                    let mut current_idx = current_turn_idx;
                    while current_idx > 1
                        && (outbound.iter().map(|m| utf16_units(m.content.as_deref().unwrap_or(""))).sum::<usize>() > budget
                            || outbound.len() > 88)
                    {
                        let next_user = outbound[2..current_idx]
                            .iter()
                            .position(|m| m.role == "user")
                            .map(|idx| idx + 2)
                            .unwrap_or(current_idx);
                        let removed = next_user - 1;
                        outbound.drain(1..next_user);
                        current_idx = current_idx.saturating_sub(removed);
                    }
                }
                let outcome = stream_chat_completion(&cfg, &outbound, tools.clone(), |delta| {
                    let delta_owned = delta.to_string();
                    let _ = this.update(cx, |editor, cx| {
                        if let Some(panel) = editor.ai_assistant.as_mut()
                            && panel.streaming
                            && panel.run_id == run_id
                        {
                            panel.streaming_text.push_str(&delta_owned);
                            panel.scroll_handle.scroll_to_bottom();
                            cx.notify();
                        }
                    });
                })
                .await;
                let outcome = outcome.and_then(|out| {
                    match out.finish_reason.as_deref() {
                        Some("length") => return Err("応答が出力上限に達しました。依頼を分けてもう一度お試しください。".into()),
                        Some("content_filter") => return Err("モデルのフィルターにより応答が中断されました。".into()),
                        Some("stop") => {}
                        Some("tool_calls") if !out.tool_calls.is_empty() => {}
                        None if out.received_done => {}
                        _ => {
                            return Err(if !turn_commands.is_empty() {
                                "AIの応答が途中で終了したため、変更案を破棄しました。".into()
                            } else {
                                "応答が途中で終了しました。もう一度お試しください。".into()
                            });
                        }
                    }
                    if !out.tool_calls.is_empty() {
                        tool_calls = tool_calls.saturating_add(out.tool_calls.len());
                        if round == MAX_TOOL_ROUNDS || tool_calls > 64 {
                            return Err(crate::i18n::text("ai.tool-round-limit").to_string());
                        }
                    }
                    Ok(out)
                });
                match outcome {
                    Err(err) => {
                        let message = explain_ai_error(&err);
                        let _ = this.update(cx, |editor, cx| {
                            let Some(panel) = editor.ai_assistant.as_mut() else { return };
                            if panel.run_id != run_id {
                                return;
                            }
                            panel.streaming = false;
                            if let Some(start) = panel.assistant_history_start.take() {
                                panel.history.truncate(start);
                            }
                            if !panel.streaming_text.is_empty() && turn_commands.is_empty() {
                                let text = std::mem::take(&mut panel.streaming_text);
                                panel.messages.push(UiMessage::new(UiMessageKind::Assistant, text));
                            } else {
                                panel.streaming_text.clear();
                            }
                            let shown = if message.is_empty() { err } else { message };
                            if !shown.is_empty() {
                                panel.messages.push(UiMessage::new(UiMessageKind::Error, shown));
                            }
                            panel.scroll_handle.scroll_to_bottom();
                            cx.notify();
                        });
                        return;
                    }
                    Ok(out) => {
                        if !out.tool_calls.is_empty() {
                            let assistant_msg = out.assistant_message();
                            outbound.push(assistant_msg.clone());
                            let active = this.update(cx, |editor, cx| {
                                let Some(panel) = editor.ai_assistant.as_mut() else { return false };
                                if !panel.streaming || panel.run_id != run_id {
                                    return false;
                                }
                                panel.streaming_text.clear();
                                if !out.content.is_empty() {
                                    panel.messages.push(UiMessage::new(UiMessageKind::Assistant, out.content.clone()));
                                }
                                if !rewrite_selection {
                                    panel.history.push(assistant_msg.clone());
                                }
                                cx.notify();
                                true
                            }).unwrap_or(false);
                            if !active { return; }
                            for call in &out.tool_calls {
                                if crate::ai_tools::is_launcher_tool(&call.function.name) || draft.is_none() {
                                    let Ok(Some((result, pending))) = this.update_in(cx, |editor, window, cx| {
                                        if !editor.ai_assistant.as_ref().is_some_and(|panel| panel.streaming && panel.run_id == run_id) {
                                            return None;
                                        }
                                        let mut pending = None;
                                        let result = editor.execute_launcher_tool(call, window, cx, &mut pending);
                                        Some((result, pending))
                                    }) else { return };
                                    let (result_json, label) = match pending {
                                        Some(open) => open.result().await,
                                        None => result,
                                    };
                                    let (masked_result, _) = crate::ai_dlp::mask_tool_result_for_ai(&result_json, is_local_llm, dlp_mode);
                                    let active = this.update(cx, |editor, cx| {
                                        let Some(panel) = editor.ai_assistant.as_mut() else { return false };
                                        if !panel.streaming || panel.run_id != run_id {
                                            return false;
                                        }
                                        let mut msg = UiMessage::new(UiMessageKind::Tool, label);
                                        msg.cards = launcher_tool_cards(&call.function.name, &call.function.arguments);
                                        panel.messages.push(msg);
                                        let tool_msg = ChatMessage::tool_result(&call.id, masked_result);
                                        if !rewrite_selection {
                                            panel.history.push(tool_msg.clone());
                                        }
                                        outbound.push(tool_msg);
                                        panel.scroll_handle.scroll_to_bottom();
                                        cx.notify();
                                        true
                                    }).unwrap_or(false);
                                    if !active { return; }
                                } else if matches!(call.function.name.as_str(), "search_egov_law" | "fetch_egov_law") {
                                    let still_active = this.read_with(cx, |editor, _| {
                                        editor.ai_assistant.as_ref().is_some_and(|panel| panel.streaming && panel.run_id == run_id)
                                    }).unwrap_or(false);
                                    if !still_active { return; }
                                    let (result_json, log_text, new_baseline) = if call.function.name == "search_egov_law" {
                                        match serde_json::from_str::<crate::ai_tools::SearchEgovLawArgs>(&call.function.arguments) {
                                            Ok(args) => match crate::egov_law_client::search_egov_law_async(args).await {
                                                Ok(val) => (val.to_string(), "✓ 法令を検索".to_string(), None),
                                                Err(err) => (json!({ "error": err }).to_string(), format!("✗ 法令検索: {err}"), None),
                                            },
                                            Err(err) => (json!({ "error": format!("invalid arguments: {err}") }).to_string(), format!("✗ search_egov_law: {err}"), None),
                                        }
                                    } else {
                                        match serde_json::from_str::<FetchEgovLawArgs>(&call.function.arguments) {
                                            Ok(a) => match crate::egov_law_client::fetch_egov_law_xml_async(
                                                a.law_title.as_deref(),
                                                a.law_num.as_deref(),
                                                a.law_revision_id.as_deref().or(a.law_id.as_deref()),
                                            ).await {
                                                Ok(law) => match ibis_lawtext::parse_law_xml(&law.xml) {
                                                    Ok(doc) => {
                                                        let lt = ibis_lawtext::to_lawtext(&doc);
                                                        let set_baseline = a.set_as_baseline.unwrap_or(true);
                                                        let baseline = set_baseline.then(|| (format!("{}.xml", doc.law_title), law.xml));
                                                        (
                                                            json!({
                                                                "law_id": law.law_id,
                                                                "law_revision_id": law.revision,
                                                                "source_url": law.source_url,
                                                                "law_title": if doc.law_title.is_empty() { law.title } else { doc.law_title },
                                                                "law_num": doc.law_num,
                                                                "set_as_baseline": set_baseline,
                                                                "lawtext": lt,
                                                            }).to_string(),
                                                            format!("✓ fetch_egov_law ({})", law.revision),
                                                            baseline,
                                                        )
                                                    }
                                                    Err(e) => (json!({ "error": e.to_string() }).to_string(), format!("✗ fetch_egov_law parse: {e}"), None),
                                                },
                                                Err(e) => (json!({ "error": e }).to_string(), format!("✗ fetch_egov_law: {e}"), None),
                                            },
                                            Err(e) => (json!({ "error": format!("invalid arguments: {e}") }).to_string(), format!("✗ fetch_egov_law: {e}"), None),
                                        }
                                    };
                                    let (masked_result, _) = crate::ai_dlp::mask_tool_result_for_ai(&result_json, is_local_llm, dlp_mode);
                                    let active = this.update(cx, |editor, cx| {
                                        let Some(panel) = editor.ai_assistant.as_mut() else { return false };
                                        if !panel.streaming || panel.run_id != run_id {
                                            return false;
                                        }
                                        if let Some(baseline) = new_baseline {
                                            panel.pending_old_lawtext = Some(baseline);
                                        }
                                        let tool_msg = ChatMessage::tool_result(&call.id, masked_result);
                                        outbound.push(tool_msg.clone());
                                        panel.history.push(tool_msg);
                                        panel.messages.push(UiMessage::new(UiMessageKind::Tool, log_text));
                                        panel.scroll_handle.scroll_to_bottom();
                                        cx.notify();
                                        true
                                    }).unwrap_or(false);
                                    if !active { return; }
                                } else {
                                    let turn = draft.as_mut().expect("document tool calls have a draft");
                                    let active = this.update(cx, |editor, cx| {
                                        if !editor.ai_assistant.as_ref().is_some_and(|panel| panel.streaming && panel.run_id == run_id) {
                                            return false;
                                        }
                                        let (result_json, commands, log_text) =
                                            editor.stage_assistant_tool(doc_kind, call, turn, &turn_commands, cx);
                                        if !commands.is_empty() {
                                            edit_labels.push(log_text.clone());
                                            turn_commands.extend(commands);
                                        }
                                        let (masked_result, _) = crate::ai_dlp::mask_tool_result_for_ai(&result_json, is_local_llm, dlp_mode);
                                        let tool_msg = ChatMessage::tool_result(&call.id, masked_result);
                                        outbound.push(tool_msg.clone());
                                        if let Some(panel) = editor.ai_assistant.as_mut() {
                                            panel.history.push(tool_msg);
                                            panel.messages.push(UiMessage::new(UiMessageKind::Tool, log_text));
                                            panel.scroll_handle.scroll_to_bottom();
                                        }
                                        cx.notify();
                                        true
                                    }).unwrap_or(false);
                                    if !active { return; }
                                }
                            }
                            continue;
                        }
                        let _ = this.update(cx, |editor, cx| {
                            let Some(panel) = editor.ai_assistant.as_mut() else { return };
                            if !panel.streaming || panel.run_id != run_id {
                                return;
                            }
                            panel.streaming = false;
                            panel.assistant_history_start = None;
                            panel.streaming_text.clear();
                            let empty = out.content.is_empty();
                            if !rewrite_selection {
                                panel.history.push(out.assistant_message());
                            }
                            let pending_review = draft.as_ref().is_some_and(|turn| AssistantReview::has_changes(turn, &turn_commands));
                            if !empty || !pending_review {
                                let text = if empty {
                                    "応答に文章がありませんでした。".to_string()
                                } else {
                                    out.content
                                };
                                let mut message = UiMessage::new(UiMessageKind::Assistant, text);
                                message.replacement = replacement.filter(|target| {
                                    !empty && !message.text.trim().is_empty() && target.before != message.text
                                });
                                panel.messages.push(message);
                            }
                            if let Some(turn) = draft.take() {
                                if AssistantReview::has_changes(&turn, &turn_commands) {
                                    if let Some(panel) = editor.ai_assistant.as_mut() {
                                        panel.assistant_review = AssistantReview::build(
                                            turn,
                                            std::mem::take(&mut turn_commands),
                                            &edit_labels,
                                            history_start,
                                            false,
                                        );
                                    }
                                } else {
                                    editor.finish_assistant_navigation(&turn, cx);
                                }
                            }
                            if let Some(panel) = editor.ai_assistant.as_mut() {
                                panel.scroll_handle.scroll_to_bottom();
                            }
                            cx.notify();
                        });
                        return;
                    }
                }
            }
        })
        .detach();
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn set_ai_replacement_preview(&mut self, index: usize, visible: bool, cx: &mut Context<Self>) {
        if let Some(message) = self.ai_assistant.as_mut().and_then(|panel| panel.messages.get_mut(index)) {
            message.preview_replacement = visible;
            cx.notify();
        }
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn apply_browser_replacement(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(message) = self.ai_assistant.as_ref().and_then(|panel| panel.messages.get(index)) else { return };
        let Some(target) = message.replacement.clone().filter(|_| message.preview_replacement) else { return };
        let text = message.text.clone();
        let applied = with_format!(self, apply_ai_replacement(self, &target, &text, cx));
        if let Some(message) = self.ai_assistant.as_mut().and_then(|panel| panel.messages.get_mut(index)) {
            message.replacement = None;
            message.preview_replacement = false;
        }
        if applied {
            self.focus_handle.focus(window, cx);
            self.set_status("選択範囲を置き換えました。".into(), cx);
        } else {
            self.push_ai_error("文書または選択範囲が変わったか、編集できない状態です。範囲を選び直して書き換え案を作ってください。".into(), cx);
        }
        cx.notify();
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn browser_extract(&self, scope: BrowserScope, limit: usize) -> TextBudget {
        let mut out = TextBudget::new(limit);
        if !self.has_document {
            return out;
        }
        match (scope, self.ai_doc_kind()) {
            (BrowserScope::Selection, AiDocKind::Docx) => {
                if let Some(text) = with_format!(self, ai_selection_plain_text(self)) {
                    out.push_str(&text);
                }
            }
            (BrowserScope::Selection, AiDocKind::Pptx) => {
                for shape in self.selected_shapes() {
                    push_shape_body(shape, &mut out);
                }
            }
            (BrowserScope::Selection, AiDocKind::Xlsx) => {
                let range = with_format!(self, ai_sheet_selection(self, self.current_slide));
                if let Some(range) = range {
                    self.push_sheet_text(Some(range), &mut out);
                }
            }
            (BrowserScope::Document, AiDocKind::Docx) => {
                if let Some(flow) = self.presentation().flow.as_ref() {
                    push_flow_blocks(&flow.body, 0, &mut out);
                }
            }
            (BrowserScope::Document, AiDocKind::Pptx) => self.push_slide_text(&mut out),
            (BrowserScope::Document, AiDocKind::Xlsx) => self.push_sheet_text(None, &mut out),
        }
        out
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn push_slide_text(&self, out: &mut TextBudget) {
        let current = self.current_slide;
        let presentation = self.presentation();
        let mut ordered: Vec<(usize, &ibis_doc_model::model::Slide)> =
            presentation.slides.iter().enumerate().map(|(index, slide)| (index + 1, slide)).collect();
        ordered.sort_by_key(|(index, slide)| (slide.id != current, *index));
        for (index, slide) in ordered {
            if out.overflow {
                return;
            }
            out.push_str(&format!("スライド {index}\n"));
            for shape in &slide.shapes {
                push_shape_body(shape, out);
            }
            let notes = slide.notes.trim();
            if !notes.is_empty() {
                out.push_str("ノート\n");
                out.push_str(notes);
                out.push_char('\n');
            }
        }
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn push_sheet_text(&self, only: Option<ibis_doc_model::sheet::CellRange>, out: &mut TextBudget) {
        let current = self.current_slide;
        let presentation = self.presentation();
        let mut ordered: Vec<(usize, &ibis_doc_model::model::Slide)> =
            presentation.slides.iter().enumerate().map(|(index, slide)| (index + 1, slide)).collect();
        if only.is_some() {
            ordered.retain(|(_, slide)| slide.id == current);
        } else {
            ordered.sort_by_key(|(index, slide)| (slide.id != current, *index));
        }
        for (index, slide) in ordered {
            if out.overflow {
                return;
            }
            let Some(sheet) = sheet_of_slide(slide) else { continue };
            let name = slide.name.clone().unwrap_or_else(|| format!("Sheet {index}"));
            out.push_str(&name);
            out.push_char('\n');
            for cell in sheet.cells_in_rows(0, u32::MAX) {
                if out.overflow {
                    return;
                }
                if let Some(range) = only
                    && (cell.row < range.first_row
                        || cell.row > range.last_row
                        || cell.column < range.first_column
                        || cell.column > range.last_column)
                {
                    continue;
                }
                if cell.text.trim().is_empty() {
                    continue;
                }
                out.push_str(&ibis_doc_model::sheet::cell_name(cell.column, cell.row));
                out.push_char('\t');
                out.push_str(&cell.text);
                out.push_char('\n');
            }
        }
    }
}
