// SPDX-License-Identifier: AGPL-3.0-only

use std::sync::OnceLock;

use turbo_dom_layout::text::FontRegistry;
use turbo_dom_raster::{ScreenshotOptions, Viewport, screenshot_png_with_options};

pub(super) const SOURCE_MARKER: &str = "__browser_html__";

/// `window` is the existing alias for `browser`. Only an explicit second
/// word of `html` opts into HTML rendering.
pub(super) fn arguments(info: &str) -> Option<impl Iterator<Item = &str>> {
    let mut words = info.split_ascii_whitespace();
    let fence = words.next()?;
    let mode = words.next()?;
    ((fence.eq_ignore_ascii_case("browser") || fence.eq_ignore_ascii_case("window"))
        && mode.eq_ignore_ascii_case("html"))
    .then_some(words)
}

fn parse_options<'a>(args: impl Iterator<Item = &'a str>) -> Option<(Viewport, bool)> {
    let mut width = None;
    let mut height = None;
    let mut annotate = false;
    for arg in args {
        if arg.eq_ignore_ascii_case("annotate") {
            annotate = true;
            continue;
        }
        let (key, value) = arg.split_once('=')?;
        if key.eq_ignore_ascii_case("annotate") {
            annotate = match value.to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" => true,
                "false" | "0" | "no" => false,
                _ => return None,
            };
            continue;
        }
        let (slot, range) = match key {
            "width" => (&mut width, 160..=1600),
            "height" => (&mut height, 120..=1200),
            _ => return None,
        };
        let pixels = value.parse().ok()?;
        if !range.contains(&pixels) || slot.replace(pixels).is_some() {
            return None;
        }
    }
    Some((
        Viewport {
            width: width.unwrap_or(720),
            height: height.unwrap_or(480),
        },
        annotate,
    ))
}

/// Extracts all `data-spec-id="..."` values in document order from a `browser html` block
/// so `spec_diagnose` can cross-check visual UI elements against `ui-spec` item tables.
pub(crate) fn extract_browser_spec_ids(source: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut rest = source;
    while let Some(pos) = rest.find("data-spec-id=") {
        let after = &rest[pos + "data-spec-id=".len()..];
        let (val, next_rest) = if let Some(quoted) = after.strip_prefix('"') {
            if let Some(end) = quoted.find('"') {
                (&quoted[..end], &quoted[end + 1..])
            } else {
                break;
            }
        } else if let Some(quoted) = after.strip_prefix('\'') {
            if let Some(end) = quoted.find('\'') {
                (&quoted[..end], &quoted[end + 1..])
            } else {
                break;
            }
        } else {
            let end = after
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                .unwrap_or(after.len());
            (&after[..end], &after[end..])
        };
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            ids.push(trimmed.to_owned());
        }
        rest = next_rest;
    }
    ids
}

/// Injects crisp inline callout pins right after every HTML element carrying `data-spec-id="..."`
/// when `annotate=true` is enabled on a `browser html` fence.
fn annotate_spec_ids(source: &str) -> String {
    let mut out = String::with_capacity(source.len() + 256);
    let mut rest = source;
    while let Some(pos) = rest.find("data-spec-id=") {
        let after = &rest[pos + "data-spec-id=".len()..];
        let (val, val_end_in_rest) = if let Some(quoted) = after.strip_prefix('"') {
            if let Some(end) = quoted.find('"') {
                (&quoted[..end], pos + "data-spec-id=".len() + 1 + end + 1)
            } else {
                break;
            }
        } else if let Some(quoted) = after.strip_prefix('\'') {
            if let Some(end) = quoted.find('\'') {
                (&quoted[..end], pos + "data-spec-id=".len() + 1 + end + 1)
            } else {
                break;
            }
        } else {
            let end = after
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                .unwrap_or(after.len());
            (&after[..end], pos + "data-spec-id=".len() + end)
        };
        let Some(tag_close_rel) = rest[val_end_in_rest..].find('>') else {
            break;
        };
        let insert_at = val_end_in_rest + tag_close_rel + 1;
        out.push_str(&rest[..insert_at]);
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            let escaped = trimmed
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            out.push_str(&format!(
                "<span style=\"display:inline-block;margin-left:4px;padding:1px 6px;border-radius:999px;background:#DC2626;color:#FFFFFF;font:700 11px/1.3 sans-serif;vertical-align:top;\">{escaped}</span>"
            ));
        }
        rest = &rest[insert_at..];
    }
    out.push_str(rest);
    out
}

pub(super) fn render<'a>(
    args: impl Iterator<Item = &'a str>,
    source: &str,
) -> Result<(Vec<u8>, Viewport), &'static str> {
    let (viewport, annotate) = parse_options(args)
        .ok_or("Use width=160..1600, height=120..1200 (CSS pixels), and optional annotate=true.")?;
    // Parsing and layout run while the Markdown document is opened or edited.
    if source.len() > 64 * 1024 || source.matches('<').take(513).count() > 512 {
        return Err("The HTML is too large to preview.");
    }
    if source.trim().is_empty() {
        return Err("Enter HTML to preview the screen.");
    }

    let mut options = ScreenshotOptions::default();
    // Supply no resource resolver. The renderer uses only the given HTML/CSS,
    // inline assets and available fonts, and has no JavaScript engine.
    options.fonts = Some(preview_fonts(source));
    let rendered_source = if annotate {
        std::borrow::Cow::Owned(annotate_spec_ids(source))
    } else {
        std::borrow::Cow::Borrowed(source)
    };
    let html = format!("<!doctype html>\n{rendered_source}");
    let png = screenshot_png_with_options(&html, "", viewport, &Default::default(), &options)
        .map_err(|_| "The HTML could not be rendered.")?;
    Ok((png, viewport))
}

fn preview_fonts(source: &str) -> &'static FontRegistry {
    static BUNDLED: OnceLock<FontRegistry> = OnceLock::new();
    #[cfg(not(target_family = "wasm"))]
    if !source.is_ascii() || source.contains("&#") {
        static WITH_JAPANESE: OnceLock<FontRegistry> = OnceLock::new();
        return WITH_JAPANESE.get_or_init(|| {
            let mut fonts = BUNDLED.get_or_init(FontRegistry::new).clone();
            if let Some(face) = installed_japanese_font() {
                fonts.add(face);
            }
            fonts
        });
    }
    #[cfg(target_family = "wasm")]
    let _ = source;
    BUNDLED.get_or_init(FontRegistry::new)
}

#[cfg(not(target_family = "wasm"))]
fn installed_japanese_font() -> Option<turbo_dom_layout::text::FontFace> {
    use fontdb::{Database, Family, Query};
    use turbo_dom_layout::text::FontFace;

    // Index the installed fonts but retain the bytes of only one fallback face.
    let mut database = Database::new();
    database.load_system_fonts();
    #[cfg(target_os = "android")]
    database.load_fonts_dir("/system/fonts");
    let id = database.query(&Query {
        families: &[
            Family::Name("BIZ UDPGothic"),
            Family::Name("Hiragino Sans"),
            Family::Name("Yu Gothic"),
            Family::Name("Meiryo"),
            Family::Name("Noto Sans CJK JP"),
            Family::Name("Noto Sans JP"),
            Family::Name("IPAexGothic"),
        ],
        ..Default::default()
    })?;
    let face = database.face(id)?;
    let (family, _) = face.families.first()?;
    database.with_face_data(id, |data, index| {
        FontFace::from_bytes_index(data.to_vec(), index, family.as_str(), face.weight.0, false)
    })?
}

pub(super) fn source_parts(alt: &ibis_doc_model::AltText) -> Option<(&str, &str)> {
    let (info, source) = alt.description.split_once('\n')?;
    (alt.title == SOURCE_MARKER && !info.contains('\r') && arguments(info).is_some())
        .then_some((info, source))
}
