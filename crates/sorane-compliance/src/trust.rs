// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! `sorane-trust` JAdES Baseline B signing/verification and ETSI EN 319 162-1
//! ASiC-E container packaging/verification for compliance bundles and receipts.

use std::collections::BTreeSet;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ibis_ooxml::zip::{EntryMeta, Writer as ZipWriter, crc32};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sorane_trust::{
    TrustError, TrustListPool,
    cms_sign::{CmsSignOptions, CmsSigner, sign_detached_cms},
    jades::{
        JadesProtectedHeader, JadesSignOptions, sign_compact_jades_with, verify_compact_jades,
    },
    pki::{CertificateValidationOptions, CertificateValidator},
    validation::SignatureValidation,
};
use sorane_xml::{
    AsicContainerKind, AsicZipVerification, EtsiSignatureReportEntry,
    render_etsi_validation_report_xml, verify_asic_zip_with_trust_pool,
};

use crate::bundle::EvidenceBundleManifest;
use crate::error::ComplianceError;
use crate::hash::{canonical_json_bytes, sha256_eq, sha256_hex};
use crate::submission::ComplianceReceiptRecord;

/// Standard ETSI EN 319 162-1 ASiC-E media type stored uncompressed in `mimetype`.
pub const ASIC_E_MIMETYPE: &str = "application/vnd.etsi.asic-e+zip";

const ASIC_MANIFEST_PATH: &str = "META-INF/ASiCManifest.xml";
const ASIC_SIGNATURE_PATH: &str = "META-INF/signature001.p7s";
const SHA256_XMLENC_URI: &str = "http://www.w3.org/2001/04/xmlenc#sha256";

/// Verified Compact JAdES wrapping an [`EvidenceBundleManifest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedManifestJades {
    pub manifest: EvidenceBundleManifest,
    pub manifest_sha256: String,
    pub header: JadesProtectedHeader,
    pub signer_cert_sha256: String,
}

/// Verified Compact JAdES wrapping a [`ComplianceReceiptRecord`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedReceiptJades {
    pub receipt: ComplianceReceiptRecord,
    pub receipt_sha256: String,
    pub header: JadesProtectedHeader,
    pub signer_cert_sha256: String,
}

fn sign_canonical_json_jades<T, F>(
    value: &T,
    signer_cert_der: &[u8],
    chain_certs_der: &[Vec<u8>],
    options: &JadesSignOptions,
    sign_fn: F,
) -> Result<String, ComplianceError>
where
    T: Serialize,
    F: FnOnce(&[u8]) -> Result<Vec<u8>, TrustError>,
{
    let payload = canonical_json_bytes(&serde_json::to_value(value)?);
    let compact =
        sign_compact_jades_with(&payload, signer_cert_der, chain_certs_der, options, sign_fn)?;
    Ok(compact)
}

fn verify_canonical_json_jades<T>(
    compact_jades: &str,
    authorized_certs_der: &[&[u8]],
    target_label: &str,
) -> Result<(T, String, JadesProtectedHeader, String), ComplianceError>
where
    T: Serialize + serde::de::DeserializeOwned,
{
    let owned_certs: Vec<Vec<u8>> = authorized_certs_der.iter().map(|c| c.to_vec()).collect();
    let verified = verify_compact_jades(compact_jades, &owned_certs)?;
    let payload_sha256 = sha256_hex(&verified.payload);
    let decoded: T = serde_json::from_slice(&verified.payload)?;
    let canonical_sha256 = sha256_hex(&canonical_json_bytes(&serde_json::to_value(&decoded)?));
    if !sha256_eq(&payload_sha256, &canonical_sha256) {
        return Err(ComplianceError::ChecksumMismatch {
            target: target_label.to_string(),
            url: "embedded-jades-payload".to_string(),
            expected_sha256: canonical_sha256,
            actual_sha256: payload_sha256,
        });
    }
    Ok((
        decoded,
        canonical_sha256,
        verified.header,
        verified.signer_cert_sha256,
    ))
}

/// Sign a canonical JSON [`EvidenceBundleManifest`] as Compact JAdES Baseline B.
pub fn sign_manifest_jades<F>(
    manifest: &EvidenceBundleManifest,
    signer_cert_der: &[u8],
    chain_certs_der: &[Vec<u8>],
    options: &JadesSignOptions,
    sign_fn: F,
) -> Result<String, ComplianceError>
where
    F: FnOnce(&[u8]) -> Result<Vec<u8>, TrustError>,
{
    sign_canonical_json_jades(manifest, signer_cert_der, chain_certs_der, options, sign_fn)
}

/// Verify a Compact JAdES wrapping an [`EvidenceBundleManifest`] against
/// `authorized_certs_der` and confirm canonical digest consistency.
pub fn verify_manifest_jades(
    compact_jades: &str,
    authorized_certs_der: &[&[u8]],
) -> Result<VerifiedManifestJades, ComplianceError> {
    let (manifest, manifest_sha256, header, signer_cert_sha256) =
        verify_canonical_json_jades(compact_jades, authorized_certs_der, "JAdES manifest payload")?;
    Ok(VerifiedManifestJades {
        manifest,
        manifest_sha256,
        header,
        signer_cert_sha256,
    })
}

/// Sign a canonical JSON [`ComplianceReceiptRecord`] as Compact JAdES Baseline B.
pub fn sign_receipt_jades<F>(
    receipt: &ComplianceReceiptRecord,
    signer_cert_der: &[u8],
    chain_certs_der: &[Vec<u8>],
    options: &JadesSignOptions,
    sign_fn: F,
) -> Result<String, ComplianceError>
where
    F: FnOnce(&[u8]) -> Result<Vec<u8>, TrustError>,
{
    sign_canonical_json_jades(receipt, signer_cert_der, chain_certs_der, options, sign_fn)
}

/// Verify a Compact JAdES wrapping a [`ComplianceReceiptRecord`] against
/// `authorized_certs_der` and confirm canonical digest consistency.
pub fn verify_receipt_jades(
    compact_jades: &str,
    authorized_certs_der: &[&[u8]],
) -> Result<VerifiedReceiptJades, ComplianceError> {
    let (receipt, receipt_sha256, header, signer_cert_sha256) =
        verify_canonical_json_jades(compact_jades, authorized_certs_der, "JAdES receipt payload")?;
    Ok(VerifiedReceiptJades {
        receipt,
        receipt_sha256,
        header,
        signer_cert_sha256,
    })
}

/// Single payload file packaged inside an ETSI ASiC-E compliance container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsicBundleEntry {
    pub path: String,
    pub media_type: String,
    pub bytes: Vec<u8>,
}

/// Output produced by [`build_compliance_asice_container`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsicContainerOutput {
    pub asice_bytes: Vec<u8>,
    pub asice_sha256: String,
    pub manifest_xml_bytes: Vec<u8>,
    pub signature_p7s_bytes: Vec<u8>,
    pub covered_paths: Vec<String>,
}

/// Verification report returned by [`verify_compliance_asice_container`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsicContainerVerificationReport {
    pub valid_integrity: bool,
    pub container_kind: AsicContainerKind,
    pub signature_count: usize,
    pub covered_entries: Vec<String>,
    pub uncovered_entries: Vec<String>,
    pub asic_report: AsicZipVerification,
    pub etsi_validation_report_xml: String,
}

fn validate_asic_entry_path(path: &str) -> Result<(), ComplianceError> {
    if path.is_empty() {
        return Err(ComplianceError::InvalidInput(
            "ASiC entry path must not be empty".to_string(),
        ));
    }
    if path.starts_with('/') || path.contains('\\') || path.contains('\0') {
        return Err(ComplianceError::InvalidInput(format!(
            "ASiC entry path '{path}' must be a clean relative POSIX path"
        )));
    }
    if path.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..") {
        return Err(ComplianceError::InvalidInput(format!(
            "ASiC entry path '{path}' contains invalid segment"
        )));
    }
    let lower = path.to_ascii_lowercase();
    if lower == "mimetype" || lower.starts_with("meta-inf/") {
        return Err(ComplianceError::InvalidInput(format!(
            "ASiC entry path '{path}' collides with reserved ASiC metadata"
        )));
    }
    Ok(())
}

fn escape_xml_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Package compliance bundle artifacts into an ETSI EN 319 162-1 ASiC-E container
/// signed with a detached CAdES `.p7s` signature over `META-INF/ASiCManifest.xml`.
pub fn build_compliance_asice_container(
    entries: &[AsicBundleEntry],
    signer: &dyn CmsSigner,
    signing_time_unix: Option<u64>,
    signature_timestamp_token_der: Option<&[u8]>,
) -> Result<AsicContainerOutput, ComplianceError> {
    if entries.is_empty() {
        return Err(ComplianceError::InvalidInput(
            "ASiC-E container requires at least one payload entry".to_string(),
        ));
    }

    let mut seen = BTreeSet::new();
    let mut sorted: Vec<&AsicBundleEntry> = Vec::with_capacity(entries.len());
    for entry in entries {
        validate_asic_entry_path(&entry.path)?;
        if !seen.insert(entry.path.as_str()) {
            return Err(ComplianceError::InvalidInput(format!(
                "duplicate ASiC entry path '{}'",
                entry.path
            )));
        }
        sorted.push(entry);
    }
    sorted.sort_by(|a, b| a.path.cmp(&b.path));

    let mut manifest_xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <asic:ASiCManifest xmlns:asic=\"http://uri.etsi.org/02918/v1.2.1#\" \
         xmlns:ds=\"http://www.w3.org/2000/09/xmldsig#\">\n",
    );
    manifest_xml.push_str(&format!(
        "  <asic:SigReference URI=\"{}\" MimeType=\"application/x-pkcs7-signature\"/>\n",
        ASIC_SIGNATURE_PATH
    ));

    let mut covered_paths = Vec::with_capacity(sorted.len());
    for entry in &sorted {
        let digest = Sha256::digest(&entry.bytes);
        let digest_b64 = BASE64.encode(digest);
        manifest_xml.push_str(&format!(
            "  <asic:DataObjectReference URI=\"{}\" MimeType=\"{}\">\n\
             \x20   <ds:DigestMethod Algorithm=\"{}\"/>\n\
             \x20   <ds:DigestValue>{}</ds:DigestValue>\n\
             \x20 </asic:DataObjectReference>\n",
            escape_xml_attr(&entry.path),
            escape_xml_attr(&entry.media_type),
            SHA256_XMLENC_URI,
            digest_b64
        ));
        covered_paths.push(entry.path.clone());
    }
    manifest_xml.push_str("</asic:ASiCManifest>\n");
    let manifest_xml_bytes = manifest_xml.into_bytes();

    let mut cms_opts =
        CmsSignOptions::new(signer.digest_algorithm(), signer.signature_algorithm());
    cms_opts.signing_time_unix_seconds = signing_time_unix;
    cms_opts.content_mime_type = Some("application/xml".to_string());
    let signature_p7s_bytes = sign_detached_cms(
        &manifest_xml_bytes,
        signer,
        &cms_opts,
        signature_timestamp_token_der,
    )?;

    let mut writer = ZipWriter::new();
    let mime_bytes = ASIC_E_MIMETYPE.as_bytes();
    writer
        .add_raw(
            "mimetype",
            EntryMeta::default(),
            0,
            crc32(mime_bytes),
            mime_bytes.len(),
            mime_bytes,
        )
        .map_err(|e| ComplianceError::Trust(format!("failed to write ASiC mimetype: {e}")))?;

    for entry in &sorted {
        writer
            .add(&entry.path, EntryMeta::default(), &entry.bytes)
            .map_err(|e| {
                ComplianceError::Trust(format!("failed to write ASiC entry '{}': {e}", entry.path))
            })?;
    }
    writer
        .add(ASIC_MANIFEST_PATH, EntryMeta::default(), &manifest_xml_bytes)
        .map_err(|e| ComplianceError::Trust(format!("failed to write ASiCManifest.xml: {e}")))?;
    writer
        .add(
            ASIC_SIGNATURE_PATH,
            EntryMeta::default(),
            &signature_p7s_bytes,
        )
        .map_err(|e| ComplianceError::Trust(format!("failed to write ASiC signature: {e}")))?;

    let asice_bytes = writer
        .finish()
        .map_err(|e| ComplianceError::Trust(format!("failed to finalize ASiC-E ZIP: {e}")))?;
    let asice_sha256 = sha256_hex(&asice_bytes);

    Ok(AsicContainerOutput {
        asice_bytes,
        asice_sha256,
        manifest_xml_bytes,
        signature_p7s_bytes,
        covered_paths,
    })
}

/// Verify an ETSI ASiC-E / ASiC-S compliance container and emit an ETSI
/// TS 119 102-2 `<ValidationReport>` XML document.
pub fn verify_compliance_asice_container(
    asice_bytes: &[u8],
    trust_anchors_der: &[Vec<u8>],
    validation_time_unix: u64,
) -> Result<AsicContainerVerificationReport, ComplianceError> {
    let validator = if trust_anchors_der.is_empty() {
        None
    } else {
        let opts = CertificateValidationOptions::new(
            validation_time_unix,
            trust_anchors_der.to_vec(),
        );
        Some(CertificateValidator::new(&opts)?)
    };
    let policy = SignatureValidation {
        signer: validator.as_ref(),
        tsa: None,
    };
    let pool = TrustListPool::new();
    let asic_report = verify_asic_zip_with_trust_pool(asice_bytes, policy, &pool, None)?;
    let doc_sha256 = sha256_hex(asice_bytes);

    let mut owned_reports = Vec::new();
    for src in &asic_report.sources {
        for (idx, eidas) in src.eidas_reports.iter().enumerate() {
            let sig = src.signatures.get(idx);
            owned_reports.push((
                sig.and_then(|s| s.id.clone()),
                sig.and_then(|s| {
                    s.embedded_certificates
                        .iter()
                        .find(|c| c.matching_key)
                        .map(|c| c.sha256.clone())
                }),
                "ASiC-XAdES",
                eidas.clone(),
            ));
        }
    }
    for cms_src in &asic_report.cms_sources {
        if let Some(eidas) = &cms_src.eidas {
            owned_reports.push((
                Some(cms_src.name.clone()),
                cms_src.matching_certificate_sha256.clone(),
                "ASiC-CAdES",
                eidas.clone(),
            ));
        }
    }

    let entries: Vec<EtsiSignatureReportEntry<'_>> = owned_reports
        .iter()
        .map(|(sig_id, cert_sha, fmt, eidas)| {
            let mut entry = EtsiSignatureReportEntry::new(eidas)
                .with_document_sha256_hex(&doc_sha256)
                .with_signature_format(fmt)
                .with_validation_time_unix(validation_time_unix);
            if let Some(id) = sig_id.as_deref() {
                entry = entry.with_signature_id(id);
            }
            if let Some(sha) = cert_sha.as_deref() {
                entry = entry.with_signer_cert_sha256_hex(sha);
            }
            entry
        })
        .collect();
    let etsi_validation_report_xml = render_etsi_validation_report_xml(&entries);

    let signature_count = asic_report
        .sources
        .iter()
        .map(|s| s.signatures.len())
        .sum::<usize>()
        + asic_report.cms_sources.len();

    Ok(AsicContainerVerificationReport {
        valid_integrity: asic_report.integrity_matches(),
        container_kind: asic_report.container_kind,
        signature_count,
        covered_entries: asic_report.covered_entries.clone(),
        uncovered_entries: asic_report.uncovered_entries.clone(),
        asic_report,
        etsi_validation_report_xml,
    })
}
