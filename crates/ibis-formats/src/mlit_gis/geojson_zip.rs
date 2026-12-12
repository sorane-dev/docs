// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::BTreeMap;
use std::fmt::Write;

use serde_json::Value;

use super::{
    AttributeLayer, Bounds, MAX_DATA_BYTES, matching_metadata, read_layer_info, shape_layers,
};
use crate::{
    Error,
    gis::{self, GisDataset, GisGeometry},
    zip::Archive,
};

pub(super) fn layers(names: &[String]) -> impl Iterator<Item = (&str, &str)> {
    names
        .iter()
        .filter(|name| {
            name.rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("geojson"))
        })
        .filter_map(|name| matching_metadata(names, name).map(|metadata| (name.as_str(), metadata)))
}

pub(super) fn is_package(data: &[u8]) -> bool {
    if !data.starts_with(b"PK\x03\x04") {
        return false;
    }
    let Ok(zip) = Archive::new(data) else {
        return false;
    };
    let names = zip.names();
    shape_layers(&names).next().is_none() && layers(&names).next().is_some()
}

pub(super) fn read(
    archive: &Archive<'_>,
    names: &[String],
    name: &str,
    metadata: &str,
    bounds: Option<Bounds>,
) -> Result<AttributeLayer, Error> {
    let mut info = read_layer_info(archive, names, name, metadata)?;
    let data = archive
        .read_bounded(name, MAX_DATA_BYTES)?
        .ok_or_else(|| Error::new("Missing GeoJSON entry"))?;
    let payload = gis::geojson_value(&data)?;
    if payload.get("type").and_then(Value::as_str) != Some("FeatureCollection") {
        return Err(Error::new(
            "Expected a GeoJSON FeatureCollection inside the MLIT ZIP",
        ));
    }
    let raw = payload
        .get("features")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::new("Missing GeoJSON features array"))?;
    info.crs = Some(
        payload
            .pointer("/crs/properties/name")
            .and_then(Value::as_str)
            .unwrap_or("OGC:CRS84")
            .to_owned(),
    );
    let mut dataset = gis::geojson_dataset(&payload)?;
    let mut kinds = BTreeMap::new();
    for feature in raw {
        if let Some(properties) = feature.get("properties").and_then(Value::as_object) {
            for (name, value) in properties {
                if !value.is_null() {
                    let kind = kinds.entry(name.as_str()).or_insert(b'N');
                    if !value.is_number() {
                        *kind = b'C';
                    }
                }
            }
        }
    }
    let fields = dataset
        .property_keys
        .into_iter()
        .map(|name| {
            let kind = kinds.get(name.as_str()).copied().unwrap_or(b'C');
            gis::DbfField {
                name,
                kind,
                length: 0,
            }
        })
        .collect::<Vec<_>>();
    let rows = dataset
        .features
        .iter_mut()
        .map(|feature| {
            if bounds.is_some_and(|bounds| {
                !feature.geometries.iter().any(|geometry| {
                    let envelope = match geometry {
                        GisGeometry::Point(x, y) => return bounds.includes_point(*x, *y),
                        GisGeometry::LineString(points) => {
                            Bounds::of_points(points.iter().copied())
                        }
                        GisGeometry::Polygon(rings) => {
                            Bounds::of_points(rings.iter().flatten().copied())
                        }
                    };
                    envelope.is_some_and(|envelope| bounds.overlaps(envelope))
                })
            }) {
                feature.geometries.clear();
                return None;
            }
            Some(
                fields
                    .iter()
                    .map(|field| {
                        feature
                            .properties
                            .get(&field.name)
                            .cloned()
                            .unwrap_or_default()
                    })
                    .collect(),
            )
        })
        .collect();
    Ok(AttributeLayer {
        info,
        fields,
        rows,
        features: dataset.features,
    })
}

pub(super) fn report(data: &[u8], render: bool) -> Result<(String, Option<String>), Error> {
    let archive = Archive::new(data)?;
    let mut names = archive.names();
    names.sort_unstable();
    let layers = layers(&names).collect::<Vec<_>>();
    if layers.is_empty() || layers.len() > 16 {
        return Err(Error::new(
            "Select a regional MLIT GeoJSON ZIP with up to 16 layers",
        ));
    }
    let total = layers.iter().try_fold(0usize, |total, (name, _)| {
        total.checked_add(archive.size_of(name).and_then(|s| usize::try_from(s).ok())?)
    });
    if total.is_none_or(|size| size > MAX_DATA_BYTES) {
        return Err(Error::new(
            "Select a regional MLIT GeoJSON ZIP with up to 256 MiB of GeoJSON",
        ));
    }
    let mut dataset = GisDataset::default();
    let mut markdown = String::from("# 国土数値情報 GeoJSON ZIP\n");
    let mut svg_crs = None;
    let mut shared_crs = true;
    for (name, metadata) in layers {
        let layer = read(&archive, &names, name, metadata, None)?;
        let _ = writeln!(
            markdown,
            "\n## {}\n",
            gis::escape_svg_text(&layer.info.name)
        );
        for (key, value) in layer.info.entries() {
            let _ = writeln!(markdown, "- **{key}**: {}", gis::escape_svg_text(value));
        }
        let current = layer.info.crs.clone();
        if svg_crs.is_some() && current != svg_crs {
            shared_crs = false;
        }
        svg_crs = current;
        let layer = GisDataset {
            format: "GeoJSON".into(),
            features: layer.features,
            property_keys: layer.fields.into_iter().map(|field| field.name).collect(),
        };
        markdown.push_str(&gis::dataset_to_markdown(&layer));
        if render && shared_crs {
            dataset.features.extend(layer.features);
        }
    }
    let svg = (render && shared_crs)
        .then(|| gis::dataset_to_svg(&dataset).ok())
        .flatten();
    Ok((markdown, svg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    #[test]
    fn uses_dataset_metadata_in_windows_path_for_separate_area_geojson() {
        let mut zip = Writer::new();
        zip.add("metadata\\KS-META-A33-25_13.xml", EntryMeta::new(),
            b"<MD_Metadata><MD_DataIdentification><title>A33</title></MD_DataIdentification></MD_Metadata>").unwrap();
        zip.add("A33-25_13Polygon.geojson", EntryMeta::new(), br#"{
          "type":"FeatureCollection", "crs":{"type":"name","properties":{"name":"urn:ogc:def:crs:EPSG::6668"}},
          "features":[{"type":"Feature","properties":{"zone":"013","class":1},
           "geometry":{"type":"Polygon","coordinates":[[[139,35],[140,35],[140,36],[139,35]]]}}]
        }"#).unwrap();
        let zip = zip.finish().unwrap();
        assert!(is_package(&zip));
        let infos = super::super::inspect(&zip).unwrap();
        assert_eq!(infos[0].title.as_deref(), Some("A33"));
        assert_eq!(infos[0].crs.as_deref(), Some("urn:ogc:def:crs:EPSG::6668"));
        let xlsx = super::super::table_xlsx(&zip, None, Some(("zone", "013"))).unwrap();
        let book = crate::open(xlsx).unwrap();
        let sheet =
            ibis_doc_model::sheet_calc::sheet_of_slide(&book.presentation.slides[0]).unwrap();
        assert!(
            sheet
                .cells
                .iter()
                .any(|cell| cell.row == 1 && cell.text == "013")
        );
    }
}
