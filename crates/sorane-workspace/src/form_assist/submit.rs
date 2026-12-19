// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl SoraneWorkspace {
    pub(super) fn select_vault_credential_for_submit(&mut self, rel_path: Option<String>, cx: &mut Context<Self>) {
        self.form_assist.selected_credential_path = rel_path.clone();
        self.form_assist.credential_disclosures.clear();
        self.form_assist.credential_disclosure_items.clear();

        if let (Some(vault), Some(rel)) = (&self.vault, &rel_path) {
            #[cfg(not(target_family = "wasm"))]
            let raw = std::fs::read_to_string(vault.root().join(rel)).ok();
            #[cfg(target_family = "wasm")]
            let raw = vault.content_for(rel).map(str::to_owned);

            if let Some(raw) = raw
                && let Ok(paths) = list_sd_jwt_disclosure_paths(&raw)
            {
                for (path_str, val) in paths {
                    self.form_assist
                        .credential_disclosures
                        .insert(path_str.clone(), true);
                    self.form_assist
                        .credential_disclosure_items
                        .push((path_str, val.to_json()));
                }
            }
        }
        cx.notify();
    }

    pub(super) fn active_oid4vp_request(&self, cx: &App) -> (Option<Oid4vpRequest>, Option<PresentationRequestNote>) {
        let pasted = self.form_assist.oid4vp_input.read(cx).value().trim().to_string();
        if !pasted.is_empty()
            && let Some(req) = Oid4vpRequest::parse(&pasted)
        {
            return (Some(req), None);
        }
        if let Some(vault) = &self.vault
            && let Some(req_path) = &self.form_assist.selected_request_path
            && let Some(note) = vault
                .vault_presentation_requests()
                .iter()
                .find(|r| &r.path == req_path)
        {
            let fallback_nonce = generate_random_nonce();
            return (Some(note.to_oid4vp_request(&fallback_nonce)), Some(note.clone()));
        }
        (None, None)
    }

    pub(super) fn match_disclosures_to_request(&mut self, cx: &mut Context<Self>) {
        let (req_opt, _) = self.active_oid4vp_request(cx);
        let Some(req) = req_opt else {
            self.form_assist.status_message = Some((
                "先に提出先リクエストを選択するか OID4VP 要求を貼り付けてください。".into(),
                true,
            ));
            cx.notify();
            return;
        };
        if req.requested_claims.is_empty() {
            self.form_assist.status_message =
                Some(("要求に開示対象クレームが含まれていません。".into(), true));
            cx.notify();
            return;
        }

        if self.form_assist.selected_credential_path.is_some() {
            let mut matched = 0usize;
            for (path_str, _) in &self.form_assist.credential_disclosure_items {
                let want = req.requested_claims.iter().any(|r| r == path_str);
                if want {
                    matched += 1;
                }
                self.form_assist
                    .credential_disclosures
                    .insert(path_str.clone(), want);
            }
            self.form_assist.status_message = Some((
                format!(
                    "要求項目に合わせて開示設定を更新しました（{} / {} 件一致）",
                    matched,
                    req.requested_claims.len()
                ),
                false,
            ));
            cx.notify();
            return;
        }

        if let Some(editor) = self.active_editor(cx) {
            let cmds = {
                let ed = editor.read(cx);
                extract_sheet_claims(ed.presentation(), ed.current_slide).map(|bindings| {
                    let refs: Vec<&str> =
                        req.requested_claims.iter().map(String::as_str).collect();
                    bindings.set_disclose_commands(ed.presentation(), &refs, true)
                })
            };
            if let Some(cmds) = cmds
                && !cmds.is_empty()
            {
                editor.update(cx, |ed, cx| {
                    ed.execute(cmds, cx);
                });
                self.form_assist.status_message = Some((
                    format!(
                        "シートの開示チェックボックスを要求に同期しました（{} 項目）",
                        req.requested_claims.len()
                    ),
                    false,
                ));
            } else {
                self.form_assist.status_message = Some((
                    "シートに一致する sd.* / disclose.* バインディングが見つかりませんでした。"
                        .into(),
                    true,
                ));
            }
            cx.notify();
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn prepare_submission_payload(
        &self,
        req: &Oid4vpRequest,
        cx: &App,
    ) -> Result<PreparedSubmission, String> {
        req.presentation_audience()?;
        let holder = load_holder_key().ok_or_else(|| {
            "Holder 鍵が未設定です。先に「Holder 鍵を作成」を実行してください。".to_string()
        })?;
        let now = current_unix_timestamp();

        if let Some(cred_rel) = &self.form_assist.selected_credential_path {
            let vault = self
                .vault
                .as_ref()
                .ok_or_else(|| "Vault が開かれていません。".to_string())?;
            let raw = std::fs::read_to_string(vault.root().join(cred_rel))
                .map_err(|e| format!("VC ファイルの読み込みに失敗しました: {e}"))?;
            let selected: Vec<String> = self
                .form_assist
                .credential_disclosures
                .iter()
                .filter_map(|(k, &v)| v.then(|| k.clone()))
                .collect();
            let sel_opt = if self.form_assist.credential_disclosure_items.is_empty() {
                None
            } else {
                Some(selected.as_slice())
            };
            let presented = present_existing_sd_jwt(
                &raw,
                sel_opt,
                &req.client_id,
                &req.nonce,
                now,
                &holder.key,
            )?;
            return Ok(PreparedSubmission {
                vp_token: presented.kb.vp_token,
                disclosed_fields: presented.disclosed_paths,
                source_paths: vec![cred_rel.clone()],
                key_storage: holder.backend.code().to_string(),
                holder_thumbprint: holder.thumbprint,
                cnf_mismatch_warning: presented.holder_cnf_matches == Some(false),
            });
        }

        let editor = self
            .active_editor(cx)
            .ok_or_else(|| "アクティブなスプレッドシートがありません。".to_string())?;
        let ed = editor.read(cx);
        if Kind::of(ed.presentation()) != Kind::Workbook {
            return Err(
                "スプレッドシートを開くか、Vault 内の .sd-jwt 証明書を選択してください。"
                    .to_string(),
            );
        }
        let bindings = extract_sheet_claims(ed.presentation(), ed.current_slide).ok_or_else(|| {
            "このシートに claim.* / sd.* バインディングがありません。データ > 提出・証明 (SD-JWT) で設定するか、Vault の .sd-jwt を選択してください。"
                .to_string()
        })?;
        let issuer = load_issuer_key().ok_or_else(|| {
            "Issuer 鍵が未設定です。先に「Issuer 鍵を作成」を実行してください。".to_string()
        })?;
        let mut opts = SdJwtOptions::default();
        opts.default_iat = Some(now);
        opts.holder_public_jwk = Some(holder.key.to_public_jwk());
        let sd_out = issue_sd_jwt(&bindings, &opts, &issuer.key);
        let kb = sd_out.attach_key_binding(&req.client_id, &req.nonce, now, &holder.key);

        let disclosed_fields: Vec<String> = bindings
            .claims
            .iter()
            .filter(|c| !c.selective || c.disclose)
            .map(|c| c.path_str.clone())
            .collect();
        let mut source_paths = Vec::new();
        if let (Some(vault), Some(sheet_path)) = (&self.vault, ed.file_path())
            && let Some(rel) = vault.relative_path_for(&sheet_path)
        {
            source_paths.push(rel);
        }
        if let Some(prof) = &self.form_assist.selected_profile_path {
            source_paths.push(prof.clone());
        }

        let key_storage = format!("holder:{}+issuer:{}", holder.backend.code(), issuer.backend.code());

        Ok(PreparedSubmission {
            vp_token: kb.vp_token,
            disclosed_fields,
            source_paths,
            key_storage,
            holder_thumbprint: holder.thumbprint,
            cnf_mismatch_warning: false,
        })
    }

    pub(super) fn write_submission_receipt_to_vault(
        &mut self,
        receipt: &SubmissionReceipt,
        slug_hint: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<PathBuf, String> {
        let date = current_date_ymd().unwrap_or_else(|| "undated".to_string());
        let rel = submission_receipt_relative_path(&date, slug_hint);
        let md = render_submission_receipt_markdown(receipt);
        let (_, target) = self.write_vault_text_file(&rel, &md, window, cx)?;
        self.form_assist.last_receipt_path = Some(target.clone());
        Ok(target)
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn prepare_wasm_submission_inputs(
        &self,
        cx: &App,
    ) -> Result<WasmSubmissionInputs, String> {
        if let Some(cred_rel) = &self.form_assist.selected_credential_path {
            let vault = self
                .vault
                .as_ref()
                .ok_or_else(|| "Vault が開かれていません。".to_string())?;
            let raw = vault
                .content_for(cred_rel)
                .ok_or_else(|| format!("Web Vault に {cred_rel} の本文がまだ読み込まれていません。"))?
                .to_string();
            let selected: Vec<String> = self
                .form_assist
                .credential_disclosures
                .iter()
                .filter_map(|(k, &v)| v.then(|| k.clone()))
                .collect();
            let use_selected = !self.form_assist.credential_disclosure_items.is_empty();
            return Ok(WasmSubmissionInputs::ExistingSdJwt {
                raw_sd_jwt: raw,
                selected_paths: use_selected.then_some(selected),
                source_paths: vec![cred_rel.clone()],
            });
        }

        let editor = self
            .active_editor(cx)
            .ok_or_else(|| "アクティブなスプレッドシートがありません。".to_string())?;
        let ed = editor.read(cx);
        if Kind::of(ed.presentation()) != Kind::Workbook {
            return Err(
                "スプレッドシートを開くか、Vault 内の .sd-jwt 証明書を選択してください。"
                    .to_string(),
            );
        }
        let bindings = extract_sheet_claims(ed.presentation(), ed.current_slide).ok_or_else(|| {
            "このシートに claim.* / sd.* バインディングがありません。データ > 提出・証明 (SD-JWT) で設定するか、Vault の .sd-jwt を選択してください。"
                .to_string()
        })?;
        let mut source_paths = Vec::new();
        if let (Some(vault), Some(sheet_path)) = (&self.vault, ed.file_path())
            && let Some(rel) = vault.relative_path_for(&sheet_path)
        {
            source_paths.push(rel);
        }
        if let Some(prof) = &self.form_assist.selected_profile_path {
            source_paths.push(prof.clone());
        }
        Ok(WasmSubmissionInputs::ActiveSheet {
            bindings,
            source_paths,
        })
    }

    pub(crate) fn submit_oid4vp_direct_post(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.form_assist.submit_busy {
            return;
        }
        let (req_opt, req_note) = self.active_oid4vp_request(cx);
        let Some(req) = req_opt else {
            self.form_assist.status_message = Some((
                "提出先リクエストを選択するか OID4VP URI / JSON を貼り付けてください。".into(),
                true,
            ));
            cx.notify();
            return;
        };
        let Some(response_uri) = req.response_uri.clone() else {
            self.form_assist.status_message =
                Some(("OID4VP 要求に response_uri が含まれていません。".into(), true));
            cx.notify();
            return;
        };
        if let Err(err) = validate_direct_post_uri(&response_uri) {
            self.form_assist.status_message = Some((err, true));
            cx.notify();
            return;
        }

        #[cfg(target_family = "wasm")]
        {
            let inputs = match self.prepare_wasm_submission_inputs(cx) {
                Ok(i) => i,
                Err(err) => {
                    self.form_assist.status_message = Some((err, true));
                    cx.notify();
                    return;
                }
            };
            let now = current_unix_timestamp();
            let response_uri_for_send = response_uri.clone();
            let req_for_receipt = req.clone();
            let req_note_for_receipt = req_note.clone();
            self.form_assist.submit_busy = true;
            self.form_assist.status_message =
                Some((format!("WebCrypto 署名・送信中: {response_uri} …"), false));
            cx.notify();

            cx.spawn_in(window, async move |this, cx| {
                let res = async {
                    let prepared = build_wasm_prepared_submission(inputs, &req, now).await?;
                    let form_body = req.build_direct_post_body(&prepared.vp_token);
                    let outcome =
                        ibis_office_shell::vc_transport::send_oid4vp_direct_post_async(
                            &response_uri_for_send,
                            &form_body,
                        )
                        .await?;
                    Ok::<_, String>((prepared, outcome))
                }
                .await;

                let _ = this.update_in(cx, |ws, window, cx| {
                    ws.form_assist.submit_busy = false;
                    match res {
                        Ok((prepared, outcome)) => {
                            ws.form_assist.holder_key_label = format!(
                                "{} [{}]",
                                ibis_office_shell::vc_transport::KeyStorageBackend::WebCryptoIndexedDb
                                    .label_ja(),
                                prepared.holder_thumbprint
                            );
                            ws.form_assist.holder_key_missing = false;
                            if let Some(issuer_tp) = &prepared.issuer_thumbprint {
                                ws.form_assist.issuer_key_label = format!(
                                    "{} [{issuer_tp}]",
                                    ibis_office_shell::vc_transport::KeyStorageBackend::WebCryptoIndexedDb
                                        .label_ja()
                                );
                                ws.form_assist.issuer_key_missing = false;
                            }
                            let ok_status = (200..300).contains(&outcome.status);
                            if ok_status {
                                let warn = if prepared.cnf_mismatch_warning {
                                    "（⚠ Holder 鍵不一致）"
                                } else {
                                    ""
                                };
                                let receipt_note = if ws.vault.is_some() {
                                    let receipt = SubmissionReceipt {
                                        submitted_at: current_utc_timestamp_iso(),
                                        recipient: req_for_receipt.client_id.clone(),
                                        response_uri: Some(response_uri_for_send.clone()),
                                        mode: "oid4vp_direct_post".to_string(),
                                        http_status: Some(outcome.status),
                                        form_id: req_note_for_receipt
                                            .as_ref()
                                            .map(|n| n.request_id.clone()),
                                        form_mapping_path: ws
                                            .form_assist
                                            .selected_mapping_path
                                            .clone(),
                                        request_path: req_note_for_receipt
                                            .as_ref()
                                            .map(|n| n.path.clone()),
                                        source_paths: prepared.source_paths,
                                        artifact_path: None,
                                        disclosed_fields: prepared.disclosed_fields,
                                        payload_sha256: sha256_hex(prepared.vp_token.as_bytes()),
                                        key_storage: prepared.key_storage,
                                        holder_key_thumbprint: Some(prepared.holder_thumbprint),
                                        notes: prepared.cnf_mismatch_warning.then(|| {
                                            "注意: VC の cnf.jwk が現在の Holder 鍵と一致していません。"
                                                .into()
                                        }),
                                    };
                                    let slug = req_note_for_receipt
                                        .as_ref()
                                        .map(|n| n.request_id.as_str())
                                        .unwrap_or("oid4vp-direct-post");
                                    match ws.write_submission_receipt_to_vault(
                                        &receipt, slug, window, cx,
                                    ) {
                                        Ok(p) => format!(
                                            "（提出記録: {}）",
                                            p.file_name()
                                                .unwrap_or_default()
                                                .to_string_lossy()
                                        ),
                                        Err(_) => String::new(),
                                    }
                                } else {
                                    String::new()
                                };
                                ws.form_assist.status_message = Some((
                                    format!(
                                        "OID4VP 送信完了 (HTTP {}){warn}{receipt_note}",
                                        outcome.status
                                    ),
                                    false,
                                ));
                            } else {
                                ws.form_assist.status_message = Some((
                                    format!(
                                        "提出先エラー (HTTP {}): {}",
                                        outcome.status,
                                        outcome.body.trim()
                                    ),
                                    true,
                                ));
                            }
                        }
                        Err(err) => {
                            ws.form_assist.status_message = Some((err, true));
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }

        #[cfg(not(target_family = "wasm"))]
        {
            let prepared = match self.prepare_submission_payload(&req, cx) {
                Ok(p) => p,
                Err(err) => {
                    self.form_assist.status_message = Some((err, true));
                    cx.notify();
                    return;
                }
            };

            let form_body = req.build_direct_post_body(&prepared.vp_token);
            let payload_sha256 = sha256_hex(form_body.as_bytes());
            let recipient = req.client_id.clone();
            let request_path = req_note.as_ref().map(|n| n.path.clone());
            let form_id = req_note.as_ref().map(|n| n.request_id.clone());
            let form_mapping_path = self.form_assist.selected_mapping_path.clone();
            let slug_hint = form_id.clone().unwrap_or_else(|| "oid4vp".to_string());
            let response_uri_for_send = response_uri.clone();

            self.form_assist.submit_busy = true;
            self.form_assist.status_message = Some((format!("送信中: {response_uri} …"), false));
            cx.notify();

            cx.spawn_in(window, async move |this, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        send_oid4vp_direct_post(&response_uri_for_send, &form_body)
                    })
                    .await;
                let _ = this.update_in(cx, |ws, window, cx| {
                    ws.form_assist.submit_busy = false;
                    match res {
                        Ok(outcome) => {
                            let ok_status = (200..300).contains(&outcome.status);
                            let mut notes_parts = Vec::new();
                            if prepared.cnf_mismatch_warning {
                                notes_parts.push(
                                    "注意: VC の cnf.jwk が現在の Holder 鍵と一致していません。"
                                        .to_string(),
                                );
                            }
                            if let Some(redir) = &outcome.redirect_uri {
                                notes_parts.push(format!("redirect_uri: {redir}"));
                            }
                            if !ok_status && !outcome.body.trim().is_empty() {
                                notes_parts.push(format!("response: {}", outcome.body.trim()));
                            }

                            let receipt_note = if ok_status && ws.vault.is_some() {
                                let receipt = SubmissionReceipt {
                                    submitted_at: current_utc_timestamp_iso(),
                                    recipient: recipient.clone(),
                                    response_uri: Some(outcome.response_uri.clone()),
                                    mode: "oid4vp_direct_post".to_string(),
                                    http_status: Some(outcome.status),
                                    form_id: form_id.clone(),
                                    form_mapping_path: form_mapping_path.clone(),
                                    request_path: request_path.clone(),
                                    source_paths: prepared.source_paths.clone(),
                                    artifact_path: None,
                                    disclosed_fields: prepared.disclosed_fields.clone(),
                                    payload_sha256: payload_sha256.clone(),
                                    key_storage: prepared.key_storage.clone(),
                                    holder_key_thumbprint: Some(prepared.holder_thumbprint.clone()),
                                    notes: (!notes_parts.is_empty())
                                        .then(|| notes_parts.join("\n")),
                                };
                                match ws.write_submission_receipt_to_vault(
                                    &receipt,
                                    &slug_hint,
                                    window,
                                    cx,
                                ) {
                                    Ok(path) => format!(
                                        " · 記録保存: {}",
                                        path.file_name().unwrap_or_default().to_string_lossy()
                                    ),
                                    Err(err) => format!(" · 記録保存失敗: {err}"),
                                }
                            } else {
                                String::new()
                            };

                            if ok_status {
                                let warn = if prepared.cnf_mismatch_warning {
                                    "（⚠ Holder 鍵不一致）"
                                } else {
                                    ""
                                };
                                ws.form_assist.status_message = Some((
                                    format!(
                                        "OID4VP 送信完了 (HTTP {}){warn}{receipt_note}",
                                        outcome.status
                                    ),
                                    false,
                                ));
                            } else {
                                ws.form_assist.status_message = Some((
                                    format!(
                                        "提出先エラー (HTTP {}): {}",
                                        outcome.status,
                                        outcome.body.trim()
                                    ),
                                    true,
                                ));
                            }
                        }
                        Err(err) => {
                            ws.form_assist.status_message = Some((err, true));
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(crate) fn open_mobile_vc_import(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(target_family = "wasm")]
        {
            cx.spawn_in(window, async move |this, cx| {
                let res =
                    ibis_office_shell::vc_transport::open_cross_device_vc_modal_async().await;
                if let Err(err) = res {
                    let _ = this.update_in(cx, |ws, _window, cx| {
                        ws.form_assist.status_message = Some((err, true));
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let origin = std::env::var("SORANE_SPOT_ORIGIN")
                .unwrap_or_else(|_| "https://docs.sorane.dev".to_string());
            let relay_base = std::env::var("SORANE_DELIVERY_URL")
                .unwrap_or_else(|_| "https://docs.sorane.dev".to_string());
            let mut session =
                match ibis_office_shell::vc_transport::DesktopCrossDeviceVcSession::new(
                    &origin,
                    &relay_base,
                ) {
                    Ok(s) => s,
                    Err(err) => {
                        self.form_assist.status_message = Some((err, true));
                        cx.notify();
                        return;
                    }
                };
            cx.write_to_clipboard(ClipboardItem::new_string(session.qr_uri.clone()));
            self.form_assist.status_message = Some((
                format!(
                    "📱 セッション URI をクリップボードにコピーしました。spot-relay ポーリング中… ({})",
                    &session.tenant_id[..session.tenant_id.len().min(14)]
                ),
                false,
            ));
            cx.notify();

            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut since = 0u64;
                let mut outcome: Result<String, String> =
                    Err("スマホ / Wallet からの応答がタイムアウトしました (60秒)。再度お試しください。".to_string());
                for _ in 0..30 {
                    if let Ok((Some(cred), _)) = session.poll_once(since) {
                        outcome = Ok(cred);
                        break;
                    }
                    if let Ok((_, next)) = session.poll_once(since) {
                        since = next;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(2));
                }
                let _ = tx.send(outcome);
            });

            cx.spawn_in(window, async move |this, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        rx.recv()
                            .unwrap_or_else(|e| Err(format!("VC 取込ポーリングが中断されました: {e}")))
                    })
                    .await;
                let _ = this.update_in(cx, |ws, _window, cx| {
                    match res {
                        Ok(cred_text) => {
                            if let Some(vault) = ws.vault.as_ref() {
                                let ts = current_unix_timestamp();
                                let rel = format!("credentials/mobile-{ts}.sd-jwt");
                                let dest = vault.root().join(&rel);
                                if let Some(parent) = dest.parent() {
                                    let _ = std::fs::create_dir_all(parent);
                                }
                                match std::fs::write(&dest, cred_text.as_bytes()) {
                                    Ok(()) => {
                                        ws.form_assist.selected_credential_path = Some(rel.clone());
                                        ws.form_assist.status_message = Some((
                                            format!("📱 スマホから VC を取り込みました: {rel}"),
                                            false,
                                        ));
                                    }
                                    Err(e) => {
                                        ws.form_assist.status_message = Some((
                                            format!("VC の保存に失敗しました: {e}"),
                                            true,
                                        ));
                                    }
                                }
                            } else {
                                cx.write_to_clipboard(ClipboardItem::new_string(cred_text));
                                ws.form_assist.status_message = Some((
                                    "📱 スマホから VC を受信しクリップボードにコピーしました (Vault 未オープン)".into(),
                                    false,
                                ));
                            }
                        }
                        Err(err) => {
                            ws.form_assist.status_message = Some((err, true));
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    pub(crate) fn refresh_pcsc_readers(&mut self, cx: &mut Context<Self>) {
        match ibis_office_shell::card_evidence::list_pcsc_readers_native() {
            Ok(readers) => {
                self.form_assist.selected_card_reader = readers.first().cloned();
                let count = readers.len();
                self.form_assist.card_readers = readers;
                self.form_assist.status_message = Some((
                    if count == 0 {
                        "PC/SC カードリーダーが見つかりませんでした。リーダーを接続して再検出してください。".into()
                    } else {
                        format!("PC/SC カードリーダー {count} 台を検出しました。")
                    },
                    count == 0,
                ));
            }
            Err(err) => {
                self.form_assist.card_readers.clear();
                self.form_assist.selected_card_reader = None;
                self.form_assist.status_message = Some((err, true));
            }
        }
        cx.notify();
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    pub(crate) fn read_ic_card_and_save_vc(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.form_assist.card_busy {
            return;
        }
        let card_kind = self.form_assist.card_kind;
        let reader = self.form_assist.selected_card_reader.clone();
        let pin1 = self.form_assist.card_pin1_input.read(cx).value().trim().to_string();
        let pin2 = self.form_assist.card_pin2_input.read(cx).value().trim().to_string();
        let expiry = self.form_assist.card_expiry_input.read(cx).value().trim().to_string();

        if pin1.is_empty() {
            self.form_assist.status_message = Some((
                "暗証番号 / PIN1 / 旅券番号を入力してください。".into(),
                true,
            ));
            cx.notify();
            return;
        }
        if matches!(card_kind, FormAssistCardKind::Passport)
            && (pin2.len() != 6 || expiry.len() != 6)
        {
            self.form_assist.status_message = Some((
                "パスポート読取には生年月日(YYMMDD)と有効期限(YYMMDD)が必要です。".into(),
                true,
            ));
            cx.notify();
            return;
        }

        // Clear sensitive PIN inputs immediately after copying into the worker thread.
        self.form_assist.card_pin1_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.form_assist.card_pin2_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.form_assist.card_expiry_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.form_assist.card_busy = true;
        self.form_assist.status_message = Some((
            format!("{} を PC/SC リーダーから読み取り中…", card_kind.label_ja()),
            false,
        ));
        cx.notify();

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use ibis_office_shell::card_evidence::{CardInput, read_card_to_sd_jwt_native};
            let res = match card_kind {
                FormAssistCardKind::MyNumber => read_card_to_sd_jwt_native(
                    reader.as_deref(),
                    CardInput::MyNumber {
                        pin: &pin1,
                        retain_number: false,
                        portrait: ibis_office_shell::jpki_card::MyNumberPortrait::None,
                    },
                ),
                FormAssistCardKind::DriverLicense => read_card_to_sd_jwt_native(
                    reader.as_deref(),
                    CardInput::DriverLicense {
                        pin1: &pin1,
                        pin2: (!pin2.is_empty()).then_some(pin2.as_str()),
                    },
                ),
                FormAssistCardKind::Passport => read_card_to_sd_jwt_native(
                    reader.as_deref(),
                    CardInput::Passport {
                        number: &pin1,
                        birth: &pin2,
                        expiry: &expiry,
                    },
                ),
            };
            let _ = tx.send(res);
        });

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    rx.recv()
                        .unwrap_or_else(|e| Err(format!("IC カード読取が中断されました: {e}")))
                })
                .await;
            let _ = this.update_in(cx, |ws, _window, cx| {
                ws.form_assist.card_busy = false;
                match res {
                    Ok((sd_jwt, claim_count)) => {
                        let kind_slug = match card_kind {
                            FormAssistCardKind::MyNumber => "mynumber",
                            FormAssistCardKind::DriverLicense => "jpdl",
                            FormAssistCardKind::Passport => "passport",
                        };
                        if let Some(vault) = ws.vault.as_ref() {
                            let ts = current_unix_timestamp();
                            let rel = format!("credentials/card-{kind_slug}-{ts}.sd-jwt");
                            let dest = vault.root().join(&rel);
                            if let Some(parent) = dest.parent() {
                                let _ = std::fs::create_dir_all(parent);
                            }
                            match std::fs::write(&dest, sd_jwt.as_bytes()) {
                                Ok(()) => {
                                    ws.form_assist.selected_credential_path = Some(rel.clone());
                                    ws.form_assist.card_panel_open = false;
                                    ws.form_assist.status_message = Some((
                                        format!(
                                            "💳 {} から {claim_count} 件の属性を読み取り Vault に保存しました: {rel}",
                                            card_kind.label_ja()
                                        ),
                                        false,
                                    ));
                                }
                                Err(e) => {
                                    ws.form_assist.status_message = Some((
                                        format!("VC 保存に失敗しました: {e}"),
                                        true,
                                    ));
                                }
                            }
                        } else {
                            cx.write_to_clipboard(ClipboardItem::new_string(sd_jwt));
                            ws.form_assist.status_message = Some((
                                format!(
                                    "💳 {} から {claim_count} 件の属性を読み取りクリップボードにコピーしました (Vault 未オープン)",
                                    card_kind.label_ja()
                                ),
                                false,
                            ));
                        }
                    }
                    Err(err) => {
                        ws.form_assist.status_message = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn copy_vp_token_and_record(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (req_opt, req_note) = self.active_oid4vp_request(cx);
        let Some(req) = req_opt else {
            self.form_assist.status_message = Some((
                "提出先の OID4VP 要求がないため、vp_token は作成できません。提出先の要求を読み込んでください。".into(),
                true,
            ));
            cx.notify();
            return;
        };

        #[cfg(target_family = "wasm")]
        {
            let inputs = match self.prepare_wasm_submission_inputs(cx) {
                Ok(i) => i,
                Err(err) => {
                    self.form_assist.status_message = Some((err, true));
                    cx.notify();
                    return;
                }
            };
            let now = current_unix_timestamp();
            let req_for_receipt = req.clone();
            let req_note_for_receipt = req_note.clone();
            self.form_assist.status_message = Some(("WebCrypto で vp_token を生成中…".into(), false));
            cx.notify();
            cx.spawn_in(window, async move |this, cx| {
                let res = build_wasm_prepared_submission(inputs, &req, now).await;
                let _ = this.update_in(cx, |ws, window, cx| {
                    match res {
                        Ok(prepared) => {
                            ws.form_assist.holder_key_label = format!(
                                "{} [{}]",
                                ibis_office_shell::vc_transport::KeyStorageBackend::WebCryptoIndexedDb
                                    .label_ja(),
                                prepared.holder_thumbprint
                            );
                            ws.form_assist.holder_key_missing = false;
                            if let Some(issuer_tp) = &prepared.issuer_thumbprint {
                                ws.form_assist.issuer_key_label = format!(
                                    "{} [{issuer_tp}]",
                                    ibis_office_shell::vc_transport::KeyStorageBackend::WebCryptoIndexedDb
                                        .label_ja()
                                );
                                ws.form_assist.issuer_key_missing = false;
                            }
                            let payload_sha256 = sha256_hex(prepared.vp_token.as_bytes());
                            cx.write_to_clipboard(ClipboardItem::new_string(prepared.vp_token));
                            let receipt_note = if ws.vault.is_some() {
                                let receipt = SubmissionReceipt {
                                    submitted_at: current_utc_timestamp_iso(),
                                    recipient: req_for_receipt.client_id.clone(),
                                    response_uri: req_for_receipt.response_uri.clone(),
                                    mode: "vp_token_copy".to_string(),
                                    http_status: None,
                                    form_id: req_note_for_receipt
                                        .as_ref()
                                        .map(|n| n.request_id.clone()),
                                    form_mapping_path: ws
                                        .form_assist
                                        .selected_mapping_path
                                        .clone(),
                                    request_path: req_note_for_receipt
                                        .as_ref()
                                        .map(|n| n.path.clone()),
                                    source_paths: prepared.source_paths,
                                    artifact_path: None,
                                    disclosed_fields: prepared.disclosed_fields,
                                    payload_sha256,
                                    key_storage: prepared.key_storage,
                                    holder_key_thumbprint: Some(prepared.holder_thumbprint),
                                    notes: prepared.cnf_mismatch_warning.then(|| {
                                        "注意: VC の cnf.jwk が現在の Holder 鍵と一致していません。"
                                            .into()
                                    }),
                                };
                                let slug = req_note_for_receipt
                                    .as_ref()
                                    .map(|n| n.request_id.as_str())
                                    .unwrap_or("vp-copy");
                                match ws.write_submission_receipt_to_vault(
                                    &receipt, slug, window, cx,
                                ) {
                                    Ok(p) => format!(
                                        "（提出記録: {}）",
                                        p.file_name().unwrap_or_default().to_string_lossy()
                                    ),
                                    Err(_) => String::new(),
                                }
                            } else {
                                String::new()
                            };
                            ws.form_assist.status_message = Some((
                                format!(
                                    "vp_token をクリップボードにコピーしました (WebCrypto 署名){receipt_note}"
                                ),
                                false,
                            ));
                        }
                        Err(err) => {
                            ws.form_assist.status_message = Some((err, true));
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }

        #[cfg(not(target_family = "wasm"))]
        {
            let prepared = match self.prepare_submission_payload(&req, cx) {
                Ok(p) => p,
                Err(err) => {
                    self.form_assist.status_message = Some((err, true));
                    cx.notify();
                    return;
                }
            };
            let payload_sha256 = sha256_hex(prepared.vp_token.as_bytes());
            cx.write_to_clipboard(ClipboardItem::new_string(prepared.vp_token));

            let receipt_note = if self.vault.is_some() {
                let receipt = SubmissionReceipt {
                    submitted_at: current_utc_timestamp_iso(),
                    recipient: req.client_id.clone(),
                    response_uri: req.response_uri.clone(),
                    mode: "vp_token_copy".to_string(),
                    http_status: None,
                    form_id: req_note.as_ref().map(|n| n.request_id.clone()),
                    form_mapping_path: self.form_assist.selected_mapping_path.clone(),
                    request_path: req_note.as_ref().map(|n| n.path.clone()),
                    source_paths: prepared.source_paths,
                    artifact_path: None,
                    disclosed_fields: prepared.disclosed_fields,
                    payload_sha256,
                    key_storage: prepared.key_storage,
                    holder_key_thumbprint: Some(prepared.holder_thumbprint),
                    notes: prepared
                        .cnf_mismatch_warning
                        .then(|| "注意: VC の cnf.jwk が現在の Holder 鍵と一致していません。".into()),
                };
                let slug = req_note
                    .as_ref()
                    .map(|n| n.request_id.as_str())
                    .unwrap_or("vp-copy");
                match self.write_submission_receipt_to_vault(&receipt, slug, window, cx) {
                    Ok(p) => format!(
                        "（提出記録: {}）",
                        p.file_name().unwrap_or_default().to_string_lossy()
                    ),
                    Err(_) => String::new(),
                }
            } else {
                String::new()
            };

            self.form_assist.status_message = Some((
                format!("vp_token をクリップボードにコピーしました{receipt_note}"),
                false,
            ));
            cx.notify();
        }
    }

    pub(crate) fn save_sheet_vc_to_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(vault) = self.vault.clone() else {
            self.form_assist.status_message =
                Some(("先に Vault フォルダを開いてください。".into(), true));
            cx.notify();
            return;
        };
        let Some(editor) = self.active_editor(cx) else {
            return;
        };
        let (bindings, sheet_rel) = {
            let ed = editor.read(cx);
            let b = extract_sheet_claims(ed.presentation(), ed.current_slide);
            let rel = ed.file_path().and_then(|p| vault.relative_path_for(&p));
            (b, rel)
        };
        let Some(bindings) = bindings else {
            self.form_assist.status_message = Some((
                "シートに claim.* / sd.* バインディングがありません。".into(),
                true,
            ));
            cx.notify();
            return;
        };
        let disclosed_fields: Vec<String> =
            bindings.claims.iter().map(|c| c.path_str.clone()).collect();
        let now = current_unix_timestamp();

        #[cfg(not(target_family = "wasm"))]
        {
            let Some(holder) = load_holder_key() else {
                self.form_assist.status_message = Some((
                    "Holder 鍵が未設定です。先に「Holder 鍵を作成」を実行してください。".into(),
                    true,
                ));
                cx.notify();
                return;
            };
            let Some(issuer) = load_issuer_key() else {
                self.form_assist.status_message = Some((
                    "Issuer 鍵が未設定です。先に「Issuer 鍵を作成」を実行してください。".into(),
                    true,
                ));
                cx.notify();
                return;
            };
            let mut opts = SdJwtOptions::default();
            opts.default_iat = Some(now);
            opts.holder_public_jwk = Some(holder.key.to_public_jwk());
            let sd_out = issue_sd_jwt(&bindings, &opts, &issuer.key);

            let date = current_date_ymd().unwrap_or_else(|| "undated".to_string());
            let rel_cred = format!("credentials/{date}-sheet.sd-jwt");
            let (artifact_rel, target) =
                match self.write_vault_text_file(&rel_cred, &sd_out.sd_jwt_all, window, cx) {
                    Ok(res) => res,
                    Err(err) => {
                        self.form_assist.status_message =
                            Some((format!("VC 保存失敗: {err}"), true));
                        cx.notify();
                        return;
                    }
                };
            let receipt = SubmissionReceipt {
                submitted_at: current_utc_timestamp_iso(),
                recipient: "local-vault".to_string(),
                response_uri: None,
                mode: "vc_issue_sd_jwt".to_string(),
                http_status: None,
                form_id: None,
                form_mapping_path: self.form_assist.selected_mapping_path.clone(),
                request_path: None,
                source_paths: sheet_rel.into_iter().collect(),
                artifact_path: Some(artifact_rel.clone()),
                disclosed_fields,
                payload_sha256: sha256_hex(sd_out.sd_jwt_all.as_bytes()),
                key_storage: format!(
                    "holder:{}+issuer:{}",
                    holder.backend.code(),
                    issuer.backend.code()
                ),
                holder_key_thumbprint: Some(holder.thumbprint),
                notes: None,
            };
            let _ = self.write_submission_receipt_to_vault(&receipt, "vc-issue", window, cx);
            self.select_vault_credential_for_submit(Some(artifact_rel), cx);
            self.form_assist.status_message = Some((
                format!(
                    "SD-JWT を Vault に保存しました: {}",
                    target.file_name().unwrap_or_default().to_string_lossy()
                ),
                false,
            ));
            cx.notify();
        }
        #[cfg(target_family = "wasm")]
        {
            self.form_assist.status_message = Some(("SD-JWT を生成して Vault に保存中…".into(), false));
            cx.notify();
            cx.spawn_in(window, async move |this, cx| {
                let res = async {
                    let (holder_jwk, holder_thumbprint) =
                        ibis_office_shell::vc_transport::load_webcrypto_key_info(KeyRole::Holder)
                            .await?
                            .ok_or_else(|| {
                                "Holder 鍵が未設定です。先に「Holder 鍵を作成」を実行してください。"
                                    .to_string()
                            })?;
                    let (_issuer_jwk, issuer_thumbprint) =
                        ibis_office_shell::vc_transport::load_webcrypto_key_info(KeyRole::Issuer)
                            .await?
                            .ok_or_else(|| {
                                "Issuer 鍵が未設定です。先に「Issuer 鍵を作成」を実行してください。"
                                    .to_string()
                            })?;
                    let mut opts = SdJwtOptions::default();
                    opts.default_iat = Some(now);
                    opts.holder_public_jwk = Some(holder_jwk);
                    let prepared_sd = prepare_sd_jwt(&bindings, &opts);
                    let sd_sig = ibis_office_shell::vc_transport::sign_with_webcrypto_key(
                        KeyRole::Issuer,
                        prepared_sd.signing_input().as_bytes(),
                    )
                    .await?;
                    let sd_out = prepared_sd.finish(&sd_sig);
                    Ok::<_, String>((sd_out, holder_thumbprint, issuer_thumbprint))
                }
                .await;

                let _ = this.update_in(cx, |ws, window, cx| {
                    let (sd_out, holder_thumbprint, issuer_thumbprint) = match res {
                        Ok(ok) => ok,
                        Err(err) => {
                            ws.form_assist.status_message = Some((err, true));
                            cx.notify();
                            return;
                        }
                    };
                    let backend_label =
                        ibis_office_shell::vc_transport::KeyStorageBackend::WebCryptoIndexedDb
                            .label_ja();
                    let backend_code =
                        ibis_office_shell::vc_transport::KeyStorageBackend::WebCryptoIndexedDb
                            .code();
                    ws.form_assist.holder_key_label =
                        format!("{backend_label} [{holder_thumbprint}]");
                    ws.form_assist.holder_key_missing = false;
                    ws.form_assist.issuer_key_label =
                        format!("{backend_label} [{issuer_thumbprint}]");
                    ws.form_assist.issuer_key_missing = false;
                    let date = current_date_ymd().unwrap_or_else(|| "undated".to_string());
                    let rel_cred = format!("credentials/{date}-sheet.sd-jwt");
                    let (artifact_rel, target) =
                        match ws.write_vault_text_file(&rel_cred, &sd_out.sd_jwt_all, window, cx) {
                            Ok(res) => res,
                            Err(err) => {
                                ws.form_assist.status_message =
                                    Some((format!("VC 保存失敗: {err}"), true));
                                cx.notify();
                                return;
                            }
                        };
                    let receipt = SubmissionReceipt {
                        submitted_at: current_utc_timestamp_iso(),
                        recipient: "local-vault".to_string(),
                        response_uri: None,
                        mode: "vc_issue_sd_jwt".to_string(),
                        http_status: None,
                        form_id: None,
                        form_mapping_path: ws.form_assist.selected_mapping_path.clone(),
                        request_path: None,
                        source_paths: sheet_rel.into_iter().collect(),
                        artifact_path: Some(artifact_rel.clone()),
                        disclosed_fields,
                        payload_sha256: sha256_hex(sd_out.sd_jwt_all.as_bytes()),
                        key_storage: format!("holder:{backend_code}+issuer:{backend_code}"),
                        holder_key_thumbprint: Some(holder_thumbprint),
                        notes: None,
                    };
                    let _ = ws.write_submission_receipt_to_vault(&receipt, "vc-issue", window, cx);
                    ws.select_vault_credential_for_submit(Some(artifact_rel), cx);
                    ws.form_assist.status_message = Some((
                        format!(
                            "SD-JWT を Vault に保存しました: {}",
                            target.file_name().unwrap_or_default().to_string_lossy()
                        ),
                        false,
                    ));
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(crate) fn create_starter_presentation_request(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (rel, content) = starter_presentation_request_markdown();
        let (rel_created, target) = match self.write_vault_text_file(rel, &content, window, cx) {
            Ok(res) => res,
            Err(err) => {
                self.form_assist.status_message = Some((err, true));
                cx.notify();
                return;
            }
        };
        self.form_assist.selected_request_path = Some(rel_created);
        self.form_assist.status_message = Some((
            format!(
                "提出要求テンプレートを作成しました: {}",
                target.file_name().unwrap_or_default().to_string_lossy()
            ),
            false,
        ));
        self.open_path_in_split_pane(target, window, cx);
        cx.notify();
    }

}
