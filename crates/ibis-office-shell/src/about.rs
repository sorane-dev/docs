// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! ヘルプ > ibisOffice について (the app menu's ibisOffice について on macOS), a dialog inside the editor window on every
//! platform (the shared dialog layer, shell/dialog.rs `InteractionLayer::About`):
//! the version, "Powered by ibisOffice" with the link to the project, the
//! copyright and the license. The "Powered by ibisOffice" line and its link
//! are the additional term under AGPL-3.0 section 7(b) (NOTICE,
//! docs/TRADEMARK.md): a derivative keeps them on its own About screen.
use gpui_kit::component::{ActiveTheme as _, v_flex};
use crate::editor::BaseEditor;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n;

/// What a derivative must show (NOTICE): the line and where the link goes.
pub const POWERED_BY: &str = ibis_office_base::brand::UPSTREAM_POWERED_BY;
pub const PROJECT_URL: &str = ibis_office_base::brand::UPSTREAM_PROJECT_URL;

/// The blue of the start view's links (`start_view.rs`): the 「新しいバージョンがあります。」 button.
const UPDATE_LINK_COLOR: u32 = 0x0f6cbd;

/// ヘルプ > ibisOffice について (and the app menu's item): open the About dialog in the editor window the user is in (the
/// active one, else any editor window; with none open, a start window is opened for it). Deferred: the action comes while
/// the window with the keys is being updated, when its editor cannot be updated.
pub fn open(cx: &mut App) {
    cx.defer(|cx| {
        let mut found = editor_window(cx);
        if found.is_none() {
            crate::app::open_editor(None, None, cx);
            found = editor_window(cx);
        }
        if let Some((handle, editor)) = found {
            editor.update(cx, |editor, cx| editor.show_about(cx));
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
    });
}

/// The editor window to show the dialog in: the active window when it is one, else the first.
fn editor_window(cx: &mut App) -> Option<(AnyWindowHandle, Entity<BaseEditor>)> {
    let of = |handle: AnyWindowHandle, cx: &mut App| -> Option<(AnyWindowHandle, Entity<BaseEditor>)> {
        let editor = crate::window_editors::active_in_window(handle, cx)?;
        Some((handle, editor))
    };
    if let Some(found) = cx.active_window().and_then(|w| of(w, cx)) {
        return Some(found);
    }
    cx.windows().into_iter().find_map(|w| of(w, cx))
}

/// Whether the start-up check found a newer version (never in the browser).
pub fn update_available() -> bool {
    #[cfg(not(target_family = "wasm"))]
    {
        crate::update::available_version().is_some()
    }
    #[cfg(target_family = "wasm")]
    {
        false
    }
}

/// The button's click: the question the start-up check asked, once more.
fn offer_update_again(_cx: &mut App) {
    #[cfg(not(target_family = "wasm"))]
    crate::update::offer_again(_cx);
}

/// The version number alone (`ibisOffice --version`; the version line below is this, in the words of the language).
pub fn version() -> &'static str {
    env!("IBIS_VERSION")
}

/// The version line, as shown.
pub fn version_line() -> String {
    let version = option_env!("IBIS_BUILD_NUMBER").map_or_else(
        || crate::VERSION.to_owned(),
        |number| format!("{} (build {number})", crate::VERSION),
    );
    let version = i18n::format("about.version", &[("version", &version)]);
    option_env!("IBIS_BUILD_IDENTITY").map_or_else(|| version.clone(), |identity| format!("{version} · {identity}"))
}

/// The About content (logo, version, the update button, "Powered by ibisOffice" with its link, copyright, license),
/// the dialog's content.
fn about_body(on_notices: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static, cx: &App) -> Div {
    let theme = cx.theme().clone();
    v_flex()
        .items_center()
        .justify_center()
        .gap_2()
        .child(crate::chrome::brand_logo("about-app-logo", 34., false))
        .child(div().text_color(theme.muted_foreground).child(version_line()))
        // A newer version was found at start-up: a link-like button (no frame, no underline) asks the question again.
        .when(update_available(), |d| {
            d.child(div().id("about-update").text_color(gpui_kit::rgb(UPDATE_LINK_COLOR)).cursor_pointer().child(i18n::text("about.update-available")).on_click(|_, _, cx| offer_update_again(cx)))
        })
        .child(probed_link(div().id("about-powered").mt_3().text_color(theme.link).underline().cursor_pointer().child(POWERED_BY).on_click(|_, _, cx| crate::external::open_url(PROJECT_URL, cx)), "about-powered"))
        .child(probed_link(div().id("about-url").text_size(px(12.)).text_color(theme.link).cursor_pointer().child(PROJECT_URL).on_click(|_, _, cx| crate::external::open_url(PROJECT_URL, cx)), "about-url"))
        .child(div().mt_3().text_size(px(12.)).text_color(theme.muted_foreground).child("Copyright (c) ibis inc."))
        .child(div().text_size(px(12.)).text_color(theme.muted_foreground).child(i18n::text("about.license")))
        .child(
            div()
                .id("about-third-party")
                .text_size(px(12.))
                .text_color(theme.link)
                .underline()
                .cursor_pointer()
                .child(i18n::text("about.third-party"))
                .on_click(on_notices),
        )
}

fn notice_table_row(cells: Vec<String>, heading: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let widths: &[f32] = match cells.len() {
        3 => &[0.28, 0.30, 0.42],
        4 => &[0.24, 0.12, 0.25, 0.39],
        _ => &[],
    };
    let equal_width = 1.0 / cells.len().max(1) as f32;
    div()
        .flex()
        .w_full()
        .border_b_1()
        .border_color(theme.border)
        .when(heading, |row| row.bg(theme.secondary).font_weight(FontWeight::SEMIBOLD))
        .children(cells.into_iter().enumerate().map(|(column, cell)| {
            div()
                .w(relative(widths.get(column).copied().unwrap_or(equal_width)))
                .min_w_0()
                .px_2()
                .py_1()
                .whitespace_normal()
                .child(cell)
        }))
}

fn hancom_table_row(cx: &App) -> Div {
    notice_table_row(
        vec![
            "Hancom".into(),
            i18n::text("about.hwp-spec-credit").to_string(),
            ibis_formats::hwp::SPEC_CREDIT.into(),
        ],
        false,
        cx,
    )
}

fn notice_blocks(notices: &str, cx: &App) -> Vec<Div> {
    use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
    let mut blocks = Vec::new();
    let mut table = Vec::new();
    let mut cells = Vec::new();
    let mut text = String::new();
    let mut first_table = true;
    for event in Parser::new_ext(notices, Options::ENABLE_TABLES) {
        match event {
            Event::Text(value) | Event::Code(value) | Event::Html(value) | Event::InlineHtml(value) => {
                text.push_str(&value);
            }
            Event::SoftBreak | Event::HardBreak => text.push('\n'),
            Event::Start(Tag::Link { dest_url, .. }) => {
                // Link labels remain readable and the destination is available as text.
                text.push_str(&dest_url);
                text.push(' ');
            }
            Event::End(TagEnd::TableCell) => cells.push(std::mem::take(&mut text)),
            Event::End(TagEnd::TableHead) => {
                table.push(notice_table_row(std::mem::take(&mut cells), true, cx));
            }
            Event::End(TagEnd::TableRow) => {
                table.push(notice_table_row(std::mem::take(&mut cells), false, cx));
            }
            Event::End(TagEnd::Table) => {
                if std::mem::take(&mut first_table) {
                    table.push(hancom_table_row(cx));
                }
                blocks.push(div().w_full().border_1().border_color(cx.theme().border).children(std::mem::take(&mut table)));
            }
            Event::End(TagEnd::Heading(level)) => {
                let title = std::mem::take(&mut text);
                if level != HeadingLevel::H1 {
                    blocks.push(div().pt_2().font_weight(FontWeight::SEMIBOLD).child(title));
                }
            }
            Event::End(TagEnd::Paragraph | TagEnd::CodeBlock | TagEnd::Item) if !text.is_empty() => {
                blocks.push(div().whitespace_normal().child(std::mem::take(&mut text)));
            }
            _ => {}
        }
    }
    if first_table {
        blocks.insert(0, hancom_table_row(cx));
    }
    blocks
}

fn third_party_body(cx: &App) -> Div {
    let notices = include_str!(concat!(env!("OUT_DIR"), "/third-party-notices.md"));
    v_flex()
        .p_4()
        .gap_3()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(i18n::text("about.third-party")))
        .child(
            v_flex()
                .id("third-party-notices-scroll")
                .max_h(px(320.))
                .overflow_y_scroll()
                .text_size(px(12.))
                .gap_2()
                .children(notice_blocks(notices, cx))
                .when(notices.is_empty(), |view| view.child(i18n::text("about.third-party-unavailable"))),
        )
}

/// The About screen: a modal dialog inside the window (shell/dialog.rs `InteractionLayer::About`), over the window's
/// confirmation surface, the same on every platform; 閉じる, Esc and Enter close it.
pub(crate) fn render_modal(
    third_party: bool,
    on_notices: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let footer = crate::chrome::action_bar().action(crate::chrome::ActionDefinition::new("about-close", i18n::text(if third_party { "about.third-party-back" } else { "_shell.close" }), crate::chrome::ActionButtonKind::Normal).on_click(on_close));
    crate::dialog::confirmation_surface("about-dialog", false).child(
        v_flex()
            .id("about-dialog-box")
            .w(px(if third_party { 620. } else { 420. }))
            .max_w_full()
            .rounded_lg()
            .overflow_hidden()
            .bg(theme.background)
            .text_color(theme.foreground)
            .border_1()
            .border_color(theme.border)
            .shadow_xl()
            .child(if third_party { third_party_body(cx) } else { about_body(on_notices, cx).py_6() })
            .child(crate::chrome::action_bar_host(footer.access_scope(crate::access_key::Scope::MessageBox))),
    )
}

/// The scenario tests (K0087) find a link by where it is drawn; otherwise the link as it is.
fn probed_link(link: gpui_kit::Stateful<gpui_kit::Div>, _id: &'static str) -> gpui_kit::Stateful<gpui_kit::Div> {
    #[cfg(any(all(feature = "scenarios", any(target_os = "macos", target_os = "linux", windows)), all(feature = "web-test", target_family = "wasm")))]
    let link = crate::scenario::button_probe::observe_control(link, _id.into());
    link
}
