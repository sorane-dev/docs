// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for Japanese Ministry of Justice (法務省) Registry Map XML
//! (`登記所備付地図データ 地図XMLフォーマット`) and its ZIP distribution.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use roxmltree::{Document, Node};

use crate::format_util::{decode_text_auto, escape_md_cell};
use crate::gis::{GisDataset, GisFeature, GisGeometry, dataset_to_svg};
use crate::zip::Archive;
use crate::{Error, Opened};

const MAX_XML_BYTES: usize = 96 * 1024 * 1024;
const MAX_PARCELS: usize = 5_000;

fn looks_like_xml(data: &[u8]) -> bool {
    let head = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    head.iter()
        .copied()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| b == b'<')
}

/// Returns `true` if `data` is a Ministry of Justice Registry Map XML (`地図XML`).
pub fn is_moj_map_xml(data: &[u8]) -> bool {
    if data.is_empty() || data.len() > MAX_XML_BYTES || !looks_like_xml(data) {
        return false;
    }
    let text = decode_text_auto(&data[..data.len().min(8192)]);
    text.contains("www.moj.go.jp/MINJI/tizuxml")
        || (text.contains("<地図") && (text.contains("<座標系>") || text.contains("<空間属性>")))
}

/// Returns `true` if `data` is a ZIP archive containing a Registry Map XML.
pub fn is_moj_map_zip(data: &[u8]) -> bool {
    if !data.starts_with(b"PK\x03\x04") {
        return false;
    }
    let Ok(archive) = Archive::new(data) else {
        return false;
    };
    for name in archive.names().into_iter().take(64) {
        if name.to_ascii_lowercase().ends_with(".xml")
            && let Ok(Some(bytes)) = archive.read(&name)
            && is_moj_map_xml(&bytes)
        {
            return true;
        }
    }
    false
}

pub fn is_moj_map(data: &[u8]) -> bool {
    is_moj_map_xml(data) || is_moj_map_zip(data)
}

fn child_text<'a>(node: Node<'a, 'a>, local: &str) -> Option<&'a str> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == local)
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn desc_text<'a>(node: Node<'a, 'a>, local: &str) -> Option<&'a str> {
    node.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == local)
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn parse_moj_xml(data: &[u8]) -> Result<(String, String, GisDataset), Error> {
    let text = decode_text_auto(data);
    let doc = Document::parse(text.trim_start_matches('\u{FEFF}'))
        .map_err(|e| Error::new(format!("Invalid 法務省 地図XML: {e}")))?;
    let root = doc.root_element();

    let map_name = child_text(root, "地図名").unwrap_or("登記所備付地図");
    let municipality = child_text(root, "市区町村名").unwrap_or("-");
    let crs = child_text(root, "座標系").unwrap_or("-");

    // 1. Collect GM_Point id -> (east/Y, north/X)
    let mut points: HashMap<String, (f64, f64)> = HashMap::new();
    for pt in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "GM_Point")
    {
        let Some(id) = pt.attribute("id") else {
            continue;
        };
        let x = desc_text(pt, "X").and_then(|s| s.parse::<f64>().ok());
        let y = desc_text(pt, "Y").and_then(|s| s.parse::<f64>().ok());
        if let (Some(x), Some(y)) = (x, y) {
            // Plane rectangular CRS: X is North, Y is East -> plot (Y, X)
            points.insert(id.to_string(), (y, x));
        }
    }

    // 2. Collect GM_Curve id -> Vec<(f64, f64)>
    let mut curves: HashMap<String, Vec<(f64, f64)>> = HashMap::new();
    for cv in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "GM_Curve")
    {
        let Some(id) = cv.attribute("id") else {
            continue;
        };
        let mut pts = Vec::new();
        for pos in cv.descendants().filter(|n| n.is_element()) {
            match pos.tag_name().name() {
                "GM_Position.indirect" => {
                    if let Some(ref_node) = pos
                        .descendants()
                        .find(|n| n.is_element() && n.tag_name().name() == "GM_PointRef.point")
                        && let Some(idref) = ref_node.attribute("idref")
                        && let Some(&xy) = points.get(idref)
                    {
                        pts.push(xy);
                    }
                }
                "DirectPosition" => {
                    let x = desc_text(pos, "X").and_then(|s| s.parse::<f64>().ok());
                    let y = desc_text(pos, "Y").and_then(|s| s.parse::<f64>().ok());
                    if let (Some(x), Some(y)) = (x, y) {
                        pts.push((y, x));
                    }
                }
                _ => {}
            }
        }
        if !pts.is_empty() {
            curves.insert(id.to_string(), pts);
        }
    }

    // 3. Collect GM_Surface id -> ring Vec<(f64, f64)>
    let mut surfaces: HashMap<String, Vec<(f64, f64)>> = HashMap::new();
    for sf in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "GM_Surface")
    {
        let Some(id) = sf.attribute("id") else {
            continue;
        };
        let mut ring = Vec::new();
        for gen_node in sf
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "GM_CompositeCurve.generator")
        {
            if let Some(idref) = gen_node.attribute("idref")
                && let Some(cpts) = curves.get(idref)
            {
                ring.extend_from_slice(cpts);
            }
        }
        if !ring.is_empty() {
            surfaces.insert(id.to_string(), ring);
        }
    }

    // 4. Collect 筆 (parcels)
    let mut features = Vec::new();
    for parcel in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "筆")
        .take(MAX_PARCELS)
    {
        let oaza = child_text(parcel, "大字名").unwrap_or("");
        let chome = child_text(parcel, "丁目名").unwrap_or("");
        let chiban = child_text(parcel, "地番").unwrap_or("-");
        let mut props = BTreeMap::new();
        props.insert("大字".to_string(), format!("{oaza}{chome}"));
        props.insert("地番".to_string(), chiban.to_string());
        if let Some(kind) = child_text(parcel, "座標値種別") {
            props.insert("座標値種別".to_string(), kind.to_string());
        }

        let mut geometries = Vec::new();
        if let Some(shape) = parcel
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "形状")
            && let Some(idref) = shape.attribute("idref")
            && let Some(ring) = surfaces.get(idref)
        {
            geometries.push(GisGeometry::Polygon(vec![ring.clone()]));
        }
        features.push(GisFeature {
            geometries,
            properties: props,
        });
    }

    // Fallback: if no surfaces resolved, plot curves as lines
    if features.iter().all(|f| f.geometries.is_empty()) && !curves.is_empty() {
        for (id, pts) in curves.into_iter().take(MAX_PARCELS) {
            let mut props = BTreeMap::new();
            props.insert("曲線ID".to_string(), id);
            features.push(GisFeature {
                geometries: vec![GisGeometry::LineString(pts)],
                properties: props,
            });
        }
    }

    let dataset = GisDataset {
        format: format!("法務省 登記所備付地図 ({crs})"),
        features,
        property_keys: vec![
            "大字".to_string(),
            "地番".to_string(),
            "座標値種別".to_string(),
        ],
    };
    Ok((map_name.to_string(), municipality.to_string(), dataset))
}

fn first_xml_bytes(data: &[u8]) -> Result<Vec<u8>, Error> {
    if !data.starts_with(b"PK\x03\x04") {
        return Ok(data.to_vec());
    }
    let archive = Archive::new(data)?;
    let mut names = archive.names();
    names.sort();
    for name in names {
        if name.to_ascii_lowercase().ends_with(".xml")
            && let Ok(Some(bytes)) = archive.read(&name)
            && is_moj_map_xml(&bytes)
        {
            return Ok(bytes);
        }
    }
    Err(Error::new("No 法務省 地図XML found in ZIP"))
}

pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let xml = first_xml_bytes(data)?;
    let (_, _, ds) = parse_moj_xml(&xml)?;
    dataset_to_svg(&ds)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let xml = first_xml_bytes(data)?;
    let (map_name, municipality, ds) = parse_moj_xml(&xml)?;
    let mut md = format!("# {map_name} — {}\n\n", ds.format);
    let _ = writeln!(
        md,
        "| 項目 | 値 |\n| --- | --- |\n| 市区町村 | {} |\n| 筆・地物数 | {} 件 |",
        escape_md_cell(&municipality),
        ds.features.len()
    );
    if !ds.features.is_empty() {
        md.push_str("\n## 筆一覧 (先頭 100 件)\n\n| 大字 | 地番 | 座標値種別 |\n| --- | --- | --- |\n");
        for f in ds.features.iter().take(100) {
            let oaza = f.properties.get("大字").map(String::as_str).unwrap_or("-");
            let chiban = f.properties.get("地番").map(String::as_str).unwrap_or("-");
            let kind = f
                .properties
                .get("座標値種別")
                .map(String::as_str)
                .unwrap_or("-");
            let _ = writeln!(
                md,
                "| {} | {} | {} |",
                escape_md_cell(oaza),
                escape_md_cell(chiban),
                escape_md_cell(kind)
            );
        }
    }
    Ok(md)
}

pub(crate) fn preview(data: &[u8]) -> Result<(String, Option<String>), Error> {
    Ok((to_markdown(data)?, to_svg(data).ok()))
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let (md, svg) = preview(data)?;
    crate::save::open_format_preview(md, svg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_moj_registry_map_xml_and_renders_svg() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<地図 xmlns="http://www.moj.go.jp/MINJI/tizuxml" xmlns:zmn="http://www.moj.go.jp/MINJI/tizuxml/zmn">
  <地図名>サンプル地区地図</地図名>
  <市区町村名>東京都千代田区</市区町村名>
  <座標系>公共座標9系</座標系>
  <空間属性>
    <zmn:GM_Point id="P1"><zmn:GM_Point.position><zmn:DirectPosition><zmn:X>0.0</zmn:X><zmn:Y>0.0</zmn:Y></zmn:DirectPosition></zmn:GM_Point.position></zmn:GM_Point>
    <zmn:GM_Point id="P2"><zmn:GM_Point.position><zmn:DirectPosition><zmn:X>0.0</zmn:X><zmn:Y>10.0</zmn:Y></zmn:DirectPosition></zmn:GM_Point.position></zmn:GM_Point>
    <zmn:GM_Point id="P3"><zmn:GM_Point.position><zmn:DirectPosition><zmn:X>10.0</zmn:X><zmn:Y>10.0</zmn:Y></zmn:DirectPosition></zmn:GM_Point.position></zmn:GM_Point>
    <zmn:GM_Curve id="C1">
      <zmn:GM_Curve.segment><zmn:GM_LineString><zmn:GM_LineString.controlPoint>
        <zmn:GM_PointArray.column><zmn:GM_Position.indirect><zmn:GM_PointRef.point idref="P1"/></zmn:GM_Position.indirect></zmn:GM_PointArray.column>
        <zmn:GM_PointArray.column><zmn:GM_Position.indirect><zmn:GM_PointRef.point idref="P2"/></zmn:GM_Position.indirect></zmn:GM_PointArray.column>
        <zmn:GM_PointArray.column><zmn:GM_Position.indirect><zmn:GM_PointRef.point idref="P3"/></zmn:GM_Position.indirect></zmn:GM_PointArray.column>
      </zmn:GM_LineString.controlPoint></zmn:GM_LineString></zmn:GM_Curve.segment>
    </zmn:GM_Curve>
    <zmn:GM_Surface id="S1"><zmn:GM_Surface.patch><zmn:GM_Polygon><zmn:GM_Polygon.boundary><zmn:GM_SurfaceBoundary><zmn:GM_SurfaceBoundary.exterior><zmn:GM_Ring><zmn:GM_CompositeCurve.generator idref="C1"/></zmn:GM_Ring></zmn:GM_SurfaceBoundary.exterior></zmn:GM_SurfaceBoundary></zmn:GM_Polygon.boundary></zmn:GM_Polygon></zmn:GM_Surface.patch></zmn:GM_Surface>
  </空間属性>
  <主題属性>
    <筆 id="F1">
      <大字名>霞が関</大字名>
      <丁目名>一丁目</丁目名>
      <地番>1番1</地番>
      <座標値種別>図上測定</座標値種別>
      <形状 idref="S1"/>
    </筆>
  </主題属性>
</地図>"#
        .as_bytes();
        assert!(is_moj_map(xml));
        let md = to_markdown(xml).unwrap();
        assert!(md.contains("東京都千代田区"));
        assert!(md.contains("公共座標9系"));
        assert!(md.contains("1番1"));
        let svg = to_svg(xml).unwrap();
        assert!(svg.contains("<path"));
    }
}
