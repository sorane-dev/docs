// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Bounded LAS/LAZ point-cloud preview in the source coordinates.

use std::fmt::Write;
#[cfg(feature = "point-cloud")]
use std::io::Cursor;

#[cfg(feature = "point-cloud")]
use laz::{DecompressionSelection, LasZipDecompressor, LazItemRecordBuilder, LazVlr};

use crate::Error;
use crate::gis::{GisDataset, GisFeature, GisGeometry, dataset_to_svg};

const RECORD_LENGTHS: [u16; 11] = [20, 28, 26, 34, 57, 63, 30, 36, 38, 59, 67];
const MAX_FILE_BYTES: usize = 256 * 1024 * 1024;
const MAX_METADATA_RECORDS: u32 = 8_192;
#[cfg(feature = "point-cloud")]
const MAX_LAZ_CHUNKS: u32 = 100_000;
const MAX_SCANNED: u64 = 2_000_000;
const MAX_DRAWN: usize = 4_000;

pub fn is_point_cloud(data: &[u8]) -> bool {
    data.starts_with(b"LASF")
}

fn bytes<const N: usize>(data: &[u8], offset: usize) -> Option<[u8; N]> {
    data.get(offset..)?.get(..N)?.try_into().ok()
}

fn invalid(message: &str) -> Error {
    Error::new(format!("LAS/LAZ: {message}"))
}

type Coordinates = [f64; 3];

#[derive(Clone, Copy)]
struct Bounds {
    min: Coordinates,
    max: Coordinates,
}

struct Header {
    version: u8,
    format: u8,
    compressed: bool,
    record_len: u16,
    first_record: usize,
    point_at: usize,
    point_end: usize,
    num_vlrs: u32,
    num_evlrs: u32,
    evlr_at: usize,
    count: u64,
    scale: Coordinates,
    offset: Coordinates,
    bounds: Bounds,
}

impl Header {
    fn read(data: &[u8]) -> Option<Self> {
        if !is_point_cloud(data) || data.get(24) != Some(&1) {
            return None;
        }
        let version = *data.get(25)?;
        let minimum = match version {
            0..=2 => 227,
            3 => 235,
            4 => 375,
            _ => return None,
        };
        let first_record = usize::from(u16::from_le_bytes(bytes(data, 94)?));
        let point_at = u32::from_le_bytes(bytes(data, 96)?) as usize;
        if first_record < minimum || first_record > point_at || point_at > data.len() {
            return None;
        }
        let encoded = data[104];
        let compressed = encoded & 0x80 != 0;
        let format = encoded & 0x3f;
        let record_len = u16::from_le_bytes(bytes(data, 105)?);
        if encoded & 0x40 != 0
            || record_len < *RECORD_LENGTHS.get(usize::from(format))?
            || (format >= 6 && version < 4)
            || (matches!(format, 4 | 5) && version < 3)
        {
            return None;
        }
        let legacy_count = u64::from(u32::from_le_bytes(bytes(data, 107)?));
        let (evlr_at, num_evlrs, extended_count) = if version == 4 {
            (
                usize::try_from(u64::from_le_bytes(bytes(data, 235)?)).ok()?,
                u32::from_le_bytes(bytes(data, 243)?),
                u64::from_le_bytes(bytes(data, 247)?),
            )
        } else {
            (0, 0, 0)
        };
        let count = if extended_count != 0 || format >= 6 {
            extended_count
        } else {
            legacy_count
        };
        let wave_at = if version >= 3 {
            usize::try_from(u64::from_le_bytes(bytes(data, 227)?)).ok()?
        } else {
            0
        };
        let mut point_end = data.len();
        for position in [wave_at, evlr_at] {
            if position != 0 {
                if !(point_at..=data.len()).contains(&position) {
                    return None;
                }
                point_end = point_end.min(position);
            }
        }
        if (num_evlrs > 0 && evlr_at == 0)
            || (!compressed
                && count.checked_mul(u64::from(record_len))? > (point_end - point_at) as u64)
        {
            return None;
        }
        let float = |index| f64::from_le_bytes(bytes(data, index).expect("checked header size"));
        let scale = [float(131), float(139), float(147)];
        let offset = [float(155), float(163), float(171)];
        let bounds = Bounds {
            min: [float(187), float(203), float(219)],
            max: [float(179), float(195), float(211)],
        };
        if scale.iter().any(|n| !n.is_finite() || *n <= 0.0)
            || offset.iter().any(|n| !n.is_finite())
        {
            return None;
        }
        Some(Self {
            version,
            format,
            compressed,
            first_record,
            point_at,
            point_end,
            record_len,
            count,
            num_vlrs: u32::from_le_bytes(bytes(data, 100)?),
            num_evlrs,
            evlr_at,
            scale,
            offset,
            bounds,
        })
    }
}

#[derive(Default)]
struct Metadata<'a> {
    wkt: Option<&'a [u8]>,
    geokeys: Option<&'a [u8]>,
    laszip: Option<&'a [u8]>,
}

impl<'a> Metadata<'a> {
    fn records(&mut self, mut data: &'a [u8], count: u32, extended: bool) -> Option<()> {
        if count > MAX_METADATA_RECORDS {
            return None;
        }
        let header_len: usize = if extended { 60 } else { 54 };
        for _ in 0..count {
            let user = data.get(2..18)?.split(|b| *b == 0).next()?;
            let id = u16::from_le_bytes(bytes(data, 18)?);
            let size = if extended {
                usize::try_from(u64::from_le_bytes(bytes(data, 20)?)).ok()?
            } else {
                usize::from(u16::from_le_bytes(bytes(data, 20)?))
            };
            let end = header_len.checked_add(size)?;
            let body = data.get(header_len..end)?;
            match (user, id) {
                (b"LASF_Projection", 2112) => self.wkt = Some(body),
                (b"LASF_Projection", 34735) => self.geokeys = Some(body),
                (b"laszip encoded", 22204) if !extended => self.laszip = Some(body),
                _ => {}
            }
            data = data.get(end..)?;
        }
        Some(())
    }

    fn write_crs(&self, output: &mut String) {
        let keys = self.geokeys.unwrap_or_default();
        let mut found = false;
        for entry in keys
            .get(8..)
            .unwrap_or_default()
            .chunks_exact(8)
            .take(usize::from(u16::from_le_bytes(
                bytes(keys, 6).unwrap_or_default(),
            )))
        {
            let code = u16::from_le_bytes(bytes(entry, 6).unwrap());
            let name = match u16::from_le_bytes(bytes(entry, 0).unwrap()) {
                2048 => "地理座標系",
                3072 => "投影座標系",
                4096 => "鉛直座標系",
                _ => continue,
            };
            if entry[2..6] == [0, 0, 1, 0] && code != 0 && code != 32767 {
                let _ = writeln!(output, "- {name}：EPSG:{code}");
                found = true;
            }
        }
        if let Some(wkt) = self.wkt.filter(|wkt| !wkt.is_empty()) {
            let text = String::from_utf8_lossy(&wkt[..wkt.len().min(8192)]);
            let _ = writeln!(output, "\n座標参照系（WKT）\n");
            for line in text.trim_end_matches('\0').lines() {
                let line: String = line.chars().filter(|c| !c.is_control()).collect();
                let _ = writeln!(output, "    {line}");
            }
            if wkt.len() > 8192 {
                output.push_str("\nWKT の先頭8,192バイトを表示しています。\n");
            }
        } else if !found {
            output.push_str("- EPSG コード・WKT の記載なし\n");
        }
    }
}

#[cfg(feature = "point-cloud")]
fn laz_decoder<'a>(
    data: &'a [u8],
    header: &Header,
    vlr: &[u8],
) -> Result<LasZipDecompressor<'a, Cursor<&'a [u8]>>, Error> {
    let compressor =
        u16::from_le_bytes(bytes(vlr, 0).ok_or_else(|| invalid("invalid LASzip VLR"))?);
    let items = u16::from_le_bytes(bytes(vlr, 32).ok_or_else(|| invalid("invalid LASzip VLR"))?);
    if items > 32 || header.record_len > 1024 {
        return Err(invalid("LASzip record layout exceeds preview limits"));
    }
    let vlr = LazVlr::from_buffer(vlr).map_err(|e| invalid(&e.to_string()))?;
    let extra = header.record_len - RECORD_LENGTHS[usize::from(header.format)];
    let expected = LazItemRecordBuilder::default_for_point_format_id(header.format, extra)
        .map_err(|e| invalid(&e.to_string()))?;
    if vlr.items_size() != u64::from(header.record_len)
        || vlr.items().len() != expected.len()
        || vlr
            .items()
            .iter()
            .zip(&expected)
            .any(|(a, b)| a.item_type() != b.item_type() || a.size() != b.size())
    {
        return Err(invalid(
            "LASzip items do not match the declared point record layout",
        ));
    }
    let data = &data[..header.point_end];
    if matches!(compressor, 2 | 3) {
        let location = |at| bytes(data, at).map(i64::from_le_bytes);
        let position = location(header.point_at)
            .filter(|at| *at > header.point_at as i64)
            .or_else(|| location(data.len().saturating_sub(8)));
        let position = position
            .and_then(|at| usize::try_from(at).ok())
            .filter(|at| *at >= header.point_at + 8 && *at < data.len())
            .ok_or_else(|| invalid("missing or invalid LAZ chunk table"))?;
        let count = bytes(data, position + 4)
            .map(u32::from_le_bytes)
            .ok_or_else(|| invalid("truncated LAZ chunk table"))?;
        if count > MAX_LAZ_CHUNKS
            || (header.count > 0 && (count == 0 || u64::from(count) > header.count))
        {
            return Err(invalid("invalid or oversized LAZ chunk table"));
        }
    }
    let mut input = Cursor::new(data);
    input.set_position(header.point_at as u64);
    let fields = DecompressionSelection::base()
        .decompress_z()
        .decompress_classification();
    LasZipDecompressor::selective(input, vlr, fields).map_err(|e| invalid(&e.to_string()))
}

struct Scan {
    points: Vec<(f64, f64)>,
    classes: [u64; 256],
    bounds: Bounds,
}

fn scan(
    data: &[u8],
    header: &Header,
    metadata: &Metadata<'_>,
    count: u64,
    render: bool,
) -> Result<Scan, Error> {
    let mut scan = Scan {
        points: Vec::new(),
        classes: [0; 256],
        bounds: Bounds {
            min: [f64::INFINITY; 3],
            max: [f64::NEG_INFINITY; 3],
        },
    };
    let stride = count.div_ceil(MAX_DRAWN as u64).max(1);
    let mut collect = |index, record: &[u8]| -> Result<(), Error> {
        let mut xyz = [0.0; 3];
        for (axis, coord) in xyz.iter_mut().enumerate() {
            let value = i32::from_le_bytes(bytes(record, 4 * axis).expect("point record length"));
            *coord = f64::from(value) * header.scale[axis] + header.offset[axis];
            if !coord.is_finite() {
                return Err(invalid("non-finite point coordinates"));
            }
            scan.bounds.min[axis] = scan.bounds.min[axis].min(*coord);
            scan.bounds.max[axis] = scan.bounds.max[axis].max(*coord);
        }
        let class = if header.format < 6 {
            record[15] & 0x1f
        } else {
            record[16]
        };
        scan.classes[usize::from(class)] += 1;
        if render && index % stride == 0 {
            scan.points.push((xyz[0], xyz[1]));
        }
        Ok(())
    };
    let record_len = usize::from(header.record_len);
    if header.compressed && count > 0 {
        #[cfg(not(feature = "point-cloud"))]
        {
            let _ = (data, metadata, record_len, &mut collect);
            return Err(Error::new("LAZ decompression is disabled (enable `point-cloud` feature)"));
        }
        #[cfg(feature = "point-cloud")]
        {
            let mut decoder = laz_decoder(
                data,
                header,
                metadata
                    .laszip
                    .ok_or_else(|| invalid("missing LASzip VLR"))?,
            )?;
            let mut record = vec![0; record_len];
            for i in 0..count {
                decoder
                    .decompress_one(&mut record)
                    .map_err(|e| invalid(&e.to_string()))?;
                collect(i, &record)?;
            }
        }
    } else {
        for (i, record) in data[header.point_at..header.point_end]
            .chunks_exact(record_len)
            .take(count as usize)
            .enumerate()
        {
            collect(i as u64, record)?;
        }
    }
    Ok(scan)
}

fn write_bounds(output: &mut String, heading: &str, bounds: Bounds) {
    let _ = writeln!(
        output,
        "\n{heading}\n\n| 軸 | 最小 | 最大 |\n| --- | ---: | ---: |"
    );
    for (axis, name) in ["X", "Y", "Z（標高）"].into_iter().enumerate() {
        let _ = writeln!(
            output,
            "| {name} | {} | {} |",
            bounds.min[axis], bounds.max[axis]
        );
    }
}

fn read(data: &[u8], render: bool) -> Result<(String, Scan), Error> {
    if data.len() > MAX_FILE_BYTES {
        return Err(invalid("file exceeds the 256 MiB preview limit"));
    }
    let header = Header::read(data).ok_or_else(|| {
        invalid("invalid header or unsupported LAS version/layout (supported: 1.0–1.4)")
    })?;
    let mut metadata = Metadata::default();
    metadata
        .records(
            &data[header.first_record..header.point_at],
            header.num_vlrs,
            false,
        )
        .and_then(|()| metadata.records(&data[header.evlr_at..], header.num_evlrs, true))
        .ok_or_else(|| invalid("invalid or oversized metadata records"))?;
    let count = header.count.min(MAX_SCANNED);
    let result = scan(data, &header, &metadata, count, render)?;
    let title = if header.compressed { "LAZ" } else { "LAS" };
    let mut markdown = format!(
        "# {title} 点群プレビュー\n\n- LAS バージョン：1.{}\n- 点レコード形式：{}\n- ヘッダーの点数：{}\n- 集計した点数：{count}\n",
        header.version, header.format, header.count,
    );
    if count < header.count {
        markdown.push_str("\n集計と平面図はファイル先頭から読み込んだ点を対象としています。\n\n");
    }
    metadata.write_crs(&mut markdown);
    if header.count > 0
        && (0..3).all(|axis| {
            header.bounds.min[axis].is_finite()
                && header.bounds.max[axis].is_finite()
                && header.bounds.min[axis] <= header.bounds.max[axis]
        })
    {
        write_bounds(&mut markdown, "ヘッダーの座標範囲", header.bounds);
    }
    if count > 0 {
        write_bounds(&mut markdown, "集計した点の座標範囲", result.bounds);
        markdown.push_str("\n| 分類コード | 集計した点数 |\n| ---: | ---: |\n");
        for (class, count) in result
            .classes
            .iter()
            .enumerate()
            .filter(|(_, count)| **count != 0)
        {
            let _ = writeln!(markdown, "| {class} | {count} |");
        }
        markdown.push_str("\n平面図は元の X・Y 軸の向きと縮尺比で、最大4,000点を表示します。\n");
    }
    Ok((markdown, result))
}

fn svg(mut result: Scan) -> Result<Option<String>, Error> {
    if result.points.is_empty() {
        return Ok(None);
    }
    // Scale the point coordinates, including very large or tiny ranges,
    // before sending them to the shared SVG renderer.
    let midpoint = |axis| result.bounds.min[axis] / 2.0 + result.bounds.max[axis] / 2.0;
    let x = midpoint(0);
    let y = midpoint(1);
    let span = (result.bounds.max[0] - x)
        .abs()
        .max((result.bounds.max[1] - y).abs())
        .max((result.bounds.min[0] - x).abs())
        .max((result.bounds.min[1] - y).abs());
    let span = if span == 0.0 { 1.0 } else { span };
    let geometries = result
        .points
        .drain(..)
        .map(|(px, py)| GisGeometry::Point(1000.0 * ((px - x) / span), 1000.0 * ((py - y) / span)))
        .collect();
    dataset_to_svg(&GisDataset {
        features: vec![GisFeature {
            geometries,
            ..Default::default()
        }],
        ..Default::default()
    })
    .map(Some)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    read(data, false).map(|(markdown, _)| markdown)
}

pub fn to_svg(data: &[u8]) -> Result<Option<String>, Error> {
    svg(read(data, true)?.1)
}

pub(crate) fn preview(data: &[u8]) -> Result<(String, Option<String>), Error> {
    let (markdown, result) = read(data, true)?;
    Ok((markdown, svg(result)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add_vlr(head: &mut Vec<u8>, user: &[u8], id: u16, body: &[u8]) {
        let start = head.len();
        head.resize(start + 54, 0);
        head[start + 2..start + 2 + user.len()].copy_from_slice(user);
        head[start + 18..start + 20].copy_from_slice(&id.to_le_bytes());
        head[start + 20..start + 22].copy_from_slice(&(body.len() as u16).to_le_bytes());
        head.extend_from_slice(body);
    }

    fn fixture(format: u8, compressed: bool) -> Vec<u8> {
        let modern = format >= 6;
        let header_size = if modern { 375u16 } else { 227 };
        let record_len = RECORD_LENGTHS[usize::from(format)];
        let mut header = vec![0; usize::from(header_size)];
        header[..4].copy_from_slice(b"LASF");
        header[24] = 1;
        header[25] = if modern { 4 } else { 2 };
        header[94..96].copy_from_slice(&header_size.to_le_bytes());
        header[100..104].copy_from_slice(&(1u32 + u32::from(compressed)).to_le_bytes());
        header[104] = format | (u8::from(compressed) << 7);
        header[105..107].copy_from_slice(&record_len.to_le_bytes());
        if modern {
            header[247..255].copy_from_slice(&2u64.to_le_bytes());
        } else {
            header[107..111].copy_from_slice(&2u32.to_le_bytes());
        }
        for axis in 0..3 {
            header[131 + axis * 8..139 + axis * 8].copy_from_slice(&0.5f64.to_le_bytes());
            header[155 + axis * 8..163 + axis * 8].copy_from_slice(&10.0f64.to_le_bytes());
        }
        let geokeys: Vec<_> = [1u16, 1, 0, 1, 3072, 0, 1, 6677]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        add_vlr(&mut header, b"LASF_Projection", 34735, &geokeys);
        let vlr = compressed.then(|| {
            let items = LazItemRecordBuilder::default_for_point_format_id(format, 0).unwrap();
            let vlr = LazVlr::from_laz_items(items);
            let mut raw = Vec::new();
            vlr.write_to(&mut raw).unwrap();
            add_vlr(&mut header, b"laszip encoded", 22204, &raw);
            vlr
        });
        let point_at = header.len();
        header[96..100].copy_from_slice(&(point_at as u32).to_le_bytes());
        let mut points = vec![0; usize::from(record_len) * 2];
        for (i, point) in points.chunks_exact_mut(usize::from(record_len)).enumerate() {
            for (axis, coordinate) in [-4i32, 2, 10 + i as i32 * 8].into_iter().enumerate() {
                point[4 * axis..4 * axis + 4].copy_from_slice(&coordinate.to_le_bytes());
            }
            point[if modern { 16 } else { 15 }] = if i == 0 {
                if modern { 200 } else { 0xa2 }
            } else {
                6
            };
        }
        if let Some(vlr) = vlr {
            let mut output = Cursor::new(header);
            output.set_position(point_at as u64);
            let mut encoder = laz::LasZipCompressor::new(output, vlr).unwrap();
            encoder.compress_many(&points).unwrap();
            encoder.done().unwrap();
            encoder.into_inner().into_inner()
        } else {
            header.extend_from_slice(&points);
            header
        }
    }

    #[test]
    fn point_cloud_opens_las_and_laz_and_keeps_classification_bits() {
        for format in [3, 6] {
            let las = fixture(format, false);
            let laz = fixture(format, true);
            let (las_md, las_svg) = preview(&las).unwrap();
            let (laz_md, laz_svg) = preview(&laz).unwrap();
            assert_eq!(las_md.replacen("# LAS", "# LAZ", 1), laz_md);
            assert_eq!(las_svg, laz_svg);
            assert_eq!(laz_svg.unwrap().matches("<circle ").count(), 2);
            assert!(las_md.contains("EPSG:6677"));
            assert!(las_md.contains("| Z（標高） | 15 | 19 |"));
            let class = if format == 3 { 2 } else { 200 };
            assert!(las_md.contains(&format!("| {class} | 1 |")));
            for data in [&las, &laz] {
                assert_eq!(
                    crate::Kind::of(&crate::save::open(data.to_vec()).unwrap().presentation),
                    crate::Kind::Document
                );
                assert_eq!(
                    crate::extract::extract_to_markdown(None, data)
                        .unwrap()
                        .format,
                    "point-cloud"
                );
            }
        }
    }

    #[test]
    fn point_cloud_reads_wkt_from_las_14_extended_records() {
        let mut las = fixture(6, false);
        let evlr_at = (las.len() as u64).to_le_bytes();
        las[235..243].copy_from_slice(&evlr_at);
        las[243..247].copy_from_slice(&1u32.to_le_bytes());
        let wkt = b"GEOGCS[\"JGD2011\",AUTHORITY[\"EPSG\",\"6668\"]]\0";
        let mut evlr = [0; 60];
        evlr[2..17].copy_from_slice(b"LASF_Projection");
        evlr[18..20].copy_from_slice(&2112u16.to_le_bytes());
        evlr[20..28].copy_from_slice(&(wkt.len() as u64).to_le_bytes());
        las.extend_from_slice(&evlr);
        las.extend_from_slice(wkt);
        let (markdown, svg) = preview(&las).unwrap();
        assert!(markdown.contains("GEOGCS[\"JGD2011\""));
        assert_eq!(svg.unwrap().matches("<circle ").count(), 2);
    }

    #[test]
    fn point_cloud_rejects_truncated_records_and_excessive_laz_chunk_counts() {
        let mut las = fixture(3, false);
        las.pop();
        assert!(preview(&las).is_err());
        let mut laz = fixture(6, true);
        let point_at = u32::from_le_bytes(bytes(&laz, 96).unwrap()) as usize;
        let table_at = i64::from_le_bytes(bytes(&laz, point_at).unwrap()) as usize;
        laz[table_at + 4..table_at + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(
            preview(&laz)
                .unwrap_err()
                .to_string()
                .contains("oversized LAZ chunk table")
        );
    }
}
