// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! アクセシビリティ チェック パネルの共通型・状態・UI 骨格 (#608)。
//!
//! 検査規則そのものは `ibis_formats::accessibility` が単一実装を持ち、
//! 本モジュールは DOCX / PPTX / XLSX のサイドバー パネル骨格（レポート集約、
//! 修正種別分類 `IssueFixType`、200 件上限カード描画、ARIA 属性、
//! キーボード移動、コンテキストメニュー導線）を共通化する。

use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
pub use ibis_formats::accessibility::{AccessibilityRuleId, AccessibilitySeverity};

use crate::chrome::{ActionBar, SidebarPanel, action_button, navigable_panel_list};
use crate::editor::BaseEditor;
use crate::i18n::text;
use crate::icons::Material;

/// サイドバー描画時の最大カード数（全件レポートはメモリ上に保持）。
pub const MAX_ACCESSIBILITY_CARDS: usize = 200;

/// 各アクセシビリティ規則に対応する推奨修正種別。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssueFixType {
    AddAltText,
    MarkDecorative,
    AddSlideTitle,
    AddHiddenTitle,
    MakeTitleUnique,
    EnableTableHeader,
    UseMeaningfulLinkText,
    CheckReadingOrder,
    FixContrast,
    AddMediaCaptions,
    General,
}

/// 共通規則 ID から推奨修正種別を導出する。
pub fn fix_type_for_rule(rule: AccessibilityRuleId) -> IssueFixType {
    match rule {
        AccessibilityRuleId::MissingAltText | AccessibilityRuleId::PlaceholderAltText => {
            IssueFixType::AddAltText
        }
        AccessibilityRuleId::MissingSlideTitle => IssueFixType::AddSlideTitle,
        AccessibilityRuleId::DuplicateSlideTitle => IssueFixType::MakeTitleUnique,
        AccessibilityRuleId::MissingTableHeader => IssueFixType::EnableTableHeader,
        AccessibilityRuleId::AmbiguousLinkText
        | AccessibilityRuleId::RawUrlLink
        | AccessibilityRuleId::ColorOnlyLink => IssueFixType::UseMeaningfulLinkText,
        AccessibilityRuleId::CheckReadingOrder => IssueFixType::CheckReadingOrder,
        AccessibilityRuleId::InsufficientContrast
        | AccessibilityRuleId::InsufficientNonTextContrast => IssueFixType::FixContrast,
        AccessibilityRuleId::MissingMediaCaptions => IssueFixType::AddMediaCaptions,
        _ => IssueFixType::General,
    }
}

/// 形式横断のアクセシビリティ検査結果コンテナ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessibilityReport<T> {
    pub errors: Vec<T>,
    pub warnings: Vec<T>,
    pub tips: Vec<T>,
    pub truncated: bool,
}

impl<T> Default for AccessibilityReport<T> {
    fn default() -> Self {
        Self {
            errors: Vec::new(),
            warnings: Vec::new(),
            tips: Vec::new(),
            truncated: false,
        }
    }
}

impl<T> AccessibilityReport<T> {
    /// エラーと警告が 0 件ならクリーンとみなす（ヒントのみは合格扱い）。
    pub fn is_clean(&self) -> bool {
        self.errors.is_empty() && self.warnings.is_empty()
    }

    /// 全重大度の合計件数。
    pub fn total_issues(&self) -> usize {
        self.errors.len() + self.warnings.len() + self.tips.len()
    }

    /// 重大度に応じたバケットへ問題を追加する。
    pub fn push(&mut self, severity: AccessibilitySeverity, issue: T) {
        match severity {
            AccessibilitySeverity::Error => self.errors.push(issue),
            AccessibilitySeverity::Warning => self.warnings.push(issue),
            AccessibilitySeverity::Notice => self.tips.push(issue),
        }
    }

    /// エラー → 警告 → ヒントの順で走査するイテレータ。
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.errors
            .iter()
            .chain(self.warnings.iter())
            .chain(self.tips.iter())
    }

    /// インデックス指定で問題を取得する（エラー → 警告 → ヒント順）。
    pub fn get(&self, index: usize) -> Option<&T> {
        self.iter().nth(index)
    }
}

impl<T: Clone> AccessibilityReport<T> {
    /// エラー → 警告 → ヒントの順で複製した一覧を返す。
    pub fn all_issues(&self) -> Vec<T> {
        self.iter().cloned().collect()
    }
}

/// サイドバーに表示するアクセシビリティ チェック パネルの共通状態。
#[derive(Clone, Debug)]
pub struct AccessibilityPanelState<T> {
    pub report: AccessibilityReport<T>,
    pub selected_issue: Option<usize>,
    pub message: String,
}

impl<T> AccessibilityPanelState<T> {
    pub fn new(report: AccessibilityReport<T>) -> Self {
        Self {
            report,
            selected_issue: None,
            message: String::new(),
        }
    }

    pub fn update_report(&mut self, report: AccessibilityReport<T>, message: impl Into<String>) {
        self.report = report;
        self.selected_issue = None;
        self.message = message.into();
    }
}

/// 問題カード内の個別アクションボタン定義。
pub struct AccessibilityCardAction {
    pub id: ElementId,
    pub label: SharedString,
    pub stop_propagation: bool,
    pub on_click: Box<dyn Fn(&mut BaseEditor, &mut Window, &mut Context<BaseEditor>)>,
}

/// 問題カードの共通表示モデル。
pub struct AccessibilityIssueCard {
    pub card_id: ElementId,
    pub accessibility_id: String,
    pub severity: AccessibilitySeverity,
    pub title: String,
    pub target_name: String,
    pub description: String,
    pub selected: bool,
    /// DOCX のように先頭へ重大度アイコンを表示するか。
    pub show_severity_icon: bool,
    pub on_click: Box<dyn Fn(&mut BaseEditor, &mut Window, &mut Context<BaseEditor>)>,
    pub on_right_click:
        Option<Box<dyn Fn(&mut BaseEditor, Point<Pixels>, &mut Window, &mut Context<BaseEditor>)>>,
    pub actions: Vec<AccessibilityCardAction>,
}

/// アクセシビリティ チェック パネル全体の描画設定。
pub struct AccessibilityPanelConfig {
    pub title: SharedString,
    pub list_container_id: &'static str,
    /// 内側に独立した `Role::List` コンテナを置く場合の ID（PPTX / XLSX）。
    /// `None` の場合は外側の `navigable_panel_list` 自体に `Role::List` を付与する（DOCX）。
    pub items_list_id: Option<&'static str>,
    pub list_aria_label: SharedString,
    pub header_desc: Option<SharedString>,
    pub summary_text: Option<String>,
    pub message: String,
    pub truncated: bool,
    pub is_clean: bool,
    pub passed_id: &'static str,
    pub passed_title: SharedString,
    pub passed_subtitle: SharedString,
    pub passed_with_icon: bool,
    pub total_issues: usize,
    pub cards: Vec<AccessibilityIssueCard>,
    pub on_step: fn(&mut BaseEditor, i32, usize),
    pub on_activate: Box<dyn Fn(&mut BaseEditor, &mut Context<BaseEditor>)>,
    pub footer: Option<ActionBar>,
}

fn render_issue_card(card: AccessibilityIssueCard, cx: &mut Context<BaseEditor>) -> AnyElement {
    let is_error = card.severity == AccessibilitySeverity::Error;
    let is_warning = card.severity == AccessibilitySeverity::Warning;

    let (icon_name, icon_color, border_color, bg_color) = if card.show_severity_icon {
        match card.severity {
            AccessibilitySeverity::Error => (
                "error",
                cx.theme().danger,
                if card.selected {
                    cx.theme().primary
                } else {
                    cx.theme().danger.opacity(0.4)
                },
                if card.selected {
                    cx.theme().primary.opacity(0.10)
                } else {
                    cx.theme().danger.opacity(0.06)
                },
            ),
            AccessibilitySeverity::Warning => (
                "warning",
                cx.theme().warning,
                if card.selected {
                    cx.theme().primary
                } else {
                    cx.theme().warning.opacity(0.4)
                },
                if card.selected {
                    cx.theme().primary.opacity(0.10)
                } else {
                    cx.theme().warning.opacity(0.06)
                },
            ),
            AccessibilitySeverity::Notice => (
                "info",
                cx.theme().primary,
                if card.selected {
                    cx.theme().primary
                } else {
                    cx.theme().border
                },
                if card.selected {
                    cx.theme().primary.opacity(0.10)
                } else {
                    cx.theme().background
                },
            ),
        }
    } else {
        let border = if card.selected {
            cx.theme().primary
        } else if is_error {
            cx.theme().danger.opacity(0.4)
        } else if is_warning {
            cx.theme().warning.opacity(0.4)
        } else {
            cx.theme().border
        };
        let bg = if card.selected {
            cx.theme().primary.opacity(0.08)
        } else if is_error {
            cx.theme().danger.opacity(0.04)
        } else {
            cx.theme().background
        };
        ("info", cx.theme().primary, border, bg)
    };

    let sev_label = text(card.severity.i18n_key());
    let card_aria_label = if card.target_name.is_empty() {
        format!("{sev_label}: {}", card.title)
    } else {
        format!("{sev_label}: {} — {}", card.title, card.target_name)
    };
    let card_aria_desc = card.description.clone();
    let has_target = !card.target_name.is_empty();
    let indent_px = if card.show_severity_icon { px(24.) } else { px(0.) };

    let on_click = card.on_click;
    let mut item = v_flex()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .id(card.card_id)
        .role(gpui_kit::Role::ListItem)
        .aria_label(card_aria_label)
        .aria_description(card_aria_desc)
        .accessibility_id(card.accessibility_id)
        .p_2()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_color(border_color)
        .bg(bg_color)
        .cursor_pointer()
        .when(card.show_severity_icon, |el| {
            el.hover(|s| s.bg(cx.theme().secondary))
        })
        .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)));

    if let Some(on_right_click) = card.on_right_click {
        item = item.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                on_right_click(this, event.position, window, cx);
            }),
        );
    }

    if card.show_severity_icon {
        item = item.child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .items_start()
                .child(
                    Icon::new(Material(icon_name))
                        .size(px(16.))
                        .flex_none()
                        .mt(px(2.))
                        .text_color(icon_color),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().foreground)
                        .child(card.title),
                ),
        );
    } else {
        item = item.child(
            div()
                .w_full()
                .min_w_0()
                .font_weight(FontWeight::SEMIBOLD)
                .text_sm()
                .text_color(if is_error {
                    cx.theme().danger
                } else if is_warning {
                    cx.theme().warning
                } else {
                    cx.theme().foreground
                })
                .child(card.title),
        );
    }

    if has_target {
        item = item.child(
            div()
                .w_full()
                .min_w_0()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .pl(indent_px)
                .child(card.target_name),
        );
    }

    item = item.child(
        div()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .pl(indent_px)
            .child(card.description),
    );

    if !card.actions.is_empty() {
        let mut actions_row = h_flex()
            .w_full()
            .flex_wrap()
            .gap_1()
            .items_center()
            .pl(indent_px)
            .pt(px(2.));
        for act in card.actions {
            let stop_prop = act.stop_propagation;
            let on_act = act.on_click;
            actions_row = actions_row.child(
                action_button(act.id)
                    .label(act.label)
                    .small()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if stop_prop {
                            cx.stop_propagation();
                        }
                        on_act(this, window, cx);
                    })),
            );
        }
        item = item.child(actions_row);
    }

    item.into_any_element()
}

/// 共通アクセシビリティ チェック パネルを描画する。
pub fn render_accessibility_panel(
    cfg: AccessibilityPanelConfig,
    cx: &mut Context<BaseEditor>,
) -> SidebarPanel {
    let passed_title = cfg.passed_title;
    let passed_subtitle = cfg.passed_subtitle;
    let clean_box = cfg.is_clean.then(|| {
        if cfg.passed_with_icon {
            h_flex()
                .id(cfg.passed_id)
                .role(gpui_kit::Role::Status)
                .aria_label(passed_title.clone())
                .gap_2()
                .items_center()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().primary.opacity(0.35))
                .bg(cx.theme().primary.opacity(0.08))
                .child(
                    Icon::new(Material("check_circle"))
                        .size(px(20.))
                        .flex_none()
                        .text_color(cx.theme().primary),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(cx.theme().foreground)
                                .child(passed_title),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(passed_subtitle),
                        ),
                )
                .into_any_element()
        } else {
            v_flex()
                .id(cfg.passed_id)
                .role(gpui_kit::Role::Status)
                .aria_label(passed_title.clone())
                .p_3()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().primary.opacity(0.3))
                .bg(cx.theme().primary.opacity(0.08))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_sm()
                        .text_color(cx.theme().primary)
                        .child(passed_title),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(passed_subtitle),
                )
                .into_any_element()
        }
    });

    let on_step = cfg.on_step;
    let on_activate = cfg.on_activate;

    let outer_base = if cfg.items_list_id.is_some() {
        v_flex()
            .id(cfg.list_container_id)
            .p_4()
            .gap_3()
            .p_0()
    } else {
        v_flex()
            .id(cfg.list_container_id)
            .role(gpui_kit::Role::List)
            .aria_label(cfg.list_aria_label.clone())
            .accessibility_id(cfg.list_container_id)
            .w_full()
            .min_w_0()
            .gap_3()
            .px(px(18.))
            .py(px(8.))
    };

    let mut content = navigable_panel_list(
        outer_base,
        cx,
        cfg.total_issues,
        on_step,
        move |this, cx| on_activate(this, cx),
    );

    if let Some(desc) = cfg.header_desc {
        content = content.child(
            v_flex().gap_1().child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(desc),
            ),
        );
    }

    if let Some(summary) = cfg.summary_text {
        content = content.child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(summary),
        );
    }

    if !cfg.message.is_empty() {
        content = content.child(
            div()
                .p_2()
                .rounded_md()
                .bg(cx.theme().primary.opacity(0.1))
                .text_sm()
                .text_color(cx.theme().primary)
                .child(cfg.message),
        );
    }

    if cfg.truncated {
        content = content.child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(text("a11y.truncated")),
        );
    }

    content = content.children(clean_box);

    if let Some(items_id) = cfg.items_list_id {
        let mut items_list = v_flex()
            .id(items_id)
            .role(gpui_kit::Role::List)
            .aria_label(cfg.list_aria_label)
            .accessibility_id(items_id)
            .gap_2();
        for card in cfg.cards {
            items_list = items_list.child(render_issue_card(card, cx));
        }
        content = content.child(items_list).child(div().h_2());
    } else {
        for card in cfg.cards {
            content = content.child(render_issue_card(card, cx));
        }
    }

    match cfg.footer {
        Some(footer) => SidebarPanel::with_footer(cfg.title, content.into_any_element(), footer),
        None => SidebarPanel {
            title: cfg.title,
            body: content.into_any_element(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AccessibilityPanelState, AccessibilityReport, AccessibilityRuleId, AccessibilitySeverity,
        IssueFixType, fix_type_for_rule,
    };

    #[test]
    fn fix_type_for_rule_maps_shared_rules() {
        assert_eq!(
            fix_type_for_rule(AccessibilityRuleId::MissingAltText),
            IssueFixType::AddAltText
        );
        assert_eq!(
            fix_type_for_rule(AccessibilityRuleId::PlaceholderAltText),
            IssueFixType::AddAltText
        );
        assert_eq!(
            fix_type_for_rule(AccessibilityRuleId::MissingTableHeader),
            IssueFixType::EnableTableHeader
        );
        assert_eq!(
            fix_type_for_rule(AccessibilityRuleId::InsufficientContrast),
            IssueFixType::FixContrast
        );
        assert_eq!(
            fix_type_for_rule(AccessibilityRuleId::InsufficientNonTextContrast),
            IssueFixType::FixContrast
        );
        assert_eq!(
            fix_type_for_rule(AccessibilityRuleId::MissingSlideTitle),
            IssueFixType::AddSlideTitle
        );
        assert_eq!(
            fix_type_for_rule(AccessibilityRuleId::CheckReadingOrder),
            IssueFixType::CheckReadingOrder
        );
        assert_eq!(
            fix_type_for_rule(AccessibilityRuleId::MissingMediaCaptions),
            IssueFixType::AddMediaCaptions
        );
    }

    #[test]
    fn accessibility_report_tracks_severity_and_cleanliness() {
        let mut report: AccessibilityReport<&'static str> = AccessibilityReport::default();
        assert!(report.is_clean());
        assert_eq!(report.total_issues(), 0);

        report.push(AccessibilitySeverity::Notice, "tip-1");
        assert!(report.is_clean(), "notice-only report stays clean");
        assert_eq!(report.total_issues(), 1);

        report.push(AccessibilitySeverity::Warning, "warn-1");
        assert!(!report.is_clean());
        report.push(AccessibilitySeverity::Error, "err-1");
        assert_eq!(report.all_issues(), vec!["err-1", "warn-1", "tip-1"]);
        assert_eq!(report.get(0), Some(&"err-1"));
        assert_eq!(report.get(2), Some(&"tip-1"));
        assert_eq!(report.get(3), None);
    }

    #[test]
    fn accessibility_panel_state_updates_and_resets_selection() {
        let mut report = AccessibilityReport::default();
        report.push(AccessibilitySeverity::Error, "err-1");
        let mut state = AccessibilityPanelState::new(report);
        state.selected_issue = Some(0);

        let clean = AccessibilityReport::default();
        state.update_report(clean, "rechecked");
        assert_eq!(state.selected_issue, None);
        assert_eq!(state.message, "rechecked");
        assert!(state.report.is_clean());
    }
}
