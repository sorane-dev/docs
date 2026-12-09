// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl SoraneWorkspace {
    pub(super) fn render_fill_mode(
        &self,
        mut root: Div,
        vault_root: &std::path::Path,
        all_profiles: &[VaultProfile],
        all_credentials: &[VaultCredentialSummary],
        all_extracted: &[VaultExtractedSource],
        all_mappings: &[FormMapping],
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();

        // Asset summary strip
        root = root.child(
            h_flex()
                .gap(px(6.))
                .flex_wrap()
                .items_center()
                .px_1()
                .child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(theme.muted)
                        .text_size(px(10.5))
                        .text_color(theme.foreground)
                        .child(format!("プロフィール {}", all_profiles.len())),
                )
                .child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(theme.muted)
                        .text_size(px(10.5))
                        .text_color(theme.foreground)
                        .child(format!("保有 VC {}", all_credentials.len())),
                )
                .child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(theme.muted)
                        .text_size(px(10.5))
                        .text_color(theme.foreground)
                        .child(format!("抽出証憑 {}", all_extracted.len())),
                )
                .child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(theme.muted)
                        .text_size(px(10.5))
                        .text_color(theme.foreground)
                        .child(format!("対応表 {}", all_mappings.len())),
                ),
        );

        // Starter profile creation buttons when no profile exists yet
        if all_profiles.is_empty() {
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
                            .child("まずはプロフィールを作成"),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child("自社や個人の基本情報を Vault に置くと、Excel / Word / Markdown / PDF フォームへ 1 クリック入力できます。"),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .flex_wrap()
                            .pt_1()
                            .child(
                                Button::new("ws-form-create-company-profile")
                                    .primary()
                                    .xsmall()
                                    .label("+ 自社プロフィール")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.create_starter_profile("organization", window, cx);
                                    })),
                            )
                            .child(
                                Button::new("ws-form-create-person-profile")
                                    .xsmall()
                                    .label("+ 個人プロフィール")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.create_starter_profile("person", window, cx);
                                    })),
                            ),
                    ),
            );
        } else {
            let mut pill_row = h_flex().gap(px(4.)).flex_wrap().items_center();
            let all_selected = self.form_assist.selected_profile_path.is_none();
            pill_row = pill_row.child(
                div()
                    .id("ws-form-prof-all")
                    .cursor_pointer()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .text_size(px(10.5))
                    .when(all_selected, |d| {
                        d.bg(theme.accent)
                            .text_color(theme.accent_foreground)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!all_selected, |d| {
                        d.bg(theme.muted)
                            .text_color(theme.muted_foreground)
                            .hover(|h| h.bg(theme.secondary))
                    })
                    .child("すべて")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.form_assist.selected_profile_path = None;
                        cx.notify();
                    })),
            );
            for (idx, prof) in all_profiles.iter().enumerate() {
                let is_sel = self.form_assist.selected_profile_path.as_deref()
                    == Some(prof.path.as_str());
                let path_for_select = prof.path.clone();
                let full_for_edit = vault_root.join(&prof.path);
                pill_row = pill_row.child(
                    div()
                        .id(SharedString::from(format!("ws-form-prof:{idx}")))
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
                        .child(prof.title.clone())
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.modifiers().platform || event.modifiers().control {
                                this.open_path_in_split_pane(full_for_edit.clone(), window, cx);
                            } else {
                                this.form_assist.selected_profile_path =
                                    Some(path_for_select.clone());
                                cx.notify();
                            }
                        })),
                );
            }
            root = root.child(pill_row);
        }

        let active_editor = self.active_editor(cx);
        let active_kind = active_editor
            .as_ref()
            .map(|ed| ed.read(cx).format.kind());
        let selected_profiles = self.selected_profiles(all_profiles);
        let cred_refs: Vec<&VaultCredentialSummary> = all_credentials.iter().collect();
        let extracted_refs: Vec<&VaultExtractedSource> = all_extracted.iter().collect();
        let today = current_date_ymd();
        let allow_overwrite = self.form_assist.allow_overwrite;

        match (active_kind, active_editor) {
            (Some(Kind::Workbook), Some(editor)) => {
                let (resolved, evaluation_opt) = {
                    let ed = editor.read(cx);
                    let slide = ed.current_slide;
                    let resolved = self.resolve_active_sheet_mapping(ed.presentation(), slide);
                    let eval = match &resolved {
                        ResolvedSheetMapping::Vault(m)
                        | ResolvedSheetMapping::Synthesized(m)
                        | ResolvedSheetMapping::HeuristicDraft(m) => {
                            Some(evaluate_form_mapping_with_sources(
                                ed.presentation(),
                                slide,
                                m,
                                &selected_profiles,
                                &cred_refs,
                                &extracted_refs,
                                today.as_deref(),
                            ))
                        }
                        ResolvedSheetMapping::None => None,
                    };
                    (resolved, eval)
                };

                match (&resolved, evaluation_opt) {
                    (ResolvedSheetMapping::None, _) => {
                        root = root.child(
                            div()
                                .p_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.background)
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("このシートに一致するフォーム対応表・名前付きセル・標準見出しが見つかりませんでした。forms/*.form-map.md を作成するか、セルに名前（または見出し）を付けてください。"),
                        );
                    }
                    (mode, Some(eval)) => {
                        let (mapping_title, mode_badge, edit_vault_path, is_draft) = match mode {
                            ResolvedSheetMapping::Vault(m) => (
                                m.title.clone(),
                                "Vault 対応表",
                                Some(vault_root.join(&m.path)),
                                false,
                            ),
                            ResolvedSheetMapping::Synthesized(m) => {
                                (m.title.clone(), "名前付きセル", None, false)
                            }
                            ResolvedSheetMapping::HeuristicDraft(m) => {
                                (m.title.clone(), "見出し自動検出", None, true)
                            }
                            ResolvedSheetMapping::None => unreachable!(),
                        };

                        let mut header_card = v_flex()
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
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(mapping_title),
                                    )
                                    .child(
                                        div()
                                            .px(px(5.))
                                            .py(px(1.))
                                            .rounded(px(4.))
                                            .bg(theme.muted)
                                            .text_size(px(10.))
                                            .text_color(theme.muted_foreground)
                                            .child(mode_badge),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme.muted_foreground)
                                    .child(format!(
                                        "入力候補 {} · 入力済み {} · VC由来 {} 件",
                                        eval.ready_count, eval.occupied_count, eval.vc_backed_count
                                    )),
                            );

                        if eval.missing_required_count > 0 || eval.overflow_count > 0 {
                            header_card = header_card.child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(rgb(0xC62828))
                                    .child(format!(
                                        "要確認: 必須未入力 {} · 字数超過 {}",
                                        eval.missing_required_count, eval.overflow_count
                                    )),
                            );
                        }

                        let applicable = eval.ready_count
                            + if allow_overwrite {
                                eval.occupied_count
                            } else {
                                0
                            };
                        let mut action_row = h_flex().gap_1().flex_wrap().pt_1().child(
                            Button::new("ws-form-apply-all")
                                .primary()
                                .xsmall()
                                .label(format!("一括適用 ({applicable} 件)"))
                                .disabled(applicable == 0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.apply_form_assist_to_active_sheet(cx);
                                })),
                        );
                        if eval.occupied_count > 0 {
                            action_row = action_row.child(
                                Button::new("ws-form-toggle-overwrite")
                                    .xsmall()
                                    .label(if allow_overwrite {
                                        "上書き: ON"
                                    } else {
                                        "上書き: OFF"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.form_assist.allow_overwrite =
                                            !this.form_assist.allow_overwrite;
                                        cx.notify();
                                    })),
                            );
                        }
                        if is_draft {
                            action_row = action_row.child(
                                Button::new("ws-form-save-draft-map")
                                    .xsmall()
                                    .label("対応表を Vault に保存")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_inferred_form_mapping(window, cx);
                                    })),
                            );
                        } else if let Some(map_path) = edit_vault_path {
                            action_row = action_row.child(
                                Button::new("ws-form-edit-map")
                                    .xsmall()
                                    .label("対応表を編集")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_path_in_split_pane(map_path.clone(), window, cx);
                                    })),
                            );
                        }
                        action_row = action_row.child(
                            Button::new("ws-form-goto-submit")
                                .xsmall()
                                .label("提出へ進む →")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.form_assist.mode = FormAssistMode::Submit;
                                    this.form_assist.refresh_key_badges();
                                    cx.notify();
                                })),
                        );
                        header_card = header_card.child(action_row);
                        root = root.child(header_card);
                        root = self.append_field_plan_cards(root, &eval, cx);
                    }
                    _ => {}
                }
            }
            (Some(Kind::Document), Some(editor)) => {
                let (is_md, doc_title, eval_opt) = {
                    let ed = editor.read(cx);
                    let is_md = is_markdown_path(ed.file_path().as_deref());
                    let title = ed
                        .file_name
                        .clone()
                        .unwrap_or_else(|| SharedString::from("文書フォーム"));
                    let eval = ed.presentation().flow.as_ref().and_then(|flow| {
                        let (targets, eval) = evaluate_flow_form_with_sources(
                            flow,
                            &selected_profiles,
                            &cred_refs,
                            &extracted_refs,
                            today.as_deref(),
                        );
                        (!targets.is_empty()).then_some(eval)
                    });
                    (is_md, title, eval)
                };

                if let Some(eval) = eval_opt {
                    let badge = if is_md {
                        "Markdown {{form:*}}"
                    } else {
                        "DOCX フォーム欄"
                    };
                    let applicable = eval.ready_count
                        + if allow_overwrite {
                            eval.occupied_count
                        } else {
                            0
                        };
                    let mut action_row = h_flex().gap_1().flex_wrap().pt_1().child(
                        Button::new("ws-form-apply-doc")
                            .primary()
                            .xsmall()
                            .label(format!("文書へ一括適用 ({applicable} 件)"))
                            .disabled(applicable == 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.apply_form_assist_to_active_document(cx);
                            })),
                    );
                    if eval.occupied_count > 0 {
                        action_row = action_row.child(
                            Button::new("ws-form-doc-toggle-overwrite")
                                .xsmall()
                                .label(if allow_overwrite {
                                    "上書き: ON"
                                } else {
                                    "上書き: OFF"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.form_assist.allow_overwrite =
                                        !this.form_assist.allow_overwrite;
                                    cx.notify();
                                })),
                        );
                    }
                    let mut header_card = v_flex()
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
                                .gap_1()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .truncate()
                                        .child(doc_title),
                                )
                                .child(
                                    div()
                                        .px(px(5.))
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .bg(theme.muted)
                                        .text_size(px(10.))
                                        .text_color(theme.muted_foreground)
                                        .child(badge),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "入力候補 {} · 入力済み {} · VC由来 {} 件",
                                    eval.ready_count, eval.occupied_count, eval.vc_backed_count
                                )),
                        )
                        .child(action_row);
                    if eval.overflow_count > 0 {
                        header_card = header_card.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(rgb(0xC62828))
                                .child(format!("要確認: 字数超過 {} 件", eval.overflow_count)),
                        );
                    }
                    root = root.child(header_card);
                    root = self.append_field_plan_cards(root, &eval, cx);
                } else {
                    root = self.append_vault_assets_overview(
                        root,
                        vault_root,
                        all_profiles,
                        all_credentials,
                        all_extracted,
                        all_mappings,
                        "Excel (.xlsx) / Word (.docx) フォーム / Markdown ({{form:キー名}}) / 入力可能 PDF を開くと、プロフィール・保有 VC・抽出証憑（XML/XLSX/PDF）から自動で入力候補が表示されます。",
                        cx,
                    );
                }
            }
            (Some(Kind::Pdf), Some(editor)) => {
                #[cfg(not(target_family = "wasm"))]
                let pdf_inspected = self.active_tab_path().map(|pdf_path| {
                    let title = pdf_path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    let inspected = self.inspect_active_pdf_cached(&pdf_path);
                    (title, inspected)
                });
                #[cfg(target_family = "wasm")]
                let pdf_inspected = {
                    let ed = editor.read(cx);
                    ed.presentation().pdf_bytes.clone().map(|pdf_bytes| {
                        let title = ed
                            .file_name
                            .as_ref()
                            .map(|n| n.to_string())
                            .filter(|n| !n.is_empty())
                            .unwrap_or_else(|| "form.pdf".to_string());
                        let inspected = self.inspect_pdf_bytes_cached(&pdf_bytes);
                        (title, inspected)
                    })
                };
                #[cfg(not(target_family = "wasm"))]
                let _ = editor;
                if let Some((title, inspected)) = pdf_inspected {
                    match inspected {
                        Ok((is_pdfa2b, targets)) if !targets.is_empty() => {
                            let eval = evaluate_pdf_form_with_sources(
                                &targets,
                                &selected_profiles,
                                &cred_refs,
                                &extracted_refs,
                                today.as_deref(),
                            );
                            let badge = if is_pdfa2b {
                                "PDF/A-2b AcroForm"
                            } else {
                                "PDF AcroForm"
                            };
                            let applicable = eval.ready_count
                                + if allow_overwrite {
                                    eval.occupied_count
                                } else {
                                    0
                                };
                            let mut action_row = h_flex().gap_1().flex_wrap().pt_1().child(
                                Button::new("ws-form-apply-pdf")
                                    .primary()
                                    .xsmall()
                                    .label(format!("記入済み PDF を保存 ({applicable} 件)"))
                                    .disabled(applicable == 0)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.apply_form_assist_to_active_pdf(window, cx);
                                    })),
                            );
                            if eval.occupied_count > 0 {
                                action_row = action_row.child(
                                    Button::new("ws-form-pdf-toggle-overwrite")
                                        .xsmall()
                                        .label(if allow_overwrite {
                                            "上書き: ON"
                                        } else {
                                            "上書き: OFF"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.form_assist.allow_overwrite =
                                                !this.form_assist.allow_overwrite;
                                            cx.notify();
                                        })),
                                );
                            }
                            let mut header_card = v_flex()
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
                                        .gap_1()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .truncate()
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .px(px(5.))
                                                .py(px(1.))
                                                .rounded(px(4.))
                                                .bg(theme.muted)
                                                .text_size(px(10.))
                                                .text_color(theme.muted_foreground)
                                                .child(badge),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(theme.muted_foreground)
                                        .child(format!(
                                            "入力候補 {} · 入力済み {} · VC {} · 証憑 {} 件",
                                            eval.ready_count,
                                            eval.occupied_count,
                                            eval.vc_backed_count,
                                            eval.extracted_backed_count
                                        )),
                                )
                                .child(action_row);
                            if eval.overflow_count > 0 {
                                header_card = header_card.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(rgb(0xC62828))
                                        .child(format!(
                                            "要確認: /MaxLen 字数超過 {} 件",
                                            eval.overflow_count
                                        )),
                                );
                            }
                            root = root.child(header_card);
                            root = self.append_field_plan_cards(root, &eval, cx);
                        }
                        _ => {
                            root = self.append_vault_assets_overview(
                                root,
                                vault_root,
                                all_profiles,
                                all_credentials,
                                all_extracted,
                                all_mappings,
                                "この PDF には編集可能な AcroForm テキスト欄が見つかりませんでした。フォーム付き PDF / Excel / Word / Markdown を開くと自動入力できます。",
                                cx,
                            );
                        }
                    }
                }
            }
            _ => {
                root = self.append_vault_assets_overview(
                    root,
                    vault_root,
                    all_profiles,
                    all_credentials,
                    all_extracted,
                    all_mappings,
                    "Excel (.xlsx) / Word (.docx) フォーム / Markdown ({{form:キー名}}) / 入力可能 PDF を開くと、プロフィール・保有 VC・抽出証憑（XML/XLSX/PDF）から自動で入力候補が表示されます。",
                    cx,
                );
            }
        }

        root
    }

}
