// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Zed-compatible color schemes for the Markdown / source editor.
//!
//! Each preset bundles a Light and Dark variant in Zed Theme JSON format
//! (`editor.background`, `editor.gutter.background`, `editor.active_line.background`,
//! `editor.foreground`, `editor.line_number`, `syntax.*`, etc.) and converts it
//! into [`gpui_kit::component::highlighter::HighlightTheme`].

use std::sync::{Arc, OnceLock};

use gpui_kit::component::highlighter::{
    HighlightTheme, HighlightThemeStyle, StatusColors, SyntaxColors,
};
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::Hsla;
use serde::Deserialize;

/// Settings key storing the selected Markdown editor color scheme preset ID.
pub const MARKDOWN_COLOR_SCHEME_KEY: &str = "markdown.color-scheme";
pub const DEFAULT_SCHEME_ID: &str = "default";

/// Metadata for a bundled Zed-compatible Markdown color scheme preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarkdownColorSchemePreset {
    pub id: &'static str,
    pub label: &'static str,
    pub i18n_key: Option<&'static str>,
}

pub const PRESETS: &[MarkdownColorSchemePreset] = &[
    MarkdownColorSchemePreset {
        id: "default",
        label: "Default",
        i18n_key: Some("settings.markdown-color-scheme.default"),
    },
    MarkdownColorSchemePreset {
        id: "one",
        label: "Zed One (One Light / One Dark)",
        i18n_key: None,
    },
    MarkdownColorSchemePreset {
        id: "github",
        label: "GitHub (Light / Dark)",
        i18n_key: None,
    },
    MarkdownColorSchemePreset {
        id: "catppuccin",
        label: "Catppuccin (Latte / Mocha)",
        i18n_key: None,
    },
    MarkdownColorSchemePreset {
        id: "solarized",
        label: "Solarized (Light / Dark)",
        i18n_key: None,
    },
    MarkdownColorSchemePreset {
        id: "gruvbox",
        label: "Gruvbox (Light / Dark)",
        i18n_key: None,
    },
    MarkdownColorSchemePreset {
        id: "tokyo-night",
        label: "Tokyo Night (Light / Dark)",
        i18n_key: None,
    },
];

pub fn presets() -> &'static [MarkdownColorSchemePreset] {
    PRESETS
}

/// Returns the persisted color scheme ID, or [`DEFAULT_SCHEME_ID`] if unset/unknown.
pub fn current_scheme_id() -> String {
    let saved = crate::settings::get(MARKDOWN_COLOR_SCHEME_KEY)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    match saved {
        Some(id) if PRESETS.iter().any(|p| p.id == id) => id,
        _ => DEFAULT_SCHEME_ID.to_string(),
    }
}

/// Persists the selected color scheme ID and reapplies the active theme across all windows.
pub fn set_scheme_id(id: &str, cx: &mut gpui_kit::App) {
    if id == DEFAULT_SCHEME_ID || !PRESETS.iter().any(|p| p.id == id) {
        crate::settings::remove(MARKDOWN_COLOR_SCHEME_KEY);
    } else {
        crate::settings::set(MARKDOWN_COLOR_SCHEME_KEY, id);
    }
    crate::palette::apply_theme(None, cx);
    cx.refresh_windows();
}

/// Returns the [`HighlightTheme`] for the active scheme and appearance (`is_dark`).
pub fn active_highlight_theme(is_dark: bool) -> Arc<HighlightTheme> {
    highlight_theme_for(&current_scheme_id(), is_dark)
}

/// Returns the [`HighlightTheme`] for `scheme_id` and `is_dark`.
pub fn highlight_theme_for(scheme_id: &str, is_dark: bool) -> Arc<HighlightTheme> {
    if scheme_id == DEFAULT_SCHEME_ID {
        return if is_dark {
            HighlightTheme::default_dark()
        } else {
            HighlightTheme::default_light()
        };
    }

    static CACHE: OnceLock<Vec<(&'static str, Arc<HighlightTheme>, Arc<HighlightTheme>)>> =
        OnceLock::new();
    let themes = CACHE.get_or_init(|| {
        vec![
            parse_family_pair("one", ZED_ONE_JSON),
            parse_family_pair("github", GITHUB_JSON),
            parse_family_pair("catppuccin", CATPPUCCIN_JSON),
            parse_family_pair("solarized", SOLARIZED_JSON),
            parse_family_pair("gruvbox", GRUVBOX_JSON),
            parse_family_pair("tokyo-night", TOKYO_NIGHT_JSON),
        ]
    });

    if let Some((_, light, dark)) = themes.iter().find(|(id, _, _)| *id == scheme_id) {
        if is_dark {
            dark.clone()
        } else {
            light.clone()
        }
    } else if is_dark {
        HighlightTheme::default_dark()
    } else {
        HighlightTheme::default_light()
    }
}

// ---------------------------------------------------------------------------
// Zed Theme JSON parser (works identically on Native & WASM)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct ZedThemeFamily {
    themes: Vec<ZedThemeEntry>,
}

#[derive(Deserialize)]
struct ZedThemeEntry {
    name: String,
    #[serde(default)]
    appearance: ThemeMode,
    style: ZedThemeStyle,
}

#[derive(Default, Deserialize)]
struct ZedThemeStyle {
    #[serde(rename = "editor.background")]
    editor_background: Option<Hsla>,
    #[serde(rename = "editor.foreground")]
    editor_foreground: Option<Hsla>,
    #[serde(rename = "editor.active_line.background")]
    editor_active_line: Option<Hsla>,
    #[serde(rename = "editor.line_number")]
    editor_line_number: Option<Hsla>,
    #[serde(rename = "editor.active_line_number")]
    editor_active_line_number: Option<Hsla>,
    #[serde(rename = "editor.invisible")]
    editor_invisible: Option<Hsla>,
    #[serde(rename = "editor.gutter.background")]
    editor_gutter_background: Option<Hsla>,
    #[serde(flatten)]
    status: StatusColors,
    #[serde(default)]
    syntax: SyntaxColors,
}

impl From<ZedThemeEntry> for HighlightTheme {
    fn from(entry: ZedThemeEntry) -> Self {
        let style = HighlightThemeStyle {
            editor_background: entry.style.editor_background,
            editor_foreground: entry.style.editor_foreground,
            editor_active_line: entry.style.editor_active_line,
            editor_line_number: entry.style.editor_line_number,
            editor_active_line_number: entry.style.editor_active_line_number,
            editor_invisible: entry.style.editor_invisible,
            editor_gutter_background: entry
                .style
                .editor_gutter_background
                .or(entry.style.editor_background),
            status: entry.style.status,
            syntax: entry.style.syntax,
        };
        HighlightTheme {
            name: entry.name,
            appearance: entry.appearance,
            style,
        }
    }
}

/// Parses a Zed Theme Family JSON string and returns `(light, dark)` themes.
pub fn parse_zed_theme_family(json: &str) -> Result<(Arc<HighlightTheme>, Arc<HighlightTheme>), serde_json::Error> {
    let family: ZedThemeFamily = serde_json::from_str(json)?;
    let mut light: Option<Arc<HighlightTheme>> = None;
    let mut dark: Option<Arc<HighlightTheme>> = None;
    for entry in family.themes {
        let is_dark = entry.appearance.is_dark();
        let theme = Arc::new(HighlightTheme::from(entry));
        if is_dark {
            if dark.is_none() {
                dark = Some(theme);
            }
        } else if light.is_none() {
            light = Some(theme);
        }
    }
    Ok((
        light.unwrap_or_else(HighlightTheme::default_light),
        dark.unwrap_or_else(HighlightTheme::default_dark),
    ))
}

fn parse_family_pair(
    id: &'static str,
    json: &'static str,
) -> (&'static str, Arc<HighlightTheme>, Arc<HighlightTheme>) {
    let (light, dark) = parse_zed_theme_family(json)
        .unwrap_or_else(|e| panic!("invalid embedded Zed theme preset '{id}': {e}"));
    (id, light, dark)
}

// ---------------------------------------------------------------------------
// Bundled Zed-compatible Theme Presets
// ---------------------------------------------------------------------------

const ZED_ONE_JSON: &str = r##"{
  "name": "One",
  "author": "Zed Industries",
  "themes": [
    {
      "name": "One Light",
      "appearance": "light",
      "style": {
        "editor.background": "#fafafa",
        "editor.foreground": "#383a42",
        "editor.gutter.background": "#fafafa",
        "editor.active_line.background": "#ebebec",
        "editor.line_number": "#9d9d9f",
        "editor.active_line_number": "#383a42",
        "editor.invisible": "#c0c1c4",
        "error": "#d36151",
        "warning": "#a48819",
        "info": "#5b79e3",
        "success": "#649f57",
        "hint": "#3882b7",
        "syntax": {
          "attribute": { "color": "#5c78e2" },
          "boolean": { "color": "#ad6e25" },
          "comment": { "color": "#a0a1a7", "font_style": "italic" },
          "comment.doc": { "color": "#82848a", "font_style": "italic" },
          "constant": { "color": "#ad6e25" },
          "constructor": { "color": "#3882b7" },
          "embedded": { "color": "#383a42" },
          "emphasis": { "color": "#747369", "font_style": "italic" },
          "emphasis.strong": { "color": "#ad6e25", "font_weight": 700 },
          "enum": { "color": "#d36151" },
          "function": { "color": "#5b79e3" },
          "hint": { "color": "#3882b7" },
          "keyword": { "color": "#a449ab" },
          "label": { "color": "#5c78e2" },
          "link_text": { "color": "#5b79e3" },
          "link_uri": { "color": "#3882b7", "font_style": "italic" },
          "number": { "color": "#ad6e25" },
          "operator": { "color": "#3882b7" },
          "preproc": { "color": "#383a42" },
          "property": { "color": "#d36151" },
          "punctuation": { "color": "#383a42" },
          "punctuation.bracket": { "color": "#4e5057" },
          "punctuation.delimiter": { "color": "#4e5057" },
          "punctuation.list_marker": { "color": "#d36151" },
          "punctuation.special": { "color": "#b82e25" },
          "string": { "color": "#649f57" },
          "string.escape": { "color": "#747369" },
          "string.regex": { "color": "#ad6e25" },
          "string.special": { "color": "#ad6e25" },
          "tag": { "color": "#d36151" },
          "text.literal": { "color": "#649f57" },
          "text.code.span": { "color": "#649f57" },
          "title": { "color": "#d36151", "font_weight": 700 },
          "type": { "color": "#3882b7" },
          "variable": { "color": "#383a42" },
          "variable.special": { "color": "#ad6e25" }
        }
      }
    },
    {
      "name": "One Dark",
      "appearance": "dark",
      "style": {
        "editor.background": "#282c33",
        "editor.foreground": "#acb2be",
        "editor.gutter.background": "#282c33",
        "editor.active_line.background": "#2f343e",
        "editor.line_number": "#4e5a5f",
        "editor.active_line_number": "#acb2be",
        "editor.invisible": "#4e5a5f",
        "error": "#e06c75",
        "warning": "#dec184",
        "info": "#74ade8",
        "success": "#a1c181",
        "hint": "#788297",
        "syntax": {
          "attribute": { "color": "#74ade8" },
          "boolean": { "color": "#bf956a" },
          "comment": { "color": "#5d636f", "font_style": "italic" },
          "comment.doc": { "color": "#878e98", "font_style": "italic" },
          "constant": { "color": "#dfc184" },
          "constructor": { "color": "#73ade9" },
          "embedded": { "color": "#dce0e5" },
          "emphasis": { "color": "#74ade8", "font_style": "italic" },
          "emphasis.strong": { "color": "#bf956a", "font_weight": 700 },
          "enum": { "color": "#d07277" },
          "function": { "color": "#73ade9" },
          "hint": { "color": "#788297" },
          "keyword": { "color": "#b477cf" },
          "label": { "color": "#74ade8" },
          "link_text": { "color": "#73ade9" },
          "link_uri": { "color": "#6eb4bf", "font_style": "italic" },
          "number": { "color": "#bf956a" },
          "operator": { "color": "#6eb4bf" },
          "preproc": { "color": "#dce0e5" },
          "property": { "color": "#d07277" },
          "punctuation": { "color": "#acb2be" },
          "punctuation.bracket": { "color": "#b2b9c6" },
          "punctuation.delimiter": { "color": "#b2b9c6" },
          "punctuation.list_marker": { "color": "#d07277" },
          "punctuation.special": { "color": "#b1574b" },
          "string": { "color": "#a1c181" },
          "string.escape": { "color": "#878e98" },
          "string.regex": { "color": "#bf956a" },
          "string.special": { "color": "#bf956a" },
          "tag": { "color": "#74ade8" },
          "text.literal": { "color": "#a1c181" },
          "text.code.span": { "color": "#a1c181" },
          "title": { "color": "#d07277", "font_weight": 700 },
          "type": { "color": "#6eb4bf" },
          "variable": { "color": "#acb2be" },
          "variable.special": { "color": "#bf956a" }
        }
      }
    }
  ]
}"##;

const GITHUB_JSON: &str = r##"{
  "name": "GitHub",
  "author": "GitHub",
  "themes": [
    {
      "name": "GitHub Light",
      "appearance": "light",
      "style": {
        "editor.background": "#ffffff",
        "editor.foreground": "#24292f",
        "editor.gutter.background": "#ffffff",
        "editor.active_line.background": "#f6f8fa",
        "editor.line_number": "#8c959f",
        "editor.active_line_number": "#24292f",
        "editor.invisible": "#afb8c1",
        "error": "#cf222e",
        "warning": "#9a6700",
        "info": "#0969da",
        "success": "#1a7f37",
        "hint": "#57606a",
        "syntax": {
          "comment": { "color": "#6e7781", "font_style": "italic" },
          "constant": { "color": "#0550ae" },
          "emphasis": { "color": "#24292f", "font_style": "italic" },
          "emphasis.strong": { "color": "#24292f", "font_weight": 700 },
          "function": { "color": "#8250df" },
          "keyword": { "color": "#cf222e" },
          "link_text": { "color": "#0969da" },
          "link_uri": { "color": "#0a3069", "font_style": "italic" },
          "number": { "color": "#0550ae" },
          "operator": { "color": "#cf222e" },
          "property": { "color": "#0550ae" },
          "punctuation": { "color": "#24292f" },
          "punctuation.list_marker": { "color": "#953800" },
          "string": { "color": "#0a3069" },
          "tag": { "color": "#116329" },
          "text.literal": { "color": "#0550ae" },
          "text.code.span": { "color": "#0550ae" },
          "title": { "color": "#0550ae", "font_weight": 700 },
          "type": { "color": "#953800" },
          "variable": { "color": "#24292f" }
        }
      }
    },
    {
      "name": "GitHub Dark",
      "appearance": "dark",
      "style": {
        "editor.background": "#0d1117",
        "editor.foreground": "#e6edf3",
        "editor.gutter.background": "#0d1117",
        "editor.active_line.background": "#161b22",
        "editor.line_number": "#6e7681",
        "editor.active_line_number": "#e6edf3",
        "editor.invisible": "#484f58",
        "error": "#f85149",
        "warning": "#d29922",
        "info": "#58a6ff",
        "success": "#3fb950",
        "hint": "#8b949e",
        "syntax": {
          "comment": { "color": "#8b949e", "font_style": "italic" },
          "constant": { "color": "#79c0ff" },
          "emphasis": { "color": "#e6edf3", "font_style": "italic" },
          "emphasis.strong": { "color": "#e6edf3", "font_weight": 700 },
          "function": { "color": "#d2a8ff" },
          "keyword": { "color": "#ff7b72" },
          "link_text": { "color": "#58a6ff" },
          "link_uri": { "color": "#a5d6ff", "font_style": "italic" },
          "number": { "color": "#79c0ff" },
          "operator": { "color": "#ff7b72" },
          "property": { "color": "#79c0ff" },
          "punctuation": { "color": "#e6edf3" },
          "punctuation.list_marker": { "color": "#ffa657" },
          "string": { "color": "#a5d6ff" },
          "tag": { "color": "#7ee787" },
          "text.literal": { "color": "#79c0ff" },
          "text.code.span": { "color": "#79c0ff" },
          "title": { "color": "#79c0ff", "font_weight": 700 },
          "type": { "color": "#ffa657" },
          "variable": { "color": "#e6edf3" }
        }
      }
    }
  ]
}"##;

const CATPPUCCIN_JSON: &str = r##"{
  "name": "Catppuccin",
  "author": "Catppuccin",
  "themes": [
    {
      "name": "Catppuccin Latte",
      "appearance": "light",
      "style": {
        "editor.background": "#eff1f5",
        "editor.foreground": "#4c4f69",
        "editor.gutter.background": "#eff1f5",
        "editor.active_line.background": "#e6e9ef",
        "editor.line_number": "#8c8fa1",
        "editor.active_line_number": "#7287fd",
        "editor.invisible": "#acb0be",
        "error": "#d20f39",
        "warning": "#df8e1d",
        "info": "#04a5e5",
        "success": "#40a02b",
        "hint": "#179299",
        "syntax": {
          "comment": { "color": "#9ca0b0", "font_style": "italic" },
          "constant": { "color": "#fe640b" },
          "emphasis": { "color": "#d20f39", "font_style": "italic" },
          "emphasis.strong": { "color": "#d20f39", "font_weight": 700 },
          "function": { "color": "#1e66f5" },
          "keyword": { "color": "#8839ef" },
          "link_text": { "color": "#1e66f5" },
          "link_uri": { "color": "#209fb5", "font_style": "italic" },
          "number": { "color": "#fe640b" },
          "operator": { "color": "#04a5e5" },
          "property": { "color": "#1e66f5" },
          "punctuation": { "color": "#6c6f85" },
          "punctuation.list_marker": { "color": "#179299" },
          "string": { "color": "#40a02b" },
          "tag": { "color": "#1e66f5" },
          "text.literal": { "color": "#40a02b" },
          "text.code.span": { "color": "#40a02b" },
          "title": { "color": "#1e66f5", "font_weight": 700 },
          "type": { "color": "#df8e1d" },
          "variable": { "color": "#4c4f69" }
        }
      }
    },
    {
      "name": "Catppuccin Mocha",
      "appearance": "dark",
      "style": {
        "editor.background": "#1e1e2e",
        "editor.foreground": "#cdd6f4",
        "editor.gutter.background": "#1e1e2e",
        "editor.active_line.background": "#313244",
        "editor.line_number": "#7f849c",
        "editor.active_line_number": "#b4befe",
        "editor.invisible": "#585b70",
        "error": "#f38ba8",
        "warning": "#f9e2af",
        "info": "#89dceb",
        "success": "#a6e3a1",
        "hint": "#94e2d5",
        "syntax": {
          "comment": { "color": "#7f849c", "font_style": "italic" },
          "constant": { "color": "#fab387" },
          "emphasis": { "color": "#f38ba8", "font_style": "italic" },
          "emphasis.strong": { "color": "#f38ba8", "font_weight": 700 },
          "function": { "color": "#89b4fa" },
          "keyword": { "color": "#cba6f7" },
          "link_text": { "color": "#89b4fa" },
          "link_uri": { "color": "#74c7ec", "font_style": "italic" },
          "number": { "color": "#fab387" },
          "operator": { "color": "#89dceb" },
          "property": { "color": "#89b4fa" },
          "punctuation": { "color": "#9399b2" },
          "punctuation.list_marker": { "color": "#94e2d5" },
          "string": { "color": "#a6e3a1" },
          "tag": { "color": "#89b4fa" },
          "text.literal": { "color": "#a6e3a1" },
          "text.code.span": { "color": "#a6e3a1" },
          "title": { "color": "#89b4fa", "font_weight": 700 },
          "type": { "color": "#f9e2af" },
          "variable": { "color": "#cdd6f4" }
        }
      }
    }
  ]
}"##;

const SOLARIZED_JSON: &str = r##"{
  "name": "Solarized",
  "author": "Ethan Schoonover",
  "themes": [
    {
      "name": "Solarized Light",
      "appearance": "light",
      "style": {
        "editor.background": "#fdf6e3",
        "editor.foreground": "#657b83",
        "editor.gutter.background": "#eee8d5",
        "editor.active_line.background": "#eee8d5",
        "editor.line_number": "#93a1a1",
        "editor.active_line_number": "#586e75",
        "editor.invisible": "#93a1a1",
        "error": "#dc322f",
        "warning": "#b58900",
        "info": "#268bd2",
        "success": "#859900",
        "hint": "#2aa198",
        "syntax": {
          "comment": { "color": "#93a1a1", "font_style": "italic" },
          "constant": { "color": "#2aa198" },
          "emphasis": { "color": "#586e75", "font_style": "italic" },
          "emphasis.strong": { "color": "#586e75", "font_weight": 700 },
          "function": { "color": "#268bd2" },
          "keyword": { "color": "#859900" },
          "link_text": { "color": "#268bd2" },
          "link_uri": { "color": "#2aa198", "font_style": "italic" },
          "number": { "color": "#d33682" },
          "operator": { "color": "#859900" },
          "property": { "color": "#268bd2" },
          "punctuation": { "color": "#657b83" },
          "punctuation.list_marker": { "color": "#cb4b16" },
          "string": { "color": "#2aa198" },
          "tag": { "color": "#268bd2" },
          "text.literal": { "color": "#2aa198" },
          "text.code.span": { "color": "#2aa198" },
          "title": { "color": "#cb4b16", "font_weight": 700 },
          "type": { "color": "#b58900" },
          "variable": { "color": "#657b83" }
        }
      }
    },
    {
      "name": "Solarized Dark",
      "appearance": "dark",
      "style": {
        "editor.background": "#002b36",
        "editor.foreground": "#839496",
        "editor.gutter.background": "#073642",
        "editor.active_line.background": "#073642",
        "editor.line_number": "#586e75",
        "editor.active_line_number": "#93a1a1",
        "editor.invisible": "#586e75",
        "error": "#dc322f",
        "warning": "#b58900",
        "info": "#268bd2",
        "success": "#859900",
        "hint": "#2aa198",
        "syntax": {
          "comment": { "color": "#586e75", "font_style": "italic" },
          "constant": { "color": "#2aa198" },
          "emphasis": { "color": "#93a1a1", "font_style": "italic" },
          "emphasis.strong": { "color": "#93a1a1", "font_weight": 700 },
          "function": { "color": "#268bd2" },
          "keyword": { "color": "#859900" },
          "link_text": { "color": "#268bd2" },
          "link_uri": { "color": "#2aa198", "font_style": "italic" },
          "number": { "color": "#d33682" },
          "operator": { "color": "#859900" },
          "property": { "color": "#268bd2" },
          "punctuation": { "color": "#839496" },
          "punctuation.list_marker": { "color": "#cb4b16" },
          "string": { "color": "#2aa198" },
          "tag": { "color": "#268bd2" },
          "text.literal": { "color": "#2aa198" },
          "text.code.span": { "color": "#2aa198" },
          "title": { "color": "#cb4b16", "font_weight": 700 },
          "type": { "color": "#b58900" },
          "variable": { "color": "#839496" }
        }
      }
    }
  ]
}"##;

const GRUVBOX_JSON: &str = r##"{
  "name": "Gruvbox",
  "author": "morhetz",
  "themes": [
    {
      "name": "Gruvbox Light",
      "appearance": "light",
      "style": {
        "editor.background": "#fbf1c7",
        "editor.foreground": "#3c3836",
        "editor.gutter.background": "#f2e5bc",
        "editor.active_line.background": "#ebdbb2",
        "editor.line_number": "#928374",
        "editor.active_line_number": "#3c3836",
        "editor.invisible": "#bdae93",
        "error": "#9d0006",
        "warning": "#b57614",
        "info": "#076678",
        "success": "#79740e",
        "hint": "#427b58",
        "syntax": {
          "comment": { "color": "#928374", "font_style": "italic" },
          "constant": { "color": "#8f3f71" },
          "emphasis": { "color": "#3c3836", "font_style": "italic" },
          "emphasis.strong": { "color": "#3c3836", "font_weight": 700 },
          "function": { "color": "#79740e" },
          "keyword": { "color": "#9d0006" },
          "link_text": { "color": "#076678" },
          "link_uri": { "color": "#427b58", "font_style": "italic" },
          "number": { "color": "#8f3f71" },
          "operator": { "color": "#af3a03" },
          "property": { "color": "#076678" },
          "punctuation": { "color": "#504945" },
          "punctuation.list_marker": { "color": "#af3a03" },
          "string": { "color": "#79740e" },
          "tag": { "color": "#9d0006" },
          "text.literal": { "color": "#427b58" },
          "text.code.span": { "color": "#427b58" },
          "title": { "color": "#79740e", "font_weight": 700 },
          "type": { "color": "#b57614" },
          "variable": { "color": "#3c3836" }
        }
      }
    },
    {
      "name": "Gruvbox Dark",
      "appearance": "dark",
      "style": {
        "editor.background": "#282828",
        "editor.foreground": "#ebdbb2",
        "editor.gutter.background": "#282828",
        "editor.active_line.background": "#3c3836",
        "editor.line_number": "#928374",
        "editor.active_line_number": "#fabd2f",
        "editor.invisible": "#665c54",
        "error": "#fb4934",
        "warning": "#fabd2f",
        "info": "#83a598",
        "success": "#b8bb26",
        "hint": "#8ec07c",
        "syntax": {
          "comment": { "color": "#928374", "font_style": "italic" },
          "constant": { "color": "#d3869b" },
          "emphasis": { "color": "#ebdbb2", "font_style": "italic" },
          "emphasis.strong": { "color": "#ebdbb2", "font_weight": 700 },
          "function": { "color": "#b8bb26" },
          "keyword": { "color": "#fb4934" },
          "link_text": { "color": "#83a598" },
          "link_uri": { "color": "#8ec07c", "font_style": "italic" },
          "number": { "color": "#d3869b" },
          "operator": { "color": "#fe8019" },
          "property": { "color": "#83a598" },
          "punctuation": { "color": "#d5c4a1" },
          "punctuation.list_marker": { "color": "#fe8019" },
          "string": { "color": "#b8bb26" },
          "tag": { "color": "#fb4934" },
          "text.literal": { "color": "#8ec07c" },
          "text.code.span": { "color": "#8ec07c" },
          "title": { "color": "#b8bb26", "font_weight": 700 },
          "type": { "color": "#fabd2f" },
          "variable": { "color": "#ebdbb2" }
        }
      }
    }
  ]
}"##;

const TOKYO_NIGHT_JSON: &str = r##"{
  "name": "Tokyo Night",
  "author": "enkia",
  "themes": [
    {
      "name": "Tokyo Night Light",
      "appearance": "light",
      "style": {
        "editor.background": "#d5d6db",
        "editor.foreground": "#343b58",
        "editor.gutter.background": "#d5d6db",
        "editor.active_line.background": "#cbccd1",
        "editor.line_number": "#9699a3",
        "editor.active_line_number": "#343b58",
        "editor.invisible": "#9699a3",
        "error": "#8c4351",
        "warning": "#8f5e15",
        "info": "#2959aa",
        "success": "#385f0d",
        "hint": "#006c86",
        "syntax": {
          "comment": { "color": "#9699a3", "font_style": "italic" },
          "constant": { "color": "#965027" },
          "emphasis": { "color": "#343b58", "font_style": "italic" },
          "emphasis.strong": { "color": "#343b58", "font_weight": 700 },
          "function": { "color": "#2959aa" },
          "keyword": { "color": "#5a3e8e" },
          "link_text": { "color": "#006c86" },
          "link_uri": { "color": "#2959aa", "font_style": "italic" },
          "number": { "color": "#965027" },
          "operator": { "color": "#006c86" },
          "property": { "color": "#385f0d" },
          "punctuation": { "color": "#565a6e" },
          "punctuation.list_marker": { "color": "#965027" },
          "string": { "color": "#385f0d" },
          "tag": { "color": "#2959aa" },
          "text.literal": { "color": "#385f0d" },
          "text.code.span": { "color": "#385f0d" },
          "title": { "color": "#2959aa", "font_weight": 700 },
          "type": { "color": "#0f4b6e" },
          "variable": { "color": "#343b58" }
        }
      }
    },
    {
      "name": "Tokyo Night",
      "appearance": "dark",
      "style": {
        "editor.background": "#1a1b26",
        "editor.foreground": "#a9b1d6",
        "editor.gutter.background": "#1a1b26",
        "editor.active_line.background": "#292e42",
        "editor.line_number": "#3b4261",
        "editor.active_line_number": "#737aa2",
        "editor.invisible": "#3b4261",
        "error": "#f7768e",
        "warning": "#e0af68",
        "info": "#7aa2f7",
        "success": "#9ece6a",
        "hint": "#1abc9c",
        "syntax": {
          "comment": { "color": "#565f89", "font_style": "italic" },
          "constant": { "color": "#ff9e64" },
          "emphasis": { "color": "#c0caf5", "font_style": "italic" },
          "emphasis.strong": { "color": "#c0caf5", "font_weight": 700 },
          "function": { "color": "#7aa2f7" },
          "keyword": { "color": "#9d7cd8" },
          "link_text": { "color": "#73daca" },
          "link_uri": { "color": "#7aa2f7", "font_style": "italic" },
          "number": { "color": "#ff9e64" },
          "operator": { "color": "#89ddff" },
          "property": { "color": "#73daca" },
          "punctuation": { "color": "#a9b1d6" },
          "punctuation.list_marker": { "color": "#ff9e64" },
          "string": { "color": "#9ece6a" },
          "tag": { "color": "#7aa2f7" },
          "text.literal": { "color": "#9ece6a" },
          "text.code.span": { "color": "#9ece6a" },
          "title": { "color": "#7aa2f7", "font_weight": 700 },
          "type": { "color": "#2ac3de" },
          "variable": { "color": "#c0caf5" }
        }
      }
    }
  ]
}"##;

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::input::HighlightStyleResolver as _;

    #[test]
    fn all_bundled_zed_presets_parse_and_resolve_markdown_tokens() {
        let required_tokens = [
            "title",
            "emphasis.strong",
            "emphasis",
            "comment",
            "text.literal",
            "string",
            "keyword",
            "punctuation.list_marker",
            "link_text",
            "link_uri",
            "property",
            "punctuation",
        ];

        for preset in presets() {
            for is_dark in [false, true] {
                let theme = highlight_theme_for(preset.id, is_dark);
                assert_eq!(theme.appearance.is_dark(), is_dark, "{}", preset.id);
                if preset.id != DEFAULT_SCHEME_ID {
                    assert!(
                        theme.style.editor_background.is_some(),
                        "{} (dark={is_dark}) missing editor.background",
                        preset.id
                    );
                    assert!(
                        theme.style.editor_gutter_background.is_some(),
                        "{} (dark={is_dark}) missing editor.gutter.background",
                        preset.id
                    );
                    for token in required_tokens {
                        assert!(
                            theme.style(token).is_some(),
                            "{} (dark={is_dark}) missing syntax token {token}",
                            preset.id
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn unknown_scheme_id_falls_back_to_default() {
        assert_eq!(
            highlight_theme_for("nonexistent", false).name,
            HighlightTheme::default_light().name
        );
        assert_eq!(
            highlight_theme_for("nonexistent", true).name,
            HighlightTheme::default_dark().name
        );
    }
}
