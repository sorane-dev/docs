// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

use crate::{
    chrome::{SidebarPanel, action_button, text_field},
    editor::BaseEditor,
    format::with_format,
    i18n::text,
};
use gpui_kit::component::{
    input::{InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::{ops::Range, sync::Arc};

const MAX_REVIEW_BYTES: u64 = 1_048_576;

struct Candidate {
    id: String,
    label: String,
    source: char,
    base: char,
    selector: char,
}

impl Candidate {
    fn parse(row: &Value) -> Option<Self> {
        if row["status"].as_str() == Some("hold") {
            return None;
        }
        let scalar = |value: &Value| char::from_u32(value.as_u64()?.try_into().ok()?);
        let [base, selector] = row["codepoints"].as_array()?.as_slice() else {
            return None;
        };
        let base = scalar(base)?;
        let selector = scalar(selector)?;
        let candidate = Self::new(row["id"].as_str()?, scalar(&row["source"])?, base, selector)?;
        (row["after"].as_str()? == candidate.label).then_some(candidate)
    }

    fn new(id: &str, source: char, base: char, selector: char) -> Option<Self> {
        if !matches!(base as u32, 0x3400..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af)
            || !matches!(selector as u32, 0xe0100..=0xe01ef)
        {
            return None;
        }
        Some(Self {
            id: id.to_owned(),
            source,
            base,
            selector,
            label: format!("u{:04x}-u{:x}", base as u32, selector as u32),
        })
    }

    fn parse_index(entry: &Value) -> Option<Self> {
        let [id, source, base, selector] = entry.as_array()?.as_slice() else {
            return None;
        };
        let scalar = |value: &Value| char::from_u32(value.as_u64()?.try_into().ok()?);
        Self::new(
            id.as_str()?,
            scalar(source)?,
            scalar(base)?,
            scalar(selector)?,
        )
    }

    fn matches(&self, query: &str) -> bool {
        let code = u32::from_str_radix(
            query
                .strip_prefix("U+")
                .or_else(|| query.strip_prefix("u+"))
                .unwrap_or(""),
            16,
        )
        .ok();
        let mut chars = query.chars();
        let first = chars.next();
        let second = chars.next();
        query.is_empty()
            || self.id.eq_ignore_ascii_case(query)
            || self.label.eq_ignore_ascii_case(query)
            || code.is_some_and(|value| value == self.base as u32 || value == self.source as u32)
            || match (first, second) {
                (Some(c), None) => c == self.base || c == self.source,
                (Some(base), Some(selector)) => {
                    base == self.base && selector == self.selector && chars.next().is_none()
                }
                _ => false,
            }
    }

    fn sequence(&self) -> String {
        [self.base, self.selector].into_iter().collect()
    }
}

fn read_review(path: impl AsRef<std::path::Path>) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;
    let path = path.as_ref();
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() > MAX_REVIEW_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Invalid candidate file",
        ));
    }
    let mut data = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_REVIEW_BYTES + 1)
        .read_to_end(&mut data)?;
    Ok(data)
}

fn parse_candidates(data: &[u8]) -> Option<Vec<Candidate>> {
    if data.len() as u64 > MAX_REVIEW_BYTES {
        return None;
    }
    let review: Value = serde_json::from_slice(data).ok()?;
    match review["version"].as_u64()? {
        1 => Some(
            review["rows"]
                .as_array()?
                .iter()
                .filter_map(Candidate::parse)
                .collect(),
        ),
        2 if review["kind"].as_str()? == "gjs-variant-input" => Some(
            review["entries"]
                .as_array()?
                .iter()
                .filter_map(Candidate::parse_index)
                .collect(),
        ),
        _ => None,
    }
}

pub struct Face {
    pub family: SharedString,
    data: Arc<Vec<u8>>,
    index: u32,
}
pub const GJ_FAMILIES: &[&str] = &[
    "Bunsen Mincho GJ Face",
    "文選明朝 GJ面", // i18n-ok（フォントのファミリー名）
    "Bunsen Mincho Screen GJ Face",
    "文選明朝 画面版 GJ面", // i18n-ok（フォントのファミリー名）
    "Bunsen KAGE Mincho GJ Face",
    "文選KAGE明朝 GJ面", // i18n-ok（フォントのファミリー名）
    "Bunsen Gothic GJ Face",
    "文選ゴシック GJ面", // i18n-ok（フォントのファミリー名）
    "Bunsen KAGE Gothic GJ Face",
    "文選KAGEゴシック GJ面", // i18n-ok（フォントのファミリー名）
    "Add Character_GJMincho",
    "追加文字行政事務標準明朝", // i18n-ok（フォントのファミリー名）
];
pub const MJ_FAMILIES: &[&str] = &[
    "Bunsen Mincho",
    "文選明朝", // i18n-ok（フォントのファミリー名）
    "Bunsen Mincho Screen",
    "文選明朝 画面版", // i18n-ok（フォントのファミリー名）
    "Bunsen KAGE Mincho",
    "文選KAGE明朝", // i18n-ok（フォントのファミリー名）
    "Bunsen Gothic",
    "文選ゴシック", // i18n-ok（フォントのファミリー名）
    "Bunsen KAGE Gothic",
    "文選KAGEゴシック", // i18n-ok（フォントのファミリー名）
    "IPAmjMincho",
    "IPAmj明朝", // i18n-ok（フォントのファミリー名）
    "IPAmj Mincho",
];

impl Face {
    /// Discover a matched `(MJ, GJ)` composite pair (e.g. Bunsen Mincho + Bunsen Mincho GJ Face,
    /// Bunsen Gothic + Bunsen Gothic GJ Face, or IPAmjMincho + Add Character_GJMincho) before
    /// falling back to independent MJ / GJ lookup.
    pub fn find_administrative_pair(ts: &TextSystem) -> (Option<Self>, Option<Self>) {
        for spec in crate::render::composite_fonts::COMPOSITE_FAMILIES {
            let Some(mj) = Self::find(ts, spec.primary) else {
                continue;
            };
            let gj = spec.companions.first().and_then(|group| Self::find(ts, group));
            if gj.is_some() {
                return (Some(mj), gj);
            }
        }
        (Self::find(ts, MJ_FAMILIES), Self::find(ts, GJ_FAMILIES))
    }

    pub fn find(ts: &TextSystem, candidates: &[&str]) -> Option<Self> {
        for name in candidates {
            let family: SharedString = (*name).into();
            let id = ts.resolve_font(&font(family.clone()));
            let Some((data, index)) = ts.font_data(id) else {
                continue;
            };
            // `resolve_font` may silently return a different fallback when the
            // named family cannot load. Never treat that as the target font.
            let Some(font) = skrifa::Font::new(
                skrifa::font::Blob::Shared(data.clone()),
                index,
            ) else {
                continue;
            };
            let names = font.names();
            let has_name = [skrifa::raw::types::NameId::FAMILY_NAME, skrifa::raw::types::NameId::TYPOGRAPHIC_FAMILY_NAME]
                .into_iter()
                .filter_map(|id| names.get(id))
                .flat_map(|entry| entry.iter())
                .any(|loc| loc.name().chars().collect::<String>() == *name);
            if !has_name {
                continue;
            }
            return Some(Face {
                family,
                data,
                index,
            });
        }
        None
    }
    pub fn has_ivs(&self, base: char, selector: char) -> bool {
        skrifa::Font::new(skrifa::font::Blob::Shared(self.data.clone()), self.index)
            .and_then(|font| font.charmap().map_unicode_variant(base, selector))
            .is_some()
    }

    pub fn has(&self, c: char) -> bool {
        skrifa::Font::new(skrifa::font::Blob::Shared(self.data.clone()), self.index)
            .and_then(|font| font.charmap().map_unicode(c))
            .is_some()
    }
}
pub fn is_one_character(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(base) = chars.next() else {
        return false;
    };
    let is_selector = |c: char| matches!(c as u32, 0xfe00..=0xfe0f | 0xe0100..=0xe01ef);
    !base.is_control()
        && !is_selector(base)
        && chars.next().is_none_or(is_selector)
        && chars.next().is_none()
}

pub struct VariantInputPanel {
    query: Entity<InputState>,
    searched: String,
    candidates: Option<Vec<Candidate>>,
    pub file_name: Option<String>,
    file_error: bool,
    mj: Option<Face>,
    gj: Option<Face>,
    actions: VariantInputActions,
    _subscription: Subscription,
}

pub struct VariantInputActions {
    pub selected: fn(&mut BaseEditor, &mut Window, &mut Context<BaseEditor>) -> Option<String>,
    pub insert: fn(&mut BaseEditor, &str, bool, &mut Window, &mut Context<BaseEditor>),
}

impl BaseEditor {
    pub fn show_variant_input(
        &mut self,
        word: String,
        actions: VariantInputActions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(text("variant-input.query"));
            input.set_value(&word, window, cx);
            input
        });
        let subscription =
            cx.subscribe_in(&query, window, |this, state, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let value = state.read(cx).value().trim().to_string();
                    if let Some(panel) = this.variant_input.as_mut() {
                        panel.searched = value;
                    }
                    cx.notify();
                }
            });
        let (mj, gj) = Face::find_administrative_pair(cx.text_system());
        self.variant_input = Some(VariantInputPanel {
            query,
            searched: word,
            candidates: std::env::var_os("IBIS_GJS_MAPPING_REVIEW")
                .and_then(|path| read_review(path).ok())
                .and_then(|data| parse_candidates(&data)),
            file_name: None,
            file_error: false,
            mj,
            gj,
            actions,
            _subscription: subscription,
        });
        self.sidebar_open = true;
        cx.notify();
    }

    pub fn pick_variant_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.variant_input.as_ref().map(|p| p.query.clone()) else {
            return;
        };
        #[cfg(not(target_family = "wasm"))]
        let picked = ibis_office_base::scenario_prompt::prompt_for_paths(cx, PathPromptOptions {
            files: true,
            directories: false,
            filters: crate::open_filters::extensions_filters("file.open-filter.subset.json", &[ibis_formats::document_types::EXT_JSON]),
            multiple: false,
            prompt: Some(text("variant-input.open")),
        });
        cx.spawn_in(window, async move |this, cx| {
            #[cfg(not(target_family = "wasm"))]
            let (name, data) = {
                let Ok(Ok(Some(paths))) = picked.await else {
                    return;
                };
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let data = cx
                    .background_executor()
                    .spawn(async move { read_review(path).ok() })
                    .await;
                (name, data)
            };
            #[cfg(target_family = "wasm")]
            let (name, data) = {
                let Ok(Some((name, data))) = crate::web::pick_file().await else {
                    return;
                };
                (name, Some(data))
            };
            this.update(cx, |this, cx| {
                if let Some(panel) = this.variant_input.as_mut().filter(|p| p.query == query) {
                    panel.file_error = true;
                    if let Some(candidates) = data.as_deref().and_then(parse_candidates) {
                        panel.candidates = Some(candidates);
                        panel.file_name = Some(name);
                        panel.file_error = false;
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn variant_input_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<SidebarPanel> {
        let actions = &self.variant_input.as_ref()?.actions;
        let (selected, insert) = (actions.selected, actions.insert);
        let can_replace = selected(self, window, cx).is_some();
        let panel = self.variant_input.as_ref()?;
        let mut body = v_flex()
            .gap_2()
            .px(px(18.))
            .py(px(8.))
            .child(
                action_button("variant-input-open")
                    .label(text("variant-input.open"))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.pick_variant_review(window, cx)),
                    ),
            )
            .child(text_field(&panel.query).full_width())
            .when(can_replace, |body| {
                body.child(
                    action_button("variant-input-selection")
                        .label(text("variant-input.selection"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let Some(value) = selected(this, window, cx) else {
                                return;
                            };
                            if let Some(panel) = this.variant_input.as_mut() {
                                panel.searched = value.clone();
                                panel
                                    .query
                                    .update(cx, |query, cx| query.set_value(&value, window, cx));
                            }
                            cx.notify();
                        })),
                )
            })
            .child(div().text_sm().child(text("variant-input.search-hint")));
        if let Some(name) = &panel.file_name {
            body = body.child(div().text_sm().child(name.clone()));
        }
        if panel.file_error {
            body = body.child(div().text_sm().child(text("variant-input.file-error")));
        }
        let message = if let Some(candidates) = &panel.candidates {
            let mut matches = candidates
                .iter()
                .filter(|candidate| candidate.matches(&panel.searched))
                .peekable();
            if matches.peek().is_some() {
                for (index, candidate) in matches.by_ref().take(50).enumerate() {
                    let sequence = candidate.sequence();
                    let label = format!("{} · {}", candidate.id, candidate.label);
                    let codepoints = format!(
                        "U+{:04X} U+{:05X}",
                        candidate.base as u32, candidate.selector as u32,
                    );
                    let face = [&panel.mj, &panel.gj]
                        .into_iter()
                        .flatten()
                        .find(|face| face.has_ivs(candidate.base, candidate.selector));
                    let mut preview = v_flex().gap_1();
                    if let Some(face) = face {
                        preview = preview
                            .child(
                                div()
                                    .text_size(px(48.))
                                    .font_family(face.family.clone())
                                    .child(sequence.clone()),
                            )
                            .child(div().text_sm().child(face.family.clone()));
                    } else {
                        preview = preview
                            .child(div().text_sm().child(text("variant-input.ivs-unavailable")));
                    }
                    if let Some(gj) = panel.gj.as_ref().filter(|gj| gj.has(candidate.source)) {
                        preview = preview
                            .child(div().text_sm().child(text("variant-input.gj-reference")))
                            .child(
                                div()
                                    .text_size(px(48.))
                                    .font_family(gj.family.clone())
                                    .child(candidate.source.to_string()),
                            );
                    }
                    let replacement = sequence.clone();
                    body = body.child(
                        v_flex()
                            .gap_1()
                            .child(preview)
                            .child(div().text_sm().child(label))
                            .child(div().text_sm().child(codepoints))
                            .child(
                                action_button(SharedString::from(format!("variant-input-{index}")))
                                    .label(text("variant-input.insert"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        insert(this, &sequence, false, window, cx);
                                    })),
                            )
                            .when(can_replace, |entry| {
                                entry.child(
                                    action_button(SharedString::from(format!(
                                        "variant-replace-{index}"
                                    )))
                                    .label(text("variant-input.replace"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        insert(this, &replacement, true, window, cx);
                                    })),
                                )
                            }),
                    );
                }
                matches.next().map(|_| "variant-input.limit")
            } else {
                Some("variant-input.empty")
            }
        } else {
            Some("variant-input.unavailable")
        };
        if let Some(key) = message {
            body = body.child(div().text_sm().child(text(key)));
        }
        Some(SidebarPanel {
            title: text("sidebar.variant-input").into(),
            body: body.into_any_element(),
        })
    }
}

fn text_selection(
    editor: &mut BaseEditor,
    window: &mut Window,
    cx: &mut Context<BaseEditor>,
) -> Option<(Range<usize>, String)> {
    let selection = with_format!(editor, selected_text_range(editor, true, window, cx))?;
    if selection.range.is_empty() || selection.range.len() > 4 {
        return None;
    }
    let mut adjusted = None;
    let range = selection.range;
    let word = with_format!(
        editor,
        text_for_range(editor, range.clone(), &mut adjusted, window, cx)
    )?;
    (adjusted.as_ref().is_none_or(|actual| *actual == range) && is_one_character(&word))
        .then_some((range, word))
}

fn selected_text(
    editor: &mut BaseEditor,
    window: &mut Window,
    cx: &mut Context<BaseEditor>,
) -> Option<String> {
    text_selection(editor, window, cx).map(|(_, value)| value)
}

fn insert_text(
    editor: &mut BaseEditor,
    value: &str,
    replace: bool,
    window: &mut Window,
    cx: &mut Context<BaseEditor>,
) {
    if editor.is_read_only()
        || with_format!(editor, marked_text_range(editor, window, cx)).is_some()
    {
        return;
    }
    let range = if replace {
        let Some((range, _)) = text_selection(editor, window, cx) else {
            return;
        };
        range
    } else {
        let Some(selection) = with_format!(editor, selected_text_range(editor, true, window, cx))
        else {
            return;
        };
        let caret = if selection.reversed {
            selection.range.start
        } else {
            selection.range.end
        };
        caret..caret
    };
    // A pane action must undo independently of the text already typed in a new box.
    let had_text = editor.edited_text().is_some_and(|text| !text.is_empty());
    if let Some(edit) = editor.text_editing_mut() {
        edit.typing = false;
        if had_text {
            edit.is_new = false;
        }
    }
    with_format!(
        editor,
        replace_text_in_range(editor, Some(range), value, window, cx)
    );
    if let Some(edit) = editor.text_editing_mut() {
        edit.typing = false;
    }
    editor.focus_handle.focus(window, cx);
}

/// Insert `value` at the active editor caret, optionally replacing `replace_before_chars`
/// UTF-16 code units immediately before the caret (e.g. `2` for `[[`).
pub fn insert_text_at_caret(
    editor: &mut BaseEditor,
    value: &str,
    replace_before_chars: usize,
    window: &mut Window,
    cx: &mut Context<BaseEditor>,
) -> bool {
    if editor.is_read_only()
        || with_format!(editor, marked_text_range(editor, window, cx)).is_some()
    {
        return false;
    }
    let Some(selection) = with_format!(editor, selected_text_range(editor, true, window, cx))
    else {
        return false;
    };
    let caret = if selection.reversed {
        selection.range.start
    } else {
        selection.range.end
    };
    let start = caret.saturating_sub(replace_before_chars);
    let range = start..caret;
    let had_text = editor.edited_text().is_some_and(|text| !text.is_empty());
    if let Some(edit) = editor.text_editing_mut() {
        edit.typing = false;
        if had_text {
            edit.is_new = false;
        }
    }
    with_format!(
        editor,
        replace_text_in_range(editor, Some(range), value, window, cx)
    );
    if let Some(edit) = editor.text_editing_mut() {
        edit.typing = false;
    }
    editor.focus_handle.focus(window, cx);
    true
}

pub fn open_text_variant_input(
    editor: &mut BaseEditor,
    _: &'static str,
    window: &mut Window,
    cx: &mut Context<BaseEditor>,
) {
    let word = selected_text(editor, window, cx).unwrap_or_default();
    with_format!(
        editor,
        panel_opening(editor, crate::shape_state::ShapePanel::Symbols)
    );
    editor.show_variant_input(
        word,
        VariantInputActions {
            selected: selected_text,
            insert: insert_text,
        },
        window,
        cx,
    );
}
