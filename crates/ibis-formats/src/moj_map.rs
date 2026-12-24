// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for Japanese Ministry of Justice (法務省) Registry Map XML
//! (`登記所備付地図データ 地図XMLフォーマット`) and its ZIP distribution.

use crate::format_util::{looks_like_xml, xml_sniff_head};
use crate::zip::Archive;
use crate::{Error, Opened};

const MAX_XML_BYTES: usize = 96 * 1024 * 1024;

/// Returns `true` if `data` is a Ministry of Justice Registry Map XML (`地図XML`).
pub fn is_moj_map_xml(data: &[u8]) -> bool {
    if data.is_empty() || data.len() > MAX_XML_BYTES {
        return false;
    }
    sorane_gov_xml::formats::moj_map::is_moj_map_xml(data)
        || (looks_like_xml(data) && {
            let text = xml_sniff_head(data, 8192);
            text.contains("<地図") && text.contains("<座標系>")
        })
}

/// Returns `true` if `data` is a ZIP archive containing a Registry Map XML.
pub fn is_moj_map_zip(data: &[u8]) -> bool {
    crate::format_util::zip_any_xml_entry(data, usize::MAX, 64, is_moj_map_xml)
}

pub fn is_moj_map(data: &[u8]) -> bool {
    is_moj_map_xml(data) || is_moj_map_zip(data)
}

fn inspect_moj(data: &[u8]) -> Result<sorane_gov_xml::GovDocument, Error> {
    let xml = first_xml_bytes(data)?;
    sorane_gov_xml::formats::moj_map::inspect(&xml).map_err(|e| Error::new(e.to_string()))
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
    inspect_moj(data)?
        .preview_svg
        .ok_or_else(|| Error::new("有効な筆ポリゴンがありません"))
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    Ok(inspect_moj(data)?.to_markdown())
}

pub(crate) fn preview(data: &[u8]) -> Result<(String, Option<String>), Error> {
    let doc = inspect_moj(data)?;
    let md = doc.to_markdown();
    Ok((md, doc.preview_svg))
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
        assert!(svg.contains("<polygon") && svg.contains("1番1"));
    }
}
