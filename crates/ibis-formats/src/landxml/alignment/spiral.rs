// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use roxmltree::Node;

use super::{ARC_CHORD_TOLERANCE, Endpoint, children, number};

const INPUT_TOLERANCE: f64 = 0.005;

// Curvature changes linearly with distance along a clothoid. Keep its
// length and curvature independent of the polyline used for display.
pub(super) struct Spiral {
    pub(super) length: f64,
    start_curvature: f64,
    end_curvature: f64,
    heading: f64,
}

impl Spiral {
    pub(super) fn read(
        node: Node<'_, '_>,
        start: &Endpoint<'_>,
        end: &Endpoint<'_>,
    ) -> Result<Self, &'static str> {
        if node.attribute("spiType") != Some("clothoid") {
            return Err("クロソイド以外の緩和曲線種別");
        }
        let direction = match node.attribute("rot") {
            Some("cw") => -1.0,
            Some("ccw") => 1.0,
            _ => return Err("回転方向に cw または ccw の指定が必要です"),
        };
        let curvature = |name| match node.attribute(name).map(str::trim) {
            Some("INF") => Some(0.0),
            raw => number(raw).filter(|r| *r > 0.0).map(|r| direction / r),
        };
        let mut spiral = Self {
            length: number(node.attribute("length"))
                .filter(|n| *n > 0.0)
                .ok_or("緩和曲線長が不正です")?,
            start_curvature: curvature("radiusStart").ok_or("開始半径が不正です")?,
            end_curvature: curvature("radiusEnd").ok_or("終了半径が不正です")?,
            heading: 0.0,
        };
        let turn_bound = spiral.max_curvature() * spiral.length;
        if !turn_bound.is_finite() || turn_bound > 32.0 {
            return Err("積分の上限を超える緩和曲線です");
        }
        let change = (spiral.end_curvature - spiral.start_curvature).abs();
        if change == 0.0 {
            return Err("緩和曲線の始終半径が同じです");
        }
        let parameter = (spiral.length / change).sqrt();
        if let Some(raw) = children(node, "Feature")
            .flat_map(|feature| children(feature, "Property"))
            .find(|property| {
                property
                    .attribute("label")
                    .is_some_and(|label| label.trim() == "A")
            })
            .and_then(|property| property.attribute("value"))
        {
            let declared = number(Some(raw)).filter(|n| *n > 0.0);
            if !declared.is_some_and(|a| (a - parameter).abs() <= INPUT_TOLERANCE) {
                return Err("クロソイド定数 A と半径・長さが一致しません");
            }
        }

        let (local_x, local_y) = spiral.displacement(1.0);
        let (dx, dy) = (end.east - start.east, end.north - start.north);
        let chord = dx.hypot(dy);
        if !chord.is_finite()
            || chord == 0.0
            || (chord - local_x.hypot(local_y)).abs() > INPUT_TOLERANCE
        {
            return Err("緩和曲線の長さ・半径と端点間距離が一致しません");
        }
        spiral.heading = dy.atan2(dx) - local_y.atan2(local_x);

        let pi = children(node, "PI")
            .next()
            .and_then(Endpoint::read)
            .ok_or("接線交点 PI の座標がありません、または不正です")?;
        for (endpoint, heading) in [
            (start, spiral.heading),
            (end, spiral.heading + spiral.turn(1.0)),
        ] {
            let (sin, cos) = heading.sin_cos();
            let distance = (pi.east - endpoint.east) * sin - (pi.north - endpoint.north) * cos;
            if !distance.is_finite() || distance.abs() > INPUT_TOLERANCE {
                return Err("接線交点 PI が計算した始終点の接線上にありません");
            }
        }
        Ok(spiral)
    }

    fn max_curvature(&self) -> f64 {
        self.start_curvature.abs().max(self.end_curvature.abs())
    }

    fn turn(&self, t: f64) -> f64 {
        (self.start_curvature + (self.end_curvature - self.start_curvature) * t / 2.0)
            * (self.length * t)
    }

    fn displacement(&self, t: f64) -> (f64, f64) {
        // Eight-point Gauss–Legendre quadrature, splitting the interval so
        // the turn in each piece is bounded by half a radian.
        const QUADRATURE: [(f64, f64); 4] = [
            (0.1834346424956498, 0.3626837833783620),
            (0.5255324099163290, 0.3137066458778873),
            (0.7966664774136267, 0.2223810344533745),
            (0.9602898564975363, 0.1012285362903763),
        ];
        let count = (2.0 * self.max_curvature() * self.length * t)
            .ceil()
            .max(1.0) as usize;
        let half = t / (2 * count) as f64;
        let mut x = 0.0;
        let mut y = 0.0;
        for i in 0..count {
            let mid = (2 * i + 1) as f64 * half;
            for (node, weight) in QUADRATURE {
                for sign in [-1.0, 1.0] {
                    let (sin, cos) = self.turn(mid + sign * node * half).sin_cos();
                    x += weight * cos;
                    y += weight * sin;
                }
            }
        }
        (x * half * self.length, y * half * self.length)
    }

    pub(super) fn at(&self, start: (f64, f64), t: f64) -> (f64, f64) {
        let (x, y) = self.displacement(t);
        let (sin, cos) = self.heading.sin_cos();
        (start.0 + x * cos - y * sin, start.1 + x * sin + y * cos)
    }

    pub(super) fn steps(&self) -> usize {
        // Linear interpolation error bound = max curvature × step length² / 8.
        (self.length * (self.max_curvature() / (8.0 * ARC_CHORD_TOLERANCE)).sqrt())
            .ceil()
            .max(4.0) as usize
    }

    pub(super) fn summary(&self) -> String {
        format!(
            "クロソイド ({}、曲線長 {})",
            if self.start_curvature + self.end_curvature < 0.0 {
                "時計回り"
            } else {
                "反時計回り"
            },
            self.length
        )
    }
}
