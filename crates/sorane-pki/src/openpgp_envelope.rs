// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::io::Read as _;

use pgp::{
    composed::{DecryptionOptions, Esk, Message, MessageBuilder, TheRing},
    crypto::sym::SymmetricKeyAlgorithm,
    packet::SymKeyEncryptedSessionKey,
    types::{KeyDetails, Seipdv1ReadMode, StringToKey},
};
use rand::{
    RngCore as _, SeedableRng as _,
    rngs::{OsRng, StdRng},
};

use crate::{
    detached_sig::encode_ascii_armor,
    openpgp_certificate::{
        EncryptionRecipient, encryption_recipient, parse_certificate, unix_time,
    },
};

const MAX_DOCUMENT_BYTES: usize = 200 * 1024 * 1024;

pub(crate) fn decrypt_legacy_password(
    input: &[u8],
    password: &str,
) -> Result<(Vec<u8>, Option<String>), String> {
    if input.len() > MAX_DOCUMENT_BYTES {
        return Err("OpenPGP encrypted input exceeds the 200 MiB limit".into());
    }
    let (encrypted, _) = Message::from_reader(input).map_err(|error| error.to_string())?;
    let Message::Encrypted { esk, .. } = &encrypted else {
        return Err("expected an OpenPGP encrypted message".into());
    };
    let mut password_slots = esk.iter().filter_map(|slot| match slot {
        Esk::SymKeyEncryptedSessionKey(slot) => Some(slot),
        _ => None,
    });
    if !matches!(
        password_slots.next(),
        Some(SymKeyEncryptedSessionKey::V4 {
            s2k: StringToKey::Simple { .. }
                | StringToKey::Salted { .. }
                | StringToKey::IteratedAndSalted { .. },
            ..
        })
    ) || password_slots.next().is_some()
    {
        return Err("expected one supported OpenPGP v4 password packet".into());
    }
    let password = password.into();
    let ring = TheRing {
        message_password: vec![&password],
        decrypt_options: DecryptionOptions::new().set_seipdv1_read_mode(
            Seipdv1ReadMode::CheckFirst {
                max_message_size: MAX_DOCUMENT_BYTES,
            },
        ),
        ..Default::default()
    };
    let (mut message, _) = encrypted
        .decrypt_the_ring(ring, true)
        .map_err(|_| "OpenPGP password or message integrity check failed")?;
    if message.is_compressed() {
        message = message.decompress().map_err(|error| error.to_string())?;
    }
    if !message.is_literal() {
        return Err("expected one OpenPGP literal document".into());
    }
    let filename = message
        .literal_data_header()
        .and_then(|header| std::str::from_utf8(header.file_name()).ok())
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let mut plaintext = Vec::new();
    message
        .take(MAX_DOCUMENT_BYTES as u64 + 1)
        .read_to_end(&mut plaintext)
        .map_err(|error| error.to_string())?;
    if plaintext.len() > MAX_DOCUMENT_BYTES {
        return Err("OpenPGP plaintext exceeds the 200 MiB limit".into());
    }
    Ok((plaintext, filename))
}

/// Produce a GnuPG-compatible, integrity-protected message for registered v4 certificates.
pub fn encrypt_openpgp_recipients(
    plaintext: &[u8],
    filename: &str,
    recipients: &[(&str, &[u8])],
    armored: bool,
) -> Result<(Vec<u8>, Vec<String>), String> {
    if recipients.is_empty() || recipients.len() > 32 {
        return Err("OpenPGP encryption requires between 1 and 32 recipients".into());
    }
    if plaintext.len() > MAX_DOCUMENT_BYTES {
        return Err("OpenPGP plaintext exceeds the 200 MiB limit".into());
    }
    let mut seed = <StdRng as rand::SeedableRng>::Seed::default();
    OsRng
        .try_fill_bytes(&mut seed)
        .map_err(|error| error.to_string())?;
    let mut rng = StdRng::from_seed(seed);
    let mut builder = MessageBuilder::from_reader(filename.to_owned(), plaintext)
        .seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
    let now = unix_time()?;
    let mut fingerprints = Vec::new();
    for (fingerprint, bytes) in recipients {
        let certificate = parse_certificate(bytes, fingerprint)?;
        let recipient = encryption_recipient(&certificate, now)
            .map_err(|error| format!("{fingerprint}: {error}"))?;
        let encryption_fingerprint = match recipient {
            EncryptionRecipient::Primary(key) => {
                builder
                    .encrypt_to_key(&mut rng, key)
                    .map_err(|error| error.to_string())?;
                key.fingerprint()
            }
            EncryptionRecipient::Subkey(key) => {
                builder
                    .encrypt_to_key(&mut rng, key)
                    .map_err(|error| error.to_string())?;
                key.fingerprint()
            }
        };
        fingerprints.push(format!("{encryption_fingerprint:X}"));
    }
    let bytes = builder
        .to_vec(&mut rng)
        .map_err(|error| error.to_string())?;
    let bytes = if armored {
        encode_ascii_armor("PGP MESSAGE", &bytes).into_bytes()
    } else {
        bytes
    };
    Ok((bytes, fingerprints))
}
