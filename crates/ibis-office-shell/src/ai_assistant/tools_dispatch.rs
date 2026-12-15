// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl BaseEditor {
    pub(super) fn ai_overview_json(&self, kind: AiDocKind) -> String {
        match kind {
            AiDocKind::Xlsx => Self::ai_workbook_overview_json(
                self.presentation(), self.current_slide,
                with_format!(self, ai_sheet_selection(self, self.current_slide)),
            ),
            AiDocKind::Pptx => self.ai_presentation_overview_json(),
            AiDocKind::Docx => self.ai_document_overview_json(),
        }
    }

    pub(super) fn ai_workbook_overview_json(presentation: &Presentation, active_slide: SlideId, selection: Option<CellRange>) -> String {
        let Some(wb) = presentation.workbook.as_ref() else {
            return json!({ "error": "no active workbook" }).to_string();
        };
        let ov = workbook_overview(
            wb,
            active_slide,
            &|id| presentation.slide(id).and_then(sheet_of_slide).map(|v| &**v),
            selection,
        );
        json!({
            "active_sheet": ov.active_sheet,
            "selection": ov.selection,
            "sheets": ov.sheets.iter().map(|s| json!({
                "name": s.name,
                "active": s.active,
                "used_range": s.used_range,
                "cell_count": s.cell_count,
            })).collect::<Vec<_>>()
        })
        .to_string()
    }

    pub(super) fn ai_presentation_overview_json(&self) -> String {
        let p = self.presentation();
        let active_idx = p.slide_index(self.current_slide).map(|i| i + 1);
        let slides: Vec<_> = p
            .slides
            .iter()
            .enumerate()
            .map(|(i, slide)| {
                let title = slide
                    .shapes
                    .iter()
                    .find_map(shape_text)
                    .map(|t| t.lines().next().unwrap_or("").chars().take(60).collect::<String>());
                json!({
                    "index": i + 1,
                    "slide_id": slide.id.0,
                    "active": slide.id == self.current_slide,
                    "title": title,
                    "shape_count": slide.shapes.len(),
                    "has_notes": !slide.notes.trim().is_empty(),
                })
            })
            .collect();
        let selected_shape_id = self.selection.map(|id| id.0);
        let selected_shape_text = self
            .selection
            .and_then(|sid| p.slide(self.current_slide).and_then(|s| s.shape(sid)))
            .and_then(shape_text);
        json!({
            "slide_count": p.slides.len(),
            "active_slide": active_idx,
            "selected_shape_id": selected_shape_id,
            "selected_shape_text": selected_shape_text,
            "slides": slides,
        })
        .to_string()
    }

    pub(super) fn ai_document_overview_json(&self) -> String {
        let Some(flow) = self.presentation().flow.as_ref() else {
            return json!({ "error": "no active document" }).to_string();
        };
        let cursor = with_format!(self, ai_docx_cursor_paragraph(self));
        let paragraphs = flow.body.iter().filter_map(|block| match block {
            Block::Paragraph(paragraph) => Some(paragraph),
            Block::Table(_) => None,
        });
        let cursor_paragraph = paragraphs.clone().position(|paragraph| Some(paragraph.id) == cursor);
        json!({ "cursor_paragraph": cursor_paragraph }).to_string()
    }

    pub(super) fn resolve_ai_target_slide(turn: &AssistantTurn, args: &str) -> Result<SlideId, String> {
        let sheet_name = parse_sheet_arg(args)?;
        let Some(wb) = turn.draft.presentation().workbook.as_ref() else {
            return Err("no active workbook".to_string());
        };
        resolve_sheet_slide(wb, sheet_name.as_deref(), turn.active)
    }

    pub(super) fn resolve_pptx_slide_id(turn: &AssistantTurn, slide_index: Option<usize>) -> Result<SlideId, String> {
        let Some(idx) = slide_index else {
            return Ok(turn.active);
        };
        if idx == 0 {
            return Err("slide_index must be >= 1".to_string());
        }
        turn.draft.presentation()
            .slides
            .get(idx - 1)
            .map(|s| s.id)
            .ok_or_else(|| format!("slide {idx} not found"))
    }

    pub(super) fn assistant_turn(&self) -> AssistantTurn {
        let base = self.presentation().clone();
        let path = self.file_path();
        let mut draft = Document::new(base.clone());
        draft.set_file(path.as_ref().map(|path| path.to_string_lossy().into_owned()));
        AssistantTurn {
            base,
            draft,
            path,
            file_id: self.file_id,
            source: self.source.clone(),
            active: self.current_slide,
            selection: with_format!(self, ai_sheet_selection(self, self.current_slide)),
            comparison: with_format!(self, table_comparison_context(self)),
            navigate: false,
            private_chart_source: false,
            source_edit: None,
        }
    }

    /// Substitute a deterministic model tool call in a scenario. Apply through the normal sidebar.
    #[cfg(all(feature = "scenarios", any(target_os = "macos", target_os = "linux")))]
    pub fn stage_scenario_workbook_tool(
        &mut self, name: &str, arguments: serde_json::Value, window: &mut Window,
        cx: &mut Context<Self>,
    ) -> serde_json::Value {
        assert!(spreadsheet_tool_definitions().iter().any(|tool| tool.function.name == name));
        self.open_ai_assistant_panel(window, cx);
        let mut turn = self.assistant_turn();
        let call = ToolCall {
            id: name.into(), kind: "function".into(),
            function: crate::ai_client::ToolCallFunction {
                name: name.into(), arguments: arguments.to_string(),
            },
        };
        let (result, commands, label) =
            self.stage_assistant_tool(AiDocKind::Xlsx, &call, &mut turn, &[], cx);
        if matches!(name, "get_workbook_context" | "xlsx_preview_table_comparison") {
            assert!(commands.is_empty() && turn.draft.presentation() == &turn.base, "{result}");
        } else {
            assert!(!commands.is_empty() && turn.draft.presentation() != &turn.base, "{result}");
            let panel = self.ai_assistant.as_mut().unwrap();
            panel.assistant_review = AssistantReview::build(turn, commands, &[label], panel.history.len(), false);
            cx.notify();
        }
        serde_json::from_str(&result).unwrap_or_else(|_| json!(result))
    }

    pub(super) fn stage_assistant_tool(
        &mut self, kind: AiDocKind, call: &ToolCall, turn: &mut AssistantTurn, pending: &[Command],
        cx: &mut Context<Self>,
    ) -> (String, Vec<Command>, String) {
        let name = call.function.name.as_str();
        let args = call.function.arguments.as_str();
        if kind == AiDocKind::Xlsx && name == "xlsx_preview_table_comparison" {
            let result = match serde_json::from_str::<serde_json::Value>(args) {
                Ok(request) if self.file_id == turn.file_id && pending.is_empty()
                    && turn.comparison.as_ref().is_some_and(|snapshot| snapshot["context_id"] == request["context_id"]) =>
                    with_format!(self, preview_table_comparison(self, &request, cx)),
                Ok(_) => json!({"state":"stale","error":"Use the captured comparison in a turn with no pending workbook edits"}),
                Err(_) => json!({"error":"Invalid comparison preview arguments"}),
            };
            return (result.to_string(), Vec::new(), name.into());
        }
        let format = match kind {
            AiDocKind::Xlsx => ibis_formats::Kind::Workbook,
            AiDocKind::Docx => ibis_formats::Kind::Document,
            AiDocKind::Pptx => ibis_formats::Kind::Presentation,
        };
        if turn.source_edit.is_some() && !matches!(name, "read_editable_source" | "replace_source_text") {
            let error = "review the proposed source edit before using other document tools";
            return (json!({ "error": error }).to_string(), Vec::new(), format!("✗ {name}: {error}"));
        }
        if matches!(kind, AiDocKind::Docx | AiDocKind::Pptx)
            && matches!(name, "read_editable_source" | "replace_source_text")
        {
            if self.file_id != turn.file_id || self.file_path() != turn.path
                || self.presentation() != &turn.base || !pending.is_empty()
            {
                let error = "apply or discard the pending document edits before using its source";
                return (json!({ "error": error }).to_string(), Vec::new(), format!("✗ {name}: {error}"));
            }
            return match Self::stage_source_tool(name, args, turn, |kind| with_format!(self, ai_editable_source(self, kind))) {
                Ok(value) => (value.to_string(), Vec::new(), format!("✓ {name}")),
                Err(error) => (json!({ "error": error }).to_string(), Vec::new(), format!("✗ {name}: {error}")),
            };
        }
        if kind == AiDocKind::Docx && name == "open_markdown_document" {
            return match Self::prepare_assistant_markdown(args) {
                Ok((title, opened, target)) => {
                    Self::open_prepared_assistant_markdown(title.clone(), opened, target, cx);
                    (json!({"opened":true,"title":title,"target":target}).to_string(), Vec::new(), format!("✓ open_markdown_document ({title})"))
                }
                Err(error) => (json!({"error":error}).to_string(), Vec::new(), format!("✗ open_markdown_document: {error}")),
            };
        }
        let mut fallback = None;
        let law_baseline = self.ai_assistant.as_mut()
            .map_or(&mut fallback, |panel| &mut panel.pending_old_lawtext);
        let (mut result, commands, label) = Self::stage_document_tool(kind, format, call, turn, law_baseline);
        if kind == AiDocKind::Pptx && name == "pptx_get_slide_layout"
            && self.file_id == turn.file_id && self.presentation() == &turn.base
            && let Ok(mut report) = serde_json::from_str::<serde_json::Value>(&result)
            && let Some(index) = report["slide"].as_u64().and_then(|number| usize::try_from(number).ok())
            && let Some(slide) = index.checked_sub(1).and_then(|i| turn.draft.presentation().slides.get(i))
            && self.presentation().theme_fonts == turn.draft.presentation().theme_fonts
        {
            self.add_slide_text_fit(slide, &mut report);
            result = report.to_string();
        }
        (result, commands, label)
    }

    pub(super) fn add_slide_text_fit(&self, slide: &ibis_doc_model::Slide, report: &mut serde_json::Value) {
        const TEXT_BUDGET: usize = 32_768;
        const MAX_SHAPES: usize = 64;
        let text = self.resources.window_text_system();
        let simple_flow = slide.text_chains.is_empty() && slide.wrap_obstacles().is_empty();
        let mut checked = 0;
        let mut skipped = 0;
        let mut remaining = TEXT_BUDGET;
        let mut overflow = Vec::new();
        for shape in &slide.shapes {
            if slide.hidden_shapes.contains(&shape.id) {
                continue;
            }
            let Some(body) = shape.text_body().filter(|body| !body.is_empty()) else { continue };
            let cost = body.paragraphs.iter().map(|p| p.runs.iter().map(|r| r.text.len()).sum::<usize>() + 1).sum::<usize>();
            if !simple_flow || checked >= MAX_SHAPES || cost > remaining {
                skipped += 1;
                continue;
            }
            remaining -= cost;
            let Some((room, content)) = self.resources.measure_shape_text_fit(shape, &text) else {
                skipped += 1;
                continue;
            };
            checked += 1;
            if content[0] - room[0] > 0.25 || content[1] - room[1] > 0.25 {
                overflow.push(json!({
                    "shape_id": shape.id.0,
                    "available_width_pt": room[0], "available_height_pt": room[1],
                    "laid_out_width_pt": content[0], "laid_out_height_pt": content[1],
                }));
            }
        }
        report["text_fit_checked"] = json!(checked > 0);
        report["text_shapes_checked"] = json!(checked);
        report["text_shapes_skipped"] = json!(skipped);
        report["text_overflow"] = json!(overflow);
    }

    pub(super) fn execute_shared_read_tool(
        format: ibis_formats::Kind,
        call: &ToolCall,
        turn: &AssistantTurn,
    ) -> Option<(String, Vec<Command>, String)> {
        let name = call.function.name.as_str();
        match name {
            "delivery_validate_school_record" | "delivery_build_thread_card" => {
                let parsed: serde_json::Value = match serde_json::from_str(&call.function.arguments) {
                    Ok(v) => v,
                    Err(e) => {
                        return Some((
                            json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                            Vec::new(),
                            format!("✗ {name}: {e}"),
                        ));
                    }
                };
                let mut svc = ibis_doc_service::Service::new(&[], true, ibis_doc_service::Limits::default());
                let res = match svc.call(name, &parsed) {
                    Ok(val) => (val.to_string(), Vec::new(), format!("✓ {name}")),
                    Err(err) => (
                        json!({ "error": err.message }).to_string(),
                        Vec::new(),
                        format!("✗ {name}: {err}"),
                    ),
                };
                Some(res)
            }
            "spec_diagnose" => {
                let parsed: serde_json::Value = match serde_json::from_str(&call.function.arguments) {
                    Ok(v) => v,
                    Err(e) => {
                        return Some((
                            json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                            Vec::new(),
                            format!("✗ spec_diagnose: {e}"),
                        ));
                    }
                };
                let mode = parsed.get("mode").and_then(|v| v.as_str()).unwrap_or("all");
                let markdown = if let Some(md) = parsed.get("markdown").and_then(|v| v.as_str()) {
                    md.to_owned()
                } else if let Some((md, _, _)) = turn.source.as_ref().and_then(|s| s.original_markdown()) {
                    md.to_owned()
                } else if let Some(flow) = turn.draft.presentation().flow.as_ref() {
                    let mut budget = TextBudget::new(256_000);
                    push_flow_blocks(&flow.body, 0, &mut budget);
                    budget.text
                } else {
                    String::new()
                };
                let run_spec = matches!(mode, "all" | "spec");
                let run_standards = matches!(mode, "all" | "standards");
                let spec_report = run_spec.then(|| {
                    ibis_formats::markdown::diagnose_markdown_specification(&markdown, None, None)
                });
                let standards_report = run_standards.then(|| {
                    ibis_formats::markdown::standards::diagnose_standards_document(&markdown)
                });
                let total = spec_report.as_ref().map_or(0, |r| r.diagnostics.len())
                    + standards_report.as_ref().map_or(0, |r| r.diagnostics.len());
                Some((
                    json!({
                        "source": "<active_document>",
                        "mode": mode,
                        "total_diagnostics": total,
                        "spec": spec_report,
                        "standards": standards_report,
                    })
                    .to_string(),
                    Vec::new(),
                    format!("✓ spec_diagnose ({total} findings)"),
                ))
            }
            "a11y_lint_document" => {
                use ibis_formats::design_system_lint::{
                    lint_flow_document, lint_markdown_document, lint_presentation, lint_workbook,
                    resolve_design_system_theme,
                };
                let parsed: serde_json::Value = match serde_json::from_str(&call.function.arguments) {
                    Ok(v) => v,
                    Err(e) => {
                        return Some((
                            json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                            Vec::new(),
                            format!("✗ a11y_lint_document: {e}"),
                        ));
                    }
                };
                let ds_name = parsed
                    .get("design_system")
                    .and_then(|v| v.as_str())
                    .unwrap_or("dads");
                let inline_md = parsed
                    .get("markdown")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
                    .or_else(|| {
                        turn.source
                            .as_ref()
                            .and_then(|s| s.original_markdown())
                            .map(|(md, _, _)| md.to_owned())
                    });
                let outcome = if let Some(md) = inline_md {
                    lint_markdown_document(&md, None, None)
                        .map(|report| ("markdown", report))
                        .map_err(|e| format!("design-system lint failed: {e}"))
                } else {
                    resolve_design_system_theme(ds_name, None, None)
                        .map_err(|e| format!("design system '{ds_name}': {e}"))
                        .and_then(|theme| match format {
                            ibis_formats::Kind::Document => turn
                                .draft
                                .presentation()
                                .flow
                                .as_ref()
                                .map(|flow| ("docx", lint_flow_document(flow, &theme, ds_name)))
                                .ok_or_else(|| "document has no flow content".to_string()),
                            ibis_formats::Kind::Presentation => Ok((
                                "pptx",
                                lint_presentation(turn.draft.presentation(), Some(&theme), ds_name),
                            )),
                            ibis_formats::Kind::Workbook => Ok((
                                "xlsx",
                                lint_workbook(turn.draft.presentation(), Some(&theme), ds_name),
                            )),
                            _ => Err("unsupported format for accessibility lint".to_string()),
                        })
                };
                Some(match outcome {
                    Ok((fmt_label, report)) => {
                        let compliant = report.is_compliant();
                        (
                            json!({
                                "source": "<active_document>",
                                "format": fmt_label,
                                "compliant": compliant,
                                "report": report,
                            })
                            .to_string(),
                            Vec::new(),
                            format!("✓ a11y_lint_document ({fmt_label}, compliant={compliant})"),
                        )
                    }
                    Err(e) => (
                        json!({ "error": e }).to_string(),
                        Vec::new(),
                        format!("✗ a11y_lint_document: {e}"),
                    ),
                })
            }
            _ => None,
        }
    }

    pub(super) fn stage_document_tool(
        kind: AiDocKind, format: ibis_formats::Kind, call: &ToolCall, turn: &mut AssistantTurn,
        law_baseline: &mut Option<(String, String)>,
    ) -> (String, Vec<Command>, String) {
        let name = call.function.name.as_str();
        if ibis_doc_service::document_tools(format).any(|tool| tool.name == name) {
            return Self::stage_catalog_tool(format, call, turn);
        }
        if let Some(shared) = Self::execute_shared_read_tool(format, call, turn) {
            return shared;
        }
        let (result, command, label) = match kind {
            AiDocKind::Xlsx => Self::execute_xlsx_tool(call, turn),
            AiDocKind::Pptx => Self::execute_pptx_tool(call, turn),
            AiDocKind::Docx => Self::execute_law_tool(call, turn, law_baseline),
        };
        let commands: Vec<_> = command.into_iter().collect();
        if !commands.is_empty()
            && let Err(error) = turn.draft.execute(commands.clone())
        {
            return (json!({ "error": error.to_string() }).to_string(), Vec::new(), format!("✗ {name}: {error}"));
        }
        (result, commands, label)
    }

    pub(super) fn stage_catalog_tool(
        format: ibis_formats::Kind, call: &ToolCall, turn: &mut AssistantTurn,
    ) -> (String, Vec<Command>, String) {
        let name = call.function.name.as_str();
        let args = call.function.arguments.as_str();
        let result = (|| {
            let arguments = serde_json::from_str(args)
                .map_err(|error| ibis_doc_service::ToolError::invalid(error.to_string()))?;
            if name == "xlsx_insert_linked_chart" && !turn.private_chart_source {
                let source = match &turn.source {
                    Some(source) => source.with_private_chart_cache(),
                    None => {
                        let bytes = ibis_formats::blank_file(format).map_err(|e| ibis_doc_service::ToolError::invalid(e.to_string()))?;
                        ibis_formats::open(bytes).map_err(|e| ibis_doc_service::ToolError::invalid(e.to_string()))?.source
                    }
                };
                turn.source = Some(std::sync::Arc::new(source));
                turn.private_chart_source = true;
            }
            let context = turn.tool_context();
            ibis_doc_service::run_draft_tool(format, &mut turn.draft, context, name, arguments)
        })();
        match result {
            Ok((value, commands)) => {
                for command in &commands {
                    let inserted = match command {
                        Command::InsertSlide { slide, .. } => Some(slide.id),
                        Command::Sheet(SheetCommand::AddSheet { sheet, .. }) => Some(*sheet),
                        _ => None,
                    };
                    if let Some(slide) = inserted {
                        turn.active = slide;
                        turn.selection = None;
                        turn.navigate = true;
                    }
                }
                if turn.draft.presentation().slide(turn.active).is_none()
                    && let Some(slide) = turn.draft.presentation().slides.first()
                {
                    turn.active = slide.id;
                    turn.selection = None;
                    turn.navigate = true;
                }
                let label = if name == "xlsx_insert_linked_chart" {
                    let sheet = value["destination_sheet"].as_str().unwrap_or("");
                    let anchor = value["anchor"].as_str().unwrap_or("");
                    format!("グラフを追加（{sheet}!{anchor}）")
                } else if name == "xlsx_insert_pivot_table" {
                    let sheet = value["sheet"].as_str().unwrap_or("");
                    let range = value["range"].as_str().unwrap_or("");
                    format!("ピボットテーブルを追加（{sheet}!{range}）")
                } else if name == "xlsx_refresh_pivot_table" {
                    let pivot = value["pivot"].as_str().unwrap_or("");
                    format!("ピボットテーブルを更新（{pivot}）")
                } else {
                    match serde_json::from_str::<serde_json::Value>(args) {
                        Ok(args) => format!("{name} {}", tool_target_label(&args)),
                        Err(_) => name.to_string(),
                    }
                };
                (value.to_string(), commands, label)
            }
            Err(error) => (json!({ "error": error.message }).to_string(), Vec::new(), format!("✗ {name}: {error}")),
        }
    }

    pub(super) fn stage_source_tool(
        name: &str, arguments: &str, turn: &mut AssistantTurn,
        source: impl FnOnce(EditableSourceKind) -> Result<crate::ai_tools::EditableSource, String>,
    ) -> Result<serde_json::Value, String> {
        if name == "read_editable_source" {
            let args: ReadEditableSource = serde_json::from_str(arguments).map_err(|error| format!("invalid arguments: {error}"))?;
            let start = args.start_line.unwrap_or(1);
            let count = args.line_count.unwrap_or(100);
            if start == 0 || !(1..=200).contains(&count) {
                return Err("start_line must be at least 1 and line_count must be 1 to 200".into());
            }
            let current = source(args.kind)?;
            let text = match &turn.source_edit {
                Some(proposal) if proposal.kind == args.kind && proposal.target == current.target => &proposal.replacement,
                Some(_) => return Err("review the proposed edit before switching source targets".into()),
                None => &current.text,
            };
            let mut source = String::new();
            let mut lines = text.split_inclusive('\n').skip(start - 1).peekable();
            let mut next = start;
            while next - start < count {
                let Some(line) = lines.peek() else { break };
                if source.len() + line.len() > 32_768 {
                    if source.is_empty() {
                        return Err("this source line exceeds the 32 KiB read limit".into());
                    }
                    break;
                }
                source.push_str(lines.next().unwrap());
                next += 1;
            }
            let mut result = json!({
                "target": current.target, "start_line": start, "source": source,
                "next_line": lines.peek().map(|_| next),
            });
            if let Some(facts) = current.edinet_facts?.as_deref() {
                let concepts = ibis_formats::xbrl::edinet::statement_chart_concepts(facts, 65)
                    .map_err(|error| error.to_string())?;
                let truncated = concepts.len() > 64;
                let choices: Vec<_> = concepts.into_iter().take(64)
                    .filter(|(selector, _)| selector.len() <= 512)
                    .map(|(selector, label)| json!({
                        "chart_concept": selector,
                        "label": label.chars().take(100).collect::<String>(),
                    }))
                    .collect();
                result["chart_concepts"] = json!(choices);
                result["more_chart_concepts"] = json!(truncated);
            }
            return Ok(result);
        }
        let args: ReplaceSourceText = serde_json::from_str(arguments).map_err(|error| format!("invalid arguments: {error}"))?;
        let current = source(args.kind)?;
        if current.target != args.target {
            return Err("the source target changed; read it again".into());
        }
        let edinet_facts = current.edinet_facts?;
        let text = match &turn.source_edit {
            Some(proposal) if proposal.kind == args.kind && proposal.target == args.target => {
                if current.text != proposal.before || edinet_facts != proposal.edinet_facts {
                    return Err("the source or its facts changed; discard the proposal and read it again".into());
                }
                &proposal.replacement
            }
            Some(_) => return Err("review the proposed edit before switching source targets".into()),
            None => &current.text,
        };
        let replacement = replace_unique_source(text, &args.expected, &args.replacement)?;
        let changed = replacement != *text;
        turn.source_edit = if replacement == current.text {
            None
        } else {
            let preview = edinet_facts.as_deref().map(|facts| {
                if ibis_formats::xbrl::edinet::is_statement_markdown(&current.text, false)
                    && !ibis_formats::xbrl::edinet::is_statement_markdown(&replacement, false)
                {
                    return Err("keep x-ibis-format: edinet-statement in the report front matter".into());
                }
                ibis_formats::xbrl::edinet::render_statement_markdown(&replacement, facts)
                    .map(|report| SourcePreview {
                        summary: report.chart_summary,
                        slides: report.slides_markdown.into_bytes(),
                    })
                    .map_err(|error| error.to_string())
            }).transpose()?;
            Some(SourceEdit {
                kind: args.kind,
                target: current.target,
                before: current.text,
                replacement,
                edinet_facts,
                preview,
            })
        };
        Ok(json!({ "ok": true, "changed": changed, "staged": turn.source_edit.is_some() }))
    }

    pub(super) fn assistant_document_context(turn: &AssistantTurn) -> serde_json::Value {
        let presentation = turn.draft.presentation();
        json!({
            "kind": format!("{:?}", ibis_formats::Kind::of(presentation)),
            "active_index": presentation.slide_index(turn.active),
            "active_name": presentation.slide(turn.active).and_then(|slide| slide.name.as_ref()),
            "selection": turn.selection.as_ref().map(format_range),
            "table_comparison":turn.comparison,
        })
    }

    pub(super) fn prepare_assistant_markdown(args: &str) -> Result<(String, ibis_formats::Opened, crate::ai_tools::OpenDocumentTarget), String> {
        let args: OpenMarkdownDocumentArgs = serde_json::from_str(args)
            .map_err(|error| format!("invalid arguments: {error}"))?;
        let opened = ibis_formats::markdown::open_markdown(args.markdown.into_bytes())
            .map_err(|error| error.to_string())?;
        Ok((args.title, opened, args.target))
    }

    pub(super) fn open_prepared_assistant_markdown(
        title: String,
        opened: ibis_formats::Opened,
        target: crate::ai_tools::OpenDocumentTarget,
        cx: &mut Context<Self>,
    ) {
        // Opening a tab or window updates the window group, including the source editor.
        cx.defer(move |cx| {
            let setup = move |editor: &mut BaseEditor, window: &mut Window, cx: &mut Context<BaseEditor>| {
                editor.show_new(opened, title.into(), window, cx);
            };
            match target {
                crate::ai_tools::OpenDocumentTarget::Tab => crate::app::open_tab_or_window_with(cx, setup),
                crate::ai_tools::OpenDocumentTarget::Window => crate::app::open_window_with(cx, setup),
            }
        });
    }
}
