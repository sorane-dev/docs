// SPDX-License-Identifier: AGPL-3.0-only
use super::*;

// ============================================================================
// Presentation (PPTX) Markdown Import & Export
// ============================================================================

/// Open a Markdown document as a PowerPoint presentation (`.pptx` model).
///
/// Slides are split on thematic breaks (`---` / `***` / `___`) outside fenced code blocks,
/// or on top-level `# Heading` sections when no thematic break is present.
pub fn open_markdown_presentation(data: Vec<u8>) -> Result<Opened, Error> {
    open_markdown_presentation_with_in_memory_assets(data, None, None, None, None)
}

pub(super) const PPTX_SLIDE_MARKER: &str = "<!-- pptx-slide -->";
pub(super) const PPTX_SHAPE_MARKER: &str = "<!-- pptx-shape:";

pub(super) struct MarkdownShapePlacement {
    pub(super) frame: EmuRect,
    pub(super) rotation: i32,
    pub(super) flip_h: bool,
    pub(super) flip_v: bool,
    pub(super) auto_shape: Option<ibis_doc_model::AutoShape>,
    pub(super) morph_name: Option<String>,
}

pub(super) fn parse_markdown_shape_placement(text: &str) -> Result<MarkdownShapePlacement, Error> {
    use ibis_doc_model::{AutoShape, Color, Geometry};
    let invalid = || Error::new("pptx-shape の配置指定が不正です");
    let encoded = text.strip_prefix(PPTX_SHAPE_MARKER)
        .and_then(|text| text.strip_suffix(" -->")).ok_or_else(invalid)?;
    let data: serde_json::Value = serde_json::from_str(encoded).map_err(|_| invalid())?;
    let Some([x, y, width, height]) = data["frame"].as_array().map(Vec::as_slice) else {
        return Err(invalid());
    };
    const MAX_EMU: i64 = 27_273_042_316_900;
    let coord = |v: &serde_json::Value| v.as_i64().filter(|n| (-MAX_EMU..=MAX_EMU).contains(n)).ok_or_else(invalid);
    let extent = |v: &serde_json::Value| coord(v).and_then(|n| if n >= 0 { Ok(n) } else { Err(invalid()) });
    let frame = EmuRect::new(coord(x)?, coord(y)?, extent(width)?, extent(height)?);
    let rotation = data.get("rotation").map_or(Ok(0), |v| v.as_i64()
        .and_then(|n| i32::try_from(n).ok()).ok_or_else(invalid))?;
    let flip = |key| data.get(key).map_or(Ok(false), |v| v.as_bool().ok_or_else(invalid));
    let auto_shape = if let Some(preset) = data.get("preset") {
        let geometry = match preset.as_str() {
            Some("rect") => Geometry::Rect,
            Some("ellipse") => Geometry::Ellipse,
            Some("roundRect") => Geometry::RoundRect {
                radius: data.get("radius").map_or(Ok(16_667), |v| v.as_u64()
                    .filter(|n| *n <= 50_000).map(|n| n as u32).ok_or_else(invalid))?,
            },
            _ => return Err(invalid()),
        };
        let fill = if let Some(fill) = data.get("fill") {
            let Some([rgb, alpha]) = fill.as_array().map(Vec::as_slice) else { return Err(invalid()); };
            let rgb = rgb.as_u64().filter(|n| *n <= 0xffffff).ok_or_else(invalid)?;
            let alpha = alpha.as_u64().and_then(|n| u8::try_from(n).ok()).ok_or_else(invalid)?;
            Fill::Solid(Color { rgb: Rgb(rgb as u32), alpha: ibis_doc_model::Alpha::from_u8(alpha), theme: None })
        } else {
            Fill::None
        };
        Some(AutoShape::new(geometry, fill, None))
    } else {
        None
    };
    let morph_name = data.get("morph_name").map(|name| {
        name.as_str().filter(|name| name.starts_with("!!")).map(str::to_owned).ok_or_else(invalid)
    }).transpose()?;
    Ok(MarkdownShapePlacement {
        frame, rotation, flip_h: flip("flip_h")?, flip_v: flip("flip_v")?, auto_shape, morph_name,
    })
}

pub(super) fn write_markdown_shape_placement(
    out: &mut String,
    shape: &ibis_doc_model::Shape,
    name: Option<&String>,
) {
    use ibis_doc_model::Geometry;
    let EmuRect { x, y, width, height } = shape.frame;
    let mut data = serde_json::json!({ "frame": [x, y, width, height] });
    if shape.rotation != 0 {
        data["rotation"] = shape.rotation.into();
    }
    if shape.flip_h {
        data["flip_h"] = true.into();
    }
    if shape.flip_v {
        data["flip_v"] = true.into();
    }
    if let ShapeKind::Auto(auto) = &shape.kind {
        let preset = match auto.geometry {
            Geometry::Rect => Some("rect"),
            Geometry::Ellipse => Some("ellipse"),
            Geometry::RoundRect { radius } => {
                data["radius"] = radius.into();
                Some("roundRect")
            }
            Geometry::Formula(_) => None,
        };
        if let Some(preset) = preset {
            data["preset"] = preset.into();
            if let Fill::Solid(color) = &auto.fill {
                data["fill"] = serde_json::json!([color.rgb.0, color.alpha.u8()]);
            }
        }
    }
    if let Some(name) = name.filter(|name| name.starts_with("!!")) {
        data["morph_name"] = name.as_str().into();
    }
    out.push_str(PPTX_SHAPE_MARKER);
    out.push_str(&data.to_string().replace("-->", "\\u002d->"));
    out.push_str(" -->\n\n");
}

/// Scale the default slide layout to the document canvas, leaving positioned
/// shapes (explicit Markdown coordinates) in their original units.
pub(super) fn scale_auto_slide_frame(frame: EmuRect, slide: EmuSize) -> EmuRect {
    let standard = EmuSize::WIDESCREEN;
    let x = |value| value * slide.width / standard.width;
    let y = |value| value * slide.height / standard.height;
    EmuRect::new(x(frame.x), y(frame.y), x(frame.width), y(frame.height))
}

/// Open a Markdown document as a PowerPoint presentation, resolving relative image paths against `base_dir`.
pub fn open_markdown_presentation_with_base_dir(
    data: Vec<u8>,
    base_dir: Option<&std::path::Path>,
) -> Result<Opened, Error> {
    open_markdown_presentation_with_in_memory_assets(data, base_dir, None, None, None)
}

/// Open a Markdown document as a PowerPoint presentation, resolving relative image paths and project
/// design systems against `base_dir`, and system design systems against `system_design_systems_dir`.
pub fn open_markdown_presentation_with_design_system_dirs(
    data: Vec<u8>,
    base_dir: Option<&std::path::Path>,
    system_design_systems_dir: Option<&std::path::Path>,
) -> Result<Opened, Error> {
    open_markdown_presentation_with_in_memory_assets(
        data,
        base_dir,
        system_design_systems_dir,
        None,
        None,
    )
}

/// Open a Markdown document as a PowerPoint presentation with optional in-memory CSP SVG icon packs
/// (`path/key -> svg bytes`) and an optional in-memory single-file `brand.yaml` (ideal for WASM / GitHub Vault).
pub fn open_markdown_presentation_with_in_memory_assets(
    data: Vec<u8>,
    base_dir: Option<&std::path::Path>,
    system_design_systems_dir: Option<&std::path::Path>,
    in_memory_icons: Option<&std::collections::BTreeMap<String, Vec<u8>>>,
    in_memory_brand_yaml: Option<&str>,
) -> Result<Opened, Error> {
    let raw_text_buf = String::from_utf8(data)
        .map_err(|_| Error::new("Markdown ファイルが有効な UTF-8 ではありません"))?;
    let raw_trimmed = raw_text_buf.trim_start_matches('\u{feff}');
    let presentation_buf = sorane_mark_bridge::preprocess_presentation_edition(raw_trimmed, base_dir);
    let after_presentation = presentation_buf.as_deref().unwrap_or(raw_trimmed);
    let initial_fm = roundtrip::frontmatter(after_presentation.trim_start()).map(|(m, _)| m);
    let expanded_buf = tech_slides::expand_frontmatter_vars(initial_fm, after_presentation);
    let after_vars = expanded_buf.as_deref().unwrap_or(after_presentation);
    let bar_race_buf = dynamic_slides::expand_bar_race_slides(after_vars);
    let after_race = bar_race_buf.as_deref().unwrap_or(after_vars);
    let code_morph_buf = dynamic_slides::expand_code_morph_slides(after_race);
    let after_code_morph = code_morph_buf.as_deref().unwrap_or(after_race);
    let arch_tour_buf = dynamic_slides::expand_arch_tour_slides(after_code_morph);
    let raw_text = arch_tour_buf.as_deref().unwrap_or(after_code_morph);
    let (frontmatter, body) = roundtrip::frontmatter(raw_text.trim_start())
        .map_or((None, raw_text), |(metadata, body)| (Some(metadata), body));
    let mut builtin_ds_name: Option<String> = None;
    let mut base_pptx_path: Option<std::path::PathBuf> = None;
    let ds_theme = if let Some(brand_yaml) = in_memory_brand_yaml {
        Some(crate::design_system::DesignSystem::from_single_yaml("brand.yaml", brand_yaml)?.theme()?)
    } else {
        match frontmatter.and_then(extract_design_system_name) {
            Some(ds_name) => match crate::design_system::load(&ds_name, base_dir, system_design_systems_dir) {
                Ok(ds) => {
                    base_pptx_path = ds.base_pptx.clone();
                    Some(ds.theme()?)
                }
                Err(_) if slide_layout::is_builtin_theme_name(&ds_name) => {
                    builtin_ds_name = Some(ds_name);
                    None
                }
                Err(err) => return Err(err),
            },
            None => None,
        }
    };
    let is_marp = frontmatter.is_some_and(marp::enabled);
    let heading_dividers = frontmatter.filter(|_| is_marp)
        .map_or_else(Vec::new, |metadata| marp::heading_dividers(metadata, body));
    let mut slide_chunks = split_markdown_slides(raw_text, is_marp, &heading_dividers);
    tech_slides::expand_agenda_directives(&mut slide_chunks);
    let base_pptx_bytes = base_pptx_path
        .as_deref()
        .and_then(|path| std::fs::read(path).ok());
    let has_base_pptx = base_pptx_bytes.is_some();
    let blank = match base_pptx_bytes {
        Some(bytes) => bytes,
        None => crate::blank::blank_file(crate::Kind::Presentation)?,
    };
    let mut opened = crate::save::open(blank)?;
    if has_base_pptx && opened.presentation.slides.len() > slide_chunks.len() {
        opened.presentation.slides.truncate(slide_chunks.len());
    }
    if let Some(theme) = &ds_theme {
        opened.presentation.theme_colors = theme.theme_colors.clone();
        opened.presentation.theme_fonts = Some(theme.theme_fonts.clone());
    } else if let Some(preset) = builtin_ds_name.as_deref().or_else(|| {
        frontmatter.and_then(|fm| {
            fm.lines().find_map(|line| {
                let (k, v) = line.split_once(':')?;
                (k.trim() == "theme").then(|| v.trim().trim_matches(['"', '\'']))
            })
        })
    }) && slide_layout::is_builtin_theme_name(preset)
    {
        let deck_palette = slide_layout::SlidePalette::resolve(None, Some(preset), &[], None, None);
        opened.presentation.theme_colors = deck_palette.to_ooxml_theme_colors();
        opened.presentation.theme_fonts = Some(slide_layout::builtin_theme_fonts(preset));
    }
    if let Some(size) = frontmatter.and_then(|fm| fm.lines().find_map(|line| line.strip_prefix("pptx_size:"))) {
        let [width, height]: [i64; 2] = serde_json::from_str(size)
            .map_err(|_| Error::new("pptx_size の指定が不正です"))?;
        if !(1..=i64::from(i32::MAX)).contains(&width) || !(1..=i64::from(i32::MAX)).contains(&height) {
            return Err(Error::new("pptx_size の指定が不正です"));
        }
        opened.presentation.slide_size = EmuSize::new(width, height);
    } else if is_marp
        && let Some(size) = marp::comment_size(body).or_else(|| frontmatter.and_then(marp::size))
    {
        opened.presentation.slide_size = size;
    } else if let Some(size) = frontmatter
        .and_then(marp::size)
        .filter(|s| s.width != 10_692_000 || frontmatter.is_some_and(|fm| fm.to_ascii_lowercase().contains("landscape") || fm.contains('x') || fm.contains('×')))
    {
        opened.presentation.slide_size = size;
    } else if let Some(size) = ds_theme.as_ref().and_then(|theme| theme.slide_size) {
        opened.presentation.slide_size = size;
    }

    let mut next_shape_id: u64 = 100;
    let mut fresh_shape_id = || {
        next_shape_id += 1;
        ShapeId(next_shape_id)
    };
    let mut next_slide_id: u64 = 256;
    let mut fresh_slide_id = || {
        next_slide_id += 1;
        ibis_doc_model::SlideId(next_slide_id)
    };

    let title_layout = opened
        .presentation
        .layouts
        .first()
        .map(|l| l.id)
        .ok_or_else(|| Error::new("プレゼンテーションレイアウトが見つかりません"))?;
    let content_layout = opened
        .presentation
        .layouts
        .get(1)
        .map(|l| l.id)
        .unwrap_or(title_layout);

    let mut fm_class = frontmatter
        .map(crate::sensitivity::parse_frontmatter_classification)
        .unwrap_or_default();
    let ds_class = ds_theme.as_ref().and_then(|t| t.classification.as_ref());
    if let Some(ref mut label) = fm_class.label {
        let profile_hint = label
            .profile
            .as_deref()
            .or_else(|| ds_class.and_then(|c| c.profile.as_deref()));
        let mut taxonomy =
            crate::sensitivity::ClassificationTaxonomy::resolve_for_dir(base_dir, profile_hint);
        if let Some(c) = ds_class
            && !c.custom_tags.is_empty()
        {
            taxonomy.merge_tag_defs(&c.custom_tags);
        }
        label.resolve_with_taxonomy(&taxonomy);
        label.apply_to_doc_properties(&mut opened.presentation.properties);
    }
    let effective_placement = fm_class
        .placement
        .or_else(|| ds_class.and_then(|c| c.placement))
        .unwrap_or(crate::sensitivity::LabelPlacement::Auto);
    let show_label_on_cover = fm_class
        .show_on_cover
        .or_else(|| ds_class.and_then(|c| c.show_on_cover))
        .unwrap_or(true);
    let doc_meta = frontmatter.and_then(|fm| {
        document_template::parse_presentation_meta(fm, builtin_ds_name.as_deref())
    });
    let pres_profile = ds_theme
        .as_ref()
        .and_then(|t| t.presentation_profile.clone())
        .unwrap_or_default();

    let mut directives = Box::new(marp::Directives::new(frontmatter.unwrap_or_default()));
    let mut outgoing_transition = None;
    for (idx, chunk) in slide_chunks.iter().enumerate() {
        let positioned = chunk.starts_with(PPTX_SLIDE_MARKER);
        let chunk = chunk.strip_prefix(PPTX_SLIDE_MARKER).unwrap_or(chunk);
        let slide_dir = Box::new(directives.parse_slide(chunk, is_marp)?);
        let marp::SlideDirectives {
            body,
            notes,
            page,
            outgoing_transition: next_transition,
            pptx_transition,
            background_color,
            text_color,
            header,
            footer,
            theme,
            layout,
            density,
            animate,
            chart,
            sidebar,
            kicker,
            organization,
            presenter,
            date,
            event,
            classes,
        } = *slide_dir;
        let header = header.map(|h| match fm_class.label.as_ref() {
            Some(label) => label.expand_template(&h),
            None => h,
        });
        let footer = footer.map(|f| match fm_class.label.as_ref() {
            Some(label) => label.expand_template(&f),
            None => f,
        });
        // Marp describes the outgoing boundary. A PPTX transition belongs to
        // the slide entering across that boundary.
        let incoming_transition = std::mem::replace(&mut outgoing_transition, next_transition);
        // The slide layout needs the original fences for diagrams, animations and native shapes.
        let parsed = open_markdown_flow(body.into_bytes(), base_dir, None, MarkdownTarget::Presentation)?;
        let Some(flow) = parsed.presentation.flow.as_ref() else {
            continue;
        };

        let effective_theme = theme.as_deref().or(builtin_ds_name.as_deref());
        let palette = slide_layout::SlidePalette::resolve(
            ds_theme.as_ref(),
            effective_theme,
            &classes,
            background_color,
            text_color,
        );

        // Ensure slide `idx` exists as a writable `NewSlide` in `opened.presentation`.
        let layout_for_slide = if idx == 0 { title_layout } else { content_layout };
        let sid = fresh_slide_id();
        let new_slide = opened.source.new_slide(
            &opened.presentation,
            idx,
            sid,
            layout_for_slide,
            &mut fresh_shape_id,
        )?;
        let mut new_slide = new_slide;
        new_slide.transition = pptx_transition.or(incoming_transition);
        if let Some(color) = if positioned { background_color } else { palette.slide_bg } {
            new_slide.background = Fill::Solid(ibis_doc_model::Color::opaque(color));
        }
        if positioned {
            new_slide.shapes.clear();
            new_slide.placeholders.clear();
        }
        if idx < opened.presentation.slides.len() {
            opened.presentation.slides[idx] = new_slide;
        } else {
            opened.presentation.slides.push(new_slide);
        }

        // Copy media from the parsed chunk into the presentation, remapping MediaId.
        let mut media_remap: HashMap<MediaId, MediaId> = HashMap::new();
        for m in &parsed.presentation.media {
            let new_mid = opened.presentation.add_media(m.format, m.data.to_vec());
            media_remap.insert(m.id, new_mid);
        }

        let mut slide_title: Option<String> = None;
        let mut body_blocks: Vec<&Block> = Vec::new();
        for b in &flow.body {
            if !positioned && slide_title.is_none() {
                if let Block::Paragraph(p) = b {
                    let is_heading = p
                        .style
                        .as_deref()
                        .is_some_and(|s| s.starts_with("Heading"));
                    if is_heading {
                        let t = flow_paragraph_plain_text(p);
                        if !t.trim().is_empty() {
                            slide_title = Some(t.trim().to_string());
                            continue;
                        }
                    }
                }
            }
            body_blocks.push(b);
        }

        let slide_id = opened.presentation.slides[idx].id;
        let slide_size = opened.presentation.slide_size;

        if !positioned {
            run_auto_layout_slide(
                idx,
                slide_id,
                slide_size,
                slide_title,
                &body_blocks,
                &media_remap,
                &mut opened,
                &mut fresh_shape_id,
                base_dir,
                system_design_systems_dir,
                in_memory_icons,
                &palette,
                ds_theme.as_ref(),
                ds_class,
                &fm_class,
                effective_placement,
                show_label_on_cover,
                doc_meta.as_ref(),
                &pres_profile,
                effective_theme,
                background_color,
                text_color,
                header.as_deref(),
                footer.as_deref(),
                page,
                notes,
                layout.as_deref(),
                density.as_deref(),
                animate.as_deref(),
                chart.as_deref(),
                sidebar.as_deref(),
                kicker.as_deref(),
                organization.as_deref(),
                presenter.as_deref(),
                date.as_deref(),
                event.as_deref(),
                &classes,
            )?;
            continue;
        }

        // Positioned slide (`<!-- pptx-slide -->`): keep exact explicit shape coordinates and stack order.
        run_positioned_slide(
            idx,
            slide_id,
            slide_size,
            &body_blocks,
            &media_remap,
            &mut opened,
            &mut fresh_shape_id,
            ds_theme.as_ref(),
            text_color,
            notes,
        )?;
    }

    opened.source.mark_generated_from_markdown();
    Ok(opened)
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn run_auto_layout_slide(
    idx: usize,
    slide_id: ibis_doc_model::SlideId,
    slide_size: EmuSize,
    slide_title: Option<String>,
    body_blocks: &[&Block],
    media_remap: &HashMap<MediaId, MediaId>,
    opened: &mut Opened,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
    base_dir: Option<&std::path::Path>,
    system_design_systems_dir: Option<&std::path::Path>,
    in_memory_icons: Option<&std::collections::BTreeMap<String, Vec<u8>>>,
    palette: &slide_layout::SlidePalette,
    ds_theme: Option<&crate::design_system::DesignSystemTheme>,
    ds_class: Option<&crate::design_system::ClassificationThemeStyle>,
    fm_class: &crate::sensitivity::FrontmatterClassification,
    effective_placement: crate::sensitivity::LabelPlacement,
    show_label_on_cover: bool,
    doc_meta: Option<&document_template::DocumentMeta>,
    pres_profile: &crate::design_system::PresentationTemplateProfile,
    effective_theme: Option<&str>,
    background_color: Option<Rgb>,
    text_color: Option<Rgb>,
    header: Option<&str>,
    footer: Option<&str>,
    page: Option<usize>,
    notes: Option<String>,
    layout: Option<&str>,
    density: Option<&str>,
    animate: Option<&str>,
    chart: Option<&str>,
    sidebar: Option<&str>,
    kicker: Option<&str>,
    organization: Option<&str>,
    presenter: Option<&str>,
    date: Option<&str>,
    event: Option<&str>,
    classes: &[String],
) -> Result<(), Error> {
    let rich_blocks = slide_layout::extract_rich_blocks(
        body_blocks,
        media_remap,
        palette,
        ds_theme,
        text_color,
    );
    let layout_hint = slide_layout::LayoutHint::resolve(layout, classes);
    let animate_mode = slide_layout::AnimateMode::resolve(animate);
    let has_explicit_theme = effective_theme.is_some_and(slide_layout::is_builtin_theme_name);
    let will_have_auto_class_header = fm_class.label.is_some()
        && effective_placement.renders_visual()
        && matches!(
            effective_placement,
            crate::sensitivity::LabelPlacement::Auto
                | crate::sensitivity::LabelPlacement::Badge
                | crate::sensitivity::LabelPlacement::Header
                | crate::sensitivity::LabelPlacement::HeaderAndFooter
        );
    let will_have_auto_class_footer = fm_class.label.as_ref().is_some_and(|l| {
        effective_placement.renders_visual()
            && matches!(
                effective_placement,
                crate::sensitivity::LabelPlacement::Auto
                    | crate::sensitivity::LabelPlacement::Footer
                    | crate::sensitivity::LabelPlacement::HeaderAndFooter
            )
            && (l.format_scope_purpose_line().is_some()
                || ds_class.and_then(|c| c.footer_template.as_ref()).is_some()
                || matches!(
                    effective_placement,
                    crate::sensitivity::LabelPlacement::Footer
                        | crate::sensitivity::LabelPlacement::HeaderAndFooter
                ))
    });
    let mut icon_pack_dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(dir) = base_dir {
        icon_pack_dirs.push(dir.join(".sorane").join("icons"));
        icon_pack_dirs.push(dir.join("icons"));
    }
    if let Some(d) = system_design_systems_dir {
        icon_pack_dirs.push(d.join("icons"));
    }
    let effective_profile = ds_theme
        .and_then(|t| t.presentation_profile.clone())
        .or_else(|| {
            effective_theme.map(crate::design_system::PresentationTemplateProfile::for_preset)
        })
        .unwrap_or_default();
    let effective_org = organization
        .or_else(|| doc_meta.and_then(|m| m.organization.as_deref()));
    let has_classification_badge = fm_class.label.is_some()
        && effective_placement.renders_visual()
        && matches!(
            effective_placement,
            crate::sensitivity::LabelPlacement::Auto
                | crate::sensitivity::LabelPlacement::Badge
                | crate::sensitivity::LabelPlacement::Header
                | crate::sensitivity::LabelPlacement::HeaderAndFooter
        );
    let ctx = slide_layout::AutoLayoutContext {
        slide_index: idx,
        slide_id,
        slide_size,
        slide_title,
        layout_hint,
        density_sheet: density.is_some_and(|d| {
            matches!(
                d.trim().to_ascii_lowercase().as_str(),
                "sheet" | "high" | "dense" | "overview"
            )
        }),
        animate_mode,
        chart_hint: chart,
        palette,
        ds_theme,
        pres_profile: &effective_profile,
        sidebar,
        kicker,
        organization: effective_org,
        cover_presenter: presenter,
        cover_date: date,
        cover_event: event,
        has_classification_badge,
        explicit_bg: background_color,
        explicit_text: text_color,
        has_explicit_theme,
        has_header: header.is_some() || will_have_auto_class_header,
        has_footer: footer.is_some() || will_have_auto_class_footer,
        icon_pack_dirs: &icon_pack_dirs,
        in_memory_icons,
        base_dir,
    };
    let suppress_chrome = (has_explicit_theme
        || matches!(
            layout_hint,
            slide_layout::LayoutHint::Cover
                | slide_layout::LayoutHint::Section
                | slide_layout::LayoutHint::Backcover
        ))
        && slide_layout::is_cover_or_section_slide(&ctx, &rich_blocks);
    slide_layout::layout_auto_slide(
        &ctx,
        rich_blocks,
        &mut opened.presentation,
        &mut opened.source,
        fresh_shape_id,
    )?;
    if opened.presentation.slides[idx].animations.is_empty() {
        slide_layout::apply_slide_animations(
            &mut opened.presentation.slides[idx],
            animate_mode,
        );
    }
    slide_layout::assign_auto_morph_names(&mut opened.presentation.slides, idx);
    let chrome_left_x = sidebar
        .is_some()
        .then(|| slide_layout::sidebar_content_left_x(slide_size));
    let has_top_right_org = effective_org.is_some() && !has_classification_badge;
    if !suppress_chrome && let Some(header_text) = header {
        opened.presentation.slides[idx].shapes.push(slide_layout::header_shape(
            header_text,
            slide_size,
            palette,
            chrome_left_x,
            has_top_right_org,
            fresh_shape_id(),
        ));
    }
    if !suppress_chrome {
        if let Some(footer_text) = footer {
            opened.presentation.slides[idx].shapes.push(slide_layout::footer_shape(
                footer_text,
                slide_size,
                palette,
                chrome_left_x,
                fresh_shape_id(),
            ));
        } else if pres_profile.footer_doc_title
            && let Some(meta) = doc_meta
        {
            let doc_footer = meta.running_doc_title();
            if !doc_footer.is_empty() {
                opened.presentation.slides[idx].shapes.push(slide_layout::footer_shape(
                    &doc_footer,
                    slide_size,
                    palette,
                    chrome_left_x,
                    fresh_shape_id(),
                ));
            }
        }
    }
    if let Some(meta) = doc_meta
        && meta.has_slide_badges()
    {
        let is_cover_slide = idx == 0;
        for (badge_id, badge_shape) in slide_layout::document_meta_badge_shapes(
            meta,
            pres_profile,
            palette,
            slide_size,
            is_cover_slide,
            fresh_shape_id,
        ) {
            opened.presentation.slides[idx].shapes.push(badge_shape);
            opened.presentation.slides[idx].shape_names.insert(
                badge_id,
                slide_layout::DOCUMENT_META_BADGE_SHAPE_NAME.to_string(),
            );
        }
    }
    if idx == 0
        && let Some(logo_path) = pres_profile.cover_logo.as_deref()
    {
        let logo_id = fresh_shape_id();
        if let Some(logo_shape) = slide_layout::cover_logo_shape(
            logo_path,
            slide_size,
            &mut opened.presentation.media,
            logo_id,
        ) {
            opened.presentation.slides[idx].shapes.push(logo_shape);
            opened.presentation.slides[idx].shape_names.insert(
                logo_id,
                slide_layout::COVER_LOGO_SHAPE_NAME.to_string(),
            );
        }
    }
    if let Some(ref label) = fm_class.label
        && effective_placement.renders_visual()
        && (!suppress_chrome || show_label_on_cover)
    {
        use crate::sensitivity::LabelPlacement;
        let bg_override = ds_class
            .and_then(|c| c.badge_bg_overrides.get(&label.level).copied());
        let font_ref = palette.body_font.as_deref();
        if matches!(
            effective_placement,
            LabelPlacement::Auto
                | LabelPlacement::Badge
                | LabelPlacement::Header
                | LabelPlacement::HeaderAndFooter
        ) {
            let badge_id = fresh_shape_id();
            opened.presentation.slides[idx].shapes.push(
                slide_layout::classification_badge_shape(
                    label,
                    slide_size,
                    font_ref,
                    bg_override,
                    badge_id,
                ),
            );
            opened.presentation.slides[idx].shape_names.insert(
                badge_id,
                slide_layout::CLASSIFICATION_BADGE_SHAPE_NAME.to_string(),
            );
        }
        if header.is_none()
            && matches!(
                effective_placement,
                LabelPlacement::Header | LabelPlacement::HeaderAndFooter
            )
        {
            let hdr_text = ds_class
                .and_then(|c| c.header_template.as_deref())
                .map(|t| label.expand_template(t))
                .or_else(|| label.format_scope_purpose_line())
                .unwrap_or_else(|| label.format_banner_text());
            if !hdr_text.trim().is_empty() {
                let hdr_id = fresh_shape_id();
                let color = bg_override.unwrap_or_else(|| label.badge_colors().bg);
                opened.presentation.slides[idx].shapes.push(
                    slide_layout::classification_banner_shape(
                        &hdr_text,
                        true,
                        slide_size,
                        font_ref,
                        color,
                        hdr_id,
                    ),
                );
                opened.presentation.slides[idx].shape_names.insert(
                    hdr_id,
                    slide_layout::CLASSIFICATION_HEADER_SHAPE_NAME.to_string(),
                );
            }
        }
        if footer.is_none()
            && matches!(
                effective_placement,
                LabelPlacement::Auto
                    | LabelPlacement::Footer
                    | LabelPlacement::HeaderAndFooter
            )
        {
            let ftr_text = ds_class
                .and_then(|c| c.footer_template.as_deref())
                .map(|t| label.expand_template(t))
                .or_else(|| {
                    if effective_placement == LabelPlacement::Footer {
                        Some(label.format_banner_text())
                    } else {
                        label.format_scope_purpose_line()
                    }
                });
            if let Some(ftr_text) = ftr_text.filter(|s| !s.trim().is_empty()) {
                let ftr_id = fresh_shape_id();
                opened.presentation.slides[idx].shapes.push(
                    slide_layout::classification_banner_shape(
                        &ftr_text,
                        false,
                        slide_size,
                        font_ref,
                        palette.muted,
                        ftr_id,
                    ),
                );
                opened.presentation.slides[idx].shape_names.insert(
                    ftr_id,
                    slide_layout::CLASSIFICATION_FOOTER_SHAPE_NAME.to_string(),
                );
            }
        }
    }
    if !suppress_chrome && let Some(page) = page {
        let page_color = text_color.or_else(|| palette.is_dark.then_some(palette.text));
        opened.presentation.slides[idx].shapes.push(marp::page_number_shape(
            page,
            slide_size,
            fresh_shape_id(),
            page_color,
        ));
    }
    if let Some(notes) = notes {
        opened.presentation.slides[idx].notes = notes;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn run_positioned_slide(
    idx: usize,
    slide_id: ibis_doc_model::SlideId,
    slide_size: EmuSize,
    body_blocks: &[&Block],
    media_remap: &HashMap<MediaId, MediaId>,
    opened: &mut Opened,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
    ds_theme: Option<&crate::design_system::DesignSystemTheme>,
    text_color: Option<Rgb>,
    notes: Option<String>,
) -> Result<(), Error> {
    enum SlideBlock<'a> {
        Text(Vec<ibis_doc_model::Paragraph>),
        Table(&'a FlowTable),
        Picture(MediaId, EmuSize, &'a ibis_doc_model::AltText),
        Chart(&'a Chart),
    }

    let mut blocks: Vec<(SlideBlock<'_>, Option<MarkdownShapePlacement>)> = Vec::new();
    for b in body_blocks {
        let mut visuals = Vec::new();
        match b {
            Block::Paragraph(p) => {
                let text = flow_paragraph_plain_text(p);
                if text.starts_with(PPTX_SHAPE_MARKER) {
                    blocks.push((SlideBlock::Text(Vec::new()), Some(parse_markdown_shape_placement(&text)?)));
                    continue;
                }
                for r in &p.runs {
                    match &r.kind {
                        FlowRunKind::Picture { media, size, look } => {
                            if let Some(&new_mid) = media_remap.get(media) {
                                visuals.push(SlideBlock::Picture(new_mid, *size, &look.alt_text));
                            }
                        }
                        FlowRunKind::Shape(shape) => {
                            match &shape.kind {
                                ShapeKind::Chart(chart) => visuals.push(SlideBlock::Chart(chart)),
                                ShapeKind::Picture(picture) => {
                                    if let Some(&media) = media_remap.get(&picture.media) {
                                        let size = EmuSize::new(shape.frame.width, shape.frame.height);
                                        visuals.push(SlideBlock::Picture(media, size, &picture.alt_text));
                                    }
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
                if visuals.is_empty()
                    && let Some(paragraph) = flow_paragraph_to_slide_paragraph(p, ds_theme, text_color)
                {
                    if let Some((SlideBlock::Text(paragraphs), _)) = blocks.last_mut() {
                        paragraphs.push(paragraph);
                    } else {
                        blocks.push((SlideBlock::Text(vec![paragraph]), None));
                    }
                }
            }
            Block::Table(tbl) => visuals.push(SlideBlock::Table(tbl)),
        }
        for visual in visuals {
            match blocks.last_mut() {
                Some((slot @ SlideBlock::Text(_), Some(placement)))
                    if matches!(&*slot, SlideBlock::Text(text) if text.is_empty())
                        && placement.auto_shape.is_none() => *slot = visual,
                _ => blocks.push((visual, None)),
            }
        }
    }

    let line_count = |paragraphs: &[ibis_doc_model::Paragraph]| -> i64 {
        paragraphs
            .iter()
            .map(|para| 1 + para.runs.iter().map(|run| run.text.matches('\n').count()).sum::<usize>())
            .sum::<usize>() as i64
    };
    let text_lines: i64 = blocks
        .iter()
        .filter_map(|(block, _)| match block {
            SlideBlock::Text(paragraphs) => Some(line_count(paragraphs)),
            _ => None,
        })
        .sum();
    let visual_count = blocks.iter().filter(|(block, placement)| {
        placement.is_none() && !matches!(block, SlideBlock::Text(_))
    }).count() as i64;

    let text_width = if visual_count > 0 { 5_100_000 } else { 10_668_000 };
    let visual_column = scale_auto_slide_frame(if text_lines == 0 {
        EmuRect::new(762_000, 1_550_000, 10_668_000, 4_750_000)
    } else {
        EmuRect::new(6_160_000, 1_550_000, 5_270_000, 4_750_000)
    }, slide_size);
    let visual_count = visual_count.max(1);
    let visual_gap = (visual_column.height / 25).min(visual_column.height / visual_count / 4);
    let visual_height = visual_column.height - visual_gap * (visual_count - 1);
    let mut used_lines = 0;
    let mut visual_index = 0;
    for (block, mut placement) in blocks {
        let before = opened.presentation.slides[idx].shapes.len();
        let visual_frame = if let Some(placement) = &placement {
            placement.frame
        } else if matches!(block, SlideBlock::Text(_)) {
            visual_column
        } else {
            let top = visual_height * visual_index / visual_count;
            visual_index += 1;
            let bottom = visual_height * visual_index / visual_count;
            EmuRect::new(
                visual_column.x, visual_column.y + top + visual_gap * (visual_index - 1),
                visual_column.width, bottom - top,
            )
        };
        match block {
            SlideBlock::Text(paragraphs) => {
                let top = 4_750_000 * used_lines / text_lines.max(1);
                used_lines += line_count(&paragraphs);
                let bottom = 4_750_000 * used_lines / text_lines.max(1);
                let frame = scale_auto_slide_frame(
                    EmuRect::new(762_000, 1_550_000 + top, text_width, bottom - top),
                    slide_size,
                );
                let mut shape = ibis_doc_model::Shape {
                    id: fresh_shape_id(),
                    frame,
                    rotation: 0,
                    flip_h: false,
                    flip_v: false,
                    kind: ShapeKind::TextBox(Default::default()),
                    floating: None,
                };
                if let Some(mut auto) = placement.as_mut().and_then(|place| place.auto_shape.take()) {
                    if !paragraphs.is_empty() {
                        auto.text = Some(ibis_doc_model::TextBody { paragraphs, ..Default::default() });
                    }
                    shape.kind = ShapeKind::Auto(auto);
                } else if let Some(body) = shape_text_body_mut(&mut shape.kind) {
                    body.paragraphs = paragraphs;
                }
                opened.presentation.slides[idx].shapes.push(shape);
            }
            SlideBlock::Table(tbl) => {
                let sid = fresh_shape_id();
                let slide_tbl = flow_table_to_slide_table(tbl, visual_frame.width, ds_theme);
                opened.presentation.slides[idx].shapes.push(ibis_doc_model::Shape {
                    id: sid,
                    frame: visual_frame,
                    rotation: 0,
                    flip_h: false,
                    flip_v: false,
                    kind: ShapeKind::Table(Box::new(slide_tbl)),
                    floating: None,
                });
            }
            SlideBlock::Picture(mid, size, alt_text) => {
                let sid = fresh_shape_id();
                let frame = fit_size_in_rect(size, visual_frame);
                if !alt_text.title.is_empty() || !alt_text.description.is_empty() {
                    opened.presentation.slides[idx]
                        .shape_alt_texts
                        .insert(sid, alt_text.clone());
                }
                opened.presentation.slides[idx].shapes.push(ibis_doc_model::Shape {
                    id: sid,
                    frame,
                    rotation: 0,
                    flip_h: false,
                    flip_v: false,
                    kind: ShapeKind::Picture(ibis_doc_model::Picture {
                        media: mid,
                        crop: ibis_doc_model::Crop::default(),
                        stroke: None,
                        corner: 0,
                        duotone: None,
                        clear: None,
                        luminance: None,
                        clip: None,
                        shadow: None,
                        reflection: None,
                        soft_edge: None,
                        alt_text: alt_text.clone(),
                        decorative: false,
                        name: format!("Picture {}", sid.0),
                        geometry: None,
                        effects: ibis_doc_model::BlipEffects::default(),
                        tile: None,
                        fill_rect: None,
                        artistic_effect: None,
                    }),
                    floating: None,
                });
            }
            SlideBlock::Chart(src_chart) => {
                let sid = fresh_shape_id();
                let kind = infer_new_chart_kind(src_chart);
                let mut chart_shape = opened.source.new_chart_kind(
                    &opened.presentation,
                    slide_id,
                    sid,
                    visual_frame,
                    kind,
                )?;
                if let ShapeKind::Chart(cbox) = &mut chart_shape.kind {
                    let mut chart = (**cbox).clone();
                    prepare_chart_group_sizes(&mut chart, src_chart);
                    let is_mermaid = src_chart.mermaid_source.as_str().is_some();
                    let chart_data = if is_mermaid {
                        crate::save::pptx_chart_data::workbook_from_mermaid_chart(src_chart)
                    } else {
                        crate::save::pptx_chart_data::workbook_from_chart(src_chart)
                    };
                    if let Ok(chart_data) = chart_data {
                        if let Ok(wb_pres) = crate::read(&chart_data.workbook) {
                            chart = crate::save::pptx_chart_data::chart_from_data(
                                &chart,
                                &wb_pres,
                                &chart_data.series,
                            );
                            chart.title = match (chart.title.take(), &src_chart.title) {
                                (Some(mut existing), Some(src_t)) => {
                                    existing.text = src_t.text.clone();
                                    existing.at = src_t.at;
                                    Some(existing)
                                }
                                (_, other) => other.clone(),
                            };
                            apply_source_chart_formatting(&mut chart, src_chart);
                            opened.source.set_chart_data(sid, chart.clone(), chart_data);
                        }
                    }
                    chart.mermaid_source = src_chart.mermaid_source.clone();
                    *cbox = Box::new(chart);
                }
                if let ShapeKind::Chart(chart) = &chart_shape.kind
                    && let Some(source) = chart.mermaid_source.as_str()
                {
                    opened.presentation.slides[idx].shape_alt_texts.insert(
                        sid,
                        ibis_doc_model::AltText {
                            title: "__mermaid__".to_string(),
                            description: source.to_string(),
                        },
                    );
                }
                opened.presentation.slides[idx].shapes.push(chart_shape);
            }
        }
        if let Some(placement) = placement {
            let slide = &mut opened.presentation.slides[idx];
            let shape = &mut slide.shapes[before];
            if let Some(name) = placement.morph_name {
                slide.shape_names.insert(shape.id, name);
            }
            shape.frame = placement.frame;
            shape.rotation = placement.rotation;
            shape.flip_h = placement.flip_h;
            shape.flip_v = placement.flip_v;
        }
    }

    if let Some(notes) = notes {
        opened.presentation.slides[idx].notes = notes;
    }
    Ok(())
}

/// Export a PowerPoint `Presentation` to Markdown (`---`-separated slides).
pub fn export_presentation_markdown(p: &Presentation) -> String {
    let mut out = String::from("---\nmarp: true\nx-ibis-format: presentation\n");
    if let Some(preset) = marp::size_preset(p.slide_size) {
        out.push_str(&format!("size: {preset}\n"));
    }
    if let Some(label) = crate::sensitivity::SensitivityLabel::from_doc_properties(&p.properties) {
        if let Some(profile) = label.profile.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(
                "classification_profile: {}\n",
                quote_yaml_if_needed(profile)
            ));
        }
        out.push_str(&format!(
            "sensitivity: {}\n",
            quote_yaml_if_needed(&label.display_name)
        ));
        let clean_tags: Vec<String> = label
            .tags
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .map(quote_yaml_if_needed)
            .collect();
        if !clean_tags.is_empty() {
            out.push_str(&format!("classification_tags: [{}]\n", clean_tags.join(", ")));
        }
        if let Some(scope) = label.distribution_scope.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(
                "distribution_scope: {}\n",
                quote_yaml_if_needed(scope)
            ));
        }
        if let Some(purpose) = label.distribution_purpose.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(
                "distribution_purpose: {}\n",
                quote_yaml_if_needed(purpose)
            ));
        }
        if let Some(notice) = label.handling_notice.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(
                "handling_notice: {}\n",
                quote_yaml_if_needed(notice)
            ));
        }
        if let Some(owner) = label.owner.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(
                "classification_owner: {}\n",
                quote_yaml_if_needed(owner)
            ));
        }
        if let Some(contact) = label.contact.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(
                "classification_contact: {}\n",
                quote_yaml_if_needed(contact)
            ));
        }
        if let Some(until) = label.valid_until.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(
                "valid_until: {}\n",
                quote_yaml_if_needed(until)
            ));
        }
    }
    out.push_str(&format!("pptx_size: [{},{}]\n---\n\n", p.slide_size.width, p.slide_size.height));
    for (idx, slide) in p.slides.iter().enumerate() {
        if idx > 0 {
            out.push_str("\n---\n\n");
        }
        out.push_str(PPTX_SLIDE_MARKER);
        out.push_str("\n\n");
        if let Some(transition) = slide.transition.as_ref()
            && (idx == 0 || marp::needs_pptx_transition(transition))
        {
            marp::write_pptx_transition(transition, &mut out);
        }
        if let Some(transition) = p.slides.get(idx + 1).and_then(|next| next.transition.as_ref())
            && !marp::needs_pptx_transition(transition)
        {
            marp::write_transition(transition, &mut out);
        }
        if let Fill::Solid(color) = &slide.background
            && color.alpha.is_opaque() && color.rgb != Rgb::WHITE
        {
            out.push_str(&format!("<!-- _backgroundColor: #{:06X} -->\n\n", color.rgb.0));
        }
        let mut text_colors = slide.shapes.iter()
            .filter_map(|shape| shape.text_body())
            .flat_map(|body| &body.paragraphs)
            .flat_map(|paragraph| &paragraph.runs)
            .filter(|run| !run.text.trim().is_empty())
            .map(|run| if run.style.fill.is_none() { run.style.color } else { None });
        if let Some(Some(color)) = text_colors.next()
            && color != Rgb::BLACK
            && text_colors.all(|candidate| candidate == Some(color))
        {
            out.push_str(&format!("<!-- _color: #{:06X} -->\n\n", color.0));
        }
        let mut emitted_title = false;
        for shape in &slide.shapes {
            let position = out.len();
            write_markdown_shape_placement(&mut out, shape, slide.shape_names.get(&shape.id));
            match &shape.kind {
                ShapeKind::TextBox(body) | ShapeKind::Auto(ibis_doc_model::AutoShape { text: Some(body), .. }) => {
                    let mut paragraphs = body.paragraphs.as_slice();
                    if !emitted_title
                        && let Some((first, remaining)) = paragraphs.split_first()
                    {
                        let first_line: String = first.runs.iter().map(|run| run.text.as_str()).collect();
                        if !first_line.trim().is_empty() && !is_literal_diagram_fence(&first_line) {
                            out.push_str("# ");
                            out.push_str(first_line.trim());
                            out.push_str("\n\n");
                            emitted_title = true;
                            paragraphs = remaining;
                        }
                    }
                    for para in paragraphs {
                        serialize_slide_paragraph(para, &mut out);
                    }
                }
                ShapeKind::Auto(auto) if !matches!(auto.geometry, ibis_doc_model::Geometry::Formula(_)) => {}
                ShapeKind::Table(tbl) => serialize_slide_table(tbl, &mut out),
                ShapeKind::Picture(pic) => {
                    let alt = slide
                        .shape_alt_texts
                        .get(&shape.id)
                        .unwrap_or(&pic.alt_text);
                    if alt.title == "__mermaid__" {
                        write_mermaid_fence(&alt.description, &mut out);
                    } else if let Some(fence) = crate::bpmn::source_fence(&alt.title) {
                        write_named_fence(fence, &alt.description, &mut out);
                    } else if let Some((info, source)) = sorane_mark_bridge::legacy_browser_html_source_parts(alt)
                        .or_else(|| design_spec::source_parts(alt))
                        .or_else(|| sorane_mark_bridge::source_parts(alt))
                    {
                        write_named_fence(info, source, &mut out);
                    } else if alt.title == "__plantuml__" || alt.title.starts_with("__plantuml__:") {
                        let fence = alt
                            .title
                            .strip_prefix("__plantuml__:")
                            .filter(|lang| !lang.is_empty())
                            .unwrap_or("plantuml");
                        write_named_fence(fence, &alt.description, &mut out);
                    } else if let Some(media) = p.media(pic.media) {
                        use base64::Engine as _;
                        let mime = match media.format {
                            MediaFormat::Png => "image/png",
                            MediaFormat::Jpeg => "image/jpeg",
                            MediaFormat::Gif => "image/gif",
                            MediaFormat::Webp => "image/webp",
                            MediaFormat::Svg => "image/svg+xml",
                            MediaFormat::Emf => "image/x-emf",
                            MediaFormat::Wmf => "image/x-wmf",
                            _ => "application/octet-stream",
                        };
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&media.data);
                        out.push_str(&format!("![{}](data:{mime};base64,{b64})\n\n", encode_picture_label(&alt.description)));
                    } else {
                        out.truncate(position);
                    }
                }
                ShapeKind::Chart(chart) => {
                    let from_alt = slide
                        .shape_alt_texts
                        .get(&shape.id)
                        .filter(|alt| alt.title == "__mermaid__")
                        .map(|alt| alt.description.as_str());
                    let _ = serialize_chart(chart, from_alt, &mut out);
                }
                _ => out.truncate(position),
            }
        }
        marp::write_notes(&slide.notes, &mut out);
    }
    out
}

pub(super) fn serialize_slide_paragraph(para: &ibis_doc_model::Paragraph, out: &mut String) {
    let text: String = para.runs.iter().map(|r| r.text.as_str()).collect();
    if let Some(fence) = literal_diagram_fence(&text) {
        out.push_str(fence);
        out.push_str("\n\n");
        return;
    }
    if text.trim().is_empty() {
        return;
    }
    if let Some(b) = &para.bullet {
        if b.auto.is_some() {
            out.push_str("1. ");
        } else {
            out.push_str("- ");
        }
    }
    out.push_str(text.trim());
    out.push('\n');
    if para.bullet.is_none() {
        out.push('\n');
    }
}

pub(super) fn split_markdown_slides(text: &str, is_marp: bool, heading_dividers: &[u8]) -> Vec<String> {
    let text = text.trim();
    let body = roundtrip::frontmatter(text).map_or(text, |(_, body)| body.trim());

    let mut chunks: Vec<String> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut has_content = false;
    let mut in_fence = None;
    let mut lines = body.lines();
    while let Some(line) = lines.next() {
        let t = line.trim();
        if is_fenced_line(t, &mut in_fence) {
            cur.push(line);
            has_content = true;
            continue;
        }
        if let Some(comment) = marp::block_comment(line, lines.clone()) {
            cur.push(line);
            cur.extend(lines.by_ref().take(comment.following_lines));
            continue;
        }
        let ruler = matches!(t, "---" | "***" | "___") || (is_marp && is_horizontal_rule(t));
        let divided_heading = has_content && parse_atx_heading(line)
            .is_some_and(|(level, _)| heading_dividers.contains(&level));
        if ruler || divided_heading {
            let joined = cur.join("\n").trim().to_string();
            if !joined.is_empty() {
                chunks.push(joined);
            }
            cur.clear();
            has_content = false;
        }
        if !ruler {
            cur.push(line);
            has_content |= !t.is_empty();
        }
    }
    let last = cur.join("\n").trim().to_string();
    if !last.is_empty() {
        chunks.push(last);
    }

    if !is_marp && chunks.len() <= 1 && !body.starts_with(PPTX_SLIDE_MARKER) {
        // Fallback: split on top-level `# ` headings if multiple exist.
        let mut h_chunks: Vec<String> = Vec::new();
        let mut h_cur: Vec<&str> = Vec::new();
        let mut in_fence = None;
        let mut lines = body.lines();
        while let Some(line) = lines.next() {
            if is_fenced_line(line.trim(), &mut in_fence) {
                h_cur.push(line);
                continue;
            }
            if let Some(comment) = marp::block_comment(line, lines.clone()) {
                h_cur.push(line);
                h_cur.extend(lines.by_ref().take(comment.following_lines));
                continue;
            }
            if line.starts_with("# ") && !h_cur.is_empty() {
                let s = h_cur.join("\n").trim().to_string();
                if !s.is_empty() {
                    h_chunks.push(s);
                }
                h_cur.clear();
            }
            h_cur.push(line);
        }
        let s = h_cur.join("\n").trim().to_string();
        if !s.is_empty() {
            h_chunks.push(s);
        }
        if h_chunks.len() > 1 {
            return h_chunks;
        }
    }

    if chunks.is_empty() {
        vec![String::new()]
    } else {
        chunks
    }
}

pub(super) fn shape_text_body_mut(kind: &mut ShapeKind) -> Option<&mut ibis_doc_model::TextBody> {
    match kind {
        ShapeKind::TextBox(body) => Some(body),
        ShapeKind::Auto(auto) => {
            if auto.text.is_none() {
                auto.text = Some(ibis_doc_model::TextBody::default());
            }
            auto.text.as_mut()
        }
        _ => None,
    }
}

pub(crate) fn flow_paragraph_plain_text(p: &FlowParagraph) -> String {
    let mut out = String::new();
    for r in &p.runs {
        if let FlowRunKind::Text(t) = &r.kind {
            out.push_str(t);
        }
    }
    out
}

pub(super) fn flow_paragraph_to_slide_paragraph(
    p: &FlowParagraph,
    ds_theme: Option<&crate::design_system::DesignSystemTheme>,
    text_color: Option<Rgb>,
) -> Option<ibis_doc_model::Paragraph> {
    let mut code = String::new();
    for run in &p.runs {
        match &run.kind {
            FlowRunKind::Text(text) => code.push_str(text),
            FlowRunKind::LineBreak => code.push('\n'),
            FlowRunKind::Tab => code.push('\t'),
            _ => {}
        }
    }
    if is_literal_diagram_fence(&code) {
        return Some(ibis_doc_model::Paragraph {
            runs: vec![ibis_doc_model::Run { text: code, style: Default::default() }],
            ..Default::default()
        });
    }

    let body_size = ds_theme.map_or(1800, |theme| theme.slide_body_hp);
    let body_font = ds_theme.and_then(|theme| theme.body_font.clone());
    let body_color = text_color.or_else(|| ds_theme.map(|theme| theme.text));
    let mut runs: Vec<ibis_doc_model::Run> = Vec::new();
    for r in &p.runs {
        if let FlowRunKind::Text(t) = &r.kind {
            runs.push(ibis_doc_model::Run {
                text: t.clone(),
                style: ibis_doc_model::RunStyle {
                    bold: r.format.bold,
                    italic: r.format.italic,
                    font_size: Some(body_size),
                    font: body_font.clone(),
                    color: r.format.color.or(body_color),
                    ..ibis_doc_model::RunStyle::default()
                },
            });
        }
    }
    if runs.is_empty() {
        return None;
    }
    let bullet = p.list.map(|ListRef { num_id, .. }| ibis_doc_model::Bullet {
        text: if num_id == 2 { "1.".to_string() } else { "•".to_string() },
        picture: None,
        size: 100_000,
        color: None,
        color_theme: None,
        auto: None,
        symbol: None,
        font: None,
    });
    Some(ibis_doc_model::Paragraph {
        runs,
        bullet,
        space_after: 600,
        ..ibis_doc_model::Paragraph::default()
    })
}

pub(super) fn serialize_slide_table(table: &ibis_doc_model::Table, out: &mut String) {
    if table.rows.is_empty() || table.columns.is_empty() {
        return;
    }
    let columns = table.columns.len();
    let mut vertical = HashMap::new();
    for (r, row) in table.rows.iter().enumerate() {
        out.push('|');
        for c in 0..columns {
            out.push(' ');
            if (r, c) == (0, 0) && !table.style_options.first_row {
                out.push_str(PPTX_NO_TABLE_HEADER);
                out.push(' ');
            }
            if let Some(cell) = row.cells.get(c).filter(|cell| !cell.merged) {
                let text = cell.text.paragraphs.iter()
                    .map(|paragraph| paragraph.runs.iter().map(|run| run.text.as_str()).collect::<String>())
                    .collect::<Vec<_>>().join(" ");
                out.push_str(&text.trim().replace('|', "\\|").replace('\n', "<br>"));
                let span = (cell.column_span as usize).max(1).min(columns - c);
                let row_span = (cell.row_span as usize).max(1).min(table.rows.len() - r);
                if span > 1 {
                    out.push_str(&format!(" <!-- colspan:{span} -->"));
                }
                if row_span > 1 {
                    vertical.insert(c, (r + row_span, span));
                    out.push_str(" <!-- vmerge:start -->");
                }
            } else if let Some(&(end, span)) = vertical.get(&c).filter(|&&(end, _)| r < end) {
                if span > 1 {
                    out.push_str(&format!("<!-- colspan:{span} --> "));
                }
                out.push_str("<!-- vmerge:continue -->");
                if r + 1 == end {
                    vertical.remove(&c);
                }
            }
            out.push_str(" |");
        }
        out.push('\n');
        if r == 0 {
            out.push('|');
            for _ in 0..columns {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }
    out.push('\n');
}

pub(super) fn flow_table_to_slide_table(
    tbl: &FlowTable,
    total_width: Emu,
    ds_theme: Option<&crate::design_system::DesignSystemTheme>,
) -> ibis_doc_model::Table {
    let cols = tbl.columns.len().max(1);
    let columns = vec![total_width / cols as i64; cols];
    let covered = ibis_doc_model::TableCell {
        text: ibis_doc_model::TextBody::default(),
        fill: Fill::None,
        borders: ibis_doc_model::CellBorders::default(),
        column_span: 1,
        row_span: 1,
        merged: true,
    };
    let mut vertical: HashMap<usize, usize> = HashMap::new();
    let mut rows: Vec<ibis_doc_model::TableRow> = Vec::new();
    for row in &tbl.rows {
        let mut cells = Vec::new();
        let mut continuing = HashMap::new();
        for cell in &row.cells {
            let column = cells.len();
            let span = cell.span.max(1);
            if cell.merge == VerticalMerge::Continue && let Some(&origin) = vertical.get(&column) {
                rows[origin].cells[column].row_span += 1;
                continuing.insert(column, origin);
                cells.extend(std::iter::repeat_n(covered.clone(), span as usize));
                continue;
            }
            if cell.merge == VerticalMerge::Start {
                continuing.insert(column, rows.len());
            }
            cells.push(ibis_doc_model::TableCell {
                text: ibis_doc_model::TextBody {
                    paragraphs: cell.blocks.iter().filter_map(|block| match block {
                        Block::Paragraph(paragraph) => flow_paragraph_to_slide_paragraph(paragraph, ds_theme, None),
                        _ => None,
                    }).collect(),
                    ..ibis_doc_model::TextBody::default()
                },
                fill: Fill::None,
                borders: ibis_doc_model::CellBorders::default(),
                column_span: span,
                row_span: 1,
                merged: false,
            });
            cells.extend(std::iter::repeat_n(covered.clone(), (span - 1) as usize));
        }
        rows.push(ibis_doc_model::TableRow { height: 370_840, cells, source: None });
        vertical = continuing;
    }
    ibis_doc_model::Table {
        columns,
        rows,
        column_sources: Vec::new(),
        style_options: ibis_doc_model::TableStyleOptions {
            first_row: tbl.rows.first().is_some_and(|row| row.header),
            ..Default::default()
        },
        style_id: None,
        right_to_left: false,
    }
}

pub(super) fn fit_size_in_rect(size: EmuSize, rect: EmuRect) -> EmuRect {
    let w = size.width.max(1);
    let h = size.height.max(1);
    let rw = rect.width.max(1);
    let rh = rect.height.max(1);
    let scale = (rw as f64 / w as f64).min(rh as f64 / h as f64).min(1.0);
    let fw = (w as f64 * scale) as i64;
    let fh = (h as f64 * scale) as i64;
    EmuRect::new(
        rect.x + (rw - fw) / 2,
        rect.y + (rh - fh) / 2,
        fw,
        fh,
    )
}

