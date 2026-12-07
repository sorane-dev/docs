// SPDX-License-Identifier: AGPL-3.0-only

//! Tighten generated diagram interchange without changing the authored graph.

use std::collections::HashMap;

use bpmnkit_bpmn::{BpmnBounds, BpmnDiPlane, BpmnProcessContents, BpmnWaypoint};

use super::{HORIZONTAL_LANE_HEADER_WIDTH, LABEL_FONT_SIZE, LABEL_LINE_HEIGHT};

const MAX_COLUMN_GAP: f64 = 24.0;
const MAX_ROW_GAP: f64 = 28.0;
const LABEL_GAPS: [f64; 4] = [8.0, 16.0, 24.0, 32.0];

pub(super) fn refine(
    plane: &mut BpmnDiPlane,
    process: &BpmnProcessContents,
    is_lane: impl Fn(&str) -> bool,
) {
    let names: HashMap<_, _> = process
        .sequence_flows
        .iter()
        .filter_map(|flow| Some((flow.id.as_str(), flow.name.as_deref()?.trim())))
        .filter(|(_, name)| !name.is_empty())
        .collect();
    // Squeezing empty rows or columns preserves orthogonal paths. Keep routes
    // with diagonal segments in the coordinates supplied by the layout engine.
    if plane
        .edges
        .iter()
        .flat_map(|edge| edge.waypoints.windows(2))
        .all(|segment| segment[0].x == segment[1].x || segment[0].y == segment[1].y)
    {
        let mut compact = plane.clone();
        compact_plane(&mut compact, &is_lane);
        if position_flow_labels(&mut compact, &names, &is_lane) {
            *plane = compact;
            return;
        }
    }
    position_flow_labels(plane, &names, &is_lane);
}

fn compact_plane(plane: &mut BpmnDiPlane, is_lane: &impl Fn(&str) -> bool) {
    let mut columns = Vec::new();
    let mut rows = Vec::new();
    for shape in &plane.shapes {
        let b = &shape.bounds;
        if is_lane(&shape.bpmn_element) {
            columns.push((b.x, b.x + HORIZONTAL_LANE_HEADER_WIDTH.min(b.width)));
            columns.push((b.x + b.width, b.x + b.width));
            for y in [b.y, b.y + b.height] {
                rows.push((y, y));
            }
        } else {
            columns.push((b.x, b.x + b.width));
            rows.push((b.y, b.y + b.height));
            if let Some(b) = shape.label.as_ref().and_then(|label| label.bounds.as_ref()) {
                columns.push((b.x, b.x + b.width));
                rows.push((b.y, b.y + b.height));
            }
        }
    }
    for point in plane.edges.iter().flat_map(|edge| &edge.waypoints) {
        columns.push((point.x, point.x));
        rows.push((point.y, point.y));
    }
    let columns = compressed_gaps(columns, MAX_COLUMN_GAP);
    let rows = compressed_gaps(rows, MAX_ROW_GAP);
    let map = |b: &mut BpmnBounds| {
        let right = compressed_coordinate(b.x + b.width, &columns);
        let bottom = compressed_coordinate(b.y + b.height, &rows);
        b.x = compressed_coordinate(b.x, &columns);
        b.y = compressed_coordinate(b.y, &rows);
        b.width = right - b.x;
        b.height = bottom - b.y;
    };
    for shape in &mut plane.shapes {
        map(&mut shape.bounds);
        if let Some(b) = shape.label.as_mut().and_then(|label| label.bounds.as_mut()) {
            map(b);
        }
    }
    for edge in &mut plane.edges {
        for point in &mut edge.waypoints {
            point.x = compressed_coordinate(point.x, &columns);
            point.y = compressed_coordinate(point.y, &rows);
        }
        if let Some(b) = edge.label.as_mut().and_then(|label| label.bounds.as_mut()) {
            map(b);
        }
    }
}

fn compressed_gaps(mut occupied: Vec<(f64, f64)>, limit: f64) -> Vec<(f64, f64, f64)> {
    occupied.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut right = f64::NEG_INFINITY;
    let mut gaps = Vec::new();
    for (start, end) in occupied {
        if right.is_finite() && start - right > limit {
            gaps.push((right, start, start - right - limit));
        }
        right = right.max(end);
    }
    gaps
}

fn compressed_coordinate(value: f64, gaps: &[(f64, f64, f64)]) -> f64 {
    value
        - gaps
            .iter()
            .take_while(|(start, _, _)| *start < value)
            .map(|&(start, end, removed)| ((value - start) / (end - start)).min(1.0) * removed)
            .sum::<f64>()
}

fn position_flow_labels(
    plane: &mut BpmnDiPlane,
    names: &HashMap<&str, &str>,
    is_lane: &impl Fn(&str) -> bool,
) -> bool {
    let mut obstacles = Vec::new();
    for shape in &plane.shapes {
        let mut bounds = shape.bounds.clone();
        if is_lane(&shape.bpmn_element) {
            bounds.width = HORIZONTAL_LANE_HEADER_WIDTH.min(bounds.width);
        }
        obstacles.push(bounds);
        if let Some(b) = shape.label.as_ref().and_then(|label| label.bounds.as_ref()) {
            obstacles.push(b.clone());
        }
    }
    for segment in plane
        .edges
        .iter()
        .flat_map(|edge| edge.waypoints.windows(2))
    {
        let [a, b] = [&segment[0], &segment[1]];
        obstacles.push(BpmnBounds {
            x: a.x.min(b.x) - 2.0,
            y: a.y.min(b.y) - 2.0,
            width: (a.x - b.x).abs() + 4.0,
            height: (a.y - b.y).abs() + 4.0,
        });
    }
    let mut all_placed = true;
    for edge in &mut plane.edges {
        let Some(name) = names.get(edge.bpmn_element.as_str()) else {
            continue;
        };
        let (width, height) = label_size(name);
        let mut candidates = edge
            .waypoints
            .windows(2)
            .flat_map(|pair| label_positions(&pair[0], &pair[1], width, height));
        if let Some(b) = candidates.find(|b| !obstacles.iter().any(|o| overlaps(b, o))) {
            edge.label.get_or_insert_default().bounds = Some(b.clone());
            obstacles.push(b);
        } else {
            all_placed = false;
            if let Some(b) = edge.label.as_ref().and_then(|label| label.bounds.as_ref()) {
                obstacles.push(b.clone());
            }
        }
    }
    all_placed
}

fn label_size(name: &str) -> (f64, f64) {
    let widest = name
        .lines()
        .map(|line| {
            line.chars()
                .map(|ch| if ch.is_ascii() { 0.65 } else { 1.0 })
                .sum::<f64>()
        })
        .fold(0.0, f64::max);
    (
        widest * LABEL_FONT_SIZE + 4.0,
        name.lines().count() as f64 * LABEL_LINE_HEIGHT,
    )
}

fn label_positions(
    a: &BpmnWaypoint,
    b: &BpmnWaypoint,
    width: f64,
    height: f64,
) -> impl Iterator<Item = BpmnBounds> {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    LABEL_GAPS.into_iter().flat_map(move |gap| {
        [0.5, 0.25, 0.75].into_iter().flat_map(move |fraction| {
            let x = a.x + dx * fraction;
            let y = a.y + dy * fraction;
            let sides = if dx.abs() >= dy.abs() {
                [
                    (x - width / 2.0, y - gap - height),
                    (x - width / 2.0, y + gap),
                ]
            } else {
                [
                    (x + gap, y - height / 2.0),
                    (x - gap - width, y - height / 2.0),
                ]
            };
            sides.into_iter().map(move |(x, y)| BpmnBounds {
                x,
                y,
                width,
                height,
            })
        })
    })
}

fn overlaps(a: &BpmnBounds, b: &BpmnBounds) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}
