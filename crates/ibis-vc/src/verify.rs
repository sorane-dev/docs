// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Verifying an SD-JWT or SD-JWT+KB the way RFC 9901 section 7 says (K0072 R8): the issuer's signature with a key the user gave, every Disclosure
//! referred to once, `exp`/`nbf`, and for the Key Binding JWT its `typ`, its signature with the key in `cnf.jwk`, `sd_hash`, `aud` and `nonce`. Every
//! check that fails is listed, so the screen shows "could not be verified" with the reasons instead of showing the values as right.

use crate::sd_jwt::{base64url_decode, verify_es256};
use crate::sd_jwt_binding::ClaimValue;
use crate::sd_jwt_import::{
    CborValue, ParsedCredential, decode_cbor, decode_mdoc_text, parse_p256_public_coords_from_jwk,
    parse_sd_jwt, parse_single_mdoc_bytes,
};
use crate::sd_jwt_mdoc::{decode_mso_from_issuer_auth, parse_rfc3339_utc};

/// What the verifier expects.
#[derive(Clone, Debug, Default)]
pub struct Expectation<'a> {
    /// The issuer's public JWK. Without it nothing can be verified ([`VerifyFailure::NoIssuerKey`]).
    pub issuer_jwk_json: Option<&'a str>,
    /// The `aud` the Key Binding JWT must have (the verifier's `client_id`).
    pub audience: Option<&'a str>,
    /// The `nonce` the Key Binding JWT must have.
    pub nonce: Option<&'a str>,
    /// Now, in seconds since 1970 (the caller's `clock`: K0072 R19).
    pub now: i64,
    /// Whether a Key Binding JWT must be there.
    pub require_key_binding: bool,
}

/// One check that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyFailure {
    NoIssuerKey,
    IssuerSignature,
    /// `_sd_alg` other than `sha-256`.
    HashAlgorithm,
    /// Digest verification failed or no claims had verified digests.
    Digests,
    UnreferencedDisclosure,
    RepeatedDisclosure,
    Expired,
    NotYetValid,
    KeyBindingMissing,
    /// The Key Binding JWT's `typ` is not `kb+jwt`, or it cannot be read.
    KeyBindingForm,
    /// No `cnf.jwk` to check the Key Binding JWT with, or the signature does not match it.
    KeyBindingSignature,
    KeyBindingHash,
    Audience,
    Nonce,
}

/// A read SD-JWT and what failed in checking it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SdJwtVerification {
    pub credential: ParsedCredential,
    pub failures: Vec<VerifyFailure>,
}

impl SdJwtVerification {
    /// Whether every check passed.
    pub fn is_verified(&self) -> bool {
        self.failures.is_empty()
    }
}

fn decode_json(segment: &str) -> Option<ClaimValue> {
    let bytes = base64url_decode(segment)?;
    ClaimValue::parse_json(std::str::from_utf8(&bytes).ok()?).ok()
}

fn es256_matches(jwk_json: &str, signing_input: &str, signature_b64: &str) -> bool {
    let (Some((x, y)), Some(sig)) = (parse_p256_public_coords_from_jwk(jwk_json), base64url_decode(signature_b64)) else {
        return false;
    };
    let Ok(sig) = <[u8; 64]>::try_from(sig.as_slice()) else {
        return false;
    };
    verify_es256(&x, &y, signing_input.as_bytes(), &sig)
}

fn is_numeric_date_expired(val: &ClaimValue, now: i64) -> bool {
    match val {
        ClaimValue::Int(exp) => now >= *exp,
        ClaimValue::Float(exp) => !exp.is_finite() || (now as f64) >= *exp,
        _ => true,
    }
}

fn is_numeric_date_not_yet_valid(val: &ClaimValue, now: i64) -> bool {
    match val {
        ClaimValue::Int(nbf) => now < *nbf,
        ClaimValue::Float(nbf) => !nbf.is_finite() || (now as f64) < *nbf,
        _ => true,
    }
}

fn is_finite_number(val: &ClaimValue) -> bool {
    match val {
        ClaimValue::Int(_) => true,
        ClaimValue::Float(f) => f.is_finite(),
        _ => false,
    }
}

fn extract_cbor_tdate(val: &CborValue) -> Option<&str> {
    match val {
        CborValue::Tag(0, inner) => inner.as_text(),
        other => other.as_text(),
    }
}

/// Reads `compact` (an SD-JWT, or an SD-JWT+KB) and checks it against `expect`. `Err` only when it cannot be read at all.
pub fn verify_sd_jwt(compact: &str, expect: &Expectation<'_>) -> Result<SdJwtVerification, String> {
    let credential = parse_sd_jwt(compact, expect.issuer_jwk_json)?;
    let mut failures = Vec::new();
    let trimmed = compact.trim();
    let parts: Vec<&str> = trimmed.split('~').collect();
    let issuer_segments: Vec<&str> = parts[0].split('.').collect();
    let issuer_header = decode_json(issuer_segments[0]).ok_or_else(|| "JWT header is not JSON".to_string())?;
    let issuer_header_obj = issuer_header
        .as_object()
        .ok_or_else(|| "JWT header must be a JSON object".to_string())?;
    let payload = decode_json(issuer_segments[1]).ok_or_else(|| "JWT payload is not JSON".to_string())?;
    let payload = payload.as_object().ok_or_else(|| "JWT payload must be a JSON object".to_string())?;

    match credential.signature_valid {
        None => failures.push(VerifyFailure::NoIssuerKey),
        Some(false) => failures.push(VerifyFailure::IssuerSignature),
        Some(true) => {
            if issuer_header_obj.get("alg").and_then(ClaimValue::as_str) != Some("ES256") {
                failures.push(VerifyFailure::IssuerSignature);
            }
        }
    }
    if payload.get("_sd_alg").is_some_and(|alg| alg.as_str() != Some("sha-256")) {
        failures.push(VerifyFailure::HashAlgorithm);
    }
    if credential.unreferenced_disclosures > 0 {
        failures.push(VerifyFailure::UnreferencedDisclosure);
    }
    if credential.repeated_disclosures > 0 {
        failures.push(VerifyFailure::RepeatedDisclosure);
    }
    if payload.get("exp").is_some_and(|exp| is_numeric_date_expired(exp, expect.now)) {
        failures.push(VerifyFailure::Expired);
    }
    if payload.get("nbf").is_some_and(|nbf| is_numeric_date_not_yet_valid(nbf, expect.now)) {
        failures.push(VerifyFailure::NotYetValid);
    }

    // The Key Binding JWT is the part after the last `~` (empty when there is none).
    let key_binding = parts.last().filter(|last| parts.len() > 1 && !last.is_empty());
    match key_binding {
        None => {
            if expect.require_key_binding {
                failures.push(VerifyFailure::KeyBindingMissing);
            }
        }
        Some(kb) => {
            let segments: Vec<&str> = kb.split('.').collect();
            let header = segments.first().and_then(|h| decode_json(h));
            let kb_payload = segments.get(1).and_then(|p| decode_json(p));
            let header_obj = header.as_ref().and_then(|h| h.as_object());
            let typ = header_obj.and_then(|h| h.get("typ")).and_then(ClaimValue::as_str);
            let alg = header_obj.and_then(|h| h.get("alg")).and_then(ClaimValue::as_str);
            match (segments.len(), typ, alg, kb_payload.as_ref().and_then(ClaimValue::as_object)) {
                (3, Some("kb+jwt"), Some("ES256"), Some(kb_payload_obj)) => {
                    if !kb_payload_obj.get("iat").is_some_and(is_finite_number) {
                        failures.push(VerifyFailure::KeyBindingForm);
                    }
                    let holder_jwk = payload
                        .get("cnf")
                        .and_then(ClaimValue::as_object)
                        .and_then(|cnf| cnf.get("jwk"))
                        .map(ClaimValue::to_json);
                    let signing_input = format!("{}.{}", segments[0], segments[1]);
                    if !holder_jwk.is_some_and(|jwk| es256_matches(&jwk, &signing_input, segments[2])) {
                        failures.push(VerifyFailure::KeyBindingSignature);
                    }
                    if credential.kb_sd_hash_valid != Some(true) {
                        failures.push(VerifyFailure::KeyBindingHash);
                    }
                    let field = |name: &str| kb_payload_obj.get(name).and_then(ClaimValue::as_str);
                    if field("aud").is_none() || expect.audience.is_some_and(|aud| field("aud") != Some(aud)) {
                        failures.push(VerifyFailure::Audience);
                    }
                    if field("nonce").is_none() || expect.nonce.is_some_and(|nonce| field("nonce") != Some(nonce)) {
                        failures.push(VerifyFailure::Nonce);
                    }
                }
                _ => failures.push(VerifyFailure::KeyBindingForm),
            }
        }
    }
    Ok(SdJwtVerification { credential, failures })
}

fn decode_mso_for_verify(auth: &CborValue) -> Option<CborValue> {
    if let Ok(mso) = decode_mso_from_issuer_auth(auth) {
        return Some(mso);
    }
    let fields = crate::sd_jwt_import::unwrap_cose_sign1_array(auth)?;
    let payload = fields.get(2)?.as_bytes()?;
    let mso_raw = decode_cbor(payload).ok()?;
    match mso_raw {
        CborValue::Tag(24, inner) => decode_cbor(inner.as_bytes()?).ok(),
        other => Some(other),
    }
}

/// Reads `raw` (hex or Base64/Base64url CBOR mdoc) and checks COSE signature, MSO digests, and `validityInfo` against `expect`.
pub fn verify_mdoc(raw: &str, expect: &Expectation<'_>) -> Result<SdJwtVerification, String> {
    let bytes = decode_mdoc_text(raw)?;
    let credential = parse_single_mdoc_bytes(&bytes, expect.issuer_jwk_json)?;
    let mut failures = Vec::new();
    match (expect.issuer_jwk_json, credential.signature_valid) {
        (None, _) => failures.push(VerifyFailure::NoIssuerKey),
        (Some(_), Some(true)) => {}
        (Some(_), _) => failures.push(VerifyFailure::IssuerSignature),
    }
    if credential.digests_total == 0 || credential.digests_verified != credential.digests_total {
        failures.push(VerifyFailure::Digests);
    }
    if expect.require_key_binding || expect.audience.is_some() || expect.nonce.is_some() {
        failures.push(VerifyFailure::KeyBindingMissing);
    }

    let root = decode_cbor(&bytes)?;
    let doc = root
        .map_get("documents")
        .and_then(CborValue::as_array)
        .and_then(|docs| docs.first())
        .unwrap_or(&root);
    if let Some(auth) = doc
        .map_get("issuerSigned")
        .and_then(|is| is.map_get("issuerAuth"))
        && let Some(mso) = decode_mso_for_verify(auth)
        && let Some(validity) = mso.map_get("validityInfo")
    {
        if let Some(vf) = validity.map_get("validFrom") {
            match extract_cbor_tdate(vf).and_then(parse_rfc3339_utc) {
                Some(from_ts) if expect.now < from_ts => failures.push(VerifyFailure::NotYetValid),
                None => failures.push(VerifyFailure::NotYetValid),
                _ => {}
            }
        }
        if let Some(vu) = validity.map_get("validUntil") {
            match extract_cbor_tdate(vu).and_then(parse_rfc3339_utc) {
                Some(until_ts) if expect.now >= until_ts => failures.push(VerifyFailure::Expired),
                None => failures.push(VerifyFailure::Expired),
                _ => {}
            }
        }
    }

    Ok(SdJwtVerification { credential, failures })
}
