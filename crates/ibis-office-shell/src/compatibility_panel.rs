// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! 互換性チェックパネルの共通型・状態・UI 骨格。

use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

use crate::chrome::{ActionButtonKind, ActionDefinition, SidebarPanel, action_bar};
use crate::editor::BaseEditor;

/// 互換性問題の重大度
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompatibilitySeverity {
    /// 重大な機能低下 (Significant loss of functionality)
    SignificantLoss,
    /// 軽微な精度の低下 (Minor loss of fidelity)
    MinorLoss,
}

/// 互換性検査結果の共通コンテナ
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompatibilityReport<T> {
    pub significant: Vec<T>,
    pub minor: Vec<T>,
}

impl<T: Clone> CompatibilityReport<T> {
    pub fn is_clean(&self) -> bool {
        self.significant.is_empty() && self.minor.is_empty()
    }

    pub fn total_issues(&self) -> usize {
        self.significant.len() + self.minor.len()
    }

    pub fn all_issues(&self) -> Vec<T> {
        let mut all = self.significant.clone();
        all.extend(self.minor.clone());
        all
    }
}

/// 個別問題カードの共通表示データ
pub struct CompatibilityCard {
    pub id_prefix: &'static str,
    pub index: usize,
    pub severity: CompatibilitySeverity,
    pub title: String,
    pub badge: Option<String>,
    pub description: String,
    pub location: String,
    pub selected: bool,
    pub jump_label: SharedString,
    pub on_jump: Box<dyn Fn(&mut BaseEditor, &mut Window, &mut Context<BaseEditor>)>,
    pub extra_action: Option<(
        SharedString,
        Box<dyn Fn(&mut BaseEditor, &mut Window, &mut Context<BaseEditor>)>,
    )>,
    pub on_right_click: Option<Box<dyn Fn(&mut BaseEditor, Point<Pixels>, &mut Window, &mut Context<BaseEditor>)>>,
}

/// 互換性チェックパネル全体の描画パラメータ
pub struct CompatibilityPanelConfig {
    pub title: SharedString,
    pub summary_hint: SharedString,
    pub header_extra: Option<AnyElement>,
    pub no_issues_title: SharedString,
    pub clean_desc: SharedString,
    pub significant_heading: SharedString,
    pub minor_heading: SharedString,
    pub recheck_label: SharedString,
    pub close_label: SharedString,
    pub message: String,
    pub is_clean: bool,
    pub significant_cards: Vec<CompatibilityCard>,
    pub minor_cards: Vec<CompatibilityCard>,
    pub on_recheck: fn(&mut BaseEditor, &mut Window, &mut Context<BaseEditor>),
    pub on_close: fn(&mut BaseEditor, &mut Window, &mut Context<BaseEditor>),
}

fn render_card(
    card: CompatibilityCard,
    cx: &mut Context<BaseEditor>,
) -> AnyElement {
    let accent = match card.severity {
        CompatibilitySeverity::SignificantLoss => cx.theme().danger,
        CompatibilitySeverity::MinorLoss => cx.theme().warning,
    };
    let border_color = if card.selected {
        cx.theme().primary
    } else {
        accent.opacity(0.3)
    };
    let bg_color = if card.selected {
        cx.theme().primary.opacity(0.1)
    } else {
        accent.opacity(0.05)
    };

    let on_jump = card.on_jump;
    let mut actions = h_flex().gap_1().child(
        crate::chrome::action_button((card.id_prefix, card.index))
            .label(card.jump_label)
            .small()
            .outline()
            .on_click(cx.listener(move |this, _, w, cx| on_jump(this, w, cx))),
    );
    if let Some((label, on_extra)) = card.extra_action {
        actions = actions.child(
            crate::chrome::action_button(ElementId::Name(
                format!("{}-extra-{}", card.id_prefix, card.index).into(),
            ))
            .label(label)
            .small()
            .outline()
            .on_click(cx.listener(move |this, _, w, cx| on_extra(this, w, cx))),
        );
    }

    let mut header_row = h_flex()
        .justify_between()
        .items_center()
        .gap_2()
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_sm()
                .child(card.title),
        );
    if let Some(badge) = card.badge {
        header_row = header_row.child(
            div()
                .text_xs()
                .px_1()
                .rounded_sm()
                .bg(accent.opacity(0.15))
                .text_color(accent)
                .child(badge),
        );
    }

    let mut box_el = v_flex()
        .p_2()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_color(border_color)
        .bg(bg_color)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .child(header_row)
                .child(actions),
        )
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(card.description),
        )
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(card.location),
        );

    if let Some(on_right_click) = card.on_right_click {
        box_el = box_el.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                on_right_click(this, event.position, w, cx);
            }),
        );
    }

    box_el.into_any_element()
}

pub fn render_compatibility_panel(
    cfg: CompatibilityPanelConfig,
    cx: &mut Context<BaseEditor>,
) -> SidebarPanel {
    let header = v_flex()
        .gap_2()
        .children(cfg.header_extra)
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(cfg.summary_hint),
        );

    let clean_box = cfg.is_clean.then(|| {
        v_flex()
            .p_4()
            .gap_2()
            .items_center()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.theme().primary)
                    .child(cfg.no_issues_title),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(cfg.clean_desc),
            )
    });

    let mut issues_list = v_flex().gap_3();
    if !cfg.significant_cards.is_empty() {
        issues_list = issues_list.child(
            div()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .text_color(cx.theme().danger)
                .child(cfg.significant_heading),
        );
        for card in cfg.significant_cards {
            issues_list = issues_list.child(render_card(card, cx));
        }
    }
    if !cfg.minor_cards.is_empty() {
        issues_list = issues_list.child(
            div()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .text_color(cx.theme().warning)
                .child(cfg.minor_heading),
        );
        for card in cfg.minor_cards {
            issues_list = issues_list.child(render_card(card, cx));
        }
    }

    let message_box = (!cfg.message.is_empty()).then(|| {
        div()
            .p_2()
            .text_sm()
            .rounded_md()
            .bg(cx.theme().primary.opacity(0.1))
            .text_color(cx.theme().primary)
            .child(cfg.message)
    });

    let on_recheck = cfg.on_recheck;
    let on_close = cfg.on_close;
    let footer = action_bar()
        .action(
            ActionDefinition::new("compat-recheck", cfg.recheck_label, ActionButtonKind::Normal)
                .on_click(cx.listener(move |this, _, w, cx| on_recheck(this, w, cx))),
        )
        .action(
            ActionDefinition::new("compat-close", cfg.close_label, ActionButtonKind::Normal)
                .on_click(cx.listener(move |this, _, w, cx| on_close(this, w, cx))),
        );

    let body = v_flex()
        .p_4()
        .gap_3()
        .p_0()
        .child(header)
        .children(message_box)
        .children(clean_box)
        .child(issues_list);

    SidebarPanel::with_footer(cfg.title, body.into_any_element(), footer)
}
