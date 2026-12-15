// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! NDLOCR-Lite v2 model metadata and SHA-256 verification.

use std::path::Path;

pub use ibis_ml_models::{
    DINOV3_LICENSE_URL, ModelSpec, OCR_BASE_URL as NDL_BASE_URL,
    OCR_LICENSE_NAME as MODEL_LICENSE_NAME, OCR_LICENSE_URL as MODEL_LICENSE_URL,
    OCR_MODELS as CORE_MODELS, sha256_hex,
};

use crate::{Error, Result};

/// Logical role of an NDLOCR-Lite v2 ONNX model file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelKind {
    Det,
    Rec30,
    Rec50,
    Rec100,
}

/// Return the [`ModelSpec`] for `kind`.
pub fn spec_for(kind: ModelKind) -> &'static ModelSpec {
    let idx = match kind {
        ModelKind::Det => 0,
        ModelKind::Rec30 => 1,
        ModelKind::Rec50 => 2,
        ModelKind::Rec100 => 3,
    };
    &CORE_MODELS[idx]
}

/// Verify that `bytes` matches `expected_hex` (case-insensitive SHA-256).
pub fn verify_sha256_bytes(bytes: &[u8], expected_hex: &str) -> Result<()> {
    ibis_ml_models::verify_sha256_bytes(bytes, expected_hex).map_err(Error::new)
}

/// Verify that the file at `path` matches `expected_hex` (case-insensitive SHA-256).
pub fn verify_sha256_file(path: &Path, expected_hex: &str) -> Result<()> {
    ibis_ml_models::verify_sha256_file(path, expected_hex).map_err(Error::new)
}

/// Return the core OCR [`ModelSpec`]s not yet present as files in `dir`.
pub fn missing_models(dir: &Path) -> Vec<&'static ModelSpec> {
    ibis_ml_models::missing_models(dir, &CORE_MODELS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ocr_manifest_preserves_specs_and_urls() {
        assert_eq!(CORE_MODELS.len(), 4);
        assert_eq!(spec_for(ModelKind::Det).id, "ndlocr-det-v2");
        assert_eq!(spec_for(ModelKind::Rec30).id, "ndlocr-rec30-v2");
        assert_eq!(spec_for(ModelKind::Rec50).id, "ndlocr-rec50-v2");
        assert_eq!(spec_for(ModelKind::Rec100).id, "ndlocr-rec100-v2");
        assert!(spec_for(ModelKind::Det).url().starts_with(NDL_BASE_URL));
        assert!(!MODEL_LICENSE_NAME.is_empty());
        assert!(MODEL_LICENSE_URL.starts_with("https://"));
        assert!(DINOV3_LICENSE_URL.starts_with("https://"));
    }

    #[test]
    fn ocr_sha256_and_missing_work() {
        let empty = sha256_hex(b"");
        assert!(verify_sha256_bytes(b"", &empty).is_ok());
        assert!(verify_sha256_bytes(b"x", &empty).is_err());

        let tmp = std::env::temp_dir().join("ibis-ocr-models-test");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        assert_eq!(missing_models(&tmp).len(), 4);
        let det_path = tmp.join(spec_for(ModelKind::Det).filename);
        std::fs::write(&det_path, b"hello").unwrap();
        assert_eq!(missing_models(&tmp).len(), 3);
        let hello_hash = sha256_hex(b"hello");
        assert!(verify_sha256_file(&det_path, &hello_hash).is_ok());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
