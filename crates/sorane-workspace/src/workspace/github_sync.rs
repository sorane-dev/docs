// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
use super::*;

impl SoraneWorkspace {
    pub(crate) fn start_github_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_family = "wasm")]
        {
            let _ = (window, cx);
            ibis_office_shell::web::trigger_start_action("github-vault");
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        {
        if self.github_busy {
            return;
        }
        self.github_auth_generation = self.github_auth_generation.wrapping_add(1);
        let auth_gen = self.github_auth_generation;
        self.github_busy = true;
        self.github_status = Some(("GitHub 認証コードを取得しています…".to_string(), false));
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let flow_res = cx
                .background_executor()
                .spawn(async move { github::start_device_flow() })
                .await;
            let flow = match flow_res {
                Ok(f) => f,
                Err(err) => {
                    let _ = this.update_in(cx, |ws, _, cx| {
                        ws.github_busy = false;
                        ws.github_status = Some((err, true));
                        cx.notify();
                    });
                    return;
                }
            };

            let verify_url = flow.verification_uri.clone();
            let device_code = flow.device_code.clone();
            let mut interval_secs = flow.interval.max(5);
            let deadline = std::time::Instant::now()
                + std::time::Duration::from_secs(flow.expires_in.min(900));

            let _ = this.update_in(cx, |ws, _, cx| {
                if ws.github_auth_generation != auth_gen {
                    return;
                }
                ws.github_device_flow = Some(flow);
                ws.github_busy = false;
                ws.github_status = Some((
                    "ブラウザでコードを入力して認証を完了してください。".to_string(),
                    false,
                ));
                ibis_office_shell::external::open_url(&verify_url, cx);
                cx.notify();
            });

            loop {
                if std::time::Instant::now() >= deadline {
                    let _ = this.update_in(cx, |ws, _, cx| {
                        if ws.github_auth_generation == auth_gen {
                            ws.github_device_flow = None;
                            ws.github_status = Some((
                                "認証コードの有効期限が切れました。もう一度お試しください。".to_string(),
                                true,
                            ));
                            cx.notify();
                        }
                    });
                    return;
                }

                let code_clone = device_code.clone();
                let wait = std::time::Duration::from_secs(interval_secs);
                let poll_res = cx
                    .background_executor()
                    .spawn(async move {
                        std::thread::sleep(wait);
                        github::poll_device_token(&code_clone)
                    })
                    .await;

                let still_active = this
                    .update_in(cx, |ws, _, _| ws.github_auth_generation == auth_gen)
                    .unwrap_or(false);
                if !still_active {
                    return;
                }

                match poll_res {
                    Ok(DeviceTokenPoll::Pending) => continue,
                    Ok(DeviceTokenPoll::SlowDown) => {
                        interval_secs = (interval_secs + 5).min(30);
                        continue;
                    }
                    Ok(DeviceTokenPoll::Authorized { access_token }) => {
                        let finish_res = cx
                            .background_executor()
                            .spawn(async move {
                                let user = github::fetch_user(&access_token)?;
                                let session = GitHubSession {
                                    access_token: access_token.clone(),
                                    login: user.login.clone(),
                                    name: user.name.clone(),
                                };
                                github::save_session(&session)?;
                                let catalog =
                                    github::fetch_repo_catalog(&access_token, &user.login)?;
                                Ok::<_, String>((session, catalog))
                            })
                            .await;

                        let _ = this.update_in(cx, |ws, _, cx| {
                            if ws.github_auth_generation != auth_gen {
                                return;
                            }
                            ws.github_device_flow = None;
                            match finish_res {
                                Ok((session, catalog)) => {
                                    ws.github_status = Some((
                                        format!("@{} でログインしました。", session.login),
                                        false,
                                    ));
                                    ws.github_session = Some(session);
                                    ws.github_catalog = Some(catalog);
                                }
                                Err(err) => {
                                    ws.github_status = Some((err, true));
                                }
                            }
                            cx.notify();
                        });
                        return;
                    }
                    Ok(DeviceTokenPoll::Expired) => {
                        let _ = this.update_in(cx, |ws, _, cx| {
                            ws.github_device_flow = None;
                            ws.github_status = Some((
                                "認証コードの有効期限が切れました。".to_string(),
                                true,
                            ));
                            cx.notify();
                        });
                        return;
                    }
                    Ok(DeviceTokenPoll::AccessDenied) => {
                        let _ = this.update_in(cx, |ws, _, cx| {
                            ws.github_device_flow = None;
                            ws.github_status = Some(("認証がキャンセルされました。".to_string(), true));
                            cx.notify();
                        });
                        return;
                    }
                    Ok(DeviceTokenPoll::Error(err)) | Err(err) => {
                        let _ = this.update_in(cx, |ws, _, cx| {
                            ws.github_device_flow = None;
                            ws.github_status = Some((err, true));
                            cx.notify();
                        });
                        return;
                    }
                }
            }
        })
        .detach();
        }
    }

    pub(crate) fn cancel_github_login(&mut self, cx: &mut Context<Self>) {
        self.github_auth_generation = self.github_auth_generation.wrapping_add(1);
        self.github_device_flow = None;
        self.github_busy = false;
        self.github_status = None;
        cx.notify();
    }

    pub(crate) fn logout_github(&mut self, cx: &mut Context<Self>) {
        self.github_auth_generation = self.github_auth_generation.wrapping_add(1);
        github::clear_session();
        self.github_session = None;
        self.github_catalog = None;
        self.github_device_flow = None;
        self.github_busy = false;
        self.github_status = None;
        cx.notify();
    }

    pub(crate) fn refresh_github_catalog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.github_session.clone() else {
            return;
        };
        self.github_busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    github::fetch_repo_catalog(&session.access_token, &session.login)
                })
                .await;
            let _ = this.update_in(cx, |ws, _, cx| {
                ws.github_busy = false;
                match res {
                    Ok(catalog) => {
                        ws.github_catalog = Some(catalog);
                    }
                    Err(err) => {
                        ws.github_status = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn create_github_soranedocs_repo(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.github_session.clone() else {
            return;
        };
        self.github_busy = true;
        self.github_status = Some((
            format!("Private リポジトリ {}/soraneDocs を作成しています…", session.login),
            false,
        ));
        cx.notify();

        let help_locale = current_help_locale();
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let repo = github::create_private_vault_repo_with_locale(
                        &session.access_token,
                        &session.login,
                        sorane_github::DEFAULT_VAULT_REPO_NAME,
                        help_locale,
                    )?;
                    let target = github::default_clone_target(&repo.repo);
                    let cloned =
                        github::clone_or_open_repo(&session.access_token, &repo, &target)?;
                    let catalog =
                        github::fetch_repo_catalog(&session.access_token, &session.login).ok();
                    Ok::<_, String>((cloned, catalog))
                })
                .await;

            let _ = this.update_in(cx, |ws, window, cx| {
                ws.github_busy = false;
                match res {
                    Ok((path, catalog)) => {
                        if let Some(c) = catalog {
                            ws.github_catalog = Some(c);
                        }
                        ws.github_status = Some((
                            format!("{} を開きました。", path.display()),
                            false,
                        ));
                        ws.open_vault_path(path, window, cx);
                    }
                    Err(err) => {
                        ws.github_status = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn connect_github_repo(
        &mut self,
        repo: GitHubRepo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.github_session.clone() else {
            return;
        };
        let target = github::default_clone_target(&repo.repo);
        self.github_repo_picker_open = false;
        self.github_busy = true;
        self.github_status = Some((
            format!("{} を {} へ同期しています…", repo.full_name, target.display()),
            false,
        ));
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    github::clone_or_open_repo(&session.access_token, &repo, &target)
                })
                .await;
            let _ = this.update_in(cx, |ws, window, cx| {
                ws.github_busy = false;
                match res {
                    Ok(path) => {
                        ws.github_status = Some((
                            format!("{} を開きました。", path.display()),
                            false,
                        ));
                        ws.open_vault_path(path, window, cx);
                    }
                    Err(err) => {
                        ws.github_status = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn github_pull_current_vault(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(session), Some(root)) = (
            self.github_session.clone(),
            self.vault.as_ref().map(|v| v.root().to_path_buf()),
        ) else {
            return;
        };
        self.github_busy = true;
        self.github_status = Some(("GitHub から Pull しています…".to_string(), false));
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { github::git_pull(&session.access_token, &root) })
                .await;
            let _ = this.update_in(cx, |ws, window, cx| {
                ws.github_busy = false;
                match res {
                    Ok(msg) => {
                        let summary = if msg.is_empty() {
                            "最新の状態です。".to_string()
                        } else {
                            msg
                        };
                        ws.github_status = Some((summary, false));
                        ws.refresh_vault_folder(window, cx);
                        ws.refresh_git_snapshot(window, cx);
                    }
                    Err(err) => {
                        ws.github_status = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn github_push_current_vault(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(session), Some(root)) = (
            self.github_session.clone(),
            self.vault.as_ref().map(|v| v.root().to_path_buf()),
        ) else {
            return;
        };
        let custom_msg = self.github_commit_message.read(cx).value().trim().to_owned();
        let commit_message = if custom_msg.is_empty() {
            "Update documents via soraneDocs Desktop".to_string()
        } else {
            custom_msg
        };
        self.github_busy = true;
        self.github_status = Some(("変更をコミットして GitHub へ Push しています…".to_string(), false));
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    github::git_commit_and_push(
                        &session.access_token,
                        &root,
                        &session.login,
                        &commit_message,
                    )
                })
                .await;
            let _ = this.update_in(cx, |ws, window, cx| {
                ws.github_busy = false;
                match res {
                    Ok(msg) => {
                        ws.github_status = Some((msg, false));
                        ws.github_commit_message
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        ws.refresh_git_snapshot(window, cx);
                    }
                    Err(err) => {
                        ws.github_status = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn sync_help_to_active_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(root) = self.vault.as_ref().map(|v| v.root().to_path_buf()) else {
                self.vault_status = Some("Vault が開かれていません。".into());
                cx.notify();
                return;
            };
            let locale = current_help_locale();
            let files = sorane_github::help_files(locale);
            for help in &files {
                let target = root.join(help.path);
                if let Some(parent) = target.parent()
                    && let Err(err) = std::fs::create_dir_all(parent)
                {
                    self.vault_status = Some(format!("help フォルダを作成できませんでした: {err}").into());
                    cx.notify();
                    return;
                }
                if let Err(err) = std::fs::write(&target, help.content) {
                    self.vault_status = Some(format!("{} の書き込みに失敗しました: {err}", help.path).into());
                    cx.notify();
                    return;
                }
            }
            self.vault_status = Some(
                format!("最新ヘルプ（{} ファイル）を help/ に転記しました。", files.len()).into(),
            );
            self.refresh_vault_folder(window, cx);
            let help_index = root.join("help/index.md");
            if help_index.is_file() {
                self.open_path_in_active_pane(help_index, window, cx);
            }
        }
        #[cfg(target_family = "wasm")]
        {
            let Some(mut folder) = self.vault.as_ref().map(|v| (**v).clone()) else {
                self.vault_status = Some("Vault が開かれていません。".into());
                cx.notify();
                return;
            };
            let is_connected = folder.is_connected_web_vault();
            let locale = current_help_locale();
            let files = sorane_github::help_files(locale);
            for help in &files {
                folder = folder.with_hydrated_file(help.path.to_owned(), help.content.to_owned());
                if is_connected {
                    ibis_office_shell::web::persist_web_vault_file(
                        help.path,
                        help.content.as_bytes(),
                    );
                }
            }
            let help_index = folder.root().join("help/index.md");
            self.vault = Some(Arc::new(folder));
            self.vault_status = Some(
                format!("最新ヘルプ（{} ファイル）を help/ に転記しました。", files.len()).into(),
            );
            self.open_path_in_active_pane(help_index, window, cx);
            cx.notify();
        }
    }
}
