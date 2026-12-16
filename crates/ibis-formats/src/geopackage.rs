// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
use std::fmt::Write;

use base64::Engine as _;
use serde::Deserialize;

use crate::gis::{GisDataset, GisFeature, GisGeometry, dataset_to_svg};
use crate::{Error, Opened};

pub(crate) const MAX_LAYERS: usize = 128;
pub(crate) const MAX_DRAW_LAYERS: usize = 8;
pub(crate) const MAX_ROWS: usize = 128;
pub(crate) const MAX_VERTICES: usize = 20_000;
const MAX_DEPTH: usize = 16;

/// GeoPackage 1.2+ and the older 1.0/1.1 application identifiers.
pub fn is_geopackage(data: &[u8]) -> bool {
    data.starts_with(b"SQLite format 3\0")
        && matches!(data.get(68..72), Some(b"GPKG" | b"GP10" | b"GP11"))
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    preview(data).map(|(markdown, _)| markdown)
}

pub fn to_svg(data: &[u8]) -> Result<Option<String>, Error> {
    preview(data).map(|(_, svg)| svg)
}

pub(crate) fn preview(data: &[u8]) -> Result<(String, Option<String>), Error> {
    if !is_geopackage(data) {
        return Err(Error::new(
            "GeoPackage: invalid SQLite header or application ID",
        ));
    }
    #[cfg(all(any(target_os = "macos", target_os = "windows", target_os = "linux"), feature = "geopackage-sqlite"))]
    return desktop::preview(data);
    #[cfg(not(all(any(target_os = "macos", target_os = "windows", target_os = "linux"), feature = "geopackage-sqlite")))]
    Err(Error::new("GeoPackage preview requires the desktop app or browser SQLite worker"))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeoPackageContentEntry {
    pub name: String,
    pub kind: String,
    pub identifier: Option<String>,
    pub srs_id: Option<i64>,
    pub authority: Option<String>,
    pub code: Option<i64>,
    pub bounds: [Option<f64>; 4],
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeoPackageLayerPayload {
    pub name: String,
    pub srs_id: Option<i64>,
    pub geometry_type: Option<String>,
    pub error: bool,
    pub blobs: Vec<Option<String>>,
    pub truncated: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeoPackageSnapshotPayload {
    pub contents: Vec<GeoPackageContentEntry>,
    pub contents_truncated: bool,
    pub layers: Vec<GeoPackageLayerPayload>,
}

#[derive(Debug, Clone)]
pub(crate) struct GeoPackageLayerRaw {
    pub name: String,
    pub srs_id: Option<i64>,
    pub geometry_type: Option<String>,
    pub error: bool,
    pub blobs: Vec<Option<Vec<u8>>>,
    pub truncated: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct GeoPackageSnapshotRaw {
    pub contents: Vec<GeoPackageContentEntry>,
    pub contents_truncated: bool,
    pub layers: Vec<GeoPackageLayerRaw>,
}

/// Shared Markdown layer-table and 2D vector SVG renderer used by both the desktop
/// SQLite reader (`desktop::preview`) and browser SQLite worker (`render_snapshot`).
pub(crate) fn render_raw_snapshot(snapshot: &GeoPackageSnapshotRaw) -> Result<(String, Option<String>), Error> {
    let mut markdown = String::from(
        "# GeoPackage プレビュー\n\n| テーブル | 識別名 | 種別 | 座標参照系 | 登録範囲 (min X, min Y, max X, max Y) |\n| --- | --- | --- | --- | --- |\n",
    );
    for entry in snapshot.contents.iter().take(MAX_LAYERS) {
        let crs = format_crs(entry.srs_id, entry.authority.as_deref(), entry.code);
        let extent = match entry.bounds {
            [Some(x1), Some(y1), Some(x2), Some(y2)] => format!("{x1}, {y1}, {x2}, {y2}"),
            _ => "—".to_owned(),
        };
        let _ = writeln!(
            markdown,
            "| {} | {} | {} | {crs} | {extent} |",
            cell(&entry.name),
            cell(entry.identifier.as_deref().unwrap_or_default()),
            cell(&entry.kind)
        );
    }
    if snapshot.contents_truncated {
        let _ = writeln!(
            markdown,
            "\nレイヤー一覧は先頭の最大 {MAX_LAYERS} 件を表示しています。"
        );
    }
    for layer in snapshot.layers.iter().take(MAX_DRAW_LAYERS) {
        if layer.error {
            let _ = writeln!(
                markdown,
                "\n**{}** のジオメトリを読み込めませんでした。",
                cell(&layer.name)
            );
            continue;
        }
        let geometry_type = layer.geometry_type.as_deref().unwrap_or("GEOMETRY");
        let mut dataset = GisDataset::default();
        let mut vertices = MAX_VERTICES;
        let mut skipped = 0usize;
        for blob in layer.blobs.iter().take(MAX_ROWS) {
            let decoded = blob
                .as_deref()
                .and_then(|bytes| geometry(bytes, layer.srs_id, &mut vertices));
            match decoded {
                Some(geometries) if !geometries.is_empty() => dataset.features.push(GisFeature {
                    geometries,
                    ..GisFeature::default()
                }),
                _ => skipped += 1,
            }
        }
        if !dataset.features.is_empty() {
            let count = dataset.features.len();
            let svg = dataset_to_svg(&dataset)?;
            let _ = writeln!(
                markdown,
                "\n平面図は **{}**（{}）の {count} 地物を元の座標系で表示しています。",
                cell(&layer.name),
                cell(geometry_type)
            );
            if skipped > 0 {
                let _ = writeln!(
                    markdown,
                    "空・未対応・上限を超えるジオメトリを {skipped} 件省略しました。"
                );
            }
            if layer.truncated {
                let _ = writeln!(
                    markdown,
                    "表示は先頭の最大 {MAX_ROWS} 地物または {MAX_VERTICES} 頂点までです。"
                );
            }
            return Ok((markdown, Some(svg)));
        }
    }
    let _ = writeln!(
        markdown,
        "\n候補の先頭 {MAX_DRAW_LAYERS} ベクターレイヤーに表示できる地物がありません。タイルと属性テーブルは一覧に表示します。"
    );
    Ok((markdown, None))
}

/// Render a GeoPackage snapshot extracted by `www/sqlite-worker.ts` into the
/// exact same Markdown layer table and 2D vector SVG preview as desktop.
pub fn render_snapshot(snapshot: &GeoPackageSnapshotPayload) -> Result<(String, Option<String>), Error> {
    let raw = GeoPackageSnapshotRaw {
        contents: snapshot
            .contents
            .iter()
            .map(|entry| GeoPackageContentEntry {
                name: entry.name.clone(),
                kind: entry.kind.clone(),
                identifier: entry.identifier.clone(),
                srs_id: entry.srs_id,
                authority: entry.authority.clone(),
                code: entry.code,
                bounds: entry.bounds,
            })
            .collect(),
        contents_truncated: snapshot.contents_truncated,
        layers: snapshot
            .layers
            .iter()
            .map(|layer| GeoPackageLayerRaw {
                name: layer.name.clone(),
                srs_id: layer.srs_id,
                geometry_type: layer.geometry_type.clone(),
                error: layer.error,
                blobs: layer
                    .blobs
                    .iter()
                    .map(|blob_b64| {
                        blob_b64
                            .as_deref()
                            .and_then(|b64| base64::engine::general_purpose::STANDARD.decode(b64).ok())
                    })
                    .collect(),
                truncated: layer.truncated,
            })
            .collect(),
    };
    render_raw_snapshot(&raw)
}

pub fn open_wasm_snapshot(json: &str) -> Result<Opened, String> {
    let snapshot: GeoPackageSnapshotPayload =
        serde_json::from_str(json).map_err(|e| format!("GeoPackage: {e}"))?;
    let (markdown, svg) = render_snapshot(&snapshot).map_err(|e| e.to_string())?;
    crate::save::open_format_preview(markdown, svg).map_err(|e| e.to_string())
}

fn text_cell(s: &str) -> ibis_doc_model::CellValue {
    ibis_doc_model::CellValue::Text(s.to_string().into())
}

/// Export a GeoPackage snapshot (layer inventory, CRS, bounds, and geometry counts) as an XLSX workbook.
pub fn open_workbook_from_snapshot(snapshot: &GeoPackageSnapshotPayload) -> Result<Opened, Error> {
    crate::workbook_assembly::assemble(|tpl| {
        let mut contents_rows = vec![vec![
            text_cell("テーブル"),
            text_cell("識別名"),
            text_cell("種別"),
            text_cell("CRS"),
            text_cell("min X"),
            text_cell("min Y"),
            text_cell("max X"),
            text_cell("max Y"),
        ]];
        for entry in snapshot.contents.iter().take(MAX_LAYERS) {
            let crs = format_crs(entry.srs_id, entry.authority.as_deref(), entry.code);
            let num_or_dash = |v: Option<f64>| match v {
                Some(x) if x.is_finite() => ibis_doc_model::CellValue::Number(x),
                _ => text_cell("-"),
            };
            contents_rows.push(vec![
                text_cell(&entry.name),
                text_cell(entry.identifier.as_deref().unwrap_or("")),
                text_cell(&entry.kind),
                text_cell(&crs),
                num_or_dash(entry.bounds[0]),
                num_or_dash(entry.bounds[1]),
                num_or_dash(entry.bounds[2]),
                num_or_dash(entry.bounds[3]),
            ]);
        }

        let mut layer_rows = vec![vec![
            text_cell("レイヤー"),
            text_cell("ジオメトリ型"),
            text_cell("SRS ID"),
            text_cell("サンプル行数"),
            text_cell("状態"),
        ]];
        for layer in &snapshot.layers {
            layer_rows.push(vec![
                text_cell(&layer.name),
                text_cell(layer.geometry_type.as_deref().unwrap_or("-")),
                match layer.srs_id {
                    Some(id) => ibis_doc_model::CellValue::Number(id as f64),
                    None => text_cell("-"),
                },
                ibis_doc_model::CellValue::Number(layer.blobs.len() as f64),
                text_cell(if layer.error {
                    "読み取りエラー"
                } else if layer.truncated {
                    "上限切り詰め"
                } else {
                    "OK"
                }),
            ]);
        }

        Ok(vec![
            (
                "レイヤー一覧".to_string(),
                crate::workbook_assembly::table_sheet(tpl, contents_rows)?,
            ),
            (
                "ジオメトリ概要".to_string(),
                crate::workbook_assembly::table_sheet(tpl, layer_rows)?,
            ),
        ])
    })
}

pub fn open_wasm_workbook(json: &str) -> Result<Opened, String> {
    let snapshot: GeoPackageSnapshotPayload =
        serde_json::from_str(json).map_err(|e| format!("GeoPackage: {e}"))?;
    open_workbook_from_snapshot(&snapshot).map_err(|e| e.to_string())
}

pub(crate) fn format_crs(id: Option<i64>, authority: Option<&str>, code: Option<i64>) -> String {
    match (id, authority, code) {
        (Some(-1 | 0), _, _) => "未定義".to_owned(),
        (_, Some(authority), Some(code)) if !authority.eq_ignore_ascii_case("none") => {
            format!("{}:{code}", cell(authority))
        }
        (Some(id), _, _) => format!("SRS ID {id}"),
        _ => "—".to_owned(),
    }
}

pub(crate) fn cell(text: &str) -> String {
    let mut output = String::new();
    for c in text.chars().take(160) {
        match c {
            '|' => output.push_str("&#124;"),
            '\\' => output.push_str("&#92;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '&' => output.push_str("&amp;"),
            '*' | '_' | '`' | '[' | ']' | '!' => {
                output.push('\\');
                output.push(c);
            }
            c if c.is_control() => output.push(' '),
            _ => output.push(c),
        }
    }
    output
}

pub(crate) fn geometry(
    data: &[u8],
    expected_srs: Option<i64>,
    budget: &mut usize,
) -> Option<Vec<GisGeometry>> {
    if data.get(..3)? != b"GP\0" {
        return None;
    }
    let flags = data[3];
    if flags & 0xf0 != 0 {
        return None; // Empty, extended, or reserved.
    }
    let envelope_bytes = match (flags >> 1) & 7 {
        0 => 0,
        1 => 32,
        2 | 3 => 48,
        4 => 64,
        _ => return None,
    };
    let mut header = Wkb { data: &data[4..] };
    let srs = header.integer(flags & 1 == 1)? as i32;
    if expected_srs != Some(i64::from(srs)) {
        return None;
    }
    let mut reader = Wkb {
        data: header.data.get(envelope_bytes..)?,
    };
    let mut shapes = Vec::new();
    let mut remaining = *budget;
    reader.shape(None, MAX_DEPTH, &mut remaining, &mut shapes)?;
    if !reader.data.is_empty() {
        return None;
    }
    *budget = remaining;
    Some(shapes)
}

struct Wkb<'a> {
    data: &'a [u8],
}

impl Wkb<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.data.split_first_chunk::<N>()?;
        self.data = rest;
        Some(*head)
    }

    fn integer(&mut self, little: bool) -> Option<u32> {
        let bytes = self.take()?;
        Some(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }

    fn coordinate(&mut self, little: bool, dims: usize) -> Option<(f64, f64)> {
        let bytes = self.take()?;
        let number = if little {
            f64::from_le_bytes
        } else {
            f64::from_be_bytes
        };
        let x = number(bytes);
        let y = number(self.take()?);
        self.data = self.data.get((dims - 2) * 8..)?;
        // Keep SVG coordinate arithmetic and its decimal representation bounded.
        (x.abs() <= 1e15 && y.abs() <= 1e15).then_some((x, y))
    }

    fn vertices(
        &mut self,
        little: bool,
        dims: usize,
        budget: &mut usize,
    ) -> Option<Vec<(f64, f64)>> {
        let count = self.integer(little)? as usize;
        if count > self.data.len() / (dims * 8) {
            return None;
        }
        *budget = budget.checked_sub(count)?;
        (0..count).map(|_| self.coordinate(little, dims)).collect()
    }

    fn shape(
        &mut self,
        expected: Option<u32>,
        depth: usize,
        budget: &mut usize,
        shapes: &mut Vec<GisGeometry>,
    ) -> Option<()> {
        if depth == 0 {
            return None;
        }
        let little = match self.take::<1>()?[0] {
            0 => false,
            1 => true,
            _ => return None,
        };
        let ty = self.integer(little)?;
        let dims = match ty / 1000 {
            0 => 2,
            1 | 2 => 3,
            3 => 4,
            _ => return None,
        };
        let kind = ty % 1000;
        if expected.is_some_and(|expected| expected != kind) {
            return None;
        }
        match kind {
            1 => {
                *budget = budget.checked_sub(1)?;
                let (x, y) = self.coordinate(little, dims)?;
                shapes.push(GisGeometry::Point(x, y));
            }
            2 => {
                let points = self.vertices(little, dims, budget)?;
                if !points.is_empty() {
                    shapes.push(GisGeometry::LineString(points));
                }
            }
            3 => {
                let rings = self.integer(little)? as usize;
                if rings > self.data.len() / 4 || rings > *budget {
                    return None;
                }
                let rings = (0..rings)
                    .map(|_| self.vertices(little, dims, budget))
                    .collect::<Option<Vec<_>>>()?;
                if rings.iter().any(|ring| !ring.is_empty()) {
                    shapes.push(GisGeometry::Polygon(rings));
                }
            }
            4..=7 => {
                let count = self.integer(little)? as usize;
                if count > self.data.len() / 9 {
                    return None;
                }
                let child_kind = (kind < 7).then_some(kind - 3);
                for _ in 0..count {
                    self.shape(child_kind, depth - 1, budget, shapes)?;
                }
            }
            _ => return None,
        }
        Some(())
    }
}

#[cfg(all(any(target_os = "macos", target_os = "windows", target_os = "linux"), feature = "geopackage-sqlite"))]
mod desktop;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasm_snapshot_renders_same_markdown_and_vector_svg() {
        let mut wkb = b"GP\0\0".to_vec();
        wkb.extend(4326i32.to_be_bytes());
        wkb.push(1); // little-endian WKB body
        wkb.extend(2u32.to_le_bytes()); // LineString
        wkb.extend(2u32.to_le_bytes()); // 2 vertices
        for xy in [139.0f64, 35.0, 140.0, 36.0] {
            wkb.extend(xy.to_le_bytes());
        }
        let b64 = base64::engine::general_purpose::STANDARD.encode(&wkb);
        let json = serde_json::json!({
            "contents": [
                {
                    "name": "a \"roads\"",
                    "kind": "features",
                    "identifier": "Road | lines",
                    "srsId": 4326,
                    "authority": "EPSG",
                    "code": 4326,
                    "bounds": [139.0, 35.0, 140.0, 36.0]
                }
            ],
            "contentsTruncated": false,
            "layers": [
                {
                    "name": "a \"roads\"",
                    "srsId": 4326,
                    "geometryType": "LINESTRING",
                    "error": false,
                    "blobs": [null, b64],
                    "truncated": false
                }
            ]
        })
        .to_string();
        let snapshot: GeoPackageSnapshotPayload = serde_json::from_str(&json).unwrap();
        let (md, svg) = render_snapshot(&snapshot).unwrap();
        assert!(md.contains("Road &#124; lines"));
        assert!(md.contains("EPSG:4326 | 139, 35, 140, 36"));
        assert!(md.contains("（LINESTRING）の 1 地物"));
        assert!(md.contains("1 件省略"));
        assert!(svg.unwrap().contains("139.000000,-35.000000 140.000000,-36.000000"));
        let opened = open_wasm_snapshot(&json).unwrap();
        assert_eq!(crate::Kind::of(&opened.presentation), crate::Kind::Document);
        let wb = open_wasm_workbook(&json).unwrap();
        let names: Vec<_> = wb
            .presentation
            .slides
            .iter()
            .filter_map(|s| s.name.as_deref())
            .collect();
        assert_eq!(names, vec!["レイヤー一覧", "ジオメトリ概要"]);
    }
}
