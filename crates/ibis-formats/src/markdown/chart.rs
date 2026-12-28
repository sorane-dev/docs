// SPDX-License-Identifier: AGPL-3.0-only
use super::*;

// ============================================================================
// Native Office Chart block (` ```chart `)
// ============================================================================

#[derive(Clone, Default)]
struct ChartDataLabelSpec {
    show_value: bool,
    show_percent: bool,
    show_category: bool,
    show_series_name: bool,
    position: Option<LabelPosition>,
}

#[derive(Clone, Default)]
pub(super) struct ChartFenceOptions {
    series_colors: Vec<Option<Rgb>>,
    palette: Vec<Rgb>,
    data_labels: Option<ChartDataLabelSpec>,
    legend: Option<Option<Side>>,
    y_range: Option<(Option<f64>, Option<f64>)>,
    y2_range: Option<(Option<f64>, Option<f64>)>,
    combo_counts: Option<(usize, usize)>,
}

fn json_val_to_string(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => Some(s.trim().to_string()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn json_val_to_f64(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn parse_label_position(s: &str) -> Option<LabelPosition> {
    match s.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "center" | "ctr" => Some(LabelPosition::Center),
        "outside" | "outside-end" | "out-end" => Some(LabelPosition::OutsideEnd),
        "inside" | "inside-end" | "in-end" => Some(LabelPosition::InsideEnd),
        "inside-base" | "in-base" => Some(LabelPosition::InsideBase),
        "above" | "top" | "t" => Some(LabelPosition::Above),
        "below" | "bottom" | "b" => Some(LabelPosition::Below),
        "left" | "l" => Some(LabelPosition::Left),
        "right" | "r" => Some(LabelPosition::Right),
        "best-fit" | "auto" => Some(LabelPosition::BestFit),
        _ => None,
    }
}

fn parse_legend_option(v: &serde_json::Value) -> Option<Option<Side>> {
    match v {
        serde_json::Value::Bool(false) => Some(None),
        serde_json::Value::Bool(true) => Some(Some(Side::Bottom)),
        serde_json::Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "none" | "off" | "false" | "hidden" | "hide" => Some(None),
            "top" | "t" => Some(Some(Side::Top)),
            "bottom" | "b" => Some(Some(Side::Bottom)),
            "left" | "l" => Some(Some(Side::Left)),
            "right" | "r" => Some(Some(Side::Right)),
            _ => None,
        },
        _ => None,
    }
}

fn parse_axis_range_pair(v: &serde_json::Value) -> Option<(Option<f64>, Option<f64>)> {
    let arr = v.as_array()?;
    let min = arr.first().and_then(json_val_to_f64);
    let max = arr.get(1).and_then(json_val_to_f64);
    if min.is_some() || max.is_some() {
        Some((min, max))
    } else {
        None
    }
}

struct ParsedChartSeriesItem {
    name: String,
    values: Vec<Option<Number>>,
    is_line: Option<bool>,
    secondary_axis: bool,
    color: Option<Rgb>,
}

fn parse_chart_series_array(arr: &[serde_json::Value]) -> Vec<ParsedChartSeriesItem> {
    let mut out = Vec::new();
    for item in arr {
        match item {
            serde_json::Value::Object(obj) => {
                if let Some(vals_v) = obj.get("values").and_then(|v| v.as_array()) {
                    let name = obj
                        .get("name")
                        .or_else(|| obj.get("label"))
                        .and_then(json_val_to_string)
                        .unwrap_or_default();
                    let values = vals_v.iter().map(|x| json_val_to_f64(x).map(Number)).collect();
                    let is_line = obj
                        .get("type")
                        .or_else(|| obj.get("kind"))
                        .and_then(|v| v.as_str())
                        .and_then(|t| match t.trim().to_ascii_lowercase().as_str() {
                            "line" => Some(true),
                            "bar" | "column" | "col" => Some(false),
                            _ => None,
                        });
                    let secondary_axis = obj
                        .get("y2")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                        || obj
                            .get("axis")
                            .and_then(|v| v.as_str())
                            .is_some_and(|a| {
                                matches!(
                                    a.trim().to_ascii_lowercase().as_str(),
                                    "secondary" | "right" | "y2" | "2"
                                )
                            });
                    let color = obj.get("color").and_then(|v| v.as_str()).and_then(parse_hex_rgb);
                    out.push(ParsedChartSeriesItem {
                        name,
                        values,
                        is_line,
                        secondary_axis,
                        color,
                    });
                } else if obj.len() == 1
                    && let Some((k, v)) = obj.iter().next()
                    && let Some(vals_v) = v.as_array()
                {
                    let values = vals_v.iter().map(|x| json_val_to_f64(x).map(Number)).collect();
                    out.push(ParsedChartSeriesItem {
                        name: k.trim().to_string(),
                        values,
                        is_line: None,
                        secondary_axis: false,
                        color: None,
                    });
                }
            }
            serde_json::Value::String(s) => {
                if let Some((name, values)) = parse_yaml_series_item(s) {
                    out.push(ParsedChartSeriesItem {
                        name,
                        values,
                        is_line: None,
                        secondary_axis: false,
                        color: None,
                    });
                }
            }
            _ => {}
        }
    }
    out
}

struct ParsedChartBlockSpec {
    kind: NewChartKind,
    title: Option<String>,
    size: EmuSize,
    categories: Vec<String>,
    parsed_series: Vec<ParsedChartSeriesItem>,
    opts: ChartFenceOptions,
}

fn parse_chart_spec_from_map(map: &serde_json::Map<String, serde_json::Value>) -> ParsedChartBlockSpec {
    let mut kind = NewChartKind::ClusteredColumn;
    let mut title = None;
    let mut size = DEFAULT_CHART_SIZE;
    let mut categories = Vec::new();
    let mut parsed_series = Vec::new();
    let mut opts = ChartFenceOptions::default();

    if let Some(v) = map.get("type").or_else(|| map.get("kind")).or_else(|| map.get("chart")).and_then(|v| v.as_str()) {
        kind = parse_chart_kind(v);
    }
    if let Some(t) = map.get("title").and_then(json_val_to_string).filter(|s| !s.is_empty()) {
        title = Some(t);
    }
    if let Some(w_val) = map.get("width").and_then(json_val_to_string)
        && let Some(w) = parse_length_emu(&w_val, UnitlessLength::Millimeters)
    {
        size.width = w.max(EMU_PER_INCH);
    }
    if let Some(h_val) = map.get("height").and_then(json_val_to_string)
        && let Some(h) = parse_length_emu(&h_val, UnitlessLength::Millimeters)
    {
        size.height = h.max(EMU_PER_INCH);
    }
    if let Some(cats_v) = map
        .get("categories")
        .or_else(|| map.get("labels"))
        .or_else(|| map.get("x"))
    {
        match cats_v {
            serde_json::Value::Array(arr) => {
                categories = arr.iter().filter_map(json_val_to_string).collect();
            }
            serde_json::Value::String(s) => {
                categories = parse_yaml_string_list(s);
            }
            _ => {}
        }
    }
    if let Some(series_v) = map.get("series").or_else(|| map.get("data")).and_then(|v| v.as_array()) {
        parsed_series = parse_chart_series_array(series_v);
    }
    if let Some(dl_v) = map
        .get("data_labels")
        .or_else(|| map.get("show_values"))
        .or_else(|| map.get("show_data"))
    {
        let mut spec = ChartDataLabelSpec::default();
        let mut enabled = true;
        match dl_v {
            serde_json::Value::Bool(true) => {
                spec.show_value = true;
            }
            serde_json::Value::Bool(false) => enabled = false,
            serde_json::Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                "false" | "off" | "none" => enabled = false,
                "percent" | "pct" => spec.show_percent = true,
                "both" | "all" => {
                    spec.show_value = true;
                    spec.show_percent = true;
                }
                "category" | "cat" => spec.show_category = true,
                _ => spec.show_value = true,
            },
            _ => enabled = false,
        }
        if enabled {
            if map.get("show_percent").and_then(|v| v.as_bool()) == Some(true) {
                spec.show_percent = true;
            }
            if let Some(pos) = map
                .get("label_position")
                .or_else(|| map.get("data_label_position"))
                .and_then(|v| v.as_str())
                .and_then(parse_label_position)
            {
                spec.position = Some(pos);
            }
            opts.data_labels = Some(spec);
        }
    }
    if let Some(lv) = map.get("legend") {
        opts.legend = parse_legend_option(lv);
    }
    if let Some(cv) = map.get("colors").or_else(|| map.get("palette")).and_then(|v| v.as_array()) {
        opts.palette = cv.iter().filter_map(|v| v.as_str()).filter_map(parse_hex_rgb).collect();
    }
    let mut y_r = map.get("y_range").and_then(parse_axis_range_pair).unwrap_or((None, None));
    if let Some(ymin) = map.get("y_min").and_then(json_val_to_f64) {
        y_r.0 = Some(ymin);
    }
    if let Some(ymax) = map.get("y_max").and_then(json_val_to_f64) {
        y_r.1 = Some(ymax);
    }
    if y_r.0.is_some() || y_r.1.is_some() {
        opts.y_range = Some(y_r);
    }
    let mut y2_r = map.get("y2_range").and_then(parse_axis_range_pair).unwrap_or((None, None));
    if let Some(ymin) = map.get("y2_min").and_then(json_val_to_f64) {
        y2_r.0 = Some(ymin);
    }
    if let Some(ymax) = map.get("y2_max").and_then(json_val_to_f64) {
        y2_r.1 = Some(ymax);
    }
    if y2_r.0.is_some() || y2_r.1.is_some() {
        opts.y2_range = Some(y2_r);
    }

    ParsedChartBlockSpec {
        kind,
        title,
        size,
        categories,
        parsed_series,
        opts,
    }
}

fn finalize_combo_chart_series(
    kind: &mut NewChartKind,
    parsed_series: &mut Vec<ParsedChartSeriesItem>,
    opts: &mut ChartFenceOptions,
) {
    let any_line = parsed_series.iter().any(|s| s.is_line == Some(true));
    let any_bar = parsed_series.iter().any(|s| s.is_line == Some(false));
    let any_secondary = parsed_series.iter().any(|s| s.secondary_axis) || opts.y2_range.is_some();
    if matches!(
        *kind,
        NewChartKind::ComboColumnLine | NewChartKind::ComboColumnLineSecondaryAxis
    ) || (any_line
        && (any_bar
            || !matches!(
                *kind,
                NewChartKind::Line | NewChartKind::StackedLine | NewChartKind::PercentStackedLine
            )))
    {
        if any_secondary {
            *kind = NewChartKind::ComboColumnLineSecondaryAxis;
        } else if !matches!(
            *kind,
            NewChartKind::ComboColumnLine | NewChartKind::ComboColumnLineSecondaryAxis
        ) {
            *kind = NewChartKind::ComboColumnLine;
        }
    }

    if matches!(
        *kind,
        NewChartKind::ComboColumnLine | NewChartKind::ComboColumnLineSecondaryAxis
    ) && parsed_series.len() >= 2
    {
        let items = std::mem::take(parsed_series);
        let explicit_types = items.iter().any(|s| s.is_line.is_some());
        let mut bars = Vec::new();
        let mut lines = Vec::new();
        if explicit_types {
            for s in items {
                if s.is_line == Some(true) {
                    lines.push(s);
                } else {
                    bars.push(s);
                }
            }
        } else {
            let split_at = items.len() - 1;
            let mut it = items.into_iter();
            bars.extend(it.by_ref().take(split_at));
            lines.extend(it);
        }
        if !bars.is_empty() && !lines.is_empty() {
            opts.combo_counts = Some((bars.len(), lines.len()));
            *parsed_series = bars;
            parsed_series.extend(lines);
        } else if bars.is_empty() {
            *kind = NewChartKind::Line;
            *parsed_series = lines;
        } else {
            *kind = NewChartKind::ClusteredColumn;
            *parsed_series = bars;
        }
    }
    opts.series_colors = parsed_series.iter().map(|s| s.color).collect();
}

/// Build and register an editable native PPTX chart directly from a structured YAML `Value`
/// (e.g. a composite `policy-sheet` cell with `chart:`).
pub(super) fn emit_chart_from_yaml_value(
    val: &serde_json::Value,
    frame: EmuRect,
    slide_id: ibis_doc_model::SlideId,
    presentation: &mut Presentation,
    source: &mut crate::save::Source,
    fresh_shape_id: &mut impl FnMut() -> ShapeId,
) -> Result<Option<Shape>, Error> {
    let Some(map) = val.as_object() else {
        return Ok(None);
    };
    let mut parsed = parse_chart_spec_from_map(map);
    if parsed.parsed_series.is_empty() {
        return Ok(None);
    }
    finalize_combo_chart_series(&mut parsed.kind, &mut parsed.parsed_series, &mut parsed.opts);

    let temp_series: Vec<Series> = parsed
        .parsed_series
        .iter()
        .map(|s| Series {
            name: s.name.clone(),
            categories: parsed.categories.clone(),
            values: s.values.clone(),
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
    let chart_data = crate::save::pptx_chart_data::workbook_from_chart(&temp_chart)?;
    let wb_pres = crate::read(&chart_data.workbook)?;

    let sid = fresh_shape_id();
    let mut chart_shape = source.new_chart_kind(presentation, slide_id, sid, frame, parsed.kind)?;
    if let ShapeKind::Chart(cbox) = &mut chart_shape.kind {
        let mut chart = (**cbox).clone();
        if let Some((bar_cnt, line_cnt)) = parsed.opts.combo_counts
            && chart.groups.len() >= 2
        {
            for (g_idx, want) in [bar_cnt, line_cnt].into_iter().enumerate() {
                let g = &mut chart.groups[g_idx];
                if !g.series.is_empty() {
                    while g.series.len() < want {
                        let mut extra = g.series.last().cloned().expect("group series");
                        extra.point_fills.clear();
                        g.series.push(extra);
                    }
                    g.series.truncate(want.max(1));
                }
            }
        }
        chart = crate::save::pptx_chart_data::chart_from_data(&chart, &wb_pres, &chart_data.series);
        if let Some(t) = &parsed.title {
            chart.title = match chart.title.take() {
                Some(mut existing) => {
                    existing.text = t.clone();
                    Some(existing)
                }
                None => Some(ChartTitle {
                    text: t.clone(),
                    style: ChartText::default(),
                    at: None,
                }),
            };
        }
        apply_chart_fence_options(&mut chart, &parsed.opts, parsed.categories.len());
        source.set_chart_data(sid, chart.clone(), chart_data);
        *cbox = Box::new(chart);
    }
    Ok(Some(chart_shape))
}

pub(super) fn build_chart_block(content: &str, ctx: &mut ParseContext<'_>) -> Result<Block, Error> {
    let mut kind = NewChartKind::ClusteredColumn;
    let mut title: Option<String> = None;
    let mut size = DEFAULT_CHART_SIZE;
    let mut categories: Vec<String> = Vec::new();
    let mut parsed_series: Vec<ParsedChartSeriesItem> = Vec::new();
    let mut opts = ChartFenceOptions::default();

    // Try structured YAML mapping first (`serde_saphyr`), keeping compatibility with line/CSV fallback.
    if let Ok(serde_json::Value::Object(map)) = serde_saphyr::from_str::<serde_json::Value>(content) {
        let spec = parse_chart_spec_from_map(&map);
        kind = spec.kind;
        title = spec.title;
        size = spec.size;
        categories = spec.categories;
        parsed_series = spec.parsed_series;
        opts = spec.opts;
    }

    // Delegate CSV and alternative YAML series formats to `sorane_mark::parse_chart_spec`.
    if parsed_series.is_empty()
        && let Ok(spec) = sorane_mark::parse_chart_spec(content, "", None)
        && !spec.series.is_empty()
    {
        kind = parse_chart_kind(&spec.kind);
        if title.is_none() {
            title = spec.title;
        }
        if categories.is_empty() {
            categories = spec.categories;
        }
        parsed_series = spec
            .series
            .into_iter()
            .map(|s| ParsedChartSeriesItem {
                name: s.name,
                values: s.values.into_iter().map(|v| v.map(Number)).collect(),
                is_line: None,
                secondary_axis: false,
                color: s.color.as_deref().and_then(parse_hex_rgb),
            })
            .collect();
        if opts.y_range.is_none() && (spec.y_min.is_some() || spec.y_max.is_some()) {
            opts.y_range = Some((spec.y_min, spec.y_max));
        }
        if opts.data_labels.is_none() && spec.show_values {
            opts.data_labels = Some(ChartDataLabelSpec {
                show_value: true,
                ..ChartDataLabelSpec::default()
            });
        }
        if opts.legend.is_none() {
            if let Some(pos) = spec.legend_position.as_deref() {
                opts.legend = parse_legend_option(&serde_json::Value::String(pos.to_owned()));
            } else if let Some(show) = spec.legend_show {
                opts.legend = parse_legend_option(&serde_json::Value::Bool(show));
            }
        }
        if opts.palette.is_empty() && !spec.palette.is_empty() {
            opts.palette = spec
                .palette
                .iter()
                .filter_map(|c| parse_hex_rgb(c))
                .collect();
        }
    }

    // Minimal line-by-line fallback for `- name: X, values: [..]` without braces.
    if parsed_series.is_empty() {
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("- ")
                && let Some((sname, svals)) = parse_yaml_series_item(rest)
            {
                parsed_series.push(ParsedChartSeriesItem {
                    name: sname,
                    values: svals,
                    is_line: None,
                    secondary_axis: false,
                    color: None,
                });
                continue;
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim();
                match key.as_str() {
                    "type" | "kind" | "chart" => kind = parse_chart_kind(val),
                    "title" => {
                        let t = unquote_yaml(val);
                        if !t.is_empty() {
                            title = Some(t);
                        }
                    }
                    "width" => {
                        if let Some(w) = parse_length_emu(val, UnitlessLength::Millimeters) {
                            size.width = w.max(EMU_PER_INCH);
                        }
                    }
                    "height" => {
                        if let Some(h) = parse_length_emu(val, UnitlessLength::Millimeters) {
                            size.height = h.max(EMU_PER_INCH);
                        }
                    }
                    "categories" | "labels" | "x" => {
                        if categories.is_empty() {
                            categories = parse_yaml_string_list(val);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    finalize_combo_chart_series(&mut kind, &mut parsed_series, &mut opts);
    let series_list = parsed_series
        .into_iter()
        .map(|s| (s.name, s.values))
        .collect();

    build_chart_block_from_spec(
        kind,
        title,
        size,
        categories,
        series_list,
        &[],
        false,
        None,
        None,
        Some(&opts),
        content,
        ctx,
    )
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

/// Infer `NewChartKind` from a parsed or table-derived `Chart` model.
pub(super) fn infer_new_chart_kind(chart: &Chart) -> NewChartKind {
    if chart.groups.len() >= 2 {
        let g0 = &chart.groups[0];
        let g1 = &chart.groups[1];
        if matches!(g0.kind, ChartType::Bar { horizontal: false, .. })
            && matches!(g1.kind, ChartType::Line)
        {
            let has_two_val_axes = chart
                .axes
                .iter()
                .filter(|a| a.kind == AxisKind::Value)
                .count()
                >= 2;
            let diff_val_axis = !g0.axes.is_empty()
                && !g1.axes.is_empty()
                && g0.axes.get(1) != g1.axes.get(1);
            return if has_two_val_axes || diff_val_axis {
                NewChartKind::ComboColumnLineSecondaryAxis
            } else {
                NewChartKind::ComboColumnLine
            };
        }
        if matches!(g0.kind, ChartType::Area)
            && matches!(g1.kind, ChartType::Bar { horizontal: false, .. })
        {
            return NewChartKind::ComboAreaColumn;
        }
    }
    match chart.groups.as_slice() {
        [group] => match (group.kind, group.grouping) {
            (ChartType::Pie { .. }, _) => NewChartKind::Pie,
            (ChartType::Doughnut { .. }, _) => NewChartKind::Doughnut,
            (ChartType::Bar { horizontal: true, .. }, Grouping::PercentStacked) => {
                NewChartKind::PercentStackedBar
            }
            (ChartType::Bar { horizontal: true, .. }, Grouping::Stacked) => {
                NewChartKind::StackedBar
            }
            (ChartType::Bar { horizontal: true, .. }, _) => NewChartKind::ClusteredBar,
            (ChartType::Bar { horizontal: false, .. }, Grouping::PercentStacked) => {
                NewChartKind::PercentStackedColumn
            }
            (ChartType::Bar { horizontal: false, .. }, Grouping::Stacked) => {
                NewChartKind::StackedColumn
            }
            (ChartType::Bar { horizontal: false, .. }, _) => NewChartKind::ClusteredColumn,
            (ChartType::Line, Grouping::PercentStacked) => NewChartKind::PercentStackedLine,
            (ChartType::Line, Grouping::Stacked) => NewChartKind::StackedLine,
            (ChartType::Line, _) => NewChartKind::Line,
            (ChartType::Area, Grouping::PercentStacked) => NewChartKind::PercentStackedArea,
            (ChartType::Area, Grouping::Stacked) => NewChartKind::StackedArea,
            (ChartType::Area, _) => NewChartKind::Area,
            (ChartType::Radar { .. }, _) => NewChartKind::Radar,
            (ChartType::Scatter { .. }, _) => NewChartKind::Scatter,
            _ => NewChartKind::ClusteredColumn,
        },
        _ => NewChartKind::ClusteredColumn,
    }
}

/// Match each template group's series slot count to `src` before calling
/// `chart_from_data` so multi-group combo charts assign series to the right group.
pub(super) fn prepare_chart_group_sizes(template: &mut Chart, src: &Chart) {
    if template.groups.len() != src.groups.len() || src.groups.len() <= 1 {
        return;
    }
    for (dst_g, src_g) in template.groups.iter_mut().zip(&src.groups) {
        let want = src_g.series.len().max(1);
        if dst_g.series.is_empty() {
            continue;
        }
        while dst_g.series.len() < want {
            let mut extra = dst_g.series.last().cloned().expect("template group series");
            extra.point_fills.clear();
            extra.point_strokes.clear();
            extra.point_explosions.clear();
            if let Some(labels) = extra.labels.as_mut() {
                labels.points.clear();
            }
            dst_g.series.push(extra);
        }
        dst_g.series.truncate(want);
    }
}

/// Propagate labels, explicit RGB colors, markers, legend visibility/position, and
/// axis ranges from a source `Chart` onto a freshly instantiated slide `Chart`.
pub(super) fn apply_source_chart_formatting(chart: &mut Chart, src: &Chart) {
    if chart.groups.len() != src.groups.len() {
        copy_chart_group_topology(chart, src);
    } else if let (
        [ChartGroup { kind: ChartType::Doughnut { hole: dst_h, .. }, .. }],
        [ChartGroup { kind: ChartType::Doughnut { hole: src_h, .. }, .. }],
    ) = (chart.groups.as_mut_slice(), src.groups.as_slice())
    {
        *dst_h = *src_h;
    }

    for (dst_s, src_s) in chart
        .groups
        .iter_mut()
        .flat_map(|g| g.series.iter_mut())
        .zip(src.groups.iter().flat_map(|g| g.series.iter()))
    {
        if let Some(labels) = &src_s.labels {
            dst_s.labels = Some(labels.clone());
        }
        if matches!(src_s.fill, Fill::Solid(c) if c.theme.is_none()) {
            dst_s.fill = src_s.fill.clone();
            dst_s.has_format = true;
        }
        if !src_s.point_fills.is_empty() {
            dst_s.point_fills = src_s.point_fills.clone();
        }
        if !src_s.point_explosions.is_empty() {
            dst_s.point_explosions = src_s.point_explosions.clone();
        }
        if let Some(stroke) = &src_s.stroke
            && stroke.color.theme.is_none()
        {
            dst_s.stroke = Some(stroke.clone());
            dst_s.has_format = true;
        }
        if let Some(marker) = &src_s.marker {
            dst_s.marker = Some(marker.clone());
        }
    }

    if src.legend.is_none() && (!src.axes.is_empty() || src.mermaid_source.as_str().is_some()) {
        chart.legend = None;
    } else if let (Some(existing), Some(src_l)) = (&mut chart.legend, &src.legend)
        && src_l.source_position.is_some()
    {
        existing.side = src_l.side;
        existing.source_position = src_l.source_position;
        existing.layout = None;
    }

    for (dst_ax, src_ax) in chart
        .axes
        .iter_mut()
        .filter(|a| a.kind == AxisKind::Value)
        .zip(src.axes.iter().filter(|a| a.kind == AxisKind::Value))
    {
        if src_ax.min.is_some() {
            dst_ax.min = src_ax.min;
        }
        if src_ax.max.is_some() {
            dst_ax.max = src_ax.max;
        }
        if src_ax.major_unit.is_some() {
            dst_ax.major_unit = src_ax.major_unit;
        }
    }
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
                    None,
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
    let mut unreadable_sorane_mark = false;
    if let Some((bytes, width_px, height_px)) =
        sorane_mark_bridge::render_svg_fence(fence_info, content, ctx.sorane_mark_theme.as_ref())
    {
        let size = diagram_picture_size(width_px, height_px, area);
        let is_non_sequence_header = {
            let lower = content.trim_start().to_ascii_lowercase();
            !lower.starts_with("@startuml")
        };
        if area.is_some()
            && !is_non_sequence_header
            && !String::from_utf8_lossy(&bytes).contains("data-activity-kind=")
        {
            let scale = (size.width as f64 / (width_px.max(1) as i64 * EMU_PER_PX) as f64)
                .min(size.height as f64 / (height_px.max(1) as i64 * EMU_PER_PX) as f64);
            if 11.5 * 0.75 * scale < 7.5 {
                // Fall through to the viewport-aware native renderer before emitting a diagnostic.
                unreadable_sorane_mark = true;
            }
        }
        if !unreadable_sorane_mark {
            let marker = format!("__plantuml__:{fence_lang}");
            return build_sized_picture_paragraph(MediaFormat::Svg, bytes, size, &marker, content, ctx);
        }
    }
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
            let size = diagram_picture_size(width_px, height_px, area);
            let scale = (size.width as f64 / (width_px.max(1) as i64 * EMU_PER_PX) as f64)
                .min(size.height as f64 / (height_px.max(1) as i64 * EMU_PER_PX) as f64);
            if !unreadable_sorane_mark || area.is_none() || 11.5 * 0.75 * scale >= 7.5 {
                let marker = format!("__plantuml__:{fence_lang}");
                return build_sized_picture_paragraph(MediaFormat::Svg, bytes, size, &marker, content, ctx);
            }
        }
    }
    if unreadable_sorane_mark {
        let mut text = format!(
            "{PLANTUML_DIAGNOSTIC_PREFIX}図の幅が段組に収まらず、文字サイズが可読下限（7.5pt）を下回るためソースのまま保持しました。\n"
        );
        write_named_fence(fence_lang, content, &mut text);
        return build_code_block(text.trim_end_matches('\n'), ctx);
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
    let (w, h) = sorane_mark::parse_svg_dimensions(svg);
    (w.unwrap_or(720).clamp(64, 2400), h.unwrap_or(420).clamp(64, 2400))
}

#[inline(never)]
pub(super) fn push_fenced_block(
    fence_info: &str,
    content: &str,
    ctx: &mut ParseContext<'_>,
    blocks: &mut Vec<Block>,
) -> Result<(), Error> {
    use super::fence_routing::{FenceRoute, NativeFenceKind, classify_fence, fence_language};

    let first = fence_language(fence_info).to_ascii_lowercase();
    match classify_fence(fence_info, ctx.target) {
        FenceRoute::Native(NativeFenceKind::PolicyRefs) => {
            if !try_push_policy_refs_blocks(content, fence_info, ctx, blocks) {
                blocks.push(build_styled_code_block(content, fence_info, ctx));
            }
        }
        FenceRoute::Native(kind) => {
            let block = match kind {
                NativeFenceKind::DisplayMath => build_display_math_block(content, None, ctx),
                NativeFenceKind::Chart => build_chart_block(content, ctx)?,
                NativeFenceKind::Mermaid => build_mermaid_block(content, ctx)?,
                NativeFenceKind::PlantUml => build_plantuml_block(&first, fence_info, content, ctx),
                NativeFenceKind::RawSvg => build_svg_block(content, ctx),
                NativeFenceKind::LinkCard => build_link_card_block(content, ctx),
                NativeFenceKind::Browser => build_browser_block(fence_info, content, ctx),
                NativeFenceKind::AsciiArt => build_ascii_art_block(fence_info, content, ctx),
                NativeFenceKind::Bpmn => build_bpmn_block(&first, fence_info, content, ctx),
                NativeFenceKind::PolicyTable => {
                    if let Some(tbl) = build_policy_table_block(&first, fence_info, content, ctx) {
                        tbl
                    } else {
                        build_styled_code_block(content, fence_info, ctx)
                    }
                }
                NativeFenceKind::PolicyRefs => unreachable!(),
                NativeFenceKind::DesignSpec => build_design_spec_block(fence_info, content, ctx),
                NativeFenceKind::DocxSpecTable => {
                    if let Some(tbl) = spec_blocks::render_docx_spec_table(&first, content) {
                        build_table_block(tbl.headers, tbl.alignments, tbl.rows, ctx, 0)
                    } else {
                        build_styled_code_block(content, fence_info, ctx)
                    }
                }
                NativeFenceKind::StandardsTable => {
                    if let Some(tbl) = standards::render_standards_docx_table(&first, content) {
                        build_table_block(tbl.headers, tbl.alignments, tbl.rows, ctx, 0)
                    } else {
                        build_styled_code_block(content, fence_info, ctx)
                    }
                }
                NativeFenceKind::CsvTable => {
                    let delim = if first == "tsv" { '\t' } else { ',' };
                    if let Some(tbl) = build_csv_table_block(content, delim, ctx, 0) {
                        tbl
                    } else {
                        build_styled_code_block(content, fence_info, ctx)
                    }
                }
                NativeFenceKind::PassthroughCode => build_styled_code_block(content, fence_info, ctx),
            };
            blocks.push(block);
        }
        FenceRoute::SoraneMarkSvg { preserve_code_style } => {
            blocks.push(build_sorane_mark_or_fallback(
                fence_info,
                content,
                |ctx| {
                    if preserve_code_style {
                        build_styled_code_block(content, fence_info, ctx)
                    } else {
                        build_code_block(content, ctx)
                    }
                },
                ctx,
            ));
        }
        FenceRoute::SoraneMarkBlocks => {
            if let Some(doc) = sorane_mark_bridge::render_fence_blocks_for_docx(
                fence_info,
                content,
                ctx.sorane_mark_theme.as_ref(),
            ) {
                push_fence_blocks_into(&doc.blocks, fence_info, content, ctx, blocks);
            } else {
                blocks.push(build_styled_code_block(content, fence_info, ctx));
            }
        }
        FenceRoute::SoraneMarkSvgAndBlocks => {
            let initial_len = blocks.len();
            if let Some((bytes, w, h)) = sorane_mark_bridge::render_svg_fence(
                fence_info,
                content,
                ctx.sorane_mark_theme.as_ref(),
            ) {
                let source = format!("{}\n{}", fence_info.trim(), content.trim_end_matches('\n'));
                blocks.push(build_diagram_svg_paragraph(
                    bytes,
                    w,
                    h,
                    sorane_mark_bridge::MARKER,
                    &source,
                    ctx,
                ));
            }
            if let Some(doc) = sorane_mark_bridge::render_fence_table_companion_for_docx(
                fence_info,
                content,
                ctx.sorane_mark_theme.as_ref(),
            ) {
                push_fence_blocks_into(&doc.blocks, fence_info, content, ctx, blocks);
            }
            if blocks.len() == initial_len {
                blocks.push(build_styled_code_block(content, fence_info, ctx));
            }
        }
        FenceRoute::OrdinaryCode => {
            blocks.push(build_styled_code_block(content, fence_info, ctx));
        }
    }
    Ok(())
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
pub(super) fn build_link_card_block(content: &str, ctx: &mut ParseContext<'_>) -> Block {
    if let Some((bytes, w, h)) = qr::render_link_card_svg(content) {
        build_diagram_svg_paragraph(bytes, w, h, "__link__", content.trim(), ctx)
    } else {
        build_code_block(content, ctx)
    }
}

#[inline(never)]
pub(super) fn build_browser_block(fence_info: &str, content: &str, ctx: &mut ParseContext<'_>) -> Block {
    let is_html = sorane_mark_bridge::is_browser_html_info(fence_info);
    let mut source = format!("{}\n{content}", fence_info.trim());
    if is_html && !content.is_empty() {
        source.push('\n');
    }
    match sorane_mark_bridge::render_browser_fence(fence_info, content, ctx.sorane_mark_theme.as_ref()) {
        Ok((png, w, h)) => build_picture_paragraph(
            MediaFormat::Png,
            png,
            w,
            h,
            sorane_mark_bridge::MARKER,
            &source,
            ctx,
        ),
        Err(message) if is_html => {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="560" height="76" viewBox="0 0 560 76"><rect width="560" height="76" rx="8" fill="#F8FAFC"/><text x="16" y="30" font-family="sans-serif" font-size="16" fill="#0F172A">Browser HTML preview unavailable</text><text x="16" y="54" font-family="sans-serif" font-size="14" fill="#475569">{}</text></svg>"##,
                crate::docx_convert::xml_escape(&message),
            );
            build_diagram_svg_paragraph(
                svg.into_bytes(),
                560,
                76,
                sorane_mark_bridge::MARKER,
                &source,
                ctx,
            )
        }
        Err(_) => build_code_block(content, ctx),
    }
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

#[inline(never)]
pub(super) fn collect_policy_titles_from_markdown(source: &str) -> Option<Box<HashMap<String, String>>> {
    if !source.contains("policy") {
        return None;
    }
    let mut titles = HashMap::new();
    let mut in_fence: Option<(char, usize, String)> = None;
    let mut buf = String::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some((ch, width, ref lang)) = in_fence {
            let close_w = trimmed.chars().take_while(|&c| c == ch).count();
            if close_w >= width && trimmed[close_w * ch.len_utf8()..].trim().is_empty() {
                if matches!(lang.as_str(), "policy" | "policy-list")
                    && let Ok(items) = sorane_mark::parse_policy_fence(&buf)
                {
                    for item in items {
                        titles.entry(item.id).or_insert(item.title);
                    }
                }
                buf.clear();
                in_fence = None;
            } else {
                buf.push_str(line);
                buf.push('\n');
            }
            continue;
        }
        let first = trimmed.chars().next();
        if matches!(first, Some('`' | '~')) {
            let ch = first.unwrap();
            let width = trimmed.chars().take_while(|&c| c == ch).count();
            if width >= 3 {
                let info = trimmed[width * ch.len_utf8()..].trim();
                let lang = info
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                buf.clear();
                in_fence = Some((ch, width, lang));
            }
        }
    }
    (!titles.is_empty()).then(|| Box::new(titles))
}

#[inline(never)]
fn build_policy_table_block(
    lang: &str,
    fence_info: &str,
    content: &str,
    ctx: &mut ParseContext<'_>,
) -> Option<Block> {
    let items = sorane_mark::parse_policy_fence(content).ok()?;
    if items.is_empty() {
        return None;
    }
    let explicit_cols = fence_info
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("columns="))
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&c| c == 1 || c == 2);
    let cols = explicit_cols.unwrap_or(if lang == "policy-list" || items.len() > 1 { 2 } else { 1 });

    let usable_width = ctx
        .page
        .size
        .width
        .saturating_sub(ctx.page.left)
        .saturating_sub(ctx.page.right);
    let total_width: Emu = if usable_width >= 4 * EMU_PER_INCH {
        usable_width
    } else {
        6 * EMU_PER_INCH
    };
    let col_w = (total_width / cols as Emu) / 635 * 635;
    let columns = vec![col_w; cols];
    let line = FlowBorder {
        width: 12_700 / 2,
        color: Rgb::BLACK,
        style: BorderStyle::Single,
        space: 0,
        art: None,
        auto: false,
        theme: None,
    };

    let mut rows = Vec::new();
    for chunk in items.chunks(cols) {
        let mut cells = Vec::with_capacity(cols);
        for c_idx in 0..cols {
            cells.push(build_policy_cell(chunk.get(c_idx), line, ctx));
        }
        rows.push(FlowRow {
            id: ctx.fresh_id(),
            height: ibis_doc_model::RowHeight::Auto,
            header: false,
            cant_split: true,
            cells,
            ..FlowRow::default()
        });
    }

    let mut table = FlowTable {
        id: ctx.fresh_id(),
        columns,
        rows,
        indent: 0,
        align: FlowAlign::Left,
        cell_spacing: None,
        borders: [Some(Some(line)); 6],
        style: Some(TableStyleRef {
            id: "TableGrid".to_string(),
            row_band: 1,
            col_band: 1,
        }),
        look: TableLook {
            first_row: false,
            last_row: false,
            first_column: false,
            last_column: false,
            no_hband: true,
            no_vband: true,
        },
        autofit: None,
        floating: None,
        ..FlowTable::default()
    };
    table.apply_style(&ctx.styles);
    Some(Block::Table(table))
}

#[inline(never)]
fn make_policy_para(
    runs: Vec<FlowRun>,
    left_emu: Option<Emu>,
    first_line_emu: Option<Emu>,
    after_pt: i64,
    ctx: &mut ParseContext<'_>,
) -> Block {
    let mut p = FlowParagraph {
        id: ctx.fresh_id(),
        style: ctx.styles.default_paragraph.clone(),
        table_style: Some("TableGrid".to_string()),
        direct: ParaFormat {
            left: left_emu,
            first_line: first_line_emu,
            before: Some(0),
            after: Some(after_pt * EMU_PER_PT),
            ..ParaFormat::default()
        },
        runs,
        ..FlowParagraph::default()
    };
    p.resolve(&ctx.styles);
    p.normalize();
    Block::Paragraph(p)
}

#[inline(never)]
fn build_policy_cell(
    item: Option<&sorane_mark::PolicyItem>,
    line: FlowBorder,
    ctx: &mut ParseContext<'_>,
) -> FlowCell {
    let mut blocks = Vec::new();
    if let Some(item) = item {
        let bold_fmt = RunFormat {
            bold: Some(true),
            ..RunFormat::default()
        };
        let title_runs = parse_inlines(&format!("{}　{}", item.id, item.title), ctx, &bold_fmt);
        blocks.push(make_policy_para(title_runs, None, None, 2, ctx));

        if !item.overview.is_empty() {
            let hdr = parse_inlines("【取組概要】", ctx, &bold_fmt);
            blocks.push(make_policy_para(hdr, None, None, 1, ctx));
            for entry in &item.overview {
                let mut runs = vec![FlowRun::new(
                    FlowRunKind::Text("・ ".to_string()),
                    FlowRunStyle::default(),
                )];
                runs.extend(parse_inlines(entry, ctx, &RunFormat::default()));
                blocks.push(make_policy_para(
                    runs,
                    Some(10 * EMU_PER_PT),
                    Some(-10 * EMU_PER_PT),
                    1,
                    ctx,
                ));
            }
        }

        if !item.goals.is_empty() {
            let hdr = parse_inlines("【目標と取組期限】", ctx, &bold_fmt);
            blocks.push(make_policy_para(hdr, None, None, 1, ctx));
            for entry in &item.goals {
                let mut runs = vec![FlowRun::new(
                    FlowRunKind::Text("・ ".to_string()),
                    FlowRunStyle::default(),
                )];
                runs.extend(parse_inlines(entry, ctx, &RunFormat::default()));
                blocks.push(make_policy_para(
                    runs,
                    Some(10 * EMU_PER_PT),
                    Some(-10 * EMU_PER_PT),
                    1,
                    ctx,
                ));
            }
        }

        let lead = item.lead_ministry.as_deref().unwrap_or("—");
        let related = if item.related_ministries.is_empty() {
            "—".to_string()
        } else {
            item.related_ministries.join("　")
        };
        let mut min_runs = parse_inlines("【主担当府省庁】 ", ctx, &bold_fmt);
        min_runs.extend(parse_inlines(&format!("{lead}　"), ctx, &RunFormat::default()));
        min_runs.extend(parse_inlines("【関係府省庁】 ", ctx, &bold_fmt));
        min_runs.extend(parse_inlines(&related, ctx, &RunFormat::default()));
        blocks.push(make_policy_para(min_runs, None, None, 0, ctx));
    } else {
        blocks.push(make_policy_para(Vec::new(), None, None, 0, ctx));
    }

    FlowCell {
        id: ctx.fresh_id(),
        blocks,
        span: 1,
        merge: ibis_doc_model::VerticalMerge::None,
        shading: None,
        borders: [Some(line), Some(line), Some(line), Some(line)],
        own_borders: [None; 4],
        diagonals: [None; 2],
        anchor: ibis_doc_model::CellAnchor::Top,
        direction: ibis_doc_model::CellDirection::LrTb,
        margins: [60 * 635, 110 * 635, 60 * 635, 110 * 635],
        no_wrap: false,
        ..FlowCell::default()
    }
}

#[inline(never)]
pub(super) fn try_push_policy_refs_blocks(
    content: &str,
    fence_info: &str,
    ctx: &mut ParseContext<'_>,
    blocks: &mut Vec<Block>,
) -> bool {
    let Some(mut built) = build_policy_refs_blocks(content, fence_info, ctx) else {
        return false;
    };
    blocks.append(&mut built);
    true
}

#[inline(never)]
fn build_policy_refs_blocks(
    content: &str,
    fence_info: &str,
    ctx: &mut ParseContext<'_>,
) -> Option<Vec<Block>> {
    let ids = sorane_mark::parse_policy_refs_fence(content).ok()?;
    if ids.is_empty() {
        return None;
    }
    let heading = fence_info
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("title="))
        .map(|s| s.trim_matches(['"', '\'']).to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "【施策例】".to_string());

    let bold_fmt = RunFormat {
        bold: Some(true),
        ..RunFormat::default()
    };
    let mut blocks = Vec::with_capacity(1 + ids.len());

    let mut hdr_p = FlowParagraph {
        id: ctx.fresh_id(),
        style: ctx.styles.default_paragraph.clone(),
        direct: ParaFormat {
            before: Some(4 * EMU_PER_PT),
            after: Some(1 * EMU_PER_PT),
            keep_next: Some(true),
            ..ParaFormat::default()
        },
        runs: parse_inlines(&heading, ctx, &bold_fmt),
        ..FlowParagraph::default()
    };
    hdr_p.resolve(&ctx.styles);
    hdr_p.normalize();
    blocks.push(Block::Paragraph(hdr_p));

    for id in ids {
        let title = ctx
            .policy_titles
            .as_deref()
            .and_then(|map| map.get(&id))
            .cloned();
        let line_text = match title {
            Some(t) if !t.is_empty() => format!("・ {id}　{t}"),
            _ => format!("・ {id}"),
        };
        let mut p = FlowParagraph {
            id: ctx.fresh_id(),
            style: ctx.styles.default_paragraph.clone(),
            direct: ParaFormat {
                left: Some(12 * EMU_PER_PT),
                first_line: Some(-12 * EMU_PER_PT),
                before: Some(0),
                after: Some(1 * EMU_PER_PT),
                ..ParaFormat::default()
            },
            runs: parse_inlines(&line_text, ctx, &RunFormat::default()),
            ..FlowParagraph::default()
        };
        p.resolve(&ctx.styles);
        p.normalize();
        blocks.push(Block::Paragraph(p));
    }
    Some(blocks)
}

fn push_fence_inlines(
    inlines: &[sorane_mark_bridge::FenceInline],
    base_fmt: &RunFormat,
    base_link: Option<&Link>,
    base_rev: Option<&Revision>,
    out: &mut Vec<FlowRun>,
) {
    use sorane_mark_bridge::FenceInline;
    let make_run = |kind: FlowRunKind, fmt: &RunFormat, link: Option<&Link>, rev: Option<&Revision>| FlowRun {
        kind,
        style: FlowRunStyle::default(),
        format: fmt.clone(),
        char_style: None,
        link: link.cloned(),
        revision: rev.cloned(),
        show_field_code: false,
        field_locked: false,
        control: None,
    };
    for node in inlines {
        match node {
            FenceInline::Text { text } => {
                if !text.is_empty() {
                    out.push(make_run(FlowRunKind::Text(text.clone()), base_fmt, base_link, base_rev));
                }
            }
            FenceInline::Strong { children } => {
                let mut fmt = base_fmt.clone();
                fmt.bold = Some(true);
                push_fence_inlines(children, &fmt, base_link, base_rev, out);
            }
            FenceInline::Emphasis { children } => {
                let mut fmt = base_fmt.clone();
                fmt.italic = Some(true);
                push_fence_inlines(children, &fmt, base_link, base_rev, out);
            }
            FenceInline::Underline { children } => {
                let mut fmt = base_fmt.clone();
                fmt.underline = Some(true);
                push_fence_inlines(children, &fmt, base_link, base_rev, out);
            }
            FenceInline::Superscript { children } => {
                let mut fmt = base_fmt.clone();
                fmt.position = Some(VerticalPosition::Superscript);
                push_fence_inlines(children, &fmt, base_link, base_rev, out);
            }
            FenceInline::Subscript { children } => {
                let mut fmt = base_fmt.clone();
                fmt.position = Some(VerticalPosition::Subscript);
                push_fence_inlines(children, &fmt, base_link, base_rev, out);
            }
            FenceInline::Code { text } => {
                let mut fmt = base_fmt.clone();
                fmt.font = Some(CODE_FONT.to_owned());
                out.push(make_run(FlowRunKind::Text(text.clone()), &fmt, base_link, base_rev));
            }
            FenceInline::Math { tex, .. } => {
                let mut fmt = base_fmt.clone();
                fmt.italic = Some(true);
                out.push(make_run(FlowRunKind::Text(tex.clone()), &fmt, base_link, base_rev));
            }
            FenceInline::Ruby { base, ruby } => {
                let (size, raise, align) = ibis_doc_model::new_ruby_defaults(
                    base_fmt.size.unwrap_or(1100),
                );
                out.push(make_run(
                    FlowRunKind::Ruby {
                        base: base.clone(),
                        text: ruby.clone(),
                        size,
                        raise,
                        align,
                        font: None,
                    },
                    base_fmt,
                    base_link,
                    base_rev,
                ));
            }
            FenceInline::Ins { children } => {
                let rev = Revision {
                    kind: RevisionKind::Insert,
                    author: "sorane-mark".to_owned(),
                    date: "2026-01-01T00:00:00Z".to_owned(),
                    also: None,
                };
                push_fence_inlines(children, base_fmt, base_link, Some(&rev), out);
            }
            FenceInline::Del { children } => {
                let mut fmt = base_fmt.clone();
                fmt.strike = Some(true);
                let rev = Revision {
                    kind: RevisionKind::Delete,
                    author: "sorane-mark".to_owned(),
                    date: "2026-01-01T00:00:00Z".to_owned(),
                    also: None,
                };
                push_fence_inlines(children, &fmt, base_link, Some(&rev), out);
            }
            FenceInline::Link { href, children } => {
                let link = if let Some(anchor) = href.strip_prefix('#') {
                    Link::Anchor(anchor.to_owned())
                } else {
                    Link::Url(href.clone())
                };
                push_fence_inlines(children, base_fmt, Some(&link), base_rev, out);
            }
            FenceInline::Anchor { children, .. } => {
                push_fence_inlines(children, base_fmt, base_link, base_rev, out);
            }
            FenceInline::LineBreak => {
                out.push(make_run(FlowRunKind::LineBreak, base_fmt, base_link, base_rev));
            }
            _ => {}
        }
    }
}

fn fence_cell_tone_style(tone: sorane_mark_bridge::FenceCellTone) -> (Option<Rgb>, Option<Rgb>) {
    use sorane_mark_bridge::FenceCellTone;
    match tone {
        FenceCellTone::Neutral => (None, None),
        FenceCellTone::Info => (Some(Rgb(0xEFF6FF)), Some(Rgb(0x1D4ED8))),
        FenceCellTone::Success => (Some(Rgb(0xECFDF5)), Some(Rgb(0x047857))),
        FenceCellTone::Warning => (Some(Rgb(0xFFFBEB)), Some(Rgb(0xB45309))),
        FenceCellTone::Danger => (Some(Rgb(0xFEF2F2)), Some(Rgb(0xB91C1C))),
        FenceCellTone::Muted => (Some(Rgb(0xF8FAFC)), Some(Rgb(0x64748B))),
        _ => (None, None),
    }
}

fn build_fence_table_block(
    headers: &[sorane_mark_bridge::FenceTableCell],
    rows: &[Vec<sorane_mark_bridge::FenceTableCell>],
    ctx: &mut ParseContext<'_>,
) -> Block {
    use sorane_mark_bridge::FenceTableAlign;

    let all_rows: Vec<(bool, &[sorane_mark_bridge::FenceTableCell])> = if !headers.is_empty() {
        std::iter::once((true, headers))
            .chain(rows.iter().map(|r| (false, r.as_slice())))
            .collect()
    } else {
        rows.iter().map(|r| (false, r.as_slice())).collect()
    };
    let col_count = all_rows
        .iter()
        .map(|(_, r)| r.iter().map(|c| c.colspan.max(1)).sum::<usize>())
        .max()
        .unwrap_or(1)
        .max(1);

    let usable_w = (ctx.page.size.width - ctx.page.left - ctx.page.right).max(EMU_PER_INCH);
    let col_w = usable_w / col_count as i64;
    let grid_border = Some(FlowBorder {
        style: BorderStyle::Single,
        width: EMU_PER_PT / 2,
        color: Rgb(0xCBD5E1),
        space: 0,
        art: None,
        auto: false,
        theme: None,
    });
    let header_bg = Rgb(0xF1F5F9);
    let mut active_rowspans: Vec<usize> = vec![0; col_count];
    let mut flow_rows = Vec::with_capacity(all_rows.len());

    for (is_hdr_row, cells) in all_rows {
        let mut flow_cells = Vec::new();
        let mut col_idx = 0usize;
        let mut cell_iter = cells.iter();
        while col_idx < col_count {
            if active_rowspans[col_idx] > 0 {
                active_rowspans[col_idx] -= 1;
                let mut cont_p = FlowParagraph {
                    id: ctx.fresh_id(),
                    style: ctx.styles.default_paragraph.clone(),
                    ..FlowParagraph::default()
                };
                cont_p.resolve(&ctx.styles);
                flow_cells.push(FlowCell {
                    id: ctx.fresh_id(),
                    span: 1,
                    merge: VerticalMerge::Continue,
                    blocks: vec![Block::Paragraph(cont_p)],
                    borders: [grid_border; 4],
                    ..FlowCell::default()
                });
                col_idx += 1;
                continue;
            }
            let Some(cell) = cell_iter.next() else {
                let mut empty_p = FlowParagraph {
                    id: ctx.fresh_id(),
                    style: ctx.styles.default_paragraph.clone(),
                    ..FlowParagraph::default()
                };
                empty_p.resolve(&ctx.styles);
                flow_cells.push(FlowCell {
                    id: ctx.fresh_id(),
                    span: 1,
                    blocks: vec![Block::Paragraph(empty_p)],
                    borders: [grid_border; 4],
                    shading: is_hdr_row.then_some(header_bg),
                    ..FlowCell::default()
                });
                col_idx += 1;
                continue;
            };
            let colspan = cell.colspan.max(1).min(col_count - col_idx);
            let rowspan = cell.rowspan.max(1);
            let is_header = is_hdr_row || cell.is_header;
            let (tone_bg, tone_fg) = if is_header {
                (Some(header_bg), None)
            } else {
                fence_cell_tone_style(cell.tone)
            };
            let base_fmt = RunFormat {
                bold: is_header.then_some(true),
                color: tone_fg,
                ..RunFormat::default()
            };
            let mut runs = Vec::new();
            if !cell.inlines.is_empty() {
                push_fence_inlines(&cell.inlines, &base_fmt, None, None, &mut runs);
            } else if !cell.text.is_empty() {
                runs = parse_inlines(&cell.text, ctx, &base_fmt);
            }
            let align = cell.align.map(|a| match a {
                FenceTableAlign::Left => FlowAlign::Left,
                FenceTableAlign::Center => FlowAlign::Center,
                FenceTableAlign::Right => FlowAlign::Right,
            });
            let mut p = FlowParagraph {
                id: ctx.fresh_id(),
                style: ctx.styles.default_paragraph.clone(),
                direct: ParaFormat {
                    align,
                    before: Some(EMU_PER_PT),
                    after: Some(EMU_PER_PT),
                    ..ParaFormat::default()
                },
                runs,
                ..FlowParagraph::default()
            };
            p.resolve(&ctx.styles);
            p.normalize();
            let merge = if rowspan > 1 {
                for slot in &mut active_rowspans[col_idx..col_idx + colspan] {
                    *slot = rowspan - 1;
                }
                VerticalMerge::Start
            } else {
                VerticalMerge::None
            };
            flow_cells.push(FlowCell {
                id: ctx.fresh_id(),
                span: colspan as u32,
                merge,
                blocks: vec![Block::Paragraph(p)],
                borders: [grid_border; 4],
                shading: tone_bg,
                margins: [3 * EMU_PER_PT, 5 * EMU_PER_PT, 3 * EMU_PER_PT, 5 * EMU_PER_PT],
                ..FlowCell::default()
            });
            col_idx += colspan;
        }
        flow_rows.push(FlowRow {
            id: ctx.fresh_id(),
            header: is_hdr_row,
            cant_split: true,
            cells: flow_cells,
            ..FlowRow::default()
        });
    }

    Block::Table(FlowTable {
        id: ctx.fresh_id(),
        borders: [Some(grid_border); 6],
        columns: vec![col_w; col_count],
        rows: flow_rows,
        ..FlowTable::default()
    })
}

fn push_fence_blocks_into(
    items: &[sorane_mark_bridge::FenceBlock],
    fence_info: &str,
    content: &str,
    ctx: &mut ParseContext<'_>,
    blocks: &mut Vec<Block>,
) {
    use sorane_mark_bridge::FenceBlock;
    let bold_fmt = RunFormat {
        bold: Some(true),
        ..RunFormat::default()
    };
    let make_heading = |title: &str, ctx: &mut ParseContext<'_>| -> Block {
        let mut hdr_p = FlowParagraph {
            id: ctx.fresh_id(),
            style: ctx.styles.default_paragraph.clone(),
            direct: ParaFormat {
                before: Some(6 * EMU_PER_PT),
                after: Some(2 * EMU_PER_PT),
                keep_next: Some(true),
                ..ParaFormat::default()
            },
            runs: parse_inlines(title, ctx, &bold_fmt),
            ..FlowParagraph::default()
        };
        hdr_p.resolve(&ctx.styles);
        hdr_p.normalize();
        Block::Paragraph(hdr_p)
    };
    for item in items {
        match item {
            FenceBlock::Heading { text, .. } => {
                blocks.push(make_heading(text, ctx));
            }
            FenceBlock::Table {
                caption,
                headers,
                rows,
            } => {
                if let Some(cap) = caption.as_deref() {
                    blocks.push(make_heading(cap, ctx));
                }
                blocks.push(build_fence_table_block(headers, rows, ctx));
            }
            FenceBlock::Paragraph { inlines, text } => {
                let mut runs = Vec::new();
                if !inlines.is_empty() {
                    push_fence_inlines(inlines, &RunFormat::default(), None, None, &mut runs);
                } else {
                    runs = parse_inlines(text, ctx, &RunFormat::default());
                }
                let mut p = FlowParagraph {
                    id: ctx.fresh_id(),
                    style: ctx.styles.default_paragraph.clone(),
                    direct: ParaFormat {
                        before: Some(2 * EMU_PER_PT),
                        after: Some(2 * EMU_PER_PT),
                        ..ParaFormat::default()
                    },
                    runs,
                    ..FlowParagraph::default()
                };
                p.resolve(&ctx.styles);
                p.normalize();
                blocks.push(Block::Paragraph(p));
            }
            FenceBlock::List { ordered, items: list_items } => {
                for (idx, item_inlines) in list_items.iter().enumerate() {
                    let prefix = if *ordered {
                        format!("{}. ", idx + 1)
                    } else {
                        "• ".to_owned()
                    };
                    let mut runs = vec![FlowRun::new(FlowRunKind::Text(prefix), FlowRunStyle::default())];
                    push_fence_inlines(item_inlines, &RunFormat::default(), None, None, &mut runs);
                    let mut p = FlowParagraph {
                        id: ctx.fresh_id(),
                        style: ctx.styles.default_paragraph.clone(),
                        direct: ParaFormat {
                            left: Some(12 * EMU_PER_PT),
                            before: Some(EMU_PER_PT),
                            after: Some(EMU_PER_PT),
                            ..ParaFormat::default()
                        },
                        runs,
                        ..FlowParagraph::default()
                    };
                    p.resolve(&ctx.styles);
                    p.normalize();
                    blocks.push(Block::Paragraph(p));
                }
            }
            FenceBlock::Callout {
                kind,
                title,
                blocks: inner_blocks,
            } => {
                let accent = match kind.to_ascii_lowercase().as_str() {
                    "warning" | "caution" => Rgb(0xD97706),
                    "danger" | "error" => Rgb(0xDC2626),
                    "tip" | "success" => Rgb(0x059669),
                    _ => Rgb(0x2563EB),
                };
                let start = blocks.len();
                if let Some(t) = title.as_deref() {
                    blocks.push(make_heading(t, ctx));
                }
                push_fence_blocks_into(inner_blocks, fence_info, content, ctx, blocks);
                for b in &mut blocks[start..] {
                    if let Block::Paragraph(p) = b {
                        p.direct.shading = Some(Some(Rgb(0xF8FAFC)));
                        p.direct.borders[3] = Some(Some(FlowBorder {
                            style: BorderStyle::Single,
                            width: 3 * EMU_PER_PT,
                            color: accent,
                            space: 0,
                            art: None,
                            auto: false,
                            theme: None,
                        }));
                        p.direct.left = Some(8 * EMU_PER_PT);
                        p.resolve(&ctx.styles);
                    }
                }
            }
            FenceBlock::Code { language, text } => {
                let lang_info = language.as_deref().unwrap_or("");
                blocks.push(build_styled_code_block(text, lang_info, ctx));
            }
            FenceBlock::Svg {
                svg,
                width,
                height,
                ..
            } => {
                let svg_tag = svg
                    .find("<svg")
                    .map_or(svg.as_str(), |idx| &svg[idx..]);
                let (parsed_w, parsed_h) = parse_svg_dimensions(svg_tag);
                let w = width.unwrap_or(parsed_w);
                let h = height.unwrap_or(parsed_h);
                let source = format!("{}\n{}", fence_info.trim(), content.trim_end_matches('\n'));
                blocks.push(build_diagram_svg_paragraph(
                    svg.as_bytes().to_vec(),
                    w,
                    h,
                    sorane_mark_bridge::MARKER,
                    &source,
                    ctx,
                ));
            }
            FenceBlock::Chart(spec) => {
                if let Some(svg) = spec.fallback_svg.as_deref() {
                    let svg_tag = svg
                        .find("<svg")
                        .map_or(svg, |idx| &svg[idx..]);
                    let (parsed_w, parsed_h) = parse_svg_dimensions(svg_tag);
                    let w = spec.width.unwrap_or(parsed_w);
                    let h = spec.height.unwrap_or(parsed_h);
                    let source =
                        format!("{}\n{}", fence_info.trim(), content.trim_end_matches('\n'));
                    blocks.push(build_diagram_svg_paragraph(
                        svg.as_bytes().to_vec(),
                        w,
                        h,
                        sorane_mark_bridge::MARKER,
                        &source,
                        ctx,
                    ));
                } else {
                    blocks.push(build_styled_code_block(content, fence_info, ctx));
                }
            }
            _ => {}
        }
    }
}

fn apply_chart_fence_options(
    chart: &mut Chart,
    opts: &ChartFenceOptions,
    categories_len: usize,
) {
    let is_combo = chart.groups.len() >= 2;
    let mut flat_idx = 0usize;
    for group in &mut chart.groups {
        let is_pie = matches!(group.kind, ChartType::Pie { .. } | ChartType::Doughnut { .. });
        let is_line = matches!(group.kind, ChartType::Line);
        let default_label_pos = match (group.kind, group.grouping) {
            (ChartType::Pie { .. } | ChartType::Doughnut { .. }, _) => LabelPosition::BestFit,
            (_, Grouping::Stacked | Grouping::PercentStacked) => LabelPosition::Center,
            (ChartType::Line | ChartType::Area, _) => LabelPosition::Above,
            (ChartType::Bar { .. }, _) => LabelPosition::OutsideEnd,
            _ => LabelPosition::Center,
        };
        for series in &mut group.series {
            if is_pie && !opts.palette.is_empty() && flat_idx == 0 {
                series.point_fills = (0..categories_len)
                    .map(|i| {
                        let rgb = opts.palette[i % opts.palette.len()];
                        (i, Fill::Solid(ibis_doc_model::Color::opaque(rgb)))
                    })
                    .collect();
            } else {
                let chosen = opts
                    .series_colors
                    .get(flat_idx)
                    .copied()
                    .flatten()
                    .or_else(|| (!opts.palette.is_empty()).then(|| opts.palette[flat_idx % opts.palette.len()]));
                if let Some(rgb) = chosen {
                    let color = ibis_doc_model::Color::opaque(rgb);
                    series.fill = Fill::Solid(color);
                    series.has_format = true;
                    if is_line {
                        match &mut series.stroke {
                            Some(st) => st.color = color,
                            None => series.stroke = Some(ibis_doc_model::Stroke::solid(color, 28_575)),
                        }
                    }
                }
            }
            if is_line && is_combo {
                let marker_fill = match (&series.stroke, &series.fill) {
                    (Some(st), _) => Fill::Solid(st.color),
                    (_, Fill::Solid(c)) => Fill::Solid(*c),
                    _ => Fill::None,
                };
                series.marker = Some(ibis_doc_model::chart::Marker {
                    source: None,
                    symbol: ibis_doc_model::chart::MarkerSymbol::Circle,
                    size: 6,
                    fill: marker_fill,
                    edge: None,
                });
            }
            if let Some(dl) = &opts.data_labels {
                series.labels = Some(DataLabels {
                    show_value: dl.show_value,
                    show_percent: dl.show_percent && is_pie,
                    show_category: dl.show_category,
                    show_series_name: dl.show_series_name,
                    position: Some(dl.position.unwrap_or(default_label_pos)),
                    ..DataLabels::default()
                });
            }
            flat_idx += 1;
        }
    }

    match opts.legend {
        Some(None) => chart.legend = None,
        Some(Some(side)) => {
            if let Some(legend) = &mut chart.legend {
                legend.side = side;
                legend.source_position = Some(match side {
                    Side::Top => LegendPosition::Top,
                    Side::Bottom => LegendPosition::Bottom,
                    Side::Left => LegendPosition::Left,
                    Side::Right => LegendPosition::Right,
                });
                legend.layout = None;
            }
        }
        None => {}
    }

    let apply_range = |axis: &mut ibis_doc_model::chart::Axis, range: (Option<f64>, Option<f64>)| {
        if let Some(min) = range.0 {
            axis.min = Some(Number(min));
        }
        if let Some(max) = range.1 {
            axis.max = Some(Number(max));
        }
    };
    let mut val_axes = chart.axes.iter_mut().filter(|a| a.kind == AxisKind::Value);
    if let (Some(ax), Some(r)) = (val_axes.next(), opts.y_range) {
        apply_range(ax, r);
    }
    if let (Some(ax), Some(r)) = (val_axes.next(), opts.y2_range) {
        apply_range(ax, r);
    }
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
    fence_opts: Option<&ChartFenceOptions>,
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
            if let Some((bar_cnt, line_cnt)) = fence_opts.and_then(|o| o.combo_counts)
                && chart.groups.len() >= 2
            {
                for (g_idx, want) in [bar_cnt, line_cnt].into_iter().enumerate() {
                    let g = &mut chart.groups[g_idx];
                    if !g.series.is_empty() {
                        while g.series.len() < want {
                            let mut extra = g.series.last().cloned().expect("group series");
                            extra.point_fills.clear();
                            g.series.push(extra);
                        }
                        g.series.truncate(want.max(1));
                    }
                }
            }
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
            if let Some(opts) = fence_opts {
                apply_chart_fence_options(&mut chart, opts, categories.len());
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
        "column" | "clustered-column" | "col" | "縦棒" => NewChartKind::ClusteredColumn,
        "stacked" | "stacked-col" | "stacked-column" | "積み上げ" | "積み上げ縦棒" => {
            NewChartKind::StackedColumn
        }
        "percent-stacked" | "100%-stacked" | "percent-stacked-column" | "100%-stacked-column"
        | "100%積み上げ縦棒" => NewChartKind::PercentStackedColumn,
        "bar" | "clustered-bar" | "hbar" | "横棒" => NewChartKind::ClusteredBar,
        "stacked-bar" | "stacked-hbar" | "積み上げ横棒" => NewChartKind::StackedBar,
        "percent-stacked-bar" | "100%-stacked-bar" | "100%積み上げ横棒" => {
            NewChartKind::PercentStackedBar
        }
        "line" | "折れ線" => NewChartKind::Line,
        "stacked-line" => NewChartKind::StackedLine,
        "percent-stacked-line" | "100%-stacked-line" => NewChartKind::PercentStackedLine,
        "area" | "面" => NewChartKind::Area,
        "stacked-area" => NewChartKind::StackedArea,
        "percent-stacked-area" | "100%-stacked-area" => NewChartKind::PercentStackedArea,
        "pie" | "円" => NewChartKind::Pie,
        "doughnut" | "donut" | "ドーナツ" => NewChartKind::Doughnut,
        "radar" | "レーダー" => NewChartKind::Radar,
        "scatter" | "散布図" => NewChartKind::Scatter,
        "combo" | "combo-column-line" | "bar-line" | "複合" => NewChartKind::ComboColumnLine,
        "combo-secondary" | "combo-2axis" | "combo-dual" | "combo-column-line-secondary"
        | "combo-column-line-secondary-axis" | "2軸複合" | "複合2軸" => {
            NewChartKind::ComboColumnLineSecondaryAxis
        }
        "combo-area-column" => NewChartKind::ComboAreaColumn,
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

