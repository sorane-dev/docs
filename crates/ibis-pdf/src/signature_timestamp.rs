// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! RFC 3161 document and CMS signature-value timestamps.

use cms::signed_data::SignerInfo;
use sha1::{Digest, Sha1};
use x509_cert::der::asn1::{Any, ObjectIdentifier, OctetString, Uint};
use x509_cert::der::{DateTime, Decode, Encode, Sequence, Tag, Tagged};
use x509_cert::ext::Extensions;
use x509_cert::ext::pkix::{ExtendedKeyUsage, name::GeneralName};
use x509_cert::serial_number::SerialNumber;
use x509_cert::spki::AlgorithmIdentifierOwned;

use crate::signature_cms::{
    self, CmsInspection, CmsSignerStatus, ContentDigests, SHA256, attribute, null_or_absent,
};
use crate::signature_evidence::{CertificateTrust, Evidence, RevocationStatus, ValidationPolicy};

const TST_INFO: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.1.4");
const SIGNATURE_TIMESTAMP: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.2.14");
const SIGNING_CERTIFICATE: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.2.12");
const SIGNING_CERTIFICATE_V2: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.2.47");
const TIME_STAMPING: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.5.5.7.3.8");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimestampStatus {
    Matches,
    ImprintMismatch,
    SignatureMismatch,
    InvalidSigner,
    Malformed,
    Unsupported,
    Future,
}

impl TimestampStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Matches => "matches",
            Self::ImprintMismatch => "imprint_mismatch",
            Self::SignatureMismatch => "signature_mismatch",
            Self::InvalidSigner => "invalid_signer",
            Self::Malformed => "malformed",
            Self::Unsupported => "unsupported",
            Self::Future => "future",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimestampEvidence {
    pub status: TimestampStatus,
    pub generation_time: Option<String>,
    pub certificate: Evidence,
}

impl TimestampEvidence {
    pub fn trusted_time(&self) -> Option<u64> {
        (self.status == TimestampStatus::Matches
            && self.certificate.trust == CertificateTrust::Trusted
            && self.certificate.revocation == RevocationStatus::Good)
            .then_some(self.certificate.reference_unix_seconds)
            .flatten()
    }

    fn failed(status: TimestampStatus) -> Self {
        Self {
            status,
            generation_time: None,
            certificate: Evidence::default(),
        }
    }
}

#[derive(Sequence)]
struct MessageImprint {
    algorithm: AlgorithmIdentifierOwned,
    hash: OctetString,
}

#[derive(Sequence)]
struct Accuracy {
    seconds: Option<u32>,
    #[asn1(context_specific = "0", tag_mode = "IMPLICIT", optional = "true")]
    millis: Option<u16>,
    #[asn1(context_specific = "1", tag_mode = "IMPLICIT", optional = "true")]
    micros: Option<u16>,
}

#[derive(Sequence)]
struct TstInfo {
    version: u8,
    policy: ObjectIdentifier,
    imprint: MessageImprint,
    serial: Uint,
    generation_time: Any,
    accuracy: Option<Accuracy>,
    #[asn1(default = "false_value")]
    ordering: bool,
    nonce: Option<Uint>,
    #[asn1(context_specific = "0", tag_mode = "EXPLICIT", optional = "true")]
    tsa: Option<GeneralName>,
    #[asn1(context_specific = "1", tag_mode = "IMPLICIT", optional = "true")]
    extensions: Option<Extensions>,
}

fn false_value() -> bool {
    false
}

#[derive(Sequence)]
struct IssuerSerial {
    issuer: Vec<GeneralName>,
    serial: SerialNumber,
}

#[derive(Sequence)]
struct EssCertId {
    hash: OctetString,
    issuer_serial: Option<IssuerSerial>,
}

#[derive(Sequence)]
struct EssCertIdV2 {
    hash_algorithm: Option<AlgorithmIdentifierOwned>,
    hash: OctetString,
    issuer_serial: Option<IssuerSerial>,
}

#[derive(Sequence)]
struct SigningCertificate {
    certs: Vec<EssCertId>,
    policies: Option<Vec<Any>>,
}

#[derive(Sequence)]
struct SigningCertificateV2 {
    certs: Vec<EssCertIdV2>,
    policies: Option<Vec<Any>>,
}

fn matches_issuer(id: Option<&IssuerSerial>, cert: &x509_cert::Certificate) -> bool {
    id.is_none_or(|id| {
        id.serial == cert.tbs_certificate.serial_number
            && id.issuer.iter().any(|name| {
                matches!(name, GeneralName::DirectoryName(name) if name == &cert.tbs_certificate.issuer)
            })
    })
}

/// None means that the signer supplied no ESS certificate identifier.
pub(crate) fn certificate_binding(
    signer: &SignerInfo,
    cert: &x509_cert::Certificate,
) -> Result<Option<bool>, TimestampStatus> {
    let Some(attrs) = &signer.signed_attrs else {
        return Ok(None);
    };
    let v1 = attribute(attrs, SIGNING_CERTIFICATE).map_err(|_| TimestampStatus::Malformed)?;
    let v2 = attribute(attrs, SIGNING_CERTIFICATE_V2).map_err(|_| TimestampStatus::Malformed)?;
    if v1.is_none() && v2.is_none() {
        return Ok(None);
    }
    let der = cert.to_der().map_err(|_| TimestampStatus::Malformed)?;
    if let Some(value) = v1 {
        let binding = value
            .decode_as::<SigningCertificate>()
            .map_err(|_| TimestampStatus::Malformed)?;
        let id = binding.certs.first().ok_or(TimestampStatus::Malformed)?;
        if id.hash.as_bytes() != &Sha1::digest(&der)[..]
            || !matches_issuer(id.issuer_serial.as_ref(), cert)
        {
            return Ok(Some(false));
        }
    }
    if let Some(value) = v2 {
        let binding = value
            .decode_as::<SigningCertificateV2>()
            .map_err(|_| TimestampStatus::Malformed)?;
        let id = binding.certs.first().ok_or(TimestampStatus::Malformed)?;
        let oid = id.hash_algorithm.as_ref().map_or(Ok(SHA256), |alg| {
            null_or_absent(alg)
                .then_some(alg.oid)
                .ok_or(TimestampStatus::Malformed)
        })?;
        let digests = ContentDigests::new([&der, &[]]);
        let hash = digests.get(oid).ok_or(TimestampStatus::Unsupported)?;
        if id.hash.as_bytes() != hash || !matches_issuer(id.issuer_serial.as_ref(), cert) {
            return Ok(Some(false));
        }
    }
    Ok(Some(true))
}

pub(crate) fn signature_timestamp(
    signer: &SignerInfo,
    policy: &ValidationPolicy<'_>,
) -> Option<TimestampEvidence> {
    let attrs = signer.unsigned_attrs.as_ref()?;
    let mut tokens = attrs
        .iter()
        .filter(|attribute| attribute.oid == SIGNATURE_TIMESTAMP)
        .peekable();
    tokens.peek()?;
    tokens
        .flat_map(|attribute| attribute.values.iter())
        .take(16)
        .map(|token| match token.to_der() {
            Ok(der) => inspect(&der, [signer.signature.as_bytes(), &[]], false, policy),
            Err(_) => TimestampEvidence::failed(TimestampStatus::Malformed),
        })
        .min_by_key(|evidence| {
            (
                evidence.trusted_time().is_none(),
                evidence.status != TimestampStatus::Matches,
                evidence
                    .certificate
                    .reference_unix_seconds
                    .unwrap_or(u64::MAX),
            )
        })
        .or_else(|| Some(TimestampEvidence::failed(TimestampStatus::Malformed)))
}

pub(crate) fn inspect(
    token: &[u8],
    stamped: [&[u8]; 2],
    padded: bool,
    policy: &ValidationPolicy<'_>,
) -> TimestampEvidence {
    inspect_inner(token, stamped, padded, policy).unwrap_or_else(TimestampEvidence::failed)
}

fn inspect_inner(
    token: &[u8],
    stamped: [&[u8]; 2],
    padded: bool,
    policy: &ValidationPolicy<'_>,
) -> Result<TimestampEvidence, TimestampStatus> {
    use TimestampStatus::*;
    let data = signature_cms::decode_signed_data(token, padded).map_err(|status| {
        if status == CmsInspection::Unsupported {
            Unsupported
        } else {
            Malformed
        }
    })?;
    if data.encap_content_info.econtent_type != TST_INFO {
        return Err(Unsupported);
    }
    if data.signer_infos.0.len() != 1 {
        return Err(Malformed);
    }
    let signer = data.signer_infos.0.get(0).ok_or(Malformed)?;
    let encoded = data
        .encap_content_info
        .econtent
        .as_ref()
        .ok_or(Malformed)?
        .decode_as::<OctetString>()
        .map_err(|_| Malformed)?;
    let info = TstInfo::from_der(encoded.as_bytes()).map_err(|_| Malformed)?;
    if info.version != 1
        || info
            .extensions
            .as_ref()
            .is_some_and(|extensions| extensions.iter().any(|ext| ext.critical))
    {
        return Err(Unsupported);
    }
    if !null_or_absent(&info.imprint.algorithm)
        || info.accuracy.as_ref().is_some_and(|accuracy| {
            [accuracy.millis, accuracy.micros]
                .into_iter()
                .flatten()
                .any(|value| !(1..=999).contains(&value))
        })
    {
        return Err(Malformed);
    }
    let digests = ContentDigests::new(stamped);
    if digests.get(info.imprint.algorithm.oid).ok_or(Unsupported)? != info.imprint.hash.as_bytes() {
        return Err(ImprintMismatch);
    }
    let (time, mut lower, mut upper) = generation_time(&info.generation_time).ok_or(Malformed)?;
    if let Some(accuracy) = &info.accuracy {
        // Round the accuracy interval outwards to the precision of PKIX validity times.
        let margin = u64::from(accuracy.seconds.unwrap_or(0))
            + u64::from(accuracy.millis.is_some() || accuracy.micros.is_some());
        lower = lower.saturating_sub(margin);
        upper = upper.checked_add(margin).ok_or(Malformed)?;
    }
    let digests = ContentDigests::new([encoded.as_bytes(), &[]]);
    let cert =
        signature_cms::inspect_signer(&data, signer, &digests, TST_INFO).map_err(|status| {
            match status {
                CmsSignerStatus::Unsupported => Unsupported,
                CmsSignerStatus::SignatureMismatch | CmsSignerStatus::ContentDigestMismatch => {
                    SignatureMismatch
                }
                _ => InvalidSigner,
            }
        })?;
    let eku = cert
        .tbs_certificate
        .get::<ExtendedKeyUsage>()
        .map_err(|_| InvalidSigner)?;
    if !matches!(eku, Some((true, usage)) if usage.0.as_slice() == [TIME_STAMPING])
        || certificate_binding(signer, cert)? != Some(true)
    {
        return Err(InvalidSigner);
    }
    if let Some(tsa) = &info.tsa {
        let subject = &cert.tbs_certificate;
        let alternate = subject
            .get::<x509_cert::ext::pkix::SubjectAltName>()
            .map_err(|_| InvalidSigner)?;
        if !matches!(tsa, GeneralName::DirectoryName(name) if name == &subject.subject)
            && !alternate.is_some_and(|(_, names)| names.0.contains(tsa))
        {
            return Err(InvalidSigner);
        }
    }
    let status = if policy.reference.is_some_and(|now| upper > now) {
        Future
    } else {
        Matches
    };
    let certificate = if status == Matches {
        let upper_evidence = policy.evaluate(&data, cert, Some(upper), true);
        if lower == upper {
            upper_evidence
        } else {
            // Both ends of the represented second must satisfy trust and revocation.
            let lower_evidence = policy.evaluate(&data, cert, Some(lower), true);
            if lower_evidence.trust != CertificateTrust::Trusted
                || lower_evidence.revocation != RevocationStatus::Good
            {
                lower_evidence
            } else {
                upper_evidence
            }
        }
    } else {
        Evidence::default()
    };
    Ok(TimestampEvidence {
        status,
        generation_time: Some(time),
        certificate,
    })
}

fn generation_time(any: &Any) -> Option<(String, u64, u64)> {
    if any.tag() != Tag::GeneralizedTime {
        return None;
    }
    let value = std::str::from_utf8(any.value()).ok()?;
    let value = value.strip_suffix('Z')?;
    let (whole, fractional) = value
        .split_once('.')
        .map_or((value, None), |(a, b)| (a, Some(b)));
    if whole.len() != 14
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || fractional.is_some_and(|fraction| {
            fraction.is_empty()
                || fraction.ends_with('0')
                || !fraction.bytes().all(|b| b.is_ascii_digit())
        })
    {
        return None;
    }
    let time = DateTime::new(
        whole[..4].parse().ok()?,
        whole[4..6].parse().ok()?,
        whole[6..8].parse().ok()?,
        whole[8..10].parse().ok()?,
        whole[10..12].parse().ok()?,
        whole[12..14].parse().ok()?,
    )
    .ok()?;
    // At whole-second resolution a timestamp within the second proves existence by its end.
    let second = time.unix_duration().as_secs();
    let formatted = format!(
        "{}-{}-{}T{}:{}:{}{}Z",
        &whole[..4],
        &whole[4..6],
        &whole[6..8],
        &whole[8..10],
        &whole[10..12],
        &whole[12..14],
        fractional.map_or_else(String::new, |fraction| format!(".{fraction}"))
    );
    Some((formatted, second, second + u64::from(fractional.is_some())))
}
