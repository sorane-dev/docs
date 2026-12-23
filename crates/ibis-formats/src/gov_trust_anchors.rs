// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Bundled Japanese public-document root CA trust anchors (re-exported from
//! `sorane-gov-xml` 0.8.0) and bounded DER/PEM parsers for user-selected
//! offline trust evidence (CA certs, CRLs, and OCSP responses).

use base64::Engine as _;
use sha2::{Digest, Sha256};

pub use sorane_gov_xml::trust_anchors::{
    PublicTrustAnchor, PublicTrustPreset, all_trust_presets, jp_public_document_anchor_ders,
    jp_public_document_anchors, jp_public_document_intermediate_ders,
    jp_public_document_intermediates, jpki_signing_anchors, moj_commercial_registration_anchors,
};

/// Maximum decoded size of one user-selected certificate (matches `sorane-gov-xml`).
pub const MAX_CERTIFICATE_BYTES: usize = 64 * 1024;
/// Maximum decoded size of one user-selected CRL or OCSP response.
pub const MAX_REVOCATION_BYTES: usize = 16 * 1024 * 1024;

/// Parsed offline trust material supplied by the user from local files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedTrustMaterial {
    /// One or more DER X.509 certificates (trust anchor or intermediate).
    Certificates(Vec<Vec<u8>>),
    /// One or more DER X.509 CRLs.
    Crls(Vec<Vec<u8>>),
    /// A DER OCSP response.
    OcspResponse(Vec<u8>),
}

/// Extract all PEM blocks matching `label` (e.g. `"CERTIFICATE"` or `"X509 CRL"`).
fn decode_pem_blocks(text: &str, label: &str, max_block_bytes: usize) -> Result<Vec<Vec<u8>>, String> {
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let mut rest = text;
    let mut out = Vec::new();
    while let Some(start) = rest.find(&begin) {
        let after_begin = &rest[start + begin.len()..];
        let Some(end_pos) = after_begin.find(&end) else {
            return Err(format!("PEM ブロック `{label}` の終端が見つかりません"));
        };
        let b64: String = after_begin[..end_pos]
            .chars()
            .filter(|c| !c.is_ascii_whitespace())
            .collect();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(b64.as_bytes())
            .map_err(|e| format!("PEM `{label}` の Base64 復号に失敗しました: {e}"))?;
        if decoded.len() > max_block_bytes {
            return Err(format!("PEM `{label}` が上限サイズ ({max_block_bytes} bytes) を超えています"));
        }
        out.push(decoded);
        rest = &after_begin[end_pos + end.len()..];
    }
    Ok(out)
}

/// Parse a user-selected certificate, CRL, or OCSP response file (DER or PEM).
pub fn parse_trust_material_file(name: &str, bytes: &[u8]) -> Result<ParsedTrustMaterial, String> {
    if bytes.is_empty() {
        return Err(format!("{name}: 空のファイルです"));
    }
    if bytes.len() > MAX_REVOCATION_BYTES {
        return Err(format!("{name}: ファイルサイズが上限 ({MAX_REVOCATION_BYTES} bytes) を超えています"));
    }

    if let Ok(text) = std::str::from_utf8(bytes) {
        if text.contains("-----BEGIN CERTIFICATE-----") {
            let certs = decode_pem_blocks(text, "CERTIFICATE", MAX_CERTIFICATE_BYTES)?;
            if !certs.is_empty() {
                for der in &certs {
                    validate_der_certificate(name, der)?;
                }
                return Ok(ParsedTrustMaterial::Certificates(certs));
            }
        }
        if text.contains("-----BEGIN X509 CRL-----") {
            let crls = decode_pem_blocks(text, "X509 CRL", MAX_REVOCATION_BYTES)?;
            if !crls.is_empty() {
                return Ok(ParsedTrustMaterial::Crls(crls));
            }
        }
        if text.contains("-----BEGIN OCSP RESPONSE-----") {
            let responses = decode_pem_blocks(text, "OCSP RESPONSE", MAX_REVOCATION_BYTES)?;
            if let Some(first) = responses.into_iter().next() {
                return Ok(ParsedTrustMaterial::OcspResponse(first));
            }
        }
    }

    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if matches!(ext.as_str(), "crl") {
        if bytes.first() != Some(&0x30) {
            return Err(format!("{name}: 有効な DER 形式の CRL ではありません"));
        }
        return Ok(ParsedTrustMaterial::Crls(vec![bytes.to_vec()]));
    }
    if matches!(ext.as_str(), "ocsp" | "ors") {
        if bytes.first() != Some(&0x30) {
            return Err(format!("{name}: 有効な DER 形式の OCSP 応答ではありません"));
        }
        return Ok(ParsedTrustMaterial::OcspResponse(bytes.to_vec()));
    }

    // Default: try DER X.509 certificate (works for .cer, .crt, .der, .pem-without-headers, etc.)
    if bytes.len() <= MAX_CERTIFICATE_BYTES && validate_der_certificate(name, bytes).is_ok() {
        return Ok(ParsedTrustMaterial::Certificates(vec![bytes.to_vec()]));
    }

    // Fallback: inspect via sorane-pki to distinguish DER CRL / OCSP if extension was generic (e.g. .der)
    let pki = crate::pki::inspect_artifacts([crate::pki::Artifact {
        source: name.to_owned(),
        name: "trust.der",
        bytes: bytes.to_vec(),
        zero_padded: false,
    }]);
    if let Some(obj) = pki.objects.first() {
        match obj.kind {
            crate::pki::Kind::Certificate => {
                if bytes.len() > MAX_CERTIFICATE_BYTES {
                    return Err(format!("{name}: 証明書サイズが上限を超えています"));
                }
                return Ok(ParsedTrustMaterial::Certificates(vec![bytes.to_vec()]));
            }
            crate::pki::Kind::Crl => return Ok(ParsedTrustMaterial::Crls(vec![bytes.to_vec()])),
            crate::pki::Kind::OcspResponse => {
                return Ok(ParsedTrustMaterial::OcspResponse(bytes.to_vec()));
            }
            _ => {}
        }
    }

    Err(format!(
        "{name}: X.509 証明書・CRL・OCSP 応答（DER/PEM）として解釈できませんでした"
    ))
}

fn validate_der_certificate(name: &str, der: &[u8]) -> Result<(), String> {
    if der.len() > MAX_CERTIFICATE_BYTES {
        return Err(format!("{name}: 証明書サイズが上限 ({MAX_CERTIFICATE_BYTES} bytes) を超えています"));
    }
    if sorane_gov_xml::x509::parse_x509_der(der).is_none() {
        return Err(format!("{name}: 有効な X.509 DER 証明書ではありません"));
    }
    Ok(())
}

/// Lowercase hex SHA-256 of arbitrary DER bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_gpki_and_lgpki_anchors_match_pinned_sha256_and_parse_as_cas() {
        let anchors = jp_public_document_anchors();
        assert_eq!(anchors.len(), 5);
        let intermediates = jp_public_document_intermediates();
        assert_eq!(intermediates.len(), 2);
        for preset in all_trust_presets() {
            for cert in preset.anchors.iter().chain(preset.intermediates.iter()) {
                assert_eq!(
                    sha256_hex(cert.der),
                    cert.sha256,
                    "SHA-256 mismatch for {}",
                    cert.id
                );
                assert!(
                    sorane_gov_xml::x509::parse_x509_der(cert.der).is_some(),
                    "failed to parse {}",
                    cert.id
                );
            }
        }

        // Verify sorane-gov-xml's CertificateValidator accepts all bundled public roots & intermediates
        let mut opts = sorane_gov_xml::signature::pki::CertificateValidationOptions::new(
            1_766_361_600, // 2025-12-22T00:00:00Z
            jp_public_document_anchor_ders(),
        );
        opts.intermediates = jp_public_document_intermediate_ders();
        sorane_gov_xml::signature::pki::CertificateValidator::new(&opts)
            .expect("bundled GPKI/LGPKI anchors should be accepted by CertificateValidator");
    }

    #[test]
    fn parses_pem_certificate_and_der_crl_inputs() {
        let anchor = &jp_public_document_anchors()[0];
        let b64 = base64::engine::general_purpose::STANDARD.encode(anchor.der);
        let pem = format!("-----BEGIN CERTIFICATE-----\n{b64}\n-----END CERTIFICATE-----\n");
        let parsed = parse_trust_material_file("root.pem", pem.as_bytes()).unwrap();
        assert_eq!(parsed, ParsedTrustMaterial::Certificates(vec![anchor.der.to_vec()]));

        let parsed_der = parse_trust_material_file("root.cer", anchor.der).unwrap();
        assert_eq!(parsed_der, ParsedTrustMaterial::Certificates(vec![anchor.der.to_vec()]));

        let crl_der = vec![0x30, 0x03, 0x02, 0x01, 0x01];
        let parsed_crl = parse_trust_material_file("ca.crl", &crl_der).unwrap();
        assert_eq!(parsed_crl, ParsedTrustMaterial::Crls(vec![crl_der]));
    }
}
