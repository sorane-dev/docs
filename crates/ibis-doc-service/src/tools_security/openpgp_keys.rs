// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;
use ibis_formats::detached_sig::{
    OpenPgpPublicKeyInfo, decode_ascii_armor, parse_openpgp_packets, parse_openpgp_public_key,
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

pub(super) fn add_openpgp_public_key(
    service: &mut Service,
    args: &Value,
) -> Result<Value, ToolError> {
    let directory = store(service)?;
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
    let destination = directory.join(format!("{expected}.pgp"));
    let mut staged = tempfile::NamedTempFile::new_in(directory)
        .map_err(|error| ToolError::invalid(error.to_string()))?;
    staged
        .write_all(&bytes)
        .map_err(|error| ToolError::invalid(error.to_string()))?;
    match staged.persist_noclobber(&destination) {
        Ok(_) => Ok(json!({"added": true, "key": key})),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            if read_key(&destination)? != bytes {
                return Err(ToolError::invalid(
                    "a different export of this key is already registered",
                ));
            }
            Ok(json!({"added": false, "key": key}))
        }
        Err(error) => Err(ToolError::invalid(error.to_string())),
    }
}

pub(super) fn list_openpgp_public_keys(
    service: &mut Service,
    _: &Value,
) -> Result<Value, ToolError> {
    let directory = store(service)?;
    let mut keys = Vec::new();
    for entry in fs::read_dir(directory).map_err(|error| ToolError::invalid(error.to_string()))? {
        let entry = entry.map_err(|error| ToolError::invalid(error.to_string()))?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("pgp") {
            continue;
        }
        if let Some(id) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|id| fingerprint(id).ok())
        {
            let (_, key) = load(service, &id)?;
            keys.push(key);
        }
    }
    keys.sort_unstable_by(|a, b| a.primary.fingerprint.cmp(&b.primary.fingerprint));
    Ok(json!({"keys": keys}))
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
    if report.crypto_valid
        && let Some(signer) = report.key_fingerprint.as_deref()
        && signer != id
    {
        match ibis_formats::openpgp_certificate::validate_signing_subkey(
            &key,
            &id,
            signer,
            report.created_unix,
        ) {
            Ok(()) => key_status = "valid_signing_subkey",
            Err(error) => {
                key_status = "invalid_signing_subkey";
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
