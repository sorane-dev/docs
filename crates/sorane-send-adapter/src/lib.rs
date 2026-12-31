// SPDX-License-Identifier: AGPL-3.0-only
//! Adapter bridging `soraneDocs` (`ibis-formats::key_handoff`) with `sorane-dev/send`
//! (`send-client`, `send-crypto`, `send-types`) for PQC/agility-enabled eDelivery.

#![forbid(unsafe_code)]

use base64ct::{Base64UrlUnpadded, Encoding};
use ibis_formats::key_handoff::{
    KeyHandoffEnvelope, SORANESEND_KEY_HANDOFF_CONTENT_TYPE, to_soranesend_submission,
};
use send_crypto::agility::AgilityPolicy;
use send_crypto::cose::{
    CoseSigner, EncryptionPrivateKey, OpenEnvelopeOptions, SealEnvelopeOptions,
    open_delivery_envelope_with_manifest, seal_delivery_envelope_with_options,
};
use send_types::{DeliveryBody, DeliveryPayload, DidJwk, EndpointManifest, EnvelopeId};

pub use send_client;
pub use send_crypto;
pub use send_types;

/// Seals a `soraneDocs` [`KeyHandoffEnvelope`] into a `soraneSend` COSE Sign-then-Encrypt
/// envelope under the active [`AgilityPolicy`].
pub fn seal_key_handoff_for_send<S: CoseSigner + ?Sized>(
    envelope: &KeyHandoffEnvelope,
    thread_id: Option<&str>,
    sender_signing_key: &S,
    recipient_manifest: &EndpointManifest,
    policy: &AgilityPolicy,
    now_sec: u64,
) -> Result<(EnvelopeId, Vec<u8>), String> {
    let submission = to_soranesend_submission(envelope, thread_id)?;
    let bytes = serde_json::to_vec(&submission)
        .map_err(|e| format!("failed to serialize soraneSend submission: {e}"))?;
    let payload = DeliveryPayload {
        kind: SORANESEND_KEY_HANDOFF_CONTENT_TYPE.to_string(),
        filename: Some(format!("{}.handoff.json", envelope.handoff_id)),
        body: DeliveryBody::Inline {
            bytes_b64: Base64UrlUnpadded::encode_string(&bytes),
        },
        call_id: thread_id.map(str::to_string),
        expires_at: None,
        act: None,
    };
    let opts = SealEnvelopeOptions {
        doc_sha256: Some(&envelope.document.sha256),
        call_id: thread_id,
        now_sec,
        agility_policy: Some(policy),
    };
    seal_delivery_envelope_with_options(
        sender_signing_key,
        recipient_manifest,
        &envelope.handoff_id,
        SORANESEND_KEY_HANDOFF_CONTENT_TYPE,
        &payload,
        &opts,
    )
    .map_err(|e| format!("failed to seal soraneSend envelope: {e}"))
}

/// Opens and verifies a `soraneSend` COSE envelope under `policy` and parses the inner
/// `sorane.send.docs_submission.v1` JSON payload.
pub fn open_key_handoff_from_send(
    cose_bytes: &[u8],
    recipient_keys: &[&EncryptionPrivateKey],
    expected_recipient_did: &DidJwk,
    sender_manifest: &EndpointManifest,
    doc_sha256: Option<&str>,
    call_id: Option<&str>,
    policy: &AgilityPolicy,
    now_sec: u64,
) -> Result<serde_json::Value, String> {
    let opts = OpenEnvelopeOptions {
        sender_manifest: Some(sender_manifest),
        recipient_aliases: &[],
        recipient_submission_policy: None,
        required_action: None,
        doc_sha256,
        call_id,
        now_sec,
        now_ms: Some(now_sec.saturating_mul(1000)),
        agility_policy: Some(policy),
    };
    let opened = open_delivery_envelope_with_manifest(
        cose_bytes,
        recipient_keys,
        expected_recipient_did,
        &opts,
    )
    .map_err(|e| format!("failed to open soraneSend envelope: {e}"))?;
    if opened.envelope.payload.kind != SORANESEND_KEY_HANDOFF_CONTENT_TYPE {
        return Err(format!("unexpected payload kind: {}", opened.envelope.payload.kind));
    }
    let DeliveryBody::Inline { bytes_b64 } = opened.envelope.payload.body else {
        return Err("expected inline delivery body for key handoff".to_string());
    };
    let bytes = Base64UrlUnpadded::decode_vec(&bytes_b64)
        .map_err(|e| format!("invalid base64url handoff body: {e}"))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| format!("invalid key handoff JSON payload: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_formats::key_handoff::{
        DeliveryMode, KeyHandoffRecipient, KeyHandoffRequest, build_key_handoff_envelope,
    };
    use send_crypto::cose::{CoseSigner, SigningKeyPair, sign_manifest};
    use send_types::{
        CryptoCapabilities, EndpointManifest, ManifestEncryptionKey, ManifestSigningKey,
        RelayEndpoint,
    };

    fn signed_manifest(
        signer: &SigningKeyPair,
        enc_key: &EncryptionPrivateKey,
        now_sec: u64,
    ) -> EndpointManifest {
        let auth_pub = signer.public_jwk().clone();
        let manifest = EndpointManifest {
            schema: "sorane.delivery.manifest.v2".to_string(),
            subject_did: signer.did().clone(),
            seq: 1,
            updated_at: now_sec,
            expires_at: now_sec + 86_400,
            encryption_keys: vec![ManifestEncryptionKey {
                id: enc_key.id().to_string(),
                alg: enc_key.alg_name().to_string(),
                role: None,
                holder_label: None,
                status: None,
                decrypt_only_until: None,
                public_key_jwk: enc_key.public_jwk().clone(),
            }],
            signing_keys: vec![ManifestSigningKey {
                id: format!("{}#root", signer.did()),
                alg: "ML-DSA-87".to_string(),
                actor_type: None,
                actor_did: None,
                agent_label: None,
                scopes: None,
                expires_at: Some(now_sec + 86_400),
                public_key_jwk: auth_pub,
            }],
            successor: None,
            submission_policy: None,
            crypto_capabilities: Some(CryptoCapabilities {
                aead: Some(vec!["AES-256-GCM".to_string()]),
                hash: Some(vec!["sha-512".to_string()]),
                kdf: Some(vec!["hkdf-sha512".to_string()]),
            }),
            relays: vec![RelayEndpoint {
                priority: 1,
                url: "https://send.sorane.dev/api/delivery/v1".to_string(),
                provider: "soranesend".to_string(),
            }],
            proof: None,
        };
        sign_manifest(manifest, signer).expect("sign manifest")
    }

    #[test]
    fn seals_and_opens_key_handoff_under_cnsa2_pqc_policy() {
        let now_sec = 1_765_000_000;
        let sender_sig = SigningKeyPair::generate_ml_dsa_87().expect("sender ML-DSA-87");
        let sender_enc = EncryptionPrivateKey::generate_ml_kem_1024("sender-kem");
        let sender_manifest = signed_manifest(&sender_sig, &sender_enc, now_sec);

        let recipient_sig = SigningKeyPair::generate_ml_dsa_87().expect("recipient ML-DSA-87");
        let recipient_enc = EncryptionPrivateKey::generate_ml_kem_1024("recipient-kem");
        let recipient_manifest = signed_manifest(&recipient_sig, &recipient_enc, now_sec);

        let req = KeyHandoffRequest {
            filename: "application.pdf",
            format: Some("pdf"),
            document_bytes: b"%PDF-1.7 synthetic",
            distribution_id: Some("dist-pqc-1"),
            encryption: Some("AES-256-R6"),
            sensitivity_label: None,
            delivery_mode: DeliveryMode::OutOfBandPassword,
            sender_did: Some(sender_sig.did().as_str()),
            recipient: KeyHandoffRecipient {
                display_name: "City Office".to_string(),
                did: Some(recipient_sig.did().as_str().to_string()),
                alias: None,
                corporate_number: None,
            },
            password: Some("S0rane-PQC-Test-Password-99"),
            expires_in_seconds: Some(3600),
            require_receipt_vc: true,
            note: Some("CNSA 2.0 PQC handoff"),
        };
        let mut seed = 1u8;
        let mut rng = |buf: &mut [u8]| {
            for b in buf.iter_mut() {
                seed = seed.wrapping_mul(73).wrapping_add(19);
                *b = seed;
            }
        };
        let env = build_key_handoff_envelope(&req, now_sec, &mut rng).expect("build key handoff");
        let policy = AgilityPolicy::cnsa2_strict();

        let (_env_id, cose_bytes) = seal_key_handoff_for_send(
            &env,
            Some("thread-pqc-1"),
            &sender_sig,
            &recipient_manifest,
            &policy,
            now_sec,
        )
        .expect("seal under CNSA 2.0 strict policy");

        let opened = open_key_handoff_from_send(
            &cose_bytes,
            &[&recipient_enc],
            recipient_sig.did(),
            &sender_manifest,
            Some(&env.document.sha256),
            Some("thread-pqc-1"),
            &policy,
            now_sec,
        )
        .expect("open under CNSA 2.0 strict policy");

        assert_eq!(opened["schema"], "sorane.send.docs_submission.v1");
        assert_eq!(opened["payload"]["handoff_id"], env.handoff_id);
        assert_eq!(opened["recipient_did"], recipient_sig.did().as_str());
    }
}
