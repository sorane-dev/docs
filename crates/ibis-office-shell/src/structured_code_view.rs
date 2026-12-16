// SPDX-License-Identifier: AGPL-3.0-only
//! Developer-friendly foldable code/tree view for JSON, JSONL, XML, YAML, and TOML.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(not(target_family = "wasm"))]
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ibis_formats::structured_preview::code_tree::{CodeDocument, CodeFormat, MAX_CODE_BYTES, TokenKind};

/// Display modes available for a structured file inside [`crate::editor::BaseEditor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuredViewMode {
    Code,
    Table,
    Document,
}

impl StructuredViewMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Code => "コード",
            Self::Table => "テーブル",
            Self::Document => "ドキュメント",
        }
    }
}

/// Shared raw payload kept on [`crate::editor::BaseEditor`] so users can switch
/// between views (Code / Table / Document) without re-opening the file.
#[derive(Clone)]
pub struct StructuredSource {
    pub name: SharedString,
    pub extension: String,
    pub bytes: Arc<Vec<u8>>,
    pub available_modes: Vec<StructuredViewMode>,
    pub active_mode: StructuredViewMode,
    pub(crate) document_preview: Option<Arc<ibis_doc_model::Presentation>>,
}

#[cfg(not(target_family = "wasm"))]
struct CardView {
    evidence: crate::card_evidence::CardEvidencePreview,
    show_number: bool,
    show_tree_tools: bool,
    portrait: Option<Result<Arc<Image>, ()>>,
    portrait_loading: bool,
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "android", target_os = "ios")),
        allow(dead_code)
    )]
    path: Option<std::path::PathBuf>,
    #[cfg(any(target_os = "macos", target_os = "android", target_os = "ios"))]
    exporting_vp: bool,
}

struct SourceEditorState {
    extension: String,
    format_label: &'static str,
    editor: Entity<EditorState>,
    readonly: bool,
    shared_text: Arc<Mutex<String>>,
    dirty: Arc<AtomicBool>,
    validation_error: Option<String>,
    line_count: usize,
    byte_size: usize,
    _subscription: Subscription,
}

pub struct StructuredCodeView {
    pub title: SharedString,
    doc: CodeDocument,
    visible: Vec<usize>,
    selected_line: Option<usize>,
    search: Entity<InputState>,
    query: String,
    matches: Vec<usize>,
    match_cursor: usize,
    scroll: UniformListScrollHandle,
    _subscription: Subscription,
    source_editor: Option<SourceEditorState>,
    #[cfg(not(target_family = "wasm"))]
    card: Option<CardView>,
}

impl StructuredCodeView {
    pub(crate) fn with_document(
        title: SharedString,
        doc: CodeDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let visible = doc.visible_lines();
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("検索 (キー / 値 / パス)…"));
        let subscription = cx.subscribe(&search, |view: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                view.update_search(cx);
            }
        });
        Self {
            title,
            doc,
            visible,
            selected_line: None,
            search,
            query: String::new(),
            matches: Vec::new(),
            match_cursor: 0,
            scroll: UniformListScrollHandle::default(),
            _subscription: subscription,
            source_editor: None,
            #[cfg(not(target_family = "wasm"))]
            card: None,
        }
    }

    pub(crate) fn for_source(
        title: SharedString,
        extension: &str,
        bytes: &[u8],
        readonly: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Self, String> {
        let format = CodeFormat::from_extension(extension)
            .ok_or_else(|| format!("Unsupported structured code format: {extension}"))?;
        if bytes.len() > MAX_CODE_BYTES {
            return Err("Structured code view accepts files up to 8 MiB".into());
        }
        let raw_text = std::str::from_utf8(bytes)
            .map_err(|_| "Structured code view requires UTF-8 text".to_string())?;
        let text = raw_text.strip_prefix('\u{feff}').unwrap_or(raw_text).to_string();
        let validation_error = CodeDocument::parse(extension, text.as_bytes()).err();
        let line_count = text.lines().count().max(1);
        let byte_size = text.len();
        let language_id = match format {
            CodeFormat::Json => "json",
            CodeFormat::Jsonl => "jsonl",
            CodeFormat::Xml => "xml",
            CodeFormat::Yaml => "yaml",
            CodeFormat::Toml => "toml",
            CodeFormat::Markdown => "markdown",
        };
        let editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .language(language_id)
                .line_number(true)
                .soft_wrap(true)
                .folding(true)
                .searchable(true)
                .default_value(text.clone());
            state.set_highlighter_factory(
                crate::markdown_split::multi_source_highlighter_factory(),
                cx,
            );
            state.set_readonly(readonly, cx);
            state
        });
        let shared_text = Arc::new(Mutex::new(text));
        let dirty = Arc::new(AtomicBool::new(false));
        let subscription = cx.subscribe(&editor, |view: &mut Self, ed, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let updated = ed.read(cx).value().to_string();
                let ext = {
                    let Some(src) = view.source_editor.as_mut() else {
                        return;
                    };
                    if src.readonly {
                        return;
                    }
                    src.line_count = updated.lines().count().max(1);
                    src.byte_size = updated.len();
                    if let Ok(mut guard) = src.shared_text.lock() {
                        *guard = updated.clone();
                    }
                    src.dirty.store(true, Ordering::Relaxed);
                    src.extension.clone()
                };
                let err = CodeDocument::parse(&ext, updated.as_bytes()).err();
                if let Some(src) = view.source_editor.as_mut() {
                    src.validation_error = err;
                }
                cx.notify();
            }
        });
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("検索 (キー / 値 / パス)…"));
        let search_sub = cx.subscribe(&search, |view: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                view.update_search(cx);
            }
        });
        let empty_doc = CodeDocument {
            format,
            format_label: format.label(),
            byte_size,
            node_count: 0,
            max_depth: 0,
            lines: Vec::new(),
            folded: Vec::new(),
        };
        Ok(Self {
            title,
            doc: empty_doc,
            visible: Vec::new(),
            selected_line: None,
            search,
            query: String::new(),
            matches: Vec::new(),
            match_cursor: 0,
            scroll: UniformListScrollHandle::default(),
            _subscription: search_sub,
            source_editor: Some(SourceEditorState {
                extension: extension.to_string(),
                format_label: format.label(),
                editor,
                readonly,
                shared_text,
                dirty,
                validation_error,
                line_count,
                byte_size,
                _subscription: subscription,
            }),
            #[cfg(not(target_family = "wasm"))]
            card: None,
        })
    }

    pub(crate) fn is_editable(&self) -> bool {
        self.source_editor.as_ref().is_some_and(|src| !src.readonly)
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.source_editor
            .as_ref()
            .is_some_and(|src| src.dirty.load(Ordering::Relaxed))
    }

    pub(crate) fn dirty_flag(&self) -> Option<Arc<AtomicBool>> {
        self.source_editor
            .as_ref()
            .filter(|src| !src.readonly)
            .map(|src| src.dirty.clone())
    }

    pub(crate) fn shared_text(&self) -> Option<Arc<Mutex<String>>> {
        self.source_editor
            .as_ref()
            .filter(|src| !src.readonly)
            .map(|src| src.shared_text.clone())
    }

    pub(crate) fn validation_error(&self) -> Option<&str> {
        self.source_editor
            .as_ref()
            .and_then(|src| src.validation_error.as_deref())
    }

    pub(crate) fn source_text(&self, cx: &App) -> Option<String> {
        self.source_editor
            .as_ref()
            .map(|src| src.editor.read(cx).value().to_string())
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn for_card<T: 'static>(
        title: SharedString,
        mut evidence: crate::card_evidence::CardEvidencePreview,
        path: Option<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<T>,
    ) -> Result<Entity<Self>, String> {
        let hidden = crate::i18n::text("card-evidence.hidden");
        for (name, exists) in [
            ("my_number", evidence.number.is_some()),
            ("face_photo", evidence.photo.is_some()),
        ] {
            if exists {
                evidence
                    .fields
                    .insert(name.into(), serde_json::Value::String(hidden.to_string()));
            }
        }
        let fields = serde_json::Value::Object(std::mem::take(&mut evidence.fields));
        let raw = serde_json::to_vec(&fields).map_err(|_| "Could not display evidence claims")?;
        let doc = CodeDocument::parse("json", &raw)?;
        Ok(cx.new(|cx| {
            let mut view = Self::with_document(title, doc, window, cx);
            view.card = Some(CardView {
                evidence,
                show_number: false,
                show_tree_tools: false,
                portrait: None,
                portrait_loading: false,
                path,
                #[cfg(any(target_os = "macos", target_os = "android", target_os = "ios"))]
                exporting_vp: false,
            });
            view
        }))
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn is_card_evidence(&self) -> bool {
        self.card.is_some()
    }

    #[cfg(not(target_family = "wasm"))]
    fn toggle_card_portrait(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.card.as_mut() else {
            return;
        };
        if card.portrait.take().is_some() {
            cx.notify();
            return;
        }
        let Some(photo) = card.evidence.photo.as_ref() else {
            return;
        };
        let media_type = photo.media_type.clone();
        let bytes = photo.bytes.clone();
        card.portrait_loading = true;
        let task = cx.background_executor().spawn(async move {
            ibis_formats::production_image::card_portrait_png(&media_type, &bytes)
                .map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)))
                .map_err(|_| ())
        });
        cx.spawn(async move |view, cx| {
            let image = task.await;
            let _ = view.update(cx, |view, cx| {
                if let Some(card) = view.card.as_mut() {
                    card.portrait_loading = false;
                    card.portrait = Some(image);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    #[cfg(not(target_family = "wasm"))]
    fn card_summary(&self, cx: &mut Context<Self>) -> Option<Div> {
        let card = self.card.as_ref()?;
        let text = crate::i18n::text;
        let theme = cx.theme().clone();
        let expires = if card.evidence.expired {
            "card-evidence.expired"
        } else {
            "card-evidence.expires"
        };
        let mut header = v_flex()
            .px_4()
            .py_3()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(text(card.evidence.title_key)),
            )
            .child(
                h_flex()
                    .gap_4()
                    .flex_wrap()
                    .text_sm()
                    .child(div().child(format!(
                        "{}  {}",
                        text("structured-preview.issuer"),
                        card.evidence.issuer
                    )))
                    .child(div().child(format!("{}  {}", text(expires), card.evidence.expires_at))),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(text(card.evidence.assurance_key)),
            );
        let mut actions = h_flex().gap_2().flex_wrap().items_center();
        #[cfg(target_os = "macos")]
        if !card.evidence.expired
            && let Some(path) = card.path.clone()
        {
            if card.evidence.passkey_digest.is_some() {
                actions = actions.child(
                    Button::new("card-present")
                        .xsmall()
                        .primary()
                        .label(text("card-presentation.action"))
                        .disabled(card.exporting_vp)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.present_passkey_evidence(window, cx);
                        })),
                );
            } else if card.evidence.cose_mdoc {
                actions = actions.child(
                    Button::new("card-present")
                        .xsmall()
                        .primary()
                        .label(text("card-presentation.action"))
                        .disabled(card.exporting_vp)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            if let Some(card) = view.card.as_mut().filter(|card| !card.exporting_vp)
                            {
                                card.exporting_vp = true;
                                crate::card_presentation_dialog::export_cose_mdoc(
                                    path.clone(),
                                    window,
                                    cx,
                                );
                                cx.notify();
                            }
                        })),
                );
            }
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        if card.evidence.cose_mdoc
            && !card.evidence.expired
            && let Some(path) = card.path.clone()
        {
            actions = actions.child(
                Button::new("card-present")
                    .xsmall()
                    .primary()
                    .label(text("card-presentation.action"))
                    .disabled(card.exporting_vp)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        if let Some(card) = view.card.as_mut().filter(|card| !card.exporting_vp) {
                            card.exporting_vp = true;
                            crate::mobile_card_scan::present_mobile_cose_mdoc(
                                path.clone(),
                                window,
                                cx,
                            );
                            cx.notify();
                        }
                    })),
            );
        }
        if card.evidence.number.is_some() {
            actions = actions.child(
                Button::new("card-number")
                    .xsmall()
                    .ghost()
                    .label(text(if card.show_number {
                        "card-evidence.hide-number"
                    } else {
                        "card-evidence.show-number"
                    }))
                    .on_click(cx.listener(|view, _, _, cx| {
                        if let Some(card) = view.card.as_mut() {
                            card.show_number = !card.show_number;
                            cx.notify();
                        }
                    })),
            );
        }
        if card.evidence.photo.is_some() {
            let key = if card.portrait_loading {
                "card-evidence.photo-loading"
            } else if card.portrait.is_some() {
                "card-evidence.hide-photo"
            } else {
                "card-evidence.show-photo"
            };
            actions = actions.child(
                Button::new("card-photo")
                    .xsmall()
                    .ghost()
                    .label(text(key))
                    .disabled(card.portrait_loading)
                    .on_click(cx.listener(|view, _, _, cx| view.toggle_card_portrait(cx))),
            );
        }
        header = header.child(
            actions.child(
                Button::new("card-tree-tools")
                    .xsmall()
                    .ghost()
                    .label(text(if card.show_tree_tools {
                        "card-evidence.hide-tree-tools"
                    } else {
                        "card-evidence.show-tree-tools"
                    }))
                    .on_click(cx.listener(|view, _, window, cx| {
                        if let Some(card) = view.card.as_mut() {
                            card.show_tree_tools = !card.show_tree_tools;
                            if !card.show_tree_tools {
                                view.search.update(cx, |input, cx| {
                                    input.set_value("", window, cx);
                                });
                            }
                            cx.notify();
                        }
                    })),
            ),
        );
        if let Some(number) = card.evidence.number.as_ref().filter(|_| card.show_number) {
            header = header.child(
                div()
                    .text_sm()
                    .font_family("monospace")
                    .child(text("card-evidence.number"))
                    .child("  ")
                    .child(number.to_string()),
            );
        }
        if let Some(portrait) = &card.portrait {
            header = match portrait {
                Ok(image) => header.child(
                    img(image.clone())
                        .w(px(128.))
                        .h(px(144.))
                        .object_fit(ObjectFit::Contain),
                ),
                Err(()) => header.child(div().text_sm().child(text("card-evidence.photo-error"))),
            };
        }
        Some(header)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn present_passkey_evidence(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.card.as_mut().filter(|card| !card.exporting_vp && !card.evidence.expired)
        else {
            return;
        };
        let (Some(path), Some(digest)) = (card.path.clone(), card.evidence.passkey_digest) else {
            return;
        };
        card.exporting_vp = true;
        crate::card_presentation_dialog::export(path, digest, window, cx);
        cx.notify();
    }

    #[cfg(any(target_os = "macos", target_os = "android", target_os = "ios"))]
    pub(crate) fn finish_card_presentation(&mut self, cx: &mut Context<Self>) {
        if let Some(card) = self.card.as_mut() {
            card.exporting_vp = false;
            cx.notify();
        }
    }

    fn refresh_visible(&mut self) {
        self.visible = self.doc.visible_lines();
    }

    fn toggle_fold(&mut self, node_id: usize, cx: &mut Context<Self>) {
        self.doc.toggle_fold(node_id);
        self.refresh_visible();
        cx.notify();
    }

    fn expand_all(&mut self, cx: &mut Context<Self>) {
        self.doc.expand_all();
        self.refresh_visible();
        cx.notify();
    }

    fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.doc.collapse_all();
        self.refresh_visible();
        cx.notify();
    }

    fn collapse_depth_2(&mut self, cx: &mut Context<Self>) {
        self.doc.collapse_to_depth(2);
        self.refresh_visible();
        cx.notify();
    }

    fn update_search(&mut self, cx: &mut Context<Self>) {
        self.query = self.search.read(cx).value().to_string();
        self.matches = self.doc.search_matches(&self.query);
        self.match_cursor = 0;
        if let Some(&first) = self.matches.first() {
            self.jump_to_line(first);
        }
        cx.notify();
    }

    fn step_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        if forward {
            self.match_cursor = (self.match_cursor + 1) % self.matches.len();
        } else if self.match_cursor == 0 {
            self.match_cursor = self.matches.len() - 1;
        } else {
            self.match_cursor -= 1;
        }
        let target = self.matches[self.match_cursor];
        self.jump_to_line(target);
        cx.notify();
    }

    fn jump_to_line(&mut self, line_idx: usize) {
        self.doc.reveal_line(line_idx);
        self.refresh_visible();
        self.selected_line = Some(line_idx);
        if let Some(pos) = self.visible.iter().position(|&idx| idx == line_idx) {
            self.scroll.scroll_to_item(pos, ScrollStrategy::Center);
        }
    }

    fn token_color(kind: TokenKind, is_dark: bool, fg: Hsla, muted: Hsla) -> Hsla {
        match (kind, is_dark) {
            (TokenKind::Key | TokenKind::TagName | TokenKind::Heading, true) => {
                rgb(0x7dd3fc).into()
            }
            (TokenKind::Key | TokenKind::TagName | TokenKind::Heading, false) => {
                rgb(0x0369a1).into()
            }
            (TokenKind::AttrName, true) => rgb(0xfdba74).into(),
            (TokenKind::AttrName, false) => rgb(0xb45309).into(),
            (TokenKind::String | TokenKind::AttrValue, true) => rgb(0x86efac).into(),
            (TokenKind::String | TokenKind::AttrValue, false) => rgb(0x15803d).into(),
            (TokenKind::Number, true) => rgb(0xf9a8d4).into(),
            (TokenKind::Number, false) => rgb(0xbe185d).into(),
            (TokenKind::Boolean | TokenKind::Null, true) => rgb(0xc4b5fd).into(),
            (TokenKind::Boolean | TokenKind::Null, false) => rgb(0x6d28d9).into(),
            (TokenKind::Comment | TokenKind::Summary, _) => muted,
            (TokenKind::Punctuation, _) => muted,
            (TokenKind::Text, _) => fg,
        }
    }
}

impl Render for StructuredCodeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        if let Some(src) = self.source_editor.as_ref() {
            let editor_bg = theme
                .highlight_theme
                .style
                .editor_background
                .unwrap_or(theme.background);
            let is_dirty = src.dirty.load(Ordering::Relaxed);
            let status_text = if src.readonly {
                "読み取り専用"
            } else if src.validation_error.is_some() {
                "構文エラー"
            } else if is_dirty {
                "未保存"
            } else {
                "編集可"
            };
            let header = h_flex()
                .w_full()
                .px_3()
                .py_1()
                .gap_2()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(theme.border)
                .bg(theme.secondary)
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .px_2()
                                .py(px(2.))
                                .rounded_sm()
                                .bg(theme.accent)
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .child(src.format_label),
                        )
                        .child(div().text_xs().text_color(muted).child(format!(
                            "{} 行 · {} B",
                            src.line_count, src.byte_size
                        ))),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(if src.validation_error.is_some() {
                            theme.danger
                        } else {
                            muted
                        })
                        .child(status_text),
                );
            return v_flex()
                .size_full()
                .bg(editor_bg)
                .text_color(fg)
                .child(header)
                .when_some(src.validation_error.clone(), |col, err| {
                    col.child(
                        div()
                            .px_3()
                            .py_1()
                            .bg(theme.danger)
                            .text_color(theme.danger_foreground)
                            .text_xs()
                            .child(err),
                    )
                })
                .child(
                    div().flex_1().min_w_0().min_h_0().child(
                        Editor::new(&src.editor)
                            .h(relative(1.0))
                            .bordered(false)
                            .readonly(src.readonly),
                    ),
                );
        }
        let visible_len = self.visible.len();
        let match_count = self.matches.len();
        let active_match_line = self.matches.get(self.match_cursor).copied();
        let selected_path = self
            .selected_line
            .and_then(|idx| self.doc.lines.get(idx))
            .map(|line| line.path.clone())
            .unwrap_or_else(|| self.title.to_string());

        let header = h_flex()
            .w_full()
            .px_3()
            .py_1()
            .gap_2()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .px_2()
                            .py(px(2.))
                            .rounded_sm()
                            .bg(theme.accent)
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .child(self.doc.format_label),
                    )
                    .child(div().text_xs().text_color(muted).child(format!(
                        "{} 行 · {} B",
                        self.doc.lines.len(),
                        self.doc.byte_size
                    )))
                    .child(
                        Button::new("code-expand-all")
                            .ghost()
                            .xsmall()
                            .label("すべて展開")
                            .on_click(cx.listener(|view, _, _, cx| view.expand_all(cx))),
                    )
                    .child(
                        Button::new("code-collapse-l2")
                            .ghost()
                            .xsmall()
                            .label("L2")
                            .on_click(cx.listener(|view, _, _, cx| view.collapse_depth_2(cx))),
                    )
                    .child(
                        Button::new("code-collapse-all")
                            .ghost()
                            .xsmall()
                            .label("すべて折りたたむ")
                            .on_click(cx.listener(|view, _, _, cx| view.collapse_all(cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().w(px(220.)).child(Input::new(&self.search).small()))
                    .when(!self.query.is_empty(), |bar| {
                        bar.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(if match_count == 0 {
                                    "0 件".to_string()
                                } else {
                                    format!("{}/{}", self.match_cursor + 1, match_count)
                                }),
                        )
                        .child(
                            Button::new("code-prev-match")
                                .ghost()
                                .xsmall()
                                .label("▲")
                                .on_click(cx.listener(|view, _, _, cx| view.step_match(false, cx))),
                        )
                        .child(
                            Button::new("code-next-match")
                                .ghost()
                                .xsmall()
                                .label("▼")
                                .on_click(cx.listener(|view, _, _, cx| view.step_match(true, cx))),
                        )
                    }),
            );

        let list = uniform_list(
            "structured-code-lines",
            visible_len,
            cx.processor(move |view, range: Range<usize>, _, cx| {
                let theme = cx.theme();
                let is_dark = theme.is_dark();
                let fg = theme.foreground;
                let muted = theme.muted_foreground;
                let border = theme.border;
                let accent = theme.accent;
                let query_lower = view.query.trim().to_ascii_lowercase();

                range
                    .map(|pos| {
                        let line_idx = view.visible[pos];
                        let line = &view.doc.lines[line_idx];
                        let is_selected = view.selected_line == Some(line_idx);
                        let is_active_match = active_match_line == Some(line_idx);
                        let is_match = !query_lower.is_empty()
                            && (line.plain_text.to_ascii_lowercase().contains(&query_lower)
                                || line.path.to_ascii_lowercase().contains(&query_lower));
                        let node_id = line.node_id;
                        let is_folded = node_id.is_some_and(|id| view.doc.is_folded(id));
                        let indent = px((line.depth.min(24) * 18) as f32);

                        h_flex()
                            .id(("code-line", line_idx))
                            .h(px(24.))
                            .w_full()
                            .items_center()
                            .px_2()
                            .font_family("monospace")
                            .text_xs()
                            .when(is_selected || is_active_match, |row| row.bg(accent))
                            .when(!is_selected && !is_active_match && is_match, |row| {
                                row.bg(if is_dark {
                                    hsla(48. / 360., 0.7, 0.25, 0.45)
                                } else {
                                    hsla(48. / 360., 0.95, 0.85, 0.7)
                                })
                            })
                            .hover(|row| row.bg(accent.opacity(0.45)))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.selected_line = Some(line_idx);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .w(px(48.))
                                    .flex_shrink_0()
                                    .pr_2()
                                    .text_right()
                                    .text_color(muted)
                                    .child(line.line_number.to_string()),
                            )
                            .child(
                                div()
                                    .w(px(22.))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .children(node_id.map(|id| {
                                        Button::new(("fold-btn", id))
                                            .ghost()
                                            .xsmall()
                                            .label(if is_folded { "▸" } else { "▾" })
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.toggle_fold(id, cx);
                                            }))
                                    })),
                            )
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .pl(indent)
                                    .border_l_1()
                                    .border_color(border.opacity(0.4))
                                    .overflow_hidden()
                                    .children(line.tokens.iter().map(|tok| {
                                        let color = Self::token_color(tok.kind, is_dark, fg, muted);
                                        div()
                                            .flex_shrink_0()
                                            .text_color(color)
                                            .child(tok.text.clone())
                                    }))
                                    .when(is_folded, |row| {
                                        row.children(line.summary.as_ref().map(|summary| {
                                            div()
                                                .ml_1()
                                                .px_1()
                                                .rounded_sm()
                                                .bg(accent)
                                                .text_color(muted)
                                                .child(summary.clone())
                                        }))
                                    }),
                            )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();

        let footer = h_flex()
            .w_full()
            .px_3()
            .py_1()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            .text_xs()
            .text_color(muted)
            .justify_between()
            .child(div().truncate().child(selected_path))
            .child(div().child(format!("表示中: {visible_len} 行")));

        #[cfg(not(target_family = "wasm"))]
        let show_tools = self.card.as_ref().is_none_or(|card| card.show_tree_tools);
        #[cfg(target_family = "wasm")]
        let show_tools = true;
        #[cfg(not(target_family = "wasm"))]
        let card_summary = self.card_summary(cx);
        #[cfg(target_family = "wasm")]
        let card_summary = None::<Div>;
        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(fg)
            .children(card_summary)
            .children(show_tools.then_some(header))
            .child(div().flex_1().min_h_0().w_full().child(list))
            .children(show_tools.then_some(footer))
    }
}
