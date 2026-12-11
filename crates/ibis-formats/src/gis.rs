// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Pure-Rust GIS reader for GeoJSON (`.geojson`), ESRI Shapefile (`.shp`), and dBase (`.dbf`).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::{Error, Opened};

#[derive(Clone, Debug, PartialEq)]
pub enum GisGeometry {
    Point(f64, f64),
    LineString(Vec<(f64, f64)>),
    Polygon(Vec<Vec<(f64, f64)>>),
}

#[derive(Clone, Debug, Default)]
pub struct GisFeature {
    pub geometries: Vec<GisGeometry>,
    pub properties: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default)]
pub struct GisDataset {
    pub format: String,
    pub features: Vec<GisFeature>,
    pub property_keys: Vec<String>,
}

pub fn is_shp(data: &[u8]) -> bool {
    data.len() >= 100
        && u32::from_be_bytes(data[0..4].try_into().unwrap()) == 9994
        && u32::from_le_bytes(data[28..32].try_into().unwrap()) == 1000
}

pub fn is_dbf(data: &[u8]) -> bool {
    if data.len() < 33 {
        return false;
    }
    let ver = data[0];
    if !matches!(ver, 0x02 | 0x03 | 0x04 | 0x05 | 0x30 | 0x31 | 0x83 | 0x8B | 0xF5) {
        return false;
    }
    let header_len = u16::from_le_bytes(data[8..10].try_into().unwrap()) as usize;
    let record_len = u16::from_le_bytes(data[10..12].try_into().unwrap()) as usize;
    header_len >= 33
        && record_len > 0
        && header_len <= data.len()
        && data[header_len - 1] == 0x0D
}

pub fn is_geojson(data: &[u8]) -> bool {
    let trimmed = data
        .strip_prefix(b"\xEF\xBB\xBF")
        .unwrap_or(data);
    if trimmed.iter().copied().find(|byte| !byte.is_ascii_whitespace()) != Some(b'{') {
        return false;
    }
    let Ok(val) = serde_json::from_slice::<Value>(trimmed) else {
        return false;
    };
    matches!(
        val.get("type").and_then(|v| v.as_str()),
        Some(
            "FeatureCollection"
                | "Feature"
                | "Point"
                | "MultiPoint"
                | "LineString"
                | "MultiLineString"
                | "Polygon"
                | "MultiPolygon"
                | "GeometryCollection"
        )
    )
}

pub fn is_kml(data: &[u8]) -> bool {
    crate::format_util::matches_xml_root(data, |name, _| name == "kml")
}

pub fn is_kmz(data: &[u8]) -> bool {
    if !data.starts_with(b"PK\x03\x04") {
        return false;
    }
    let Ok(archive) = crate::zip::Archive::new(data) else {
        return false;
    };
    archive
        .names()
        .iter()
        .any(|n| n.eq_ignore_ascii_case("doc.kml") || n.to_ascii_lowercase().ends_with(".kml"))
}

pub fn is_gpx(data: &[u8]) -> bool {
    crate::format_util::matches_xml_root(data, |name, _| name == "gpx")
}

pub fn is_shp_zip(data: &[u8]) -> bool {
    if !data.starts_with(b"PK\x03\x04") {
        return false;
    }
    let Ok(archive) = crate::zip::Archive::new(data) else {
        return false;
    };
    archive
        .names()
        .iter()
        .any(|n| n.to_ascii_lowercase().ends_with(".shp"))
}

pub fn is_gis(data: &[u8]) -> bool {
    is_shp(data)
        || is_dbf(data)
        || is_geojson(data)
        || is_kml(data)
        || is_kmz(data)
        || is_gpx(data)
        || is_shp_zip(data)
}

pub fn parse_geojson(data: &[u8]) -> Result<GisDataset, Error> {
    geojson_dataset(&geojson_value(data)?)
}

pub(super) fn geojson_value(data: &[u8]) -> Result<Value, Error> {
    let trimmed = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    serde_json::from_slice(trimmed).map_err(|e| Error::new(format!("invalid GeoJSON: {e}")))
}

pub(super) fn geojson_dataset(val: &Value) -> Result<GisDataset, Error> {
    let mut ds = GisDataset {
        format: "GeoJSON".into(),
        ..Default::default()
    };
    match val.get("type").and_then(|v| v.as_str()) {
        Some("FeatureCollection") => {
            if let Some(arr) = val.get("features").and_then(|v| v.as_array()) {
                for f in arr {
                    push_geojson_feature(f, &mut ds);
                }
            }
        }
        Some("Feature") => push_geojson_feature(val, &mut ds),
        Some(_) => {
            let mut feat = GisFeature::default();
            collect_geojson_geometry(val, &mut feat.geometries);
            ds.features.push(feat);
        }
        None => return Err(Error::new("GeoJSON missing \"type\" field")),
    }
    Ok(ds)
}

fn push_geojson_feature(f: &Value, ds: &mut GisDataset) {
    let mut feat = GisFeature::default();
    if let Some(geom) = f.get("geometry") {
        collect_geojson_geometry(geom, &mut feat.geometries);
    }
    if let Some(props) = f.get("properties").and_then(|v| v.as_object()) {
        for (k, v) in props {
            if !ds.property_keys.contains(k) {
                ds.property_keys.push(k.clone());
            }
            let s = match v {
                Value::Null => String::new(),
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            feat.properties.insert(k.clone(), s);
        }
    }
    ds.features.push(feat);
}

fn collect_geojson_geometry(geom: &Value, out: &mut Vec<GisGeometry>) {
    let Some(kind) = geom.get("type").and_then(|v| v.as_str()) else {
        return;
    };
    let coords = geom.get("coordinates");
    match kind {
        "Point" => {
            if let Some(pt) = coords.and_then(as_point) {
                out.push(GisGeometry::Point(pt.0, pt.1));
            }
        }
        "MultiPoint" => {
            if let Some(arr) = coords.and_then(|v| v.as_array()) {
                for p in arr.iter().filter_map(as_point) {
                    out.push(GisGeometry::Point(p.0, p.1));
                }
            }
        }
        "LineString" => {
            if let Some(pts) = coords.and_then(as_ring) {
                out.push(GisGeometry::LineString(pts));
            }
        }
        "MultiLineString" => {
            if let Some(arr) = coords.and_then(|v| v.as_array()) {
                for line in arr.iter().filter_map(as_ring) {
                    out.push(GisGeometry::LineString(line));
                }
            }
        }
        "Polygon" => {
            if let Some(rings) = coords.and_then(as_rings) {
                out.push(GisGeometry::Polygon(rings));
            }
        }
        "MultiPolygon" => {
            if let Some(arr) = coords.and_then(|v| v.as_array()) {
                for rings in arr.iter().filter_map(as_rings) {
                    out.push(GisGeometry::Polygon(rings));
                }
            }
        }
        "GeometryCollection" => {
            if let Some(geoms) = geom.get("geometries").and_then(|v| v.as_array()) {
                for g in geoms {
                    collect_geojson_geometry(g, out);
                }
            }
        }
        _ => {}
    }
}

fn as_point(v: &Value) -> Option<(f64, f64)> {
    let arr = v.as_array()?;
    Some((arr.first()?.as_f64()?, arr.get(1)?.as_f64()?))
}

fn as_ring(v: &Value) -> Option<Vec<(f64, f64)>> {
    let arr = v.as_array()?;
    Some(arr.iter().filter_map(as_point).collect())
}

fn as_rings(v: &Value) -> Option<Vec<Vec<(f64, f64)>>> {
    let arr = v.as_array()?;
    Some(arr.iter().filter_map(as_ring).collect())
}

pub fn parse_shp(data: &[u8]) -> Result<GisDataset, Error> {
    parse_shp_selected(data, None)
}

pub(super) fn parse_shp_selected(
    data: &[u8],
    bounds: Option<crate::mlit_gis::Bounds>,
) -> Result<GisDataset, Error> {
    if !is_shp(data) {
        return Err(Error::new("not an ESRI Shapefile (.shp)"));
    }
    let shape_type = u32::from_le_bytes(data[32..36].try_into().unwrap());
    let mut ds = GisDataset {
        format: format!("ESRI Shapefile (type {shape_type})"),
        ..Default::default()
    };
    let mut pos = 100usize;
    while pos + 8 <= data.len() {
        let _rec_num = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap());
        let content_words = u32::from_be_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize;
        pos += 8;
        let content_bytes = content_words.saturating_mul(2);
        if content_bytes < 4 || content_bytes > data.len() - pos {
            break;
        }
        let rec = &data[pos..pos + content_bytes];
        pos += content_bytes;
        let rec_type = u32::from_le_bytes(rec[0..4].try_into().unwrap());
        let mut feat = GisFeature::default();
        if bounds.is_some_and(|bounds| {
            let coord = |i| f64::from_le_bytes(rec[i..i + 8].try_into().unwrap());
            match rec_type {
                1 | 11 | 21 if rec.len() >= 20 => !bounds.includes_point(coord(4), coord(12)),
                3 | 5 | 13 | 15 | 23 | 25 if rec.len() >= 44 => {
                    !bounds.overlaps_envelope(coord(4), coord(12), coord(20), coord(28))
                }
                _ => true,
            }
        }) {
            ds.features.push(feat);
            continue;
        }
        match rec_type {
            1 | 11 | 21 if rec.len() >= 20 => {
                let x = f64::from_le_bytes(rec[4..12].try_into().unwrap());
                let y = f64::from_le_bytes(rec[12..20].try_into().unwrap());
                feat.geometries.push(GisGeometry::Point(x, y));
            }
            3 | 5 | 13 | 15 | 23 | 25 if rec.len() >= 44 => {
                let num_parts = u32::from_le_bytes(rec[36..40].try_into().unwrap()) as usize;
                let num_points = u32::from_le_bytes(rec[40..44].try_into().unwrap()) as usize;
                let parts_start = 44usize;
                let pts_start = parts_start + num_parts * 4;
                if pts_start + num_points * 16 <= rec.len() {
                    let mut parts = Vec::with_capacity(num_parts);
                    for p in 0..num_parts {
                        let off = parts_start + p * 4;
                        parts.push(u32::from_le_bytes(rec[off..off + 4].try_into().unwrap()) as usize);
                    }
                    let mut pts = Vec::with_capacity(num_points);
                    for p in 0..num_points {
                        let off = pts_start + p * 16;
                        let x = f64::from_le_bytes(rec[off..off + 8].try_into().unwrap());
                        let y = f64::from_le_bytes(rec[off + 8..off + 16].try_into().unwrap());
                        pts.push((x, y));
                    }
                    let mut rings = Vec::with_capacity(num_parts);
                    for idx in 0..num_parts {
                        let start = parts[idx];
                        let end = parts.get(idx + 1).copied().unwrap_or(num_points);
                        if start < end && end <= pts.len() {
                            rings.push(pts[start..end].to_vec());
                        }
                    }
                    if matches!(rec_type, 3 | 13 | 23) {
                        for r in rings {
                            feat.geometries.push(GisGeometry::LineString(r));
                        }
                    } else if !rings.is_empty() {
                        feat.geometries.push(GisGeometry::Polygon(rings));
                    }
                }
            }
            _ => {}
        }
        ds.features.push(feat);
    }
    Ok(ds)
}

pub fn parse_dbf(data: &[u8]) -> Result<(Vec<String>, Vec<Vec<String>>), Error> {
    let (headers, rows) = parse_dbf_records(data)?;
    Ok((headers.into_iter().map(|field| field.name).collect(), rows.into_iter().flatten().collect()))
}

type DbfRecords = (Vec<DbfField>, Vec<Option<Vec<String>>>);

#[derive(Clone, Debug)]
pub(super) struct DbfField {
    pub name: String,
    pub kind: u8,
    pub(super) length: usize,
}

fn parse_dbf_records(data: &[u8]) -> Result<DbfRecords, Error> {
    dbf_records(data, None, |_| true)
}

pub(super) fn dbf_records(
    data: &[u8],
    encoding: Option<&'static encoding_rs::Encoding>,
    mut select_record: impl FnMut(usize) -> bool,
) -> Result<DbfRecords, Error> {
    if !is_dbf(data) {
        return Err(Error::new("not a dBase (.dbf) file"));
    }
    let decode = |bytes: &[u8]| match encoding {
        Some(encoding) => encoding.decode_without_bom_handling_and_without_replacement(bytes)
            .map(|text| text.into_owned())
            .ok_or_else(|| Error::new(format!("DBF contains invalid {} text", encoding.name()))),
        None => Ok(decode_dbf_str(bytes)),
    };
    let num_records = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    let header_len = u16::from_le_bytes(data[8..10].try_into().unwrap()) as usize;
    let record_len = u16::from_le_bytes(data[10..12].try_into().unwrap()) as usize;

    let mut fields = Vec::new();
    let mut off = 32usize;
    while off + 32 <= header_len && data[off] != 0x0D {
        let name_raw = &data[off..off + 11];
        let name_end = name_raw.iter().position(|&b| b == 0).unwrap_or(11);
        fields.push(DbfField {
            name: decode(&name_raw[..name_end])?,
            kind: data[off + 11].to_ascii_uppercase(),
            length: usize::from(data[off + 16]),
        });
        off += 32;
    }
    let mut rows = Vec::new();
    let mut rec_off = header_len;
    for index in 0..num_records {
        if rec_off + record_len > data.len() {
            break;
        }
        let rec = &data[rec_off..rec_off + record_len];
        rec_off += record_len;
        if rec[0] == b'*' || !select_record(index) {
            rows.push(None);
            continue;
        }
        let mut row = Vec::with_capacity(fields.len());
        let mut f_off = 1usize;
        for field in &fields {
            let end = f_off + field.length;
            if let Some(bytes) = rec.get(f_off..end) {
                row.push(decode(bytes)?
                    .trim_matches(|ch: char| ch == '\0' || ch.is_whitespace())
                    .to_string());
            } else {
                row.push(String::new());
            }
            f_off = end;
        }
        rows.push(Some(row));
    }
    Ok((fields, rows))
}

fn decode_dbf_str(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => {
            let (cow, _, _) = encoding_rs::SHIFT_JIS.decode(bytes);
            cow.into_owned()
        }
    }
}

fn parse_kml_coords(text: &str) -> Vec<(f64, f64)> {
    text.split_whitespace()
        .filter_map(|token| {
            let mut parts = token.split(',');
            let lon = parts.next()?.trim().parse::<f64>().ok()?;
            let lat = parts.next()?.trim().parse::<f64>().ok()?;
            Some((lon, lat))
        })
        .collect()
}

pub fn parse_kml(data: &[u8]) -> Result<GisDataset, Error> {
    let doc = crate::xml::parse_format(data, "KML is not valid UTF-8", |error| {
        Error::xml("KML", error)
    })?;
    let mut ds = GisDataset {
        format: "KML (Keyhole Markup Language)".into(),
        ..Default::default()
    };
    let mut keys = std::collections::BTreeSet::new();

    for pm in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "Placemark")
    {
        let mut feat = GisFeature::default();
        for child in pm.children().filter(|n| n.is_element()) {
            match child.tag_name().name() {
                "name" => {
                    if let Some(t) = child.text().map(str::trim).filter(|s| !s.is_empty()) {
                        keys.insert("name".to_string());
                        feat.properties.insert("name".to_string(), t.to_string());
                    }
                }
                "description" => {
                    if let Some(t) = child.text().map(str::trim).filter(|s| !s.is_empty()) {
                        keys.insert("description".to_string());
                        feat.properties
                            .insert("description".to_string(), t.to_string());
                    }
                }
                "ExtendedData" => {
                    for data_node in child
                        .descendants()
                        .filter(|n| n.is_element() && n.tag_name().name() == "Data")
                    {
                        if let Some(k) = data_node.attribute("name") {
                            if let Some(val) = data_node
                                .children()
                                .find(|c| c.is_element() && c.tag_name().name() == "value")
                                .and_then(|v| v.text())
                                .map(str::trim)
                            {
                                keys.insert(k.to_string());
                                feat.properties.insert(k.to_string(), val.to_string());
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        for geom in pm.descendants().filter(|n| n.is_element()) {
            match geom.tag_name().name() {
                "Point" => {
                    if let Some(coords) = geom
                        .descendants()
                        .find(|n| n.is_element() && n.tag_name().name() == "coordinates")
                        .and_then(|c| c.text())
                    {
                        if let Some(&(lon, lat)) = parse_kml_coords(coords).first() {
                            feat.geometries.push(GisGeometry::Point(lon, lat));
                        }
                    }
                }
                "LineString" => {
                    if let Some(coords) = geom
                        .descendants()
                        .find(|n| n.is_element() && n.tag_name().name() == "coordinates")
                        .and_then(|c| c.text())
                    {
                        let pts = parse_kml_coords(coords);
                        if pts.len() >= 2 {
                            feat.geometries.push(GisGeometry::LineString(pts));
                        }
                    }
                }
                "Polygon" => {
                    let mut rings = Vec::new();
                    for ring_node in geom
                        .descendants()
                        .filter(|n| n.is_element() && n.tag_name().name() == "LinearRing")
                    {
                        if let Some(coords) = ring_node
                            .descendants()
                            .find(|n| n.is_element() && n.tag_name().name() == "coordinates")
                            .and_then(|c| c.text())
                        {
                            let pts = parse_kml_coords(coords);
                            if pts.len() >= 3 {
                                rings.push(pts);
                            }
                        }
                    }
                    if !rings.is_empty() {
                        feat.geometries.push(GisGeometry::Polygon(rings));
                    }
                }
                _ => {}
            }
        }
        if !feat.geometries.is_empty() || !feat.properties.is_empty() {
            ds.features.push(feat);
        }
    }
    ds.property_keys = keys.into_iter().collect();
    Ok(ds)
}

pub fn parse_kmz(data: &[u8]) -> Result<GisDataset, Error> {
    let archive = crate::zip::Archive::new(data)?;
    let kml_name = archive
        .names()
        .into_iter()
        .find(|n| n.eq_ignore_ascii_case("doc.kml"))
        .or_else(|| {
            archive
                .names()
                .into_iter()
                .find(|n| n.to_ascii_lowercase().ends_with(".kml"))
        })
        .ok_or_else(|| Error::new("KMZ archive does not contain a .kml file"))?;
    let bytes = archive
        .read(&kml_name)?
        .ok_or_else(|| Error::new("Missing KML entry in KMZ"))?;
    let mut ds = parse_kml(&bytes)?;
    ds.format = "KMZ (Compressed KML)".into();
    Ok(ds)
}

pub fn parse_gpx(data: &[u8]) -> Result<GisDataset, Error> {
    let doc = crate::xml::parse_format(data, "GPX is not valid UTF-8", |error| {
        Error::xml("GPX", error)
    })?;
    let mut ds = GisDataset {
        format: "GPX (GPS Exchange Format)".into(),
        ..Default::default()
    };
    let mut keys = std::collections::BTreeSet::new();

    for node in doc.descendants().filter(|n| n.is_element()) {
        match node.tag_name().name() {
            "wpt" => {
                if let (Some(lat), Some(lon)) = (
                    node.attribute("lat").and_then(|v| v.parse::<f64>().ok()),
                    node.attribute("lon").and_then(|v| v.parse::<f64>().ok()),
                ) {
                    let mut feat = GisFeature::default();
                    feat.geometries.push(GisGeometry::Point(lon, lat));
                    keys.insert("type".to_string());
                    feat.properties
                        .insert("type".to_string(), "waypoint".to_string());
                    if let Some(name) = node
                        .children()
                        .find(|c| c.is_element() && c.tag_name().name() == "name")
                        .and_then(|c| c.text())
                        .map(str::trim)
                    {
                        keys.insert("name".to_string());
                        feat.properties.insert("name".to_string(), name.to_string());
                    }
                    ds.features.push(feat);
                }
            }
            "trk" | "rte" => {
                let kind_label = if node.tag_name().name() == "trk" {
                    "track"
                } else {
                    "route"
                };
                let mut feat = GisFeature::default();
                keys.insert("type".to_string());
                feat.properties
                    .insert("type".to_string(), kind_label.to_string());
                if let Some(name) = node
                    .children()
                    .find(|c| c.is_element() && c.tag_name().name() == "name")
                    .and_then(|c| c.text())
                    .map(str::trim)
                {
                    keys.insert("name".to_string());
                    feat.properties.insert("name".to_string(), name.to_string());
                }
                let pt_tag = if kind_label == "track" { "trkpt" } else { "rtept" };
                let pts: Vec<(f64, f64)> = node
                    .descendants()
                    .filter(|n| n.is_element() && n.tag_name().name() == pt_tag)
                    .filter_map(|p| {
                        let lat = p.attribute("lat")?.parse::<f64>().ok()?;
                        let lon = p.attribute("lon")?.parse::<f64>().ok()?;
                        Some((lon, lat))
                    })
                    .collect();
                if pts.len() >= 2 {
                    feat.geometries.push(GisGeometry::LineString(pts));
                }
                if !feat.geometries.is_empty() {
                    ds.features.push(feat);
                }
            }
            _ => {}
        }
    }
    ds.property_keys = keys.into_iter().collect();
    Ok(ds)
}

pub fn parse_shp_with_dbf(shp: &[u8], dbf: Option<&[u8]>) -> Result<GisDataset, Error> {
    let mut ds = parse_shp(shp)?;
    if let Some(dbf_bytes) = dbf
        && let Ok((headers, rows)) = parse_dbf_records(dbf_bytes)
    {
        ds.format = "ESRI Shapefile (.shp + .dbf)".into();
        ds.property_keys = headers.into_iter().map(|field| field.name).collect();
        for (feat, row) in ds.features.iter_mut().zip(rows.into_iter()) {
            let Some(row) = row else { continue };
            for (key, value) in ds.property_keys.iter().zip(row) {
                if !value.is_empty() {
                    feat.properties.insert(key.clone(), value);
                }
            }
        }
    }
    Ok(ds)
}

struct ShapefileLayer {
    name: String,
    dataset: GisDataset,
}

fn shapefile_layers(data: &[u8]) -> Result<Vec<ShapefileLayer>, Error> {
    const MAX_LAYERS: usize = 128;
    const MAX_EXPANSION: usize = 256 * 1024 * 1024;
    let archive = crate::zip::Archive::new(data)?;
    let mut names = archive.names();
    names.sort_unstable();
    let shapes: Vec<_> = names.iter()
        .filter(|name| name.to_ascii_lowercase().ends_with(".shp")).collect();
    if shapes.is_empty() {
        return Err(Error::new("ZIP archive does not contain a .shp file"));
    }
    if shapes.len() > MAX_LAYERS {
        return Err(Error::new("ZIP archive contains too many Shapefile layers"));
    }
    let mut remaining = MAX_EXPANSION;
    let mut read = |name: &str| -> Result<Vec<u8>, Error> {
        let bytes = archive.read_bounded(name, remaining)?
            .ok_or_else(|| Error::new(format!("Missing ZIP entry: {name}")))?;
        remaining -= bytes.len();
        Ok(bytes)
    };
    let mut layers = Vec::with_capacity(shapes.len());
    for name in shapes {
        let (stem, _) = name.rsplit_once('.').expect("matched the Shapefile suffix");
        let expected_dbf = format!("{stem}.dbf");
        let shp = read(name)?;
        let dbf = names.iter()
            .find(|other| other.as_str() == expected_dbf)
            .or_else(|| {
                let mut matches = names.iter().filter(|other| other.eq_ignore_ascii_case(&expected_dbf));
                matches.next().filter(|_| matches.next().is_none())
            }).map(|name| read(name)).transpose()?;
        layers.push(ShapefileLayer {
            name: name.clone(),
            dataset: parse_shp_with_dbf(&shp, dbf.as_deref())?,
        });
    }
    Ok(layers)
}

fn merge_shapefile_layers(mut layers: Vec<ShapefileLayer>) -> GisDataset {
    if layers.len() == 1 {
        return layers.pop().expect("one layer").dataset;
    }
    let mut result = GisDataset { format: "ESRI Shapefile ZIP".into(), ..Default::default() };
    let mut keys = BTreeSet::new();
    for layer in layers {
        keys.extend(layer.dataset.property_keys);
        result.features.extend(layer.dataset.features);
    }
    result.property_keys.extend(keys);
    result
}

pub fn parse_shp_zip(data: &[u8]) -> Result<GisDataset, Error> {
    Ok(merge_shapefile_layers(shapefile_layers(data)?))
}

fn shapefile_layers_markdown(layers: &[ShapefileLayer]) -> String {
    if let [layer] = layers {
        return dataset_to_markdown(&layer.dataset);
    }
    let count: usize = layers.iter().map(|layer| layer.dataset.features.len()).sum();
    let mut markdown = format!("# ESRI Shapefile ZIP\n\n- **Features:** {count}\n");
    let rows_per_layer = (500 / layers.len()).max(1);
    for layer in layers {
        let name = layer.name.replace(['\n', '\r'], " ");
        let count = layer.dataset.features.len();
        markdown.push_str(&format!("\n## {name}\n\n- **Features:** {count}\n"));
        let keys = &layer.dataset.property_keys;
        if !keys.is_empty() {
            markdown.push('\n');
            let rows = attribute_rows(&layer.dataset, rows_per_layer);
            markdown.push_str(&render_table_markdown("Attributes", keys, &rows));
        }
    }
    markdown
}

fn shapefile_zip_markdown(data: &[u8], layers: &[ShapefileLayer]) -> String {
    let markdown = shapefile_layers_markdown(layers);
    let metadata = crate::mlit_gis::preview_metadata(data);
    if let Some((heading, body)) = markdown.split_once("\n")
        && !metadata.is_empty()
    {
        return format!("{heading}\n{metadata}{body}");
    }
    markdown
}

pub(crate) fn preview_shp_zip(data: &[u8]) -> Result<(String, Option<String>), Error> {
    let layers = shapefile_layers(data)?;
    let markdown = shapefile_zip_markdown(data, &layers);
    Ok((markdown, dataset_to_svg(&merge_shapefile_layers(layers)).ok()))
}

fn feature_label(f: &GisFeature) -> Option<&str> {
    for key in ["name", "NAME", "Name", "名称", "label", "LABEL"] {
        if let Some(v) = f.properties.get(key) {
            if !v.trim().is_empty() {
                return Some(v.trim());
            }
        }
    }
    f.properties
        .values()
        .find(|v| !v.trim().is_empty())
        .map(String::as_str)
}

pub(super) fn escape_svg_text(s: &str) -> String {
    crate::format_util::escape_xml(s)
}

pub fn dataset_to_svg(ds: &GisDataset) -> Result<String, Error> {
    dataset_to_svg_with_line_stroke(ds, None)
}

pub(crate) fn dataset_to_svg_with_line_stroke(
    ds: &GisDataset,
    line_stroke: Option<&str>,
) -> Result<String, Error> {
    render_svg(ds, line_stroke, None)
}

pub(super) fn dataset_to_linked_svg(ds: &GisDataset, area_count: usize) -> Result<String, Error> {
    render_svg(ds, None, Some(area_count))
}

fn render_svg(
    ds: &GisDataset,
    line_stroke: Option<&str>,
    row_offset: Option<usize>,
) -> Result<String, Error> {
    let line_style = line_stroke.map_or_else(String::new, |color| {
        format!(" stroke=\"{}\"", escape_svg_text(color))
    });
    let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
    let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut expand = |x: f64, y: f64| {
        if x.is_finite() && y.is_finite() {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    };
    for f in &ds.features {
        for g in &f.geometries {
            match g {
                GisGeometry::Point(x, y) => expand(*x, *y),
                GisGeometry::LineString(pts) => {
                    for &(x, y) in pts {
                        expand(x, y);
                    }
                }
                GisGeometry::Polygon(rings) => {
                    for r in rings {
                        for &(x, y) in r {
                            expand(x, y);
                        }
                    }
                }
            }
        }
    }
    if !min_x.is_finite() {
        return Err(Error::new("GIS dataset contains no coordinates"));
    }
    let span_x = (max_x - min_x).max(0.0001);
    let span_y = (max_y - min_y).max(0.0001);
    let pad = span_x.max(span_y) * 0.05;
    let vb_x = min_x - pad;
    let vb_y = -(max_y + pad);
    let vb_w = span_x + 2.0 * pad;
    let vb_h = span_y + 2.0 * pad;
    let stroke_w = vb_w.max(vb_h) / 400.0;
    let pt_r = vb_w.max(vb_h) / 140.0;
    let font_sz = vb_w.max(vb_h) / 55.0;

    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{vb_x:.6} {vb_y:.6} {vb_w:.6} {vb_h:.6}\">\n\
         <rect x=\"{vb_x:.6}\" y=\"{vb_y:.6}\" width=\"{vb_w:.6}\" height=\"{vb_h:.6}\" fill=\"#ffffff\"/>\n\
         <g stroke=\"#1d4ed8\" stroke-width=\"{stroke_w:.6}\" fill=\"#93c5fd\" fill-opacity=\"0.35\">\n"
    );
    let mut labels_svg = String::new();
    let mut label_count = 0usize;

    for (index, f) in ds.features.iter().enumerate() {
        let row = row_offset.and_then(|offset| index.checked_sub(offset));
        if let Some(row) = row {
            svg.push_str(&format!("<g data-gis-row=\"{row}\">"));
        }
        let mut anchor: Option<(f64, f64)> = None;
        for g in &f.geometries {
            match g {
                GisGeometry::Point(x, y) => {
                    if anchor.is_none() {
                        anchor = Some((*x, *y));
                    }
                    svg.push_str(&format!(
                        "  <circle cx=\"{x:.6}\" cy=\"{:.6}\" r=\"{pt_r:.6}\" fill=\"#dc2626\" stroke=\"none\"/>\n",
                        -y
                    ));
                }
                GisGeometry::LineString(pts) if !pts.is_empty() => {
                    if anchor.is_none() {
                        anchor = Some(pts[pts.len() / 2]);
                    }
                    let s: String = pts
                        .iter()
                        .map(|(x, y)| format!("{x:.6},{:.6}", -y))
                        .collect::<Vec<_>>()
                        .join(" ");
                    svg.push_str(&format!("  <polyline points=\"{s}\" fill=\"none\"{line_style}/>\n"));
                }
                GisGeometry::Polygon(rings) => {
                    if anchor.is_none() {
                        if let Some(ring) = rings.first().filter(|r| !r.is_empty()) {
                            let cx = ring.iter().map(|p| p.0).sum::<f64>() / ring.len() as f64;
                            let cy = ring.iter().map(|p| p.1).sum::<f64>() / ring.len() as f64;
                            anchor = Some((cx, cy));
                        }
                    }
                    let mut d = String::new();
                    for ring in rings {
                        for (idx, (x, y)) in ring.iter().enumerate() {
                            if idx == 0 {
                                d.push_str(&format!("M {x:.6} {:.6} ", -y));
                            } else {
                                d.push_str(&format!("L {x:.6} {:.6} ", -y));
                            }
                        }
                        if !ring.is_empty() {
                            d.push_str("Z ");
                        }
                    }
                    if !d.is_empty() {
                        svg.push_str(&format!("  <path d=\"{}\" fill-rule=\"evenodd\"/>\n", d.trim()));
                    }
                }
                _ => {}
            }
        }
        if row.is_some() {
            svg.push_str("</g>\n");
        }
        if row_offset.is_none() && label_count < 80 {
            if let (Some((ax, ay)), Some(lbl)) = (anchor, feature_label(f)) {
                label_count += 1;
                let short: String = lbl.chars().take(20).collect();
                labels_svg.push_str(&format!(
                    "  <text x=\"{ax:.6}\" y=\"{:.6}\" font-family=\"sans-serif\" font-size=\"{font_sz:.6}\" fill=\"#0f172a\" text-anchor=\"middle\">{}</text>\n",
                    -ay - pt_r * 1.3,
                    escape_svg_text(&short)
                ));
            }
        }
    }
    svg.push_str("</g>\n");
    if !labels_svg.is_empty() {
        svg.push_str("<g>\n");
        svg.push_str(&labels_svg);
        svg.push_str("</g>\n");
    }
    svg.push_str("</svg>\n");
    Ok(svg)
}

fn parse_vector_data(data: &[u8]) -> Result<GisDataset, Error> {
    if is_shp(data) {
        parse_shp(data)
    } else if is_shp_zip(data) {
        parse_shp_zip(data)
    } else if is_geojson(data) {
        parse_geojson(data)
    } else if is_kml(data) {
        parse_kml(data)
    } else if is_kmz(data) {
        parse_kmz(data)
    } else if is_gpx(data) {
        parse_gpx(data)
    } else {
        Err(Error::new("unsupported GIS vector format"))
    }
}

pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    dataset_to_svg(&parse_vector_data(data)?)
}

pub fn to_svg_with_dbf(shp: &[u8], dbf: &[u8]) -> Result<String, Error> {
    let ds = parse_shp_with_dbf(shp, Some(dbf))?;
    dataset_to_svg(&ds)
}

fn attribute_rows(ds: &GisDataset, limit: usize) -> Vec<Vec<String>> {
    ds.features.iter().take(limit).map(|feature| {
        ds.property_keys.iter().map(|key| {
            feature.properties.get(key).cloned().unwrap_or_default()
        }).collect()
    }).collect()
}

pub fn dataset_to_markdown(ds: &GisDataset) -> String {
    let mut md = format!("# {}\n\n- **Features:** {}\n", ds.format, ds.features.len());
    if !ds.property_keys.is_empty() {
        let rows = attribute_rows(ds, 500);
        md.push('\n');
        md.push_str(&render_table_markdown("Attributes", &ds.property_keys, &rows));
    }
    md
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    if is_shp_zip(data) {
        return Ok(shapefile_zip_markdown(data, &shapefile_layers(data)?));
    }
    if is_dbf(data) {
        let (headers, rows) = parse_dbf(data)?;
        return Ok(render_table_markdown("dBase (.dbf) Attribute Table", &headers, &rows));
    }
    Ok(dataset_to_markdown(&parse_vector_data(data)?))
}

pub fn to_markdown_with_dbf(shp: &[u8], dbf: &[u8]) -> Result<String, Error> {
    let ds = parse_shp_with_dbf(shp, Some(dbf))?;
    Ok(dataset_to_markdown(&ds))
}

/// Open a standalone dBase (`.dbf`) file as a multi-sheet XLSX workbook (`概要` + `テーブル`).
pub fn open_dbf_workbook(data: &[u8]) -> Result<crate::Opened, Error> {
    let (headers, rows) = parse_dbf(data)?;
    let text_cell = |s: &str| ibis_doc_model::CellValue::Text(s.to_string().into());
    crate::workbook_assembly::assemble(|tpl| {
        let info_rows = vec![
            vec![text_cell("項目"), text_cell("値")],
            vec![text_cell("Format"), text_cell("dBase (.dbf)")],
            vec![
                text_cell("Columns"),
                ibis_doc_model::CellValue::Number(headers.len() as f64),
            ],
            vec![
                text_cell("Rows"),
                ibis_doc_model::CellValue::Number(rows.len() as f64),
            ],
        ];
        let mut table_rows = Vec::with_capacity(rows.len().min(10_000) + 1);
        table_rows.push(headers.iter().map(|h| text_cell(h)).collect());
        for row in rows.into_iter().take(10_000) {
            table_rows.push(row.into_iter().map(|v| text_cell(&v)).collect());
        }
        Ok(vec![
            (
                "概要".to_string(),
                crate::workbook_assembly::table_sheet(tpl, info_rows)?,
            ),
            (
                "テーブル".to_string(),
                crate::workbook_assembly::table_sheet(tpl, table_rows)?,
            ),
        ])
    })
}

fn render_table_markdown(title: &str, headers: &[String], rows: &[Vec<String>]) -> String {
    let mut md = format!("## {title} ({} rows)\n\n|", rows.len());
    for h in headers {
        md.push_str(&format!(" {} |", h.replace('|', "\\|")));
    }
    md.push_str("\n|");
    for _ in headers {
        md.push_str(" --- |");
    }
    md.push('\n');
    for row in rows.iter().take(500) {
        md.push('|');
        for cell in row {
            md.push_str(&format!(
                " {} |",
                cell.replace('|', "\\|").replace(['\r', '\n'], " ")
            ));
        }
        md.push('\n');
    }
    md
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_geojson_and_renders_svg_and_markdown() {
        let gj = r#"{"type":"FeatureCollection","features":[
            {"type":"Feature","properties":{"name":"庁舎"},"geometry":{"type":"Point","coordinates":[139.75,35.68]}},
            {"type":"Feature","properties":{"name":"道路"},"geometry":{"type":"LineString","coordinates":[[139.7,35.6],[139.8,35.7]]}}
        ]}"#.as_bytes();
        assert!(is_geojson(gj));
        let svg = to_svg(gj).unwrap();
        assert!(svg.contains("<circle"));
        assert!(svg.contains("<polyline"));
        let md = to_markdown(gj).unwrap();
        assert!(md.contains("庁舎"));
    }

    #[test]
    fn parses_synthetic_shp_point_and_dbf() {
        let mut shp = vec![0u8; 100 + 28];
        shp[0..4].copy_from_slice(&9994u32.to_be_bytes());
        shp[28..32].copy_from_slice(&1000u32.to_le_bytes());
        shp[32..36].copy_from_slice(&1u32.to_le_bytes());
        shp[100..104].copy_from_slice(&1u32.to_be_bytes());
        shp[104..108].copy_from_slice(&10u32.to_be_bytes()); // 20 bytes
        shp[108..112].copy_from_slice(&1u32.to_le_bytes()); // Point
        shp[112..120].copy_from_slice(&135.0f64.to_le_bytes());
        shp[120..128].copy_from_slice(&35.0f64.to_le_bytes());
        assert!(is_shp(&shp));
        let svg = to_svg(&shp).unwrap();
        assert!(svg.contains("<circle"));

        let mut dbf = vec![0u8; 65 + 11];
        dbf[0] = 0x03;
        dbf[4..8].copy_from_slice(&1u32.to_le_bytes());
        dbf[8..10].copy_from_slice(&65u16.to_le_bytes());
        dbf[10..12].copy_from_slice(&11u16.to_le_bytes());
        dbf[32..36].copy_from_slice(b"NAME");
        dbf[32 + 11] = b'C';
        dbf[32 + 16] = 10;
        dbf[64] = 0x0D;
        dbf[65] = b' ';
        dbf[66..76].copy_from_slice(b"Tokyo\0 \0  ");
        assert!(is_dbf(&dbf));
        let (headers, rows) = parse_dbf(&dbf).unwrap();
        assert_eq!(headers, vec!["NAME"]);
        assert_eq!(rows[0][0], "Tokyo");
        let wb = open_dbf_workbook(&dbf).unwrap();
        assert_eq!(wb.presentation.slides.len(), 2);
    }

    #[test]
    fn parses_kml_and_gpx_to_svg_and_markdown() {
        let kml = r#"<?xml version="1.0" encoding="UTF-8"?>
<kml xmlns="http://www.opengis.net/kml/2.2">
  <Document>
    <Placemark>
      <name>避難所A</name>
      <Point><coordinates>139.75,35.68,0</coordinates></Point>
    </Placemark>
    <Placemark>
      <name>避難経路</name>
      <LineString><coordinates>139.74,35.67,0 139.75,35.68,0</coordinates></LineString>
    </Placemark>
  </Document>
</kml>"#;
        assert!(is_kml(kml.as_bytes()));
        let svg = to_svg(kml.as_bytes()).unwrap();
        assert!(svg.contains("<circle"));
        assert!(svg.contains("<polyline"));
        let md = to_markdown(kml.as_bytes()).unwrap();
        assert!(md.contains("避難所A"));

        let gpx = r#"<?xml version="1.0" encoding="UTF-8"?>
<gpx version="1.1" xmlns="http://www.topografix.com/GPX/1/1">
  <wpt lat="35.68" lon="139.75"><name>拠点</name></wpt>
  <trk><name>巡回ルート</name><trkseg><trkpt lat="35.67" lon="139.74"/><trkpt lat="35.68" lon="139.75"/></trkseg></trk>
</gpx>"#;
        assert!(is_gpx(gpx.as_bytes()));
        let gpx_svg = to_svg(gpx.as_bytes()).unwrap();
        assert!(gpx_svg.contains("<circle"));
        assert!(gpx_svg.contains("<polyline"));
        let gpx_md = to_markdown(gpx.as_bytes()).unwrap();
        assert!(gpx_md.contains("巡回ルート"));
    }

    #[test]
    fn reads_stored_kmz_as_an_archive() {
        use ibis_ooxml::zip::{EntryMeta, Writer, crc32};

        let kml = br#"<kml xmlns="http://www.opengis.net/kml/2.2"><Placemark><name>Station</name><Point><coordinates>139,35</coordinates></Point></Placemark></kml>"#;
        let mut writer = Writer::new();
        writer.add_raw("doc.kml", EntryMeta::new(), 0, crc32(kml), kml.len(), kml).unwrap();
        let kmz = writer.finish().unwrap();
        assert!(is_kmz(&kmz));
        assert!(!is_kml(&kmz));
        assert!(to_svg(&kmz).unwrap().contains("<circle"));
        assert!(to_markdown(&kmz).unwrap().contains("Station"));
    }

    #[test]
    fn sniffs_geojson_collections_and_a_utf8_character_split_at_the_old_boundary() {
        let prefix = r#"{"type":"GeometryCollection","geometries":[{"type":"Point","coordinates":[139,35]}],"name":""#;
        let source = format!("{prefix}{}日\"}}", " ".repeat(4095 - prefix.len()));
        assert!(is_geojson(source.as_bytes()));
        assert!(to_svg(source.as_bytes()).unwrap().contains("<circle"));
    }

    #[test]
    fn joins_shp_with_dbf_and_labels_svg() {
        let mut shp = vec![0u8; 100 + 28];
        shp[0..4].copy_from_slice(&9994u32.to_be_bytes());
        shp[28..32].copy_from_slice(&1000u32.to_le_bytes());
        shp[32..36].copy_from_slice(&1u32.to_le_bytes());
        shp[100..104].copy_from_slice(&1u32.to_be_bytes());
        shp[104..108].copy_from_slice(&10u32.to_be_bytes());
        shp[108..112].copy_from_slice(&1u32.to_le_bytes());
        shp[112..120].copy_from_slice(&139.75f64.to_le_bytes());
        shp[120..128].copy_from_slice(&35.68f64.to_le_bytes());

        let mut dbf = vec![0u8; 65 + 11];
        dbf[0] = 0x03;
        dbf[4..8].copy_from_slice(&1u32.to_le_bytes());
        dbf[8..10].copy_from_slice(&65u16.to_le_bytes());
        dbf[10..12].copy_from_slice(&11u16.to_le_bytes());
        dbf[32..36].copy_from_slice(b"NAME");
        dbf[32 + 11] = b'C';
        dbf[32 + 16] = 10;
        dbf[64] = 0x0D;
        dbf[65] = b' ';
        dbf[66..76].copy_from_slice(b"Tokyo\0 \0  ");

        let svg = to_svg_with_dbf(&shp, &dbf).expect("to_svg_with_dbf");
        assert!(svg.contains("<circle"));
        assert!(svg.contains("<text"));
        assert!(svg.contains("Tokyo"));

        let md = to_markdown_with_dbf(&shp, &dbf).expect("to_markdown_with_dbf");
        assert!(md.contains("ESRI Shapefile (.shp + .dbf)"));
        assert!(md.contains("Tokyo"));

        // Deleted attributes keep their record positions in the join.
        let first_record = shp[100..].to_vec();
        shp.extend_from_slice(&first_record);
        shp[128..132].copy_from_slice(&2u32.to_be_bytes());
        let mut deleted_record = dbf[65..].to_vec();
        deleted_record[0] = b'*';
        dbf.splice(65..65, deleted_record);
        dbf[4..8].copy_from_slice(&2u32.to_le_bytes());
        let ds = parse_shp_with_dbf(&shp, Some(&dbf)).unwrap();
        assert!(ds.features[0].properties.is_empty());
        assert_eq!(ds.features[1].properties["NAME"], "Tokyo");
        assert_eq!(parse_dbf(&dbf).unwrap().1.len(), 1);

        let mut zip = ibis_ooxml::zip::Writer::new();
        let meta = ibis_ooxml::zip::EntryMeta::new();
        zip.add("data/test.ShP", meta, &shp).unwrap();
        zip.add("data/Test.DBF", meta, &dbf).unwrap();
        zip.add("other.dbf", meta, b"unrelated").unwrap();
        let zip = zip.finish().unwrap();
        let ds = parse_shp_zip(&zip).unwrap();
        assert!(ds.features[0].properties.is_empty());
        assert_eq!(ds.features[1].properties["NAME"], "Tokyo");
        let mut multi = ibis_ooxml::zip::Writer::new();
        multi.add("a/point.shp", meta, &shp).unwrap();
        multi.add("a/point.dbf", meta, &dbf).unwrap();
        multi.add("b/point.shp", meta, &shp).unwrap();
        multi.add("c/point.shp", meta, &shp).unwrap();
        dbf[77..87].copy_from_slice(b"Osaka     ");
        multi.add("c/point.dbf", meta, &dbf).unwrap();
        let multi = multi.finish().unwrap();
        let layers = shapefile_layers(&multi).unwrap();
        assert_eq!(layers.len(), 3);
        assert!(layers[1].dataset.features.iter().all(|f| f.properties.is_empty()));
        assert_eq!(layers[0].dataset.features[1].properties["NAME"], "Tokyo");
        assert_eq!(layers[2].dataset.features[1].properties["NAME"], "Osaka");
        let md = to_markdown(&multi).unwrap();
        for name in ["a/point.shp", "b/point.shp", "c/point.shp", "Tokyo", "Osaka"] {
            assert!(md.contains(name));
        }
        assert!(!md.contains('\0'));
        assert_eq!(to_svg(&multi).unwrap().matches("<circle ").count(), 6);

    }
}
