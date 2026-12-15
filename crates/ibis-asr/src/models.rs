// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Whisper-tiny model metadata and SHA-256 verification.

use std::path::Path;

pub use ibis_ml_models::{
    ASR_LICENSE_NAME as MODEL_LICENSE_NAME, ASR_LICENSE_URL as MODEL_LICENSE_URL,
    ASR_MODELS as WHISPER_TINY_MODELS, ModelSpec, sha256_hex,
};

use crate::{Error, Result};

/// Logical role of a Whisper-tiny model artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelKind {
    Encoder,
    Decoder,
    Tokenizer,
}

/// Return the [`ModelSpec`] for `kind`.
pub fn spec_for(kind: ModelKind) -> &'static ModelSpec {
    let idx = match kind {
        ModelKind::Encoder => 0,
        ModelKind::Decoder => 1,
        ModelKind::Tokenizer => 2,
    };
    &WHISPER_TINY_MODELS[idx]
}

/// Verify that `bytes` matches `expected_hex` (case-insensitive SHA-256).
pub fn verify_sha256_bytes(bytes: &[u8], expected_hex: &str) -> Result<()> {
    ibis_ml_models::verify_sha256_bytes(bytes, expected_hex).map_err(Error::new)
}

/// Verify that the file at `path` matches `expected_hex` (case-insensitive SHA-256).
pub fn verify_sha256_file(path: &Path, expected_hex: &str) -> Result<()> {
    ibis_ml_models::verify_sha256_file(path, expected_hex).map_err(Error::new)
}

/// Return the Whisper-tiny [`ModelSpec`]s not yet present as files in `dir`.
pub fn missing_models(dir: &Path) -> Vec<&'static ModelSpec> {
    ibis_ml_models::missing_models(dir, &WHISPER_TINY_MODELS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asr_manifest_preserves_specs() {
        assert_eq!(WHISPER_TINY_MODELS.len(), 3);
        assert_eq!(spec_for(ModelKind::Encoder).id, "whisper-tiny-encoder");
        assert_eq!(spec_for(ModelKind::Decoder).id, "whisper-tiny-decoder");
        assert_eq!(spec_for(ModelKind::Tokenizer).id, "whisper-tiny-tokenizer");
        assert!(spec_for(ModelKind::Encoder).url().starts_with("https://"));
        assert!(!MODEL_LICENSE_NAME.is_empty());
        assert!(MODEL_LICENSE_URL.starts_with("https://"));
    }

    #[test]
    fn asr_sha256_and_missing_work() {
        let empty = sha256_hex(b"");
        assert!(verify_sha256_bytes(b"", &empty).is_ok());
        assert!(verify_sha256_bytes(b"x", &empty).is_err());

        let tmp = std::env::temp_dir().join("ibis-asr-models-test");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        assert_eq!(missing_models(&tmp).len(), 3);
        let enc_path = tmp.join(spec_for(ModelKind::Encoder).filename);
        std::fs::write(&enc_path, b"hello").unwrap();
        assert_eq!(missing_models(&tmp).len(), 2);
        let hello_hash = sha256_hex(b"hello");
        assert!(verify_sha256_file(&enc_path, &hello_hash).is_ok());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
