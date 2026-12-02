// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Horizontal alignments and source stationing from J-LandXML.

use std::collections::BTreeMap;
use std::f64::consts::{PI, TAU};
use std::fmt::Write;

use roxmltree::Node;

use super::{NS, children, label};
use crate::gis::{GisDataset, GisFeature, GisGeometry};

const MAX_PREVIEW_ELEMENTS: usize = 20_000;
const MAX_PREVIEW_VERTICES: usize = 200_000;
const MAX_ARC_STEPS: usize = 2_048;
// Tolerate rounded coordinates in the source unit. Bound the chord error
// separately so that tessellation does not depend on source consistency.
const ARC_INPUT_TOLERANCE: f64 = 0.005;
const ARC_CHORD_TOLERANCE: f64 = 0.005;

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

fn endpoints<'a>(node: Node<'a, '_>) -> Option<(Endpoint<'a>, Endpoint<'a>)> {
    let start = Endpoint::read(children(node, "Start").next()?)?;
    let end = Endpoint::read(children(node, "End").next()?)?;
    Some((start, end))
}

struct Arc {
    center: (f64, f64),
    radius: f64,
    start_angle: f64,
    sweep: f64,
    length: f64,
}

impl Arc {
    fn read(
        node: Node<'_, '_>,
        start: &Endpoint<'_>,
        end: &Endpoint<'_>,
    ) -> Result<Self, &'static str> {
        let center = children(node, "Center")
            .next()
            .and_then(Endpoint::read)
            .ok_or("中心座標がありません、または不正です")?
            .svg_position();
        let from_center = |point: &Endpoint<'_>| (point.east - center.0, point.north - center.1);
        let (sx, sy) = from_center(start);
        let (ex, ey) = from_center(end);
        let start_radius = sx.hypot(sy);
        let end_radius = ex.hypot(ey);
        let radius = match node.attribute("radius") {
            Some(raw) => number(Some(raw)).ok_or("半径が不正です")?,
            None => start_radius,
        };
        if !radius.is_finite() || radius <= 0.0 || start_radius == 0.0 || end_radius == 0.0 {
            return Err("半径または中心から端点までの距離が不正です");
        }
        if (start_radius - radius).abs() > ARC_INPUT_TOLERANCE
            || (end_radius - radius).abs() > ARC_INPUT_TOLERANCE
        {
            return Err("半径と中心・端点の座標が一致しません");
        }

        let direction = match node.attribute("rot") {
            Some("cw") => -1.0,
            Some("ccw") => 1.0,
            _ => return Err("回転方向に cw または ccw の指定が必要です"),
        };
        let declared_length = node
            .attribute("length")
            .map(|raw| {
                number(Some(raw))
                    .filter(|n| *n > 0.0)
                    .ok_or("弧長が不正です")
            })
            .transpose()?;
        let start_angle = sy.atan2(sx);
        let end_angle = ey.atan2(ex);
        let mut angle = ((end_angle - start_angle) * direction).rem_euclid(TAU);
        if start.svg_position() == end.svg_position() {
            if !declared_length
                .is_some_and(|length| (length - radius * TAU).abs() <= ARC_INPUT_TOLERANCE)
            {
                return Err("始点と終点が同じで全周の弧長が確認できません");
            }
            angle = TAU;
        } else if angle <= 0.0 || angle >= TAU {
            return Err("端点から円弧の角度を決定できません");
        }
        let calculated_length = radius * angle;
        if !calculated_length.is_finite() || calculated_length <= 0.0 {
            return Err("弧長を計算できません");
        }
        if declared_length
            .is_some_and(|length| (length - calculated_length).abs() > ARC_INPUT_TOLERANCE)
        {
            return Err("弧長と端点・半径・回転方向が一致しません");
        }
        Ok(Self {
            center,
            radius,
            start_angle,
            sweep: direction * angle,
            length: declared_length.unwrap_or(calculated_length),
        })
    }

    fn steps(&self) -> usize {
        // Sagitta = 2r sin²(step/4). The angular cap keeps even small arcs legible.
        let step = (4.0
            * ((ARC_CHORD_TOLERANCE / 2.0) / self.radius)
                .sqrt()
                .min(1.0)
                .asin())
        .min(PI / 8.0);
        (self.sweep.abs() / step).ceil() as usize
    }

    fn polyline(&self, start: &Endpoint<'_>, end: &Endpoint<'_>, steps: usize) -> GisGeometry {
        let mut points = Vec::with_capacity(steps + 1);
        points.push(start.svg_position());
        for step in 1..steps {
            let theta = self.start_angle + self.sweep * (step as f64 / steps as f64);
            let (sin, cos) = theta.sin_cos();
            points.push((
                self.center.0 + self.radius * cos,
                self.center.1 + self.radius * sin,
            ));
        }
        points.push(end.svg_position());
        GisGeometry::LineString(points)
    }

    fn summary(&self) -> String {
        let direction = if self.sweep < 0.0 {
            "時計回り"
        } else {
            "反時計回り"
        };
        format!(
            "円曲線 ({direction}、中心 X {} / Y {}、半径 {}、弧長 {})",
            self.center.1, self.center.0, self.radius, self.length
        )
    }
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
        "平面図の橙色は中心線形です。要素ごとの距離標は、測点のブレーキを適用する前の値です。\n",
    ));
    let mut valid_elements = 0;
    let mut plotted = 0;
    let mut vertices = 0;
    let mut oversized_arcs = 0;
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
        let mut invalid_arcs = BTreeMap::new();
        let mut lengths_from_coordinates = 0;
        let mut wrote_header = false;
        let elements = children(alignment, "CoordGeom").flat_map(|geom| {
            geom.children()
                .filter(|node| node.tag_name().namespace() == Some(NS))
        });
        for element in elements {
            let kind = element.tag_name().name();
            let declared_length = distance(element);
            if !matches!(kind, "Line" | "Curve") {
                *unsupported.entry(kind).or_insert(0) += 1;
                station = advance(station, declared_length);
                continue;
            }
            let points = endpoints(element);
            let (start, end, arc, length) = if kind == "Curve" {
                let result = points
                    .ok_or("始点または終点の座標がありません、または不正です")
                    .and_then(|(start, end)| {
                        let arc = Arc::read(element, &start, &end)?;
                        Ok((start, end, arc))
                    });
                match result {
                    Ok((start, end, arc)) => {
                        let length = arc.length;
                        (start, end, Some(arc), length)
                    }
                    Err(reason) => {
                        *invalid_arcs.entry(reason).or_insert(0) += 1;
                        station = None;
                        continue;
                    }
                }
            } else {
                let Some((start, end, planar_length)) = points.and_then(|(start, end)| {
                    let length = start.distance_to(&end)?;
                    Some((start, end, length))
                }) else {
                    invalid += 1;
                    station = advance(station, declared_length);
                    continue;
                };
                let declared_length = declared_length.filter(|length| *length > 0.0);
                if declared_length.is_none() {
                    lengths_from_coordinates += 1;
                }
                (start, end, None, declared_length.unwrap_or(planar_length))
            };
            let end_station = advance(station, Some(length));
            if !wrote_header {
                markdown.push_str(concat!(
                    "\n| 開始点（X, Y, 標高） | 終了点（X, Y, 標高） | 開始距離標 | 終了距離標 | 線形要素 |\n",
                    "| --- | --- | ---: | ---: | --- |\n",
                ));
                wrote_header = true;
            }
            let _ = writeln!(
                markdown,
                "| {} | {} | {} | {} | {} |",
                start.summary(),
                end.summary(),
                value(station),
                value(end_station),
                arc.as_ref().map_or_else(|| "直線".into(), Arc::summary),
            );
            station = end_station;
            valid_elements += 1;
            if render {
                let steps = arc.as_ref().map_or(1, Arc::steps);
                if steps > MAX_ARC_STEPS {
                    oversized_arcs += 1;
                } else if plotted < MAX_PREVIEW_ELEMENTS
                    && vertices + steps + 1 <= MAX_PREVIEW_VERTICES
                {
                    lines.geometries.push(match arc {
                        Some(arc) => arc.polyline(&start, &end, steps),
                        None => {
                            GisGeometry::LineString(vec![start.svg_position(), end.svg_position()])
                        }
                    });
                    plotted += 1;
                    vertices += steps + 1;
                }
            }
        }
        if !lines.geometries.is_empty() {
            dataset.features.push(lines);
        }
        if !wrote_header {
            markdown.push_str("\n表示できる直線・円曲線がありません。\n");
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
        if !invalid_arcs.is_empty() {
            markdown.push_str("\n描画できない円曲線\n\n");
            for (reason, count) in invalid_arcs {
                let _ = writeln!(markdown, "- {reason}（{count} 件）");
            }
        }
        if !unsupported.is_empty() {
            let _ = writeln!(markdown, "\n描画対象外の線形要素\n");
            for (kind, count) in unsupported {
                let _ = writeln!(markdown, "- {}（{count} 件）", label(Some(kind)));
            }
        }
        station_equations(markdown, alignment);
    }

    if render && plotted < valid_elements {
        let _ = writeln!(
            markdown,
            "\n描画上限により、中心線形は全 {valid_elements} 要素のうち {plotted} 要素を表示しています。"
        );
    }
    if oversized_arcs > 0 {
        let _ = writeln!(
            markdown,
            "\n指定の精度で描くと線分数の上限を超える円曲線：{oversized_arcs} 件"
        );
    }
}
