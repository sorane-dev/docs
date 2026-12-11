// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! RFC 9580 OpenPGP v6 symmetric-key AEAD encryption & decryption
//! (Tag 3 v6 SKESK + Tag 18 v2 SEIPD with AES-256-GCM, Iterated & Salted SHA-256 S2K,
//! and HKDF-SHA256) for format-agnostic protection of Markdown, CSV, JSON, PDF, and OOXML.

use sha2::{Digest, Sha256};

use crate::detached_sig::{decode_ascii_armor, encode_ascii_armor, parse_openpgp_packets};

const CIPHER_AES256: u8 = 9;
const AEAD_GCM: u8 = 3;
const HASH_SHA256: u8 = 8;
const S2K_ITERATED_SALTED: u8 = 3;
/// Default RFC 4880/9580 S2K coded count `0xE0` -> `(16 + 0) << (0 + 6 + 14) = 16 MiB` of SHA-256 work.
const DEFAULT_S2K_CODED_COUNT: u8 = 0xE0;
/// SEIPD v2 chunk size exponent `10` -> `1 << (10 + 6) = 65536` bytes (64 KiB).
const SEIPD_V2_CHUNK_EXP: u8 = 10;
const SEIPD_V2_CHUNK_SIZE: usize = 1usize << (SEIPD_V2_CHUNK_EXP as usize + 6);
const GCM_TAG_LEN: usize = 16;

fn decode_s2k_count(c: u8) -> usize {
    let mantissa = 16usize + ((c & 0x0F) as usize);
    let exp = ((c >> 4) as usize) + 6;
    mantissa.saturating_mul(1usize << exp.min(26))
}

/// RFC 4880 §3.7.1.3 Iterated and Salted S2K using SHA-256 (32-byte key output).
fn s2k_iterated_salted_sha256(password: &str, salt: &[u8; 8], coded_count: u8) -> [u8; 32] {
    let mut combined = Vec::with_capacity(8 + password.len());
    combined.extend_from_slice(salt);
    combined.extend_from_slice(password.as_bytes());
    let target = decode_s2k_count(coded_count).max(combined.len());

    let mut hasher = Sha256::new();
    let mut fed = 0usize;
    while fed < target {
        let remaining = target - fed;
        if remaining >= combined.len() {
            hasher.update(&combined);
            fed += combined.len();
        } else {
            hasher.update(&combined[..remaining]);
            fed += remaining;
        }
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn write_packet(out: &mut Vec<u8>, tag: u8, body: &[u8]) {
    out.push(0xC0 | (tag & 0x3F));
    if body.len() < 192 {
        out.push(body.len() as u8);
    } else if body.len() < 8384 {
        let adj = body.len() - 192;
        out.push(((adj >> 8) + 192) as u8);
        out.push((adj & 0xFF) as u8);
    } else {
        out.push(255);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    }
    out.extend_from_slice(body);
}

fn hkdf_sha256(ikm: &[u8], salt: &[u8], info: &[u8], out: &mut [u8]) {
    let hk = hkdf::Hkdf::<Sha256>::new(Some(salt), ikm);
    hk.expand(info, out).expect("HKDF expand");
}

fn aes256_gcm_seal(key: &[u8; 32], nonce12: [u8; 12], aad: &[u8], pt: &[u8]) -> Result<Vec<u8>, String> {
    use aes_gcm::{Aes256Gcm, KeyInit as _, Nonce, aead::{Aead as _, Payload}};
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|_| "invalid AES-256-GCM key".to_string())?;
    cipher
        .encrypt(Nonce::from_slice(&nonce12), Payload { msg: pt, aad })
        .map_err(|_| "AES-256-GCM seal failed".to_string())
}

fn aes256_gcm_open(key: &[u8; 32], nonce12: [u8; 12], aad: &[u8], ct: &[u8]) -> Result<Vec<u8>, String> {
    use aes_gcm::{Aes256Gcm, KeyInit as _, Nonce, aead::{Aead as _, Payload}};
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|_| "invalid AES-256-GCM key".to_string())?;
    cipher
        .decrypt(Nonce::from_slice(&nonce12), Payload { msg: ct, aad })
        .map_err(|_| "wrong password or tampered OpenPGP ciphertext".to_string())
}

fn xor_chunk_nonce(base_nonce: &[u8; 12], chunk_index: u64) -> [u8; 12] {
    let mut n = *base_nonce;
    let idx = chunk_index.to_be_bytes();
    for i in 0..8 {
        n[4 + i] ^= idx[i];
    }
    n
}

fn wrap_literal_data_packet(plaintext: &[u8], filename: &str, created_unix: u32) -> Vec<u8> {
    let fname_bytes = filename.as_bytes();
    let fname_len = fname_bytes.len().min(255);
    let mut lit_body = Vec::with_capacity(6 + fname_len + plaintext.len());
    lit_body.push(b'b'); // binary
    lit_body.push(fname_len as u8);
    lit_body.extend_from_slice(&fname_bytes[..fname_len]);
    lit_body.extend_from_slice(&created_unix.to_be_bytes());
    lit_body.extend_from_slice(plaintext);

    let mut pkt = Vec::new();
    write_packet(&mut pkt, 11, &lit_body);
    pkt
}

fn unwrap_literal_data_packet(inner: &[u8]) -> Result<(Vec<u8>, Option<String>), String> {
    let packets = parse_openpgp_packets(inner)?;
    let lit = packets
        .into_iter()
        .find(|p| p.tag == 11)
        .ok_or_else(|| "decrypted OpenPGP payload contains no Literal Data packet".to_string())?;
    if lit.body.len() < 6 {
        return Err("truncated OpenPGP Literal Data packet".to_string());
    }
    let fname_len = lit.body[1] as usize;
    let data_start = 2 + fname_len + 4;
    if data_start > lit.body.len() {
        return Err("invalid filename length in OpenPGP Literal Data packet".to_string());
    }
    let fname = std::str::from_utf8(&lit.body[2..2 + fname_len])
        .ok()
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Ok((lit.body[data_start..].to_vec(), fname))
}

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

/// Recognize an OpenPGP encrypted message in ASCII armor or binary form.
pub fn is_openpgp_encrypted(bytes: &[u8]) -> bool {
    has_openpgp_encrypted_prefix(bytes)
        && crate::detached_sig::inspect_openpgp_message(bytes).is_ok()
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

/// Encrypt `plaintext` using RFC 9580 OpenPGP v6 SKESK + v2 SEIPD (AES-256-GCM AEAD).
pub fn encrypt_openpgp_v6_password(
    plaintext: &[u8],
    password: &str,
    filename: &str,
    created_unix: u32,
    armored: bool,
    random: &mut dyn FnMut(&mut [u8]),
) -> Result<Vec<u8>, String> {
    if password.is_empty() {
        return Err("OpenPGP password must not be empty".to_string());
    }
    let mut s2k_salt = [0u8; 8];
    let mut skesk_iv = [0u8; 12];
    let mut session_key = [0u8; 32];
    let mut seipd_salt = [0u8; 32];
    random(&mut s2k_salt);
    random(&mut skesk_iv);
    random(&mut session_key);
    random(&mut seipd_salt);

    // 1. Tag 3: RFC 9580 v6 SKESK (AES-256-GCM)
    let s2k_key = s2k_iterated_salted_sha256(password, &s2k_salt, DEFAULT_S2K_CODED_COUNT);
    let skesk_aad = [0xC3u8, 6, CIPHER_AES256, AEAD_GCM];
    let mut kek = [0u8; 32];
    hkdf_sha256(&s2k_key, b"", &skesk_aad, &mut kek);
    let enc_sk = aes256_gcm_seal(&kek, skesk_iv, &skesk_aad, &session_key)?;

    // S2K field: type(3) || hash(8) || salt[8] || coded_count(1) = 11 bytes
    let mut s2k_field = Vec::with_capacity(11);
    s2k_field.push(S2K_ITERATED_SALTED);
    s2k_field.push(HASH_SHA256);
    s2k_field.extend_from_slice(&s2k_salt);
    s2k_field.push(DEFAULT_S2K_CODED_COUNT);

    let mut skesk_body = Vec::with_capacity(4 + 1 + s2k_field.len() + skesk_iv.len() + enc_sk.len());
    skesk_body.push(6); // v6
    // count = cipher(1) + aead(1) + s2k_count(1) + s2k_field(11) + iv(12)
    skesk_body.push((3 + s2k_field.len() + skesk_iv.len()) as u8);
    skesk_body.push(CIPHER_AES256);
    skesk_body.push(AEAD_GCM);
    skesk_body.push(s2k_field.len() as u8);
    skesk_body.extend_from_slice(&s2k_field);
    skesk_body.extend_from_slice(&skesk_iv);
    skesk_body.extend_from_slice(&enc_sk);

    // 2. Tag 18: RFC 9580 v2 SEIPD (AES-256-GCM) wrapping Tag 11 Literal Data
    let inner = wrap_literal_data_packet(plaintext, filename, created_unix);
    let seipd_info = [0xD2u8, 2, CIPHER_AES256, AEAD_GCM, SEIPD_V2_CHUNK_EXP];
    let mut okm = [0u8; 32 + 12];
    hkdf_sha256(&session_key, &seipd_salt, &seipd_info, &mut okm);
    let mut msg_key = [0u8; 32];
    let mut base_nonce = [0u8; 12];
    msg_key.copy_from_slice(&okm[0..32]);
    base_nonce.copy_from_slice(&okm[32..44]);

    let mut seipd_body = Vec::with_capacity(4 + 32 + inner.len() + 64);
    seipd_body.push(2); // SEIPD v2
    seipd_body.push(CIPHER_AES256);
    seipd_body.push(AEAD_GCM);
    seipd_body.push(SEIPD_V2_CHUNK_EXP);
    seipd_body.extend_from_slice(&seipd_salt);

    let mut chunk_idx = 0u64;
    for chunk in inner.chunks(SEIPD_V2_CHUNK_SIZE) {
        let nonce = xor_chunk_nonce(&base_nonce, chunk_idx);
        let ct = aes256_gcm_seal(&msg_key, nonce, &seipd_info, chunk)?;
        seipd_body.extend_from_slice(&ct);
        chunk_idx += 1;
    }

    // Final authentication tag over empty plaintext with AAD = seipd_info || total_plaintext_len_be64
    let mut final_aad = Vec::with_capacity(seipd_info.len() + 8);
    final_aad.extend_from_slice(&seipd_info);
    final_aad.extend_from_slice(&(inner.len() as u64).to_be_bytes());
    let final_tag = aes256_gcm_seal(&msg_key, xor_chunk_nonce(&base_nonce, chunk_idx), &final_aad, b"")?;
    seipd_body.extend_from_slice(&final_tag);

    let mut binary = Vec::new();
    write_packet(&mut binary, 3, &skesk_body);
    write_packet(&mut binary, 18, &seipd_body);

    if armored {
        Ok(encode_ascii_armor("PGP MESSAGE", &binary).into_bytes())
    } else {
        Ok(binary)
    }
}

/// Decrypt an RFC 9580 OpenPGP v6 SKESK + v2 SEIPD (AES-256-GCM) encrypted message.
/// Returns `(plaintext_bytes, optional_embedded_filename)`.
pub fn decrypt_openpgp_v6_password(
    input: &[u8],
    password: &str,
) -> Result<(Vec<u8>, Option<String>), String> {
    let raw = if let Ok(armor) = decode_ascii_armor(input) {
        armor.body
    } else {
        input.to_vec()
    };
    let packets = parse_openpgp_packets(&raw)?;
    let skesk = packets
        .iter()
        .find(|p| p.tag == 3)
        .ok_or_else(|| "no OpenPGP password-protected SKESK packet found".to_string())?;
    let seipd = packets
        .iter()
        .find(|p| p.tag == 18)
        .ok_or_else(|| "no OpenPGP SEIPD encrypted data packet found".to_string())?;

    if skesk.body.len() < 18 || skesk.body[0] != 6 {
        return Err("unsupported OpenPGP SKESK version (only RFC 9580 v6 AES-256-GCM is supported for local decryption)".to_string());
    }
    let count = skesk.body[1] as usize;
    let cipher = skesk.body[2];
    let aead = skesk.body[3];
    if cipher != CIPHER_AES256 || aead != AEAD_GCM {
        return Err(format!(
            "unsupported OpenPGP SKESK cipher/AEAD ({cipher}/{aead}); expected AES-256/GCM"
        ));
    }
    let s2k_len = skesk.body[4] as usize;
    if 5 + s2k_len + 12 > skesk.body.len() || 2 + count > skesk.body.len() {
        return Err("truncated OpenPGP v6 SKESK packet".to_string());
    }
    let s2k = &skesk.body[5..5 + s2k_len];
    if s2k.len() < 11 || s2k[0] != S2K_ITERATED_SALTED || s2k[1] != HASH_SHA256 {
        return Err("unsupported OpenPGP S2K specifier (expected Iterated+Salted SHA-256)".to_string());
    }
    let mut s2k_salt = [0u8; 8];
    s2k_salt.copy_from_slice(&s2k[2..10]);
    let coded_count = s2k[10];
    let iv_start = 5 + s2k_len;
    let mut skesk_iv = [0u8; 12];
    skesk_iv.copy_from_slice(&skesk.body[iv_start..iv_start + 12]);
    let enc_sk = &skesk.body[2 + count..];

    let s2k_key = s2k_iterated_salted_sha256(password, &s2k_salt, coded_count);
    let skesk_aad = [0xC3u8, 6, cipher, aead];
    let mut kek = [0u8; 32];
    hkdf_sha256(&s2k_key, b"", &skesk_aad, &mut kek);
    let session_key_vec = aes256_gcm_open(&kek, skesk_iv, &skesk_aad, enc_sk)?;
    if session_key_vec.len() != 32 {
        return Err("invalid decrypted OpenPGP session key length".to_string());
    }

    // Decrypt Tag 18 v2 SEIPD
    if seipd.body.len() < 4 + 32 + GCM_TAG_LEN || seipd.body[0] != 2 {
        return Err("unsupported or truncated OpenPGP SEIPD packet (expected v2)".to_string());
    }
    let seipd_cipher = seipd.body[1];
    let seipd_aead = seipd.body[2];
    let chunk_exp = seipd.body[3];
    if seipd_cipher != CIPHER_AES256 || seipd_aead != AEAD_GCM || chunk_exp > 16 {
        return Err("unsupported OpenPGP SEIPD v2 parameters".to_string());
    }
    let chunk_size = 1usize << (chunk_exp as usize + 6);
    let seipd_salt = &seipd.body[4..36];
    let seipd_info = [0xD2u8, 2, seipd_cipher, seipd_aead, chunk_exp];
    let mut okm = [0u8; 44];
    hkdf_sha256(&session_key_vec, seipd_salt, &seipd_info, &mut okm);
    let mut msg_key = [0u8; 32];
    let mut base_nonce = [0u8; 12];
    msg_key.copy_from_slice(&okm[0..32]);
    base_nonce.copy_from_slice(&okm[32..44]);

    let ct_and_final = &seipd.body[36..];
    let (ct_body, final_tag) = ct_and_final.split_at(ct_and_final.len() - GCM_TAG_LEN);
    let ct_chunk_len = chunk_size + GCM_TAG_LEN;
    let mut inner = Vec::with_capacity(ct_body.len());
    let mut chunk_idx = 0u64;
    for chunk in ct_body.chunks(ct_chunk_len) {
        if chunk.len() < GCM_TAG_LEN {
            return Err("truncated OpenPGP SEIPD v2 chunk".to_string());
        }
        let pt = aes256_gcm_open(&msg_key, xor_chunk_nonce(&base_nonce, chunk_idx), &seipd_info, chunk)?;
        inner.extend_from_slice(&pt);
        chunk_idx += 1;
    }

    let mut final_aad = Vec::with_capacity(seipd_info.len() + 8);
    final_aad.extend_from_slice(&seipd_info);
    final_aad.extend_from_slice(&(inner.len() as u64).to_be_bytes());
    let _ = aes256_gcm_open(
        &msg_key,
        xor_chunk_nonce(&base_nonce, chunk_idx),
        &final_aad,
        final_tag,
    )?;

    unwrap_literal_data_packet(&inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lcg_random(seed: u64) -> impl FnMut(&mut [u8]) {
        let mut state = seed;
        move |buf: &mut [u8]| {
            for b in buf.iter_mut() {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                *b = (state >> 56) as u8;
            }
        }
    }

    #[test]
    fn openpgp_v6_aead_roundtrips_binary_and_armored_and_rejects_wrong_password() {
        let mut rng = lcg_random(0x9580_6666);
        let pw = ibis_ooxml::password_policy::generate_password(
            ibis_ooxml::password_policy::PasswordPreset::Standard128,
            &mut rng,
        );
        let md = b"---\nsensitivity: Confidential\n---\n\n# Secret Roadmap\n";

        for armored in [false, true] {
            let ct =
                encrypt_openpgp_v6_password(md, &pw, "roadmap.md", 1_700_000_000, armored, &mut rng)
                    .unwrap();
            assert!(is_openpgp_encrypted(&ct));

            let summary = crate::detached_sig::inspect_openpgp_message(&ct).unwrap();
            assert!(summary.has_skesk_password);
            assert_eq!(summary.seipd_version, Some(2));
            assert_eq!(summary.seipd_cipher.as_deref(), Some("AES-256"));

            let (pt, fname) = decrypt_openpgp_v6_password(&ct, &pw).unwrap();
            assert_eq!(pt, md);
            assert_eq!(fname.as_deref(), Some("roadmap.md"));

            assert!(decrypt_openpgp_v6_password(&ct, "wrong-password").is_err());
        }
    }

    #[test]
    fn openpgp_v6_aead_handles_multi_chunk_payload_and_rejects_tampering() {
        let mut rng = lcg_random(0x9580_7777);
        let payload: Vec<u8> = (0..(SEIPD_V2_CHUNK_SIZE + 1024))
            .map(|i| (i % 251) as u8)
            .collect();
        let ct = encrypt_openpgp_v6_password(
            &payload,
            "multi-chunk-pass",
            "big.bin",
            1_700_000_001,
            false,
            &mut rng,
        )
        .unwrap();
        let (pt, fname) = decrypt_openpgp_v6_password(&ct, "multi-chunk-pass").unwrap();
        assert_eq!(pt, payload);
        assert_eq!(fname.as_deref(), Some("big.bin"));

        let mut tampered = ct.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x80;
        assert!(decrypt_openpgp_v6_password(&tampered, "multi-chunk-pass").is_err());

        assert!(!is_openpgp_encrypted(b"plain text file"));
        assert!(!is_openpgp_encrypted(b""));
    }
}
