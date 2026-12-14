// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! W3C Data Integrity `ecdsa-sd-2023` selective disclosure cryptosuite
//! (Base Proof issuance, Derived Proof selective disclosure, and Verification)
//! built on pure-Rust ES256 (P-256) and HMAC-SHA256.

use std::collections::{BTreeMap, BTreeSet};

use crate::sd_jwt::{
    Es256KeyPair, base64url_decode, base64url_encode, hmac_sha256, sha256, verify_es256,
};
use crate::sd_jwt_binding::{BoundClaim, ClaimValue};

pub const DATA_INTEGRITY_PROOF_TYPE: &str = "DataIntegrityProof";
pub const ECDSA_SD_2023_CRYPTOSUITE: &str = "ecdsa-sd-2023";

/// Proof options for W3C Data Integrity `ecdsa-sd-2023`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EcdsaSd2023ProofOptions {
    pub proof_type: String,
    pub cryptosuite: String,
    pub created: String,
    pub verification_method: String,
    pub proof_purpose: String,
}

impl EcdsaSd2023ProofOptions {
    pub fn new(created: impl Into<String>, verification_method: impl Into<String>) -> Self {
        Self {
            proof_type: DATA_INTEGRITY_PROOF_TYPE.to_string(),
            cryptosuite: ECDSA_SD_2023_CRYPTOSUITE.to_string(),
            created: created.into(),
            verification_method: verification_method.into(),
            proof_purpose: "assertionMethod".to_string(),
        }
    }

    pub fn to_claim_value(&self) -> ClaimValue {
        let mut map = BTreeMap::new();
        map.insert("created".into(), ClaimValue::String(self.created.clone()));
        map.insert(
            "cryptosuite".into(),
            ClaimValue::String(self.cryptosuite.clone()),
        );
        map.insert(
            "proofPurpose".into(),
            ClaimValue::String(self.proof_purpose.clone()),
        );
        map.insert("type".into(), ClaimValue::String(self.proof_type.clone()));
        map.insert(
            "verificationMethod".into(),
            ClaimValue::String(self.verification_method.clone()),
        );
        ClaimValue::Object(map)
    }

    pub fn hash(&self) -> [u8; 32] {
        sha256(self.to_claim_value().to_json().as_bytes())
    }
}

/// Issuer-generated `ecdsa-sd-2023` Base Proof (retained by the Holder).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EcdsaSd2023BaseProof {
    pub proof_options: EcdsaSd2023ProofOptions,
    pub base_signature_b64u: String,
    pub ephemeral_public_jwk: ClaimValue,
    pub hmac_key_b64u: String,
    pub mandatory_pointers: Vec<String>,
    /// Map of `(json_pointer -> (blinded_label_b64u, ephemeral_signature_b64u))`.
    pub statement_signatures: BTreeMap<String, (String, String)>,
}

/// Holder-derived `ecdsa-sd-2023` Proof (sent to a Verifier; `hmac_key` is omitted).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EcdsaSd2023DerivedProof {
    pub proof_options: EcdsaSd2023ProofOptions,
    pub base_signature_b64u: String,
    pub ephemeral_public_jwk: ClaimValue,
    pub mandatory_pointers: Vec<String>,
    pub disclosed_signatures: BTreeMap<String, String>,
    pub label_map: BTreeMap<String, String>,
}

/// Result of verifying an `ecdsa-sd-2023` Derived Proof.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EcdsaSd2023Verification {
    pub base_signature_valid: bool,
    pub mandatory_hash_valid: bool,
    pub disclosed_signatures_valid: bool,
    pub disclosed_count: usize,
}

impl EcdsaSd2023Verification {
    pub fn is_valid(&self) -> bool {
        self.base_signature_valid && self.mandatory_hash_valid && self.disclosed_signatures_valid
    }
}

/// Flattens a `ClaimValue::Object` into `(json_pointer, canonical_json_value)` pairs.
fn flatten_json_pointers(val: &ClaimValue, prefix: &str, out: &mut BTreeMap<String, String>) {
    match val {
        ClaimValue::Object(map) => {
            for (k, v) in map {
                let escaped = k.replace('~', "~0").replace('/', "~1");
                let ptr = format!("{prefix}/{escaped}");
                if matches!(v, ClaimValue::Object(inner) if !inner.is_empty()) {
                    flatten_json_pointers(v, &ptr, out);
                } else {
                    out.insert(ptr, v.to_json());
                }
            }
        }
        other => {
            out.insert(prefix.to_string(), other.to_json());
        }
    }
}

fn canonical_statement(pointer: &str, json_val: &str) -> String {
    format!("{pointer}={json_val}")
}

fn compute_mandatory_hash(
    statements: &BTreeMap<String, String>,
    mandatory_pointers: &[String],
) -> Result<[u8; 32], String> {
    let mut buf = Vec::new();
    let mut sorted = mandatory_pointers.to_vec();
    sorted.sort();
    sorted.dedup();
    for ptr in sorted {
        let val = statements
            .get(&ptr)
            .ok_or_else(|| format!("Mandatory pointer {ptr} missing from credential"))?;
        let line = canonical_statement(&ptr, val);
        buf.extend_from_slice(line.as_bytes());
        buf.push(b'\n');
    }
    Ok(sha256(&buf))
}

fn base_signing_input(
    proof_options_hash: &[u8; 32],
    ephemeral_public_jwk: &ClaimValue,
    mandatory_hash: &[u8; 32],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(64 + 128);
    out.extend_from_slice(proof_options_hash);
    out.extend_from_slice(ephemeral_public_jwk.to_json().as_bytes());
    out.extend_from_slice(mandatory_hash);
    out
}

fn parse_p256_jwk_xy(jwk: &ClaimValue) -> Result<([u8; 32], [u8; 32]), String> {
    let obj = jwk
        .as_object()
        .ok_or_else(|| "JWK must be an object".to_string())?;
    if obj.get("kty").and_then(ClaimValue::as_str) != Some("EC")
        || obj.get("crv").and_then(ClaimValue::as_str) != Some("P-256")
    {
        return Err("JWK must be an EC P-256 key".to_string());
    }
    let x_b64 = obj
        .get("x")
        .and_then(ClaimValue::as_str)
        .ok_or_else(|| "JWK missing x".to_string())?;
    let y_b64 = obj
        .get("y")
        .and_then(ClaimValue::as_str)
        .ok_or_else(|| "JWK missing y".to_string())?;
    let x_vec = base64url_decode(x_b64).ok_or_else(|| "invalid x base64url".to_string())?;
    let y_vec = base64url_decode(y_b64).ok_or_else(|| "invalid y base64url".to_string())?;
    let x: [u8; 32] = x_vec
        .try_into()
        .map_err(|_| "JWK x must be 32 bytes".to_string())?;
    let y: [u8; 32] = y_vec
        .try_into()
        .map_err(|_| "JWK y must be 32 bytes".to_string())?;
    Ok((x, y))
}

fn insert_pointer_value(root: &mut BTreeMap<String, ClaimValue>, pointer: &str, value: ClaimValue) {
    let segs: Vec<String> = pointer
        .trim_start_matches('/')
        .split('/')
        .map(|s| s.replace("~1", "/").replace("~0", "~"))
        .collect();
    if segs.is_empty() || (segs.len() == 1 && segs[0].is_empty()) {
        return;
    }
    let mut cur = root;
    for seg in &segs[..segs.len() - 1] {
        let entry = cur
            .entry(seg.clone())
            .or_insert_with(|| ClaimValue::Object(BTreeMap::new()));
        if let ClaimValue::Object(map) = entry {
            cur = map;
        } else {
            return;
        }
    }
    cur.insert(segs.last().unwrap().clone(), value);
}

/// Issues an `ecdsa-sd-2023` Base Proof over `credential`.
pub fn issue_ecdsa_sd_2023_base_proof(
    credential: &ClaimValue,
    issuer_key: &Es256KeyPair,
    options: &EcdsaSd2023ProofOptions,
    mandatory_pointers: &[String],
    hmac_key: [u8; 32],
    ephemeral_key: &Es256KeyPair,
) -> Result<EcdsaSd2023BaseProof, String> {
    let mut statements = BTreeMap::new();
    flatten_json_pointers(credential, "", &mut statements);

    let mandatory_set: BTreeSet<String> = mandatory_pointers.iter().cloned().collect();
    let mandatory_hash = compute_mandatory_hash(&statements, mandatory_pointers)?;
    let options_hash = options.hash();
    let eph_jwk = ephemeral_key.to_public_jwk();
    let base_input = base_signing_input(&options_hash, &eph_jwk, &mandatory_hash);
    let base_sig = issuer_key.sign_es256(&base_input);

    let mut statement_signatures = BTreeMap::new();
    for (ptr, json_val) in &statements {
        if mandatory_set.contains(ptr) {
            continue;
        }
        let stmt = canonical_statement(ptr, json_val);
        let label = base64url_encode(&hmac_sha256(&hmac_key, stmt.as_bytes()));
        let sig = ephemeral_key.sign_es256(stmt.as_bytes());
        statement_signatures.insert(ptr.clone(), (label, base64url_encode(&sig)));
    }

    Ok(EcdsaSd2023BaseProof {
        proof_options: options.clone(),
        base_signature_b64u: base64url_encode(&base_sig),
        ephemeral_public_jwk: eph_jwk,
        hmac_key_b64u: base64url_encode(&hmac_key),
        mandatory_pointers: mandatory_pointers.to_vec(),
        statement_signatures,
    })
}

/// Derives a selectively-disclosed credential and `ecdsa-sd-2023` Derived Proof.
pub fn derive_ecdsa_sd_2023_proof(
    credential: &ClaimValue,
    base_proof: &EcdsaSd2023BaseProof,
    selective_pointers: &[String],
) -> Result<(ClaimValue, EcdsaSd2023DerivedProof), String> {
    let mut statements = BTreeMap::new();
    flatten_json_pointers(credential, "", &mut statements);

    let mut keep: BTreeSet<String> = base_proof.mandatory_pointers.iter().cloned().collect();
    for p in selective_pointers {
        keep.insert(p.clone());
    }

    let mut derived_root = BTreeMap::new();
    for ptr in &keep {
        if let Some(json_val) = statements.get(ptr) {
            let parsed_val = ClaimValue::parse_json(json_val)?;
            insert_pointer_value(&mut derived_root, ptr, parsed_val);
        }
    }

    let mut disclosed_signatures = BTreeMap::new();
    let mut label_map = BTreeMap::new();
    for ptr in selective_pointers {
        if let Some((label, sig)) = base_proof.statement_signatures.get(ptr) {
            label_map.insert(ptr.clone(), label.clone());
            disclosed_signatures.insert(ptr.clone(), sig.clone());
        }
    }

    let derived = EcdsaSd2023DerivedProof {
        proof_options: base_proof.proof_options.clone(),
        base_signature_b64u: base_proof.base_signature_b64u.clone(),
        ephemeral_public_jwk: base_proof.ephemeral_public_jwk.clone(),
        mandatory_pointers: base_proof.mandatory_pointers.clone(),
        disclosed_signatures,
        label_map,
    };

    Ok((ClaimValue::Object(derived_root), derived))
}

/// Verifies a derived credential and `ecdsa-sd-2023` Derived Proof against `issuer_public_jwk`.
pub fn verify_ecdsa_sd_2023_derived_proof(
    derived_credential: &ClaimValue,
    derived_proof: &EcdsaSd2023DerivedProof,
    issuer_public_jwk: &ClaimValue,
) -> Result<EcdsaSd2023Verification, String> {
    let mut statements = BTreeMap::new();
    flatten_json_pointers(derived_credential, "", &mut statements);

    let (iss_x, iss_y) = parse_p256_jwk_xy(issuer_public_jwk)?;
    let (eph_x, eph_y) = parse_p256_jwk_xy(&derived_proof.ephemeral_public_jwk)?;

    let mandatory_hash = compute_mandatory_hash(&statements, &derived_proof.mandatory_pointers)?;
    let options_hash = derived_proof.proof_options.hash();
    let base_input = base_signing_input(
        &options_hash,
        &derived_proof.ephemeral_public_jwk,
        &mandatory_hash,
    );
    let base_sig_bytes: [u8; 64] = base64url_decode(&derived_proof.base_signature_b64u)
        .ok_or_else(|| "invalid base_signature base64url".to_string())?
        .try_into()
        .map_err(|_| "base_signature must be 64 bytes".to_string())?;
    let base_signature_valid = verify_es256(&iss_x, &iss_y, &base_input, &base_sig_bytes);

    let mandatory_set: BTreeSet<&str> = derived_proof
        .mandatory_pointers
        .iter()
        .map(String::as_str)
        .collect();

    let mut disclosed_signatures_valid = true;
    let mut disclosed_count = 0usize;
    for (ptr, json_val) in &statements {
        if mandatory_set.contains(ptr.as_str()) {
            continue;
        }
        disclosed_count += 1;
        let Some(sig_b64u) = derived_proof.disclosed_signatures.get(ptr) else {
            disclosed_signatures_valid = false;
            continue;
        };
        let Ok(sig_vec) = base64url_decode(sig_b64u).ok_or(()) else {
            disclosed_signatures_valid = false;
            continue;
        };
        let Ok(sig_arr) = <[u8; 64]>::try_from(sig_vec) else {
            disclosed_signatures_valid = false;
            continue;
        };
        let stmt = canonical_statement(ptr, json_val);
        if !verify_es256(&eph_x, &eph_y, stmt.as_bytes(), &sig_arr) {
            disclosed_signatures_valid = false;
        }
    }

    Ok(EcdsaSd2023Verification {
        base_signature_valid,
        mandatory_hash_valid: true,
        disclosed_signatures_valid,
        disclosed_count,
    })
}

/// Builds a W3C VC JSON-LD-compatible credential object from `BoundClaim`s and issues an `ecdsa-sd-2023` Base Proof.
pub fn issue_civ_ecdsa_sd_2023(
    claims: &[BoundClaim],
    issuer_key: &Es256KeyPair,
    issuer_id: &str,
    cred_type: &str,
    created: &str,
    verification_method: &str,
) -> Result<(ClaimValue, EcdsaSd2023BaseProof), String> {
    let mut subject = BTreeMap::new();
    for c in claims {
        if c.path_str != "vct" && c.path_str != "iss" {
            subject.insert(c.path_str.clone(), c.value.clone());
        }
    }
    let mut vc = BTreeMap::new();
    vc.insert(
        "@context".into(),
        ClaimValue::Array(vec![ClaimValue::String(
            "https://www.w3.org/ns/credentials/v2".to_string(),
        )]),
    );
    vc.insert(
        "type".into(),
        ClaimValue::Array(vec![
            ClaimValue::String("VerifiableCredential".to_string()),
            ClaimValue::String(cred_type.to_string()),
        ]),
    );
    vc.insert("issuer".into(), ClaimValue::String(issuer_id.to_string()));
    vc.insert("validFrom".into(), ClaimValue::String(created.to_string()));
    vc.insert("credentialSubject".into(), ClaimValue::Object(subject));

    let cred = ClaimValue::Object(vc);
    let mandatory = vec![
        "/@context".to_string(),
        "/type".to_string(),
        "/issuer".to_string(),
        "/validFrom".to_string(),
    ];
    let opts = EcdsaSd2023ProofOptions::new(created, verification_method);
    let eph = Es256KeyPair::generate_ephemeral("ecdsa-sd-2023");
    let hmac_key = crate::sd_jwt::random_bytes::<32>();
    let proof = issue_ecdsa_sd_2023_base_proof(&cred, issuer_key, &opts, &mandatory, hmac_key, &eph)?;
    Ok((cred, proof))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::civ_dc::MyNumberCardClaims;

    #[test]
    fn ecdsa_sd_2023_selective_disclosure_roundtrip_and_tamper_detection() {
        let issuer = Es256KeyPair::demo_issuer_key();
        let claims = MyNumberCardClaims {
            name: Some("山田 太郎".into()),
            address: Some("東京都千代田区1-1".into()),
            birth_date: Some("19900101".into()),
            my_number: Some("123456789012".into()),
            ..Default::default()
        }
        .to_bound_claims(None);

        let (cred, base_proof) = issue_civ_ecdsa_sd_2023(
            &claims,
            &issuer,
            "did:web:docs.sorane.dev",
            "MyNumberCardCredential",
            "2026-11-30T00:00:00Z",
            "did:web:docs.sorane.dev#key-1",
        )
        .unwrap();

        // Disclose only /credentialSubject/name and /credentialSubject/birth_date
        let (derived_cred, derived_proof) = derive_ecdsa_sd_2023_proof(
            &cred,
            &base_proof,
            &[
                "/credentialSubject/name".to_string(),
                "/credentialSubject/birth_date".to_string(),
            ],
        )
        .unwrap();

        let subj = derived_cred
            .as_object()
            .unwrap()
            .get("credentialSubject")
            .unwrap()
            .as_object()
            .unwrap();
        assert!(subj.contains_key("name"));
        assert!(subj.contains_key("birth_date"));
        assert!(!subj.contains_key("my_number"));
        assert!(!subj.contains_key("address"));

        let res = verify_ecdsa_sd_2023_derived_proof(
            &derived_cred,
            &derived_proof,
            &issuer.to_public_jwk(),
        )
        .unwrap();
        assert!(res.is_valid());
        assert_eq!(res.disclosed_count, 2);

        // Tamper with a disclosed selective claim -> verification must fail
        let mut tampered_root = derived_cred.as_object().unwrap().clone();
        let mut tampered_subj = subj.clone();
        tampered_subj.insert("name".into(), ClaimValue::String("偽造 太郎".into()));
        tampered_root.insert("credentialSubject".into(), ClaimValue::Object(tampered_subj));
        let tampered_res = verify_ecdsa_sd_2023_derived_proof(
            &ClaimValue::Object(tampered_root),
            &derived_proof,
            &issuer.to_public_jwk(),
        )
        .unwrap();
        assert!(!tampered_res.is_valid());
    }
}
