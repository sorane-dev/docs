// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Horizontal alignments and source stationing from J-LandXML.

use std::collections::BTreeMap;
use std::fmt::Write;

use roxmltree::Node;

use super::{NS, children, label};
use crate::gis::{GisDataset, GisFeature, GisGeometry};

const MAX_PREVIEW_LINES: usize = 20_000;

fn number(value: Option<&str>) -> Option<f64> {
    value?.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

fn value(value: Option<f64>) -> String {
    value.map_or_else(|| "—".into(), |n| n.to_string())
}

fn distance(node: Node<'_, '_>) -> Option<f64> {
    number(node.attribute("length")).filter(|n| *n >= 0.0)
}

fn advance(station: Option<f64>, length: Option<f64>) -> Option<f64> {
    let end = station? + length?;
    end.is_finite().then_some(end)
}

struct Endpoint<'a> {
    name: Option<&'a str>,
    north: f64,
    east: f64,
    elevation: Option<f64>,
}

impl<'a> Endpoint<'a> {
    fn read(node: Node<'a, '_>) -> Option<Self> {
        let mut parts = node.text()?.split_whitespace();
        let north = number(parts.next())?;
        let east = number(parts.next())?;
        let elevation = match parts.next() {
            Some(text) => Some(number(Some(text))?),
            None => None,
        };
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            name: node.attribute("name"),
            north,
            east,
            elevation,
        })
    }

    fn svg_position(&self) -> (f64, f64) {
        // The exchange order is northing, easting, optional elevation.
        (self.east, self.north)
    }

    fn summary(&self) -> String {
        format!(
            "{} ({}, {}, {})",
            label(self.name),
            self.north,
            self.east,
            value(self.elevation),
        )
    }

    fn distance_to(&self, end: &Self) -> Option<f64> {
        let length = (end.east - self.east).hypot(end.north - self.north);
        (length.is_finite() && length > 0.0).then_some(length)
    }
}

fn line<'a>(node: Node<'a, '_>) -> Option<(Endpoint<'a>, Endpoint<'a>, f64)> {
    let start = Endpoint::read(children(node, "Start").next()?)?;
    let end = Endpoint::read(children(node, "End").next()?)?;
    let length = start.distance_to(&end)?;
    Some((start, end, length))
}

fn station_equations(markdown: &mut String, alignment: Node<'_, '_>) {
    let mut equations = children(alignment, "StaEquation").peekable();
    if equations.peek().is_none() {
        return;
    }
    markdown.push_str(concat!(
        "\n測点のブレーキ（原データ）\n\n",
        "| 内部の距離標 | 切替前の距離標 | 切替後の距離標 |\n",
        "| ---: | ---: | ---: |\n",
    ));
    for equation in equations {
        let station = |name| value(number(equation.attribute(name)));
        let _ = writeln!(
            markdown,
            "| {} | {} | {} |",
            station("staInternal"),
            station("staBack"),
            station("staAhead"),
        );
    }
}

pub(super) fn append(
    root: Node<'_, '_>,
    markdown: &mut String,
    dataset: &mut GisDataset,
    render: bool,
) {
    let mut alignments = children(root, "Alignments")
        .flat_map(|group| children(group, "Alignment").map(move |alignment| (group, alignment)))
        .peekable();
    if alignments.peek().is_none() {
        return;
    }

    markdown.push_str(concat!(
        "\n## 中心線形と測点\n\n",
        "平面図の橙色は中心線形の直線です。直線ごとの距離標は、測点のブレーキを適用する前の値です。\n",
    ));
    let mut visible_lines = 0;
    for (group, alignment) in alignments {
        let start_station = number(alignment.attribute("staStart"));
        let length = distance(alignment);
        let interval = children(alignment, "Feature")
            .find(|feature| feature.attribute("name") == Some("Interval"));
        let interval_value = |kind| {
            value(interval.and_then(|feature| {
                let p =
                    children(feature, "Property").find(|p| p.attribute("label") == Some(kind))?;
                number(p.attribute("value")).filter(|n| *n > 0.0)
            }))
        };
        let _ = writeln!(
            markdown,
            "\n### 中心線形 {}\n\n- 線形セット：{}\n- 開始距離標：{}\n- 総延長：{}\n- 終了距離標（ブレーキ適用前）：{}\n- 主測点間隔：{}\n- 副測点間隔（記載値）：{}",
            label(alignment.attribute("name")).replace('#', "&#35;"),
            label(group.attribute("name")),
            value(start_station),
            value(length),
            value(advance(start_station, length)),
            interval_value("main"),
            interval_value("sub"),
        );

        let mut station = start_station;
        let mut lines = GisFeature::default();
        let mut unsupported = BTreeMap::new();
        let mut invalid = 0;
        let mut lengths_from_coordinates = 0;
        let mut wrote_header = false;
        let elements = children(alignment, "CoordGeom").flat_map(|geom| {
            geom.children()
                .filter(|node| node.tag_name().namespace() == Some(NS))
        });
        for element in elements {
            let kind = element.tag_name().name();
            let declared_length = distance(element);
            if kind != "Line" {
                *unsupported.entry(kind).or_insert(0) += 1;
                station = advance(station, declared_length);
                continue;
            }
            let Some((start, end, planar_length)) = line(element) else {
                invalid += 1;
                station = advance(station, declared_length);
                continue;
            };
            let declared_length = declared_length.filter(|length| *length > 0.0);
            if declared_length.is_none() {
                lengths_from_coordinates += 1;
            }
            let end_station = advance(station, Some(declared_length.unwrap_or(planar_length)));
            if !wrote_header {
                markdown.push_str(concat!(
                    "\n| 開始点（X, Y, 標高） | 終了点（X, Y, 標高） | 開始距離標 | 終了距離標 |\n",
                    "| --- | --- | ---: | ---: |\n",
                ));
                wrote_header = true;
            }
            let _ = writeln!(
                markdown,
                "| {} | {} | {} | {} |",
                start.summary(),
                end.summary(),
                value(station),
                value(end_station),
            );
            station = end_station;
            if render && visible_lines < MAX_PREVIEW_LINES {
                lines.geometries.push(GisGeometry::LineString(vec![
                    start.svg_position(),
                    end.svg_position(),
                ]));
            }
            visible_lines += 1;
        }
        if !lines.geometries.is_empty() {
            dataset.features.push(lines);
        }
        if !wrote_header {
            markdown.push_str("\n表示できる直線がありません。\n");
        }
        if lengths_from_coordinates != 0 {
            let _ = writeln!(
                markdown,
                "\n有効な長さの指定がない直線 {lengths_from_coordinates} 件は、端点間の平面距離で距離標を計算しています。"
            );
        }
        if invalid != 0 {
            let _ = writeln!(markdown, "\n始点・終点を読み取れない直線：{invalid} 件");
        }
        if !unsupported.is_empty() {
            let _ = writeln!(markdown, "\n描画対象外の線形要素\n");
            for (kind, count) in unsupported {
                let _ = writeln!(markdown, "- {}（{count} 件）", label(Some(kind)));
            }
        }
        station_equations(markdown, alignment);
    }

    if visible_lines > MAX_PREVIEW_LINES {
        let _ = writeln!(
            markdown,
            "\n平面図は表示対象 {visible_lines} 直線のうち先頭の {MAX_PREVIEW_LINES} 直線を描画します。"
        );
    }
}
