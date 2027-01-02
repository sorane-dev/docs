// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Shared synthetic RSA signing helper for `sorane-compliance` integration tests.

use rsa::Pkcs1v15Sign;
use rsa::pkcs8::DecodePrivateKey;
use sha2::{Digest, Sha256};
use sorane_compliance::sorane_trust;
use sorane_trust::cms_sign::{CmsSigner, DigestAlgorithm, SignatureAlgorithm};

pub const TEST_KEY_DER: &[u8] =
    include_bytes!("../../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-key.der");
pub const TEST_CERT_DER: &[u8] =
    include_bytes!("../../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-cert.der");

// 2026-12-31T12:00:00Z (inside synthetic cert validity 2026-12-04..2036-12-01)
pub const SIGN_TIME_UNIX: u64 = 1_798_718_400;

pub struct TestRsaSigner {
    key: rsa::RsaPrivateKey,
    cert_der: Vec<u8>,
}

impl TestRsaSigner {
    pub fn new() -> Self {
        Self {
            key: rsa::RsaPrivateKey::from_pkcs8_der(TEST_KEY_DER).expect("valid synthetic key"),
            cert_der: TEST_CERT_DER.to_vec(),
        }
    }

    pub fn sign_rs256(&self, data: &[u8]) -> Result<Vec<u8>, sorane_trust::TrustError> {
        let digest = Sha256::digest(data);
        self.key
            .sign(Pkcs1v15Sign::new::<Sha256>(), &digest)
            .map_err(|e| sorane_trust::TrustError::CertificateValidation(e.to_string()))
    }
}

impl CmsSigner for TestRsaSigner {
    fn certificate_der(&self) -> &[u8] {
        &self.cert_der
    }

    fn digest_algorithm(&self) -> DigestAlgorithm {
        DigestAlgorithm::Sha256
    }

    fn signature_algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::RsaPkcs1v15Sha256
    }

    fn sign_signed_attrs(
        &self,
        signed_attrs_der: &[u8],
    ) -> Result<Vec<u8>, sorane_trust::TrustError> {
        self.sign_rs256(signed_attrs_der)
    }
}
