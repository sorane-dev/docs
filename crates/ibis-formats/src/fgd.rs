// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Preview for standalone GSI Fundamental Geospatial Data (JPGIS2014).

use std::collections::BTreeSet;

use quick_xml::{NsReader, events::Event, name::ResolveResult};
use roxmltree::{Document, Node};

use crate::Error;
use crate::gis::{GisDataset, GisFeature, GisGeometry, dataset_to_markdown, dataset_to_svg};

const FGD: &str = "http://fgd.gsi.go.jp/spec/2008/FGD_GMLSchema";
const GML: &str = "http://www.opengis.net/gml/3.2";

fn document(data: &[u8]) -> Result<Document<'_>, Error> {
    let text = std::str::from_utf8(data).map_err(|_| Error::new("FGD GML requires UTF-8"))?;
    Document::parse(text).map_err(|err| Error::new(format!("Invalid FGD GML: {err}")))
}

pub fn is_fgd(data: &[u8]) -> bool {
    let header = data.get(..4096).unwrap_or(data);
    if !header
        .windows(FGD.len())
        .any(|candidate| candidate == FGD.as_bytes())
    {
        return false;
    }
    let mut reader = NsReader::from_reader(header);
    loop {
        match reader.read_resolved_event() {
            Ok((namespace, Event::Start(element) | Event::Empty(element))) => {
                return matches!(namespace, ResolveResult::Bound(ns) if ns.as_ref() == FGD)
                    && element.local_name().as_ref() == "Dataset";
            }
            Ok((_, Event::Decl(_) | Event::PI(_) | Event::Comment(_) | Event::Text(_))) => {}
            _ => return false,
        }
    }
}

type Position = (f64, f64);

fn positions(node: Node<'_, '_>) -> Option<Vec<Position>> {
    let mut values = node.text()?.split_whitespace();
    let mut points = Vec::new();
    while let Some(latitude) = values.next() {
        let latitude = latitude.parse::<f64>().ok()?;
        let longitude = values.next()?.parse::<f64>().ok()?;
        if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
            return None;
        }
        points.push((longitude, latitude));
    }
    Some(points)
}

fn gml_child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children()
        .find(|child| child.has_tag_name((GML, name)))
}

fn curve_points(curve: Node<'_, '_>) -> Option<Vec<Position>> {
    // The FGD line pattern contains one straight-line segment.
    let segment = gml_child(gml_child(curve, "segments")?, "LineStringSegment")?;
    let points = positions(gml_child(segment, "posList")?)?;
    (points.len() >= 2).then_some(points)
}

fn ring_points(boundary: Node<'_, '_>) -> Option<Vec<Position>> {
    let ring = gml_child(boundary, "Ring")?;
    let mut points = Vec::new();
    for member in ring.children().filter(Node::is_element) {
        // A reference-based ring needs the source datasets to resolve its curves.
        let part = curve_points(gml_child(member, "Curve")?)?;
        match points.last() {
            None => points.extend(part),
            Some(end) if *end == part[0] => points.extend(part.into_iter().skip(1)),
            _ => return None,
        }
    }
    (points.len() >= 4 && points.first() == points.last()).then_some(points)
}

fn geometry(node: Node<'_, '_>) -> Option<GisGeometry> {
    if !matches!(
        node.attribute("srsName"),
        Some("fguuid:jgd2011.bl" | "fguuid:jgd2024.bl")
    ) {
        return None;
    }
    match node.tag_name().name() {
        "Point" => match positions(gml_child(node, "pos")?)?.as_slice() {
            &[(x, y)] => Some(GisGeometry::Point(x, y)),
            _ => None,
        },
        "Curve" => Some(GisGeometry::LineString(curve_points(node)?)),
        "Surface" => {
            let patch = gml_child(gml_child(node, "patches")?, "PolygonPatch")?;
            let mut rings = vec![ring_points(gml_child(patch, "exterior")?)?];
            for boundary in patch
                .children()
                .filter(|n| n.has_tag_name((GML, "interior")))
            {
                rings.push(ring_points(boundary)?);
            }
            Some(GisGeometry::Polygon(rings))
        }
        _ => None,
    }
}

fn parse(data: &[u8]) -> Result<GisDataset, Error> {
    let doc = document(data)?;
    let root = doc.root_element();
    if !root.has_tag_name((FGD, "Dataset")) {
        return Err(Error::new(
            "Expected a GSI Fundamental Geospatial Data Dataset",
        ));
    }
    let mut dataset = GisDataset {
        format: "基盤地図情報（JPGIS GML）".into(),
        ..Default::default()
    };
    let mut keys = BTreeSet::new();
    for node in root
        .children()
        .filter(|n| n.tag_name().namespace() == Some(FGD))
    {
        if node.has_tag_name((FGD, "DEM")) {
            return Err(Error::new(
                "基盤地図情報の数値標高モデル（DEM）は未対応です",
            ));
        }
        let mut feature = GisFeature::default();
        feature
            .properties
            .insert("地物種別".into(), node.tag_name().name().into());
        for attr in node
            .children()
            .filter(|n| n.tag_name().namespace() == Some(FGD))
        {
            if let Some(spatial) = attr.children().find(|n| {
                n.tag_name().namespace() == Some(GML)
                    && matches!(
                        n.tag_name().name(),
                        "Point" | "Curve" | "Surface" | "PolyhedralSurface"
                    )
            }) {
                feature.geometries.extend(geometry(spatial));
                if let Some(crs) = spatial.attribute("srsName") {
                    feature.properties.insert("srsName".into(), crs.into());
                }
                continue;
            }
            let value = gml_child(attr, "timePosition").unwrap_or(attr).text();
            if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
                feature
                    .properties
                    .insert(attr.tag_name().name().into(), value.into());
            }
        }
        if let Some(id) = node.attribute((GML, "id")) {
            feature.properties.insert("gml:id".into(), id.into());
        }
        keys.extend(feature.properties.keys().cloned());
        dataset.features.push(feature);
    }
    if !dataset.features.is_empty() {
        keys.remove("地物種別");
        dataset.property_keys.push("地物種別".into());
        dataset.property_keys.extend(keys);
    }
    Ok(dataset)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    Ok(markdown(&parse(data)?))
}

fn markdown(dataset: &GisDataset) -> String {
    let omitted = dataset
        .features
        .iter()
        .filter(|feature| feature.geometries.is_empty())
        .count();
    let mut markdown = dataset_to_markdown(dataset);
    if omitted > 0 {
        markdown.push_str(&format!("\n- **描画できなかった地物:** {omitted}\n"));
    }
    markdown
}

pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    dataset_to_svg(&parse(data)?)
}

pub(crate) fn preview(data: &[u8]) -> Result<(String, Option<String>), Error> {
    let dataset = parse(data)?;
    Ok((markdown(&dataset), dataset_to_svg(&dataset).ok()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dataset(body: &str) -> String {
        format!(r#"<Dataset xmlns="{FGD}" xmlns:gml="{GML}">{body}</Dataset>"#)
    }

    #[test]
    fn fgd_opens_and_exports_standalone_vector_data() {
        let xml = dataset(
            r#"
<ElevPt gml:id="p"><fid>sample-point</fid><pos><gml:Point srsName="fguuid:jgd2024.bl"><gml:pos>35.5 139.5</gml:pos></gml:Point></pos><alti>10.3</alti></ElevPt>
<RdEdg gml:id="l"><loc><gml:Curve srsName="fguuid:jgd2011.bl"><gml:segments><gml:LineStringSegment><gml:posList>35 139 36 140</gml:posList></gml:LineStringSegment></gml:segments></gml:Curve></loc></RdEdg>
<BldA gml:id="a"><area><gml:Surface srsName="fguuid:jgd2024.bl"><gml:patches><gml:PolygonPatch>
  <gml:exterior><gml:Ring><gml:curveMember><gml:Curve><gml:segments><gml:LineStringSegment><gml:posList>35 139 36 139 36 140 35 139</gml:posList></gml:LineStringSegment></gml:segments></gml:Curve></gml:curveMember></gml:Ring></gml:exterior>
  <gml:interior><gml:Ring><gml:curveMember><gml:Curve><gml:segments><gml:LineStringSegment><gml:posList>35.6 139.1 35.8 139.1 35.8 139.4 35.6 139.1</gml:posList></gml:LineStringSegment></gml:segments></gml:Curve></gml:curveMember></gml:Ring></gml:interior>
</gml:PolygonPatch></gml:patches></gml:Surface></area></BldA>
<AdmArea gml:id="r"><area><gml:PolyhedralSurface srsName="fguuid:jgd2024.bl"/></area></AdmArea>"#,
        );
        let bytes = xml.as_bytes();
        let parsed = parse(bytes).unwrap();
        assert_eq!(parsed.features.len(), 4);
        assert_eq!(
            parsed.features[0].geometries,
            [GisGeometry::Point(139.5, 35.5)]
        );
        let [GisGeometry::Polygon(rings)] = parsed.features[2].geometries.as_slice() else {
            panic!("expected building polygon");
        };
        assert_eq!(rings.len(), 2);
        let opened = crate::save::open(bytes.to_vec()).expect("FGD opens as a document");
        assert_eq!(crate::Kind::of(&opened.presentation), crate::Kind::Document);

        for extension in ["xml", "gml"] {
            let result = crate::extract::extract_to_markdown(Some(extension), bytes).unwrap();
            assert_eq!(result.format, "fgd-gml");
            assert!(result.markdown.contains("sample-point"));
            assert!(result.markdown.contains("**描画できなかった地物:** 1"));
            let svg = crate::extract::export_svg(Some(extension), bytes)
                .unwrap()
                .unwrap();
            assert!(svg.contains("<circle cx=\"139.500000\" cy=\"-35.500000\""));
            assert!(svg.contains("<polyline"));
            assert!(svg.contains("fill-rule=\"evenodd\""));
        }
    }

    #[test]
    fn fgd_reports_dem_and_distinguishes_other_xml() {
        let xml = dataset("<DEM/>");
        let err = crate::extract::extract_to_markdown(Some("gml"), xml.as_bytes())
            .err()
            .expect("DEM should have its own diagnostic");
        assert!(err.to_string().contains("数値標高モデル"));
        assert!(!is_fgd(
            format!(r#"<Dataset xmlns:fgd="{FGD}"/>"#).as_bytes()
        ));
    }
}
