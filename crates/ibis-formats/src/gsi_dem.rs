// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Raster preview of GSI Fundamental Geospatial Data DEM coverage.

use image::{ImageEncoder, Rgba, RgbaImage};
use quick_xml::{NsReader, events::Event, name::ResolveResult};
use roxmltree::Node;

use crate::{Error, Opened, markdown::encode_base64, zip::Archive};

const FGD: &str = "http://fgd.gsi.go.jp/spec/2008/FGD_GMLSchema";
const GML: &str = "http://www.opengis.net/gml/3.2";
const MAX_CELLS: usize = 1_000_000;
const MAX_TILES: usize = 128;
const MAX_TILE_XML: usize = 32 * 1024 * 1024;
const MAX_TOTAL_XML: usize = 2 * 1024 * 1024 * 1024;
const PREVIEW_TILE_SIZE: u32 = 256;
const PREVIEW_SIZE: u32 = 2048;

fn is_dem_xml(data: &[u8]) -> bool {
    let header = data.get(..8192).unwrap_or(data);
    if !String::from_utf8_lossy(header).contains(FGD) {
        return false;
    }
    let mut reader = NsReader::from_reader(header);
    let mut depth = 0;
    while let Ok((namespace, event)) = reader.read_resolved_event() {
        let opens_element = matches!(&event, Event::Start(_));
        match event {
            Event::Start(element) | Event::Empty(element) => {
                let name = element.local_name();
                let is_fgd = matches!(namespace, ResolveResult::Bound(ns) if ns.as_ref() == FGD);
                if depth == 0 && (!is_fgd || name.as_ref() != "Dataset") {
                    return false;
                }
                if depth == 1 && is_fgd && name.as_ref() == "DEM" {
                    return true;
                }
                if opens_element {
                    depth += 1;
                }
            }
            Event::End(_) if depth <= 1 => return false,
            Event::End(_) => depth -= 1,
            Event::Eof => return false,
            _ => {}
        }
    }
    false
}

fn dem_entry(name: &str) -> bool {
    let file = name
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    file.starts_with("fg-gml-")
        && file.ends_with(".xml")
        && file.split('-').any(|part| {
            matches!(
                part,
                "dem1a" | "dem5a" | "dem5b" | "dem5c" | "dem10a" | "dem10b"
            )
        })
}

fn dem_archive(data: &[u8]) -> Option<(Archive<'_>, Vec<String>)> {
    if !data.starts_with(b"PK\x03\x04") {
        return None;
    }
    let archive = Archive::new(data).ok()?;
    let mut names = archive.names();
    names.retain(|name| dem_entry(name));
    names.sort_unstable();
    (!names.is_empty()).then_some((archive, names))
}

pub fn is_dem(data: &[u8]) -> bool {
    is_dem_xml(data) || dem_archive(data).is_some()
}

#[derive(Clone, Copy, Default)]
enum Cell {
    #[default]
    Missing,
    Land(f32),
    Water(f32),
    Bed(f32),
}

impl Cell {
    fn height(self) -> Option<f32> {
        match self {
            Self::Missing => None,
            Self::Land(height) | Self::Water(height) | Self::Bed(height) => Some(height),
        }
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    west: f64,
    south: f64,
    east: f64,
    north: f64,
}

struct Tile {
    mesh: String,
    crs: String,
    bounds: Bounds,
    width: u32,
    height: u32,
    cells: Vec<Cell>,
}

fn child<'a, 'input>(
    node: Node<'a, 'input>,
    namespace: &str,
    name: &str,
) -> Result<Node<'a, 'input>, Error> {
    node.children()
        .find(|n| n.has_tag_name((namespace, name)))
        .ok_or_else(|| Error::new(format!("DEM に {name} がありません")))
}

fn descendant<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Result<Node<'a, 'input>, Error> {
    node.descendants()
        .find(|n| n.has_tag_name((GML, name)))
        .ok_or_else(|| Error::new(format!("DEM に {name} がありません")))
}

fn pair<T: std::str::FromStr>(node: Node<'_, '_>) -> Result<(T, T), Error> {
    let mut words = node.text().unwrap_or_default().split_whitespace();
    match (words.next(), words.next(), words.next()) {
        (Some(a), Some(b), None) => a.parse().ok().zip(b.parse().ok()),
        _ => None,
    }
    .ok_or_else(|| Error::new(format!("DEM の {} が不正です", node.tag_name().name())))
}

fn parse_tile(data: &[u8]) -> Result<Tile, Error> {
    let text = std::str::from_utf8(data).map_err(|_| Error::new("DEM XML は UTF-8 が必要です"))?;
    let doc = crate::format_util::parse_xml_bounded(
        text,
        "GSI DEM XML",
        MAX_TILE_XML,
        crate::format_util::DEFAULT_MAX_XML_NODES,
    )
    .map_err(|e| Error::new(format!("DEM XML が不正です: {e}")))?;
    let root = doc.root_element();
    if !root.has_tag_name((FGD, "Dataset")) {
        return Err(Error::new("基盤地図情報の Dataset がありません"));
    }
    let dem = child(root, FGD, "DEM")?;
    if root
        .children()
        .filter(|n| n.has_tag_name((FGD, "DEM")))
        .count()
        != 1
    {
        return Err(Error::new("DEM XML には 1 メッシュが必要です"));
    }
    let mesh = child(dem, FGD, "mesh")?.text().unwrap_or_default().trim();
    if !matches!(mesh.len(), 6 | 8) || !mesh.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::new("DEM のメッシュ番号が不正です"));
    }
    let coverage = child(dem, FGD, "coverage")?;
    let envelope = descendant(coverage, "Envelope")?;
    let crs = envelope
        .attribute("srsName")
        .ok_or_else(|| Error::new("DEM に座標参照系がありません"))?;
    if !matches!(
        crs,
        "fguuid:jgd2000.bl" | "fguuid:jgd2011.bl" | "fguuid:jgd2024.bl"
    ) {
        return Err(Error::new(format!(
            "DEM の座標参照系 {crs} には対応していません"
        )));
    }
    let (south, west): (f64, f64) = pair(child(envelope, GML, "lowerCorner")?)?;
    let (north, east): (f64, f64) = pair(child(envelope, GML, "upperCorner")?)?;
    if !((-90.0..=90.0).contains(&south)
        && (-90.0..=90.0).contains(&north)
        && (-180.0..=180.0).contains(&west)
        && (-180.0..=180.0).contains(&east)
        && south < north
        && west < east)
    {
        return Err(Error::new("DEM の座標範囲が不正です"));
    }
    let grid = descendant(coverage, "GridEnvelope")?;
    let (low_x, low_y): (i32, i32) = pair(child(grid, GML, "low")?)?;
    let (high_x, high_y): (i32, i32) = pair(child(grid, GML, "high")?)?;
    let extent = |low, high| {
        u32::try_from(i64::from(high) - i64::from(low) + 1)
            .ok()
            .filter(|&n| n != 0)
    };
    let width = extent(low_x, high_x).ok_or_else(|| Error::new("DEM のグリッド幅が不正です"))?;
    let height = extent(low_y, high_y).ok_or_else(|| Error::new("DEM のグリッド高が不正です"))?;
    let count = u64::from(width) * u64::from(height);
    if count > MAX_CELLS as u64 {
        return Err(Error::new("DEM のグリッドが大きすぎます"));
    }
    let function = descendant(coverage, "GridFunction")?;
    let rule = child(function, GML, "sequenceRule")?;
    let order: String = rule
        .attribute("order")
        .unwrap_or_default()
        .split_whitespace()
        .collect::<String>()
        .replace('−', "-");
    if rule.text().map(str::trim) != Some("Linear") || order != "+x-y" {
        return Err(Error::new("DEM のグリッド走査順には対応していません"));
    }
    let (start_x, start_y): (i32, i32) = pair(child(function, GML, "startPoint")?)?;
    if !(low_x..=high_x).contains(&start_x) || !(low_y..=high_y).contains(&start_y) {
        return Err(Error::new("DEM の走査開始位置がグリッド外です"));
    }
    let start = (start_y - low_y) as usize * width as usize + (start_x - low_x) as usize;
    let mut cells = vec![Cell::Missing; count as usize];
    let values = descendant(coverage, "tupleList")?
        .text()
        .unwrap_or_default();
    for (index, value) in values.split_whitespace().enumerate() {
        let target = cells
            .get_mut(start + index)
            .ok_or_else(|| Error::new("DEM の値がセル数を超えています"))?;
        let (kind, height) = value
            .split_once(',')
            .ok_or_else(|| Error::new("DEM の標高値の形式が不正です"))?;
        let height: f32 = height
            .parse()
            .ok()
            .filter(|h: &f32| h.is_finite())
            .ok_or_else(|| Error::new("DEM の標高値が不正です"))?;
        *target = match kind {
            "データなし" => Cell::Missing,
            "海水面" | "内水面" => Cell::Water(height),
            "海水底面" | "内水底面" => Cell::Bed(height),
            "地表面" | "表層面" | "その他" => Cell::Land(height),
            _ => return Err(Error::new(format!("DEM の構成点種別 {kind} は不明です"))),
        };
    }
    Ok(Tile {
        mesh: mesh.into(),
        crs: crs.into(),
        bounds: Bounds {
            west,
            south,
            east,
            north,
        },
        width,
        height,
        cells,
    })
}

struct PreviewTile {
    mesh: String,
    crs: String,
    bounds: Bounds,
    source_size: (u32, u32),
    width: u32,
    height: u32,
    cells: Vec<Cell>,
    missing: usize,
    water: usize,
    bed: usize,
    range: Option<(f32, f32)>,
}

impl From<Tile> for PreviewTile {
    fn from(tile: Tile) -> Self {
        let mut missing = 0;
        let mut water = 0;
        let mut bed = 0;
        let mut range: Option<(f32, f32)> = None;
        for &cell in &tile.cells {
            match cell {
                Cell::Missing => missing += 1,
                Cell::Water(_) => water += 1,
                Cell::Bed(_) => bed += 1,
                Cell::Land(_) => {}
            }
            if let Some(h) = cell.height() {
                range = Some(range.map_or((h, h), |(low, high)| (low.min(h), high.max(h))));
            }
        }
        let width = tile.width.min(PREVIEW_TILE_SIZE);
        let height = tile.height.min(PREVIEW_TILE_SIZE);
        let mut cells = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                let index = (y * tile.height / height) * tile.width + x * tile.width / width;
                cells.push(tile.cells[index as usize]);
            }
        }
        Self {
            mesh: tile.mesh,
            crs: tile.crs,
            bounds: tile.bounds,
            source_size: (tile.width, tile.height),
            width,
            height,
            cells,
            missing,
            water,
            bed,
            range,
        }
    }
}

fn read_tiles(data: &[u8]) -> Result<Vec<PreviewTile>, Error> {
    let Some((archive, names)) = dem_archive(data) else {
        return Ok(vec![parse_tile(data)?.into()]);
    };
    if names.len() > MAX_TILES {
        return Err(Error::new("DEM ZIP に含まれるメッシュが多すぎます"));
    }
    let mut remaining = MAX_TOTAL_XML;
    let mut tiles = Vec::new();
    for name in names {
        let bytes = archive
            .read_bounded(&name, remaining.min(MAX_TILE_XML))?
            .ok_or_else(|| Error::new(format!("DEM ZIP に {name} がありません")))?;
        remaining -= bytes.len();
        let tile = parse_tile(&bytes).map_err(|err| Error::new(format!("{name}: {err}")))?;
        tiles.push(PreviewTile::from(tile));
    }
    if tiles.iter().any(|tile| tile.crs != tiles[0].crs) {
        return Err(Error::new("座標参照系が異なる DEM は個別に開いてください"));
    }
    Ok(tiles)
}

fn report(tiles: &[PreviewTile]) -> String {
    let mut md = format!(
        "# 基盤地図情報（数値標高モデル）\n\n- **座標参照系** {}\n\n",
        tiles[0].crs
    );
    md.push_str("青は水面、濃い青は水底、背景色は欠測です。陸地は低い標高から高い標高に向けて明るく表示します。\n\n");
    md.push_str("| メッシュ | 列×行 | 西端 | 南端 | 東端 | 北端 | 標高範囲 (m) | 欠測 | 水面 | 水底 |\n| --- | --- | --- | --- | --- | --- | --- | ---: | ---: | ---: |\n");
    for tile in tiles {
        let Bounds {
            west,
            south,
            east,
            north,
        } = tile.bounds;
        let (width, height) = tile.source_size;
        let range = tile.range.map_or_else(
            || "—".into(),
            |(low, high)| format!("{low:.2} ～ {high:.2}"),
        );
        md.push_str(&format!("| {} | {width}×{height} | {west:.8} | {south:.8} | {east:.8} | {north:.8} | {range} | {} | {} | {} |\n",
            tile.mesh, tile.missing, tile.water, tile.bed));
    }
    md
}

fn raster(tiles: &[PreviewTile]) -> Result<(Vec<u8>, u32, u32), Error> {
    let mut bounds = tiles[0].bounds;
    for tile in &tiles[1..] {
        bounds.west = bounds.west.min(tile.bounds.west);
        bounds.east = bounds.east.max(tile.bounds.east);
        bounds.south = bounds.south.min(tile.bounds.south);
        bounds.north = bounds.north.max(tile.bounds.north);
    }
    let range = tiles
        .iter()
        .filter_map(|tile| tile.range)
        .reduce(|(low, high), (a, b)| (low.min(a), high.max(b)));
    let (low, high) = range.unwrap_or((0.0, 0.0));
    let lon_span = bounds.east - bounds.west;
    let lat_span = bounds.north - bounds.south;
    let adjusted_lon = lon_span * ((bounds.north + bounds.south) / 2.0).to_radians().cos();
    let span = lat_span.max(adjusted_lon);
    let width = (adjusted_lon / span * f64::from(PREVIEW_SIZE))
        .round()
        .max(1.0) as u32;
    let height = (lat_span / span * f64::from(PREVIEW_SIZE)).round().max(1.0) as u32;
    let mut image = RgbaImage::from_pixel(width, height, Rgba([240, 240, 240, 255]));
    let x_pixel =
        |longitude: f64| ((longitude - bounds.west) / lon_span * f64::from(width)).round() as u32;
    let y_pixel =
        |latitude: f64| ((bounds.north - latitude) / lat_span * f64::from(height)).round() as u32;
    for tile in tiles {
        let x0 = x_pixel(tile.bounds.west);
        let x1 = x_pixel(tile.bounds.east).min(width);
        let y0 = y_pixel(tile.bounds.north);
        let y1 = y_pixel(tile.bounds.south).min(height);
        for y in y0..y1 {
            for x in x0..x1 {
                let tx = (x - x0) * tile.width / (x1 - x0);
                let ty = (y - y0) * tile.height / (y1 - y0);
                let color = match tile.cells[(ty * tile.width + tx) as usize] {
                    Cell::Missing => continue,
                    Cell::Water(_) => [44, 125, 191, 255],
                    Cell::Bed(_) => [30, 59, 111, 255],
                    Cell::Land(height) => {
                        let factor = if low < high {
                            (height - low) / (high - low)
                        } else {
                            0.5
                        };
                        [
                            (33.0 + 185.0 * factor) as u8,
                            (84.0 + 126.0 * factor) as u8,
                            (57.0 + 133.0 * factor) as u8,
                            255,
                        ]
                    }
                };
                image.put_pixel(x, y, Rgba(color));
            }
        }
    }
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            image.as_raw(),
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| Error::new(format!("DEM の PNG を生成できません: {e}")))?;
    Ok((png, width, height))
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    Ok(report(&read_tiles(data)?))
}

pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let (png, width, height) = raster(&read_tiles(data)?)?;
    let encoded = encode_base64(&png);
    Ok(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 {width} {height}"><image width="{width}" height="{height}" xlink:href="data:image/png;base64,{encoded}"/></svg>"#
    ))
}

pub(crate) fn open(data: &[u8]) -> Result<Opened, Error> {
    let tiles = read_tiles(data)?;
    let png = encode_base64(&raster(&tiles)?.0);
    let md = format!(
        "![標高プレビュー](data:image/png;base64,{png})\n\n{}",
        report(&tiles)
    );
    crate::markdown::open_markdown(md.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(
        mesh: &str,
        lower: &str,
        upper: &str,
        high: &str,
        start: &str,
        values: &str,
    ) -> String {
        format!(
            r#"<Dataset xmlns="{FGD}" xmlns:gml="{GML}"><DEM><mesh>{mesh}</mesh><coverage>
<gml:Envelope srsName="fguuid:jgd2024.bl"><gml:lowerCorner>{lower}</gml:lowerCorner><gml:upperCorner>{upper}</gml:upperCorner></gml:Envelope>
<gml:GridEnvelope><gml:low>0 0</gml:low><gml:high>{high}</gml:high></gml:GridEnvelope>
<gml:tupleList>{values}</gml:tupleList>
<gml:GridFunction><gml:sequenceRule order="+x-y">Linear</gml:sequenceRule><gml:startPoint>{start}</gml:startPoint></gml:GridFunction>
</coverage></DEM></Dataset>"#
        )
    }

    #[test]
    fn scan_offset_distinguishes_missing_water_and_zero_elevation() {
        let xml = fixture(
            "54402201",
            "36 140",
            "37 141",
            "2 1",
            "1 0",
            "地表面,0 海水面,0 データなし,-9999. 海水底面,-2",
        );
        assert!(is_dem(xml.as_bytes()));
        let tile = parse_tile(xml.as_bytes()).unwrap();
        assert_eq!((tile.width, tile.height), (3, 2));
        assert!(matches!(
            tile.cells.as_slice(),
            [
                Cell::Missing,
                Cell::Land(0.0),
                Cell::Water(0.0),
                Cell::Missing,
                Cell::Bed(-2.0),
                Cell::Missing,
            ]
        ));
        let parsed = crate::extract::extract_to_markdown(Some("xml"), xml.as_bytes()).unwrap();
        assert_eq!(parsed.format, "gsi-dem");
        assert!(parsed.markdown.contains("| -2.00 ～ 0.00 | 3 | 1 | 1 |"));
        assert!(crate::save::open(xml.into_bytes()).is_ok());
    }

    #[test]
    fn dem_zip_places_multiple_meshes_and_limits_grid_size() {
        let west = fixture("54402201", "36 140", "37 141", "0 0", "0 0", "海水面,0");
        let east = fixture("54402202", "36 141", "37 142", "0 0", "0 0", "地表面,30");
        let mut zip = ibis_ooxml::zip::Writer::new();
        for (name, xml) in [
            ("FG-GML-54402201-DEM1A-20260101.xml", west.as_str()),
            ("FG-GML-54402202-DEM1A-20260101.xml", east.as_str()),
        ] {
            zip.add(name, ibis_ooxml::zip::EntryMeta::new(), xml.as_bytes())
                .unwrap();
        }
        let zip = zip.finish().unwrap();
        let tiles = read_tiles(&zip).unwrap();
        let (png, width, height) = raster(&tiles).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(img.get_pixel(width / 4, height / 2).0, [44, 125, 191, 255]);
        assert_ne!(
            img.get_pixel(3 * width / 4, height / 2),
            img.get_pixel(width / 4, height / 2)
        );
        assert!(
            crate::extract::export_svg(Some("zip"), &zip)
                .unwrap()
                .unwrap()
                .contains("data:image/png;base64,")
        );
        let bad = fixture("54402201", "36 140", "37 141", "1424 999", "0 0", "");
        assert!(parse_tile(bad.as_bytes()).is_err());
    }
    #[test]
    fn dem_one_metre_dimensions_preserve_the_last_cell() {
        let xml = fixture(
            "54402201",
            "36 140",
            "36.00833333 140.0125",
            "1124 749",
            "1124 749",
            "地表面,123.25",
        );
        let tile = parse_tile(xml.as_bytes()).unwrap();
        assert_eq!((tile.width, tile.height), (1125, 750));
        assert_eq!(tile.cells.len(), 843_750);
        assert!(matches!(tile.cells[843_748], Cell::Missing));
        assert!(matches!(tile.cells[843_749], Cell::Land(123.25)));
        assert!(report(&[tile.into()]).contains("| 123.25 ～ 123.25 | 843749 |"));
    }
}
