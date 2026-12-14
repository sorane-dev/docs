// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Shared Mermaid diagram source editor dialog helpers for `.docx` and `.pptx`.

use gpui_kit::component::{input::TextareaState, v_flex};
use gpui_kit::*;
use ibis_formats::mermaid::{MermaidOutput, render_mermaid};

use crate::{chrome, editor::BaseEditor, i18n::text};

pub const MERMAID_MARKER: &str = "__mermaid__";

pub fn new_mermaid_textarea(
    original: &str,
    window: &mut Window,
    cx: &mut Context<BaseEditor>,
) -> Entity<TextareaState> {
    let original = original.to_string();
    cx.new(|cx| {
        let mut input = TextareaState::new(window, cx).auto_grow(8, 16);
        input.set_value(original, window, cx);
        input.focus(window, cx);
        input
    })
}

pub fn render_mermaid_svg(source: &str) -> Result<(Vec<u8>, u32, u32), &'static str> {
    let Some(MermaidOutput::Svg {
        bytes,
        width_px,
        height_px,
    }) = render_mermaid(source).filter(|output| {
        matches!(
            output,
            MermaidOutput::Svg {
                width_px,
                height_px,
                ..
            } if *width_px > 0 && *height_px > 0
        )
    })
    else {
        return Err("docx.picture.mermaid-source.invalid");
    };
    Ok((bytes, width_px, height_px))
}

pub fn mermaid_source_dialog(
    input: &Entity<TextareaState>,
    error: Option<&'static str>,
    on_apply: impl Fn(&mut BaseEditor, &mut Window, &mut Context<BaseEditor>) + 'static,
    cx: &mut Context<BaseEditor>,
) -> chrome::SidebarPanel {
    let body = v_flex()
        .gap_2()
        .p_3()
        .child(chrome::text_area_field(input))
        .children(error.map(|key| div().child(text(key))));
    let footer = chrome::action_bar()
        .action(
            chrome::ActionDefinition::new(
                "mermaid-apply",
                text("_shell.apply"),
                chrome::ActionButtonKind::Primary,
            )
            .on_click(cx.listener(move |editor, _, window, cx| on_apply(editor, window, cx))),
        )
        .action(chrome::dialog_cancel_definition(cx));
    chrome::SidebarPanel::with_footer(
        text("docx.picture.mermaid-source"),
        body.into_any_element(),
        footer,
    )
}
