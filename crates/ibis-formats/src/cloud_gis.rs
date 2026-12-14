// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for cloud-native geospatial open data formats:
//! - FlatGeobuf (`.fgb`, v3)
//! - PMTiles (`.pmtiles`, v3)
//! - OGC 3D Tiles (`tileset.json`, used by Project PLATEAU)

use std::fmt::Write;

use serde_json::Value;

use crate::format_util::{BBox2D, SvgCanvas, escape_md_cell};
use crate::{Error, Opened};

const FGB_MAGIC: &[u8; 8] = b"fgb\x03fgb\x00";
const PMTILES_MAGIC: &[u8; 8] = b"PMTiles\x03";

pub fn is_flatgeobuf(data: &[u8]) -> bool {
    data.len() >= 16 && data.starts_with(FGB_MAGIC)
}

pub fn is_pmtiles(data: &[u8]) -> bool {
    data.len() >= 127 && data.starts_with(PMTILES_MAGIC)
}

pub fn is_3d_tileset(data: &[u8]) -> bool {
    let trimmed = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    if trimmed
        .iter()
        .copied()
        .find(|b| !b.is_ascii_whitespace())
        != Some(b'{')
    {
        return false;
    }
    let Ok(val) = serde_json::from_slice::<Value>(trimmed) else {
        return false;
    };
    val.get("asset")
        .and_then(|a| a.get("version"))
        .is_some()
        && val
            .get("root")
            .and_then(|r| r.get("boundingVolume"))
            .is_some()
        && val.get("geometricError").is_some()
}

pub fn is_cloud_gis(data: &[u8]) -> bool {
    is_flatgeobuf(data) || is_pmtiles(data) || is_3d_tileset(data)
}

// --- FlatBuffers minimal safe reader for FlatGeobuf v3 Header ---

fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let b: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(b))
}

fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let b: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(b))
}

fn read_u64_le(buf: &[u8], off: usize) -> Option<u64> {
    let b: [u8; 8] = buf.get(off..off + 8)?.try_into().ok()?;
    Some(u64::from_le_bytes(b))
}

fn read_i32_le(buf: &[u8], off: usize) -> Option<i32> {
    let b: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(i32::from_le_bytes(b))
}

fn read_f64_le(buf: &[u8], off: usize) -> Option<f64> {
    let b: [u8; 8] = buf.get(off..off + 8)?.try_into().ok()?;
    Some(f64::from_le_bytes(b))
}

fn fb_field_offset(buf: &[u8], table: usize, field_idx: usize) -> Option<usize> {
    let vtable_rel = read_i32_le(buf, table)?;
    let vtable = usize::try_from(table as isize - vtable_rel as isize).ok()?;
    let vtable_len = read_u16_le(buf, vtable)? as usize;
    let slot = 4 + field_idx * 2;
    if slot + 2 > vtable_len {
        return None;
    }
    let rel = read_u16_le(buf, vtable + slot)? as usize;
    if rel == 0 { None } else { Some(table + rel) }
}

fn fb_string(buf: &[u8], table: usize, field_idx: usize) -> Option<String> {
    let foff = fb_field_offset(buf, table, field_idx)?;
    let rel = read_u32_le(buf, foff)? as usize;
    let s_off = foff.checked_add(rel)?;
    let len = read_u32_le(buf, s_off)? as usize;
    let start = s_off.checked_add(4)?;
    let end = start.checked_add(len)?;
    let bytes = buf.get(start..end)?;
    Some(String::from_utf8_lossy(bytes).to_string())
}

struct FgbSummary {
    name: Option<String>,
    geometry_type: u8,
    features_count: u64,
    envelope: Option<[f64; 4]>,
    crs_code: Option<i32>,
    crs_name: Option<String>,
    columns: Vec<(String, u8)>,
}

fn fgb_geom_type_name(t: u8) -> &'static str {
    match t {
        0 => "Unknown",
        1 => "Point",
        2 => "LineString",
        3 => "Polygon",
        4 => "MultiPoint",
        5 => "MultiLineString",
        6 => "MultiPolygon",
        7 => "GeometryCollection",
        _ => "Other",
    }
}

fn fgb_col_type_name(t: u8) -> &'static str {
    match t {
        0 => "Byte",
        1 => "UByte",
        2 => "Bool",
        3 => "Short",
        4 => "UShort",
        5 => "Int",
        6 => "UInt",
        7 => "Long",
        8 => "ULong",
        9 => "Float",
        10 => "Double",
        11 => "String",
        12 => "Json",
        13 => "DateTime",
        14 => "Binary",
        _ => "Unknown",
    }
}

fn parse_fgb_header(data: &[u8]) -> Result<FgbSummary, Error> {
    if !is_flatgeobuf(data) {
        return Err(Error::new("Not a FlatGeobuf v3 file"));
    }
    let header_len = read_u32_le(data, 8)
        .ok_or_else(|| Error::new("Truncated FlatGeobuf header size"))? as usize;
    let hdr_end = 12usize
        .checked_add(header_len)
        .ok_or_else(|| Error::new("FlatGeobuf header size overflow"))?;
    let hdr = data
        .get(12..hdr_end)
        .ok_or_else(|| Error::new("Truncated FlatGeobuf header"))?;
    let root = read_u32_le(hdr, 0)
        .ok_or_else(|| Error::new("Invalid FlatGeobuf root offset"))? as usize;

    let name = fb_string(hdr, root, 0);
    // field 1: envelope ([double])
    let envelope = fb_field_offset(hdr, root, 1).and_then(|foff| {
        let rel = read_u32_le(hdr, foff)? as usize;
        let vec_off = foff.checked_add(rel)?;
        let len = read_u32_le(hdr, vec_off)? as usize;
        if len >= 4 {
            Some([
                read_f64_le(hdr, vec_off.checked_add(4)?)?,
                read_f64_le(hdr, vec_off.checked_add(12)?)?,
                read_f64_le(hdr, vec_off.checked_add(20)?)?,
                read_f64_le(hdr, vec_off.checked_add(28)?)?,
            ])
        } else {
            None
        }
    });
    let geometry_type = fb_field_offset(hdr, root, 2)
        .and_then(|o| hdr.get(o).copied())
        .unwrap_or(0);
    let features_count = fb_field_offset(hdr, root, 6)
        .and_then(|o| read_u64_le(hdr, o))
        .unwrap_or(0);

    // field 8: columns ([Column])
    let mut columns = Vec::new();
    if let Some(foff) = fb_field_offset(hdr, root, 8)
        && let Some(rel) = read_u32_le(hdr, foff).map(|r| r as usize)
        && let Some(vec_off) = foff.checked_add(rel)
        && let Some(len) = read_u32_le(hdr, vec_off).map(|l| l as usize)
        && let Some(base) = vec_off.checked_add(4)
    {
        for i in 0..len.min(100) {
            if let Some(step) = i.checked_mul(4)
                && let Some(elem_off) = base.checked_add(step)
                && let Some(elem_rel) = read_u32_le(hdr, elem_off).map(|r| r as usize)
                && let Some(col_tbl) = elem_off.checked_add(elem_rel)
            {
                let cname = fb_string(hdr, col_tbl, 0).unwrap_or_else(|| format!("col_{i}"));
                let ctype = fb_field_offset(hdr, col_tbl, 1)
                    .and_then(|o| hdr.get(o).copied())
                    .unwrap_or(11);
                columns.push((cname, ctype));
            }
        }
    }

    // field 9: crs (Crs table: org=0, code=1, name=2)
    let (crs_code, crs_name) = if let Some(foff) = fb_field_offset(hdr, root, 9)
        && let Some(rel) = read_u32_le(hdr, foff).map(|r| r as usize)
        && let Some(crs_tbl) = foff.checked_add(rel)
    {
        (
            fb_field_offset(hdr, crs_tbl, 1).and_then(|o| read_i32_le(hdr, o)),
            fb_string(hdr, crs_tbl, 2),
        )
    } else {
        (None, None)
    };

    Ok(FgbSummary {
        name,
        geometry_type,
        features_count,
        envelope,
        crs_code,
        crs_name,
        columns,
    })
}

fn render_bbox_svg(title: &str, env: [f64; 4]) -> String {
    let mut bbox = BBox2D::new();
    bbox.expand(env[0], env[1]);
    bbox.expand(env[2], env[3]);
    let mut canvas = SvgCanvas::new(720.0, 400.0, "#f8fafc");
    let pad = 48.0;
    let x1 = pad;
    let y1 = pad;
    let w = 720.0 - pad * 2.0;
    let h = 400.0 - pad * 2.0;
    canvas.push_raw(&format!(
        "<rect x=\"{x1:.1}\" y=\"{y1:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" fill=\"#3b82f6\" fill-opacity=\"0.15\" stroke=\"#2563eb\" stroke-width=\"2\"/>\n"
    ));
    canvas.push_raw(&format!(
        "<text x=\"16\" y=\"24\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\" fill=\"#0f172a\">{}</text>\n",
        crate::format_util::escape_xml(title)
    ));
    canvas.push_raw(&format!(
        "<text x=\"{x1:.1}\" y=\"{:.1}\" font-family=\"monospace\" font-size=\"11\" fill=\"#334155\">[{:.4}, {:.4}] .. [{:.4}, {:.4}]</text>\n",
        y1 + h + 18.0,
        env[0],
        env[1],
        env[2],
        env[3]
    ));
    canvas.finish()
}

fn render_pmtiles(data: &[u8]) -> Result<(String, Option<String>), Error> {
    if !is_pmtiles(data) {
        return Err(Error::new("Not a PMTiles v3 file"));
    }
    let meta_off = read_u64_le(data, 24).unwrap_or(0) as usize;
    let meta_len = read_u64_le(data, 32).unwrap_or(0) as usize;
    let addressed = read_u64_le(data, 56).unwrap_or(0);
    let internal_comp = data[97];
    let tile_type = match data[99] {
        1 => "MVT (Vector Tile)",
        2 => "PNG",
        3 => "JPEG",
        4 => "WebP",
        5 => "AVIF",
        _ => "Unknown",
    };
    let min_zoom = data[100];
    let max_zoom = data[101];
    let min_lon = read_i32_le(data, 102).unwrap_or(0) as f64 / 1e7;
    let min_lat = read_i32_le(data, 106).unwrap_or(0) as f64 / 1e7;
    let max_lon = read_i32_le(data, 110).unwrap_or(0) as f64 / 1e7;
    let max_lat = read_i32_le(data, 114).unwrap_or(0) as f64 / 1e7;

    let mut md = String::from("# PMTiles v3 クラウドネイティブ地図タイル\n\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| タイル形式 | `{tile_type}` |");
    let _ = writeln!(md, "| ズーム範囲 | `z{min_zoom}` 〜 `z{max_zoom}` |");
    let _ = writeln!(md, "| 登録タイル数 | {addressed} |");
    let _ = writeln!(
        md,
        "| 範囲 (Lon, Lat) | `[{min_lon:.4}, {min_lat:.4}]` 〜 `[{max_lon:.4}, {max_lat:.4}]` |"
    );

    if meta_len > 0
        && meta_len <= 1024 * 1024
        && let Some(meta_end) = meta_off.checked_add(meta_len)
        && let Some(raw_meta) = data.get(meta_off..meta_end)
    {
        let decoded = if internal_comp == 2 && raw_meta.starts_with(b"\x1f\x8b") {
            let cursor = raw_meta;
            // Skip minimal 10-byte gzip header if standard, fallback to inflate
            if cursor.len() > 18 {
                miniz_oxide::inflate::decompress_to_vec_with_limit(
                    &cursor[10..cursor.len() - 8],
                    4 * 1024 * 1024,
                )
                .ok()
            } else {
                None
            }
        } else {
            Some(raw_meta.to_vec())
        };
        if let Some(json_bytes) = decoded
            && let Ok(val) = serde_json::from_slice::<Value>(&json_bytes)
            && let Some(name) = val.get("name").and_then(|v| v.as_str())
        {
            let _ = writeln!(md, "| レイヤセット名 | {} |", escape_md_cell(name));
        }
    }

    let svg = Some(render_bbox_svg("PMTiles Bounds", [min_lon, min_lat, max_lon, max_lat]));
    Ok((md, svg))
}

fn walk_3d_tiles(
    node: &Value,
    depth: usize,
    total: &mut usize,
    max_depth: &mut usize,
    refine_modes: &mut std::collections::BTreeSet<String>,
    content_exts: &mut std::collections::BTreeSet<String>,
    min_err: &mut Option<f64>,
    max_err: &mut Option<f64>,
) {
    if depth > 16 || *total >= 4096 {
        return;
    }
    *total += 1;
    *max_depth = (*max_depth).max(depth);
    if let Some(ref_mode) = node.get("refine").and_then(|v| v.as_str()) {
        refine_modes.insert(ref_mode.to_string());
    }
    if let Some(err) = node.get("geometricError").and_then(|v| v.as_f64())
        && err.is_finite()
    {
        *min_err = Some(min_err.map_or(err, |m| m.min(err)));
        *max_err = Some(max_err.map_or(err, |m| m.max(err)));
    }
    if let Some(uri) = node
        .get("content")
        .and_then(|c| c.get("uri").or_else(|| c.get("url")))
        .and_then(|v| v.as_str())
    {
        let clean = uri.split('?').next().unwrap_or(uri);
        if let Some((_, ext)) = clean.rsplit_once('.') {
            content_exts.insert(ext.to_ascii_lowercase());
        }
    }
    if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
        for child in children.iter().take(512) {
            walk_3d_tiles(
                child,
                depth + 1,
                total,
                max_depth,
                refine_modes,
                content_exts,
                min_err,
                max_err,
            );
        }
    }
}

fn extract_3d_tiles_region_deg(root: &Value) -> Option<[f64; 4]> {
    let reg = root
        .get("boundingVolume")
        .and_then(|bv| bv.get("region"))
        .and_then(|r| r.as_array())?;
    if reg.len() < 4 {
        return None;
    }
    let west = reg[0].as_f64()?.to_degrees();
    let south = reg[1].as_f64()?.to_degrees();
    let east = reg[2].as_f64()?.to_degrees();
    let north = reg[3].as_f64()?.to_degrees();
    if [west, south, east, north].iter().all(|v| v.is_finite()) {
        Some([west, south, east, north])
    } else {
        None
    }
}

fn render_3d_tileset(data: &[u8]) -> Result<(String, Option<String>), Error> {
    let val: Value = serde_json::from_slice(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data))
        .map_err(|e| Error::new(format!("Invalid 3D Tiles tileset.json: {e}")))?;
    let ver = val
        .get("asset")
        .and_then(|a| a.get("version"))
        .and_then(|v| v.as_str())
        .unwrap_or("-");
    let err = val
        .get("geometricError")
        .map(|v| v.to_string())
        .unwrap_or_else(|| "-".to_string());
    let root = val.get("root");
    let children_cnt = root
        .and_then(|r| r.get("children"))
        .and_then(|c| c.as_array())
        .map(|a| a.len())
        .unwrap_or(0);

    let mut total_tiles = 0usize;
    let mut max_depth = 0usize;
    let mut refine_modes = std::collections::BTreeSet::new();
    let mut content_exts = std::collections::BTreeSet::new();
    let mut min_err = None;
    let mut max_err = None;
    if let Some(r) = root {
        walk_3d_tiles(
            r,
            0,
            &mut total_tiles,
            &mut max_depth,
            &mut refine_modes,
            &mut content_exts,
            &mut min_err,
            &mut max_err,
        );
    }

    let mut md = String::from("# OGC 3D Tiles (`tileset.json`)\n\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| 3D Tiles バージョン | `{}` |", escape_md_cell(ver));
    let _ = writeln!(md, "| 幾何誤差 (geometricError) | `{}` |", escape_md_cell(&err));
    let _ = writeln!(md, "| ルート子タイル数 | {} |", children_cnt);
    let _ = writeln!(md, "| 走査タイル総数 / 最大深度 | {} / {} |", total_tiles, max_depth);
    if !refine_modes.is_empty() {
        let modes: Vec<&str> = refine_modes.iter().map(String::as_str).collect();
        let _ = writeln!(md, "| Refine 方式 | `{}` |", modes.join(", "));
    }
    if !content_exts.is_empty() {
        let exts: Vec<&str> = content_exts.iter().map(String::as_str).collect();
        let _ = writeln!(md, "| コンテンツ形式 | `{}` |", exts.join(", "));
    }
    if let (Some(lo), Some(hi)) = (min_err, max_err) {
        let _ = writeln!(md, "| タイル geometricError 範囲 | `{lo}` 〜 `{hi}` |");
    }
    let svg = root
        .and_then(extract_3d_tiles_region_deg)
        .map(|env| render_bbox_svg("3D Tiles Region", env));
    Ok((md, svg))
}

pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    if is_flatgeobuf(data) {
        let s = parse_fgb_header(data)?;
        let env = s.envelope.unwrap_or([-180.0, -90.0, 180.0, 90.0]);
        let title = s.name.as_deref().unwrap_or("FlatGeobuf Bounds");
        Ok(render_bbox_svg(title, env))
    } else if is_pmtiles(data) {
        Ok(render_pmtiles(data)?.1.unwrap_or_default())
    } else if is_3d_tileset(data) {
        render_3d_tileset(data)?
            .1
            .ok_or_else(|| Error::new("3D Tiles tileset.json has no boundingVolume.region"))
    } else {
        Err(Error::new("SVG preview is not available for this cloud GIS file"))
    }
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    if is_flatgeobuf(data) {
        let s = parse_fgb_header(data)?;
        let title = s.name.as_deref().unwrap_or("FlatGeobuf (.fgb)");
        let mut md = format!("# {title} (FlatGeobuf v3)\n\n");
        md.push_str("| 項目 | 値 |\n| --- | --- |\n");
        let _ = writeln!(md, "| ジオメトリ種別 | `{}` |", fgb_geom_type_name(s.geometry_type));
        let _ = writeln!(md, "| 地物数 | {} 件 |", s.features_count);
        if let Some(code) = s.crs_code {
            let _ = writeln!(md, "| CRS (EPSG) | `EPSG:{code}` {} |", s.crs_name.as_deref().unwrap_or(""));
        }
        if let Some(env) = s.envelope {
            let _ = writeln!(
                md,
                "| バウンディングボックス | `[{:.4}, {:.4}, {:.4}, {:.4}]` |",
                env[0], env[1], env[2], env[3]
            );
        }
        if !s.columns.is_empty() {
            md.push_str("\n## 属性スキーマ\n\n| 列名 | 型 |\n| --- | --- |\n");
            for (cname, ctype) in s.columns {
                let _ = writeln!(
                    md,
                    "| `{}` | `{}` |",
                    escape_md_cell(&cname),
                    fgb_col_type_name(ctype)
                );
            }
        }
        Ok(md)
    } else if is_pmtiles(data) {
        Ok(render_pmtiles(data)?.0)
    } else if is_3d_tileset(data) {
        Ok(render_3d_tileset(data)?.0)
    } else {
        Err(Error::new("Not a recognized cloud GIS format"))
    }
}

pub(crate) fn preview(data: &[u8]) -> Result<(String, Option<String>), Error> {
    if is_flatgeobuf(data) {
        Ok((to_markdown(data)?, to_svg(data).ok()))
    } else if is_pmtiles(data) {
        render_pmtiles(data)
    } else if is_3d_tileset(data) {
        render_3d_tileset(data)
    } else {
        Err(Error::new("Not a recognized cloud GIS format"))
    }
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let (md, svg) = preview(data)?;
    crate::save::open_format_preview(md, svg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pmtiles_v3_and_3d_tileset() {
        let mut pmt = vec![0u8; 127];
        pmt[0..8].copy_from_slice(PMTILES_MAGIC);
        pmt[56..64].copy_from_slice(&42u64.to_le_bytes());
        pmt[99] = 1; // MVT
        pmt[100] = 0;
        pmt[101] = 14;
        pmt[102..106].copy_from_slice(&(139_0000000i32).to_le_bytes());
        pmt[106..110].copy_from_slice(&(35_0000000i32).to_le_bytes());
        pmt[110..114].copy_from_slice(&(140_0000000i32).to_le_bytes());
        pmt[114..118].copy_from_slice(&(36_0000000i32).to_le_bytes());
        assert!(is_pmtiles(&pmt));
        let md = to_markdown(&pmt).unwrap();
        assert!(md.contains("MVT (Vector Tile)"));
        assert!(md.contains("z0"));
        assert!(md.contains("z14"));

        let tileset = r#"{"asset":{"version":"1.1"},"geometricError":500,"root":{"refine":"REPLACE","boundingVolume":{"region":[2.4,0.6,2.41,0.61,0,100]},"geometricError":100,"content":{"uri":"root.b3dm"},"children":[{"geometricError":25,"content":{"uri":"child.glb"}}]}} "#.trim().as_bytes();
        assert!(is_3d_tileset(tileset));
        let md = to_markdown(tileset).unwrap();
        assert!(md.contains("OGC 3D Tiles"));
        assert!(md.contains("2 / 1"));
        assert!(md.contains("REPLACE"));
        assert!(md.contains("b3dm, glb"));
        let svg = to_svg(tileset).unwrap();
        assert!(svg.contains("3D Tiles Region"));
    }

    #[test]
    fn rejects_overflowing_fgb_header_length_without_panic() {
        let mut fgb = vec![0u8; 16];
        fgb[0..8].copy_from_slice(FGB_MAGIC);
        fgb[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(is_flatgeobuf(&fgb));
        assert!(to_markdown(&fgb).is_err());
    }

    #[test]
    fn handles_corrupt_gzip_pmtiles_metadata_without_panic() {
        let mut pmt = vec![0u8; 160];
        pmt[0..8].copy_from_slice(PMTILES_MAGIC);
        pmt[24..32].copy_from_slice(&127u64.to_le_bytes()); // meta_off = 127
        pmt[32..40].copy_from_slice(&20u64.to_le_bytes()); // meta_len = 20
        pmt[97] = 2; // internal_comp = gzip
        pmt[127..129].copy_from_slice(b"\x1f\x8b");
        assert!(to_markdown(&pmt).is_ok());
    }
}
