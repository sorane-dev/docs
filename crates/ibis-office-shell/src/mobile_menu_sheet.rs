// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Mobile bottom-sheet command navigator with submenu drill-down and integrated command search.
//!
//! Reuses the existing [`BaseEditor::bar_items`] menu layout and [`BaseEditor::command_search_items`]
//! command registry so iOS, iPad, and Android stay in sync with desktop commands without showing a
//! hover-oriented desktop pull-down menu bar.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::chrome::{
    MENU_SEARCH_HISTORY_ITEM, MenuEntry, MenuId, MenuItem, Submenu, is_section_heading,
    menu_search_rows,
};
use crate::editor::BaseEditor;
use crate::icons::Material;
use crate::menu_bar::BarMenu;
use crate::menu_context::context_tone;

/// Which view is currently active inside the mobile command bottom sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MobileSheetMode {
    /// Browsing top-level menus (`menu_key == None`) or drilling into a menu and its submenus.
    Browse {
        menu_key: Option<&'static str>,
        path: Vec<usize>,
    },
    /// Live command search across all available commands and recent search history.
    Search,
}

/// Per-window state for the mobile bottom sheet (stored on [`BaseEditor`]).
pub struct MobileMenuSheet {
    pub mode: MobileSheetMode,
    pub search_input: Option<Entity<InputState>>,
}

impl MobileMenuSheet {
    pub fn root() -> Self {
        Self {
            mode: MobileSheetMode::Browse { menu_key: None, path: Vec::new() },
            search_input: None,
        }
    }

    pub fn for_menu(menu_key: &'static str) -> Self {
        Self {
            mode: MobileSheetMode::Browse { menu_key: Some(menu_key), path: Vec::new() },
            search_input: None,
        }
    }

    pub fn search(input: Entity<InputState>) -> Self {
        Self {
            mode: MobileSheetMode::Search,
            search_input: Some(input),
        }
    }

    /// Navigate one level back. Returns `false` if already at the root (sheet should close).
    pub fn go_back(&mut self) -> bool {
        match &mut self.mode {
            MobileSheetMode::Search => {
                self.mode = MobileSheetMode::Browse { menu_key: None, path: Vec::new() };
                true
            }
            MobileSheetMode::Browse { menu_key, path } => {
                if path.pop().is_some() {
                    true
                } else if menu_key.take().is_some() {
                    true
                } else {
                    false
                }
            }
        }
    }

    /// Whether the header should show a back button.
    pub fn can_go_back(&self) -> bool {
        match &self.mode {
            MobileSheetMode::Search => true,
            MobileSheetMode::Browse { menu_key, path } => menu_key.is_some() || !path.is_empty(),
        }
    }
}

/// Resolve a drill-down `path` inside `entries`, returning `(title_override, slice_of_entries)`.
/// If the document selection changed and a submenu index is no longer valid, clamps safely to the
/// deepest valid level.
pub(crate) fn resolve_drilldown<'a>(
    root_title: SharedString,
    entries: &'a [MenuEntry],
    path: &[usize],
) -> (SharedString, &'a [MenuEntry], usize) {
    let mut current_title = root_title;
    let mut current_entries = entries;
    let mut valid_depth = 0;
    for &idx in path {
        match current_entries.get(idx) {
            Some(MenuEntry::Submenu(Submenu { label, items, .. })) => {
                current_title = label.clone();
                current_entries = items;
                valid_depth += 1;
            }
            _ => break,
        }
    }
    (current_title, current_entries, valid_depth)
}

/// Icon for each top-level menu category in the mobile sheet root list.
fn menu_category_icon(menu: BarMenu) -> &'static str {
    match menu {
        BarMenu::Static(MenuId::File) => "description",
        BarMenu::Static(MenuId::Edit) => "edit",
        BarMenu::Static(MenuId::View) => "visibility",
        BarMenu::Static(MenuId::Insert) => "add_circle_outline",
        BarMenu::Static(MenuId::Format) => "text_format",
        BarMenu::Static(MenuId::Data) => "table_chart",
        BarMenu::Static(MenuId::Slide) => "slideshow",
        BarMenu::Static(MenuId::Tools) => "build",
        BarMenu::Static(MenuId::Review) => "rate_review",
        BarMenu::Static(MenuId::Window) => "web_asset",
        BarMenu::Static(MenuId::Help) => "help_outline",
        BarMenu::Static(_) => "menu",
        BarMenu::Context(_) => "tune",
    }
}

impl BaseEditor {
    /// Open the mobile bottom sheet at the top-level menu list.
    pub fn open_mobile_sheet_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        self.close_menu(cx);
        self.mobile_viewer_menu_open = false;
        self.mobile_page_picker_open = false;
        self.mobile_sheet = Some(MobileMenuSheet::root());
        cx.notify();
    }

    /// Open the mobile bottom sheet directly to `menu_id` (e.g. `MenuId::Insert` or `MenuId::Format`),
    /// falling back to the root menu list if this document kind does not have that menu.
    pub fn open_mobile_sheet_menu(&mut self, menu_id: MenuId, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        self.close_menu(cx);
        self.mobile_viewer_menu_open = false;
        self.mobile_page_picker_open = false;
        let key = menu_id.key();
        let has_menu = self.bar_items().iter().any(|(m, _)| m.key() == key);
        self.mobile_sheet = Some(if has_menu {
            MobileMenuSheet::for_menu(key)
        } else {
            MobileMenuSheet::root()
        });
        cx.notify();
    }

    /// Open the mobile bottom sheet directly in live command search mode.
    pub fn open_mobile_sheet_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.mobile_viewer_menu_open = false;
        self.mobile_page_picker_open = false;
        crate::menu_search_history::invalidate();
        let input = self.ensure_toolbar_search_input("mobile-menu-search", window, cx);
        input.update(cx, |state, cx| {
            state.set_value("", window, cx);
            state.focus(window, cx);
        });
        self.mobile_sheet = Some(MobileMenuSheet::search(input));
        cx.notify();
    }

    /// Close the mobile bottom sheet if open.
    pub fn close_mobile_sheet(&mut self, cx: &mut Context<Self>) {
        self.stop_voice_command_search(cx);
        if self.mobile_sheet.take().is_some() {
            cx.notify();
        }
    }

    /// Toggle the optional desktop menu bar on tablet-sized mobile OS viewports.
    pub fn toggle_mobile_desktop_menu_bar(&mut self, cx: &mut Context<Self>) {
        self.mobile_desktop_menu_bar = !self.mobile_desktop_menu_bar;
        cx.notify();
    }

    /// Render the mobile bottom sheet overlay (backdrop + drill-down list or live command search).
    pub(crate) fn render_mobile_menu_sheet(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mode = self.mobile_sheet.as_ref()?.mode.clone();
        let search_input = self.mobile_sheet.as_ref().and_then(|s| s.search_input.clone());
        let can_back = self.mobile_sheet.as_ref().is_some_and(MobileMenuSheet::can_go_back);
        let theme = cx.theme().clone();
        let viewport = window.viewport_size();
        let is_tablet = !crate::narrow_layout::is_narrow(window);
        let max_sheet_h = (f32::from(viewport.height) * 0.72).clamp(260.0, 540.0);

        let (title, body_content): (SharedString, Vec<AnyElement>) = match mode {
            MobileSheetMode::Search => {
                let title = crate::i18n::text("_shell.search-menus");
                let rows = self.build_mobile_search_rows(&search_input, &theme, cx);
                (title, rows)
            }
            MobileSheetMode::Browse { menu_key: None, .. } => {
                let title: SharedString = if self.has_document {
                    "メニュー".into()
                } else {
                    "soraneDocs".into()
                };
                let rows = self.build_mobile_root_rows(is_tablet, &theme, cx);
                (title, rows)
            }
            MobileSheetMode::Browse { menu_key: Some(key), path } => {
                let items = self.bar_items();
                if let Some((menu, entries)) = items.into_iter().find(|(m, _)| m.key() == key) {
                    let (resolved_title, slice, valid_depth) = resolve_drilldown(menu.label(), &entries, &path);
                    if valid_depth < path.len()
                        && let Some(sheet) = self.mobile_sheet.as_mut()
                        && let MobileSheetMode::Browse { path: ref mut p, .. } = sheet.mode
                    {
                        p.truncate(valid_depth);
                    }
                    let rows = self.build_mobile_entry_rows(slice, &theme, cx);
                    (resolved_title, rows)
                } else {
                    if let Some(sheet) = self.mobile_sheet.as_mut() {
                        sheet.mode = MobileSheetMode::Browse { menu_key: None, path: Vec::new() };
                    }
                    let rows = self.build_mobile_root_rows(is_tablet, &theme, cx);
                    ("メニュー".into(), rows)
                }
            }
        };

        let is_search = matches!(self.mobile_sheet.as_ref().map(|s| &s.mode), Some(MobileSheetMode::Search));
        let show_search_button = !is_search && self.has_document;

        let sheet = v_flex()
            .id("mobile-menu-sheet")
            .w_full()
            .when(is_tablet, |d| d.max_w(px(520.)).mx_auto())
            .max_h(px(max_sheet_h))
            .rounded_t_xl()
            .bg(theme.popover)
            .border_t_1()
            .when(is_tablet, |d| d.border_x_1())
            .border_color(theme.border)
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Drag handle indicator
            .child(
                div()
                    .w_full()
                    .pt_2()
                    .pb_1()
                    .flex()
                    .justify_center()
                    .child(div().w(px(36.)).h(px(4.)).rounded_full().bg(theme.border)),
            )
            // Sheet header
            .child(
                h_flex()
                    .h(px(44.))
                    .px_2()
                    .gap_1()
                    .items_center()
                    .border_b_1()
                    .border_color(theme.border)
                    .when(can_back, |header| {
                        header.child(
                            div()
                                .id("mobile-sheet-back")
                                .size(px(36.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_md()
                                .cursor_pointer()
                                .text_color(theme.popover_foreground)
                                .hover(|s| s.bg(theme.list_hover))
                                .child(Icon::new(Material("arrow_back")).size(px(20.)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(sheet) = this.mobile_sheet.as_mut()
                                        && !sheet.go_back()
                                    {
                                        this.mobile_sheet = None;
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.popover_foreground)
                            .child(title),
                    )
                    .when(show_search_button, |header| {
                        header.child(
                            div()
                                .id("mobile-sheet-open-search")
                                .size(px(36.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_md()
                                .cursor_pointer()
                                .text_color(theme.popover_foreground)
                                .hover(|s| s.bg(theme.list_hover))
                                .child(Icon::new(Material("search")).size(px(20.)))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_mobile_sheet_search(window, cx);
                                })),
                        )
                    })
                    .child(
                        div()
                            .id("mobile-sheet-close")
                            .size(px(36.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .hover(|s| s.bg(theme.list_hover))
                            .child(Icon::new(Material("close")).size(px(18.)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_mobile_sheet(cx);
                            })),
                    ),
            )
            // Optional live search input pinned below header in Search mode
            .when(is_search, |s| {
                let stt_available = crate::speech::capabilities().stt;
                let listening = self.speech.listening;
                s.when_some(search_input.clone(), |s, input| {
                    s.child(
                        v_flex()
                            .px_3()
                            .py_2()
                            .gap_1()
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Input::new(&input)
                                                .cleanable(true)
                                                .prefix(Icon::new(Material("search")).size(px(18.)).text_color(theme.muted_foreground)),
                                        ),
                                    )
                                    .when(stt_available, |row| {
                                        row.child(
                                            div()
                                                .id("mobile-sheet-voice-search")
                                                .size(px(38.))
                                                .flex_shrink_0()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .rounded_full()
                                                .cursor_pointer()
                                                .when(listening, |d| d.bg(theme.accent).text_color(theme.accent_foreground))
                                                .when(!listening, |d| {
                                                    d.bg(theme.muted.opacity(0.6))
                                                        .text_color(theme.popover_foreground)
                                                        .hover(|s| s.bg(theme.list_hover))
                                                })
                                                .child(Icon::new(Material(if listening { "mic_off" } else { "mic" })).size(px(20.)))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.toggle_voice_command_search(window, cx);
                                                })),
                                        )
                                    }),
                            )
                            .when(listening, |box_el| {
                                box_el.child(
                                    div()
                                        .px_1()
                                        .text_xs()
                                        .text_color(theme.accent)
                                        .child("音声を聞き取り中… コマンド名を話してください"),
                                )
                            }),
                    )
                })
            })
            // Scrollable body
            .child(
                v_flex()
                    .id("mobile-sheet-list")
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .gap_0p5()
                    .overflow_y_scrollbar()
                    .children(body_content),
            );

        Some(
            div()
                .id("mobile-menu-sheet-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .justify_end()
                .bg(gpui_kit::black().opacity(0.32))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.close_mobile_sheet(cx);
                }))
                .child(sheet)
                .into_any_element(),
        )
    }

    fn build_mobile_root_rows(
        &self,
        is_tablet: bool,
        theme: &gpui_kit::component::Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if self.has_document {
            // Prominent command search trigger at the top of the sheet
            rows.push(
                h_flex()
                    .id("mobile-sheet-quick-search")
                    .w_full()
                    .h(px(44.))
                    .px_3()
                    .mb_1()
                    .gap_2()
                    .items_center()
                    .rounded_lg()
                    .bg(theme.muted.opacity(0.6))
                    .border_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .hover(|s| s.bg(theme.list_hover))
                    .child(Icon::new(Material("search")).size(px(18.)))
                    .child(crate::i18n::text("_shell.search-menus"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_mobile_sheet_search(window, cx);
                    }))
                    .into_any_element(),
            );
        }

        let dark = crate::palette::is_dark();
        for (idx, (menu, entries)) in self.bar_items().into_iter().enumerate() {
            if entries.is_empty() {
                continue;
            }
            let key = menu.key();
            let label = menu.label();
            let icon_name = menu_category_icon(menu);
            let context_color = match menu {
                BarMenu::Context(_) => {
                    let tone = context_tone(self.kind(), dark);
                    Some(gpui_kit::rgb(tone.fg))
                }
                BarMenu::Static(_) => None,
            };

            rows.push(
                h_flex()
                    .id(("mobile-sheet-cat", idx))
                    .w_full()
                    .h(px(46.))
                    .px_3()
                    .gap_3()
                    .items_center()
                    .rounded_md()
                    .cursor_pointer()
                    .text_sm()
                    .text_color(theme.popover_foreground)
                    .hover(|s| s.bg(theme.list_hover))
                    .child(
                        Icon::new(Material(icon_name))
                            .size(px(20.))
                            .text_color(context_color.map(Into::into).unwrap_or(theme.muted_foreground)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(context_color.is_some(), |d| d.font_weight(FontWeight::SEMIBOLD))
                            .when_some(context_color, |d, c| d.text_color(c))
                            .child(label),
                    )
                    .child(Icon::new(IconName::ChevronRight).size(px(16.)).text_color(theme.muted_foreground))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mobile_sheet = Some(MobileMenuSheet::for_menu(key));
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }

        // On tablet (>= 720px), allow power users (e.g. with external keyboard) to toggle the classic desktop menu bar.
        if is_tablet && self.has_document {
            rows.push(div().h(px(1.)).my_1().mx_2().bg(theme.border.opacity(0.6)).into_any_element());
            let shown = self.mobile_desktop_menu_bar;
            rows.push(
                h_flex()
                    .id("mobile-sheet-toggle-menubar")
                    .w_full()
                    .h(px(46.))
                    .px_3()
                    .gap_3()
                    .items_center()
                    .rounded_md()
                    .cursor_pointer()
                    .text_sm()
                    .text_color(theme.popover_foreground)
                    .hover(|s| s.bg(theme.list_hover))
                    .child(
                        Icon::new(Material(if shown { "check_box" } else { "check_box_outline_blank" }))
                            .size(px(20.))
                            .text_color(if shown { theme.accent } else { theme.muted_foreground }),
                    )
                    .child(div().flex_1().min_w_0().truncate().child("メニューバーを表示"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_mobile_desktop_menu_bar(cx);
                        this.close_mobile_sheet(cx);
                    }))
                    .into_any_element(),
            );
        }

        rows
    }

    fn build_mobile_entry_rows(
        &self,
        entries: &[MenuEntry],
        theme: &gpui_kit::component::Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        for (idx, entry) in entries.iter().enumerate() {
            match entry {
                MenuEntry::Separator => {
                    rows.push(div().h(px(1.)).my_1().mx_2().bg(theme.border.opacity(0.6)).into_any_element());
                }
                MenuEntry::Item(item) => {
                    rows.push(self.render_mobile_menu_item_row(idx, item, None, theme, cx));
                }
                MenuEntry::Submenu(sub) => {
                    let enabled = !sub.items.is_empty();
                    let icon_name = sub.icon.unwrap_or("folder");
                    rows.push(
                        h_flex()
                            .id(("mobile-sheet-sub", idx))
                            .w_full()
                            .h(px(46.))
                            .px_3()
                            .gap_3()
                            .items_center()
                            .rounded_md()
                            .text_sm()
                            .when(enabled, |d| {
                                d.cursor_pointer()
                                    .text_color(theme.popover_foreground)
                                    .hover(|s| s.bg(theme.list_hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(sheet) = this.mobile_sheet.as_mut()
                                            && let MobileSheetMode::Browse { path, .. } = &mut sheet.mode
                                        {
                                            path.push(idx);
                                        }
                                        cx.notify();
                                    }))
                            })
                            .when(!enabled, |d| d.text_color(theme.muted_foreground.opacity(0.45)))
                            .child(Icon::new(Material(icon_name)).size(px(18.)).text_color(if enabled {
                                theme.muted_foreground
                            } else {
                                theme.muted_foreground.opacity(0.45)
                            }))
                            .child(div().flex_1().min_w_0().truncate().child(sub.label.clone()))
                            .child(Icon::new(IconName::ChevronRight).size(px(16.)).text_color(theme.muted_foreground))
                            .into_any_element(),
                    );
                }
                MenuEntry::Tiles(items) => {
                    let mut grid = div().w_full().flex().flex_wrap().gap_2().px_2().py_1();
                    for (t_idx, item) in items.iter().enumerate() {
                        let enabled = item.enabled();
                        let handler = item.handler.clone();
                        let tile = v_flex()
                            .id(("mobile-sheet-tile", idx * 1000 + t_idx))
                            .w(px(96.))
                            .p_2()
                            .gap_1()
                            .items_center()
                            .rounded_lg()
                            .border_1()
                            .border_color(if item.checked { theme.accent } else { theme.border })
                            .when(item.checked, |d| d.bg(theme.accent.opacity(0.12)))
                            .when(enabled, |d| {
                                d.cursor_pointer()
                                    .hover(|s| s.bg(theme.list_hover))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_mobile_sheet(cx);
                                        if let Some(h) = &handler {
                                            crate::chrome::dispatch(h, this, window, cx);
                                        }
                                    }))
                            })
                            .when(!enabled, |d| d.opacity(0.45))
                            .when_some(item.thumb.as_ref(), |d, thumb| d.child(thumb(self, 72.0)))
                            .when(item.thumb.is_none(), |d| {
                                d.child(Icon::new(Material(item.icon.unwrap_or("widgets"))).size(px(22.)).text_color(theme.popover_foreground))
                            })
                            .child(
                                div()
                                    .w_full()
                                    .text_xs()
                                    .truncate()
                                    .text_color(theme.popover_foreground)
                                    .child(item.label.clone()),
                            );
                        grid = grid.child(tile);
                    }
                    rows.push(grid.into_any_element());
                }
                MenuEntry::Palette(palette) => {
                    let mut wrap = v_flex().w_full().gap_2().px_2().py_1();
                    if let Some(none_item) = &palette.none {
                        wrap = wrap.child(self.render_mobile_menu_item_row(idx * 1000 + 1, none_item, None, theme, cx));
                    }
                    let mut swatches = div().w_full().flex().flex_wrap().gap_1p5().px_1();
                    let all_swatches = palette
                        .theme
                        .iter()
                        .flatten()
                        .chain(palette.standard.iter());
                    for (s_idx, swatch) in all_swatches.enumerate() {
                        let handler = swatch.item.handler.clone();
                        let color = gpui_kit::rgb(swatch.rgb.0);
                        let checked = swatch.item.checked;
                        swatches = swatches.child(
                            div()
                                .id(("mobile-sheet-swatch", idx * 1000 + s_idx))
                                .size(px(30.))
                                .rounded_md()
                                .bg(color)
                                .border_1()
                                .border_color(if checked { theme.accent } else { theme.border })
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.close_mobile_sheet(cx);
                                    if let Some(h) = &handler {
                                        crate::chrome::dispatch(h, this, window, cx);
                                    }
                                })),
                        );
                    }
                    wrap = wrap.child(swatches);
                    if let Some(more_item) = &palette.more {
                        wrap = wrap.child(self.render_mobile_menu_item_row(idx * 1000 + 999, more_item, None, theme, cx));
                    }
                    rows.push(wrap.into_any_element());
                }
            }
        }
        rows
    }

    fn build_mobile_search_rows(
        &self,
        search_input: &Option<Entity<InputState>>,
        theme: &gpui_kit::component::Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let query = search_input
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default();
        let all_items = self.command_search_items();
        let history = crate::menu_search_history::load(self.kind());
        let matched = menu_search_rows(&all_items, &query, &history);

        if matched.is_empty() {
            return vec![
                div()
                    .w_full()
                    .py_6()
                    .flex()
                    .justify_center()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("一致するコマンドがありません")
                    .into_any_element(),
            ];
        }

        let mut rows = Vec::with_capacity(matched.len());
        for (idx, item) in matched.iter().enumerate() {
            if is_section_heading(item) {
                rows.push(
                    div()
                        .w_full()
                        .px_3()
                        .pt_2()
                        .pb_1()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(item.label.clone())
                        .into_any_element(),
                );
                continue;
            }
            if item.id == MENU_SEARCH_HISTORY_ITEM {
                let text = item.label.to_string();
                let input_opt = search_input.clone();
                rows.push(
                    h_flex()
                        .id(("mobile-search-hist", idx))
                        .w_full()
                        .h(px(44.))
                        .px_3()
                        .gap_3()
                        .items_center()
                        .rounded_md()
                        .cursor_pointer()
                        .text_sm()
                        .text_color(theme.popover_foreground)
                        .hover(|s| s.bg(theme.list_hover))
                        .child(Icon::new(Material("history")).size(px(18.)).text_color(theme.muted_foreground))
                        .child(div().flex_1().min_w_0().truncate().child(item.label.clone()))
                        .on_click(cx.listener(move |_, _, window, cx| {
                            if let Some(input) = &input_opt {
                                input.update(cx, |state, cx| {
                                    state.set_value(&text, window, cx);
                                    state.focus(window, cx);
                                });
                            }
                            cx.notify();
                        }))
                        .into_any_element(),
                );
                continue;
            }
            let record_query = (!query.trim().is_empty()).then(|| query.trim().to_string());
            rows.push(self.render_mobile_menu_item_row(idx, item, record_query, theme, cx));
        }
        rows
    }

    fn render_mobile_menu_item_row(
        &self,
        idx: usize,
        item: &MenuItem,
        record_search_query: Option<String>,
        theme: &gpui_kit::component::Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let enabled = item.enabled();
        let handler = item.handler.clone();
        let leading: AnyElement = if item.checked {
            Icon::new(Material("check")).size(px(18.)).text_color(theme.accent).into_any_element()
        } else if let Some(swatch) = item.swatch {
            div()
                .size(px(16.))
                .rounded_sm()
                .bg(gpui_kit::rgb(swatch.0))
                .border_1()
                .border_color(theme.border)
                .into_any_element()
        } else if let Some((color, icon_name)) = item.format_mark {
            Icon::new(Material::fill(icon_name))
                .size(px(18.))
                .text_color(crate::palette::rgb(color))
                .into_any_element()
        } else if let Some(icon_name) = item.icon {
            Icon::new(Material(icon_name))
                .size(px(18.))
                .text_color(if enabled { theme.muted_foreground } else { theme.muted_foreground.opacity(0.45) })
                .into_any_element()
        } else {
            div().size(px(18.)).into_any_element()
        };

        h_flex()
            .id(("mobile-sheet-item", idx))
            .w_full()
            .h(px(46.))
            .px_3()
            .gap_3()
            .items_center()
            .rounded_md()
            .text_sm()
            .when(enabled, |d| {
                d.cursor_pointer()
                    .text_color(theme.popover_foreground)
                    .hover(|s| s.bg(theme.list_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(q) = &record_search_query {
                            crate::menu_search_history::record(this.kind(), q);
                        }
                        this.close_mobile_sheet(cx);
                        if let Some(h) = &handler {
                            crate::chrome::dispatch(h, this, window, cx);
                        }
                    }))
            })
            .when(!enabled, |d| d.text_color(theme.muted_foreground.opacity(0.45)))
            .child(leading)
            .child(div().flex_1().min_w_0().truncate().child(item.label.clone()))
            .when_some(item.hint.clone().or_else(|| item.note.clone()), |d, note| {
                d.child(div().text_xs().text_color(theme.muted_foreground).child(note))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{MobileMenuSheet, MobileSheetMode, resolve_drilldown};
    use crate::chrome::{MenuEntry, MenuItem, Submenu};

    fn sample_entries() -> Vec<MenuEntry> {
        vec![
            MenuEntry::Item(MenuItem::new("a", "Alpha")),
            MenuEntry::Submenu(Submenu::new(
                "sub1",
                "folder",
                "Level 1",
                vec![
                    MenuEntry::Item(MenuItem::new("b", "Beta")),
                    MenuEntry::Submenu(Submenu::new(
                        "sub2",
                        "folder",
                        "Level 2",
                        vec![MenuEntry::Item(MenuItem::new("c", "Gamma"))],
                    )),
                ],
            )),
        ]
    }

    #[test]
    fn drilldown_resolves_nested_submenus_and_clamps_invalid_paths() {
        let entries = sample_entries();

        let (title, slice, depth) = resolve_drilldown("Format".into(), &entries, &[]);
        assert_eq!(title.as_ref(), "Format");
        assert_eq!(slice.len(), 2);
        assert_eq!(depth, 0);

        let (title, slice, depth) = resolve_drilldown("Format".into(), &entries, &[1]);
        assert_eq!(title.as_ref(), "Level 1");
        assert_eq!(slice.len(), 2);
        assert_eq!(depth, 1);

        let (title, slice, depth) = resolve_drilldown("Format".into(), &entries, &[1, 1]);
        assert_eq!(title.as_ref(), "Level 2");
        assert_eq!(slice.len(), 1);
        assert_eq!(depth, 2);

        // Stale index past a leaf clamps safely to the deepest valid submenu
        let (title, slice, depth) = resolve_drilldown("Format".into(), &entries, &[1, 1, 99]);
        assert_eq!(title.as_ref(), "Level 2");
        assert_eq!(slice.len(), 1);
        assert_eq!(depth, 2);

        // Non-submenu index stops immediately
        let (title, slice, depth) = resolve_drilldown("Format".into(), &entries, &[0]);
        assert_eq!(title.as_ref(), "Format");
        assert_eq!(slice.len(), 2);
        assert_eq!(depth, 0);
    }

    #[test]
    fn sheet_back_navigation_unwinds_path_then_menu_then_closes() {
        let mut sheet = MobileMenuSheet {
            mode: MobileSheetMode::Browse { menu_key: Some("menu.format"), path: vec![1, 2] },
            search_input: None,
        };
        assert!(sheet.can_go_back());
        assert!(sheet.go_back());
        assert_eq!(sheet.mode, MobileSheetMode::Browse { menu_key: Some("menu.format"), path: vec![1] });
        assert!(sheet.go_back());
        assert_eq!(sheet.mode, MobileSheetMode::Browse { menu_key: Some("menu.format"), path: vec![] });
        assert!(sheet.go_back());
        assert_eq!(sheet.mode, MobileSheetMode::Browse { menu_key: None, path: vec![] });
        assert!(!sheet.can_go_back());
        assert!(!sheet.go_back());
    }
}
