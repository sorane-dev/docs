// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Conformance test against `C2SP/wycheproof` v1 test vectors (`target/wycheproof/`).
//! Run `scripts/test-data/fetch-wycheproof.sh` first, then run with `--ignored`.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes128Gcm, Aes256Gcm};
use ed25519_dalek::{Signature as EdSig, VerifyingKey as EdVk};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use p256::ecdsa::signature::Verifier as _;
use p256::ecdsa::{Signature as P256Sig, VerifyingKey as P256Vk};
use p384::ecdsa::{Signature as P384Sig, VerifyingKey as P384Vk};
use serde_json::Value;
use sha2::Sha256;

fn wycheproof_dir() -> std::path::PathBuf {
    std::env::var_os("IBIS_WYCHEPROOF")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/wycheproof")
        })
}

fn load_json(name: &str) -> Value {
    let path = wycheproof_dir().join(name);
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!("{}: {e} (run scripts/test-data/fetch-wycheproof.sh)", path.display())
    });
    serde_json::from_str(&raw).unwrap()
}

fn from_hex(s: &str) -> Vec<u8> {
    assert!(s.len() % 2 == 0, "odd hex len: {s}");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
#[ignore = "needs target/wycheproof/: run scripts/test-data/fetch-wycheproof.sh"]
fn wycheproof_x25519_and_chacha20poly1305_and_aead_and_signatures() {
    // 1. X25519 (sorane-pki pure-Rust implementation)
    let x_doc = load_json("x25519_test.json");
    let mut x_count = 0usize;
    for group in x_doc["testGroups"].as_array().unwrap() {
        for tc in group["tests"].as_array().unwrap() {
            let result = tc["result"].as_str().unwrap();
            let pub_b: [u8; 32] = from_hex(tc["public"].as_str().unwrap()).try_into().unwrap();
            let priv_b: [u8; 32] = from_hex(tc["private"].as_str().unwrap()).try_into().unwrap();
            let expected: [u8; 32] = from_hex(tc["shared"].as_str().unwrap()).try_into().unwrap();
            let shared = sorane_pki::age_crypto::wycheproof_x25519(&priv_b, &pub_b);
            if result == "valid" || result == "acceptable" {
                assert_eq!(shared, expected, "x25519 tc {}", tc["tcId"]);
            }
            x_count += 1;
        }
    }

    // 2. ChaCha20-Poly1305 (sorane-pki pure-Rust implementation)
    let cc_doc = load_json("chacha20_poly1305_test.json");
    let mut cc_count = 0usize;
    for group in cc_doc["testGroups"].as_array().unwrap() {
        for tc in group["tests"].as_array().unwrap() {
            let result = tc["result"].as_str().unwrap();
            let key: [u8; 32] = from_hex(tc["key"].as_str().unwrap()).try_into().unwrap();
            let iv = from_hex(tc["iv"].as_str().unwrap());
            let aad = from_hex(tc["aad"].as_str().unwrap());
            let ct = from_hex(tc["ct"].as_str().unwrap());
            let tag = from_hex(tc["tag"].as_str().unwrap());
            let msg = from_hex(tc["msg"].as_str().unwrap());
            let Ok(nonce12): Result<[u8; 12], _> = iv.try_into() else {
                assert_eq!(result, "invalid", "chacha20 tc {}", tc["tcId"]);
                cc_count += 1;
                continue;
            };
            let mut combined = ct;
            combined.extend_from_slice(&tag);
            let res = sorane_pki::age_crypto::wycheproof_chacha20poly1305_open_aad(
                &key, nonce12, &aad, &combined,
            );
            match result {
                "valid" => assert_eq!(res.unwrap(), msg, "chacha20 tc {}", tc["tcId"]),
                "invalid" => assert!(res.is_err(), "chacha20 invalid tc {} accepted", tc["tcId"]),
                _ => {}
            }
            cc_count += 1;
        }
    }

    // 3. AES-GCM (128 & 256)
    let aes_doc = load_json("aes_gcm_test.json");
    let mut aes_count = 0usize;
    for group in aes_doc["testGroups"].as_array().unwrap() {
        let key_bits = group["keySize"].as_u64().unwrap();
        let iv_bits = group["ivSize"].as_u64().unwrap();
        let tag_bits = group["tagSize"].as_u64().unwrap();
        if !matches!(key_bits, 128 | 256) || iv_bits != 96 || tag_bits != 128 {
            continue;
        }
        for tc in group["tests"].as_array().unwrap() {
            let result = tc["result"].as_str().unwrap();
            let key = from_hex(tc["key"].as_str().unwrap());
            let iv = from_hex(tc["iv"].as_str().unwrap());
            let aad = from_hex(tc["aad"].as_str().unwrap());
            let ct = from_hex(tc["ct"].as_str().unwrap());
            let tag = from_hex(tc["tag"].as_str().unwrap());
            let msg = from_hex(tc["msg"].as_str().unwrap());
            let mut combined = ct;
            combined.extend_from_slice(&tag);
            let payload = Payload { msg: &combined, aad: &aad };
            let nonce = aes_gcm::Nonce::from_slice(&iv);
            let res = if key_bits == 128 {
                Aes128Gcm::new_from_slice(&key).unwrap().decrypt(nonce, payload)
            } else {
                Aes256Gcm::new_from_slice(&key).unwrap().decrypt(nonce, payload)
            };
            match result {
                "valid" => assert_eq!(res.unwrap(), msg, "aes-gcm tc {}", tc["tcId"]),
                "invalid" => assert!(res.is_err(), "aes-gcm invalid tc {} accepted", tc["tcId"]),
                _ => {}
            }
            aes_count += 1;
        }
    }

    // 4. Ed25519
    let ed_doc = load_json("ed25519_test.json");
    let mut ed_count = 0usize;
    for group in ed_doc["testGroups"].as_array().unwrap() {
        let pk_bytes: [u8; 32] = from_hex(group["publicKey"]["pk"].as_str().unwrap())
            .try_into()
            .unwrap();
        let Ok(vk) = EdVk::from_bytes(&pk_bytes) else {
            continue;
        };
        for tc in group["tests"].as_array().unwrap() {
            let result = tc["result"].as_str().unwrap();
            let msg = from_hex(tc["msg"].as_str().unwrap());
            let sig_b = from_hex(tc["sig"].as_str().unwrap());
            let ok = sig_b
                .try_into()
                .ok()
                .and_then(|arr: [u8; 64]| EdSig::from_bytes(&arr).into())
                .is_some_and(|sig: EdSig| vk.verify_strict(&msg, &sig).is_ok());
            match result {
                "valid" => assert!(ok, "ed25519 valid tc {} failed", tc["tcId"]),
                "invalid" => assert!(!ok, "ed25519 invalid tc {} accepted", tc["tcId"]),
                _ => {}
            }
            ed_count += 1;
        }
    }

    // 5. ECDSA P-256 (SHA-256)
    let p256_doc = load_json("ecdsa_secp256r1_sha256_test.json");
    let mut p256_count = 0usize;
    for group in p256_doc["testGroups"].as_array().unwrap() {
        let uncompressed = from_hex(group["publicKey"]["uncompressed"].as_str().unwrap());
        let Ok(vk) = P256Vk::from_sec1_bytes(&uncompressed) else {
            continue;
        };
        for tc in group["tests"].as_array().unwrap() {
            let result = tc["result"].as_str().unwrap();
            let msg = from_hex(tc["msg"].as_str().unwrap());
            let sig_b = from_hex(tc["sig"].as_str().unwrap());
            let ok = P256Sig::from_der(&sig_b)
                .is_ok_and(|sig| vk.verify(&msg, &sig).is_ok());
            match result {
                "valid" => assert!(ok, "p256 valid tc {} failed", tc["tcId"]),
                "invalid" => assert!(!ok, "p256 invalid tc {} accepted", tc["tcId"]),
                _ => {}
            }
            p256_count += 1;
        }
    }

    // 6. ECDSA P-384 (SHA-384)
    let p384_doc = load_json("ecdsa_secp384r1_sha384_test.json");
    let mut p384_count = 0usize;
    for group in p384_doc["testGroups"].as_array().unwrap() {
        let uncompressed = from_hex(group["publicKey"]["uncompressed"].as_str().unwrap());
        let Ok(vk) = P384Vk::from_sec1_bytes(&uncompressed) else {
            continue;
        };
        for tc in group["tests"].as_array().unwrap() {
            let result = tc["result"].as_str().unwrap();
            let msg = from_hex(tc["msg"].as_str().unwrap());
            let sig_b = from_hex(tc["sig"].as_str().unwrap());
            let ok = P384Sig::from_der(&sig_b)
                .is_ok_and(|sig| vk.verify(&msg, &sig).is_ok());
            match result {
                "valid" => assert!(ok, "p384 valid tc {} failed", tc["tcId"]),
                "invalid" => assert!(!ok, "p384 invalid tc {} accepted", tc["tcId"]),
                _ => {}
            }
            p384_count += 1;
        }
    }

    // 7. HKDF-SHA256 & HMAC-SHA256
    let hkdf_doc = load_json("hkdf_sha256_test.json");
    let mut hkdf_count = 0usize;
    for group in hkdf_doc["testGroups"].as_array().unwrap() {
        for tc in group["tests"].as_array().unwrap() {
            let result = tc["result"].as_str().unwrap();
            let ikm = from_hex(tc["ikm"].as_str().unwrap());
            let salt = from_hex(tc["salt"].as_str().unwrap());
            let info = from_hex(tc["info"].as_str().unwrap());
            let size = tc["size"].as_u64().unwrap() as usize;
            let expected = from_hex(tc["okm"].as_str().unwrap());
            let hk = Hkdf::<Sha256>::new(Some(&salt), &ikm);
            let mut okm = vec![0u8; size];
            let res = hk.expand(&info, &mut okm);
            match result {
                "valid" => {
                    res.unwrap();
                    assert_eq!(okm, expected, "hkdf tc {}", tc["tcId"]);
                }
                "invalid" => assert!(res.is_err(), "hkdf invalid tc {} accepted", tc["tcId"]),
                _ => {}
            }
            hkdf_count += 1;
        }
    }

    let hmac_doc = load_json("hmac_sha256_test.json");
    let mut hmac_count = 0usize;
    for group in hmac_doc["testGroups"].as_array().unwrap() {
        let tag_bytes = group["tagSize"].as_u64().unwrap() as usize / 8;
        for tc in group["tests"].as_array().unwrap() {
            let result = tc["result"].as_str().unwrap();
            let key = from_hex(tc["key"].as_str().unwrap());
            let msg = from_hex(tc["msg"].as_str().unwrap());
            let tag = from_hex(tc["tag"].as_str().unwrap());
            let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&key).unwrap();
            mac.update(&msg);
            let out = &mac.finalize().into_bytes()[..tag_bytes];
            let ok = out == tag.as_slice();
            match result {
                "valid" => assert!(ok, "hmac valid tc {} failed", tc["tcId"]),
                "invalid" => assert!(!ok, "hmac invalid tc {} accepted", tc["tcId"]),
                _ => {}
            }
            hmac_count += 1;
        }
    }

    eprintln!(
        "Wycheproof: x25519={x_count}, chacha20poly1305={cc_count}, aes_gcm={aes_count}, ed25519={ed_count}, p256={p256_count}, p384={p384_count}, hkdf={hkdf_count}, hmac={hmac_count}"
    );
    assert!(x_count >= 500 && cc_count >= 300 && ed_count >= 140 && p256_count >= 400);
}
