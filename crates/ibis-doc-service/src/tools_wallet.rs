// SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, BTreeSet};

use ibis_doc_model::sd_jwt::{base64url_decode, verify_es256};
use ibis_doc_model::sd_jwt_import::{parse_sd_jwt, parse_single_mdoc_text};
use ibis_doc_model::sd_jwt_mdoc::verify_mdoc_device_signature;
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, object, string};
use crate::service::Args;
use crate::{Service, ToolError};

pub(crate) fn tools() -> [Tool; 1] {
    [Tool {
        name: "app_get_wallet_presentation_diagnostics",
        description: "Compare one or more bundled SD-JWT / mdoc presentations against explicit attribute paths or an OpenID4VP 1.0 DCQL query (including multi-credential queries and credential_sets). Returns diagnostics, not a trust decision or claim values.",
        access: Access::Read,
        returns_content: true,
        schema: &|| {
            let mut schema = object(
                &[
                    ("format", json!({"enum": ["sd-jwt", "mdoc", "bundled"]})),
                    ("token", string("Compact SD-JWT or hex/base64url mdoc.")),
                    (
                        "vp_token",
                        json!({
                            "type": "object",
                            "description": "OpenID4VP 1.0 JSON object keyed by DCQL credential id(s).",
                            "minProperties": 1,
                            "additionalProperties": {
                                "type": "array", "minItems": 1, "maxItems": 1,
                                "items": {"type": "string", "minLength": 1}
                            }
                        }),
                    ),
                    (
                        "expected_paths",
                        json!({"type": "array", "items": {"type": "string"}}),
                    ),
                    (
                        "direct_post_body",
                        string("Raw application/x-www-form-urlencoded OpenID4VP response body."),
                    ),
                    (
                        "expected_state",
                        string(
                            "Expected state from the corresponding authorization request (direct_post only).",
                        ),
                    ),
                    ("dcql_query", json!({"type": "object"})),
                    ("issuer_jwk", json!({"type": "object"})),
                    (
                        "issuer_jwks",
                        json!({
                            "type": "object",
                            "description": "Optional per-credential-id map of public P-256 issuer JWKs for bundled multi-credential presentations.",
                            "additionalProperties": {"type": "object"}
                        }),
                    ),
                    ("nonce", string("Expected SD-JWT key binding or mdoc handover nonce.")),
                    ("audience", string("Expected SD-JWT key binding audience / mdoc client_id.")),
                    ("response_uri", string("Expected OpenID4VP response_uri for mdoc DeviceAuthentication verification.")),
                ],
                &[],
            );
            schema["allOf"] = json!([
                {"oneOf": [
                    {"required": ["token"]}, {"required": ["vp_token"]},
                    {"required": ["direct_post_body"]}
                ]},
                {"oneOf": [{"required": ["expected_paths"]}, {"required": ["dcql_query"]}]},
                {"if": {"not": {"required": ["token"]}}, "then": {"required": ["dcql_query"]}},
                {"if": {"required": ["token"]}, "then": {"required": ["format"]}},
                {"if": {"required": ["expected_state"]}, "then": {"required": ["direct_post_body"]}}
            ]);
            schema
        },
        run: |_, args| compare(args),
    }]
}

fn decode_segment(segment: &str) -> Option<Value> {
    serde_json::from_slice(&base64url_decode(segment)?).ok()
}

fn public_coords(jwk: &Value) -> Option<([u8; 32], [u8; 32])> {
    if jwk["kty"] != "EC" || jwk["crv"] != "P-256" || jwk.get("d").is_some() {
        return None;
    }
    let x = base64url_decode(jwk["x"].as_str()?)?.try_into().ok()?;
    let y = base64url_decode(jwk["y"].as_str()?)?.try_into().ok()?;
    Some((x, y))
}

fn key_binding(token: &str) -> Option<(Value, bool)> {
    let (issuer, rest) = token.split_once('~')?;
    let kb = rest.rsplit('~').next()?;
    let (input, signature) = kb.rsplit_once('.')?;
    let (header, payload) = input.split_once('.')?;
    let header = decode_segment(header)?;
    let payload = decode_segment(payload)?;
    let issuer_payload = decode_segment(issuer.split('.').nth(1)?)?;
    let jwk = &issuer_payload["cnf"]["jwk"];
    let valid = (|| {
        let (x, y) = public_coords(jwk)?;
        let signature = base64url_decode(signature)?.try_into().ok()?;
        Some(
            header["alg"] == "ES256"
                && header["typ"] == "kb+jwt"
                && verify_es256(&x, &y, input.as_bytes(), &signature),
        )
    })()
    .unwrap_or(false);
    Some((payload, valid))
}

fn check_mdoc_device_auth(
    token: &str,
    audience: Option<&str>,
    nonce: Option<&str>,
    response_uri: Option<&str>,
) -> &'static str {
    let (Some(client_id), Some(nonce), Some(response_uri)) = (audience, nonce, response_uri) else {
        return "not_checked";
    };
    let Some(bytes) = base64url_decode(token) else {
        return "invalid";
    };
    if verify_mdoc_device_signature(&bytes, client_id, nonce, response_uri).is_ok() {
        "valid"
    } else {
        "invalid"
    }
}

fn parse_issuer_jwk_value(value: &Value) -> Result<String, ToolError> {
    if public_coords(value).is_some() {
        Ok(value.to_string())
    } else {
        Err(ToolError::invalid("issuer_jwk must be a public P-256 JWK"))
    }
}

fn presentation_input<'a>(
    args: &'a Value,
    vp_token: Option<&'a Value>,
) -> Result<(&'a str, Option<&'a str>), ToolError> {
    match (args.get("token"), vp_token) {
        (Some(_), None) => Ok((args.str_arg("token")?, None)),
        (None, Some(vp_token)) => {
            if args.get("expected_paths").is_some() {
                return Err(ToolError::invalid(
                    "vp_token requires dcql_query instead of expected_paths",
                ));
            }
            let (_, id) = crate::wallet_dcql::single_credential(&args["dcql_query"])?;
            let presentations = vp_token
                .as_object()
                .filter(|map| map.len() == 1)
                .ok_or_else(|| ToolError::invalid("vp_token must contain one credential id"))?;
            let entry = presentations
                .get(id)
                .ok_or_else(|| ToolError::invalid("vp_token credential id does not match DCQL"))?;
            let token = entry
                .as_array()
                .filter(|tokens| tokens.len() == 1)
                .and_then(|tokens| tokens[0].as_str())
                .filter(|token| !token.trim().is_empty())
                .ok_or_else(|| {
                    ToolError::invalid("vp_token entry must contain one presentation string")
                })?;
            Ok((token, Some(id)))
        }
        _ => Err(ToolError::invalid(
            "provide exactly one of token or vp_token",
        )),
    }
}

fn diagnose_credential_token(
    format: &str,
    token: &str,
    jwk: Option<&str>,
    dcql_credential: &Value,
    nonce: Option<&str>,
    audience: Option<&str>,
    response_uri: Option<&str>,
) -> Result<Value, ToolError> {
    let token = token.trim();
    if token.len() > 1024 * 1024 {
        return Err(ToolError::invalid("presentation exceeds 1 MiB"));
    }
    let parsed = match format {
        "sd-jwt" => parse_sd_jwt(token, jwk),
        "mdoc" => parse_single_mdoc_text(token, jwk),
        _ => return Err(ToolError::invalid("unsupported presentation format")),
    }
    .map_err(|_| ToolError::invalid("could not parse presentation"))?;

    let issuer_payload = if format == "sd-jwt" {
        token.split('.').nth(1).and_then(decode_segment)
    } else {
        None
    };
    let credential_type = if format == "mdoc" {
        Some(parsed.vct_or_doctype.as_str())
    } else {
        issuer_payload
            .as_ref()
            .and_then(|payload| payload["vct"].as_str())
    };
    let result = crate::wallet_dcql::compare_credential(
        dcql_credential,
        format,
        credential_type,
        &parsed.claims,
    )?;
    let kb = if format == "sd-jwt" {
        key_binding(token)
    } else {
        None
    };
    let check = |expected: Option<&str>, field: &str| {
        expected.and_then(|value| {
            kb.as_ref()
                .map(|(payload, _)| payload[field].as_str() == Some(value))
        })
    };
    let supplied_digests = if format == "sd-jwt" {
        token
            .split('~')
            .skip(1)
            .filter(|part| !part.is_empty() && !part.contains('.'))
            .count()
    } else {
        parsed.claims.len()
    };
    let device_authentication = if format == "mdoc" {
        check_mdoc_device_auth(token, audience, nonce, response_uri)
    } else {
        "not_applicable"
    };
    Ok(json!({
        "format": format,
        "dcql": {
            "credential_type_matches": result.credential_type_matches,
            "value_mismatch_paths": result.value_mismatches,
        },
        "disclosed_paths": result.actual,
        "missing_paths": result.expected.difference(&result.actual).collect::<Vec<_>>(),
        "unexpected_paths": result.actual.difference(&result.expected).collect::<Vec<_>>(),
        "issuer_signature_valid": jwk.and(parsed.signature_valid),
        "disclosure_digests_verified": parsed.digests_verified,
        "supplied_disclosure_digests_match": supplied_digests == parsed.digests_verified,
        "disclosure_digests_total": parsed.digests_total,
        "holder_signature_valid": kb.as_ref().map(|(_, valid)| valid),
        "holder_sd_hash_valid": parsed.kb_sd_hash_valid,
        "nonce_matches": check(nonce, "nonce"),
        "audience_matches": check(audience, "aud"),
        "issuer_trust": "not_checked",
        "device_authentication": device_authentication,
    }))
}

fn compare_bundled(
    args: &Value,
    vp_token: &Value,
    query: &Value,
    state_matches: Option<bool>,
) -> Result<Value, ToolError> {
    if args.get("expected_paths").is_some() {
        return Err(ToolError::invalid(
            "vp_token requires dcql_query instead of expected_paths",
        ));
    }
    let parsed_dcql = crate::wallet_dcql::parse_query(query)?;
    let presentations = vp_token
        .as_object()
        .filter(|map| !map.is_empty())
        .ok_or_else(|| ToolError::invalid("vp_token must be a non-empty JSON object"))?;

    let default_jwk = match args.get("issuer_jwk") {
        Some(key) => Some(parse_issuer_jwk_value(key)?),
        None => None,
    };
    let mut per_cred_jwks = BTreeMap::new();
    if let Some(map_val) = args.get("issuer_jwks") {
        let map = map_val
            .as_object()
            .ok_or_else(|| ToolError::invalid("issuer_jwks must be an object"))?;
        for (cred_id, jwk_val) in map {
            per_cred_jwks.insert(cred_id.clone(), parse_issuer_jwk_value(jwk_val)?);
        }
    }

    let nonce = args.opt_str("nonce")?;
    let audience = args.opt_str("audience")?;
    let response_uri = args.opt_str("response_uri")?;
    let by_id: BTreeMap<&str, &Value> = parsed_dcql
        .credentials
        .iter()
        .map(|(cred, id)| (*id, *cred))
        .collect();

    let mut presented_ids = BTreeSet::new();
    let mut per_credential = serde_json::Map::new();
    for (id, entry) in presentations {
        let Some(dcql_credential) = by_id.get(id.as_str()) else {
            return Err(ToolError::invalid(
                "vp_token credential id does not match DCQL",
            ));
        };
        let token = entry
            .as_array()
            .filter(|tokens| tokens.len() == 1)
            .and_then(|tokens| tokens[0].as_str())
            .filter(|token| !token.trim().is_empty())
            .ok_or_else(|| {
                ToolError::invalid("vp_token entry must contain one presentation string")
            })?;
        let format = crate::wallet_dcql::credential_format(dcql_credential)?;
        let jwk = per_cred_jwks
            .get(id)
            .map(String::as_str)
            .or(default_jwk.as_deref());
        let diag = diagnose_credential_token(
            format,
            token,
            jwk,
            dcql_credential,
            nonce,
            audience,
            response_uri,
        )?;
        presented_ids.insert(id.clone());
        per_credential.insert(id.clone(), diag);
    }

    let sets_eval = crate::wallet_dcql::evaluate_credential_sets(&parsed_dcql, &presented_ids);
    let split_wallet_os_credential_ids: Vec<&str> = parsed_dcql
        .credentials
        .iter()
        .filter(|(cred, _)| crate::wallet_dcql::is_official_mobile_mynumber_query(cred))
        .map(|(_, id)| *id)
        .collect();

    Ok(json!({
        "format": "bundled",
        "bundled": true,
        "state_matches": state_matches,
        "presented_credential_ids": presented_ids,
        "credential_sets_satisfied": sets_eval.satisfied,
        "missing_required_credential_ids": sets_eval.missing_required_ids,
        "split_wallet_os_credential_ids": split_wallet_os_credential_ids,
        "credentials": per_credential,
    }))
}

fn compare(args: &Value) -> Result<Value, ToolError> {
    let body = args.opt_str("direct_post_body")?;
    let expected_state = args.opt_str("expected_state")?;
    if body.is_some() && (args.get("vp_token").is_some() || args.get("token").is_some()) {
        return Err(ToolError::invalid("provide exactly one presentation input"));
    }
    if expected_state.is_some() && body.is_none() {
        return Err(ToolError::invalid(
            "expected_state requires direct_post_body",
        ));
    }
    let direct_post = body.map(crate::wallet_direct_post::parse).transpose()?;
    let vp_token = direct_post
        .as_ref()
        .map(|post| &post.vp_token)
        .or_else(|| args.get("vp_token"));
    let state_matches = expected_state.map(|expected| {
        direct_post.as_ref().and_then(|post| post.state.as_deref()) == Some(expected)
    });

    // Multi-credential OpenID4VP 1.0 DCQL bundling path:
    if let (Some(vp_token), Some(query)) = (vp_token, args.get("dcql_query")) {
        let is_multi_dcql = query
            .get("credentials")
            .and_then(Value::as_array)
            .is_some_and(|xs| xs.len() > 1)
            || query.get("credential_sets").is_some()
            || vp_token.as_object().is_some_and(|m| m.len() > 1)
            || args.opt_str("format")? == Some("bundled");
        if is_multi_dcql {
            return compare_bundled(args, vp_token, query, state_matches);
        }
    }

    let (token, credential_id) = presentation_input(args, vp_token)?;
    let token = token.trim();
    if token.len() > 1024 * 1024 {
        return Err(ToolError::invalid("presentation exceeds 1 MiB"));
    }
    let nonce = args.opt_str("nonce")?;
    let audience = args.opt_str("audience")?;
    let response_uri = args.opt_str("response_uri")?;
    let jwk = match args.get("issuer_jwk") {
        Some(key) => Some(parse_issuer_jwk_value(key)?),
        None => None,
    };
    let format = match args.opt_str("format")? {
        Some(f) => f,
        None => {
            if let Some(query) = args.get("dcql_query") {
                let (cred, _) = crate::wallet_dcql::single_credential(query)?;
                crate::wallet_dcql::credential_format(cred)?
            } else {
                return Err(ToolError::invalid("missing required argument: format"));
            }
        }
    };
    let parsed = match format {
        "sd-jwt" => parse_sd_jwt(token, jwk.as_deref()),
        "mdoc" => parse_single_mdoc_text(token, jwk.as_deref()),
        _ => return Err(ToolError::invalid("unsupported presentation format")),
    }
    .map_err(|_| ToolError::invalid("could not parse presentation"))?;
    let (expected, actual, dcql) = match (args.get("expected_paths"), args.get("dcql_query")) {
        (Some(paths), None) => {
            let expected = paths
                .as_array()
                .ok_or_else(|| ToolError::invalid("expected_paths must be an array"))?
                .iter()
                .map(|path| {
                    path.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| ToolError::invalid("expected paths must be strings"))
                })
                .collect::<Result<BTreeSet<_>, _>>()?;
            let actual = parsed
                .claims
                .iter()
                .filter(|claim| format == "mdoc" || !matches!(claim.path.as_str(), "iss" | "vct"))
                .map(|claim| claim.path.clone())
                .collect();
            (expected, actual, Value::Null)
        }
        (None, Some(query)) => {
            let issuer_payload = if format == "sd-jwt" {
                token.split('.').nth(1).and_then(decode_segment)
            } else {
                None
            };
            let credential_type = if format == "mdoc" {
                Some(parsed.vct_or_doctype.as_str())
            } else {
                issuer_payload
                    .as_ref()
                    .and_then(|payload| payload["vct"].as_str())
            };
            let result =
                crate::wallet_dcql::compare(query, format, credential_type, &parsed.claims)?;
            let diagnostics = json!({
                "credential_type_matches": result.credential_type_matches,
                "value_mismatch_paths": result.value_mismatches,
            });
            (result.expected, result.actual, diagnostics)
        }
        _ => {
            return Err(ToolError::invalid(
                "provide exactly one of expected_paths or dcql_query",
            ));
        }
    };
    let kb = if format == "sd-jwt" {
        key_binding(token)
    } else {
        None
    };
    let check = |expected: Option<&str>, field: &str| {
        expected.and_then(|value| {
            kb.as_ref()
                .map(|(payload, _)| payload[field].as_str() == Some(value))
        })
    };
    let supplied_digests = if format == "sd-jwt" {
        token
            .split('~')
            .skip(1)
            .filter(|part| !part.is_empty() && !part.contains('.'))
            .count()
    } else {
        parsed.claims.len()
    };
    let device_authentication = if format == "mdoc" {
        check_mdoc_device_auth(token, audience, nonce, response_uri)
    } else {
        "not_applicable"
    };
    Ok(json!({
        "format": format,
        "dcql": dcql,
        "vp_token_credential_id": credential_id,
        "state_matches": state_matches,
        "disclosed_paths": actual,
        "missing_paths": expected.difference(&actual).collect::<Vec<_>>(),
        "unexpected_paths": actual.difference(&expected).collect::<Vec<_>>(),
        "issuer_signature_valid": jwk.as_ref().and(parsed.signature_valid),
        "disclosure_digests_verified": parsed.digests_verified,
        "supplied_disclosure_digests_match": supplied_digests == parsed.digests_verified,
        "disclosure_digests_total": parsed.digests_total,
        "holder_signature_valid": kb.as_ref().map(|(_, valid)| valid),
        "holder_sd_hash_valid": parsed.kb_sd_hash_valid,
        "nonce_matches": check(nonce, "nonce"),
        "audience_matches": check(audience, "aud"),
        "issuer_trust": "not_checked",
        "device_authentication": device_authentication,
    }))
}

pub fn run_cli(args: &Value) -> Result<Value, ToolError> {
    let mut service = Service::new(&[], true, Default::default());
    service.call("app_get_wallet_presentation_diagnostics", args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_doc_model::SlideId;
    use ibis_doc_model::civ_dc::MYNUMBER_OFFICIAL_MDOC_DOCTYPE;
    use ibis_doc_model::sd_jwt::{
        Es256KeyPair, Oid4vpRequest, SdJwtOptions, base64url_encode, issue_sd_jwt,
        present_existing_sd_jwt,
    };
    use ibis_doc_model::sd_jwt_binding::{
        BindingSource, BoundClaim, ClaimValue, SheetClaimBindings,
    };
    use ibis_doc_model::sd_jwt_mdoc::{
        MdocOptions, P256PublicKey, issue_holder_bound_mdoc_with_public_key,
        present_holder_bound_mdoc_with_signer,
    };

    #[test]
    fn bundled_multi_credential_dcql_verifies_mdoc_and_sd_jwt_and_split_wallet() {
        let issuer = Es256KeyPair::from_secret_bytes([11; 32]).unwrap();
        let holder_hw = Es256KeyPair::from_secret_bytes([22; 32]).unwrap();
        let client_id = "x509_san_dns:verifier.example";
        let nonce = "bundled-nonce-001";
        let response_uri = "https://verifier.example/direct_post";
        let state = "session-state-99";

        // 1) Physical card evidence mDOC (e.g. driver's license or My Number card evidence)
        let mdoc_bindings = SheetClaimBindings {
            slide: SlideId(0),
            claims: vec![
                BoundClaim {
                    path: vec!["name".into()],
                    path_str: "name".into(),
                    selective: true,
                    value: ClaimValue::String("試験 太郎".into()),
                    disclose: true,
                    source: BindingSource::Cell { row: 0, column: 0 },
                },
                BoundClaim {
                    path: vec!["address".into()],
                    path_str: "address".into(),
                    selective: true,
                    value: ClaimValue::String("架空住所".into()),
                    disclose: false,
                    source: BindingSource::Cell { row: 1, column: 0 },
                },
            ],
            disclosures: BTreeMap::new(),
        };
        let mdoc_opts = MdocOptions {
            doc_type: "dev.sorane.card-evidence.mynumber.1".into(),
            name_space: "dev.sorane.card-evidence.mynumber.1".into(),
        };
        let issuer_signed = issue_holder_bound_mdoc_with_public_key(
            &mdoc_bindings,
            &mdoc_opts,
            &issuer,
            &P256PublicKey::from_keypair(&holder_hw),
            &[vec![0x30, 0x03, 0x01, 0x01, 0x00]],
            ["2026-12-01T00:00:00Z", "2027-12-01T00:00:00Z"],
            &[[1u8; 16], [2u8; 16]],
        )
        .unwrap();
        let mdoc_resp = present_holder_bound_mdoc_with_signer(
            &issuer_signed,
            &mdoc_opts,
            &BTreeSet::from(["name".into()]),
            client_id,
            nonce,
            response_uri,
            &holder_hw,
        )
        .unwrap();
        let mdoc_b64 = base64url_encode(&mdoc_resp);

        // 2) Accompanying SD-JWT VC (e.g. employment/qualification VC)
        let sd_bindings = SheetClaimBindings {
            slide: SlideId(0),
            claims: vec![BoundClaim {
                path: vec!["role".into()],
                path_str: "role".into(),
                selective: true,
                value: ClaimValue::String("engineer".into()),
                disclose: true,
                source: BindingSource::Cell { row: 0, column: 0 },
            }],
            disclosures: BTreeMap::new(),
        };
        let mut sd_opts = SdJwtOptions::default();
        sd_opts.default_vct = Some("https://example.org/credentials/employment".into());
        sd_opts.holder_public_jwk = Some(holder_hw.to_public_jwk());
        let sd_issued = issue_sd_jwt(&sd_bindings, &sd_opts, &issuer);
        let sd_presented = present_existing_sd_jwt(
            &sd_issued.sd_jwt_all,
            Some(&["role".into()]),
            client_id,
            nonce,
            1_764_600_000,
            &holder_hw,
        )
        .unwrap();

        // 3) Multi-credential DCQL with credential_sets allowing either official smartphone My Number
        //    Card (Pattern A OS wallet) OR local physical card evidence mdoc, bundled with employment SD-JWT.
        let dcql = json!({
            "credentials": [
                {
                    "id": "mobile_mnc",
                    "format": "mso_mdoc",
                    "meta": { "doctype_value": MYNUMBER_OFFICIAL_MDOC_DOCTYPE },
                    "claims": [
                        { "path": ["org.iso.23220.1.jp", "name"] }
                    ]
                },
                {
                    "id": "card_id",
                    "format": "mso_mdoc",
                    "meta": { "doctype_value": "dev.sorane.card-evidence.mynumber.1" },
                    "claims": [
                        { "path": ["dev.sorane.card-evidence.mynumber.1", "name"] }
                    ]
                },
                {
                    "id": "emp_vc",
                    "format": "dc+sd-jwt",
                    "meta": { "vct_values": ["https://example.org/credentials/employment"] },
                    "claims": [
                        { "path": ["role"] }
                    ]
                }
            ],
            "credential_sets": [
                {
                    "options": [["mobile_mnc", "emp_vc"], ["card_id", "emp_vc"]],
                    "required": true
                }
            ]
        });

        let req_json = json!({
            "client_id": client_id,
            "nonce": nonce,
            "response_uri": response_uri,
            "response_mode": "direct_post",
            "state": state,
            "dcql_query": dcql,
        })
        .to_string();
        let oid4vp = Oid4vpRequest::parse(&req_json).unwrap();
        let split = oid4vp.partition_for_split_wallet();
        assert_eq!(split.external_os_wallet.len(), 1);
        assert_eq!(split.external_os_wallet[0].id, "mobile_mnc");
        assert_eq!(split.local_docs_wallet.len(), 2);

        let body = oid4vp
            .build_multi_credential_direct_post_body(&BTreeMap::from([
                ("card_id".to_string(), vec![mdoc_b64]),
                ("emp_vc".to_string(), vec![sd_presented.kb.vp_token]),
            ]))
            .unwrap();

        let issuer_jwk: Value = serde_json::from_str(&issuer.to_public_jwk_json()).unwrap();
        let diag = run_cli(&json!({
            "direct_post_body": body,
            "expected_state": state,
            "dcql_query": dcql,
            "issuer_jwk": issuer_jwk,
            "nonce": nonce,
            "audience": client_id,
            "response_uri": response_uri,
        }))
        .unwrap();

        assert_eq!(diag["bundled"], json!(true));
        assert_eq!(diag["state_matches"], json!(true));
        assert_eq!(diag["credential_sets_satisfied"], json!(true));
        assert_eq!(diag["split_wallet_os_credential_ids"], json!(["mobile_mnc"]));
        assert_eq!(diag["credentials"]["card_id"]["device_authentication"], json!("valid"));
        assert_eq!(diag["credentials"]["card_id"]["dcql"]["credential_type_matches"], json!(true));
        assert_eq!(diag["credentials"]["card_id"]["missing_paths"], json!([]));
        assert_eq!(diag["credentials"]["emp_vc"]["issuer_signature_valid"], json!(true));
        assert_eq!(diag["credentials"]["emp_vc"]["holder_signature_valid"], json!(true));
        assert_eq!(diag["credentials"]["emp_vc"]["nonce_matches"], json!(true));
        assert_eq!(diag["credentials"]["emp_vc"]["audience_matches"], json!(true));
    }
}

