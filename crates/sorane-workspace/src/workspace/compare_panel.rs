// SPDX-License-Identifier: AGPL-3.0-only
//! Document comparison panel, Git HEAD diff, and DOCX comparison export for `SoraneWorkspace`.

use super::*;

impl SoraneWorkspace {
    fn active_editor_source_text(&self, cx: &App) -> Option<(String, String)> {
        let editor = self.active_editor(cx)?;
        let ed = editor.read(cx);
        if !ed.has_document {
            return None;
        }
        let label = ed
            .file_name
            .as_ref()
            .map(|s| s.to_string())
            .or_else(|| {
                ed.file_path()
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            })
            .unwrap_or_else(|| "現在の文書".to_string());

        #[cfg(target_family = "wasm")]
        if let Some(law_bytes) = ed.web_law_source_bytes()
            && let Ok(text) = std::str::from_utf8(law_bytes)
        {
            return Some((label, text.to_string()));
        }

        #[cfg(not(target_family = "wasm"))]
        if !ed.is_dirty()
            && let Some(path) = ed.file_path()
            && let Ok(text) = std::fs::read_to_string(&path)
        {
            return Some((label, text));
        }

        if ed.is_law_document()
            && let Ok(lawtext) = ibis_lawtext::export_presentation_to_lawtext(ed.presentation())
        {
            return Some((label, lawtext));
        }

        ibis_formats::markdown::export_presentation_to_markdown(ed.presentation())
            .ok()
            .map(|md| (label, md))
    }

    fn read_compare_baseline_text(
        &self,
        baseline: &crate::compare::CompareBaseline,
    ) -> Result<(String, String), String> {
        use crate::compare::CompareBaseline;
        match baseline {
            CompareBaseline::GitHead { repo_root, rel_path } => {
                let text = crate::compare::read_git_head_text(repo_root, rel_path)?;
                Ok((format!("HEAD:{rel_path}"), text))
            }
            CompareBaseline::VaultFile { path, rel_path } => {
                #[cfg(target_family = "wasm")]
                if let Some(cached) = self
                    .vault
                    .as_ref()
                    .and_then(|v| v.cached_contents().get(rel_path).cloned())
                {
                    return Ok((rel_path.clone(), cached));
                }
                #[cfg(not(target_family = "wasm"))]
                {
                    let text = std::fs::read_to_string(path)
                        .map_err(|e| format!("'{rel_path}' を読み込めません: {e}"))?;
                    return Ok((rel_path.clone(), text));
                }
                #[cfg(target_family = "wasm")]
                {
                    let _ = path;
                    Err(format!("'{rel_path}' の内容をまだ読み込めていません"))
                }
            }
            CompareBaseline::LocalFile { path } => {
                #[cfg(not(target_family = "wasm"))]
                {
                    let text = std::fs::read_to_string(path)
                        .map_err(|e| format!("ファイルを読み込めません: {e}"))?;
                    return Ok((baseline.display_label(), text));
                }
                #[cfg(target_family = "wasm")]
                {
                    let _ = path;
                    Err("Web 版ではローカルファイルの直接読み込みに対応していません".to_string())
                }
            }
            CompareBaseline::Memory { label, text } => Ok((label.clone(), text.clone())),
        }
    }

    pub(crate) fn refresh_active_comparison(&mut self, cx: &mut Context<Self>) {
        use crate::compare::{CompareBaseline, compute_comparison};

        self.compare.result = None;
        self.compare.error = None;

        let Some((active_label, active_text)) = self.active_editor_source_text(cx) else {
            return;
        };

        if self.compare.baseline.is_none()
            && let (Some(vault), Some(rel)) = (&self.vault, self.active_vault_relative(cx))
            && vault.has_git()
        {
            let candidate = CompareBaseline::GitHead {
                repo_root: vault.root().to_path_buf(),
                rel_path: rel,
            };
            if self.read_compare_baseline_text(&candidate).is_ok() {
                self.compare.baseline = Some(candidate);
            }
        }

        let Some(baseline) = self.compare.baseline.clone() else {
            return;
        };

        let (base_label, base_text) = match self.read_compare_baseline_text(&baseline) {
            Ok(pair) => pair,
            Err(err) => {
                self.compare.error = Some(err);
                return;
            }
        };

        let (old_label, old_text, new_label, new_text) = if self.compare.swapped {
            (active_label, active_text, base_label, base_text)
        } else {
            (base_label, base_text, active_label, active_text)
        };

        let opts = self.compare.shinkyu_options();
        match compute_comparison(&old_label, &old_text, &new_label, &new_text, &opts) {
            Ok(res) => self.compare.result = Some(res),
            Err(err) => self.compare.error = Some(err),
        }
    }

    fn set_compare_baseline(
        &mut self,
        baseline: crate::compare::CompareBaseline,
        cx: &mut Context<Self>,
    ) {
        self.compare.baseline = Some(baseline);
        self.compare.swapped = false;
        self.refresh_active_comparison(cx);
        cx.notify();
    }

    pub(super) fn compare_git_change_with_head(
        &mut self,
        full_path: PathBuf,
        rel_path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(vault) = &self.vault {
            self.compare.baseline = Some(crate::compare::CompareBaseline::GitHead {
                repo_root: vault.root().to_path_buf(),
                rel_path,
            });
        }
        self.compare.swapped = false;
        self.open_path_in_active_pane(full_path, window, cx);
        self.open_right_panel(RightPanelKind::Compare, cx);
        self.refresh_active_comparison(cx);
    }

    fn pick_compare_local_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            let picked = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                filters: vec![
                    gpui_kit::PathFilter {
                        label: "Document".into(),
                        extensions: ["lawtext", "xml", "md", "markdown", "txt"]
                            .into_iter()
                            .map(str::to_owned)
                            .collect(),
                    },
                    ibis_office_shell::open_filters::all_files_filter(),
                ],
                multiple: false,
                prompt: Some("比較する旧版ファイルを選択".into()),
            });
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(paths))) = picked.await else {
                    return;
                };
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                let _ = this.update(cx, |ws, cx| {
                    ws.set_compare_baseline(crate::compare::CompareBaseline::LocalFile { path }, cx);
                });
            })
            .detach();
        }
        #[cfg(target_family = "wasm")]
        {
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Some((label, bytes))) = ibis_office_shell::web::pick_file().await else {
                    return;
                };
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let _ = this.update(cx, |ws, cx| {
                    ws.set_compare_baseline(
                        crate::compare::CompareBaseline::Memory { label, text },
                        cx,
                    );
                });
            })
            .detach();
        }
    }

    fn open_comparison_in_pane(
        &mut self,
        split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::compare::CompareContent;
        let Some(res) = self.compare.result.clone() else {
            return;
        };
        if split {
            self.split_pane(window, cx);
        }
        match res.content {
            CompareContent::Law { old_doc, new_doc, .. } => {
                let title = if new_doc.law_title.is_empty() {
                    format!("新旧対照表 ({} vs {})", res.old_label, res.new_label)
                } else {
                    format!("{} 新旧対照表", new_doc.law_title)
                };
                self.open_setup_in_active_pane(
                    Box::new(move |editor, window, cx| {
                        match ibis_lawtext::open_comparison_document(&old_doc, &new_doc) {
                            Ok(opened) => {
                                editor.load(opened.presentation, title.into(), window, cx);
                                editor.source = Some(Arc::new(opened.source));
                            }
                            Err(err) => {
                                editor.show_alert("新旧比較エラー".into(), err.to_string().into(), cx);
                            }
                        }
                    }),
                    window,
                    cx,
                );
            }
            CompareContent::Text { unified_diff_markdown, .. } => {
                let title = format!("差分 ({} vs {})", res.old_label, res.new_label);
                self.open_setup_in_active_pane(
                    Box::new(move |editor, window, cx| {
                        match ibis_formats::markdown::open_markdown(unified_diff_markdown.into_bytes())
                        {
                            Ok(opened) => {
                                editor.load(opened.presentation, title.into(), window, cx);
                                editor.source = Some(Arc::new(opened.source));
                            }
                            Err(err) => {
                                editor.show_alert("差分表示エラー".into(), err.to_string().into(), cx);
                            }
                        }
                    }),
                    window,
                    cx,
                );
            }
        }
    }

    fn export_comparison_docx(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::compare::CompareContent;
        let Some(CompareContent::Law { old_doc, new_doc, .. }) =
            self.compare.result.as_ref().map(|r| r.content.clone())
        else {
            return;
        };
        let base_title = if new_doc.law_title.is_empty() {
            "新旧対照条文"
        } else {
            new_doc.law_title.as_str()
        };
        let suggested = format!("{base_title} 新旧対照表.docx");
        let bytes = match ibis_lawtext::comparison_docx(&old_doc, &new_doc) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.compare.error = Some(format!("DOCX 出力に失敗しました: {err}"));
                cx.notify();
                return;
            }
        };

        #[cfg(target_family = "wasm")]
        {
            if let Some(editor) = self.active_editor(cx) {
                editor.update(cx, |ed, cx| {
                    ed.browser_export(
                        suggested,
                        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                        bytes,
                        window,
                        cx,
                    );
                });
            }
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let dir = self
                .vault
                .as_ref()
                .map(|v| v.root().to_path_buf())
                .unwrap_or_else(|| PathBuf::from("."));
            let save_prompt = cx.prompt_for_new_path(&dir, Some(&suggested));
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(dest))) = save_prompt.await else {
                    return;
                };
                if let Err(err) = std::fs::write(&dest, &bytes) {
                    let _ = this.update(cx, |ws, cx| {
                        ws.compare.error = Some(format!("DOCX 保存に失敗しました: {err}"));
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }

    pub(super) fn render_compare_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::compare::{CompareBaseline, CompareContent, CompareViewKind, TextDiffLine};
        use ibis_lawtext::{ArticleChangeKind, DiffOp, NodeChangeKind};

        let theme = cx.theme().clone();
        let active_rel = self.active_vault_relative(cx);
        let active_has_doc = self.active_editor(cx).is_some_and(|e| e.read(cx).has_document);
        let mut root = v_flex().gap_2();

        // Header + quick controls
        root = root.child(
            h_flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("新旧比較 (Shinkyu / Diff)"),
                )
                .child(
                    Button::new("ws-cmp-swap")
                        .ghost()
                        .xsmall()
                        .label("⇄ 入替")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.compare.swapped = !this.compare.swapped;
                            this.refresh_active_comparison(cx);
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("ws-cmp-refresh")
                        .ghost()
                        .xsmall()
                        .label("↻")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_active_comparison(cx);
                            cx.notify();
                        })),
                ),
        );

        if !active_has_doc {
            return root
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("法令（.lawtext / e-Gov XML）または Markdown を開くと、Git HEAD や別ファイルとの新旧比較を表示できます。"),
                )
                .into_any_element();
        }

        // Baseline selector bar
        let baseline_label = self
            .compare
            .baseline
            .as_ref()
            .map(CompareBaseline::display_label)
            .unwrap_or_else(|| "未選択".to_string());

        let mut source_row = h_flex().flex_wrap().gap_1().items_center();
        if let (Some(vault), Some(rel)) = (&self.vault, active_rel.as_deref())
            && vault.has_git()
        {
            let repo_root = vault.root().to_path_buf();
            let rel_owned = rel.to_string();
            source_row = source_row.child(
                Button::new("ws-cmp-git-head")
                    .ghost()
                    .xsmall()
                    .label("Git HEAD")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_compare_baseline(
                            CompareBaseline::GitHead {
                                repo_root: repo_root.clone(),
                                rel_path: rel_owned.clone(),
                            },
                            cx,
                        );
                    })),
            );
        }
        source_row = source_row.child(
            Button::new("ws-cmp-pick-file")
                .ghost()
                .xsmall()
                .label("ファイル選択…")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.pick_compare_local_file(window, cx);
                })),
        );

        root = root.child(
            v_flex()
                .p_2()
                .gap_1()
                .rounded(px(6.))
                .bg(theme.background)
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(format!("比較基準: {baseline_label}")),
                )
                .child(source_row),
        );

        // Candidate files from Vault when no baseline is chosen yet (or quick switch)
        if let Some(vault) = &self.vault {
            let mut candidates: Vec<String> = vault
                .files()
                .iter()
                .filter(|f| {
                    if active_rel.as_deref() == Some(f.as_str()) {
                        return false;
                    }
                    let lower = f.to_ascii_lowercase();
                    lower.ends_with(".lawtext")
                        || lower.ends_with(".law.txt")
                        || lower.ends_with(".xml")
                        || lower.ends_with(".md")
                        || lower.ends_with(".markdown")
                        || lower.ends_with(".txt")
                })
                .cloned()
                .collect();
            candidates.sort_by_key(|f| {
                let lower = f.to_ascii_lowercase();
                let priority = if lower.ends_with(".lawtext") || lower.ends_with(".xml") {
                    0
                } else {
                    1
                };
                (priority, f.clone())
            });
            if self.compare.baseline.is_none() && !candidates.is_empty() {
                let mut list_col = v_flex().gap(px(2.));
                list_col = list_col.child(
                    div()
                        .px_1()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child("Vault 内の比較候補"),
                );
                for (idx, rel) in candidates.into_iter().take(12).enumerate() {
                    let full = vault.root().join(&rel);
                    let rel_display = rel.clone();
                    list_col = list_col.child(
                        div()
                            .id(SharedString::from(format!("ws-cmp-cand:{idx}")))
                            .cursor_pointer()
                            .px_2()
                            .py(px(3.))
                            .rounded(px(4.))
                            .text_xs()
                            .truncate()
                            .hover(|h| h.bg(theme.secondary))
                            .child(rel_display)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_compare_baseline(
                                    CompareBaseline::VaultFile {
                                        path: full.clone(),
                                        rel_path: rel.clone(),
                                    },
                                    cx,
                                );
                            })),
                    );
                }
                root = root.child(list_col);
            }
        }

        if let Some(err) = &self.compare.error {
            root = root.child(
                div()
                    .p_2()
                    .rounded(px(5.))
                    .bg(theme.background)
                    .border_1()
                    .border_color(theme.danger)
                    .text_xs()
                    .text_color(theme.danger)
                    .child(err.clone()),
            );
        }

        let Some(result) = &self.compare.result else {
            return root.into_any_element();
        };

        root = root.child(
            div()
                .px_1()
                .text_size(px(10.5))
                .text_color(theme.muted_foreground)
                .truncate()
                .child(format!("旧: {}  →  新: {}", result.old_label, result.new_label)),
        );

        match &result.content {
            CompareContent::Law {
                ir,
                old_lawtext,
                new_lawtext,
                ..
            } => {
                // Action buttons: Open in Tab / Split Pane / Export DOCX
                root = root.child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            Button::new("ws-cmp-open-tab")
                                .small()
                                .label("対照表タブ")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_comparison_in_pane(false, window, cx);
                                })),
                        )
                        .child(
                            Button::new("ws-cmp-open-split")
                                .ghost()
                                .xsmall()
                                .label("分割ペイン")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_comparison_in_pane(true, window, cx);
                                })),
                        )
                        .child(
                            Button::new("ws-cmp-docx")
                                .ghost()
                                .xsmall()
                                .label("DOCX 出力")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.export_comparison_docx(window, cx);
                                })),
                        ),
                );

                // View mode switcher (新旧対照 / 旧版本文 / 新版本文)
                root = root.child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("ws-cmp-mode-shinkyu")
                                .ghost()
                                .xsmall()
                                .label(if self.compare.view_kind == CompareViewKind::Shinkyu {
                                    "[新旧対照]"
                                } else {
                                    "新旧対照"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.compare.view_kind = CompareViewKind::Shinkyu;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("ws-cmp-mode-old")
                                .ghost()
                                .xsmall()
                                .label(if self.compare.view_kind == CompareViewKind::OldOnly {
                                    "[旧版]"
                                } else {
                                    "旧版"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.compare.view_kind = CompareViewKind::OldOnly;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("ws-cmp-mode-new")
                                .ghost()
                                .xsmall()
                                .label(if self.compare.view_kind == CompareViewKind::NewOnly {
                                    "[新版]"
                                } else {
                                    "新版"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.compare.view_kind = CompareViewKind::NewOnly;
                                    cx.notify();
                                })),
                        ),
                );

                match self.compare.view_kind {
                    CompareViewKind::Shinkyu => {
                        let modified = ir
                            .article_changes
                            .iter()
                            .filter(|a| a.kind == ArticleChangeKind::Modified)
                            .count();
                        let added = ir
                            .article_changes
                            .iter()
                            .filter(|a| a.kind == ArticleChangeKind::Added)
                            .count();
                        let deleted = ir
                            .article_changes
                            .iter()
                            .filter(|a| a.kind == ArticleChangeKind::Deleted)
                            .count();
                        let renumbered = ir
                            .article_changes
                            .iter()
                            .filter(|a| a.kind == ArticleChangeKind::Renumbered)
                            .count();

                        root = root.child(
                            h_flex()
                                .flex_wrap()
                                .gap_1()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.muted_foreground)
                                        .child(format!(
                                            "改正{modified} · 追加{added} · 削除{deleted} · 条ずれ{renumbered} · 附則{}",
                                            ir.suppl_changes.len()
                                        )),
                                )
                                .child(
                                    Button::new("ws-cmp-col-order")
                                        .ghost()
                                        .xsmall()
                                        .label(if self.compare.new_on_left {
                                            "改正後|現行"
                                        } else {
                                            "現行|改正後"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.compare.new_on_left = !this.compare.new_on_left;
                                            this.refresh_active_comparison(cx);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("ws-cmp-omit")
                                        .ghost()
                                        .xsmall()
                                        .label(if self.compare.omit_unchanged_items {
                                            "（略）"
                                        } else {
                                            "全文"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.compare.omit_unchanged_items =
                                                !this.compare.omit_unchanged_items;
                                            this.refresh_active_comparison(cx);
                                            cx.notify();
                                        })),
                                ),
                        );

                        if ir.article_changes.is_empty() && ir.suppl_changes.is_empty() {
                            root = root.child(
                                div()
                                    .p_2()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("条文の差分はありません。"),
                            );
                        } else {
                            let new_on_left = self.compare.new_on_left;
                            for (a_idx, art) in ir.article_changes.iter().take(60).enumerate() {
                                let (badge, badge_color) = match art.kind {
                                    ArticleChangeKind::Added => ("追加", theme.accent),
                                    ArticleChangeKind::Deleted => ("削除", theme.danger),
                                    ArticleChangeKind::Modified => ("改正", theme.accent),
                                    ArticleChangeKind::Renumbered => {
                                        ("条ずれ", theme.muted_foreground)
                                    }
                                };
                                let art_title = art
                                    .new_title
                                    .as_deref()
                                    .or(art.old_title.as_deref())
                                    .unwrap_or("条文");
                                let cap = art
                                    .new_caption
                                    .as_deref()
                                    .or(art.old_caption.as_deref())
                                    .unwrap_or("");
                                let header = if cap.is_empty() {
                                    art_title.to_string()
                                } else {
                                    format!("{art_title} {cap}")
                                };

                                let mut card = v_flex()
                                    .id(SharedString::from(format!("ws-cmp-art:{a_idx}")))
                                    .p_2()
                                    .gap_1()
                                    .rounded(px(5.))
                                    .bg(theme.background)
                                    .border_1()
                                    .border_color(theme.border)
                                    .child(
                                        h_flex()
                                            .gap(px(6.))
                                            .items_center()
                                            .child(
                                                div()
                                                    .text_size(px(9.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(badge_color)
                                                    .child(badge),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .truncate()
                                                    .child(header),
                                            ),
                                    );

                                for para in &art.paragraph_changes {
                                    if self.compare.omit_unchanged_items
                                        && para.kind == NodeChangeKind::Unchanged
                                    {
                                        continue;
                                    }
                                    let render_ops = |ops: &[DiffOp], is_new: bool| -> AnyElement {
                                        let mut row = div()
                                            .flex()
                                            .flex_wrap()
                                            .text_size(px(11.));
                                        for op in ops {
                                            match op {
                                                DiffOp::Equal(s) => {
                                                    row = row.child(div().child(s.clone()));
                                                }
                                                DiffOp::Delete(s) if !is_new => {
                                                    row = row.child(
                                                        div()
                                                            .text_color(theme.danger)
                                                            .line_through()
                                                            .child(s.clone()),
                                                    );
                                                }
                                                DiffOp::Insert(s) if is_new => {
                                                    row = row.child(
                                                        div()
                                                            .text_color(theme.accent)
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .underline()
                                                            .child(s.clone()),
                                                    );
                                                }
                                                _ => {}
                                            }
                                        }
                                        row.into_any_element()
                                    };

                                    let old_col = v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .p(px(4.))
                                        .rounded(px(3.))
                                        .bg(theme.secondary)
                                        .child(
                                            div()
                                                .text_size(px(9.5))
                                                .text_color(theme.muted_foreground)
                                                .child("現行"),
                                        )
                                        .child(if para.sentence_diff.is_empty() {
                                            div()
                                                .text_size(px(11.))
                                                .child(
                                                    para.old_sentence
                                                        .clone()
                                                        .unwrap_or_else(|| "（なし）".to_string()),
                                                )
                                                .into_any_element()
                                        } else {
                                            render_ops(&para.sentence_diff, false)
                                        });

                                    let new_col = v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .p(px(4.))
                                        .rounded(px(3.))
                                        .bg(theme.secondary)
                                        .child(
                                            div()
                                                .text_size(px(9.5))
                                                .text_color(theme.muted_foreground)
                                                .child("改正後"),
                                        )
                                        .child(if para.sentence_diff.is_empty() {
                                            div()
                                                .text_size(px(11.))
                                                .child(
                                                    para.new_sentence
                                                        .clone()
                                                        .unwrap_or_else(|| "（削る）".to_string()),
                                                )
                                                .into_any_element()
                                        } else {
                                            render_ops(&para.sentence_diff, true)
                                        });

                                    let pair = if new_on_left {
                                        h_flex().gap_1().items_start().child(new_col).child(old_col)
                                    } else {
                                        h_flex().gap_1().items_start().child(old_col).child(new_col)
                                    };
                                    card = card.child(pair);
                                }
                                root = root.child(card);
                            }
                        }
                    }
                    CompareViewKind::OldOnly => {
                        root = root.child(
                            div()
                                .p_2()
                                .rounded(px(5.))
                                .bg(theme.background)
                                .border_1()
                                .border_color(theme.border)
                                .text_size(px(11.))
                                .child(old_lawtext.chars().take(12_000).collect::<String>()),
                        );
                    }
                    CompareViewKind::NewOnly => {
                        root = root.child(
                            div()
                                .p_2()
                                .rounded(px(5.))
                                .bg(theme.background)
                                .border_1()
                                .border_color(theme.border)
                                .text_size(px(11.))
                                .child(new_lawtext.chars().take(12_000).collect::<String>()),
                        );
                    }
                }
            }
            CompareContent::Text {
                added_lines,
                deleted_lines,
                lines,
                ..
            } => {
                root = root.child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("ws-cmp-open-diff-tab")
                                .small()
                                .label("差分タブ")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_comparison_in_pane(false, window, cx);
                                })),
                        )
                        .child(
                            Button::new("ws-cmp-open-diff-split")
                                .ghost()
                                .xsmall()
                                .label("分割ペイン")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_comparison_in_pane(true, window, cx);
                                })),
                        ),
                );
                root = root.child(
                    div()
                        .px_1()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(format!("+{added_lines} 行 / -{deleted_lines} 行")),
                );
                if *added_lines == 0 && *deleted_lines == 0 {
                    root = root.child(
                        div()
                            .p_2()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("テキストの差分はありません。"),
                    );
                } else {
                    let mut diff_box = v_flex()
                        .p_2()
                        .gap(px(2.))
                        .rounded(px(5.))
                        .bg(theme.background)
                        .border_1()
                        .border_color(theme.border);
                    for line in lines.iter().take(200) {
                        match line {
                            TextDiffLine::Context(s) => {
                                diff_box = diff_box.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme.muted_foreground)
                                        .child(format!("  {s}")),
                                );
                            }
                            TextDiffLine::Delete(s) => {
                                diff_box = diff_box.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme.danger)
                                        .child(format!("- {s}")),
                                );
                            }
                            TextDiffLine::Insert(s) => {
                                diff_box = diff_box.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme.accent)
                                        .child(format!("+ {s}")),
                                );
                            }
                        }
                    }
                    root = root.child(diff_box);
                }
            }
        }

        root.into_any_element()
    }
}
