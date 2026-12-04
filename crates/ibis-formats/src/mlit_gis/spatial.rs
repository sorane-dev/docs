// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::BTreeSet;
use std::str::FromStr;

use crate::{
    Error,
    gis::{GisFeature, GisGeometry},
};

#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl Bounds {
    pub(super) fn of_points(points: impl Iterator<Item = (f64, f64)>) -> Option<Self> {
        let mut points = points.filter(|&(x, y)| x.is_finite() && y.is_finite());
        let (x, y) = points.next()?;
        Some(points.fold(
            Self {
                min_x: x,
                max_x: x,
                min_y: y,
                max_y: y,
            },
            |b, (x, y)| Self {
                min_x: b.min_x.min(x),
                min_y: b.min_y.min(y),
                max_x: b.max_x.max(x),
                max_y: b.max_y.max(y),
            },
        ))
    }

    fn contains(self, (x, y): (f64, f64)) -> bool {
        self.min_x <= x && x <= self.max_x && self.min_y <= y && y <= self.max_y
    }

    pub(super) fn overlaps(self, other: Self) -> bool {
        self.max_x >= other.min_x
            && self.min_x <= other.max_x
            && self.max_y >= other.min_y
            && self.min_y <= other.max_y
    }

    pub(crate) fn includes_point(self, x: f64, y: f64) -> bool {
        self.contains((x, y))
    }

    pub(crate) fn overlaps_envelope(self, min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> bool {
        self.overlaps(Self {
            min_x,
            min_y,
            max_x,
            max_y,
        })
    }
}

impl FromStr for Bounds {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let invalid = || Error::new("GIS bounds require min-x,min-y,max-x,max-y in the input CRS");
        let values = value
            .split(',')
            .map(|value| value.trim().parse::<f64>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| invalid())?;
        let [min_x, min_y, max_x, max_y] = values.as_slice() else {
            return Err(invalid());
        };
        if !values.iter().all(|n| n.is_finite()) || min_x > max_x || min_y > max_y {
            return Err(invalid());
        }
        Ok(Self {
            min_x: *min_x,
            min_y: *min_y,
            max_x: *max_x,
            max_y: *max_y,
        })
    }
}

pub(super) fn require_shared_crs(first: Option<&str>, second: Option<&str>) -> Result<(), Error> {
    fn is_jgd2011_geographic(wkt: &str) -> bool {
        let wkt = wkt.trim();
        matches!(
            wkt,
            "EPSG:6668"
                | "urn:ogc:def:crs:EPSG::6668"
                | "http://www.opengis.net/def/crs/EPSG/0/6668"
        ) || wkt.starts_with(
            "GEOGCS[\"GCS_JGD_2011\",DATUM[\"D_JGD_2011\",SPHEROID[\"GRS_1980\",6378137,",
        ) && wkt.contains("PRIMEM[\"Greenwich\",0")
            && wkt.contains("UNIT[\"Degree\",0.017453292519943")
    }
    let canonical = |wkt: &str| {
        wkt.chars()
            .filter(|c| !c.is_ascii_whitespace())
            .collect::<String>()
            .replace("6378137.0,", "6378137,")
    };
    if let (Some(first), Some(second)) = (first, second) {
        let (first, second) = (canonical(first), canonical(second));
        if !first.is_empty()
            && (first == second
                || (is_jgd2011_geographic(&first) && is_jgd2011_geographic(&second)))
        {
            return Ok(());
        }
    }
    Err(Error::new(
        "The two GIS layers need the same declared coordinate reference system",
    ))
}

#[derive(Default)]
pub(super) struct PolygonIndex<'a> {
    entries: Vec<(Bounds, &'a [Vec<(f64, f64)>], String)>,
}

impl<'a> PolygonIndex<'a> {
    pub(super) fn add(&mut self, feature: &'a GisFeature, label: &str) {
        for geometry in &feature.geometries {
            if let GisGeometry::Polygon(rings) = geometry
                && let Some(bounds) = Bounds::of_points(rings.iter().flatten().copied())
            {
                self.entries.push((bounds, rings, label.to_owned()));
            }
        }
    }

    pub(super) fn prepare(&mut self) -> Result<(), Error> {
        if self.entries.is_empty() {
            return Err(Error::new("The area selection contains no polygons"));
        }
        self.entries
            .sort_unstable_by(|a, b| a.0.min_x.total_cmp(&b.0.min_x));
        Ok(())
    }

    pub(super) fn labels_at(&self, x: f64, y: f64) -> BTreeSet<&str> {
        let end = self
            .entries
            .partition_point(|(bounds, _, _)| bounds.min_x <= x);
        self.entries[..end]
            .iter()
            .filter(|(bounds, rings, _)| bounds.contains((x, y)) && polygon_contains(rings, x, y))
            .map(|(_, _, label)| label.as_str())
            .collect()
    }
}

fn polygon_contains(rings: &[Vec<(f64, f64)>], x: f64, y: f64) -> bool {
    let mut inside = false;
    for ring in rings.iter().filter(|ring| ring.len() >= 3) {
        for (&(ax, ay), &(bx, by)) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            if ax == bx && ay == by {
                continue;
            }
            let cross = (bx - ax) * (y - ay) - (by - ay) * (x - ax);
            if cross == 0.0
                && x >= ax.min(bx)
                && x <= ax.max(bx)
                && y >= ay.min(by)
                && y <= ay.max(by)
            {
                return true;
            }
            if (ay > y) != (by > y) && x < ax + (y - ay) * (bx - ax) / (by - ay) {
                inside = !inside;
            }
        }
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn area_lookup_handles_holes_and_duplicate_area_codes() {
        let rectangle = |a, b| vec![(a, a), (b, a), (b, b), (a, b), (a, a)];
        let feature = GisFeature {
            geometries: vec![GisGeometry::Polygon(vec![
                rectangle(0.0, 10.0),
                rectangle(2.0, 6.0),
            ])],
            ..Default::default()
        };
        let mut index = PolygonIndex::default();
        index.add(&feature, "001");
        index.add(&feature, "001");
        index.prepare().unwrap();
        assert_eq!(index.labels_at(1.0, 1.0), BTreeSet::from(["001"]));
        assert!(index.labels_at(3.0, 3.0).is_empty());
        assert!(index.labels_at(11.0, 11.0).is_empty());
        assert_eq!(index.labels_at(10.0, 10.0), BTreeSet::from(["001"]));
    }
}
