// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Standalone WebAssembly codec plugin for heavy archive, production-image,
//! and medical-image decoders (`.7z`, `.psd`, `.exr`, `.jxl`, DICOM JPEG-LS/JXL).
//!
//! Loaded lazily inside `www/codec-worker.ts` so none of these codecs inflate
//! the main `ibis_office_app.wasm` bundle or PWA precache.

use std::io::Cursor;

use image::{DynamicImage, ImageFormat, ImageReader};

const MAX_INPUT_BYTES: usize = 128 * 1024 * 1024;
const MAX_SIDE: u32 = 8192;
const MAX_PRO_PIXELS: u64 = 32 * 1024 * 1024;
const MAX_DICOM_PIXELS: u64 = 8192 * 8192;

const MAX_ARCHIVE_ENTRIES: usize = 1024;
const MAX_ARCHIVE_ENTRY_BYTES: usize = 64 * 1024 * 1024;
const MAX_ARCHIVE_TOTAL_BYTES: usize = 128 * 1024 * 1024;

fn encode_png(width: u32, height: u32, color: png::ColorType, pixels: &[u8]) -> Result<Vec<u8>, String> {
    let mut info = png::Info::with_size(width, height);
    info.color_type = color;
    let mut output = Vec::new();
    let encoder = png::Encoder::with_info(&mut output, info).map_err(|e| e.to_string())?;
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(pixels).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(output)
}

fn sanitize_rel_path(raw: &str) -> Option<String> {
    let replaced = raw.replace('\\', "/");
    let mut parts = Vec::new();
    for seg in replaced.split('/') {
        let seg = seg.trim_matches('\0');
        if seg.is_empty() || seg == "." || seg == ".." {
            continue;
        }
        if seg.contains(':') {
            continue;
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn is_rec709_exr(header: &exr::meta::header::Header) -> bool {
    use exr::meta::attribute::AttributeValue;
    let attributes = &header.shared_attributes;
    let known_color = attributes
        .other
        .iter()
        .chain(&header.own_attributes.other)
        .all(|(name, value)| {
            if name == "colorInteropID" {
                return matches!(value, AttributeValue::Text(id) if id == "lin_rec709_scene");
            }
            name != "acesImageContainerFlag"
        });
    known_color
        && attributes.chromaticities.as_ref().is_none_or(|c| {
            [
                (c.red, [0.64, 0.33]),
                (c.green, [0.30, 0.60]),
                (c.blue, [0.15, 0.06]),
                (c.white, [0.3127, 0.3290]),
            ]
            .into_iter()
            .all(|(point, [x, y])| (point.0 - x).abs() <= 0.0001 && (point.1 - y).abs() <= 0.0001)
        })
}

/// Decode a saved Photoshop (`.psd`) composite image to PNG bytes.
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn decode_psd_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err("Image exceeds the preview file size limit".into());
    }
    let header = bytes.get(..26).ok_or("Incomplete PSD header")?;
    if &header[..6] != b"8BPS\0\x01" || header[22..26] != [0, 8, 0, 3] {
        return Err("PSD preview requires a version 1, 8-bit RGB image".into());
    }
    let height = u32::from_be_bytes(header[14..18].try_into().unwrap());
    let width = u32::from_be_bytes(header[18..22].try_into().unwrap());
    if width == 0
        || height == 0
        || width > MAX_SIDE
        || height > MAX_SIDE
        || u64::from(width) * u64::from(height) > MAX_PRO_PIXELS
    {
        return Err("PSD dimensions exceed the preview limits".into());
    }
    let missing_composite =
        "PSD has no saved composite image. Enable Maximize Compatibility when saving.";
    let psd = ag_psd::read_psd(
        bytes,
        &ag_psd::psd::ReadOptions {
            skip_layer_image_data: Some(true),
            skip_thumbnail: Some(true),
            skip_linked_files_data: Some(true),
            use_image_data: Some(true),
            total_memory_limit: Some((MAX_PRO_PIXELS * 4) as usize),
            ..Default::default()
        },
    )
    .map_err(|error| format!("Cannot read the saved PSD composite: {error}"))?;
    if psd
        .image_resources
        .and_then(|resources| resources.version_info)
        .is_some_and(|version| !version.has_real_merged_data)
    {
        return Err(missing_composite.into());
    }
    let pixels = psd.image_data.ok_or(missing_composite)?;
    let expected = (pixels.width as usize)
        .checked_mul(pixels.height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or("Invalid PSD composite pixel buffer")?;
    if pixels.data.len() != expected {
        return Err("Invalid PSD composite pixel buffer".into());
    }
    encode_png(pixels.width, pixels.height, png::ColorType::Rgba, &pixels.data)
}

/// Decode a single-part linear Rec.709 OpenEXR (`.exr`) image into little-endian
/// `[width_u32, height_u32, rgba32f_samples...]` bytes so the main WASM editor
/// can adjust EV exposure and alpha preview interactively without re-invoking the worker.
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn decode_exr_rgba32f(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err("Image exceeds the preview file size limit".into());
    }
    let metadata = exr::meta::MetaData::read_from_buffered(Cursor::new(bytes), false)
        .map_err(|error| error.to_string())?;
    let [header] = metadata.headers.as_slice() else {
        return Err("OpenEXR preview requires a single part".into());
    };
    if header.deep {
        return Err("Deep OpenEXR images cannot be previewed".into());
    }
    if !is_rec709_exr(header) {
        return Err("OpenEXR preview supports linear Rec.709 color only".into());
    }
    for size in [
        header.shared_attributes.display_window.size,
        header.layer_size,
    ] {
        if size.0 > MAX_SIDE as usize
            || size.1 > MAX_SIDE as usize
            || (size.0 as u64) * (size.1 as u64) > MAX_PRO_PIXELS
        {
            return Err("OpenEXR image or display window exceeds the preview limits".into());
        }
    }

    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::OpenExr);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_PRO_PIXELS * 16);
    reader.limits(limits);
    let decoded: DynamicImage = reader.decode().map_err(|e| e.to_string())?;
    let rgba32f = decoded.into_rgba32f();
    let width = rgba32f.width();
    let height = rgba32f.height();
    let samples = rgba32f.into_raw();
    let mut out = Vec::with_capacity(8 + samples.len() * 4);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(out)
}

fn decode_jxl_with_limit(bytes: &[u8], max_pixels: u64) -> Result<Vec<u8>, String> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err("JPEG XL file exceeds the preview file size limit".into());
    }
    let image = jxl_oxide::JxlImage::builder()
        .read(Cursor::new(bytes))
        .map_err(|e| format!("Invalid JPEG XL header: {e}"))?;
    let width = image.width();
    let height = image.height();
    if width == 0
        || height == 0
        || width > MAX_SIDE
        || height > MAX_SIDE
        || u64::from(width) * u64::from(height) > max_pixels
    {
        return Err("JPEG XL image exceeds the preview dimensions".into());
    }
    let render = image
        .render_frame(0)
        .map_err(|e| format!("JPEG XL decode failed: {e}"))?;
    let fb = render.image_all_channels();
    let w = fb.width() as u32;
    let h = fb.height() as u32;
    let ch = fb.channels();
    let buf = fb.buf();
    let px_count = (w as usize)
        .checked_mul(h as usize)
        .ok_or("JPEG XL dimensions overflow")?;
    let to_u8 = |v: f32| -> u8 { (v.clamp(0.0, 1.0) * 255.0).round() as u8 };

    match ch {
        1 => {
            if buf.len() < px_count {
                return Err("Short JPEG XL grayscale buffer".into());
            }
            let mut gray = Vec::with_capacity(px_count);
            for &v in buf.iter().take(px_count) {
                gray.push(to_u8(v));
            }
            encode_png(w, h, png::ColorType::Grayscale, &gray)
        }
        2 => {
            if buf.len() < px_count * 2 {
                return Err("Short JPEG XL grayscale-alpha buffer".into());
            }
            let mut ga = Vec::with_capacity(px_count * 2);
            for px in buf.chunks_exact(2).take(px_count) {
                ga.extend_from_slice(&[to_u8(px[0]), to_u8(px[1])]);
            }
            encode_png(w, h, png::ColorType::GrayscaleAlpha, &ga)
        }
        3 => {
            if buf.len() < px_count * 3 {
                return Err("Short JPEG XL RGB buffer".into());
            }
            let mut rgb = Vec::with_capacity(px_count * 3);
            for px in buf.chunks_exact(3).take(px_count) {
                rgb.extend_from_slice(&[to_u8(px[0]), to_u8(px[1]), to_u8(px[2])]);
            }
            encode_png(w, h, png::ColorType::Rgb, &rgb)
        }
        4 => {
            if buf.len() < px_count * 4 {
                return Err("Short JPEG XL RGBA buffer".into());
            }
            let mut rgba = Vec::with_capacity(px_count * 4);
            for px in buf.chunks_exact(4).take(px_count) {
                rgba.extend_from_slice(&[to_u8(px[0]), to_u8(px[1]), to_u8(px[2]), to_u8(px[3])]);
            }
            encode_png(w, h, png::ColorType::Rgba, &rgba)
        }
        other => Err(format!("Unsupported JPEG XL channel count: {other}")),
    }
}

/// Decode a standalone JPEG XL (`.jxl`) image to PNG bytes (32 MP preview limit).
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn decode_jxl_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    decode_jxl_with_limit(bytes, MAX_PRO_PIXELS)
}

/// Decode a DICOM encapsulated JPEG XL frame to PNG bytes (8192x8192 DICOM limit).
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn decode_dicom_jxl_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    decode_jxl_with_limit(bytes, MAX_DICOM_PIXELS)
}

/// Decode a DICOM encapsulated JPEG-LS (`1.2.840.10008.1.2.4.80`/`.81`) frame to PNG bytes.
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn decode_jpegls_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err("JPEG-LS frame exceeds the preview file size limit".into());
    }
    let decoded = jpegls::decode_image(bytes).map_err(|e| format!("JPEG-LS decode failed: {e}"))?;
    if decoded.width == 0
        || decoded.height == 0
        || decoded.width > MAX_SIDE
        || decoded.height > MAX_SIDE
        || u64::from(decoded.width) * u64::from(decoded.height) > MAX_DICOM_PIXELS
    {
        return Err("JPEG-LS image exceeds the preview dimensions".into());
    }
    let px_count = (decoded.width as usize)
        .checked_mul(decoded.height as usize)
        .ok_or("JPEG-LS dimensions overflow")?;
    let shift = decoded.bits_per_sample.saturating_sub(8);
    let to_u8 = |s: u16| -> u8 { (s >> shift).min(255) as u8 };

    match decoded.components {
        1 => {
            if decoded.samples.len() < px_count {
                return Err("Short JPEG-LS grayscale sample buffer".into());
            }
            let mut rgba = Vec::with_capacity(px_count * 4);
            for &s in decoded.samples.iter().take(px_count) {
                let g = to_u8(s);
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
            encode_png(decoded.width, decoded.height, png::ColorType::Rgba, &rgba)
        }
        3 if decoded.samples.len() >= px_count * 3 => {
            let mut rgba = Vec::with_capacity(px_count * 4);
            let r = &decoded.samples[..px_count];
            let g = &decoded.samples[px_count..px_count * 2];
            let b = &decoded.samples[px_count * 2..px_count * 3];
            for i in 0..px_count {
                rgba.extend_from_slice(&[to_u8(r[i]), to_u8(g[i]), to_u8(b[i]), 255]);
            }
            encode_png(decoded.width, decoded.height, png::ColorType::Rgba, &rgba)
        }
        other => Err(format!("Unsupported JPEG-LS component count: {other}")),
    }
}

/// Bounded extraction of a `.7z` archive transcoded into a standard `.zip` buffer
/// for previewing inside the main WASM editor (`MAX_ARCHIVE_ENTRIES = 1024`,
/// `MAX_ARCHIVE_ENTRY_BYTES = 64 MiB`, `MAX_ARCHIVE_TOTAL_BYTES = 128 MiB`).
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn transcode_7z_to_zip(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err("7z archive exceeds the 128 MiB input limit".into());
    }
    let mut cursor = Cursor::new(bytes);
    let mut reader = sevenz_rust2::ArchiveReader::new(&mut cursor, sevenz_rust2::Password::empty())
        .map_err(|e| format!("invalid 7z archive: {e}"))?;
    let mut zip = ibis_ooxml::zip::Writer::new();
    let mut entry_count = 0usize;
    let mut total_bytes = 0usize;
    let mut limit_err: Option<String> = None;

    reader
        .for_each_entries(|entry, r| {
            if entry.is_directory() {
                return Ok(true);
            }
            if entry_count >= MAX_ARCHIVE_ENTRIES {
                limit_err = Some("7z archive exceeds 1024 entries".into());
                return Ok(false);
            }
            let Some(path) = sanitize_rel_path(entry.name()) else {
                return Ok(true);
            };
            if entry.size() > MAX_ARCHIVE_ENTRY_BYTES as u64 {
                limit_err = Some(format!("7z entry {path} exceeds 64 MiB"));
                return Ok(false);
            }
            let mut buf = Vec::with_capacity(entry.size() as usize);
            let mut limited = std::io::Read::take(r, (MAX_ARCHIVE_ENTRY_BYTES as u64) + 1);
            std::io::Read::read_to_end(&mut limited, &mut buf)?;
            if buf.len() > MAX_ARCHIVE_ENTRY_BYTES {
                limit_err = Some(format!("7z entry {path} exceeds 64 MiB"));
                return Ok(false);
            }
            total_bytes = total_bytes.saturating_add(buf.len());
            if total_bytes > MAX_ARCHIVE_TOTAL_BYTES {
                limit_err = Some("7z archive exceeds 128 MiB total extracted size".into());
                return Ok(false);
            }
            if let Err(err) = zip.add(&path, ibis_ooxml::zip::EntryMeta::default(), &buf) {
                limit_err = Some(format!("ZIP transcode error for {path}: {err}"));
                return Ok(false);
            }
            entry_count += 1;
            Ok(true)
        })
        .map_err(|e| format!("7z read error: {e}"))?;

    if let Some(err) = limit_err {
        return Err(err);
    }
    zip.finish().map_err(|e| format!("ZIP finish error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcodes_7z_and_sanitizes_traversal_paths() {
        let mut sevenz = Vec::new();
        {
            let mut writer =
                sevenz_rust2::ArchiveWriter::new(Cursor::new(&mut sevenz)).expect("writer");
            writer
                .push_archive_entry(
                    sevenz_rust2::ArchiveEntry::new_file("../../notes/hello.txt"),
                    Some(Cursor::new(b"hello from 7z".as_slice())),
                )
                .expect("push entry");
            writer.finish().expect("finish 7z");
        }
        let zip_bytes = transcode_7z_to_zip(&sevenz).expect("transcode_7z_to_zip");
        let archive =
            ibis_ooxml::zip::Archive::new(zip_bytes.into()).expect("open zip");
        assert_eq!(archive.entries().len(), 1);
        assert_eq!(archive.entries()[0].name, "notes/hello.txt");
        assert_eq!(
            archive.read(&archive.entries()[0]).unwrap(),
            b"hello from 7z"
        );
    }

    #[test]
    fn decodes_openexr_to_rgba32f_wire_format() {
        let img = image::Rgba32FImage::from_pixel(2, 1, image::Rgba([0.5, 0.25, 0.125, 1.0]));
        let mut exr_bytes = Cursor::new(Vec::new());
        DynamicImage::ImageRgba32F(img)
            .write_to(&mut exr_bytes, ImageFormat::OpenExr)
            .expect("encode exr");
        let raw = decode_exr_rgba32f(exr_bytes.get_ref()).expect("decode_exr_rgba32f");
        assert_eq!(raw.len(), 8 + 2 * 1 * 16);
        assert_eq!(u32::from_le_bytes(raw[0..4].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(raw[4..8].try_into().unwrap()), 1);
        let r0 = f32::from_le_bytes(raw[8..12].try_into().unwrap());
        assert!((r0 - 0.5).abs() < 1e-4);
    }

    #[test]
    fn decodes_saved_psd_composite_to_png() {
        // Minimal valid PSD v1 1x1 8-bit RGB uncompressed composite (compression = 0).
        let mut psd = Vec::new();
        psd.extend_from_slice(b"8BPS");
        psd.extend_from_slice(&1u16.to_be_bytes()); // version 1
        psd.extend_from_slice(&[0u8; 6]); // reserved
        psd.extend_from_slice(&3u16.to_be_bytes()); // 3 channels (RGB)
        psd.extend_from_slice(&1u32.to_be_bytes()); // height = 1
        psd.extend_from_slice(&1u32.to_be_bytes()); // width = 1
        psd.extend_from_slice(&8u16.to_be_bytes()); // depth = 8
        psd.extend_from_slice(&3u16.to_be_bytes()); // color mode = RGB (3)
        psd.extend_from_slice(&0u32.to_be_bytes()); // Color Mode Data length
        psd.extend_from_slice(&0u32.to_be_bytes()); // Image Resources length
        psd.extend_from_slice(&0u32.to_be_bytes()); // Layer and Mask Info length
        psd.extend_from_slice(&0u16.to_be_bytes()); // Image Data compression = Raw (0)
        psd.extend_from_slice(&[42, 128, 250]); // R, G, B planar samples for 1x1

        let png_bytes = decode_psd_png(&psd).expect("decode_psd_png");
        let decoded = image::load_from_memory_with_format(&png_bytes, ImageFormat::Png)
            .expect("decode png")
            .into_rgba8();
        assert_eq!(decoded.dimensions(), (1, 1));
        assert_eq!(decoded.get_pixel(0, 0).0, [42, 128, 250, 255]);
    }

    #[test]
    fn decodes_jpegls_frame_to_png() {
        let mut jls = Vec::new();
        jpegls::encode_image(
            &[10, 80, 160, 240],
            2,
            2,
            1,
            &jpegls::EncodeOptions::default(),
            &mut jls,
        )
        .expect("encode jpegls");
        let png_bytes = decode_jpegls_png(&jls).expect("decode_jpegls_png");
        let decoded = image::load_from_memory_with_format(&png_bytes, ImageFormat::Png)
            .expect("decode png")
            .into_rgba8();
        assert_eq!(decoded.dimensions(), (2, 2));
        assert_eq!(decoded.get_pixel(0, 0).0, [10, 10, 10, 255]);
        assert_eq!(decoded.get_pixel(1, 1).0, [240, 240, 240, 255]);
    }
}
