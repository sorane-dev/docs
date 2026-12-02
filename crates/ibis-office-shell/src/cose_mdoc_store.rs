// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! RFC 9052 `COSE_Encrypt0` (`A256GCM`) encrypted at-rest store for ISO/IEC 18013-5 mDOC
//! `IssuerSigned` credentials paired with hardware-isolated [`DeviceKeySigner`] keys.
//!
//! Security invariants:
//! - Holder private keys are NEVER stored inside the encrypted credential blob; only the holder's
//!   public key resides in `MSO.deviceKeyInfo.deviceKey`, and presentation signatures are produced
//!   via [`DeviceKeySigner`] (Secure Enclave on macOS/iOS, AndroidKeyStore on Android).
//! - Decrypted `IssuerSigned` CBOR buffers are wrapped in [`Zeroizing`] so PII is scrubbed on drop.

use std::collections::BTreeSet;

use ibis_doc_model::sd_jwt_mdoc::{
    DeviceKeySigner, MdocOptions, ParsedIssuerSignedMdoc, cose_encrypt0_aad,
    cose_encrypt0_protected_a256gcm, decode_cose_encrypt0, encode_cose_encrypt0, is_cose_encrypt0,
    parse_issuer_signed_mdoc, present_holder_bound_mdoc_with_signer,
};
#[cfg(any(target_os = "android", target_os = "ios", target_os = "macos"))]
use ibis_doc_model::sd_jwt_mdoc::{P256PublicKey, der_ecdsa_p256_to_raw};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use zeroize::Zeroizing;

/// Upper size bound for an encrypted `COSE_Encrypt0` mDOC blob (matches `MAX_EVIDENCE_BYTES`).
pub const MAX_COSE_MDOC_BYTES: usize = 4 * 1024 * 1024;

/// Domain-separation `external_aad` bound into RFC 9052 `Enc_structure` for stored mDOC blobs.
pub const MDOC_STORE_EXTERNAL_AAD: &[u8] = b"sorane-docs:mdoc-store:v1";

/// Default alias for the hardware-isolated EC P-256 Device Key (AndroidKeyStore / Secure Enclave).
pub const DEFAULT_DEVICE_KEY_ALIAS: &str = "dev.sorane.docs.card-evidence.device-key.v1";

/// Default alias for the hardware-protected AES-256-GCM at-rest wrapping key.
pub const DEFAULT_STORAGE_KEY_ALIAS: &str = "dev.sorane.docs.card-evidence.storage-key.v1";

/// Hardware-backed EC P-256 [`DeviceKeySigner`] backed by AndroidKeyStore (StrongBox/TEE) on
/// Android and Secure Enclave / Keychain on iOS and macOS. Private key bytes never enter Rust memory.
#[cfg(any(target_os = "android", target_os = "ios", target_os = "macos"))]
#[derive(Clone, Debug)]
pub struct HardwareDeviceKey {
    alias: String,
}

#[cfg(any(target_os = "android", target_os = "ios", target_os = "macos"))]
impl HardwareDeviceKey {
    pub fn default_device_key() -> Self {
        Self {
            alias: DEFAULT_DEVICE_KEY_ALIAS.to_string(),
        }
    }

    pub fn with_alias(alias: impl Into<String>) -> Self {
        Self {
            alias: alias.into(),
        }
    }

    pub fn alias(&self) -> &str {
        &self.alias
    }
}

#[cfg(target_os = "android")]
impl DeviceKeySigner for HardwareDeviceKey {
    fn public_key(&self) -> Result<P256PublicKey, String> {
        let sec1 = gpui_android::hw_ec_public_key(&self.alias)?;
        P256PublicKey::from_uncompressed_sec1(&sec1)
    }

    fn sign_es256(&self, payload: &[u8]) -> Result<[u8; 64], String> {
        let der = gpui_android::hw_ec_sign(&self.alias, payload)?;
        der_ecdsa_p256_to_raw(&der)
    }
}

#[cfg(target_os = "ios")]
impl DeviceKeySigner for HardwareDeviceKey {
    fn public_key(&self) -> Result<P256PublicKey, String> {
        let sec1 = gpui_ios::hw_ec_public_key(&self.alias)?;
        P256PublicKey::from_uncompressed_sec1(&sec1)
    }

    fn sign_es256(&self, payload: &[u8]) -> Result<[u8; 64], String> {
        let der = gpui_ios::hw_ec_sign(&self.alias, payload)?;
        der_ecdsa_p256_to_raw(&der)
    }
}

#[cfg(target_os = "macos")]
mod mac_hw {
    use std::ffi::{CString, c_char};

    unsafe extern "C" {
        fn docs_mac_hw_ec_public_key(alias: *const c_char, out_buf: *mut u8, out_cap: u32) -> i32;
        fn docs_mac_hw_ec_sign(
            alias: *const c_char,
            data: *const u8,
            data_len: u32,
            out_buf: *mut u8,
            out_cap: u32,
        ) -> i32;
        fn docs_mac_hw_storage_key(alias: *const c_char, out_key_32: *mut u8) -> bool;
    }

    pub(super) fn ec_public_key(alias: &str) -> Result<Vec<u8>, String> {
        let c_alias = CString::new(alias).map_err(|_| "Invalid hardware key alias".to_string())?;
        let mut buf = vec![0u8; 65];
        let n = unsafe {
            docs_mac_hw_ec_public_key(c_alias.as_ptr(), buf.as_mut_ptr(), buf.len() as u32)
        };
        if n != 65 {
            return Err("macOS Secure Enclave / Keychain EC P-256 public key unavailable".into());
        }
        Ok(buf)
    }

    pub(super) fn ec_sign(alias: &str, payload: &[u8]) -> Result<Vec<u8>, String> {
        let c_alias = CString::new(alias).map_err(|_| "Invalid hardware key alias".to_string())?;
        let mut buf = vec![0u8; 128];
        let n = unsafe {
            docs_mac_hw_ec_sign(
                c_alias.as_ptr(),
                payload.as_ptr(),
                payload.len() as u32,
                buf.as_mut_ptr(),
                buf.len() as u32,
            )
        };
        if n <= 0 {
            return Err("macOS Secure Enclave / Keychain ECDSA signing failed".into());
        }
        buf.truncate(n as usize);
        Ok(buf)
    }

    pub(super) fn storage_key(alias: &str) -> Result<[u8; 32], String> {
        let c_alias = CString::new(alias).map_err(|_| "Invalid storage key alias".to_string())?;
        let mut key = [0u8; 32];
        let ok = unsafe { docs_mac_hw_storage_key(c_alias.as_ptr(), key.as_mut_ptr()) };
        if !ok {
            return Err("macOS Keychain storage key unavailable".into());
        }
        Ok(key)
    }
}

#[cfg(target_os = "macos")]
impl DeviceKeySigner for HardwareDeviceKey {
    fn public_key(&self) -> Result<P256PublicKey, String> {
        let sec1 = mac_hw::ec_public_key(&self.alias)?;
        P256PublicKey::from_uncompressed_sec1(&sec1)
    }

    fn sign_es256(&self, payload: &[u8]) -> Result<[u8; 64], String> {
        let der = mac_hw::ec_sign(&self.alias, payload)?;
        der_ecdsa_p256_to_raw(&der)
    }
}

/// Loads or creates the 32-byte `COSE_Encrypt0` at-rest storage key protected by OS hardware
/// keystore (AndroidKeyStore AES-GCM wrapper on Android, device-only Keychain on iOS/macOS).
#[cfg(target_os = "android")]
pub fn load_hardware_storage_key(alias: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    gpui_android::hw_storage_key(alias).map(Zeroizing::new)
}

/// Loads or creates the 32-byte `COSE_Encrypt0` at-rest storage key protected by OS hardware
/// keystore (AndroidKeyStore AES-GCM wrapper on Android, device-only Keychain on iOS/macOS).
#[cfg(target_os = "ios")]
pub fn load_hardware_storage_key(alias: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    gpui_ios::hw_storage_key(alias).map(Zeroizing::new)
}

/// Loads or creates the 32-byte `COSE_Encrypt0` at-rest storage key protected by OS hardware
/// keystore (AndroidKeyStore AES-GCM wrapper on Android, device-only Keychain on iOS/macOS).
#[cfg(target_os = "macos")]
pub fn load_hardware_storage_key(alias: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    mac_hw::storage_key(alias).map(Zeroizing::new)
}

fn make_aead_key(key: &[u8; 32]) -> Result<LessSafeKey, String> {
    UnboundKey::new(&AES_256_GCM, key)
        .map(LessSafeKey::new)
        .map_err(|_| "Could not initialize COSE A256GCM key".to_string())
}

fn random_iv() -> Result<[u8; 12], String> {
    let mut iv = [0u8; 12];
    getrandom::fill(&mut iv).map_err(|_| "OS random generator unavailable".to_string())?;
    Ok(iv)
}

/// Encrypts `plaintext` into a CBOR-tagged RFC 9052 `COSE_Encrypt0` (`A256GCM`) container.
pub fn seal_cose_encrypt0(
    plaintext: &[u8],
    key: &[u8; 32],
    kid: &[u8],
    external_aad: &[u8],
) -> Result<Vec<u8>, String> {
    if plaintext.len() + 128 > MAX_COSE_MDOC_BYTES {
        return Err("Encrypted mDOC payload exceeds maximum supported size".into());
    }
    let iv = random_iv()?;
    let protected = cose_encrypt0_protected_a256gcm();
    let aad = cose_encrypt0_aad(&protected, external_aad);
    let mut in_out = Zeroizing::new(plaintext.to_vec());
    make_aead_key(key)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(iv),
            Aad::from(aad.as_slice()),
            &mut *in_out,
        )
        .map_err(|_| "COSE_Encrypt0 encryption failed".to_string())?;
    Ok(encode_cose_encrypt0(kid, &iv, &in_out))
}

/// Decrypts and authenticates an RFC 9052 `COSE_Encrypt0` (`A256GCM`) container into a zeroizing buffer.
pub fn open_cose_encrypt0(
    cose_bytes: &[u8],
    key: &[u8; 32],
    external_aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>, String> {
    if cose_bytes.len() > MAX_COSE_MDOC_BYTES || !is_cose_encrypt0(cose_bytes) {
        return Err("Invalid or oversized COSE_Encrypt0 container".into());
    }
    let decoded = decode_cose_encrypt0(cose_bytes)?;
    let aad = cose_encrypt0_aad(&decoded.protected, external_aad);
    let mut buffer = Zeroizing::new(decoded.ciphertext);
    let plaintext = make_aead_key(key)?
        .open_in_place(
            Nonce::assume_unique_for_key(decoded.iv),
            Aad::from(aad.as_slice()),
            &mut buffer,
        )
        .map_err(|_| "COSE_Encrypt0 authentication or decryption failed".to_string())?;
    let len = plaintext.len();
    buffer.truncate(len);
    Ok(buffer)
}

/// Validates and encrypts an ISO/IEC 18013-5 `IssuerSigned` CBOR credential into `COSE_Encrypt0`.
pub fn seal_issuer_signed_mdoc(
    issuer_signed_cbor: &[u8],
    key: &[u8; 32],
    kid: &[u8],
) -> Result<Vec<u8>, String> {
    let parsed = parse_issuer_signed_mdoc(issuer_signed_cbor)?;
    if parsed.digests_total == 0 || parsed.digests_verified != parsed.digests_total {
        return Err("Refusing to store mDOC with unverified or missing MSO digests".into());
    }
    seal_cose_encrypt0(issuer_signed_cbor, key, kid, MDOC_STORE_EXTERNAL_AAD)
}

/// Decrypts a stored `COSE_Encrypt0` mDOC credential and verifies its MSO item digests.
pub fn open_issuer_signed_mdoc(
    cose_bytes: &[u8],
    key: &[u8; 32],
) -> Result<(Zeroizing<Vec<u8>>, ParsedIssuerSignedMdoc), String> {
    let plaintext = open_cose_encrypt0(cose_bytes, key, MDOC_STORE_EXTERNAL_AAD)?;
    let parsed = parse_issuer_signed_mdoc(&plaintext)?;
    if parsed.digests_total == 0 || parsed.digests_verified != parsed.digests_total {
        return Err("Stored mDOC failed MSO digest integrity verification".into());
    }
    Ok((plaintext, parsed))
}

/// Decrypts a stored `COSE_Encrypt0` mDOC in ephemeral memory and builds a selectively disclosed
/// ISO/IEC 18013-5 `DeviceResponse` signed by a hardware/external [`DeviceKeySigner`].
#[allow(clippy::too_many_arguments)]
pub fn present_sealed_mdoc(
    cose_bytes: &[u8],
    key: &[u8; 32],
    options: &MdocOptions,
    selected: &BTreeSet<String>,
    client_id: &str,
    nonce: &str,
    response_uri: &str,
    signer: &dyn DeviceKeySigner,
) -> Result<Vec<u8>, String> {
    let plaintext = open_cose_encrypt0(cose_bytes, key, MDOC_STORE_EXTERNAL_AAD)?;
    present_holder_bound_mdoc_with_signer(
        &plaintext,
        options,
        selected,
        client_id,
        nonce,
        response_uri,
        signer,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use ibis_doc_model::SlideId;
    use ibis_doc_model::sd_jwt::Es256KeyPair;
    use ibis_doc_model::sd_jwt_binding::{BindingSource, BoundClaim, ClaimValue, SheetClaimBindings};
    use ibis_doc_model::sd_jwt_import::parse_mdoc_bytes;
    use ibis_doc_model::sd_jwt_mdoc::{
        P256PublicKey, issue_holder_bound_mdoc_with_public_key, verify_mdoc_device_signature,
    };

    #[test]
    fn cose_encrypt0_roundtrip_and_tamper_detection() {
        let key = [0x5Au8; 32];
        let wrong_key = [0xA5u8; 32];
        let kid = b"hardware-wrap-key-1";
        let payload = b"sensitive-mdoc-cbor-bytes";

        let sealed = seal_cose_encrypt0(payload, &key, kid, MDOC_STORE_EXTERNAL_AAD).unwrap();
        assert!(is_cose_encrypt0(&sealed));
        assert!(!sealed.windows(payload.len()).any(|w| w == payload));

        let opened = open_cose_encrypt0(&sealed, &key, MDOC_STORE_EXTERNAL_AAD).unwrap();
        assert_eq!(opened.as_slice(), payload);

        // Wrong key, wrong external AAD, and flipped ciphertext byte must all fail.
        assert!(open_cose_encrypt0(&sealed, &wrong_key, MDOC_STORE_EXTERNAL_AAD).is_err());
        assert!(open_cose_encrypt0(&sealed, &key, b"other-protocol").is_err());

        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert!(open_cose_encrypt0(&tampered, &key, MDOC_STORE_EXTERNAL_AAD).is_err());
    }

    #[test]
    fn sealed_mdoc_end_to_end_with_isolated_device_key_signer() {
        let issuer = Es256KeyPair::demo_issuer_key();
        let device_key = Es256KeyPair::demo_holder_key();
        let device_pub = P256PublicKey::from_keypair(&device_key);
        let storage_key = [0x3Cu8; 32];

        let bindings = SheetClaimBindings {
            slide: SlideId(0),
            claims: vec![
                BoundClaim {
                    path: vec!["name".into()],
                    path_str: "name".into(),
                    selective: true,
                    value: ClaimValue::String("試験 花子".into()),
                    disclose: true,
                    source: BindingSource::Cell { row: 0, column: 0 },
                },
                BoundClaim {
                    path: vec!["address".into()],
                    path_str: "address".into(),
                    selective: true,
                    value: ClaimValue::String("東京都千代田区1-1".into()),
                    disclose: false,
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
        let salts = [[0x01u8; 16], [0x02u8; 16], [0x03u8; 16]];
        let issuer_signed = issue_holder_bound_mdoc_with_public_key(
            &bindings,
            &opts,
            &issuer,
            &device_pub,
            &[vec![0x30, 0x03, 0x01, 0x01, 0x00]],
            ["2026-12-02T00:00:00Z", "2027-12-02T00:00:00Z"],
            &salts,
        )
        .unwrap();

        let sealed = seal_issuer_signed_mdoc(&issuer_signed, &storage_key, b"se-key-1").unwrap();
        let (_, inspected) = open_issuer_signed_mdoc(&sealed, &storage_key).unwrap();
        assert_eq!(inspected.doc_type, opts.doc_type);
        assert_eq!(inspected.device_key, Some(device_pub));
        assert_eq!(inspected.claims.len(), 3);

        // Present only "name" (selective disclosure hides address & my_number).
        let selected = BTreeSet::from(["name".to_string()]);
        let client_id = "x509_san_dns:verifier.example";
        let nonce = "n-cose-store-001";
        let response_uri = "https://verifier.example/response";

        let device_response = present_sealed_mdoc(
            &sealed,
            &storage_key,
            &opts,
            &selected,
            client_id,
            nonce,
            response_uri,
            &device_key,
        )
        .unwrap();

        let parsed = parse_mdoc_bytes(&device_response, None).unwrap();
        assert_eq!(parsed.signature_valid, Some(true));
        assert_eq!(parsed.digests_total, 1);
        assert_eq!(parsed.digests_verified, 1);
        assert_eq!(parsed.claims.len(), 1);
        assert_eq!(parsed.claims[0].path, "name");

        let verified_pub =
            verify_mdoc_device_signature(&device_response, client_id, nonce, response_uri).unwrap();
        assert_eq!(verified_pub, device_pub);
    }
}
