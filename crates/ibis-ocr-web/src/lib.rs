// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Standalone WebAssembly OCR worker plugin wrapping [`ibis_ocr::engine::NdlOcrEngine`].
//!
//! Built separately from `ibis-office-app` into `www/pkg/ocr/` so `tract-onnx`
//! adds zero bytes to the main editor bundle or initial PWA precache.

use std::cell::RefCell;

use ibis_ocr::deim::DeimDetector;
use ibis_ocr::engine::{NdlOcrEngine, PreparedPage};
use ibis_ocr::models::{ModelKind, spec_for, verify_sha256_bytes};
use ibis_ocr::parseq::ParseqRecognizer;
use ibis_ocr::{OcrPage, class_name_for_index};
use image::{DynamicImage, RgbaImage};
use serde::{Deserialize, Serialize};

const MAX_SIDE: u32 = 8192;
const MAX_PIXELS: u64 = 32 * 1024 * 1024;

thread_local! {
    static ENGINE: RefCell<Option<NdlOcrEngine>> = const { RefCell::new(None) };
    static PREPARED: RefCell<Option<PreparedPage>> = const { RefCell::new(None) };
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareSummary {
    pub needs_rec50: bool,
    pub needs_rec100: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OcrLineDto {
    pub box_xyxy: [u32; 4],
    pub class_index: usize,
    pub confidence: f32,
    pub pred_char_count: f32,
    pub is_vertical: bool,
    pub text: String,
    pub order: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OcrPageDto {
    pub width: u32,
    pub height: u32,
    pub lines: Vec<OcrLineDto>,
}

impl From<&OcrPage> for OcrPageDto {
    fn from(page: &OcrPage) -> Self {
        Self {
            width: page.width,
            height: page.height,
            lines: page
                .lines
                .iter()
                .map(|l| OcrLineDto {
                    box_xyxy: l.box_xyxy,
                    class_index: l.class_index,
                    confidence: l.confidence,
                    pred_char_count: l.pred_char_count,
                    is_vertical: l.is_vertical,
                    text: l.text.clone(),
                    order: l.order,
                })
                .collect(),
        }
    }
}

impl From<OcrPageDto> for OcrPage {
    fn from(dto: OcrPageDto) -> Self {
        Self {
            width: dto.width,
            height: dto.height,
            lines: dto
                .lines
                .into_iter()
                .map(|l| ibis_ocr::OcrLine {
                    box_xyxy: l.box_xyxy,
                    class_index: l.class_index,
                    class_name: class_name_for_index(l.class_index),
                    confidence: l.confidence,
                    pred_char_count: l.pred_char_count,
                    is_vertical: l.is_vertical,
                    text: l.text,
                    order: l.order,
                })
                .collect(),
        }
    }
}

fn decode_rgba_image(width: u32, height: u32, rgba: &[u8]) -> Result<DynamicImage, String> {
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err("OCR image dimensions exceed worker limits".into());
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_PIXELS {
        return Err("OCR image pixel count exceeds worker limits".into());
    }
    let expected_len = (pixels * 4) as usize;
    if rgba.len() != expected_len {
        return Err(format!(
            "Invalid RGBA buffer length: expected {expected_len}, got {}",
            rgba.len()
        ));
    }
    let img = RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| "Failed to construct RGBA image".to_string())?;
    Ok(DynamicImage::ImageRgba8(img))
}

/// Initialize the NDLOCR-Lite worker engine from verified `Det` and `Rec30` ONNX weights.
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn ocr_init_core(det_bytes: &[u8], rec30_bytes: &[u8]) -> Result<(), String> {
    verify_sha256_bytes(det_bytes, spec_for(ModelKind::Det).sha256)
        .map_err(|e| format!("DEIMv2 model verification failed: {e}"))?;
    verify_sha256_bytes(rec30_bytes, spec_for(ModelKind::Rec30).sha256)
        .map_err(|e| format!("PARSeq-30 model verification failed: {e}"))?;

    let det = DeimDetector::from_bytes(det_bytes).map_err(|e| e.to_string())?;
    let rec_30 = ParseqRecognizer::from_bytes(rec30_bytes, 256).map_err(|e| e.to_string())?;
    let engine = NdlOcrEngine::from_models(det, rec_30, None, None);

    ENGINE.with(|cell| {
        *cell.borrow_mut() = Some(engine);
    });
    PREPARED.with(|cell| {
        *cell.borrow_mut() = None;
    });
    Ok(())
}

/// Lazily attach the `Rec50` (`24x384`) ONNX recognizer when medium-length lines are detected.
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn ocr_set_rec50(bytes: &[u8]) -> Result<(), String> {
    verify_sha256_bytes(bytes, spec_for(ModelKind::Rec50).sha256)
        .map_err(|e| format!("PARSeq-50 model verification failed: {e}"))?;
    let rec_50 = ParseqRecognizer::from_bytes(bytes, 384).map_err(|e| e.to_string())?;
    ENGINE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let engine = borrow
            .as_mut()
            .ok_or_else(|| "OCR engine is not initialized".to_string())?;
        engine.set_rec_50(rec_50);
        Ok(())
    })
}

/// Lazily attach the `Rec100` (`24x768`) ONNX recognizer when long lines are detected.
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn ocr_set_rec100(bytes: &[u8]) -> Result<(), String> {
    verify_sha256_bytes(bytes, spec_for(ModelKind::Rec100).sha256)
        .map_err(|e| format!("PARSeq-100 model verification failed: {e}"))?;
    let rec_100 = ParseqRecognizer::from_bytes(bytes, 768).map_err(|e| e.to_string())?;
    ENGINE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let engine = borrow
            .as_mut()
            .ok_or_else(|| "OCR engine is not initialized".to_string())?;
        engine.set_rec_100(rec_100);
        Ok(())
    })
}

#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn ocr_has_core() -> bool {
    ENGINE.with(|cell| cell.borrow().is_some())
}

#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn ocr_has_rec50() -> bool {
    ENGINE.with(|cell| cell.borrow().as_ref().is_some_and(NdlOcrEngine::has_rec_50))
}

#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn ocr_has_rec100() -> bool {
    ENGINE.with(|cell| cell.borrow().as_ref().is_some_and(NdlOcrEngine::has_rec_100))
}

#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn ocr_reset() {
    ENGINE.with(|cell| *cell.borrow_mut() = None);
    PREPARED.with(|cell| *cell.borrow_mut() = None);
}

/// Step 1 of two-stage worker recognition: run DEIMv2 detection and report whether
/// `Rec50` / `Rec100` models should be loaded from IndexedDB before Step 2.
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn ocr_prepare_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<String, String> {
    let dyn_img = decode_rgba_image(width, height, rgba)?;
    let prepared = ENGINE.with(|cell| {
        let borrow = cell.borrow();
        let engine = borrow
            .as_ref()
            .ok_or_else(|| "OCR engine is not initialized".to_string())?;
        engine.detect_page(&dyn_img).map_err(|e| e.to_string())
    })?;
    let summary = PrepareSummary {
        needs_rec50: prepared.needs_rec_50,
        needs_rec100: prepared.needs_rec_100,
    };
    PREPARED.with(|cell| {
        *cell.borrow_mut() = Some(prepared);
    });
    serde_json::to_string(&summary).map_err(|e| e.to_string())
}

/// Step 2 of two-stage worker recognition: run PARSeq recognition on the prepared page.
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn ocr_recognize_prepared() -> Result<String, String> {
    let prepared = PREPARED
        .with(|cell| cell.borrow_mut().take())
        .ok_or_else(|| "No prepared OCR page available".to_string())?;
    let page = ENGINE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let engine = borrow
            .as_mut()
            .ok_or_else(|| "OCR engine is not initialized".to_string())?;
        engine
            .recognize_prepared(&prepared)
            .map_err(|e| e.to_string())
    })?;
    let dto = OcrPageDto::from(&page);
    serde_json::to_string(&dto).map_err(|e| e.to_string())
}

/// Single-step convenience entry point when desired recognizers are already loaded.
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn ocr_recognize_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<String, String> {
    let _ = ocr_prepare_rgba(width, height, rgba)?;
    ocr_recognize_prepared()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dto_roundtrips_ocr_page_with_class_names() {
        let page = OcrPage {
            width: 800,
            height: 600,
            lines: vec![ibis_ocr::OcrLine {
                box_xyxy: [10, 20, 300, 60],
                class_index: 16,
                class_name: "line_title",
                confidence: 0.95,
                pred_char_count: 12.0,
                is_vertical: false,
                text: "令和八年度予算".into(),
                order: 0,
            }],
        };
        let json = serde_json::to_string(&OcrPageDto::from(&page)).unwrap();
        let decoded: OcrPageDto = serde_json::from_str(&json).unwrap();
        let restored = OcrPage::from(decoded);
        assert_eq!(restored, page);
    }

    #[test]
    fn rejects_invalid_dimensions_and_uninitialized_engine() {
        ocr_reset();
        assert!(!ocr_has_core());
        assert!(ocr_prepare_rgba(0, 10, &[]).is_err());
        assert!(ocr_prepare_rgba(9000, 10, &[0u8; 9000 * 10 * 4]).is_err());
        assert!(ocr_prepare_rgba(2, 2, &[0u8; 12]).is_err());
        let err = ocr_prepare_rgba(2, 2, &[0u8; 16]).unwrap_err();
        assert!(err.contains("not initialized"));
    }
}
