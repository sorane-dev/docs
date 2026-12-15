// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Optional Whisper-tiny speech-to-text model download, cache management, and engine access.

#[cfg(not(target_family = "wasm"))]
use std::path::PathBuf;
#[cfg(not(target_family = "wasm"))]
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};

use ibis_asr::models::{MODEL_LICENSE_URL, ModelSpec, WHISPER_TINY_MODELS};
#[cfg(not(target_family = "wasm"))]
use ibis_ml_models::ASR_LICENSES;

#[cfg(all(not(target_family = "wasm"), feature = "asr"))]
pub use super::asr_engine::{
    invalidate_cached_engine, load_engine, transcribe_audio_bytes, transcribe_audio_file,
};
#[cfg(not(target_family = "wasm"))]
use super::font_setup::DownloadError;
#[cfg(not(target_family = "wasm"))]
use super::model_setup::NativeModelSetupConfig;

#[cfg(not(target_family = "wasm"))]
const NATIVE_CFG: NativeModelSetupConfig = NativeModelSetupConfig {
    specs: &WHISPER_TINY_MODELS,
    licenses: &ASR_LICENSES,
    dir_fn: models_dir,
    base_url_env: "IBIS_ASR_MODEL_BASE_URL",
    no_dir_error: "no application data directory for ASR models",
};

/// Directory where Whisper-tiny ONNX models and tokenizer are stored.
#[cfg(not(target_family = "wasm"))]
pub fn models_dir() -> Option<PathBuf> {
    ibis_office_base::app_data::asr_models_dir()
}

/// Returns the models from [`WHISPER_TINY_MODELS`] that are not yet present in [`models_dir`].
#[cfg(not(target_family = "wasm"))]
pub fn missing_models() -> Vec<&'static ModelSpec> {
    super::model_setup::missing_models(&NATIVE_CFG)
}

#[cfg(target_family = "wasm")]
thread_local! {
    static WEB_INSTALLED_ASR_MODELS: std::cell::RefCell<std::collections::HashSet<String>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

#[cfg(target_family = "wasm")]
pub fn set_web_installed_models(files: impl IntoIterator<Item = String>) {
    super::model_setup::set_web_installed_models(&WEB_INSTALLED_ASR_MODELS, files);
}

#[cfg(target_family = "wasm")]
pub fn add_web_installed_model(file: String) {
    super::model_setup::add_web_installed_model(&WEB_INSTALLED_ASR_MODELS, file);
}

#[cfg(target_family = "wasm")]
pub fn missing_models() -> Vec<&'static ModelSpec> {
    super::model_setup::web_missing_models(&WEB_INSTALLED_ASR_MODELS, &WHISPER_TINY_MODELS)
}

/// Returns `true` when all Whisper-tiny models are installed.
pub fn are_models_installed() -> bool {
    missing_models().is_empty()
}

/// Approximate total size in bytes of all [`WHISPER_TINY_MODELS`].
pub fn total_model_bytes() -> u64 {
    super::model_setup::total_model_bytes(&WHISPER_TINY_MODELS)
}

/// License reference URL shown to the user before downloading.
pub fn license_url() -> &'static str {
    MODEL_LICENSE_URL
}

/// Download all missing Whisper-tiny models into [`models_dir`].
#[cfg(not(target_family = "wasm"))]
pub fn download_missing(
    current_index: &AtomicUsize,
    progress_bytes: &AtomicU64,
    cancel: &AtomicBool,
) -> Result<(), DownloadError> {
    super::model_setup::download_missing(&NATIVE_CFG, current_index, progress_bytes, cancel)
}

/// Remove all downloaded Whisper-tiny models and licenses to free disk space.
#[cfg(not(target_family = "wasm"))]
pub fn remove_models() -> Result<(), String> {
    super::model_setup::remove_models(&NATIVE_CFG, || {
        #[cfg(feature = "asr")]
        invalidate_cached_engine();
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn total_bytes_is_around_154mb() {
        let total = total_model_bytes();
        assert!(total > 140_000_000 && total < 170_000_000);
    }

    #[test]
    fn missing_models_reports_all_when_dir_empty() {
        let tmp = std::env::temp_dir().join("ibis-asr-setup-test-empty");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        assert_eq!(ibis_asr::models::missing_models(&tmp).len(), 3);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
