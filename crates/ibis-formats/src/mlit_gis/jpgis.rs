// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! JPGIS application schemas used by National Land Numerical Information.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

use roxmltree::{Document, Node};

use super::{SOURCE_URL, decode_metadata, entry, sibling_stem};
use crate::{
    Error,
    gis::{self, GisDataset, GisFeature, GisGeometry},
    zip::Archive,
};

const KSJ: &str = "http://nlftp.mlit.go.jp/ksj/schemas/ksj-app";
const XLINK: &str = "http://www.w3.org/1999/xlink";
const MAX_XML_BYTES: usize = 96 * 1024 * 1024;
const MAX_PREVIEW_SIDE: usize = 160;

fn ksj(node: Node<'_, '_>, name: &str) -> bool {
    node.tag_name().namespace() == Some(KSJ) && node.tag_name().name() == name
}

fn gml(node: Node<'_, '_>) -> bool {
    matches!(
        node.tag_name().namespace(),
        Some(
            "http://www.opengis.net/gml/3.2"
                | "http://schemas.opengis.net/gml/3.2"
                | "http://www.opengis.net/gml"
        )
    )
}

fn identifier<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.attributes()
        .find(|attr| attr.name() == "id")
        .map(|attr| attr.value())
}

fn first_text<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.descendants()
        .filter(|child| child.tag_name().name() == name)
        .filter_map(|child| child.text())
        .map(str::trim)
        .find(|text| !text.is_empty())
}

fn local_href<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.attribute((XLINK, "href"))?.strip_prefix('#')
}

fn candidate_xml(names: &[String]) -> impl Iterator<Item = &str> {
    names.iter().filter_map(|name| {
        let (_, extension) = name.rsplit_once('.')?;
        if !extension.eq_ignore_ascii_case("xml") && !extension.eq_ignore_ascii_case("gml") {
            return None;
        }
        let (folder, stem) = sibling_stem(name);
        entry(names, &format!("{folder}KS-META-{stem}.xml"))?;
        Some(name.as_str())
    })
}

fn is_xml(data: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&data[..data.len().min(4096)]);
    head.trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with('<')
        && head.contains(KSJ)
        && head.contains("Dataset")
}

pub fn is_jpgis(data: &[u8]) -> bool {
    if is_xml(data) {
        return true;
    }
    if !data.starts_with(b"PK\x03\x04") {
        return false;
    }
    let Ok(archive) = Archive::new(data) else {
        return false;
    };
    let names = archive.names();
    candidate_xml(&names).next().is_some() && !crate::gis::is_shp_zip(data)
}

fn input_xml(data: &[u8]) -> Result<(String, Option<String>), Error> {
    if is_xml(data) {
        if data.len() > MAX_XML_BYTES {
            return Err(Error::new("JPGIS XML exceeds 96 MiB; select regional data"));
        }
        return Ok((decode_metadata(data)?, None));
    }
    let archive = Archive::new(data)?;
    let names = archive.names();
    let mut entries = candidate_xml(&names);
    let first = entries
        .next()
        .ok_or_else(|| Error::new("No JPGIS XML and matching KS-META in ZIP"))?;
    if entries.next().is_some() {
        return Err(Error::new(
            "ZIP contains multiple JPGIS XML datasets; open the intended XML separately",
        ));
    }
    let xml = archive
        .read_bounded(first, MAX_XML_BYTES)?
        .ok_or_else(|| Error::new("Missing JPGIS XML"))?;
    Ok((decode_metadata(&xml)?, Some(first.to_owned())))
}

#[derive(Clone, Copy)]
enum Axis {
    LatLon,
    LonLat,
}

impl Axis {
    fn from_crs(crs: &str) -> Result<Self, Error> {
        let canonical = crs
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>();
        if matches!(
            canonical.as_str(),
            "JGD2011/(B,L)"
                | "JGD2000/(B,L)"
                | "Tokyo/(B,L)"
                | "EPSG:6668"
                | "EPSG:4612"
                | "EPSG:4301"
                | "urn:ogc:def:crs:EPSG::6668"
        ) {
            return Ok(Self::LatLon);
        }
        if matches!(
            canonical.as_str(),
            "JGD2011/(L,B)" | "JGD2000/(L,B)" | "OGC:CRS84"
        ) {
            return Ok(Self::LonLat);
        }
        Err(Error::new(format!(
            "Unsupported or missing JPGIS coordinate order: {crs}"
        )))
    }

    fn coordinates(self, text: &str) -> Result<Vec<(f64, f64)>, Error> {
        let mut values = text.split_ascii_whitespace();
        let mut coords = Vec::new();
        while let Some(first) = values.next() {
            let number = |value: Option<&str>| {
                value
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|value| value.is_finite())
                    .ok_or_else(|| Error::new("Invalid JPGIS coordinate pair"))
            };
            let (first, second) = (number(Some(first))?, number(values.next())?);
            let (x, y) = match self {
                Self::LatLon => (second, first),
                Self::LonLat => (first, second),
            };
            if !(-180.0..=180.0).contains(&x) || !(-90.0..=90.0).contains(&y) {
                return Err(Error::new("JPGIS geographic coordinate is out of range"));
            }
            coords.push((x, y));
        }
        Ok(coords)
    }
}

struct GeometryReader<'a, 'input> {
    axis: Axis,
    by_id: HashMap<&'a str, Node<'a, 'input>>,
    n03_aliases: BTreeSet<&'a str>,
    allow_n03_aliases: bool,
}

impl<'a, 'input> GeometryReader<'a, 'input> {
    fn resolve(&mut self, id: &'a str) -> Result<Node<'a, 'input>, Error> {
        if let Some(node) = self.by_id.get(id) {
            return Ok(*node);
        }
        // N03 v4.1 contains #_cv references whose corresponding curve IDs omit "_".
        if self.allow_n03_aliases
            && id.starts_with("_cv")
            && let Some(node) = self.by_id.get(&id[1..])
            && node.tag_name().name() == "Curve"
        {
            self.n03_aliases.insert(id);
            return Ok(*node);
        }
        Err(Error::new(format!(
            "Unresolved local JPGIS geometry reference: #{id}"
        )))
    }

    fn curve(&mut self, node: Node<'a, 'input>, depth: usize) -> Result<Vec<(f64, f64)>, Error> {
        if depth > 8 {
            return Err(Error::new("JPGIS curve reference nesting exceeds 8"));
        }
        if let Some(id) = local_href(node) {
            let node = self.resolve(id)?;
            return self.curve(node, depth + 1);
        }
        if node.tag_name().name() == "OrientableCurve" {
            let base = node
                .children()
                .find(|child| gml(*child) && child.tag_name().name() == "baseCurve")
                .ok_or_else(|| Error::new("JPGIS orientable curve has no baseCurve"))?;
            let mut points = self.curve(base, depth + 1)?;
            if node.attribute("orientation") == Some("-") {
                points.reverse();
            }
            return Ok(points);
        }
        let mut points = Vec::new();
        for positions in node
            .descendants()
            .filter(|child| gml(*child) && matches!(child.tag_name().name(), "pos" | "posList"))
        {
            let segment = self
                .axis
                .coordinates(positions.text().unwrap_or_default())?;
            for point in segment {
                if points.last() != Some(&point) {
                    points.push(point);
                }
            }
        }
        Ok(points)
    }

    fn surface(&mut self, node: Node<'a, 'input>) -> Result<Vec<GisGeometry>, Error> {
        let mut shapes = Vec::new();
        for patch in node.descendants().filter(|child| {
            gml(*child) && matches!(child.tag_name().name(), "Polygon" | "PolygonPatch")
        }) {
            let mut rings = Vec::new();
            for ring in patch.children().filter(|child| {
                gml(*child) && matches!(child.tag_name().name(), "exterior" | "interior")
            }) {
                let mut points = Vec::new();
                let mut members = ring
                    .descendants()
                    .filter(|child| gml(*child) && child.tag_name().name() == "curveMember")
                    .peekable();
                if members.peek().is_some() {
                    for member in members {
                        for point in self.curve(member, 0)? {
                            if points.last() != Some(&point) {
                                points.push(point);
                            }
                        }
                    }
                } else {
                    points = self.curve(ring, 0)?;
                }
                if points.len() < 4 || points.first() != points.last() {
                    return Err(Error::new("JPGIS polygon ring is not closed"));
                }
                rings.push(points);
            }
            if !rings.is_empty() {
                shapes.push(GisGeometry::Polygon(rings));
            }
        }
        if shapes.is_empty() {
            return Err(Error::new("JPGIS surface has no polygon patches"));
        }
        Ok(shapes)
    }

    fn feature_geometry(
        &mut self,
        feature: Node<'a, 'input>,
        field: &str,
    ) -> Result<Vec<GisGeometry>, Error> {
        let property = feature
            .children()
            .find(|child| ksj(*child, field))
            .ok_or_else(|| Error::new(format!("JPGIS feature has no {field} geometry")))?;
        let node = match local_href(property) {
            Some(id) => self.resolve(id)?,
            None => property
                .children()
                .find(|child| gml(*child))
                .ok_or_else(|| {
                    Error::new(format!("JPGIS feature has no local {field} geometry"))
                })?,
        };
        if node.tag_name().name() == "Point" {
            let position = first_text(node, "pos").unwrap_or_default();
            if let [(x, y)] = self.axis.coordinates(position)?.as_slice() {
                return Ok(vec![GisGeometry::Point(*x, *y)]);
            }
            return Err(Error::new("JPGIS point must contain exactly one position"));
        }
        self.surface(node)
    }
}

fn vector(root: Node<'_, '_>, axis: Axis, schema: &str) -> Result<(GisDataset, usize), Error> {
    let mut reader = GeometryReader {
        axis,
        by_id: HashMap::new(),
        n03_aliases: BTreeSet::new(),
        allow_n03_aliases: schema.ends_with("KsjAppSchema-N03-v4_1.xsd"),
    };
    for node in root.children().filter(|node| gml(*node)) {
        if let Some(id) = identifier(node)
            && reader.by_id.insert(id, node).is_some()
        {
            return Err(Error::new(format!("Duplicate JPGIS geometry ID: {id}")));
        }
    }
    let mut dataset = GisDataset {
        format: "国土数値情報 JPGIS GML".into(),
        ..Default::default()
    };
    let mut fields = BTreeSet::new();
    for node in root
        .children()
        .filter(|node| ksj(*node, "AdministrativeBoundary") || ksj(*node, "LandPrice"))
    {
        let geometry_field = if ksj(node, "LandPrice") {
            "position"
        } else {
            "bounds"
        };
        let geometries = reader.feature_geometry(node, geometry_field)?;
        let mut properties = BTreeMap::new();
        if let Some(id) = identifier(node) {
            properties.insert("gml:id".into(), id.into());
        }
        for child in node
            .children()
            .filter(|child| child.tag_name().namespace() == Some(KSJ))
        {
            let name = child.tag_name().name();
            if !child.children().any(|node| node.is_element()) {
                if let Some(value) = child
                    .text()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    properties.insert(name.into(), value.into());
                }
            } else if matches!(
                name,
                "representedLandCode" | "previousRepresentedLandCode" | "year"
            ) {
                for leaf in child.descendants().filter(|leaf| {
                    (leaf.tag_name().namespace() == Some(KSJ) || gml(*leaf))
                        && !leaf.children().any(|node| node.is_element())
                }) {
                    if let Some(text) = leaf.text().map(str::trim).filter(|text| !text.is_empty()) {
                        properties
                            .insert(format!("{name}.{}", leaf.tag_name().name()), text.into());
                    }
                }
            }
        }
        fields.extend(properties.keys().cloned());
        dataset.features.push(GisFeature {
            geometries,
            properties,
        });
    }
    if dataset.features.is_empty() {
        return Err(Error::new(
            "JPGIS dataset has no supported N03 or L01 feature",
        ));
    }
    dataset.property_keys = fields.into_iter().collect();
    Ok((dataset, reader.n03_aliases.len()))
}

fn grid(node: Node<'_, '_>, render: bool, axis: Axis) -> Result<(String, Option<String>), Error> {
    let mesh = first_text(node, "meshcode").unwrap_or("");
    let coverage = node
        .children()
        .find(|child| ksj(*child, "coverage"))
        .ok_or_else(|| Error::new("L03-b mesh has no land-use coverage"))?;
    let dimensions = |tag| -> Result<[usize; 2], Error> {
        let text = first_text(coverage, tag).unwrap_or_default();
        let mut values = text.split_ascii_whitespace();
        let parse = |value: Option<&str>| value.and_then(|value| value.parse::<usize>().ok());
        match (parse(values.next()), parse(values.next()), values.next()) {
            (Some(x), Some(y), None) => Ok([x, y]),
            _ => Err(Error::new(format!("Invalid L03-b grid {tag}"))),
        }
    };
    let [x0, y0] = dimensions("low")?;
    let [x1, y1] = dimensions("high")?;
    let width = x1
        .checked_sub(x0)
        .and_then(|v| v.checked_add(1))
        .ok_or_else(|| Error::new("Invalid L03-b width"))?;
    let height = y1
        .checked_sub(y0)
        .and_then(|v| v.checked_add(1))
        .ok_or_else(|| Error::new("Invalid L03-b height"))?;
    let count = width
        .checked_mul(height)
        .filter(|&v| v <= 1_000_000)
        .ok_or_else(|| Error::new("L03-b grid exceeds 1,000,000 cells"))?;
    let sequence = coverage
        .descendants()
        .find(|child| gml(*child) && child.tag_name().name() == "sequenceRule");
    if !sequence.is_some_and(|node| {
        node.attribute("order") == Some("+x-y") && node.text().map(str::trim) == Some("Linear")
    }) {
        return Err(Error::new("L03-b grid must use Linear +x-y order"));
    }
    let mut values = Vec::with_capacity(count);
    let mut counts = BTreeMap::new();
    for code in first_text(coverage, "tupleList")
        .unwrap_or_default()
        .split_ascii_whitespace()
    {
        if values.len() == count || code.len() != 4 || !code.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::new("Invalid L03-b land-use tuple"));
        }
        values.push(code);
        *counts.entry(code).or_insert(0usize) += 1;
    }
    if values.len() != count {
        return Err(Error::new(
            "L03-b tuple count does not match grid dimensions",
        ));
    }
    let lower = axis.coordinates(first_text(coverage, "lowerCorner").unwrap_or_default())?;
    let upper = axis.coordinates(first_text(coverage, "upperCorner").unwrap_or_default())?;
    let ([(min_x, min_y)], [(max_x, max_y)]) = (lower.as_slice(), upper.as_slice()) else {
        return Err(Error::new("L03-b grid needs a geographic envelope"));
    };
    let mut md = format!(
        "# 国土数値情報 JPGIS GML（L03-b）\n\n- Mesh: {mesh}\n- Grid: {width} × {height}\n- Cells: {count}\n- Envelope (X, Y): {min_x}, {min_y} / {max_x}, {max_y}\n\n| 土地利用種別コード | セル数 |\n| --- | ---: |\n"
    );
    for (code, count) in counts {
        let _ = writeln!(md, "| {code} | {count} |");
    }
    let svg = render.then(|| grid_svg(&values, width, height));
    if render {
        let _ = writeln!(
            md,
            "\n図は最大 {MAX_PREVIEW_SIDE} × {MAX_PREVIEW_SIDE} の抽出表示。表は全セルを集計。"
        );
    }
    Ok((md, svg))
}

fn grid_svg(values: &[&str], width: usize, height: usize) -> String {
    let (w, h) = (width.min(MAX_PREVIEW_SIDE), height.min(MAX_PREVIEW_SIDE));
    let mut paths = BTreeMap::<&str, String>::new();
    for y in 0..h {
        for x in 0..w {
            let code = values[(y * height / h) * width + x * width / w];
            let _ = write!(paths.entry(code).or_default(), "M{x} {y}h1v1h-1z");
        }
    }
    let colors = [
        "#81a243", "#bbcb7a", "#436537", "#b3a492", "#bb714a", "#515556", "#88969b", "#526e9a",
        "#cfb476", "#9e9b5e", "#577cba", "#326aa1", "#946a8f",
    ];
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {w} {h}\"><rect width=\"{w}\" height=\"{h}\" fill=\"#fff\"/>"
    );
    for (i, (code, path)) in paths.into_iter().enumerate() {
        let color = if code == "0000" {
            "#fff"
        } else {
            colors[i % colors.len()]
        };
        let _ = write!(
            svg,
            "<path fill=\"{color}\" d=\"{path}\"><title>{code}</title></path>"
        );
    }
    svg.push_str("</svg>");
    svg
}

fn read(data: &[u8], render: bool) -> Result<(String, Option<String>), Error> {
    let (xml, name) = input_xml(data)?;
    let doc = Document::parse_with_options(
        &xml,
        roxmltree::ParsingOptions {
            nodes_limit: 2_000_000,
            ..Default::default()
        },
    )
    .map_err(|error| Error::new(format!("Invalid JPGIS XML: {error}")))?;
    let root = doc.root_element();
    if !ksj(root, "Dataset") {
        return Err(Error::new(
            "Expected a National Land Numerical Information Dataset",
        ));
    }
    let crs = root
        .attribute("srsName")
        .or_else(|| {
            root.children()
                .find(|child| child.tag_name().name() == "boundedBy")
                .and_then(|node| {
                    node.descendants()
                        .find_map(|child| child.attribute("srsName"))
                })
        })
        .unwrap_or("");
    let axis = Axis::from_crs(crs)?;
    let schema = root
        .attribute((
            "http://www.w3.org/2001/XMLSchema-instance",
            "schemaLocation",
        ))
        .unwrap_or_default();
    let (mut markdown, svg) = if let Some(mesh) = root
        .children()
        .find(|child| ksj(*child, "LanduseSubdivisionMesh"))
    {
        if root
            .children()
            .filter(|child| ksj(*child, "LanduseSubdivisionMesh"))
            .count()
            != 1
        {
            return Err(Error::new("Open one L03-b mesh at a time"));
        }
        grid(mesh, render, axis)?
    } else {
        let (dataset, aliases) = vector(root, axis, schema)?;
        let mut md = gis::dataset_to_markdown(&dataset);
        if aliases > 0 {
            let _ = writeln!(
                md,
                "\nN03 v4.1: resolved {aliases} underscore-prefixed curve references to existing curve IDs."
            );
        }
        let svg = if render {
            Some(gis::dataset_to_svg(&dataset)?)
        } else {
            None
        };
        (md, svg)
    };
    let _ = writeln!(markdown, "\n- Source: {SOURCE_URL}\n- CRS: `{crs}`");
    if let Some(name) = name {
        let _ = writeln!(markdown, "- XML: `{name}`");
    }
    Ok((markdown, svg))
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    read(data, false).map(|(markdown, _)| markdown)
}

pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    read(data, true)?
        .1
        .ok_or_else(|| Error::new("JPGIS dataset has no preview"))
}

pub(crate) fn preview(data: &[u8]) -> Result<Option<(String, Option<String>)>, Error> {
    if is_jpgis(data) {
        read(data, true).map(Some)
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn n03_resolves_local_curves_and_respects_axis_order() {
        let xml = br##"<k:Dataset xmlns:k="http://nlftp.mlit.go.jp/ksj/schemas/ksj-app"
 xmlns:g="http://www.opengis.net/gml/3.2" xmlns:x="http://www.w3.org/1999/xlink"
 xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:schemaLocation="KsjAppSchema-N03-v4_1.xsd"
 srsName="JGD2011 / (B, L)">
<g:Curve g:id="cv0"><g:posList>35 139 35 140 36 140 35 139</g:posList></g:Curve>
<g:Surface g:id="sf0"><g:PolygonPatch><g:exterior><g:Ring>
<g:curveMember x:href="#_cv0"/></g:Ring></g:exterior></g:PolygonPatch></g:Surface>
<k:AdministrativeBoundary g:id="a"><k:bounds x:href="#sf0"/>
<k:administrativeAreaCode>01301</k:administrativeAreaCode></k:AdministrativeBoundary></k:Dataset>"##;
        let (md, svg) = read(xml, true).unwrap();
        assert!(md.contains("01301") && md.contains("resolved 1"));
        assert!(svg.unwrap().contains("139.000000 -35.000000"));
        let (opened, _) = crate::format_registry::preview_xml(xml).unwrap().unwrap();
        assert!(opened.contains("01301"));
    }

    #[test]
    fn l03_counts_all_cells_and_preserves_coded_values() {
        let xml = br#"<k:Dataset xmlns:k="http://nlftp.mlit.go.jp/ksj/schemas/ksj-app"
 xmlns:g="http://www.opengis.net/gml/3.2" srsName="JGD2011/(B,L)">
<k:LanduseSubdivisionMesh><k:meshcode>5339</k:meshcode><k:coverage>
<g:lowerCorner>35.333333333 139</g:lowerCorner><g:upperCorner>36 140</g:upperCorner>
<g:low>0 0</g:low><g:high>1 1</g:high><g:tupleList>0500 0000 0500 0902</g:tupleList>
<g:sequenceRule order="+x-y">Linear</g:sequenceRule>
</k:coverage></k:LanduseSubdivisionMesh></k:Dataset>"#;
        let (md, svg) = read(xml, true).unwrap();
        assert!(md.contains("| 0500 | 2 |") && md.contains("| 0000 | 1 |"));
        assert!(svg.unwrap().contains("viewBox=\"0 0 2 2\""));
    }
}
