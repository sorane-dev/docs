// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Preview for GSI base map vector data (JPGIS2014).

use std::collections::{BTreeMap, BTreeSet};

use quick_xml::{NsReader, events::Event, name::ResolveResult};
use roxmltree::{Document, Node};

use crate::Error;
use crate::gis::{GisDataset, GisFeature, GisGeometry, dataset_to_markdown, dataset_to_svg};

const FGD: &str = "http://fgd.gsi.go.jp/spec/2008/FGD_GMLSchema";
const DKGD: &str = "http://dkgd.gsi.go.jp/spec/2012/DKGD_GMLSchema";
const DKGNI: &str = "http://gi.gsi.go.jp/spec/2012/DKGNI_GMLSchema";
const GML: &str = "http://www.opengis.net/gml/3.2";
const XLINK: &str = "http://www.w3.org/1999/xlink";
const MAX_XML_FILES: usize = 128;
const MAX_XML_BYTES: usize = 96 * 1024 * 1024; // GSI splits basic-item XML at about 90 MB.
const MAX_ARCHIVE_XML_BYTES: usize = 256 * 1024 * 1024;

fn document(data: &[u8]) -> Result<Document<'_>, Error> {
    let text = std::str::from_utf8(data).map_err(|_| Error::new("FGD GML requires UTF-8"))?;
    Document::parse(text).map_err(|err| Error::new(format!("Invalid FGD GML: {err}")))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Schema {
    Fgd,
    Dkgd,
    Dkgni,
}

impl Schema {
    fn namespace(self) -> &'static str {
        match self {
            Self::Fgd => FGD,
            Self::Dkgd => DKGD,
            Self::Dkgni => DKGNI,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Fgd => "基盤地図情報",
            Self::Dkgd => "数値地図（国土基本情報）",
            Self::Dkgni => "電子国土基本図（地名情報）",
        }
    }
}

pub fn format_id(data: &[u8]) -> Option<&'static str> {
    let schema = xml_schema(data).or_else(|| fgd_archive(data).map(|(_, _, schema)| schema))?;
    Some(match schema {
        Schema::Fgd => "fgd-gml",
        Schema::Dkgd => "dkgd-gml",
        Schema::Dkgni => "dkgni-gml",
    })
}

pub fn is_gsi_vector(data: &[u8]) -> bool {
    format_id(data).is_some()
}

fn file_schema_and_mesh(name: &str) -> Option<(Schema, &str)> {
    let file = name.rsplit('/').next()?;
    let (schema, remainder) = [
        (Schema::Fgd, "FG-GML-"),
        (Schema::Dkgd, "DKG-GML-"),
        (Schema::Dkgni, "DKGNI-GML-"),
    ]
    .into_iter()
    .find_map(|(schema, prefix)| file.strip_prefix(prefix).map(|rest| (schema, rest)))?;
    let mut parts = remainder.strip_suffix(".xml")?.split('-');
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
    .then_some((schema, mesh))
}

fn fgd_archive(data: &[u8]) -> Option<(crate::zip::Archive<'_>, Vec<String>, Schema)> {
    if !data.starts_with(b"PK\x03\x04") {
        return None;
    }
    let archive = crate::zip::Archive::new(data).ok()?;
    let mut names = archive.names();
    names.retain(|name| file_schema_and_mesh(name).is_some());
    names.sort_unstable();
    let first_schema = file_schema_and_mesh(names.first()?)?.0;
    let schema = if first_schema == Schema::Dkgni
        && names.iter().any(|name| {
            file_schema_and_mesh(name).is_some_and(|(schema, _)| schema == Schema::Dkgd)
        }) {
        Schema::Dkgd
    } else {
        first_schema
    };
    Some((archive, names, schema))
}

fn xml_schema(data: &[u8]) -> Option<Schema> {
    let header = data.get(..4096).unwrap_or(data);
    let text = String::from_utf8_lossy(header);
    if !text.contains(FGD) && !text.contains(DKGD) && !text.contains(DKGNI) {
        return None;
    }
    let mut reader = NsReader::from_reader(header);
    loop {
        match reader.read_resolved_event() {
            Ok((ResolveResult::Bound(ns), Event::Start(element) | Event::Empty(element)))
                if element.local_name().as_ref() == "Dataset" =>
            {
                return match ns.as_ref() {
                    FGD => Some(Schema::Fgd),
                    DKGD => Some(Schema::Dkgd),
                    DKGNI => Some(Schema::Dkgni),
                    _ => None,
                };
            }
            Ok((_, Event::Decl(_) | Event::PI(_) | Event::Comment(_) | Event::Text(_))) => {}
            _ => return None,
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
    if !matches!(
        crs,
        "fguuid:jgd2011.bl" | "fguuid:jgd2024.bl" | "jpsuuid:jgd2011.bl" | "jpsuuid:jgd2024.bl"
    ) {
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

fn parse_xml(
    data: &[u8],
    source: &str,
    curves: &Curves<'_>,
    schema: Schema,
) -> Result<GisDataset, Error> {
    let doc = document(data)?;
    let root = doc.root_element();
    let namespace = schema.namespace();
    if !root.has_tag_name((namespace, "Dataset")) {
        return Err(Error::new("Expected a matching GSI vector Dataset"));
    }
    let mut dataset = GisDataset {
        format: format!("{}（JPGIS GML）", schema.title()),
        ..Default::default()
    };
    let mut keys = BTreeSet::new();
    for node in root
        .children()
        .filter(|n| n.tag_name().namespace() == Some(namespace))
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
            .filter(|n| n.tag_name().namespace() == Some(namespace))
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
        if node.has_tag_name((DKGD, "Anno"))
            && let Some(name) = feature
                .properties
                .get("knj")
                .or_else(|| feature.properties.get("kana"))
        {
            feature.properties.insert("name".into(), name.clone());
        }
        if schema == Schema::Dkgni
            && !feature.properties.contains_key("name")
            && let Some(name) = feature
                .properties
                .get("pfName")
                .or_else(|| feature.properties.get("kana"))
        {
            feature.properties.insert("name".into(), name.clone());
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
    let Some((archive, names, schema)) = fgd_archive(data) else {
        let schema = xml_schema(data).ok_or_else(|| Error::new("Expected a GSI vector Dataset"))?;
        let curves = build_curve_index(&[("", data)])?;
        return Ok((parse_xml(data, "", &curves, schema)?, Vec::new()));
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
        format: format!("{}（JPGIS GML ZIP）", schema.title()),
        ..Default::default()
    };
    let mut keys = BTreeSet::new();
    let mut layers = Vec::new();
    let mut place_features = Vec::new();
    for (name, bytes) in sources {
        let (file_schema, _) = file_schema_and_mesh(name).expect("selected GSI XML name");
        if (schema == Schema::Fgd) != (file_schema == Schema::Fgd) {
            return Err(Error::new(
                "ZIP に基盤地図情報と数値地図の XML が混在しています",
            ));
        }
        let part = parse_xml(bytes, name, &curves, file_schema)?;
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
        if file_schema == Schema::Dkgni {
            place_features.extend(part.features);
        } else {
            dataset.features.extend(part.features);
        }
    }
    // The preview has a label budget. In a mixed archive, show the place names first.
    place_features.append(&mut dataset.features);
    dataset.features = place_features;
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
                file_schema_and_mesh(&layer.name).map_or("", |(_, mesh)| mesh),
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
        // Elevation meshes are handled by gsi_dem, not the vector preview.
        let xml = dataset("<DEM/>");
        assert!(crate::gsi_dem::is_dem(xml.as_bytes()));
        let err = crate::extract::extract_to_markdown(Some("gml"), xml.as_bytes())
            .err()
            .expect("an empty DEM element is not a complete elevation mesh");
        assert!(err.to_string().contains("DEM"), "{err}");
        assert!(!is_gsi_vector(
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
        assert!(!is_gsi_vector(&archive(&[("doc.kml", "<kml/>")])));
        assert!(!is_gsi_vector(&archive(&[("shape.shp", "")])));
    }
    #[test]
    fn dkgd_annotation_retains_position_and_label() {
        let xml = format!(
            r#"<Dataset xmlns="{DKGD}" xmlns:gml="{GML}">
<Anno gml:id="a"><rID>record-1</rID><ftCode>0110</ftCode><pos>
<gml:Point srsName="fguuid:jgd2011.bl"><gml:pos>36 140</gml:pos></gml:Point>
</pos><knj>石岡</knj><kana>いしおか</kana></Anno>
</Dataset>"#
        );
        let zip = archive(&[("544022/DKG-GML-544022-Anno-20250114-0001.xml", &xml)]);
        for data in [xml.as_bytes(), zip.as_slice()] {
            let result = crate::extract::extract_to_markdown(None, data).unwrap();
            assert_eq!(result.format, "dkgd-gml");
            for value in ["record-1", "0110", "石岡"] {
                assert!(result.markdown.contains(value));
            }
            let svg = to_svg(data).unwrap();
            assert!(svg.contains("cx=\"140.000000\" cy=\"-36.000000\""));
            assert!(svg.contains(">石岡</text>"));
        }
    }
    #[test]
    fn dkgni_uses_place_and_facility_labels_in_national_map_zip() {
        let names = format!(
            r#"<Dataset xmlns="{DKGNI}" xmlns:gml="{GML}">
<NRPt gml:id="resident"><pos><gml:Point srsName="jpsuuid:jgd2011.bl"><gml:pos>36 140</gml:pos></gml:Point></pos><name>石岡</name><kana>いしおか</kana></NRPt>
<PFPt gml:id="facility"><pos><gml:Point srsName="jpsuuid:jgd2024.bl"><gml:pos>36.1 140.2</gml:pos></gml:Point></pos><pfName>石岡簡易裁判所</pfName><Address>石岡市府中1-6-3</Address></PFPt>
</Dataset>"#
        );
        let map = format!(r#"<Dataset xmlns="{DKGD}" xmlns:gml="{GML}"/>"#);
        let entry = "a/DKGNI/DKGNI-GML-544022-NRPt-20250114-0001.xml";
        let zip = archive(&[
            ("GML/DKG-GML-544022-BldA-20250114-0001.xml", &map),
            (entry, &names),
        ]);
        let standalone = archive(&[(entry, &names)]);
        for (bytes, format) in [
            (names.as_bytes(), "dkgni-gml"),
            (&standalone, "dkgni-gml"),
            (&zip, "dkgd-gml"),
        ] {
            let parsed = crate::extract::extract_to_markdown(None, bytes).unwrap();
            assert_eq!(parsed.format, format);
            assert!(parsed.markdown.contains("石岡市府中1-6-3"));
            let svg = to_svg(bytes).unwrap();
            assert!(svg.contains(">石岡</text>") && svg.contains(">石岡簡易裁判所</text>"));
            assert_eq!(svg.matches("<circle ").count(), 2);
        }
    }
}
