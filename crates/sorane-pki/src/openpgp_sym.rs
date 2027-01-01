// SPDX-License-Identifier: AGPL-3.0-only
//! Thin shim delegating RFC 9580 OpenPGP v6 SKESK + v2 SEIPD encryption/decryption
//! to `sorane-trust-artifacts::openpgp_sym` (with Argon2id S2K, Zeroizing, and DoS bounds),
//! while preserving desktop-only legacy SEIPD v1 decryption via `openpgp_envelope`.

pub use sorane_trust_artifacts::openpgp_sym::{
    decrypt_openpgp_v6_password, encrypt_openpgp_v6_password, is_openpgp_encrypted,
};

fn has_openpgp_encrypted_prefix(bytes: &[u8]) -> bool {
    let Some(&first) = bytes.first() else {
        return false;
    };
    if bytes[..bytes.len().min(256)]
        .windows(b"-----BEGIN PGP MESSAGE-----".len())
        .any(|window| window == b"-----BEGIN PGP MESSAGE-----")
    {
        return true;
    }
    if first & 0x80 == 0 {
        return false;
    }
    let tag = if first & 0x40 != 0 {
        first & 0x3F
    } else {
        (first >> 2) & 0x0F
    };
    matches!(tag, 1 | 3 | 18)
}

/// The integrity-protected password-envelope version this build can open.
pub fn password_envelope_version(bytes: &[u8]) -> Option<u8> {
    if !has_openpgp_encrypted_prefix(bytes) {
        return None;
    }
    let summary = crate::detached_sig::inspect_openpgp_message(bytes).ok()?;
    if !summary.has_skesk_password {
        return None;
    }
    match summary.seipd_version {
        Some(2) => Some(2),
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        Some(1) => Some(1),
        _ => None,
    }
}

pub fn decrypt_password_envelope(
    bytes: &[u8],
    password: &str,
) -> Result<(Vec<u8>, Option<String>, &'static str), String> {
    let (plaintext, filename, format) = match password_envelope_version(bytes) {
        Some(2) => {
            let (plaintext, filename) = decrypt_openpgp_v6_password(bytes, password)?;
            (plaintext, filename, "OpenPGP-v6-AES-256-GCM")
        }
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        Some(1) => {
            let (plaintext, filename) =
                crate::openpgp_envelope::decrypt_legacy_password(bytes, password)?;
            (plaintext, filename, "OpenPGP-SEIPD-v1")
        }
        _ => return Err("unsupported OpenPGP password envelope".into()),
    };
    Ok((plaintext, filename, format))
}
