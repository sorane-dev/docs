// SPDX-License-Identifier: AGPL-3.0-only
//! Adapter bridging `soraneDocs` (`ibis-formats::key_handoff`) with `sorane-dev/send`
//! (`send-client`, `send-crypto`, `send-types`) for PQC/agility-enabled eDelivery.

#![forbid(unsafe_code)]

use base64ct::{Base64UrlUnpadded, Encoding};
use ibis_formats::key_handoff::{
    KeyHandoffEnvelope, SORANESEND_KEY_HANDOFF_CONTENT_TYPE, to_soranesend_submission,
};
use sorane_compliance::{
    COMPLIANCE_RECEIPT_SCHEMA, ComplianceReceiptRecord, ComplianceSubmissionBinding,
    ReceiptVerificationResult, SubmissionStage, VerifiedSchemaRef,
    verify_receipt_against_submission,
};
use send_crypto::agility::AgilityPolicy;
use send_crypto::cose::{
    CoseSigner, EncryptionPrivateKey, OpenEnvelopeOptions, SealEnvelopeOptions,
    open_delivery_envelope_with_manifest, seal_delivery_envelope_with_options,
};
use send_crypto::receipt::{
    issue_compliance_receipt_credential, verify_compliance_receipt_credential,
};
use send_types::{
    ComplianceAttestationStage, ComplianceReceiptSubject, ComplianceRulesetBinding,
    ComplianceSchemaBinding, DeliveryBody, DeliveryPayload, DeliveryReceiptCredential, DidJwk,
    EndpointManifest, EnvelopeId,
};

pub use send_client;
pub use send_crypto;
pub use send_types;

/// Media type carried in `soraneSend` envelopes for compliance submission bindings.
pub const SORANESEND_COMPLIANCE_SUBMISSION_CONTENT_TYPE: &str =
    "application/vnd.sorane.compliance.submission+json;version=1";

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
#[allow(clippy::too_many_arguments)]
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
            content_type: SORANESEND_COMPLIANCE_SUBMISSION_CONTENT_TYPE,
            envelope_id: &binding.submission_id,
            filename: format!("{}.compliance-binding.json", binding.submission_id),
            doc_sha256: &binding.evidence_bundle_manifest_sha256,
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
/// ensuring `evidence_bundle_manifest_sha256` matches the COSE header `doc_sha256` binding (#645).
#[allow(clippy::too_many_arguments)]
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
                expected_content_type: SORANESEND_COMPLIANCE_SUBMISSION_CONTENT_TYPE,
                envelope_label: "compliance soraneSend envelope",
                body_label: "compliance submission",
                doc_sha256: expected_manifest_sha256,
                call_id,
                now_sec,
            },
            |bytes| serde_json::from_slice(bytes),
        )?;
    if let Some(expected) = expected_manifest_sha256
        && !sorane_compliance::sha256_eq(&binding.evidence_bundle_manifest_sha256, expected)
    {
        return Err(format!(
            "compliance binding manifest hash ({}) does not match expected ({expected})",
            binding.evidence_bundle_manifest_sha256
        ));
    }
    Ok((envelope_id, binding))
}

/// Construct a stage-explicit [`ComplianceReceiptRecord`] preserving the pinned
/// ruleset version, schema hashes, validation outcome, and attested [`SubmissionStage`]
/// without conflating transport receipt, validation, and formal submission (#645).
pub fn issue_compliance_receipt(
    envelope_id: &EnvelopeId,
    binding: &ComplianceSubmissionBinding,
    attested_stage: SubmissionStage,
    verified_schemas: Vec<VerifiedSchemaRef>,
    recorded_at: &str,
    issuer_did: &DidJwk,
) -> ComplianceReceiptRecord {
    ComplianceReceiptRecord {
        schema: COMPLIANCE_RECEIPT_SCHEMA.to_string(),
        receipt_id: envelope_id.to_string(),
        submission_id: binding.submission_id.clone(),
        evidence_bundle_manifest_sha256: binding.evidence_bundle_manifest_sha256.clone(),
        ruleset_baseline: binding.ruleset.baseline.clone(),
        ruleset_release: binding.ruleset.release.clone(),
        ruleset_version: binding.ruleset.version.clone(),
        ruleset_profile: binding.ruleset.profile.clone(),
        ruleset_profile_sha256: binding.ruleset.profile_sha256.clone(),
        verified_schemas,
        validation_passed: binding
            .validation_summary
            .as_ref()
            .is_some_and(|v| v.schema_valid && v.policy_valid && v.web_compat_valid.unwrap_or(true)),
        validation_report_sha256: binding
            .validation_summary
            .as_ref()
            .map(|v| v.validation_report_sha256.clone()),
        attested_stage,
        issued_at: recorded_at.to_string(),
        issuer_did: issuer_did.as_str().to_string(),
    }
}

fn to_send_stage(stage: SubmissionStage) -> ComplianceAttestationStage {
    match stage {
        SubmissionStage::Received => ComplianceAttestationStage::Received,
        SubmissionStage::Verified => ComplianceAttestationStage::Verified,
        SubmissionStage::FormallySubmitted => ComplianceAttestationStage::FormallySubmitted,
    }
}

fn from_send_stage(stage: ComplianceAttestationStage) -> SubmissionStage {
    match stage {
        ComplianceAttestationStage::Received => SubmissionStage::Received,
        ComplianceAttestationStage::Verified => SubmissionStage::Verified,
        ComplianceAttestationStage::FormallySubmitted => SubmissionStage::FormallySubmitted,
    }
}

/// Maps a [`ComplianceSubmissionBinding`] and attested stage onto a `sorane-dev/send`
/// [`ComplianceReceiptSubject`], strictly separating transport receipt from validation.
///
/// For [`SubmissionStage::Received`], `validation_passed` is forced to `false` and
/// `validation_report_sha256` to `None` so transport receipt never attests validation pass.
#[allow(clippy::too_many_arguments)]
pub fn to_compliance_receipt_subject(
    envelope_id: &EnvelopeId,
    binding: &ComplianceSubmissionBinding,
    attested_stage: SubmissionStage,
    verified_schemas: &[VerifiedSchemaRef],
    sender_did: Option<&DidJwk>,
    recipient_did: Option<&DidJwk>,
    verified_at: Option<u64>,
) -> ComplianceReceiptSubject {
    let (validation_passed, validation_report_sha256) = match attested_stage {
        SubmissionStage::Received => (false, None),
        SubmissionStage::Verified | SubmissionStage::FormallySubmitted => {
            let passed = binding.validation_summary.as_ref().is_some_and(|s| {
                s.schema_valid && s.policy_valid && s.web_compat_valid.unwrap_or(true)
            });
            let report_sha = binding
                .validation_summary
                .as_ref()
                .map(|s| s.validation_report_sha256.clone());
            (passed, report_sha)
        }
    };

    ComplianceReceiptSubject {
        id: None,
        envelope_id: envelope_id.to_string(),
        submission_id: binding.submission_id.clone(),
        evidence_bundle_manifest_sha256: binding.evidence_bundle_manifest_sha256.clone(),
        ruleset: ComplianceRulesetBinding {
            regime: binding.ruleset.regime.clone(),
            baseline: binding.ruleset.baseline.clone(),
            release: binding.ruleset.release.clone(),
            version: binding.ruleset.version.clone(),
            profile: binding.ruleset.profile.clone(),
            profile_sha256: binding.ruleset.profile_sha256.clone(),
            schema_url: binding.ruleset.schema_url.clone(),
            schema_sha256: binding.ruleset.schema_sha256.clone(),
        },
        verified_schemas: verified_schemas
            .iter()
            .map(|s| ComplianceSchemaBinding {
                role: s.role.clone(),
                url: s.url.clone(),
                sha256: s.sha256.clone(),
            })
            .collect(),
        validation_passed,
        validation_report_sha256,
        attested_stage: to_send_stage(attested_stage),
        recipient_did: recipient_did.map(|d| d.as_str().to_string()),
        sender_did: sender_did.map(|d| d.as_str().to_string()),
        verified_at,
    }
}

/// Issues a signed `ComplianceReceiptCredential` (W3C VC v2.0 + COSE_Sign1) binding
/// the receipt to the exact ruleset version, schemas, evidence bundle manifest SHA-256,
/// and attestation stage (`sorane-dev/send#239`).
#[allow(clippy::too_many_arguments)]
pub fn issue_signed_compliance_receipt_vc<S: CoseSigner + ?Sized>(
    envelope_id: &EnvelopeId,
    binding: &ComplianceSubmissionBinding,
    attested_stage: SubmissionStage,
    verified_schemas: &[VerifiedSchemaRef],
    issuer: &S,
    sender_did: Option<&DidJwk>,
    recipient_did: Option<&DidJwk>,
    created_iso: &str,
    verified_at: Option<u64>,
    evidence: Option<serde_json::Value>,
) -> Result<DeliveryReceiptCredential, String> {
    let subject = to_compliance_receipt_subject(
        envelope_id,
        binding,
        attested_stage,
        verified_schemas,
        sender_did,
        recipient_did,
        verified_at,
    );
    issue_compliance_receipt_credential(&subject, issuer, created_iso, evidence)
        .map_err(|e| format!("failed to issue ComplianceReceiptCredential: {e}"))
}

/// Verifies a signed `ComplianceReceiptCredential` (COSE_Sign1 signature, VC type,
/// agility policy, and subject invariants) and fail-closed checks its binding against
/// the originating [`ComplianceSubmissionBinding`].
pub fn verify_signed_compliance_receipt_vc(
    vc: &DeliveryReceiptCredential,
    binding: &ComplianceSubmissionBinding,
    expected_issuer_did: Option<&DidJwk>,
    policy: &AgilityPolicy,
    require_mint: bool,
) -> Result<(ComplianceReceiptSubject, ComplianceReceiptRecord, ReceiptVerificationResult), String>
{
    let subject = verify_compliance_receipt_credential(
        vc,
        expected_issuer_did,
        Some(policy),
        require_mint,
    )
    .map_err(|e| format!("failed to verify ComplianceReceiptCredential: {e}"))?;

    let mut extra_mismatches = Vec::new();
    if subject.ruleset.regime != binding.ruleset.regime {
        extra_mismatches.push(format!(
            "ruleset.regime mismatch: expected '{}', got '{}'",
            binding.ruleset.regime, subject.ruleset.regime
        ));
    }
    if subject.ruleset.schema_url != binding.ruleset.schema_url {
        extra_mismatches.push(format!(
            "ruleset.schema_url mismatch: expected '{}', got '{}'",
            binding.ruleset.schema_url, subject.ruleset.schema_url
        ));
    }
    if !subject
        .ruleset
        .schema_sha256
        .eq_ignore_ascii_case(&binding.ruleset.schema_sha256)
    {
        extra_mismatches.push(format!(
            "ruleset.schema_sha256 mismatch: expected '{}', got '{}'",
            binding.ruleset.schema_sha256, subject.ruleset.schema_sha256
        ));
    }
    if !extra_mismatches.is_empty() {
        return Err(format!(
            "compliance receipt VC binding mismatch: {}",
            extra_mismatches.join("; ")
        ));
    }

    let record = ComplianceReceiptRecord {
        schema: COMPLIANCE_RECEIPT_SCHEMA.to_string(),
        receipt_id: format!("rcpt-{}", subject.envelope_id),
        submission_id: subject.submission_id.clone(),
        evidence_bundle_manifest_sha256: subject.evidence_bundle_manifest_sha256.clone(),
        ruleset_baseline: subject.ruleset.baseline.clone(),
        ruleset_release: subject.ruleset.release.clone(),
        ruleset_version: subject.ruleset.version.clone(),
        ruleset_profile: subject.ruleset.profile.clone(),
        ruleset_profile_sha256: subject.ruleset.profile_sha256.clone(),
        verified_schemas: subject
            .verified_schemas
            .iter()
            .map(|s| VerifiedSchemaRef {
                role: s.role.clone(),
                url: s.url.clone(),
                sha256: s.sha256.clone(),
            })
            .collect(),
        validation_passed: subject.validation_passed,
        validation_report_sha256: subject.validation_report_sha256.clone(),
        attested_stage: from_send_stage(subject.attested_stage),
        issued_at: vc.valid_from.clone(),
        issuer_did: vc.issuer.as_str().to_string(),
    };

    let verification = verify_receipt_against_submission(binding, &record);
    if !verification.binding_valid {
        return Err(format!(
            "compliance receipt VC binding mismatch: {}",
            verification.mismatches.join("; ")
        ));
    }

    Ok((subject, record, verification))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sorane_compliance::{
        BundleValidationSummary, COMPLIANCE_SUBMISSION_SCHEMA, FEDRAMP_SDR_SCHEMA_ID,
        RuleSetBinding, verify_receipt_against_submission,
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

        let manifest_sha256 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let profile_sha256 = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
        let report_sha256 = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
        let binding = ComplianceSubmissionBinding {
            schema: COMPLIANCE_SUBMISSION_SCHEMA.to_string(),
            submission_id: "sub-cr26-cnsa2-001".to_string(),
            created_at: "2026-12-31T12:00:00Z".to_string(),
            evidence_bundle_manifest_sha256: manifest_sha256.to_string(),
            ruleset: RuleSetBinding {
                regime: "fedramp-cr26".to_string(),
                baseline: "CR26".to_string(),
                release: "CR26.v33".to_string(),
                version: "33".to_string(),
                profile: "20x-a".to_string(),
                certification_type: Some("20x".to_string()),
                certification_class: Some("A".to_string()),
                source_url: "https://example.invalid/rules/20x-a.json".to_string(),
                manifest_url: "https://example.invalid/rules/manifest.json".to_string(),
                manifest_sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
                profile_sha256: profile_sha256.to_string(),
                schema_url: "https://example.invalid/rules/schema.json".to_string(),
                schema_sha256: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string(),
                fetched_at: "2026-12-31T11:55:00Z".to_string(),
            },
            artifact_digests: Vec::new(),
            validation_summary: Some(BundleValidationSummary {
                executed_at: "2026-12-31T11:59:00Z".to_string(),
                schema_valid: true,
                policy_valid: true,
                web_compat_valid: Some(true),
                validation_report_sha256: report_sha256.to_string(),
                issue_count: 0,
            }),
            stage: SubmissionStage::Verified,
        };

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
            Some(manifest_sha256),
            Some("thread-cr26-1"),
            &policy,
            now_sec,
        )
        .expect("open compliance binding under CNSA 2.0");

        assert_eq!(opened_env_id, sealed_env_id);
        assert_eq!(opened_binding, binding);

        // Tampered expected manifest hash must fail closed.
        let wrong_hash = "9999999999999999999999999999999999999999999999999999999999999999";
        assert!(
            open_compliance_submission_from_send(
                &cose_bytes,
                &[&assessor_enc],
                assessor_sig.did(),
                &sender_manifest,
                Some(wrong_hash),
                Some("thread-cr26-1"),
                &policy,
                now_sec,
            )
            .is_err()
        );

        let verified_schemas = vec![VerifiedSchemaRef {
            role: "sdr".to_string(),
            url: FEDRAMP_SDR_SCHEMA_ID.to_string(),
            sha256: "0bd2d1699d5f4d263a69123ef04ec1b68e98ae5b3221a681ece2e419d4c8ff70".to_string(),
        }];
        // Receipt explicitly attests transport receipt without conflating with formal submission.
        let receipt = issue_compliance_receipt(
            &opened_env_id,
            &opened_binding,
            SubmissionStage::Received,
            verified_schemas,
            "2026-12-31T12:01:00Z",
            assessor_sig.did(),
        );
        assert_eq!(receipt.attested_stage, SubmissionStage::Received);
        assert_eq!(receipt.ruleset_version, "33");
        assert_eq!(receipt.ruleset_profile, "20x-a");
        assert_eq!(receipt.evidence_bundle_manifest_sha256, manifest_sha256);
        assert!(receipt.validation_passed);
        assert_eq!(receipt.validation_report_sha256.as_deref(), Some(report_sha256));

        let verified = verify_receipt_against_submission(&opened_binding, &receipt);
        assert!(verified.binding_valid);
        assert_eq!(verified.attested_stage, SubmissionStage::Received);
        assert!(verified.stage_semantics.contains("does not attest"));

        let mut tampered = receipt.clone();
        tampered.ruleset_version = "32".to_string();
        let bad = verify_receipt_against_submission(&opened_binding, &tampered);
        assert!(!bad.binding_valid);
        assert!(bad.mismatches.iter().any(|m| m.contains("ruleset_version")));
    }

    #[test]
    fn compliance_receipt_vc_roundtrip_and_stage_separation_under_cnsa2() {
        let sender_sig = SigningKeyPair::generate_ml_dsa_87().expect("sender ML-DSA-87");
        let assessor_sig = SigningKeyPair::generate_ml_dsa_87().expect("assessor ML-DSA-87");
        let other_sig = SigningKeyPair::generate_ml_dsa_87().expect("other ML-DSA-87");
        let policy = AgilityPolicy::cnsa2_strict();
        let envelope_id = EnvelopeId(send_types::Digest32::from_bytes([0x42; 32]));

        let manifest_sha256 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let profile_sha256 = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
        let ruleset_manifest_sha256 =
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let schema_sha256 = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let report_sha256 = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
        let sdr_schema_sha256 = "0bd2d1699d5f4d263a69123ef04ec1b68e98ae5b3221a681ece2e419d4c8ff70";

        let binding = ComplianceSubmissionBinding {
            schema: COMPLIANCE_SUBMISSION_SCHEMA.to_string(),
            submission_id: "sub-cr26-vc-001".to_string(),
            created_at: "2026-12-31T12:00:00Z".to_string(),
            evidence_bundle_manifest_sha256: manifest_sha256.to_string(),
            ruleset: RuleSetBinding {
                regime: "fedramp-cr26".to_string(),
                baseline: "CR26".to_string(),
                release: "CR26.v33".to_string(),
                version: "33".to_string(),
                profile: "20x-a".to_string(),
                certification_type: Some("20x".to_string()),
                certification_class: Some("A".to_string()),
                source_url: "https://example.invalid/rules/20x-a.json".to_string(),
                manifest_url: "https://example.invalid/rules/manifest.json".to_string(),
                manifest_sha256: ruleset_manifest_sha256.to_string(),
                profile_sha256: profile_sha256.to_string(),
                schema_url: "https://example.invalid/rules/schema.json".to_string(),
                schema_sha256: schema_sha256.to_string(),
                fetched_at: "2026-12-31T11:55:00Z".to_string(),
            },
            artifact_digests: Vec::new(),
            validation_summary: Some(BundleValidationSummary {
                executed_at: "2026-12-31T11:59:00Z".to_string(),
                schema_valid: true,
                policy_valid: true,
                web_compat_valid: Some(true),
                validation_report_sha256: report_sha256.to_string(),
                issue_count: 0,
            }),
            stage: SubmissionStage::Verified,
        };
        let verified_schemas = vec![VerifiedSchemaRef {
            role: "sdr".to_string(),
            url: FEDRAMP_SDR_SCHEMA_ID.to_string(),
            sha256: sdr_schema_sha256.to_string(),
        }];

        // 1. Received forces validation_passed = false and omits report hash.
        let received_vc = issue_signed_compliance_receipt_vc(
            &envelope_id,
            &binding,
            SubmissionStage::Received,
            &[],
            &assessor_sig,
            Some(sender_sig.did()),
            Some(assessor_sig.did()),
            "2026-12-31T12:01:00Z",
            Some(1_765_000_060),
            None,
        )
        .expect("issue received VC");
        let (subj_r, rec_r, ver_r) = verify_signed_compliance_receipt_vc(
            &received_vc,
            &binding,
            Some(assessor_sig.did()),
            &policy,
            true,
        )
        .expect("verify received VC");
        assert_eq!(subj_r.attested_stage, ComplianceAttestationStage::Received);
        assert!(!subj_r.validation_passed);
        assert_eq!(subj_r.validation_report_sha256, None);
        assert_eq!(rec_r.receipt_id, format!("rcpt-{envelope_id}"));
        assert_eq!(rec_r.issuer_did, assessor_sig.did().as_str());
        assert!(ver_r.binding_valid);
        assert!(ver_r.stage_semantics.contains("does not attest"));

        // 2. Verified carries validation_passed = true and report digest.
        let verified_vc = issue_signed_compliance_receipt_vc(
            &envelope_id,
            &binding,
            SubmissionStage::Verified,
            &verified_schemas,
            &assessor_sig,
            Some(sender_sig.did()),
            Some(assessor_sig.did()),
            "2026-12-31T12:02:00Z",
            Some(1_765_000_120),
            None,
        )
        .expect("issue verified VC");
        let (subj_v, rec_v, ver_v) = verify_signed_compliance_receipt_vc(
            &verified_vc,
            &binding,
            Some(assessor_sig.did()),
            &policy,
            true,
        )
        .expect("verify verified VC");
        assert_eq!(subj_v.attested_stage, ComplianceAttestationStage::Verified);
        assert!(subj_v.validation_passed);
        assert_eq!(
            subj_v.validation_report_sha256.as_deref(),
            Some(report_sha256)
        );
        assert_eq!(rec_v.attested_stage, SubmissionStage::Verified);
        assert!(ver_v.binding_valid);

        // 3. FormallySubmitted succeeds when verified_schemas is populated and validation passed.
        let formal_vc = issue_signed_compliance_receipt_vc(
            &envelope_id,
            &binding,
            SubmissionStage::FormallySubmitted,
            &verified_schemas,
            &assessor_sig,
            Some(sender_sig.did()),
            Some(assessor_sig.did()),
            "2026-12-31T12:03:00Z",
            Some(1_765_000_180),
            None,
        )
        .expect("issue formally_submitted VC");
        let (subj_f, rec_f, ver_f) = verify_signed_compliance_receipt_vc(
            &formal_vc,
            &binding,
            Some(assessor_sig.did()),
            &policy,
            true,
        )
        .expect("verify formally_submitted VC");
        assert_eq!(
            subj_f.attested_stage,
            ComplianceAttestationStage::FormallySubmitted
        );
        assert!(subj_f.validation_passed);
        assert_eq!(rec_f.attested_stage, SubmissionStage::FormallySubmitted);
        assert!(ver_f.binding_valid);

        // Fail-closed 1: FormallySubmitted with empty verified_schemas.
        assert!(
            issue_signed_compliance_receipt_vc(
                &envelope_id,
                &binding,
                SubmissionStage::FormallySubmitted,
                &[],
                &assessor_sig,
                Some(sender_sig.did()),
                Some(assessor_sig.did()),
                "2026-12-31T12:03:00Z",
                Some(1_765_000_180),
                None,
            )
            .is_err()
        );

        // Fail-closed 2: FormallySubmitted when policy_valid = false.
        let mut failed_policy_binding = binding.clone();
        failed_policy_binding
            .validation_summary
            .as_mut()
            .expect("summary")
            .policy_valid = false;
        assert!(
            issue_signed_compliance_receipt_vc(
                &envelope_id,
                &failed_policy_binding,
                SubmissionStage::FormallySubmitted,
                &verified_schemas,
                &assessor_sig,
                Some(sender_sig.did()),
                Some(assessor_sig.did()),
                "2026-12-31T12:03:00Z",
                Some(1_765_000_180),
                None,
            )
            .is_err()
        );

        // Fail-closed 3: Tampered credentialSubject after signing.
        let mut tampered_vc = formal_vc.clone();
        tampered_vc.credential_subject["ruleset"]["version"] = serde_json::json!("32");
        assert!(
            verify_signed_compliance_receipt_vc(
                &tampered_vc,
                &binding,
                Some(assessor_sig.did()),
                &policy,
                true,
            )
            .is_err()
        );

        // Fail-closed 4: Wrong expected_issuer_did.
        assert!(
            verify_signed_compliance_receipt_vc(
                &formal_vc,
                &binding,
                Some(other_sig.did()),
                &policy,
                true,
            )
            .is_err()
        );

        // Fail-closed 5: Mismatched binding ruleset version / schema_sha256 / manifest hash.
        let mut wrong_ver = binding.clone();
        wrong_ver.ruleset.version = "32".to_string();
        assert!(
            verify_signed_compliance_receipt_vc(
                &formal_vc,
                &wrong_ver,
                Some(assessor_sig.did()),
                &policy,
                true,
            )
            .is_err()
        );

        let mut wrong_schema = binding.clone();
        wrong_schema.ruleset.schema_sha256 =
            "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd".to_string();
        assert!(
            verify_signed_compliance_receipt_vc(
                &formal_vc,
                &wrong_schema,
                Some(assessor_sig.did()),
                &policy,
                true,
            )
            .is_err()
        );

        let mut wrong_manifest = binding.clone();
        wrong_manifest.evidence_bundle_manifest_sha256 =
            "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee".to_string();
        assert!(
            verify_signed_compliance_receipt_vc(
                &formal_vc,
                &wrong_manifest,
                Some(assessor_sig.did()),
                &policy,
                true,
            )
            .is_err()
        );
    }
}
