// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Preview for GSI Fundamental Geospatial Data (JPGIS2014).

use std::collections::{BTreeMap, BTreeSet};

use quick_xml::{NsReader, events::Event, name::ResolveResult};
use roxmltree::{Document, Node};

use crate::Error;
use crate::gis::{GisDataset, GisFeature, GisGeometry, dataset_to_markdown, dataset_to_svg};

const FGD: &str = "http://fgd.gsi.go.jp/spec/2008/FGD_GMLSchema";
const GML: &str = "http://www.opengis.net/gml/3.2";
const XLINK: &str = "http://www.w3.org/1999/xlink";
const MAX_XML_FILES: usize = 128;
const MAX_XML_BYTES: usize = 96 * 1024 * 1024; // GSI splits basic-item XML at about 90 MB.
const MAX_ARCHIVE_XML_BYTES: usize = 256 * 1024 * 1024;

fn document(data: &[u8]) -> Result<Document<'_>, Error> {
    let text = std::str::from_utf8(data).map_err(|_| Error::new("FGD GML requires UTF-8"))?;
    Document::parse(text).map_err(|err| Error::new(format!("Invalid FGD GML: {err}")))
}

pub fn is_fgd(data: &[u8]) -> bool {
    is_fgd_xml(data) || fgd_archive(data).is_some()
}

fn mesh(name: &str) -> Option<&str> {
    let file = name.rsplit('/').next()?;
    let mut parts = file
        .strip_prefix("FG-GML-")?
        .strip_suffix(".xml")?
        .split('-');
    let mesh = parts.next()?;
    let class = parts.next()?;
    let date = parts.next()?;
    let sequence = parts.next()?;
    let digits =
        |value: &str, length| value.len() == length && value.bytes().all(|b| b.is_ascii_digit());
    (digits(mesh, 6)
        && !class.is_empty()
        && !class.starts_with("DEM")
        && digits(date, 8)
        && digits(sequence, 4)
        && parts.next().is_none())
    .then_some(mesh)
}

fn fgd_archive(data: &[u8]) -> Option<(crate::zip::Archive<'_>, Vec<String>)> {
    if !data.starts_with(b"PK\x03\x04") {
        return None;
    }
    let archive = crate::zip::Archive::new(data).ok()?;
    let mut names = archive.names();
    names.retain(|name| mesh(name).is_some());
    names.sort_unstable();
    (!names.is_empty()).then_some((archive, names))
}

fn is_fgd_xml(data: &[u8]) -> bool {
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

// A curve ID is scoped to its XML document. A duplicate ID is ambiguous.
type Curves<'a> = BTreeMap<&'a str, BTreeMap<String, Option<(String, Vec<Position>)>>>;

fn target_path(source: &str, target: &str) -> Option<String> {
    if target.starts_with('/') || target.contains([':', '?', '\\']) {
        return None;
    }
    if target.is_empty() {
        return Some(source.into());
    }
    let mut segments: Vec<_> = source.split('/').collect();
    segments.pop();
    for component in target.split('/') {
        match component {
            "." | "" => {}
            ".." => {
                segments.pop()?;
            }
            part => segments.push(part),
        }
    }
    Some(segments.join("/"))
}

fn referenced_curve(
    href: &str,
    source: &str,
    crs: &str,
    curves: &Curves<'_>,
) -> Option<Vec<Position>> {
    let (target, id) = href.split_once('#')?;
    let path = target_path(source, target)?;
    let (curve_crs, points) = curves.get(path.as_str())?.get(id)?.as_ref()?;
    (curve_crs == crs).then(|| points.clone())
}

fn member_points(
    member: Node<'_, '_>,
    source: &str,
    crs: &str,
    curves: &Curves<'_>,
) -> Option<Vec<Position>> {
    if let Some(href) = member.attribute((XLINK, "href")) {
        return referenced_curve(href, source, crs, curves);
    }
    if let Some(curve) = gml_child(member, "Curve") {
        return curve_points(curve);
    }
    let oriented = gml_child(member, "OrientableCurve")?;
    let base = gml_child(oriented, "baseCurve")?;
    let mut points = match base.attribute((XLINK, "href")) {
        Some(href) => referenced_curve(href, source, crs, curves)?,
        None => curve_points(gml_child(base, "Curve")?)?,
    };
    if oriented.attribute("orientation") == Some("-") {
        points.reverse();
    }
    Some(points)
}

fn ring_points(
    boundary: Node<'_, '_>,
    source: &str,
    crs: &str,
    curves: &Curves<'_>,
) -> Option<Vec<Position>> {
    let ring = gml_child(boundary, "Ring")?;
    let mut points = Vec::new();
    for member in ring
        .children()
        .filter(|n| n.has_tag_name((GML, "curveMember")))
    {
        let part = member_points(member, source, crs, curves)?;
        match points.last() {
            None => points.extend(part),
            Some(end) if *end == part[0] => points.extend(part.into_iter().skip(1)),
            _ => return None,
        }
    }
    (points.len() >= 4 && points.first() == points.last()).then_some(points)
}

fn geometry(node: Node<'_, '_>, source: &str, curves: &Curves<'_>) -> Option<GisGeometry> {
    let crs = node.attribute("srsName")?;
    if !matches!(crs, "fguuid:jgd2011.bl" | "fguuid:jgd2024.bl") {
        return None;
    }
    match node.tag_name().name() {
        "Point" => match positions(gml_child(node, "pos")?)?.as_slice() {
            &[(x, y)] => Some(GisGeometry::Point(x, y)),
            _ => None,
        },
        "Curve" => Some(GisGeometry::LineString(curve_points(node)?)),
        "Surface" | "PolyhedralSurface" => {
            let patch = if node.has_tag_name((GML, "Surface")) {
                gml_child(gml_child(node, "patches")?, "PolygonPatch")?
            } else {
                gml_child(gml_child(node, "polygonPatches")?, "PolygonPatch")?
            };
            let mut rings = vec![ring_points(
                gml_child(patch, "exterior")?,
                source,
                crs,
                curves,
            )?];
            for boundary in patch
                .children()
                .filter(|n| n.has_tag_name((GML, "interior")))
            {
                rings.push(ring_points(boundary, source, crs, curves)?);
            }
            Some(GisGeometry::Polygon(rings))
        }
        _ => None,
    }
}

fn parse_xml(data: &[u8], source: &str, curves: &Curves<'_>) -> Result<GisDataset, Error> {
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
                feature.geometries.extend(geometry(spatial, source, curves));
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

struct Layer {
    name: String,
    count: usize,
    omitted: usize,
}

fn build_curve_index<'a>(sources: &[(&'a str, &[u8])]) -> Result<Curves<'a>, Error> {
    let mut curves = Curves::new();
    let has_references = sources.iter().any(|(_, bytes)| {
        std::str::from_utf8(bytes).is_ok_and(|xml| xml.contains("PolyhedralSurface"))
    });
    if !has_references {
        return Ok(curves);
    }
    for &(name, bytes) in sources {
        let doc = document(bytes)?;
        let mut entries = BTreeMap::new();
        for curve in doc.descendants().filter(|n| n.has_tag_name((GML, "Curve"))) {
            let Some(id) = curve.attribute((GML, "id")) else {
                continue;
            };
            let Some(crs) = curve.attribute("srsName") else {
                continue;
            };
            let points = curve_points(curve).map(|points| (crs.into(), points));
            entries
                .entry(id.into())
                .and_modify(|value| *value = None)
                .or_insert(points);
        }
        curves.insert(name, entries);
    }
    Ok(curves)
}

fn parse(data: &[u8]) -> Result<(GisDataset, Vec<Layer>), Error> {
    let Some((archive, names)) = fgd_archive(data) else {
        let curves = build_curve_index(&[("", data)])?;
        return Ok((parse_xml(data, "", &curves)?, Vec::new()));
    };
    if names.len() > MAX_XML_FILES {
        return Err(Error::new("基盤地図情報 ZIP に含まれる XML が多すぎます"));
    }
    let mut remaining = MAX_ARCHIVE_XML_BYTES;
    let mut files = Vec::new();
    for name in &names {
        let bytes = archive
            .read_bounded(name, remaining.min(MAX_XML_BYTES))?
            .ok_or_else(|| Error::new(format!("{name} が ZIP にありません")))?;
        remaining -= bytes.len();
        files.push((name.as_str(), bytes));
    }
    let sources: Vec<_> = files
        .iter()
        .map(|(name, bytes)| (*name, bytes.as_slice()))
        .collect();
    let curves = build_curve_index(&sources)?;
    let mut dataset = GisDataset {
        format: "基盤地図情報（JPGIS GML ZIP）".into(),
        ..Default::default()
    };
    let mut keys = BTreeSet::new();
    let mut layers = Vec::new();
    for (name, bytes) in sources {
        let part = parse_xml(bytes, name, &curves)?;
        layers.push(Layer {
            name: name.into(),
            count: part.features.len(),
            omitted: part
                .features
                .iter()
                .filter(|f| f.geometries.is_empty())
                .count(),
        });
        keys.extend(part.property_keys);
        dataset.features.extend(part.features);
    }
    dataset.property_keys.extend(keys);
    Ok((dataset, layers))
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let (dataset, layers) = parse(data)?;
    Ok(markdown(&dataset, &layers))
}

fn markdown(dataset: &GisDataset, layers: &[Layer]) -> String {
    let omitted = dataset
        .features
        .iter()
        .filter(|feature| feature.geometries.is_empty())
        .count();
    let mut markdown = dataset_to_markdown(dataset);
    if omitted > 0 {
        markdown.push_str(&format!("\n- **描画できなかった地物:** {omitted}\n"));
    }
    if !layers.is_empty() {
        markdown.push_str("\n## 地物ファイル\n\n| メッシュ | XML | 地物 | 描画できなかった地物 |\n| --- | --- | ---: | ---: |\n");
        for layer in layers {
            let name = layer.name.replace('|', "\\|").replace(['\r', '\n'], " ");
            markdown.push_str(&format!(
                "| {} | {name} | {} | {} |\n",
                mesh(&layer.name).unwrap_or_default(),
                layer.count,
                layer.omitted
            ));
        }
    }
    markdown
}

pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    dataset_to_svg(&parse(data)?.0)
}

pub(crate) fn preview(data: &[u8]) -> Result<(String, Option<String>), Error> {
    let (dataset, layers) = parse(data)?;
    Ok((markdown(&dataset, &layers), dataset_to_svg(&dataset).ok()))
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
        let (parsed, _) = parse(bytes).unwrap();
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
    fn archive(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = ibis_ooxml::zip::Writer::new();
        for &(name, xml) in entries {
            zip.add(name, ibis_ooxml::zip::EntryMeta::new(), xml.as_bytes())
                .unwrap();
        }
        zip.finish().unwrap()
    }

    #[test]
    fn fgd_zip_resolves_cross_file_curves_with_orientation() {
        let boundary = dataset(
            r#"<AdmBdry><loc>
<gml:Curve gml:id="a" srsName="fguuid:jgd2011.bl"><gml:segments><gml:LineStringSegment>
<gml:posList>35 139 36 139 36 140</gml:posList>
</gml:LineStringSegment></gml:segments></gml:Curve>
</loc></AdmBdry>"#,
        );
        let surface = dataset(
            r#"<AdmArea xmlns:xlink="http://www.w3.org/1999/xlink"><area>
<gml:PolyhedralSurface srsName="fguuid:jgd2011.bl"><gml:polygonPatches><gml:PolygonPatch><gml:exterior><gml:Ring>
<gml:curveMember><gml:Curve><gml:segments><gml:LineStringSegment><gml:posList>35 139 36 140</gml:posList></gml:LineStringSegment></gml:segments></gml:Curve></gml:curveMember>
<gml:curveMember><gml:OrientableCurve orientation="-"><gml:baseCurve xlink:href="../lines/FG-GML-544022-AdmBdry-20260101-0001.xml#a"/></gml:OrientableCurve></gml:curveMember>
</gml:Ring></gml:exterior></gml:PolygonPatch></gml:polygonPatches></gml:PolyhedralSurface>
</area></AdmArea>"#,
        );
        let line_name = "lines/FG-GML-544022-AdmBdry-20260101-0001.xml";
        let area_name = "areas/FG-GML-544022-AdmArea-20260101-0001.xml";
        let zip = archive(&[
            (line_name, &boundary),
            (area_name, &surface),
            ("meta.xml", "<metadata/>"),
        ]);
        let (ds, layers) = parse(&zip).unwrap();
        assert_eq!(layers.len(), 2);
        assert_eq!(layers[0].omitted, 0);
        assert_eq!(
            ds.features[0].geometries,
            [GisGeometry::Polygon(vec![vec![
                (139.0, 35.0),
                (140.0, 36.0),
                (139.0, 36.0),
                (139.0, 35.0),
            ]])]
        );
        let md = crate::extract::extract_to_markdown(Some("zip"), &zip)
            .unwrap()
            .markdown;
        assert!(md.contains(area_name));
        assert!(md.contains(line_name));
        assert!(crate::save::open(zip).is_ok());

        let broken = archive(&[(area_name, &surface)]);
        let (_, layers) = parse(&broken).unwrap();
        assert_eq!(layers[0].omitted, 1);
        assert!(!is_fgd(&archive(&[("doc.kml", "<kml/>")])));
        assert!(!is_fgd(&archive(&[("shape.shp", "")])));
    }
}
