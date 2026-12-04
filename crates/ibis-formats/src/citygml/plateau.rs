// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::fmt::Write;

use ibis_doc_model::CellValue;

use crate::{Error, SaveOptions, workbook_assembly, zip::Archive};

const MAX_MEMBER_BYTES: usize = 96 * 1024 * 1024;
const MAX_MEMBERS: usize = 16_384;
const MAX_WORKBOOK_FEATURES: usize = 50_000;
const SOURCE: &str = "https://www.mlit.go.jp/plateau/";

fn is_member(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("gml"))
        && name.split('/').any(|part| part.eq_ignore_ascii_case("udx"))
}

pub fn is_package(data: &[u8]) -> bool {
    data.starts_with(b"PK\x03\x04")
        && Archive::new(data)
            .is_ok_and(|archive| archive.names().iter().any(|name| is_member(name)))
}

fn members(archive: &Archive<'_>) -> Result<Vec<String>, Error> {
    let mut names = archive.names();
    names.retain(|name| is_member(name));
    if names.is_empty() {
        return Err(Error::new("PLATEAU ZIP has no CityGML entries under udx"));
    }
    if names.len() > MAX_MEMBERS {
        return Err(Error::new(
            "PLATEAU ZIP contains too many entries; use a district or feature type download",
        ));
    }
    names.sort_unstable();
    Ok(names)
}

pub fn catalog(data: &[u8]) -> Result<String, Error> {
    let archive = Archive::new(data)?;
    let names = members(&archive)?;
    let mut result = format!(
        "# Project PLATEAU CityGML ZIP\n\n- CityGML entries: {}\n- Source: {SOURCE}\n\n",
        names.len()
    );
    for name in names {
        let name = name.replace(['\r', '\n', '`'], " ");
        let _ = writeln!(&mut result, "- `{name}`");
    }
    Ok(result)
}

pub fn get_citygml(data: &[u8], name: &str) -> Result<Vec<u8>, Error> {
    let archive = Archive::new(data)?;
    if !is_member(name) {
        return Err(Error::new(
            "Select a CityGML entry under udx from the PLATEAU ZIP catalog",
        ));
    }
    let bytes = archive
        .read_bounded(name, MAX_MEMBER_BYTES)?
        .ok_or_else(|| Error::new("Selected PLATEAU CityGML entry is missing"))?;
    if !super::is_citygml(&bytes) {
        return Err(Error::new("Selected entry does not contain CityGML"));
    }
    Ok(bytes)
}

fn text(value: impl Into<String>) -> CellValue {
    CellValue::Text(value.into())
}

fn number(value: Option<f64>) -> CellValue {
    value
        .filter(|value| value.is_finite())
        .map_or_else(|| text(""), CellValue::Number)
}

pub fn xlsx(data: &[u8], member: Option<&str>, feature_id: Option<&str>) -> Result<Vec<u8>, Error> {
    let zip_member;
    let data = if let Some(name) = member {
        zip_member = get_citygml(data, name)?;
        &zip_member
    } else {
        data
    };
    if data.len() > MAX_MEMBER_BYTES {
        return Err(Error::new(
            "CityGML input exceeds 96 MiB; select a district or mesh",
        ));
    }
    if !super::is_citygml(data) {
        return Err(Error::new(
            "Select a CityGML file or provide the ZIP entry with --plateau-member",
        ));
    }
    let report = super::inspect_with_selection(data, MAX_WORKBOOK_FEATURES + 1, feature_id, false)?;
    if report.features.len() > MAX_WORKBOOK_FEATURES {
        return Err(Error::new(
            "CityGML has over 50,000 features; select a gml:id or a smaller mesh",
        ));
    }
    if let Some(id) = feature_id {
        match report.features.len() {
            0 => return Err(Error::new(format!("No CityGML feature with gml:id {id}"))),
            1 => {}
            _ => {
                return Err(Error::new(format!(
                    "CityGML contains duplicate gml:id {id}"
                )));
            }
        }
    }
    let header = [
        "gml:id",
        "Feature type",
        "Name",
        "Measured height",
        "Storeys above ground",
        "Usage code",
        "Structure code",
        "Year of construction",
        "Building roof edge area",
        "Flood rank",
    ]
    .map(text)
    .into();
    let rows = report.features.into_iter().map(|feature| {
        vec![
            text(feature.id),
            text(feature.kind),
            text(feature.name.unwrap_or_default()),
            number(feature.height),
            text(feature.storeys.unwrap_or_default()),
            text(feature.usage.unwrap_or_default()),
            text(feature.structure_type.unwrap_or_default()),
            text(feature.year_of_construction.unwrap_or_default()),
            number(feature.roof_area),
            text(feature.flood_rank.unwrap_or_default()),
        ]
    });
    let source = [
        vec![text("Project"), text(SOURCE)],
        vec![text("ZIP entry"), text(member.unwrap_or_default())],
        vec![text("Model"), text(report.model_name.unwrap_or_default())],
        vec![
            text("Original CRS"),
            text(report.srs_name.unwrap_or_default()),
        ],
        vec![
            text("Lower corner"),
            text(report.lower_corner.unwrap_or_default()),
        ],
        vec![
            text("Upper corner"),
            text(report.upper_corner.unwrap_or_default()),
        ],
    ];
    let book = workbook_assembly::assemble(|template| {
        Ok(vec![
            (
                "Features".into(),
                workbook_assembly::table_sheet(template, std::iter::once(header).chain(rows))?,
            ),
            (
                "Source".into(),
                workbook_assembly::table_sheet(template, source)?,
            ),
        ])
    })?;
    book.source.save(&book.presentation, SaveOptions::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    #[test]
    fn catalog_selects_citygml_and_exports_by_original_id() {
        let xml = br#"<core:CityModel xmlns:core="http://www.opengis.net/citygml/2.0"
 xmlns:bldg="http://www.opengis.net/citygml/building/2.0" xmlns:gml="http://www.opengis.net/gml">
 <core:cityObjectMember><bldg:Building gml:id="bldg_001">
 <bldg:measuredHeight>12.5</bldg:measuredHeight>
 </bldg:Building></core:cityObjectMember></core:CityModel>"#;
        let mut writer = Writer::new();
        let name = "13101_citygml/udx/bldg/533935_bldg_6697_op.gml";
        writer.add(name, EntryMeta::new(), xml).unwrap();
        writer
            .add("codelists/catalog.xml", EntryMeta::new(), b"<metadata/>")
            .unwrap();
        let data = writer.finish().unwrap();
        assert!(catalog(&data).unwrap().contains(name));
        assert_eq!(get_citygml(&data, name).unwrap(), xml);
        let book = crate::open(xlsx(&data, Some(name), Some("bldg_001")).unwrap()).unwrap();
        let sheet =
            ibis_doc_model::sheet_calc::sheet_of_slide(&book.presentation.slides[0]).unwrap();
        assert!(
            sheet
                .cells
                .iter()
                .any(|cell| cell.row == 1 && cell.value == text("bldg_001"))
        );
        assert!(xlsx(&data, Some(name), Some("bldg_002")).is_err());
    }
}
