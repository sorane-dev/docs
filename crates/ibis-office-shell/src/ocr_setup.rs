// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Optional NDLOCR-Lite model download and cache management.

#[cfg(not(target_family = "wasm"))]
use std::path::PathBuf;
#[cfg(not(target_family = "wasm"))]
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};

#[cfg(not(target_family = "wasm"))]
use ibis_ml_models::OCR_LICENSES;
use ibis_ocr::models::{CORE_MODELS, DINOV3_LICENSE_URL, MODEL_LICENSE_URL, ModelSpec};

#[cfg(not(target_family = "wasm"))]
use super::font_setup::DownloadError;
#[cfg(not(target_family = "wasm"))]
use super::model_setup::NativeModelSetupConfig;

#[cfg(not(target_family = "wasm"))]
const NATIVE_CFG: NativeModelSetupConfig = NativeModelSetupConfig {
    specs: &CORE_MODELS,
    licenses: &OCR_LICENSES,
    dir_fn: models_dir,
    base_url_env: "IBIS_OCR_MODEL_BASE_URL",
    no_dir_error: "no application data directory for OCR models",
};

/// Directory where NDLOCR-Lite v2 ONNX models are stored.
#[cfg(not(target_family = "wasm"))]
pub fn models_dir() -> Option<PathBuf> {
    ibis_office_base::app_data::ocr_models_dir()
}

/// Returns the models from [`CORE_MODELS`] that are not yet present in [`models_dir`].
#[cfg(not(target_family = "wasm"))]
pub fn missing_models() -> Vec<&'static ModelSpec> {
    super::model_setup::missing_models(&NATIVE_CFG)
}

#[cfg(target_family = "wasm")]
thread_local! {
    static WEB_INSTALLED_MODELS: std::cell::RefCell<std::collections::HashSet<String>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

#[cfg(target_family = "wasm")]
pub fn set_web_installed_models(files: impl IntoIterator<Item = String>) {
    super::model_setup::set_web_installed_models(&WEB_INSTALLED_MODELS, files);
}

#[cfg(target_family = "wasm")]
pub fn add_web_installed_model(file: String) {
    super::model_setup::add_web_installed_model(&WEB_INSTALLED_MODELS, file);
}

#[cfg(target_family = "wasm")]
pub fn missing_models() -> Vec<&'static ModelSpec> {
    super::model_setup::web_missing_models(&WEB_INSTALLED_MODELS, &CORE_MODELS)
}

/// Returns `true` when all core NDLOCR-Lite models are installed.
pub fn are_models_installed() -> bool {
    missing_models().is_empty()
}

/// Returns `true` when at least the required core models (`Det` + `Rec30`) are installed in IndexedDB.
#[cfg(target_family = "wasm")]
pub fn has_web_core_models(installed: &[String]) -> bool {
    let det = CORE_MODELS[0].filename;
    let rec30 = CORE_MODELS[1].filename;
    installed.iter().any(|f| f == det) && installed.iter().any(|f| f == rec30)
}

/// Approximate total size in bytes of all [`CORE_MODELS`].
pub fn total_model_bytes() -> u64 {
    super::model_setup::total_model_bytes(&CORE_MODELS)
}

/// License reference URLs shown to the user before downloading.
pub fn license_urls() -> (&'static str, &'static str) {
    (MODEL_LICENSE_URL, DINOV3_LICENSE_URL)
}

/// Download all missing core NDLOCR-Lite models into [`models_dir`].
#[cfg(not(target_family = "wasm"))]
pub fn download_missing(
    current_index: &AtomicUsize,
    progress_bytes: &AtomicU64,
    cancel: &AtomicBool,
) -> Result<(), DownloadError> {
    super::model_setup::download_missing(&NATIVE_CFG, current_index, progress_bytes, cancel)
}

/// Remove all downloaded NDLOCR-Lite models and licenses to free disk space.
#[cfg(not(target_family = "wasm"))]
pub fn remove_models() -> Result<(), String> {
    super::model_setup::remove_models(&NATIVE_CFG, || {})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn total_bytes_is_around_153mb() {
        let total = total_model_bytes();
        assert!(total > 140_000_000 && total < 170_000_000);
    }

    #[test]
    fn missing_models_reports_all_when_dir_empty() {
        let tmp = std::env::temp_dir().join("ibis-ocr-setup-test-empty");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        assert_eq!(ibis_ocr::models::missing_models(&tmp).len(), 4);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
