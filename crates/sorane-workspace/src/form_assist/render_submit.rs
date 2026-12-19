// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl SoraneWorkspace {
    pub(super) fn render_submit_mode(
        &self,
        mut root: Div,
        vault_root: &std::path::Path,
        all_credentials: &[VaultCredentialSummary],
        all_requests: &[PresentationRequestNote],
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        let using_vault_cred = self.form_assist.selected_credential_path.is_some();
        let effective_missing = self.form_assist.holder_key_missing
            || (!using_vault_cred && self.form_assist.issuer_key_missing);

        // 1. Key & Trust Card
        let mut key_card = v_flex()
            .gap(px(4.))
            .p_2()
            .rounded(px(6.))
            .border_1()
            .border_color(if effective_missing {
                Hsla::from(rgb(0xF0C36D))
            } else {
                theme.border
            })
            .bg(if effective_missing {
                Hsla::from(rgb(0xFFF8E1))
            } else {
                theme.background
            })
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if effective_missing {
                        "⚠ 鍵・トラスト状態（鍵が未設定です）"
                    } else {
                        "🔐 鍵・トラスト状態（永続鍵）"
                    }),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme.muted_foreground)
                    .child(format!("Holder 鍵: {}", self.form_assist.holder_key_label)),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme.muted_foreground)
                    .child(format!("Issuer 鍵: {}", self.form_assist.issuer_key_label)),
            );
        #[cfg(target_family = "wasm")]
        if self.form_assist.holder_key_missing || self.form_assist.issuer_key_missing {
            let mut key_btns = h_flex().gap(px(4.)).flex_wrap();
            if self.form_assist.holder_key_missing {
                key_btns = key_btns.child(
                    Button::new("ws-vc-load-webcrypto-key")
                        .xsmall()
                        .label("Holder 鍵を作成/読込")
                        .on_click(cx.listener(|_this, _, window, cx| {
                            cx.spawn_in(window, async move |this, cx| {
                                let res = async {
                                    if let Some(info) =
                                        ibis_office_shell::vc_transport::load_webcrypto_key_info(
                                            KeyRole::Holder,
                                        )
                                        .await?
                                    {
                                        Ok(info)
                                    } else {
                                        ibis_office_shell::vc_transport::create_webcrypto_key(
                                            KeyRole::Holder,
                                        )
                                        .await
                                    }
                                }
                                .await;
                                let _ = this.update_in(cx, |ws, _window, cx| {
                                    match res {
                                        Ok((_, thumbprint)) => {
                                            ws.form_assist.holder_key_label = format!(
                                                "{} [{thumbprint}]",
                                                ibis_office_shell::vc_transport::KeyStorageBackend::WebCryptoIndexedDb
                                                    .label_ja()
                                            );
                                            ws.form_assist.holder_key_missing = false;
                                            ws.form_assist.status_message = Some((
                                                format!(
                                                    "WebCrypto 非抽出 Holder 鍵を用意しました [{thumbprint}]"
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
                        })),
                );
            }
            if self.form_assist.issuer_key_missing {
                key_btns = key_btns.child(
                    Button::new("ws-vc-gen-webcrypto-issuer-key")
                        .xsmall()
                        .label("Issuer 鍵を作成/読込")
                        .on_click(cx.listener(|_this, _, window, cx| {
                            cx.spawn_in(window, async move |this, cx| {
                                let res = async {
                                    if let Some(info) =
                                        ibis_office_shell::vc_transport::load_webcrypto_key_info(
                                            KeyRole::Issuer,
                                        )
                                        .await?
                                    {
                                        Ok(info)
                                    } else {
                                        ibis_office_shell::vc_transport::create_webcrypto_key(
                                            KeyRole::Issuer,
                                        )
                                        .await
                                    }
                                }
                                .await;
                                let _ = this.update_in(cx, |ws, _window, cx| {
                                    match res {
                                        Ok((_, thumbprint)) => {
                                            ws.form_assist.issuer_key_label = format!(
                                                "{} [{thumbprint}]",
                                                ibis_office_shell::vc_transport::KeyStorageBackend::WebCryptoIndexedDb
                                                    .label_ja()
                                            );
                                            ws.form_assist.issuer_key_missing = false;
                                            ws.form_assist.status_message = Some((
                                                format!(
                                                    "WebCrypto 非抽出 Issuer 鍵を用意しました [{thumbprint}]"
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
                        })),
                );
            }
            key_card = key_card.child(key_btns);
        }
        #[cfg(not(target_family = "wasm"))]
        if self.form_assist.holder_key_missing || self.form_assist.issuer_key_missing {
            let mut key_btns = h_flex().gap(px(4.)).flex_wrap();
            if self.form_assist.holder_key_missing {
                key_btns = key_btns.child(
                    Button::new("ws-vc-gen-holder-key")
                        .xsmall()
                        .label("Holder 鍵を作成")
                        .on_click(cx.listener(|this, _, _, cx| {
                            match generate_and_save_key(KeyRole::Holder) {
                                Ok(loaded) => {
                                    this.form_assist.refresh_key_badges();
                                    this.form_assist.status_message = Some((
                                        format!(
                                            "永続 Holder 鍵を作成しました ({} [{}])",
                                            loaded.backend.label_ja(),
                                            loaded.thumbprint
                                        ),
                                        false,
                                    ));
                                }
                                Err(err) => {
                                    this.form_assist.status_message = Some((err, true));
                                }
                            }
                            cx.notify();
                        })),
                );
            }
            if self.form_assist.issuer_key_missing {
                key_btns = key_btns.child(
                    Button::new("ws-vc-gen-issuer-key")
                        .xsmall()
                        .label("Issuer 鍵を作成")
                        .on_click(cx.listener(|this, _, _, cx| {
                            match generate_and_save_key(KeyRole::Issuer) {
                                Ok(loaded) => {
                                    this.form_assist.refresh_key_badges();
                                    this.form_assist.status_message = Some((
                                        format!(
                                            "永続発行鍵を作成しました ({} [{}])",
                                            loaded.backend.label_ja(),
                                            loaded.thumbprint
                                        ),
                                        false,
                                    ));
                                }
                                Err(err) => {
                                    this.form_assist.status_message = Some((err, true));
                                }
                            }
                            cx.notify();
                        })),
                );
            }
            key_card = key_card.child(key_btns);
        }
        root = root.child(key_card);

        // 2. Submission Source Selector: Active Sheet vs Vault `.sd-jwt`
        let sd_jwt_creds: Vec<&VaultCredentialSummary> = all_credentials
            .iter()
            .filter(|c| c.format == "sd-jwt")
            .collect();
        let active_sheet_claims_count = self
            .active_editor(cx)
            .and_then(|ed| {
                let e = ed.read(cx);
                (Kind::of(e.presentation()) == Kind::Workbook)
                    .then(|| extract_sheet_claims(e.presentation(), e.current_slide))
                    .flatten()
            })
            .map(|b| b.claims.len())
            .unwrap_or(0);

        let mut source_pills = h_flex().gap(px(4.)).flex_wrap();
        source_pills = source_pills.child(
            div()
                .id("ws-submit-src-sheet")
                .cursor_pointer()
                .px(px(6.))
                .py(px(2.))
                .rounded(px(4.))
                .text_size(px(10.5))
                .when(!using_vault_cred, |d| {
                    d.bg(theme.accent)
                        .text_color(theme.accent_foreground)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(using_vault_cred, |d| {
                    d.bg(theme.muted)
                        .text_color(theme.foreground)
                        .hover(|h| h.bg(theme.secondary))
                })
                .child(format!("開いているシート ({active_sheet_claims_count})"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.select_vault_credential_for_submit(None, cx);
                })),
        );
        for (idx, cred) in sd_jwt_creds.iter().enumerate() {
            let is_sel = self.form_assist.selected_credential_path.as_deref()
                == Some(cred.path.as_str());
            let rel = cred.path.clone();
            let short_name = cred.path.rsplit('/').next().unwrap_or(&cred.path).to_string();
            source_pills = source_pills.child(
                div()
                    .id(SharedString::from(format!("ws-submit-src-cred:{idx}")))
                    .cursor_pointer()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .text_size(px(10.5))
                    .when(is_sel, |d| {
                        d.bg(theme.accent)
                            .text_color(theme.accent_foreground)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!is_sel, |d| {
                        d.bg(theme.muted)
                            .text_color(theme.foreground)
                            .hover(|h| h.bg(theme.secondary))
                    })
                    .child(format!("🛡 {short_name}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_vault_credential_for_submit(Some(rel.clone()), cx);
                    })),
            );
        }

        let mut source_card = v_flex()
            .gap_1()
            .p_2()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("1. 提出する証明書 / シート"),
            )
            .child(source_pills);

        if using_vault_cred {
            if self.form_assist.credential_disclosure_items.is_empty() {
                source_card = source_card.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.muted_foreground)
                        .child("選択的開示クレームはありません（プレーンクレームのみ提示されます）。"),
                );
            } else {
                let mut disc_list = v_flex().gap(px(3.)).pt_1();
                for (idx, (path_str, val_json)) in
                    self.form_assist.credential_disclosure_items.iter().enumerate()
                {
                    let on = self
                        .form_assist
                        .credential_disclosures
                        .get(path_str)
                        .copied()
                        .unwrap_or(true);
                    let toggle_path = path_str.clone();
                    disc_list = disc_list.child(
                        div()
                            .id(SharedString::from(format!("ws-submit-disc:{idx}")))
                            .cursor_pointer()
                            .px(px(6.))
                            .py(px(3.))
                            .rounded(px(4.))
                            .text_size(px(10.5))
                            .truncate()
                            .when(on, |d| {
                                d.bg(Hsla::from(rgb(0xE8F5E9)))
                                    .text_color(rgb(0x1B5E20))
                            })
                            .when(!on, |d| {
                                d.bg(theme.muted).text_color(theme.muted_foreground)
                            })
                            .child(format!(
                                "{} {} = {}",
                                if on { "☑" } else { "☐" },
                                path_str,
                                val_json
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let cur = this
                                    .form_assist
                                    .credential_disclosures
                                    .get(&toggle_path)
                                    .copied()
                                    .unwrap_or(true);
                                this.form_assist
                                    .credential_disclosures
                                    .insert(toggle_path.clone(), !cur);
                                cx.notify();
                            })),
                    );
                }
                source_card = source_card.child(disc_list);
            }
        } else if active_sheet_claims_count == 0 {
            source_card = source_card.child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme.muted_foreground)
                    .child("開いているシートに claim.*/sd.* がありません。Vault の .sd-jwt を選ぶか、シートのデータ > 提出・証明でクレームを設定してください。"),
            );
        }
        root = root.child(source_card);

        // 3. Verifier / OID4VP Request Card
        let mut req_card = v_flex()
            .gap_1()
            .p_2()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("2. 提出先リクエスト (OID4VP)"),
                    )
                    .child(
                        Button::new("ws-submit-new-req")
                            .xsmall()
                            .label("+ 要求作成")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.create_starter_presentation_request(window, cx);
                            })),
                    ),
            );

        if !all_requests.is_empty() {
            let mut req_pills = h_flex().gap(px(4.)).flex_wrap();
            for (idx, req_note) in all_requests.iter().enumerate() {
                let is_sel = self.form_assist.selected_request_path.as_deref()
                    == Some(req_note.path.as_str());
                let rel = req_note.path.clone();
                let full_edit = vault_root.join(&req_note.path);
                req_pills = req_pills.child(
                    div()
                        .id(SharedString::from(format!("ws-submit-req:{idx}")))
                        .cursor_pointer()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .text_size(px(10.5))
                        .when(is_sel, |d| {
                            d.bg(theme.accent)
                                .text_color(theme.accent_foreground)
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(!is_sel, |d| {
                            d.bg(theme.muted)
                                .text_color(theme.foreground)
                                .hover(|h| h.bg(theme.secondary))
                        })
                        .child(req_note.title.clone())
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.modifiers().platform || event.modifiers().control {
                                this.open_path_in_split_pane(full_edit.clone(), window, cx);
                            } else {
                                this.form_assist.selected_request_path = Some(rel.clone());
                                cx.notify();
                            }
                        })),
                );
            }
            req_card = req_card.child(req_pills);
        }

        req_card = req_card.child(Input::new(&self.form_assist.oid4vp_input).xsmall());

        let (active_req, _) = self.active_oid4vp_request(cx);
        let mut can_direct_post = false;
        if let Some(req) = &active_req {
            let uri_badge = match req.response_uri.as_deref() {
                Some(uri) => match validate_direct_post_uri(uri) {
                    Ok(v) if v.is_loopback => {
                        can_direct_post = true;
                        format!("ローカルテスト先: {uri}")
                    }
                    Ok(_) => {
                        can_direct_post = true;
                        format!("HTTPS 送信先: {uri}")
                    }
                    Err(e) => format!("⚠ 送信不可: {e}"),
                },
                None => "response_uri 未指定（コピー提出のみ）".to_string(),
            };
            req_card = req_card
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(format!("aud: {}", req.client_id)),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(if can_direct_post {
                            Hsla::from(rgb(0x1B5E20))
                        } else {
                            theme.muted_foreground
                        })
                        .truncate()
                        .child(uri_badge),
                );
            if !req.requested_claims.is_empty() {
                req_card = req_card
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.foreground)
                            .child(format!("要求項目: {}", req.requested_claims.join(", "))),
                    )
                    .child(
                        Button::new("ws-submit-match-claims")
                            .xsmall()
                            .label("要求項目に開示設定を自動マッチ")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.match_disclosures_to_request(cx);
                            })),
                    );
            }
        }
        root = root.child(req_card);

        // 4. Submit Actions
        let has_source = using_vault_cred || active_sheet_claims_count > 0;
        let busy = self.form_assist.submit_busy;
        let mut submit_actions = h_flex()
            .gap_1()
            .flex_wrap()
            .child(
                Button::new("ws-submit-direct-post")
                    .primary()
                    .xsmall()
                    .label(if busy {
                        "送信中…"
                    } else {
                        "OID4VP 送信 (direct_post)"
                    })
                    .disabled(busy || !can_direct_post || !has_source)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.submit_oid4vp_direct_post(window, cx);
                    })),
            )
            .child(
                Button::new("ws-submit-copy-vp")
                    .xsmall()
                    .label("vp_token をコピー")
                    .disabled(!has_source)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.copy_vp_token_and_record(window, cx);
                    })),
            );
        if !using_vault_cred && active_sheet_claims_count > 0 {
            submit_actions = submit_actions.child(
                Button::new("ws-submit-save-sdjwt")
                    .xsmall()
                    .label("VC (.sd-jwt) を Vault に保存")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.save_sheet_vc_to_vault(window, cx);
                    })),
            );
        }
        submit_actions = submit_actions
            .child(
                Button::new("ws-submit-mobile-import")
                    .xsmall()
                    .label("📱 スマホ / Wallet から取込")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_mobile_vc_import(window, cx);
                    })),
            );
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        {
            submit_actions = submit_actions.child(
                Button::new("ws-submit-card-reader")
                    .xsmall()
                    .label("💳 IC カード読取 (PC/SC)")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.form_assist.card_panel_open = !this.form_assist.card_panel_open;
                        if this.form_assist.card_panel_open
                            && this.form_assist.card_readers.is_empty()
                        {
                            this.refresh_pcsc_readers(cx);
                        } else {
                            cx.notify();
                        }
                    })),
            );
        }
        root = root.child(
            v_flex()
                .gap_1()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("3. 提出・記録 (submissions/)"),
                )
                .child(submit_actions),
        );

        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        if self.form_assist.card_panel_open {
            let cur_kind = self.form_assist.card_kind;
            let mut kind_pills = h_flex().gap(px(4.)).flex_wrap();
            for (idx, kind) in [
                FormAssistCardKind::MyNumber,
                FormAssistCardKind::DriverLicense,
                FormAssistCardKind::Passport,
            ]
            .into_iter()
            .enumerate()
            {
                let active = cur_kind == kind;
                kind_pills = kind_pills.child(
                    div()
                        .id(SharedString::from(format!("ws-card-kind:{idx}")))
                        .cursor_pointer()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .text_size(px(10.5))
                        .when(active, |d| {
                            d.bg(theme.accent)
                                .text_color(theme.accent_foreground)
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(!active, |d| {
                            d.bg(theme.muted)
                                .text_color(theme.foreground)
                                .hover(|h| h.bg(theme.secondary))
                        })
                        .child(kind.label_ja())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.form_assist.card_kind = kind;
                            cx.notify();
                        })),
                );
            }
            let reader_label = self
                .form_assist
                .selected_card_reader
                .clone()
                .unwrap_or_else(|| "リーダー未検出".to_string());
            let mut card_box = v_flex()
                .gap_1()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("💳 IC カード / VC リーダー (PC/SC)"),
                        )
                        .child(
                            Button::new("ws-card-refresh")
                                .xsmall()
                                .label("リーダー再検出")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_pcsc_readers(cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.muted_foreground)
                        .child(format!("検出リーダー: {reader_label}")),
                )
                .child(kind_pills)
                .child(Input::new(&self.form_assist.card_pin1_input).small());
            if matches!(
                cur_kind,
                FormAssistCardKind::DriverLicense | FormAssistCardKind::Passport
            ) {
                card_box = card_box.child(Input::new(&self.form_assist.card_pin2_input).small());
            }
            if matches!(cur_kind, FormAssistCardKind::Passport) {
                card_box = card_box.child(Input::new(&self.form_assist.card_expiry_input).small());
            }
            card_box = card_box.child(
                h_flex().gap(px(6.)).child(
                    Button::new("ws-card-read")
                        .xsmall()
                        .primary()
                        .label(if self.form_assist.card_busy {
                            "読み取り中…"
                        } else {
                            "読み取って VC (.sd-jwt) 保存"
                        })
                        .disabled(self.form_assist.card_busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.read_ic_card_and_save_vc(window, cx);
                        })),
                ),
            );
            root = root.child(card_box);
        }

        root
    }

}
