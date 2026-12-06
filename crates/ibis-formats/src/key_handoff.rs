// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Docs-side key-handoff envelope contract and verifier for `soraneSend` integration.
//!
//! Boundary (`docs/design/soranesend-integration.md`):
//! - `sorane-dev/send` owns the delivery protocol, DID resolution, COSE Sign-then-Encrypt,
//!   relay transport, and 3-layer delivery receipt VCs.
//! - `soraneDocs` owns document preparation, SHA-256 binding, short authentication code
//!   (SAS) derivation, key-handoff envelope formatting, and receiver-side verification
//!   against the encrypted local document.

use std::fmt;

use ibis_ooxml::password_policy::assess_password;
use ibis_pdf::PdfContainer;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::delivery_preflight::RecipientHints;
use crate::sensitivity::SensitivityLabel;

/// Stable schema identifier for Docs <-> soraneSend key-handoff envelopes.
pub const KEY_HANDOFF_SCHEMA: &str = "sorane.docs.key_handoff.v1";

/// Media type carried in `soraneSend` message payloads for key handoff.
pub const SORANESEND_KEY_HANDOFF_CONTENT_TYPE: &str =
    "application/vnd.sorane.docs.key-handoff+json;version=1";

/// Default key-handoff envelope lifetime (7 days).
pub const DEFAULT_EXPIRY_SECONDS: u64 = 7 * 24 * 3600;

/// How the document and its decryption secret travel between sender and recipient.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    /// Mode A: Encrypted OOXML (Agile AES-256) or PDF (AES-256 R=6) travels via an
    /// existing channel (email, file transfer, storage), while the high-entropy open
    /// password + SHA-256 binding travels out-of-band over `soraneSend` E2EE.
    OutOfBandPassword,
    /// Mode B: The document itself is transmitted end-to-end encrypted over `soraneSend`
    /// (one-shot `<= 512 KiB` or S3 presigned/multipart blob push); this envelope serves
    /// as the signed document binding metadata without requiring a separate file password.
    DirectE2eeDocument,
}

/// Target recipient identity fields aligned with `soraneSend` DIDs and
/// [`RecipientHints`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyHandoffRecipient {
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub did: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corporate_number: Option<String>,
}

impl KeyHandoffRecipient {
    /// Build a recipient descriptor from unambiguous [`RecipientHints`].
    /// Conflicting multi-valued hints are intentionally left unset so callers confirm explicitly.
    pub fn from_recipient_hints(hints: &RecipientHints, fallback_name: &str) -> Self {
        let pick_single = |values: &[String]| -> Option<String> {
            if values.len() == 1 {
                Some(values[0].clone())
            } else {
                None
            }
        };
        let display_name = pick_single(&hints.name)
            .unwrap_or_else(|| fallback_name.trim().to_string());
        Self {
            display_name,
            did: pick_single(&hints.did),
            alias: pick_single(&hints.alias),
            corporate_number: pick_single(&hints.corporate_number),
        }
    }

    fn sas_identity(&self) -> &str {
        self.did
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| self.alias.as_deref().filter(|s| !s.is_empty()))
            .unwrap_or(&self.display_name)
    }
}

/// Cryptographic binding to the exact distributed file bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentBinding {
    pub filename: String,
    pub format: String,
    pub bytes: usize,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distribution_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encryption: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensitivity_label: Option<SensitivityLabel>,
}

/// Decryption secret payload for [`DeliveryMode::OutOfBandPassword`].
///
/// Implements a redacted [`fmt::Debug`] so passwords are never leaked into panic
/// messages or diagnostic logs.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyHandoffSecret {
    pub password: String,
    pub encryption: String,
    pub entropy_bits: f64,
    pub strength: String,
}

impl fmt::Debug for KeyHandoffSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyHandoffSecret")
            .field("password", &"<REDACTED>")
            .field("encryption", &self.encryption)
            .field("entropy_bits", &self.entropy_bits)
            .field("strength", &self.strength)
            .finish()
    }
}

/// Verification policy hints embedded in the envelope and checked by the receiver.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipientVerificationHints {
    pub require_did_match: bool,
    pub require_receipt_vc: bool,
    /// Six-digit grouped Short Authentication String (e.g. `"847-291"`) derived from
    /// `handoff_id`, `document.sha256`, and recipient identity for human cross-checking.
    pub short_auth_code: String,
}

/// Complete Docs <-> soraneSend key-handoff envelope (`sorane.docs.key_handoff.v1`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeyHandoffEnvelope {
    pub schema: String,
    pub handoff_id: String,
    pub created_at_unix: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_unix: Option<u64>,
    pub delivery_mode: DeliveryMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_did: Option<String>,
    pub recipient: KeyHandoffRecipient,
    pub document: DocumentBinding,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<KeyHandoffSecret>,
    pub verification: RecipientVerificationHints,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Parameters for [`build_key_handoff_envelope`].
#[derive(Clone, Debug)]
pub struct KeyHandoffRequest<'a> {
    pub filename: &'a str,
    pub format: Option<&'a str>,
    pub document_bytes: &'a [u8],
    pub distribution_id: Option<&'a str>,
    pub encryption: Option<&'a str>,
    pub sensitivity_label: Option<SensitivityLabel>,
    pub delivery_mode: DeliveryMode,
    pub sender_did: Option<&'a str>,
    pub recipient: KeyHandoffRecipient,
    pub password: Option<&'a str>,
    pub expires_in_seconds: Option<u64>,
    pub require_receipt_vc: bool,
    pub note: Option<&'a str>,
}

/// Result of verifying a received [`KeyHandoffEnvelope`] against local file bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyHandoffVerification {
    pub valid: bool,
    pub schema_ok: bool,
    pub not_expired: bool,
    pub document_sha256_matches: bool,
    pub document_size_matches: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient_did_matches: Option<bool>,
    pub sas_matches: bool,
    pub computed_sas: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password_meets_recommended: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decryption_verified: Option<bool>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn generate_handoff_id(random: &mut dyn FnMut(&mut [u8])) -> String {
    let mut raw = [0u8; 8];
    random(&mut raw);
    let hex: String = raw.iter().map(|b| format!("{b:02X}")).collect();
    format!("KHO-{hex}")
}

/// Derive a deterministic 6-digit grouped Short Authentication String (`NNN-NNN`)
/// binding a handoff envelope to the exact file SHA-256 and recipient identity.
pub fn compute_short_auth_code(
    handoff_id: &str,
    document_sha256: &str,
    recipient_identity: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"sorane-key-handoff-sas-v1\0");
    hasher.update(handoff_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(document_sha256.to_ascii_lowercase().as_bytes());
    hasher.update(b"\0");
    hasher.update(recipient_identity.trim().as_bytes());
    let digest = hasher.finalize();
    let num = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
    format!("{:03}-{:03}", num / 1000, num % 1000)
}

/// Detect the file-layer encryption label for a PDF or Office document buffer.
pub fn detect_document_encryption(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"%PDF-") {
        match PdfContainer::from_bytes(bytes.to_vec()) {
            Ok(c) if c.is_encrypted() => Some("PDF-Encrypted"),
            Ok(_) => None,
            Err(e) if e.kind() == ibis_pdf::ErrorKind::NeedsPassword => {
                // Distinguish ISO 32000-2 R=6 / AESV3 when visible in the encryption dictionary.
                if bytes.windows(6).any(|w| w == b"/AESV3") {
                    Some("PDF-AES-256-R6")
                } else {
                    Some("PDF-Encrypted")
                }
            }
            Err(_) => None,
        }
    } else if ibis_ooxml::encryption::is_encrypted(bytes) {
        Some("OOXML-Agile-AES-256")
    } else if crate::is_encrypted(bytes) {
        Some("Office-Encrypted")
    } else {
        None
    }
}

fn infer_format(filename: &str, bytes: &[u8]) -> String {
    if bytes.starts_with(b"%PDF-") {
        return "pdf".to_string();
    }
    if let Some((_, ext)) = filename.rsplit_once('.')
        && !ext.is_empty()
    {
        return ext.to_ascii_lowercase();
    }
    "bin".to_string()
}

fn validate_optional_did(label: &str, did: Option<&str>) -> Result<Option<String>, String> {
    let Some(raw) = did.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if !raw.starts_with("did:") || raw.len() < 8 || raw.chars().any(char::is_whitespace) {
        return Err(format!("invalid {label} DID {raw:?}; expected did:<method>:<id>"));
    }
    Ok(Some(raw.to_string()))
}

/// Build a [`KeyHandoffEnvelope`] binding a distributed document to a recipient and
/// (in [`DeliveryMode::OutOfBandPassword`]) its decryption password.
pub fn build_key_handoff_envelope(
    req: &KeyHandoffRequest<'_>,
    created_at_unix: u64,
    random: &mut dyn FnMut(&mut [u8]),
) -> Result<KeyHandoffEnvelope, String> {
    if req.document_bytes.is_empty() {
        return Err("document bytes must not be empty".to_string());
    }
    if req.filename.trim().is_empty() {
        return Err("document filename must not be empty".to_string());
    }
    if req.recipient.display_name.trim().is_empty() {
        return Err("recipient display_name must not be empty".to_string());
    }
    let sender_did = validate_optional_did("sender", req.sender_did)?;
    let recipient_did = validate_optional_did("recipient", req.recipient.did.as_deref())?;
    let recipient = KeyHandoffRecipient {
        display_name: req.recipient.display_name.trim().to_string(),
        did: recipient_did,
        alias: req
            .recipient
            .alias
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        corporate_number: req
            .recipient
            .corporate_number
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    };

    let detected_enc = req
        .encryption
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| detect_document_encryption(req.document_bytes).map(str::to_string));

    let secret = match req.delivery_mode {
        DeliveryMode::OutOfBandPassword => {
            let pw = req
                .password
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "OutOfBandPassword mode requires a non-empty password".to_string())?;
            let assessment = assess_password(pw);
            let enc = detected_enc
                .clone()
                .unwrap_or_else(|| "Unspecified-Encrypted".to_string());
            Some(KeyHandoffSecret {
                password: pw.to_string(),
                encryption: enc,
                entropy_bits: (assessment.entropy_bits * 10.0).round() / 10.0,
                strength: assessment.strength.as_str().to_string(),
            })
        }
        DeliveryMode::DirectE2eeDocument => {
            if let Some(pw) = req.password.filter(|s| !s.is_empty()) {
                let assessment = assess_password(pw);
                let enc = detected_enc
                    .clone()
                    .unwrap_or_else(|| "Optional-Inner-Encryption".to_string());
                Some(KeyHandoffSecret {
                    password: pw.to_string(),
                    encryption: enc,
                    entropy_bits: (assessment.entropy_bits * 10.0).round() / 10.0,
                    strength: assessment.strength.as_str().to_string(),
                })
            } else {
                None
            }
        }
    };

    let document_sha256 = sha256_hex(req.document_bytes);
    let format = req
        .format
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| infer_format(req.filename, req.document_bytes));

    let handoff_id = generate_handoff_id(random);
    let short_auth_code =
        compute_short_auth_code(&handoff_id, &document_sha256, recipient.sas_identity());

    let expires_at_unix = req
        .expires_in_seconds
        .filter(|&secs| secs > 0)
        .map(|secs| created_at_unix.saturating_add(secs));

    let require_did_match = recipient.did.is_some();

    Ok(KeyHandoffEnvelope {
        schema: KEY_HANDOFF_SCHEMA.to_string(),
        handoff_id,
        created_at_unix,
        expires_at_unix,
        delivery_mode: req.delivery_mode,
        sender_did,
        recipient,
        document: DocumentBinding {
            filename: req.filename.trim().to_string(),
            format,
            bytes: req.document_bytes.len(),
            sha256: document_sha256,
            distribution_id: req
                .distribution_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            encryption: detected_enc,
            sensitivity_label: req.sensitivity_label.clone(),
        },
        secret,
        verification: RecipientVerificationHints {
            require_did_match,
            require_receipt_vc: req.require_receipt_vc,
            short_auth_code,
        },
        note: req
            .note
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    })
}

/// Format a [`KeyHandoffEnvelope`] as a typed submission payload for `soraneSend`
/// client adapters (`send-client` / `@sorane/send-sdk`).
///
/// Transport encryption (COSE Sign-then-Encrypt), relay delivery, and 3-layer receipt VC
/// verification remain owned by `sorane-dev/send`.
pub fn to_soranesend_submission(
    envelope: &KeyHandoffEnvelope,
    thread_id: Option<&str>,
) -> Result<serde_json::Value, String> {
    let recipient_did = envelope
        .recipient
        .did
        .as_deref()
        .filter(|d| d.starts_with("did:"))
        .ok_or_else(|| {
            "soraneSend submission requires recipient.did (did:jwk:... or did:key:...)".to_string()
        })?;
    let mut obj = serde_json::json!({
        "schema": "sorane.send.docs_submission.v1",
        "transport": "soranesend",
        "content_type": SORANESEND_KEY_HANDOFF_CONTENT_TYPE,
        "recipient_did": recipient_did,
        "delivery_mode": envelope.delivery_mode,
        "require_receipt_vc": envelope.verification.require_receipt_vc,
        "short_auth_code": envelope.verification.short_auth_code,
        "expires_at_unix": envelope.expires_at_unix,
        "payload": envelope,
    });
    if let Some(ref sender) = envelope.sender_did {
        obj["sender_did"] = serde_json::json!(sender);
    }
    if let Some(tid) = thread_id.map(str::trim).filter(|s| !s.is_empty()) {
        obj["thread_id"] = serde_json::json!(tid);
    }
    Ok(obj)
}

/// Verify a received [`KeyHandoffEnvelope`] against local file bytes and optional
/// receiver DID, timestamp, and dry-run decryption check.
pub fn verify_key_handoff_against_file(
    envelope: &KeyHandoffEnvelope,
    file_bytes: &[u8],
    expected_recipient_did: Option<&str>,
    now_unix: u64,
    verify_decryption: bool,
) -> KeyHandoffVerification {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    let schema_ok = envelope.schema == KEY_HANDOFF_SCHEMA;
    if !schema_ok {
        errors.push(format!(
            "unsupported key-handoff schema {:?}; expected {:?}",
            envelope.schema, KEY_HANDOFF_SCHEMA
        ));
    }

    let not_expired = envelope
        .expires_at_unix
        .is_none_or(|exp| now_unix <= exp);
    if !not_expired {
        errors.push(format!(
            "key-handoff envelope expired at unix {} (current unix {})",
            envelope.expires_at_unix.unwrap_or_default(),
            now_unix
        ));
    }

    let actual_sha256 = sha256_hex(file_bytes);
    let document_sha256_matches =
        actual_sha256.eq_ignore_ascii_case(envelope.document.sha256.trim());
    if !document_sha256_matches {
        errors.push(format!(
            "document SHA-256 mismatch: expected {}, got {}",
            envelope.document.sha256, actual_sha256
        ));
    }

    let document_size_matches = file_bytes.len() == envelope.document.bytes;
    if !document_size_matches {
        errors.push(format!(
            "document size mismatch: expected {} bytes, got {} bytes",
            envelope.document.bytes,
            file_bytes.len()
        ));
    }

    let recipient_did_matches = match (
        expected_recipient_did.map(str::trim).filter(|s| !s.is_empty()),
        envelope.recipient.did.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(expected), Some(actual)) => {
            let matched = expected == actual;
            if !matched {
                errors.push(format!(
                    "recipient DID mismatch: expected {expected}, envelope addressed to {actual}"
                ));
            }
            Some(matched)
        }
        (Some(expected), None) => {
            if envelope.verification.require_did_match {
                errors.push(format!(
                    "recipient DID required ({expected}) but envelope has no recipient.did"
                ));
                Some(false)
            } else {
                warnings.push("envelope does not specify recipient.did".to_string());
                None
            }
        }
        (None, Some(_)) => {
            if envelope.verification.require_did_match {
                warnings.push(
                    "envelope requires DID match, but caller did not supply expected_recipient_did"
                        .to_string(),
                );
            }
            None
        }
        (None, None) => None,
    };

    let computed_sas = compute_short_auth_code(
        &envelope.handoff_id,
        &actual_sha256,
        envelope.recipient.sas_identity(),
    );
    let sas_matches = computed_sas == envelope.verification.short_auth_code;
    if !sas_matches {
        errors.push(format!(
            "short authentication code mismatch: envelope has {}, computed {}",
            envelope.verification.short_auth_code, computed_sas
        ));
    }

    let mut password_meets_recommended = None;
    let mut decryption_verified = None;

    match (envelope.delivery_mode, &envelope.secret) {
        (DeliveryMode::OutOfBandPassword, None) => {
            errors.push("OutOfBandPassword envelope is missing secret payload".to_string());
        }
        (_, Some(secret)) => {
            let assessment = assess_password(&secret.password);
            password_meets_recommended = Some(assessment.meets_recommended);
            if !assessment.meets_recommended {
                warnings.push(format!(
                    "handoff password is below recommended strength ({:.1} bits, {})",
                    assessment.entropy_bits,
                    assessment.strength.as_str()
                ));
            }
            if verify_decryption {
                if file_bytes.starts_with(b"%PDF-") {
                    match PdfContainer::from_bytes_with_password(
                        file_bytes.to_vec(),
                        &secret.password,
                    ) {
                        Ok(_) => decryption_verified = Some(true),
                        Err(e) => {
                            decryption_verified = Some(false);
                            errors.push(format!("PDF decryption failed with handoff password: {e}"));
                        }
                    }
                } else if crate::is_encrypted(file_bytes) {
                    match crate::decrypt(file_bytes, &secret.password) {
                        Ok(_) => decryption_verified = Some(true),
                        Err(e) => {
                            decryption_verified = Some(false);
                            errors.push(format!(
                                "Office decryption failed with handoff password: {e:?}"
                            ));
                        }
                    }
                } else {
                    decryption_verified = Some(false);
                    errors.push(
                        "decryption verification requested, but target file is not encrypted"
                            .to_string(),
                    );
                }
            }
        }
        (DeliveryMode::DirectE2eeDocument, None) => {
            if verify_decryption {
                warnings.push(
                    "DirectE2eeDocument envelope carries no file-layer password; skipped decryption check"
                        .to_string(),
                );
            }
        }
    }

    let valid = errors.is_empty();
    KeyHandoffVerification {
        valid,
        schema_ok,
        not_expired,
        document_sha256_matches,
        document_size_matches,
        recipient_did_matches,
        sas_matches,
        computed_sas,
        password_meets_recommended,
        decryption_verified,
        errors,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::password_policy::{PasswordPreset, generate_password};
    use ibis_pdf::Permissions;

    fn lcg_random(seed: u64) -> impl FnMut(&mut [u8]) {
        let mut state = seed;
        move |buf: &mut [u8]| {
            for b in buf.iter_mut() {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                *b = (state >> 56) as u8;
            }
        }
    }

    fn minimal_pdf() -> Vec<u8> {
        let content = b"BT /F1 12 Tf 72 720 Td (Key Handoff Test) Tj ET";
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.7\n");
        let mut offsets = Vec::new();
        let objs: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            format!(
                "<< /Length {} >>\nstream\n{}\nendstream",
                content.len(),
                std::str::from_utf8(content).unwrap()
            )
            .into_bytes(),
        ];
        for (idx, body) in objs.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", idx + 1).as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objs.len() + 1
            )
            .as_bytes(),
        );
        pdf
    }

    #[test]
    fn pdf_and_ooxml_out_of_band_handoff_roundtrips_and_rejects_tampering() {
        let mut rng = lcg_random(0x2026_1206);
        let pw = generate_password(PasswordPreset::Standard128, &mut rng);
        let enc_pdf = PdfContainer::encrypt_bytes_aes256(
            minimal_pdf(),
            &pw,
            None,
            Permissions::RESTRICTED,
            true,
            &mut rng,
        )
        .expect("encrypt pdf");

        let recipient = KeyHandoffRecipient {
            display_name: "Acme Auditor".to_string(),
            did: Some("did:jwk:eyJrdHkiOiJPS1AiLCJjcnYiOiJFZDI1NTE5In0".to_string()),
            alias: Some("auditor@acme.example".to_string()),
            corporate_number: Some("8000012010038".to_string()),
        };

        let envelope = build_key_handoff_envelope(
            &KeyHandoffRequest {
                filename: "board-acme-DIST-01.pdf",
                format: None,
                document_bytes: &enc_pdf,
                distribution_id: Some("DIST-01"),
                encryption: None,
                sensitivity_label: None,
                delivery_mode: DeliveryMode::OutOfBandPassword,
                sender_did: Some("did:key:z6MkSenderExample"),
                recipient: recipient.clone(),
                password: Some(&pw),
                expires_in_seconds: Some(3600),
                require_receipt_vc: true,
                note: Some("Board pack for Q4 review"),
            },
            1_700_000_000,
            &mut rng,
        )
        .expect("build envelope");

        // Debug representation must never leak raw password.
        let dbg = format!("{envelope:?}");
        assert!(!dbg.contains(&pw), "Debug output must redact secret password");
        assert!(dbg.contains("<REDACTED>"));

        // Build soraneSend submission payload.
        let submission = to_soranesend_submission(&envelope, Some("thread-42")).expect("submission");
        assert_eq!(submission["content_type"], SORANESEND_KEY_HANDOFF_CONTENT_TYPE);
        assert_eq!(submission["recipient_did"], recipient.did.as_deref().unwrap());
        assert_eq!(submission["require_receipt_vc"], true);
        assert_eq!(submission["thread_id"], "thread-42");

        // Happy-path verification with live PDF decryption check.
        let ok = verify_key_handoff_against_file(
            &envelope,
            &enc_pdf,
            recipient.did.as_deref(),
            1_700_000_500,
            true,
        );
        assert!(ok.valid, "expected valid verification, got errors: {:?}", ok.errors);
        assert_eq!(ok.decryption_verified, Some(true));
        assert_eq!(ok.password_meets_recommended, Some(true));
        assert_eq!(ok.recipient_did_matches, Some(true));
        assert!(ok.sas_matches);

        // Wrong DID must fail.
        let wrong_did = verify_key_handoff_against_file(
            &envelope,
            &enc_pdf,
            Some("did:key:z6MkWrongPerson"),
            1_700_000_500,
            true,
        );
        assert!(!wrong_did.valid);
        assert_eq!(wrong_did.recipient_did_matches, Some(false));

        // Expired envelope must fail.
        let expired = verify_key_handoff_against_file(
            &envelope,
            &enc_pdf,
            recipient.did.as_deref(),
            1_700_004_000,
            false,
        );
        assert!(!expired.valid);
        assert!(!expired.not_expired);

        // Tampered file bytes must fail SHA-256 and SAS checks.
        let mut tampered = enc_pdf.clone();
        tampered.push(b' ');
        let bad_hash = verify_key_handoff_against_file(
            &envelope,
            &tampered,
            recipient.did.as_deref(),
            1_700_000_500,
            false,
        );
        assert!(!bad_hash.valid);
        assert!(!bad_hash.document_sha256_matches);
        assert!(!bad_hash.sas_matches);

        // OOXML Agile AES-256 roundtrip verification.
        let blank_docx = crate::blank_file(crate::Kind::Document).unwrap();
        let ooxml_pw = generate_password(PasswordPreset::Standard128, &mut rng);
        let enc_docx = ibis_ooxml::encryption::encrypt(&blank_docx, &ooxml_pw, &mut rng);
        let docx_env = build_key_handoff_envelope(
            &KeyHandoffRequest {
                filename: "contract.docx",
                format: Some("docx"),
                document_bytes: &enc_docx,
                distribution_id: Some("DIST-02"),
                encryption: None,
                sensitivity_label: None,
                delivery_mode: DeliveryMode::OutOfBandPassword,
                sender_did: None,
                recipient: recipient.clone(),
                password: Some(&ooxml_pw),
                expires_in_seconds: Some(DEFAULT_EXPIRY_SECONDS),
                require_receipt_vc: true,
                note: None,
            },
            1_700_000_000,
            &mut rng,
        )
        .expect("build docx envelope");
        assert_eq!(
            docx_env.document.encryption.as_deref(),
            Some("OOXML-Agile-AES-256")
        );
        let docx_ok = verify_key_handoff_against_file(
            &docx_env,
            &enc_docx,
            recipient.did.as_deref(),
            1_700_000_010,
            true,
        );
        assert!(docx_ok.valid, "docx verify failed: {:?}", docx_ok.errors);
        assert_eq!(docx_ok.decryption_verified, Some(true));
    }

    #[test]
    fn direct_e2ee_document_mode_works_without_file_password() {
        let mut rng = lcg_random(0x9999);
        let pdf = minimal_pdf();
        let hints = RecipientHints {
            did: vec!["did:key:z6MkDirect".to_string()],
            corporate_number: vec!["1234567890123".to_string()],
            alias: vec!["ops@partner.example".to_string()],
            name: vec!["Partner Ops".to_string()],
        };
        let recipient = KeyHandoffRecipient::from_recipient_hints(&hints, "Fallback");
        assert_eq!(recipient.display_name, "Partner Ops");
        assert_eq!(recipient.did.as_deref(), Some("did:key:z6MkDirect"));

        let envelope = build_key_handoff_envelope(
            &KeyHandoffRequest {
                filename: "notice.pdf",
                format: None,
                document_bytes: &pdf,
                distribution_id: None,
                encryption: None,
                sensitivity_label: None,
                delivery_mode: DeliveryMode::DirectE2eeDocument,
                sender_did: None,
                recipient,
                password: None,
                expires_in_seconds: None,
                require_receipt_vc: true,
                note: None,
            },
            1_700_000_000,
            &mut rng,
        )
        .expect("direct e2ee envelope");
        assert!(envelope.secret.is_none());

        let verified = verify_key_handoff_against_file(
            &envelope,
            &pdf,
            Some("did:key:z6MkDirect"),
            1_700_000_050,
            true,
        );
        assert!(verified.valid, "direct verify failed: {:?}", verified.errors);
        assert_eq!(verified.decryption_verified, None);
        assert!(!verified.warnings.is_empty());
    }
}
