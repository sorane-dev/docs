// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Shared downloadable ML model manifests (NDLOCR-Lite v2 & Whisper-tiny) and
//! SHA-256 verification helpers used across desktop and WASM builds.

use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

/// Metadata for a single downloadable ONNX/tokenizer model file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelSpec {
    pub id: &'static str,
    pub filename: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub approx_size_bytes: u64,
    pub description_ja: &'static str,
    pub description_en: &'static str,
}

impl ModelSpec {
    /// Download URL (returns an owned `String` for uniform handling across crates).
    pub fn url(&self) -> String {
        self.url.to_owned()
    }
}

/// Companion license notice stored alongside downloaded model weights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LicenseSpec {
    pub filename: &'static str,
    pub raw_url: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/models_gen.rs"));

/// Compute lowercase hex SHA-256 of an in-memory buffer.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_lower(&Sha256::digest(bytes))
}

/// Verify that `bytes` matches `expected_hex` (case-insensitive).
pub fn verify_sha256_bytes(bytes: &[u8], expected_hex: &str) -> Result<(), String> {
    let actual = sha256_hex(bytes);
    if actual.eq_ignore_ascii_case(expected_hex) {
        Ok(())
    } else {
        Err(format!(
            "SHA-256 mismatch: expected {expected_hex}, got {actual}"
        ))
    }
}

/// Verify that a file on disk matches `expected_hex` (case-insensitive).
pub fn verify_sha256_file(path: &Path, expected_hex: &str) -> Result<(), String> {
    let mut file = std::fs::File::open(path)
        .map_err(|e| format!("failed to open {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = hex_lower(&hasher.finalize());
    if actual.eq_ignore_ascii_case(expected_hex) {
        Ok(())
    } else {
        Err(format!(
            "SHA-256 mismatch for {}: expected {expected_hex}, got {actual}",
            path.display()
        ))
    }
}

/// Return specs from `specs` not yet present as files inside `dir`.
pub fn missing_models<'a>(dir: &Path, specs: &'a [ModelSpec]) -> Vec<&'a ModelSpec> {
    specs
        .iter()
        .filter(|spec| !dir.join(spec.filename).is_file())
        .collect()
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_entries_have_valid_urls_and_sha256() {
        for spec in OCR_MODELS.iter().chain(ASR_MODELS.iter()) {
            assert!(spec.url.starts_with("https://"), "{}", spec.id);
            assert_eq!(spec.sha256.len(), 64, "{}", spec.id);
            assert!(
                spec.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
                "{}",
                spec.id
            );
            assert!(spec.approx_size_bytes > 0, "{}", spec.id);
        }
    }

    #[test]
    fn sha256_verification_roundtrips() {
        let empty_hash = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert!(verify_sha256_bytes(b"", empty_hash).is_ok());
        assert!(verify_sha256_bytes(b"abc", empty_hash).is_err());

        let tmp = std::env::temp_dir().join("ibis-ml-models-test-empty");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        assert_eq!(missing_models(&tmp, &OCR_MODELS).len(), 4);
        assert_eq!(missing_models(&tmp, &ASR_MODELS).len(), 3);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
