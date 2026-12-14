// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! ISO/IEC 18013-5 mDOC (CBOR / COSE_Sign1) credential issuance and selective presentation.

use std::collections::{BTreeMap, BTreeSet};

use ibis_doc_model::model::{Presentation, SlideId};
use crate::sd_jwt::{Es256KeyPair, base64url_encode, sha256, verify_es256};
use crate::sd_jwt_binding::{ClaimValue, SheetClaimBindings, extract_sheet_claims};
use crate::sd_jwt_import::{CborValue, ParsedClaim, decode_cbor, encode_cbor};

/// CBOR tag number for RFC 9052 `COSE_Encrypt0`.
pub const COSE_ENCRYPT0_TAG: u64 = 16;

/// COSE algorithm identifier for `A256GCM` (RFC 9052 Table 10).
pub const COSE_ALG_A256GCM: i128 = 3;

/// Uncompressed EC P-256 public key coordinates `(x, y)` validated to lie on the curve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct P256PublicKey {
    pub x: [u8; 32],
    pub y: [u8; 32],
}

impl P256PublicKey {
    /// Extracts the public key coordinates from an [`Es256KeyPair`].
    pub fn from_keypair(key: &Es256KeyPair) -> Self {
        Self { x: key.x, y: key.y }
    }

    /// Parses and curve-validates an uncompressed SEC1 P-256 public key (`0x04 || x || y`, 65 bytes),
    /// as returned by Apple Secure Enclave (`SecKeyCopyExternalRepresentation`) and Android Keystore.
    pub fn from_uncompressed_sec1(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() != 65 || bytes[0] != 0x04 {
            return Err("Expected 65-byte uncompressed SEC1 P-256 public key".into());
        }
        p256::ecdsa::VerifyingKey::from_sec1_bytes(bytes)
            .map_err(|_| "Public key point is not on the P-256 curve".to_string())?;
        let mut x = [0u8; 32];
        let mut y = [0u8; 32];
        x.copy_from_slice(&bytes[1..33]);
        y.copy_from_slice(&bytes[33..65]);
        Ok(Self { x, y })
    }

    /// Serializes as uncompressed SEC1 (`0x04 || x || y`).
    pub fn to_uncompressed_sec1(&self) -> [u8; 65] {
        let mut out = [0u8; 65];
        out[0] = 0x04;
        out[1..33].copy_from_slice(&self.x);
        out[33..65].copy_from_slice(&self.y);
        out
    }

    /// Encodes as an RFC 9052 EC2 P-256 `COSE_Key` CBOR map.
    pub fn to_cose_key(&self) -> CborValue {
        CborValue::Map(vec![
            (CborValue::Unsigned(1), CborValue::Unsigned(2)), // kty = EC2
            (CborValue::Negative(-1), CborValue::Unsigned(1)), // crv = P-256
            (CborValue::Negative(-2), CborValue::Bytes(self.x.to_vec())),
            (CborValue::Negative(-3), CborValue::Bytes(self.y.to_vec())),
        ])
    }

    /// Decodes and curve-validates an EC2 P-256 `COSE_Key` CBOR map.
    pub fn from_cose_key(val: &CborValue) -> Result<Self, String> {
        let kty = val.map_get_int(1).and_then(|v| match v {
            CborValue::Unsigned(u) => Some(*u as i128),
            CborValue::Negative(n) => Some(*n),
            _ => None,
        });
        let crv = val.map_get_int(-1).and_then(|v| match v {
            CborValue::Unsigned(u) => Some(*u as i128),
            CborValue::Negative(n) => Some(*n),
            _ => None,
        });
        if kty != Some(2) || crv != Some(1) {
            return Err("Unsupported COSE_Key (expected EC2 P-256)".into());
        }
        let x = val
            .map_get_int(-2)
            .and_then(CborValue::as_bytes)
            .filter(|b| b.len() == 32)
            .ok_or("Missing or invalid P-256 x coordinate in COSE_Key")?;
        let y = val
            .map_get_int(-3)
            .and_then(CborValue::as_bytes)
            .filter(|b| b.len() == 32)
            .ok_or("Missing or invalid P-256 y coordinate in COSE_Key")?;
        let mut sec1 = [0u8; 65];
        sec1[0] = 0x04;
        sec1[1..33].copy_from_slice(x);
        sec1[33..65].copy_from_slice(y);
        Self::from_uncompressed_sec1(&sec1)
    }
}

/// Hardware- or software-backed P-256 device key signer for ISO/IEC 18013-5 mDOC
/// `DeviceAuthentication` (`COSE_Sign1`) without exposing raw private key material.
pub trait DeviceKeySigner {
    /// Returns the P-256 public key corresponding to the hardware/software device key.
    fn public_key(&self) -> Result<P256PublicKey, String>;

    /// Signs `payload` using ES256 (ECDSA P-256 with SHA-256), returning raw 64-byte IEEE P1363 `r || s`.
    fn sign_es256(&self, payload: &[u8]) -> Result<[u8; 64], String>;
}

impl DeviceKeySigner for Es256KeyPair {
    fn public_key(&self) -> Result<P256PublicKey, String> {
        Ok(P256PublicKey::from_keypair(self))
    }

    fn sign_es256(&self, payload: &[u8]) -> Result<[u8; 64], String> {
        Ok(Es256KeyPair::sign_es256(self, payload))
    }
}

/// Converts an ASN.1 DER ECDSA P-256 signature (as returned by Apple Secure Enclave and
/// AndroidKeyStore `SHA256withECDSA`) into a normalized 64-byte IEEE P1363 `r || s` signature.
pub fn der_ecdsa_p256_to_raw(der: &[u8]) -> Result<[u8; 64], String> {
    let sig = p256::ecdsa::Signature::from_der(der)
        .map_err(|_| "Invalid ASN.1 DER ECDSA P-256 signature".to_string())?;
    let normalized = sig.normalize_s();
    Ok(normalized.to_bytes().into())
}

/// Decoded RFC 9052 `COSE_Encrypt0` container (`A256GCM`) used for encrypted at-rest mDOC storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoseEncrypt0 {
    pub alg: i128,
    pub kid: Vec<u8>,
    pub iv: [u8; 12],
    pub protected: Vec<u8>,
    pub ciphertext: Vec<u8>,
}

/// Fast prefix check for a CBOR-tagged RFC 9052 `COSE_Encrypt0` (`Tag 16` + 3-element array).
pub fn is_cose_encrypt0(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == 0xD0 && bytes[1] == 0x83
}

/// Canonical CBOR encoding of the protected header `{ 1 (alg): 3 (A256GCM) }`.
pub fn cose_encrypt0_protected_a256gcm() -> Vec<u8> {
    encode_cbor(&CborValue::Map(vec![(
        CborValue::Unsigned(1),
        CborValue::Unsigned(COSE_ALG_A256GCM as u64),
    )]))
}

/// Builds RFC 9052 §5.3 `Enc_structure = ["Encrypt0", bstr(protected), bstr(external_aad)]`.
pub fn cose_encrypt0_aad(protected: &[u8], external_aad: &[u8]) -> Vec<u8> {
    encode_cbor(&CborValue::Array(vec![
        text("Encrypt0"),
        CborValue::Bytes(protected.to_vec()),
        CborValue::Bytes(external_aad.to_vec()),
    ]))
}

/// Encodes an RFC 9052 `COSE_Encrypt0` (CBOR Tag 16) carrying `A256GCM` ciphertext.
pub fn encode_cose_encrypt0(kid: &[u8], iv: &[u8; 12], ciphertext: &[u8]) -> Vec<u8> {
    let protected = cose_encrypt0_protected_a256gcm();
    let mut unprotected = Vec::with_capacity(2);
    if !kid.is_empty() {
        unprotected.push((CborValue::Unsigned(4), CborValue::Bytes(kid.to_vec())));
    }
    unprotected.push((CborValue::Unsigned(5), CborValue::Bytes(iv.to_vec())));
    encode_cbor(&CborValue::Tag(
        COSE_ENCRYPT0_TAG,
        Box::new(CborValue::Array(vec![
            CborValue::Bytes(protected),
            CborValue::Map(unprotected),
            CborValue::Bytes(ciphertext.to_vec()),
        ])),
    ))
}

/// Decodes and structurally validates an RFC 9052 `COSE_Encrypt0` (`A256GCM`) CBOR blob.
pub fn decode_cose_encrypt0(bytes: &[u8]) -> Result<CoseEncrypt0, String> {
    let root = decode_cbor(bytes)?;
    let CborValue::Tag(tag, inner) = root else {
        return Err("Expected CBOR Tag 16 for COSE_Encrypt0".into());
    };
    if tag != COSE_ENCRYPT0_TAG {
        return Err(format!(
            "Expected CBOR Tag {COSE_ENCRYPT0_TAG} for COSE_Encrypt0, got {tag}"
        ));
    }
    let fields = inner
        .as_array()
        .filter(|arr| arr.len() == 3)
        .ok_or("COSE_Encrypt0 must be a 3-element CBOR array")?;
    let protected = fields[0]
        .as_bytes()
        .ok_or("COSE_Encrypt0 protected header must be a byte string")?
        .to_vec();
    let protected_map = decode_cbor(&protected)?;
    let alg = protected_map
        .map_get_int(1)
        .and_then(|v| match v {
            CborValue::Unsigned(u) => Some(*u as i128),
            CborValue::Negative(n) => Some(*n),
            _ => None,
        })
        .ok_or("COSE_Encrypt0 protected header missing alg")?;
    if alg != COSE_ALG_A256GCM {
        return Err(format!(
            "Unsupported COSE_Encrypt0 algorithm {alg} (expected A256GCM = {COSE_ALG_A256GCM})"
        ));
    }
    let iv_bytes = fields[1]
        .map_get_int(5)
        .and_then(CborValue::as_bytes)
        .filter(|b| b.len() == 12)
        .ok_or("COSE_Encrypt0 missing valid 12-byte IV")?;
    let mut iv = [0u8; 12];
    iv.copy_from_slice(iv_bytes);
    let kid = fields[1]
        .map_get_int(4)
        .and_then(CborValue::as_bytes)
        .map(ToOwned::to_owned)
        .unwrap_or_default();
    let ciphertext = fields[2]
        .as_bytes()
        .filter(|b| b.len() >= 16)
        .ok_or("COSE_Encrypt0 ciphertext missing or truncated")?
        .to_vec();
    Ok(CoseEncrypt0 {
        alg,
        kid,
        iv,
        protected,
        ciphertext,
    })
}

/// Options controlling ISO/IEC 18013-5 mDOC issuance.
#[derive(Clone, Debug)]
pub struct MdocOptions {
    /// Document type (`docType`), e.g. `"org.iso.18013.5.1.mDL"`.
    pub doc_type: String,
    /// Primary namespace for worksheet claims, e.g. `"org.iso.18013.5.1"`.
    pub name_space: String,
}

impl Default for MdocOptions {
    fn default() -> Self {
        Self {
            doc_type: "org.iso.18013.5.1.mDL".to_string(),
            name_space: "org.iso.18013.5.1".to_string(),
        }
    }
}

/// Complete ISO/IEC 18013-5 mDOC issuance and selective-presentation artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MdocOutput {
    pub doc_type: String,
    pub name_space: String,
    pub total_items: usize,
    pub disclosed_items: usize,
    /// Full `DeviceResponse` CBOR bytes containing all `IssuerSignedItem`s.
    pub device_response_all: Vec<u8>,
    /// Selective `DeviceResponse` CBOR bytes containing only disclosed `IssuerSignedItem`s.
    pub device_response_presentation: Vec<u8>,
    /// Base64url-encoded `device_response_all`.
    pub base64url_all: String,
    /// Base64url-encoded `device_response_presentation`.
    pub base64url_presentation: String,
    /// Lowercase hex-encoded `device_response_presentation`.
    pub hex_presentation: String,
}

/// Parsed metadata and digest-checked claims from a stored ISO/IEC 18013-5 `IssuerSigned` CBOR blob.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedIssuerSignedMdoc {
    pub doc_type: String,
    pub device_key: Option<P256PublicKey>,
    pub signed_at: Option<String>,
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
    pub x5chain: Vec<Vec<u8>>,
    pub digests_verified: usize,
    pub digests_total: usize,
    pub claims: Vec<ParsedClaim>,
}

fn claim_value_to_cbor(val: &ClaimValue) -> CborValue {
    match val {
        ClaimValue::Null => CborValue::Null,
        ClaimValue::Bool(b) => CborValue::Bool(*b),
        ClaimValue::Int(i) => {
            if *i >= 0 {
                CborValue::Unsigned(*i as u64)
            } else {
                CborValue::Negative(*i as i128)
            }
        }
        ClaimValue::Float(f) => CborValue::Float(*f),
        ClaimValue::String(s) => CborValue::Text(s.clone()),
        ClaimValue::Array(items) => {
            CborValue::Array(items.iter().map(claim_value_to_cbor).collect())
        }
        ClaimValue::Object(map) => CborValue::Map(
            map.iter()
                .map(|(k, v)| (CborValue::Text(k.clone()), claim_value_to_cbor(v)))
                .collect(),
        ),
    }
}

fn item_random_bytes() -> Vec<u8> {
    crate::sd_jwt::random_bytes::<16>().to_vec()
}

fn resolve_doc_type(bindings: &SheetClaimBindings, fallback: &str) -> String {
    bindings
        .claims
        .iter()
        .find(|c| c.path_str == "vct" || c.path_str == "docType")
        .and_then(|c| match &c.value {
            ClaimValue::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            _ => None,
        })
        .unwrap_or_else(|| fallback.to_string())
}

fn map(entries: impl IntoIterator<Item = (&'static str, CborValue)>) -> CborValue {
    CborValue::Map(
        entries
            .into_iter()
            .map(|(key, value)| (text(key), value))
            .collect(),
    )
}

fn text(s: &str) -> CborValue {
    CborValue::Text(s.into())
}

fn tagged_bytes(value: &CborValue) -> CborValue {
    CborValue::Tag(24, Box::new(CborValue::Bytes(encode_cbor(value))))
}

/// Algorithm-agile COSE_Sign1 signer for ISO 18013-5 mDOC `issuerAuth` and `deviceSignature`.
pub trait CoseSigner {
    /// COSE algorithm identifier placed in protected header `{ 1: alg }` (e.g. `-7` for ES256, `-49` for ML-DSA-65).
    fn cose_alg(&self) -> i128;

    /// Signs the CBOR-encoded `Sig_structure` and returns raw signature bytes.
    fn sign_cose_sig_structure(&self, sig_structure: &[u8]) -> Result<Vec<u8>, String>;
}

impl CoseSigner for Es256KeyPair {
    fn cose_alg(&self) -> i128 {
        -7
    }

    fn sign_cose_sig_structure(&self, sig_structure: &[u8]) -> Result<Vec<u8>, String> {
        Ok(self.sign_es256(sig_structure).to_vec())
    }
}

/// Algorithm-agile holder device public key (`EC2 P-256` or RFC 9864 `AKP` PQC).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoseDeviceKey {
    P256(P256PublicKey),
    Akp { alg: i128, pub_bytes: Vec<u8> },
}

impl CoseDeviceKey {
    pub fn cose_alg(&self) -> i128 {
        match self {
            Self::P256(_) => -7,
            Self::Akp { alg, .. } => *alg,
        }
    }

    pub fn to_cose_key(&self) -> CborValue {
        match self {
            Self::P256(pk) => pk.to_cose_key(),
            Self::Akp { alg, pub_bytes } => CborValue::Map(vec![
                (CborValue::Unsigned(1), CborValue::Unsigned(7)), // kty = AKP
                (CborValue::Unsigned(3), cose_int(*alg)),
                (CborValue::Negative(-1), CborValue::Bytes(pub_bytes.clone())),
            ]),
        }
    }

    pub fn from_cose_key(val: &CborValue) -> Result<Self, String> {
        match val.map_get_int(1) {
            Some(CborValue::Unsigned(2)) => Ok(Self::P256(P256PublicKey::from_cose_key(val)?)),
            Some(CborValue::Unsigned(7)) => {
                let alg = match val.map_get_int(3) {
                    Some(CborValue::Unsigned(u)) => *u as i128,
                    Some(CborValue::Negative(n)) => *n,
                    _ => return Err("Missing or invalid alg in AKP COSE_Key".into()),
                };
                let pub_bytes = val
                    .map_get_int(-1)
                    .and_then(CborValue::as_bytes)
                    .filter(|b| !b.is_empty())
                    .ok_or("Missing or empty pub in AKP COSE_Key")?
                    .to_vec();
                Ok(Self::Akp { alg, pub_bytes })
            }
            _ => Err("Unsupported COSE_Key kty (expected EC2 or AKP)".into()),
        }
    }
}

fn cose_int(n: i128) -> CborValue {
    if n >= 0 {
        CborValue::Unsigned(n as u64)
    } else {
        CborValue::Negative(n)
    }
}

fn sign1_agile(
    cose_alg: i128,
    sign: impl FnOnce(&[u8]) -> Result<Vec<u8>, String>,
    payload: Vec<u8>,
    headers: CborValue,
    detached: bool,
) -> Result<CborValue, String> {
    let protected_bytes = encode_cbor(&CborValue::Map(vec![(
        CborValue::Unsigned(1),
        cose_int(cose_alg),
    )]));
    let protected = CborValue::Bytes(protected_bytes);
    let structure = CborValue::Array(vec![
        text("Signature1"),
        protected.clone(),
        CborValue::Bytes(Vec::new()),
        CborValue::Bytes(payload.clone()),
    ]);
    let signature = sign(&encode_cbor(&structure))?;
    Ok(CborValue::Array(vec![
        protected,
        headers,
        if detached {
            CborValue::Null
        } else {
            CborValue::Bytes(payload)
        },
        CborValue::Bytes(signature),
    ]))
}

fn sign1_with(
    sign: impl FnOnce(&[u8]) -> Result<[u8; 64], String>,
    payload: Vec<u8>,
    headers: CborValue,
    detached: bool,
) -> Result<CborValue, String> {
    sign1_agile(-7, |msg| sign(msg).map(|s| s.to_vec()), payload, headers, detached)
}

fn sign1(key: &Es256KeyPair, payload: Vec<u8>, headers: CborValue, detached: bool) -> CborValue {
    sign1_with(|msg| Ok(key.sign_es256(msg)), payload, headers, detached)
        .expect("in-memory ES256 signing is infallible")
}

fn issuer_signed(namespace: &str, items: Vec<CborValue>, auth: CborValue) -> CborValue {
    map([
        (
            "nameSpaces",
            CborValue::Map(vec![(text(namespace), CborValue::Array(items))]),
        ),
        ("issuerAuth", auth),
    ])
}

/// Issues `IssuerSigned` bound to a caller-supplied holder P-256 public key (e.g., from Secure
/// Enclave or AndroidKeyStore) and a provisioned document signer certificate chain.
/// Timestamps are RFC 3339 UTC date-times. Each salt is generated by the caller's OS CSPRNG.
pub fn issue_holder_bound_mdoc_with_public_key(
    bindings: &SheetClaimBindings,
    options: &MdocOptions,
    issuer: &Es256KeyPair,
    holder_public_key: &P256PublicKey,
    certificate_chain: &[Vec<u8>],
    validity: [&str; 2],
    salts: &[[u8; 16]],
) -> Result<Vec<u8>, String> {
    if certificate_chain.is_empty() || salts.len() != bindings.claims.len() {
        return Err(
            "mdoc issuance requires a signer certificate chain and a salt for each claim".into(),
        );
    }
    let [issued, expires] = validity;
    let mut items = Vec::new();
    let mut digests = Vec::new();
    let mut names = BTreeSet::new();
    for (index, (claim, salt)) in bindings.claims.iter().zip(salts).enumerate() {
        if !names.insert(&claim.path_str) {
            return Err("Duplicate mdoc element identifier".into());
        }
        let id = CborValue::Unsigned(index as u64);
        let item = tagged_bytes(&map([
            ("digestID", id.clone()),
            ("random", CborValue::Bytes(salt.to_vec())),
            ("elementIdentifier", text(&claim.path_str)),
            ("elementValue", claim_value_to_cbor(&claim.value)),
        ]));
        digests.push((id, CborValue::Bytes(sha256(&encode_cbor(&item)).to_vec())));
        items.push(item);
    }
    let key = holder_public_key.to_cose_key();
    let date = |value| CborValue::Tag(0, Box::new(text(value)));
    let mso = tagged_bytes(&map([
        ("version", text("1.0")),
        ("digestAlgorithm", text("SHA-256")),
        (
            "valueDigests",
            CborValue::Map(vec![(text(&options.name_space), CborValue::Map(digests))]),
        ),
        ("deviceKeyInfo", map([("deviceKey", key)])),
        ("docType", text(&options.doc_type)),
        (
            "validityInfo",
            map([
                ("signed", date(issued)),
                ("validFrom", date(issued)),
                ("validUntil", date(expires)),
            ]),
        ),
    ]));
    let x5chain = match certificate_chain {
        [certificate] => CborValue::Bytes(certificate.clone()),
        chain => CborValue::Array(chain.iter().cloned().map(CborValue::Bytes).collect()),
    };
    let auth = sign1(
        issuer,
        encode_cbor(&mso),
        CborValue::Map(vec![(CborValue::Unsigned(33), x5chain)]),
        false,
    );
    Ok(encode_cbor(&issuer_signed(
        &options.name_space,
        items,
        auth,
    )))
}

/// Issues `IssuerSigned` with a holder device keypair and a caller-provisioned document signer chain.
/// Timestamps are RFC 3339 UTC date-times. Each salt is generated by the caller's OS CSPRNG.
pub fn issue_holder_bound_mdoc(
    bindings: &SheetClaimBindings,
    options: &MdocOptions,
    issuer: &Es256KeyPair,
    holder: &Es256KeyPair,
    certificate_chain: &[Vec<u8>],
    validity: [&str; 2],
    salts: &[[u8; 16]],
) -> Result<Vec<u8>, String> {
    issue_holder_bound_mdoc_with_public_key(
        bindings,
        options,
        issuer,
        &P256PublicKey::from_keypair(holder),
        certificate_chain,
        validity,
        salts,
    )
}

fn decode_mso_from_issuer_auth(auth: &CborValue) -> Result<CborValue, String> {
    let payload = crate::sd_jwt_import::unwrap_cose_sign1_array(auth)
        .and_then(|fields| fields.get(2))
        .and_then(CborValue::as_bytes)
        .ok_or("Missing Mobile Security Object")?;
    let CborValue::Tag(24, embedded) = decode_cbor(payload)? else {
        return Err("Invalid Mobile Security Object bytes".into());
    };
    decode_cbor(
        embedded
            .as_bytes()
            .ok_or("Invalid Mobile Security Object bytes")?,
    )
}

fn openid4vp_handover_transcript(client_id: &str, nonce: &str, response_uri: &str) -> CborValue {
    let handover_info = CborValue::Array(vec![
        text(client_id),
        text(nonce),
        CborValue::Null,
        text(response_uri),
    ]);
    let handover = CborValue::Array(vec![
        text("OpenID4VPHandover"),
        CborValue::Bytes(sha256(&encode_cbor(&handover_info)).to_vec()),
    ]);
    CborValue::Array(vec![CborValue::Null, CborValue::Null, handover])
}

/// Builds an ISO `DeviceResponse` bound to an OpenID4VP 1.0 unencrypted redirect handover using an
/// external [`DeviceKeySigner`] (such as Secure Enclave or AndroidKeyStore) so the holder private
/// key never leaves hardware protection.
pub fn present_holder_bound_mdoc_with_signer(
    encoded_issuer_signed: &[u8],
    options: &MdocOptions,
    selected: &BTreeSet<String>,
    client_id: &str,
    nonce: &str,
    response_uri: &str,
    signer: &dyn DeviceKeySigner,
) -> Result<Vec<u8>, String> {
    let stored = decode_cbor(encoded_issuer_signed)?;
    let auth = stored.map_get("issuerAuth").ok_or("Missing issuerAuth")?;
    let mso = decode_mso_from_issuer_auth(auth)?;
    let key = mso
        .map_get("deviceKeyInfo")
        .and_then(|info| info.map_get("deviceKey"))
        .ok_or("Missing mdoc holder key")?;
    let expected_holder = signer.public_key()?;
    if mso.map_get("docType").and_then(CborValue::as_text) != Some(options.doc_type.as_str())
        || key.map_get_int(-2).and_then(CborValue::as_bytes) != Some(expected_holder.x.as_slice())
        || key.map_get_int(-3).and_then(CborValue::as_bytes) != Some(expected_holder.y.as_slice())
    {
        return Err("The mdoc profile or holder key does not match the issued credential".into());
    }
    let items = stored
        .map_get("nameSpaces")
        .and_then(|value| value.map_get(&options.name_space))
        .and_then(CborValue::as_array)
        .ok_or("Missing issuer namespace")?;
    let mut unmatched = selected.clone();
    let mut disclosed = Vec::new();
    for item in items {
        let CborValue::Tag(24, embedded) = item else {
            return Err("Invalid IssuerSignedItemBytes".into());
        };
        let decoded = decode_cbor(embedded.as_bytes().ok_or("Invalid IssuerSignedItemBytes")?)?;
        let name = decoded
            .map_get("elementIdentifier")
            .and_then(CborValue::as_text)
            .ok_or("Missing mdoc element identifier")?;
        if unmatched.remove(name) {
            disclosed.push(item.clone());
        }
    }
    if !unmatched.is_empty() {
        return Err("A selected mdoc element is unavailable".into());
    }
    let transcript = openid4vp_handover_transcript(client_id, nonce, response_uri);
    let namespaces = tagged_bytes(&CborValue::Map(Vec::new()));
    let authentication = tagged_bytes(&CborValue::Array(vec![
        text("DeviceAuthentication"),
        transcript,
        text(&options.doc_type),
        namespaces.clone(),
    ]));
    let signature = sign1_with(
        |msg| signer.sign_es256(msg),
        encode_cbor(&authentication),
        CborValue::Map(Vec::new()),
        true,
    )?;
    let document = map([
        ("docType", text(&options.doc_type)),
        (
            "issuerSigned",
            issuer_signed(&options.name_space, disclosed, auth.clone()),
        ),
        (
            "deviceSigned",
            map([
                ("nameSpaces", namespaces),
                ("deviceAuth", map([("deviceSignature", signature)])),
            ]),
        ),
    ]);
    Ok(encode_cbor(&map([
        ("version", text("1.0")),
        ("documents", CborValue::Array(vec![document])),
        ("status", CborValue::Unsigned(0)),
    ])))
}

/// Builds an ISO `DeviceResponse` bound to an OpenID4VP 1.0 unencrypted redirect handover.
pub fn present_holder_bound_mdoc(
    encoded_issuer_signed: &[u8],
    options: &MdocOptions,
    selected: &BTreeSet<String>,
    client_id: &str,
    nonce: &str,
    response_uri: &str,
    holder: &Es256KeyPair,
) -> Result<Vec<u8>, String> {
    present_holder_bound_mdoc_with_signer(
        encoded_issuer_signed,
        options,
        selected,
        client_id,
        nonce,
        response_uri,
        holder,
    )
}

/// Algorithm-agile COSE_Sign1 verifier for ISO 18013-5 mDOC `deviceSignature`.
pub trait CoseDeviceVerifier {
    /// Expected COSE algorithm identifier (e.g. `-7` for ES256, `-49` for ML-DSA-65).
    fn cose_alg(&self) -> i128;

    /// Verifies `signature` over the CBOR-encoded `Sig_structure`.
    fn verify_cose_sig_structure(&self, sig_structure: &[u8], signature: &[u8]) -> bool;
}

impl CoseDeviceVerifier for P256PublicKey {
    fn cose_alg(&self) -> i128 {
        -7
    }

    fn verify_cose_sig_structure(&self, sig_structure: &[u8], signature: &[u8]) -> bool {
        let Ok(sig): Result<[u8; 64], _> = signature.try_into() else {
            return false;
        };
        verify_es256(&self.x, &self.y, sig_structure, &sig)
    }
}

/// Verifies `deviceSigned.deviceAuth.deviceSignature` inside a single-document `DeviceResponse`
/// against the holder `deviceKey` embedded in `MSO.deviceKeyInfo` and the OpenID4VP 1.0 handover.
/// Returns the verified holder [`P256PublicKey`] on success.
pub fn verify_mdoc_device_signature(
    device_response_bytes: &[u8],
    client_id: &str,
    nonce: &str,
    response_uri: &str,
) -> Result<P256PublicKey, String> {
    verify_mdoc_device_signature_with_verifier(
        device_response_bytes,
        client_id,
        nonce,
        response_uri,
        P256PublicKey::from_cose_key,
    )
}

/// Algorithm-agile variant of [`verify_mdoc_device_signature`] using a caller-supplied COSE key parser
/// and [`CoseDeviceVerifier`].
pub fn verify_mdoc_device_signature_with_verifier<V: CoseDeviceVerifier>(
    device_response_bytes: &[u8],
    client_id: &str,
    nonce: &str,
    response_uri: &str,
    parse_device_key: impl FnOnce(&CborValue) -> Result<V, String>,
) -> Result<V, String> {
    let root = decode_cbor(device_response_bytes)?;
    let docs = root
        .map_get("documents")
        .and_then(CborValue::as_array)
        .filter(|docs| docs.len() == 1)
        .ok_or("Expected a DeviceResponse with exactly one document")?;
    let doc = &docs[0];
    let doc_type = doc
        .map_get("docType")
        .and_then(CborValue::as_text)
        .ok_or("Missing docType in DeviceResponse document")?;
    let issuer_signed = doc
        .map_get("issuerSigned")
        .ok_or("Missing issuerSigned in DeviceResponse document")?;
    let auth = issuer_signed
        .map_get("issuerAuth")
        .ok_or("Missing issuerAuth in issuerSigned")?;
    let mso = decode_mso_from_issuer_auth(auth)?;
    if mso.map_get("docType").and_then(CborValue::as_text) != Some(doc_type) {
        return Err("MSO docType does not match document docType".into());
    }
    let device_key = parse_device_key(
        mso.map_get("deviceKeyInfo")
            .and_then(|info| info.map_get("deviceKey"))
            .ok_or("Missing deviceKey in MSO")?,
    )?;
    let device_signed = doc
        .map_get("deviceSigned")
        .ok_or("Missing deviceSigned in DeviceResponse document")?;
    let namespaces = device_signed
        .map_get("nameSpaces")
        .ok_or("Missing deviceSigned.nameSpaces")?;
    let cose_sig = device_signed
        .map_get("deviceAuth")
        .and_then(|da| da.map_get("deviceSignature"))
        .and_then(crate::sd_jwt_import::unwrap_cose_sign1_array)
        .ok_or("Missing COSE_Sign1 deviceSignature")?;
    let protected = cose_sig[0]
        .as_bytes()
        .ok_or("deviceSignature protected header must be bytes")?;
    let protected_map = decode_cbor(protected)?;
    let alg = protected_map.map_get_int(1).and_then(|v| match v {
        CborValue::Unsigned(u) => Some(*u as i128),
        CborValue::Negative(n) => Some(*n),
        _ => None,
    });
    if alg != Some(device_key.cose_alg()) {
        return Err(format!(
            "Unsupported deviceSignature algorithm (expected COSE alg = {})",
            device_key.cose_alg()
        ));
    }
    if cose_sig[2] != CborValue::Null {
        return Err("deviceSignature must use a detached (null) payload".into());
    }
    let sig_bytes = cose_sig[3]
        .as_bytes()
        .ok_or("deviceSignature signature must be bytes")?;

    let transcript = openid4vp_handover_transcript(client_id, nonce, response_uri);
    let authentication = tagged_bytes(&CborValue::Array(vec![
        text("DeviceAuthentication"),
        transcript,
        text(doc_type),
        namespaces.clone(),
    ]));
    let sig_structure = CborValue::Array(vec![
        text("Signature1"),
        CborValue::Bytes(protected.to_vec()),
        CborValue::Bytes(Vec::new()),
        CborValue::Bytes(encode_cbor(&authentication)),
    ]);
    if !device_key.verify_cose_sig_structure(&encode_cbor(&sig_structure), sig_bytes) {
        return Err("mDOC deviceSignature verification failed".into());
    }
    Ok(device_key)
}

/// Parses a stored `IssuerSigned` CBOR blob directly (without requiring a `DeviceResponse` wrapper
/// or a parallel SD-JWT copy), validating every `IssuerSignedItem` digest against the MSO.
pub fn parse_issuer_signed_mdoc(
    encoded_issuer_signed: &[u8],
) -> Result<ParsedIssuerSignedMdoc, String> {
    let root = decode_cbor(encoded_issuer_signed)?;
    let auth = root.map_get("issuerAuth").ok_or("Missing issuerAuth")?;
    let auth_arr = crate::sd_jwt_import::unwrap_cose_sign1_array(auth)
        .ok_or("issuerAuth must be a 4-element COSE_Sign1 array")?;
    let x5chain = match auth_arr[1].map_get_int(33) {
        Some(CborValue::Bytes(cert)) => vec![cert.clone()],
        Some(CborValue::Array(certs)) => certs
            .iter()
            .map(|c| {
                c.as_bytes()
                    .map(ToOwned::to_owned)
                    .ok_or_else(|| "Invalid certificate entry in x5chain".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => Vec::new(),
    };

    let mso = decode_mso_from_issuer_auth(auth)?;
    match mso.map_get("digestAlgorithm").and_then(CborValue::as_text) {
        Some("SHA-256") => {}
        Some(other) => return Err(format!("Unsupported MSO digestAlgorithm: {other}")),
        None => return Err("MSO missing digestAlgorithm".into()),
    }
    let doc_type = mso
        .map_get("docType")
        .and_then(CborValue::as_text)
        .ok_or("MSO missing docType")?
        .to_string();
    let device_key = mso
        .map_get("deviceKeyInfo")
        .and_then(|info| info.map_get("deviceKey"))
        .map(P256PublicKey::from_cose_key)
        .transpose()?;
    let validity = mso.map_get("validityInfo");
    let signed_at = validity
        .and_then(|v| v.map_get("signed"))
        .and_then(CborValue::as_text)
        .map(ToOwned::to_owned);
    let valid_from = validity
        .and_then(|v| v.map_get("validFrom"))
        .and_then(CborValue::as_text)
        .map(ToOwned::to_owned);
    let valid_until = validity
        .and_then(|v| v.map_get("validUntil"))
        .and_then(CborValue::as_text)
        .map(ToOwned::to_owned);

    let mut mso_digests: BTreeMap<String, BTreeMap<i128, Vec<u8>>> = BTreeMap::new();
    if let Some(CborValue::Map(ns_digests)) = mso.map_get("valueDigests") {
        for (ns_k, ns_v) in ns_digests {
            if let (Some(ns_name), CborValue::Map(id_map)) = (ns_k.as_text(), ns_v) {
                let mut inner = BTreeMap::new();
                for (id_k, digest_v) in id_map {
                    let id_int = match id_k {
                        CborValue::Unsigned(u) => Some(*u as i128),
                        CborValue::Negative(n) => Some(*n),
                        _ => None,
                    };
                    if let (Some(id), Some(db)) = (id_int, digest_v.as_bytes()) {
                        inner.insert(id, db.to_vec());
                    }
                }
                mso_digests.insert(ns_name.to_string(), inner);
            }
        }
    }

    let CborValue::Map(ns_entries) = root
        .map_get("nameSpaces")
        .ok_or("Missing nameSpaces in IssuerSigned")?
    else {
        return Err("IssuerSigned nameSpaces must be a CBOR map".into());
    };

    let mut claims = Vec::new();
    let mut digests_verified = 0usize;
    let mut digests_total = 0usize;
    let mut seen_ids = BTreeSet::new();
    let mut seen_digests: BTreeSet<(String, i128)> = BTreeSet::new();
    for (ns_key, items_val) in ns_entries {
        let ns_name = ns_key
            .as_text()
            .ok_or("IssuerSigned nameSpaces key must be text")?;
        let items = items_val
            .as_array()
            .ok_or("IssuerSigned namespace items must be a CBOR array")?;
        for tagged_item in items {
            let CborValue::Tag(24, embedded) = tagged_item else {
                return Err("Invalid IssuerSignedItemBytes".into());
            };
            let raw = embedded
                .as_bytes()
                .ok_or("Tag(24) IssuerSignedItem must wrap bytes")?;
            let item_cbor = decode_cbor(raw)?;
            let elem_id = item_cbor
                .map_get("elementIdentifier")
                .and_then(CborValue::as_text)
                .ok_or("IssuerSignedItem missing elementIdentifier")?;
            let elem_val = item_cbor
                .map_get("elementValue")
                .ok_or("IssuerSignedItem missing elementValue")?;
            let digest_id = item_cbor.map_get("digestID").and_then(|v| match v {
                CborValue::Unsigned(u) => Some(*u as i128),
                CborValue::Negative(n) => Some(*n),
                _ => None,
            });
            digests_total += 1;
            let digest_verified = if let Some(id) = digest_id
                && seen_digests.insert((ns_name.to_string(), id))
                && let Some(ns_map) = mso_digests.get(ns_name)
                && let Some(expected_digest) = ns_map.get(&id)
            {
                let actual = sha256(&encode_cbor(tagged_item));
                let ok = actual.as_slice() == expected_digest.as_slice();
                if ok {
                    digests_verified += 1;
                }
                Some(ok)
            } else {
                Some(false)
            };
            let path = if seen_ids.insert(elem_id.to_string()) {
                elem_id.to_string()
            } else {
                format!("{ns_name}.{elem_id}")
            };
            claims.push(ParsedClaim {
                mdoc_element: Some((ns_name.to_string(), elem_id.to_string())),
                sd_jwt_path: None,
                path,
                value: elem_val.to_claim_value(),
                selective: true,
                disclose: true,
                digest_verified,
            });
        }
    }

    Ok(ParsedIssuerSignedMdoc {
        doc_type,
        device_key,
        signed_at,
        valid_from,
        valid_until,
        x5chain,
        digests_verified,
        digests_total,
        claims,
    })
}

fn build_device_response(
    doc_type: &str,
    name_space: &str,
    items: Vec<CborValue>,
    issuer_auth: &CborValue,
) -> Vec<u8> {
    let ns_map = CborValue::Map(vec![(
        CborValue::Text(name_space.to_string()),
        CborValue::Array(items),
    )]);
    let issuer_signed = CborValue::Map(vec![
        (CborValue::Text("nameSpaces".to_string()), ns_map),
        (
            CborValue::Text("issuerAuth".to_string()),
            issuer_auth.clone(),
        ),
    ]);
    let document = CborValue::Map(vec![
        (
            CborValue::Text("docType".to_string()),
            CborValue::Text(doc_type.to_string()),
        ),
        (CborValue::Text("issuerSigned".to_string()), issuer_signed),
    ]);
    let response = CborValue::Map(vec![
        (
            CborValue::Text("version".to_string()),
            CborValue::Text("1.0".to_string()),
        ),
        (
            CborValue::Text("documents".to_string()),
            CborValue::Array(vec![document]),
        ),
        (
            CborValue::Text("status".to_string()),
            CborValue::Unsigned(0),
        ),
    ]);
    encode_cbor(&response)
}

fn to_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Issues an ISO/IEC 18013-5 mDOC `DeviceResponse` (and selective presentation) from `bindings`.
pub fn issue_mdoc(
    bindings: &SheetClaimBindings,
    options: &MdocOptions,
    issuer_key: &Es256KeyPair,
) -> MdocOutput {
    issue_mdoc_with_signer(bindings, options, issuer_key)
        .expect("in-memory ES256 mDOC signing is infallible")
}

/// Algorithm-agile variant of [`issue_mdoc`] accepting any [`CoseSigner`] (e.g. `ES256` `-7`, `ML-DSA-65` `-49`).
pub fn issue_mdoc_with_signer(
    bindings: &SheetClaimBindings,
    options: &MdocOptions,
    signer: &(impl CoseSigner + ?Sized),
) -> Result<MdocOutput, String> {
    let doc_type = resolve_doc_type(bindings, &options.doc_type);
    let name_space = if options.name_space.trim().is_empty() {
        "org.iso.18013.5.1".to_string()
    } else {
        options.name_space.clone()
    };

    let mut all_items: Vec<CborValue> = Vec::new();
    let mut disclosed_items_vec: Vec<CborValue> = Vec::new();
    let mut digest_entries: Vec<(CborValue, CborValue)> = Vec::new();

    for (idx, claim) in bindings.claims.iter().enumerate() {
        if matches!(claim.path_str.as_str(), "vct" | "iss" | "docType") {
            continue;
        }
        let digest_id = idx as u64;
        let item_map = CborValue::Map(vec![
            (
                CborValue::Text("digestID".to_string()),
                CborValue::Unsigned(digest_id),
            ),
            (
                CborValue::Text("random".to_string()),
                CborValue::Bytes(item_random_bytes()),
            ),
            (
                CborValue::Text("elementIdentifier".to_string()),
                CborValue::Text(claim.path_str.clone()),
            ),
            (
                CborValue::Text("elementValue".to_string()),
                claim_value_to_cbor(&claim.value),
            ),
        ]);
        let item_bytes = encode_cbor(&item_map);
        let tagged = CborValue::Tag(24, Box::new(CborValue::Bytes(item_bytes)));
        let digest = sha256(&encode_cbor(&tagged));
        digest_entries.push((
            CborValue::Unsigned(digest_id),
            CborValue::Bytes(digest.to_vec()),
        ));

        if !claim.selective || claim.disclose {
            disclosed_items_vec.push(tagged.clone());
        }
        all_items.push(tagged);
    }

    let value_digests = CborValue::Map(vec![(
        CborValue::Text(name_space.clone()),
        CborValue::Map(digest_entries),
    )]);
    let mso = CborValue::Map(vec![
        (
            CborValue::Text("version".to_string()),
            CborValue::Text("1.0".to_string()),
        ),
        (
            CborValue::Text("digestAlgorithm".to_string()),
            CborValue::Text("SHA-256".to_string()),
        ),
        (CborValue::Text("valueDigests".to_string()), value_digests),
        (
            CborValue::Text("docType".to_string()),
            CborValue::Text(doc_type.clone()),
        ),
    ]);
    let mso_tagged = CborValue::Tag(24, Box::new(CborValue::Bytes(encode_cbor(&mso))));
    let payload_bytes = encode_cbor(&mso_tagged);

    let issuer_auth = sign1_agile(
        signer.cose_alg(),
        |tbs| signer.sign_cose_sig_structure(tbs),
        payload_bytes,
        CborValue::Map(Vec::new()),
        false,
    )?;

    let total_items = all_items.len();
    let disclosed_items = disclosed_items_vec.len();
    let device_response_all =
        build_device_response(&doc_type, &name_space, all_items, &issuer_auth);
    let device_response_presentation =
        build_device_response(&doc_type, &name_space, disclosed_items_vec, &issuer_auth);

    let base64url_all = base64url_encode(&device_response_all);
    let base64url_presentation = base64url_encode(&device_response_presentation);
    let hex_presentation = to_hex_lower(&device_response_presentation);

    Ok(MdocOutput {
        doc_type,
        name_space,
        total_items,
        disclosed_items,
        device_response_all,
        device_response_presentation,
        base64url_all,
        base64url_presentation,
        hex_presentation,
    })
}

/// Extracts convention-based bindings from `slide_id` and issues an ISO/IEC 18013-5 mDOC.
pub fn issue_sheet_mdoc(
    presentation: &Presentation,
    slide_id: SlideId,
    options: &MdocOptions,
    issuer_key: &Es256KeyPair,
) -> Option<MdocOutput> {
    let bindings = extract_sheet_claims(presentation, slide_id)?;
    Some(issue_mdoc(&bindings, options, issuer_key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sd_jwt_binding::{BindingSource, BoundClaim};
    use crate::sd_jwt_import::{ParsedCredentialFormat, parse_mdoc_bytes};
    use std::collections::BTreeMap;

    #[test]
    fn issue_and_parse_mdoc_roundtrip() {
        let bindings = SheetClaimBindings {
            slide: SlideId(1),
            claims: vec![
                BoundClaim {
                    path: vec!["vct".into()],
                    path_str: "vct".into(),
                    selective: false,
                    value: ClaimValue::String("org.iso.18013.5.1.mDL".into()),
                    disclose: true,
                    source: BindingSource::Cell { row: 0, column: 1 },
                },
                BoundClaim {
                    path: vec!["family_name".into()],
                    path_str: "family_name".into(),
                    selective: true,
                    value: ClaimValue::String("Yamada".into()),
                    disclose: true,
                    source: BindingSource::Cell { row: 1, column: 1 },
                },
                BoundClaim {
                    path: vec!["birth_date".into()],
                    path_str: "birth_date".into(),
                    selective: true,
                    value: ClaimValue::String("1990-01-01".into()),
                    disclose: false,
                    source: BindingSource::Cell { row: 2, column: 1 },
                },
            ],
            disclosures: BTreeMap::new(),
        };

        let issuer = Es256KeyPair::demo_issuer_key();
        let out = issue_mdoc(&bindings, &MdocOptions::default(), &issuer);
        assert_eq!(out.total_items, 2);
        assert_eq!(out.disclosed_items, 1);

        let parsed = parse_mdoc_bytes(&out.device_response_presentation, None).unwrap();
        assert_eq!(parsed.format, ParsedCredentialFormat::Mdoc);
        assert_eq!(parsed.vct_or_doctype, "org.iso.18013.5.1.mDL");
        assert_eq!(parsed.signature_valid, Some(true));
        assert_eq!(parsed.digests_verified, 1);
        assert_eq!(parsed.digests_total, 1);
        assert_eq!(parsed.claims.len(), 1);
        assert_eq!(parsed.claims[0].path, "family_name");
    }

    struct MockHardwareDerSigner {
        key: Es256KeyPair,
    }

    impl DeviceKeySigner for MockHardwareDerSigner {
        fn public_key(&self) -> Result<P256PublicKey, String> {
            let sec1 = P256PublicKey::from_keypair(&self.key).to_uncompressed_sec1();
            P256PublicKey::from_uncompressed_sec1(&sec1)
        }

        fn sign_es256(&self, payload: &[u8]) -> Result<[u8; 64], String> {
            use p256::ecdsa::{DerSignature, SigningKey, signature::Signer};

            let signing_key = SigningKey::from_slice(&self.key.d).expect("valid test key");
            let der: DerSignature = signing_key.sign(payload);
            der_ecdsa_p256_to_raw(der.as_bytes())
        }
    }

    #[test]
    fn p256_public_key_roundtrips_sec1_and_cose_key_and_rejects_off_curve() {
        let kp = Es256KeyPair::demo_holder_key();
        let pk = P256PublicKey::from_keypair(&kp);
        let sec1 = pk.to_uncompressed_sec1();
        assert_eq!(P256PublicKey::from_uncompressed_sec1(&sec1).unwrap(), pk);

        let cose = pk.to_cose_key();
        assert_eq!(P256PublicKey::from_cose_key(&cose).unwrap(), pk);

        let mut bad_sec1 = sec1;
        bad_sec1[64] ^= 0x01;
        assert!(P256PublicKey::from_uncompressed_sec1(&bad_sec1).is_err());
        assert!(P256PublicKey::from_uncompressed_sec1(&[0x04; 64]).is_err());
        assert!(der_ecdsa_p256_to_raw(&[0x30, 0x00]).is_err());
    }

    #[test]
    fn hardware_signer_issues_parses_presents_and_verifies_mdoc() {
        let issuer = Es256KeyPair::demo_issuer_key();
        let hardware = MockHardwareDerSigner {
            key: Es256KeyPair::demo_holder_key(),
        };
        let holder_pub = hardware.public_key().unwrap();
        let bindings = SheetClaimBindings {
            slide: SlideId(0),
            claims: vec![
                BoundClaim {
                    path: vec!["name".into()],
                    path_str: "name".into(),
                    selective: true,
                    value: ClaimValue::String("山田 太郎".into()),
                    disclose: true,
                    source: BindingSource::Cell { row: 0, column: 0 },
                },
                BoundClaim {
                    path: vec!["birth_date".into()],
                    path_str: "birth_date".into(),
                    selective: true,
                    value: ClaimValue::String("19900101".into()),
                    disclose: true,
                    source: BindingSource::Cell { row: 1, column: 0 },
                },
                BoundClaim {
                    path: vec!["my_number".into()],
                    path_str: "my_number".into(),
                    selective: true,
                    value: ClaimValue::String("123456789012".into()),
                    disclose: false,
                    source: BindingSource::Cell { row: 2, column: 0 },
                },
            ],
            disclosures: BTreeMap::new(),
        };
        let opts = MdocOptions {
            doc_type: "dev.sorane.card-evidence.mynumber.1".into(),
            name_space: "dev.sorane.card-evidence.mynumber.1".into(),
        };
        let salts = [[0x11u8; 16], [0x22u8; 16], [0x33u8; 16]];
        let cert = vec![0x30, 0x82, 0x01, 0x00];

        let issuer_signed = issue_holder_bound_mdoc_with_public_key(
            &bindings,
            &opts,
            &issuer,
            &holder_pub,
            &[cert.clone()],
            ["2026-12-02T00:00:00Z", "2027-12-02T00:00:00Z"],
            &salts,
        )
        .unwrap();

        let inspected = parse_issuer_signed_mdoc(&issuer_signed).unwrap();
        assert_eq!(inspected.doc_type, opts.doc_type);
        assert_eq!(inspected.device_key, Some(holder_pub));
        assert_eq!(inspected.signed_at.as_deref(), Some("2026-12-02T00:00:00Z"));
        assert_eq!(
            inspected.valid_until.as_deref(),
            Some("2027-12-02T00:00:00Z")
        );
        assert_eq!(inspected.x5chain, vec![cert]);
        assert_eq!(inspected.digests_total, 3);
        assert_eq!(inspected.digests_verified, 3);
        assert_eq!(inspected.claims.len(), 3);

        let selected = BTreeSet::from(["name".to_string(), "birth_date".to_string()]);
        let client_id = "x509_san_dns:verifier.example";
        let nonce = "n-hardware-test-123";
        let response_uri = "https://verifier.example/direct_post";

        let device_response = present_holder_bound_mdoc_with_signer(
            &issuer_signed,
            &opts,
            &selected,
            client_id,
            nonce,
            response_uri,
            &hardware,
        )
        .unwrap();

        // Issuer signature and selective disclosure digests verify (my_number omitted).
        let parsed = parse_mdoc_bytes(&device_response, None).unwrap();
        assert_eq!(parsed.vct_or_doctype, opts.doc_type);
        assert_eq!(parsed.signature_valid, Some(true));
        assert_eq!(parsed.digests_total, 2);
        assert_eq!(parsed.digests_verified, 2);
        assert_eq!(parsed.claims.len(), 2);
        assert!(parsed.claims.iter().all(|c| c.path != "my_number"));

        // Hardware DeviceAuthentication signature verifies for exact handover, fails on tampering.
        let verified_key =
            verify_mdoc_device_signature(&device_response, client_id, nonce, response_uri).unwrap();
        assert_eq!(verified_key, holder_pub);
        assert!(
            verify_mdoc_device_signature(&device_response, client_id, "wrong-nonce", response_uri)
                .is_err()
        );
        assert!(
            verify_mdoc_device_signature(
                &device_response,
                "x509_san_dns:evil.example",
                nonce,
                response_uri,
            )
            .is_err()
        );

        // Wrong hardware key cannot present a credential bound to a different device key.
        let wrong_signer = MockHardwareDerSigner {
            key: Es256KeyPair::from_secret_bytes([7u8; 32]).unwrap(),
        };
        assert!(
            present_holder_bound_mdoc_with_signer(
                &issuer_signed,
                &opts,
                &selected,
                client_id,
                nonce,
                response_uri,
                &wrong_signer,
            )
            .is_err()
        );
    }

    #[test]
    fn cose_encrypt0_cbor_roundtrip_and_validation() {
        let kid = b"device-storage-key-1";
        let iv = [0xA5u8; 12];
        let fake_ct = vec![0x42u8; 48];
        let encoded = encode_cose_encrypt0(kid, &iv, &fake_ct);
        assert!(is_cose_encrypt0(&encoded));

        let decoded = decode_cose_encrypt0(&encoded).unwrap();
        assert_eq!(decoded.alg, COSE_ALG_A256GCM);
        assert_eq!(decoded.kid, kid);
        assert_eq!(decoded.iv, iv);
        assert_eq!(decoded.protected, cose_encrypt0_protected_a256gcm());
        assert_eq!(decoded.ciphertext, fake_ct);

        let aad = cose_encrypt0_aad(&decoded.protected, b"sorane-docs:mdoc-store:v1");
        let aad_cbor = decode_cbor(&aad).unwrap();
        let arr = aad_cbor.as_array().unwrap();
        assert_eq!(arr.len(), 3);
        assert_eq!(arr[0].as_text(), Some("Encrypt0"));
        assert_eq!(arr[1].as_bytes(), Some(decoded.protected.as_slice()));
        assert_eq!(arr[2].as_bytes(), Some(b"sorane-docs:mdoc-store:v1".as_slice()));

        // Reject truncated ciphertext (< 16-byte GCM tag).
        let short = encode_cose_encrypt0(kid, &iv, &[1u8; 8]);
        assert!(decode_cose_encrypt0(&short).is_err());

        // Reject non-Tag-16 CBOR.
        let untagged = encode_cbor(&CborValue::Array(vec![]));
        assert!(!is_cose_encrypt0(&untagged));
        assert!(decode_cose_encrypt0(&untagged).is_err());
    }

    #[test]
    fn pqc_cose_alg_minus49_mdoc_issue_and_verify_roundtrips() {
        use crate::sd_jwt_binding::{BoundClaim, ClaimValue, SheetClaimBindings};
        use crate::sd_jwt_import::parse_mdoc_bytes_with_verifier;

        struct MockPqcMldsa65 {
            pub_bytes: Vec<u8>,
        }
        impl CoseSigner for MockPqcMldsa65 {
            fn cose_alg(&self) -> i128 {
                -49 // ML-DSA-65
            }
            fn sign_cose_sig_structure(&self, sig_structure: &[u8]) -> Result<Vec<u8>, String> {
                let mut sig = vec![0xD5; 3309];
                let d = sha256(sig_structure);
                sig[..32].copy_from_slice(&d);
                Ok(sig)
            }
        }
        impl CoseDeviceVerifier for MockPqcMldsa65 {
            fn cose_alg(&self) -> i128 {
                -49
            }
            fn verify_cose_sig_structure(&self, sig_structure: &[u8], signature: &[u8]) -> bool {
                signature.len() == 3309 && signature[..32] == sha256(sig_structure)
            }
        }

        let dev_key = CoseDeviceKey::Akp {
            alg: -49,
            pub_bytes: vec![0xAB; 1952],
        };
        let decoded_dev = CoseDeviceKey::from_cose_key(&dev_key.to_cose_key()).unwrap();
        assert_eq!(decoded_dev, dev_key);
        assert_eq!(decoded_dev.cose_alg(), -49);

        let signer = MockPqcMldsa65 {
            pub_bytes: vec![0xAB; 1952],
        };
        let bindings = SheetClaimBindings {
            slide: SlideId(1),
            claims: vec![BoundClaim {
                path: vec!["given_name".into()],
                path_str: "given_name".to_string(),
                value: ClaimValue::String("Sorane".to_string()),
                selective: true,
                disclose: true,
                source: BindingSource::Cell { row: 0, column: 1 },
            }],
            disclosures: BTreeMap::new(),
        };
        let out = issue_mdoc_with_signer(&bindings, &MdocOptions::default(), &signer).unwrap();
        let parsed = parse_mdoc_bytes_with_verifier(&out.device_response_all, Some(&signer)).unwrap();
        assert_eq!(parsed.signature_valid, Some(true));
        assert_eq!(parsed.digests_verified, 1);
        let _ = &signer.pub_bytes;
    }
}
