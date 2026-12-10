// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Pure radial 1-hop Local Graph layout for the Right Dock (`RightPanelKind::Graph`).

use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::TAU;

const MAX_NEIGHBORS: usize = 16;
const MAX_HOP2_NEIGHBORS: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkDirection {
    Incoming,
    Outgoing,
    Bidirectional,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphNode {
    pub path: String,
    pub label: String,
    pub x: f32,
    pub y: f32,
    pub is_center: bool,
    pub hop: u8,
    pub direction: Option<LinkDirection>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphEdge {
    pub from_x: f32,
    pub from_y: f32,
    pub to_x: f32,
    pub to_y: f32,
    pub direction: LinkDirection,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalGraphLayout {
    pub width: f32,
    pub height: f32,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub truncated: usize,
}

fn short_note_label(path: &str) -> String {
    let base = path.rsplit('/').next().unwrap_or(path);
    base.strip_suffix(".md")
        .or_else(|| base.strip_suffix(".markdown"))
        .unwrap_or(base)
        .to_owned()
}

/// Compute deterministic radial coordinates for the active note (`center_path`) and its
/// 1-hop incoming and outgoing Vault neighbors inside a `width x height` box.
pub fn compute_local_graph_layout(
    center_path: &str,
    incoming: &[String],
    outgoing: &[String],
    width: f32,
    height: f32,
) -> LocalGraphLayout {
    compute_multi_hop_graph_layout(center_path, incoming, outgoing, &[], width, height, 1)
}

/// Compute deterministic 1-hop or 2-hop concentric radial coordinates.
/// `hop2_links` contains `(hop1_neighbor_path, hop2_target_path, direction)` triples.
pub fn compute_multi_hop_graph_layout(
    center_path: &str,
    incoming: &[String],
    outgoing: &[String],
    hop2_links: &[(String, String, LinkDirection)],
    width: f32,
    height: f32,
    max_hops: u8,
) -> LocalGraphLayout {
    let w = width.max(180.0);
    let h = height.max(220.0);
    let cx = w * 0.5;
    let cy = h * 0.5;

    let incoming_set: BTreeSet<&str> = incoming
        .iter()
        .map(String::as_str)
        .filter(|p| *p != center_path)
        .collect();
    let outgoing_set: BTreeSet<&str> = outgoing
        .iter()
        .map(String::as_str)
        .filter(|p| *p != center_path)
        .collect();

    let mut merged: BTreeMap<&str, LinkDirection> = BTreeMap::new();
    for &p in &incoming_set {
        merged.insert(p, LinkDirection::Incoming);
    }
    for &p in &outgoing_set {
        merged
            .entry(p)
            .and_modify(|d| *d = LinkDirection::Bidirectional)
            .or_insert(LinkDirection::Outgoing);
    }

    let total_hop1 = merged.len();
    let shown: Vec<(&str, LinkDirection)> = merged.into_iter().take(MAX_NEIGHBORS).collect();
    let mut truncated = total_hop1.saturating_sub(shown.len());

    let mut nodes = Vec::with_capacity(shown.len() + 1);
    let mut edges = Vec::with_capacity(shown.len());

    nodes.push(GraphNode {
        path: center_path.to_owned(),
        label: short_note_label(center_path),
        x: cx,
        y: cy,
        is_center: true,
        hop: 0,
        direction: None,
    });

    let outer_rx = (w * 0.5 - 48.0).max(40.0);
    let outer_ry = (h * 0.5 - 32.0).max(52.0);
    let use_two_rings = max_hops >= 2 && !hop2_links.is_empty();
    let rx = if use_two_rings { outer_rx * 0.55 } else { outer_rx };
    let ry = if use_two_rings { outer_ry * 0.55 } else { outer_ry };
    let count = shown.len();

    let mut hop1_coords: BTreeMap<&str, (f32, f32)> = BTreeMap::new();
    for (idx, (path, direction)) in shown.into_iter().enumerate() {
        let angle = -std::f32::consts::FRAC_PI_2 + (idx as f32 / count.max(1) as f32) * TAU;
        let nx = cx + rx * angle.cos();
        let ny = cy + ry * angle.sin();
        hop1_coords.insert(path, (nx, ny));
        edges.push(GraphEdge {
            from_x: cx,
            from_y: cy,
            to_x: nx,
            to_y: ny,
            direction,
        });
        nodes.push(GraphNode {
            path: path.to_owned(),
            label: short_note_label(path),
            x: nx,
            y: ny,
            is_center: false,
            hop: 1,
            direction: Some(direction),
        });
    }

    if use_two_rings {
        let mut hop2_map: BTreeMap<&str, (&str, LinkDirection)> = BTreeMap::new();
        for (parent, target, dir) in hop2_links {
            let p = parent.as_str();
            let t = target.as_str();
            if t == center_path || hop1_coords.contains_key(t) || !hop1_coords.contains_key(p) {
                continue;
            }
            hop2_map.entry(t).or_insert((p, *dir));
        }
        let total_hop2 = hop2_map.len();
        let shown_hop2: Vec<(&str, &str, LinkDirection)> = hop2_map
            .into_iter()
            .take(MAX_HOP2_NEIGHBORS)
            .map(|(t, (p, d))| (t, p, d))
            .collect();
        truncated += total_hop2.saturating_sub(shown_hop2.len());
        let h2_count = shown_hop2.len();
        for (idx, (target, parent, dir)) in shown_hop2.into_iter().enumerate() {
            let angle =
                -std::f32::consts::FRAC_PI_2 + (idx as f32 / h2_count.max(1) as f32) * TAU + 0.15;
            let nx = cx + outer_rx * angle.cos();
            let ny = cy + outer_ry * angle.sin();
            if let Some(&(px, py)) = hop1_coords.get(parent) {
                edges.push(GraphEdge {
                    from_x: px,
                    from_y: py,
                    to_x: nx,
                    to_y: ny,
                    direction: dir,
                });
            }
            nodes.push(GraphNode {
                path: target.to_owned(),
                label: short_note_label(target),
                x: nx,
                y: ny,
                is_center: false,
                hop: 2,
                direction: Some(dir),
            });
        }
    }

    LocalGraphLayout {
        width: w,
        height: h,
        nodes,
        edges,
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radial_graph_merges_bidirectional_neighbors_and_excludes_self() {
        let incoming = vec![
            "index.md".into(),
            "both.md".into(),
            "center.md".into(),
        ];
        let outgoing = vec![
            "both.md".into(),
            "docs/child.md".into(),
            "center.md".into(),
        ];
        let layout = compute_local_graph_layout("center.md", &incoming, &outgoing, 260.0, 280.0);

        assert_eq!(layout.nodes.len(), 4);
        assert_eq!(layout.edges.len(), 3);
        assert_eq!(layout.truncated, 0);
        assert!(layout.nodes[0].is_center);
        assert_eq!(layout.nodes[0].label, "center");

        let by_path: BTreeMap<&str, &GraphNode> = layout
            .nodes
            .iter()
            .skip(1)
            .map(|n| (n.path.as_str(), n))
            .collect();
        assert_eq!(by_path["both.md"].direction, Some(LinkDirection::Bidirectional));
        assert_eq!(by_path["index.md"].direction, Some(LinkDirection::Incoming));
        assert_eq!(by_path["docs/child.md"].direction, Some(LinkDirection::Outgoing));
        assert_eq!(by_path["docs/child.md"].label, "child");
    }

    #[test]
    fn multi_hop_graph_places_hop2_nodes_on_outer_ring() {
        let incoming = vec!["hop1.md".into()];
        let outgoing = Vec::new();
        let hop2 = vec![
            ("hop1.md".into(), "hop2.md".into(), LinkDirection::Outgoing),
            ("hop1.md".into(), "center.md".into(), LinkDirection::Incoming),
        ];
        let layout = compute_multi_hop_graph_layout(
            "center.md",
            &incoming,
            &outgoing,
            &hop2,
            520.0,
            420.0,
            2,
        );
        assert_eq!(layout.nodes.len(), 3);
        assert_eq!(layout.edges.len(), 2);
        assert_eq!(layout.nodes[1].hop, 1);
        assert_eq!(layout.nodes[2].hop, 2);
        assert_eq!(layout.nodes[2].path, "hop2.md");
    }
}
