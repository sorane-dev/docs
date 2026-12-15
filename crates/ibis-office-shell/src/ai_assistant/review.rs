// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

pub(super) struct SourceEdit {
    pub(super) kind: EditableSourceKind,
    pub(super) target: String,
    pub(super) before: String,
    pub(super) replacement: String,
    pub(super) edinet_facts: Option<std::sync::Arc<[u8]>>,
    pub(super) preview: Option<SourcePreview>,
}

pub(super) struct SourcePreview {
    pub(super) summary: String,
    pub(super) slides: Vec<u8>,
}

pub(super) struct AssistantReview {
    #[allow(dead_code)]
    pub(super) gui_only: bool,
    pub(super) credential: Option<ToolCall>,
    pub(super) turn: AssistantTurn,
    pub(super) commands: Vec<Command>,
    pub(super) preview: String,
    pub(super) history_start: usize,
    pub(super) check_sql_open: bool,
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(super) check_trial: Option<ReportCheckTrial>,
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(super) check_bindings: std::collections::BTreeMap<String, std::collections::BTreeMap<usize, std::path::PathBuf>>,
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(super) check_binding_request: u64,
}

impl AssistantReview {
    pub(super) fn has_changes(turn: &AssistantTurn, commands: &[Command]) -> bool {
        turn.source_edit.is_some() || (!commands.is_empty() && turn.draft.presentation() != &turn.base)
    }

    pub(super) fn build(turn: AssistantTurn, commands: Vec<Command>, labels: &[String], history_start: usize, gui_only: bool) -> Option<Self> {
        Self::build_with_credential(turn, commands, labels, history_start, gui_only, None)
    }

    pub(super) fn build_with_credential(
        turn: AssistantTurn, commands: Vec<Command>, labels: &[String], history_start: usize, gui_only: bool,
        credential: Option<(ToolCall, String)>,
    ) -> Option<Self> {
        if credential.is_none() && !Self::has_changes(&turn, &commands) {
            return None;
        }
        let preview = if let Some((_, preview)) = &credential {
            preview.clone()
        } else if let Some(source) = &turn.source_edit {
            let diff = source_edit_preview(&source.before, &source.replacement);
            if let Some(preview) = &source.preview {
                format!("{}\n\n{diff}", preview.summary)
            } else {
                diff
            }
        } else if turn.base.workbook.is_some() {
            workbook_preview(&turn, labels)
        } else {
            document_edit_preview(&turn, labels)
        };
        Some(Self {
            turn, commands, preview, history_start, gui_only, check_sql_open: false,
            credential: credential.map(|(call, _)| call),
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            check_trial: None,
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            check_bindings: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            check_binding_request: 0,
        })
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub(super) struct ReportCheckTrial {
    pub(super) id: u64,
    pub(super) table: String,
    pub(super) files: String,
    pub(super) refresh_files: Option<std::collections::BTreeMap<String, std::path::PathBuf>>,
    pub(super) outcome: Option<Result<Vec<serde_json::Value>, String>>,
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub(super) struct ReportRefreshHandoff {
    pub(super) file_id: u64,
    pub(super) table: String,
    pub(super) definition: serde_json::Value,
    pub(super) files: std::collections::BTreeMap<String, std::path::PathBuf>,
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub(super) fn report_trial_paths(
    definition: &serde_json::Value,
    selected: &[std::path::PathBuf],
    explicit: Option<&std::collections::BTreeMap<usize, std::path::PathBuf>>,
) -> Result<Vec<std::path::PathBuf>, String> {
    let sources = definition["sources"]
        .as_array()
        .filter(|sources| !sources.is_empty())
        .ok_or("この帳票の元ファイルが定義されていません。")?;
    sources
        .iter()
        .enumerate()
        .map(|(index, source)| {
            if let Some(path) = explicit.and_then(|files| files.get(&index)) {
                return Ok(path.clone());
            }
            if sources.len() == 1 && selected.len() == 1 {
                return Ok(selected[0].clone());
            }
            let name = source["file"]
                .as_str()
                .ok_or("帳票の元ファイル名を確認できません。")?;
            let mut matches = selected
                .iter()
                .filter(|path| path.file_name().is_some_and(|file| file == name));
            match (matches.next(), matches.next()) {
                (Some(path), None) => Ok(path.clone()),
                (_, Some(_)) => Err(format!(
                    "「{name}」と同名のファイルが複数あります。1つだけ選択してください。"
                )),
                _ => Err(format!("「{name}」に使うファイルを割り当ててください。")),
            }
        })
        .collect()
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
impl ReportCheckTrial {
    pub(super) fn text(&self) -> String {
        let mut lines = vec![format!("試行結果 · {}", self.table)];
        if !self.files.is_empty() {
            lines.push(self.files.clone());
        }
        match &self.outcome {
            None => lines.push("チェックを実行中…".into()),
            Some(Err(error)) => lines.push(format!("チェックを試せませんでした。{error}")),
            Some(Ok(checks)) if checks.is_empty() => {
                lines.push("変更案にチェックはありません。".into())
            }
            Some(Ok(checks)) => {
                for check in checks {
                    let name = check["name"].as_str().unwrap_or_default();
                    let count = &check["count"];
                    let status = match check["passed"].as_bool() {
                        Some(true) => format!("上限 {} 件以内", check["max"]),
                        Some(false) => format!("上限 {} 件を超過", check["max"]),
                        None => "件数表示のみ".into(),
                    };
                    lines.push(format!("{name} · {count} 件 · {status}"));
                    let diagnostic = &check["diagnostic"];
                    if let Some(error) = diagnostic["error"]["message"].as_str() {
                        lines.push(format!("診断に失敗しました。{error}"));
                    }
                    if let Some(rows) = diagnostic["rows"].as_array() {
                        if rows.is_empty() {
                            lines.push("診断結果は0行です。".into());
                        } else {
                            let columns = diagnostic["columns"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|column| column.as_str())
                                .collect::<Vec<_>>()
                                .join(" · ");
                            lines.push(columns);
                            lines.extend(rows.iter().map(serde_json::Value::to_string));
                        }
                        if diagnostic["truncated"] == true {
                            lines.push("診断結果の一部を省略しました。".into());
                        }
                    }
                }
            }
        }
        lines.join("\n")
    }
}

pub(super) fn tool_target_label(args: &serde_json::Value) -> String {
    if let Some(range) = args["range"].as_str() {
        return args["sheet"].as_str().map_or_else(|| range.to_owned(), |sheet| format!("{sheet}!{range}"));
    }
    if let Some(slide) = args["slide"].as_u64() {
        return format!("(slide {slide})");
    }
    if let Some(paragraph) = args["paragraph"].as_u64().or_else(|| args["at"]["paragraph"].as_u64()) {
        return format!("(paragraph {paragraph})");
    }
    String::new()
}

pub(super) fn workbook_edit_label(turn: &AssistantTurn, slide: SlideId, args: &str, label: &str) -> String {
    let name = turn.draft.presentation().slide(slide).and_then(|slide| slide.name.as_deref()).unwrap_or("");
    match parse_range_arg(args) {
        Ok(range) => format!("{label}（{name}!{}）", format_range(&range)),
        Err(_) => format!("{label}（{name}）"),
    }
}

pub(super) fn source_edit_preview(before: &str, after: &str) -> String {
    let common_lines = before.split_inclusive('\n').zip(after.split_inclusive('\n')).take_while(|(a, b)| a == b).count();
    let preview = |text: &str| text.split_inclusive('\n').skip(common_lines).take(5).flat_map(str::chars).take(800).collect::<String>();
    format!("ソースの変更（{}行目から）\n変更前\n{}\n変更後\n{}", common_lines + 1, preview(before), preview(after))
}

pub(super) fn document_edit_preview(turn: &AssistantTurn, edits: &[String]) -> String {
    let mut lines = edits.to_vec();
    let before = &turn.base;
    let after = turn.draft.presentation();
    let mut changes = Vec::new();
    if let (Some(before), Some(after)) = (&before.flow, &after.flow) {
        let paragraphs: std::collections::HashMap<_, _> = before.body.iter().filter_map(|block| match block {
            Block::Paragraph(p) => Some((p.id, p)),
            _ => None,
        }).collect();
        for (index, block) in after.body.iter().enumerate() {
            if let Block::Paragraph(p) = block {
                let old = paragraphs.get(&p.id).map_or_else(String::new, |p| paragraph_plain_text(p));
                let new = paragraph_plain_text(p);
                if old != new {
                    changes.push((format!("段落 {}", index + 1), old, new));
                }
            }
            if changes.len() >= 12 { break; }
        }
    } else {
        for (index, slide) in after.slides.iter().enumerate() {
            let old_slide = before.slide(slide.id);
            let old_notes = old_slide.map_or("", |slide| slide.notes.as_str());
            if old_notes != slide.notes {
                changes.push((format!("スライド {} のノート", index + 1), old_notes.to_string(), slide.notes.clone()));
            }
            for shape in &slide.shapes {
                let old = old_slide.and_then(|slide| slide.shape(shape.id)).and_then(shape_text).unwrap_or_default();
                let new = shape_text(shape).unwrap_or_default();
                if old != new {
                    changes.push((format!("スライド {} の図形 {}", index + 1, shape.id.0), old, new));
                }
                if changes.len() >= 12 { break; }
            }
            if changes.len() >= 12 { break; }
        }
    }
    for (label, before, after) in changes {
        let excerpt = |text: &str| {
            let mut chars = text.chars();
            let mut excerpt: String = chars.by_ref().take(160).collect();
            if chars.next().is_some() { excerpt.push('…'); }
            excerpt
        };
        lines.push(format!("{label}  {} → {}", excerpt(&before), excerpt(&after)));
    }
    lines.join("\n")
}

pub(super) struct ReportCheckChange<'a> {
    pub(super) table: &'a str,
    pub(super) name: &'a str,
    pub(super) before: Option<&'a serde_json::Value>,
    pub(super) after: Option<&'a serde_json::Value>,
}

pub(super) fn report_check_changes(turn: &AssistantTurn) -> Vec<ReportCheckChange<'_>> {
    use std::collections::{BTreeMap, BTreeSet};

    pub(super) fn checks(definition: Option<&serde_json::Value>) -> BTreeMap<&str, &serde_json::Value> {
        definition
            .and_then(|definition| definition["checks"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|check| Some((check["name"].as_str()?, check)))
            .collect()
    }

    let (Some(before), Some(after)) = (&turn.base.workbook, &turn.draft.presentation().workbook)
    else {
        return Vec::new();
    };
    let tables: BTreeSet<_> = before
        .query_reports
        .keys()
        .chain(after.query_reports.keys())
        .collect();
    let mut changes = Vec::new();
    for table in tables {
        let before = checks(before.query_reports.get(table));
        let after = checks(after.query_reports.get(table));
        let names: BTreeSet<_> = before.keys().chain(after.keys()).copied().collect();
        for name in names {
            let before = before.get(name).copied();
            let after = after.get(name).copied();
            if before != after {
                changes.push(ReportCheckChange {
                    table,
                    name,
                    before,
                    after,
                });
            }
        }
    }
    changes
}

impl ReportCheckChange<'_> {
    pub(super) fn summary(&self) -> String {
        let describe = |check: &serde_json::Value| {
            let limit = check["max"].as_i64().map_or_else(
                || "件数表示のみ".to_owned(),
                |max| format!("許容上限 {max} 件"),
            );
            let diagnostic = if check["diagnostic"]["sql"].is_string() {
                "診断あり"
            } else {
                "診断なし"
            };
            format!("{limit}・{diagnostic}")
        };
        let change = match (self.before, self.after) {
            (Some(before), Some(after)) => {
                format!("変更　{} → {}", describe(before), describe(after))
            }
            (None, Some(after)) => format!("追加　{}", describe(after)),
            (Some(before), None) => format!("削除　{}", describe(before)),
            (None, None) => unreachable!("a change has at least one side"),
        };
        format!("{} · {}　{change}", self.table, self.name)
    }

    pub(super) fn sql_details(&self) -> String {
        let mut lines = Vec::new();
        for (side, check) in [("変更前", self.before), ("変更後", self.after)] {
            let Some(check) = check else { continue };
            lines.push(side.to_owned());
            for (label, query) in [
                ("件数チェックのSQL", check),
                ("診断のSQL", &check["diagnostic"]),
            ] {
                let Some(sql) = query["sql"].as_str() else {
                    continue;
                };
                lines.push(label.to_owned());
                lines.push(sql.to_owned());
                if let Some(params) = query
                    .get("params")
                    .filter(|params| params.as_array().is_some_and(|params| !params.is_empty()))
                {
                    lines.push(format!("パラメーター {params}"));
                }
            }
        }
        lines.join("\n")
    }
}

pub(super) fn report_check_review_text(value: String) -> AnyElement {
    #[cfg(all(feature = "scenarios", any(target_os = "macos", target_os = "linux")))]
    {
        let id = SharedString::from(format!("assistant-report-check:{value}"));
        return crate::scenario::button_probe::observe_control(
            div()
                .id(id.clone())
                .text_xs()
                .whitespace_normal()
                .child(value),
            id.into(),
        )
        .into_any_element();
    }
    #[cfg(not(all(feature = "scenarios", any(target_os = "macos", target_os = "linux"))))]
    div()
        .text_xs()
        .whitespace_normal()
        .child(value)
        .into_any_element()
}

pub(super) fn workbook_preview(turn: &AssistantTurn, edits: &[String]) -> String {
    const MAX_CELL_CHANGES: usize = 20;
    let mut lines = edits.to_vec();
    let mut cell_changes = 0;
    for slide in &turn.draft.presentation().slides {
        let Some(after_sheet) = sheet_of_slide(slide) else { continue };
        let before_sheet = turn.base.slide(slide.id).and_then(sheet_of_slide);
        if before_sheet.is_some_and(|before| before.cells.content_id() == after_sheet.cells.content_id()) {
            continue;
        }
        let name = slide.name.as_deref().unwrap_or("");
        let mut old = before_sheet.into_iter().flat_map(|sheet| sheet.cells.iter()).peekable();
        let mut new = after_sheet.cells.iter().peekable();
        while old.peek().is_some() || new.peek().is_some() {
            let old_address = old.peek().map(|cell| (cell.row, cell.column));
            let new_address = new.peek().map(|cell| (cell.row, cell.column));
            let (address, before, after) = match (old_address, new_address) {
                (Some(a), Some(b)) if a == b => (a, old.next(), new.next()),
                (Some(a), Some(b)) if a < b => (a, old.next(), None),
                (_, Some(b)) => (b, None, new.next()),
                (Some(a), None) => (a, old.next(), None),
                (None, None) => break,
            };
            let before = before.map_or(("", None), |cell| {
                (cell.text.as_str(), before_sheet.and_then(|sheet| sheet.visible_formula(cell)))
            });
            let after = after.map_or(("", None), |cell| {
                (cell.text.as_str(), after_sheet.visible_formula(cell))
            });
            if before == after {
                continue;
            }
            if cell_changes == MAX_CELL_CHANGES {
                lines.push("ほかのセルにも変更があります。".to_string());
                return lines.join("\n");
            }
            let describe = |(text, formula): (&str, Option<&str>)| {
                let excerpt = |text: &str| {
                    let mut chars = text.chars();
                    let mut result: String = chars.by_ref().take(80).collect();
                    if chars.next().is_some() { result.push('…'); }
                    result
                };
                match formula {
                    Some(formula) => format!("={} [{}]", excerpt(formula), excerpt(text)),
                    None if text.is_empty() => "（空欄）".to_string(),
                    None => excerpt(text),
                }
            };
            let (row, column) = address;
            lines.push(format!("{name}!{}{row}  {} → {}",
                column_letters(column), describe(before), describe(after), row = row + 1));
            cell_changes += 1;
        }
    }
    lines.join("\n")
}


impl BaseEditor {
    pub(super) fn finish_assistant_navigation(&mut self, turn: &AssistantTurn, cx: &mut Context<Self>) {
        if self.file_id == turn.file_id && turn.navigate && self.presentation().slide(turn.active).is_some() {
            self.apply_assistant_navigation(turn.active, turn.selection, cx);
        }
    }

    pub(super) fn apply_assistant_navigation(&mut self, active: SlideId, selection: Option<CellRange>, cx: &mut Context<Self>) {
        if let Some(range) = selection {
            with_format!(self, set_ai_sheet_selection(self, active, range));
        } else {
            self.current_slide = active;
            self.selection = None;
        }
        cx.notify();
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(super) fn open_reviewed_report_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(handoff) = self.ai_assistant.as_mut()
            .and_then(|panel| panel.report_refresh_handoff.take()) else { return };
        let current = self.presentation().workbook.as_ref()
            .and_then(|book| book.query_reports.get(&handoff.table));
        if self.file_id == handoff.file_id && current == Some(&handoff.definition) {
            with_format!(self, preview_assistant_report_refresh(self, &handoff.table, handoff.files, cx));
        }
        cx.notify();
    }

    pub(super) fn finish_assistant_review(&mut self, apply: bool, cx: &mut Context<Self>) -> Result<(), String> {
        let panel = self.ai_assistant.as_mut().ok_or("Assistant panel is closed")?;
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        let mut review = panel.assistant_review.take().ok_or("no pending Assistant review")?;
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        let review = panel.assistant_review.take().ok_or("no pending Assistant review")?;
        #[cfg(not(target_family = "wasm"))]
        let run_id = panel.run_id;
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        let handoff = review.check_trial.take().and_then(|trial| {
            if !matches!(trial.outcome, Some(Ok(_))) {
                return None;
            }
            let definition = review.turn.draft.presentation().workbook.as_ref()?
                .query_reports.get(&trial.table)?.clone();
            Some(ReportRefreshHandoff {
                file_id: review.turn.file_id, table: trial.table, definition,
                files: trial.refresh_files?,
            })
        });
        let AssistantReview { mut turn, commands, history_start, credential, preview, .. } = review;
        let mut credential_result = None;
        let (kind, message) = if !apply {
            (UiMessageKind::Assistant, "変更案を破棄しました。".into())
        } else if !turn.matches_target(self.file_id, self.file_path().as_deref(), self.presentation()) {
            (UiMessageKind::Error, "文書が変更されました。変更案を作り直してください。".into())
        } else if self.is_read_only() || self.is_pptx_mark_as_final() || self.is_pptx_read_only_blocked() {
            (UiMessageKind::Error, "文書は現在編集できません。".into())
        } else if let Some(call) = credential {
            match self.approve_assistant_credential(&mut turn, &call, &preview, cx) {
                Ok(token) => {
                    credential_result = Some(token);
                    (UiMessageKind::Assistant, "Credential prepared locally. Copy the token from the Assistant message.".into())
                }
                Err(error) => (UiMessageKind::Error, error),
            }
        } else if let Some(source) = &turn.source_edit {
            match self.apply_assistant_source_edit(source, cx) {
                Ok(()) => (UiMessageKind::Assistant, "ソースの変更を適用しました。".into()),
                Err(error) => (UiMessageKind::Error, error),
            }
        } else {
            self.document.reserve_ids_from(&turn.draft);
            if with_format!(self, apply_ai_commands(self, commands, cx)) {
                if self.source.is_none() || turn.private_chart_source {
                    self.source = turn.source.clone();
                }
                self.finish_assistant_navigation(&turn, cx);
                (UiMessageKind::Assistant, "変更を適用しました。1回の「元に戻す」で取り消せます。".into())
            } else {
                (UiMessageKind::Error, "変更を適用できませんでした。".into())
            }
        };
        let result = if kind == UiMessageKind::Error {
            Err(message.clone())
        } else {
            Ok(())
        };
        #[cfg(not(target_family = "wasm"))]
        if self.assistant_output.is_some() {
            self.emit_assistant_event(json!({
                "event":"review_resolved","run_id":run_id,"message":message,
                "outcome":if kind == UiMessageKind::Error { "error" } else if apply { "applied" } else { "discarded" },
            }));
        }
        if let Some(panel) = self.ai_assistant.as_mut() {
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            {
                panel.report_refresh_handoff = if apply && kind != UiMessageKind::Error { handoff } else { None };
            }
            if kind == UiMessageKind::Error || !apply {
                panel.history.truncate(history_start);
            }
            if let Some(token) = credential_result {
                panel.messages.push(UiMessage::new(UiMessageKind::Assistant, token));
            }
            panel.messages.push(UiMessage::new(kind, message));
            panel.scroll_handle.scroll_to_bottom();
        }
        cx.notify();
        result
    }

    pub(super) fn credential_approval_preview(turn: &AssistantTurn, call: &ToolCall) -> Result<String, String> {
        let args = &call.function.arguments;
        let slide = Self::resolve_ai_target_slide(turn, args)?;
        let presentation = turn.draft.presentation();
        let worksheet = presentation.slide(slide).and_then(|slide| slide.name.as_deref()).unwrap_or("");
        let bindings = extract_sheet_claims(presentation, slide).ok_or("No credential bindings found on this worksheet")?;
        let arguments: serde_json::Value = serde_json::from_str(args).map_err(|error| error.to_string())?;
        let (heading, selection) = if call.function.name == "prepare_oid4vp_presentation" {
            let parsed: PrepareOid4vpArgs = serde_json::from_value(arguments.clone()).map_err(|error| error.to_string())?;
            let request = Oid4vpRequest::parse(&parsed.request).ok_or("Invalid OID4VP request")?;
            let destination = json!({"client_id":request.client_id,"response_uri":request.response_uri,"nonce":request.nonce});
            (format!("Prepare a signed presentation locally\nVerifier: {destination}"),
                (!request.requested_claims.is_empty()).then_some(request.requested_claims))
        } else {
            let parsed: IssueVcPreviewArgs = serde_json::from_value(arguments.clone()).map_err(|error| error.to_string())?;
            ("Issue a signed credential preview locally".into(), parsed.disclose_paths)
        };
        let claims: Vec<_> = bindings.claims.iter()
            .filter(|claim| !claim.selective || selection.as_ref().map_or(claim.disclose, |paths| paths.contains(&claim.path_str)))
            .map(|claim| json!({"path":claim.path_str,"value":claim_value_to_json(&claim.value)}))
            .collect();
        use sha2::{Digest, Sha256};
        let keys = vc_public_keys_json("all")?;
        let fingerprint = Sha256::digest(keys.to_string());
        let options = json!({"format":arguments["format"],"issuer":arguments["iss"],
            "type":arguments["vct"],"namespace":arguments["name_space"],
            "update_sheet":arguments["apply_to_sheet"] == true});
        let details = serde_json::to_string_pretty(&claims).map_err(|error| error.to_string())?;
        let preview = format!("{heading}\nWorksheet: {}\nClaims to disclose:\n{details}\nOptions: {options}\nSigning keys: issuer {}, holder {}\nKey fingerprint: {fingerprint:x}",
            json!(worksheet), keys["issuer_source"], keys["holder_source"]);
        if preview.len() > 12_000 {
            return Err("The credential request is too large for the confirmation view.".into());
        }
        Ok(preview)
    }

    pub(super) fn approve_assistant_credential(
        &mut self, turn: &mut AssistantTurn, call: &ToolCall, preview: &str, cx: &mut Context<Self>,
    ) -> Result<String, String> {
        if Self::credential_approval_preview(turn, call)? != preview {
            return Err("The credential configuration changed. Prepare the request again.".into());
        }
        let (result, commands, _) = Self::stage_document_tool(
            AiDocKind::Xlsx, ibis_formats::Kind::Workbook, call, turn, &mut None,
        );
        let value: serde_json::Value = serde_json::from_str(&result).map_err(|error| error.to_string())?;
        let token = value["vp_token"].as_str().or(value["sd_jwt_presentation"].as_str())
            .or(value["mdoc_base64url_presentation"].as_str()).ok_or("Credential was not prepared")?;
        if !commands.is_empty() && !with_format!(self, apply_ai_commands(self, commands, cx)) {
            return Err("Could not update the workbook.".into());
        }
        Ok(token.to_owned())
    }

    pub(super) fn apply_assistant_source_edit(&mut self, source: &SourceEdit, cx: &mut Context<Self>) -> Result<(), String> {
        let current = with_format!(self, ai_editable_source(self, source.kind))?;
        if current.target != source.target || current.text != source.before {
            return Err("ソースまたは選択範囲が変更されました。変更案を作り直してください。".into());
        }
        if current.edinet_facts? != source.edinet_facts {
            return Err("facts.json が変更されました。変更案を作り直してください。".into());
        }
        with_format!(self, apply_ai_source(self, source.kind, source.replacement.clone(), cx))
    }

    pub(super) fn open_source_slide_preview(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.ai_assistant.as_ref()
            .and_then(|panel| panel.assistant_review.as_ref())
            .and_then(|review| review.turn.source_edit.as_ref())
            .and_then(|source| source.preview.as_ref())
        else { return };
        match ibis_formats::markdown::open_markdown_presentation(preview.slides.clone()) {
            Ok(opened) => Self::open_prepared_assistant_markdown(
                "EDINET スライド プレビュー.md".into(),
                opened,
                crate::ai_tools::OpenDocumentTarget::Window,
                cx,
            ),
            Err(error) => self.set_status(error.to_string(), cx),
        }
    }
}
