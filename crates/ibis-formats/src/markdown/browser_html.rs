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

fn viewport<'a>(args: impl Iterator<Item = &'a str>) -> Option<Viewport> {
    let mut width = None;
    let mut height = None;
    for arg in args {
        let (key, value) = arg.split_once('=')?;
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
    Some(Viewport {
        width: width.unwrap_or(720),
        height: height.unwrap_or(480),
    })
}

pub(super) fn render<'a>(
    args: impl Iterator<Item = &'a str>,
    source: &str,
) -> Result<(Vec<u8>, Viewport), &'static str> {
    let viewport =
        viewport(args).ok_or("Use width=160..1600 and height=120..1200 (CSS pixels).")?;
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
    let html = format!("<!doctype html>\n{source}");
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
