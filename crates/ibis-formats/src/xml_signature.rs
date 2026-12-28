// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Unified offline signature, RFC 3161 timestamp, and certificate-path
//! verification adapter for Japanese official XML documents and e-Gov ZIP
//! packages, backed by `sorane-xml` 0.14.0.
//!
//! Also provides [`OfflineTrustPolicy`], shared across official XML/e-Gov ZIP
//! and PDF verification UI so users can toggle bundled GPKI/LGPKI root anchors
//! and attach local certificates, CRLs, and OCSP responses in one place.

use std::fmt::Write as _;

use base64::Engine as _;
use sorane_xml::signature::{
    SignatureCheck, SignatureValidation, SignerTrust,
    egov::{EgovSignatureSource, EgovZipVerification, verify_egov_zip_with_policy},
    pki::{
        CertificatePathReport, CertificatePathStatus, CertificateValidationOptions,
        CertificateValidator, MAX_TRUST_INPUTS_PER_TYPE, RevocationStatus, TimestampValidator,
    },
    timestamp::TimestampEvidence,
    xml::{XadesLtvInfo, XmlSignatureVerification, verify_xml_signatures_with_policy},
};

use crate::format_util::{
    DEFAULT_MAX_XML_BYTES, DEFAULT_MAX_XML_NODES, decode_xml_bytes, escape_md_cell,
    looks_like_xml, parse_xml_bounded, xml_sniff_head,
};
use crate::gov_trust_anchors::{
    ParsedTrustMaterial, jp_public_document_anchor_ders, jp_public_document_anchors,
    jp_public_document_intermediate_ders, parse_trust_material_file,
};
use crate::zip::Archive;

const MAX_SNIFF_ZIP_BYTES: usize = 64 * 1024 * 1024;
const MAX_SNIFF_XML_BYTES: usize = 16 * 1024 * 1024;
const MAX_EXTRACTED_CERTS_TOTAL: usize = 16;

/// Named DER trust input attached by the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustInput {
    pub name: String,
    pub der: Vec<u8>,
}

/// Summary of what [`OfflineTrustPolicy::add_file`] imported.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrustImportSummary {
    pub anchors: usize,
    pub intermediates: usize,
    pub crls: usize,
    pub ocsp_responses: usize,
}

/// Caller-controlled offline trust configuration shared by XML/e-Gov ZIP and PDF UI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OfflineTrustPolicy {
    /// Include the bundled Japanese public-document CA roots (GPKI / LGPKI) and intermediates.
    pub use_jp_public_anchors: bool,
    /// User-selected CA trust anchor certificates (DER).
    pub custom_trust_anchors: Vec<TrustInput>,
    /// User-selected untrusted intermediate certificates (DER).
    pub custom_intermediates: Vec<TrustInput>,
    /// User-selected CRLs (DER).
    pub crls: Vec<TrustInput>,
    /// User-selected OCSP responses (DER).
    pub ocsp_responses: Vec<TrustInput>,
    /// Require complete revocation evidence when verifying paths.
    pub require_revocation: bool,
    /// Optional explicit evaluation time in Unix seconds (falls back to caller's clock).
    pub verification_time_unix_seconds: Option<u64>,
}

impl OfflineTrustPolicy {
    /// Returns `true` when at least one explicit CA trust anchor is configured.
    pub fn has_trust_anchors(&self) -> bool {
        self.use_jp_public_anchors || !self.custom_trust_anchors.is_empty()
    }

    /// Returns `true` when any custom certificate, CRL, or OCSP response has been attached.
    pub fn has_custom_inputs(&self) -> bool {
        !self.custom_trust_anchors.is_empty()
            || !self.custom_intermediates.is_empty()
            || !self.crls.is_empty()
            || !self.ocsp_responses.is_empty()
    }

    /// Collect all effective DER trust anchor certificates (bundled GPKI/LGPKI + custom).
    pub fn effective_trust_anchors(&self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        if self.use_jp_public_anchors {
            out.extend(jp_public_document_anchor_ders());
        }
        for input in &self.custom_trust_anchors {
            if !out.iter().any(|existing| existing == &input.der) {
                out.push(input.der.clone());
            }
        }
        out
    }

    /// Clear all user-attached certificates, CRLs, and OCSP responses (leaving the GPKI/LGPKI toggle unchanged).
    pub fn clear_custom(&mut self) {
        self.custom_trust_anchors.clear();
        self.custom_intermediates.clear();
        self.crls.clear();
        self.ocsp_responses.clear();
    }

    /// Parse and add a user-selected certificate, CRL, or OCSP response file.
    pub fn add_file(&mut self, name: &str, bytes: &[u8]) -> Result<TrustImportSummary, String> {
        let mut summary = TrustImportSummary::default();
        match parse_trust_material_file(name, bytes)? {
            ParsedTrustMaterial::Certificates(certs) => {
                for der in certs {
                    if is_valid_ca_anchor(&der) {
                        if self.custom_trust_anchors.len() >= MAX_TRUST_INPUTS_PER_TYPE {
                            return Err(format!(
                                "トラストアンカーの上限 ({MAX_TRUST_INPUTS_PER_TYPE} 件) を超えました"
                            ));
                        }
                        if !self.custom_trust_anchors.iter().any(|x| x.der == der) {
                            self.custom_trust_anchors.push(TrustInput {
                                name: name.to_owned(),
                                der,
                            });
                            summary.anchors += 1;
                        }
                    } else {
                        if self.custom_intermediates.len() >= MAX_TRUST_INPUTS_PER_TYPE {
                            return Err(format!(
                                "中間証明書の上限 ({MAX_TRUST_INPUTS_PER_TYPE} 件) を超えました"
                            ));
                        }
                        if !self.custom_intermediates.iter().any(|x| x.der == der) {
                            self.custom_intermediates.push(TrustInput {
                                name: name.to_owned(),
                                der,
                            });
                            summary.intermediates += 1;
                        }
                    }
                }
            }
            ParsedTrustMaterial::Crls(crls) => {
                for der in crls {
                    if self.crls.len() >= MAX_TRUST_INPUTS_PER_TYPE {
                        return Err(format!(
                            "CRL の上限 ({MAX_TRUST_INPUTS_PER_TYPE} 件) を超えました"
                        ));
                    }
                    if !self.crls.iter().any(|x| x.der == der) {
                        self.crls.push(TrustInput {
                            name: name.to_owned(),
                            der,
                        });
                        summary.crls += 1;
                    }
                }
            }
            ParsedTrustMaterial::OcspResponse(der) => {
                if self.ocsp_responses.len() >= MAX_TRUST_INPUTS_PER_TYPE {
                    return Err(format!(
                        "OCSP 応答の上限 ({MAX_TRUST_INPUTS_PER_TYPE} 件) を超えました"
                    ));
                }
                if !self.ocsp_responses.iter().any(|x| x.der == der) {
                    self.ocsp_responses.push(TrustInput {
                        name: name.to_owned(),
                        der,
                    });
                    summary.ocsp_responses += 1;
                }
            }
        }
        Ok(summary)
    }

    /// Build `sorane-xml` [`CertificateValidationOptions`] if at least one trust anchor is active.
    pub fn to_gov_xml_options(&self, now_unix_seconds: u64) -> Option<CertificateValidationOptions> {
        let anchors = self.effective_trust_anchors();
        if anchors.is_empty() {
            return None;
        }
        let eval_time = self
            .verification_time_unix_seconds
            .unwrap_or(now_unix_seconds)
            .max(1);
        let mut opts = CertificateValidationOptions::new(eval_time, anchors);
        if self.use_jp_public_anchors {
            opts.intermediates.extend(jp_public_document_intermediate_ders());
        }
        for input in &self.custom_intermediates {
            if !opts.intermediates.iter().any(|existing| existing == &input.der) {
                opts.intermediates.push(input.der.clone());
            }
        }
        opts.crls = self.crls.iter().map(|x| x.der.clone()).collect();
        opts.ocsp_responses = self.ocsp_responses.iter().map(|x| x.der.clone()).collect();
        opts.require_revocation = self.require_revocation;
        Some(opts)
    }

    /// Concise Japanese description of active trust inputs for display in signature reports.
    pub fn describe_ja(&self) -> String {
        let mut parts = Vec::new();
        if self.use_jp_public_anchors {
            parts.push(format!(
                "公文書ルート (GPKI/LGPKI {}件)",
                jp_public_document_anchors().len()
            ));
        }
        if !self.custom_trust_anchors.is_empty() {
            parts.push(format!("追加ルート証明書 {}件", self.custom_trust_anchors.len()));
        }
        if !self.custom_intermediates.is_empty() {
            parts.push(format!("中間証明書 {}件", self.custom_intermediates.len()));
        }
        if !self.crls.is_empty() {
            parts.push(format!("CRL {}件", self.crls.len()));
        }
        if !self.ocsp_responses.is_empty() {
            parts.push(format!("OCSP応答 {}件", self.ocsp_responses.len()));
        }
        if parts.is_empty() {
            "未設定（署名値・ダイジェスト・タイムスタンプ整合性のみ確認）".to_owned()
        } else {
            parts.join(" / ")
        }
    }
}

fn is_valid_ca_anchor(der: &[u8]) -> bool {
    let opts = CertificateValidationOptions::new(1_700_000_000, vec![der.to_vec()]);
    CertificateValidator::new(&opts).is_ok()
}

/// Unified verification outcome for a standalone XML or e-Gov ZIP document.
#[derive(Clone, Debug)]
pub enum OfficialSignatureReport {
    /// Standalone XML / `.xtx` document.
    StandaloneXml {
        signatures: Vec<XmlSignatureVerification>,
    },
    /// e-Gov application or issued-document ZIP (including nested ZIPs & detached references).
    EgovZip(EgovZipVerification),
}

impl OfficialSignatureReport {
    /// Total number of `<Signature>` elements found across the document or archive.
    pub fn signature_count(&self) -> usize {
        match self {
            Self::StandaloneXml { signatures } => signatures.len(),
            Self::EgovZip(zip) => zip.sources.iter().map(|s| s.signatures.len()).sum(),
        }
    }

    /// Whether every discovered signature matches its SignatureValue and direct reference digests.
    pub fn all_integrity_match(&self) -> bool {
        match self {
            Self::StandaloneXml { signatures } => {
                !signatures.is_empty() && signatures.iter().all(XmlSignatureVerification::integrity_matches)
            }
            Self::EgovZip(zip) => zip.integrity_matches(),
        }
    }

    /// Whether any signature or reference reported a cryptographic mismatch.
    pub fn any_mismatch(&self) -> bool {
        let check_sig = |sig: &XmlSignatureVerification| {
            matches!(sig.signature_value, SignatureCheck::Mismatch)
                || sig
                    .references
                    .iter()
                    .any(|r| matches!(r.digest, SignatureCheck::Mismatch))
                || sig
                    .timestamps
                    .iter()
                    .any(|ts| matches!(ts.check, SignatureCheck::Mismatch))
        };
        match self {
            Self::StandaloneXml { signatures } => signatures.iter().any(check_sig),
            Self::EgovZip(zip) => zip
                .sources
                .iter()
                .flat_map(|s| &s.signatures)
                .any(check_sig),
        }
    }

    /// Total number of verified RFC 3161 XAdES timestamps across all signatures.
    pub fn timestamp_count(&self) -> usize {
        match self {
            Self::StandaloneXml { signatures } => {
                signatures.iter().map(|s| s.timestamps.len()).sum()
            }
            Self::EgovZip(zip) => zip
                .sources
                .iter()
                .flat_map(|s| &s.signatures)
                .map(|s| s.timestamps.len())
                .sum(),
        }
    }
}

/// Fast bounded check for whether `bytes` is an XML document or e-Gov ZIP carrying XMLDSig signatures.
pub fn has_xml_or_egov_signatures(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    if bytes.starts_with(b"PK\x03\x04") {
        if bytes.len() > MAX_SNIFF_ZIP_BYTES {
            return false;
        }
        // Exclude OOXML / ODF / EPUB / KML packages which have their own signature or container layers.
        let Ok(archive) = Archive::new(bytes) else {
            return false;
        };
        let names = archive.names();
        if names.iter().any(|n| {
            n.eq_ignore_ascii_case("[Content_Types].xml")
                || n.eq_ignore_ascii_case("mimetype")
        }) {
            return false;
        }
        for name in names.into_iter().take(128) {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".xml") || lower.ends_with(".xtx") {
                if let Ok(Some(entry)) = archive.read(&name)
                    && xml_bytes_contain_signature(&entry)
                {
                    return true;
                }
            } else if lower.ends_with(".zip")
                && let Ok(Some(nested)) = archive.read(&name)
                && nested.starts_with(b"PK\x03\x04")
                && let Ok(inner) = Archive::new(&nested)
            {
                for inner_name in inner.names().into_iter().take(64) {
                    let il = inner_name.to_ascii_lowercase();
                    if (il.ends_with(".xml") || il.ends_with(".xtx"))
                        && let Ok(Some(entry)) = inner.read(&inner_name)
                        && xml_bytes_contain_signature(&entry)
                    {
                        return true;
                    }
                }
            }
        }
        return false;
    }
    xml_bytes_contain_signature(bytes)
}

fn xml_bytes_contain_signature(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > MAX_SNIFF_XML_BYTES || !looks_like_xml(bytes) {
        return false;
    }
    // Fast check: scan decoded text for XMLDSig namespace or <Signature / :Signature element.
    let text = if bytes.len() <= 256 * 1024 {
        decode_xml_bytes(bytes)
    } else {
        // Signatures are commonly near the end of large XML documents; check both head & tail if UTF-8,
        // otherwise decode bounded text.
        if let Ok(s) = std::str::from_utf8(bytes) {
            return s.contains("http://www.w3.org/2000/09/xmldsig#")
                || s.contains("<Signature")
                || s.contains(":Signature");
        }
        decode_xml_bytes(bytes)
    };
    text.contains("http://www.w3.org/2000/09/xmldsig#")
        || text.contains("<Signature")
        || text.contains(":Signature")
}

/// Verify signatures, detached ZIP file coverage, RFC 3161 timestamps, and
/// optional offline certificate paths for standalone XML or e-Gov ZIP bytes.
pub fn verify_official_document_signatures(
    bytes: &[u8],
    policy: &OfflineTrustPolicy,
    now_unix_seconds: u64,
) -> Result<OfficialSignatureReport, String> {
    let (signer_validator, tsa_validator) = if let Some(opts) = policy.to_gov_xml_options(now_unix_seconds) {
        let signer = CertificateValidator::new(&opts)
            .map_err(|e| format!("署名者証明書検証の初期化に失敗しました: {e}"))?;
        let tsa = TimestampValidator::new(&opts).ok();
        (Some(signer), tsa)
    } else {
        (None, None)
    };

    let validation = SignatureValidation {
        signer: signer_validator.as_ref(),
        tsa: tsa_validator.as_ref(),
    };

    if bytes.starts_with(b"PK\x03\x04") {
        let zip = verify_egov_zip_with_policy(bytes, validation)
            .map_err(|e| format!("e-Gov ZIP の電子署名検証に失敗しました: {e}"))?;
        Ok(OfficialSignatureReport::EgovZip(zip))
    } else {
        let signatures = verify_xml_signatures_with_policy(bytes, validation)
            .map_err(|e| format!("XML の電子署名検証に失敗しました: {e}"))?;
        Ok(OfficialSignatureReport::StandaloneXml { signatures })
    }
}

/// Extract embedded `<X509Certificate>` DER artifacts from a standalone XML or e-Gov ZIP
/// so `ibis-office-shell` can open them in the `sorane-pki` structured certificate viewer.
pub fn extract_embedded_xml_certificates(bytes: &[u8]) -> Vec<crate::pki::Artifact> {
    let mut artifacts = Vec::new();
    if bytes.starts_with(b"PK\x03\x04") {
        if bytes.len() > MAX_SNIFF_ZIP_BYTES {
            return artifacts;
        }
        let Ok(archive) = Archive::new(bytes) else {
            return artifacts;
        };
        let mut names = archive.names();
        names.sort();
        for name in names.into_iter().take(128) {
            if artifacts.len() >= MAX_EXTRACTED_CERTS_TOTAL {
                break;
            }
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".xml") || lower.ends_with(".xtx") {
                if let Ok(Some(entry)) = archive.read(&name) {
                    collect_xml_certs(&name, &entry, &mut artifacts);
                }
            } else if lower.ends_with(".zip")
                && let Ok(Some(nested)) = archive.read(&name)
                && nested.starts_with(b"PK\x03\x04")
                && let Ok(inner) = Archive::new(&nested)
            {
                let mut inner_names = inner.names();
                inner_names.sort();
                for inner_name in inner_names.into_iter().take(64) {
                    if artifacts.len() >= MAX_EXTRACTED_CERTS_TOTAL {
                        break;
                    }
                    let il = inner_name.to_ascii_lowercase();
                    if (il.ends_with(".xml") || il.ends_with(".xtx"))
                        && let Ok(Some(entry)) = inner.read(&inner_name)
                    {
                        let label = format!("{name}/{inner_name}");
                        collect_xml_certs(&label, &entry, &mut artifacts);
                    }
                }
            }
        }
    } else {
        collect_xml_certs("XML", bytes, &mut artifacts);
    }
    artifacts
}

fn collect_xml_certs(source_label: &str, bytes: &[u8], out: &mut Vec<crate::pki::Artifact>) {
    if bytes.is_empty() || bytes.len() > MAX_SNIFF_XML_BYTES || !looks_like_xml(bytes) {
        return;
    }
    let text = decode_xml_bytes(bytes);
    let Ok(doc) = parse_xml_bounded(&text, source_label, DEFAULT_MAX_XML_BYTES, DEFAULT_MAX_XML_NODES)
    else {
        return;
    };
    let mut cert_idx = 0usize;
    for node in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "X509Certificate")
    {
        if out.len() >= MAX_EXTRACTED_CERTS_TOTAL {
            break;
        }
        let Some(raw_text) = node.text() else {
            continue;
        };
        let b64: String = raw_text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        let Ok(der) = base64::engine::general_purpose::STANDARD.decode(b64.as_bytes()) else {
            continue;
        };
        if der.is_empty() || der.len() > 256 * 1024 {
            continue;
        }
        if out.iter().any(|existing| existing.bytes == der) {
            continue;
        }
        cert_idx += 1;
        out.push(crate::pki::Artifact {
            source: format!("{source_label} · 証明書 #{cert_idx}"),
            name: "certificate.cer",
            bytes: der,
            zero_padded: false,
        });
    }
}

fn format_check_ja(check: &SignatureCheck) -> String {
    match check {
        SignatureCheck::Match => "一致".to_owned(),
        SignatureCheck::Mismatch => "不一致（改ざん・破損の可能性）".to_owned(),
        SignatureCheck::Unsupported(why) => format!("未対応 ({why})"),
        SignatureCheck::Unavailable(why) => format!("検証不可 ({why})"),
        _ => "不明な検証結果".to_owned(),
    }
}

fn format_trust_ja(trust: SignerTrust, path: Option<&CertificatePathReport>) -> String {
    let base = match trust {
        SignerTrust::NotEvaluated => "未評価（トラストアンカー未指定）",
        SignerTrust::PathValidated => "検証成功（指定ルートCAまで到達）",
        SignerTrust::Rejected => "拒否（失効・期限外・または方針不適合）",
        SignerTrust::Indeterminate => "判定保留（ルート未到達または失効情報不足）",
        _ => "不明（未対応の信頼状態）",
    };
    if let Some(p) = path {
        let rev = match p.revocation {
            RevocationStatus::NotChecked => "失効確認: 未実施",
            RevocationStatus::Good => "失効確認: 有効 (Good)",
            RevocationStatus::Revoked => "失効確認: 失効済み (Revoked)",
            RevocationStatus::Unknown => "失効確認: 不明 (Unknown)",
            _ => "失効確認: 不明（未対応状態）",
        };
        if let Some(reason) = p.reason.as_deref() {
            format!("{base} / {rev}（{reason}）")
        } else {
            format!("{base} / {rev}")
        }
    } else {
        base.to_owned()
    }
}

fn format_unix_utc(secs: u64) -> String {
    // Pure civil-from-days UTC formatter (Howard Hinnant algorithm, zero external time crate needed).
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

fn format_timestamp_line(index: usize, ts: &TimestampEvidence) -> String {
    let status = format_check_ja(&ts.check);
    let time_part = match (ts.generation_time_unix_seconds, ts.trusted_interval()) {
        (Some(t), Some((lo, hi))) => {
            if lo == hi {
                format!("生成時刻: {}（TSA検証済み）", format_unix_utc(t))
            } else {
                format!(
                    "生成時刻: {}（認証区間 {}〜{}）",
                    format_unix_utc(t),
                    format_unix_utc(lo),
                    format_unix_utc(hi)
                )
            }
        }
        (Some(t), None) => format!("生成時刻: {}", format_unix_utc(t)),
        (None, _) => "生成時刻: なし".to_owned(),
    };
    let tsa_trust = ts
        .certificate_path
        .as_ref()
        .map(|p| {
            let st = match p.status {
                CertificatePathStatus::Validated => "TSAパス一致",
                CertificatePathStatus::Rejected => "TSAパス拒否",
                CertificatePathStatus::Indeterminate => "TSAパス保留",
                _ => "TSAパス不明",
            };
            format!(" / {st}")
        })
        .unwrap_or_default();
    format!("　タイムスタンプ #{index}（RFC 3161）：{status} / {time_part}{tsa_trust}")
}

fn format_xades_ltv_ja(ltv: &XadesLtvInfo) -> String {
    let mut details = Vec::new();
    if ltv.certificate_values_count > 0 {
        details.push(format!("埋込証明書 {}件", ltv.certificate_values_count));
    }
    if ltv.crl_values_count > 0 {
        details.push(format!("CRL {}件", ltv.crl_values_count));
    }
    if ltv.ocsp_values_count > 0 {
        details.push(format!("OCSP {}件", ltv.ocsp_values_count));
    }
    if ltv.archive_timestamps_count > 0 {
        details.push(format!("保管タイムスタンプ {}件", ltv.archive_timestamps_count));
    }
    if details.is_empty() {
        ltv.profile.clone()
    } else {
        format!("{}（{}）", ltv.profile, details.join(" / "))
    }
}

fn append_sig_lines(lines: &mut Vec<String>, source_label: &str, idx: usize, sig: &XmlSignatureVerification) {
    let overall = if sig.integrity_matches() {
        "整合性一致"
    } else if matches!(sig.signature_value, SignatureCheck::Mismatch)
        || sig
            .references
            .iter()
            .any(|r| matches!(r.digest, SignatureCheck::Mismatch))
    {
        "不一致あり"
    } else {
        "要確認"
    };
    let id_suffix = sig
        .id
        .as_deref()
        .map(|id| format!(" ({id})"))
        .unwrap_or_default();
    lines.push(format!(
        "署名 {}{id_suffix}（{source_label}）：{overall}",
        idx + 1
    ));
    if let Some(cert) = sig
        .embedded_certificates
        .iter()
        .find(|c| c.matching_key)
        .or_else(|| sig.embedded_certificates.first())
    {
        let cn = cert
            .identity
            .subject_cn
            .as_deref()
            .or(cert.identity.subject.as_deref())
            .unwrap_or("(不明)");
        let ca = cert
            .identity
            .authority_hint
            .as_deref()
            .map(|a| format!(" [{a}]"))
            .unwrap_or_default();
        lines.push(format!("　署名者：{cn}{ca}"));
        if let Some(issuer) = cert.identity.issuer.as_deref() {
            lines.push(format!("　発行者：{issuer}"));
        }
        if let (Some(nb), Some(na)) = (
            cert.identity.not_before.as_deref(),
            cert.identity.not_after.as_deref(),
        ) {
            lines.push(format!("　有効期間：{nb} 〜 {na}"));
        }
    }
    lines.push(format!("　署名値：{}", format_check_ja(&sig.signature_value)));
    if let Some(binding) = &sig.xades_signer_certificate {
        lines.push(format!(
            "　XAdES 署名証明書照合 (SigningCertificateV2)：{}",
            format_check_ja(binding)
        ));
    }
    if let Some(ltv) = &sig.xades_ltv {
        lines.push(format!("　XAdES プロファイル：{}", format_xades_ltv_ja(ltv)));
    }
    let matched = sig
        .references
        .iter()
        .filter(|r| matches!(r.digest, SignatureCheck::Match))
        .count();
    lines.push(format!(
        "　参照ダイジェスト：{} 件中 {} 件が一致",
        sig.references.len(),
        matched
    ));
    for r in sig.references.iter().take(6) {
        let uri = r.uri.as_deref().filter(|u| !u.is_empty()).unwrap_or("(文書全体)");
        lines.push(format!("　　・{uri}：{}", format_check_ja(&r.digest)));
    }
    if sig.references.len() > 6 {
        lines.push(format!("　　・ほか {} 件", sig.references.len() - 6));
    }
    lines.push(format!(
        "　証明書パス検証：{}",
        format_trust_ja(sig.signer_trust, sig.certificate_path.as_ref())
    ));
    for (ti, ts) in sig.timestamps.iter().enumerate() {
        lines.push(format_timestamp_line(ti + 1, ts));
    }
    if let Some(hist) = &sig.historical_certificate_path {
        let hist_status = match hist.status {
            CertificatePathStatus::Validated => "有効（タイムスタンプ時刻基準）",
            CertificatePathStatus::Rejected => "拒否（タイムスタンプ時刻基準）",
            CertificatePathStatus::Indeterminate => "保留（タイムスタンプ時刻基準）",
            _ => "不明（タイムスタンプ時刻基準）",
        };
        lines.push(format!(
            "　タイムスタンプ時刻での証明書評価：{}（評価時刻: {}）",
            hist_status,
            format_unix_utc(hist.verification_time_unix_seconds)
        ));
    }
}

/// Build a deterministic offline LTV (long-term validation) upgrade request manifest
/// for an official XML document via `sorane_xml::build_ltv_upgrade_request`.
pub fn build_official_ltv_upgrade_request(
    bytes: &[u8],
) -> Result<sorane_xml::LtvUpgradeRequest, crate::Error> {
    sorane_xml::build_ltv_upgrade_request(bytes).map_err(|e| crate::Error::new(e.to_string()))
}

/// Analyze Ideographic Variation Sequences (IVS) and special characters in an official
/// XML document via `sorane_xml::analyze_ivs_xml`.
pub fn analyze_official_xml_ivs(bytes: &[u8]) -> Result<sorane_xml::IvsAnalysis, crate::Error> {
    sorane_xml::analyze_ivs_xml(bytes).map_err(|e| crate::Error::new(e.to_string()))
}

/// Format a human-readable Japanese report for the Shell signature inspection dialog.
pub fn format_official_signature_report_text(
    report: &OfficialSignatureReport,
    policy: &OfflineTrustPolicy,
) -> String {
    let mut lines = Vec::new();
    lines.push(format!("オフライン信頼検証設定：{}", policy.describe_ja()));
    lines.push(String::new());

    match report {
        OfficialSignatureReport::StandaloneXml { signatures } => {
            if signatures.is_empty() {
                lines.push("この XML ファイルに電子署名はありません。".to_owned());
            } else {
                for (i, sig) in signatures.iter().enumerate() {
                    append_sig_lines(&mut lines, "XML", i, sig);
                }
            }
        }
        OfficialSignatureReport::EgovZip(zip) => {
            let total_sigs: usize = zip.sources.iter().map(|s| s.signatures.len()).sum();
            lines.push(format!(
                "e-Gov パッケージ署名カバレッジ：署名対象 {} 件 / 未カバー {} 件（署名数 {} 件）",
                zip.covered_entries.len(),
                zip.uncovered_entries.len(),
                total_sigs
            ));
            if !zip.covered_entries.is_empty() {
                let preview: Vec<&str> = zip.covered_entries.iter().take(6).map(String::as_str).collect();
                lines.push(format!("　署名で保護されたエントリ：{}", preview.join(", ")));
            }
            if !zip.uncovered_entries.is_empty() {
                let preview: Vec<&str> = zip.uncovered_entries.iter().take(6).map(String::as_str).collect();
                lines.push(format!("　署名の対象外エントリ：{}", preview.join(", ")));
            }
            lines.push(String::new());
            let mut global_idx = 0usize;
            for EgovSignatureSource {
                name,
                issued_document,
                signatures,
            } in &zip.sources
            {
                let label = if *issued_document {
                    format!("{name} [発行公文書]")
                } else {
                    name.clone()
                };
                for sig in signatures {
                    append_sig_lines(&mut lines, &label, global_idx, sig);
                    global_idx += 1;
                }
            }
            if global_idx == 0 {
                lines.push("この ZIP 内の構成 XML に電子署名はありません。".to_owned());
            }
        }
    }

    lines.push(String::new());
    lines.push(
        "※ オフライン検証では、外部ネットワークへ CRL/OCSP を自動取得しません。下のボタンから公文書ルート（GPKI/LGPKI）や任意の証明書・CRL・OCSP 応答を指定して再検証できます。"
            .to_owned(),
    );
    lines.join("\n")
}

/// Append a Markdown summary section of `OfficialSignatureReport` (for `egov.rs` ZIP / XML reports).
pub fn append_official_signature_markdown(md: &mut String, report: &OfficialSignatureReport) {
    match report {
        OfficialSignatureReport::EgovZip(zip) => {
            let total_sigs: usize = zip.sources.iter().map(|s| s.signatures.len()).sum();
            if total_sigs == 0 && zip.covered_entries.is_empty() {
                return;
            }
            md.push_str("\n## e-Gov パッケージ電子署名・タイムスタンプ検証 (sorane-xml)\n\n");
            md.push_str("| 項目 | 結果 |\n| --- | --- |\n");
            let overall = if zip.integrity_matches() {
                "**整合性一致**"
            } else {
                "**要確認 / 不一致あり**"
            };
            let _ = writeln!(md, "| パッケージ署名整合性 | {overall} |");
            let _ = writeln!(md, "| 検出署名数 | {total_sigs} 件 |");
            let _ = writeln!(md, "| 署名対象エントリ数 | {} 件 |", zip.covered_entries.len());
            let _ = writeln!(md, "| 対象外エントリ数 | {} 件 |", zip.uncovered_entries.len());
            if !zip.covered_entries.is_empty() {
                let list = zip
                    .covered_entries
                    .iter()
                    .take(10)
                    .map(|s| format!("`{}`", escape_md_cell(s)))
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(md, "| 保護エントリ | {list} |");
            }
            for src in &zip.sources {
                for (i, sig) in src.signatures.iter().enumerate() {
                    let ltv_part = sig
                        .xades_ltv
                        .as_ref()
                        .map(|ltv| format!(" / XAdES: {}", format_xades_ltv_ja(ltv)))
                        .unwrap_or_default();
                    let _ = writeln!(
                        md,
                        "| `{}` 署名 #{} | 署名値: {} / 参照一致: {}/{} / タイムスタンプ: {} 件{} |",
                        escape_md_cell(&src.name),
                        i + 1,
                        format_check_ja(&sig.signature_value),
                        sig.references
                            .iter()
                            .filter(|r| matches!(r.digest, SignatureCheck::Match))
                            .count(),
                        sig.references.len(),
                        sig.timestamps.len(),
                        escape_md_cell(&ltv_part)
                    );
                }
            }
        }
        OfficialSignatureReport::StandaloneXml { signatures } => {
            if signatures.is_empty() {
                return;
            }
            let ts_count: usize = signatures.iter().map(|s| s.timestamps.len()).sum();
            if ts_count == 0
                && signatures
                    .iter()
                    .all(|s| s.xades_signer_certificate.is_none() && s.xades_ltv.is_none())
            {
                return;
            }
            md.push_str("\n### XAdES タイムスタンプ・証明書バインディング検証\n\n");
            md.push_str(
                "| 署名 | SigningCertificateV2 | RFC 3161 タイムスタンプ | XAdES LTV |\n| --- | --- | --- | --- |\n",
            );
            for (i, sig) in signatures.iter().enumerate() {
                let bind = sig
                    .xades_signer_certificate
                    .as_ref()
                    .map(format_check_ja)
                    .unwrap_or_else(|| "-".to_owned());
                let ts_desc = if sig.timestamps.is_empty() {
                    "-".to_owned()
                } else {
                    sig.timestamps
                        .iter()
                        .map(|ts| {
                            let st = format_check_ja(&ts.check);
                            match ts.generation_time_unix_seconds {
                                Some(t) => format!("{st} ({})", format_unix_utc(t)),
                                None => st,
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("; ")
                };
                let ltv_desc = sig
                    .xades_ltv
                    .as_ref()
                    .map(format_xades_ltv_ja)
                    .unwrap_or_else(|| "-".to_owned());
                let _ = writeln!(
                    md,
                    "| 署名 #{} | {} | {} | {} |",
                    i + 1,
                    escape_md_cell(&bind),
                    escape_md_cell(&ts_desc),
                    escape_md_cell(&ltv_desc)
                );
            }
        }
    }
}

/// Quick helper used by `egov.rs` / `sorane_mark_bridge.rs` to inspect XML bytes without throwing.
pub fn sniff_is_xml_like(bytes: &[u8]) -> bool {
    !xml_sniff_head(bytes, 512).trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_trust_policy_tracks_gpki_toggle_and_custom_files() {
        let mut policy = OfflineTrustPolicy::default();
        assert!(!policy.has_trust_anchors());
        assert!(!policy.has_custom_inputs());

        policy.use_jp_public_anchors = true;
        assert!(policy.has_trust_anchors());
        assert_eq!(policy.effective_trust_anchors().len(), 5);
        assert!(policy.describe_ja().contains("GPKI/LGPKI"));
        let gov_opts = policy.to_gov_xml_options(1_766_361_600).unwrap();
        assert_eq!(gov_opts.trust_anchors.len(), 5);
        assert_eq!(gov_opts.intermediates.len(), 2);

        let crl_der = vec![0x30, 0x03, 0x02, 0x01, 0x01];
        let summary = policy.add_file("issuer.crl", &crl_der).unwrap();
        assert_eq!(summary.crls, 1);
        assert!(policy.has_custom_inputs());
        assert!(policy.describe_ja().contains("CRL 1件"));

        policy.clear_custom();
        assert!(!policy.has_custom_inputs());
        assert!(policy.use_jp_public_anchors);
    }

    #[test]
    fn detects_and_reports_egov_zip_and_standalone_xml_signatures() {
        let unsigned_xml = br#"<?xml version="1.0" encoding="UTF-8"?><DATA><A>1</A></DATA>"#;
        assert!(!has_xml_or_egov_signatures(unsigned_xml));

        let signed_stub = br#"<?xml version="1.0" encoding="UTF-8"?>
<Root xmlns:ds="http://www.w3.org/2000/09/xmldsig#">
  <Body>hello</Body>
  <ds:Signature Id="Sig1">
    <ds:SignedInfo>
      <ds:CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/>
      <ds:SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"/>
      <ds:Reference URI=""><ds:DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><ds:DigestValue>AAAA</ds:DigestValue></ds:Reference>
    </ds:SignedInfo>
    <ds:SignatureValue>BBBB</ds:SignatureValue>
  </ds:Signature>
</Root>"#;
        assert!(has_xml_or_egov_signatures(signed_stub));

        let policy = OfflineTrustPolicy::default();
        let report = verify_official_document_signatures(signed_stub, &policy, 1_766_361_600)
            .expect("standalone verification runs");
        assert_eq!(report.signature_count(), 1);
        let text = format_official_signature_report_text(&report, &policy);
        assert!(text.contains("Sig1"), "{text}");
        assert!(text.contains("署名値："), "{text}");
    }

    #[test]
    fn reports_xades_ltv_profile_and_embedded_validation_counts() {
        let xades_ltv_xml = br##"<?xml version="1.0" encoding="UTF-8"?>
<Root xmlns:ds="http://www.w3.org/2000/09/xmldsig#" xmlns:xades="http://uri.etsi.org/01903/v1.3.2#">
  <Body>hello</Body>
  <ds:Signature Id="SigLtv">
    <ds:SignedInfo>
      <ds:CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/>
      <ds:SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"/>
      <ds:Reference URI=""><ds:DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><ds:DigestValue>AAAA</ds:DigestValue></ds:Reference>
    </ds:SignedInfo>
    <ds:SignatureValue>BBBB</ds:SignatureValue>
    <ds:Object>
      <xades:QualifyingProperties Target="#SigLtv">
        <xades:UnsignedProperties>
          <xades:UnsignedSignatureProperties>
            <xades:CertificateValues>
              <xades:EncapsulatedX509Certificate>AAAA</xades:EncapsulatedX509Certificate>
            </xades:CertificateValues>
            <xades:RevocationValues>
              <xades:CRLValues>
                <xades:EncapsulatedCRLValue>BBBB</xades:EncapsulatedCRLValue>
              </xades:CRLValues>
            </xades:RevocationValues>
            <xades:ArchiveTimeStamp>
              <xades:EncapsulatedTimeStamp>CCCC</xades:EncapsulatedTimeStamp>
            </xades:ArchiveTimeStamp>
          </xades:UnsignedSignatureProperties>
        </xades:UnsignedProperties>
      </xades:QualifyingProperties>
    </ds:Object>
  </ds:Signature>
</Root>"##;

        let policy = OfflineTrustPolicy::default();
        let report = verify_official_document_signatures(xades_ltv_xml, &policy, 1_766_361_600)
            .expect("XAdES-LTV verification runs");
        let text = format_official_signature_report_text(&report, &policy);
        let mut md = String::new();
        append_official_signature_markdown(&mut md, &report);

        for expected in ["XAdES-A", "埋込証明書 1件", "CRL 1件", "保管タイムスタンプ 1件"] {
            assert!(text.contains(expected), "missing {expected} in text:\n{text}");
            assert!(md.contains(expected), "missing {expected} in md:\n{md}");
        }
    }

    #[test]
    fn formats_unix_utc_correctly() {
        assert_eq!(format_unix_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_unix_utc(1_766_361_600), "2025-12-22T00:00:00Z");
    }

    #[test]
    fn builds_ltv_upgrade_request_and_analyzes_ivs() {
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Notice><Name>葛\u{E0100}飾区</Name></Notice>"
            .as_bytes();
        let ltv = build_official_ltv_upgrade_request(xml).expect("ltv upgrade request");
        assert_eq!(ltv.document_sha256.len(), 64);

        let ivs = analyze_official_xml_ivs(xml).expect("ivs analysis");
        assert!(ivs.total_occurrences >= 1, "{ivs:?}");
    }
}
