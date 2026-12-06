// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl SoraneWorkspace {
    pub(crate) fn render_form_assist_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut root = v_flex().gap_2().w_full();

        let workbook_open = self.active_editor(cx).is_some_and(|editor| {
            let editor = editor.read(cx);
            editor.has_document && editor.format.kind() == Kind::Workbook
        });
        root = root.child(
            v_flex().gap_1().p_2().rounded(px(6.)).border_1().border_color(theme.border)
                .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).child("申請テンプレート"))
                .child(div().text_xs().text_color(theme.muted_foreground).child(
                    if workbook_open {
                        "現在のシートから入力欄の候補を拾います。原本と照合し、抜けている欄や必須条件、添付書類の案内を補ってください。"
                    } else {
                        "Excel を開いて下書きを作成できます。編集済みの .procedure.md は soraneSend で読み込みます。"
                    },
                ))
                .when(workbook_open, |card| card.child(
                    Button::new("ws-procedure-draft").primary().xsmall().label("申請テンプレートの下書きを作成…")
                        .on_click(cx.listener(|this, _, window, cx| this.create_procedure_draft(window, cx))),
                ))
                .child(Button::new("ws-procedure-import").xsmall().label("soraneSend の読み込み画面を開く ↗")
                    .on_click(cx.listener(|_, _, _, cx| {
                        ibis_office_shell::external::open_url("https://send.sorane.dev/app/#procedure-template", cx);
                    })))
                .when_some(self.form_assist.procedure_error.clone(), |card, error| {
                    card.child(div().text_xs().text_color(rgb(0xC62828)).child(error))
                }),
        );

        let Some(vault) = &self.vault else {
            return root
                .child(
                    div()
                        .p_2()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.background)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Vault フォルダを開くと、Excel / Word / Markdown / PDF のフォーム自動入力、OID4VP 提出、および保有 VC の一括検証・BI 集計ができます。"),
                )
                .child(
                    Button::new("ws-form-open-vault")
                        .primary()
                        .xsmall()
                        .label("Vault フォルダを開く…")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.pick_vault_folder(window, cx);
                        })),
                )
                .into_any_element();
        };

        let all_profiles = vault.vault_profiles();
        let all_credentials = vault.vault_credentials();
        let all_extracted = vault.vault_extracted_sources();
        let all_mappings = vault.vault_form_mappings();
        let all_requests = vault.vault_presentation_requests();

        // 3-Mode switcher: 入力 (Fill) | 提出 (Submit) | 検証 (Verify)
        let mode = self.form_assist.mode;
        root = root.child(
            h_flex()
                .gap(px(4.))
                .w_full()
                .child(
                    div()
                        .id("ws-form-mode-fill")
                        .flex_1()
                        .cursor_pointer()
                        .px(px(6.))
                        .py(px(4.))
                        .rounded(px(5.))
                        .text_size(px(11.))
                        .text_center()
                        .when(mode == FormAssistMode::Fill, |d| {
                            d.bg(theme.accent)
                                .text_color(theme.accent_foreground)
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(mode != FormAssistMode::Fill, |d| {
                            d.bg(theme.muted)
                                .text_color(theme.muted_foreground)
                                .hover(|h| h.bg(theme.secondary))
                        })
                        .child("📝 入力")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.form_assist.mode = FormAssistMode::Fill;
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id("ws-form-mode-submit")
                        .flex_1()
                        .cursor_pointer()
                        .px(px(6.))
                        .py(px(4.))
                        .rounded(px(5.))
                        .text_size(px(11.))
                        .text_center()
                        .when(mode == FormAssistMode::Submit, |d| {
                            d.bg(theme.accent)
                                .text_color(theme.accent_foreground)
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(mode != FormAssistMode::Submit, |d| {
                            d.bg(theme.muted)
                                .text_color(theme.muted_foreground)
                                .hover(|h| h.bg(theme.secondary))
                        })
                        .child("🛡 提出")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.form_assist.mode = FormAssistMode::Submit;
                            this.form_assist.refresh_key_badges();
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id("ws-form-mode-verify")
                        .flex_1()
                        .cursor_pointer()
                        .px(px(6.))
                        .py(px(4.))
                        .rounded(px(5.))
                        .text_size(px(11.))
                        .text_center()
                        .when(mode == FormAssistMode::Verify, |d| {
                            d.bg(theme.accent)
                                .text_color(theme.accent_foreground)
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(mode != FormAssistMode::Verify, |d| {
                            d.bg(theme.muted)
                                .text_color(theme.muted_foreground)
                                .hover(|h| h.bg(theme.secondary))
                        })
                        .child("✅ 検証")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.form_assist.mode = FormAssistMode::Verify;
                            cx.notify();
                        })),
                ),
        );

        // Structured-preview reverse link card whenever a Vault `.sd-jwt` / `.mdoc` tab is active
        if let Some(active_cred) = self.active_tab_vault_credential(all_credentials) {
            let cred_path = active_cred.path.clone();
            let is_sd_jwt = active_cred.format == "sd-jwt";
            let has_fillable = self.has_open_fillable_tab();
            let mut rev_actions = h_flex().gap_1().flex_wrap().pt_1();
            if has_fillable {
                rev_actions = rev_actions.child(
                    Button::new("ws-cred-use-for-sheet")
                        .primary()
                        .xsmall()
                        .label("開いているフォームへ入力に使う")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.form_assist.mode = FormAssistMode::Fill;
                            if this.focus_first_open_fillable_tab(window, cx) {
                                this.form_assist.status_message = Some((
                                    "開いているフォームに切り替えました。保有 VC の値が優先候補として表示されます。"
                                        .into(),
                                    false,
                                ));
                            }
                            cx.notify();
                        })),
                );
            }
            if is_sd_jwt {
                let cred_for_submit = cred_path.clone();
                rev_actions = rev_actions.child(
                    Button::new("ws-cred-present-oid4vp")
                        .xsmall()
                        .label("OID4VP で提示する")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.form_assist.mode = FormAssistMode::Submit;
                            this.form_assist.refresh_key_badges();
                            this.select_vault_credential_for_submit(
                                Some(cred_for_submit.clone()),
                                cx,
                            );
                        })),
                );
            }
            root = root.child(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(Hsla::from(rgb(0x2E7D32)))
                    .bg(Hsla::from(rgb(0xF1F8E9)))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0x1B5E20))
                            .child(format!("🛡 表示中の VC [{}]", active_cred.format)),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(0x2E7D32))
                            .truncate()
                            .child(format!(
                                "{} · ダイジェスト {}/{} · {}",
                                active_cred.vct_or_doctype,
                                active_cred.digests_verified,
                                active_cred.digests_total,
                                active_cred.sig_status
                            )),
                    )
                    .child(rev_actions),
            );
        }

        match mode {
            FormAssistMode::Fill => {
                root = self.render_fill_mode(
                    root,
                    vault.root(),
                    all_profiles,
                    all_credentials,
                    all_extracted,
                    all_mappings,
                    cx,
                );
            }
            FormAssistMode::Submit => {
                root = self.render_submit_mode(root, vault.root(), all_credentials, all_requests, cx);
            }
            FormAssistMode::Verify => {
                root = self.render_verify_mode(root, vault.root(), all_credentials, all_requests, cx);
            }
        }

        if let Some((msg, is_err)) = &self.form_assist.status_message {
            root = root.child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(if *is_err {
                        rgb(0xC62828)
                    } else {
                        rgb(0x2E7D32)
                    })
                    .child(msg.clone()),
            );
        }

        if let Some(receipt_path) = &self.form_assist.last_receipt_path {
            let open_path = receipt_path.clone();
            let name = receipt_path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            root = root.child(
                Button::new("ws-form-open-last-receipt")
                    .xsmall()
                    .label(format!("提出記録を開く: {name}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_path_in_split_pane(open_path.clone(), window, cx);
                    })),
            );
        }

        root.into_any_element()
    }

    pub(super) fn append_field_plan_cards(&self, mut root: Div, eval: &FormEvaluation, cx: &App) -> Div {
        let theme = cx.theme().clone();
        for (idx, field) in eval.fields.iter().enumerate() {
            let status_label = match field.status {
                FieldStatus::Ready => "入力候補",
                FieldStatus::Occupied => "入力済み",
                FieldStatus::MissingSource => "手入力 / 未取得",
                FieldStatus::BlockedTarget => "保護・不可",
                FieldStatus::UnsupportedValue => "形式不一致",
            };
            let prov_badge = match &field.provenance {
                Some(FieldProvenance::Credential {
                    format,
                    verified_digests,
                    ..
                }) => {
                    let mark = if *verified_digests { "🛡" } else { "⚠" };
                    Some((format!("VC:{format} {mark}"), rgb(0x1B5E20), rgb(0xE8F5E9)))
                }
                Some(FieldProvenance::ExtractedDocument {
                    format,
                    spec_title,
                    trust,
                    ..
                }) => {
                    let label = if *trust == TrustLevel::DocSignedUnchecked {
                        format!("📄 {format}(署名未検証):{spec_title}")
                    } else {
                        format!("📄 {format}:{spec_title}")
                    };
                    Some((label, rgb(0x00695C), rgb(0xE0F2F1)))
                }
                Some(FieldProvenance::Profile { title, .. }) => {
                    Some((format!("Vault:{title}"), rgb(0x0D47A1), rgb(0xE3F2FD)))
                }
                Some(FieldProvenance::DefaultValue) => {
                    Some(("既定値".to_string(), rgb(0x4E342E), rgb(0xEFEBE9)))
                }
                None => None,
            };

            let mut card = v_flex()
                .id(SharedString::from(format!("ws-form-field:{idx}")))
                .p(px(6.))
                .gap(px(3.))
                .rounded(px(5.))
                .border_1()
                .border_color(if field.exceeds_max_chars {
                    Hsla::from(rgb(0xD32F2F))
                } else {
                    theme.border
                })
                .bg(theme.background)
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .truncate()
                                .child(format!(
                                    "{}{} ({})",
                                    field.label,
                                    if field.required { " *" } else { "" },
                                    field.target_summary
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(theme.muted_foreground)
                                .child(status_label),
                        ),
                );

            if let Some((badge_text, fg, bg)) = prov_badge {
                card = card.child(
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(3.))
                        .bg(bg)
                        .text_size(px(10.))
                        .text_color(fg)
                        .child(badge_text),
                );
            }

            if !field.current_display.is_empty() {
                card = card.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(format!("現在: {}", field.current_display)),
                );
            }
            if let Some(proposed) = &field.proposed_display {
                card = card.child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .truncate()
                        .child(format!("候補: {proposed}")),
                );
            }
            if let Some(limit) = field.max_chars {
                card = card.child(
                    div()
                        .text_size(px(10.))
                        .text_color(if field.exceeds_max_chars {
                            Hsla::from(rgb(0xC62828))
                        } else {
                            theme.muted_foreground
                        })
                        .child(format!("文字数: {} / {limit}", field.char_count)),
                );
            }
            root = root.child(card);
        }
        root
    }

    pub(super) fn append_vault_assets_overview(
        &self,
        mut root: Div,
        vault_root: &std::path::Path,
        all_profiles: &[VaultProfile],
        all_credentials: &[VaultCredentialSummary],
        all_extracted: &[VaultExtractedSource],
        all_mappings: &[FormMapping],
        hint: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        root = root.child(
            div()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(hint.to_string()),
        );

        if !all_profiles.is_empty() {
            root = root.child(
                div()
                    .px_1()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child("プロフィール（クリックで開く）"),
            );
            for (idx, prof) in all_profiles.iter().enumerate() {
                let full = vault_root.join(&prof.path);
                root = root.child(
                    div()
                        .id(SharedString::from(format!("ws-form-asset-prof:{idx}")))
                        .cursor_pointer()
                        .px(px(6.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .hover(|h| h.bg(theme.secondary))
                        .text_xs()
                        .child(format!("{}（{} 項目）", prof.title, prof.fields.len()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_path_in_active_pane(full.clone(), window, cx);
                        })),
                );
            }
        }

        if !all_credentials.is_empty() {
            root = root.child(
                div()
                    .px_1()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child("保有 VC（.sd-jwt / .mdoc）"),
            );
            for (idx, cred) in all_credentials.iter().enumerate() {
                let full = vault_root.join(&cred.path);
                root = root.child(
                    div()
                        .id(SharedString::from(format!("ws-form-asset-cred:{idx}")))
                        .cursor_pointer()
                        .px(px(6.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .hover(|h| h.bg(theme.secondary))
                        .text_xs()
                        .child(format!(
                            "🛡 [{}] {}（{} クレーム）",
                            cred.format,
                            cred.path,
                            cred.claims.len()
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_path_in_active_pane(full.clone(), window, cx);
                        })),
                );
            }
        }

        if !all_extracted.is_empty() {
            root = root.child(
                div()
                    .px_1()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child("抽出証憑（XML / XLSX / PDF）"),
            );
            for (idx, ext) in all_extracted.iter().enumerate() {
                let full = vault_root.join(&ext.path);
                let trust_note = if ext.trust == TrustLevel::DocSignedUnchecked {
                    "・署名未検証"
                } else {
                    ""
                };
                root = root.child(
                    div()
                        .id(SharedString::from(format!("ws-form-asset-ext:{idx}")))
                        .cursor_pointer()
                        .px(px(6.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .hover(|h| h.bg(theme.secondary))
                        .text_xs()
                        .child(format!(
                            "📄 [{}] {}（{}・{} 項目{}）",
                            ext.format_label(),
                            ext.path,
                            ext.spec_title,
                            ext.flat_fields.len(),
                            trust_note
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_path_in_active_pane(full.clone(), window, cx);
                        })),
                );
            }
        }

        if !all_mappings.is_empty() {
            root = root.child(
                div()
                    .px_1()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child("フォーム対応表（forms/）"),
            );
            for (idx, map) in all_mappings.iter().enumerate() {
                let full = vault_root.join(&map.path);
                root = root.child(
                    div()
                        .id(SharedString::from(format!("ws-form-asset-map:{idx}")))
                        .cursor_pointer()
                        .px(px(6.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .hover(|h| h.bg(theme.secondary))
                        .text_xs()
                        .child(format!("{}（{} 項目）", map.title, map.fields.len()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_path_in_active_pane(full.clone(), window, cx);
                        })),
                );
            }
        }
        root
    }

}
