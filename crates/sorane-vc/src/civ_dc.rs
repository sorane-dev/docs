// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! My Number Card (JPKI / Card-AP / Surface-AP) SD-JWT VC claim modeling,
//! Passkey + Holder key binding proof (`sd.holder_binding_proof`), and pure-Rust
//! RSA PKCS#1 v1.5 (SHA-256) verification.

use std::collections::{BTreeMap, BTreeSet};

use ibis_doc_model::model::SlideId;
use crate::sd_jwt::{
    Es256KeyPair, SdJwtOptions, SdJwtOutput, base64url_decode, base64url_encode, issue_sd_jwt,
    sha256,
};
use crate::sd_jwt_binding::{BindingSource, BoundClaim, ClaimValue, SheetClaimBindings};
use crate::sd_jwt_import::{ParsedClaim, ParsedCredential};
use crate::sd_jwt_mdoc::{MdocOptions, MdocOutput, issue_mdoc};

/// Default Verifiable Credential Type (`vct`) URI for My Number Card SD-JWT VCs.
pub const MYNUMBER_VC_DEFAULT_VCT: &str = "urn:jp:go:digital:mynumber-card:v1";

/// Default Verifiable Credential Type (`vct`) URI for Japanese Driver's License SD-JWT VCs.
pub const DRIVERS_LICENSE_VC_DEFAULT_VCT: &str = "urn:jp:go:npa:drivers-license:v1";

/// Default Verifiable Credential Type (`vct`) URI for ICAO 9303 ePassport SD-JWT VCs.
pub const PASSPORT_VC_DEFAULT_VCT: &str = "urn:icao:9303:epassport:v1";

/// Default mDOC `docType` / `nameSpace` for My Number Card identity evidence.
pub const MYNUMBER_MDOC_DOCTYPE: &str = "jp.go.digital.mynumber.1";
pub const MYNUMBER_MDOC_NAMESPACE: &str = "jp.go.digital.mynumber.1";

/// Official ISO/IEC 23220 mDOC `docType` / `nameSpace` for Japan smartphone-loaded
/// My Number Card (カード代替電磁的記録 in Apple Wallet / Google Wallet).
pub const MYNUMBER_OFFICIAL_MDOC_DOCTYPE: &str = "org.iso.23220.1.jp.mnc";
pub const MYNUMBER_OFFICIAL_MDOC_NAMESPACE: &str = "org.iso.23220.1.jp";

/// Default mDOC `docType` / `nameSpace` for Japanese Driver's License identity evidence.
pub const DRIVERS_LICENSE_MDOC_DOCTYPE: &str = "org.iso.18013.5.1.mDL";
pub const DRIVERS_LICENSE_MDOC_NAMESPACE: &str = "jp.go.npa.drivers_license.1";

/// Default mDOC `docType` / `nameSpace` for ICAO 9303 ePassport identity evidence.
pub const PASSPORT_MDOC_DOCTYPE: &str = "org.icao.9303.1.mrtd";
pub const PASSPORT_MDOC_NAMESPACE: &str = "org.icao.9303.1";

/// Purpose tag embedded in the JPKI-signed Passkey + Holder binding payload
/// to prevent cross-protocol signing-oracle misuse.
pub const HOLDER_PASSKEY_BINDING_PURPOSE: &str = "jpki-holder-passkey-binding";

/// ASN.1 DER DigestInfo prefix for SHA-256 (PKCS#1 v1.5, 19 bytes).
pub const SHA256_DIGEST_INFO_PREFIX: [u8; 19] = [
    0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05,
    0x00, 0x04, 0x20,
];

/// Builds the 51-byte ASN.1 DER `DigestInfo` for `sha256(message)` ready for
/// JPKI-AP `COMPUTE DIGITAL SIGNATURE` (`80 2A 00 80`).
pub fn sha256_digest_info(message: &[u8]) -> Vec<u8> {
    let hash = sha256(message);
    let mut out = Vec::with_capacity(SHA256_DIGEST_INFO_PREFIX.len() + 32);
    out.extend_from_slice(&SHA256_DIGEST_INFO_PREFIX);
    out.extend_from_slice(&hash);
    out
}

// ---------------------------------------------------------------------------
// Minimal Pure-Rust BigUint & RSA PKCS#1 v1.5 (SHA-256) Verification
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
struct BigUint {
    /// Little-endian 32-bit limbs.
    limbs: Vec<u32>,
}

impl BigUint {
    fn from_be_bytes(bytes: &[u8]) -> Self {
        let mut trimmed = bytes;
        while let Some(&0) = trimmed.first() {
            trimmed = &trimmed[1..];
        }
        if trimmed.is_empty() {
            return Self { limbs: vec![0] };
        }
        let mut limbs = Vec::with_capacity(trimmed.len().div_ceil(4));
        let mut i = trimmed.len();
        while i > 0 {
            let start = i.saturating_sub(4);
            let mut word = 0u32;
            for &b in &trimmed[start..i] {
                word = (word << 8) | (b as u32);
            }
            limbs.push(word);
            i = start;
        }
        let mut out = Self { limbs };
        out.trim();
        out
    }

    fn to_be_bytes_padded(&self, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        for (idx, &limb) in self.limbs.iter().enumerate() {
            let bytes = limb.to_be_bytes();
            let base = len.checked_sub((idx + 1) * 4);
            for j in 0..4 {
                let pos = match base {
                    Some(b) => b + j,
                    None => {
                        let offset = ((idx + 1) * 4) - len;
                        if j < offset {
                            continue;
                        }
                        j - offset
                    }
                };
                if pos < len {
                    out[pos] = bytes[j];
                }
            }
        }
        out
    }

    fn trim(&mut self) {
        while self.limbs.len() > 1 && *self.limbs.last().unwrap_or(&0) == 0 {
            self.limbs.pop();
        }
    }

    fn is_zero(&self) -> bool {
        self.limbs.iter().all(|&l| l == 0)
    }

    fn cmp_val(&self, other: &Self) -> std::cmp::Ordering {
        let a_len = self.limbs.len();
        let b_len = other.limbs.len();
        let max_len = a_len.max(b_len);
        for i in (0..max_len).rev() {
            let a = self.limbs.get(i).copied().unwrap_or(0);
            let b = other.limbs.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                std::cmp::Ordering::Equal => continue,
                ord => return ord,
            }
        }
        std::cmp::Ordering::Equal
    }

    fn sub_assign(&mut self, other: &Self) {
        let mut borrow: i64 = 0;
        for i in 0..self.limbs.len() {
            let a = self.limbs[i] as i64;
            let b = other.limbs.get(i).copied().unwrap_or(0) as i64;
            let mut diff = a - b - borrow;
            if diff < 0 {
                diff += 1i64 << 32;
                borrow = 1;
            } else {
                borrow = 0;
            }
            self.limbs[i] = diff as u32;
        }
        self.trim();
    }

    fn shl1_add_bit(&mut self, bit: u32) {
        let mut carry = bit & 1;
        for limb in &mut self.limbs {
            let next_carry = *limb >> 31;
            *limb = (*limb << 1) | carry;
            carry = next_carry;
        }
        if carry != 0 {
            self.limbs.push(carry);
        }
        self.trim();
    }

    fn bit_len(&self) -> usize {
        if self.is_zero() {
            return 0;
        }
        let top = *self.limbs.last().unwrap_or(&0);
        (self.limbs.len() - 1) * 32 + (32 - top.leading_zeros() as usize)
    }

    fn get_bit(&self, bit_idx: usize) -> u32 {
        let limb_idx = bit_idx / 32;
        let bit_in_limb = bit_idx % 32;
        (self.limbs.get(limb_idx).copied().unwrap_or(0) >> bit_in_limb) & 1
    }

    fn rem(&self, modulus: &Self) -> Self {
        if self.cmp_val(modulus) == std::cmp::Ordering::Less {
            return self.clone();
        }
        let mut r = Self { limbs: vec![0] };
        let bits = self.bit_len();
        for i in (0..bits).rev() {
            r.shl1_add_bit(self.get_bit(i));
            if r.cmp_val(modulus) != std::cmp::Ordering::Less {
                r.sub_assign(modulus);
            }
        }
        r
    }

    fn mul(&self, other: &Self) -> Self {
        if self.is_zero() || other.is_zero() {
            return Self { limbs: vec![0] };
        }
        let mut out = vec![0u32; self.limbs.len() + other.limbs.len()];
        for (i, &a) in self.limbs.iter().enumerate() {
            let mut carry = 0u64;
            for (j, &b) in other.limbs.iter().enumerate() {
                let prod = (a as u64) * (b as u64) + (out[i + j] as u64) + carry;
                out[i + j] = prod as u32;
                carry = prod >> 32;
            }
            if carry != 0 {
                out[i + other.limbs.len()] = (out[i + other.limbs.len()] as u64 + carry) as u32;
            }
        }
        let mut res = Self { limbs: out };
        res.trim();
        res
    }

    fn modpow(&self, exp: &Self, modulus: &Self) -> Self {
        let mut base = self.rem(modulus);
        let mut result = Self { limbs: vec![1] }.rem(modulus);
        let bits = exp.bit_len();
        for i in 0..bits {
            if exp.get_bit(i) == 1 {
                result = result.mul(&base).rem(modulus);
            }
            if i + 1 < bits {
                base = base.mul(&base).rem(modulus);
            }
        }
        result
    }
}

/// Largest RSA modulus accepted, in bits. The key comes from a certificate read from a card
/// chip or a file, and the schoolbook arithmetic below grows with its size.
const MAX_RSA_MODULUS_BITS: usize = 4096;
/// Largest public exponent accepted, in bits (65537 is 17 bits). A huge exponent read from
/// a certificate would otherwise make one verification run for hours.
const MAX_RSA_EXPONENT_BITS: usize = 32;

/// Verifies an RSA PKCS#1 v1.5 SHA-256 signature using raw big-endian `modulus` and `exponent`.
pub fn verify_rsa_pkcs1v15_sha256(
    modulus_be: &[u8],
    exponent_be: &[u8],
    message: &[u8],
    signature_be: &[u8],
) -> Result<bool, String> {
    let n = BigUint::from_be_bytes(modulus_be);
    let e = BigUint::from_be_bytes(exponent_be);
    if n.is_zero() || e.is_zero() {
        return Err("RSA modulus or exponent is zero".into());
    }
    if n.bit_len() > MAX_RSA_MODULUS_BITS {
        return Err(format!("RSA modulus of {} bits exceeds {MAX_RSA_MODULUS_BITS}", n.bit_len()));
    }
    if e.bit_len() > MAX_RSA_EXPONENT_BITS {
        return Err(format!("RSA exponent of {} bits exceeds {MAX_RSA_EXPONENT_BITS}", e.bit_len()));
    }
    // e = 1 makes every encoded message its own signature, and an even e is no RSA key.
    if e.bit_len() < 2 || e.get_bit(0) == 0 {
        return Err("RSA exponent is not an odd number greater than 1".into());
    }
    let k = n.bit_len().div_ceil(8);
    if k < 64 || signature_be.len() != k {
        return Err(format!(
            "RSA signature length {} does not match modulus byte length {}",
            signature_be.len(),
            k
        ));
    }
    let s = BigUint::from_be_bytes(signature_be);
    if s.cmp_val(&n) != std::cmp::Ordering::Less {
        return Ok(false);
    }
    let m = s.modpow(&e, &n);
    let em = m.to_be_bytes_padded(k);

    let digest_info = sha256_digest_info(message);
    if em.len() < digest_info.len() + 11 {
        return Ok(false);
    }
    if em[0] != 0x00 || em[1] != 0x01 {
        return Ok(false);
    }
    let ps_end = em.len() - digest_info.len() - 1;
    if ps_end < 10 {
        return Ok(false);
    }
    if !em[2..ps_end].iter().all(|&b| b == 0xFF) {
        return Ok(false);
    }
    if em[ps_end] != 0x00 {
        return Ok(false);
    }
    Ok(em[ps_end + 1..] == digest_info[..])
}

/// Builds a canonical RSA public JWK (`{"e":"...","kty":"RSA","n":"..."}`).
pub fn rsa_public_jwk(modulus_be: &[u8], exponent_be: &[u8]) -> ClaimValue {
    let mut trimmed_n = modulus_be;
    while trimmed_n.len() > 1 && trimmed_n[0] == 0 {
        trimmed_n = &trimmed_n[1..];
    }
    let mut trimmed_e = exponent_be;
    while trimmed_e.len() > 1 && trimmed_e[0] == 0 {
        trimmed_e = &trimmed_e[1..];
    }
    let mut map = BTreeMap::new();
    map.insert("e".into(), ClaimValue::String(base64url_encode(trimmed_e)));
    map.insert("kty".into(), ClaimValue::String("RSA".into()));
    map.insert("n".into(), ClaimValue::String(base64url_encode(trimmed_n)));
    ClaimValue::Object(map)
}

// ---------------------------------------------------------------------------
// Minimal ASN.1 DER Parser for X.509 RSA SubjectPublicKeyInfo
// ---------------------------------------------------------------------------

struct DerElement<'a> {
    tag: u8,
    content: &'a [u8],
    rest: &'a [u8],
}

fn read_der_element(input: &[u8]) -> Result<DerElement<'_>, String> {
    if input.len() < 2 {
        return Err("DER truncated".into());
    }
    let tag = input[0];
    let len_byte = input[1];
    let (len, hdr_len) = if (len_byte & 0x80) == 0 {
        (len_byte as usize, 2usize)
    } else {
        let num_bytes = (len_byte & 0x7F) as usize;
        if num_bytes == 0 || num_bytes > 4 || input.len() < 2 + num_bytes {
            return Err("DER invalid length".into());
        }
        let mut len = 0usize;
        for &b in &input[2..2 + num_bytes] {
            len = (len << 8) | (b as usize);
        }
        (len, 2 + num_bytes)
    };
    // `hdr_len + len` can overflow a 32-bit usize (wasm32) with a 4-byte length.
    let end = hdr_len
        .checked_add(len)
        .filter(|&end| end <= input.len())
        .ok_or_else(|| "DER element exceeds buffer".to_string())?;
    Ok(DerElement {
        tag,
        content: &input[hdr_len..end],
        rest: &input[end..],
    })
}

fn expect_der_tag<'a>(input: &'a [u8], expected_tag: u8) -> Result<DerElement<'a>, String> {
    let el = read_der_element(input)?;
    if el.tag != expected_tag {
        return Err(format!(
            "DER expected tag 0x{expected_tag:02x}, got 0x{:02x}",
            el.tag
        ));
    }
    Ok(el)
}

fn strip_asn1_integer_sign_byte(bytes: &[u8]) -> &[u8] {
    if bytes.len() > 1 && bytes[0] == 0x00 {
        &bytes[1..]
    } else {
        bytes
    }
}

/// Extracts `(modulus_be, exponent_be)` from a DER-encoded X.509 certificate's
/// RSA `SubjectPublicKeyInfo`.
pub fn extract_rsa_pubkey_from_x509_der(cert_der: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    let cert_seq = expect_der_tag(cert_der, 0x30)?;
    let tbs_seq = expect_der_tag(cert_seq.content, 0x30)?;
    let mut cursor = tbs_seq.content;

    // Optional explicit [0] version
    if !cursor.is_empty() && cursor[0] == 0xA0 {
        cursor = read_der_element(cursor)?.rest;
    }
    // serialNumber, signature, issuer, validity, subject (5 elements)
    for _ in 0..5 {
        cursor = read_der_element(cursor)?.rest;
    }
    // subjectPublicKeyInfo SEQUENCE
    let spki = expect_der_tag(cursor, 0x30)?;
    // algorithm SEQUENCE
    let alg = expect_der_tag(spki.content, 0x30)?;
    // subjectPublicKey BIT STRING
    let bit_str = expect_der_tag(alg.rest, 0x03)?;
    if bit_str.content.is_empty() || bit_str.content[0] != 0x00 {
        return Err("Invalid BIT STRING padding in SubjectPublicKeyInfo".into());
    }
    let rsa_pub_seq = expect_der_tag(&bit_str.content[1..], 0x30)?;
    let modulus_el = expect_der_tag(rsa_pub_seq.content, 0x02)?;
    let exp_el = expect_der_tag(modulus_el.rest, 0x02)?;

    let modulus = strip_asn1_integer_sign_byte(modulus_el.content).to_vec();
    let exponent = strip_asn1_integer_sign_byte(exp_el.content).to_vec();
    Ok((modulus, exponent))
}

// ---------------------------------------------------------------------------
// Passkey + Holder Binding Proof (signed by JPKI Sign Cert)
// ---------------------------------------------------------------------------

/// Canonical payload signed by the My Number Card's JPKI Signature Certificate
/// (`JPKI-AP` EF `001A`/`0017`) to prove possession of both the SD-JWT Holder key
/// (`cnf.jwk`) and the user's Passkey (WebAuthn credential).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HolderPasskeyBindingPayload {
    pub purpose: String,
    pub holder_jwk_thumbprint: String,
    pub passkey_rp_id: String,
    pub passkey_credential_id_b64u: String,
    pub passkey_public_jwk: ClaimValue,
    pub issued_at: i64,
    pub nonce: String,
}

impl HolderPasskeyBindingPayload {
    pub fn new(
        holder_jwk: &ClaimValue,
        passkey_rp_id: impl Into<String>,
        passkey_credential_id_b64u: impl Into<String>,
        passkey_public_jwk: ClaimValue,
        issued_at: i64,
        nonce: impl Into<String>,
    ) -> Result<Self, String> {
        let holder_jwk_thumbprint = compute_p256_jwk_thumbprint(holder_jwk)?;
        Ok(Self {
            purpose: HOLDER_PASSKEY_BINDING_PURPOSE.to_string(),
            holder_jwk_thumbprint,
            passkey_rp_id: passkey_rp_id.into(),
            passkey_credential_id_b64u: passkey_credential_id_b64u.into(),
            passkey_public_jwk,
            issued_at,
            nonce: nonce.into(),
        })
    }

    pub fn to_claim_value(&self) -> ClaimValue {
        let mut passkey = BTreeMap::new();
        passkey.insert(
            "credential_id".into(),
            ClaimValue::String(self.passkey_credential_id_b64u.clone()),
        );
        passkey.insert("public_jwk".into(), self.passkey_public_jwk.clone());
        passkey.insert(
            "rp_id".into(),
            ClaimValue::String(self.passkey_rp_id.clone()),
        );

        let mut root = BTreeMap::new();
        root.insert(
            "holder_jwk_thumbprint".into(),
            ClaimValue::String(self.holder_jwk_thumbprint.clone()),
        );
        root.insert("issued_at".into(), ClaimValue::Int(self.issued_at));
        root.insert("nonce".into(), ClaimValue::String(self.nonce.clone()));
        root.insert("passkey".into(), ClaimValue::Object(passkey));
        root.insert("purpose".into(), ClaimValue::String(self.purpose.clone()));
        ClaimValue::Object(root)
    }

    /// Deterministic compact JSON representation that is hashed and signed.
    pub fn to_canonical_json(&self) -> String {
        self.to_claim_value().to_json()
    }

    /// Returns the 51-byte ASN.1 `DigestInfo` for JPKI `COMPUTE DIGITAL SIGNATURE`.
    pub fn digest_info_for_jpki_sign(&self) -> Vec<u8> {
        sha256_digest_info(self.to_canonical_json().as_bytes())
    }

    pub fn from_claim_value(val: &ClaimValue) -> Result<Self, String> {
        let obj = val
            .as_object()
            .ok_or_else(|| "binding payload must be an object".to_string())?;
        let purpose = obj
            .get("purpose")
            .and_then(ClaimValue::as_str)
            .ok_or_else(|| "missing purpose".to_string())?
            .to_string();
        let holder_jwk_thumbprint = obj
            .get("holder_jwk_thumbprint")
            .and_then(ClaimValue::as_str)
            .ok_or_else(|| "missing holder_jwk_thumbprint".to_string())?
            .to_string();
        let issued_at = obj
            .get("issued_at")
            .and_then(ClaimValue::as_i64)
            .ok_or_else(|| "missing issued_at".to_string())?;
        let nonce = obj
            .get("nonce")
            .and_then(ClaimValue::as_str)
            .ok_or_else(|| "missing nonce".to_string())?
            .to_string();
        let passkey = obj
            .get("passkey")
            .and_then(ClaimValue::as_object)
            .ok_or_else(|| "missing passkey object".to_string())?;
        let passkey_rp_id = passkey
            .get("rp_id")
            .and_then(ClaimValue::as_str)
            .ok_or_else(|| "missing passkey.rp_id".to_string())?
            .to_string();
        let passkey_credential_id_b64u = passkey
            .get("credential_id")
            .and_then(ClaimValue::as_str)
            .ok_or_else(|| "missing passkey.credential_id".to_string())?
            .to_string();
        let passkey_public_jwk = passkey
            .get("public_jwk")
            .cloned()
            .ok_or_else(|| "missing passkey.public_jwk".to_string())?;

        Ok(Self {
            purpose,
            holder_jwk_thumbprint,
            passkey_rp_id,
            passkey_credential_id_b64u,
            passkey_public_jwk,
            issued_at,
            nonce,
        })
    }
}

/// Complete selectively-disclosable proof (`sd.holder_binding_proof`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HolderPasskeyBindingProof {
    pub payload: HolderPasskeyBindingPayload,
    pub signature_rs256_b64u: String,
    pub sign_cert_der_b64u: String,
    pub sign_ca_cert_der_b64u: Option<String>,
}

/// Verification result for `HolderPasskeyBindingProof`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingProofVerification {
    pub purpose_ok: bool,
    pub signature_valid: bool,
    pub holder_jwk_matches: Option<bool>,
}

impl HolderPasskeyBindingProof {
    pub fn to_claim_value(&self) -> ClaimValue {
        let mut map = BTreeMap::new();
        map.insert("payload".into(), self.payload.to_claim_value());
        map.insert(
            "signature_rs256".into(),
            ClaimValue::String(self.signature_rs256_b64u.clone()),
        );
        map.insert(
            "sign_cert_der".into(),
            ClaimValue::String(self.sign_cert_der_b64u.clone()),
        );
        if let Some(ca) = &self.sign_ca_cert_der_b64u
            && !ca.is_empty()
        {
            map.insert("sign_ca_cert_der".into(), ClaimValue::String(ca.clone()));
        }
        ClaimValue::Object(map)
    }

    pub fn from_claim_value(val: &ClaimValue) -> Result<Self, String> {
        let obj = val
            .as_object()
            .ok_or_else(|| "holder_binding_proof must be an object".to_string())?;
        let payload = HolderPasskeyBindingPayload::from_claim_value(
            obj.get("payload")
                .ok_or_else(|| "missing payload".to_string())?,
        )?;
        let signature_rs256_b64u = obj
            .get("signature_rs256")
            .and_then(ClaimValue::as_str)
            .ok_or_else(|| "missing signature_rs256".to_string())?
            .to_string();
        let sign_cert_der_b64u = obj
            .get("sign_cert_der")
            .and_then(ClaimValue::as_str)
            .ok_or_else(|| "missing sign_cert_der".to_string())?
            .to_string();
        let sign_ca_cert_der_b64u = obj
            .get("sign_ca_cert_der")
            .and_then(ClaimValue::as_str)
            .map(ToString::to_string);
        Ok(Self {
            payload,
            signature_rs256_b64u,
            sign_cert_der_b64u,
            sign_ca_cert_der_b64u,
        })
    }

    /// Verifies the JPKI RSA-2048 signature against the embedded `sign_cert_der`
    /// and optionally confirms `holder_jwk_thumbprint` matches `expected_holder_jwk`.
    pub fn verify(
        &self,
        expected_holder_jwk: Option<&ClaimValue>,
    ) -> Result<BindingProofVerification, String> {
        let purpose_ok = self.payload.purpose == HOLDER_PASSKEY_BINDING_PURPOSE;
        let cert_der = base64url_decode(&self.sign_cert_der_b64u)
            .ok_or_else(|| "invalid base64url sign_cert_der".to_string())?;
        let sig_bytes = base64url_decode(&self.signature_rs256_b64u)
            .ok_or_else(|| "invalid base64url signature_rs256".to_string())?;
        let (modulus, exponent) = extract_rsa_pubkey_from_x509_der(&cert_der)?;
        let canonical = self.payload.to_canonical_json();
        let signature_valid =
            verify_rsa_pkcs1v15_sha256(&modulus, &exponent, canonical.as_bytes(), &sig_bytes)?;

        let holder_jwk_matches = match expected_holder_jwk {
            Some(jwk) => {
                let expected_tp = compute_p256_jwk_thumbprint(jwk)?;
                Some(expected_tp == self.payload.holder_jwk_thumbprint)
            }
            None => None,
        };

        Ok(BindingProofVerification {
            purpose_ok,
            signature_valid,
            holder_jwk_matches,
        })
    }
}

/// Computes the full RFC 7638 SHA-256 JWK thumbprint (base64url) for an EC P-256 JWK.
pub fn compute_p256_jwk_thumbprint(jwk: &ClaimValue) -> Result<String, String> {
    let obj = jwk
        .as_object()
        .ok_or_else(|| "JWK must be a JSON object".to_string())?;
    let kty = obj.get("kty").and_then(ClaimValue::as_str).unwrap_or("");
    let crv = obj.get("crv").and_then(ClaimValue::as_str).unwrap_or("");
    let x = obj.get("x").and_then(ClaimValue::as_str).unwrap_or("");
    let y = obj.get("y").and_then(ClaimValue::as_str).unwrap_or("");
    if kty != "EC" || crv != "P-256" || x.is_empty() || y.is_empty() {
        return Err("Expected an EC P-256 public JWK".to_string());
    }
    let mut canonical = BTreeMap::new();
    canonical.insert("crv".into(), ClaimValue::String("P-256".into()));
    canonical.insert("kty".into(), ClaimValue::String("EC".into()));
    canonical.insert("x".into(), ClaimValue::String(x.to_string()));
    canonical.insert("y".into(), ClaimValue::String(y.to_string()));
    let json = ClaimValue::Object(canonical).to_json();
    Ok(base64url_encode(&sha256(json.as_bytes())))
}

// ---------------------------------------------------------------------------
// My Number Card VC Claims & SD-JWT Issuance
// ---------------------------------------------------------------------------

/// All structured claims extracted from a My Number Card (Card-AP, Surface-AP, JPKI-AP)
/// plus optional Passkey + JPKI Sign Cert binding proof.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MyNumberCardClaims {
    // Card-AP (4-digit PIN)
    pub my_number: Option<String>,
    pub name: Option<String>,
    pub address: Option<String>,
    pub birth_date: Option<String>,
    pub gender: Option<String>,

    // Surface-AP (12-digit My Number)
    pub face_photo_b64u: Option<String>,
    pub face_photo_media_type: Option<String>,
    pub name_image_b64u: Option<String>,
    pub address_image_b64u: Option<String>,
    pub surface_expiration: Option<String>,
    pub surface_additional_code: Option<String>,
    pub surface_public_key_jwk: Option<ClaimValue>,
    pub surface_signature_b64u: Option<String>,
    pub surface_cv_cert_b64u: Option<String>,
    pub surface_issuer_info_b64u: Option<String>,
    pub surface_verified_local: Option<bool>,

    // JPKI-AP
    pub jpki_auth_cert_b64u: Option<String>,
    pub jpki_sign_cert_b64u: Option<String>,
    pub jpki_auth_ca_cert_b64u: Option<String>,
    pub jpki_sign_ca_cert_b64u: Option<String>,

    // Passkey + Holder binding proof signed by JPKI Sign Cert
    pub holder_binding_proof: Option<HolderPasskeyBindingProof>,
}

impl MyNumberCardClaims {
    /// Converts populated card fields into selectively-disclosable `BoundClaim`s.
    /// If `disclosed_paths` is `None`, all populated claims default to `disclose = true`.
    /// If `Some(set)`, only paths present in `set` are disclosed in the presentation.
    pub fn to_bound_claims(&self, disclosed_paths: Option<&BTreeSet<String>>) -> Vec<BoundClaim> {
        let mut out = Vec::new();
        let mut row_idx = 0u32;
        let mut push_sd = |path: &str, value: ClaimValue| {
            let disclose = disclosed_paths.is_none_or(|s| s.contains(path));
            let segments: Vec<String> = path.split('.').map(ToString::to_string).collect();
            out.push(BoundClaim {
                path: segments,
                path_str: path.to_string(),
                value,
                selective: true,
                disclose,
                source: BindingSource::Cell {
                    row: row_idx,
                    column: 1,
                },
            });
            row_idx += 1;
        };

        if let Some(v) = &self.name {
            push_sd("name", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.address {
            push_sd("address", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.birth_date {
            push_sd("birth_date", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.gender {
            push_sd("gender", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.my_number {
            push_sd("my_number", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.face_photo_b64u {
            let mut photo = BTreeMap::new();
            photo.insert("data".into(), ClaimValue::String(v.clone()));
            photo.insert(
                "media_type".into(),
                ClaimValue::String(
                    self.face_photo_media_type
                        .clone()
                        .unwrap_or_else(|| "image/jp2".to_string()),
                ),
            );
            push_sd("face_photo", ClaimValue::Object(photo));
        }
        if let Some(v) = &self.name_image_b64u {
            push_sd("surface_name_image", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.address_image_b64u {
            push_sd("surface_address_image", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.surface_expiration {
            push_sd("surface_expiration", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.surface_additional_code {
            push_sd("surface_additional_code", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.surface_public_key_jwk {
            push_sd("surface_public_key", v.clone());
        }
        if let Some(v) = &self.surface_signature_b64u {
            push_sd("surface_signature", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.surface_cv_cert_b64u {
            push_sd("surface_cv_cert", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.surface_issuer_info_b64u {
            push_sd("surface_issuer_info", ClaimValue::String(v.clone()));
        }
        if let Some(v) = self.surface_verified_local {
            push_sd("surface_verified_local", ClaimValue::Bool(v));
        }
        if let Some(v) = &self.jpki_auth_cert_b64u {
            push_sd("jpki_auth_cert", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.jpki_sign_cert_b64u {
            push_sd("jpki_sign_cert", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.jpki_auth_ca_cert_b64u {
            push_sd("jpki_auth_ca_cert", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.jpki_sign_ca_cert_b64u {
            push_sd("jpki_sign_ca_cert", ClaimValue::String(v.clone()));
        }
        if let Some(proof) = &self.holder_binding_proof {
            push_sd("holder_binding_proof", proof.to_claim_value());
        }
        out
    }
}

/// Issues an RFC 9901 SD-JWT VC from `MyNumberCardClaims`, binding `holder_public_jwk`
/// in `cnf.jwk` and making all card claims + `holder_binding_proof` selectively disclosable.
pub fn issue_mynumber_sd_jwt(
    claims: &MyNumberCardClaims,
    issuer_key: &Es256KeyPair,
    holder_public_jwk: ClaimValue,
    issuer_id: &str,
    vct: Option<&str>,
    iat: i64,
    exp: i64,
    disclosed_paths: Option<&BTreeSet<String>>,
) -> SdJwtOutput {
    let bindings = SheetClaimBindings {
        slide: SlideId(0),
        claims: claims.to_bound_claims(disclosed_paths),
        disclosures: BTreeMap::new(),
    };
    let mut opts = SdJwtOptions::default();
    opts.default_iss = Some(issuer_id.to_string());
    opts.default_vct = Some(vct.unwrap_or(MYNUMBER_VC_DEFAULT_VCT).to_string());
    opts.default_iat = Some(iat);
    opts.default_exp = Some(exp);
    opts.holder_public_jwk = Some(holder_public_jwk);
    issue_sd_jwt(&bindings, &opts, issuer_key)
}

/// Issues an ISO/IEC 18013-5 mDOC (`DeviceResponse`) from `MyNumberCardClaims`.
pub fn issue_mynumber_mdoc(
    claims: &MyNumberCardClaims,
    issuer_key: &Es256KeyPair,
    disclosed_paths: Option<&BTreeSet<String>>,
) -> MdocOutput {
    let bindings = SheetClaimBindings {
        slide: SlideId(0),
        claims: claims.to_bound_claims(disclosed_paths),
        disclosures: BTreeMap::new(),
    };
    let opts = MdocOptions {
        doc_type: MYNUMBER_MDOC_DOCTYPE.to_string(),
        name_space: MYNUMBER_MDOC_NAMESPACE.to_string(),
        ..MdocOptions::default()
    };
    issue_mdoc(&bindings, &opts, issuer_key)
}


/// Issues an ISO/IEC 18013-5 mDOC (`DeviceResponse`) from `DriversLicenseClaims`.
pub fn issue_drivers_license_mdoc(
    claims: &DriversLicenseClaims,
    issuer_key: &Es256KeyPair,
    disclosed_paths: Option<&BTreeSet<String>>,
) -> MdocOutput {
    let bindings = SheetClaimBindings {
        slide: SlideId(0),
        claims: claims.to_bound_claims(disclosed_paths),
        disclosures: BTreeMap::new(),
    };
    let opts = MdocOptions {
        doc_type: DRIVERS_LICENSE_MDOC_DOCTYPE.to_string(),
        name_space: DRIVERS_LICENSE_MDOC_NAMESPACE.to_string(),
        ..MdocOptions::default()
    };
    issue_mdoc(&bindings, &opts, issuer_key)
}


/// Issues an ISO/IEC 18013-5 mDOC (`DeviceResponse`) from `PassportClaims`.
pub fn issue_passport_mdoc(
    claims: &PassportClaims,
    issuer_key: &Es256KeyPair,
    disclosed_paths: Option<&BTreeSet<String>>,
) -> MdocOutput {
    let bindings = SheetClaimBindings {
        slide: SlideId(0),
        claims: claims.to_bound_claims(disclosed_paths),
        disclosures: BTreeMap::new(),
    };
    let opts = MdocOptions {
        doc_type: PASSPORT_MDOC_DOCTYPE.to_string(),
        name_space: PASSPORT_MDOC_NAMESPACE.to_string(),
        ..MdocOptions::default()
    };
    issue_mdoc(&bindings, &opts, issuer_key)
}

// ---------------------------------------------------------------------------
// VC-Optimized Hierarchical Claim Tree & Summary Model
// ---------------------------------------------------------------------------

/// A single node in a VC-optimized hierarchical claim tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VcTreeNode {
    /// Dot-joined path (e.g. `"holder_binding_proof.payload.passkey"`).
    pub path: String,
    /// Leaf or group key name (e.g. `"passkey"`).
    pub key: String,
    /// Human-readable display label (e.g. `"Passkey"` or `"氏名"`).
    pub label: String,
    /// Smart summarized value for display (binary/cert/image sizes, dates, etc.).
    pub summary_value: String,
    /// Whether this node is selectively disclosable (`_sd`).
    pub selective: bool,
    /// Whether this node is currently selected for disclosure.
    pub disclose: bool,
    /// Whether this node carries high-sensitivity PII (e.g. `my_number`, `holder_binding_proof`).
    pub is_sensitive: bool,
    /// Optional digest verification status (for imported/verified VCs).
    pub digest_verified: Option<bool>,
    /// Nested child nodes (non-empty for object/container claims).
    pub children: Vec<VcTreeNode>,
}

/// High-level summary card metadata for a Digital Credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VcCredentialSummary {
    pub type_label: String,
    pub vct_or_doctype: String,
    pub issuer: String,
    pub total_claims: usize,
    pub disclosed_claims: usize,
    pub has_holder_binding_proof: bool,
    pub has_face_photo: bool,
}

impl VcCredentialSummary {
    pub fn from_bindings(bindings: &SheetClaimBindings, iss: &str, vct: &str) -> Self {
        let mut total_claims = 0usize;
        let mut disclosed_claims = 0usize;
        let mut has_holder_binding_proof = false;
        let mut has_face_photo = false;
        for c in &bindings.claims {
            if c.path_str == "vct" || c.path_str == "iss" {
                continue;
            }
            total_claims += 1;
            if c.disclose {
                disclosed_claims += 1;
            }
            if c.path_str == "holder_binding_proof" {
                has_holder_binding_proof = true;
            }
            if c.path_str == "face_photo" {
                has_face_photo = true;
            }
        }
        Self {
            type_label: credential_type_label(vct).to_string(),
            vct_or_doctype: vct.to_string(),
            issuer: iss.to_string(),
            total_claims,
            disclosed_claims,
            has_holder_binding_proof,
            has_face_photo,
        }
    }

    pub fn from_parsed(parsed: &ParsedCredential) -> Self {
        let mut disclosed = 0usize;
        let mut has_holder_binding_proof = false;
        let mut has_face_photo = false;
        for c in &parsed.claims {
            if c.disclose {
                disclosed += 1;
            }
            if c.path == "holder_binding_proof" {
                has_holder_binding_proof = true;
            }
            if c.path == "face_photo" {
                has_face_photo = true;
            }
        }
        Self {
            type_label: credential_type_label(&parsed.vct_or_doctype).to_string(),
            vct_or_doctype: parsed.vct_or_doctype.clone(),
            issuer: parsed.issuer.clone().unwrap_or_default(),
            total_claims: parsed.claims.len(),
            disclosed_claims: disclosed,
            has_holder_binding_proof,
            has_face_photo,
        }
    }
}

pub fn credential_type_label(vct: &str) -> &'static str {
    match vct {
        MYNUMBER_VC_DEFAULT_VCT | MYNUMBER_MDOC_DOCTYPE => "マイナンバーカード",
        DRIVERS_LICENSE_VC_DEFAULT_VCT => "運転免許証",
        PASSPORT_VC_DEFAULT_VCT | PASSPORT_MDOC_DOCTYPE => "パスポート",
        "org.iso.18013.5.1.mDL" => "mDL (運転免許証)",
        _ if vct.contains("pid") || vct.contains("identity") => "本人確認情報 (PID)",
        _ => "デジタル証明書",
    }
}

pub fn claim_display_label(key: &str) -> &'static str {
    match key {
        "name" => "氏名",
        "address" => "住所",
        "birth_date" | "birthdate" => "生年月日",
        "gender" => "性別",
        "my_number" => "マイナンバー",
        "face_photo" => "顔写真",
        "surface_name_image" => "券面氏名画像",
        "surface_address_image" => "券面住所画像",
        "surface_public_key" => "券面公開鍵",
        "surface_signature" => "券面署名",
        "surface_cv_cert" => "CV証明書",
        "surface_issuer_info" => "発行者情報",
        "surface_expiration" => "券面有効期限",
        "jpki_auth_cert" => "利用者証明用証明書",
        "jpki_sign_cert" => "署名用電子証明書",
        "jpki_auth_ca_cert" => "認証用CA証明書",
        "jpki_sign_ca_cert" => "署名用CA証明書",
        "holder_binding_proof" => "Passkey 所持証明",
        "payload" => "署名対象ペイロード",
        "signature_rs256" => "JPKI RSA-2048署名",
        "sign_cert_der" => "署名用電子証明書(DER)",
        "sign_ca_cert_der" => "署名用CA証明書(DER)",
        "passkey" => "Passkey 情報",
        "holder_jwk_thumbprint" => "Holder鍵 Thumbprint",
        "purpose" => "署名用途",
        "issued_at" => "発行時刻",
        "nonce" => "ノンス",
        "rp_id" => "RP ID",
        "credential_id" => "Credential ID",
        "public_jwk" => "公開鍵 (JWK)",
        "license_number" => "免許証番号",
        "registered_domicile" => "本籍",
        "color_class" => "色区分",
        "issue_date" => "交付日",
        "expiry_date" => "有効期限",
        "conditions" => "免許の条件",
        "categories" => "免許の種類",
        "electronic_signature" => "電子署名",
        "document_number" => "旅券番号",
        "issuing_state" => "発行国",
        "nationality" => "国籍",
        "surname" => "姓",
        "given_names" => "名",
        "birth_place" => "出生地",
        "personal_number" => "個人番号",
        "issuing_authority" => "発行機関",
        "ef_sod" => "EF.SOD (署名・ハッシュ)",
        "sod_hash_algorithm" => "SOD ハッシュ方式",
        "sod_dg_hashes_verified" => "DG ハッシュ検証",
        "sod_csca_chain_valid" => "CSCA 証明書チェーン検証",
        "sod_dsc_signature_valid" => "DSC 署名検証",
        "auth_protocol" => "認証プロトコル",
        _ => "",
    }
}

fn is_sensitive_claim_path(path: &str) -> bool {
    matches!(
        path,
        "my_number"
            | "holder_binding_proof"
            | "jpki_sign_cert"
            | "registered_domicile"
            | "personal_number"
    )
}

fn format_byte_size(bytes: usize) -> String {
    if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn looks_like_large_b64_blob(s: &str) -> bool {
    s.len() > 96
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'+' || b == b'/' || b == b'=')
}

/// Formats a `ClaimValue` concisely for VC tree display, avoiding raw multi-KB base64 dumps.
pub fn summarize_vc_claim_value(path_str: &str, val: &ClaimValue) -> String {
    match val {
        ClaimValue::Null => "null".to_string(),
        ClaimValue::Bool(b) => if *b { "true (有効)" } else { "false" }.to_string(),
        ClaimValue::Int(n) => n.to_string(),
        ClaimValue::Float(f) => f.to_string(),
        ClaimValue::String(s) => {
            if looks_like_large_b64_blob(s) {
                let decoded_len = base64url_decode(s).map(|b| b.len()).unwrap_or(s.len() * 3 / 4);
                let digest = base64url_encode(&sha256(s.as_bytes()));
                let tag = if path_str.contains("cert") {
                    "証明書"
                } else if path_str.contains("sig") || path_str.contains("sod") {
                    "署名データ"
                } else if path_str.contains("image") || path_str.contains("photo") {
                    "画像データ"
                } else {
                    "バイナリ"
                };
                format!("[{tag}: {}, sha256:{}…]", format_byte_size(decoded_len), &digest[..8])
            } else {
                s.clone()
            }
        }
        ClaimValue::Array(items) => format!("[{} 件]", items.len()),
        ClaimValue::Object(map) => {
            if path_str == "face_photo"
                && let (Some(data), Some(mt)) = (
                    map.get("data").and_then(ClaimValue::as_str),
                    map.get("media_type").and_then(ClaimValue::as_str),
                )
            {
                let decoded_len = base64url_decode(data).map(|b| b.len()).unwrap_or(data.len() * 3 / 4);
                return format!("[顔写真: {mt}, {}]", format_byte_size(decoded_len));
            }
            format!("{{{}}}", format!("{} 項目", map.len()))
        }
    }
}

fn build_children_from_value(
    parent_path: &str,
    val: &ClaimValue,
    selective: bool,
    disclose: bool,
    digest_verified: Option<bool>,
) -> Vec<VcTreeNode> {
    let Some(map) = val.as_object() else {
        return Vec::new();
    };
    map.iter()
        .map(|(k, v)| {
            let child_path = if parent_path.is_empty() {
                k.clone()
            } else {
                format!("{parent_path}.{k}")
            };
            let lbl = claim_display_label(k);
            let label = if lbl.is_empty() {
                k.clone()
            } else {
                format!("{lbl} ({k})")
            };
            let children = build_children_from_value(&child_path, v, selective, disclose, digest_verified);
            VcTreeNode {
                path: child_path.clone(),
                key: k.clone(),
                label,
                summary_value: summarize_vc_claim_value(&child_path, v),
                selective,
                disclose,
                is_sensitive: is_sensitive_claim_path(&child_path),
                digest_verified,
                children,
            }
        })
        .collect()
}

fn node_from_claim(
    path_str: &str,
    key: &str,
    value: &ClaimValue,
    selective: bool,
    disclose: bool,
    digest_verified: Option<bool>,
) -> VcTreeNode {
    let lbl = claim_display_label(key);
    let label = if lbl.is_empty() {
        key.to_string()
    } else {
        format!("{lbl} ({key})")
    };
    let children = build_children_from_value(path_str, value, selective, disclose, digest_verified);
    VcTreeNode {
        path: path_str.to_string(),
        key: key.to_string(),
        label,
        summary_value: summarize_vc_claim_value(path_str, value),
        selective,
        disclose,
        is_sensitive: is_sensitive_claim_path(path_str),
        digest_verified,
        children,
    }
}

/// Builds a hierarchical `VcTreeNode` list from `SheetClaimBindings` (for Present/Issue UI).
pub fn build_vc_claim_tree(bindings: &SheetClaimBindings) -> Vec<VcTreeNode> {
    bindings
        .claims
        .iter()
        .filter(|c| c.path_str != "vct" && c.path_str != "iss")
        .map(|c| {
            let key = c.path.last().map(String::as_str).unwrap_or(&c.path_str);
            node_from_claim(&c.path_str, key, &c.value, c.selective, c.disclose, None)
        })
        .collect()
}

/// Builds a hierarchical `VcTreeNode` list from a verified/parsed credential (`ParsedCredential`).
pub fn build_vc_claim_tree_from_parsed(parsed: &ParsedCredential) -> Vec<VcTreeNode> {
    parsed
        .claims
        .iter()
        .filter(|c| c.path != "vct" && c.path != "iss")
        .map(|c: &ParsedClaim| {
            let key = c
                .sd_jwt_path
                .as_ref()
                .and_then(|p| p.last())
                .map(String::as_str)
                .unwrap_or_else(|| c.path.rsplit('.').next().unwrap_or(&c.path));
            node_from_claim(&c.path, key, &c.value, c.selective, c.disclose, c.digest_verified)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Japanese Driver's License (JPDL) Claims & SD-JWT Issuance
// ---------------------------------------------------------------------------

/// Structured claims extracted from a Japanese IC Driver's License (`DF1` / `DF2`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DriversLicenseClaims {
    pub name: Option<String>,
    pub kana_name: Option<String>,
    pub alias_name: Option<String>,
    pub unified_kana_name: Option<String>,
    pub birth_date: Option<String>,
    pub address: Option<String>,
    pub issue_date: Option<String>,
    pub inquiry_number: Option<String>,
    pub color_class: Option<String>,
    pub expiry_date: Option<String>,
    pub conditions: Vec<String>,
    pub psc_name: Option<String>,
    pub license_number: Option<String>,
    pub categories: BTreeMap<String, String>,
    pub registered_domicile: Option<String>,
    pub face_photo_b64u: Option<String>,
    pub face_photo_media_type: Option<String>,
    pub electronic_signature_b64u: Option<String>,
    pub holder_binding_proof: Option<HolderPasskeyBindingProof>,
}

impl DriversLicenseClaims {
    pub fn to_bound_claims(&self, disclosed_paths: Option<&BTreeSet<String>>) -> Vec<BoundClaim> {
        let mut out = Vec::new();
        let mut row_idx = 0u32;
        let mut push_sd = |path: &str, value: ClaimValue| {
            let disclose = disclosed_paths.is_none_or(|s| s.contains(path));
            let segments: Vec<String> = path.split('.').map(ToString::to_string).collect();
            out.push(BoundClaim {
                path: segments,
                path_str: path.to_string(),
                value,
                selective: true,
                disclose,
                source: BindingSource::Cell {
                    row: row_idx,
                    column: 1,
                },
            });
            row_idx += 1;
        };

        if let Some(v) = &self.name {
            push_sd("name", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.kana_name {
            push_sd("kana_name", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.alias_name {
            push_sd("alias_name", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.unified_kana_name {
            push_sd("unified_kana_name", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.birth_date {
            push_sd("birth_date", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.address {
            push_sd("address", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.issue_date {
            push_sd("issue_date", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.inquiry_number {
            push_sd("inquiry_number", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.color_class {
            push_sd("color_class", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.expiry_date {
            push_sd("expiry_date", ClaimValue::String(v.clone()));
        }
        if !self.conditions.is_empty() {
            push_sd(
                "conditions",
                ClaimValue::Array(
                    self.conditions
                        .iter()
                        .cloned()
                        .map(ClaimValue::String)
                        .collect(),
                ),
            );
        }
        if let Some(v) = &self.psc_name {
            push_sd("psc_name", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.license_number {
            push_sd("license_number", ClaimValue::String(v.clone()));
        }
        if !self.categories.is_empty() {
            let mut map = BTreeMap::new();
            for (k, v) in &self.categories {
                map.insert(k.clone(), ClaimValue::String(v.clone()));
            }
            push_sd("categories", ClaimValue::Object(map));
        }
        if let Some(v) = &self.registered_domicile {
            push_sd("registered_domicile", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.face_photo_b64u {
            let mut photo = BTreeMap::new();
            photo.insert("data".into(), ClaimValue::String(v.clone()));
            photo.insert(
                "media_type".into(),
                ClaimValue::String(
                    self.face_photo_media_type
                        .clone()
                        .unwrap_or_else(|| "image/jp2".to_string()),
                ),
            );
            push_sd("face_photo", ClaimValue::Object(photo));
        }
        if let Some(v) = &self.electronic_signature_b64u {
            push_sd("electronic_signature", ClaimValue::String(v.clone()));
        }
        if let Some(proof) = &self.holder_binding_proof {
            push_sd("holder_binding_proof", proof.to_claim_value());
        }
        out
    }
}

/// Issues an RFC 9901 SD-JWT VC from `DriversLicenseClaims`.
pub fn issue_drivers_license_sd_jwt(
    claims: &DriversLicenseClaims,
    issuer_key: &Es256KeyPair,
    holder_public_jwk: ClaimValue,
    issuer_id: &str,
    vct: Option<&str>,
    iat: i64,
    exp: i64,
    disclosed_paths: Option<&BTreeSet<String>>,
) -> SdJwtOutput {
    let bindings = SheetClaimBindings {
        slide: SlideId(0),
        claims: claims.to_bound_claims(disclosed_paths),
        disclosures: BTreeMap::new(),
    };
    let mut opts = SdJwtOptions::default();
    opts.default_iss = Some(issuer_id.to_string());
    opts.default_vct = Some(vct.unwrap_or(DRIVERS_LICENSE_VC_DEFAULT_VCT).to_string());
    opts.default_iat = Some(iat);
    opts.default_exp = Some(exp);
    opts.holder_public_jwk = Some(holder_public_jwk);
    issue_sd_jwt(&bindings, &opts, issuer_key)
}

// ---------------------------------------------------------------------------
// ICAO 9303 ePassport Claims & SD-JWT Issuance
// ---------------------------------------------------------------------------

/// Structured claims extracted from an ICAO 9303 ePassport (`EF.DG1`, `EF.DG2`, `EF.DG11`, `EF.DG12`, `EF.DG14`, `EF.DG15`, `EF.SOD`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PassportClaims {
    pub auth_protocol: Option<String>,
    pub document_code: Option<String>,
    pub issuing_state: Option<String>,
    pub surname: Option<String>,
    pub given_names: Option<String>,
    pub document_number: Option<String>,
    pub nationality: Option<String>,
    pub birth_date: Option<String>,
    pub gender: Option<String>,
    pub expiry_date: Option<String>,
    pub mrz_raw: Option<String>,
    pub birth_place: Option<String>,
    pub personal_number: Option<String>,
    pub issue_date: Option<String>,
    pub issuing_authority: Option<String>,
    pub face_photo_b64u: Option<String>,
    pub face_photo_media_type: Option<String>,
    pub ef_dg14_b64u: Option<String>,
    pub ef_dg15_b64u: Option<String>,
    pub ef_sod_b64u: Option<String>,
    pub sod_hash_algorithm: Option<String>,
    pub sod_dg_hashes_verified: Option<bool>,
    /// The DSC was issued by a CSCA of the trust store (an ICAO master list).
    pub sod_csca_chain_valid: Option<bool>,
    /// The DSC signed the SOD over these Data Groups and is anchored by a CSCA (never true for a self-signed DSC).
    pub sod_dsc_signature_valid: Option<bool>,
    pub holder_binding_proof: Option<HolderPasskeyBindingProof>,
}

impl PassportClaims {
    pub fn to_bound_claims(&self, disclosed_paths: Option<&BTreeSet<String>>) -> Vec<BoundClaim> {
        let mut out = Vec::new();
        let mut row_idx = 0u32;
        let mut push_sd = |path: &str, value: ClaimValue| {
            let disclose = disclosed_paths.is_none_or(|s| s.contains(path));
            let segments: Vec<String> = path.split('.').map(ToString::to_string).collect();
            out.push(BoundClaim {
                path: segments,
                path_str: path.to_string(),
                value,
                selective: true,
                disclose,
                source: BindingSource::Cell {
                    row: row_idx,
                    column: 1,
                },
            });
            row_idx += 1;
        };

        if let Some(v) = &self.auth_protocol {
            push_sd("auth_protocol", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.document_code {
            push_sd("document_code", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.issuing_state {
            push_sd("issuing_state", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.surname {
            push_sd("surname", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.given_names {
            push_sd("given_names", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.document_number {
            push_sd("document_number", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.nationality {
            push_sd("nationality", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.birth_date {
            push_sd("birth_date", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.gender {
            push_sd("gender", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.expiry_date {
            push_sd("expiry_date", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.mrz_raw {
            push_sd("mrz_raw", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.birth_place {
            push_sd("birth_place", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.personal_number {
            push_sd("personal_number", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.issue_date {
            push_sd("issue_date", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.issuing_authority {
            push_sd("issuing_authority", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.face_photo_b64u {
            let mut photo = BTreeMap::new();
            photo.insert("data".into(), ClaimValue::String(v.clone()));
            photo.insert(
                "media_type".into(),
                ClaimValue::String(
                    self.face_photo_media_type
                        .clone()
                        .unwrap_or_else(|| "image/jpeg".to_string()),
                ),
            );
            push_sd("face_photo", ClaimValue::Object(photo));
        }
        if let Some(v) = &self.ef_dg14_b64u {
            push_sd("ef_dg14", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.ef_dg15_b64u {
            push_sd("ef_dg15", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.ef_sod_b64u {
            push_sd("ef_sod", ClaimValue::String(v.clone()));
        }
        if let Some(v) = &self.sod_hash_algorithm {
            push_sd("sod_hash_algorithm", ClaimValue::String(v.clone()));
        }
        if let Some(v) = self.sod_dg_hashes_verified {
            push_sd("sod_dg_hashes_verified", ClaimValue::Bool(v));
        }
        if let Some(v) = self.sod_csca_chain_valid {
            push_sd("sod_csca_chain_valid", ClaimValue::Bool(v));
        }
        if let Some(v) = self.sod_dsc_signature_valid {
            push_sd("sod_dsc_signature_valid", ClaimValue::Bool(v));
        }
        if let Some(proof) = &self.holder_binding_proof {
            push_sd("holder_binding_proof", proof.to_claim_value());
        }
        out
    }
}

/// Issues an RFC 9901 SD-JWT VC from `PassportClaims`.
pub fn issue_passport_sd_jwt(
    claims: &PassportClaims,
    issuer_key: &Es256KeyPair,
    holder_public_jwk: ClaimValue,
    issuer_id: &str,
    vct: Option<&str>,
    iat: i64,
    exp: i64,
    disclosed_paths: Option<&BTreeSet<String>>,
) -> SdJwtOutput {
    let bindings = SheetClaimBindings {
        slide: SlideId(0),
        claims: claims.to_bound_claims(disclosed_paths),
        disclosures: BTreeMap::new(),
    };
    let mut opts = SdJwtOptions::default();
    opts.default_iss = Some(issuer_id.to_string());
    opts.default_vct = Some(vct.unwrap_or(PASSPORT_VC_DEFAULT_VCT).to_string());
    opts.default_iat = Some(iat);
    opts.default_exp = Some(exp);
    opts.holder_public_jwk = Some(holder_public_jwk);
    issue_sd_jwt(&bindings, &opts, issuer_key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rsa_pkcs1v15_sha256_verifies_valid_and_rejects_tampered() {
        // Test with a deterministic small-modulus? No, PKCS#1 v1.5 requires k >= 62 bytes (512-bit+).
        // Construct a 512-bit RSA keypair: p * q where we know d = e^-1 mod phi(n).
        // Use standard 512-bit primes:
        // p = 0xD4B7A3B3_9F5D8C1D_7B3A9E5F_1C3D5E7F_9A1B3C5D_7E9F1A3B_5C7D9E1F_3A5B7C9D (not guaranteed prime)
        // Instead, use BigUint with two known 256-bit primes:
        // p = 2^256 - 189 = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF43
        // q = 2^255 - 19  = 0x7FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFED
        // Wait: verify e=3 or e=65537? Better: pick e = 3 or 65537 and compute d via extended gcd!
        let p = BigUint::from_be_bytes(&[
            0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
            0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
            0xFF, 0xFF, 0xFF, 0x43,
        ]);
        let q = BigUint::from_be_bytes(&[
            0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
            0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
            0xFF, 0xFF, 0xFF, 0xED,
        ]);
        let n = p.mul(&q);
        let one = BigUint { limbs: vec![1] };
        let mut pm1 = p.clone();
        pm1.sub_assign(&one);
        let mut qm1 = q.clone();
        qm1.sub_assign(&one);
        let phi = pm1.mul(&qm1);

        // Compute d = e^-1 mod phi using extended Euclidean algorithm on BigUint?
        // Actually, for e = 65537, we can do signed BigInt or just verify Euler's totient?
        // Even simpler: use Fermat/Euler or extended GCD! Let's write a 25-line signed egcd helper in test.
        let e = BigUint { limbs: vec![65537] };
        let d = modinv_for_test(&e, &phi);

        let message = b"test jpki binding payload";
        let di = sha256_digest_info(message);
        let k = n.bit_len().div_ceil(8);
        let mut em = vec![0xFFu8; k];
        em[0] = 0x00;
        em[1] = 0x01;
        let ps_end = k - di.len() - 1;
        em[ps_end] = 0x00;
        em[ps_end + 1..].copy_from_slice(&di);

        let m = BigUint::from_be_bytes(&em);
        let sig = m.modpow(&d, &n).to_be_bytes_padded(k);

        let n_bytes = n.to_be_bytes_padded(k);
        let e_bytes = [0x01, 0x00, 0x01];

        assert!(verify_rsa_pkcs1v15_sha256(&n_bytes, &e_bytes, message, &sig).unwrap());
        assert!(!verify_rsa_pkcs1v15_sha256(&n_bytes, &e_bytes, b"tampered", &sig).unwrap());

        // e = 1: the encoded message itself would pass as the signature for any modulus.
        assert!(verify_rsa_pkcs1v15_sha256(&n_bytes, &[0x01], message, &em).is_err());
        // An even exponent is never a valid RSA public exponent.
        assert!(verify_rsa_pkcs1v15_sha256(&n_bytes, &[0x01, 0x00, 0x00], message, &sig).is_err());
    }

    #[test]
    fn rsa_verify_refuses_keys_that_would_take_hours() {
        let started = std::time::Instant::now();
        // A 2048-bit modulus with a 64 KiB exponent, as a crafted certificate could carry.
        let mut n = vec![0xFFu8; 256];
        n[255] = 0xC5;
        let huge_e = vec![0xFFu8; 64 * 1024];
        let sig = vec![0x01u8; 256];
        assert!(verify_rsa_pkcs1v15_sha256(&n, &huge_e, b"m", &sig).is_err());
        // A 64 Kibit modulus.
        let big_n = vec![0xFFu8; 8 * 1024];
        let big_sig = vec![0x01u8; 8 * 1024];
        assert!(verify_rsa_pkcs1v15_sha256(&big_n, &[0x01, 0x00, 0x01], b"m", &big_sig).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn der_lengths_past_the_buffer_are_errors() {
        // SEQUENCE with a 4-byte length of 0xFFFFFFFF and almost no content.
        assert!(read_der_element(&[0x30, 0x84, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]).is_err());
        assert!(read_der_element(&[0x30, 0x84, 0xFF, 0xFF, 0xFF, 0xFA, 0x00]).is_err());
        assert!(extract_rsa_pubkey_from_x509_der(&[0x30, 0x84, 0xFF, 0xFF, 0xFF, 0xFF]).is_err());
    }

    #[test]
    fn issue_mynumber_sd_jwt_selective_disclosure_hides_binding_proof_when_omitted() {
        let issuer = crate::demo_issuer_key();
        let holder = crate::demo_holder_key();
        let passkey_jwk = Es256KeyPair::from_secret_bytes([7u8; 32])
            .unwrap()
            .to_public_jwk();

        let binding_payload = HolderPasskeyBindingPayload::new(
            &holder.to_public_jwk(),
            "docs.sorane.dev",
            "cred-id-123",
            passkey_jwk,
            1_700_000_000,
            "nonce-xyz",
        )
        .unwrap();

        let proof = HolderPasskeyBindingProof {
            payload: binding_payload,
            signature_rs256_b64u: base64url_encode(&[0xAA; 256]),
            sign_cert_der_b64u: base64url_encode(&[0x30, 0x82, 0x01, 0x00]),
            sign_ca_cert_der_b64u: None,
        };

        let claims = MyNumberCardClaims {
            name: Some("山田 太郎".into()),
            address: Some("東京都千代田区1-1".into()),
            birth_date: Some("19900101".into()),
            gender: Some("1".into()),
            my_number: Some("123456789012".into()),
            face_photo_b64u: Some(base64url_encode(b"fake-jp2-bytes")),
            face_photo_media_type: Some("image/jp2".into()),
            surface_public_key_jwk: Some(rsa_public_jwk(&[0xAB; 256], &[0x01, 0x00, 0x01])),
            holder_binding_proof: Some(proof),
            ..Default::default()
        };

        // Case 1: Disclose only name and birth_date (omit holder_binding_proof and my_number)
        let mut disclose = BTreeSet::new();
        disclose.insert("name".to_string());
        disclose.insert("birth_date".to_string());

        let out = issue_mynumber_sd_jwt(
            &claims,
            &issuer,
            holder.to_public_jwk(),
            "https://docs.sorane.dev",
            None,
            1_700_000_000,
            1_700_086_400,
            Some(&disclose),
        );

        let parsed = crate::sd_jwt_import::parse_sd_jwt(
            &out.sd_jwt_presentation,
            Some(&issuer.to_public_jwk_json()),
        )
        .unwrap();
        assert_eq!(parsed.signature_valid, Some(true));
        let paths: BTreeSet<String> = parsed.claims.iter().map(|c| c.path.clone()).collect();
        assert!(paths.contains("name"));
        assert!(paths.contains("birth_date"));
        assert!(!paths.contains("my_number"));
        assert!(!paths.contains("holder_binding_proof"));

        // Verify mDOC round-trip with selective disclosure as well
        let mdoc = issue_mynumber_mdoc(&claims, &issuer, Some(&disclose));
        let parsed_mdoc = crate::sd_jwt_import::parse_mdoc_bytes(
            &mdoc.device_response_presentation,
            Some(&issuer.to_public_jwk_json()),
        )
        .unwrap();
        assert_eq!(parsed_mdoc.signature_valid, Some(true));
        let mdoc_paths: BTreeSet<String> =
            parsed_mdoc.claims.iter().map(|c| c.path.clone()).collect();
        assert!(mdoc_paths.contains("name"));
        assert!(mdoc_paths.contains("birth_date"));
        assert!(!mdoc_paths.contains("my_number"));
        assert!(!mdoc_paths.contains("holder_binding_proof"));

        // Verify VC Claim Tree summarizes large binary fields and nests holder_binding_proof
        let bindings = SheetClaimBindings {
            slide: SlideId(0),
            claims: claims.to_bound_claims(Some(&disclose)),
            disclosures: BTreeMap::new(),
        };
        let tree = build_vc_claim_tree(&bindings);
        let photo_node = tree.iter().find(|n| n.path == "face_photo").unwrap();
        assert!(photo_node.summary_value.starts_with("[顔写真: image/jp2,"));
        let mynum_node = tree.iter().find(|n| n.path == "my_number").unwrap();
        assert!(mynum_node.is_sensitive);
        assert!(!mynum_node.disclose);
        let proof_node = tree.iter().find(|n| n.path == "holder_binding_proof").unwrap();
        assert!(proof_node.is_sensitive);
        assert!(!proof_node.children.is_empty());
        let payload_node = proof_node.children.iter().find(|n| n.key == "payload").unwrap();
        assert!(payload_node.children.iter().any(|n| n.key == "passkey"));
    }

    fn modinv_for_test(a: &BigUint, m: &BigUint) -> BigUint {
        // Extended Euclidean algorithm with (val, sign) pairs.
        fn sub_signed(
            (av, an): (BigUint, bool),
            (bv, bn): (BigUint, bool),
        ) -> (BigUint, bool) {
            add_signed((av, an), (bv, !bn))
        }
        fn add_signed(
            (av, an): (BigUint, bool),
            (bv, bn): (BigUint, bool),
        ) -> (BigUint, bool) {
            if an == bn {
                let len = av.limbs.len().max(bv.limbs.len());
                let mut out = Vec::with_capacity(len + 1);
                let mut carry = 0u64;
                for i in 0..len {
                    let s = av.limbs.get(i).copied().unwrap_or(0) as u64
                        + bv.limbs.get(i).copied().unwrap_or(0) as u64
                        + carry;
                    out.push(s as u32);
                    carry = s >> 32;
                }
                if carry != 0 {
                    out.push(carry as u32);
                }
                let mut res = BigUint { limbs: out };
                res.trim();
                (res, an)
            } else if av.cmp_val(&bv) != std::cmp::Ordering::Less {
                let mut res = av;
                res.sub_assign(&bv);
                let zero = res.is_zero();
                (res, if zero { false } else { an })
            } else {
                let mut res = bv;
                res.sub_assign(&av);
                let zero = res.is_zero();
                (res, if zero { false } else { bn })
            }
        }
        fn div_rem(a: &BigUint, b: &BigUint) -> (BigUint, BigUint) {
            let mut q = BigUint { limbs: vec![0] };
            let mut r = BigUint { limbs: vec![0] };
            let bits = a.bit_len();
            for i in (0..bits).rev() {
                r.shl1_add_bit(a.get_bit(i));
                q.shl1_add_bit(0);
                if r.cmp_val(b) != std::cmp::Ordering::Less {
                    r.sub_assign(b);
                    q.limbs[0] |= 1;
                }
            }
            q.trim();
            r.trim();
            (q, r)
        }

        let mut old_r = a.clone();
        let mut r = m.clone();
        let mut old_s = (BigUint { limbs: vec![1] }, false);
        let mut s = (BigUint { limbs: vec![0] }, false);
        while !r.is_zero() {
            let (q, rem) = div_rem(&old_r, &r);
            old_r = r;
            r = rem;
            let q_s = (q.mul(&s.0), s.1);
            let next_s = sub_signed(old_s, q_s);
            old_s = s;
            s = next_s;
        }
        assert_eq!(old_r, BigUint { limbs: vec![1] });
        if old_s.1 {
            add_signed(old_s, (m.clone(), false)).0
        } else {
            old_s.0.rem(m)
        }
    }
}
