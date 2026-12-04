//! CityGML / PLATEAU (`.gml`) 3D 都市モデルの解析・カテゴリ色分け SVG 出力・Markdown サマリ出力。

pub mod plateau;

use std::collections::BTreeMap;

use roxmltree::{Document, Node};

use crate::Error;

#[derive(Debug, Clone)]
pub struct CityFeatureSummary {
    pub kind: String,
    pub id: String,
    pub name: Option<String>,
    pub height: Option<f64>,
    pub storeys: Option<String>,
    pub usage: Option<String>,
    pub structure_type: Option<String>,
    pub year_of_construction: Option<String>,
    pub roof_area: Option<f64>,
    pub flood_rank: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FootprintPoly {
    pub points: Vec<(f64, f64)>,
    pub kind: String,
    pub height: Option<f64>,
    pub label: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CityGmlReport {
    pub is_plateau: bool,
    pub model_name: Option<String>,
    pub srs_name: Option<String>,
    pub lower_corner: Option<String>,
    pub upper_corner: Option<String>,
    pub feature_counts: BTreeMap<String, usize>,
    pub features: Vec<CityFeatureSummary>,
    pub footprints: Vec<FootprintPoly>,
}

/// バイト列が CityGML / PLATEAU GML かどうかを判定する。
pub fn is_citygml(data: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&data[..data.len().min(4096)]);
    if !head.contains('<') {
        return false;
    }
    head.contains("opengis.net/citygml/")
        || head.contains("<CityModel")
        || head.contains("<core:CityModel")
        || (head.contains("opengis.net/gml")
            && (head.contains("bldg:Building")
                || head.contains("tran:Road")
                || head.contains("luse:LandUse")
                || head.contains("cityObjectMember")))
}

fn find_descendant_text(node: Node<'_, '_>, local_name: &str) -> Option<String> {
    node.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == local_name)
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn usage_label(code: &str) -> String {
    let label = match code.trim() {
        "401" => Some("業務施設"),
        "402" => Some("商業施設"),
        "403" => Some("宿泊施設"),
        "404" => Some("商業系複合施設"),
        "411" => Some("住宅"),
        "412" => Some("共同住宅"),
        "413" => Some("店舗等併用住宅"),
        "414" => Some("店舗等併用共同住宅"),
        "415" => Some("作業所併用住宅"),
        "421" => Some("官公庁施設"),
        "422" => Some("文教厚生施設"),
        "431" => Some("供給処理施設"),
        "441" => Some("工場"),
        "451" => Some("農林水産施設"),
        "461" => Some("不明"),
        _ => None,
    };
    match label {
        Some(l) => format!("{code} ({l})"),
        None => code.to_string(),
    }
}

fn parse_pos_list(text: &str) -> Vec<(f64, f64)> {
    let nums: Vec<f64> = text
        .split_whitespace()
        .filter_map(|t| t.parse::<f64>().ok())
        .collect();
    if nums.len() < 6 {
        return Vec::new();
    }
    // CityGML posList は通常 3D (lat lon elev または x y z)
    let stride = if nums.len() % 3 == 0 { 3 } else { 2 };
    let mut pts = Vec::with_capacity(nums.len() / stride);
    for chunk in nums.chunks_exact(stride) {
        // CityGML / JGD2011 の地理座標 (lat, lon) は (y=lat, x=lon) の順が多いため、
        // 日本付近 (20..46, 122..154) なら (lon, lat) に正規化する
        let (a, b) = (chunk[0], chunk[1]);
        if (20.0..=46.0).contains(&a) && (122.0..=154.0).contains(&b) {
            pts.push((b, a));
        } else {
            pts.push((a, b));
        }
    }
    pts
}

/// CityGML / PLATEAU GML を解析する。
pub fn inspect_citygml(data: &[u8]) -> Result<CityGmlReport, Error> {
    inspect_with_selection(data, 100, None, true)
}

fn inspect_with_selection(
    data: &[u8],
    limit: usize,
    selected_id: Option<&str>,
    include_footprints: bool,
) -> Result<CityGmlReport, Error> {
    let text = std::str::from_utf8(data)
        .map_err(|_| Error::new("CityGML ファイルが有効な UTF-8 ではありません"))?
        .trim_start_matches('\u{FEFF}');
    let doc = Document::parse(text).map_err(|e| Error::xml("CityGML", e))?;
    let root = doc.root_element();

    let header = String::from_utf8_lossy(&text.as_bytes()[..text.len().min(8192)]);
    let is_plateau = header.contains("chisou") || header.contains("uro") || header.contains("plateau");

    let model_name = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "name")
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let env = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "Envelope");
    let srs_name = env.and_then(|e| e.attribute("srsName")).map(str::to_string);
    let lower_corner = env.and_then(|e| find_descendant_text(e, "lowerCorner"));
    let upper_corner = env.and_then(|e| find_descendant_text(e, "upperCorner"));

    let mut feature_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut features = Vec::new();
    let mut footprints = Vec::new();

    for member in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "cityObjectMember")
    {
        for feat in member.children().filter(|n| n.is_element()) {
            let kind = feat.tag_name().name().to_string();
            *feature_counts.entry(kind.clone()).or_insert(0) += 1;

            let name = find_descendant_text(feat, "name");
            let height = find_descendant_text(feat, "measuredHeight")
                .and_then(|s| s.parse::<f64>().ok());

            let id = feat.attribute(("http://www.opengis.net/gml", "id"))
                .or_else(|| feat.attribute(("http://www.opengis.net/gml/3.2", "id")))
                .or_else(|| feat.attribute("id"))
                .unwrap_or("");
            if features.len() < limit && selected_id.is_none_or(|expected| id == expected) {
                let storeys = find_descendant_text(feat, "storeysAboveGround");
                let usage = find_descendant_text(feat, "usage");
                let structure_type = find_descendant_text(feat, "buildingStructureType");
                let year_of_construction = find_descendant_text(feat, "yearOfConstruction");
                let roof_area = find_descendant_text(feat, "buildingRoofEdgeArea")
                    .and_then(|s| s.parse::<f64>().ok());
                let flood_rank = find_descendant_text(feat, "rank")
                    .or_else(|| find_descendant_text(feat, "description"));

                features.push(CityFeatureSummary {
                    kind: kind.clone(),
                    id: id.to_owned(),
                    name: name.clone(),
                    height,
                    storeys,
                    usage,
                    structure_type,
                    year_of_construction,
                    roof_area,
                    flood_rank,
                });
            }

            if include_footprints && footprints.len() < 2000 {
                if let Some(pos_node) = feat
                    .descendants()
                    .find(|n| n.is_element() && n.tag_name().name() == "posList")
                {
                    if let Some(txt) = pos_node.text() {
                        let pts = parse_pos_list(txt);
                        if pts.len() >= 3 {
                            footprints.push(FootprintPoly {
                                points: pts,
                                kind,
                                height,
                                label: name,
                            });
                        }
                    }
                }
            }
        }
    }

    Ok(CityGmlReport {
        is_plateau,
        model_name,
        srs_name,
        lower_corner,
        upper_corner,
        feature_counts,
        features,
        footprints,
    })
}

fn feature_style(kind: &str, height: Option<f64>) -> (&'static str, &'static str) {
    match kind {
        "Road" | "TrafficArea" | "AuxiliaryTrafficArea" => ("#e2e8f0", "#94a3b8"),
        "LandUse" => ("#dcfce7", "#4ade80"),
        "WaterBody" | "FloodingRisk" | "RiverFloodingRisk" => ("#bae6fd", "#0284c7"),
        "Bridge" => ("#fde68a", "#d97706"),
        "SolitaryVegetationObject" | "PlantCover" => ("#bbf7d0", "#16a34a"),
        "Building" | "BuildingPart" => match height {
            Some(h) if h >= 60.0 => ("#1d4ed8", "#1e3a8a"),
            Some(h) if h >= 30.0 => ("#3b82f6", "#1d4ed8"),
            Some(h) if h >= 10.0 => ("#93c5fd", "#2563eb"),
            _ => ("#cbd5e1", "#475569"),
        },
        _ => ("#e2e8f0", "#64748b"),
    }
}

use crate::format_util::escape_xml;

/// CityGML の 2D フットプリントを高さ・地物種別で色分けしたベクター SVG として出力する。
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let report = inspect_citygml(data)?;
    if report.footprints.is_empty() {
        return Ok(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string(),
        );
    }

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for poly in &report.footprints {
        for &(x, y) in &poly.points {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    let dx = (max_x - min_x).max(1e-9);
    let dy = (max_y - min_y).max(1e-9);
    let scale = 880.0 / dx.max(dy);
    let header_h = 44.0;
    let footer_h = 48.0;
    let pad = 24.0;
    let map_w = (dx * scale).max(460.0);
    let map_h = (dy * scale).max(260.0);
    let max_building_h = report
        .footprints
        .iter()
        .filter_map(|p| p.height)
        .fold(0.0_f64, f64::max);
    let has_3d = max_building_h > 0.0;
    let iso_panel_h = if has_3d { 280.0 } else { 0.0 };
    let vw = map_w + pad * 2.0;
    let vh = map_h + header_h + iso_panel_h + footer_h + pad;

    let title = report
        .model_name
        .as_deref()
        .unwrap_or("CityGML / PLATEAU 2D Footprint");
    let badge = if report.is_plateau { "PLATEAU" } else { "CityGML" };

    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {vw:.2} {vh:.2}\" width=\"{vw:.0}\" height=\"{vh:.0}\">\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#f8fafc\"/>\n\
         <rect x=\"0\" y=\"0\" width=\"{vw:.2}\" height=\"36\" fill=\"#0f172a\"/>\n\
         <text x=\"14\" y=\"23\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\" fill=\"#f8fafc\">[{badge}] {} ({} 地物)</text>\n",
        escape_xml(title),
        report.footprints.len()
    );

    // 建物以外の地物を先に描画し、建物を上に重ねる
    for pass in 0..2 {
        for poly in &report.footprints {
            let is_bldg = poly.kind == "Building" || poly.kind == "BuildingPart";
            if (pass == 0 && is_bldg) || (pass == 1 && !is_bldg) {
                continue;
            }
            let (fill, stroke) = feature_style(&poly.kind, poly.height);
            let pts: Vec<String> = poly
                .points
                .iter()
                .map(|&(x, y)| {
                    let sx = (x - min_x) * scale + pad;
                    let sy = (max_y - y) * scale + header_h;
                    format!("{sx:.2},{sy:.2}")
                })
                .collect();
            out.push_str(&format!(
                "<polygon points=\"{}\" fill=\"{fill}\" fill-opacity=\"0.82\" stroke=\"{stroke}\" stroke-width=\"1\"/>\n",
                pts.join(" ")
            ));

            if let Some(label) = &poly.label {
                if !label.is_empty() && poly.points.len() >= 3 {
                    let cx: f64 = poly.points.iter().map(|p| p.0).sum::<f64>() / poly.points.len() as f64;
                    let cy: f64 = poly.points.iter().map(|p| p.1).sum::<f64>() / poly.points.len() as f64;
                    let sx = (cx - min_x) * scale + pad;
                    let sy = (max_y - cy) * scale + header_h;
                    out.push_str(&format!(
                        "<text x=\"{sx:.1}\" y=\"{sy:.1}\" font-family=\"sans-serif\" font-size=\"10\" text-anchor=\"middle\" fill=\"#0f172a\">{}</text>\n",
                        escape_xml(label)
                    ));
                }
            }
        }
    }

    if has_3d {
        let iso_y0 = header_h + map_h + 14.0;
        let iso_w = vw - pad * 2.0;
        let iso_h_box = iso_panel_h - 20.0;
        out.push_str(&format!(
            "<rect x=\"{pad:.1}\" y=\"{iso_y0:.1}\" width=\"{iso_w:.1}\" height=\"{iso_h_box:.1}\" rx=\"6\" fill=\"#ffffff\" stroke=\"#cbd5e1\" stroke-width=\"1\"/>\n\
             <text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\" fill=\"#1e293b\">高さ押し出し 擬似 3D 都市モデル (最大高さ {max_building_h:.1}m)</text>\n",
            pad + 12.0,
            iso_y0 + 18.0
        ));

        let iso_base_y = iso_y0 + 78.0;
        let iso_draw_h = iso_h_box - 92.0;
        let iso_sx = (iso_w - 80.0) / dx;
        let iso_sy = (iso_draw_h * 0.65) / dy;
        let iso_scale = iso_sx.min(iso_sy);

        // Sort back-to-front by centroid Y (north to south) for clean painter's order
        let mut sorted: Vec<&FootprintPoly> = report.footprints.iter().collect();
        sorted.sort_by(|a, b| {
            let ay = a.points.iter().map(|p| p.1).sum::<f64>() / a.points.len().max(1) as f64;
            let by = b.points.iter().map(|p| p.1).sum::<f64>() / b.points.len().max(1) as f64;
            by.partial_cmp(&ay).unwrap_or(std::cmp::Ordering::Equal)
        });

        for poly in sorted.into_iter().take(600) {
            let (fill, stroke) = feature_style(&poly.kind, poly.height);
            let base_pts: Vec<(f64, f64)> = poly
                .points
                .iter()
                .map(|&(x, y)| {
                    let nx = (x - min_x) * iso_scale;
                    let ny = (max_y - y) * iso_scale;
                    // Subtle isometric shear
                    let sx = pad + 40.0 + nx + ny * 0.35;
                    let sy = iso_base_y + ny * 0.65;
                    (sx, sy)
                })
                .collect();

            let extrude = poly
                .height
                .map(|h| (h / max_building_h) * 68.0)
                .unwrap_or(0.0);

            if extrude > 1.0 && base_pts.len() >= 3 {
                // Side walls
                for i in 0..base_pts.len() {
                    let (x1, y1) = base_pts[i];
                    let (x2, y2) = base_pts[(i + 1) % base_pts.len()];
                    out.push_str(&format!(
                        "<polygon points=\"{x1:.1},{y1:.1} {x2:.1},{y2:.1} {x2:.1},{:.1} {x1:.1},{:.1}\" fill=\"{fill}\" fill-opacity=\"0.6\" stroke=\"{stroke}\" stroke-width=\"0.7\"/>\n",
                        y2 - extrude,
                        y1 - extrude
                    ));
                }
                // Roof face
                let roof_pts: Vec<String> = base_pts
                    .iter()
                    .map(|&(x, y)| format!("{x:.1},{:.1}", y - extrude))
                    .collect();
                out.push_str(&format!(
                    "<polygon points=\"{}\" fill=\"{fill}\" fill-opacity=\"0.9\" stroke=\"{stroke}\" stroke-width=\"1\"/>\n",
                    roof_pts.join(" ")
                ));
            } else {
                let pts: Vec<String> = base_pts
                    .iter()
                    .map(|&(x, y)| format!("{x:.1},{y:.1}"))
                    .collect();
                out.push_str(&format!(
                    "<polygon points=\"{}\" fill=\"{fill}\" fill-opacity=\"0.7\" stroke=\"{stroke}\" stroke-width=\"0.8\"/>\n",
                    pts.join(" ")
                ));
            }
        }
    }

    // 凡例バー
    let ly = vh - 34.0;
    let legend_items = [
        ("#cbd5e1", "#475569", "低層(<10m)"),
        ("#93c5fd", "#2563eb", "中層(10-30m)"),
        ("#3b82f6", "#1d4ed8", "高層(30-60m)"),
        ("#1d4ed8", "#1e3a8a", "超高層(60m+)"),
        ("#e2e8f0", "#94a3b8", "道路"),
        ("#dcfce7", "#4ade80", "土地利用"),
        ("#bae6fd", "#0284c7", "水域/浸水"),
    ];
    out.push_str(&format!(
        "<rect x=\"12\" y=\"{:.1}\" width=\"{:.1}\" height=\"26\" rx=\"4\" fill=\"#ffffff\" stroke=\"#cbd5e1\" stroke-width=\"1\"/>\n",
        ly - 4.0,
        vw - 24.0
    ));
    let mut lx = 22.0;
    for (fill, stroke, label) in legend_items {
        if lx + 92.0 > vw - 16.0 {
            break;
        }
        out.push_str(&format!(
            "<rect x=\"{lx:.1}\" y=\"{:.1}\" width=\"12\" height=\"12\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"1\"/>\n\
             <text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"10\" fill=\"#334155\">{label}</text>\n",
            ly + 2.0,
            lx + 16.0,
            ly + 12.0
        ));
        lx += 94.0;
    }

    out.push_str("</svg>\n");
    Ok(out)
}

/// CityGML / PLATEAU GML の検査結果を Markdown で返す。
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let r = inspect_citygml(data)?;
    let title = if r.is_plateau {
        "CityGML / PLATEAU 3D 都市モデル"
    } else {
        "CityGML 3D 都市モデル"
    };
    let mut out = format!("# {title}\n\n");
    if let Some(name) = &r.model_name {
        out.push_str(&format!("- **モデル名**: {name}\n"));
    }
    if let Some(srs) = &r.srs_name {
        out.push_str(&format!("- **座標参照系 (`srsName`)**: `{srs}`\n"));
    }
    if let (Some(lo), Some(hi)) = (&r.lower_corner, &r.upper_corner) {
        out.push_str(&format!("- **空間範囲**: `{lo}` 〜 `{hi}`\n"));
    }
    out.push_str(&format!("- **抽出 2D フットプリント数**: {}\n", r.footprints.len()));

    if !r.feature_counts.is_empty() {
        out.push_str("\n## 地物種別集計\n\n| 地物型 | 件数 |\n|---|---:|\n");
        for (k, v) in &r.feature_counts {
            out.push_str(&format!("| `{k}` | {v} |\n"));
        }
    }

    if !r.features.is_empty() {
        out.push_str("\n## 地物一覧 (先頭最大 100 件)\n\n");
        out.push_str("| 種別 | ID | 名称 | 高さ (m) | 階数 | 用途 | 構造/建築年/リスク |\n|---|---|---|---:|---:|---|---|\n");
        for f in &r.features {
            let h = f.height.map(|v| format!("{v:.1}")).unwrap_or_default();
            let usage_str = f.usage.as_deref().map(usage_label).unwrap_or_default();
            let mut extra = Vec::new();
            if let Some(st) = &f.structure_type {
                extra.push(format!("構造:{st}"));
            }
            if let Some(yr) = &f.year_of_construction {
                extra.push(format!("築:{yr}"));
            }
            if let Some(ra) = f.roof_area {
                extra.push(format!("屋根:{ra:.1}㎡"));
            }
            if let Some(fr) = &f.flood_rank {
                extra.push(format!("災害:{fr}"));
            }
            out.push_str(&format!(
                "| `{}` | `{}` | {} | {} | {} | {} | {} |\n",
                f.kind,
                f.id,
                f.name.as_deref().unwrap_or(""),
                h,
                f.storeys.as_deref().unwrap_or(""),
                usage_str,
                extra.join(" / "),
            ));
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plateau_citygml_and_renders_svg_and_markdown() {
        let gml = r#"<?xml version="1.0" encoding="UTF-8"?>
<core:CityModel xmlns:core="http://www.opengis.net/citygml/2.0"
                xmlns:gml="http://www.opengis.net/gml"
                xmlns:bldg="http://www.opengis.net/citygml/building/2.0"
                xmlns:uro="https://www.geospatial.jp/iur/uro/3.0">
  <gml:name>東京都千代田区サンプル</gml:name>
  <gml:boundedBy>
    <gml:Envelope srsName="http://www.opengis.net/def/crs/EPSG/0/6697">
      <gml:lowerCorner>35.6800 139.7500 0.0</gml:lowerCorner>
      <gml:upperCorner>35.6900 139.7600 120.0</gml:upperCorner>
    </gml:Envelope>
  </gml:boundedBy>
  <core:cityObjectMember>
    <bldg:Building gml:id="bldg_001">
      <gml:name>庁舎本館</gml:name>
      <bldg:usage>401</bldg:usage>
      <bldg:measuredHeight uom="m">45.5</bldg:measuredHeight>
      <bldg:storeysAboveGround>10</bldg:storeysAboveGround>
      <uro:buildingDetailAttribute>
        <uro:BuildingDetailAttribute>
          <uro:buildingStructureType>SRC</uro:buildingStructureType>
          <uro:yearOfConstruction>1995</uro:yearOfConstruction>
        </uro:BuildingDetailAttribute>
      </uro:buildingDetailAttribute>
      <bldg:lod0FootPrint>
        <gml:Polygon><gml:exterior><gml:LinearRing>
          <gml:posList>35.6810 139.7510 0 35.6810 139.7520 0 35.6820 139.7520 0 35.6820 139.7510 0 35.6810 139.7510 0</gml:posList>
        </gml:LinearRing></gml:exterior></gml:Polygon>
      </bldg:lod0FootPrint>
    </bldg:Building>
  </core:cityObjectMember>
</core:CityModel>"#;

        assert!(is_citygml(gml.as_bytes()));
        let md = to_markdown(gml.as_bytes()).unwrap();
        assert!(md.contains("PLATEAU"));
        assert!(md.contains("庁舎本館"));
        assert!(md.contains("401 (業務施設)"));
        assert!(md.contains("構造:SRC"));
        assert!(md.contains("築:1995"));

        let svg = to_svg(gml.as_bytes()).unwrap();
        assert!(svg.contains("<polygon"));
        assert!(svg.contains("#3b82f6"));
        assert!(svg.contains("庁舎本館"));
        assert!(svg.contains("高層(30-60m)"));
        assert!(svg.contains("高さ押し出し 擬似 3D 都市モデル"));
    }
}
