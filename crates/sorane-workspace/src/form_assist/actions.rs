// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl SoraneWorkspace {
    pub(super) fn create_procedure_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor(cx) else { return };
        let draft = {
            let ed = editor.read(cx);
            let presentation = ed.presentation();
            let slide = ed.current_slide;
            let mapping = self.vault.as_ref().and_then(|vault| {
                vault.matching_form_mappings_for_sheet(presentation, slide, None).into_iter().next()
            });
            ibis_formats::procedure_template::draft_from_sheet(presentation, slide, mapping.as_ref(), None)
        };
        let draft = match draft {
            Ok(draft) => draft,
            Err(error) => {
                self.form_assist.procedure_error = Some(error);
                cx.notify();
                return;
            }
        };
        self.form_assist.procedure_error = None;

        #[cfg(target_family = "wasm")]
        {
            self.open_web_bytes_tab_with_path(None, draft.filename, draft.markdown.into_bytes(), window, cx);
            self.toggle_markdown_source_for_active_pane(window, cx);
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let dir = editor.read(cx).file_path().and_then(|path| path.parent().map(ToOwned::to_owned))
                .unwrap_or_else(|| PathBuf::from("."));
            let save = cx.prompt_for_new_path(&dir, Some(&draft.filename));
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(mut path))) = save.await else { return };
                if !path.file_name().and_then(|s| s.to_str()).is_some_and(|s| s.ends_with(".procedure.md")) {
                    let mut filename = path.file_name().unwrap_or_default().to_os_string();
                    filename.push(".procedure.md");
                    path.set_file_name(filename);
                }
                let result = (|| {
                    use std::io::Write as _;
                    let mut file = std::fs::File::create_new(&path)?;
                    if let Err(error) = file.write_all(draft.markdown.as_bytes()) {
                        drop(file);
                        let _ = std::fs::remove_file(&path);
                        return Err(error);
                    }
                    Ok::<_, std::io::Error>(())
                })();
                let _ = this.update_in(cx, |ws, window, cx| {
                    match result {
                        Ok(()) => {
                            ws.open_path_in_split_pane(path, window, cx);
                            ws.toggle_markdown_source_for_active_pane(window, cx);
                        }
                        Err(error) => ws.form_assist.procedure_error = Some(format!("下書きを保存できませんでした（{error}）。")),
                    }
                    cx.notify();
                });
            }).detach();
        }
        cx.notify();
    }

    pub(super) fn resolve_active_sheet_mapping(
        &self,
        presentation: &ibis_doc_model::Presentation,
        slide: ibis_doc_model::SlideId,
    ) -> ResolvedSheetMapping {
        if let Some(vault) = &self.vault {
            if let Some(selected_path) = &self.form_assist.selected_mapping_path
                && let Some(found) = vault
                    .vault_form_mappings()
                    .iter()
                    .find(|m| &m.path == selected_path)
            {
                return ResolvedSheetMapping::Vault(found.clone());
            }
            let matched = vault.matching_form_mappings_for_sheet(presentation, slide, None);
            if let Some(best) = matched.into_iter().next() {
                return ResolvedSheetMapping::Vault(best);
            }
        }
        if let Some(synth) = synthesize_form_mapping_from_sheet(presentation, slide) {
            return ResolvedSheetMapping::Synthesized(synth);
        }
        if let Some((draft, _)) = infer_draft_form_mapping_from_sheet(presentation, slide) {
            return ResolvedSheetMapping::HeuristicDraft(draft);
        }
        ResolvedSheetMapping::None
    }

    pub(super) fn selected_profiles<'a>(&self, all: &'a [VaultProfile]) -> Vec<&'a VaultProfile> {
        if let Some(path) = &self.form_assist.selected_profile_path {
            let filtered: Vec<&VaultProfile> = all.iter().filter(|p| &p.path == path).collect();
            if !filtered.is_empty() {
                return filtered;
            }
        }
        all.iter().collect()
    }

    pub(super) fn active_tab_path(&self) -> Option<PathBuf> {
        self.panes
            .iter()
            .find(|p| p.id == self.active_pane)
            .and_then(|p| p.tabs.get(p.active_tab))
            .and_then(|t| t.path.clone())
    }

    pub(super) fn active_tab_vault_credential<'a>(
        &self,
        all_credentials: &'a [VaultCredentialSummary],
    ) -> Option<&'a VaultCredentialSummary> {
        let vault = self.vault.as_ref()?;
        let active_path = self.active_tab_path()?;
        let rel = vault.relative_path_for(&active_path)?;
        all_credentials.iter().find(|c| c.path == rel)
    }

    pub(super) fn has_open_fillable_tab(&self) -> bool {
        self.panes.iter().any(|p| {
            p.tabs
                .iter()
                .any(|t| matches!(t.kind, Kind::Workbook | Kind::Document | Kind::Pdf))
        })
    }

    pub(super) fn focus_first_open_fillable_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Prefer an open Workbook first, then a DOCX/Markdown Document, then a PDF.
        let active_path = self.active_tab_path();
        let find_kind = |wanted: Kind| {
            self.panes.iter().find_map(|p| {
                p.tabs
                    .iter()
                    .enumerate()
                    .find(|(_, t)| t.kind == wanted && t.path != active_path)
                    .map(|(idx, _)| (p.id, idx))
            })
        };
        let target = find_kind(Kind::Workbook)
            .or_else(|| find_kind(Kind::Document))
            .or_else(|| find_kind(Kind::Pdf));
        let Some((pane_id, tab_idx)) = target else {
            return false;
        };
        self.active_pane = pane_id;
        if let Some(pane) = self.panes.iter_mut().find(|p| p.id == pane_id) {
            pane.active_tab = tab_idx;
            if let Some(TabState::Resident(ed)) = pane.tabs.get(tab_idx).map(|t| &t.state) {
                let focus = ed.read(cx).focus_handle.clone();
                focus.focus(window, cx);
            }
        }
        cx.notify();
        true
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn inspect_active_pdf_cached(&self, pdf_path: &std::path::Path) -> Result<(bool, Vec<PdfFormFieldTarget>), String> {
        let mut cache = self.form_assist.cached_pdf_fields.borrow_mut();
        if let Some((PdfInspectKey::Path(cached_path), res)) = cache.as_ref()
            && cached_path == pdf_path
        {
            return res.clone();
        }
        let res = std::fs::read(pdf_path)
            .map_err(|e| format!("PDF の読み込みに失敗しました: {e}"))
            .and_then(inspect_pdf_form_fields);
        *cache = Some((PdfInspectKey::Path(pdf_path.to_path_buf()), res.clone()));
        res
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn inspect_pdf_bytes_cached(&self, pdf_bytes: &std::sync::Arc<[u8]>) -> Result<(bool, Vec<PdfFormFieldTarget>), String> {
        let key = PdfInspectKey::Bytes {
            ptr: std::sync::Arc::as_ptr(pdf_bytes) as *const u8 as usize,
            len: pdf_bytes.len(),
        };
        let mut cache = self.form_assist.cached_pdf_fields.borrow_mut();
        if let Some((cached_key, res)) = cache.as_ref()
            && *cached_key == key
        {
            return res.clone();
        }
        let res = inspect_pdf_form_fields(pdf_bytes.to_vec());
        *cache = Some((key, res.clone()));
        res
    }


    pub(crate) fn create_starter_profile(
        &mut self,
        scope: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(vault) = &self.vault else {
                self.form_assist.status_message =
                    Some(("先に Vault フォルダを開いてください。".into(), true));
                cx.notify();
                return;
            };
            let (rel, content) = starter_profile_markdown(scope);
            let target = non_clobbering_path(vault.root(), rel);
            if let Some(parent) = target.parent()
                && let Err(err) = std::fs::create_dir_all(parent)
            {
                self.form_assist.status_message =
                    Some((format!("フォルダ作成に失敗しました: {err}"), true));
                cx.notify();
                return;
            }
            if let Err(err) = std::fs::write(&target, content) {
                self.form_assist.status_message =
                    Some((format!("プロフィール作成に失敗しました: {err}"), true));
                cx.notify();
                return;
            }
            self.refresh_vault_folder(window, cx);
            if let Some(vault) = &self.vault
                && let Some(rel_created) = vault.relative_path_for(&target)
            {
                self.form_assist.selected_profile_path = Some(rel_created);
            }
            self.form_assist.status_message = Some((
                format!(
                    "サンプルプロフィールを作成しました: {}",
                    target.file_name().unwrap_or_default().to_string_lossy()
                ),
                false,
            ));
            self.open_path_in_split_pane(target, window, cx);
            cx.notify();
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = (scope, window);
            self.form_assist.status_message = Some((
                "プロフィール自動作成はデスクトップ版で利用できます。".into(),
                true,
            ));
            cx.notify();
        }
    }

    pub(crate) fn save_inferred_form_mapping(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(vault) = self.vault.clone() else {
                self.form_assist.status_message =
                    Some(("先に Vault フォルダを開いてください。".into(), true));
                cx.notify();
                return;
            };
            let Some(editor) = self.active_editor(cx) else {
                return;
            };
            let inferred = {
                let ed = editor.read(cx);
                infer_draft_form_mapping_from_sheet(ed.presentation(), ed.current_slide)
            };
            let Some((mapping, markdown)) = inferred else {
                self.form_assist.status_message = Some((
                    "シートから自動検出できる入力欄が見つかりませんでした。".into(),
                    true,
                ));
                cx.notify();
                return;
            };
            let target = non_clobbering_path(vault.root(), &mapping.path);
            if let Some(parent) = target.parent()
                && let Err(err) = std::fs::create_dir_all(parent)
            {
                self.form_assist.status_message =
                    Some((format!("forms/ フォルダ作成に失敗しました: {err}"), true));
                cx.notify();
                return;
            }
            if let Err(err) = std::fs::write(&target, markdown) {
                self.form_assist.status_message =
                    Some((format!("フォーム対応表の保存に失敗しました: {err}"), true));
                cx.notify();
                return;
            }
            self.refresh_vault_folder(window, cx);
            if let Some(vault) = &self.vault
                && let Some(rel_created) = vault.relative_path_for(&target)
            {
                self.form_assist.selected_mapping_path = Some(rel_created);
            }
            self.form_assist.status_message = Some((
                format!("フォーム対応表を保存しました（{} 項目）", mapping.fields.len()),
                false,
            ));
            self.open_path_in_split_pane(target, window, cx);
            cx.notify();
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = window;
            self.form_assist.status_message = Some((
                "フォーム対応表の保存はデスクトップ版で利用できます。".into(),
                true,
            ));
            cx.notify();
        }
    }

    pub(crate) fn apply_form_assist_to_active_sheet(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor(cx) else {
            return;
        };
        let Some(vault) = self.vault.clone() else {
            self.form_assist.status_message =
                Some(("Vault を開くと自動入力できます。".into(), true));
            cx.notify();
            return;
        };

        let profiles = self.selected_profiles(vault.vault_profiles());
        let credentials: Vec<&VaultCredentialSummary> = vault.vault_credentials().iter().collect();
        let extracted_sources: Vec<&VaultExtractedSource> =
            vault.vault_extracted_sources().iter().collect();
        let today = current_date_ymd();
        let allow_overwrite = self.form_assist.allow_overwrite;

        let build_result = {
            let ed = editor.read(cx);
            if ed.is_read_only() || ed.is_protected() {
                Err("読み取り専用または保護されたシートには適用できません。".to_string())
            } else {
                let slide = ed.current_slide;
                let mapping = match self.resolve_active_sheet_mapping(ed.presentation(), slide) {
                    ResolvedSheetMapping::Vault(m)
                    | ResolvedSheetMapping::Synthesized(m)
                    | ResolvedSheetMapping::HeuristicDraft(m) => Some(m),
                    ResolvedSheetMapping::None => None,
                };
                if let Some(mapping) = mapping {
                    let eval = evaluate_form_mapping_with_sources(
                        ed.presentation(),
                        slide,
                        &mapping,
                        &profiles,
                        &credentials,
                        &extracted_sources,
                        today.as_deref(),
                    );
                    build_form_apply_command(
                        ed.presentation(),
                        slide,
                        &mapping,
                        &eval,
                        None,
                        allow_overwrite,
                    )
                } else {
                    Err("適用できるフォーム対応表がありません。".to_string())
                }
            }
        };

        match build_result {
            Ok((cmd, applied_count)) => {
                editor.update(cx, |ed, cx| {
                    ed.execute(vec![cmd], cx);
                });
                self.form_assist.status_message = Some((
                    format!(
                        "{applied_count} 項目をシートに適用しました（Ctrl/Cmd+Z で元に戻せます）"
                    ),
                    false,
                ));
            }
            Err(err) => {
                self.form_assist.status_message = Some((err, true));
            }
        }
        cx.notify();
    }

    pub(crate) fn apply_form_assist_to_active_document(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor(cx) else {
            return;
        };
        let Some(vault) = self.vault.clone() else {
            self.form_assist.status_message =
                Some(("Vault を開くと自動入力できます。".into(), true));
            cx.notify();
            return;
        };

        let profiles = self.selected_profiles(vault.vault_profiles());
        let credentials: Vec<&VaultCredentialSummary> = vault.vault_credentials().iter().collect();
        let extracted_sources: Vec<&VaultExtractedSource> =
            vault.vault_extracted_sources().iter().collect();
        let today = current_date_ymd();
        let allow_overwrite = self.form_assist.allow_overwrite;

        let build_result = {
            let ed = editor.read(cx);
            if ed.is_read_only() || ed.is_protected() {
                Err("読み取り専用または保護された文書には適用できません。".to_string())
            } else if let Some(flow) = ed.presentation().flow.as_ref() {
                let flatten_md = is_markdown_path(ed.file_path().as_deref());
                let (targets, eval) = evaluate_flow_form_with_sources(
                    flow,
                    &profiles,
                    &credentials,
                    &extracted_sources,
                    today.as_deref(),
                );
                build_flow_form_apply_commands(flow, &targets, &eval, allow_overwrite, flatten_md)
            } else {
                Err("開いている文書にフォーム欄が見つかりません。".to_string())
            }
        };

        match build_result {
            Ok((cmds, applied_count)) => {
                editor.update(cx, |ed, cx| {
                    ed.execute(cmds, cx);
                });
                self.form_assist.status_message = Some((
                    format!(
                        "{applied_count} 項目を文書に適用しました（Ctrl/Cmd+Z で元に戻せます）"
                    ),
                    false,
                ));
            }
            Err(err) => {
                self.form_assist.status_message = Some((err, true));
            }
        }
        cx.notify();
    }

    pub(crate) fn apply_form_assist_to_active_pdf(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.vault.clone() else {
            self.form_assist.status_message =
                Some(("Vault を開くと PDF フォームを自動入力できます。".into(), true));
            cx.notify();
            return;
        };

        #[cfg(not(target_family = "wasm"))]
        let (pdf_bytes, pdf_path) = {
            let Some(pdf_path) = self.active_tab_path() else {
                return;
            };
            let Ok(pdf_bytes) = std::fs::read(&pdf_path) else {
                self.form_assist.status_message =
                    Some(("PDF ファイルの読み込みに失敗しました。".into(), true));
                cx.notify();
                return;
            };
            (pdf_bytes, pdf_path)
        };
        #[cfg(target_family = "wasm")]
        let (pdf_bytes, active_editor, file_name) = {
            let Some(editor) = self.active_editor(cx) else {
                return;
            };
            let (bytes_opt, name) = {
                let ed = editor.read(cx);
                let name = ed
                    .file_name
                    .as_ref()
                    .map(|n| n.to_string())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| "form.pdf".to_string());
                (ed.presentation().pdf_bytes.clone(), name)
            };
            let Some(pdf_bytes) = bytes_opt else {
                self.form_assist.status_message =
                    Some(("PDF ファイルの読み込みに失敗しました。".into(), true));
                cx.notify();
                return;
            };
            (pdf_bytes.to_vec(), editor, name)
        };

        let Ok((_, targets)) = inspect_pdf_form_fields(pdf_bytes.clone()) else {
            self.form_assist.status_message =
                Some(("この PDF に入力可能な AcroForm テキスト欄が見つかりませんでした。".into(), true));
            cx.notify();
            return;
        };

        let profiles = self.selected_profiles(vault.vault_profiles());
        let credentials: Vec<&VaultCredentialSummary> =
            vault.vault_credentials().iter().collect();
        let extracted_sources: Vec<&VaultExtractedSource> =
            vault.vault_extracted_sources().iter().collect();
        let today = current_date_ymd();
        let allow_overwrite = self.form_assist.allow_overwrite;
        let eval = evaluate_pdf_form_with_sources(
            &targets,
            &profiles,
            &credentials,
            &extracted_sources,
            today.as_deref(),
        );

        let mut values = BTreeMap::new();
        for field in &eval.fields {
            let allowed = field.status == FieldStatus::Ready
                || (allow_overwrite && field.status == FieldStatus::Occupied);
            if allowed && let Some(ref disp) = field.proposed_display {
                values.insert(field.id.clone(), disp.clone());
            }
        }
        if values.is_empty() {
            self.form_assist.status_message =
                Some(("PDF に適用できる入力候補がありません。".into(), true));
            cx.notify();
            return;
        }

        match fill_pdf_form_values(pdf_bytes, &values) {
            Ok((filled, applied_count)) => {
                #[cfg(not(target_family = "wasm"))]
                {
                    let stem = pdf_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("form");
                    let rel_dir = pdf_path
                        .parent()
                        .and_then(|p| p.strip_prefix(vault.root()).ok())
                        .map(|p| p.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_default();
                    let rel_out = if rel_dir.is_empty() {
                        format!("{stem}-filled.pdf")
                    } else {
                        format!("{rel_dir}/{stem}-filled.pdf")
                    };
                    let target = non_clobbering_path(vault.root(), &rel_out);
                    if let Err(err) = std::fs::write(&target, filled) {
                        self.form_assist.status_message =
                            Some((format!("記入済み PDF の保存に失敗しました: {err}"), true));
                    } else {
                        self.refresh_vault_folder(window, cx);
                        self.form_assist.status_message = Some((
                            format!(
                                "{applied_count} 項目を記入した PDF を保存しました: {}",
                                target.file_name().unwrap_or_default().to_string_lossy()
                            ),
                            false,
                        ));
                        self.open_path_in_split_pane(target, window, cx);
                    }
                }
                #[cfg(target_family = "wasm")]
                {
                    let stem = file_name
                        .rsplit_once('.')
                        .map(|(s, _)| s)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("form");
                    let out_name = format!("{stem}-filled.pdf");
                    let _ = active_editor.update(cx, |ed, cx| {
                        ed.browser_export(
                            out_name.clone(),
                            "application/pdf",
                            filled.clone(),
                            window,
                            cx,
                        );
                    });
                    self.open_web_bytes_tab(out_name.clone(), filled, window, cx);
                    self.form_assist.status_message = Some((
                        format!("{applied_count} 項目を記入した PDF を書き出しました: {out_name}"),
                        false,
                    ));
                }
            }
            Err(err) => {
                self.form_assist.status_message = Some((err, true));
            }
        }
        cx.notify();
    }

    pub(crate) fn run_vault_batch_verify(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(vault) = self.vault.clone() else {
                self.form_assist.status_message =
                    Some(("先に Vault フォルダを開いてください。".into(), true));
                cx.notify();
                return;
            };
            let jwk_raw = self
                .form_assist
                .verifier_jwk_input
                .read(cx)
                .value()
                .trim()
                .to_string();
            let issuer_jwk_json = (!jwk_raw.is_empty()).then_some(jwk_raw);
            let now = Some(current_unix_timestamp());

            let policy = if let Some(req_path) = &self.form_assist.verifier_request_path
                && let Some(note) = vault
                    .vault_presentation_requests()
                    .iter()
                    .find(|r| &r.path == req_path)
            {
                BatchVerifyPolicy::from_request_note(note, issuer_jwk_json, now)
            } else {
                BatchVerifyPolicy {
                    label: "Vault 全件検証".to_string(),
                    expected_paths: Vec::new(),
                    expected_vct: None,
                    issuer_jwk_json,
                    expected_audience: None,
                    expected_nonce: None,
                    now_unix: now,
                }
            };

            let mut loaded: Vec<(String, String, Vec<u8>)> = Vec::new();
            for cred in vault.vault_credentials() {
                let full = vault.root().join(&cred.path);
                let ext = full
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or(&cred.format)
                    .to_string();
                if let Ok(bytes) = std::fs::read(&full) {
                    loaded.push((cred.path.clone(), ext, bytes));
                }
            }
            let refs: Vec<(&str, &str, &[u8])> = loaded
                .iter()
                .map(|(p, ext, b)| (p.as_str(), ext.as_str(), b.as_slice()))
                .collect();
            let report = verify_credential_batch(&refs, &policy);
            self.form_assist.status_message = Some((
                format!(
                    "{} 件の VC を検証しました（検証済 {} · ダイジェストOK {} · 要確認 {} · 無効 {}）",
                    report.total,
                    report.verified_count,
                    report.unchecked_ok_count,
                    report.needs_review_count,
                    report.invalid_count
                ),
                report.invalid_count > 0,
            ));
            self.form_assist.last_verify_report = Some(report);
            cx.notify();
        }
        #[cfg(target_family = "wasm")]
        {
            self.form_assist.status_message =
                Some(("一括 VC 検証はデスクトップ版で利用できます。".into(), true));
            cx.notify();
        }
    }

    pub(crate) fn export_batch_verify_sheet_md(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(vault) = self.vault.clone() else {
                return;
            };
            let Some(report) = self.form_assist.last_verify_report.as_ref() else {
                return;
            };
            let date = current_date_ymd().unwrap_or_else(|| "undated".to_string());
            let rel = format!("verifications/{date}-vc-verify.sheet.md");
            let target = non_clobbering_path(vault.root(), &rel);
            if let Some(parent) = target.parent()
                && let Err(err) = std::fs::create_dir_all(parent)
            {
                self.form_assist.status_message =
                    Some((format!("verifications/ 作成失敗: {err}"), true));
                cx.notify();
                return;
            }
            let md = render_batch_verify_sheet_md(report);
            if let Err(err) = std::fs::write(&target, md) {
                self.form_assist.status_message =
                    Some((format!("BI シート保存失敗: {err}"), true));
                cx.notify();
                return;
            }
            self.refresh_vault_folder(window, cx);
            self.form_assist.status_message = Some((
                format!(
                    "BI 集計シートを保存して開きました: {}",
                    target.file_name().unwrap_or_default().to_string_lossy()
                ),
                false,
            ));
            self.open_path_in_split_pane(target, window, cx);
            cx.notify();
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = window;
            self.form_assist.status_message =
                Some(("BI シート出力はデスクトップ版で利用できます。".into(), true));
            cx.notify();
        }
    }

    pub(crate) fn export_batch_verify_csv(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(vault) = self.vault.clone() else {
                return;
            };
            let Some(report) = self.form_assist.last_verify_report.as_ref() else {
                return;
            };
            let date = current_date_ymd().unwrap_or_else(|| "undated".to_string());
            let rel = format!("verifications/{date}-vc-verify.csv");
            let target = non_clobbering_path(vault.root(), &rel);
            if let Some(parent) = target.parent()
                && let Err(err) = std::fs::create_dir_all(parent)
            {
                self.form_assist.status_message =
                    Some((format!("verifications/ 作成失敗: {err}"), true));
                cx.notify();
                return;
            }
            let csv = render_batch_verify_csv(report);
            if let Err(err) = std::fs::write(&target, csv) {
                self.form_assist.status_message = Some((format!("CSV 保存失敗: {err}"), true));
                cx.notify();
                return;
            }
            self.refresh_vault_folder(window, cx);
            self.form_assist.status_message = Some((
                format!(
                    "検証結果 CSV を保存しました: {}",
                    target.file_name().unwrap_or_default().to_string_lossy()
                ),
                false,
            ));
            self.open_path_in_split_pane(target, window, cx);
            cx.notify();
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = window;
            self.form_assist.status_message =
                Some(("CSV 出力はデスクトップ版で利用できます。".into(), true));
            cx.notify();
        }
    }

}
