// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Policy checks for document signatures made with a registered OpenPGP key.

use pgp::{
    composed::{Deserializable, SignedPublicKey, SignedPublicSubKey},
    packet::{Signature, SignatureType},
    types::{Duration, KeyDetails, KeyVersion, Tag},
};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::detached_sig::decode_ascii_armor;

fn created(signature: &Signature) -> Option<u64> {
    signature.created().map(|time| u64::from(time.as_secs()))
}

fn expired(start: u64, lifetime: Option<Duration>, at: u64) -> bool {
    lifetime.is_some_and(|duration| {
        duration.as_secs() != 0 && at.saturating_sub(start) >= u64::from(duration.as_secs())
    })
}

pub(crate) fn unix_time() -> Result<u64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_secs())
        .map_err(|error| error.to_string())
}

pub(crate) fn parse_certificate(
    certificate: &[u8],
    primary_fingerprint: &str,
) -> Result<SignedPublicKey, String> {
    let armor = certificate
        .starts_with(b"-----BEGIN")
        .then(|| decode_ascii_armor(certificate))
        .transpose()?;
    let raw = armor
        .as_ref()
        .map_or(certificate, |armor| armor.body.as_slice());
    let cert = SignedPublicKey::from_bytes(raw)
        .map_err(|error| format!("cannot parse OpenPGP certificate: {error}"))?;
    let primary = &cert.primary_key;
    if format!("{:X}", primary.fingerprint()) != primary_fingerprint {
        return Err("OpenPGP certificate fingerprint does not match the registered key".into());
    }
    Ok(cert)
}

fn primary_signatures(cert: &SignedPublicKey) -> Result<Vec<&Signature>, String> {
    let primary = &cert.primary_key;
    if cert.details.revocation_signatures.iter().any(|sig| {
        sig.typ() == Some(SignatureType::KeyRevocation) && sig.verify_key(primary).is_ok()
    }) {
        return Err("registered OpenPGP primary key is revoked".into());
    }

    let direct = cert
        .details
        .direct_signatures
        .iter()
        .filter(|sig| sig.typ() == Some(SignatureType::Key) && sig.verify_key(primary).is_ok());
    let user_certifications = cert.details.users.iter().flat_map(|user| {
        user.signatures.iter().filter(|sig| {
            sig.is_certification()
                && sig
                    .verify_certification(primary, Tag::UserId, &user.id)
                    .is_ok()
        })
    });
    Ok(direct.chain(user_certifications).collect())
}

fn latest(signatures: &[&Signature], at: u64) -> Option<u64> {
    signatures
        .iter()
        .filter_map(|sig| created(sig))
        .filter(|time| *time <= at)
        .max()
}

fn check_primary(signatures: &[&Signature], key_created: u64, at: u64) -> Result<u64, String> {
    let time = latest(signatures, at).ok_or("missing valid OpenPGP primary key self-signature")?;
    if at < key_created
        || signatures
            .iter()
            .filter(|sig| created(sig) == Some(time))
            .any(|sig| {
                expired(key_created, sig.key_expiration_time(), at)
                    || expired(time, sig.signature_expiration_time(), at)
            })
    {
        return Err(
            "OpenPGP primary key or its self-signature has expired or is not yet valid".into(),
        );
    }
    Ok(time)
}

fn subkey_bindings<'a>(
    cert: &SignedPublicKey,
    subkey: &'a SignedPublicSubKey,
) -> Result<Vec<&'a Signature>, String> {
    let primary = &cert.primary_key;
    if subkey.signatures.iter().any(|sig| {
        sig.typ() == Some(SignatureType::SubkeyRevocation)
            && sig.verify_subkey_binding(primary, &subkey.key).is_ok()
    }) {
        return Err("OpenPGP subkey is revoked".into());
    }
    Ok(subkey
        .signatures
        .iter()
        .filter(|sig| {
            sig.typ() == Some(SignatureType::SubkeyBinding)
                && sig.verify_subkey_binding(primary, &subkey.key).is_ok()
        })
        .collect())
}

/// Check the selected signing key at the document signature time and at the
/// current time. Revocation checks use the locally supplied certificate.
pub fn validate_signing_key(
    certificate: &[u8],
    primary_fingerprint: &str,
    signer_fingerprint: &str,
    signed_at: Option<u32>,
) -> Result<(), String> {
    let now = unix_time()?;
    let signed_at = u64::from(signed_at.ok_or("missing document signature creation time")?);
    if signed_at > now {
        return Err("document signature was created in the future".into());
    }

    let cert = parse_certificate(certificate, primary_fingerprint)?;
    let primary = &cert.primary_key;
    let primary_signatures = primary_signatures(&cert)?;
    for at in [signed_at, now] {
        check_primary(
            &primary_signatures,
            u64::from(primary.created_at().as_secs()),
            at,
        )?;
    }
    if signer_fingerprint == primary_fingerprint {
        return Ok(());
    }

    let subkey = cert
        .public_subkeys
        .iter()
        .find(|subkey| format!("{:X}", subkey.fingerprint()) == signer_fingerprint)
        .ok_or("signing subkey is absent from the registered certificate")?;
    let bindings = subkey_bindings(&cert, subkey)?;

    for at in [signed_at, now] {
        let subkey_created = u64::from(subkey.created_at().as_secs());
        let binding_time = latest(&bindings, at).ok_or("missing valid OpenPGP subkey binding")?;
        if at < subkey_created
            || bindings
                .iter()
                .filter(|sig| created(sig) == Some(binding_time))
                .any(|sig| {
                    !sig.key_flags().sign()
                        || expired(subkey_created, sig.key_expiration_time(), at)
                        || expired(binding_time, sig.signature_expiration_time(), at)
                        || !sig.embedded_signature().is_some_and(|back| {
                            back.verify_primary_key_binding(&subkey.key, primary)
                                .is_ok()
                        })
                })
        {
            return Err("OpenPGP subkey lacks a valid signing binding or has expired".into());
        }
    }
    Ok(())
}

pub(crate) enum EncryptionRecipient<'a> {
    Primary(&'a pgp::packet::PublicKey),
    Subkey(&'a SignedPublicSubKey),
}

pub(crate) fn encryption_recipient(
    cert: &SignedPublicKey,
    now: u64,
) -> Result<EncryptionRecipient<'_>, String> {
    use pgp::crypto::public_key::PublicKeyAlgorithm::{ECDH, RSA, RSAEncrypt};
    let primary = &cert.primary_key;
    if primary.version() != KeyVersion::V4 {
        return Err("OpenPGP recipient encryption currently requires a v4 certificate".into());
    }
    let signatures = primary_signatures(cert)?;
    let primary_time = check_primary(&signatures, u64::from(primary.created_at().as_secs()), now)?;
    let allows_encryption = |sig: &Signature| {
        let flags = sig.key_flags();
        flags.encrypt_comms() || flags.encrypt_storage()
    };

    let selected = cert
        .public_subkeys
        .iter()
        .filter(|subkey| {
            let start = u64::from(subkey.created_at().as_secs());
            if start > now
                || subkey.version() != KeyVersion::V4
                || !matches!(subkey.algorithm(), ECDH | RSA | RSAEncrypt)
            {
                return false;
            }
            let Ok(bindings) = subkey_bindings(cert, subkey) else {
                return false;
            };
            let Some(time) = latest(&bindings, now) else {
                return false;
            };
            bindings
                .iter()
                .filter(|sig| created(sig) == Some(time))
                .all(|sig| {
                    allows_encryption(sig)
                        && !expired(start, sig.key_expiration_time(), now)
                        && !expired(time, sig.signature_expiration_time(), now)
                })
        })
        .max_by_key(|subkey| (subkey.created_at(), format!("{:X}", subkey.fingerprint())));
    if let Some(subkey) = selected {
        return Ok(EncryptionRecipient::Subkey(subkey));
    }
    if matches!(primary.algorithm(), ECDH | RSA | RSAEncrypt)
        && signatures
            .iter()
            .filter(|sig| created(sig) == Some(primary_time))
            .all(|sig| allows_encryption(sig))
    {
        return Ok(EncryptionRecipient::Primary(primary));
    }
    Err("OpenPGP certificate has no usable encryption key".into())
}
