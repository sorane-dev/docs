// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! アクセシビリティ チェック (Check Accessibility: PPTX-ACCESS-001, #417):
//! 共通規則エンジン (`ibis_formats::accessibility`) でプレゼンテーション全体を検査し、
//! 該当オブジェクトへのフォーカスや修正を支援する。

use gpui_kit::*;
use ibis_doc_model::{Command, Fill, Rgb, ShapeId, ShapeKind, SlideId};
pub(crate) use ibis_formats::accessibility::{
    AccessibilityRuleId, AccessibilitySeverity as IssueSeverity, IssueLocation,
    REQUIRED_NON_TEXT_CONTRAST, contrast_ratio as shared_contrast_ratio, fix_contrast_rgb,
    fix_contrast_theme_ref, required_text_contrast,
};
#[cfg(feature = "scenarios")]
pub(crate) use ibis_formats::accessibility::{contrast_ratio, relative_luminance};

use crate::shell::accessibility_panel::{
    self, AccessibilityCardAction, AccessibilityIssueCard, AccessibilityPanelConfig,
    AccessibilityPanelState, MAX_ACCESSIBILITY_CARDS, fix_type_for_rule,
};
pub(crate) use crate::shell::accessibility_panel::IssueFixType;
use crate::shell::chrome::SidebarPanel;
use crate::shell::editor::BaseEditor;
use crate::shell::i18n::text;
use crate::ext::*;

/// 検出されたアクセシビリティの問題
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AccessibilityIssue {
    pub(crate) rule: AccessibilityRuleId,
    pub(crate) severity: IssueSeverity,
    pub(crate) slide_id: SlideId,
    pub(crate) slide_index: usize,
    pub(crate) shape_id: Option<ShapeId>,
    pub(crate) title: String,
    pub(crate) target_name: String,
    pub(crate) description: String,
    pub(crate) fix_type: IssueFixType,
}

/// プレゼンテーションのアクセシビリティ検査結果
pub(crate) type AccessibilityReport =
    crate::shell::accessibility_panel::AccessibilityReport<AccessibilityIssue>;

/// プレゼンテーション全体を共通エンジン (`ibis_formats::accessibility`) でスキャンする (#417 L4)。
pub(crate) fn check_accessibility(p: &ibis_doc_model::Presentation) -> AccessibilityReport {
    let shared = ibis_formats::accessibility::check_pptx_accessibility(p);
    let fallback_slide = p.slides.first().map(|s| s.id).unwrap_or(SlideId(0));
    let mut report = AccessibilityReport {
        truncated: shared.truncated,
        ..Default::default()
    };

    for item in shared.issues {
        let (slide_id, slide_index, shape_id) = match item.location {
            IssueLocation::Pptx { slide_id, slide_index, shape_id } => (slide_id, slide_index, shape_id),
            _ => (fallback_slide, 0, None),
        };
        let title = text(item.rule.title_key()).to_string();
        let target_name = crate::shell::i18n::localize_accessibility_target(&item.target_name);
        let issue = AccessibilityIssue {
            rule: item.rule,
            severity: item.severity,
            slide_id,
            slide_index,
            shape_id,
            title,
            target_name,
            description: text(item.rule.desc_key()).to_string(),
            fix_type: fix_type_for_rule(item.rule),
        };
        report.push(item.severity, issue);
    }

    report.warnings.sort_by_key(|w| (w.slide_index, w.shape_id.map(|s| s.0)));
    report
}

/// サイドバーに表示するアクセシビリティ チェック パネル
pub(crate) type AccessibilityPanel = AccessibilityPanelState<AccessibilityIssue>;

#[ibis_office_macros::editor_ext(AccessibilityPanelExt)]
impl BaseEditor {
    /// アクセシビリティ チェック パネルを開く
    pub fn open_pptx_accessibility_panel(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let report = check_accessibility(self.presentation());
        let panel = AccessibilityPanel::new(report);

        if let Some(s) = self.pptx_mut() {
            s.accessibility_panel = Some(panel);
            s.inspect_panel = None;
            s.properties_panel = None;
            self.shape_edit.alt_text_panel = None;
        }
        self.sidebar_open = true;
        self.promote_right_pane("pptx_accessibility_panel");
        cx.notify();
    }

    pub fn is_pptx_accessibility_panel_open(&self) -> bool {
        self.pptx().and_then(|s| s.accessibility_panel.as_ref()).is_some()
    }

    pub fn pptx_accessibility_issue_count(&self) -> usize {
        self.pptx()
            .and_then(|s| s.accessibility_panel.as_ref())
            .map_or(0, |p| p.report.total_issues())
    }

    pub fn pptx_accessibility_selected(&self) -> Option<usize> {
        self.pptx()
            .and_then(|s| s.accessibility_panel.as_ref())
            .and_then(|p| p.selected_issue)
    }

    pub fn find_pptx_accessibility_issue(
        &self,
        slide_id: SlideId,
        shape_id: Option<ShapeId>,
        rule: AccessibilityRuleId,
    ) -> Option<usize> {
        let p = self.pptx()?.accessibility_panel.as_ref()?;
        p.report
            .iter()
            .position(|i| i.slide_id == slide_id && i.shape_id == shape_id && i.rule == rule)
    }

    /// アクセシビリティ チェック パネルの状態をクリア（シナリオ試験用；実画面では右上の × で閉じる：K0229）
    pub fn close_pptx_accessibility_panel(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.pptx_mut() {
            s.accessibility_panel = None;
        }
        cx.notify();
    }

    /// 再検査を実行
    pub(crate) fn recheck_pptx_accessibility(&mut self, cx: &mut Context<Self>) {
        let report = check_accessibility(self.presentation());
        if let Some(p) = self.pptx_mut().and_then(|s| s.accessibility_panel.as_mut()) {
            p.update_report(report, text("pptx.inspect-panel.reinspection-complete").to_string());
            cx.notify();
        }
    }

    /// 問題のあるスライドおよび図形にジャンプ（フォーカス）
    pub fn jump_to_pptx_accessibility_issue(&mut self, issue_idx: usize, cx: &mut Context<Self>) {
        let Some(issue) = self
            .pptx()
            .and_then(|s| s.accessibility_panel.as_ref())
            .and_then(|p| p.report.get(issue_idx))
            .cloned()
        else {
            return;
        };

        // スライドの選択
        self.current_slide = issue.slide_id;

        // 図形の選択
        self.selection = issue.shape_id;
        if let Some(shape_id) = issue.shape_id {
            if self.pptx().is_some() {
                self.set_selection(vec![shape_id]);
            }
        } else if self.pptx().is_some() {
            self.set_selection(Vec::new());
        }

        if let Some(p) = self.pptx_mut().and_then(|s| s.accessibility_panel.as_mut()) {
            p.selected_issue = Some(issue_idx);
        }

        cx.notify();
    }

    /// 特定のアクセシビリティ問題の図形を装飾用としてマークし、再検査する
    pub(crate) fn mark_accessibility_issue_decorative(&mut self, issue_idx: usize, cx: &mut Context<Self>) {
        self.jump_to_pptx_accessibility_issue(issue_idx, cx);
        let slide = self.current_slide;
        if let Some(shape) = self.selection {
            crate::document_values::SHAPE_DECORATIVE.set(self, &(slide, shape), true, cx);
            self.recheck_pptx_accessibility(cx);
        }
    }

    /// 特定のアクセシビリティ問題の表に対してタイトル行（見出し行）を有効化し、再検査する
    pub fn enable_accessibility_issue_table_header(&mut self, issue_idx: usize, cx: &mut Context<Self>) {
        self.jump_to_pptx_accessibility_issue(issue_idx, cx);
        if !self.table_option_checked(crate::editing::TableOption::FirstRow) {
            self.toggle_table_option(crate::editing::TableOption::FirstRow, cx);
        }
        self.recheck_pptx_accessibility(cx);
    }

    /// コントラスト不足（図形テキスト・線・表セル文字/罫線）を WCAG 2.1 AA 基準へ 1 手で修正（Undo/Redo・テーマ色維持対応; #417 D8 / T39）
    pub fn fix_pptx_accessibility_contrast(&mut self, issue_idx: usize, cx: &mut Context<Self>) -> bool {
        let Some(issue) = self
            .pptx()
            .and_then(|s| s.accessibility_panel.as_ref())
            .and_then(|p| p.report.get(issue_idx))
            .cloned()
        else {
            return false;
        };
        if issue.fix_type != IssueFixType::FixContrast {
            return false;
        }
        self.jump_to_pptx_accessibility_issue(issue_idx, cx);

        let Some(shape_id) = issue.shape_id else { return false };
        let theme_colors = self.presentation().theme_colors.clone();
        let Some(slide) = self.presentation().slides.iter().find(|s| s.id == issue.slide_id) else {
            return false;
        };
        let slide_bg = match &slide.background {
            Fill::Solid(c) => c.rgb,
            _ => Rgb::WHITE,
        };
        let Some(shape) = slide.shapes.iter().find(|s| s.id == shape_id) else {
            return false;
        };

        let fix_text_body = |tb: &ibis_doc_model::TextBody, bg: Rgb| -> Option<ibis_doc_model::TextBody> {
            let mut new_tb = tb.clone();
            let mut changed = false;
            for p in &mut new_tb.paragraphs {
                for r in &mut p.runs {
                    if r.text.trim().is_empty() {
                        continue;
                    }
                    let look = new_tb.style.with_run(&r.style);
                    let req = required_text_contrast(look.font_size, look.bold);
                    if shared_contrast_ratio(look.color, bg) < req {
                        if let Some(tr) = r.style.color_theme.or(new_tb.style.color_theme)
                            && let Some((rgb, fixed_tr)) =
                                fix_contrast_theme_ref(tr, bg, req, &theme_colors)
                        {
                            r.style.color = Some(rgb);
                            r.style.color_theme = Some(fixed_tr);
                        } else {
                            r.style.color = Some(fix_contrast_rgb(look.color, bg, req));
                            r.style.color_theme = None;
                        }
                        changed = true;
                    }
                }
            }
            changed.then_some(new_tb)
        };

        let fix_stroke = |stroke: &ibis_doc_model::Stroke, bg: Rgb| -> Option<ibis_doc_model::Stroke> {
            if shared_contrast_ratio(stroke.color.rgb, bg) >= REQUIRED_NON_TEXT_CONTRAST {
                return None;
            }
            let mut fixed = stroke.clone();
            if let Some(tr) = fixed.color.theme
                && let Some((rgb, fixed_tr)) =
                    fix_contrast_theme_ref(tr, bg, REQUIRED_NON_TEXT_CONTRAST, &theme_colors)
            {
                fixed.color.rgb = rgb;
                fixed.color.theme = Some(fixed_tr);
            } else {
                fixed.color.rgb = fix_contrast_rgb(fixed.color.rgb, bg, REQUIRED_NON_TEXT_CONTRAST);
                fixed.color.theme = None;
            }
            Some(fixed)
        };

        let cmd: Option<Command> = match &shape.kind {
            ShapeKind::Table(tbl) => {
                let mut new_tbl = (**tbl).clone();
                let mut changed = false;
                for row in &mut new_tbl.rows {
                    for cell in &mut row.cells {
                        if cell.merged {
                            continue;
                        }
                        let cell_bg = cell.fill.backdrop_rgb().unwrap_or(slide_bg);
                        if issue.rule == AccessibilityRuleId::InsufficientContrast
                            && let Some(fixed_tb) = fix_text_body(&cell.text, cell_bg)
                        {
                            cell.text = fixed_tb;
                            changed = true;
                        }
                        if issue.rule == AccessibilityRuleId::InsufficientNonTextContrast {
                            for slot in [
                                &mut cell.borders.top,
                                &mut cell.borders.bottom,
                                &mut cell.borders.left,
                                &mut cell.borders.right,
                            ] {
                                if let Some(b) = slot.as_ref()
                                    && let Some(fixed_b) = fix_stroke(b, cell_bg)
                                {
                                    *slot = Some(fixed_b);
                                    changed = true;
                                }
                            }
                        }
                    }
                }
                changed.then(|| Command::SetShapeKind {
                    slide: issue.slide_id,
                    shape: shape_id,
                    kind: Box::new(ShapeKind::Table(Box::new(new_tbl))),
                })
            }
            _ => match issue.rule {
                AccessibilityRuleId::InsufficientContrast => {
                    let bg = shape.backdrop_rgb().unwrap_or(slide_bg);
                    shape.text_body().and_then(|tb| fix_text_body(tb, bg)).map(|body| {
                        Command::SetTextBody {
                            slide: issue.slide_id,
                            shape: shape_id,
                            body,
                        }
                    })
                }
                AccessibilityRuleId::InsufficientNonTextContrast => {
                    let existing = match &shape.kind {
                        ShapeKind::Auto(a) => a.stroke.as_ref(),
                        ShapeKind::Picture(p) => p.stroke.as_ref(),
                        ShapeKind::Line(s) => Some(s),
                        _ => None,
                    };
                    existing.and_then(|s| fix_stroke(s, slide_bg)).map(|stroke| {
                        Command::SetStroke {
                            slide: issue.slide_id,
                            shape: shape_id,
                            stroke: Some(stroke),
                        }
                    })
                }
                _ => None,
            },
        };

        let Some(cmd) = cmd else { return false };
        crate::document_values::FIX_CONTRAST.run(self, cmd, cx);
        self.recheck_pptx_accessibility(cx);
        true
    }

    /// アクセシビリティ チェック項目カードの右クリック コンテキストメニュー項目 (PPTX-ACCESS-001..011, PPTX-AUDIT-003)
    pub(crate) fn accessibility_issue_context_menu_entries(&self, issue_idx: usize) -> Vec<crate::shell::chrome::MenuEntry> {
        use crate::shell::chrome::{MenuEntry, MenuItem};
        let Some(issue) = self
            .pptx()
            .and_then(|s| s.accessibility_panel.as_ref())
            .and_then(|p| p.report.get(issue_idx))
            .cloned()
        else {
            return Vec::new();
        };
        let s_id = issue.slide_id;
        let sh_id = issue.shape_id;

        let mut entries: Vec<MenuEntry> = vec![
            MenuItem::tr("_shell.view")
                .icon("visibility")
                .on(move |e, _, cx| e.jump_to_pptx_accessibility_issue(issue_idx, cx))
                .into(),
        ];

        match issue.fix_type {
            IssueFixType::AddAltText | IssueFixType::MarkDecorative => {
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuItem::tr("pptx.alt-text")
                        .icon("description")
                        .on(move |e, w, cx| {
                            e.jump_to_pptx_accessibility_issue(issue_idx, cx);
                            e.open_alt_text_panel(w, cx);
                        })
                        .into(),
                );
                entries.push(
                    MenuItem::tr("pptx.alt-text.decorative")
                        .icon("check_circle")
                        .on(move |e, _, cx| e.mark_accessibility_issue_decorative(issue_idx, cx))
                        .into(),
                );
            }
            IssueFixType::AddSlideTitle | IssueFixType::AddHiddenTitle => {
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuItem::tr("pptx.accessibility-panel.add-hidden-title")
                        .icon("title")
                        .on(move |e, _, cx| {
                            e.add_hidden_slide_title(s_id, None, cx);
                            e.recheck_pptx_accessibility(cx);
                        })
                        .into(),
                );
            }
            IssueFixType::EnableTableHeader => {
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuItem::tr("table.header-row")
                        .icon("table_rows")
                        .on(move |e, _, cx| e.enable_accessibility_issue_table_header(issue_idx, cx))
                        .into(),
                );
            }
            IssueFixType::CheckReadingOrder => {
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuItem::tr("pptx.accessibility-panel.check-reading-order")
                        .icon("format_list_numbered")
                        .on(move |e, _, cx| {
                            e.current_slide = s_id;
                            e.open_reading_order_pane(cx);
                        })
                        .into(),
                );
            }
            IssueFixType::AddMediaCaptions => {
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuItem::tr("_pptx.add-captions")
                        .icon("closed_caption")
                        .on(move |e, _, cx| {
                            e.current_slide = s_id;
                            if let Some(sid) = sh_id {
                                e.selection = Some(sid);
                                if e.pptx().is_some() {
                                    e.set_selection(vec![sid]);
                                }
                                e.add_selected_clip_caption(&crate::shell::i18n::text("_pptx.caption-track-language"), crate::shell::i18n::language().tag(), &crate::shell::i18n::text("_pptx.caption-template"), cx);
                            }
                            e.recheck_pptx_accessibility(cx);
                        })
                        .into(),
                );
            }
            IssueFixType::FixContrast => {
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuItem::tr("a11y.fix.contrast")
                        .icon("contrast")
                        .on(move |e, _, cx| {
                            e.fix_pptx_accessibility_contrast(issue_idx, cx);
                        })
                        .into(),
                );
            }
            IssueFixType::MakeTitleUnique
            | IssueFixType::UseMeaningfulLinkText
            | IssueFixType::General => {}
        }

        entries.extend([
            MenuEntry::Separator,
            MenuItem::tr("pptx.inspect-panel.reinspect")
                .icon("refresh")
                .on(|e, _, cx| e.recheck_pptx_accessibility(cx))
                .into(),
        ]);
        entries
    }

    /// アクセシビリティ チェック項目カード上の右クリック メニューを開く
    pub(crate) fn open_accessibility_issue_context_menu(&mut self, issue_idx: usize, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.jump_to_pptx_accessibility_issue(issue_idx, cx);
        let entries = self.accessibility_issue_context_menu_entries(issue_idx);
        self.open_popup_entries(entries, position, window, cx);
    }

    /// サイドバーのアクセシビリティ チェック パネル UI 要素
    pub fn pptx_accessibility_panel(&mut self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let panel = self.pptx()?.accessibility_panel.as_ref()?;
        let report = panel.report.clone();
        let selected_idx = panel.selected_issue;
        let msg = panel.message.clone();

        let all_issues = report.all_issues();
        let total_issues = all_issues.len();
        let truncated = report.truncated || total_issues > MAX_ACCESSIBILITY_CARDS;
        let is_clean = report.is_clean();

        let cards = all_issues
            .into_iter()
            .take(MAX_ACCESSIBILITY_CARDS)
            .enumerate()
            .map(|(ix, issue)| {
                let mut actions = Vec::new();
                match issue.fix_type {
                    IssueFixType::AddAltText | IssueFixType::MarkDecorative => {
                        actions.push(AccessibilityCardAction {
                            id: ("mark-decorative", ix).into(),
                            label: text("pptx.alt-text.decorative"),
                            stop_propagation: false,
                            on_click: Box::new(move |this, _, cx| {
                                this.mark_accessibility_issue_decorative(ix, cx);
                            }),
                        });
                    }
                    IssueFixType::AddSlideTitle | IssueFixType::AddHiddenTitle => {
                        let s_id = issue.slide_id;
                        actions.push(AccessibilityCardAction {
                            id: ("add-hidden-title", ix).into(),
                            label: text("pptx.accessibility-panel.add-hidden-title"),
                            stop_propagation: false,
                            on_click: Box::new(move |this, _, cx| {
                                this.add_hidden_slide_title(s_id, None, cx);
                                this.recheck_pptx_accessibility(cx);
                            }),
                        });
                    }
                    IssueFixType::EnableTableHeader => {
                        actions.push(AccessibilityCardAction {
                            id: ("enable-table-header", ix).into(),
                            label: text("table.header-row"),
                            stop_propagation: false,
                            on_click: Box::new(move |this, _, cx| {
                                this.enable_accessibility_issue_table_header(ix, cx);
                            }),
                        });
                    }
                    IssueFixType::CheckReadingOrder => {
                        let s_id = issue.slide_id;
                        actions.push(AccessibilityCardAction {
                            id: ("check-reading-order", ix).into(),
                            label: text("pptx.accessibility-panel.check-reading-order"),
                            stop_propagation: false,
                            on_click: Box::new(move |this, _, cx| {
                                this.current_slide = s_id;
                                this.open_reading_order_pane(cx);
                            }),
                        });
                    }
                    IssueFixType::AddMediaCaptions => {
                        let s_id = issue.slide_id;
                        let sh_id = issue.shape_id;
                        actions.push(AccessibilityCardAction {
                            id: ("add-media-captions", ix).into(),
                            label: text("_pptx.add-captions"),
                            stop_propagation: false,
                            on_click: Box::new(move |this, _, cx| {
                                this.current_slide = s_id;
                                if let Some(sid) = sh_id {
                                    this.selection = Some(sid);
                                    if this.pptx().is_some() {
                                        this.set_selection(vec![sid]);
                                    }
                                    this.add_selected_clip_caption(
                                        &crate::shell::i18n::text("_pptx.caption-track-language"),
                                        crate::shell::i18n::language().tag(),
                                        &crate::shell::i18n::text("_pptx.caption-template"),
                                        cx,
                                    );
                                }
                                this.recheck_pptx_accessibility(cx);
                            }),
                        });
                    }
                    IssueFixType::FixContrast => {
                        actions.push(AccessibilityCardAction {
                            id: ("pptx-acc-fix-contrast", ix).into(),
                            label: text("a11y.fix.contrast"),
                            stop_propagation: true,
                            on_click: Box::new(move |this, _, cx| {
                                this.fix_pptx_accessibility_contrast(ix, cx);
                            }),
                        });
                    }
                    IssueFixType::MakeTitleUnique
                    | IssueFixType::UseMeaningfulLinkText
                    | IssueFixType::General => {}
                }
                actions.push(AccessibilityCardAction {
                    id: ("jump-issue", ix).into(),
                    label: text("_shell.view"),
                    stop_propagation: false,
                    on_click: Box::new(move |this, _, cx| {
                        this.jump_to_pptx_accessibility_issue(ix, cx);
                    }),
                });

                AccessibilityIssueCard {
                    card_id: ("access-issue-card", ix).into(),
                    accessibility_id: format!("pptx-acc-issue-{ix}"),
                    severity: issue.severity,
                    title: issue.title,
                    target_name: issue.target_name,
                    description: issue.description,
                    selected: selected_idx == Some(ix),
                    show_severity_icon: false,
                    on_click: Box::new(move |this, _, cx| {
                        this.jump_to_pptx_accessibility_issue(ix, cx);
                    }),
                    on_right_click: Some(Box::new(move |this, pos, window, cx| {
                        this.open_accessibility_issue_context_menu(ix, pos, window, cx);
                    })),
                    actions,
                }
            })
            .collect();

        let is_hc = self.is_high_contrast();
        let bottom_actions = crate::shell::chrome::action_bar()
            .action(
                crate::shell::chrome::ActionDefinition::new(
                    "access-toggle-high-contrast",
                    if is_hc {
                        text("pptx.accessibility-panel.color-view")
                    } else {
                        text("pptx.accessibility-panel.high-contrast")
                    },
                    crate::shell::chrome::ActionButtonKind::Normal,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_high_contrast(cx);
                })),
            )
            .action(
                crate::shell::chrome::ActionDefinition::new(
                    "access-recheck",
                    text("pptx.inspect-panel.reinspect"),
                    crate::shell::chrome::ActionButtonKind::Normal,
                )
                .on_click(cx.listener(|this, _, _, cx| this.recheck_pptx_accessibility(cx))),
            );

        Some(accessibility_panel::render_accessibility_panel(
            AccessibilityPanelConfig {
                title: text("pptx.accessibility-panel.accessibility"),
                list_container_id: "pptx-accessibility-list",
                items_list_id: Some("pptx-accessibility-items"),
                list_aria_label: text("pptx.accessibility-panel.check-presentation-accessibility"),
                header_desc: Some(text(
                    "pptx.accessibility-panel.check-presentation-accessibility",
                )),
                summary_text: None,
                message: msg,
                truncated,
                is_clean,
                passed_id: "pptx-accessibility-passed",
                passed_title: text("pptx.accessibility-panel.no-accessibility-issues-found"),
                passed_subtitle: text("pptx.accessibility-panel.all-images-have-alternative-text"),
                passed_with_icon: false,
                total_issues,
                cards,
                on_step: |this, delta, count| {
                    if let Some(p) = this.pptx_mut().and_then(|s| s.accessibility_panel.as_mut()) {
                        p.selected_issue =
                            crate::shell::chrome::step_list_index(p.selected_issue, delta, count);
                    }
                },
                on_activate: Box::new(move |this, cx| {
                    if total_issues == 0 {
                        return;
                    }
                    let idx = this
                        .pptx()
                        .and_then(|s| s.accessibility_panel.as_ref())
                        .and_then(|p| p.selected_issue)
                        .unwrap_or(0)
                        .min(total_issues - 1);
                    this.jump_to_pptx_accessibility_issue(idx, cx);
                }),
                footer: Some(bottom_actions),
            },
            cx,
        ))
    }
}

