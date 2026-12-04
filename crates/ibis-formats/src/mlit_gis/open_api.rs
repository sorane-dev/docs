// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::BTreeSet;

use chrono::NaiveDateTime;
use ibis_doc_model::CellValue;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Error, SaveOptions, workbook_assembly};

const REINFOLIB: &str = "https://www.reinfolib.mlit.go.jp/ex-api/external/XIT001";
const XROAD: &str = "https://api.jartic-open-traffic.org/geoserver";
const MAX_ROWS: usize = 100_000;

#[derive(Deserialize, Serialize)]
#[serde(tag = "provider", rename_all = "snake_case", deny_unknown_fields)]
pub enum Query {
    Reinfolib {
        year: u16,
        quarter: Option<u8>,
        prefecture: Option<String>,
        municipality: Option<String>,
        price_class: Option<String>,
    },
    Xroad {
        period: String,
        end_period: Option<String>,
        #[serde(deserialize_with = "deserialize_bounds")]
        bounds: [f64; 4],
        road_type: Option<u8>,
        observation_point: Option<String>,
    },
}

fn deserialize_bounds<'de, D>(deserializer: D) -> Result<[f64; 4], D::Error>
where
    D: serde::Deserializer<'de>,
{
    // Internally tagged enums buffer numbers as serde_json::Number when
    // arbitrary_precision is enabled. Decode that numeric representation first.
    let numbers = <[serde_json::Number; 4]>::deserialize(deserializer)?;
    let mut bounds = [0.0; 4];
    for (coordinate, number) in bounds.iter_mut().zip(numbers) {
        *coordinate = number
            .as_f64()
            .and_then(|value| value.is_finite().then_some(value))
            .ok_or_else(|| serde::de::Error::custom("xROAD bounds require finite coordinates"))?;
    }
    Ok(bounds)
}

pub struct Request {
    pub url: &'static str,
    pub parameters: Vec<(&'static str, String)>,
    pub uses_key: bool,
}

fn exact_digits(value: &str, count: usize) -> bool {
    value.len() == count && value.bytes().all(|byte| byte.is_ascii_digit())
}

impl Query {
    pub fn request(&self) -> Result<Request, Error> {
        match self {
            Self::Reinfolib {
                year,
                quarter,
                prefecture,
                municipality,
                price_class,
            } => {
                if *year < 2005
                    || *year > 9999
                    || quarter.is_some_and(|n| !(1..=4).contains(&n))
                    || prefecture.as_deref().is_some_and(|s| !exact_digits(s, 2))
                    || municipality.as_deref().is_some_and(|s| !exact_digits(s, 5))
                    || prefecture.is_none() && municipality.is_none()
                    || price_class
                        .as_deref()
                        .is_some_and(|s| !matches!(s, "01" | "02"))
                {
                    return Err(Error::new(
                        "Invalid XIT001 year, quarter, area, city or price classification",
                    ));
                }
                let mut parameters = vec![("year", year.to_string())];
                parameters.extend(
                    [
                        ("quarter", quarter.map(|n| n.to_string())),
                        ("area", prefecture.clone()),
                        ("city", municipality.clone()),
                        ("priceClassification", price_class.clone()),
                    ]
                    .into_iter()
                    .filter_map(|(key, value)| value.map(|value| (key, value))),
                );
                Ok(Request {
                    url: REINFOLIB,
                    parameters,
                    uses_key: true,
                })
            }
            Self::Xroad {
                period,
                end_period,
                bounds,
                road_type,
                observation_point,
            } => {
                let [west, south, east, north] = *bounds;
                let parse = |stamp: &str| {
                    (exact_digits(stamp, 12) && (stamp.ends_with('0') || stamp.ends_with('5')))
                        .then(|| NaiveDateTime::parse_from_str(stamp, "%Y%m%d%H%M").ok())
                        .flatten()
                };
                let invalid_time = || {
                    Error::new("Use a valid xROAD time code YYYYMMDDhhmm at a five-minute boundary")
                };
                let start = parse(period).ok_or_else(invalid_time)?;
                let end = end_period
                    .as_deref()
                    .map(|stamp| parse(stamp).ok_or_else(invalid_time))
                    .transpose()?;
                if end.is_some_and(|end| {
                    let hours = end.signed_duration_since(start).num_seconds();
                    !(0..=86_400).contains(&hours)
                }) || !(-180.0..=180.0).contains(&west)
                    || !(-180.0..=180.0).contains(&east)
                    || !(-90.0..=90.0).contains(&south)
                    || !(-90.0..=90.0).contains(&north)
                    || west >= east
                    || south >= north
                    || observation_point.as_deref().is_some_and(|s| {
                        s.is_empty() || s.len() > 12 || !s.bytes().all(|b| b.is_ascii_digit())
                    })
                {
                    return Err(Error::new(
                        "Invalid xROAD time code, bounds or observation point",
                    ));
                }
                let time = if let Some(end) = end_period {
                    format!("時間コード BETWEEN {period} AND {end}")
                } else {
                    format!("時間コード={period}")
                };
                let mut filter = format!(
                    "{time} AND BBOX(ジオメトリ,{west},{south},{east},{north},'EPSG:4326')"
                );
                if let Some(code) = road_type {
                    filter.push_str(&format!(" AND 道路種別={code}"));
                }
                if let Some(point) = observation_point {
                    filter.push_str(&format!(" AND 常時観測点コード={point}"));
                }
                let mut parameters = [
                    ("service", "WFS"),
                    ("version", "2.0.0"),
                    ("request", "GetFeature"),
                    ("typeNames", "t_travospublic_measure_5m"),
                    ("srsName", "EPSG:4326"),
                    ("outputFormat", "application/json"),
                    ("exceptions", "application/json"),
                ]
                .map(|(key, value)| (key, value.to_owned()))
                .to_vec();
                parameters.push(("cql_filter", filter));
                Ok(Request {
                    url: XROAD,
                    parameters,
                    uses_key: false,
                })
            }
        }
    }
}

fn text(value: impl Into<String>) -> CellValue {
    CellValue::Text(value.into())
}

fn scalar(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(value) => value.clone(),
        value => value.to_string(),
    }
}

fn numeric_text(value: &str) -> Option<f64> {
    let digits = value.bytes().filter(u8::is_ascii_digit).count();
    if digits <= 15 {
        value.parse::<f64>().ok().filter(|value| value.is_finite())
    } else {
        None
    }
}

fn sheet_cell(provider: &Query, name: &str, value: Option<&Value>) -> CellValue {
    let Some(value) = value else {
        return text("");
    };
    let value = scalar(value);
    let numeric = match provider {
        Query::Reinfolib { .. } => matches!(
            name,
            "TradePrice"
                | "PricePerUnit"
                | "UnitPrice"
                | "Area"
                | "Frontage"
                | "TotalFloorArea"
                | "Breadth"
                | "CoverageRatio"
                | "FloorAreaRatio"
        ),
        Query::Xroad { .. } => {
            !name.ends_with("コード")
                && !name.ends_with("番号")
                && !name.contains("フラグ")
                && !name.starts_with("Feature ")
        }
    };
    if numeric && let Some(number) = numeric_text(&value) {
        CellValue::Number(number)
    } else {
        text(value)
    }
}

fn records(query: &Query, root: Value) -> Result<Vec<Map<String, Value>>, Error> {
    let shape_error = || Error::new("API response does not match the selected source");
    match query {
        Query::Reinfolib { .. } => {
            let root = root.as_object().ok_or_else(shape_error)?;
            if root
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|s| s != "OK")
            {
                return Err(Error::new("XIT001 returned an unsuccessful response"));
            }
            root.get("data")
                .and_then(Value::as_array)
                .ok_or_else(shape_error)?
                .iter()
                .map(|row| row.as_object().cloned().ok_or_else(shape_error))
                .collect()
        }
        Query::Xroad { .. } => {
            if root.get("type").and_then(Value::as_str) != Some("FeatureCollection") {
                return Err(shape_error());
            }
            let features = root
                .get("features")
                .and_then(Value::as_array)
                .ok_or_else(shape_error)?;
            if root
                .get("numberMatched")
                .and_then(Value::as_u64)
                .is_some_and(|n| n > features.len() as u64)
            {
                return Err(Error::new(
                    "xROAD returned a partial result; narrow the geographic query",
                ));
            }
            features
                .iter()
                .map(|feature| {
                    let mut row = feature
                        .get("properties")
                        .and_then(Value::as_object)
                        .cloned()
                        .ok_or_else(shape_error)?;
                    if let Some(id) = feature.get("id") {
                        row.insert("Feature ID".into(), id.clone());
                    }
                    if let Some(geometry) = feature.get("geometry") {
                        row.insert("Feature geometry (GeoJSON)".into(), geometry.clone());
                    }
                    Ok(row)
                })
                .collect()
        }
    }
}

pub fn xlsx(query: &Query, data: &[u8], retrieved_at: Option<&str>) -> Result<Vec<u8>, Error> {
    let request = query.request()?;
    let root = serde_json::from_slice(data)
        .map_err(|error| Error::new(format!("Invalid API JSON response: {error}")))?;
    let records = records(query, root)?;
    if records.len() > MAX_ROWS {
        return Err(Error::new(
            "API response exceeds 100,000 rows; narrow the query",
        ));
    }
    let fields: BTreeSet<_> = records
        .iter()
        .flat_map(|row| row.keys().map(String::as_str))
        .collect();
    let ordered_fields: Vec<_> = if fields.is_empty() {
        vec!["No matching records"]
    } else {
        fields.into_iter().collect()
    };
    let header = ordered_fields
        .iter()
        .map(|name| text(*name))
        .collect::<Vec<_>>();
    let rows = records.iter().map(|record| {
        ordered_fields
            .iter()
            .map(|name| sheet_cell(query, name, record.get(*name)))
            .collect()
    });
    let mut source = vec![
        vec![text("Endpoint"), text(request.url)],
        vec![text("Records"), CellValue::Number(records.len() as f64)],
        vec![
            text("Query"),
            text(serde_json::to_string(query).map_err(|error| Error::new(error.to_string()))?),
        ],
    ];
    if let Some(retrieved_at) = retrieved_at {
        source.push(vec![text("Retrieved at (UTC)"), text(retrieved_at)]);
    }
    if request.uses_key {
        source.push(vec![
            text("出典"),
            text("不動産情報ライブラリ（国土交通省）"),
        ]);
    } else {
        source.push(vec![text("出典"), text("国土交通省交通量 API")]);
        source.push(vec![text("利用条件"), text("このサービスは、交通量 API 機能を使用していますが、サービスの内容は国土交通省によって保証されたものではありません。")]);
    }
    let book = workbook_assembly::assemble(|template| {
        Ok(vec![
            (
                "Data".into(),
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
    use ibis_doc_model::sheet_calc::sheet_of_slide;

    #[test]
    fn xit001_retains_codes_and_qualifiers() {
        let query = serde_json::from_str(
            r#"{"provider":"reinfolib","year":2025,"quarter":2,"municipality":"01202"}"#,
        )
        .unwrap();
        let request = Query::request(&query).unwrap();
        assert!(request.parameters.contains(&("city", "01202".into())));
        let data = br#"{"status":"OK","data":[{"MunicipalityCode":"01202","TradePrice":"2400000","Area":"2000+"}]}"#;
        let opened = crate::open(xlsx(&query, data, None).unwrap()).unwrap();
        let sheet = sheet_of_slide(&opened.presentation.slides[0]).unwrap();
        assert!(
            sheet
                .cells
                .iter()
                .any(|cell| cell.row == 1 && cell.value == text("01202"))
        );
        assert!(
            sheet
                .cells
                .iter()
                .any(|cell| cell.row == 1 && cell.value == text("2000+"))
        );
        assert!(
            sheet
                .cells
                .iter()
                .any(|cell| cell.row == 1 && cell.value == CellValue::Number(2_400_000.0))
        );
    }

    #[test]
    fn xroad_rejects_partial_response() {
        let query: Query = serde_json::from_str(
            r#"{"provider":"xroad","period":"202612031155","bounds":[139.15,35.141,139.32,35.56]}"#,
        )
        .unwrap();
        assert!(
            query
                .request()
                .unwrap()
                .parameters
                .iter()
                .any(|(_, value)| value.contains("139.15,35.141,139.32,35.56"))
        );
        let input = br#"{"type":"FeatureCollection","numberMatched":5,"features":[]}"#;
        assert!(
            xlsx(&query, input, None)
                .unwrap_err()
                .to_string()
                .contains("partial")
        );
    }
}
