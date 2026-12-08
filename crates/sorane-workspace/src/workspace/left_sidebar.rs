// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! `SoraneWorkspace`: Obsidian-style desktop workspace shell hosting one or more
use super::*;

impl SoraneWorkspace {
    pub(super) fn render_github_panel(&self, has_open_git_vault: bool, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let mut card = v_flex()
            .p_2()
            .gap_2()
            .rounded(px(6.))
            .bg(theme.background)
            .border_1()
            .border_color(theme.border);

        let header_label = match &self.github_session {
            Some(s) => format!("GitHub (@{})", s.login),
            None => "GitHub 連携".to_string(),
        };
        card = card.child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.foreground)
                .child(header_label),
        );

        if let Some((msg, is_err)) = &self.github_status {
            card = card.child(
                div()
                    .text_size(px(11.))
                    .text_color(if *is_err {
                        theme.danger
                    } else {
                        theme.muted_foreground
                    })
                    .child(msg.clone()),
            );
        }

        if let Some(flow) = &self.github_device_flow {
            let verify_url = flow.verification_uri.clone();
            card = card
                .child(
                    div()
                        .p_2()
                        .rounded(px(4.))
                        .bg(theme.secondary)
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .child(format!("認証コード: {}", flow.user_code)),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("ws-gh-open-verify")
                                .xsmall()
                                .primary()
                                .label("ブラウザを開く")
                                .on_click(move |_, _, cx| {
                                    ibis_office_shell::external::open_url(&verify_url, cx);
                                }),
                        )
                        .child(
                            Button::new("ws-gh-cancel-login")
                                .xsmall()
                                .label("キャンセル")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_github_login(cx);
                                })),
                        ),
                );
            return card;
        }

        let Some(_session) = &self.github_session else {
            return card.child(
                Button::new("ws-gh-login")
                    .small()
                    .primary()
                    .disabled(self.github_busy)
                    .label("GitHub でログイン")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.start_github_login(window, cx);
                    })),
            );
        };

        if has_open_git_vault {
            card = card.child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("ws-gh-pull")
                            .xsmall()
                            .disabled(self.github_busy)
                            .label("Pull")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.github_pull_current_vault(window, cx);
                            })),
                    )
                    .child(
                        Button::new("ws-gh-push")
                            .xsmall()
                            .primary()
                            .disabled(self.github_busy)
                            .label("Commit & Push")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.github_push_current_vault(window, cx);
                            })),
                    ),
            );
        }

        if let Some(catalog) = &self.github_catalog {
            if !catalog.installed {
                card = card.child(
                    Button::new("ws-gh-install-app")
                        .xsmall()
                        .label("GitHub App をインストール ↗")
                        .on_click(|_, _, cx| {
                            ibis_office_shell::external::open_url(GITHUB_APP_INSTALL_URL, cx);
                        }),
                );
            } else if !catalog.can_create_repo && !catalog.has_sorane_docs_repo {
                let settings_url = catalog
                    .install_settings_url
                    .clone()
                    .unwrap_or_else(|| "https://github.com/settings/installations".to_string());
                card = card.child(
                    Button::new("ws-gh-app-settings")
                        .xsmall()
                        .label("アプリ設定 (All repos) ↗")
                        .on_click(move |_, _, cx| {
                            ibis_office_shell::external::open_url(&settings_url, cx);
                        }),
                );
            }

            if !has_open_git_vault {
                if !catalog.has_sorane_docs_repo {
                    card = card.child(
                        Button::new("ws-gh-create-soranedocs")
                            .small()
                            .primary()
                            .disabled(self.github_busy)
                            .label("soraneDocs (Private) を作成して開く")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.create_github_soranedocs_repo(window, cx);
                            })),
                    );
                }

                if !catalog.repos.is_empty() {
                    card = card.child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.muted_foreground)
                            .child("接続するリポジトリを選択"),
                    );
                    for (idx, repo) in catalog.repos.iter().take(8).enumerate() {
                        let repo_clone = repo.clone();
                        let label = format!(
                            "{}{}",
                            repo.full_name,
                            if repo.private { " (Private)" } else { "" }
                        );
                        card = card.child(
                            div()
                                .id(SharedString::from(format!("ws-gh-repo:{idx}")))
                                .cursor_pointer()
                                .rounded(px(4.))
                                .px_2()
                                .py(px(4.))
                                .text_xs()
                                .truncate()
                                .hover(|h| h.bg(theme.secondary))
                                .child(label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if !this.github_busy {
                                        this.connect_github_repo(repo_clone.clone(), window, cx);
                                    }
                                })),
                        );
                    }
                }
            }
        }

        card.child(
            h_flex()
                .gap_1()
                .child(
                    Button::new("ws-gh-refresh")
                        .xsmall()
                        .disabled(self.github_busy)
                        .label("更新")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.refresh_github_catalog(window, cx);
                        })),
                )
                .child(
                    Button::new("ws-gh-logout")
                        .xsmall()
                        .label("ログアウト")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.logout_github(cx);
                        })),
                ),
        )
    }

    fn render_inline_create_row(
        &self,
        create: &InlineVaultCreate,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let icon = match create.kind {
            InlineCreateKind::Note => "✎",
            InlineCreateKind::Folder => "📁",
        };
        let mut box_el = v_flex()
            .id("ws-inline-create-row")
            .pl(px(6. + (depth as f32) * 12.))
            .pr_1()
            .py(px(3.))
            .gap(px(3.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.cancel_inline_vault_create(window, cx);
                }
            }))
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .rounded(px(4.))
                    .bg(theme.background)
                    .border_1()
                    .border_color(theme.accent)
                    .px(px(4.))
                    .py(px(2.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .flex_shrink_0()
                            .child(icon),
                    )
                    .child(div().flex_1().min_w_0().child(Input::new(&create.input).xsmall()))
                    .child(
                        Button::new("ws-inline-create-commit")
                            .ghost()
                            .xsmall()
                            .label("↵")
                            .tooltip("作成 (Enter)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.commit_inline_vault_create(false, window, cx);
                            })),
                    )
                    .child(
                        Button::new("ws-inline-create-cancel")
                            .ghost()
                            .xsmall()
                            .label("×")
                            .tooltip("キャンセル (Esc)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cancel_inline_vault_create(window, cx);
                            })),
                    ),
            );
        if let Some(err) = &create.error {
            box_el = box_el.child(
                div()
                    .px_1()
                    .text_size(px(10.5))
                    .text_color(theme.danger)
                    .child(err.clone()),
            );
        }
        box_el
    }

    pub(super) fn render_left_sidebar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.left_sidebar_open {
            return None;
        }
        let theme = cx.theme().clone();
        let width = clamp_left_sidebar_width(self.left_sidebar_width);
        let active_rel = self.active_vault_relative(cx);
        let raw_query = self.vault_filter.read(cx).value().trim().to_owned();
        let query = raw_query.to_lowercase();

        let header_title = match self.left_panel {
            LeftPanelKind::Vault => self
                .vault
                .as_ref()
                .map(|v| v.display_name())
                .unwrap_or_else(|| "Vault".to_owned()),
            LeftPanelKind::Search => "全文検索".to_owned(),
            LeftPanelKind::Tags => "タグ".to_owned(),
            LeftPanelKind::Git => "Git".to_owned(),
        };

        let mut list = v_flex()
            .id("sorane-left-sidebar-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_1()
            .gap(px(1.));

        match (&self.vault, self.left_panel) {
            (None, _) => {
                list = list.child(
                    v_flex()
                        .p_3()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("フォルダまたは Obsidian Vault を開くと、ツリー・全文検索・バックリンクが使えます。"),
                        )
                        .child(
                            Button::new("vault-empty-open")
                                .small()
                                .label("フォルダを開く…")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pick_vault_folder(window, cx);
                                })),
                        )
                        .child(self.render_github_panel(false, cx)),
                );
            }
            (Some(vault), LeftPanelKind::Vault) => {
                if query.is_empty() {
                    if let Some(create) = self.inline_vault_create.as_ref()
                        && create.parent_dir.is_empty()
                    {
                        list = list.child(self.render_inline_create_row(create, 0, cx));
                    }
                    let rows = build_vault_tree_rows_with_dirs(
                        vault.files(),
                        &self.created_empty_dirs,
                        &self.collapsed_dirs,
                    );
                    if rows.is_empty() && self.inline_vault_create.is_none() {
                        list = list.child(
                            v_flex()
                                .p_3()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("まだメモがありません。下のボタンから新しい Markdown メモを作成できます。"),
                                )
                                .child(
                                    Button::new("ws-vault-first-note")
                                        .small()
                                        .primary()
                                        .label("+ 最初のメモを作成")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.start_inline_vault_create(
                                                InlineCreateKind::Note,
                                                "",
                                                window,
                                                cx,
                                            );
                                        })),
                                ),
                        );
                    }
                    for row in rows.into_iter().take(TREE_ROW_LIMIT) {
                        match row {
                            VaultTreeRow::Dir {
                                path,
                                name,
                                depth,
                                collapsed,
                            } => {
                                let marker = if collapsed { "▸" } else { "▾" };
                                let key = path.clone();
                                let dir_for_new = path.clone();
                                list = list.child(
                                    h_flex()
                                        .id(SharedString::from(format!("ws-dir:{path}")))
                                        .cursor_pointer()
                                        .rounded(px(4.))
                                        .pl(px(6. + (depth as f32) * 12.))
                                        .pr_1()
                                        .py(px(3.))
                                        .gap_1()
                                        .items_center()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .hover(|h| h.bg(theme.secondary).text_color(theme.foreground))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(format!("{marker} {name}")),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!("ws-dir-new-note:{path}")))
                                                .px(px(4.))
                                                .rounded(px(3.))
                                                .text_size(px(11.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.muted_foreground)
                                                .hover(|h| h.bg(theme.background).text_color(theme.foreground))
                                                .tooltip(|window, cx| {
                                                    gpui_kit::component::tooltip::Tooltip::new(
                                                        "このフォルダに新しいメモを作成",
                                                    )
                                                    .build(window, cx)
                                                })
                                                .child("+")
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.start_inline_vault_create(
                                                        InlineCreateKind::Note,
                                                        dir_for_new.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !this.collapsed_dirs.remove(&key) {
                                                this.collapsed_dirs.insert(key.clone());
                                            }
                                            cx.notify();
                                        })),
                                );
                                if let Some(create) = self.inline_vault_create.as_ref()
                                    && create.parent_dir == path
                                {
                                    list = list.child(self.render_inline_create_row(
                                        create,
                                        depth + 1,
                                        cx,
                                    ));
                                }
                            }
                            VaultTreeRow::File { path, name, depth } => {
                                let is_active = active_rel.as_deref() == Some(path.as_str());
                                let full_path = vault.root().join(&path);
                                let split_path = full_path.clone();
                                list = list.child(
                                    h_flex()
                                        .id(SharedString::from(format!("ws-file:{path}")))
                                        .cursor_pointer()
                                        .rounded(px(4.))
                                        .pl(px(14. + (depth as f32) * 12.))
                                        .pr_1()
                                        .py(px(3.))
                                        .gap_1()
                                        .items_center()
                                        .when(is_active, |r| {
                                            r.bg(theme.accent)
                                                .text_color(theme.accent_foreground)
                                                .font_weight(FontWeight::MEDIUM)
                                        })
                                        .when(!is_active, |r| {
                                            r.text_color(theme.foreground)
                                                .hover(|h| h.bg(theme.secondary))
                                        })
                                        .child(div().flex_1().min_w_0().text_xs().truncate().child(name))
                                        .child(
                                            div()
                                                .id(SharedString::from(format!("ws-file-split:{path}")))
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
                                            this.open_path_in_active_pane(full_path.clone(), window, cx);
                                        })),
                                );
                            }
                        }
                    }
                } else {
                    let mut match_count = 0usize;
                    for rel in vault
                        .files()
                        .iter()
                        .filter(|p| vault.matches_query(p, &query))
                        .take(TREE_ROW_LIMIT)
                    {
                        match_count += 1;
                        let is_active = active_rel.as_deref() == Some(rel.as_str());
                        let full_path = vault.root().join(rel);
                        list = list.child(
                            div()
                                .id(SharedString::from(format!("ws-match:{rel}")))
                                .cursor_pointer()
                                .rounded(px(4.))
                                .px_2()
                                .py(px(4.))
                                .text_xs()
                                .when(is_active, |r| r.bg(theme.accent).text_color(theme.accent_foreground))
                                .when(!is_active, |r| r.hover(|h| h.bg(theme.secondary)))
                                .child(div().truncate().child(rel.clone()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_path_in_active_pane(full_path.clone(), window, cx);
                                })),
                        );
                    }
                    if let Some((new_rel, new_full_path)) =
                        crate::session::resolve_new_markdown_note_in_dir(
                            vault.root(),
                            "",
                            &raw_query,
                        )
                        && !vault
                            .files()
                            .iter()
                            .any(|f| f.eq_ignore_ascii_case(&new_rel))
                    {
                        let create_label = if match_count == 0 {
                            format!("+ \"{new_rel}\" を新規作成 (Enter)")
                        } else {
                            format!("+ \"{new_rel}\" を新規作成")
                        };
                        list = list.child(
                            div()
                                .id("ws-filter-create-note")
                                .cursor_pointer()
                                .mt_1()
                                .rounded(px(4.))
                                .px_2()
                                .py(px(5.))
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.accent_foreground)
                                .bg(theme.accent)
                                .hover(|h| h.opacity(0.9))
                                .child(div().truncate().child(create_label))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.vault_filter
                                        .update(cx, |s, cx| s.set_value("", window, cx));
                                    this.create_and_open_vault_note(
                                        new_full_path.clone(),
                                        &new_rel,
                                        false,
                                        window,
                                        cx,
                                    );
                                })),
                        );
                    }
                }
                if !vault.has_git() {
                    list = list.child(
                        v_flex()
                            .mt_3()
                            .mx_1()
                            .p_2()
                            .gap_1()
                            .rounded(px(6.))
                            .bg(theme.background)
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme.muted_foreground)
                                    .child("ローカル保存中 · クラウド同期する場合は GitHub に接続できます。"),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .flex_wrap()
                                    .child(
                                        Button::new("ws-vault-cloud-sync")
                                            .xsmall()
                                            .label("GitHub でクラウド同期…")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.left_panel = LeftPanelKind::Git;
                                                cx.notify();
                                            })),
                                    )
                                    .when(cfg!(not(target_family = "wasm")), |row| {
                                        row.child(
                                            Button::new("ws-vault-google-drive-save")
                                                .xsmall()
                                                .label("Google Drive に保存")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    #[cfg(not(target_family = "wasm"))]
                                                    this.save_active_file_to_google_drive(window, cx);
                                                    #[cfg(target_family = "wasm")]
                                                    let _ = (this, window, cx);
                                                })),
                                        )
                                    }),
                            ),
                    );
                }
            }
            (Some(vault), LeftPanelKind::Search) => {
                if query.is_empty() {
                    list = list.child(
                        div()
                            .p_2()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("キーワードを入力して Vault 内の Markdown を検索…"),
                    );
                } else if self.cached_search_hits.is_empty() {
                    list = list.child(
                        div()
                            .p_2()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("一致する箇所がありません"),
                    );
                } else {
                    for (idx, hit) in self.cached_search_hits.iter().enumerate() {
                        let full_path = vault.root().join(&hit.path);
                        list = list.child(
                            v_flex()
                                .id(SharedString::from(format!("ws-hit:{idx}:{}", hit.path)))
                                .cursor_pointer()
                                .rounded(px(4.))
                                .px_2()
                                .py(px(4.))
                                .hover(|h| h.bg(theme.secondary))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .truncate()
                                        .child(format!("{} · L{}", hit.path, hit.line)),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(hit.excerpt.clone()),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_path_in_active_pane(full_path.clone(), window, cx);
                                })),
                        );
                    }
                }
            }
            (Some(vault), LeftPanelKind::Tags) => {
                if let Some(selected) = self.selected_tag.clone() {
                    let matching = vault.files_with_tag(&selected);
                    list = list.child(
                        h_flex()
                            .px_2()
                            .py(px(4.))
                            .gap_1()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(theme.accent)
                                    .text_color(theme.accent_foreground)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(format!("#{selected}")),
                            )
                            .child(
                                Button::new("ws-tag-clear")
                                    .ghost()
                                    .xsmall()
                                    .label("すべて")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.selected_tag = None;
                                        cx.notify();
                                    })),
                            ),
                    );
                    let filtered: Vec<String> = matching
                        .into_iter()
                        .filter(|p| query.is_empty() || p.to_lowercase().contains(&query))
                        .collect();
                    if filtered.is_empty() {
                        list = list.child(
                            div()
                                .p_2()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("該当するノートがありません"),
                        );
                    } else {
                        for (idx, rel) in filtered.into_iter().take(TREE_ROW_LIMIT).enumerate() {
                            let is_active = active_rel.as_deref() == Some(rel.as_str());
                            let full_path = vault.root().join(&rel);
                            let split_path = full_path.clone();
                            list = list.child(
                                h_flex()
                                    .id(SharedString::from(format!("ws-tag-file:{idx}:{rel}")))
                                    .cursor_pointer()
                                    .rounded(px(4.))
                                    .px_2()
                                    .py(px(4.))
                                    .gap_1()
                                    .items_center()
                                    .when(is_active, |r| {
                                        r.bg(theme.accent)
                                            .text_color(theme.accent_foreground)
                                            .font_weight(FontWeight::MEDIUM)
                                    })
                                    .when(!is_active, |r| {
                                        r.text_color(theme.foreground)
                                            .hover(|h| h.bg(theme.secondary))
                                    })
                                    .child(div().flex_1().min_w_0().text_xs().truncate().child(rel))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("ws-tag-file-split:{idx}")))
                                            .px(px(4.))
                                            .rounded(px(3.))
                                            .text_size(px(10.))
                                            .text_color(theme.muted_foreground)
                                            .hover(|h| h.bg(theme.background).text_color(theme.foreground))
                                            .child("◫")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.open_path_in_split_pane(
                                                    split_path.clone(),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_path_in_active_pane(
                                            full_path.clone(),
                                            window,
                                            cx,
                                        );
                                    })),
                            );
                        }
                    }
                } else {
                    let tags: Vec<(String, usize)> = vault
                        .all_tags()
                        .into_iter()
                        .filter(|(t, _)| query.is_empty() || t.to_lowercase().contains(&query))
                        .collect();
                    if tags.is_empty() {
                        list = list.child(
                            div()
                                .p_3()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("タグ（#tag または Frontmatter の tags）が見つかりません。"),
                        );
                    } else {
                        for (idx, (tag, count)) in tags.into_iter().take(TREE_ROW_LIMIT).enumerate() {
                            let chosen = tag.clone();
                            list = list.child(
                                h_flex()
                                    .id(SharedString::from(format!("ws-tag:{idx}:{tag}")))
                                    .cursor_pointer()
                                    .rounded(px(4.))
                                    .px_2()
                                    .py(px(4.))
                                    .gap_2()
                                    .items_center()
                                    .hover(|h| h.bg(theme.secondary))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .truncate()
                                            .child(format!("#{tag}")),
                                    )
                                    .child(
                                        div()
                                            .px(px(5.))
                                            .py(px(1.))
                                            .rounded(px(8.))
                                            .bg(theme.muted)
                                            .text_size(px(10.))
                                            .text_color(theme.muted_foreground)
                                            .child(count.to_string()),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected_tag = Some(chosen.clone());
                                        cx.notify();
                                    })),
                            );
                        }
                    }
                }
            }
            (Some(vault), LeftPanelKind::Git) => {
                if !vault.has_git() {
                    list = list.child(
                        v_flex()
                            .p_3()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("このフォルダは Git リポジトリではありません。"),
                            )
                            .child(self.render_github_panel(false, cx)),
                    );
                } else {
                    let root_for_full_view = vault.root().to_path_buf();
                    let mut git_col = v_flex()
                        .p_2()
                        .gap_2()
                        .child(self.render_github_panel(true, cx));

                    if let Some(snap) = &self.git_snapshot {
                        git_col = git_col
                            .child(
                                v_flex()
                                    .p_2()
                                    .gap_1()
                                    .rounded(px(6.))
                                    .bg(theme.background)
                                    .border_1()
                                    .border_color(theme.border)
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(format!("🌿 {} @ {}", snap.branch, snap.head_short)),
                                    )
                                    .child(
                                        Button::new("ws-git-open-full")
                                            .small()
                                            .label("履歴・差分ビューを開く")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if let Some(editor) = this.active_editor(cx) {
                                                    let root = root_for_full_view.clone();
                                                    editor.update(cx, |e, cx| {
                                                        e.open_git_workspace_for_root(root, window, cx);
                                                    });
                                                }
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .px_1()
                                    .pt_1()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.muted_foreground)
                                    .child(format!("変更されたファイル ({})", snap.changes.len())),
                            );

                        if snap.changes.is_empty() {
                            git_col = git_col.child(
                                div()
                                    .px_1()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("作業ツリーはクリーンです"),
                            );
                        } else {
                            for (idx, change) in snap.changes.iter().enumerate() {
                                let full_path = vault.root().join(&change.path);
                                let split_path = full_path.clone();
                                let badge_color = if change.staged {
                                    theme.accent
                                } else {
                                    theme.muted_foreground
                                };
                                git_col = git_col.child(
                                    h_flex()
                                        .id(SharedString::from(format!("ws-git-chg:{idx}:{}", change.path)))
                                        .cursor_pointer()
                                        .rounded(px(4.))
                                        .px_1()
                                        .py(px(3.))
                                        .gap_1()
                                        .items_center()
                                        .hover(|h| h.bg(theme.secondary))
                                        .child(
                                            div()
                                                .w(px(20.))
                                                .flex_shrink_0()
                                                .text_size(px(10.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(badge_color)
                                                .child(change.status.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_xs()
                                                .truncate()
                                                .child(change.path.clone()),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!("ws-git-chg-cmp:{idx}")))
                                                .px(px(4.))
                                                .rounded(px(3.))
                                                .text_size(px(10.))
                                                .text_color(theme.muted_foreground)
                                                .hover(|h| h.bg(theme.background).text_color(theme.foreground))
                                                .child("⇄")
                                                .on_click(cx.listener({
                                                    let rel = change.path.clone();
                                                    let path = full_path.clone();
                                                    move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.compare_git_change_with_head(path.clone(), rel.clone(), window, cx);
                                                    }
                                                })),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!("ws-git-chg-split:{idx}")))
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
                                            this.open_path_in_active_pane(full_path.clone(), window, cx);
                                        })),
                                );
                            }
                        }

                        git_col = git_col.child(
                            div()
                                .px_1()
                                .pt_2()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.muted_foreground)
                                .child("最近のコミット"),
                        );

                        if snap.commits.is_empty() {
                            git_col = git_col.child(
                                div()
                                    .px_1()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("コミットがありません"),
                            );
                        } else {
                            for (idx, commit) in snap.commits.iter().enumerate() {
                                git_col = git_col.child(
                                    v_flex()
                                        .id(SharedString::from(format!("ws-git-commit:{idx}:{}", commit.short_id)))
                                        .rounded(px(4.))
                                        .px_1()
                                        .py(px(3.))
                                        .child(
                                            div()
                                                .text_xs()
                                                .truncate()
                                                .child(commit.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(theme.muted_foreground)
                                                .truncate()
                                                .child(format!("{} · {}", commit.short_id, commit.date)),
                                        ),
                                );
                            }
                        }
                    } else {
                        git_col = git_col.child(
                            div()
                                .p_2()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Git 状態を読み込み中…"),
                        );
                    }

                    list = list.child(git_col);
                }
            }
        }

        let dragging = self.left_sidebar_drag.is_some();
        let weak = cx.entity().downgrade();
        let resize_handle = div()
            .id("sorane-left-resize")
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
                    this.left_sidebar_drag = Some((f32::from(event.position.x), this.left_sidebar_width));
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
                                        if let Some((x0, w0)) = this.left_sidebar_drag {
                                            this.left_sidebar_width = clamp_left_sidebar_width(
                                                w0 + (f32::from(event.position.x) - x0),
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
                                        if this.left_sidebar_drag.take().is_some() {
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

        Some(
            h_flex()
                .flex_shrink_0()
                .h_full()
                .child(
                    v_flex()
                        .w(px(width))
                        .h_full()
                        .min_h_0()
                        .bg(theme.sidebar)
                        .child(
                            h_flex()
                                .px_2()
                                .py(px(6.))
                                .gap_1()
                                .items_center()
                                .border_b_1()
                                .border_color(theme.border)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .truncate()
                                        .child(header_title),
                                )
                                .when(
                                    self.left_panel == LeftPanelKind::Vault && self.vault.is_some(),
                                    |bar| {
                                        bar.child(
                                            Button::new("ws-vault-header-new-note")
                                                .ghost()
                                                .xsmall()
                                                .label("+")
                                                .tooltip("新しい Markdown メモを作成")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.start_inline_vault_create(
                                                        InlineCreateKind::Note,
                                                        "",
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        )
                                        .child(
                                            Button::new("ws-vault-header-new-folder")
                                                .ghost()
                                                .xsmall()
                                                .label("📁")
                                                .tooltip("新しいフォルダを作成")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.start_inline_vault_create(
                                                        InlineCreateKind::Folder,
                                                        "",
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        )
                                    },
                                )
                                .child(
                                    Button::new("ws-vault-refresh")
                                        .ghost()
                                        .xsmall()
                                        .label("↻")
                                        .tooltip("再読み込み")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            if this.left_panel == LeftPanelKind::Git {
                                                this.refresh_git_snapshot(window, cx);
                                            } else {
                                                this.refresh_vault_folder(window, cx);
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("ws-vault-close")
                                        .ghost()
                                        .xsmall()
                                        .label("×")
                                        .tooltip("サイドバーを閉じる")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.left_sidebar_open = false;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .when(self.left_panel != LeftPanelKind::Git, |col| {
                            col.child(div().p_2().child(Input::new(&self.vault_filter).small()))
                        })
                        .when(
                            self.left_panel == LeftPanelKind::Vault && self.vault.is_some(),
                            |col| {
                                col.child(
                                    h_flex()
                                        .px_2()
                                        .pb(px(6.))
                                        .gap_1()
                                        .flex_wrap()
                                        .child(
                                            Button::new("ws-vault-new-note")
                                                .primary()
                                                .xsmall()
                                                .label("+ 新しいメモ")
                                                .tooltip("Vault に新しい Markdown メモを作成")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.start_inline_vault_create(
                                                        InlineCreateKind::Note,
                                                        "",
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        )
                                        .child(
                                            Button::new("ws-vault-new-folder")
                                                .ghost()
                                                .xsmall()
                                                .label("+ フォルダ")
                                                .tooltip("Vault に新しいフォルダを作成")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.start_inline_vault_create(
                                                        InlineCreateKind::Folder,
                                                        "",
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        )
                                        .child(
                                            Button::new("ws-vault-sync-help")
                                                .ghost()
                                                .xsmall()
                                                .label("ヘルプ更新")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.sync_help_to_active_vault(window, cx);
                                                })),
                                        ),
                                )
                            },
                        )
                        .when_some(self.vault_status.clone(), |col, msg| {
                            col.child(
                                div()
                                    .px_2()
                                    .pb_1()
                                    .text_xs()
                                    .text_color(theme.danger)
                                    .child(msg),
                            )
                        })
                        .child(list),
                )
                .child(resize_handle)
                .into_any_element(),
        )
    }
}
