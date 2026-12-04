// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Import Shapefile layers and their provenance from National Land Numerical Information ZIPs.

mod geojson_zip;
mod html;
pub mod jpgis;
pub mod open_api;
pub mod river;
mod spatial;
pub use html::selection_html;
pub use spatial::Bounds;

use std::collections::BTreeMap;

use crate::workbook_assembly::table_sheet;
use encoding_rs::{Encoding, SHIFT_JIS, UTF_8};
use ibis_doc_model::CellValue;

use crate::{Error, SaveOptions, gis, zip::Archive};

const MAX_DATA_BYTES: usize = 256 * 1024 * 1024;
const MAX_METADATA_BYTES: usize = 2 * 1024 * 1024;

pub const SOURCE_URL: &str = "https://nlftp.mlit.go.jp/ksj/";

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct LayerInfo {
    pub name: String,
    pub title: Option<String>,
    pub publisher: Option<String>,
    pub citation_date: Option<String>,
    pub data_start: Option<String>,
    pub data_end: Option<String>,
    pub use_limitation: Option<String>,
    pub crs: Option<String>,
    pub encoding: Option<String>,
}

impl LayerInfo {
    fn entries(&self) -> Vec<(&'static str, &str)> {
        let mut values = vec![("Layer", self.name.as_str()), ("Source", SOURCE_URL)];
        values.extend(
            [
                ("Title", self.title.as_deref()),
                ("Publisher", self.publisher.as_deref()),
                ("Citation date", self.citation_date.as_deref()),
                ("Data start", self.data_start.as_deref()),
                ("Data end", self.data_end.as_deref()),
                ("Use limitation", self.use_limitation.as_deref()),
                ("Coordinate reference system", self.crs.as_deref()),
                ("Declared DBF encoding", self.encoding.as_deref()),
            ]
            .into_iter()
            .filter_map(|(name, value)| value.map(|value| (name, value))),
        );
        values
    }
}

fn entry<'a>(names: &'a [String], expected: &str) -> Option<&'a str> {
    names
        .iter()
        .find(|name| name.as_str() == expected)
        .or_else(|| {
            let mut matches = names
                .iter()
                .filter(|name| name.eq_ignore_ascii_case(expected));
            let found = matches.next()?;
            matches.next().is_none().then_some(found)
        })
        .map(String::as_str)
}

fn sibling_stem(path: &str) -> (&str, &str) {
    let stem = path.rsplit_once('.').map_or(path, |(stem, _)| stem);
    stem.rsplit_once('/').map_or(("", stem), |(folder, stem)| {
        (&path[..folder.len() + 1], stem)
    })
}

fn matching_metadata<'a>(names: &'a [String], shape: &str) -> Option<&'a str> {
    let (folder, stem) = sibling_stem(shape);
    let stem = stem.rsplit(['/', '\\']).next().unwrap_or(stem);
    let alternatives = [
        Some(stem),
        ["Polygon", "Point", "Line"]
            .iter()
            .find_map(|suffix| stem.strip_suffix(suffix)),
    ];
    for stem in alternatives.into_iter().flatten() {
        let expected = format!("KS-META-{stem}.xml");
        if let Some(metadata) = entry(names, &format!("{folder}{expected}")) {
            return Some(metadata);
        }
        let mut matches = names.iter().filter(|name| {
            name.rsplit(['/', '\\'])
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(&expected))
        });
        if let Some(metadata) = matches.next().filter(|_| matches.next().is_none()) {
            return Some(metadata);
        }
    }
    None
}

fn read_sidecar(
    archive: &Archive<'_>,
    names: &[String],
    name: &str,
    limit: usize,
) -> Result<Option<Vec<u8>>, Error> {
    match entry(names, name) {
        Some(entry) => archive.read_bounded(entry, limit),
        None => Ok(None),
    }
}

fn decode_metadata(bytes: &[u8]) -> Result<String, Error> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let declaration = String::from_utf8_lossy(&bytes[..bytes.len().min(256)])
        .split("?>")
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let encoding = if declaration.contains("shift_jis") || declaration.contains("windows-31j") {
        SHIFT_JIS
    } else {
        UTF_8
    };
    encoding
        .decode_without_bom_handling_and_without_replacement(bytes)
        .map(|text| text.into_owned())
        .ok_or_else(|| Error::new(format!("Invalid {} in KS-META XML", encoding.name())))
}

fn read_layer_info(
    archive: &Archive<'_>,
    names: &[String],
    shape: &str,
    metadata: &str,
) -> Result<LayerInfo, Error> {
    let stem = shape.rsplit_once('.').map_or(shape, |(stem, _)| stem);
    let crs = read_sidecar(archive, names, &format!("{stem}.prj"), MAX_METADATA_BYTES)?
        .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned());
    let encoding = read_sidecar(archive, names, &format!("{stem}.cpg"), 256)?.map(|bytes| {
        String::from_utf8_lossy(&bytes)
            .trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}')
            .to_owned()
    });
    let bytes = archive
        .read_bounded(metadata, MAX_METADATA_BYTES)?
        .ok_or_else(|| Error::new("Missing KS-META XML"))?;
    let xml = decode_metadata(&bytes)?;
    let doc = roxmltree::Document::parse(&xml)
        .map_err(|e| Error::new(format!("Invalid KS-META XML: {e}")))?;
    let root = doc.root_element();
    if root.tag_name().name() != "MD_Metadata" {
        return Err(Error::new("Expected MD_Metadata in KS-META XML"));
    }

    let named = |node: roxmltree::Node<'_, '_>, name: &str| {
        node.is_element() && node.tag_name().name() == name
    };
    let value = |node: roxmltree::Node<'_, '_>, name: &str| {
        node.descendants()
            .filter(|child| named(*child, name))
            .filter_map(|child| child.text())
            .map(str::trim)
            .find(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let identification = root
        .descendants()
        .find(|n| named(*n, "MD_DataIdentification"))
        .unwrap_or(root);
    let citation = identification
        .descendants()
        .find(|n| named(*n, "CI_Citation"))
        .unwrap_or(identification);
    let temporal = identification
        .descendants()
        .find(|n| named(*n, "EX_TemporalExtent"));
    let publisher = identification
        .children()
        .find(|n| named(*n, "pointOfContact"))
        .and_then(|n| value(n, "organisationName"))
        .or_else(|| {
            root.children()
                .find(|n| named(*n, "contact"))
                .and_then(|n| value(n, "organisationName"))
        })
        .or_else(|| value(root, "organisationName"));
    Ok(LayerInfo {
        name: shape.to_owned(),
        title: value(citation, "title"),
        publisher,
        citation_date: value(citation, "date"),
        data_start: temporal.and_then(|n| value(n, "begin")),
        data_end: temporal.and_then(|n| value(n, "end")),
        use_limitation: value(identification, "useLimitation"),
        crs,
        encoding,
    })
}

fn shape_layers(names: &[String]) -> impl Iterator<Item = (&str, &str)> {
    names
        .iter()
        .filter(|name| {
            name.rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("shp"))
        })
        .filter_map(|shape| {
            matching_metadata(names, shape).map(|metadata| (shape.as_str(), metadata))
        })
}

pub fn is_package(data: &[u8]) -> bool {
    if !data.starts_with(b"PK\x03\x04") {
        return false;
    }
    let Ok(archive) = Archive::new(data) else {
        return false;
    };
    let names = archive.names();
    shape_layers(&names).next().is_some() || geojson_zip::layers(&names).next().is_some()
}

pub fn inspect(data: &[u8]) -> Result<Vec<LayerInfo>, Error> {
    let archive = Archive::new(data)?;
    let mut names = archive.names();
    names.sort_unstable();
    let shapes = shape_layers(&names)
        .map(|(shape, metadata)| read_layer_info(&archive, &names, shape, metadata))
        .collect::<Result<Vec<_>, _>>()?;
    if !shapes.is_empty() {
        return Ok(shapes);
    }
    geojson_zip::layers(&names)
        .map(|(name, metadata)| {
            geojson_zip::read(&archive, &names, name, metadata, None).map(|layer| layer.info)
        })
        .collect()
}

pub fn is_geojson_zip(data: &[u8]) -> bool {
    geojson_zip::is_package(data)
}

pub(crate) fn geojson_zip_markdown(data: &[u8]) -> Result<String, Error> {
    geojson_zip::report(data, false).map(|(markdown, _)| markdown)
}

pub(crate) fn geojson_zip_svg(data: &[u8]) -> Result<String, Error> {
    geojson_zip::report(data, true)?
        .1
        .ok_or_else(|| Error::new("No GeoJSON geometry to preview"))
}

pub(crate) fn geojson_zip_preview(data: &[u8]) -> Result<Option<(String, Option<String>)>, Error> {
    if is_geojson_zip(data) {
        geojson_zip::report(data, true).map(Some)
    } else {
        Ok(None)
    }
}

pub(super) fn preview_metadata(data: &[u8]) -> String {
    let Ok(layers) = inspect(data) else {
        return String::new();
    };
    let mut markdown = String::new();
    for info in layers {
        markdown.push_str("\n## 国土数値情報の出典\n\n");
        for (name, value) in info.entries() {
            let value = value
                .replace(['\n', '\r'], " ")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            markdown.push_str(&format!("- **{name}**: {value}\n"));
        }
        markdown.push('\n');
    }
    markdown
}

fn code_page(label: &str) -> Result<&'static Encoding, Error> {
    let lower = label.to_ascii_lowercase();
    match lower.as_str() {
        "65001" | "utf8" => Ok(UTF_8),
        "932" | "cp932" | "ansi 932" => Ok(SHIFT_JIS),
        _ => {
            let label = lower.strip_prefix("ansi ").unwrap_or(&lower);
            Encoding::for_label(label.as_bytes())
                .or_else(|| Encoding::for_label(format!("windows-{label}").as_bytes()))
                .ok_or_else(|| Error::new(format!("Unsupported DBF code page: {label}")))
        }
    }
}

fn dbf_cell(field: &gis::DbfField, text: String) -> CellValue {
    // Excel stores up to 15 significant digits. Keep wider identifiers exact.
    let digits = text.bytes().filter(u8::is_ascii_digit).count();
    if matches!(field.kind, b'N' | b'F')
        && digits <= 15
        && let Ok(number) = text.parse::<f64>()
        && number.is_finite()
    {
        CellValue::Number(number)
    } else {
        CellValue::Text(text)
    }
}

struct AttributeLayer {
    info: LayerInfo,
    fields: Vec<gis::DbfField>,
    rows: Vec<Option<Vec<String>>>,
    features: Vec<gis::GisFeature>,
}

fn read_attributes(
    data: &[u8],
    layer: Option<&str>,
    bounds: Option<Bounds>,
) -> Result<AttributeLayer, Error> {
    let archive = Archive::new(data)?;
    let names = archive.names();
    let mut layers =
        shape_layers(&names).filter(|(name, _)| layer.is_none_or(|selected| *name == selected));
    let Some((shape, metadata)) = layers.next() else {
        let mut layers = geojson_zip::layers(&names)
            .filter(|(name, _)| layer.is_none_or(|selected| selected == *name));
        let (name, metadata) = layers
            .next()
            .ok_or_else(|| Error::new("No matching National Land Numerical Information layer"))?;
        if layers.next().is_some() {
            return Err(Error::new(
                "This ZIP has multiple GeoJSON layers. Select one by its full entry name.",
            ));
        }
        return geojson_zip::read(&archive, &names, name, metadata, bounds);
    };
    if layers.next().is_some() {
        return Err(Error::new(
            "This ZIP has multiple layers. Select one by its full .shp entry name.",
        ));
    }
    let info = read_layer_info(&archive, &names, shape, metadata)?;
    let encoding = info.encoding.as_deref().map(code_page).transpose()?;
    let stem = shape.rsplit_once('.').map_or(shape, |(stem, _)| stem);
    let shp = archive
        .read_bounded(shape, MAX_DATA_BYTES)?
        .ok_or_else(|| Error::new("Missing .shp entry"))?;
    let dbf = read_sidecar(
        &archive,
        &names,
        &format!("{stem}.dbf"),
        MAX_DATA_BYTES.saturating_sub(shp.len()),
    )?
    .ok_or_else(|| Error::new("Missing companion .dbf entry"))?;
    let features = gis::parse_shp_selected(&shp, bounds)?.features;
    let (fields, rows) = gis::dbf_records(&dbf, encoding, |i| {
        bounds.is_none()
            || features
                .get(i)
                .is_some_and(|feature| !feature.geometries.is_empty())
    })?;
    if rows.len() != features.len() {
        return Err(Error::new("Shapefile and DBF have different record counts"));
    }
    Ok(AttributeLayer {
        info,
        fields,
        rows,
        features,
    })
}

#[derive(Default)]
pub struct Selection<'a> {
    pub layer: Option<&'a str>,
    pub field_filter: Option<(&'a str, &'a str)>,
    pub bounds: Option<Bounds>,
    pub areas: Option<AreaSelection<'a>>,
}

pub struct AreaSelection<'a> {
    pub data: &'a [u8],
    pub layer: Option<&'a str>,
    pub key: &'a str,
    pub field_filter: Option<(&'a str, &'a str)>,
    pub value_field: Option<&'a str>,
    pub keep_unmatched: bool,
}

impl AttributeLayer {
    fn column(&self, name: &str) -> Result<usize, Error> {
        self.fields
            .iter()
            .position(|field| field.name == name)
            .ok_or_else(|| Error::new(format!("No DBF field named {name} in {}", self.info.name)))
    }

    fn filter<'a>(
        &self,
        filter: Option<(&str, &'a str)>,
    ) -> Result<Option<(usize, &'a str)>, Error> {
        filter
            .map(|(field, value)| self.column(field).map(|index| (index, value)))
            .transpose()
    }
}

fn source_rows(info: &LayerInfo) -> impl Iterator<Item = Vec<CellValue>> {
    let items = info.entries();
    std::iter::once(strings(["Property", "Value"]))
        .chain(items.into_iter().map(|(key, value)| strings([key, value])))
}

fn strings<const N: usize>(values: [&str; N]) -> Vec<CellValue> {
    values
        .into_iter()
        .map(|value| CellValue::Text(value.into()))
        .collect()
}

pub fn table_xlsx(
    data: &[u8],
    layer: Option<&str>,
    field_filter: Option<(&str, &str)>,
) -> Result<Vec<u8>, Error> {
    selection_xlsx(
        data,
        Selection {
            layer,
            field_filter,
            ..Selection::default()
        },
    )
}

pub fn selection_xlsx(data: &[u8], selection: Selection<'_>) -> Result<Vec<u8>, Error> {
    let book = selection_workbook(data, selection)?;
    book.source.save(&book.presentation, SaveOptions::default())
}

pub fn open_workbook(
    data: &[u8],
    layer: Option<&str>,
    field_filter: Option<(&str, &str)>,
) -> Result<crate::Opened, Error> {
    selection_workbook(
        data,
        Selection {
            layer,
            field_filter,
            ..Selection::default()
        },
    )
}

#[derive(Default)]
struct Summary {
    point_count: u64,
    value_count: u64,
    mean: f64,
}

impl Summary {
    fn add(&mut self, value: Option<f64>) {
        self.point_count += 1;
        if let Some(value) = value {
            self.value_count += 1;
            self.mean += (value - self.mean) / self.value_count as f64;
        }
    }
}

fn area_index<'a>(
    layer: &'a AttributeLayer,
    selection: &AreaSelection<'_>,
) -> Result<spatial::PolygonIndex<'a>, Error> {
    let area_key = layer.column(selection.key)?;
    let filter = layer.filter(selection.field_filter)?;
    let mut index = spatial::PolygonIndex::default();
    for (area, row) in layer.features.iter().zip(&layer.rows) {
        if let Some(row) = row
            && filter.is_none_or(|(col, expected)| row[col] == expected)
            && !row[area_key].is_empty()
        {
            index.add(area, &row[area_key]);
        }
    }
    index.prepare()?;
    Ok(index)
}

fn selection_workbook(data: &[u8], selection: Selection<'_>) -> Result<crate::Opened, Error> {
    let input = read_attributes(data, selection.layer, selection.bounds)?;
    let filter = input.filter(selection.field_filter)?;
    let areas = selection
        .areas
        .as_ref()
        .map(|area| read_attributes(area.data, area.layer, selection.bounds))
        .transpose()?;
    let index = areas
        .as_ref()
        .zip(selection.areas.as_ref())
        .map(|(layer, area)| {
            spatial::require_shared_crs(input.info.crs.as_deref(), layer.info.crs.as_deref())?;
            if input.features.iter().any(|feature| {
                !feature.geometries.is_empty()
                    && !matches!(
                        feature.geometries.as_slice(),
                        [gis::GisGeometry::Point(_, _)]
                    )
            }) {
                return Err(Error::new("An area lookup requires a point input layer"));
            }
            area_index(layer, area)
        })
        .transpose()?;
    let value_column = selection
        .areas
        .as_ref()
        .and_then(|area| area.value_field)
        .map(|field| input.column(field))
        .transpose()?;
    if value_column.is_some_and(|column| !matches!(input.fields[column].kind, b'N' | b'F')) {
        return Err(Error::new(
            "The area summary value field must be a numeric DBF field",
        ));
    }

    let mut header: Vec<_> = input
        .fields
        .iter()
        .map(|field| CellValue::Text(field.name.clone()))
        .chain(strings(["X", "Y"]))
        .collect();
    if let Some(area) = selection.areas.as_ref() {
        header.push(CellValue::Text(format!("Area {}", area.key)));
    }
    crate::workbook_assembly::assemble(|template| {
        let mut summary = BTreeMap::<String, Summary>::new();
        let records = input
            .rows
            .into_iter()
            .zip(input.features)
            .filter_map(|(row, feature)| {
                let row = row?;
                if filter.is_some_and(|(column, expected)| row[column] != expected) {
                    return None;
                }
                let point = match feature.geometries.as_slice() {
                    [gis::GisGeometry::Point(x, y)] if x.is_finite() && y.is_finite() => {
                        Some((*x, *y))
                    }
                    _ => None,
                };
                let coordinates = match point {
                    Some((x, y)) => vec![CellValue::Number(x), CellValue::Number(y)],
                    None => strings(["", ""]),
                };
                let label = if let Some(index) = &index {
                    let labels = point
                        .map(|(x, y)| index.labels_at(x, y))
                        .unwrap_or_default();
                    if labels.is_empty()
                        && selection
                            .areas
                            .as_ref()
                            .is_some_and(|area| !area.keep_unmatched)
                    {
                        return None;
                    }
                    let value = value_column
                        .and_then(|column| row[column].parse::<f64>().ok())
                        .filter(|n| n.is_finite());
                    for label in &labels {
                        summary.entry((*label).into()).or_default().add(value);
                    }
                    Some(CellValue::Text(
                        labels.into_iter().collect::<Vec<_>>().join(", "),
                    ))
                } else {
                    None
                };
                Some(
                    input
                        .fields
                        .iter()
                        .zip(row)
                        .map(|(field, value)| dbf_cell(field, value))
                        .chain(coordinates)
                        .chain(label)
                        .collect(),
                )
            });
        let mut sheets = vec![
            (
                "Attributes".into(),
                table_sheet(template, std::iter::once(header).chain(records))?,
            ),
            (
                "Source".into(),
                table_sheet(template, source_rows(&input.info))?,
            ),
        ];
        if let Some((areas, options)) = areas.as_ref().zip(selection.areas.as_ref()) {
            let summary = summary.into_iter().map(|(name, stats)| {
                vec![
                    CellValue::Text(name),
                    CellValue::Number(stats.point_count as f64),
                    CellValue::Number(stats.value_count as f64),
                    if stats.value_count == 0 {
                        CellValue::Text(String::new())
                    } else {
                        CellValue::Number(stats.mean)
                    },
                ]
            });
            let header = strings(["Area", "Point count", "Numeric observations", "Mean"]);
            sheets.push((
                "Summary".into(),
                table_sheet(template, std::iter::once(header).chain(summary))?,
            ));
            sheets.push((
                "Area source".into(),
                table_sheet(
                    template,
                    source_rows(&areas.info).chain(
                        [
                            ["Area key", options.key],
                            ["Value field", options.value_field.unwrap_or_default()],
                            [
                                "Area filter field",
                                options.field_filter.map_or("", |(field, _)| field),
                            ],
                            [
                                "Area filter value",
                                options.field_filter.map_or("", |(_, value)| value),
                            ],
                        ]
                        .map(strings),
                    ),
                )?,
            ));
        }
        Ok(sheets)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_doc_model::sheet_calc::sheet_of_slide;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    fn sample() -> Vec<u8> {
        let mut point = [0; 128];
        point[..4].copy_from_slice(&9994_u32.to_be_bytes());
        point[24..28].copy_from_slice(&64_u32.to_be_bytes());
        point[28..32].copy_from_slice(&1000_u32.to_le_bytes());
        point[32..36].copy_from_slice(&1_u32.to_le_bytes());
        point[100..104].copy_from_slice(&1_u32.to_be_bytes());
        point[104..108].copy_from_slice(&10_u32.to_be_bytes());
        point[108..112].copy_from_slice(&1_u32.to_le_bytes());
        point[112..120].copy_from_slice(&139_f64.to_le_bytes());
        point[120..128].copy_from_slice(&35_f64.to_le_bytes());

        let mut dbf = [0; 97 + 13];
        dbf[0] = 3;
        dbf[4..8].copy_from_slice(&1_u32.to_le_bytes());
        dbf[8..10].copy_from_slice(&97_u16.to_le_bytes());
        dbf[10..12].copy_from_slice(&13_u16.to_le_bytes());
        dbf[32..36].copy_from_slice(b"CODE");
        dbf[43] = b'C';
        dbf[48] = 5;
        dbf[64..69].copy_from_slice(b"PRICE");
        dbf[75] = b'N';
        dbf[80] = 7;
        dbf[96] = 13;
        dbf[97..].copy_from_slice(b" 00123 120000");

        let (metadata, _, _) = SHIFT_JIS.encode(r#"<?xml version="1.0" encoding="shift_jis"?>
<MD_Metadata><identificationInfo><MD_DataIdentification>
<citation><CI_Citation><title>地価公示</title><date><date>2026-03-13</date></date></CI_Citation></citation>
<extent><EX_TemporalExtent><begin>2026-01-01</begin><end>2026-01-01</end></EX_TemporalExtent></extent>
</MD_DataIdentification></identificationInfo></MD_Metadata>"#);

        let mut zip = Writer::new();
        for (name, bytes) in [
            ("dir/L01.shp", point.as_slice()),
            ("dir/L01.dbf", dbf.as_slice()),
            ("dir/L01.cpg", b"932"),
            ("dir/L01.prj", b"GEOGCS[\"GCS_JGD_2011\"]"),
            (
                "dir/L01.geojson",
                br#"{"type":"FeatureCollection","features":[]}"#,
            ),
            ("dir/KS-META-L01.xml", &metadata),
        ] {
            zip.add(name, EntryMeta::new(), bytes).unwrap();
        }
        zip.finish().unwrap()
    }

    #[test]
    fn metadata_and_typed_filtered_xlsx_from_mixed_zip() {
        let input = sample();
        let preview = gis::to_markdown(&input).unwrap();
        assert!(preview.contains("地価公示"));
        assert!(preview.contains("2026-01-01"));
        let xlsx = table_xlsx(&input, None, Some(("CODE", "00123"))).unwrap();
        let book = crate::open(xlsx).unwrap();
        let sheet = sheet_of_slide(&book.presentation.slides[0]).unwrap();
        let cell = |column| {
            &sheet
                .cells
                .iter()
                .find(|cell| cell.row == 1 && cell.column == column)
                .unwrap()
                .value
        };
        assert_eq!(cell(0), &CellValue::Text("00123".into()));
        assert_eq!(cell(1), &CellValue::Number(120000.0));
        assert_eq!(cell(2), &CellValue::Number(139.0));
        let source = sheet_of_slide(&book.presentation.slides[1]).unwrap();
        assert!(source.cells.iter().any(|cell| cell.text == SOURCE_URL));
        assert!(table_xlsx(&input, None, Some(("NEW", "00123"))).is_err());
        let html = selection_html(&input, Selection::default()).unwrap();
        assert!(html.contains("<g data-gis-row=\"0\">"));
        assert!(html.contains("<tr data-gis-row=\"0\">"));
        assert!(html.contains("00123"));
        let clipped = selection_xlsx(
            &input,
            Selection {
                bounds: Some("140,35,141,36".parse().unwrap()),
                ..Selection::default()
            },
        )
        .unwrap();
        let book = crate::open(clipped).unwrap();
        let sheet = sheet_of_slide(&book.presentation.slides[0]).unwrap();
        assert!(sheet.cells.iter().all(|cell| cell.row == 0));
    }
}
