// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Security regression tests for mDOC randomness/CBOR/MSO verification and SD-JWT RFC 9901 / JWK validation.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use ibis_doc_model::SlideId;
use ibis_vc::{
    BindingSource, BoundClaim, CborValue, ClaimValue, Es256KeyPair, Expectation, MdocOptions,
    SdJwtOptions, SheetClaimBindings, VerifyFailure, base64url_encode, decode_cbor, encode_cbor,
    issue_mdoc, issue_sd_jwt, parse_issuer_signed_mdoc, parse_mdoc_bytes, parse_sd_jwt, sha256,
    verify_mdoc, verify_sd_jwt,
};

static STAND_IN_LOCK: Mutex<()> = Mutex::new(());

struct StandInGuard {
    _lock: MutexGuard<'static, ()>,
}

impl StandInGuard {
    fn enable() -> Self {
        let lock = STAND_IN_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        ibis_calc::random::use_stand_ins(true);
        Self { _lock: lock }
    }
}

impl Drop for StandInGuard {
    fn drop(&mut self) {
        ibis_calc::random::use_stand_ins(false);
    }
}

fn issuer_key() -> Es256KeyPair {
    Es256KeyPair::from_secret_bytes(sha256(b"ibis-vc security test: issuer")).unwrap()
}

fn holder_key() -> Es256KeyPair {
    Es256KeyPair::from_secret_bytes(sha256(b"ibis-vc security test: holder")).unwrap()
}

fn make_bindings(claims: &[(&str, ClaimValue, bool)]) -> SheetClaimBindings {
    SheetClaimBindings {
        slide: SlideId(1),
        claims: claims
            .iter()
            .enumerate()
            .map(|(row, (path, value, selective))| BoundClaim {
                path: path.split('.').map(str::to_string).collect(),
                path_str: path.to_string(),
                selective: *selective,
                value: value.clone(),
                disclose: true,
                source: BindingSource::Cell {
                    row: row as u32,
                    column: 1,
                },
            })
            .collect(),
        disclosures: BTreeMap::new(),
    }
}

fn sign_jws_with_custom_header(
    header_json: &str,
    payload_json: &str,
    key: &Es256KeyPair,
) -> String {
    let h = base64url_encode(header_json.as_bytes());
    let p = base64url_encode(payload_json.as_bytes());
    let signing_input = format!("{h}.{p}");
    let sig = key.sign_es256(signing_input.as_bytes());
    format!("{signing_input}.{}", base64url_encode(&sig))
}

fn legacy_deterministic_mdoc_random(path_str: &str, digest_id: u64) -> Vec<u8> {
    let mut seed = Vec::from(path_str.as_bytes());
    seed.extend_from_slice(&digest_id.to_be_bytes());
    for i in 0..2u32 {
        let r = 0.123456789 * (i as f64 + 1.0);
        seed.extend_from_slice(&r.to_bits().to_le_bytes());
    }
    sha256(&seed)[..16].to_vec()
}

fn extract_mdoc_random_salts(device_response_bytes: &[u8]) -> Vec<Vec<u8>> {
    let root = decode_cbor(device_response_bytes).unwrap();
    let docs = root.map_get("documents").unwrap().as_array().unwrap();
    let ns_map = docs[0]
        .map_get("issuerSigned")
        .unwrap()
        .map_get("nameSpaces")
        .unwrap();
    let items = ns_map
        .map_get("org.iso.18013.5.1")
        .unwrap()
        .as_array()
        .unwrap();
    items
        .iter()
        .map(|tagged| {
            let CborValue::Tag(24, inner) = tagged else {
                panic!("expected Tag 24 IssuerSignedItem");
            };
            let decoded = decode_cbor(inner.as_bytes().unwrap()).unwrap();
            decoded.map_get("random").unwrap().as_bytes().unwrap().to_vec()
        })
        .collect()
}

#[test]
fn mdoc_random_uses_csprng_even_under_stand_ins() {
    let _guard = StandInGuard::enable();
    let claims = make_bindings(&[
        ("family_name", ClaimValue::String("Yamada".into()), true),
        ("given_name", ClaimValue::String("Hanako".into()), true),
    ]);
    let options = MdocOptions {
        issued_at: Some(1_767_225_600),
        ..MdocOptions::default()
    };
    let issuer = issuer_key();
    let first = issue_mdoc(&claims, &options, &issuer);
    let second = issue_mdoc(&claims, &options, &issuer);

    let salts1 = extract_mdoc_random_salts(&first.device_response_all);
    let salts2 = extract_mdoc_random_salts(&second.device_response_all);
    assert_eq!(salts1.len(), 2);
    assert_eq!(salts2.len(), 2);
    for (i, ((s1, s2), claim)) in salts1
        .iter()
        .zip(salts2.iter())
        .zip(claims.claims.iter())
        .enumerate()
    {
        assert_eq!(s1.len(), 16);
        assert_eq!(s2.len(), 16);
        assert_ne!(s1, s2, "consecutive issuances must not reuse mdoc random salt");
        assert_ne!(
            s1,
            &legacy_deterministic_mdoc_random(&claim.path_str, i as u64),
            "must not use legacy deterministic fallback"
        );
    }
}

#[test]
fn mdoc_rejects_unreferenced_and_duplicate_digest_ids() {
    let claims = make_bindings(&[("family_name", ClaimValue::String("Yamada".into()), true)]);
    let options = MdocOptions {
        validity: Some([
            "2026-01-01T00:00:00Z".into(),
            "2027-01-01T00:00:00Z".into(),
        ]),
        ..MdocOptions::default()
    };
    let issuer = issuer_key();
    let issuer_jwk = issuer.to_public_jwk_json();
    let out = issue_mdoc(&claims, &options, &issuer);

    let root = decode_cbor(&out.device_response_all).unwrap();
    let CborValue::Map(mut root_map) = root else {
        panic!("expected DeviceResponse map");
    };
    let docs_idx = root_map
        .iter()
        .position(|(k, _)| k.as_text() == Some("documents"))
        .unwrap();

    // 1. Inject unsigned claim with digestID=99 absent from MSO.valueDigests.
    let forged_item = CborValue::Tag(
        24,
        Box::new(CborValue::Bytes(encode_cbor(&CborValue::Map(vec![
            (CborValue::Text("digestID".into()), CborValue::Unsigned(99)),
            (
                CborValue::Text("random".into()),
                CborValue::Bytes(vec![0xAA; 16]),
            ),
            (
                CborValue::Text("elementIdentifier".into()),
                CborValue::Text("role".into()),
            ),
            (
                CborValue::Text("elementValue".into()),
                CborValue::Text("admin".into()),
            ),
        ])))),
    );
    let mut injected_map = root_map.clone();
    let orig_item = if let CborValue::Array(ref mut docs) = injected_map[docs_idx].1
        && let CborValue::Map(ref mut doc_map) = docs[0]
        && let Some((_, CborValue::Map(is_map))) = doc_map
            .iter_mut()
            .find(|(k, _)| k.as_text() == Some("issuerSigned"))
        && let Some((_, CborValue::Map(ns_map))) = is_map
            .iter_mut()
            .find(|(k, _)| k.as_text() == Some("nameSpaces"))
        && let Some((_, CborValue::Array(items))) = ns_map
            .iter_mut()
            .find(|(k, _)| k.as_text() == Some("org.iso.18013.5.1"))
    {
        let first_clone = items[0].clone();
        items.push(forged_item);
        first_clone
    } else {
        panic!("unexpected CBOR structure");
    };

    let forged_bytes = encode_cbor(&CborValue::Map(injected_map));
    let parsed_forged = parse_mdoc_bytes(&forged_bytes, Some(&issuer_jwk)).unwrap();
    assert_eq!(parsed_forged.digests_total, 2);
    assert_eq!(parsed_forged.digests_verified, 1);
    let admin_claim = parsed_forged
        .claims
        .iter()
        .find(|c| c.path == "role")
        .unwrap();
    assert_eq!(admin_claim.digest_verified, Some(false));

    let expect = Expectation {
        issuer_jwk_json: Some(&issuer_jwk),
        now: 1_780_000_000,
        ..Expectation::default()
    };
    let verify_forged = verify_mdoc(&base64url_encode(&forged_bytes), &expect).unwrap();
    assert!(verify_forged.failures.contains(&VerifyFailure::Digests));

    // Also test parse_issuer_signed_mdoc directly on IssuerSigned with unknown digestID.
    let forged_root = decode_cbor(&forged_bytes).unwrap();
    let forged_is = forged_root.map_get("documents").unwrap().as_array().unwrap()[0]
        .map_get("issuerSigned")
        .unwrap();
    let parsed_is = parse_issuer_signed_mdoc(&encode_cbor(forged_is)).unwrap();
    assert_eq!(parsed_is.digests_total, 2);
    assert_eq!(parsed_is.digests_verified, 1);

    // 2. Duplicate digestID=0 must also count as failed digest.
    if let CborValue::Array(ref mut docs) = root_map[docs_idx].1
        && let CborValue::Map(ref mut doc_map) = docs[0]
        && let Some((_, CborValue::Map(is_map))) = doc_map
            .iter_mut()
            .find(|(k, _)| k.as_text() == Some("issuerSigned"))
        && let Some((_, CborValue::Map(ns_map))) = is_map
            .iter_mut()
            .find(|(k, _)| k.as_text() == Some("nameSpaces"))
        && let Some((_, CborValue::Array(items))) = ns_map
            .iter_mut()
            .find(|(k, _)| k.as_text() == Some("org.iso.18013.5.1"))
    {
        items.push(orig_item);
    }
    let dup_bytes = encode_cbor(&CborValue::Map(root_map));
    let parsed_dup = parse_mdoc_bytes(&dup_bytes, Some(&issuer_jwk)).unwrap();
    assert_eq!(parsed_dup.digests_total, 2);
    assert_eq!(parsed_dup.digests_verified, 1);
    let verify_dup = verify_mdoc(&base64url_encode(&dup_bytes), &expect).unwrap();
    assert!(verify_dup.failures.contains(&VerifyFailure::Digests));
}

#[test]
fn mdoc_and_cbor_reject_structural_tampering() {
    let claims = make_bindings(&[("family_name", ClaimValue::String("Yamada".into()), true)]);
    let issuer = issuer_key();
    let out = issue_mdoc(&claims, &MdocOptions::default(), &issuer);
    let issuer_jwk = issuer.to_public_jwk_json();

    // 1. Trailing CBOR bytes rejected.
    let mut trailing = out.device_response_all.clone();
    trailing.push(0x00);
    assert!(decode_cbor(&trailing).is_err());

    // 2. Duplicate CBOR map keys rejected: {1: 1, 1: 2}.
    assert!(decode_cbor(&[0xa2, 0x01, 0x01, 0x01, 0x02]).is_err());

    // 3. Outer docType mismatch against signed MSO.docType rejected.
    let root = decode_cbor(&out.device_response_all).unwrap();
    let CborValue::Map(mut root_map) = root else {
        panic!("expected DeviceResponse map");
    };
    let docs_idx = root_map
        .iter()
        .position(|(k, _)| k.as_text() == Some("documents"))
        .unwrap();
    if let CborValue::Array(ref mut docs) = root_map[docs_idx].1
        && let CborValue::Map(ref mut doc_map) = docs[0]
        && let Some((_, v)) = doc_map
            .iter_mut()
            .find(|(k, _)| k.as_text() == Some("docType"))
    {
        *v = CborValue::Text("org.example.tampered".into());
    }
    assert!(
        verify_mdoc(&base64url_encode(&encode_cbor(&CborValue::Map(root_map))), &Expectation {
            issuer_jwk_json: Some(&issuer_jwk),
            now: 1_780_239_600,
            ..Expectation::default()
        })
        .unwrap()
        .failures
        .contains(&VerifyFailure::DocumentType)
    );

    // 4. Untagged IssuerSignedItem (missing Tag 24) rejected.
    let root = decode_cbor(&out.device_response_all).unwrap();
    let CborValue::Map(mut untagged_map) = root else {
        panic!("expected map");
    };
    let docs_idx = untagged_map
        .iter()
        .position(|(k, _)| k.as_text() == Some("documents"))
        .unwrap();
    if let CborValue::Array(ref mut docs) = untagged_map[docs_idx].1
        && let CborValue::Map(ref mut doc_map) = docs[0]
        && let Some((_, CborValue::Map(is_map))) = doc_map
            .iter_mut()
            .find(|(k, _)| k.as_text() == Some("issuerSigned"))
        && let Some((_, CborValue::Map(ns_map))) = is_map
            .iter_mut()
            .find(|(k, _)| k.as_text() == Some("nameSpaces"))
        && let Some((_, CborValue::Array(items))) = ns_map
            .iter_mut()
            .find(|(k, _)| k.as_text() == Some("org.iso.18013.5.1"))
    {
        let CborValue::Tag(24, inner) = &items[0] else {
            panic!("expected Tag 24");
        };
        items[0] = decode_cbor(inner.as_bytes().unwrap()).unwrap();
    }
    assert!(parse_mdoc_bytes(&encode_cbor(&CborValue::Map(untagged_map)), Some(&issuer_jwk)).is_err());

    // 5. Unsupported digestAlgorithm in signed MSO rejected.
    let mso = CborValue::Tag(
        24,
        Box::new(CborValue::Bytes(encode_cbor(&CborValue::Map(vec![
            (CborValue::Text("version".into()), CborValue::Text("1.0".into())),
            (
                CborValue::Text("digestAlgorithm".into()),
                CborValue::Text("SHA-1".into()),
            ),
            (
                CborValue::Text("docType".into()),
                CborValue::Text("org.iso.18013.5.1.mDL".into()),
            ),
            (
                CborValue::Text("valueDigests".into()),
                CborValue::Map(vec![]),
            ),
        ])))),
    );
    let protected = encode_cbor(&CborValue::Map(vec![(
        CborValue::Unsigned(1),
        CborValue::Negative(-7),
    )]));
    let mso_bytes = encode_cbor(&mso);
    let tbs = encode_cbor(&CborValue::Array(vec![
        CborValue::Text("Signature1".into()),
        CborValue::Bytes(protected.clone()),
        CborValue::Bytes(vec![]),
        CborValue::Bytes(mso_bytes.clone()),
    ]));
    let sig = issuer.sign_es256(&tbs);
    let bad_is = CborValue::Map(vec![
        (CborValue::Text("nameSpaces".into()), CborValue::Map(vec![])),
        (
            CborValue::Text("issuerAuth".into()),
            CborValue::Tag(
                18,
                Box::new(CborValue::Array(vec![
                    CborValue::Bytes(protected),
                    CborValue::Map(vec![]),
                    CborValue::Bytes(mso_bytes),
                    CborValue::Bytes(sig.to_vec()),
                ])),
            ),
        ),
    ]);
    assert!(parse_issuer_signed_mdoc(&encode_cbor(&bad_is)).is_err());
}

#[test]
fn verify_mdoc_enforces_validity_offsets_key_and_kb() {
    let claims = make_bindings(&[("family_name", ClaimValue::String("Yamada".into()), true)]);
    // +09:00 offset: 2026-06-01T00:00:00+09:00 == 2026-05-31T15:00:00Z (1780239600)
    //                 2026-06-02T00:00:00+09:00 == 2026-06-01T15:00:00Z (1780326000)
    let options = MdocOptions {
        validity: Some([
            "2026-06-01T00:00:00+09:00".into(),
            "2026-06-02T00:00:00+09:00".into(),
        ]),
        ..MdocOptions::default()
    };
    let issuer = issuer_key();
    let issuer_jwk = issuer.to_public_jwk_json();
    let out = issue_mdoc(&claims, &options, &issuer);

    let ok_expect = Expectation {
        issuer_jwk_json: Some(&issuer_jwk),
        now: 1_780_239_600,
        ..Expectation::default()
    };
    assert_eq!(verify_mdoc(&out.base64url_all, &ok_expect).unwrap().failures, vec![]);

    let early = Expectation {
        now: 1_780_239_599,
        ..ok_expect.clone()
    };
    assert_eq!(
        verify_mdoc(&out.base64url_all, &early).unwrap().failures,
        vec![VerifyFailure::NotYetValid]
    );

    let expired = Expectation {
        now: 1_780_326_001,
        ..ok_expect.clone()
    };
    assert_eq!(
        verify_mdoc(&out.base64url_all, &expired).unwrap().failures,
        vec![VerifyFailure::Expired]
    );

    let no_key = Expectation {
        issuer_jwk_json: None,
        ..ok_expect.clone()
    };
    assert_eq!(
        verify_mdoc(&out.base64url_all, &no_key).unwrap().failures,
        vec![VerifyFailure::NoIssuerKey]
    );

    let bad_key = Expectation {
        issuer_jwk_json: Some("not-a-jwk"),
        ..ok_expect.clone()
    };
    assert_eq!(
        verify_mdoc(&out.base64url_all, &bad_key).unwrap().failures,
        vec![VerifyFailure::IssuerSignature]
    );

    let with_aud = Expectation {
        audience: Some("https://verifier.example.jp"),
        nonce: Some("n-1"),
        require_key_binding: true,
        ..ok_expect.clone()
    };
    assert_eq!(
        verify_mdoc(&out.base64url_all, &with_aud).unwrap().failures,
        vec![VerifyFailure::KeyBindingMissing]
    );

    // Impossible calendar date (Feb 30) fails validity parsing closed.
    let bad_date_opt = MdocOptions {
        validity: Some([
            "2026-02-30T00:00:00Z".into(),
            "2026-06-02T00:00:00Z".into(),
        ]),
        ..MdocOptions::default()
    };
    let bad_date_out = issue_mdoc(&claims, &bad_date_opt, &issuer);
    assert!(
        verify_mdoc(&bad_date_out.base64url_all, &ok_expect)
            .unwrap()
            .failures
            .contains(&VerifyFailure::ValidityForm)
    );
}

#[test]
fn sd_jwt_rfc9901_and_jwk_hardening() {
    // Duplicate JSON object keys rejected.
    assert!(ClaimValue::parse_json(r#"{"a":1,"a":2}"#).is_err());

    // JWK hardening: P-384, OKP, mismatched y even when x is omitted, invalid key in parse_sd_jwt.
    let key = holder_key();
    let priv_jwk = key.to_private_jwk_json();
    assert!(Es256KeyPair::from_jwk_json(&priv_jwk.replace("P-256", "P-384")).is_none());
    let wrong_y_only = format!(
        r#"{{"kty":"EC","crv":"P-256","d":"{}","y":"{}"}}"#,
        ClaimValue::parse_json(&priv_jwk)
            .unwrap()
            .as_object()
            .unwrap()["d"]
            .as_str()
            .unwrap(),
        base64url_encode(&[0x55; 32])
    );
    assert!(Es256KeyPair::from_jwk_json(&wrong_y_only).is_none());

    let issuer = issuer_key();
    let issuer_jwk = issuer.to_public_jwk_json();
    let claims = make_bindings(&[("given_name", ClaimValue::String("太郎".into()), true)]);
    let issued = issue_sd_jwt(
        &claims,
        &SdJwtOptions {
            default_iat: Some(1_800_000_000),
            default_exp: Some(1_900_000_000),
            holder_public_jwk: Some(holder_key().to_public_jwk()),
            ..SdJwtOptions::default()
        },
        &issuer,
    );
    let expect = Expectation {
        issuer_jwk_json: Some(&issuer_jwk),
        now: 1_800_000_100,
        ..Expectation::default()
    };

    // Invalid JWK fails as IssuerSignature rather than NoIssuerKey.
    assert_eq!(
        verify_sd_jwt(
            &issued.sd_jwt_all,
            &Expectation {
                issuer_jwk_json: Some(r#"{"kty":"OKP","crv":"Ed25519","x":"AA","y":"AA"}"#),
                ..expect.clone()
            }
        )
        .unwrap()
        .failures,
        vec![VerifyFailure::IssuerSignature]
    );

    // alg="none" on Issuer-JWT rejected.
    let alg_none_jwt = sign_jws_with_custom_header(
        r#"{"alg":"none","typ":"dc+sd-jwt"}"#,
        &issued.payload.to_json(),
        &issuer,
    );
    let alg_none_sd = format!("{alg_none_jwt}~{}~", issued.disclosures[0].encoded);
    assert!(
        verify_sd_jwt(&alg_none_sd, &expect)
            .unwrap()
            .failures
            .contains(&VerifyFailure::IssuerSignature)
    );

    // KB-JWT missing iat / alg != ES256 rejected as KeyBindingForm.
    let sd_hash = base64url_encode(&sha256(issued.sd_jwt_all.as_bytes()));
    let bad_kb_jwt = sign_jws_with_custom_header(
        r#"{"alg":"HS256","typ":"kb+jwt"}"#,
        &format!(r#"{{"aud":"https://v.example","nonce":"n","sd_hash":"{sd_hash}"}}"#),
        &holder_key(),
    );
    let bad_kb = format!("{}{bad_kb_jwt}", issued.sd_jwt_all);
    let kb_verify = verify_sd_jwt(
        &bad_kb,
        &Expectation {
            audience: Some("https://v.example"),
            nonce: Some("n"),
            require_key_binding: true,
            ..expect.clone()
        },
    )
    .unwrap();
    assert!(kb_verify.failures.contains(&VerifyFailure::KeyBindingForm));

    // KB-JWT with ES256 but missing iat rejected as KeyBindingForm.
    let no_iat_kb_jwt = sign_jws_with_custom_header(
        r#"{"alg":"ES256","typ":"kb+jwt"}"#,
        &format!(r#"{{"aud":"https://v.example","nonce":"n","sd_hash":"{sd_hash}"}}"#),
        &holder_key(),
    );
    let no_iat_kb = format!("{}{no_iat_kb_jwt}", issued.sd_jwt_all);
    assert!(
        verify_sd_jwt(
            &no_iat_kb,
            &Expectation {
                audience: Some("https://v.example"),
                nonce: Some("n"),
                require_key_binding: true,
                ..expect.clone()
            }
        )
        .unwrap()
        .failures
        .contains(&VerifyFailure::KeyBindingForm)
    );

    // Float exp rejected when expired.
    let float_exp_jwt = sign_jws_with_custom_header(
        r#"{"alg":"ES256","typ":"dc+sd-jwt"}"#,
        r#"{"iss":"https://issuer.example.com","exp":1800000000.5,"nbf":"bad"}"#,
        &issuer,
    );
    let float_verify = verify_sd_jwt(
        &format!("{float_exp_jwt}~"),
        &Expectation {
            now: 1_800_000_001,
            ..expect.clone()
        },
    )
    .unwrap();
    assert!(float_verify.failures.contains(&VerifyFailure::Expired));
    assert!(float_verify.failures.contains(&VerifyFailure::ValidityForm));

    // Compact framing rejections.
    assert!(parse_sd_jwt(&issued.issuer_jwt, Some(&issuer_jwk)).is_err());
    assert!(parse_sd_jwt(&format!("{}~~", issued.issuer_jwt), Some(&issuer_jwk)).is_err());
    let no_trailing = issued.sd_jwt_all.trim_end_matches('~');
    assert!(parse_sd_jwt(no_trailing, Some(&issuer_jwk)).is_err());

    // Non-string salt & reserved claim names in disclosure rejected.
    let bad_salt = base64url_encode(br#"[123,"name","val"]"#);
    assert!(parse_sd_jwt(&format!("{}~{bad_salt}~", issued.issuer_jwt), None).is_err());
    let reserved_sd = base64url_encode(br#"["salt","_sd",["a"]]"#);
    assert!(parse_sd_jwt(&format!("{}~{reserved_sd}~", issued.issuer_jwt), None).is_err());
    let reserved_dots = base64url_encode(br#"["salt","...","x"]"#);
    assert!(parse_sd_jwt(&format!("{}~{reserved_dots}~", issued.issuer_jwt), None).is_err());

    // Duplicate digest in _sd rejected.
    let d_enc = base64url_encode(br#"["s1","role","user"]"#);
    let d_hash = base64url_encode(&sha256(d_enc.as_bytes()));
    let dup_digest_jwt = sign_jws_with_custom_header(
        r#"{"alg":"ES256","typ":"dc+sd-jwt"}"#,
        &format!(r#"{{"_sd":["{d_hash}","{d_hash}"]}}"#),
        &issuer,
    );
    assert!(parse_sd_jwt(&format!("{dup_digest_jwt}~{d_enc}~"), Some(&issuer_jwk)).is_err());

    // Claim collision between disclosed _sd claim and plain claim rejected.
    let coll_jwt = sign_jws_with_custom_header(
        r#"{"alg":"ES256","typ":"dc+sd-jwt"}"#,
        &format!(r#"{{"role":"guest","_sd":["{d_hash}"]}}"#),
        &issuer,
    );
    assert!(parse_sd_jwt(&format!("{coll_jwt}~{d_enc}~"), Some(&issuer_jwk)).is_err());

    // 2-elem array disclosure in _sd object AND 3-elem object disclosure in array '...' rejected.
    let arr_disc = base64url_encode(br#"["s2","arr_val"]"#);
    let arr_hash = base64url_encode(&sha256(arr_disc.as_bytes()));
    let obj_using_arr_jwt = sign_jws_with_custom_header(
        r#"{"alg":"ES256","typ":"dc+sd-jwt"}"#,
        &format!(r#"{{"_sd":["{arr_hash}"]}}"#),
        &issuer,
    );
    assert!(parse_sd_jwt(&format!("{obj_using_arr_jwt}~{arr_disc}~"), Some(&issuer_jwk)).is_err());

    let arr_using_obj_jwt = sign_jws_with_custom_header(
        r#"{"alg":"ES256","typ":"dc+sd-jwt"}"#,
        &format!(r#"{{"items":[{{"...":"{d_hash}"}}]}}"#),
        &issuer,
    );
    assert!(parse_sd_jwt(&format!("{arr_using_obj_jwt}~{d_enc}~"), Some(&issuer_jwk)).is_err());

    // Nested _sd inside object inside array resolves cleanly.
    let nested_secret_disc = base64url_encode(br#"["s3","secret","ok"]"#);
    let nested_secret_hash = base64url_encode(&sha256(nested_secret_disc.as_bytes()));
    let outer_elem_disc = base64url_encode(
        format!(r#"["s4",{{"_sd":["{nested_secret_hash}"]}}]"#).as_bytes(),
    );
    let outer_elem_hash = base64url_encode(&sha256(outer_elem_disc.as_bytes()));
    let nested_jwt = sign_jws_with_custom_header(
        r#"{"alg":"ES256","typ":"dc+sd-jwt"}"#,
        &format!(r#"{{"entries":[{{"...":"{outer_elem_hash}"}}]}}"#),
        &issuer,
    );
    let nested_token = format!("{nested_jwt}~{outer_elem_disc}~{nested_secret_disc}~");
    let nested_res = verify_sd_jwt(&nested_token, &expect).unwrap();
    assert_eq!(nested_res.failures, vec![]);
    assert_eq!(nested_res.credential.unreferenced_disclosures, 0);
    let entries_claim = nested_res
        .credential
        .claims
        .iter()
        .find(|c| c.path == "entries")
        .unwrap();
    let ClaimValue::Array(ref arr) = entries_claim.value else {
        panic!("expected entries array");
    };
    assert_eq!(arr.len(), 1);
    assert_eq!(
        arr[0].as_object().unwrap().get("secret").and_then(ClaimValue::as_str),
        Some("ok")
    );
}
