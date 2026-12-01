// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::{
    collections::BTreeMap,
    fmt::Write,
    io::{Cursor, Read, Seek},
};

use image::{DynamicImage, Rgba, RgbaImage};
use tiff::{
    ColorType,
    decoder::{Decoder, DecodingResult, Limits},
    tags::Tag,
};

type Reader<'a> = Decoder<Cursor<&'a [u8]>>;
const PREVIEW_EDGE: u32 = 512;
const MAX_CHUNK_BYTES: usize = 32 * 1024 * 1024;
const MAX_DECODED_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone)]
pub(super) struct Metadata {
    size: (u32, u32),
    color: ColorType,
    pixel_is_point: bool,
    black_is_zero: bool,
    epsg: Option<u16>,
    vertical_epsg: Option<u16>,
    transform: Option<[f64; 6]>,
    nodata: Option<f64>,
}

impl Metadata {
    pub(super) fn read(tiff: &mut Decoder<impl Read + Seek>) -> Result<Option<Self>, String> {
        let keys = tiff
            .find_tag_unsigned_vec::<u16>(Tag::GeoKeyDirectoryTag)
            .map_err(message)?;
        let matrix = numbers(tiff, Tag::ModelTransformationTag)?;
        let scale = numbers(tiff, Tag::ModelPixelScaleTag)?;
        let tie = numbers(tiff, Tag::ModelTiepointTag)?;
        if keys.is_none() && matrix.is_none() && scale.is_none() && tie.is_none() {
            return Ok(None);
        }
        let keys = keys.as_deref().unwrap_or(&[]);
        let key_count = if keys.is_empty() {
            0
        } else {
            let &[1, 1, 0 | 1, count, ..] = keys else {
                return Err("Invalid GeoTIFF key directory".into());
            };
            if 4 + usize::from(count) * 4 > keys.len() {
                return Err("Truncated GeoTIFF key directory".into());
            }
            usize::from(count)
        };
        let key = |id| {
            keys.get(4..4 + key_count * 4)
                .and_then(|entries| entries.chunks_exact(4).find(|entry| entry[0] == id))
                .and_then(|entry| (entry[1..3] == [0, 1]).then_some(entry[3]))
        };
        let epsg = |id| key(id).filter(|&value| value != 0 && value != 32767);
        let raster_type = key(1025).unwrap_or(1);
        if !matches!(raster_type, 1 | 2) {
            return Err("Unsupported GeoTIFF raster interpretation".into());
        }
        let pixel_is_point = raster_type == 2;
        let mut transform = match (matrix.as_deref(), scale.as_deref(), tie.as_deref()) {
            (Some(m), None, _) if m.len() == 16 && m[12..] == [0.0, 0.0, 0.0, 1.0] => {
                Some([m[3], m[0], m[1], m[7], m[4], m[5]])
            }
            (None, Some([sx, sy, _]), Some([i, j, _, x, y, _, ..])) => {
                Some([x - i * sx, *sx, 0.0, y + j * sy, 0.0, -sy])
            }
            (None, None, _) => None,
            _ => return Err("Unsupported GeoTIFF coordinate transform".into()),
        };
        if let Some([x, a, b, y, d, e]) = transform.as_mut() {
            let det = *a * *e - *b * *d;
            if det == 0.0 || !det.is_finite() {
                return Err("Invalid GeoTIFF coordinate transform".into());
            }
            if pixel_is_point {
                *x -= (*a + *b) / 2.0;
                *y -= (*d + *e) / 2.0;
            }
        }
        let nodata = tiff
            .find_tag(Tag::GdalNodata)
            .map_err(message)?
            .map(|value| {
                value
                    .into_string()
                    .map_err(message)?
                    .trim_matches(char::from(0))
                    .trim()
                    .parse::<f64>()
                    .map_err(|_| "Invalid GeoTIFF NoData value".to_string())
            })
            .transpose()?;
        Ok(Some(Self {
            size: tiff.dimensions().map_err(message)?,
            color: tiff.colortype().map_err(message)?,
            pixel_is_point,
            black_is_zero: tiff
                .find_tag_unsigned::<u16>(Tag::PhotometricInterpretation)
                .map_err(message)?
                == Some(1),
            epsg: if key(1024) == Some(1) || key(3072).is_some() {
                epsg(3072)
            } else {
                epsg(2048)
            },
            vertical_epsg: epsg(4096),
            transform,
            nodata,
        }))
    }

    fn world(&self, column: f64, row: f64) -> Option<(f64, f64)> {
        let [x, a, b, y, d, e] = self.transform?;
        let point = (x + a * column + b * row, y + d * column + e * row);
        (point.0.is_finite() && point.1.is_finite()).then_some(point)
    }

    pub(super) fn is_numeric(&self) -> bool {
        self.black_is_zero && matches!(self.color, ColorType::Gray(bits) if bits >= 8)
    }

    pub(super) fn is_three_band(&self) -> bool {
        self.black_is_zero
            && matches!(
                self.color,
                ColorType::Multiband {
                    bit_depth: 8 | 16,
                    num_samples: 3
                }
            )
    }

    pub(super) fn report(&self, numeric: Option<&NumericPreview>) -> String {
        let (width, height) = self.size;
        let kind = match self.color {
            ColorType::RGB(_) | ColorType::RGBA(_) => "RGB",
            ColorType::Gray(_) => "単バンド",
            _ if self.is_three_band() => "3 バンド（第1〜3バンドをRGB順でプレビュー）",
            _ => "その他",
        };
        let mut markdown =
            format!("# GeoTIFF\n\n- **画像サイズ** {width} × {height}\n- **画素形式** {kind}\n");
        if let Some(code) = self.epsg {
            writeln!(markdown, "- **座標参照系** EPSG:{code}").unwrap();
        } else {
            markdown.push_str("- **座標参照系** EPSG コード未特定\n");
        }
        if let Some(code) = self.vertical_epsg {
            writeln!(markdown, "- **鉛直座標参照系** EPSG:{code}").unwrap();
        }
        let interpretation = if self.pixel_is_point {
            "PixelIsPoint"
        } else {
            "PixelIsArea"
        };
        writeln!(markdown, "- **画素の解釈** {interpretation}").unwrap();
        if let Some(points) = [(0, 0), (width, 0), (0, height), (width, height)]
            .map(|(x, y)| self.world(f64::from(x), f64::from(y)))
            .into_iter()
            .collect::<Option<Vec<_>>>()
        {
            let (mut west, mut south, mut east, mut north) =
                (points[0].0, points[0].1, points[0].0, points[0].1);
            for &(x, y) in &points[1..] {
                west = west.min(x);
                east = east.max(x);
                south = south.min(y);
                north = north.max(y);
            }
            writeln!(markdown, "- **画像範囲 (minX, minY, maxX, maxY)** {west:.10}, {south:.10}, {east:.10}, {north:.10}").unwrap();
        }
        if let Some(nodata) = self.nodata {
            writeln!(markdown, "- **NoData** {nodata}").unwrap();
        }
        if let Some(preview) = numeric {
            self.append_samples(&mut markdown, preview);
        }
        markdown
    }

    fn append_samples(&self, markdown: &mut String, preview: &NumericPreview) {
        let (width, height) = self.size;
        if let Some((low, high)) = preview.range {
            writeln!(markdown, "- **プレビュー標本の値域** {low} ～ {high}").unwrap();
        }
        writeln!(
            markdown,
            "- **プレビュー標本数 / 欠測** {} / {}",
            preview.samples.len(),
            preview.missing
        )
        .unwrap();
        markdown.push_str("\n| 列 | 行 | X | Y | 画素値 |\n| ---: | ---: | ---: | ---: | ---: |\n");
        for (x, y) in [
            (0, 0),
            (preview.width / 2, preview.height / 2),
            (preview.width - 1, preview.height - 1),
        ] {
            let column = source_pixel(x, preview.width, width);
            let row = source_pixel(y, preview.height, height);
            let coordinates = self
                .world(f64::from(column) + 0.5, f64::from(row) + 0.5)
                .map_or_else(|| "— | —".into(), |(x, y)| format!("{x:.10} | {y:.10}"));
            let sample = preview.samples[(y * preview.width + x) as usize]
                .map_or_else(|| "欠測".into(), |value| value.to_string());
            writeln!(markdown, "| {column} | {row} | {coordinates} | {sample} |").unwrap();
        }
    }
}

fn message(error: tiff::TiffError) -> String {
    error.to_string()
}

fn numbers(tiff: &mut Decoder<impl Read + Seek>, tag: Tag) -> Result<Option<Vec<f64>>, String> {
    let values = tiff
        .find_tag(tag)
        .map_err(message)?
        .map(|tag| tag.into_f64_vec().map_err(message))
        .transpose()?;
    if values
        .as_ref()
        .is_some_and(|values| values.iter().any(|v| !v.is_finite()))
    {
        return Err("Non-finite GeoTIFF coordinates".into());
    }
    Ok(values)
}

pub(super) struct NumericPreview {
    width: u32,
    height: u32,
    samples: Vec<Option<f64>>,
    missing: usize,
    range: Option<(f64, f64)>,
}

impl NumericPreview {
    pub(super) fn image(&self) -> DynamicImage {
        let image = RgbaImage::from_fn(self.width, self.height, |x, y| {
            let Some(value) = self.samples[(y * self.width + x) as usize] else {
                return Rgba([0, 0, 0, 0]);
            };
            let (low, high) = self.range.unwrap_or((0.0, 0.0));
            // Halve both terms before subtracting to avoid overflowing even for wide Float64 data.
            let tone = if low == high {
                0.5
            } else {
                (value * 0.5 - low * 0.5) / (high * 0.5 - low * 0.5)
            };
            let tone = (tone * 255.0).round() as u8;
            Rgba([tone, tone, tone, 255])
        });
        DynamicImage::ImageRgba8(image)
    }
}

fn source_pixel(preview: u32, span: u32, source: u32) -> u32 {
    (((2 * u64::from(preview) + 1) * u64::from(source)) / (2 * u64::from(span))) as u32
}

fn preview_size((width, height): (u32, u32)) -> Result<(u32, u32), String> {
    if width == 0 || height == 0 {
        return Err("GeoTIFF raster is empty".into());
    }
    let scale = (f64::from(PREVIEW_EDGE) / f64::from(width.max(height))).min(1.0);
    Ok((
        (f64::from(width) * scale).round().max(1.0) as u32,
        (f64::from(height) * scale).round().max(1.0) as u32,
    ))
}

fn for_each_sampled_pixel(
    tiff: &mut Decoder<impl Read + Seek>,
    metadata: &Metadata,
    (preview_width, preview_height): (u32, u32),
    mut pixel: impl FnMut(usize, &DecodingResult, usize) -> Result<(), String>,
) -> Result<(), String> {
    let (width, height) = metadata.size;
    let channels = usize::from(metadata.color.num_samples());
    let (chunk_width, chunk_height) = tiff.chunk_dimensions();
    if chunk_width == 0 || chunk_height == 0 {
        return Err("GeoTIFF has empty strips or tiles".into());
    }
    let chunks_per_row = width.div_ceil(chunk_width);
    let mut chunks = BTreeMap::<u32, Vec<(usize, usize)>>::new();
    for y in 0..preview_height {
        let row = source_pixel(y, preview_height, height);
        for x in 0..preview_width {
            let col = source_pixel(x, preview_width, width);
            let chunk_col = col / chunk_width;
            let chunk_row = row / chunk_height;
            let index = chunk_row
                .checked_mul(chunks_per_row)
                .and_then(|n| n.checked_add(chunk_col))
                .ok_or("GeoTIFF tile index exceeds the supported range")?;
            let actual_width = (width - chunk_col * chunk_width).min(chunk_width);
            let offset = u64::from(row % chunk_height) * u64::from(actual_width)
                + u64::from(col % chunk_width);
            let offset =
                usize::try_from(offset).map_err(|_| "GeoTIFF strip or tile is too large")?;
            chunks
                .entry(index)
                .or_default()
                .push(((y * preview_width + x) as usize, offset));
        }
    }

    if chunks.len() > 16_384 {
        return Err("GeoTIFF numeric preview requires too many strips or tiles".into());
    }
    let mut total_bytes = 0;
    for (index, positions) in chunks {
        let count = u64::from((width - index % chunks_per_row * chunk_width).min(chunk_width))
            * u64::from((height - index / chunks_per_row * chunk_height).min(chunk_height));
        let bits = metadata.color.bit_depth();
        let bytes = count
            .checked_mul(u64::from(bits.div_ceil(8)) * channels as u64)
            .and_then(|value| usize::try_from(value).ok())
            .ok_or("GeoTIFF strip or tile is too large")?;
        if bytes > MAX_CHUNK_BYTES || bytes > MAX_DECODED_BYTES - total_bytes {
            return Err(
                "GeoTIFF numeric preview exceeds the bounded strip/tile decoding budget".into(),
            );
        }
        total_bytes += bytes;
        let decoded = tiff.read_chunk(index).map_err(message)?;
        for (target, offset) in positions {
            let offset = offset
                .checked_mul(channels)
                .ok_or("GeoTIFF tile sample index is too large")?;
            pixel(target, &decoded, offset)?;
        }
    }
    Ok(())
}

pub(super) fn numeric_preview(
    tiff: &mut Decoder<impl Read + Seek>,
    metadata: &Metadata,
) -> Result<NumericPreview, String> {
    let (preview_width, preview_height) = preview_size(metadata.size)?;
    let mut samples = vec![None; (preview_width * preview_height) as usize];
    for_each_sampled_pixel(
        tiff,
        metadata,
        (preview_width, preview_height),
        |target, decoded, offset| {
            let value = sample(decoded, offset)
                .ok_or("Unsupported or truncated GeoTIFF numeric samples")?;
            let nodata = metadata.nodata.map(|nodata| match decoded {
                DecodingResult::F32(_) => f64::from(nodata as f32),
                _ => nodata,
            });
            if value.is_finite() && Some(value) != nodata {
                samples[target] = Some(value);
            }
            Ok(())
        },
    )?;
    let mut missing = 0;
    let mut range: Option<(f64, f64)> = None;
    for value in &samples {
        if let Some(&value) = value.as_ref() {
            range = Some(range.map_or((value, value), |(low, high)| {
                (low.min(value), high.max(value))
            }));
        } else {
            missing += 1;
        }
    }
    Ok(NumericPreview {
        width: preview_width,
        height: preview_height,
        samples,
        missing,
        range,
    })
}

pub(super) fn three_band_preview(
    tiff: &mut Decoder<impl Read + Seek>,
    metadata: &Metadata,
) -> Result<DynamicImage, String> {
    if tiff
        .find_tag_unsigned::<u16>(Tag::PlanarConfiguration)
        .map_err(message)?
        .unwrap_or(1)
        != 1
    {
        return Err("GeoTIFF three-band preview requires interleaved samples".into());
    }
    let (width, height) = preview_size(metadata.size)?;
    let mut pixels = vec![None; (width * height) as usize];
    let mut max_sample = 0u16;
    for_each_sampled_pixel(
        tiff,
        metadata,
        (width, height),
        |target, decoded, offset| {
            let range = offset..offset + 3;
            let samples = match decoded {
                DecodingResult::U8(values) => {
                    <[u8; 3]>::try_from(values.get(range).unwrap_or_default())
                        .ok()
                        .map(|samples| samples.map(u16::from))
                }
                DecodingResult::U16(values) => {
                    <[u16; 3]>::try_from(values.get(range).unwrap_or_default()).ok()
                }
                _ => None,
            }
            .ok_or("GeoTIFF three-band preview requires unsigned 8-bit or 16-bit samples")?;
            if samples
                .iter()
                .all(|&v| Some(f64::from(v)) != metadata.nodata)
            {
                max_sample = max_sample.max(*samples.iter().max().unwrap());
                pixels[target] = Some(samples);
            }
            Ok(())
        },
    )?;
    let render = |value: u16| {
        if max_sample <= 255 {
            value as u8
        } else {
            (value / 257) as u8
        }
    };
    Ok(DynamicImage::ImageRgba8(RgbaImage::from_fn(
        width,
        height,
        |x, y| match pixels[(y * width + x) as usize] {
            Some(values) => {
                let [r, g, b] = values.map(render);
                Rgba([r, g, b, 255])
            }
            None => Rgba([0, 0, 0, 0]),
        },
    )))
}

fn sample(data: &DecodingResult, offset: usize) -> Option<f64> {
    Some(match data {
        DecodingResult::U8(v) => f64::from(*v.get(offset)?),
        DecodingResult::U16(v) => f64::from(*v.get(offset)?),
        DecodingResult::U32(v) => f64::from(*v.get(offset)?),
        DecodingResult::I8(v) => f64::from(*v.get(offset)?),
        DecodingResult::I16(v) => f64::from(*v.get(offset)?),
        DecodingResult::I32(v) => f64::from(*v.get(offset)?),
        DecodingResult::F32(v) => f64::from(*v.get(offset)?),
        DecodingResult::F64(v) => *v.get(offset)?,
        _ => return None,
    })
}

pub(crate) fn extract(bytes: &[u8]) -> Result<Option<String>, String> {
    if !matches!(
        bytes.get(..4),
        Some(b"II*\0" | b"MM\0*" | b"II+\0" | b"MM\0+")
    ) {
        return Ok(None);
    }
    let mut tiff = decoder(bytes)?;
    let Some(metadata) = Metadata::read(&mut tiff)? else {
        return Ok(None);
    };
    let numeric = metadata
        .is_numeric()
        .then(|| numeric_preview(&mut tiff, &metadata))
        .transpose()?;
    Ok(Some(metadata.report(numeric.as_ref())))
}

pub(super) fn decoder(bytes: &[u8]) -> Result<Reader<'_>, String> {
    open_decoder(Cursor::new(bytes))
}

fn open_decoder<R: Read + Seek>(reader: R) -> Result<Decoder<R>, String> {
    let mut limits = Limits::default();
    limits.decoding_buffer_size = MAX_CHUNK_BYTES;
    limits.intermediate_buffer_size = MAX_CHUNK_BYTES;
    Ok(Decoder::new(reader).map_err(message)?.with_limits(limits))
}

/// Decode an overview from a seekable GeoTIFF while retaining its base image georeference.
pub(super) fn preview_reader(reader: impl Read + Seek) -> Result<String, String> {
    let mut tiff = open_decoder(reader)?;
    let base = Metadata::read(&mut tiff)?.ok_or("The file has no GeoTIFF tags")?;
    let mut best_index = 0;
    let mut best_size = base.size;
    let score = |(w, h): (u32, u32)| {
        let edge = w.max(h);
        (edge.abs_diff(PREVIEW_EDGE), edge)
    };
    for index in 1..=16 {
        if !tiff.more_images() {
            break;
        }
        tiff.next_image().map_err(message)?;
        let flags = tiff
            .find_tag_unsigned::<u32>(Tag::NewSubfileType)
            .map_err(message)?
            .unwrap_or(0);
        let size = tiff.dimensions().map_err(message)?;
        if flags & 0b101 == 1
            && size.0 > 0
            && size.1 > 0
            && size.0 < base.size.0
            && size.1 < base.size.1
            && tiff.colortype().map_err(message)? == base.color
            && score(size) < score(best_size)
        {
            best_index = index;
            best_size = size;
        }
    }
    tiff.seek_to_image(best_index).map_err(message)?;
    let mut selected = base.clone();
    if best_index != 0 {
        let x_scale = f64::from(base.size.0) / f64::from(best_size.0);
        let y_scale = f64::from(base.size.1) / f64::from(best_size.1);
        if let Some([_, a, b, _, d, e]) = selected.transform.as_mut() {
            *a *= x_scale;
            *d *= x_scale;
            *b *= y_scale;
            *e *= y_scale;
        }
        selected.size = best_size;
    }
    let mut report = base.report(None);
    if best_index != 0 {
        writeln!(
            report,
            "- **使用した縮小画像** {} × {}",
            best_size.0, best_size.1
        )
        .unwrap();
    }
    let image = if selected.is_numeric() {
        let numeric = numeric_preview(&mut tiff, &selected)?;
        selected.append_samples(&mut report, &numeric);
        numeric.image()
    } else if selected.is_three_band() || matches!(selected.color, ColorType::RGB(8 | 16)) {
        three_band_preview(&mut tiff, &selected)?
    } else {
        return Err("Remote GeoTIFF preview requires a supported grayscale or RGB raster".into());
    };
    let png = crate::markdown::encode_base64(&super::encode_png(image)?);
    Ok(format!(
        "![GeoTIFF プレビュー](data:image/png;base64,{png})\n\n{report}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiff::encoder::{
        TiffEncoder,
        colortype::{GrayI16, RGB8, RGB16},
    };

    #[test]
    fn point_cells_keep_signed_samples_and_mask_nodata() {
        let mut file = Cursor::new(Vec::new());
        let mut encoder = TiffEncoder::new(&mut file).unwrap();
        let mut image = encoder.new_image::<GrayI16>(3, 2).unwrap();
        let tags = image.encoder();
        tags.write_tag(
            Tag::GeoKeyDirectoryTag,
            &[
                1u16, 1, 1, 3, 1024, 0, 1, 2, 1025, 0, 1, 2, 2048, 0, 1, 4326,
            ][..],
        )
        .unwrap();
        tags.write_tag(Tag::ModelPixelScaleTag, &[0.1f64, 0.2, 0.0][..])
            .unwrap();
        tags.write_tag(
            Tag::ModelTiepointTag,
            &[1.0f64, 1.0, 0.0, 140.1, 35.0, 0.0][..],
        )
        .unwrap();
        tags.write_tag(Tag::GdalNodata, "-9999").unwrap();
        image.write_data(&[-12, 0, 8, 32, 42, -9999]).unwrap();
        let bytes = file.into_inner();
        let extracted = crate::extract::extract_to_markdown(Some("tif"), &bytes).unwrap();
        assert_eq!(extracted.format, "geotiff");
        let md = extracted.markdown;
        for needle in [
            "EPSG:4326",
            "PixelIsPoint",
            "139.9500000000, 34.9000000000, 140.2500000000, 35.3000000000",
            "| 0 | 0 | 140.0000000000 | 35.2000000000 | -12 |",
            "| 2 | 1 | 140.2000000000 | 35.0000000000 | 欠測 |",
        ] {
            assert!(md.contains(needle), "{needle} absent from {md}");
        }
        let mut tiff = decoder(&bytes).unwrap();
        let meta = Metadata::read(&mut tiff).unwrap().unwrap();
        let preview = numeric_preview(&mut tiff, &meta).unwrap();
        assert_eq!(
            preview.samples,
            [
                Some(-12.0),
                Some(0.0),
                Some(8.0),
                Some(32.0),
                Some(42.0),
                None
            ]
        );
        assert_eq!(preview.image().into_rgba8().get_pixel(2, 1).0, [0, 0, 0, 0]);
        assert!(
            crate::production_image::open(Some("tif"), &bytes)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn projected_rgb_affine_bounds_use_all_four_corners() {
        let mut file = Cursor::new(Vec::new());
        let mut encoder = TiffEncoder::new(&mut file).unwrap();
        let mut image = encoder.new_image::<RGB8>(2, 2).unwrap();
        let tags = image.encoder();
        tags.write_tag(
            Tag::GeoKeyDirectoryTag,
            &[1u16, 1, 0, 2, 1024, 0, 1, 1, 3072, 0, 1, 6677][..],
        )
        .unwrap();
        tags.write_tag(
            Tag::ModelTransformationTag,
            &[
                3.0f64, -2.0, 0.0, 100.0, 1.0, -4.0, 0.0, 200.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0,
                1.0,
            ][..],
        )
        .unwrap();
        image.write_data(&[128; 12]).unwrap();
        let bytes = file.into_inner();
        let report = extract(&bytes).unwrap().unwrap();
        assert!(report.contains("EPSG:6677"));
        assert!(report.contains("画素形式** RGB"));
        assert!(report.contains("96.0000000000, 192.0000000000, 106.0000000000, 202.0000000000"));
        assert!(
            crate::production_image::open(Some("tiff"), &bytes)
                .unwrap()
                .is_some()
        );
    }
    #[test]
    fn previews_three_band_orthophotos_with_unspecified_extra_channels() {
        let mut file = Cursor::new(Vec::new());
        let mut encoder = TiffEncoder::new(&mut file).unwrap();
        let mut image = encoder.new_image::<RGB16>(2, 1).unwrap();
        let tags = image.encoder();
        tags.write_tag(
            Tag::GeoKeyDirectoryTag,
            &[1u16, 1, 0, 1, 2048, 0, 1, 4326][..],
        )
        .unwrap();
        tags.write_tag(Tag::PhotometricInterpretation, 1u16)
            .unwrap();
        tags.write_tag(Tag::ExtraSamples, &[0u16, 0][..]).unwrap();
        tags.write_tag(Tag::GdalNodata, "256").unwrap();
        image.write_data(&[121, 52, 201, 256, 256, 256]).unwrap();
        let bytes = file.into_inner();
        let mut tiff = decoder(&bytes).unwrap();
        let metadata = Metadata::read(&mut tiff).unwrap().unwrap();
        assert!(metadata.is_three_band());
        let image = three_band_preview(&mut tiff, &metadata)
            .unwrap()
            .into_rgba8();
        assert_eq!(image.get_pixel(0, 0).0, [121, 52, 201, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [0, 0, 0, 0]);
        assert!(
            crate::production_image::open(Some("tif"), &bytes)
                .unwrap()
                .is_some()
        );
    }
    #[test]
    fn seekable_preview_selects_the_overview_and_preserves_base_bounds() {
        let mut file = Cursor::new(Vec::new());
        let mut encoder = TiffEncoder::new(&mut file).unwrap();
        let mut base = encoder.new_image::<GrayI16>(2048, 1024).unwrap();
        let tags = base.encoder();
        tags.write_tag(
            Tag::GeoKeyDirectoryTag,
            &[1u16, 1, 1, 1, 2048, 0, 1, 4326][..],
        )
        .unwrap();
        tags.write_tag(Tag::ModelPixelScaleTag, &[0.001f64, 0.001, 0.0][..])
            .unwrap();
        tags.write_tag(
            Tag::ModelTiepointTag,
            &[0.0f64, 0.0, 0.0, 140.0, 36.0, 0.0][..],
        )
        .unwrap();
        base.write_data(&vec![1; 2048 * 1024]).unwrap();
        let mut small = encoder.new_image::<GrayI16>(512, 256).unwrap();
        small
            .encoder()
            .write_tag(Tag::NewSubfileType, 1u32)
            .unwrap();
        small.write_data(&vec![-20; 512 * 256]).unwrap();
        let report = preview_reader(Cursor::new(file.into_inner())).unwrap();
        assert!(report.contains("画像サイズ** 2048 × 1024"));
        assert!(report.contains("使用した縮小画像** 512 × 256"));
        assert!(report.contains("140.0000000000, 34.9760000000, 142.0480000000, 36.0000000000"));
        assert!(report.contains("| 0 | 0 | 140.0020000000 | 35.9980000000 | -20 |"));
    }
}
