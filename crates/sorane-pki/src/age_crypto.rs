// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Standard `age-encryption.org/v1` public-key encryption & decryption
//! (`age1...` X25519 and `ssh-ed25519` recipients, binary and ASCII-armored),
//! using pure-Rust RFC 7748 Curve25519 + `ring` (HKDF-SHA256, HMAC-SHA256,
//! ChaCha20-Poly1305 STREAM).

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use ml_kem::{
    DecapsulationKey, EncapsulationKey, MlKem768,
    kem::{Decapsulate, KeyExport},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sha3::{Digest as _, Sha3_256, Sha3_512};

const AGE_HEADER_PREFIX: &str = "age-encryption.org/v1\n";
const AGE_ARMOR_BEGIN: &str = "-----BEGIN AGE ENCRYPTED FILE-----";
const AGE_ARMOR_END: &str = "-----END AGE ENCRYPTED FILE-----";
const STREAM_CHUNK_SIZE: usize = 64 * 1024;
const STREAM_TAG_SIZE: usize = 16;

// ---------------------------------------------------------------------------
// Field arithmetic modulo p = 2^255 - 19 (radix 2^51, 5 limbs) for RFC 7748
// X25519 and Edwards-to-Montgomery (ssh-ed25519) conversion.
// ---------------------------------------------------------------------------

const MASK51: u64 = (1u64 << 51) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fe([u64; 5]);

impl Fe {
    const ZERO: Self = Self([0, 0, 0, 0, 0]);
    const ONE: Self = Self([1, 0, 0, 0, 0]);

    fn from_bytes(bytes: &[u8; 32]) -> Self {
        let load8 = |off: usize| -> u64 {
            u64::from_le_bytes([
                bytes[off],
                bytes[off + 1],
                bytes[off + 2],
                bytes[off + 3],
                bytes[off + 4],
                bytes[off + 5],
                bytes[off + 6],
                bytes[off + 7],
            ])
        };
        let l0 = load8(0) & MASK51;
        let l1 = (load8(6) >> 3) & MASK51;
        let l2 = (load8(12) >> 6) & MASK51;
        let l3 = (load8(19) >> 1) & MASK51;
        let l4 = (load8(24) >> 12) & MASK51; // clears top bit 255 per RFC 7748
        Self([l0, l1, l2, l3, l4])
    }

    fn to_bytes(self) -> [u8; 32] {
        let mut h = self.0;
        // Full carry propagation
        for _ in 0..2 {
            let c0 = h[0] >> 51;
            h[0] &= MASK51;
            h[1] += c0;
            let c1 = h[1] >> 51;
            h[1] &= MASK51;
            h[2] += c1;
            let c2 = h[2] >> 51;
            h[2] &= MASK51;
            h[3] += c2;
            let c3 = h[3] >> 51;
            h[3] &= MASK51;
            h[4] += c3;
            let c4 = h[4] >> 51;
            h[4] &= MASK51;
            h[0] += c4 * 19;
        }
        // Conditional subtraction of p = 2^255 - 19
        let mut q = (h[0] + 19) >> 51;
        q = (h[1] + q) >> 51;
        q = (h[2] + q) >> 51;
        q = (h[3] + q) >> 51;
        q = (h[4] + q) >> 51;

        h[0] += 19 * q;
        let c0 = h[0] >> 51;
        h[0] &= MASK51;
        h[1] += c0;
        let c1 = h[1] >> 51;
        h[1] &= MASK51;
        h[2] += c1;
        let c2 = h[2] >> 51;
        h[2] &= MASK51;
        h[3] += c2;
        let c3 = h[3] >> 51;
        h[3] &= MASK51;
        h[4] += c3;
        h[4] &= MASK51;

        let mut out = [0u8; 32];
        let w0 = h[0] | (h[1] << 51);
        let w1 = (h[1] >> 13) | (h[2] << 38);
        let w2 = (h[2] >> 26) | (h[3] << 25);
        let w3 = (h[3] >> 39) | (h[4] << 12);
        out[0..8].copy_from_slice(&w0.to_le_bytes());
        out[8..16].copy_from_slice(&w1.to_le_bytes());
        out[16..24].copy_from_slice(&w2.to_le_bytes());
        out[24..32].copy_from_slice(&w3.to_le_bytes());
        out
    }

    fn add(self, rhs: Self) -> Self {
        Self([
            self.0[0] + rhs.0[0],
            self.0[1] + rhs.0[1],
            self.0[2] + rhs.0[2],
            self.0[3] + rhs.0[3],
            self.0[4] + rhs.0[4],
        ])
    }

    fn sub(self, rhs: Self) -> Self {
        // Add 2*p to prevent underflow (limbs may be up to ~2^52 before reduction)
        const P0: u64 = 2 * ((1u64 << 51) - 19);
        const P14: u64 = 2 * ((1u64 << 51) - 1);
        let mut h = [
            (self.0[0] + P0) - rhs.0[0],
            (self.0[1] + P14) - rhs.0[1],
            (self.0[2] + P14) - rhs.0[2],
            (self.0[3] + P14) - rhs.0[3],
            (self.0[4] + P14) - rhs.0[4],
        ];
        let c0 = h[0] >> 51;
        h[0] &= MASK51;
        h[1] += c0;
        let c1 = h[1] >> 51;
        h[1] &= MASK51;
        h[2] += c1;
        let c2 = h[2] >> 51;
        h[2] &= MASK51;
        h[3] += c2;
        let c3 = h[3] >> 51;
        h[3] &= MASK51;
        h[4] += c3;
        let c4 = h[4] >> 51;
        h[4] &= MASK51;
        h[0] += c4 * 19;
        Self(h)
    }

    fn mul(self, rhs: Self) -> Self {
        let a = self.0;
        let b = rhs.0;
        let a0 = a[0] as u128;
        let a1 = a[1] as u128;
        let a2 = a[2] as u128;
        let a3 = a[3] as u128;
        let a4 = a[4] as u128;
        let b0 = b[0] as u128;
        let b1 = b[1] as u128;
        let b2 = b[2] as u128;
        let b3 = b[3] as u128;
        let b4 = b[4] as u128;

        let b1_19 = b1 * 19;
        let b2_19 = b2 * 19;
        let b3_19 = b3 * 19;
        let b4_19 = b4 * 19;

        let mut t0 = a0 * b0 + a1 * b4_19 + a2 * b3_19 + a3 * b2_19 + a4 * b1_19;
        let mut t1 = a0 * b1 + a1 * b0 + a2 * b4_19 + a3 * b3_19 + a4 * b2_19;
        let mut t2 = a0 * b2 + a1 * b1 + a2 * b0 + a3 * b4_19 + a4 * b3_19;
        let mut t3 = a0 * b3 + a1 * b2 + a2 * b1 + a3 * b0 + a4 * b4_19;
        let mut t4 = a0 * b4 + a1 * b3 + a2 * b2 + a3 * b1 + a4 * b0;

        let m = MASK51 as u128;
        t1 += t0 >> 51;
        t0 &= m;
        t2 += t1 >> 51;
        t1 &= m;
        t3 += t2 >> 51;
        t2 &= m;
        t4 += t3 >> 51;
        t3 &= m;
        t0 += (t4 >> 51) * 19;
        t4 &= m;
        t1 += t0 >> 51;
        t0 &= m;

        Self([t0 as u64, t1 as u64, t2 as u64, t3 as u64, t4 as u64])
    }

    fn sq(self) -> Self {
        self.mul(self)
    }

    fn pow2k(self, k: u32) -> Self {
        let mut r = self;
        for _ in 0..k {
            r = r.sq();
        }
        r
    }

    /// Multiplicative inverse modulo p = 2^255 - 19 via Fermat's Little Theorem (a^(p-2)).
    fn invert(self) -> Self {
        let z2 = self.sq();
        let z9 = z2.pow2k(2).mul(self);
        let z11 = z9.mul(z2);
        let z2_5_0 = z11.sq().mul(z9);
        let z2_10_0 = z2_5_0.pow2k(5).mul(z2_5_0);
        let z2_20_0 = z2_10_0.pow2k(10).mul(z2_10_0);
        let z2_40_0 = z2_20_0.pow2k(20).mul(z2_20_0);
        let z2_50_0 = z2_40_0.pow2k(10).mul(z2_10_0);
        let z2_100_0 = z2_50_0.pow2k(50).mul(z2_50_0);
        let z2_200_0 = z2_100_0.pow2k(100).mul(z2_100_0);
        let z2_250_0 = z2_200_0.pow2k(50).mul(z2_50_0);
        z2_250_0.pow2k(5).mul(z11)
    }

    fn cswap(swap: u64, a: &mut Self, b: &mut Self) {
        let mask = 0u64.wrapping_sub(swap & 1);
        for i in 0..5 {
            let x = mask & (a.0[i] ^ b.0[i]);
            a.0[i] ^= x;
            b.0[i] ^= x;
        }
    }
}

/// RFC 7748 X25519 scalar multiplication.
pub(crate) fn x25519(scalar: &[u8; 32], u_coord: &[u8; 32]) -> [u8; 32] {
    let mut k = *scalar;
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;

    let x_1 = Fe::from_bytes(u_coord);
    let mut x_2 = Fe::ONE;
    let mut z_2 = Fe::ZERO;
    let mut x_3 = x_1;
    let mut z_3 = Fe::ONE;
    let mut swap = 0u64;
    let a24 = Fe([121_665, 0, 0, 0, 0]);

    for t in (0..255).rev() {
        let k_t = ((k[t >> 3] >> (t & 7)) & 1) as u64;
        swap ^= k_t;
        Fe::cswap(swap, &mut x_2, &mut x_3);
        Fe::cswap(swap, &mut z_2, &mut z_3);
        swap = k_t;

        let a = x_2.add(z_2);
        let aa = a.sq();
        let b = x_2.sub(z_2);
        let bb = b.sq();
        let e = aa.sub(bb);
        let c = x_3.add(z_3);
        let d = x_3.sub(z_3);
        let da = d.mul(a);
        let cb = c.mul(b);
        x_3 = da.add(cb).sq();
        z_3 = x_1.mul(da.sub(cb).sq());
        x_2 = aa.mul(bb);
        z_2 = e.mul(aa.add(a24.mul(e)));
    }
    Fe::cswap(swap, &mut x_2, &mut x_3);
    Fe::cswap(swap, &mut z_2, &mut z_3);

    x_2.mul(z_2.invert()).to_bytes()
}

fn x25519_basepoint(scalar: &[u8; 32]) -> [u8; 32] {
    let mut base = [0u8; 32];
    base[0] = 9;
    x25519(scalar, &base)
}

/// Convert an Ed25519 compressed public key (y-coordinate + sign bit) to the
/// Curve25519 Montgomery u-coordinate: `u = (1 + y) / (1 - y) mod (2^255 - 19)`.
fn ed25519_pub_to_x25519(ed_pub: &[u8; 32]) -> Result<[u8; 32], String> {
    let y = Fe::from_bytes(ed_pub); // clears sign bit 255
    let one_minus_y = Fe::ONE.sub(y);
    if one_minus_y.to_bytes() == [0u8; 32] {
        return Err("degenerate Ed25519 identity point cannot be converted to X25519".to_string());
    }
    let u = Fe::ONE.add(y).mul(one_minus_y.invert()).to_bytes();
    if u == [0u8; 32] {
        return Err("low-order Ed25519 public key rejected".to_string());
    }
    Ok(u)
}

/// Convert an Ed25519 32-byte seed into the corresponding X25519 scalar (`SHA-512(seed)[0..32]`).
fn ed25519_seed_to_x25519_scalar(seed32: &[u8; 32]) -> [u8; 32] {
    use sha2::Sha512;
    let h = Sha512::digest(seed32);
    let mut scalar = [0u8; 32];
    scalar.copy_from_slice(&h[0..32]);
    scalar
}

// ---------------------------------------------------------------------------
// BIP-173 Bech32 codec for `age1...` and `AGE-SECRET-KEY-1...`
// ---------------------------------------------------------------------------

const BECH32_CHARSET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";

fn bech32_polymod(values: &[u8]) -> u32 {
    const GEN: [u32; 5] = [
        0x3b6a_57b2,
        0x2650_8e6d,
        0x1ea1_19fa,
        0x3d42_33dd,
        0x2a14_62b3,
    ];
    let mut chk = 1u32;
    for &v in values {
        let top = chk >> 25;
        chk = ((chk & 0x01ff_ffff) << 5) ^ (v as u32);
        for (i, &g) in GEN.iter().enumerate() {
            if ((top >> i) & 1) != 0 {
                chk ^= g;
            }
        }
    }
    chk
}

fn bech32_hrp_expand(hrp: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(hrp.len() * 2 + 1);
    for b in hrp.bytes() {
        out.push(b >> 5);
    }
    out.push(0);
    for b in hrp.bytes() {
        out.push(b & 31);
    }
    out
}

fn convert_bits(data: &[u8], from_bits: u32, to_bits: u32, pad: bool) -> Result<Vec<u8>, String> {
    let mut acc = 0u32;
    let mut bits = 0u32;
    let mut ret = Vec::new();
    let maxv = (1u32 << to_bits) - 1;
    for &value in data {
        let v = value as u32;
        if (v >> from_bits) != 0 {
            return Err("invalid Bech32 bit group".to_string());
        }
        acc = (acc << from_bits) | v;
        bits += from_bits;
        while bits >= to_bits {
            bits -= to_bits;
            ret.push(((acc >> bits) & maxv) as u8);
        }
    }
    if pad {
        if bits > 0 {
            ret.push(((acc << (to_bits - bits)) & maxv) as u8);
        }
    } else if bits >= from_bits || ((acc << (to_bits - bits)) & maxv) != 0 {
        return Err("non-zero Bech32 padding bits".to_string());
    }
    Ok(ret)
}

fn bech32_encode(hrp: &str, data_8bit: &[u8], uppercase: bool) -> String {
    let data5 = convert_bits(data_8bit, 8, 5, true).expect("valid 8->5 bit conversion");
    let mut combined = bech32_hrp_expand(hrp);
    combined.extend_from_slice(&data5);
    combined.extend_from_slice(&[0u8; 6]);
    let polymod = bech32_polymod(&combined) ^ 1;
    let mut out = String::with_capacity(hrp.len() + 1 + data5.len() + 6);
    out.push_str(hrp);
    out.push('1');
    for v in data5 {
        out.push(BECH32_CHARSET[v as usize] as char);
    }
    for i in 0..6 {
        let idx = ((polymod >> (5 * (5 - i))) & 31) as usize;
        out.push(BECH32_CHARSET[idx] as char);
    }
    if uppercase {
        out.to_ascii_uppercase()
    } else {
        out
    }
}

fn bech32_decode(encoded: &str) -> Result<(String, Vec<u8>), String> {
    let trimmed = encoded.trim();
    let has_lower = trimmed.bytes().any(|b| b.is_ascii_lowercase());
    let has_upper = trimmed.bytes().any(|b| b.is_ascii_uppercase());
    if has_lower && has_upper {
        return Err("Bech32 string mixes upper and lower case".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    let sep = lower
        .rfind('1')
        .ok_or_else(|| "missing Bech32 separator '1'".to_string())?;
    if sep == 0 || sep + 7 > lower.len() {
        return Err("invalid Bech32 separator position".to_string());
    }
    let hrp = &lower[..sep];
    let data_part = &lower[sep + 1..];
    let mut values = Vec::with_capacity(data_part.len());
    for b in data_part.bytes() {
        let idx = BECH32_CHARSET
            .iter()
            .position(|&c| c == b)
            .ok_or_else(|| format!("invalid Bech32 character '{}'", b as char))?;
        values.push(idx as u8);
    }
    let mut check = bech32_hrp_expand(hrp);
    check.extend_from_slice(&values);
    if bech32_polymod(&check) != 1 {
        return Err("Bech32 checksum mismatch".to_string());
    }
    let payload5 = &values[..values.len() - 6];
    let bytes = convert_bits(payload5, 5, 8, false)?;
    Ok((hrp.to_string(), bytes))
}

// ---------------------------------------------------------------------------
// Public API types
// ---------------------------------------------------------------------------

/// Generated `age` X25519 identity pair (`AGE-SECRET-KEY-1...` + `age1...`).
/// Redacts `secret_key` in [`fmt::Debug`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgeIdentity {
    pub secret_key: String,
    pub public_key: String,
}

impl fmt::Debug for AgeIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgeIdentity")
            .field("secret_key", &"<REDACTED>")
            .field("public_key", &self.public_key)
            .finish()
    }
}

/// Derive ML-KEM-768 decapsulation key and X25519 secret scalar from a 32-byte `AGE-SECRET-KEY-PQ-1` seed.
fn expand_age_pq_seed(seed32: &[u8; 32]) -> (DecapsulationKey<MlKem768>, [u8; 32]) {
    let mut h_kem = Sha3_512::new();
    sha3::Digest::update(&mut h_kem, b"sorane-age-mlkem768-seed-v1");
    sha3::Digest::update(&mut h_kem, seed32);
    let mlkem_seed: [u8; 64] = h_kem.finalize().into();

    let mut h_x = Sha3_256::new();
    sha3::Digest::update(&mut h_x, b"sorane-age-x25519-sk-v1");
    sha3::Digest::update(&mut h_x, seed32);
    let x_sk: [u8; 32] = h_x.finalize().into();

    let dk = DecapsulationKey::<MlKem768>::from_seed(mlkem_seed.into());
    (dk, x_sk)
}

/// X-Wing hybrid shared-secret combiner: `SHA3-256(mlkem_ss || x25519_ss || ephem_pub || their_pub || "\\./\\^\\")`.
fn combine_mlkem768_x25519(
    mlkem_ss: &[u8; 32],
    x25519_ss: &[u8; 32],
    ephem_pub: &[u8; 32],
    their_pub: &[u8; 32],
) -> [u8; 32] {
    let mut hasher = Sha3_256::new();
    sha3::Digest::update(&mut hasher, mlkem_ss);
    sha3::Digest::update(&mut hasher, x25519_ss);
    sha3::Digest::update(&mut hasher, ephem_pub);
    sha3::Digest::update(&mut hasher, their_pub);
    sha3::Digest::update(&mut hasher, b"\\./\\^\\");
    hasher.finalize().into()
}

/// Generate a fresh `age` X25519 identity pair from caller-supplied CSPRNG bytes.
pub fn generate_age_identity(random: &mut dyn FnMut(&mut [u8])) -> AgeIdentity {
    let mut sk = [0u8; 32];
    random(&mut sk);
    let pk = x25519_basepoint(&sk);
    AgeIdentity {
        secret_key: bech32_encode("age-secret-key-", &sk, true),
        public_key: bech32_encode("age", &pk, false),
    }
}

/// Generate a fresh post-quantum hybrid `age` (`mlkem768x25519`: `AGE-SECRET-KEY-PQ-1...` + `age1pq1...`)
/// identity pair from caller-supplied CSPRNG bytes.
pub fn generate_age_pq_identity(random: &mut dyn FnMut(&mut [u8])) -> AgeIdentity {
    let mut seed = [0u8; 32];
    random(&mut seed);
    let (dk, x_sk) = expand_age_pq_seed(&seed);
    let ek_bytes = dk.encapsulation_key().to_bytes();
    let x_pk = x25519_basepoint(&x_sk);
    let mut combined_pk = Vec::with_capacity(1184 + 32);
    combined_pk.extend_from_slice(ek_bytes.as_slice());
    combined_pk.extend_from_slice(&x_pk);
    AgeIdentity {
        secret_key: bech32_encode("age-secret-key-pq-", &seed, true),
        public_key: bech32_encode("age1pq", &combined_pk, false),
    }
}

/// Parsed recipient stanza summary from an `age-encryption.org/v1` header.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgeRecipientStanzaInfo {
    pub kind: String,
    pub args: Vec<String>,
}

/// Metadata parsed from an `age` encrypted file without decrypting it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgeHeaderSummary {
    pub version: String,
    pub armored: bool,
    pub recipient_count: usize,
    pub recipients: Vec<AgeRecipientStanzaInfo>,
    pub payload_bytes: usize,
}

/// Parsed `age` recipient ready for encryption.
#[derive(Clone, Debug)]
pub enum AgeRecipient {
    X25519([u8; 32]),
    SshEd25519 {
        ssh_blob: Vec<u8>,
        x25519_pub: [u8; 32],
    },
    /// Post-quantum hybrid `mlkem768x25519` recipient (`age1pq1...`).
    MlKem768X25519 {
        ek_bytes: Box<[u8; 1184]>,
        x25519_pub: [u8; 32],
    },
}

fn read_ssh_str<'a>(buf: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
    if *pos + 4 > buf.len() {
        return Err("truncated SSH public key blob".to_string());
    }
    let len = u32::from_be_bytes([buf[*pos], buf[*pos + 1], buf[*pos + 2], buf[*pos + 3]]) as usize;
    *pos += 4;
    if *pos + len > buf.len() {
        return Err("truncated SSH public key field".to_string());
    }
    let out = &buf[*pos..*pos + len];
    *pos += len;
    Ok(out)
}

/// Parse an `age1pq1...`, `age1...`, or `ssh-ed25519 AAAA...` recipient string.
pub fn parse_age_recipient(recipient: &str) -> Result<AgeRecipient, String> {
    let trimmed = recipient.trim();
    if trimmed.starts_with("age1pq1") || trimmed.starts_with("AGE1PQ1") {
        let (hrp, bytes) = bech32_decode(trimmed)?;
        if hrp != "age1pq" || bytes.len() != 1184 + 32 {
            return Err("invalid age1pq mlkem768x25519 recipient key".to_string());
        }
        let mut ek_arr = [0u8; 1184];
        ek_arr.copy_from_slice(&bytes[0..1184]);
        EncapsulationKey::<MlKem768>::new(&ek_arr.into())
            .map_err(|_| "invalid ML-KEM-768 encapsulation key in age1pq recipient".to_string())?;
        let mut x_pk = [0u8; 32];
        x_pk.copy_from_slice(&bytes[1184..1216]);
        if x_pk == [0u8; 32] {
            return Err("all-zero X25519 public key rejected in age1pq recipient".to_string());
        }
        return Ok(AgeRecipient::MlKem768X25519 {
            ek_bytes: Box::new(ek_arr),
            x25519_pub: x_pk,
        });
    }
    if trimmed.starts_with("age1") || trimmed.starts_with("AGE1") {
        let (hrp, bytes) = bech32_decode(trimmed)?;
        if hrp != "age" || bytes.len() != 32 {
            return Err("invalid age1 X25519 recipient key".to_string());
        }
        let mut pk = [0u8; 32];
        pk.copy_from_slice(&bytes);
        if pk == [0u8; 32] {
            return Err("all-zero X25519 public key rejected".to_string());
        }
        return Ok(AgeRecipient::X25519(pk));
    }
    if trimmed.starts_with("ssh-ed25519 ") {
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() < 2 {
            return Err("invalid ssh-ed25519 public key line".to_string());
        }
        let blob = STANDARD
            .decode(parts[1].as_bytes())
            .map_err(|e| format!("invalid ssh-ed25519 base64: {e}"))?;
        let mut pos = 0usize;
        let ktype = read_ssh_str(&blob, &mut pos)?;
        if ktype != b"ssh-ed25519" {
            return Err("SSH public key blob is not ssh-ed25519".to_string());
        }
        let pk_slice = read_ssh_str(&blob, &mut pos)?;
        if pk_slice.len() != 32 {
            return Err("invalid Ed25519 public key length in SSH blob".to_string());
        }
        let mut ed_pub = [0u8; 32];
        ed_pub.copy_from_slice(pk_slice);
        let x25519_pub = ed25519_pub_to_x25519(&ed_pub)?;
        return Ok(AgeRecipient::SshEd25519 {
            ssh_blob: blob,
            x25519_pub,
        });
    }
    Err(format!(
        "unsupported age recipient {trimmed:?}; expected age1pq1..., age1..., or ssh-ed25519 ..."
    ))
}

/// Check whether `bytes` look like a binary or ASCII-armored `age-encryption.org/v1` file.
pub fn is_age_encrypted(bytes: &[u8]) -> bool {
    if bytes.starts_with(AGE_HEADER_PREFIX.as_bytes()) {
        return true;
    }
    let head = &bytes[..bytes.len().min(256)];
    std::str::from_utf8(head).is_ok_and(|s| s.trim_start().starts_with(AGE_ARMOR_BEGIN))
}

fn decode_age_armor(bytes: &[u8]) -> Result<(Vec<u8>, bool), String> {
    if bytes.starts_with(AGE_HEADER_PREFIX.as_bytes()) {
        return Ok((bytes.to_vec(), false));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "not a valid age file".to_string())?
        .trim_matches(|c: char| matches!(c, ' ' | '\t' | '\r' | '\n'));
    // Normalize CRLF -> LF only if there are no bare CRs
    if text.as_bytes().windows(2).any(|w| w[0] == b'\r' && w[1] != b'\n')
        || text.ends_with('\r')
    {
        return Err("bare CR in age armor".to_string());
    }
    let normalized;
    let src = if text.contains("\r\n") {
        normalized = text.replace("\r\n", "\n");
        normalized.as_str()
    } else {
        text
    };
    let rest = src
        .strip_prefix(AGE_ARMOR_BEGIN)
        .and_then(|s| s.strip_prefix('\n'))
        .ok_or_else(|| "missing BEGIN AGE ENCRYPTED FILE armor header".to_string())?;
    let mut lines: Vec<&str> = rest.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let Some(end_idx) = lines.iter().position(|&l| l == AGE_ARMOR_END) else {
        return Err("missing END AGE ENCRYPTED FILE armor footer".to_string());
    };
    if end_idx + 1 != lines.len() {
        return Err("trailing data after END AGE ENCRYPTED FILE".to_string());
    }
    let body_lines = &lines[..end_idx];
    if body_lines.is_empty() {
        return Err("empty age armor body".to_string());
    }
    let mut b64 = String::new();
    for (idx, &line) in body_lines.iter().enumerate() {
        let is_last = idx + 1 == body_lines.len();
        if line.is_empty() || line.len() > 64 || (!is_last && line.len() != 64) {
            return Err("invalid age armor line length".to_string());
        }
        if !line
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
        {
            return Err("invalid character in age armor".to_string());
        }
        if !is_last && line.contains('=') {
            return Err("padding before last age armor line".to_string());
        }
        b64.push_str(line);
    }
    let decoded = STANDARD
        .decode(b64.as_bytes())
        .map_err(|e| format!("invalid age armor base64: {e}"))?;
    Ok((decoded, true))
}

fn encode_age_armor(binary: &[u8]) -> Vec<u8> {
    let b64 = STANDARD.encode(binary);
    let mut out = String::with_capacity(b64.len() + 96);
    out.push_str(AGE_ARMOR_BEGIN);
    out.push('\n');
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        out.push('\n');
    }
    out.push_str(AGE_ARMOR_END);
    out.push('\n');
    out.into_bytes()
}

struct ParsedStanza {
    kind: String,
    args: Vec<String>,
    body: Vec<u8>,
}

struct ParsedAgeFile {
    armored: bool,
    header_without_mac: Vec<u8>,
    mac: Vec<u8>,
    stanzas: Vec<ParsedStanza>,
    payload: Vec<u8>,
}

fn parse_age_file(input: &[u8]) -> Result<ParsedAgeFile, String> {
    let (raw, armored) = decode_age_armor(input)?;
    if !raw.starts_with(AGE_HEADER_PREFIX.as_bytes()) {
        return Err("missing age-encryption.org/v1 header".to_string());
    }
    let mut pos = AGE_HEADER_PREFIX.len();
    let mut stanzas = Vec::new();
    let mac;
    let header_without_mac;

    let read_line = |buf: &[u8], p: &mut usize| -> Result<String, String> {
        let start = *p;
        let rel = buf[start..]
            .iter()
            .position(|&b| b == b'\n')
            .ok_or_else(|| "truncated age header line".to_string())?;
        let line = std::str::from_utf8(&buf[start..start + rel])
            .map_err(|_| "non-UTF-8 byte in age header".to_string())?
            .to_string();
        *p = start + rel + 1;
        Ok(line)
    };

    let valid_stanza_arg = |s: &str| !s.is_empty() && s.bytes().all(|b| (0x21..=0x7E).contains(&b));

    loop {
        let line_start = pos;
        let line = read_line(&raw, &mut pos)?;
        if let Some(mac_b64) = line.strip_prefix("--- ") {
            // Header MAC covers everything up through `---` (line_start + 3).
            header_without_mac = raw[..line_start + 3].to_vec();
            mac = STANDARD_NO_PAD
                .decode(mac_b64.as_bytes())
                .map_err(|e| format!("invalid age header MAC base64: {e}"))?;
            break;
        }
        let Some(rest) = line.strip_prefix("-> ") else {
            return Err(format!("unexpected age header line {line:?}"));
        };
        let mut parts = rest.split(' ');
        let kind = parts
            .next()
            .filter(|s| valid_stanza_arg(s))
            .ok_or_else(|| "invalid age stanza type".to_string())?
            .to_string();
        let mut args = Vec::new();
        for arg in parts {
            if !valid_stanza_arg(arg) {
                return Err("invalid age stanza argument".to_string());
            }
            args.push(arg.to_string());
        }
        let mut body_b64 = String::new();
        loop {
            let bline = read_line(&raw, &mut pos)?;
            if bline.len() > 64 {
                return Err("age stanza body line exceeds 64 chars".to_string());
            }
            body_b64.push_str(&bline);
            if bline.len() < 64 {
                break;
            }
        }
        let body = STANDARD_NO_PAD
            .decode(body_b64.as_bytes())
            .map_err(|e| format!("invalid age stanza body base64: {e}"))?;
        stanzas.push(ParsedStanza { kind, args, body });
        if stanzas.len() > 256 {
            return Err("too many age recipient stanzas".to_string());
        }
    }

    let payload = raw[pos..].to_vec();
    Ok(ParsedAgeFile {
        armored,
        header_without_mac,
        mac,
        stanzas,
        payload,
    })
}

/// Inspect an `age` file header without decrypting it.
pub fn inspect_age_header(input: &[u8]) -> Result<AgeHeaderSummary, String> {
    let parsed = parse_age_file(input)?;
    let recipients = parsed
        .stanzas
        .iter()
        .map(|s| AgeRecipientStanzaInfo {
            kind: s.kind.clone(),
            args: s.args.clone(),
        })
        .collect::<Vec<_>>();
    Ok(AgeHeaderSummary {
        version: "age-encryption.org/v1".to_string(),
        armored: parsed.armored,
        recipient_count: recipients.len(),
        recipients,
        payload_bytes: parsed.payload.len(),
    })
}

fn hkdf_sha256_32(ikm: &[u8], salt: &[u8], info: &[u8]) -> [u8; 32] {
    let hk = hkdf::Hkdf::<Sha256>::new(Some(salt), ikm);
    let mut out = [0u8; 32];
    hk.expand(info, &mut out).expect("HKDF expand 32");
    out
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    use hmac::{Hmac, Mac};
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC key");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

fn hmac_sha256_verify(key: &[u8], data: &[u8], expected: &[u8]) -> bool {
    use hmac::{Hmac, Mac};
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC key");
    mac.update(data);
    mac.verify_slice(expected).is_ok()
}

// ---------------------------------------------------------------------------
// RFC 8439 ChaCha20-Poly1305 AEAD (constant-time pure Rust)
// ---------------------------------------------------------------------------

#[inline]
fn chacha20_quarter_round(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(7);
}

fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let init = [
        0x6170_7865,
        0x3320_646e,
        0x7962_2d32,
        0x6b20_6574,
        u32::from_le_bytes(key[0..4].try_into().unwrap()),
        u32::from_le_bytes(key[4..8].try_into().unwrap()),
        u32::from_le_bytes(key[8..12].try_into().unwrap()),
        u32::from_le_bytes(key[12..16].try_into().unwrap()),
        u32::from_le_bytes(key[16..20].try_into().unwrap()),
        u32::from_le_bytes(key[20..24].try_into().unwrap()),
        u32::from_le_bytes(key[24..28].try_into().unwrap()),
        u32::from_le_bytes(key[28..32].try_into().unwrap()),
        counter,
        u32::from_le_bytes(nonce[0..4].try_into().unwrap()),
        u32::from_le_bytes(nonce[4..8].try_into().unwrap()),
        u32::from_le_bytes(nonce[8..12].try_into().unwrap()),
    ];
    let mut x = init;
    for _ in 0..10 {
        chacha20_quarter_round(&mut x, 0, 4, 8, 12);
        chacha20_quarter_round(&mut x, 1, 5, 9, 13);
        chacha20_quarter_round(&mut x, 2, 6, 10, 14);
        chacha20_quarter_round(&mut x, 3, 7, 11, 15);
        chacha20_quarter_round(&mut x, 0, 5, 10, 15);
        chacha20_quarter_round(&mut x, 1, 6, 11, 12);
        chacha20_quarter_round(&mut x, 2, 7, 8, 13);
        chacha20_quarter_round(&mut x, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        let w = x[i].wrapping_add(init[i]).to_le_bytes();
        out[i * 4..i * 4 + 4].copy_from_slice(&w);
    }
    out
}

fn chacha20_xor(key: &[u8; 32], mut counter: u32, nonce: &[u8; 12], data: &mut [u8]) {
    for chunk in data.chunks_mut(64) {
        let block = chacha20_block(key, counter, nonce);
        for (dst, &k) in chunk.iter_mut().zip(block.iter()) {
            *dst ^= k;
        }
        counter = counter.wrapping_add(1);
    }
}

fn poly1305_mac(otk: &[u8; 32], msg: &[u8]) -> [u8; 16] {
    let t0 = u32::from_le_bytes(otk[0..4].try_into().unwrap());
    let t1 = u32::from_le_bytes(otk[4..8].try_into().unwrap());
    let t2 = u32::from_le_bytes(otk[8..12].try_into().unwrap());
    let t3 = u32::from_le_bytes(otk[12..16].try_into().unwrap());

    let r0 = (t0 & 0x03ff_ffff) as u64;
    let r1 = (((t0 >> 26) | (t1 << 6)) & 0x03ff_ff03) as u64;
    let r2 = (((t1 >> 20) | (t2 << 12)) & 0x03ff_c0ff) as u64;
    let r3 = (((t2 >> 14) | (t3 << 18)) & 0x03f0_3fff) as u64;
    let r4 = ((t3 >> 8) & 0x000f_ffff) as u64;

    let s1 = r1 * 5;
    let s2 = r2 * 5;
    let s3 = r3 * 5;
    let s4 = r4 * 5;

    let (mut h0, mut h1, mut h2, mut h3, mut h4) = (0u64, 0u64, 0u64, 0u64, 0u64);

    for chunk in msg.chunks(16) {
        let mut block = [0u8; 16];
        let hibit: u64 = if chunk.len() == 16 {
            block.copy_from_slice(chunk);
            1 << 24
        } else {
            block[..chunk.len()].copy_from_slice(chunk);
            block[chunk.len()] = 1;
            0
        };
        h0 += (u32::from_le_bytes(block[0..4].try_into().unwrap()) & 0x03ff_ffff) as u64;
        h1 += ((u32::from_le_bytes(block[3..7].try_into().unwrap()) >> 2) & 0x03ff_ffff) as u64;
        h2 += ((u32::from_le_bytes(block[6..10].try_into().unwrap()) >> 4) & 0x03ff_ffff) as u64;
        h3 += ((u32::from_le_bytes(block[9..13].try_into().unwrap()) >> 6) & 0x03ff_ffff) as u64;
        h4 += ((u32::from_le_bytes(block[12..16].try_into().unwrap()) >> 8) as u64) | hibit;

        let d0 = h0 * r0 + h1 * s4 + h2 * s3 + h3 * s2 + h4 * s1;
        let d1 = h0 * r1 + h1 * r0 + h2 * s4 + h3 * s3 + h4 * s2;
        let d2 = h0 * r2 + h1 * r1 + h2 * r0 + h3 * s4 + h4 * s3;
        let d3 = h0 * r3 + h1 * r2 + h2 * r1 + h3 * r0 + h4 * s4;
        let d4 = h0 * r4 + h1 * r3 + h2 * r2 + h3 * r1 + h4 * r0;

        let mut c = d0 >> 26;
        h0 = d0 & 0x03ff_ffff;
        let d1 = d1 + c;
        c = d1 >> 26;
        h1 = d1 & 0x03ff_ffff;
        let d2 = d2 + c;
        c = d2 >> 26;
        h2 = d2 & 0x03ff_ffff;
        let d3 = d3 + c;
        c = d3 >> 26;
        h3 = d3 & 0x03ff_ffff;
        let d4 = d4 + c;
        c = d4 >> 26;
        h4 = d4 & 0x03ff_ffff;
        h0 += c * 5;
        c = h0 >> 26;
        h0 &= 0x03ff_ffff;
        h1 += c;
    }

    let mut c = h1 >> 26;
    h1 &= 0x03ff_ffff;
    h2 += c;
    c = h2 >> 26;
    h2 &= 0x03ff_ffff;
    h3 += c;
    c = h3 >> 26;
    h3 &= 0x03ff_ffff;
    h4 += c;
    c = h4 >> 26;
    h4 &= 0x03ff_ffff;
    h0 += c * 5;
    c = h0 >> 26;
    h0 &= 0x03ff_ffff;
    h1 += c;

    let mut g0 = h0 + 5;
    c = g0 >> 26;
    g0 &= 0x03ff_ffff;
    let mut g1 = h1 + c;
    c = g1 >> 26;
    g1 &= 0x03ff_ffff;
    let mut g2 = h2 + c;
    c = g2 >> 26;
    g2 &= 0x03ff_ffff;
    let mut g3 = h3 + c;
    c = g3 >> 26;
    g3 &= 0x03ff_ffff;
    let g4 = h4.wrapping_add(c).wrapping_sub(1 << 26);

    let mask = ((g4 >> 63) as u64).wrapping_sub(1);
    h0 = (h0 & !mask) | (g0 & mask);
    h1 = (h1 & !mask) | (g1 & mask);
    h2 = (h2 & !mask) | (g2 & mask);
    h3 = (h3 & !mask) | (g3 & mask);
    h4 = (h4 & !mask) | (g4 & mask);

    let f0 = (h0 | (h1 << 26)) & 0xffff_ffff;
    let f1 = ((h1 >> 6) | (h2 << 20)) & 0xffff_ffff;
    let f2 = ((h2 >> 12) | (h3 << 14)) & 0xffff_ffff;
    let f3 = ((h3 >> 18) | (h4 << 8)) & 0xffff_ffff;

    let mut f = f0 + u32::from_le_bytes(otk[16..20].try_into().unwrap()) as u64;
    let o0 = (f as u32).to_le_bytes();
    f = f1 + u32::from_le_bytes(otk[20..24].try_into().unwrap()) as u64 + (f >> 32);
    let o1 = (f as u32).to_le_bytes();
    f = f2 + u32::from_le_bytes(otk[24..28].try_into().unwrap()) as u64 + (f >> 32);
    let o2 = (f as u32).to_le_bytes();
    f = f3 + u32::from_le_bytes(otk[28..32].try_into().unwrap()) as u64 + (f >> 32);
    let o3 = (f as u32).to_le_bytes();

    let mut tag = [0u8; 16];
    tag[0..4].copy_from_slice(&o0);
    tag[4..8].copy_from_slice(&o1);
    tag[8..12].copy_from_slice(&o2);
    tag[12..16].copy_from_slice(&o3);
    tag
}

fn poly1305_aead_tag(key: &[u8; 32], nonce12: &[u8; 12], aad: &[u8], ciphertext: &[u8]) -> [u8; 16] {
    let block0 = chacha20_block(key, 0, nonce12);
    let mut otk = [0u8; 32];
    otk.copy_from_slice(&block0[0..32]);

    let aad_pad = (16 - (aad.len() % 16)) % 16;
    let ct_pad = (16 - (ciphertext.len() % 16)) % 16;
    let mut mac_data = Vec::with_capacity(aad.len() + aad_pad + ciphertext.len() + ct_pad + 16);
    mac_data.extend_from_slice(aad);
    mac_data.resize(mac_data.len() + aad_pad, 0);
    mac_data.extend_from_slice(ciphertext);
    mac_data.resize(mac_data.len() + ct_pad, 0);
    mac_data.extend_from_slice(&(aad.len() as u64).to_le_bytes());
    mac_data.extend_from_slice(&(ciphertext.len() as u64).to_le_bytes());
    poly1305_mac(&otk, &mac_data)
}

fn chacha20poly1305_seal_aad(
    key: &[u8; 32],
    nonce12: [u8; 12],
    aad: &[u8],
    plaintext: &[u8],
) -> Vec<u8> {
    let mut ct = plaintext.to_vec();
    chacha20_xor(key, 1, &nonce12, &mut ct);
    let tag = poly1305_aead_tag(key, &nonce12, aad, &ct);
    ct.extend_from_slice(&tag);
    ct
}

fn chacha20poly1305_open_aad(
    key: &[u8; 32],
    nonce12: [u8; 12],
    aad: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, String> {
    use subtle::ConstantTimeEq as _;
    if ciphertext.len() < 16 {
        return Err("ChaCha20-Poly1305 ciphertext too short".to_string());
    }
    let (ct, tag) = ciphertext.split_at(ciphertext.len() - 16);
    let expected = poly1305_aead_tag(key, &nonce12, aad, ct);
    if !bool::from(expected.ct_eq(tag)) {
        return Err("ChaCha20-Poly1305 decryption failed (wrong key or tampered ciphertext)".to_string());
    }
    let mut plain = ct.to_vec();
    chacha20_xor(key, 1, &nonce12, &mut plain);
    Ok(plain)
}

fn chacha20poly1305_seal(key: &[u8; 32], nonce12: [u8; 12], plaintext: &[u8]) -> Result<Vec<u8>, String> {
    Ok(chacha20poly1305_seal_aad(key, nonce12, b"", plaintext))
}

fn chacha20poly1305_open(key: &[u8; 32], nonce12: [u8; 12], ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    chacha20poly1305_open_aad(key, nonce12, b"", ciphertext)
}

#[doc(hidden)]
pub fn wycheproof_x25519(scalar: &[u8; 32], u_coord: &[u8; 32]) -> [u8; 32] {
    x25519(scalar, u_coord)
}

#[doc(hidden)]
pub fn wycheproof_chacha20poly1305_open_aad(
    key: &[u8; 32],
    nonce12: [u8; 12],
    aad: &[u8],
    ciphertext_and_tag: &[u8],
) -> Result<Vec<u8>, String> {
    chacha20poly1305_open_aad(key, nonce12, aad, ciphertext_and_tag)
}

fn stream_nonce(counter: u64, is_final: bool) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[3..11].copy_from_slice(&counter.to_be_bytes());
    n[11] = if is_final { 1 } else { 0 };
    n
}

fn push_wrapped_b64(out: &mut Vec<u8>, data: &[u8]) {
    let b64 = STANDARD_NO_PAD.encode(data);
    for chunk in b64.as_bytes().chunks(64) {
        out.extend_from_slice(chunk);
        out.push(b'\n');
    }
    if b64.len() % 64 == 0 {
        out.push(b'\n');
    }
}

/// Encrypt `plaintext` using `age-encryption.org/v1` for one or more recipients
/// (`age1...` and/or `ssh-ed25519 ...`).
pub fn encrypt_age(
    plaintext: &[u8],
    recipients: &[AgeRecipient],
    armored: bool,
    random: &mut dyn FnMut(&mut [u8]),
) -> Result<Vec<u8>, String> {
    if recipients.is_empty() {
        return Err("at least one age recipient is required".to_string());
    }
    let mut file_key = [0u8; 16];
    random(&mut file_key);

    let mut header = AGE_HEADER_PREFIX.as_bytes().to_vec();
    for recipient in recipients {
        let mut ephem_sk = [0u8; 32];
        random(&mut ephem_sk);
        let ephem_pub = x25519_basepoint(&ephem_sk);

        match recipient {
            AgeRecipient::X25519(their_pub) => {
                let shared = x25519(&ephem_sk, their_pub);
                if shared == [0u8; 32] {
                    return Err("degenerate X25519 shared secret".to_string());
                }
                let mut salt = [0u8; 64];
                salt[0..32].copy_from_slice(&ephem_pub);
                salt[32..64].copy_from_slice(their_pub);
                let wrap_key = hkdf_sha256_32(&shared, &salt, b"age-encryption.org/v1/X25519");
                let wrapped = chacha20poly1305_seal(&wrap_key, [0u8; 12], &file_key)?;
                header.extend_from_slice(
                    format!("-> X25519 {}\n", STANDARD_NO_PAD.encode(ephem_pub)).as_bytes(),
                );
                push_wrapped_b64(&mut header, &wrapped);
            }
            AgeRecipient::SshEd25519 {
                ssh_blob,
                x25519_pub,
            } => {
                let blob_hash = Sha256::digest(ssh_blob);
                let tag = &blob_hash[0..4];
                let tweak = hkdf_sha256_32(b"", &blob_hash, b"age-encryption.org/v1/ssh-ed25519");
                let raw_shared = x25519(&ephem_sk, x25519_pub);
                let shared = x25519(&tweak, &raw_shared);
                if shared == [0u8; 32] {
                    return Err("degenerate ssh-ed25519 shared secret".to_string());
                }
                let mut salt = [0u8; 64];
                salt[0..32].copy_from_slice(&ephem_pub);
                salt[32..64].copy_from_slice(x25519_pub);
                let wrap_key =
                    hkdf_sha256_32(&shared, &salt, b"age-encryption.org/v1/ssh-ed25519");
                let wrapped = chacha20poly1305_seal(&wrap_key, [0u8; 12], &file_key)?;
                header.extend_from_slice(
                    format!(
                        "-> ssh-ed25519 {} {}\n",
                        STANDARD_NO_PAD.encode(tag),
                        STANDARD_NO_PAD.encode(ephem_pub)
                    )
                    .as_bytes(),
                );
                push_wrapped_b64(&mut header, &wrapped);
            }
            AgeRecipient::MlKem768X25519 {
                ek_bytes,
                x25519_pub,
            } => {
                let ek = EncapsulationKey::<MlKem768>::new(&(**ek_bytes).into())
                    .map_err(|_| "invalid ML-KEM-768 encapsulation key".to_string())?;
                let mut m = [0u8; 32];
                random(&mut m);
                let (mlkem_ct, mlkem_ss) = ek.encapsulate_deterministic(&m.into());
                let x_ss = x25519(&ephem_sk, x25519_pub);
                if x_ss == [0u8; 32] {
                    return Err("degenerate X25519 shared secret in mlkem768x25519".to_string());
                }
                let mlkem_ss_arr: [u8; 32] = mlkem_ss.into();
                let combined_ss =
                    combine_mlkem768_x25519(&mlkem_ss_arr, &x_ss, &ephem_pub, x25519_pub);
                let mut enc_arg = Vec::with_capacity(1088 + 32);
                enc_arg.extend_from_slice(mlkem_ct.as_slice());
                enc_arg.extend_from_slice(&ephem_pub);
                let wrap_key = hkdf_sha256_32(
                    &combined_ss,
                    &enc_arg,
                    b"age-encryption.org/v1/mlkem768x25519",
                );
                let wrapped = chacha20poly1305_seal(&wrap_key, [0u8; 12], &file_key)?;
                header.extend_from_slice(
                    format!("-> mlkem768x25519 {}\n", STANDARD_NO_PAD.encode(&enc_arg)).as_bytes(),
                );
                push_wrapped_b64(&mut header, &wrapped);
            }
        }
    }

    header.extend_from_slice(b"---");
    let hmac_key_bytes = hkdf_sha256_32(&file_key, b"", b"header");
    let mac = hmac_sha256(&hmac_key_bytes, &header);
    header.push(b' ');
    header.extend_from_slice(STANDARD_NO_PAD.encode(mac).as_bytes());
    header.push(b'\n');

    // STREAM payload
    let mut payload_nonce = [0u8; 16];
    random(&mut payload_nonce);
    let payload_key = hkdf_sha256_32(&file_key, &payload_nonce, b"payload");
    let mut out = header;
    out.extend_from_slice(&payload_nonce);

    if plaintext.is_empty() {
        let ct = chacha20poly1305_seal(&payload_key, stream_nonce(0, true), b"")?;
        out.extend_from_slice(&ct);
    } else {
        let total_chunks = plaintext.len().div_ceil(STREAM_CHUNK_SIZE);
        for (idx, chunk) in plaintext.chunks(STREAM_CHUNK_SIZE).enumerate() {
            let is_final = idx + 1 == total_chunks;
            let ct = chacha20poly1305_seal(&payload_key, stream_nonce(idx as u64, is_final), chunk)?;
            out.extend_from_slice(&ct);
        }
    }

    if armored {
        Ok(encode_age_armor(&out))
    } else {
        Ok(out)
    }
}

/// Decrypt an `age-encryption.org/v1` ciphertext using an `AGE-SECRET-KEY-1...`
/// secret key OR a 64-hex-char Ed25519 seed (matching an `ssh-ed25519` stanza).
pub fn decrypt_age(ciphertext: &[u8], identity_secret: &str) -> Result<Vec<u8>, String> {
    let parsed = parse_age_file(ciphertext)?;
    let trimmed = identity_secret.trim();

    let mut file_key: Option<[u8; 16]> = None;

    if trimmed
        .to_ascii_uppercase()
        .starts_with("AGE-SECRET-KEY-PQ-1")
    {
        let (hrp, seed_bytes) = bech32_decode(trimmed)?;
        if hrp != "age-secret-key-pq-" || seed_bytes.len() != 32 {
            return Err("invalid AGE-SECRET-KEY-PQ-1 secret key".to_string());
        }
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&seed_bytes);
        let (dk, my_x_sk) = expand_age_pq_seed(&seed);
        let my_x_pub = x25519_basepoint(&my_x_sk);

        for stanza in &parsed.stanzas {
            if stanza.kind != "mlkem768x25519" || stanza.args.len() != 1 {
                continue;
            }
            let Ok(enc_arg) = STANDARD_NO_PAD.decode(stanza.args[0].as_bytes()) else {
                continue;
            };
            if enc_arg.len() != 1088 + 32 {
                continue;
            }
            let mut ct_arr = [0u8; 1088];
            ct_arr.copy_from_slice(&enc_arg[0..1088]);
            let mut ephem_pub = [0u8; 32];
            ephem_pub.copy_from_slice(&enc_arg[1088..1120]);

            let mlkem_ss = dk.decapsulate(&ct_arr.into());
            let x_ss = x25519(&my_x_sk, &ephem_pub);
            if x_ss == [0u8; 32] {
                continue;
            }
            let mlkem_ss_arr: [u8; 32] = mlkem_ss.into();
            let combined_ss =
                combine_mlkem768_x25519(&mlkem_ss_arr, &x_ss, &ephem_pub, &my_x_pub);
            let wrap_key = hkdf_sha256_32(
                &combined_ss,
                &enc_arg,
                b"age-encryption.org/v1/mlkem768x25519",
            );
            if let Ok(plain) = chacha20poly1305_open(&wrap_key, [0u8; 12], &stanza.body)
                && plain.len() == 16
            {
                let mut fk = [0u8; 16];
                fk.copy_from_slice(&plain);
                file_key = Some(fk);
                break;
            }
        }
    } else if trimmed.to_ascii_uppercase().starts_with("AGE-SECRET-KEY-1") {
        let (hrp, sk_bytes) = bech32_decode(trimmed)?;
        if hrp != "age-secret-key-" || sk_bytes.len() != 32 {
            return Err("invalid AGE-SECRET-KEY-1 secret key".to_string());
        }
        let mut sk = [0u8; 32];
        sk.copy_from_slice(&sk_bytes);
        let my_pub = x25519_basepoint(&sk);

        for stanza in &parsed.stanzas {
            if stanza.kind != "X25519" || stanza.args.len() != 1 {
                continue;
            }
            let Ok(ephem_bytes) = STANDARD_NO_PAD.decode(stanza.args[0].as_bytes()) else {
                continue;
            };
            if ephem_bytes.len() != 32 {
                continue;
            }
            let mut ephem_pub = [0u8; 32];
            ephem_pub.copy_from_slice(&ephem_bytes);
            let shared = x25519(&sk, &ephem_pub);
            if shared == [0u8; 32] {
                continue;
            }
            let mut salt = [0u8; 64];
            salt[0..32].copy_from_slice(&ephem_pub);
            salt[32..64].copy_from_slice(&my_pub);
            let wrap_key = hkdf_sha256_32(&shared, &salt, b"age-encryption.org/v1/X25519");
            if let Ok(plain) = chacha20poly1305_open(&wrap_key, [0u8; 12], &stanza.body)
                && plain.len() == 16
            {
                let mut fk = [0u8; 16];
                fk.copy_from_slice(&plain);
                file_key = Some(fk);
                break;
            }
        }
    } else if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        // 32-byte Ed25519 seed -> derive ssh-ed25519 public blob + X25519 scalar!
        let mut seed = [0u8; 32];
        for (i, slot) in seed.iter_mut().enumerate() {
            *slot = u8::from_str_radix(&trimmed[i * 2..i * 2 + 2], 16)
                .map_err(|_| "invalid Ed25519 seed hex".to_string())?;
        }
        let signing_key = ed25519_dalek::SigningKey::from_bytes(&seed);
        let ed_pub: [u8; 32] = signing_key.verifying_key().to_bytes();
        let my_x_pub = ed25519_pub_to_x25519(&ed_pub)?;
        let my_x_sk = ed25519_seed_to_x25519_scalar(&seed);

        let mut ssh_blob = Vec::new();
        ssh_blob.extend_from_slice(&(11u32).to_be_bytes());
        ssh_blob.extend_from_slice(b"ssh-ed25519");
        ssh_blob.extend_from_slice(&(32u32).to_be_bytes());
        ssh_blob.extend_from_slice(&ed_pub);
        let blob_hash = Sha256::digest(&ssh_blob);
        let expected_tag = STANDARD_NO_PAD.encode(&blob_hash[0..4]);
        let tweak = hkdf_sha256_32(b"", &blob_hash, b"age-encryption.org/v1/ssh-ed25519");

        for stanza in &parsed.stanzas {
            if stanza.kind != "ssh-ed25519"
                || stanza.args.len() != 2
                || stanza.args[0] != expected_tag
            {
                continue;
            }
            let Ok(ephem_bytes) = STANDARD_NO_PAD.decode(stanza.args[1].as_bytes()) else {
                continue;
            };
            if ephem_bytes.len() != 32 {
                continue;
            }
            let mut ephem_pub = [0u8; 32];
            ephem_pub.copy_from_slice(&ephem_bytes);
            let raw_shared = x25519(&my_x_sk, &ephem_pub);
            let shared = x25519(&tweak, &raw_shared);
            if shared == [0u8; 32] {
                continue;
            }
            let mut salt = [0u8; 64];
            salt[0..32].copy_from_slice(&ephem_pub);
            salt[32..64].copy_from_slice(&my_x_pub);
            let wrap_key = hkdf_sha256_32(&shared, &salt, b"age-encryption.org/v1/ssh-ed25519");
            if let Ok(plain) = chacha20poly1305_open(&wrap_key, [0u8; 12], &stanza.body)
                && plain.len() == 16
            {
                let mut fk = [0u8; 16];
                fk.copy_from_slice(&plain);
                file_key = Some(fk);
                break;
            }
        }
    } else {
        return Err(
            "invalid age identity; expected AGE-SECRET-KEY-1... or 64-hex-char Ed25519 seed"
                .to_string(),
        );
    }

    let file_key = file_key.ok_or_else(|| "no matching recipient stanza for supplied identity".to_string())?;

    // Verify header MAC in constant time before decrypting payload.
    let hmac_key_bytes = hkdf_sha256_32(&file_key, b"", b"header");
    if !hmac_sha256_verify(&hmac_key_bytes, &parsed.header_without_mac, &parsed.mac) {
        return Err("age header MAC verification failed (tampered header)".to_string());
    }

    if parsed.payload.len() < 16 + STREAM_TAG_SIZE {
        return Err("truncated age STREAM payload".to_string());
    }
    let payload_nonce = &parsed.payload[0..16];
    let payload_key = hkdf_sha256_32(&file_key, payload_nonce, b"payload");
    let body = &parsed.payload[16..];

    let ct_chunk_len = STREAM_CHUNK_SIZE + STREAM_TAG_SIZE;
    let total_chunks = body.len().div_ceil(ct_chunk_len);
    let mut plaintext = Vec::with_capacity(body.len());

    for (idx, chunk) in body.chunks(ct_chunk_len).enumerate() {
        let is_final = idx + 1 == total_chunks;
        if chunk.len() < STREAM_TAG_SIZE {
            return Err("truncated age STREAM chunk".to_string());
        }
        let pt = chacha20poly1305_open(&payload_key, stream_nonce(idx as u64, is_final), chunk)?;
        if is_final && idx > 0 && pt.is_empty() {
            return Err("invalid empty final STREAM chunk in non-empty age payload".to_string());
        }
        plaintext.extend_from_slice(&pt);
    }

    Ok(plaintext)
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

    fn hex_decode_32(hex: &str) -> [u8; 32] {
        let mut out = [0u8; 32];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    }

    #[test]
    fn rfc7748_x25519_test_vectors_match_bit_for_bit() {
        // RFC 7748 §6.1 Alice & Bob Diffie-Hellman test vector
        let alice_sk =
            hex_decode_32("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let expected_alice_pk =
            hex_decode_32("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
        let bob_sk =
            hex_decode_32("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
        let expected_bob_pk =
            hex_decode_32("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
        let expected_shared =
            hex_decode_32("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");

        assert_eq!(x25519_basepoint(&alice_sk), expected_alice_pk);
        assert_eq!(x25519_basepoint(&bob_sk), expected_bob_pk);
        assert_eq!(x25519(&alice_sk, &expected_bob_pk), expected_shared);
        assert_eq!(x25519(&bob_sk, &expected_alice_pk), expected_shared);
    }

    #[test]
    fn age_encrypts_and_decrypts_multi_recipient_x25519_and_ssh_ed25519() {
        let mut rng = lcg_random(0x2026_A6E1);
        let id_alice = generate_age_identity(&mut rng);
        assert!(id_alice.public_key.starts_with("age1"));
        assert!(id_alice.secret_key.starts_with("AGE-SECRET-KEY-1"));
        assert!(!format!("{id_alice:?}").contains(&id_alice.secret_key));

        let bob_seed = [0x5Au8; 32];
        let bob_seed_hex: String = bob_seed.iter().map(|b| format!("{b:02x}")).collect();
        let (bob_ssh_pub, _) =
            crate::detached_sig::export_ssh_ed25519_public_key(&bob_seed, "bob@sorane.dev")
                .unwrap();

        let recips = vec![
            parse_age_recipient(&id_alice.public_key).unwrap(),
            parse_age_recipient(&bob_ssh_pub).unwrap(),
        ];

        // Test multi-chunk (> 64 KiB) Markdown payload + ASCII armor!
        let mut big_md = String::from("# Confidential Multi-Chunk Spec\n\n");
        for i in 0..2500 {
            big_md.push_str(&format!("- Line {i:04}: confidential requirement details.\n"));
        }
        assert!(big_md.len() > STREAM_CHUNK_SIZE);

        let armored = encrypt_age(big_md.as_bytes(), &recips, true, &mut rng).unwrap();
        assert!(is_age_encrypted(&armored));

        let summary = inspect_age_header(&armored).unwrap();
        assert!(summary.armored);
        assert_eq!(summary.recipient_count, 2);
        assert_eq!(summary.recipients[0].kind, "X25519");
        assert_eq!(summary.recipients[1].kind, "ssh-ed25519");

        // Both Alice (age1...) and Bob (ssh-ed25519) decrypt the exact plaintext!
        assert_eq!(
            decrypt_age(&armored, &id_alice.secret_key).unwrap(),
            big_md.as_bytes()
        );
        assert_eq!(
            decrypt_age(&armored, &bob_seed_hex).unwrap(),
            big_md.as_bytes()
        );

        // Wrong identity must fail cleanly.
        let id_eve = generate_age_identity(&mut rng);
        assert!(decrypt_age(&armored, &id_eve.secret_key).is_err());

        // Tampered ciphertext must fail cleanly.
        let binary = encrypt_age(b"short secret", &recips, false, &mut rng).unwrap();
        let mut tampered = binary.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert!(decrypt_age(&tampered, &id_alice.secret_key).is_err());
    }

    #[test]
    fn age_rejects_invalid_recipients_and_malformed_headers() {
        assert!(parse_age_recipient("").is_err());
        assert!(parse_age_recipient("age1invalidchecksum").is_err());
        assert!(parse_age_recipient("ssh-ed25519 !!!not-base64!!!").is_err());
        assert!(parse_age_recipient("ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAAAgQ==").is_err());
        assert!(!is_age_encrypted(b"not an age file"));
        assert!(inspect_age_header(b"not an age file").is_err());

        let mut rng = lcg_random(0x2026_A6E2);
        assert!(encrypt_age(b"hello", &[], false, &mut rng).is_err());
    }

    #[test]
    fn rfc8439_section_2_8_2_chacha20_poly1305_test_vector() {
        let key: [u8; 32] = [
            0x80, 0x81, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x8b, 0x8c, 0x8d,
            0x8e, 0x8f, 0x90, 0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0x9b,
            0x9c, 0x9d, 0x9e, 0x9f,
        ];
        let nonce: [u8; 12] = [
            0x07, 0x00, 0x00, 0x00, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47,
        ];
        let aad: [u8; 12] = [
            0x50, 0x51, 0x52, 0x53, 0xc0, 0xc1, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7,
        ];
        let plaintext = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let expected_ct: [u8; 114] = [
            0xd3, 0x1a, 0x8d, 0x34, 0x64, 0x8e, 0x60, 0xdb, 0x7b, 0x86, 0xaf, 0xbc, 0x53, 0xef,
            0x7e, 0xc2, 0xa4, 0xad, 0xed, 0x51, 0x29, 0x6e, 0x08, 0xfe, 0xa9, 0xe2, 0xb5, 0xa7,
            0x36, 0xee, 0x62, 0xd6, 0x3d, 0xbe, 0xa4, 0x5e, 0x8c, 0xa9, 0x67, 0x12, 0x82, 0xfa,
            0xfb, 0x69, 0xda, 0x92, 0x72, 0x8b, 0x1a, 0x71, 0xde, 0x0a, 0x9e, 0x06, 0x0b, 0x29,
            0x05, 0xd6, 0xa5, 0xb6, 0x7e, 0xcd, 0x3b, 0x36, 0x92, 0xdd, 0xbd, 0x7f, 0x2d, 0x77,
            0x8b, 0x8c, 0x98, 0x03, 0xae, 0xe3, 0x28, 0x09, 0x1b, 0x58, 0xfa, 0xb3, 0x24, 0xe4,
            0xfa, 0xd6, 0x75, 0x94, 0x55, 0x85, 0x80, 0x8b, 0x48, 0x31, 0xd7, 0xbc, 0x3f, 0xf4,
            0xde, 0xf0, 0x8e, 0x4b, 0x7a, 0x9d, 0xe5, 0x76, 0xd2, 0x65, 0x86, 0xce, 0xc6, 0x4b,
            0x61, 0x16,
        ];
        let expected_tag: [u8; 16] = [
            0x1a, 0xe1, 0x0b, 0x59, 0x4f, 0x09, 0xe2, 0x6a, 0x7e, 0x90, 0x2e, 0xcb, 0xd0, 0x60,
            0x06, 0x91,
        ];

        let sealed = chacha20poly1305_seal_aad(&key, nonce, &aad, plaintext);
        assert_eq!(&sealed[..plaintext.len()], &expected_ct);
        assert_eq!(&sealed[plaintext.len()..], &expected_tag);

        let opened = chacha20poly1305_open_aad(&key, nonce, &aad, &sealed).unwrap();
        assert_eq!(opened, plaintext);

        // Mutating AAD must reject the tag.
        let mut bad_aad = aad;
        bad_aad[0] ^= 0x01;
        assert!(chacha20poly1305_open_aad(&key, nonce, &bad_aad, &sealed).is_err());
    }

    #[test]
    fn age_encrypts_and_decrypts_mlkem768x25519_hybrid_and_multi_recipient() {
        let mut rng = lcg_random(0x2026_F1B5);
        let pq_alice = generate_age_pq_identity(&mut rng);
        assert!(pq_alice.public_key.starts_with("age1pq1"));
        assert!(pq_alice.secret_key.starts_with("AGE-SECRET-KEY-PQ-1"));
        let x_bob = generate_age_identity(&mut rng);

        let recips = vec![
            parse_age_recipient(&pq_alice.public_key).unwrap(),
            parse_age_recipient(&x_bob.public_key).unwrap(),
        ];
        let msg = b"Confidential PQC-protected soraneDocs distribution payload";
        let armored = encrypt_age(msg, &recips, true, &mut rng).unwrap();
        let summary = inspect_age_header(&armored).unwrap();
        assert_eq!(summary.recipient_count, 2);
        assert_eq!(summary.recipients[0].kind, "mlkem768x25519");
        assert_eq!(summary.recipients[1].kind, "X25519");

        assert_eq!(decrypt_age(&armored, &pq_alice.secret_key).unwrap(), msg);
        assert_eq!(decrypt_age(&armored, &x_bob.secret_key).unwrap(), msg);

        let pq_eve = generate_age_pq_identity(&mut rng);
        assert!(decrypt_age(&armored, &pq_eve.secret_key).is_err());
    }
}
