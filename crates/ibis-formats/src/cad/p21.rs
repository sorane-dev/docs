// SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;

use super::{CadDrawing, CadEntity};
use crate::ifc::{
    parse_f64_list, parse_ref, parse_ref_list, parse_step_string, split_step_statements,
    split_top_level_args,
};

type Point = (f64, f64);

struct Component<'a> {
    name: &'a str,
    args: Vec<&'a str>,
}

type Records<'a> = BTreeMap<u64, Vec<Component<'a>>>;

// Complex STEP instances concatenate several component calls inside outer
// parentheses. The semicolon tokenizer is shared with the IFC reader.
fn components(mut text: &str) -> Vec<Component<'_>> {
    let mut result = Vec::new();
    while let Some((name, args)) = text.trim_start().split_once('(') {
        let mut depth = 1;
        let mut quoted = false;
        let Some(end) = args.bytes().position(|byte| {
            match byte {
                b'\'' => quoted = !quoted,
                b'(' if !quoted => depth += 1,
                b')' if !quoted => depth -= 1,
                _ => {}
            }
            depth == 0
        }) else {
            break;
        };
        result.push(Component {
            name: name.trim(),
            args: split_top_level_args(&args[..end]),
        });
        text = &args[end + 1..];
    }
    result
}

#[derive(Clone, Copy)]
struct Frame {
    origin: Point,
    x: Point,
    y: Point,
}

impl Frame {
    const IDENTITY: Self = Self {
        origin: (0.0, 0.0),
        x: (1.0, 0.0),
        y: (0.0, 1.0),
    };

    fn vector(self, (x, y): Point) -> Point {
        (self.x.0 * x + self.y.0 * y, self.x.1 * x + self.y.1 * y)
    }

    fn point(self, p: Point) -> Point {
        let (x, y) = self.vector(p);
        (x + self.origin.0, y + self.origin.1)
    }

    fn compose(self, local: Self) -> Self {
        Self {
            origin: self.point(local.origin),
            x: self.vector(local.x),
            y: self.vector(local.y),
        }
    }

    /// Inverts a placement frame before contributing the symbol's own scales.
    fn inverse_placement(self) -> Self {
        let mut inverse = Self {
            origin: (0.0, 0.0),
            x: (self.x.0, self.y.0),
            y: (self.x.1, self.y.1),
        };
        inverse.origin = inverse.vector((-self.origin.0, -self.origin.1));
        inverse
    }
}

fn finite_number(arg: &str) -> Option<f64> {
    let value = arg.parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

fn parameter(arg: &str) -> Option<f64> {
    let (kind, value) = arg.split_once('(')?;
    if !kind.trim().eq_ignore_ascii_case("PARAMETER_VALUE") {
        return None;
    }
    finite_number(value.strip_suffix(')')?.trim())
}

fn polar(angle: f64, distance: f64) -> Point {
    (distance * angle.cos(), distance * angle.sin())
}

struct Drawing<'a> {
    records: Records<'a>,
    layers: BTreeMap<u64, String>,
    result: CadDrawing,
    remaining: usize,
}

impl<'a> Drawing<'a> {
    fn args(&self, id: u64, kind: &str) -> Option<&[&'a str]> {
        self.records
            .get(&id)?
            .iter()
            .find(|component| component.name.eq_ignore_ascii_case(kind))
            .map(|component| component.args.as_slice())
    }

    fn point(&self, id: u64, kind: &str) -> Option<Point> {
        let args = self.args(id, kind)?;
        let values = parse_f64_list(args.get(1)?);
        let [x, y, ..] = values.as_slice() else {
            return None;
        };
        (x.is_finite() && y.is_finite()).then_some((*x, *y))
    }

    fn placement(&self, id: u64) -> Option<Frame> {
        let args = self.args(id, "AXIS2_PLACEMENT_2D")?;
        let origin = self.point(parse_ref(args.get(1)?)?, "CARTESIAN_POINT")?;
        let x = if let Some(direction) = args.get(2).and_then(|arg| parse_ref(arg)) {
            let (x, y) = self.point(direction, "DIRECTION")?;
            let length = x.hypot(y);
            if length == 0.0 || !length.is_finite() {
                return None;
            }
            (x / length, y / length)
        } else {
            (1.0, 0.0)
        };
        Some(Frame {
            origin,
            x,
            y: (-x.1, x.0),
        })
    }

    fn trim(&self, arg: &str) -> (Option<Point>, Option<f64>) {
        let trimmed = arg
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(arg);
        let values = split_top_level_args(trimmed);
        (
            values
                .iter()
                .filter_map(|arg| parse_ref(arg))
                .find_map(|id| self.point(id, "CARTESIAN_POINT")),
            values.into_iter().find_map(parameter),
        )
    }

    fn line_point(&self, args: &[&str], t: f64) -> Option<Point> {
        let (px, py) = self.point(parse_ref(args.get(1)?)?, "CARTESIAN_POINT")?;
        let vector = self.args(parse_ref(args.get(2)?)?, "VECTOR")?;
        let (dx, dy) = self.point(parse_ref(vector.get(1)?)?, "DIRECTION")?;
        let magnitude = finite_number(vector.get(2)?)?;
        let length = dx.hypot(dy);
        (length > 0.0 && length.is_finite()).then(|| {
            (
                px + t * magnitude * (dx / length),
                py + t * magnitude * (dy / length),
            )
        })
    }

    fn circle_geometry(&self, id: u64) -> Option<(Frame, f64)> {
        let args = self.args(id, "CIRCLE")?;
        let placement = self.placement(parse_ref(args.get(1)?)?)?;
        let radius = finite_number(args.get(2)?)?;
        (radius > 0.0).then_some((placement, radius))
    }

    fn circle_entity(frame: Frame, radius: f64, arc: Option<(f64, f64)>, layer: &str) -> CadEntity {
        let sx = frame.x.0.hypot(frame.x.1);
        let sy = frame.y.0.hypot(frame.y.1);
        let dot = frame.x.0 * frame.y.0 + frame.x.1 * frame.y.1;
        let mirrored = frame.x.0 * frame.y.1 < frame.x.1 * frame.y.0;
        let (cx, cy) = frame.origin;
        if (sx - sy).abs() <= sx.max(sy) * 1e-9 && dot.abs() <= sx * sy * 1e-9 {
            return if let Some((start, end)) = arc {
                let angle = |value| {
                    let (x, y) = frame.vector(polar(value, 1.0));
                    y.atan2(x).to_degrees()
                };
                let (mut start_deg, mut end_deg) = (angle(start), angle(end));
                if mirrored {
                    std::mem::swap(&mut start_deg, &mut end_deg);
                }
                CadEntity::Arc {
                    layer: layer.into(),
                    cx,
                    cy,
                    r: radius * sx,
                    start_deg,
                    end_deg,
                }
            } else {
                CadEntity::Circle {
                    layer: layer.into(),
                    cx,
                    cy,
                    r: radius * sx,
                }
            };
        }

        // The shared CAD renderer represents ellipses with sampled polylines.
        let (start, sweep, closed) =
            arc.map_or((0.0, std::f64::consts::TAU, true), |(start, end)| {
                (
                    start,
                    (end - start).rem_euclid(std::f64::consts::TAU),
                    false,
                )
            });
        let steps = (64.0 * sweep / std::f64::consts::TAU).ceil().max(1.0) as u32;
        let points = (0..=steps)
            .map(|i| {
                frame.point(polar(
                    start + sweep * f64::from(i) / f64::from(steps),
                    radius,
                ))
            })
            .collect();
        CadEntity::Polyline {
            layer: layer.into(),
            points,
            closed,
        }
    }

    fn trimmed_curve(&self, args: &[&str], frame: Frame, layer: &str) -> Option<CadEntity> {
        let basis = parse_ref(args.get(1)?)?;
        let mut first = self.trim(args.get(2)?);
        let mut second = self.trim(args.get(3)?);
        if args
            .get(4)
            .is_some_and(|flag| flag.eq_ignore_ascii_case(".F."))
        {
            std::mem::swap(&mut first, &mut second);
        }
        if let Some(line) = self.args(basis, "LINE") {
            let position = |(point, t): (Option<Point>, Option<f64>)| {
                point
                    .or_else(|| self.line_point(line, t?))
                    .map(|p| frame.point(p))
            };
            let (x1, y1) = position(first)?;
            let (x2, y2) = position(second)?;
            return Some(CadEntity::Line {
                layer: layer.into(),
                x1,
                y1,
                x2,
                y2,
            });
        }
        let (circle, radius) = self.circle_geometry(basis)?;
        let angle = |(point, t): (Option<Point>, Option<f64>)| {
            point
                .map(|p| circle.inverse_placement().point(p))
                .map(|(x, y)| y.atan2(x))
                .or(t)
        };
        let (start, end) = (angle(first)?, angle(second)?);
        Some(Self::circle_entity(
            frame.compose(circle),
            radius,
            Some((start, end)),
            layer,
        ))
    }

    fn polyline(&self, args: &[&str], frame: Frame, layer: &str) -> Option<CadEntity> {
        let points: Vec<_> = parse_ref_list(args.get(1)?)
            .into_iter()
            .map(|id| self.point(id, "CARTESIAN_POINT").map(|p| frame.point(p)))
            .collect::<Option<_>>()?;
        if points.len() < 2 {
            return None;
        }
        let closed = points.len() > 2 && points.first() == points.last();
        Some(CadEntity::Polyline {
            layer: layer.into(),
            points,
            closed,
        })
    }

    fn text(&self, args: &[&str], frame: Frame, layer: &str) -> Option<CadEntity> {
        let text = parse_step_string(args.get(1)?)?;
        let frame = frame.compose(self.placement(parse_ref(args.get(2)?)?)?);
        let (x, y) = frame.origin;
        let extent = parse_ref(args.get(6)?)?;
        let size = self
            .args(extent, "PLANAR_EXTENT")
            .or_else(|| self.args(extent, "PLANAR_BOX"))?;
        let height = finite_number(size.get(2)?)? * frame.y.0.hypot(frame.y.1);
        Some(CadEntity::Text {
            layer: layer.into(),
            x,
            y,
            height,
            text,
        })
    }

    fn geometry(&self, id: u64, frame: Frame, layer: &str) -> Option<CadEntity> {
        if let Some(args) = self.args(id, "POLYLINE") {
            return self.polyline(args, frame, layer);
        }
        if let Some(args) = self.args(id, "TRIMMED_CURVE") {
            return self.trimmed_curve(args, frame, layer);
        }
        if let Some((circle, radius)) = self.circle_geometry(id) {
            return Some(Self::circle_entity(
                frame.compose(circle),
                radius,
                None,
                layer,
            ));
        }
        self.args(id, "TEXT_LITERAL_WITH_EXTENT")
            .or_else(|| self.args(id, "TEXT_LITERAL_WITH_BOX"))
            .and_then(|args| self.text(args, frame, layer))
    }

    fn mapped_group(&self, args: &[&str]) -> Option<(Frame, Vec<u64>)> {
        let (source, target) = (parse_ref(args.first()?)?, parse_ref(args.get(1)?)?);
        let map = self
            .args(source, "SYMBOL_REPRESENTATION_MAP")
            .or_else(|| self.args(source, "REPRESENTATION_MAP"))?;
        let origin = self.placement(parse_ref(map.first()?)?)?;
        let group = self.args(
            parse_ref(map.get(1)?)?,
            "DRAUGHTING_SUBFIGURE_REPRESENTATION",
        )?;
        let name = parse_step_string(group.first()?)?;
        // This named group carries paper background metadata in SXF files.
        if name.contains("$$ATRU$$") && name.contains("$$背景色$$") {
            return Some((Frame::IDENTITY, Vec::new()));
        }
        let target = self.args(target, "SYMBOL_TARGET")?;
        let mut frame = self.placement(parse_ref(target.get(1)?)?)?;
        let (sx, sy) = (
            finite_number(target.get(2)?)?,
            finite_number(target.get(3)?)?,
        );
        frame.x = (frame.x.0 * sx, frame.x.1 * sx);
        frame.y = (frame.y.0 * sy, frame.y.1 * sy);
        Some((
            frame.compose(origin.inverse_placement()),
            parse_ref_list(group.get(1)?),
        ))
    }

    fn children(&self, id: u64) -> Option<(Frame, Vec<u64>)> {
        if let Some(args) = self.args(id, "MAPPED_ITEM") {
            return self.mapped_group(args);
        }
        for (kind, index) in [("DRAUGHTING_CALLOUT", 0), ("COMPOSITE_CURVE", 1)] {
            if let Some(list) = self.args(id, kind).and_then(|args| args.get(index)) {
                return Some((Frame::IDENTITY, parse_ref_list(list)));
            }
        }
        let child = self
            .args(id, "STYLED_ITEM")
            .and_then(|args| args.last())
            .or_else(|| {
                self.args(id, "COMPOSITE_CURVE_SEGMENT")
                    .and_then(|args| args.get(2))
            })?;
        Some((Frame::IDENTITY, vec![parse_ref(child)?]))
    }

    fn visit(&mut self, id: u64, frame: Frame, inherited: &str, ancestors: &mut Vec<u64>) {
        // Prevent recursive references or repeatedly instanced groups from
        // expanding beyond a preview sized proportionally to the STEP input.
        if self.remaining == 0 || ancestors.len() >= 64 || ancestors.contains(&id) {
            self.result.skipped_items += 1;
            return;
        }
        self.remaining -= 1;
        let layer = self
            .layers
            .get(&id)
            .map(String::as_str)
            .unwrap_or(inherited);
        if let Some(entity) = self.geometry(id, frame, layer) {
            self.result.layers.insert(layer.into());
            self.result.entities.push(entity);
        } else if let Some((local, children)) = self.children(id) {
            let layer = layer.to_owned();
            ancestors.push(id);
            for child in children {
                self.visit(child, frame.compose(local), &layer, ancestors);
                if self.remaining == 0 {
                    break;
                }
            }
            ancestors.pop();
        } else if self.args(id, "PLANAR_BOX").is_none()
            && self.args(id, "AXIS2_PLACEMENT_2D").is_none()
        {
            self.result.skipped_items += 1;
        }
    }
}

pub(super) fn parse(text: &str) -> CadDrawing {
    let statements = split_step_statements(text);
    let mut result = CadDrawing {
        format: "SXF (STEP AP202 / .p21)".into(),
        ..Default::default()
    };
    let mut records = Records::new();
    for statement in &statements {
        let entry = statement.trim();
        if let Some((id, record)) = entry.split_once('=')
            && let Some(id) = parse_ref(id)
        {
            let record = record.trim();
            let record = record
                .strip_prefix('(')
                .and_then(|s| s.strip_suffix(')'))
                .unwrap_or(record);
            records.insert(id, components(record));
        } else if result.title.is_empty()
            && entry
                .get(..9)
                .is_some_and(|name| name.eq_ignore_ascii_case("FILE_NAME"))
            && let Some(component) = components(entry).into_iter().next()
            && component.name.eq_ignore_ascii_case("FILE_NAME")
            && let Some(name) = component
                .args
                .first()
                .and_then(|value| parse_step_string(value))
        {
            result.title = name;
        }
    }
    let mut drawing = Drawing {
        remaining: records.len().saturating_mul(8),
        records,
        result,
        layers: BTreeMap::new(),
    };
    for &id in drawing.records.keys() {
        if let Some(args) = drawing.args(id, "PRESENTATION_LAYER_ASSIGNMENT")
            && let Some(layer) = args.first().and_then(|arg| parse_step_string(arg))
            && !layer.starts_with("$$SXF_dummy_layer")
            && let Some(items) = args.get(2)
        {
            for item in parse_ref_list(items) {
                drawing.layers.entry(item).or_insert_with(|| layer.clone());
            }
        }
    }
    let roots = drawing
        .records
        .keys()
        .find_map(|&id| drawing.args(id, "DRAWING_SHEET_REVISION"))
        .and_then(|args| args.get(1))
        .map(|items| parse_ref_list(items))
        .unwrap_or_default();
    for id in roots {
        drawing.visit(id, Frame::IDENTITY, "0", &mut Vec::new());
        if drawing.remaining == 0 {
            drawing.result.skipped_items += 1;
            break;
        }
    }
    drawing.result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cad;

    #[test]
    fn opens_sxf_ap202_geometry_with_layer_and_placement() {
        let source = br#"ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('SCADEC AP202_mode'),'2;1');
FILE_NAME('Road Section');
ENDSEC;
DATA;
/* comments may contain semicolons and quotes ' */
#1=CARTESIAN_POINT('',(1.,1.));
#2=CARTESIAN_POINT('',(4.,1.));
#3=DIRECTION('',(1.,0.));
#4=VECTOR('',#3,3.);
#5=LINE('',#1,#4);
#6=TRIMMED_CURVE('',#5,(PARAMETER_VALUE(0.)),(PARAMETER_VALUE(1.)),.T.,.PARAMETER.);
#7=(ANNOTATION_CURVE_OCCURRENCE() STYLED_ITEM((),#6));
#8=AXIS2_PLACEMENT_2D('',#1,#3);
#9=CIRCLE('',#8,2.);
#10=TRIMMED_CURVE('',#9,(PARAMETER_VALUE(0.)),(PARAMETER_VALUE(1.5707963267948966)),.T.,.PARAMETER.);
#11=POLYLINE('',(#1,#2));
#12=DRAUGHTING_SUBFIGURE_REPRESENTATION('Section',(#11),$);
#13=SYMBOL_REPRESENTATION_MAP(#8,#12);
#14=CARTESIAN_POINT('',(100.,20.));
#15=DIRECTION('',(0.,1.));
#16=AXIS2_PLACEMENT_2D('',#14,#15);
#17=SYMBOL_TARGET('',#16,2.,3.);
#18=(ANNOTATION_SYMBOL() MAPPED_ITEM(#13,#17) REPRESENTATION_ITEM(''));
#19=PLANAR_EXTENT('',20.,3.);
#20=TEXT_LITERAL_WITH_EXTENT('','\X2\65AD9762\X0\; it''s here',#8,'baseline left',.RIGHT.,$,#19);
#21=DRAWING_SHEET_REVISION('Paper',(#7,#10,#18,#20,#30,#31),$,'1');
#22=PRESENTATION_LAYER_ASSIGNMENT('Centerline','',(#7));
#23=PRESENTATION_LAYER_ASSIGNMENT('Placed','',(#18));
#30=ANNOTATION_FILL_AREA('',#1,());
#31=STYLED_ITEM('',(),#31);
ENDSEC;
END-ISO-10303-21;"#;
        let drawing = cad::parse(source).unwrap();
        assert_eq!(drawing.title, "Road Section");
        assert_eq!(drawing.skipped_items, 2);
        assert_eq!(drawing.entities.len(), 4);
        assert!(
            matches!(&drawing.entities[0], CadEntity::Line { layer, x1: 1.0, y1: 1.0, x2: 4.0, y2: 1.0 } if layer == "Centerline")
        );
        assert!(
            matches!(&drawing.entities[1], CadEntity::Arc { r: 2.0, start_deg: 0.0, end_deg, .. } if (*end_deg - 90.0).abs() < 1e-9)
        );
        assert!(
            matches!(&drawing.entities[2], CadEntity::Polyline { layer, points, .. } if layer == "Placed" && points == &[(100.0, 20.0), (100.0, 26.0)])
        );
        assert!(
            matches!(&drawing.entities[3], CadEntity::Text { x: 1.0, y: 1.0, height: 3.0, text, .. } if text == "断面; it's here")
        );

        let svg = cad::to_svg(source).unwrap();
        assert!(svg.contains("<line") && svg.contains("<path") && svg.contains("<polyline"));
        assert!(svg.contains("断面; it's here"));
        let markdown = cad::to_markdown(source).unwrap();
        assert!(markdown.contains("Items omitted from preview:** 2"));
        crate::open(source.as_slice()).unwrap();
    }
}
