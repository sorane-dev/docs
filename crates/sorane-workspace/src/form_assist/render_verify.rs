// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl SoraneWorkspace {
    pub(super) fn render_verify_mode(
        &self,
        mut root: Div,
        vault_root: &std::path::Path,
        all_credentials: &[VaultCredentialSummary],
        all_requests: &[PresentationRequestNote],
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();

        // 1. Batch Verification Policy Card
        let mut policy_pills = h_flex().gap(px(4.)).flex_wrap();
        let all_policy_sel = self.form_assist.verifier_request_path.is_none();
        policy_pills = policy_pills.child(
            div()
                .id("ws-verify-pol-all")
                .cursor_pointer()
                .px(px(6.))
                .py(px(2.))
                .rounded(px(4.))
                .text_size(px(10.5))
                .when(all_policy_sel, |d| {
                    d.bg(theme.accent)
                        .text_color(theme.accent_foreground)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!all_policy_sel, |d| {
                    d.bg(theme.muted)
                        .text_color(theme.foreground)
                        .hover(|h| h.bg(theme.secondary))
                })
                .child("全件チェック")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.form_assist.verifier_request_path = None;
                    cx.notify();
                })),
        );
        for (idx, req_note) in all_requests.iter().enumerate() {
            let is_sel = self.form_assist.verifier_request_path.as_deref()
                == Some(req_note.path.as_str());
            let rel = req_note.path.clone();
            policy_pills = policy_pills.child(
                div()
                    .id(SharedString::from(format!("ws-verify-pol:{idx}")))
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.form_assist.verifier_request_path = Some(rel.clone());
                        cx.notify();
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
                        .child(format!(
                            "受領 VC 一括検証（対象 {} 件）",
                            all_credentials.len()
                        )),
                )
                .child(policy_pills)
                .child(Input::new(&self.form_assist.verifier_jwk_input).xsmall())
                .child(
                    Button::new("ws-verify-run-batch")
                        .primary()
                        .xsmall()
                        .label("Vault 内 VC を一括検証")
                        .disabled(all_credentials.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.run_vault_batch_verify(cx);
                        })),
                ),
        );

        // 2. Results KPI + BI Export Card
        if let Some(report) = &self.form_assist.last_verify_report {
            let json_for_copy = render_batch_verify_json(report);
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
                            .child(format!("検証サマリー（{}）", report.policy_label)),
                    )
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .flex_wrap()
                            .child(
                                div()
                                    .px(px(5.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(rgb(0xE8F5E9))
                                    .text_size(px(10.))
                                    .text_color(rgb(0x1B5E20))
                                    .child(format!("検証済 {}", report.verified_count)),
                            )
                            .child(
                                div()
                                    .px(px(5.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(rgb(0xE3F2FD))
                                    .text_size(px(10.))
                                    .text_color(rgb(0x0D47A1))
                                    .child(format!("ダイジェストOK {}", report.unchecked_ok_count)),
                            )
                            .child(
                                div()
                                    .px(px(5.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(rgb(0xFFF8E1))
                                    .text_size(px(10.))
                                    .text_color(rgb(0x8A5A00))
                                    .child(format!("要確認 {}", report.needs_review_count)),
                            )
                            .child(
                                div()
                                    .px(px(5.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(rgb(0xFFEBEE))
                                    .text_size(px(10.))
                                    .text_color(rgb(0xC62828))
                                    .child(format!("無効 {}", report.invalid_count)),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .flex_wrap()
                            .pt_1()
                            .child(
                                Button::new("ws-verify-export-sheet")
                                    .primary()
                                    .xsmall()
                                    .label("BI シート (.sheet.md) 展開")
                                    .disabled(report.items.is_empty())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.export_batch_verify_sheet_md(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("ws-verify-export-csv")
                                    .xsmall()
                                    .label("CSV 保存")
                                    .disabled(report.items.is_empty())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.export_batch_verify_csv(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("ws-verify-copy-json")
                                    .xsmall()
                                    .label("JSON コピー")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            json_for_copy.clone(),
                                        ));
                                        this.form_assist.status_message = Some((
                                            "検証結果 JSON をクリップボードにコピーしました。"
                                                .into(),
                                            false,
                                        ));
                                        cx.notify();
                                    })),
                            ),
                    ),
            );

            // 3. Per-credential verdict cards
            for (idx, item) in report.items.iter().enumerate() {
                let (fg, bg) = match item.verdict {
                    VerifyVerdict::Verified => (rgb(0x1B5E20), rgb(0xE8F5E9)),
                    VerifyVerdict::DigestsOkUncheckedSig => (rgb(0x0D47A1), rgb(0xE3F2FD)),
                    VerifyVerdict::NeedsReview => (rgb(0x8A5A00), rgb(0xFFF8E1)),
                    VerifyVerdict::Invalid => (rgb(0xC62828), rgb(0xFFEBEE)),
                };
                let full_path = vault_root.join(&item.path);
                let mut card = v_flex()
                    .id(SharedString::from(format!("ws-verify-item:{idx}")))
                    .cursor_pointer()
                    .p(px(6.))
                    .gap(px(2.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .hover(|h| h.bg(theme.secondary))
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
                                    .child(item.path.clone()),
                            )
                            .child(
                                div()
                                    .px(px(5.))
                                    .py(px(1.))
                                    .rounded(px(3.))
                                    .bg(bg)
                                    .text_size(px(9.5))
                                    .text_color(fg)
                                    .child(item.verdict.label_ja()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(format!(
                                "[{}] {} · ダイジェスト {}/{} · クレーム {}",
                                item.format,
                                item.issuer.as_deref().unwrap_or("(発行者なし)"),
                                item.digests_verified,
                                item.digests_total,
                                item.claims.len()
                            )),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_path_in_split_pane(full_path.clone(), window, cx);
                    }));

                if !item.issues.is_empty() {
                    card = card.child(
                        div()
                            .text_size(px(10.))
                            .text_color(fg)
                            .child(item.issues.join(" / ")),
                    );
                }
                root = root.child(card);
            }
        } else if all_credentials.is_empty() {
            root = root.child(
                div()
                    .p_2()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Vault 内に .sd-jwt または .mdoc ファイルがありません。受領した証明書を credentials/ 等に配置すると一括検証・BI シート展開できます。"),
            );
        }

        root
    }
}
