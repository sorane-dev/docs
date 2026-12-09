// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Format-neutral canvas accessibility tree snapshots and AccessKit adapters for
//! `BaseEditor` (DOCX flow paragraphs/tables/images, XLSX grid cells, PPTX slide
//! shapes, and PDF pages/selections).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use gpui_kit::accesskit;
use gpui_kit::{A11ySubtreeBuilder, Role};
use ibis_doc_model::{Shape, ShapeKind, Slide};
use serde::{Deserialize, Serialize};

/// Semantic role kind for an item in [`WorkspaceA11ySnapshot`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum A11yNodeKind {
    Heading { level: u8 },
    Paragraph,
    Table { rows: usize, cols: usize },
    Figure,
    Cell { row: u32, col: u32 },
    Shape,
    PdfPage { number: usize },
}

/// One semantic item exposed on the active editor canvas.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct A11yCanvasNode {
    pub key: String,
    pub kind: A11yNodeKind,
    pub label: String,
    pub value: Option<String>,
    pub description: Option<String>,
    pub selected: bool,
    pub active: bool,
    /// Optional `(anchor_utf8, focus_utf8)` offsets into `value` (or `label` when `value` is `None`).
    pub selection_utf8: Option<(usize, usize)>,
}

/// Complete semantic snapshot of the currently visible/active editor canvas.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WorkspaceA11ySnapshot {
    pub format: String,
    pub container_role: String,
    pub title: String,
    pub live_announcement: Option<String>,
    pub row_count: Option<usize>,
    pub col_count: Option<usize>,
    pub nodes: Vec<A11yCanvasNode>,
}

/// AccessKit role for the canvas container element.
pub fn container_accesskit_role(snapshot: &WorkspaceA11ySnapshot) -> Role {
    match snapshot.container_role.as_str() {
        "grid" => Role::Grid,
        "region" => Role::Region,
        _ => Role::Document,
    }
}

/// Deterministic content hash used to deduplicate web DOM / ARIA-live updates.
pub fn snapshot_hash(snapshot: &WorkspaceA11ySnapshot) -> u64 {
    let mut hasher = DefaultHasher::new();
    snapshot.hash(&mut hasher);
    hasher.finish()
}

fn utf8_byte_offset_to_char_len(text: &str, byte_offset: usize) -> usize {
    let clamped = byte_offset.min(text.len());
    let boundary = (0..=clamped)
        .rev()
        .find(|&idx| text.is_char_boundary(idx))
        .unwrap_or(0);
    text[..boundary].chars().count()
}

/// Populate flat synthetic leaf AccessKit nodes under the focused canvas container.
pub fn populate_accesskit_subtree(
    snapshot: &WorkspaceA11ySnapshot,
    builder: &mut A11ySubtreeBuilder,
) {
    {
        let parent = builder.parent_node();
        if !snapshot.title.is_empty() {
            parent.set_label(snapshot.title.clone());
        }
        if let Some(rc) = snapshot.row_count {
            parent.set_row_count(rc);
        }
        if let Some(cc) = snapshot.col_count {
            parent.set_column_count(cc);
        }
    }

    let mut active_selection: Option<(accesskit::NodeId, usize, usize)> = None;
    let mut active_descendant_id: Option<accesskit::NodeId> = None;

    for item in snapshot.nodes.iter().take(256) {
        let node_id = builder.synthetic_node_id(&item.key);
        let role = match item.kind {
            A11yNodeKind::Heading { .. } => Role::Heading,
            A11yNodeKind::Paragraph => Role::Paragraph,
            A11yNodeKind::Table { .. } => Role::Table,
            A11yNodeKind::Figure => Role::Figure,
            A11yNodeKind::Cell { .. } => Role::Cell,
            A11yNodeKind::Shape => Role::Group,
            A11yNodeKind::PdfPage { .. } => Role::Region,
        };
        let mut ak = accesskit::Node::new(role);
        match item.kind {
            A11yNodeKind::Heading { level } => {
                ak.set_level(usize::from(level.clamp(1, 6)));
            }
            A11yNodeKind::Table { rows, cols } => {
                ak.set_row_count(rows);
                ak.set_column_count(cols);
            }
            A11yNodeKind::Cell { row, col } => {
                ak.set_row_index(row as usize);
                ak.set_column_index(col as usize);
            }
            _ => {}
        }
        if !item.label.is_empty() {
            ak.set_label(item.label.clone());
        }
        if let Some(val) = &item.value {
            ak.set_value(val.clone());
        }
        if let Some(desc) = &item.description {
            ak.set_description(desc.clone());
        }
        if item.selected {
            ak.set_selected(true);
        }

        builder.push_child(node_id, ak);

        if item.active {
            active_descendant_id = Some(node_id);
            if let Some((anchor_b, focus_b)) = item.selection_utf8 {
                let text = item.value.as_deref().unwrap_or(&item.label);
                let run_id = builder.synthetic_node_id(&format!("{}:run", item.key));
                let mut run = accesskit::Node::new(Role::TextRun);
                run.set_value(text.to_owned());
                let lengths: Vec<u8> = text
                    .chars()
                    .map(|ch| u8::try_from(ch.len_utf8()).unwrap_or(1))
                    .collect();
                run.set_character_lengths(lengths);
                if builder.push_child(run_id, run) {
                    let a_idx = utf8_byte_offset_to_char_len(text, anchor_b);
                    let f_idx = utf8_byte_offset_to_char_len(text, focus_b);
                    active_selection = Some((run_id, a_idx, f_idx));
                }
            }
        }
    }

    let parent = builder.parent_node();
    if let Some(desc_id) = active_descendant_id {
        parent.set_active_descendant(desc_id);
    }
    if let Some((run_id, a_idx, f_idx)) = active_selection {
        parent.set_text_selection(accesskit::TextSelection {
            anchor: accesskit::TextPosition {
                node: run_id,
                character_index: a_idx,
            },
            focus: accesskit::TextPosition {
                node: run_id,
                character_index: f_idx,
            },
        });
    }
}

/// Collect plain text from a slide shape's text body.
pub fn shape_plain_text(shape: &Shape) -> String {
    shape
        .text_body()
        .map(|body| body.text().trim().to_owned())
        .unwrap_or_default()
}

/// Resolve user-authored alt text on a slide shape (checking `Slide::shape_alt_texts`,
/// `Picture::alt_text`, and chart/diagram summaries).
pub fn shape_alt_text(slide: &Slide, shape: &Shape) -> Option<String> {
    if let Some(alt) = slide.shape_alt_texts.get(&shape.id) {
        let s = if !alt.description.trim().is_empty() {
            alt.description.trim()
        } else {
            alt.title.trim()
        };
        if !s.is_empty() {
            return Some(s.to_owned());
        }
    }
    if let ShapeKind::Picture(pic) = &shape.kind {
        let s = if !pic.alt_text.description.trim().is_empty() {
            pic.alt_text.description.trim()
        } else {
            pic.alt_text.title.trim()
        };
        if !s.is_empty() {
            return Some(s.to_owned());
        }
    }
    shape.picture_label(&slide.shapes)
}

/// Resolve human-friendly shape name from `Slide::shape_names` or `Picture::name`.
pub fn shape_display_name(slide: &Slide, shape: &Shape) -> String {
    if let Some(name) = slide.shape_names.get(&shape.id)
        && !name.trim().is_empty()
    {
        return name.trim().to_owned();
    }
    if let ShapeKind::Picture(pic) = &shape.kind
        && !pic.name.trim().is_empty()
    {
        return pic.name.trim().to_owned();
    }
    String::new()
}

/// Whether `shape` is marked as decorative (`a1611:decorative`).
pub fn is_shape_decorative(slide: &Slide, shape: &Shape) -> bool {
    slide.decorative_shapes.contains(&shape.id)
        || matches!(&shape.kind, ShapeKind::Picture(pic) if pic.decorative)
}

/// Whether `shape` is a slide title or center-title placeholder.
pub fn is_title_placeholder(slide: &Slide, shape: &Shape) -> bool {
    slide
        .placeholders
        .get(&shape.id)
        .is_some_and(|ph| ph.placeholder.normalized() == "title")
}

/// Compute AccessKit `(Role, accessible_label)` for an interactive slide/sheet/canvas shape.
/// Returns `None` for decorative objects (`a1611:decorative`) so screen readers skip them.
pub fn shape_a11y_role_and_label(slide: &Slide, shape: &Shape) -> Option<(Role, String)> {
    if is_shape_decorative(slide, shape) {
        return None;
    }
    let name = shape_display_name(slide, shape);
    match &shape.kind {
        ShapeKind::Picture(_) => {
            let alt = shape_alt_text(slide, shape)
                .unwrap_or_else(|| if name.is_empty() { "画像".to_owned() } else { name });
            Some((Role::Figure, alt))
        }
        ShapeKind::Table(table) => {
            let summary = format!("表 ({} 行 × {} 列)", table.rows.len(), table.columns.len());
            let label = if name.is_empty() {
                summary
            } else {
                format!("{name}: {summary}")
            };
            Some((Role::Table, label))
        }
        ShapeKind::Chart(_) => {
            let alt = shape_alt_text(slide, shape)
                .unwrap_or_else(|| if name.is_empty() { "グラフ".to_owned() } else { name });
            Some((Role::Figure, alt))
        }
        ShapeKind::Control(ctrl) => {
            let role = match ctrl.kind {
                ibis_doc_model::ControlKind::CheckBox => Role::CheckBox,
                ibis_doc_model::ControlKind::Radio => Role::RadioButton,
                _ => Role::Button,
            };
            let label = if !ctrl.text.trim().is_empty() {
                ctrl.text.trim().to_owned()
            } else if !ctrl.name.trim().is_empty() {
                ctrl.name.trim().to_owned()
            } else if !name.is_empty() {
                name
            } else {
                "コントロール".to_owned()
            };
            Some((role, label))
        }
        _ => {
            let text = shape_plain_text(shape);
            let label = if !text.is_empty() {
                text
            } else if let Some(alt) = shape_alt_text(slide, shape) {
                alt
            } else if !name.is_empty() {
                name
            } else {
                "図形".to_owned()
            };
            let role = if is_title_placeholder(slide, shape) {
                Role::Heading
            } else {
                Role::Group
            };
            Some((role, label))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_snapshot() -> WorkspaceA11ySnapshot {
        WorkspaceA11ySnapshot {
            format: "docx".to_owned(),
            container_role: "document".to_owned(),
            title: "行政文書".to_owned(),
            live_announcement: Some("見出し 1: 概要".to_owned()),
            row_count: None,
            col_count: None,
            nodes: vec![
                A11yCanvasNode {
                    key: "p:1".to_owned(),
                    kind: A11yNodeKind::Heading { level: 1 },
                    label: "概要".to_owned(),
                    value: Some("概要".to_owned()),
                    description: None,
                    selected: false,
                    active: true,
                    selection_utf8: Some((0, "概要".len())),
                },
                A11yCanvasNode {
                    key: "img:1".to_owned(),
                    kind: A11yNodeKind::Figure,
                    label: "システム構成図".to_owned(),
                    value: None,
                    description: None,
                    selected: false,
                    active: false,
                    selection_utf8: None,
                },
            ],
        }
    }

    #[test]
    fn snapshot_hash_is_deterministic_and_tracks_changes() {
        let a = sample_snapshot();
        let mut b = sample_snapshot();
        assert_eq!(snapshot_hash(&a), snapshot_hash(&b));
        b.live_announcement = Some("段落 2".to_owned());
        assert_ne!(snapshot_hash(&a), snapshot_hash(&b));
    }

    #[test]
    fn container_role_maps_grid_region_and_document() {
        let mut snap = sample_snapshot();
        assert_eq!(container_accesskit_role(&snap), Role::Document);
        snap.container_role = "grid".to_owned();
        assert_eq!(container_accesskit_role(&snap), Role::Grid);
        snap.container_role = "region".to_owned();
        assert_eq!(container_accesskit_role(&snap), Role::Region);
    }

    #[test]
    fn snapshot_json_roundtrip_preserves_fields() {
        let snap = sample_snapshot();
        let json = serde_json::to_string(&snap).expect("serialize snapshot");
        let parsed: WorkspaceA11ySnapshot = serde_json::from_str(&json).expect("deserialize snapshot");
        assert_eq!(parsed, snap);
    }
}
