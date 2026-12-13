// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! `SoraneWorkspace`: Obsidian-style desktop workspace shell hosting one or more
use super::*;

impl SoraneWorkspace {
    pub(super) fn render_right_sidebar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.right_sidebar_open {
            return None;
        }
        let theme = cx.theme().clone();
        let base_width = clamp_right_sidebar_width(self.right_sidebar_width);
        let width = if self.right_panel == RightPanelKind::Graph && self.graph_expanded {
            (base_width * 1.75).max(520.0)
        } else {
            base_width
        };
        let active_rel = self.active_vault_relative(cx);
        let active_editor = self.active_editor(cx);
        let ai_active = active_editor.as_ref().is_some_and(|e| {
            let ed = e.read(cx);
            (ed.ai_panel_is_open() && ed.sidebar_open) || ed.is_ai_assistant_open()
        });
        let inspector_active = active_editor.as_ref().is_some_and(|e| {
            let ed = e.read(cx);
            !(ed.ai_panel_is_open() && ed.sidebar_open)
                && !ed.is_ai_assistant_open()
                && ed.embedded_chrome.is_none_or(|p| p.show_right_sidebar)
                && ed.sidebar_open
        });

        let mut content = v_flex()
            .id("sorane-right-sidebar-list")
            .role(Role::Region)
            .aria_label(match self.right_panel {
                RightPanelKind::Backlinks => "リンクと関連コンテキスト",
                RightPanelKind::Outline => "見出しアウトライン",
                RightPanelKind::Proofread => "校正候補",
                RightPanelKind::Compare => "差分比較",
                RightPanelKind::Binary => "バイナリ・信頼解析",
                RightPanelKind::Graph => "ローカルリンクグラフ",
                RightPanelKind::FormAssist => "フォーム入力支援",
            })
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .gap_1();

        match self.right_panel {
            RightPanelKind::Backlinks => match (&self.vault, active_rel.as_deref()) {
                (Some(vault), Some(rel)) => {
                    let note_tags = vault.tags_for(rel);
                    if !note_tags.is_empty() {
                        let mut tag_row = div().flex().flex_wrap().gap(px(4.)).pb_2();
                        for (idx, tag) in note_tags.into_iter().enumerate() {
                            let tag_for_click = tag.clone();
                            tag_row = tag_row.child(
                                div()
                                    .id(SharedString::from(format!("ws-note-tag:{idx}:{tag}")))
                                    .role(Role::Button)
                                    .aria_label(format!("タグ #{tag}"))
                                    .cursor_pointer()
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(theme.muted)
                                    .text_size(px(10.5))
                                    .text_color(theme.muted_foreground)
                                    .hover(|h| h.bg(theme.accent).text_color(theme.accent_foreground))
                                    .child(format!("#{tag}"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.selected_tag = Some(tag_for_click.clone());
                                        this.set_left_panel(LeftPanelKind::Tags, window, cx);
                                    })),
                            );
                        }
                        content = content.child(tag_row);
                    }

                    let backlinks = vault.backlinks_for(rel);
                    content = content.child(
                        div()
                            .px_1()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.muted_foreground)
                            .child(format!("被リンク ({})", backlinks.len())),
                    );
                    if backlinks.is_empty() {
                        content = content.child(
                            div()
                                .px_1()
                                .pb_2()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("このファイルへの被リンクはまだありません。"),
                        );
                    } else {
                        for (idx, bl) in backlinks.into_iter().enumerate() {
                            let full = vault.root().join(&bl.path);
                            let split_path = full.clone();
                            let bl_line = bl.line;
                            let bl_excerpt_active = bl.excerpt.clone();
                            let bl_excerpt_split = bl.excerpt.clone();
                            let bl_aria = format!("{} 行 {}: {}", bl.path, bl.line, bl.excerpt);
                            content = content.child(
                                v_flex()
                                    .id(SharedString::from(format!("ws-bl:{idx}:{}", bl.path)))
                                    .role(Role::Button)
                                    .aria_label(bl_aria)
                                    .cursor_pointer()
                                    .rounded(px(4.))
                                    .p(px(6.))
                                    .hover(|h| h.bg(theme.secondary))
                                    .child(
                                        h_flex()
                                            .gap_1()
                                            .items_center()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .truncate()
                                                    .child(format!("{} · L{}", bl.path, bl.line)),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!("ws-bl-split:{idx}")))
                                                    .role(Role::Button)
                                                    .aria_label("分割ペインで開く")
                                                    .px(px(4.))
                                                    .rounded(px(3.))
                                                    .text_size(px(10.))
                                                    .text_color(theme.muted_foreground)
                                                    .hover(|h| h.bg(theme.background).text_color(theme.foreground))
                                                    .child("◫")
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.open_path_at_excerpt_in_split_pane(
                                                            split_path.clone(),
                                                            bl_line,
                                                            bl_excerpt_split.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    })),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(bl.excerpt),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_path_at_excerpt_in_active_pane(
                                            full.clone(),
                                            bl_line,
                                            bl_excerpt_active.clone(),
                                            window,
                                            cx,
                                        );
                                    })),
                            );
                        }
                    }

                    let outgoing = vault.outgoing_links_for(rel);
                    content = content.child(
                        div()
                            .px_1()
                            .pt_2()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.muted_foreground)
                            .child(format!("発リンク ({})", outgoing.len())),
                    );
                    if outgoing.is_empty() {
                        content = content.child(
                            div()
                                .px_1()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("このファイルからの発リンクはありません。"),
                        );
                    } else {
                        for (idx, target_rel) in outgoing.into_iter().enumerate() {
                            let full = vault.root().join(&target_rel);
                            let split_path = full.clone();
                            let out_aria = format!("発リンク {target_rel}");
                            content = content.child(
                                h_flex()
                                    .id(SharedString::from(format!("ws-out:{idx}:{target_rel}")))
                                    .role(Role::Button)
                                    .aria_label(out_aria)
                                    .cursor_pointer()
                                    .rounded(px(4.))
                                    .px(px(6.))
                                    .py(px(4.))
                                    .gap_1()
                                    .items_center()
                                    .hover(|h| h.bg(theme.secondary))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .truncate()
                                            .child(format!("→ {target_rel}")),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("ws-out-split:{idx}")))
                                            .role(Role::Button)
                                            .aria_label("分割ペインで開く")
                                            .px(px(4.))
                                            .rounded(px(3.))
                                            .text_size(px(10.))
                                            .text_color(theme.muted_foreground)
                                            .hover(|h| h.bg(theme.background).text_color(theme.foreground))
                                            .child("◫")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.open_path_in_split_pane(split_path.clone(), window, cx);
                                            })),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_path_in_active_pane(full.clone(), window, cx);
                                    })),
                            );
                        }
                    }

                    // Phase 1C: Multi-format Live Context (related PDF / XLSX / CSV / MD via
                    // shared topic, organization, tags, or normalized title tokens).
                    let related = vault.related_objects_for(rel, 8);
                    content = content.child(
                        div()
                            .px_1()
                            .pt_2()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.muted_foreground)
                            .child(format!("関連コンテキスト ({})", related.len())),
                    );
                    if related.is_empty() {
                        content = content.child(
                            div()
                                .px_1()
                                .pb_2()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("共通トピック・タグ・関連語を持つ他ファイルはありません。"),
                        );
                    } else {
                        for (idx, hit) in related.into_iter().enumerate() {
                            let full = vault.root().join(&hit.path);
                            let split_path = full.clone();
                            let reason_text = hit.reasons.join(" · ");
                            let rel_aria = format!("{} {} ({})", hit.kind.badge(), hit.title, reason_text);
                            content = content.child(
                                v_flex()
                                    .id(SharedString::from(format!("ws-related:{idx}:{}", hit.path)))
                                    .role(Role::Button)
                                    .aria_label(rel_aria)
                                    .cursor_pointer()
                                    .px_1p5()
                                    .py_1()
                                    .gap(px(2.))
                                    .rounded(px(4.))
                                    .hover(|h| h.bg(theme.list_hover))
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .gap_1()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                h_flex()
                                                    .gap_1()
                                                    .items_center()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .child(
                                                        div()
                                                            .px_1()
                                                            .rounded(px(3.))
                                                            .bg(theme.secondary)
                                                            .text_size(px(9.5))
                                                            .text_color(theme.muted_foreground)
                                                            .child(hit.kind.badge()),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_xs()
                                                            .text_color(theme.foreground)
                                                            .child(hit.title),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "ws-rel-split:{idx}"
                                                    )))
                                                    .role(Role::Button)
                                                    .aria_label("分割ペインで開く")
                                                    .px(px(4.))
                                                    .rounded(px(3.))
                                                    .text_size(px(10.))
                                                    .text_color(theme.muted_foreground)
                                                    .hover(|h| {
                                                        h.bg(theme.background)
                                                            .text_color(theme.foreground)
                                                    })
                                                    .child("◫")
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.open_path_in_split_pane(
                                                            split_path.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    })),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(reason_text),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_path_in_active_pane(full.clone(), window, cx);
                                    })),
                            );
                        }
                    }

                    // Golden Entity Record & 1-click Ontology Actions for the active document
                    let all_clusters = vault.entity_clusters();
                    let active_clusters: Vec<_> = all_clusters
                        .iter()
                        .filter(|c| c.mentions.iter().any(|m| m.path == rel))
                        .take(3)
                        .collect();
                    if !active_clusters.is_empty() {
                        content = content.child(
                            div()
                                .px_1()
                                .pt_2()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.muted_foreground)
                                .child(format!("エンティティ & アクション ({})", active_clusters.len())),
                        );
                        for (c_idx, cluster) in active_clusters.into_iter().enumerate() {
                            let golden = ibis_formats::base_view::synthesize_entity_record(
                                cluster,
                                vault.base_objects(),
                                vault.merged_crosswalk(),
                            );
                            let mut card = v_flex()
                                .w_full()
                                .p_2()
                                .gap_1()
                                .rounded(px(5.))
                                .bg(theme.title_bar)
                                .border_1()
                                .border_color(theme.border)
                                .child(
                                    h_flex()
                                        .w_full()
                                        .justify_between()
                                        .items_center()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.foreground)
                                                .truncate()
                                                .child(golden.canonical_label.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(theme.muted_foreground)
                                                .child(format!("{} 件", golden.mention_count)),
                                        ),
                                );
                            for attr in golden.attributes.iter().take(4) {
                                card = card.child(
                                    h_flex()
                                        .w_full()
                                        .justify_between()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(theme.muted_foreground)
                                                .child(
                                                    ibis_formats::base_view::default_column_label(
                                                        &attr.key,
                                                    )
                                                    .to_owned(),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(theme.foreground)
                                                .truncate()
                                                .child(attr.value.clone()),
                                        ),
                                );
                            }
                            if !golden.conflicts.is_empty() {
                                card = card.child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme.danger)
                                        .child(format!(
                                            "⚠ 属性衝突 {} 件（要確認）",
                                            golden.conflicts.len()
                                        )),
                                );
                            }
                            let action_buttons: &[(ibis_formats::base_view::OntologyActionKind, &str)] =
                                &[
                                    (ibis_formats::base_view::OntologyActionKind::GenerateMarpDeck, "スライド"),
                                    (ibis_formats::base_view::OntologyActionKind::GenerateMarkdownReport, "レポート"),
                                    (ibis_formats::base_view::OntologyActionKind::ExportBaseXlsx, "XLSX"),
                                    (ibis_formats::base_view::OntologyActionKind::BindingPrefill, "申請JSON"),
                                ];
                            let mut btn_row = h_flex().gap_1().flex_wrap().pt_1();
                            for (a_idx, (kind, label)) in action_buttons.iter().enumerate() {
                                let cid = golden.canonical_id.clone();
                                let ak = *kind;
                                btn_row = btn_row.child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "ws-entity-act-{c_idx}-{a_idx}"
                                        )))
                                        .px_1p5()
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .bg(theme.secondary)
                                        .hover(|h| {
                                            h.bg(theme.accent)
                                                .text_color(theme.accent_foreground)
                                        })
                                        .cursor_pointer()
                                        .text_size(px(10.))
                                        .text_color(theme.foreground)
                                        .child(*label)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.execute_entity_ontology_action(
                                                &cid, ak, window, cx,
                                            );
                                        })),
                                );
                            }
                            card = card.child(btn_row);
                            content = content.child(card);
                        }
                    }
                }
                (None, _) => {
                    content = content.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Vault フォルダを開くと、アクティブなノートのリンクとタグが表示されます。"),
                    );
                }
                (Some(_), None) => {
                    content = content.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Vault 内のファイルを開くと被リンク・発リンクが表示されます。"),
                    );
                }
            },
            RightPanelKind::Outline => {
                let items = active_editor.as_ref().and_then(|e| {
                    let ed = e.read(cx);
                    ed.has_document.then(|| extract_outline(ed.presentation()))
                });
                match items {
                    None => {
                        content = content.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("ドキュメントを開くと見出し・シート・スライドのアウトラインが表示されます。"),
                        );
                    }
                    Some(items) if items.is_empty() => {
                        content = content.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("見出し・シート・スライドが見つかりません。"),
                        );
                    }
                    Some(items) => {
                        for (idx, item) in items.into_iter().enumerate() {
                            let indent = (item.level.saturating_sub(1) as f32) * 12.0;
                            let target = item.target.clone();
                            let level_badge = match item.target {
                                OutlineTarget::Paragraph(_) => format!("H{}", item.level),
                                OutlineTarget::Slide(_) => "•".to_owned(),
                            };
                            let outline_aria = format!("見出しレベル {}: {}", item.level, item.label);
                            content = content.child(
                                h_flex()
                                    .id(SharedString::from(format!("ws-outline:{idx}")))
                                    .role(Role::Button)
                                    .aria_label(outline_aria)
                                    .aria_level(item.level.max(1))
                                    .cursor_pointer()
                                    .rounded(px(4.))
                                    .pl(px(6. + indent))
                                    .pr_2()
                                    .py(px(4.))
                                    .gap(px(6.))
                                    .items_center()
                                    .hover(|h| h.bg(theme.secondary))
                                    .child(
                                        div()
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.muted_foreground)
                                            .child(level_badge),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .when(item.level == 1, |d| d.font_weight(FontWeight::MEDIUM))
                                            .truncate()
                                            .child(item.label),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.jump_to_outline_target(target.clone(), window, cx);
                                    })),
                            );
                        }
                    }
                }
            }
            RightPanelKind::Proofread => {
                let items = active_editor.as_ref().and_then(|e| {
                    let ed = e.read(cx);
                    ed.has_document.then(|| extract_proofread_items(ed.presentation()))
                });
                match items {
                    None => {
                        content = content.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("ドキュメントを開くと文章校正・表記ゆれ・英語スペルの確認結果が表示されます。"),
                        );
                    }
                    Some(items) if items.is_empty() => {
                        content = content.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("指摘事項は見つかりませんでした。"),
                        );
                    }
                    Some(items) => {
                        let fixable_count = items.iter().filter(|i| i.suggestion.is_some()).count();
                        let fixable_items: Vec<_> = items
                            .iter()
                            .filter(|i| i.suggestion.is_some())
                            .cloned()
                            .collect();
                        let ed_for_all = active_editor.clone();
                        content = content.child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .pb(px(4.))
                                .border_b_1()
                                .border_color(theme.border)
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme.muted_foreground)
                                        .child(format!("{} 件の指摘", items.len())),
                                )
                                .when(fixable_count > 0, |d| {
                                    d.child(
                                        div()
                                            .id("ws-proofread-apply-all")
                                            .role(Role::Button)
                                            .aria_label(format!("すべて修正 ({fixable_count})"))
                                            .cursor_pointer()
                                            .rounded(px(4.))
                                            .px(px(6.))
                                            .py(px(2.))
                                            .bg(theme.primary)
                                            .text_size(px(10.))
                                            .text_color(theme.primary_foreground)
                                            .child(format!("すべて修正 ({fixable_count})"))
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                if let Some(editor) = &ed_for_all {
                                                    let items_to_apply = fixable_items.clone();
                                                    editor.update(cx, |ed, cx| {
                                                        for item in &items_to_apply {
                                                            if let Some(cmd) =
                                                                apply_proofread_suggestion(
                                                                    ed.presentation(),
                                                                    item,
                                                                )
                                                            {
                                                                ed.execute(vec![cmd], cx);
                                                            }
                                                        }
                                                    });
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                }),
                        );

                        for (idx, item) in items.into_iter().enumerate() {
                            let target = item.target.clone();
                            let title = match &item.suggestion {
                                Some(s) => format!("{} → {}", item.matched, s),
                                None => item.matched.clone(),
                            };
                            let has_fix = item.suggestion.is_some();
                            let item_for_fix = item.clone();
                            let ed_for_item = active_editor.clone();
                            let proof_aria = format!("{}: {title}", item.rule_label);
                            content = content.child(
                                v_flex()
                                    .id(SharedString::from(format!("ws-proofread:{idx}")))
                                    .role(Role::Button)
                                    .aria_label(proof_aria)
                                    .cursor_pointer()
                                    .rounded(px(4.))
                                    .px_2()
                                    .py(px(5.))
                                    .gap(px(2.))
                                    .hover(|h| h.bg(theme.secondary))
                                    .child(
                                        h_flex()
                                            .gap(px(6.))
                                            .items_center()
                                            .child(
                                                div()
                                                    .text_size(px(9.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.muted_foreground)
                                                    .child(item.rule_label),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .truncate()
                                                    .child(title),
                                            )
                                            .when(has_fix, |d| {
                                                d.child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "ws-proofread-fix:{idx}"
                                                        )))
                                                        .role(Role::Button)
                                                        .aria_label("この項目を修正")
                                                        .cursor_pointer()
                                                        .rounded(px(4.))
                                                        .px(px(5.))
                                                        .py(px(1.))
                                                        .bg(theme.primary.opacity(0.15))
                                                        .text_size(px(9.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.primary)
                                                        .hover(|h| h.bg(theme.primary.opacity(0.28)))
                                                        .child("修正")
                                                        .on_click(cx.listener(
                                                            move |_, _, _, cx| {
                                                                cx.stop_propagation();
                                                                if let Some(editor) = &ed_for_item {
                                                                    let item_clone =
                                                                        item_for_fix.clone();
                                                                    editor.update(cx, |ed, cx| {
                                                                        if let Some(cmd) =
                                                                            apply_proofread_suggestion(
                                                                                ed.presentation(),
                                                                                &item_clone,
                                                                            )
                                                                        {
                                                                            ed.execute(vec![cmd], cx);
                                                                        }
                                                                    });
                                                                    cx.notify();
                                                                }
                                                            },
                                                        )),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme.muted_foreground)
                                            .child(item.message),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.jump_to_outline_target(target.clone(), window, cx);
                                    })),
                            );
                        }
                    }
                }
            }
            RightPanelKind::Compare => {
                content = content.child(self.render_compare_panel(cx));
            }
            RightPanelKind::Binary => {
                #[cfg(not(target_family = "wasm"))]
                let inspect_target = match (&self.vault, active_rel.as_deref()) {
                    (Some(vault), Some(rel)) => {
                        let p = vault.root().join(rel);
                        Some((Some(vault.clone()), Some(rel.to_owned()), p, None::<Vec<u8>>))
                    }
                    _ => None,
                };
                #[cfg(target_family = "wasm")]
                let inspect_target = match (&self.vault, active_rel.as_deref()) {
                    (Some(vault), Some(rel)) => {
                        let p = vault.root().join(rel);
                        let raw = vault.bytes_for(rel).or_else(|| {
                            active_editor
                                .as_ref()
                                .and_then(|ed| ed.read(cx).current_bytes().ok())
                        });
                        raw.map(|b| (Some(vault.clone()), Some(rel.to_owned()), p, Some(b)))
                    }
                    _ => active_editor.as_ref().and_then(|ed| {
                        let e = ed.read(cx);
                        if !e.has_document {
                            return None;
                        }
                        let name = e
                            .file_name
                            .as_deref()
                            .unwrap_or("document.bin")
                            .to_owned();
                        let raw = e.current_bytes().ok()?;
                        Some((None, None, PathBuf::from(name), Some(raw)))
                    }),
                };
                match inspect_target {
                    Some((vault_opt, rel_opt, path, wasm_bytes)) => {
                        let mono = theme.mono_font_family.clone();
                        let raw_search = self.binary_search_input.read(cx).value().trim().to_owned();
                        let search_opt = (!raw_search.is_empty()
                            && !raw_search.starts_with("0x")
                            && !raw_search.starts_with("0X"))
                        .then_some(raw_search.as_str());
                        #[cfg(not(target_family = "wasm"))]
                        let inspect_res = {
                            let _ = &wasm_bytes;
                            inspect_file_for_panel(
                                &path,
                                self.binary_entry_path.as_deref(),
                                self.binary_offset,
                                self.binary_encoding,
                                search_opt,
                            )
                        };
                        #[cfg(target_family = "wasm")]
                        let inspect_res = {
                            let outer_name = path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("unknown");
                            crate::binary_panel::inspect_bytes_for_panel(
                                wasm_bytes.as_deref().unwrap_or_default(),
                                outer_name,
                                self.binary_entry_path.as_deref(),
                                self.binary_offset,
                                self.binary_encoding,
                                search_opt,
                            )
                        };
                        match inspect_res {
                        Err(err) => {
                            if self.binary_entry_path.is_some() {
                                content = content.child(
                                    div()
                                        .id("ws-bin-back-err")
                                        .cursor_pointer()
                                        .rounded(px(4.))
                                        .px(px(6.))
                                        .py(px(3.))
                                        .bg(theme.secondary)
                                        .text_xs()
                                        .child("← ファイル全体に戻る")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.binary_entry_path = None;
                                            this.binary_offset = 0;
                                            cx.notify();
                                        })),
                                );
                            }
                            content = content.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("解析エラー: {err}")),
                            );
                        }
                        Ok(view) => {
                            let enc_btn = |id: &'static str,
                                           label: &'static str,
                                           enc: TextEncodingView,
                                           active: bool| {
                                div()
                                    .id(id)
                                    .cursor_pointer()
                                    .rounded(px(4.))
                                    .px(px(6.))
                                    .py(px(2.))
                                    .text_size(px(10.))
                                    .when(active, |d| {
                                        d.bg(theme.primary).text_color(theme.primary_foreground)
                                    })
                                    .when(!active, |d| {
                                        d.bg(theme.secondary)
                                            .text_color(theme.muted_foreground)
                                            .hover(|h| h.bg(theme.muted))
                                    })
                                    .child(label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.binary_encoding = enc;
                                        cx.notify();
                                    }))
                            };

                            if let Some(ep) = &view.entry_path {
                                content = content.child(
                                    h_flex()
                                        .gap(px(6.))
                                        .items_center()
                                        .pb(px(4.))
                                        .child(
                                            div()
                                                .id("ws-bin-back")
                                                .cursor_pointer()
                                                .rounded(px(4.))
                                                .px(px(6.))
                                                .py(px(2.))
                                                .bg(theme.secondary)
                                                .text_size(px(10.))
                                                .hover(|h| h.bg(theme.muted))
                                                .child("← 全体")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.binary_entry_path = None;
                                                    this.binary_offset = 0;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(10.))
                                                .font_family(mono.clone())
                                                .text_color(theme.muted_foreground)
                                                .truncate()
                                                .child(ep.clone()),
                                        ),
                                );
                            }

                            let size_label = if view.total_bytes >= 1024 * 1024 {
                                format!("{:.1} MB", view.total_bytes as f64 / (1024.0 * 1024.0))
                            } else if view.total_bytes >= 1024 {
                                format!("{:.1} KB", view.total_bytes as f64 / 1024.0)
                            } else {
                                format!("{} B", view.total_bytes)
                            };

                            // Hero Format & Signature Card
                            content = content.child(
                                v_flex()
                                    .gap(px(5.))
                                    .p(px(8.))
                                    .rounded(px(6.))
                                    .bg(theme.secondary.opacity(0.6))
                                    .border_1()
                                    .border_color(theme.border)
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .truncate()
                                                    .child(view.file_name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .rounded(px(4.))
                                                    .px(px(5.))
                                                    .py(px(1.))
                                                    .bg(theme.primary.opacity(0.15))
                                                    .text_size(px(9.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.primary)
                                                    .child(view.sniff.format.category()),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .items_center()
                                            .child(
                                                div()
                                                    .text_size(px(11.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .child(view.sniff.label),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.))
                                                    .font_family(mono.clone())
                                                    .text_color(theme.muted_foreground)
                                                    .child(size_label),
                                            ),
                                    )
                                    .when(!view.stats.magic_hex.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .rounded(px(4.))
                                                .px(px(6.))
                                                .py(px(3.))
                                                .bg(theme.background.opacity(0.8))
                                                .text_size(px(9.5))
                                                .font_family(mono.clone())
                                                .text_color(theme.muted_foreground)
                                                .truncate()
                                                .child(view.stats.magic_hex.clone()),
                                        )
                                    })
                                    .when_some(view.sniff.encoding_guess, |d, enc| {
                                        d.child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(theme.muted_foreground)
                                                .child(format!("文字コード推定: {enc}")),
                                        )
                                    }),
                            );

                            // Entropy & Byte Composition Dashboard
                            let ent_ratio = (view.stats.entropy / 8.0).clamp(0.0, 1.0) as f32;
                            let ent_color = match view.stats.entropy_level {
                                "low" => rgb(0x10b981).into(),
                                "medium" => theme.primary,
                                _ => theme.danger,
                            };
                            let bp = &view.stats.byte_profile;
                            content = content.child(
                                v_flex()
                                    .gap(px(4.))
                                    .p(px(8.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(theme.border)
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .items_center()
                                            .child(
                                                div()
                                                    .text_size(px(10.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child("エントロピー / バイト構成"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.))
                                                    .font_family(mono.clone())
                                                    .text_color(ent_color)
                                                    .child(format!("{:.2} / 8.00", view.stats.entropy)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .h(px(5.))
                                            .w_full()
                                            .rounded(px(3.))
                                            .bg(theme.secondary)
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(relative(ent_ratio))
                                                    .rounded(px(3.))
                                                    .bg(ent_color),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(9.5))
                                            .text_color(theme.muted_foreground)
                                            .child(view.stats.entropy_label),
                                    )
                                    .child(
                                        h_flex()
                                            .h(px(5.))
                                            .w_full()
                                            .rounded(px(3.))
                                            .overflow_hidden()
                                            .bg(theme.secondary)
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(relative((bp.ascii_printable_pct / 100.0).clamp(0.0, 1.0)))
                                                    .bg(rgb(0x10b981)),
                                            )
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(relative((bp.null_pct / 100.0).clamp(0.0, 1.0)))
                                                    .bg(theme.muted_foreground.opacity(0.45)),
                                            )
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(relative((bp.high_byte_pct / 100.0).clamp(0.0, 1.0)))
                                                    .bg(theme.primary),
                                            )
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(relative((bp.control_pct / 100.0).clamp(0.0, 1.0)))
                                                    .bg(rgb(0xf59e0b)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(9.5))
                                            .font_family(mono.clone())
                                            .text_color(theme.muted_foreground)
                                            .child(format!(
                                                "ASCII {:.0}% · 0x00 {:.0}% · High {:.0}%",
                                                bp.ascii_printable_pct, bp.null_pct, bp.high_byte_pct
                                            )),
                                    ),
                            );

                            // File-wide Clickable Byte Minimap
                            if !view.minimap.is_empty() {
                                let mut bar = h_flex()
                                    .h(px(14.))
                                    .w_full()
                                    .gap(px(1.))
                                    .rounded(px(3.))
                                    .overflow_hidden();
                                for (idx, b) in view.minimap.iter().enumerate() {
                                    let b_off = b.offset;
                                    let is_cur = view.offset >= b.offset
                                        && view.offset < b.offset.saturating_add(b.len);
                                    let color = match b.dominant_kind {
                                        ByteKind::Null => theme.muted_foreground.opacity(0.35),
                                        ByteKind::Ascii => rgb(0x10b981).into(),
                                        ByteKind::High => theme.primary,
                                        ByteKind::Control => rgb(0xf59e0b).into(),
                                    };
                                    bar = bar.child(
                                        div()
                                            .id(SharedString::from(format!("ws-bin-map:{idx}")))
                                            .flex_1()
                                            .h_full()
                                            .cursor_pointer()
                                            .bg(color)
                                            .when(is_cur, |d| {
                                                d.border_1().border_color(theme.foreground)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.binary_offset = b_off;
                                                cx.notify();
                                            })),
                                    );
                                }
                                content = content.child(
                                    v_flex()
                                        .gap(px(3.))
                                        .p(px(6.))
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(theme.border)
                                        .child(
                                            h_flex()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .text_size(px(9.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .child("全体ミニマップ (クリックで移動)"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(9.5))
                                                        .font_family(mono.clone())
                                                        .text_color(theme.muted_foreground)
                                                        .child(format!("0x{:06X}", view.offset)),
                                                ),
                                        )
                                        .child(bar),
                                );
                            }

                            // Search & Hex Offset Jump
                            content = content.child(
                                v_flex()
                                    .gap(px(4.))
                                    .child(Input::new(&self.binary_search_input).cleanable(true))
                                    .when(!view.search_hits.is_empty(), |d| {
                                        let mut hbox = v_flex().gap(px(2.)).p(px(4.)).rounded(px(4.)).bg(theme.secondary.opacity(0.5));
                                        hbox = hbox.child(
                                            div()
                                                .text_size(px(9.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(format!("検索ヒット ({} 件)", view.search_hits.len())),
                                        );
                                        for (idx, hit) in view.search_hits.iter().take(8).enumerate() {
                                            let hit_off = hit.offset;
                                            hbox = hbox.child(
                                                h_flex()
                                                    .id(SharedString::from(format!("ws-bin-hit:{idx}")))
                                                    .cursor_pointer()
                                                    .gap(px(4.))
                                                    .rounded(px(3.))
                                                    .px(px(4.))
                                                    .py(px(1.))
                                                    .hover(|h| h.bg(theme.secondary))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.binary_offset = hit_off;
                                                        cx.notify();
                                                    }))
                                                    .child(
                                                        div()
                                                            .text_size(px(9.5))
                                                            .font_family(mono.clone())
                                                            .text_color(theme.primary)
                                                            .child(format!("0x{:06X}", hit.offset)),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .text_size(px(9.5))
                                                            .font_family(mono.clone())
                                                            .text_color(theme.muted_foreground)
                                                            .truncate()
                                                            .child(format!("[{}] {}", hit.mode, hit.preview)),
                                                    ),
                                            );
                                        }
                                        d.child(hbox)
                                    }),
                            );

                            // Anomaly Alerts
                            for anomaly in &view.stats.anomalies {
                                content = content.child(
                                    div()
                                        .rounded(px(4.))
                                        .px(px(6.))
                                        .py(px(4.))
                                        .bg(theme.danger.opacity(0.14))
                                        .text_size(px(10.))
                                        .text_color(theme.danger)
                                        .child(format!("⚠ {anomaly}")),
                                );
                            }

                            // Rescue & Normalization Actions
                            if !view.rescue_actions.is_empty() {
                                let mut rbox = v_flex()
                                    .gap(px(4.))
                                    .p(px(6.))
                                    .rounded(px(6.))
                                    .bg(theme.primary.opacity(0.08))
                                    .border_1()
                                    .border_color(theme.primary.opacity(0.25))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.primary)
                                            .child("救出・正規化アクション"),
                                    );
                                for (idx, action) in view.rescue_actions.iter().enumerate() {
                                    let src_path = path.clone();
                                    let kind = action.kind;
                                    #[cfg(target_family = "wasm")]
                                    let wasm_src_bytes = wasm_bytes.clone().unwrap_or_default();
                                    #[cfg(target_family = "wasm")]
                                    let wasm_rel_dir = rel_opt
                                        .as_deref()
                                        .and_then(|r| r.rsplit_once('/').map(|(d, _)| d.to_owned()));
                                    rbox = rbox.child(
                                        v_flex()
                                            .id(SharedString::from(format!("ws-bin-rescue:{idx}")))
                                            .cursor_pointer()
                                            .rounded(px(4.))
                                            .px(px(6.))
                                            .py(px(4.))
                                            .bg(theme.background.opacity(0.8))
                                            .hover(|h| h.bg(theme.secondary))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                #[cfg(not(target_family = "wasm"))]
                                                match execute_rescue_for_panel(&src_path, kind) {
                                                    Ok(out_path) => {
                                                        this.open_vault_path(out_path, window, cx);
                                                    }
                                                    Err(err) => {
                                                        this.vault_status =
                                                            Some(SharedString::from(err));
                                                        cx.notify();
                                                    }
                                                }
                                                #[cfg(target_family = "wasm")]
                                                {
                                                    let orig_name = src_path
                                                        .file_name()
                                                        .and_then(|n| n.to_str())
                                                        .unwrap_or("rescued");
                                                    match crate::binary_panel::execute_rescue_bytes_for_panel(
                                                        &wasm_src_bytes,
                                                        orig_name,
                                                        kind,
                                                    ) {
                                                        Ok(artifact) => {
                                                            let out_name = artifact.suggested_filename;
                                                            let out_bytes = artifact.bytes;
                                                            let virtual_path = if let Some(vault) = this.vault.clone() {
                                                                let out_rel = match wasm_rel_dir.as_deref() {
                                                                    Some(d) if !d.is_empty() => format!("{d}/{out_name}"),
                                                                    _ => out_name.clone(),
                                                                };
                                                                this.hydrate_web_vault_bytes(out_rel.clone(), out_bytes.clone(), cx);
                                                                if vault.is_connected_web_vault() {
                                                                    ibis_office_shell::web::persist_web_vault_file(&out_rel, &out_bytes);
                                                                }
                                                                Some(vault.root().join(&out_rel))
                                                            } else {
                                                                None
                                                            };
                                                            this.open_web_bytes_tab_with_path(
                                                                virtual_path,
                                                                out_name,
                                                                out_bytes,
                                                                window,
                                                                cx,
                                                            );
                                                        }
                                                        Err(err) => {
                                                            this.vault_status =
                                                                Some(SharedString::from(err));
                                                            cx.notify();
                                                        }
                                                    }
                                                }
                                            }))
                                            .child(
                                                div()
                                                    .text_size(px(10.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .child(action.label.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(9.))
                                                    .text_color(theme.muted_foreground)
                                                    .truncate()
                                                    .child(format!(
                                                        "→ {}",
                                                        action.suggested_filename
                                                    )),
                                            ),
                                    );
                                }
                                content = content.child(rbox);
                            }

                            for note in &view.sniff.notes {
                                content = content.child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme.muted_foreground)
                                        .child(note.clone()),
                                );
                            }

                            if let Some(container) = &view.container {
                                let mut cbox = v_flex()
                                    .gap(px(3.))
                                    .py(px(4.))
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(format!(
                                                "コンテナ: {} ({} 件 · クリックで内部解析)",
                                                container.container_kind,
                                                container.entries.len()
                                            )),
                                    );
                                for (k, v) in &container.ole_properties {
                                    cbox = cbox.child(
                                        h_flex()
                                            .gap(px(4.))
                                            .child(
                                                div()
                                                    .text_size(px(9.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!("{k}:")),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(px(9.5))
                                                    .truncate()
                                                    .child(v.clone()),
                                            ),
                                    );
                                }
                                for (idx, entry) in container.entries.iter().take(24).enumerate() {
                                    let ep = entry.path.clone();
                                    let can_open = !entry.is_dir && entry.size > 0;
                                    cbox = cbox.child(
                                        h_flex()
                                            .id(SharedString::from(format!("ws-bin-entry:{idx}")))
                                            .justify_between()
                                            .gap(px(4.))
                                            .rounded(px(3.))
                                            .px(px(4.))
                                            .py(px(2.))
                                            .when(can_open, |d| {
                                                d.cursor_pointer()
                                                    .hover(|h| h.bg(theme.secondary))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.binary_entry_path = Some(ep.clone());
                                                        this.binary_offset = 0;
                                                        cx.notify();
                                                    }))
                                            })
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(px(9.5))
                                                    .font_family(mono.clone())
                                                    .text_color(if can_open {
                                                        theme.foreground
                                                    } else {
                                                        theme.muted_foreground
                                                    })
                                                    .truncate()
                                                    .child(entry.path.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(9.5))
                                                    .font_family(mono.clone())
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!("{} B", entry.size)),
                                            ),
                                    );
                                }
                                content = content.child(cbox);
                            }

                            let total_bytes = view.total_bytes;
                            content = content.child(
                                v_flex()
                                    .gap(px(4.))
                                    .py(px(4.))
                                    .child(
                                        h_flex()
                                            .gap(px(4.))
                                            .child(enc_btn(
                                                "ws-bin-enc-ascii",
                                                "ASCII",
                                                TextEncodingView::Ascii,
                                                self.binary_encoding == TextEncodingView::Ascii,
                                            ))
                                            .child(enc_btn(
                                                "ws-bin-enc-utf8",
                                                "UTF-8",
                                                TextEncodingView::Utf8,
                                                self.binary_encoding == TextEncodingView::Utf8,
                                            ))
                                            .child(enc_btn(
                                                "ws-bin-enc-sjis",
                                                "SJIS",
                                                TextEncodingView::ShiftJis,
                                                self.binary_encoding == TextEncodingView::ShiftJis,
                                            ))
                                            .child(enc_btn(
                                                "ws-bin-enc-utf16",
                                                "UTF16",
                                                TextEncodingView::Utf16Le,
                                                self.binary_encoding == TextEncodingView::Utf16Le,
                                            )),
                                    )
                                    .child(
                                        h_flex()
                                            .gap(px(4.))
                                            .items_center()
                                            .child(
                                                div()
                                                    .id("ws-bin-off-top")
                                                    .cursor_pointer()
                                                    .rounded(px(4.))
                                                    .px(px(6.))
                                                    .py(px(2.))
                                                    .bg(theme.secondary)
                                                    .text_size(px(10.))
                                                    .hover(|h| h.bg(theme.muted))
                                                    .child("先頭")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.binary_offset = 0;
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .id("ws-bin-off-prev")
                                                    .cursor_pointer()
                                                    .rounded(px(4.))
                                                    .px(px(6.))
                                                    .py(px(2.))
                                                    .bg(theme.secondary)
                                                    .text_size(px(10.))
                                                    .hover(|h| h.bg(theme.muted))
                                                    .child("-256")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.binary_offset =
                                                            this.binary_offset.saturating_sub(256);
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .id("ws-bin-off-next")
                                                    .cursor_pointer()
                                                    .rounded(px(4.))
                                                    .px(px(6.))
                                                    .py(px(2.))
                                                    .bg(theme.secondary)
                                                    .text_size(px(10.))
                                                    .hover(|h| h.bg(theme.muted))
                                                    .child("+256")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        let next =
                                                            this.binary_offset.saturating_add(256);
                                                        if next < total_bytes {
                                                            this.binary_offset = next;
                                                            cx.notify();
                                                        }
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.))
                                                    .font_family(mono.clone())
                                                    .text_color(theme.primary)
                                                    .child(format!("0x{:06X}", view.offset)),
                                            ),
                                    ),
                            );

                            if let Some(report) = &view.pki {
                                for (object_index, object) in report.objects.iter().enumerate() {
                                    if matches!(object.kind, ibis_formats::pki::Kind::TrustedList | ibis_formats::pki::Kind::AdobeTrustList) {
                                        content = content.child(div().text_size(px(10.)).child(
                                            ibis_office_shell::i18n::text("structured-preview.trust-search"),
                                        ));
                                        for table in &object.tables {
                                            content = content.child(div().text_size(px(10.)).child(format!(
                                                "{} · {}–{} / {}", table.title,
                                                if table.rows.is_empty() { 0 } else { table.start + 1 },
                                                table.start + table.rows.len(), table.total,
                                            )));
                                        }
                                        for (path_index, path) in object.trust_paths.iter().enumerate() {
                                            let mut branch = v_flex().border_l_1().border_color(theme.border).pl(px(6.));
                                            branch = branch.child(div().text_size(px(10.)).child(path.steps.join(" → ")));
                                            if let Some(location) = &path.published_location {
                                                branch = branch.child(
                                                    div().min_w_0().truncate().text_size(px(10.))
                                                        .text_color(theme.muted_foreground)
                                                        .child(location.clone()),
                                                );
                                                if let Some(url) = ibis_office_shell::external::https_distribution_url(location) {
                                                    branch = branch.child(
                                                        Button::new(SharedString::from(format!("trust-location-{object_index}-{path_index}")))
                                                            .xsmall()
                                                            .label(ibis_office_shell::i18n::text("structured-preview.trust-open-location"))
                                                            .on_click(move |_, _, cx| {
                                                                ibis_office_shell::external::open_url(url.as_str(), cx);
                                                            }),
                                                    );
                                                }
                                            }
                                            for (index, cert) in path.certificates.iter().enumerate() {
                                                let report = ibis_formats::pki::Inspection {
                                                    byte_size: object.embedded[cert.embedded].byte_size,
                                                    file_offsets: false,
                                                    warnings: Vec::new(),
                                                    objects: vec![object.embedded[cert.embedded].clone()],
                                                };
                                                let label = cert.subject.clone();
                                                branch = branch.child(div()
                                                    .id(SharedString::from(format!("trust-cert-{object_index}-{path_index}-{index}")))
                                                    .cursor_pointer().text_size(px(10.)).text_color(theme.primary)
                                                    .child(format!("↳ {label}"))
                                                    .on_click(cx.listener(move |_, _, _, cx| {
                                                        if let Err(error) = ibis_office_shell::structured_preview::show_pki(
                                                            &report, label.clone().into(), cx,
                                                        ) {
                                                            log::warn!("Cannot open trust-list certificate: {error}");
                                                        }
                                                    })));
                                            }
                                            content = content.child(branch);
                                        }
                                        if let Some(error) = &view.pki_search_error {
                                            content = content.child(div().text_size(px(10.)).child(error.clone()));
                                        }
                                        continue;
                                    }
                                    if object.kind != ibis_formats::pki::Kind::Crl {
                                        continue;
                                    }
                                    content = content.child(div().text_size(px(10.)).child(
                                        ibis_office_shell::i18n::text("structured-preview.pki-serial"),
                                    ));
                                    content = content.child(div().text_size(px(10.)).child("serial:01AB · page:2"));
                                    if let Some(error) = &view.pki_search_error {
                                        content = content.child(div().text_size(px(10.)).child(error.clone()));
                                    } else if (raw_search.starts_with("serial:") || raw_search.starts_with("page:"))
                                        && let Some(table) = object.tables.iter().find(|table| table.title == "Revocation entries")
                                    {
                                        content = content.child(div().text_size(px(10.)).child(
                                            if table.rows.is_empty() {
                                                format!("0 / {}", table.total)
                                            } else {
                                                format!("{}–{} / {}", table.start + 1, table.start + table.rows.len(), table.total)
                                            },
                                        ));
                                        for row in &table.rows {
                                            content = content.child(div().text_size(px(10.)).child(row.join(" · ")));
                                        }
                                    }
                                }
                            }

                            if !view.records.is_empty() {
                                let mut recbox = v_flex()
                                    .gap(px(2.))
                                    .py(px(4.))
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(format!(
                                                "構造レコード / チャンク ({} 件 · クリックで移動)",
                                                view.records.len()
                                            )),
                                    );
                                for (idx, rec) in view.records.iter().take(if view.pki.is_some() { 256 } else { 24 }).enumerate() {
                                    let rec_off = rec.offset;
                                    recbox = recbox.child(
                                        h_flex()
                                            .id(SharedString::from(format!("ws-bin-rec:{idx}")))
                                            .cursor_pointer()
                                            .justify_between()
                                            .gap(px(4.))
                                            .rounded(px(3.))
                                            .px(px(4.))
                                            .py(px(2.))
                                            .hover(|h| h.bg(theme.secondary))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.binary_offset = rec_off;
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .text_size(px(9.5))
                                                    .font_family(mono.clone())
                                                    .text_color(theme.primary)
                                                    .child(format!("0x{:06X}", rec.offset)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(9.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .child(rec.kind.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(px(9.5))
                                                    .font_family(mono.clone())
                                                    .text_color(theme.muted_foreground)
                                                    .truncate()
                                                    .child(rec.detail.clone()),
                                            ),
                                    );
                                }
                                content = content.child(recbox);
                            }

                            if !view.overlay.is_empty() {
                                let mut obox = v_flex()
                                    .gap(px(2.))
                                    .py(px(4.))
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(format!(
                                                "構造オーバーレイ ({} フィールド · クリックで移動)",
                                                view.overlay.len()
                                            )),
                                    );
                                for (idx, f) in view.overlay.iter().enumerate() {
                                    let f_off = f.offset;
                                    let is_cur = view.offset >= f.offset
                                        && view.offset < f.offset.saturating_add(f.len);
                                    obox = obox.child(
                                        h_flex()
                                            .id(SharedString::from(format!("ws-bin-ovl:{idx}")))
                                            .cursor_pointer()
                                            .justify_between()
                                            .gap(px(4.))
                                            .rounded(px(3.))
                                            .px(px(4.))
                                            .py(px(2.))
                                            .when(is_cur, |d| d.bg(theme.primary.opacity(0.12)))
                                            .hover(|h| h.bg(theme.secondary))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.binary_offset = f_off;
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .text_size(px(9.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.primary)
                                                    .child(f.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(px(9.5))
                                                    .font_family(mono.clone())
                                                    .text_color(if f.out_of_bounds {
                                                        theme.danger
                                                    } else {
                                                        theme.foreground
                                                    })
                                                    .truncate()
                                                    .child(f.value.clone()),
                                            ),
                                    );
                                }
                                content = content.child(obox);
                            }

                            for (idx, line) in view.hex_lines.iter().enumerate() {
                                let mut cells_row = h_flex().flex_1().min_w_0().gap(px(2.)).items_center();
                                for (cidx, cell) in line.cells.iter().enumerate() {
                                    let c_off = cell.offset;
                                    let is_head = c_off == view.offset;
                                    let in_scalar =
                                        c_off >= view.offset && c_off < view.offset.saturating_add(8);
                                    let fg = match cell.kind {
                                        ByteKind::Null => theme.muted_foreground.opacity(0.5),
                                        ByteKind::Ascii => rgb(0x10b981).into(),
                                        ByteKind::High => theme.primary,
                                        ByteKind::Control => rgb(0xf59e0b).into(),
                                    };
                                    if cidx == 8 {
                                        cells_row = cells_row.child(div().w(px(3.)));
                                    }
                                    cells_row = cells_row.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "ws-bin-cell:{idx}:{cidx}"
                                            )))
                                            .cursor_pointer()
                                            .rounded(px(2.))
                                            .px(px(1.))
                                            .text_size(px(8.5))
                                            .font_family(mono.clone())
                                            .text_color(fg)
                                            .when(in_scalar && !is_head, |d| {
                                                d.bg(theme.primary.opacity(0.14))
                                            })
                                            .when(is_head, |d| {
                                                d.bg(theme.primary)
                                                    .text_color(theme.primary_foreground)
                                            })
                                            .hover(|h| h.bg(theme.secondary))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.binary_offset = c_off;
                                                cx.notify();
                                            }))
                                            .child(format!("{:02X}", cell.byte)),
                                    );
                                }
                                content = content.child(
                                    h_flex()
                                        .gap(px(5.))
                                        .items_center()
                                        .py(px(1.))
                                        .child(
                                            div()
                                                .text_size(px(8.5))
                                                .font_family(mono.clone())
                                                .text_color(theme.primary)
                                                .child(format!("{:06X}", line.offset)),
                                        )
                                        .child(cells_row)
                                        .child(
                                            div()
                                                .text_size(px(8.5))
                                                .font_family(mono.clone())
                                                .text_color(theme.muted_foreground)
                                                .child(line.text.clone()),
                                        ),
                                );
                            }

                            let s = &view.scalars;
                            let fmt_opt = |v: Option<String>| v.unwrap_or_else(|| "—".to_string());
                            let scalar_row = |k1: &'static str, v1: String, k2: &'static str, v2: String| {
                                h_flex()
                                    .gap(px(8.))
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(px(9.5))
                                                    .text_color(theme.muted_foreground)
                                                    .child(k1),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(9.5))
                                                    .font_family(mono.clone())
                                                    .child(v1),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(px(9.5))
                                                    .text_color(theme.muted_foreground)
                                                    .child(k2),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(9.5))
                                                    .font_family(mono.clone())
                                                    .child(v2),
                                            ),
                                    )
                            };
                            content = content.child(
                                v_flex()
                                    .gap(px(3.))
                                    .pt(px(6.))
                                    .border_t_1()
                                    .border_color(theme.border)
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(format!("スカラー値 (@ 0x{:06X})", view.offset)),
                                    )
                                    .child(scalar_row(
                                        "u8",
                                        fmt_opt(s.u8_val.map(|v| format!("{v} (0x{v:02X})"))),
                                        "i16",
                                        fmt_opt(s.i16_le.map(|v| v.to_string())),
                                    ))
                                    .child(scalar_row(
                                        "u32 LE",
                                        fmt_opt(s.u32_le.map(|v| v.to_string())),
                                        "u32 BE",
                                        fmt_opt(s.u32_be.map(|v| v.to_string())),
                                    ))
                                    .child(scalar_row(
                                        "f32 LE",
                                        fmt_opt(s.f32_le.map(|v| format!("{v:.4}"))),
                                        "f64 LE",
                                        fmt_opt(s.f64_le.map(|v| format!("{v:.4}"))),
                                    )),
                            );

                            if !view.strings.is_empty() {
                                let mut sbox = v_flex()
                                    .gap(px(2.))
                                    .pt(px(6.))
                                    .border_t_1()
                                    .border_color(theme.border)
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(format!(
                                                "抽出文字列 ({} 件 · クリックでジャンプ)",
                                                view.strings.len()
                                            )),
                                    );
                                for (idx, item) in view.strings.iter().take(20).enumerate() {
                                    let jump_off = item.offset & !0xF;
                                    sbox = sbox.child(
                                        h_flex()
                                            .id(SharedString::from(format!("ws-bin-str:{idx}")))
                                            .cursor_pointer()
                                            .gap(px(4.))
                                            .rounded(px(3.))
                                            .px(px(3.))
                                            .py(px(1.))
                                            .hover(|h| h.bg(theme.secondary))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.binary_offset = jump_off;
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .text_size(px(9.5))
                                                    .font_family(mono.clone())
                                                    .text_color(theme.primary)
                                                    .child(format!("0x{:06X}", item.offset)),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(px(9.5))
                                                    .font_family(mono.clone())
                                                    .text_color(theme.muted_foreground)
                                                    .truncate()
                                                    .child(format!("[{}] {}", item.encoding, item.value)),
                                            ),
                                    );
                                }
                                content = content.child(sbox);
                            }

                            // Binary Diff against another open tab
                            if let (Some(vault), Some(rel)) = (vault_opt.as_ref(), rel_opt.as_deref()) {
                                let other_rels: Vec<String> = self
                                    .panes
                                    .iter()
                                    .flat_map(|p| p.tabs.iter())
                                    .filter_map(|t| t.path.as_deref())
                                    .filter_map(|p| vault.relative_path_for(p))
                                    .filter(|r| r != rel)
                                    .take(3)
                                    .collect();
                                if !other_rels.is_empty() || self.binary_compare_rel.is_some() {
                                    let mut dbox = v_flex()
                                        .gap(px(4.))
                                        .pt(px(6.))
                                        .border_t_1()
                                        .border_color(theme.border)
                                        .child(
                                            h_flex()
                                                .justify_between()
                                                .items_center()
                                                .child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .child("バイナリ差分比較"),
                                                )
                                                .when(self.binary_compare_rel.is_some(), |d| {
                                                    d.child(
                                                        div()
                                                            .id("ws-bin-diff-clear")
                                                            .cursor_pointer()
                                                            .rounded(px(3.))
                                                            .px(px(5.))
                                                            .py(px(1.))
                                                            .bg(theme.secondary)
                                                            .text_size(px(9.5))
                                                            .child("閉じる")
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.binary_compare_rel = None;
                                                                cx.notify();
                                                            })),
                                                    )
                                                }),
                                        );
                                    if !other_rels.is_empty() {
                                        let mut btns = h_flex().gap(px(4.)).flex_wrap();
                                        for (idx, orel) in other_rels.into_iter().enumerate() {
                                            let label = orel
                                                .rsplit('/')
                                                .next()
                                                .unwrap_or(&orel)
                                                .to_string();
                                            let active =
                                                self.binary_compare_rel.as_deref() == Some(orel.as_str());
                                            btns = btns.child(
                                                div()
                                                    .id(SharedString::from(format!("ws-bin-cmp:{idx}")))
                                                    .cursor_pointer()
                                                    .rounded(px(4.))
                                                    .px(px(6.))
                                                    .py(px(2.))
                                                    .text_size(px(9.5))
                                                    .when(active, |d| {
                                                        d.bg(theme.primary)
                                                            .text_color(theme.primary_foreground)
                                                    })
                                                    .when(!active, |d| {
                                                        d.bg(theme.secondary)
                                                            .text_color(theme.muted_foreground)
                                                            .hover(|h| h.bg(theme.muted))
                                                    })
                                                    .child(label)
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.binary_compare_rel = Some(orel.clone());
                                                        cx.notify();
                                                    })),
                                            );
                                        }
                                        dbox = dbox.child(btns);
                                    }
                                    if let Some(cmp_rel) = &self.binary_compare_rel {
                                        #[cfg(not(target_family = "wasm"))]
                                        let diff_res =
                                            diff_files_for_panel(&path, &vault.root().join(cmp_rel));
                                        #[cfg(target_family = "wasm")]
                                        let diff_res = match (
                                            wasm_bytes.as_deref(),
                                            vault.bytes_for(cmp_rel),
                                        ) {
                                            (Some(a), Some(b)) => {
                                                Ok(crate::binary_panel::diff_bytes_for_panel(a, &b))
                                            }
                                            _ => Err(format!(
                                                "比較対象「{cmp_rel}」のバイナリが未取得です。一度タブで開いてください。"
                                            )),
                                        };
                                        match diff_res {
                                            Err(e) => {
                                                dbox = dbox.child(
                                                    div()
                                                        .text_size(px(9.5))
                                                        .text_color(theme.danger)
                                                        .child(e),
                                                );
                                            }
                                            Ok(diff) => {
                                                dbox = dbox.child(
                                                    div()
                                                        .text_size(px(9.5))
                                                        .font_family(mono.clone())
                                                        .text_color(theme.muted_foreground)
                                                        .child(format!(
                                                            "一致長 {} B · 差分 {} B ({} runs)",
                                                            diff.common_prefix_len,
                                                            diff.total_diff_bytes,
                                                            diff.diff_runs.len()
                                                        )),
                                                );
                                                for (idx, run) in
                                                    diff.diff_runs.iter().take(12).enumerate()
                                                {
                                                    let r_off = run.offset;
                                                    dbox = dbox.child(
                                                        h_flex()
                                                            .id(SharedString::from(format!(
                                                                "ws-bin-diff:{idx}"
                                                            )))
                                                            .cursor_pointer()
                                                            .gap(px(4.))
                                                            .rounded(px(3.))
                                                            .px(px(3.))
                                                            .py(px(1.))
                                                            .hover(|h| h.bg(theme.secondary))
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.binary_offset = r_off;
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child(
                                                                div()
                                                                    .text_size(px(9.))
                                                                    .font_family(mono.clone())
                                                                    .text_color(theme.primary)
                                                                    .child(format!("0x{:06X}", run.offset)),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .text_size(px(9.))
                                                                    .font_family(mono.clone())
                                                                    .text_color(theme.muted_foreground)
                                                                    .truncate()
                                                                    .child(format!(
                                                                        "{} → {}",
                                                                        run.hex_a, run.hex_b
                                                                    )),
                                                            ),
                                                    );
                                                }
                                            }
                                        }
                                    }
                                    content = content.child(dbox);
                                }
                            }
                        }
                        }
                    }
                    None => {
                        content = content.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("ファイルを開くと形式推定・エントロピー・コンテナ構造・バイナリダンプが表示されます。"),
                        );
                    }
                }
            }
            RightPanelKind::Graph => match (&self.vault, active_rel.as_deref()) {
                (Some(vault), Some(rel)) => {
                    let is_md = |p: &str| {
                        let l = p.to_ascii_lowercase();
                        l.ends_with(".md") || l.ends_with(".markdown")
                    };
                    let mut incoming: Vec<String> = vault
                        .backlinks_for(rel)
                        .into_iter()
                        .map(|b| b.path)
                        .collect();
                    let mut outgoing = vault.outgoing_links_for(rel);
                    if self.graph_filter_markdown_only {
                        incoming.retain(|p| is_md(p));
                        outgoing.retain(|p| is_md(p));
                    }
                    let mut hop2_links: Vec<(String, String, LinkDirection)> = Vec::new();
                    if self.graph_hops >= 2 {
                        let mut hop1_nodes: Vec<String> = incoming.clone();
                        for out_p in &outgoing {
                            if !hop1_nodes.contains(out_p) {
                                hop1_nodes.push(out_p.clone());
                            }
                        }
                        for n in hop1_nodes.into_iter().take(16) {
                            for b in vault.backlinks_for(&n) {
                                if !self.graph_filter_markdown_only || is_md(&b.path) {
                                    hop2_links.push((n.clone(), b.path, LinkDirection::Incoming));
                                }
                            }
                            for o in vault.outgoing_links_for(&n) {
                                if !self.graph_filter_markdown_only || is_md(&o) {
                                    hop2_links.push((n.clone(), o, LinkDirection::Outgoing));
                                }
                            }
                        }
                    }

                    content = content.child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .pb_1()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        Button::new("graph-hops-btn")
                                            .ghost()
                                            .xsmall()
                                            .label(if self.graph_hops >= 2 {
                                                "2-hop"
                                            } else {
                                                "1-hop"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.graph_hops =
                                                    if this.graph_hops >= 2 { 1 } else { 2 };
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("graph-filter-btn")
                                            .ghost()
                                            .xsmall()
                                            .label(if self.graph_filter_markdown_only {
                                                "MDのみ"
                                            } else {
                                                "全形式"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.graph_filter_markdown_only =
                                                    !this.graph_filter_markdown_only;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                Button::new("graph-expand-btn")
                                    .ghost()
                                    .xsmall()
                                    .label(if self.graph_expanded { "縮小" } else { "拡大" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.graph_expanded = !this.graph_expanded;
                                        cx.notify();
                                    })),
                            ),
                    );

                    let graph_w = (width - 16.0).max(180.0);
                    let graph_h = if self.graph_expanded { 420.0_f32 } else { 280.0_f32 };
                    let layout = crate::local_graph::compute_multi_hop_graph_layout(
                        rel,
                        &incoming,
                        &outgoing,
                        &hop2_links,
                        graph_w,
                        graph_h,
                        self.graph_hops,
                    );

                    let edges = layout.edges.clone();
                    let out_color = theme.accent.opacity(0.65);
                    let in_color = theme.muted_foreground.opacity(0.45);
                    let edge_canvas = canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            for edge in &edges {
                                let mut builder = PathBuilder::stroke(px(1.5));
                                builder.move_to(point(
                                    bounds.origin.x + px(edge.from_x),
                                    bounds.origin.y + px(edge.from_y),
                                ));
                                builder.line_to(point(
                                    bounds.origin.x + px(edge.to_x),
                                    bounds.origin.y + px(edge.to_y),
                                ));
                                if let Ok(path) = builder.build() {
                                    let color = match edge.direction {
                                        LinkDirection::Incoming => in_color,
                                        LinkDirection::Outgoing | LinkDirection::Bidirectional => {
                                            out_color
                                        }
                                    };
                                    window.paint_path(path, color);
                                }
                            }
                        },
                    )
                    .absolute()
                    .inset_0();

                    let mut graph_box = div()
                        .id("sorane-local-graph-box")
                        .relative()
                        .w(px(layout.width))
                        .h(px(layout.height))
                        .rounded(px(8.))
                        .bg(theme.background)
                        .border_1()
                        .border_color(theme.border)
                        .overflow_hidden()
                        .child(edge_canvas);

                    for (idx, node) in layout.nodes.iter().enumerate() {
                        let pill_w = if node.is_center { 104.0 } else { 90.0 };
                        let pill_h = 22.0;
                        let left = (node.x - pill_w * 0.5).clamp(4.0, (layout.width - pill_w - 4.0).max(4.0));
                        let top = (node.y - pill_h * 0.5).clamp(4.0, (layout.height - pill_h - 4.0).max(4.0));
                        let full = vault.root().join(&node.path);
                        let prefix = match node.direction {
                            None => "● ",
                            Some(LinkDirection::Outgoing) => "→ ",
                            Some(LinkDirection::Incoming) => "← ",
                            Some(LinkDirection::Bidirectional) => "⇄ ",
                        };
                        let is_center = node.is_center;
                        let node_aria = if is_center {
                            format!("現在のノート: {}", node.label)
                        } else {
                            format!("ノートを開く: {}", node.label)
                        };
                        graph_box = graph_box.child(
                            div()
                                .id(SharedString::from(format!("ws-graph-node:{idx}")))
                                .role(Role::Button)
                                .aria_label(node_aria)
                                .absolute()
                                .left(px(left))
                                .top(px(top))
                                .w(px(pill_w))
                                .h(px(pill_h))
                                .px(px(6.))
                                .rounded(px(11.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(10.5))
                                .border_1()
                                .when(is_center, |d| {
                                    d.bg(theme.accent)
                                        .border_color(theme.accent)
                                        .text_color(theme.accent_foreground)
                                        .font_weight(FontWeight::SEMIBOLD)
                                })
                                .when(!is_center, |d| {
                                    d.cursor_pointer()
                                        .bg(theme.sidebar)
                                        .border_color(theme.border)
                                        .text_color(theme.foreground)
                                        .hover(|h| h.bg(theme.secondary).border_color(theme.accent))
                                })
                                .child(div().truncate().child(format!("{prefix}{}", node.label)))
                                .when(!is_center, |d| {
                                    d.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                        if event.modifiers().platform || event.modifiers().control {
                                            this.open_path_in_split_pane(full.clone(), window, cx);
                                        } else {
                                            this.open_path_in_active_pane(full.clone(), window, cx);
                                        }
                                    }))
                                }),
                        );
                    }

                    content = content
                        .child(graph_box)
                        .child(
                            div()
                                .pt_1()
                                .px_1()
                                .text_size(px(10.5))
                                .text_color(theme.muted_foreground)
                                .child(if layout.edges.is_empty() {
                                    "接続されたノートがありません。[[ノート名]] でリンクを作るとここに表示されます。".to_owned()
                                } else if layout.truncated > 0 {
                                    format!("● 現在 · → 発 · ← 被 · ⇄ 双方向（他 {} 件 · ⌘クリックで分割）", layout.truncated)
                                } else {
                                    "● 現在 · → 発リンク · ← 被リンク · ⇄ 双方向（⌘クリックで分割）".to_owned()
                                }),
                        );
                }
                (None, _) => {
                    content = content.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Vault フォルダを開くとローカルリンクグラフが表示されます。"),
                    );
                }
                (Some(_), None) => {
                    content = content.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Vault 内のノートを開くと周囲のリンク関係が表示されます。"),
                    );
                }
            },
            RightPanelKind::FormAssist => {
                content = content.child(self.render_form_assist_panel(cx));
            }
        }

        let dragging = self.right_sidebar_drag.is_some();
        let weak = cx.entity().downgrade();
        let resize_handle = div()
            .id("sorane-right-resize")
            .relative()
            .w(px(DIVIDER_WIDTH))
            .flex_shrink_0()
            .h_full()
            .cursor_col_resize()
            .bg(theme.border)
            .hover(|h| h.bg(theme.accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.right_sidebar_drag = Some((f32::from(event.position.x), this.right_sidebar_width));
                    cx.notify();
                }),
            )
            .when(dragging, |el| {
                let tracker = weak.clone();
                el.child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            let moving = tracker.clone();
                            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = moving.update(cx, |this, cx| {
                                        if let Some((x0, w0)) = this.right_sidebar_drag {
                                            this.right_sidebar_width = clamp_right_sidebar_width(
                                                w0 + (x0 - f32::from(event.position.x)),
                                            );
                                            cx.notify();
                                        }
                                    });
                                }
                            });
                            let released = tracker.clone();
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = released.update(cx, |this, cx| {
                                        if this.right_sidebar_drag.take().is_some() {
                                            cx.notify();
                                        }
                                    });
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            });

        let dock_tab = |id: &'static str, label: &'static str, active: bool| {
            div()
                .id(id)
                .role(Role::Tab)
                .aria_selected(active)
                .aria_label(label)
                .cursor_pointer()
                .px(px(5.))
                .py(px(3.))
                .rounded(px(4.))
                .text_size(px(11.))
                .when(active, |d| {
                    d.bg(theme.accent)
                        .text_color(theme.accent_foreground)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!active, |d| {
                    d.text_color(theme.muted_foreground)
                        .hover(|h| h.bg(theme.secondary).text_color(theme.foreground))
                })
                .child(label)
        };

        Some(
            h_flex()
                .flex_shrink_0()
                .h_full()
                .child(resize_handle)
                .child(
                    v_flex()
                        .id("sorane-right-sidebar")
                        .role(Role::Complementary)
                        .aria_label("インスペクターとコンテキスト")
                        .w(px(width))
                        .h_full()
                        .min_h_0()
                        .bg(theme.sidebar)
                        .child(
                            h_flex()
                                .id("sorane-right-sidebar-tabs")
                                .role(Role::TabList)
                                .aria_label("右サイドバーパネル")
                                .px_1()
                                .py(px(5.))
                                .gap(px(2.))
                                .items_center()
                                .border_b_1()
                                .border_color(theme.border)
                                .child(
                                    dock_tab(
                                        "ws-right-tab-backlinks",
                                        "リンク",
                                        self.right_panel == RightPanelKind::Backlinks,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.right_panel = RightPanelKind::Backlinks;
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    dock_tab(
                                        "ws-right-tab-outline",
                                        "見出し",
                                        self.right_panel == RightPanelKind::Outline,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.right_panel = RightPanelKind::Outline;
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    dock_tab(
                                        "ws-right-tab-proofread",
                                        "校正",
                                        self.right_panel == RightPanelKind::Proofread,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.right_panel = RightPanelKind::Proofread;
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    dock_tab(
                                        "ws-right-tab-compare",
                                        "比較",
                                        self.right_panel == RightPanelKind::Compare,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.right_panel = RightPanelKind::Compare;
                                        this.refresh_active_comparison(cx);
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    dock_tab(
                                        "ws-right-tab-binary",
                                        "解析",
                                        self.right_panel == RightPanelKind::Binary,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.right_panel = RightPanelKind::Binary;
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    dock_tab(
                                        "ws-right-tab-graph",
                                        "グラフ",
                                        self.right_panel == RightPanelKind::Graph,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.right_panel = RightPanelKind::Graph;
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    dock_tab(
                                        "ws-right-tab-form-assist",
                                        "フォーム",
                                        self.right_panel == RightPanelKind::FormAssist,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.right_panel = RightPanelKind::FormAssist;
                                        cx.notify();
                                    })),
                                )
                                .child(div().flex_1())
                                .child(
                                    dock_tab("ws-right-open-ai", "✨", ai_active)
                                        .aria_label("AI アシスタント")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_ai_assistant_for_active_pane(window, cx);
                                        })),
                                )
                                .child(
                                    dock_tab("ws-right-toggle-inspector", "書式", inspector_active)
                                        .aria_label("書式インスペクター")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_inspector_for_active_pane(cx);
                                        })),
                                )
                                .child(
                                    Button::new("ws-right-close")
                                        .ghost()
                                        .xsmall()
                                        .accessibility_label("右サイドバーを閉じる")
                                        .label("×")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.right_sidebar_open = false;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(content),
                )
                .into_any_element(),
        )
    }
}
