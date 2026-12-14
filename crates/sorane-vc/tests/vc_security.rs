// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

//! Security regression tests for `sorane-vc`: CSPRNG usage, explicit issuer JWK enforcement,
//! mDOC Tag-18 / MSO / digestID validation, SD-JWT RFC 9901 / JWK checks, and `verify_es256`.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use ibis_doc_model::SlideId;
use sorane_vc::civ_dc::MyNumberCardClaims;
use sorane_vc::ecdsa_sd_2023::issue_civ_ecdsa_sd_2023;
use sorane_vc::sd_jwt::{
    Es256KeyPair, Es256VerifyingKey, base64url_encode, hmac_sha256, verify_es256,
    verify_jws_with_verifier,
};
use sorane_vc::sd_jwt_mdoc::parse_issuer_signed_mdoc;
use sorane_vc::{
    BindingSource, BoundClaim, CborValue, ClaimValue, MdocOptions, SdJwtOptions,
    SheetClaimBindings, decode_cbor, encode_cbor, issue_mdoc, issue_sd_jwt, parse_mdoc_bytes,
    parse_sd_jwt,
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

#[test]
fn csprng_randomness_under_stand_in_mode() {
    let _guard = StandInGuard::enable();

    // 1. Ephemeral keypair generation uses CSPRNG.
    let eph1 = Es256KeyPair::generate_ephemeral("test-domain");
    let eph2 = Es256KeyPair::generate_ephemeral("test-domain");
    assert_ne!(eph1.secret_bytes(), eph2.secret_bytes());

    // 2. SD-JWT salts use CSPRNG.
    let issuer = Es256KeyPair::generate_ephemeral("issuer");
    let claims = make_bindings(&[("family_name", ClaimValue::String("Sato".into()), true)]);
    let sd1 = issue_sd_jwt(&claims, &SdJwtOptions::default(), &issuer);
    let sd2 = issue_sd_jwt(&claims, &SdJwtOptions::default(), &issuer);
    assert_ne!(sd1.disclosures[0].salt, sd2.disclosures[0].salt);

    // 3. mDOC IssuerSignedItem.random uses CSPRNG.
    let m1 = issue_mdoc(&claims, &MdocOptions::default(), &issuer);
    let m2 = issue_mdoc(&claims, &MdocOptions::default(), &issuer);
    let extract_salt = |bytes: &[u8]| -> Vec<u8> {
        let root = decode_cbor(bytes).unwrap();
        let item = root.map_get("documents").unwrap().as_array().unwrap()[0]
            .map_get("issuerSigned")
            .unwrap()
            .map_get("nameSpaces")
            .unwrap()
            .map_get("org.iso.18013.5.1")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .clone();
        let CborValue::Tag(24, inner) = item else {
            panic!("expected Tag 24");
        };
        decode_cbor(inner.as_bytes().unwrap())
            .unwrap()
            .map_get("random")
            .unwrap()
            .as_bytes()
            .unwrap()
            .to_vec()
    };
    let ms1 = extract_salt(&m1.device_response_all);
    let ms2 = extract_salt(&m2.device_response_all);
    assert_eq!(ms1.len(), 16);
    assert_eq!(ms2.len(), 16);
    assert_ne!(ms1, ms2);

    // 4. ECDSA-SD-2023 uses CSPRNG ephemeral key and HMAC key (distinct proofs on identical input).
    let civ = MyNumberCardClaims {
        name: Some("佐藤 花子".into()),
        birth_date: Some("19920202".into()),
        ..Default::default()
    }
    .to_bound_claims(None);
    let (_, p1) = issue_civ_ecdsa_sd_2023(
        &civ,
        &issuer,
        "did:web:docs.sorane.dev",
        "MyNumberCardCredential",
        "2026-12-14T00:00:00Z",
        "did:web:docs.sorane.dev#k1",
    )
    .unwrap();
    let (_, p2) = issue_civ_ecdsa_sd_2023(
        &civ,
        &issuer,
        "did:web:docs.sorane.dev",
        "MyNumberCardCredential",
        "2026-12-14T00:00:00Z",
        "did:web:docs.sorane.dev#k1",
    )
    .unwrap();
    assert_ne!(p1.hmac_key_b64u, p2.hmac_key_b64u);
    assert_ne!(p1.ephemeral_public_jwk, p2.ephemeral_public_jwk);
}

#[test]
fn explicit_issuer_jwk_never_falls_back_to_demo_or_header_key() {
    let demo = sorane_vc::demo_issuer_key();
    let claims = make_bindings(&[("family_name", ClaimValue::String("Tanaka".into()), true)]);

    // 1. SD-JWT signed by demo key WITH header.jwk matching demo key.
    let issued = issue_sd_jwt(&claims, &SdJwtOptions::default(), &demo);
    let payload_json = issued.payload.to_json();
    let header_with_jwk = format!(r#"{{"alg":"ES256","typ":"dc+sd-jwt","jwk":{}}}"#, demo.to_public_jwk_json());
    let jws_with_hdr = sign_jws_with_custom_header(&header_with_jwk, &payload_json, &demo);
    let mut parts: Vec<&str> = issued.sd_jwt_all.split('~').collect();
    parts[0] = &jws_with_hdr;
    let demo_sd_jwt = parts.join("~");

    // No issuer key given (None): signature is not checked (no fallback to demo/header key).
    assert_eq!(parse_sd_jwt(&demo_sd_jwt, None).unwrap().signature_valid, None);
    assert_eq!(
        parse_sd_jwt(&demo_sd_jwt, Some(&demo.to_public_jwk_json()))
            .unwrap()
            .signature_valid,
        Some(true)
    );

    // Caller supplies malformed/wrong-type JWK -> MUST return Some(false), never fallback to demo/header key.
    assert_eq!(
        parse_sd_jwt(&demo_sd_jwt, Some(r#"{"kty":"OKP","crv":"Ed25519","x":"AA","y":"AA"}"#))
            .unwrap()
            .signature_valid,
        Some(false)
    );
    assert_eq!(
        parse_sd_jwt(&demo_sd_jwt, Some("not-json"))
            .unwrap()
            .signature_valid,
        Some(false)
    );

    // Caller supplies wrong P-256 key -> MUST return Some(false).
    let stranger = Es256KeyPair::generate_ephemeral("stranger");
    assert_eq!(
        parse_sd_jwt(&demo_sd_jwt, Some(&stranger.to_public_jwk_json()))
            .unwrap()
            .signature_valid,
        Some(false)
    );

    // 2. mDOC signed by demo key.
    let demo_mdoc = issue_mdoc(&claims, &MdocOptions::default(), &demo);
    assert_eq!(
        parse_mdoc_bytes(&demo_mdoc.device_response_all, None)
            .unwrap()
            .signature_valid,
        None
    );
    assert_eq!(
        parse_mdoc_bytes(&demo_mdoc.device_response_all, Some(&demo.to_public_jwk_json()))
            .unwrap()
            .signature_valid,
        Some(true)
    );
    assert_eq!(
        parse_mdoc_bytes(
            &demo_mdoc.device_response_all,
            Some(r#"{"kty":"OKP","crv":"Ed25519","x":"AA","y":"AA"}"#)
        )
        .unwrap()
        .signature_valid,
        Some(false)
    );
    assert_eq!(
        parse_mdoc_bytes(&demo_mdoc.device_response_all, Some(&stranger.to_public_jwk_json()))
            .unwrap()
            .signature_valid,
        Some(false)
    );
}

#[test]
fn mdoc_cbor_and_sd_jwt_structural_hardening() {
    let issuer = Es256KeyPair::generate_ephemeral("issuer2");
    let claims = make_bindings(&[("given_name", ClaimValue::String("Ichiro".into()), true)]);
    let mdoc = issue_mdoc(&claims, &MdocOptions::default(), &issuer);
    let issuer_jwk = issuer.to_public_jwk_json();

    // Trailing CBOR bytes & duplicate CBOR map keys fail.
    let mut bad_cbor = mdoc.device_response_all.clone();
    bad_cbor.push(0x01);
    assert!(decode_cbor(&bad_cbor).is_err());
    assert!(decode_cbor(&[0xa2, 0x01, 0x01, 0x01, 0x02]).is_err());

    // Duplicate JSON object key fails.
    assert!(ClaimValue::parse_json(r#"{"k":1,"k":2}"#).is_err());

    // Inject unknown digestID=77 into IssuerSigned and wrap issuerAuth in Tag(18).
    let mut root_map = match decode_cbor(&mdoc.device_response_all).unwrap() {
        CborValue::Map(m) => m,
        _ => panic!("expected map"),
    };
    let docs_idx = root_map
        .iter()
        .position(|(k, _)| k.as_text() == Some("documents"))
        .unwrap();
    let forged = CborValue::Tag(
        24,
        Box::new(CborValue::Bytes(encode_cbor(&CborValue::Map(vec![
            (CborValue::Text("digestID".into()), CborValue::Unsigned(77)),
            (CborValue::Text("random".into()), CborValue::Bytes(vec![0x11; 16])),
            (CborValue::Text("elementIdentifier".into()), CborValue::Text("admin".into())),
            (CborValue::Text("elementValue".into()), CborValue::Bool(true)),
        ])))),
    );
    let issuer_signed_cbor = if let CborValue::Array(ref mut docs) = root_map[docs_idx].1
        && let CborValue::Map(ref mut doc_map) = docs[0]
        && let Some((_, is_val)) = doc_map
            .iter_mut()
            .find(|(k, _)| k.as_text() == Some("issuerSigned"))
    {
        if let CborValue::Map(ref mut is_map) = *is_val {
            if let Some((_, CborValue::Map(ns_map))) = is_map
                .iter_mut()
                .find(|(k, _)| k.as_text() == Some("nameSpaces"))
                && let Some((_, CborValue::Array(items))) = ns_map
                    .iter_mut()
                    .find(|(k, _)| k.as_text() == Some("org.iso.18013.5.1"))
            {
                items.push(forged);
            }
            if let Some((_, auth)) = is_map
                .iter_mut()
                .find(|(k, _)| k.as_text() == Some("issuerAuth"))
            {
                *auth = CborValue::Tag(18, Box::new(auth.clone()));
            }
        }
        is_val.clone()
    } else {
        panic!("unexpected mdoc structure");
    };

    let parsed_doc = parse_mdoc_bytes(&encode_cbor(&CborValue::Map(root_map)), Some(&issuer_jwk)).unwrap();
    assert_eq!(parsed_doc.signature_valid, Some(true));
    assert_eq!(parsed_doc.digests_total, 2);
    assert_eq!(parsed_doc.digests_verified, 1);

    let parsed_is = parse_issuer_signed_mdoc(&encode_cbor(&issuer_signed_cbor)).unwrap();
    assert_eq!(parsed_is.digests_total, 2);
    assert_eq!(parsed_is.digests_verified, 1);

    // SD-JWT unreferenced / repeated disclosures tracked on ParsedCredential.
    let issued_sd = issue_sd_jwt(&claims, &SdJwtOptions::default(), &issuer);
    let extra_disc = base64url_encode(br#"["salt9","extra","x"]"#);
    let with_unref = format!("{}{extra_disc}~", issued_sd.sd_jwt_all);
    let parsed_unref = parse_sd_jwt(&with_unref, Some(&issuer_jwk)).unwrap();
    assert_eq!(parsed_unref.unreferenced_disclosures, 1);
    assert_eq!(parsed_unref.repeated_disclosures, 0);

    let with_repeat = format!("{}{}~", issued_sd.sd_jwt_all, issued_sd.disclosures[0].encoded);
    let parsed_rep = parse_sd_jwt(&with_repeat, Some(&issuer_jwk)).unwrap();
    assert_eq!(parsed_rep.repeated_disclosures, 1);

    // Non-ES256 alg rejected even if signed with issuer key.
    let alg_none = sign_jws_with_custom_header(
        r#"{"alg":"none","typ":"dc+sd-jwt"}"#,
        &issued_sd.payload.to_json(),
        &issuer,
    );
    let parsed_alg_none =
        parse_sd_jwt(&format!("{alg_none}~{}~", issued_sd.disclosures[0].encoded), Some(&issuer_jwk))
            .unwrap();
    assert_eq!(parsed_alg_none.signature_valid, Some(false));

    // verify_jws_with_verifier rejects embedded string trick inside header.
    let vk = Es256VerifyingKey::from_keypair(&issuer);
    let trick_jws = sign_jws_with_custom_header(
        r#"{"note":"\"alg\":\"ES256\"","alg":"HS256"}"#,
        "{}",
        &issuer,
    );
    assert!(!verify_jws_with_verifier(&trick_jws, &vk));

    // verify_es256 & hmac_sha256 sanity checks.
    assert!(!verify_es256(&[1; 32], &[2; 32], b"msg", &[3; 64]));
    assert!(!verify_es256(&issuer.x, &issuer.y, b"msg", &[0; 64]));
    assert_ne!(hmac_sha256(b"key", b"data"), [0u8; 32]);
}
