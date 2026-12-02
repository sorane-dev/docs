// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Plan-view preview of J-LandXML terrain triangulations.

use std::collections::HashMap;
use std::fmt::Write;

use quick_xml::{NsReader, events::Event, name::ResolveResult};
use roxmltree::Node;

use crate::Error;
use crate::gis::{GisDataset, GisFeature, GisGeometry, dataset_to_svg};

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
struct Terrain {
    markdown: String,
    dataset: GisDataset,
    rendered: usize,
    visible: usize,
}

impl Terrain {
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

fn read(data: &[u8], render: bool) -> Result<Terrain, Error> {
    let text = std::str::from_utf8(data).map_err(|_| Error::new("J-LandXML requires UTF-8"))?;
    let xml = roxmltree::Document::parse(text)
        .map_err(|err| Error::new(format!("Invalid J-LandXML: {err}")))?;
    let root = xml.root_element();
    if !root.has_tag_name((NS, "LandXML")) {
        return Err(Error::new("Expected a LandXML 1.2 document"));
    }

    let mut terrain = Terrain::default();
    let markdown = &mut terrain.markdown;
    markdown.push_str("# J-LandXML 地形プレビュー\n\n");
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
            terrain.add_surface(group, surface, definition, render)?;
        }
        terrain
            .markdown
            .push_str("\n座標と標高の範囲は各地形面に含まれる全ての有効点から集計しています。\n");
        if terrain.visible > MAX_PREVIEW_FACES {
            let _ = writeln!(
                terrain.markdown,
                "\n平面図は表示対象 {} 面のうち先頭の {MAX_PREVIEW_FACES} 面を描画します。",
                terrain.visible,
            );
        }
    }
    terrain
        .markdown
        .push_str("\n中心線形・縦断・横断は表示対象外です。\n");
    Ok(terrain)
}

fn render_svg(dataset: &GisDataset) -> Result<Option<String>, Error> {
    if dataset.features.is_empty() {
        return Ok(None);
    }
    dataset_to_svg(dataset).map(Some)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    read(data, false).map(|terrain| terrain.markdown)
}

pub fn to_svg(data: &[u8]) -> Result<Option<String>, Error> {
    render_svg(&read(data, true)?.dataset)
}

pub(crate) fn preview(data: &[u8]) -> Result<(String, Option<String>), Error> {
    let terrain = read(data, true)?;
    let svg = render_svg(&terrain.dataset)?;
    Ok((terrain.markdown, svg))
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
    fn landxml_rejects_ambiguous_point_ids() {
        let xml = std::str::from_utf8(TIN)
            .unwrap()
            .replace("id=\"70\"", "id=\"040\"");
        let error = to_markdown(xml.as_bytes()).unwrap_err().to_string();
        assert!(error.contains("duplicate point ID 40"));
    }
}
