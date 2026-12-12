// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Offline OpenPGP (RFC 4880 / RFC 9580) and OpenSSH `SSHSIG` (`PROTOCOL.sshsig`)
//! inspection, detached & cleartext signature verification, and Ed25519 signing.
//!
//! Designed especially for format-agnostic authenticity and tamper detection on
//! Markdown, CSV, JSON, PDF, and OOXML files without modifying document bodies.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha384, Sha512};

const MAX_SIGNATURE_BYTES: usize = 2 * 1024 * 1024;
/// Ed25519 OID (`1.3.6.1.4.1.11591.15.1`) used in OpenPGP v4 EdDSA (algo 22).
const ED25519_OID: &[u8] = &[0x2B, 0x06, 0x01, 0x04, 0x01, 0xDA, 0x47, 0x0F, 0x01];
/// NIST P-256 OID (`1.2.840.10045.3.1.7`).
const NIST_P256_OID: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07];
/// NIST P-384 OID (`1.3.132.0.34`).
const NIST_P384_OID: &[u8] = &[0x2B, 0x81, 0x04, 0x00, 0x22];

/// Pure-Rust RFC 3174 SHA-1 used exclusively for OpenPGP v4 fingerprint calculation
/// and RFC 4880 MDC verification (never for signing new data).
pub(crate) fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

/// RFC 4880 §6.1 CRC-24 checksum for OpenPGP ASCII Armor.
pub fn crc24_openpgp(data: &[u8]) -> u32 {
    let mut crc: u32 = 0x00B7_04CE;
    for &b in data {
        crc ^= (b as u32) << 16;
        for _ in 0..8 {
            crc <<= 1;
            if (crc & 0x0100_0000) != 0 {
                crc ^= 0x0186_4CFB;
            }
        }
    }
    crc & 0x00FF_FFFF
}

fn hex_upper(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

/// Decoded ASCII-armored OpenPGP block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArmorBlock {
    pub label: String,
    pub body: Vec<u8>,
}

/// Encode binary OpenPGP packets as RFC 4880 ASCII Armor with CRC-24 checksum.
pub fn encode_ascii_armor(label: &str, body: &[u8]) -> String {
    let b64 = STANDARD.encode(body);
    let mut out = format!("-----BEGIN {label}-----\n\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        out.push('\n');
    }
    let crc = crc24_openpgp(body);
    let crc_bytes = [(crc >> 16) as u8, (crc >> 8) as u8, crc as u8];
    out.push('=');
    out.push_str(&STANDARD.encode(crc_bytes));
    out.push('\n');
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

/// Decode an ASCII-armored OpenPGP block (`-----BEGIN PGP ...-----`) and verify its CRC-24.
pub fn decode_ascii_armor(input: &[u8]) -> Result<ArmorBlock, String> {
    if input.len() > MAX_SIGNATURE_BYTES {
        return Err("armored OpenPGP input exceeds size limit".to_string());
    }
    let text = std::str::from_utf8(input).map_err(|_| "armored OpenPGP input is not UTF-8")?;
    let mut lines = text.lines();
    let mut label = None;
    for line in &mut lines {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("-----BEGIN ")
            && let Some(inner) = rest.strip_suffix("-----")
            && inner.starts_with("PGP ")
        {
            label = Some(inner.to_string());
            break;
        }
    }
    let label = label.ok_or_else(|| "missing BEGIN PGP armor header".to_string())?;
    let end_marker = format!("-----END {label}-----");

    // Skip armor header lines until the first empty line (or immediate base64 if no headers).
    let mut b64 = String::new();
    let mut expected_crc: Option<u32> = None;
    let mut in_headers = true;
    let mut found_end = false;

    for line in lines {
        let trimmed = line.trim();
        if trimmed == end_marker {
            found_end = true;
            break;
        }
        if in_headers {
            if trimmed.is_empty() {
                in_headers = false;
                continue;
            }
            if trimmed.contains(':') {
                continue;
            }
            // No blank line after header; start reading body immediately.
            in_headers = false;
        }
        if let Some(crc_b64) = trimmed.strip_prefix('=') {
            if expected_crc.is_some() {
                return Err("duplicate OpenPGP armor CRC-24 line".to_string());
            }
            if crc_b64.len() != 4 {
                return Err("invalid OpenPGP armor CRC-24 length".to_string());
            }
            let bytes = STANDARD
                .decode(crc_b64)
                .map_err(|e| format!("invalid armor CRC-24 base64: {e}"))?;
            if bytes.len() != 3 {
                return Err("invalid OpenPGP armor CRC-24 byte length".to_string());
            }
            expected_crc = Some(
                ((bytes[0] as u32) << 16)
                    | ((bytes[1] as u32) << 8)
                    | (bytes[2] as u32),
            );
            continue;
        }
        b64.push_str(trimmed);
    }
    if !found_end {
        return Err(format!("missing {end_marker}"));
    }
    if b64.is_empty() {
        return Err("empty OpenPGP armor body".to_string());
    }
    let body = STANDARD
        .decode(b64.as_bytes())
        .map_err(|e| format!("invalid OpenPGP armor base64: {e}"))?;
    if let Some(crc) = expected_crc {
        let actual = crc24_openpgp(&body);
        if actual != crc {
            return Err(format!(
                "OpenPGP armor CRC-24 mismatch (expected {crc:06X}, got {actual:06X})"
            ));
        }
    }
    Ok(ArmorBlock { label, body })
}

/// Parsed RFC 4880 Cleartext Signature Framework message (`-----BEGIN PGP SIGNED MESSAGE-----`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleartextSignedMessage {
    pub hashes: Vec<String>,
    /// Unescaped message text suitable for display.
    pub message_text: String,
    /// Canonicalized bytes hashed by RFC 4880 §7.1 (trailing whitespace trimmed per line, CRLF).
    pub canonical_bytes: Vec<u8>,
    pub signature_packets: Vec<u8>,
}

/// Parse an RFC 4880 Cleartext Signed Message (such as a clearsigned Markdown document).
pub fn parse_cleartext_signed_message(input: &[u8]) -> Result<CleartextSignedMessage, String> {
    let text = std::str::from_utf8(input).map_err(|_| "cleartext message is not UTF-8")?;
    let start = text
        .find("-----BEGIN PGP SIGNED MESSAGE-----")
        .ok_or_else(|| "missing BEGIN PGP SIGNED MESSAGE header".to_string())?;
    let rest = &text[start..];
    let mut lines = rest.lines();
    let _ = lines.next(); // header line

    let mut hashes = Vec::new();
    for line in &mut lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some(h) = trimmed.strip_prefix("Hash:") {
            for part in h.split(',') {
                let p = part.trim();
                if !p.is_empty() {
                    hashes.push(p.to_string());
                }
            }
        }
    }

    let mut msg_lines: Vec<String> = Vec::new();
    let mut sig_rest = String::new();
    let mut in_sig = false;
    for line in lines {
        if !in_sig && line.trim() == "-----BEGIN PGP SIGNATURE-----" {
            in_sig = true;
            sig_rest.push_str(line);
            sig_rest.push('\n');
            continue;
        }
        if in_sig {
            sig_rest.push_str(line);
            sig_rest.push('\n');
        } else {
            // RFC 4880 §7.1 dash-unescaping.
            let unescaped = line.strip_prefix("- ").unwrap_or(line);
            msg_lines.push(unescaped.to_string());
        }
    }
    if !in_sig {
        return Err("cleartext signed message is missing PGP SIGNATURE block".to_string());
    }

    let message_text = msg_lines.join("\n");
    let mut canonical = String::new();
    for (i, line) in msg_lines.iter().enumerate() {
        if i > 0 {
            canonical.push_str("\r\n");
        }
        canonical.push_str(line.trim_end_matches([' ', '\t', '\r']));
    }
    let armor = decode_ascii_armor(sig_rest.as_bytes())?;
    Ok(CleartextSignedMessage {
        hashes,
        message_text,
        canonical_bytes: canonical.into_bytes(),
        signature_packets: armor.body,
    })
}

/// Raw OpenPGP packet `(tag, body)`.
#[derive(Clone, Debug)]
pub struct OpenPgpPacket {
    pub tag: u8,
    pub body: Vec<u8>,
}

/// Parse a sequence of binary OpenPGP packets (RFC 4880 old/new format, including partial body).
pub fn parse_openpgp_packets(data: &[u8]) -> Result<Vec<OpenPgpPacket>, String> {
    let mut pos = 0usize;
    let mut packets = Vec::new();
    while pos < data.len() {
        let first = data[pos];
        if (first & 0x80) == 0 {
            return Err(format!("invalid OpenPGP packet header byte 0x{first:02x} at {pos}"));
        }
        pos += 1;
        let is_new = (first & 0x40) != 0;
        let (tag, body) = if is_new {
            let tag = first & 0x3F;
            let mut body = Vec::new();
            loop {
                if pos >= data.len() {
                    return Err("truncated new-format OpenPGP packet length".to_string());
                }
                let l0 = data[pos];
                pos += 1;
                if l0 < 192 {
                    let len = l0 as usize;
                    if pos + len > data.len() {
                        return Err("truncated OpenPGP packet body".to_string());
                    }
                    body.extend_from_slice(&data[pos..pos + len]);
                    pos += len;
                    break;
                } else if l0 < 224 {
                    if pos >= data.len() {
                        return Err("truncated 2-byte OpenPGP packet length".to_string());
                    }
                    let l1 = data[pos];
                    pos += 1;
                    let len = (((l0 as usize) - 192) << 8) + (l1 as usize) + 192;
                    if pos + len > data.len() {
                        return Err("truncated OpenPGP packet body".to_string());
                    }
                    body.extend_from_slice(&data[pos..pos + len]);
                    pos += len;
                    break;
                } else if l0 == 255 {
                    if pos + 4 > data.len() {
                        return Err("truncated 5-byte OpenPGP packet length".to_string());
                    }
                    let len = u32::from_be_bytes([
                        data[pos],
                        data[pos + 1],
                        data[pos + 2],
                        data[pos + 3],
                    ]) as usize;
                    pos += 4;
                    if pos + len > data.len() {
                        return Err("truncated OpenPGP packet body".to_string());
                    }
                    body.extend_from_slice(&data[pos..pos + len]);
                    pos += len;
                    break;
                } else {
                    // Partial body length: 1 << (l0 & 0x1F)
                    let len = 1usize << (l0 & 0x1F);
                    if pos + len > data.len() {
                        return Err("truncated partial-body OpenPGP packet".to_string());
                    }
                    body.extend_from_slice(&data[pos..pos + len]);
                    pos += len;
                }
            }
            (tag, body)
        } else {
            let tag = (first >> 2) & 0x0F;
            let len_type = first & 0x03;
            let len = match len_type {
                0 => {
                    if pos >= data.len() {
                        return Err("truncated old-format 1-byte length".to_string());
                    }
                    let l = data[pos] as usize;
                    pos += 1;
                    l
                }
                1 => {
                    if pos + 2 > data.len() {
                        return Err("truncated old-format 2-byte length".to_string());
                    }
                    let l = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
                    pos += 2;
                    l
                }
                2 => {
                    if pos + 4 > data.len() {
                        return Err("truncated old-format 4-byte length".to_string());
                    }
                    let l = u32::from_be_bytes([
                        data[pos],
                        data[pos + 1],
                        data[pos + 2],
                        data[pos + 3],
                    ]) as usize;
                    pos += 4;
                    l
                }
                _ => data.len() - pos,
            };
            if pos + len > data.len() {
                return Err("truncated old-format OpenPGP packet body".to_string());
            }
            let body = data[pos..pos + len].to_vec();
            pos += len;
            (tag, body)
        };
        packets.push(OpenPgpPacket { tag, body });
        if packets.len() > 1024 {
            return Err("OpenPGP packet count limit exceeded".to_string());
        }
    }
    Ok(packets)
}

pub fn openpgp_pub_algo_name(algo: u8) -> &'static str {
    match algo {
        1 => "RSA (Encrypt or Sign)",
        2 => "RSA (Encrypt-Only)",
        3 => "RSA (Sign-Only)",
        16 => "Elgamal",
        17 => "DSA",
        18 => "ECDH",
        19 => "ECDSA",
        22 => "EdDSA (Legacy)",
        25 => "X25519",
        26 => "X448",
        27 => "Ed25519",
        28 => "Ed448",
        _ => "Unknown",
    }
}

pub fn openpgp_hash_algo_name(algo: u8) -> &'static str {
    match algo {
        1 => "MD5",
        2 => "SHA-1",
        3 => "RIPEMD-160",
        8 => "SHA-256",
        9 => "SHA-384",
        10 => "SHA-512",
        11 => "SHA-224",
        12 => "SHA3-256",
        14 => "SHA3-512",
        _ => "Unknown",
    }
}

pub fn openpgp_cipher_algo_name(algo: u8) -> &'static str {
    match algo {
        0 => "Plaintext",
        2 => "TripleDES",
        3 => "CAST5",
        7 => "AES-128",
        8 => "AES-192",
        9 => "AES-256",
        10 => "Twofish",
        11 => "Camellia-128",
        12 => "Camellia-192",
        13 => "Camellia-256",
        _ => "Unknown",
    }
}

pub fn openpgp_sig_type_name(sig_type: u8) -> &'static str {
    match sig_type {
        0x00 => "Binary document",
        0x01 => "Canonical text document",
        0x02 => "Standalone",
        0x10 => "Generic UID certification",
        0x11 => "Persona UID certification",
        0x12 => "Casual UID certification",
        0x13 => "Positive UID certification",
        0x18 => "Subkey binding",
        0x19 => "Primary key binding",
        0x1F => "Direct key",
        0x20 => "Key revocation",
        0x28 => "Subkey revocation",
        0x30 => "Certification revocation",
        _ => "Other",
    }
}

fn read_mpi(buf: &[u8], pos: &mut usize) -> Result<Vec<u8>, String> {
    if *pos + 2 > buf.len() {
        return Err("truncated MPI bit length".to_string());
    }
    let bits = u16::from_be_bytes([buf[*pos], buf[*pos + 1]]) as usize;
    *pos += 2;
    let byte_len = bits.div_ceil(8);
    if *pos + byte_len > buf.len() {
        return Err("truncated MPI payload".to_string());
    }
    let out = buf[*pos..*pos + byte_len].to_vec();
    *pos += byte_len;
    Ok(out)
}

fn pad_left(bytes: &[u8], target_len: usize) -> Vec<u8> {
    if bytes.len() >= target_len {
        bytes[bytes.len() - target_len..].to_vec()
    } else {
        let mut out = vec![0u8; target_len - bytes.len()];
        out.extend_from_slice(bytes);
        out
    }
}

#[derive(Clone, Debug)]
enum OpenPgpKeyMaterial {
    Ed25519([u8; 32]),
    Rsa { n: Vec<u8>, e: Vec<u8> },
    EcdsaP256(Vec<u8>),
    EcdsaP384(Vec<u8>),
    Unsupported,
}

/// Parsed OpenPGP public key or subkey summary.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OpenPgpKeySummary {
    pub version: u8,
    pub is_subkey: bool,
    pub created_unix: u32,
    pub algorithm: String,
    pub algorithm_id: u8,
    pub fingerprint: String,
    pub key_id: String,
    #[serde(skip)]
    material: Option<OpenPgpKeyMaterial>,
}

/// Parsed OpenPGP public key block (primary key + UIDs + subkeys).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OpenPgpPublicKeyInfo {
    pub primary: OpenPgpKeySummary,
    pub user_ids: Vec<String>,
    pub subkeys: Vec<OpenPgpKeySummary>,
}

fn parse_public_key_packet(body: &[u8], is_subkey: bool) -> Result<OpenPgpKeySummary, String> {
    if body.len() < 6 {
        return Err("truncated OpenPGP public key packet".to_string());
    }
    let version = body[0];
    let created_unix = u32::from_be_bytes([body[1], body[2], body[3], body[4]]);
    let algo_id = body[5];

    let (fingerprint, key_id, key_data_start) = match version {
        4 => {
            let mut h_in = Vec::with_capacity(body.len() + 3);
            h_in.push(0x99);
            let len_u16 = u16::try_from(body.len())
                .map_err(|_| "v4 public key packet too large".to_string())?;
            h_in.extend_from_slice(&len_u16.to_be_bytes());
            h_in.extend_from_slice(body);
            let fp = sha1_digest(&h_in);
            let fp_hex = hex_upper(&fp);
            let key_id = hex_upper(&fp[12..20]);
            (fp_hex, key_id, 6usize)
        }
        6 => {
            if body.len() < 10 {
                return Err("truncated v6 OpenPGP public key packet".to_string());
            }
            let mut hasher = Sha256::new();
            hasher.update([0x9B]);
            hasher.update((body.len() as u32).to_be_bytes());
            hasher.update(body);
            let fp = hasher.finalize();
            let fp_hex = hex_upper(&fp);
            let key_id = hex_upper(&fp[0..8]);
            (fp_hex, key_id, 10usize)
        }
        other => return Err(format!("unsupported OpenPGP key version {other}")),
    };

    let mut pos = key_data_start;
    let mut algorithm = openpgp_pub_algo_name(algo_id).to_string();
    let material = match algo_id {
        1 | 2 | 3 => {
            let n = read_mpi(body, &mut pos)?;
            let e = read_mpi(body, &mut pos)?;
            let bits = n.len() * 8;
            algorithm = format!("RSA-{bits}");
            OpenPgpKeyMaterial::Rsa { n, e }
        }
        22 => {
            // EdDSA Legacy: 1-byte OID len + OID + MPI (0x40 || 32-byte key)
            if pos >= body.len() {
                return Err("truncated EdDSA OID length".to_string());
            }
            let oid_len = body[pos] as usize;
            pos += 1;
            if pos + oid_len > body.len() {
                return Err("truncated EdDSA OID".to_string());
            }
            let oid = &body[pos..pos + oid_len];
            pos += oid_len;
            let q = read_mpi(body, &mut pos)?;
            if oid == ED25519_OID && q.len() == 33 && q[0] == 0x40 {
                algorithm = "Ed25519 (EdDSA)".to_string();
                let mut k = [0u8; 32];
                k.copy_from_slice(&q[1..33]);
                OpenPgpKeyMaterial::Ed25519(k)
            } else {
                OpenPgpKeyMaterial::Unsupported
            }
        }
        27 => {
            // RFC 9580 Ed25519: 32 raw bytes
            if pos + 32 <= body.len() {
                let mut k = [0u8; 32];
                k.copy_from_slice(&body[pos..pos + 32]);
                algorithm = "Ed25519 (v6)".to_string();
                OpenPgpKeyMaterial::Ed25519(k)
            } else {
                OpenPgpKeyMaterial::Unsupported
            }
        }
        19 => {
            if pos >= body.len() {
                return Err("truncated ECDSA OID length".to_string());
            }
            let oid_len = body[pos] as usize;
            pos += 1;
            if pos + oid_len > body.len() {
                return Err("truncated ECDSA OID".to_string());
            }
            let oid = &body[pos..pos + oid_len];
            pos += oid_len;
            let q = read_mpi(body, &mut pos)?;
            if oid == NIST_P256_OID {
                algorithm = "ECDSA P-256".to_string();
                OpenPgpKeyMaterial::EcdsaP256(q)
            } else if oid == NIST_P384_OID {
                algorithm = "ECDSA P-384".to_string();
                OpenPgpKeyMaterial::EcdsaP384(q)
            } else {
                OpenPgpKeyMaterial::Unsupported
            }
        }
        _ => OpenPgpKeyMaterial::Unsupported,
    };

    Ok(OpenPgpKeySummary {
        version,
        is_subkey,
        created_unix,
        algorithm,
        algorithm_id: algo_id,
        fingerprint,
        key_id,
        material: Some(material),
    })
}

/// Parse an ASCII-armored or binary OpenPGP public key block.
pub fn parse_openpgp_public_key(input: &[u8]) -> Result<OpenPgpPublicKeyInfo, String> {
    let raw = if let Ok(armor) = decode_ascii_armor(input) {
        armor.body
    } else {
        input.to_vec()
    };
    let packets = parse_openpgp_packets(&raw)?;
    let mut primary = None;
    let mut user_ids = Vec::new();
    let mut subkeys = Vec::new();

    for pkt in packets {
        match pkt.tag {
            6 if primary.is_none() => {
                primary = Some(parse_public_key_packet(&pkt.body, false)?);
            }
            13 => {
                if let Ok(uid) = std::str::from_utf8(&pkt.body) {
                    let cleaned = uid.trim().to_string();
                    if !cleaned.is_empty() && user_ids.len() < 32 {
                        user_ids.push(cleaned);
                    }
                }
            }
            14 => {
                if let Ok(sub) = parse_public_key_packet(&pkt.body, true) {
                    subkeys.push(sub);
                }
            }
            _ => {}
        }
    }
    let primary = primary.ok_or_else(|| "no OpenPGP public key packet found".to_string())?;
    Ok(OpenPgpPublicKeyInfo {
        primary,
        user_ids,
        subkeys,
    })
}

#[derive(Clone, Debug)]
struct ParsedSubpackets {
    created_unix: Option<u32>,
    issuer_key_id: Option<String>,
    issuer_fingerprint: Option<String>,
}

fn parse_subpackets(data: &[u8]) -> ParsedSubpackets {
    let mut out = ParsedSubpackets {
        created_unix: None,
        issuer_key_id: None,
        issuer_fingerprint: None,
    };
    let mut pos = 0usize;
    while pos < data.len() {
        let l0 = data[pos];
        pos += 1;
        let len = if l0 < 192 {
            l0 as usize
        } else if l0 < 255 {
            if pos >= data.len() {
                break;
            }
            let l1 = data[pos];
            pos += 1;
            (((l0 as usize) - 192) << 8) + (l1 as usize) + 192
        } else {
            if pos + 4 > data.len() {
                break;
            }
            let l = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
                as usize;
            pos += 4;
            l
        };
        if len == 0 || pos + len > data.len() {
            break;
        }
        let stype = data[pos] & 0x7F;
        let payload = &data[pos + 1..pos + len];
        pos += len;
        match stype {
            2 if payload.len() == 4 => {
                out.created_unix = Some(u32::from_be_bytes([
                    payload[0], payload[1], payload[2], payload[3],
                ]));
            }
            16 if payload.len() == 8 => {
                out.issuer_key_id = Some(hex_upper(payload));
            }
            33 if payload.len() >= 21 => {
                // version byte + fingerprint bytes
                out.issuer_fingerprint = Some(hex_upper(&payload[1..]));
            }
            _ => {}
        }
    }
    out
}

/// Parsed OpenPGP signature packet metadata.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OpenPgpSignatureInfo {
    pub version: u8,
    pub sig_type: u8,
    pub sig_type_name: String,
    pub pub_algo_id: u8,
    pub pub_algo: String,
    pub hash_algo_id: u8,
    pub hash_algo: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_unix: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issuer_key_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issuer_fingerprint: Option<String>,
    #[serde(skip)]
    hashed_header: Vec<u8>,
    #[serde(skip)]
    v6_salt: Vec<u8>,
    #[serde(skip)]
    left16: [u8; 2],
    #[serde(skip)]
    sig_raw: Vec<u8>,
}

fn parse_signature_packet(body: &[u8]) -> Result<OpenPgpSignatureInfo, String> {
    if body.len() < 6 {
        return Err("truncated OpenPGP signature packet".to_string());
    }
    let version = body[0];
    let sig_type = body[1];
    let pub_algo_id = body[2];
    let hash_algo_id = body[3];

    let (hashed_header, hashed_sub, unhashed_sub, v6_salt, left16, sig_raw) = match version {
        4 => {
            let hashed_len = u16::from_be_bytes([body[4], body[5]]) as usize;
            let hashed_end = 6 + hashed_len;
            if hashed_end + 2 > body.len() {
                return Err("truncated v4 signature hashed subpackets".to_string());
            }
            let hashed_sub = parse_subpackets(&body[6..hashed_end]);
            let unhashed_len = u16::from_be_bytes([body[hashed_end], body[hashed_end + 1]]) as usize;
            let unhashed_start = hashed_end + 2;
            let unhashed_end = unhashed_start + unhashed_len;
            if unhashed_end + 2 > body.len() {
                return Err("truncated v4 signature unhashed subpackets".to_string());
            }
            let unhashed_sub = parse_subpackets(&body[unhashed_start..unhashed_end]);
            let left16 = [body[unhashed_end], body[unhashed_end + 1]];
            let sig_raw = body[unhashed_end + 2..].to_vec();
            (
                body[0..hashed_end].to_vec(),
                hashed_sub,
                unhashed_sub,
                Vec::new(),
                left16,
                sig_raw,
            )
        }
        6 => {
            if body.len() < 12 {
                return Err("truncated v6 OpenPGP signature packet".to_string());
            }
            let hashed_len = u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as usize;
            let hashed_end = 8 + hashed_len;
            if hashed_end + 4 > body.len() {
                return Err("truncated v6 signature hashed subpackets".to_string());
            }
            let hashed_sub = parse_subpackets(&body[8..hashed_end]);
            let unhashed_len = u32::from_be_bytes([
                body[hashed_end],
                body[hashed_end + 1],
                body[hashed_end + 2],
                body[hashed_end + 3],
            ]) as usize;
            let unhashed_start = hashed_end + 4;
            let unhashed_end = unhashed_start + unhashed_len;
            if unhashed_end + 3 > body.len() {
                return Err("truncated v6 signature unhashed subpackets".to_string());
            }
            let left16 = [body[unhashed_end], body[unhashed_end + 1]];
            let salt_len = body[unhashed_end + 2] as usize;
            let salt_start = unhashed_end + 3;
            let salt_end = salt_start + salt_len;
            if salt_end > body.len() {
                return Err("truncated v6 signature salt".to_string());
            }
            let v6_salt = body[salt_start..salt_end].to_vec();
            let unhashed_sub = parse_subpackets(&body[unhashed_start..unhashed_end]);
            let sig_raw = body[salt_end..].to_vec();
            (
                body[0..hashed_end].to_vec(),
                hashed_sub,
                unhashed_sub,
                v6_salt,
                left16,
                sig_raw,
            )
        }
        other => return Err(format!("unsupported OpenPGP signature version {other}")),
    };

    let issuer_fingerprint = hashed_sub
        .issuer_fingerprint
        .or(unhashed_sub.issuer_fingerprint);
    let issuer_key_id = hashed_sub
        .issuer_key_id
        .or(unhashed_sub.issuer_key_id)
        .or_else(|| {
            issuer_fingerprint.as_ref().and_then(|fp| {
                if fp.len() == 40 {
                    Some(fp[24..40].to_string())
                } else if fp.len() == 64 {
                    Some(fp[0..16].to_string())
                } else {
                    None
                }
            })
        });

    Ok(OpenPgpSignatureInfo {
        version,
        sig_type,
        sig_type_name: openpgp_sig_type_name(sig_type).to_string(),
        pub_algo_id,
        pub_algo: openpgp_pub_algo_name(pub_algo_id).to_string(),
        hash_algo_id,
        hash_algo: openpgp_hash_algo_name(hash_algo_id).to_string(),
        created_unix: hashed_sub.created_unix,
        issuer_key_id,
        issuer_fingerprint,
        hashed_header,
        v6_salt,
        left16,
        sig_raw,
    })
}

/// Parse an ASCII-armored or binary OpenPGP detached signature packet.
pub fn parse_openpgp_signature(input: &[u8]) -> Result<OpenPgpSignatureInfo, String> {
    let raw = if let Ok(armor) = decode_ascii_armor(input) {
        armor.body
    } else {
        input.to_vec()
    };
    let packets = parse_openpgp_packets(&raw)?;
    let sig_pkt = packets
        .into_iter()
        .find(|p| p.tag == 2)
        .ok_or_else(|| "no OpenPGP signature packet (tag 2) found".to_string())?;
    parse_signature_packet(&sig_pkt.body)
}

/// Summary of an OpenPGP encrypted message (`.gpg` / `.pgp` / `BEGIN PGP MESSAGE`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OpenPgpMessageSummary {
    pub pkesk_recipient_key_ids: Vec<String>,
    pub has_skesk_password: bool,
    pub skesk_ciphers: Vec<String>,
    pub seipd_version: Option<u8>,
    pub seipd_cipher: Option<String>,
}

/// Inspect an OpenPGP message header without decrypting it.
pub fn inspect_openpgp_message(input: &[u8]) -> Result<OpenPgpMessageSummary, String> {
    let raw = if let Ok(armor) = decode_ascii_armor(input) {
        armor.body
    } else {
        input.to_vec()
    };
    let packets = parse_openpgp_packets(&raw)?;
    let mut summary = OpenPgpMessageSummary {
        pkesk_recipient_key_ids: Vec::new(),
        has_skesk_password: false,
        skesk_ciphers: Vec::new(),
        seipd_version: None,
        seipd_cipher: None,
    };
    for pkt in packets {
        match pkt.tag {
            1 => {
                // PKESK
                if pkt.body.len() >= 10 && pkt.body[0] == 3 {
                    summary
                        .pkesk_recipient_key_ids
                        .push(hex_upper(&pkt.body[1..9]));
                } else if pkt.body.len() >= 2 && pkt.body[0] == 6 {
                    let key_info_len = pkt.body[1] as usize;
                    if key_info_len > 1 && 2 + key_info_len <= pkt.body.len() {
                        summary
                            .pkesk_recipient_key_ids
                            .push(hex_upper(&pkt.body[3..2 + key_info_len]));
                    } else {
                        summary
                            .pkesk_recipient_key_ids
                            .push("anonymous".to_string());
                    }
                }
            }
            3 => {
                // SKESK
                summary.has_skesk_password = true;
                if pkt.body.len() >= 2 {
                    let cipher = openpgp_cipher_algo_name(pkt.body[1]).to_string();
                    if !summary.skesk_ciphers.contains(&cipher) {
                        summary.skesk_ciphers.push(cipher);
                    }
                }
            }
            18 => {
                // SEIPD
                if let Some(&ver) = pkt.body.first() {
                    summary.seipd_version = Some(ver);
                    if ver == 2 && pkt.body.len() >= 2 {
                        summary.seipd_cipher =
                            Some(openpgp_cipher_algo_name(pkt.body[1]).to_string());
                    }
                }
            }
            _ => {}
        }
    }
    if summary.pkesk_recipient_key_ids.is_empty()
        && !summary.has_skesk_password
        && summary.seipd_version.is_none()
    {
        return Err("no OpenPGP encryption packets (PKESK/SKESK/SEIPD) found".to_string());
    }
    Ok(summary)
}

fn canonicalize_text_crlf(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'\r' {
            out.push(b'\r');
            out.push(b'\n');
            if i + 1 < data.len() && data[i + 1] == b'\n' {
                i += 2;
            } else {
                i += 1;
            }
        } else if data[i] == b'\n' {
            out.push(b'\r');
            out.push(b'\n');
            i += 1;
        } else {
            out.push(data[i]);
            i += 1;
        }
    }
    out
}

fn openpgp_signed_payload(message: &[u8], sig: &OpenPgpSignatureInfo) -> Vec<u8> {
    let mut data = Vec::with_capacity(message.len() + sig.hashed_header.len() + 48);
    if sig.version == 6 {
        data.extend_from_slice(&sig.v6_salt);
    }
    if sig.sig_type == 0x01 {
        data.extend_from_slice(&canonicalize_text_crlf(message));
    } else {
        data.extend_from_slice(message);
    }
    data.extend_from_slice(&sig.hashed_header);
    if sig.version == 4 {
        data.push(0x04);
        data.push(0xFF);
        data.extend_from_slice(&(sig.hashed_header.len() as u32).to_be_bytes());
    } else if sig.version == 6 {
        data.push(0x06);
        data.push(0xFF);
        data.extend_from_slice(&(sig.hashed_header.len() as u64).to_be_bytes());
    }
    data
}

fn hash_by_openpgp_algo(algo: u8, data: &[u8]) -> Result<Vec<u8>, String> {
    match algo {
        2 => Ok(sha1_digest(data).to_vec()),
        8 => Ok(Sha256::digest(data).to_vec()),
        9 => Ok(Sha384::digest(data).to_vec()),
        10 => Ok(Sha512::digest(data).to_vec()),
        other => Err(format!("unsupported OpenPGP hash algorithm {other}")),
    }
}

fn verify_ed25519_raw(pub_bytes: &[u8], msg: &[u8], sig_bytes: &[u8]) -> Result<(), String> {
    use ed25519_dalek::Verifier as _;
    let pk32: [u8; 32] = pub_bytes
        .try_into()
        .map_err(|_| "invalid Ed25519 public key length".to_string())?;
    let sig64: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| "invalid Ed25519 signature length".to_string())?;
    let vk = ed25519_dalek::VerifyingKey::from_bytes(&pk32)
        .map_err(|_| "invalid Ed25519 public key".to_string())?;
    let sig = ed25519_dalek::Signature::from_bytes(&sig64);
    vk.verify(msg, &sig)
        .map_err(|_| "Ed25519 cryptographic signature verification failed".to_string())
}

fn verify_rsa_pkcs1_raw(
    n_bytes: &[u8],
    e_bytes: &[u8],
    hash_algo_id: u8,
    msg: &[u8],
    sig_bytes: &[u8],
) -> Result<(), String> {
    use rsa::traits::PublicKeyParts as _;
    let n = rsa::BigUint::from_bytes_be(n_bytes);
    let e = rsa::BigUint::from_bytes_be(e_bytes);
    let key = rsa::RsaPublicKey::new(n, e).map_err(|_| "invalid RSA public key".to_string())?;
    let bits = key.n().bits();
    if !(2048..=8192).contains(&bits) {
        return Err(format!("unsupported RSA key size ({bits} bits)"));
    }
    let key_len = key.size();
    if sig_bytes.len() > key_len {
        return Err("RSA signature longer than modulus".to_string());
    }
    let sig_padded = pad_left(sig_bytes, key_len);
    match hash_algo_id {
        8 => {
            let d = Sha256::digest(msg);
            key.verify(rsa::Pkcs1v15Sign::new::<Sha256>(), &d, &sig_padded)
        }
        9 => {
            let d = Sha384::digest(msg);
            key.verify(rsa::Pkcs1v15Sign::new::<Sha384>(), &d, &sig_padded)
        }
        10 => {
            let d = Sha512::digest(msg);
            key.verify(rsa::Pkcs1v15Sign::new::<Sha512>(), &d, &sig_padded)
        }
        other => return Err(format!("unsupported RSA hash algorithm {other}")),
    }
    .map_err(|_| "RSA cryptographic signature verification failed".to_string())
}

fn verify_ecdsa_p256_raw(point: &[u8], msg: &[u8], rs: &[u8]) -> Result<(), String> {
    use p256::ecdsa::signature::Verifier as _;
    let vk = p256::ecdsa::VerifyingKey::from_sec1_bytes(point)
        .map_err(|_| "invalid ECDSA P-256 public key".to_string())?;
    let sig = p256::ecdsa::Signature::from_slice(rs)
        .map_err(|_| "invalid ECDSA P-256 signature".to_string())?;
    vk.verify(msg, &sig)
        .map_err(|_| "ECDSA P-256 cryptographic signature verification failed".to_string())
}

fn verify_ecdsa_p384_raw(point: &[u8], msg: &[u8], rs: &[u8]) -> Result<(), String> {
    use p384::ecdsa::signature::Verifier as _;
    let vk = p384::ecdsa::VerifyingKey::from_sec1_bytes(point)
        .map_err(|_| "invalid ECDSA P-384 public key".to_string())?;
    let sig = p384::ecdsa::Signature::from_slice(rs)
        .map_err(|_| "invalid ECDSA P-384 signature".to_string())?;
    vk.verify(msg, &sig)
        .map_err(|_| "ECDSA P-384 cryptographic signature verification failed".to_string())
}

fn verify_openpgp_against_key(
    message: &[u8],
    sig: &OpenPgpSignatureInfo,
    key: &OpenPgpKeySummary,
) -> Result<(), String> {
    let signed_payload = openpgp_signed_payload(message, sig);
    let digest = hash_by_openpgp_algo(sig.hash_algo_id, &signed_payload)?;
    if digest.len() < 2 || digest[0] != sig.left16[0] || digest[1] != sig.left16[1] {
        return Err("signature hash prefix mismatch (content or key does not match)".to_string());
    }
    let material = key
        .material
        .as_ref()
        .ok_or_else(|| "missing key material".to_string())?;

    match material {
        OpenPgpKeyMaterial::Ed25519(pub32) => {
            let sig64 = if sig.pub_algo_id == 27 {
                // RFC 9580 Ed25519: 64 raw bytes
                if sig.sig_raw.len() < 64 {
                    return Err("truncated Ed25519 v6 signature".to_string());
                }
                sig.sig_raw[0..64].to_vec()
            } else {
                // RFC 4880 EdDSA legacy: two MPIs (r, s)
                let mut pos = 0usize;
                let r = pad_left(&read_mpi(&sig.sig_raw, &mut pos)?, 32);
                let s = pad_left(&read_mpi(&sig.sig_raw, &mut pos)?, 32);
                let mut combined = Vec::with_capacity(64);
                combined.extend_from_slice(&r);
                combined.extend_from_slice(&s);
                combined
            };
            verify_ed25519_raw(pub32, &digest, &sig64)
        }
        OpenPgpKeyMaterial::Rsa { n, e } => {
            let mut pos = 0usize;
            let raw_sig = read_mpi(&sig.sig_raw, &mut pos)?;
            verify_rsa_pkcs1_raw(n.as_slice(), e.as_slice(), sig.hash_algo_id, &signed_payload, &raw_sig)
        }
        OpenPgpKeyMaterial::EcdsaP256(point) => {
            if sig.hash_algo_id != 8 {
                return Err(format!("unsupported ECDSA P-256 hash algorithm {}", sig.hash_algo_id));
            }
            let mut pos = 0usize;
            let r = pad_left(&read_mpi(&sig.sig_raw, &mut pos)?, 32);
            let s = pad_left(&read_mpi(&sig.sig_raw, &mut pos)?, 32);
            let mut rs = Vec::with_capacity(64);
            rs.extend_from_slice(&r);
            rs.extend_from_slice(&s);
            verify_ecdsa_p256_raw(point.as_slice(), &signed_payload, &rs)
        }
        OpenPgpKeyMaterial::EcdsaP384(point) => {
            if sig.hash_algo_id != 9 {
                return Err(format!("unsupported ECDSA P-384 hash algorithm {}", sig.hash_algo_id));
            }
            let mut pos = 0usize;
            let r = pad_left(&read_mpi(&sig.sig_raw, &mut pos)?, 48);
            let s = pad_left(&read_mpi(&sig.sig_raw, &mut pos)?, 48);
            let mut rs = Vec::with_capacity(96);
            rs.extend_from_slice(&r);
            rs.extend_from_slice(&s);
            verify_ecdsa_p384_raw(point.as_slice(), &signed_payload, &rs)
        }
        OpenPgpKeyMaterial::Unsupported => {
            Err(format!("unsupported OpenPGP key algorithm {}", key.algorithm))
        }
    }
}

/// Write a new-format OpenPGP packet header + body.
fn write_openpgp_packet(out: &mut Vec<u8>, tag: u8, body: &[u8]) {
    out.push(0xC0 | (tag & 0x3F));
    if body.len() < 192 {
        out.push(body.len() as u8);
    } else if body.len() < 8384 {
        let adjusted = body.len() - 192;
        out.push(((adjusted >> 8) + 192) as u8);
        out.push((adjusted & 0xFF) as u8);
    } else {
        out.push(255);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    }
    out.extend_from_slice(body);
}

/// Merge packet groups of the same public certificate. Retaining the original
/// signatures preserves revocation evidence and historical validity periods.
pub fn merge_openpgp_public_keys(existing: &[u8], update: &[u8]) -> Result<Vec<u8>, String> {
    use std::collections::HashSet;

    fn groups(input: &[u8]) -> Result<Vec<Vec<OpenPgpPacket>>, String> {
        let armor = input
            .starts_with(b"-----BEGIN")
            .then(|| decode_ascii_armor(input))
            .transpose()?;
        let raw = match &armor {
            Some(armor) if armor.label == "PGP PUBLIC KEY BLOCK" => armor.body.as_slice(),
            Some(_) => return Err("expected an OpenPGP public key block".into()),
            None => input,
        };
        let mut packets = parse_openpgp_packets(raw)?.into_iter();
        let primary = packets
            .next()
            .filter(|packet| packet.tag == 6)
            .ok_or("expected an OpenPGP primary public key")?;
        let mut groups = vec![vec![primary]];
        for packet in packets {
            match packet.tag {
                2 => groups.last_mut().unwrap().push(packet),
                13 | 14 | 17 => groups.push(vec![packet]),
                _ => return Err("unexpected packet in OpenPGP public key".into()),
            }
        }
        Ok(groups)
    }

    let existing = groups(existing)?;
    let update = groups(update)?;
    if existing[0][0].body != update[0][0].body {
        return Err("OpenPGP primary key material does not match".into());
    }

    // Keep component order stable while collecting signatures from both exports.
    let mut index = std::collections::HashMap::new();
    let mut merged = Vec::<Vec<&OpenPgpPacket>>::new();
    let mut seen = HashSet::new();
    for group in existing.iter().chain(&update) {
        let anchor = &group[0];
        let position = *index
            .entry((anchor.tag, anchor.body.as_slice()))
            .or_insert_with(|| {
                merged.push(vec![anchor]);
                merged.len() - 1
            });
        for signature in &group[1..] {
            if seen.insert((position, signature.body.as_slice())) {
                merged[position].push(signature);
            }
        }
    }

    let mut output = Vec::new();
    for group in merged {
        for packet in group {
            write_openpgp_packet(&mut output, packet.tag, &packet.body);
        }
    }
    Ok(output)
}

fn write_mpi(out: &mut Vec<u8>, bytes: &[u8]) {
    let trimmed = bytes
        .iter()
        .position(|&b| b != 0)
        .map(|i| &bytes[i..])
        .unwrap_or(&[]);
    if trimmed.is_empty() {
        out.extend_from_slice(&0u16.to_be_bytes());
        return;
    }
    let leading_zeros = trimmed[0].leading_zeros() as usize;
    let bits = trimmed.len() * 8 - leading_zeros;
    out.extend_from_slice(&(bits as u16).to_be_bytes());
    out.extend_from_slice(trimmed);
}

fn build_v4_ed25519_pubkey_body(pub32: &[u8; 32], created_unix: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(64);
    body.push(4); // v4
    body.extend_from_slice(&created_unix.to_be_bytes());
    body.push(22); // EdDSA legacy
    body.push(ED25519_OID.len() as u8);
    body.extend_from_slice(ED25519_OID);
    let mut prefixed = Vec::with_capacity(33);
    prefixed.push(0x40);
    prefixed.extend_from_slice(pub32);
    write_mpi(&mut body, &prefixed);
    body
}

fn sign_openpgp_v4_ed25519_raw(
    message: &[u8],
    seed32: &[u8; 32],
    sig_type: u8,
    created_unix: u32,
) -> Result<(Vec<u8>, String), String> {
    use ed25519_dalek::Signer as _;

    let signing_key = ed25519_dalek::SigningKey::from_bytes(seed32);
    let pub32: [u8; 32] = signing_key.verifying_key().to_bytes();
    let pub_body = build_v4_ed25519_pubkey_body(&pub32, created_unix);
    let key_summary = parse_public_key_packet(&pub_body, false)?;
    let fp_bytes: Vec<u8> = (0..key_summary.fingerprint.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(&key_summary.fingerprint[i..i + 2], 16).ok())
        .collect();

    // Hashed subpackets: creation time (tag 2) + issuer fingerprint (tag 33).
    let mut hashed_sub = Vec::new();
    // Subpacket 2: Creation Time (len = 5: 1 type + 4 time)
    hashed_sub.push(5);
    hashed_sub.push(2);
    hashed_sub.extend_from_slice(&created_unix.to_be_bytes());
    // Subpacket 33: Issuer Fingerprint (len = 22: 1 type + 1 version(4) + 20 fp)
    hashed_sub.push(22);
    hashed_sub.push(33);
    hashed_sub.push(4);
    hashed_sub.extend_from_slice(&fp_bytes);

    let mut hashed_header = Vec::new();
    hashed_header.push(4); // v4
    hashed_header.push(sig_type);
    hashed_header.push(22); // EdDSA
    hashed_header.push(8); // SHA-256
    hashed_header.extend_from_slice(&(hashed_sub.len() as u16).to_be_bytes());
    hashed_header.extend_from_slice(&hashed_sub);

    let mut to_hash = Vec::with_capacity(message.len() + hashed_header.len() + 16);
    if sig_type == 0x01 {
        to_hash.extend_from_slice(&canonicalize_text_crlf(message));
    } else {
        to_hash.extend_from_slice(message);
    }
    to_hash.extend_from_slice(&hashed_header);
    to_hash.push(0x04);
    to_hash.push(0xFF);
    to_hash.extend_from_slice(&(hashed_header.len() as u32).to_be_bytes());

    let digest = Sha256::digest(&to_hash);
    let sig_bytes = signing_key.sign(&digest).to_bytes();

    // Unhashed subpacket: issuer key ID (tag 16)
    let mut unhashed_sub = Vec::new();
    unhashed_sub.push(9);
    unhashed_sub.push(16);
    unhashed_sub.extend_from_slice(&fp_bytes[12..20]);

    let mut sig_body = hashed_header;
    sig_body.extend_from_slice(&(unhashed_sub.len() as u16).to_be_bytes());
    sig_body.extend_from_slice(&unhashed_sub);
    sig_body.push(digest[0]);
    sig_body.push(digest[1]);
    write_mpi(&mut sig_body, &sig_bytes[0..32]);
    write_mpi(&mut sig_body, &sig_bytes[32..64]);

    let mut packet = Vec::new();
    write_openpgp_packet(&mut packet, 2, &sig_body);
    Ok((packet, key_summary.fingerprint))
}

/// Export an RFC 4880 v4 Ed25519 public key block (`-----BEGIN PGP PUBLIC KEY BLOCK-----`)
/// from a 32-byte Ed25519 seed, UID string, and creation timestamp.
pub fn export_openpgp_ed25519_public_key(
    seed32: &[u8; 32],
    user_id: &str,
    created_unix: u32,
) -> Result<(String, String), String> {
    let signing_key = ed25519_dalek::SigningKey::from_bytes(seed32);
    let pub32: [u8; 32] = signing_key.verifying_key().to_bytes();
    let pub_body = build_v4_ed25519_pubkey_body(&pub32, created_unix);
    let summary = parse_public_key_packet(&pub_body, false)?;

    let mut packets = Vec::new();
    write_openpgp_packet(&mut packets, 6, &pub_body);
    let user_id = match user_id.trim() {
        "" => b"soraneDocs signer".as_slice(),
        user_id => user_id.as_bytes(),
    };
    let uid_len = u32::try_from(user_id.len()).map_err(|_| "OpenPGP User ID too long")?;
    // RFC 4880 v4 certification hashes the framed primary key and User ID.
    let mut certification = Vec::new();
    certification.push(0x99);
    certification.extend_from_slice(&(pub_body.len() as u16).to_be_bytes());
    certification.extend_from_slice(&pub_body);
    certification.push(0xB4);
    certification.extend_from_slice(&uid_len.to_be_bytes());
    certification.extend_from_slice(user_id);

    let (self_signature, _) =
        sign_openpgp_v4_ed25519_raw(&certification, seed32, 0x13, created_unix)?;
    write_openpgp_packet(&mut packets, 13, user_id);
    packets.extend_from_slice(&self_signature);
    Ok((
        encode_ascii_armor("PGP PUBLIC KEY BLOCK", &packets),
        summary.fingerprint,
    ))
}

/// Create an ASCII-armored RFC 4880 v4 Ed25519 detached signature (`-----BEGIN PGP SIGNATURE-----`).
pub fn sign_openpgp_ed25519_detached(
    message: &[u8],
    seed32: &[u8; 32],
    created_unix: u32,
) -> Result<(String, String), String> {
    let (pkt, fp) = sign_openpgp_v4_ed25519_raw(message, seed32, 0x00, created_unix)?;
    Ok((encode_ascii_armor("PGP SIGNATURE", &pkt), fp))
}

/// Create an RFC 4880 Cleartext Signed Message (`-----BEGIN PGP SIGNED MESSAGE-----`)
/// ideal for plain-text or Markdown documents.
pub fn sign_openpgp_ed25519_cleartext(
    text: &str,
    seed32: &[u8; 32],
    created_unix: u32,
) -> Result<(String, String), String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut canonical = String::new();
    let mut escaped = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            canonical.push_str("\r\n");
            escaped.push('\n');
        }
        canonical.push_str(line.trim_end_matches([' ', '\t', '\r']));
        if line.starts_with('-') {
            escaped.push_str("- ");
        }
        escaped.push_str(line);
    }
    let (pkt, fp) =
        sign_openpgp_v4_ed25519_raw(canonical.as_bytes(), seed32, 0x01, created_unix)?;
    let sig_armor = encode_ascii_armor("PGP SIGNATURE", &pkt);
    let out = format!(
        "-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA256\n\n{escaped}\n{sig_armor}"
    );
    Ok((out, fp))
}

// ---------------------------------------------------------------------------
// OpenSSH SSHSIG (PROTOCOL.sshsig)
// ---------------------------------------------------------------------------

fn read_ssh_string<'a>(buf: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
    if *pos + 4 > buf.len() {
        return Err("truncated SSH wire string length".to_string());
    }
    let len = u32::from_be_bytes([buf[*pos], buf[*pos + 1], buf[*pos + 2], buf[*pos + 3]]) as usize;
    *pos += 4;
    if *pos + len > buf.len() {
        return Err("truncated SSH wire string payload".to_string());
    }
    let slice = &buf[*pos..*pos + len];
    *pos += len;
    Ok(slice)
}

fn write_ssh_string(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}

/// Parsed OpenSSH `SSHSIG` detached signature metadata (`-----BEGIN SSH SIGNATURE-----`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SshSigInfo {
    pub version: u32,
    pub namespace: String,
    pub hash_algorithm: String,
    pub key_type: String,
    pub key_fingerprint_sha256: String,
    pub signature_type: String,
    #[serde(skip)]
    pubkey_blob: Vec<u8>,
    #[serde(skip)]
    reserved: Vec<u8>,
    #[serde(skip)]
    sig_blob: Vec<u8>,
}

/// Decode and parse an armored OpenSSH `SSHSIG` detached signature.
pub fn parse_sshsig(input: &[u8]) -> Result<SshSigInfo, String> {
    if input.len() > MAX_SIGNATURE_BYTES {
        return Err("SSHSIG input exceeds size limit".to_string());
    }
    let text = std::str::from_utf8(input).map_err(|_| "SSHSIG input is not UTF-8")?;
    let mut b64 = String::new();
    let mut in_body = false;
    let mut found_end = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == "-----BEGIN SSH SIGNATURE-----" {
            in_body = true;
            continue;
        }
        if trimmed == "-----END SSH SIGNATURE-----" {
            found_end = true;
            break;
        }
        if in_body && !trimmed.is_empty() {
            b64.push_str(trimmed);
        }
    }
    if !in_body || !found_end {
        return Err("missing BEGIN/END SSH SIGNATURE armor markers".to_string());
    }
    let raw = STANDARD
        .decode(b64.as_bytes())
        .map_err(|e| format!("invalid SSHSIG base64: {e}"))?;
    if raw.len() < 10 || &raw[0..6] != b"SSHSIG" {
        return Err("invalid SSHSIG magic header".to_string());
    }
    let mut pos = 6usize;
    let version = u32::from_be_bytes([raw[pos], raw[pos + 1], raw[pos + 2], raw[pos + 3]]);
    pos += 4;
    if version != 1 {
        return Err(format!("unsupported SSHSIG version {version}"));
    }
    let pubkey_blob = read_ssh_string(&raw, &mut pos)?.to_vec();
    let namespace = std::str::from_utf8(read_ssh_string(&raw, &mut pos)?)
        .map_err(|_| "SSHSIG namespace is not UTF-8")?
        .to_string();
    let reserved = read_ssh_string(&raw, &mut pos)?.to_vec();
    let hash_algorithm = std::str::from_utf8(read_ssh_string(&raw, &mut pos)?)
        .map_err(|_| "SSHSIG hash_algorithm is not UTF-8")?
        .to_string();
    let sig_blob = read_ssh_string(&raw, &mut pos)?.to_vec();

    let mut kpos = 0usize;
    let key_type = std::str::from_utf8(read_ssh_string(&pubkey_blob, &mut kpos)?)
        .map_err(|_| "SSHSIG key type is not UTF-8")?
        .to_string();
    let mut spos = 0usize;
    let signature_type = std::str::from_utf8(read_ssh_string(&sig_blob, &mut spos)?)
        .map_err(|_| "SSHSIG signature type is not UTF-8")?
        .to_string();
    let fp = format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(&pubkey_blob)));

    Ok(SshSigInfo {
        version,
        namespace,
        hash_algorithm,
        key_type,
        key_fingerprint_sha256: fp,
        signature_type,
        pubkey_blob,
        reserved,
        sig_blob,
    })
}

fn sshsig_signed_data(message: &[u8], info: &SshSigInfo) -> Result<Vec<u8>, String> {
    let msg_hash: Vec<u8> = match info.hash_algorithm.as_str() {
        "sha256" => Sha256::digest(message).to_vec(),
        "sha512" => Sha512::digest(message).to_vec(),
        other => return Err(format!("unsupported SSHSIG hash algorithm {other:?}")),
    };
    let mut data = Vec::with_capacity(64 + info.namespace.len() + msg_hash.len());
    data.extend_from_slice(b"SSHSIG");
    write_ssh_string(&mut data, info.namespace.as_bytes());
    write_ssh_string(&mut data, &info.reserved);
    write_ssh_string(&mut data, info.hash_algorithm.as_bytes());
    write_ssh_string(&mut data, &msg_hash);
    Ok(data)
}

/// Match an SSH public key blob against an OpenSSH `.pub` line or `allowed_signers` file.
/// Returns `Some(principal_or_comment)` if matched.
fn match_ssh_allowed_signers(pubkey_blob: &[u8], allowed_text: &str) -> Option<String> {
    for raw_line in allowed_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        // Format 1: standard `.pub` line (`ssh-ed25519 AAAA... [comment]`)
        if tokens.len() >= 2
            && (tokens[0].starts_with("ssh-") || tokens[0].starts_with("ecdsa-sha2-"))
            && let Ok(decoded) = STANDARD.decode(tokens[1])
            && decoded == pubkey_blob
        {
            let label = tokens.get(2).copied().unwrap_or(tokens[0]);
            return Some(label.to_string());
        }
        // Format 2: `allowed_signers` (`<principal> [options] <keytype> <base64>`)
        for idx in 1..tokens.len().saturating_sub(1) {
            if (tokens[idx].starts_with("ssh-") || tokens[idx].starts_with("ecdsa-sha2-"))
                && let Ok(decoded) = STANDARD.decode(tokens[idx + 1])
                && decoded == pubkey_blob
            {
                return Some(tokens[0].to_string());
            }
        }
    }
    None
}

/// Export an OpenSSH `ssh-ed25519` public key line (`ssh-ed25519 AAAA... comment`)
/// and its `SHA256:...` fingerprint from a 32-byte Ed25519 seed.
pub fn export_ssh_ed25519_public_key(
    seed32: &[u8; 32],
    comment: &str,
) -> Result<(String, String), String> {
    let sk = ed25519_dalek::SigningKey::from_bytes(seed32);
    let pk_bytes = sk.verifying_key().to_bytes();
    let mut pub_blob = Vec::new();
    write_ssh_string(&mut pub_blob, b"ssh-ed25519");
    write_ssh_string(&mut pub_blob, &pk_bytes);
    let fp = format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(&pub_blob)));
    let line = if comment.trim().is_empty() {
        format!("ssh-ed25519 {}", STANDARD.encode(&pub_blob))
    } else {
        format!("ssh-ed25519 {} {}", STANDARD.encode(&pub_blob), comment.trim())
    };
    Ok((line, fp))
}

/// Create an armored OpenSSH `SSHSIG` detached signature (`-----BEGIN SSH SIGNATURE-----`)
/// interoperable with `ssh-keygen -Y verify`.
/// Format the OpenSSH public key line (`ssh-ed25519 <base64>`) for an Ed25519 seed.
pub fn ed25519_ssh_public_key(seed32: &[u8; 32]) -> String {
    let sk = ed25519_dalek::SigningKey::from_bytes(seed32);
    let pk_bytes = sk.verifying_key().to_bytes();
    let mut pub_blob = Vec::new();
    write_ssh_string(&mut pub_blob, b"ssh-ed25519");
    write_ssh_string(&mut pub_blob, &pk_bytes);
    format!("ssh-ed25519 {}", STANDARD.encode(&pub_blob))
}

pub fn sign_sshsig_ed25519(
    message: &[u8],
    seed32: &[u8; 32],
    namespace: &str,
) -> Result<(String, String), String> {
    use ed25519_dalek::Signer as _;

    let ns = if namespace.trim().is_empty() {
        "file"
    } else {
        namespace.trim()
    };
    let sk = ed25519_dalek::SigningKey::from_bytes(seed32);
    let pk_bytes = sk.verifying_key().to_bytes();
    let mut pub_blob = Vec::new();
    write_ssh_string(&mut pub_blob, b"ssh-ed25519");
    write_ssh_string(&mut pub_blob, &pk_bytes);
    let fp = format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(&pub_blob)));

    let msg_hash = Sha512::digest(message);
    let mut signed_data = Vec::new();
    signed_data.extend_from_slice(b"SSHSIG");
    write_ssh_string(&mut signed_data, ns.as_bytes());
    write_ssh_string(&mut signed_data, b"");
    write_ssh_string(&mut signed_data, b"sha512");
    write_ssh_string(&mut signed_data, &msg_hash);

    let sig = sk.sign(&signed_data).to_bytes();
    let mut sig_blob = Vec::new();
    write_ssh_string(&mut sig_blob, b"ssh-ed25519");
    write_ssh_string(&mut sig_blob, &sig);

    let mut wire = Vec::new();
    wire.extend_from_slice(b"SSHSIG");
    wire.extend_from_slice(&1u32.to_be_bytes());
    write_ssh_string(&mut wire, &pub_blob);
    write_ssh_string(&mut wire, ns.as_bytes());
    write_ssh_string(&mut wire, b"");
    write_ssh_string(&mut wire, b"sha512");
    write_ssh_string(&mut wire, &sig_blob);

    let b64 = STANDARD.encode(&wire);
    let mut armored = String::from("-----BEGIN SSH SIGNATURE-----\n");
    for chunk in b64.as_bytes().chunks(70) {
        armored.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        armored.push('\n');
    }
    armored.push_str("-----END SSH SIGNATURE-----\n");
    Ok((armored, fp))
}

// ---------------------------------------------------------------------------
// Unified detached & cleartext signature verification
// ---------------------------------------------------------------------------

/// Format of a detected detached or cleartext signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetachedSignatureFormat {
    OpenPgpDetached,
    OpenPgpCleartext,
    SshSig,
    MlDsa65,
    SlhDsaSha2_128f,
    FnDsa512,
}

/// Unified verification result for OpenPGP and `SSHSIG` signatures.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DetachedSignatureVerification {
    pub format: DetachedSignatureFormat,
    /// `true` when cryptographic verification succeeded AND any supplied trust/signer constraint matched.
    pub verified: bool,
    pub crypto_valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trusted_signer_matched: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signer_identity: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub algorithm: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hash_algorithm: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_unix: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// Verify an OpenSSH `SSHSIG` signature against `message` and optional `allowed_signers` / `.pub` text.
pub fn verify_sshsig(
    message: &[u8],
    sig_bytes: &[u8],
    expected_namespace: Option<&str>,
    allowed_signers: Option<&str>,
) -> DetachedSignatureVerification {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    let info = match parse_sshsig(sig_bytes) {
        Ok(i) => i,
        Err(e) => {
            return DetachedSignatureVerification {
                format: DetachedSignatureFormat::SshSig,
                verified: false,
                crypto_valid: false,
                trusted_signer_matched: None,
                signer_identity: None,
                key_fingerprint: None,
                algorithm: None,
                hash_algorithm: None,
                created_unix: None,
                namespace: None,
                errors: vec![e],
                warnings,
            };
        }
    };

    if let Some(exp_ns) = expected_namespace.filter(|s| !s.is_empty())
        && info.namespace != exp_ns
    {
        errors.push(format!(
            "SSHSIG namespace mismatch: expected {exp_ns:?}, got {:?}",
            info.namespace
        ));
    }

    let mut crypto_valid = false;
    match sshsig_signed_data(message, &info) {
        Ok(signed_data) => {
            let verify_res: Result<(), String> = (|| {
                let mut kpos = 0usize;
                let ktype = read_ssh_string(&info.pubkey_blob, &mut kpos)?;
                let mut spos = 0usize;
                let stype = read_ssh_string(&info.sig_blob, &mut spos)?;
                let sdata = read_ssh_string(&info.sig_blob, &mut spos)?;

                match (ktype, stype) {
                    (b"ssh-ed25519", b"ssh-ed25519") => {
                        let pk = read_ssh_string(&info.pubkey_blob, &mut kpos)?;
                        verify_ed25519_raw(pk, &signed_data, sdata)
                            .map_err(|_| "SSHSIG Ed25519 verification failed".to_string())
                    }
                    (b"ecdsa-sha2-nistp256", b"ecdsa-sha2-nistp256") => {
                        let _curve = read_ssh_string(&info.pubkey_blob, &mut kpos)?;
                        let point = read_ssh_string(&info.pubkey_blob, &mut kpos)?;
                        let mut rpos = 0usize;
                        let r = pad_left(read_ssh_string(sdata, &mut rpos)?, 32);
                        let s = pad_left(read_ssh_string(sdata, &mut rpos)?, 32);
                        let mut rs = Vec::with_capacity(64);
                        rs.extend_from_slice(&r);
                        rs.extend_from_slice(&s);
                        verify_ecdsa_p256_raw(point, &signed_data, &rs)
                            .map_err(|_| "SSHSIG ECDSA P-256 verification failed".to_string())
                    }
                    (b"ssh-rsa", b"rsa-sha2-256" | b"rsa-sha2-512") => {
                        let e = read_ssh_string(&info.pubkey_blob, &mut kpos)?;
                        let n = read_ssh_string(&info.pubkey_blob, &mut kpos)?;
                        let hash_algo_id = if stype == b"rsa-sha2-512" { 10 } else { 8 };
                        verify_rsa_pkcs1_raw(n, e, hash_algo_id, &signed_data, sdata)
                            .map_err(|_| "SSHSIG RSA verification failed".to_string())
                    }
                    _ => Err(format!(
                        "unsupported SSHSIG key/signature pair ({} / {})",
                        info.key_type, info.signature_type
                    )),
                }
            })();
            match verify_res {
                Ok(()) => crypto_valid = true,
                Err(e) => errors.push(e),
            }
        }
        Err(e) => errors.push(e),
    }

    let mut signer_identity = None;
    let trusted_signer_matched = if let Some(allowed) = allowed_signers {
        if let Some(principal) = match_ssh_allowed_signers(&info.pubkey_blob, allowed) {
            signer_identity = Some(principal);
            Some(true)
        } else {
            errors.push("SSHSIG public key is not listed in allowed_signers".to_string());
            Some(false)
        }
    } else {
        warnings.push(
            "no allowed_signers or public key supplied; verified self-consistency only".to_string(),
        );
        None
    };

    let verified = crypto_valid && errors.is_empty();
    DetachedSignatureVerification {
        format: DetachedSignatureFormat::SshSig,
        verified,
        crypto_valid,
        trusted_signer_matched,
        signer_identity,
        key_fingerprint: Some(info.key_fingerprint_sha256),
        algorithm: Some(info.signature_type),
        hash_algorithm: Some(info.hash_algorithm),
        created_unix: None,
        namespace: Some(info.namespace),
        errors,
        warnings,
    }
}

/// Verify an OpenPGP detached signature (or RFC 4880 cleartext signed message)
/// against optional OpenPGP public key bytes (`.asc` / `.pgp`).
pub fn verify_openpgp_detached(
    message: &[u8],
    sig_bytes: &[u8],
    public_key_bytes: Option<&[u8]>,
) -> DetachedSignatureVerification {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    // Detect cleartext-signed message if sig_bytes begins with BEGIN PGP SIGNED MESSAGE.
    let (format, effective_msg, sig_result) = if std::str::from_utf8(sig_bytes)
        .is_ok_and(|s| s.contains("-----BEGIN PGP SIGNED MESSAGE-----"))
    {
        match parse_cleartext_signed_message(sig_bytes) {
            Ok(cs) => (
                DetachedSignatureFormat::OpenPgpCleartext,
                cs.canonical_bytes,
                parse_openpgp_signature(&cs.signature_packets),
            ),
            Err(e) => {
                return DetachedSignatureVerification {
                    format: DetachedSignatureFormat::OpenPgpCleartext,
                    verified: false,
                    crypto_valid: false,
                    trusted_signer_matched: None,
                    signer_identity: None,
                    key_fingerprint: None,
                    algorithm: None,
                    hash_algorithm: None,
                    created_unix: None,
                    namespace: None,
                    errors: vec![e],
                    warnings,
                };
            }
        }
    } else {
        (
            DetachedSignatureFormat::OpenPgpDetached,
            message.to_vec(),
            parse_openpgp_signature(sig_bytes),
        )
    };

    let sig_result = sig_result.and_then(|signature| {
        if matches!(signature.sig_type, 0x00 | 0x01) {
            Ok(signature)
        } else {
            Err("OpenPGP signature is not a document signature".to_string())
        }
    });
    let sig = match sig_result {
        Ok(s) => s,
        Err(e) => {
            return DetachedSignatureVerification {
                format,
                verified: false,
                crypto_valid: false,
                trusted_signer_matched: None,
                signer_identity: None,
                key_fingerprint: None,
                algorithm: None,
                hash_algorithm: None,
                created_unix: None,
                namespace: None,
                errors: vec![e],
                warnings,
            };
        }
    };

    let mut crypto_valid = false;
    let mut trusted_signer_matched = None;
    let mut signer_identity = None;
    let mut key_fingerprint = sig
        .issuer_fingerprint
        .clone()
        .or_else(|| sig.issuer_key_id.clone());

    if let Some(pk_bytes) = public_key_bytes {
        match parse_openpgp_public_key(pk_bytes) {
            Ok(key_info) => {
                let mut candidates = vec![&key_info.primary];
                candidates.extend(key_info.subkeys.iter());

                // Prefer key matching issuer fingerprint or issuer key ID, falling back to trying all.
                let mut matched_key = candidates.iter().copied().find(|k| {
                    sig.issuer_fingerprint
                        .as_deref()
                        .is_some_and(|fp| fp.eq_ignore_ascii_case(&k.fingerprint))
                        || sig
                            .issuer_key_id
                            .as_deref()
                            .is_some_and(|kid| kid.eq_ignore_ascii_case(&k.key_id))
                });
                if matched_key.is_none() {
                    matched_key = Some(&key_info.primary);
                }

                if let Some(key) = matched_key {
                    key_fingerprint = Some(key.fingerprint.clone());
                    signer_identity = key_info.user_ids.first().cloned();
                    match verify_openpgp_against_key(&effective_msg, &sig, key) {
                        Ok(()) => {
                            crypto_valid = true;
                            trusted_signer_matched = Some(true);
                        }
                        Err(e) => {
                            trusted_signer_matched = Some(false);
                            errors.push(e);
                        }
                    }
                }
            }
            Err(e) => errors.push(format!("invalid OpenPGP public key: {e}")),
        }
    } else {
        warnings.push(
            "no OpenPGP public key supplied; parsed signature metadata only (unverified)"
                .to_string(),
        );
    }

    let verified = crypto_valid && errors.is_empty();
    DetachedSignatureVerification {
        format,
        verified,
        crypto_valid,
        trusted_signer_matched,
        signer_identity,
        key_fingerprint,
        algorithm: Some(sig.pub_algo),
        hash_algorithm: Some(sig.hash_algo),
        created_unix: sig.created_unix,
        namespace: None,
        errors,
        warnings,
    }
}

const PQC_SIG_ARMOR: &str = "SORANE PQC SIGNATURE";
const PQC_PUB_ARMOR: &str = "SORANE PQC PUBLIC KEY";

fn decode_pqc_armor(input: &[u8], expected_label: &str) -> Result<Vec<u8>, String> {
    if input.len() > MAX_SIGNATURE_BYTES {
        return Err("armored PQC input exceeds size limit".to_string());
    }
    let text = std::str::from_utf8(input).map_err(|_| "armored PQC input is not UTF-8")?;
    let begin_marker = format!("-----BEGIN {expected_label}-----");
    let end_marker = format!("-----END {expected_label}-----");
    let mut lines = text.lines();
    let mut found_begin = false;
    for line in &mut lines {
        if line.trim() == begin_marker {
            found_begin = true;
            break;
        }
    }
    if !found_begin {
        return Err(format!("missing {begin_marker} header"));
    }
    let mut b64 = String::new();
    let mut expected_crc: Option<u32> = None;
    let mut in_headers = true;
    let mut found_end = false;
    for line in lines {
        let trimmed = line.trim();
        if trimmed == end_marker {
            found_end = true;
            break;
        }
        if in_headers {
            if trimmed.is_empty() {
                in_headers = false;
                continue;
            }
            if trimmed.contains(':') {
                continue;
            }
            in_headers = false;
        }
        if let Some(crc_b64) = trimmed.strip_prefix('=') {
            if crc_b64.len() == 4 {
                let bytes = STANDARD
                    .decode(crc_b64)
                    .map_err(|e| format!("invalid PQC CRC24 base64: {e}"))?;
                if bytes.len() == 3 {
                    expected_crc =
                        Some(((bytes[0] as u32) << 16) | ((bytes[1] as u32) << 8) | (bytes[2] as u32));
                }
            }
            continue;
        }
        b64.push_str(trimmed);
    }
    if !found_end {
        return Err(format!("missing {end_marker} footer"));
    }
    let body = STANDARD
        .decode(b64.as_bytes())
        .map_err(|e| format!("invalid PQC armor base64: {e}"))?;
    if let Some(crc) = expected_crc
        && crc24_openpgp(&body) != crc
    {
        return Err("PQC armor CRC24 checksum mismatch".to_string());
    }
    Ok(body)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PqcPublicKeyEnvelope {
    v: u8,
    alg: String,
    label: String,
    fingerprint: String,
    pk_b64: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PqcSignatureEnvelope {
    v: u8,
    alg: String,
    namespace: String,
    fingerprint: String,
    msg_sha256_b64: String,
    sig_b64: String,
}

fn pqc_signing_input(alg: &str, namespace: &str, message: &[u8]) -> (Vec<u8>, [u8; 32]) {
    let digest: [u8; 32] = Sha256::digest(message).into();
    let mut input = Vec::with_capacity(64 + alg.len() + namespace.len());
    input.extend_from_slice(b"SORANE-PQC-DETACHED-V1\0");
    input.extend_from_slice(alg.as_bytes());
    input.push(0);
    input.extend_from_slice(namespace.as_bytes());
    input.push(0);
    input.extend_from_slice(&digest);
    (input, digest)
}

fn derive_slhdsa_128f_seeds(seed32: &[u8; 32]) -> ([u8; 16], [u8; 16], [u8; 16]) {
    let mut h = sha2::Sha512::new();
    h.update(b"sorane-slhdsa-sha2-128f-keygen-v1\0");
    h.update(seed32);
    let out: [u8; 64] = h.finalize().into();
    let mut s1 = [0u8; 16];
    let mut s2 = [0u8; 16];
    let mut s3 = [0u8; 16];
    s1.copy_from_slice(&out[0..16]);
    s2.copy_from_slice(&out[16..32]);
    s3.copy_from_slice(&out[32..48]);
    (s1, s2, s3)
}

/// Export an `ML-DSA-65` public key envelope from a 32-byte seed. Returns `(armored_pem, sha256_fingerprint)`.
pub fn export_mldsa65_public_key(seed: &[u8; 32], label: &str) -> Result<(String, String), String> {
    use ml_dsa::{Keypair as _, MlDsa65, SigningKey};
    let sk = SigningKey::<MlDsa65>::from_seed(&(*seed).into());
    let vk_bytes = sk.verifying_key().encode();
    let fp = hex_upper(&Sha256::digest(vk_bytes.as_slice()));
    let env = PqcPublicKeyEnvelope {
        v: 1,
        alg: "ML-DSA-65".to_string(),
        label: label.to_string(),
        fingerprint: fp.clone(),
        pk_b64: STANDARD.encode(vk_bytes.as_slice()),
    };
    let json = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
    Ok((encode_ascii_armor(PQC_PUB_ARMOR, &json), fp))
}

/// Sign `message` with `ML-DSA-65` (FIPS 204) using a 32-byte seed and namespace. Returns `(armored_sig, sha256_fingerprint)`.
pub fn sign_mldsa65_detached(
    message: &[u8],
    seed: &[u8; 32],
    namespace: &str,
) -> Result<(String, String), String> {
    use ml_dsa::{Keypair as _, MlDsa65, SigningKey, signature::Signer as _};
    let sk = SigningKey::<MlDsa65>::from_seed(&(*seed).into());
    let vk_bytes = sk.verifying_key().encode();
    let fp = hex_upper(&Sha256::digest(vk_bytes.as_slice()));
    let (input, digest) = pqc_signing_input("ML-DSA-65", namespace, message);
    let sig = sk.sign(&input);
    let sig_bytes = sig.encode();
    let env = PqcSignatureEnvelope {
        v: 1,
        alg: "ML-DSA-65".to_string(),
        namespace: namespace.to_string(),
        fingerprint: fp.clone(),
        msg_sha256_b64: STANDARD.encode(digest),
        sig_b64: STANDARD.encode(sig_bytes.as_slice()),
    };
    let json = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
    Ok((encode_ascii_armor(PQC_SIG_ARMOR, &json), fp))
}

/// Export an `SLH-DSA-SHA2-128f` public key envelope from a 32-byte seed. Returns `(armored_pem, sha256_fingerprint)`.
pub fn export_slhdsa_sha2_128f_public_key(
    seed: &[u8; 32],
    label: &str,
) -> Result<(String, String), String> {
    use slh_dsa::signature::Keypair as _;
    let (s1, s2, s3) = derive_slhdsa_128f_seeds(seed);
    let sk = slh_dsa::SigningKey::<slh_dsa::Sha2_128f>::slh_keygen_internal(&s1, &s2, &s3);
    let vk_bytes = sk.verifying_key().to_bytes();
    let fp = hex_upper(&Sha256::digest(vk_bytes.as_slice()));
    let env = PqcPublicKeyEnvelope {
        v: 1,
        alg: "SLH-DSA-SHA2-128f".to_string(),
        label: label.to_string(),
        fingerprint: fp.clone(),
        pk_b64: STANDARD.encode(vk_bytes.as_slice()),
    };
    let json = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
    Ok((encode_ascii_armor(PQC_PUB_ARMOR, &json), fp))
}

/// Derive raw encoded `ML-DSA-65` public key bytes from a 32-byte seed.
pub fn mldsa65_public_key_bytes(seed: &[u8; 32]) -> Vec<u8> {
    use ml_dsa::{Keypair as _, MlDsa65, SigningKey};
    let sk = SigningKey::<MlDsa65>::from_seed(&(*seed).into());
    sk.verifying_key().encode().as_slice().to_vec()
}

/// Sign raw `message` bytes with `ML-DSA-65` from a 32-byte seed.
pub fn sign_mldsa65_raw(seed: &[u8; 32], message: &[u8]) -> Vec<u8> {
    use ml_dsa::{MlDsa65, SigningKey, signature::Signer as _};
    let sk = SigningKey::<MlDsa65>::from_seed(&(*seed).into());
    sk.sign(message).encode().as_slice().to_vec()
}

/// Verify a raw `ML-DSA-65` signature over `message` with raw encoded public key bytes.
pub fn verify_mldsa65_raw(pk_bytes: &[u8], message: &[u8], sig_raw: &[u8]) -> bool {
    use ml_dsa::{MlDsa65, Signature, VerifyingKey, signature::Verifier as _};
    let (Ok(enc_vk), Ok(sig)) = (
        ml_dsa::EncodedVerifyingKey::<MlDsa65>::try_from(pk_bytes),
        Signature::<MlDsa65>::try_from(sig_raw),
    ) else {
        return false;
    };
    let vk = VerifyingKey::<MlDsa65>::decode(&enc_vk);
    vk.verify(message, &sig).is_ok()
}

/// Verify a raw `SLH-DSA-SHA2-128f` signature over `message` with raw encoded public key bytes.
pub fn verify_slhdsa_128f_raw(pk_bytes: &[u8], message: &[u8], sig_raw: &[u8]) -> bool {
    use slh_dsa::signature::Verifier as _;
    let (Ok(vk), Ok(sig)) = (
        slh_dsa::VerifyingKey::<slh_dsa::Sha2_128f>::try_from(pk_bytes),
        slh_dsa::Signature::<slh_dsa::Sha2_128f>::try_from(sig_raw),
    ) else {
        return false;
    };
    vk.verify(message, &sig).is_ok()
}

struct SeedSha256Rng {
    seed: [u8; 32],
    counter: u64,
}

impl SeedSha256Rng {
    fn new(seed: &[u8; 32], domain: &[u8]) -> Self {
        let mut h = Sha256::new();
        h.update(domain);
        h.update(seed);
        Self {
            seed: h.finalize().into(),
            counter: 0,
        }
    }
}

impl fn_dsa::RngCore for SeedSha256Rng {
    fn next_u32(&mut self) -> u32 {
        let mut buf = [0u8; 4];
        self.fill_bytes(&mut buf);
        u32::from_le_bytes(buf)
    }

    fn next_u64(&mut self) -> u64 {
        let mut buf = [0u8; 8];
        self.fill_bytes(&mut buf);
        u64::from_le_bytes(buf)
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        for chunk in dest.chunks_mut(32) {
            let mut h = Sha256::new();
            h.update(&self.seed);
            h.update(&self.counter.to_le_bytes());
            self.counter = self.counter.wrapping_add(1);
            let block: [u8; 32] = h.finalize().into();
            chunk.copy_from_slice(&block[..chunk.len()]);
        }
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), fn_dsa::RngError> {
        self.fill_bytes(dest);
        Ok(())
    }
}

impl fn_dsa::CryptoRng for SeedSha256Rng {}

fn derive_fndsa512_keypair(seed: &[u8; 32]) -> (Vec<u8>, Vec<u8>) {
    use fn_dsa::{
        FN_DSA_LOGN_512, KeyPairGenerator, KeyPairGeneratorStandard, sign_key_size, vrfy_key_size,
    };
    let mut rng = SeedSha256Rng::new(seed, b"sorane-fndsa-512-keygen-v1\0");
    let mut kgen = KeyPairGeneratorStandard::default();
    let mut sk_buf = vec![0u8; sign_key_size(FN_DSA_LOGN_512)];
    let mut pk_buf = vec![0u8; vrfy_key_size(FN_DSA_LOGN_512)];
    kgen.keygen(FN_DSA_LOGN_512, &mut rng, &mut sk_buf, &mut pk_buf);
    (sk_buf, pk_buf)
}

/// Derive raw encoded `FN-DSA-512` public key bytes from a 32-byte seed.
pub fn fndsa512_public_key_bytes(seed: &[u8; 32]) -> Vec<u8> {
    derive_fndsa512_keypair(seed).1
}

/// Sign raw `message` bytes with `FN-DSA-512` from a 32-byte seed.
pub fn sign_fndsa512_raw(seed: &[u8; 32], message: &[u8]) -> Vec<u8> {
    use fn_dsa::{
        DOMAIN_NONE, FN_DSA_LOGN_512, HASH_ID_RAW, SigningKey, SigningKeyStandard, signature_size,
    };
    let (sk_buf, _) = derive_fndsa512_keypair(seed);
    let mut sk = SigningKeyStandard::decode(&sk_buf).expect("valid FN-DSA-512 signing key");
    let mut rng = SeedSha256Rng::new(seed, b"sorane-fndsa-512-sign-v1\0");
    let mut sig = vec![0u8; signature_size(FN_DSA_LOGN_512)];
    sk.sign(&mut rng, &DOMAIN_NONE, &HASH_ID_RAW, message, &mut sig);
    sig
}

/// Verify a raw `FN-DSA-512` signature over `message` with raw encoded public key bytes.
pub fn verify_fndsa512_raw(pk_bytes: &[u8], message: &[u8], sig_raw: &[u8]) -> bool {
    use fn_dsa::{
        DOMAIN_NONE, FN_DSA_LOGN_512, HASH_ID_RAW, VerifyingKey, VerifyingKeyStandard,
        signature_size, vrfy_key_size,
    };
    if pk_bytes.len() != vrfy_key_size(FN_DSA_LOGN_512)
        || sig_raw.is_empty()
        || sig_raw.len() > signature_size(FN_DSA_LOGN_512)
    {
        return false;
    }
    let Some(vk) = VerifyingKeyStandard::decode(pk_bytes) else {
        return false;
    };
    vk.verify(sig_raw, &DOMAIN_NONE, &HASH_ID_RAW, message)
}

/// Export an `FN-DSA-512` public key envelope from a 32-byte seed. Returns `(armored_pem, sha256_fingerprint)`.
pub fn export_fndsa512_public_key(seed: &[u8; 32], label: &str) -> Result<(String, String), String> {
    let pk_bytes = fndsa512_public_key_bytes(seed);
    let fp = hex_upper(&Sha256::digest(&pk_bytes));
    let env = PqcPublicKeyEnvelope {
        v: 1,
        alg: "FN-DSA-512".to_string(),
        label: label.to_string(),
        fingerprint: fp.clone(),
        pk_b64: STANDARD.encode(&pk_bytes),
    };
    let json = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
    Ok((encode_ascii_armor(PQC_PUB_ARMOR, &json), fp))
}

/// Sign `message` with `FN-DSA-512` using a 32-byte seed and namespace. Returns `(armored_sig, sha256_fingerprint)`.
pub fn sign_fndsa512_detached(
    message: &[u8],
    seed: &[u8; 32],
    namespace: &str,
) -> Result<(String, String), String> {
    let pk_bytes = fndsa512_public_key_bytes(seed);
    let fp = hex_upper(&Sha256::digest(&pk_bytes));
    let (input, digest) = pqc_signing_input("FN-DSA-512", namespace, message);
    let sig_bytes = sign_fndsa512_raw(seed, &input);
    let env = PqcSignatureEnvelope {
        v: 1,
        alg: "FN-DSA-512".to_string(),
        namespace: namespace.to_string(),
        fingerprint: fp.clone(),
        msg_sha256_b64: STANDARD.encode(digest),
        sig_b64: STANDARD.encode(&sig_bytes),
    };
    let json = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
    Ok((encode_ascii_armor(PQC_SIG_ARMOR, &json), fp))
}

/// Sign `message` with `SLH-DSA-SHA2-128f` (FIPS 205) using a 32-byte seed and namespace. Returns `(armored_sig, sha256_fingerprint)`.
pub fn sign_slhdsa_sha2_128f_detached(
    message: &[u8],
    seed: &[u8; 32],
    namespace: &str,
) -> Result<(String, String), String> {
    use slh_dsa::signature::{Keypair as _, Signer as _};
    let (s1, s2, s3) = derive_slhdsa_128f_seeds(seed);
    let sk = slh_dsa::SigningKey::<slh_dsa::Sha2_128f>::slh_keygen_internal(&s1, &s2, &s3);
    let vk_bytes = sk.verifying_key().to_bytes();
    let fp = hex_upper(&Sha256::digest(vk_bytes.as_slice()));
    let (input, digest) = pqc_signing_input("SLH-DSA-SHA2-128f", namespace, message);
    let sig = sk.sign(&input);
    let sig_bytes = sig.to_bytes();
    let env = PqcSignatureEnvelope {
        v: 1,
        alg: "SLH-DSA-SHA2-128f".to_string(),
        namespace: namespace.to_string(),
        fingerprint: fp.clone(),
        msg_sha256_b64: STANDARD.encode(digest),
        sig_b64: STANDARD.encode(sig_bytes.as_slice()),
    };
    let json = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
    Ok((encode_ascii_armor(PQC_SIG_ARMOR, &json), fp))
}

/// Verify a `SORANE PQC SIGNATURE` detached signature (`ML-DSA-65` or `SLH-DSA-SHA2-128f`).
pub fn verify_pqc_detached(
    message: &[u8],
    sig_bytes: &[u8],
    public_key_bytes: Option<&[u8]>,
    expected_namespace: Option<&str>,
) -> DetachedSignatureVerification {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    let armor_body = match decode_pqc_armor(sig_bytes, PQC_SIG_ARMOR) {
        Ok(body) => body,
        Err(e) => {
            return DetachedSignatureVerification {
                format: DetachedSignatureFormat::MlDsa65,
                verified: false,
                crypto_valid: false,
                trusted_signer_matched: None,
                signer_identity: None,
                key_fingerprint: None,
                algorithm: None,
                hash_algorithm: Some("SHA-256".to_string()),
                created_unix: None,
                namespace: None,
                errors: vec![e],
                warnings,
            };
        }
    };

    let sig_env: PqcSignatureEnvelope = match serde_json::from_slice(&armor_body) {
        Ok(v) => v,
        Err(e) => {
            return DetachedSignatureVerification {
                format: DetachedSignatureFormat::MlDsa65,
                verified: false,
                crypto_valid: false,
                trusted_signer_matched: None,
                signer_identity: None,
                key_fingerprint: None,
                algorithm: None,
                hash_algorithm: Some("SHA-256".to_string()),
                created_unix: None,
                namespace: None,
                errors: vec![format!("invalid PQC signature JSON: {e}")],
                warnings,
            };
        }
    };

    let format = match sig_env.alg.as_str() {
        "ML-DSA-65" => DetachedSignatureFormat::MlDsa65,
        "SLH-DSA-SHA2-128f" => DetachedSignatureFormat::SlhDsaSha2_128f,
        "FN-DSA-512" => DetachedSignatureFormat::FnDsa512,
        other => {
            return DetachedSignatureVerification {
                format: DetachedSignatureFormat::MlDsa65,
                verified: false,
                crypto_valid: false,
                trusted_signer_matched: None,
                signer_identity: None,
                key_fingerprint: Some(sig_env.fingerprint),
                algorithm: Some(other.to_string()),
                hash_algorithm: Some("SHA-256".to_string()),
                created_unix: None,
                namespace: Some(sig_env.namespace),
                errors: vec![format!("unsupported PQC signature algorithm {other}")],
                warnings,
            };
        }
    };

    if let Some(ns) = expected_namespace
        && sig_env.namespace != ns
    {
        errors.push(format!(
            "namespace mismatch: expected {ns:?}, got {:?}",
            sig_env.namespace
        ));
    }

    let (input, actual_digest) = pqc_signing_input(&sig_env.alg, &sig_env.namespace, message);
    if STANDARD.encode(actual_digest) != sig_env.msg_sha256_b64 {
        errors.push("message SHA-256 digest mismatch".to_string());
    }

    let mut crypto_valid = false;
    let mut trusted_signer_matched = None;
    let mut signer_identity = None;

    if let Some(pk_raw) = public_key_bytes {
        match decode_pqc_armor(pk_raw, PQC_PUB_ARMOR)
            .ok()
            .and_then(|body| serde_json::from_slice::<PqcPublicKeyEnvelope>(&body).ok())
        {
            Some(pk_env) => {
                signer_identity = Some(pk_env.label.clone());
                if pk_env.alg != sig_env.alg {
                    errors.push(format!(
                        "public key algorithm {} does not match signature algorithm {}",
                        pk_env.alg, sig_env.alg
                    ));
                    trusted_signer_matched = Some(false);
                } else if let (Ok(pk_bytes), Ok(sig_raw)) = (
                    STANDARD.decode(pk_env.pk_b64.as_bytes()),
                    STANDARD.decode(sig_env.sig_b64.as_bytes()),
                ) {
                    let fp = hex_upper(&Sha256::digest(&pk_bytes));
                    trusted_signer_matched = Some(fp == sig_env.fingerprint);
                    if fp != sig_env.fingerprint {
                        errors.push("public key fingerprint does not match signature".to_string());
                    } else if sig_env.alg == "ML-DSA-65" {
                        if verify_mldsa65_raw(&pk_bytes, &input, &sig_raw) {
                            crypto_valid = true;
                        } else {
                            errors.push("ML-DSA-65 signature verification failed".to_string());
                        }
                    } else if sig_env.alg == "FN-DSA-512" {
                        if verify_fndsa512_raw(&pk_bytes, &input, &sig_raw) {
                            crypto_valid = true;
                        } else {
                            errors.push("FN-DSA-512 signature verification failed".to_string());
                        }
                    } else if verify_slhdsa_128f_raw(&pk_bytes, &input, &sig_raw) {
                        crypto_valid = true;
                    } else {
                        errors.push("SLH-DSA-SHA2-128f signature verification failed".to_string());
                    }
                } else {
                    errors.push("invalid base64 in PQC public key or signature".to_string());
                }
            }
            None => {
                errors.push("invalid SORANE PQC PUBLIC KEY armor".to_string());
                trusted_signer_matched = Some(false);
            }
        }
    } else {
        warnings.push("No PQC public key provided; cryptographic signature not verified.".to_string());
    }

    let verified = crypto_valid && errors.is_empty() && trusted_signer_matched == Some(true);
    DetachedSignatureVerification {
        format,
        verified,
        crypto_valid,
        trusted_signer_matched,
        signer_identity,
        key_fingerprint: Some(sig_env.fingerprint),
        algorithm: Some(sig_env.alg),
        hash_algorithm: Some("SHA-256".to_string()),
        created_unix: None,
        namespace: Some(sig_env.namespace),
        errors,
        warnings,
    }
}

/// Auto-detect and verify a detached OpenPGP signature, OpenPGP cleartext message,
/// OpenSSH `SSHSIG` signature, or `SORANE PQC SIGNATURE` (`ML-DSA-65` / `SLH-DSA-SHA2-128f`).
pub fn verify_detached_signature(
    message: &[u8],
    sig_bytes: &[u8],
    public_key_or_allowed_signers: Option<&[u8]>,
    expected_namespace: Option<&str>,
) -> DetachedSignatureVerification {
    if std::str::from_utf8(sig_bytes)
        .is_ok_and(|s| s.contains("-----BEGIN SORANE PQC SIGNATURE-----"))
    {
        verify_pqc_detached(message, sig_bytes, public_key_or_allowed_signers, expected_namespace)
    } else if std::str::from_utf8(sig_bytes)
        .is_ok_and(|s| s.contains("-----BEGIN SSH SIGNATURE-----"))
    {
        let allowed = public_key_or_allowed_signers
            .and_then(|b| std::str::from_utf8(b).ok());
        verify_sshsig(message, sig_bytes, expected_namespace, allowed)
    } else {
        verify_openpgp_detached(message, sig_bytes, public_key_or_allowed_signers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openpgp_ed25519_detached_and_cleartext_roundtrip_and_tamper_rejection() {
        let seed = [0x42u8; 32];
        let created = 1_700_000_000u32;
        let (pubkey_armored, fp) =
            export_openpgp_ed25519_public_key(&seed, "Alice <alice@sorane.dev>", created).unwrap();
        let parsed_key = parse_openpgp_public_key(pubkey_armored.as_bytes()).unwrap();
        assert_eq!(parsed_key.primary.fingerprint, fp);
        assert_eq!(parsed_key.user_ids, vec!["Alice <alice@sorane.dev>"]);

        let md = b"# Quarterly Security Report\n\n- Zero incidents.\n";
        let (sig_armored, sig_fp) = sign_openpgp_ed25519_detached(md, &seed, created).unwrap();
        assert_eq!(sig_fp, fp);

        // Happy-path detached verification.
        let ok = verify_detached_signature(
            md,
            sig_armored.as_bytes(),
            Some(pubkey_armored.as_bytes()),
            None,
        );
        assert!(ok.verified, "expected verified, got errors: {:?}", ok.errors);
        assert!(ok.crypto_valid);
        assert_eq!(ok.signer_identity.as_deref(), Some("Alice <alice@sorane.dev>"));
        assert_eq!(ok.key_fingerprint.as_deref(), Some(fp.as_str()));

        // Tampered Markdown must fail!
        let tampered = b"# Quarterly Security Report\n\n- Zero incidents!\n";
        let bad = verify_detached_signature(
            tampered,
            sig_armored.as_bytes(),
            Some(pubkey_armored.as_bytes()),
            None,
        );
        assert!(!bad.verified);
        assert!(!bad.crypto_valid);

        // Cleartext-signed Markdown roundtrip (with RFC 4880 dash escaping!).
        let md_text = "# Board Memo\n\n- Item A\n- Item B";
        let (clearsigned, _) = sign_openpgp_ed25519_cleartext(md_text, &seed, created).unwrap();
        assert!(clearsigned.contains("- - Item A"), "leading dashes must be RFC 4880 escaped");
        let cs_ok = verify_detached_signature(
            b"",
            clearsigned.as_bytes(),
            Some(pubkey_armored.as_bytes()),
            None,
        );
        assert!(cs_ok.verified, "clearsigned verify failed: {:?}", cs_ok.errors);
        assert_eq!(cs_ok.format, DetachedSignatureFormat::OpenPgpCleartext);

        // Tampering with clearsigned body must fail!
        let bad_cs = clearsigned.replace("Item B", "Item C");
        let cs_bad = verify_detached_signature(
            b"",
            bad_cs.as_bytes(),
            Some(pubkey_armored.as_bytes()),
            None,
        );
        assert!(!cs_bad.verified);
    }

    #[test]
    fn sshsig_ed25519_roundtrips_and_enforces_allowed_signers_and_namespace() {
        let seed = [0x99u8; 32];
        let (pub_line, fp) = export_ssh_ed25519_public_key(&seed, "bob@sorane.dev").unwrap();
        let allowed_signers = format!("bob@sorane.dev {pub_line}\n");

        let md = b"---\ntitle: Release Notes\n---\n\nAll checks passed.\n";
        let (sig_armored, sig_fp) = sign_sshsig_ed25519(md, &seed, "file").unwrap();
        assert_eq!(sig_fp, fp);

        // Happy path with allowed_signers + namespace.
        let ok = verify_detached_signature(
            md,
            sig_armored.as_bytes(),
            Some(allowed_signers.as_bytes()),
            Some("file"),
        );
        assert!(ok.verified, "SSHSIG verify failed: {:?}", ok.errors);
        assert_eq!(ok.format, DetachedSignatureFormat::SshSig);
        assert_eq!(ok.signer_identity.as_deref(), Some("bob@sorane.dev"));
        assert_eq!(ok.trusted_signer_matched, Some(true));

        // Wrong namespace must fail!
        let wrong_ns = verify_detached_signature(
            md,
            sig_armored.as_bytes(),
            Some(allowed_signers.as_bytes()),
            Some("git"),
        );
        assert!(!wrong_ns.verified);

        // Unlisted signer must fail!
        let other_seed = [0x11u8; 32];
        let (other_pub, _) = export_ssh_ed25519_public_key(&other_seed, "mallory").unwrap();
        let unlisted = verify_detached_signature(
            md,
            sig_armored.as_bytes(),
            Some(format!("mallory {other_pub}\n").as_bytes()),
            Some("file"),
        );
        assert!(!unlisted.verified);
        assert_eq!(unlisted.trusted_signer_matched, Some(false));

        // Tampered file content must fail!
        let tampered = b"---\ntitle: Release Notes\n---\n\nAll checks failed.\n";
        let bad = verify_detached_signature(
            tampered,
            sig_armored.as_bytes(),
            Some(allowed_signers.as_bytes()),
            Some("file"),
        );
        assert!(!bad.verified);
        assert!(!bad.crypto_valid);
    }
}
