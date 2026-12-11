// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Policy checks for document signatures made with a registered OpenPGP key.

use pgp::{
    composed::{Deserializable, SignedPublicKey},
    packet::{Signature, SignatureType},
    types::{Duration, KeyDetails, Tag},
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

/// Check the selected signing key at the document signature time and at the
/// current time. Revocation checks use the locally supplied certificate.
pub fn validate_signing_key(
    certificate: &[u8],
    primary_fingerprint: &str,
    signer_fingerprint: &str,
    signed_at: Option<u32>,
) -> Result<(), String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs();
    let signed_at = u64::from(signed_at.ok_or("missing document signature creation time")?);
    if signed_at > now {
        return Err("document signature was created in the future".into());
    }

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
    let primary_signatures: Vec<_> = direct.chain(user_certifications).collect();
    let latest = |signatures: &[&Signature], at| {
        signatures
            .iter()
            .filter_map(|sig| created(sig))
            .filter(|time| *time <= at)
            .max()
    };
    for at in [signed_at, now] {
        let primary_created = u64::from(primary.created_at().as_secs());
        let primary_time = latest(&primary_signatures, at)
            .ok_or("missing valid OpenPGP primary key self-signature")?;
        if at < primary_created
            || primary_signatures
                .iter()
                .filter(|sig| created(sig) == Some(primary_time))
                .any(|sig| {
                    expired(primary_created, sig.key_expiration_time(), at)
                        || expired(primary_time, sig.signature_expiration_time(), at)
                })
        {
            return Err(
                "OpenPGP primary key or its self-signature has expired or is not yet valid".into(),
            );
        }
    }
    if signer_fingerprint == primary_fingerprint {
        return Ok(());
    }

    let subkey = cert
        .public_subkeys
        .iter()
        .find(|subkey| format!("{:X}", subkey.fingerprint()) == signer_fingerprint)
        .ok_or("signing subkey is absent from the registered certificate")?;
    if subkey.signatures.iter().any(|sig| {
        sig.typ() == Some(SignatureType::SubkeyRevocation)
            && sig.verify_subkey_binding(primary, &subkey.key).is_ok()
    }) {
        return Err("OpenPGP signing subkey is revoked".into());
    }
    let bindings: Vec<_> = subkey
        .signatures
        .iter()
        .filter(|sig| {
            sig.typ() == Some(SignatureType::SubkeyBinding)
                && sig.verify_subkey_binding(primary, &subkey.key).is_ok()
        })
        .collect();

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
