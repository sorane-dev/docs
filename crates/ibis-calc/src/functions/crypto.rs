// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Cryptographic & Digital Credential helper functions (`SORANE.SHA256`, `SORANE.B64URL*`,
//! `SORANE.JWKTHUMBPRINT`, `SORANE.SDDIGEST`).

use super::err;
use crate::eval::{Ctx, Value, to_number, to_text};
use crate::formula::Expr;
use crate::value::CellError;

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

fn sha256(data: &[u8]) -> [u8; 32] {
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
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(SHA256_K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(temp1);
            d = c; c = b; b = a; a = temp1.wrapping_add(temp2);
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

const B64U: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn b64url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 4).div_ceil(3));
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64U[((n >> 18) & 0x3F) as usize] as char);
        out.push(B64U[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64U[((n >> 6) & 0x3F) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(B64U[(n & 0x3F) as usize] as char);
        }
    }
    out
}

fn b64url_decode(input: &str) -> Option<Vec<u8>> {
    let trimmed = input.trim().trim_end_matches('=');
    let mut out = Vec::with_capacity((trimmed.len() * 3) / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in trimmed.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

fn to_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

fn from_hex(hex: &str) -> Option<Vec<u8>> {
    let cleaned: String = hex.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if cleaned.len() % 2 != 0 {
        return None;
    }
    let bytes = cleaned.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16)? as u8;
        let lo = (pair[1] as char).to_digit(16)? as u8;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        k_block[..32].copy_from_slice(&sha256(key));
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

    let mut outer = Vec::with_capacity(64 + 32);
    outer.extend_from_slice(&opad);
    outer.extend_from_slice(&inner_hash);
    sha256(&outer)
}

/// `SORANE.SHA256(text, [format])` — computes SHA-256 (`"hex"` default, or `"b64u"`).
pub(crate) fn sorane_sha256(ctx: &mut Ctx<'_>, args: &[Expr]) -> Value {
    if args.is_empty() || args.len() > 2 {
        return err(CellError::Value);
    }
    let v0 = ctx.eval(&args[0]);
    let Ok(text) = to_text(&v0) else {
        return err(CellError::Value);
    };
    let fmt = if args.len() == 2 {
        let v1 = ctx.eval(&args[1]);
        match to_text(&v1) {
            Ok(s) => s.trim().to_ascii_lowercase(),
            Err(_) => return err(CellError::Value),
        }
    } else {
        "hex".to_string()
    };
    let digest = sha256(text.as_bytes());
    match fmt.as_str() {
        "" | "hex" => Value::Text(to_hex_lower(&digest)),
        "b64u" | "base64url" => Value::Text(b64url_encode(&digest)),
        _ => err(CellError::Value),
    }
}

/// `SORANE.B64URLENCODE(text)` — encodes UTF-8 text as unpadded Base64url.
pub(crate) fn sorane_b64url_encode(ctx: &mut Ctx<'_>, args: &[Expr]) -> Value {
    if args.len() != 1 {
        return err(CellError::Value);
    }
    let v0 = ctx.eval(&args[0]);
    let Ok(text) = to_text(&v0) else {
        return err(CellError::Value);
    };
    Value::Text(b64url_encode(text.as_bytes()))
}

/// `SORANE.B64URLDECODE(b64url)` — decodes Base64url to UTF-8 text.
pub(crate) fn sorane_b64url_decode(ctx: &mut Ctx<'_>, args: &[Expr]) -> Value {
    if args.len() != 1 {
        return err(CellError::Value);
    }
    let v0 = ctx.eval(&args[0]);
    let Ok(raw) = to_text(&v0) else {
        return err(CellError::Value);
    };
    let Some(bytes) = b64url_decode(&raw) else {
        return err(CellError::Value);
    };
    match String::from_utf8(bytes) {
        Ok(s) => Value::Text(s),
        Err(e) => Value::Text(String::from_utf8_lossy(e.as_bytes()).into_owned()),
    }
}

/// `SORANE.SDDIGEST(disclosure_b64u)` — computes RFC 9901 SD-JWT `_sd` digest (`base64url(sha256(disclosure))`).
pub(crate) fn sorane_sd_digest(ctx: &mut Ctx<'_>, args: &[Expr]) -> Value {
    if args.len() != 1 {
        return err(CellError::Value);
    }
    let v0 = ctx.eval(&args[0]);
    let Ok(disclosure) = to_text(&v0) else {
        return err(CellError::Value);
    };
    let digest = sha256(disclosure.trim().as_bytes());
    Value::Text(b64url_encode(&digest))
}

/// `SORANE.JWKTHUMBPRINT(jwk_json, [len])` — computes RFC 7638 SHA-256 JWK Thumbprint (EC or RSA).
pub(crate) fn sorane_jwk_thumbprint(ctx: &mut Ctx<'_>, args: &[Expr]) -> Value {
    if args.is_empty() || args.len() > 2 {
        return err(CellError::Value);
    }
    let v0 = ctx.eval(&args[0]);
    let Ok(raw_jwk) = to_text(&v0) else {
        return err(CellError::Value);
    };
    let trunc_len = if args.len() == 2 {
        let v = ctx.eval(&args[1]);
        let n = to_number(&v, ctx.date1904()).unwrap_or(0.0);
        if n <= 0.0 || !n.is_finite() {
            return err(CellError::Num);
        }
        Some(n as usize)
    } else {
        None
    };

    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw_jwk) else {
        return err(CellError::Value);
    };
    let Some(obj) = parsed.as_object() else {
        return err(CellError::Value);
    };
    let kty = obj.get("kty").and_then(|v| v.as_str()).unwrap_or("");
    let canonical = match kty {
        "EC" => {
            let Some(crv) = obj.get("crv").and_then(|v| v.as_str()) else {
                return err(CellError::Value);
            };
            let Some(x) = obj.get("x").and_then(|v| v.as_str()) else {
                return err(CellError::Value);
            };
            let Some(y) = obj.get("y").and_then(|v| v.as_str()) else {
                return err(CellError::Value);
            };
            serde_json::json!({ "crv": crv, "kty": "EC", "x": x, "y": y }).to_string()
        }
        "RSA" => {
            let Some(e) = obj.get("e").and_then(|v| v.as_str()) else {
                return err(CellError::Value);
            };
            let Some(n) = obj.get("n").and_then(|v| v.as_str()) else {
                return err(CellError::Value);
            };
            serde_json::json!({ "e": e, "kty": "RSA", "n": n }).to_string()
        }
        "OKP" => {
            let Some(crv) = obj.get("crv").and_then(|v| v.as_str()) else {
                return err(CellError::Value);
            };
            let Some(x) = obj.get("x").and_then(|v| v.as_str()) else {
                return err(CellError::Value);
            };
            serde_json::json!({ "crv": crv, "kty": "OKP", "x": x }).to_string()
        }
        _ => return err(CellError::Value),
    };

    let mut tp = b64url_encode(&sha256(canonical.as_bytes()));
    if let Some(len) = trunc_len {
        tp.truncate(len);
    }
    Value::Text(tp)
}

/// `SORANE.HMACSHA256(key, text, [format])` — computes HMAC-SHA256 (`"hex"` default, or `"b64u"`).
pub(crate) fn sorane_hmac_sha256(ctx: &mut Ctx<'_>, args: &[Expr]) -> Value {
    if args.len() < 2 || args.len() > 3 {
        return err(CellError::Value);
    }
    let v0 = ctx.eval(&args[0]);
    let v1 = ctx.eval(&args[1]);
    let (Ok(key), Ok(text)) = (to_text(&v0), to_text(&v1)) else {
        return err(CellError::Value);
    };
    let fmt = if args.len() == 3 {
        let v2 = ctx.eval(&args[2]);
        match to_text(&v2) {
            Ok(s) => s.trim().to_ascii_lowercase(),
            Err(_) => return err(CellError::Value),
        }
    } else {
        "hex".to_string()
    };
    let mac = hmac_sha256(key.as_bytes(), text.as_bytes());
    match fmt.as_str() {
        "" | "hex" => Value::Text(to_hex_lower(&mac)),
        "b64u" | "base64url" => Value::Text(b64url_encode(&mac)),
        _ => err(CellError::Value),
    }
}

/// `SORANE.JWTDECODE(jwt, [part])` — extracts JWT/SD-JWT header (`0`), payload (`1`, default), or signature (`2`).
pub(crate) fn sorane_jwt_decode(ctx: &mut Ctx<'_>, args: &[Expr]) -> Value {
    if args.is_empty() || args.len() > 2 {
        return err(CellError::Value);
    }
    let v0 = ctx.eval(&args[0]);
    let Ok(raw) = to_text(&v0) else {
        return err(CellError::Value);
    };
    let part_idx = if args.len() == 2 {
        let v1 = ctx.eval(&args[1]);
        to_number(&v1, ctx.date1904()).unwrap_or(1.0) as i64
    } else {
        1
    };
    let jwt = raw.trim().split('~').next().unwrap_or("");
    let segs: Vec<&str> = jwt.split('.').collect();
    if segs.len() < 2 {
        return err(CellError::Value);
    }
    match part_idx {
        0 | 1 => {
            let Some(bytes) = b64url_decode(segs[part_idx as usize]) else {
                return err(CellError::Value);
            };
            Value::Text(String::from_utf8_lossy(&bytes).into_owned())
        }
        2 => Value::Text(segs.get(2).copied().unwrap_or("").to_string()),
        _ => err(CellError::Value),
    }
}

/// `SORANE.MRZCHECKDIGIT(field)` — computes ICAO 9303 MRZ check digit (`0`-`9`, weights 7-3-1).
pub(crate) fn sorane_mrz_check_digit(ctx: &mut Ctx<'_>, args: &[Expr]) -> Value {
    if args.len() != 1 {
        return err(CellError::Value);
    }
    let v0 = ctx.eval(&args[0]);
    let Ok(field) = to_text(&v0) else {
        return err(CellError::Value);
    };
    let weights = [7u32, 3, 1];
    let sum: u32 = field
        .trim()
        .to_ascii_uppercase()
        .bytes()
        .enumerate()
        .map(|(i, b)| {
            let v = match b {
                b'0'..=b'9' => (b - b'0') as u32,
                b'A'..=b'Z' => (b - b'A' + 10) as u32,
                _ => 0,
            };
            v * weights[i % 3]
        })
        .sum();
    Value::Text(((b'0' + (sum % 10) as u8) as char).to_string())
}

/// `SORANE.HEXENCODE(text)` — encodes UTF-8 text as lowercase hex.
pub(crate) fn sorane_hex_encode(ctx: &mut Ctx<'_>, args: &[Expr]) -> Value {
    if args.len() != 1 {
        return err(CellError::Value);
    }
    let v0 = ctx.eval(&args[0]);
    let Ok(text) = to_text(&v0) else {
        return err(CellError::Value);
    };
    Value::Text(to_hex_lower(text.as_bytes()))
}

/// `SORANE.HEXDECODE(hex)` — decodes hex string to UTF-8 text.
pub(crate) fn sorane_hex_decode(ctx: &mut Ctx<'_>, args: &[Expr]) -> Value {
    if args.len() != 1 {
        return err(CellError::Value);
    }
    let v0 = ctx.eval(&args[0]);
    let Ok(hex) = to_text(&v0) else {
        return err(CellError::Value);
    };
    let Some(bytes) = from_hex(&hex) else {
        return err(CellError::Value);
    };
    Value::Text(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_and_b64url_and_jwk_thumbprint_work() {
        assert_eq!(
            to_hex_lower(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let enc = b64url_encode(b"hello world");
        assert_eq!(enc, "aGVsbG8gd29ybGQ");
        assert_eq!(b64url_decode(&enc).as_deref(), Some(b"hello world".as_slice()));
    }
}
