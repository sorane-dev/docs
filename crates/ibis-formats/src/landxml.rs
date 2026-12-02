// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Plan-view preview of J-LandXML terrain and alignments.

use std::collections::HashMap;
use std::fmt::Write;

use quick_xml::{NsReader, events::Event, name::ResolveResult};
use roxmltree::Node;

use crate::Error;
use crate::gis::{GisDataset, GisFeature, GisGeometry, dataset_to_svg_with_line_stroke};

mod alignment;

const NS: &str = "http://www.landxml.org/schema/LandXML-1.2";
const MAX_PREVIEW_FACES: usize = 20_000;

pub fn is_landxml(data: &[u8]) -> bool {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    if data
        .iter()
        .copied()
        .find(|byte| !byte.is_ascii_whitespace())
        != Some(b'<')
    {
        return false;
    }
    let mut reader = NsReader::from_reader(data);
    loop {
        match reader.read_resolved_event() {
            Ok((ns, Event::Start(root) | Event::Empty(root))) => {
                return root.local_name().as_ref() == "LandXML"
                    && matches!(ns, ResolveResult::Bound(ns) if ns.as_ref() == NS);
            }
            Ok((_, Event::Decl(_) | Event::PI(_) | Event::Comment(_))) => {}
            Ok((_, Event::Text(text)))
                if text.as_ref().bytes().all(|byte| byte.is_ascii_whitespace()) => {}
            _ => return false,
        }
    }
}

fn children<'a, 'input>(
    node: Node<'a, 'input>,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'input>> {
    node.children()
        .filter(move |child| child.has_tag_name((NS, name)))
}

fn triple<T: std::str::FromStr>(node: Node<'_, '_>) -> Option<[T; 3]> {
    let mut parts = node.text()?.split_whitespace();
    let values = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(values)
}

fn label(value: Option<&str>) -> String {
    let Some(value) = value.filter(|value| !value.trim().is_empty()) else {
        return "—".to_string();
    };
    let mut text = String::new();
    for ch in value.chars() {
        match ch {
            '\r' | '\n' | '\t' => text.push(' '),
            '&' | '<' | '>' | '|' | '\\' | '[' | ']' | '\x60' | '*' | '_' | '~' | '!' => {
                let _ = write!(text, "&#{};", ch as u32);
            }
            _ => text.push(ch),
        }
    }
    text
}

#[derive(Default)]
struct Preview {
    markdown: String,
    dataset: GisDataset,
    rendered: usize,
    visible: usize,
}

impl Preview {
    fn add_surface(
        &mut self,
        group: Node<'_, '_>,
        surface: Node<'_, '_>,
        definition: Node<'_, '_>,
        render: bool,
    ) -> Result<(), Error> {
        let mut points = HashMap::new();
        let mut invalid_points = 0;
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for point in children(definition, "Pnts").flat_map(|node| children(node, "P")) {
            let id = point
                .attribute("id")
                .and_then(|value| value.trim().parse::<i64>().ok());
            let xyz = triple::<f64>(point).filter(|xyz| xyz.iter().all(|value| value.is_finite()));
            let (Some(id), Some(xyz)) = (id, xyz) else {
                invalid_points += 1;
                continue;
            };
            if points.insert(id, xyz).is_some() {
                return Err(Error::new(format!(
                    "J-LandXML TIN has duplicate point ID {id}"
                )));
            }
            for axis in 0..3 {
                min[axis] = min[axis].min(xyz[axis]);
                max[axis] = max[axis].max(xyz[axis]);
            }
        }

        let mut visible = 0;
        let mut hidden = 0;
        let mut invalid_faces = 0;
        let mut feature = GisFeature::default();
        for face in children(definition, "Faces").flat_map(|node| children(node, "F")) {
            if face
                .attribute("i")
                .and_then(|value| value.trim().parse::<i64>().ok())
                == Some(1)
            {
                hidden += 1;
                continue;
            }
            let triangle = triple::<i64>(face).and_then(|[a, b, c]| {
                // J-LandXML X is northing and Y is easting. SVG uses easting horizontally.
                let xy = |id| points.get(&id).map(|&[x, y, _]| (y, x));
                let [(ax, ay), (bx, by), (cx, cy)] = [xy(a)?, xy(b)?, xy(c)?];
                let area = (bx - ax) * (cy - ay) - (by - ay) * (cx - ax);
                (area.is_finite() && area != 0.0).then_some([(ax, ay), (bx, by), (cx, cy)])
            });
            let Some(triangle) = triangle else {
                invalid_faces += 1;
                continue;
            };
            visible += 1;
            if render && self.rendered < MAX_PREVIEW_FACES {
                feature
                    .geometries
                    .push(GisGeometry::Polygon(vec![triangle.to_vec()]));
                self.rendered += 1;
            }
        }
        if !feature.geometries.is_empty() {
            self.dataset.features.push(feature);
        }
        self.visible += visible;

        let range = |axis: usize| {
            if points.is_empty() {
                "—".to_string()
            } else {
                format!("{} ～ {}", min[axis], max[axis])
            }
        };
        let _ = writeln!(
            self.markdown,
            "| {} | {} | {} | {visible} | {hidden} | {invalid_points} | {invalid_faces} | {} | {} | {} |",
            label(group.attribute("name")),
            label(surface.attribute("name")),
            points.len(),
            range(0),
            range(1),
            range(2),
        );
        Ok(())
    }
}

fn read(data: &[u8], render: bool) -> Result<Preview, Error> {
    let text = std::str::from_utf8(data).map_err(|_| Error::new("J-LandXML requires UTF-8"))?;
    let xml = roxmltree::Document::parse(text)
        .map_err(|err| Error::new(format!("Invalid J-LandXML: {err}")))?;
    let root = xml.root_element();
    if !root.has_tag_name((NS, "LandXML")) {
        return Err(Error::new("Expected a LandXML 1.2 document"));
    }

    let mut preview = Preview::default();
    let markdown = &mut preview.markdown;
    markdown.push_str("# J-LandXML プレビュー\n\n");
    let units = children(root, "Units").next();
    let linear_unit = units.and_then(|units| {
        units.children().find_map(|child| {
            (child.has_tag_name((NS, "Metric")) || child.has_tag_name((NS, "Imperial")))
                .then(|| child.attribute("linearUnit"))
                .flatten()
        })
    });
    let crs = children(root, "CoordinateSystem").next();
    let crs_attr = |name| label(crs.and_then(|node| node.attribute(name)));
    let _ = writeln!(markdown, "- 長さの単位：{}", label(linear_unit));
    let _ = writeln!(markdown, "- 座標系：{}", crs_attr("name"));
    let _ = writeln!(
        markdown,
        "- 平面座標系：{}",
        crs_attr("horizontalCoordinateSystemName")
    );
    let _ = writeln!(markdown, "- 水平測地基準：{}", crs_attr("horizontalDatum"));
    let _ = writeln!(markdown, "- 標高基準：{}", crs_attr("verticalDatum"));

    let surfaces = children(root, "Surfaces").flat_map(|group| {
        children(group, "Surface").flat_map(move |surface| {
            children(surface, "Definition")
                .filter(|definition| definition.attribute("surfType") == Some("TIN"))
                .map(move |definition| (group, surface, definition))
        })
    });
    let mut surfaces = surfaces.peekable();
    if surfaces.peek().is_none() {
        markdown.push_str("\n地形の三角網（TIN）はありません。\n");
    } else {
        markdown.push_str(
            concat!(
                "\n| グループ | 地形面 | 有効な点 | 表示対象の面 | 非表示の面 | 不正な点 | 不正な面 | X（北） | Y（東） | 標高 |\n",
                "| --- | --- | ---: | ---: | ---: | ---: | ---: | --- | --- | --- |\n",
            ),
        );
        for (group, surface, definition) in surfaces {
            preview.add_surface(group, surface, definition, render)?;
        }
        preview
            .markdown
            .push_str("\n座標と標高の範囲は各地形面に含まれる全ての有効点から集計しています。\n");
        if preview.visible > MAX_PREVIEW_FACES {
            let _ = writeln!(
                preview.markdown,
                "\n平面図は表示対象 {} 面のうち先頭の {MAX_PREVIEW_FACES} 面を描画します。",
                preview.visible,
            );
        }
    }
    alignment::append(root, &mut preview.markdown, &mut preview.dataset, render);
    Ok(preview)
}

fn render_svg(dataset: &GisDataset) -> Result<Option<String>, Error> {
    if dataset.features.is_empty() {
        return Ok(None);
    }
    dataset_to_svg_with_line_stroke(dataset, Some("#b45309")).map(Some)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    read(data, false).map(|preview| preview.markdown)
}

pub fn to_svg(data: &[u8]) -> Result<Option<String>, Error> {
    render_svg(&read(data, true)?.dataset)
}

pub(crate) fn preview(data: &[u8]) -> Result<(String, Option<String>), Error> {
    let preview = read(data, true)?;
    let svg = render_svg(&preview.dataset)?;
    Ok((preview.markdown, svg))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIN: &[u8] = br#"<?xml version="1.0"?>
<l:LandXML xmlns:l="http://www.landxml.org/schema/LandXML-1.2" version="1.2">
  <l:Units><l:Metric linearUnit="meter"/></l:Units>
  <l:CoordinateSystem name="sample" horizontalDatum="JGD2011" verticalDatum="T.P" horizontalCoordinateSystemName="9(X,Y)"/>
  <l:Surfaces name="ground|1">
    <l:Surface name="finished"><l:Definition surfType="TIN">
      <l:Pnts>
        <l:P id="40">100 200 -2</l:P><l:P id="70">130 201 0.5</l:P>
        <l:P id="10">102 240 4</l:P><l:P id="22">100 250 11</l:P>
        <l:P id="90">0 0 NaN</l:P>
      </l:Pnts>
      <l:Faces>
        <l:F>40 10 70</l:F><l:F i="1">40 70 22</l:F>
        <l:F>40 999 70</l:F><l:F>40 70 70</l:F>
      </l:Faces>
    </l:Definition></l:Surface>
  </l:Surfaces>
</l:LandXML>"#;

    #[test]
    fn landxml_opens_and_exports_tin_with_source_axes_and_face_references() {
        assert!(is_landxml(TIN));
        let opened = crate::save::open(TIN.to_vec()).unwrap();
        assert_eq!(crate::Kind::of(&opened.presentation), crate::Kind::Document);

        let result = crate::extract::extract_to_markdown(Some("xml"), TIN).unwrap();
        assert_eq!(result.format, "landxml");
        assert!(result.markdown.contains("平面座標系：9(X,Y)"));
        assert!(result.markdown.contains("長さの単位：meter"));
        assert!(result.markdown.contains("標高基準：T.P"));
        assert!(result.markdown.contains("| 標高 |\n| --- |"));
        assert!(result.markdown.contains(
            "| ground&#124;1 | finished | 4 | 1 | 1 | 1 | 2 | 100 ～ 130 | 200 ～ 250 | -2 ～ 11 |"
        ));

        let svg = crate::extract::export_svg(Some("xml"), TIN)
            .unwrap()
            .unwrap();
        assert_eq!(svg.matches("<path ").count(), 1);
        assert!(svg.contains(
            "M 200.000000 -100.000000 L 240.000000 -102.000000 L 201.000000 -130.000000 Z"
        ));
    }

    #[test]
    fn landxml_without_tin_keeps_the_summary_and_skips_svg() {
        let xml = br#"<LandXML xmlns="http://www.landxml.org/schema/LandXML-1.2"><Alignments/></LandXML>"#;
        let (markdown, svg) = preview(xml).unwrap();
        assert!(markdown.contains("地形の三角網（TIN）はありません。"));
        assert!(svg.is_none());
        assert!(!is_landxml(b"<LandXML xmlns='urn:example'/>"));
        assert!(!is_landxml(
            b"<doc><LandXML xmlns='http://www.landxml.org/schema/LandXML-1.2'/></doc>"
        ));
    }

    #[test]
    fn landxml_alignment_only_opens_and_exports_straights_and_stationing() {
        let xml = br#"<LandXML xmlns="http://www.landxml.org/schema/LandXML-1.2">
          <Alignments name="road"><Alignment name="design" staStart="100" length="18">
            <CoordGeom>
              <Line length="3"><Start name="BP">10 20</Start><End name="A">13 20 1</End></Line>
              <Spiral length="10"><Start>13 20</Start><End>23 20</End></Spiral>
              <Line><Start name="B">23 20</Start><End name="EP">26 24 -2</End></Line>
            </CoordGeom>
            <StaEquation staInternal="105" staBack="105" staAhead="85"/>
            <Feature name="Interval">
              <Property label="main" value="20"/><Property label="sub" value="5"/>
            </Feature>
          </Alignment></Alignments>
        </LandXML>"#;

        let opened = crate::save::open(xml.to_vec()).unwrap();
        assert_eq!(crate::Kind::of(&opened.presentation), crate::Kind::Document);
        let summary = crate::extract::extract_to_markdown(Some("xml"), xml).unwrap();
        assert_eq!(summary.format, "landxml");
        assert!(summary.markdown.contains("開始距離標：100"));
        assert!(
            summary
                .markdown
                .contains("終了距離標（ブレーキ適用前）：118")
        );
        assert!(summary.markdown.contains("主測点間隔：20"));
        assert!(summary.markdown.contains("副測点間隔（記載値）：5"));
        assert!(summary.markdown.contains("| 105 | 105 | 85 |"));
        assert!(summary.markdown.contains("Spiral（1 件）"));
        assert!(
            summary
                .markdown
                .contains("| BP (10, 20, —) | A (13, 20, 1) | 100 | 103 |")
        );
        assert!(
            summary
                .markdown
                .contains("| B (23, 20, —) | EP (26, 24, -2) | 113 | 118 |")
        );

        let svg = crate::extract::export_svg(Some("xml"), xml)
            .unwrap()
            .unwrap();
        assert_eq!(svg.matches("<polyline ").count(), 2);
        assert!(svg.contains(
            "points=\"20.000000,-10.000000 20.000000,-13.000000\" fill=\"none\" stroke=\"#b45309\""
        ));
        assert!(svg.contains("points=\"20.000000,-23.000000 24.000000,-26.000000\""));
    }

    #[test]
    fn landxml_preserves_straight_geometry_when_stationing_is_unknown() {
        let xml = br#"<LandXML xmlns="http://www.landxml.org/schema/LandXML-1.2">
          <Alignments><Alignment name="south #" staStart="20" length="12">
            <CoordGeom>
              <Line length="0"><Start>10 20</Start><End>10 24</End></Line>
              <Spiral><Start>10 24</Start><End>14 25</End></Spiral>
              <Line length="5"><Start>14 25</Start><End>19 25</End></Line>
            </CoordGeom>
          </Alignment></Alignments>
        </LandXML>"#;
        let (summary, svg) = preview(xml).unwrap();
        assert!(summary.contains("### 中心線形 south &#35;"));
        assert!(summary.contains("| — (10, 20, —) | — (10, 24, —) | 20 | 24 |"));
        assert!(summary.contains("| — (14, 25, —) | — (19, 25, —) | — | — |"));
        assert!(summary.contains("端点間の平面距離で距離標を計算"));
        assert_eq!(svg.unwrap().matches("<polyline ").count(), 2);
    }

    #[test]
    fn landxml_draws_the_directed_major_arc_and_keeps_its_declared_length() {
        let xml = br#"<LandXML xmlns="http://www.landxml.org/schema/LandXML-1.2">
          <Alignments><Alignment name="road" staStart="100" length="47.1238898">
            <CoordGeom><Curve rot="cw" radius="10" length="47.1238898">
              <Start name="BP">0 10 4</Start><Center>0 0</Center><End name="EP">10 0 5</End>
            </Curve></CoordGeom>
          </Alignment></Alignments>
        </LandXML>"#;
        assert!(crate::save::open(xml.to_vec()).is_ok());
        let summary = crate::extract::extract_to_markdown(Some("xml"), xml)
            .unwrap()
            .markdown;
        assert!(summary.contains("| BP (0, 10, 4) | EP (10, 0, 5) | 100 | 147.1238898 |"));
        assert!(summary.contains("円曲線 (時計回り、中心 X 0 / Y 0、半径 10、弧長 47.1238898)"));
        let svg = crate::extract::export_svg(Some("xml"), xml)
            .unwrap()
            .unwrap();
        let document = roxmltree::Document::parse(&svg).unwrap();
        let polyline = document
            .descendants()
            .find(|node| node.has_tag_name("polyline"))
            .unwrap();
        let points: Vec<(f64, f64)> = polyline
            .attribute("points")
            .unwrap()
            .split_whitespace()
            .map(|point| {
                let (x, y) = point.split_once(',').unwrap();
                (x.parse().unwrap(), y.parse().unwrap())
            })
            .collect();
        assert_eq!(points[0], (10.0, 0.0));
        assert_eq!(*points.last().unwrap(), (0.0, -10.0));
        assert!(points[1].1 > 0.0);
        assert!(points.iter().any(|&(x, _)| x < -9.9));
        assert!(points.windows(2).all(|pair| {
            let mid_x = (pair[0].0 + pair[1].0) / 2.0;
            let mid_y = (pair[0].1 + pair[1].1) / 2.0;
            (10.0 - mid_x.hypot(mid_y)).abs() < 0.005001
        }));
    }

    #[test]
    fn landxml_derives_missing_curve_dimensions_and_reports_invalid_arcs() {
        let xml = br#"<LandXML xmlns="http://www.landxml.org/schema/LandXML-1.2">
          <Alignments><Alignment name="road" staStart="0" length="14">
            <CoordGeom>
              <Curve rot="ccw"><Start>0 2</Start><Center>0 0</Center><End>2 0</End></Curve>
              <Curve rot="ccw" radius="1"><Start>2 0</Start><Center>0 0</Center><End>0 -2</End></Curve>
              <Curve rot="cw" radius="2" length="3.14159"><Start>2 0</Start><Center>0 0</Center><End>0 -2</End></Curve>
              <Line length="3"><Start>0 -2</Start><End>0 -5</End></Line>
            </CoordGeom>
          </Alignment></Alignments>
        </LandXML>"#;
        let (summary, svg) = preview(xml).unwrap();
        assert!(
            summary.contains("円曲線 (反時計回り、中心 X 0 / Y 0、半径 2、弧長 3.141592653589793)")
        );
        assert!(summary.contains("半径と中心・端点の座標が一致しません（1 件）"));
        assert!(summary.contains("弧長と端点・半径・回転方向が一致しません（1 件）"));
        assert!(summary.contains("| — (0, -2, —) | — (0, -5, —) | — | — | 直線 |"));
        assert_eq!(svg.unwrap().matches("<polyline ").count(), 2);
    }

    #[test]
    fn landxml_spiral_projects_cross_sections_and_checks_tangents() {
        // Reference from the clothoid cosine and sine power series for L=100, R=300.
        let xml = br#"<LandXML xmlns="http://www.landxml.org/schema/LandXML-1.2">
          <Alignments><Alignment name="transition" staStart="0" length="100">
            <CoordGeom><Spiral spiType="clothoid" rot="ccw" length="100" radiusStart="INF" radiusEnd="300">
              <Start>0 0</Start><PI>0 66.763927095</PI>
              <End>5.544542365629 99.722579217827</End>
              <Feature><Property label="A" value="173.205080757"/></Feature>
            </Spiral></CoordGeom>
            <CrossSects name="sample"><CrossSect name="middle" sta="50"/></CrossSects>
          </Alignment></Alignments>
        </LandXML>"#;
        let (summary, svg) = preview(xml).unwrap();
        assert!(summary.contains("クロソイド (反時計回り、曲線長 100)"));
        assert!(summary.contains("| sample | middle | 50 | 50 | 0.694358 | 49.991320 |"));
        assert_eq!(svg.unwrap().matches("<polyline ").count(), 1);

        let mirrored = std::str::from_utf8(xml)
            .unwrap()
            .replace("rot=\"ccw\"", "rot=\"cw\"")
            .replace("<End>5.544542365629", "<End>-5.544542365629");
        let (summary, _) = preview(mirrored.as_bytes()).unwrap();
        assert!(summary.contains("| sample | middle | 50 | 50 | -0.694358 | 49.991320 |"));

        let reversed = std::str::from_utf8(xml)
            .unwrap()
            .replace("rot=\"ccw\"", "rot=\"cw\"")
            .replace(
                "radiusStart=\"INF\" radiusEnd=\"300\"",
                "radiusStart=\"300\" radiusEnd=\"INF\"",
            )
            .replace(
                "<Start>0 0</Start>",
                "<Start>5.544542365629 99.722579217827</Start>",
            )
            .replace(
                "<End>5.544542365629 99.722579217827</End>",
                "<End>0 0</End>",
            );
        let (summary, _) = preview(reversed.as_bytes()).unwrap();
        assert!(summary.contains("| sample | middle | 50 | 50 | 0.694358 | 49.991320 |"));

        let bad_pi = mirrored.replace("<PI>0 66.763927095", "<PI>1 66.763927095");
        let (summary, svg) = preview(bad_pi.as_bytes()).unwrap();
        assert!(summary.contains("接線交点 PI が計算した始終点の接線上にありません"));
        assert!(svg.is_none());
    }

    #[test]
    fn landxml_matches_sections_in_continuous_stations_across_a_station_equation() {
        let xml = br#"<LandXML xmlns="http://www.landxml.org/schema/LandXML-1.2">
          <Alignments><Alignment name="road" staStart="10" length="100">
            <CoordGeom><Line length="100"><Start>10 20</Start><End>110 20</End></Line></CoordGeom>
            <StaEquation staInternal="60" staBack="60" staAhead="20"/>
            <Profile>
              <ProfAlign name="design"><PVI>10 0</PVI><ParaCurve length="20">60 10</ParaCurve><PVI>110 0</PVI></ProfAlign>
              <ProfSurf name="ground"><PntList2D>10 1 110 5 110 5</PntList2D></ProfSurf>
            </Profile>
            <CrossSects name="survey">
              <CrossSect name="before" sta="40"/>
              <CrossSect name="break" sta="60">
                <CrossSectSurf name="ground"><PntList2D>-4 2 5 3</PntList2D></CrossSectSurf>
                <DesignCrossSectSurf name="road" side="left"><CrossSectPnt code="L1">-2 8</CrossSectPnt></DesignCrossSectSurf>
              </CrossSect>
              <CrossSect name="after" sta="80"/>
              <CrossSect name="rounded end" sta="110.0000004"/>
              <CrossSect name="outside" sta="110.01"/>
            </CrossSects>
          </Alignment></Alignments>
        </LandXML>"#;
        assert!(crate::save::open(xml.to_vec()).is_ok());
        let summary = crate::extract::extract_to_markdown(Some("xml"), xml)
            .unwrap()
            .markdown;
        assert!(summary.contains("| survey | before | 40 | 40 | 40.000000 | 20.000000 |"));
        assert!(summary.contains("| survey | after | 80 | 40 | 80.000000 | 20.000000 |"));
        assert!(summary.contains("| survey | break | 60 | 20 | 60.000000 | 20.000000 | 計画 design = 9.000000 / 現況 ground = 3.000000 |"));
        assert!(summary.contains("| survey | 60 | road | left | L1 (-2 / 8) |"));
        assert!(summary.contains("| survey | 60 | ground | — | (-4 / 2) (5 / 3) |"));
        assert!(summary.contains("| survey | rounded end | 110.0000004 |"));
        assert!(summary.contains(
            "| 110.000000 | 20.000000 | 計画 design = 0.000000 / 現況 ground = 5.000000 |"
        ));
        assert!(summary.contains("| survey | outside | 110.01 | 70.01 | — | — | — |"));
    }

    #[test]
    fn landxml_rejects_ambiguous_point_ids() {
        let xml = std::str::from_utf8(TIN)
            .unwrap()
            .replace("id=\"70\"", "id=\"040\"");
        let error = to_markdown(xml.as_bytes()).unwrap_err().to_string();
        assert!(error.contains("duplicate point ID 40"));
    }
}
