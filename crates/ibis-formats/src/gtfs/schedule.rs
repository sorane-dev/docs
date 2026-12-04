// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{Datelike, NaiveDate};
use ibis_doc_model::CellValue;

use super::{decode_utf8_or_sjis, normalize_member_name, parse_csv_rows};
use crate::{
    Error, SaveOptions,
    gis::{GisDataset, GisFeature, GisGeometry},
    workbook_assembly,
    zip::Archive,
};

const MAX_TABLE_BYTES: usize = 128 * 1024 * 1024;
const MAX_STOP_EVENTS: usize = 250_000;
const SOURCE_URL: &str = "https://www.mlit.go.jp/commmmons/document/007/";
const DAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

struct Feed<'d> {
    archive: Archive<'d>,
    files: BTreeMap<String, String>,
    remaining: usize,
}

struct Table {
    name: &'static str,
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl Table {
    fn records(&self) -> impl Iterator<Item = Record<'_>> {
        self.rows.iter().enumerate().map(|(index, values)| Record {
            table: self,
            values,
            number: index + 2,
        })
    }

    fn require(&self, columns: &[&str]) -> Result<(), Error> {
        for column in columns {
            if !self.columns.iter().any(|header| header == column) {
                return Err(Error::new(format!(
                    "{}: missing {column} column",
                    self.name
                )));
            }
        }
        Ok(())
    }
}

struct Record<'a> {
    table: &'a Table,
    values: &'a [String],
    number: usize,
}

impl<'a> Record<'a> {
    fn get(&self, key: &str) -> &'a str {
        self.table
            .columns
            .iter()
            .position(|name| name == key)
            .and_then(|index| self.values.get(index))
            .map(String::as_str)
            .unwrap_or("")
    }

    fn error(&self, detail: impl std::fmt::Display) -> Error {
        Error::new(format!(
            "{} record {}: {detail}",
            self.table.name, self.number
        ))
    }

    fn required(&self, key: &str) -> Result<&'a str, Error> {
        let value = self.get(key);
        if value.is_empty() {
            Err(self.error(format!("empty {key}")))
        } else {
            Ok(value)
        }
    }
}

impl<'d> Feed<'d> {
    fn new(data: &'d [u8]) -> Result<Self, Error> {
        let archive = Archive::new(data)?;
        let mut files = BTreeMap::new();
        for name in archive.names() {
            let base = normalize_member_name(&name).to_ascii_lowercase();
            if base.ends_with(".txt") && files.insert(base.clone(), name).is_some() {
                return Err(Error::new(format!("GTFS ZIP has ambiguous {base} entries")));
            }
        }
        Ok(Self {
            archive,
            files,
            remaining: MAX_TABLE_BYTES,
        })
    }

    fn read(
        &mut self,
        name: &'static str,
        columns: &[&str],
        required: bool,
    ) -> Result<Option<Table>, Error> {
        let Some(path) = self.files.get(name) else {
            return if required {
                Err(Error::new(format!("GTFS ZIP is missing {name}")))
            } else {
                Ok(None)
            };
        };
        let bytes = self
            .archive
            .read_bounded(path, self.remaining)?
            .ok_or_else(|| Error::new(format!("GTFS ZIP is missing {path}")))?;
        self.remaining -= bytes.len();
        let text = decode_utf8_or_sjis(&bytes);
        let mut parsed = parse_csv_rows(&text).into_iter();
        let header = parsed
            .next()
            .ok_or_else(|| Error::new(format!("{name} has no header")))?;
        let mut seen = HashSet::new();
        if header.iter().any(|column| !seen.insert(column)) {
            return Err(Error::new(format!(
                "{name} contains duplicate column names"
            )));
        }
        let table = Table {
            name,
            columns: header,
            rows: parsed.collect(),
        };
        table.require(columns)?;
        if let Some(record) = table
            .records()
            .find(|record| record.values.len() != table.columns.len())
        {
            return Err(record.error("unexpected field count"));
        }
        Ok(Some(table))
    }

    fn table(&mut self, name: &'static str, columns: &[&str]) -> Result<Table, Error> {
        self.read(name, columns, true)?
            .ok_or_else(|| Error::new(format!("missing {name}")))
    }
}

fn feed_date(record: &Record<'_>, field: &str) -> Result<NaiveDate, Error> {
    let value = record.required(field)?;
    if value.len() == 8
        && let Ok(date) = NaiveDate::parse_from_str(value, "%Y%m%d")
    {
        return Ok(date);
    }
    Err(record.error(format!("invalid {field}: expected YYYYMMDD")))
}

fn services(
    feed: &mut Feed<'_>,
    date: NaiveDate,
) -> Result<(HashSet<String>, HashSet<String>), Error> {
    let mut known = HashSet::new();
    let mut active = HashSet::new();
    let day = DAYS[date.weekday().num_days_from_monday() as usize];
    let base = feed.read(
        "calendar.txt",
        &["service_id", "start_date", "end_date"],
        false,
    )?;
    let exceptions = feed.read(
        "calendar_dates.txt",
        &["service_id", "date", "exception_type"],
        false,
    )?;
    if base.is_none() && exceptions.is_none() {
        return Err(Error::new(
            "GTFS schedule needs calendar.txt or calendar_dates.txt",
        ));
    }
    if let Some(base) = base {
        base.require(&DAYS)?;
        for record in base.records() {
            let id = record.required("service_id")?;
            let first = feed_date(&record, "start_date")?;
            let last = feed_date(&record, "end_date")?;
            if !known.insert(id.to_owned())
                || first > last
                || DAYS.iter().any(|day| !matches!(record.get(day), "0" | "1"))
            {
                return Err(record.error("invalid or duplicate calendar service"));
            }
            if first <= date && date <= last && record.get(day) == "1" {
                active.insert(id.to_owned());
            }
        }
    }
    if let Some(exceptions) = exceptions {
        let mut seen = HashSet::new();
        for record in exceptions.records() {
            let id = record.required("service_id")?;
            let exception_date = feed_date(&record, "date")?;
            let kind = record.get("exception_type");
            if !seen.insert((id, exception_date)) || !matches!(kind, "1" | "2") {
                return Err(record.error("invalid or duplicate calendar exception"));
            }
            if kind == "1" {
                known.insert(id.to_owned());
            }
            if exception_date == date {
                if kind == "1" {
                    active.insert(id.to_owned());
                } else {
                    active.remove(id);
                }
            }
        }
    }
    Ok((known, active))
}

fn index<'a>(table: &'a Table, key: &str) -> Result<HashMap<&'a str, Record<'a>>, Error> {
    let mut ids = HashMap::new();
    for record in table.records() {
        let id = record.required(key)?;
        let number = record.number;
        if ids.insert(id, record).is_some() {
            return Err(Error::new(format!(
                "{} record {number}: duplicate {key} {id}",
                table.name
            )));
        }
    }
    Ok(ids)
}

fn coord(record: &Record<'_>, x: &str, y: &str) -> Result<(f64, f64), Error> {
    let value = |field, cap: f64| {
        record
            .required(field)?
            .parse::<f64>()
            .ok()
            .filter(|&value| value >= -cap && value <= cap)
            .ok_or_else(|| record.error(format!("invalid {field}")))
    };
    Ok((value(x, 180.0_f64)?, value(y, 90.0_f64)?))
}

fn parse_time(record: &Record<'_>, key: &str) -> Result<Option<u32>, Error> {
    let stamp = record.get(key);
    if stamp.is_empty() {
        return Ok(None);
    }
    let mut parts = stamp.split(':');
    let number = |part: Option<&str>| part.and_then(|part| part.parse::<u32>().ok());
    match (
        number(parts.next()),
        number(parts.next()),
        number(parts.next()),
        parts.next(),
    ) {
        (Some(hour), Some(min), Some(sec), None) if hour <= 99 && min < 60 && sec < 60 => {
            Ok(Some(hour * 3600 + min * 60 + sec))
        }
        _ => Err(record.error(format!("invalid {key}: {stamp}"))),
    }
}

fn time_label(time: Option<u32>) -> CellValue {
    CellValue::Text(
        time.map(|secs| format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60))
            .unwrap_or_default(),
    )
}

struct Event {
    stop_id: String,
    seq: u32,
    arrive: Option<u32>,
    depart: Option<u32>,
}

#[derive(Default)]
struct Trip {
    route: String,
    route_name: String,
    shape: String,
    events: BTreeMap<u32, Event>,
    intervals: Vec<(u32, u32, u32, bool)>,
}

struct Schedule {
    stops: BTreeMap<String, (String, (f64, f64))>,
    trips: BTreeMap<String, Trip>,
    shapes: HashMap<String, Vec<(f64, f64)>>,
}

fn inspect_for_date(data: &[u8], date: NaiveDate, route: Option<&str>) -> Result<Schedule, Error> {
    let mut feed = Feed::new(data)?;
    let (services, active) = services(&mut feed, date)?;
    let agency = feed.table("agency.txt", &["agency_name"])?;
    let stop_table = feed.table(
        "stops.txt",
        &["stop_id", "stop_name", "stop_lon", "stop_lat"],
    )?;
    let route_table = feed.table("routes.txt", &["route_id"])?;
    let trip_table = feed.table("trips.txt", &["trip_id", "route_id", "service_id"])?;
    let event_table = feed.table(
        "stop_times.txt",
        &[
            "trip_id",
            "stop_id",
            "stop_sequence",
            "arrival_time",
            "departure_time",
        ],
    )?;
    let shape_table = feed.read(
        "shapes.txt",
        &[
            "shape_id",
            "shape_pt_lon",
            "shape_pt_lat",
            "shape_pt_sequence",
        ],
        false,
    )?;
    let frequency_table = feed.read(
        "frequencies.txt",
        &["trip_id", "start_time", "end_time", "headway_secs"],
        false,
    )?;

    let agencies: HashSet<_> = agency.records().map(|row| row.get("agency_id")).collect();
    let stop_index = index(&stop_table, "stop_id")?;
    let route_index = index(&route_table, "route_id")?;
    let trip_index = index(&trip_table, "trip_id")?;
    if route.is_some_and(|route| !route_index.contains_key(route)) {
        return Err(Error::new("Selected route_id is missing from routes.txt"));
    }
    for record in route_index.values() {
        let id = record.get("agency_id");
        if (!id.is_empty() && !agencies.contains(id)) || (id.is_empty() && agencies.len() > 1) {
            return Err(record.error(format!("unresolved agency_id {id:?}")));
        }
    }

    let mut trips = BTreeMap::new();
    for (&id, record) in &trip_index {
        let route_id = record.required("route_id")?;
        let service_id = record.required("service_id")?;
        let route_record = route_index
            .get(route_id)
            .ok_or_else(|| record.error(format!("unresolved route_id {route_id}")))?;
        if !services.contains(service_id) {
            return Err(record.error(format!("unresolved service_id {service_id}")));
        }
        if active.contains(service_id) && route.is_none_or(|route| route == route_id) {
            let short = route_record.get("route_short_name");
            let long = route_record.get("route_long_name");
            let route_name = if long.is_empty() { short } else { long };
            trips.insert(
                id.to_owned(),
                Trip {
                    route: route_id.into(),
                    route_name: route_name.into(),
                    shape: record.get("shape_id").into(),
                    ..Trip::default()
                },
            );
        }
    }

    let mut stops = BTreeMap::new();
    for record in event_table.records() {
        let trip_id = record.required("trip_id")?;
        if !trip_index.contains_key(trip_id) {
            return Err(record.error(format!("unresolved trip_id {trip_id}")));
        }
        let stop_id = record.required("stop_id")?;
        let stop = stop_index
            .get(stop_id)
            .ok_or_else(|| record.error(format!("unresolved stop_id {stop_id}")))?;
        if let Some(trip) = trips.get_mut(trip_id) {
            if !stops.contains_key(stop_id) {
                stops.insert(
                    stop_id.into(),
                    (
                        stop.get("stop_name").into(),
                        coord(stop, "stop_lon", "stop_lat")?,
                    ),
                );
            }
            let seq = record
                .required("stop_sequence")?
                .parse::<u32>()
                .map_err(|_| record.error("invalid stop_sequence"))?;
            let event = Event {
                stop_id: stop_id.into(),
                seq,
                arrive: parse_time(&record, "arrival_time")?,
                depart: parse_time(&record, "departure_time")?,
            };
            if trip.events.insert(seq, event).is_some() {
                return Err(record.error(format!("duplicate stop_sequence in trip {trip_id}")));
            }
        }
    }
    if let Some(table) = frequency_table {
        for record in table.records() {
            let trip_id = record.required("trip_id")?;
            if !trip_index.contains_key(trip_id) {
                return Err(record.error(format!("unresolved frequency trip_id {trip_id}")));
            }
            if let Some(trip) = trips.get_mut(trip_id) {
                let start = parse_time(&record, "start_time")?
                    .ok_or_else(|| record.error("empty start_time"))?;
                let end = parse_time(&record, "end_time")?
                    .ok_or_else(|| record.error("empty end_time"))?;
                let step = record
                    .required("headway_secs")?
                    .parse::<u32>()
                    .map_err(|_| record.error("invalid headway_secs"))?;
                let exact = record.get("exact_times");
                if end <= start || step == 0 || !matches!(exact, "" | "0" | "1") {
                    return Err(record.error("invalid frequency interval"));
                }
                trip.intervals.push((start, end, step, exact == "1"));
            }
        }
    }
    for (id, trip) in &mut trips {
        if trip.events.is_empty() {
            return Err(Error::new(format!(
                "Trip {id} has no stop_times.txt records"
            )));
        }
        trip.intervals.sort_unstable();
        if trip.intervals.windows(2).any(|pair| pair[0].1 > pair[1].0) {
            return Err(Error::new(format!(
                "Trip {id} has overlapping frequency intervals"
            )));
        }
    }
    let selected_shapes: BTreeSet<&str> = trips
        .values()
        .map(|trip| trip.shape.as_str())
        .filter(|v| !v.is_empty())
        .collect();
    let mut shapes = HashMap::<String, BTreeMap<u32, (f64, f64)>>::new();
    if let Some(table) = shape_table {
        for record in table.records() {
            let id = record.required("shape_id")?;
            if selected_shapes.contains(id) {
                let seq = record
                    .required("shape_pt_sequence")?
                    .parse::<u32>()
                    .map_err(|_| record.error("invalid shape_pt_sequence"))?;
                let point = coord(&record, "shape_pt_lon", "shape_pt_lat")?;
                if shapes
                    .entry(id.into())
                    .or_default()
                    .insert(seq, point)
                    .is_some()
                {
                    return Err(record.error(format!("duplicate shape position in {id}")));
                }
            }
        }
    }
    if let Some(missing) = selected_shapes.iter().find(|&&id| !shapes.contains_key(id)) {
        return Err(Error::new(format!(
            "trips.txt: unresolved shape_id {missing}"
        )));
    }
    let shapes = shapes
        .into_iter()
        .map(|(id, points)| (id, points.into_values().collect()))
        .collect();
    Ok(Schedule {
        stops,
        trips,
        shapes,
    })
}

fn text(s: &str) -> CellValue {
    CellValue::Text(s.into())
}

fn workbook_rows(schedule: &Schedule) -> Result<Vec<Vec<CellValue>>, Error> {
    let mut rows = vec![
        [
            "Route ID",
            "Route",
            "Trip ID",
            "Trip instance",
            "Stop sequence",
            "Stop ID",
            "Stop",
            "Arrival",
            "Departure",
            "Longitude",
            "Latitude",
        ]
        .map(text)
        .into(),
    ];
    for (id, trip) in &schedule.trips {
        let mut instances = Vec::new();
        if trip.intervals.is_empty() {
            instances.push((0_i64, String::new()));
        } else {
            let first = trip
                .events
                .first_key_value()
                .and_then(|(_, event)| event.depart)
                .ok_or_else(|| {
                    Error::new(format!(
                        "Frequency trip {id} needs its first departure_time"
                    ))
                })?;
            for &(start, end, step, exact) in &trip.intervals {
                for departure in (start..end).step_by(step as usize) {
                    if instances.len() >= MAX_STOP_EVENTS / trip.events.len() {
                        return Err(Error::new("Too many scheduled stop events; select a route"));
                    }
                    let CellValue::Text(label) = time_label(Some(departure)) else {
                        unreachable!()
                    };
                    let label = if exact {
                        label
                    } else {
                        format!("{label} (headway estimate)")
                    };
                    instances.push((i64::from(departure) - i64::from(first), label));
                }
            }
        }
        if instances.len().saturating_mul(trip.events.len())
            > MAX_STOP_EVENTS.saturating_sub(rows.len() - 1)
        {
            return Err(Error::new("Too many scheduled stop events; select a route"));
        }
        for (shift, label) in instances {
            for event in trip.events.values() {
                let (name, (x, y)) = &schedule.stops[&event.stop_id];
                let adjusted = |time: Option<u32>| {
                    time_label(time.and_then(|time| u32::try_from(i64::from(time) + shift).ok()))
                };
                rows.push(vec![
                    text(&trip.route),
                    text(&trip.route_name),
                    text(id),
                    text(&label),
                    CellValue::Number(f64::from(event.seq)),
                    text(&event.stop_id),
                    text(name),
                    adjusted(event.arrive),
                    adjusted(event.depart),
                    CellValue::Number(*x),
                    CellValue::Number(*y),
                ]);
            }
        }
    }
    Ok(rows)
}

pub fn service_date(date: &str) -> Result<NaiveDate, Error> {
    if date.len() == 10
        && let Ok(value) = NaiveDate::parse_from_str(date, "%Y-%m-%d")
    {
        return Ok(value);
    }
    Err(Error::new("GTFS service date must be YYYY-MM-DD"))
}

pub fn xlsx(data: &[u8], date: NaiveDate, route: Option<&str>) -> Result<Vec<u8>, Error> {
    let schedule = inspect_for_date(data, date, route)?;
    let rows = workbook_rows(&schedule)?;
    let source = [
        vec![text("Service date"), text(&date.to_string())],
        vec![text("Selected route"), text(route.unwrap_or("All routes"))],
        vec![
            text("Active trip templates"),
            CellValue::Number(schedule.trips.len() as f64),
        ],
        vec![text("GTFS-JP v4 reference"), text(SOURCE_URL)],
    ];
    let book = workbook_assembly::assemble(|template| {
        Ok(vec![
            (
                "Timetable".into(),
                workbook_assembly::table_sheet(template, rows)?,
            ),
            (
                "Source".into(),
                workbook_assembly::table_sheet(template, source)?,
            ),
        ])
    })?;
    book.source.save(&book.presentation, SaveOptions::default())
}

pub fn svg(data: &[u8], date: NaiveDate, route: Option<&str>) -> Result<String, Error> {
    let schedule = inspect_for_date(data, date, route)?;
    let mut map = GisDataset::default();
    let mut seen = BTreeSet::new();
    for trip in schedule.trips.values() {
        let (key, positions) = if let Some(shape) = schedule.shapes.get(&trip.shape) {
            (
                (trip.route.as_str(), vec![trip.shape.as_str()]),
                shape.clone(),
            )
        } else {
            (
                (
                    trip.route.as_str(),
                    trip.events
                        .values()
                        .map(|event| event.stop_id.as_str())
                        .collect(),
                ),
                trip.events
                    .values()
                    .map(|event| schedule.stops[&event.stop_id].1)
                    .collect(),
            )
        };
        if positions.len() > 1 && seen.insert(key) {
            map.features.push(GisFeature {
                geometries: vec![GisGeometry::LineString(positions)],
                properties: BTreeMap::from([("name".into(), trip.route_name.clone())]),
            });
        }
    }
    for (name, (x, y)) in schedule.stops.values() {
        map.features.push(GisFeature {
            geometries: vec![GisGeometry::Point(*x, *y)],
            properties: BTreeMap::from([("name".into(), name.clone())]),
        });
    }
    if map.features.is_empty() {
        return Err(Error::new(
            "No stops are scheduled for the selected service date",
        ));
    }
    crate::gis::dataset_to_svg(&map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    fn feed(stop: &str) -> Vec<u8> {
        let mut zip = Writer::new();
        for (name, csv) in [
            ("agency.txt", "agency_id,agency_name\na,Transit\n"),
            (
                "routes.txt",
                "route_id,agency_id,route_long_name\n01,a,Main\n",
            ),
            (
                "trips.txt",
                "route_id,service_id,trip_id\n01,weekday,t1\n01,extra,t2\n",
            ),
            (
                "stops.txt",
                "stop_id,stop_name,stop_lat,stop_lon\ns1,First,35,139\ns2,Second,35.1,139.1\n",
            ),
            (
                "calendar.txt",
                "service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date\nweekday,1,1,1,1,1,0,0,20261201,20261231\n",
            ),
            (
                "calendar_dates.txt",
                "service_id,date,exception_type\nweekday,20261204,2\nextra,20261204,1\n",
            ),
            (
                "stop_times.txt",
                &format!(
                    "trip_id,stop_id,stop_sequence,arrival_time,departure_time\nt1,s1,1,23:00:00,23:00:00\nt2,{stop},1,25:10:00,25:10:00\nt2,s2,2,25:20:00,25:20:00\n"
                ),
            ),
        ] {
            zip.add(name, EntryMeta::new(), csv.as_bytes()).unwrap();
        }
        zip.finish().unwrap()
    }

    #[test]
    fn applies_exceptions_and_keeps_next_day_times() {
        let date = service_date("2026-12-04").unwrap();
        let feed = feed("s1");
        let schedule = inspect_for_date(&feed, date, Some("01")).unwrap();
        assert_eq!(
            schedule
                .trips
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["t2"]
        );
        let rows = workbook_rows(&schedule).unwrap();
        assert_eq!(rows[1][7], text("25:10:00"));
        assert!(svg(&feed, date, None).unwrap().contains("<polyline"));
        assert!(crate::open(xlsx(&feed, date, None).unwrap()).is_ok());
    }

    #[test]
    fn unresolved_stop_identifies_table_and_record() {
        let error = inspect_for_date(&feed("missing"), service_date("2026-12-04").unwrap(), None)
            .err()
            .unwrap();
        assert_eq!(
            error.to_string(),
            "stop_times.txt record 3: unresolved stop_id missing"
        );
    }
}
