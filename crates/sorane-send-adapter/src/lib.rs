// SPDX-License-Identifier: AGPL-3.0-only
//! Adapter bridging `soraneDocs` (`ibis-formats::key_handoff`) with `sorane-dev/send`
//! (`send-client`, `send-crypto`, `send-types`) for PQC/agility-enabled eDelivery.

#![forbid(unsafe_code)]

use base64ct::{Base64UrlUnpadded, Encoding};
use ibis_formats::compliance::{
    COMPLIANCE_RECEIPT_SCHEMA, ComplianceProofStage, ComplianceReceiptRecord,
    ComplianceSubmissionBinding, SORANESEND_COMPLIANCE_CONTENT_TYPE,
};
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

struct InlineSendSealParams<'a> {
    content_type: &'a str,
    envelope_id: &'a str,
    filename: String,
    doc_sha256: &'a str,
    thread_id: Option<&'a str>,
    now_sec: u64,
    error_context: &'a str,
}

fn seal_inline_json_for_send<S: CoseSigner + ?Sized>(
    json_bytes: &[u8],
    params: InlineSendSealParams<'_>,
    sender_signing_key: &S,
    recipient_manifest: &EndpointManifest,
    policy: &AgilityPolicy,
) -> Result<(EnvelopeId, Vec<u8>), String> {
    let payload = DeliveryPayload {
        kind: params.content_type.to_string(),
        filename: Some(params.filename),
        body: DeliveryBody::Inline {
            bytes_b64: Base64UrlUnpadded::encode_string(json_bytes),
        },
        call_id: params.thread_id.map(str::to_string),
        expires_at: None,
        act: None,
    };
    let opts = SealEnvelopeOptions {
        doc_sha256: Some(params.doc_sha256),
        call_id: params.thread_id,
        now_sec: params.now_sec,
        agility_policy: Some(policy),
    };
    seal_delivery_envelope_with_options(
        sender_signing_key,
        recipient_manifest,
        params.envelope_id,
        params.content_type,
        &payload,
        &opts,
    )
    .map_err(|e| format!("failed to seal {}: {e}", params.error_context))
}

struct InlineSendOpenParams<'a> {
    expected_content_type: &'a str,
    envelope_label: &'a str,
    body_label: &'a str,
    doc_sha256: Option<&'a str>,
    call_id: Option<&'a str>,
    now_sec: u64,
}

fn open_inline_json_from_send<T>(
    cose_bytes: &[u8],
    recipient_keys: &[&EncryptionPrivateKey],
    expected_recipient_did: &DidJwk,
    sender_manifest: &EndpointManifest,
    policy: &AgilityPolicy,
    params: InlineSendOpenParams<'_>,
    parse_json: impl FnOnce(&[u8]) -> Result<T, serde_json::Error>,
) -> Result<(EnvelopeId, T), String> {
    let opts = OpenEnvelopeOptions {
        sender_manifest: Some(sender_manifest),
        recipient_aliases: &[],
        recipient_submission_policy: None,
        required_action: None,
        doc_sha256: params.doc_sha256,
        call_id: params.call_id,
        now_sec: params.now_sec,
        now_ms: Some(params.now_sec.saturating_mul(1000)),
        agility_policy: Some(policy),
    };
    let opened = open_delivery_envelope_with_manifest(
        cose_bytes,
        recipient_keys,
        expected_recipient_did,
        &opts,
    )
    .map_err(|e| format!("failed to open {}: {e}", params.envelope_label))?;
    if opened.envelope.payload.kind != params.expected_content_type {
        return Err(format!(
            "unexpected payload kind: {}",
            opened.envelope.payload.kind
        ));
    }
    let DeliveryBody::Inline { bytes_b64 } = opened.envelope.payload.body else {
        return Err(format!(
            "expected inline delivery body for {}",
            params.body_label
        ));
    };
    let bytes = Base64UrlUnpadded::decode_vec(&bytes_b64)
        .map_err(|e| format!("invalid base64url {} body: {e}", params.body_label))?;
    let parsed = parse_json(&bytes)
        .map_err(|e| format!("invalid {} JSON payload: {e}", params.body_label))?;
    Ok((opened.envelope.envelope_id, parsed))
}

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
    seal_inline_json_for_send(
        &bytes,
        InlineSendSealParams {
            content_type: SORANESEND_KEY_HANDOFF_CONTENT_TYPE,
            envelope_id: &envelope.handoff_id,
            filename: format!("{}.handoff.json", envelope.handoff_id),
            doc_sha256: &envelope.document.sha256,
            thread_id,
            now_sec,
            error_context: "soraneSend envelope",
        },
        sender_signing_key,
        recipient_manifest,
        policy,
    )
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
    let (_envelope_id, value) = open_inline_json_from_send(
        cose_bytes,
        recipient_keys,
        expected_recipient_did,
        sender_manifest,
        policy,
        InlineSendOpenParams {
            expected_content_type: SORANESEND_KEY_HANDOFF_CONTENT_TYPE,
            envelope_label: "soraneSend envelope",
            body_label: "key handoff",
            doc_sha256,
            call_id,
            now_sec,
        },
        |bytes| serde_json::from_slice(bytes),
    )?;
    Ok(value)
}

/// Seals a [`ComplianceSubmissionBinding`] (pinning evidence bundle manifest SHA-256,
/// ruleset version/profile, schema hash, validation outcome, and proof stage) into a
/// `soraneSend` COSE Sign-then-Encrypt envelope under `policy` (#645).
pub fn seal_compliance_submission_for_send<S: CoseSigner + ?Sized>(
    binding: &ComplianceSubmissionBinding,
    thread_id: Option<&str>,
    sender_signing_key: &S,
    recipient_manifest: &EndpointManifest,
    policy: &AgilityPolicy,
    now_sec: u64,
) -> Result<(EnvelopeId, Vec<u8>), String> {
    let bytes = serde_json::to_vec(binding)
        .map_err(|e| format!("failed to serialize compliance submission binding: {e}"))?;
    seal_inline_json_for_send(
        &bytes,
        InlineSendSealParams {
            content_type: SORANESEND_COMPLIANCE_CONTENT_TYPE,
            envelope_id: &binding.submission_id,
            filename: format!("{}.compliance-binding.json", binding.submission_id),
            doc_sha256: &binding.bundle_manifest_sha256,
            thread_id,
            now_sec,
            error_context: "compliance soraneSend envelope",
        },
        sender_signing_key,
        recipient_manifest,
        policy,
    )
}

/// Opens and verifies a compliance `soraneSend` COSE envelope under `policy`,
/// ensuring `bundle_manifest_sha256` matches the COSE header `doc_sha256` binding (#645).
pub fn open_compliance_submission_from_send(
    cose_bytes: &[u8],
    recipient_keys: &[&EncryptionPrivateKey],
    expected_recipient_did: &DidJwk,
    sender_manifest: &EndpointManifest,
    expected_manifest_sha256: Option<&str>,
    call_id: Option<&str>,
    policy: &AgilityPolicy,
    now_sec: u64,
) -> Result<(EnvelopeId, ComplianceSubmissionBinding), String> {
    let (envelope_id, binding): (EnvelopeId, ComplianceSubmissionBinding) =
        open_inline_json_from_send(
            cose_bytes,
            recipient_keys,
            expected_recipient_did,
            sender_manifest,
            policy,
            InlineSendOpenParams {
                expected_content_type: SORANESEND_COMPLIANCE_CONTENT_TYPE,
                envelope_label: "compliance soraneSend envelope",
                body_label: "compliance submission",
                doc_sha256: expected_manifest_sha256,
                call_id,
                now_sec,
            },
            |bytes| serde_json::from_slice(bytes),
        )?;
    if let Some(expected) = expected_manifest_sha256 {
        if binding.bundle_manifest_sha256 != expected {
            return Err(format!(
                "compliance binding manifest hash ({}) does not match expected ({expected})",
                binding.bundle_manifest_sha256
            ));
        }
    }
    Ok((envelope_id, binding))
}

/// Construct a stage-explicit [`ComplianceReceiptRecord`] preserving the pinned
/// ruleset version, schema hash, validation outcome, and attested [`ComplianceProofStage`]
/// without conflating transport receipt, validation, and formal submission (#645).
pub fn issue_compliance_receipt(
    envelope_id: &EnvelopeId,
    binding: &ComplianceSubmissionBinding,
    attested_stage: ComplianceProofStage,
    recorded_at: &str,
    issuer_did: &DidJwk,
) -> ComplianceReceiptRecord {
    ComplianceReceiptRecord {
        schema: COMPLIANCE_RECEIPT_SCHEMA.to_string(),
        envelope_id: envelope_id.to_string(),
        submission_id: binding.submission_id.clone(),
        bundle_manifest_sha256: binding.bundle_manifest_sha256.clone(),
        ruleset_baseline: binding.ruleset_baseline.clone(),
        ruleset_version: binding.ruleset_version.clone(),
        ruleset_profile: binding.ruleset_profile.clone(),
        ruleset_sha256: binding.ruleset_sha256.clone(),
        schema_url: binding.schema_url.clone(),
        schema_sha256: binding.schema_sha256.clone(),
        validation_executed_at: binding.validation_executed_at.clone(),
        validation_passed_schema: binding.validation_passed_schema,
        validation_passed_rules: binding.validation_passed_rules,
        proof_stage: attested_stage,
        recorded_at: recorded_at.to_string(),
        issuer_did: issuer_did.as_str().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_formats::compliance::{
        EvidenceBundleInputs, EvidenceItem, EvidenceMode, FEDRAMP_CR26_SDR_SCHEMA_URL,
        ImplementationStatus, OverviewDocument, build_evidence_bundle_manifest,
        build_submission_binding, export_fedramp_sdr_json, fedramp_cr26_sdr_schema,
        generate_sdr_skeleton, import_cr26_profile, render_sdr_markdown, sha256_hex,
        synthetic_cr26_20x_class_a_fixture, validate_sdr_two_layer,
    };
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

    #[test]
    fn seals_opens_and_issues_stage_separated_cr26_compliance_receipt_under_cnsa2() {
        let now_sec = 1_765_000_000;
        let sender_sig = SigningKeyPair::generate_ml_dsa_87().expect("sender ML-DSA-87");
        let sender_enc = EncryptionPrivateKey::generate_ml_kem_1024("sender-kem");
        let sender_manifest = signed_manifest(&sender_sig, &sender_enc, now_sec);

        let assessor_sig = SigningKeyPair::generate_ml_dsa_87().expect("assessor ML-DSA-87");
        let assessor_enc = EncryptionPrivateKey::generate_ml_kem_1024("assessor-kem");
        let assessor_manifest = signed_manifest(&assessor_sig, &assessor_enc, now_sec);

        let fixture = synthetic_cr26_20x_class_a_fixture();
        let ruleset = import_cr26_profile(
            &fixture.manifest,
            &fixture.profile_bytes,
            &fixture.ruleset_schema_bytes,
            "2026-12-31T00:00:00Z",
        )
        .expect("import synthetic CR26.v33");

        let mut sdr = generate_sdr_skeleton(
            &ruleset,
            "1.0.0",
            "2026-12-31T01:00:00Z",
            "synthetic-secops@example.invalid",
            FEDRAMP_CR26_SDR_SCHEMA_URL,
        );
        for d in &mut sdr.decisions {
            d.implementation_status = ImplementationStatus::Implemented;
            d.implementation_notes = "Verified in synthetic CI pipeline.".to_string();
            d.evidence_uris
                .push(format!("https://example.invalid/evidence/{}.json", d.rule_id));
        }

        let overview = OverviewDocument {
            system_name: "Synthetic Sorane Demo".to_string(),
            system_id: "SYN-20X-0001".to_string(),
            summary: "Synthetic FedRAMP CR26.v33 submission binding test.".to_string(),
            contact_uri: "https://example.invalid/security".to_string(),
        };
        let md = render_sdr_markdown(&sdr, &overview, "2026-12-31T02:00:00Z").expect("markdown");
        let sdr_schema = fedramp_cr26_sdr_schema();
        let sdr_schema_bytes = serde_json::to_vec_pretty(&sdr_schema).expect("schema bytes");
        let sdr_json = export_fedramp_sdr_json(&sdr).expect("sdr json");
        let sdr_bytes = serde_json::to_vec_pretty(&sdr_json).expect("sdr bytes");
        let overview_bytes = serde_json::to_vec_pretty(&overview).expect("overview bytes");
        let validation = validate_sdr_two_layer(
            &sdr,
            &sdr_json,
            &sdr_schema,
            &ruleset,
            "2026-12-31T02:00:00Z",
        );
        assert!(validation.schema_valid && validation.rule_completeness_valid);

        let bundle_manifest = build_evidence_bundle_manifest(EvidenceBundleInputs {
            generated_at: "2026-12-31T02:01:00Z",
            ruleset: &ruleset,
            ruleset_json_bytes: &fixture.profile_bytes,
            ruleset_schema_bytes: &fixture.ruleset_schema_bytes,
            sdr: &sdr,
            sdr_json_bytes: &sdr_bytes,
            sdr_schema_url: FEDRAMP_CR26_SDR_SCHEMA_URL,
            sdr_schema_bytes: &sdr_schema_bytes,
            overview_json_bytes: &overview_bytes,
            human_readable_markdown: &md,
            evidence_mode: EvidenceMode::UriReference,
            evidence_items: vec![EvidenceItem {
                uri: "https://example.invalid/evidence/CR26-IAM-01.json".to_string(),
                fetched_at: "2026-12-31T01:55:00Z".to_string(),
                sha256: Some(sha256_hex(b"synthetic-evidence")),
                content_type: "application/json".to_string(),
                embedded_base64: None,
            }],
            validation: &validation,
            web_audit: None,
            tool_name: "soraneDocs",
            tool_version: env!("CARGO_PKG_VERSION"),
        })
        .expect("build manifest");

        let binding = build_submission_binding(
            "sub-cr26-cnsa2-001",
            &bundle_manifest,
            ComplianceProofStage::Validated,
            "2026-12-31T02:02:00Z",
        )
        .expect("build binding");

        let policy = AgilityPolicy::cnsa2_strict();
        let (sealed_env_id, cose_bytes) = seal_compliance_submission_for_send(
            &binding,
            Some("thread-cr26-1"),
            &sender_sig,
            &assessor_manifest,
            &policy,
            now_sec,
        )
        .expect("seal compliance binding under CNSA 2.0");

        let (opened_env_id, opened_binding) = open_compliance_submission_from_send(
            &cose_bytes,
            &[&assessor_enc],
            assessor_sig.did(),
            &sender_manifest,
            Some(&binding.bundle_manifest_sha256),
            Some("thread-cr26-1"),
            &policy,
            now_sec,
        )
        .expect("open compliance binding under CNSA 2.0");

        assert_eq!(opened_env_id, sealed_env_id);
        assert_eq!(opened_binding, binding);

        // Receipt explicitly attests transport Receipt without conflating with formal Submission.
        let receipt = issue_compliance_receipt(
            &opened_env_id,
            &opened_binding,
            ComplianceProofStage::Received,
            "2026-12-31T02:03:00Z",
            assessor_sig.did(),
        );
        assert_eq!(receipt.proof_stage, ComplianceProofStage::Received);
        assert_eq!(receipt.ruleset_version, "CR26.v33");
        assert_eq!(receipt.ruleset_profile, "20x Class A");
        assert_eq!(receipt.bundle_manifest_sha256, binding.bundle_manifest_sha256);
        assert!(receipt.validation_passed_schema);
        assert!(receipt.validation_passed_rules);
    }
}
