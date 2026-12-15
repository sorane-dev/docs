// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Shared download, SHA-256 verification, and cache management for optional ML model packs.

#[cfg(target_family = "wasm")]
use std::cell::RefCell;
#[cfg(target_family = "wasm")]
use std::collections::HashSet;
#[cfg(not(target_family = "wasm"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_family = "wasm"))]
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
#[cfg(target_family = "wasm")]
use std::thread::LocalKey;

#[cfg(not(target_family = "wasm"))]
use ibis_ml_models::{LicenseSpec, verify_sha256_file};
use ibis_ml_models::ModelSpec;

#[cfg(not(target_family = "wasm"))]
use super::font_setup::DownloadError;

#[cfg(not(target_family = "wasm"))]
pub(crate) struct NativeModelSetupConfig {
    pub specs: &'static [ModelSpec],
    pub licenses: &'static [LicenseSpec],
    pub dir_fn: fn() -> Option<PathBuf>,
    pub base_url_env: &'static str,
    pub no_dir_error: &'static str,
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn missing_models(cfg: &NativeModelSetupConfig) -> Vec<&'static ModelSpec> {
    let Some(dir) = (cfg.dir_fn)() else {
        return cfg.specs.iter().collect();
    };
    ibis_ml_models::missing_models(&dir, cfg.specs)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn download_missing(
    cfg: &NativeModelSetupConfig,
    current_index: &AtomicUsize,
    progress_bytes: &AtomicU64,
    cancel: &AtomicBool,
) -> Result<(), DownloadError> {
    let dir = (cfg.dir_fn)()
        .ok_or_else(|| DownloadError::Failed(cfg.no_dir_error.into()))?;
    std::fs::create_dir_all(&dir)
        .map_err(|e| DownloadError::Failed(format!("{}: {e}", dir.display())))?;

    for lic in cfg.licenses {
        download_license_if_missing(&dir, lic.filename, lic.raw_url, cancel)?;
    }

    let to_download = ibis_ml_models::missing_models(&dir, cfg.specs);
    for (idx, spec) in to_download.iter().enumerate() {
        current_index.store(idx + 1, Ordering::SeqCst);
        progress_bytes.store(0, Ordering::SeqCst);

        let dest = dir.join(spec.filename);
        let part = dir.join(format!("{}.part", spec.filename));
        let url = model_url(spec, cfg.base_url_env);
        let result = super::font_setup::fetch_to_file(&url, &part, 1800, Some(progress_bytes), cancel);
        if let Err(e) = result {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        if let Err(e) = verify_sha256_file(&part, spec.sha256) {
            let _ = std::fs::remove_file(&part);
            return Err(DownloadError::Failed(e));
        }
        if let Err(e) = std::fs::rename(&part, &dest) {
            let _ = std::fs::remove_file(&part);
            return Err(DownloadError::Failed(format!("{}: {e}", dest.display())));
        }
    }

    Ok(())
}

#[cfg(not(target_family = "wasm"))]
fn model_url(spec: &ModelSpec, base_url_env: &str) -> String {
    if let Ok(base) = std::env::var(base_url_env) {
        let trimmed = base.trim();
        if !trimmed.is_empty() {
            return format!("{}/{}", trimmed.trim_end_matches('/'), spec.filename);
        }
    }
    spec.url()
}

#[cfg(not(target_family = "wasm"))]
fn download_license_if_missing(
    dir: &Path,
    filename: &str,
    url: &str,
    cancel: &AtomicBool,
) -> Result<(), DownloadError> {
    let dest = dir.join(filename);
    if dest.is_file() {
        return Ok(());
    }
    let part = dir.join(format!("{filename}.part"));
    let res = super::font_setup::fetch_to_file(url, &part, 60, None, cancel);
    match res {
        Ok(()) => {
            let _ = std::fs::rename(&part, &dest);
            Ok(())
        }
        Err(DownloadError::Cancelled) => {
            let _ = std::fs::remove_file(&part);
            Err(DownloadError::Cancelled)
        }
        Err(_) => {
            let _ = std::fs::remove_file(&part);
            Ok(())
        }
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn remove_models(
    cfg: &NativeModelSetupConfig,
    before_remove: impl FnOnce(),
) -> Result<(), String> {
    before_remove();
    let Some(dir) = (cfg.dir_fn)() else {
        return Ok(());
    };
    if !dir.exists() {
        return Ok(());
    }
    std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))
}

#[cfg(target_family = "wasm")]
pub(crate) fn set_web_installed_models(
    store: &'static LocalKey<RefCell<HashSet<String>>>,
    files: impl IntoIterator<Item = String>,
) {
    store.with(|cell| {
        let mut set = cell.borrow_mut();
        set.clear();
        set.extend(files);
    });
}

#[cfg(target_family = "wasm")]
pub(crate) fn add_web_installed_model(
    store: &'static LocalKey<RefCell<HashSet<String>>>,
    file: String,
) {
    store.with(|cell| {
        cell.borrow_mut().insert(file);
    });
}

#[cfg(target_family = "wasm")]
pub(crate) fn web_missing_models(
    store: &'static LocalKey<RefCell<HashSet<String>>>,
    specs: &'static [ModelSpec],
) -> Vec<&'static ModelSpec> {
    store.with(|cell| {
        let installed = cell.borrow();
        specs
            .iter()
            .filter(|spec| !installed.contains(spec.filename))
            .collect()
    })
}

/// Approximate total size in bytes of a slice of [`ModelSpec`]s.
pub fn total_model_bytes(specs: &[ModelSpec]) -> u64 {
    specs.iter().map(|m| m.approx_size_bytes).sum()
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;

    fn test_missing_dir() -> Option<PathBuf> {
        Some(std::env::temp_dir().join("ibis-model-setup-missing-dir"))
    }

    #[test]
    fn shared_model_url_honors_env_override() {
        let key = "IBIS_TEST_ML_MODEL_BASE_URL_UNIQUE";
        unsafe { std::env::set_var(key, "https://mirror.example/models/") };
        let url = model_url(&ibis_ml_models::OCR_MODELS[0], key);
        unsafe { std::env::remove_var(key) };
        assert_eq!(url, "https://mirror.example/models/deim-s-1024x1024-261124.onnx");
    }

    #[test]
    fn shared_missing_models_and_total_bytes_work() {
        let dir = test_missing_dir().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = NativeModelSetupConfig {
            specs: &ibis_ml_models::OCR_MODELS,
            licenses: &ibis_ml_models::OCR_LICENSES,
            dir_fn: test_missing_dir,
            base_url_env: "IBIS_TEST_UNUSED",
            no_dir_error: "unused",
        };
        assert_eq!(missing_models(&cfg).len(), ibis_ml_models::OCR_MODELS.len());
        assert_eq!(
            total_model_bytes(&ibis_ml_models::ASR_MODELS),
            ibis_ml_models::ASR_MODELS.iter().map(|m| m.approx_size_bytes).sum::<u64>()
        );
    }
}
