// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for Japanese SIMA surveying coordinate & parcel exchange format (`.sim`).

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use crate::format_util::{decode_text_auto, escape_md_cell};
use crate::gis::{GisDataset, GisFeature, GisGeometry, dataset_to_svg};
use crate::{Error, Opened};

const MAX_POINTS: usize = 20_000;
const MAX_PARCELS: usize = 5_000;

/// Returns `true` if `data` looks like a Japanese SIMA surveying file.
pub fn is_sima(data: &[u8]) -> bool {
    if data.is_empty() || data.len() > 32 * 1024 * 1024 {
        return false;
    }
    let text = decode_text_auto(&data[..data.len().min(4096)]);
    let mut has_g00 = false;
    let mut has_a_or_z = false;
    for line in text.lines().take(50) {
        let t = line.trim();
        if t.starts_with("G00,") {
            has_g00 = true;
        } else if t.starts_with("A00,") || t.starts_with("A01,") || t.starts_with("Z00,") {
            has_a_or_z = true;
        }
    }
    has_g00 && has_a_or_z
}

struct SimaPoint {
    no: String,
    name: String,
    x: f64,
    y: f64,
    z: Option<f64>,
}

struct SimaParcel {
    no: String,
    name: String,
    point_nos: Vec<String>,
}

fn parse_sima(data: &[u8]) -> Result<(String, Vec<SimaPoint>, Vec<SimaParcel>), Error> {
    let text = decode_text_auto(data);
    let mut title = "SIMA 測量データ".to_string();
    let mut points = Vec::new();
    let mut parcels: Vec<SimaParcel> = Vec::new();
    let mut current_parcel: Option<SimaParcel> = None;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        match cols.first().copied().unwrap_or("") {
            "G00" => {
                if let Some(name) = cols.get(2).filter(|s| !s.is_empty()) {
                    title = (*name).to_string();
                }
            }
            "A01" if points.len() < MAX_POINTS => {
                if cols.len() >= 5
                    && let (Ok(x), Ok(y)) = (cols[3].parse::<f64>(), cols[4].parse::<f64>())
                {
                    let z = cols.get(5).and_then(|s| s.parse::<f64>().ok());
                    points.push(SimaPoint {
                        no: cols[1].to_string(),
                        name: cols[2].to_string(),
                        x,
                        y,
                        z,
                    });
                }
            }
            "D00" if parcels.len() < MAX_PARCELS => {
                if let Some(p) = current_parcel.take() {
                    parcels.push(p);
                }
                current_parcel = Some(SimaParcel {
                    no: cols.get(1).copied().unwrap_or("").to_string(),
                    name: cols.get(2).copied().unwrap_or("").to_string(),
                    point_nos: Vec::new(),
                });
            }
            "B01" => {
                if let Some(p) = current_parcel.as_mut()
                    && let Some(pt_no) = cols.get(1).filter(|s| !s.is_empty())
                {
                    p.point_nos.push((*pt_no).to_string());
                }
            }
            "D99" => {
                if let Some(p) = current_parcel.take() {
                    parcels.push(p);
                }
            }
            _ => {}
        }
    }
    if let Some(p) = current_parcel.take() {
        parcels.push(p);
    }
    if points.is_empty() {
        return Err(Error::new("SIMA file contains no A01 coordinate records"));
    }
    Ok((title, points, parcels))
}

fn to_dataset(points: &[SimaPoint], parcels: &[SimaParcel]) -> GisDataset {
    let pt_map: HashMap<&str, (f64, f64)> = points
        .iter()
        .map(|p| (p.no.as_str(), (p.y, p.x))) // Japanese surveying: X=North, Y=East -> plot (Y, X)
        .collect();
    let mut features = Vec::new();
    for parcel in parcels {
        let ring: Vec<(f64, f64)> = parcel
            .point_nos
            .iter()
            .filter_map(|no| pt_map.get(no.as_str()).copied())
            .collect();
        if ring.len() >= 3 {
            let mut props = BTreeMap::new();
            props.insert("区画番号".to_string(), parcel.no.clone());
            props.insert("名称".to_string(), parcel.name.clone());
            features.push(GisFeature {
                geometries: vec![GisGeometry::Polygon(vec![ring])],
                properties: props,
            });
        }
    }
    for pt in points.iter().take(1_000) {
        let mut props = BTreeMap::new();
        props.insert("点番".to_string(), pt.no.clone());
        props.insert("点名".to_string(), pt.name.clone());
        features.push(GisFeature {
            geometries: vec![GisGeometry::Point(pt.y, pt.x)],
            properties: props,
        });
    }
    GisDataset {
        format: "SIMA 測量データ".to_string(),
        features,
        property_keys: vec!["点番".to_string(), "点名".to_string()],
    }
}

pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let (_, points, parcels) = parse_sima(data)?;
    dataset_to_svg(&to_dataset(&points, &parcels))
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let (title, points, parcels) = parse_sima(data)?;
    let mut md = format!("# {title} (SIMA 測量データ)\n\n");
    let _ = writeln!(
        md,
        "| 項目 | 値 |\n| --- | --- |\n| 座標点数 (A01) | {} 点 |\n| 画地・区画数 (D00) | {} 件 |",
        points.len(),
        parcels.len()
    );
    md.push_str("\n## 座標一覧 (先頭 100 点)\n\n| 点番 | 点名 | X (北) | Y (東) | Z (標高) |\n| --- | --- | ---: | ---: | ---: |\n");
    for pt in points.iter().take(100) {
        let z = pt.z.map(|v| format!("{v:.3}")).unwrap_or_else(|| "-".to_string());
        let _ = writeln!(
            md,
            "| `{}` | {} | {:.4} | {:.4} | {} |",
            escape_md_cell(&pt.no),
            escape_md_cell(&pt.name),
            pt.x,
            pt.y,
            z
        );
    }
    if !parcels.is_empty() {
        md.push_str("\n## 画地一覧\n\n| 区画番号 | 名称 | 構成点数 |\n| --- | --- | ---: |\n");
        for p in parcels.iter().take(100) {
            let _ = writeln!(
                md,
                "| `{}` | {} | {} |",
                escape_md_cell(&p.no),
                escape_md_cell(&p.name),
                p.point_nos.len()
            );
        }
    }
    Ok(md)
}

pub(crate) fn preview(data: &[u8]) -> Result<(String, Option<String>), Error> {
    let (_, points, parcels) = parse_sima(data)?;
    let svg = dataset_to_svg(&to_dataset(&points, &parcels)).ok();
    Ok((to_markdown(data)?, svg))
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let (md, svg) = preview(data)?;
    crate::save::open_format_preview(md, svg)
}

fn txt_cell(s: &str) -> ibis_doc_model::CellValue {
    ibis_doc_model::CellValue::Text(s.to_string().into())
}

/// Open a SIMA surveying file (`.sim`) as a two-sheet (`測量座標`, `画地`) workbook.
pub fn open_workbook(data: &[u8]) -> Result<Opened, Error> {
    use ibis_doc_model::CellValue;

    let (_, points, parcels) = parse_sima(data)?;
    let mut pt_rows = vec![vec![
        txt_cell("点番"),
        txt_cell("点名"),
        txt_cell("X (北)"),
        txt_cell("Y (東)"),
        txt_cell("Z (標高)"),
    ]];
    for pt in &points {
        pt_rows.push(vec![
            txt_cell(&pt.no),
            txt_cell(&pt.name),
            CellValue::Number(pt.x),
            CellValue::Number(pt.y),
            pt.z.map(CellValue::Number).unwrap_or(CellValue::Empty),
        ]);
    }
    let mut parcel_rows = vec![vec![
        txt_cell("区画番号"),
        txt_cell("名称"),
        txt_cell("構成点番"),
    ]];
    for p in &parcels {
        parcel_rows.push(vec![
            txt_cell(&p.no),
            txt_cell(&p.name),
            txt_cell(&p.point_nos.join(",")),
        ]);
    }
    crate::workbook_assembly::assemble(|tpl| {
        Ok(vec![
            (
                "測量座標".to_string(),
                crate::workbook_assembly::table_sheet(tpl, pt_rows)?,
            ),
            (
                "画地".to_string(),
                crate::workbook_assembly::table_sheet(tpl, parcel_rows)?,
            ),
        ])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sima_coordinates_and_parcels() {
        let sim = "G00,01,テスト測量,\nA00,\nA01,1,T1,100.000,200.000,12.345,\nA01,2,T2,100.000,210.000,12.400,\nA01,3,T3,110.000,210.000,12.500,\nA01,4,T4,110.000,200.000,12.450,\nA99,\nD00,1,1番1,1,\nB01,1,T1,\nB01,2,T2,\nB01,3,T3,\nB01,4,T4,\nD99,\nZ00,\n".as_bytes();
        assert!(is_sima(sim));
        let md = to_markdown(sim).unwrap();
        assert!(md.contains("テスト測量"));
        assert!(md.contains("4 点"));
        assert!(md.contains("1番1"));
        let svg = to_svg(sim).unwrap();
        assert!(svg.contains("<path"));
    }
}
