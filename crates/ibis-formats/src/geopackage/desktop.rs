// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
use std::fmt::Write;
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags, config::DbConfig, types::ValueRef};

use crate::Error;
use crate::gis::{GisDataset, GisFeature, GisGeometry, dataset_to_svg};

const MAX_FILE_BYTES: usize = 256 * 1024 * 1024;
const MAX_LAYERS: usize = 128;
const MAX_DRAW_LAYERS: usize = 8;
const MAX_ROWS: usize = 128;
const MAX_BLOB_BYTES: usize = 512 * 1024;
const MAX_VERTICES: usize = 20_000;
const MAX_DEPTH: usize = 16;

fn error(message: impl std::fmt::Display) -> Error {
    Error::new(format!("GeoPackage: {message}"))
}

pub(super) fn preview(data: &[u8]) -> Result<(String, Option<String>), Error> {
    if data.len() > MAX_FILE_BYTES {
        return Err(error("file exceeds the 256 MiB preview limit"));
    }
    let staging = tempfile::tempdir().map_err(error)?;
    let path = staging.path().join("preview.gpkg");
    std::fs::write(&path, data).map_err(error)?;
    let mut database =
        Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(error)?;
    database
        .set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)
        .map_err(error)?;
    let deadline = Instant::now() + Duration::from_secs(3);
    database
        .progress_handler(1_000, Some(move || Instant::now() >= deadline))
        .map_err(error)?;

    let mut statement = database
        .prepare(
            "SELECT c.table_name, c.data_type, substr(c.identifier, 1, 160), c.srs_id,
                substr(s.organization, 1, 160), s.organization_coordsys_id,
                c.min_x, c.min_y, c.max_x, c.max_y
         FROM gpkg_contents AS c LEFT JOIN gpkg_spatial_ref_sys AS s ON s.srs_id = c.srs_id
         ORDER BY c.table_name LIMIT 129",
        )
        .map_err(error)?;
    let mut contents = statement.query([]).map_err(error)?;
    let mut markdown = String::from(
        "# GeoPackage プレビュー\n\n| テーブル | 識別名 | 種別 | 座標参照系 | 登録範囲 (min X, min Y, max X, max Y) |\n| --- | --- | --- | --- | --- |\n",
    );
    let mut layers = Vec::new();
    for _ in 0..MAX_LAYERS {
        let Some(row) = contents.next().map_err(error)? else {
            break;
        };
        let name: &str = row.get_ref(0).map_err(error)?.as_str().map_err(error)?;
        let kind: &str = row.get_ref(1).map_err(error)?.as_str().map_err(error)?;
        let identifier: Option<String> = row.get(2).map_err(error)?;
        let id: Option<i64> = row.get(3).map_err(error)?;
        let authority: Option<String> = row.get(4).map_err(error)?;
        let code: Option<i64> = row.get(5).map_err(error)?;
        let crs = match (id, authority.as_deref(), code) {
            (Some(-1 | 0), _, _) => "未定義".to_owned(),
            (_, Some(authority), Some(code)) if !authority.eq_ignore_ascii_case("none") => {
                format!("{}:{code}", cell(authority))
            }
            (Some(id), _, _) => format!("SRS ID {id}"),
            _ => "—".to_owned(),
        };
        let bounds = [6, 7, 8, 9].map(|column| row.get::<_, f64>(column).ok());
        let extent = match bounds {
            [Some(x1), Some(y1), Some(x2), Some(y2)] => format!("{x1}, {y1}, {x2}, {y2}"),
            _ => "—".to_owned(),
        };
        let _ = writeln!(
            markdown,
            "| {} | {} | {} | {crs} | {extent} |",
            cell(name),
            cell(identifier.as_deref().unwrap_or_default()),
            cell(kind)
        );
        if kind == "features" && layers.len() < MAX_DRAW_LAYERS && name.len() <= 1024 {
            layers.push((name.to_owned(), id));
        }
    }
    if contents.next().map_err(error)?.is_some() {
        let _ = writeln!(
            markdown,
            "\nレイヤー一覧は先頭の最大 {MAX_LAYERS} 件を表示しています。"
        );
    }
    for (name, id) in layers {
        match layer(&database, &name, id) {
            Ok((dataset, geometry_type, skipped, truncated)) if !dataset.features.is_empty() => {
                let count = dataset.features.len();
                let svg = dataset_to_svg(&dataset)?;
                let _ = writeln!(
                    markdown,
                    "\n平面図は **{}**（{}）の {count} 地物を元の座標系で表示しています。",
                    cell(&name),
                    cell(&geometry_type)
                );
                if skipped > 0 {
                    let _ = writeln!(
                        markdown,
                        "空・未対応・上限を超えるジオメトリを {skipped} 件省略しました。"
                    );
                }
                if truncated {
                    let _ = writeln!(
                        markdown,
                        "表示は先頭の最大 {MAX_ROWS} 地物または {MAX_VERTICES} 頂点までです。"
                    );
                }
                return Ok((markdown, Some(svg)));
            }
            Ok(_) => {}
            Err(_) => {
                let _ = writeln!(
                    markdown,
                    "\n**{}** のジオメトリを読み込めませんでした。",
                    cell(&name)
                );
            }
        }
    }
    let _ = writeln!(
        markdown,
        "\n候補の先頭 {MAX_DRAW_LAYERS} ベクターレイヤーに表示できる地物がありません。タイルと属性テーブルは一覧に表示します。"
    );
    Ok((markdown, None))
}

fn cell(text: &str) -> String {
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

fn identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn layer(
    database: &Connection,
    name: &str,
    srs_id: Option<i64>,
) -> Result<(GisDataset, String, usize, bool), Error> {
    // Metadata names are parameters until they have to be used as identifiers.
    let (column, geometry_type): (String, String) = database
        .query_row(
            "SELECT substr(column_name, 1, 1025), substr(geometry_type_name, 1, 160)
         FROM gpkg_geometry_columns WHERE table_name = ?",
            [name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(error)?;
    if column.len() > 1024 {
        return Err(error("geometry column name exceeds the preview limit"));
    }
    let column = format!("feature.{}", identifier(&column));
    let table = identifier(name);
    let mut statement = database
        .prepare(&format!(
            "SELECT CASE WHEN typeof({column}) = 'blob' AND length({column}) <= {MAX_BLOB_BYTES}
                THEN {column} END FROM main.{table} AS feature
         WHERE {column} IS NOT NULL LIMIT 129",
        ))
        .map_err(error)?;
    let mut rows = statement.query([]).map_err(error)?;
    let mut dataset = GisDataset::default();
    let mut vertices = MAX_VERTICES;
    let mut skipped = 0;
    for _ in 0..MAX_ROWS {
        let Some(row) = rows.next().map_err(error)? else {
            break;
        };
        let decoded = match row.get_ref(0).map_err(error)? {
            ValueRef::Blob(blob) => geometry(blob, srs_id, &mut vertices),
            _ => None,
        };
        match decoded {
            Some(geometries) if !geometries.is_empty() => dataset.features.push(GisFeature {
                geometries,
                ..GisFeature::default()
            }),
            _ => skipped += 1,
        }
    }
    let truncated = rows.next().map_err(error)?.is_some();
    Ok((dataset, geometry_type, skipped, truncated))
}

fn geometry(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geopackage_opens_quoted_tables_and_keeps_coordinate_systems_separate() {
        // Synthetic package with a NULL geometry then a big-endian XYZ line,
        // a second layer in another CRS, and a plain attribute table.
        let data = include_bytes!("../../tests/data/preview.gpkg");
        let extracted = crate::extract::extract_to_markdown(Some("GPKG"), data).unwrap();
        assert_eq!(extracted.format, "geopackage");
        assert!(extracted.markdown.contains("Road &#124; lines"));
        assert!(extracted.markdown.contains("EPSG:4326 | 139, 35, 140, 36"));
        assert!(extracted.markdown.contains("EPSG:6668 | 120, 30, 120, 30"));
        assert!(extracted.markdown.contains("Survey notes | attributes"));
        assert!(extracted.markdown.contains("（LINESTRING）の 1 地物"));
        let svg = crate::extract::export_svg(None, data).unwrap().unwrap();
        assert!(svg.contains("139.000000,-35.000000 140.000000,-36.000000"));
        assert!(!svg.contains("<circle"));
        let opened = crate::save::open(data.to_vec()).unwrap();
        assert_eq!(crate::Kind::of(&opened.presentation), crate::Kind::Document);
    }

    #[test]
    fn geopackage_rejects_truncated_or_oversized_wkb_without_spending_vertex_budget() {
        // No envelope, big-endian header with a little-endian line body.
        let mut data = b"GP\0\0".to_vec();
        data.extend(4326i32.to_be_bytes());
        data.push(1);
        data.extend(2u32.to_le_bytes());
        data.extend(u32::MAX.to_le_bytes());
        let mut budget = 1;
        assert!(geometry(&data, Some(4326), &mut budget).is_none());
        data[13..17].copy_from_slice(&2u32.to_le_bytes());
        for xy in [139.0f64, 35.0, 140.0, 36.0] {
            data.extend(xy.to_le_bytes());
        }
        assert!(geometry(&data, Some(4326), &mut budget).is_none());
        assert_eq!(budget, 1);
        budget = 2;
        assert!(geometry(&data, Some(6668), &mut budget).is_none());
        assert_eq!(budget, 2);
        assert_eq!(
            geometry(&data, Some(4326), &mut budget),
            Some(vec![GisGeometry::LineString(vec![
                (139., 35.),
                (140., 36.)
            ])]),
        );
        assert_eq!(budget, 0);
    }
}
