// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/235)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! PDF digital signature field inspection, `/ByteRange` revision verification,
//! and digest computation.

use sha2::{Digest, Sha256};

pub use crate::signature_evidence::{CertificateTrust, DssSummary, Evidence, RevocationStatus};
use crate::signature_evidence::{ValidationPolicy, read_dss};
pub use crate::signature_timestamp::{TimestampEvidence, TimestampStatus};

use crate::container::PdfContainer;
use crate::cos::{CosDict, CosObj, ObjectId, parse_signature_object};
pub use crate::signature_cms::{CmsInspection, CmsSigner, CmsSignerStatus};
use crate::xref::XrefEntry;
use crate::{Error, Result};

/// PDF `/SubFilter` values for digital signatures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubFilter {
    AdbePkcs7Detached,
    AdbePkcs7Sha1,
    EtsiCadesDetached,
    EtsiRfc3161,
    Other(String),
}

impl SubFilter {
    fn from_name(bytes: &[u8]) -> Self {
        match bytes {
            b"adbe.pkcs7.detached" => Self::AdbePkcs7Detached,
            b"adbe.pkcs7.sha1" => Self::AdbePkcs7Sha1,
            b"ETSI.CAdES.detached" => Self::EtsiCadesDetached,
            b"ETSI.RFC3161" => Self::EtsiRfc3161,
            other => Self::Other(String::from_utf8_lossy(other).into_owned()),
        }
    }
}

/// Structural integrity of a signature's `/ByteRange` against the PDF's revision history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ByteRangeStatus {
    /// Covers the entire PDF file up to the final `%%EOF`.
    CoversWholeFile,
    /// Covers revision `rev` cleanly, followed by incremental updates touching `changed_objects`.
    CoversRevisionWithSubsequentUpdates {
        revision: usize,
        changed_objects: Vec<u32>,
    },
    /// ByteRange is malformed, out of bounds, or does not align with any revision boundary.
    InvalidOrUnaligned,
}

/// Metadata extracted from a PDF signature field (`/FT /Sig`) and its `/V` dictionary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureRecord {
    pub field_obj: ObjectId,
    pub sig_obj: ObjectId,
    pub field_name: String,
    pub signer_name: Option<String>,
    pub reason: Option<String>,
    pub byte_range: [usize; 4],
    pub sub_filter: Option<SubFilter>,
    pub cms_bytes: Vec<u8>,
    pub status: ByteRangeStatus,
    pub cms: CmsInspection,
    pub document_timestamp: Option<TimestampEvidence>,
}

/// Signature and portable long-term validation evidence found in the PDF.
#[derive(Debug)]
pub struct SignatureInspection {
    pub signatures: Vec<SignatureRecord>,
    pub dss: DssSummary,
    /// Index of a trusted document timestamp covering the current DSS data.
    pub dss_timestamp: Option<usize>,
}

/// Collect all signature records reachable from `/Root -> /AcroForm -> /Fields`.
pub fn inspect_signatures(container: &mut PdfContainer) -> Result<Vec<SignatureRecord>> {
    Ok(inspect_signature_evidence(container, &[], None)?.signatures)
}

/// Read one caller-selected certificate in DER or PEM format.
pub fn trust_anchor_der(bytes: &[u8]) -> Result<Vec<u8>> {
    use x509_cert::der::{Decode, DecodePem, Encode};
    let trimmed = bytes.trim_ascii();
    let certificate = if trimmed.starts_with(b"-----BEGIN CERTIFICATE-----") {
        // Each input is a single explicit trust decision. Do not silently ignore other certificates.
        const END: &[u8] = b"-----END CERTIFICATE-----";
        if !trimmed.ends_with(END)
            || trimmed
                .windows(END.len())
                .filter(|window| *window == END)
                .count()
                != 1
        {
            return Err(Error::new("expected a single PEM certificate"));
        }
        x509_cert::Certificate::from_pem(trimmed)
    } else {
        x509_cert::Certificate::from_der(bytes)
    };
    certificate
        .and_then(|cert| cert.to_der())
        .map_err(|err| Error::new(err.to_string()))
}

/// Evaluate offline evidence at the supplied time with caller-selected DER trust anchors.
pub fn inspect_signature_evidence(
    container: &mut PdfContainer,
    trust_anchors: &[Vec<u8>],
    reference: Option<u64>,
) -> Result<SignatureInspection> {
    let dss = read_dss(container);
    let policy = ValidationPolicy {
        roots: trust_anchors,
        reference,
        dss: &dss,
    };
    let mut signatures = collect_signatures(container, &policy)?;
    if !trust_anchors.is_empty() {
        apply_document_timestamps(container, &policy, &mut signatures);
    }
    let dss_timestamp = if dss.summary.present && !dss.summary.unreadable {
        signatures
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, record)| {
                let timestamp = record.document_timestamp.as_ref()?;
                timestamp.trusted_time()?;
                let end = record.byte_range[2].checked_add(record.byte_range[3])?;
                let prefix = container.raw_bytes().get(..end)?;
                let mut signed_revision = PdfContainer::from_bytes(prefix.to_vec()).ok()?;
                (read_dss(&mut signed_revision) == dss).then_some(index)
            })
    } else {
        None
    };
    Ok(SignatureInspection {
        signatures,
        dss: dss.summary,
        dss_timestamp,
    })
}

fn apply_document_timestamps(
    container: &PdfContainer,
    policy: &ValidationPolicy<'_>,
    signatures: &mut [SignatureRecord],
) {
    let stamps: Vec<_> = signatures
        .iter()
        .filter_map(|record| {
            let time = record.document_timestamp.as_ref()?.trusted_time()?;
            Some((
                record.byte_range[2].checked_add(record.byte_range[3])?,
                time,
            ))
        })
        .collect();
    if stamps.is_empty() {
        return;
    }
    let raw = container.raw_bytes();
    for record in signatures {
        let CmsInspection::Signers(signers) = &record.cms else {
            continue;
        };
        if !signers
            .iter()
            .any(|signer| signer.status == CmsSignerStatus::MatchesEmbeddedKey)
        {
            continue;
        }
        // The first pass already checked that both ranges are in bounds and mapped
        // to this signature dictionary in its signed revision.
        let [_, first, start, length] = record.byte_range;
        let end = start + length;
        let time = stamps
            .iter()
            .filter(|(covered, _)| *covered > end)
            .map(|(_, time)| *time)
            .min();
        let Some(time) = time else { continue };
        if signers.iter().all(|signer| {
            signer
                .timestamp
                .as_ref()
                .and_then(TimestampEvidence::trusted_time)
                .is_some_and(|signed_time| signed_time <= time)
        }) {
            continue;
        }
        record.cms = crate::signature_cms::inspect(
            &record.cms_bytes,
            [&raw[..first], &raw[start..end]],
            policy,
            Some(time),
            record.sub_filter == Some(SubFilter::EtsiCadesDetached),
        );
    }
}

fn collect_signatures(
    container: &mut PdfContainer,
    policy: &ValidationPolicy<'_>,
) -> Result<Vec<SignatureRecord>> {
    let (_, catalog) = container.catalog()?;
    let Some(acro_obj) = catalog.get(b"AcroForm").cloned() else {
        return Ok(Vec::new());
    };
    let acro_resolved = container.deref(&acro_obj)?;
    let Some(acro_dict) = acro_resolved.as_dict() else {
        return Ok(Vec::new());
    };
    let Some(fields) = acro_dict.get_array(b"Fields").map(|a| a.to_vec()) else {
        return Ok(Vec::new());
    };

    let mut out = Vec::new();
    let mut visited = std::collections::HashSet::new();
    for field_ref in fields {
        if let Some(field_id) = field_ref.as_ref() {
            collect_field_signatures(container, field_id, "", &mut out, policy, &mut visited, 0)?;
        }
    }
    Ok(out)
}

fn collect_field_signatures(
    container: &mut PdfContainer,
    field_id: ObjectId,
    parent_name: &str,
    out: &mut Vec<SignatureRecord>,
    policy: &ValidationPolicy<'_>,
    visited: &mut std::collections::HashSet<ObjectId>,
    depth: usize,
) -> Result<()> {
    if depth > crate::cos::MAX_OBJECT_DEPTH || !visited.insert(field_id) {
        return Ok(());
    }
    let field_obj = container.resolve(field_id)?;
    let Some(dict) = field_obj.as_dict().cloned() else {
        return Ok(());
    };

    let local_name = match dict.get(b"T") {
        Some(CosObj::Str(s)) => s.to_text_lossy(),
        _ => String::new(),
    };
    let full_name = match (parent_name.is_empty(), local_name.is_empty()) {
        (true, _) => local_name,
        (false, true) => parent_name.to_string(),
        (false, false) => format!("{parent_name}.{local_name}"),
    };

    if dict.get_name(b"FT") == Some(b"Sig")
        && let Some(sig_id) = dict.get_ref(b"V")
        && let Ok(sig_val) = container.resolve(sig_id)
        && let Some(sig_dict) = sig_val.as_dict()
        && let Some(rec) = parse_sig_dict(container, field_id, sig_id, &full_name, sig_dict, policy)
    {
        out.push(rec);
    }

    if let Some(kids) = dict.get_array(b"Kids").map(|k| k.to_vec()) {
        for kid in kids {
            if let Some(kid_id) = kid.as_ref() {
                collect_field_signatures(
                    container,
                    kid_id,
                    &full_name,
                    out,
                    policy,
                    visited,
                    depth + 1,
                )?;
            }
        }
    }
    Ok(())
}

fn parse_sig_dict(
    container: &PdfContainer,
    field_obj: ObjectId,
    sig_obj: ObjectId,
    field_name: &str,
    sig_dict: &CosDict,
    policy: &ValidationPolicy<'_>,
) -> Option<SignatureRecord> {
    let br_arr = sig_dict.get_array(b"ByteRange")?;
    if br_arr.len() != 4 {
        return None;
    }
    let byte_range = [
        usize::try_from(br_arr[0].as_int()?).unwrap_or(usize::MAX),
        usize::try_from(br_arr[1].as_int()?).unwrap_or(usize::MAX),
        usize::try_from(br_arr[2].as_int()?).unwrap_or(usize::MAX),
        usize::try_from(br_arr[3].as_int()?).unwrap_or(usize::MAX),
    ];
    let cms_bytes = match sig_dict.get(b"Contents") {
        Some(CosObj::Str(s)) => s.as_bytes().to_vec(),
        _ => Vec::new(),
    };
    let sub_filter = sig_dict.get_name(b"SubFilter").map(SubFilter::from_name);
    let signer_name = match sig_dict.get(b"Name") {
        Some(CosObj::Str(s)) => Some(s.to_text_lossy()),
        _ => None,
    };
    let reason = match sig_dict.get(b"Reason") {
        Some(CosObj::Str(s)) => Some(s.to_text_lossy()),
        _ => None,
    };

    let status = evaluate_byte_range(container, byte_range);
    let mut cms = CmsInspection::Unsupported;
    let mut document_timestamp = None;
    if let Some(
        filter @ (SubFilter::AdbePkcs7Detached
        | SubFilter::EtsiCadesDetached
        | SubFilter::EtsiRfc3161),
    ) = &sub_filter
    {
        match signed_slices(container, sig_obj, sig_dict, byte_range, &status) {
            Err(status) => cms = status,
            Ok(content) if *filter == SubFilter::EtsiRfc3161 => {
                if sig_dict.get_name(b"Type") == Some(b"DocTimeStamp") {
                    document_timestamp = Some(crate::signature_timestamp::inspect(
                        &cms_bytes, content, true, policy,
                    ));
                } else {
                    cms = CmsInspection::Malformed;
                }
            }
            Ok(content) => {
                cms = crate::signature_cms::inspect(
                    &cms_bytes,
                    content,
                    policy,
                    None,
                    *filter == SubFilter::EtsiCadesDetached,
                );
            }
        }
    }

    Some(SignatureRecord {
        field_obj,
        sig_obj,
        field_name: field_name.to_string(),
        signer_name,
        reason,
        byte_range,
        sub_filter,
        cms_bytes,
        status,
        cms,
        document_timestamp,
    })
}

fn signed_slices<'a>(
    container: &'a PdfContainer,
    sig_id: ObjectId,
    sig_dict: &CosDict,
    [_, len1, off2, len2]: [usize; 4],
    status: &ByteRangeStatus,
) -> std::result::Result<[&'a [u8]; 2], CmsInspection> {
    if container.is_encrypted() {
        return Err(CmsInspection::Unsupported);
    }
    let revision = match status {
        ByteRangeStatus::CoversWholeFile => container.latest_revision_index(),
        ByteRangeStatus::CoversRevisionWithSubsequentUpdates { revision, .. } => *revision,
        ByteRangeStatus::InvalidOrUnaligned => return Err(CmsInspection::InvalidByteRange),
    };
    let entry = container.revisions()[..=revision]
        .iter()
        .rev()
        .find_map(|revision| revision.entries.get(&sig_id.num));
    let Some(XrefEntry::InUse { offset, generation }) = entry else {
        return Err(CmsInspection::InvalidByteRange);
    };
    let raw = container.raw_bytes();
    let end = off2 + len2; // validated by evaluate_byte_range
    let Ok((id, object, Some(span))) = parse_signature_object(&raw[..end], *offset) else {
        return Err(CmsInspection::InvalidByteRange);
    };
    if *generation != sig_id.generation
        || id != sig_id
        || object.as_dict() != Some(sig_dict)
        || span != (len1..off2)
    {
        return Err(CmsInspection::InvalidByteRange);
    }
    Ok([&raw[..len1], &raw[off2..end]])
}

fn evaluate_byte_range(container: &PdfContainer, br: [usize; 4]) -> ByteRangeStatus {
    let raw_len = container.raw_bytes().len();
    let [off1, len1, off2, len2] = br;
    let Some(end1) = off1.checked_add(len1) else {
        return ByteRangeStatus::InvalidOrUnaligned;
    };
    let Some(end2) = off2.checked_add(len2) else {
        return ByteRangeStatus::InvalidOrUnaligned;
    };
    if off1 != 0 || end1 >= off2 || end2 > raw_len {
        return ByteRangeStatus::InvalidOrUnaligned;
    }

    let revs = container.revisions();
    let Some(rev_idx) = revs.iter().position(|r| r.eof_offset == end2) else {
        return ByteRangeStatus::InvalidOrUnaligned;
    };
    if rev_idx + 1 == revs.len() && end2 == raw_len {
        ByteRangeStatus::CoversWholeFile
    } else if rev_idx + 1 < revs.len() {
        ByteRangeStatus::CoversRevisionWithSubsequentUpdates {
            revision: rev_idx,
            changed_objects: container.changed_objects_after(rev_idx),
        }
    } else {
        ByteRangeStatus::InvalidOrUnaligned
    }
}

/// Compute the SHA-256 digest over the two byte ranges specified in `record.byte_range`.
pub fn compute_byte_range_sha256(
    container: &PdfContainer,
    record: &SignatureRecord,
) -> Result<[u8; 32]> {
    let raw = container.raw_bytes();
    let [off1, len1, off2, len2] = record.byte_range;
    let slice1 = raw
        .get(off1..off1.saturating_add(len1))
        .ok_or_else(|| Error::new("ByteRange part 1 out of bounds"))?;
    let slice2 = raw
        .get(off2..off2.saturating_add(len2))
        .ok_or_else(|| Error::new("ByteRange part 2 out of bounds"))?;
    let mut hasher = Sha256::new();
    hasher.update(slice1);
    hasher.update(slice2);
    Ok(hasher.finalize().into())
}
