// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl BaseEditor {
    pub(crate) fn pick_chat_attachments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.ai_assistant.as_ref() else { return };
        if panel.streaming {
            return;
        }
        let panel_id = panel.prompt_input.entity_id();
        #[cfg(not(target_family = "wasm"))]
        {
            let picked = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                filters: Vec::new(),
                multiple: true,
                prompt: Some("チャットに添付するファイルを選択".into()),
            });
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(paths))) = picked.await else { return };
                if paths.is_empty() {
                    return;
                }
                let _ = this.update(cx, |editor, cx| {
                    let Some(panel) = editor.ai_assistant.as_mut() else { return };
                    if panel.prompt_input.entity_id() != panel_id || panel.streaming {
                        return;
                    }
                    for path in paths {
                        let name = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("file")
                            .to_string();
                        if !panel.pending_attachments.iter().any(|a| a.path.as_ref() == Some(&path)) {
                            panel.pending_attachments.push(ChatAttachment {
                                name,
                                path: Some(path),
                            });
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        #[cfg(target_family = "wasm")]
        {
            cx.spawn_in(window, async move |this, cx| {
                let Ok(picked) = crate::web::pick_files("").await else { return };
                if picked.is_empty() {
                    return;
                }
                let _ = this.update(cx, |editor, cx| {
                    let Some(panel) = editor.ai_assistant.as_mut() else { return };
                    if panel.prompt_input.entity_id() != panel_id || panel.streaming {
                        return;
                    }
                    for (name, data) in picked {
                        let dup = panel.pending_attachments.iter().any(|a| {
                            a.name == name && a.bytes.as_ref().map(Vec::len) == Some(data.len())
                        });
                        if !dup {
                            panel.pending_attachments.push(ChatAttachment {
                                name,
                                bytes: Some(data),
                                url: None,
                            });
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(super) fn format_attachments_prompt_context(attachments: &[ChatAttachment]) -> String {
        if attachments.is_empty() {
            return String::new();
        }
        let mut out = String::from("\n\n[添付ファイル]");
        for att in attachments {
            #[cfg(not(target_family = "wasm"))]
            {
                if let Some(path) = &att.path {
                    out.push_str(&format!("\n- {} ({})", att.name, path.display()));
                } else {
                    out.push_str(&format!("\n- {}", att.name));
                }
            }
            #[cfg(target_family = "wasm")]
            {
                out.push_str(&format!("\n- {}", att.name));
                if let Some(bytes) = &att.bytes {
                    let ext = att
                        .name
                        .rsplit_once('.')
                        .map(|(_, e)| e.to_ascii_lowercase())
                        .unwrap_or_default();
                    if matches!(
                        ext.as_str(),
                        "md" | "markdown" | "txt" | "csv" | "tsv" | "json" | "jsonl" | "ndjson" | "xml" | "lawtext" | "yaml" | "yml"
                    ) && bytes.len() <= 32 * 1024
                        && let Ok(text) = std::str::from_utf8(bytes)
                    {
                        out.push_str(&format!("\n```{ext}\n{text}\n```"));
                    } else if bytes.len() <= 8 * 1024 * 1024
                        && matches!(
                            ext.as_str(),
                            "docx" | "doc" | "jtd" | "odt" | "rtf" | "xlsx" | "xls" | "ods" | "pptx" | "ppt" | "odp"
                        )
                        && let Ok(opened) = ibis_formats::open(bytes.clone())
                    {
                        let mut excerpt = TextBudget::new(8_000);
                        if let Some(flow) = opened.presentation.flow.as_ref() {
                            push_flow_blocks(&flow.body, 0, &mut excerpt);
                        } else if opened.presentation.workbook.is_some() {
                            for slide in &opened.presentation.slides {
                                if let Some(sheet) = ibis_doc_model::sheet_calc::sheet_of_slide(slide) {
                                    for cell in sheet.cells.iter().take(200) {
                                        if !cell.text.is_empty() {
                                            excerpt.push_str(&cell.text);
                                            excerpt.push_str("\t");
                                        }
                                    }
                                    excerpt.push_str("\n");
                                }
                            }
                        } else {
                            for slide in &opened.presentation.slides {
                                for shape in &slide.shapes {
                                    push_shape_body(shape, &mut excerpt);
                                }
                            }
                        }
                        if !excerpt.text.trim().is_empty() {
                            out.push_str(&format!("\n```text\n{}\n```", excerpt.text.trim()));
                        }
                    }
                }
            }
        }
        out
    }

    pub(super) fn sanitize_note_filename(title: &str) -> String {
        let mut clean: String = title
            .trim()
            .chars()
            .map(|c| match c {
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
                c if c.is_control() => '_',
                _ => c,
            })
            .collect();
        while clean.contains("__") {
            clean = clean.replace("__", "_");
        }
        let clean = clean.trim_matches(|c| c == '_' || c == '.' || c == ' ');
        let base = if clean.is_empty() { "note" } else { clean };
        let truncated: String = base.chars().take(64).collect();
        if truncated.to_ascii_lowercase().ends_with(".md")
            || truncated.to_ascii_lowercase().ends_with(".markdown")
        {
            truncated
        } else {
            format!("{truncated}.md")
        }
    }

    pub(super) fn launcher_document_list(&self) -> serde_json::Value {
        let locale = Self::current_help_locale();
        let mut vault_files = Vec::new();
        let gallery = Self::assistant_gallery_samples();
        let mut samples = Vec::new();
        let mut seen_sample_keys = BTreeSet::new();
        if let Some(cfg) = crate::start_view::start_view_config() {
            vault_files.extend(cfg.items.into_iter().filter(|item| !crate::start_view::is_sample_item_url(&item.url)).map(|item| {
                json!({
                    "title": item.title,
                    "name": item.name,
                    "subtitle": item.subtitle,
                    "link": crate::assistant_document_links::web_href(&item.url),
                    "url": item.url,
                    "badge": item.badge,
                })
            }));
        }
        #[cfg(target_family = "wasm")]
        for entry in gallery {
            seen_sample_keys.insert(entry.location.clone());
            samples.push(json!({
                "title": entry.title,
                "name": entry.name,
                "subtitle": entry.subtitle,
                "link": crate::assistant_document_links::web_href(&entry.location),
                "url": entry.location,
                "badge": entry.badge,
                "openable_here": true,
            }));
        }
        for builtin in sorane_github::assistant_harness::builtin_help_sample_entries(locale) {
            if seen_sample_keys.insert(builtin.location.clone()) {
                samples.push(json!({
                    "title": builtin.title,
                    "name": builtin.name,
                    "subtitle": builtin.subtitle,
                    "link": format!("./{}", builtin.location),
                    "path": builtin.location,
                    "badge": builtin.badge,
                    "openable_here": true,
                }));
            }
        }
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        if let Some(pane) = &self.folder_pane {
            for rel in pane.folder.files().iter().take(60) {
                vault_files.push(json!({ "path": rel, "name": rel, "link": crate::assistant_document_links::folder_href(rel) }));
            }
        }
        #[cfg(not(target_family = "wasm"))]
        let web_gallery: Vec<_> = gallery.into_iter()
            .filter(|entry| !seen_sample_keys.contains(&entry.location))
            .map(|entry| {
                json!({
                    "title": entry.title,
                    "name": entry.name,
                    "subtitle": entry.subtitle,
                    "url": format!("https://docs.sorane.dev{}", entry.location),
                    "badge": entry.badge,
                    "openable_here": false,
                })
            })
            .collect();
        #[cfg(target_family = "wasm")]
        let out = json!({ "vault_files": vault_files, "samples": samples });
        #[cfg(not(target_family = "wasm"))]
        let out = json!({
            "vault_files": vault_files,
            "samples": samples,
            "web_gallery_samples": web_gallery,
        });
        out
    }

    pub(super) fn execute_launcher_tool(
        &mut self,
        call: &ToolCall,
        window: &mut Window,
        cx: &mut Context<Self>,
        #[cfg(target_family = "wasm")] pending_open: &mut Option<PendingWebOpen>,
    ) -> (String, String) {
        let name = call.function.name.as_str();
        let args = call.function.arguments.as_str();
        match name {
            "list_vault_and_samples" => (
                self.launcher_document_list().to_string(),
                "✓ list_vault_and_samples".to_string(),
            ),
            "search_vault" => {
                let Ok(parsed) = serde_json::from_str::<crate::ai_tools::SearchVaultArgs>(args) else {
                    return (json!({ "error": "invalid_arguments" }).to_string(), "✗ search_vault".to_string());
                };
                let limit = parsed.limit.unwrap_or(15).clamp(1, 50);
                let q = parsed.query.trim().to_lowercase();
                let mut hits = Vec::new();
                #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
                if let Some(pane) = &self.folder_pane {
                    for hit in pane.folder.search_content(&parsed.query, limit) {
                        hits.push(json!({
                            "link": crate::assistant_document_links::folder_href(&hit.path),
                            "path": hit.path,
                            "line": hit.line,
                            "excerpt": hit.excerpt,
                        }));
                    }
                }
                if let Some(cfg) = crate::start_view::start_view_config() {
                    for item in cfg.items {
                        if hits.len() >= limit {
                            break;
                        }
                        if item.title.to_lowercase().contains(&q)
                            || item.name.to_lowercase().contains(&q)
                            || item.subtitle.to_lowercase().contains(&q)
                        {
                            hits.push(json!({
                                "title": item.title,
                                "name": item.name,
                                "subtitle": item.subtitle,
                                "link": crate::assistant_document_links::web_href(&item.url),
                                "url": item.url,
                            }));
                        }
                    }
                }
                let count = hits.len();
                (json!({ "query": parsed.query, "hits": hits }).to_string(), format!("✓ search_vault ({count}件)"))
            }
            "open_document" => {
                let Ok(parsed) = serde_json::from_str::<crate::ai_tools::OpenDocumentArgs>(args) else {
                    return (json!({ "error": "invalid_arguments" }).to_string(), "✗ open_document".to_string());
                };
                let locale = Self::current_help_locale();
                let requested = parsed
                    .path
                    .as_deref()
                    .into_iter()
                    .chain(parsed.name.as_deref())
                    .map(str::trim)
                    .find(|value| !value.is_empty())
                    .unwrap_or("");
                if !requested.is_empty() {
                    let normalized_help = sorane_github::assistant_harness::normalize_help_path(requested);
                    if sorane_github::help_file(locale, &normalized_help).is_some() {
                        self.open_builtin_help(&normalized_help, window, cx);
                        return (
                            json!({ "opened": true, "path": normalized_help, "builtin_help": true }).to_string(),
                            format!("✓ open_document ({normalized_help})"),
                        );
                    }
                    let needle_lower = requested.to_lowercase();
                    if let Some(sample) = sorane_github::assistant_harness::builtin_help_sample_entries(locale)
                        .into_iter()
                        .find(|s| {
                            s.name.eq_ignore_ascii_case(requested)
                                || s.location.eq_ignore_ascii_case(requested)
                                || s.title.to_lowercase().contains(&needle_lower)
                        })
                    {
                        let loc = sample.location.clone();
                        self.open_builtin_help(&loc, window, cx);
                        return (
                            json!({ "opened": true, "path": loc, "title": sample.title, "builtin_sample": true }).to_string(),
                            format!("✓ open_document ({})", sample.title),
                        );
                    }
                }
                #[cfg(target_family = "wasm")]
                {
                    let gallery = Self::assistant_gallery_samples();
                    let url = parsed.url.as_deref().map(str::trim).filter(|url| !url.is_empty());
                    let sample = sorane_github::assistant_harness::find_web_gallery_sample(
                        &gallery, url.unwrap_or(requested),
                    );
                    let target = sample.map(|sample| (sample.location.clone(), sample.name.clone()))
                        .or_else(|| {
                            let url = url.filter(|url| url.starts_with('/') && !url.starts_with("//"))?;
                            let name = parsed.name.clone()
                                .unwrap_or_else(|| url.rsplit('/').next().unwrap_or(url).to_string());
                            Some((url.to_string(), name))
                        });
                    if let Some((url, name)) = target {
                        *pending_open = Some(PendingWebOpen::start(url, name, None, cx));
                        return (String::new(), String::new());
                    }
                    let needle = requested.to_lowercase();
                    if !needle.is_empty()
                        && let Some(cfg) = crate::start_view::start_view_config()
                    {
                        let matched = cfg
                            .items
                            .iter()
                            .find(|item| {
                                item.name.eq_ignore_ascii_case(&needle)
                                    || item.title.eq_ignore_ascii_case(&needle)
                            })
                            .or_else(|| {
                                cfg.items.iter().find(|item| {
                                    item.name.to_lowercase().contains(&needle)
                                        || item.title.to_lowercase().contains(&needle)
                                        || item.subtitle.to_lowercase().contains(&needle)
                                        || item.badge.as_deref().is_some_and(|b| b.to_lowercase().contains(&needle))
                                })
                            });
                        if let Some(item) = matched {
                            *pending_open = Some(PendingWebOpen::start(item.url.clone(), item.name.clone(), Some(item.title.clone()), cx));
                            return (String::new(), String::new());
                        }
                    }
                    let target = parsed.url.as_deref().filter(|url| !url.trim().is_empty()).unwrap_or(requested);
                    (
                        json!({ "error": "document_not_found", "requested": target, "retry_with": "list_vault_and_samples" }).to_string(),
                        format!("✗ open_document (見つかりません: {target})"),
                    )
                }
                #[cfg(not(target_family = "wasm"))]
                {
                    let needle = requested;
                    if needle.is_empty() {
                        return (json!({ "error": "missing_path" }).to_string(), "✗ open_document".to_string());
                    }
                    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
                    if let Some(pane) = &self.folder_pane
                        && let Ok(resolved) = pane.folder.resolve_file_path(needle)
                    {
                        let label = resolved.file_name().and_then(|n| n.to_str()).unwrap_or(needle).to_string();
                        self.open_path_in_new_tab_or_raise(resolved, cx);
                        return (json!({ "opened": true, "path": needle }).to_string(), format!("✓ open_document ({label})"));
                    }
                    let direct = std::path::PathBuf::from(needle);
                    if direct.is_file() {
                        self.open_path_in_new_tab_or_raise(direct, cx);
                        return (json!({ "opened": true, "path": needle }).to_string(), format!("✓ open_document ({needle})"));
                    }
                    (json!({ "error": "document_not_found" }).to_string(), "✗ open_document (見つかりません)".to_string())
                }
            }
            "create_note" => {
                let Ok(parsed) = serde_json::from_str::<crate::ai_tools::CreateNoteArgs>(args) else {
                    return (json!({ "error": "invalid_arguments" }).to_string(), "✗ create_note".to_string());
                };
                let filename = Self::sanitize_note_filename(&parsed.title);
                let body = match parsed.content.as_deref().map(str::trim) {
                    Some(c) if !c.is_empty() => {
                        if c.starts_with('#') {
                            format!("{c}\n")
                        } else {
                            format!("# {}\n\n{c}\n", parsed.title.trim())
                        }
                    }
                    _ => format!("# {}\n\n", parsed.title.trim()),
                };
                #[cfg(target_family = "wasm")]
                {
                    let bytes = body.as_bytes().to_vec();
                    crate::web::silent_vault_save(&filename, &bytes);
                    self.open_web_bytes(filename.clone(), bytes, false, window, cx);
                    return (
                        json!({ "created": true, "filename": filename, "title": parsed.title }).to_string(),
                        format!("✓ create_note ({filename})"),
                    );
                }
                #[cfg(not(target_family = "wasm"))]
                {
                    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
                    if let Some(pane) = &self.folder_pane {
                        let target = pane.folder.root().join(&filename);
                        if std::fs::write(&target, body.as_bytes()).is_ok() {
                            self.open_path_or_raise(target, window, cx);
                            return (
                                json!({ "created": true, "filename": filename, "title": parsed.title }).to_string(),
                                format!("✓ create_note ({filename})"),
                            );
                        }
                    }
                    match crate::read_file::open_markdown_bytes(body.into_bytes(), None, false) {
                        Ok(opened) => {
                            Self::open_prepared_assistant_markdown(
                                parsed.title.clone(),
                                opened,
                                crate::ai_tools::OpenDocumentTarget::Tab,
                                cx,
                            );
                            (
                                json!({ "created": true, "filename": filename, "title": parsed.title }).to_string(),
                                format!("✓ create_note ({filename})"),
                            )
                        }
                        Err(err) => (json!({ "error": err }).to_string(), format!("✗ create_note: {err}")),
                    }
                }
            }
            "start_electronic_filing" => {
                let parsed = serde_json::from_str::<crate::ai_tools::StartElectronicFilingArgs>(args).ok();
                let query = parsed.as_ref().and_then(|p| p.query.as_deref());
                (
                    json!({
                        "mode": "prepare_document",
                        "query": query,
                        "guide": "help/electronic-filing.md",
                        "note": "申請書ファイルを開き、フォーム入力支援や提出前チェックを行ってください。"
                    })
                    .to_string(),
                    "✓ start_electronic_filing".to_string(),
                )
            }
            "search_sorane_help" => {
                let Ok(parsed) = serde_json::from_str::<crate::ai_tools::SearchSoraneHelpArgs>(args) else {
                    return (json!({ "error": "invalid_arguments" }).to_string(), "✗ search_sorane_help".to_string());
                };
                let locale = Self::current_help_locale();
                let limit = parsed.limit.unwrap_or(8).clamp(1, 20);
                let hits = sorane_github::assistant_harness::search_help_guides(locale, &parsed.query, limit);
                let count = hits.len();
                (
                    json!({ "query": parsed.query, "locale": locale.as_str(), "hits": hits }).to_string(),
                    format!("✓ search_sorane_help ({count}件)"),
                )
            }
            "read_sorane_help" => {
                let Ok(parsed) = serde_json::from_str::<crate::ai_tools::ReadSoraneHelpArgs>(args) else {
                    return (json!({ "error": "invalid_arguments" }).to_string(), "✗ read_sorane_help".to_string());
                };
                let locale = Self::current_help_locale();
                if let Some(content) = sorane_github::assistant_harness::read_help_guide(locale, &parsed.path) {
                    (
                        json!({ "path": parsed.path, "locale": locale.as_str(), "content": content }).to_string(),
                        format!("✓ read_sorane_help ({})", parsed.path),
                    )
                } else {
                    let available: Vec<_> = sorane_github::assistant_harness::list_help_guides(locale)
                        .into_iter()
                        .map(|g| g.path)
                        .collect();
                    (
                        json!({ "error": "guide_not_found", "path": parsed.path, "available_guides": available }).to_string(),
                        format!("✗ read_sorane_help ({})", parsed.path),
                    )
                }
            }
            "list_sorane_skills" => {
                let skills = self.available_assistant_skills();
                let count = skills.len();
                (
                    json!({ "skills": skills }).to_string(),
                    format!("✓ list_sorane_skills ({count}件)"),
                )
            }
            _ => (json!({ "error": "unknown_tool" }).to_string(), format!("✗ {name}")),
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(crate) fn open_selected_analysis_source(
        &mut self, path: std::path::PathBuf, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if crate::structured_view::has_row_schema(&path) {
            self.open_structured_data(path, None, window, cx);
            return;
        }
        match std::fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() && metadata.len() <= ibis_doc_service::DESKTOP_TEXT_DATASET_LIMIT => {}
            _ => {
                self.set_status(crate::i18n::text("editor.analysis.input-unavailable").to_string(), cx);
                return;
            }
        }
        let kind = ibis_formats::Kind::Workbook;
        let opened = match ibis_formats::blank_file(kind).and_then(ibis_formats::open) {
            Ok(opened) => opened,
            Err(error) => {
                self.set_status(error.to_string(), cx);
                return;
            }
        };
        self.show_new(opened, crate::file_actions::next_new_file_name(kind), window, cx);
        self.set_file_path(None);
        self.open_ai_assistant_panel(window, cx);
        let file_id = self.file_id;
        if let Some(panel) = self.ai_assistant.as_mut() {
            panel.analysis_sources = Some((file_id, vec![path.clone()]));
            panel.json_lines_fields = None;
            panel.json_lines_preview = None;
        }
        let baseline = self.document.presentation().clone();
        let Some(sheet) = baseline.workbook.as_ref().and_then(|book| book.sheets.first()) else { return };
        let json_lines = path.extension().is_some_and(|ext| {
            ext.eq_ignore_ascii_case("jsonl") || ext.eq_ignore_ascii_case("ndjson")
        });
        let args = serde_json::json!({
            "destination_sheet": sheet.name,
            "anchor": "A1",
            "sql": "SELECT count(*) AS records FROM input",
            "datasets": [{"source":"1","alias":"input"}],
        });
        let destination_sheet = sheet.name.clone();
        self.set_status(crate::i18n::text(if json_lines { "editor.jsonl.preview-loading" } else { "editor.analysis.loading" }).to_string(), cx);
        let source = path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let prepared = cx.background_executor().spawn(async move {
                if json_lines {
                    ibis_doc_service::prepare_selected_json_lines_preview(path, destination_sheet)
                        .map(|(prepared, cursor)| (prepared, Some(cursor)))
                } else {
                    ibis_doc_service::prepare_selected_datasets_export(&[path], args)
                        .map(|prepared| (prepared, None))
                }
            }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.file_id != file_id || this.document.presentation() != &baseline
                    || (json_lines && this.selected_json_lines_source() != Some(&source)) {
                    return;
                }
                let context = this.assistant_turn().tool_context();
                let result = prepared.and_then(|(prepared, cursor)| {
                    if cursor.as_ref().is_some_and(|cursor| cursor.position().lines == 0) {
                        return Ok((Vec::new(), cursor));
                    }
                    let mut draft = ibis_doc_model::Document::new(baseline);
                    prepared.stage(&mut draft, context).map(|(_, commands)| (commands, cursor))
                });
                match result {
                    Ok((commands, cursor)) => {
                        if !commands.is_empty() {
                            this.execute(commands, cx);
                        }
                        let status = if let Some(cursor) = cursor {
                            let position = cursor.position();
                            if let Some(panel) = this.ai_assistant.as_mut() {
                                let jump_line = cx.new(|cx| InputState::new(window, cx)
                                    .placeholder(crate::i18n::text("editor.jsonl.jump-line").to_string()));
                                panel.json_lines_preview = Some(JsonLinesPreview {
                                    cursor: Some(cursor), page: None, jump_line, busy: false,
                                });
                            }
                            crate::i18n::format(
                                if position.at_end() { "editor.jsonl.preview-exact" } else { "editor.jsonl.preview-estimated" },
                                &[("lines", &position.lines.to_string()), ("total", &position.estimated_lines().to_string())],
                            ).to_string()
                        } else {
                            crate::i18n::text("editor.analysis.ready").to_string()
                        };
                        this.set_status(status, cx);
                    }
                    Err(error) => this.set_status(error.message, cx),
                }
            });
        }).detach();
        cx.notify();
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(super) fn selected_json_lines_source(&self) -> Option<&std::path::PathBuf> {
        let (file_id, paths) = self.ai_assistant.as_ref()?.analysis_sources.as_ref()?;
        let [path] = paths.as_slice() else { return None };
        (*file_id == self.file_id && path.extension().is_some_and(|ext|
            ext.eq_ignore_ascii_case("jsonl") || ext.eq_ignore_ascii_case("ndjson")
        )).then_some(path)
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(super) fn read_json_lines_page(&mut self, jump: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.selected_json_lines_source().cloned() else { return };
        let file_id = self.file_id;
        let Some(preview) = self.ai_assistant.as_mut().and_then(|panel| panel.json_lines_preview.as_mut()) else { return };
        let line = if jump {
            let value = preview.jump_line.read(cx).value();
            let Some(line) = value.trim().parse::<usize>().ok().filter(|&line| line > 0) else {
                self.set_status(crate::i18n::text("editor.jsonl.invalid-jump").to_string(), cx);
                return;
            };
            Some(line)
        } else {
            None
        };
        let Some(cursor) = preview.cursor.take() else { return };
        if line.is_none() && cursor.position().at_end() {
            preview.cursor = Some(cursor);
            return;
        }
        preview.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let selected_path = source.clone();
            let result = cx.background_executor().spawn(async move {
                if let Some(line) = line {
                    cursor.jump_to(&selected_path, line)
                } else {
                    cursor.next_page(&selected_path)
                }
            }).await;
            let _ = this.update(cx, |this, cx| {
                if this.file_id != file_id || this.selected_json_lines_source() != Some(&source) {
                    return;
                }
                let Some(preview) = this.ai_assistant.as_mut().and_then(|panel| panel.json_lines_preview.as_mut())
                    .filter(|preview| preview.busy) else { return };
                preview.busy = false;
                match result {
                    Ok((page, cursor)) => {
                        preview.page = Some(page);
                        preview.cursor = Some(cursor);
                        cx.notify();
                    }
                    Err(error) => {
                        preview.page = None;
                        this.set_status(crate::i18n::format(
                            "editor.jsonl.preview-reopen", &[("error", &error)],
                        ).to_string(), cx);
                    }
                }
            });
        }).detach();
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(super) fn json_lines_preview_controls(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use gpui_kit::component::Disableable as _;
        self.selected_json_lines_source()?;
        let preview = self.ai_assistant.as_ref()?.json_lines_preview.as_ref()?;
        let text = crate::i18n::text;
        let mut body = v_flex().gap_1();
        if let Some(page) = &preview.page {
            let rows = page.rows.iter().map(|row| {
                let line = row.iter().zip(&page.columns).filter_map(|(value, column)| {
                    let value = match value {
                        CellValue::Empty => return None,
                        CellValue::Text(text) => {
                            let mut chars = text.chars();
                            let mut value: String = chars.by_ref().take(160).collect();
                            if chars.next().is_some() { value.push('…'); }
                            value.replace(['\r', '\n'], " ")
                        }
                        CellValue::Number(value) => value.to_string(),
                        CellValue::Bool(value) => value.to_string(),
                        CellValue::Error(error) => format!("{error:?}"),
                    };
                    Some(format!("{}: {value}", column.name))
                }).collect::<Vec<_>>().join("  ·  ");
                div().text_xs().py_1().child(line)
            });
            body = body.child(div().id("jsonl-preview-page").max_h(px(220.0)).overflow_y_scroll().children(rows));
        }
        if let Some(cursor) = &preview.cursor {
            let position = cursor.position();
            if let Some(page) = &preview.page {
                let first = position.lines.saturating_sub(page.rows.len()) + 1;
                let total = cursor.total_lines();
                let key = if page.rows.is_empty() {
                    "editor.jsonl.jump-past-end"
                } else if total.is_some() {
                    "editor.jsonl.page-exact"
                } else {
                    "editor.jsonl.page-estimated"
                };
                let summary = crate::i18n::format(key,
                    &[("first", &first.to_string()), ("last", &position.lines.to_string()),
                        ("total", &total.unwrap_or_else(|| position.estimated_lines()).to_string())]);
                body = body.child(div().text_xs().child(summary));
            }
            body = body.child(h_flex().gap_1()
                .child(div().flex_1().min_w_0().child(Input::new(&preview.jump_line).small()))
                .child(Button::new("jsonl-jump").outline().xsmall().label(text("editor.jsonl.jump"))
                    .on_click(cx.listener(|this, _, window, cx| this.read_json_lines_page(true, window, cx)))));
            if !position.at_end() {
                body = body.child(Button::new("jsonl-next-page").outline().xsmall()
                    .label(text("editor.jsonl.next-page"))
                    .on_click(cx.listener(|this, _, window, cx| this.read_json_lines_page(false, window, cx))));
            }
        }
        if preview.busy {
            body = body.child(Button::new("jsonl-next-page-loading").outline().xsmall()
                .label(text("editor.jsonl.preview-loading")).disabled(true));
        }
        Some(body.into_any_element())
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(super) fn load_json_lines_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected_json_lines_source().cloned() else { return };
        let file_id = self.file_id;
        if !std::fs::metadata(&path).is_ok_and(|metadata| {
            metadata.is_file() && metadata.len() <= ibis_doc_service::Limits::default().max_file_size
        }) {
            self.set_status(crate::i18n::text("editor.analysis.input-unavailable").to_string(), cx);
            return;
        }
        self.set_status(crate::i18n::text("editor.jsonl.scanning").to_string(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let source = path.clone();
            let result = cx.background_executor().spawn(async move {
                ibis_doc_model::query::json_lines_fields(&source)
            }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.file_id != file_id || this.selected_json_lines_source() != Some(&path) {
                    return;
                }
                match result {
                    Ok(catalog) => {
                        let filter = cx.new(|cx| InputState::new(window, cx)
                            .placeholder(crate::i18n::text("editor.jsonl.filter").to_string()));
                        let subscription = cx.observe(&filter, |_, _, cx| cx.notify());
                        let line_field = |key, window: &mut Window, cx: &mut Context<Self>| {
                            cx.new(|cx| InputState::new(window, cx)
                                .placeholder(crate::i18n::text(key).to_string()))
                        };
                        let first_line = line_field("editor.jsonl.first-line", window, cx);
                        let last_line = line_field("editor.jsonl.last-line", window, cx);
                        if let Some(panel) = this.ai_assistant.as_mut() {
                            panel.json_lines_fields = Some(JsonLinesFieldPicker {
                                source: path, catalog, selected: Vec::new(), filter,
                                first_line, last_line, errors_only: false,
                                _filter_subscription: subscription,
                            });
                        }
                        this.set_status(crate::i18n::text("editor.jsonl.fields").to_string(), cx);
                    }
                    Err(error) => this.set_status(error, cx),
                }
            });
        }).detach();
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(super) fn export_json_lines_fields(&mut self, limit: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected_json_lines_source().cloned() else { return };
        let Some(picker) = self.ai_assistant.as_ref().and_then(|panel| panel.json_lines_fields.as_ref())
            .filter(|picker| picker.source == path && !picker.selected.is_empty()) else { return };
        let parse_line = |field: &Entity<InputState>| {
            let value = field.read(cx).value();
            let value = value.trim();
            if value.is_empty() {
                Ok(None)
            } else {
                value.parse::<u32>().ok().filter(|&line| line > 0).map(Some).ok_or(())
            }
        };
        let (Ok(first), Ok(last)) = (parse_line(&picker.first_line), parse_line(&picker.last_line))
        else {
            self.set_status(crate::i18n::text("editor.jsonl.invalid-range").to_string(), cx);
            return;
        };
        let first = first.unwrap_or(1);
        if last.is_some_and(|last| last < first) {
            self.set_status(crate::i18n::text("editor.jsonl.invalid-range").to_string(), cx);
            return;
        }
        let paths = picker.selected.clone();
        let errors_only = picker.errors_only;
        let file_id = self.file_id;
        self.commit_edit(window, cx);
        let presentation = self.document.presentation();
        let Some(book) = presentation.workbook.as_ref() else { return };
        let name = (1..).map(|n| format!("JSONL {n}")).find(|name|
            ibis_doc_model::sheet_ops::valid_sheet_name(presentation, name, None)).unwrap();
        let index = book.sheets.len();
        let slide = self.document.ids().new_slide_id();
        let add = Command::Sheet(SheetCommand::AddSheet {
            index, name: name.clone(), sheet: slide,
            shape: self.document.ids().new_shape_id(),
        });
        // Reserving IDs updates the presentation counters. Capture the baseline afterward.
        let baseline = self.document.presentation().clone();
        let args = json!({
            "destination_sheet": name,
            "anchor": "A1",
            "sql": ibis_doc_service::JSON_LINES_RANGE_SQL,
            "params": [json!(first), json!(last), json!(u8::from(errors_only)), json!(limit)],
            "datasets": [{"source":"1","alias":"input","paths":paths}],
        });
        self.set_status(crate::i18n::text("editor.jsonl.extracting").to_string(), cx);
        let source = path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move {
                ibis_doc_service::prepare_selected_datasets_export(&[source], args)
            }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.file_id != file_id || this.selected_json_lines_source() != Some(&path) {
                    return;
                }
                if this.document.presentation() != &baseline {
                    this.set_status(crate::i18n::text("editor.jsonl.retry").to_string(), cx);
                    return;
                }
                let mut draft = Document::new(baseline);
                if let Err(error) = draft.execute(vec![add.clone()]) {
                    this.set_status(error.to_string(), cx);
                    return;
                }
                match result.and_then(|prepared| prepared.stage(&mut draft, this.assistant_turn().tool_context())) {
                    Ok((_, commands)) => {
                        let mut transaction = vec![add];
                        transaction.extend(commands);
                        this.execute(transaction, cx);
                        if this.presentation().slide(slide).is_some() {
                            this.select_slide(slide, window, cx);
                            this.set_status(crate::i18n::text("editor.jsonl.exported").to_string(), cx);
                        }
                    }
                    Err(error) => this.set_status(error.message, cx),
                }
            });
        }).detach();
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(super) fn json_lines_field_controls(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use gpui_kit::component::checkbox::Checkbox;
        use gpui_kit::component::Disableable as _;
        let source = self.selected_json_lines_source()?;
        let panel = self.ai_assistant.as_ref()?;
        let text = crate::i18n::text;
        let open = Button::new("jsonl-fields").outline().xsmall().label(text("editor.jsonl.fields"))
            .disabled(panel.streaming)
            .on_click(cx.listener(|this, _, window, cx| this.load_json_lines_fields(window, cx)));
        let controls = v_flex().gap_1().child(open);
        let Some(picker) = panel.json_lines_fields.as_ref().filter(|picker| &picker.source == source) else {
            return Some(controls.into_any_element());
        };
        let filter = picker.filter.read(cx).value().to_lowercase();
        let catalog = &picker.catalog;
        let counts = crate::i18n::format("editor.jsonl.counts", &[
            ("valid", &catalog.valid_records.to_string()),
            ("invalid", &catalog.invalid_records.to_string()),
        ]);
        let items = catalog.fields.iter().enumerate().filter(|(_, field)| field.path.to_lowercase().contains(&filter))
            .take(120).map(|(index, field)| {
                let path = field.path.clone();
                let chosen = picker.selected.contains(&path);
                let label = if chosen { format!("✓ {path}") } else { path.clone() };
                let caption = format!("{} · {} · {}", field.occurrences, field.types.join(" / "),
                    field.example.as_deref().unwrap_or("—"));
                v_flex().gap_1()
                    .child(Button::new(SharedString::from(format!("jsonl-field-{index}"))).ghost().xsmall().label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(picker) = this.ai_assistant.as_mut().and_then(|panel| panel.json_lines_fields.as_mut()) {
                                if let Some(index) = picker.selected.iter().position(|selected| selected == &path) {
                                    picker.selected.remove(index);
                                } else if picker.selected.len() < 254 {
                                    picker.selected.push(path.clone());
                                }
                            }
                            cx.notify();
                        })))
                    .child(div().text_xs().truncate().child(caption))
            });
        Some(controls
            .child(div().text_xs().child(counts))
            .when(catalog.truncated, |body| body.child(div().text_xs().child(text("editor.jsonl.truncated"))))
            .child(Input::new(&picker.filter).small())
            .child(div().id("jsonl-field-list").max_h(px(200.0)).overflow_y_scroll().children(items))
            .child(h_flex().gap_1()
                .child(v_flex().flex_1().min_w_0()
                    .child(div().text_xs().child(text("editor.jsonl.first-line")))
                    .child(Input::new(&picker.first_line).small()))
                .child(v_flex().flex_1().min_w_0()
                    .child(div().text_xs().child(text("editor.jsonl.last-line")))
                    .child(Input::new(&picker.last_line).small())))
            .child(Checkbox::new("jsonl-errors-only").label(text("editor.jsonl.errors-only"))
                .checked(picker.errors_only)
                .on_change(cx.listener(|this, checked, _, cx| {
                    if let Some(picker) = this.ai_assistant.as_mut().and_then(|panel| panel.json_lines_fields.as_mut()) {
                        picker.errors_only = *checked;
                        cx.notify();
                    }
                })))
            .child(h_flex().gap_1().flex_wrap().children([
                (25, "editor.jsonl.export-small"),
                (1000, "editor.jsonl.export"),
            ].map(|(limit, label)| {
                Button::new(SharedString::from(format!("jsonl-field-export-{limit}"))).outline().xsmall()
                    .label(text(label))
                    .disabled(picker.selected.is_empty() || panel.streaming)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.export_json_lines_fields(limit, window, cx);
                    }))
            })))
            .into_any_element())
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(super) fn pick_analysis_sources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.ai_assistant.as_ref() else { return };
        let panel_id = panel.prompt_input.entity_id();
        let file_id = self.file_id;
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            filters: vec![
                gpui_kit::PathFilter {
                    label: "データセット".into(),
                    extensions: ibis_doc_service::DATASET_EXTENSIONS.iter().map(|ext| ext.to_string()).collect(),
                },
                crate::open_filters::all_files_filter(),
            ],
            multiple: true,
            prompt: Some("分析する CSV・Parquet・Arrow IPC・JSON Lines・Avro・SQLite・Access・ESE・Outlook・ログファイルを選択".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            if paths.is_empty() { return; }
            let _ = this.update(cx, |editor, cx| {
                if editor.file_id == file_id
                    && let Some(panel) = editor.ai_assistant.as_mut()
                    && panel.prompt_input.entity_id() == panel_id && !panel.streaming
                {
                    panel.analysis_sources = Some((file_id, paths));
                    panel.json_lines_fields = None;
                    panel.json_lines_preview = None;
                    if let Some(review) = panel.assistant_review.as_mut() {
                        review.check_trial = None;
                    }
                    cx.notify();
                }
            });
        }).detach();
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(super) fn pick_trial_binding(
        &mut self, table: String, index: usize, window: &mut Window, cx: &mut Context<Self>,
    ) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_PICK: AtomicU64 = AtomicU64::new(1);

        let file_id = self.file_id;
        let Some(review) = self.ai_assistant.as_mut().and_then(|panel| panel.assistant_review.as_mut()) else { return };
        let request = NEXT_PICK.fetch_add(1, Ordering::Relaxed);
        review.check_binding_request = request;
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: false,
            filters: vec![
                gpui_kit::PathFilter {
                    label: "データセット".into(),
                    extensions: ibis_doc_service::DATASET_EXTENSIONS.iter().map(|ext| ext.to_string()).collect(),
                },
                crate::open_filters::all_files_filter(),
            ],
            prompt: Some("この入力に使うファイルを選択".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |editor, cx| {
                if editor.file_id == file_id
                    && let Some(review) = editor.ai_assistant.as_mut()
                        .and_then(|panel| panel.assistant_review.as_mut())
                        .filter(|review| review.check_binding_request == request)
                {
                    review.check_bindings.entry(table).or_default().insert(index, path);
                    review.check_trial = None;
                    cx.notify();
                }
            });
        }).detach();
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(super) fn trial_report_checks(&mut self, table: String, cx: &mut Context<Self>) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_TRIAL: AtomicU64 = AtomicU64::new(1);

        let file_id = self.file_id;
        let Some(panel) = self.ai_assistant.as_mut() else {
            return;
        };
        let Some(review) = panel.assistant_review.as_mut() else {
            return;
        };
        if review.turn.file_id != file_id
            || review
                .check_trial
                .as_ref()
                .is_some_and(|trial| trial.outcome.is_none())
        {
            return;
        }
        let selected = panel.analysis_sources.as_ref().filter(|(id, _)| *id == file_id)
            .map_or(&[][..], |(_, paths)| paths.as_slice());
        let Some(definition) = review
            .turn
            .draft
            .presentation()
            .workbook
            .as_ref()
            .and_then(|book| book.query_reports.get(&table))
        else {
            return;
        };
        let id = NEXT_TRIAL.fetch_add(1, Ordering::Relaxed);
        let paths = match report_trial_paths(definition, selected, review.check_bindings.get(&table)) {
            Ok(paths) => paths,
            Err(error) => {
                review.check_trial = Some(ReportCheckTrial {
                    id,
                    table,
                    files: String::new(),
                    refresh_files: None,
                    outcome: Some(Err(error)),
                });
                cx.notify();
                return;
            }
        };
        let files = paths
            .iter()
            .filter_map(|path| path.file_name())
            .map(|name| name.to_string_lossy())
            .collect::<Vec<_>>()
            .join("、");
        // Batch refresh binds by saved filename. Conflicting files for the same
        // saved name cannot be represented by that existing interface.
        let refresh_files = definition["sources"].as_array().and_then(|sources| {
            let mut bindings = std::collections::BTreeMap::new();
            for (source, path) in sources.iter().zip(&paths) {
                let name = source["file"].as_str()?;
                if bindings.get(name).is_some_and(|previous| previous != path) {
                    return None;
                }
                bindings.insert(name.to_owned(), path.clone());
            }
            Some(bindings)
        });
        review.check_trial = Some(ReportCheckTrial {
            id,
            table,
            files,
            refresh_files,
            outcome: None,
        });
        let definition = definition.clone();
        let task = cx.background_executor().spawn(async move {
            ibis_doc_service::trial_selected_report_checks(&paths, &definition)
                .map_err(|error| error.message)
        });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |editor, cx| {
                if editor.file_id == file_id
                    && let Some(trial) = editor
                        .ai_assistant
                        .as_mut()
                        .and_then(|panel| panel.assistant_review.as_mut())
                        .and_then(|review| review.check_trial.as_mut())
                        .filter(|trial| trial.id == id)
                {
                    trial.outcome = Some(outcome);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}
