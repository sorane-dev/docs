// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;
use ibis_formats::detached_sig::{
    OpenPgpPublicKeyInfo, decode_ascii_armor, encode_ascii_armor, merge_openpgp_public_keys,
    parse_openpgp_packets, parse_openpgp_public_key,
};
use std::io::Read as _;

const MAX_KEY_BYTES: u64 = 1024 * 1024;

fn fingerprint(value: &str) -> Result<String, ToolError> {
    if matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(value.to_ascii_uppercase())
    } else {
        Err(ToolError::invalid("expected a full OpenPGP fingerprint"))
    }
}

fn store(service: &Service) -> Result<&Path, ToolError> {
    service.openpgp_key_store.as_deref().ok_or_else(|| {
        ToolError::invalid("OpenPGP key store is unavailable; start with --openpgp-key-store")
    })
}

fn read_key(path: &Path) -> Result<Vec<u8>, ToolError> {
    if !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        return Err(ToolError::invalid(
            "OpenPGP public key must be a regular file",
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_KEY_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| ToolError::invalid(format!("{}: {error}", path.display())))?;
    if bytes.len() as u64 > MAX_KEY_BYTES {
        return Err(ToolError::invalid("OpenPGP public key exceeds 1 MiB"));
    }
    Ok(bytes)
}

fn inspect(bytes: &[u8]) -> Result<OpenPgpPublicKeyInfo, ToolError> {
    let armor = if bytes.starts_with(b"-----BEGIN") {
        let armor = decode_ascii_armor(bytes).map_err(ToolError::invalid)?;
        if armor.label != "PGP PUBLIC KEY BLOCK" {
            return Err(ToolError::invalid("expected an OpenPGP public key block"));
        }
        Some(armor)
    } else {
        None
    };
    let raw = armor.as_ref().map_or(bytes, |armor| armor.body.as_slice());
    let packets = parse_openpgp_packets(raw).map_err(ToolError::invalid)?;
    let Some((primary, rest)) = packets.split_first() else {
        return Err(ToolError::invalid("missing OpenPGP public key"));
    };
    if primary.tag != 6
        || rest
            .iter()
            .any(|packet| !matches!(packet.tag, 2 | 13 | 14 | 17))
    {
        return Err(ToolError::invalid(
            "expected one public key and its associated packets",
        ));
    }
    parse_openpgp_public_key(raw).map_err(ToolError::invalid)
}

fn import_key(
    service: &Service,
    args: &Value,
) -> Result<(Vec<u8>, OpenPgpPublicKeyInfo), ToolError> {
    let expected = fingerprint(args.str_arg("fingerprint")?)?;
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["asc", "pgp", "gpg", "pub"],
        true,
    )?;
    let bytes = read_key(&path)?;
    let key = inspect(&bytes)?;
    if key.primary.fingerprint != expected {
        return Err(ToolError::invalid(
            "OpenPGP public key fingerprint does not match",
        ));
    }
    Ok((bytes, key))
}

pub fn inspect_openpgp_key_bytes(bytes: &[u8]) -> Result<OpenPgpPublicKeyInfo, String> {
    inspect(bytes).map_err(|e| e.to_string())
}

fn write_noclobber(destination: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
    {
        Ok(mut file) => {
            file.write_all(bytes)?;
            file.sync_all()?;
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

fn write_atomic_replace(
    directory: &Path,
    destination: &Path,
    bytes: &[u8],
) -> std::io::Result<()> {
    static NEXT_TMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = NEXT_TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = directory.join(format!(".openpgp-tmp-{}-{seq}", std::process::id()));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

pub fn add_key_bytes_to_dir(
    directory: &Path,
    bytes: &[u8],
    expected_fp: Option<&str>,
) -> Result<(bool, OpenPgpPublicKeyInfo), String> {
    fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let key = inspect(bytes).map_err(|e| e.to_string())?;
    if let Some(raw_fp) = expected_fp {
        let expected = fingerprint(raw_fp).map_err(|e| e.to_string())?;
        if key.primary.fingerprint != expected {
            return Err("OpenPGP public key fingerprint does not match".to_string());
        }
    }
    let id = &key.primary.fingerprint;
    let destination = directory.join(format!("{id}.pgp"));
    if write_noclobber(&destination, bytes).map_err(|e| e.to_string())? {
        return Ok((true, key));
    }
    if read_key(&destination).map_err(|e| e.to_string())? != bytes {
        return Err(
            "a different export is already registered; use app_update_openpgp_public_key"
                .to_string(),
        );
    }
    Ok((false, key))
}

pub fn update_key_bytes_in_dir(
    directory: &Path,
    update: &[u8],
    expected_fp: Option<&str>,
) -> Result<(bool, OpenPgpPublicKeyInfo), String> {
    let key = inspect(update).map_err(|e| e.to_string())?;
    let id = match expected_fp {
        Some(raw_fp) => {
            let expected = fingerprint(raw_fp).map_err(|e| e.to_string())?;
            if key.primary.fingerprint != expected {
                return Err("OpenPGP public key fingerprint does not match".to_string());
            }
            expected
        }
        None => key.primary.fingerprint.clone(),
    };
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(format!("{id}.lock")))
        .map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;

    let existing = read_key(&directory.join(format!("{id}.pgp"))).map_err(|e| e.to_string())?;
    let canonical_existing = merge_openpgp_public_keys(&existing, &existing)?;
    let merged = merge_openpgp_public_keys(&canonical_existing, update)?;
    if merged.len() as u64 > MAX_KEY_BYTES {
        return Err("merged OpenPGP public key exceeds 1 MiB".to_string());
    }
    let updated_key = inspect(&merged).map_err(|e| e.to_string())?;
    if canonical_existing == merged {
        return Ok((false, updated_key));
    }

    write_atomic_replace(directory, &directory.join(format!("{id}.pgp")), &merged)
        .map_err(|e| e.to_string())?;
    Ok((true, updated_key))
}

pub fn export_key_from_dir(directory: &Path, fp: &str) -> Result<(String, String), String> {
    let id = fingerprint(fp).map_err(|e| e.to_string())?;
    let path = directory.join(format!("{id}.pgp"));
    let bytes = read_key(&path).map_err(|e| e.to_string())?;
    let key = inspect(&bytes).map_err(|e| e.to_string())?;
    if key.primary.fingerprint != id {
        return Err("stored public key fingerprint does not match".to_string());
    }
    let raw = if bytes.starts_with(b"-----BEGIN") {
        decode_ascii_armor(&bytes)?.body
    } else {
        bytes
    };
    Ok((id, encode_ascii_armor("PGP PUBLIC KEY BLOCK", &raw)))
}

pub fn list_keys_in_dir(directory: &Path) -> Result<Vec<OpenPgpPublicKeyInfo>, String> {
    if !directory.exists() {
        return Ok(Vec::new());
    }
    let mut keys = Vec::new();
    for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("pgp") {
            continue;
        }
        if let Some(id) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|id| fingerprint(id).ok())
        {
            let bytes = read_key(&path).map_err(|e| e.to_string())?;
            let key = inspect(&bytes).map_err(|e| e.to_string())?;
            if key.primary.fingerprint != id {
                return Err("stored public key fingerprint does not match".to_string());
            }
            keys.push(key);
        }
    }
    keys.sort_unstable_by(|a, b| a.primary.fingerprint.cmp(&b.primary.fingerprint));
    Ok(keys)
}

pub fn remove_key_from_dir(directory: &Path, fp: &str) -> Result<String, String> {
    let id = fingerprint(fp).map_err(|e| e.to_string())?;
    let path = directory.join(format!("{id}.pgp"));
    if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
        return Err(format!("OpenPGP public key {id} is not registered"));
    }
    fs::remove_file(&path).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(directory.join(format!("{id}.lock")));
    Ok(id)
}

pub(super) fn add_openpgp_public_key(
    service: &mut Service,
    args: &Value,
) -> Result<Value, ToolError> {
    let directory = store(service)?;
    let (bytes, key) = import_key(service, args)?;
    let expected = &key.primary.fingerprint;
    let destination = directory.join(format!("{expected}.pgp"));
    if write_noclobber(&destination, &bytes)
        .map_err(|error| ToolError::invalid(error.to_string()))?
    {
        return Ok(json!({"added": true, "key": key}));
    }
    if read_key(&destination)? != bytes {
        return Err(ToolError::invalid(
            "a different export is already registered; use app_update_openpgp_public_key",
        ));
    }
    Ok(json!({"added": false, "key": key}))
}

pub(super) fn update_openpgp_public_key(
    service: &mut Service,
    args: &Value,
) -> Result<Value, ToolError> {
    let directory = store(service)?;
    let (update, key) = import_key(service, args)?;
    let id = &key.primary.fingerprint;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(format!("{id}.lock")))
        .map_err(|error| ToolError::invalid(error.to_string()))?;
    lock.lock()
        .map_err(|error| ToolError::invalid(error.to_string()))?;

    let (existing, _) = load(service, id)?;
    let canonical_existing =
        merge_openpgp_public_keys(&existing, &existing).map_err(ToolError::invalid)?;
    let merged =
        merge_openpgp_public_keys(&canonical_existing, &update).map_err(ToolError::invalid)?;
    if merged.len() as u64 > MAX_KEY_BYTES {
        return Err(ToolError::invalid(
            "merged OpenPGP public key exceeds 1 MiB",
        ));
    }
    let key = inspect(&merged)?;
    if canonical_existing == merged {
        return Ok(json!({"updated": false, "key": key}));
    }

    write_atomic_replace(&directory, &directory.join(format!("{id}.pgp")), &merged)
        .map_err(|error| ToolError::invalid(error.to_string()))?;
    Ok(json!({"updated": true, "key": key}))
}

pub(super) fn export_openpgp_public_key(
    service: &mut Service,
    args: &Value,
) -> Result<Value, ToolError> {
    let id = fingerprint(args.str_arg("fingerprint")?)?;
    let (bytes, _) = load(service, &id)?;
    let raw = if bytes.starts_with(b"-----BEGIN") {
        decode_ascii_armor(&bytes).map_err(ToolError::invalid)?.body
    } else {
        bytes
    };
    Ok(json!({
        "fingerprint": id,
        "public_key": encode_ascii_armor("PGP PUBLIC KEY BLOCK", &raw),
    }))
}

pub(super) fn list_openpgp_public_keys(
    service: &mut Service,
    _: &Value,
) -> Result<Value, ToolError> {
    let directory = store(service)?;
    let keys = list_keys_in_dir(directory).map_err(ToolError::invalid)?;
    Ok(json!({"keys": keys}))
}

pub(super) fn remove_openpgp_public_key(
    service: &mut Service,
    args: &Value,
) -> Result<Value, ToolError> {
    let directory = store(service)?;
    let id = remove_key_from_dir(directory, args.str_arg("fingerprint")?)
        .map_err(ToolError::invalid)?;
    Ok(json!({"removed": true, "fingerprint": id}))
}

fn load(service: &Service, id: &str) -> Result<(Vec<u8>, OpenPgpPublicKeyInfo), ToolError> {
    let path = store(service)?.join(format!("{id}.pgp"));
    let bytes = read_key(&path)?;
    let key = inspect(&bytes)?;
    if key.primary.fingerprint != id {
        return Err(ToolError::invalid(
            "stored public key fingerprint does not match",
        ));
    }
    Ok((bytes, key))
}

pub(super) fn load_encryption_recipients(
    service: &Service,
    args: &Value,
) -> Result<Vec<(String, Vec<u8>)>, ToolError> {
    let ids = args
        .get("registered_recipients")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            ToolError::invalid("registered_recipients must be an array of fingerprints")
        })?;
    if ids.is_empty() || ids.len() > 32 {
        return Err(ToolError::invalid(
            "OpenPGP encryption requires between 1 and 32 recipients",
        ));
    }
    let mut recipients = Vec::new();
    for value in ids {
        let id = fingerprint(
            value
                .as_str()
                .ok_or_else(|| ToolError::invalid("expected a fingerprint string"))?,
        )?;
        if !recipients.iter().any(|(known, _)| known == &id) {
            let (key, _) = load(service, &id)?;
            recipients.push((id, key));
        }
    }
    Ok(recipients)
}

pub(super) fn verify_registered(
    service: &Service,
    id: &str,
    document: &[u8],
    signature: &[u8],
) -> Result<Value, ToolError> {
    use ibis_formats::detached_sig::{DetachedSignatureFormat, verify_openpgp_detached};
    let id = fingerprint(id)?;
    let (key, _) = load(service, &id)?;
    let mut report = verify_openpgp_detached(document, signature, Some(&key));
    if report.format == DetachedSignatureFormat::OpenPgpCleartext && document != signature {
        return Err(ToolError::invalid(
            "the cleartext-signed message must be the document itself",
        ));
    }
    let mut key_status = "unchecked";
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    if report.crypto_valid
        && let Some(signer) = report.key_fingerprint.as_deref()
    {
        match ibis_formats::openpgp_certificate::validate_signing_key(
            &key,
            &id,
            signer,
            report.created_unix,
        ) {
            Ok(()) if signer == id => key_status = "valid_primary_key",
            Ok(()) => key_status = "valid_signing_subkey",
            Err(error) => {
                key_status = if signer == id {
                    "invalid_primary_key"
                } else {
                    "invalid_signing_subkey"
                };
                report.verified = false;
                report.errors.push(error);
            }
        }
    }
    report.signer_identity = None;
    report.trusted_signer_matched = None;
    report.warnings.push(
        "User ID ownership and revocation information outside the registered certificate are unchecked.".into(),
    );
    let registered_key_matched = report.verified;
    Ok(json!({
        "verification": report,
        "registered_primary_fingerprint": id,
        "registered_key_matched": registered_key_matched,
        "registered_key_status": key_status,
    }))
}
