// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Shared chat message body rendering (Markdown for assistant replies) and
//! structured interactive cards for end-to-end form-fill, Wallet, and
//! submission workflows inside the chat stream.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::ai_assistant::UiMessageKind;
use crate::editor::BaseEditor;

/// Progress state of a step in an inline chat workflow card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatWorkflowStepStatus {
    Done,
    Active,
    Pending,
}

/// One step in a multi-step chat workflow (e.g. form open -> Wallet fill -> review -> submit).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatWorkflowStep {
    pub label: String,
    pub status: ChatWorkflowStepStatus,
}

/// A structured key-value row shown inside a chat card (form fields, Wallet claims, destination).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatKeyValue {
    pub label: String,
    pub value: String,
}

/// An inline button action rendered at the bottom of a chat card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatCardAction {
    /// Submit a follow-up prompt in the active chat.
    SendPrompt {
        label: String,
        prompt: String,
        primary: bool,
    },
    /// Open a document or form file from the device/local filesystem.
    OpenFilePicker {
        label: String,
        primary: bool,
    },
    /// Attach a form or supporting document into the chat composer.
    AttachFile {
        label: String,
    },
}

/// Interactive workflow card rendered inline inside a chat message.
///
/// Designed to carry step progress, structured field/claim previews, and
/// next-step actions as chat evolves toward end-to-end Wallet + form fill +
/// submission flows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatWorkflowCard {
    pub title: String,
    pub subtitle: Option<String>,
    pub steps: Vec<ChatWorkflowStep>,
    pub fields: Vec<ChatKeyValue>,
    pub actions: Vec<ChatCardAction>,
}

impl ChatWorkflowCard {
    /// Default 4-step electronic filing / form submission flow card.
    pub fn electronic_filing(query: Option<&str>) -> Self {
        let subtitle = query
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(|q| format!("対象: {q}"))
            .or_else(|| Some("フォーム準備から Wallet 入力・確認・提出までチャットから進められます。".into()));
        Self {
            title: "電子申請・フォーム提出フロー".into(),
            subtitle,
            steps: vec![
                ChatWorkflowStep {
                    label: "1. フォーム準備".into(),
                    status: ChatWorkflowStepStatus::Active,
                },
                ChatWorkflowStep {
                    label: "2. Wallet・プロフィール入力".into(),
                    status: ChatWorkflowStepStatus::Pending,
                },
                ChatWorkflowStep {
                    label: "3. 内容・資格情報を確認".into(),
                    status: ChatWorkflowStepStatus::Pending,
                },
                ChatWorkflowStep {
                    label: "4. 提出".into(),
                    status: ChatWorkflowStepStatus::Pending,
                },
            ],
            fields: Vec::new(),
            actions: vec![
                ChatCardAction::OpenFilePicker {
                    label: "申請書を開く".into(),
                    primary: true,
                },
                ChatCardAction::AttachFile {
                    label: "フォームを添付".into(),
                },
                ChatCardAction::SendPrompt {
                    label: "入力・提出手順を確認".into(),
                    prompt: "電子申請フォームの入力支援・提出前チェック・提出手順を教えてください。".into(),
                    primary: false,
                },
            ],
        }
    }
}

/// Structured interactive cards attached to a chat message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatCard {
    Workflow(ChatWorkflowCard),
}

/// Render a chat message body: Assistant replies are rendered as Markdown via
/// [`crate::markdown_view::markdown_view`]; User, Tool, and Error messages stay
/// plain text so raw user input and tool logs are preserved verbatim.
pub(crate) fn render_chat_message_body(
    kind: &UiMessageKind,
    text: &str,
    id: &str,
    base_px: f32,
    fg: Hsla,
    border: Hsla,
    open_document: Option<&crate::markdown_view::DocumentLinkHandler>,
) -> AnyElement {
    if *kind == UiMessageKind::Assistant {
        div()
            .w_full()
            .min_w_0()
            .text_color(fg)
            .child(crate::markdown_view::markdown_view_with_links(text, id, base_px, border, open_document))
            .into_any_element()
    } else {
        div()
            .text_size(px(base_px))
            .text_color(fg)
            .whitespace_normal()
            .child(text.to_string())
            .into_any_element()
    }
}

/// Render an inline [`ChatCard`] inside a chat bubble.
pub(crate) fn render_chat_card(
    card: &ChatCard,
    id_prefix: &str,
    disabled: bool,
    cx: &Context<BaseEditor>,
) -> AnyElement {
    match card {
        ChatCard::Workflow(wf) => render_workflow_card(wf, id_prefix, disabled, cx),
    }
}

fn render_workflow_card(
    wf: &ChatWorkflowCard,
    id_prefix: &str,
    disabled: bool,
    cx: &Context<BaseEditor>,
) -> AnyElement {
    let theme = cx.theme();
    let mut container = v_flex()
        .w_full()
        .min_w_0()
        .mt_1()
        .p_2p5()
        .gap_2()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.background);

    let mut header = v_flex().gap_0p5().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.foreground)
            .child(wf.title.clone()),
    );
    if let Some(subtitle) = &wf.subtitle {
        header = header.child(
            div()
                .text_xs()
                .whitespace_normal()
                .text_color(theme.muted_foreground)
                .child(subtitle.clone()),
        );
    }
    container = container.child(header);

    if !wf.steps.is_empty() {
        let mut steps_row = h_flex().w_full().flex_wrap().gap_1();
        for step in &wf.steps {
            let (marker, bg, border_col, text_col, weight) = match step.status {
                ChatWorkflowStepStatus::Done => (
                    "✓",
                    theme.primary.opacity(0.14),
                    theme.primary.opacity(0.35),
                    theme.foreground,
                    FontWeight::MEDIUM,
                ),
                ChatWorkflowStepStatus::Active => (
                    "●",
                    theme.primary.opacity(0.18),
                    theme.primary,
                    theme.foreground,
                    FontWeight::SEMIBOLD,
                ),
                ChatWorkflowStepStatus::Pending => (
                    "○",
                    theme.secondary.opacity(0.35),
                    theme.border,
                    theme.muted_foreground,
                    FontWeight::NORMAL,
                ),
            };
            steps_row = steps_row.child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py(px(2.))
                    .rounded(px(999.))
                    .border_1()
                    .border_color(border_col)
                    .bg(bg)
                    .text_xs()
                    .font_weight(weight)
                    .text_color(text_col)
                    .child(marker)
                    .child(step.label.clone()),
            );
        }
        container = container.child(steps_row);
    }

    if !wf.fields.is_empty() {
        let mut fields_col = v_flex()
            .w_full()
            .gap_1()
            .pt_1()
            .border_t_1()
            .border_color(theme.border);
        for field in &wf.fields {
            fields_col = fields_col.child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap_2()
                    .text_xs()
                    .child(div().text_color(theme.muted_foreground).child(field.label.clone()))
                    .child(div().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(field.value.clone())),
            );
        }
        container = container.child(fields_col);
    }

    if !wf.actions.is_empty() {
        let mut actions_row = h_flex().w_full().flex_wrap().gap_1p5().pt_1();
        for (action_idx, action) in wf.actions.iter().enumerate() {
            let btn_id = SharedString::from(format!("{id_prefix}-act-{action_idx}"));
            let btn = match action {
                ChatCardAction::SendPrompt { label, prompt, primary } => {
                    let prompt = prompt.clone();
                    Button::new(btn_id)
                        .when(*primary, |b| b.primary())
                        .when(!*primary, |b| b.outline())
                        .xsmall()
                        .disabled(disabled)
                        .label(label.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.submit_ai_assistant_text(prompt.clone(), window, cx);
                        }))
                }
                ChatCardAction::OpenFilePicker { label, primary } => {
                    Button::new(btn_id)
                        .when(*primary, |b| b.primary())
                        .when(!*primary, |b| b.outline())
                        .xsmall()
                        .disabled(disabled)
                        .label(label.clone())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_file(&crate::actions::Open, window, cx);
                        }))
                }
                ChatCardAction::AttachFile { label } => {
                    Button::new(btn_id)
                        .outline()
                        .xsmall()
                        .disabled(disabled)
                        .label(label.clone())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.pick_chat_attachments(window, cx);
                        }))
                }
            };
            actions_row = actions_row.child(btn);
        }
        container = container.child(actions_row);
    }

    container.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{ChatCardAction, ChatWorkflowCard, ChatWorkflowStepStatus};

    #[test]
    fn electronic_filing_card_starts_at_form_preparation_with_actions() {
        let card = ChatWorkflowCard::electronic_filing(Some("就労証明書"));
        assert_eq!(card.steps.len(), 4);
        assert_eq!(card.steps[0].status, ChatWorkflowStepStatus::Active);
        assert!(card.steps[1..].iter().all(|s| s.status == ChatWorkflowStepStatus::Pending));
        assert_eq!(card.subtitle.as_deref(), Some("対象: 就労証明書"));
        assert!(card.actions.iter().any(|a| matches!(a, ChatCardAction::OpenFilePicker { primary: true, .. })));
        assert!(card.actions.iter().any(|a| matches!(a, ChatCardAction::AttachFile { .. })));
    }

    #[test]
    fn electronic_filing_card_uses_default_subtitle_for_blank_query() {
        let card = ChatWorkflowCard::electronic_filing(Some("   "));
        assert!(card.subtitle.as_deref().is_some_and(|s| s.contains("Wallet")));
    }
}
