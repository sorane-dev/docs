// SPDX-License-Identifier: AGPL-3.0-only

//! Static BPMN 2.0 previews and conversion from Markdown-authored YAML.
use std::collections::HashMap;
use std::fmt::Write as _;

use roxmltree::{Document, Node};

use crate::Error;
use crate::format_util::escape_xml;

mod yaml;
mod layout;
pub use yaml::{yaml_markdown_to_xml, yaml_to_xml};

pub(crate) const XML_MARKER: &str = "__bpmn__";
pub(crate) const YAML_MARKER: &str = "__bpmn_yaml__";

pub(crate) fn source_fence(marker: &str) -> Option<&'static str> {
    match marker {
        XML_MARKER => Some("bpmn"),
        YAML_MARKER => Some("bpmn-yaml"),
        _ => None,
    }
}

const MODEL: &str = "http://www.omg.org/spec/BPMN/20100524/MODEL";
const BPMN_DI: &str = "http://www.omg.org/spec/BPMN/20100524/DI";
const DI: &str = "http://www.omg.org/spec/DD/20100524/DI";
const DC: &str = "http://www.omg.org/spec/DD/20100524/DC";
const MAX_COORDINATE: f64 = 1_000_000.0;
const LABEL_FONT_SIZE: f64 = 14.0;
const LABEL_LINE_HEIGHT: f64 = 16.0;
const HORIZONTAL_LANE_HEADER_WIDTH: f64 = 28.0;

type Element<'a, 'input> = Node<'a, 'input>;

#[derive(Clone, Copy)]
struct Bounds {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Bounds {
    fn center(self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

fn source(data: &[u8]) -> Result<&str, Error> {
    std::str::from_utf8(data).map_err(|_| Error::new("BPMN XML must be UTF-8"))
}

fn parse(data: &[u8]) -> Result<Document<'_>, Error> {
    let doc = Document::parse(source(data)?)
        .map_err(|err| Error::new(format!("Invalid BPMN XML: {err}")))?;
    if !doc.root_element().has_tag_name((MODEL, "definitions")) {
        return Err(Error::new("BPMN definitions element expected"));
    }
    Ok(doc)
}

pub fn is_bpmn(data: &[u8]) -> bool {
    // Most format probes run on unrelated binary files. Check for the namespace
    // first, then verify the XML root before claiming the file.
    data[..data.len().min(64 * 1024)]
        .windows(MODEL.len())
        .any(|window| window == MODEL.as_bytes())
        && parse(data).is_ok()
}

fn child<'a, 'input>(
    node: Element<'a, 'input>,
    ns: &str,
    tag: &str,
) -> Option<Element<'a, 'input>> {
    node.children().find(|entry| entry.has_tag_name((ns, tag)))
}

fn number(node: Element<'_, '_>, name: &str) -> Result<f64, Error> {
    node.attribute(name)
        .and_then(|raw| raw.parse::<f64>().ok())
        .filter(|&value| value.is_finite() && value.abs() <= MAX_COORDINATE)
        .ok_or_else(|| Error::new(format!("Invalid BPMN DI coordinate: {name}")))
}

fn bounds(node: Element<'_, '_>) -> Result<Bounds, Error> {
    let rect = child(node, DC, "Bounds").ok_or_else(|| Error::new("Missing BPMN DI bounds"))?;
    let result = Bounds {
        x: number(rect, "x")?,
        y: number(rect, "y")?,
        w: number(rect, "width")?,
        h: number(rect, "height")?,
    };
    if result.w <= 0.0 || result.h <= 0.0 {
        return Err(Error::new(
            "BPMN DI bounds must have positive width and height",
        ));
    }
    Ok(result)
}

struct Extent {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Default for Extent {
    fn default() -> Self {
        Self {
            left: f64::INFINITY,
            top: f64::INFINITY,
            right: f64::NEG_INFINITY,
            bottom: f64::NEG_INFINITY,
        }
    }
}

impl Extent {
    fn include(&mut self, x: f64, y: f64) {
        self.left = self.left.min(x);
        self.top = self.top.min(y);
        self.right = self.right.max(x);
        self.bottom = self.bottom.max(y);
    }

    fn include_box(&mut self, rect: Bounds) {
        self.include(rect.x, rect.y);
        self.include(rect.x + rect.w, rect.y + rect.h);
    }
}

fn label(out: &mut String, name: &str, x: f64, y: f64) {
    let line_count = name.lines().count();
    for (index, line) in name.lines().enumerate() {
        let dy = (index as f64 - (line_count as f64 - 1.0) / 2.0) * LABEL_LINE_HEIGHT;
        let _ = write!(
            out,
            r##"<text x="{x:.2}" y="{:.2}" fill="#172c43" stroke="none" font-family="sans-serif" font-size="{LABEL_FONT_SIZE}" text-anchor="middle" dominant-baseline="middle">{}</text>"##,
            y + dy,
            escape_xml(line)
        );
    }
}

fn shape(
    out: &mut String,
    model: Element<'_, '_>,
    rect: Bounds,
    label_at: Option<Bounds>,
    horizontal: bool,
) {
    let Bounds { x, y, w, h } = rect;
    let (cx, cy) = rect.center();
    let tag = model.tag_name().name();
    let name = model
        .attribute("name")
        .or_else(|| child(model, MODEL, "text").and_then(|node| node.text()))
        .unwrap_or_default();
    let mut external = false;
    let mut label_center = label_at.map(Bounds::center).unwrap_or((cx, cy));
    match tag {
        "participant" | "lane" => {
            let fill = if tag == "participant" {
                "#f2f6fa"
            } else {
                "#f9fbfd"
            };
            let _ = write!(
                out,
                r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{fill}"/>"#
            );
            if !horizontal {
                if h >= 50.0 {
                    let _ = write!(out, r#"<path d="M{x} {}h{w}"/>"#, y + 26.0);
                    label_center = (cx, y + 13.0);
                }
            } else if h >= name.chars().count() as f64 * 14.0 + 8.0 {
                let column = x + HORIZONTAL_LANE_HEADER_WIDTH / 2.0;
                let _ = write!(
                    out,
                    r#"<path d="M{} {y}v{h}"/><g transform="rotate(-90 {column} {cy})">"#,
                    x + HORIZONTAL_LANE_HEADER_WIDTH
                );
                label(out, name, column, cy);
                out.push_str("</g>");
                return;
            }
        }
        event if event.ends_with("Event") => {
            let radius = w.min(h) / 2.0;
            let stroke = if event == "endEvent" { 3.0 } else { 1.35 };
            let _ = write!(
                out,
                r#"<circle cx="{cx}" cy="{cy}" r="{radius}" stroke-width="{stroke}"/>"#
            );
            if (event.starts_with("intermediate") || event == "boundaryEvent") && radius > 4.0 {
                let _ = write!(
                    out,
                    r#"<circle cx="{cx}" cy="{cy}" r="{}" fill="none"/>"#,
                    radius - 4.0
                );
            }
            if child(model, MODEL, "messageEventDefinition").is_some() {
                let _ = write!(
                    out,
                    r#"<path d="M{} {}h16v10h-16z m0 0 8 6 8-6" fill="none"/>"#,
                    cx - 8.0,
                    cy - 5.0
                );
            } else if child(model, MODEL, "linkEventDefinition").is_some() {
                label(out, "→", cx, cy);
            } else if child(model, MODEL, "timerEventDefinition").is_some() {
                let r = radius * 0.57;
                let _ = write!(
                    out,
                    r#"<circle cx="{cx}" cy="{cy}" r="{r}" fill="none"/><path d="M{cx} {}V{cy}h{}" fill="none"/>"#,
                    cy - r * 0.7,
                    r * 0.6
                );
            }
            external = true;
        }
        gateway if gateway.ends_with("Gateway") => {
            let _ = write!(
                out,
                r#"<path d="M{cx} {y} {} {cy} {cx} {} {x} {cy}z"/>"#,
                x + w,
                y + h
            );
            let mark = match gateway {
                "exclusiveGateway" => "×",
                "parallelGateway" => "+",
                "inclusiveGateway" => "○",
                "eventBasedGateway" => "◇",
                "complexGateway" => "✱",
                _ => "",
            };
            label(out, mark, cx, cy);
            external = true;
        }
        "dataStoreReference" => {
            let cap = 7.0_f64.min(h / 4.0);
            let _ = write!(
                out,
                r#"<path d="M{x} {}q{} {} {w} 0v{}q{} {} {} 0z M{x} {}q{} {} {w} 0"/>"#,
                y + cap,
                w / 2.0,
                -2.0 * cap,
                h - 2.0 * cap,
                -w / 2.0,
                2.0 * cap,
                -w,
                y + cap,
                w / 2.0,
                2.0 * cap
            );
            external = true;
        }
        "dataObjectReference" | "dataObject" => {
            let fold = w.min(h) / 4.0;
            let _ = write!(
                out,
                r#"<path d="M{x} {y}h{}l{fold} {fold}v{}h{}z m{} 0v{fold}h{fold}"/>"#,
                w - fold,
                h - fold,
                -w,
                w - fold
            );
            external = true;
        }
        "textAnnotation" => {
            let _ = write!(out, r#"<path d="M{} {y}h-8v{h}h8" fill="none"/>"#, x + 8.0);
        }
        _ => {
            let _ = write!(
                out,
                r##"<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="8" fill="#eaf3ff"/>"##
            );
            if label_at.is_none() && (tag == "task" || tag.ends_with("Task")) {
                let width = (w - 12.0).max(14.0) as f32;
                let max_lines = ((h - 8.0) / 16.0).floor().max(1.0) as usize;
                let mut lines: Vec<_> = name
                    .lines()
                    .flat_map(|line| crate::mermaid::wrap_piece(line, width, 14.0))
                    .take(max_lines.saturating_add(1))
                    .collect();
                let truncated = lines.len() > max_lines;
                if truncated {
                    lines.truncate(max_lines);
                    lines[max_lines - 1] = "…".to_owned();
                    let _ = write!(out, "<g><title>{}</title>", escape_xml(name));
                }
                label(out, &lines.join("\n"), cx, cy);
                if truncated {
                    out.push_str("</g>");
                }
                return;
            }
        }
    }
    if external && label_at.is_none() {
        label_center = (cx, y + h + 13.0);
    }
    label(out, name, label_center.0, label_center.1);
}

fn edge(out: &mut String, model: Element<'_, '_>, points: &[(f64, f64)], label_at: Option<Bounds>) {
    let tag = model.tag_name().name();
    let (dash, marker) = match tag {
        "sequenceFlow" => ("", "bpmn-solid"),
        "messageFlow" => ("7 4", "bpmn-open"),
        _ if model.attribute("associationDirection") == Some("One")
            || matches!(tag, "dataInputAssociation" | "dataOutputAssociation") =>
        {
            ("2 4", "bpmn-open")
        }
        _ => ("2 4", ""),
    };
    out.push_str(r#"<polyline fill="none" points=""#);
    for &(x, y) in points {
        let _ = write!(out, "{x:.2},{y:.2} ");
    }
    out.push('"');
    if !dash.is_empty() {
        let _ = write!(out, r#" stroke-dasharray="{dash}""#);
    }
    if !marker.is_empty() {
        let _ = write!(out, r#" marker-end="url(#{marker})""#);
    }
    out.push_str("/>");
    let (x, y) = label_at.map(Bounds::center).unwrap_or_else(|| {
        let i = (points.len() - 1) / 2;
        let (x1, y1) = points[i];
        let (x2, y2) = points[i + 1];
        ((x1 + x2) / 2.0, (y1 + y2) / 2.0 - 9.0)
    });
    label(out, model.attribute("name").unwrap_or_default(), x, y);
}

pub(crate) fn render(data: &[u8]) -> Result<(String, u32, u32), Error> {
    let doc = parse(data)?;
    let root = doc.root_element();
    let diagram = child(root, BPMN_DI, "BPMNDiagram")
        .ok_or_else(|| Error::new("BPMN diagram layout (BPMN DI) is missing"))?;
    let plane =
        child(diagram, BPMN_DI, "BPMNPlane").ok_or_else(|| Error::new("Missing BPMN plane"))?;
    let mut models = HashMap::new();
    for node in root
        .descendants()
        .filter(|node| node.tag_name().namespace() == Some(MODEL))
    {
        if let Some(id) = node.attribute("id")
            && models.insert(id, node).is_some()
        {
            return Err(Error::new(format!("Duplicate BPMN element ID: {id}")));
        }
    }
    let mut area = Extent::default();
    let mut pools = String::new();
    let mut lanes = String::new();
    let mut shapes = String::new();
    let mut edges = String::new();
    for entry in plane
        .children()
        .filter(|n| n.tag_name().namespace() == Some(BPMN_DI))
    {
        let tag = entry.tag_name().name();
        if !matches!(tag, "BPMNShape" | "BPMNEdge") {
            continue;
        }
        let id = entry.attribute("bpmnElement").unwrap_or_default();
        let model = models
            .get(id)
            .copied()
            .ok_or_else(|| Error::new(format!("Unknown BPMN DI reference: {id}")))?;
        let label_at = child(entry, BPMN_DI, "BPMNLabel")
            .filter(|label| child(*label, DC, "Bounds").is_some())
            .map(bounds)
            .transpose()?;
        if let Some(label_at) = label_at {
            area.include_box(label_at);
        }
        if tag == "BPMNShape" {
            let rect = bounds(entry)?;
            area.include_box(rect);
            let layer = match model.tag_name().name() {
                "participant" => &mut pools,
                "lane" => &mut lanes,
                _ => &mut shapes,
            };
            shape(
                layer,
                model,
                rect,
                label_at,
                entry.attribute("isHorizontal") != Some("false"),
            );
        } else {
            let points = entry
                .children()
                .filter(|node| node.has_tag_name((DI, "waypoint")))
                .map(|node| Ok((number(node, "x")?, number(node, "y")?)))
                .collect::<Result<Vec<_>, Error>>()?;
            if points.len() < 2 {
                return Err(Error::new("BPMN edge needs at least two waypoints"));
            }
            for &(x, y) in &points {
                area.include(x, y);
            }
            edge(&mut edges, model, &points, label_at);
        }
    }
    if shapes.is_empty() && pools.is_empty() && lanes.is_empty() {
        return Err(Error::new("BPMN diagram has no shapes"));
    }
    let x = area.left - 24.0;
    let y = area.top - 24.0;
    let view_w = (area.right - x + 24.0).ceil();
    let view_h = (area.bottom - y + 30.0).ceil();
    let scale = (4_096.0 / view_w.max(view_h)).min(1.0);
    let width = (view_w * scale).ceil() as u32;
    let height = (view_h * scale).ceil() as u32;
    let title = escape_xml(diagram.attribute("name").unwrap_or("BPMN 2.0"));
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{x:.2} {y:.2} {view_w:.2} {view_h:.2}" width="{width}" height="{height}" role="img">
<title>{title}</title>
<defs>
<marker id="bpmn-solid" markerWidth="8" markerHeight="8" refX="7" refY="4" orient="auto"><path d="M1 1L7 4 1 7z" fill="#354257"/></marker>
<marker id="bpmn-open" markerWidth="8" markerHeight="8" refX="7" refY="4" orient="auto"><path d="M1 1L7 4 1 7" fill="none" stroke="#354257"/></marker>
</defs>
<g fill="#fff" stroke="#354257" stroke-width="1.35">{pools}{lanes}{edges}{shapes}</g></svg>"##
    );
    Ok((svg, width, height))
}

pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    render(data).map(|(svg, _, _)| svg)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    parse(data)?;
    let mut markdown = String::new();
    crate::markdown::write_named_fence("bpmn", source(data)?, &mut markdown);
    Ok(markdown)
}
