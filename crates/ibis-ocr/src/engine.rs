// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! High-level NDLOCR-Lite pipeline orchestrating DEIMv2 (CPU or `burn-wgpu` GPU),
//! parallel PARSeq text recognition, and reading-order sorting.

use std::path::{Path, PathBuf};

use image::{DynamicImage, GenericImageView};
#[cfg(not(target_family = "wasm"))]
use rayon::prelude::*;

use crate::deim::{is_text_line_class, DeimDetector, Detection};
use crate::models::{spec_for, verify_sha256_file, ModelKind};
use crate::parseq::ParseqRecognizer;
use crate::reading_order::sort_reading_order;
use crate::{OcrLine, OcrPage, Result};

enum DetBackend {
    Tract(DeimDetector),
    #[cfg(feature = "gpu-wgpu")]
    Burn(crate::deim_burn::BurnDeimDetector),
}

impl DetBackend {
    fn detect(&self, img: &image::RgbImage) -> Result<Vec<Detection>> {
        match self {
            Self::Tract(det) => det.detect(img),
            #[cfg(feature = "gpu-wgpu")]
            Self::Burn(det) => det.detect(img),
        }
    }
}

/// Intermediate DEIMv2 layout detection output before PARSeq line recognition.
///
/// Allows asynchronous hosts (such as a browser Web Worker backed by IndexedDB)
/// to inspect `needs_rec_50` / `needs_rec_100` and supply larger recognizers on
/// demand before calling [`NdlOcrEngine::recognize_prepared`].
pub struct PreparedPage {
    rgb: image::RgbImage,
    line_dets: Vec<Detection>,
    order: Vec<usize>,
    pub needs_rec_50: bool,
    pub needs_rec_100: bool,
}

/// High-level NDLOCR-Lite engine.
///
/// * When compiled with `gpu-wgpu` and `deim-s-1024x1024-261124.bpk` is present
///   in `model_dir`, DEIMv2 runs on the GPU via `burn-wgpu`. Otherwise it falls
///   back to `tract-onnx` CPU inference.
/// * `rec_50` and `rec_100` are loaded lazily only when longer lines appear.
/// * Cropped text lines are recognized in parallel using `rayon` on native targets,
///   and sequentially on single-threaded WASM targets.
pub struct NdlOcrEngine {
    model_dir: Option<PathBuf>,
    det: DetBackend,
    rec_30: ParseqRecognizer,
    rec_50: Option<ParseqRecognizer>,
    rec_100: Option<ParseqRecognizer>,
}

impl NdlOcrEngine {
    /// Load core models from `dir` after verifying their SHA-256 checksums.
    pub fn from_dir(dir: &Path) -> Result<Self> {
        let det_spec = spec_for(ModelKind::Det);
        let rec30_spec = spec_for(ModelKind::Rec30);

        let rec30_path = dir.join(rec30_spec.filename);
        verify_sha256_file(&rec30_path, rec30_spec.sha256)?;
        let rec_30 = ParseqRecognizer::from_path(&rec30_path, 256)?;

        #[cfg(feature = "gpu-wgpu")]
        {
            let bpk_path = dir.join(crate::deim_burn::DEIM_BPK_FILENAME);
            if bpk_path.is_file() {
                if let Ok(burn_det) = crate::deim_burn::BurnDeimDetector::from_bpk_file(&bpk_path) {
                    return Ok(Self {
                        model_dir: Some(dir.to_path_buf()),
                        det: DetBackend::Burn(burn_det),
                        rec_30,
                        rec_50: None,
                        rec_100: None,
                    });
                }
            }
        }

        let det_path = dir.join(det_spec.filename);
        verify_sha256_file(&det_path, det_spec.sha256)?;
        let det = DeimDetector::from_path(&det_path)?;

        Ok(Self {
            model_dir: Some(dir.to_path_buf()),
            det: DetBackend::Tract(det),
            rec_30,
            rec_50: None,
            rec_100: None,
        })
    }

    /// Construct from pre-loaded in-memory models (e.g. from IndexedDB on WASM).
    pub fn from_models(
        det: DeimDetector,
        rec_30: ParseqRecognizer,
        rec_50: Option<ParseqRecognizer>,
        rec_100: Option<ParseqRecognizer>,
    ) -> Self {
        Self {
            model_dir: None,
            det: DetBackend::Tract(det),
            rec_30,
            rec_50,
            rec_100,
        }
    }

    /// Attach an in-memory `Rec50` recognizer (`24x384`) on demand.
    pub fn set_rec_50(&mut self, rec_50: ParseqRecognizer) {
        self.rec_50 = Some(rec_50);
    }

    /// Attach an in-memory `Rec100` recognizer (`24x768`) on demand.
    pub fn set_rec_100(&mut self, rec_100: ParseqRecognizer) {
        self.rec_100 = Some(rec_100);
    }

    /// Returns `true` if `Rec50` is already loaded in memory.
    pub fn has_rec_50(&self) -> bool {
        self.rec_50.is_some()
    }

    /// Returns `true` if `Rec100` is already loaded in memory.
    pub fn has_rec_100(&self) -> bool {
        self.rec_100.is_some()
    }

    /// Construct using a `burn-wgpu` GPU DEIMv2 detector and `tract` PARSeq recognizers.
    #[cfg(feature = "gpu-wgpu")]
    pub fn from_burn_models(
        det: crate::deim_burn::BurnDeimDetector,
        rec_30: ParseqRecognizer,
        rec_50: Option<ParseqRecognizer>,
        rec_100: Option<ParseqRecognizer>,
    ) -> Self {
        Self {
            model_dir: None,
            det: DetBackend::Burn(det),
            rec_30,
            rec_50,
            rec_100,
        }
    }

    /// Run DEIMv2 layout detection and reading-order sorting on `image`.
    pub fn detect_page(&self, image: &DynamicImage) -> Result<PreparedPage> {
        let rgb = image.to_rgb8();
        let detections = self.det.detect(&rgb)?;
        let line_dets: Vec<_> = detections
            .into_iter()
            .filter(|d| is_text_line_class(d.class_index))
            .collect();

        let boxes: Vec<[u32; 4]> = line_dets.iter().map(|d| d.box_xyxy).collect();
        let order = sort_reading_order(&boxes);
        let needs_rec_50 = line_dets.iter().any(|d| d.pred_char_count > 30.0);
        let needs_rec_100 = line_dets.iter().any(|d| d.pred_char_count > 50.0);

        Ok(PreparedPage {
            rgb,
            line_dets,
            order,
            needs_rec_50,
            needs_rec_100,
        })
    }

    /// Recognize cropped text lines from a [`PreparedPage`] produced by [`Self::detect_page`].
    pub fn recognize_prepared(&mut self, prepared: &PreparedPage) -> Result<OcrPage> {
        let (width, height) = prepared.rgb.dimensions();

        if prepared.needs_rec_50 {
            self.ensure_rec_50()?;
        }
        if prepared.needs_rec_100 {
            self.ensure_rec_100()?;
        }

        let rec_30 = &self.rec_30;
        let rec_50 = self.rec_50.as_ref();
        let rec_100 = self.rec_100.as_ref();

        let recognize_one = |(rank, &idx): (usize, &usize)| -> Result<OcrLine> {
            let det = &prepared.line_dets[idx];
            let [x1, y1, x2, y2] = det.box_xyxy;
            let lw = x2.saturating_sub(x1);
            let lh = y2.saturating_sub(y1);
            let is_vertical = (lh as f32) > (lw as f32 * 0.8);

            let crop = prepared.rgb.view(x1, y1, lw, lh).to_image();
            let recognizer = if det.pred_char_count > 50.0 {
                rec_100.or(rec_50).unwrap_or(rec_30)
            } else if det.pred_char_count > 30.0 {
                rec_50.unwrap_or(rec_30)
            } else {
                rec_30
            };
            let text = recognizer.read(&crop)?;

            Ok(OcrLine {
                box_xyxy: det.box_xyxy,
                class_index: det.class_index,
                class_name: det.class_name,
                confidence: det.confidence,
                pred_char_count: det.pred_char_count,
                is_vertical,
                text,
                order: rank,
            })
        };

        #[cfg(not(target_family = "wasm"))]
        let lines: Result<Vec<OcrLine>> = prepared
            .order
            .par_iter()
            .enumerate()
            .map(recognize_one)
            .collect();

        #[cfg(target_family = "wasm")]
        let lines: Result<Vec<OcrLine>> = prepared
            .order
            .iter()
            .enumerate()
            .map(recognize_one)
            .collect();

        Ok(OcrPage {
            width,
            height,
            lines: lines?,
        })
    }

    /// Recognize all text lines on `image` and return them sorted in reading order.
    pub fn recognize_image(&mut self, image: &DynamicImage) -> Result<OcrPage> {
        let prepared = self.detect_page(image)?;
        self.recognize_prepared(&prepared)
    }

    fn ensure_rec_50(&mut self) -> Result<()> {
        if self.rec_50.is_none() {
            if let Some(dir) = &self.model_dir {
                let spec = spec_for(ModelKind::Rec50);
                let path = dir.join(spec.filename);
                if path.is_file() {
                    verify_sha256_file(&path, spec.sha256)?;
                    self.rec_50 = Some(ParseqRecognizer::from_path(&path, 384)?);
                }
            }
        }
        Ok(())
    }

    fn ensure_rec_100(&mut self) -> Result<()> {
        if self.rec_100.is_none() {
            if let Some(dir) = &self.model_dir {
                let spec = spec_for(ModelKind::Rec100);
                let path = dir.join(spec.filename);
                if path.is_file() {
                    verify_sha256_file(&path, spec.sha256)?;
                    self.rec_100 = Some(ParseqRecognizer::from_path(&path, 768)?);
                }
            }
        }
        Ok(())
    }
}
