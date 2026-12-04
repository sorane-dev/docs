// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::BTreeMap;

use ibis_doc_model::CellValue;

use crate::{Error, SaveOptions, csv, workbook_assembly};

const SOURCE: &str = "https://www1.river.go.jp/";
const STATION_KEYS: &[&str] = &["観測所コード", "観測所記号", "station_id"];

struct Table {
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    key: usize,
}

fn table(data: &[u8], label: &str) -> Result<Table, Error> {
    let decoded = csv::decode(data)?;
    let mut records = csv::parse_with_delimiter(&decoded, ',').into_iter();
    let columns = records
        .next()
        .ok_or_else(|| Error::new(format!("{label} CSV has no header")))?;
    let key = columns
        .iter()
        .position(|name| STATION_KEYS.contains(&name.trim()))
        .ok_or_else(|| Error::new(format!("{label} CSV needs a station code column")))?;
    let mut rows = Vec::new();
    for (index, row) in records.enumerate() {
        if row.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        if row.len() != columns.len() || row[key].trim().is_empty() {
            return Err(Error::new(format!(
                "{label} CSV record {} has invalid fields or station code",
                index + 2
            )));
        }
        rows.push(row);
    }
    Ok(Table { columns, rows, key })
}

fn observation_value(name: &str, value: &str) -> CellValue {
    let name = name.trim();
    let numeric = [
        "水位",
        "雨量",
        "流量",
        "積雪深",
        "緯度",
        "経度",
        "latitude",
        "longitude",
        "value",
    ]
    .iter()
    .any(|key| {
        name == *key
            || name
                .strip_prefix(key)
                .is_some_and(|suffix| suffix.starts_with(['(', '（', '[']))
    });
    if numeric
        && let Ok(number) = value.parse::<f64>()
        && number.is_finite()
    {
        CellValue::Number(number)
    } else {
        CellValue::Text(value.into())
    }
}

/// Join downloaded observation rows to station metadata by the original text code.
pub fn xlsx(observations: (&str, &[u8]), stations: (&str, &[u8])) -> Result<Vec<u8>, Error> {
    let (observations_name, observations) = observations;
    let (stations_name, stations) = stations;
    let observations = table(observations, "Observation")?;
    let stations = table(stations, "Station")?;
    let mut metadata = BTreeMap::new();
    for row in &stations.rows {
        let key = row[stations.key].trim();
        if let Some(previous) = metadata.insert(key, row)
            && previous != row
        {
            return Err(Error::new(format!(
                "Station CSV has conflicting records for {key}"
            )));
        }
    }
    let appended: Vec<_> = stations
        .columns
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != stations.key)
        .collect();
    let mut header = observations
        .columns
        .iter()
        .cloned()
        .map(CellValue::Text)
        .collect::<Vec<_>>();
    header.push(CellValue::Text("観測所照合".into()));
    header.extend(
        appended
            .iter()
            .map(|(_, name)| CellValue::Text(format!("観測所_{name}"))),
    );
    let rows = observations.rows.iter().map(|row| {
        let joined = metadata.get(row[observations.key].trim());
        let mut values = observations
            .columns
            .iter()
            .zip(row)
            .map(|(name, value)| observation_value(name, value))
            .collect::<Vec<_>>();
        values.push(CellValue::Text(
            if joined.is_some() {
                "一致"
            } else {
                "未照合"
            }
            .into(),
        ));
        if let Some(station) = joined {
            values.extend(
                appended
                    .iter()
                    .map(|(index, name)| observation_value(name, &station[*index])),
            );
        }
        values
    });
    let text_row =
        |key: &str, value: &str| vec![CellValue::Text(key.into()), CellValue::Text(value.into())];
    let source = [
        text_row("出典", "水文水質データベース（国土交通省）"),
        text_row("URL", SOURCE),
        text_row("観測表", observations_name),
        text_row("観測所表", stations_name),
        text_row(
            "観測所照合",
            "観測所コードの完全一致。未照合の観測行も保持する。",
        ),
    ];
    let book = workbook_assembly::assemble(|template| {
        Ok(vec![
            (
                "Observations".into(),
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
    fn joins_station_codes_without_changing_missing_values() {
        let stations = "観測所記号,観測所名,緯度,経度\n001,第一,35.1,139.2\n";
        let rows = "観測所コード,観測日時,水位(m)\n001,2026-12-04 11:00,0\n001,2026-12-04 12:00,欠測\n999,2026-12-04 11:00,0.3\n";
        let book = crate::open(
            xlsx(
                ("levels.csv", rows.as_bytes()),
                ("stations.csv", stations.as_bytes()),
            )
            .unwrap(),
        )
        .unwrap();
        let sheet = sheet_of_slide(&book.presentation.slides[0]).unwrap();
        let cell = |row, col| {
            &sheet
                .cells
                .iter()
                .find(|cell| cell.row == row && cell.column == col)
                .unwrap()
                .value
        };
        assert_eq!(cell(1, 0), &CellValue::Text("001".into()));
        assert_eq!(cell(1, 2), &CellValue::Number(0.0));
        assert_eq!(cell(2, 2), &CellValue::Text("欠測".into()));
        assert_eq!(cell(3, 3), &CellValue::Text("未照合".into()));
    }
}
