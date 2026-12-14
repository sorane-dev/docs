// SPDX-License-Identifier: AGPL-3.0-only
//! Parser, SVG renderer, Markdown summary, and native PPTX converter for Draw.io (`.drawio`/`.dio`) and Graphviz (`.dot`).

use std::collections::HashMap;

use roxmltree::Document;

use crate::format_util::escape_xml;
use crate::{Error, Opened};

#[derive(Debug, Clone)]
pub struct DiagramNode {
    pub id: String,
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub fill: u32,
    pub stroke: u32,
}

#[derive(Debug, Clone)]
pub struct DiagramEdge {
    pub source: String,
    pub target: String,
    pub label: String,
}

#[derive(Debug, Clone)]
pub struct DiagramSummary {
    pub format_label: &'static str,
    pub title: String,
    pub nodes: Vec<DiagramNode>,
    pub edges: Vec<DiagramEdge>,
}

pub fn is_drawio(data: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&data[..data.len().min(4096)]);
    head.contains("<mxfile") || head.contains("<mxGraphModel")
}

pub fn is_dot(data: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&data[..data.len().min(2048)]);
    let trimmed = head.trim_start();
    if trimmed.starts_with('<') || trimmed.starts_with("PK") {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    (lower.starts_with("digraph ")
        || lower.starts_with("graph ")
        || lower.starts_with("strict digraph ")
        || lower.starts_with("strict graph ")
        || lower.contains("\ndigraph ")
        || lower.contains("\ngraph "))
        && lower.contains('{')
        && (lower.contains("->") || lower.contains("--"))
}

pub fn is_diagram(data: &[u8]) -> bool {
    is_drawio(data) || is_dot(data)
}

fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_drawio(data: &[u8]) -> Result<DiagramSummary, Error> {
    let text = std::str::from_utf8(data).map_err(|_| Error::new("Draw.io XML is not valid UTF-8"))?;
    let doc = Document::parse(text).map_err(|e| Error::new(format!("Invalid Draw.io XML: {e}")))?;

    let mut title = String::new();
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut auto_idx = 0usize;

    for node in doc.descendants().filter(|n| n.is_element()) {
        let tag = node.tag_name().name();
        if tag == "diagram"
            && title.is_empty()
            && let Some(name) = node.attribute("name").filter(|s| !s.trim().is_empty())
        {
            title = name.trim().to_string();
        }
        if tag == "mxCell" {
            let id = node.attribute("id").unwrap_or("").to_string();
            let value = strip_html_tags(node.attribute("value").unwrap_or(""));
            let is_edge = node.attribute("edge") == Some("1");
            let is_vertex = node.attribute("vertex") == Some("1");

            if is_edge {
                let source = node.attribute("source").unwrap_or("").to_string();
                let target = node.attribute("target").unwrap_or("").to_string();
                if !source.is_empty() && !target.is_empty() {
                    edges.push(DiagramEdge {
                        source,
                        target,
                        label: value,
                    });
                }
            } else if is_vertex || (!value.is_empty() && id != "0" && id != "1") {
                let mut x: f64 = (auto_idx % 4) as f64 * 180.0 + 40.0;
                let mut y: f64 = (auto_idx / 4) as f64 * 100.0 + 40.0;
                let mut w: f64 = 140.0;
                let mut h: f64 = 56.0;
                if let Some(geom) = node
                    .children()
                    .find(|c| c.is_element() && c.tag_name().name() == "mxGeometry")
                {
                    x = geom.attribute("x").and_then(|v| v.parse().ok()).unwrap_or(x);
                    y = geom.attribute("y").and_then(|v| v.parse().ok()).unwrap_or(y);
                    w = geom.attribute("width").and_then(|v| v.parse().ok()).unwrap_or(w);
                    h = geom.attribute("height").and_then(|v| v.parse().ok()).unwrap_or(h);
                }
                auto_idx += 1;
                nodes.push(DiagramNode {
                    id: if id.is_empty() {
                        format!("n{auto_idx}")
                    } else {
                        id
                    },
                    label: if value.is_empty() {
                        format!("Node {auto_idx}")
                    } else {
                        value
                    },
                    x,
                    y,
                    w: w.max(40.0),
                    h: h.max(24.0),
                    fill: 0xEFF6FF,
                    stroke: 0x2563EB,
                });
            }
        }
    }

    if title.is_empty() {
        title = "Draw.io Diagram".to_string();
    }
    Ok(DiagramSummary {
        format_label: "Draw.io Diagram (.drawio)",
        title,
        nodes,
        edges,
    })
}

fn clean_dot_ident(s: &str) -> String {
    s.trim()
        .trim_matches('"')
        .trim_matches('\'')
        .split('[')
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches('"')
        .to_string()
}

fn extract_dot_label(attr_part: &str) -> Option<String> {
    let idx = attr_part.find("label")?;
    let rest = &attr_part[idx + 5..];
    let eq = rest.find('=')?;
    let after = rest[eq + 1..].trim_start();
    if let Some(quoted) = after.strip_prefix('"') {
        let end = quoted.find('"')?;
        Some(quoted[..end].to_string())
    } else {
        let end = after.find([',', ']']).unwrap_or(after.len());
        Some(after[..end].trim().to_string())
    }
}

fn parse_dot(data: &[u8]) -> Result<DiagramSummary, Error> {
    let text = std::str::from_utf8(data).map_err(|_| Error::new("Graphviz DOT is not valid UTF-8"))?;
    let mut title = String::new();
    let mut node_map: HashMap<String, usize> = HashMap::new();
    let mut nodes: Vec<DiagramNode> = Vec::new();
    let mut edges: Vec<DiagramEdge> = Vec::new();

    let mut ensure_node = |id: &str, label: Option<String>| {
        if id.is_empty() {
            return;
        }
        if let Some(&idx) = node_map.get(id) {
            if let Some(lbl) = label
                && !lbl.is_empty()
            {
                nodes[idx].label = lbl;
            }
            return;
        }
        let idx = nodes.len();
        let x = (idx % 4) as f64 * 190.0 + 40.0;
        let y = (idx / 4) as f64 * 110.0 + 40.0;
        node_map.insert(id.to_string(), idx);
        nodes.push(DiagramNode {
            id: id.to_string(),
            label: label.unwrap_or_else(|| id.to_string()),
            x,
            y,
            w: 145.0,
            h: 52.0,
            fill: 0xF0FDF4,
            stroke: 0x16A34A,
        });
    };

    for raw_line in text.lines() {
        let line = raw_line.split("//").next().unwrap_or("").trim().trim_end_matches(';').trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("/*") {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if (lower.starts_with("digraph ") || lower.starts_with("graph ")) && title.is_empty() {
            let name = line
                .split_whitespace()
                .nth(1)
                .unwrap_or("Graph")
                .trim_matches('{')
                .trim_matches('"');
            if !name.is_empty() {
                title = name.to_string();
            }
            continue;
        }
        if lower == "}"
            || lower.starts_with("node ")
            || lower.starts_with("edge ")
            || lower.starts_with("rankdir")
            || lower.starts_with("subgraph ")
        {
            continue;
        }

        let op = if line.contains("->") {
            Some("->")
        } else if line.contains("--") {
            Some("--")
        } else {
            None
        };
        if let Some(sep) = op {
            let (edge_part, attr_part) = match line.find('[') {
                Some(i) => (&line[..i], &line[i..]),
                None => (line, ""),
            };
            let edge_label = extract_dot_label(attr_part).unwrap_or_default();
            let parts: Vec<&str> = edge_part.split(sep).collect();
            for win in parts.windows(2) {
                let s = clean_dot_ident(win[0]);
                let t = clean_dot_ident(win[1]);
                if !s.is_empty() && !t.is_empty() {
                    ensure_node(&s, None);
                    ensure_node(&t, None);
                    edges.push(DiagramEdge {
                        source: s,
                        target: t,
                        label: edge_label.clone(),
                    });
                }
            }
        } else if let Some(i) = line.find('[') {
            let id = clean_dot_ident(&line[..i]);
            let lbl = extract_dot_label(&line[i..]);
            ensure_node(&id, lbl);
        }
    }

    if title.is_empty() {
        title = "Graphviz DOT Graph".to_string();
    }
    Ok(DiagramSummary {
        format_label: "Graphviz DOT (.dot)",
        title,
        nodes,
        edges,
    })
}

pub fn inspect_diagram(data: &[u8]) -> Result<DiagramSummary, Error> {
    if is_drawio(data) {
        parse_drawio(data)
    } else if is_dot(data) {
        parse_dot(data)
    } else {
        Err(Error::new("Unsupported diagram format (expected .drawio or .dot)"))
    }
}

pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let s = inspect_diagram(data)?;
    if s.nodes.is_empty() {
        return Ok(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string());
    }

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut by_id: HashMap<&str, &DiagramNode> = HashMap::new();
    for n in &s.nodes {
        min_x = min_x.min(n.x);
        min_y = min_y.min(n.y);
        max_x = max_x.max(n.x + n.w);
        max_y = max_y.max(n.y + n.h);
        by_id.insert(n.id.as_str(), n);
    }
    let dx = (max_x - min_x).max(1.0);
    let dy = (max_y - min_y).max(1.0);
    let vw = 880.0;
    let vh = 560.0;
    let header_h = 44.0;
    let scale = ((vw - 60.0) / dx).min((vh - header_h - 48.0) / dy);
    let ox = (vw - dx * scale) * 0.5;
    let oy = header_h + (vh - header_h - dy * scale) * 0.5;

    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {vw:.1} {vh:.1}\" width=\"{vw:.0}\" height=\"{vh:.0}\">\n\
         <defs><marker id=\"arr\" viewBox=\"0 0 10 10\" refX=\"9\" refY=\"5\" markerWidth=\"6\" markerHeight=\"6\" orient=\"auto-start-reverse\"><path d=\"M 0 1 L 10 5 L 0 9 z\" fill=\"#475569\"/></marker></defs>\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#f8fafc\"/>\n\
         <rect x=\"0\" y=\"0\" width=\"{vw:.1}\" height=\"36\" fill=\"#0f172a\"/>\n\
         <text x=\"14\" y=\"23\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\" fill=\"#f8fafc\">[Diagram] {} ({} ノード / {} エッジ)</text>\n",
        escape_xml(&s.title),
        s.nodes.len(),
        s.edges.len()
    );

    for e in &s.edges {
        if let (Some(src), Some(dst)) = (by_id.get(e.source.as_str()), by_id.get(e.target.as_str())) {
            let x1 = ox + (src.x + src.w * 0.5 - min_x) * scale;
            let y1 = oy + (src.y + src.h * 0.5 - min_y) * scale;
            let x2 = ox + (dst.x + dst.w * 0.5 - min_x) * scale;
            let y2 = oy + (dst.y + dst.h * 0.5 - min_y) * scale;
            out.push_str(&format!(
                "<line x1=\"{x1:.1}\" y1=\"{y1:.1}\" x2=\"{x2:.1}\" y2=\"{y2:.1}\" stroke=\"#475569\" stroke-width=\"1.4\" marker-end=\"url(#arr)\"/>\n"
            ));
            if !e.label.is_empty() {
                let mx = (x1 + x2) * 0.5;
                let my = (y1 + y2) * 0.5 - 4.0;
                out.push_str(&format!(
                    "<text x=\"{mx:.1}\" y=\"{my:.1}\" font-family=\"sans-serif\" font-size=\"10\" text-anchor=\"middle\" fill=\"#475569\">{}</text>\n",
                    escape_xml(&e.label)
                ));
            }
        }
    }

    for n in &s.nodes {
        let sx = ox + (n.x - min_x) * scale;
        let sy = oy + (n.y - min_y) * scale;
        let sw = (n.w * scale).max(24.0);
        let sh = (n.h * scale).max(18.0);
        let snippet: String = n.label.chars().take(28).collect();
        out.push_str(&format!(
            "<rect x=\"{sx:.1}\" y=\"{sy:.1}\" width=\"{sw:.1}\" height=\"{sh:.1}\" rx=\"6\" fill=\"#{:06x}\" stroke=\"#{:06x}\" stroke-width=\"1.5\"/>\n\
             <text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"11\" text-anchor=\"middle\" fill=\"#0f172a\">{}</text>\n",
            n.fill,
            n.stroke,
            sx + sw * 0.5,
            sy + sh * 0.5 + 4.0,
            escape_xml(&snippet)
        ));
    }
    out.push_str("</svg>\n");
    Ok(out)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let s = inspect_diagram(data)?;
    let mut out = format!("# {}\n\n", s.title);
    out.push_str("| 項目 | 内容 |\n| --- | --- |\n");
    out.push_str(&format!("| 形式 | {} |\n", s.format_label));
    out.push_str(&format!("| ノード数 | {} |\n", s.nodes.len()));
    out.push_str(&format!("| エッジ数 | {} |\n\n", s.edges.len()));

    if !s.nodes.is_empty() {
        out.push_str("## ノード一覧\n\n| ID | ラベル |\n| --- | --- |\n");
        for n in s.nodes.iter().take(100) {
            out.push_str(&format!("| `{}` | {} |\n", n.id, n.label.replace('|', "\\|")));
        }
        out.push('\n');
    }
    if !s.edges.is_empty() {
        out.push_str("## 接続関係\n\n| 始点 | 終点 | ラベル |\n| --- | --- | --- |\n");
        for e in s.edges.iter().take(100) {
            out.push_str(&format!(
                "| `{}` | `{}` | {} |\n",
                e.source,
                e.target,
                e.label.replace('|', "\\|")
            ));
        }
    }
    Ok(out)
}

pub fn open_presentation(data: &[u8]) -> Result<Opened, Error> {
    use ibis_doc_model::{
        AutoShape, Color, EmuRect, Fill, Geometry, Rgb, Shape, ShapeId, ShapeKind, Stroke,
        TextBody, TextStyle,
    };

    let s = inspect_diagram(data)?;
    let md_notes = to_markdown(data).ok();
    if s.nodes.is_empty() {
        let svg = to_svg(data)?;
        return crate::format_util::svg_to_presentation(&svg, md_notes);
    }

    let mut opened = crate::save::open(crate::blank::blank_file(crate::Kind::Presentation)?)?;
    let slide_size = opened.presentation.slide_size;

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for n in &s.nodes {
        min_x = min_x.min(n.x);
        min_y = min_y.min(n.y);
        max_x = max_x.max(n.x + n.w);
        max_y = max_y.max(n.y + n.h);
    }
    let dx = (max_x - min_x).max(1.0);
    let dy = (max_y - min_y).max(1.0);
    let pad = 320_000.0;
    let scale = ((slide_size.width as f64 - pad * 2.0) / dx)
        .min((slide_size.height as f64 - pad * 2.0) / dy);
    let ox = (slide_size.width as f64 - dx * scale) * 0.5;
    let oy = (slide_size.height as f64 - dy * scale) * 0.5;

    let mut shapes = Vec::new();
    for (idx, n) in s.nodes.iter().enumerate() {
        let mut tb = TextBody::plain(&n.label, TextStyle::default());
        tb.wrap = true;
        shapes.push(Shape {
            id: ShapeId(1000 + idx as u64),
            frame: EmuRect {
                x: (ox + (n.x - min_x) * scale).round() as i64,
                y: (oy + (n.y - min_y) * scale).round() as i64,
                width: (n.w * scale).round().max(100_000.0) as i64,
                height: (n.h * scale).round().max(60_000.0) as i64,
            },
            rotation: 0,
            flip_h: false,
            flip_v: false,
            kind: ShapeKind::Auto(AutoShape {
                geometry: Geometry::RoundRect { radius: 12000 },
                fill: Fill::Solid(Color::opaque(Rgb(n.fill))),
                stroke: Some(Stroke::solid(Color::opaque(Rgb(n.stroke)), 12700)),
                text: Some(tb),
                text_box_pictures: Vec::new(),
                tilt: None,
                shadow: None,
                glow: None,
                inner_shadow: None,
                soft_edge: None,
                reflection: None,
                bevel: None,
                text_box: false,
            }),
            floating: None,
        });
    }

    if let Some(slide) = opened.presentation.slides.first_mut() {
        slide.shapes = shapes;
        if let Some(md) = md_notes {
            slide.notes = md;
        }
    }
    Ok(opened)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_drawio_and_dot_to_svg_markdown_and_pptx() {
        let drawio = br#"<mxfile><diagram name="AuthFlow"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/><mxCell id="2" value="Client" vertex="1" parent="1"><mxGeometry x="20" y="20" width="120" height="50" as="geometry"/></mxCell><mxCell id="3" value="API Gateway" vertex="1" parent="1"><mxGeometry x="220" y="20" width="140" height="50" as="geometry"/></mxCell><mxCell id="4" value="HTTPS" edge="1" source="2" target="3" parent="1"/></root></mxGraphModel></diagram></mxfile>"#;
        assert!(is_drawio(drawio));
        let svg = to_svg(drawio).expect("drawio svg");
        assert!(svg.contains("API Gateway"));
        assert!(svg.contains("HTTPS"));
        let opened = open_presentation(drawio).expect("drawio pptx");
        assert_eq!(opened.presentation.slides[0].shapes.len(), 2);

        let dot = b"digraph SystemArch {\n  Web [label=\"Web Front\"];\n  Web -> DB [label=\"SQL\"];\n}\n";
        assert!(is_dot(dot));
        let md = to_markdown(dot).expect("dot md");
        assert!(md.contains("Web Front"));
        assert!(md.contains("SQL"));
    }
}
