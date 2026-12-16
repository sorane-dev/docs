// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Marp syntax that can be represented by editable PowerPoint objects.

use ibis_doc_model::{EmuSize, Rgb, model::Transition, transition_catalog};

pub(super) fn enabled(metadata: &str) -> bool {
    metadata
        .lines()
        .filter_map(setting)
        .any(|(key, value)| key.eq_ignore_ascii_case("marp") && value.eq_ignore_ascii_case("true"))
}

fn parse_slide_length_emu(raw: &str) -> Option<i64> {
    let s = raw.trim().to_ascii_lowercase();
    if let Some(v) = s.strip_suffix("pt") {
        v.trim().parse::<f64>().ok().filter(|n| *n > 0.0).map(|n| (n * 12_700.0).round() as i64)
    } else if let Some(v) = s.strip_suffix("mm") {
        v.trim().parse::<f64>().ok().filter(|n| *n > 0.0).map(|n| (n * 36_000.0).round() as i64)
    } else if let Some(v) = s.strip_suffix("cm") {
        v.trim().parse::<f64>().ok().filter(|n| *n > 0.0).map(|n| (n * 360_000.0).round() as i64)
    } else if let Some(v) = s.strip_suffix("in") {
        v.trim().parse::<f64>().ok().filter(|n| *n > 0.0).map(|n| (n * 914_400.0).round() as i64)
    } else if let Some(v) = s.strip_suffix("px") {
        v.trim().parse::<f64>().ok().filter(|n| *n > 0.0).map(|n| (n * 9_525.0).round() as i64)
    } else {
        s.parse::<f64>().ok().filter(|n| *n > 0.0).map(|n| (n * 9_525.0).round() as i64)
    }
}

pub(super) fn size(metadata: &str) -> Option<EmuSize> {
    // 96 CSS pixels per inch, 914400 EMU per inch.
    let (_, preset) = metadata
        .lines()
        .filter_map(setting)
        .find(|(key, _)| *key == "size")?;
    let low = preset.trim().to_ascii_lowercase().replace('_', "-");
    match low.as_str() {
        "16:9" => Some(EmuSize::new(1280 * 9525, 720 * 9525)),
        "4:3" => Some(EmuSize::new(960 * 9525, 720 * 9525)),
        "a4" | "a4-landscape" => Some(EmuSize::new(10_692_000, 7_560_000)),
        "a4-portrait" => Some(EmuSize::new(7_560_000, 10_692_000)),
        "b4-landscape" => Some(EmuSize::new(13_104_000, 9_252_000)),
        _ => {
            let (rw, rh) = preset.split_once(['x', '×', 'X'])?;
            let w = parse_slide_length_emu(rw)?;
            let h = parse_slide_length_emu(rh)?;
            (w <= i64::from(i32::MAX) && h <= i64::from(i32::MAX)).then_some(EmuSize::new(w, h))
        }
    }
}

pub(super) fn comment_size(body: &str) -> Option<EmuSize> {
    let mut lines = body.lines();
    let mut fence = None;
    let mut selected = None;
    while let Some(line) = lines.next() {
        if !super::is_fenced_line(line.trim(), &mut fence)
            && let Some(comment) = block_comment(line, lines.clone())
        {
            if !comment.text.trim_start().starts_with("notes:") {
                selected = size(&comment.text).or(selected);
            }
            lines.by_ref().take(comment.following_lines).for_each(drop);
        }
    }
    selected
}

pub(super) fn heading_dividers(metadata: &str, body: &str) -> Vec<u8> {
    fn value(text: &str) -> Option<&str> {
        text.lines()
            .filter_map(setting)
            .filter_map(|(key, value)| (key == "headingDivider").then_some(value))
            .last()
    }
    let settings = serde_saphyr::from_str::<serde_json::Map<String, serde_json::Value>>(metadata);
    let mut selected = settings
        .ok()
        .and_then(|settings| settings.get("headingDivider").cloned())
        .map(|value| match value {
            serde_json::Value::String(value) => value,
            _ => value.to_string(),
        })
        .or_else(|| value(metadata).map(str::to_owned));
    let mut lines = body.lines();
    let mut fence = None;
    while let Some(line) = lines.next() {
        if !super::is_fenced_line(line.trim(), &mut fence)
            && let Some(comment) = block_comment(line, lines.clone())
        {
            if !comment.text.trim_start().starts_with("notes:")
                && let Some(override_value) = value(&comment.text)
            {
                selected = Some(override_value.to_owned());
            }
            lines.by_ref().take(comment.following_lines).for_each(drop);
        }
    }
    let Some(selected) = selected else {
        return Vec::new();
    };
    if let Ok(level) = selected.parse::<u8>() {
        return if (1..=6).contains(&level) {
            (1..=level).collect()
        } else {
            Vec::new()
        };
    }
    serde_json::from_str::<Vec<u8>>(&selected)
        .ok()
        .filter(|levels| levels.iter().all(|level| (1..=6).contains(level)))
        .unwrap_or_default()
}

pub(super) fn size_preset(size: EmuSize) -> Option<&'static str> {
    let (width, height) = (i128::from(size.width), i128::from(size.height));
    if size.width == 10_692_000 && size.height == 7_560_000 {
        Some("A4-landscape")
    } else if size.width == 7_560_000 && size.height == 10_692_000 {
        Some("A4-portrait")
    } else if width * 9 == height * 16 {
        Some("16:9")
    } else if width * 3 == height * 4 {
        Some("4:3")
    } else {
        None
    }
}

fn setting(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once(':')?;
    Some((key.trim(), value.trim().trim_matches(['"', '\''])))
}

pub(super) struct BlockComment {
    pub following_lines: usize,
    text: String,
}

pub(super) fn block_comment<'a>(
    line: &'a str,
    following: std::str::Lines<'a>,
) -> Option<BlockComment> {
    let first = line.trim_start().strip_prefix("<!--")?;
    let mut text = String::new();
    for (following_lines, line) in std::iter::once(first).chain(following).enumerate() {
        if let Some((end, suffix)) = line.split_once("-->") {
            if !suffix.trim().is_empty() {
                return None;
            }
            text.push_str(end);
            return Some(BlockComment {
                following_lines,
                text,
            });
        }
        text.push_str(line);
        text.push('\n');
    }
    None
}

fn is_directive(text: &str) -> bool {
    text.lines().filter_map(setting).any(|(key, _)| {
        matches!(
            key.trim_start_matches('_'),
            "marp"
                | "theme"
                | "size"
                | "headingDivider"
                | "math"
                | "paginate"
                | "header"
                | "footer"
                | "class"
                | "color"
                | "backgroundColor"
                | "backgroundImage"
                | "backgroundPosition"
                | "backgroundRepeat"
                | "backgroundSize"
                | "style"
                | "title"
                | "description"
                | "author"
                | "keywords"
                | "url"
                | "image"
                | "lang"
                | "transition"
                | "layout"
                | "density"
                | "animate"
                | "chart"
                | "sidebar"
                | "kicker"
                | "organization"
                | "presenter"
                | "date"
                | "event"
                | "sensitivity"
                | "confidentiality"
                | "classification"
                | "classification_profile"
                | "classification_tags"
                | "handling_tags"
                | "restriction_tags"
                | "classification_owner"
                | "classification_contact"
                | "distribution_scope"
                | "distribution_purpose"
                | "handling_notice"
                | "label_placement"
                | "label_on_cover"
                | "格付"
                | "取扱制限"
                | "連絡先"
        )
    })
}

pub(super) fn write_notes(notes: &str, out: &mut String) {
    let notes = notes.trim();
    if notes.is_empty() {
        return;
    }
    out.push_str("<!-- ");
    if notes.starts_with("pptx-") || notes.starts_with("notes:") || is_directive(notes) {
        out.push_str("notes: ");
    }
    out.push_str(notes);
    out.push_str(" -->\n\n");
}

#[derive(Clone, Copy, Default)]
enum PageMode {
    Show,
    #[default]
    Hide,
    Hold,
    Skip,
}

impl PageMode {
    fn parse(value: &str) -> Self {
        match value.to_ascii_lowercase().as_str() {
            "true" => Self::Show,
            "hold" => Self::Hold,
            "skip" => Self::Skip,
            _ => Self::Hide,
        }
    }
}

const TRANSITION_EFFECTS: &[&str] = &["fade", "push", "wipe"];
const PPTX_TRANSITION_PREFIX: &str = "pptx-transition:";

#[derive(serde::Deserialize, serde::Serialize)]
struct PptxTransition {
    effect: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    direction: Option<String>,
    duration_ms: u32,
    advance_on_click: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    advance_after_ms: Option<u32>,
}

fn parse_pptx_transition(value: &str) -> Result<Transition, crate::Error> {
    let invalid = || crate::Error::new("pptx-transition の指定が不正です");
    let data: PptxTransition = serde_json::from_str(value).map_err(|_| invalid())?;
    if (!data.effect.is_empty() && transition_catalog::effect_of(&data.effect).is_none())
        || data.advance_after_ms.is_some_and(|after| after > i32::MAX as u32)
    {
        return Err(invalid());
    }
    Ok(Transition {
        effect: data.effect,
        direction: data.direction,
        duration: data.duration_ms,
        on_click: data.advance_on_click,
        after: data.advance_after_ms,
        sound: None,
    })
}

pub(super) fn needs_pptx_transition(transition: &Transition) -> bool {
    !TRANSITION_EFFECTS.contains(&transition.effect.as_str())
        || transition.direction.as_deref().is_some_and(|direction| {
            match transition.effect.as_str() {
                "fade" => !direction.is_empty(),
                "push" | "wipe" => direction != "l",
                _ => true,
            }
        })
        || !transition.on_click
        || transition.after.is_some()
}

pub(super) fn write_pptx_transition(transition: &Transition, out: &mut String) {
    // Unknown effects cannot be safely synthesized as new PPTX elements.
    if !transition.effect.is_empty() && transition_catalog::effect_of(&transition.effect).is_none() {
        return;
    }
    let data = PptxTransition {
        effect: transition.effect.clone(),
        direction: transition.direction.clone(),
        duration_ms: transition.duration,
        advance_on_click: transition.on_click,
        advance_after_ms: transition.after.filter(|after| *after <= i32::MAX as u32),
    };
    let encoded = serde_json::to_string(&data).expect("PPTX transition is serializable");
    let encoded = encoded.replace("-->", "\\u002d->");
    out.push_str(&format!("<!-- {PPTX_TRANSITION_PREFIX}{encoded} -->\n\n"));
}

fn parse_transition(value: &str) -> Option<Transition> {
    let mut parts = value.split_whitespace();
    let effect = parts.next()?;
    if !TRANSITION_EFFECTS.contains(&effect) && effect != "morph" {
        return None;
    }
    let duration = match parts.next() {
        None => if effect == "morph" { 650 } else { 500 },
        Some(duration) => {
            let (number, scale) = if let Some(ms) = duration.strip_suffix("ms") {
                (ms, 1.0)
            } else {
                (duration.strip_suffix('s')?, 1000.0)
            };
            let millis = (number.parse::<f64>().ok()? * scale).round();
            if !(0.0..=f64::from(u32::MAX)).contains(&millis) {
                return None;
            }
            millis as u32
        }
    };
    if parts.next().is_some() {
        return None;
    }
    let direction = (effect == "morph").then(|| "byObject".to_string());
    Some(Transition { duration, direction, ..Transition::new(effect) })
}

pub(super) fn write_transition(transition: &Transition, out: &mut String) {
    if TRANSITION_EFFECTS.contains(&transition.effect.as_str()) {
        out.push_str(&format!(
            "<!-- _transition: {} {}ms -->\n\n",
            transition.effect, transition.duration,
        ));
    }
}

#[derive(Default)]
struct SlideColors {
    background: Option<Rgb>,
    foreground: Option<Rgb>,
}

fn apply_color_directive(persistent: &mut SlideColors, spot: &mut SlideColors, key: &str, value: &str) {
    let slot = match key {
        "backgroundColor" => &mut persistent.background,
        "_backgroundColor" => &mut spot.background,
        "color" => &mut persistent.foreground,
        "_color" => &mut spot.foreground,
        _ => return,
    };
    if value.starts_with('#') && let Some(rgb) = crate::design_system::parse_hex_color(value) {
        *slot = Some(rgb);
    }
}

fn parse_classes(value: &str) -> Vec<String> {
    value
        .split_whitespace()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

fn non_empty_opt(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn unescape_sidebar_opt(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.replace("\\n", "\n"))
}

pub(super) struct SlideDirectives {
    pub body: String,
    pub notes: Option<String>,
    pub page: Option<usize>,
    pub outgoing_transition: Option<Transition>,
    pub pptx_transition: Option<Transition>,
    pub background_color: Option<Rgb>,
    pub text_color: Option<Rgb>,
    pub header: Option<String>,
    pub footer: Option<String>,
    pub theme: Option<String>,
    pub layout: Option<String>,
    pub density: Option<String>,
    pub animate: Option<String>,
    pub chart: Option<String>,
    pub sidebar: Option<String>,
    pub kicker: Option<String>,
    pub organization: Option<String>,
    pub presenter: Option<String>,
    pub date: Option<String>,
    pub event: Option<String>,
    pub classes: Vec<String>,
}

pub(super) struct Directives {
    mode: PageMode,
    number: usize,
    first_slide: Option<PageMode>,
    transition: Option<Transition>,
    first_transition: Option<Option<Transition>>,
    colors: SlideColors,
    first_colors: SlideColors,
    header: Option<String>,
    first_header: Option<Option<String>>,
    footer: Option<String>,
    first_footer: Option<Option<String>>,
    theme: Option<String>,
    layout: Option<String>,
    first_layout: Option<Option<String>>,
    density: Option<String>,
    first_density: Option<Option<String>>,
    animate: Option<String>,
    first_animate: Option<Option<String>>,
    chart: Option<String>,
    first_chart: Option<Option<String>>,
    sidebar: Option<String>,
    first_sidebar: Option<Option<String>>,
    kicker: Option<String>,
    first_kicker: Option<Option<String>>,
    organization: Option<String>,
    first_organization: Option<Option<String>>,
    presenter: Option<String>,
    first_presenter: Option<Option<String>>,
    author: Option<String>,
    date: Option<String>,
    first_date: Option<Option<String>>,
    event: Option<String>,
    first_event: Option<Option<String>>,
    classes: Vec<String>,
    first_classes: Option<Vec<String>>,
}

impl Directives {
    pub(super) fn new(metadata: &str) -> Self {
        let mut directives = Self {
            mode: PageMode::Hide,
            number: 0,
            first_slide: None,
            transition: None,
            first_transition: None,
            colors: SlideColors::default(),
            first_colors: SlideColors::default(),
            header: None,
            first_header: None,
            footer: None,
            first_footer: None,
            theme: None,
            layout: None,
            first_layout: None,
            density: None,
            first_density: None,
            animate: None,
            first_animate: None,
            chart: None,
            first_chart: None,
            sidebar: None,
            first_sidebar: None,
            kicker: None,
            first_kicker: None,
            organization: None,
            first_organization: None,
            presenter: None,
            first_presenter: None,
            author: None,
            date: None,
            first_date: None,
            event: None,
            first_event: None,
            classes: Vec::new(),
            first_classes: None,
        };
        for (key, value) in metadata
            .lines()
            .filter(|line| !line.starts_with(char::is_whitespace))
            .filter_map(setting)
        {
            match key {
                "paginate" => directives.mode = PageMode::parse(value),
                "_paginate" => directives.first_slide = Some(PageMode::parse(value)),
                "transition" => directives.transition = parse_transition(value),
                "_transition" => directives.first_transition = Some(parse_transition(value)),
                "header" => directives.header = non_empty_opt(value),
                "_header" => directives.first_header = Some(non_empty_opt(value)),
                "footer" => directives.footer = non_empty_opt(value),
                "_footer" => directives.first_footer = Some(non_empty_opt(value)),
                "theme" => directives.theme = non_empty_opt(value),
                "layout" => directives.layout = non_empty_opt(value),
                "_layout" => directives.first_layout = Some(non_empty_opt(value)),
                "density" => directives.density = non_empty_opt(value),
                "_density" => directives.first_density = Some(non_empty_opt(value)),
                "animate" => directives.animate = non_empty_opt(value),
                "_animate" => directives.first_animate = Some(non_empty_opt(value)),
                "chart" => directives.chart = non_empty_opt(value),
                "_chart" => directives.first_chart = Some(non_empty_opt(value)),
                "sidebar" => directives.sidebar = unescape_sidebar_opt(value),
                "_sidebar" => directives.first_sidebar = Some(unescape_sidebar_opt(value)),
                "kicker" => directives.kicker = non_empty_opt(value),
                "_kicker" => directives.first_kicker = Some(non_empty_opt(value)),
                "organization" => directives.organization = non_empty_opt(value),
                "_organization" => directives.first_organization = Some(non_empty_opt(value)),
                "presenter" => directives.presenter = non_empty_opt(value),
                "_presenter" => directives.first_presenter = Some(non_empty_opt(value)),
                "author" => directives.author = non_empty_opt(value),
                "date" => directives.date = non_empty_opt(value),
                "_date" => directives.first_date = Some(non_empty_opt(value)),
                "event" => directives.event = non_empty_opt(value),
                "_event" => directives.first_event = Some(non_empty_opt(value)),
                "class" => directives.classes = parse_classes(value),
                "_class" => directives.first_classes = Some(parse_classes(value)),
                _ => apply_color_directive(&mut directives.colors, &mut directives.first_colors, key, value),
            }
        }
        directives
    }

    pub(super) fn parse_slide(
        &mut self,
        chunk: &str,
        is_marp: bool,
    ) -> Result<SlideDirectives, crate::Error> {
        let mut body = Vec::new();
        let mut notes = Vec::new();
        let mut spot = self.first_slide.take();
        let mut spot_transition = self.first_transition.take();
        let mut pptx_transition = None;
        let mut spot_colors = std::mem::take(&mut self.first_colors);
        let mut spot_header = self.first_header.take();
        let mut spot_footer = self.first_footer.take();
        let mut spot_layout = self.first_layout.take();
        let mut spot_density = self.first_density.take();
        let mut spot_animate = self.first_animate.take();
        let mut spot_chart = self.first_chart.take();
        let mut spot_sidebar = self.first_sidebar.take();
        let mut spot_kicker = self.first_kicker.take();
        let mut spot_organization = self.first_organization.take();
        let mut spot_presenter = self.first_presenter.take();
        let mut spot_date = self.first_date.take();
        let mut spot_event = self.first_event.take();
        let mut spot_classes = self.first_classes.take();
        let mut fence = None;
        let mut in_notes_block = false;
        let mut in_handout_block = false;
        let mut notes_block_lines: Vec<&str> = Vec::new();
        let mut lines = chunk.lines();
        while let Some(line) = lines.next() {
            let trimmed = line.trim();
            let in_code_fence = super::is_fenced_line(trimmed, &mut fence);
            if !in_code_fence {
                if in_handout_block {
                    if trimmed == ":::" {
                        in_handout_block = false;
                    }
                    continue;
                }
                if in_notes_block {
                    if trimmed == ":::" {
                        in_notes_block = false;
                        let block_text = notes_block_lines.join("\n");
                        let block_text = block_text.trim();
                        if !block_text.is_empty() {
                            notes.push(block_text.to_owned());
                        }
                        notes_block_lines.clear();
                    } else {
                        notes_block_lines.push(line);
                    }
                    continue;
                }
                if let Some(after) = trimmed.strip_prefix(":::") {
                    let kind = after.trim().to_ascii_lowercase();
                    if matches!(kind.as_str(), "notes" | "note" | "speaker-notes") {
                        in_notes_block = true;
                        notes_block_lines.clear();
                        continue;
                    }
                    if matches!(kind.as_str(), "handout" | "doc-only" | "details") {
                        in_handout_block = true;
                        continue;
                    }
                }
            }
            if !in_code_fence
                && let Some(comment) = block_comment(line, lines.clone())
            {
                let text = comment.text.trim();
                if is_marp && let Some(value) = text.strip_prefix(PPTX_TRANSITION_PREFIX) {
                    pptx_transition = Some(parse_pptx_transition(value)?);
                    lines.by_ref().take(comment.following_lines).for_each(drop);
                    continue;
                }
                let directive = (is_marp && is_directive(text))
                    || (!is_marp && text.lines().filter_map(setting).any(|(key, _)| {
                        matches!(
                            key.trim_start_matches('_'),
                            "layout"
                                | "density"
                                | "class"
                                | "header"
                                | "footer"
                                | "animate"
                                | "chart"
                                | "sidebar"
                                | "kicker"
                                | "organization"
                        )
                    }));
                let note = text.strip_prefix("notes:").or_else(|| {
                    (is_marp && !text.starts_with("pptx-") && !directive).then_some(text)
                });
                if let Some(note) = note {
                    let note = note.trim();
                    if !note.is_empty() {
                        notes.push(note.to_owned());
                    }
                }
                if directive && note.is_none() {
                    for (key, value) in text.lines().filter_map(setting) {
                        match key {
                            "paginate" => self.mode = PageMode::parse(value),
                            "_paginate" => spot = Some(PageMode::parse(value)),
                            "transition" => self.transition = parse_transition(value),
                            "_transition" => spot_transition = Some(parse_transition(value)),
                            "header" => self.header = non_empty_opt(value),
                            "_header" => spot_header = Some(non_empty_opt(value)),
                            "footer" => self.footer = non_empty_opt(value),
                            "_footer" => spot_footer = Some(non_empty_opt(value)),
                            "theme" => self.theme = non_empty_opt(value),
                            "layout" => self.layout = non_empty_opt(value),
                            "_layout" => spot_layout = Some(non_empty_opt(value)),
                            "density" => self.density = non_empty_opt(value),
                            "_density" => spot_density = Some(non_empty_opt(value)),
                            "animate" => self.animate = non_empty_opt(value),
                            "_animate" => spot_animate = Some(non_empty_opt(value)),
                            "chart" => self.chart = non_empty_opt(value),
                            "_chart" => spot_chart = Some(non_empty_opt(value)),
                            "sidebar" => self.sidebar = unescape_sidebar_opt(value),
                            "_sidebar" => spot_sidebar = Some(unescape_sidebar_opt(value)),
                            "kicker" => self.kicker = non_empty_opt(value),
                            "_kicker" => spot_kicker = Some(non_empty_opt(value)),
                            "organization" => self.organization = non_empty_opt(value),
                            "_organization" => spot_organization = Some(non_empty_opt(value)),
                            "presenter" => self.presenter = non_empty_opt(value),
                            "_presenter" => spot_presenter = Some(non_empty_opt(value)),
                            "date" => self.date = non_empty_opt(value),
                            "_date" => spot_date = Some(non_empty_opt(value)),
                            "event" => self.event = non_empty_opt(value),
                            "_event" => spot_event = Some(non_empty_opt(value)),
                            "class" => self.classes = parse_classes(value),
                            "_class" => spot_classes = Some(parse_classes(value)),
                            _ => apply_color_directive(&mut self.colors, &mut spot_colors, key, value),
                        }
                    }
                }
                if note.is_some() || directive {
                    lines.by_ref().take(comment.following_lines).for_each(drop);
                    continue;
                }
                body.push(line);
                body.extend(lines.by_ref().take(comment.following_lines));
            } else {
                body.push(line);
            }
        }
        if in_notes_block && !notes_block_lines.is_empty() {
            let block_text = notes_block_lines.join("\n");
            let block_text = block_text.trim();
            if !block_text.is_empty() {
                notes.push(block_text.to_owned());
            }
        }
        let page = is_marp
            .then(|| self.next_page(spot.unwrap_or(self.mode)))
            .flatten();
        let classes = spot_classes.unwrap_or_else(|| self.classes.clone());
        Ok(SlideDirectives {
            body: body.join("\n"),
            notes: (!notes.is_empty()).then(|| notes.join("\n")),
            page,
            outgoing_transition: spot_transition.unwrap_or_else(|| self.transition.clone()),
            pptx_transition,
            background_color: spot_colors.background.or(self.colors.background),
            text_color: spot_colors.foreground.or(self.colors.foreground),
            header: spot_header.unwrap_or_else(|| self.header.clone()),
            footer: spot_footer.unwrap_or_else(|| self.footer.clone()),
            theme: self.theme.clone(),
            layout: spot_layout.unwrap_or_else(|| self.layout.clone()),
            density: spot_density.unwrap_or_else(|| self.density.clone()),
            animate: spot_animate.unwrap_or_else(|| self.animate.clone()),
            chart: spot_chart.unwrap_or_else(|| self.chart.clone()),
            sidebar: spot_sidebar.unwrap_or_else(|| self.sidebar.clone()),
            kicker: spot_kicker.unwrap_or_else(|| self.kicker.clone()),
            organization: spot_organization.unwrap_or_else(|| self.organization.clone()),
            presenter: spot_presenter.unwrap_or_else(|| self.presenter.clone().or_else(|| self.author.clone())),
            date: spot_date.unwrap_or_else(|| self.date.clone()),
            event: spot_event.unwrap_or_else(|| self.event.clone()),
            classes,
        })
    }

    fn next_page(&mut self, mode: PageMode) -> Option<usize> {
        if matches!(mode, PageMode::Show | PageMode::Hide) {
            self.number += 1;
        }
        if matches!(mode, PageMode::Show | PageMode::Hold) {
            self.number = self.number.max(1);
            Some(self.number)
        } else {
            None
        }
    }
}

pub(super) fn page_number_shape(
    number: usize,
    size: EmuSize,
    id: ibis_doc_model::ShapeId,
    color: Option<Rgb>,
) -> ibis_doc_model::Shape {
    use ibis_doc_model::{
        EmuRect, Paragraph, Run, RunStyle, Shape, ShapeKind, TextAlign, TextBody,
    };
    let frame = EmuRect::new(
        size.width * 85 / 100,
        size.height * 935 / 1000,
        size.width / 8,
        size.height * 5 / 100,
    );
    let body = TextBody {
        paragraphs: vec![Paragraph {
            align: Some(TextAlign::Right),
            runs: vec![Run {
                text: number.to_string(),
                style: RunStyle {
                    font_size: Some(1000),
                    color,
                    ..Default::default()
                },
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    Shape::new(id, frame, ShapeKind::TextBox(body))
}
