//! Adobe InDesign Markup Language (`.idml`) inspector, spread layout SVG renderer, and Markdown exporter.

use std::collections::{BTreeSet, HashMap, HashSet};

use roxmltree::{Document, Node};

use crate::{Error, zip::Archive};

/// The most one part (`designmap.xml`, a spread or a story) may expand to, and all of them together: a package of a few
/// hundred KB could otherwise expand to gigabytes (each entry may declare up to 4 GiB).
const MAX_PART_BYTES: usize = 32 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 256 * 1024 * 1024;

/// The part `name`, counted against `remaining` (the bytes all parts may still expand to).
fn read_part(archive: &Archive<'_>, name: &str, remaining: &mut usize) -> Result<Option<Vec<u8>>, Error> {
    let bytes = archive.read_bounded(name, MAX_PART_BYTES.min(*remaining))?;
    if let Some(b) = &bytes {
        *remaining -= b.len();
    }
    Ok(bytes)
}

#[derive(Debug, Clone, PartialEq)]
pub struct IdmlPageBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub margin_top: f64,
    pub margin_bottom: f64,
    pub margin_left: f64,
    pub margin_right: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IdmlFrameBox {
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub parent_story: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IdmlSpreadLayout {
    pub name: String,
    pub pages: Vec<IdmlPageBox>,
    pub frames: Vec<IdmlFrameBox>,
}

/// Summary of an Adobe InDesign IDML package.
#[derive(Debug, Clone, PartialEq)]
pub struct IdmlSummary {
    pub document_name: String,
    pub dom_version: String,
    pub spread_count: usize,
    pub master_spread_count: usize,
    pub layer_count: usize,
    pub story_count: usize,
    pub stories: Vec<(String, String)>,
    pub spreads: Vec<IdmlSpreadLayout>,
}

/// Returns true when `data` is a ZIP package containing Adobe IDML markers
/// (`mimetype` == `application/vnd.adobe.indesign-idml-package` or `designmap.xml`).
pub fn is_idml(data: &[u8]) -> bool {
    if !data.starts_with(b"PK\x03\x04") {
        return false;
    }
    let Ok(archive) = Archive::new(data) else {
        return false;
    };
    if let Ok(Some(mime_bytes)) = archive.read_bounded("mimetype", 256) {
        if let Ok(mime) = std::str::from_utf8(&mime_bytes) {
            if mime.trim() == "application/vnd.adobe.indesign-idml-package" {
                return true;
            }
        }
    }
    archive.contains("designmap.xml")
}

/// Inspects an IDML ZIP package, parsing `designmap.xml`, `Spreads/Spread_*.xml`, and `Stories/Story_*.xml`.
pub fn inspect_idml(data: &[u8]) -> Result<IdmlSummary, Error> {
    if !is_idml(data) {
        return Err(Error::new("Not an Adobe InDesign IDML package"));
    }

    let archive = Archive::new(data)?;
    let mut summary = IdmlSummary {
        document_name: String::new(),
        dom_version: String::new(),
        spread_count: 0,
        master_spread_count: 0,
        layer_count: 0,
        story_count: 0,
        stories: Vec::new(),
        spreads: Vec::new(),
    };

    let mut story_order: Vec<String> = Vec::new();
    let mut spread_order: Vec<String> = Vec::new();
    // What is already in the orders (a list could otherwise be searched once per entry: quadratic in the entries).
    let mut seen_stories: HashSet<String> = HashSet::new();
    let mut seen_spreads: HashSet<String> = HashSet::new();
    let mut remaining = MAX_TOTAL_BYTES;

    if let Some(designmap_bytes) = read_part(&archive, "designmap.xml", &mut remaining)? {
        let designmap_xml = std::str::from_utf8(&designmap_bytes)
            .map_err(|_| Error::new("designmap.xml is not valid UTF-8"))?;
        let doc = Document::parse(designmap_xml).map_err(|e| Error::xml("designmap.xml", e))?;
        let root = doc.root_element();

        summary.document_name = root.attribute("Name").unwrap_or("").trim().to_string();
        summary.dom_version = root.attribute("DOMVersion").unwrap_or("").trim().to_string();

        if let Some(list) = root.attribute("StoryList") {
            for id in list.split_whitespace() {
                let path = format!("Stories/Story_{id}.xml");
                if seen_stories.insert(path.clone()) {
                    story_order.push(path);
                }
            }
        }

        for node in doc.descendants().filter(|n| n.is_element()) {
            match node.tag_name().name() {
                "Spread" => {
                    summary.spread_count += 1;
                    if let Some(src) = node.attribute("src") {
                        if seen_spreads.insert(src.to_string()) {
                            spread_order.push(src.to_string());
                        }
                    }
                }
                "MasterSpread" => summary.master_spread_count += 1,
                "Layer" => summary.layer_count += 1,
                "Story" => {
                    if let Some(src) = node.attribute("src") {
                        if seen_stories.insert(src.to_string()) {
                            story_order.push(src.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let archive_names = archive.names();
    let mut all_story_paths: BTreeSet<String> = archive_names
        .iter()
        .filter(|name| name.starts_with("Stories/") && name.ends_with(".xml"))
        .cloned()
        .collect();
    let mut all_spread_paths: BTreeSet<String> = archive_names
        .iter()
        .filter(|name| name.starts_with("Spreads/") && name.ends_with(".xml"))
        .cloned()
        .collect();

    if summary.spread_count == 0 {
        summary.spread_count = all_spread_paths.len();
    }
    if summary.master_spread_count == 0 {
        summary.master_spread_count = archive_names
            .iter()
            .filter(|name| name.starts_with("MasterSpreads/") && name.ends_with(".xml"))
            .count();
    }

    let mut ordered_story_paths = Vec::new();
    for path in story_order {
        if all_story_paths.remove(&path) {
            ordered_story_paths.push(path);
        }
    }
    ordered_story_paths.extend(all_story_paths);

    for path in ordered_story_paths {
        let Some(bytes) = read_part(&archive, &path, &mut remaining)? else {
            continue;
        };
        let Ok(xml) = std::str::from_utf8(&bytes) else {
            continue;
        };
        let Ok(doc) = Document::parse(xml) else {
            continue;
        };
        let text = extract_story_text(&doc);
        let story_id = path
            .rsplit('/')
            .next()
            .unwrap_or(&path)
            .trim_end_matches(".xml")
            .to_string();
        if !text.is_empty() {
            summary.stories.push((story_id, text));
        }
    }

    let mut ordered_spread_paths = Vec::new();
    for path in spread_order {
        if all_spread_paths.remove(&path) {
            ordered_spread_paths.push(path);
        }
    }
    ordered_spread_paths.extend(all_spread_paths);

    for path in ordered_spread_paths {
        let Some(bytes) = read_part(&archive, &path, &mut remaining)? else {
            continue;
        };
        let Ok(xml) = std::str::from_utf8(&bytes) else {
            continue;
        };
        let Ok(doc) = Document::parse(xml) else {
            continue;
        };
        let spread_name = path
            .rsplit('/')
            .next()
            .unwrap_or(&path)
            .trim_end_matches(".xml")
            .to_string();
        let layout = parse_spread_layout(&doc, spread_name);
        if !layout.pages.is_empty() || !layout.frames.is_empty() {
            summary.spreads.push(layout);
        }
    }

    summary.story_count = summary.stories.len();
    Ok(summary)
}

fn parse_bounds_and_transform(node: Node<'_, '_>) -> Option<(f64, f64, f64, f64)> {
    let bounds_str = node.attribute("GeometricBounds")?;
    let vals: Vec<f64> = bounds_str
        .split_whitespace()
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    if vals.len() < 4 {
        return None;
    }
    // IDML GeometricBounds: [top, left, bottom, right] (y1, x1, y2, x2)
    let (y1, x1, y2, x2) = (vals[0], vals[1], vals[2], vals[3]);
    let tf: Vec<f64> = node
        .attribute("ItemTransform")
        .unwrap_or("1 0 0 1 0 0")
        .split_whitespace()
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    let (a, b, c, d, tx, ty) = if tf.len() >= 6 {
        (tf[0], tf[1], tf[2], tf[3], tf[4], tf[5])
    } else {
        (1.0, 0.0, 0.0, 1.0, 0.0, 0.0)
    };
    let corners = [(x1, y1), (x2, y1), (x2, y2), (x1, y2)];
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for (x, y) in corners {
        let px = a * x + c * y + tx;
        let py = b * x + d * y + ty;
        min_x = min_x.min(px);
        min_y = min_y.min(py);
        max_x = max_x.max(px);
        max_y = max_y.max(py);
    }
    Some((min_x, min_y, (max_x - min_x).max(1.0), (max_y - min_y).max(1.0)))
}

fn parse_spread_layout(doc: &Document<'_>, name: String) -> IdmlSpreadLayout {
    let mut pages = Vec::new();
    let mut frames = Vec::new();

    for node in doc.descendants().filter(|n| n.is_element()) {
        match node.tag_name().name() {
            "Page" => {
                if let Some((x, y, w, h)) = parse_bounds_and_transform(node) {
                    let margin = node
                        .children()
                        .find(|c| c.is_element() && c.tag_name().name() == "MarginPreference");
                    let m_attr = |k: &str| -> f64 {
                        margin
                            .and_then(|m| m.attribute(k))
                            .and_then(|v| v.parse::<f64>().ok())
                            .unwrap_or(0.0)
                    };
                    pages.push(IdmlPageBox {
                        x,
                        y,
                        w,
                        h,
                        margin_top: m_attr("Top"),
                        margin_bottom: m_attr("Bottom"),
                        margin_left: m_attr("Left"),
                        margin_right: m_attr("Right"),
                    });
                }
            }
            kind @ ("TextFrame" | "Rectangle" | "Oval" | "Polygon") => {
                if let Some((x, y, w, h)) = parse_bounds_and_transform(node) {
                    let parent_story = node.attribute("ParentStory").map(|s| format!("Story_{s}"));
                    frames.push(IdmlFrameBox {
                        kind: kind.to_string(),
                        x,
                        y,
                        w,
                        h,
                        parent_story,
                    });
                }
            }
            _ => {}
        }
    }

    IdmlSpreadLayout { name, pages, frames }
}

use crate::format_util::escape_xml;

/// Renders spread page layouts and text frame previews as an SVG diagram.
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let summary = inspect_idml(data)?;
    if summary.spreads.is_empty() {
        return Ok(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string(),
        );
    }

    let story_map: HashMap<&str, &str> = summary
        .stories
        .iter()
        .map(|(id, text)| (id.as_str(), text.as_str()))
        .collect();

    let spreads_to_draw: Vec<&IdmlSpreadLayout> = summary.spreads.iter().take(6).collect();
    let target_w = 760.0;
    let pad = 24.0;
    let header_h = 44.0;
    let spread_gap = 28.0;

    let mut total_h = header_h + pad;
    let mut spread_metrics = Vec::with_capacity(spreads_to_draw.len());

    for spread in &spreads_to_draw {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for p in &spread.pages {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x + p.w);
            max_y = max_y.max(p.y + p.h);
        }
        for f in &spread.frames {
            min_x = min_x.min(f.x);
            min_y = min_y.min(f.y);
            max_x = max_x.max(f.x + f.w);
            max_y = max_y.max(f.y + f.h);
        }
        let dx = (max_x - min_x).max(1.0);
        let dy = (max_y - min_y).max(1.0);
        let scale = (target_w / dx).min(360.0 / dy);
        let draw_w = dx * scale;
        let draw_h = dy * scale;
        spread_metrics.push((min_x, min_y, scale, draw_w, draw_h, total_h));
        total_h += draw_h + 22.0 + spread_gap;
    }

    let vw = target_w + pad * 2.0;
    let vh = total_h.max(200.0);
    let doc_title = if summary.document_name.is_empty() {
        "Adobe InDesign IDML"
    } else {
        &summary.document_name
    };

    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {vw:.2} {vh:.2}\" width=\"{vw:.0}\" height=\"{vh:.0}\">\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#e2e8f0\"/>\n\
         <rect x=\"0\" y=\"0\" width=\"{vw:.2}\" height=\"36\" fill=\"#0f172a\"/>\n\
         <text x=\"14\" y=\"23\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\" fill=\"#f8fafc\">[IDML] {} ({} スプレッド)</text>\n",
        escape_xml(doc_title),
        summary.spread_count
    );

    for (idx, spread) in spreads_to_draw.iter().enumerate() {
        let (min_x, min_y, scale, draw_w, _draw_h, top_y) = spread_metrics[idx];
        let offset_x = pad + (target_w - draw_w) * 0.5;
        let label_y = top_y + 12.0;
        let content_y = top_y + 20.0;

        out.push_str(&format!(
            "<text x=\"{offset_x:.1}\" y=\"{label_y:.1}\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\" fill=\"#334155\">{}</text>\n",
            escape_xml(&spread.name)
        ));

        for p in &spread.pages {
            let sx = offset_x + (p.x - min_x) * scale;
            let sy = content_y + (p.y - min_y) * scale;
            let sw = p.w * scale;
            let sh = p.h * scale;
            out.push_str(&format!(
                "<rect x=\"{sx:.2}\" y=\"{sy:.2}\" width=\"{sw:.2}\" height=\"{sh:.2}\" fill=\"#ffffff\" stroke=\"#475569\" stroke-width=\"1.2\"/>\n"
            ));
            let mw = (p.w - p.margin_left - p.margin_right) * scale;
            let mh = (p.h - p.margin_top - p.margin_bottom) * scale;
            if mw > 4.0 && mh > 4.0 && (p.margin_left > 0.0 || p.margin_top > 0.0) {
                let mx = sx + p.margin_left * scale;
                let my = sy + p.margin_top * scale;
                out.push_str(&format!(
                    "<rect x=\"{mx:.2}\" y=\"{my:.2}\" width=\"{mw:.2}\" height=\"{mh:.2}\" fill=\"none\" stroke=\"#f472b6\" stroke-width=\"0.8\" stroke-dasharray=\"3,2\"/>\n"
                ));
            }
        }

        for f in &spread.frames {
            let sx = offset_x + (f.x - min_x) * scale;
            let sy = content_y + (f.y - min_y) * scale;
            let sw = f.w * scale;
            let sh = f.h * scale;
            if f.kind == "TextFrame" {
                out.push_str(&format!(
                    "<rect x=\"{sx:.2}\" y=\"{sy:.2}\" width=\"{sw:.2}\" height=\"{sh:.2}\" fill=\"#eff6ff\" fill-opacity=\"0.85\" stroke=\"#2563eb\" stroke-width=\"1\"/>\n"
                ));
                if let Some(story_id) = &f.parent_story {
                    if let Some(txt) = story_map.get(story_id.as_str()) {
                        let snippet: String = txt.replace('\n', " ").chars().take(28).collect();
                        if !snippet.is_empty() && sw > 24.0 && sh > 14.0 {
                            out.push_str(&format!(
                                "<text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"10\" fill=\"#1e3a8a\">{}</text>\n",
                                sx + 4.0,
                                sy + 13.0,
                                escape_xml(&snippet)
                            ));
                        }
                    }
                }
            } else {
                out.push_str(&format!(
                    "<rect x=\"{sx:.2}\" y=\"{sy:.2}\" width=\"{sw:.2}\" height=\"{sh:.2}\" fill=\"#f1f5f9\" fill-opacity=\"0.8\" stroke=\"#64748b\" stroke-width=\"1\"/>\n"
                ));
            }
        }
    }

    out.push_str("</svg>\n");
    Ok(out)
}

/// Renders an IDML package as a Markdown document containing metadata and extracted story text.
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let summary = inspect_idml(data)?;
    let mut out = String::new();

    if summary.document_name.is_empty() {
        out.push_str("# Adobe InDesign (IDML) ドキュメント\n\n");
    } else {
        out.push_str(&format!("# {}\n\n", summary.document_name));
    }

    out.push_str("## メタデータ\n\n");
    out.push_str("| 項目 | 内容 |\n| --- | --- |\n");
    if !summary.dom_version.is_empty() {
        out.push_str(&format!("| InDesign DOM バージョン | {} |\n", summary.dom_version));
    }
    out.push_str(&format!("| スプレッド数 | {} |\n", summary.spread_count));
    out.push_str(&format!("| マスタースプレッド数 | {} |\n", summary.master_spread_count));
    out.push_str(&format!("| レイヤー数 | {} |\n", summary.layer_count));
    out.push_str(&format!("| テキストありストーリー数 | {} |\n\n", summary.story_count));

    if !summary.stories.is_empty() {
        out.push_str("## 本文ストーリー\n\n");
        for (story_id, text) in &summary.stories {
            out.push_str(&format!("### {story_id}\n\n{text}\n\n"));
        }
    }

    Ok(out)
}

fn render_single_spread_svg(
    doc_title: &str,
    spread: &IdmlSpreadLayout,
    story_map: &std::collections::HashMap<&str, &str>,
) -> String {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for p in &spread.pages {
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x + p.w);
        max_y = max_y.max(p.y + p.h);
    }
    for f in &spread.frames {
        min_x = min_x.min(f.x);
        min_y = min_y.min(f.y);
        max_x = max_x.max(f.x + f.w);
        max_y = max_y.max(f.y + f.h);
    }
    if !min_x.is_finite() {
        min_x = 0.0;
        min_y = 0.0;
        max_x = 800.0;
        max_y = 450.0;
    }
    let dx = (max_x - min_x).max(1.0);
    let dy = (max_y - min_y).max(1.0);
    let target_w = 880.0;
    let target_h = 460.0;
    let pad = 24.0;
    let header_h = 44.0;
    let scale = (target_w / dx).min(target_h / dy);
    let draw_w = dx * scale;
    let draw_h = dy * scale;
    let vw = target_w + pad * 2.0;
    let vh = (header_h + draw_h + pad * 2.0).max(200.0);
    let offset_x = pad + (target_w - draw_w) * 0.5;
    let content_y = header_h + pad;

    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {vw:.2} {vh:.2}\" width=\"{vw:.0}\" height=\"{vh:.0}\">\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#e2e8f0\"/>\n\
         <rect x=\"0\" y=\"0\" width=\"{vw:.2}\" height=\"36\" fill=\"#0f172a\"/>\n\
         <text x=\"14\" y=\"23\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\" fill=\"#f8fafc\">[IDML] {} — {}</text>\n",
        escape_xml(doc_title),
        escape_xml(&spread.name)
    );
    for p in &spread.pages {
        let sx = offset_x + (p.x - min_x) * scale;
        let sy = content_y + (p.y - min_y) * scale;
        let sw = p.w * scale;
        let sh = p.h * scale;
        out.push_str(&format!(
            "<rect x=\"{sx:.2}\" y=\"{sy:.2}\" width=\"{sw:.2}\" height=\"{sh:.2}\" fill=\"#ffffff\" stroke=\"#475569\" stroke-width=\"1.2\"/>\n"
        ));
    }
    for f in &spread.frames {
        let sx = offset_x + (f.x - min_x) * scale;
        let sy = content_y + (f.y - min_y) * scale;
        let sw = f.w * scale;
        let sh = f.h * scale;
        if f.kind == "TextFrame" {
            out.push_str(&format!(
                "<rect x=\"{sx:.2}\" y=\"{sy:.2}\" width=\"{sw:.2}\" height=\"{sh:.2}\" fill=\"#eff6ff\" fill-opacity=\"0.85\" stroke=\"#2563eb\" stroke-width=\"1\"/>\n"
            ));
            if let Some(story_id) = &f.parent_story
                && let Some(txt) = story_map.get(story_id.as_str())
            {
                let snippet: String = txt.replace('\n', " ").chars().take(40).collect();
                if !snippet.is_empty() && sw > 24.0 && sh > 14.0 {
                    out.push_str(&format!(
                        "<text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"10\" fill=\"#1e3a8a\">{}</text>\n",
                        sx + 4.0,
                        sy + 13.0,
                        escape_xml(&snippet)
                    ));
                }
            }
        } else {
            out.push_str(&format!(
                "<rect x=\"{sx:.2}\" y=\"{sy:.2}\" width=\"{sw:.2}\" height=\"{sh:.2}\" fill=\"#f1f5f9\" fill-opacity=\"0.8\" stroke=\"#64748b\" stroke-width=\"1\"/>\n"
            ));
        }
    }
    out.push_str("</svg>\n");
    out
}

fn build_native_spread_shapes(
    spread: &IdmlSpreadLayout,
    story_map: &std::collections::HashMap<&str, &str>,
    slide_size: ibis_doc_model::EmuSize,
    next_id: &mut u64,
) -> Vec<ibis_doc_model::Shape> {
    use ibis_doc_model::{
        AutoShape, Color, EmuRect, Fill, Geometry, Rgb, Shape, ShapeId, ShapeKind, Stroke,
        TextBody, TextStyle,
    };

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for p in &spread.pages {
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x + p.w);
        max_y = max_y.max(p.y + p.h);
    }
    for f in &spread.frames {
        min_x = min_x.min(f.x);
        min_y = min_y.min(f.y);
        max_x = max_x.max(f.x + f.w);
        max_y = max_y.max(f.y + f.h);
    }
    if !min_x.is_finite() {
        return Vec::new();
    }

    let dx = (max_x - min_x).max(1.0);
    let dy = (max_y - min_y).max(1.0);
    let pad_emu = 300_000.0;
    let avail_w = (slide_size.width as f64 - pad_emu * 2.0).max(1.0);
    let avail_h = (slide_size.height as f64 - pad_emu * 2.0).max(1.0);
    let scale = (avail_w / dx).min(avail_h / dy);
    let ox = (slide_size.width as f64 - dx * scale) * 0.5;
    let oy = (slide_size.height as f64 - dy * scale) * 0.5;

    let to_emu_rect = |x: f64, y: f64, w: f64, h: f64| EmuRect {
        x: (ox + (x - min_x) * scale).round() as i64,
        y: (oy + (y - min_y) * scale).round() as i64,
        width: (w * scale).round().max(10_000.0) as i64,
        height: (h * scale).round().max(10_000.0) as i64,
    };

    let mut shapes = Vec::new();
    for p in &spread.pages {
        let id = *next_id;
        *next_id += 1;
        shapes.push(Shape {
            id: ShapeId(id),
            frame: to_emu_rect(p.x, p.y, p.w, p.h),
            rotation: 0,
            flip_h: false,
            flip_v: false,
            kind: ShapeKind::Auto(AutoShape {
                geometry: Geometry::Rect,
                fill: Fill::Solid(Color::opaque(Rgb(0xFFFFFF))),
                stroke: Some(Stroke::solid(Color::opaque(Rgb(0x475569)), 12700)),
                text: None,
                text_box_pictures: Vec::new(),
                tilt: None,
                shadow: None,
                glow: None,
                inner_shadow: None,
                soft_edge: None,
                reflection: None,
                bevel: None,
            }),
            floating: None,
        });
    }

    for f in &spread.frames {
        let id = *next_id;
        *next_id += 1;
        let is_text = f.kind == "TextFrame";
        let text_body = if is_text {
            f.parent_story
                .as_deref()
                .and_then(|sid| story_map.get(sid))
                .map(|txt| {
                    let mut tb = TextBody::plain(txt, TextStyle::default());
                    tb.wrap = true;
                    tb
                })
        } else {
            None
        };
        let fill_rgb = if is_text { Rgb(0xEFF6FF) } else { Rgb(0xF1F5F9) };
        let stroke_rgb = if is_text { Rgb(0x2563EB) } else { Rgb(0x64748B) };
        shapes.push(Shape {
            id: ShapeId(id),
            frame: to_emu_rect(f.x, f.y, f.w, f.h),
            rotation: 0,
            flip_h: false,
            flip_v: false,
            kind: ShapeKind::Auto(AutoShape {
                geometry: Geometry::Rect,
                fill: Fill::Solid(Color::opaque(fill_rgb)),
                stroke: Some(Stroke::solid(Color::opaque(stroke_rgb), 12700)),
                text: text_body,
                text_box_pictures: Vec::new(),
                tilt: None,
                shadow: None,
                glow: None,
                inner_shadow: None,
                soft_edge: None,
                reflection: None,
                bevel: None,
            }),
            floating: None,
        });
    }
    shapes
}

/// Opens an IDML package as a [`crate::Opened`] Presentation with native editable shapes (1 spread per slide).
pub fn open_presentation(data: &[u8]) -> Result<crate::Opened, Error> {
    let summary = inspect_idml(data)?;
    let mut opened = crate::save::open(crate::blank::blank_file(crate::Kind::Presentation)?)?;
    let slide_size = opened.presentation.slide_size;
    let frame = ibis_doc_model::EmuRect {
        x: 0,
        y: 0,
        width: slide_size.width,
        height: slide_size.height,
    };
    let doc_title = if summary.document_name.is_empty() {
        "Adobe InDesign IDML"
    } else {
        &summary.document_name
    };
    let story_map: std::collections::HashMap<&str, &str> = summary
        .stories
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let md_notes = to_markdown(data).ok();
    let mut next_id = 1000u64;

    if summary.spreads.is_empty() {
        let svg = to_svg(data)?;
        if let Ok(shapes) = crate::svg_convert::convert_svg_to_shapes(
            || {
                let id = next_id;
                next_id += 1;
                ibis_doc_model::ShapeId(id)
            },
            svg.as_bytes(),
            frame,
        ) && !shapes.is_empty()
            && let Some(slide) = opened.presentation.slides.first_mut()
        {
            slide.shapes = shapes;
            if let Some(md) = &md_notes {
                slide.notes = md.clone();
            }
        }
        return Ok(opened);
    }

    let template = opened.presentation.slides.first().cloned();
    for (idx, spread) in summary.spreads.iter().take(24).enumerate() {
        if idx > 0 {
            if let Some(mut cloned) = template.clone() {
                cloned.id = ibis_doc_model::SlideId(256 + idx as u64);
                cloned.shapes.clear();
                cloned.notes.clear();
                opened.presentation.slides.push(cloned);
            }
        }
        let mut shapes = build_native_spread_shapes(spread, &story_map, slide_size, &mut next_id);
        if shapes.is_empty() {
            let svg = render_single_spread_svg(doc_title, spread, &story_map);
            if let Ok(svg_shapes) = crate::svg_convert::convert_svg_to_shapes(
                || {
                    let id = next_id;
                    next_id += 1;
                    ibis_doc_model::ShapeId(id)
                },
                svg.as_bytes(),
                frame,
            ) {
                shapes = svg_shapes;
            }
        }
        if !shapes.is_empty()
            && let Some(slide) = opened.presentation.slides.get_mut(idx)
        {
            slide.shapes = shapes;
            if idx == 0
                && let Some(md) = &md_notes
            {
                slide.notes = md.clone();
            }
        }
    }
    Ok(opened)
}

/// Converts an IDML package into `.pptx` bytes.
pub fn to_pptx_bytes(data: &[u8]) -> Result<Vec<u8>, Error> {
    let opened = open_presentation(data)?;
    opened
        .source
        .save(&opened.presentation, Default::default())
}

fn extract_story_text(doc: &Document<'_>) -> String {
    let mut out = String::new();
    for node in doc.descendants() {
        if !node.is_element() {
            continue;
        }
        match node.tag_name().name() {
            "Content" => {
                if let Some(text) = node.text() {
                    out.push_str(text);
                }
            }
            "Br" => {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            _ => {}
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        fn crc32(data: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFFu32;
            for &b in data {
                crc ^= b as u32;
                for _ in 0..8 {
                    let mask = (crc & 1).wrapping_neg();
                    crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
                }
            }
            !crc
        }

        let mut out = Vec::new();
        let mut central = Vec::new();
        for &(name, content) in files {
            let offset = out.len() as u32;
            let name_bytes = name.as_bytes();
            let crc = crc32(content);
            let size = content.len() as u32;

            // Local file header
            out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(content);

            // Central directory header
            central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&size.to_le_bytes());
            central.extend_from_slice(&size.to_le_bytes());
            central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name_bytes);
        }

        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);

        // End of central directory
        out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn parses_idml_designmap_spreads_and_stories_to_markdown_and_svg() {
        let designmap = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Document xmlns:idPkg="http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging" DOMVersion="19.0" Name="koho_2026.indd" StoryList="u100 u200">
  <Layer Self="u1" Name="本文"/>
  <idPkg:MasterSpread src="MasterSpreads/MasterSpread_u10.xml"/>
  <idPkg:Spread src="Spreads/Spread_u20.xml"/>
  <idPkg:Story src="Stories/Story_u100.xml"/>
  <idPkg:Story src="Stories/Story_u200.xml"/>
</Document>"#;

        let spread = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<idPkg:Spread xmlns:idPkg="http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging" DOMVersion="19.0">
  <Spread Self="u20">
    <Page Self="p1" GeometricBounds="0 0 841.89 595.28" ItemTransform="1 0 0 1 0 0">
      <MarginPreference Top="36" Bottom="36" Left="36" Right="36"/>
    </Page>
    <TextFrame Self="tf1" ParentStory="u100" GeometricBounds="50 50 200 500" ItemTransform="1 0 0 1 0 0"/>
    <Rectangle Self="r1" GeometricBounds="220 50 400 500" ItemTransform="1 0 0 1 0 0"/>
  </Spread>
</idPkg:Spread>"#;

        let story1 = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<idPkg:Story xmlns:idPkg="http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging" DOMVersion="19.0">
  <Story Self="u100">
    <ParagraphStyleRange>
      <CharacterStyleRange><Content>令和8年度 広報誌</Content></CharacterStyleRange>
      <Br/>
      <CharacterStyleRange><Content>第1特集</Content></CharacterStyleRange>
    </ParagraphStyleRange>
  </Story>
</idPkg:Story>"#;

        let story2 = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<idPkg:Story xmlns:idPkg="http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging" DOMVersion="19.0">
  <Story Self="u200">
    <ParagraphStyleRange>
      <CharacterStyleRange><Content>お知らせ一覧</Content></CharacterStyleRange>
    </ParagraphStyleRange>
  </Story>
</idPkg:Story>"#;

        let zip = build_stored_zip(&[
            ("mimetype", b"application/vnd.adobe.indesign-idml-package"),
            ("designmap.xml", designmap.as_bytes()),
            ("Spreads/Spread_u20.xml", spread.as_bytes()),
            ("Stories/Story_u100.xml", story1.as_bytes()),
            ("Stories/Story_u200.xml", story2.as_bytes()),
        ]);

        assert!(is_idml(&zip));
        let summary = inspect_idml(&zip).expect("inspect_idml");
        assert_eq!(summary.document_name, "koho_2026.indd");
        assert_eq!(summary.dom_version, "19.0");
        assert_eq!(summary.spread_count, 1);
        assert_eq!(summary.master_spread_count, 1);
        assert_eq!(summary.layer_count, 1);
        assert_eq!(summary.story_count, 2);
        assert_eq!(summary.spreads.len(), 1);
        assert_eq!(summary.spreads[0].pages.len(), 1);
        assert_eq!(summary.spreads[0].frames.len(), 2);

        let md = to_markdown(&zip).expect("to_markdown");
        assert!(md.contains("# koho_2026.indd"));
        assert!(md.contains("令和8年度 広報誌"));

        let svg = to_svg(&zip).expect("to_svg");
        assert!(svg.contains("<rect"));
        assert!(svg.contains("令和8年度 広報誌"));
        assert!(svg.contains("Spread_u20"));

        let opened = open_presentation(&zip).expect("open_presentation");
        assert_eq!(crate::Kind::of(&opened.presentation), crate::Kind::Presentation);
        let pptx = to_pptx_bytes(&zip).expect("to_pptx_bytes");
        assert!(pptx.starts_with(b"PK\x03\x04"));
    }
}
