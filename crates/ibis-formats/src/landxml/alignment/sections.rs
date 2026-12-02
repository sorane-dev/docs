// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::fmt::Write;

use roxmltree::Node;

use super::{
    LocatedSegment, NS, STATION_TOLERANCE, StationMap, children, label, number, position_at, value,
};

const MAX_DETAIL_POINTS: usize = 20_000;

type Pair = (f64, f64);

#[derive(Default)]
pub(super) struct Budget {
    used: usize,
    omitted: usize,
}

impl Budget {
    fn take(&mut self, count: usize) -> usize {
        let kept = count.min(MAX_DETAIL_POINTS - self.used);
        self.used += kept;
        self.omitted += count - kept;
        kept
    }

    pub(super) fn report(&self, markdown: &mut String) {
        if self.omitted > 0 {
            let _ = writeln!(
                markdown,
                "\n縦断・横断の詳細は表示上限により {} 点を省略しました。",
                self.omitted
            );
        }
    }
}

fn pairs(node: Node<'_, '_>) -> Option<Vec<Pair>> {
    let mut fields = node.text()?.split_whitespace();
    let mut points = Vec::new();
    while let Some(first) = fields.next() {
        points.push((number(Some(first))?, number(fields.next())?));
    }
    (!points.is_empty()).then_some(points)
}

fn pair(node: Node<'_, '_>) -> Option<Pair> {
    let mut fields = node.text()?.split_whitespace();
    let point = (number(fields.next())?, number(fields.next())?);
    fields.next().is_none().then_some(point)
}

struct Control {
    station: f64,
    elevation: f64,
    curve_length: f64,
}

struct Profile {
    name: String,
    controls: Vec<Control>,
    valid: bool,
    design: bool,
    invalid_points: usize,
}

impl Profile {
    fn read(layer: Node<'_, '_>, design: bool) -> Self {
        let mut invalid_points = 0;
        let mut controls = Vec::new();
        if design {
            for node in layer
                .children()
                .filter(|node| node.tag_name().namespace() == Some(NS))
            {
                let curve_length = match node.tag_name().name() {
                    "PVI" => Some(0.0),
                    "ParaCurve" => number(node.attribute("length")).filter(|n| *n >= 0.0),
                    _ => None,
                };
                if let (Some((station, elevation)), Some(curve_length)) = (pair(node), curve_length)
                {
                    controls.push(Control {
                        station,
                        elevation,
                        curve_length,
                    });
                } else {
                    invalid_points += 1;
                }
            }
        } else {
            for node in children(layer, "PntList2D") {
                if let Some(points) = pairs(node) {
                    controls.extend(points.into_iter().map(|(station, elevation)| Control {
                        station,
                        elevation,
                        curve_length: 0.0,
                    }));
                } else {
                    invalid_points += 1;
                }
            }
        }
        let valid = invalid_points == 0
            && controls
                .first()
                .is_some_and(|point| point.curve_length == 0.0)
            && controls
                .last()
                .is_some_and(|point| point.curve_length == 0.0)
            && controls.windows(2).all(|pair| {
                let delta = pair[1].station - pair[0].station;
                // Several exporters repeat the final ground point verbatim.
                let repeated_ground_point =
                    !design && delta == 0.0 && pair[0].elevation == pair[1].elevation;
                repeated_ground_point
                    || (delta.is_finite()
                        && delta > 0.0
                        && (pair[0].curve_length + pair[1].curve_length) / 2.0 <= delta)
            });
        Self {
            name: label(layer.attribute("name")),
            controls,
            valid,
            design,
            invalid_points,
        }
    }

    fn elevation_at(&self, station: f64) -> Option<f64> {
        if !self.valid {
            return None;
        }
        let (first, last) = (self.controls.first()?, self.controls.last()?);
        if station < first.station - STATION_TOLERANCE || station > last.station + STATION_TOLERANCE
        {
            return None;
        }
        let station = station.clamp(first.station, last.station);
        if station == first.station {
            return Some(first.elevation);
        }
        if station == last.station {
            return Some(last.elevation);
        }
        let after = self
            .controls
            .partition_point(|point| point.station <= station);
        for i in [after - 1, after] {
            let point = &self.controls[i];
            let half = point.curve_length / 2.0;
            if half > 0.0 && (station - point.station).abs() <= half {
                let previous = &self.controls[i - 1];
                let next = &self.controls[i + 1];
                let incoming =
                    (point.elevation - previous.elevation) / (point.station - previous.station);
                let outgoing = (next.elevation - point.elevation) / (next.station - point.station);
                let distance = (station - point.station) + half;
                let elevation = point.elevation - incoming * half
                    + incoming * distance
                    + (outgoing - incoming) * distance * (distance / (2.0 * point.curve_length));
                return elevation.is_finite().then_some(elevation);
            }
        }
        let before = &self.controls[after - 1];
        let next = &self.controls[after];
        let fraction = (station - before.station) / (next.station - before.station);
        let elevation = before.elevation + (next.elevation - before.elevation) * fraction;
        elevation.is_finite().then_some(elevation)
    }

    fn kind(&self) -> &str {
        if self.design { "計画" } else { "現況" }
    }
}

fn profile_details(
    markdown: &mut String,
    profiles: &[Profile],
    stations: &StationMap,
    budget: &mut Budget,
) {
    if profiles.is_empty() {
        return;
    }
    markdown.push_str(concat!(
        "\n#### 縦断の記録点\n\n",
        "計画側で縦断曲線長がある点の標高は、前後の勾配線の交点の値です。\n\n",
        "| 縦断線 | 種別 | 累加距離標 | 表示距離標 | 記録標高 | 縦断曲線長 |\n",
        "| --- | --- | ---: | ---: | ---: | ---: |\n",
    ));
    for profile in profiles {
        let kept = budget.take(profile.controls.len());
        for point in &profile.controls[..kept] {
            let _ = writeln!(
                markdown,
                "| {} | {} | {} | {} | {} | {} |",
                profile.name,
                profile.kind(),
                point.station,
                value(stations.display(Some(point.station))),
                point.elevation,
                value(profile.design.then_some(point.curve_length))
            );
        }
    }
    for profile in profiles.iter().filter(|profile| !profile.valid) {
        let _ = writeln!(
            markdown,
            "\n縦断線 {}（{}）の標高を補間できません。解釈できない記録 {} 件。",
            profile.name,
            profile.kind(),
            profile.invalid_points
        );
    }
}

fn cross_section_details(
    markdown: &mut String,
    sections: &[(Node<'_, '_>, Node<'_, '_>)],
    budget: &mut Budget,
) {
    markdown.push_str(concat!(
        "\n#### 横断のオフセット・標高\n\n",
        "| 断面セット | 累加距離標 | 面 | 側 | オフセット / 標高 |\n",
        "| --- | ---: | --- | --- | --- |\n",
    ));
    let mut invalid = 0;
    for &(set, section) in sections {
        for layer in section.children().filter(|node| {
            node.has_tag_name((NS, "CrossSectSurf"))
                || node.has_tag_name((NS, "DesignCrossSectSurf"))
        }) {
            let design = layer.has_tag_name((NS, "DesignCrossSectSurf"));
            let mut coordinates = String::new();
            if design {
                for node in children(layer, "CrossSectPnt") {
                    if let Some((offset, elevation)) = pair(node) {
                        if budget.take(1) != 0 {
                            let _ = write!(
                                coordinates,
                                "{} ({offset} / {elevation}) ",
                                label(node.attribute("code"))
                            );
                        }
                    } else {
                        invalid += 1;
                    }
                }
            } else {
                for list in children(layer, "PntList2D") {
                    if let Some(points) = pairs(list) {
                        let kept = budget.take(points.len());
                        for (offset, elevation) in &points[..kept] {
                            let _ = write!(coordinates, "({offset} / {elevation}) ");
                        }
                    } else {
                        invalid += 1;
                    }
                }
            }
            if !coordinates.is_empty() {
                let _ = writeln!(
                    markdown,
                    "| {} | {} | {} | {} | {} |",
                    label(set.attribute("name")),
                    value(number(section.attribute("sta"))),
                    label(layer.attribute("name")),
                    label(layer.attribute("side")),
                    coordinates.trim_end()
                );
            }
        }
    }
    if invalid > 0 {
        let _ = writeln!(markdown, "\n解釈できない横断の座標記録：{invalid} 件");
    }
}

pub(super) fn append(
    markdown: &mut String,
    alignment: Node<'_, '_>,
    stations: &StationMap,
    segments: &[LocatedSegment],
    budget: &mut Budget,
) {
    let profiles: Vec<_> = children(alignment, "Profile")
        .flat_map(|profile| {
            profile
                .children()
                .filter_map(|layer| match layer.tag_name().name() {
                    "ProfAlign" if layer.tag_name().namespace() == Some(NS) => {
                        Some(Profile::read(layer, true))
                    }
                    "ProfSurf" if layer.tag_name().namespace() == Some(NS) => {
                        Some(Profile::read(layer, false))
                    }
                    _ => None,
                })
        })
        .collect();
    let sections: Vec<_> = children(alignment, "CrossSects")
        .flat_map(|set| children(set, "CrossSect").map(move |section| (set, section)))
        .collect();
    if !sections.is_empty() {
        markdown.push_str(concat!(
            "\n#### 横断位置と縦断標高\n\n",
            "累加距離標を使って中心線上の座標と縦断標高を照合します。— は元データから算出できない値です。\n\n",
            "| 断面セット | 断面 | 累加距離標 | 表示距離標 | X（北） | Y（東） | 縦断標高 |\n",
            "| --- | --- | ---: | ---: | ---: | ---: | --- |\n",
        ));
        for (set, section) in &sections {
            if budget.take(1) == 0 {
                continue;
            }
            let station = number(section.attribute("sta"));
            let xy = station.and_then(|station| position_at(segments, station));
            let elevations: Vec<_> = profiles
                .iter()
                .filter_map(|profile| {
                    Some(format!(
                        "{} {} = {:.6}",
                        profile.kind(),
                        profile.name,
                        profile.elevation_at(station?)?
                    ))
                })
                .collect();
            let format_ordinate =
                |n: Option<f64>| n.map_or_else(|| "—".into(), |n| format!("{n:.6}"));
            let _ = writeln!(
                markdown,
                "| {} | {} | {} | {} | {} | {} | {} |",
                label(set.attribute("name")),
                label(section.attribute("name")),
                value(station),
                value(stations.display(station)),
                format_ordinate(xy.map(|(_, north)| north)),
                format_ordinate(xy.map(|(east, _)| east)),
                if elevations.is_empty() {
                    "—".into()
                } else {
                    elevations.join(" / ")
                }
            );
        }
    }
    profile_details(markdown, &profiles, stations, budget);
    if !sections.is_empty() {
        cross_section_details(markdown, &sections, budget);
    }
}
