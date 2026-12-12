// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! RFC 9901 (SD-JWT) and SD-JWT VC generation engine with pure-Rust SHA-256, Base64url,
//! NIST P-256 (secp256r1) JWK handling, and RFC 6979 deterministic ES256 (ECDSA P-256 / SHA-256)
//! signing and verification.

use std::collections::BTreeMap;

use ibis_doc_model::model::{Presentation, SlideId};
use crate::sd_jwt_binding::{BoundClaim, ClaimValue, SheetClaimBindings, extract_sheet_claims};

// ---------------------------------------------------------------------------
// SHA-256 & HMAC-SHA256 (FIPS 180-4 / RFC 2104)
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// Computes the 32-byte SHA-256 digest of `data`.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9 + 63) & !63);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in padded.chunks_exact(64) {
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let mut a = h[0];
        let mut b = h[1];
        let mut c = h[2];
        let mut d = h[3];
        let mut e = h[4];
        let mut f = h[5];
        let mut g = h[6];
        let mut hh = h[7];

        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Computes the 32-byte HMAC-SHA256 of `data` under `key`.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = sha256(key);
        k_block[..32].copy_from_slice(&hashed);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    inner.extend_from_slice(&ipad);
    inner.extend_from_slice(data);
    let inner_hash = sha256(&inner);

    let mut outer = [0u8; 96];
    outer[..64].copy_from_slice(&opad);
    outer[64..].copy_from_slice(&inner_hash);
    sha256(&outer)
}

// ---------------------------------------------------------------------------
// Base64url (RFC 4648 §5, unpadded)
// ---------------------------------------------------------------------------

const B64URL_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Encodes `data` as unpadded Base64url (RFC 4648 §5).
pub fn base64url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 4).div_ceil(3));
    let mut i = 0;
    while i + 3 <= data.len() {
        let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8) | (data[i + 2] as u32);
        out.push(B64URL_ALPHABET[((n >> 18) & 0x3F) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 12) & 0x3F) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 6) & 0x3F) as usize] as char);
        out.push(B64URL_ALPHABET[(n & 0x3F) as usize] as char);
        i += 3;
    }
    let rem = data.len() - i;
    if rem == 1 {
        let n = (data[i] as u32) << 16;
        out.push(B64URL_ALPHABET[((n >> 18) & 0x3F) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 12) & 0x3F) as usize] as char);
    } else if rem == 2 {
        let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8);
        out.push(B64URL_ALPHABET[((n >> 18) & 0x3F) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 12) & 0x3F) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 6) & 0x3F) as usize] as char);
    }
    out
}

/// Decodes an unpadded (or `=`-padded) Base64url string.
pub fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    let trimmed = input.trim().trim_end_matches('=');
    if trimmed.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(trimmed.len() * 3 / 4);
    let bytes = trimmed.as_bytes();
    let val = |b: u8| -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'-' | b'+' => Some(62),
            b'_' | b'/' => Some(63),
            _ => None,
        }
    };
    let mut i = 0;
    while i + 4 <= bytes.len() {
        let n = (val(bytes[i])? << 18)
            | (val(bytes[i + 1])? << 12)
            | (val(bytes[i + 2])? << 6)
            | val(bytes[i + 3])?;
        out.push(((n >> 16) & 0xFF) as u8);
        out.push(((n >> 8) & 0xFF) as u8);
        out.push((n & 0xFF) as u8);
        i += 4;
    }
    let rem = bytes.len() - i;
    if rem == 2 {
        let n = (val(bytes[i])? << 18) | (val(bytes[i + 1])? << 12);
        out.push(((n >> 16) & 0xFF) as u8);
    } else if rem == 3 {
        let n = (val(bytes[i])? << 18) | (val(bytes[i + 1])? << 12) | (val(bytes[i + 2])? << 6);
        out.push(((n >> 16) & 0xFF) as u8);
        out.push(((n >> 8) & 0xFF) as u8);
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// 256-bit Modular Arithmetic & NIST P-256 (secp256r1) for ES256 (RFC 7515)
// ---------------------------------------------------------------------------

/// Little-endian 4-limb 256-bit unsigned integer (`limbs[0]` is least significant).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct U256([u64; 4]);

const P256_P: U256 = U256([
    0xFFFFFFFFFFFFFFFF,
    0x00000000FFFFFFFF,
    0x0000000000000000,
    0xFFFFFFFF00000001,
]);

const P256_N: U256 = U256([
    0xF3B9CAC2FC632551,
    0xBCE6FAADA7179E84,
    0xFFFFFFFFFFFFFFFF,
    0xFFFFFFFF00000000,
]);

const P256_B: U256 = U256([
    0x3BCE3C3E27D2604B,
    0x651D06B0CC53B0F6,
    0xB3EBBD55769886BC,
    0x5AC635D8AA3A93E7,
]);

const P256_GX: U256 = U256([
    0xF4A13945D898C296,
    0x77037D812DEB33A0,
    0xF8BCE6E563A440F2,
    0x6B17D1F2E12C4247,
]);

const P256_GY: U256 = U256([
    0xCBB6406837BF51F5,
    0x2BCE33576B315ECE,
    0x8EE7EB4A7C0F9E16,
    0x4FE342E2FE1A7F9B,
]);

impl U256 {
    const ZERO: Self = Self([0, 0, 0, 0]);
    const ONE: Self = Self([1, 0, 0, 0]);

    fn is_zero(&self) -> bool {
        self.0 == [0, 0, 0, 0]
    }

    fn from_be_bytes(b: &[u8; 32]) -> Self {
        Self([
            u64::from_be_bytes(b[24..32].try_into().unwrap()),
            u64::from_be_bytes(b[16..24].try_into().unwrap()),
            u64::from_be_bytes(b[8..16].try_into().unwrap()),
            u64::from_be_bytes(b[0..8].try_into().unwrap()),
        ])
    }

    fn to_be_bytes(self) -> [u8; 32] {
        let mut out = [0u8; 32];
        out[0..8].copy_from_slice(&self.0[3].to_be_bytes());
        out[8..16].copy_from_slice(&self.0[2].to_be_bytes());
        out[16..24].copy_from_slice(&self.0[1].to_be_bytes());
        out[24..32].copy_from_slice(&self.0[0].to_be_bytes());
        out
    }

    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        for i in (0..4).rev() {
            if self.0[i] != other.0[i] {
                return self.0[i].cmp(&other.0[i]);
            }
        }
        std::cmp::Ordering::Equal
    }

    fn bit(&self, idx: usize) -> bool {
        let limb = idx / 64;
        let shift = idx % 64;
        if limb >= 4 {
            false
        } else {
            ((self.0[limb] >> shift) & 1) != 0
        }
    }

    fn add_raw(&self, rhs: &Self) -> (Self, u64) {
        let mut out = [0u64; 4];
        let mut carry = 0u128;
        for i in 0..4 {
            let sum = (self.0[i] as u128) + (rhs.0[i] as u128) + carry;
            out[i] = sum as u64;
            carry = sum >> 64;
        }
        (Self(out), carry as u64)
    }

    fn sub_raw(&self, rhs: &Self) -> (Self, u64) {
        let mut out = [0u64; 4];
        let mut borrow = 0u128;
        for i in 0..4 {
            let a = self.0[i] as u128;
            let b = (rhs.0[i] as u128) + borrow;
            if a >= b {
                out[i] = (a - b) as u64;
                borrow = 0;
            } else {
                out[i] = ((1u128 << 64) + a - b) as u64;
                borrow = 1;
            }
        }
        (Self(out), borrow as u64)
    }

    fn add_mod(&self, rhs: &Self, m: &Self) -> Self {
        let (sum, carry) = self.add_raw(rhs);
        if carry != 0 || sum.cmp(m) != std::cmp::Ordering::Less {
            sum.sub_raw(m).0
        } else {
            sum
        }
    }

    fn sub_mod(&self, rhs: &Self, m: &Self) -> Self {
        if self.cmp(rhs) != std::cmp::Ordering::Less {
            self.sub_raw(rhs).0
        } else {
            let diff = rhs.sub_raw(self).0;
            m.sub_raw(&diff).0
        }
    }

    fn mul_mod(&self, rhs: &Self, m: &Self) -> Self {
        // Double-and-add from MSB (255) down to 0: safe, constant-structure, no 512-bit division needed.
        let mut acc = Self::ZERO;
        let a = if self.cmp(m) != std::cmp::Ordering::Less {
            self.sub_raw(m).0
        } else {
            *self
        };
        for i in (0..256).rev() {
            acc = acc.add_mod(&acc, m);
            if rhs.bit(i) {
                acc = acc.add_mod(&a, m);
            }
        }
        acc
    }

    fn pow_mod(&self, exp: &Self, m: &Self) -> Self {
        let mut result = Self::ONE;
        let mut base = *self;
        for i in 0..256 {
            if exp.bit(i) {
                result = result.mul_mod(&base, m);
            }
            base = base.mul_mod(&base, m);
        }
        result
    }

    fn inv_mod(&self, prime: &Self) -> Option<Self> {
        if self.is_zero() {
            return None;
        }
        let two = Self([2, 0, 0, 0]);
        let exp = prime.sub_raw(&two).0;
        Some(self.pow_mod(&exp, prime))
    }
}

#[derive(Clone, Copy, Debug)]
struct JacobianPoint {
    x: U256,
    y: U256,
    z: U256,
}

impl JacobianPoint {
    const INFINITY: Self = Self {
        x: U256::ONE,
        y: U256::ONE,
        z: U256::ZERO,
    };

    fn from_affine(x: U256, y: U256) -> Self {
        Self { x, y, z: U256::ONE }
    }

    fn is_infinity(&self) -> bool {
        self.z.is_zero()
    }

    fn to_affine(&self) -> Option<(U256, U256)> {
        if self.is_infinity() {
            return None;
        }
        let z_inv = self.z.inv_mod(&P256_P)?;
        let z_inv2 = z_inv.mul_mod(&z_inv, &P256_P);
        let z_inv3 = z_inv2.mul_mod(&z_inv, &P256_P);
        let x = self.x.mul_mod(&z_inv2, &P256_P);
        let y = self.y.mul_mod(&z_inv3, &P256_P);
        Some((x, y))
    }

    fn double(&self) -> Self {
        if self.is_infinity() || self.y.is_zero() {
            return Self::INFINITY;
        }
        let p = &P256_P;
        let z2 = self.z.mul_mod(&self.z, p);
        // On P-256, a = -3, so M = 3 * (X - Z^2) * (X + Z^2)
        let x_minus_z2 = self.x.sub_mod(&z2, p);
        let x_plus_z2 = self.x.add_mod(&z2, p);
        let prod = x_minus_z2.mul_mod(&x_plus_z2, p);
        let m = prod.add_mod(&prod, p).add_mod(&prod, p);

        let y2 = self.y.mul_mod(&self.y, p);
        let xy2 = self.x.mul_mod(&y2, p);
        let xy2_2 = xy2.add_mod(&xy2, p);
        let s = xy2_2.add_mod(&xy2_2, p); // 4 * X * Y^2

        let m2 = m.mul_mod(&m, p);
        let two_s = s.add_mod(&s, p);
        let x3 = m2.sub_mod(&two_s, p);

        let y4 = y2.mul_mod(&y2, p);
        let y4_2 = y4.add_mod(&y4, p);
        let y4_4 = y4_2.add_mod(&y4_2, p);
        let y4_8 = y4_4.add_mod(&y4_4, p); // 8 * Y^4

        let s_minus_x3 = s.sub_mod(&x3, p);
        let y3 = m.mul_mod(&s_minus_x3, p).sub_mod(&y4_8, p);

        let yz = self.y.mul_mod(&self.z, p);
        let z3 = yz.add_mod(&yz, p);

        Self { x: x3, y: y3, z: z3 }
    }

    fn add(&self, other: &Self) -> Self {
        if self.is_infinity() {
            return *other;
        }
        if other.is_infinity() {
            return *self;
        }
        let p = &P256_P;
        let z1z1 = self.z.mul_mod(&self.z, p);
        let z2z2 = other.z.mul_mod(&other.z, p);
        let u1 = self.x.mul_mod(&z2z2, p);
        let u2 = other.x.mul_mod(&z1z1, p);
        let z2_cubed = z2z2.mul_mod(&other.z, p);
        let z1_cubed = z1z1.mul_mod(&self.z, p);
        let s1 = self.y.mul_mod(&z2_cubed, p);
        let s2 = other.y.mul_mod(&z1_cubed, p);

        if u1 == u2 {
            if s1 == s2 {
                return self.double();
            } else {
                return Self::INFINITY;
            }
        }

        let h = u2.sub_mod(&u1, p);
        let r = s2.sub_mod(&s1, p);
        let hh = h.mul_mod(&h, p);
        let hhh = hh.mul_mod(&h, p);
        let v = u1.mul_mod(&hh, p);

        let r2 = r.mul_mod(&r, p);
        let two_v = v.add_mod(&v, p);
        let x3 = r2.sub_mod(&hhh, p).sub_mod(&two_v, p);

        let v_minus_x3 = v.sub_mod(&x3, p);
        let s1_hhh = s1.mul_mod(&hhh, p);
        let y3 = r.mul_mod(&v_minus_x3, p).sub_mod(&s1_hhh, p);

        let z1z2 = self.z.mul_mod(&other.z, p);
        let z3 = z1z2.mul_mod(&h, p);

        Self { x: x3, y: y3, z: z3 }
    }

    fn scalar_mul(&self, k: &U256) -> Self {
        let mut res = Self::INFINITY;
        for i in (0..256).rev() {
            res = res.double();
            if k.bit(i) {
                res = res.add(self);
            }
        }
        res
    }
}

fn is_on_p256_curve(x: &U256, y: &U256) -> bool {
    if x.cmp(&P256_P) != std::cmp::Ordering::Less || y.cmp(&P256_P) != std::cmp::Ordering::Less {
        return false;
    }
    let p = &P256_P;
    let lhs = y.mul_mod(y, p);
    let x2 = x.mul_mod(x, p);
    let x3 = x2.mul_mod(x, p);
    let three_x = x.add_mod(x, p).add_mod(x, p);
    let rhs = x3.sub_mod(&three_x, p).add_mod(&P256_B, p);
    lhs == rhs
}

fn encode_uncompressed_p256(pt: &JacobianPoint) -> Option<[u8; 65]> {
    let (x, y) = pt.to_affine()?;
    let mut out = [0u8; 65];
    out[0] = 0x04;
    out[1..33].copy_from_slice(&x.to_be_bytes());
    out[33..65].copy_from_slice(&y.to_be_bytes());
    Some(out)
}

fn decode_uncompressed_p256(bytes: &[u8]) -> Option<JacobianPoint> {
    if bytes.len() != 65 || bytes[0] != 0x04 {
        return None;
    }
    let mut xb = [0u8; 32];
    let mut yb = [0u8; 32];
    xb.copy_from_slice(&bytes[1..33]);
    yb.copy_from_slice(&bytes[33..65]);
    let x = U256::from_be_bytes(&xb);
    let y = U256::from_be_bytes(&yb);
    if !is_on_p256_curve(&x, &y) {
        return None;
    }
    Some(JacobianPoint::from_affine(x, y))
}

/// Multiplies the NIST P-256 generator `G` by a 32-byte big-endian scalar, returning uncompressed `0x04 || x || y`.
pub fn p256_base_mul_uncompressed(scalar_be: &[u8; 32]) -> Option<[u8; 65]> {
    let k = U256::from_be_bytes(scalar_be);
    let g = JacobianPoint::from_affine(P256_GX, P256_GY);
    encode_uncompressed_p256(&g.scalar_mul(&k))
}

/// Multiplies an uncompressed NIST P-256 point (`0x04 || x || y`) by a 32-byte big-endian scalar.
pub fn p256_point_mul_uncompressed(scalar_be: &[u8; 32], point: &[u8]) -> Option<[u8; 65]> {
    let p = decode_uncompressed_p256(point)?;
    let k = U256::from_be_bytes(scalar_be);
    encode_uncompressed_p256(&p.scalar_mul(&k))
}

/// Adds two uncompressed NIST P-256 points (`0x04 || x || y`).
pub fn p256_point_add_uncompressed(p_bytes: &[u8], q_bytes: &[u8]) -> Option<[u8; 65]> {
    let p = decode_uncompressed_p256(p_bytes)?;
    let q = decode_uncompressed_p256(q_bytes)?;
    encode_uncompressed_p256(&p.add(&q))
}

/// An ES256 (ECDSA P-256 / SHA-256) keypair with JWK import/export.
#[derive(Clone, PartialEq, Eq)]
pub struct Es256KeyPair {
    pub d: [u8; 32],
    pub x: [u8; 32],
    pub y: [u8; 32],
}

impl std::fmt::Debug for Es256KeyPair {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Es256KeyPair").field("x", &self.x).field("y", &self.y).finish_non_exhaustive()
    }
}

impl Drop for Es256KeyPair {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.d);
    }
}

impl Es256KeyPair {
    /// Creates an `Es256KeyPair` from a 32-byte big-endian private scalar `d`, computing `(x, y) = d * G`.
    pub fn from_secret_bytes(d: [u8; 32]) -> Option<Self> {
        let secret = p256::ecdsa::SigningKey::from_slice(&d).ok()?;
        let point = secret.verifying_key().to_sec1_point(false);
        Some(Self {
            d,
            x: point.x()?.as_slice().try_into().ok()?,
            y: point.y()?.as_slice().try_into().ok()?,
        })
    }

    /// Generates an ephemeral P-256 keypair (or a deterministic test keypair if `ibis_calc::random` is in stand-in mode).
    pub fn generate_ephemeral(domain: &str) -> Self {
        let mut seed_material = Vec::from(domain.as_bytes());
        for i in 0..4u32 {
            let r = ibis_calc::random::next().unwrap_or(0.123456789 * (i as f64 + 1.0));
            seed_material.extend_from_slice(&r.to_bits().to_le_bytes());
        }
        let mut counter = 0u32;
        loop {
            let mut input = seed_material.clone();
            input.extend_from_slice(&counter.to_be_bytes());
            let mut candidate = sha256(&input);
            candidate[0] &= 0x7F;
            if let Some(kp) = Self::from_secret_bytes(candidate) {
                return kp;
            }
            counter = counter.wrapping_add(1);
        }
    }

    /// Deterministic demo Issuer keypair for immediate testing / preview.
    pub fn demo_issuer_key() -> Self {
        let d = sha256(b"ibis-office-sd-jwt-demo-issuer-es256-v1");
        Self::from_secret_bytes(d).expect("valid demo issuer scalar")
    }

    /// Deterministic demo Holder keypair for `cnf.jwk` and OID4VP Key Binding JWT (`kb+jwt`).
    pub fn demo_holder_key() -> Self {
        let d = sha256(b"ibis-office-sd-jwt-demo-holder-es256-v1");
        Self::from_secret_bytes(d).expect("valid demo holder scalar")
    }

    /// Parses an EC P-256 private JWK JSON string (extracting `"d"` and verifying/deriving `"x"`, `"y"`).
    pub fn from_jwk_json(jwk_json: &str) -> Option<Self> {
        let d_b64 = extract_json_string_field(jwk_json, "d")?;
        let d_vec = base64url_decode(&d_b64)?;
        let d_arr: [u8; 32] = d_vec.try_into().ok()?;
        let kp = Self::from_secret_bytes(d_arr)?;
        if let (Some(x_b64), Some(y_b64)) = (
            extract_json_string_field(jwk_json, "x"),
            extract_json_string_field(jwk_json, "y"),
        ) {
            let x_vec = base64url_decode(&x_b64)?;
            let y_vec = base64url_decode(&y_b64)?;
            if x_vec.as_slice() != kp.x || y_vec.as_slice() != kp.y {
                return None;
            }
        }
        Some(kp)
    }

    /// Exports the public key as a JWK `ClaimValue::Object` (`{"crv":"P-256","kty":"EC","x":"...","y":"..."}`).
    pub fn to_public_jwk(&self) -> ClaimValue {
        let mut map = BTreeMap::new();
        map.insert("crv".into(), ClaimValue::String("P-256".into()));
        map.insert("kty".into(), ClaimValue::String("EC".into()));
        map.insert("x".into(), ClaimValue::String(base64url_encode(&self.x)));
        map.insert("y".into(), ClaimValue::String(base64url_encode(&self.y)));
        ClaimValue::Object(map)
    }

    /// Exports the private key as a JWK `ClaimValue::Object` (`{"crv":"P-256","d":"...","kty":"EC","x":"...","y":"..."}`).
    pub fn to_private_jwk(&self) -> ClaimValue {
        let mut map = BTreeMap::new();
        map.insert("crv".into(), ClaimValue::String("P-256".into()));
        map.insert("d".into(), ClaimValue::String(base64url_encode(&self.d)));
        map.insert("kty".into(), ClaimValue::String("EC".into()));
        map.insert("x".into(), ClaimValue::String(base64url_encode(&self.x)));
        map.insert("y".into(), ClaimValue::String(base64url_encode(&self.y)));
        ClaimValue::Object(map)
    }

    /// Exports the public key as a canonical compact JWK JSON string (RFC 7638 member order).
    pub fn to_public_jwk_json(&self) -> String {
        self.to_public_jwk().to_json()
    }

    /// Exports the private key as a compact JWK JSON string.
    pub fn to_private_jwk_json(&self) -> String {
        self.to_private_jwk().to_json()
    }

    /// Returns the first 12 Base64url characters of the RFC 7638 SHA-256 JWK thumbprint
    /// for safe user-facing key identification without exposing private key material.
    pub fn thumbprint_short(&self) -> String {
        let thumb = base64url_encode(&sha256(self.to_public_jwk_json().as_bytes()));
        thumb.chars().take(12).collect()
    }

    /// Signs `message` using ES256 (ECDSA P-256 with SHA-256, RFC 6979 deterministic `k`),
    /// returning the 64-byte JWS signature `r || s`.
    pub fn sign_es256(&self, message: &[u8]) -> [u8; 64] {
        use p256::ecdsa::{Signature, SigningKey, signature::Signer};

        let signing_key = SigningKey::from_slice(&self.d).expect("valid P-256 signing key");
        let signature: Signature = signing_key.sign(message);
        signature.to_bytes().into()
    }

    /// Signs a JWS compact serialization `<b64url(header)>.<b64url(payload)>.<b64url(sig)>`.
    pub fn sign_jws(&self, header_json: &str, payload_json: &str) -> String {
        JwsSigner::sign_jws_compact(self, header_json, payload_json)
    }
}

/// Algorithm-agile JWS signing interface for SD-JWT and `kb+jwt` issuance.
pub trait JwsSigner {
    /// JWS `alg` header parameter (e.g. `"ES256"`, `"ML-DSA-65"`).
    fn alg(&self) -> &str;

    /// Signs the ASCII `<b64url(header)>.<b64url(payload)>` input.
    fn sign_jws_input(&self, signing_input: &[u8]) -> Vec<u8>;

    /// Signs a JWS compact serialization `<b64url(header)>.<b64url(payload)>.<b64url(sig)>`.
    fn sign_jws_compact(&self, header_json: &str, payload_json: &str) -> String {
        let h_b64 = base64url_encode(header_json.as_bytes());
        let p_b64 = base64url_encode(payload_json.as_bytes());
        let signing_input = format!("{h_b64}.{p_b64}");
        let sig = self.sign_jws_input(signing_input.as_bytes());
        let sig_b64 = base64url_encode(&sig);
        format!("{signing_input}.{sig_b64}")
    }
}

impl JwsSigner for Es256KeyPair {
    fn alg(&self) -> &str {
        "ES256"
    }

    fn sign_jws_input(&self, signing_input: &[u8]) -> Vec<u8> {
        self.sign_es256(signing_input).to_vec()
    }
}

/// Algorithm-agile JWS verification interface for SD-JWT and `kb+jwt`.
pub trait JwsVerifier {
    /// Expected JWS `alg` header parameter (e.g. `"ES256"`, `"ML-DSA-65"`).
    fn alg(&self) -> &str;

    /// Verifies `signature` over the ASCII `<b64url(header)>.<b64url(payload)>` input.
    fn verify_jws_input(&self, signing_input: &[u8], signature: &[u8]) -> bool;
}

/// ES256 (ECDSA P-256 / SHA-256) public key for [`JwsVerifier`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Es256VerifyingKey {
    pub x: [u8; 32],
    pub y: [u8; 32],
}

impl Es256VerifyingKey {
    pub fn from_keypair(kp: &Es256KeyPair) -> Self {
        Self { x: kp.x, y: kp.y }
    }
}

impl JwsVerifier for Es256VerifyingKey {
    fn alg(&self) -> &str {
        "ES256"
    }

    fn verify_jws_input(&self, signing_input: &[u8], signature: &[u8]) -> bool {
        let Ok(sig): Result<[u8; 64], _> = signature.try_into() else {
            return false;
        };
        verify_es256(&self.x, &self.y, signing_input, &sig)
    }
}

/// Verifies a compact JWS (`<b64url(header)>.<b64url(payload)>.<b64url(sig)>`) using [`JwsVerifier`],
/// rejecting any header whose `"alg"` does not match `verifier.alg()`.
pub fn verify_jws_with_verifier(jws: &str, verifier: &(impl JwsVerifier + ?Sized)) -> bool {
    let mut parts = jws.split('.');
    let (Some(h_b64), Some(p_b64), Some(sig_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Some(header_bytes) = base64url_decode(h_b64) else {
        return false;
    };
    let Ok(header_str) = std::str::from_utf8(&header_bytes) else {
        return false;
    };
    let Some(alg) = extract_json_string_field(header_str, "alg") else {
        return false;
    };
    if alg != verifier.alg() {
        return false;
    }
    let Some(sig_bytes) = base64url_decode(sig_b64) else {
        return false;
    };
    let signing_input = format!("{h_b64}.{p_b64}");
    verifier.verify_jws_input(signing_input.as_bytes(), &sig_bytes)
}

/// Verifies a 64-byte ES256 signature `r || s` over `message` against public key `(pub_x, pub_y)`.
pub fn verify_es256(pub_x: &[u8; 32], pub_y: &[u8; 32], message: &[u8], sig: &[u8; 64]) -> bool {
    let qx = U256::from_be_bytes(pub_x);
    let qy = U256::from_be_bytes(pub_y);
    if !is_on_p256_curve(&qx, &qy) {
        return false;
    }
    let r = U256::from_be_bytes(sig[..32].try_into().unwrap());
    let s = U256::from_be_bytes(sig[32..64].try_into().unwrap());
    if r.is_zero()
        || r.cmp(&P256_N) != std::cmp::Ordering::Less
        || s.is_zero()
        || s.cmp(&P256_N) != std::cmp::Ordering::Less
    {
        return false;
    }
    let z_bytes = sha256(message);
    let z_raw = U256::from_be_bytes(&z_bytes);
    let z = if z_raw.cmp(&P256_N) != std::cmp::Ordering::Less {
        z_raw.sub_raw(&P256_N).0
    } else {
        z_raw
    };
    let Some(w) = s.inv_mod(&P256_N) else {
        return false;
    };
    let u1 = z.mul_mod(&w, &P256_N);
    let u2 = r.mul_mod(&w, &P256_N);

    let g = JacobianPoint::from_affine(P256_GX, P256_GY);
    let q = JacobianPoint::from_affine(qx, qy);
    let p1 = g.scalar_mul(&u1);
    let p2 = q.scalar_mul(&u2);
    let Some((x1, _)) = p1.add(&p2).to_affine() else {
        return false;
    };
    let v = if x1.cmp(&P256_N) != std::cmp::Ordering::Less {
        x1.sub_raw(&P256_N).0
    } else {
        x1
    };
    v == r
}

fn extract_json_string_field(json: &str, key: &str) -> Option<String> {
    let pattern = format!("\"{key}\"");
    let mut search_from = 0;
    while let Some(pos) = json[search_from..].find(&pattern) {
        let after_key = search_from + pos + pattern.len();
        let rest = json[after_key..].trim_start();
        if let Some(after_colon) = rest.strip_prefix(':') {
            let val_rest = after_colon.trim_start();
            if let Some(inside) = val_rest.strip_prefix('"') {
                let mut out = String::new();
                let mut chars = inside.chars();
                while let Some(ch) = chars.next() {
                    if ch == '"' {
                        return Some(out);
                    } else if ch == '\\' {
                        if let Some(esc) = chars.next() {
                            out.push(esc);
                        }
                    } else {
                        out.push(ch);
                    }
                }
            }
        }
        search_from = after_key;
    }
    None
}

// ---------------------------------------------------------------------------
// RFC 9901 SD-JWT Disclosure & Issuance Engine
// ---------------------------------------------------------------------------

/// A single RFC 9901 object-property Disclosure (`["<salt>", "<claim_name>", <value>]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SdJwtDisclosure {
    /// Full dot-split claim path (e.g. `["address", "region"]`).
    pub path: Vec<String>,
    /// Canonical dot-joined path (e.g. `"address.region"`).
    pub path_str: String,
    /// 128-bit Base64url salt string.
    pub salt: String,
    /// Leaf property name in its parent object (e.g. `"region"`).
    pub claim_name: String,
    /// Claim value.
    pub value: ClaimValue,
    /// Compact JSON array `["<salt>","<claim_name>",<value>]`.
    pub json: String,
    /// Base64url-encoded Disclosure string.
    pub encoded: String,
    /// Base64url-encoded SHA-256 digest over the US-ASCII bytes of `encoded` (placed in `_sd`).
    pub digest: String,
    /// Whether this Disclosure is currently selected by `disclose.<path>` checkboxes.
    pub disclose: bool,
}

impl SdJwtDisclosure {
    pub fn new(
        path: Vec<String>,
        path_str: String,
        salt: String,
        claim_name: String,
        value: ClaimValue,
        disclose: bool,
    ) -> Self {
        let arr = ClaimValue::Array(vec![
            ClaimValue::String(salt.clone()),
            ClaimValue::String(claim_name.clone()),
            value.clone(),
        ]);
        let json = arr.to_json();
        let encoded = base64url_encode(json.as_bytes());
        let digest = base64url_encode(&sha256(encoded.as_bytes()));
        Self {
            path,
            path_str,
            salt,
            claim_name,
            value,
            json,
            encoded,
            digest,
            disclose,
        }
    }
}

/// Configuration for issuing an SD-JWT from worksheet bindings.
#[derive(Clone, Debug)]
pub struct SdJwtOptions {
    /// JWT header `typ` (defaults to `"dc+sd-jwt"` for SD-JWT VC).
    pub typ: String,
    /// Fallback `iss` claim if `claim.iss` is not bound on the worksheet.
    pub default_iss: Option<String>,
    /// Fallback `vct` claim if `claim.vct` is not bound on the worksheet.
    pub default_vct: Option<String>,
    /// Fallback `iat` NumericDate if `claim.iat` is not bound on the worksheet.
    pub default_iat: Option<i64>,
    /// Fallback `exp` NumericDate if `claim.exp` is not bound on the worksheet.
    pub default_exp: Option<i64>,
    /// Optional Holder public JWK to embed as `cnf: { jwk: ... }` for Key Binding.
    pub holder_public_jwk: Option<ClaimValue>,
    /// Optional deterministic salt overrides by `path_str` (for reproducible tests).
    pub salt_overrides: BTreeMap<String, String>,
}

impl Default for SdJwtOptions {
    fn default() -> Self {
        Self {
            typ: "dc+sd-jwt".to_string(),
            default_iss: Some("https://issuer.example.com".to_string()),
            default_vct: Some("https://credentials.example.com/identity_credential".to_string()),
            default_iat: Some(1_700_000_000),
            default_exp: None,
            holder_public_jwk: None,
            salt_overrides: BTreeMap::new(),
        }
    }
}

/// Complete SD-JWT issuance and selective-presentation artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SdJwtOutput {
    /// JWS protected header JSON (`{"alg":"ES256","typ":"dc+sd-jwt"}`).
    pub header_json: String,
    /// Issued JWT payload containing plain claims, `_sd` digest arrays, and `_sd_alg: "sha-256"`.
    pub payload: ClaimValue,
    /// Pretty-printed JWT payload JSON.
    pub payload_json: String,
    /// Compact JWS `<header>.<payload>.<signature>`.
    pub issuer_jwt: String,
    /// All generated Disclosures (for every `sd.<path>` claim).
    pub disclosures: Vec<SdJwtDisclosure>,
    /// Full issued SD-JWT containing all Disclosures (`<Issuer-JWT>~<D1>~...~<Dn>~`).
    pub sd_jwt_all: String,
    /// Selective presentation SD-JWT containing only Disclosures where `disclose == true` (`<Issuer-JWT>~<D_sel>~`).
    pub sd_jwt_presentation: String,
    /// Plain JSON view of the claims disclosed in `sd_jwt_presentation`.
    pub disclosed_claims: ClaimValue,
}

fn generate_salt_for_path(path_str: &str, index: usize) -> String {
    let mut seed = Vec::from(path_str.as_bytes());
    seed.extend_from_slice(&(index as u64).to_be_bytes());
    for i in 0..2u32 {
        let r = ibis_calc::random::next().unwrap_or(0.987654321 * (i as f64 + 1.0));
        seed.extend_from_slice(&r.to_bits().to_le_bytes());
    }
    let digest = sha256(&seed);
    // 128-bit (16-byte) salt per RFC 9901 §4.2.1 recommendation
    base64url_encode(&digest[..16])
}

fn insert_plain_at(root: &mut BTreeMap<String, ClaimValue>, path: &[String], value: ClaimValue) {
    let Some((first, rest)) = path.split_first() else { return };
    if rest.is_empty() {
        root.insert(first.clone(), value);
        return;
    }
    let entry = root
        .entry(first.clone())
        .or_insert_with(|| ClaimValue::Object(BTreeMap::new()));
    if !matches!(entry, ClaimValue::Object(_)) {
        *entry = ClaimValue::Object(BTreeMap::new());
    }
    if let ClaimValue::Object(child) = entry {
        insert_plain_at(child, rest, value);
    }
}

fn insert_sd_digest_at(root: &mut BTreeMap<String, ClaimValue>, parent_path: &[String], digest: String) {
    let Some((first, rest)) = parent_path.split_first() else {
        let sd_entry = root
            .entry("_sd".to_string())
            .or_insert_with(|| ClaimValue::Array(Vec::new()));
        if let ClaimValue::Array(arr) = sd_entry {
            arr.push(ClaimValue::String(digest));
            arr.sort_by(|a, b| a.as_str().unwrap_or("").cmp(b.as_str().unwrap_or("")));
        }
        return;
    };
    let entry = root
        .entry(first.clone())
        .or_insert_with(|| ClaimValue::Object(BTreeMap::new()));
    if !matches!(entry, ClaimValue::Object(_)) {
        *entry = ClaimValue::Object(BTreeMap::new());
    }
    if let ClaimValue::Object(child) = entry {
        insert_sd_digest_at(child, rest, digest);
    }
}

/// Issues an RFC 9901 SD-JWT from extracted worksheet `bindings`, signing with `issuer_key`.
pub fn issue_sd_jwt(
    bindings: &SheetClaimBindings,
    options: &SdJwtOptions,
    issuer_key: &Es256KeyPair,
) -> SdJwtOutput {
    issue_sd_jwt_with_signer(bindings, options, issuer_key)
}

/// Algorithm-agile RFC 9901 SD-JWT issuance using any [`JwsSigner`].
pub fn issue_sd_jwt_with_signer(
    bindings: &SheetClaimBindings,
    options: &SdJwtOptions,
    issuer_key: &(impl JwsSigner + ?Sized),
) -> SdJwtOutput {
    let mut payload_map: BTreeMap<String, ClaimValue> = BTreeMap::new();
    let mut disclosures: Vec<SdJwtDisclosure> = Vec::new();

    // 1. Populate plain claims (`claim.*`) and build Disclosures for selective claims (`sd.*`).
    for (idx, BoundClaim { path, path_str, selective, value, disclose, .. }) in bindings.claims.iter().enumerate() {
        if !*selective {
            insert_plain_at(&mut payload_map, path, value.clone());
        } else if let Some((leaf, parent)) = path.split_last() {
            let salt = options
                .salt_overrides
                .get(path_str)
                .cloned()
                .unwrap_or_else(|| generate_salt_for_path(path_str, idx));
            let d = SdJwtDisclosure::new(
                path.clone(),
                path_str.clone(),
                salt,
                leaf.clone(),
                value.clone(),
                *disclose,
            );
            insert_sd_digest_at(&mut payload_map, parent, d.digest.clone());
            disclosures.push(d);
        }
    }

    // 2. Apply metadata defaults if not already bound on the worksheet.
    if !payload_map.contains_key("iss")
        && let Some(iss) = options.default_iss.as_ref().filter(|s| !s.trim().is_empty())
    {
        payload_map.insert("iss".into(), ClaimValue::String(iss.trim().to_string()));
    }
    if !payload_map.contains_key("vct")
        && let Some(vct) = options.default_vct.as_ref().filter(|s| !s.trim().is_empty())
    {
        payload_map.insert("vct".into(), ClaimValue::String(vct.trim().to_string()));
    }
    if !payload_map.contains_key("iat")
        && let Some(iat) = options.default_iat
    {
        payload_map.insert("iat".into(), ClaimValue::Int(iat));
    }
    if !payload_map.contains_key("exp")
        && let Some(exp) = options.default_exp
    {
        payload_map.insert("exp".into(), ClaimValue::Int(exp));
    }
    if !payload_map.contains_key("cnf")
        && let Some(jwk) = options.holder_public_jwk.clone()
    {
        let mut cnf = BTreeMap::new();
        cnf.insert("jwk".into(), jwk);
        payload_map.insert("cnf".into(), ClaimValue::Object(cnf));
    }
    if !disclosures.is_empty() {
        payload_map.insert("_sd_alg".into(), ClaimValue::String("sha-256".into()));
    }

    let payload = ClaimValue::Object(payload_map);
    let payload_compact = payload.to_json();
    let payload_json = payload.to_json_pretty();

    let mut header_map = BTreeMap::new();
    header_map.insert("alg".into(), ClaimValue::String(issuer_key.alg().to_string()));
    header_map.insert(
        "typ".into(),
        ClaimValue::String(if options.typ.trim().is_empty() {
            "dc+sd-jwt".to_string()
        } else {
            options.typ.trim().to_string()
        }),
    );
    let header_json = ClaimValue::Object(header_map).to_json();

    let issuer_jwt = issuer_key.sign_jws_compact(&header_json, &payload_compact);

    let mut sd_jwt_all = format!("{issuer_jwt}~");
    let mut sd_jwt_presentation = format!("{issuer_jwt}~");
    for d in &disclosures {
        sd_jwt_all.push_str(&d.encoded);
        sd_jwt_all.push('~');
        if d.disclose {
            sd_jwt_presentation.push_str(&d.encoded);
            sd_jwt_presentation.push('~');
        }
    }

    let disclosed_claims = bindings.to_disclosed_claims_json();

    SdJwtOutput {
        header_json,
        payload,
        payload_json,
        issuer_jwt,
        disclosures,
        sd_jwt_all,
        sd_jwt_presentation,
        disclosed_claims,
    }
}

/// Convenience helper: extracts worksheet claims for `slide_id` and issues an SD-JWT in one call.
pub fn issue_sheet_sd_jwt(
    presentation: &Presentation,
    slide_id: SlideId,
    options: &SdJwtOptions,
    issuer_key: &Es256KeyPair,
) -> Option<(SheetClaimBindings, SdJwtOutput)> {
    let bindings = extract_sheet_claims(presentation, slide_id)?;
    let output = issue_sd_jwt(&bindings, options, issuer_key);
    Some((bindings, output))
}

// ---------------------------------------------------------------------------
// Step 4: OID4VP Authorization Request Parser & Key Binding JWT (kb+jwt)
// ---------------------------------------------------------------------------

/// A single credential query inside an OpenID4VP 1.0 `dcql_query.credentials` array.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DcqlCredentialQuery {
    /// Credential query identifier (`id`), used as the key in OpenID4VP 1.0 `vp_token` JSON objects.
    pub id: String,
    /// Requested credential format (e.g. `"mso_mdoc"`, `"dc+sd-jwt"`).
    pub format: Option<String>,
    /// For `mso_mdoc`, the requested `meta.doctype_value` (e.g. `org.iso.23220.1.jp.mnc`).
    pub doctype_value: Option<String>,
    /// For `dc+sd-jwt`, the requested `meta.vct_values`.
    pub vct_values: Vec<String>,
    /// Canonical claim paths requested for this credential query.
    pub claims: Vec<String>,
}

impl DcqlCredentialQuery {
    /// Returns `true` when this query targets the official smartphone-loaded My Number Card
    /// (`org.iso.23220.1.jp.mnc` in Apple Wallet / Google Wallet), which must be fulfilled via
    /// the OS wallet without persisting a copy inside Docs (Pattern A split-wallet flow).
    pub fn is_official_mobile_mynumber(&self) -> bool {
        self.format.as_deref() == Some("mso_mdoc")
            && self.doctype_value.as_deref() == Some(crate::civ_dc::MYNUMBER_OFFICIAL_MDOC_DOCTYPE)
    }
}

/// A credential set constraint inside OpenID4VP 1.0 `dcql_query.credential_sets`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DcqlCredentialSet {
    /// Alternative combinations of credential query IDs (`options`), any one of which satisfies the set.
    pub options: Vec<Vec<String>>,
    /// Whether this credential set must be satisfied (defaults to `true` per OpenID4VP 1.0 §6.1).
    pub required: bool,
}

/// Pattern A split-wallet partition of an OpenID4VP 1.0 multi-credential DCQL request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitWalletPartition<'a> {
    /// Queries targeting OS-managed SE credentials (e.g., Apple Wallet / Google Wallet My Number Card)
    /// that must be presented directly from the OS wallet to the Verifier without local persistence.
    pub external_os_wallet: Vec<&'a DcqlCredentialQuery>,
    /// Queries that Docs can satisfy locally from stored `.mdoc.cose` / SD-JWT credentials.
    pub local_docs_wallet: Vec<&'a DcqlCredentialQuery>,
}

/// Parsed OpenID for Verifiable Presentations (OID4VP) Authorization Request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Oid4vpRequest {
    /// Verifier identifier (`client_id`), used as `aud` in the Key Binding JWT.
    pub client_id: String,
    /// Verifier challenge (`nonce`), used as `nonce` in the Key Binding JWT.
    pub nonce: String,
    /// Optional `response_uri` or `redirect_uri`.
    pub response_uri: Option<String>,
    /// Optional `response_mode` (e.g. `"direct_post"`).
    pub response_mode: Option<String>,
    /// Optional opaque `state` echoed back in `direct_post`.
    pub state: Option<String>,
    /// Optional DCQL credential query `id` (`dcql_query.credentials[0].id`), used to wrap `vp_token`
    /// as OpenID4VP 1.0 JSON object `{ "<id>": ["<vp_token>"] }`.
    pub dcql_credential_id: Option<String>,
    /// All parsed OpenID4VP 1.0 DCQL credential queries (`dcql_query.credentials`).
    pub dcql_credentials: Vec<DcqlCredentialQuery>,
    /// Optional OpenID4VP 1.0 DCQL `credential_sets` constraints.
    pub dcql_credential_sets: Vec<DcqlCredentialSet>,
    /// Canonical dot-separated claim paths requested via DCQL (`dcql_query`) or Presentation Exchange (`presentation_definition`).
    pub requested_claims: Vec<String>,
}

/// Output of RFC 9901 §4.3 Key Binding JWT (`kb+jwt`) generation for OID4VP presentation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyBindingJwtOutput {
    /// Base64url(SHA-256(ASCII(`<Issuer-JWT>~<D_1>~...~<D_m>~`))).
    pub sd_hash: String,
    /// Compact JWS with `typ: "kb+jwt"`.
    pub kb_jwt: String,
    /// Complete SD-JWT+KB token (`<Issuer-JWT>~<D_1>~...~<D_m>~<KB-JWT>`) suitable as OID4VP `vp_token`.
    pub vp_token: String,
}

/// Output of selectively re-presenting an already-issued `.sd-jwt` credential with a fresh `kb+jwt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExistingSdJwtPresentation {
    /// `<Issuer-JWT>~<selected_D1>~...~` without the trailing KB-JWT.
    pub sd_jwt_without_kb: String,
    /// Fresh Key Binding JWT (`kb+jwt`) and complete `vp_token`.
    pub kb: KeyBindingJwtOutput,
    /// Canonical dot-paths of disclosures included in this presentation.
    pub disclosed_paths: Vec<String>,
    /// Canonical dot-paths of disclosures withheld from this presentation.
    pub omitted_paths: Vec<String>,
    /// Whether `holder_key` matches `cnf.jwk` in the Issuer JWT (`None` if credential has no `cnf.jwk`).
    pub holder_cnf_matches: Option<bool>,
}

impl SdJwtOutput {
    /// Signs and attaches a Key Binding JWT (`kb+jwt`) to `self.sd_jwt_presentation`.
    pub fn attach_key_binding(
        &self,
        aud: &str,
        nonce: &str,
        iat: i64,
        holder_key: &Es256KeyPair,
    ) -> KeyBindingJwtOutput {
        issue_kb_jwt(&self.sd_jwt_presentation, aud, nonce, iat, holder_key)
    }
}

/// Builds the RFC 9901 §4.3 `sd_hash` and JWS signing input (`<b64url(header)>.<b64url(payload)>`)
/// for a Key Binding JWT (`kb+jwt`) with `"alg": "ES256"`.
pub fn build_kb_jwt_signing_input(
    sd_jwt_presentation: &str,
    aud: &str,
    nonce: &str,
    iat: i64,
) -> (String, String, String) {
    build_kb_jwt_signing_input_with_alg(sd_jwt_presentation, aud, nonce, iat, "ES256")
}

/// Algorithm-agile variant of [`build_kb_jwt_signing_input`] for an explicit JWS `alg`.
pub fn build_kb_jwt_signing_input_with_alg(
    sd_jwt_presentation: &str,
    aud: &str,
    nonce: &str,
    iat: i64,
    alg: &str,
) -> (String, String, String) {
    let normalized = if sd_jwt_presentation.ends_with('~') {
        sd_jwt_presentation.to_string()
    } else {
        format!("{sd_jwt_presentation}~")
    };
    let sd_hash = base64url_encode(&sha256(normalized.as_bytes()));

    let mut header_map = BTreeMap::new();
    header_map.insert("alg".into(), ClaimValue::String(alg.to_string()));
    header_map.insert("typ".into(), ClaimValue::String("kb+jwt".into()));
    let header_json = ClaimValue::Object(header_map).to_json();

    let mut payload_map = BTreeMap::new();
    payload_map.insert("aud".into(), ClaimValue::String(aud.to_string()));
    payload_map.insert("iat".into(), ClaimValue::Int(iat));
    payload_map.insert("nonce".into(), ClaimValue::String(nonce.to_string()));
    payload_map.insert("sd_hash".into(), ClaimValue::String(sd_hash.clone()));
    let payload_json = ClaimValue::Object(payload_map).to_json();

    let signing_input = format!(
        "{}.{}",
        base64url_encode(header_json.as_bytes()),
        base64url_encode(payload_json.as_bytes())
    );
    (normalized, sd_hash, signing_input)
}

/// Assembles a [`KeyBindingJwtOutput`] from a precomputed `signing_input` and a 64-byte IEEE P1363
/// ES256 signature (`r || s`, as produced by both `Es256KeyPair::sign_es256` and WebCrypto ECDSA).
pub fn assemble_kb_jwt_from_raw_sig(
    normalized_sd_jwt: &str,
    sd_hash: String,
    signing_input: &str,
    sig_r_s: &[u8; 64],
) -> KeyBindingJwtOutput {
    assemble_kb_jwt_from_sig_bytes(normalized_sd_jwt, sd_hash, signing_input, sig_r_s)
}

/// Algorithm-agile variant of [`assemble_kb_jwt_from_raw_sig`] accepting variable-length signature bytes.
pub fn assemble_kb_jwt_from_sig_bytes(
    normalized_sd_jwt: &str,
    sd_hash: String,
    signing_input: &str,
    sig_bytes: &[u8],
) -> KeyBindingJwtOutput {
    let normalized = if normalized_sd_jwt.ends_with('~') {
        normalized_sd_jwt.to_string()
    } else {
        format!("{normalized_sd_jwt}~")
    };
    let kb_jwt = format!("{signing_input}.{}", base64url_encode(sig_bytes));
    let vp_token = format!("{normalized}{kb_jwt}");
    KeyBindingJwtOutput {
        sd_hash,
        kb_jwt,
        vp_token,
    }
}

/// Issues an RFC 9901 §4.3 Key Binding JWT (`kb+jwt`) over `sd_jwt_presentation`
/// (`<Issuer-JWT>~<D_1>~...~<D_m>~`) and returns the combined `vp_token`.
pub fn issue_kb_jwt(
    sd_jwt_presentation: &str,
    aud: &str,
    nonce: &str,
    iat: i64,
    holder_key: &Es256KeyPair,
) -> KeyBindingJwtOutput {
    issue_kb_jwt_with_signer(sd_jwt_presentation, aud, nonce, iat, holder_key)
}

/// Algorithm-agile variant of [`issue_kb_jwt`] using any [`JwsSigner`].
pub fn issue_kb_jwt_with_signer(
    sd_jwt_presentation: &str,
    aud: &str,
    nonce: &str,
    iat: i64,
    holder_key: &(impl JwsSigner + ?Sized),
) -> KeyBindingJwtOutput {
    let (normalized, sd_hash, signing_input) = build_kb_jwt_signing_input_with_alg(
        sd_jwt_presentation,
        aud,
        nonce,
        iat,
        holder_key.alg(),
    );
    let sig = holder_key.sign_jws_input(signing_input.as_bytes());
    assemble_kb_jwt_from_sig_bytes(&normalized, sd_hash, &signing_input, &sig)
}

struct ResolvedDisclosure {
    path_str: String,
    encoded: String,
    value: ClaimValue,
    ancestors: Vec<String>,
}

fn collect_resolved_disclosures(
    obj: &BTreeMap<String, ClaimValue>,
    prefix: &[String],
    ancestors: &[String],
    by_digest: &BTreeMap<String, (String, Option<String>, ClaimValue)>,
    out: &mut Vec<ResolvedDisclosure>,
) {
    if prefix.len() >= 32 {
        return;
    }
    for (k, v) in obj {
        if k == "_sd" || k == "_sd_alg" {
            continue;
        }
        let mut next_prefix = prefix.to_vec();
        next_prefix.push(k.clone());
        match v {
            ClaimValue::Object(child) => {
                collect_resolved_disclosures(child, &next_prefix, ancestors, by_digest, out);
            }
            ClaimValue::Array(items) => {
                collect_resolved_array_disclosures(items, &next_prefix, ancestors, by_digest, out);
            }
            _ => {}
        }
    }
    if let Some(ClaimValue::Array(digests)) = obj.get("_sd") {
        for item in digests {
            let Some(digest) = item.as_str() else {
                continue;
            };
            let Some((encoded, Some(name), val)) = by_digest.get(digest) else {
                continue;
            };
            let mut next_prefix = prefix.to_vec();
            next_prefix.push(name.clone());
            let path_str = next_prefix.join(".");
            out.push(ResolvedDisclosure {
                path_str,
                encoded: encoded.clone(),
                value: val.clone(),
                ancestors: ancestors.to_vec(),
            });
            let mut next_ancestors = ancestors.to_vec();
            next_ancestors.push(encoded.clone());
            match val {
                ClaimValue::Object(child) => {
                    collect_resolved_disclosures(child, &next_prefix, &next_ancestors, by_digest, out);
                }
                ClaimValue::Array(items) => {
                    collect_resolved_array_disclosures(items, &next_prefix, &next_ancestors, by_digest, out);
                }
                _ => {}
            }
        }
    }
}

fn collect_resolved_array_disclosures(
    items: &[ClaimValue],
    prefix: &[String],
    ancestors: &[String],
    by_digest: &BTreeMap<String, (String, Option<String>, ClaimValue)>,
    out: &mut Vec<ResolvedDisclosure>,
) {
    if prefix.len() >= 32 {
        return;
    }
    for (idx, item) in items.iter().enumerate() {
        let mut elem_prefix = prefix.to_vec();
        elem_prefix.push(idx.to_string());
        match item {
            ClaimValue::Object(elem_obj) => {
                if elem_obj.len() == 1
                    && let Some(ClaimValue::String(digest)) = elem_obj.get("...")
                {
                    if let Some((encoded, None, val)) = by_digest.get(digest.as_str()) {
                        out.push(ResolvedDisclosure {
                            path_str: elem_prefix.join("."),
                            encoded: encoded.clone(),
                            value: val.clone(),
                            ancestors: ancestors.to_vec(),
                        });
                        let mut next_ancestors = ancestors.to_vec();
                        next_ancestors.push(encoded.clone());
                        match val {
                            ClaimValue::Object(child) => {
                                collect_resolved_disclosures(child, &elem_prefix, &next_ancestors, by_digest, out);
                            }
                            ClaimValue::Array(nested_items) => {
                                collect_resolved_array_disclosures(nested_items, &elem_prefix, &next_ancestors, by_digest, out);
                            }
                            _ => {}
                        }
                    }
                } else {
                    collect_resolved_disclosures(elem_obj, &elem_prefix, ancestors, by_digest, out);
                }
            }
            ClaimValue::Array(nested_items) => {
                collect_resolved_array_disclosures(nested_items, &elem_prefix, ancestors, by_digest, out);
            }
            _ => {}
        }
    }
}

fn inspect_sd_jwt_disclosures(
    raw_sd_jwt: &str,
) -> Result<(String, BTreeMap<String, ClaimValue>, Vec<String>, Vec<ResolvedDisclosure>), String> {
    let trimmed = raw_sd_jwt.trim();
    let parts: Vec<&str> = trimmed.split('~').collect();
    if parts.is_empty() || parts[0].is_empty() {
        return Err("missing issuer-signed JWT".to_string());
    }
    let issuer_jwt = parts[0].trim().to_string();
    let jwt_segs: Vec<&str> = issuer_jwt.split('.').collect();
    if jwt_segs.len() != 3 {
        return Err("issuer JWT must have 3 segments".to_string());
    }
    let payload_bytes =
        base64url_decode(jwt_segs[1]).ok_or_else(|| "invalid base64url in JWT payload".to_string())?;
    let payload_str =
        std::str::from_utf8(&payload_bytes).map_err(|_| "JWT payload is not UTF-8".to_string())?;
    let payload_val = ClaimValue::parse_json(payload_str)?;
    let payload_obj = payload_val
        .as_object()
        .ok_or_else(|| "JWT payload must be a JSON object".to_string())?
        .clone();

    if let Some(alg_val) = payload_obj.get("_sd_alg") {
        let alg = alg_val
            .as_str()
            .ok_or_else(|| "_sd_alg must be a string".to_string())?;
        if alg != "sha-256" {
            return Err(format!("unsupported _sd_alg '{alg}'"));
        }
    }

    let mut raw_disclosures = Vec::new();
    let mut by_digest: BTreeMap<String, (String, Option<String>, ClaimValue)> = BTreeMap::new();
    let trailing = &parts[1..];
    for (idx, part) in trailing.iter().enumerate() {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        // Skip trailing KB-JWT
        if idx == trailing.len() - 1 && p.contains('.') {
            continue;
        }
        let disc_bytes = base64url_decode(p)
            .ok_or_else(|| format!("invalid base64url in disclosure #{idx}"))?;
        let disc_str = std::str::from_utf8(&disc_bytes)
            .map_err(|_| format!("disclosure #{idx} is not UTF-8"))?;
        let disc_val = ClaimValue::parse_json(disc_str)?;
        let arr = disc_val
            .as_array()
            .ok_or_else(|| format!("disclosure #{idx} must be a JSON array"))?;
        let digest = base64url_encode(&sha256(p.as_bytes()));
        let entry = match arr.len() {
            3 => {
                let name = arr[1]
                    .as_str()
                    .ok_or_else(|| format!("disclosure #{idx} claim name must be a string"))?
                    .to_string();
                if name == "_sd" || name == "..." {
                    return Err(format!("forbidden claim name '{name}' in disclosure #{idx}"));
                }
                (p.to_string(), Some(name), arr[2].clone())
            }
            2 => (p.to_string(), None, arr[1].clone()),
            _ => return Err(format!("disclosure #{idx} must have 2 or 3 elements")),
        };
        if by_digest.contains_key(&digest) {
            return Err(format!("duplicate disclosure digest in disclosure #{idx}"));
        }
        raw_disclosures.push(p.to_string());
        by_digest.insert(digest, entry);
    }

    let mut resolved = Vec::new();
    collect_resolved_disclosures(&payload_obj, &[], &[], &by_digest, &mut resolved);
    Ok((issuer_jwt, payload_obj, raw_disclosures, resolved))
}

/// Lists selectively disclosable `(path_str, value)` entries in an existing compact `.sd-jwt`.
pub fn list_sd_jwt_disclosure_paths(raw_sd_jwt: &str) -> Result<Vec<(String, ClaimValue)>, String> {
    let (_, _, _, resolved) = inspect_sd_jwt_disclosures(raw_sd_jwt)?;
    Ok(resolved
        .into_iter()
        .map(|d| (d.path_str, d.value))
        .collect())
}

/// Result of preparing an existing `.sd-jwt` for key-binding signing by an external signer
/// (e.g. browser WebCrypto `SubtleCrypto.sign` with a non-extractable key).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedExternalSdJwtPresentation {
    pub sd_jwt_without_kb: String,
    pub disclosed_paths: Vec<String>,
    pub omitted_paths: Vec<String>,
    pub holder_cnf_matches: Option<bool>,
}

/// Filters an already-issued `.sd-jwt` to `selected_paths` without signing `kb+jwt`,
/// optionally checking whether `cnf.jwk` matches `holder_public_jwk`.
pub fn prepare_existing_sd_jwt_for_external_signer(
    raw_sd_jwt: &str,
    selected_paths: Option<&[String]>,
    holder_public_jwk: Option<&ClaimValue>,
) -> Result<PreparedExternalSdJwtPresentation, String> {
    let (issuer_jwt, payload_obj, raw_disclosures, resolved) =
        inspect_sd_jwt_disclosures(raw_sd_jwt)?;

    let holder_cnf_matches = holder_public_jwk.and_then(|expected| {
        let expected_obj = expected.as_object()?;
        let ex = expected_obj.get("x")?.as_str()?;
        let ey = expected_obj.get("y")?.as_str()?;
        let cnf_jwk = payload_obj
            .get("cnf")
            .and_then(ClaimValue::as_object)
            .and_then(|cnf| cnf.get("jwk"))
            .and_then(ClaimValue::as_object)?;
        let cx = cnf_jwk.get("x")?.as_str()?;
        let cy = cnf_jwk.get("y")?.as_str()?;
        Some(cx == ex && cy == ey)
    });

    let mut kept_encoded = std::collections::BTreeSet::<String>::new();
    let mut disclosed_paths = Vec::new();
    let mut omitted_paths = Vec::new();

    match selected_paths {
        None => {
            for r in &resolved {
                kept_encoded.insert(r.encoded.clone());
                for anc in &r.ancestors {
                    kept_encoded.insert(anc.clone());
                }
                disclosed_paths.push(r.path_str.clone());
            }
        }
        Some(wanted) => {
            for r in &resolved {
                if wanted.iter().any(|w| w == &r.path_str) {
                    kept_encoded.insert(r.encoded.clone());
                    for anc in &r.ancestors {
                        kept_encoded.insert(anc.clone());
                    }
                    disclosed_paths.push(r.path_str.clone());
                } else {
                    omitted_paths.push(r.path_str.clone());
                }
            }
        }
    }

    let mut sd_jwt_without_kb = format!("{issuer_jwt}~");
    for raw in &raw_disclosures {
        if kept_encoded.contains(raw) {
            sd_jwt_without_kb.push_str(raw);
            sd_jwt_without_kb.push('~');
        }
    }

    Ok(PreparedExternalSdJwtPresentation {
        sd_jwt_without_kb,
        disclosed_paths,
        omitted_paths,
        holder_cnf_matches,
    })
}

/// Re-presents an already-issued `.sd-jwt` by filtering its Disclosures to `selected_paths`
/// (preserving original Base64url Disclosure bytes so the Issuer signature and `_sd` digests remain intact)
/// and signing a fresh RFC 9901 §4.3 Key Binding JWT (`kb+jwt`) with `holder_key`.
pub fn present_existing_sd_jwt(
    raw_sd_jwt: &str,
    selected_paths: Option<&[String]>,
    aud: &str,
    nonce: &str,
    iat: i64,
    holder_key: &Es256KeyPair,
) -> Result<ExistingSdJwtPresentation, String> {
    let holder_jwk = holder_key.to_public_jwk();
    let prep = prepare_existing_sd_jwt_for_external_signer(
        raw_sd_jwt,
        selected_paths,
        Some(&holder_jwk),
    )?;
    let kb = issue_kb_jwt(&prep.sd_jwt_without_kb, aud, nonce, iat, holder_key);
    Ok(ExistingSdJwtPresentation {
        sd_jwt_without_kb: prep.sd_jwt_without_kb,
        kb,
        disclosed_paths: prep.disclosed_paths,
        omitted_paths: prep.omitted_paths,
        holder_cnf_matches: prep.holder_cnf_matches,
    })
}

/// Percent-encodes a string for `application/x-www-form-urlencoded` (RFC 3986 unreserved set).
pub fn percent_encode_form_component(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

fn extract_dcql_details(json: &str) -> (Vec<DcqlCredentialQuery>, Vec<DcqlCredentialSet>) {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json) else {
        return (Vec::new(), Vec::new());
    };
    let dcql = val.get("dcql_query").unwrap_or(&val);
    let mut credentials = Vec::new();
    if let Some(arr) = dcql.get("credentials").and_then(serde_json::Value::as_array) {
        for item in arr {
            let Some(id) = item
                .get("id")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let format = item
                .get("format")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let meta = item.get("meta");
            let doctype_value = meta
                .and_then(|m| m.get("doctype_value"))
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let vct_values = meta
                .and_then(|m| m.get("vct_values"))
                .and_then(serde_json::Value::as_array)
                .map(|xs| {
                    xs.iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let mut claims = Vec::new();
            if let Some(claim_arr) = item.get("claims").and_then(serde_json::Value::as_array) {
                for c in claim_arr {
                    if let Some(path_arr) = c.get("path").and_then(serde_json::Value::as_array) {
                        let segs: Vec<&str> = path_arr
                            .iter()
                            .filter_map(serde_json::Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .collect();
                        if !segs.is_empty() {
                            let joined = if format.as_deref() == Some("mso_mdoc") && segs.len() == 2 {
                                format!("{}.{}", segs[0], segs[1])
                            } else {
                                segs.join(".")
                            };
                            if !claims.contains(&joined) {
                                claims.push(joined);
                            }
                        }
                    }
                }
            }
            credentials.push(DcqlCredentialQuery {
                id: id.to_string(),
                format,
                doctype_value,
                vct_values,
                claims,
            });
        }
    }

    let mut credential_sets = Vec::new();
    if let Some(sets) = dcql
        .get("credential_sets")
        .and_then(serde_json::Value::as_array)
    {
        for set in sets {
            let Some(opts_arr) = set.get("options").and_then(serde_json::Value::as_array) else {
                continue;
            };
            let mut options = Vec::new();
            for opt in opts_arr {
                if let Some(ids) = opt.as_array() {
                    let parsed_ids: Vec<String> = ids
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                    if !parsed_ids.is_empty() {
                        options.push(parsed_ids);
                    }
                }
            }
            if !options.is_empty() {
                let required = set
                    .get("required")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(true);
                credential_sets.push(DcqlCredentialSet { options, required });
            }
        }
    }

    (credentials, credential_sets)
}

/// Stand-in `client_id` used when a request names no verifier. A key-binding JWT must never carry it as `aud`.
pub const PLACEHOLDER_VERIFIER_CLIENT_ID: &str = "https://verifier.example.com";

impl Oid4vpRequest {
    /// The verifier this presentation is for, i.e. the KB-JWT `aud`. Fails when the request names no real
    /// verifier (empty or the placeholder), so a VP is never minted for an audience nobody checks.
    pub fn presentation_audience(&self) -> Result<&str, String> {
        let aud = self.client_id.trim();
        if aud.is_empty() || aud == PLACEHOLDER_VERIFIER_CLIENT_ID {
            return Err(
                "提出先（OID4VP 要求の client_id）が指定されていないため、VP を作成できません。提出先の要求を読み込んでください。"
                    .to_string(),
            );
        }
        Ok(aud)
    }

    /// Parses an OID4VP Authorization Request from either:
    /// - an `openid4vp://?...` or `https://...?...` URL query string, or
    /// - a JSON object string containing `client_id`, `nonce`, and `dcql_query` / `presentation_definition`.
    pub fn parse(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed.starts_with('{') {
            return Self::parse_json(trimmed);
        }
        let query = if let Some((_, q)) = trimmed.split_once('?') {
            q
        } else if trimmed.contains('=') {
            trimmed
        } else {
            return None;
        };

        let mut client_id = None;
        let mut nonce = None;
        let mut response_uri = None;
        let mut response_mode = None;
        let mut state = None;
        let mut dcql_credential_id = None;
        let mut dcql_credentials = Vec::new();
        let mut dcql_credential_sets = Vec::new();
        let mut requested_claims = Vec::new();

        for pair in query.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (raw_k, raw_v) = pair.split_once('=').unwrap_or((pair, ""));
            let k = percent_decode(raw_k);
            let v = percent_decode(raw_v);
            match k.as_str() {
                "client_id" => client_id = Some(v),
                "nonce" => nonce = Some(v),
                "response_uri" | "redirect_uri" => {
                    if !v.is_empty() {
                        response_uri = Some(v);
                    }
                }
                "response_mode" => {
                    if !v.is_empty() {
                        response_mode = Some(v);
                    }
                }
                "state" => {
                    if !v.is_empty() {
                        state = Some(v);
                    }
                }
                "dcql_query" | "presentation_definition" => {
                    if k == "dcql_query" && dcql_credentials.is_empty() {
                        let (creds, sets) = extract_dcql_details(&v);
                        if dcql_credential_id.is_none() {
                            dcql_credential_id = creds.first().map(|c| c.id.clone());
                        }
                        dcql_credentials = creds;
                        dcql_credential_sets = sets;
                    }
                    for path in extract_requested_claim_paths_from_json(&v) {
                        if !requested_claims.contains(&path) {
                            requested_claims.push(path);
                        }
                    }
                }
                "claims" | "scope" => {
                    for item in v.split(|c: char| c == ',' || c.is_ascii_whitespace()) {
                        let norm = normalize_claim_path(item);
                        if !norm.is_empty()
                            && norm != "openid"
                            && !requested_claims.contains(&norm)
                        {
                            requested_claims.push(norm);
                        }
                    }
                }
                _ => {}
            }
        }

        if client_id.is_none()
            && nonce.is_none()
            && requested_claims.is_empty()
            && dcql_credentials.is_empty()
        {
            return None;
        }

        Some(Self {
            client_id: client_id.unwrap_or_else(|| PLACEHOLDER_VERIFIER_CLIENT_ID.to_string()),
            nonce: nonce.unwrap_or_else(|| "n-0S6_WzA2Mj".to_string()),
            response_uri,
            response_mode,
            state,
            dcql_credential_id,
            dcql_credentials,
            dcql_credential_sets,
            requested_claims,
        })
    }

    fn parse_json(json: &str) -> Option<Self> {
        let client_id = extract_json_string_field(json, "client_id")
            .unwrap_or_else(|| PLACEHOLDER_VERIFIER_CLIENT_ID.to_string());
        let nonce = extract_json_string_field(json, "nonce")
            .unwrap_or_else(|| "n-0S6_WzA2Mj".to_string());
        let response_uri = extract_json_string_field(json, "response_uri")
            .or_else(|| extract_json_string_field(json, "redirect_uri"));
        let response_mode = extract_json_string_field(json, "response_mode");
        let state = extract_json_string_field(json, "state");
        let (dcql_credentials, dcql_credential_sets) = extract_dcql_details(json);
        let dcql_credential_id = dcql_credentials.first().map(|c| c.id.clone());
        let requested_claims = extract_requested_claim_paths_from_json(json);

        if extract_json_string_field(json, "client_id").is_none()
            && extract_json_string_field(json, "nonce").is_none()
            && requested_claims.is_empty()
            && dcql_credentials.is_empty()
        {
            return None;
        }

        Some(Self {
            client_id,
            nonce,
            response_uri,
            response_mode,
            state,
            dcql_credential_id,
            dcql_credentials,
            dcql_credential_sets,
            requested_claims,
        })
    }

    /// Partitions a multi-credential DCQL request according to Pattern A (Split-Wallet Verifier
    /// Session Binding): official smartphone-loaded My Number Card queries (`org.iso.23220.1.jp.mnc`)
    /// are routed to the OS Wallet (Apple Wallet / Google Wallet) without ever persisting a copy in
    /// Docs, while all remaining queries are fulfilled locally by Docs.
    pub fn partition_for_split_wallet(&self) -> SplitWalletPartition<'_> {
        let mut external_os_wallet = Vec::new();
        let mut local_docs_wallet = Vec::new();
        for query in &self.dcql_credentials {
            if query.is_official_mobile_mynumber() {
                external_os_wallet.push(query);
            } else {
                local_docs_wallet.push(query);
            }
        }
        SplitWalletPartition {
            external_os_wallet,
            local_docs_wallet,
        }
    }

    /// Builds an `application/x-www-form-urlencoded` body for OpenID4VP `response_mode=direct_post`.
    /// When `dcql_credential_id` is present, wraps `vp_token` as an OpenID4VP 1.0 JSON object
    /// `{"<credential_id>":["<vp_token>"]}`; otherwise encodes the raw `vp_token` string.
    pub fn build_direct_post_body(&self, vp_token: &str) -> String {
        let vp_value = if let Some(cred_id) = &self.dcql_credential_id {
            serde_json::json!({ cred_id: [vp_token] }).to_string()
        } else {
            vp_token.to_string()
        };
        let mut body = format!("vp_token={}", percent_encode_form_component(&vp_value));
        if let Some(state) = self.state.as_deref().filter(|s| !s.is_empty()) {
            body.push_str("&state=");
            body.push_str(&percent_encode_form_component(state));
        }
        body
    }

    /// Builds an OpenID4VP 1.0 multi-credential `application/x-www-form-urlencoded` `direct_post` body
    /// bundling multiple presentations keyed by their DCQL credential query IDs:
    /// `vp_token={"<id1>":["<tok1>"],"<id2>":["<tok2>"]}&state=...`.
    pub fn build_multi_credential_direct_post_body(
        &self,
        presentations: &std::collections::BTreeMap<String, Vec<String>>,
    ) -> Result<String, String> {
        if presentations.is_empty() {
            return Err("Multi-credential vp_token must contain at least one credential".into());
        }
        for (id, tokens) in presentations {
            let trimmed = id.trim();
            if trimmed.is_empty()
                || !trimmed
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            {
                return Err(format!("Invalid DCQL credential id: {id}"));
            }
            if !self.dcql_credentials.is_empty()
                && !self.dcql_credentials.iter().any(|q| q.id == trimmed)
            {
                return Err(format!(
                    "Presentation credential id '{trimmed}' is not present in dcql_query"
                ));
            }
            if tokens.is_empty() || tokens.iter().any(|t| t.trim().is_empty()) {
                return Err(format!(
                    "Presentation list for credential id '{trimmed}' must be non-empty"
                ));
            }
        }
        let vp_value = serde_json::to_string(presentations)
            .map_err(|e| format!("Failed to serialize multi-credential vp_token: {e}"))?;
        let mut body = format!("vp_token={}", percent_encode_form_component(&vp_value));
        if let Some(state) = self.state.as_deref().filter(|s| !s.is_empty()) {
            body.push_str("&state=");
            body.push_str(&percent_encode_form_component(state));
        }
        Ok(body)
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Extracts canonical dot-separated claim paths from DCQL (`"path": ["address", "region"]`)
/// and DIF Presentation Exchange (`"path": ["$.address.region"]`) JSON structures.
fn extract_requested_claim_paths_from_json(json: &str) -> Vec<String> {
    let mut results = Vec::new();
    let pattern = "\"path\"";
    let mut search_from = 0;
    while let Some(pos) = json[search_from..].find(pattern) {
        let after_key = search_from + pos + pattern.len();
        let rest = json[after_key..].trim_start();
        if let Some(after_colon) = rest.strip_prefix(':') {
            let val_rest = after_colon.trim_start();
            if let Some(inside_arr) = val_rest.strip_prefix('[')
                && let Some((strings, consumed)) = parse_json_string_array_prefix(inside_arr)
            {
                if strings.iter().any(|s| s.starts_with('$')) {
                    // DIF Presentation Exchange JSONPath array: e.g. ["$.address.region", "$.given_name"]
                    for jp in strings {
                        let norm = normalize_claim_path(&jp);
                        if !norm.is_empty() && !results.contains(&norm) {
                            results.push(norm);
                        }
                    }
                } else if !strings.is_empty() {
                    // DCQL claim path array: e.g. ["address", "region"] -> "address.region"
                    let joined: Vec<String> = strings
                        .into_iter()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if !joined.is_empty() {
                        let path_str = joined.join(".");
                        if !results.contains(&path_str) {
                            results.push(path_str);
                        }
                    }
                }
                search_from = after_key + (json[after_key..].len() - inside_arr.len()) + consumed;
                continue;
            }
        }
        search_from = after_key;
    }
    results
}

fn parse_json_string_array_prefix(s: &str) -> Option<(Vec<String>, usize)> {
    let mut items = Vec::new();
    let mut chars = s.char_indices().peekable();
    while let Some(&(idx, ch)) = chars.peek() {
        if ch.is_ascii_whitespace() || ch == ',' {
            chars.next();
            continue;
        }
        if ch == ']' {
            chars.next();
            return Some((items, idx + 1));
        }
        if ch == '"' {
            chars.next();
            let mut val = String::new();
            let mut closed = false;
            while let Some((_, c)) = chars.next() {
                if c == '"' {
                    closed = true;
                    break;
                } else if c == '\\' {
                    if let Some((_, esc)) = chars.next() {
                        val.push(esc);
                    }
                } else {
                    val.push(c);
                }
            }
            if !closed {
                return None;
            }
            items.push(val);
            continue;
        }
        // Non-string element (e.g. null/int index in array path); skip token until ',' or ']'
        while let Some(&(_, c)) = chars.peek() {
            if c == ',' || c == ']' {
                break;
            }
            chars.next();
        }
    }
    None
}

fn normalize_claim_path(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if let Some(rest) = s.strip_prefix("$.") {
        s = rest.to_string();
    } else if let Some(rest) = s.strip_prefix('$') {
        s = rest.to_string();
    }
    // Convert bracket notation `$['address']['region']` -> `address.region`
    s = s.replace("']['", ".").replace("[\"", ".").replace("\"]", "").replace("['", ".").replace("']", "");
    s.split('.')
        .map(str::trim)
        .filter(|seg| !seg.is_empty())
        .collect::<Vec<_>>()
        .join(".")
}
