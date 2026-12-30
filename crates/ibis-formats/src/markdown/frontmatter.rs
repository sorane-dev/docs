// SPDX-License-Identifier: AGPL-3.0-only
use super::*;

// ============================================================================
// Frontmatter parsing
// ============================================================================

pub(super) fn frontmatter_entries(source: &str) -> impl Iterator<Item = (&str, &str)> {
    let starts = source.split_inclusive('\n').scan(0, |offset, line| {
        let start = *offset;
        *offset += line.len();
        Some((start, line))
    }).filter_map(|(start, line)| {
        if line.starts_with(char::is_whitespace) || line.starts_with('#')
            || line.strip_prefix('-').is_some_and(|rest| rest.starts_with(char::is_whitespace))
        {
            return None;
        }
        let (key, _) = line.split_once(':')?;
        Some((start, key.trim_end()))
    });
    let mut starts = starts.peekable();
    std::iter::from_fn(move || {
        let (start, key) = starts.next()?;
        let end = starts.peek().map_or(source.len(), |(start, _)| *start);
        Some((key, &source[start..end]))
    })
}

pub(super) fn extract_design_system_name(fm: &str) -> Option<String> {
    for raw_line in fm.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || raw_line.starts_with(char::is_whitespace) {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase().replace('-', "_");
            if key == "design_system" {
                return Some(unquote_yaml(v.trim()));
            }
        }
    }
    None
}

pub(super) fn is_document_frontmatter_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase().replace('-', "_");
    matches!(
        key.as_str(),
        "title" | "subtitle" | "subject" | "author" | "creator" | "keywords" | "tags" |
        "description" | "summary" | "category" | "company" | "size" | "paper" | "page" |
        "orientation" | "margin" | "margins" | "margin_top" | "margin_bottom" | "margin_left" |
        "margin_right" | "page_grid" | "page_line_pitch" | "page_char_space_4096pt" |
        "columns" | "column_separator" | "direction" | "text_direction" | "writing_mode" | "line_numbers" |
        "font" | "font_family" | "east_asian_font" | "font_size" | "style_set" |
        "paragraph_spacing" | "even_and_odd_headers" | "header" | "footer" | "watermark" |
        "page_color" | "track_changes" |
        "page.size" | "page.paper" | "page.orientation" | "page.margin" | "page.margins" |
        "page.margins.top" | "page.margins.bottom" | "page.margins.left" | "page.margins.right" |
        "margins.top" | "margins.bottom" | "margins.left" | "margins.right" |
        "page.columns" | "page.column_separator" | "page.direction" | "page.writing_mode" | "page.line_numbers" |
        "sensitivity" | "confidentiality" | "classification" | "security_classification" |
        "securityclassification" | "sensitivity_level" | "classification_profile" | "tlp" |
        "classification_tags" | "handling_tags" | "restriction_tags" | "distribution_scope" |
        "scope" | "audience" | "distribution_purpose" | "purpose" | "handling_notice" |
        "handling" | "classification_owner" | "label_owner" | "owner" |
        "classification_contact" | "contact" | "valid_until" | "label_placement" |
        "classification_placement" | "label_on_cover" | "classification_on_cover" |
        "show_label_on_cover" |
        "document_profile" | "indent_paragraphs" | "hanging_indent" | "cover" | "date" |
        "vars_file" | "vars_files" | "target" | "targets" |
        "機密区分" | "秘密度" | "機密レベル" | "分類" | "格付" | "取扱制限" |
        "配布範囲" | "配布先" | "共有範囲" | "配布目的" | "利用目的" | "目的" |
        "取扱注意" | "取扱条件" | "注意事項" | "管理部門" | "文書管理部門" |
        "担当課" | "所管課" | "所属" | "連絡先" | "問合せ先" | "有効期限" | "保管期限"
    )
}

/// Normalize a short language tag (e.g. `ja`, `en`, `zh`, `ko`, `ar`, `he`) to a BCP 47
/// language-region tag suitable for OOXML `w:lang` and `w:themeFontLang`. Tags that already
/// include a subtag (e.g. `ja-JP`, `en-US`, `zh-TW`) are preserved as written.
fn normalize_bcp47_lang(raw: &str) -> String {
    let trimmed = raw.trim().replace('_', "-");
    if trimmed.contains('-') {
        return trimmed;
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "ja" => "ja-JP".to_string(),
        "en" => "en-US".to_string(),
        "zh" => "zh-CN".to_string(),
        "ko" => "ko-KR".to_string(),
        "de" => "de-DE".to_string(),
        "fr" => "fr-FR".to_string(),
        "es" => "es-ES".to_string(),
        "it" => "it-IT".to_string(),
        "pt" => "pt-BR".to_string(),
        "ru" => "ru-RU".to_string(),
        "nl" => "nl-NL".to_string(),
        "tr" => "tr-TR".to_string(),
        "vi" => "vi-VN".to_string(),
        "th" => "th-TH".to_string(),
        "id" => "id-ID".to_string(),
        "hi" => "hi-IN".to_string(),
        "ar" => "ar-SA".to_string(),
        "he" => "he-IL".to_string(),
        _ => trimmed,
    }
}

pub(super) fn apply_frontmatter(fm: &str, doc: &mut FlowDocument, ctx: &mut ParseContext<'_>) {
    crate::ai_disclosure::apply_frontmatter(fm, &mut doc.properties);
    // The text itself is kept: a save writes it back with what was changed (`frontmatter::updated`; #286 R10/R13/R15, K0381).
    let raw_fm = fm.replace("\r\n", "\n");
    let raw_fm = raw_fm.trim_end_matches('\n');
    if !raw_fm.is_empty() {
        callout::set_custom_text_prop(doc, callout::FRONTMATTER_CUSTOM_PROP, raw_fm.to_string());
    }
    ctx.callout_defs = callout::parse_x_ibis_blocks(fm);
    let mut okf_source = false;
    let law_profile = markdown_profile(fm);
    if let Some(profile) = law_profile.as_ref() {
        roundtrip::store_profile(profile.clone(), &mut doc.properties);
    } else {
        let metadata = format!("---\n{fm}---\n");
        if crate::okf::concept("document.md", &metadata).ok().flatten().is_some() {
            roundtrip::store_okf_source(fm, &mut doc.properties);
            okf_source = true;
        }
    }
    if !okf_source {
        let unknown: String = frontmatter_entries(fm)
            .filter(|(key, _)| !is_document_frontmatter_key(key))
            .filter(|(key, _)| !law_profile.as_ref().is_some_and(|profile| {
                frontmatter_entries(profile).any(|(law_key, _)| key == &law_key)
            }))
            .map(|(_, source)| source)
            .collect();
        roundtrip::store_unknown_frontmatter(&unknown, &mut doc.properties);
    }
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    let mut current_section: Option<String> = None;

    for raw_line in fm.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw_line.chars().take_while(|&c| c == ' ' || c == '\t').count();
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase().replace('-', "_");
            let val = unquote_yaml(v.trim());
            if indent == 0 {
                if val.is_empty() {
                    current_section = Some(key);
                } else {
                    current_section = None;
                    if let Some(inner) = val.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                        for part in inner.split(',') {
                            if let Some((ik, iv)) = part.split_once(':') {
                                map.insert(
                                    format!("{key}.{}", ik.trim().to_ascii_lowercase().replace('-', "_")),
                                    unquote_yaml(iv.trim()),
                                );
                            }
                        }
                    }
                    map.insert(key, val);
                }
            } else if let Some(sec) = &current_section {
                map.insert(format!("{sec}.{key}"), val);
            }
        }
    }

    // Document properties
    if let Some(v) = map.get("title") {
        doc.properties.title = Some(v.clone());
    }
    if let Some(v) = map.get("subtitle").or_else(|| map.get("subject")) {
        doc.properties.subject = Some(v.clone());
    }
    if let Some(v) = map.get("author").or_else(|| map.get("creator")) {
        doc.properties.creator = Some(v.clone());
    }
    if let Some(v) = map.get("keywords").or_else(|| map.get("tags")) {
        let cleaned = v.trim_start_matches('[').trim_end_matches(']');
        let joined = cleaned
            .split(',')
            .map(|s| unquote_yaml(s.trim()))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        doc.properties.keywords = (!joined.is_empty()).then_some(joined);
    }
    if let Some(v) = map.get("description").or_else(|| map.get("summary")) {
        doc.properties.description = Some(v.clone());
    }
    if let Some(v) = map.get("category") {
        doc.properties.category = Some(v.clone());
    }
    if let Some(v) = map.get("company") {
        doc.properties.company = Some(v.clone());
    }
    if let Some(v) = map.get("lang").or_else(|| map.get("language")).filter(|s| !s.trim().is_empty()) {
        let lang_val = v.trim().to_string();
        doc.properties.language = Some(lang_val.clone());
        let norm = normalize_bcp47_lang(&lang_val);
        let primary = norm.split('-').next().unwrap_or("").to_ascii_lowercase();
        let tfl = doc.theme_font_lang.get_or_insert_with(ibis_doc_model::ThemeFontLang::default);
        if matches!(primary.as_str(), "ja" | "zh" | "ko") {
            tfl.east_asia = Some(norm.clone());
            ctx.styles.defaults_run.lang_east_asia = Some(norm);
        } else if matches!(primary.as_str(), "ar" | "he" | "fa" | "ur") {
            tfl.bidi = Some(norm.clone());
            ctx.styles.defaults_run.lang_bidi = Some(norm);
        } else {
            tfl.val = Some(norm.clone());
            tfl.east_asia = None;
            ctx.styles.defaults_run.lang = Some(norm);
            ctx.styles.defaults_run.lang_east_asia = None;
        }
    }

    if okf_source {
        okf_metadata::import(fm, &mut doc.properties);
    }

    // Page size & orientation
    if let Some(size_name) = map
        .get("size")
        .or_else(|| map.get("paper"))
        .or_else(|| map.get("page.size"))
        .or_else(|| map.get("page.paper"))
    {
        if let Some((w, h)) = parse_paper_size(size_name) {
            doc.page.size = EmuSize::new(w, h);
        }
    }
    if let Some(orient) = map
        .get("orientation")
        .or_else(|| map.get("page.orientation"))
    {
        let (w, h) = (
            doc.page.size.width.min(doc.page.size.height),
            doc.page.size.width.max(doc.page.size.height),
        );
        match orient.to_ascii_lowercase().as_str() {
            "landscape" | "横" => doc.page.size = EmuSize::new(h, w),
            "portrait" | "縦" => doc.page.size = EmuSize::new(w, h),
            _ => {}
        }
    }

    // Margins
    if let Some(margin_preset) = map
        .get("margins")
        .or_else(|| map.get("margin"))
        .or_else(|| map.get("page.margins"))
        .or_else(|| map.get("page.margin"))
    {
        match margin_preset.to_ascii_lowercase().as_str() {
            "narrow" | "狭い" => {
                let m = (12.7 * EMU_PER_MM as f64).round() as Emu;
                doc.page.top = m;
                doc.page.bottom = m;
                doc.page.left = m;
                doc.page.right = m;
            }
            "wide" | "広い" => {
                doc.page.top = (25.4 * EMU_PER_MM as f64).round() as Emu;
                doc.page.bottom = (25.4 * EMU_PER_MM as f64).round() as Emu;
                doc.page.left = (50.8 * EMU_PER_MM as f64).round() as Emu;
                doc.page.right = (50.8 * EMU_PER_MM as f64).round() as Emu;
            }
            "normal" | "標準" => {
                doc.page.top = (35.0 * EMU_PER_MM as f64).round() as Emu;
                doc.page.bottom = (30.0 * EMU_PER_MM as f64).round() as Emu;
                doc.page.left = (30.0 * EMU_PER_MM as f64).round() as Emu;
                doc.page.right = (30.0 * EMU_PER_MM as f64).round() as Emu;
            }
            other => {
                if let Some(emu) = parse_length_emu(other, UnitlessLength::Millimeters) {
                    doc.page.top = emu;
                    doc.page.bottom = emu;
                    doc.page.left = emu;
                    doc.page.right = emu;
                }
            }
        }
    }
    for (keys, field) in [
        (["margins.top", "page.margins.top", "margin_top"], &mut doc.page.top),
        (["margins.bottom", "page.margins.bottom", "margin_bottom"], &mut doc.page.bottom),
        (["margins.left", "page.margins.left", "margin_left"], &mut doc.page.left),
        (["margins.right", "page.margins.right", "margin_right"], &mut doc.page.right),
    ] {
        for k in keys {
            if let Some(v) = map
                .get(k)
                .and_then(|s| parse_length_emu(s, UnitlessLength::Millimeters))
            {
                *field = v;
            }
        }
    }

    if let Some(grid) = map.get("page_grid").and_then(|value| match value.as_str() {
        "default" => Some(ibis_doc_model::DocGridType::Default),
        "lines" => Some(ibis_doc_model::DocGridType::Lines),
        "linesAndChars" => Some(ibis_doc_model::DocGridType::LinesAndChars),
        "snapToChars" => Some(ibis_doc_model::DocGridType::SnapToChars),
        _ => None,
    }) {
        doc.page.doc_grid_type = grid;
        doc.page.line_pitch = map
            .get("page_line_pitch")
            .and_then(|value| parse_length_emu(value, UnitlessLength::Millimeters));
        doc.page.char_space = map.get("page_char_space_4096pt")
            .and_then(|value| value.parse::<i32>().ok()).map(|units| i64::from(units) * 12700 / 4096);
    }

    // Columns
    if let Some(cols) = map
        .get("columns")
        .or_else(|| map.get("page.columns"))
        .and_then(|v| v.parse::<u32>().ok())
    {
        doc.page.columns.count = cols.clamp(1, 12) as u8;
    }
    if let Some(sep) = map
        .get("column_separator")
        .or_else(|| map.get("page.column_separator"))
    {
        doc.page.columns.separator = parse_bool(sep);
    }

    // Text direction (horizontal / vertical)
    if let Some(dir) = map
        .get("direction")
        .or_else(|| map.get("text_direction"))
        .or_else(|| map.get("writing_mode"))
        .or_else(|| map.get("page.direction"))
        .or_else(|| map.get("page.writing_mode"))
    {
        match dir.to_ascii_lowercase().as_str() {
            "vertical" | "vertical-rl" | "tategaki" | "rl" | "tb-rl" | "tbrl" | "縦書き" => {
                doc.page.direction = CellDirection::TbRl;
            }
            "horizontal" | "horizontal-tb" | "yokogaki" | "lr-tb" | "lrtb" | "横書き" => {
                doc.page.direction = CellDirection::LrTb;
            }
            _ => {}
        }
    }

    // Line numbers
    if let Some(ln) = map.get("line_numbers").or_else(|| map.get("page.line_numbers")) {
        if parse_bool(ln) || ln.eq_ignore_ascii_case("continuous") || ln.eq_ignore_ascii_case("page") {
            let restart = if ln.eq_ignore_ascii_case("continuous") {
                LineNumberRestart::Continuous
            } else {
                LineNumberRestart::NewPage
            };
            doc.page.line_numbers = Some(LineNumbers {
                start: 1,
                count_by: 1,
                distance: 0,
                restart,
            });
        }
    }

    // Typography & Presets
    if let Some(font) = map.get("font").or_else(|| map.get("font_family")) {
        ctx.styles.defaults_run.font = Some(font.clone());
        ctx.styles.defaults_run.h_ansi_font = Some(font.clone());
        ctx.styles.defaults_run.east_asian_font = Some(font.clone());
        if let Some(normal_id) = ctx.styles.default_paragraph.clone() {
            if let Some(st) = ctx.styles.styles.get_mut(&normal_id) {
                st.run.font = Some(font.clone());
                st.run.h_ansi_font = Some(font.clone());
                st.run.east_asian_font = Some(font.clone());
            }
        }
    }
    if let Some(ea_font) = map.get("east_asian_font") {
        ctx.styles.defaults_run.east_asian_font = Some(ea_font.clone());
        if let Some(normal_id) = ctx.styles.default_paragraph.clone() {
            if let Some(st) = ctx.styles.styles.get_mut(&normal_id) {
                st.run.east_asian_font = Some(ea_font.clone());
            }
        }
    }
    if let Some(fs) = map.get("font_size") {
        let pt = fs.trim_end_matches("pt").trim().parse::<f64>().ok();
        if let Some(pt) = pt.filter(|&p| p >= 4.0 && p <= 144.0) {
            let hp = (pt * 100.0).round() as u32;
            ctx.styles.defaults_run.size = Some(hp);
            ctx.styles.defaults_run.cs_size = Some(hp);
            if let Some(normal_id) = ctx.styles.default_paragraph.clone() {
                if let Some(st) = ctx.styles.styles.get_mut(&normal_id) {
                    st.run.size = Some(hp);
                    st.run.cs_size = Some(hp);
                }
            }
        }
    }
    if let Some(preset_name) = map.get("style_set") {
        let preset = match preset_name.to_ascii_lowercase().replace('-', "_").as_str() {
            "default" | "既定" => Some(StyleSetPreset::Default),
            "casual" | "カジュアル" => Some(StyleSetPreset::Casual),
            "centered" | "中央揃え" => Some(StyleSetPreset::Centered),
            "formal" | "フォーマル" => Some(StyleSetPreset::Formal),
            "elegant" | "エレガント" => Some(StyleSetPreset::Elegant),
            "modern" | "モダン" => Some(StyleSetPreset::Modern),
            "simple" | "シンプル" => Some(StyleSetPreset::Simple),
            "minimalist" | "ミニマリスト" => Some(StyleSetPreset::Minimalist),
            _ => None,
        };
        if let Some(p) = preset {
            p.apply(&mut ctx.styles);
            doc.style_set_preset = Some(p);
        }
    }
    if let Some(spacing_name) = map.get("paragraph_spacing") {
        let preset = match spacing_name.to_ascii_lowercase().replace('-', "_").as_str() {
            "default" | "既定" => Some(ParagraphSpacingPreset::Default),
            "no_space" | "no_paragraph_space" | "none" | "段落間にスペースを入れない" => {
                Some(ParagraphSpacingPreset::NoSpace)
            }
            "compact" | "コンパクト" => Some(ParagraphSpacingPreset::Compact),
            "tight" | "狭い" => Some(ParagraphSpacingPreset::Tight),
            "open" | "開放的" => Some(ParagraphSpacingPreset::Open),
            "relaxed" | "やや広い" => Some(ParagraphSpacingPreset::Relaxed),
            "double" | "2倍" | "広い" => Some(ParagraphSpacingPreset::Double),
            _ => None,
        };
        if let Some(p) = preset {
            let (before, after, line) = p.spacing();
            if let Some(normal_id) = ctx.styles.default_paragraph.clone() {
                if let Some(st) = ctx.styles.styles.get_mut(&normal_id) {
                    st.para.before = Some(before);
                    st.para.after = Some(after);
                    st.para.line = Some(line);
                }
            }
            doc.paragraph_spacing_preset = Some(p);
        }
    }

    // Classification & handling metadata (sensitivity, classification_profile, classification_tags, distribution_scope, etc.)
    let mut fm_class = crate::sensitivity::parse_frontmatter_classification(fm);
    if let Some(ref mut label) = fm_class.label {
        let taxonomy = crate::sensitivity::ClassificationTaxonomy::resolve_for_dir(
            ctx.base_dir,
            label.profile.as_deref(),
        );
        label.resolve_with_taxonomy(&taxonomy);
        label.apply_to_doc_properties(&mut doc.properties);
    }
    let expand_classification = |raw: &str| -> String {
        match fm_class.label.as_ref() {
            Some(label) => label.expand_template(raw),
            None => raw.to_string(),
        }
    };

    // Header & Footer
    if let Some(value) = map.get("even_and_odd_headers") {
        doc.even_and_odd = parse_bool(value);
    }
    let mut has_explicit_header = false;
    if let Some(h) = map.get("header") {
        if !h.is_empty() {
            let expanded = expand_classification(h);
            let p = build_header_footer_paragraph(&expanded, false, ctx);
            doc.header = vec![Block::Paragraph(p)];
            doc.linked[0] = false;
            has_explicit_header = true;
        }
    }
    let mut has_explicit_footer = false;
    if let Some(f) = map.get("footer") {
        if !f.is_empty() {
            let expanded = expand_classification(f);
            let p = build_header_footer_paragraph(&expanded, true, ctx);
            doc.footer = vec![Block::Paragraph(p)];
            doc.linked[1] = false;
            has_explicit_footer = true;
        }
    }

    if let Some(ref label) = fm_class.label {
        use crate::sensitivity::LabelPlacement;
        let placement = fm_class.placement.unwrap_or(LabelPlacement::Auto);
        if placement.renders_visual() {
            let want_header = matches!(
                placement,
                LabelPlacement::Auto
                    | LabelPlacement::Badge
                    | LabelPlacement::Header
                    | LabelPlacement::HeaderAndFooter
            );
            let want_footer = matches!(
                placement,
                LabelPlacement::Footer | LabelPlacement::HeaderAndFooter
            );
            if want_header && !has_explicit_header {
                let p = build_classification_docx_paragraph(label, false, ctx);
                doc.header = vec![Block::Paragraph(p)];
                doc.linked[0] = false;
            }
            if want_footer && !has_explicit_footer {
                let p = build_classification_docx_paragraph(label, true, ctx);
                doc.footer = vec![Block::Paragraph(p)];
                doc.linked[1] = false;
            }
        }
    }

    // Watermark
    if let Some(wm) = map.get("watermark") {
        if !wm.is_empty() {
            let expanded = expand_classification(wm);
            doc.watermark = Some(Watermark {
                text: expanded,
                font: ctx
                    .styles
                    .defaults_run
                    .east_asian_font
                    .clone()
                    .unwrap_or_else(|| "游明朝".to_string()),
                color: Rgb(0xC0C0C0),
                semitransparent: true,
                rotation: -45,
                size: None,
            });
        }
    }

    // Page color
    if let Some(pc) = map.get("page_color").and_then(|s| parse_hex_rgb(s)) {
        doc.page_color = Some(pc);
    }

    // Track changes
    if let Some(tc) = map.get("track_changes") {
        doc.track_changes = parse_bool(tc);
    }

    if let Some(v) = map.get("indent_paragraphs") {
        ctx.indent_paragraphs = Some(parse_bool(v));
    }
    if let Some(v) = map.get("hanging_indent") {
        ctx.hanging_indent = Some(parse_bool(v));
    }
    if let Some(v) = map.get("cover") {
        ctx.cover = parse_bool(v);
    }
    if let Some(v) = map.get("date")
        && !v.is_empty()
    {
        ctx.doc_date = Some(v.clone());
    }
    ctx.has_explicit_footer = has_explicit_footer;

    let profile_name = map
        .get("document_profile")
        .or_else(|| map.get("style_set"))
        .map(|s| s.trim().to_ascii_lowercase().replace('-', "_"));
    if matches!(
        profile_name.as_deref(),
        Some("gov_cabinet" | "cabinet" | "koubunsho" | "公文書" | "閣議決定")
    ) {
        let has_explicit_margins = [
            "margins",
            "page.margins",
            "margins.top",
            "page.margins.top",
            "margin_top",
            "margins.bottom",
            "page.margins.bottom",
            "margin_bottom",
            "margins.left",
            "page.margins.left",
            "margin_left",
            "margins.right",
            "page.margins.right",
            "margin_right",
        ]
        .iter()
        .any(|k| map.contains_key(*k));
        let has_explicit_font = map.contains_key("font") || map.contains_key("font_family");
        let has_explicit_ea_font = map.contains_key("east_asian_font");
        let has_explicit_font_size = map.contains_key("font_size");
        apply_gov_cabinet_profile(
            doc,
            ctx,
            has_explicit_margins,
            has_explicit_font,
            has_explicit_ea_font,
            has_explicit_font_size,
        );
    }
}

#[inline(never)]
fn apply_gov_cabinet_profile(
    doc: &mut FlowDocument,
    ctx: &mut ParseContext<'_>,
    has_explicit_margins: bool,
    has_explicit_font: bool,
    has_explicit_ea_font: bool,
    has_explicit_font_size: bool,
) {
    use ibis_doc_model::{FlowStyle, LineHeight, StyleKind};
    ctx.gov_cabinet = true;
    if !has_explicit_margins {
        let m = (25.0 * EMU_PER_MM as f64).round() as Emu;
        doc.page.top = m;
        doc.page.bottom = m;
        doc.page.left = m;
        doc.page.right = m;
    }

    let mincho = "BIZ UDMincho";
    let gothic = "BIZ UDGothic";
    if !has_explicit_font {
        ctx.styles.defaults_run.font = Some(mincho.to_string());
        ctx.styles.defaults_run.h_ansi_font = Some(mincho.to_string());
    }
    if !has_explicit_font && !has_explicit_ea_font {
        ctx.styles.defaults_run.east_asian_font = Some(mincho.to_string());
    }
    if !has_explicit_font_size {
        ctx.styles.defaults_run.size = Some(1050);
        ctx.styles.defaults_run.cs_size = Some(1050);
    }

    if let Some(normal_id) = ctx.styles.default_paragraph.clone()
        && let Some(st) = ctx.styles.styles.get_mut(&normal_id)
    {
        if !has_explicit_font {
            st.run.font = Some(mincho.to_string());
            st.run.h_ansi_font = Some(mincho.to_string());
        }
        if !has_explicit_font && !has_explicit_ea_font {
            st.run.east_asian_font = Some(mincho.to_string());
        }
        if !has_explicit_font_size {
            st.run.size = Some(1050);
            st.run.cs_size = Some(1050);
        }
        st.run.color = Some(Rgb::BLACK);
        st.para.after = Some(0);
        st.para.line = Some(LineHeight::Auto(276));
    }

    for level in 1u8..=6 {
        let style_id = ctx.ensure_heading_style(level);
        if let Some(st) = ctx.styles.styles.get_mut(&style_id) {
            let size_hp = match level {
                1 => 1400,
                2 => 1200,
                3 => 1100,
                _ => 1050,
            };
            let (before_pt, after_pt) = match level {
                1 => (14, 6),
                2 => (10, 4),
                3 => (8, 2),
                _ => (4, 2),
            };
            st.run.font = Some(gothic.to_string());
            st.run.h_ansi_font = Some(gothic.to_string());
            st.run.east_asian_font = Some(gothic.to_string());
            st.run.bold = Some(true);
            st.run.color = Some(Rgb::BLACK);
            st.run.size = Some(size_hp);
            st.run.cs_size = Some(size_hp);
            st.para.before = Some(before_pt * EMU_PER_PT);
            st.para.after = Some(after_pt * EMU_PER_PT);
            st.para.keep_next = Some(true);
            st.para.keep_lines = Some(true);
        }
    }

    let fn_id = ctx
        .styles
        .paragraph_style_named("footnote text")
        .map(str::to_string)
        .unwrap_or_else(|| "FootnoteText".to_string());
    let fn_style = ctx
        .styles
        .styles
        .entry(fn_id)
        .or_insert_with(|| FlowStyle {
            name: "footnote text".to_string(),
            kind: StyleKind::Paragraph,
            based_on: ctx.styles.default_paragraph.clone(),
            next: None,
            quick: false,
            ui_priority: Some(99),
            auto_update: false,
            conditional: Vec::new(),
            num_id: None,
            para: ParaFormat::default(),
            run: RunFormat::default(),
        });
    fn_style.run.font = Some(mincho.to_string());
    fn_style.run.h_ansi_font = Some(mincho.to_string());
    fn_style.run.east_asian_font = Some(mincho.to_string());
    fn_style.run.size = Some(850);
    fn_style.run.cs_size = Some(850);
    fn_style.run.color = Some(Rgb::BLACK);
    fn_style.para.left = Some(10 * EMU_PER_PT);
    fn_style.para.first_line = Some(-10 * EMU_PER_PT);
    fn_style.para.after = Some(2 * EMU_PER_PT);
}

#[inline(never)]
fn japanese_hanging_indent_emu(text: &str) -> Option<Emu> {
    if text.starts_with("（注）") || text.starts_with("(注)") {
        return Some((31.5 * EMU_PER_PT as f64).round() as Emu);
    }
    let mut chars = text.chars();
    let first = chars.next()?;
    if matches!(first, '○' | '●' | '・' | '※') {
        return Some((10.5 * EMU_PER_PT as f64).round() as Emu);
    }
    if ('①'..='⑳').contains(&first) {
        return Some(16 * EMU_PER_PT);
    }
    if matches!(first, '（' | '(') {
        let mut digit_count = 0usize;
        for ch in chars {
            if ch.is_ascii_digit() || ('０'..='９').contains(&ch) {
                digit_count += 1;
                if digit_count > 3 {
                    break;
                }
            } else if matches!(ch, '）' | ')') && digit_count > 0 {
                return Some(26 * EMU_PER_PT);
            } else {
                break;
            }
        }
    }
    if ('ア'..='ン').contains(&first)
        && let Some(second) = text.chars().nth(1)
        && matches!(second, '　' | ' ')
    {
        return Some(16 * EMU_PER_PT);
    }
    None
}

#[inline(never)]
pub(super) fn apply_gov_cabinet_indentation(
    blocks: &mut [Block],
    styles: &FlowStyles,
    indent_body: bool,
    hanging: bool,
) {
    let body_indent = (10.5 * EMU_PER_PT as f64).round() as Emu;
    for block in blocks {
        let Block::Paragraph(p) = block else { continue };
        if p.style != styles.default_paragraph
            || p.list.is_some()
            || p.direct.left.is_some()
            || p.direct.first_line.is_some()
            || matches!(p.direct.align, Some(FlowAlign::Center | FlowAlign::Right))
            || p.field_start.is_some()
            || p.field_end
            || p.runs
                .iter()
                .any(|r| matches!(r.kind, FlowRunKind::PageBreak | FlowRunKind::ColumnBreak))
        {
            continue;
        }
        let visible = anchors::visible_text(p);
        let trimmed = visible.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() {
            continue;
        }
        if hanging && let Some(hang) = japanese_hanging_indent_emu(trimmed) {
            p.direct.left = Some(hang);
            p.direct.first_line = Some(-hang);
            p.resolve(styles);
        } else if indent_body
            && !trimmed.starts_with(['　', '[', '(', '（', '<'])
        {
            p.direct.first_line = Some(body_indent);
            p.resolve(styles);
        }
    }
}

#[inline(never)]
pub(super) fn build_gov_cabinet_cover_blocks(doc: &FlowDocument, ctx: &mut ParseContext<'_>) -> Vec<Block> {
    let Some(title) = doc.properties.title.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    let gothic = "BIZ UDGothic";
    let mut out = Vec::new();
    let make_center_p = |text: &str, size_hp: u32, bold: bool, before_pt: i64, after_pt: i64, ctx: &mut ParseContext<'_>| {
        let mut run = FlowRun::new(FlowRunKind::Text(text.to_string()), FlowRunStyle::default());
        run.format = RunFormat {
            font: Some(gothic.to_string()),
            h_ansi_font: Some(gothic.to_string()),
            east_asian_font: Some(gothic.to_string()),
            bold: bold.then_some(true),
            size: Some(size_hp),
            cs_size: Some(size_hp),
            color: Some(Rgb::BLACK),
            ..RunFormat::default()
        };
        let mut p = FlowParagraph {
            id: ctx.fresh_id(),
            style: ctx.styles.default_paragraph.clone(),
            direct: ParaFormat {
                align: Some(FlowAlign::Center),
                before: Some(before_pt * EMU_PER_PT),
                after: Some(after_pt * EMU_PER_PT),
                ..ParaFormat::default()
            },
            runs: vec![run],
            ..FlowParagraph::default()
        };
        p.resolve(&ctx.styles);
        Block::Paragraph(p)
    };

    out.push(make_center_p(title.trim(), 2000, true, 120, 12, ctx));
    if let Some(sub) = doc.properties.subject.as_deref().filter(|s| !s.trim().is_empty()) {
        out.push(make_center_p(sub.trim(), 1300, false, 6, 18, ctx));
    }
    let doc_date = ctx.doc_date.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if let Some(date) = doc_date {
        out.push(make_center_p(&date, 1100, false, 72, 6, ctx));
    }
    if let Some(author) = doc.properties.creator.as_deref().filter(|s| !s.trim().is_empty()) {
        out.push(make_center_p(author.trim(), 1100, false, 6, 12, ctx));
    }
    let mut pb = FlowParagraph {
        id: ctx.fresh_id(),
        style: ctx.styles.default_paragraph.clone(),
        runs: vec![FlowRun::new(FlowRunKind::PageBreak, FlowRunStyle::default())],
        ..FlowParagraph::default()
    };
    pb.resolve(&ctx.styles);
    out.push(Block::Paragraph(pb));
    out
}

pub(super) fn build_classification_docx_paragraph(
    label: &crate::sensitivity::SensitivityLabel,
    footer: bool,
    ctx: &mut ParseContext<'_>,
) -> FlowParagraph {
    let style_name = if footer { "footer" } else { "header" };
    let style = ctx
        .styles
        .paragraph_style_named(style_name)
        .map(str::to_string)
        .or_else(|| ctx.styles.default_paragraph.clone());
    let badge_color = label.badge_colors().bg;
    let mut badge_run = FlowRun::new(
        FlowRunKind::Text(format!("[{}]", label.format_badge_text())),
        FlowRunStyle::default(),
    );
    badge_run.format = RunFormat {
        bold: Some(true),
        size: Some(900),
        color: Some(badge_color),
        ..RunFormat::default()
    };
    let mut runs = vec![badge_run];
    if let Some(detail) = label.format_scope_purpose_line() {
        let mut detail_run = FlowRun::new(
            FlowRunKind::Text(format!(" {detail}")),
            FlowRunStyle::default(),
        );
        detail_run.format = RunFormat {
            size: Some(850),
            color: Some(Rgb(0x4B5563)),
            ..RunFormat::default()
        };
        runs.push(detail_run);
    }
    let mut p = FlowParagraph {
        id: ctx.fresh_id(),
        style,
        direct: ParaFormat {
            align: Some(if footer { FlowAlign::Center } else { FlowAlign::Right }),
            ..ParaFormat::default()
        },
        runs,
        ..FlowParagraph::default()
    };
    p.resolve(&ctx.styles);
    p
}

pub(super) fn build_header_footer_paragraph(
    template: &str,
    footer: bool,
    ctx: &mut ParseContext<'_>,
) -> FlowParagraph {
    let style_name = if footer { "footer" } else { "header" };
    let style = ctx
        .styles
        .paragraph_style_named(style_name)
        .map(str::to_string)
        .or_else(|| ctx.styles.default_paragraph.clone());
    let mut p = FlowParagraph {
        id: ctx.fresh_id(),
        style,
        direct: ParaFormat {
            align: if footer && template.trim() == "{page}" {
                Some(FlowAlign::Center)
            } else {
                None
            },
            ..ParaFormat::default()
        },
        ..FlowParagraph::default()
    };

    let mut rest = template;
    while !rest.is_empty() {
        let next_page = rest.find("{page}");
        let next_file = rest.find("{filename}");
        match (next_page, next_file) {
            (Some(pi), Some(fi)) if fi < pi => {
                if fi > 0 {
                    p.runs.extend(parse_inlines(&rest[..fi], ctx, &RunFormat::default()));
                }
                p.runs.push(FlowRun::new(
                    FlowRunKind::FileName("document.md".into()),
                    FlowRunStyle::default(),
                ));
                rest = &rest[fi + "{filename}".len()..];
            }
            (Some(pi), _) => {
                if pi > 0 {
                    p.runs.extend(parse_inlines(&rest[..pi], ctx, &RunFormat::default()));
                }
                p.runs.push(FlowRun::new(FlowRunKind::PageNumber, FlowRunStyle::default()));
                rest = &rest[pi + "{page}".len()..];
            }
            (None, Some(fi)) => {
                if fi > 0 {
                    p.runs.extend(parse_inlines(&rest[..fi], ctx, &RunFormat::default()));
                }
                p.runs.push(FlowRun::new(
                    FlowRunKind::FileName("document.md".into()),
                    FlowRunStyle::default(),
                ));
                rest = &rest[fi + "{filename}".len()..];
            }
            (None, None) => {
                p.runs.extend(parse_inlines(rest, ctx, &RunFormat::default()));
                break;
            }
        }
    }
    p
}

pub(super) fn unquote_yaml(s: &str) -> String {
    let s = s.trim();
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        s[1..s.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    } else {
        s.to_string()
    }
}

pub(super) fn parse_bool(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "true" | "yes" | "on" | "1"
    )
}

pub(super) fn parse_paper_size(name: &str) -> Option<(Emu, Emu)> {
    let mm = |w: f64, h: f64| ((w * EMU_PER_MM as f64).round() as Emu, (h * EMU_PER_MM as f64).round() as Emu);
    match name.trim().to_ascii_lowercase().as_str() {
        "a3" => Some(mm(297.0, 420.0)),
        "a4" => Some((11_906 * 635, 16_838 * 635)),
        "a5" => Some(mm(148.0, 210.0)),
        "b4" => Some(mm(257.0, 364.0)),
        "b5" => Some(mm(182.0, 257.0)),
        "letter" => Some((8 * EMU_PER_INCH + EMU_PER_INCH / 2, 11 * EMU_PER_INCH)),
        "legal" => Some((8 * EMU_PER_INCH + EMU_PER_INCH / 2, 14 * EMU_PER_INCH)),
        _ => None,
    }
}

pub(super) fn parse_hex_rgb(s: &str) -> Option<Rgb> {
    let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        u32::from_str_radix(hex, 16).ok().map(Rgb)
    } else {
        None
    }
}

// ============================================================================
// Surgical YAML front matter preservation on save (K0381)
// ============================================================================

/// A property of the front matter.
struct Field {
    /// Its keys in the order they are read: the first there is counts. (`section.key` is a line in a section, or a part of `section: { key: value }`.) The first top-level one is what a new line has.
    keys: &'static [&'static str],
    value: fn(&FlowDocument) -> Option<String>,
    /// A changed value is written though the text has no line for it. Not for what the document's defaults decide (its fonts are by the locale it was opened in).
    add: bool,
}

fn text(value: &Option<String>) -> Option<String> {
    value.clone().filter(|v| !v.is_empty())
}

fn length(emu: Emu) -> Option<String> {
    let mm = format!("{:.2}", emu as f64 / EMU_PER_MM as f64);
    Some(format!("{}mm", mm.trim_end_matches('0').trim_end_matches('.')))
}

fn normal(doc: &FlowDocument) -> Option<&ibis_doc_model::RunFormat> {
    doc.styles.default_paragraph.as_ref().and_then(|id| doc.styles.styles.get(id)).map(|s| &s.run)
}

const FIELDS: &[Field] = &[
    Field { keys: &["title"], value: |d| text(&d.properties.title), add: true },
    Field { keys: &["subtitle", "subject"], value: |d| text(&d.properties.subject), add: true },
    Field { keys: &["author", "creator"], value: |d| text(&d.properties.creator), add: true },
    Field { keys: &["keywords", "tags"], value: |d| text(&d.properties.keywords), add: true },
    Field { keys: &["description", "summary"], value: |d| text(&d.properties.description), add: true },
    Field { keys: &["category"], value: |d| text(&d.properties.category), add: true },
    Field { keys: &["company"], value: |d| text(&d.properties.company), add: true },
    Field { keys: &["lang", "language"], value: |d| text(&d.properties.language), add: true },
    Field { keys: &["size", "paper", "page.size", "page.paper"], value: |d| {
        let size = d.page.size;
        super::paper_size_name(size.width.min(size.height), size.width.max(size.height)).map(str::to_string)
    }, add: true },
    Field { keys: &["orientation", "page.orientation"], value: |d| Some(if d.page.size.width > d.page.size.height { "landscape" } else { "portrait" }.into()), add: true },
    Field { keys: &["margin_top", "page.margins.top", "margins.top"], value: |d| length(d.page.top), add: true },
    Field { keys: &["margin_bottom", "page.margins.bottom", "margins.bottom"], value: |d| length(d.page.bottom), add: true },
    Field { keys: &["margin_left", "page.margins.left", "margins.left"], value: |d| length(d.page.left), add: true },
    Field { keys: &["margin_right", "page.margins.right", "margins.right"], value: |d| length(d.page.right), add: true },
    Field { keys: &["page_grid"], value: |d| Some(d.page.doc_grid_type.ooxml().to_string()), add: false },
    Field { keys: &["page_line_pitch"], value: |d| d.page.line_pitch.map(|p| format!("{:.2}pt", p as f64 / 12700.0)), add: false },
    Field { keys: &["page_char_space_4096pt"], value: |d| d.page.char_space.map(|s| ((s as f64 * 4096.0 / 12700.0).round() as i64).to_string()), add: false },
    Field { keys: &["columns", "page.columns"], value: |d| Some(d.page.columns.count.max(1).to_string()), add: true },
    Field { keys: &["column_separator", "page.column_separator"], value: |d| Some(d.page.columns.separator.to_string()), add: true },
    Field { keys: &["direction", "text_direction", "page.direction"], value: |d| Some(if d.page.direction == CellDirection::TbRl { "vertical" } else { "horizontal" }.into()), add: true },
    Field { keys: &["line_numbers", "page.line_numbers"], value: |d| d.page.line_numbers.as_ref().map(|l| if l.restart == LineNumberRestart::Continuous { "continuous" } else { "true" }.into()), add: true },
    Field { keys: &["font", "font_family"], value: |d| normal(d).and_then(|r| text(&r.font)), add: false },
    Field { keys: &["east_asian_font"], value: |d| normal(d).and_then(|r| text(&r.east_asian_font)), add: false },
    Field { keys: &["font_size"], value: |d| normal(d).and_then(|r| r.size).map(|s| format!("{}pt", f64::from(s) / 100.0)), add: false },
    Field { keys: &["style_set"], value: |d| d.style_set_preset.map(|p| super::style_set_name(p).into()), add: true },
    Field { keys: &["paragraph_spacing"], value: |d| d.paragraph_spacing_preset.map(|p| super::paragraph_spacing_name(p).into()), add: true },
    Field { keys: &["header"], value: |d| (!d.linked[0]).then(|| super::serialize_header_footer(&d.header)).filter(|t| !t.is_empty()), add: true },
    Field { keys: &["footer"], value: |d| (!d.linked[1]).then(|| super::serialize_header_footer(&d.footer)).filter(|t| !t.is_empty()), add: true },
    Field { keys: &["watermark"], value: |d| d.watermark.as_ref().map(|w| w.text.clone()).filter(|t| !t.is_empty()), add: true },
    Field { keys: &["page_color"], value: |d| d.page_color.map(|c| format!("#{:06X}", c.0)), add: true },
    Field { keys: &["track_changes"], value: |d| Some(d.track_changes.to_string()), add: true },
];

/// A value of the text: the bytes of its line that hold it, and the lines after it that are still its (a block scalar, a list).
struct Entry {
    key: String,
    line: usize,
    value: std::ops::Range<usize>,
    more: usize,
    /// A part of `section: { key: value }`.
    part: bool,
}

fn key_of(text: &str) -> String {
    unquote_yaml(text).to_ascii_lowercase().replace('-', "_")
}

/// Every value of the text by its key, as `apply_frontmatter` reads them.
fn entries(lines: &[String]) -> Vec<Entry> {
    let mut found: Vec<Entry> = Vec::new();
    let mut section: Option<String> = None;
    for (n, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let top = !line.starts_with([' ', '\t']);
        let Some(colon) = line.find(':').filter(|_| !(top && trimmed.starts_with("- "))) else {
            continue;
        };
        let key = key_of(&line[..colon]);
        let from = colon + 1 + (line[colon + 1..].len() - line[colon + 1..].trim_start().len());
        let value = from.min(line.trim_end().len())..line.trim_end().len();
        if !top {
            if let Some(section) = &section {
                found.push(Entry { key: format!("{section}.{key}"), line: n, value, more: 0, part: false });
            }
            continue;
        }
        section = value.is_empty().then(|| key.clone());
        let more = lines[n + 1..].iter().take_while(|l| l.starts_with([' ', '\t', '-'])).count();
        let written = &line[value.clone()];
        if let Some(inner) = written.strip_prefix('{').and_then(|v| v.strip_suffix('}')) {
            let mut at = value.start + 1;
            for part in inner.split(',') {
                if let Some(colon) = part.find(':') {
                    let after = &part[colon + 1..];
                    let start = at + colon + 1 + (after.len() - after.trim_start().len());
                    found.push(Entry { key: format!("{key}.{}", key_of(&part[..colon])), line: n, value: start..(start + after.trim().len()), more: 0, part: true });
                }
                at += part.len() + 1;
            }
        }
        found.push(Entry { key, line: n, value, more, part: false });
    }
    found
}

/// `value` as YAML on one line, in the quotes or the list brackets of `old`.
fn written(value: &str, old: &str) -> String {
    let value = value.split(['\r', '\n']).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
    if old.starts_with('[') && old.ends_with(']') {
        return format!("[{value}]");
    }
    if old.starts_with('\'') && !value.contains(['\'', '\\', '"']) {
        return format!("'{value}'");
    }
    if old.starts_with('"') || value.starts_with(['"', '\'', '|', '>', '&', '*', '!', '%', '@', '`', '-', '?']) {
        return format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""));
    }
    quote_yaml_if_needed(&value)
}


/// True when two length() strings are the same margin once rounded to twips.
fn same_margin_twips(before: &str, after: &str) -> bool {
    fn twips(value: &str) -> Option<i64> {
        let mm = value.strip_suffix("mm")?.trim().parse::<f64>().ok()?;
        Some((mm * EMU_PER_MM as f64 / 635.0).round() as i64)
    }
    matches!((twips(before), twips(after)), (Some(a), Some(b)) if a == b)
}

/// The front matter `raw` (without its rules, each line ended) with the properties of `doc` where they are not what `raw` says. `read`: the document `raw` gives.
pub(super) fn updated(raw: &str, read: &FlowDocument, doc: &FlowDocument, form: bool) -> String {
    let mut lines: Vec<String> = raw.lines().map(str::to_string).collect();
    let changed = |f: &&Field| {
        let before = (f.value)(read);
        let after = (f.value)(doc);
        if before == after {
            return false;
        }
        // DOCX stores margins in twips. 18 mm and 22 mm come back as 17.99 mm and
        // 21.9957 mm, which length() prints as 17.99mm and 22mm. Those are the same
        // margin, not an edit. A DADS template omits its default bottom margin on the
        // first export, then writes the other sides; the next export sees those sides
        // as explicit, no longer applies the template bottom, and adds margin_bottom.
        if f.keys[0].starts_with("margin_")
            && let (Some(before), Some(after)) = (before.as_deref(), after.as_deref())
            && same_margin_twips(before, after)
        {
            return false;
        }
        true
    };
    // `margins: 20mm` and the four sides still the same: the one line.
    let sides = [doc.page.top, doc.page.bottom, doc.page.left, doc.page.right];
    let is_side = |f: &Field| f.keys[0].starts_with("margin_");
    let any_side = |list: &[Entry]| list.iter().any(|e| FIELDS.iter().any(|f| is_side(f) && f.keys.contains(&e.key.as_str())));
    let now = entries(&lines);
    let one = now.iter().find(|e| e.key == "margins" || e.key == "page.margins").filter(|e| !e.value.is_empty() && !lines[e.line][e.value.clone()].starts_with('{') && !any_side(&now));
    let mut sides_done = false;
    if let Some(e) = one
        && sides.iter().all(|s| *s == sides[0])
        && FIELDS.iter().filter(changed).any(is_side)
    {
        let new = length(sides[0]).unwrap_or_default();
        lines[e.line].replace_range(e.value.clone(), &new);
        sides_done = true;
    }
    for field in FIELDS.iter().filter(changed) {
        if sides_done && is_side(field) {
            continue;
        }
        let list = entries(&lines);
        // (The reader takes the last of two lines with one key.)
        let of_field = || field.keys.iter().filter_map(|key| list.iter().rfind(|e| e.key == *key));
        match (field.value)(doc) {
            Some(value) => match of_field().find(|e| !e.value.is_empty()).or_else(|| of_field().find(|e| e.more == 0)) {
                Some(e) => {
                    let old = lines[e.line][e.value.clone()].to_string();
                    let new = written(&value, &old);
                    let new = if e.value.is_empty() && !lines[e.line].ends_with(' ') { format!(" {new}") } else { new };
                    lines[e.line].replace_range(e.value.clone(), &new);
                    lines.drain(e.line + 1..e.line + 1 + e.more);
                }
                None if field.add || form => lines.push(format!("{}: {}", field.keys[0], written(&value, ""))),
                None => {}
            },
            // Every line of it: one that was not read as another came before it would be read now.
            None => {
                let mut gone: Vec<&Entry> = list.iter().filter(|e| field.keys.contains(&e.key.as_str())).collect();
                gone.sort_by_key(|e| std::cmp::Reverse((e.line, e.value.start)));
                for e in gone {
                    if e.part {
                        lines[e.line].replace_range(e.value.clone(), "\"\"");
                    } else {
                        lines.drain(e.line..e.line + 1 + e.more);
                    }
                }
            }
        }
    }
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}
