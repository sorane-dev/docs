// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Compact phone viewing UI (top bar, overflow menu, and floating bottom pill).
//!
//! When a phone-sized viewport (`width < 600`) opens a file, it starts in viewing mode
//! (`phone_view_only`): one-finger drags scroll the document naturally, while the top bar
//! and floating pill provide navigation, search, export/open, fit-to-width, and an
//! explicit switch to editing mode.

use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::actions::{Open, Save};
use crate::editor::BaseEditor;
use crate::format::with_format;
use crate::icons::Material;

impl BaseEditor {
    /// Whether any menu item with `id` is currently enabled.
    pub(crate) fn has_enabled_menu_command(&mut self, id: &str) -> bool {
        self.menus().find_mut(id).is_some_and(|item| item.enabled())
    }

    /// Execute an enabled menu item by its command id (e.g. `"edit.find-replace"`).
    pub(crate) fn run_menu_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let handler = self.menus().find_mut(id).and_then(|item| item.enabled().then(|| item.handler.clone()).flatten());
        if let Some(handler) = handler {
            crate::chrome::dispatch(&handler, self, window, cx);
            true
        } else {
            false
        }
    }

    /// Whether a sidebar panel allowed during phone viewing mode (AI assistant or Find) is open.
    pub(crate) fn mobile_viewer_sidebar_open(&self) -> bool {
        self.ai_assistant.is_some()
            || self.shape_edit.find.is_some()
            || self.sidebar_open
    }

    /// Short position label for the bottom floating pill (e.g. `1 / 12` or sheet name).
    fn mobile_position_label(&self) -> SharedString {
        let slides = &self.presentation().slides;
        let index = self.presentation().slide_index(self.current_slide).unwrap_or(0);
        let items = with_format!(self, status_items(self));
        if let Some(sheet_or_item) = items.first().filter(|_| self.presentation().workbook.is_some()) {
            return crate::i18n::text(sheet_or_item);
        }
        format!("{} / {}", index + 1, slides.len().max(1)).into()
    }

    /// Compact document controls for phone-sized windows.
    pub(crate) fn render_mobile_viewer_bar(&mut self, narrow_phone: bool, cx: &mut Context<Self>) -> AnyElement {
        let editing = self.is_phone_editing();
        let can_find = !editing && self.has_document && self.has_enabled_menu_command("edit.find-replace");
        let theme = cx.theme();
        let name = self.file_name.clone().unwrap_or_else(|| "soraneDocs".into());
        let can_edit = narrow_phone && !self.file_is_read_only() && self.host.read_only.is_none();

        if !editing {
            return h_flex()
                .h(px(48.))
                .flex_shrink_0()
                .px_2()
                .gap_1()
                .items_center()
                .bg(theme.title_bar)
                .border_b_1()
                .border_color(theme.title_bar_border)
                .when(self.has_document, |bar| {
                    bar.child(
                        div()
                            .id("mobile-back-to-start")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(40.))
                            .rounded_md()
                            .cursor_pointer()
                            .text_color(theme.foreground)
                            .child(Icon::new(Material("arrow_back")).size(px(20.)))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.mobile_viewer_menu_open = false;
                                this.stop_read_aloud(cx);
                                this.back_to_start(window, cx);
                            })),
                    )
                })
                .child(div().flex_1().min_w_0().px_1().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(name))
                .when(can_find, |bar| {
                    bar.child(
                        div()
                            .id("mobile-find")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(40.))
                            .rounded_md()
                            .cursor_pointer()
                            .text_color(theme.foreground)
                            .child(Icon::new(Material("search")).size(px(20.)))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.mobile_viewer_menu_open = false;
                                this.run_menu_command("edit.find-replace", window, cx);
                            })),
                    )
                })
                .child(
                    div()
                        .id("mobile-more-menu")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(40.))
                        .rounded_md()
                        .cursor_pointer()
                        .when(self.mobile_viewer_menu_open, |d| d.bg(theme.accent).text_color(theme.accent_foreground))
                        .when(!self.mobile_viewer_menu_open, |d| d.text_color(theme.foreground))
                        .child(Icon::new(Material("more_horiz")).size(px(20.)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mobile_viewer_menu_open = !this.mobile_viewer_menu_open;
                            cx.notify();
                        })),
                )
                .into_any_element();
        }

        let can_undo = self.document.can_undo() && !self.loading;
        let can_redo = self.document.can_redo() && !self.loading;
        let is_dirty = self.is_dirty();
        let icon_btn = |id: &'static str, icon_name: &'static str, enabled: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(36.))
                .rounded_md()
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .text_color(theme.foreground)
                        .hover(|s| s.bg(theme.list_hover))
                })
                .when(!enabled, |d| d.text_color(theme.muted_foreground.opacity(0.38)))
                .child(Icon::new(Material(icon_name)).size(px(20.)))
        };

        h_flex()
            .h(px(48.))
            .flex_shrink_0()
            .px_2()
            .gap_0p5()
            .items_center()
            .bg(theme.title_bar)
            .border_b_1()
            .border_color(theme.title_bar_border)
            .when(can_edit, |bar| {
                bar.child(
                    div()
                        .id("mobile-switch-mode")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(38.))
                        .rounded_md()
                        .cursor_pointer()
                        .bg(theme.accent)
                        .text_color(theme.accent_foreground)
                        .child(Icon::new(Material("check")).size(px(20.)))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_mobile_sheet(cx);
                            this.set_phone_editing(false, window, cx);
                        })),
                )
            })
            .child(icon_btn("mobile-edit-undo", "undo", can_undo).when(can_undo, |d| {
                d.on_click(cx.listener(|this, _, window, cx| {
                    this.undo(&crate::actions::Undo, window, cx);
                }))
            }))
            .child(icon_btn("mobile-edit-redo", "redo", can_redo).when(can_redo, |d| {
                d.on_click(cx.listener(|this, _, window, cx| {
                    this.redo(&crate::actions::Redo, window, cx);
                }))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_1()
                    .truncate()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .child(name),
            )
            .when(can_edit, |bar| {
                bar.child(
                    div()
                        .id("mobile-save-file")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(36.))
                        .rounded_md()
                        .cursor_pointer()
                        .text_color(if is_dirty { theme.accent } else { theme.foreground })
                        .hover(|s| s.bg(theme.list_hover))
                        .child(Icon::new(Material("save")).size(px(20.)))
                        .on_click(cx.listener(|this, _, window, cx| this.save(&Save, window, cx))),
                )
            })
            .child(icon_btn("mobile-edit-insert", "add", true).on_click(cx.listener(|this, _, window, cx| {
                this.open_mobile_sheet_menu(crate::chrome::MenuId::Insert, window, cx);
            })))
            .child(icon_btn("mobile-edit-format", "text_format", true).on_click(cx.listener(|this, _, window, cx| {
                this.open_mobile_sheet_menu(crate::chrome::MenuId::Format, window, cx);
            })))
            .child(icon_btn("mobile-edit-search", "search", true).on_click(cx.listener(|this, _, window, cx| {
                this.open_mobile_sheet_search(window, cx);
            })))
            .child(icon_btn("mobile-edit-more", "more_horiz", true).on_click(cx.listener(|this, _, window, cx| {
                this.open_mobile_sheet_root(window, cx);
            })))
            .into_any_element()
    }

    /// Overflow menu anchored beneath the top-right `⋯` button in phone viewing mode.
    pub(crate) fn render_mobile_viewer_menu(&mut self, narrow_phone: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.mobile_viewer_menu_open || self.is_phone_editing() {
            return None;
        }
        let can_export_pdf = self.has_document && self.has_enabled_menu_command("file.export.pdf");
        let can_edit = narrow_phone && !self.file_is_read_only() && self.host.read_only.is_none();
        let theme = cx.theme();
        let row = |id: &'static str, icon_name: &'static str, label: SharedString| {
            h_flex()
                .id(id)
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
                .child(Icon::new(Material(icon_name)).size(px(18.)))
                .child(label)
        };

        Some(
            div()
                .id("mobile-viewer-menu-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.mobile_viewer_menu_open = false;
                    cx.notify();
                }))
                .child(
                    v_flex()
                        .id("mobile-viewer-menu")
                        .absolute()
                        .top(px(4.))
                        .right(px(8.))
                        .w(px(210.))
                        .p_1()
                        .gap_0p5()
                        .rounded_lg()
                        .bg(theme.popover)
                        .border_1()
                        .border_color(theme.border)
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            row("mobile-menu-open", "folder_open", crate::i18n::text("start.open"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.mobile_viewer_menu_open = false;
                                    this.open_file(&Open, window, cx);
                                })),
                        )
                        .when(cfg!(any(target_os = "android", target_os = "ios")), |menu| {
                            #[cfg(any(target_os = "android", target_os = "ios"))]
                            {
                                menu.child(
                                    row("mobile-menu-card-scan", "badge", crate::i18n::text("card-scan.title"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.mobile_viewer_menu_open = false;
                                            this.open_mobile_card_scan(window, cx);
                                        })),
                                )
                            }
                            #[cfg(not(any(target_os = "android", target_os = "ios")))]
                            { menu }
                        })
                        .when(can_export_pdf, |menu| {
                            menu.child(
                                row("mobile-menu-export-pdf", "download", crate::i18n::text("file.export.pdf"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.mobile_viewer_menu_open = false;
                                        this.run_menu_command("file.export.pdf", window, cx);
                                    })),
                            )
                        })
                        .when(narrow_phone, |menu| {
                            menu.child(
                                row("mobile-menu-ai", "info", SharedString::from("AI"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.mobile_viewer_menu_open = false;
                                        if this.ai_assistant.is_some() {
                                            this.ai_assistant = None;
                                            this.sidebar_open = false;
                                            cx.notify();
                                        } else {
                                            this.open_ai_assistant_panel(window, cx);
                                        }
                                    })),
                            )
                        })
                        .child(
                            row("mobile-menu-hide-hud", "visibility_off", SharedString::from("全画面表示"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mobile_viewer_menu_open = false;
                                    this.mobile_hud_hidden = true;
                                    cx.notify();
                                })),
                        )
                        .when(self.has_document, |menu| {
                            menu.child(
                                row("mobile-menu-command-search", "search", crate::i18n::text("_shell.search-menus"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.mobile_viewer_menu_open = false;
                                        this.open_mobile_sheet_search(window, cx);
                                    })),
                            )
                            .child(
                                row("mobile-menu-all-menus", "menu", SharedString::from("すべてのメニュー…"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.mobile_viewer_menu_open = false;
                                        this.open_mobile_sheet_root(window, cx);
                                    })),
                            )
                        })
                        .when(can_edit, |menu| {
                            menu.child(
                                row("mobile-menu-edit", "edit", crate::i18n::text("menu.edit"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.mobile_viewer_menu_open = false;
                                        this.set_phone_editing(true, window, cx);
                                    })),
                            )
                        })
                        .when(self.can_sign_pdf(), |menu| {
                            menu.child(
                                row("mobile-menu-pdf-sign", "draw", crate::i18n::text("file.pdf-sign"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.mobile_viewer_menu_open = false;
                                        this.open_pdf_signing(window, cx);
                                    })),
                            )
                        })
                        .when(self.can_sign_ooxml(), |menu| {
                            menu.child(
                                row("mobile-menu-office-sign", "draw", crate::i18n::text("file.ooxml-sign"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.mobile_viewer_menu_open = false;
                                        this.open_ooxml_signing(window, cx);
                                    })),
                            )
                        }),
                )
                .into_any_element(),
        )
    }

    /// Floating bottom pill in phone viewing mode (position, fit-to-width, full-screen, and edit).
    pub(crate) fn render_mobile_viewer_pill(&self, narrow_phone: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.phone_view_only() || self.is_phone_editing() || !self.has_document {
            return None;
        }
        let theme = cx.theme();
        if self.mobile_hud_hidden {
            return Some(
                div()
                    .id("mobile-show-hud")
                    .absolute()
                    .right(px(12.))
                    .bottom(px(16.))
                    .size(px(40.))
                    .rounded_full()
                    .bg(theme.popover.opacity(0.92))
                    .border_1()
                    .border_color(theme.border)
                    .shadow_md()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(theme.popover_foreground)
                    .child(Icon::new(Material("visibility")).size(px(18.)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.mobile_hud_hidden = false;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }

        let position = self.mobile_position_label();
        let zoom_label: SharedString = format!("{:.0}%", self.current_zoom() * 100.0).into();
        let can_edit = narrow_phone && !self.file_is_read_only() && self.host.read_only.is_none();
        let slides = &self.presentation().slides;
        let current_idx = self.presentation().slide_index(self.current_slide).unwrap_or(0);
        let is_workbook = self.presentation().workbook.is_some();
        let show_page_arrows = slides.len() > 1 && !is_workbook;
        let prev_id = show_page_arrows.then(|| slides.get(current_idx.saturating_sub(1)).filter(|_| current_idx > 0).map(|s| s.id)).flatten();
        let next_id = show_page_arrows.then(|| slides.get(current_idx + 1).map(|s| s.id)).flatten();
        let cell_preview = with_format!(self, mobile_cell_preview(self));

        Some(
            v_flex()
                .absolute()
                .left_2()
                .right_2()
                .bottom(px(14.))
                .gap_2()
                .items_center()
                .when_some(cell_preview, |stack, (reference, display, formula)| {
                    stack.child(
                        v_flex()
                            .id("mobile-cell-preview")
                            .w_full()
                            .max_w(px(520.))
                            .px_3()
                            .py_2()
                            .gap_1()
                            .rounded_xl()
                            .bg(theme.popover.opacity(0.96))
                            .border_1()
                            .border_color(theme.border)
                            .shadow_md()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_start()
                                    .child(
                                        div()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(theme.accent)
                                            .text_color(theme.accent_foreground)
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(reference),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(theme.popover_foreground)
                                            .child(display),
                                    ),
                            )
                            .when_some(formula, |card, f| {
                                card.child(
                                    div()
                                        .w_full()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(f),
                                )
                            }),
                    )
                })
                .child(
                    h_flex()
                        .id("mobile-viewer-pill")
                        .h(px(42.))
                        .px_2()
                        .gap_1()
                        .items_center()
                        .rounded_full()
                        .bg(theme.popover.opacity(0.95))
                        .border_1()
                        .border_color(theme.border)
                        .shadow_lg()
                        .when(show_page_arrows, |pill| {
                            pill.child(
                                div()
                                    .id("mobile-prev-page")
                                    .size(px(32.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .when(prev_id.is_some(), |d| d.cursor_pointer().text_color(theme.popover_foreground).hover(|s| s.bg(theme.list_hover)))
                                    .when(prev_id.is_none(), |d| d.text_color(theme.muted_foreground.opacity(0.4)))
                                    .child(Icon::new(IconName::ChevronLeft).size(px(16.)))
                                    .when_some(prev_id, |d, id| {
                                        d.on_click(cx.listener(move |this, _, window, cx| {
                                            this.select_slide(id, window, cx);
                                        }))
                                    }),
                            )
                        })
                        .child(
                            h_flex()
                                .id("mobile-page-picker-trigger")
                                .h(px(34.))
                                .px_2()
                                .gap_1()
                                .items_center()
                                .rounded_full()
                                .cursor_pointer()
                                .when(self.mobile_page_picker_open, |d| d.bg(theme.list_hover))
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.popover_foreground)
                                .hover(|s| s.bg(theme.list_hover))
                                .child(position)
                                .child(Icon::new(Material("expand_more")).size(px(14.)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mobile_page_picker_open = !this.mobile_page_picker_open;
                                    this.mobile_viewer_menu_open = false;
                                    cx.notify();
                                })),
                        )
                        .when(show_page_arrows, |pill| {
                            pill.child(
                                div()
                                    .id("mobile-next-page")
                                    .size(px(32.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .when(next_id.is_some(), |d| d.cursor_pointer().text_color(theme.popover_foreground).hover(|s| s.bg(theme.list_hover)))
                                    .when(next_id.is_none(), |d| d.text_color(theme.muted_foreground.opacity(0.4)))
                                    .child(Icon::new(IconName::ChevronRight).size(px(16.)))
                                    .when_some(next_id, |d, id| {
                                        d.on_click(cx.listener(move |this, _, window, cx| {
                                            this.select_slide(id, window, cx);
                                        }))
                                    }),
                            )
                        })
                        .child(div().w(px(1.)).h(px(18.)).bg(theme.border))
                        .child(
                            h_flex()
                                .id("mobile-zoom-fit")
                                .h(px(34.))
                                .px_2()
                                .gap_1()
                                .items_center()
                                .rounded_full()
                                .cursor_pointer()
                                .text_xs()
                                .text_color(theme.popover_foreground)
                                .hover(|s| s.bg(theme.list_hover))
                                .child(Icon::new(Material("fit_screen")).size(px(16.)))
                                .child(zoom_label)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.set_zoom(None, window, cx);
                                })),
                        )
                        .when(crate::speech::capabilities().tts, |pill| {
                            let speaking = self.speech.speaking;
                            let rate_label = self.speech.rate_label();
                            pill.child(div().w(px(1.)).h(px(18.)).bg(theme.border))
                                .child(
                                    div()
                                        .id("mobile-read-aloud")
                                        .size(px(34.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_full()
                                        .cursor_pointer()
                                        .when(speaking, |d| d.bg(theme.accent).text_color(theme.accent_foreground))
                                        .when(!speaking, |d| {
                                            d.text_color(theme.popover_foreground)
                                                .hover(|s| s.bg(theme.list_hover))
                                        })
                                        .child(Icon::new(Material(if speaking { "stop" } else { "volume_up" })).size(px(17.)))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_read_aloud(window, cx);
                                        })),
                                )
                                .when(speaking, |pill| {
                                    pill.child(
                                        h_flex()
                                            .id("mobile-read-aloud-rate")
                                            .h(px(28.))
                                            .px_1p5()
                                            .items_center()
                                            .rounded_full()
                                            .cursor_pointer()
                                            .bg(theme.muted.opacity(0.65))
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.popover_foreground)
                                            .hover(|s| s.bg(theme.list_hover))
                                            .child(rate_label)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.cycle_read_aloud_rate(window, cx);
                                            })),
                                    )
                                })
                        })
                        .child(
                            div()
                                .id("mobile-hide-hud")
                                .size(px(34.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .cursor_pointer()
                                .text_color(theme.popover_foreground)
                                .hover(|s| s.bg(theme.list_hover))
                                .child(Icon::new(Material("visibility_off")).size(px(16.)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mobile_hud_hidden = true;
                                    this.mobile_viewer_menu_open = false;
                                    this.mobile_page_picker_open = false;
                                    cx.notify();
                                })),
                        )
                        .when(can_edit, |pill| {
                            pill.child(div().w(px(1.)).h(px(18.)).bg(theme.border)).child(
                                h_flex()
                                    .id("mobile-pill-edit")
                                    .h(px(34.))
                                    .px_2p5()
                                    .gap_1()
                                    .items_center()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.accent)
                                    .text_color(theme.accent_foreground)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(Icon::new(Material("edit")).size(px(14.)))
                                    .child(crate::i18n::text("menu.edit"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.mobile_viewer_menu_open = false;
                                        this.mobile_page_picker_open = false;
                                        this.set_phone_editing(true, window, cx);
                                    })),
                            )
                        }),
                )
                .into_any_element(),
        )
    }

    /// Bottom sheet listing pages, slides, or sheets for quick jumping in phone viewing mode.
    pub(crate) fn render_mobile_page_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.mobile_page_picker_open || !self.phone_view_only() || self.is_phone_editing() || !self.has_document {
            return None;
        }
        let theme = cx.theme();
        let slides = &self.presentation().slides;
        let is_workbook = self.presentation().workbook.is_some();
        let page_noun = crate::i18n::text(with_format!(self, page_noun()));
        let title: SharedString = if is_workbook {
            "シートを選択".into()
        } else {
            format!("{page_noun}を選択 ({})", slides.len()).into()
        };

        let mut rows = Vec::with_capacity(slides.len());
        for (index, slide) in slides.iter().enumerate() {
            let slide_id = slide.id;
            let active = slide_id == self.current_slide;
            let label: SharedString = match slide.name.as_deref().filter(|n| !n.is_empty()) {
                Some(name) if is_workbook => name.to_string().into(),
                Some(name) => format!("{} {} — {name}", page_noun, index + 1).into(),
                None => format!("{} {}", page_noun, index + 1).into(),
            };
            rows.push(
                h_flex()
                    .id(("mobile-page-item", index))
                    .w_full()
                    .h(px(44.))
                    .px_3()
                    .items_center()
                    .justify_between()
                    .rounded_md()
                    .cursor_pointer()
                    .when(active, |d| d.bg(theme.accent).text_color(theme.accent_foreground).font_weight(FontWeight::SEMIBOLD))
                    .when(!active, |d| d.text_color(theme.popover_foreground).hover(|s| s.bg(theme.list_hover)))
                    .text_sm()
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.mobile_page_picker_open = false;
                        this.select_slide(slide_id, window, cx);
                    })),
            );
        }

        Some(
            div()
                .id("mobile-page-picker-backdrop")
                .absolute()
                .inset_0()
                .bg(gpui_kit::black().opacity(0.28))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.mobile_page_picker_open = false;
                    cx.notify();
                }))
                .child(
                    v_flex()
                        .id("mobile-page-picker-sheet")
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .max_h(px(340.))
                        .rounded_t_xl()
                        .bg(theme.popover)
                        .border_t_1()
                        .border_color(theme.border)
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            h_flex()
                                .h(px(44.))
                                .px_3()
                                .items_center()
                                .justify_between()
                                .border_b_1()
                                .border_color(theme.border)
                                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme.popover_foreground).child(title))
                                .child(
                                    div()
                                        .id("mobile-page-picker-close")
                                        .size(px(36.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .text_color(theme.muted_foreground)
                                        .child(Icon::new(Material("close")).size(px(18.)))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.mobile_page_picker_open = false;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            v_flex()
                                .id("mobile-page-picker-list")
                                .flex_1()
                                .min_h_0()
                                .p_2()
                                .gap_0p5()
                                .overflow_y_scrollbar()
                                .children(rows),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Detects a double-tap on the document in phone viewing mode and toggles fit-to-width vs. 1.75x zoom.
    pub(crate) fn on_mobile_viewer_mouse_down(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.phone_view_only()
            || !self.is_touch_device()
            || !self.has_document
            || self.dialog_is_modal()
            || self.mobile_viewer_menu_open
            || self.mobile_page_picker_open
            || self.mobile_sheet.is_some()
            || self.open_menu.is_some()
            || self.toolbar_search_open.is_some()
            || !self.workspace_bounds.is_some_and(|b| b.contains(&position))
        {
            self.mobile_last_tap = None;
            return false;
        }
        let now = crate::clock::Instant::now();
        let is_double = self.mobile_last_tap.is_some_and(|(at, last)| is_double_tap(at.elapsed(), last, position));
        if is_double {
            self.mobile_last_tap = None;
            self.toggle_mobile_double_tap_zoom(position, window, cx);
            true
        } else {
            self.mobile_last_tap = Some((now, position));
            false
        }
    }

    fn toggle_mobile_double_tap_zoom(&mut self, anchor: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if should_reset_zoom_on_double_tap(self.zoom, self.current_zoom()) {
            self.set_zoom(None, window, cx);
        } else {
            self.set_zoom_at(Some(1.75), Some(anchor), window, cx);
        }
    }
}

const DOUBLE_TAP_INTERVAL: std::time::Duration = std::time::Duration::from_millis(400);
const DOUBLE_TAP_SLOP: f32 = 24.0;

fn is_double_tap(elapsed: std::time::Duration, last: Point<Pixels>, current: Point<Pixels>) -> bool {
    is_double_tap_xy(elapsed, f32::from(last.x), f32::from(last.y), f32::from(current.x), f32::from(current.y))
}

fn is_double_tap_xy(elapsed: std::time::Duration, last_x: f32, last_y: f32, cur_x: f32, cur_y: f32) -> bool {
    let dx = cur_x - last_x;
    let dy = cur_y - last_y;
    elapsed <= DOUBLE_TAP_INTERVAL && (dx * dx + dy * dy).sqrt() <= DOUBLE_TAP_SLOP
}

fn should_reset_zoom_on_double_tap(explicit_zoom: Option<f32>, current_zoom: f32) -> bool {
    explicit_zoom.is_some() && current_zoom > 1.25
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    #[test]
    fn mobile_viewer_scroll_and_double_tap_rules() {
        let should_drag = |is_touch: bool, phone_view_only: bool, modal: bool, in_bounds: bool, in_popup: bool| {
            is_touch && !phone_view_only && !modal && in_bounds && !in_popup
        };
        assert!(should_drag(true, false, false, true, false), "editing mode claims one-finger page drag");
        assert!(!should_drag(true, true, false, true, false), "viewing mode leaves one-finger drag to scroll");
        assert!(!should_drag(false, false, false, true, false), "non-touch device never claims touch drag");

        assert!(super::is_double_tap_xy(Duration::from_millis(250), 100., 200., 110., 205.));
        assert!(!super::is_double_tap_xy(Duration::from_millis(500), 100., 200., 100., 200.), "too slow");
        assert!(!super::is_double_tap_xy(Duration::from_millis(200), 100., 200., 140., 200.), "too far");

        assert!(!super::should_reset_zoom_on_double_tap(None, 0.8), "fit mode zooms in");
        assert!(!super::should_reset_zoom_on_double_tap(Some(1.0), 1.0), "100% zooms in");
        assert!(super::should_reset_zoom_on_double_tap(Some(1.75), 1.75), "zoomed resets to fit");
    }
}


