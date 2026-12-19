// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use gpui_kit::{
    Action, AnyWindowHandle, App, Context, Global, Menu, MenuItem, SharedString, WeakEntity, Window,
};

use crate::chrome::{Handler, MenuEntry, MenuId, menu_item_display_label};
use crate::editor::BaseEditor;
use crate::menu_bar::BarMenu;

#[derive(Clone, PartialEq, Action)]
#[action(namespace = ibis_office, no_json)]
struct RunMenuCommand {
    generation: u64,
    index: usize,
}

#[derive(Clone, PartialEq)]
enum Item {
    Command {
        id: &'static str,
        label: SharedString,
        icon: Option<&'static str>,
        checked: bool,
        enabled: bool,
        index: usize,
    },
    Separator,
    Submenu {
        label: SharedString,
        icon: Option<&'static str>,
        items: Vec<Item>,
    },
}

impl Item {
    fn native(self, generation: u64) -> MenuItem {
        match self {
            Self::Command {
                id,
                label,
                checked,
                enabled,
                index,
                ..
            } => {
                use crate::actions::{CloseFile, MinimizeWindow, Open, Print, ReadIdentityCard, Save, SaveAs};
                // Retain the native actions and shortcuts for these commands.
                let item = match id {
                    "file.open" => MenuItem::action(label, Open),
                    "card-scan.title" => MenuItem::action(label, ReadIdentityCard),
                    "file.save" => MenuItem::action(label, Save),
                    "file.save-as" => MenuItem::action(label, SaveAs),
                    "file.print" => MenuItem::action(label, Print),
                    "file.close" => MenuItem::action(label, CloseFile),
                    "window.minimize" => MenuItem::action(label, MinimizeWindow),
                    _ => MenuItem::action(label, RunMenuCommand { generation, index }),
                };
                item.checked(checked).disabled(!enabled)
            }
            Self::Separator => MenuItem::separator(),
            Self::Submenu { label, items, .. } => MenuItem::submenu(native_menu(label, items, generation)),
        }
    }
}

fn native_menu(label: SharedString, items: Vec<Item>, generation: u64) -> Menu {
    Menu::new(label).items(items.into_iter().map(|item| item.native(generation)))
}

struct ActiveMenu {
    window: AnyWindowHandle,
    editor: WeakEntity<BaseEditor>,
    entries: Vec<(BarMenu, SharedString, Vec<Item>)>,
    handlers: Vec<Option<Handler>>,
    generation: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct SyncSig {
    window: AnyWindowHandle,
    show_menu_bar: bool,
    blocked: bool,
    contexts: Vec<crate::menu_context::ContextMenu>,
}

#[derive(Default)]
struct State {
    active: Option<ActiveMenu>,
    start_window: Option<AnyWindowHandle>,
    generation: u64,
    refresh: bool,
    last_sync: Option<std::time::Instant>,
    last_sig: Option<SyncSig>,
}

impl Global for State {}

fn install(cx: &mut App) {
    if cx.try_global::<State>().is_some() {
        return;
    }
    cx.set_global(State::default());
    cx.on_action(run_command);
}

fn run_command(action: &RunMenuCommand, cx: &mut App) {
    let action = action.clone();
    cx.defer(move |cx| dispatch_menu_command(&action, cx));
}

fn dispatch_menu_command(action: &RunMenuCommand, cx: &mut App) {
    let Some(active) = cx.global::<State>().active.as_ref() else {
        return;
    };
    if active.generation != action.generation || cx.active_window() != Some(active.window) {
        return;
    }
    let Some(Some(handler)) = active.handlers.get(action.index).cloned() else {
        return;
    };
    let editor = active.editor.clone();
    let _ = active.window.update(cx, |_, window, cx| {
        let _ = editor.update(cx, |editor, cx| {
            if !document_commands_blocked(editor) {
                editor.ruler_settings_open = false;
                crate::chrome::dispatch(&handler, editor, window, cx);
            }
        });
    });
}

fn document_commands_blocked(editor: &BaseEditor) -> bool {
    editor.dialog_is_modal()
        || editor.interaction_layer().is_confirmation()
        || editor.show_running()
}

/// A language or recents change can arrive while the editor is borrowed.
pub(crate) fn refresh(cx: &mut App) -> bool {
    install(cx);
    let Some(window) = cx.active_window() else {
        return false;
    };
    cx.global_mut::<State>().refresh = true;
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, _| window.refresh());
    });
    true
}

pub fn sync(editor: &BaseEditor, window: &Window, cx: &mut Context<BaseEditor>) {
    let handle = window.window_handle();
    if cx.active_window() != Some(handle) {
        return;
    }
    install(cx);
    if !editor.has_document {
        let state = cx.global_mut::<State>();
        if state.active.take().is_some() || state.start_window != Some(handle) || state.refresh {
            state.start_window = Some(handle);
            state.refresh = false;
            cx.set_menus(crate::app::start_app_menus());
        }
        return;
    }

    let blocked = document_commands_blocked(editor);
    let sig = SyncSig {
        window: handle,
        show_menu_bar: editor.show_menu_bar,
        blocked,
        contexts: editor.bar_contexts.clone(),
    };
    {
        let state = cx.global::<State>();
        if !state.refresh
            && state.active.as_ref().is_some_and(|a| a.window == handle)
            && state.last_sig.as_ref() == Some(&sig)
            && state.last_sync.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(200))
        {
            return;
        }
    }

    let mut projection = Projection {
        handlers: Vec::new(),
        blocked,
        recent_colors: &editor.recent_colors,
    };
    let entries: Vec<_> = editor
        .bar_items()
        .into_iter()
        .map(|(id, entries)| {
            let mut items = Vec::new();
            if id == BarMenu::Static(MenuId::Window) && !projection.blocked {
                let minimize = crate::chrome::MenuItem::tr("window.minimize")
                    .icon("remove")
                    .on(|_, window, _| window.minimize_window());
                items.push(projection.command(minimize));
                items.push(Item::Separator);
            }
            items.extend(projection.entries(entries));
            if id == BarMenu::Static(MenuId::File) {
                let index = items.iter().position(|item| matches!(item, Item::Command { id: "file.open", .. }));
                if let Some(index) = index {
                    let scan = crate::chrome::MenuItem::tr("card-scan.title")
                        .on(|editor, window, cx| editor.open_card_scan(window, cx));
                    items.insert(index + 1, projection.command(scan));
                }
            }
            if id == BarMenu::Static(MenuId::View) {
                let toggle = crate::chrome::MenuItem::tr("shell.menu.window-bar")
                    .checked(editor.show_menu_bar)
                    .on(|editor, _, cx| {
                        editor.close_menu(cx);
                        editor.show_menu_bar = !editor.show_menu_bar;
                        if editor.show_menu_bar {
                            editor.chrome_compact = false;
                        }
                        cx.notify();
                    });
                items.push(Item::Separator);
                items.push(projection.command(toggle));
            }
            (id, id.label(), items)
        })
        .collect();

    // Check presentation separately from handlers. Selection changes can replace a handler
    // while leaving its label and checked/disabled state unchanged.
    let weak = cx.weak_entity();
    let state = cx.global_mut::<State>();
    state.last_sync = Some(std::time::Instant::now());
    state.last_sig = Some(sig);
    if let Some(active) = &mut state.active {
        if !state.refresh && active.window == handle && active.entries == entries {
            active.handlers = projection.handlers;
            return;
        }
    }
    state.refresh = false;
    state.generation += 1;
    let generation = state.generation;
    let mut menus = vec![crate::app::application_menu()];
    menus.extend(entries.iter().map(|(_, label, items)| {
        native_menu(label.clone(), items.clone(), generation)
    }));
    state.active = Some(ActiveMenu {
        window: handle,
        editor: weak,
        entries,
        handlers: projection.handlers,
        generation,
    });
    cx.set_menus(menus);
    if let Some(active) = &cx.global::<State>().active {
        apply_menu_images(&active.entries);
    }
}

// AppKit owns keyboard selection, enabled state and dispatch for these image-bearing rows.
fn apply_menu_images(entries: &[(BarMenu, SharedString, Vec<Item>)]) {
    use objc::{class, msg_send, runtime::Object, sel, sel_impl};
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        if app.is_null() {
            return;
        }
        let bar: *mut Object = msg_send![app, mainMenu];
        if bar.is_null() {
            return;
        }
        let bar_count: isize = msg_send![bar, numberOfItems];
        for (index, (_, _, items)) in entries.iter().enumerate() {
            let slot = (index + 1) as isize;
            if slot >= bar_count {
                break;
            }
            let item: *mut Object = msg_send![bar, itemAtIndex: slot];
            if item.is_null() {
                continue;
            }
            let menu: *mut Object = msg_send![item, submenu];
            apply_item_images(menu, items);
        }
    }
}

fn apply_item_images(menu: *mut objc::runtime::Object, items: &[Item]) {
    use objc::{msg_send, runtime::Object, sel, sel_impl};
    if menu.is_null() {
        return;
    }
    unsafe {
        let count: isize = msg_send![menu, numberOfItems];
        for (index, item) in items.iter().take(count.max(0) as usize).enumerate() {
            let native: *mut Object = msg_send![menu, itemAtIndex: index as isize];
            if native.is_null() {
                continue;
            }
            match item {
                Item::Submenu { icon, items: children, .. } => {
                    if let Some(icon) = icon {
                        set_item_image(native, icon);
                    }
                    let submenu: *mut Object = msg_send![native, submenu];
                    apply_item_images(submenu, children);
                }
                Item::Command { icon: Some(icon), .. } => set_item_image(native, icon),
                _ => {}
            }
        }
    }
}

fn set_item_image(item: *mut objc::runtime::Object, icon: &'static str) {
    use objc::{class, msg_send, rc::StrongPtr, runtime::{BOOL, Object, YES}, sel, sel_impl};
    use std::{cell::RefCell, collections::HashMap};

    thread_local! {
        // The menu is rebuilt when the focused window or command state changes.
        static IMAGES: RefCell<HashMap<&'static str, Option<StrongPtr>>> = RefCell::new(HashMap::new());
    }

    if icon.is_empty() || item.is_null() {
        return;
    }
    let image = IMAGES.with(|images| {
        let mut images = images.borrow_mut();
        images.entry(icon).or_insert_with(|| {
            let svg = crate::icons::icon_svg_bytes(icon)?;
            unsafe {
                let data: *mut Object = msg_send![class!(NSData), dataWithBytes: svg.as_ptr() length: svg.len()];
                if data.is_null() {
                    return None;
                }
                let image: *mut Object = msg_send![class!(NSImage), alloc];
                if image.is_null() {
                    return None;
                }
                let image: *mut Object = msg_send![image, initWithData: data];
                if image.is_null() {
                    return None;
                }
                let _: () = msg_send![image, setTemplate: YES];
                Some(StrongPtr::new(image))
            }
        }).as_ref().map(|image| **image)
    });
    if let Some(image) = image {
        unsafe {
            let _: () = msg_send![item, setImage: image];
            let supports_visibility: BOOL =
                msg_send![item, respondsToSelector: sel!(setPreferredImageVisibility:)];
            if supports_visibility == YES {
                // NSMenuItemImageVisibilityVisible on macOS 27 and later.
                let _: () = msg_send![item, setPreferredImageVisibility: 1isize];
            }
        }
    }
}

struct Projection<'a> {
    handlers: Vec<Option<Handler>>,
    blocked: bool,
    recent_colors: &'a [ibis_doc_model::Rgb],
}

impl Projection<'_> {
    fn command(&mut self, item: crate::chrome::MenuItem) -> Item {
        let index = self.handlers.len();
        let enabled = !self.blocked && item.enabled();
        let label = menu_item_display_label(&item);
        self.handlers.push(item.handler.filter(|_| enabled));
        Item::Command {
            id: item.id,
            label,
            icon: item.format_mark.map(|(_, icon)| icon).or(item.icon),
            checked: item.checked,
            enabled,
            index,
        }
    }

    fn entries(&mut self, entries: Vec<MenuEntry>) -> Vec<Item> {
        let mut items = Vec::new();
        for entry in entries {
            match entry {
                MenuEntry::Item(item) => items.push(self.command(item)),
                MenuEntry::Separator => items.push(Item::Separator),
                MenuEntry::Submenu(sub) => {
                    items.push(Item::Submenu {
                        label: crate::i18n::text(&sub.label),
                        icon: sub.icon,
                        items: self.entries(sub.items),
                    });
                }
                MenuEntry::Tiles(tiles) => {
                    items.extend(tiles.into_iter().map(|item| self.command(item)))
                }
                MenuEntry::Palette(palette) => self.palette(palette, &mut items),
            }
        }
        items
    }

    fn palette(&mut self, palette: crate::color_palette::Palette, items: &mut Vec<Item>) {
        use crate::color_palette::Swatch;
        use crate::i18n::text;

        items.extend(palette.none.into_iter().map(|item| self.command(item)));
        let current = palette
            .current
            .or_else(|| {
                palette
                    .theme
                    .iter()
                    .flatten()
                    .chain(&palette.standard)
                    .find(|swatch| swatch.item.checked)
                    .map(|swatch| swatch.rgb)
            })
            .unwrap_or(ibis_doc_model::Rgb(0));

        for (label, swatches) in [
            (
                "color.palette.theme",
                palette.theme.into_iter().flatten().collect(),
            ),
            ("color.palette.standard", palette.standard),
            (
                "color.palette.recent",
                palette
                    .pick
                    .as_ref()
                    .map(|pick| {
                        self.recent_colors
                            .iter()
                            .map(|&rgb| {
                                Swatch::new(rgb, format!("#{:06X}", rgb.0), rgb == current, pick)
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            ),
        ] {
            if !swatches.is_empty() {
                let colors = swatches
                    .into_iter()
                    .map(|swatch| {
                        let mut item = swatch.item;
                        if let Some(handler) = item.handler.take() {
                            let rgb = swatch.rgb;
                            item = item.on(move |editor, window, cx| {
                                editor.note_recent_color(rgb);
                                handler(editor, window, cx);
                            });
                        }
                        self.command(item)
                    })
                    .collect();
                items.push(Item::Submenu { label: text(label), icon: None, items: colors });
            }
        }
        let more = palette
            .pick
            .map(|pick| {
                crate::chrome::MenuItem::tr("color.palette.more").on(move |editor, window, cx| {
                    editor.open_color_picker_dialog(current, pick.clone(), window, cx);
                })
            })
            .or(palette.more);
        if let Some(more) = more {
            items.push(Item::Separator);
            items.push(self.command(more));
        }
    }
}
