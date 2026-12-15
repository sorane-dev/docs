// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Project the existing Mermaid flowchart layout into Word's editable drawing model.
use ibis_doc_model::{
    AutoShape, Block, Color, EmuRect, Fill, FloatingAnchor, FlowAlign, FlowDocument, FlowParagraph,
    FlowRunKind, Geometry, Glue, Insets, LineDash, LineEnd, PictureLook, Rgb, Shape, ShapeGroup,
    ShapeId, ShapeKind, Stroke, TextAlign, TextBody, TextStyle, VerticalAnchor,
};

use super::{
    EdgeEnd, EdgeRouteKind, EdgeStyle, FLOW_NODE_GAP, FLOW_RANK_GAP, FlowDir, FlowStyle, NodeShape,
    flow_edge_label_size, label_lines, layout_source, node_rect, route_layered_edge,
    segment_hits_rect,
};

fn color(value: Option<&str>, default: u32) -> Option<Color> {
    let Some(value) = value else {
        return Some(Color::opaque(Rgb(default)));
    };
    let hex = value.strip_prefix('#')?;
    let rgb = match hex.len() {
        3 => {
            let rgb = u32::from_str_radix(hex, 16).ok()?;
            ((rgb & 0xf00) << 8 | (rgb & 0xf0) << 4 | rgb & 0xf) * 17
        }
        6 => u32::from_str_radix(hex, 16).ok()?,
        _ => return None,
    };
    Some(Color::opaque(Rgb(rgb)))
}

fn stroke(
    style: &FlowStyle,
    default_color: u32,
    default_width: f32,
    scale: f32,
    dashed: bool,
) -> Option<Stroke> {
    // Word's preset dash styles do not express arbitrary CSS dash arrays.
    if style.dasharray.is_some() {
        return None;
    }
    let width = match style.stroke_width.as_deref() {
        Some(value) => value
            .parse::<f32>()
            .ok()
            .filter(|w| (0.1..=20.0).contains(w))?,
        None => default_width,
    };
    let mut stroke = Stroke::solid(
        color(style.stroke.as_deref(), default_color)?,
        (width * scale).round() as i64,
    );
    if dashed {
        stroke.dashed = true;
        stroke.dash = LineDash::Dash;
    }
    Some(stroke)
}

fn line_end(end: EdgeEnd) -> Option<LineEnd> {
    Some(match end {
        EdgeEnd::None => LineEnd::None,
        EdgeEnd::Arrow => LineEnd::Triangle(Default::default()),
        EdgeEnd::Circle => LineEnd::Oval(Default::default()),
        EdgeEnd::Cross => return None,
    })
}

fn text_body(label: &str, size: f32, width: f32, color: Rgb, scale: f32) -> Option<TextBody> {
    if label.contains('`') {
        return None; // Rich Mermaid labels need a run-preserving conversion.
    }
    let mut body = TextBody::plain(
        &label_lines(label, width, size).join("\n"),
        TextStyle {
            font_size: (size * scale / 127.0).round() as u32,
            color,
            align: TextAlign::Center,
            font: Some("Yu Gothic".into()),
            ..TextStyle::default()
        },
    );
    body.insets = Insets {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    body.anchor = VerticalAnchor::Middle;
    // Word for Mac shrinks the geometry to the text width with wrap="none",
    // even with noAutofit, leaving connected lines at their original positions.
    body.wrap = true;
    Some(body)
}

/// Word's rectangle, round rectangle and diamond presets share four cardinal sites.
fn site(from: (f32, f32), toward: (f32, f32), horizontal: bool) -> u32 {
    if horizontal {
        if from.0 < toward.0 { 3 } else { 1 }
    } else if from.1 < toward.1 {
        2
    } else {
        0
    }
}

fn at_site(center: (f32, f32), size: (f32, f32), site: u32) -> (f32, f32) {
    let (x, y) = center;
    let (w, h) = (size.0 / 2.0, size.1 / 2.0);
    match site {
        0 => (x, y - h),
        1 => (x - w, y),
        2 => (x, y + h),
        _ => (x + w, y),
    }
}

fn native_flowchart(
    source: &str,
    first_id: u64,
    width: i64,
    height: i64,
    left: i64,
) -> Option<(Vec<Shape>, ShapeGroup)> {
    let lines = source
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("%%"));
    let header = lines.clone().next()?.split_whitespace().next()?;
    if !matches!(header, "flowchart" | "graph")
        || source.len() > 16_384
        || lines
            .clone()
            .any(|line| line.starts_with("click ") || line.contains("@{") || line.contains(" fa:"))
    {
        return None;
    }

    let chart = layout_source(source, FLOW_NODE_GAP, FLOW_RANK_GAP)?;
    if !chart.subgraphs.is_empty() || chart.nodes.len() > 80 || chart.edges.len() > 160 {
        return None;
    }
    let scale = (width as f32 / chart.total_w as f32).min(height as f32 / chart.total_h as f32);
    // Preserve the preview for charts whose smallest native labels would be hard to read.
    if 11.0 * scale / 12_700.0 < 7.0 {
        return None;
    }
    let px = |value: f32| (value * scale).round() as i64;
    u32::try_from(
        first_id.checked_add(1 + chart.nodes.len() as u64 + 2 * chart.edges.len() as u64)?,
    )
    .ok()?;
    let mut next_id = first_id + 1;
    let mut alloc = || {
        let id = ShapeId(next_id);
        next_id += 1;
        id
    };
    let place = |id, x: f32, y: f32, w: f32, h: f32, kind| {
        let mut shape = Shape::new(
            id,
            EmuRect::new(left + px(x), px(y), px(w).max(1), px(h).max(1)),
            kind,
        );
        shape.floating = Some(FloatingAnchor {
            offset_x: shape.frame.x,
            offset_y: shape.frame.y,
            relative_h: "column".into(),
            relative_v: "paragraph".into(),
            wrap: "topAndBottom".into(),
            layout_in_cell: true,
            ..Default::default()
        });
        shape
    };

    let nodes = chart
        .nodes
        .iter()
        .enumerate()
        .map(|(idx, node)| {
            let (geometry, default_fill, default_stroke, label_ratio) = match node.shape {
                NodeShape::Rect => (Geometry::Rect, 0xeff6ff, 0x2563eb, None),
                NodeShape::Round => (
                    Geometry::RoundRect { radius: 16_667 },
                    0xeff6ff,
                    0x2563eb,
                    None,
                ),
                NodeShape::Stadium => (
                    Geometry::RoundRect { radius: 50_000 },
                    0xf0fdf4,
                    0x16a34a,
                    None,
                ),
                NodeShape::Diamond => (
                    crate::geometry::preset("diamond")?,
                    0xfefce8,
                    0xca8a04,
                    Some(0.62),
                ),
                _ => return None,
            };
            let style = &chart.node_style[idx];
            let (x, y) = chart.centers[idx];
            let (w, h) = chart.node_sizes[idx];
            let fill = Fill::Solid(color(style.fill.as_deref(), default_fill)?);
            let mut node_shape = AutoShape::new(
                geometry,
                fill,
                Some(stroke(style, default_stroke, 1.4, scale, false)?),
            );
            node_shape.text = Some(text_body(
                &node.label,
                13.0,
                label_ratio
                    .map_or(w - 16.0, |ratio| w * ratio)
                    .clamp(24.0, 168.0),
                color(style.color.as_deref(), 0x0f172a)?.rgb,
                scale,
            )?);
            Some(place(
                alloc(),
                x - w / 2.0,
                y - h / 2.0,
                w,
                h,
                ShapeKind::Auto(node_shape),
            ))
        })
        .collect::<Option<Vec<_>>>()?;

    // The background fixes the group's original bounds, including whitespace.
    let background = AutoShape::new(Geometry::Rect, Fill::Solid(Color::WHITE), None);
    let mut shapes = vec![place(
        alloc(),
        0.0,
        0.0,
        chart.total_w as f32,
        chart.total_h as f32,
        ShapeKind::Auto(background),
    )];
    let mut labels = Vec::new();
    let mut edge_pairs = std::collections::HashSet::new();
    let obstacles: Vec<_> = chart
        .centers
        .iter()
        .zip(&chart.node_sizes)
        .map(|(&(x, y), &(w, h))| node_rect(x, y, w, h))
        .collect();
    let horizontal = matches!(chart.dir, FlowDir::Lr | FlowDir::Rl);
    for (idx, edge) in chart.edges.iter().enumerate() {
        if edge.style == EdgeStyle::Invisible {
            continue;
        }
        if edge.from == edge.to
            || !edge_pairs.insert((edge.from.min(edge.to), edge.from.max(edge.to)))
        {
            return None;
        }
        let route = route_layered_edge(
            edge.from,
            edge.to,
            &chart.centers,
            &chart.node_sizes,
            horizontal,
            !edge.straight,
            (chart.total_w as f32, chart.total_h as f32),
        );
        if matches!(route.kind, EdgeRouteKind::Path { detour: true, .. }) {
            return None;
        }
        let from = chart.centers[edge.from];
        let to = chart.centers[edge.to];
        let start = site(from, to, horizontal);
        let end = site(to, from, horizontal);
        let a = at_site(from, chart.node_sizes[edge.from], start);
        let b = at_site(to, chart.node_sizes[edge.to], end);
        let crosses_node = obstacles.iter().enumerate().any(|(idx, rect)| {
            idx != edge.from && idx != edge.to && segment_hits_rect(a.0, a.1, b.0, b.1, rect)
        });
        if crosses_node || start == end {
            return None;
        }
        let mut ink = stroke(
            &chart.edge_style[idx],
            0x475569,
            if edge.style == EdgeStyle::Thick {
                2.6
            } else {
                1.4
            },
            scale,
            edge.style == EdgeStyle::Dashed,
        )?;
        ink.head = line_end(edge.start)?;
        ink.tail = line_end(edge.end)?;
        let mut connector = place(
            alloc(),
            a.0.min(b.0),
            a.1.min(b.1),
            (b.0 - a.0).abs(),
            (b.1 - a.1).abs(),
            ShapeKind::Line(ink),
        );
        connector.flip_h = a.0 > b.0;
        connector.flip_v = a.1 > b.1;
        connector.floating.as_mut()?.glue = Glue {
            start: Some((nodes[edge.from].id.0, start)),
            end: Some((nodes[edge.to].id.0, end)),
        };
        shapes.push(connector);
        if let Some(label) = &edge.label {
            let (w, h) = flow_edge_label_size(label);
            let (x, y) = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
            let body = text_body(label, 11.0, 140.0, Rgb(0x334155), scale)?;
            labels.push(place(
                alloc(),
                x - w / 2.0,
                y - h / 2.0,
                w,
                h,
                ShapeKind::Auto(AutoShape::text_box(Fill::Solid(Color::WHITE), body)),
            ));
        }
    }
    shapes.extend(labels);
    shapes.extend(nodes);
    let ids: Vec<_> = shapes.iter().map(|shape| shape.id).collect();
    let mut group = ShapeGroup::from_shape_ids(first_id.to_string(), "Mermaid", &ids);
    group.mermaid_source = Some(source.to_owned());
    Some((shapes, group))
}

/// Replace a standalone, untransformed Mermaid picture while retaining its paragraph formatting.
pub fn editable_mermaid_paragraph(
    paragraph: &FlowParagraph,
    first_id: u64,
    page_width: i64,
) -> Option<(FlowParagraph, ShapeGroup)> {
    let [run] = paragraph.runs.as_slice() else {
        return None;
    };
    let FlowRunKind::Picture { look, size, .. } = &run.kind else {
        return None;
    };
    let mut plain = PictureLook {
        alt_text: look.alt_text.clone(),
        name: look.name.clone(),
        ..Default::default()
    };
    if look.geometry == Some(Geometry::Rect) {
        plain.geometry = Some(Geometry::Rect);
    }
    if look.alt_text.title != "__mermaid__"
        || *look != plain
        || paragraph.list.is_some()
        || run.revision.is_some()
        || run.link.is_some()
    {
        return None;
    }
    let free_width = (page_width - paragraph.left - paragraph.right - size.width).max(0);
    let left = paragraph.left
        + match paragraph.align {
            FlowAlign::Center => free_width / 2,
            FlowAlign::Right => free_width,
            _ => paragraph.first_line,
        };
    let (shapes, group) = native_flowchart(
        &look.alt_text.description,
        first_id,
        size.width,
        size.height,
        left,
    )?;
    let mut replacement = paragraph.clone();
    replacement.runs = shapes
        .into_iter()
        .map(|shape| {
            let mut run = run.clone();
            run.kind = FlowRunKind::Shape(Box::new(shape));
            run
        })
        .collect();
    Some((replacement, group))
}

/// Convert supported top-level diagrams on a copy of the document for Word export.
pub fn convert_mermaid_for_word(doc: &mut FlowDocument) {
    let mut next_id = doc.new_shape_id();
    let page_width = doc.new_table_width();
    for block in &mut doc.body {
        if let Block::Paragraph(paragraph) = block
            && let Some((new, group)) = editable_mermaid_paragraph(paragraph, next_id, page_width)
        {
            next_id += group.children.len() as u64 + 1;
            *paragraph = new;
            doc.shape_groups.push(group);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "flowchart TD\n  A[受付] --> B{確認}\n  B -. 要確認 .-> C[決裁]\n  style A fill:#fff1d1,stroke:#651db7\n  linkStyle 1 stroke:#dd3344,stroke-width:3px";

    #[test]
    fn word_flowchart_preserves_labels_connections_styles_and_source() {
        let markdown = format!(
            "# 審査\n\n```mermaid\n{SOURCE}\n```\n\n本文\n\n```mermaid\nsequenceDiagram\n  A->>B: 申請\n```\n"
        );
        let svg_docx = crate::markdown::import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap();
        let mut svg_with_source = crate::open(svg_docx).unwrap().presentation;
        let svg_document = std::sync::Arc::make_mut(svg_with_source.flow.as_mut().unwrap());
        convert_mermaid_for_word(svg_document);
        assert_eq!(
            svg_document.shape_groups.len(),
            1,
            "existing DOCX pictures can also be converted"
        );

        let mut opened = crate::markdown::open_markdown(markdown.into_bytes()).unwrap();
        let document = std::sync::Arc::make_mut(opened.presentation.flow.as_mut().unwrap());
        convert_mermaid_for_word(document);
        assert_eq!(document.shape_groups.len(), 1);
        assert!(
            document
                .body
                .iter()
                .any(|block| matches!(block, Block::Paragraph(p)
            if p.runs.iter().any(|run| matches!(&run.kind, FlowRunKind::Picture { look, .. }
                if look.alt_text.description.starts_with("sequenceDiagram")))))
        );
        let exported = opened
            .source
            .save(&opened.presentation, Default::default())
            .unwrap();
        if let Some(path) = std::env::var_os("MERMAID_EDITABLE_WORD_SAMPLE") {
            std::fs::write(path, &exported).unwrap();
        }
        let package = ibis_ooxml::Package::open(exported.clone()).unwrap();
        let body = package.read("word/document.xml").expect("document XML");
        let xml = roxmltree::Document::parse(std::str::from_utf8(&body).unwrap()).unwrap();
        let group = xml
            .descendants()
            .find(|node| node.has_tag_name("wgp"))
            .unwrap();
        assert!(group.descendants().any(|node| node.has_tag_name("rFonts")
            && node.attribute((
                "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
                "eastAsia"
            )) == Some("Yu Gothic")));
        let ids: Vec<_> = group
            .descendants()
            .filter(|node| node.has_tag_name("cNvPr"))
            .filter_map(|node| node.attribute("id"))
            .collect();
        for tag in ["stCxn", "endCxn"] {
            let ends: Vec<_> = group
                .descendants()
                .filter(|node| node.has_tag_name(tag))
                .collect();
            assert_eq!(ends.len(), 2);
            assert!(
                ends.iter()
                    .all(|end| ids.contains(&end.attribute("id").unwrap()))
            );
        }
        assert!(
            group
                .descendants()
                .any(|node| node.has_tag_name("prstDash") && node.attribute("val") == Some("dash"))
        );
        for ink in ["651DB7", "DD3344"] {
            assert!(group.descendants().any(|node| {
                node.has_tag_name("srgbClr")
                    && node
                        .attribute("val")
                        .is_some_and(|value| value.eq_ignore_ascii_case(ink))
            }));
        }
        let reopened = crate::open(exported).unwrap();
        let doc = reopened.presentation.flow.unwrap();
        assert_eq!(
            doc.shape_groups[0]
                .mermaid_source
                .as_deref()
                .map(str::trim_end),
            Some(SOURCE)
        );
        let shapes: Vec<_> = doc
            .body
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph(p) => Some(p),
                _ => None,
            })
            .flat_map(|p| &p.runs)
            .filter_map(|r| match &r.kind {
                FlowRunKind::Shape(shape) => Some(shape),
                _ => None,
            })
            .collect();
        assert!(
            shapes
                .iter()
                .any(|shape| shape.text_body().is_some_and(|body| body.text() == "受付"))
        );
        let shape_ids: Vec<_> = shapes.iter().map(|shape| shape.id.0).collect();
        assert_eq!(
            shapes
                .iter()
                .filter(|shape| {
                    shape.floating.as_ref().is_some_and(|floating| {
                        [floating.glue.start, floating.glue.end]
                            .into_iter()
                            .all(|end| end.is_some_and(|(id, _)| shape_ids.contains(&id)))
                    })
                })
                .count(),
            2
        );
    }

    #[test]
    fn diagrams_with_untranslated_properties_keep_their_svg() {
        for source in [
            "---\nconfig:\n  theme: dark\n---\nflowchart LR\n  A --> B",
            "flowchart TD\n  subgraph X\n  A --> B\n  end",
            "flowchart TD\n  A --x B",
            "flowchart TD\n  A --> B\n  linkStyle 0 stroke-dasharray:4 2",
        ] {
            assert!(
                native_flowchart(source, 1, 4_000_000, 2_000_000, 0).is_none(),
                "{source}"
            );
        }
    }
}
