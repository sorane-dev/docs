// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Commercial-print PDF/X (ISO 15930: PDF/X-1a:2001, PDF/X-3:2002, PDF/X-4, PDF/X-4p),
//! CMYK/ICC color management via `moxcms`, and hybrid CPU transparency flattening.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{PaintRecord, Rgba};
use ibis_doc_model::{CmykConverter, OpenCmykConverter, Rgb};
pub use ibis_pdf::PdfXStandard;
use krilla::image::{BitsPerComponent, CustomImage, Image, ImageColorspace};
use moxcms::{ColorProfile, DataColorSpace, Layout, RenderingIntent, TransformExecutor, TransformOptions};

use crate::pdf_vector::PendingPage;

/// Millimetres to PDF points (`72 / 25.4`).
pub(crate) const PT_PER_MM: f32 = 72.0 / 25.4;

/// How transparency is handled during PDF/X export.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TransparencyMode {
    /// Keep transparency when the target standard permits it (PDF/X-4, PDF/X-4p);
    /// automatically flatten for standards that prohibit transparency (PDF/X-1a, PDF/X-3).
    #[default]
    Auto,
    /// Explicitly flatten pages containing transparency to high-DPI opaque rasters.
    Flatten,
    /// Keep transparency without flattening (fails preflight on PDF/X-1a/X-3 unless `error_on_fault` is false).
    Keep,
}

/// Configuration for PDF/X and CMYK/ICC export.
#[derive(Clone, Debug)]
pub struct PdfXOptions {
    pub standard: PdfXStandard,
    /// Explicit path to a CMYK `.icc`/`.icm` profile. If `None`, searches OS ICC directories
    /// and falls back to the built-in ICC v2 CMYK profile.
    pub icc_profile_path: Option<PathBuf>,
    /// OutputConditionIdentifier (e.g. `"JC200103"`, `"FOGRA39"`).
    pub output_condition_identifier: Option<String>,
    /// Human-readable OutputCondition description.
    pub output_condition: Option<String>,
    /// Registry URL (default `"http://www.color.org"`).
    pub registry_name: Option<String>,
    /// External ICC profile URL for PDF/X-4p (`/DestOutputProfileRef /URLs`).
    pub external_icc_url: Option<String>,
    /// Override whether to embed the ICC profile in `/OutputIntent` for PDF/X-1a and PDF/X-3.
    /// PDF/X-4 always embeds; PDF/X-4p always writes `/DestOutputProfileRef`.
    pub embed_output_intent: Option<bool>,
    /// Bleed margin in millimetres on each side (0.0 means TrimBox == MediaBox).
    pub bleed_mm: f32,
    /// Transparency handling policy.
    pub transparency: TransparencyMode,
    /// Resolution (DPI) used when flattening transparent pages to opaque rasters (default 300).
    pub flatten_dpi: u32,
    /// When `true` (default), fail export if post-write PDF/X preflight detects violations.
    /// When `false`, emit warnings to stderr and still write the PDF.
    pub error_on_fault: bool,
    /// Convert all colors/images to CMYK even for standards that allow RGB (X-3/X-4/X-4p).
    /// Always `true` for PDF/X-1a.
    pub force_cmyk: bool,
}

impl PdfXOptions {
    pub fn new(standard: PdfXStandard) -> Self {
        Self {
            standard,
            icc_profile_path: None,
            output_condition_identifier: None,
            output_condition: None,
            registry_name: None,
            external_icc_url: None,
            embed_output_intent: None,
            bleed_mm: 0.0,
            transparency: TransparencyMode::Auto,
            flatten_dpi: 300,
            error_on_fault: true,
            force_cmyk: matches!(standard, PdfXStandard::X1a2001),
        }
    }

    pub fn should_flatten_transparency(&self) -> bool {
        match self.transparency {
            TransparencyMode::Auto => !self.standard.allows_transparency(),
            TransparencyMode::Flatten => true,
            TransparencyMode::Keep => false,
        }
    }

    pub fn uses_cmyk_output(&self) -> bool {
        self.force_cmyk || !self.standard.allows_rgb()
    }

    pub fn bleed_pt(&self) -> f32 {
        (self.bleed_mm.max(0.0)) * PT_PER_MM
    }
}

/// Resolved CMYK ICC profile + fast `moxcms` sRGB→CMYK converter shared across pages.
#[derive(Clone)]
pub(crate) struct ResolvedCmykProfile {
    pub icc_bytes: Vec<u8>,
    pub description: String,
    pub output_condition_identifier: String,
    pub registry_name: String,
    to_cmyk_u8: Option<Arc<dyn TransformExecutor<u8> + Send + Sync>>,
}

impl ResolvedCmykProfile {
    /// Load and validate a CMYK ICC profile from `opts`, falling back to OS ICC profiles
    /// or the built-in ICC v2 CMYK profile when none is specified.
    pub fn resolve(opts: &PdfXOptions) -> Result<Self, String> {
        let (icc_bytes, default_desc) = if let Some(path) = &opts.icc_profile_path {
            let bytes = std::fs::read(path)
                .map_err(|e| format!("cannot read ICC profile {}: {e}", path.display()))?;
            let fname = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Custom CMYK".into());
            (bytes, fname)
        } else if let Some((bytes, name)) = find_system_cmyk_icc() {
            (bytes, name)
        } else {
            (
                build_fallback_cmyk_icc(),
                "Sorane Built-in CMYK (sRGB Press Approximation)".into(),
            )
        };

        let profile = ColorProfile::new_from_slice(&icc_bytes)
            .map_err(|e| format!("invalid ICC profile: {e:?}"))?;
        if profile.color_space != DataColorSpace::Cmyk {
            return Err("ICC profile must be a 4-channel CMYK profile".into());
        }
        if krilla::icc::ICCProfile::<4>::new(&icc_bytes).is_none() {
            return Err("ICC profile header is not recognized as a 4-channel CMYK profile".into());
        }

        let srgb = ColorProfile::new_srgb();
        let tx_opts = TransformOptions {
            rendering_intent: RenderingIntent::RelativeColorimetric,
            ..Default::default()
        };
        let to_cmyk_u8 = srgb
            .create_transform_8bit(Layout::Rgb, &profile, Layout::Rgba, tx_opts)
            .ok();

        let description = opts
            .output_condition
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| icc_description(&icc_bytes))
            .unwrap_or(default_desc);
        let output_condition_identifier = opts
            .output_condition_identifier
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| infer_output_condition_id(&description));
        let registry_name = opts
            .registry_name
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "http://www.color.org".into());

        Ok(Self {
            icc_bytes,
            description,
            output_condition_identifier,
            registry_name,
            to_cmyk_u8,
        })
    }

    /// Convert a single sRGB triple to 8-bit CMYK (`0..=255` each).
    ///
    /// Preserves pure paper white (`(255,255,255) -> (0,0,0,0)`), pure K-only black
    /// (`(0,0,0) -> (0,0,0,255)`), and optionally neutral gray text/lines as K-only ink
    /// so black/gray typography never prints as 4-color rich black.
    pub fn rgb_to_cmyk_u8(&self, r: u8, g: u8, b: u8, preserve_neutral_k: bool) -> [u8; 4] {
        if r == 255 && g == 255 && b == 255 {
            return [0, 0, 0, 0];
        }
        if r == 0 && g == 0 && b == 0 {
            return [0, 0, 0, 255];
        }
        if preserve_neutral_k && r == g && g == b {
            return [0, 0, 0, 255 - r];
        }
        if let Some(tx) = &self.to_cmyk_u8 {
            let src = [r, g, b];
            let mut dst = [0u8; 4];
            if tx.transform(&src, &mut dst).is_ok() {
                return dst;
            }
        }
        let cmyk = OpenCmykConverter.to_cmyk(Rgb::from_rgb(r, g, b));
        let f = cmyk.fractions();
        [
            (f[0].clamp(0.0, 1.0) * 255.0).round() as u8,
            (f[1].clamp(0.0, 1.0) * 255.0).round() as u8,
            (f[2].clamp(0.0, 1.0) * 255.0).round() as u8,
            (f[3].clamp(0.0, 1.0) * 255.0).round() as u8,
        ]
    }

    /// Convert an opaque RGB8 buffer (`3 * n` bytes) to a CMYK8 buffer (`4 * n` bytes).
    ///
    /// Uses pure paper-white / pure-black fast paths plus run-length and direct-mapped caching
    /// over [`Self::rgb_to_cmyk_u8`] so large flattened pages convert in milliseconds while
    /// producing bit-identical ICC-transformed CMYK values.
    pub fn rgb_buffer_to_cmyk(&self, rgb: &[u8]) -> Vec<u8> {
        let pixels = rgb.len() / 3;
        let mut cmyk = vec![0u8; pixels * 4];
        const CACHE_SIZE: usize = 4096;
        const CACHE_MASK: usize = CACHE_SIZE - 1;
        // Sentinel `u32::MAX` marks an empty slot (valid RGB keys only use bits 0..24).
        let mut cache: Vec<(u32, [u8; 4])> = vec![(u32::MAX, [0; 4]); CACHE_SIZE];
        let mut last_key = 0x00FF_FFFFu32;
        let mut last_val = [0u8, 0, 0, 0];

        for (src, dst) in rgb.chunks_exact(3).zip(cmyk.chunks_exact_mut(4)) {
            let r = src[0];
            let g = src[1];
            let b = src[2];
            let key = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
            if key == last_key {
                dst.copy_from_slice(&last_val);
                continue;
            }
            let val = if key == 0x00FF_FFFF {
                [0, 0, 0, 0]
            } else if key == 0 {
                [0, 0, 0, 255]
            } else {
                let slot = ((key.wrapping_mul(0x9E37_79B1)) >> 20) as usize & CACHE_MASK;
                let entry = cache[slot];
                if entry.0 == key {
                    entry.1
                } else {
                    let converted = self.rgb_to_cmyk_u8(r, g, b, false);
                    cache[slot] = (key, converted);
                    converted
                }
            };
            last_key = key;
            last_val = val;
            dst.copy_from_slice(&val);
        }
        cmyk
    }

    /// Convert an RGBA8 buffer to CMYK8 plus an optional alpha channel.
    /// When `flatten_over_white` is true, semi-transparent pixels are composited onto white and
    /// `None` is returned for the alpha channel (producing a transparency-free PDF Image XObject).
    pub fn rgba_to_cmyk_image(
        &self,
        rgba: &[u8],
        w: u32,
        h: u32,
        flatten_over_white: bool,
    ) -> Result<Image, String> {
        let count = (w as usize) * (h as usize);
        let mut rgb = Vec::with_capacity(count * 3);
        let mut alpha = Vec::with_capacity(count);
        let mut has_transparency = false;
        for px in rgba.chunks_exact(4) {
            let [r, g, b, a] = [px[0], px[1], px[2], px[3]];
            if a < 255 {
                has_transparency = true;
            }
            if flatten_over_white && a < 255 {
                let al = a as u16;
                let inv = 255 - al;
                rgb.push(((r as u16 * al + 255 * inv) / 255) as u8);
                rgb.push(((g as u16 * al + 255 * inv) / 255) as u8);
                rgb.push(((b as u16 * al + 255 * inv) / 255) as u8);
            } else {
                rgb.extend_from_slice(&[r, g, b]);
                alpha.push(a);
            }
        }
        let cmyk = self.rgb_buffer_to_cmyk(&rgb);
        let alpha_opt = (!flatten_over_white && has_transparency).then_some(alpha);
        cmyk_custom_image(cmyk, alpha_opt, w, h)
    }
}

/// Build an opaque or alpha-masked `DeviceCMYK` krilla [`Image`].
pub(crate) fn cmyk_custom_image(
    cmyk: Vec<u8>,
    alpha: Option<Vec<u8>>,
    width: u32,
    height: u32,
) -> Result<Image, String> {
    let custom = RawCustomImage::new(cmyk, alpha, width, height, ImageColorspace::Cmyk);
    Image::from_custom(custom, true)
}

/// Build an opaque `DeviceRGB` krilla [`Image`] with no `/SMask` (for flattened PDF/X-3 pages).
pub(crate) fn opaque_rgb_custom_image(rgb: Vec<u8>, width: u32, height: u32) -> Result<Image, String> {
    let custom = RawCustomImage::new(rgb, None, width, height, ImageColorspace::Rgb);
    Image::from_custom(custom, true)
}

#[derive(Clone)]
struct RawCustomImage {
    color: Arc<Vec<u8>>,
    alpha: Option<Arc<Vec<u8>>>,
    width: u32,
    height: u32,
    color_space: ImageColorspace,
    digest: u64,
}

impl RawCustomImage {
    fn new(
        color: Vec<u8>,
        alpha: Option<Vec<u8>>,
        width: u32,
        height: u32,
        color_space: ImageColorspace,
    ) -> Self {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        width.hash(&mut hasher);
        height.hash(&mut hasher);
        (color_space as u8).hash(&mut hasher);
        color.hash(&mut hasher);
        if let Some(a) = &alpha {
            a.hash(&mut hasher);
        }
        let digest = hasher.finish();
        Self {
            color: Arc::new(color),
            alpha: alpha.map(Arc::new),
            width,
            height,
            color_space,
            digest,
        }
    }
}

impl Hash for RawCustomImage {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.digest.hash(state);
    }
}

impl CustomImage for RawCustomImage {
    fn color_channel(&self) -> &[u8] {
        &self.color
    }
    fn alpha_channel(&self) -> Option<&[u8]> {
        self.alpha.as_deref().map(Vec::as_slice)
    }
    fn bits_per_component(&self) -> BitsPerComponent {
        BitsPerComponent::Eight
    }
    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    fn icc_profile(&self) -> Option<&[u8]> {
        None
    }
    fn color_space(&self) -> ImageColorspace {
        self.color_space
    }
}

/// Inspect a collected [`PendingPage`]'s `PaintRecord`s to determine whether it contains
/// any live transparency (semi-transparent fills/strokes/text/gradients, shadows, or images with alpha).
pub(crate) fn page_has_transparency(page: &PendingPage) -> bool {
    let is_semi = |a: f32| a > 0.001 && a < 0.999;
    let bg_semi = |bg: &gpui_kit::Background| {
        if let Some(c) = bg.as_solid() {
            return is_semi(Rgba::from(c).a);
        }
        if let Some((_, stops)) = bg.as_linear_gradient() {
            return stops.iter().any(|s| is_semi(Rgba::from(s.color).a));
        }
        false
    };
    for layer in &page.layers {
        for record in &layer.records {
            match record {
                PaintRecord::Shadow { .. } => return true,
                PaintRecord::Quad {
                    background,
                    border_color,
                    border_widths,
                    ..
                } => {
                    if bg_semi(background) {
                        return true;
                    }
                    let has_border = f32::from(border_widths.top) > 0.0
                        || f32::from(border_widths.right) > 0.0
                        || f32::from(border_widths.bottom) > 0.0
                        || f32::from(border_widths.left) > 0.0;
                    if has_border && is_semi(Rgba::from(*border_color).a) {
                        return true;
                    }
                }
                PaintRecord::Path { color, .. } => {
                    if bg_semi(color) {
                        return true;
                    }
                }
                PaintRecord::Glyph { color, .. } | PaintRecord::Line { color, .. } => {
                    if is_semi(Rgba::from(*color).a) {
                        return true;
                    }
                }
                PaintRecord::Image {
                    image,
                    frame_index,
                    opacity,
                    ..
                } => {
                    if is_semi(*opacity) {
                        return true;
                    }
                    if let Some(pixels) = image.pixels(*frame_index)
                        && pixels.chunks_exact(4).any(|p| p[3] < 255)
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Compute raster dimensions `(width_px, height_px)` for flattening a page of `page_pt` points
/// at `dpi`, bounded so memory stays reasonable even on poster-sized slides.
pub(crate) fn flatten_pixel_size(page_pt: (f32, f32), dpi: u32) -> (u32, u32) {
    const MAX_EDGE: f64 = 4096.0;
    let dpi = dpi.clamp(72, 600) as f64;
    let mut w = (page_pt.0.max(1.0) as f64 / 72.0 * dpi).round().max(1.0);
    let mut h = (page_pt.1.max(1.0) as f64 / 72.0 * dpi).round().max(1.0);
    if w > MAX_EDGE || h > MAX_EDGE {
        let scale = MAX_EDGE / w.max(h);
        w = (w * scale).round().max(1.0);
        h = (h * scale).round().max(1.0);
    }
    (w as u32, h as u32)
}

fn find_system_cmyk_icc() -> Option<(Vec<u8>, String)> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::var_os("IBIS_ICC_DIR").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(dir));
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/System/Library/ColorSync/Profiles"));
        dirs.push(PathBuf::from("/Library/ColorSync/Profiles"));
    }
    #[cfg(windows)]
    {
        let windir = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        dirs.push(windir.join("System32\\spool\\drivers\\color"));
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        dirs.push(PathBuf::from("/usr/share/color/icc"));
        dirs.push(PathBuf::from("/usr/local/share/color/icc"));
    }
    // Prefer JapanColor or FOGRA/ISO coated profiles when present.
    let mut candidates: Vec<(i32, PathBuf)> = Vec::new();
    for dir in dirs {
        collect_icc_files(&dir, &mut candidates, 0);
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for (_, path) in candidates {
        let Ok(bytes) = std::fs::read(&path) else { continue };
        let Ok(prof) = ColorProfile::new_from_slice(&bytes) else { continue };
        if prof.color_space == DataColorSpace::Cmyk && krilla::icc::ICCProfile::<4>::new(&bytes).is_some() {
            let name = icc_description(&bytes).unwrap_or_else(|| {
                path.file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "System CMYK".into())
            });
            return Some((bytes, name));
        }
    }
    None
}

fn collect_icc_files(dir: &Path, out: &mut Vec<(i32, PathBuf)>, depth: usize) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_icc_files(&path, out, depth + 1);
            continue;
        }
        let is_icc = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("icc") || e.eq_ignore_ascii_case("icm"));
        if !is_icc {
            continue;
        }
        let lower = path
            .file_name()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let rank = if lower.contains("japancolor2001coated") || lower.contains("japancolor") {
            100
        } else if lower.contains("fogra39") || lower.contains("isocoated") || lower.contains("pso_coated") {
            80
        } else if lower.contains("swop") || lower.contains("gracol") {
            60
        } else if lower.contains("cmyk") {
            40
        } else {
            10
        };
        out.push((rank, path));
    }
}

fn infer_output_condition_id(desc: &str) -> String {
    let lower = desc.to_ascii_lowercase();
    if lower.contains("japan color 2001 coated") || lower.contains("japancolor2001coated") {
        "JC200103".into()
    } else if lower.contains("japan color 2011 coated") {
        "JC201103".into()
    } else if lower.contains("fogra39") || lower.contains("iso coated v2") {
        "FOGRA39".into()
    } else if lower.contains("fogra51") {
        "FOGRA51".into()
    } else if lower.contains("swop") {
        "CGATS TR 001".into()
    } else {
        "Custom CMYK".into()
    }
}

fn icc_description(bytes: &[u8]) -> Option<String> {
    let be32 = |at: usize| {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let count = be32(128)?;
    for i in 0..count.min(200) {
        let at = 132 + i * 12;
        if bytes.get(at..at + 4)? != b"desc" {
            continue;
        }
        let offset = be32(at + 4)?;
        let size = be32(at + 8)?;
        let tag = bytes.get(offset..offset.checked_add(size)?)?;
        if tag.get(..4)? == b"desc" {
            let len = u32::from_be_bytes(tag.get(8..12)?.try_into().ok()?) as usize;
            let text = tag.get(12..12 + len)?;
            let s = String::from_utf8_lossy(text).trim_end_matches('\0').trim().to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}

/// Build a valid, self-contained ICC v2.1 4-channel CMYK output profile (`mft1` LUT8 `A2B0`/`B2A0`)
/// derived from the open CMYK model so PDF/X-4 and CMYK conversion work out-of-the-box on servers
/// without preinstalled commercial ICC profiles.
pub(crate) fn build_fallback_cmyk_icc() -> Vec<u8> {
    // sRGB linear -> D50 XYZ (Bradford-adapted standard matrix).
    fn srgb_to_xyz_d50(r: f64, g: f64, b: f64) -> [f64; 3] {
        let lin = |c: f64| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let (rl, gl, bl) = (lin(r), lin(g), lin(b));
        [
            0.4360747 * rl + 0.3850649 * gl + 0.1430804 * bl,
            0.2225045 * rl + 0.7168786 * gl + 0.0606169 * bl,
            0.0139322 * rl + 0.0971045 * gl + 0.7141733 * bl,
        ]
    }
    fn xyz_d50_to_srgb(x: f64, y: f64, z: f64) -> [f64; 3] {
        let rl = 3.1338561 * x - 1.6168667 * y - 0.4906146 * z;
        let gl = -0.9787684 * x + 1.9161415 * y + 0.0334540 * z;
        let bl = 0.0719453 * x - 0.2289914 * y + 1.4052427 * z;
        let enc = |c: f64| {
            let c = c.clamp(0.0, 1.0);
            if c <= 0.0031308 {
                c * 12.92
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            }
        };
        [enc(rl), enc(gl), enc(bl)]
    }

    fn push_s15fixed16(buf: &mut Vec<u8>, v: f64) {
        let fixed = (v * 65536.0).round() as i32;
        buf.extend_from_slice(&fixed.to_be_bytes());
    }

    fn build_mft1(in_ch: u8, out_ch: u8, grid: u8, clut: &[u8]) -> Vec<u8> {
        let mut tag = Vec::new();
        tag.extend_from_slice(b"mft1");
        tag.extend_from_slice(&[0u8; 4]);
        tag.push(in_ch);
        tag.push(out_ch);
        tag.push(grid);
        tag.push(0);
        // Identity 3x3 matrix (s15Fixed16)
        for v in [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] {
            push_s15fixed16(&mut tag, v);
        }
        // Linear 256-entry input tables
        for _ in 0..in_ch {
            for i in 0u8..=255 {
                tag.push(i);
            }
        }
        tag.extend_from_slice(clut);
        // Linear 256-entry output tables
        for _ in 0..out_ch {
            for i in 0u8..=255 {
                tag.push(i);
            }
        }
        tag
    }

    // A2B0: CMYK (4ch) -> XYZ D50 (3ch), grid=5 (5^4 = 625 entries)
    const A2B_GRID: usize = 5;
    let mut a2b_clut = Vec::with_capacity(A2B_GRID.pow(4) * 3);
    for ci in 0..A2B_GRID {
        let c = ci as f64 / (A2B_GRID - 1) as f64;
        for mi in 0..A2B_GRID {
            let m = mi as f64 / (A2B_GRID - 1) as f64;
            for yi in 0..A2B_GRID {
                let y = yi as f64 / (A2B_GRID - 1) as f64;
                for ki in 0..A2B_GRID {
                    let k = ki as f64 / (A2B_GRID - 1) as f64;
                    let rgb = OpenCmykConverter.to_rgb_fractions([c, m, y, k]);
                    let xyz = srgb_to_xyz_d50(
                        rgb.r() as f64 / 255.0,
                        rgb.g() as f64 / 255.0,
                        rgb.b() as f64 / 255.0,
                    );
                    // ICC LUT8 XYZ encoding: 0..=(1 + 32767/32768) -> 0..=255 via scale 255 / 1.99997
                    const XYZ_MAX: f64 = 1.0 + 32767.0 / 32768.0;
                    for v in xyz {
                        a2b_clut.push(((v / XYZ_MAX).clamp(0.0, 1.0) * 255.0).round() as u8);
                    }
                }
            }
        }
    }
    let a2b0 = build_mft1(4, 3, A2B_GRID as u8, &a2b_clut);

    // B2A0: XYZ D50 (3ch) -> CMYK (4ch), grid=9 (9^3 = 729 entries)
    const B2A_GRID: usize = 9;
    const XYZ_MAX: f64 = 1.0 + 32767.0 / 32768.0;
    let mut b2a_clut = Vec::with_capacity(B2A_GRID.pow(3) * 4);
    for xi in 0..B2A_GRID {
        let x = (xi as f64 / (B2A_GRID - 1) as f64) * XYZ_MAX;
        for yi in 0..B2A_GRID {
            let y = (yi as f64 / (B2A_GRID - 1) as f64) * XYZ_MAX;
            for zi in 0..B2A_GRID {
                let z = (zi as f64 / (B2A_GRID - 1) as f64) * XYZ_MAX;
                let srgb = xyz_d50_to_srgb(x, y, z);
                let rgb = Rgb::from_rgb(
                    (srgb[0] * 255.0).round() as u8,
                    (srgb[1] * 255.0).round() as u8,
                    (srgb[2] * 255.0).round() as u8,
                );
                let cmyk = OpenCmykConverter.to_cmyk(rgb).fractions();
                for v in cmyk {
                    b2a_clut.push((v.clamp(0.0, 1.0) * 255.0).round() as u8);
                }
            }
        }
    }
    let b2a0 = build_mft1(3, 4, B2A_GRID as u8, &b2a_clut);

    // 'desc' tag (ICC v2 textDescriptionType)
    let desc_str = b"Sorane Built-in CMYK\0";
    let mut desc = Vec::new();
    desc.extend_from_slice(b"desc");
    desc.extend_from_slice(&[0u8; 4]);
    desc.extend_from_slice(&(desc_str.len() as u32).to_be_bytes());
    desc.extend_from_slice(desc_str);
    desc.extend_from_slice(&[0u8; 8]); // unicode language + count 0
    desc.extend_from_slice(&[0u8; 3]); // scriptcode + count
    desc.extend_from_slice(&[0u8; 67]); // macintosh 67 bytes

    // 'cprt' tag (textType)
    let mut cprt = Vec::new();
    cprt.extend_from_slice(b"text");
    cprt.extend_from_slice(&[0u8; 4]);
    cprt.extend_from_slice(b"Sorane Docs Open CMYK Profile\0");

    // 'wtpt' tag (XYZType, D50 illuminant)
    let mut wtpt = Vec::new();
    wtpt.extend_from_slice(b"XYZ ");
    wtpt.extend_from_slice(&[0u8; 4]);
    push_s15fixed16(&mut wtpt, 0.9642);
    push_s15fixed16(&mut wtpt, 1.0000);
    push_s15fixed16(&mut wtpt, 0.8249);

    let tags: [([u8; 4], Vec<u8>); 5] = [
        (*b"desc", desc),
        (*b"cprt", cprt),
        (*b"wtpt", wtpt),
        (*b"A2B0", a2b0),
        (*b"B2A0", b2a0),
    ];

    let mut header = vec![0u8; 128];
    header[4..8].copy_from_slice(b"SRNE"); // CMM
    header[8..12].copy_from_slice(&[2, 0x10, 0, 0]); // v2.1.0
    header[12..16].copy_from_slice(b"prtr"); // Output device profile
    header[16..20].copy_from_slice(b"CMYK"); // Color space
    header[20..24].copy_from_slice(b"XYZ "); // PCS
    // Creation date 2026-01-01
    header[24..26].copy_from_slice(&2026u16.to_be_bytes());
    header[26..28].copy_from_slice(&1u16.to_be_bytes());
    header[28..30].copy_from_slice(&1u16.to_be_bytes());
    header[36..40].copy_from_slice(b"acsp"); // Profile file signature
    // PCS illuminant D50
    let mut d50 = Vec::new();
    push_s15fixed16(&mut d50, 0.9642);
    push_s15fixed16(&mut d50, 1.0000);
    push_s15fixed16(&mut d50, 0.8249);
    header[68..80].copy_from_slice(&d50);

    let tag_table_len = 4 + tags.len() * 12;
    let mut body = Vec::new();
    let mut table = Vec::with_capacity(tag_table_len);
    table.extend_from_slice(&(tags.len() as u32).to_be_bytes());

    let base_offset = 128 + tag_table_len;
    for (sig, data) in &tags {
        let offset = base_offset + body.len();
        table.extend_from_slice(sig);
        table.extend_from_slice(&(offset as u32).to_be_bytes());
        table.extend_from_slice(&(data.len() as u32).to_be_bytes());
        body.extend_from_slice(data);
        while body.len() % 4 != 0 {
            body.push(0);
        }
    }

    let total_len = 128 + table.len() + body.len();
    header[0..4].copy_from_slice(&(total_len as u32).to_be_bytes());
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&header);
    out.extend_from_slice(&table);
    out.extend_from_slice(&body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_cmyk_icc_loads_in_moxcms_and_krilla() {
        let icc = build_fallback_cmyk_icc();
        let prof = ColorProfile::new_from_slice(&icc).expect("moxcms parses fallback CMYK ICC");
        assert_eq!(prof.color_space, DataColorSpace::Cmyk);
        assert!(krilla::icc::ICCProfile::<4>::new(&icc).is_some());

        let resolved = ResolvedCmykProfile::resolve(&PdfXOptions::new(PdfXStandard::X4))
            .expect("resolve fallback profile");
        assert_eq!(resolved.rgb_to_cmyk_u8(255, 255, 255, true), [0, 0, 0, 0]);
        assert_eq!(resolved.rgb_to_cmyk_u8(0, 0, 0, true), [0, 0, 0, 255]);
        assert_eq!(resolved.rgb_to_cmyk_u8(128, 128, 128, true), [0, 0, 0, 127]);
        let red = resolved.rgb_to_cmyk_u8(220, 30, 20, false);
        assert!(red[1] > 100 && red[2] > 100, "red maps to high M+Y: {red:?}");
    }
}
