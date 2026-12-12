// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! IETF SD-JWT (RFC 9901 / draft-ietf-oauth-sd-jwt) & OpenID4VP conformance tests.

use sorane_vc::sd_jwt::{
    Es256KeyPair, Oid4vpRequest, base64url_encode, list_sd_jwt_disclosure_paths,
    present_existing_sd_jwt, sha256,
};

fn make_disclosure(json_array: &str) -> (String, String) {
    let encoded = base64url_encode(json_array.as_bytes());
    let digest = base64url_encode(&sha256(encoded.as_bytes()));
    (encoded, digest)
}

#[test]
fn ietf_sd_jwt_nested_array_decoy_and_selective_presentation() {
    let issuer = Es256KeyPair::demo_issuer_key();
    let holder = Es256KeyPair::demo_holder_key();

    let (d_street, h_street) = make_disclosure(r#"["salt1","street","1-1-1 Kasumigaseki"]"#);
    let (d_addr, h_addr) =
        make_disclosure(&format!(r#"["salt2","address",{{"_sd":["{h_street}"]}}]"#));
    let (d_nat0, h_nat0) = make_disclosure(r#"["salt3","JP"]"#);
    let (d_nat1, h_nat1) = make_disclosure(r#"["salt4","US"]"#);
    let decoy = base64url_encode(&sha256(b"decoy-salt"));

    let header = r#"{"alg":"ES256","typ":"vc+sd-jwt"}"#;
    let payload = format!(
        r#"{{"_sd_alg":"sha-256","_sd":["{h_addr}","{decoy}"],"nationalities":[{{"...":"{h_nat0}"}},{{"...":"{h_nat1}"}}],"cnf":{{"jwk":{}}}}}"#,
        holder.to_public_jwk_json()
    );
    let jws = issuer.sign_jws(header, &payload);
    let raw_sd_jwt = format!("{jws}~{d_addr}~{d_street}~{d_nat0}~{d_nat1}~");

    let paths = list_sd_jwt_disclosure_paths(&raw_sd_jwt).unwrap();
    let names: Vec<&str> = paths.iter().map(|(p, _)| p.as_str()).collect();
    assert!(names.contains(&"address"), "got: {names:?}");
    assert!(names.contains(&"address.street"), "got: {names:?}");
    assert!(names.contains(&"nationalities.0"), "got: {names:?}");
    assert!(names.contains(&"nationalities.1"), "got: {names:?}");

    // Selecting nested child automatically pulls in its ancestor disclosure `address`
    let selected = vec!["address.street".to_string(), "nationalities.0".to_string()];
    let presented = present_existing_sd_jwt(
        &raw_sd_jwt,
        Some(&selected),
        "nonce-123",
        "https://verifier.example",
        1_700_000_000,
        &holder,
    )
    .unwrap();
    assert!(presented.sd_jwt_without_kb.contains(&d_addr));
    assert!(presented.sd_jwt_without_kb.contains(&d_street));
    assert!(presented.sd_jwt_without_kb.contains(&d_nat0));
    assert!(!presented.sd_jwt_without_kb.contains(&d_nat1));
    assert!(!presented.kb.sd_hash.is_empty());
}

#[test]
fn ietf_sd_jwt_rejects_duplicate_disclosures_forbidden_names_and_unsupported_alg() {
    let issuer = Es256KeyPair::demo_issuer_key();
    let header = r#"{"alg":"ES256","typ":"vc+sd-jwt"}"#;

    // 1. Duplicate disclosure
    let (d1, h1) = make_disclosure(r#"["s1","given_name","Taro"]"#);
    let jws = issuer.sign_jws(header, &format!(r#"{{"_sd":["{h1}"]}}"#));
    let dup = format!("{jws}~{d1}~{d1}~");
    assert!(list_sd_jwt_disclosure_paths(&dup).is_err());

    // 2. Forbidden claim names `_sd` / `...`
    let (d_bad_sd, h_bad_sd) = make_disclosure(r#"["s1","_sd","bad"]"#);
    let jws_bad = issuer.sign_jws(header, &format!(r#"{{"_sd":["{h_bad_sd}"]}}"#));
    assert!(list_sd_jwt_disclosure_paths(&format!("{jws_bad}~{d_bad_sd}~")).is_err());

    let (d_bad_dots, h_bad_dots) = make_disclosure(r#"["s1","...","bad"]"#);
    let jws_dots = issuer.sign_jws(header, &format!(r#"{{"_sd":["{h_bad_dots}"]}}"#));
    assert!(list_sd_jwt_disclosure_paths(&format!("{jws_dots}~{d_bad_dots}~")).is_err());

    // 3. Unsupported `_sd_alg`
    let jws_512 = issuer.sign_jws(header, &format!(r#"{{"_sd_alg":"sha-512","_sd":["{h1}"]}}"#));
    assert!(list_sd_jwt_disclosure_paths(&format!("{jws_512}~{d1}~")).is_err());
}

#[test]
fn openid4vp_parses_dcql_uri_and_json_requests() {
    let uri = "openid4vp://?client_id=https%3A%2F%2Fverifier.example&nonce=n-99&response_mode=direct_post&response_uri=https%3A%2F%2Fverifier.example%2Fcb&dcql_query=%7B%22credentials%22%3A%5B%7B%22id%22%3A%22pid%22%2C%22format%22%3A%22dc%2Bsd-jwt%22%2C%22claims%22%3A%5B%7B%22path%22%3A%5B%22address%22%2C%22street%22%5D%7D%5D%7D%5D%7D";
    let parsed = Oid4vpRequest::parse(uri).expect("should parse OID4VP URI");
    assert_eq!(parsed.client_id, "https://verifier.example");
    assert_eq!(parsed.nonce, "n-99");
    assert_eq!(parsed.dcql_credential_id.as_deref(), Some("pid"));
    assert!(parsed.requested_claims.contains(&"address.street".to_string()));
}
