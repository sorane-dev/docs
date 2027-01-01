// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Vector Unicode/Japanese PDF classification banner overlay renderer.
//!
//! Renders top-right rounded-pill classification badges and bottom-centered
//! distribution/handling footers onto transparent PDF pages using `krilla` with
//! automatically subsetted embedded Type0/CID fonts and `/ToUnicode` CMaps.
//! The resulting overlay PDF is imported as reusable Form XObjects by
//! [`ibis_pdf::page_ops::apply_classification_overlay_pdf`].

/// Rendered overlay PDF ready to be stamped onto target pages.
#[derive(Clone, Debug)]
pub(crate) struct RenderedOverlayPdf {
    pub pdf_bytes: Vec<u8>,
    pub font_family: String,
}

/// Visual styling and text parameters for [`render_classification_overlay_pdf`].
#[cfg_attr(target_family = "wasm", allow(dead_code))]
#[derive(Clone, Debug)]
pub(crate) struct OverlayBannerSpec<'a> {
    pub header_text: Option<&'a str>,
    pub footer_text: Option<&'a str>,
    pub badge_bg: [u8; 3],
    pub badge_fg: [u8; 3],
    pub font_size_pt: f32,
}

#[cfg(feature = "form-pdf")]
mod imp {
    #[cfg(not(target_family = "wasm"))]
    use std::sync::OnceLock;
    use std::sync::{Arc, RwLock};

    #[cfg(not(target_family = "wasm"))]
    use fontdb::{Database, Family, Query, Weight};
    use krilla::Document;
    use krilla::color::rgb;
    use krilla::geom::{Path, PathBuilder, Point};
    use krilla::num::NormalizedF32;
    use krilla::page::PageSettings;
    use krilla::paint::{Fill, Stroke};
    use krilla::text::{Font, TextDirection};

    use super::{OverlayBannerSpec, RenderedOverlayPdf};

    struct CachedFont {
        family: String,
        bytes: Arc<Vec<u8>>,
        index: u32,
        hr_font: harfrust::Font,
    }

    static REGISTERED_FONTS: RwLock<Vec<Arc<CachedFont>>> = RwLock::new(Vec::new());

    const CJK_PROBE: &str = "秘密極秘取扱注意第条号";

    #[cfg(not(target_family = "wasm"))]
    const PREFERRED_CJK_SANS: &[&str] = &[
        "BIZ UDPGothic",
        "Hiragino Sans",
        "Hiragino Kaku Gothic ProN",
        "Yu Gothic",
        "YuGothic",
        "Meiryo",
        "Noto Sans CJK JP",
        "Noto Sans JP",
        "IPAexGothic",
        "IPAPGothic",
        "IPAGothic",
        "TakaoPGothic",
        "WenQuanYi Zen Hei",
    ];

    fn validate_font_candidate(family_name: String, bytes: Vec<u8>, index: u32) -> Option<(Arc<CachedFont>, bool)> {
        let arc_bytes = Arc::new(bytes);
        let hr_font = harfrust::Font::new(harfrust::font::Blob::Shared(arc_bytes.clone()), index)?;
        if let Ok(os2) = skrifa::raw::TableProvider::os2(&hr_font.tables()) {
            let fs_type = os2.fs_type();
            let restricted = (fs_type & 0x000F) == 0x0002;
            let no_subsetting = (fs_type & 0x0100) != 0;
            let bitmap_only = (fs_type & 0x0200) != 0;
            if restricted || no_subsetting || bitmap_only {
                return None;
            }
        }
        let covers_cjk = face_covers_text(&hr_font, CJK_PROBE);
        // Verify krilla accepts this font face/index before caching.
        Font::new(arc_bytes.clone().into(), index)?;
        Some((
            Arc::new(CachedFont {
                family: family_name,
                bytes: arc_bytes,
                index,
                hr_font,
            }),
            covers_cjk,
        ))
    }

    /// Register an in-memory TTF/OTF/TTC font face for PDF banner & FOI overlay rendering.
    /// Returns `true` if the font face is valid and embeddable by `krilla`.
    pub fn register_pdf_banner_font(family: impl Into<String>, bytes: Vec<u8>, index: u32) -> bool {
        let family = family.into();
        let byte_len = bytes.len();
        if let Ok(guard) = REGISTERED_FONTS.read()
            && guard.iter().any(|f| f.family == family && f.bytes.len() == byte_len && f.index == index)
        {
            return true;
        }
        let Some((cached, covers_cjk)) = validate_font_candidate(family, bytes, index) else {
            return false;
        };
        let Ok(mut guard) = REGISTERED_FONTS.write() else {
            return false;
        };
        if guard.iter().any(|f| f.family == cached.family && f.bytes.len() == byte_len && f.index == index) {
            return true;
        }
        if covers_cjk {
            guard.insert(0, cached);
        } else {
            guard.push(cached);
        }
        true
    }

    /// Whether a CJK-capable font is available for Japanese PDF classification banners and FOI reason labels.
    pub fn has_cjk_pdf_banner_font() -> bool {
        pick_font_for_text(CJK_PROBE).is_some()
    }

    #[cfg(not(target_family = "wasm"))]
    fn load_candidate_fonts() -> &'static [Arc<CachedFont>] {
        static CACHE: OnceLock<Vec<Arc<CachedFont>>> = OnceLock::new();
        CACHE.get_or_init(|| {
            let mut db = Database::new();
            db.load_system_fonts();
            #[cfg(target_os = "android")]
            db.load_fonts_dir("/system/fonts");

            let mut out = Vec::new();
            let mut seen = std::collections::HashSet::new();

            let mut try_query = |family: Family<'_>, weight: Weight| -> Option<Arc<CachedFont>> {
                let id = db.query(&Query {
                    families: &[family],
                    weight,
                    ..Default::default()
                })?;
                if !seen.insert(id) {
                    return None;
                }
                let info = db.face(id)?;
                let family_name = info
                    .families
                    .first()
                    .map(|(n, _)| n.clone())
                    .unwrap_or_else(|| "UnicodeSans".to_string());
                db.with_face_data(id, |data, index| {
                    validate_font_candidate(family_name, data.to_vec(), index).map(|(cf, _)| cf)
                })?
            };

            for name in PREFERRED_CJK_SANS {
                if let Some(cf) = try_query(Family::Name(name), Weight::BOLD) {
                    out.push(cf);
                }
                if let Some(cf) = try_query(Family::Name(name), Weight::NORMAL) {
                    out.push(cf);
                }
                if out.len() >= 4 {
                    break;
                }
            }
            if out.is_empty() {
                if let Some(cf) = try_query(Family::SansSerif, Weight::BOLD) {
                    out.push(cf);
                }
                if let Some(cf) = try_query(Family::SansSerif, Weight::NORMAL) {
                    out.push(cf);
                }
            }
            out
        })
    }

    fn face_covers_text(font: &harfrust::Font, text: &str) -> bool {
        let shaper = harfrust::ShaperFont::new(font);
        let mut buf = harfrust::Buffer::new();
        buf.push_str(text);
        buf.guess_segment_properties();
        if harfrust::shape(&shaper, &mut buf, harfrust::ShapeOptions::new()).is_err() {
            return false;
        }
        !buf
            .glyph_infos()
            .iter()
            .any(|g| g.glyph_id == 0)
    }

    fn pick_font_for_text(combined_text: &str) -> Option<Arc<CachedFont>> {
        let non_ws: String = combined_text
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if let Ok(guard) = REGISTERED_FONTS.read() {
            for cand in guard.iter() {
                if non_ws.is_empty() || face_covers_text(&cand.hr_font, &non_ws) {
                    return Some(Arc::clone(cand));
                }
            }
        }
        #[cfg(not(target_family = "wasm"))]
        for cand in load_candidate_fonts() {
            if non_ws.is_empty() || face_covers_text(&cand.hr_font, &non_ws) {
                return Some(Arc::clone(cand));
            }
        }
        None
    }

    fn measure_text_width(font: &harfrust::Font, text: &str, font_size: f32) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let shaper = harfrust::ShaperFont::new(font);
        let mut buf = harfrust::Buffer::new();
        buf.push_str(text);
        buf.guess_segment_properties();
        if harfrust::shape(&shaper, &mut buf, harfrust::ShapeOptions::new()).is_err() {
            return 0.0;
        }
        let units: f32 = buf
            .glyph_positions()
            .iter()
            .map(|p| p.x_advance as f32)
            .sum();
        units * (font_size / font.units_per_em().max(1) as f32)
    }

    /// Shrink font size down to `min_size` to fit `max_width`; if still wider,
    /// truncate with `…` (when supported by the font) or `...`.
    fn fit_single_line(
        face: &harfrust::Font,
        text: &str,
        base_size: f32,
        min_size: f32,
        max_width: f32,
    ) -> (String, f32, f32) {
        let w0 = measure_text_width(face, text, base_size);
        if w0 <= max_width || max_width <= 20.0 {
            return (text.to_string(), base_size, w0);
        }
        let scaled = (base_size * (max_width / w0)).max(min_size);
        let w1 = measure_text_width(face, text, scaled);
        if w1 <= max_width {
            return (text.to_string(), scaled, w1);
        }
        let ellipsis = if face_covers_text(face, "…") {
            "…"
        } else {
            "..."
        };
        let chars: Vec<char> = text.chars().collect();
        let mut lo = 0usize;
        let mut hi = chars.len();
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let mut candidate: String = chars[..mid].iter().collect();
            candidate.push_str(ellipsis);
            if measure_text_width(face, &candidate, min_size) <= max_width {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let mut final_str: String = chars[..lo].iter().collect();
        final_str.push_str(ellipsis);
        let final_w = measure_text_width(face, &final_str, min_size);
        (final_str, min_size, final_w)
    }

    fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
        let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
        let k = r * 0.552_284_75;
        let x0 = x;
        let y0 = y;
        let x1 = x + w;
        let y1 = y + h;

        let mut pb = PathBuilder::new();
        pb.move_to(x0 + r, y0);
        pb.line_to(x1 - r, y0);
        pb.cubic_to(x1 - r + k, y0, x1, y0 + r - k, x1, y0 + r);
        pb.line_to(x1, y1 - r);
        pb.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
        pb.line_to(x0 + r, y1);
        pb.cubic_to(x0 + r - k, y1, x0, y1 - r + k, x0, y1 - r);
        pb.line_to(x0, y0 + r);
        pb.cubic_to(x0, y0 + r - k, x0 + r - k, y0, x0 + r, y0);
        pb.close();
        pb.finish()
    }

    /// Pick a readable footer text color: use `badge_bg` unless it is too bright
    /// (e.g. yellow TLP:AMBER), in which case darken to legible slate.
    fn readable_footer_rgb(bg: [u8; 3]) -> [u8; 3] {
        let luma = 0.299 * bg[0] as f32 + 0.587 * bg[1] as f32 + 0.114 * bg[2] as f32;
        if luma > 165.0 {
            [0x37, 0x41, 0x51]
        } else {
            bg
        }
    }

    pub(crate) fn render_classification_overlay_pdf(
        page_sizes: &[(f32, f32)],
        spec: &OverlayBannerSpec<'_>,
    ) -> Result<Option<RenderedOverlayPdf>, String> {
        if page_sizes.is_empty() {
            return Ok(None);
        }
        let header = spec.header_text.map(str::trim).filter(|s| !s.is_empty());
        let footer = spec.footer_text.map(str::trim).filter(|s| !s.is_empty());
        if header.is_none() && footer.is_none() {
            return Ok(None);
        }

        let mut combined = String::new();
        if let Some(h) = header {
            combined.push_str(h);
        }
        if let Some(f) = footer {
            combined.push_str(f);
        }

        let Some(cached) = pick_font_for_text(&combined) else {
            return Ok(None);
        };
        let face = &cached.hr_font;
        let font = Font::new(cached.bytes.clone().into(), cached.index)
            .ok_or_else(|| "failed to construct krilla font".to_string())?;

        let base_size = spec.font_size_pt.clamp(6.5, 16.0);
        let footer_base_size = (base_size - 0.5).clamp(6.0, 13.0);
        let upem = face.units_per_em().max(1) as f32;
        let hhea = face.metrics().hhea_line.unwrap_or_default();
        let asc_ratio = (hhea.ascender.to_f32() / upem).clamp(0.6, 1.1);
        let desc_ratio = ((-hhea.descender.to_f32()) / upem).clamp(0.1, 0.4);

        let mut doc = Document::new();
        for &(raw_w, raw_h) in page_sizes {
            let page_w = raw_w.max(100.0);
            let page_h = raw_h.max(100.0);
            let settings = PageSettings::from_wh(page_w, page_h)
                .ok_or_else(|| "invalid PDF page size for classification overlay".to_string())?;
            let mut page = doc.start_page_with(settings);
            let mut surface = page.surface();

            if let Some(hdr) = header {
                let pad_x = 8.0_f32;
                let pad_y = 3.0_f32;
                let max_text_w = (page_w - 28.0 - pad_x * 2.0).max(40.0);
                let (fitted, size, text_w) =
                    fit_single_line(&face, hdr, base_size, 6.0, max_text_w);
                let text_h = size * (asc_ratio + desc_ratio);
                let pill_w = text_w + pad_x * 2.0;
                let pill_h = (text_h + pad_y * 2.0).max(size + 6.0);
                let pill_x = (page_w - pill_w - 14.0).max(14.0);
                let pill_y = 8.0_f32;

                if let Some(path) =
                    rounded_rect_path(pill_x, pill_y, pill_w, pill_h, pill_h * 0.32)
                {
                    surface.set_fill(Some(Fill {
                        paint: rgb::Color::new(
                            spec.badge_bg[0],
                            spec.badge_bg[1],
                            spec.badge_bg[2],
                        )
                        .into(),
                        ..Default::default()
                    }));
                    surface.set_stroke(None);
                    surface.draw_path(&path);
                }

                let baseline_y = pill_y + (pill_h - text_h) * 0.5 + size * asc_ratio;
                surface.set_fill(Some(Fill {
                    paint: rgb::Color::new(
                        spec.badge_fg[0],
                        spec.badge_fg[1],
                        spec.badge_fg[2],
                    )
                    .into(),
                    ..Default::default()
                }));
                surface.set_stroke(None);
                surface.draw_text(
                    Point::from_xy(pill_x + pad_x, baseline_y),
                    font.clone(),
                    size,
                    &fitted,
                    false,
                    TextDirection::Auto,
                );
            }

            if let Some(ftr) = footer {
                let max_text_w = (page_w - 28.0).max(40.0);
                let (fitted, size, text_w) =
                    fit_single_line(&face, ftr, footer_base_size, 5.5, max_text_w);
                let baseline_y = (page_h - 10.0).max(20.0);
                let rule_y = baseline_y - size * asc_ratio - 3.5;

                // Subtle divider rule above footer text.
                let mut rule_pb = PathBuilder::new();
                rule_pb.move_to(14.0, rule_y);
                rule_pb.line_to((page_w - 14.0).max(15.0), rule_y);
                if let Some(rule_path) = rule_pb.finish() {
                    surface.set_fill(None);
                    surface.set_stroke(Some(Stroke {
                        paint: rgb::Color::new(0xD1, 0xD5, 0xDB).into(),
                        width: 0.4,
                        ..Default::default()
                    }));
                    surface.draw_path(&rule_path);
                }

                let frgb = readable_footer_rgb(spec.badge_bg);
                let tx = ((page_w - text_w) * 0.5).max(14.0);
                surface.set_fill(Some(Fill {
                    paint: rgb::Color::new(frgb[0], frgb[1], frgb[2]).into(),
                    ..Default::default()
                }));
                surface.set_stroke(None);
                surface.draw_text(
                    Point::from_xy(tx, baseline_y),
                    font.clone(),
                    size,
                    &fitted,
                    false,
                    TextDirection::Auto,
                );
            }

            surface.finish();
            page.finish();
        }

        let pdf_bytes = doc
            .finish()
            .map_err(|e| format!("failed to build Unicode PDF classification overlay: {e:?}"))?;
        Ok(Some(RenderedOverlayPdf {
            pdf_bytes,
            font_family: cached.family.clone(),
        }))
    }

    pub(crate) fn render_redaction_reason_overlay_pdf(
        pages: &[(f32, f32, Vec<super::RedactionLabelBox>)],
    ) -> Result<Option<RenderedOverlayPdf>, String> {
        if pages.is_empty() {
            return Ok(None);
        }
        let mut combined = String::new();
        for (_, _, boxes) in pages {
            for b in boxes {
                combined.push_str(b.label.trim());
            }
        }
        if combined.is_empty() {
            return Ok(None);
        }

        let Some(cached) = pick_font_for_text(&combined) else {
            return Ok(None);
        };
        let face = &cached.hr_font;
        let font = Font::new(cached.bytes.clone().into(), cached.index)
            .ok_or_else(|| "failed to construct krilla font".to_string())?;

        let upem = face.units_per_em().max(1) as f32;
        let hhea = face.metrics().hhea_line.unwrap_or_default();
        let asc_ratio = (hhea.ascender.to_f32() / upem).clamp(0.6, 1.1);
        let desc_ratio = ((-hhea.descender.to_f32()) / upem).clamp(0.1, 0.4);

        let mut doc = Document::new();
        for (raw_w, raw_h, boxes) in pages {
            let page_w = raw_w.max(100.0);
            let page_h = raw_h.max(100.0);
            let settings = PageSettings::from_wh(page_w, page_h)
                .ok_or_else(|| "invalid PDF page size for redaction label overlay".to_string())?;
            let mut page = doc.start_page_with(settings);
            let mut surface = page.surface();
            surface.set_fill(Some(Fill {
                paint: rgb::Color::new(0xFF, 0xFF, 0xFF).into(),
                ..Default::default()
            }));
            surface.set_stroke(None);

            for b in boxes {
                let text = b.label.trim();
                if text.is_empty() {
                    continue;
                }
                let bw = (b.x1 - b.x0).max(1.0);
                let bh = (b.y1 - b.y0).max(1.0);
                if bw < 8.0 || bh < 5.0 {
                    continue;
                }
                let pad_x = (bw * 0.08).clamp(1.0, 4.0);
                let max_w = (bw - pad_x * 2.0).max(4.0);
                let base_size = (bh * 0.62).clamp(4.5, 9.5);
                let min_size = (base_size * 0.65).clamp(4.0, base_size);
                let (fitted, size, text_w) =
                    fit_single_line(&face, text, base_size, min_size, max_w);
                if text_w > bw {
                    continue;
                }
                let text_h = size * (asc_ratio + desc_ratio);
                let tx = b.x0 + ((bw - text_w) * 0.5).max(0.5);
                let baseline_y = b.y0 + (bh - text_h) * 0.5 + size * asc_ratio;
                surface.draw_text(
                    Point::from_xy(tx, baseline_y),
                    font.clone(),
                    size,
                    &fitted,
                    false,
                    TextDirection::Auto,
                );
            }

            surface.finish();
            page.finish();
        }

        let pdf_bytes = doc
            .finish()
            .map_err(|e| format!("failed to build redaction reason overlay PDF: {e:?}"))?;
        Ok(Some(RenderedOverlayPdf {
            pdf_bytes,
            font_family: cached.family.clone(),
        }))
    }

    /// Render a non-destructive approval review overlay: translucent crimson fill +
    /// crisp red border + small white-on-red reason pill badge so approvers can
    /// read the original content underneath before final surgical black-out.
    pub(crate) fn render_foi_review_overlay_pdf(
        pages: &[(f32, f32, Vec<super::RedactionLabelBox>)],
        header_banner: Option<&str>,
    ) -> Result<Option<RenderedOverlayPdf>, String> {
        if pages.is_empty() {
            return Ok(None);
        }
        let header = header_banner.map(str::trim).filter(|s| !s.is_empty());
        let mut combined = String::new();
        if let Some(h) = header {
            combined.push_str(h);
        }
        for (_, _, boxes) in pages {
            for b in boxes {
                combined.push_str(b.label.trim());
            }
        }
        if combined.is_empty() {
            combined.push_str("REVIEW");
        }

        let cached_opt = pick_font_for_text(&combined);
        let font_resources = cached_opt.as_ref().and_then(|cached| {
            let face = &cached.hr_font;
            let font = Font::new(cached.bytes.clone().into(), cached.index)?;
            let upem = face.units_per_em().max(1) as f32;
            let hhea = face.metrics().hhea_line.unwrap_or_default();
            let asc_ratio = (hhea.ascender.to_f32() / upem).clamp(0.6, 1.1);
            let desc_ratio = ((-hhea.descender.to_f32()) / upem).clamp(0.1, 0.4);
            Some((cached.family.as_str(), face, font, asc_ratio, desc_ratio))
        });

        let fill_opacity = NormalizedF32::new(0.24).unwrap_or(NormalizedF32::ONE);
        let border_opacity = NormalizedF32::new(0.92).unwrap_or(NormalizedF32::ONE);

        let mut doc = Document::new();
        for (raw_w, raw_h, boxes) in pages {
            let page_w = raw_w.max(100.0);
            let page_h = raw_h.max(100.0);
            let settings = PageSettings::from_wh(page_w, page_h)
                .ok_or_else(|| "invalid PDF page size for FOI review overlay".to_string())?;
            let mut page = doc.start_page_with(settings);
            let mut surface = page.surface();

            // 1. Optional top crimson review-only banner so the draft cannot be
            //    mistaken for a final disclosed copy.
            if let (Some(hdr), Some((_, face, font, asc_ratio, desc_ratio))) =
                (header, font_resources.as_ref())
            {
                let pad_x = 8.0_f32;
                let pad_y = 2.8_f32;
                let max_text_w = (page_w - 28.0 - pad_x * 2.0).max(40.0);
                let (fitted, size, text_w) = fit_single_line(face, hdr, 8.5, 5.5, max_text_w);
                let text_h = size * (asc_ratio + desc_ratio);
                let pill_w = text_w + pad_x * 2.0;
                let pill_h = (text_h + pad_y * 2.0).max(size + 5.0);
                let pill_x = ((page_w - pill_w) * 0.5).max(14.0);
                let pill_y = 6.0_f32;

                if let Some(path) =
                    rounded_rect_path(pill_x, pill_y, pill_w, pill_h, pill_h * 0.30)
                {
                    surface.set_fill(Some(Fill {
                        paint: rgb::Color::new(0xB9, 0x1C, 0x1C).into(),
                        opacity: NormalizedF32::new(0.90).unwrap_or(NormalizedF32::ONE),
                        ..Default::default()
                    }));
                    surface.set_stroke(None);
                    surface.draw_path(&path);
                }

                let baseline_y = pill_y + (pill_h - text_h) * 0.5 + size * asc_ratio;
                surface.set_fill(Some(Fill {
                    paint: rgb::Color::new(0xFF, 0xFF, 0xFF).into(),
                    ..Default::default()
                }));
                surface.set_stroke(None);
                surface.draw_text(
                    Point::from_xy(pill_x + pad_x, baseline_y),
                    font.clone(),
                    size,
                    &fitted,
                    false,
                    TextDirection::Auto,
                );
            }

            // 2. Translucent red boxes + solid red outlines + crisp reason tag pills.
            for b in boxes {
                let bw = (b.x1 - b.x0).max(1.0);
                let bh = (b.y1 - b.y0).max(1.0);
                let mut pb = PathBuilder::new();
                pb.move_to(b.x0, b.y0);
                pb.line_to(b.x0 + bw, b.y0);
                pb.line_to(b.x0 + bw, b.y0 + bh);
                pb.line_to(b.x0, b.y0 + bh);
                pb.close();
                if let Some(rect_path) = pb.finish() {
                    surface.set_fill(Some(Fill {
                        paint: rgb::Color::new(0xDC, 0x26, 0x26).into(),
                        opacity: fill_opacity,
                        ..Default::default()
                    }));
                    surface.set_stroke(Some(Stroke {
                        paint: rgb::Color::new(0xB9, 0x1C, 0x1C).into(),
                        opacity: border_opacity,
                        width: 1.2,
                        ..Default::default()
                    }));
                    surface.draw_path(&rect_path);
                }

                let label = b.label.trim();
                if !label.is_empty()
                    && let Some((_, face, font, asc_ratio, desc_ratio)) = font_resources.as_ref()
                {
                    let pad_x = 3.0_f32;
                    let pad_y = 1.2_f32;
                    let max_w = (page_w - b.x0 - 8.0).clamp(24.0, 140.0);
                    let (fitted, size, text_w) = fit_single_line(face, label, 6.5, 4.5, max_w);
                    let text_h = size * (asc_ratio + desc_ratio);
                    let pill_w = text_w + pad_x * 2.0;
                    let pill_h = (text_h + pad_y * 2.0).max(size + 2.5);
                    let pill_x = b.x0.clamp(2.0, (page_w - pill_w - 2.0).max(2.0));
                    let pill_y = if b.y0 >= pill_h + 22.0 {
                        b.y0 - pill_h - 1.0
                    } else {
                        (b.y0 + bh + 1.0).min((page_h - pill_h - 2.0).max(2.0))
                    };

                    if let Some(pill_path) = rounded_rect_path(pill_x, pill_y, pill_w, pill_h, 2.0)
                    {
                        surface.set_fill(Some(Fill {
                            paint: rgb::Color::new(0x99, 0x1B, 0x1B).into(),
                            opacity: NormalizedF32::new(0.92).unwrap_or(NormalizedF32::ONE),
                            ..Default::default()
                        }));
                        surface.set_stroke(None);
                        surface.draw_path(&pill_path);
                    }

                    let baseline_y = pill_y + (pill_h - text_h) * 0.5 + size * asc_ratio;
                    surface.set_fill(Some(Fill {
                        paint: rgb::Color::new(0xFF, 0xFF, 0xFF).into(),
                        ..Default::default()
                    }));
                    surface.set_stroke(None);
                    surface.draw_text(
                        Point::from_xy(pill_x + pad_x, baseline_y),
                        font.clone(),
                        size,
                        &fitted,
                        false,
                        TextDirection::Auto,
                    );
                }
            }

            surface.finish();
            page.finish();
        }

        let pdf_bytes = doc
            .finish()
            .map_err(|e| format!("failed to build FOI review preview overlay PDF: {e:?}"))?;
        Ok(Some(RenderedOverlayPdf {
            pdf_bytes,
            font_family: font_resources
                .map(|(family, _, _, _, _)| family.to_string())
                .unwrap_or_else(|| "VectorOnly".to_string()),
        }))
    }
}

#[cfg(not(feature = "form-pdf"))]
mod imp {
    use super::{OverlayBannerSpec, RedactionLabelBox, RenderedOverlayPdf};

    pub fn register_pdf_banner_font(_family: impl Into<String>, _bytes: Vec<u8>, _index: u32) -> bool {
        false
    }

    pub fn has_cjk_pdf_banner_font() -> bool {
        false
    }

    pub(crate) fn render_classification_overlay_pdf(
        _page_sizes: &[(f32, f32)],
        _spec: &OverlayBannerSpec<'_>,
    ) -> Result<Option<RenderedOverlayPdf>, String> {
        Ok(None)
    }

    pub(crate) fn render_redaction_reason_overlay_pdf(
        _pages: &[(f32, f32, Vec<RedactionLabelBox>)],
    ) -> Result<Option<RenderedOverlayPdf>, String> {
        Ok(None)
    }

    pub(crate) fn render_foi_review_overlay_pdf(
        _pages: &[(f32, f32, Vec<RedactionLabelBox>)],
        _header_banner: Option<&str>,
    ) -> Result<Option<RenderedOverlayPdf>, String> {
        Ok(None)
    }
}

/// Top-down visual-space bounding box and white reason label rendered inside a
/// black FOI redaction box.
#[derive(Clone, Debug)]
pub(crate) struct RedactionLabelBox {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub label: String,
}

pub use imp::{has_cjk_pdf_banner_font, register_pdf_banner_font};
pub(crate) use imp::{
    render_classification_overlay_pdf, render_foi_review_overlay_pdf,
    render_redaction_reason_overlay_pdf,
};

#[cfg(all(test, feature = "form-pdf"))]
mod tests {
    use super::*;

    const TEST_FONT: &[u8] = include_bytes!("../../ibis-office-app/fonts/IBMPlexSans-Regular.ttf");

    #[test]
    fn runtime_registered_font_renders_classification_and_foi_overlays() {
        assert!(!register_pdf_banner_font("InvalidFont", b"not-a-font".to_vec(), 0));
        assert!(register_pdf_banner_font("IBM Plex Sans", TEST_FONT.to_vec(), 0));

        let spec = OverlayBannerSpec {
            header_text: Some("TLP:RED // RESTRICTED"),
            footer_text: Some("Internal Distribution Only"),
            badge_bg: [0xDC, 0x26, 0x26],
            badge_fg: [0xFF, 0xFF, 0xFF],
            font_size_pt: 9.0,
        };
        let classification = render_classification_overlay_pdf(&[(595.0, 842.0)], &spec)
            .expect("render classification overlay")
            .expect("font available");
        assert!(classification.pdf_bytes.starts_with(b"%PDF-"));
        assert!(!classification.font_family.is_empty());

        let boxes = vec![RedactionLabelBox {
            x0: 72.0,
            y0: 120.0,
            x1: 240.0,
            y1: 142.0,
            label: "FOI Art.5-1".to_string(),
        }];
        let redaction = render_redaction_reason_overlay_pdf(&[(595.0, 842.0, boxes.clone())])
            .expect("render redaction reason overlay")
            .expect("font available");
        assert!(redaction.pdf_bytes.starts_with(b"%PDF-"));

        let review = render_foi_review_overlay_pdf(&[(595.0, 842.0, boxes)], Some("REVIEW DRAFT"))
            .expect("render FOI review overlay")
            .expect("overlay generated");
        assert!(review.pdf_bytes.starts_with(b"%PDF-"));
    }
}
