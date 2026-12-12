// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The seal of the AI keys (2026-12-01, the user's decision). An API key is not kept in the operating system's vault (the macOS keychain asks the person again at
//! every update of an app that is signed only for the occasion) but in the settings file, encrypted: AES-256-GCM with a key of 32 random bytes made the first time a
//! key is saved and kept in a file of its own beside the settings file (`ai-key-seal.bin`, readable by its owner only; on Windows the folder's own access list). The
//! two files are apart so that one of them alone (pasted into a chat, copied in a backup) gives nothing. The way it is done is public (the source is), so this is a
//! lock against a program that reads the settings file as it is and an eye that happens to fall on it, not against one that takes both files.
//! Each key has a nonce of its own and is bound to its connection (the connection's id is the associated data): a sealed key put under another connection does not open.
//! What is in the settings file is `base64(nonce ++ ciphertext)` under `ai.key-sealed.<id>`.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;

/// Why a key cannot be sealed or opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SealError {
    /// There is no seal key (it was deleted, or the settings were moved without it).
    NoSeal,
    /// The seal key or the sealed API key is not what it was made as (cut, changed, from another seal).
    Damaged,
    /// The storage does not take the seal key (e.g. read-only folder, blocked browser storage, or host mode).
    Unavailable(String),
}

const NONCE: usize = 12;

#[cfg(not(target_family = "wasm"))]
mod store {
    use super::SealError;
    use std::path::PathBuf;

    const FILE: &str = "ai-key-seal.bin";

    /// The seal file beside the settings file of `dir` (the settings folder; `None` when none is decided: the browser's memory-only settings).
    fn path_in(dir: Option<PathBuf>) -> Option<PathBuf> {
        dir.map(|dir| dir.join(FILE))
    }

    pub(super) fn read_master() -> Result<[u8; 32], SealError> {
        read_master_in(ibis_office_base::settings::directory())
    }

    pub(super) fn read_master_in(dir: Option<std::path::PathBuf>) -> Result<[u8; 32], SealError> {
        let path = path_in(dir).ok_or_else(|| SealError::Unavailable("no settings folder".into()))?;
        match std::fs::read(&path) {
            Ok(bytes) => <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| SealError::Damaged),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(SealError::NoSeal),
            Err(error) => Err(SealError::Unavailable(error.to_string())),
        }
    }

    pub(super) fn make_master() -> Result<[u8; 32], SealError> {
        make_master_in(ibis_office_base::settings::directory())
    }

    pub(super) fn make_master_in(dir: Option<std::path::PathBuf>) -> Result<[u8; 32], SealError> {
        let path = path_in(dir).ok_or_else(|| SealError::Unavailable("no settings folder".into()))?;
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|error| SealError::Unavailable(error.to_string()))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|error| SealError::Unavailable(error.to_string()))?;
        }
        let temp = path.with_extension("tmp");
        write_private(&temp, &key).map_err(|error| SealError::Unavailable(error.to_string()))?;
        std::fs::rename(&temp, &path).map_err(|error| {
            let _ = std::fs::remove_file(&temp);
            SealError::Unavailable(error.to_string())
        })?;
        Ok(key)
    }

    #[cfg(unix)]
    fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
        file.write_all(bytes)
    }

    #[cfg(not(unix))]
    fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
        // The access list of the folder (the user's own application data) is what keeps it private.
        std::fs::write(path, bytes)
    }
}

#[cfg(target_family = "wasm")]
mod store {
    use super::SealError;
    use base64::Engine as _;

    /// Origin-scoped seal key stored separately from `ibis-office.settings` in standalone browser mode.
    const WEB_SEAL_KEY: &str = "sorane.ai.key-seal.v1";

    pub(super) fn read_master() -> Result<[u8; 32], SealError> {
        if crate::host::is_connected() {
            return Err(SealError::Unavailable("host-managed AI".into()));
        }
        let Some(encoded) = crate::web::local_storage_get(WEB_SEAL_KEY) else {
            return Err(SealError::NoSeal);
        };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded.trim())
            .map_err(|_| SealError::Damaged)?;
        <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| SealError::Damaged)
    }

    pub(super) fn make_master() -> Result<[u8; 32], SealError> {
        if crate::host::is_connected() {
            return Err(SealError::Unavailable("host-managed AI".into()));
        }
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|error| SealError::Unavailable(error.to_string()))?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(key);
        crate::web::local_storage_try_set(WEB_SEAL_KEY, &encoded)
            .map_err(SealError::Unavailable)?;
        Ok(key)
    }
}

/// Seal `plain` for connection `id` with `master`, with the given nonce (a pure function, for the tests).
pub fn seal_with(master: &[u8; 32], id: &str, plain: &str, nonce: [u8; NONCE]) -> String {
    let cipher = Aes256Gcm::new_from_slice(master).expect("32 bytes");
    let sealed = cipher.encrypt(Nonce::from_slice(&nonce), Payload { msg: plain.as_bytes(), aad: id.as_bytes() }).expect("AES-GCM encrypts");
    let mut out = nonce.to_vec();
    out.extend(sealed);
    base64::engine::general_purpose::STANDARD.encode(out)
}

/// Open what `seal_with` made.
pub fn open_with(master: &[u8; 32], id: &str, sealed: &str) -> Result<String, SealError> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(sealed.trim()).map_err(|_| SealError::Damaged)?;
    if bytes.len() <= NONCE {
        return Err(SealError::Damaged);
    }
    let (nonce, body) = bytes.split_at(NONCE);
    let cipher = Aes256Gcm::new_from_slice(master).expect("32 bytes");
    let plain = cipher.decrypt(Nonce::from_slice(nonce), Payload { msg: body, aad: id.as_bytes() }).map_err(|_| SealError::Damaged)?;
    String::from_utf8(plain).map_err(|_| SealError::Damaged)
}

/// Seal the key of connection `id` (the seal is made the first time; one that is cut or changed is made again: what it sealed is lost already).
pub fn seal(id: &str, plain: &str) -> Result<String, SealError> {
    let master = match store::read_master() {
        Ok(key) => key,
        Err(SealError::NoSeal | SealError::Damaged) => store::make_master()?,
        Err(error) => return Err(error),
    };
    let mut nonce = [0u8; NONCE];
    getrandom::fill(&mut nonce).map_err(|error| SealError::Unavailable(error.to_string()))?;
    Ok(seal_with(&master, id, plain, nonce))
}

#[cfg(test)]
pub fn seal_in(dir: Option<std::path::PathBuf>, id: &str, plain: &str) -> Result<String, SealError> {
    let master = match store::read_master_in(dir.clone()) {
        Ok(key) => key,
        Err(SealError::NoSeal | SealError::Damaged) => store::make_master_in(dir)?,
        Err(error) => return Err(error),
    };
    let mut nonce = [0u8; NONCE];
    getrandom::fill(&mut nonce).map_err(|error| SealError::Unavailable(error.to_string()))?;
    Ok(seal_with(&master, id, plain, nonce))
}

/// Whether there is a seal that can be used (it is there and has the size of a key): looked at without opening any key.
pub fn seal_file_ok() -> bool {
    store::read_master().is_ok()
}

/// Open the sealed key of connection `id`.
pub fn open(id: &str, sealed: &str) -> Result<String, SealError> {
    let master = store::read_master()?;
    open_with(&master, id, sealed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_round_trips_and_is_not_in_the_text() {
        let master = [7u8; 32];
        let sealed = seal_with(&master, "c1", "sk-secret-VALUE", [1u8; 12]);
        assert!(!sealed.contains("sk-secret-VALUE"));
        assert_eq!(open_with(&master, "c1", &sealed).as_deref(), Ok("sk-secret-VALUE"));
    }

    #[test]
    fn another_nonce_makes_another_text_and_another_connection_does_not_open_it() {
        let master = [7u8; 32];
        let a = seal_with(&master, "c1", "same", [1u8; 12]);
        let b = seal_with(&master, "c2", "same", [2u8; 12]);
        assert_ne!(a, b);
        assert_eq!(open_with(&master, "c2", &a), Err(SealError::Damaged), "bound to its connection");
    }

    #[test]
    fn another_seal_or_a_cut_text_does_not_open() {
        let sealed = seal_with(&[7u8; 32], "c1", "x", [1u8; 12]);
        assert_eq!(open_with(&[8u8; 32], "c1", &sealed), Err(SealError::Damaged));
        assert_eq!(open_with(&[7u8; 32], "c1", &sealed[..sealed.len() - 4]), Err(SealError::Damaged));
        assert_eq!(open_with(&[7u8; 32], "c1", "not base64 !!"), Err(SealError::Damaged));
        assert_eq!(open_with(&[7u8; 32], "c1", ""), Err(SealError::Damaged));
    }
}
