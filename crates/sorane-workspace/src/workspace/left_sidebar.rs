// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! `SoraneWorkspace`: Obsidian-style desktop workspace shell hosting one or more
use super::*;

#[derive(Clone, Debug)]
struct DraggedVaultEntry {
    rel_path: String,
    is_dir: bool,
    label: String,
}

struct DraggedVaultEntryView(DraggedVaultEntry);

impl Render for DraggedVaultEntryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let icon = if self.0.is_dir { "📁" } else { "📄" };
        h_flex()
            .px_2()
            .py(px(3.))
            .gap_1()
            .rounded(px(4.))
            .bg(theme.background)
            .border_1()
            .border_color(theme.accent)
            .shadow_md()
            .text_xs()
            .text_color(theme.foreground)
            .child(format!("{icon} {}", self.0.label))
    }
}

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
            card = card
                .child(Input::new(&self.github_commit_message).xsmall())
                .child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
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
                        )
                        .child(
                            Button::new("ws-gh-switch-repo")
                                .ghost()
                                .xsmall()
                                .label(if self.github_repo_picker_open {
                                    "一覧を閉じる ▴"
                                } else {
                                    "別リポジトリ ▾"
                                })
                                .tooltip("別の GitHub リポジトリへ切り替え")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.github_repo_picker_open = !this.github_repo_picker_open;
                                    if this.github_repo_picker_open && this.github_catalog.is_none() {
                                        this.refresh_github_catalog(window, cx);
                                    }
                                    cx.notify();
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

            if !has_open_git_vault || self.github_repo_picker_open {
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
                    let repo_query = self.github_repo_filter.read(cx).value().trim().to_owned();
                    let filtered = github::filter_repos(&catalog.repos, &repo_query);
                    let total = catalog.repos.len();
                    let heading = if repo_query.is_empty() {
                        format!("接続するリポジトリを選択 ({total} 件)")
                    } else {
                        format!("接続するリポジトリを選択 ({} / {total} 件)", filtered.len())
                    };
                    card = card
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.muted_foreground)
                                .child(heading),
                        )
                        .child(Input::new(&self.github_repo_filter).xsmall());

                    let mut repo_list = v_flex()
                        .id("ws-gh-repo-list")
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .gap(px(1.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(theme.border)
                        .p(px(2.));

                    if filtered.is_empty() {
                        repo_list = repo_list.child(
                            div()
                                .px_2()
                                .py(px(6.))
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("一致するリポジトリがありません"),
                        );
                    } else {
                        for (idx, repo) in filtered.into_iter().enumerate() {
                            let repo_clone = repo.clone();
                            let label = format!(
                                "{}{}",
                                repo.full_name,
                                if repo.private { " (Private)" } else { "" }
                            );
                            repo_list = repo_list.child(
                                div()
                                    .id(SharedString::from(format!("ws-gh-repo:{idx}:{}", repo.full_name)))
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
                    card = card.child(repo_list);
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

    fn render_inline_rename_row(
        &self,
        rename: &InlineVaultRename,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let icon = if rename.is_dir { "📁" } else { "✎" };
        let mut box_el = v_flex()
            .id("ws-inline-rename-row")
            .pl(px(6. + (depth as f32) * 12.))
            .pr_1()
            .py(px(3.))
            .gap(px(3.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.cancel_inline_vault_rename(window, cx);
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
                    .child(div().flex_1().min_w_0().child(Input::new(&rename.input).xsmall()))
                    .child(
                        Button::new("ws-inline-rename-commit")
                            .ghost()
                            .xsmall()
                            .label("↵")
                            .tooltip("名前を変更 (Enter)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.commit_inline_vault_rename(window, cx);
                            })),
                    )
                    .child(
                        Button::new("ws-inline-rename-cancel")
                            .ghost()
                            .xsmall()
                            .label("×")
                            .tooltip("キャンセル (Esc)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cancel_inline_vault_rename(window, cx);
                            })),
                    ),
            );
        if let Some(err) = &rename.error {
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

    fn render_delete_confirm_row(
        &self,
        pending: &PendingVaultDelete,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let display_name = pending
            .target_rel
            .rsplit_once('/')
            .map(|(_, n)| n)
            .unwrap_or(&pending.target_rel);
        #[cfg(not(target_family = "wasm"))]
        let prompt = if pending.is_dir {
            format!("フォルダ「{display_name}」を .trash へ移動しますか？")
        } else {
            format!("「{display_name}」を .trash へ移動しますか？")
        };
        #[cfg(target_family = "wasm")]
        let prompt = if pending.is_dir {
            format!("フォルダ「{display_name}」と中身を削除しますか？")
        } else {
            format!("「{display_name}」を削除しますか？")
        };
        #[cfg(not(target_family = "wasm"))]
        let confirm_label = ".trashへ移動";
        #[cfg(target_family = "wasm")]
        let confirm_label = "削除";
        v_flex()
            .pl(px(10. + (depth as f32) * 12.))
            .pr_1()
            .py(px(4.))
            .my(px(2.))
            .gap_1()
            .rounded(px(4.))
            .bg(theme.background)
            .border_1()
            .border_color(theme.danger)
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.danger)
                    .child(prompt),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("ws-vault-delete-confirm")
                            .danger()
                            .xsmall()
                            .label(confirm_label)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_vault_delete(window, cx);
                            })),
                    )
                    .child(
                        Button::new("ws-vault-delete-cancel")
                            .ghost()
                            .xsmall()
                            .label("キャンセル")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_vault_delete(cx);
                            })),
                    ),
            )
    }

    fn render_recent_vaults_section(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.recent_vaults.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let current_root = self.vault.as_ref().map(|v| v.root().to_path_buf());
        let mut card = v_flex()
            .p_2()
            .gap_1()
            .rounded(px(6.))
            .bg(theme.background)
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child("最近開いた Vault"),
            );
        for (idx, root) in self.recent_vaults.iter().take(8).enumerate() {
            let is_current = current_root
                .as_deref()
                .is_some_and(|cur| same_workspace_file(cur, root));
            let label = root
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("Vault")
                .to_owned();
            let path_for_click = root.clone();
            card = card.child(
                h_flex()
                    .id(SharedString::from(format!("ws-recent-vault:{idx}")))
                    .cursor_pointer()
                    .rounded(px(4.))
                    .px_2()
                    .py(px(4.))
                    .gap_1()
                    .items_center()
                    .when(is_current, |r| {
                        r.bg(theme.accent)
                            .text_color(theme.accent_foreground)
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(!is_current, |r| {
                        r.text_color(theme.foreground)
                            .hover(|h| h.bg(theme.secondary))
                    })
                    .child(div().flex_1().min_w_0().text_xs().truncate().child(label))
                    .when(is_current, |r| {
                        r.child(div().text_size(px(10.)).child("現在"))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.vault_switcher_open = false;
                        if !is_current {
                            this.open_vault_path(path_for_click.clone(), window, cx);
                        }
                        cx.notify();
                    })),
            );
        }
        Some(card)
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

        let list_role = match (&self.vault, self.left_panel) {
            (Some(_), LeftPanelKind::Vault) if query.is_empty() => Role::Tree,
            _ => Role::List,
        };
        let mut list = v_flex()
            .id("sorane-left-sidebar-list")
            .role(list_role)
            .aria_label(header_title.clone())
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
                        .child(
                            Button::new("vault-empty-sample")
                                .small()
                                .outline()
                                .label("サンプル Vault を試す")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_sample_vault_demo(window, cx);
                                })),
                        )
                        .children(self.render_recent_vaults_section(cx))
                        .child(self.render_github_panel(false, cx)),
                );
            }
            (Some(vault), LeftPanelKind::Vault) => {
                if self.vault_switcher_open {
                    let mut switcher = v_flex().p_1().gap_1();
                    if let Some(recent_card) = self.render_recent_vaults_section(cx) {
                        switcher = switcher.child(recent_card);
                    }
                    switcher = switcher.child(
                        Button::new("ws-vault-switcher-open-other")
                            .xsmall()
                            .label("別のフォルダを開く…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.vault_switcher_open = false;
                                this.pick_vault_folder(window, cx);
                            })),
                    );
                    list = list.child(switcher);
                }
                if query.is_empty() {
                    if !self.bookmarks.is_empty() {
                        let mut bm_box = v_flex()
                            .px_2()
                            .py_1()
                            .gap(px(2.))
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.muted_foreground)
                                    .child("★ ブックマーク"),
                            );
                        let mut any_bm = false;
                        for (idx, rel) in self.bookmarks.iter().enumerate() {
                            if !vault.files().iter().any(|p| p == rel) {
                                continue;
                            }
                            any_bm = true;
                            let path_open = vault.root().join(rel);
                            let rel_remove = rel.clone();
                            let name = rel.rsplit('/').next().unwrap_or(rel).to_owned();
                            bm_box = bm_box.child(
                                h_flex()
                                    .id(SharedString::from(format!("ws-bm-{idx}")))
                                    .px_1()
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .hover(|s| s.bg(theme.secondary))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("ws-bm-open-{idx}")))
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .cursor_pointer()
                                            .child(format!("★ {name}"))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_path_in_active_pane(
                                                    path_open.clone(),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!("ws-bm-del-{idx}")))
                                            .ghost()
                                            .xsmall()
                                            .label("×")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.toggle_bookmark(&rel_remove, cx);
                                            })),
                                    ),
                            );
                        }
                        if any_bm {
                            list = list.child(bm_box);
                        }
                    }

                    let templates: Vec<&String> = vault
                        .files()
                        .iter()
                        .filter(|f| {
                            let lower = f.to_ascii_lowercase();
                            (lower.starts_with("templates/") || lower.starts_with("_templates/"))
                                && (lower.ends_with(".md")
                                    || lower.ends_with(".markdown")
                                    || lower.ends_with(".txt"))
                        })
                        .collect();
                    if !templates.is_empty() {
                        let mut tpl_box = v_flex()
                            .px_2()
                            .py_1()
                            .gap(px(2.))
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.muted_foreground)
                                    .child("📄 テンプレート"),
                            );
                        for (idx, rel) in templates.into_iter().take(12).enumerate() {
                            let tpl_path = vault.root().join(rel);
                            let tpl_name = rel.rsplit('/').next().unwrap_or(rel).to_owned();
                            let stem = tpl_name
                                .strip_suffix(".md")
                                .or_else(|| tpl_name.strip_suffix(".markdown"))
                                .unwrap_or(&tpl_name)
                                .to_owned();
                            tpl_box = tpl_box.child(
                                h_flex()
                                    .id(SharedString::from(format!("ws-tpl-{idx}")))
                                    .px_1()
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .hover(|s| s.bg(theme.secondary))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .child(tpl_name),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!("ws-tpl-new-{idx}")))
                                            .ghost()
                                            .xsmall()
                                            .label("新規")
                                            .tooltip("このテンプレートから新しいノートを作成")
                                            .on_click(cx.listener({
                                                let tpl_path = tpl_path.clone();
                                                let stem = stem.clone();
                                                move |this, _, window, cx| {
                                                    this.create_note_from_template(
                                                        &tpl_path,
                                                        &stem,
                                                        window,
                                                        cx,
                                                    );
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!("ws-tpl-ins-{idx}")))
                                            .ghost()
                                            .xsmall()
                                            .label("挿入")
                                            .tooltip("編集中のノートのカーソル位置へ挿入")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.insert_template_into_editor(
                                                    &tpl_path,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    ),
                            );
                        }
                        list = list.child(tpl_box);
                    }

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
                    let total_rows = rows.len();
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
                    for row in rows.into_iter().take(self.vault_tree_limit) {
                        match row {
                            VaultTreeRow::Dir {
                                path,
                                name,
                                depth,
                                collapsed,
                            } => {
                                if let Some(rename) = self.inline_vault_rename.as_ref()
                                    && rename.is_dir
                                    && rename.target_rel == path
                                {
                                    list = list.child(self.render_inline_rename_row(rename, depth, cx));
                                } else {
                                    let marker = if collapsed { "▸" } else { "▾" };
                                    let key = path.clone();
                                    let dir_for_new = path.clone();
                                    let dir_for_rename = path.clone();
                                    let dir_for_delete = path.clone();
                                    let dir_for_drag_over = path.clone();
                                    let dir_for_drop = path.clone();
                                    let drag_payload = DraggedVaultEntry {
                                        rel_path: path.clone(),
                                        is_dir: true,
                                        label: name.clone(),
                                    };
                                    let drop_bg = theme.accent.opacity(0.22);
                                    let drop_border = theme.accent;
                                    let dir_group = SharedString::from(format!("ws-dir-grp:{path}"));
                                    let dir_aria = format!("フォルダ {name}");
                                    list = list.child(
                                        h_flex()
                                            .id(SharedString::from(format!("ws-dir:{path}")))
                                            .role(Role::TreeItem)
                                            .aria_label(dir_aria)
                                            .aria_expanded(!collapsed)
                                            .aria_level(depth + 1)
                                            .group(dir_group.clone())
                                            .cursor_pointer()
                                            .rounded(px(4.))
                                            .pl(px(6. + (depth as f32) * 12.))
                                            .pr_1()
                                            .py(px(3.))
                                            .gap(px(2.))
                                            .items_center()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .hover(|h| h.bg(theme.secondary).text_color(theme.foreground))
                                            .on_drag(drag_payload, |drag, _, _, cx| {
                                                cx.new(|_| DraggedVaultEntryView(drag.clone()))
                                            })
                                            .drag_over::<DraggedVaultEntry>(move |style, dragged, _, _| {
                                                if crate::session::resolve_drop_target_in_vault(
                                                    &dragged.rel_path,
                                                    &dir_for_drag_over,
                                                    dragged.is_dir,
                                                )
                                                .is_some()
                                                {
                                                    style.bg(drop_bg).border_1().border_color(drop_border)
                                                } else {
                                                    style
                                                }
                                            })
                                            .on_drop(cx.listener(
                                                move |this, dragged: &DraggedVaultEntry, window, cx| {
                                                    this.move_vault_entry_to_dir(
                                                        &dragged.rel_path,
                                                        &dir_for_drop,
                                                        dragged.is_dir,
                                                        window,
                                                        cx,
                                                    );
                                                },
                                            ))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .child(format!("{marker} {name}")),
                                            )
                                            .child(
                                                h_flex()
                                                    // Group hover is resolved during paint. Keep the
                                                    // actions laid out so their children are prepainted.
                                                    .invisible()
                                                    .group_hover(dir_group, |s| s.visible())
                                                    .flex_shrink_0()
                                                    .items_center()
                                                    .gap(px(1.))
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!("ws-dir-new-note:{path}")))
                                                            .role(Role::Button)
                                                            .aria_label("このフォルダに新しいメモを作成")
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
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!("ws-dir-rename:{path}")))
                                                            .role(Role::Button)
                                                            .aria_label("フォルダ名を変更")
                                                            .px(px(3.))
                                                            .rounded(px(3.))
                                                            .text_size(px(10.))
                                                            .text_color(theme.muted_foreground)
                                                            .hover(|h| h.bg(theme.background).text_color(theme.foreground))
                                                            .tooltip(|window, cx| {
                                                                gpui_kit::component::tooltip::Tooltip::new(
                                                                    "フォルダ名を変更",
                                                                )
                                                                .build(window, cx)
                                                            })
                                                            .child("✎")
                                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                                cx.stop_propagation();
                                                                this.start_inline_vault_rename(
                                                                    dir_for_rename.clone(),
                                                                    true,
                                                                    window,
                                                                    cx,
                                                                );
                                                            })),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!("ws-dir-delete:{path}")))
                                                            .role(Role::Button)
                                                            .aria_label("フォルダを削除")
                                                            .px(px(3.))
                                                            .rounded(px(3.))
                                                            .text_size(px(10.))
                                                            .text_color(theme.muted_foreground)
                                                            .hover(|h| h.bg(theme.background).text_color(theme.danger))
                                                            .tooltip(|window, cx| {
                                                                gpui_kit::component::tooltip::Tooltip::new(
                                                                    "フォルダを削除",
                                                                )
                                                                .build(window, cx)
                                                            })
                                                            .child("×")
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                this.request_vault_delete(
                                                                    dir_for_delete.clone(),
                                                                    true,
                                                                    cx,
                                                                );
                                                            })),
                                                    ),
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if !this.collapsed_dirs.remove(&key) {
                                                    this.collapsed_dirs.insert(key.clone());
                                                }
                                                cx.notify();
                                            })),
                                    );
                                }
                                if let Some(pending) = self.pending_vault_delete.as_ref()
                                    && pending.is_dir
                                    && pending.target_rel == path
                                {
                                    list = list.child(self.render_delete_confirm_row(pending, depth, cx));
                                }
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
                                if let Some(rename) = self.inline_vault_rename.as_ref()
                                    && !rename.is_dir
                                    && rename.target_rel == path
                                {
                                    list = list.child(self.render_inline_rename_row(rename, depth, cx));
                                } else {
                                    let is_active = active_rel.as_deref() == Some(path.as_str());
                                    let full_path = vault.root().join(&path);
                                    let split_path = full_path.clone();
                                    let file_for_rename = path.clone();
                                    let file_for_delete = path.clone();
                                    let parent_dir = path
                                        .rsplit_once('/')
                                        .map(|(p, _)| p.to_owned())
                                        .unwrap_or_default();
                                    let parent_for_drag_over = parent_dir.clone();
                                    let parent_for_drop = parent_dir;
                                    let drag_payload = DraggedVaultEntry {
                                        rel_path: path.clone(),
                                        is_dir: false,
                                        label: name.clone(),
                                    };
                                    let drop_border = theme.accent;
                                    let file_group = SharedString::from(format!("ws-file-grp:{path}"));
                                    let file_aria = name.clone();
                                    list = list.child(
                                        h_flex()
                                            .id(SharedString::from(format!("ws-file:{path}")))
                                            .role(Role::TreeItem)
                                            .aria_label(file_aria)
                                            .aria_selected(is_active)
                                            .aria_level(depth + 1)
                                            .group(file_group.clone())
                                            .cursor_pointer()
                                            .rounded(px(4.))
                                            .pl(px(14. + (depth as f32) * 12.))
                                            .pr_1()
                                            .py(px(3.))
                                            .gap(px(2.))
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
                                            .on_drag(drag_payload, |drag, _, _, cx| {
                                                cx.new(|_| DraggedVaultEntryView(drag.clone()))
                                            })
                                            .drag_over::<DraggedVaultEntry>(move |style, dragged, _, _| {
                                                if crate::session::resolve_drop_target_in_vault(
                                                    &dragged.rel_path,
                                                    &parent_for_drag_over,
                                                    dragged.is_dir,
                                                )
                                                .is_some()
                                                {
                                                    style.border_t_2().border_color(drop_border)
                                                } else {
                                                    style
                                                }
                                            })
                                            .on_drop(cx.listener(
                                                move |this, dragged: &DraggedVaultEntry, window, cx| {
                                                    this.move_vault_entry_to_dir(
                                                        &dragged.rel_path,
                                                        &parent_for_drop,
                                                        dragged.is_dir,
                                                        window,
                                                        cx,
                                                    );
                                                },
                                            ))
                                            .child(div().flex_1().min_w_0().text_xs().truncate().child(name))
                                            .child(
                                                h_flex()
                                                    .invisible()
                                                    .group_hover(file_group, |s| s.visible())
                                                    .flex_shrink_0()
                                                    .items_center()
                                                    .gap(px(1.))
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!("ws-file-rename:{path}")))
                                                            .role(Role::Button)
                                                            .aria_label("名前を変更 / 移動")
                                                            .px(px(3.))
                                                            .rounded(px(3.))
                                                            .text_size(px(10.))
                                                            .text_color(if is_active {
                                                                theme.accent_foreground
                                                            } else {
                                                                theme.muted_foreground
                                                            })
                                                            .hover(|h| h.bg(theme.background).text_color(theme.foreground))
                                                            .tooltip(|window, cx| {
                                                                gpui_kit::component::tooltip::Tooltip::new(
                                                                    "名前を変更 / 移動",
                                                                )
                                                                .build(window, cx)
                                                            })
                                                            .child("✎")
                                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                                cx.stop_propagation();
                                                                this.start_inline_vault_rename(
                                                                    file_for_rename.clone(),
                                                                    false,
                                                                    window,
                                                                    cx,
                                                                );
                                                            })),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!("ws-file-delete:{path}")))
                                                            .role(Role::Button)
                                                            .aria_label("削除")
                                                            .px(px(3.))
                                                            .rounded(px(3.))
                                                            .text_size(px(10.))
                                                            .text_color(if is_active {
                                                                theme.accent_foreground
                                                            } else {
                                                                theme.muted_foreground
                                                            })
                                                            .hover(|h| h.bg(theme.background).text_color(theme.danger))
                                                            .tooltip(|window, cx| {
                                                                gpui_kit::component::tooltip::Tooltip::new(
                                                                    "削除",
                                                                )
                                                                .build(window, cx)
                                                            })
                                                            .child("×")
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                this.request_vault_delete(
                                                                    file_for_delete.clone(),
                                                                    false,
                                                                    cx,
                                                                );
                                                            })),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!("ws-file-split:{path}")))
                                                            .role(Role::Button)
                                                            .aria_label("分割ペインで開く")
                                                            .px(px(3.))
                                                            .rounded(px(3.))
                                                            .text_size(px(10.))
                                                            .text_color(if is_active {
                                                                theme.accent_foreground
                                                            } else {
                                                                theme.muted_foreground
                                                            })
                                                            .hover(|h| h.bg(theme.background).text_color(theme.foreground))
                                                            .tooltip(|window, cx| {
                                                                gpui_kit::component::tooltip::Tooltip::new(
                                                                    "分割ペインで開く",
                                                                )
                                                                .build(window, cx)
                                                            })
                                                            .child("◫")
                                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                                cx.stop_propagation();
                                                                this.open_path_in_split_pane(split_path.clone(), window, cx);
                                                            })),
                                                    ),
                                            )
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_path_in_active_pane(full_path.clone(), window, cx);
                                            })),
                                    );
                                }
                                if let Some(pending) = self.pending_vault_delete.as_ref()
                                    && !pending.is_dir
                                    && pending.target_rel == path
                                {
                                    list = list.child(self.render_delete_confirm_row(pending, depth, cx));
                                }
                            }
                        }
                    }
                    if total_rows > self.vault_tree_limit {
                        let remaining = total_rows - self.vault_tree_limit;
                        list = list.child(
                            div().px_2().py_1().child(
                                Button::new("ws-vault-load-more")
                                    .ghost()
                                    .xsmall()
                                    .label(format!("さらに表示（残り {remaining} 件）"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.vault_tree_limit += TREE_ROW_LIMIT;
                                        cx.notify();
                                    })),
                            ),
                        );
                    }
                    let root_drop_bg = theme.accent.opacity(0.18);
                    let root_drop_border = theme.accent;
                    list = list.child(
                        div()
                            .id("ws-vault-root-drop-zone")
                            .flex_1()
                            .min_h(px(36.))
                            .rounded(px(4.))
                            .drag_over::<DraggedVaultEntry>(move |style, dragged, _, _| {
                                if crate::session::resolve_drop_target_in_vault(
                                    &dragged.rel_path,
                                    "",
                                    dragged.is_dir,
                                )
                                .is_some()
                                {
                                    style.bg(root_drop_bg).border_1().border_color(root_drop_border)
                                } else {
                                    style
                                }
                            })
                            .on_drop(cx.listener(
                                |this, dragged: &DraggedVaultEntry, window, cx| {
                                    this.move_vault_entry_to_dir(
                                        &dragged.rel_path,
                                        "",
                                        dragged.is_dir,
                                        window,
                                        cx,
                                    );
                                },
                            )),
                    );
                } else {
                    let matching_files: Vec<&String> = vault
                        .files()
                        .iter()
                        .filter(|p| vault.matches_query(p, &query))
                        .collect();
                    let total_matches = matching_files.len();
                    for rel in matching_files.into_iter().take(self.vault_tree_limit) {
                        let is_active = active_rel.as_deref() == Some(rel.as_str());
                        let full_path = vault.root().join(rel);
                        let rel_owned = rel.clone();
                        list = list.child(
                            div()
                                .id(SharedString::from(format!("ws-match:{rel}")))
                                .role(Role::ListItem)
                                .aria_selected(is_active)
                                .aria_label(rel_owned.clone())
                                .cursor_pointer()
                                .rounded(px(4.))
                                .px_2()
                                .py(px(4.))
                                .text_xs()
                                .when(is_active, |r| r.bg(theme.accent).text_color(theme.accent_foreground))
                                .when(!is_active, |r| r.hover(|h| h.bg(theme.secondary)))
                                .child(div().truncate().child(rel_owned))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_path_in_active_pane(full_path.clone(), window, cx);
                                })),
                        );
                    }
                    if total_matches > self.vault_tree_limit {
                        let remaining = total_matches - self.vault_tree_limit;
                        list = list.child(
                            div().px_2().py_1().child(
                                Button::new("ws-vault-match-load-more")
                                    .ghost()
                                    .xsmall()
                                    .label(format!("さらに表示（残り {remaining} 件）"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.vault_tree_limit += TREE_ROW_LIMIT;
                                        cx.notify();
                                    })),
                            ),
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
                        let create_label = if total_matches == 0 {
                            format!("+ \"{new_rel}\" を新規作成 (Enter)")
                        } else {
                            format!("+ \"{new_rel}\" を新規作成")
                        };
                        list = list.child(
                            div()
                                .id("ws-filter-create-note")
                                .role(Role::Button)
                                .aria_label(create_label.clone())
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
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.set_left_panel(LeftPanelKind::Git, window, cx);
                                                this.refresh_git_snapshot(window, cx);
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
                        let hit_line = hit.line;
                        let hit_excerpt = hit.excerpt.clone();
                        let hit_aria = format!("{} 行 {}: {}", hit.path, hit.line, hit.excerpt);
                        list = list.child(
                            v_flex()
                                .id(SharedString::from(format!("ws-hit:{idx}:{}", hit.path)))
                                .role(Role::ListItem)
                                .aria_label(hit_aria)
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
                                    this.open_path_at_excerpt_in_active_pane(
                                        full_path.clone(),
                                        hit_line,
                                        hit_excerpt.clone(),
                                        window,
                                        cx,
                                    );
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
                        let total_filtered = filtered.len();
                        for (idx, rel) in filtered.into_iter().take(self.vault_tree_limit).enumerate() {
                            let is_active = active_rel.as_deref() == Some(rel.as_str());
                            let full_path = vault.root().join(&rel);
                            let split_path = full_path.clone();
                            let rel_aria = rel.clone();
                            list = list.child(
                                h_flex()
                                    .id(SharedString::from(format!("ws-tag-file:{idx}:{rel}")))
                                    .role(Role::ListItem)
                                    .aria_selected(is_active)
                                    .aria_label(rel_aria)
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
                        if total_filtered > self.vault_tree_limit {
                            let remaining = total_filtered - self.vault_tree_limit;
                            list = list.child(
                                div().px_2().py_1().child(
                                    Button::new("ws-tag-files-load-more")
                                        .ghost()
                                        .xsmall()
                                        .label(format!("さらに表示（残り {remaining} 件）"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.vault_tree_limit += TREE_ROW_LIMIT;
                                            cx.notify();
                                        })),
                                ),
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
                        let total_tags = tags.len();
                        for (idx, (tag, count)) in tags.into_iter().take(self.vault_tree_limit).enumerate() {
                            let chosen = tag.clone();
                            list = list.child(
                                h_flex()
                                    .id(SharedString::from(format!("ws-tag:{idx}:{tag}")))
                                    .role(Role::Button)
                                    .aria_label(format!("タグ #{tag} ({count} 件)"))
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
                                        this.vault_tree_limit = TREE_ROW_LIMIT;
                                        cx.notify();
                                    })),
                            );
                        }
                        if total_tags > self.vault_tree_limit {
                            let remaining = total_tags - self.vault_tree_limit;
                            list = list.child(
                                div().px_2().py_1().child(
                                    Button::new("ws-tags-load-more")
                                        .ghost()
                                        .xsmall()
                                        .label(format!("さらに表示（残り {remaining} 件）"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.vault_tree_limit += TREE_ROW_LIMIT;
                                            cx.notify();
                                        })),
                                ),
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
                                let chg_aria = format!("{} ({})", change.path, change.status);
                                git_col = git_col.child(
                                    h_flex()
                                        .id(SharedString::from(format!("ws-git-chg:{idx}:{}", change.path)))
                                        .role(Role::ListItem)
                                        .aria_label(chg_aria)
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
                                                .role(Role::Button)
                                                .aria_label("HEAD と比較")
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
                                        .role(Role::ListItem)
                                        .aria_label(format!("{} · {} ({})", commit.title, commit.short_id, commit.date))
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
                        .id("sorane-left-sidebar")
                        .role(Role::Navigation)
                        .aria_label("Vault ナビゲーション")
                        .w(px(width))
                        .h_full()
                        .min_h_0()
                        .bg(theme.sidebar)
                        .when(cfg!(target_os = "macos"), |col| col.pt(px(28.)))
                        .child(
                            h_flex()
                                .id("sorane-left-sidebar-tabs")
                                .role(Role::TabList)
                                .aria_label("左サイドバーパネル")
                                .px_1()
                                .py(px(4.))
                                .gap(px(2.))
                                .items_center()
                                .border_b_1()
                                .border_color(theme.border)
                                .child({
                                    let active = self.left_panel == LeftPanelKind::Vault;
                                    Button::new("ws-left-tab-vault")
                                        .xsmall()
                                        .when(!active, |b| b.ghost())
                                        .label("ファイル")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.set_left_panel(LeftPanelKind::Vault, window, cx);
                                        }))
                                })
                                .child({
                                    let active = self.left_panel == LeftPanelKind::Search;
                                    Button::new("ws-left-tab-search")
                                        .xsmall()
                                        .when(!active, |b| b.ghost())
                                        .label("検索")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.set_left_panel(LeftPanelKind::Search, window, cx);
                                            this.vault_filter.update(cx, |s, cx| s.focus(window, cx));
                                        }))
                                })
                                .child({
                                    let active = self.left_panel == LeftPanelKind::Git;
                                    Button::new("ws-left-tab-git")
                                        .xsmall()
                                        .when(!active, |b| b.ghost())
                                        .label("Git")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.set_left_panel(LeftPanelKind::Git, window, cx);
                                            this.refresh_git_snapshot(window, cx);
                                        }))
                                })
                                .when(self.left_panel == LeftPanelKind::Tags, |row| {
                                    row.child(
                                        Button::new("ws-left-tab-tags")
                                            .xsmall()
                                            .label("タグ")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.set_left_panel(LeftPanelKind::Vault, window, cx);
                                            })),
                                    )
                                }),
                        )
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
                                        .id("ws-vault-header-title")
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .truncate()
                                        .when(
                                            self.left_panel == LeftPanelKind::Vault && self.vault.is_some(),
                                            |el| {
                                                el.role(Role::Button)
                                                    .aria_expanded(self.vault_switcher_open)
                                                    .aria_label("Vault を切り替え / 別のフォルダを開く")
                                                    .cursor_pointer()
                                                    .rounded(px(4.))
                                                    .px_1()
                                                    .hover(|h| h.bg(theme.secondary))
                                                    .tooltip(|window, cx| {
                                                        gpui_kit::component::tooltip::Tooltip::new(
                                                            "Vault を切り替え / 別のフォルダを開く",
                                                        )
                                                        .build(window, cx)
                                                    })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.vault_switcher_open = !this.vault_switcher_open;
                                                        if this.vault_switcher_open {
                                                            this.recent_vaults =
                                                                crate::session::recent_vault_roots();
                                                        }
                                                        cx.notify();
                                                    }))
                                            },
                                        )
                                        .child(if self.left_panel == LeftPanelKind::Vault && self.vault.is_some() {
                                            format!("{header_title} ▾")
                                        } else {
                                            header_title
                                        }),
                                )
                                .when(
                                    self.left_panel == LeftPanelKind::Vault && self.vault.is_some(),
                                    |bar| {
                                        bar.child(
                                            Button::new("ws-vault-header-new-note")
                                                .ghost()
                                                .xsmall()
                                                .accessibility_label("新しい Markdown メモを作成")
                                                .icon(Icon::new(Material("note_add")).size(px(14.)))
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
                                                .accessibility_label("新しいフォルダを作成")
                                                .icon(Icon::new(Material("create_new_folder")).size(px(14.)))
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
                                        .child(
                                            Button::new("ws-vault-collapse-all")
                                                .ghost()
                                                .xsmall()
                                                .accessibility_label("フォルダをすべて折りたたむ / 展開")
                                                .icon(Icon::new(Material("compress")).size(px(14.)))
                                                .tooltip("フォルダをすべて折りたたむ / 展開")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.toggle_collapse_all_vault_dirs(cx);
                                                })),
                                        )
                                    },
                                )
                                .child(
                                    Button::new("ws-vault-refresh")
                                        .ghost()
                                        .xsmall()
                                        .accessibility_label("再読み込み")
                                        .icon(Icon::new(Material("refresh")).size(px(14.)))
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
                                        .accessibility_label("左サイドバーを閉じる")
                                        .icon(Icon::new(Material("close")).size(px(14.)))
                                        .tooltip("サイドバーを閉じる")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.left_sidebar_open = false;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .when(self.left_panel != LeftPanelKind::Git, |col| {
                            let has_query = !raw_query.is_empty();
                            col.child(
                                h_flex()
                                    .p_2()
                                    .gap_1()
                                    .items_center()
                                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                                        if event.keystroke.key == "escape"
                                            && !this.vault_filter.read(cx).value().is_empty()
                                        {
                                            cx.stop_propagation();
                                            this.vault_filter
                                                .update(cx, |s, cx| s.set_value("", window, cx));
                                            this.vault_tree_limit = TREE_ROW_LIMIT;
                                            if this.left_panel == LeftPanelKind::Search {
                                                this.refresh_content_search("");
                                            }
                                            this.focus_active_editor(window, cx);
                                            cx.notify();
                                        }
                                    }))
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Input::new(&self.vault_filter)
                                                .small()
                                                .aria_label("Vault 内を検索またはフィルタ"),
                                        ),
                                    )
                                    .when(has_query, |row| {
                                        row.child(
                                            Button::new("ws-vault-filter-clear")
                                                .ghost()
                                                .xsmall()
                                                .accessibility_label("検索をクリア")
                                                .label("×")
                                                .tooltip("検索をクリア (Esc)")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.vault_filter
                                                        .update(cx, |s, cx| s.set_value("", window, cx));
                                                    this.vault_tree_limit = TREE_ROW_LIMIT;
                                                    if this.left_panel == LeftPanelKind::Search {
                                                        this.refresh_content_search("");
                                                    }
                                                    cx.notify();
                                                })),
                                        )
                                    }),
                            )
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
