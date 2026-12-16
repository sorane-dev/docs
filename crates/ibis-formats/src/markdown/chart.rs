// SPDX-License-Identifier: AGPL-3.0-only
use super::*;

// ============================================================================
// Native Office Chart block (` ```chart `)
// ============================================================================

pub(super) fn build_chart_block(content: &str, ctx: &mut ParseContext<'_>) -> Result<Block, Error> {
    let mut kind = NewChartKind::ClusteredColumn;
    let mut title: Option<String> = None;
    let mut size = DEFAULT_CHART_SIZE;
    let mut categories: Vec<String> = Vec::new();
    let mut series_list: Vec<(String, Vec<Option<Number>>)> = Vec::new();
    let mut csv_lines: Vec<&str> = Vec::new();

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("- ") {
            // YAML series item: `- name: 2025, values: [10, 20, 30]` or `- 2025: [10, 20, 30]`
            if let Some((sname, svals)) = parse_yaml_series_item(rest) {
                series_list.push((sname, svals));
                continue;
            }
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            match key.as_str() {
                "type" | "kind" | "chart" => {
                    kind = parse_chart_kind(val);
                    continue;
                }
                "title" => {
                    let t = unquote_yaml(val);
                    if !t.is_empty() {
                        title = Some(t);
                    }
                    continue;
                }
                "width" => {
                    if let Some(w) = parse_length_emu(val, UnitlessLength::Millimeters) {
                        size.width = w.max(EMU_PER_INCH);
                    }
                    continue;
                }
                "height" => {
                    if let Some(h) = parse_length_emu(val, UnitlessLength::Millimeters) {
                        size.height = h.max(EMU_PER_INCH);
                    }
                    continue;
                }
                "categories" | "labels" | "x" => {
                    categories = parse_yaml_string_list(val);
                    continue;
                }
                "series" | "data" => {
                    continue;
                }
                _ => {}
            }
        }
        if trimmed.contains(',') {
            csv_lines.push(trimmed);
        }
    }

    // If CSV lines were provided instead of YAML `series:`, parse them.
    if series_list.is_empty() && !csv_lines.is_empty() {
        let rows: Vec<Vec<String>> = csv_lines
            .iter()
            .map(|l| l.split(',').map(|c| unquote_yaml(c.trim())).collect())
            .collect();
        if rows.len() >= 2 && rows[0].len() >= 2 {
            let header = &rows[0];
            categories = rows[1..]
                .iter()
                .map(|r| r.first().cloned().unwrap_or_default())
                .collect();
            for col in 1..header.len() {
                let name = header[col].clone();
                let values = rows[1..]
                    .iter()
                    .map(|r| {
                        r.get(col)
                            .and_then(|s| s.trim().parse::<f64>().ok())
                            .map(Number)
                    })
                    .collect();
                series_list.push((name, values));
            }
        }
    }

    build_chart_block_from_spec(kind, title, size, categories, series_list, &[], false, None, None, content, ctx)
}

/// `pie showData` labels the slices. A mix of `bar` and `line` becomes one
/// group per series, in source order, so a later `bar` stays a column.
pub(super) fn apply_mermaid_series_layout(chart: &mut Chart, series_kinds: &[NewChartKind], show_data: bool) {
    if show_data {
        for group in &mut chart.groups {
            if matches!(group.kind, ChartType::Pie { .. } | ChartType::Doughnut { .. }) {
                for series in &mut group.series {
                    series.labels = Some(DataLabels {
                        show_value: true,
                        show_percent: true,
                        position: Some(LabelPosition::BestFit),
                        ..DataLabels::default()
                    });
                }
            }
        }
    }
    let has_line = series_kinds.iter().any(|kind| *kind == NewChartKind::Line);
    let has_column = series_kinds.iter().any(|kind| *kind != NewChartKind::Line);
    if !has_line || !has_column {
        return;
    }
    let flat: Vec<Series> = chart.groups.iter().flat_map(|group| group.series.clone()).collect();
    if flat.len() != series_kinds.len() {
        return;
    }
    let bar_kind = chart
        .groups
        .iter()
        .find_map(|group| match group.kind {
            ChartType::Bar { horizontal: false, gap_width, overlap } => {
                Some(ChartType::Bar { horizontal: false, gap_width, overlap })
            }
            _ => None,
        })
        .unwrap_or(ChartType::Bar { horizontal: false, gap_width: 219, overlap: -27 });
    let axes = chart.groups.first().map(|group| group.axes.clone()).unwrap_or_default();
    let grouping = chart.groups.first().map(|group| group.grouping).unwrap_or_default();
    chart.groups = flat
        .into_iter()
        .enumerate()
        .map(|(index, series)| ChartGroup {
            kind: if series_kinds.get(index) == Some(&NewChartKind::Line) { ChartType::Line } else { bar_kind },
            of_pie: None,
            grouping,
            series: vec![series],
            axes: axes.clone(),
            three_d: None,
        })
        .collect();
}

/// The frontmatter `config` of a Mermaid `pie` / `xychart` on the native chart: series or slice
/// colours, value labels, the doughnut hole and the highlighted slice.
pub(super) fn apply_mermaid_chart_style(chart: &mut Chart, style: &crate::mermaid::MermaidChartStyle, categories: &[String]) {
    if let Some(crate::mermaid::PieLegendPosition::Side(side)) = style.pie_legend
        && let Some(legend) = &mut chart.legend
    {
        legend.side = side;
        legend.source_position = Some(match side {
            Side::Top => LegendPosition::Top,
            Side::Bottom => LegendPosition::Bottom,
            Side::Left => LegendPosition::Left,
            Side::Right => LegendPosition::Right,
        });
    }
    let solid = |hex: &str| parse_hex_rgb(hex).map(|rgb| Fill::Solid(ibis_doc_model::Color::opaque(rgb)));
    let mut series_index = 0usize;
    for group in &mut chart.groups {
        let is_pie = matches!(group.kind, ChartType::Pie { .. } | ChartType::Doughnut { .. });
        if let (ChartType::Doughnut { hole, .. }, Some(ratio)) = (&mut group.kind, style.donut_hole) {
            *hole = ((ratio * 100.0).round() as u32).clamp(10, 90);
        }
        let is_line = matches!(group.kind, ChartType::Line);
        for series in &mut group.series {
            if is_pie {
                if !style.palette.is_empty() {
                    series.point_fills = (0..categories.len())
                        .filter_map(|i| solid(&style.palette[i % style.palette.len()]).map(|fill| (i, fill)))
                        .collect();
                }
                if let Some(at) = style.highlight.as_ref().and_then(|h| categories.iter().position(|c| c == h)) {
                    series.point_explosions = vec![(at, 15)];
                }
            } else {
                let color = style
                    .palette
                    .get(series_index % style.palette.len().max(1))
                    .and_then(|hex| parse_hex_rgb(hex))
                    .map(ibis_doc_model::Color::opaque);
                if let Some(color) = color {
                    if is_line {
                        match &mut series.stroke {
                            Some(stroke) => stroke.color = color,
                            None => series.stroke = Some(ibis_doc_model::Stroke::solid(color, 28_575)),
                        }
                    }
                    series.fill = Fill::Solid(color);
                }
                if style.data_labels {
                    series.labels = Some(DataLabels {
                        show_value: true,
                        position: Some(if is_line {
                            LabelPosition::Above
                        } else if style.data_labels_outside {
                            LabelPosition::OutsideEnd
                        } else {
                            LabelPosition::InsideEnd
                        }),
                        ..DataLabels::default()
                    });
                }
                series_index += 1;
            }
        }
    }
}

/// `xychart` `y-axis min --> max` fixes the value axis' scale.
pub(super) fn apply_mermaid_value_range(chart: &mut Chart, y_range: Option<(f64, f64)>) {
    let Some((min, max)) = y_range else { return };
    for axis in chart.axes.iter_mut().filter(|axis| axis.kind == AxisKind::Value) {
        axis.min = Some(Number(min));
        axis.max = Some(Number(max));
    }
}

/// The value axis' fixed range, when the chart has one.
pub(super) fn chart_value_range(chart: &Chart) -> Option<(f64, f64)> {
    let axis = chart.axes.iter().find(|axis| axis.kind == AxisKind::Value)?;
    Some((axis.min?.0, axis.max?.0))
}

/// A slide copy of a combo keeps each source group's kind and series count.
pub(super) fn copy_chart_group_topology(chart: &mut Chart, src: &Chart) {
    if src.groups.len() <= 1 {
        return;
    }
    let flat: Vec<Series> = chart.groups.iter().flat_map(|group| group.series.clone()).collect();
    let src_count: usize = src.groups.iter().map(|group| group.series.len()).sum();
    if flat.len() != src_count {
        return;
    }
    let axes = chart.groups.first().map(|group| group.axes.clone()).unwrap_or_default();
    let mut offset = 0;
    let mut groups = Vec::new();
    for src_group in &src.groups {
        let count = src_group.series.len();
        groups.push(ChartGroup {
            kind: src_group.kind,
            of_pie: src_group.of_pie.clone(),
            grouping: src_group.grouping,
            series: flat[offset..offset + count].to_vec(),
            axes: if axes.is_empty() { src_group.axes.clone() } else { axes.clone() },
            three_d: src_group.three_d,
        });
        offset += count;
    }
    chart.groups = groups;
}

pub(super) fn build_mermaid_block(content: &str, ctx: &mut ParseContext<'_>) -> Result<Block, Error> {
    match crate::mermaid::render_mermaid(content) {
        Some(crate::mermaid::MermaidOutput::Chart(spec)) => {
            if ctx.source.is_some() && ctx.baseline_pres.is_some() {
                // `xyChart.width` / `height` keep their aspect ratio at the default chart width.
                let size = match spec.style.size_px {
                    Some((w, h)) if w > 0 && h > 0 => EmuSize::new(
                        DEFAULT_CHART_SIZE.width,
                        DEFAULT_CHART_SIZE.width * h as Emu / w as Emu,
                    ),
                    _ => DEFAULT_CHART_SIZE,
                };
                build_chart_block_from_spec(
                    spec.kind,
                    spec.title,
                    size,
                    spec.categories,
                    spec.series,
                    &spec.series_kinds,
                    spec.show_data,
                    spec.y_range,
                    Some(&spec.style),
                    content,
                    ctx,
                )
            } else if let Some((bytes, width_px, height_px)) =
                crate::mermaid::render_chart_spec_svg(&spec)
            {
                Ok(build_mermaid_svg_paragraph(bytes, width_px, height_px, content, ctx))
            } else {
                Ok(build_literal_diagram_code_block("mermaid", content, ctx))
            }
        }
        Some(crate::mermaid::MermaidOutput::Svg {
            bytes,
            width_px,
            height_px,
        }) => Ok(build_mermaid_svg_paragraph(
            bytes,
            width_px,
            height_px,
            content,
            ctx,
        )),
        None => Ok(build_literal_diagram_code_block("mermaid", content, ctx)),
    }
}

// Keep the delimiters in editable text so both Office formats can store the
// language and the source together, including edits made to the code.
pub(super) fn build_literal_diagram_code_block(language: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    let mut fenced = String::new();
    write_named_fence(language, content, &mut fenced);
    build_code_block(fenced.trim_end_matches('\n'), ctx)
}

pub(super) const BIBLIOGRAPHY_FENCE: &str = "word-bibliography";

pub(super) fn bibliography_fence(text: &str) -> Option<(&str, &str)> {
    let (first, body) = text.trim_start_matches(['\n', '\r']).split_once('\n')?;
    let (marker, info) = opening_fence(first.trim_end())?;
    if info.trim() != BIBLIOGRAPHY_FENCE {
        return None;
    }
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        if closes_fence(line.trim(), marker) {
            let xml = body[..offset].trim();
            return crate::bibliography::is_sources(xml).then_some((xml, &body[offset + line.len()..]));
        }
        offset += line.len();
    }
    None
}

pub(super) fn opening_fence(line: &str) -> Option<(&str, &str)> {
    let marker = *line.as_bytes().first()?;
    if !matches!(marker, b'`' | b'~') {
        return None;
    }
    let count = line.bytes().take_while(|&byte| byte == marker).count();
    let (fence, info) = line.split_at(count);
    (count >= 3 && (marker != b'`' || !info.contains('`'))).then_some((fence, info))
}

pub(super) fn closes_fence(line: &str, marker: &str) -> bool {
    line.strip_prefix(marker).is_some_and(|tail| {
        tail.trim_end().bytes().all(|byte| byte == marker.as_bytes()[0])
    })
}

/// Track fenced content when scanning slide separators or speaker notes.
pub(super) fn is_fenced_line<'a>(line: &'a str, fence: &mut Option<&'a str>) -> bool {
    if let Some(marker) = *fence {
        if closes_fence(line, marker) {
            *fence = None;
        }
        true
    } else if let Some((marker, _)) = opening_fence(line) {
        *fence = Some(marker);
        true
    } else {
        false
    }
}

pub(super) const BPMN_YAML_DIAGNOSTIC_PREFIX: &str = "BPMN YAML: ";
pub(super) const PLANTUML_DIAGNOSTIC_PREFIX: &str = "PlantUML: ";

/// Recover the editable fence, omitting the derived diagnostic shown in Office.
pub(super) fn literal_diagram_fence(text: &str) -> Option<&str> {
    let (text, languages): (_, &[&str]) = if text.starts_with(BPMN_YAML_DIAGNOSTIC_PREFIX) {
        (text.split_once('\n')?.1, &["bpmn-yaml"])
    } else if text.starts_with(PLANTUML_DIAGNOSTIC_PREFIX) {
        (text.split_once('\n')?.1, &["plantuml", "puml"])
    } else {
        (text, &["bpmn-yaml", "mermaid"])
    };
    let (first, remaining) = text.split_once('\n')?;
    let (marker, info) = opening_fence(first)?;
    if !languages.contains(&info) {
        return None;
    }
    let mut lines = remaining.lines();
    let last = lines.next_back()?;
    (closes_fence(last, marker) && !lines.any(|line| closes_fence(line.trim(), marker)))
        .then_some(text)
}

pub(super) fn is_literal_diagram_fence(text: &str) -> bool {
    literal_diagram_fence(text).is_some()
}

pub(super) struct PendingPlantUml {
    pub(super) fence_lang: String,
    pub(super) fence_info: String,
    pub(super) content: String,
}

pub(super) const DIAGRAM_SPACING: i64 = 6 * EMU_PER_PT;

pub(super) fn plantuml_body_area(page: &PageSetup) -> EmuSize {
    let width = page.size.width - page.left - page.right - if page.gutter_at_top { 0 } else { page.gutter };
    let width = page.columns.layout(width).into_iter().map(|(_, width)| width).min().unwrap_or(width);
    let height = page.size.height - page.top - page.bottom - if page.gutter_at_top { page.gutter } else { 0 };
    EmuSize::new(width.max(1), (height - 2 * DIAGRAM_SPACING).max(1))
}

pub(super) fn build_plantuml_block(
    fence_lang: &str,
    fence_info: &str,
    content: &str,
    ctx: &mut ParseContext<'_>,
) -> Block {
    if ctx.target == MarkdownTarget::Document {
        let id = ctx.fresh_id();
        ctx.pending_plantuml.insert(id, PendingPlantUml {
            fence_lang: fence_lang.to_owned(), fence_info: fence_info.to_owned(), content: content.to_owned(),
        });
        return Block::Paragraph(FlowParagraph { id, ..FlowParagraph::default() });
    }
    render_plantuml_block(fence_lang, fence_info, content, None, ctx)
}

pub(super) fn render_plantuml_in_sections(blocks: &mut [Block], ctx: &mut ParseContext<'_>) {
    let mut area = plantuml_body_area(&ctx.page);
    // Section properties belong to the preceding content and may sit on the diagram itself.
    for block in blocks.iter_mut().rev() {
        let Block::Paragraph(paragraph) = block else { continue };
        if let Some(section) = &paragraph.section {
            area = plantuml_body_area(&section.page);
        }
        let Some(pending) = ctx.pending_plantuml.remove(&paragraph.id) else { continue };
        let Block::Paragraph(mut rendered) = render_plantuml_block(
            &pending.fence_lang, &pending.fence_info, &pending.content, Some(area), ctx,
        ) else { unreachable!("PlantUML produces a picture or code paragraph") };
        rendered.id = paragraph.id;
        rendered.section = paragraph.section.take();
        rendered.section_break = paragraph.section_break;
        *paragraph = rendered;
    }
}

pub(super) fn render_plantuml_block(
    fence_lang: &str,
    fence_info: &str,
    content: &str,
    area: Option<EmuSize>,
    ctx: &mut ParseContext<'_>,
) -> Block {
    let to_px = |emu: i64| (emu / EMU_PER_PX).clamp(1, u32::MAX as i64) as u32;
    let viewport = area.map(|area| (to_px(area.width), to_px(area.height)));
    let rendered = crate::mermaid::render_plantuml_in_viewport(content, viewport);
    let has_blocking = rendered.unsupported.iter().any(|u| matches!(u.kind, "macro" | "timing" | "diagram-type"));
    if !has_blocking {
        if let Some(issue) = rendered.unsupported.iter().find(|u| u.kind == "fit") {
            let mut text = format!("{PLANTUML_DIAGNOSTIC_PREFIX}{}\n", issue.reason);
            write_named_fence(fence_lang, content, &mut text);
            return build_code_block(text.trim_end_matches('\n'), ctx);
        }
        if let Some(crate::mermaid::MermaidOutput::Svg { bytes, width_px, height_px }) = rendered.output {
            let marker = format!("__plantuml__:{fence_lang}");
            let size = diagram_picture_size(width_px, height_px, area);
            return build_sized_picture_paragraph(MediaFormat::Svg, bytes, size, &marker, content, ctx);
        }
    }
    build_styled_code_block(content, fence_info, ctx)
}

pub(super) fn build_mermaid_svg_paragraph(
    bytes: Vec<u8>,
    width_px: u32,
    height_px: u32,
    content: &str,
    ctx: &mut ParseContext<'_>,
) -> Block {
    build_diagram_svg_paragraph(bytes, width_px, height_px, "__mermaid__", content, ctx)
}

pub(super) fn build_diagram_svg_paragraph(
    bytes: Vec<u8>,
    width_px: u32,
    height_px: u32,
    marker_title: &str,
    content: &str,
    ctx: &mut ParseContext<'_>,
) -> Block {
    build_picture_paragraph(MediaFormat::Svg, bytes, width_px, height_px, marker_title, content, ctx)
}

pub(super) fn build_picture_paragraph(
    format: MediaFormat,
    bytes: Vec<u8>,
    width_px: u32,
    height_px: u32,
    marker_title: &str,
    content: &str,
    ctx: &mut ParseContext<'_>,
) -> Block {
    let size = diagram_picture_size(width_px, height_px, None);
    build_sized_picture_paragraph(format, bytes, size, marker_title, content, ctx)
}

pub(super) fn diagram_picture_size(width_px: u32, height_px: u32, area: Option<EmuSize>) -> EmuSize {
    let raw_w = width_px.max(1) as i64 * EMU_PER_PX;
    let raw_h = height_px.max(1) as i64 * EMU_PER_PX;
    if let Some(area) = area {
        let scale = (area.width as f64 / raw_w as f64).min(area.height as f64 / raw_h as f64).min(1.0);
        return EmuSize::new(((raw_w as f64 * scale).floor() as i64).max(1), ((raw_h as f64 * scale).floor() as i64).max(1));
    }
    let max_w = 6 * EMU_PER_INCH;
    if raw_w > max_w {
        EmuSize::new(max_w, (raw_h * max_w / raw_w).max(EMU_PER_PT * 10))
    } else {
        EmuSize::new(raw_w, raw_h)
    }
}

pub(super) fn build_sized_picture_paragraph(
    format: MediaFormat,
    bytes: Vec<u8>,
    size: EmuSize,
    marker_title: &str,
    content: &str,
    ctx: &mut ParseContext<'_>,
) -> Block {
    let media_id = ctx.fresh_media_id();
    ctx.media.push(Media {
        id: media_id,
        format,
        data: bytes.into(),
    });
    let mut look = PictureLook::default();
    look.alt_text.title = marker_title.to_string();
    look.alt_text.description = content.to_string();
    let mut p = FlowParagraph {
        id: ctx.fresh_id(),
        style: ctx.styles.default_paragraph.clone(),
        direct: ParaFormat {
            align: Some(FlowAlign::Center),
            before: Some(DIAGRAM_SPACING),
            after: Some(DIAGRAM_SPACING),
            ..ParaFormat::default()
        },
        runs: vec![FlowRun::new(
            FlowRunKind::Picture {
                media: media_id,
                size,
                look,
            },
            FlowRunStyle::default(),
        )],
        ..FlowParagraph::default()
    };
    p.resolve(&ctx.styles);
    Block::Paragraph(p)
}

pub(super) fn parse_svg_dimensions(svg: &str) -> (u32, u32) {
    let tag_end = svg.find('>').unwrap_or(svg.len());
    let header = &svg[..tag_end];
    let extract_attr = |name: &str| -> Option<f64> {
        let needle = format!("{name}=");
        let pos = header.find(&needle)?;
        let rest = &header[pos + needle.len()..];
        let quote = rest.chars().next()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        let val = rest[1..].split(quote).next()?;
        let num: String = val
            .trim()
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        num.parse::<f64>().ok().filter(|v| *v > 0.0 && v.is_finite())
    };
    if let (Some(w), Some(h)) = (extract_attr("width"), extract_attr("height")) {
        return ((w.round() as u32).clamp(64, 2400), (h.round() as u32).clamp(64, 2400));
    }
    if let Some(pos) = header.find("viewBox=") {
        let rest = &header[pos + "viewBox=".len()..];
        if let Some(quote) = rest.chars().next().filter(|&c| c == '"' || c == '\'') {
            if let Some(val) = rest[1..].split(quote).next() {
                let nums: Vec<f64> = val
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .filter(|s| !s.is_empty())
                    .filter_map(|s| s.parse::<f64>().ok())
                    .collect();
                if nums.len() == 4 && nums[2] > 0.0 && nums[3] > 0.0 {
                    return (
                        (nums[2].round() as u32).clamp(64, 2400),
                        (nums[3].round() as u32).clamp(64, 2400),
                    );
                }
            }
        }
    }
    (720, 420)
}

#[inline(never)]
pub(super) fn build_fenced_block(
    lang: &str,
    fence_info: &str,
    content: &str,
    ctx: &mut ParseContext<'_>,
) -> Result<Block, Error> {
    let first = lang.split_whitespace().next().unwrap_or("");
    let block = match first {
        "math" | "latex" | "tex" => build_display_math_block(content, None, ctx),
        "chart" => build_chart_block(content, ctx)?,
        "mermaid" => build_mermaid_block(content, ctx)?,
        "plantuml" | "puml" => build_plantuml_block(first, fence_info, content, ctx),
        "svg" => build_svg_block(content, ctx),
        "qr" | "qrcode" => build_qr_block(fence_info, content, ctx),
        "link" | "url" => build_link_card_block(content, ctx),
        "browser" | "window" => build_browser_block(fence_info, content, ctx),
        "dot" | "graphviz" => build_dot_block(fence_info, content, ctx),
        "d2" => build_d2_block(fence_info, content, ctx),
        "ascii-art" | "aasvg" | "ditaa" | "rfc-diagram" => build_ascii_art_block(fence_info, content, ctx),
        "bpmn" | "bpmn-yaml" => build_bpmn_block(first, fence_info, content, ctx),
        _ if sorane_mark_bridge::is_delegated_svg_fence(
            fence_info,
            ctx.target == MarkdownTarget::Document,
        ) => {
            build_sorane_mark_svg_block(fence_info, content, ctx)
        }
        kind if design_spec::is_spec(kind) => build_design_spec_block(fence_info, content, ctx),
        kind if ctx.target == MarkdownTarget::Document && spec_blocks::is_docx_spec_table_block(kind) => {
            if let Some(tbl) = spec_blocks::render_docx_spec_table(kind, content) {
                build_table_block(tbl.headers, tbl.alignments, tbl.rows, ctx, 0)
            } else {
                build_styled_code_block(content, fence_info, ctx)
            }
        }
        kind if standards::is_standards_table_block(kind) => {
            if let Some(tbl) = standards::render_standards_docx_table(kind, content) {
                build_table_block(tbl.headers, tbl.alignments, tbl.rows, ctx, 0)
            } else {
                build_styled_code_block(content, fence_info, ctx)
            }
        }
        "csv" | "tsv" => {
            let delim = if first == "tsv" { '\t' } else { ',' };
            if let Some(tbl) = build_csv_table_block(content, delim, ctx, 0) {
                tbl
            } else {
                build_styled_code_block(content, fence_info, ctx)
            }
        }
        _ => build_styled_code_block(content, fence_info, ctx),
    };
    Ok(block)
}

#[inline(never)]
pub(super) fn build_bpmn_block(language: &str, fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    use crate::bpmn;
    let (result, marker) = if language == "bpmn-yaml" {
        (bpmn::yaml_to_xml(content).and_then(|xml| bpmn::render(xml.as_bytes())), bpmn::YAML_MARKER)
    } else {
        (bpmn::render(content.as_bytes()), bpmn::XML_MARKER)
    };
    match result {
        Ok((svg, width, height)) => {
            build_diagram_svg_paragraph(svg.into_bytes(), width, height, marker, content, ctx)
        }
        Err(error) if language == "bpmn-yaml" => {
            let message = error.to_string().lines().collect::<Vec<_>>().join(" ");
            let mut source = format!("{BPMN_YAML_DIAGNOSTIC_PREFIX}{message}\n");
            write_named_fence(language, content, &mut source);
            build_code_block(source.trim_end_matches('\n'), ctx)
        }
        Err(_) => build_styled_code_block(content, fence_info, ctx),
    }
}

#[inline(never)]
pub(super) fn build_design_spec_block(fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    let (svg, width, height) = match design_spec::render(fence_info, content, ctx.base_dir) {
        Ok(spec) => spec,
        Err(error) => design_spec::diagnostic(&error),
    };
    let source = format!("{}\n{content}", fence_info.trim());
    build_diagram_svg_paragraph(svg.into_bytes(), width, height, design_spec::MARKER, &source, ctx)
}

#[inline(never)]
pub(super) fn build_styled_code_block(content: &str, fence_info: &str, ctx: &mut ParseContext<'_>) -> Block {
    let mut block = build_code_block(content, ctx);
    if let Block::Paragraph(paragraph) = &mut block
        && let Some(style) = ctx.code_language_style(fence_info)
    {
        paragraph.style = Some(style);
        paragraph.resolve(&ctx.styles);
    }
    block
}

#[inline(never)]
pub(super) fn build_svg_block(content: &str, ctx: &mut ParseContext<'_>) -> Block {
    let trimmed = content.trim();
    if !trimmed.contains("<svg") {
        return build_code_block(content, ctx);
    }
    let (w, h) = parse_svg_dimensions(trimmed);
    build_diagram_svg_paragraph(trimmed.as_bytes().to_vec(), w, h, "__svg__", trimmed, ctx)
}

#[inline(never)]
pub(super) fn build_sorane_mark_or_fallback(
    fence_info: &str,
    content: &str,
    fallback: impl FnOnce(&mut ParseContext<'_>) -> Block,
    ctx: &mut ParseContext<'_>,
) -> Block {
    if let Some((bytes, w, h)) =
        sorane_mark_bridge::render_svg_fence(fence_info, content, ctx.sorane_mark_theme.as_ref())
    {
        let source = format!("{}\n{}", fence_info.trim(), content.trim_end_matches('\n'));
        build_diagram_svg_paragraph(bytes, w, h, sorane_mark_bridge::MARKER, &source, ctx)
    } else {
        fallback(ctx)
    }
}

#[inline(never)]
pub(super) fn build_sorane_mark_svg_block(fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    build_sorane_mark_or_fallback(
        fence_info,
        content,
        |ctx| build_styled_code_block(content, fence_info, ctx),
        ctx,
    )
}

#[inline(never)]
pub(super) fn build_qr_block(fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    if sorane_mark_bridge::should_delegate_qr(fence_info) {
        return build_sorane_mark_or_fallback(
            fence_info,
            content,
            |ctx| build_code_block(content, ctx),
            ctx,
        );
    }
    if let Some((bytes, w, h)) = qr::render_qr_svg(content) {
        build_diagram_svg_paragraph(bytes, w, h, "__qr__", content.trim(), ctx)
    } else {
        build_sorane_mark_or_fallback(
            fence_info,
            content,
            |ctx| build_code_block(content, ctx),
            ctx,
        )
    }
}

#[inline(never)]
pub(super) fn build_link_card_block(content: &str, ctx: &mut ParseContext<'_>) -> Block {
    if let Some((bytes, w, h)) = qr::render_link_card_svg(content) {
        build_diagram_svg_paragraph(bytes, w, h, "__link__", content.trim(), ctx)
    } else {
        build_code_block(content, ctx)
    }
}

#[inline(never)]
pub(super) fn build_browser_block(fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    if let Some(args) = browser_html::arguments(fence_info) {
        let mut source = format!("{}\n{content}", fence_info.trim());
        if !content.is_empty() {
            source.push('\n');
        }
        return match browser_html::render(args, content) {
            Ok((png, viewport)) => build_picture_paragraph(
                MediaFormat::Png, png, viewport.width, viewport.height, browser_html::SOURCE_MARKER, &source, ctx,
            ),
            Err(message) => {
                let svg = format!(
                    r##"<svg xmlns="http://www.w3.org/2000/svg" width="560" height="76" viewBox="0 0 560 76"><rect width="560" height="76" rx="8" fill="#F8FAFC"/><text x="16" y="30" font-family="sans-serif" font-size="16" fill="#0F172A">Browser HTML preview unavailable</text><text x="16" y="54" font-family="sans-serif" font-size="14" fill="#475569">{}</text></svg>"##,
                    crate::docx_convert::xml_escape(message),
                );
                build_diagram_svg_paragraph(svg.into_bytes(), 560, 76, browser_html::SOURCE_MARKER, &source, ctx)
            }
        };
    }
    if let Some((bytes, w, h)) = qr::render_browser_mock_svg(content) {
        build_diagram_svg_paragraph(bytes, w, h, "__browser__", content.trim(), ctx)
    } else {
        build_code_block(content, ctx)
    }
}

#[inline(never)]
pub(super) fn build_dot_block(fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    build_sorane_mark_or_fallback(
        fence_info,
        content,
        |ctx| {
            if let Some((bytes, w, h)) = diagrams::render_dot_svg(content) {
                build_diagram_svg_paragraph(bytes, w, h, "__dot__", content.trim(), ctx)
            } else {
                build_code_block(content, ctx)
            }
        },
        ctx,
    )
}

#[inline(never)]
pub(super) fn build_d2_block(fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    build_sorane_mark_or_fallback(
        fence_info,
        content,
        |ctx| {
            if let Some((bytes, w, h)) = diagrams::render_d2_svg(content) {
                build_diagram_svg_paragraph(bytes, w, h, "__d2__", content.trim(), ctx)
            } else {
                build_code_block(content, ctx)
            }
        },
        ctx,
    )
}

#[inline(never)]
pub(super) fn build_ascii_art_block(fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    if let Some((bytes, w, h)) = ascii_art::render_ascii_art_svg(content) {
        build_diagram_svg_paragraph(bytes, w, h, "__ascii_art__", content.trim(), ctx)
    } else {
        build_sorane_mark_or_fallback(
            fence_info,
            content,
            |ctx| build_code_block(content, ctx),
            ctx,
        )
    }
}

pub(super) fn parse_delimited_line(line: &str, delim: char) -> Vec<String> {
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' && cur.is_empty() {
            in_quotes = true;
        } else if c == delim {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

#[inline(never)]
pub(super) fn build_csv_table_block(
    content: &str,
    delim: char,
    ctx: &mut ParseContext<'_>,
    depth: usize,
) -> Option<Block> {
    let rows: Vec<Vec<String>> = content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| parse_delimited_line(l, delim))
        .collect();
    if rows.len() < 2 || rows[0].len() < 2 {
        return None;
    }
    let header_cells = rows[0].clone();
    let body_rows = rows[1..].to_vec();
    let alignments = vec![None; header_cells.len()];
    Some(build_table_block(header_cells, alignments, body_rows, ctx, depth))
}

pub(super) fn build_chart_block_from_spec(
    kind: NewChartKind,
    title: Option<String>,
    size: EmuSize,
    categories: Vec<String>,
    series_list: Vec<(String, Vec<Option<Number>>)>,
    series_kinds: &[NewChartKind],
    show_data: bool,
    y_range: Option<(f64, f64)>,
    style: Option<&crate::mermaid::MermaidChartStyle>,
    raw_fallback: &str,
    ctx: &mut ParseContext<'_>,
) -> Result<Block, Error> {
    let shape_id = ctx.fresh_shape_id();
    let (Some(source), Some(baseline_pres)) = (ctx.source, ctx.baseline_pres) else {
        // Without a DOCX source (e.g. clipboard fragment paste), render as a fenced code fallback.
        return Ok(build_code_block(raw_fallback, ctx));
    };
    let base_para_id = baseline_pres
        .flow
        .as_ref()
        .and_then(|f| {
            f.body.iter().find_map(|b| match b {
                Block::Paragraph(p) => Some(p.id),
                _ => None,
            })
        })
        .unwrap_or(1);

    let mut shape = source.new_doc_chart(
        baseline_pres,
        FlowPos::new(base_para_id, 0),
        shape_id,
        size,
        kind,
    )?;

    if let ShapeKind::Chart(chart_box) = &mut shape.kind {
        let mut chart = (**chart_box).clone();
        let has_custom_data = !series_list.is_empty();
        if has_custom_data {
            let temp_series: Vec<Series> = series_list
                .iter()
                .map(|(name, values)| Series {
                    name: name.clone(),
                    categories: categories.clone(),
                    values: values.clone(),
                    x_values: Vec::new(),
                    bubble_sizes: Vec::new(),
                    format: "General".to_string(),
                    has_format: false,
                    fill: Fill::None,
                    stroke: None,
                    has_outline: false,
                    marker: None,
                    explosion: 0,
                    inner_shadow: None,
                    point_fills: Vec::new(),
                    point_strokes: Vec::new(),
                    point_explosions: Vec::new(),
                    labels: None,
                    trendline: None,
                    error_bars: None,
                    bubble_3d: false,
                })
                .collect();
            let temp_chart = Chart {
                groups: vec![ChartGroup {
                    kind: ChartType::Bar {
                        horizontal: false,
                        gap_width: 150,
                        overlap: 0,
                    },
                    of_pie: None,
                    grouping: Grouping::Standard,
                    series: temp_series,
                    axes: Vec::new(),
                    three_d: None,
                }],
                ..Chart::empty()
            };
            let chart_data = if style.is_some() {
                crate::save::pptx_chart_data::workbook_from_mermaid_chart(&temp_chart)?
            } else {
                crate::save::pptx_chart_data::workbook_from_chart(&temp_chart)?
            };
            let wb_pres = crate::read(&chart_data.workbook)?;
            chart = crate::save::pptx_chart_data::chart_from_data(
                &chart,
                &wb_pres,
                &chart_data.series,
            );
            if let Some(t) = &title {
                chart.title = Some(ChartTitle {
                    text: t.clone(),
                    style: ChartText::default(),
                    at: None,
                });
            }
            apply_mermaid_series_layout(&mut chart, series_kinds, show_data);
            apply_mermaid_value_range(&mut chart, y_range);
            if let Some(style) = style {
                apply_mermaid_chart_style(&mut chart, style, &categories);
            }
            chart.mermaid_source = ibis_doc_model::MermaidFence::new(raw_fallback);
            source.set_chart_data(shape_id, chart.clone(), chart_data);
        } else if let Some(t) = &title {
            chart.title = Some(ChartTitle {
                text: t.clone(),
                style: ChartText::default(),
                at: None,
            });
        }
        chart.mermaid_source = ibis_doc_model::MermaidFence::new(raw_fallback);
        *chart_box = Box::new(chart);
    }

    let mut p = FlowParagraph {
        id: ctx.fresh_id(),
        style: ctx.styles.default_paragraph.clone(),
        direct: ParaFormat {
            align: Some(FlowAlign::Center),
            before: Some(6 * EMU_PER_PT),
            after: Some(6 * EMU_PER_PT),
            ..ParaFormat::default()
        },
        runs: vec![FlowRun::new(
            FlowRunKind::Shape(Box::new(shape)),
            FlowRunStyle::default(),
        )],
        ..FlowParagraph::default()
    };
    p.resolve(&ctx.styles);
    Ok(Block::Paragraph(p))
}

pub(super) fn parse_chart_kind(s: &str) -> NewChartKind {
    match s.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "column" | "clustered-column" | "縦棒" => NewChartKind::ClusteredColumn,
        "stacked-column" | "積み上げ縦棒" => NewChartKind::StackedColumn,
        "percent-stacked-column" | "100%-stacked-column" => NewChartKind::PercentStackedColumn,
        "bar" | "clustered-bar" | "横棒" => NewChartKind::ClusteredBar,
        "stacked-bar" | "積み上げ横棒" => NewChartKind::StackedBar,
        "percent-stacked-bar" | "100%-stacked-bar" => NewChartKind::PercentStackedBar,
        "line" | "折れ線" => NewChartKind::Line,
        "stacked-line" => NewChartKind::StackedLine,
        "area" | "面" => NewChartKind::Area,
        "stacked-area" => NewChartKind::StackedArea,
        "pie" | "円" => NewChartKind::Pie,
        "doughnut" | "donut" | "ドーナツ" => NewChartKind::Doughnut,
        "radar" | "レーダー" => NewChartKind::Radar,
        "scatter" | "散布図" => NewChartKind::Scatter,
        _ => NewChartKind::ClusteredColumn,
    }
}

pub(super) fn parse_yaml_string_list(s: &str) -> Vec<String> {
    let inner = s.trim().trim_start_matches('[').trim_end_matches(']');
    inner
        .split(',')
        .map(|item| unquote_yaml(item.trim()))
        .filter(|item| !item.is_empty())
        .collect()
}

pub(super) fn parse_yaml_number_list(s: &str) -> Vec<Option<Number>> {
    let inner = s.trim().trim_start_matches('[').trim_end_matches(']');
    inner
        .split(',')
        .map(|item| item.trim().parse::<f64>().ok().map(Number))
        .collect()
}

pub(super) fn parse_yaml_series_item(s: &str) -> Option<(String, Vec<Option<Number>>)> {
    let s = s.trim().trim_start_matches('{').trim_end_matches('}');
    if let Some(vals_idx) = s.find("values:") {
        let before = s[..vals_idx].trim().trim_end_matches(',');
        let name = before
            .strip_prefix("name:")
            .map(|n| unquote_yaml(n.trim()))
            .unwrap_or_else(|| unquote_yaml(before));
        let vals_str = s[vals_idx + "values:".len()..].trim();
        return Some((name, parse_yaml_number_list(vals_str)));
    }
    if let Some((k, v)) = s.split_once(':') {
        let name = unquote_yaml(k.trim());
        let vals = parse_yaml_number_list(v.trim());
        if !vals.is_empty() {
            return Some((name, vals));
        }
    }
    None
}

