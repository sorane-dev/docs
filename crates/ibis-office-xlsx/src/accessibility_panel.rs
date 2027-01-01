// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! アクセシビリティ チェック (Check Accessibility: XLSX-SEC-021, #417):
//! 共通規則エンジン (`ibis_formats::accessibility`) でワークブック全体を検査し、
//! 該当シート・セル・オブジェクトへのフォーカスを支援する。

use gpui_kit::*;
use ibis_doc_model::sheet::CellRange;
use ibis_doc_model::sheet_calc::sheet_of_slide;
use ibis_doc_model::{Command, Edge, Rgb, ShapeId, ShapeKind, SheetCommand, SlideId, StyleChange};
pub(crate) use ibis_formats::accessibility::{
    AccessibilityRuleId, AccessibilitySeverity as IssueSeverity, IssueLocation,
    REQUIRED_NON_TEXT_CONTRAST, contrast_ratio, fix_contrast_rgb, fix_contrast_sheet_theme,
    fix_contrast_theme_ref, required_text_contrast,
};

use crate::shell::accessibility_panel::{
    self, AccessibilityCardAction, AccessibilityIssueCard, AccessibilityPanelConfig,
    AccessibilityPanelState, MAX_ACCESSIBILITY_CARDS, fix_type_for_rule,
};
pub use crate::shell::accessibility_panel::IssueFixType;
use crate::shell::chrome::SidebarPanel;
use crate::shell::editor::BaseEditor;
use crate::shell::i18n::text;
use crate::ext::*;

/// 検出されたアクセシビリティの問題
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessibilityIssue {
    pub rule: AccessibilityRuleId,
    pub(crate) severity: IssueSeverity,
    pub(crate) sheet_id: SlideId,
    pub(crate) sheet_index: usize,
    pub(crate) sheet_name: String,
    pub(crate) shape_id: Option<ShapeId>,
    pub(crate) cell: Option<(u32, u32)>,
    pub title: String,
    pub target_name: String,
    pub(crate) description: String,
    pub fix_type: IssueFixType,
}

/// ワークブックのアクセシビリティ検査結果
pub type AccessibilityReport =
    crate::shell::accessibility_panel::AccessibilityReport<AccessibilityIssue>;

/// ワークブック全体を共通エンジン (`ibis_formats::accessibility`) でスキャンする (#417 L4)。
pub(crate) fn check_accessibility(p: &ibis_doc_model::Presentation) -> AccessibilityReport {
    let shared = ibis_formats::accessibility::check_xlsx_accessibility(p);
    let fallback_slide = p.slides.first().map(|s| s.id).unwrap_or(SlideId(0));
    let mut report = AccessibilityReport {
        truncated: shared.truncated,
        ..Default::default()
    };

    for item in shared.issues {
        let (sheet_id, sheet_index, sheet_name, shape_id, cell) = match item.location {
            IssueLocation::Xlsx { sheet_id, sheet_index, sheet_name, shape_id, cell } => {
                (sheet_id, sheet_index, sheet_name, shape_id, cell)
            }
            _ => (fallback_slide, 0, String::new(), None, None),
        };
        let title = text(item.rule.title_key()).to_string();
        let target_name = crate::shell::i18n::localize_accessibility_target(&item.target_name);
        let issue = AccessibilityIssue {
            rule: item.rule,
            severity: item.severity,
            sheet_id,
            sheet_index,
            sheet_name,
            shape_id,
            cell,
            title,
            target_name,
            description: text(item.rule.desc_key()).to_string(),
            fix_type: fix_type_for_rule(item.rule),
        };
        report.push(item.severity, issue);
    }

    report
}

/// サイドバーに表示するアクセシビリティ チェック パネル
pub type AccessibilityPanel = AccessibilityPanelState<AccessibilityIssue>;

#[ibis_office_macros::editor_ext(AccessibilityPanelExt)]
impl BaseEditor {
    /// アクセシビリティ チェック パネルを開く
    pub fn open_xlsx_accessibility_panel(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let report = check_accessibility(self.presentation());
        let panel = AccessibilityPanel::new(report);

        let state = self.wb_mut();
        state.close_settings();
        state.panels.accessibility = Some(panel);
        self.sidebar_open = true;
        self.promote_right_pane("xlsx_accessibility_panel");
        cx.notify();
    }

    /// アクセシビリティ チェック パネルを閉じる
    pub fn close_xlsx_accessibility_panel(&mut self, cx: &mut Context<Self>) {
        self.wb_mut().panels.accessibility = None;
        cx.notify();
    }

    pub fn is_xlsx_accessibility_panel_open(&self) -> bool {
        self.wb().panels.accessibility.is_some()
    }

    pub fn xlsx_accessibility_issue_count(&self) -> usize {
        self.wb().panels.accessibility.as_ref().map_or(0, |p| p.report.total_issues())
    }

    pub fn xlsx_accessibility_selected(&self) -> Option<usize> {
        self.wb().panels.accessibility.as_ref().and_then(|p| p.selected_issue)
    }

    pub fn find_xlsx_accessibility_issue(
        &self,
        sheet_id: SlideId,
        cell: Option<(u32, u32)>,
        shape_id: Option<ShapeId>,
        rule: AccessibilityRuleId,
    ) -> Option<usize> {
        let p = self.wb().panels.accessibility.as_ref()?;
        p.report
            .iter()
            .position(|i| i.sheet_id == sheet_id && i.cell == cell && i.shape_id == shape_id && i.rule == rule)
    }

    /// 再検査を実行
    pub fn recheck_xlsx_accessibility(&mut self, cx: &mut Context<Self>) {
        let report = check_accessibility(self.presentation());
        if let Some(p) = self.wb_mut().panels.accessibility.as_mut() {
            p.update_report(report, text("xlsx.accessibility.recheck-done").to_string());
            cx.notify();
        }
    }

    /// 問題のあるシートおよびセル・図形にジャンプ（フォーカス）
    pub fn jump_to_xlsx_accessibility_issue(&mut self, issue_idx: usize, cx: &mut Context<Self>) {
        let Some(issue) = self
            .wb()
            .panels
            .accessibility
            .as_ref()
            .and_then(|p| p.report.get(issue_idx))
            .cloned()
        else {
            return;
        };

        // シートの切り替え
        self.set_current_slide(issue.sheet_id);

        // セルの選択
        if let Some((row, col)) = issue.cell {
            let wb = self.wb_mut();
            wb.cells.insert(issue.sheet_id, (col, row));
            wb.cell_ends.remove(&issue.sheet_id);
        }

        // 図形の選択
        if let Some(shape_id) = issue.shape_id {
            self.selection = Some(shape_id);
        }

        if let Some(p) = self.wb_mut().panels.accessibility.as_mut() {
            p.selected_issue = Some(issue_idx);
        }

        cx.notify();
    }

    /// 特定のアクセシビリティ問題のシート上図形を装飾用としてマークし、再検査する (#608)
    pub fn mark_xlsx_accessibility_issue_decorative(&mut self, issue_idx: usize, cx: &mut Context<Self>) -> bool {
        let Some(issue) = self
            .wb()
            .panels
            .accessibility
            .as_ref()
            .and_then(|p| p.report.get(issue_idx))
            .cloned()
        else {
            return false;
        };
        let Some(shape_id) = issue.shape_id else {
            return false;
        };
        self.jump_to_xlsx_accessibility_issue(issue_idx, cx);
        self.run(
            vec![Command::SetShapeDecorative {
                slide: issue.sheet_id,
                shape: shape_id,
                decorative: true,
            }],
            cx,
        );
        self.recheck_xlsx_accessibility(cx);
        true
    }

    /// コントラスト不足（セル文字色・セル罫線・図形テキスト/線）を WCAG 2.1 AA 基準へ 1 手で修正（Undo/Redo・テーマ色維持対応; #417 D8 / T39）
    pub fn fix_xlsx_accessibility_contrast(&mut self, issue_idx: usize, cx: &mut Context<Self>) -> bool {
        let Some(issue) = self
            .wb()
            .panels
            .accessibility
            .as_ref()
            .and_then(|p| p.report.get(issue_idx))
            .cloned()
        else {
            return false;
        };
        if issue.fix_type != IssueFixType::FixContrast {
            return false;
        }
        self.jump_to_xlsx_accessibility_issue(issue_idx, cx);

        let theme_colors: Vec<(String, Rgb)> = self
            .presentation()
            .workbook
            .as_ref()
            .filter(|w| !w.theme_colors.is_empty())
            .map(|w| w.theme_colors.clone())
            .unwrap_or_else(|| self.presentation().theme_colors.clone());
        let Some(slide) = self.presentation().slides.iter().find(|s| s.id == issue.sheet_id) else {
            return false;
        };
        let mut commands: Vec<Command> = Vec::new();

        if let Some((row, col)) = issue.cell
            && let Some(sheet) = sheet_of_slide(slide)
            && let Some(cell) = sheet.cell(row, col)
            && let Some(style) = sheet.styles.get(cell.style as usize)
        {
            let bg = style.fill.unwrap_or(Rgb::WHITE);
            let range = CellRange {
                first_row: row,
                last_row: row,
                first_column: col,
                last_column: col,
            };
            match issue.rule {
                AccessibilityRuleId::InsufficientContrast => {
                    let size_hp = if style.font_size == 0 { 1100 } else { style.font_size };
                    let req = required_text_contrast(size_hp, style.bold);
                    if contrast_ratio(style.color, bg) < req {
                        let change = if let Some(tc) = style.color_theme
                            && let Some((rgb, fixed_tc)) =
                                fix_contrast_sheet_theme(tc, bg, req, &theme_colors)
                        {
                            StyleChange::ColorTheme(rgb, fixed_tc)
                        } else {
                            StyleChange::Color(fix_contrast_rgb(style.color, bg, req))
                        };
                        commands.push(Command::Sheet(SheetCommand::SetFormat {
                            sheet: issue.sheet_id,
                            ranges: vec![range],
                            change,
                        }));
                    }
                }
                AccessibilityRuleId::InsufficientNonTextContrast => {
                    let edges = [
                        (Edge::Top, &style.top),
                        (Edge::Bottom, &style.bottom),
                        (Edge::Left, &style.left),
                        (Edge::Right, &style.right),
                    ];
                    for (edge, border_opt) in edges {
                        if let Some(border) = border_opt
                            && contrast_ratio(border.color, bg) < REQUIRED_NON_TEXT_CONTRAST
                        {
                            let mut fixed = border.clone();
                            fixed.color = fix_contrast_rgb(border.color, bg, REQUIRED_NON_TEXT_CONTRAST);
                            commands.push(Command::Sheet(SheetCommand::SetFormat {
                                sheet: issue.sheet_id,
                                ranges: vec![range],
                                change: StyleChange::Border(edge, Some(fixed)),
                            }));
                        }
                    }
                }
                _ => {}
            }
        } else if let Some(shape_id) = issue.shape_id
            && let Some(shape) = slide.shapes.iter().find(|s| s.id == shape_id)
        {
            match issue.rule {
                AccessibilityRuleId::InsufficientContrast => {
                    let shape_bg = shape.backdrop_rgb().unwrap_or(Rgb::WHITE);
                    if let Some(tb) = shape.text_body() {
                        let mut new_tb = tb.clone();
                        let mut changed = false;
                        for p in &mut new_tb.paragraphs {
                            for r in &mut p.runs {
                                if r.text.trim().is_empty() {
                                    continue;
                                }
                                let look = new_tb.style.with_run(&r.style);
                                let req = required_text_contrast(look.font_size, look.bold);
                                if contrast_ratio(look.color, shape_bg) < req {
                                    if let Some(tr) = r.style.color_theme.or(new_tb.style.color_theme)
                                        && let Some((rgb, fixed_tr)) =
                                            fix_contrast_theme_ref(tr, shape_bg, req, &theme_colors)
                                    {
                                        r.style.color = Some(rgb);
                                        r.style.color_theme = Some(fixed_tr);
                                    } else {
                                        r.style.color = Some(fix_contrast_rgb(look.color, shape_bg, req));
                                        r.style.color_theme = None;
                                    }
                                    changed = true;
                                }
                            }
                        }
                        if changed {
                            commands.push(Command::SetTextBody {
                                slide: issue.sheet_id,
                                shape: shape_id,
                                body: new_tb,
                            });
                        }
                    }
                }
                AccessibilityRuleId::InsufficientNonTextContrast => {
                    let existing_stroke = match &shape.kind {
                        ShapeKind::Auto(a) => a.stroke.clone(),
                        ShapeKind::Picture(p) => p.stroke.clone(),
                        ShapeKind::Line(s) => Some(s.clone()),
                        _ => None,
                    };
                    if let Some(mut stroke) = existing_stroke
                        && contrast_ratio(stroke.color.rgb, Rgb::WHITE) < REQUIRED_NON_TEXT_CONTRAST
                    {
                        if let Some(tr) = stroke.color.theme
                            && let Some((rgb, fixed_tr)) = fix_contrast_theme_ref(
                                tr,
                                Rgb::WHITE,
                                REQUIRED_NON_TEXT_CONTRAST,
                                &theme_colors,
                            )
                        {
                            stroke.color.rgb = rgb;
                            stroke.color.theme = Some(fixed_tr);
                        } else {
                            stroke.color.rgb =
                                fix_contrast_rgb(stroke.color.rgb, Rgb::WHITE, REQUIRED_NON_TEXT_CONTRAST);
                            stroke.color.theme = None;
                        }
                        commands.push(Command::SetStroke {
                            slide: issue.sheet_id,
                            shape: shape_id,
                            stroke: Some(stroke),
                        });
                    }
                }
                _ => {}
            }
        }

        if commands.is_empty() {
            return false;
        }
        let batch = if commands.len() == 1 {
            commands.remove(0)
        } else {
            Command::Batch(commands)
        };
        crate::document_values::FIX_CONTRAST.run(self, batch, cx);
        self.recheck_xlsx_accessibility(cx);
        true
    }

    /// アクセシビリティ チェック項目カードの右クリック コンテキストメニュー項目 (#608)
    pub fn xlsx_accessibility_issue_context_menu_entries(
        &self,
        issue_idx: usize,
    ) -> Vec<crate::shell::chrome::MenuEntry> {
        use crate::shell::chrome::{MenuEntry, MenuItem};
        let Some(issue) = self
            .wb()
            .panels
            .accessibility
            .as_ref()
            .and_then(|p| p.report.get(issue_idx))
            .cloned()
        else {
            return Vec::new();
        };

        let mut entries: Vec<MenuEntry> = vec![
            MenuItem::tr("_shell.view")
                .icon("visibility")
                .on(move |e, _, cx| e.jump_to_xlsx_accessibility_issue(issue_idx, cx))
                .into(),
        ];

        match issue.fix_type {
            IssueFixType::AddAltText | IssueFixType::MarkDecorative if issue.shape_id.is_some() => {
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuItem::tr("pptx.alt-text.decorative")
                        .icon("check_circle")
                        .on(move |e, _, cx| {
                            e.mark_xlsx_accessibility_issue_decorative(issue_idx, cx);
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
                            e.fix_xlsx_accessibility_contrast(issue_idx, cx);
                        })
                        .into(),
                );
            }
            _ => {}
        }

        entries.extend([
            MenuEntry::Separator,
            MenuItem::tr("xlsx.accessibility.recheck")
                .icon("refresh")
                .on(|e, _, cx| e.recheck_xlsx_accessibility(cx))
                .into(),
        ]);
        entries
    }

    /// アクセシビリティ チェック項目カード上の右クリック メニューを開く (#608)
    pub fn open_xlsx_accessibility_issue_context_menu(
        &mut self,
        issue_idx: usize,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.jump_to_xlsx_accessibility_issue(issue_idx, cx);
        let entries = self.xlsx_accessibility_issue_context_menu_entries(issue_idx);
        self.open_popup_entries(entries, position, window, cx);
    }

    /// サイドバーのアクセシビリティ チェック パネル UI 要素
    pub fn xlsx_accessibility_panel(&mut self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let panel = self.wb().panels.accessibility.as_ref()?;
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
                    IssueFixType::AddAltText | IssueFixType::MarkDecorative
                        if issue.shape_id.is_some() =>
                    {
                        actions.push(AccessibilityCardAction {
                            id: ("xlsx-acc-mark-decorative", ix).into(),
                            label: text("pptx.alt-text.decorative"),
                            stop_propagation: true,
                            on_click: Box::new(move |this, _, cx| {
                                this.mark_xlsx_accessibility_issue_decorative(ix, cx);
                            }),
                        });
                    }
                    IssueFixType::FixContrast => {
                        actions.push(AccessibilityCardAction {
                            id: ("xlsx-acc-fix-contrast", ix).into(),
                            label: text("a11y.fix.contrast"),
                            stop_propagation: true,
                            on_click: Box::new(move |this, _, cx| {
                                this.fix_xlsx_accessibility_contrast(ix, cx);
                            }),
                        });
                    }
                    _ => {}
                }
                actions.push(AccessibilityCardAction {
                    id: ("jump-issue", ix).into(),
                    label: text("_shell.view"),
                    stop_propagation: false,
                    on_click: Box::new(move |this, _, cx| {
                        this.jump_to_xlsx_accessibility_issue(ix, cx);
                    }),
                });

                AccessibilityIssueCard {
                    card_id: ("xlsx-acc-issue", ix).into(),
                    accessibility_id: format!("xlsx-acc-issue-{ix}"),
                    severity: issue.severity,
                    title: issue.title,
                    target_name: issue.target_name,
                    description: issue.description,
                    selected: selected_idx == Some(ix),
                    show_severity_icon: false,
                    on_click: Box::new(move |this, _, cx| {
                        this.jump_to_xlsx_accessibility_issue(ix, cx);
                    }),
                    on_right_click: Some(Box::new(move |this, pos, window, cx| {
                        this.open_xlsx_accessibility_issue_context_menu(ix, pos, window, cx);
                    })),
                    actions,
                }
            })
            .collect();

        let bottom_actions = crate::shell::chrome::action_bar().action(
            crate::shell::chrome::ActionDefinition::new(
                "access-recheck",
                "",
                crate::shell::chrome::ActionButtonKind::Normal,
            )
            .label(text("xlsx.accessibility.recheck"))
            .on_click(cx.listener(|this, _, _, cx| this.recheck_xlsx_accessibility(cx))),
        );

        Some(accessibility_panel::render_accessibility_panel(
            AccessibilityPanelConfig {
                title: text("xlsx.accessibility.title"),
                list_container_id: "xlsx-accessibility-list",
                items_list_id: Some("xlsx-accessibility-items"),
                list_aria_label: text("xlsx.accessibility.title"),
                header_desc: Some(text("xlsx.accessibility.desc")),
                summary_text: None,
                message: msg,
                truncated,
                is_clean,
                passed_id: "xlsx-accessibility-passed",
                passed_title: text("xlsx.accessibility.passed"),
                passed_subtitle: text("xlsx.accessibility.passed-sub"),
                passed_with_icon: false,
                total_issues,
                cards,
                on_step: |this, delta, count| {
                    if let Some(p) = this.wb_mut().panels.accessibility.as_mut() {
                        p.selected_issue =
                            crate::shell::chrome::step_list_index(p.selected_issue, delta, count);
                    }
                },
                on_activate: Box::new(move |this, cx| {
                    if total_issues == 0 {
                        return;
                    }
                    let idx = this
                        .wb()
                        .panels
                        .accessibility
                        .as_ref()
                        .and_then(|p| p.selected_issue)
                        .unwrap_or(0)
                        .min(total_issues - 1);
                    this.jump_to_xlsx_accessibility_issue(idx, cx);
                }),
                footer: Some(bottom_actions),
            },
            cx,
        ))
    }
}
