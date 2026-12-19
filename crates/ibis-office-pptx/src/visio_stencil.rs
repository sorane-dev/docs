// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Visio draft stencil palette (left pane), empty-canvas guide overlay,
//! and cardinal connection-point highlights.
//!
//! Keeps placement and starter templates within the subset supported by
//! `ibis_office_shell::visio::from_presentation` (single page, `rect` /
//! `roundRect` / `diamond` / `parallelogram` / `ellipse` with opaque solid
//! fills, and straight connectors glued to cardinal sites at both ends).

use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ibis_doc_model::{
    Color, Command, EmuPoint, EmuRect, Fill, Glue, ResizeHandle, Rgb, Shape, ShapeId, ShapeKind, Stroke,
};

use crate::ext::*;
use crate::shell::editor::BaseEditor;
use crate::shell::i18n::text;
use crate::shell::icons::Material;
use crate::shell::palette::rgb;
use crate::shell::shape_items::{ArrowKind, LineKind, new_line, new_shape};
use crate::shell::shape_state::{Drag, Tool};

/// Snap radius (in EMU, ~5 mm) for cardinal Visio connection sites.
pub(crate) const VISIO_SNAP_RADIUS: i64 = 180_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StencilSide {
    Top,
    Left,
    Bottom,
    Right,
}

#[derive(Clone, Copy, Debug)]
struct StencilItem {
    id: &'static str,
    preset: &'static str,
    label_key: &'static str,
    default_text_key: &'static str,
    icon: &'static str,
    color: u32,
    width: i64,
    height: i64,
}

/// VSDX-compatible flowchart & basic stencils shown in the left pane.
const STENCILS: &[StencilItem] = &[
    StencilItem {
        id: "visio-stencil-process",
        preset: "rect",
        label_key: "vsdx.stencil.process",
        default_text_key: "vsdx.stencil.default.process",
        icon: "rectangle",
        color: 0x4472c4,
        width: 1_800_000,
        height: 900_000,
    },
    StencilItem {
        id: "visio-stencil-decision",
        preset: "diamond",
        label_key: "vsdx.stencil.decision",
        default_text_key: "vsdx.stencil.default.decision",
        icon: "diamond",
        color: 0xed7d31,
        width: 1_800_000,
        height: 1_100_000,
    },
    StencilItem {
        id: "visio-stencil-terminator",
        preset: "ellipse",
        label_key: "vsdx.stencil.terminator",
        default_text_key: "vsdx.stencil.default.start",
        icon: "circle",
        color: 0x70ad47,
        width: 1_650_000,
        height: 820_000,
    },
    StencilItem {
        id: "visio-stencil-rounded",
        preset: "roundRect",
        label_key: "vsdx.stencil.rounded",
        default_text_key: "vsdx.stencil.default.rounded",
        icon: "rounded_corner",
        color: 0x2e8b8b,
        width: 1_800_000,
        height: 900_000,
    },
    StencilItem {
        id: "visio-stencil-data",
        preset: "parallelogram",
        label_key: "vsdx.stencil.data",
        default_text_key: "vsdx.stencil.default.data",
        icon: "input",
        color: 0x7030a0,
        width: 1_850_000,
        height: 900_000,
    },
    StencilItem {
        id: "visio-stencil-box",
        preset: "rect",
        label_key: "vsdx.stencil.box",
        default_text_key: "vsdx.stencil.default.box",
        icon: "crop_square",
        color: 0x5b9bd5,
        width: 1_800_000,
        height: 900_000,
    },
];

/// Cloud provider & network boundary stencils for architecture diagrams.
const CLOUD_STENCILS: &[StencilItem] = &[
    StencilItem {
        id: "visio-stencil-cloud-aws",
        preset: "roundRect",
        label_key: "vsdx.stencil.cloud-aws",
        default_text_key: "vsdx.stencil.default.cloud-aws",
        icon: "cloud",
        color: 0xea8a00,
        width: 1_850_000,
        height: 900_000,
    },
    StencilItem {
        id: "visio-stencil-cloud-azure",
        preset: "roundRect",
        label_key: "vsdx.stencil.cloud-azure",
        default_text_key: "vsdx.stencil.default.cloud-azure",
        icon: "cloud",
        color: 0x0078d4,
        width: 1_850_000,
        height: 900_000,
    },
    StencilItem {
        id: "visio-stencil-cloud-gcp",
        preset: "roundRect",
        label_key: "vsdx.stencil.cloud-gcp",
        default_text_key: "vsdx.stencil.default.cloud-gcp",
        icon: "cloud",
        color: 0x4285f4,
        width: 1_850_000,
        height: 900_000,
    },
    StencilItem {
        id: "visio-stencil-cloud-oci",
        preset: "roundRect",
        label_key: "vsdx.stencil.cloud-oci",
        default_text_key: "vsdx.stencil.default.cloud-oci",
        icon: "storage",
        color: 0xf80000,
        width: 1_850_000,
        height: 900_000,
    },
    StencilItem {
        id: "visio-stencil-cloud-sakura",
        preset: "roundRect",
        label_key: "vsdx.stencil.cloud-sakura",
        default_text_key: "vsdx.stencil.default.cloud-sakura",
        icon: "dns",
        color: 0xe6508c,
        width: 1_850_000,
        height: 900_000,
    },
    StencilItem {
        id: "visio-stencil-cloud-zone",
        preset: "roundRect",
        label_key: "vsdx.stencil.cloud-zone",
        default_text_key: "vsdx.stencil.default.cloud-zone",
        icon: "crop_square",
        color: 0x64748b,
        width: 3_600_000,
        height: 2_200_000,
    },
];

const QUICK_COLORS: &[(&str, u32)] = &[
    ("visio-color-blue", 0x4472c4),
    ("visio-color-sky", 0x5b9bd5),
    ("visio-color-green", 0x70ad47),
    ("visio-color-orange", 0xed7d31),
    ("visio-color-gold", 0xbf9000),
    ("visio-color-slate", 0x595959),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StarterTemplate {
    BasicFlow,
    DecisionFlow,
}

fn darker_outline(rgb_hex: u32) -> Rgb {
    let r = (((rgb_hex >> 16) & 0xff) as f32 * 0.72) as u32;
    let g = (((rgb_hex >> 8) & 0xff) as f32 * 0.72) as u32;
    let b = ((rgb_hex & 0xff) as f32 * 0.72) as u32;
    Rgb((r << 16) | (g << 8) | b)
}

fn site_index(preset: &str, side: StencilSide) -> u32 {
    if preset == "ellipse" {
        match side {
            StencilSide::Top => 0,
            StencilSide::Left => 2,
            StencilSide::Bottom => 4,
            StencilSide::Right => 6,
        }
    } else {
        match side {
            StencilSide::Top => 0,
            StencilSide::Left => 1,
            StencilSide::Bottom => 2,
            StencilSide::Right => 3,
        }
    }
}

fn shape_preset(shape: &Shape) -> Option<&str> {
    match &shape.kind {
        ShapeKind::Auto(auto) => auto.geometry.preset_name(),
        _ => None,
    }
}

fn site_point(frame: EmuRect, side: StencilSide) -> EmuPoint {
    match side {
        StencilSide::Left => EmuPoint::new(frame.x, frame.y + frame.height / 2),
        StencilSide::Right => EmuPoint::new(frame.right(), frame.y + frame.height / 2),
        StencilSide::Top => EmuPoint::new(frame.x + frame.width / 2, frame.y),
        StencilSide::Bottom => EmuPoint::new(frame.x + frame.width / 2, frame.bottom()),
    }
}

/// The 4 VSDX-compatible cardinal connection sites `(site_index, point)` of `shape`.
pub(crate) fn cardinal_sites_of(shape: &Shape) -> Vec<(u32, EmuPoint)> {
    if shape.rotation != 0 || shape.flip_h || shape.flip_v {
        return Vec::new();
    }
    if matches!(shape.kind, ShapeKind::Picture(_)) {
        return [StencilSide::Top, StencilSide::Left, StencilSide::Bottom, StencilSide::Right]
            .into_iter()
            .map(|side| (site_index("rect", side), site_point(shape.frame, side)))
            .collect();
    }
    let Some(preset) = shape_preset(shape) else {
        return Vec::new();
    };
    if !matches!(
        preset,
        "rect"
            | "roundRect"
            | "flowChartProcess"
            | "flowChartAlternateProcess"
            | "flowChartTerminator"
            | "diamond"
            | "flowChartDecision"
            | "parallelogram"
            | "flowChartInputOutput"
            | "ellipse"
    ) {
        return Vec::new();
    }
    [StencilSide::Top, StencilSide::Left, StencilSide::Bottom, StencilSide::Right]
        .into_iter()
        .map(|side| (site_index(preset, side), site_point(shape.frame, side)))
        .collect()
}

/// Nearest VSDX-compatible cardinal connection site within `radius`, optionally
/// excluding a shape id (e.g., to prevent self-connecting a connector).
pub(crate) fn nearest_cardinal_site<'a>(
    shapes: impl IntoIterator<Item = &'a Shape>,
    x: i64,
    y: i64,
    radius: i64,
    exclude_shape: Option<u64>,
) -> Option<(u64, u32, EmuPoint)> {
    let max_d2 = (radius as i128).pow(2);
    let mut best: Option<(i128, (u64, u32, EmuPoint))> = None;
    for shape in shapes {
        if exclude_shape == Some(shape.id.0) {
            continue;
        }
        for (idx, pt) in cardinal_sites_of(shape) {
            let d2 = (pt.x as i128 - x as i128).pow(2) + (pt.y as i128 - y as i128).pow(2);
            if d2 <= max_d2 && best.as_ref().is_none_or(|b| d2 < b.0) {
                best = Some((d2, (shape.id.0, idx, pt)));
            }
        }
    }
    best.map(|b| b.1)
}

/// Update hovered connection site while a connector tool is armed in Visio draft mode.
pub(crate) fn update_connector_hover(editor: &mut BaseEditor, position: Point<Pixels>, cx: &mut Context<BaseEditor>) {
    let next = if editor.is_visio_draft()
        && matches!(editor.pptx_tool(), Tool::Line { .. })
        && editor.shape_edit.drag.is_none()
        && let Some(layout) = editor.slide_layout()
    {
        let p = layout.to_emu(position);
        nearest_cardinal_site(editor.slide().shown_shapes(), p.x, p.y, VISIO_SNAP_RADIUS, None)
            .map(|(id, site, _)| (id, site))
    } else {
        None
    };
    if let Some(st) = editor.pptx_mut()
        && st.visio_hover_site != next
    {
        st.visio_hover_site = next;
        cx.notify();
    }
}

pub(crate) fn clear_connector_hover(editor: &mut BaseEditor) -> bool {
    if let Some(st) = editor.pptx_mut()
        && st.visio_hover_site.is_some()
    {
        st.visio_hover_site = None;
        return true;
    }
    false
}

/// Render Visio cardinal connection points and highlight active snap targets
/// when a connector tool is armed or a connector is being drawn/reconnected.
pub(crate) fn render_connection_points(editor: &BaseEditor, scale: f32, cx: &mut Context<BaseEditor>) -> Option<AnyElement> {
    if !editor.is_visio_draft() {
        return None;
    }
    let slide = editor.slide();
    let drag = editor.shape_edit.drag.as_ref();
    let is_line_tool = matches!(editor.pptx_tool(), Tool::Line { .. });
    let is_line_place = matches!(drag, Some(Drag::Place { tool: Tool::Line { .. }, .. }));
    let is_line_resize = matches!(
        drag,
        Some(Drag::Shape(crate::shell::shape_gesture::ShapeDrag { gesture: crate::shell::shape_gesture::Gesture::Resize { shape, .. }, .. }))
            if slide.shape(*shape).is_some_and(|s| matches!(s.kind, ShapeKind::Line(_)))
    );
    if !is_line_tool && !is_line_place && !is_line_resize {
        return None;
    }

    let mut active_sites: Vec<(u64, u32)> = Vec::new();
    if let (Some(drag), Some(layout)) = (drag, editor.slide_layout()) {
        match drag {
            Drag::Place { tool: Tool::Line { .. }, start, current, .. } => {
                let a = layout.to_emu(*start);
                let b = layout.to_emu(*current);
                let start_snap = nearest_cardinal_site(slide.shown_shapes(), a.x, a.y, VISIO_SNAP_RADIUS, None);
                if let Some((id, site, _)) = start_snap {
                    active_sites.push((id, site));
                }
                let end_snap = nearest_cardinal_site(
                    slide.shown_shapes(),
                    b.x,
                    b.y,
                    VISIO_SNAP_RADIUS,
                    start_snap.map(|s| s.0),
                );
                if let Some((id, site, _)) = end_snap {
                    active_sites.push((id, site));
                }
            }
            Drag::Shape(crate::shell::shape_gesture::ShapeDrag { gesture: crate::shell::shape_gesture::Gesture::Resize { shape, handle, .. }, current, .. }) => {
                if let Some(line) = slide.shape(*shape)
                    && matches!(line.kind, ShapeKind::Line(_))
                {
                    let start_handle = match (line.flip_h, line.flip_v) {
                        (false, false) => ResizeHandle::TopLeft,
                        (true, false) => ResizeHandle::TopRight,
                        (false, true) => ResizeHandle::BottomLeft,
                        (true, true) => ResizeHandle::BottomRight,
                    };
                    let opposite = slide.shape_glues.get(shape).and_then(|g| {
                        if *handle == start_handle { g.end } else { g.start }
                    }).map(|(id, _)| id);
                    let p = layout.to_emu(*current);
                    if let Some((id, site, _)) = nearest_cardinal_site(slide.shown_shapes(), p.x, p.y, VISIO_SNAP_RADIUS, opposite) {
                        active_sites.push((id, site));
                    }
                }
            }
            _ => {}
        }
    } else if let Some(hovered) = editor.pptx().and_then(|s| s.visio_hover_site) {
        active_sites.push(hovered);
    }

    let theme = cx.theme();
    let mut dots: Vec<AnyElement> = Vec::new();
    for shape in slide.shown_shapes() {
        for (idx, pt) in cardinal_sites_of(shape) {
            let active = active_sites.contains(&(shape.id.0, idx));
            let cx_px = pt.x as f32 * scale;
            let cy_px = pt.y as f32 * scale;
            if active {
                // Classic Visio green snap ring + center dot.
                let size = 16.0_f32;
                dots.push(
                    div()
                        .absolute()
                        .left(px(cx_px - size / 2.0))
                        .top(px(cy_px - size / 2.0))
                        .w(px(size))
                        .h(px(size))
                        .rounded_full()
                        .border_2()
                        .border_color(rgb(0x16a34a))
                        .bg(rgba(0x16a34a33))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(rgb(0x16a34a)))
                        .into_any_element(),
                );
            } else {
                let size = 8.0_f32;
                dots.push(
                    div()
                        .absolute()
                        .left(px(cx_px - size / 2.0))
                        .top(px(cy_px - size / 2.0))
                        .w(px(size))
                        .h(px(size))
                        .rounded_full()
                        .border_1()
                        .border_color(theme.primary)
                        .bg(rgb(0xffffff))
                        .into_any_element(),
                );
            }
        }
    }
    if dots.is_empty() {
        return None;
    }
    Some(div().absolute().inset_0().children(dots).into_any_element())
}

fn make_diagram_shape(id: ShapeId, preset: &str, frame: EmuRect, fill_hex: u32, label: &str) -> Shape {
    let mut shape = new_shape(id, preset, frame, &ibis_formats::workbook_theme_colors_from_slice(&[]));
    if let ShapeKind::Auto(auto) = &mut shape.kind {
        auto.fill = Fill::Solid(Color::opaque(Rgb(fill_hex)));
        auto.stroke = Some(Stroke::solid(Color::opaque(darker_outline(fill_hex)), 12_700));
        if let Some(body) = auto.text.as_mut() {
            body.set_text(label);
        }
    }
    shape
}

fn make_glued_arrow(
    id: ShapeId,
    from_shape: &Shape,
    from_side: StencilSide,
    to_shape: &Shape,
    to_side: StencilSide,
) -> (Shape, Glue) {
    let a = site_point(from_shape.frame, from_side);
    let b = site_point(to_shape.frame, to_side);
    let line = new_line(id, EmuRect::from_corners(a, b), a.x > b.x, a.y > b.y, true);
    let from_preset = shape_preset(from_shape).unwrap_or("rect");
    let to_preset = shape_preset(to_shape).unwrap_or("rect");
    let glue = Glue {
        start: Some((from_shape.id.0, site_index(from_preset, from_side))),
        end: Some((to_shape.id.0, site_index(to_preset, to_side))),
    };
    (line, glue)
}

fn segment_intersects_rect(a: EmuPoint, b: EmuPoint, r: EmuRect) -> bool {
    let min_x = a.x.min(b.x);
    let max_x = a.x.max(b.x);
    let min_y = a.y.min(b.y);
    let max_y = a.y.max(b.y);
    if max_x < r.x || min_x > r.right() || max_y < r.y || min_y > r.bottom() {
        return false;
    }
    // Check midpoint + 4 samples along the segment against the padded obstacle box.
    for step in 1..=7 {
        let t_num = step;
        let px = a.x + ((b.x - a.x) * t_num) / 8;
        let py = a.y + ((b.y - a.y) * t_num) / 8;
        if px > r.x && px < r.right() && py > r.y && py < r.bottom() {
            return true;
        }
    }
    false
}

/// Chooses the `(from_side, to_side)` cardinal pair that avoids intermediate obstacle boxes
/// and minimizes Manhattan routing distance.
pub(crate) fn best_obstacle_avoiding_sides(
    from_rect: EmuRect,
    to_rect: EmuRect,
    obstacles: &[EmuRect],
) -> (StencilSide, StencilSide) {
    let sides = [
        StencilSide::Right,
        StencilSide::Left,
        StencilSide::Bottom,
        StencilSide::Top,
    ];
    let mut best: Option<(i128, (StencilSide, StencilSide))> = None;
    for &fs in &sides {
        for &ts in &sides {
            let a = site_point(from_rect, fs);
            let b = site_point(to_rect, ts);
            // Orthogonal L-route midpoint check (both H-then-V and V-then-H).
            let mid_hv = EmuPoint::new(b.x, a.y);
            let mid_vh = EmuPoint::new(a.x, b.y);
            let hits_hv = obstacles
                .iter()
                .filter(|&&r| segment_intersects_rect(a, mid_hv, r) || segment_intersects_rect(mid_hv, b, r))
                .count() as i128;
            let hits_vh = obstacles
                .iter()
                .filter(|&&r| segment_intersects_rect(a, mid_vh, r) || segment_intersects_rect(mid_vh, b, r))
                .count() as i128;
            let hits = hits_hv.min(hits_vh);
            let dist = (a.x - b.x).abs() as i128 + (a.y - b.y).abs() as i128;
            let score = hits * 100_000_000 + dist;
            if best.as_ref().is_none_or(|(b_score, _)| score < *b_score) {
                best = Some((score, (fs, ts)));
            }
        }
    }
    best.map(|(_, pair)| pair).unwrap_or((StencilSide::Right, StencilSide::Left))
}

/// Reroutes all glued connectors on the active slide to avoid intermediate obstacle shapes.
pub(crate) fn reroute_glued_connectors(editor: &mut BaseEditor, cx: &mut Context<BaseEditor>) {
    let slide_id = editor.current_slide;
    let slide = editor.slide();
    let obstacles: Vec<(ShapeId, EmuRect)> = slide
        .shapes
        .iter()
        .filter(|s| matches!(s.kind, ShapeKind::Auto(_) | ShapeKind::Picture(_)) && s.frame.width < 2_400_000)
        .map(|s| (s.id, s.frame))
        .collect();

    let mut frame_updates = Vec::new();
    let mut glue_updates = Vec::new();

    for shape in &slide.shapes {
        if !matches!(shape.kind, ShapeKind::Line(_)) {
            continue;
        }
        let Some(glue) = slide.shape_glues.get(&shape.id) else {
            continue;
        };
        let (Some((from_id, _)), Some((to_id, _))) = (glue.start, glue.end) else {
            continue;
        };
        let Some(from_shape) = slide.shape(ShapeId(from_id)) else {
            continue;
        };
        let Some(to_shape) = slide.shape(ShapeId(to_id)) else {
            continue;
        };
        let local_obs: Vec<EmuRect> = obstacles
            .iter()
            .filter(|(id, _)| id.0 != from_id && id.0 != to_id)
            .map(|(_, r)| *r)
            .collect();
        let (fs, ts) = best_obstacle_avoiding_sides(from_shape.frame, to_shape.frame, &local_obs);
        let a = site_point(from_shape.frame, fs);
        let b = site_point(to_shape.frame, ts);
        frame_updates.push((shape.id, EmuRect::from_corners(a, b)));
        let from_preset = shape_preset(from_shape).unwrap_or("rect");
        let to_preset = shape_preset(to_shape).unwrap_or("rect");
        glue_updates.push(Command::SetShapeGlue {
            slide: slide_id,
            shape: shape.id,
            glue: Some(Glue {
                start: Some((from_id, site_index(from_preset, fs))),
                end: Some((to_id, site_index(to_preset, ts))),
            }),
        });
    }

    if frame_updates.is_empty() {
        return;
    }
    let mut commands = vec![Command::SetFrame {
        slide: slide_id,
        frames: frame_updates,
        with_attached: false,
    }];
    commands.extend(glue_updates);
    editor.run(commands, cx);
    cx.notify();
}

fn next_shape_id(editor: &BaseEditor) -> u64 {
    editor.slide().shapes.iter().map(|s| s.id.0).max().unwrap_or(0) + 1
}

/// Place a stencil shape onto the Visio draft canvas.
///
/// When `visio_auto_connect` is enabled and a single auto-shape is selected,
/// places the new shape beside it (or below if near the right edge) and glues
/// a straight arrow connector between them as a single undo step.
#[derive(Clone, Debug)]
pub(crate) enum DraggedStencil {
    Builtin {
        id: &'static str,
        label: String,
    },
    #[cfg(not(target_family = "wasm"))]
    Svg {
        provider: String,
        service: String,
        path: std::path::PathBuf,
    },
    Vssx {
        master: crate::shell::visio::VssxMaster,
    },
}

pub(crate) fn render_drag_preview(label: String, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    div()
        .px_2p5()
        .py_1p5()
        .rounded_md()
        .border_1()
        .border_color(theme.primary)
        .bg(theme.background)
        .shadow_md()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.foreground)
        .child(label)
        .into_any_element()
}

pub(crate) fn drop_dragged_stencil(
    editor: &mut BaseEditor,
    dragged: &DraggedStencil,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<BaseEditor>,
) {
    let drop_emu = editor.slide_layout().map(|l| l.to_emu(position));
    match dragged {
        DraggedStencil::Builtin { id, .. } => place_stencil_at(editor, id, drop_emu, window, cx),
        #[cfg(not(target_family = "wasm"))]
        DraggedStencil::Svg { provider, service, path } => {
            place_svg_icon_stencil(editor, provider, service, path, drop_emu, window, cx);
        }
        DraggedStencil::Vssx { master } => {
            place_vssx_master(editor, master, drop_emu, window, cx);
        }
    }
}

pub(crate) fn place_stencil(
    editor: &mut BaseEditor,
    stencil_id: &str,
    window: &mut Window,
    cx: &mut Context<BaseEditor>,
) {
    place_stencil_at(editor, stencil_id, None, window, cx);
}

pub(crate) fn place_stencil_at(
    editor: &mut BaseEditor,
    stencil_id: &str,
    drop_point: Option<EmuPoint>,
    window: &mut Window,
    cx: &mut Context<BaseEditor>,
) {
    let Some(item) = STENCILS
        .iter()
        .chain(CLOUD_STENCILS.iter())
        .find(|s| s.id == stencil_id)
    else {
        return;
    };
    let is_zone = item.id == "visio-stencil-cloud-zone";
    editor.commit_edit(window, cx);
    editor.set_pptx_tool(Tool::Select, window, cx);

    let slide_id = editor.current_slide;
    let slide_size = editor.presentation().size_of(editor.slide());
    let auto_connect = !is_zone
        && drop_point.is_none()
        && editor.pptx().map(|s| s.visio_auto_connect).unwrap_or(true);
    let custom_fill = editor.pptx().and_then(|s| s.visio_fill_override);
    let fill_hex = custom_fill.unwrap_or(item.color);

    let margin_x = (slide_size.width / 12).max(450_000);
    let margin_y = (slide_size.height / 10).max(450_000);
    let gap_x = 680_000;
    let gap_y = 600_000;

    let anchor = if is_zone || drop_point.is_some() {
        None
    } else {
        let selected = editor.selected_shapes();
        if selected.len() == 1 && matches!(selected[0].kind, ShapeKind::Auto(_) | ShapeKind::Picture(_)) {
            Some(selected[0].clone())
        } else {
            None
        }
    };

    let (frame, connect_from): (EmuRect, Option<(Shape, StencilSide, StencilSide)>) =
        if let Some(pt) = drop_point {
            let x = (pt.x - item.width / 2).clamp(0, (slide_size.width - item.width).max(0));
            let y = (pt.y - item.height / 2).clamp(0, (slide_size.height - item.height).max(0));
            (EmuRect::new(x, y, item.width, item.height), None)
        } else if let Some(prev) = anchor {
            let right_x = prev.frame.right() + gap_x;
            let aligned_y = prev.frame.y + (prev.frame.height - item.height) / 2;
            if right_x + item.width <= slide_size.width - margin_x / 2 {
                let f = EmuRect::new(
                    right_x,
                    aligned_y.clamp(margin_y / 2, (slide_size.height - item.height - margin_y / 2).max(0)),
                    item.width,
                    item.height,
                );
                (f, auto_connect.then_some((prev, StencilSide::Right, StencilSide::Left)))
            } else {
                let below_x = prev.frame.x + (prev.frame.width - item.width) / 2;
                let below_y = prev.frame.bottom() + gap_y;
                let f = EmuRect::new(
                    below_x.clamp(margin_x / 2, (slide_size.width - item.width - margin_x / 2).max(0)),
                    below_y.clamp(margin_y / 2, (slide_size.height - item.height - margin_y / 2).max(0)),
                    item.width,
                    item.height,
                );
                (f, auto_connect.then_some((prev, StencilSide::Bottom, StencilSide::Top)))
            }
        } else {
            let auto_count = editor
                .slide()
                .shapes
                .iter()
                .filter(|s| matches!(s.kind, ShapeKind::Auto(_)))
                .count() as i64;
            let cols = ((slide_size.width - margin_x * 2 + gap_x) / (item.width + gap_x)).max(1);
            let col = auto_count % cols;
            let row = auto_count / cols;
            let x = (margin_x + col * (item.width + gap_x))
                .min((slide_size.width - item.width - margin_x / 2).max(0));
            let y = (margin_y + row * (item.height + gap_y))
                .min((slide_size.height - item.height - margin_y / 2).max(0));
            (EmuRect::new(x, y, item.width, item.height), None)
        };

    let mut next_id = next_shape_id(editor);
    let shape_id = ShapeId(next_id);
    next_id += 1;
    let label = text(item.default_text_key);
    let shape = make_diagram_shape(shape_id, item.preset, frame, fill_hex, &label);
    let base_index = if is_zone { 0 } else { editor.slide().shapes.len() };

    let mut commands = Vec::new();
    let mut shapes_to_insert = vec![(base_index, shape.clone())];
    if let Some((prev, from_side, to_side)) = connect_from {
        let conn_id = ShapeId(next_id);
        let (line, glue) = make_glued_arrow(conn_id, &prev, from_side, &shape, to_side);
        shapes_to_insert.push((base_index + 1, line));
        commands.push(Command::InsertShape {
            slide: slide_id,
            shapes: shapes_to_insert,
        });
        commands.push(Command::SetShapeGlue {
            slide: slide_id,
            shape: conn_id,
            glue: Some(glue),
        });
    } else {
        commands.push(Command::InsertShape {
            slide: slide_id,
            shapes: shapes_to_insert,
        });
    }

    editor.run(commands, cx);
    if let Some(prov) = stencil_id.strip_prefix("visio-stencil-cloud-") {
        if let Some(st) = editor.pptx_mut() {
            let entry = st.visio_shape_data.entry(shape_id).or_default();
            if prov == "zone" {
                entry.insert("boundary".into(), "closed".into());
                entry.insert("cidr".into(), "10.10.0.0/16".into());
            } else {
                entry.insert("provider".into(), prov.to_owned());
            }
        }
    }
    editor.set_selection(vec![shape_id]);
    cx.notify();
}

pub(crate) fn place_vssx_master(
    editor: &mut BaseEditor,
    master: &crate::shell::visio::VssxMaster,
    drop_point: Option<EmuPoint>,
    window: &mut Window,
    cx: &mut Context<BaseEditor>,
) {
    editor.commit_edit(window, cx);
    editor.set_pptx_tool(Tool::Select, window, cx);

    let slide_id = editor.current_slide;
    let slide_size = editor.presentation().size_of(editor.slide());
    let fill_hex = editor
        .pptx()
        .and_then(|s| s.visio_fill_override)
        .unwrap_or(master.fill_hex);
    let (x, y) = if let Some(pt) = drop_point {
        (
            (pt.x - master.width_emu / 2).clamp(0, (slide_size.width - master.width_emu).max(0)),
            (pt.y - master.height_emu / 2).clamp(0, (slide_size.height - master.height_emu).max(0)),
        )
    } else {
        let cnt = editor.slide().shapes.len() as i64;
        (
            (500_000 + (cnt % 4) * 700_000).min((slide_size.width - master.width_emu).max(0)),
            (500_000 + (cnt / 4) * 500_000).min((slide_size.height - master.height_emu).max(0)),
        )
    };
    let frame = EmuRect::new(x, y, master.width_emu, master.height_emu);
    let shape_id = ShapeId(next_shape_id(editor));
    let shape = if let Some(svg) = &master.svg_bytes {
        let media = editor.document.ids().add_media(ibis_doc_model::MediaFormat::Svg, svg.clone());
        editor.resources.add_picture(media, ibis_doc_model::MediaFormat::Svg, svg);
        let picture = ibis_doc_model::Picture {
            media,
            crop: Default::default(),
            stroke: None,
            corner: 0,
            duotone: None,
            clear: None,
            luminance: None,
            clip: None,
            alt_text: ibis_doc_model::AltText {
                title: master.name.clone(),
                description: format!("VSSX Master {}", master.name),
            },
            decorative: false,
            name: master.name.clone(),
            shadow: None,
            reflection: None,
            soft_edge: None,
            geometry: None,
            effects: Default::default(),
            tile: None,
            fill_rect: None,
            artistic_effect: None,
        };
        Shape::new(shape_id, frame, ShapeKind::Picture(picture))
    } else {
        make_diagram_shape(shape_id, master.preset, frame, fill_hex, &master.name)
    };
    let index = editor.slide().shapes.len();
    editor.run(
        vec![Command::InsertShape {
            slide: slide_id,
            shapes: vec![(index, shape)],
        }],
        cx,
    );
    if !master.props.is_empty()
        && let Some(st) = editor.pptx_mut()
    {
        let map = st.visio_shape_data.entry(shape_id).or_default();
        for (k, v) in &master.props {
            map.insert(k.clone(), v.clone());
        }
    }
    editor.set_selection(vec![shape_id]);
    cx.notify();
}

/// Select all shapes whose center lies inside the currently selected zone/container shape.
pub(crate) fn select_zone_contents(editor: &mut BaseEditor, cx: &mut Context<BaseEditor>) {
    let selected = editor.selected_shapes();
    let Some(zone) = selected.first() else {
        return;
    };
    let zf = zone.frame;
    let mut ids = vec![zone.id];
    for s in &editor.slide().shapes {
        if s.id == zone.id {
            continue;
        }
        let cx_pt = s.frame.x + s.frame.width / 2;
        let cy_pt = s.frame.y + s.frame.height / 2;
        if cx_pt >= zf.x && cx_pt <= zf.right() && cy_pt >= zf.y && cy_pt <= zf.bottom() {
            ids.push(s.id);
        }
    }
    editor.set_selection(ids);
    cx.notify();
}

fn shape_plain_label(slide: &ibis_doc_model::Slide, shape: &Shape) -> String {
    if let Some(tb) = shape.text_body() {
        let joined: String = tb
            .paragraphs
            .iter()
            .flat_map(|p| p.runs.iter().map(|r| r.text.as_str()))
            .collect::<Vec<_>>()
            .join(" ");
        let trimmed = joined.split_whitespace().collect::<Vec<_>>().join(" ");
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    if let Some(name) = slide.shape_names.get(&shape.id)
        && !name.trim().is_empty()
    {
        return name.trim().to_owned();
    }
    if let ShapeKind::Picture(p) = &shape.kind
        && !p.name.trim().is_empty()
    {
        return p.name.trim().to_owned();
    }
    format!("node_{}", shape.id.0)
}

/// Exports the selected shapes (or all slide shapes if none selected) into a ```` ```arch ```` YAML block.
pub(crate) fn export_selection_to_arch_yaml(
    slide: &ibis_doc_model::Slide,
    selected_ids: &[ShapeId],
) -> String {
    let use_all = selected_ids.is_empty();
    let shapes: Vec<&Shape> = slide
        .shapes
        .iter()
        .filter(|s| use_all || selected_ids.contains(&s.id))
        .collect();

    let mut nodes: Vec<&Shape> = Vec::new();
    let mut lines: Vec<&Shape> = Vec::new();
    for s in &shapes {
        match &s.kind {
            ShapeKind::Line(_) => lines.push(*s),
            ShapeKind::Auto(_) | ShapeKind::Picture(_) => nodes.push(*s),
            _ => {}
        }
    }

    // Detect large container shapes that enclose at least one other node.
    let mut zones: Vec<(&Shape, Vec<&Shape>)> = Vec::new();
    let mut assigned = std::collections::HashSet::new();
    for &cand in &nodes {
        if cand.frame.width < 2_400_000 || cand.frame.height < 1_400_000 {
            continue;
        }
        let mut children = Vec::new();
        for &child in &nodes {
            if child.id == cand.id || assigned.contains(&child.id) {
                continue;
            }
            let cx_pt = child.frame.x + child.frame.width / 2;
            let cy_pt = child.frame.y + child.frame.height / 2;
            if cx_pt >= cand.frame.x
                && cx_pt <= cand.frame.right()
                && cy_pt >= cand.frame.y
                && cy_pt <= cand.frame.bottom()
            {
                children.push(child);
            }
        }
        if !children.is_empty() {
            assigned.insert(cand.id);
            for ch in &children {
                assigned.insert(ch.id);
            }
            zones.push((cand, children));
        }
    }

    let id_slug = |s: &Shape| format!("n{}", s.id.0);
    let mut out = String::from("```arch\ntitle: Architecture Diagram\ndirection: lr\n");
    if !zones.is_empty() {
        out.push_str("zones:\n");
        for (z_shape, children) in &zones {
            let zlabel = shape_plain_label(slide, z_shape).replace('"', "'");
            out.push_str(&format!("  - id: z{}\n    label: \"{}\"\n    nodes:\n", z_shape.id.0, zlabel));
            for ch in children {
                let lbl = shape_plain_label(slide, ch).replace('"', "'");
                let icon_hint = match &ch.kind {
                    ShapeKind::Picture(p) if p.name.contains(':') => format!(", icon: {}", p.name),
                    _ => String::new(),
                };
                out.push_str(&format!("      - {{ id: {}, label: \"{}\"{} }}\n", id_slug(ch), lbl, icon_hint));
            }
        }
    }

    let unzoned: Vec<&Shape> = nodes.into_iter().filter(|n| !assigned.contains(&n.id)).collect();
    if !unzoned.is_empty() {
        out.push_str("nodes:\n");
        for n in unzoned {
            let lbl = shape_plain_label(slide, n).replace('"', "'");
            let icon_hint = match &n.kind {
                ShapeKind::Picture(p) if p.name.contains(':') => format!(", icon: {}", p.name),
                _ => String::new(),
            };
            out.push_str(&format!("  - {{ id: {}, label: \"{}\"{} }}\n", id_slug(n), lbl, icon_hint));
        }
    }

    if !lines.is_empty() {
        out.push_str("edges:\n");
        for l in lines {
            if let ShapeKind::Line(line) = &l.kind
                && let Some(glue) = slide.shape_glues.get(&l.id)
                && let (Some(st), Some(en)) = (&glue.start, &glue.end)
            {
                let arrow = if line.head != ibis_doc_model::LineEnd::None && line.tail != ibis_doc_model::LineEnd::None {
                    "<->"
                } else {
                    "->"
                };
                let lbl = shape_plain_label(slide, l);
                let suffix = if lbl.starts_with("node_") {
                    String::new()
                } else {
                    format!(": {lbl}")
                };
                out.push_str(&format!("  - n{} {} n{}{}\n", st.0, arrow, en.0, suffix));
            }
        }
    }
    out.push_str("```\n");
    out
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone)]
struct InstalledSvgIcon {
    provider: String,
    service: String,
    path: std::path::PathBuf,
}

#[cfg(not(target_family = "wasm"))]
fn scan_installed_svg_icons(
    query: &str,
    provider_filter: Option<&str>,
) -> (Vec<InstalledSvgIcon>, usize, Vec<String>) {
    let mut dirs = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd.join(".sorane").join("icons"));
    }
    if let Some(app_icons) = ibis_office_base::app_data::icons_dir() {
        dirs.push(app_icons);
    }

    let q = query.trim().to_ascii_lowercase();
    let mut all = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut providers_set = std::collections::BTreeSet::new();

    'outer: for root in dirs {
        let Ok(providers) = std::fs::read_dir(&root) else {
            continue;
        };
        for prov_entry in providers.flatten() {
            let prov_path = prov_entry.path();
            if !prov_path.is_dir() {
                continue;
            }
            let Some(provider) = prov_path.file_name().and_then(|s| s.to_str()).map(str::to_owned) else {
                continue;
            };
            let Ok(files) = std::fs::read_dir(&prov_path) else {
                continue;
            };
            for file_entry in files.flatten() {
                let path = file_entry.path();
                if !path.is_file() {
                    continue;
                }
                let is_svg = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
                if !is_svg {
                    continue;
                }
                let Some(service) = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else {
                    continue;
                };
                if seen.insert((provider.clone(), service.clone())) {
                    providers_set.insert(provider.clone());
                    let prov_ok = provider_filter.is_none_or(|pf| pf.eq_ignore_ascii_case(&provider));
                    let query_ok = q.is_empty()
                        || service.to_ascii_lowercase().contains(&q)
                        || provider.to_ascii_lowercase().contains(&q);
                    if prov_ok && query_ok {
                        all.push(InstalledSvgIcon {
                            provider: provider.clone(),
                            service,
                            path,
                        });
                    }
                }
                if seen.len() >= 6_000 {
                    break 'outer;
                }
            }
        }
    }
    all.sort_by(|a, b| a.provider.cmp(&b.provider).then_with(|| a.service.cmp(&b.service)));
    let total_matches = all.len();
    all.truncate(48);
    (all, total_matches, providers_set.into_iter().collect())
}

#[cfg(not(target_family = "wasm"))]
fn place_svg_icon_stencil(
    editor: &mut BaseEditor,
    provider: &str,
    service: &str,
    path: &std::path::Path,
    drop_point: Option<EmuPoint>,
    window: &mut Window,
    cx: &mut Context<BaseEditor>,
) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if !meta.is_file() || meta.len() == 0 || meta.len() > 512 * 1024 {
        return;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    if !bytes.windows(4).any(|w| w.eq_ignore_ascii_case(b"<svg")) {
        return;
    }

    editor.commit_edit(window, cx);
    editor.set_pptx_tool(Tool::Select, window, cx);

    let slide_id = editor.current_slide;
    let slide_size = editor.presentation().size_of(editor.slide());
    let side = 540_000i64;
    let auto_connect = drop_point.is_none() && editor.pptx().map(|s| s.visio_auto_connect).unwrap_or(true);
    let anchor = if drop_point.is_some() {
        None
    } else {
        let selected = editor.selected_shapes();
        if selected.len() == 1 && matches!(selected[0].kind, ShapeKind::Auto(_) | ShapeKind::Picture(_)) {
            Some(selected[0].clone())
        } else {
            None
        }
    };

    let (frame, connect_from): (EmuRect, Option<(Shape, StencilSide, StencilSide)>) =
        if let Some(pt) = drop_point {
            let x = (pt.x - side / 2).clamp(0, (slide_size.width - side).max(0));
            let y = (pt.y - side / 2).clamp(0, (slide_size.height - side).max(0));
            (EmuRect::new(x, y, side, side), None)
        } else if let Some(prev) = anchor {
            let right_x = prev.frame.right() + 500_000;
            let aligned_y = prev.frame.y + (prev.frame.height - side) / 2;
            if right_x + side <= slide_size.width - 200_000 {
                (
                    EmuRect::new(right_x, aligned_y.clamp(0, (slide_size.height - side).max(0)), side, side),
                    auto_connect.then_some((prev, StencilSide::Right, StencilSide::Left)),
                )
            } else {
                let below_x = prev.frame.x + (prev.frame.width - side) / 2;
                let below_y = prev.frame.bottom() + 450_000;
                (
                    EmuRect::new(
                        below_x.clamp(0, (slide_size.width - side).max(0)),
                        below_y.clamp(0, (slide_size.height - side).max(0)),
                        side,
                        side,
                    ),
                    auto_connect.then_some((prev, StencilSide::Bottom, StencilSide::Top)),
                )
            }
        } else {
            let pic_count = editor
                .slide()
                .shapes
                .iter()
                .filter(|s| matches!(s.kind, ShapeKind::Picture(_)))
                .count() as i64;
            let x = (450_000 + (pic_count % 6) * 650_000).min((slide_size.width - side).max(0));
            let y = (450_000 + (pic_count / 6) * 650_000).min((slide_size.height - side).max(0));
            (EmuRect::new(x, y, side, side), None)
        };

    let media = editor.document.ids().add_media(ibis_doc_model::MediaFormat::Svg, bytes.clone());
    editor.resources.add_picture(media, ibis_doc_model::MediaFormat::Svg, &bytes);
    let mut next_id = next_shape_id(editor);
    let shape_id = ShapeId(next_id);
    next_id += 1;
    let label = format!("{provider}:{service}");
    let picture = ibis_doc_model::Picture {
        media,
        crop: Default::default(),
        stroke: None,
        corner: 0,
        duotone: None,
        clear: None,
        luminance: None,
        clip: None,
        alt_text: ibis_doc_model::AltText {
            title: label.clone(),
            description: format!("Icon {label}"),
        },
        decorative: false,
        name: label,
        shadow: None,
        reflection: None,
        soft_edge: None,
        geometry: None,
        effects: Default::default(),
        tile: None,
        fill_rect: None,
        artistic_effect: None,
    };
    let shape = Shape::new(shape_id, frame, ShapeKind::Picture(picture));
    let index = editor.slide().shapes.len();
    let mut commands = Vec::new();
    let mut shapes_to_insert = vec![(index, shape.clone())];
    if let Some((prev, from_side, to_side)) = connect_from {
        let conn_id = ShapeId(next_id);
        let (line, glue) = make_glued_arrow(conn_id, &prev, from_side, &shape, to_side);
        shapes_to_insert.push((index + 1, line));
        commands.push(Command::InsertShape {
            slide: slide_id,
            shapes: shapes_to_insert,
        });
        commands.push(Command::SetShapeGlue {
            slide: slide_id,
            shape: conn_id,
            glue: Some(glue),
        });
    } else {
        commands.push(Command::InsertShape {
            slide: slide_id,
            shapes: shapes_to_insert,
        });
    }
    editor.run(commands, cx);
    editor.set_selection(vec![shape_id]);
    cx.notify();
}

/// Insert a 1-click starter flowchart template (fully VSDX-exportable).
pub(crate) fn insert_starter_template(
    editor: &mut BaseEditor,
    template: StarterTemplate,
    window: &mut Window,
    cx: &mut Context<BaseEditor>,
) {
    editor.commit_edit(window, cx);
    editor.set_pptx_tool(Tool::Select, window, cx);

    let slide_id = editor.current_slide;
    let size = editor.presentation().size_of(editor.slide());
    let mut next_id = next_shape_id(editor);
    let mut alloc = || {
        let id = ShapeId(next_id);
        next_id += 1;
        id
    };

    let base_index = editor.slide().shapes.len();
    let mut shapes: Vec<Shape> = Vec::new();
    let mut glues: Vec<(ShapeId, Glue)> = Vec::new();

    match template {
        StarterTemplate::BasicFlow => {
            let w = (size.width / 6).clamp(1_300_000, 1_850_000);
            let h = (size.height / 7).clamp(720_000, 960_000);
            let gap = ((size.width - w * 4) / 5).clamp(320_000, 750_000);
            let total_w = w * 4 + gap * 3;
            let start_x = ((size.width - total_w) / 2).max(200_000);
            let y = ((size.height - h) / 2).max(200_000);

            let s1 = make_diagram_shape(alloc(), "ellipse", EmuRect::new(start_x, y, w, h), 0x70ad47, &text("vsdx.stencil.default.start"));
            let s2 = make_diagram_shape(alloc(), "rect", EmuRect::new(start_x + (w + gap), y, w, h), 0x4472c4, &text("vsdx.template.step1"));
            let s3 = make_diagram_shape(alloc(), "rect", EmuRect::new(start_x + (w + gap) * 2, y, w, h), 0x4472c4, &text("vsdx.template.step2"));
            let s4 = make_diagram_shape(alloc(), "ellipse", EmuRect::new(start_x + (w + gap) * 3, y, w, h), 0x595959, &text("vsdx.stencil.default.end"));

            let pairs = [(&s1, &s2), (&s2, &s3), (&s3, &s4)];
            let mut conns = Vec::new();
            for (from, to) in pairs {
                let cid = alloc();
                let (line, glue) = make_glued_arrow(cid, from, StencilSide::Right, to, StencilSide::Left);
                conns.push(line);
                glues.push((cid, glue));
            }
            shapes.extend([s1, s2, s3, s4]);
            shapes.extend(conns);
        }
        StarterTemplate::DecisionFlow => {
            let w = (size.width / 6).clamp(1_300_000, 1_800_000);
            let h = (size.height / 7).clamp(740_000, 960_000);
            let dh = (h as f64 * 1.25) as i64;
            let gap_x = ((size.width - w * 3) / 4).clamp(400_000, 850_000);
            let total_w = w * 3 + gap_x * 2;
            let start_x = ((size.width - total_w) / 2).max(200_000);
            let top_y = (size.height / 4).max(400_000);
            let bottom_y = (top_y + dh + 650_000).min((size.height - h - 300_000).max(top_y + h));

            let s_start = make_diagram_shape(alloc(), "ellipse", EmuRect::new(start_x, top_y + (dh - h) / 2, w, h), 0x70ad47, &text("vsdx.stencil.default.start"));
            let s_check = make_diagram_shape(alloc(), "diamond", EmuRect::new(start_x + w + gap_x, top_y, w, dh), 0xed7d31, &text("vsdx.stencil.default.decision"));
            let s_yes = make_diagram_shape(alloc(), "rect", EmuRect::new(start_x + (w + gap_x) * 2, top_y + (dh - h) / 2, w, h), 0x4472c4, &text("vsdx.template.approve"));
            let s_no = make_diagram_shape(alloc(), "rect", EmuRect::new(start_x + w + gap_x, bottom_y, w, h), 0x5b9bd5, &text("vsdx.template.revise"));

            let links = [
                (&s_start, StencilSide::Right, &s_check, StencilSide::Left),
                (&s_check, StencilSide::Right, &s_yes, StencilSide::Left),
                (&s_check, StencilSide::Bottom, &s_no, StencilSide::Top),
            ];
            let mut conns = Vec::new();
            for (from, fs, to, ts) in links {
                let cid = alloc();
                let (line, glue) = make_glued_arrow(cid, from, fs, to, ts);
                conns.push(line);
                glues.push((cid, glue));
            }
            shapes.extend([s_start, s_check, s_yes, s_no]);
            shapes.extend(conns);
        }
    }

    let first_id = shapes.first().map(|s| s.id);
    let indexed = shapes
        .into_iter()
        .enumerate()
        .map(|(i, s)| (base_index + i, s))
        .collect();
    let mut commands = vec![Command::InsertShape {
        slide: slide_id,
        shapes: indexed,
    }];
    for (cid, glue) in glues {
        commands.push(Command::SetShapeGlue {
            slide: slide_id,
            shape: cid,
            glue: Some(glue),
        });
    }
    editor.run(commands, cx);
    if let Some(id) = first_id {
        editor.set_selection(vec![id]);
    }
    cx.notify();
}

/// Apply a quick solid fill color to the current selection, or set it as the
/// fill override for subsequent stencil placements when nothing is selected.
fn apply_quick_color(editor: &mut BaseEditor, hex: u32, cx: &mut Context<BaseEditor>) {
    let has_selection = !editor.selected_shapes().is_empty();
    if let Some(st) = editor.pptx_mut() {
        st.visio_fill_override = if st.visio_fill_override == Some(hex) && !has_selection {
            None
        } else {
            Some(hex)
        };
    }
    if has_selection {
        editor.fill_selected(Fill::Solid(Color::opaque(Rgb(hex))), cx);
    }
    cx.notify();
}

/// Render the Visio-style stencil palette in the left pane.
pub(crate) fn render_stencil_pane(editor: &BaseEditor, cx: &mut Context<BaseEditor>) -> AnyElement {
    let theme = cx.theme();
    let pane_w = editor.pane_width_now();
    let tool = editor.pptx_tool();
    let auto_connect = editor.pptx().map(|s| s.visio_auto_connect).unwrap_or(true);
    let fill_override = editor.pptx().and_then(|s| s.visio_fill_override);

    let section_title = |key: &str| {
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.muted_foreground)
            .pb_1()
            .child(text(key))
    };

    let mut stencil_rows = v_flex().gap_1p5();
    for pair in STENCILS.chunks(2) {
        let mut row = h_flex().gap_1p5().w_full();
        for item in pair {
            let id = item.id;
            let drag_label = text(item.label_key).to_string();
            let swatch = fill_override.unwrap_or(item.color);
            row = row.child(
                v_flex()
                    .id(id)
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .px_1p5()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.sidebar_border)
                    .bg(theme.background)
                    .hover(|s| s.bg(theme.accent).border_color(theme.primary))
                    .cursor_pointer()
                    .on_drag(
                        DraggedStencil::Builtin {
                            id,
                            label: drag_label.clone(),
                        },
                        move |dragged, _, _, cx| {
                            let lbl = match dragged {
                                DraggedStencil::Builtin { label, .. } => label.clone(),
                                _ => drag_label.clone(),
                            };
                            cx.new(|_| DraggedPreviewWrapper(lbl))
                        },
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        place_stencil(this, id, window, cx);
                    }))
                    .child(
                        div()
                            .w(px(30.))
                            .h(px(24.))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(rgb(swatch))
                            .child(Icon::new(Material(item.icon)).size_4().text_color(rgb(0xffffff))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.foreground)
                            .truncate()
                            .child(text(item.label_key)),
                    ),
            );
        }
        stencil_rows = stencil_rows.child(row);
    }

    let auto_connect_row = h_flex()
        .id("visio-auto-connect-toggle")
        .w_full()
        .items_center()
        .justify_between()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(if auto_connect { theme.primary } else { theme.sidebar_border })
        .bg(if auto_connect { theme.accent } else { theme.background })
        .cursor_pointer()
        .on_click(cx.listener(|this, _, _, cx| {
            if let Some(st) = this.pptx_mut() {
                st.visio_auto_connect = !st.visio_auto_connect;
            }
            cx.notify();
        }))
        .child(
            h_flex()
                .items_center()
                .gap_1p5()
                .child(Icon::new(Material("route")).size_3p5().text_color(if auto_connect { theme.primary } else { theme.muted_foreground }))
                .child(div().text_xs().text_color(theme.foreground).child(text("vsdx.stencil.auto-connect"))),
        )
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if auto_connect { theme.primary } else { theme.muted_foreground })
                .child(if auto_connect { "ON" } else { "OFF" }),
        );

    let tool_button = |id: &'static str, icon: &'static str, label_key: &'static str, active: bool, next_tool: Tool| {
        h_flex()
            .id(id)
            .w_full()
            .items_center()
            .gap_2()
            .px_2()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(if active { theme.primary } else { theme.sidebar_border })
            .bg(if active { theme.accent } else { theme.background })
            .hover(|s| s.bg(theme.accent))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.set_pptx_tool(next_tool, window, cx);
            }))
            .child(Icon::new(Material(icon)).size_4().text_color(if active { theme.primary } else { theme.foreground }))
            .child(div().text_xs().text_color(theme.foreground).child(text(label_key)))
    };

    let connector_tools = v_flex()
        .gap_1()
        .child(tool_button(
            "visio-tool-select",
            "arrow_selector_tool",
            "vsdx.stencil.tool.select",
            tool == Tool::Select,
            Tool::Select,
        ))
        .child(tool_button(
            "visio-tool-arrow",
            "arrow_right_alt",
            "vsdx.stencil.tool.arrow",
            tool == Tool::Line { kind: LineKind::Straight, arrow: ArrowKind::Single },
            Tool::Line { kind: LineKind::Straight, arrow: ArrowKind::Single },
        ))
        .child(tool_button(
            "visio-tool-double-arrow",
            "sync_alt",
            "vsdx.stencil.tool.double-arrow",
            tool == Tool::Line { kind: LineKind::Straight, arrow: ArrowKind::Double },
            Tool::Line { kind: LineKind::Straight, arrow: ArrowKind::Double },
        ))
        .child(tool_button(
            "visio-tool-elbow-arrow",
            "turn_right",
            "vsdx.stencil.tool.elbow-arrow",
            tool == Tool::Line { kind: LineKind::Bent, arrow: ArrowKind::Single },
            Tool::Line { kind: LineKind::Bent, arrow: ArrowKind::Single },
        ))
        .child(tool_button(
            "visio-tool-elbow-double-arrow",
            "swap_calls",
            "vsdx.stencil.tool.elbow-double-arrow",
            tool == Tool::Line { kind: LineKind::Bent, arrow: ArrowKind::Double },
            Tool::Line { kind: LineKind::Bent, arrow: ArrowKind::Double },
        ))
        .child(tool_button(
            "visio-tool-line",
            "horizontal_rule",
            "vsdx.stencil.tool.line",
            tool == Tool::Line { kind: LineKind::Straight, arrow: ArrowKind::None },
            Tool::Line { kind: LineKind::Straight, arrow: ArrowKind::None },
        ))
        .child(
            h_flex()
                .id("visio-reroute-connectors")
                .w_full()
                .items_center()
                .gap_2()
                .px_2()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(theme.sidebar_border)
                .bg(theme.background)
                .hover(|s| s.bg(theme.accent).border_color(theme.primary))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    reroute_glued_connectors(this, cx);
                }))
                .child(Icon::new(Material("alt_route")).size_4().text_color(theme.primary))
                .child(div().text_xs().text_color(theme.foreground).truncate().child(text("vsdx.stencil.reroute"))),
        );

    let mut color_row = h_flex().gap_1p5().flex_wrap();
    for &(cid, hex) in QUICK_COLORS {
        let active = fill_override == Some(hex);
        color_row = color_row.child(
            div()
                .id(cid)
                .w(px(24.))
                .h(px(24.))
                .rounded_full()
                .bg(rgb(hex))
                .border_2()
                .border_color(if active { theme.foreground } else { theme.background })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| apply_quick_color(this, hex, cx))),
        );
    }

    let template_btn = |id: &'static str, icon: &'static str, label_key: &'static str, tpl: StarterTemplate| {
        h_flex()
            .id(id)
            .w_full()
            .items_center()
            .gap_2()
            .px_2()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(theme.sidebar_border)
            .bg(theme.background)
            .hover(|s| s.bg(theme.accent).border_color(theme.primary))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                insert_starter_template(this, tpl, window, cx);
            }))
            .child(Icon::new(Material(icon)).size_4().text_color(theme.primary))
            .child(div().text_xs().text_color(theme.foreground).child(text(label_key)))
    };

    let templates = v_flex()
        .gap_1()
        .child(template_btn(
            "visio-template-basic",
            "account_tree",
            "vsdx.template.basic-flow",
            StarterTemplate::BasicFlow,
        ))
        .child(template_btn(
            "visio-template-decision",
            "call_split",
            "vsdx.template.decision-flow",
            StarterTemplate::DecisionFlow,
        ))
        .child(
            h_flex()
                .id("visio-select-zone-contents")
                .w_full()
                .items_center()
                .gap_2()
                .px_2()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(theme.sidebar_border)
                .bg(theme.background)
                .hover(|s| s.bg(theme.accent).border_color(theme.primary))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    select_zone_contents(this, cx);
                }))
                .child(Icon::new(Material("select_all")).size_4().text_color(theme.primary))
                .child(div().text_xs().text_color(theme.foreground).truncate().child(text("vsdx.stencil.select-zone"))),
        )
        .child(
            h_flex()
                .id("visio-export-arch-yaml")
                .w_full()
                .items_center()
                .gap_2()
                .px_2()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(theme.sidebar_border)
                .bg(theme.background)
                .hover(|s| s.bg(theme.accent).border_color(theme.primary))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    let selected = this.selected_ids();
                    let yaml = export_selection_to_arch_yaml(this.slide(), &selected);
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(yaml));
                }))
                .child(Icon::new(Material("code")).size_4().text_color(theme.primary))
                .child(div().text_xs().text_color(theme.foreground).truncate().child(text("vsdx.stencil.export-arch"))),
        );

    let header = v_flex()
        .w_full()
        .px_2p5()
        .py_2()
        .border_b_1()
        .border_color(theme.sidebar_border)
        .child(
            h_flex()
                .items_center()
                .gap_1p5()
                .child(Icon::new(Material("draw")).size_4().text_color(theme.primary))
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(text("vsdx.stencil.title"))),
        )
        .child(div().text_xs().text_color(theme.muted_foreground).child(text("vsdx.stencil.subtitle")));

    let mut cloud_rows = v_flex().gap_1p5();
    for pair in CLOUD_STENCILS.chunks(2) {
        let mut row = h_flex().gap_1p5().w_full();
        for item in pair {
            let id = item.id;
            let drag_label = text(item.label_key).to_string();
            let swatch = fill_override.unwrap_or(item.color);
            row = row.child(
                v_flex()
                    .id(id)
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .px_1p5()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.sidebar_border)
                    .bg(theme.background)
                    .hover(|s| s.bg(theme.accent).border_color(theme.primary))
                    .cursor_pointer()
                    .on_drag(
                        DraggedStencil::Builtin {
                            id,
                            label: drag_label.clone(),
                        },
                        move |dragged, _, _, cx| {
                            let lbl = match dragged {
                                DraggedStencil::Builtin { label, .. } => label.clone(),
                                _ => drag_label.clone(),
                            };
                            cx.new(|_| DraggedPreviewWrapper(lbl))
                        },
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        place_stencil(this, id, window, cx);
                    }))
                    .child(
                        div()
                            .w(px(30.))
                            .h(px(24.))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(rgb(swatch))
                            .child(Icon::new(Material(item.icon)).size_4().text_color(rgb(0xffffff))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.foreground)
                            .truncate()
                            .child(text(item.label_key)),
                    ),
            );
        }
        cloud_rows = cloud_rows.child(row);
    }

    let vssx_masters = editor
        .pptx()
        .map(|s| s.visio_vssx_masters.clone())
        .unwrap_or_default();
    let vssx_section = {
        let mut sec = v_flex().gap_1();
        if !vssx_masters.is_empty() {
            let mut grid = h_flex().gap_1().flex_wrap();
            for (idx, master) in vssx_masters.into_iter().enumerate() {
                let m_click = master.clone();
                let m_drag = master.clone();
                let m_name = master.name.clone();
                grid = grid.child(
                    h_flex()
                        .id(("visio-vssx-master", idx))
                        .items_center()
                        .gap_1()
                        .px_1p5()
                        .py_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(theme.sidebar_border)
                        .bg(theme.background)
                        .hover(|s| s.bg(theme.accent).border_color(theme.primary))
                        .cursor_pointer()
                        .on_drag(
                            DraggedStencil::Vssx { master: m_drag },
                            move |_, _, _, cx| cx.new(|_| DraggedPreviewWrapper(m_name.clone())),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            place_vssx_master(this, &m_click, None, window, cx);
                        }))
                        .child(div().w(px(8.)).h(px(8.)).rounded_full().bg(rgb(master.fill_hex)))
                        .child(div().text_xs().text_color(theme.foreground).child(master.name)),
                );
            }
            sec = sec.child(grid);
        }
        #[cfg(not(any(target_family = "wasm", target_os = "ios", target_os = "android")))]
        {
            sec = sec.child(
                h_flex()
                    .id("visio-import-vssx")
                    .w_full()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.sidebar_border)
                    .bg(theme.background)
                    .hover(|s| s.bg(theme.accent).border_color(theme.primary))
                    .cursor_pointer()
                    .on_click(cx.listener(|_this, _, _window, cx| {
                        let rx = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
                            files: true,
                            directories: false,
                            multiple: false,
                            prompt: None,
                            filters: vec![
                                gpui_kit::PathFilter {
                                    label: "Visio Stencil".into(),
                                    extensions: vec!["vssx".into()],
                                },
                                crate::shell::open_filters::all_files_filter(),
                            ],
                        });
                        cx.spawn(async move |this, cx| {
                            if let Ok(Ok(Some(paths))) = rx.await
                                && let Some(path) = paths.into_iter().next()
                                && let Ok(bytes) = std::fs::read(&path)
                                && let Ok(masters) = crate::shell::visio::parse_vssx_masters(&bytes)
                            {
                                let _ = this.update(cx, |editor, cx| {
                                    if let Some(st) = editor.pptx_mut() {
                                        st.visio_vssx_masters = masters;
                                    }
                                    cx.notify();
                                });
                            }
                        })
                        .detach();
                    }))
                    .child(Icon::new(Material("folder_open")).size_3p5().text_color(theme.primary))
                    .child(div().text_xs().text_color(theme.foreground).truncate().child(text("vsdx.stencil.import-vssx"))),
            );
        }
        sec
    };

    #[cfg(not(target_family = "wasm"))]
    let svg_icons_section = {
        let search_query = editor
            .pptx()
            .map(|s| s.visio_icon_search.clone())
            .unwrap_or_default();
        let provider_filter = editor
            .pptx()
            .and_then(|s| s.visio_icon_provider.clone());
        let (icons, total_matches, available_providers) =
            scan_installed_svg_icons(&search_query, provider_filter.as_deref());
        let mut sec = v_flex().gap_1p5();

        // Live focusable search box + provider filter pills
        let search_focus = cx.focus_handle();
        let search_display = if search_query.is_empty() {
            text("vsdx.stencil.icons.search").to_string()
        } else {
            format!("{search_query}  ({total_matches})")
        };
        sec = sec.child(
            h_flex()
                .id("visio-svg-search-box")
                .track_focus(&search_focus)
                .w_full()
                .items_center()
                .justify_between()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if search_query.is_empty() {
                    theme.sidebar_border
                } else {
                    theme.primary
                })
                .bg(theme.background)
                .cursor_text()
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    let Some(st) = this.pptx_mut() else {
                        return;
                    };
                    let key = event.keystroke.key.as_str();
                    if key == "backspace" {
                        st.visio_icon_search.pop();
                        cx.notify();
                    } else if key == "escape" {
                        st.visio_icon_search.clear();
                        cx.notify();
                    } else if let Some(ch) = event.keystroke.key_char.as_deref()
                        && ch.len() == 1
                    {
                        let b = ch.as_bytes()[0];
                        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b' ') {
                            st.visio_icon_search.push(b as char);
                            cx.notify();
                        }
                    }
                }))
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .min_w_0()
                        .child(Icon::new(Material("search")).size_3p5().text_color(theme.muted_foreground))
                        .child(
                            div()
                                .text_xs()
                                .text_color(if search_query.is_empty() {
                                    theme.muted_foreground
                                } else {
                                    theme.foreground
                                })
                                .truncate()
                                .child(search_display),
                        ),
                )
                .when(!search_query.is_empty(), |row| {
                    row.child(
                        div()
                            .id("visio-svg-search-clear")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(st) = this.pptx_mut() {
                                    st.visio_icon_search.clear();
                                }
                                cx.notify();
                            }))
                            .child(Icon::new(Material("close")).size_3p5().text_color(theme.muted_foreground)),
                    )
                }),
        );

        if !available_providers.is_empty() {
            let mut pills = h_flex().gap_1().flex_wrap();
            let all_active = provider_filter.is_none();
            pills = pills.child(
                div()
                    .id("visio-prov-all")
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .border_1()
                    .border_color(if all_active { theme.primary } else { theme.sidebar_border })
                    .bg(if all_active { theme.accent } else { theme.background })
                    .cursor_pointer()
                    .text_xs()
                    .text_color(theme.foreground)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(st) = this.pptx_mut() {
                            st.visio_icon_provider = None;
                        }
                        cx.notify();
                    }))
                    .child("All"),
            );
            for (pidx, prov) in available_providers.into_iter().enumerate() {
                let active = provider_filter.as_deref() == Some(prov.as_str());
                let prov_click = prov.clone();
                pills = pills.child(
                    div()
                        .id(("visio-prov-pill", pidx))
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .border_1()
                        .border_color(if active { theme.primary } else { theme.sidebar_border })
                        .bg(if active { theme.accent } else { theme.background })
                        .cursor_pointer()
                        .text_xs()
                        .text_color(theme.foreground)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(st) = this.pptx_mut() {
                                st.visio_icon_provider = Some(prov_click.clone());
                            }
                            cx.notify();
                        }))
                        .child(prov),
                );
            }
            sec = sec.child(pills);
        }

        if icons.is_empty() {
            sec = sec.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(text("vsdx.stencil.icons.empty")),
            );
        } else {
            let mut grid = h_flex().gap_1().flex_wrap();
            for (idx, icon) in icons.into_iter().enumerate() {
                let prov = icon.provider.clone();
                let svc = icon.service.clone();
                let path = icon.path.clone();
                let drag_prov = prov.clone();
                let drag_svc = svc.clone();
                let drag_path = path.clone();
                let drag_label = format!("{prov}:{svc}");
                let svc_label = svc.clone();
                grid = grid.child(
                    h_flex()
                        .id(("visio-svg-icon", idx))
                        .items_center()
                        .gap_1()
                        .px_1p5()
                        .py_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(theme.sidebar_border)
                        .bg(theme.background)
                        .hover(|s| s.bg(theme.accent).border_color(theme.primary))
                        .cursor_pointer()
                        .on_drag(
                            DraggedStencil::Svg {
                                provider: drag_prov,
                                service: drag_svc,
                                path: drag_path,
                            },
                            move |_, _, _, cx| cx.new(|_| DraggedPreviewWrapper(drag_label.clone())),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            place_svg_icon_stencil(this, &prov, &svc, &path, None, window, cx);
                        }))
                        .child(img(icon.path).size(px(16.)).flex_none())
                        .child(div().text_xs().text_color(theme.foreground).child(svc_label)),
                );
            }
            sec = sec.child(grid);
        }
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            let mut installer_list = v_flex().gap_1();
            for (idx, pack) in crate::shell::icon_pack_setup::builtin_packs()
                .into_iter()
                .filter(|p| p.download_url.is_some())
                .enumerate()
            {
                let installed = crate::shell::icon_pack_setup::is_installed(&pack.provider);
                let pack_id = pack.id.clone();
                let label = pack.display_name().to_owned();
                installer_list = installer_list.child(
                    h_flex()
                        .id(("visio-install-pack", idx))
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_1p5()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(if installed { theme.primary } else { theme.sidebar_border })
                        .bg(theme.background)
                        .hover(|s| s.bg(theme.accent).border_color(theme.primary))
                        .cursor_pointer()
                        .on_click(cx.listener(move |_this, _, _window, cx| {
                            let target_id = pack_id.clone();
                            cx.spawn(async move |this, cx| {
                                let res = cx
                                    .background_executor()
                                    .spawn(async move {
                                        let packs = crate::shell::icon_pack_setup::builtin_packs();
                                        if let Some(entry) = packs.into_iter().find(|p| p.id == target_id) {
                                            crate::shell::icon_pack_setup::download_and_install(&entry)
                                        } else {
                                            Ok(0)
                                        }
                                    })
                                    .await;
                                if let Err(err) = res {
                                    log::warn!("Icon pack install failed: {err}");
                                }
                                let _ = this.update(cx, |_, cx| cx.notify());
                            })
                            .detach();
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .min_w_0()
                                .child(
                                    Icon::new(Material(if installed { "check_circle" } else { "download" }))
                                        .size_3p5()
                                        .text_color(theme.primary),
                                )
                                .child(div().text_xs().text_color(theme.foreground).truncate().child(label)),
                        ),
                );
            }
            sec = sec.child(installer_list);
        }
        sec
    };

    let shape_data_section = {
        let selected = editor.selected_ids();
        let first_id = selected.first().copied();
        let props = first_id.and_then(|id| {
            editor
                .pptx()
                .and_then(|st| st.visio_shape_data.get(&id).cloned())
        });
        let mut sec = v_flex().gap_1();
        if let Some(sid) = first_id {
            if let Some(map) = props
                && !map.is_empty()
            {
                for (k, v) in map {
                    sec = sec.child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .gap_1()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(theme.background)
                            .border_1()
                            .border_color(theme.sidebar_border)
                            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child(k))
                            .child(div().text_xs().text_color(theme.foreground).truncate().child(v)),
                    );
                }
            }
            let mut quick_keys = h_flex().gap_1().flex_wrap();
            for (kidx, &(key, def_val)) in [
                ("cidr", "10.0.0.0/16"),
                ("ip", "10.0.1.10"),
                ("arn", "arn:aws:..."),
                ("owner", "platform-team"),
                ("slo", "99.95%"),
            ]
            .iter()
            .enumerate()
            {
                quick_keys = quick_keys.child(
                    div()
                        .id(("visio-sdata-add", kidx))
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .border_1()
                        .border_color(theme.sidebar_border)
                        .bg(theme.background)
                        .hover(|s| s.bg(theme.accent).border_color(theme.primary))
                        .cursor_pointer()
                        .text_xs()
                        .text_color(theme.foreground)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(st) = this.pptx_mut() {
                                st.visio_shape_data
                                    .entry(sid)
                                    .or_default()
                                    .entry(key.to_owned())
                                    .or_insert_with(|| def_val.to_owned());
                            }
                            cx.notify();
                        }))
                        .child(format!("+ {key}")),
                );
            }
            sec = sec.child(quick_keys);
        } else {
            sec = sec.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(text("vsdx.stencil.shape-data.empty")),
            );
        }
        sec = sec.child(
            h_flex()
                .id("visio-copy-shape-data-tsv")
                .w_full()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(theme.sidebar_border)
                .bg(theme.background)
                .hover(|s| s.bg(theme.accent).border_color(theme.primary))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    let mut tsv = String::from("ShapeID\tLabel\tKey\tValue\n");
                    let slide = this.slide();
                    if let Some(st) = this.pptx() {
                        for (sid, map) in &st.visio_shape_data {
                            let lbl = slide
                                .shape(*sid)
                                .map(|s| shape_plain_label(slide, s))
                                .unwrap_or_else(|| format!("node_{}", sid.0));
                            for (k, v) in map {
                                tsv.push_str(&format!("{}\t{}\t{}\t{}\n", sid.0, lbl, k, v));
                            }
                        }
                    }
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(tsv));
                }))
                .child(Icon::new(Material("table_view")).size_3p5().text_color(theme.primary))
                .child(div().text_xs().text_color(theme.foreground).truncate().child(text("vsdx.stencil.shape-data.copy-tsv"))),
        );
        sec
    };

    #[cfg(target_family = "wasm")]
    let wasm_icons_section = {
        let wasm_icons = crate::shell::icon_pack_setup::list_wasm_svg_icons();
        let mut sec = v_flex().gap_1();
        if wasm_icons.is_empty() {
            sec = sec.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(text("vsdx.stencil.icons.empty")),
            );
        } else {
            let mut grid = h_flex().gap_1().flex_wrap();
            for (idx, (prov, svc)) in wasm_icons.into_iter().take(48).enumerate() {
                let p2 = prov.clone();
                let s2 = svc.clone();
                grid = grid.child(
                    div()
                        .id(("visio-wasm-icon", idx))
                        .px_1p5()
                        .py_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(theme.sidebar_border)
                        .bg(theme.background)
                        .hover(|s| s.bg(theme.accent).border_color(theme.primary))
                        .cursor_pointer()
                        .text_xs()
                        .text_color(theme.foreground)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(bytes) = crate::shell::icon_pack_setup::get_wasm_svg_icon(&p2, &s2) {
                                this.commit_edit(window, cx);
                                let slide_id = this.current_slide;
                                let frame = EmuRect::new(450_000, 450_000, 540_000, 540_000);
                                let media = this.document.ids().add_media(ibis_doc_model::MediaFormat::Svg, bytes.clone());
                                this.resources.add_picture(media, ibis_doc_model::MediaFormat::Svg, &bytes);
                                let sid = ShapeId(next_shape_id(this));
                                let label = format!("{p2}:{s2}");
                                let pic = ibis_doc_model::Picture {
                                    media,
                                    crop: Default::default(),
                                    stroke: None,
                                    corner: 0,
                                    duotone: None,
                                    clear: None,
                                    luminance: None,
                                    clip: None,
                                    alt_text: ibis_doc_model::AltText { title: label.clone(), description: format!("Icon {label}") },
                                    decorative: false,
                                    name: label,
                                    shadow: None,
                                    reflection: None,
                                    soft_edge: None,
                                    geometry: None,
                                    effects: Default::default(),
                                    tile: None,
                                    fill_rect: None,
                                    artistic_effect: None,
                                };
                                let shape = Shape::new(sid, frame, ShapeKind::Picture(pic));
                                let index = this.slide().shapes.len();
                                this.run(vec![Command::InsertShape { slide: slide_id, shapes: vec![(index, shape)] }], cx);
                                this.set_selection(vec![sid]);
                                cx.notify();
                            }
                        }))
                        .child(format!("{prov}:{svc}")),
                );
            }
            sec = sec.child(grid);
        }
        sec
    };

    let mut body = v_flex()
        .id("visio-stencil-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px_2p5()
        .py_2()
        .gap_3()
        .child(
            v_flex()
                .gap_1p5()
                .child(section_title("vsdx.stencil.section.shapes"))
                .child(stencil_rows)
                .child(auto_connect_row),
        )
        .child(
            v_flex()
                .gap_1p5()
                .child(section_title("vsdx.stencil.section.cloud"))
                .child(cloud_rows),
        )
        .child(
            v_flex()
                .gap_1()
                .child(section_title("vsdx.stencil.section.connectors"))
                .child(connector_tools),
        )
        .child(
            v_flex()
                .gap_1()
                .child(section_title("vsdx.stencil.section.shape-data"))
                .child(shape_data_section),
        )
        .child(
            v_flex()
                .gap_1()
                .child(section_title("vsdx.stencil.section.colors"))
                .child(color_row),
        )
        .child(
            v_flex()
                .gap_1()
                .child(section_title("vsdx.stencil.section.templates"))
                .child(templates),
        )
        .child(
            v_flex()
                .gap_1()
                .child(section_title("vsdx.stencil.section.vssx"))
                .child(vssx_section),
        );

    #[cfg(target_family = "wasm")]
    {
        body = body.child(
            v_flex()
                .gap_1p5()
                .child(section_title("vsdx.stencil.section.icons"))
                .child(wasm_icons_section),
        );
    }

    #[cfg(not(target_family = "wasm"))]
    {
        body = body.child(
            v_flex()
                .gap_1p5()
                .child(section_title("vsdx.stencil.section.icons"))
                .child(svg_icons_section),
        );
    }

    v_flex()
        .id("visio-stencil-pane")
        .relative()
        .w(px(pane_w))
        .flex_shrink_0()
        .h_full()
        .bg(theme.sidebar)
        .border_r_1()
        .border_color(theme.sidebar_border)
        .child(header)
        .child(body)
        .into_any_element()
}

struct DraggedPreviewWrapper(String);

impl Render for DraggedPreviewWrapper {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        render_drag_preview(self.0.clone(), cx)
    }
}

/// Render an unobtrusive empty-canvas guide when a new Visio draft has no shapes yet.
///
/// The outer wrapper does not intercept pointer events so dragging on the canvas
/// with a shape/connector tool works as usual; only the quick-start template
/// buttons capture clicks.
pub(crate) fn render_empty_canvas_guide(editor: &BaseEditor, cx: &mut Context<BaseEditor>) -> Option<AnyElement> {
    if !editor.is_visio_draft() || !editor.slide().shapes.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let step_row = |num: &'static str, key: &'static str| {
        h_flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(20.))
                    .h(px(20.))
                    .rounded_full()
                    .bg(theme.accent)
                    .text_color(theme.primary)
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(num),
            )
            .child(div().text_xs().text_color(theme.muted_foreground).child(text(key)))
    };

    let action_btn = |id: &'static str, label_key: &'static str, tpl: StarterTemplate| {
        div()
            .id(id)
            .px_3()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(theme.primary)
            .bg(theme.accent)
            .hover(|s| s.opacity(0.9))
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.primary)
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                insert_starter_template(this, tpl, window, cx);
            }))
            .child(text(label_key))
    };

    Some(
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                v_flex()
                    .id("visio-empty-guide")
                    .max_w(px(380.))
                    .px_5()
                    .py_4()
                    .gap_2p5()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .shadow_sm()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(Icon::new(Material("draw")).size_5().text_color(theme.primary))
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(text("vsdx.guide.title"))),
                    )
                    .child(
                        v_flex()
                            .gap_1p5()
                            .child(step_row("1", "vsdx.guide.step1"))
                            .child(step_row("2", "vsdx.guide.step2"))
                            .child(step_row("3", "vsdx.guide.step3")),
                    )
                    .child(
                        h_flex()
                            .pt_1()
                            .gap_2()
                            .child(action_btn("visio-guide-basic-flow", "vsdx.template.basic-flow", StarterTemplate::BasicFlow))
                            .child(action_btn("visio-guide-decision-flow", "vsdx.template.decision-flow", StarterTemplate::DecisionFlow)),
                    ),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn stencils_only_use_vsdx_supported_presets() {
        for item in STENCILS {
            assert!(
                matches!(item.preset, "rect" | "roundRect" | "diamond" | "parallelogram" | "ellipse"),
                "stencil {} uses unsupported VSDX preset {}",
                item.id,
                item.preset
            );
        }
    }

    #[::core::prelude::v1::test]
    fn cardinal_and_ellipse_site_indices_match_vsdx() {
        assert_eq!(site_index("rect", StencilSide::Top), 0);
        assert_eq!(site_index("rect", StencilSide::Left), 1);
        assert_eq!(site_index("rect", StencilSide::Bottom), 2);
        assert_eq!(site_index("rect", StencilSide::Right), 3);

        assert_eq!(site_index("diamond", StencilSide::Top), 0);
        assert_eq!(site_index("diamond", StencilSide::Right), 3);

        assert_eq!(site_index("ellipse", StencilSide::Top), 0);
        assert_eq!(site_index("ellipse", StencilSide::Left), 2);
        assert_eq!(site_index("ellipse", StencilSide::Bottom), 4);
        assert_eq!(site_index("ellipse", StencilSide::Right), 6);
    }

    #[::core::prelude::v1::test]
    fn glued_arrow_connects_expected_sites() {
        let a = make_diagram_shape(
            ShapeId(1),
            "ellipse",
            EmuRect::new(0, 0, 1_000_000, 500_000),
            0x70ad47,
            "Start",
        );
        let b = make_diagram_shape(
            ShapeId(2),
            "rect",
            EmuRect::new(2_000_000, 0, 1_000_000, 500_000),
            0x4472c4,
            "Process",
        );
        let (line, glue) = make_glued_arrow(ShapeId(3), &a, StencilSide::Right, &b, StencilSide::Left);
        assert!(matches!(line.kind, ShapeKind::Line(_)));
        assert_eq!(glue.start, Some((1, 6)));
        assert_eq!(glue.end, Some((2, 1)));
    }

    #[::core::prelude::v1::test]
    fn cardinal_sites_snap_only_to_vsdx_cardinal_anchors_and_respect_exclusion() {
        let ellipse = make_diagram_shape(
            ShapeId(10),
            "ellipse",
            EmuRect::new(0, 0, 1_000_000, 1_000_000),
            0x70ad47,
            "Start",
        );
        let rect = make_diagram_shape(
            ShapeId(11),
            "rect",
            EmuRect::new(1_500_000, 0, 1_000_000, 1_000_000),
            0x4472c4,
            "Next",
        );
        let ellipse_sites: Vec<u32> = cardinal_sites_of(&ellipse).into_iter().map(|(i, _)| i).collect();
        assert_eq!(ellipse_sites, vec![0, 2, 4, 6]);

        let snap = nearest_cardinal_site([&ellipse, &rect], 980_000, 500_000, VISIO_SNAP_RADIUS, None);
        assert_eq!(snap, Some((10, 6, EmuPoint::new(1_000_000, 500_000))));

        let excluded = nearest_cardinal_site([&ellipse, &rect], 1_000_000, 500_000, VISIO_SNAP_RADIUS, Some(10));
        assert_eq!(excluded, None);
    }

    #[::core::prelude::v1::test]
    fn reroutes_around_obstacle_box() {
        let from_rect = EmuRect::new(0, 1_000_000, 1_000_000, 600_000);
        let to_rect = EmuRect::new(3_000_000, 1_000_000, 1_000_000, 600_000);
        // Obstacle sits directly between from_rect and to_rect.
        let obstacle = EmuRect::new(1_500_000, 900_000, 1_000_000, 800_000);
        let (fs, ts) = best_obstacle_avoiding_sides(from_rect, to_rect, &[obstacle]);
        assert_ne!((fs, ts), (StencilSide::Right, StencilSide::Left));
    }
}
